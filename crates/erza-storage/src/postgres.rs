//! PostgreSQL storage backend (P12.3). The sync `postgres` client drives its
//! own Tokio runtime internally, so it lives on a dedicated worker thread and
//! every `Storage` method sends a closure over an mpsc channel and waits for
//! the reply. This keeps the synchronous trait while avoiding nested runtimes.

use crate::audit::{AuditEntry, AuditQuery, NewAuditEvent};
use crate::db::{now, Result, StorageError};
use crate::memory::MemoryItem;
use crate::outbox::{OutboxEvent, MAX_ATTEMPTS};
use crate::run_turns::{is_stale, parse_completed_result, validate_turn_seq, RunTurnClaim};
use crate::schedules::ScheduledJob;
use crate::sessions::SessionMeta;
use crate::storage::{keyword_terms, Storage};
use erza_core::{Message, Role, ToolCall, Usage};
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::time::Duration;
use uuid::Uuid;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS profiles (
    profile_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id),
    title TEXT NOT NULL DEFAULT '',
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_profile ON sessions(profile_id, updated_at DESC);
CREATE TABLE IF NOT EXISTS messages (
    id BIGSERIAL PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT,
    tool_calls_json TEXT NOT NULL DEFAULT '[]',
    tool_call_id TEXT,
    name TEXT,
    seq BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    UNIQUE (session_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_messages_session_seq ON messages(session_id, seq);
CREATE TABLE IF NOT EXISTS tool_calls (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    tool_name TEXT NOT NULL,
    arguments_json TEXT NOT NULL,
    result_content TEXT,
    is_error BOOLEAN NOT NULL DEFAULT FALSE,
    created_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS usage_records (
    id BIGSERIAL PRIMARY KEY,
    session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    prompt_tokens BIGINT NOT NULL DEFAULT 0,
    completion_tokens BIGINT NOT NULL DEFAULT 0,
    total_tokens BIGINT NOT NULL DEFAULT 0,
    created_at BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_items (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id),
    category TEXT NOT NULL,
    content TEXT NOT NULL,
    source_session_id TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    UNIQUE (profile_id, content)
);
CREATE INDEX IF NOT EXISTS idx_memory_profile ON memory_items(profile_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_memory_fts ON memory_items USING GIN (to_tsvector('simple', content));
CREATE TABLE IF NOT EXISTS outbox_events (
    id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    session_id TEXT,
    payload_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'pending',
    attempts BIGINT NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at BIGINT NOT NULL,
    sent_at BIGINT
);
CREATE INDEX IF NOT EXISTS idx_outbox_status ON outbox_events(status, created_at);
CREATE TABLE IF NOT EXISTS scheduled_jobs (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    name TEXT NOT NULL,
    prompt TEXT NOT NULL,
    every_secs BIGINT NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    last_run_at BIGINT,
    next_run_at BIGINT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_jobs_profile_next ON scheduled_jobs(profile_id, next_run_at);
INSERT INTO schema_migrations (version, applied_at)
VALUES (1, (EXTRACT(EPOCH FROM now()))::BIGINT)
ON CONFLICT (version) DO NOTHING;
"#;

/// Schema v2 (P12.4): durable daemon `/run` `(session_id, turn_seq)`
/// idempotency claims/results.
const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS run_turns (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_seq BIGINT NOT NULL CHECK (turn_seq > 0),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'completed')),
    result_json TEXT,
    claimed_at BIGINT NOT NULL,
    completed_at BIGINT,
    PRIMARY KEY (session_id, turn_seq)
);
CREATE INDEX IF NOT EXISTS idx_run_turns_status ON run_turns(status, claimed_at);
INSERT INTO schema_migrations (version, applied_at)
VALUES (2, (EXTRACT(EPOCH FROM now()))::BIGINT)
ON CONFLICT (version) DO NOTHING;
"#;

/// Schema v3 (Phase 7): append-only audit log with no session FK so rows
/// survive session deletion. Pruning is explicit and profile-scoped.
const SCHEMA_V3: &str = r#"
CREATE TABLE IF NOT EXISTS audit_log (
    id BIGSERIAL PRIMARY KEY,
    profile_id TEXT NOT NULL,
    session_id TEXT,
    event_type TEXT NOT NULL,
    tool_name TEXT,
    call_id TEXT,
    detail_json TEXT NOT NULL DEFAULT '{}',
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_profile_created ON audit_log(profile_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_audit_profile_type ON audit_log(profile_id, event_type, created_at DESC);
INSERT INTO schema_migrations (version, applied_at)
VALUES (3, (EXTRACT(EPOCH FROM now()))::BIGINT)
ON CONFLICT (version) DO NOTHING;
"#;

type Job = Box<dyn FnOnce(&mut WorkerState) + Send>;

pub struct PostgresStorage {
    tx: Mutex<Sender<Job>>,
}

struct WorkerState {
    url: String,
    client: Option<postgres::Client>,
}

impl WorkerState {
    fn with_client<T>(&mut self, f: impl FnOnce(&mut postgres::Client) -> Result<T>) -> Result<T> {
        let needs_connect = match self.client.as_ref() {
            Some(c) => c.is_closed(),
            None => true,
        };
        if needs_connect {
            self.client = Some(connect_client(&self.url)?);
        }
        let result = {
            let client = self.client.as_mut().expect("client connected");
            f(client)
        };
        // Only drop the client when the connection is actually unusable
        // (transport/termination error or closed flag). Application and SQL
        // errors (NotFound, InvalidInput, constraint violations) leave the
        // healthy connection in place to avoid needless reconnects. The
        // failed statement itself is never retried.
        let connection_broken = result
            .as_ref()
            .err()
            .is_some_and(StorageError::is_connection_error)
            || self.client.as_ref().is_some_and(|c| c.is_closed());
        if connection_broken {
            self.client = None;
        }
        result
    }
}

/// SQLSTATE classes/codes that mean the server connection went away rather
/// than the statement/application being rejected.
fn is_transport_sqlstate(code: &str) -> bool {
    code.starts_with("08") || matches!(code, "57P01" | "57P02" | "57P03")
}

fn error_chain_has_io(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut source = err.source();
    while let Some(err) = source {
        if err.is::<std::io::Error>() {
            return true;
        }
        source = err.source();
    }
    false
}

/// Distinguish transport errors (drop + reconnect) from database/application
/// errors (connection stays healthy).
fn is_connection_error(e: &postgres::Error) -> bool {
    if let Some(db) = e.as_db_error() {
        return is_transport_sqlstate(db.code().code());
    }
    e.is_closed() || error_chain_has_io(e)
}

fn pg_err(e: postgres::Error) -> StorageError {
    if is_connection_error(&e) {
        StorageError::PostgresTransport(e.to_string())
    } else {
        StorageError::Postgres(e.to_string())
    }
}

fn client_config(database_url: &str) -> Result<postgres::Config> {
    let mut config: postgres::Config = database_url
        .parse()
        .map_err(|_| StorageError::Postgres("invalid connection URL".into()))?;
    config.connect_timeout(Duration::from_secs(5));
    // Client-side bounds for blackholed/partitioned peers: server-side
    // statement_timeout/lock_timeout cannot fire if packets are not reaching
    // the server. tcp_user_timeout is platform-dependent (no-op where
    // TCP_USER_TIMEOUT is unsupported); keepalives cover idle dead peers.
    config.tcp_user_timeout(Duration::from_secs(30));
    config.keepalives(true);
    config.keepalives_idle(Duration::from_secs(30));
    config.keepalives_interval(Duration::from_secs(10));
    config.keepalives_retries(3);
    Ok(config)
}

pub(crate) fn connect_client(database_url: &str) -> Result<postgres::Client> {
    let config = client_config(database_url)?;
    let mut client = config.connect(postgres::NoTls).map_err(pg_err)?;
    client
        .batch_execute("SET statement_timeout = '30s'; SET lock_timeout = '5s';")
        .map_err(pg_err)?;
    Ok(client)
}

pub(crate) fn ensure_schema(client: &mut postgres::Client) -> Result<()> {
    client.batch_execute(SCHEMA_V1).map_err(pg_err)?;
    client.batch_execute(SCHEMA_V2).map_err(pg_err)?;
    client.batch_execute(SCHEMA_V3).map_err(pg_err)
}

pub(crate) fn seed_profile(
    client: &mut postgres::Client,
    profile_id: &str,
    profile_name: &str,
) -> Result<()> {
    client
        .execute(
            "INSERT INTO profiles (profile_id, name, created_at) VALUES ($1, $2, $3)
             ON CONFLICT (profile_id) DO NOTHING",
            &[&profile_id, &profile_name, &now()],
        )
        .map_err(pg_err)?;
    Ok(())
}

impl PostgresStorage {
    pub fn open(database_url: &str, profile_id: &str, profile_name: &str) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let url = database_url.to_string();
        std::thread::Builder::new()
            .name("erza-postgres".into())
            .spawn(move || {
                let mut state = WorkerState { url, client: None };
                while let Ok(job) = rx.recv() {
                    job(&mut state);
                }
            })
            .map_err(|e| StorageError::Postgres(format!("starting postgres worker: {e}")))?;
        let storage = Self { tx: Mutex::new(tx) };
        let profile_id = profile_id.to_string();
        let profile_name = profile_name.to_string();
        storage.with_client(move |client| {
            ensure_schema(client)?;
            seed_profile(client, &profile_id, &profile_name)
        })?;
        Ok(storage)
    }

    fn with_client<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut postgres::Client) -> Result<T> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::channel::<Result<T>>();
        let job: Job = Box::new(move |state| {
            let result = state.with_client(f);
            let _ = reply_tx.send(result);
        });
        self.tx
            .lock()
            .unwrap()
            .send(job)
            .map_err(|_| StorageError::Postgres("connection worker is gone".into()))?;
        reply_rx
            .recv()
            .map_err(|_| StorageError::Postgres("connection worker dropped reply".into()))?
    }
}

fn enqueue_event_tx(
    tx: &mut postgres::Transaction<'_>,
    profile_id: &str,
    event_type: &str,
    session_id: Option<&str>,
    payload: serde_json::Value,
) -> Result<String> {
    let id = Uuid::new_v4().to_string();
    let payload_json = payload.to_string();
    let created_at = now();
    tx.execute(
        "INSERT INTO outbox_events (id, event_type, profile_id, session_id, payload_json, status, attempts, created_at)
         VALUES ($1, $2, $3, $4, $5, 'pending', 0, $6)",
        &[
            &id,
            &event_type,
            &profile_id,
            &session_id,
            &payload_json,
            &created_at,
        ],
    )
    .map_err(pg_err)?;
    Ok(id)
}

fn insert_message_tx(
    tx: &mut postgres::Transaction<'_>,
    session_id: &str,
    msg: &Message,
    seq: i64,
) -> Result<()> {
    let role = msg.role.as_str();
    let content = msg.content.as_deref();
    let tool_calls_json =
        serde_json::to_string(&msg.tool_calls).unwrap_or_else(|_| "[]".to_string());
    let tool_call_id = msg.tool_call_id.as_deref();
    let name = msg.name.as_deref();
    let created_at = now();
    tx.execute(
        "INSERT INTO messages (session_id, role, content, tool_calls_json, tool_call_id, name, seq, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        &[
            &session_id,
            &role,
            &content,
            &tool_calls_json,
            &tool_call_id,
            &name,
            &seq,
            &created_at,
        ],
    )
    .map_err(pg_err)?;
    Ok(())
}

fn append_messages_tx(
    tx: &mut postgres::Transaction<'_>,
    session_id: &str,
    msgs: &[Message],
) -> Result<i64> {
    let locked = tx
        .query_opt(
            "SELECT id FROM sessions WHERE id = $1 FOR UPDATE",
            &[&session_id],
        )
        .map_err(pg_err)?;
    if locked.is_none() {
        return Err(StorageError::NotFound(format!("session {session_id}")));
    }
    let base_seq: i64 = tx
        .query_one(
            "SELECT COALESCE(MAX(seq), -1) + 1 FROM messages WHERE session_id = $1",
            &[&session_id],
        )
        .map_err(pg_err)?
        .get(0);
    for (offset, msg) in msgs.iter().enumerate() {
        insert_message_tx(tx, session_id, msg, base_seq + offset as i64)?;
    }
    let updated_at = now();
    tx.execute(
        "UPDATE sessions SET updated_at = $1 WHERE id = $2",
        &[&updated_at, &session_id],
    )
    .map_err(pg_err)?;
    Ok(base_seq)
}

fn row_to_memory(row: &postgres::Row) -> MemoryItem {
    MemoryItem {
        id: row.get(0),
        profile_id: row.get(1),
        category: row.get(2),
        content: row.get(3),
        source_session_id: row.get(4),
        updated_at: row.get(5),
    }
}

fn row_to_event(row: &postgres::Row) -> OutboxEvent {
    let payload_json: String = row.get(4);
    OutboxEvent {
        id: row.get(0),
        event_type: row.get(1),
        profile_id: row.get(2),
        session_id: row.get(3),
        payload: serde_json::from_str(&payload_json).unwrap_or(serde_json::Value::Null),
        status: row.get(5),
        attempts: row.get(6),
        last_error: row.get(7),
        created_at: row.get(8),
        sent_at: row.get(9),
    }
}

fn row_to_job(row: &postgres::Row) -> ScheduledJob {
    let enabled: bool = row.get(5);
    ScheduledJob {
        id: row.get(0),
        profile_id: row.get(1),
        name: row.get(2),
        prompt: row.get(3),
        every_secs: row.get(4),
        enabled,
        last_run_at: row.get(6),
        next_run_at: row.get(7),
        created_at: row.get(8),
    }
}

const JOB_COLS: &str =
    "id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at";

impl Storage for PostgresStorage {
    fn backend_name(&self) -> &'static str {
        "postgres"
    }

    fn create_session(&self, profile_id: &str, title: &str) -> Result<String> {
        let profile_id = profile_id.to_string();
        let title = title.to_string();
        self.with_client(move |client| {
            let id = Uuid::new_v4().to_string();
            let t = now();
            let mut tx = client.transaction().map_err(pg_err)?;
            tx.execute(
                "INSERT INTO sessions (id, profile_id, title, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $4)",
                &[&id, &profile_id, &title, &t],
            )
            .map_err(pg_err)?;
            enqueue_event_tx(
                &mut tx,
                &profile_id,
                "session.created",
                Some(id.as_str()),
                serde_json::json!({ "title": title }),
            )?;
            tx.commit().map_err(pg_err)?;
            Ok(id)
        })
    }

    fn list_sessions(&self, profile_id: &str) -> Result<Vec<SessionMeta>> {
        let profile_id = profile_id.to_string();
        self.with_client(move |client| {
            let rows = client
                .query(
                    "SELECT s.id, s.profile_id, s.title, s.created_at, s.updated_at,
                            (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id)
                     FROM sessions s WHERE s.profile_id = $1 ORDER BY s.updated_at DESC",
                    &[&profile_id],
                )
                .map_err(pg_err)?;
            Ok(rows
                .into_iter()
                .map(|r| SessionMeta {
                    id: r.get(0),
                    profile_id: r.get(1),
                    title: r.get(2),
                    created_at: r.get(3),
                    updated_at: r.get(4),
                    message_count: r.get(5),
                })
                .collect())
        })
    }

    fn delete_session(&self, session_id: &str) -> Result<()> {
        let session_id = session_id.to_string();
        self.with_client(move |client| {
            let n = client
                .execute("DELETE FROM sessions WHERE id = $1", &[&session_id])
                .map_err(pg_err)?;
            if n == 0 {
                return Err(StorageError::NotFound(format!("session {session_id}")));
            }
            Ok(())
        })
    }

    fn session_exists(&self, session_id: &str) -> Result<bool> {
        let session_id = session_id.to_string();
        self.with_client(move |client| {
            let n: i64 = client
                .query_one(
                    "SELECT COUNT(*) FROM sessions WHERE id = $1",
                    &[&session_id],
                )
                .map_err(pg_err)?
                .get(0);
            Ok(n > 0)
        })
    }

    fn session_in_profile(&self, profile_id: &str, session_id: &str) -> Result<bool> {
        let profile_id = profile_id.to_string();
        let session_id = session_id.to_string();
        self.with_client(move |client| {
            let n: i64 = client
                .query_one(
                    "SELECT COUNT(*) FROM sessions WHERE id = $1 AND profile_id = $2",
                    &[&session_id, &profile_id],
                )
                .map_err(pg_err)?
                .get(0);
            Ok(n > 0)
        })
    }

    fn append_message(&self, session_id: &str, msg: &Message) -> Result<i64> {
        let session_id = session_id.to_string();
        let msg = msg.clone();
        self.with_client(move |client| {
            let mut tx = client.transaction().map_err(pg_err)?;
            let seq = append_messages_tx(&mut tx, &session_id, std::slice::from_ref(&msg))?;
            tx.commit().map_err(pg_err)?;
            Ok(seq)
        })
    }

    fn append_messages(&self, session_id: &str, msgs: &[Message]) -> Result<()> {
        let session_id = session_id.to_string();
        let msgs = msgs.to_vec();
        self.with_client(move |client| {
            let mut tx = client.transaction().map_err(pg_err)?;
            append_messages_tx(&mut tx, &session_id, &msgs)?;
            tx.commit().map_err(pg_err)?;
            Ok(())
        })
    }

    fn load_messages(&self, session_id: &str) -> Result<Vec<Message>> {
        let session_id = session_id.to_string();
        self.with_client(move |client| {
            let rows = client
                .query(
                    "SELECT role, content, tool_calls_json, tool_call_id, name FROM messages
                     WHERE session_id = $1 ORDER BY seq ASC",
                    &[&session_id],
                )
                .map_err(pg_err)?;
            Ok(rows
                .into_iter()
                .map(|r| {
                    let role_s: String = r.get(0);
                    let content: Option<String> = r.get(1);
                    let tc_json: String = r.get(2);
                    let tool_calls: Vec<ToolCall> =
                        serde_json::from_str(&tc_json).unwrap_or_default();
                    Message {
                        role: Role::parse(&role_s).unwrap_or(Role::User),
                        content,
                        tool_calls,
                        tool_call_id: r.get(3),
                        name: r.get(4),
                    }
                })
                .collect())
        })
    }

    fn record_tool_call(
        &self,
        session_id: &str,
        call: &ToolCall,
        result_content: &str,
        is_error: bool,
    ) -> Result<()> {
        let session_id = session_id.to_string();
        let id = call.id.clone();
        let name = call.name.clone();
        let arguments_json = call.arguments.to_string();
        let result_content = result_content.to_string();
        self.with_client(move |client| {
            client
                .execute(
                    "INSERT INTO tool_calls (id, session_id, tool_name, arguments_json, result_content, is_error, created_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7)
                     ON CONFLICT (id) DO UPDATE SET
                         session_id = EXCLUDED.session_id,
                         tool_name = EXCLUDED.tool_name,
                         arguments_json = EXCLUDED.arguments_json,
                         result_content = EXCLUDED.result_content,
                         is_error = EXCLUDED.is_error,
                         created_at = EXCLUDED.created_at",
                    &[
                        &id,
                        &session_id,
                        &name,
                        &arguments_json,
                        &result_content,
                        &is_error,
                        &now(),
                    ],
                )
                .map_err(pg_err)?;
            Ok(())
        })
    }

    fn add_memory(
        &self,
        profile_id: &str,
        category: &str,
        content: &str,
        source_session_id: Option<&str>,
    ) -> Result<String> {
        let content = content.trim();
        if content.is_empty() {
            return Err(StorageError::InvalidInput("memory content is empty".into()));
        }
        let profile_id = profile_id.to_string();
        let category = category.to_string();
        let content = content.to_string();
        let source_session_id = source_session_id.map(str::to_string);
        self.with_client(move |client| {
            let mut tx = client.transaction().map_err(pg_err)?;
            let existing: Option<String> = tx
                .query_opt(
                    "SELECT id FROM memory_items WHERE profile_id = $1 AND content = $2",
                    &[&profile_id, &content],
                )
                .map_err(pg_err)?
                .map(|r| r.get(0));
            if let Some(id) = existing {
                return Ok(id);
            }
            let id = Uuid::new_v4().to_string();
            let t = now();
            let source = source_session_id.as_deref();
            let inserted = tx
                .execute(
                    "INSERT INTO memory_items (id, profile_id, category, content, source_session_id, created_at, updated_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $6)
                     ON CONFLICT (profile_id, content) DO NOTHING",
                    &[&id, &profile_id, &category, &content, &source, &t],
                )
                .map_err(pg_err)?;
            if inserted == 0 {
                let existing: String = tx
                    .query_one(
                        "SELECT id FROM memory_items WHERE profile_id = $1 AND content = $2",
                        &[&profile_id, &content],
                    )
                    .map_err(pg_err)?
                    .get(0);
                return Ok(existing);
            }
            enqueue_event_tx(
                &mut tx,
                &profile_id,
                "memory.added",
                source_session_id.as_deref(),
                serde_json::json!({ "memory_id": id, "category": category }),
            )?;
            tx.commit().map_err(pg_err)?;
            Ok(id)
        })
    }

    fn list_memory(&self, profile_id: &str, limit: usize) -> Result<Vec<MemoryItem>> {
        let profile_id = profile_id.to_string();
        self.with_client(move |client| {
            let rows = client
                .query(
                    "SELECT id, profile_id, category, content, source_session_id, updated_at
                     FROM memory_items WHERE profile_id = $1 ORDER BY updated_at DESC LIMIT $2",
                    &[&profile_id, &(limit as i64)],
                )
                .map_err(pg_err)?;
            Ok(rows.iter().map(row_to_memory).collect())
        })
    }

    fn delete_memory(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.with_client(move |client| {
            client
                .execute("DELETE FROM memory_items WHERE id = $1", &[&id])
                .map_err(pg_err)?;
            Ok(())
        })
    }

    fn search_memory(
        &self,
        profile_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryItem>> {
        let terms = keyword_terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let profile_id = profile_id.to_string();
        let match_expr = terms.join(" | ");
        let like_pattern = format!("%{}%", terms[0]);
        self.with_client(move |client| {
            let rows = client
                .query(
                    "SELECT id, profile_id, category, content, source_session_id, updated_at
                     FROM memory_items
                     WHERE profile_id = $1 AND to_tsvector('simple', content) @@ to_tsquery('simple', $2)
                     ORDER BY ts_rank(to_tsvector('simple', content), to_tsquery('simple', $2)) DESC, updated_at DESC
                     LIMIT $3",
                    &[&profile_id, &match_expr, &(limit as i64)],
                )
                .map_err(pg_err)?;
            if !rows.is_empty() {
                return Ok(rows.iter().map(row_to_memory).collect());
            }
            let rows = client
                .query(
                    "SELECT id, profile_id, category, content, source_session_id, updated_at
                     FROM memory_items WHERE profile_id = $1 AND content ILIKE $2
                     ORDER BY updated_at DESC LIMIT $3",
                    &[&profile_id, &like_pattern, &(limit as i64)],
                )
                .map_err(pg_err)?;
            Ok(rows.iter().map(row_to_memory).collect())
        })
    }

    fn enqueue_event(
        &self,
        profile_id: &str,
        event_type: &str,
        session_id: Option<&str>,
        payload: serde_json::Value,
    ) -> Result<String> {
        let profile_id = profile_id.to_string();
        let event_type = event_type.to_string();
        let session_id = session_id.map(str::to_string);
        let payload_json = payload.to_string();
        self.with_client(move |client| {
            let id = Uuid::new_v4().to_string();
            let session = session_id.as_deref();
            let created_at = now();
            client
                .execute(
                    "INSERT INTO outbox_events (id, event_type, profile_id, session_id, payload_json, status, attempts, created_at)
                     VALUES ($1, $2, $3, $4, $5, 'pending', 0, $6)",
                    &[
                        &id,
                        &event_type,
                        &profile_id,
                        &session,
                        &payload_json,
                        &created_at,
                    ],
                )
                .map_err(pg_err)?;
            Ok(id)
        })
    }

    fn list_events(
        &self,
        profile_id: &str,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<OutboxEvent>> {
        let profile_id = profile_id.to_string();
        let status = status.map(str::to_string);
        self.with_client(move |client| {
            let rows = client
                .query(
                    "SELECT id, event_type, profile_id, session_id, payload_json, status, attempts, last_error, created_at, sent_at
                     FROM outbox_events
                     WHERE profile_id = $1 AND ($2::TEXT IS NULL OR status = $2)
                     ORDER BY created_at ASC, id ASC LIMIT $3",
                    &[&profile_id, &status, &(limit as i64)],
                )
                .map_err(pg_err)?;
            Ok(rows.iter().map(row_to_event).collect())
        })
    }

    fn mark_event_sent(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.with_client(move |client| {
            let sent_at = now();
            client
                .execute(
                    "UPDATE outbox_events SET status = 'sent', sent_at = $1, last_error = NULL WHERE id = $2",
                    &[&sent_at, &id],
                )
                .map_err(pg_err)?;
            Ok(())
        })
    }

    fn mark_event_failed(&self, id: &str, error: &str) -> Result<i64> {
        let id = id.to_string();
        let truncated: String = error.chars().take(500).collect();
        self.with_client(move |client| {
            let attempts: i64 = client
                .query_one(
                    "UPDATE outbox_events
                     SET attempts = attempts + 1, last_error = $1,
                         status = CASE WHEN attempts + 1 >= $2 THEN 'failed' ELSE 'pending' END
                     WHERE id = $3
                     RETURNING attempts",
                    &[&truncated, &MAX_ATTEMPTS, &id],
                )
                .map_err(pg_err)?
                .get(0);
            Ok(attempts)
        })
    }

    fn add_schedule(
        &self,
        profile_id: &str,
        name: &str,
        prompt: &str,
        every_secs: i64,
    ) -> Result<String> {
        if name.trim().is_empty() {
            return Err(StorageError::InvalidInput("schedule name is empty".into()));
        }
        if prompt.trim().is_empty() {
            return Err(StorageError::InvalidInput(
                "schedule prompt is empty".into(),
            ));
        }
        if every_secs < 1 {
            return Err(StorageError::InvalidInput(
                "schedule every_secs must be >= 1".into(),
            ));
        }
        let profile_id = profile_id.to_string();
        let name = name.to_string();
        let prompt = prompt.to_string();
        self.with_client(move |client| {
            let id = Uuid::new_v4().to_string();
            let t = now();
            client
                .execute(
                    "INSERT INTO scheduled_jobs (id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at)
                     VALUES ($1, $2, $3, $4, $5, TRUE, NULL, $6, $7)",
                    &[&id, &profile_id, &name, &prompt, &every_secs, &(t + every_secs), &t],
                )
                .map_err(pg_err)?;
            Ok(id)
        })
    }

    fn list_schedules(&self, profile_id: &str) -> Result<Vec<ScheduledJob>> {
        let profile_id = profile_id.to_string();
        self.with_client(move |client| {
            let rows = client
                .query(
                    &format!("SELECT {JOB_COLS} FROM scheduled_jobs WHERE profile_id = $1 ORDER BY next_run_at ASC"),
                    &[&profile_id],
                )
                .map_err(pg_err)?;
            Ok(rows.iter().map(row_to_job).collect())
        })
    }

    fn claim_due_schedules(&self, profile_id: &str, now_ts: i64) -> Result<Vec<ScheduledJob>> {
        let profile_id = profile_id.to_string();
        self.with_client(move |client| {
            let rows = client
                .query(
                    "WITH due AS (
                         SELECT id FROM scheduled_jobs
                         WHERE profile_id = $1 AND enabled AND next_run_at <= $2
                         ORDER BY next_run_at ASC
                         FOR UPDATE SKIP LOCKED
                     )
                     UPDATE scheduled_jobs j
                     SET last_run_at = $2, next_run_at = $2 + every_secs
                     FROM due
                     WHERE j.id = due.id
                     RETURNING j.id, j.profile_id, j.name, j.prompt, j.every_secs, j.enabled, j.last_run_at, j.next_run_at, j.created_at",
                    &[&profile_id, &now_ts],
                )
                .map_err(pg_err)?;
            Ok(rows.iter().map(row_to_job).collect())
        })
    }

    fn delete_schedule(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.with_client(move |client| {
            let n = client
                .execute("DELETE FROM scheduled_jobs WHERE id = $1", &[&id])
                .map_err(pg_err)?;
            if n == 0 {
                return Err(StorageError::NotFound(format!("schedule {id}")));
            }
            Ok(())
        })
    }

    fn record_usage(
        &self,
        session_id: Option<&str>,
        provider: &str,
        model: &str,
        usage: Usage,
    ) -> Result<()> {
        let session_id = session_id.map(str::to_string);
        let provider = provider.to_string();
        let model = model.to_string();
        self.with_client(move |client| {
            let session = session_id.as_deref();
            client
                .execute(
                    "INSERT INTO usage_records (session_id, provider, model, prompt_tokens, completion_tokens, total_tokens, created_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7)",
                    &[
                        &session,
                        &provider,
                        &model,
                        &(usage.prompt_tokens as i64),
                        &(usage.completion_tokens as i64),
                        &(usage.total_tokens as i64),
                        &now(),
                    ],
                )
                .map_err(pg_err)?;
            Ok(())
        })
    }

    fn total_usage(&self) -> Result<Usage> {
        self.with_client(|client| {
            let row = client
                .query_one(
                    "SELECT COALESCE(SUM(prompt_tokens), 0)::BIGINT,
                            COALESCE(SUM(completion_tokens), 0)::BIGINT,
                            COALESCE(SUM(total_tokens), 0)::BIGINT
                     FROM usage_records",
                    &[],
                )
                .map_err(pg_err)?;
            let p: i64 = row.get(0);
            let c: i64 = row.get(1);
            let t: i64 = row.get(2);
            Ok(Usage {
                prompt_tokens: p as u64,
                completion_tokens: c as u64,
                total_tokens: t as u64,
            })
        })
    }

    fn claim_run_turn(&self, session_id: &str, turn_seq: i64, now_ts: i64) -> Result<RunTurnClaim> {
        validate_turn_seq(turn_seq)?;
        let session_id = session_id.to_string();
        self.with_client(move |client| {
            for _ in 0..3 {
                let inserted = client
                    .execute(
                        "INSERT INTO run_turns (session_id, turn_seq, status, result_json, claimed_at)
                         VALUES ($1, $2, 'pending', NULL, $3)
                         ON CONFLICT (session_id, turn_seq) DO NOTHING",
                        &[&session_id, &turn_seq, &now_ts],
                    )
                    .map_err(pg_err)?;
                if inserted == 1 {
                    return Ok(RunTurnClaim::Claimed);
                }
                let row = client
                    .query_opt(
                        "SELECT status, result_json, claimed_at FROM run_turns
                         WHERE session_id = $1 AND turn_seq = $2",
                        &[&session_id, &turn_seq],
                    )
                    .map_err(pg_err)?;
                let Some(row) = row else {
                    // Released between INSERT and SELECT; retry the claim.
                    continue;
                };
                let status: String = row.get(0);
                let result_json: Option<String> = row.get(1);
                let claimed_at: i64 = row.get(2);
                if status == "completed" {
                    return parse_completed_result(&session_id, turn_seq, result_json);
                }
                if status == "pending" && is_stale(claimed_at, now_ts) {
                    let reclaimed = client
                        .execute(
                            "UPDATE run_turns SET claimed_at = $3
                             WHERE session_id = $1 AND turn_seq = $2
                               AND status = 'pending' AND claimed_at = $4",
                            &[&session_id, &turn_seq, &now_ts, &claimed_at],
                        )
                        .map_err(pg_err)?;
                    if reclaimed == 1 {
                        return Ok(RunTurnClaim::Claimed);
                    }
                }
                return Ok(RunTurnClaim::InProgress);
            }
            Ok(RunTurnClaim::InProgress)
        })
    }

    fn complete_run_turn(
        &self,
        session_id: &str,
        turn_seq: i64,
        result_json: &str,
        now_ts: i64,
    ) -> Result<()> {
        validate_turn_seq(turn_seq)?;
        let session_id = session_id.to_string();
        let result_json = result_json.to_string();
        self.with_client(move |client| {
            let n = client
                .execute(
                    "UPDATE run_turns SET status = 'completed', result_json = $3, completed_at = $4
                     WHERE session_id = $1 AND turn_seq = $2 AND status = 'pending'",
                    &[&session_id, &turn_seq, &result_json, &now_ts],
                )
                .map_err(pg_err)?;
            if n == 0 {
                return Err(StorageError::NotFound(format!(
                    "pending run turn {session_id}/{turn_seq}"
                )));
            }
            Ok(())
        })
    }

    fn release_run_turn(&self, session_id: &str, turn_seq: i64) -> Result<()> {
        validate_turn_seq(turn_seq)?;
        let session_id = session_id.to_string();
        self.with_client(move |client| {
            client
                .execute(
                    "DELETE FROM run_turns
                     WHERE session_id = $1 AND turn_seq = $2 AND status = 'pending'",
                    &[&session_id, &turn_seq],
                )
                .map_err(pg_err)?;
            Ok(())
        })
    }

    fn append_audit_event(&self, event: &NewAuditEvent) -> Result<i64> {
        let profile_id = event.profile_id.clone();
        let session_id = event.session_id.clone();
        let event_type = event.event_type.clone();
        let tool_name = event.tool_name.clone();
        let call_id = event.call_id.clone();
        let detail_json = event.detail.to_string();
        let created_at = now();
        self.with_client(move |client| {
            let id: i64 = client
                .query_one(
                    "INSERT INTO audit_log (profile_id, session_id, event_type, tool_name, call_id, detail_json, created_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7)
                     RETURNING id",
                    &[
                        &profile_id,
                        &session_id,
                        &event_type,
                        &tool_name,
                        &call_id,
                        &detail_json,
                        &created_at,
                    ],
                )
                .map_err(pg_err)?
                .get(0);
            Ok(id)
        })
    }

    fn list_audit_log(&self, profile_id: &str, query: &AuditQuery) -> Result<Vec<AuditEntry>> {
        let profile_id = profile_id.to_string();
        let event_type = query.event_type.clone();
        let tool_name = query.tool_name.clone();
        let since_ts = query.since_ts;
        let limit = query.limit.max(1) as i64;
        self.with_client(move |client| {
            let rows = client
                .query(
                    "SELECT id, profile_id, session_id, event_type, tool_name, call_id, detail_json, created_at
                     FROM audit_log
                     WHERE profile_id = $1
                       AND ($2::TEXT IS NULL OR event_type = $2)
                       AND ($3::TEXT IS NULL OR tool_name = $3)
                       AND ($4::BIGINT IS NULL OR created_at >= $4)
                     ORDER BY created_at DESC, id DESC
                     LIMIT $5",
                    &[&profile_id, &event_type, &tool_name, &since_ts, &limit],
                )
                .map_err(pg_err)?;
            Ok(rows
                .iter()
                .map(|r| {
                    let detail_json: String = r.get(6);
                    AuditEntry {
                        id: r.get(0),
                        profile_id: r.get(1),
                        session_id: r.get(2),
                        event_type: r.get(3),
                        tool_name: r.get(4),
                        call_id: r.get(5),
                        detail: serde_json::from_str(&detail_json)
                            .unwrap_or(serde_json::Value::Null),
                        created_at: r.get(7),
                    }
                })
                .collect())
        })
    }

    fn prune_audit_log(&self, profile_id: &str, before_ts: i64) -> Result<u64> {
        let profile_id = profile_id.to_string();
        self.with_client(move |client| {
            let removed = client
                .execute(
                    "DELETE FROM audit_log WHERE profile_id = $1 AND created_at <= $2",
                    &[&profile_id, &before_ts],
                )
                .map_err(pg_err)?;
            Ok(removed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_config_sets_connect_and_network_timeouts() {
        let config = client_config("postgres://user:pw@localhost:5432/erza").unwrap();
        assert_eq!(config.get_connect_timeout(), Some(&Duration::from_secs(5)));
        assert_eq!(
            config.get_tcp_user_timeout(),
            Some(&Duration::from_secs(30))
        );
        assert!(config.get_keepalives());
        assert_eq!(config.get_keepalives_idle(), Duration::from_secs(30));
        assert_eq!(
            config.get_keepalives_interval(),
            Some(Duration::from_secs(10))
        );
        assert_eq!(config.get_keepalives_retries(), Some(3));
    }

    #[test]
    fn client_config_rejects_malformed_url() {
        let err = client_config("not a postgres url").unwrap_err();
        assert!(err.to_string().contains("invalid connection URL"));
    }

    #[test]
    fn transport_classification_distinguishes_connection_errors() {
        assert!(is_transport_sqlstate("08006"));
        assert!(is_transport_sqlstate("08003"));
        assert!(is_transport_sqlstate("57P01"));
        assert!(is_transport_sqlstate("57P03"));
        assert!(!is_transport_sqlstate("23505")); // unique violation
        assert!(!is_transport_sqlstate("42P01")); // undefined table
        assert!(!is_transport_sqlstate("57014")); // statement timeout

        #[derive(Debug)]
        struct WrappedIo(std::io::Error);
        impl std::fmt::Display for WrappedIo {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "wrapped: {}", self.0)
            }
        }
        impl std::error::Error for WrappedIo {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        #[derive(Debug)]
        struct AppError;
        impl std::fmt::Display for AppError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "app error")
            }
        }
        impl std::error::Error for AppError {}

        let io_err = WrappedIo(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "reset",
        ));
        assert!(error_chain_has_io(&io_err));
        assert!(!error_chain_has_io(&AppError));

        assert!(StorageError::PostgresTransport("closed".into()).is_connection_error());
        assert!(!StorageError::Postgres("db error".into()).is_connection_error());
        assert!(!StorageError::NotFound("x".into()).is_connection_error());
        assert!(!StorageError::InvalidInput("x".into()).is_connection_error());
    }
}

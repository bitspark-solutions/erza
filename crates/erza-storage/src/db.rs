use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("storage error: {0}")]
    Rusqlite(String),
    #[error("postgres error: {0}")]
    Postgres(String),
    #[error("postgres connection error: {0}")]
    PostgresTransport(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not found: {0}")]
    NotFound(String),
}

impl StorageError {
    /// True when the error indicates the Postgres connection itself is no
    /// longer usable and the worker must drop/reconnect the client. Server
    /// (SQLSTATE) and caller/application errors keep the healthy connection.
    pub fn is_connection_error(&self) -> bool {
        matches!(self, StorageError::PostgresTransport(_))
    }
}

pub type Result<T> = std::result::Result<T, StorageError>;

impl From<rusqlite::Error> for StorageError {
    fn from(e: rusqlite::Error) -> Self {
        StorageError::Rusqlite(e.to_string())
    }
}

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS profiles (
    profile_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id),
    title TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_profile ON sessions(profile_id, updated_at DESC);
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT,
    tool_calls_json TEXT NOT NULL DEFAULT '[]',
    tool_call_id TEXT,
    name TEXT,
    seq INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_messages_session_seq ON messages(session_id, seq);
CREATE TABLE IF NOT EXISTS tool_calls (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    tool_name TEXT NOT NULL,
    arguments_json TEXT NOT NULL,
    result_content TEXT,
    is_error INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS usage_records (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    prompt_tokens INTEGER NOT NULL DEFAULT 0,
    completion_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_items (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(profile_id),
    category TEXT NOT NULL,
    content TEXT NOT NULL,
    source_session_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_memory_profile ON memory_items(profile_id, updated_at DESC);
CREATE TABLE IF NOT EXISTS outbox_events (
    id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    session_id TEXT,
    payload_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at INTEGER NOT NULL,
    sent_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_outbox_status ON outbox_events(status, created_at);
CREATE TABLE IF NOT EXISTS scheduled_jobs (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    name TEXT NOT NULL,
    prompt TEXT NOT NULL,
    every_secs INTEGER NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_run_at INTEGER,
    next_run_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_jobs_profile_next ON scheduled_jobs(profile_id, next_run_at);
"#;

/// Schema v2 (P12.4): durable daemon `/run` `(session_id, turn_seq)`
/// idempotency claims/results.
const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS run_turns (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_seq INTEGER NOT NULL CHECK (turn_seq > 0),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'completed')),
    result_json TEXT,
    claimed_at INTEGER NOT NULL,
    completed_at INTEGER,
    PRIMARY KEY (session_id, turn_seq)
);
CREATE INDEX IF NOT EXISTS idx_run_turns_status ON run_turns(status, claimed_at);
"#;

/// Schema v3 (Phase 7): append-only audit log with no session FK so rows
/// survive session deletion. Pruning is explicit and profile-scoped.
const SCHEMA_V3: &str = r#"
CREATE TABLE IF NOT EXISTS audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    profile_id TEXT NOT NULL,
    session_id TEXT,
    event_type TEXT NOT NULL,
    tool_name TEXT,
    call_id TEXT,
    detail_json TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_profile_created ON audit_log(profile_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_audit_profile_type ON audit_log(profile_id, event_type, created_at DESC);
"#;

const SCHEMA_VERSION: i64 = 3;

pub struct SqliteStorage {
    pub(crate) conn: Mutex<rusqlite::Connection>,
    pub(crate) fts_available: bool,
    path: PathBuf,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn now() -> i64 {
    now_secs()
}

/// Apply all schema versions idempotently and record `PRAGMA user_version`.
/// Existing v1 databases upgrade in place by creating the v2 `run_turns`
/// table without touching prior data.
fn apply_schema(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(SCHEMA_V1)?;
    conn.execute_batch(SCHEMA_V2)?;
    conn.execute_batch(SCHEMA_V3)?;
    conn.execute(&format!("PRAGMA user_version = {SCHEMA_VERSION}"), [])?;
    Ok(())
}

impl SqliteStorage {
    /// Open (creating if needed) the database at `path`, run migrations, seed profile.
    pub fn open(path: &Path, profile_id: &str, profile_name: &str) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                StorageError::Rusqlite(format!("creating {}: {e}", parent.display()))
            })?;
        }
        let conn = rusqlite::Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        apply_schema(&conn)?;
        // FTS5 is enabled in the bundled SQLite build; degrade gracefully if not.
        let fts_available = conn
            .execute(
                "CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(content, tokenize='porter unicode61')",
                [],
            )
            .is_ok();
        conn.execute(
            "INSERT OR IGNORE INTO profiles (profile_id, name, created_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![profile_id, profile_name, now_secs()],
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
            fts_available,
            path: path.to_path_buf(),
        })
    }

    /// In-memory storage (tests).
    pub fn open_in_memory(profile_id: &str, profile_name: &str) -> Result<Self> {
        let conn = rusqlite::Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        apply_schema(&conn)?;
        let fts_available = conn
            .execute(
                "CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(content, tokenize='porter unicode61')",
                [],
            )
            .is_ok();
        conn.execute(
            "INSERT OR IGNORE INTO profiles (profile_id, name, created_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![profile_id, profile_name, now_secs()],
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
            fts_available,
            path: PathBuf::from(":memory:"),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn fts_available(&self) -> bool {
        self.fts_available
    }
}

impl SqliteStorage {
    /// Record one completion's usage. Session may be NULL for unattached calls.
    pub(crate) fn record_usage_impl(
        &self,
        session_id: Option<&str>,
        provider: &str,
        model: &str,
        usage: erza_core::Usage,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO usage_records (session_id, provider, model, prompt_tokens, completion_tokens, total_tokens, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                session_id,
                provider,
                model,
                usage.prompt_tokens as i64,
                usage.completion_tokens as i64,
                usage.total_tokens as i64,
                now_secs()
            ],
        )?;
        Ok(())
    }

    pub(crate) fn total_usage_impl(&self) -> Result<erza_core::Usage> {
        let conn = self.conn.lock().unwrap();
        let (p, c, t): (i64, i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0), COALESCE(SUM(total_tokens),0) FROM usage_records",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(erza_core::Usage {
            prompt_tokens: p as u64,
            completion_tokens: c as u64,
            total_tokens: t as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_storage_is_usable_as_trait_object() {
        let s: Box<dyn crate::Storage> =
            Box::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        assert_eq!(s.backend_name(), "sqlite");
        let sid = s.create_session("erza", "t").unwrap();
        assert!(s.session_exists(&sid).unwrap());
    }

    #[test]
    fn upgrades_v1_sqlite_database_to_current_schema_idempotently() {
        let dir =
            std::env::temp_dir().join(format!("erza-schema-upgrade-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("erza.db");
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute("PRAGMA user_version = 1", []).unwrap();
        }
        let check = |s: &SqliteStorage| {
            let conn = s.conn.lock().unwrap();
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, SCHEMA_VERSION);
            let tables: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'run_turns'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(tables, 1);
            let audit: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'audit_log'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(audit, 1);
        };
        let s = SqliteStorage::open(&db, "erza", "Erza").unwrap();
        check(&s);
        drop(s);
        // Reopening is idempotent.
        let s2 = SqliteStorage::open(&db, "erza", "Erza").unwrap();
        check(&s2);
        drop(s2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

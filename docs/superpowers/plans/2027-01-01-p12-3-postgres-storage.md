# P12.3 Postgres Storage Backend Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Put the existing SQLite storage API behind a sync `Storage` trait, add a Postgres implementation selected by `POSTGRES_URL` (SQLite stays the offline default), add an explicit idempotent SQLite→Postgres migration command, and prepare the opt-in k8s RollingUpdate/PDB component plus CI Postgres tests.

**Architecture:** `SqliteStorage` keeps the current `Mutex<rusqlite::Connection>` code; `PostgresStorage` owns a dedicated worker thread with a sync `postgres::Client` behind an `mpsc` channel (the sync client drives its own Tokio runtime and cannot run inside the daemon's runtime). The CLI selects the backend from `POSTGRES_URL`, failing fast when set and unreachable. Migration is an explicit `erza storage migrate` command; k8s base stays SQLite-safe and a Kustomize component carries the Postgres rollout changes.

**Tech Stack:** Rust 2021, `rusqlite` 0.32 (bundled), `postgres` 0.19, `std::sync::mpsc`, Kustomize, GitHub Actions Postgres 15 service container.

**Spec:** `docs/superpowers/specs/2027-01-01-p12-3-postgres-storage-design.md`

## Global Constraints

- Storage interface is synchronous (`trait Storage`), not async; `AgentLoop` and CLI storage calls stay synchronous.
- Unset/empty `POSTGRES_URL` → SQLite (`SqliteStorage`); set `POSTGRES_URL` → Postgres (`PostgresStorage`); no silent fallback.
- Never log or print `POSTGRES_URL` (it may contain a password); errors may name the env var only.
- No daemon route, loopback bind, or token-auth changes.
- Postgres timestamps stay `BIGINT` Unix seconds; `messages.id` / `usage_records.id` use `BIGSERIAL`.
- `messages` has `UNIQUE(session_id, seq)`; `memory_items` has `UNIQUE(profile_id, content)`.
- Postgres connect timeout 5 s; session `statement_timeout = '30s'`, `lock_timeout = '5s'`; failed statements are never retried.
- Schedule claims are atomic (`claim_due_schedules` replacing `due_schedules` + `mark_schedule_ran`).
- Migration assumes a quiescent SQLite source, preserves ids/seq, writes with `ON CONFLICT DO NOTHING`, never modifies the source, refuses duplicate memory content or FK orphans before writing.
- k8s base stays `Recreate` + PDB `maxUnavailable: 1`; the new values live only in `deploy/k8s/components/postgres-storage/`.
- Existing guardrails: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --offline`, `cargo build --release -p erza-cli --offline`, `cargo build --release -p erza-ui --offline`.
- Every commit builds and tests; `postgres` is added to `Cargo.lock` with one online fetch, then offline commands must pass.

## Review Focus

- `POSTGRES_URL` set but unreachable/malformed → command fails naming `POSTGRES_URL` without leaking its password, and never falls back to SQLite (tested in Task 5; worker connect error in Task 3).
- Two replicas/connections claiming the same due schedule concurrently → job returned and advanced once (tested in Tasks 2 and 3).
- SQLite source with duplicate `memory_items (profile_id, content)` or FK orphans → migration fails before writing anything to Postgres (tested in Task 4).
- Postgres backend restarts/terminates the connection mid-process → the next storage call reconnects instead of failing until process restart, and the failed statement is not auto-retried (tested in Task 3).
- Postgres connection fails to start / wrong credentials → `erza doctor` fails the database check and `erza init`/daemon exits non-zero; empty `POSTGRES_URL=""` behaves as unset.

---

### Task 1: `Storage` trait seam with SQLite implementation

**Files:**
- Create: `crates/erza-storage/src/storage.rs`
- Modify: `crates/erza-storage/src/lib.rs`, `crates/erza-storage/src/db.rs`, `crates/erza-storage/src/sessions.rs`, `crates/erza-storage/src/memory.rs`, `crates/erza-storage/src/outbox.rs`, `crates/erza-storage/src/schedules.rs`
- Modify: `crates/erza-agent/src/loop_engine.rs`, `apps/erza-cli/src/main.rs`
- Test: `crates/erza-storage/src/db.rs` (new `#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: existing `StorageError`, `Result`, `SessionMeta`, `MemoryItem`, `OutboxEvent`, `ScheduledJob`, `Message`, `ToolCall`, `Usage`.
- Produces:
  - `pub trait Storage: Send + Sync` in `erza_storage::storage` with required methods:
    `backend_name(&self) -> &'static str`, `create_session`, `list_sessions`, `delete_session`, `session_exists`, `session_in_profile`, `append_message`, `append_messages`, `load_messages`, `record_tool_call`, `add_memory`, `list_memory`, `delete_memory`, `search_memory`, `enqueue_event`, `list_events`, `mark_event_sent`, `mark_event_failed`, `add_schedule`, `list_schedules`, `due_schedules`, `mark_schedule_ran`, `delete_schedule`, `record_usage`, `total_usage` (same parameter/return types as today's `Storage` inherent methods).
  - Default methods on the trait: `search_memory_semantic(&self, profile_id: &str, query: &str, limit: usize) -> Result<Vec<MemoryItem>>`, `search_memory_mode(&self, profile_id: &str, query: &str, limit: usize, mode: &str) -> Result<Vec<MemoryItem>>`, `list_pending_events(&self, profile_id: &str, limit: usize) -> Result<Vec<OutboxEvent>>`.
  - `pub(crate) fn keyword_terms(query: &str) -> Vec<String>` in `storage.rs` (same token rule as today's `search_memory`: split on non-alphanumeric/non-`_`, keep length >= 3, lowercase); SQLite `search_memory` uses it.
  - `pub struct SqliteStorage` in `db.rs`; `SqliteStorage::open(path: &Path, profile_id: &str, profile_name: &str) -> Result<Self>` and `open_in_memory(profile_id, profile_name) -> Result<Self>`; inherent `path(&self) -> &Path` and `fts_available(&self) -> bool`; `impl Storage for SqliteStorage` in the existing modules; `backend_name()` returns `"sqlite"`.
  - `lib.rs` exports `pub use db::{SqliteStorage, StorageError}; pub use storage::Storage;` plus existing structs.
  - `AgentLoop::new(..., storage: Arc<dyn Storage>, ...)`; CLI `open_storage(cfg: &Config) -> Result<Arc<dyn Storage>>`, `build_agent(cfg, storage: Arc<dyn Storage>, no_stream)`, `DaemonState.storage: Arc<dyn Storage>`, `get_or_create_session(storage: &dyn Storage, ...)`, `spawn_scheduler(storage: Arc<dyn Storage>, ...)`.

- [ ] **Step 1: Write the failing SQLite trait-object test**

In `crates/erza-storage/src/db.rs` add:

```rust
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
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test -p erza-storage sqlite_storage_is_usable_as_trait_object --offline`
Expected: compile failure — `Storage` trait is not defined and `SqliteStorage` does not exist.

- [ ] **Step 3: Implement the trait seam**

- Create `storage.rs` with the trait, `keyword_terms`, and default semantic/hybrid/list-pending methods moved from `memory.rs`/`outbox.rs`; keep `tokenize` private in `storage.rs`.
- Rename `Storage` struct to `SqliteStorage` in `db.rs`; move its inherent methods in `sessions.rs`, `memory.rs`, `outbox.rs`, `schedules.rs`, `db.rs` into `impl Storage for SqliteStorage` blocks; add `backend_name` returning `"sqlite"`. Remove the inherent `list_pending_events` from `outbox.rs` in favour of the trait default.
- Update `erza-agent/src/loop_engine.rs`: field and constructor take `Arc<dyn Storage>`; tests use `SqliteStorage::open_in_memory`, returning `(AgentLoop, Arc<dyn Storage>, String)`.
- Update `apps/erza-cli/src/main.rs`: `open_storage` returns `Arc<dyn Storage>` wrapping `SqliteStorage::open`; update `build_agent`, `DaemonState`, `get_or_create_session`, `spawn_scheduler`, and all call sites; SQLite module tests use `SqliteStorage::open`/`open_in_memory`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --workspace --offline`
Expected: PASS (existing behaviour unchanged; `sqlite_storage_is_usable_as_trait_object` passes).

- [ ] **Step 5: Commit**

```bash
git add crates/erza-storage crates/erza-agent/src/loop_engine.rs apps/erza-cli/src/main.rs
git commit -m "storage: extract Storage trait with SqliteStorage backend"
```

---

### Task 2: Atomic schedule claim (multi-replica safety)

**Files:**
- Modify: `crates/erza-storage/src/storage.rs`, `crates/erza-storage/src/schedules.rs`
- Modify: `apps/erza-cli/src/main.rs` (`spawn_scheduler`)
- Test: `crates/erza-storage/src/schedules.rs`

**Interfaces:**
- Consumes: Task 1 trait and `SqliteStorage`.
- Produces: `Storage::claim_due_schedules(&self, profile_id: &str, now_ts: i64) -> Result<Vec<ScheduledJob>>`; trait and `SqliteStorage` no longer expose `due_schedules` or `mark_schedule_ran`.

- [ ] **Step 1: Write the failing SQLite claim test**

Replace `schedule_add_due_and_reschedule` in `schedules.rs` tests with:

```rust
#[test]
fn claim_due_schedules_advances_once() {
    let s = SqliteStorage::open_in_memory("erza", "Erza").unwrap();
    let id = s
        .add_schedule("erza", "hourly-check", "check status", 3600)
        .unwrap();
    let jobs = s.list_schedules("erza").unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id, id);
    assert!(s.claim_due_schedules("erza", 0).unwrap().is_empty());
    let far = jobs[0].next_run_at + 10;
    let claimed = s.claim_due_schedules("erza", far).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, id);
    assert_eq!(claimed[0].last_run_at, Some(far));
    assert_eq!(claimed[0].next_run_at, far + 3600);
    assert!(s.claim_due_schedules("erza", far).unwrap().is_empty());
    assert_eq!(s.claim_due_schedules("erza", far + 3600).unwrap().len(), 1);
    s.delete_schedule(&id).unwrap();
    assert!(s.list_schedules("erza").unwrap().is_empty());
    assert!(s.delete_schedule(&id).is_err());
    assert!(s.add_schedule("erza", "x", "y", 0).is_err());
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test -p erza-storage claim_due_schedules_advances_once --offline`
Expected: compile failure — `claim_due_schedules` is not a trait method.

- [ ] **Step 3: Implement the atomic claim**

- In `storage.rs`, replace `due_schedules` and `mark_schedule_ran` with `claim_due_schedules`.
- In SQLite `schedules.rs`, implement it as one statement returning rows:

```sql
UPDATE scheduled_jobs
SET last_run_at = ?1, next_run_at = ?1 + every_secs
WHERE id IN (
    SELECT id FROM scheduled_jobs
    WHERE profile_id = ?2 AND enabled = 1 AND next_run_at <= ?1
    ORDER BY next_run_at ASC
)
RETURNING id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at
```

(bind `now_ts`, `profile_id`; parse with existing `row_to_job`).
- In `apps/erza-cli/src/main.rs` `spawn_scheduler`, call `storage.claim_due_schedules(&profile_id, now_ts)` each tick and remove the post-run `storage.mark_schedule_ran(&job.id, now_ts)` call and its comment about marking after run.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p erza-storage --offline` then `cargo test --workspace --offline`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/erza-storage/src/storage.rs crates/erza-storage/src/schedules.rs apps/erza-cli/src/main.rs
git commit -m "storage: claim due schedules atomically to prevent duplicate runs"
```

---

### Task 3: Postgres backend (`PostgresStorage`) with round-trip tests

**Files:**
- Modify: `Cargo.toml` (workspace deps: `postgres = "0.19"`), `crates/erza-storage/Cargo.toml` (`postgres.workspace = true`), `Cargo.lock`
- Modify: `crates/erza-storage/src/db.rs` (add `StorageError::Postgres(String)`), `crates/erza-storage/src/lib.rs`
- Create: `crates/erza-storage/src/postgres.rs`
- Test: `crates/erza-storage/tests/postgres.rs`

**Interfaces:**
- Consumes: Task 1–2 `Storage` trait, `SqliteStorage` for nothing here, `StorageError`, row structs, `erza_core::{Message, ToolCall, Usage}`.
- Produces:
  - `pub struct PostgresStorage` implementing `Storage`; `PostgresStorage::open(database_url: &str, profile_id: &str, profile_name: &str) -> Result<Self>`; `backend_name()` returns `"postgres"`.
  - `pub(crate) fn connect_client(database_url: &str) -> Result<postgres::Client>`, `pub(crate) fn ensure_schema(client: &mut postgres::Client) -> Result<()>`, `pub(crate) fn seed_profile(client: &mut postgres::Client, profile_id: &str, profile_name: &str) -> Result<()>` for Task 4.
  - `StorageError::Postgres(String)` with message `postgres error: {0}`.
  - `lib.rs` exports `pub mod postgres; pub use postgres::PostgresStorage;`.

- [ ] **Step 1: Write the failing Postgres round-trip tests**

Create `crates/erza-storage/tests/postgres.rs`:

```rust
use erza_core::{Message, ToolCall, Usage};
use erza_storage::{PostgresStorage, Storage, StorageError};
use std::sync::Mutex;

static DB_LOCK: Mutex<()> = Mutex::new(());

fn pg_url() -> Option<String> {
    std::env::var("POSTGRES_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
}

fn truncate(url: &str) {
    let mut client = postgres::Client::connect(url, postgres::NoTls).unwrap();
    client
        .batch_execute("TRUNCATE profiles, sessions, messages, tool_calls, usage_records, memory_items, outbox_events, scheduled_jobs RESTART IDENTITY CASCADE")
        .unwrap();
}

fn fresh_postgres() -> Option<(PostgresStorage, std::sync::MutexGuard<'static, ()>)> {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else {
        eprintln!("skipping postgres test: POSTGRES_URL not set");
        return None;
    };
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let storage = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    Some((storage, guard))
}

#[test]
fn round_trip_persists_across_reopen() {
    let Some((storage, _guard)) = fresh_postgres() else { return; };
    assert_eq!(storage.backend_name(), "postgres");
    let sid = storage.create_session("erza", "t").unwrap();
    storage
        .append_messages(&sid, &[Message::user("hi"), Message::assistant("hello")])
        .unwrap();
    storage
        .record_tool_call(
            &sid,
            &ToolCall { id: "c1".into(), name: "read_file".into(), arguments: serde_json::json!({"path": "x"}) },
            "ok",
            false,
        )
        .unwrap();
    assert!(storage.session_in_profile("erza", &sid).unwrap());
    assert!(!storage.session_in_profile("other", &sid).unwrap());
    assert!(!storage.session_in_profile("erza", "unknown").unwrap());
    drop(storage);
    let s2 = PostgresStorage::open(&pg_url().unwrap(), "erza", "Erza").unwrap();
    let msgs = s2.load_messages(&sid).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].content.as_deref(), Some("hello"));
    let sessions = s2.list_sessions("erza").unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].message_count, 2);
    s2.delete_session(&sid).unwrap();
    assert!(matches!(s2.delete_session(&sid), Err(StorageError::NotFound(_))));
    assert!(s2.load_messages(&sid).unwrap().is_empty());
}

#[test]
fn concurrent_append_assigns_unique_sequences() {
    let Some((storage, _guard)) = fresh_postgres() else { return; };
    let url = pg_url().unwrap();
    let sid = storage.create_session("erza", "concurrent").unwrap();
    let handles: Vec<_> = (0..2)
        .map(|t| {
            let url = url.clone();
            let sid = sid.clone();
            std::thread::spawn(move || {
                let s = PostgresStorage::open(&url, "erza", "Erza").unwrap();
                (0..10)
                    .map(|i| s.append_message(&sid, &Message::user(format!("m{t}-{i}"))).unwrap())
                    .collect::<Vec<i64>>()
            })
        })
        .collect();
    let mut seqs = Vec::new();
    for h in handles {
        seqs.extend(h.join().unwrap());
    }
    seqs.sort();
    seqs.dedup();
    assert_eq!(seqs.len(), 20);
    assert_eq!(storage.load_messages(&sid).unwrap().len(), 20);
}

#[test]
fn reconnects_after_terminated_backend() {
    let Some((storage, _guard)) = fresh_postgres() else { return; };
    let sid = storage.create_session("erza", "reconnect").unwrap();
    let url = pg_url().unwrap();
    let mut admin = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    admin
        .execute(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid()",
            &[],
        )
        .unwrap();
    let _ = storage.list_sessions("erza");
    let sessions = storage.list_sessions("erza").unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, sid);
}

#[test]
fn memory_dedup_search_and_delete() {
    let Some((storage, _guard)) = fresh_postgres() else { return; };
    let a = storage
        .add_memory("erza", "fact", "The deployment target is a small VPS", None)
        .unwrap();
    let b = storage
        .add_memory("erza", "fact", "The deployment target is a small VPS", None)
        .unwrap();
    assert_eq!(a, b);
    let hits = storage.search_memory("erza", "deployment VPS", 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].content.contains("VPS"));
    assert!(storage.search_memory("erza", "a b", 5).unwrap().is_empty());
    assert!(matches!(
        storage.add_memory("erza", "fact", "   ", None),
        Err(StorageError::InvalidInput(_))
    ));
    assert_eq!(
        storage.search_memory_mode("erza", "deployment VPS", 5, "semantic").unwrap().len(),
        1
    );
    assert_eq!(
        storage.search_memory_mode("erza", "deployment VPS", 5, "hybrid").unwrap().len(),
        1
    );
    storage.delete_memory(&a).unwrap();
    assert!(storage.list_memory("erza", 10).unwrap().is_empty());
}

#[test]
fn outbox_lifecycle() {
    let Some((storage, _guard)) = fresh_postgres() else { return; };
    let id = storage
        .enqueue_event(
            "erza",
            "run.completed",
            Some("sess-1"),
            serde_json::json!({"turns_used": 2}),
        )
        .unwrap();
    let pending = storage.list_pending_events("erza", 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, id);
    assert_eq!(pending[0].payload["turns_used"], 2);
    for _ in 0..erza_storage::outbox::MAX_ATTEMPTS {
        storage.mark_event_failed(&id, "boom").unwrap();
    }
    let dead = storage.list_events("erza", Some("failed"), 10).unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].attempts, erza_storage::outbox::MAX_ATTEMPTS);
    assert!(storage.list_pending_events("erza", 10).unwrap().is_empty());
    let id2 = storage
        .enqueue_event("erza", "session.created", None, serde_json::json!({}))
        .unwrap();
    storage.mark_event_sent(&id2).unwrap();
    let sent = storage.list_events("erza", Some("sent"), 10).unwrap();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].sent_at.is_some());
}

#[test]
fn claim_due_schedules_advances_once() {
    let Some((storage, _guard)) = fresh_postgres() else { return; };
    let id = storage.add_schedule("erza", "hourly-check", "check status", 3600).unwrap();
    let jobs = storage.list_schedules("erza").unwrap();
    let far = jobs[0].next_run_at + 10;
    assert!(storage.claim_due_schedules("erza", 0).unwrap().is_empty());
    let claimed = storage.claim_due_schedules("erza", far).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, id);
    assert_eq!(claimed[0].last_run_at, Some(far));
    assert_eq!(claimed[0].next_run_at, far + 3600);
    assert!(storage.claim_due_schedules("erza", far).unwrap().is_empty());
    assert_eq!(storage.claim_due_schedules("erza", far + 3600).unwrap().len(), 1);
}

#[test]
fn usage_totals_sum_records() {
    let Some((storage, _guard)) = fresh_postgres() else { return; };
    let sid = storage.create_session("erza", "u").unwrap();
    storage
        .record_usage(
            Some(&sid),
            "mock",
            "mock-model",
            Usage { prompt_tokens: 2, completion_tokens: 3, total_tokens: 5 },
        )
        .unwrap();
    storage
        .record_usage(
            None,
            "mock",
            "mock-model",
            Usage { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 },
        )
        .unwrap();
    let total = storage.total_usage().unwrap();
    assert_eq!(
        (total.prompt_tokens, total.completion_tokens, total.total_tokens),
        (3, 4, 7)
    );
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test -p erza-storage --test postgres --offline`
Expected: compile failure — `PostgresStorage` and `postgres` dependency are missing.

- [ ] **Step 3: Add the dependency**

Add `postgres = "0.19"` to `[workspace.dependencies]` in root `Cargo.toml` and `postgres.workspace = true` to `crates/erza-storage/Cargo.toml`. Add `Postgres(String)` (`#[error("postgres error: {0}")]`) to `StorageError` in `db.rs`. Run `cargo check -p erza-storage` once online so `Cargo.lock` updates and the crate is cached for later `--offline` runs.

- [ ] **Step 4: Implement `postgres.rs`**

- **Worker**: `PostgresStorage { tx: Mutex<std::sync::mpsc::Sender<Job>> }`, `Job = Box<dyn FnOnce(&mut WorkerState) + Send>`. `open` spawns a named thread `erza-postgres` running a loop over `rx`; `WorkerState { url: String, client: Option<postgres::Client> }` connects via `connect_client` when the client is absent or `is_closed()`, clears the client after a statement error when closed, and never retries the failed statement. Every method calls a private `with_client<T, F>(&self, f: F) -> Result<T>` that sends a closure capturing a reply channel and blocks on the reply; dropping `PostgresStorage` closes the channel and ends the thread.
- **Connection**: `connect_client` parses the URL into `postgres::Config`, sets `connect_timeout(Duration::from_secs(5))`, connects with `postgres::NoTls`, then `batch_execute("SET statement_timeout = '30s'; SET lock_timeout = '5s';")`. Map errors with `StorageError::Postgres(e.to_string())`; never include the URL value. `open` calls `ensure_schema`, `seed_profile`, and returns `Err` if connect/schema/seed fails.
- **Schema** (`ensure_schema` `batch_execute`): tables `schema_migrations(version INTEGER PRIMARY KEY, applied_at BIGINT NOT NULL)`, `profiles`, `sessions`, `messages` (`id BIGSERIAL`, `UNIQUE(session_id, seq)`), `tool_calls` (`is_error BOOLEAN`), `usage_records` (`id BIGSERIAL`), `memory_items` (`UNIQUE(profile_id, content)`), `outbox_events`, `scheduled_jobs` (`enabled BOOLEAN`), matching the existing SQLite columns/FKs/cascades with Unix-second `BIGINT` timestamps; indexes from SQLite; `CREATE INDEX IF NOT EXISTS idx_memory_fts ON memory_items USING GIN (to_tsvector('simple', content))`; insert version 1 into `schema_migrations` with `ON CONFLICT DO NOTHING`; `seed_profile` uses `INSERT INTO profiles ... ON CONFLICT DO NOTHING`.
- **Sessions/messages**: `create_session` inserts the session + `session.created` outbox event in one transaction. `list_sessions` uses the correlated `COUNT(*)` message count. `append_message`/`append_messages` lock the session row (`SELECT id FROM sessions WHERE id = $1 FOR UPDATE`; absent → `NotFound`), compute `COALESCE(MAX(seq), -1) + 1`, insert messages, update `updated_at`, commit; return the base seq for `append_message`. `load_messages` orders by `seq ASC` and parses `Role::parse(...).unwrap_or(Role::User)` and `tool_calls_json` with the same fallback as SQLite. `record_tool_call` uses `INSERT ... ON CONFLICT (id) DO UPDATE`. `delete_session` returns `NotFound` at 0 rows.
- **Memory**: `add_memory` trims content and rejects empty with `InvalidInput("memory content is empty")`; transaction dedup via select / `INSERT ... ON CONFLICT (profile_id, content) DO NOTHING`, returning the existing id on conflict; enqueue `memory.added` only when this call inserted, payload `{"memory_id": id, "category": category}`. `list_memory` orders `updated_at DESC LIMIT $2`. `delete_memory` deletes by id. `search_memory` uses `keyword_terms(query)`; empty terms → `Ok(Vec::new())`; query `to_tsvector('simple', content) @@ to_tsquery('simple', $2)` with `terms.join(" | ")`, ordered by `ts_rank(...) DESC, updated_at DESC LIMIT $3`; if no rows, fallback `content ILIKE '%<terms[0]>%' ORDER BY updated_at DESC LIMIT $3`.
- **Outbox**: `enqueue_event` inserts pending/attempts 0/created_at now; `list_events` filters `($2::TEXT IS NULL OR status = $2)` ordered `created_at ASC, id ASC LIMIT $3`; `mark_event_sent` sets status/sent_at/last_error NULL; `mark_event_failed` truncates error to 500 chars, increments attempts, sets status failed at `>= MAX_ATTEMPTS` (5) else pending, returns attempts via `RETURNING attempts`. Use `crate::db::now()` for timestamps.
- **Schedules**: `add_schedule` validates name/prompt non-empty and `every_secs >= 1` with the same `InvalidInput` messages as SQLite; inserts enabled true, `next_run_at = t + every_secs`. `list_schedules` orders `next_run_at ASC`. `claim_due_schedules` uses a CTE selecting due rows with `FOR UPDATE SKIP LOCKED` (`WHERE profile_id = $1 AND enabled AND next_run_at <= $2 ORDER BY next_run_at ASC`), then `UPDATE ... SET last_run_at = $2, next_run_at = $2 + every_secs ... RETURNING ...`. `delete_schedule` returns `NotFound` at 0 rows.
- **Usage**: `record_usage` inserts row with `session_id`, provider, model, token counts, `now()`; `total_usage` selects `COALESCE(SUM(...),0)::BIGINT` for the three columns.

- [ ] **Step 5: Run Postgres integration tests against a local container**

```powershell
docker run -d --name erza-pg-test -e POSTGRES_DB=erza -e POSTGRES_PASSWORD=erza -p 5432:5432 postgres:15-alpine
# wait until: docker exec erza-pg-test pg_isready -U postgres
$env:POSTGRES_URL = "postgres://postgres:erza@localhost:5432/erza"
cargo test -p erza-storage --test postgres --offline -- --test-threads=1
```
Expected: all 7 tests PASS (if `POSTGRES_URL` is unset they print a skip and return).

- [ ] **Step 6: Run the workspace test suite**

```powershell
Remove-Item Env:POSTGRES_URL -ErrorAction SilentlyContinue
cargo test --workspace --offline
```
Expected: PASS (SQLite/CLI tests unaffected; Postgres tests skip when env unset).

- [ ] **Step 7: Commit**

```bash
git add Cargo.toml Cargo.lock crates/erza-storage/Cargo.toml crates/erza-storage/src/db.rs crates/erza-storage/src/lib.rs crates/erza-storage/src/postgres.rs crates/erza-storage/tests/postgres.rs
git commit -m "storage: add PostgresStorage backend"
```

---

### Task 4: SQLite→Postgres migration (`erza storage migrate` core)

**Files:**
- Create: `crates/erza-storage/src/migrate.rs`
- Modify: `crates/erza-storage/src/lib.rs`
- Test: `crates/erza-storage/tests/postgres.rs`

**Interfaces:**
- Consumes: Task 3 `postgres::{connect_client, ensure_schema}`, `SqliteStorage` schema, `StorageError`.
- Produces:
  - `pub struct TableMigration { pub table: &'static str, pub source: i64, pub inserted: u64, pub target: i64 }`
  - `pub struct MigrationReport { pub tables: Vec<TableMigration> }`
  - `pub fn migrate_sqlite_to_postgres(sqlite_path: &std::path::Path, database_url: &str) -> Result<MigrationReport>`
  - `lib.rs` exports `migrate::{migrate_sqlite_to_postgres, MigrationReport, TableMigration}`.
  - Table order: `profiles`, `sessions`, `messages`, `tool_calls`, `usage_records`, `memory_items`, `outbox_events`, `scheduled_jobs`.

- [ ] **Step 1: Write the failing migration tests**

Append to `crates/erza-storage/tests/postgres.rs` (add `use erza_storage::migrate_sqlite_to_postgres; use erza_storage::SqliteStorage;`):

```rust
#[test]
fn migration_copies_all_tables_and_is_idempotent() {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else { return; };
    let dir = std::env::temp_dir().join(format!("erza-migrate-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite_path = dir.join("erza.db");
    {
        let s = SqliteStorage::open(&sqlite_path, "erza", "Erza").unwrap();
        let sid = s.create_session("erza", "migrated").unwrap();
        s.append_messages(&sid, &[Message::user("hi"), Message::assistant("hello")]).unwrap();
        s.add_memory("erza", "fact", "migrated memory", None).unwrap();
        s.record_usage(Some(&sid), "mock", "mock-model", Usage { prompt_tokens: 1, completion_tokens: 2, total_tokens: 3 }).unwrap();
        s.add_schedule("erza", "job", "check", 60).unwrap();
        s.record_tool_call(&sid, &ToolCall { id: "call-1".into(), name: "read_file".into(), arguments: serde_json::json!({"path": "x"}) }, "ok", false).unwrap();
    }
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let report = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap();
    let inserted: std::collections::HashMap<_, _> =
        report.tables.iter().map(|t| (t.table, t.inserted)).collect();
    assert_eq!(inserted["profiles"], 1);
    assert_eq!(inserted["sessions"], 1);
    assert_eq!(inserted["messages"], 2);
    assert_eq!(inserted["tool_calls"], 1);
    assert_eq!(inserted["usage_records"], 1);
    assert_eq!(inserted["memory_items"], 1);
    assert_eq!(inserted["outbox_events"], 2); // session.created + memory.added
    assert_eq!(inserted["scheduled_jobs"], 1);
    let s2 = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    let sessions = s2.list_sessions("erza").unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].message_count, 2);
    let msgs = s2.load_messages(&sessions[0].id).unwrap();
    assert_eq!(msgs[1].content.as_deref(), Some("hello"));
    assert_eq!(s2.search_memory("erza", "migrated memory", 5).unwrap().len(), 1);
    let report2 = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap();
    assert!(report2.tables.iter().all(|t| t.inserted == 0));
    drop(guard);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_refuses_duplicate_memory_and_orphans() {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else { return; };
    let dir = std::env::temp_dir().join(format!("erza-migrate-preflight-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite_path = dir.join("dup.db");
    {
        let s = SqliteStorage::open(&sqlite_path, "erza", "Erza").unwrap();
        s.add_memory("erza", "fact", "dup", None).unwrap();
    }
    {
        let raw = rusqlite::Connection::open(&sqlite_path).unwrap();
        raw.execute("INSERT INTO memory_items (id, profile_id, category, content, source_session_id, created_at, updated_at) VALUES ('dup-2', 'erza', 'fact', 'dup', NULL, 1, 1)", []).unwrap();
    }
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let err = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap_err();
    assert!(err.to_string().contains("duplicate"), "err: {err}");
    let target = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    assert!(target.list_memory("erza", 10).unwrap().is_empty());

    let orphan_path = dir.join("orphan.db");
    {
        let s = SqliteStorage::open(&orphan_path, "erza", "Erza").unwrap();
        s.add_memory("erza", "fact", "valid", None).unwrap();
    }
    {
        let raw = rusqlite::Connection::open(&orphan_path).unwrap();
        raw.execute("INSERT INTO sessions (id, profile_id, title, created_at, updated_at) VALUES ('orphan', 'missing', 't', 1, 1)", []).unwrap();
    }
    let err = migrate_sqlite_to_postgres(&orphan_path, &url).unwrap_err();
    assert!(err.to_string().contains("orphan"), "err: {err}");
    assert!(target.list_memory("erza", 10).unwrap().is_empty());
    drop(guard);
    let _ = std::fs::remove_dir_all(&dir);
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p erza-storage --test postgres --offline`
Expected: compile failure — `migrate_sqlite_to_postgres` is not defined.

- [ ] **Step 3: Implement `migrate.rs`**

- Open source with `rusqlite::Connection::open_with_flags(sqlite_path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)`.
- **Preflight** before any Postgres writes: count duplicate memory groups
  `SELECT COUNT(*) FROM (SELECT profile_id, content FROM memory_items GROUP BY profile_id, content HAVING COUNT(*) > 1)`;
  orphan checks:
  sessions→profiles, messages→sessions, tool_calls→sessions, usage_records (non-null session_id)→sessions, memory_items→profiles via LEFT JOIN where right side IS NULL.
  If any count > 0 return `StorageError::InvalidInput` with a message starting `"migration preflight failed: "` listing each non-zero check (must include the words `"duplicate"` for memory duplicates and `"orphan"` for FK orphans).
- Connect target with `connect_client(database_url)`, call `ensure_schema`, begin one transaction, copy tables in the fixed order above with explicit columns (preserve all PKs/ids/`seq`/timestamps; `INSERT ... ON CONFLICT DO NOTHING`; `inserted` from `execute` return). Source counts are the row counts read. After copy, run `setval(pg_get_serial_sequence('messages','id'), COALESCE((SELECT MAX(id) FROM messages), 1), (SELECT MAX(id) FROM messages) IS NOT NULL)` and the same for `usage_records`, then commit.
- For each table query target `COUNT(*)` after commit; build `TableMigration { table, source, inserted, target }`. If any `target < source`, return `StorageError::InvalidInput(format!("migration verification failed: {table} target {target} < source {source}"))`.
- Never write to or delete the SQLite file; do not print/store the URL.

- [ ] **Step 4: Run migration tests against local Postgres**

```powershell
$env:POSTGRES_URL = "postgres://postgres:erza@localhost:5432/erza"
cargo test -p erza-storage --test postgres --offline -- --test-threads=1
```
Expected: all 9 tests PASS (7 from Task 3 + 2 migration tests); tests skip cleanly if `POSTGRES_URL` is unset.

- [ ] **Step 5: Commit**

```bash
git add crates/erza-storage/src/migrate.rs crates/erza-storage/src/lib.rs crates/erza-storage/tests/postgres.rs
git commit -m "storage: add SQLite to Postgres migration with preflight"
```

---

### Task 5: CLI backend selection, doctor, and `storage migrate`

**Files:**
- Modify: `apps/erza-cli/src/main.rs`
- Modify: `apps/erza-cli/tests/e2e.rs`
- Test: `apps/erza-cli/src/main.rs` (`#[cfg(test)] mod tests`) and `apps/erza-cli/tests/e2e.rs`

**Interfaces:**
- Consumes: Task 1–4 `SqliteStorage`, `PostgresStorage`, `Storage` trait, `migrate_sqlite_to_postgres`, `MigrationReport`.
- Produces:
  - `fn postgres_url_from(value: Option<&str>) -> Option<String>`
  - `fn open_storage_with(cfg: &Config, postgres_url: Option<&str>) -> Result<Arc<dyn Storage>>`
  - `fn open_storage(cfg: &Config) -> Result<Arc<dyn Storage>>` (reads `POSTGRES_URL`)
  - CLI subcommand `erza storage migrate [--sqlite <path>]`
  - `erza doctor` database check prints backend name and fails when configured Postgres is unreachable.

- [ ] **Step 1: Write the failing CLI tests**

Add to `apps/erza-cli/src/main.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cfg() -> Config {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Config::default_for(std::env::temp_dir().join(format!("erza-cli-storage-{}-{nanos}", std::process::id())))
    }

    #[test]
    fn postgres_url_from_trims_and_ignores_empty() {
        assert_eq!(postgres_url_from(None), None);
        assert_eq!(postgres_url_from(Some("   ")), None);
        assert_eq!(
            postgres_url_from(Some(" postgres://localhost/erza ")).as_deref(),
            Some("postgres://localhost/erza")
        );
    }

    #[test]
    fn storage_selection_uses_sqlite_without_postgres_url() {
        let cfg = temp_cfg();
        let storage = open_storage_with(&cfg, None).unwrap();
        assert_eq!(storage.backend_name(), "sqlite");
    }

    #[test]
    fn storage_selection_fails_fast_without_leaking_url_secret() {
        let cfg = temp_cfg();
        let err = format!(
            "{:#}",
            open_storage_with(&cfg, Some("postgres://user:supersecret@127.0.0.1:1/erza")).unwrap_err()
        );
        assert!(err.contains("POSTGRES_URL"), "err: {err}");
        assert!(!err.contains("supersecret"), "leaked secret: {err}");
    }
}
```

Add to `apps/erza-cli/tests/e2e.rs`:

```rust
#[test]
fn storage_migrate_requires_postgres_url() {
    let out = erza()
        .args(["storage", "migrate"])
        .env_remove("POSTGRES_URL")
        .output()
        .expect("run erza");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("POSTGRES_URL is not set"), "stderr:\n{stderr}");
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p erza-cli --offline`
Expected: compile failure — `postgres_url_from`, `open_storage_with`, and the `storage` subcommand don't exist.

- [ ] **Step 3: Implement CLI wiring**

- Add `fn postgres_url_from(value: Option<&str>) -> Option<String>`: trim, return `None` when empty, else `Some(trimmed.to_string())`.
- `open_storage_with`: create `cfg.runtime.data_dir` as before; when `postgres_url` is `Some(url)` open `erza_storage::PostgresStorage::open(url, &cfg.agent.profile_id, &cfg.agent.name)` with `.map_err(|e| anyhow!("opening postgres storage (POSTGRES_URL): {e}"))` and wrap in `Arc<dyn Storage>`; otherwise open `SqliteStorage::open(&cfg.database_path(), ...)` with the existing error context. `open_storage` reads `std::env::var("POSTGRES_URL").ok()` and calls `open_storage_with`.
- `doctor`: call `open_storage(&cfg)`; on success print `[PASS] database ({backend}): ...` (SQLite: `{path} opens and migrates`; Postgres: `POSTGRES_URL connects and migrates`). On error `check(false, "database", ...)`.
- Add `Command::Storage { #[command(subcommand)] action: StorageAction }`, `enum StorageAction { Migrate { #[arg(long)] sqlite: Option<PathBuf> } }`; dispatch to `cmd_storage(config_path.as_deref(), action)`.
- `cmd_storage` for `Migrate`: resolve `postgres_url_from(std::env::var("POSTGRES_URL").ok().as_deref())`, error `anyhow!("POSTGRES_URL is not set")` if `None` (before `load_config`); load config, choose `sqlite.unwrap_or_else(|| cfg.database_path())`; call `migrate_sqlite_to_postgres(&path, &url)`; print one line per table `"<table>: source=<n> inserted=<n> target=<n>"` and `"migration complete"`. Convert `StorageError` with `anyhow!(e)`.
- Update types from Task 1 (`build_agent`, `DaemonState`, `get_or_create_session`, `spawn_scheduler`) if anything remains; daemon routes, loopback bind, and token auth stay unchanged.

- [ ] **Step 4: Run CLI tests to verify they pass**

Run: `cargo test -p erza-cli --offline`
Expected: PASS (3 unit tests + `storage_migrate_requires_postgres_url` + existing e2e/daemon tests).

- [ ] **Step 5: Commit**

```bash
git add apps/erza-cli/src/main.rs apps/erza-cli/tests/e2e.rs
git commit -m "cli: select Postgres via POSTGRES_URL and add storage migrate command"
```

---

### Task 6: CI Postgres service and integration test step

**Files:**
- Modify: `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: `crates/erza-storage/tests/postgres.rs` reading `POSTGRES_URL`; local/offline tests skipping when unset.
- Produces: `check` job with `postgres:15-alpine` service and a dedicated Postgres storage test step with `POSTGRES_URL`.

- [ ] **Step 1: Add the service and test step**

In `.github/workflows/ci.yml`, under the `check` job add:

```yaml
    services:
      postgres:
        image: postgres:15-alpine
        env:
          POSTGRES_DB: erza
          POSTGRES_USER: postgres
          POSTGRES_PASSWORD: erza
        ports:
          - 5432:5432
        options: >-
          --health-cmd pg_isready
          --health-interval 5s
          --health-timeout 5s
          --health-retries 10
```

After the existing `Test (unit + e2e...)` step (which keeps no `POSTGRES_URL`):

```yaml
      - name: Test (Postgres storage integration)
        env:
          POSTGRES_URL: postgres://postgres:erza@localhost:5432/erza
        run: cargo test -p erza-storage --test postgres -- --test-threads=1
```

- [ ] **Step 2: Verify locally equivalent commands**

```powershell
cargo test --workspace --offline
docker run -d --name erza-pg-test -e POSTGRES_DB=erza -e POSTGRES_PASSWORD=erza -p 5432:5432 postgres:15-alpine
# wait for: docker exec erza-pg-test pg_isready -U postgres
$env:POSTGRES_URL = "postgres://postgres:erza@localhost:5432/erza"
cargo test -p erza-storage --test postgres -- --test-threads=1
Remove-Item Env:POSTGRES_URL
```
Expected: workspace tests PASS without env; Postgres integration tests PASS with env. If the local container is already running from Task 3, skip the `docker run`.

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/ci.yml
git commit -m "ci: run Postgres storage integration tests against postgres:15"
```

---

### Task 7: Opt-in Kustomize component for RollingUpdate/PDB/Postgres env

**Files:**
- Create: `deploy/k8s/components/postgres-storage/kustomization.yaml`, `erza-api-patch.yaml`, `erza-api-pdb-patch.yaml`

**Interfaces:**
- Consumes: `deploy/k8s/base` Deployments/PDB names `erza-api`; Secret name `erza-postgres-url` key `url` (created out-of-band, never committed).
- Produces: Kustomize component `deploy/k8s/components/postgres-storage` that when included renders:
  - Deployment `erza-api`: `replicas: 2`, `strategy.type: RollingUpdate`, `rollingUpdate.maxUnavailable: 1`, `maxSurge: 1`, env `POSTGRES_URL` from `secretKeyRef { name: erza-postgres-url, key: url }`;
  - PDB `erza-api`: `minAvailable: 1` and no `maxUnavailable`.

- [ ] **Step 1: Create the component files**

`deploy/k8s/components/postgres-storage/kustomization.yaml`:

```yaml
apiVersion: kustomize.config.k8s.io/v1alpha1
kind: Component

patches:
  - path: erza-api-patch.yaml
  - target:
      group: policy
      version: v1
      kind: PodDisruptionBudget
      name: erza-api
    path: erza-api-pdb-patch.yaml
```

`deploy/k8s/components/postgres-storage/erza-api-patch.yaml`:

```yaml
apiVersion: apps/v1
kind: Deployment
metadata:
  name: erza-api
spec:
  replicas: 2
  strategy:
    type: RollingUpdate
    rollingUpdate:
      maxUnavailable: 1
      maxSurge: 1
  template:
    spec:
      containers:
        - name: erza-api
          env:
            - name: POSTGRES_URL
              valueFrom:
                secretKeyRef:
                  name: erza-postgres-url
                  key: url
```

`deploy/k8s/components/postgres-storage/erza-api-pdb-patch.yaml` (JSON6902 patch, since kustomize selects it by target):

```yaml
- op: remove
  path: /spec/maxUnavailable
- op: add
  path: /spec/minAvailable
  value: 1
```

- [ ] **Step 2: Verify staging stays SQLite-safe**

Run:
```powershell
kubectl kustomize deploy/k8s/overlays/staging | Select-String -Pattern "type: Recreate|maxUnavailable: 1|replicas: 1"
```
Expected: output contains `type: Recreate`, `maxUnavailable: 1`, and `replicas: 1` (base unchanged).

- [ ] **Step 3: Verify the component renders the Postgres settings**

Create a temporary overlay, render it, delete it:

```powershell
$tmp = "deploy/k8s/overlays/_verify-postgres"
New-Item -ItemType Directory $tmp | Out-Null
@"
apiVersion: kustomize.config.k8s.io/v1beta1
kind: Kustomization
namespace: erza-verify
resources:
  - ../../base
components:
  - ../../components/postgres-storage
"@ | Set-Content "$tmp/kustomization.yaml"
kubectl kustomize $tmp | Out-File "$env:TEMP/erza-postgres-render.yaml"
Remove-Item -Recurse $tmp
```
Assert rendered output contains `type: RollingUpdate`, `maxUnavailable: 1`, `maxSurge: 1`, `replicas: 2`, `name: POSTGRES_URL`, `name: erza-postgres-url`, `key: url`, and the PDB document has `minAvailable: 1` and no `maxUnavailable`.

- [ ] **Step 4: Commit**

```bash
git add deploy/k8s/components/postgres-storage
git commit -m "k8s: add opt-in postgres-storage component for rolling deploys"
```

---

### Task 8: Docs, worklog, and final verification

**Files:**
- Modify: `docs/architecture/persistence.md`, `docs/scale-out-plan.md`
- Create: `worklogs/YYYY-MM-DD_<HHMMSS>_p12-3-postgres-storage.md` (UTC timestamp at execution)
- Verify commands only (no product code)

**Interfaces:**
- Consumes: all previous tasks; worklog conventions from `worklogs/README.md` / `agent.md`.
- Produces: updated persistence/scale-out docs, append-only worklog entry (header `YYYY-MM-DD HH:MM:SS_UTC_<title>`, sections `## What was done`, `## Findings`, `## Next steps`), green final checks.

- [ ] **Step 1: Update docs**

- `docs/architecture/persistence.md`: document backend selection (`POSTGRES_URL` unset → SQLite; set → Postgres fail-fast), `Storage` trait seam, Postgres schema/search/migration and worker-thread/timeout/reconnect behavior, migration preflight/quiescent-source cutover, and opt-in k8s component.
- `docs/scale-out-plan.md`: update P12.3 status to record storage backend + migration + opt-in RollingUpdate/PDB component shipped (2027-01-01), with cluster rollout/workspace sharing still pending; note the component/Secret requirement.
- Add worklog file with the required header and sections; mirror the entry to the "Erza — Worklogs" Notion page if the Notion tool is available in the session.

- [ ] **Step 2: Run final guardrail commands**

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
Remove-Item Env:POSTGRES_URL -ErrorAction SilentlyContinue
cargo test --workspace --offline
cargo build --release -p erza-cli --offline
cargo build --release -p erza-ui --offline
```
Expected: all exit 0. Also run the Postgres integration suite with a local container per Task 6 if not already done in this session, and confirm all tests pass.

- [ ] **Step 3: Commit**

```bash
git add docs/architecture/persistence.md docs/scale-out-plan.md worklogs/<new-worklog-file>.md
git commit -m "docs: update persistence and P12.3 status; add worklog entry"
```

# P12.3: Postgres storage backend and state externalisation — design

## Intent and why

Today every Erza process keeps its state in one local SQLite file
(`<data_dir>/erza.db`) behind a `Mutex<rusqlite::Connection>`. That is right
for the single-process CLI and the current single-replica daemon, but it blocks
P12.3's exit criteria: two or more daemon replicas, rolling deploys, and data
that survives a pod being replaced. SQLite on a ReadWriteOnce PVC cannot be
shared by two pods, and the `Recreate` strategy exists only because of that.

P12.3 introduces a storage backend seam: the existing storage API becomes a
trait, the current SQLite implementation stays the default for local/offline
use, and a PostgreSQL implementation is selected when `POSTGRES_URL` is set.
Existing data can be copied across with an explicit, idempotent migration
command. Nothing in the daemon API, loopback bind, or token auth changes.

## Goals

1. `erza-storage` exposes a `Storage` trait with the current storage
   operations; `SqliteStorage` and `PostgresStorage` both implement it.
2. Unset/empty `POSTGRES_URL` keeps today's SQLite behaviour byte-for-byte, so
   `ERZA_PROVIDER_NAME=mock` offline runs, tests, and existing deployments
   continue unchanged.
3. A set `POSTGRES_URL` makes every CLI subcommand and the daemon use
   `PostgresStorage`; an unreachable/misconfigured Postgres fails startup
   loudly rather than silently writing to a different store.
4. All state moves: profiles, sessions, messages, tool calls, usage records,
   memory items, outbox events, scheduled jobs.
5. `erza storage migrate` copies an existing SQLite database into Postgres
   safely and idempotently without modifying the source.
6. Postgres supports the full existing memory search surface: keyword
   (`search_memory`), semantic TF-IDF, and hybrid modes, with top-k limits.
7. Two replicas can append messages to the same session without duplicate
   `seq` values or lost updates.
8. P12.3's k8s follow-up (RollingUpdate strategy, PDB `minAvailable: 1`) is
   prepared in the manifests, gated on a Postgres endpoint being configured.
9. CI runs the Postgres round-trip and migration tests against a Postgres 15
   service container; local `cargo test --workspace --offline` still passes
   without Postgres.

## Non-goals

- Changing any daemon HTTP route, request/response shape, loopback bind, or
  token auth.
- Workspace file sharing / per-session workspaces for multi-replica runs
  (tracked as a separate risk in `docs/scale-out-plan.md`).
- An in-cluster / VPS Postgres StatefulSet, backups, HA, or managed-service
  provisioning. P12.3 targets an existing Postgres reached by `POSTGRES_URL`.
- Async storage APIs or connection pooling (see Approaches).
- Postgres TLS connectors (`sslmode=require`). P12.3 supports plain TCP
  connections (local docker, CI service container, in-cluster/in-network
  Postgres); a TLS-terminating endpoint needs a follow-up transport change.
- Removing SQLite, changing the SQLite schema version, or changing existing
  SQLite data files.
- Kafka / outbox relay, Temporal, Qdrant, Mem0 (later phases).

## Anti-goals

- A silent fallback from a configured-but-unreachable Postgres to SQLite
  (would split state and hide outages).
- Auto-migrating on daemon startup (surprising, slow, and hard to roll back).
- Dropping or rewriting source data during migration.
- Changing the storage interface to async or adding a connection pool in this
  phase (see Approaches).
- Unbounded waits on a dead Postgres: connect attempts must time out so a
  storage outage cannot hang a turn forever.
- Widening the daemon API to expose Postgres details.

## Constraints

- Rust workspace, Rust 2021; existing error type `StorageError`.
- Synchronous storage is the chosen interface (user picked Approach A).
- `rusqlite` remains the bundled SQLite dependency and the offline default.
- `postgres` (sync client) is the new Postgres dependency; adding it requires
  one online fetch to update `Cargo.lock` and the local cargo cache, after
  which offline builds/tests must pass.
- Never print or log `POSTGRES_URL` (it may contain a password).
- CI `check` job needs a Postgres service container to run the new suite.
- Phase work updates `docs/scale-out-plan.md` status; finished work gets a
  worklog per `agent.md`.
- Shared VPS has 4 cores / 7.6 GiB alongside Sana/Keystone/mediconyx: keep the
  staging deployment lightweight; do not add a Postgres StatefulSet there.

## Approaches considered

1. **A — Sync `Storage` trait + sync `postgres` client (chosen by user).**
   `trait Storage` keeps today's method signatures and `Result` returns; the
   CLI stays synchronous and `AgentLoop` keeps calling storage directly at
   turn boundaries. `PostgresStorage` holds a `Mutex<postgres::Client>`, like
   `SqliteStorage` holds a `Mutex<rusqlite::Connection>`. Trade-off: network
   I/O blocks the tokio worker thread doing the turn and each replica has one
   Postgres connection; acceptable at 2 replicas, and bounded with a connect
   timeout. Least churn, matches current code and ADR-0002's "re-implement the
   API over another backend without touching callers".
2. **B — Async `#[async_trait] Storage` + `tokio-postgres` (initially
   recommended, rejected by user).** True non-blocking storage and pooling,
   but turns every `storage.*` call in the agent loop, CLI, scheduler, and
   tests into `.await`, for load not expected at P12.3's scale.
3. **Enum dispatch instead of a trait** — rejected: does not match the
   requested trait seam, and keeps PostgreSQL specifics in shared code.

## The change

### 1. Trait seam (`crates/erza-storage`)

- New `src/storage.rs`: `pub trait Storage: Send + Sync` with required
  methods mirroring the current API:
  - Sessions/messages: `create_session`, `list_sessions`, `delete_session`,
    `session_exists`, `session_in_profile`, `append_message`,
    `append_messages`, `load_messages`, `record_tool_call`.
  - Memory: `add_memory`, `list_memory`, `delete_memory`, `search_memory`.
  - Outbox: `enqueue_event`, `list_events`, `list_pending_events`,
    `mark_event_sent`, `mark_event_failed`.
  - Schedules: `add_schedule`, `list_schedules`, `claim_due_schedules`,
    `delete_schedule`. `claim_due_schedules(profile_id, now_ts)` replaces
    `due_schedules` + `mark_schedule_ran`: it atomically selects enabled jobs
    with `next_run_at <= now_ts`, advances their `last_run_at = now_ts` and
    `next_run_at = now_ts + every_secs` in the same transaction/statement, and
    returns the claimed rows. This prevents two daemon replicas from running
    the same scheduled job twice (Postgres: `FOR UPDATE SKIP LOCKED` inside a
    CTE with `UPDATE ... RETURNING`; SQLite: single `UPDATE ... WHERE id IN
    (SELECT ...) RETURNING ...`, already serialized by WAL write lock and the
    mutex). A crash after claim but before the run skips that one interval
    (same failure mode as a run that fails today, since the job advances
    regardless of run outcome).
  - Usage: `record_usage`, `total_usage`.
  - `backend_name(&self) -> &'static str` (`"sqlite"` / `"postgres"`) for
    `doctor` and logs.
- `search_memory_semantic` and `search_memory_mode` become default trait
  methods built only on `list_memory` and `search_memory`, so the TF-IDF logic
  is written once; the existing implementations move from `memory.rs` into
  those defaults.
- The current concrete type is renamed `SqliteStorage`; its methods stay in
  `db.rs` / `sessions.rs` / `memory.rs` / `outbox.rs` / `schedules.rs` as
  `impl Storage for SqliteStorage`. SQLite-only helpers (`path`,
  `fts_available`) remain inherent methods on `SqliteStorage`; callers do not
  use them.
- `StorageError` gains `Postgres(String)` (same pattern as `Rusqlite(String)`).
- `lib.rs` exports `Storage` trait, `SqliteStorage`, `PostgresStorage`,
  `MigrationReport`, `migrate_sqlite_to_postgres`, existing row structs.

### 2. SQLite backend

- Behaviour, schema, WAL/FK settings, FTS5 search, outbox, schedules and
  usage are unchanged; only method placement and the concrete type name change.
- Per-session `seq` assignment remains guarded by the SQLite mutex.

### 3. Postgres backend (`crates/erza-storage/src/postgres.rs`)

- `PostgresStorage::open(database_url: &str, profile_id: &str, profile_name: &str)`
  starts a dedicated `erza-postgres` worker thread that owns the sync
  `postgres::Client` (`NoTls`). The sync `postgres` client drives its own
  Tokio runtime internally, so calling it directly from inside Erza's Tokio
  runtime would panic; instead every `Storage` method sends a closure over an
  `mpsc` channel to the worker and blocks for the reply, keeping the sync
  trait while running Postgres calls off Tokio threads. `open` connects with
  a bounded connect timeout (5 s, `postgres::Config::connect_timeout`),
  applies session timeouts (`statement_timeout = 30s`, `lock_timeout = 5s`),
  applies the idempotent schema, and seeds the profile with
  `INSERT ... ON CONFLICT DO NOTHING`. Connection errors map to
  `StorageError::Postgres` without echoing the URL.
- Runtime connection handling: the worker holds `Option<postgres::Client>`
  and reconnects before a statement when the client is absent or
  `Client::is_closed()` (e.g. after a server restart or rolling deploy). If a
  statement fails because the connection was lost, the error is returned to
  the caller and the client is cleared so the next call reconnects; failed
  statements are never auto-retried (non-idempotent writes stay safe).
  `statement_` and `lock_timeout` bound waits so a hung/partitioned server
  cannot block a turn indefinitely.
- Schema (all timestamps stay `BIGINT` Unix seconds, matching existing
  structs and migrated SQLite values):
  - `schema_migrations(version INT PRIMARY KEY, applied_at BIGINT NOT NULL)`
    with version 1 recorded.
  - `profiles`, `sessions`, `messages`, `tool_calls`, `usage_records`,
    `memory_items`, `outbox_events`, `scheduled_jobs` with the same columns
    and foreign keys/cascades as SQLite; `messages.id` and `usage_records.id`
    are `BIGSERIAL`; booleans use `BOOLEAN`.
  - `UNIQUE(session_id, seq)` on `messages`; `UNIQUE(profile_id, content)` on
    `memory_items`; indexes mirror SQLite: sessions
    `(profile_id, updated_at DESC)`, messages `(session_id, seq)`, memory
    `(profile_id, updated_at DESC)`, outbox `(status, created_at)`, jobs
    `(profile_id, next_run_at)`.
  - GIN expression index on `to_tsvector('simple', memory_items.content)` for
    keyword memory search.
- Write semantics:
  - `create_session` and `add_memory` (new rows only) insert the row and its
    outbox event in one transaction.
  - `add_memory` dedups inside a transaction: select existing id; otherwise
    `INSERT ... ON CONFLICT (profile_id, content) DO NOTHING`, re-select the
    winning id, and enqueue `memory.added` only if this call inserted the row.
    Empty/whitespace content still returns `InvalidInput`; no content in the
    outbox payload.
  - `append_message` / `append_messages` run in a transaction that locks the
    session row (`SELECT id FROM sessions WHERE id = $1 FOR UPDATE`), computes
    the next `seq` from `COALESCE(MAX(seq), -1) + 1`, inserts with the unique
    constraint, and updates `sessions.updated_at`. This makes concurrent
    appends from two replicas safe.
  - `record_tool_call` uses `INSERT ... ON CONFLICT (id) DO UPDATE`.
  - `delete_session` / `delete_schedule` return `NotFound` when zero rows are
    affected; session delete relies on FK cascade.
  - `mark_event_failed` increments attempts and sets status in one
    `UPDATE ... RETURNING attempts` (dead at `MAX_ATTEMPTS = 5`), truncated
    error as today.
  - `total_usage` casts sums back to `BIGINT`.
- Memory keyword search parity: tokenise the query with the same rule as
  today (alphanumeric/underscore tokens of length >= 3, lowercased). If no
  usable terms remain, return an empty vector immediately (same as SQLite;
  no fallback with an undefined term). Otherwise build a
  `to_tsquery('simple', 'term1 | term2 | ...')` expression; query with
  `ts_rank` descending and `LIMIT`; if the match yields no rows, fall back to
  `ILIKE '%first-term%'` ordered by `updated_at DESC` with `LIMIT`. Results
  are profile-scoped, and never the whole memory store.

### 4. CLI wiring (`apps/erza-cli/src/main.rs`, `erza-agent`)

- `open_storage(cfg) -> Result<Arc<dyn Storage>>`:
  - `POSTGRES_URL` set and non-empty → `PostgresStorage::open(...)`; failure
    returns an error mentioning `POSTGRES_URL` (never the value).
  - otherwise → `SqliteStorage::open(cfg.database_path(), ...)` as today.
  - No other config/TOML field is added; environment selection matches the
    existing `ERZA_*` override style.
- `AgentLoop.storage`, `DaemonState.storage`, `spawn_scheduler`,
  `build_agent`, and `get_or_create_session` take `Arc<dyn Storage>` / `&dyn
  Storage`. Daemon routes and handlers are otherwise untouched.
- `erza storage migrate [--sqlite <path>]`: uses `POSTGRES_URL` (error when
  unset) and the given SQLite path or `cfg.database_path()`; prints a
  per-table report. Add the `storage` subcommand group; existing subcommands
  keep their names/flags.
- `erza doctor` reports the active storage backend; when `POSTGRES_URL` is
  set, an unreachable Postgres is a failing check. `POSTGRES_URL` itself is
  never printed.

### 5. Migration (`crates/erza-storage/src/migrate.rs`)

- `pub fn migrate_sqlite_to_postgres(sqlite_path: &Path, database_url: &str) -> Result<MigrationReport>`
  returning per-table source/inserted counts.
- The source SQLite database is assumed **quiescent**: operators stop the
  daemon and any CLI writers before migrating, then start the daemon with
  `POSTGRES_URL` after the command succeeds. No online/dual-write migration is
  supported.
- Preflight (before writing anything): open SQLite read-only and check for
  (a) duplicate `memory_items (profile_id, content)` rows (SQLite has no
  unique constraint; Postgres does) and (b) foreign-key orphans (sessions
  without profiles, messages/tool_calls/usage without sessions, memory without
  profiles). Either condition makes the command fail with a per-condition
  count/report and a non-zero exit, leaving both stores untouched; the
  operator resolves the source rows. Nothing is silently dropped.
- Copy: connects Postgres, ensures schema, then copies in FK order inside one
  Postgres transaction: `profiles`, `sessions`, `messages`, `tool_calls`,
  `usage_records`, `memory_items`, `outbox_events`, `scheduled_jobs`. All
  primary keys (including message/usage integer ids) and `seq` values are
  preserved; inserts use `ON CONFLICT DO NOTHING` so re-running does not
  duplicate or overwrite. `messages`/`usage_records` identity sequences are
  advanced to `MAX(id)` after copy.
- After commit, counts are checked: if any target table has fewer rows than
  the source, the command returns an error. The SQLite file is never modified
  or deleted.
- No automatic invocation anywhere; operators run it explicitly before
  switching `POSTGRES_URL`.

### 6. k8s manifests (gated component, prepared in P12.3)

- All three overlays (`dev`, `staging`, `prod`) include `deploy/k8s/base` and
  currently run single-replica SQLite. Base stays safe for SQLite:
  `Recreate` strategy and PDB `maxUnavailable: 1` are **not** changed.
- Add a Kustomize **component** `deploy/k8s/components/postgres-storage/`
  that an overlay opts into only once Postgres is configured:
  - patches the `erza-api` Deployment to `RollingUpdate` with
    `maxUnavailable: 1`, `maxSurge: 1`, adds env `POSTGRES_URL` from Secret
    `erza-postgres-url` key `url`, and sets `replicas: 2` (so
    `minAvailable: 1` never blocks node drains);
  - patches the PDB to `minAvailable: 1`.
- No overlay includes the component yet; no `POSTGRES_URL` or Postgres Secret
  is committed. Staging keeps `Recreate` + 1 replica + SQLite until an operator
  creates `erza-postgres-url`, adds the component (or an overlay with it), and
  applies; the cluster apply / `rollout status` / exec-curl verification is an
  operator step at that point.

### 7. Tests and CI

- Existing SQLite unit tests keep covering `SqliteStorage` unchanged in
  behaviour (plus a couple of messages made backend-agnostic where cheap).
- New `crates/erza-storage/tests/postgres.rs`: reads `POSTGRES_URL`; if unset,
  each test prints a skip notice and returns so offline runs pass. When set,
  tests share a process-local mutex and truncate tables before each case, then
  verify:
  - session/message round-trip through a fresh `PostgresStorage::open`
    (restart persistence), `session_in_profile` isolation;
  - memory dedup (unique constraint), keyword search + fallback, semantic and
    hybrid modes;
  - outbox enqueue/fail/dead-letter/sent lifecycle; schedules add/claim (two
    concurrent claims return the job once and advance it once); usage totals;
  - migration: build a populated temp SQLite DB, migrate, verify row counts,
    ids/seq ordering, message content, memory search, outbox/schedules; run
    migration twice and assert idempotence; a SQLite source with duplicate
    memory content or FK orphans is refused with no target writes.
- CI `.github/workflows/ci.yml` `check` job adds a `postgres:15-alpine`
  service (database `erza`, health check) and sets `POSTGRES_URL` so the suite
  runs there. Local command for the same: `docker run -e POSTGRES_DB=erza -e
  POSTGRES_PASSWORD=erza -p 5432:5432 postgres:15-alpine` with
  `POSTGRES_URL=postgres://postgres:erza@localhost:5432/erza`.
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D
  warnings`, `cargo test --workspace --offline`, and release builds of
  `erza-cli` / `erza-ui` remain the guardrails.

### 8. Docs

- Update `docs/architecture/persistence.md` (backend selection, trait seam,
  Postgres schema/search/migration) and `docs/scale-out-plan.md` (P12.3 status,
  decisions/risks), and add the worklog entry per `agent.md`.

## Calls I made

- **Approach A** per the user's final choice: sync trait, sync `postgres`
  client, bounding the connect timeout.
- **No VPS Postgres StatefulSet in P12.3**: `POSTGRES_URL` targets a local
  docker instance in dev/CI, an in-cluster/external instance when one is
  provisioned; the shared VPS capacity rule stands.
- **RollingUpdate/PDB live in an opt-in Kustomize component** rather than in
  `base`, because base is shared by the SQLite-only overlays; switching base
  directly would roll SQLite pods and block node drains on the 1-replica
  staging overlay. This refines the earlier "edit base" instruction for
  safety.
- **Scheduled jobs are claimed atomically** (`claim_due_schedules`, replacing
  `due_schedules` + `mark_schedule_ran`) so two replicas cannot run the same
  job twice; a crash between claim and run skips one interval.
- **Runtime Postgres failures are bounded and reconnect lazily**: connect
  timeout, statement/lock timeouts, reconnect only when the client is absent
  or closed before a new statement; failed statements are not retried. The
  sync client runs on a dedicated worker thread because `postgres` drives its
  own Tokio runtime and cannot be called from inside the daemon's runtime.
- **Fail-fast backend selection**: set `POSTGRES_URL` means Postgres is
  required; unset means SQLite. No silent fallback.
- **Plain TCP only** for Postgres in P12.3 (no TLS connector dependency);
  managed TLS endpoints are a follow-up.
- **Migration is explicit, quiescent-source, and append-only** (`ON CONFLICT
  DO NOTHING`, source untouched, no auto-run), preserving ids and sequence
  numbers. Preflight refuses duplicate memory content or FK orphans rather
  than silently dropping rows.
- **Postgres keyword search via `to_tsvector('simple')` GIN + `ts_rank`**, with
  the existing `ILIKE` fallback; a query with no usable terms returns empty;
  semantic/hybrid ranking stays the shared trait default.
- **Timestamps remain Unix-second `BIGINT`**, avoiding struct/API changes.
- **Workspace sharing is out of scope** for P12.3's storage switch.

## What's left to the builder

- Choose the exact `postgres` crate version compatible with the workspace's
  MSRV/toolchain and update `Cargo.lock` (requires one online fetch).
- Decide the concrete schema-DDL constant layout and shared helper between
  `PostgresStorage::open` and `migrate_sqlite_to_postgres`.
- Pick the exact timeout constants/values and error-message wording.
- Structure the per-table copy/preflight/verification in `migrate.rs` and its
  `MigrationReport` fields.
- Wire the Postgres service container in CI and keep local/offline behaviour
  unchanged.
- Write the plan and implement it test-first, updating docs and the worklog.

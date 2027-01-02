# Persistence

## Backends

Storage sits behind the synchronous `Storage` trait in
`erza-storage::storage`; callers hold `Arc<dyn Storage>` (see ADR-0002's
re-implementation clause).

- **SQLite (default)** — `SqliteStorage`: bundled `rusqlite`, one database per
  profile data dir (`<data_dir>/erza.db`), WAL mode, foreign keys on, busy
  timeout 5s. Schema v3 is created/upgraded idempotently on open (`PRAGMA
  user_version = 3`; v2 adds `run_turns`, v3 adds `audit_log`). Existing v1/v2
  databases upgrade in place without touching prior data. Used whenever
  `POSTGRES_URL` is unset, empty, or whitespace-only.
- **PostgreSQL** — `PostgresStorage`: selected when `POSTGRES_URL` is set and
  non-empty. There is no silent fallback: an unreachable/malformed Postgres URL
  fails startup/doctor instead of writing to SQLite.

`POSTGRES_URL` is never printed or logged (it may contain a password); errors
name the environment variable only. The sync `postgres` client runs on a
dedicated `erza-postgres` worker thread behind an `mpsc` channel because the
client drives its own Tokio runtime internally. Connect timeout is 5s; sessions
set `statement_timeout = '30s'` and `lock_timeout = '5s'`. Client-side network
bounds keep a partitioned/blackholed server from blocking a turn indefinitely:
`tcp_user_timeout = 30s` (a no-op where `TCP_USER_TIMEOUT` is unsupported) and
TCP keepalives (idle 30s, interval 10s, 3 retries) for dead peers. A failed statement
is returned to the caller and never retried. The worker drops and reconnects
the client only for transport/connection errors (closed connection, I/O
errors, SQLSTATE class `08`, or `57P01`/`57P02`/`57P03`); database/application
errors (constraint violations, `NotFound`, `InvalidInput`, ordinary SQLSTATE
errors) keep the healthy connection. Postgres uses plain TCP (`NoTls`); TLS is
not wired into the `postgres` driver in this build, so managed endpoints that
require TLS are unsupported until a verified TLS connector is added (the
`rustls` crates cached locally are for the HTTP client only). Non-UTF-8
`POSTGRES_URL` values also fail fast naming the variable only.

## Schema

Both backends share the same logical schema:

| Table | Purpose |
|---|---|
| `profiles` | Agent profiles (`profile_id` PK) — storage is profile-namespaced from day one |
| `sessions` | id (uuid), profile FK, title, created/updated |
| `messages` | session FK (CASCADE), role, content, `tool_calls_json`, tool_call_id, name, per-session `seq` |
| `tool_calls` | call id PK, session FK, tool name, arguments JSON, result, is_error |
| `usage_records` | provider/model + prompt/completion/total tokens per completion |
| `memory_items` | profile FK, category, content, source session, timestamps; exact-duplicate content deduped |
| `memory_fts` (SQLite) / `idx_memory_fts` (Postgres) | keyword search index over memory content |
| `outbox_events` | transactional outbox events (`session.created`, `memory.added`, `run.completed`) |
| `scheduled_jobs` | interval schedules and their next/last run times |
| `run_turns` | daemon `/run` idempotency claims/results keyed by `(session_id, turn_seq)`, session FK CASCADE |
| `audit_log` | append-only security audit events (no session FK so rows survive session deletion), redacted `detail_json`, indexed by profile/created and profile/event type |

Postgres column types mirror the SQLite values with Unix-second `BIGINT`
timestamps, `BOOLEAN` for flags, `BIGSERIAL` ids for `messages` and
`usage_records`, `UNIQUE(session_id, seq)` on `messages`, and
`UNIQUE(profile_id, content)` on `memory_items`; `schema_migrations` records
versions 1, 2, and 3 (v2 adds `run_turns`, v3 adds `audit_log`; applied
idempotently on open so existing databases upgrade in place). Indexes on `(session_id, seq)`,
`(profile_id, updated_at)` for sessions and memory, and `(status, claimed_at)`
for `run_turns` match SQLite, plus a GIN expression index on
`to_tsvector('simple', memory_items.content)`.

## Daemon `/run` turn idempotency

`POST /run` accepts an optional `turn_seq` (`> 0`; requires `session_id`, else
400). Without it behavior is unchanged (append + run, new session allowed).
With `(session_id, turn_seq)` the daemon atomically claims a `run_turns` row:

- first claim inserts `pending` (`(session_id, turn_seq)` primary key) and runs
  the agent; success stores the exact JSON response (`completed`) and later
  duplicates (including after daemon restart) replay it without appending
  messages or calling the model;
- a concurrent duplicate sees `pending` and returns `409 Conflict` rather than
  executing twice;
- a failed turn deletes the `pending` claim (never cached) so Temporal/HTTP
  retries can execute again;
- a pending claim older than 3600s (`RUN_TURN_STALE_SECS`) may be reclaimed
  after a daemon crash.

## Memory model

Conversation history (`messages`) and long-term memory (`memory_items`) are
separate concepts. Retrieval (`search_memory`) returns at most N hits; the
prompt builder injects only those hits. SQLite uses FTS5 MATCH (LIKE
fallback); Postgres uses `to_tsquery('simple', 'term1 | term2 | ...')` with
`ts_rank` and the same LIKE/ILIKE fallback when no FTS rows match. A query
with no usable terms (tokens shorter than 3 chars) returns empty, matching
SQLite. CLI: `erza memory add|list|search|delete`. `search_memory_semantic`
(local TF-IDF) and `search_memory_mode` (keyword/semantic/hybrid) are shared
default trait methods, so both backends return top-k hits without a vector DB
in P12.3; a future provider can sit behind the same seam.

## Schedules and outbox

`claim_due_schedules` atomically selects enabled jobs due at `now_ts` and
advances `last_run_at` / `next_run_at` in the same statement
(`UPDATE ... RETURNING` for SQLite; `FOR UPDATE SKIP LOCKED` CTE for
Postgres), so two replicas cannot run the same scheduled job twice. A crash
between claim and run skips that interval. Outbox enqueue/write pairing
(session+`session.created`, memory+`memory.added`) happens in one transaction
on both backends.

## SQLite → Postgres migration

`erza storage migrate [--sqlite <path>]` (requires `POSTGRES_URL`) copies an
existing SQLite database into Postgres. The source must be **quiescent**:
stop the daemon and CLI writers, migrate, then set `POSTGRES_URL` and start
again. The source is opened read-only and never modified or deleted.

Preflight runs before any Postgres writes and refuses with a count report when
the source has duplicate `memory_items (profile_id, content)` groups, duplicate
`messages (session_id, seq)` pairs, or foreign-key orphans (sessions→profiles,
messages/tool_calls/usage→sessions, memory_items→profiles,
run_turns→sessions). Copy runs in one transaction in FK order (`profiles`,
`sessions`, `run_turns`, `messages`, `tool_calls`, `usage_records`,
`memory_items`, `outbox_events`, `scheduled_jobs`, `audit_log`), preserves
primary keys and `seq`, uses bare `ON CONFLICT DO NOTHING` for idempotence
(including target conflicts on non-PK unique keys), and advances the
`messages`/`usage_records`/`audit_log` identity sequences. Older SQLite sources
without `run_turns` or `audit_log` are accepted (source 0). After commit,
target counts must be >= source counts
(`TableMigration` reports source/inserted/target). Migration never runs
automatically and executes on a dedicated thread so the sync `postgres`
client's runtime never nests inside the CLI's async runtime.

## Isolation and k8s rollout

Erza's data dir/DB is created by `erza init` and never shared with Sana.
Deleting a session cascades to its messages/tool calls/usage. `*.db*` files
are git-ignored and must never be committed.

Kubernetes base remains SQLite-safe (`Recreate`, PDB `maxUnavailable: 1`).
`deploy/k8s/components/postgres-storage/` is an opt-in Kustomize component
that sets `replicas: 2`, `RollingUpdate` (`maxUnavailable: 1`, `maxSurge: 1`),
adds `POSTGRES_URL` from Secret `erza-postgres-url` key `url`, and tightens the
PDB to `minAvailable: 1`. The Secret is created out-of-band; no overlay
includes the component until a Postgres endpoint is provisioned.

RWO PVC caveat: the base PVC `erza-data` is `ReadWriteOnce`, and the component
does not change it. With `replicas: 2` and `RollingUpdate` on a multi-node
cluster, the surge pod can be scheduled on another node while the old pod
still holds the RWO volume, blocking rollout (and two steady replicas on
different nodes cannot both mount it). Multi-node rollout requires RWX storage
or node affinity pinning both replicas to one node (or `Recreate` single-node);
the workspace PVC also holds skills/workspace files, not only the SQLite file,
so move shared state to object storage/RWX before multi-node replicas.

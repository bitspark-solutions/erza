# Phase 7 Residual Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Finish the three remaining Phase 7 security/reliability items: an append-only audit log with retention/query CLI, a daemon approval queue over the authenticated loopback API, and an opt-in OS-level shell sandbox (bubblewrap) that fails closed.

**Architecture:** Audit events live in a new schema v3 `audit_log` table on SQLite and Postgres behind `Storage` methods, written by the agent loop after every tool dispatch and exposed through `erza audit list|prune` plus daemon retention. The tool approval callback becomes async so the daemon can enqueue pending approvals in memory and block only the requesting turn future; `GET /approvals` and `POST /approvals/{id}` expose the queue on the existing loopback+token API. Shell execution gains `SandboxMode::Bwrap`, wrapping `run_command` in bubblewrap with a read-only root, isolated `/dev`, `/proc`, `/tmp`, and a read-write bind of the workspace, failing closed if unsupported.

**Tech Stack:** Rust workspace, `rusqlite`/`postgres` sync `Storage`, `tokio`, `axum`, `async-trait`, `clap`, bubblewrap (Linux, optional runtime dependency).

**Spec:** `docs/roadmap.md` Phase 7 row and `docs/architecture/security.md` residual risks; `docs/architecture/tool-runtime.md`; `docs/architecture/persistence.md`.

## Global Constraints

- Keep the daemon loopback-only (`127.0.0.1`) and require `x-erza-token` on every non-`/health` route.
- Never print/log secrets (`POSTGRES_URL`, tokens, API keys); audit details must store only redacted, truncated argument summaries.
- Keep config defaults backward-compatible: older `config.toml` files without new fields must still load.
- SQLite and Postgres schema changes are idempotent upgrades from earlier versions; migration from older SQLite sources must still work without `audit_log`.
- No silent fallback: if `shell_sandbox = "bwrap"` is configured and bubblewrap is unavailable/unsupported, `run_command` must return a tool error and never execute unsandboxed.
- Work directly on `main` per repo convention; append-only worklogs; update roadmap/docs after verified behavior.

## Review Focus

1. Approval timeout, deny, run cancellation, and daemon shutdown must resolve pending waiters; `/run` must not hang indefinitely and pending approvals must not leak.
2. Audit `detail_json` must remain valid JSON after redaction/truncation; deleting a session must not delete prior audit rows; prune must only affect the requested profile and cutoff.
3. `shell_sandbox = "bwrap"` on Windows or without a working `bwrap` must fail closed; argv/command names must never be shell-interpolated through the wrapper.
4. Old configs and old SQLite/Postgres schemas must upgrade idempotently; Postgres migration must copy `audit_log` when present and tolerate absent source table.
5. Approval summary/audit details must not leak secrets; unauthorized `/approvals` requests must get 401.

---

### Task 1: Audit log storage (schema v3, SQLite + Postgres, migration)

**Files:**
- Create: `crates/erza-storage/src/audit.rs`
- Modify: `crates/erza-storage/src/lib.rs`, `crates/erza-storage/src/db.rs`, `crates/erza-storage/src/storage.rs`, `crates/erza-storage/src/postgres.rs`, `crates/erza-storage/src/migrate.rs`
- Test: unit tests in `audit.rs` / `db.rs`; `crates/erza-storage/tests/postgres.rs`; existing migration tests in `migrate.rs`/`tests/postgres.rs`

**Interfaces:**
- Produces:
  - `pub struct AuditEntry { pub id: i64, pub profile_id: String, pub session_id: Option<String>, pub event_type: String, pub tool_name: Option<String>, pub call_id: Option<String>, pub detail: serde_json::Value, pub created_at: i64 }`
  - `pub struct NewAuditEvent { pub profile_id: String, pub session_id: Option<String>, pub event_type: String, pub tool_name: Option<String>, pub call_id: Option<String>, pub detail: serde_json::Value }` with `NewAuditEvent::new(profile_id, event_type)`, `.session(id)`, `.tool(name, call_id)`, `.detail(value)`.
  - `pub struct AuditQuery { pub event_type: Option<String>, pub tool_name: Option<String>, pub since_ts: Option<i64>, pub limit: usize }` (`Default`: `limit = 100`).
  - `Storage::append_audit_event(&self, event: &NewAuditEvent) -> Result<i64>`
  - `Storage::list_audit_log(&self, profile_id: &str, query: &AuditQuery) -> Result<Vec<AuditEntry>>`
  - `Storage::prune_audit_log(&self, profile_id: &str, before_ts: i64) -> Result<u64>`
- Schema v3 `audit_log`: `id` (`INTEGER PRIMARY KEY AUTOINCREMENT` / `BIGSERIAL`), `profile_id TEXT NOT NULL`, `session_id TEXT`, `event_type TEXT NOT NULL`, `tool_name TEXT`, `call_id TEXT`, `detail_json TEXT NOT NULL DEFAULT '{}'`, `created_at INTEGER/BIGINT NOT NULL`; indexes `(profile_id, created_at DESC, id DESC)` and `(profile_id, event_type, created_at DESC)`. No FK/cascade to sessions (audit survives session deletion). SQLite `SCHEMA_VERSION = 3`; Postgres records migration version 3; idempotent `CREATE TABLE IF NOT EXISTS`.
- Postgres `migrate.rs`: add `copy_audit_log` returning zero row for sources without `audit_log`; preserve ids; `ON CONFLICT DO NOTHING`; advance `audit_log` id sequence.

- [ ] Write failing SQLite tests: append returns id; list orders newest first, filters by `event_type`, `tool_name`, `since_ts`, honors `limit`; prune deletes only matching profile rows with `created_at <= before_ts`, returns deleted count; deleting a session leaves audit rows; v2 SQLite DB upgrades to v3 preserving existing data/idempotent reopen.
- [ ] Run `cargo test -p erza-storage --offline` and confirm failures are missing modules/methods.
- [ ] Implement `audit.rs`, export types, add v3 schema to SQLite/Postgres, implement trait methods on both backends (Postgres worker closures clone owned inputs; serialize `detail` as JSON string, parse with `unwrap_or(Value::Null)`).
- [ ] Add Postgres integration test (skips without `POSTGRES_URL`) covering append/list/filter/prune and `truncate()` includes `audit_log`; extend migration test source to include audit row if fixture exists and assert target count.
- [ ] Run `cargo test -p erza-storage --offline`; expect all unit tests pass.

### Task 2: Agent audit recording, config, CLI query/prune, daemon retention

**Files:**
- Modify: `crates/erza-core/src/config.rs`, `crates/erza-agent/src/loop_engine.rs`, `apps/erza-cli/src/main.rs`, `config/erza.toml.example`
- Test: `crates/erza-agent/src/loop_engine.rs` tests; `crates/erza-cli/src/main.rs` unit tests; `apps/erza-cli/tests/` CLI test

**Interfaces:**
- Config `runtime.audit_retention_days: u64` default `90`, validated `>= 1`; included in `redacted_summary`.
- Agent loop after every `ToolRegistry::dispatch` appends `tool.call` audit event with `session_id`, `tool_name = call.name`, `call_id = call.id`, detail `{"is_error": out.is_error, "arguments_summary": redact_secrets(args).chars().take(300).collect::<String>()}` (ignore storage failure like existing `record_tool_call`).
- CLI: `Command::Audit { action: AuditAction }` with `List { limit: usize (#[arg(long, default_value_t = 100)]), event_type: Option<String>, tool: Option<String>, json: bool }` and `Prune { older_than_days: u64 }`. `cmd_audit` prints entries (`id created_at event_type tool=... session=... detail=...`) or `serde_json` array with `--json`; prune cutoff helper `retention_cutoff(now_secs, days) -> i64` using `saturating_sub(days.saturating_mul(86_400))`, calls `prune_audit_log`, prints removed count.
- Daemon startup calls `storage.prune_audit_log(profile_id, retention_cutoff(now, audit_retention_days))`; scheduler loop also prunes at most once per 24h (`last_prune` local variable).

- [ ] Write failing agent test: tool call creates an `audit_log` entry via `storage.list_audit_log` with tool name/call id/session and redacted args summary (use a secret marker in args to assert redaction).
- [ ] Write failing config tests for default `audit_retention_days == 90`, parse override, validation rejects 0, old minimal TOML still parses.
- [ ] Write failing CLI/e2e test: run mock `WRITE_DEMO` (write pre-approved) then `erza audit list --json` shows `tool.call` for `write_file`; `erza audit prune --older-than-days 0` removes it and subsequent list is empty.
- [ ] Implement config field + validation + summary + example config; implement loop audit call; implement CLI command and retention helper/prune.
- [ ] Run targeted tests then `cargo test --workspace --offline`.

### Task 3: Async approver seam + daemon approval queue API

**Files:**
- Modify: `crates/erza-tools/src/registry.rs`, `crates/erza-tools/src/lib.rs`, `crates/erza-core/src/config.rs`, `apps/erza-cli/Cargo.toml`, `apps/erza-cli/src/main.rs`
- Create: `apps/erza-cli/src/approvals.rs`
- Test: `registry.rs` tests, `approvals.rs` unit tests, `apps/erza-cli/tests/daemon.rs` (replace old prompt-rejection test with approval e2e); config tests

**Interfaces:**
- `#[async_trait] pub trait Approver: Send + Sync { async fn approve(&self, tool: &str, summary: &str) -> bool; }`; `ToolContext.approver: Option<Arc<dyn Approver>>`; `ToolContext::with_approver(Arc<dyn Approver>)`; `dispatch` awaits `approver.approve(name, &summary).await`.
- CLI `StdinApprover` implements `Approver` using `tokio::task::spawn_blocking` for the existing stderr prompt/stdin `[y/N]` behavior; `tool_context(cfg)` keeps installing it only for `approval_mode="prompt" && !allow_write_tools`.
- Config `runtime.daemon_approval_timeout_secs: u64` default `60`, validated `>= 1`.
- `approvals.rs`:
  - `pub enum ApprovalOutcome { Approved, Denied, TimedOut }`
  - `pub struct PendingApproval { id, tool, summary, requested_at, expires_at }` (`Serialize`, `Clone`)
  - `pub struct ApprovalQueue { timeout_secs: u64, pending: Mutex<HashMap<String, (PendingApproval, oneshot::Sender<bool>)>> }`; `new(timeout_secs)`, `request(&self, tool, summary) -> ApprovalOutcome` (inserts pending, awaits `oneshot` with `tokio::time::timeout`, removes pending on all exits, timeout/closed => `TimedOut`), `list_pending() -> Vec<PendingApproval>` sorted by `requested_at, id`, `resolve(&self, id, approved) -> bool` (remove + send; false if unknown/expired), `deny_all()` for shutdown, `len()`.
  - `pub struct QueueApprover { queue: Arc<ApprovalQueue>, storage: Arc<dyn Storage>, profile_id: String }` implements `Approver`: calls `queue.request`, appends `approval.decision` audit event with detail `{"outcome": "approved|denied|timeout"}`, returns `outcome == Approved`.
- Daemon: remove `validate_daemon_approval` fail-fast; build daemon agent via `build_agent_with_tool_context` where prompt mode installs `QueueApprover` (never stdin). `DaemonState` holds `approvals: Arc<ApprovalQueue>`. Routes: `GET /approvals` (auth required) -> `{"approvals": [...]}`; `POST /approvals/{id}` body `{"approved": bool}` (auth required) -> 200 resolved / 404 unknown / 401 unauthorized. On shutdown call `approvals.deny_all()`. Health includes `"approvals_pending": n`.
- Existing CLI `build_agent` signature can remain for run/chat; add `build_agent_with_tool_context(cfg, storage, no_stream, tool_ctx)`.

- [ ] Write failing registry tests for async allow/deny; write failing `ApprovalQueue` unit tests: pending listed, resolve approve/deny wakes waiter, timeout returns `TimedOut` and removes pending, unknown id resolve false, `deny_all` resolves false.
- [ ] Write failing config test for `daemon_approval_timeout_secs` default/validation.
- [ ] Replace `daemon_rejects_prompt_approval_without_stdin_block` with e2e `daemon_prompt_approval_queue_deny_then_approve`: config `approval_mode="prompt"`, short timeout; unauthenticated `GET /approvals` -> 401; run `WRITE_DEMO`, poll `/approvals`, deny first -> run completes 200 without creating `scenario-output.txt`; second run approve -> 200 and file exists with scenario content; verify audit has `approval.decision` maybe via CLI or storage.
- [ ] Run tests (watch red), implement async seam + CLI adapter + queue + endpoints/wiring, run targeted tests and full workspace tests.

### Task 4: Opt-in bubblewrap shell sandbox (fail closed)

**Files:**
- Modify: `crates/erza-core/src/config.rs`, `crates/erza-tools/src/registry.rs`, `crates/erza-tools/src/lib.rs`, `crates/erza-tools/src/builtin.rs`, `apps/erza-cli/src/main.rs`, `config/erza.toml.example`, `Dockerfile`
- Test: `builtin.rs` unit tests, `config.rs` tests

**Interfaces:**
- Config `runtime.shell_sandbox: String` default `"none"`, allowed `"none" | "bwrap"`, validation rejects other values; env override `ERZA_SHELL_SANDBOX` (non-empty); included in summary.
- `pub enum SandboxMode { None, Bwrap }` in `erza-tools` with `parse(&str) -> Option<SandboxMode>`, `as_str(&self) -> &'static str`; `ToolContext.sandbox: SandboxMode` (default `None`), `ToolContext::with_sandbox(mode)`; CLI `base_tool_context` wires config value.
- `builtin.rs`: pure helper `fn build_invocation(mode: SandboxMode, workspace: &Path, cwd: &Path, command: &str, argv: &[String]) -> Result<(String, Vec<String>), String>`:
  - `None` => `(command, argv)`
  - `Bwrap` on non-Linux => `Err("shell_sandbox=\"bwrap\" requires Linux")`
  - `Bwrap` on Linux => `("bwrap", ["--die-with-parent", "--unshare-all", "--new-session", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--bind", workspace, workspace, "--chdir", cwd, "--", command, ...argv])`.
  - `RunCommand::execute` uses helper; helper error becomes `ToolOutput::error` before spawn (fail closed). Dockerfile runtime installs `bubblewrap` alongside curl.

- [ ] Write failing config tests: default `"none"`, parses `"bwrap"`, rejects `"firejail"`/invalid, old TOML default.
- [ ] Write failing tools tests: `SandboxMode::parse/as_str`; `build_invocation(None)` passthrough; on Linux `build_invocation(Bwrap)` exact wrapper argv/bind/cwd/command tail; on non-Linux returns error; `ToolContext` default sandbox none. Add Linux-only integration test skipped unless `bwrap --version` and a trivial `bwrap --ro-bind / / /bin/true` succeed, verifying `run_command` works or fails closed.
- [ ] Implement config, SandboxMode/ToolContext wiring, helper in RunCommand, Dockerfile package + docs.
- [ ] Run targeted tests then full workspace tests.

### Task 5: Docs truth-up, verification, worklog, Notion mirror, memory/graph refresh

**Files:**
- Modify: `docs/roadmap.md`, `docs/architecture/security.md`, `docs/architecture/tool-runtime.md`, `docs/architecture/persistence.md`, `docs/decisions/0007-approvals-and-shell-tool.md` (note daemon API approval channel and bwrap option)
- Create: `worklogs/2027-01-02_<HHMMSS>_phase7-residual-hardening.md` and `docs/superpowers/plans/` not needed (plan in `.plan/` per repo convention)

- [ ] Update docs to reflect implemented behavior, remaining limits, and exact verification evidence.
- [ ] Run full verification: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `cargo test --workspace --offline`, `cargo build --release -p erza-cli --offline` (plus `erza-ui` if time), Postgres tests if `POSTGRES_URL` available.
- [ ] Write append-only worklog with required UTC header and What/Findings/Next sections; mirror to Notion "Erza - Worklogs" child page.
- [ ] Refresh Graphify (`graphify_build` path `/app/workspaces/erza`) and store durable status memory in Mem0 (`project: erza`).
- [ ] Commit and push directly to `main` per repo practice.

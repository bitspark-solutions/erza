2027-01-02 06:39:05_UTC_phase 7 residual hardening

## What was done

- Completed the remaining Phase 7 security/reliability items (plan:
  `.plan/2027-01-02_phase7-residual-hardening.md`):
  - **Audit log:** schema v3 `audit_log` on SQLite and Postgres (append-only
    API, no session FK so evidence survives session deletion), with
    `NewAuditEvent`/`AuditQuery`/`AuditEntry` and
    `Storage::{append_audit_event,list_audit_log,prune_audit_log}` including
    profile-scoped retention pruning. SQLite→Postgres migration copies it
    (older sources without `audit_log` accepted).
  - **Audit recording + CLI/retention:** agent loop appends redacted/truncated
    `tool.call` events after every dispatch; daemon approval decisions append
    `approval.decision`; `runtime.audit_retention_days` (default 90, >=1) drives
    daemon startup + daily-at-most pruning; `erza audit list
    [--event-type] [--tool] [--limit] [--json]` and `erza audit prune
    --older-than-days N`.
  - **Daemon approval queue:** `Approver` is now async
    (`erza_tools::Approver`); CLI keeps stdin/stderr approval; daemon prompt
    mode installs a `QueueApprover` instead of failing at startup. Authenticated
    loopback routes `GET /approvals` and `POST /approvals/{id}`
    (`{"approved": bool}`); `runtime.daemon_approval_timeout_secs` (default 60,
    >=1) denies on timeout; deny/shutdown resolve waiters; `/health` reports
    `approvals_pending`.
  - **OS-level shell sandbox:** `runtime.shell_sandbox = "none" | "bwrap"`
    (default `none`, env override `ERZA_SHELL_SANDBOX`); `bwrap` wraps
    `run_command` on Linux with read-only root, isolated `/dev`, `/proc`,
    `/tmp`, rw workspace bind, `--die-with-parent --unshare-all --new-session`;
    fails closed off-Linux/unavailable. Dockerfile runtime installs
    `bubblewrap`.
- Docs updated: `docs/roadmap.md` (Phase 7 done), `docs/architecture/
  security.md`, `tool-runtime.md`, `persistence.md`, ADR-0007 addendum,
  `docs/production-checklist.md`, `config/erza.toml.example`.

## Findings

- Real Postgres integration tests (16, including new audit log + migration
  coverage) passed against an ephemeral `postgres:15-alpine` container on Kiri
  (port 55432, removed after run).
- Host is Windows, so the Linux `bwrap` invocation is covered by argv unit tests
  and the non-Linux fail-closed test; actual bubblewrap execution was not
  exercised on this host. It also depends on host/container user namespaces.
- Audit rows deliberately have no session FK; `delete_session` leaves audit
  history intact while session-owned data still cascades.
- `erza init` now serializes the new runtime fields into generated
  `config.toml`; older config files still load with defaults.

## Verification evidence

- `cargo fmt --all -- --check` clean.
- `cargo clippy --workspace --all-targets --offline -- -D warnings` clean.
- `cargo test --workspace --offline` all green (`TEST_EXIT=0`): agent 15, CLI
  unit 13 + collab 8 + daemon 7 + e2e 5 + scenarios 5 + storage_cli 5, core 11,
  llm 9, storage unit 13 + audit 3 + postgres 16 + run_turns 5, tools 13,
  erza-ui 8.
- Real Postgres run (`POSTGRES_URL` set against ephemeral Postgres 15):
  `cargo test -p erza-storage --test postgres --offline` 16 passed.
- `cargo build --release -p erza-cli -p erza-ui --offline` succeeded.

## Next steps

- Remaining phases: Phase 11 (MCP/plugins/subagents/browser/multi-profile UX;
  owner/trigger-scoped) and Phase 12 P12.2–P12.9 (cluster apply/rollout,
  workspace sharing/TLS, P12.4 compose e2e, P12.5–P12.9).
- If shell sandboxing is required in production, enable
  `runtime.shell_sandbox = "bwrap"` in a Linux environment that permits user
  namespaces and verify a real `run_command` under it.
- Notion mirror: create child page under "Erza - Worklogs" for this file.

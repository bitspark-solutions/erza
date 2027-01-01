2027-01-01 06:11:14_UTC_parallel completion phase3-7-10-p12

## What was done

Ran four isolated-worktree subagents in parallel and integrated their commits
onto `main` (with manual conflict resolution between CLI cancellation,
Phase 10 collab send, and P12 idempotency changes):

- **Phase 3 complete (cancellation + tests):**
  - `crates/erza-agent/src/loop_engine.rs`: cancellation now checked before
    appending user input, selects on cancellation while awaiting stalled
    stream events, robust already-cancelled watch handling; tests for
    cancellation before start / streaming / non-streaming race and
    `max_turns` / `max_tool_calls_per_turn` caps.
  - `apps/erza-cli/src/main.rs`: signal watcher cancels `erza run`/`chat`
    active turns; daemon shutdown watch cancels active `/run` (503) and
    scheduler jobs; chat remains usable after a cancelled turn.
- **Phase 7 hardening (remaining gaps still documented):**
  - Daemon fails fast at startup for `approval_mode="prompt"` without
    `allow_write_tools=true`; never installs stdin approver.
  - CI `audit` job runs `cargo audit` (installs cargo-audit).
  - Cross-platform shell timeout+kill test; daemon e2e tests for `/health`
    limits, 429 throttling, structured access log, Unix graceful shutdown and
    active-run cancellation; updated `docs/architecture/security.md`.
- **Phase 10 live send path complete in code/tests:**
  - New `erza collab send <kind> <title> [--description] [--criterion]`
    (refuses `dry_run=true`, resolves kind token env, bearer POST, 30s timeout,
    redirects disabled, 2xx success, bounded redacted errors, JSON summary);
    `collab plan` stays always-dry-run.
  - `apps/erza-cli/tests/collab.rs`: loopback HTTP tests for Sana/ClickUp/GitHub
    send + dry-run/missing-token/non-2xx redaction; outbox `events dispatch
    --url` success/auth/attempts/dead-letter-at-5/invalid-endpoint tests.
  - Updated `docs/architecture/collaboration.md`.
- **P12.4 idempotency + continue-as-new:**
  - Storage schema v2 (`run_turns` table, SQLite `user_version=2`, Postgres
    `schema_migrations` v2, idempotent upgrades, migration copy/preflight);
    trait methods `claim_run_turn`/`complete_run_turn`/`release_run_turn`
    with atomic claims, completed replay, pending->409, failure release,
    3600s stale reclaim, session FK cascade.
  - Daemon `/run` accepts optional `turn_seq` (>0, requires `session_id`),
    replays exact JSON response, 409 on concurrent pending, releases claim on
    failure/429/cancel; omitted behavior unchanged.
  - Go `RunTurn` sends `turn_seq`; ChatWorkflow continues-as-new after 100
    turns carrying `Turns`/`LastTurnSeq`/`LastPrompt`/`LastResult`, covered by
    Temporal test-suite test. Updated `deploy/temporal/README.md`.
- **P12.3 deferred review minors:**
  - Postgres worker reconnects only on transport/connection errors (keeps
    healthy client on app errors) with classifier tests.
  - Non-UTF-8 `POSTGRES_URL` fails naming variable; `erza init` prints selected
    backend; stale SQLite-only comments fixed; RWO PVC multi-node caveat
    documented; migration/doctor/init/daemon credential/test gaps filled.
  - TLS connector not available in offline Cargo cache; documented plain-TCP
    `NoTls` limitation in `docs/architecture/persistence.md`.
- **Phase 13 UI tests:** 8 display-free helper unit tests added in
  `apps/erza-ui/src/main.rs` (URL/endpoint building, JSON decode, transcript/
  session formatting, CLI fallback resolution/forwarding); behavior unchanged.
- **Docs reconciled:** `docs/roadmap.md`, `docs/scale-out-plan.md`,
  `docs/decisions/0009-sdk-decision.md`, `docs/production-checklist.md`,
  architecture docs, and handoff updated. Phase 11 remains owner/spec-scoped
  (MCP/plugins/subagents/browser/multi-profile UX; browser deferred per
  ADR-0010). P12.2/P12.3 cluster rollout and P12.5-9 remain owner-resource
  blocked.

## Verification evidence

- `cargo fmt --all -- --check` clean.
- `cargo clippy --workspace --all-targets --offline -- -D warnings` clean.
- `cargo test --workspace --offline` all pass:
  - erza-agent 14, erza-cli unit 8, tests/collab 8, tests/daemon 7,
    tests/e2e 4, tests/scenarios 5, tests/storage_cli 5, erza-core 6,
    erza-llm 9, erza-storage unit 13, tests/run_turns 5, tests/postgres 15,
    erza-tools 8, erza-ui 8.
  - Unix-only daemon/CLI signal tests were compiled/formatted here but run in
    Linux CI (not executed on Windows).
- Postgres integration rerun with local `erza-pg-test` (POSTGRES_URL in env
  only, never printed): `cargo test -p erza-storage --test postgres --offline
  -- --test-threads=1` → 15 passed.
- Release builds `erza-cli` and `erza-ui` succeeded.
- Go worker: `gofmt -l .` clean, `go vet ./...`, `go test -count=1 ./...`,
  `go build ./...` pass (activities + workflows tests).
- Kustomize: dev/staging/prod render with real images and no `:placeholder`.
- `cargo audit` CI job added, YAML validated; cargo-audit not installed locally
  and not in offline cache, so the audit command itself was not run locally
  (not faked).

## Findings / limits

- Parallel worktrees integrated cleanly except expected conflicts in
  `apps/erza-cli/src/main.rs` and `tests/daemon.rs` (cancellation vs
  idempotency vs collab send); resolved by combining turn claim/semaphore/
  cancellation/replay-release branches and keeping both test suites.
- Local Docker build/bridge remains environment-broken; normal-Docker compose
  inter-container e2e still to run in CI/another host.
- Remaining honest gaps: Phase 7 interactive daemon approval channel,
  per-tool allowlists, audit-log table, OS sandboxing; Phase 11 MCP/plugins/
  subagents/browser/multi-profile UX (owner scope/external need); P12.2/P12.3
  cluster apply/rollout + workspace sharing + TLS connector; P12.4 normal
  Docker compose e2e; P12.5-9.

## Next steps

- Owner-resource gates: P12.2 cluster apply (k3s access + GHCR tag confirm),
  P12.3 Postgres endpoint + `erza-postgres-url` Secret + cluster rollout,
  Phase 10 live endpoints/tokens, P12.5+ capacity decision.
- Optional code follow-ups: Phase 7 residual approvals/allowlists/audit table/
  sandboxing; Phase 11 scoped features; P12.3 workspace sharing + TLS.

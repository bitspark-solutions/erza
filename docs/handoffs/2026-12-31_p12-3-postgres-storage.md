# Handoff prompt — Erza after P12.3 storage layer

Copy/paste the block below into a fresh session.

---

You are continuing work on **Erza** at `C:\Users\Mohsin\Projects\erza`
(Rust workspace, Git repo on `main`). Work on `main` directly; the user does
not want feature branches for this work.

## Current state (end of P12.3 storage layer)

- `main` is clean and pushed to `origin/main` at commit **`30ed199`**
  (`fix: address P12.3 review (migration thread, network bounds, conflict handling)`).
- P12.3 **storage layer** is complete and merged:
  - Sync `Storage` trait with `SqliteStorage` (default) and `PostgresStorage`
    selected by `POSTGRES_URL` (unset/empty → SQLite; set → Postgres, fail-fast,
    no silent fallback, never log/print URL value or password).
  - Atomic schedule claims via `claim_due_schedules` on both backends.
  - Explicit `erza storage migrate [--sqlite <path>]` (read-only quiescent
    source, preflight refuses duplicate `memory_items(profile_id, content)`,
    duplicate `messages(session_id, seq)`, and FK orphans before writes;
    single-transaction copy in FK order preserving ids/seq; bare
    `ON CONFLICT DO NOTHING`; identity sequence advance; count verification;
    runs on dedicated `erza-migrate` thread).
  - Postgres schema: BIGINT Unix-second timestamps, BIGSERIAL ids,
    `UNIQUE(session_id, seq)` messages, `UNIQUE(profile_id, content)` memory,
    GIN `to_tsvector('simple')` memory index.
  - Postgres sync client runs on dedicated `erza-postgres` worker thread;
    connect timeout 5s, `statement_timeout=30s`, `lock_timeout=5s`,
    client-side `tcp_user_timeout=30s` and keepalives idle 30s/interval 10s/
    3 retries. Plain TCP (`NoTls`) only in P12.3.
  - CLI selection/doctor wired; Postgres integration tests
    (`crates/erza-storage/tests/postgres.rs`, skip if `POSTGRES_URL` unset);
    CI `postgres:15-alpine` service step.
  - Opt-in Kustomize component
    `deploy/k8s/components/postgres-storage/` sets `replicas: 2`,
    RollingUpdate `maxUnavailable: 1`/`maxSurge: 1`, `POSTGRES_URL` from Secret
    `erza-postgres-url` key `url`, PDB `minAvailable: 1`. No overlay includes
    it yet; base manifests stay `Recreate` + PDB `maxUnavailable: 1`.
  - Docs updated: `docs/architecture/persistence.md`,
    `docs/scale-out-plan.md`.
  - Worklogs (append-only):
    `worklogs/2026-12-31_213737_p12-3-postgres-storage.md` and
    `worklogs/2026-12-31_215648_p12-3-review-fixes.md`.
- Reference docs:
  - Design: `docs/superpowers/specs/2027-01-01-p12-3-postgres-storage-design.md`
  - Plan: `docs/superpowers/plans/2027-01-01-p12-3-postgres-storage.md`
  - Architecture: `docs/architecture/persistence.md`
  - Roadmap/scale-out: `docs/scale-out-plan.md`, `docs/roadmap.md`
  - Hermes harness reference: `docs/hermes-harness-reference.md`
- Verification done at `30ed199`:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace --offline`
  - release builds `erza-cli` and `erza-ui`
  - `POSTGRES_URL` Postgres integration suite: 12 passed against local
    `postgres:15-alpine` container `erza-pg-test` on host port 55432
    (CI uses 5432; local 5432 was occupied). Local URL was
    `postgres://postgres:<local-test-password>@localhost:55432/erza`; do not
    print real credentials in logs/output.
- `tcp_user_timeout` is only applied by tokio-postgres on Linux; elsewhere
  keepalives are the client-side dead-peer detection.

## Important constraints / conventions

- On Windows PowerShell, use `$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"`.
- Run Cargo with `--offline` where possible; dependency cache is populated.
- No daemon route/loopback/token-auth changes as part of storage work.
- Never print or log `POSTGRES_URL` (may contain a password).
- Worklogs are append-only: create a NEW `worklogs/YYYY-MM-DD_HHMMSS_slug.md`
  with required header `YYYY-MM-DD HH:MM:SS_UTC_<title>`; never rewrite an
  existing entry. Mirror new entries to the Notion “Erza — Worklogs” page
  `https://app.notion.com/p/447e76c53fd381bb89cffd8651fcf938?pvs=204` via
  `notion-update-page` `insert_content` at end, and update local worklog file
  in git.
- Use the repo’s superpowers skills for planning/implementation/review
  workflows.
- Commit and push directly to `main` when work is complete (user request).

## Deferred minors from P12.3 review (available follow-ups, not blockers)

1. `crates/erza-storage/src/postgres.rs`: worker clears healthy client on
   app-level errors (`NotFound`, etc.) causing an unnecessary reconnect; could
   distinguish DB/application errors from transport errors.
2. `apps/erza-cli/src/main.rs`: non-UTF-8 `POSTGRES_URL` currently treated as
   unset via `env::var(...).ok()`; should fail naming `POSTGRES_URL`.
3. `erza init` still prints SQLite database path while Postgres is active;
   print selected backend/detail.
4. Test gaps: reconnect first-error assertion, migration id/seq/append/
   sequence-advance checks, doctor/init/daemon wrong-credential failure tests,
   migration skip notice when `POSTGRES_URL` unset.
5. Stale SQLite-only doc comments in `crates/erza-storage/src/schedules.rs`
   and `outbox.rs`.
6. Opt-in component keeps RWO PVC with `replicas: 2` + RollingUpdate; document
   multi-node rollout caveat (or use RWX/node affinity when multi-node).

## Remaining P12.3 operational work / likely next steps

1. P12.3 cluster rollout (operator prerequisites): provision a Postgres
   endpoint, create Secret `erza-postgres-url` with key `url`, opt an overlay
   into `deploy/k8s/components/postgres-storage`, then verify with
   `kubectl apply -k`, `kubectl rollout status deployment/erza-api`, and the
   exec-curl `/health` check. The VPS capacity may not fit full stack;
   workspace sharing for multi-replica runs is still open (`docs/scale-out-plan.md`
   §12–13).
2. Workspace sharing for multiple replicas: tool file access assumes one
   writer; options include per-session workspaces or task-affinity routing via
   Temporal workflow ownership (chat workflow = session owner).
3. Next roadmap phase after P12.3 verification: **P12.5** Temporal on k8s /
   ChatWorkflow production (shadow → cutover) and schedules → Temporal
   Schedules; see `docs/scale-out-plan.md` and ADR-0009 (Option B Go bridge is
   recorded; Option A native Rust SDK remains pending).
4. Potentially address deferred minors above if user prioritizes them.

## Asking the user to start

Before editing, inspect `docs/roadmap.md` / `docs/scale-out-plan.md` current
state and ask the user which next task they want (P12.3 rollout prerequisites
vs workspace sharing vs deferred minors vs P12.5 Temporal). For any new
creative/implementation work, follow the superpowers skill workflow and record
the outcome in a new append-only worklog mirrored to Notion.
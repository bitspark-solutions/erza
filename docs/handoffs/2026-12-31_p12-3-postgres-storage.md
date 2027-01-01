# Handoff prompt — Erza after P12.3 storage layer (updated for P12.2/P12.4 truth)

Copy/paste the block below into a fresh session.

---

You are continuing work on **Erza** at `C:\Users\Mohsin\Projects\erza`
(Rust workspace, Git repo on `main`). Work on `main` directly; the user does
not want feature branches for this work.

## Current state (2027-01-01 truth-up)

- P12.3 **storage layer** is complete and merged (base commit `30ed199`):
  - Sync `Storage` trait with `SqliteStorage` (default) and `PostgresStorage`
    selected by `POSTGRES_URL` (unset/empty → SQLite; set → Postgres, fail-fast,
    no silent fallback, never log/print URL value or password).
  - Atomic schedule claims via `claim_due_schedules` on both backends.
  - Explicit `erza storage migrate [--sqlite <path>]` (read-only quiescent
    source, preflight refuses duplicates/orphans, single-transaction copy,
    identity sequence advance, count verification, dedicated thread).
  - Postgres schema (BIGINT timestamps, BIGSERIAL ids, unique constraints, GIN
    FTS index), dedicated worker thread, timeouts/keepalives, `NoTls` only.
  - Postgres integration tests + CI service; opt-in Kustomize component
    `deploy/k8s/components/postgres-storage/` (not included in any overlay).
  - **Still pending:** cluster rollout (needs Postgres endpoint + Secret
    `erza-postgres-url` key `url`), workspace sharing for multi-replica runs,
    TLS follow-up, and deferred review minors (see below).
- **P12.2 staging manifests — repo work fixed, cluster apply pending/unverified:**
  - `deploy/k8s/base` + overlays `dev|staging|prod`; base keeps an intentional
    `:placeholder` and each overlay now overrides `images:` (dev → `erza:dev`,
    staging/prod → pinned `ghcr.io/bitspark-solutions/erza:<main-sha>`).
  - `kubectl kustomize` renders all three without `:placeholder`; CI has a
    render check rejecting placeholder images.
  - The earlier worklog `worklogs/2027-01-01_000000_p12-2-vps-apply.md`
    claimed a VPS apply/rollout/health check, but the overlay then rendered
    the non-existent `:placeholder` image, the plan checkboxes are unchecked,
    and no reproducible cluster evidence exists. Treat that apply as
    **unverified**; re-run
    `docs/superpowers/plans/2027-01-01-vps-k3s-staging-apply.md` against the
    cluster (with pinned image) before marking P12.2 done.
- **P12.4 Temporal Go worker — fixed, tested, CI-wired, locally verified:**
  - `deploy/temporal/go-worker/` code repaired: missing `workflows` import,
    `start` (`chat-{session_id}` ID + `ChatWorkflowInput`), `signal`
    (`UserMessage{prompt, turn_seq}` / `Cancel` + documented flags), `query`
    (`QueryWorkflow`), Dockerfile builds all four binaries. Controller:
    `deploy/temporal/README.md`.
  - Tests: `workflows/workflows_test.go` (Temporal test-suite: signal→run→query,
    duplicate ignore, failed-turn retry), `activities/activities_test.go`
    (httptest mapping/error). CI `go-worker` job runs gofmt/vet/test/build +
    Docker build.
  - Local verification 2027-01-01 (Go 1.22 container build/test; Temporal
    auto-setup 1.26.2 + PostgreSQL 16 + Erza mock daemon): start, signal turn 1,
    query Status/LastResult, worker restart preserves state, turn 2, duplicate
    ignored, Cancel → cancelled; daemon transcript/usage updated. Docker bridge
    networking was broken on the local host, so verification used host-network
    containers; committed compose inter-container path still needs a
    normal-Docker/CI e2e check.
  - **Residuals before P12.5:** daemon `POST /run` lacks `turn_seq` idempotency
    (activity retry can double-append), ChatWorkflow has no continue-as-new
    bound; Option A (native Rust SDK) remains pending (ADR-0009).
- **Truth-up docs (2027-01-01):** `docs/roadmap.md`,
  `docs/scale-out-plan.md`, `docs/decisions/0009-sdk-decision.md`,
  `docs/production-checklist.md`, architecture docs, P12.2 plan status, and
  new append-only worklog record the above honestly. Old P12.2/P12.4 worklogs
  remain in history as originally written; the new worklog supersedes their
  unverified claims.
- Reference docs:
  - Design/plan P12.3: `docs/superpowers/specs/2027-01-01-p12-3-postgres-storage-design.md`,
    `docs/superpowers/plans/2027-01-01-p12-3-postgres-storage.md`
  - Architecture: `docs/architecture/persistence.md`, `docs/scale-out-plan.md`,
    `docs/roadmap.md`
  - Hermes harness reference: `docs/hermes-harness-reference.md`
- Prior verification at `30ed199`: `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace --offline`, release builds `erza-cli`/`erza-ui`,
  Postgres integration suite (12 passed against local `erza-pg-test` on host
  55432; CI uses 5432). Never print credentials or `POSTGRES_URL`.
- `tcp_user_timeout` is only applied by tokio-postgres on Linux; elsewhere
  keepalives are the client-side dead-peer detection.

## Important constraints / conventions

- On Windows PowerShell, use `$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"`.
- Run Cargo with `--offline` where possible; dependency cache is populated.
- A Go toolchain exists at `C:\Users\Mohsin\sdk\go1.26.4\bin\go.exe` (not on
  PATH) and `golang:1.22-alpine` is available in Docker; Docker bridge
  networking/DNS and buildx registry proxy are unreliable on this host.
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

## Remaining work / next steps (owner-resource gates marked)

1. **P12.2 cluster apply (owner cluster access):** pin/confirm staging image
   tag, then follow `docs/superpowers/plans/2027-01-01-vps-k3s-staging-apply.md`
   (Secret `erza-daemon-token`, `kubectl apply -k deploy/k8s/overlays/staging`,
   rollout status, exec curl `/health`). Record reproducible evidence in a new
   worklog before marking P12.2 done.
2. **P12.3 cluster rollout (owner resources):** provision Postgres endpoint,
   create Secret `erza-postgres-url` key `url`, opt an overlay into
   `deploy/k8s/components/postgres-storage`, verify apply/rollout/exec health.
   Then workspace sharing (code workstream), TLS follow-up, and the deferred
   minors above.
3. **P12.4 follow-ups before P12.5:** add `turn_seq` idempotency on daemon
   `/run` (and thread it through `RunTurn`), add a continue-as-new history
   bound to ChatWorkflow, and run the committed compose e2e on normal Docker/CI.
4. **P12.5 (blocked on owner capacity decision + P12.2/P12.3):** Temporal on
   k8s, production ChatWorkflow shadow→cutover, schedules → Temporal Schedules;
   see `docs/scale-out-plan.md` §11–14 and ADR-0009.
5. **Phase 10 live send path (code):** implement Sana/ClickUp/GitHub dispatch
   with HTTPS outbox/dead-letter tests, then activate with owner-provided
   endpoints/tokens (`docs/production-checklist.md` §3).
6. **Other hardening (if prioritized):** Phase 3 cancellation wiring + cap
   tests; Phase 7 `cargo audit` CI, daemon `approval_mode="prompt"` guard,
   shell/shutdown/429 tests, security docs; Phase 13 UI tests (browser delivery
   remains an ADR-0010 future decision).
7. **P12.6–P12.9 after prerequisites:** TaskWorkflow + live Sana handoff,
   Kafka/Qdrant/Mem0, Graphify, scale-out hardening. Ask the owner before
   provisioning (VPS capacity §12).

## Asking the user to start

Before editing, inspect `docs/roadmap.md` / `docs/scale-out-plan.md` current
state and confirm which task/owner resources are available. For any new
creative/implementation work, follow the superpowers skill workflow and record
the outcome in a new append-only worklog mirrored to Notion.

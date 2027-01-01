# Handoff prompt — Erza after P12.3 storage layer (updated after 2027-01-01 completion work)

Copy/paste the block below into a fresh session.

---

You are continuing work on **Erza** at `C:\Users\Mohsin\Projects\erza`
(Rust workspace, Git repo on `main`). Work on `main` directly; the user does
not want feature branches for this work.

## Current state (2027-01-01, after parallel completion work)

- **Phase 3 is done:** cancellation wired in CLI `run`/`chat` and daemon
  shutdown; agent-loop cancellation/cap tests added.
- **Phase 7 is partially hardened:** `cargo audit` CI job added; daemon fails
  fast for `approval_mode="prompt"` without pre-approved writes (never installs
  stdin approver); shell timeout+kill and daemon `/health` limits, 429,
  access-log, graceful-shutdown tests added. Remaining: interactive/remote
  daemon approval channel, per-tool allowlists, audit-log table/retention,
  OS-level sandboxing.
- **Phase 10 code is complete:** `erza collab send <kind> ...` implements live
  Sana/ClickUp/GitHub POSTs (refuses `dry_run=true`, resolves token env var,
  bearer auth, bounded redacted errors); `collab plan` stays dry-run.
  `events dispatch --url` loopback HTTP tests cover auth/attempts/dead-letter.
  Live activation now needs only endpoints/tokens + `dry_run = false`.
- **Phase 13:** transcript view + 8 display-free UI helper tests.
- **P12.3 storage layer + review minors done/tested/merged:**
  - Sync `Storage` trait with `SqliteStorage` (default) and `PostgresStorage`
    selected by `POSTGRES_URL` (unset/empty/whitespace → SQLite; set → Postgres,
    fail-fast, no silent fallback, never print URL/password; non-UTF-8 fails
    naming `POSTGRES_URL`).
  - Atomic schedule claims; explicit `erza storage migrate` with preflight,
    FK-order single-transaction copy, id/seq/sequence preservation and
    verification; `run_turns` included, older SQLite sources accepted.
  - Schema v2 in both backends adds `run_turns` (turn idempotency), idempotent
    upgrade; migration/doctor/init/daemon wrong-credential tests added.
  - Postgres worker reconnects only on transport errors (keeps healthy client
    on app errors); `erza init` prints selected backend; stale comments fixed;
    RWO PVC multi-node caveat documented.
  - Postgres integration suite: 15 tests pass (incl. run_turns, schema upgrade,
    migration id/seq/sequence checks).
  - **Still pending:** cluster rollout (needs Postgres endpoint + Secret
    `erza-postgres-url` key `url` + owner cluster access), workspace sharing
    for multi-replica runs, verified TLS connector for managed Postgres
    (plain TCP `NoTls` only; no TLS crates in offline cache).
- **P12.2 staging manifests — repo work done, cluster apply pending/unverified:**
  - Base keeps intentional `:placeholder`; overlays override images (dev →
    `erza:dev`, staging/prod → pinned main-commit tag). If you push new commits,
    update staging `newTag` to the desired CI-published git sha and confirm it
    exists in GHCR.
  - `kubectl kustomize` renders all three without `:placeholder`; CI render
    check rejects `:placeholder`.
  - Earlier P12.2 apply worklog is unverified in repo (overlay then rendered
    `:placeholder`, plan unchecked). Re-run
    `docs/superpowers/plans/2027-01-01-vps-k3s-staging-apply.md` on the cluster.
- **P12.4 Temporal Go worker — fixed/tested/CI-wired/locally verified + follow-ups:**
  - All four binaries build (`worker/start/signal/query`), Dockerfile builds
    them, CI `go-worker` job runs gofmt/vet/test/build/Docker build.
  - Local end-to-end verified 2027-01-01 against Temporal + PostgreSQL + Erza
    mock daemon: start, signal turn 1, query Status/LastResult, worker restart,
    turn 2, duplicate ignored, Cancel. Local verification used host-network
    containers because this host's Docker bridge could not route between new
    containers; committed compose inter-container e2e still needs a
    normal-Docker/CI check.
  - Daemon `/run` now supports optional `turn_seq` idempotency (atomic
    `run_turns` claims, replay across restarts, 409 concurrent duplicate,
    failed turn releases claim); `RunTurn` sends `turn_seq`.
  - ChatWorkflow continues-as-new after 100 turns carrying
    `Turns`/`LastTurnSeq`/`LastPrompt`/`LastResult`, covered by Temporal
    test-suite test.
- **Phase 11 remains intentionally incomplete:** scheduler done; MCP client,
  plugins, subagents, browser, multi-profile UX need owner scope/external
  server decisions (browser explicitly deferred via ADR-0010).
- Reference docs: `docs/roadmap.md`, `docs/scale-out-plan.md`,
  `docs/decisions/0009-sdk-decision.md`, `docs/architecture/persistence.md`,
  `docs/architecture/security.md`, `docs/architecture/collaboration.md`,
  `docs/production-checklist.md`.

## Important constraints / conventions

- On Windows PowerShell, use `$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"`.
- Run Cargo with `--offline` where possible; dependency cache is populated.
- Go toolchain exists at `C:\Users\Mohsin\sdk\go1.26.4\bin\go.exe` (not on
  PATH); `golang:1.22-alpine` is available in Docker; Docker bridge
  networking/DNS and buildx registry proxy are unreliable on this host.
- Never print or log `POSTGRES_URL` (may contain a password) or tokens.
- Worklogs are append-only: create a NEW `worklogs/YYYY-MM-DD_HHMMSS_slug.md`
  with required header `YYYY-MM-DD HH:MM:SS_UTC_<title>`; never rewrite an
  existing entry. Mirror new entries to Notion “Erza — Worklogs” page
  `https://app.notion.com/p/447e76c53fd381bb89cffd8651fcf938?pvs=204` via
  `notion-update-page` `insert_content` at end; local worklogs in git are the
  source of truth.
- Use repo superpowers skills for planning/implementation/review.
- Commit and push directly to `main` when work is complete (user request).

## Remaining work / owner-resource gates

1. **P12.2 cluster apply (owner cluster access):** confirm GHCR image tag,
   create Secret `erza-daemon-token`, follow
   `docs/superpowers/plans/2027-01-01-vps-k3s-staging-apply.md`
   (`kubectl apply -k`, rollout status, exec curl `/health`). Record
   reproducible evidence before marking done.
2. **P12.3 cluster rollout (owner resources):** provision Postgres endpoint,
   Secret `erza-postgres-url` key `url`, opt an overlay into
   `deploy/k8s/components/postgres-storage`, verify apply/rollout/exec health.
   Then workspace sharing for multi-replica runs and TLS connector follow-up.
3. **P12.4 normal-Docker compose e2e:** run committed compose stack
   inter-container check in CI or another Docker host.
4. **P12.5 (blocked on owner capacity decision + P12.2/P12.3):** Temporal on
   k8s, production ChatWorkflow shadow→cutover, schedules → Temporal Schedules.
5. **Phase 10 live activation (resources only):** set `[collab]` endpoints,
   token env vars, `dry_run = false`; verify `erza collab send` and
   `erza events dispatch --url` (Sana first).
6. **Phase 11 (owner scope/need):** MCP client, plugins, subagents, browser,
   multi-profile UX; browser requires owner ADR-0010 decision.
7. **Phase 7 residual hardening:** daemon interactive approval channel,
   per-tool allowlists, audit-log table/retention, OS sandboxing.
8. **P12.6–P12.9 after prerequisites:** TaskWorkflow + live Sana handoff,
   Kafka/Qdrant/Mem0, Graphify, scale-out hardening (capacity decision §12).

## Asking the user to start

Inspect `docs/roadmap.md` / `docs/scale-out-plan.md` current state, confirm
owner resources/decisions, and ask which next task is available. Record new
work in an append-only worklog mirrored to Notion.

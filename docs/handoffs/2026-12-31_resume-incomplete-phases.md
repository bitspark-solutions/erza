# Handoff prompt — Erza: resume incomplete and missing phases

Copy/paste the block below into a fresh session.

---

You are continuing work on **Erza** at `C:\Users\Mohsin\Projects\erza`
(Rust workspace, Git repo on `main`, clean at commit `7977087`, pushed to
`origin/main`). Work directly on `main` and push to `main` when done; the
user does not want a separate feature branch.

## First: read the audit-backed context

Do not trust the roadmap statuses at face value; a full read-only audit found
`docs/roadmap.md`, `docs/scale-out-plan.md`, ADRs, and some worklogs overstate
or lag reality. Treat the status below as the starting point and verify with
code/tests/manifests before claiming completion.

Key docs:
- `docs/roadmap.md` (stale/inconsistent; needs reconciliation)
- `docs/scale-out-plan.md` (P12 status text partly newer, header/steps stale)
- `docs/architecture/*.md`, `docs/decisions/0001`–`0010`
- `docs/handoffs/2026-12-31_p12-3-postgres-storage.md` (prior handoff; update
  with P12.2/P12.4 truth)
- `worklogs/` (append-only history; see `worklogs/README.md`)
- `docs/production-checklist.md`, `docs/infrastructure.md`

Verified current status:
- **Done:** Phases 0, 1, 2 (code/tests; live verification is documentary), 4,
  5, 6, 8, 9 (code/tests, Docker production), 13 (native UI + transcript; no
  browser delivery); **P12.0** containerize.
- **Feature-complete for listed scope with residual gaps:** Phase 7
  (approvals, argv-only shell, limits, graceful shutdown implemented; missing
  `cargo audit` CI, per-tool allowlists, audit-log table, OS sandboxing,
  daemon approval channel; daemon still installs stdin approver when
  `approval_mode="prompt"`).
- **Partial / overclaimed:** Phase 3 (cancellation unwired in CLI/daemon,
  caps/cancellation tests absent); Phase 10 (no live send path for
  Sana/ClickUp/GitHub; “config-only” false; CI verification absent);
  Phase 11 (scheduler only; MCP/plugins/subagents/browser/multi-profile UX
  absent); **P12.1** (daemon-only compose/Tilt; no kind/overlays/port-forward);
  **P12.2** (manifests exist but staging overlay has placeholder image, no
  `images:` patch; claimed VPS apply not reproducible; plan unchecked);
  **P12.3** (storage layer done/tested/merged; cluster rollout + workspace
  sharing + TLS follow-up + deferred review minors remain).
- **Not actually complete / broken:** **P12.4** Temporal Go worker has static
  compile defects and no Go tests/CI; docs claim verified durability while its
  worklog says verification was still “Next steps”.
- **Missing:** **P12.5** Temporal on k8s/production ChatWorkflow/schedules,
  **P12.6** TaskWorkflow + live Sana handoff, **P12.7** Kafka/Qdrant/Mem0,
  **P12.8** Graphify, **P12.9** scale-out hardening.

## Immediate recommended execution order

1. **Truth-up docs first (low risk, prevents further false claims):**
   - Correct `docs/roadmap.md` phase/subphase statuses and stale statements
     (Phase 4 shell deferred, Phase 7 in progress, Phase 9 `erza.service` vs
     `erza-docker.service`, Phase 12 “P12.2–3 remain”, Phase 13 omits
     transcript, Phase 10/11 overclaims).
   - Reconcile `docs/scale-out-plan.md`, `docs/decisions/0009-sdk-decision.md`,
     P12.2/P12.4 worklogs (append a NEW corrective worklog; never rewrite old
     entries), and `docs/handoffs/2026-12-31_p12-3-postgres-storage.md`.
   - Do not claim a deployment/rollout/verification without reproducible
     evidence; record “unverified” where evidence is absent.
2. **Fix P12.4 Go Temporal worker (blocks P12.5):**
   - Files under `deploy/temporal/go-worker/` and `deploy/temporal/`.
   - Known static defects from audit:
     - `activities/activities.go` uses `workflows.RunTurnInput/Result` without
       importing the `workflows` package.
     - `cmd/start/main.go` missing `context` import, uses nonexistent
       `client.StartWorkflowOptions.Options`, passes `*session` instead of
       `workflows.ChatWorkflowInput`, workflow ID should be `chat-{session_id}`
       (verify contract).
     - `cmd/signal/main.go` references undefined `workflows.ApproveSignal`,
       lacks documented `--prompt`/`--turn-seq` flags, sends bool instead of
       `workflows.UserMessage`.
     - `cmd/query/main.go` calls `getWorkflow` instead of querying
       (`QueryWorkflow`), wrong arg shape.
     - `Dockerfile` builds/copies only `cmd/worker`, so `./start`, `./signal`,
       `./query` binaries referenced by README do not exist.
   - No Go toolchain is installed on host; verify using Docker/container
     (`go build ./...`, `go test ./...`, `docker compose ...`). Add build/test
     coverage and CI validation if feasible. Verify ChatWorkflow
     signal→run→query and worker restart durability for real before marking
     P12.4 done; otherwise record it honestly as broken/in-progress.
   - Do not start P12.5 until P12.4 actually builds and is verified.
3. **Fix P12.2 staging reproducibility:**
   - `deploy/k8s/base/erza-api.yaml` has
     `ghcr.io/bitspark-solutions/erza:placeholder`; no overlay patches
     `images:`; committed staging overlay cannot pull/run as-is.
   - Add appropriate image override/patch for staging (or document exact
     external step), validate rendered output with `kubectl kustomize`
     (and/or add a CI render check), reconcile
     `docs/superpowers/plans/2027-01-01-vps-k3s-staging-apply.md` checkboxes
     and `worklogs/2027-01-01_000000_p12-2-vps-apply.md` claims. Only mark
     applied/healthy if actually verifiable on cluster; otherwise mark pending.
4. **P12.3 remaining operational work (requires owner-provided resources):**
   - Provision Postgres endpoint + Secret `erza-postgres-url` key `url`, opt
     an overlay into `deploy/k8s/components/postgres-storage`, verify
     `kubectl apply -k`, `kubectl rollout status deployment/erza-api`, and
     exec-curl `/health`. Ask user for credentials/cluster access and capacity
     decision; never print `POSTGRES_URL` or secrets.
   - Workspace sharing for multi-replica runs is a separate coding workstream
     (tool file access assumes one writer; consider per-session workspaces or
     task-affinity routing via Temporal workflow ownership).
   - Deferred review minors to address separately if prioritized: worker
     reconnects after app-level errors, non-UTF-8 `POSTGRES_URL` fallback,
     `erza init` SQLite path output under Postgres, migration/doctor/init/
     failure test gaps, stale SQLite-only comments in
     `crates/erza-storage/src/{schedules,outbox}.rs`, RWO PVC multi-node
     rollout caveat.
5. **Phase 10 live send path (code work; not config-only):**
   - Current `cmd_collab` always prints `planned_not_sent:true`; `collab.dry_run`
     is only printed; `[collab]` endpoints/tokens are only validated; outbox
     `events dispatch` sends lifecycle events, not Sana/ClickUp/GitHub request
     payloads; “CI verification” scope absent.
   - Implement actual send path (and CI verification if in scope) or explicitly
     negotiate scope with owner; add HTTPS outbox dispatch/dead-letter tests.
6. **Phase 11 remaining items (trigger-based; ask owner priority):**
   - Scheduler is done; MCP client, plugins, subagents, browser, multi-profile
     UX are absent. Build only when there is a concrete external server/need;
     add real seams/traits and tests rather than claiming ADR-0006 seams exist.
7. **Other hardening/test gaps if owner prioritizes:**
   - Phase 3: test/wire cancellation and turn/tool caps; CLI/daemon currently
     pass `cancel=None`.
   - Phase 7: add `cargo audit` CI, guard daemon against
     `approval_mode="prompt"` stdin blocking, add tests for shell timeout kill,
     daemon graceful shutdown/429/access-log, `/health` limits; update
     `docs/architecture/security.md`.
   - Phase 13: update `apps/erza-ui/README.md` for transcript view; add UI
     tests where practical; browser delivery remains an ADR-0010 future
     decision (same-origin static serving + CORS/origin reassessment), do not
     implement opportunistically without owner approval.
8. **P12.5 → P12.9 after P12.4/P12.2/P12.3 prerequisites:**
   - P12.5: Temporal on k8s, production ChatWorkflow (shadow→cutover),
     schedules→Temporal Schedules; chats durable across deploys/restarts.
   - P12.6: TaskWorkflow + live Sana handoff; needs Sana endpoint/contract/token
     (`docs/production-checklist.md` §3).
   - P12.7: Kafka relay/consumers, Qdrant hybrid memory, Mem0 extraction
     (measurement gate); P12.8 Graphify worker/tools; P12.9 HPA/observability/
     backup drills/ExternalSecrets. VPS capacity decision (§12) blocks full
     stack cutover; ask owner before provisioning.

## Constraints and environment

- Windows PowerShell: `$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"`;
  run Cargo with `--offline` where possible. Docker is available; local
  Postgres integration container `erza-pg-test` (`postgres:15-alpine`) was on
  host port 55432 (CI uses 5432; local 5432 was occupied). Never put real
  credentials or `POSTGRES_URL` values in output, logs, or commits.
- Keep sync `Storage` trait; SQLite default; `POSTGRES_URL` set/empty rules and
  fail-fast/no-silent-fallback, no URL secrets in errors; plain TCP `NoTls`
  only in P12.3 (TLS follow-up); daemon loopback/token routes unchanged unless
  explicitly in scope.
- Full verification before committing claims:
  `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace --offline`,
  release builds `erza-cli` and `erza-ui`, plus Postgres tests when DB
  available. For Go/K8s changes, verify/build/render with real commands and
  report exact evidence.
- Worklogs: append-only; create a NEW
  `worklogs/YYYY-MM-DD_HHMMSS_slug.md` with required header
  `YYYY-MM-DD HH:MM:SS_UTC_<title>`; never rewrite existing entries. Mirror new
  entries to Notion “Erza — Worklogs” page
  `https://app.notion.com/p/447e76c53fd381bb89cffd8651fcf938?pvs=204` via
  `notion-update-page` `insert_content` at end; keep local worklog source of
  truth in git.
- Use the repo’s superpowers skills (brainstorming/planning/TDD/debugging/
  review/finishing) for implementation work. Commit and push directly to
  `main`.

## How to begin in this session

Inspect `git status`/`docs/roadmap.md` and confirm the audit findings above
against the current tree. Start with step 1 (truth-up docs/worklogs/handoff)
and step 2 (P12.4 Go worker fix/verification), because P12.4 blocks P12.5 and
is the largest false-completion risk. Before any step needing owner-only
resources (Postgres endpoint/Secret, VPS/k3s access, Sana endpoint/token,
embedding provider/capacity decision, external MCP/plugin/browser/server),
stop and ask the user rather than fabricating evidence. Record outcomes in a
new append-only worklog and push to `main`.
2027-01-01 05:37:59_UTC_truth-up p12.2 p12.4 fixes and verification

## What was done

- **Truth-up docs (audit reconciliation):**
  - `docs/roadmap.md`: corrected phase statuses and stale statements (Phase 3
    partial/cancellation unwired; Phase 4 shell now delivered in Phase 7;
    Phase 7 in progress with explicit missing items; Phase 9 uses
    `erza-docker.service` container deployment; Phase 10 live send path absent
    so not config-only; Phase 11 scheduler-only; Phase 12 P12.2/P12.3 pending
    cluster work + P12.4 verified with residuals; Phase 13 transcript view).
    Replaced the false "remaining work = resource activation only" section.
  - `docs/scale-out-plan.md`: updated header/status, added truthful P12.2
    status (manifests/pinned images/render check; cluster apply unverified and
    pending), rewrote overclaimed P12.4 status with actual verification
    evidence and residuals, updated phase table + next actions.
  - `docs/decisions/0009-sdk-decision.md`: corrected acceptance wording to
    reflect initial false-completion, repair, local verification, compose
    caveat, and P12.5 residuals.
  - `docs/production-checklist.md`: header no longer claims development is
    complete; §3 explicitly says Phase 10 live integrations are not config-only
    and need the send path.
  - `docs/architecture/{collaboration,agent-runtime,security}.md` and
    `apps/erza-ui/README.md`: removed stale/overstated statements; documented
    transcript view and current security/approval gaps.
  - `docs/handoffs/2026-12-31_p12-3-postgres-storage.md`: rewritten current
    state/next steps with P12.2/P12.4 truth.
  - `docs/superpowers/plans/2027-01-01-vps-k3s-staging-apply.md`: added status
    note marking prior apply unverified; all tasks remain unchecked/pending and
    Task 2 has an explicit rendered-image check step.
- **P12.4 Go Temporal worker repaired + tested + CI:**
  - `activities/activities.go`: imported `workflows`.
  - `cmd/start/main.go`: fixed flags, `context` import, removed nonexistent
    `StartWorkflowOptions.Options`, workflow ID now `chat-{session_id}`, passes
    `workflows.ChatWorkflowInput`.
  - `cmd/signal/main.go`: removed undefined `ApproveSignal`; supports
    `UserMessage` (default; validated `--prompt`/`--turn-seq > 0`, sends
    `workflows.UserMessage`) and `Cancel` (`--reason`), sends proper payloads.
  - `cmd/query/main.go`: uses `QueryWorkflow` for `Status`/`LastResult` and
    decodes results.
  - `Dockerfile`: builds `worker`, `start`, `signal`, `query` and copies all
    to runtime `/app`; `go.mod` tidy (testify direct for tests).
  - Added `workflows/workflows_test.go` (Temporal testsuite: signal→run→query,
    duplicate turn ignored, failed-turn retry keeps `turn_seq`; duplicate
    re-delivery) and `activities/activities_test.go` (httptest request/response
    mapping and daemon error path).
  - `.github/workflows/ci.yml`: new `go-worker` job (gofmt, vet, test, build,
    Docker image build).
  - `deploy/temporal/README.md`: documented real CLI flags/cancel/test commands
    and known P12.4 limits.
- **P12.2 staging reproducibility:**
  - `deploy/k8s/base/erza-api.yaml` placeholder kept intentionally with
    explanatory comment; overlays now override `images:`: dev → `erza:dev`,
    staging → pinned `ghcr.io/bitspark-solutions/erza:bf9166d37d8a1fe87dc96640dd2de1eca422ec28`,
    prod → same pinned tag (not applied yet).
  - CI `check` job now renders dev/staging/prod with `kubectl kustomize` and
    fails if any rendered output still contains
    `ghcr.io/bitspark-solutions/erza:placeholder`.

## Verification evidence

- Go worker (host Go 1.26.4 at `C:\Users\Mohsin\sdk\go1.26.4\bin\go.exe`,
  module `go 1.22`):
  - `gofmt -l .` clean; `go vet ./...` clean; `go test -count=1 ./...` pass
    (activities + workflows); `go build ./...` pass.
  - `golang:1.22-alpine` container (`--network host`) `go build ./...` and
    `go test ./...` pass.
- P12.4 live stack verification (local, 2027-01-01):
  - Could not run `docker build` on this host: Docker daemon registry proxy
    (`172.17.0.1:47391`) was unreachable, and Docker bridge DNS/inter-container
    networking failed for newly created containers. Worked around by
    cross-building the four static Linux binaries and assembling an equivalent
    `alpine:3.20` image (with `ca-certificates`), and running Temporal
    auto-setup 1.26.2 + PostgreSQL 16 + worker + CLI on host-network containers.
  - Temporal server on `127.0.0.1:7233` (host-network Postgres on 55434) with
    Erza daemon `target/release/erza.exe daemon` on `127.0.0.1:4319`,
    `ERZA_PROVIDER_NAME=mock`, `ERZA_DAEMON_TOKEN=dev-token`, temp data dir,
    session `9ce01274-0894-4ba2-b6b1-36ce4a72b8c0`.
  - `./start --session <id>`: WorkflowID `chat-9ce01274-…`, RunID
    `e697f05a-4bce-49be-a8f9-4547c3923bf8`.
  - `./signal --signal UserMessage --prompt "hi from temporal" --turn-seq 1`
    → `./query --query Status`:
    `waiting, turns=1, last_turn_seq=1, last_result="echo: hi from temporal"`;
    `LastResult` printed `echo: hi from temporal`; daemon `/health`
    `total_tokens:15`; `/sessions/<id>/messages` showed user + assistant turn.
  - `docker restart` worker → `Status` still turns=1/LastResult intact; turn 2
    `"second turn after restart"` → `turns=2, last_turn_seq=2,
    last_result="echo: second turn after restart"`.
  - Duplicate turn 2 signal → worker logged `Ignoring duplicate turn`,
    `turns` stayed 2.
  - `./signal --signal Cancel --reason "verification complete"` → `Status`
    `cancelled, turns=2, ...`; worker logged `Cancel signal received`.
  - `docker compose config` validates; committed compose inter-container e2e
    remains unverified on this host due bridge networking failure.
- Kustomize: `kubectl kustomize deploy/k8s/overlays/{dev,staging,prod}` renders
  successfully; images `erza:dev`, staged/pinned `ghcr.io/bitspark-solutions/erza:bf9166d…`;
  no `:placeholder` in any rendered overlay.
- Rust workspace (no Rust code changed, re-verified): `cargo fmt --all --
  --check`; `cargo clippy --workspace --all-targets --offline -- -D warnings`;
  `cargo test --workspace --offline` (all tests pass, including 12 Postgres
  integration tests); release builds `erza-cli` and `erza-ui` succeeded.

## Findings

- The prior P12.2 apply worklog (`2027-01-01_000000_p12-2-vps-apply.md`) cannot
  be reproduced from the committed tree at that time: the staging overlay
  rendered `:placeholder`, the plan checkboxes were unchecked, and no cluster
  evidence is stored. It is now explicitly marked unverified in docs.
- The prior P12.4 worklog listed verification under "Next steps"; after
  repairing the compile defects the actual stack verification succeeds for
  signal→run→query, duplicate ignore, Cancel, and worker restart. Residual:
  daemon `/run` has no `turn_seq` idempotency (activity retry can double-append)
  and ChatWorkflow lacks continue-as-new history bound; normal Docker compose
  inter-container e2e still to run in CI/another host.
- Docker on this host (`kiri` context) has broken outbound DNS/bridge routing
  and a broken buildx registry proxy; host-network containers work for
  verification, but `docker build`/compose inter-container tests need another
  environment (CI image job / go-worker docker build step added).

## Next steps

- Owner-only resources remain pending: P12.2 cluster apply (owner k3s access),
  P12.3 Postgres endpoint + `erza-postgres-url` Secret + cluster rollout,
  Phase 10 Sana endpoint/contract/token, P12.5+ capacity decision.
- Code follow-ups before P12.5: daemon `/run` `turn_seq` idempotency wired
  through `RunTurn`, ChatWorkflow continue-as-new bound, normal-Docker compose
  e2e verification.

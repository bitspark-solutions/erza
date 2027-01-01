# Erza scale-out plan — Kubernetes + Tilt + Temporal (+ Kafka, Qdrant, Mem0, Graphify)

Status: **Adopted (owner direction, 2026-12-15); P12.0 containerize done (2026-12-21); P12.1 daemon-only dev loop done (2026-12-31); P12.2 manifests/pinned-image render ready but cluster apply pending/unverified; P12.3 storage layer + review minors done, cluster rollout/workspace sharing/TLS pending; P12.4 Go worker fixed, tested, CI-wired, locally verified, and extended with daemon `turn_seq` idempotency + continue-as-new (2027-01-01); P12.5–P12.9 not started.**
This plan supersedes the "defer until trigger" posture of ADR-0006 in one
respect: the owner has now explicitly directed adoption of Temporal,
Kafka, Qdrant, Mem0, and Graphify as part of scaling Erza out. Adoption
remains **phased and gated** (each phase has exit criteria) because the
current VPS (4 cores / 7.6 GiB, co-hosting Sana, Keystone, and the
mediconyx stack) cannot run the full target stack at once.

### P12.0 status (2026-12-21)

Done: `Dockerfile` (multi-stage: `rust:1-bookworm` builder →
`debian:bookworm-slim` runtime, non-root uid 10001, curl installed only
so container health checks can run via `docker exec`), `.dockerignore`
(secrets/local state out of the build context), and a CI `image` job that
builds the image on every push/PR and pushes
`ghcr.io/bitspark-solutions/erza:<git-sha>` on `main` (tag-pinned; never
`:latest`). Smoke-tested: the image's
`erza daemon` runs from the image, binds loopback only (loopback
enforced by code, unchanged), token auth enforced (`/health` needs no
token; `/sessions` → 401 without `x-erza-token`, 200 with it), uid 10001,
data dir `/data` (`ERZA_DATA_DIR=/data`). Design decision recorded:
the daemon stays loopback-only inside the container; in-cluster access
is loopback-equivalent (exec/port-forward), no Ingress exposure yet.
Parity with the systemd binary is by construction (the image copies the
same `target/release/erza` built from the same workspace).

VPS deployment (container, replaces the binary service): on push to
`main`, the CI deploy job runs `scripts/deploy-docker.sh` on the VPS,
which pulls the repo, installs `scripts/erza-docker.service` +
`scripts/erza-docker-run.sh`, removes the legacy binary unit/launcher,
builds the image on the VPS (`erza:main`), and restarts the service
(launcher recreates the container: `/var/lib/erza` mounted at
`/var/lib/erza` (the VPS config sets `runtime.data_dir`), container
process runs as the host `erza` user (uid 999/gid
985) so data files keep ownership; secrets via sops-decrypted env;
daemon loopback-only, probed via `docker exec`).

### P12.1 status (2026-12-31)

Done: the pre-kind-parity dev loop, scoped to the `erza` daemon
only (the plan's "erza-api" name refers to the daemon workload;
the binary is `erza daemon`). Artifacts:

- root `Tiltfile` (Tiltfile Starlark): `docker_build('erza:dev',
  '.', dockerfile='Dockerfile')` (same Dockerfile CI uses) plus
  `docker_compose('./docker-compose.yml')`.
- `docker-compose.yml`: the dev overlay — a single `erza`
  service (daemon only). Env: `ERZA_PROVIDER_NAME=mock`
  (offline default) and `ERZA_DAEMON_TOKEN` (default `dev-token`,
  override via host env); `/data` volume-mounted
  (`ERZA_DATA_DIR=/data` from the image); container healthcheck via
  `curl` inside the container.

Preserved constraints (unchanged by design): the daemon binds
loopback only (loopback enforced by code, `runtime.daemon_addr`),
token auth enforced (`/health` open; `/sessions` → 401 without
`x-erza-token`), non-root uid 10001, data dir `/data`.
Because the bind is loopback-only, the dev overlay does not
publish ports; reach the daemon with
`docker exec erza-dev curl -sf http://127.0.0.1:4319/health`
(same access pattern as CI/VPS). Kind parity (k8s overlay for
the daemon) is deferred to P12.2, per plan §5 ("Before kind
parity, a `docker-compose.yml` brings up just ...").

### P12.2 status (2027-01-01; manifests ready, cluster apply pending/unverified)

Done in repo: Kustomize base (`deploy/k8s/base`) and overlays
(`deploy/k8s/overlays/{dev,staging,prod}`). Base keeps an intentional
`:placeholder` image; each overlay now overrides it — dev → `erza:dev`,
staging/prod → `ghcr.io/bitspark-solutions/erza:bf9166d37d8a1fe87dc96640dd2de1eca422ec28`
(the main-commit tag convention from CI's P12.0 image job; confirm this tag
exists in GHCR before applying). Verified locally with
`kubectl kustomize deploy/k8s/overlays/{dev,staging,prod}`: no rendered
overlay contains `:placeholder`; staging renders namespace `erza-staging`,
1 replica, `Recreate`, SQLite PVC, exec/curl probes, and PDB. CI now runs the
same render check and rejects `:placeholder`.

**Unverified / pending:** the earlier worklog
`worklogs/2027-01-01_000000_p12-2-vps-apply.md` claims a VPS k3s apply,
rollout, and `/health` check, but the committed staging overlay at that time
still rendered the non-existent `:placeholder` image, the plan
`docs/superpowers/plans/2027-01-01-vps-k3s-staging-apply.md` checkboxes are
unchecked, and no reproducible cluster evidence is stored. Treat that apply as
**unverified**; re-run the plan against the VPS cluster (with the pinned image,
or update `newTag` to the desired main commit sha) before marking P12.2 done.
No cluster access is available in this session.

### P12.4 status (2027-01-01; fixed, tested, CI-wired, locally verified)

The initial spike files did not compile (missing `workflows` import, undefined
`ApproveSignal`, `context`/`StartWorkflowOptions` mistakes, `GetWorkflow`
instead of `QueryWorkflow`, Dockerfile missing the CLI binaries). Repaired:
- `deploy/temporal/go-worker/` now builds all four binaries (`worker`, `start`,
  `signal`, `query`); `start` uses workflow ID `chat-{session_id}` and passes
  `workflows.ChatWorkflowInput`; `signal` sends `UserMessage{prompt, turn_seq}`
  or `Cancel` (with `--prompt`/`--turn-seq` validated); `query` uses
  `QueryWorkflow` for `Status`/`LastResult`.
- Added Temporal test-suite coverage for ChatWorkflow (signal → run → query,
  duplicate turn ignored, failed-turn retry does not advance `turn_seq`) and
  activity HTTP mapping/error tests (`workflows/workflows_test.go`,
  `activities/activities_test.go`).
- CI `go-worker` job runs `gofmt`, `go vet`, `go test`, `go build`, and the
  Docker image build.
- Updated `deploy/temporal/README.md` with the real CLI flags/cancel/test
  commands and known limits.

**Verification evidence (local, 2027-01-01):** Go 1.22 container
(`golang:1.22-alpine`) `go build ./...` / `go test ./...` passed; host Go
`go vet ./...` / `go test ./...` passed; Dockerfile build could not run in
this environment because the Docker daemon's registry proxy was unreachable,
so the same static Linux binaries were executed in an equivalent
`alpine:3.20` image with `ca-certificates`. Against Temporal auto-setup
1.26.2 + PostgreSQL 16 + Erza daemon (`ERZA_PROVIDER_NAME=mock`,
`ERZA_DAEMON_TOKEN=dev-token`, session `9ce01274-…`):
start `chat-9ce01274-…`; signal `UserMessage` turn 1 → `Status` waiting,
turns=1, `LastResult="echo: hi from temporal"`; daemon transcript/usage
updated; `docker restart` worker → state intact; turn 2 → turns=2,
`LastResult="echo: second turn after restart"`; duplicate turn 2 ignored
(turns stays 2); `Cancel` → status `cancelled`. Because this host's Docker
bridge networking cannot route between new containers, verification used
host-network containers; `docker compose config` rendered valid, but the
committed compose inter-container path was not verified end-to-end here.

**Follow-ups completed (2027-01-01):** daemon `POST /run` now accepts optional
`turn_seq` with atomic `run_turns` claims/results (SQLite+Postgres schema v2,
migration support): repeated `(session_id, turn_seq)` replays the stored
response without appending messages, concurrent duplicates get 409, failed
turns release the claim, pending claims expire after 3600s. `RunTurn` sends
`turn_seq`. ChatWorkflow now continues-as-new after 100 turns carrying
`Turns`/`LastTurnSeq`/`LastPrompt`/`LastResult` and is covered by a Temporal
test-suite continuation test.

**Residuals before P12.5:** normal-Docker compose inter-container e2e still
needs to run in CI/another host (host network was used locally because this
environment's Docker bridge could not route between new containers). Option A
(native Rust SDK) remains pending per ADR-0009.

**Artifacts:**
- `deploy/temporal/docker-compose.yml` — Temporal + Postgres + UI (pattern from temporal-pipeline).
- `deploy/temporal/go-worker/` — Go module using `go.temporal.io/sdk`, `workflows/` + tests, `activities/` + tests, `cmd/{worker,start,signal,query}`, `internal/config/config.go`.


**Goal:** Erza evolves from one binary + SQLite on one VPS into a
multi-replica, workflow-driven agent platform: Kubernetes-orchestrated
services, Tilt-driven local development identical to production,
Temporal managing long-running chats and coordinator tasks durably, and
an event/memory/graph intelligence layer (Kafka, Qdrant, Mem0, Graphify)
making her useful across several sectors/projects — not just one chat.

**Non-goals:** rewriting Erza's Rust core; a big-bang cutover (the current
systemd deployment on the VPS stays live and deployable until each
cutover gate passes); modifying Sana (integration stays API-only,
separate identity/secrets/lifecycle, per the standing constraint).

## 2. Current state (2026-12-15 baseline)

- Single Rust binary (`erza`), SQLite storage (sessions, messages, FTS
  memory, outbox events, interval schedules), loopback-only daemon
  (`127.0.0.1:4319`, `x-erza-token` auth), argv-only tools with `deny`
  approvals in daemon mode.
- Deployed on the VPS as a Docker container (`erza-docker.service`,
  image built on the VPS via `scripts/deploy-docker.sh`); GitHub Actions
  auto-deploys on push to `main` (health-checked via `docker exec`).
- Secrets: SOPS + age (`scripts/erza-docker-run.sh` decrypts at startup).
- Collaboration: Phase 10 outbox + dry-run planners complete; live Sana
  endpoint/contract still pending.
- Local assets that de-risk this plan: `temporal-pipeline` (Go + NestJS
  workers, signals, Docker Compose Temporal — proven patterns),
  `mem0-local-server` (self-hosted Mem0), `graphify-local-server`
  (Graphify already indexed Keystone: 435 nodes / 769 edges).

## 3. Target architecture

```text
                    ┌──────────────── Kubernetes (k3s prod / kind dev) ────────────────┐
  CLI / future UI ─▶│  Ingress (private/Tailscale only)                                 │
                    │        │                                                          │
                    │   erza-api (daemon, ≥2 replicas after P12.3)                      │
                    │        │  starts/queries                                           │
                    │   Temporal (server, namespace: erza)                              │
                    │     ├─ ChatWorkflow        (1 per conversation)                    │
                    │     ├─ TaskWorkflow        (1 per coordinator task / handoff)      │
                    │     └─ Schedules           (heartbeat, nightly review, …)          │
                    │   Workers (bridge, Go — see §6) ──activities──▶ erza-api / Sana    │
                    │        │                                                          │
                    │   PostgreSQL (app state; Temporal persistence in separate DB)     │
                    │   Kafka (KRaft single-node dev) ◀── outbox relay ── erza-api      │
                    │     └─▶ consumers: memory extractor (Mem0), Graphify indexer      │
                    │   Qdrant (vectors: memories, skills, code, graph nodes)           │
                    │   Mem0 service (extraction behind MemoryProvider seam)            │
                    │   Graphify worker (repo graphs → store → Erza graph tools)        │
                    │   Secrets: SOPS now → Keystone ExternalSecrets at M3              │
                    └──────────────────────────────────────────────────────────────────┘
                              Sana (external, untouched) ◀── TaskWorkflow activities
```

## 4. Kubernetes rollout

- **Distribution:** `k3s` on the VPS (lightweight, single binary) for
  production; `kind` locally. Full upstream Kubernetes only when/if
  Erza moves to a dedicated/managed cluster.
- **Manifests:** Kustomize (`deploy/k8s/base` + `overlays/dev|prod`) —
  the footprint (a handful of workloads) doesn't justify Helm for Erza
  itself. Temporal installs via its official Helm chart (server) once
  P12.5 lands; before that, compose.
- **Workloads:** `erza-api` Deployment (probes wired to `/health`,
  resource requests/limits sized for the shared VPS, PodDisruptionBudget,
  Recreate strategy while SQLite-backed → RollingUpdate after P12.3),
  worker Deployment(s) for Temporal bridge workers, stateful services
  (Postgres, Kafka, Qdrant) via charts/operators with PVCs + backup jobs.
- **Image:** multi-stage Dockerfile (`rust:1-bookworm` builder → slim
  runtime, non-root uid 10001 — same pattern Keystone uses). CI builds
  and pushes `ghcr.io/bitspark-solutions/erza:<git-sha>` on `main`;
  tag-pinned deploys, never `:latest` in prod overlays.
- **Secrets:** SOPS-encrypted Kubernetes secrets committed in-repo
  (same ADR-0008 flow) as the interim; target state is Keystone/OpenBao
  via External Secrets Operator once Keystone M3 ships service identities.
- **Ingress:** private only (Tailscale/LAN/VPS-local). Erza's API stays
  authenticated loopback-equivalent — no public exposure without an
  explicit TLS/auth decision (same posture as Keystone's Caddy today).

## 5. Tilt local development

`Tiltfile` at repo root makes local == production topology:

- `tilt up` → ensures a local `kind` cluster, builds the Erza image
  (Docker build from the same Dockerfile CI uses), applies the
  `overlays/dev` kustomize, streams all pod logs in Tilt's UI, and
  port-forwards `erza-api:4319`, Temporal UI, and (as phases land)
  Kafka/Qdrant UIs.
- `live_update` for scripts/config; Rust changes trigger image rebuild
  (acceptable: builder layer caching keeps rebuilds incremental).
- Before kind parity, a `docker-compose.yml` brings up just
  Temporal + Postgres + Qdrant + Kafka for backend spikes. P12.1
  shipped the daemon-only pre-kind-parity variant of the same file
  (see P12.1 status above).

## 6. Temporal design — chats and tasks

### 6.1 Server and SDK decision (spike first, P12.4 gate)

- **Option A (native):** Rust Temporal SDK worker inside the Erza
  binary. Cleanest long-term, but SDK maturity/churn must be proven by
  a spike (deterministic replay, versioning, activity heartbeats).
- **Option B (bridge, recommended start):** a small **Go worker**
  (patterns proven in the local `temporal-pipeline` project: signals,
  task queues, worker in Docker) owns workflow orchestration;
  activities call Erza's existing daemon API (`POST /run` already takes
  `session_id`) and external systems (Sana). Erza's Rust core stays the
  agent/tool executor. Costs one extra small service; buys the mature
  Go SDK today.
- Decision recorded after the spike compares both on a ChatWorkflow
  prototype (signal → activity → query). Either way, workflow
  definitions must obey Temporal determinism rules (no clock/IO/network
  in workflow code; everything side-effecting is an activity).

### 6.2 ChatWorkflow (managing chats)

One workflow per conversation: `workflowId = chat-{session_id}`.

- **Signals:** `UserMessage{prompt, turn_seq}` (idempotency key),
  `ApproveTool{call_id, approved}` (future daemon approvals),
  `Cancel`.
- **Loop:** wait for signal → activity `RunTurn(session_id, prompt,
  turn_seq)` (idempotent: retries must not double-append messages) with
  heartbeat + generous timeout for long LLM/tool runs → reply recorded
  in app DB → wait again. `continue-as-new` after N turns to bound
  history replay (context is reloaded from Postgres by the activity).
- **Queries:** `Status`, `LastResult` — the API/UI asks Temporal
  instead of polling processes; worker restarts mid-turn recover
  deterministically (activity retry), which today's in-process loop
  cannot survive.
- Erza's agent loop itself is unchanged for Milestone 1 of this plan:
  the activity *is* the existing `run_turn`, called remotely.

### 6.3 TaskWorkflow (managing coordinator tasks)

One workflow per delegated task: `plan → handoff → monitor → verify →
complete/escalate` as a durable saga.

- Activities: `PlanTask` (Erza LLM), `HandoffToSana` (POST her endpoint;
  bounded retries), `PollSanaStatus` / signal `SanaProgress` on
  webhook-or-poll, `VerifyEvidence` (Erza tools: tests/CI inspection),
  `Escalate` (compensation: notify, re-plan, or block with reason).
- **Timers** enforce deadlines ("no Sana progress in 24h → nudge/escalate").
- This replaces the hand-rolled outbox state machine for long-running
  handoffs while the outbox remains the event source of truth (§7).

### 6.4 Schedules

Phase 11 interval jobs migrate to **Temporal Schedules** (cron or
interval) starting nightly-review/heartbeat workflows — surviving worker
restarts and observable in Temporal UI, instead of the daemon tick.

## 7. Kafka (event backbone)

- Single-node KRaft broker in-cluster (dev: compose). Topics carry the
  existing versioned envelope: `erza.events.v1` keyed by
  session/task id (`run.completed`, `session.created`, `memory.added`,
  task lifecycle events).
- **Outbox-first:** Erza writes events to the DB outbox (Phase 10,
  already built); a relay publishes to Kafka — no dual-write loss when
  the broker is down.
- Consumers: Mem0 extraction trigger (§9), Graphify indexer (§10),
  future analytics/audit. Kafka is adopted here because multiple
  independent consumers now exist — the ADR-0006 trigger.

## 8. Qdrant (vector search)

- Collections: `erza_memories`, `erza_skills`, `erza_code` (later graph
  nodes). Embeddings computed at write time (provider decision in spike:
  hosted embeddings vs local model — cost/latency/privacy gate).
- Retrieval becomes **hybrid behind the existing memory seam**: FTS
  keyword candidates + vector candidates merged/reranked in
  `ContextBuilder`; top-k only, never whole-store (existing principle).

## 9. Mem0 (managed memory extraction)

- Self-hosted Mem0 service (the local `mem0-local-server` project is the
  starting point) behind the `MemoryProvider` trait from ADR-0006.
- Triggered asynchronously by Kafka `run.completed` events: extract
  durable memories from finished turns, store via Mem0 (+ Qdrant vectors,
  Postgres metadata), with Erza's SQLite memory as fallback.
- Gate: extraction quality + cost measured on real sessions before it
  feeds production context; dedup/forget policies reviewed by owner.

## 10. Graphify (repository knowledge graphs)

- A worker (Temporal activity / Kafka-triggered) runs Graphify against
  watched repos on push/interval: scan → graph (nodes/edges: files,
  symbols, calls, imports, task deps).
- Graphs stored as artifacts + queryable store (Postgres tables first,
  per ADR-0006's graph-in-SQLite lesson; dedicated graph DB only if
  query patterns demand it). Erza gains `read_graph`-style tools so
  planning/handoffs cite real repo structure (the pattern that already
  indexed Keystone at 435 nodes / 769 edges).
- This is what makes Erza useful across sectors: every onboarded repo
  becomes queryable context, not just greppable text.

## 11. Phased roadmap (each phase gated; nothing big-bang)

| Phase | Scope | Exit criteria |
|---|---|---|
| P12.0 | Containerize: Dockerfile + GHCR image in CI | Image runs daemon locally; parity check vs systemd binary (by construction: same binary) — ✅ done (2026-12-21); VPS container redeploy via `scripts/deploy-docker.sh` (2026-12-22) |
| P12.1 | Tilt + kind local dev loop | `tilt up` → dev loop: `Tiltfile` + `docker-compose.yml` overlay, daemon only (loopback bind + token auth preserved; access via `docker exec`) — ✅ done (2026-12-31); kind parity / full stack pending P12.2+ |
| P12.2 | Kustomize manifests; k3s staging namespace on VPS (SQLite PVC, 1 replica) | 🔶 Manifests + pinned overlay images + Kustomize render/CI check done (2027-01-01); cluster apply/rollout/exec `/health` pending/unverified (owner cluster access needed) |
| P12.3 | State externalization: Postgres storage backend; workspace to PVC/shared store | 🔶 Storage layer + review minors done (2027-01-01): sync `Storage` trait + `SqliteStorage`/`PostgresStorage` selected by `POSTGRES_URL`, atomic schedule claims, explicit `erza storage migrate` with preflight, Postgres CI tests, reconnect classification, non-UTF-8 URL fail-fast, init backend output, RWO caveat docs, and opt-in `deploy/k8s/components/postgres-storage` RollingUpdate/PDB component. Cluster rollout pending a Postgres endpoint/Secret (`erza-postgres-url`); workspace sharing and a verified TLS connector remain open; see `docs/architecture/persistence.md` |
| P12.4 | Temporal dev (compose) + SDK spike (Rust vs Go bridge) | ✅ Go worker repaired/tested/CI-wired and locally verified (2027-01-01): ChatWorkflow signal→run→query, duplicate ignored, Cancel, survives worker restart; daemon `turn_seq` idempotency (storage schema v2) and ChatWorkflow continue-as-new (state carry-over test) now implemented. Residual: compose inter-container e2e on normal Docker; Rust (Option A) pending (ADR-0009) |
| P12.5 | Temporal on k8s; ChatWorkflow production (shadow → cutover); schedules → Temporal Schedules | Chats durable across deploys/restarts; UI-visible runs |
| P12.6 | TaskWorkflow + live Sana handoff (needs Phase 10 endpoint) | One real handoff completes durably end-to-end |
| P12.7 | Kafka relay + consumers; Qdrant hybrid memory; Mem0 extraction (gated per tech) | Vector recall beats keyword-only on measured queries |
| P12.8 | Graphify worker + graph tools | Erza cites repo graph in a real plan |
| P12.9 | Scale-out hardening: HPA, observability (Prometheus/Grafana/Loki), backup drills, Keystone ExternalSecrets | Replicas scale/load-tested; restore drill passed |

## 12. Resource reality check (VPS)

The VPS (4 cores, 7.6 GiB RAM, 25G free disk) already co-hosts Sana,
Keystone (~1.1G), and mediconyx. k3s + Temporal + Postgres + Kafka +
Qdrant + Mem0 + Graphify **will not comfortably fit alongside them**.
Therefore: development and spikes run on local kind/compose; the VPS
carries only the lightweight early phases (P12.2 staging). Production
cutover of the full stack (P12.5+) requires a bigger/dedicated node or
managed Kubernetes — a capacity decision for the owner before that gate,
measured with `free -m`/load at each phase.

## 13. Risks and open decisions

- **Temporal Rust SDK maturity** — spike decides (Option A vs B, §6.1).
- **Storage migration effort** — `Storage` is now a sync trait with SQLite and
  Postgres backends plus an explicit SQLite→Postgres migration (P12.3,
  2027-01-01). Remaining: provision `POSTGRES_URL`/the `erza-postgres-url`
  Secret, apply the opt-in k8s component for RollingUpdate/PDB, and solve
  workspace sharing for multi-replica runs.
- **Workspace sharing** — tool file access assumes one writer; multi-
  replica chat needs per-session workspaces or task-affinity routing
  via Temporal workflow ownership (chat workflow = session owner).
- **Secrets at scale** — SOPS-in-git interim; Keystone M3 + External
  Secrets is the target (also solves per-environment tokens for
  workers that must not hold the age private key).
- **Model economics** — free-tier models have request caps and chattier
  tool behavior (observed 2026-12-15); scaled-out Erza likely needs a
  paid model budget per activity/task class.
- **Sana contract** — TaskWorkflow design assumes her real endpoint/
  progress API (Phase 10 prerequisite); the planner/activity seam
  absorbs either shape.

## 14. Immediate next actions (separate changes, in order)

1. **P12.0 spike:** ✅ done (2026-12-21): `Dockerfile` +
   `.dockerignore` + CI `image` job (build on PRs, push
   `ghcr.io/bitspark-solutions/erza:<git-sha>` on main) + smoke test
   (daemon runs from the image; loopback bind and token auth preserved).
   No behavior change; systemd deploy remains primary.
2. **P12.1:** ✅ done (2026-12-31): `Tiltfile` + `docker-compose.yml`
   dev overlay for the `erza daemon` alone (loopback bind and token
   auth preserved; access via `docker exec`). Kind parity pending
   with P12.2.
3. **P12.2 staging manifests:** 🔶 repo work done (2027-01-01): base +
   overlays render with real images (dev `erza:dev`, staging/prod pinned to
   CI-pushed git-sha tag), Kustomize render check in CI; no rendered
   `:placeholder`. **Cluster apply/rollout/health remains pending** owner
   cluster access and reproducible evidence; earlier apply worklog is
   unverified (see P12.2 status above).
4. **P12.3 storage layer:** ✅ done (2027-01-01): `Storage` trait,
   `SqliteStorage` default, `PostgresStorage` selected by `POSTGRES_URL`
   (fail-fast, no silent fallback), atomic schedule claims, `erza storage
   migrate` with preflight/verification, Postgres CI service tests, review
   minors (reconnect classification, non-UTF-8 URL fail-fast, init backend
   output, RWO caveat docs, test gaps), `run_turns` schema v2, and the opt-in
   `deploy/k8s/components/postgres-storage` component for RollingUpdate/PDB.
   **Cluster rollout pending** a Postgres endpoint + Secret
   `erza-postgres-url`; workspace sharing and a verified TLS connector remain
   pending.
5. **P12.4 Temporal Go worker:** ✅ fixed/tested/CI-wired/locally verified
   (2027-01-01): compile defects fixed, workflow/activity tests added, all
   `cmd` binaries built by the Dockerfile, CI `go-worker` job added,
   ChatWorkflow signal→run→query + duplicate ignore + Cancel + worker-restart
   durability verified locally (host-network containers; see P12.4 status);
   daemon `turn_seq` idempotency and ChatWorkflow continue-as-new now landed.
   Residual: compose inter-container e2e on normal Docker; Option A native
   Rust SDK remains pending (ADR-0009).
6. **P12.5+:** Temporal on k8s/production ChatWorkflow and schedules, then
   TaskWorkflow + Sana handoff, Kafka/Qdrant/Mem0, Graphify, hardening per
   their gates. VPS capacity decision (§12) and cluster/endpoint resources are
   owner prerequisites; revisit this plan at each phase gate.
7. Revisit this plan at each phase gate; ADR-0006's deferred technologies
   are adopted only as their phase exits are met.

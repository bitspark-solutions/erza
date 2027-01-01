# ADR-0009: Temporal SDK decision — Go bridge worker vs native Rust SDK

Status: Accepted (initial decision 2027-01-01; corrected after repair and local
verification of the P12.4 worker, 2027-01-01)

## Context

The P12.4 spike requires deciding how Erza integrates with Temporal for long-running chat workflows. Two options are under consideration:

- **Option A (native Rust):** A native Rust Temporal SDK worker embedded inside the Erza binary. This keeps all agent logic in one process, avoids an extra service dependency, and would give the best performance and integration with Erza's existing Rust types. However, the Rust Temporal SDK ecosystem is newer and has not yet been measured for production readiness (deterministic replay, activity heartbeats, versioning, compatibility with Erza's shutdown/retry patterns).

- **Option B (Go bridge):** A small Go worker (pattern proven in the local `temporal-pipeline` project) that owns workflow orchestration. Activities in this worker call Erza's existing daemon API (`POST /run`, already takes `session_id` and `prompt`) and external systems (Sana). Erza's Rust core stays the agent/tool executor. Costs one extra small Go service but buys the mature Go SDK today, with proven signal/selector/timeout patterns.

## Decision

**Option B (Go bridge worker) is adopted for P12.4.** The Go SDK's determinism
and reliability are well-established; the extra service is small and can be
co-located on the same node.

The first 2027-01-01 acceptance entry overstated the evidence: the committed
Go worker had static compile defects and its worklog still listed verification
as next steps. After repairing the worker (imports, workflow start inputs/ID,
`UserMessage`/`Cancel` signal CLI, `QueryWorkflow` CLI, all four binaries in
the Dockerfile) and adding workflow/activity tests plus a CI `go-worker` job,
the prototype was verified locally on 2027-01-01 against Temporal auto-setup
1.26.2 + PostgreSQL 16 + the Erza daemon (mock provider): workflow ID
`chat-{session_id}`, `UserMessage{prompt, turn_seq}` signal → `RunTurn`
activity `POST /run` → `Status`/`LastResult` queries worked; duplicate turns
were ignored; a worker container restart preserved workflow state and allowed
turn 2; `Cancel` completed the workflow as `cancelled`. The local hosting
environment could not route between new Docker bridge containers, so that
verification used host-network containers; the committed compose
inter-container path still needs a normal-Docker/CI check. `go build ./...` /
`go test ./...` also passed inside `golang:1.22-alpine`.

Option A (native Rust) is recorded as a pending optimization. When the Rust Temporal SDK matures to the point of matching the Go SDK's feature set (especially deterministic signal handling, activity heartbeats with cross-process recovery, and documented migration patterns), the decision can be revisited. At that point the Go bridge can be replaced with a native worker without changing the workflow definition or the daemon API contract.

## Consequences

- **Positive:** Working, tested prototype; leverages proven Go Temporal SDK patterns; no changes to Erza's Rust core needed for P12.4; workflow state durable in Temporal PostgreSQL. Verified locally: duplicate signals ignored, worker restart preserves turns, Cancel completes the workflow.
- **Trade-off:** One additional small service (Go worker) runs alongside the Erza binary; Go module/Dockerfile add repo surface; the Erza binary does not embed the Temporal SDK (Option A deferred).
- **Production follow-ups landed (2027-01-01):** `POST /run` now supports
  optional `turn_seq` idempotency (atomic `run_turns` claims/results in SQLite
  and Postgres, schema v2, replay across restarts, failed turns release the
  claim) and `RunTurn` sends `turn_seq`; ChatWorkflow continues-as-new after
  100 turns carrying durable state, covered by Temporal test-suite tests.
- **Known residual:** normal Docker compose inter-container end-to-end
  verification remains open (local verification used host-network containers
  because this environment's Docker bridge could not route between new
  containers).

## History

- 2027-01-01: Initial ADR accepted after the P12.4 spike was recorded; the
  underlying worker had compile defects and unverified durability claims.
- 2027-01-01 (corrective): Worker repaired and covered by Go tests/CI; local
  Temporal stack verification completed (signal→run→query, duplicate ignore,
  Cancel, worker restart); compose networking caveat and P12.5 residuals
  recorded. Option A remains pending.
- 2027-01-01 (follow-up): daemon `turn_seq` idempotency and ChatWorkflow
  continue-as-new bound implemented and tested; only normal-Docker compose
  inter-container e2e remains open.

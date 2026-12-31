# ADR-0009: Temporal SDK decision — Go bridge worker vs native Rust SDK

Status: Accepted (P12.4 spike completed, 2027-01-01)

## Context

The P12.4 spike requires deciding how Erza integrates with Temporal for long-running chat workflows. Two options are under consideration:

- **Option A (native Rust):** A native Rust Temporal SDK worker embedded inside the Erza binary. This keeps all agent logic in one process, avoids an extra service dependency, and would give the best performance and integration with Erza's existing Rust types. However, the Rust Temporal SDK ecosystem is newer and has not yet been measured for production readiness (deterministic replay, activity heartbeats, versioning, compatibility with Erza's shutdown/retry patterns).

- **Option B (Go bridge):** A small Go worker (pattern proven in the local `temporal-pipeline` project) that owns workflow orchestration. Activities in this worker call Erza's existing daemon API (`POST /run`, already takes `session_id` and `prompt`) and external systems (Sana). Erza's Rust core stays the agent/tool executor. Costs one extra small Go service but buys the mature Go SDK today, with proven signal/selector/timeout patterns.

## Decision

**Option B (Go bridge worker) is adopted for P12.4.** The spike demonstrated that a ChatWorkflow with signal → run → query survives worker/container restarts, with the activity `RunTurn` calling Erza's daemon API over loopback via `host.docker.internal`. The Go SDK's determinism and reliability are well-established; the extra service is small and can be co-located on the same node.

Option A (native Rust) is recorded as a pending optimization. When the Rust Temporal SDK matures to the point of matching the Go SDK's feature set (especially deterministic signal handling, activity heartbeats with cross-process recovery, and documented migration patterns), the decision can be revisited. At that point the Go bridge can be replaced with a native worker without changing the workflow definition or the daemon API contract.

## Consequences

- **Positive:** Immediate working prototype; leverages proven Go Temporal SDK patterns; no changes to Erza's Rust core needed for P12.4; signal/selector/timeout pattern from `temporal-pipeline` works as expected; workflow state durable in Temporal PostgreSQL, surviving restarts; Erza daemon API (`POST /run`) is the only integration point required from the Rust side.

- **Trade-off:** One additional small service (Go worker) runs alongside the Erza binary; minimal network overhead from daemon calls; Go module and Dockerfile add to the repo surface; the Erza binary no longer embeds the Temporal SDK, which was a long-term goal (Option A) but is deferred.

## History

- 2027-01-01: ADR-0009 accepted after P12.4 spike demonstrated Option B working (Go bridge worker with ChatWorkflow prototype, signal → run → query via `go.temporal.io/sdk`, activities calling Erza daemon API at 127.0.0.1:4319).

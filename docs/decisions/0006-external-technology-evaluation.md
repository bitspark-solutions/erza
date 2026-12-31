# ADR-0006: Evaluation of Temporal, Kafka, mem0, Qdrant, Graphify

Status: Superseded for Phase 12 adoption direction; retained as the original
evaluation and as guidance for phased integration (owner direction recorded
in `docs/scale-out-plan.md`, 2026-12-15).

## Context

Candidates proposed for the Erza ecosystem: Temporal (durable workflows),
Kafka (event streaming), mem0 (managed memory), Qdrant (vector database),
Graphify (code/knowledge graph). Constraint context (spec §13): one small VPS
shared with Sana, minimal running services, SQLite-first, no cost without a
trigger. Each candidate is therefore evaluated as a *backend behind a seam we
already have*, adopted only when its trigger condition fires — not installed
pre-emptively. The later Phase 12 owner direction adopts Temporal, Kafka,
Qdrant, Mem0, and Graphify as target components. The original deferral
recommendations below describe the pre-Phase-12 baseline; they do not override
the phased adoption plan in `docs/scale-out-plan.md`.

## Original evaluation and current Phase 12 mapping

### Temporal — Phase 12 durable execution engine
Fit: durable chat/task execution, Erza→Sana handoffs (retries, timers,
approval waits, sagas), and schedules. P12.4 compares the Rust SDK with the
Go bridge; P12.5 introduces ChatWorkflow and Temporal Schedules, then P12.6
adds TaskWorkflow. The SQLite outbox remains the event source of truth.

### Kafka — Phase 12 event backbone
Fit: event delivery to independent memory, graph, and analytics consumers.
The versioned event envelope (spec §10) stays transport-agnostic. P12.7
introduces an outbox relay and Kafka consumers after the event-backed
workloads exist; local SQLite outbox delivery remains the fallback.

### Mem0 — Phase 12 long-term memory extraction/provider
Fit: automatic memory extraction, deduplication, and semantic recall from
completed agent turns. P12.7 connects self-hosted Mem0 through the
`MemoryProvider` seam, triggered by Kafka `run.completed` events. SQLite
memory remains available as fallback; extraction quality, privacy, and cost
are gated before production context depends on Mem0.

### Qdrant — Phase 12 vector retrieval backend
Fit: vector search over memories/skills/docs/code and hybrid FTS+vector
ranking. P12.7 adds Qdrant behind the memory retrieval seam, with embedding
provider, latency, privacy, and recall measured before production use.

### Graphify — Phase 12 repository graph/indexing component
Fit: Erza's coordinator role needs repo structure (symbols, calls, imports,
task/PR dependencies) beyond grep — project knowledge for prompt context
(Phase 8) and collaboration (Phase 10).
P12.8 adds a Graphify worker for watched repositories, stores graph results
as artifacts/queryable data, and exposes graph queries through Erza tools.
Start with Postgres tables and move to a dedicated graph store only if
measured query needs require it.

## Consequences

- Core stays: one binary + SQLite + provider API (7.8 MiB release).
- Integration remains phased: the current SQLite runtime is preserved until
  the corresponding Phase 12 gates are met. Temporal provides durable chat,
  task, and schedule execution; Qdrant provides vector search; Mem0 performs
  durable memory extraction/management; Graphify provides repository graph
  indexing and queries; Kafka transports outbox events to their consumers.
- Implementation sequence and exit criteria live in
  `docs/scale-out-plan.md`; that plan is authoritative for adoption.

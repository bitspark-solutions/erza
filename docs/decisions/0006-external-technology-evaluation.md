# ADR-0006: Evaluation of Temporal, Kafka, mem0, Qdrant, Graphify

Status: Accepted (Milestone 1 follow-up, 2026-12-11)

## Context

Candidates proposed for the Erza ecosystem: Temporal (durable workflows),
Kafka (event streaming), mem0 (managed memory), Qdrant (vector database),
Graphify (code/knowledge graph). Constraint context (spec §13): one small VPS
shared with Sana, minimal running services, SQLite-first, no cost without a
trigger. Each candidate is therefore evaluated as a *backend behind a seam we
already have*, adopted only when its trigger condition fires — not installed
pre-emptively.

## Decision per technology

### Temporal — deferred to Phase 10, trigger-based
Fit: durable Erza→Sana handoffs (retries, timers, approval waits, sagas).
Against now: Temporal server is extra stateful infra on the shared VPS, and
Milestone 1 has no long-running workflows. The spec's cheaper design comes
first: persisted SQLite event outbox with retries/idempotency (Phase 9/10).
Adopt Temporal only if workflow complexity (many concurrent long-running
handoffs needing deterministic recovery) outgrows the outbox state machine.

### Kafka — not adopted; revisit only at multi-service scale
Fit: high-throughput event backbone between many services.
Against: cluster/JVM footprint is disproportionate for one agent on one box.
The versioned event envelope (spec §10) is transport-agnostic, so a future
swap to Kafka changes the transport, not the protocol. Until then: SQLite
outbox + local delivery.

### mem0 — optional MemoryProvider backend, not core
Fit: automatic memory extraction/dedup/semantic recall (Phase 5/6 pain point
once memories are created by the agent itself rather than by CLI).
Against now: external service sends conversation data off-box, adds cost and
a hard dependency. Plan: keep SQLite memory + FTS5; introduce a
`MemoryProvider` trait seam (mirroring Hermes' `memory_provider`) when
agent-created memories arrive; mem0 (hosted or self-hosted) is one candidate
implementation behind it.

### Qdrant — Phase 6 candidate for semantic retrieval
Fit: vector search over memories/skills/docs/code, hybrid FTS+vector ranking.
Against now: memories are few and keyword search works; a vector server is
another moving part plus an embedding provider. Plan: add vector retrieval
behind the same memory seam when keyword retrieval demonstrably misses
relevant context; evaluate embedded/in-process options (e.g. SQLite vectors)
before a standalone Qdrant deployment.

### Graphify — high conceptual fit; build graph-in-SQLite first
Fit: Erza's coordinator role needs repo structure (symbols, calls, imports,
task/PR dependencies) beyond grep — project knowledge for prompt context
(Phase 8) and collaboration (Phase 10).
Plan: incrementally build nodes/edges tables in Erza's SQLite from workspace
scans (tree-sitter-class parsing), exposing graph queries to the context
builder. Reassess external graph tooling/DBs only if query complexity or
scale demands it.

## Consequences

- Core stays: one binary + SQLite + provider API (7.8 MiB release).
- Every candidate has an identified seam and an explicit adoption trigger;
  none is adopted by default.
- Revisit this ADR at Phase 6 (Qdrant/memory), Phase 9 (daemon transport),
  and Phase 10 (Temporal/Kafka/Graphify) milestones.

# ADR-0002: SQLite via bundled rusqlite (not SQLx, no DB server)

Status: Accepted (Milestone 1)

## Context

Spec proposes SQLx + SQLite. SQLx brings compile-time-checked queries and async execution, but also a large compile burden and an async-connection model that a single-user CLI does not need. The deployment target is one small VPS alongside Sana; operational simplicity matters.

## Decision

Use `rusqlite` with the `bundled` feature (compiles SQLite incl. FTS5 into the binary; no system deps, no server). Storage sits behind `erza-storage`'s own API (sessions/memory/usage), synchronous behind a `Mutex` — the async agent loop calls it at turn boundaries only. WAL, foreign keys, busy-timeout on. If concurrent daemon access (Phase 9) needs it, the storage API can be re-implemented over SQLx without touching callers.

Verified: bundled build provides FTS5 in this environment (memory search test); code degrades to LIKE search if FTS5 is absent.

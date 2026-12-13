# Erza Runtime roadmap

Status as of Milestone 1 (2026-12-11). Phase definitions per spec §11.

| Phase | Scope | Status |
|---|---|---|
| 0 — Discovery & architecture | Hermes study (REA + source), infra report, ADRs, this roadmap | ✅ Done (`docs/hermes-study.md`, `docs/infrastructure.md`, ADRs 0001–0005) |
| 1 — Rust foundation | Workspace, core types, config, errors, logging, CLI, doctor | ✅ Done |
| 2 — LLM integration | Provider trait, OpenAI-compatible adapter, streaming, usage, mock tests | ✅ Done (mock + SSE parser tested; no live call yet — needs `ERZA_API_KEY`) |
| 3 — Agent loop | Multi-turn loop, tool cycle, caps, cancellation | ✅ Done (mock-tested incl. streaming events) |
| 4 — Tool execution | Registry, schemas, dispatch, file tools, permissions | ✅ Done for file tools; shell tool deferred to Phase 7 gates |
| 5 — Persistence & memory | SQLite, migrations, sessions, resume, FTS memory | ✅ Done (reopen/resume tested) |
| 6 — Context & efficiency | Summarization compression, prompt-caching flags, usage analytics | ✅ Done: budget + extractive summary; `erza usage`; opt-in `provider.prompt_caching` (`prompt_cache_key` per profile, OpenAI-compat); memory modes keyword/semantic/hybrid (local TF-IDF behind ADR-0006 seam) |
| 7 — Security & reliability | Approvals UX, shell safety, process limits, graceful shutdown | 🔶 In progress: jail/permissions/redaction done; interactive write/shell approvals + argv-only shell tool (ADR-0007) |
| 8 — Erza identity | SOUL.md, coordinator skills, dry-run scenarios | ✅ Done: SOUL.md + example skill; `tests/scenarios.rs` dry-run e2e (write/shell denied by default, allowed writes jailed, memory recall, resume) |
| 9 — Daemon & service | Long-running mode, health, local API, systemd | ✅ Done (local): loopback API + token auth + graceful shutdown + hardening (body/prompt/concurrency limits → 413/429, access-log middleware, limits in `/health`). VPS deployment deferred on access (owner confirmed Sana lives on the VPS; see `docs/infrastructure.md`) |
| 10 — Collaboration integrations | ClickUp, GitHub, Sana handoff, CI verification | 🔶 Development complete, local-first: SQLite outbox events (`session.created`/`memory.added`/`run.completed`), `erza events dispatch` (JSONL file / HTTPS POST, bounded retries), `erza-core::collab` planners + `erza collab plan` dry-runs (`docs/architecture/collaboration.md`). Live activation parked on endpoints/credentials/VPS access — config-only, no code change |
| 11 — Advanced | MCP, plugins, scheduler, subagents, browser, multi-profile UX | ⬜ As needed |

## Technology evaluation

Temporal, Kafka, mem0, Qdrant, and Graphify are evaluated in
`docs/decisions/0006-external-technology-evaluation.md`: none adopted into the
core by default; each has a named seam and adoption trigger (memory provider,
event transport, workflow engine, project graph) revisited at Phases 6/9/10.

## Next recommended milestone

1. Live-provider smoke test with a real `ERZA_API_KEY` (`doctor` → streaming
   `run` → tool demo) — **deferred: no key available right now**; all
   development/testing proceeds offline with the mock provider.
2. VPS read-only inspection (commands in `docs/infrastructure.md`) and
   deployment alongside Sana — **deferred: Sana already lives on the VPS and
   no access path has been provided**; Erza deployment package (binary +
   `scripts/erza.service`) is prepared for when access exists.
3. Phase 11 development: interval scheduler in daemon; MCP/plugins remain
   trigger-based seams (ADR-0006).
4. Parked resources (configure at the end, no code changes): real
   `ERZA_API_KEY`, VPS access + Sana endpoint/tokens for Phase 10 live
   activation and deployment alongside Sana.

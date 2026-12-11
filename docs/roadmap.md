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
| 6 — Context & efficiency | Summarization compression, prompt-caching flags, usage analytics | 🔶 In progress: budget selection + extractive summary of dropped history; `erza usage` analytics; provider cache flags deferred. Vector retrieval (Qdrant-class) trigger-based per ADR-0006 |
| 7 — Security & reliability | Approvals UX, shell safety, process limits, graceful shutdown | 🔶 In progress: jail/permissions/redaction done; interactive write/shell approvals + argv-only shell tool (ADR-0007) |
| 8 — Erza identity | SOUL.md, coordinator skills, dry-run scenarios | ✅ SOUL.md + example skill shipped; scenario tests next |
| 9 — Daemon & service | Long-running mode, health, local API, systemd | 🔶 In progress: `erza daemon` loopback HTTP API + token auth + graceful shutdown (mock-tested offline). VPS deployment deferred — owner confirmed Sana lives on the VPS; no access/key available yet (see `docs/infrastructure.md`) |
| 10 — Collaboration integrations | ClickUp, GitHub, Sana handoff, CI verification | ⬜ Blocked on Phases 6–9 + Sana interface inspection |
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
3. Finish Phase 6: provider-aware prompt-caching flags; semantic retrieval
   behind the memory seam when keyword search demonstrably misses.
4. Finish Phase 9: daemon hardening (request limits, structured access logs).

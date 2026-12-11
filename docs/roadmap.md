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
| 6 — Context & efficiency | Summarization compression, prompt-caching flags, usage analytics | 🔶 Partial: budget selection + marker in place; summarizer + cache flags next |
| 7 — Security & reliability | Approvals UX, shell safety, process limits, graceful shutdown | 🔶 Partial: jail/permissions/redaction done; approval UX + shell next |
| 8 — Erza identity | SOUL.md, coordinator skills, dry-run scenarios | ✅ SOUL.md + example skill shipped; scenario tests next |
| 9 — Daemon & service | Long-running mode, health, local API, systemd | ⬜ Script template in repo; implementation next after VPS inspection |
| 10 — Collaboration integrations | ClickUp, GitHub, Sana handoff, CI verification | ⬜ Blocked on Phases 6–9 + Sana interface inspection |
| 11 — Advanced | MCP, plugins, scheduler, subagents, browser, multi-profile UX | ⬜ As needed |

## Next recommended milestone

1. Live-provider smoke test on the VPS (or dev machine) with a real
   `ERZA_API_KEY`: `erza doctor` → streaming `erza run` → tool demo.
2. VPS read-only inspection (commands in `docs/infrastructure.md`), then
   deploy Milestone 1 alongside Sana with its own data dir.
3. Phase 6: summarization-based compression behind `ContextBuilder`.
4. Phase 7: approval flow for writes; shell tool behind approvals + jail.

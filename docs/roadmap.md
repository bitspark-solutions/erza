# Erza Runtime roadmap

Status as of 2026-12-15: **development phases complete** (Phases 0–11 built
and tested; live provider verified locally; VPS inspected read-only).
Remaining work is resource activation — VPS deployment (pending owner
go-ahead for sudo steps) and live endpoint/token configuration. Phase
definitions per spec §11.

| Phase | Scope | Status |
|---|---|---|
| 0 — Discovery & architecture | Hermes study (REA + source), infra report, ADRs, this roadmap | ✅ Done (`docs/hermes-study.md`, `docs/infrastructure.md`, ADRs 0001–0005) |
| 1 — Rust foundation | Workspace, core types, config, errors, logging, CLI, doctor | ✅ Done |
| 2 — LLM integration | Provider trait, OpenAI-compatible adapter, streaming, usage, mock tests | ✅ Done (mock + SSE parser tested; **live-verified 2026-12-15** via OpenRouter `openai/gpt-4o-mini`: identity prompt + real tool-call cycle; streamed-usage `[DONE]`-clobber bug found & fixed with regression tests) |
| 3 — Agent loop | Multi-turn loop, tool cycle, caps, cancellation | ✅ Done (mock-tested incl. streaming events) |
| 4 — Tool execution | Registry, schemas, dispatch, file tools, permissions | ✅ Done for file tools; shell tool deferred to Phase 7 gates |
| 5 — Persistence & memory | SQLite, migrations, sessions, resume, FTS memory | ✅ Done (reopen/resume tested) |
| 6 — Context & efficiency | Summarization compression, prompt-caching flags, usage analytics | ✅ Done: budget + extractive summary; `erza usage`; opt-in `provider.prompt_caching` (`prompt_cache_key` per profile, OpenAI-compat); memory modes keyword/semantic/hybrid (local TF-IDF behind ADR-0006 seam) |
| 7 — Security & reliability | Approvals UX, shell safety, process limits, graceful shutdown | 🔶 In progress: jail/permissions/redaction done; interactive write/shell approvals + argv-only shell tool (ADR-0007) |
| 8 — Erza identity | Built-in core identity, coordinator skills, dry-run scenarios | ✅ Done: identity compiled into the core system prompt (`erza-agent::prompt`, no external SOUL.md) + example skill; `tests/scenarios.rs` dry-run e2e (write/shell denied by default, allowed writes jailed, memory recall, resume) |
| 9 — Daemon & service | Long-running mode, health, local API, systemd | ✅ Done (local): loopback API + token auth + graceful shutdown + hardening (body/prompt/concurrency limits → 413/429, access-log middleware, limits in `/health`). VPS deployment deferred on access (owner confirmed Sana lives on the VPS; see `docs/infrastructure.md`) |
| 10 — Collaboration integrations | ClickUp, GitHub, Sana handoff, CI verification | 🔶 Development complete, local-first: SQLite outbox events (`session.created`/`memory.added`/`run.completed`), `erza events dispatch` (JSONL file / HTTPS POST, bounded retries), `erza-core::collab` planners + `erza collab plan` dry-runs (`docs/architecture/collaboration.md`). Live activation parked on endpoints/credentials/VPS access — config-only, no code change |
| 11 — Advanced | MCP, plugins, scheduler, subagents, browser, multi-profile UX | 🔶 Scheduler done (`erza schedule` interval jobs run by daemon tick, e2e-proven; `docs/architecture/scheduler.md`). MCP/plugins/subagents/browser remain trigger-based seams per ADR-0006 — no external servers exist to develop/test them against yet |

## Technology evaluation

Temporal, Kafka, mem0, Qdrant, and Graphify are evaluated in
`docs/decisions/0006-external-technology-evaluation.md`: none adopted into the
core by default; each has a named seam and adoption trigger (memory provider,
event transport, workflow engine, project graph) revisited at Phases 6/9/10.

## Remaining work = resource activation only (no code changes)

Full owner checklist: **`docs/production-checklist.md`** (provider key, VPS access +
inspection, Sana/ClickUp/GitHub endpoints and tokens, decisions, verification
sequence).

1. Live-provider smoke test — ✅ **done 2026-12-15** (OpenRouter
   `openai/gpt-4o-mini`; identity + tool-call sessions persisted). One
   follow-up: re-run a short live prompt to confirm non-zero rows in
   `erza usage` after the streamed-usage fix.
2. VPS read-only inspection — ✅ **done 2026-12-15** (see
   `docs/infrastructure.md`); deployment alongside Sana is **pending
   owner go-ahead** for sudo steps. Deployment package
   (binary + `scripts/erza.service` + `scripts/erza-run.sh`) is ready;
   build the release binary locally (no Rust on the VPS).
3. Phase 10 live activation — **parked on endpoints/tokens**: set `[collab]`
   endpoints + token env vars, `dry_run = false`; dispatch via
   `erza events dispatch --url ...`. Confirm the live Sana contract at
   deployment time (planner seam already absorbs the shape).
4. Trigger-based Phase 11 expansions (MCP client, plugins, subagents,
   browser, cron) — build when a concrete external need/server appears
   (ADR-0006).

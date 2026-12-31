# Erza Runtime roadmap

Status as of 2026-12-15: **development phases complete and VPS deployment
done** (Phases 0–11 built and tested; live provider verified locally and
on the VPS `erza.service`, loopback daemon healthy with usage recorded).
Remaining work is live endpoint/token configuration (Phase 10, Sana
first) and trigger-based Phase 11 expansions. Phase definitions per
spec §11.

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
| 9 — Daemon & service | Long-running mode, health, local API, systemd | ✅ Done + **deployed on VPS (2026-12-15)**: loopback API + token auth + graceful shutdown + hardening (413/429, access-log, limits in `/health`); `erza.service` enabled/active on `127.0.0.1:4319` alongside Sana, live `/run` verified (see `docs/infrastructure.md`) |
| 10 — Collaboration integrations | ClickUp, GitHub, Sana handoff, CI verification | 🔶 Development complete, local-first: SQLite outbox events (`session.created`/`memory.added`/`run.completed`), `erza events dispatch` (JSONL file / HTTPS POST, bounded retries), `erza-core::collab` planners + `erza collab plan` dry-runs (`docs/architecture/collaboration.md`). Live activation parked on endpoints/credentials/VPS access — config-only, no code change |
| 11 — Advanced | MCP, plugins, scheduler, subagents, browser, multi-profile UX | 🔶 Scheduler done (`erza schedule` interval jobs run by daemon tick, e2e-proven; `docs/architecture/scheduler.md`). MCP/plugins/subagents/browser remain trigger-based seams per ADR-0006 — no external servers exist to develop/test them against yet |
| 12 — Scale-out (planned) | Kubernetes + Tilt; Temporal durable execution; Qdrant vector memory; Mem0 memory extraction; Graphify repository knowledge; Kafka event delivery | 🔶 P12.0 done (2026-12-21); P12.1 done (2026-12-31); P12.4 Temporal compose + Go bridge ChatWorkflow spike done (2027-01-01; Rust SDK comparison pending, ADR-0009). P12.2–3 and P12.5–9 remain per-gate; see `docs/scale-out-plan.md` |
| 13 — Local UI harness | Native Rust desktop console for daemon sessions and prompts | ✅ MVP implemented in `apps/erza-ui` with ADR-0010; browser delivery remains a separate future decision |

## Scale-out technology direction

The Phase 12 scale-out plan adopts Temporal, Kafka, Qdrant, Mem0, and
Graphify as target components, introduced in gated phases rather than in the
current single-node runtime. Temporal owns durable chat/task workflows and
schedules; Kafka carries versioned outbox events to independent consumers;
Qdrant serves vector retrieval; Mem0 extracts and manages long-term memories
behind the memory provider seam; Graphify builds repository knowledge graphs
for Erza's context and tools. The current runtime remains SQLite-first until
the relevant phase gates are implemented. See `docs/scale-out-plan.md` and
the supersession note in ADR-0006.

## Remaining work = resource activation only (no code changes)

Full owner checklist: **`docs/production-checklist.md`** (provider key, VPS access +
inspection, Sana/ClickUp/GitHub endpoints and tokens, decisions, verification
sequence).

1. Live-provider smoke test — ✅ **done 2026-12-15** (OpenRouter
   `openai/gpt-4o-mini`; identity + tool-call sessions persisted). One
   follow-up: re-run a short live prompt to confirm non-zero rows in
   `erza usage` after the streamed-usage fix.
2. VPS inspection + deployment — ✅ **done 2026-12-15** (see
   `docs/infrastructure.md`): Docker-built Linux binary + checksum-verified
   sops installed, `erza` user/`/var/lib/erza`/systemd unit live alongside
   Sana (untouched), `doctor` all-pass, live authenticated `/run` with
   usage recorded (639 tokens). Age-based SOPS secrets (ADR-0008);
   Keystone migration deferred to its M3.
3. Phase 10 live activation — **parked on endpoints/tokens**: set `[collab]`
   endpoints + token env vars, `dry_run = false`; dispatch via
   `erza events dispatch --url ...`. Confirm the live Sana contract at
   deployment time (planner seam already absorbs the shape).
4. Trigger-based Phase 11 expansions (MCP client, plugins, subagents,
   browser, cron) — build when a concrete external need/server appears
   (ADR-0006).
5. Scale-out (Phase 12) — Kubernetes + Tilt + Temporal (durable chat/task
   execution), Kafka (outbox event delivery), Qdrant (vector retrieval),
   Mem0 (memory extraction), and Graphify (repository graphs): see
   `docs/scale-out-plan.md`; P12.0/P12.1/P12.4 are complete, with later gates
   still pending.

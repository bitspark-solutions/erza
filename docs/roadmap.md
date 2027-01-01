# Erza Runtime roadmap

Status as of 2027-01-01 (truth-up after audit; see the corrective worklogs
`worklogs/2027-01-01_*_truth-up-*`): **core runtime is implemented and tested;
Phase 12 scale-out is in progress.** Phases 0, 1, 2, 4, 5, 6, 8, 9, and 13 are
complete in code/tests (live/provider and VPS checks remain documentary, as
noted); Phases 3, 7, 10, 11 have partial scope or known gaps; Phase 12 has
P12.0/P12.1 complete, P12.2 manifests ready with cluster apply pending, P12.3
storage layer shipped with cluster rollout pending, and P12.4 locally verified.
P12.5–P12.9 are not started. Phase definitions per spec §11.

| Phase | Scope | Status |
|---|---|---|
| 0 — Discovery & architecture | Hermes study (REA + source), infra report, ADRs, this roadmap | ✅ Done (`docs/hermes-study.md`, `docs/infrastructure.md`, ADRs 0001–0005) |
| 1 — Rust foundation | Workspace, core types, config, errors, logging, CLI, doctor | ✅ Done |
| 2 — LLM integration | Provider trait, OpenAI-compatible adapter, streaming, usage, mock tests | ✅ Done (mock + SSE parser tested; **live verification recorded 2026-12-15** via OpenRouter `openai/gpt-4o-mini`: identity prompt + real tool-call cycle; streamed-usage `[DONE]`-clobber bug found & fixed with regression tests) |
| 3 — Agent loop | Multi-turn loop, tool cycle, caps, cancellation | 🔶 Partial: multi-turn loop, tool cycle, and caps implemented in `erza-agent::loop_engine` (mock-tested incl. streaming events). Cancellation is not wired in the CLI/daemon (they pass `cancel = None`); cap/cancellation test coverage is absent. |
| 4 — Tool execution | Registry, schemas, dispatch, file tools, permissions | ✅ Done for file/search tools; shell (`run_command`) delivered in Phase 7 as argv-only with safety gates |
| 5 — Persistence & memory | SQLite, migrations, sessions, resume, FTS memory | ✅ Done (reopen/resume tested) |
| 6 — Context & efficiency | Summarization compression, prompt-caching flags, usage analytics | ✅ Done: budget + extractive summary; `erza usage`; opt-in `provider.prompt_caching` (`prompt_cache_key` per profile, OpenAI-compat); memory modes keyword/semantic/hybrid (local TF-IDF behind ADR-0006 seam); LLM-based summarization is a future improvement |
| 7 — Security & reliability | Approvals UX, shell safety, process limits, graceful shutdown | 🔶 In progress: approvals, argv-only shell, limits, graceful shutdown implemented. Missing: `cargo audit` CI, per-tool allowlists, audit-log table, OS sandboxing, daemon approval channel; daemon still installs the stdin approver when `approval_mode = "prompt"`. |
| 8 — Erza identity | Built-in core identity, coordinator skills, dry-run scenarios | ✅ Done: identity compiled into the core system prompt (`erza-agent::prompt`, no external SOUL.md) + example skill; `tests/scenarios.rs` dry-run e2e (write/shell denied by default, allowed writes jailed, memory recall, resume) |
| 9 — Daemon & service | Long-running mode, health, local API, systemd/container | ✅ Done in code/tests + Docker production deployment: loopback API + token auth + graceful shutdown + hardening (413/429, access-log, limits in `/health`); VPS serves `erza-docker.service` (container, not legacy `erza.service`) with live `/run` recorded 2026-12-15 (documentary evidence in `docs/infrastructure.md`) |
| 10 — Collaboration integrations | ClickUp, GitHub, Sana handoff, CI verification | 🔶 Partial / local-first only: SQLite outbox events (`session.created`/`memory.added`/`run.completed`), `erza events dispatch` (JSONL file / HTTPS POST, bounded retries), `erza-core::collab` planners + `erza collab plan` dry-runs (`docs/architecture/collaboration.md`). **No live request send path** for Sana/ClickUp/GitHub exists (`collab plan` always reports `planned_not_sent: true`; `[collab]` endpoints/tokens are only validated); CI verification scope is absent. Live activation therefore requires code changes plus resources, not config alone. |
| 11 — Advanced | MCP, plugins, scheduler, subagents, browser, multi-profile UX | 🔶 Scheduler done (`erza schedule` interval jobs run by daemon tick, e2e-proven; `docs/architecture/scheduler.md`). MCP client, plugins, subagents, browser, and multi-profile UX are absent; build only when a concrete external need/server exists. |
| 12 — Scale-out (adopted, gated) | Kubernetes + Tilt; Temporal durable execution; Qdrant vector memory; Mem0 memory extraction; Graphify repository knowledge; Kafka event delivery | 🔶 P12.0 done (2026-12-21); P12.1 daemon-only compose/Tilt done (2026-12-31); P12.2 manifests + pinned overlay images + render check done, cluster apply pending/unverified; P12.3 storage layer done/tested/merged, cluster rollout + workspace sharing + TLS follow-up + review minors pending; P12.4 Go Temporal worker fixed/tested/CI-wired and locally verified (signal→run→query, duplicate ignore, Cancel, worker restart), compose inter-container networking caveat noted; P12.5–P12.9 not started. See `docs/scale-out-plan.md`. |
| 13 — Local UI harness | Native Rust desktop console for daemon sessions and prompts | ✅ MVP implemented in `apps/erza-ui` with ADR-0010: session list, prompt submit, transcript view, Aurora theme/custom chrome, headless CLI fallback. Browser delivery remains a separate future decision; UI automated test coverage is sparse. |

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

## Remaining work (not resource-only)

Full owner checklist for resource activation is **`docs/production-checklist.md`**.
The list below separates code work from owner-provided resources/infrastructure.

1. **Phase 10 live send path (code):** implement actual Sana/ClickUp/GitHub
   request dispatch (and the CI verification scope if kept), with HTTPS
   outbox dispatch/dead-letter tests. Then owner-provided Sana endpoint/
   contract/token (`docs/production-checklist.md` §3) can activate it.
2. **Phase 3/7/13 hardening gaps (code):** wire cancellation in CLI/daemon
   and add caps/cancellation tests; add `cargo audit` CI, guard the daemon
   against `approval_mode="prompt"` stdin blocking, add Phase 7 tests and
   update security docs; add UI tests and keep browser delivery deferred
   (ADR-0010 future decision).
3. **Phase 11 trigger-based expansions (code, only with a concrete need):**
   MCP client, plugins, subagents, browser, multi-profile UX. Scheduler is
   already done.
4. **Phase 12 P12.2:** staging overlay image is pinned to the main-commit tag
   convention and renders without `:placeholder`; confirm the GHCR tag exists,
   then `kubectl apply -k`, rollout, and exec `/health` on the VPS k3s cluster
   remain **pending owner cluster access** and reproducible evidence. The
   earlier P12.2 apply worklog is unverified in the repo.
5. **Phase 12 P12.3:** storage layer is done/tested; remaining is operational
   (owner-provided Postgres endpoint + Secret `erza-postgres-url` key `url`,
   opt-in `deploy/k8s/components/postgres-storage`, cluster verification),
   plus code work for workspace sharing across replicas, TLS follow-up, and
   deferred review minors (`docs/handoffs/2026-12-31_p12-3-postgres-storage.md`).
6. **Phase 12 P12.4 residuals before P12.5:** daemon `/run` has no
   `turn_seq` idempotency (activity retries can double-append a message) and
   ChatWorkflow has no continue-as-new history bound; committed compose
   inter-container path still needs a normal-Docker/CI end-to-end check.
7. **Phase 12 P12.5–P12.9:** Temporal on k8s/production ChatWorkflow/schedules,
   TaskWorkflow + live Sana handoff (needs §3), Kafka/Qdrant/Mem0, Graphify,
   scale-out hardening. VPS capacity decision (4 cores / 7.6 GiB, §12 of the
   scale-out plan) blocks full-stack cutover; ask the owner before provisioning.

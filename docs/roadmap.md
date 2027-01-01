# Erza Runtime roadmap

Status as of 2027-01-01 (second truth-up after parallel completion work; see
`worklogs/2027-01-01_053759_truth-up-p12-2-p12-4-verification.md` and
`worklogs/2027-01-01_061114_parallel-completion-phase3-7-10-p12.md`):
**core runtime is implemented and tested;
Phase 12 scale-out is in progress.** Phases 0–6, 8, 9, 10, and 13 are complete
in code/tests (live/provider and VPS checks remain documentary, as noted);
Phase 7 has residual hardening gaps, Phase 11 remains intentionally
trigger/owner-scoped, and Phase 12 has P12.0/P12.1/P12.4 complete,
P12.2 manifests ready with cluster apply pending, P12.3 storage layer shipped
with cluster rollout pending, and P12.5–P12.9 not started. Phase definitions
per spec §11.

| Phase | Scope | Status |
|---|---|---|
| 0 — Discovery & architecture | Hermes study (REA + source), infra report, ADRs, this roadmap | ✅ Done (`docs/hermes-study.md`, `docs/infrastructure.md`, ADRs 0001–0005) |
| 1 — Rust foundation | Workspace, core types, config, errors, logging, CLI, doctor | ✅ Done |
| 2 — LLM integration | Provider trait, OpenAI-compatible adapter, streaming, usage, mock tests | ✅ Done (mock + SSE parser tested; **live verification recorded 2026-12-15** via OpenRouter `openai/gpt-4o-mini`: identity prompt + real tool-call cycle; streamed-usage `[DONE]`-clobber bug found & fixed with regression tests) |
| 3 — Agent loop | Multi-turn loop, tool cycle, caps, cancellation | ✅ Done: multi-turn loop, tool cycle, caps (`max_turns`, `max_tool_calls_per_turn`), and cancellation (before start, between streaming events, in-flight non-streaming race) implemented and tested; CLI `run`/`chat` and daemon graceful shutdown wire cancellation (signal/Terminate). |
| 4 — Tool execution | Registry, schemas, dispatch, file tools, permissions | ✅ Done for file/search tools; shell (`run_command`) delivered in Phase 7 as argv-only with safety gates |
| 5 — Persistence & memory | SQLite, migrations, sessions, resume, FTS memory | ✅ Done (reopen/resume tested; schema v2 adds `run_turns` idempotency claims/results with idempotent SQLite/Postgres upgrade and migration support) |
| 6 — Context & efficiency | Summarization compression, prompt-caching flags, usage analytics | ✅ Done: budget + extractive summary; `erza usage`; opt-in `provider.prompt_caching` (`prompt_cache_key` per profile, OpenAI-compat); memory modes keyword/semantic/hybrid (local TF-IDF behind ADR-0006 seam); LLM-based summarization is a future improvement |
| 7 — Security & reliability | Approvals UX, shell safety, process limits, graceful shutdown | 🔶 Partial: approvals, argv-only shell, limits, graceful shutdown implemented; `cargo audit` CI added; daemon now fails fast for `approval_mode="prompt"` without pre-approved writes (no stdin approver); shell timeout+kill, daemon 429/access-log/limits/graceful-shutdown tests added; per-profile tool allowlists/denylists (`runtime.allowed_tools`/`runtime.denied_tools`) enforced in model tool definitions and dispatch (tested). Remaining: interactive/remote daemon approval channel, dedicated audit-log table/retention, OS-level sandboxing. |
| 8 — Erza identity | Built-in core identity, coordinator skills, dry-run scenarios | ✅ Done: identity compiled into the core system prompt (`erza-agent::prompt`, no external SOUL.md) + example skill; `tests/scenarios.rs` dry-run e2e (write/shell denied by default, allowed writes jailed, memory recall, resume) |
| 9 — Daemon & service | Long-running mode, health, local API, systemd/container | ✅ Done in code/tests + Docker production deployment: loopback API + token auth + graceful shutdown + hardening (413/429, access-log, limits in `/health`); VPS serves `erza-docker.service` (container, not legacy `erza.service`) with live `/run` recorded 2026-12-15 (documentary evidence in `docs/infrastructure.md`); `/run` now supports optional `turn_seq` idempotency (atomic claims, replay across restarts, 409 for concurrent pending, failed turn releases claim) |
| 10 — Collaboration integrations | ClickUp, GitHub, Sana handoff, CI verification | ✅ Done in code/tests: outbox events (`session.created`/`memory.added`/`run.completed`), `erza events dispatch` (JSONL / HTTPS-or-loopback HTTP with auth, attempt tracking, 5-try dead-letter), `erza-core::collab` planners, `erza collab plan` (always dry-run preview), and real `erza collab send` (refuses `dry_run=true`, requires endpoint + token env var, POSTs JSON with bearer auth, bounded redacted errors). Loopback HTTP tests cover all three integrations and outbox dispatch/dead-letter. Live activation now needs only owner-provided endpoints/tokens and `dry_run = false`. |
| 11 — Advanced | MCP, plugins, scheduler, subagents, browser, multi-profile UX | 🔶 Partial: scheduler done (`erza schedule` interval jobs run by daemon tick, e2e-proven; `docs/architecture/scheduler.md`). MCP client, plugins, subagents, browser, and multi-profile UX are absent. These are product/external-server-scoped (browser delivery is explicitly deferred to a future ADR-0010 decision); build only after owner scope/need is confirmed. |
| 12 — Scale-out (adopted, gated) | Kubernetes + Tilt; Temporal durable execution; Qdrant vector memory; Mem0 memory extraction; Graphify repository knowledge; Kafka event delivery | 🔶 P12.0 done (2026-12-21); P12.1 daemon-only compose/Tilt done (2026-12-31); P12.2 manifests + pinned overlay images + render check done, cluster apply pending/unverified; P12.3 storage layer done/tested/merged incl. review minors (reconnect classification, non-UTF-8 `POSTGRES_URL`, init backend output, test gaps, stale comments, RWO caveat), cluster rollout + workspace sharing + TLS connector remain pending; P12.4 Go Temporal worker fixed/tested/CI-wired, locally verified (signal→run→query, duplicate ignore, Cancel, worker restart), and extended with daemon `turn_seq` idempotency, `RunTurn` sending `turn_seq`, and ChatWorkflow continue-as-new state carry-over; normal-Docker compose inter-container e2e caveat noted; P12.5–P12.9 not started. See `docs/scale-out-plan.md`. |
| 13 — Local UI harness | Native Rust desktop console for daemon sessions and prompts | ✅ MVP implemented in `apps/erza-ui` with ADR-0010: session list, prompt submit, transcript view, Aurora theme/custom chrome, headless CLI fallback, and 8 display-free helper unit tests. Browser delivery remains a separate future decision. |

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

## Remaining work

Full owner checklist for resource activation is **`docs/production-checklist.md`**.
The list below separates code work from owner-provided resources/infrastructure.

1. **Phase 7 residual hardening (code):** interactive/remote daemon approval
   channel, dedicated audit-log table and retention, OS-level sandboxing for the
   daemon user. (Cancellation, cargo audit CI, daemon prompt guard, shell/daemon
   tests, and per-profile tool allowlists/denylists are done.)
2. **Phase 11 scope/owner decisions:** MCP client, plugins, subagents,
   browser, multi-profile UX. No concrete external server/spec exists yet;
   browser delivery needs an owner decision (ADR-0010). Scheduler is done.
3. **Phase 10 live activation (resources only):** set `[collab]` endpoints,
   token env vars (`ERZA_SANA_TOKEN`/`ERZA_CLICKUP_TOKEN`/`ERZA_GITHUB_TOKEN`),
   and `dry_run = false`; verify with `erza collab send` and
   `erza events dispatch --url` (Sana first per owner order).
4. **Phase 12 P12.2:** staging overlay image is pinned to the main-commit tag
   convention and renders without `:placeholder`; confirm the GHCR tag exists,
   then `kubectl apply -k`, rollout, and exec `/health` on the VPS k3s cluster
   remain **pending owner cluster access** and reproducible evidence. The
   earlier P12.2 apply worklog is unverified in the repo.
5. **Phase 12 P12.3:** storage layer + review minors are done/tested; remaining
   is operational (owner-provided Postgres endpoint + Secret
   `erza-postgres-url` key `url`, opt-in
   `deploy/k8s/components/postgres-storage`, cluster verification), plus code
   work for workspace sharing across replicas and a verified TLS connector for
   managed Postgres endpoints.
6. **Phase 12 P12.4:** daemon `turn_seq` idempotency and ChatWorkflow
   continue-as-new are now implemented/tested; remaining is running the
   committed compose inter-container e2e on a normal Docker/CI host.
7. **Phase 12 P12.5–P12.9:** Temporal on k8s/production ChatWorkflow/schedules,
   TaskWorkflow + live Sana handoff (needs §3), Kafka/Qdrant/Mem0, Graphify,
   scale-out hardening. VPS capacity decision (4 cores / 7.6 GiB, §12 of the
   scale-out plan) blocks full-stack cutover; ask the owner before provisioning.

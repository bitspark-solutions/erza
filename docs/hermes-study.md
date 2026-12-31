# Hermes Agent study (Phase 0)

> Current harness reference (Hermes `main` at 2027-01-01): see
> `docs/hermes-harness-reference.md`. This file remains the historical Phase 0
> inventory at the commit below.

Reference studied: <https://github.com/NousResearch/hermes-agent> at commit
`28e99c8ceaaa99323665ba0d97ed2cb099e8561a` (shallow clone, 2026-12-11).
License: **MIT** (Copyright © 2025 Nous Research). Erza is an independent Rust
reimplementation inspired by its architecture; no upstream code is copied.

## REA evidence (performed with the REA MCP server)

- `inspect_artifact` on the cloned tree (directory inventory):
  subject SHA-256 `bcdd26f62f2a18226b3d97ca421fed462901ade05d646fbb59576dd21d0da29a`,
  31,033 files / 31,859 graph nodes, complete within view; retained parent
  evidence `ev_e41525d9627db8fccd4d3bd56ebd972afb5c3855f3dd3f937e0b8ee558f1b5c6`.
  Limitation (REA): inventory establishes identity/structure only, not runtime behaviour.
- `analyze_javascript_application` on `web/` (dashboard UI, structure-only):
  retained parent `ev_a5f0c8cecf4680c5dba119e53d536311df2007d8648c3b2aba762cb367468f88`;
  coverage partial, semantic analysis not requested, 3,408 semantic unknowns —
  so the web UI graph is treated as indicative (routes/endpoints candidates),
  not exhaustive, and is irrelevant to Milestone 1 scope.
- REA has no Python-source analysis route, so the Python core was studied with
  ordinary source inspection (files cited below). Static analysis never
  establishes runtime execution; claims here are structural.

## Observed Hermes architecture (source inspection)

| Area | Observed in upstream | Erza disposition |
|---|---|---|
| Agent loop | `run_agent.py` `AIAgent`; `agent/conversation_loop.py` + many `turn_*` modules (turn_context, turn_tool_round, turn_final_response, turn_recovery…) | Implemented (simplified): `erza-agent::loop_engine`, bounded turns/tool-calls, cancellation |
| Provider abstraction | `providers/base.py` declarative `ProviderProfile` (auth/endpoints/quirks); profiles as plugins under `plugins/model-providers/<name>/`; registry in `providers/__init__.py` | Implemented: `LlmProvider` trait + factory; OpenAI-compatible adapter first (ADR-0003) |
| Transports | `agent/transports/`: `chat_completions`, `anthropic`, `codex`, `bedrock`, MCP server | Deferred except Chat Completions wire format |
| Tool calling | `tools/schemas.py` (definitions/toolsets), `tools/calls.py` `handle_function_call`, `model_tools.py` shim | Implemented: registry + permission-filtered definitions + dispatch with timeout |
| Tool approval/security | `approval/` package (42 files), `tools/approval*.py`, `agent/redaction`, `secret_sources` | Partial: permission levels + secret-file denial + redaction now; interactive approval flow deferred (Phase 7) |
| Prompt assembly | `agent/prompt_builder.py`, `system_prompt.py`, `coding_context.py` | Implemented: layered `ContextBuilder` (stable vs volatile split) |
| Sessions | `hermes_state.py` `_SessionDB` (SQLite), `session_rules/`, `session_retention.py` | Implemented: SQLite sessions/messages, resumable |
| Long-term memory | `agent/memory_provider.py`, `memory_manager.py`, `memory_context.py` (pluggable providers) | Implemented (basic): SQLite memory items + FTS5 retrieval, top-k only |
| Context compression | `agent/context_compressor*.py` (~15 files), `conversation_compression*.py`, `trajectory_compressor.py` | Designed; Milestone 1 = budget-based history selection with explicit omission marker. Summarization = Phase 6 |
| Prompt caching | `agent/prompt_caching.py`, `prompt_cache_boundary/routes/scope/lifecycle` | Designed-in (stable prompt ordering); provider-aware flags deferred to Phase 6 |
| Skills | `skills/*/SKILL.md` YAML frontmatter (name/description/version/platforms, `metadata.hermes.tags`) | Implemented (discovery + on-demand load; index-only injection) |
| Config | `cli-config.yaml.example`, `hermes_yaml.py`, `gateway/config*.py` | Implemented: TOML + env overrides (ADR-0004) |
| Profiles | `pm/` (60 files), per-user `HERMES_HOME` plugin overrides | Designed: profile-aware storage/config; only `erza` instantiated |
| Gateway | `gateway/` (446 files): channels, control socket, authz | Deferred (Phase 9 daemon); no network surface in Milestone 1 |
| Scheduling | `cron/` (70 files) | Deferred (Phase 11) |
| MCP | `agent/transports/hermes_tools_mcp_server.py`, `acp_adapter/` | Deferred (Phase 11) |
| Plugins | `plugins/` (302 files), `plugin-catalog/` | Deferred; trait seams exist (provider/tool/memory) |
| CLI | `hermes_cli/` (992 files), `cli.py`, TUI (`ui-tui/`, `tui_gateway/`) | Implemented (subset): init/doctor/config/run/chat/session/memory/tools/skills |
| Logging/diagnostics | `hermes_logging.py`, `hermes_cli/doctor.py`, startup watchdog | Partial: `tracing` + `erza doctor` |
| Identity | repo-root `SOUL.md` | Implemented: Erza identity compiled into the core system prompt (`erza_agent::prompt`) — the identity content without a separate soul file (owner decision, 2026-12-15) |

## What Erza deliberately does not copy

Hermes' scale (31k files, gateway + desktop + TUI + evals) is far beyond the
Milestone-1 need. Erza takes the proven seams — provider profiles, turn loop
with tool rounds, layered prompts, pluggable memory, SKILL.md skills, and
identity-in-prompt (Hermes' SOUL.md pattern, folded into Erza's core prompt)
— and leaves channels, desktop UI, evals, and multi-transport sprawl
to later phases driven by real requirements.

# Hermes Agent harness reference (current study)

Reference studied: <https://github.com/NousResearch/hermes-agent> at `main`
commit `2f30d170e2afee36970fa6ba6b18bdb531c8928f` (docs inspected 2027-01-01).
License: **MIT** (Copyright © 2025 Nous Research). Erza is an independent Rust
reimplementation inspired by Hermes' architecture; no upstream code is copied.

This complements the Phase 0 study in `docs/hermes-study.md` and is the
working reference for Erza's harness: how Hermes actually works, and how each
mechanism maps into the Rust Erza runtime. Hermes' `SOUL.md` file is
deliberately **not** part of Erza; its purpose is blended into Erza's harness
and compiled identity prompt (see §5).

Hermes docs used: `apps/docs/content/en/developer-guide/{architecture,
agent-loop,prompt-assembly,tools-runtime,context-compression-and-caching,
session-storage,cron-internals,gateway-internals}.md`,
`.../user-guide/features/{memory,skills,personality,mcp}.md`, and the
repository `README.md`.

## 1. What an agent harness is

A harness is the deterministic runtime around a model: the loop, tool
registry and exposure, permissions/sandbox, context and memory handling,
session persistence, orchestration (subagents/cron), and the surfaces that
feed it. Hermes' architecture page states the core design principles:

- **Prompt stability** — the system prompt does not change mid-conversation;
  cache-breaking mutations happen only on explicit user actions.
- **Observable execution** — every tool call is visible; progress callbacks
  feed CLI, gateway, and editor surfaces.
- **Interruptible** — model calls and tool execution can be cancelled.
- **Platform-agnostic core** — one `AIAgent` serves CLI, gateway, ACP, API,
  batch, cron; surface differences live at entry points.
- **Loose coupling** — optional subsystems use registries and availability
  gates, not hard dependencies.
- **Agent isolation** — each profile has its own home, config, memory,
  sessions, and process identity.

## 2. Hermes harness mechanics

### 2.1 One core loop, many surfaces

All entry points create the same `AIAgent`: CLI/TUI, messaging gateway, ACP
(editor), API server, batch runner, and cron. Platform-specific tool
availability is expressed as **toolsets/presets** (for example `hermes-cli`,
`hermes-acp`, `hermes-api-server`, `hermes-cron`, `hermes-webhook`) rather than
forking the loop.

Turn lifecycle (`agent-loop` docs):

1. Generate `task_id`; append user message.
2. Build or reuse the cached system prompt.
3. Preflight context compression when above the threshold (~50%).
4. Build provider-specific API messages (chat completions, Codex Responses,
   Anthropic Messages, Bedrock Converse, Codex app-server).
5. Inject ephemeral call-time layers (budget pressure, hooks), apply prompt
   caching markers.
6. Make an interruptible provider call.
7. If tool calls: dispatch them, append results, loop; else persist session,
   flush memory, and return.

The loop also tracks iteration budgets, supports provider fallback chains,
and emits retry receipts for recovery episodes (invalid tool arguments,
unknown tools, provider backoff).

### 2.2 Prompt assembly (three cached tiers + ephemeral layers)

Hermes' `agent/system_prompt.py` / `prompt_builder.py` order:

| Tier | Content |
|---|---|
| `stable` | Identity (`SOUL.md` or built-in fallback), tool/model guidance, coding operating brief |
| `context` | Caller system message, project context files (first match: `.hermes.md`/`HERMES.md` → `AGENTS.md` → `CLAUDE.md` → `.cursorrules`), worktree git snapshot, operator/platform hints |
| `volatile` | Skills index, frozen `MEMORY.md` snapshot, frozen `USER.md` profile snapshot, external memory provider block, timestamp/session/model/provider, runtime environment hint (host/home/cwd) |

Rules that matter:

- The cached system prompt is assembled once per session; stable-first
  ordering preserves provider prefix caching.
- Memory and skill-index changes made mid-session reach the model through
  one-shot notes/ephemeral layers, not by mutating the cached prompt.
- Context files are security-scanned for prompt injection, truncated, and
  one project-context type is selected by priority.
- Ephemeral overlays (`ephemeral_system_prompt`, prefill, hooks, later-turn
  recall) never enter the persisted cached prompt.
- Hermes treats the rendered prompt + tool schemas as a **prompt surface**:
  committed fixtures plus a CI diff job with token deltas review changes to
  it like code (`scripts/ci/prompt_surface.py`).

### 2.3 Tools: registration vs exposure, dispatch, safety

- **Registration**: each tool module registers into a central registry with
  name, toolset, JSON schema, handler, optional `check_fn`, async flag.
  Registration is separate from **exposure**: `get_tool_definitions()` filters
  tools by enabled/disabled toolsets, platform preset, `check_fn` availability
  (exceptions = unavailable), and dynamic schema patching for tools that call
  other tools.
- **Toolsets**: named bundles and composite sets (e.g. `coding`, `file`,
  `terminal`, `web`, `browser`, `delegation`, `cronjob`, `computer_use`).
- **Dispatch**: model `tool_call` → agent-loop interception for agent-state
  tools (`todo_list`, `memory`, `session_search`, `delegate_task`) → plugin
  `pre_tool_call` hook → registry dispatch → `post_tool_call` hook → JSON
  result (errors wrapped as JSON, never uncaught exceptions).
- **Concurrency**: batches are split into parallel-safe and sequential
  segments; results are stored in call order even when execution finishes out
  of order; interactive tools force sequential execution.
- **Approval**: dangerous-command pattern gate (`approval/gate.py`) prompts
  approve/deny/allow-permanently, tracks session approvals, optional smart
  approval/auxiliary LLM, persisted command allowlist.
- **Execution backends**: local, Docker, SSH, Modal, Daytona, Vercel Sandbox
  + plugin backends; per-task cwd overrides, background process registry,
  PTY, process result receipts with redaction.
- **Other tool families**: file tools (`read_file`, `write_file`, `patch`,
  `search_files`), web search/extract, browser via CDP, code execution,
  vision, image generation, TTS, `computer_use` background desktop control
  (cua-driver), MCP client, and plugin-registered tools.

### 2.4 Memory and sessions

- **Bounded curated memory** lives as `MEMORY.md` (agent notes, 2,200 chars)
  and `USER.md` (user profile, 1,375 chars) in the profile home; both are
  injected as frozen snapshots at session start. Writes go through the
  `memory` tool (`add`/`patch`/`remove` batch; `target: memory|user`).
  Limits fail loudly instead of truncating; the agent must consolidate in
  the same turn. Open chats get one-shot notes for memory changes made
  elsewhere.
- **Session storage**: SQLite (`state.db`, WAL) with full message history,
  FTS5 + trigram search, model usage attribution, session lineage across
  compression, compression locks, worker/admission ledgers, and a single
  session-authority writer (gateway). Named profiles are isolated directories
  with their own DB/config/memory.
- **Session search** (`session_search`) recalls past sessions; Hermes advises
  `/new` boundaries so memory snapshots and session recall do useful work.
- Memory providers are pluggable (Honcho, Mem0, etc.) behind a provider seam.

### 2.5 Context compression and prompt caching

- Pluggable `ContextEngine` ABC; default `ContextCompressor` uses lossy
  summarization. In-loop compression fires at ~50% of model context (using
  provider-reported usage anchors + rough deltas); gateway session hygiene
  fires at ~85% as a safety net. Compression protects the last N messages
  (`compression.protect_last_n`, default 20), never splits tool-call/result
  pairs, flushes memory first, and creates a child session lineage.
- Prompt caching: stable-tier ordering and explicit cache breakpoints
  (Anthropic; other providers have their own flags). Token accounting uses
  provider usage anchors persisted on the session row, not only char
  estimates.

### 2.6 Skills

- `SKILL.md` documents (YAML frontmatter + body), progressive disclosure:
  only name/description index goes in the prompt; `skill_view` loads full
  content/references/scripts on demand.
- Agent-managed procedural memory via `skill_manage` (create/update/delete)
  and a Skills Hub compatible with agentskills.io; skills are enabled/disabled
  per platform/toolset.
- Skills are the home for reusable procedures; memory stays for facts that
  apply every session.

### 2.7 Subagents / delegation

- `delegate_task` spawns isolated subagents with their own conversation,
  terminal session, toolset, provider/model route, and iteration budget;
  only the final summary returns to the parent. Actions include
  spawn/list/steer/stop/continue; async delegation bookkeeping is persisted.

### 2.8 Cron, gateway, plugins, MCP, surfaces

- **Cron** jobs are first-class agent tasks (not shell jobs): schedule
  expressions/timezones, attached skills/scripts, run history, delivery to a
  platform via a durable delivery queue; each tick creates a fresh agent.
- **Gateway** is a long-running process with platform adapters, unified
  session routing, pairing/allowlists, slash commands, hook discovery, cron
  ticking, delivery obligations, and cross-session mirroring.
- **Plugins** have three discovery sources (user, project, pip entry points),
  register tools/hooks/commands, memory/context-engine providers, terminal
  backends; tool overrides require explicit operator opt-in.
- **MCP** servers contribute dynamic tools/toolsets through a client manager.
- **ACP** exposes the same agent to editors (VS Code/Zed/JetBrains) over
  stdio JSON-RPC; desktop/mobile surfaces share the same gateway/session
  authority.

## 3. How Erza maps onto this reference

Erza's direction is a **completely Rust** implementation of this harness
model, not a Python fork: one loop, the same seams, native crates, and
Hermes' lessons applied where they fit the existing milestones.

| Harness area | Hermes reference | Erza now (2027-01-01) | Follow-up direction in Erza |
|---|---|---|---|
| Core loop | Turn phases, recovery receipts, interruptible APIs, fallback | `erza-agent::loop_engine`: bounded turns/tool calls, cancellation, streaming events, persisted steps | Keep loop independent of CLI/provider; add turn-phase recovery/fallback seams when needed |
| Provider | Provider profiles, 5 API modes, fallback chains | `LlmProvider` trait + OpenAI-compatible adapter + mock; config/environment overrides | Profiles/fallbacks behind the existing trait; no changes to loop callers |
| Prompt assembly | `stable` → `context` → `volatile`, ephemeral layers, prompt-surface fixtures | `ContextBuilder` with compiled identity, skill index, memory hits, budgeted history + omission marker | Adopt three-tier stable-first layout, project context files, frozen memory snapshots, one-shot change notes, and committed prompt-surface snapshots/diff tests |
| Identity / `SOUL.md` | `SOUL.md` at slot #1; `/personality` overlays | Identity compiled into `erza_agent::prompt::erza_system_instructions` (no external identity file) | **No `SOUL.md` file.** Blend its purpose — identity, tone, communication defaults, behavioral posture — into the harness prompt (stable tier) and profile/config; keep it compiled, versioned, and tested. Project rules belong in `AGENTS.md`/context, not identity |
| Tools | Registry vs toolset exposure, `check_fn`, hooks, agent-level tools, approval gate, backends | `erza-tools` registry, permission-filtered definitions, workspace jail, timeouts, write/shell approval mode (ADR-0007) | Separate registration from exposure via toolsets/surface presets; availability gates; pre/post hooks seam; dangerous-pattern approvals/allowlists; sandbox/backend abstraction later |
| Storage | SQLite WAL + FTS5, lineage, single-writer authority, profile isolation | `erza-storage` SQLite + profiles/sessions/messages/tool calls/usage/memory/outbox/schedules; P12.3 adds `Storage` trait + Postgres + migration (see design/plan docs) | Use backend trait for SQLite/Postgres; add session search, lineage/compaction generations, and single-writer-safe concurrency semantics |
| Memory | Bounded `MEMORY.md`/`USER.md` snapshots, `memory` tool, session search, providers | SQLite memory items + FTS5/LIKE/TF-IDF retrieval, top-k only, `erza memory` CLI | Memory write tool with bounded stores and explicit consolidation; session search; external memory provider seam (Mem0 under P12.7 gate) |
| Skills | `SKILL.md` progressive disclosure, agent-managed skills, per-surface enablement | Discovery + skill index + on-demand load; example skill | Agent-managed skill write/validate, per-toolset enablement, references/scripts loading, skill tests |
| Context efficiency | Context engine plugin, thresholds from usage anchors, protect last N, lineage | Token budget + extractive summary, usage analytics, prompt-cache key flag | Pluggable context engine seam, provider-anchored thresholds, summarize with lineage, protect tool pairs |
| Subagents | `delegate_task` isolated contexts/toolsets/budgets, summary-only return | Not yet (Phase 11 seam, trigger-based) | Add delegation behind loop/agent-tool interception: isolated context, explicit toolset/budget, persisted child sessions, no shared mutable state |
| Scheduler | Cron agent tasks, skills attached, delivery queue | Phase 11 interval schedules in daemon; P12.3 makes claims atomic across replicas | Cron expressions/timezones, attached skills, per-run session history, durable delivery, Temporal schedules in P12.5 |
| Surfaces | Gateway platforms, ACP, desktop/mobile, API | CLI, loopback daemon HTTP API, native Rust UI (Phase 13) | Keep one core agent with surface toolset presets; loopback/token boundary stays; add ACP/desktop surfaces only as real needs appear |
| Plugins/MCP/browser/computer-use | Plugin hooks, MCP dynamic tools, CDP browser, cua-driver computer-use | Trigger-based seams per ADR-0006; no servers to test against yet | Land behind traits/registries and `check_fn`-style availability once concrete servers/tools exist; keep default tool exposure small |
| Safety/reliability | Prompt-injection scans, dangerous command gate, sandbox backends, secret redaction, retry receipts | Workspace jail, permissions, redaction, approvals, graceful shutdown, daemon limits | Bring over prompt-injection scanning and explicit allowlists with the toolset/prompt work; sandboxing per execution backend when shell tool is enabled |

Existing ADRs remain the authority for delayed tech adoptions (ADR-0002
SQLite default, ADR-0006 phased evaluation, ADR-0007 approvals, ADR-0009
Temporal SDK, ADR-0010 Rust UI).

## 4. Translating Hermes patterns into Rust/Erza idioms

- **Compile-time registries over import-time magic**: explicit registration
  lists (like Hermes' checked `_TOOL_MODULES`) or inventory-style crates with
  a startup consistency test; no runtime discovery that can silently miss a
  tool.
- **Traits for plural backends**: `LlmProvider`, `Storage`, memory provider,
  context engine, terminal backend, tool registry — matching Hermes' ABC/
  plugin seams without Python dynamic imports.
- **Toolsets as data, not separate loops**: a surface/preset maps to an
  allowed toolset list; availability checks filter schemas; dynamic schema
  patching mirrors Hermes' rule that tools referencing other tools only
  mention exposed ones.
- **Async at I/O boundaries**: Tokio for provider/HTTP/tools; storage remains
  synchronous behind its trait (P12.3) and runs blocking Postgres work on its
  dedicated worker thread.
- **Prompt stability is a testable contract**: build the prompt surface as
  pure functions over inputs; add snapshot tests for CLI/daemon/UI surfaces
  and use stable ordering for cache prefixes.
- **Identity in the harness, not a file**: Erza's identity and operating
  posture are Rust constants/templates in the prompt builder (already true in
  `erza_agent::prompt`), optionally parameterized by profile config for
  surface/preset without reading a `SOUL.md` from disk or cwd. This is the
  SOUL.md purpose folded into the harness: same slot #1, same stability,
  no separate persona file to drift or leak.
- **Bounded state and loud limits**: memory/snapshot limits return errors
  rather than truncating silently; sessions remain durable; long histories
  compact with explicit lineage/markers.
- **One core, multiple surfaces**: coding harness (CLI/daemon workspace,
  tools/tests/approvals/worktrees) and desktop planning/assistant (UI,
  browser/docs/Notion/scheduling/memory with human approvals) are surface +
  toolset + skill configurations of the same Erza harness, not separate agent
  loops.

## 5. Erza product identity decision (recorded)

- Erza is an independent Rust harness. **Do not add a `SOUL.md` file or load
  identity from the working directory.**
- The concept/purpose of Hermes' `SOUL.md` — who the agent is, how it speaks,
  defaults for directness/uncertainty, when to act vs ask — lives in Erza's
  harness: the stable-tier identity template compiled into the prompt builder
  (today `erza_agent::prompt::erza_system_instructions`) plus profile/config
  layer once profiles/presets exist.
- Project instructions remain repo context (`AGENTS.md`, `.hermes.md`/`ERZA.md`
  equivalent as later added), memory remains storage-backed with bounded
  snapshots, and skills remain procedural markdown loaded on demand.
- This decision does not change the P12.3 storage plan or daemon API; the
  Hermes reference guides harness/prompt/tool/memory work as those phases are
  implemented.

## 6. Sources

- Hermes repository: <https://github.com/NousResearch/hermes-agent> (`main`
  commit `2f30d170e2afee36970fa6ba6b18bdb531c8928f`, 2027-01-01; MIT).
- Hermes docs:
  - `apps/docs/content/en/developer-guide/architecture.md`
  - `apps/docs/content/en/developer-guide/agent-loop.md`
  - `apps/docs/content/en/developer-guide/prompt-assembly.md`
  - `apps/docs/content/en/developer-guide/tools-runtime.md`
  - `apps/docs/content/en/developer-guide/context-compression-and-caching.md`
  - `apps/docs/content/en/developer-guide/session-storage.md`
  - `apps/docs/content/en/developer-guide/cron-internals.md`
  - `apps/docs/content/en/developer-guide/gateway-internals.md`
  - `apps/docs/content/en/user-guide/features/{memory,skills,personality,mcp}.md`
- Prior Phase 0 study: `docs/hermes-study.md`.

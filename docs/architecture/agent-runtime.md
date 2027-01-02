# Agent runtime

`erza-agent::loop_engine::AgentLoop::run_turn` is the execution heart. It is
independent of the CLI: the CLI only forwards stdin/stdout and streaming events.

## Turn algorithm

1. Validate input and session existence; persist the user message.
2. For each model turn (≤ `runtime.max_turns`, default 12):
   a. Load persisted history; retrieve top-5 relevant memories (FTS/LIKE) for
      the current input — never the whole memory store.
   b. Build context via `ContextBuilder` (stable system → memory → budgeted history).
   c. Call the provider (streaming when enabled: events forwarded to the caller
      channel while the response is folded into one `CompletionResponse`).
   d. Persist the assistant message + usage record.
   e. No tool calls → return final text. Tool calls → execute each through the
      registry (permission/timeout/redaction), persist tool-call row + `Role::Tool`
      message, then loop so the model sees results.
3. Hard caps: `max_tool_calls_per_turn` (default 16) aborts with a typed error;
   exceeding `max_turns` likewise. Cancellation via a `watch<bool>` checked
   between steps and raced against non-streaming calls.

## Prompt/context assembly (`prompt.rs`)

Layered, stable-first ordering for provider prompt caching:

1. System instructions incl. the built-in Erza identity (compiled into
   `erza_agent::prompt::erza_system_instructions` — no external identity
   file) + tool guidance + skill **index**
   (names/descriptions only) — one stable system message.
2. Relevant memory hits — separate system message, only when non-empty.
3. Conversation history selected newest-first within `context_token_budget`
   (≈ chars/4 estimate). When older messages are dropped, an explicit
   `[context budget: N earlier message(s) omitted …]` marker is inserted —
   nothing is dropped silently, and full history remains in SQLite.

Phase 6: dropped segments are summarized deterministically (extractive
per-message digest, capped) into a labelled system message — no extra LLM
call. LLM-based summarization (Hermes-style compressor) is a future
improvement behind the same seam; `erza usage` exposes recorded token
analytics.

## Subagents (Phase 11)

`AgentSubagentRunner` (`subagent.rs`) implements the `erza-tools`
`SubagentRunner` seam. `AgentLoop` injects the current `session_id` and
cancellation watch into a per-call `ToolContext` clone before dispatch, so
`delegate_task` forwards them to the runner. The runner creates a normal
profile session titled `subagent: <preview>` (whitespace-normalized, redacted,
60-char preview), clamps requested budgets to configured caps
(`runtime.subagent_max_turns`, default 4; `runtime.subagent_max_tool_calls`,
default 8; also bounded by parent limits), builds a child `AgentLoop` with a
narrowed context and streaming disabled, and runs the task. Only the final
summary + child session id return to the parent; the child transcript,
messages, tool calls, usage, outbox events, and audit rows persist normally.
`subagent.start`/`subagent.complete` audit rows carry parent/child session ids
and budget/outcome metadata (task preview, tool-name lists, and error messages
redacted/capped). The runner owns a timeout slightly below the 300s tool
dispatch timeout (default 295s) and a drop guard, so timeout or dropped parent
future still emits `subagent.complete { error: true }` and timeout returns the
child session id. Failed or cancelled children keep their session (possibly
empty) and return the child id; child contexts have no runner, so nested
delegation is rejected. Parent `tool.call` audit detail remains the generic
redacted args summary.

## Skills (`skills.rs`)

Mirrors the upstream `skills/*/SKILL.md` convention: YAML-ish frontmatter
(`name:`, `description:`) is parsed for the index; bodies load on demand via
`load_skill`. Nothing executable is implied by a skill in Milestone 1.

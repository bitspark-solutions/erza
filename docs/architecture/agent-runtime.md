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

Phase 6 (in progress): dropped segments are summarized deterministically
(extractive per-message digest, capped) into a labelled system message —
no extra LLM call. LLM-based summarization (Hermes-style compressor) can
replace the extractive digest behind the same seam; `erza usage` exposes
recorded token analytics.

## Skills (`skills.rs`)

Mirrors the upstream `skills/*/SKILL.md` convention: YAML-ish frontmatter
(`name:`, `description:`) is parsed for the index; bodies load on demand via
`load_skill`. Nothing executable is implied by a skill in Milestone 1.

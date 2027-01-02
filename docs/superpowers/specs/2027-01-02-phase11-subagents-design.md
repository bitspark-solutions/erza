# Phase 11 Subagents Design

Status: Proposed (2027-01-02)

## Intent and why

Erza currently runs one agent loop per turn. Complex work often has an isolated
subtask that would benefit from a fresh conversation, a narrower toolset, and a
bounded turn/tool budget without polluting the parent transcript. Phase 11's
subagents item mirrors Hermes' `delegate_task` capability: the parent asks a
child to do focused work, the child's work is persisted as its own session, and
only a concise result returns to the parent.

The goal is a minimal, safe, testable delegation capability that works in CLI
`run`/`chat`, the daemon, and scheduled runs without new infrastructure.

## Goals

- Expose a `delegate_task` built-in tool that is offered only when subagent
  support is wired into the tool context.
- Run each delegated task in a fresh, persisted child session with isolated
  conversation context (no parent messages) and only a final summary plus child
  session id returned to the parent.
- Make tool availability and budget explicit per call:
  `task`, optional `max_turns`, optional `max_tool_calls`, optional
  `allowed_tools`, optional `denied_tools`.
- Preserve all existing safety gates: child tool policy can only narrow the
  parent's policy; workspace, sandbox, write permission, and approval callback
  are inherited; parent cancellation cancels the child; registry redaction and
  audit logging still apply.
- Prevent unbounded or recursive delegation: child context has no subagent
  runner, and child turn/tool budgets are clamped by config caps and parent
  limits.
- Record normal storage state for the child session (messages, tool calls,
  usage, audit events, outbox events) so it is inspectable with existing
  session commands. Child sessions are normal profile sessions; their
  `session.created`/`run.completed` outbox events are intentionally not
  suppressed. A failed/cancelled child keeps its persisted session (possibly
  with only the user task) for inspection; the error result still includes the
  child session id when the session was created.
- Record subagent audit lineage via runner-emitted `subagent.start` and
  `subagent.complete` events carrying parent/child session ids, without
  changing the generic `tool.call` audit detail shape or `ToolOutput` contract.

## Non-goals

- Nested subagents (a child cannot call `delegate_task`).
- Asynchronous/background delegation actions (`list`, `steer`, `stop`,
  `continue`), cross-process subagents, or daemon task queues for subagents.
- Per-subagent provider/model overrides (child inherits the parent provider and
  model configuration).
- New storage tables/schema migrations or session-lineage columns. The child
  session is a normal profile-scoped session; the tool result and audit detail
  identify the child session id.
- MCP, plugins, browser, or multi-profile UX work (separate Phase 11 items).
- Token-based hard budgets beyond existing turn/tool-call caps; child usage is
  recorded normally in `usage_records`.

## Anti-goals (failure modes)

- Returning the child's full transcript or intermediate tool output to the
  parent context.
- Letting a child escalate tools, writes, approvals, or sandbox settings beyond
  the parent context.
- Letting a child call `delegate_task` recursively or run unbounded turns.
- Letting a cancelled parent leave a child running or silently swallow
  cancellation.
- Leaking secrets in the summary returned to the parent or in audit details.

## Constraints

- Existing `ToolRegistry` dispatch ordering remains: unknown / policy /
  permission / availability / approval / timeout / redaction; audit logging
  happens in `AgentLoop` after dispatch.
- Storage remains the synchronous `Arc<dyn Storage>` trait; no async storage.
- Provider calls stay behind `Arc<dyn LlmProvider>`; tests use `MockProvider`.
- Daemon loopback + token auth and existing approval queue behavior are
  unchanged; daemon prompt-mode approvals continue through `ApprovalQueue`.
- Configs without the new runtime fields must still load (serde defaults).

## Approaches

1. **Tool-based runner seam (chosen).**
   Add `delegate_task` as a built-in tool in `erza-tools`; `ToolContext` carries
   an optional `Arc<dyn SubagentRunner>` trait object and the current run's
   cancellation/session id. `AgentLoop` clones the tool context per tool call
   and injects the current session/cancel. `DelegateTask::execute` validates
   arguments and calls the runner. The CLI/agent layer supplies an
   `AgentSubagentRunner` that creates the child session, constructs a child
   `AgentLoop`, and runs the task.
   - Pros: preserves registry policy, availability, approval, timeout,
     redaction, and audit behavior; works identically for CLI, daemon, and
     scheduler; easy to test with a fake runner and mock provider.
   - Cons: adds a trait and two `ToolContext` fields.

2. **Loop interception.**
   Special-case the `delegate_task` call name inside `AgentLoop` before registry
   dispatch, like Hermes agent-state tools.
   - Pros: direct access to provider/storage/cancel inside the loop.
   - Cons: bypasses registry permission/policy/timeout/redaction/audit unless
     duplicated; harder to reuse for future extension seams. Rejected.

3. **Subprocess isolation.**
   Spawn a separate `erza run` process per subagent with its own config/data
   access.
   - Pros: strongest process isolation.
   - Cons: loses in-process approval queue/cancel propagation, duplicates
     config/storage wiring and session ownership, and is overkill for the MVP.
     Rejected.

## Chosen design

### Tool contract (`erza-tools`)

- Add `SubagentRequest`:
  - `parent_session_id: Option<String>`
  - `task: String`
  - `max_turns: Option<usize>`
  - `max_tool_calls: Option<usize>`
  - `allowed_tools: Option<Vec<String>>` (omitted = inherit parent allowlist;
    `Some([])` = no tools allowed)
  - `denied_tools: Vec<String>`
- Add `SubagentResult`:
  - `child_session_id: String`
  - `final_text: String`
  - `turns_used: usize`
  - `tool_calls_made: usize`
  - `prompt_tokens: u64`
  - `completion_tokens: u64`
- Add:

```rust
pub struct SubagentError {
    pub message: String,
    pub child_session_id: Option<String>,
}

#[async_trait]
pub trait SubagentRunner: Send + Sync {
    async fn run(
        &self,
        request: SubagentRequest,
        cancel: Option<watch::Receiver<bool>>,
    ) -> Result<SubagentResult, SubagentError>;
}
```
- Add to `ToolContext` (all default `None`/empty, cloned/debug-safe):
  - `subagent_runner: Option<Arc<dyn SubagentRunner>>`
  - `current_session_id: Option<String>`
  - `cancel: Option<watch::Receiver<bool>>`
  - `with_subagent_runner(Arc<dyn SubagentRunner>)`
  - `subagent_context(allowed: Option<Vec<String>>, denied: Vec<String>) -> ToolContext`:
    clone workspace, allow_write, approver, sandbox; narrow tool policy
    (intersection if both parent and requested allowlists exist; parent-only if
    requested is `None`; requested-only if parent is `None`; denied = union);
    clear `subagent_runner`, `current_session_id`, `cancel` to prevent recursion.
- Add `Tool::is_available(&self, ctx: &ToolContext) -> bool` default `true`;
  `model_definitions` filters unavailable tools and `dispatch` rejects them
  with a tool-error.

### `delegate_task` built-in (`erza-tools::builtin`)

- Permission: Read (the child inherits write/approval restrictions; delegation
  itself does not grant writes). Timeout: 300s.
- `is_available`: `ctx.subagent_runner.is_some()`.
- Arguments:
  - required `task`: non-empty, max 8,000 chars.
  - optional `max_turns`: integer 1..; else tool-error.
  - optional `max_tool_calls`: integer 1..; else tool-error.
  - optional `allowed_tools` / `denied_tools`: arrays of non-empty strings with
    no surrounding whitespace; invalid shape/entry → tool-error.
- Execution: require runner, forward `SubagentRequest` with
  `ctx.current_session_id.clone()` and `ctx.cancel.clone()`. On success format:
  `subagent completed (session <id>, turns=<n>, tool_calls=<n>):\n<final_text>`
  with summary capped at 16 KiB (truncation marker). On `SubagentError` return
  a tool-error: `subagent failed (session <id>): <message>` when
  `child_session_id` is `Some`, otherwise `subagent failed: <message>`.
  Registry redaction still runs on the final output. The child session id is
  present in the tool result content (and thus the parent transcript); no
  `ToolOutput` metadata contract is added.
- Register in `default_registry()`; existing tests that count definitions must
  account for availability filtering.

### Agent runner (`erza-agent::subagent`)

- `SubagentLimits` (or equivalent options struct) carries:
  `profile_id`, `max_turns`, `max_tool_calls`, `max_tokens`, `temperature`,
  `memory_search_mode`, `prompt_cache_key`, and the base parent `ToolContext`
  (without a runner).
- `AgentSubagentRunner` holds cloned `Arc<dyn LlmProvider>`,
  `Arc<ToolRegistry>`, `Arc<dyn Storage>`, `ContextBuilder` (derive `Clone`),
  base `ToolContext`, and limits.
- Child session title helper: normalize whitespace to a single line, pass
  through `erza_core::redact::redact_secrets`, truncate to 60 chars, and format
  `subagent: <preview>` (empty fallback `subagent: task`).
- `run`:
  1. Clamp requested `max_turns` to `1..=limits.max_turns` and requested
     `max_tool_calls` to `1..=limits.max_tool_calls` (defaults are the caps).
  2. Create a child session via `storage.create_session(profile_id, title)`.
  3. Emit `subagent.start` audit event (`session_id = child`, detail includes
     `parent_session_id`, `task_preview`, `max_turns`, `max_tool_calls`,
     `allowed_tools`/`denied_tools` presence or lists).
  4. Build child `ToolContext` using `base.subagent_context(...)`; no subagent
     runner is present.
  5. Build a child `AgentLoop` with the same provider/storage/registry and
     cloned `ContextBuilder`, child context, child budgets, streaming disabled,
     same max tokens/temperature/memory mode/prompt cache key.
  6. Run `child.run_turn(child_session_id, task, None, cancel)`.
  7. On success emit `subagent.complete` (detail includes parent/child session
     ids, turns, tool calls, token usage, `error = false`) and return
     `SubagentResult`. On cancellation/error emit `subagent.complete` with
     `error = true` and the error message (capped/redacted), keep the child
     session, and return `SubagentError { message, child_session_id:
     Some(child) }`. `AgentError::Cancelled` maps to `"subagent cancelled"`.
     A session-creation failure returns `SubagentError` with
     `child_session_id: None`.
- Child session persists messages/tool calls/usage/audit/outbox; parent session
  only receives the `delegate_task` tool call/result. Parent `tool.call` audit
  detail remains `{is_error, arguments_summary}`; lineage is in the
  `subagent.*` audit rows.

### Agent loop integration (`erza-agent::loop_engine`)

- Before each dispatch, clone `self.tool_ctx` into a call context and set
  `current_session_id = Some(session_id)` and `cancel = cancel.clone()`; pass
  that to `ToolRegistry::dispatch`.
- Tool definitions continue to come from the base `tool_ctx` (which has the
  runner attached in normal CLI/daemon wiring), so `delegate_task` is visible
  to the parent and hidden in the child.
- Existing cancellation checks, caps, storage writes, and audit recording stay
  unchanged.

### Config and wiring (`erza-core`, `apps/erza-cli`)

- Add `runtime.subagent_max_turns: usize` default `4` and
  `runtime.subagent_max_tool_calls: usize` default `8`; both validated >= 1;
  included in `redacted_summary` and `config/erza.toml.example`.
- In `build_agent_with_tool_context`, construct `AgentSubagentRunner` from the
  already-built provider/registry/storage/context and base tool context (before
  attaching the runner), with caps
  `min(runtime.subagent_max_turns, runtime.max_turns)` and
  `min(runtime.subagent_max_tool_calls, runtime.max_tool_calls_per_turn)`, then
  attach it with `with_subagent_runner`. This covers CLI `run`/`chat`, daemon,
  scheduler, and UI (all use `build_agent`).
- `erza tools list` uses a tool context without a runner; either attach a
  lightweight availability flag or document that `delegate_task` appears when
  wired (builder decision: prefer showing it by constructing the normal context
  through the same wiring where practical, without requiring a provider call).
- Extend `EchoMock` with an optional `DELEGATE_DEMO` trigger that calls
  `delegate_task` with a simple task, enabling a CLI end-to-end test that
  verifies parent summary and persisted child session.

### Tests and docs

- Tools: availability filtering/dispatch rejection; argument validation; fake
  runner receives request + parent session id + cancel; summary truncation;
  `subagent_context` narrowing (allowlist intersection, denylist union, no
  runner recursion, inherited workspace/approver/sandbox/allow_write).
- Agent: mock-provider test where parent calls `delegate_task`, child runs a
  fresh session, parent receives summary only, child transcript has no parent
  messages, child cannot call `delegate_task`; cancellation forwarding; budget
  clamping; storage failure surfaces tool error; child failure/cancel keeps the
  session and returns its id; `subagent.start`/`complete` audit rows carry
  parent/child ids; title redacts secrets and collapses newlines.
- Outbox: child session creates normal `session.created`/`run.completed` events
  (no suppression seam).
- CLI/e2e: `DELEGATE_DEMO` run returns child summary and `session list/show`
  shows a `subagent:` session; daemon path inherits the same wiring.
- Docs: architecture/agent-runtime + tool-runtime (subagent section), roadmap
  Phase 11 status (subagents done, other items remain), worklog + Notion mirror.
- Verification: fmt, clippy `-D warnings`, workspace tests, release builds,
  Graphify rebuild + Mem0 memory.

## What is left to the builder

- Exact module/function layout and type names within the above seams.
- Whether `tools list` uses the normal agent wiring or a lightweight flag.
- Test helper structure for mock-provider scripts and blocking/cancellation.
- Worklog wording and commit granularity.

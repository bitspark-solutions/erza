# Phase 11 Subagents Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a safe `delegate_task` built-in tool that runs an isolated, bounded child agent in a persisted session and returns only a summary plus child session id to the parent.

**Architecture:** A tool-based runner seam: `erza-tools` defines `SubagentRequest`/`SubagentResult`/`SubagentError`/`SubagentRunner` and a `DelegateTask` builtin whose availability depends on a runner in `ToolContext`; `AgentLoop` injects the current session id + cancellation into a per-call context clone. `erza-agent::AgentSubagentRunner` creates a child session and child `AgentLoop` with narrowed tool policy and budget, emits `subagent.start`/`subagent.complete` audit events, and returns the result; the CLI wires the runner into every agent built by `build_agent_with_tool_context`.

**Tech Stack:** Rust workspace, `async-trait`, `tokio::sync::watch`, existing `ToolRegistry`/`AgentLoop`/`Storage`, `MockProvider`, `serde_json`, `clap`.

**Spec:** `docs/superpowers/specs/2027-01-02-phase11-subagents-design.md`

## Global Constraints

- Child tool policy can only narrow the parent policy (allowlist intersection, denylist union); child inherits workspace, `allow_write`, approver, and sandbox; child context has no subagent runner and cannot call `delegate_task`.
- No new storage schema/tables; child session is a normal profile session and emits normal `session.created`/`run.completed` outbox events.
- Failed/cancelled children keep their persisted session; error results include the child session id when the session was created.
- Parent `tool.call` audit detail stays `{is_error, arguments_summary}`; lineage is via `subagent.start`/`subagent.complete` audit rows with parent/child session ids.
- Child title/preview is whitespace-normalized single-line, redacted with `erza_core::redact::redact_secrets`, truncated to 60 chars (`subagent: <preview>`, fallback `subagent: task`).
- Config defaults keep older configs loading: `runtime.subagent_max_turns = 4`, `runtime.subagent_max_tool_calls = 8`, both validated `>= 1`.
- Registry redaction/approval/policy/timeout/audit ordering and daemon loopback+token boundary stay intact.

## Review Focus

1. Child cannot escalate parent tool policy/permissions or recurse into `delegate_task`; narrowing intersection/deny union must hold for all parent/request combinations.
2. Cancellation propagates from parent tool call to child; failed/cancelled child keeps session, emits `subagent.complete` error, and returns child session id.
3. Child conversation isolation: parent transcript gets only tool result summary + child id; child transcript has no parent messages; summaries can contain secrets in model output and must be redacted by registry.
4. Malformed `delegate_task` args (blank/long task, zero/non-integer budgets, non-string/blank tool lists) return tool errors and never spawn a child.
5. Child title/preview cannot leak secrets or inject newlines; budget caps clamp extreme requests; missing runner hides tool and rejects direct dispatch.

---

### Task 1: `erza-tools` subagent contract + `delegate_task`

**Files:**
- Create: `crates/erza-tools/src/subagent.rs`
- Modify: `crates/erza-tools/src/lib.rs`, `crates/erza-tools/src/registry.rs`, `crates/erza-tools/src/builtin.rs`
- Test: unit tests in `registry.rs` / `builtin.rs` / `subagent.rs`

**Interfaces:**
- Produces in `subagent.rs`:
  - `pub struct SubagentRequest { pub parent_session_id: Option<String>, pub task: String, pub max_turns: Option<usize>, pub max_tool_calls: Option<usize>, pub allowed_tools: Option<Vec<String>>, pub denied_tools: Vec<String> }`
  - `pub struct SubagentResult { pub child_session_id: String, pub final_text: String, pub turns_used: usize, pub tool_calls_made: usize, pub prompt_tokens: u64, pub completion_tokens: u64 }`
  - `pub struct SubagentError { pub message: String, pub child_session_id: Option<String> }` with `SubagentError::new(message: impl Into<String>, child_session_id: Option<String>) -> Self`
  - `#[async_trait] pub trait SubagentRunner: Send + Sync { async fn run(&self, request: SubagentRequest, cancel: Option<tokio::sync::watch::Receiver<bool>>) -> Result<SubagentResult, SubagentError>; }`
- `ToolContext` new fields (defaults `None` / `false`): `pub subagent_runner: Option<Arc<dyn SubagentRunner>>`, `pub current_session_id: Option<String>`, `pub cancel: Option<tokio::sync::watch::Receiver<bool>>`, `pub subagent_available: bool`; methods `with_subagent_runner(Arc<dyn SubagentRunner>) -> Self` (sets runner + `subagent_available = true`), `with_subagent_available(bool) -> Self`, `subagent_context(&self, allowed: Option<Vec<String>>, denied: Vec<String>) -> ToolContext` (narrow policy as spec; clears runner/current_session_id/cancel and sets `subagent_available = false`).
- `Tool` trait adds `fn is_available(&self, _ctx: &ToolContext) -> bool { true }`; `ToolRegistry::model_definitions` filters `t.is_available(ctx)`; `dispatch` returns `ToolOutput::error("tool '<name>' is not available in this context")` when unavailable.
- `DelegateTask` builtin registered in `default_registry()`: name `delegate_task`, permission `Read`, timeout 300s, `is_available = ctx.subagent_runner.is_some() || ctx.subagent_available`; args validation exact as spec (task 1..=8000 chars after trim check; budgets integer >=1; tool lists arrays of non-empty unpadded strings; `allowed_tools` omitted = inherit, `Some([])` = no tools). Success output exact prefix `subagent completed (session <id>, turns=<n>, tool_calls=<n>):\n` + final text capped at 16 KiB (`…[truncated]`); error `subagent failed (session <id>): <message>` / `subagent failed: <message>`.

- [ ] Write failing registry tests: `delegate_task` filtered from `model_definitions` when no runner, rejected by `dispatch`; shown with fake runner; `subagent_context` allowlist intersection, denylist union, `Some(vec![])` yields no tools, clears runner/availability/session/cancel, preserves workspace/allow_write/approver/sandbox. Update `empty_tool_policy_permits_all_tools` for availability filtering.
- [ ] Write failing builtin tests for `DelegateTask`: valid request forwards task/budgets/tool lists/parent session/cancel to fake runner; invalid args (blank task, >8000 chars, zero/non-number budget, non-array/non-string/blank/padded tool list) return errors without calling runner; success formatting + truncation; error formatting with/without child id; missing runner direct dispatch error.
- [ ] Run `cargo test -p erza-tools --offline` and confirm RED failures.
- [ ] Implement `subagent.rs`, exports, `ToolContext`/`Tool`/registry changes, `DelegateTask` builtin + registration.
- [ ] Run `cargo test -p erza-tools --offline`; expect all pass.

### Task 2: Config + `AgentSubagentRunner` + loop context injection

**Files:**
- Modify: `crates/erza-core/src/config.rs`, `crates/erza-agent/Cargo.toml`, `crates/erza-agent/src/lib.rs`, `crates/erza-agent/src/prompt.rs`, `crates/erza-agent/src/loop_engine.rs`
- Create: `crates/erza-agent/src/subagent.rs`
- Test: `crates/erza-core/src/config.rs`; `crates/erza-agent/src/subagent.rs` tests; `loop_engine.rs` tests if needed

**Interfaces:**
- Config `RuntimeConfig`: `subagent_max_turns: usize` default `4`, `subagent_max_tool_calls: usize` default `8`, validated `>= 1`; included in `redacted_summary` and `config/erza.toml.example`.
- `ContextBuilder` derives `Clone`.
- `crates/erza-agent/src/subagent.rs`:
  - `pub struct SubagentOptions { pub profile_id: String, pub max_turns: usize, pub max_tool_calls: usize, pub max_tokens: u32, pub temperature: Option<f64>, pub memory_search_mode: String, pub prompt_cache_key: Option<String> }`
  - `pub struct AgentSubagentRunner { provider: Arc<dyn LlmProvider>, registry: Arc<ToolRegistry>, storage: Arc<dyn Storage>, context: ContextBuilder, base_tool_ctx: ToolContext, options: SubagentOptions }`
  - `AgentSubagentRunner::new(provider, registry, storage, context, base_tool_ctx, options) -> Self`
  - `impl SubagentRunner for AgentSubagentRunner` exactly per spec (clamp, child session, title/preview helper, `subagent.start`/`subagent.complete` audit, child context, child `AgentLoop::new(... streaming=false ...)`, set memory mode + cache key, run, map errors).
  - `fn subagent_preview(task: &str) -> String` (normalize whitespace, redact, take 60 chars); title `subagent: <preview>` or `subagent: task`.
- Export `AgentSubagentRunner`/`SubagentOptions` from `erza-agent`.
- `AgentLoop::run_turn`: before each registry dispatch clone `self.tool_ctx` into `call_ctx`, set `current_session_id = Some(session_id.to_string())` and `cancel = cancel.clone()`, dispatch with `&call_ctx`. Tool definitions still built from `self.tool_ctx`.

- [ ] Write failing config tests for defaults/parse/validation/summary (`subagent_max_turns`, `subagent_max_tool_calls`).
- [ ] Write failing agent tests:
  - parent script `[delegate_task call(task="child task", max_turns=99), "child answer", "parent done"]`; assert parent receives tool result with `subagent completed (session <child>` + `child answer`, child session exists with title and only child messages, no parent task in child, `subagent.start`/`complete` audit rows carry parent/child ids and clamped budget `max_turns == options.max_turns`, child outbox has `session.created`/`run.completed`.
  - child cannot delegate: child script returns `delegate_task` call; assert child gets tool error not available and no third session is created.
  - cancellation: call runner with already-cancelled watch; assert `Err` has `child_session_id: Some`, message `subagent cancelled`, session retained, `subagent.complete` error audit.
  - missing profile storage failure: runner options profile_id `"missing"` -> `Err` with `child_session_id: None`.
  - title preview redaction/newline test via secret-containing multi-line task.
- [ ] Run targeted tests to confirm RED.
- [ ] Implement config fields, `ContextBuilder` Clone/derive, `subagent.rs`, loop per-call context injection, exports/Cargo dependency (`async-trait` into normal deps).
- [ ] Run `cargo test -p erza-core --offline` and `cargo test -p erza-agent --offline`.

### Task 3: CLI wiring, tool listing/doctor visibility, EchoMock e2e

**Files:**
- Modify: `apps/erza-cli/src/main.rs`, `crates/erza-llm/src/mock.rs`, `apps/erza-cli/tests/e2e.rs`, `config/erza.toml.example`
- Test: `apps/erza-cli/tests/e2e.rs`, existing unit tests

**Interfaces:**
- `base_tool_context(cfg)` sets `.with_subagent_available(true)`; `subagent_context` clears it for children.
- `build_agent_with_tool_context` builds `AgentSubagentRunner` from provider/registry/storage/cloned `ContextBuilder`, base tool context (before attaching runner), `SubagentOptions` with caps `cfg.runtime.subagent_max_turns.min(cfg.runtime.max_turns).max(1)`, `cfg.runtime.subagent_max_tool_calls.min(cfg.runtime.max_tool_calls_per_turn).max(1)`, max_tokens/temp/memory mode/prompt cache key; attaches via `tool_ctx.with_subagent_runner(Arc::new(runner))`; sets parent memory mode/cache key as before.
- `EchoMock`: if last user message contains `DELEGATE_DEMO` and no tool result after last user, emit `delegate_task` call with `{"task":"echo child task","allowed_tools":[]}` (document in comment).
- e2e test `delegate_task_runs_child_session`: init profile mock, run `DELEGATE_DEMO`, assert output contains `subagent completed` and `echo: echo child task`; `erza session list` contains a `subagent:` session; `erza session show <child>` contains `echo child task` and not parent prompt; `erza tools list` shows `delegate_task`; `erza audit list --event-type subagent.complete --json` includes parent/child details.

- [ ] Write failing e2e test and any CLI unit test for runner wiring / tool list visibility.
- [ ] Run targeted e2e test to confirm RED.
- [ ] Implement wiring + EchoMock trigger + config example comments.
- [ ] Run `cargo test -p erza-cli --test e2e delegate_task --offline` and full `cargo test --workspace --offline`.

### Task 4: Docs, worklog, verification, review, Notion/memory/graph, push

**Files:**
- Modify: `docs/architecture/agent-runtime.md`, `docs/architecture/tool-runtime.md`, `docs/roadmap.md` (Phase 11 subagents done; MCP/plugins/multi-profile UX/browser remain), `docs/production-checklist.md` if needed
- Create: `worklogs/2027-01-02_<HHMMSS>_phase11-subagents.md` (+ review-fix worklog if needed)

- [ ] Update docs with subagent behavior, config keys, tools list/audit lineage, limits/non-goals.
- [ ] Verify: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `cargo test --workspace --offline`, `cargo build --release -p erza-cli -p erza-ui --offline`; Postgres tests if convenient (no schema changes).
- [ ] Write append-only worklog with UTC header; mirror to Notion "Erza - Worklogs".
- [ ] Dispatch fresh reviewer on full diff; fix Critical/Important test-first; defer minors in ledger.
- [ ] Rebuild Graphify (`/app/workspaces/erza`), store Mem0 fact, commit and push `main`.

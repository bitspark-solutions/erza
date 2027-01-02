# Tool runtime

## Registry & dispatch (`erza-tools`)

A tool declares: name, description, JSON input schema, required `Permission`
(`Read` < `Write`), optional `is_available(ctx)` availability gate, timeout
(default 30s), and an async handler. `ToolRegistry::model_definitions(ctx)`
exposes only tools the current context permits and that are available.
`dispatch` enforces, in order: unknown-tool → tool error; profile tool policy →
tool error; availability → tool error; permission → tool error; approval;
timeout (`tokio::time::timeout`) → tool error; output secret redaction. Tool
failures are returned as error tool-results to the model — they never crash
the runtime.

## Built-in tools (Milestone 1)

| Tool | Permission | Behaviour |
|---|---|---|
| `list_directory` | Read | Sorted entries of a workspace dir |
| `read_file` | Read | UTF-8 text, capped at 256 KiB with truncation note |
| `search_files` | Read | Literal string search, ≤50 `path:line` hits, symlinks not followed, binary/large files skipped |
| `read_file_metadata` | Read | kind/size/mtime |
| `write_file` | Write | Create/overwrite inside workspace |
| `apply_patch` | Write | Replace exactly one occurrence of `old_string`; ambiguous/absent → error |
| `run_command` | Write | argv-only command (no shell) in workspace: cwd jail, env allowlist, 1–300s timeout w/ kill, 32 KiB output cap, structured exit code (ADR-0007) |
| `delegate_task` | Read | Phase 11 subagent delegation: runs an isolated child session with omitted/narrowed tools + budgets, returns summary + child session id; advertised only when a `SubagentRunner` is wired |

Write tools are hidden from the model and denied at dispatch unless
`runtime.allow_write_tools=true`. Default generated config: **false**.

## Per-profile tool policy (Phase 7)

`runtime.allowed_tools` and `runtime.denied_tools` in `config.toml` restrict
which tools the profile may use. An empty `allowed_tools` list means all tools
permitted by the permission policy are available; a non-empty list is an
allowlist. `denied_tools` always wins over `allowed_tools`. The policy is
enforced in both `model_definitions` (unlisted/denied tools are not advertised)
and `dispatch` (a direct call returns a tool-error naming `allowed_tools` or
`denied_tools` and never executes). Entries are validated as non-empty tool
names without surrounding whitespace.

## Path jail

Every path resolves against the canonical workspace root. Existing paths are
canonicalized (symlinks resolved) and must stay inside; new files canonicalize
their parent. `../` escapes, absolute paths outside, and symlink escapes are
denied. Secret-bearing names (`.env*`, `*.pem`, `*.key`, `id_rsa`, credential
files, …) are denied outright for read and write.

## Approvals (Phase 7, ADR-0007)

With `approval_mode = "prompt"` (and writes not pre-approved), each Write or
shell call awaits the async operator `Approver` callback with the tool name and
a redacted argument summary; refusal returns a tool-error and the run
continues. Default remains `"deny"`. CLI `run`/`chat` uses stdin/stderr; the
daemon uses a token-protected loopback queue (`GET /approvals`,
`POST /approvals/{id}`) with timeout `runtime.daemon_approval_timeout_secs`.

## Audit log and sandbox (Phase 7)

Every tool dispatch appends a redacted `tool.call` row to `audit_log` (schema
v3, no session FK; tool, call id, session, `is_error`, redacted/truncated
arguments summary). Daemon approval decisions append `approval.decision`.
`erza audit list` queries/filters entries and `erza audit prune` (plus daemon
retention via `runtime.audit_retention_days`) trims old rows.

`runtime.shell_sandbox = "none" | "bwrap"` (default `none`). `bwrap` wraps
`run_command` with bubblewrap on Linux (`--die-with-parent --unshare-all
--new-session --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --bind
<workspace> <workspace> --chdir <cwd> -- <command> <args...>`); non-Linux or
spawn failure returns a tool error and never runs unsandboxed.

## Subagents (Phase 11)

`delegate_task` (`task`, optional `max_turns`, `max_tool_calls`,
`allowed_tools`, `denied_tools`) is available only when `ToolContext` carries a
`SubagentRunner` (or the listing flag). `ToolContext::subagent_context` narrows
the parent policy: requested allowlists intersect the parent allowlist
(`Some([])` allows no tools), denylists union, and workspace/write
permission/approver/sandbox are inherited; the runner, session id,
cancellation, and subagent availability are cleared so children cannot recurse.
Arguments are validated (task 1..=8000 chars, budgets >=1, tool lists
non-empty/unpadded) before any child session is created. Success output is
`subagent completed (session <id>, turns=<n>, tool_calls=<n>):\n<summary>`
(summary capped at 16 KiB); errors report `subagent failed (session <id>):
<message>` when a child session exists. Registry redaction applies to the
returned output.

## Not yet (later phases)

MCP tools, plugin-provided tools, browser tools.
Tool results are always `Role::Tool` messages: untrusted data, never merged
into system instructions (prompt-injection hygiene; see `security.md`).

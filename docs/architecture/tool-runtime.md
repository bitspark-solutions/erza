# Tool runtime

## Registry & dispatch (`erza-tools`)

A tool declares: name, description, JSON input schema, required `Permission`
(`Read` < `Write`), timeout (default 30s), and an async handler.
`ToolRegistry::model_definitions(ctx)` exposes only tools the current context
permits. `dispatch` enforces, in order: unknown-tool → tool error; permission
→ tool error; timeout (`tokio::time::timeout`) → tool error; output secret
redaction. Tool failures are returned as error tool-results to the model —
they never crash the runtime.

## Built-in tools (Milestone 1)

| Tool | Permission | Behaviour |
|---|---|---|
| `list_directory` | Read | Sorted entries of a workspace dir |
| `read_file` | Read | UTF-8 text, capped at 256 KiB with truncation note |
| `search_files` | Read | Literal string search, ≤50 `path:line` hits, symlinks not followed, binary/large files skipped |
| `read_file_metadata` | Read | kind/size/mtime |
| `write_file` | Write | Create/overwrite inside workspace |
| `apply_patch` | Write | Replace exactly one occurrence of `old_string`; ambiguous/absent → error |

Write tools are hidden from the model and denied at dispatch unless
`runtime.allow_write_tools=true`. Default generated config: **false**.

## Path jail

Every path resolves against the canonical workspace root. Existing paths are
canonicalized (symlinks resolved) and must stay inside; new files canonicalize
their parent. `../` escapes, absolute paths outside, and symlink escapes are
denied. Secret-bearing names (`.env*`, `*.pem`, `*.key`, `id_rsa`, credential
files, …) are denied outright for read and write.

## Not yet (later phases)

Shell execution (Phase 4/7 gate: cwd jail, timeout, output caps, env filtering,
approvals — foundations exist via registry dispatch), MCP tools, browser tools.
Tool results are always `Role::Tool` messages: untrusted data, never merged
into system instructions (prompt-injection hygiene; see `security.md`).

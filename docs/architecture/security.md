# Security model

Security is foundational (spec §7.9), not bolted on. Milestone 1 posture:

## Identity & isolation

- Erza runs from its own data directory, database, workspace, and config.
  Nothing reads or writes Sana's state, environment, or service.
- The Phase 9 daemon/API binds loopback only (`127.0.0.1:4319`) with token
  auth (`x-erza-token`), body/prompt/concurrency limits, and structured
  access logs; there is no public listener. In k8s the loopback bind is
  preserved and probes use `exec curl` inside the container.

## Credentials

- Config stores only the **name** of the env var holding the key
  (`provider.api_key_env`, default `ERZA_API_KEY`) — ADR-0004.
- `erza config show` / `doctor` print `api_key_present=true|false`, never the value.
- Logs/tool output pass through `erza_core::redact` (marker-based redaction of
  `sk-…`, `Bearer …`, `api_key=…`, `password`, `token`, etc.). Known limit:
  novel secret formats without markers are not detected.

## Filesystem & tools

- All tools are jailed to the canonical workspace root (symlink-resolved);
  traversal and escapes are denied (tested).
- Secret-bearing files (`.env*`, keys, credential stores) are denied to tools
  outright, read and write (tested).
- Write permission is opt-in (`allow_write_tools=false` by default): write
  tools are then both unadvertised to the model and denied at dispatch (tested).
- Per-profile tool policy: `runtime.allowed_tools` (non-empty = allowlist) and
  `runtime.denied_tools` (always wins over the allowlist) are enforced both when
  advertising tools to the model and at dispatch; unlisted/denied calls return a
  tool-error and never execute (tested).
- Tool outputs are capped (read 256 KiB, search 50 hits) and redacted.
- Shell (`run_command`) is argv-only — no shell interpolation, metacharacters
  or paths in argv[0] — with workspace cwd jail, allowlisted environment,
  timeout+kill, and capped output; it requires Write permission (ADR-0007).
  The timeout+kill path is covered by a cross-platform test (Windows `ping` /
  Unix `sleep` with `timeout_secs=1`).
- Per-call operator approvals gate all Write/shell execution when
  `approval_mode="prompt"`; default `"deny"`. The CLI installs a stdin/stderr
  approver only for `run`/`chat`. The daemon never installs the stdin approver:
  in prompt mode it enqueues each request on an in-memory queue exposed over
  the authenticated loopback API (`GET /approvals`, `POST /approvals/{id}` with
  `{"approved": bool}`); unresolved requests time out after
  `runtime.daemon_approval_timeout_secs` (default 60), and deny/shutdown resolve
  all waiters as denied. Pending entries show only the tool name and the same
  redacted/truncated argument summary the CLI would print.
- Dedicated append-only `audit_log` (schema v3 on SQLite and Postgres, no
  session FK so evidence survives session deletion). The agent loop appends a
  redacted `tool.call` event after every dispatch (tool, call id, session,
  `is_error`, redacted/truncated arguments summary); daemon approval decisions
  append `approval.decision`. `erza audit list` queries newest-first with
  `--event-type`/`--tool`/`--limit`/`--json`; `erza audit prune --older-than-days
  N` is explicit, and the daemon prunes per `runtime.audit_retention_days`
  (default 90) at startup and at most daily.
- OS-level shell sandbox: `runtime.shell_sandbox = "bwrap"` (default `"none"`)
  wraps `run_command` in bubblewrap on Linux with a read-only root, isolated
  `/dev`, `/proc`, `/tmp`, and read-write bind of the workspace only. It fails
  closed (tool-error, no execution) on non-Linux hosts or when `bwrap` cannot
  run; `bubblewrap` is installed in the container image. It requires the host/
  container runtime to permit user namespaces.

## Supply chain

- CI runs a dedicated `audit` job (`.github/workflows/ci.yml`) that installs
  `cargo-audit` and runs `cargo audit` against the RustSec advisory database on
  every push/PR, failing on known vulnerable dependencies.

## Cancellation & shutdown

- Agent turns honor a `watch::Receiver<bool>` cancellation flag before start
  (no user message is appended), between streaming events (including a stalled
  stream), and while a non-streaming provider call is in flight (tested).
- CLI `erza run`/`chat` wire Ctrl-C/SIGTERM through a signal watcher:
  `erza run` cancels the active turn and reports `[cancelled]` cleanly without
  leaving watcher/printer tasks dangling; `erza chat` cancels only the active
  turn and remains usable, or exits cleanly when signalled while idle.
- Daemon graceful shutdown (Ctrl-C/SIGTERM) flips a shared cancel flag so
  active `/run` requests and scheduler jobs cancel promptly; a cancelled
  `/run` returns 503 instead of continuing during shutdown.
- Caps (`max_turns`, `max_tool_calls_per_turn`) are enforced and covered by
  tests in `erza-agent`.

## Prompt injection

Tool results are `Role::Tool` messages — visibly untrusted data, never merged
into system instructions. The stable system prompt explicitly instructs the
model to treat tool output as evidence, not instructions. Retrieved memory is
labelled as memory content, not user turns.

## Residual risks / next hardening

- Cancellation is cooperative: an in-flight tool execution is not pre-empted
  mid-call (it is bounded by per-tool timeouts; shell also has timeout+kill),
  and provider requests rely on cancellation select plus provider timeouts.
- `cargo audit` catches published RustSec advisories at CI run time only; it
  is not a substitute for reviewing new dependencies/supply chain changes.
- Bubblewrap sandboxing is opt-in and depends on Linux user-namespace support;
  without it the shell still relies on the workspace jail, argv-only exec,
  environment allowlist, timeout+kill, and approval policy.
- Audit details are redacted/truncated summaries, not full arguments or tool
  outputs; known secret formats are caught, novel formats without markers are
  not.

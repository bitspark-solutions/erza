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
  `approval_mode="prompt"`; default `"deny"`. The daemon has no interactive
  approval channel and **fails fast at startup** if `approval_mode="prompt"`
  without `allow_write_tools=true` (clear error pointing to `deny` or
  pre-approved writes), so it never installs the stdin approver or blocks a
  request handler on stdin.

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

## Residual risks / next hardening (Phase 7)

- Richer approval channels for the daemon (Phase 9): no interactive or remote
  approval flow exists yet; daemon profiles support `deny` or pre-approved
  writes only.
- A dedicated audit-log table/retention beyond the current tool-call rows.
- OS-level sandboxing for the daemon user (beyond the workspace path jail,
  argv-only shell, environment allowlist, and resource limits).
- Cancellation is cooperative: an in-flight tool execution is not pre-empted
  mid-call (it is bounded by per-tool timeouts; shell also has timeout+kill),
  and provider requests rely on cancellation select plus provider timeouts.
- `cargo audit` catches published RustSec advisories at CI run time only; it
  is not a substitute for reviewing new dependencies/supply chain changes.

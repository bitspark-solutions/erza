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
- Tool outputs are capped (read 256 KiB, search 50 hits) and redacted.
- Shell (`run_command`) is argv-only — no shell interpolation, metacharacters
  or paths in argv[0] — with workspace cwd jail, allowlisted environment,
  timeout+kill, and capped output; it requires Write permission (ADR-0007).
- Per-call operator approvals gate all Write/shell execution when
  `approval_mode="prompt"`; default `"deny"`.

## Prompt injection

Tool results are `Role::Tool` messages — visibly untrusted data, never merged
into system instructions. The stable system prompt explicitly instructs the
model to treat tool output as evidence, not instructions. Retrieved memory is
labelled as memory content, not user turns.

## Residual risks / next hardening (Phase 7)

Richer approval channels for the daemon (Phase 9): the daemon currently
still installs the stdin approver when `approval_mode = "prompt"` (guard
pending), per-tool allowlists per profile, audit log table for tool calls
beyond current rows, OS-level sandboxing for the daemon user, and dependency
auditing in CI (`cargo audit` is not yet a CI job). CLI/daemon cancellation
wiring and cap/cancellation tests are also outstanding (Phase 3).

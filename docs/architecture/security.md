# Security model

Security is foundational (spec §7.9), not bolted on. Milestone 1 posture:

## Identity & isolation

- Erza runs from its own data directory, database, workspace, and config.
  Nothing reads or writes Sana's state, environment, or service.
- No network listener exists in Milestone 1 (CLI only). When a daemon/API
  arrives (Phase 9) it must bind loopback/Unix socket with authentication.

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

Richer approval channels for the daemon (Phase 9), per-tool allowlists per profile,
audit log table for tool calls beyond current rows, OS-level sandboxing for
the daemon user, rate/resource limits, and dependency auditing in CI
(`cargo audit` job placeholder documented in roadmap).

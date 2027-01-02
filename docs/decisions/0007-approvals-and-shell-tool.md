# ADR-0007: Per-call approvals for writes/shell; argv-only shell tool

Status: Accepted (Phase 7, Milestone 2)

## Context

ADR-0005 gave Milestone 1 a binary write policy (pre-approved or denied).
Real usage needs a middle path: the operator approves individual write/shell
calls without blanket-enabling writes. A shell tool is also required for
useful engineering work, but must not become unrestricted shell escape.

## Decision

- `runtime.approval_mode`: `"deny"` (default) or `"prompt"`. In prompt mode,
  Write tools are offered to the model, and every execution first asks the
  operator via an `Approver` callback (`erza-tools` registry), receiving the
  tool name and a redacted, truncated argument summary. Refusal = tool-error
  result; the run continues.
- New `run_command` tool (Write permission): argv array only — no shell, no
  interpolation, no metacharacters/paths in argv[0]. cwd jailed to workspace,
  environment cleared to an allowlist (PATH et al.), timeout 1–300s with
  process termination (`kill_on_drop`), output capped at 32 KiB, structured
  exit code/stdout/stderr. Non-zero exit is a tool error, not a crash.
- CLI wires the approver to stderr prompts + stdin `[y/N]` (opt-in;
  documented caveat for `chat` mode where stdin carries the conversation).

## Consequences

Hermes' `approval/` package validates this direction at larger scale; Erza
keeps the mechanism minimal. Phase 7 follow-up (2027-01-02): the `Approver`
seam is async; the daemon exposes an authenticated loopback queue
(`GET /approvals`, `POST /approvals/{id}`) with
`runtime.daemon_approval_timeout_secs` (default 60), denies on timeout/deny/
shutdown, and records `approval.decision` audit events. `run_command` also
supports opt-in Linux bubblewrap sandboxing (`runtime.shell_sandbox = "bwrap"`)
that fails closed.

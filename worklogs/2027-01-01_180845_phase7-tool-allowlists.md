2027-01-01 18:08:45_UTC_phase 7 per-profile tool allowlists

## What was done

- Added per-profile tool allowlists/denylists (first Phase 7 residual item):
  - `crates/erza-core/src/config.rs`: new `runtime.allowed_tools` and
    `runtime.denied_tools` config fields (serde default empty, so older configs
    keep loading). Validation rejects blank or whitespace-padded entries;
    `redacted_summary` shows both lists.
  - `crates/erza-tools/src/registry.rs`: `ToolContext::with_tool_policy`,
    `tool_policy_denial`, and `allows_tool`. A non-empty `allowed_tools` is an
    allowlist; `denied_tools` always wins. The policy is enforced in
    `ToolRegistry::model_definitions` (unlisted/denied tools are not advertised
    to the model) and in `dispatch` (direct calls return a tool-error naming
    `allowed_tools`/`denied_tools` and never execute). Empty policy leaves
    existing behaviour unchanged.
  - `apps/erza-cli/src/main.rs`: `tool_context` wires the config lists into
    `ToolContext`, covering `run`, `chat`, daemon, `tools list`, and `doctor`.
  - TDD tests added: allowlist filtering + dispatch denial, denylist precedence
    over allowlist, empty-policy permits all, config defaults/parsing and
    blank/padded entry validation, and CLI `tool_context` wiring.
- Docs updated: `docs/architecture/tool-runtime.md`,
  `docs/architecture/security.md`, `docs/roadmap.md`, and
  `config/erza.toml.example`.
- Enabled local Mem0 + Graphify from Kiri for Erza context: Graphify now has
  the Erza graph indexed (`project_path` `erza` / `/app/workspaces/erza`,
  1423 nodes / 2878 edges / 98 communities); Mem0 project `erza` has seeded
  architecture/status/guideline memories plus this change.

## Verification evidence

- `cargo fmt --all -- --check` clean.
- `cargo clippy --workspace --all-targets --offline -- -D warnings` clean.
- `cargo test --workspace --offline` all pass: erza-agent 14, erza-core 8,
  erza-llm 9, erza-storage unit 13 + run_turns 5, erza-tools 11, erza-ui 8,
  erza-cli unit 9 + collab 8 + daemon 7 + e2e 4 + scenarios 5 + storage_cli 5.
  Postgres integration tests (15) returned pass in this run but skipped their
  bodies because `POSTGRES_URL` is not set locally.
- `cargo build --release -p erza-cli -p erza-ui --offline` succeeded.
- Graphify incremental rebuild succeeded after the code change (1423 nodes /
  2878 edges / 98 communities).

## Findings

- The working tree also contains unrelated uncommitted Kiri migration changes
  from another session (`Dockerfile`, `Tiltfile`, `docker-compose.yml`,
  `scripts/*kiri*`, and three later worklogs). They were left untouched and
  were not staged into this commit.
- The new tool policy is orthogonal to existing permission/approval checks:
  policy runs before the read/write permission and approval checks, so a tool
  must pass policy, permission, and approval (when applicable) to execute.
- `denied_tools` wins even when the same name appears in `allowed_tools`.
- No env-var override was added for the tool policy in this pass; it is
  configured in `config.toml` (`[runtime]`).

## Next steps

- Continue Phase 7 residual hardening: dedicated append-only `audit_log`
  table + retention/query command, daemon remote/loopback approval channel,
  and OS-level sandboxing (needs target-environment direction).
- Optional follow-up if container deployment needs it: env overrides for
  `allowed_tools`/`denied_tools`.

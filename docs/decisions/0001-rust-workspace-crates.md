# ADR-0001: Cargo workspace with six focused crates

Status: Accepted (Milestone 1)

## Context

Spec §6 suggests up to seven crates plus an app. Hermes' seams (provider profiles, transports, turn loop, memory providers, tool registry) show which boundaries earn their keep; its 31k-file sprawl shows the cost of over-splitting.

## Decision

Workspace: `erza-core` (types/config/errors/redaction), `erza-llm` (provider trait + adapters), `erza-tools` (registry + builtins), `erza-storage` (SQLite), `erza-agent` (loop/prompt/skills), `apps/erza-cli`. Security (permissions/redaction) lives inside `erza-tools`/`erza-core` for now rather than a separate `erza-security` crate; it can be extracted when approval/shell-safety grows.

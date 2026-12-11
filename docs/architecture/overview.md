# Erza Runtime — architecture overview

Erza Runtime is an independent, modular Rust workspace implementing an
autonomous AI agent framework (see `docs/hermes-study.md` for the reference
study). The first agent profile on it is **Erza**, an AI Engineering
Coordinator. The existing Hermes-based agent **Sana is untouched**: separate
codebase, data directory, database, credentials, and lifecycle.

```mermaid
flowchart LR
    CLI["apps/erza-cli<br/>(erza binary)"] --> LOOP["erza-agent<br/>AgentLoop + ContextBuilder"]
    LOOP --> LLM["erza-llm<br/>LlmProvider trait"]
    LLM --> OA["OpenAI-compatible adapter<br/>(OpenRouter etc. by config)"]
    LLM --> MOCK["Mock / EchoMock<br/>(tests, offline demo)"]
    LOOP --> TOOLS["erza-tools<br/>registry + workspace-jail file tools"]
    LOOP --> STORE["erza-storage<br/>SQLite (WAL)"]
    STORE --> DB[("erza.db")]
    LOOP --> SKILLS["skills/*/SKILL.md<br/>discovery (index in prompt)"]
    CORE["erza-core<br/>messages · events · config · errors · redaction"] -.shared.-> LOOP
```

## Crates

| Crate | Responsibility | Depends on |
|---|---|---|
| `erza-core` | Provider-neutral `Message`/`ToolCall`/`Usage`, `StreamEvent`, TOML+env `Config`, errors, secret redaction | serde, toml, thiserror |
| `erza-llm` | `LlmProvider` trait, OpenAI-compatible adapter (SSE streaming), mock providers, factory | erza-core, reqwest, futures-util |
| `erza-tools` | Tool registry/dispatch/timeouts/permissions; built-in workspace file tools | erza-core, erza-llm (types) |
| `erza-storage` | SQLite: profiles, sessions, messages, tool calls, usage, memory (+FTS5) | erza-core, rusqlite (bundled) |
| `erza-agent` | Execution loop, layered context builder, skills discovery | all of the above |
| `apps/erza-cli` | `erza` binary: init/doctor/config/run/chat/session/memory/tools/skills | all of the above |

Design rules (spec §17): the agent loop never depends on a concrete provider
or on the CLI; tools are permission-gated and workspace-jailed; failures are
values (tool-error outputs, typed errors), not panics; secrets live only in
environment variables referenced by name.

## Milestone 1 scope (Phases 1–5 vertical slice)

CLI → config → provider (streaming) → agent loop → ≥1 safe tool → SQLite
persistence → restart → session resume. Verified by `apps/erza-cli/tests/e2e.rs`
with the mock provider. ClickUp/GitHub/Sana integration intentionally absent.

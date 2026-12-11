# Erza Runtime

A modular, Rust-native autonomous AI agent framework — inspired by the
architecture of [Hermes Agent](https://github.com/NousResearch/hermes-agent)
(see `docs/hermes-study.md`), implemented independently in Rust. The first
agent profile is **Erza**, an AI Engineering Coordinator. Erza runs fully
independently of the existing Hermes-based agent Sana.

**Milestone 1 status:** Phases 0–5 vertical slice working — CLI → config →
LLM provider (streaming) → agent loop → permission-gated file tools →
SQLite persistence → restart → session resume. See `docs/roadmap.md`.

## Quickstart

```bash
cargo build --release

# Create a profile (config, SOUL.md identity, workspace, skills, database)
./target/release/erza init
# Linux/macOS: data dir defaults to ~/.local/share/erza ; override with --data-dir

# Validate everything (never prints secrets)
export ERZA_API_KEY=...        # or use the mock provider below
./target/release/erza doctor

# Offline demo — no key, no network (mock provider + real tool execution)
ERZA_PROVIDER_NAME=mock ./target/release/erza run --prompt "TOOL_DEMO please"

# Real provider (any OpenAI-compatible endpoint, e.g. OpenRouter)
ERZA_API_KEY=sk-... ./target/release/erza run --prompt "Summarise the workspace" --stream

# Interactive chat, sessions, memory, tools
./target/release/erza chat
./target/release/erza session list
./target/release/erza session show <id>
./target/release/erza memory add "Staging is on the small VPS" --category fact
./target/release/erza memory search "staging VPS"
./target/release/erza tools list
./target/release/erza skills list
./target/release/erza usage            # recorded token/session/memory analytics
./target/release/erza config show
```

Long-running daemon (Phase 9) — loopback-only HTTP API with token auth:

```bash
export ERZA_DAEMON_TOKEN=...            # referenced by env-var name in config
erza daemon                              # binds 127.0.0.1:4319 (config: runtime.daemon_addr)
curl localhost:4319/health
curl -H "x-erza-token: $ERZA_DAEMON_TOKEN" -H 'content-type: application/json' \
     -d '{"prompt":"hello"}' localhost:4319/run
curl -H "x-erza-token: $ERZA_DAEMON_TOKEN" localhost:4319/sessions
```

Resume a previous conversation any time:

```bash
./target/release/erza run --session <id> --prompt "continue"
./target/release/erza chat --session <id>
```

## Build & test

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test            # unit + e2e (mock provider; no network/credentials needed)
```

## Layout

```
crates/erza-core/      messages, events, config, errors, secret redaction
crates/erza-llm/       LlmProvider trait, OpenAI-compatible adapter (+SSE), mocks
crates/erza-tools/     tool registry/dispatch/permissions, workspace file tools
crates/erza-storage/   SQLite: profiles, sessions, messages, usage, memory (FTS5)
crates/erza-agent/     execution loop, layered prompt builder, skills discovery
apps/erza-cli/         the `erza` binary
profiles/erza/SOUL.md  Erza's identity (copied into the profile by `erza init`)
docs/                  architecture, ADRs, Hermes study, infrastructure, roadmap
scripts/erza.service   systemd template (Phase 9 daemon deployment)
```

## Configuration

TOML at `<data-dir>/config.toml` (written by `erza init`). The API key is
referenced by env-var name (`provider.api_key_env`, default `ERZA_API_KEY`) —
secrets never live in config files. Overrides: `ERZA_PROVIDER_NAME`,
`ERZA_BASE_URL`, `ERZA_MODEL`, `ERZA_WORKSPACE`, `ERZA_ALLOW_WRITE_TOOLS`,
`ERZA_DATA_DIR`. Write tools stay disabled until `allow_write_tools = true`.

## Safety defaults

Tools are jailed to the workspace (traversal/symlink escapes denied),
secret-bearing files (`.env`, keys…) are never accessible to tools, tool
output is secret-redacted, and there is no network listener yet. Writes and
the argv-only shell tool run only when pre-approved (`allow_write_tools`) or
approved per call (`approval_mode = "prompt"`; see ADR-0007).

License: MIT (see `LICENSE`). Reference architecture study:
<https://github.com/NousResearch/hermes-agent> (MIT, Nous Research); Erza is
an independent implementation — no upstream code is included.

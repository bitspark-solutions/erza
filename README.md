# Erza Runtime

A modular, Rust-native autonomous AI agent framework — inspired by the
architecture of [Hermes Agent](https://github.com/NousResearch/hermes-agent)
(see `docs/hermes-study.md`), implemented independently in Rust. The first
agent profile is **Erza**, an AI Engineering Coordinator. Erza runs fully
independently of the existing Hermes-based agent Sana.

**Milestone 1 status:** Phases 0–5 vertical slice working — CLI → config →
LLM provider (streaming) → agent loop → permission-gated file tools →
SQLite persistence → restart → session resume. See `docs/roadmap.md`.

![Erza icon](docs/assets/erza-icon.png)

Erza's expressive wink animation: ![Erza wink](docs/assets/erza-wink.gif)

A minimal UI scaffold is in `ui/` (icon on top, animation slots from
`ui/animations.json`; more animations can be added by appending slots).

## Quickstart

```bash
cargo build --release

# Create a profile (config, workspace, skills, database)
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
./target/release/erza schedule add daily-heartbeat "Summarise open work" --every-secs 86400
./target/release/erza events list --pending   # Phase 10 outbox (session/memory/run events)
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

## Container image (Phase 12 P12.0)

`Dockerfile` builds a multi-stage image (rust:1-bookworm builder →
debian:bookworm-slim runtime, non-root uid 10001). CI builds it on every
push/PR and pushes `ghcr.io/bitspark-solutions/erza:<git-sha>` on
`main` (tag-pinned; never `:latest`). The daemon keeps its loopback-only
bind inside the container; reach it with `docker exec` (loopback
equivalent, no public exposure). Data dir is `/data`
(`ERZA_DATA_DIR=/data`).

```bash
docker build -t erza:ci -f Dockerfile .
docker run -d --name erza-ci -e ERZA_DAEMON_TOKEN=... erza:ci
docker exec erza-ci curl -s http://127.0.0.1:4319/health
```

See `docs/scale-out-plan.md` for the phased scale-out plan.

## Local dev loop (Phase 12 P12.1)

`Tiltfile` (Starlark) + `docker-compose.yml` give a dev loop via Tilt:
`tilt up` builds the Erza image from the same `Dockerfile` CI uses and
runs the dev overlay — a single `erza` service (the daemon only).
Env defaults: `ERZA_PROVIDER_NAME=mock` (offline) and
`ERZA_DAEMON_TOKEN=dev-token` (override via host env). The daemon
keeps its loopback-only bind, so reach it with
`docker exec erza-dev curl -sf http://127.0.0.1:4319/health`.

## Layout

```
crates/erza-core/      messages, events, config, errors, secret redaction
crates/erza-llm/       LlmProvider trait, OpenAI-compatible adapter (+SSE), mocks
crates/erza-tools/     tool registry/dispatch/permissions, workspace file tools
crates/erza-storage/   SQLite: profiles, sessions, messages, usage, memory (FTS5)
crates/erza-agent/     execution loop, layered prompt builder (Erza identity
                       compiled into the core system prompt), skills discovery
apps/erza-cli/         the `erza` binary
docs/                  architecture, ADRs, Hermes study, infrastructure, roadmap
scripts/erza-docker.service + scripts/erza-docker-run.sh (container service, Phase 12)
Dockerfile            multi-stage container image (Phase 12 P12.0)
.dockerignore         keeps secrets/local state out of the image build context
Tiltfile             dev loop over docker compose (Phase 12 P12.1)
docker-compose.yml   dev overlay: erza daemon only (Phase 12 P12.1)
```

## Configuration

TOML at `<data-dir>/config.toml` (written by `erza init`). The API key is
referenced by env-var name (`provider.api_key_env`, default `ERZA_API_KEY`) —
secrets never live in config files. Overrides: `ERZA_PROVIDER_NAME`,
`ERZA_BASE_URL`, `ERZA_MODEL`, `ERZA_WORKSPACE`, `ERZA_ALLOW_WRITE_TOOLS`,
`ERZA_PROMPT_CACHING`, `ERZA_MEMORY_SEARCH_MODE`, `ERZA_DATA_DIR`.
`provider.prompt_caching = true` sends a stable per-profile
`prompt_cache_key`; `runtime.memory_search_mode` selects keyword/semantic/
hybrid memory retrieval. Write tools stay disabled until
`allow_write_tools = true`.

### Secrets (SOPS simple secret, optional)

Erza only reads env vars, so SOPS+age is just how they get populated at rest
(ADR-0008): one passphrase protects your age key locally; the encrypted
`secrets.enc.env` is safe to keep/commit, while plaintext `secrets.env` and
`erza-age-key.txt` are gitignored and never committed.

```powershell
# Windows (once): winget install SecretsOPerationS.SOPS FiloSottile.age
age-keygen -p -o erza-age-key.txt      # set your simple passphrase when prompted
#   copy the printed age1q... public key into .sops.yaml (replacing the placeholder)
copy secrets.env.example secrets.env   # fill in real values locally
.\scripts\encrypt-secrets.ps1
. .\scripts\load-secrets.ps1           # dot-source: decrypts into THIS terminal only
.\target\release\erza.exe doctor       # api_key_present=true (value never shown)
```

```bash
# Linux/macOS (once): apt install sops age
age-keygen -p -o erza-age-key.txt      # then put the age1q... public key in .sops.yaml
cp secrets.env.example secrets.env     # fill in real values locally
./scripts/encrypt-secrets.sh
source scripts/load-secrets.sh         # decrypts into THIS shell only
./target/release/erza doctor
```

On the VPS, the container launcher `scripts/erza-docker-run.sh` (installed
to `/usr/local/bin/erza-docker-run.sh`, see `scripts/erza-docker.service`)
decrypts `/var/lib/erza/secrets.enc.env` into the environment and (re)creates
the container from the image built on the VPS (`erza:main`), with
`/var/lib/erza` mounted at `/var/lib/erza` (the VPS config sets
`runtime.data_dir = "/var/lib/erza"`) and the container process running as the
host `erza` user (uid 999/gid 985) so data files keep their ownership. Plain
`sops -d` is used because sops 3.13.3's `exec-env` fails with trailing command
args (verified; ADR-0008). There the age key file (0600, user `erza`) is the
secret, since a service cannot prompt for a passphrase.

## Safety defaults

Tools are jailed to the workspace (traversal/symlink escapes denied),
secret-bearing files (`.env`, keys…) are never accessible to tools, tool
output is secret-redacted, and there is no network listener yet. Writes and
the argv-only shell tool run only when pre-approved (`allow_write_tools`) or
approved per call (`approval_mode = "prompt"`; see ADR-0007).

License: MIT (see `LICENSE`). Reference architecture study:
<https://github.com/NousResearch/hermes-agent> (MIT, Nous Research); Erza is
an independent implementation — no upstream code is included.

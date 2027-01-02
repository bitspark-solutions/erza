# Erza — AGENTS.md

Rust workspace (edition 2021, `rust-toolchain.toml` `stable`, Docker builder `rust:1-bookworm`): Tokio 1, Axum 0.8 loopback daemon + Clap 4 `erza` CLI, `rusqlite` 0.32 SQLite (schema v3, FTS5) or sync `postgres` 0.19, reqwest 0.12 OpenAI-compatible LLM. Plus `apps/erza-ui` (`eframe` `=0.34.3` Windows desktop) and a Go 1.22 Temporal bridge (`deploy/temporal/go-worker`, Temporal SDK v1.26.1).
Status (2027-01-02): Phases 0–10 and 13 complete in code/tests; Phase 11 partially done (scheduler + subagents done; MCP client/plugins/browser/multi-profile UX owner-scoped); Phase 12 scale-out in progress (`docs/roadmap.md`, `docs/scale-out-plan.md`).

## Commands (build / test / lint)

`cargo`/`rustc` are **NOT installed on the VPS host**. Run Rust gates inside KIRI on `rust:1-bookworm` (exact builder tag from `Dockerfile` — do not invent tags). `cargo` cache volumes prevent full rebuilds on the 4-core VPS. `erza-ui` is a Windows GUI crate: CI **excludes** it on every Linux job (`--exclude erza-ui`) — `README.md`'s unexcluded clippy line is stale.

CI commands (`.github/workflows/ci.yml` — run on GitHub runners, not on the VPS host without KIRI):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --exclude erza-ui --all-targets -- -D warnings
cargo test --workspace --exclude erza-ui
cargo test -p erza-storage --test postgres -- --test-threads=1   # needs POSTGRES_URL env (postgres:15-alpine in CI)
cargo build --release --workspace --exclude erza-ui
cargo audit                                                      # CI job `audit` (cargo-audit --locked)
for env in dev staging prod; do kubectl kustomize "deploy/k8s/overlays/${env}" > "/tmp/erza-${env}.yaml" && ! grep -q 'ghcr.io/bitspark-solutions/erza:placeholder' "/tmp/erza-${env}.yaml"; done
# erza-ui CI job (windows-latest ONLY):
cargo clippy -p erza-ui --all-targets -- -D warnings && cargo test -p erza-ui && cargo build --release -p erza-ui
```

Go worker CI (`working-directory: deploy/temporal/go-worker`; host `/usr/bin/go` is go1.24.2, module declares `go 1.22`):

```bash
cd deploy/temporal/go-worker && test -z "$(gofmt -l .)" && go vet ./... && go test ./... && go build ./...
```

Working KIRI container commands on the VPS (use the volume caches; `--exclude erza-ui` avoids GUI/X11 deps):

```bash
# fmt + clippy + tests + release CLI build
kiri run --rm -v "$PWD":/src -w /src -e CARGO_TARGET_DIR=/target -e CARGO_BUILD_JOBS=2 \
  -v erza-cargo-target:/target -v erza-cargo-registry:/usr/local/cargo/registry \
  rust:1-bookworm sh -c 'export RUSTUP_TOOLCHAIN="$(rustup toolchain list | head -n1 | cut -d" " -f1)"; cargo fmt --all -- --check && cargo clippy --workspace --exclude erza-ui --all-targets -- -D warnings && cargo test --workspace --exclude erza-ui && cargo build --release -p erza-cli'

# single test target variant: swap the cargo chain, keep the RUSTUP_TOOLCHAIN export
kiri run --rm -v "$PWD":/src -w /src -e CARGO_TARGET_DIR=/target \
  -v erza-cargo-target:/target -v erza-cargo-registry:/usr/local/cargo/registry \
  rust:1-bookworm sh -c 'export RUSTUP_TOOLCHAIN="$(rustup toolchain list | head -n1 | cut -d" " -f1)"; cargo test -p erza-storage --lib'

# container image (multi-stage builds ONLY -p erza-cli; never includes erza-ui)
kiri build --builder buildkit -t erza:ci -f Dockerfile .
```

`RUSTUP_TOOLCHAIN` export matters: `rust-toolchain.toml` specifies `channel = "stable"`, which otherwise makes rustup download a separate `stable` toolchain over the image's installed toolchain. `kubectl` and `tilt` are NOT installed on the VPS host (Kustomize check runs in CI or a container with `kubectl`).

## Runtime — develop through KIRI

- Docker CE is UNINSTALLED on this VPS; KIRI is the sole engine. `docker` is a symlink to KIRI's bundled Docker CLI (`/usr/local/bin/docker` -> `/usr/libexec/kiri/bin/docker`); `kiri` is native (`kiri ps`, `kiri build`, `kiri compose`, `kiri logs`, `kiri exec`, `kiri run`).
- Always develop/build via KIRI: `kiri build --builder buildkit -t <image:tag> -f Dockerfile <path>` (`--builder buildkit` recommended for Rust multi-stage) or `DOCKER_HOST=unix:///run/kiri/docker.sock kiri compose -f docker-compose.yml -p <project> up -d --build <svc>`.
- NEVER restart/stop the KIRI engine (`systemctl restart kiri`, `kiri engine stop/restart`): `KillMode=mixed` stops ALL VPS containers (including live `erza`, Keystone/OpenBao, mediconyx prod).
- KIRI port-leak gotcha (kiri-forge 0.1.1): recreating containers with host port bindings can leak host sockets (`port is already allocated` restart loops persisting until engine restart). Avoid `--force-recreate` on services with host ports; use targeted `up -d --build <svc>` and check `ss -ltn | grep <port>`. New dev host ports only if needed: 5 digits, 10000–32767, non-default, `127.0.0.1` loopback. NEVER renumber existing loopback/prod ports.
- `kiri exec` quirk: multi-line `sh -c` strings collapse newlines to spaces — use single-line commands with `;`. Testcontainers / Docker API clients need `DOCKER_HOST=unix:///run/kiri/docker.sock` (`/var/run/docker.sock` symlinks to `/run/kiri/docker.sock`).
- Erza compose specifics: root `docker-compose.yml` has `image: erza:dev` and **no `build:` key** (Tilt normally builds it, and `tilt` isn't on this VPS). Build first, then `up -d` (no host ports, so no port-leak risk):
  `kiri build --builder buildkit -t erza:dev -f Dockerfile . && DOCKER_HOST=unix:///run/kiri/docker.sock kiri compose -f docker-compose.yml -p erza-dev up -d erza`
  Dev service `erza` sets `container_name: erza-dev` (never collides with prod container `erza`), volume `erza-dev-data:/data`, `ERZA_PROVIDER_NAME` `mock`, `ERZA_DAEMON_TOKEN` default `dev-token` (override via host env). Never run prod launcher flags against `erza-dev`.
- `deploy/temporal/docker-compose.yml` is a laptop Docker Desktop spike binding default ports `5432`/`7233`/`8080` (banned defaults here) and relying on `host.docker.internal` reaching host loopback (broken on Linux for a `127.0.0.1`-only daemon). Do NOT run it on this VPS as-is.

## Memory & code graph — mem0 + graphify

Workflow: (1) BEFORE code sweeps/edits, recall mem0 + query graphify to find symbols/callers instead of broad Grep/Read; Read only files you edit. (2) AFTER milestones/decisions/incidents and after commits, save concise mem0 memories (never secrets) + refresh the graphify graph.

mem0 HTTP (`http://localhost:28842`, MCP `mcp__mem0__mem0_search_memory`/`mem0_add_memory` equivalents if MCP configured; project tag `erza`):

```bash
curl -s -m 15 -X POST http://localhost:28842/api/v1/memories/search -H 'Content-Type: application/json' -d '{"query":"<topic>","project":"erza","limit":5}'
curl -s -m 20 -X POST http://localhost:28842/api/v1/memories -H 'Content-Type: application/json' -d '{"content":"<concise fact/decision + why>","project":"erza","category":"decision|fact|guideline","tags":["<topic>"]}'
```

graphify HTTP (`http://localhost:28848`, MCP `mcp__graphify__*` equivalents): **ALWAYS pass `project_path` — omitting it silently queries default graph `mediconyx-e2e`.** Use bare graph name `"erza"` here (old docs used a `/app/...` path in MCP — on HTTP `/api/query` pass `"erza"`).

```bash
curl -s -m 60 -X POST http://localhost:28848/api/query -H 'Content-Type: application/json' -d '{"question":"<specific question>","token_budget":2000,"project_path":"erza"}'
curl -s -m 60 -X POST http://localhost:28848/api/context-bundle -H 'Content-Type: application/json' -d '{"symbols":["<Sym1>"],"token_budget":1500,"project_path":"erza"}'
# refresh on VPS after code changes:
rsync -a --exclude=.git --exclude=target /home/ubuntu/erza/ /home/ubuntu/.local-mcp/graphify-local-server/workspaces/erza/
curl -s -m 180 -X POST http://localhost:28848/api/build -H 'Content-Type: application/json' -d '{"path":"/app/workspaces/erza","force":false}'
```

Graph `erza` is live (1520 nodes, built fresh after the origin/main pull to `e83828b`). mem0 project `erza` currently returns few/no hits (fresh namespace) — query anyway and write milestones. If graphify misses Rust/CLI specifics, narrow with exact identifiers (`run_prompt_handler`, `ApprovalQueue`) or `context-bundle` + targeted Grep.

## Layout

- `crates/erza-core` — messages/events, `config.rs` (validation + `ERZA_*` env overrides), errors, `redact.rs`, `collab.rs` planners.
- `crates/erza-llm` — `LlmProvider` trait, `openai_compat.rs` (SSE streaming), `mock.rs` offline provider.
- `crates/erza-tools` — tool registry/dispatch/permissions (`registry.rs`), workspace-jailed file tools + `run_command` + bwrap (`builtin.rs`).
- `crates/erza-storage` — `Storage` trait, `SqliteStorage` (`db.rs`, schema v3), `PostgresStorage` (`postgres.rs`), `audit.rs`, `outbox.rs`, `schedules.rs`, `run_turns.rs` idempotency, `memory.rs` (FTS5 + local TF-IDF), `migrate.rs` (SQLite→PG copy).
- `crates/erza-agent` — `loop_engine.rs` (turn/tool loop + cancellation), `subagent.rs` (`AgentSubagentRunner` child sessions/tool narrowing/budgets/audit), `prompt.rs` (layered prompt; Erza identity compiled in), `skills.rs`.
- `apps/erza-cli` — `erza` binary (`main.rs` CLI + daemon HTTP routes; `approvals.rs` daemon approval queue) + integration tests in `tests/`.
- `apps/erza-ui` — native Windows desktop console (`eframe`, Aurora chrome, headless CLI fallback). Distinct from `ui/`, a static HTML/JS animation scaffold.
- `deploy/temporal/go-worker` — Go Temporal bridge (`workflows/`, `activities/`, `internal/config`, `cmd/{worker,start,signal,query}`); `deploy/temporal/docker-compose.yml` spike.
- `deploy/k8s` — Kustomize `base/`, `components/postgres-storage/`, `overlays/{dev,staging,prod}` (images pinned by sha/tag, no `:placeholder`).
- `scripts/` — `erza-docker-run.sh` + `erza-docker.service` (systemd container unit), `deploy-docker.sh` (CI deploy), SOPS encrypt/load scripts (`.sh`/`.ps1`). `config/erza.toml.example`, `docs/decisions/` (ADRs 0001–0010), `docs/architecture/`, `worklogs/`, `.plan/`.

## Code style & architecture

- CLI subcommands (`main.rs`): `init`, `doctor`, `config`, `run`, `chat`, `daemon`, `session`, `memory`, `usage`, `tools`, `skills`, `events`, `collab`, `schedule`, `storage`, `audit` (`audit list|prune`). Keep domain types/errors in `erza-core` (`thiserror` for library errors, `anyhow` at CLI boundary); redact via `erza-core::redact` before emitting tool/error text.
- Storage seam: `Storage` trait object (`Arc<dyn Storage>`) selected by `POSTGRES_URL` — non-empty UTF-8 URL selects `PostgresStorage` (runs `ensure_schema`), otherwise SQLite `<data-dir>/erza.db`. Never print `POSTGRES_URL` (even non-UTF-8 errors name only the var). Schema is v3 (`PRAGMA user_version = 3`, append-only `audit_log`); add idempotent upgrades for both SQLite and Postgres together. `erza storage migrate` (`migrate_sqlite_to_postgres`) requires a quiescent source, preflights conflicts, never mutates source, verifies counts.
- Config & secrets: TOML `<data-dir>/config.toml` stores `provider.api_key_env` (env var NAME, default `ERZA_API_KEY`), never key values. `ERZA_DATA_DIR` overrides data dir. `doctor` and `config show` report `*_present=true` only.
- Daemon invariants: `runtime.daemon_addr` must parse as `SocketAddr` with `ip().is_loopback()` (config rejects non-loopback). Routes: `GET /health` (open), `GET /sessions`, `GET /sessions/{id}/messages`, `POST /run`, `GET /approvals`, `POST /approvals/{id}`. `require_auth` middleware (`x-erza-token`) runs before body extractors on every non-`/health` route (401 must beat 400/415 — regression-tested). Body/prompt/concurrency limits yield 413/429.
- `/run` idempotency: optional `turn_seq` claims rows in `run_turns` atomically — replay returns prior result, concurrent pending claim returns 409, failed turn releases claim (survives restarts).
- Approvals & sandbox: `approval_mode` default `"deny"`, `allow_write_tools` default `false`. `approval_mode = "prompt"` uses CLI stdin or the daemon `ApprovalQueue` (`daemon_approval_timeout_secs`): `Drop` guard removes pending entries on future cancellation, `deny_all()` closes queue against new requests, timeout → denied. `allowed_tools` empty = all policy-allowed; `denied_tools` always wins. `run_command` is argv-only with timeout+kill; `shell_sandbox = "bwrap"` canonicalizes workspace for bwrap `--chdir` and fails closed if bwrap/user namespaces unavailable.
- LLM & memory: `collect_stream` must not let the usage-only final chunk be clobbered by synthetic `[DONE]` (past bug, regression-tested). `provider.prompt_caching` sends per-profile `prompt_cache_key`; `runtime.memory_search_mode` selects keyword/semantic(TF-IDF)/hybrid (ADR-0006 seam).
- Outbox/collab: `erza collab plan` is always dry-run; `erza collab send` refuses `dry_run = true` and POSTs bearer JSON from token env (`ERZA_SANA_TOKEN`/`ERZA_CLICKUP_TOKEN`/`ERZA_GITHUB_TOKEN`) with bounded redacted errors. Outbox HTTP dispatch allows HTTPS or loopback HTTP and dead-letters after 5 attempts.
- Temporal Go bridge: workflow code in `workflows.go` must stay deterministic — all `POST /run` HTTP happens in `activities.go` (`RunTurn` sends `turn_seq`). `ChatWorkflow` (ID `chat-{session_id}`) handles signals `UserMessage`/`Cancel`, queries `Status`/`LastResult`, dedupes `turn_seq`, and continue-as-new after `ContinueAsNewAfterTurns` carrying state forward.

## Testing

- Default offline gate uses the `mock` LLM provider — unit tests and CLI e2e suites (`apps/erza-cli/tests/{e2e,collab,daemon,scenarios,storage_cli}.rs`) need no API keys or network. Daemon tests bind ephemeral `127.0.0.1` ports and exercise real token auth (401 without token), approvals, cancellation, idempotency.
- Postgres integration (`crates/erza-storage/tests/postgres.rs`): **silently skips (passes without testing) if `POSTGRES_URL` is unset**. Set `POSTGRES_URL` explicitly and run `--test-threads=1` (CI uses `postgres:15-alpine`). Tests `TRUNCATE` 10 tables `RESTART IDENTITY CASCADE` — target only a throwaway DB.
- `erza-ui` unit tests are display-free helpers, but build/test that package only on Windows CI (`--exclude erza-ui` on Linux). Go tests use `testsuite.WorkflowTestSuite` + `testify` in-process (no Temporal server/Docker needed).
- Bugfixes require a RED→GREEN regression test (project convention in recent Phase 7 commits). Never delete/skip/weaken tests to pass, and never claim live VPS/cluster verification from mock tests — label documentary vs locally verified evidence accurately.

## Git & commits

- Branch `main` tracking `origin/main` (`bitspark-solutions/erza`). Commit style from `git log --oneline -8`: mixed Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`, `style:`, `ci:`, `k8s:`, `ui:`) and phase-scoped prefixes (`phase7: add opt-in bubblewrap shell sandbox that fails closed`). Match the area prefix; concise imperative subject.
- Pushing to `main` triggers CI `check` → `deploy` to the **live VPS** (`PR`s never deploy; `workflow_dispatch` on `main` does). Treat push-to-main as a production release.
- Worktree currently carries intentional uncommitted KIRI fixes in `scripts/erza-docker-run.sh` (and `scripts/deploy-docker.sh` — `docker`→`kiri`); never revert or `git checkout` them away.
- Agent instructions live solely in tracked `AGENTS.md` (legacy `agent.md` merged into it and removed via plain `mv` — commits must include both the `AGENTS.md` modification and `agent.md` deletion).
- Worklogs (mandatory per finished work item): create a NEW append-only file `worklogs/YYYY-MM-DD_<HHMMSS>_<slug>.md` (UTC timestamp; never edit existing entries). First line must be exactly `YYYY-MM-DD HH:MM:SS_UTC_<small title>` (see `worklogs/README.md` example), then Markdown with `## What was done`, `## Findings`, `## Next steps`. Plans go in `.plan/YYYY-MM-DD_<name>.md`.
- Notion mirror: local `worklogs/` is source of truth. Mirror each file (`README.md` and every entry) as one child page under Notion page "Erza - Worklogs" (`https://app.notion.com/p/447e76c53fd381bb89cffd8651fcf938?pvs=204`), titled with the exact filename and full file content as page content (Notion MCP `mcp__notion_official__*` when configured). Update `docs/scale-out-plan.md`, `docs/roadmap.md`, and `docs/production-checklist.md` status sections in the same change.

## Security & boundaries

- **Always:** keep daemon bound to loopback with `x-erza-token` auth on all non-`/health` routes; keep `approval_mode = "deny"` and `allow_write_tools = false` on the VPS profile unless owner changes them; preserve workspace jail, secret-file blocking, and redaction; reference keys by env var name in config; use `sops -d` (not `sops exec-env` — sops 3.13.3 fails with trailing args) and run `sops` in a directory matching `.sops.yaml` discovery; keep image runs non-root and image tags sha-pinned (`ghcr.io/bitspark-solutions/erza:<git-sha>`, never `:latest`).
- **Ask first:** any push/merge to `main` (auto-deploys production) or manual run of `scripts/deploy-docker.sh` / `systemctl restart erza-docker.service`; enabling write/shell tools, `approval_mode="prompt"` or `shell_sandbox="bwrap"` on VPS (bwrap user-namespace support unverified on VPS); setting `collab.dry_run = false` or adding live integration tokens (owner activation order: Sana first, ClickUp/GitHub deferred); building remaining Phase 11 items (MCP client, plugins, browser — needs owner scope decision); applying k8s manifests (P12.2 cluster apply still unverified) or provisioning Temporal/Kafka/Qdrant on this RAM-constrained VPS.
- **Never:** read, print, or commit `secrets.env`, `.env`, `erza-age-key.txt`, `*age-key*.txt`, age keys, or the values inside `secrets.enc.env`; commit plaintext secrets into `config.toml` or tests; bind daemon to `0.0.0.0` or publish port `4319`; point `POSTGRES_URL` tests at any non-disposable database; ship `erza-ui` in the Linux image (`ci.yml` smoke test asserts absence); run `deploy/temporal/docker-compose.yml` on this VPS; modify/restart Sana's `hermes-gateway.service` or the KIRI engine; store secrets in mem0, graphify, worklogs, or Notion.

## Live deployment & health

- Production on this VPS is **container `erza`** (image `erza:main`), managed by systemd **oneshot** unit `erza-docker.service` (`Type=oneshot`, `RemainAfterExit=yes`, `Environment=DOCKER_HOST=unix:///run/kiri/docker.sock`, `ExecStart=/usr/local/bin/erza-docker-run.sh`). Legacy binary unit `erza.service` was removed by deploys — never recreate it.
- Launcher `/usr/local/bin/erza-docker-run.sh` (matches repo `scripts/erza-docker-run.sh` incl. KIRI `kiri` CLI edits) decrypts `/var/lib/erza/secrets.enc.env` via `sops -d --output-type dotenv` using `SOPS_AGE_KEY_FILE=/var/lib/erza/erza-age-key.txt` (0600), then `kiri rm -f erza` + `kiri run -d --name erza --restart unless-stopped --user 999:985` with `/var/lib/erza` mounted at both `/var/lib/erza` and `/data`. So inside prod, `id -u` is **999** (image default uid is 10001 — CI checks 10001 only on plain `docker run`).
- No host port is published. Daemon binds `127.0.0.1:4319` inside the container network namespace — host `curl localhost:4319` does NOT reach it; probe with `kiri exec` (curl is installed in image). Also note launcher writes a `mktemp` `--env-file` with `ERZA_*` values without deleting it — never read `/tmp/tmp.*` env files.
- VPS profile (`/var/lib/erza/config.toml`): `runtime.data_dir = "/var/lib/erza"`, `approval_mode = "deny"`, OpenRouter model switched by owner to free `nvidia/nemotron-3.5-super-vl:free` (repo default `config/erza.toml.example` is `openai/gpt-4o-mini` — difference is intentional). SOPS env keys: `ERZA_API_KEY`, `ERZA_DAEMON_TOKEN` (optional `ERZA_SANA_TOKEN` etc. — never read values).
- Auto-deploy: push to `main` → CI `deploy` job SSHes `ubuntu@vps1.bitsparksolutions.com` with dedicated key → runs `scripts/deploy-docker.sh` → `git pull --ff-only` in `/home/ubuntu/erza`, installs launcher/unit, builds image `erza:main` (HEAD script runs `docker build` via KIRI's CLI; worktree edit switches to `kiri build`), `sudo systemctl restart erza-docker.service`. `/var/lib/erza` data/config/secrets are never touched by deploys.

Verified read-only probes (run on VPS):

```bash
kiri ps | grep erza
kiri exec erza curl -sf -m 2 http://127.0.0.1:4319/health
# {"auth":true,"limits":{"max_body_bytes":1048576,"max_concurrent_runs":4,"max_prompt_chars":20000},"profile":"erza","sessions":...,"status":"ok","total_tokens":...,"version":"0.1.0"}
kiri exec erza curl -s -o /dev/null -w '%{http_code}\n' -m 2 http://127.0.0.1:4319/sessions
# 401 (proves auth enforced; with valid header x-erza-token it returns sessions JSON)
kiri logs --tail 50 erza
journalctl -u erza-docker --no-pager -n 50
```

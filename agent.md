# agent.md

Instructions for AI coding agents working in this repository.

## Project

Erza is a Rust workspace providing an autonomous AI agent
framework:

- Workspace members: `crates/erza-core`, `crates/erza-llm`,
  `crates/erza-tools`, `crates/erza-storage`, `crates/erza-agent`,
  and `apps/erza-cli` (the `erza` binary).
- CLI subcommands: init/doctor/config/run/chat/session/memory/
  tools/skills, plus `daemon` (Phase 9) — a loopback-only HTTP
  API on `127.0.0.1:4319`; `/health` is open, `/sessions` and
  `/run` require the `x-erza-token` header.
- Container: root `Dockerfile` (multi-stage; non-root uid 10001;
  `ERZA_DATA_DIR=/data`; image entrypoint `/usr/local/bin/erza`,
  default command `daemon`).
- CI (`.github/workflows/ci.yml`): fmt, clippy, test, release
  build on every push/PR; image build + smoke test (daemon from
  the image, loopback bind and token auth preserved) on every
  PR; on `main` push: image to
  `ghcr.io/bitspark-solutions/erza:<sha>` and VPS redeploy.

## Build / test

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p erza-cli
docker build -t erza:ci -f Dockerfile .
tilt up (Tiltfile + docker-compose.yml; daemon-only overlay; reach
the daemon with `docker exec erza-dev curl -sf
http://127.0.0.1:4319/health`)
```

## Conventions in code

- Secrets: never commit `secrets.env`, `.env`, or age private
  keys. Secrets are SOPS-encrypted (`scripts/*`).
- The daemon must keep its loopback-only bind (loopback-only
  addresses are rejected by config validation). Container
  access uses `docker exec`, not published ports.
- Phase work updates `docs/scale-out-plan.md` status sections.

## Work logs and plans

- Work log: `worklogs/`. Every finished piece of work gets a NEW
  file `worklogs/YYYY-MM-DD_<HHMMSS>_<slug>.md`. The file MUST
  start with one header line of the form
  `YYYY-MM-DD HH:MM:SS_UTC_<small title>`. Then Markdown with
  sections `## What was done`, `## Findings`, `## Next steps`.
  Format details: `worklogs/README.md`.
- Mirror every file in `worklogs/` (README.md and each entry) to the
  dedicated Notion page "Erza - Worklogs"
  (https://app.notion.com/p/447e76c53fd381bb89cffd8651fcf938?pvs=204):
  create one child page under that page for each file, titled with
  the file name (e.g. `2026-12-31_175741_worklog-notion-mirror.md`),
  with the file content as the page content.
- Plans: `.plan/YYYY-MM-DD_<name>.md`.

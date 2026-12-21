# Infrastructure discovery (Phase 0)

## What was measured (this development machine, 2026-12-11)

| Item | Value |
|---|---|
| OS | Windows 11 Pro 10.0.26300 |
| CPU | AMD Ryzen 9 8945HX (16 threads) |
| RAM | 31.1 GiB total, ~8.4 GiB free at measurement |
| Disk C: | 157.9 GiB free / 794.9 GiB used |
| Rust | rustc/cargo 1.100.0 (stable channel pinned via `rust-toolchain.toml`) |
| Python / Node | 3.11.15 / v24.15.0 (Hermes reference only; Erza runtime needs neither) |
| crates.io | reachable (`cargo search` succeeded); versions resolved at build time |

## VPS status: INSPECTED read-only (2026-12-15), deployment pending owner go-ahead

One clean owner-authorized SSH session (`ubuntu@vps1.bitsparksolutions.com`,
key auth, `BatchMode`, no password prompts, no sudo, no changes, no retries)
ran only the documented read-only checks below. Results:

| Item | Value |
|---|---|
| Host | `vps-7f9e33d9`, user `ubuntu`, `x86_64` |
| OS | Ubuntu 25.04 |
| CPU / RAM | 4 cores; 7.6 GiB RAM (3.2 GiB used, 4.4 GiB available); 4.0 GiB swap (2.8 GiB used) |
| Disk | `/dev/sda1` 72G total, 25G available (66% used) |
| Rust | **no `rustc`/`cargo`** — build the release binary locally and copy it (or install Rustup at deployment time) |
| systemd | present (257) |
| Port 4319 | **not listening — free** for Erza's loopback daemon |
| Erza dirs | no `~/.local/share/erza`, no `/var/lib/erza` (clean install) |
| Sana | runs as `hermes-gateway.service` ("Sana Gateway - Messaging Platform Integration", active/running); other listeners include 22, 80, 443, 8000, 9090; `hermes` on `127.0.0.1:59333`, `opencode` on `127.0.0.1:49374` (owners hidden without sudo) |

Non-interference constraints (unchanged, now evidence-based):

- Sana's deployment was inventoried by service name/listener only and must
  not be modified — Erza gets a separate data dir, database, workspace,
  config, env vars, binary, user, and service unit.
- Erza's daemon (Phase 9) binds **loopback only** with token auth, so it
  cannot collide with Sana's listeners or reverse proxies. Port 4319 is
  confirmed free.
- Deployment beyond inspection (creating the `erza` user, installing the
  binary/`sops`/systemd unit, provisioning secrets) needs the owner's
  explicit go-ahead for sudo steps.

### Deployment completed (2026-12-15, owner-approved)

Single-purpose clean SSH sessions (key auth, `BatchMode`), Sana untouched:

- **Binary:** release built locally in Docker (`rust:1-bookworm`), ELF
  x86-64, SHA256 `2A6811CD…256B0`, installed `/usr/local/bin/erza` (0755),
  hash re-verified on the VPS after transfer.
- **sops:** 3.13.3 official release binary at `/usr/local/bin/sops`
  (GitHub asset SHA256 `e5bec334…fef6b` verified on-host; matches
  Keystone's pinned digest). `age` package not installed — apt archives
  returned 503 via the host proxy, and no external `age` binary is needed:
  sops decrypts age data internally using the key file.
- **Service:** user `erza` (system), `/var/lib/erza` (0755 `erza:erza`),
  `secrets.enc.env` + `erza-age-key.txt` at `0600 erza:erza` (staging
  copies in `~/erza-deploy` shredded/removed after install),
  `/usr/local/bin/erza-docker-run.sh` + `/etc/systemd/system/erza-docker.service`
  installed; profile created with `erza init` as `erza` (defaults:
  `allow_write_tools=false, approval_mode=deny` — owner decision).
- **Verified live:** `erza doctor` via the launcher all-pass (credentials
  set via decrypted env); service `enabled` + `active`;
  `GET /health` → `status:ok, auth:true, sessions:0` then after one
  authenticated `POST /run` → Erza greeting from the built-in identity,
  `sessions:1`, **`total_tokens:639`** (618 prompt / 21 completion —
  streamed usage accounting confirmed against the real provider);
  unauthenticated `/sessions` → 401; bound `127.0.0.1:4319` only;
  journal shows clean startup.
- **Model switch (2026-12-15, owner direction):** VPS `provider.model`
  changed from paid `openai/gpt-4o-mini` to free
  `nvidia/nemotron-3.5-super-vl:free` ($0/$0 on OpenRouter, `tools`
  supported). One-line config edit (as `erza` user, ownership preserved) +
  `systemctl restart` (also verifies §6 step 7). Live tool test:
  `tool_calls_made=7, turns_used=8, total_tokens=10433` — works, but more
  tool-happy than gpt-4o-mini (1 call / 2 turns locally). Local profile
  and repo default remain `gpt-4o-mini`.
- **Auto-deployment (2026-12-15):** push to `main` → GitHub Actions CI
  gates (fmt/clippy/test/build) → deploy job SSHs the release binary to
  VPS (dedicated key, secret `VPS_SSH_KEY`; host key pinned via variable
  `VPS_KNOWN_HOSTS`) → the script pulls the repo, installs the
  container unit + launcher from the repo, removes the legacy binary
  service, builds the image on the VPS, restarts the service (which
  recreates the container with the new image). `/var/lib/erza`
  (config/secrets/DB) untouched by deploys.
- **Scheduler verified (2026-12-15):** 60s interval test job ran through
  the daemon tick (`scheduled:<name>` session, usage recorded), then was
  deleted — production state remains *no seed schedules* (owner decision).
- **Secrets backend:** standalone SOPS+age per ADR-0008 (decision
  2026-12-15). Keystone (M2-live on this host) migration deferred to its
  M3 service identities; Erza startup must not depend on OpenBao unseal
  state after reboot.

Before deploying to the VPS, re-run these read-only checks and record
changes here:

```bash
cat /etc/os-release; uname -m; nproc; free -h; df -h
rustc --version; cargo --version            # else: rustup toolchain install stable
ss -tlnp                                      # port usage (expect no Erza conflicts)
systemctl list-units --type=service | head   # process manager in use
ls -la ~/.local/share/erza 2>/dev/null || echo "no existing Erza data dir"
```

## Resource budget design

- Single static-ish binary (rustls, bundled SQLite): no sidecar services,
  no separate DB server, no Python/Node runtime.
- SQLite WAL with one file; expected DB growth is the conversation log only.
- Context budgeting + top-k memory retrieval keep per-turn tokens bounded;
  usage is recorded per completion (`usage_records`) for cost visibility.
- Deployment: copy release binary + `erza init` a dedicated data dir per
  profile; Phase 9 adds the systemd unit; Phase 12 replaces it with the
  container (`scripts/erza-docker.service`).

## Secrets: SOPS simple secret (ADR-0008)

Owner decision (2026-12-13): SOPS + age protected by one simple passphrase
locally; on the VPS the 0600 age key file under `/var/lib/erza` is the secret
(systems can't prompt) and the `scripts/erza-docker-run.sh` launcher decrypts values
into the daemon's environment (plain `sops -d`; `sops exec-env` fails with
trailing args in sops 3.13.3 — verified, see ADR-0008).
Templates/helpers in repo (`.sops.yaml` placeholder public key,
`secrets.env.example`, `scripts/{encrypt,load}-secrets.{ps1,sh}`); plaintext
`secrets.env` and private keys are gitignored. Erza code unchanged — it still
only sees `ERZA_API_KEY` / `ERZA_DAEMON_TOKEN` env vars (ADR-0004). This is
Erza-only: Sana's secrets, keys, and service are untouched.

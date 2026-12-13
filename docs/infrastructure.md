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

## VPS status: NOT INSPECTED (explicit unknown)

Confirmed by the project owner (2026-12-11): **Sana already lives on the VPS**,
and no real LLM API key is available right now. No VPS host/credentials/access
path have been provided in this environment, so nothing here claims VPS facts
and no deployment or live-provider test has been performed.

Consequences already reflected in the roadmap:

- Development continues **offline with the mock provider** (all tests pass
  with zero network/credentials); the live-provider smoke test is deferred
  until a key exists.
- Sana's deployment was not inspected and must not be modified — only the
  non-interference design constraint applies: separate data dir, database,
  workspace, config, env vars, binary, and service unit for Erza.
- Erza's daemon (Phase 9) binds **loopback only** with token auth, so it
  cannot collide with Sana's listeners or reverse proxies.

Before deploying to the VPS, run read-only checks and record results here:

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
  profile; Phase 9 adds `scripts/erza.service` (systemd template already in repo).

## Secrets: SOPS simple secret (ADR-0008)

Owner decision (2026-12-13): SOPS + age protected by one simple passphrase
locally; on the VPS the 0600 age key file under `/var/lib/erza` is the secret
(systems can't prompt) and the `scripts/erza-run.sh` launcher decrypts values
into the daemon's environment (plain `sops -d`; `sops exec-env` fails with
trailing args in sops 3.13.3 — verified, see ADR-0008).
Templates/helpers in repo (`.sops.yaml` placeholder public key,
`secrets.env.example`, `scripts/{encrypt,load}-secrets.{ps1,sh}`); plaintext
`secrets.env` and private keys are gitignored. Erza code unchanged — it still
only sees `ERZA_API_KEY` / `ERZA_DAEMON_TOKEN` env vars (ADR-0004). This is
Erza-only: Sana's secrets, keys, and service are untouched.

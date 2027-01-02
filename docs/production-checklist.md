# Production checklist — resource activation

This document covers **resource activation and role decisions**, not all
remaining code work. The Erza core runtime is implemented for Phases 0–10 and
13 (Phase 7 residual hardening completed 2027-01-02; opt-in bwrap sandbox needs
Linux user namespaces), Phase 11 is partial (scheduler + subagents done; MCP,
plugins, browser, multi-profile UX remain owner/trigger-scoped), and Phase 12
scale-out is in progress (see `docs/roadmap.md`). The Phase 10 live send path (`erza collab send`) is now
implemented and tested locally; endpoints/tokens + `dry_run = false` are now
sufficient to activate it. Check items off in order and pair them with the
roadmap work items.

> **Security rule for this whole list:** never paste real secrets (API keys,
> tokens, passwords, private keys) into chat, git, or logs. Put values
> directly into the local/VPS secret store (SOPS flow, ADR-0008) and only
> report that they are set — `erza doctor` / `config show` prove presence
> (`*_present=true`) without printing values.

## 1. LLM provider key — unblocks live smoke test

**Status: ✅ DONE (2026-12-15)** — live via OpenRouter
(`openai/gpt-4o-mini`): `doctor` all-pass; identity prompt succeeded
(session `66fa5a6d-cc70-4e20-8022-b25e424f3ce1`); real tool-call smoke test
succeeded (session `5731912b-1203-4daa-9e95-22a56857fda2`: `list_directory`
call → tool result → summary persisted). Note: streamed token accounting
had a bug (usage-only chunk clobbered by the synthetic `[DONE]` event in
`collect_stream`) recording 0 tokens for those early calls — fixed with
regression tests; re-verify §6 step 3 with one fresh live prompt.

| Item | Detail |
|---|---|
| Provider account | e.g. OpenRouter (default config) or OpenAI direct; add small credit (~$5 is plenty for smoke tests) |
| API key | Create a named key (e.g. `erza-local`); store as `ERZA_API_KEY` |
| Decision | Provider + model (default ready: `https://openrouter.ai/api/v1`, `openai/gpt-4o-mini` — tool-calling capable) and expected spend |

Provision locally (choose one):

```powershell
# Option A: this terminal only
$env:ERZA_API_KEY = 'sk-or-...'
.\target\debug\erza.exe doctor

# Option B: SOPS at rest (recommended; see ADR-0008 / README "Secrets")
age-keygen -p -o erza-age-key.txt     # once; paste age1q... public key into .sops.yaml
copy secrets.env.example secrets.env  # fill ERZA_API_KEY locally (gitignored)
.\scripts\encrypt-secrets.ps1
. .\scripts\load-secrets.ps1
.\target\debug\erza.exe doctor        # expect [PASS] provider credentials
```

**Done when:** streaming prompt replies in real time and a tool prompt
(e.g. “Use list_directory to show the workspace files”) produces a real
tool call + summarised result. Report only redacted output (`doctor`,
token totals from `erza usage`).

## 2. VPS access + inspection — unblocks 24/7 deployment next to Sana

**Status: inspection ✅ DONE (2026-12-15)** — single clean read-only SSH
session (key auth, `BatchMode`, no sudo/changes): Ubuntu 25.04, `x86_64`,
4 cores, 7.6 GiB RAM (4.4 GiB available), 25G disk free, systemd present,
port 4319 free, no Rust toolchain (build binary locally), Sana =
`hermes-gateway.service` (must not be modified). Full facts in
`docs/infrastructure.md`. **Deployment approved by owner (2026-12-15)** —
Linux release binary built locally via Docker (`rust:1-bookworm`, ELF
verified, SHA256 `2A6811CD…256B0`); passwordless sudo confirmed; outbound
HTTPS to OpenRouter OK (200); `age` is in apt (not needed at runtime),
`sops` is not (official release binary installed, checksum-verified).
**Deployment ✅ DONE (2026-12-15, owner-approved)** — Linux release binary
(Docker-built, SHA256 verified on-host), checksum-verified sops 3.13.3,
`erza` user + `/var/lib/erza`, secrets at `0600`, profile init with
`deny` policy, service enabled/active; `doctor` all-pass via launcher;
`/health` ok; authenticated live `/run` succeeded with usage recorded
(639 tokens, session `c7d237ed-…`); unauth → 401; loopback-only bind.
Staging copies removed from the VPS home dir. Details:
`docs/infrastructure.md`. Remaining §6 items: scheduler test job (5) and
service-restart check (7) — optional confirmations, no blockers.

**Auto-deployment (2026-12-15, container):** every push to `main` now
deploys automatically — CI (fmt/clippy/test/build) → deploy job
uploads `scripts/deploy-docker.sh` via SSH using a dedicated deploy
key (repo secret `VPS_SSH_KEY`, public half in the VPS `ubuntu`
user's `authorized_keys`; host key pinned via repo variable
`VPS_KNOWN_HOSTS`) → `scripts/deploy-docker.sh` on the VPS pulls
the repo, installs the container unit + launcher from the repo,
removes the legacy binary service, builds the image on the VPS,
restarts the service (which recreates the container with the new
image) and health-checks via `docker exec`. Config/secrets/data
under `/var/lib/erza` are never touched by deploys.
PRs never deploy; manual runs via *workflow_dispatch* on the CI workflow.
Rotating the deploy key: generate a new keypair, replace the secret +
the `authorized_keys` line, done.
**Secrets backend decision (owner,
2026-12-15):** Keystone evaluated — it is M2-live on this same VPS
(SOPS + OpenBao Transit, scoped tokens proven) and would work — but Erza
uses the standalone age flow now (ADR-0008) so her startup never depends
on OpenBao being unsealed after a reboot. Migrate to Keystone when its
M3 service identities land. (Keystone's own pending item, unrelated to
Erza: move the OpenBao bootstrap file to the owner's password manager.)

| Item | Detail |
|---|---|
| SSH access | Host/IP, username, auth method (key preferred). Passwords/keys are installed by the owner directly on the machine — never pasted into chat |
| Privileges | sudo for installing binary/unit and `sops`/`age`; create user `erza` |
| Inspection output | Run the read-only commands in `docs/infrastructure.md` and record: OS/arch, RAM/disk, systemd present?, free loopback port 4319?, outbound HTTPS reachable |
| Sana facts (confirm, never modify) | Service name, install/data paths (collision avoidance only), localhost port/endpoint Erza may call, her actual handoff/API contract if one exists |

Deployment itself (already prepared in repo):

```bash
# On the VPS, as documented in scripts/erza-docker.service:
sudo install -m 0755 scripts/erza-docker-run.sh /usr/local/bin/erza-docker-run.sh
# Secrets: /var/lib/erza/secrets.enc.env (encrypted) + age key 0600 owned by erza
sudo cp scripts/erza-docker.service /etc/systemd/system/erza-docker.service
sudo systemctl daemon-reload && sudo systemctl enable --now erza-docker
```

**Done when:** `docker exec erza curl -sf http://127.0.0.1:4319/health`
(from the VPS) returns ok with limits reported, and `journalctl -u
erza-docker` shows clean startup/shutdown.

## 3. Phase 10 live integrations — ready for resources (code complete)

The transport is implemented and tested locally (`docs/architecture/collaboration.md`):
outbox lifecycle events dispatch to file/HTTPS-or-loopback HTTP (auth,
attempt tracking, 5-try dead-letter), `erza collab plan` is the dry-run
preview, and `erza collab send <sana|clickup|github> ...` POSTs the planned
JSON request with bearer auth when `collab.dry_run = false`. Live activation
needs the resources below (plus `dry_run = false`):

| Integration | Needed | Secret env var |
|---|---|---|
| Sana handoff | Endpoint URL she accepts + contract confirmation for `erza.handoff.v1` (or her real contract) | `ERZA_SANA_TOKEN` |
| ClickUp (optional, deferrable) | API token + target list endpoint/ID | `ERZA_CLICKUP_TOKEN` |
| GitHub (optional, deferrable) | Fine-grained token (issues write) + `owner/repo` issues endpoint | `ERZA_GITHUB_TOKEN` |
| Event receiver (generic) | HTTPS URL accepting posted outbox event JSON (loopback HTTP allowed for same-host receivers) | named by `--token-env`, default `ERZA_SANA_TOKEN` |

Then set endpoints + `dry_run = false`, and:

```bash
erza collab plan sana "Title" --description "…" --criterion "…"   # dry-run preview (never sends)
erza collab send sana "Title" --description "…" --criterion "…"   # live POST, bearer from token env
erza events dispatch --url <endpoint>                              # live outbox event POST
erza events list --pending                                         # verify drained / dead-letters
```

**Done when:** one real handoff/task is accepted by the receiver and the
matching outbox events show `status=sent`.

## 4. Secrets inventory (all via SOPS, ADR-0008)

| Env var | Used by | Local | VPS |
|---|---|---|---|
| `ERZA_API_KEY` | LLM provider | `secrets.env` | `secrets.enc.env` + age key (0600) |
| `ERZA_DAEMON_TOKEN` | daemon API auth (`x-erza-token`) | optional locally | required on VPS |
| `ERZA_SANA_TOKEN` | Sana dispatch bearer | optional | when Phase 10 live |
| `ERZA_CLICKUP_TOKEN` | ClickUp planner/dispatch | optional | optional |
| `ERZA_GITHUB_TOKEN` | GitHub planner/dispatch | optional | optional |

Back up the age passphrase/key in a password manager (ideally two copies).
Loss of both = re-create provider keys; no other state depends on them.

## 5. Decisions needed from the owner

- [x] Provider + model + rough budget — OpenRouter `openai/gpt-4o-mini`
      (default, live-verified 2026-12-15; swap is config-only).
      **Updated 2026-12-15:** VPS switched to free
      `nvidia/nemotron-3.5-super-vl:free` for now (owner direction; $0
      pricing, tools verified live — 7 tool calls/8 turns on the test
      prompt, chattier than gpt-4o-mini). Local profile and repo default
      remain `gpt-4o-mini`; reverting is a one-line VPS config change.
- [x] Daemon write/shell policy — **`deny`** (owner decision 2026-12-15;
      headless daemon prompt mode now has an opt-in authenticated loopback
      approval queue `GET /approvals` + `POST /approvals/{id}` as of
      2027-01-02, but the VPS profile stays `deny` until owner changes it)
- [x] Seed schedules — **none at first** (owner decision 2026-12-15)
- [x] Phase 10 order — **Sana first**, ClickUp/GitHub later (owner
      decision 2026-12-15)

## 6. Activation verification sequence (after items above)

For Phase 10 once endpoints/tokens are set: `erza collab plan <kind> ...`
must print `planned_not_sent: true` (always dry-run), then
`erza collab send <kind> ...` must print `sent: true` with the receiver's 2xx
status; verify `erza events dispatch --url ...` drains outbox events and
dead-letters failing ones after 5 attempts (`erza events list --pending`).


1. ✅ `erza doctor` — credentials PASS locally and on VPS (via launcher)
2. ✅ Live prompts local (identity + tool call, 2026-12-15); live `/run`
   tool prompt on VPS (2026-12-15, free Nemotron: `tool_calls_made=7`)
3. ✅ `erza usage` — VPS first run recorded 639 tokens (post-fix); local
   re-verification with one fresh prompt still recommended
4. ✅ Daemon: `/health` ok, authenticated `/run` 200, unauth `/sessions` 401
   (oversized-prompt 413 is unit-tested; live probe optional)
5. ✅ Scheduler (2026-12-15): 60s test job `sched-smoke` ran via daemon
   tick (`scheduled run completed`, session `e81e1fb0-…`, sessions 2→3,
   +1,057 tokens); test job deleted afterwards — no schedules at rest
6. ⏳ Phase 10: `collab plan` dry-run → `collab send` live dispatch + outbox dispatch → receiver confirms receipt
7. ✅ Restart VPS service (2026-12-15 model switch): restart succeeded,
   service `active`, `doctor` all-pass, live `/run` 200 after restart

## Suggested order

1. Provider key (§1) — ~15 minutes, proves the live LLM path locally
2. VPS access + inspection (§2) — deploy alongside Sana, untouched
3. Sana endpoint/token (§3) — first live handoff
4. ClickUp/GitHub (§3) — only if/when wanted

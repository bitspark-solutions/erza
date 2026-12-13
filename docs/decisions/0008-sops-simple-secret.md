# ADR-0008: Secrets at rest via SOPS + one simple age secret

Status: Accepted (owner request, 2026-12-13; templates/scripts landed same day)

## Context

Erza never reads a secret manager directly: config stores only env-var *names*
(ADR-0004) and the binary reads `ERZA_API_KEY` / `ERZA_DAEMON_TOKEN` from its
environment. What was missing is a simple, normal way to keep those values
encrypted at rest — without HashiCorp Vault/SOPS-KMS complexity — for local
dev and the future VPS deployment (alongside Sana, fully separate).

## Decision

- **SOPS + age with one simple secret.** Locally, the age private key is
  passphrase-protected (`age-keygen -p`); the passphrase is the owner's one
  simple secret (kept in a password manager). On the VPS (systemd cannot
  prompt), the age key file itself is the secret: `0600`, owned by user
  `erza`, under `/var/lib/erza`.
- `secrets.env` (plaintext `KEY=VALUE` lines) exists only locally/on the VPS
  and is gitignored, as are age private-key files. `secrets.enc.env` is
  encrypted and safe to store/commit (the `.enc.env` name matters: sops
  detects the dotenv format from the extension — `secrets.env.enc` defaults
  to JSON and fails `exec-env`; verified with sops 3.13.3); `.sops.yaml`
  holds only the *public*
  key (`age1q...`, placeholder in repo until the owner generates theirs).
- Erza code is unchanged: SOPS only populates the environment
  (`scripts/load-secrets.{ps1,sh}` locally; on the VPS the
  `scripts/erza-run.sh` launcher — installed as `/usr/local/bin/erza-run.sh`
  and pointed to by `scripts/erza.service` — runs plain `sops -d`, exports
  the values, and `exec`s `erza daemon`). `sops exec-env` was tested and
  rejected: with sops 3.13.3 it fails "missing file to decrypt" whenever the
  command has trailing arguments (verified via PowerShell, cmd.exe, and Git
  Bash), which the daemon invocation requires. `erza doctor`/`config show`
  report `*_present=true|false` only.
- Rotation: update the value in `secrets.env`, re-encrypt, restart Erza.
  Sana's secrets/service are never involved (separate file, key, data dir).

## Consequences

Losing both the age key and its passphrase loses the secrets (recoverable by
re-creating provider keys — no other state depends on them). Templates in
repo: `.sops.yaml`, `secrets.env.example`; helpers: `scripts/encrypt-secrets.*`,
`scripts/load-secrets.*`, `scripts/erza-run.sh` (plus `.gitattributes` pinning
LF for shell/systemd files). Vault can still sit in front later (inject the same
env vars) without any Erza change.

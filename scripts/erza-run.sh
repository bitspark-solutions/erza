#!/usr/bin/env bash
# Erza launcher (VPS/systemd): decrypt secrets.enc.env into the environment,
# then exec the erza binary (default subcommand: daemon). Replaces the shell,
# so SIGINT/SIGTERM go straight to erza's graceful shutdown.
#
# Install: cp scripts/erza-run.sh /usr/local/bin/erza-run.sh && chmod 0755 /usr/local/bin/erza-run.sh
# Env overrides: ERZA_SECRETS_FILE (default /var/lib/erza/secrets.enc.env),
#                ERZA_BIN (default /usr/local/bin/erza), SOPS_AGE_KEY_FILE.
# Why not `sops exec-env`? sops 3.13.3 exec-env fails with trailing command
# args ("missing file to decrypt", verified on Windows/PowerShell/cmd/Git
# Bash); this wrapper only relies on plain `sops -d`, which is verified.
set -euo pipefail

SECRETS_FILE="${ERZA_SECRETS_FILE:-/var/lib/erza/secrets.enc.env}"
ERZA_BIN="${ERZA_BIN:-/usr/local/bin/erza}"

command -v sops >/dev/null 2>&1 || {
  echo "erza-run: sops not found (install: apt install sops age)" >&2
  exit 1
}
[ -f "$SECRETS_FILE" ] || {
  echo "erza-run: encrypted secrets file not found: $SECRETS_FILE" >&2
  exit 1
}

while IFS='=' read -r key value || [ -n "${key:-}" ]; do
  case "$key" in
    ''|'#'*) continue ;;
  esac
  value="${value%$'\r'}"
  case "$value" in
    \"*\") value="${value#\"}"; value="${value%\"}" ;;
    \'*\') value="${value#\'}"; value="${value%\'}" ;;
  esac
  export "$key=$value"
done < <(sops -d --output-type dotenv "$SECRETS_FILE")

if [ "$#" -eq 0 ]; then
  set -- daemon
fi
exec "$ERZA_BIN" "$@"

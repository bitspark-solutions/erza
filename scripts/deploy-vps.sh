#!/usr/bin/env bash
# VPS-side installer for Erza auto-deployment (CI: .github/workflows/ci.yml).
# Runs ON the VPS via SSH as user ubuntu (passwordless sudo). Invoked by the
# GitHub Actions deploy job after scp'ing these files to ~/erza-deploy-incoming/:
#   erza (Linux release binary), erza.sha256, deploy-vps.sh (this script)
#
# Usage: deploy-vps.sh <binary-path> <expected-sha256> [git-sha]
#
# Safety: verifies SHA256 + ELF magic before touching the installed binary,
# backs up the current binary to /usr/local/bin/erza.prev, restarts the
# service, and rolls back + restarts if /health does not come back OK.
# It never touches /var/lib/erza (config, secrets, database are preserved).
set -euo pipefail

BIN_SRC="${1:?usage: deploy-vps.sh <binary> <expected-sha256> [git-sha]}"
EXPECTED_SHA="${2:?expected sha256}"
GIT_SHA="${3:-unknown}"
HEALTH_URL="http://127.0.0.1:4319/health"

[[ "$EXPECTED_SHA" =~ ^[0-9a-f]{64}$ ]] || { echo "deploy: bad sha256 format: $EXPECTED_SHA" >&2; exit 1; }
[ -f "$BIN_SRC" ] || { echo "deploy: binary not found: $BIN_SRC" >&2; exit 1; }

actual="$(sha256sum "$BIN_SRC" | awk '{print $1}')"
if [ "$actual" != "$EXPECTED_SHA" ]; then
  echo "deploy: sha256 mismatch (expected $EXPECTED_SHA, got $actual)" >&2
  exit 1
fi

magic="$(head -c 4 "$BIN_SRC" | od -An -tx1 | tr -d ' \n')"
if [ "$magic" != "7f454c46" ]; then
  echo "deploy: not an ELF binary (magic=$magic)" >&2
  exit 1
fi

echo "deploy: verified sha256=$actual git=$GIT_SHA"

sudo cp -a /usr/local/bin/erza /usr/local/bin/erza.prev
sudo install -m 0755 "$BIN_SRC" /usr/local/bin/erza
sudo systemctl restart erza

healthy=0
for _ in $(seq 1 20); do
  if curl -fsS --max-time 3 "$HEALTH_URL" >/dev/null 2>&1; then
    healthy=1
    break
  fi
  sleep 1
done

if [ "$healthy" != "1" ]; then
  echo "deploy: /health not OK after restart — rolling back to previous binary" >&2
  sudo cp -a /usr/local/bin/erza.prev /usr/local/bin/erza
  sudo systemctl restart erza
  sleep 2
  curl -fsS --max-time 3 "$HEALTH_URL" >/dev/null 2>&1 \
    && echo "deploy: rollback healthy (previous binary restored)" >&2 \
    || echo "deploy: CRITICAL rollback also unhealthy — manual intervention needed" >&2
  exit 1
fi

echo "deploy: OK (git=$GIT_SHA sha256=$actual)"
echo "deploy: health: $(curl -fsS --max-time 3 "$HEALTH_URL")"

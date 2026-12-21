#!/usr/bin/env bash
# Erza container launcher (VPS/systemd): decrypt secrets.enc.env into the
# environment, then (re)create the container from the built image. The
# container runs the daemon with /var/lib/erza mounted at /var/lib/erza
# (the VPS config.toml sets runtime.data_dir = "/var/lib/erza"); the
# daemon binds loopback-only inside the container, so it is probed via
# `docker exec` (curl is present in the image).
#
# Install: cp scripts/erza-docker-run.sh /usr/local/bin/erza-docker-run.sh && chmod 0755 /usr/local/bin/erza-docker-run.sh
# Env overrides: ERZA_SECRETS_FILE (default /var/lib/erza/secrets.enc.env),
#                ERZA_IMAGE (default erza:main),
#                ERZA_CONTAINER_NAME (default erza),
#                SOPS_AGE_KEY_FILE (default /var/lib/erza/erza-age-key.txt).
# Why not `sops exec-env`? sops 3.13.3 exec-env fails with trailing command
# args ("missing file to decrypt", verified on Windows/PowerShell/cmd/Git
# Bash); this wrapper only relies on plain `sops -d`, which is verified.
set -euo pipefail

SECRETS_FILE="${ERZA_SECRETS_FILE:-/var/lib/erza/secrets.enc.env}"
IMAGE="${ERZA_IMAGE:-erza:main}"
CONTAINER_NAME="${ERZA_CONTAINER_NAME:-erza}"
DATA_HOST="/var/lib/erza"
# The VPS config.toml sets runtime.data_dir = "/var/lib/erza", so the
# data dir must be mounted at the same path inside the container. The
# image also sets ERZA_DATA_DIR=/data; /data is bind-mounted to the
# same host directory so a config-less install still persists data.
DATA_CONTAINER="/var/lib/erza"
# Host erza user (uid/gid) so files written into the mounted data dir keep
# their existing ownership (the image's own uid 10001 is intentionally not
# used here).
RUN_USER="999:985"

command -v sops >/dev/null 2>&1 || {
  echo "erza-docker-run: sops not found (install: apt install sops age)" >&2
  exit 1
}
[ -f "$SECRETS_FILE" ] || {
  echo "erza-docker-run: encrypted secrets file not found: $SECRETS_FILE" >&2
  exit 1
}

# Decrypt secrets into this shell's environment (same loop as erza-run.sh).
export SOPS_AGE_KEY_FILE="${SOPS_AGE_KEY_FILE:-/var/lib/erza/erza-age-key.txt}"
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

# (Re)create the container so a rebuilt image is picked up.
docker rm -f "$CONTAINER_NAME" >/dev/null 2>&1 || true

# Pass the decrypted ERZA_* env vars to the container via --env-file.
envfile="$(mktemp)"
env | grep -E '^(ERZA_[A-Za-z_]+)=' > "$envfile"

docker run -d --name "$CONTAINER_NAME" \
  --restart unless-stopped \
  --user "$RUN_USER" \
  -v "$DATA_HOST:$DATA_CONTAINER" \
  -v "$DATA_HOST:/data" \
  --env-file "$envfile" \
  "$IMAGE"

# Wait for the daemon health endpoint. Inside the container the daemon
# binds 127.0.0.1:4319 (loopback only); docker exec shares the container's
# network namespace, so the probe works without publishing ports.
healthy=0
for _ in $(seq 1 30); do
  if docker exec "$CONTAINER_NAME" curl -sf -m 2 http://127.0.0.1:4319/health >/dev/null 2>&1; then
    healthy=1
    break
  fi
  sleep 1
done
if [ "$healthy" != "1" ]; then
  echo "erza-docker-run: container did not become healthy" >&2
  docker logs "$CONTAINER_NAME" || true
  exit 1
fi
echo "erza-docker-run: container $CONTAINER_NAME healthy: $(docker exec "$CONTAINER_NAME" curl -sf -m 2 http://127.0.0.1:4319/health)"

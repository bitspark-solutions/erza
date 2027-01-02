#!/usr/bin/env bash
# VPS redeploy for the Erza container deployment (runs on the VPS, invoked
# by CI). Updates the repo clone, installs the container unit + launcher
# from the repo, removes the legacy binary service, builds the container
# image on the VPS, and restarts the service (which recreates the
# container with the new image).
#
# Usage: deploy-docker.sh   (env overrides: ERZA_REPO_DIR, ERZA_IMAGE)
set -euo pipefail

REPO="${ERZA_REPO_DIR:-/home/ubuntu/erza}"
IMAGE="${ERZA_IMAGE:-erza:main}"

git -C "$REPO" pull --ff-only

# Install the container unit + launcher from the repo.
sudo install -m 0755 "$REPO/scripts/erza-docker-run.sh" /usr/local/bin/erza-docker-run.sh
sudo cp "$REPO/scripts/erza-docker.service" /etc/systemd/system/erza-docker.service

# Stop the legacy binary service (if loaded) and remove it, plus its
# launcher and binary.
sudo systemctl stop erza.service >/dev/null 2>&1 || true
sudo rm -f /etc/systemd/system/erza.service
sudo rm -f /usr/local/bin/erza-run.sh
sudo rm -f /usr/local/bin/erza
sudo rm -f /usr/local/bin/erza.prev

sudo systemctl daemon-reload
sudo systemctl enable erza-docker.service

# Build the container image on the VPS.
kiri build --builder buildkit -t "$IMAGE" -f "$REPO/Dockerfile" "$REPO"

# Restart the service; the launcher (re)creates the container with the
# new image and waits for the daemon health.
sudo systemctl restart erza-docker.service

# The launcher already waited for /health via docker exec; double-check.
if ! kiri exec erza curl -sf -m 2 http://127.0.0.1:4319/health >/dev/null 2>&1; then
  echo "deploy-docker: container erza did not become healthy" >&2
  kiri logs erza || true
  exit 1
fi
echo "deploy-docker: OK (image=$IMAGE, container=erza)"

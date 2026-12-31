# Erza dev loop (P12.1) — orchestration over docker compose.
#
# Usage:
#   tilt up      # start the dev overlay (docker-compose.yml)
#   tilt down    # stop it
#
# The dev overlay is scoped to the erza daemon only (plan §14.2; the
# plan's "erza-api" name refers to the daemon workload — the binary
# is `erza daemon`). The daemon keeps its loopback-only bind
# (127.0.0.1:4319, enforced by code), so the API is reached with
# `docker exec erza-dev curl http://127.0.0.1:4319/health` rather
# than by published ports.

# Build the Erza image from the same Dockerfile CI uses (dev tag).
docker_build('erza:dev', '.', dockerfile='Dockerfile')

# Dev overlay: the erza daemon container only (docker-compose.yml).
docker_compose('./docker-compose.yml')

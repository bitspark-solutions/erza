# Erza container image — Phase 12 P12.0 (see docs/scale-out-plan.md).
#
# Multi-stage: rust:1-bookworm builder -> debian:bookworm-slim runtime,
# non-root uid 10001 (plan §4). The daemon keeps its loopback-only bind:
# inside a container the API is reachable only from within the container
# (docker exec), i.e. loopback-equivalent, no public exposure
# (plan §4 Ingress decision still pending).

FROM rust:1-bookworm AS builder
WORKDIR /build
# Copy the workspace (path dependencies make manifest-only layer caching
# impractical for this workspace layout).
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY apps/ apps/
# Only the CLI/daemon is built here. apps/erza-ui is a native Windows desktop
# console and is intentionally not compiled or copied into the runtime image.
RUN cargo build --release -p erza-cli

FROM debian:bookworm-slim
# curl is installed only so container health checks can run via
# `docker exec` (the daemon itself stays loopback-only). bubblewrap is
# installed for opt-in `runtime.shell_sandbox = "bwrap"` (Phase 7).
RUN apt-get update \
 && apt-get install -y --no-install-recommends curl bubblewrap \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --gid 10001 erza \
 && useradd --uid 10001 --gid erza --create-home erza
COPY --from=builder /build/target/release/erza /usr/local/bin/erza
# Data dir for config/DB/workspace (ERZA_DATA_DIR override).
ENV ERZA_DATA_DIR=/data
RUN mkdir -p /data && chown -R erza:erza /data
USER erza
WORKDIR /data
ENTRYPOINT ["/usr/local/bin/erza"]
CMD ["daemon"]

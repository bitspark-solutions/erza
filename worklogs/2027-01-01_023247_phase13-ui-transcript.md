2027-01-01 02:32:47_UTC_phase13 UI transcript + P12.2 kustomize staging
# Worklog: Phase 13 UI transcript (commit 32964b3) + P12.2 kustomize/k3s staging prep

## What was done

- Ran the full CI suite against the four Phase 13 changes
  (`apps/erza-cli/src/main.rs`, `apps/erza-cli/tests/daemon.rs`,
  `crates/erza-storage/src/sessions.rs`, `apps/erza-ui/src/main.rs`):
  `cargo fmt --all -- --check` (clean),
  `cargo clippy --workspace --all-targets --offline -- -D warnings`
  (clean), `cargo test --workspace --offline` (all pass, including the
  new `session_in_profile_is_profile_scoped` storage test and the
  `/sessions/{id}/messages` e2e coverage in `tests/daemon.rs`),
  `cargo build --release -p erza-cli --offline` and
  `cargo build --release -p erza-ui --offline` (both succeed).
- Committed `ui: complete Phase 13 UI transcript (transcript view)`
  (32964b3) and pushed to `origin main`.
- Verified the daemon on host loopback with
  `ERZA_PROVIDER_NAME=mock`, `ERZA_DAEMON_TOKEN=dev-token`,
  `ERZA_DATA_DIR=...Temp\opencode\erza-verify`:
  `curl -sf http://127.0.0.1:4319/health` returns
  `{"auth":true,...,"profile":"erza","status":"ok",...}`.
- Drafted P12.2 Kustomize manifests (`kustomize.yaml` at root +
  `deploy/k8s/base` + `deploy/k8s/overlays/{dev,staging,prod}`); verified
  rendering via `kubectl kustomize deploy/k8s/overlays/staging`.
  The staging overlay maps to namespace `erza-staging` with 1 replica,
  SQLite PVC (`erza-data`, 1Gi), `Recreate` strategy, exec/curl probes on
  `/health` (loopback bind unchanged), resource requests/limits sized
  for the shared VPS, and a PodDisruptionBudget with `maxUnavailable: 1`.

## Findings

- The `GET /sessions/{id}/messages` route reuses the daemon's
  profile-scoped storage check (`session_in_profile`), so unknown
  sessions and sessions from unrelated profiles both return 404; this is
  covered by e2e tests and the storage unit test.
- `/health` reports `auth:true` whenever `ERZA_DAEMON_TOKEN` is set, and
  the mock provider needs no API key, so the daemon runs fully offline.
- Local Docker build of the erza image failed because the Dockerfile's
  `debian:bookworm-slim` base image could not be pulled offline; this is
  expected in offline envs, and the image CI (`.github/workflows/ci.yml`)
  builds and smoke-tests the container where a registry is reachable.
- Kustomize exec probes (curl inside the container) are the correct
  probe type for the loopback-only daemon; HTTP probes against the Pod
  IP would fail by design.

## Next steps

- Apply the staging overlay on the VPS k3s (needs the
  `erza-daemon-token` Secret in `erza-staging` first, then
  `kubectl apply -k deploy/k8s/overlays/staging`) and confirm
  `kubectl exec` /health from the pod.
- Switch the Deployment strategy to `RollingUpdate` after P12.3
  externalizes state; revisit PDB (`minAvailable: 1`) with >1 replica.
- Record `session_in_profile` + `/sessions/{id}/messages` as shipped
  follow-ups in ADR-0010 (transcript support), if not already noted.

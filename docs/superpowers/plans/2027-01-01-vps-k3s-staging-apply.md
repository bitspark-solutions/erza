# VPS k3s staging overlay apply Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Create the `erza-daemon-token` Secret in namespace `erza-staging`, apply the staging Kustomize overlay, and verify the daemon health‑check via exec `curl` inside the pod.

**Architecture:** The staging overlay (`deploy/k8s/overlays/staging`) renders a Deployment with `Recreate` strategy, 1 replica, a 1 Gi SQLite PVC named `erza-data`, and a PodDisruptionBudget. A Secret `erza-daemon-token` (key `token`) must exist in `erza-staging`; the daemon reads it via `x-erza-token` header. Health probes use exec `curl -sf -m 2 http://127.0.0.1:4319/health` because the daemon binds loopback only. After applying, `kubectl rollout status` confirms the pod is ready, and `kubectl exec` checks the health endpoint.

**Tech Stack:** kubectl, Kustomize, PowerShell, Kubernetes (k3s) cluster, loopback‑only daemon.

**Spec:** `docs/scale-out-plan.md` §11 P12.2 exit criteria and §12 VPS reality check; `docs/decisions/0010-rust-ui-framework.md` for token‑auth constraints.

---
### Review Focus
- Secret contains correct token (`dev-token` default) and is not committed to git.
- Overlay renders correct namespace (`erza-staging`), 1 replica, PVC size, strategy.
- Health‑check uses exec probe, not HTTP pod‑IP probe, matching loopback bind.
- Systemd production deployment stays untouched.

---
### Task 1: Create the `erza-daemon-token` Secret in `erza-staging`
**Files:**
- Create (imperative): `kubectl create secret generic erza-daemon-token --from-literal=token=dev-token -n erza-staging`

**Interfaces:**
- Consumes: none (env var `ERZA_DAEMON_TOKEN` may override)
- Produces: Kubernetes Secret `erza-daemon-token` in namespace `erza-staging`

**Steps:**
- [ ] **Step 1:** Run PowerShell command `kubectl create secret generic erza-daemon-token --from-literal=token=dev-token -n erza-staging`.
- [ ] **Step 2:** Verify with `kubectl get secret erza-daemon-token -n erza-staging -o yaml`.

---
### Task 2: Apply the staging Kustomize overlay
**Files:**
- Apply: `kubectl apply -k deploy/k8s/overlays/staging`

**Interfaces:**
- Consumes: the Secret created in Task 1, the overlay manifests
- Produces: Deployment `erza-api`, PVC `erza-data`, PDB in namespace `erza-staging`

**Steps:**
- [ ] **Step 1:** Run PowerShell command `kubectl apply -k deploy/k8s/overlays/staging`.
- [ ] **Step 2:** Wait for rollout: `kubectl -n erza-staging rollout status deployment/erza-api`.
- [ ] **Step 3:** Confirm 1/1 replicas Ready.

---
### Task 3: Verify daemon health via exec probe
**Files:**
- Exec: `kubectl exec -n erza-staging <pod> -- curl -sf http://127.0.0.1:4319/health`

**Interfaces:**
- Consumes: running pod name from Task 2
- Produces: JSON output `{"status":"ok","auth":true,...}`

**Steps:**
- [ ] **Step 1:** Identify the pod name: `kubectl -n erza-staging get pods`.
- [ ] **Step 2:** Run `kubectl exec -n erza-staging <pod> -- curl -sf http://127.0.0.1:4319/health`.
- [ ] **Step 3:** Validate output contains `"status":"ok"` and `"auth":true`.

---
**Completion criteria:** Secret exists, overlay applied, Deployment 1/1 ready, exec curl returns `"status":"ok"` and `"auth":true`.

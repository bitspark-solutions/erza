# Temporal dev stack + Go bridge worker (P12.4 spike)

Spike proving Option B from `docs/scale-out-plan.md` §6.1: a Go bridge worker owns `ChatWorkflow`, and its activity calls Erza's daemon API (`POST /run`) over loopback.

## Layout

```
deploy/temporal/
├── docker-compose.yml              # Temporal + PostgreSQL + Temporal UI + go-worker
├── temporal-config/development-sql.yaml
└── go-worker/
    ├── Dockerfile
    ├── go.mod
    ├── workflows/workflows.go      # ChatWorkflow (signals: UserMessage, Cancel; queries: Status, LastResult)
    ├── activities/activities.go    # RunTurn -> POST http://<daemon>/run
    ├── internal/config/config.go
    └── cmd/
        ├── worker/
        ├── start/
        ├── signal/
        └── query/
```

## Run

### 1. Start the Erza daemon on the host (loopback-only, 127.0.0.1:4319)

```powershell
$env:ERZA_DATA_DIR = "C:\Users\Mohsin\Projects\erza\erza-dev-data"
$env:ERZA_PROVIDER_NAME = "mock"
$env:ERZA_DAEMON_TOKEN = "dev-token"
.\target\release\erza.exe init --data-dir $env:ERZA_DATA_DIR
.\target\release\erza.exe session create --title "temporal spike"   # note the printed session id
.\target\release\erza.exe daemon
```

The daemon binds `127.0.0.1:4319` only. The Go worker container reaches it via
`host.docker.internal:4319` (Docker Desktop's host-gateway forwarding), configured
by `ERZA_API_URL` in `docker-compose.yml`. On Linux, `host.docker.internal` does
not forward to the host loopback, so you'd run the worker with `network_mode: host`
or reach the daemon through an equivalent host network setup.

### 2. Start Temporal + PostgreSQL + UI + worker

```powershell
cd deploy/temporal
docker compose up --build -d
```

Temporal UI: <http://localhost:8080>

If port 5432 is already taken by another local stack, override it:
`$env:TEMPORAL_POSTGRES_PORT = "5433"; docker compose up --build -d`

### 3. Start / signal / query ChatWorkflow

Workflow ID is `chat-{session_id}`.

```powershell
docker compose run --rm --entrypoint ./start go-worker --session <session-id>
docker compose run --rm --entrypoint ./signal go-worker --workflow-id chat-<session-id> --prompt "hi" --turn-seq 1 --signal UserMessage
docker compose run --rm --entrypoint ./query go-worker --workflow-id chat-<session-id> --query Status
docker compose run --rm --entrypoint ./query go-worker --workflow-id chat-<session-id> --query LastResult
```

Durability check: `docker compose restart go-worker`, then send another signal and
query again — the workflow and its previous turns are still intact in Temporal.

### 4. Stop

```powershell
docker compose down
docker compose down -v   # also removes Temporal Postgres data
```

# Temporal dev stack + Go bridge worker (P12.4 spike)

Spike proving Option B from `docs/scale-out-plan.md` §6.1: a Go bridge worker owns `ChatWorkflow`, and its activity calls Erza's daemon API (`POST /run`) over loopback.

## Layout

```
deploy/temporal/
├── docker-compose.yml              # Temporal + PostgreSQL + Temporal UI + go-worker
├── temporal-config/development-sql.yaml
└── go-worker/
    ├── Dockerfile                  # builds worker, start, signal, query binaries
    ├── go.mod
    ├── workflows/workflows.go      # ChatWorkflow (signals: UserMessage, Cancel; queries: Status, LastResult)
    ├── workflows/workflows_test.go # Temporal test-suite coverage (signal -> run -> query, idempotency, retry, continue-as-new)
    ├── activities/activities.go    # RunTurn -> POST http://<daemon>/run
    ├── activities/activities_test.go
    ├── internal/config/config.go
    └── cmd/
        ├── worker/
        ├── start/
        ├── signal/
        └── query/
```

## Test / build the worker

```powershell
cd deploy/temporal/go-worker
go test ./...
go build ./...
docker build -t erza-temporal-go-worker .
```

CI runs `gofmt`, `go vet`, `go test`, `go build`, and the Docker build in
`.github/workflows/ci.yml` (`go-worker` job).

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

`--signal` defaults to `UserMessage`; `--prompt` and `--turn-seq` (> 0) are
required for it. Cancel a workflow with:

```powershell
docker compose run --rm --entrypoint ./signal go-worker --workflow-id chat-<session-id> --signal Cancel --reason "done"
```

Durability check: `docker compose restart go-worker`, then send another signal and
query again — the workflow and its previous turns are still intact in Temporal.

### 4. Stop

```powershell
docker compose down
docker compose down -v   # also removes Temporal Postgres data
```

## Known limits of the P12.4 spike

- `RunTurn` sends `turn_seq` on every `POST /run`; the daemon treats an optional
  `turn_seq` as a turn idempotency key, so an activity retry after a crash
  mid-turn does not append a duplicate user message. Workflow-level duplicate
  or out-of-order `UserMessage` signals are also ignored.
- Event history is bounded with continue-as-new: after
  `ContinueAsNewAfterTurns` completed turns, `ChatWorkflow` continues as new
  with `session_id`, total turns, last turn sequence, last prompt, and last
  result carried in `ChatWorkflowInput`; the next run restores them so queries
  and duplicate-sequence checks still work.
- Docker networking caveat: the worker container reaches the host daemon via
  `host.docker.internal:4319` (Docker Desktop). On Linux `host.docker.internal`
  does not forward to host loopback; run the worker with `network_mode: host`
  or an equivalent host-network setup (see Run above).

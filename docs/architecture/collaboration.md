# Collaboration protocol (Phase 10, local-first)

Erza coordinates; Sana implements (later phases). The local-first pieces
(outbox events + dispatch transport, interaction planners) and the live
request send path to Sana/ClickUp/GitHub (`erza collab send`) are implemented.
Live activation now needs only endpoint/token resources (and `dry_run = false`);
no further code changes are required for the send transport itself.

## Outbox events (SQLite, ADR-0006 event seam)

Domain writes enqueue events in the same transaction (storage layer):

| Event | Emitted by | Payload (metadata only) |
|---|---|---|
| `session.created` | `create_session` | `title` |
| `memory.added` | `add_memory` | `memory_id`, `category` |
| `run.completed` | agent loop success | `session_id`, turns, tool calls, token usage |

Prompt/response content never enters event payloads.

Dispatch (`erza events dispatch`): `--file <path>` appends one JSON line per
event (local dry-run transport, marks `sent`); `--url <https>` validates the
endpoint (HTTPS, or HTTP on loopback only) and POSTs each event JSON with an
optional bearer token read from the env var named by `--token-env` (default
`ERZA_SANA_TOKEN`). Failures increment `attempts`, persist `last_error`
(truncated to 500 chars), and dead-letter (`failed`) at 5 tries; delivery is
at-least-once, so consumers must dedupe on event `id`.

## Task planners (`erza-core::collab`, `erza collab plan`)

Pure functions validate endpoints (HTTPS, or HTTP on loopback only) and
shape payloads — core stays network-free:

- `sana_handoff` → `erza.handoff.v1` envelope (title, summary, acceptance
  criteria, from/to). The live Sana contract is confirmed at deployment
  without changing the planner seam.
- `clickup_task` → `{name, description, status:"open"}` for a list endpoint.
- `github_issue` → `{title, body}` for an issues endpoint.

`erza collab plan <sana|clickup|github> <title> [--description ...]
[--criterion ...]` is always a dry-run preview: it prints the planned request
with `planned_not_sent: true` and sends nothing, regardless of `dry_run`.

## Live send (`erza collab send`)

`erza collab send <sana|clickup|github> <title> [--description ...]
[--criterion ...]` builds the same planner payload and POSTs it as JSON to the
configured endpoint:

- Refuses when `collab.dry_run = true` (the default) with an error telling the
  operator to set `dry_run = false` (or `ERZA_COLLAB_DRY_RUN=false`).
- Requires the token env var named by the kind's `*_token_env` config field
  (`sana_token_env` / `clickup_token_env` / `github_token_env`); a missing
  env var fails with an error naming the variable. Token values are never
  stored in config or printed.
- Sends `Authorization: Bearer <token>` with a 30s timeout and redirects
  disabled; only 2xx is success. Non-2xx errors include the status and a
  bounded (512-byte), token-redacted response snippet. Success prints a JSON
  summary with `sent: true`, method, url, and status (never the token or auth
  headers).

Config lives under `[collab]` in `config.toml`: endpoints + token *env-var
names* + `dry_run` (default true). Live activation needs only configured
endpoints and token env vars (resources), with `dry_run = false`. Outbox
dispatch (`erza events dispatch`) remains the separate transport for outbox
events.

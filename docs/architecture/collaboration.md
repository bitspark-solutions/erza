# Collaboration protocol (Phase 10, local-first)

Erza coordinates; Sana implements (later phases). Until VPS/endpoint access
exists, the integration is built and tested locally end-to-end — only the
live activation (resources) is parked.

## Outbox events (SQLite, ADR-0006 event seam)

Domain writes enqueue events in the same transaction (storage layer):

| Event | Emitted by | Payload (metadata only) |
|---|---|---|
| `session.created` | `create_session` | `title` |
| `memory.added` | `add_memory` | `memory_id`, `category` |
| `run.completed` | agent loop success | `session_id`, turns, tool calls, token usage |

Prompt/response content never enters event payloads.

Dispatch (`erza events dispatch`): `--file <path>` appends one JSON line per
event (local dry-run transport, marks `sent`); `--url <https>` POSTs each
event JSON with an optional bearer token read from the env var named by
`--token-env` (default `ERZA_SANA_TOKEN`). Failures increment `attempts`
and dead-letter (`failed`) at 5 tries; delivery is at-least-once, so
consumers must dedupe on event `id`.

## Task planners (`erza-core::collab`, `erza collab plan`)

Pure functions validate endpoints (HTTPS, or HTTP on loopback only) and
shape payloads — core stays network-free:

- `sana_handoff` → `erza.handoff.v1` envelope (title, summary, acceptance
  criteria, from/to). The live Sana contract is confirmed at deployment
  without changing the planner seam.
- `clickup_task` → `{name, description, status:"open"}` for a list endpoint.
- `github_issue` → `{title, body}` for an issues endpoint.

`erza collab plan <sana|clickup|github> <title> [--description ...]
[--criterion ...]` prints the planned request with `planned_not_sent: true`.
Config lives under `[collab]` in `config.toml`: endpoints + token *env-var
names* + `dry_run` (default true). Nothing is sent while endpoints/tokens
are unconfigured — by design, until resources exist.

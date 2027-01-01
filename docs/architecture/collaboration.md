# Collaboration protocol (Phase 10, local-first)

Erza coordinates; Sana implements (later phases). Only the local-first pieces
(outbox events + dispatch transport, interaction planners, CLI dry-run) are
implemented. The request send path to Sana/ClickUp/GitHub is not implemented
yet, so live activation needs code in addition to endpoints/tokens.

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
names* + `dry_run` (default true). `dry_run` and endpoints/tokens are only
validated/printed today; there is no live send path for these planner
payloads, even with `dry_run = false` and credentials set. Outbox dispatch
(`erza events dispatch`) is the only transport that actually sends events.

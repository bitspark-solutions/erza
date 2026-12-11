# Persistence

SQLite via bundled `rusqlite` (ADR-0002), one database per profile data dir
(`<data_dir>/erza.db`), WAL mode, foreign keys on, busy timeout 5s. Schema v1
is created idempotently on open (`PRAGMA user_version = 1`); migrations will
be additive and version-gated.

## Schema

| Table | Purpose |
|---|---|
| `profiles` | Agent profiles (`profile_id` PK) — storage is profile-namespaced from day one |
| `sessions` | id (uuid), profile FK, title, created/updated |
| `messages` | session FK (CASCADE), role, content, `tool_calls_json`, tool_call_id, name, per-session `seq` |
| `tool_calls` | call id PK, session FK, tool name, arguments JSON, result, is_error |
| `usage_records` | provider/model + prompt/completion/total tokens per completion |
| `memory_items` | profile FK, category, content, source session, timestamps; exact-duplicate content deduped |
| `memory_fts` | FTS5 virtual table over memory content (porter unicode61), when the bundled build provides it |

Indexes on `(session_id, seq)`, `(profile_id, updated_at)` for sessions and memory.

## Memory model

Conversation history (`messages`) and long-term memory (`memory_items`) are
separate concepts. Retrieval (`search_memory`) runs FTS5 MATCH (LIKE fallback)
and returns at most N hits; the prompt builder injects only those hits.
CLI: `erza memory add|list|search|delete`. No vector DB (spec §7.5); a future
semantic provider can sit behind the same `search_memory` seam.

## Isolation

Erza's data dir/DB is created by `erza init` and never shared with Sana.
Deleting a session cascades to its messages/tool calls/usage. `*.db*` files
are git-ignored and must never be committed.

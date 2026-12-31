# Phase 13: UI transcript view — short design doc

## Intent and why
Erza's local UI (`apps/erza-ui`) lists sessions and shows only the latest run reply. Phase 13 upgrades it into a usable conversation view that displays the persisted message transcript for the selected session.

## Goals
1. Selecting a session loads and displays its persisted transcript.
2. Messages render in sequence, with clear visual distinction among user, assistant, tool, and system roles.
3. Tool messages render readably; raw internal fields (`tool_call_id`) and tool-call arguments are not exposed unless the existing product/API already treats them as user-visible (the CLI `session show` command only surfaces tool names in this harness).
4. After sending a prompt, the transcript refreshes so new run messages appear.
5. Starting a new session clears the transcript; nothing is appended to the previously selected session.
6. Refreshing the session list preserves the selected session when it still exists.
7. Loading, empty, and error states are clear in the UI.
8. Network requests stay off the UI thread (existing worker-thread pattern).
9. Works offline at runtime with `ERZA_PROVIDER_NAME=mock`.

## Non-goals
- Live-provider connectivity, token rotation, CORS, browser portability.
- Streaming deltas in the UI (transcript reflects persisted history).

## Constraints
- Rust-only Cargo build via `eframe`/`egui` 0.34.3 (ADR-0010); no JS/TS/npm/Wasm.
- Daemon stays loopback-only; token auth unchanged.
- Smallest safe change: one new authenticated daemon route + UI rework.

## Approaches considered
1. **New daemon route `GET /sessions/{id}/messages`** — chosen. Reuses `Storage::load_messages`, adds a profile-scoped storage check (`session_in_profile`) because `session_exists` filters only by id, not by profile. Response is deliberately small: role, content, producing tool name, tool-call names (no arguments, no ids).
2. Server-side HTML / browser UI — rejected: breaks ADR-0010 and loopback/CORS model.
3. Full `Message` JSON (with `tool_call_id`, raw arguments) — rejected: exposes internal fields; API kept small/stable.

## The change
- `crates/erza-storage/src/sessions.rs`: add `session_in_profile(profile_id, session_id)` + unit test for profile isolation.
- `apps/erza-cli/src/main.rs`: add `GET /sessions/{id}/messages` route, authenticated like other routes, returning `{ "messages": [...] }`; unknown session → 404; wrong profile → 404.
- `apps/erza-ui/src/main.rs`: replace `last_reply` with `transcript: Vec<MessageItem>` plus loading/error/session-scoping state; worker thread handles `Command::LoadMessages`; render pane handles loading / empty / error / messages states; new session clears transcript; session selection requests transcript via off-UI-thread worker.
- `apps/erza-cli/tests/daemon.rs`: e2e coverage for `/sessions/{id}/messages`: 401 without token, 200 with user→assistant ordering, 404 unknown session.
- Design doc: this file.

## Calls I made
- Response excludes `tool_call_id` and `arguments` (internal-only; not user-visible per CLI `session show` treatment of tool names only).
- Tool messages show `tool <name>:` header + result content; assistant tool-request messages show `[tool call] <names>`.
- Assistant messages with `content` missing but `tool_calls` present render their tool-call names only, never raw arguments.
- Session isolation: verified via `session_in_profile`; run path `/run` is left unchanged (out of scope per constraints).
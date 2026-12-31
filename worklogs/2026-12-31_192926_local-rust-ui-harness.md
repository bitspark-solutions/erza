2026-12-31 19:29:26_UTC_local_rust_ui_harness

## What was done

- Researched Dioxus first, then Leptos, Yew, egui/eframe, Iced, and Slint; recorded the official documentation/version snapshot and the selection rationale in `docs/decisions/0010-rust-ui-framework.md`.
- Added `apps/erza-ui`, a native `eframe`/`egui` session console. It reads `ERZA_DAEMON_TOKEN`, defaults to `http://127.0.0.1:4319`, lists sessions, creates/continues sessions with `POST /run`, and does network work off the UI thread.
- Added Windows run instructions in `apps/erza-ui/README.md` and the Phase 13 row in `docs/roadmap.md`.

## Findings

- The daemon's session metadata uses integer Unix timestamps and message counts; the UI response model matches those types.
- Using the native desktop target avoids browser-origin issues and does not require a Wasm target, npm, Node.js, or a JavaScript bundler. After Rust crates were fetched once, workspace checks and release builds completed in Cargo offline mode.

Verification evidence from the local temporary profile with `ERZA_PROVIDER_NAME=mock`:

```text
GET /health: status=ok, auth=true, sessions=0
POST /run: final_text="echo: Show a short offline UI harness smoke response.", turns_used=1, usage.total_tokens=15
GET /sessions: one session, message_count=2, title="Show a short offline UI harness smoke response."
UI process: MainWindowTitle="Erza Local Console", Responding=True
```

Checks passed:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --offline -- -D warnings`
- `cargo test --workspace --offline`
- `cargo build --release -p erza-cli --offline`
- `cargo build --release -p erza-ui --offline`

## Next steps

- Push the completed Phase 13 UI harness and ADR-0010 to `origin/main`.
- If Erza later needs a browser UI, add same-origin static serving to the daemon without changing its loopback bind or token checks, then reassess browser frameworks.

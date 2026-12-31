# ADR-0010: Rust UI framework for Erza's local console

Status: Accepted (2026-12-31)

## Context

Erza needs a small Windows-first UI harness for its existing loopback daemon.
The daemon listens on `127.0.0.1:4319`; `GET /sessions` and `POST /run` use
the `x-erza-token` header. No app UI currently consumes those routes. The
harness must use a Rust-only Cargo build, work without network access at
runtime, and remain part of the workspace CI checks. A browser page on a
different origin cannot call the daemon under its current loopback/CORS
setup; enabling that later would require same-origin static serving from the
daemon.

## Research snapshot

Official framework documentation and release pages reviewed on 2026-12-31:

| Framework | Official version/docs snapshot | Build and platform notes for this harness |
|---|---|---|
| Dioxus | 0.7 docs | Rust framework spanning web, desktop, and mobile. Desktop runs Rust natively inside the system WebView and its documented setup centers on the Rust `dx` CLI. Windows depends on WebView2. No Node toolchain is required, but this app does not need a web renderer or the extra CLI/WebView layer. |
| Leptos | 0.8.x current book; CSR setup | Rust UI with CSR/Wasm or Rust SSR. The official CSR path requires `wasm32-unknown-unknown` and recommends Trunk, so it adds a Wasm packaging path for a local-only UI. |
| Yew | 0.21 docs | Rust browser framework. The official getting-started path uses the Wasm target and recommends Trunk, adding browser packaging and origin concerns. |
| egui / eframe | 0.34.3 release | Pure-Rust immediate-mode UI. `eframe` supports native Windows and web; this app uses only the native renderer and Cargo build. No WebView, JS/TS, npm, or Wasm target is needed. |
| Iced | 0.14.0 release and API docs | Rust cross-platform GUI with native and web targets. A native build is viable, but eframe's compact immediate-mode API is a better fit for this small session list and prompt form. |
| Slint | 1.19 docs/release | Rust desktop and Wasm support with a declarative UI language. Native is viable, but introduces a separate UI language and compiler/build integration that this small harness does not need. |

The version labels above are the stable versions visible in the official
documentation/release material reviewed that day; they are research anchors,
not a promise that each project has no newer patch release. The workspace
pins `eframe` to the reviewed `0.34.3` line and records the resolved graph in
`Cargo.lock`.

Sources: [Dioxus 0.7 getting started](https://dioxuslabs.com/learn/0.7/getting_started/),
[Dioxus desktop guide](https://dioxuslabs.com/learn/0.7/guides/platforms/desktop/),
[Leptos CSR setup](https://book.leptos.dev/getting_started/) and
[Leptos releases](https://github.com/leptos-rs/leptos/releases),
[Yew getting started](https://yew.rs/docs/getting-started/introduction),
[egui releases](https://github.com/emilk/egui/releases),
[Iced 0.14 release](https://github.com/iced-rs/iced/releases) and
[Iced API docs](https://docs.iced.rs/), and
[Slint docs](https://docs.slint.dev/latest/docs/slint/guide/platforms/).

## Visual direction (2027-01-01)

Before implementing the console theme, current AI chat UI directions were
reviewed from official sites and demos: chatcn themes, the AI-Native UI style,
Quartz/Glaze design systems, and the Lumen ambient-aurora dark template. A
search for "Ivanto themes" returned no UI theme library (only the ivanto
public-transport app), so it was not used. The console adopts the dark
ambient-aurora direction: charcoal canvas, violet-to-pink accent, restrained
teal secondary, subtle aurora glow, rounded cards, and a document-style
assistant transcript. The native window is borderless with a custom title bar,
top-right window controls, a painted 1px border, and edge/corner resize
handles.

## Decision

Use `eframe`/`egui` for `apps/erza-ui`, as a native Windows desktop console.
It keeps the complete UI implementation in Rust and builds through Cargo with
the workspace toolchain. The executable talks directly to the daemon's
existing loopback API, so this decision does not require changing daemon
routes, bind validation, or token authentication. The UI shows the session
list and supports sending a prompt to create or continue a session.

The app reads `ERZA_DAEMON_URL` (default `http://127.0.0.1:4319`) and
`ERZA_DAEMON_TOKEN` (no embedded token default). HTTP work runs on a worker
thread so slow daemon calls do not block the window. The default provider
remains the daemon's existing mock configuration for offline development.

`erza-ui` is also an environment-aware launcher. Before initializing eframe it
checks for a usable desktop session (headless Linux lacks `DISPLAY`/
`WAYLAND_DISPLAY`; Windows service sessions are non-interactive; unsupported
OSes are rejected); if no window can run, or if eframe fails to start, it
prints the reason and executes the sibling `erza` CLI (or `erza` on `PATH`)
with the same arguments. That keeps the CLI and loopback daemon API available
in terminal-only and server environments. `ERZA_UI_FORCE_CLI`/`ERZA_UI_FORCE_UI`
can override the check.

## Consequences

- `apps/erza-ui` is a Windows desktop console, checked by a Windows CI job;
  Linux CI jobs and the VPS Docker image exclude it (`--exclude erza-ui` /
  `cargo build -p erza-cli`). No JS/TS toolchain, npm, web bundler, Wasm
  target, or browser static-file serving is introduced.
- First-time Cargo builds need the Rust crates available in the Cargo cache
  or a reachable registry. After dependency fetch, the app builds and runs
  offline with `cargo --offline`; CI can reuse its Rust dependency cache.
- A native app can reach loopback directly, but it is not browser-portable.
  If a browser UI is later required, add same-origin static serving to the
  daemon while retaining loopback-only binding and token checks, then
  reassess Dioxus/Leptos/Yew.
- UI history is limited to the daemon's current API: this harness displays
  the latest run result and session metadata, not the full persisted message
  transcript. The transcript endpoint (`GET /sessions/{id}/messages`) and
  `session_in_profile(profile_id, session_id)` are now shipped (commit 32964b3);
  previously recorded only as follow‑up work if the product UI needs it.
- `ui/` remains the standalone animation placeholder; the actual daemon
  console lives in `apps/erza-ui`.

# Erza UI

Native Rust desktop console for the local Erza daemon. It lists sessions,
can create or continue a session by sending a prompt to `POST /run`, and
shows the selected session's transcript via `GET /sessions/{id}/messages`.
It ships with the Aurora theme and custom window chrome; browser delivery
remains a future ADR-0010 decision.

`erza-ui` is a Windows desktop app for the local profile. It is not part of
the Linux VPS deployment: the `Dockerfile` builds only `erza-cli`, and the
runtime image contains only the `erza` daemon binary.

When launched without a usable desktop session (for example a headless Linux
terminal, a Windows service session, or an unsupported OS), `erza-ui` does
not initialize the window; it prints why and delegates to the sibling `erza`
CLI (or `erza` on `PATH`) with the same arguments. The CLI keeps the daemon
API available (for example `erza daemon`), and its other subcommands work
normally. Set `ERZA_UI_FORCE_CLI=1` to force this handoff or
`ERZA_UI_FORCE_UI=1` to force an attempt at the desktop window.

## Run locally

Initialize an Erza profile once if this machine does not have one yet:

```powershell
$env:ERZA_DATA_DIR = "$env:LOCALAPPDATA\erza"
$env:ERZA_PROVIDER_NAME = "mock"
cargo run -p erza-cli -- init
```

Start the daemon in one PowerShell window:

```powershell
$env:ERZA_PROVIDER_NAME = "mock"
$env:ERZA_DAEMON_TOKEN = "dev-token"
cargo run -p erza-cli -- daemon
```

Start the UI in another window:

```powershell
$env:ERZA_DAEMON_TOKEN = "dev-token"
cargo run -p erza-ui
```

The UI defaults to `http://127.0.0.1:4319`. Set `ERZA_DAEMON_URL` to use a
different loopback port. `ERZA_DAEMON_TOKEN` is read from the environment and
is never stored in the app or displayed. Calls run on a worker thread, and
the session list refreshes every ten seconds.

The native window is borderless with custom chrome: drag the top bar to move
it, double-click the bar to maximize/restore, use the top-right controls for
minimize/maximize/close, and resize from the window edges.

After Cargo has fetched dependencies, both the build and runtime work without
an internet connection. The mock provider lets the daemon respond offline.

## Tests

Unit tests cover the non-GUI helpers in `src/main.rs` (daemon URL and endpoint
construction, JSON request/response handling, transcript and age formatting,
status styling, and CLI fallback resolution/argument forwarding). They need no
window or display and drive no browser:

```powershell
cargo test -p erza-ui --offline
```

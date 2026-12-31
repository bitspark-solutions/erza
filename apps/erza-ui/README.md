# Erza UI

Native Rust desktop console for the local Erza daemon. It lists sessions and
can create or continue a session by sending a prompt to `POST /run`.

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

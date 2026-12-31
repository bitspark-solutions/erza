2027-01-01 04:18:06_UTC_ui headless fallback and Linux UI exclusion
# Worklog: Environment-aware UI fallback and Linux/VPS UI exclusion

## What was done

- Added a runtime launch gate to `apps/erza-ui/src/main.rs`: before
  initializing eframe, it checks for a usable desktop session and falls back to
  the sibling `erza` CLI (or `erza` on `PATH`) with the same arguments.
- Fallback predicates:
  - `ERZA_UI_FORCE_CLI=1` forces CLI handoff; `ERZA_UI_FORCE_UI=1` forces a
    window attempt.
  - Linux: headless when both `DISPLAY` and `WAYLAND_DISPLAY` are unset.
  - Windows: non-interactive when `SESSIONNAME=Services`.
  - Unsupported operating systems are blocked.
  - Any eframe startup error also falls back to the CLI.
- Updated Linux CI (`check`) to exclude `erza-ui` from clippy/test/release
  builds and added a Windows `ui` job for `erza-ui` clippy/test/release.
- Added an image smoke assertion that `/usr/local/bin/erza-ui` does not exist;
  added a Dockerfile comment that only `erza-cli` is built for the runtime image.
- Updated `apps/erza-ui/README.md` and ADR-0010 to document the VPS/Linux
  exclusion and the headless CLI handoff.

## Findings

- On a headless host, `erza-ui` now exits into the CLI instead of attempting a
  graphical window: verified locally with `ERZA_UI_FORCE_CLI=1` (`erza-ui
  --version` prints the CLI version and exits 0; `--help` prints CLI help;
  `config show` runs the CLI config command).
- The fallback searches the sibling binary names `erza.exe`/`erza` next to
  `erza-ui`, then the CLI name on `PATH`; `ERZA_UI_CLI` can override the path.
- The Docker runtime image only copies `/build/target/release/erza`, so no UI
  binary or GUI stack is shipped to the Linux VPS.

## Next steps

- If the UI later grows a dedicated installer/launcher, keep the same
  display-availability gate and CLI/daemon handoff.
- Ensure the Windows CI runner has the expected UI build prerequisites if
  `erza-ui` dependencies change.

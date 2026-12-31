2027-01-01 04:11:20_UTC_ui aurora theme and custom window chrome
# Worklog: Aurora UI theme and borderless custom window chrome

## What was done

- Researched current AI chat UI directions (Lumen ambient-aurora dark theme,
  chatcn themes, AI-Native UI, Quartz/Glaze) and recorded the comparison in
  ADR-0010. "Ivanto" search returned only the ivanto public-transport app, not
  a UI theme library, so the Lumen-style dark violet/teal direction was used.
- Reworked `apps/erza-ui/src/main.rs` around a dark "Aurora" palette: branded
  top bar and status pill, scrollable session cards with search/filter and
  relative timestamps, loading skeleton, empty/error transcript states,
  message bubbles, assistant avatars, tool-call chips, welcome prompt chips,
  and a rounded composer with a send button.
- Replaced the default OS window frame: the viewport is created with
  `with_decorations(false)`; a custom 1px window border is painted inside the
  content, the top bar is draggable (`ViewportCommand::StartDrag`), double-click
  toggles maximize, custom minimize/maximize/close controls issue viewport
  commands, and edge/corner resize handles issue `ViewportCommand::BeginResize`.
- Kept the worker-thread HTTP model, loopback-only daemon, token auth, session
  transcript loading, and offline `mock` provider behavior unchanged.
- Documented the borderless custom chrome in `apps/erza-ui/README.md`.

## Findings

- `egui` 0.34's `Panel::show_inside` and `global_style_mut`/`content_rect`
  APIs replace the deprecated top-level panel/show paths; the new chrome uses
  those directly.
- The earlier session cards were not painting their backgrounds because the
  `Frame::begin` placeholder shape was only painted on hover; painting the
  frame unconditionally fixed the card surfaces.
- Windows DPI-aware capture coordinates differ from the virtualized coordinates
  of non-DPI-aware processes; UI verification screenshots were captured after
  calling `SetProcessDPIAware`.

## Next steps

- Manually verify drag/maximize/close and edge-resize behavior on the target
  Windows desktop if further chrome polish is needed.
- Consider adding a small UI label or tooltip for the local daemon URL if
  remote-profile switching is added later.

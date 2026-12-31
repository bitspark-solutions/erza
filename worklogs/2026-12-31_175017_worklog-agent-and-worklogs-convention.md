2026-12-31 17:50:17_UTC_worklog agent and worklogs convention
# Worklog: agent.md and worklogs convention

## What was done

- Confirmed there was no `worklogs/` folder, no work-log entry
  convention, and no agent instructions file in this repository
  (searched repo and the connected Notion workspace).
- Found the convention in sibling projects and their Notion
  mirrors: `fna-pilot` and `verdant-key` keep a local
  `worklogs/` folder with a `README.md` format spec, entry
  files named `YYYY-MM-DD_<HHMMSS>_<slug>.md`, each starting
  with a header line `YYYY-MM-DD HH:MM:SS_UTC_<small title>`
  followed by `## What was done`, `## Findings`,
  `## Next steps`; agent instructions live in `agent.md` at
  the repo root.
- Created `agent.md` at the repo root (project overview, build
  commands, code conventions, and the work-log/plan rules).
- Created `worklogs/README.md` (format spec) and this entry.

## Findings

- Windows forbids colons in filenames, so the user's stated
  "YYYY-MM-DD HH:MM:SS <title>.md" is not creatable here; the
  workspace convention uses `YYYY-MM-DD_<HHMMSS>_<slug>.md`
  for file names and the `..._UTC_...` header line instead.
- The web research identified `AGENTS.md` as the open standard
  for agent instructions, but the workspace convention uses
  `agent.md`; this repo now follows the workspace convention.

## Next steps

- Append future work entries to `worklogs/` (see
  `worklogs/README.md`).
- Consider a `.plan/` entry if a plan supersedes `.plan/`
  work.

# Worklogs (project convention)

This folder records the work done on this project as Markdown files. It is the
project's machine-readable work log; the human-oriented summaries live in
`.plan/` and `.progress/` (when present).

## File naming

Each entry is one Markdown file named:

```
YYYY-MM-DD_<HHMMSS>_<slug>.md
```

The time in the file name is `HHMMSS` (UTC, same as the header line), so
files sort in chronological order.

Example: `2026-12-31_175017_worklog-p12-1-dev-loop.md`

## Header line (required first line)

Every log file MUST start with exactly one header line of the form:

```
YYYY-MM-DD HH:MM:SS_UTC_<small title>
```

Example: `2026-12-31 17:50:17_UTC_worklog p12.1 dev loop`

The timestamp is the time the entry was written (UTC). The title is a short,
lowercase-ish, underscore-free-of-punctuation description of the entry.

## Entry body

After the header line, the file contains Markdown. Recommended sections:

- `## What was done` - what was created, changed, or discovered.
- `## Findings` - non-obvious facts learned (quirks, blockers, dead-ends).
- `## Next steps` - what should happen next (link to `.plan/` if there is a plan).

Keep entries factual; reference artifacts (files, captures, chat evidence)
instead of pasting large dumps.

## Rules for agents

1. When a piece of work is finished, append a NEW file here. Never rewrite an
   existing entry (append-only history).
2. If a plan supersedes `.plan/` work, write the plan in `.plan/` using the
   existing `YYYY-MM-DD_<name>.md` convention.
3. The same work is mirrored in the plan documents; this folder is the per-entry log.

## Notion mirror

A private draft page on the connected Notion MCP workspace mirrors these
files (e.g. "FNA Pilot — Worklogs":
https://app.notion.com/p/442e76c53fd3810cb858fe206fb331e3?pvs=204).

The local `worklogs/` folder remains the source of truth; future entries
should also be appended to the Notion page.

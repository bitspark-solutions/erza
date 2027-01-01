2027-01-01 06:16:46_UTC_worklog notion child pages

## What was done

- Corrected the "Erza - Worklogs" Notion page: removed the "Local
  files" bullet list and the ad-hoc text entries that duplicated
  worklog content.
- The page now contains one child page per file in `worklogs/`
  (README.md and each entry), titled with the file name, with
  the file content as the page content.
- Created child pages for the worklog files that had none:
  align-phase12-technology-plan, local-rust-ui-harness,
  p12-3-postgres-storage, p12-3-review-fixes, p12-2-vps-apply,
  p12-4-spike, phase13-ui-transcript, ui-aurora-custom-chrome,
  ui-headless-fallback, truth-up-p12-2-p12-4-verification, and
  parallel-completion-phase3-7-10-p12.
- Updated `agent.md` and `worklogs/README.md` to specify the
  mirroring rule: for each file in `worklogs/`, create one child
  page under the "Erza - Worklogs" page, titled with the file
  name, with the file content as the page content.

## Findings

- Windows forbids colons in filenames, so the worklog file
  naming uses underscores; the Notion child page titles use
  the file name as-is.
- The ad-hoc text entries on the parent page were redundant
  with the child pages; they were removed.
- The child page for the agent-and-worklogs convention entry
  had a typo in its title (`workstats`); it was corrected to
  match the repo file name.

## Next steps

- Future worklog entries should be mirrored by creating a
  child page under the "Erza - Worklogs" page, titled with
  the entry file name.

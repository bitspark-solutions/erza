2027-01-02 06:43:34_UTC_phase 7 review fixes

## What was done

- Fresh code review of the Phase 7 diff (`1fd517c..9bcd541`) found four
  Important issues; fixed all four with RED→GREEN tests:
  - `ApprovalQueue` pending leak on cancelled futures: added a `Drop` guard
    that removes the pending entry on every exit path (including abort/drop),
    with `queue_dropping_pending_request_removes_entry`.
  - Shutdown enqueue race: `ApprovalQueue::deny_all()` now sets a closed flag;
    `request()` returns `Denied` immediately if closed (including a re-check
    after insert), with `queue_deny_all_closes_queue_for_new_requests`.
  - bwrap relative/symlinked workspace breakage: `command_invocation()` now
    canonicalizes the workspace before building the bwrap argv (matching the
    canonical `--chdir`), with Linux-only relative + symlink workspace test.
  - Auth-before-body parsing: added `require_auth` middleware for every
    non-`/health` route and removed per-handler auth checks; unauthorized
    malformed `POST /approvals/{id}` and `POST /run` now return 401 instead of
    415/400 (asserted in the daemon approval e2e test).
- Re-ran verification after fixes:
  - `cargo fmt --all -- --check` clean.
  - `cargo clippy --workspace --all-targets --offline -- -D warnings` clean.
  - `cargo test --workspace --offline` all green (`TEST_EXIT=0`): CLI unit 15
    (was 13), all other suites unchanged/passing.
  - `cargo build --release -p erza-cli -p erza-ui --offline` succeeded.

## Findings

- Reviewer found no Critical issues. Four Minor items were logged as deferred
  (not changed): skipped real-bwrap Linux integration test; absent-`audit_log`
  migration test; `base_tool_context` fallback for unvalidated config; and
  `AuditQuery.limit` clamping for 0/extreme values.
- The Linux-only canonical workspace test compiles/runs on Linux CI but is not
  compiled on the Windows host; `command_invocation` compiles cross-platform.

## Next steps

- Same remaining phases as the prior worklog: Phase 11 (owner/trigger-scoped)
  and Phase 12 P12.2–P12.9. Deferred review minors can be picked up if
  prioritized.
- Notion mirror: create child page under "Erza - Worklogs" for this file.

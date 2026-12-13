# Scheduler (Phase 11)

Interval jobs persisted in SQLite (`scheduled_jobs`), executed by the daemon:

```bash
erza schedule add nightly-review "Summarise today's sessions and open a follow-up task" --every-secs 86400
erza schedule list
erza schedule delete <id>
```

- `erza daemon` spawns a tick task (every 5s): due, enabled jobs run through
  the normal agent loop in dedicated `scheduled:<name>` sessions (same tool
  permissions, approvals, caps, and outbox events as interactive runs), then
  `next_run_at = last_run_at + every_secs`.
- Minimum interval is 1s (dev/testing); production jobs use realistic
  intervals. The tick task is detached — a job interrupted by daemon
  shutdown stays due and runs after the next start.
- Cron expressions are intentionally out of scope for this v1: interval
  semantics cover coordinator heartbeats/reviews, and a 5-field cron parser
  can be added behind the same `scheduled_jobs` table when a real schedule
  needs wall-clock alignment. MCP/plugins/subagents/browser remain
  trigger-based seams per ADR-0006.

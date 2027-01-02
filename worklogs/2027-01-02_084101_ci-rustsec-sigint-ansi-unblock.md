2027-01-02 08:41:01_UTC_Unblock CI: libsqlite3-sys CVE, ANSI log assertion, and idle chat SIGINT hang

## What was done
- Bumped workspace rusqlite 0.32 -> 0.41 (resolved rusqlite 0.41.1, libsqlite3-sys 0.39.1 bundling SQLite 3.54.1) to clear RUSTSEC-2026-0459 (CVE-2026-119375).
- init_tracing now sets .with_ansi(std::io::stderr().is_terminal()) so redirected daemon stderr logs emit plain method=GET tokens without ANSI escapes.
- Replaced #[tokio::main] with explicit multi-thread runtime + shutdown_timeout(500ms) so idle erza chat SIGINT exits cleanly instead of hanging on uninterruptible tokio::io::stdin() blocking reader threads.
- Added worklog (repo convention); mirrored summary to Erza — Worklogs Notion page.

## Findings
- The access-log test failure was not a missing log: tracing wrote ^[[3mmethod^[[0m^[[2m=^[[0mGET escapes around field names and '=', so log.contains("method=GET") failed while the stripped console view looked normal (proven RED via cat -v, GREEN after fix).
- The idle SIGINT e2e failure was previously masked because cargo test stops at the first failing test binary (daemon) before running e2e.
- Exporting POSTGRES_URL during cargo test --workspace switches CLI tests to a shared Postgres DB and causes cross-test event theft in collab tests — CI only scopes POSTGRES_URL to the Postgres integration test step.

## Verification
- KIRI rust:1-bookworm gates all green: cargo fmt --all -- --check, cargo clippy --workspace --exclude erza-ui --all-targets -- -D warnings, cargo test --workspace --exclude erza-ui (0 failed), and POSTGRES_URL-scoped postgres integration tests (16/16 passed).

## Next steps
- Confirm GitHub Actions audit, check, image, and deploy jobs pass on main and that the VPS erza container redeploys healthy via kiri.

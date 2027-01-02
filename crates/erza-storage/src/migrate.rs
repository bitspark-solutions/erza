//! Explicit SQLite → PostgreSQL migration (P12.3). The source database is
//! assumed quiescent. Preflight refuses duplicate memory content and message
//! `(session_id, seq)` pairs (Postgres has unique constraints SQLite never
//! enforced) and foreign-key orphans before anything is written. Copies
//! preserve primary keys, message `seq` and timestamps, use bare
//! `ON CONFLICT DO NOTHING`, never modify the source, and verify per-table
//! counts after commit.

use crate::db::{Result, StorageError};
use crate::postgres::{connect_client, ensure_schema};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableMigration {
    pub table: &'static str,
    pub source: i64,
    pub inserted: u64,
    pub target: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub tables: Vec<TableMigration>,
}

fn sqlite_err(e: rusqlite::Error) -> StorageError {
    StorageError::Rusqlite(e.to_string())
}

fn pg_err(e: postgres::Error) -> StorageError {
    StorageError::Postgres(e.to_string())
}

fn sqlite_count(conn: &Connection, sql: &str) -> Result<i64> {
    conn.query_row(sql, [], |r| r.get(0)).map_err(sqlite_err)
}

fn sqlite_table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let count = sqlite_count(
        conn,
        &format!("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{table}'"),
    )?;
    Ok(count > 0)
}

fn run_preflight(conn: &Connection) -> Result<()> {
    let mut issues: Vec<String> = Vec::new();
    let duplicates = sqlite_count(
        conn,
        "SELECT COUNT(*) FROM (
             SELECT profile_id, content FROM memory_items
             GROUP BY profile_id, content HAVING COUNT(*) > 1
         )",
    )?;
    if duplicates > 0 {
        issues.push(format!(
            "duplicate memory_items (profile_id, content) groups: {duplicates}"
        ));
    }
    let msg_duplicates = sqlite_count(
        conn,
        "SELECT COUNT(*) FROM (
             SELECT session_id, seq FROM messages
             GROUP BY session_id, seq HAVING COUNT(*) > 1
         )",
    )?;
    if msg_duplicates > 0 {
        issues.push(format!(
            "duplicate messages (session_id, seq) groups: {msg_duplicates}"
        ));
    }
    let orphan_checks = [
        (
            "sessions -> profiles",
            "SELECT COUNT(*) FROM sessions s
             LEFT JOIN profiles p ON p.profile_id = s.profile_id
             WHERE p.profile_id IS NULL",
        ),
        (
            "messages -> sessions",
            "SELECT COUNT(*) FROM messages m
             LEFT JOIN sessions s ON s.id = m.session_id
             WHERE s.id IS NULL",
        ),
        (
            "tool_calls -> sessions",
            "SELECT COUNT(*) FROM tool_calls t
             LEFT JOIN sessions s ON s.id = t.session_id
             WHERE s.id IS NULL",
        ),
        (
            "usage_records -> sessions",
            "SELECT COUNT(*) FROM usage_records u
             LEFT JOIN sessions s ON s.id = u.session_id
             WHERE u.session_id IS NOT NULL AND s.id IS NULL",
        ),
        (
            "memory_items -> profiles",
            "SELECT COUNT(*) FROM memory_items m
             LEFT JOIN profiles p ON p.profile_id = m.profile_id
             WHERE p.profile_id IS NULL",
        ),
    ];
    for (label, sql) in orphan_checks {
        let count = sqlite_count(conn, sql)?;
        if count > 0 {
            issues.push(format!("orphan {label}: {count}"));
        }
    }
    // run_turns is new in schema v2; older SQLite sources may not have it.
    if sqlite_table_exists(conn, "run_turns")? {
        let count = sqlite_count(
            conn,
            "SELECT COUNT(*) FROM run_turns r
             LEFT JOIN sessions s ON s.id = r.session_id
             WHERE s.id IS NULL",
        )?;
        if count > 0 {
            issues.push(format!("orphan run_turns -> sessions: {count}"));
        }
    }
    if !issues.is_empty() {
        return Err(StorageError::InvalidInput(format!(
            "migration preflight failed: {}",
            issues.join("; ")
        )));
    }
    Ok(())
}

fn copy_profiles(conn: &Connection, tx: &mut postgres::Transaction<'_>) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare("SELECT profile_id, name, created_at FROM profiles")
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (profile_id, name, created_at) in &rows {
        inserted += tx
            .execute(
                "INSERT INTO profiles (profile_id, name, created_at) VALUES ($1, $2, $3)
                 ON CONFLICT DO NOTHING",
                &[profile_id, name, created_at],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "profiles",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_sessions(conn: &Connection, tx: &mut postgres::Transaction<'_>) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare("SELECT id, profile_id, title, created_at, updated_at FROM sessions")
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (id, profile_id, title, created_at, updated_at) in &rows {
        inserted += tx
            .execute(
                "INSERT INTO sessions (id, profile_id, title, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT DO NOTHING",
                &[id, profile_id, title, created_at, updated_at],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "sessions",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_run_turns(conn: &Connection, tx: &mut postgres::Transaction<'_>) -> Result<TableMigration> {
    if !sqlite_table_exists(conn, "run_turns")? {
        return Ok(TableMigration {
            table: "run_turns",
            source: 0,
            inserted: 0,
            target: 0,
        });
    }
    let mut stmt = conn
        .prepare(
            "SELECT session_id, turn_seq, status, result_json, claimed_at, completed_at
             FROM run_turns",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (session_id, turn_seq, status, result_json, claimed_at, completed_at) in &rows {
        inserted += tx
            .execute(
                "INSERT INTO run_turns (session_id, turn_seq, status, result_json, claimed_at, completed_at)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT DO NOTHING",
                &[
                    session_id,
                    turn_seq,
                    status,
                    result_json,
                    claimed_at,
                    completed_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "run_turns",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_messages(conn: &Connection, tx: &mut postgres::Transaction<'_>) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, role, content, tool_calls_json, tool_call_id, name, seq, created_at
             FROM messages",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (id, session_id, role, content, tc_json, tool_call_id, name, seq, created_at) in &rows {
        inserted += tx
            .execute(
                "INSERT INTO messages (id, session_id, role, content, tool_calls_json, tool_call_id, name, seq, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 ON CONFLICT DO NOTHING",
                &[
                    id,
                    session_id,
                    role,
                    content,
                    tc_json,
                    tool_call_id,
                    name,
                    seq,
                    created_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "messages",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_tool_calls(
    conn: &Connection,
    tx: &mut postgres::Transaction<'_>,
) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, tool_name, arguments_json, result_content, is_error, created_at
             FROM tool_calls",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (id, session_id, tool_name, arguments_json, result_content, is_error, created_at) in &rows {
        let is_error = *is_error != 0;
        inserted += tx
            .execute(
                "INSERT INTO tool_calls (id, session_id, tool_name, arguments_json, result_content, is_error, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT DO NOTHING",
                &[
                    id,
                    session_id,
                    tool_name,
                    arguments_json,
                    result_content,
                    &is_error,
                    created_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "tool_calls",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_usage_records(
    conn: &Connection,
    tx: &mut postgres::Transaction<'_>,
) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, provider, model, prompt_tokens, completion_tokens, total_tokens, created_at
             FROM usage_records",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (
        id,
        session_id,
        provider,
        model,
        prompt_tokens,
        completion_tokens,
        total_tokens,
        created_at,
    ) in &rows
    {
        inserted += tx
            .execute(
                "INSERT INTO usage_records (id, session_id, provider, model, prompt_tokens, completion_tokens, total_tokens, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT DO NOTHING",
                &[
                    id,
                    session_id,
                    provider,
                    model,
                    prompt_tokens,
                    completion_tokens,
                    total_tokens,
                    created_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "usage_records",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_memory_items(
    conn: &Connection,
    tx: &mut postgres::Transaction<'_>,
) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare(
            "SELECT id, profile_id, category, content, source_session_id, created_at, updated_at
             FROM memory_items",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (id, profile_id, category, content, source_session_id, created_at, updated_at) in &rows {
        inserted += tx
            .execute(
                "INSERT INTO memory_items (id, profile_id, category, content, source_session_id, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT DO NOTHING",
                &[
                    id,
                    profile_id,
                    category,
                    content,
                    source_session_id,
                    created_at,
                    updated_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "memory_items",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_outbox_events(
    conn: &Connection,
    tx: &mut postgres::Transaction<'_>,
) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare(
            "SELECT id, event_type, profile_id, session_id, payload_json, status, attempts, last_error, created_at, sent_at
             FROM outbox_events",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, Option<i64>>(9)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (
        id,
        event_type,
        profile_id,
        session_id,
        payload_json,
        status,
        attempts,
        last_error,
        created_at,
        sent_at,
    ) in &rows
    {
        inserted += tx
            .execute(
                "INSERT INTO outbox_events (id, event_type, profile_id, session_id, payload_json, status, attempts, last_error, created_at, sent_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 ON CONFLICT DO NOTHING",
                &[
                    id,
                    event_type,
                    profile_id,
                    session_id,
                    payload_json,
                    status,
                    attempts,
                    last_error,
                    created_at,
                    sent_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "outbox_events",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_scheduled_jobs(
    conn: &Connection,
    tx: &mut postgres::Transaction<'_>,
) -> Result<TableMigration> {
    let mut stmt = conn
        .prepare(
            "SELECT id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at
             FROM scheduled_jobs",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at) in
        &rows
    {
        let enabled = *enabled != 0;
        inserted += tx
            .execute(
                "INSERT INTO scheduled_jobs (id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 ON CONFLICT DO NOTHING",
                &[
                    id,
                    profile_id,
                    name,
                    prompt,
                    every_secs,
                    &enabled,
                    last_run_at,
                    next_run_at,
                    created_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "scheduled_jobs",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

fn copy_audit_log(
    conn: &Connection,
    tx: &mut postgres::Transaction<'_>,
) -> Result<TableMigration> {
    if !sqlite_table_exists(conn, "audit_log")? {
        return Ok(TableMigration {
            table: "audit_log",
            source: 0,
            inserted: 0,
            target: 0,
        });
    }
    let mut stmt = conn
        .prepare(
            "SELECT id, profile_id, session_id, event_type, tool_name, call_id, detail_json, created_at
             FROM audit_log",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
            ))
        })
        .map_err(sqlite_err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sqlite_err)?;
    let mut inserted = 0u64;
    for (id, profile_id, session_id, event_type, tool_name, call_id, detail_json, created_at) in &rows
    {
        inserted += tx
            .execute(
                "INSERT INTO audit_log (id, profile_id, session_id, event_type, tool_name, call_id, detail_json, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT DO NOTHING",
                &[
                    id,
                    profile_id,
                    session_id,
                    event_type,
                    tool_name,
                    call_id,
                    detail_json,
                    created_at,
                ],
            )
            .map_err(pg_err)?;
    }
    Ok(TableMigration {
        table: "audit_log",
        source: rows.len() as i64,
        inserted,
        target: 0,
    })
}

/// Runs the migration on a dedicated thread. The sync `postgres` client builds
/// its own Tokio runtime, so connecting from inside the CLI's async runtime
/// would panic; a plain thread keeps migration callable from both sync and
/// async callers.
pub fn migrate_sqlite_to_postgres(
    sqlite_path: &Path,
    database_url: &str,
) -> Result<MigrationReport> {
    let sqlite_path = sqlite_path.to_path_buf();
    let database_url = database_url.to_string();
    let handle = std::thread::Builder::new()
        .name("erza-migrate".into())
        .spawn(move || migrate_on_thread(&sqlite_path, &database_url))
        .map_err(|e| StorageError::Postgres(format!("starting migration thread: {e}")))?;
    match handle.join() {
        Ok(result) => result,
        Err(_) => Err(StorageError::Postgres("migration worker panicked".into())),
    }
}

fn migrate_on_thread(sqlite_path: &Path, database_url: &str) -> Result<MigrationReport> {
    let conn = Connection::open_with_flags(
        sqlite_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sqlite_err)?;
    run_preflight(&conn)?;

    let mut pg = connect_client(database_url)?;
    ensure_schema(&mut pg)?;
    let mut tx = pg.transaction().map_err(pg_err)?;
    let mut tables = vec![
        copy_profiles(&conn, &mut tx)?,
        copy_sessions(&conn, &mut tx)?,
        copy_run_turns(&conn, &mut tx)?,
        copy_messages(&conn, &mut tx)?,
        copy_tool_calls(&conn, &mut tx)?,
        copy_usage_records(&conn, &mut tx)?,
        copy_memory_items(&conn, &mut tx)?,
        copy_outbox_events(&conn, &mut tx)?,
        copy_scheduled_jobs(&conn, &mut tx)?,
        copy_audit_log(&conn, &mut tx)?,
    ];
    tx.batch_execute(
        "SELECT setval(pg_get_serial_sequence('messages', 'id'),
                       COALESCE((SELECT MAX(id) FROM messages), 1),
                       (SELECT MAX(id) FROM messages) IS NOT NULL);
         SELECT setval(pg_get_serial_sequence('usage_records', 'id'),
                       COALESCE((SELECT MAX(id) FROM usage_records), 1),
                       (SELECT MAX(id) FROM usage_records) IS NOT NULL);
         SELECT setval(pg_get_serial_sequence('audit_log', 'id'),
                       COALESCE((SELECT MAX(id) FROM audit_log), 1),
                       (SELECT MAX(id) FROM audit_log) IS NOT NULL);",
    )
    .map_err(pg_err)?;
    tx.commit().map_err(pg_err)?;

    for entry in &mut tables {
        let target: i64 = pg
            .query_one(&format!("SELECT COUNT(*) FROM {}", entry.table), &[])
            .map_err(pg_err)?
            .get(0);
        entry.target = target;
        if target < entry.source {
            return Err(StorageError::InvalidInput(format!(
                "migration verification failed: {} target {} < source {}",
                entry.table, target, entry.source
            )));
        }
    }
    Ok(MigrationReport { tables })
}

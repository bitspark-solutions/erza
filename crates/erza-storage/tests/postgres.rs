use erza_core::{Message, ToolCall, Usage};
use erza_storage::migrate_sqlite_to_postgres;
use erza_storage::run_turns::{RunTurnClaim, RUN_TURN_STALE_SECS};
use erza_storage::{
    AuditQuery, NewAuditEvent, PostgresStorage, SqliteStorage, Storage, StorageError,
};
use std::sync::{Arc, Barrier, Mutex};

static DB_LOCK: Mutex<()> = Mutex::new(());

fn pg_url() -> Option<String> {
    std::env::var("POSTGRES_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
}

fn truncate(url: &str) {
    let mut client = postgres::Client::connect(url, postgres::NoTls).unwrap();
    client
        .batch_execute("TRUNCATE profiles, sessions, messages, tool_calls, usage_records, memory_items, outbox_events, scheduled_jobs, run_turns, audit_log RESTART IDENTITY CASCADE")
        .unwrap();
}

fn fresh_postgres() -> Option<(PostgresStorage, std::sync::MutexGuard<'static, ()>)> {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else {
        eprintln!("skipping postgres test: POSTGRES_URL not set");
        return None;
    };
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let storage = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    Some((storage, guard))
}

#[test]
fn round_trip_persists_across_reopen() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    assert_eq!(storage.backend_name(), "postgres");
    let sid = storage.create_session("erza", "t").unwrap();
    storage
        .append_messages(&sid, &[Message::user("hi"), Message::assistant("hello")])
        .unwrap();
    storage
        .record_tool_call(
            &sid,
            &ToolCall {
                id: "c1".into(),
                name: "read_file".into(),
                arguments: serde_json::json!({"path": "x"}),
            },
            "ok",
            false,
        )
        .unwrap();
    assert!(storage.session_in_profile("erza", &sid).unwrap());
    assert!(!storage.session_in_profile("other", &sid).unwrap());
    assert!(!storage.session_in_profile("erza", "unknown").unwrap());
    drop(storage);
    let s2 = PostgresStorage::open(&pg_url().unwrap(), "erza", "Erza").unwrap();
    let msgs = s2.load_messages(&sid).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].content.as_deref(), Some("hello"));
    let sessions = s2.list_sessions("erza").unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].message_count, 2);
    s2.delete_session(&sid).unwrap();
    assert!(matches!(
        s2.delete_session(&sid),
        Err(StorageError::NotFound(_))
    ));
    assert!(s2.load_messages(&sid).unwrap().is_empty());
}

#[test]
fn concurrent_append_assigns_unique_sequences() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let url = pg_url().unwrap();
    let sid = storage.create_session("erza", "concurrent").unwrap();
    let handles: Vec<_> = (0..2)
        .map(|t| {
            let url = url.clone();
            let sid = sid.clone();
            std::thread::spawn(move || {
                let s = PostgresStorage::open(&url, "erza", "Erza").unwrap();
                (0..10)
                    .map(|i| {
                        s.append_message(&sid, &Message::user(format!("m{t}-{i}")))
                            .unwrap()
                    })
                    .collect::<Vec<i64>>()
            })
        })
        .collect();
    let mut seqs = Vec::new();
    for h in handles {
        seqs.extend(h.join().unwrap());
    }
    seqs.sort();
    seqs.dedup();
    assert_eq!(seqs.len(), 20);
    assert_eq!(storage.load_messages(&sid).unwrap().len(), 20);
}

#[test]
fn reconnects_after_terminated_backend() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let sid = storage.create_session("erza", "reconnect").unwrap();
    let url = pg_url().unwrap();
    let mut admin = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    admin
        .execute(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid()",
            &[],
        )
        .unwrap();
    let first = storage.list_sessions("erza");
    assert!(
        matches!(first, Err(StorageError::PostgresTransport(_))),
        "first call after termination should be a transport error, got: {first:?}"
    );
    let sessions = storage.list_sessions("erza").unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, sid);
}

#[test]
fn run_turn_claim_complete_replay_release_and_cascade() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let url = pg_url().unwrap();
    let sid = storage.create_session("erza", "t").unwrap();

    assert_eq!(
        storage.claim_run_turn(&sid, 1, 100).unwrap(),
        RunTurnClaim::Claimed
    );
    assert_eq!(
        storage.claim_run_turn(&sid, 1, 101).unwrap(),
        RunTurnClaim::InProgress
    );
    let result = serde_json::json!({
        "session_id": sid,
        "final_text": "hello",
        "turns_used": 1,
        "tool_calls_made": 0,
        "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3},
    });
    storage
        .complete_run_turn(&sid, 1, &result.to_string(), 102)
        .unwrap();
    assert_eq!(
        storage.claim_run_turn(&sid, 1, 103).unwrap(),
        RunTurnClaim::Completed(result.clone())
    );
    assert_eq!(
        storage.claim_run_turn(&sid, 1, 104).unwrap(),
        RunTurnClaim::Completed(result)
    );

    // Failure release allows a retry; stale pending claims are reclaimable.
    assert_eq!(
        storage.claim_run_turn(&sid, 2, 200).unwrap(),
        RunTurnClaim::Claimed
    );
    storage.release_run_turn(&sid, 2).unwrap();
    assert_eq!(
        storage.claim_run_turn(&sid, 2, 201).unwrap(),
        RunTurnClaim::Claimed
    );
    assert_eq!(
        storage.claim_run_turn(&sid, 3, 1_000).unwrap(),
        RunTurnClaim::Claimed
    );
    assert_eq!(
        storage
            .claim_run_turn(&sid, 3, 1_000 + RUN_TURN_STALE_SECS)
            .unwrap(),
        RunTurnClaim::Claimed
    );

    let mut raw = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    let count: i64 = raw
        .query_one(
            "SELECT COUNT(*) FROM run_turns WHERE session_id = $1",
            &[&sid],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 3);
    storage.delete_session(&sid).unwrap();
    let count: i64 = raw
        .query_one(
            "SELECT COUNT(*) FROM run_turns WHERE session_id = $1",
            &[&sid],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 0, "session delete must cascade run_turns");
}

#[test]
fn concurrent_run_turn_claims_only_one_owner() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let url = pg_url().unwrap();
    let sid = storage.create_session("erza", "t").unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let url = url.clone();
            let sid = sid.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let s = PostgresStorage::open(&url, "erza", "Erza").unwrap();
                barrier.wait();
                s.claim_run_turn(&sid, 1, 100).unwrap()
            })
        })
        .collect();
    let claims: Vec<RunTurnClaim> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        claims
            .iter()
            .filter(|c| **c == RunTurnClaim::Claimed)
            .count(),
        1,
        "claims: {claims:?}"
    );
    assert_eq!(
        claims
            .iter()
            .filter(|c| **c == RunTurnClaim::InProgress)
            .count(),
        1,
        "claims: {claims:?}"
    );
}

#[test]
fn schema_upgrades_existing_database_idempotently() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    drop(storage);
    let url = pg_url().unwrap();
    let mut raw = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    let versions = |client: &mut postgres::Client| -> Vec<i32> {
        client
            .query(
                "SELECT version FROM schema_migrations ORDER BY version",
                &[],
            )
            .unwrap()
            .into_iter()
            .map(|r| r.get(0))
            .collect()
    };
    assert_eq!(versions(&mut raw), vec![1, 2, 3]);
    // Simulate a pre-P12.4 v1 database, then verify open upgrades it.
    raw.batch_execute(
        "DROP TABLE run_turns; DROP TABLE audit_log; DELETE FROM schema_migrations WHERE version IN (2, 3);",
    )
    .unwrap();
    assert_eq!(versions(&mut raw), vec![1]);
    let s = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    assert_eq!(versions(&mut raw), vec![1, 2, 3]);
    let audit_table: i64 = raw
        .query_one(
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'audit_log'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(audit_table, 1);
    drop(s);
    let _s = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    assert_eq!(versions(&mut raw), vec![1, 2, 3]);
}

#[test]
fn audit_log_append_list_filter_and_prune() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let sid = storage.create_session("erza", "audit").unwrap();
    let first = storage
        .append_audit_event(
            &NewAuditEvent::new("erza", "tool.call")
                .session(sid.clone())
                .tool("read_file", Some("c1".into()))
                .detail(serde_json::json!({"is_error": false})),
        )
        .unwrap();
    let second = storage
        .append_audit_event(
            &NewAuditEvent::new("erza", "approval.decision")
                .tool("write_file", Some("c2".into()))
                .detail(serde_json::json!({"outcome": "approved"})),
        )
        .unwrap();
    storage
        .append_audit_event(&NewAuditEvent::new("other", "tool.call"))
        .unwrap();

    let all = storage
        .list_audit_log("erza", &AuditQuery::default())
        .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, second);
    assert_eq!(all[1].id, first);
    assert_eq!(all[1].detail, serde_json::json!({"is_error": false}));

    let by_type = storage
        .list_audit_log(
            "erza",
            &AuditQuery {
                event_type: Some("approval.decision".into()),
                ..AuditQuery::default()
            },
        )
        .unwrap();
    assert_eq!(by_type.len(), 1);
    assert_eq!(by_type[0].id, second);

    let by_tool = storage
        .list_audit_log(
            "erza",
            &AuditQuery {
                tool_name: Some("read_file".into()),
                ..AuditQuery::default()
            },
        )
        .unwrap();
    assert_eq!(by_tool.len(), 1);
    assert_eq!(by_tool[0].id, first);

    let limited = storage
        .list_audit_log(
            "erza",
            &AuditQuery {
                limit: 1,
                ..AuditQuery::default()
            },
        )
        .unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].id, second);

    assert!(storage
        .list_audit_log(
            "erza",
            &AuditQuery {
                since_ts: Some(i64::MAX),
                ..AuditQuery::default()
            },
        )
        .unwrap()
        .is_empty());

    let removed = storage.prune_audit_log("erza", i64::MAX).unwrap();
    assert_eq!(removed, 2);
    assert!(storage
        .list_audit_log("erza", &AuditQuery::default())
        .unwrap()
        .is_empty());
    assert_eq!(
        storage
            .list_audit_log("other", &AuditQuery::default())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn memory_dedup_search_and_delete() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let a = storage
        .add_memory("erza", "fact", "The deployment target is a small VPS", None)
        .unwrap();
    let b = storage
        .add_memory("erza", "fact", "The deployment target is a small VPS", None)
        .unwrap();
    assert_eq!(a, b);
    let hits = storage.search_memory("erza", "deployment VPS", 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].content.contains("VPS"));
    assert!(storage.search_memory("erza", "a b", 5).unwrap().is_empty());
    assert!(matches!(
        storage.add_memory("erza", "fact", "   ", None),
        Err(StorageError::InvalidInput(_))
    ));
    assert_eq!(
        storage
            .search_memory_mode("erza", "deployment VPS", 5, "semantic")
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        storage
            .search_memory_mode("erza", "deployment VPS", 5, "hybrid")
            .unwrap()
            .len(),
        1
    );
    storage.delete_memory(&a).unwrap();
    assert!(storage.list_memory("erza", 10).unwrap().is_empty());
}

#[test]
fn outbox_lifecycle() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let id = storage
        .enqueue_event(
            "erza",
            "run.completed",
            Some("sess-1"),
            serde_json::json!({"turns_used": 2}),
        )
        .unwrap();
    let pending = storage.list_pending_events("erza", 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, id);
    assert_eq!(pending[0].payload["turns_used"], 2);
    for _ in 0..erza_storage::outbox::MAX_ATTEMPTS {
        storage.mark_event_failed(&id, "boom").unwrap();
    }
    let dead = storage.list_events("erza", Some("failed"), 10).unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].attempts, erza_storage::outbox::MAX_ATTEMPTS);
    assert!(storage.list_pending_events("erza", 10).unwrap().is_empty());
    let id2 = storage
        .enqueue_event("erza", "session.created", None, serde_json::json!({}))
        .unwrap();
    storage.mark_event_sent(&id2).unwrap();
    let sent = storage.list_events("erza", Some("sent"), 10).unwrap();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].sent_at.is_some());
}

#[test]
fn claim_due_schedules_advances_once() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let id = storage
        .add_schedule("erza", "hourly-check", "check status", 3600)
        .unwrap();
    let jobs = storage.list_schedules("erza").unwrap();
    let far = jobs[0].next_run_at + 10;
    assert!(storage.claim_due_schedules("erza", 0).unwrap().is_empty());
    let claimed = storage.claim_due_schedules("erza", far).unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].id, id);
    assert_eq!(claimed[0].last_run_at, Some(far));
    assert_eq!(claimed[0].next_run_at, far + 3600);
    assert!(storage.claim_due_schedules("erza", far).unwrap().is_empty());
    assert_eq!(
        storage
            .claim_due_schedules("erza", far + 3600)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn concurrent_claims_return_due_schedule_once() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let url = pg_url().unwrap();
    let id = storage
        .add_schedule("erza", "hourly-check", "check status", 3600)
        .unwrap();
    let jobs = storage.list_schedules("erza").unwrap();
    let far = jobs[0].next_run_at + 10;
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let url = url.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let s = PostgresStorage::open(&url, "erza", "Erza").unwrap();
                barrier.wait();
                s.claim_due_schedules("erza", far)
                    .unwrap()
                    .into_iter()
                    .map(|j| j.id)
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut claimed = Vec::new();
    for h in handles {
        claimed.extend(h.join().unwrap());
    }
    assert_eq!(claimed, vec![id.clone()]);
    let jobs = storage.list_schedules("erza").unwrap();
    assert_eq!(jobs[0].last_run_at, Some(far));
    assert_eq!(jobs[0].next_run_at, far + 3600);
    assert!(storage.claim_due_schedules("erza", far).unwrap().is_empty());
}

#[test]
fn usage_totals_sum_records() {
    let Some((storage, _guard)) = fresh_postgres() else {
        return;
    };
    let sid = storage.create_session("erza", "u").unwrap();
    storage
        .record_usage(
            Some(&sid),
            "mock",
            "mock-model",
            Usage {
                prompt_tokens: 2,
                completion_tokens: 3,
                total_tokens: 5,
            },
        )
        .unwrap();
    storage
        .record_usage(
            None,
            "mock",
            "mock-model",
            Usage {
                prompt_tokens: 1,
                completion_tokens: 1,
                total_tokens: 2,
            },
        )
        .unwrap();
    let total = storage.total_usage().unwrap();
    assert_eq!(
        (
            total.prompt_tokens,
            total.completion_tokens,
            total.total_tokens
        ),
        (3, 4, 7)
    );
}

#[test]
fn migration_copies_all_tables_and_is_idempotent() {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("erza-migrate-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite_path = dir.join("erza.db");
    {
        let s = SqliteStorage::open(&sqlite_path, "erza", "Erza").unwrap();
        let sid = s.create_session("erza", "migrated").unwrap();
        s.append_messages(&sid, &[Message::user("hi"), Message::assistant("hello")])
            .unwrap();
        s.add_memory("erza", "fact", "migrated memory", None)
            .unwrap();
        s.record_usage(
            Some(&sid),
            "mock",
            "mock-model",
            Usage {
                prompt_tokens: 1,
                completion_tokens: 2,
                total_tokens: 3,
            },
        )
        .unwrap();
        s.add_schedule("erza", "job", "check", 60).unwrap();
        s.record_tool_call(
            &sid,
            &ToolCall {
                id: "call-1".into(),
                name: "read_file".into(),
                arguments: serde_json::json!({"path": "x"}),
            },
            "ok",
            false,
        )
        .unwrap();
        assert_eq!(
            s.claim_run_turn(&sid, 1, 100).unwrap(),
            RunTurnClaim::Claimed
        );
        s.complete_run_turn(
            &sid,
            1,
            r#"{"session_id":"migrated","final_text":"hello"}"#,
            101,
        )
        .unwrap();
        s.append_audit_event(
            &NewAuditEvent::new("erza", "tool.call")
                .session(sid.clone())
                .tool("read_file", Some("call-1".into()))
                .detail(serde_json::json!({"is_error": false})),
        )
        .unwrap();
    }
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let report = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap();
    let inserted: std::collections::HashMap<_, _> = report
        .tables
        .iter()
        .map(|t| (t.table, t.inserted))
        .collect();
    assert_eq!(inserted["profiles"], 1);
    assert_eq!(inserted["sessions"], 1);
    assert_eq!(inserted["messages"], 2);
    assert_eq!(inserted["tool_calls"], 1);
    assert_eq!(inserted["usage_records"], 1);
    assert_eq!(inserted["memory_items"], 1);
    assert_eq!(inserted["outbox_events"], 2); // session.created + memory.added
    assert_eq!(inserted["scheduled_jobs"], 1);
    assert_eq!(inserted["run_turns"], 1);
    assert_eq!(inserted["audit_log"], 1);
    let s2 = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    let sessions = s2.list_sessions("erza").unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].message_count, 2);
    let msgs = s2.load_messages(&sessions[0].id).unwrap();
    assert_eq!(msgs[1].content.as_deref(), Some("hello"));
    assert_eq!(
        s2.search_memory("erza", "migrated memory", 5)
            .unwrap()
            .len(),
        1
    );
    let migrated_audit = s2
        .list_audit_log("erza", &AuditQuery::default())
        .unwrap();
    assert_eq!(migrated_audit.len(), 1);
    assert_eq!(migrated_audit[0].tool_name.as_deref(), Some("read_file"));
    // Migrated run_turn results replay on Postgres.
    assert_eq!(
        s2.claim_run_turn(&sessions[0].id, 1, 102).unwrap(),
        RunTurnClaim::Completed(serde_json::json!({
            "session_id": "migrated", "final_text": "hello"
        }))
    );
    // Message ids/seq and identity sequences are preserved/advanced: appending
    // after migration gets the next seq and a fresh serial id.
    let mut raw = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    let preserved: Vec<(i64, i64)> = raw
        .query("SELECT id, seq FROM messages ORDER BY seq", &[])
        .unwrap()
        .into_iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert_eq!(preserved, vec![(1, 0), (2, 1)]);
    let max_msg_id_before: i64 = raw
        .query_one("SELECT MAX(id) FROM messages", &[])
        .unwrap()
        .get(0);
    let seq = s2
        .append_message(&sessions[0].id, &Message::user("after migrate"))
        .unwrap();
    assert_eq!(seq, 2, "append after migration continues message seq");
    let max_msg_id_after: i64 = raw
        .query_one("SELECT MAX(id) FROM messages", &[])
        .unwrap()
        .get(0);
    assert!(
        max_msg_id_after > max_msg_id_before,
        "messages identity sequence must advance past migrated ids"
    );
    let max_usage_id_before: i64 = raw
        .query_one("SELECT MAX(id) FROM usage_records", &[])
        .unwrap()
        .get(0);
    s2.record_usage(
        Some(&sessions[0].id),
        "mock",
        "mock-model",
        Usage {
            prompt_tokens: 1,
            completion_tokens: 1,
            total_tokens: 2,
        },
    )
    .unwrap();
    let max_usage_id_after: i64 = raw
        .query_one("SELECT MAX(id) FROM usage_records", &[])
        .unwrap()
        .get(0);
    assert!(
        max_usage_id_after > max_usage_id_before,
        "usage_records identity sequence must advance past migrated ids"
    );
    let report2 = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap();
    assert!(report2.tables.iter().all(|t| t.inserted == 0));
    drop(guard);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_refuses_duplicate_message_sequences() {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("erza-migrate-msgdup-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite_path = dir.join("msgdup.db");
    let sid = {
        let s = SqliteStorage::open(&sqlite_path, "erza", "Erza").unwrap();
        let sid = s.create_session("erza", "dup-seq").unwrap();
        s.append_messages(&sid, &[Message::user("hi")]).unwrap();
        sid
    };
    {
        let raw = rusqlite::Connection::open(&sqlite_path).unwrap();
        let seq: i64 = raw
            .query_row("SELECT seq FROM messages LIMIT 1", [], |r| r.get(0))
            .unwrap();
        raw.execute(
            "INSERT INTO messages (session_id, role, content, tool_calls_json, seq, created_at)
             VALUES (?1, 'user', 'dup', '[]', ?2, 1)",
            rusqlite::params![sid, seq],
        )
        .unwrap();
    }
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let err = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("migration preflight failed"), "err: {msg}");
    assert!(msg.contains("messages (session_id, seq)"), "err: {msg}");
    let target = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    assert!(target.list_sessions("erza").unwrap().is_empty());
    drop(guard);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_skips_target_conflicts_on_non_id_unique_keys() {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("erza-migrate-conflict-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite_path = dir.join("conflict.db");
    let sid = {
        let s = SqliteStorage::open(&sqlite_path, "erza", "Erza").unwrap();
        let sid = s.create_session("erza", "migrated").unwrap();
        s.append_messages(&sid, &[Message::user("source msg")])
            .unwrap();
        s.add_memory("erza", "fact", "shared fact", None).unwrap();
        sid
    };
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    {
        let mut raw = postgres::Client::connect(&url, postgres::NoTls).unwrap();
        raw.execute(
            "INSERT INTO sessions (id, profile_id, title, created_at, updated_at)
             VALUES ($1, 'erza', 'target', 1, 1)",
            &[&sid],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO messages (id, session_id, role, content, tool_calls_json, seq, created_at)
             VALUES (99, $1, 'assistant', 'target msg', '[]', 0, 1)",
            &[&sid],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO memory_items (id, profile_id, category, content, created_at, updated_at)
             VALUES ('target-mem', 'erza', 'fact', 'shared fact', 1, 1)",
            &[],
        )
        .unwrap();
    }
    let report = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap();
    let inserted: std::collections::HashMap<_, _> = report
        .tables
        .iter()
        .map(|t| (t.table, t.inserted))
        .collect();
    assert_eq!(inserted["sessions"], 0);
    assert_eq!(inserted["messages"], 0);
    assert_eq!(inserted["memory_items"], 0);
    let s2 = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    let sessions = s2.list_sessions("erza").unwrap();
    assert_eq!(sessions.len(), 1);
    let msgs = s2.load_messages(&sid).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].content.as_deref(), Some("target msg"));
    let memory = s2.list_memory("erza", 10).unwrap();
    assert_eq!(memory.len(), 1);
    assert_eq!(memory[0].content, "shared fact");
    drop(guard);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_refuses_duplicate_memory_and_orphans() {
    let guard = DB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(url) = pg_url() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("erza-migrate-preflight-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let sqlite_path = dir.join("dup.db");
    {
        let s = SqliteStorage::open(&sqlite_path, "erza", "Erza").unwrap();
        s.add_memory("erza", "fact", "dup", None).unwrap();
    }
    {
        let raw = rusqlite::Connection::open(&sqlite_path).unwrap();
        raw.execute("INSERT INTO memory_items (id, profile_id, category, content, source_session_id, created_at, updated_at) VALUES ('dup-2', 'erza', 'fact', 'dup', NULL, 1, 1)", []).unwrap();
    }
    let _ = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    truncate(&url);
    let err = migrate_sqlite_to_postgres(&sqlite_path, &url).unwrap_err();
    assert!(err.to_string().contains("duplicate"), "err: {err}");
    let target = PostgresStorage::open(&url, "erza", "Erza").unwrap();
    assert!(target.list_memory("erza", 10).unwrap().is_empty());

    let orphan_path = dir.join("orphan.db");
    {
        let s = SqliteStorage::open(&orphan_path, "erza", "Erza").unwrap();
        s.add_memory("erza", "fact", "valid", None).unwrap();
    }
    {
        let raw = rusqlite::Connection::open(&orphan_path).unwrap();
        raw.pragma_update(None, "foreign_keys", "OFF").unwrap();
        raw.execute("INSERT INTO sessions (id, profile_id, title, created_at, updated_at) VALUES ('orphan', 'missing', 't', 1, 1)", []).unwrap();
        raw.execute(
            "INSERT INTO run_turns (session_id, turn_seq, status, result_json, claimed_at)
             VALUES ('missing-session', 1, 'completed', '{}', 1)",
            [],
        )
        .unwrap();
    }
    let err = migrate_sqlite_to_postgres(&orphan_path, &url).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("orphan"), "err: {msg}");
    assert!(msg.contains("run_turns -> sessions"), "err: {msg}");
    assert!(target.list_memory("erza", 10).unwrap().is_empty());
    drop(guard);
    let _ = std::fs::remove_dir_all(&dir);
}

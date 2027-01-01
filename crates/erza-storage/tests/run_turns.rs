//! P12.4 turn idempotency storage tests (SQLite).

use erza_storage::run_turns::{RunTurnClaim, RUN_TURN_STALE_SECS};
use erza_storage::{SqliteStorage, Storage, StorageError};
use std::sync::{Arc, Barrier};

fn sqlite() -> SqliteStorage {
    SqliteStorage::open_in_memory("erza", "Erza").unwrap()
}

#[test]
fn claim_complete_replays_and_failure_release_allows_retry() {
    let s = sqlite();
    let sid = s.create_session("erza", "t").unwrap();

    // First claim succeeds; concurrent duplicate sees InProgress (not cached).
    assert_eq!(
        s.claim_run_turn(&sid, 1, 100).unwrap(),
        RunTurnClaim::Claimed
    );
    assert_eq!(
        s.claim_run_turn(&sid, 1, 101).unwrap(),
        RunTurnClaim::InProgress
    );

    // Complete stores the result; subsequent calls replay it verbatim.
    let result = serde_json::json!({
        "session_id": sid,
        "final_text": "hello",
        "turns_used": 1,
        "tool_calls_made": 0,
        "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3},
    });
    s.complete_run_turn(&sid, 1, &result.to_string(), 102)
        .unwrap();
    assert_eq!(
        s.claim_run_turn(&sid, 1, 103).unwrap(),
        RunTurnClaim::Completed(result.clone())
    );
    assert_eq!(
        s.claim_run_turn(&sid, 1, 104).unwrap(),
        RunTurnClaim::Completed(result)
    );

    // A different turn_seq is independent.
    assert_eq!(
        s.claim_run_turn(&sid, 2, 105).unwrap(),
        RunTurnClaim::Claimed
    );
    // Failure releases the pending claim so Temporal retries can execute again.
    s.release_run_turn(&sid, 2).unwrap();
    assert_eq!(
        s.claim_run_turn(&sid, 2, 106).unwrap(),
        RunTurnClaim::Claimed
    );
    // Releasing a completed/pending claim is idempotent and never deletes a
    // completed result.
    s.complete_run_turn(&sid, 2, r#"{"ok":true}"#, 107).unwrap();
    s.release_run_turn(&sid, 2).unwrap();
    assert_eq!(
        s.claim_run_turn(&sid, 2, 108).unwrap(),
        RunTurnClaim::Completed(serde_json::json!({"ok": true}))
    );
}

#[test]
fn stale_pending_claim_is_reclaimed() {
    let s = sqlite();
    let sid = s.create_session("erza", "t").unwrap();
    assert_eq!(
        s.claim_run_turn(&sid, 1, 1_000).unwrap(),
        RunTurnClaim::Claimed
    );
    assert_eq!(
        s.claim_run_turn(&sid, 1, 1_000 + RUN_TURN_STALE_SECS - 1)
            .unwrap(),
        RunTurnClaim::InProgress
    );
    assert_eq!(
        s.claim_run_turn(&sid, 1, 1_000 + RUN_TURN_STALE_SECS)
            .unwrap(),
        RunTurnClaim::Claimed
    );
}

#[test]
fn concurrent_claims_only_one_owner() {
    let s = Arc::new(sqlite());
    let sid = s.create_session("erza", "t").unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let s = Arc::clone(&s);
            let sid = sid.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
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
fn invalid_turn_seq_is_rejected() {
    let s = sqlite();
    let sid = s.create_session("erza", "t").unwrap();
    assert!(matches!(
        s.claim_run_turn(&sid, 0, 100),
        Err(StorageError::InvalidInput(_))
    ));
    assert!(matches!(
        s.claim_run_turn(&sid, -1, 100),
        Err(StorageError::InvalidInput(_))
    ));
}

#[test]
fn delete_session_cascades_run_turns() {
    let dir = std::env::temp_dir().join(format!("erza-run-turns-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("erza.db");
    let sid = {
        let s = SqliteStorage::open(&db, "erza", "Erza").unwrap();
        let sid = s.create_session("erza", "t").unwrap();
        assert_eq!(
            s.claim_run_turn(&sid, 1, 100).unwrap(),
            RunTurnClaim::Claimed
        );
        s.complete_run_turn(&sid, 1, r#"{"ok":true}"#, 101).unwrap();
        s.delete_session(&sid).unwrap();
        sid
    };
    let raw = rusqlite::Connection::open(&db).unwrap();
    let count: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM run_turns WHERE session_id = ?1",
            rusqlite::params![sid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

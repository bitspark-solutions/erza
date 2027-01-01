//! Durable daemon `/run` turn idempotency (P12.4).
//!
//! A `(session_id, turn_seq)` pair is claimed atomically as `pending` before
//! the agent runs. On success the exact JSON response is stored and replayed
//! by later (including post-restart) duplicates; on failure the pending claim
//! is released so Temporal/HTTP retries can execute again. A pending claim
//! older than [`RUN_TURN_STALE_SECS`] is assumed abandoned (e.g. daemon crash)
//! and may be reclaimed by a retry.

use crate::db::{Result, SqliteStorage, StorageError};
use serde_json::Value;

/// Pending claims older than this are reclaimable after a crash. Chosen well
/// above normal turn duration so a live slow turn is never double-executed.
pub const RUN_TURN_STALE_SECS: i64 = 3600;

#[derive(Debug, Clone, PartialEq)]
pub enum RunTurnClaim {
    /// Caller now owns the turn and must complete or release it.
    Claimed,
    /// A prior attempt succeeded; replay this JSON response.
    Completed(Value),
    /// Another request currently owns this pending turn.
    InProgress,
}

pub(crate) fn validate_turn_seq(turn_seq: i64) -> Result<()> {
    if turn_seq <= 0 {
        return Err(StorageError::InvalidInput("turn_seq must be > 0".into()));
    }
    Ok(())
}

pub(crate) fn parse_completed_result(
    session_id: &str,
    turn_seq: i64,
    result_json: Option<String>,
) -> Result<RunTurnClaim> {
    let json = result_json.ok_or_else(|| {
        StorageError::InvalidInput(format!(
            "completed run turn {session_id}/{turn_seq} has no result"
        ))
    })?;
    let value: Value = serde_json::from_str(&json).map_err(|e| {
        StorageError::InvalidInput(format!(
            "run turn {session_id}/{turn_seq} result is invalid JSON: {e}"
        ))
    })?;
    Ok(RunTurnClaim::Completed(value))
}

pub(crate) fn is_stale(claimed_at: i64, now_ts: i64) -> bool {
    now_ts.saturating_sub(claimed_at) >= RUN_TURN_STALE_SECS
}

impl SqliteStorage {
    pub(crate) fn claim_run_turn_impl(
        &self,
        session_id: &str,
        turn_seq: i64,
        now_ts: i64,
    ) -> Result<RunTurnClaim> {
        validate_turn_seq(turn_seq)?;
        let conn = self.conn.lock().unwrap();
        let inserted = conn.execute(
            "INSERT INTO run_turns (session_id, turn_seq, status, result_json, claimed_at)
             VALUES (?1, ?2, 'pending', NULL, ?3)
             ON CONFLICT(session_id, turn_seq) DO NOTHING",
            rusqlite::params![session_id, turn_seq, now_ts],
        )?;
        if inserted == 1 {
            return Ok(RunTurnClaim::Claimed);
        }
        let row = conn
            .query_row(
                "SELECT status, result_json, claimed_at FROM run_turns
                 WHERE session_id = ?1 AND turn_seq = ?2",
                rusqlite::params![session_id, turn_seq],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .ok();
        let Some((status, result_json, claimed_at)) = row else {
            // Row was released between INSERT and SELECT; try to claim again.
            let inserted = conn.execute(
                "INSERT INTO run_turns (session_id, turn_seq, status, result_json, claimed_at)
                 VALUES (?1, ?2, 'pending', NULL, ?3)
                 ON CONFLICT(session_id, turn_seq) DO NOTHING",
                rusqlite::params![session_id, turn_seq, now_ts],
            )?;
            return Ok(if inserted == 1 {
                RunTurnClaim::Claimed
            } else {
                RunTurnClaim::InProgress
            });
        };
        if status == "completed" {
            return parse_completed_result(session_id, turn_seq, result_json);
        }
        if status == "pending" && is_stale(claimed_at, now_ts) {
            let reclaimed = conn.execute(
                "UPDATE run_turns SET claimed_at = ?3
                 WHERE session_id = ?1 AND turn_seq = ?2
                   AND status = 'pending' AND claimed_at = ?4",
                rusqlite::params![session_id, turn_seq, now_ts, claimed_at],
            )?;
            if reclaimed == 1 {
                return Ok(RunTurnClaim::Claimed);
            }
        }
        Ok(RunTurnClaim::InProgress)
    }

    pub(crate) fn complete_run_turn_impl(
        &self,
        session_id: &str,
        turn_seq: i64,
        result_json: &str,
        now_ts: i64,
    ) -> Result<()> {
        validate_turn_seq(turn_seq)?;
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE run_turns SET status = 'completed', result_json = ?3, completed_at = ?4
             WHERE session_id = ?1 AND turn_seq = ?2 AND status = 'pending'",
            rusqlite::params![session_id, turn_seq, result_json, now_ts],
        )?;
        if n == 0 {
            return Err(StorageError::NotFound(format!(
                "pending run turn {session_id}/{turn_seq}"
            )));
        }
        Ok(())
    }

    pub(crate) fn release_run_turn_impl(&self, session_id: &str, turn_seq: i64) -> Result<()> {
        validate_turn_seq(turn_seq)?;
        let conn = self.conn.lock().unwrap();
        // Only pending claims are released; completed results are durable.
        conn.execute(
            "DELETE FROM run_turns
             WHERE session_id = ?1 AND turn_seq = ?2 AND status = 'pending'",
            rusqlite::params![session_id, turn_seq],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_predicate_uses_threshold() {
        assert!(!is_stale(1_000, 1_000 + RUN_TURN_STALE_SECS - 1));
        assert!(is_stale(1_000, 1_000 + RUN_TURN_STALE_SECS));
    }

    #[test]
    fn invalid_turn_seq_is_rejected() {
        assert!(validate_turn_seq(0).is_err());
        assert!(validate_turn_seq(-5).is_err());
        assert!(validate_turn_seq(1).is_ok());
    }
}

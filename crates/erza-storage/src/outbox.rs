//! Transactional outbox (Phase 10): domain events recorded in the same
//! SQLite database as the writes that caused them, then dispatched to a
//! transport (local JSONL file, or HTTPS POST) by `erza events dispatch`.
//! This is the Kafka-class event seam from ADR-0006, at SQLite scale:
//! at-least-once delivery, bounded retries, no broker to operate.

use crate::db::{now, Result, Storage};
use rusqlite::Connection;
use serde::Serialize;
use uuid::Uuid;

pub const MAX_ATTEMPTS: i64 = 5;

#[derive(Debug, Clone, Serialize)]
pub struct OutboxEvent {
    pub id: String,
    pub event_type: String,
    pub profile_id: String,
    pub session_id: Option<String>,
    pub payload: serde_json::Value,
    pub status: String,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub sent_at: Option<i64>,
}

/// Insert an event on an existing connection (same transaction as the
/// caller's write when inside a locked section).
pub(crate) fn enqueue_conn(
    conn: &Connection,
    profile_id: &str,
    event_type: &str,
    session_id: Option<&str>,
    payload: serde_json::Value,
) -> Result<String> {
    let id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO outbox_events (id, event_type, profile_id, session_id, payload_json, status, attempts, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'pending', 0, ?6)",
        rusqlite::params![
            id,
            event_type,
            profile_id,
            session_id,
            payload.to_string(),
            now()
        ],
    )?;
    Ok(id)
}

impl Storage {
    pub fn enqueue_event(
        &self,
        profile_id: &str,
        event_type: &str,
        session_id: Option<&str>,
        payload: serde_json::Value,
    ) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        enqueue_conn(&conn, profile_id, event_type, session_id, payload)
    }

    pub fn list_events(
        &self,
        profile_id: &str,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<OutboxEvent>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, event_type, profile_id, session_id, payload_json, status, attempts, last_error, created_at, sent_at
             FROM outbox_events
             WHERE profile_id = ?1 AND (?2 IS NULL OR status = ?2)
             ORDER BY created_at ASC, id ASC LIMIT ?3",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![profile_id, status, limit as i64],
            row_to_event,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_pending_events(&self, profile_id: &str, limit: usize) -> Result<Vec<OutboxEvent>> {
        self.list_events(profile_id, Some("pending"), limit)
    }

    pub fn mark_event_sent(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE outbox_events SET status = 'sent', sent_at = ?1, last_error = NULL WHERE id = ?2",
            rusqlite::params![now(), id],
        )?;
        Ok(())
    }

    /// Record a failed dispatch attempt. Returns the new attempt count;
    /// status becomes 'failed' (dead) once MAX_ATTEMPTS is reached.
    pub fn mark_event_failed(&self, id: &str, error: &str) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        let truncated: String = error.chars().take(500).collect();
        conn.execute(
            "UPDATE outbox_events
             SET attempts = attempts + 1, last_error = ?1,
                 status = CASE WHEN attempts + 1 >= ?2 THEN 'failed' ELSE 'pending' END
             WHERE id = ?3",
            rusqlite::params![truncated, MAX_ATTEMPTS, id],
        )?;
        let attempts: i64 = conn.query_row(
            "SELECT attempts FROM outbox_events WHERE id = ?1",
            rusqlite::params![id],
            |r| r.get(0),
        )?;
        Ok(attempts)
    }
}

fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<OutboxEvent> {
    let payload_json: String = row.get(4)?;
    Ok(OutboxEvent {
        id: row.get(0)?,
        event_type: row.get(1)?,
        profile_id: row.get(2)?,
        session_id: row.get(3)?,
        payload: serde_json::from_str(&payload_json).unwrap_or(serde_json::Value::Null),
        status: row.get(5)?,
        attempts: row.get(6)?,
        last_error: row.get(7)?,
        created_at: row.get(8)?,
        sent_at: row.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueue_dispatch_lifecycle() {
        let s = Storage::open_in_memory("erza", "Erza").unwrap();
        let id = s
            .enqueue_event(
                "erza",
                "run.completed",
                Some("sess-1"),
                serde_json::json!({"turns_used": 2}),
            )
            .unwrap();
        let pending = s.list_pending_events("erza", 10).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, id);
        assert_eq!(pending[0].payload["turns_used"], 2);

        // Failures retry as pending, then dead-letter at MAX_ATTEMPTS.
        for _ in 0..MAX_ATTEMPTS {
            s.mark_event_failed(&id, "boom").unwrap();
        }
        let dead = s.list_events("erza", Some("failed"), 10).unwrap();
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].attempts, MAX_ATTEMPTS);
        assert!(s.list_pending_events("erza", 10).unwrap().is_empty());

        let id2 = s
            .enqueue_event("erza", "session.created", None, serde_json::json!({}))
            .unwrap();
        s.mark_event_sent(&id2).unwrap();
        let sent = s.list_events("erza", Some("sent"), 10).unwrap();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].sent_at.is_some());
    }
}

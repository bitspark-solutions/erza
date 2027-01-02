//! Append-only audit log (Phase 7). Security-relevant events are appended
//! with redacted detail; rows have no session FK so evidence survives session
//! deletion. Retention pruning is explicit (`prune_audit_log`) and scoped to
//! one profile.

use crate::db::{now, Result, SqliteStorage};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AuditEntry {
    pub id: i64,
    pub profile_id: String,
    pub session_id: Option<String>,
    pub event_type: String,
    pub tool_name: Option<String>,
    pub call_id: Option<String>,
    pub detail: Value,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewAuditEvent {
    pub profile_id: String,
    pub session_id: Option<String>,
    pub event_type: String,
    pub tool_name: Option<String>,
    pub call_id: Option<String>,
    pub detail: Value,
}

impl NewAuditEvent {
    pub fn new(profile_id: impl Into<String>, event_type: impl Into<String>) -> Self {
        Self {
            profile_id: profile_id.into(),
            session_id: None,
            event_type: event_type.into(),
            tool_name: None,
            call_id: None,
            detail: Value::Object(serde_json::Map::new()),
        }
    }

    pub fn session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn tool(mut self, tool_name: impl Into<String>, call_id: Option<String>) -> Self {
        self.tool_name = Some(tool_name.into());
        self.call_id = call_id;
        self
    }

    pub fn detail(mut self, detail: Value) -> Self {
        self.detail = detail;
        self
    }
}

#[derive(Debug, Clone)]
pub struct AuditQuery {
    pub event_type: Option<String>,
    pub tool_name: Option<String>,
    pub since_ts: Option<i64>,
    pub limit: usize,
}

impl Default for AuditQuery {
    fn default() -> Self {
        Self {
            event_type: None,
            tool_name: None,
            since_ts: None,
            limit: 100,
        }
    }
}

impl SqliteStorage {
    pub(crate) fn append_audit_event_impl(&self, event: &NewAuditEvent) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        let detail_json = event.detail.to_string();
        conn.execute(
            "INSERT INTO audit_log (profile_id, session_id, event_type, tool_name, call_id, detail_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                event.profile_id,
                event.session_id,
                event.event_type,
                event.tool_name,
                event.call_id,
                detail_json,
                now(),
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub(crate) fn list_audit_log_impl(
        &self,
        profile_id: &str,
        query: &AuditQuery,
    ) -> Result<Vec<AuditEntry>> {
        let conn = self.conn.lock().unwrap();
        let limit = query.limit.max(1) as i64;
        let mut stmt = conn.prepare(
            "SELECT id, profile_id, session_id, event_type, tool_name, call_id, detail_json, created_at
             FROM audit_log
             WHERE profile_id = ?1
               AND (?2 IS NULL OR event_type = ?2)
               AND (?3 IS NULL OR tool_name = ?3)
               AND (?4 IS NULL OR created_at >= ?4)
             ORDER BY created_at DESC, id DESC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            rusqlite::params![
                profile_id,
                query.event_type.as_deref(),
                query.tool_name.as_deref(),
                query.since_ts,
                limit,
            ],
            |r| {
                let detail_json: String = r.get(6)?;
                Ok(AuditEntry {
                    id: r.get(0)?,
                    profile_id: r.get(1)?,
                    session_id: r.get(2)?,
                    event_type: r.get(3)?,
                    tool_name: r.get(4)?,
                    call_id: r.get(5)?,
                    detail: serde_json::from_str(&detail_json).unwrap_or(Value::Null),
                    created_at: r.get(7)?,
                })
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn prune_audit_log_impl(&self, profile_id: &str, before_ts: i64) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        let removed = conn.execute(
            "DELETE FROM audit_log WHERE profile_id = ?1 AND created_at <= ?2",
            rusqlite::params![profile_id, before_ts],
        )?;
        Ok(removed as u64)
    }
}

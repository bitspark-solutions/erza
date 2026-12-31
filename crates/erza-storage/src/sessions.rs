use crate::db::{now, Result, SqliteStorage, StorageError};
#[cfg(test)]
use crate::storage::Storage;
use erza_core::{Message, Role, ToolCall};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct SessionMeta {
    pub id: String,
    pub profile_id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub message_count: i64,
}

impl SqliteStorage {
    pub(crate) fn create_session_impl(&self, profile_id: &str, title: &str) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        let t = now();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (id, profile_id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
            rusqlite::params![id, profile_id, title, t],
        )?;
        // Outbox (Phase 10): same lock/transaction as the session insert.
        crate::outbox::enqueue_conn(
            &conn,
            profile_id,
            "session.created",
            Some(&id),
            serde_json::json!({ "title": title }),
        )?;
        Ok(id)
    }

    pub(crate) fn list_sessions_impl(&self, profile_id: &str) -> Result<Vec<SessionMeta>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.profile_id, s.title, s.created_at, s.updated_at,
                    (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id)
             FROM sessions s WHERE s.profile_id = ?1 ORDER BY s.updated_at DESC",
        )?;
        let rows = stmt.query_map(rusqlite::params![profile_id], |r| {
            Ok(SessionMeta {
                id: r.get(0)?,
                profile_id: r.get(1)?,
                title: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
                message_count: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn delete_session_impl(&self, session_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "DELETE FROM sessions WHERE id = ?1",
            rusqlite::params![session_id],
        )?;
        if n == 0 {
            return Err(StorageError::NotFound(format!("session {session_id}")));
        }
        Ok(())
    }

    pub(crate) fn session_exists_impl(&self, session_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE id = ?1",
            rusqlite::params![session_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Profile-scoped existence check. `session_exists` is intentionally not
    /// profile-scoped (it only filters by id); this one guarantees isolation by
    /// requiring both id and profile_id to match.
    pub(crate) fn session_in_profile_impl(
        &self,
        profile_id: &str,
        session_id: &str,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE id = ?1 AND profile_id = ?2",
            rusqlite::params![session_id, profile_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Append one message, assigning the next sequence number. Returns seq.
    pub(crate) fn append_message_impl(&self, session_id: &str, msg: &Message) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        let seq = next_seq(&conn, session_id)?;
        insert_message(&conn, session_id, msg, seq)?;
        conn.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            rusqlite::params![now(), session_id],
        )?;
        Ok(seq)
    }

    /// Append several messages atomically.
    pub(crate) fn append_messages_impl(&self, session_id: &str, msgs: &[Message]) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let base_seq = next_seq(&tx, session_id)?;
        for (offset, m) in msgs.iter().enumerate() {
            insert_message(&tx, session_id, m, base_seq + offset as i64)?;
        }
        tx.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            rusqlite::params![now(), session_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn load_messages_impl(&self, session_id: &str) -> Result<Vec<Message>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT role, content, tool_calls_json, tool_call_id, name FROM messages
             WHERE session_id = ?1 ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(rusqlite::params![session_id], |r| {
            let role_s: String = r.get(0)?;
            let content: Option<String> = r.get(1)?;
            let tc_json: String = r.get(2)?;
            let tool_calls: Vec<ToolCall> = serde_json::from_str(&tc_json).unwrap_or_default();
            Ok(Message {
                role: Role::parse(&role_s).unwrap_or(Role::User),
                content,
                tool_calls,
                tool_call_id: r.get(3)?,
                name: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn record_tool_call_impl(
        &self,
        session_id: &str,
        call: &ToolCall,
        result_content: &str,
        is_error: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO tool_calls (id, session_id, tool_name, arguments_json, result_content, is_error, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                call.id,
                session_id,
                call.name,
                call.arguments.to_string(),
                result_content,
                is_error as i64,
                now()
            ],
        )?;
        Ok(())
    }
}

fn next_seq(conn: &rusqlite::Connection, session_id: &str) -> Result<i64> {
    let max: Option<i64> = conn.query_row(
        "SELECT MAX(seq) FROM messages WHERE session_id = ?1",
        rusqlite::params![session_id],
        |r| r.get(0),
    )?;
    Ok(max.map(|m| m + 1).unwrap_or(0))
}

fn insert_message(
    conn: &rusqlite::Connection,
    session_id: &str,
    msg: &Message,
    seq: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO messages (session_id, role, content, tool_calls_json, tool_call_id, name, seq, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            session_id,
            msg.role.as_str(),
            msg.content,
            serde_json::to_string(&msg.tool_calls).unwrap_or_else(|_| "[]".into()),
            msg.tool_call_id,
            msg.name,
            seq,
            now()
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_round_trip_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("erza-storage-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("test.db");
        let sid = {
            let s = SqliteStorage::open(&db, "erza", "Erza").unwrap();
            let sid = s.create_session("erza", "t").unwrap();
            s.append_messages(&sid, &[Message::user("hi"), Message::assistant("hello")])
                .unwrap();
            sid
        };
        // Reopen: simulates process restart + resume.
        let s2 = SqliteStorage::open(&db, "erza", "Erza").unwrap();
        let msgs = s2.load_messages(&sid).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1].content.as_deref(), Some("hello"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_in_profile_is_profile_scoped() {
        let dir = std::env::temp_dir().join(format!("erza-storage-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("test.db");
        let sid = {
            let s = SqliteStorage::open(&db, "profile-a", "A").unwrap();
            s.create_session("profile-a", "t").unwrap()
        };
        let s = SqliteStorage::open(&db, "profile-a", "A").unwrap();
        assert!(s.session_in_profile("profile-a", &sid).unwrap());
        assert!(!s.session_in_profile("profile-b", &sid).unwrap());
        assert!(!s.session_in_profile("profile-a", "unknown").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

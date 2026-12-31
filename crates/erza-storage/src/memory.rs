use crate::db::{now, Result, SqliteStorage};
use crate::storage::keyword_terms;
#[cfg(test)]
use crate::storage::Storage;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct MemoryItem {
    pub id: String,
    pub profile_id: String,
    pub category: String,
    pub content: String,
    pub source_session_id: Option<String>,
    pub updated_at: i64,
}

impl SqliteStorage {
    /// Add a memory fact. Exact-duplicate content for the profile is a no-op
    /// returning the existing id.
    pub(crate) fn add_memory_impl(
        &self,
        profile_id: &str,
        category: &str,
        content: &str,
        source_session_id: Option<&str>,
    ) -> Result<String> {
        let content = content.trim();
        if content.is_empty() {
            return Err(crate::db::StorageError::InvalidInput(
                "memory content is empty".into(),
            ));
        }
        let conn = self.conn.lock().unwrap();
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM memory_items WHERE profile_id = ?1 AND content = ?2",
                rusqlite::params![profile_id, content],
                |r| r.get(0),
            )
            .ok();
        if let Some(id) = existing {
            return Ok(id);
        }
        let id = Uuid::new_v4().to_string();
        let t = now();
        conn.execute(
            "INSERT INTO memory_items (id, profile_id, category, content, source_session_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            rusqlite::params![id, profile_id, category, content, source_session_id, t],
        )?;
        if self.fts_available {
            let _ = conn.execute(
                "INSERT INTO memory_fts (rowid, content) VALUES (last_insert_rowid(), ?1)",
                rusqlite::params![content],
            );
        }
        // Outbox (Phase 10): after the FTS insert (last_insert_rowid above
        // must still refer to the memory row). Metadata only, no content.
        crate::outbox::enqueue_conn(
            &conn,
            profile_id,
            "memory.added",
            source_session_id,
            serde_json::json!({ "memory_id": id, "category": category }),
        )?;
        Ok(id)
    }

    pub(crate) fn list_memory_impl(
        &self,
        profile_id: &str,
        limit: usize,
    ) -> Result<Vec<MemoryItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, profile_id, category, content, source_session_id, updated_at
             FROM memory_items WHERE profile_id = ?1 ORDER BY updated_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![profile_id, limit as i64], |r| {
            Ok(MemoryItem {
                id: r.get(0)?,
                profile_id: r.get(1)?,
                category: r.get(2)?,
                content: r.get(3)?,
                source_session_id: r.get(4)?,
                updated_at: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn delete_memory_impl(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM memory_items WHERE id = ?1",
            rusqlite::params![id],
        )?;
        Ok(())
    }

    /// Relevant-memory retrieval: FTS5 MATCH when available, LIKE fallback.
    /// Returns at most `limit` items — never the whole memory store.
    pub(crate) fn search_memory_impl(
        &self,
        profile_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryItem>> {
        let terms = keyword_terms(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        if self.fts_available {
            let match_expr = terms.join(" OR ");
            let conn = self.conn.lock().unwrap();
            let stmt = conn.prepare(
                "SELECT m.id, m.profile_id, m.category, m.content, m.source_session_id, m.updated_at
                 FROM memory_fts f JOIN memory_items m ON m.rowid = f.rowid
                 WHERE f.memory_fts MATCH ?1 AND m.profile_id = ?2
                 ORDER BY rank LIMIT ?3",
            );
            if let Ok(mut stmt) = stmt {
                let rows = stmt.query_map(
                    rusqlite::params![match_expr, profile_id, limit as i64],
                    |r| {
                        Ok(MemoryItem {
                            id: r.get(0)?,
                            profile_id: r.get(1)?,
                            category: r.get(2)?,
                            content: r.get(3)?,
                            source_session_id: r.get(4)?,
                            updated_at: r.get(5)?,
                        })
                    },
                );
                if let Ok(rows) = rows {
                    let mut out = Vec::new();
                    for row in rows.flatten() {
                        out.push(row);
                    }
                    if !out.is_empty() {
                        return Ok(out);
                    }
                }
            }
        }
        // LIKE fallback
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, profile_id, category, content, source_session_id, updated_at
             FROM memory_items WHERE profile_id = ?1 AND content LIKE ?2
             ORDER BY updated_at DESC LIMIT ?3",
        )?;
        let pattern = format!("%{}%", terms[0]);
        let rows = stmt.query_map(rusqlite::params![profile_id, pattern, limit as i64], |r| {
            Ok(MemoryItem {
                id: r.get(0)?,
                profile_id: r.get(1)?,
                category: r.get(2)?,
                content: r.get(3)?,
                source_session_id: r.get(4)?,
                updated_at: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_dedup_and_search() {
        let s = SqliteStorage::open_in_memory("erza", "Erza").unwrap();
        let a = s
            .add_memory("erza", "fact", "The deployment target is a small VPS", None)
            .unwrap();
        let b = s
            .add_memory("erza", "fact", "The deployment target is a small VPS", None)
            .unwrap();
        assert_eq!(a, b);
        let hits = s.search_memory("erza", "deployment VPS", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].content.contains("VPS"));
    }

    #[test]
    fn semantic_ranks_by_overlap_and_hybrid_dedups() {
        let s = SqliteStorage::open_in_memory("erza", "Erza").unwrap();
        s.add_memory("erza", "fact", "alpha beta gamma", None)
            .unwrap();
        s.add_memory("erza", "fact", "alpha delta epsilon zeta", None)
            .unwrap();
        let hits = s
            .search_memory_semantic("erza", "alpha beta gamma", 5)
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].content, "alpha beta gamma");
        let hybrid = s
            .search_memory_mode("erza", "alpha beta gamma", 5, "hybrid")
            .unwrap();
        assert_eq!(hybrid.len(), 2);
        assert_eq!(hybrid[0].content, "alpha beta gamma");
        let kw = s
            .search_memory_mode("erza", "alpha beta gamma", 5, "keyword")
            .unwrap();
        assert!(!kw.is_empty());
    }
}

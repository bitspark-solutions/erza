//! Interval schedules (Phase 11): named prompts the daemon runs through
//! the agent loop every N seconds. Persisted through the shared `Storage`
//! backend (SQLite or PostgreSQL); the daemon ticks every few seconds and
//! executes due jobs in dedicated sessions.

use crate::db::{now, Result, SqliteStorage, StorageError};
#[cfg(test)]
use crate::storage::Storage;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ScheduledJob {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub prompt: String,
    pub every_secs: i64,
    pub enabled: bool,
    pub last_run_at: Option<i64>,
    pub next_run_at: i64,
    pub created_at: i64,
}

fn row_to_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledJob> {
    let enabled: i64 = row.get(5)?;
    Ok(ScheduledJob {
        id: row.get(0)?,
        profile_id: row.get(1)?,
        name: row.get(2)?,
        prompt: row.get(3)?,
        every_secs: row.get(4)?,
        enabled: enabled != 0,
        last_run_at: row.get(6)?,
        next_run_at: row.get(7)?,
        created_at: row.get(8)?,
    })
}

const JOB_COLS: &str =
    "id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at";

impl SqliteStorage {
    pub(crate) fn add_schedule_impl(
        &self,
        profile_id: &str,
        name: &str,
        prompt: &str,
        every_secs: i64,
    ) -> Result<String> {
        if name.trim().is_empty() {
            return Err(StorageError::InvalidInput("schedule name is empty".into()));
        }
        if prompt.trim().is_empty() {
            return Err(StorageError::InvalidInput(
                "schedule prompt is empty".into(),
            ));
        }
        if every_secs < 1 {
            return Err(StorageError::InvalidInput(
                "schedule every_secs must be >= 1".into(),
            ));
        }
        let id = Uuid::new_v4().to_string();
        let t = now();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scheduled_jobs (id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, NULL, ?6, ?7)",
            rusqlite::params![id, profile_id, name, prompt, every_secs, t + every_secs, t],
        )?;
        Ok(id)
    }

    pub(crate) fn list_schedules_impl(&self, profile_id: &str) -> Result<Vec<ScheduledJob>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {JOB_COLS} FROM scheduled_jobs WHERE profile_id = ?1 ORDER BY next_run_at ASC"
        ))?;
        let rows = stmt.query_map(rusqlite::params![profile_id], row_to_job)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Atomically claim due jobs: select enabled jobs with
    /// `next_run_at <= now_ts` and advance each one's `last_run_at` to
    /// `now_ts` / `next_run_at` to `now_ts + every_secs` in one statement.
    pub(crate) fn claim_due_schedules_impl(
        &self,
        profile_id: &str,
        now_ts: i64,
    ) -> Result<Vec<ScheduledJob>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "UPDATE scheduled_jobs
             SET last_run_at = ?1, next_run_at = ?1 + every_secs
             WHERE id IN (
                 SELECT id FROM scheduled_jobs
                 WHERE profile_id = ?2 AND enabled = 1 AND next_run_at <= ?1
                 ORDER BY next_run_at ASC
             )
             RETURNING id, profile_id, name, prompt, every_secs, enabled, last_run_at, next_run_at, created_at",
        )?;
        let rows = stmt.query_map(rusqlite::params![now_ts, profile_id], row_to_job)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub(crate) fn delete_schedule_impl(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "DELETE FROM scheduled_jobs WHERE id = ?1",
            rusqlite::params![id],
        )?;
        if n == 0 {
            return Err(StorageError::NotFound(format!("schedule {id}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_due_schedules_advances_once() {
        let s = SqliteStorage::open_in_memory("erza", "Erza").unwrap();
        let id = s
            .add_schedule("erza", "hourly-check", "check status", 3600)
            .unwrap();
        let jobs = s.list_schedules("erza").unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, id);
        assert!(s.claim_due_schedules("erza", 0).unwrap().is_empty());
        let far = jobs[0].next_run_at + 10;
        let claimed = s.claim_due_schedules("erza", far).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, id);
        assert_eq!(claimed[0].last_run_at, Some(far));
        assert_eq!(claimed[0].next_run_at, far + 3600);
        assert!(s.claim_due_schedules("erza", far).unwrap().is_empty());
        assert_eq!(s.claim_due_schedules("erza", far + 3600).unwrap().len(), 1);
        s.delete_schedule(&id).unwrap();
        assert!(s.list_schedules("erza").unwrap().is_empty());
        assert!(s.delete_schedule(&id).is_err());
        assert!(s.add_schedule("erza", "x", "y", 0).is_err());
    }
}

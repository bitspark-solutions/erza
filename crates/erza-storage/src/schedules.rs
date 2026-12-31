//! Interval schedules (Phase 11): named prompts the daemon runs through
//! the agent loop every N seconds. Persisted in SQLite; the daemon ticks
//! every few seconds and executes due jobs in dedicated sessions.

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

    pub(crate) fn due_schedules_impl(
        &self,
        profile_id: &str,
        now_ts: i64,
    ) -> Result<Vec<ScheduledJob>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {JOB_COLS} FROM scheduled_jobs
             WHERE profile_id = ?1 AND enabled = 1 AND next_run_at <= ?2
             ORDER BY next_run_at ASC"
        ))?;
        let rows = stmt.query_map(rusqlite::params![profile_id, now_ts], row_to_job)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// After a run: last_run_at = ran_at, next_run_at = ran_at + every_secs.
    pub(crate) fn mark_schedule_ran_impl(&self, id: &str, ran_at: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let every: i64 = conn.query_row(
            "SELECT every_secs FROM scheduled_jobs WHERE id = ?1",
            rusqlite::params![id],
            |r| r.get(0),
        )?;
        conn.execute(
            "UPDATE scheduled_jobs SET last_run_at = ?1, next_run_at = ?2 WHERE id = ?3",
            rusqlite::params![ran_at, ran_at + every, id],
        )?;
        Ok(())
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
    fn schedule_add_due_and_reschedule() {
        let s = SqliteStorage::open_in_memory("erza", "Erza").unwrap();
        let id = s
            .add_schedule("erza", "hourly-check", "check status", 3600)
            .unwrap();
        let jobs = s.list_schedules("erza").unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, id);
        assert!(s.due_schedules("erza", 0).unwrap().is_empty());
        let far = jobs[0].next_run_at + 10;
        assert_eq!(s.due_schedules("erza", far).unwrap().len(), 1);

        s.mark_schedule_ran(&id, far).unwrap();
        let jobs = s.list_schedules("erza").unwrap();
        assert_eq!(jobs[0].last_run_at, Some(far));
        assert_eq!(jobs[0].next_run_at, far + 3600);
        assert!(s.due_schedules("erza", far).unwrap().is_empty());

        s.delete_schedule(&id).unwrap();
        assert!(s.list_schedules("erza").unwrap().is_empty());
        assert!(s.delete_schedule(&id).is_err());
        assert!(s.add_schedule("erza", "x", "y", 0).is_err());
    }
}

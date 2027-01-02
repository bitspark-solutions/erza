//! Daemon approval queue (Phase 7): pending Write/shell approvals are exposed
//! on the authenticated loopback API (`GET /approvals`,
//! `POST /approvals/{id}`). The requesting agent turn awaits a one-shot without
//! blocking a runtime worker; timeout/deny/shutdown resolve as denied.

use erza_storage::{NewAuditEvent, Storage};
use erza_tools::Approver;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    Approved,
    Denied,
    TimedOut,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PendingApproval {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub requested_at: i64,
    pub expires_at: i64,
}

struct PendingEntry {
    info: PendingApproval,
    responder: Option<oneshot::Sender<bool>>,
}

pub struct ApprovalQueue {
    timeout_secs: u64,
    pending: Mutex<HashMap<String, PendingEntry>>,
    closed: AtomicBool,
}

struct PendingGuard<'a> {
    queue: &'a ApprovalQueue,
    id: String,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.queue
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl ApprovalQueue {
    pub fn new(timeout_secs: u64) -> Self {
        Self {
            timeout_secs,
            pending: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
        }
    }

    pub fn len(&self) -> usize {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn list_pending(&self) -> Vec<PendingApproval> {
        let guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<PendingApproval> = guard.values().map(|e| e.info.clone()).collect();
        list.sort_by(|a, b| {
            a.requested_at
                .cmp(&b.requested_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    async fn request(&self, tool: &str, summary: &str) -> ApprovalOutcome {
        if self.closed.load(Ordering::SeqCst) {
            return ApprovalOutcome::Denied;
        }
        let now = unix_now_secs();
        let timeout_secs = self.timeout_secs.max(1);
        let expires_at = now.saturating_add(timeout_secs.min(i64::MAX as u64) as i64);
        let id = uuid::Uuid::new_v4().to_string();
        let info = PendingApproval {
            id: id.clone(),
            tool: tool.to_string(),
            summary: summary.to_string(),
            requested_at: now,
            expires_at,
        };
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(
                id.clone(),
                PendingEntry {
                    info,
                    responder: Some(tx),
                },
            );
        }
        // Clean up on every exit path, including dropping/cancelling this
        // future while it awaits the decision.
        let _guard = PendingGuard {
            queue: self,
            id: id.clone(),
        };
        if self.closed.load(Ordering::SeqCst) {
            return ApprovalOutcome::Denied;
        }
        match tokio::time::timeout(Duration::from_secs(timeout_secs), rx).await {
            Ok(Ok(true)) => ApprovalOutcome::Approved,
            Ok(Ok(false)) => ApprovalOutcome::Denied,
            Ok(Err(_)) => ApprovalOutcome::Denied,
            Err(_) => ApprovalOutcome::TimedOut,
        }
    }

    pub fn resolve(&self, id: &str, approved: bool) -> bool {
        let entry = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        match entry {
            Some(mut e) => match e.responder.take() {
                Some(tx) => {
                    let _ = tx.send(approved);
                    true
                }
                None => false,
            },
            None => false,
        }
    }

    pub fn deny_all(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let entries: Vec<PendingEntry> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, e)| e)
            .collect();
        for mut entry in entries {
            if let Some(tx) = entry.responder.take() {
                let _ = tx.send(false);
            }
        }
    }
}

pub struct QueueApprover {
    queue: Arc<ApprovalQueue>,
    storage: Arc<dyn Storage>,
    profile_id: String,
}

impl QueueApprover {
    pub fn new(queue: Arc<ApprovalQueue>, storage: Arc<dyn Storage>, profile_id: &str) -> Self {
        Self {
            queue,
            storage,
            profile_id: profile_id.to_string(),
        }
    }
}

#[async_trait::async_trait]
impl Approver for QueueApprover {
    async fn approve(&self, tool: &str, summary: &str) -> bool {
        let outcome = self.queue.request(tool, summary).await;
        let outcome_name = match outcome {
            ApprovalOutcome::Approved => "approved",
            ApprovalOutcome::Denied => "denied",
            ApprovalOutcome::TimedOut => "timeout",
        };
        let _ = self.storage.append_audit_event(
            &NewAuditEvent::new(self.profile_id.as_str(), "approval.decision")
                .tool(tool.to_string(), None)
                .detail(serde_json::json!({
                    "outcome": outcome_name,
                    "summary": summary,
                })),
        );
        outcome == ApprovalOutcome::Approved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use erza_storage::{AuditQuery, SqliteStorage};
    use std::time::Duration;

    async fn wait_for_pending(queue: &ApprovalQueue) -> PendingApproval {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(p) = queue.list_pending().into_iter().next() {
                return p;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "approval did not become pending"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn queue_lists_pending_and_resolves_approve_or_deny() {
        let queue = Arc::new(ApprovalQueue::new(5));
        let q1 = queue.clone();
        let h = tokio::spawn(async move { q1.request("write_file", "{\"path\":\"a\"}").await });
        let pending = wait_for_pending(&queue).await;
        assert_eq!(pending.tool, "write_file");
        assert_eq!(pending.summary, "{\"path\":\"a\"}");
        assert!(pending.expires_at >= pending.requested_at);
        assert_eq!(queue.len(), 1);
        assert!(queue.resolve(&pending.id, true));
        assert!(!queue.resolve(&pending.id, true));
        assert_eq!(h.await.unwrap(), ApprovalOutcome::Approved);
        assert!(queue.list_pending().is_empty());
        assert_eq!(queue.len(), 0);

        let q2 = queue.clone();
        let h = tokio::spawn(async move { q2.request("run_command", "{}").await });
        let pending = wait_for_pending(&queue).await;
        assert!(queue.resolve(&pending.id, false));
        assert_eq!(h.await.unwrap(), ApprovalOutcome::Denied);
        assert!(queue.list_pending().is_empty());
    }

    #[tokio::test]
    async fn queue_times_out_denies_and_removes_pending() {
        let queue = ApprovalQueue::new(1);
        let outcome = queue.request("write_file", "{}").await;
        assert_eq!(outcome, ApprovalOutcome::TimedOut);
        assert!(queue.list_pending().is_empty());
        assert_eq!(queue.len(), 0);
    }

    #[tokio::test]
    async fn queue_deny_all_resolves_waiters() {
        let queue = Arc::new(ApprovalQueue::new(5));
        let q1 = queue.clone();
        let h = tokio::spawn(async move { q1.request("write_file", "{}").await });
        wait_for_pending(&queue).await;
        queue.deny_all();
        assert_eq!(h.await.unwrap(), ApprovalOutcome::Denied);
        assert!(queue.list_pending().is_empty());
    }

    #[tokio::test]
    async fn queue_dropping_pending_request_removes_entry() {
        let queue = Arc::new(ApprovalQueue::new(60));
        let q1 = queue.clone();
        let h = tokio::spawn(async move { q1.request("write_file", "{}").await });
        wait_for_pending(&queue).await;
        h.abort();
        let _ = h.await;
        assert_eq!(queue.len(), 0, "cancelled request must not leak pending");
        assert!(queue.list_pending().is_empty());
    }

    #[tokio::test]
    async fn queue_deny_all_closes_queue_for_new_requests() {
        let queue = ApprovalQueue::new(5);
        queue.deny_all();
        let outcome = tokio::time::timeout(
            Duration::from_millis(200),
            queue.request("write_file", "{}"),
        )
        .await
        .expect("closed queue must deny immediately without waiting for timeout");
        assert_eq!(outcome, ApprovalOutcome::Denied);
        assert_eq!(queue.len(), 0);
    }

    #[tokio::test]
    async fn queue_approver_records_audit_decision() {
        let queue = Arc::new(ApprovalQueue::new(5));
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let approver = Arc::new(QueueApprover::new(queue.clone(), storage.clone(), "erza"));
        let a2 = approver.clone();
        let h = tokio::spawn(async move { a2.approve("write_file", "{\"path\":\"a\"}").await });
        let pending = wait_for_pending(&queue).await;
        assert!(queue.resolve(&pending.id, true));
        assert!(h.await.unwrap());
        let rows = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("approval.decision".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        assert_eq!(rows.len(), 1, "rows: {rows:?}");
        assert_eq!(rows[0].tool_name.as_deref(), Some("write_file"));
        assert_eq!(rows[0].detail["outcome"], serde_json::json!("approved"));
    }
}

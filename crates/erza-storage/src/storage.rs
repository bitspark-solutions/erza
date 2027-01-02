//! Storage trait seam (ADR-0002): synchronous API shared by SQLite and
//! Postgres backends. Callers hold `Arc<dyn Storage>`; backend details stay
//! behind the concrete implementations.

use crate::audit::{AuditEntry, AuditQuery, NewAuditEvent};
use crate::db::{Result, SqliteStorage};
use crate::memory::MemoryItem;
use crate::outbox::OutboxEvent;
use crate::run_turns::RunTurnClaim;
use crate::schedules::ScheduledJob;
use crate::sessions::SessionMeta;
use erza_core::{Message, ToolCall, Usage};

pub trait Storage: Send + Sync {
    fn backend_name(&self) -> &'static str;

    fn create_session(&self, profile_id: &str, title: &str) -> Result<String>;
    fn list_sessions(&self, profile_id: &str) -> Result<Vec<SessionMeta>>;
    fn delete_session(&self, session_id: &str) -> Result<()>;
    fn session_exists(&self, session_id: &str) -> Result<bool>;
    fn session_in_profile(&self, profile_id: &str, session_id: &str) -> Result<bool>;
    fn append_message(&self, session_id: &str, msg: &Message) -> Result<i64>;
    fn append_messages(&self, session_id: &str, msgs: &[Message]) -> Result<()>;
    fn load_messages(&self, session_id: &str) -> Result<Vec<Message>>;
    fn record_tool_call(
        &self,
        session_id: &str,
        call: &ToolCall,
        result_content: &str,
        is_error: bool,
    ) -> Result<()>;

    fn add_memory(
        &self,
        profile_id: &str,
        category: &str,
        content: &str,
        source_session_id: Option<&str>,
    ) -> Result<String>;
    fn list_memory(&self, profile_id: &str, limit: usize) -> Result<Vec<MemoryItem>>;
    fn delete_memory(&self, id: &str) -> Result<()>;
    fn search_memory(&self, profile_id: &str, query: &str, limit: usize)
        -> Result<Vec<MemoryItem>>;

    /// Semantic retrieval (Phase 6, ADR-0006 memory seam): local TF-IDF
    /// cosine over the profile's stored memories. No external embedding
    /// service; swapped behind this seam when a vector provider is adopted.
    fn search_memory_semantic(
        &self,
        profile_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryItem>> {
        let corpus = self.list_memory(profile_id, 10_000)?;
        if corpus.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        use std::collections::HashMap;
        let doc_tokens: Vec<Vec<String>> = corpus.iter().map(|m| tokenize(&m.content)).collect();
        let n = corpus.len() as f64;
        let mut df: HashMap<&str, usize> = HashMap::new();
        for toks in &doc_tokens {
            let unique: std::collections::HashSet<&str> = toks.iter().map(|s| s.as_str()).collect();
            for t in unique {
                *df.entry(t).or_insert(0) += 1;
            }
        }
        let idf = |t: &str| -> f64 {
            let d = df.get(t).copied().unwrap_or(0) as f64;
            (1.0 + n / (1.0 + d)).ln()
        };
        let vector = |toks: &[String]| -> HashMap<String, f64> {
            let mut tf: HashMap<String, f64> = HashMap::new();
            for t in toks {
                *tf.entry(t.clone()).or_insert(0.0) += 1.0;
            }
            tf.into_iter()
                .map(|(t, c)| {
                    let w = (1.0 + c.ln()) * idf(&t);
                    (t, w)
                })
                .collect()
        };
        let qvec = vector(&tokenize(query));
        let qnorm = qvec.values().map(|v| v * v).sum::<f64>().sqrt();
        if qnorm == 0.0 {
            return Ok(Vec::new());
        }
        let mut scored: Vec<(f64, &MemoryItem)> = Vec::new();
        for (item, toks) in corpus.iter().zip(&doc_tokens) {
            let dvec = vector(toks);
            let dnorm = dvec.values().map(|v| v * v).sum::<f64>().sqrt();
            if dnorm == 0.0 {
                continue;
            }
            let dot: f64 = qvec
                .iter()
                .map(|(t, w)| w * dvec.get(t).copied().unwrap_or(0.0))
                .sum();
            let score = dot / (qnorm * dnorm);
            if score > 0.0 {
                scored.push((score, item));
            }
        }
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });
        Ok(scored
            .into_iter()
            .take(limit)
            .map(|(_, m)| m.clone())
            .collect())
    }

    /// Mode-dispatched retrieval: "keyword" | "semantic" | "hybrid"
    /// (semantic results first, keyword hits fill remaining slots, deduped).
    fn search_memory_mode(
        &self,
        profile_id: &str,
        query: &str,
        limit: usize,
        mode: &str,
    ) -> Result<Vec<MemoryItem>> {
        match mode {
            "semantic" => self.search_memory_semantic(profile_id, query, limit),
            "hybrid" => {
                let mut out = self.search_memory_semantic(profile_id, query, limit)?;
                if out.len() < limit {
                    let seen: std::collections::HashSet<String> =
                        out.iter().map(|m| m.id.clone()).collect();
                    for hit in self.search_memory(profile_id, query, limit)? {
                        if out.len() >= limit {
                            break;
                        }
                        if !seen.contains(&hit.id) {
                            out.push(hit);
                        }
                    }
                }
                Ok(out)
            }
            _ => self.search_memory(profile_id, query, limit),
        }
    }

    fn enqueue_event(
        &self,
        profile_id: &str,
        event_type: &str,
        session_id: Option<&str>,
        payload: serde_json::Value,
    ) -> Result<String>;
    fn list_events(
        &self,
        profile_id: &str,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<OutboxEvent>>;
    fn list_pending_events(&self, profile_id: &str, limit: usize) -> Result<Vec<OutboxEvent>> {
        self.list_events(profile_id, Some("pending"), limit)
    }
    fn mark_event_sent(&self, id: &str) -> Result<()>;
    fn mark_event_failed(&self, id: &str, error: &str) -> Result<i64>;

    fn add_schedule(
        &self,
        profile_id: &str,
        name: &str,
        prompt: &str,
        every_secs: i64,
    ) -> Result<String>;
    fn list_schedules(&self, profile_id: &str) -> Result<Vec<ScheduledJob>>;
    fn claim_due_schedules(&self, profile_id: &str, now_ts: i64) -> Result<Vec<ScheduledJob>>;
    fn delete_schedule(&self, id: &str) -> Result<()>;

    fn record_usage(
        &self,
        session_id: Option<&str>,
        provider: &str,
        model: &str,
        usage: Usage,
    ) -> Result<()>;
    fn total_usage(&self) -> Result<Usage>;

    /// P12.4 `/run` idempotency: atomically claim `(session_id, turn_seq)`.
    /// A completed turn returns its stored JSON result; a live pending claim
    /// returns `InProgress`; stale pending claims (older than
    /// `RUN_TURN_STALE_SECS`) may be reclaimed.
    fn claim_run_turn(&self, session_id: &str, turn_seq: i64, now_ts: i64) -> Result<RunTurnClaim>;
    /// Persist the successful JSON response for a claimed turn.
    fn complete_run_turn(
        &self,
        session_id: &str,
        turn_seq: i64,
        result_json: &str,
        now_ts: i64,
    ) -> Result<()>;
    /// Release a pending claim after a failed turn so retries can execute;
    /// completed results are never removed.
    fn release_run_turn(&self, session_id: &str, turn_seq: i64) -> Result<()>;

    /// Append one security audit event (append-only; returns new row id).
    fn append_audit_event(&self, event: &NewAuditEvent) -> Result<i64>;
    /// List audit events for a profile newest-first with optional filters.
    fn list_audit_log(&self, profile_id: &str, query: &AuditQuery) -> Result<Vec<AuditEntry>>;
    /// Delete audit events for a profile at or before `before_ts` (retention).
    fn prune_audit_log(&self, profile_id: &str, before_ts: i64) -> Result<u64>;
}

impl Storage for SqliteStorage {
    fn backend_name(&self) -> &'static str {
        "sqlite"
    }

    fn create_session(&self, profile_id: &str, title: &str) -> Result<String> {
        self.create_session_impl(profile_id, title)
    }

    fn list_sessions(&self, profile_id: &str) -> Result<Vec<SessionMeta>> {
        self.list_sessions_impl(profile_id)
    }

    fn delete_session(&self, session_id: &str) -> Result<()> {
        self.delete_session_impl(session_id)
    }

    fn session_exists(&self, session_id: &str) -> Result<bool> {
        self.session_exists_impl(session_id)
    }

    fn session_in_profile(&self, profile_id: &str, session_id: &str) -> Result<bool> {
        self.session_in_profile_impl(profile_id, session_id)
    }

    fn append_message(&self, session_id: &str, msg: &Message) -> Result<i64> {
        self.append_message_impl(session_id, msg)
    }

    fn append_messages(&self, session_id: &str, msgs: &[Message]) -> Result<()> {
        self.append_messages_impl(session_id, msgs)
    }

    fn load_messages(&self, session_id: &str) -> Result<Vec<Message>> {
        self.load_messages_impl(session_id)
    }

    fn record_tool_call(
        &self,
        session_id: &str,
        call: &ToolCall,
        result_content: &str,
        is_error: bool,
    ) -> Result<()> {
        self.record_tool_call_impl(session_id, call, result_content, is_error)
    }

    fn add_memory(
        &self,
        profile_id: &str,
        category: &str,
        content: &str,
        source_session_id: Option<&str>,
    ) -> Result<String> {
        self.add_memory_impl(profile_id, category, content, source_session_id)
    }

    fn list_memory(&self, profile_id: &str, limit: usize) -> Result<Vec<MemoryItem>> {
        self.list_memory_impl(profile_id, limit)
    }

    fn delete_memory(&self, id: &str) -> Result<()> {
        self.delete_memory_impl(id)
    }

    fn search_memory(
        &self,
        profile_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryItem>> {
        self.search_memory_impl(profile_id, query, limit)
    }

    fn enqueue_event(
        &self,
        profile_id: &str,
        event_type: &str,
        session_id: Option<&str>,
        payload: serde_json::Value,
    ) -> Result<String> {
        self.enqueue_event_impl(profile_id, event_type, session_id, payload)
    }

    fn list_events(
        &self,
        profile_id: &str,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<OutboxEvent>> {
        self.list_events_impl(profile_id, status, limit)
    }

    fn mark_event_sent(&self, id: &str) -> Result<()> {
        self.mark_event_sent_impl(id)
    }

    fn mark_event_failed(&self, id: &str, error: &str) -> Result<i64> {
        self.mark_event_failed_impl(id, error)
    }

    fn add_schedule(
        &self,
        profile_id: &str,
        name: &str,
        prompt: &str,
        every_secs: i64,
    ) -> Result<String> {
        self.add_schedule_impl(profile_id, name, prompt, every_secs)
    }

    fn list_schedules(&self, profile_id: &str) -> Result<Vec<ScheduledJob>> {
        self.list_schedules_impl(profile_id)
    }

    fn claim_due_schedules(&self, profile_id: &str, now_ts: i64) -> Result<Vec<ScheduledJob>> {
        self.claim_due_schedules_impl(profile_id, now_ts)
    }

    fn delete_schedule(&self, id: &str) -> Result<()> {
        self.delete_schedule_impl(id)
    }

    fn record_usage(
        &self,
        session_id: Option<&str>,
        provider: &str,
        model: &str,
        usage: Usage,
    ) -> Result<()> {
        self.record_usage_impl(session_id, provider, model, usage)
    }

    fn total_usage(&self) -> Result<Usage> {
        self.total_usage_impl()
    }

    fn claim_run_turn(&self, session_id: &str, turn_seq: i64, now_ts: i64) -> Result<RunTurnClaim> {
        self.claim_run_turn_impl(session_id, turn_seq, now_ts)
    }

    fn complete_run_turn(
        &self,
        session_id: &str,
        turn_seq: i64,
        result_json: &str,
        now_ts: i64,
    ) -> Result<()> {
        self.complete_run_turn_impl(session_id, turn_seq, result_json, now_ts)
    }

    fn release_run_turn(&self, session_id: &str, turn_seq: i64) -> Result<()> {
        self.release_run_turn_impl(session_id, turn_seq)
    }

    fn append_audit_event(&self, event: &NewAuditEvent) -> Result<i64> {
        self.append_audit_event_impl(event)
    }

    fn list_audit_log(&self, profile_id: &str, query: &AuditQuery) -> Result<Vec<AuditEntry>> {
        self.list_audit_log_impl(profile_id, query)
    }

    fn prune_audit_log(&self, profile_id: &str, before_ts: i64) -> Result<u64> {
        self.prune_audit_log_impl(profile_id, before_ts)
    }
}

/// Keyword tokenisation shared by memory search backends: split on
/// non-alphanumeric/non-underscore, keep tokens of length >= 3, lowercase.
pub(crate) fn keyword_terms(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| s.len() >= 3)
        .map(|s| s.to_lowercase())
        .collect()
}

fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| s.chars().count() >= 2)
        .map(|s| s.to_lowercase())
        .collect()
}

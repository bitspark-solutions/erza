//! Subagent runner (Phase 11): executes a delegated task in an isolated child
//! session using the same provider/registry/storage, narrowed tools, bounded
//! budget, and propagated cancellation; only the summary returns to the parent.

use crate::error::AgentError;
use crate::loop_engine::AgentLoop;
use crate::prompt::ContextBuilder;
use async_trait::async_trait;
use erza_core::redact::redact_secrets;
use erza_llm::LlmProvider;
use erza_storage::{NewAuditEvent, Storage};
use erza_tools::{
    SubagentError, SubagentRequest, SubagentResult, SubagentRunner, ToolContext, ToolRegistry,
};
use std::sync::Arc;
use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct SubagentOptions {
    pub profile_id: String,
    pub max_turns: usize,
    pub max_tool_calls: usize,
    pub max_tokens: u32,
    pub temperature: Option<f64>,
    pub memory_search_mode: String,
    pub prompt_cache_key: Option<String>,
    /// Runner-owned timeout, slightly below the tool dispatch timeout so the
    /// runner can emit `subagent.complete` and return the child session id.
    pub run_timeout_secs: u64,
}

/// Emits a completion audit row if the runner future is dropped before it can
/// finish normally (e.g. the parent request/future is cancelled).
struct CompletionGuard<'a> {
    runner: &'a AgentSubagentRunner,
    child_session_id: String,
    parent_session_id: Option<String>,
    completed: bool,
}

impl Drop for CompletionGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.runner.emit_complete(
                &self.child_session_id,
                serde_json::json!({
                    "parent_session_id": self.parent_session_id,
                    "child_session_id": self.child_session_id,
                    "error": true,
                    "message": "subagent cancelled: parent future dropped",
                }),
            );
        }
    }
}

pub struct AgentSubagentRunner {
    provider: Arc<dyn LlmProvider>,
    registry: Arc<ToolRegistry>,
    storage: Arc<dyn Storage>,
    context: ContextBuilder,
    base_tool_ctx: ToolContext,
    options: SubagentOptions,
}

impl AgentSubagentRunner {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        provider: Arc<dyn LlmProvider>,
        registry: Arc<ToolRegistry>,
        storage: Arc<dyn Storage>,
        context: ContextBuilder,
        base_tool_ctx: ToolContext,
        options: SubagentOptions,
    ) -> Self {
        Self {
            provider,
            registry,
            storage,
            context,
            base_tool_ctx,
            options,
        }
    }

    fn preview(task: &str) -> String {
        let single = task.split_whitespace().collect::<Vec<_>>().join(" ");
        let redacted = redact_secrets(&single);
        redacted.chars().take(60).collect()
    }

    fn title_from_preview(preview: &str) -> String {
        if preview.trim().is_empty() {
            "subagent: task".to_string()
        } else {
            format!("subagent: {preview}")
        }
    }

    fn emit_complete(&self, child_session_id: &str, detail: serde_json::Value) {
        let _ = self.storage.append_audit_event(
            &NewAuditEvent::new(self.options.profile_id.as_str(), "subagent.complete")
                .session(child_session_id.to_string())
                .tool("delegate_task", None)
                .detail(detail),
        );
    }
}

#[async_trait]
impl SubagentRunner for AgentSubagentRunner {
    async fn run(
        &self,
        request: SubagentRequest,
        cancel: Option<watch::Receiver<bool>>,
    ) -> std::result::Result<SubagentResult, SubagentError> {
        let parent_session_id = request.parent_session_id.clone();
        let preview = Self::preview(&request.task);
        let title = Self::title_from_preview(&preview);
        let max_turns = request
            .max_turns
            .unwrap_or(self.options.max_turns)
            .clamp(1, self.options.max_turns.max(1));
        let max_tool_calls = request
            .max_tool_calls
            .unwrap_or(self.options.max_tool_calls)
            .clamp(1, self.options.max_tool_calls.max(1));

        let child_session_id = match self
            .storage
            .create_session(&self.options.profile_id, &title)
        {
            Ok(id) => id,
            Err(e) => {
                return Err(SubagentError::new(
                    format!("creating subagent session: {e}"),
                    None,
                ));
            }
        };

        let redacted_allowed_tools: Option<Vec<String>> =
            request.allowed_tools.as_ref().map(|list| {
                list.iter()
                    .map(|name| redact_secrets(name))
                    .collect::<Vec<_>>()
            });
        let redacted_denied_tools: Vec<String> = request
            .denied_tools
            .iter()
            .map(|name| redact_secrets(name))
            .collect();
        let _ = self.storage.append_audit_event(
            &NewAuditEvent::new(self.options.profile_id.as_str(), "subagent.start")
                .session(child_session_id.clone())
                .tool("delegate_task", None)
                .detail(serde_json::json!({
                    "parent_session_id": parent_session_id,
                    "task_preview": preview,
                    "max_turns": max_turns,
                    "max_tool_calls": max_tool_calls,
                    "allowed_tools": redacted_allowed_tools,
                    "denied_tools": redacted_denied_tools,
                })),
        );

        let mut completion_guard = CompletionGuard {
            runner: self,
            child_session_id: child_session_id.clone(),
            parent_session_id: parent_session_id.clone(),
            completed: false,
        };
        let child_ctx = self
            .base_tool_ctx
            .subagent_context(request.allowed_tools.clone(), request.denied_tools.clone());
        let mut child = AgentLoop::new(
            self.provider.clone(),
            self.registry.clone(),
            self.storage.clone(),
            self.context.clone(),
            child_ctx,
            self.options.profile_id.clone(),
            max_turns,
            max_tool_calls,
            false,
            self.options.max_tokens,
            self.options.temperature,
        );
        child.set_memory_search_mode(self.options.memory_search_mode.clone());
        child.set_prompt_cache_key(self.options.prompt_cache_key.clone());

        let timeout_secs = self.options.run_timeout_secs.max(1);
        let outcome = tokio::select! {
            result = child.run_turn(&child_session_id, &request.task, None, cancel) => result,
            _ = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs)) => {
                let message = format!("subagent timed out after {timeout_secs}s");
                let safe_message: String = redact_secrets(&message).chars().take(500).collect();
                self.emit_complete(
                    &child_session_id,
                    serde_json::json!({
                        "parent_session_id": parent_session_id,
                        "child_session_id": child_session_id.clone(),
                        "error": true,
                        "message": safe_message,
                    }),
                );
                completion_guard.completed = true;
                return Err(SubagentError::new(message, Some(child_session_id)));
            }
        };
        match outcome {
            Ok(out) => {
                self.emit_complete(
                    &child_session_id,
                    serde_json::json!({
                        "parent_session_id": parent_session_id,
                        "child_session_id": child_session_id,
                        "error": false,
                        "turns_used": out.turns_used,
                        "tool_calls_made": out.tool_calls_made,
                        "prompt_tokens": out.usage.prompt_tokens,
                        "completion_tokens": out.usage.completion_tokens,
                    }),
                );
                completion_guard.completed = true;
                Ok(SubagentResult {
                    child_session_id,
                    final_text: out.final_text,
                    turns_used: out.turns_used,
                    tool_calls_made: out.tool_calls_made,
                    prompt_tokens: out.usage.prompt_tokens,
                    completion_tokens: out.usage.completion_tokens,
                })
            }
            Err(err) => {
                let message = match err {
                    AgentError::Cancelled => "subagent cancelled".to_string(),
                    other => other.to_string(),
                };
                let safe_message: String = redact_secrets(&message).chars().take(500).collect();
                self.emit_complete(
                    &child_session_id,
                    serde_json::json!({
                        "parent_session_id": parent_session_id,
                        "child_session_id": child_session_id,
                        "error": true,
                        "message": safe_message,
                    }),
                );
                completion_guard.completed = true;
                Err(SubagentError::new(message, Some(child_session_id)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loop_engine::AgentLoop;
    use crate::prompt::ContextBuilder;
    use erza_core::Role;
    use erza_llm::{CompletionRequest, CompletionResponse, LlmProvider, MockProvider};
    use erza_storage::{AuditQuery, SqliteStorage, Storage};
    use erza_tools::{default_registry, SubagentRequest, SubagentRunner, ToolContext};
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    fn temp_ws(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "erza-subagent-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn options(max_turns: usize, max_tool_calls: usize) -> SubagentOptions {
        SubagentOptions {
            profile_id: "erza".into(),
            max_turns,
            max_tool_calls,
            max_tokens: 1024,
            temperature: None,
            memory_search_mode: "keyword".into(),
            prompt_cache_key: None,
            run_timeout_secs: 5,
        }
    }

    struct HangingProvider {
        started: Option<Arc<tokio::sync::Notify>>,
    }

    #[async_trait::async_trait]
    impl LlmProvider for HangingProvider {
        fn name(&self) -> &str {
            "hang"
        }
        fn model(&self) -> &str {
            "hang-model"
        }
        async fn complete(
            &self,
            _req: CompletionRequest,
        ) -> erza_llm::error::Result<CompletionResponse> {
            if let Some(started) = &self.started {
                started.notify_one();
            }
            std::future::pending::<()>().await;
            unreachable!()
        }
        async fn stream(
            &self,
            _req: CompletionRequest,
        ) -> erza_llm::error::Result<erza_llm::provider::EventStream> {
            unreachable!("hanging provider is non-streaming")
        }
    }

    fn request(task: &str, max_turns: Option<usize>) -> SubagentRequest {
        SubagentRequest {
            parent_session_id: Some("parent-1".into()),
            task: task.into(),
            max_turns,
            max_tool_calls: None,
            allowed_tools: None,
            denied_tools: vec![],
        }
    }

    #[tokio::test]
    async fn parent_delegates_child_runs_isolated_and_audit_lineage_holds() {
        let ws = temp_ws("delegate");
        let provider = Arc::new(MockProvider::new(vec![
            MockProvider::tool_call_response(
                "delegate_task",
                json!({"task": "child task", "max_turns": 99}),
            ),
            MockProvider::text_response("child answer"),
            MockProvider::text_response("parent done"),
        ]));
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let registry = Arc::new(default_registry());
        let context = ContextBuilder::new("You are Erza.".into(), vec![], 4000);
        let base_ctx = ToolContext::new(ws.clone(), true);
        let runner = Arc::new(AgentSubagentRunner::new(
            provider.clone(),
            registry.clone(),
            storage.clone(),
            context.clone(),
            base_ctx.clone(),
            options(2, 3),
        ));
        let parent_ctx = base_ctx.with_subagent_runner(runner);
        let parent = AgentLoop::new(
            provider,
            registry,
            storage.clone(),
            context,
            parent_ctx,
            "erza".into(),
            4,
            4,
            false,
            1024,
            None,
        );
        let sid = storage.create_session("erza", "parent task").unwrap();
        let out = parent
            .run_turn(&sid, "please delegate", None, None)
            .await
            .unwrap();
        assert_eq!(out.final_text, "parent done");

        let sessions = storage.list_sessions("erza").unwrap();
        assert_eq!(sessions.len(), 2, "parent + child sessions");
        let child = sessions.iter().find(|s| s.id != sid).unwrap();
        assert!(
            child.title.starts_with("subagent: child task"),
            "title: {}",
            child.title
        );
        let child_msgs = storage.load_messages(&child.id).unwrap();
        assert_eq!(child_msgs.len(), 2);
        assert_eq!(child_msgs[0].role, Role::User);
        assert_eq!(child_msgs[0].content.as_deref(), Some("child task"));
        assert_eq!(child_msgs[1].content.as_deref(), Some("child answer"));
        assert!(
            !child_msgs
                .iter()
                .any(|m| m.content.as_deref() == Some("please delegate")),
            "child must not see parent transcript"
        );

        let parent_msgs = storage.load_messages(&sid).unwrap();
        let tool_result = parent_msgs
            .iter()
            .find(|m| m.role == Role::Tool)
            .expect("delegate_task tool result");
        let content = tool_result.content.as_deref().unwrap();
        assert!(
            content.contains(&format!("subagent completed (session {}", child.id)),
            "result: {content}"
        );
        assert!(content.contains("child answer"), "result: {content}");
        assert!(!content.contains("please delegate"));

        let starts = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("subagent.start".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].session_id.as_deref(), Some(child.id.as_str()));
        assert_eq!(starts[0].detail["parent_session_id"], json!(sid));
        assert_eq!(starts[0].detail["max_turns"], json!(2), "clamped to cap");
        let completes = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("subagent.complete".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        assert_eq!(completes.len(), 1);
        assert_eq!(completes[0].detail["error"], json!(false));
        assert_eq!(completes[0].detail["parent_session_id"], json!(sid));
        assert_eq!(completes[0].detail["child_session_id"], json!(child.id));

        let events = storage.list_events("erza", None, 100).unwrap();
        assert!(events.iter().any(|e| {
            e.session_id.as_deref() == Some(child.id.as_str()) && e.event_type == "session.created"
        }));
        assert!(events.iter().any(|e| {
            e.session_id.as_deref() == Some(child.id.as_str()) && e.event_type == "run.completed"
        }));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn child_cannot_delegate_recursively() {
        let ws = temp_ws("nested");
        let provider = Arc::new(MockProvider::new(vec![
            MockProvider::tool_call_response("delegate_task", json!({"task": "child task"})),
            MockProvider::tool_call_response("delegate_task", json!({"task": "nested"})),
            MockProvider::text_response("child final after denied"),
            MockProvider::text_response("parent final"),
        ]));
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let registry = Arc::new(default_registry());
        let context = ContextBuilder::new("You are Erza.".into(), vec![], 4000);
        let base_ctx = ToolContext::new(ws.clone(), true);
        let runner = Arc::new(AgentSubagentRunner::new(
            provider.clone(),
            registry.clone(),
            storage.clone(),
            context.clone(),
            base_ctx.clone(),
            options(3, 3),
        ));
        let parent = AgentLoop::new(
            provider,
            registry,
            storage.clone(),
            context,
            base_ctx.with_subagent_runner(runner),
            "erza".into(),
            4,
            4,
            false,
            1024,
            None,
        );
        let sid = storage.create_session("erza", "parent").unwrap();
        let out = parent.run_turn(&sid, "delegate", None, None).await.unwrap();
        assert_eq!(out.final_text, "parent final");
        let sessions = storage.list_sessions("erza").unwrap();
        assert_eq!(sessions.len(), 2, "no grandchild session");
        let child = sessions.iter().find(|s| s.id != sid).unwrap();
        let child_msgs = storage.load_messages(&child.id).unwrap();
        let tool_error = child_msgs
            .iter()
            .find(|m| m.role == Role::Tool)
            .expect("child tool result");
        assert!(
            tool_error
                .content
                .as_deref()
                .unwrap_or("")
                .contains("not available"),
            "child delegate should be rejected: {:?}",
            tool_error.content
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn cancellation_keeps_child_session_and_emits_error_audit() {
        let ws = temp_ws("cancel");
        let provider = Arc::new(MockProvider::new(vec![MockProvider::text_response(
            "never",
        )]));
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let runner = AgentSubagentRunner::new(
            provider,
            Arc::new(default_registry()),
            storage.clone(),
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(ws.clone(), true),
            options(2, 2),
        );
        let (_tx, rx) = tokio::sync::watch::channel(true);
        let err = runner
            .run(request("cancel me", None), Some(rx))
            .await
            .unwrap_err();
        assert_eq!(err.message, "subagent cancelled");
        let child_id = err.child_session_id.expect("child id");
        assert!(storage.session_exists(&child_id).unwrap());
        assert!(storage.load_messages(&child_id).unwrap().is_empty());
        let complete = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("subagent.complete".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0].detail["error"], json!(true));
        assert_eq!(complete[0].detail["message"], json!("subagent cancelled"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn storage_failure_returns_error_without_child_id() {
        let ws = temp_ws("storage-fail");
        let provider = Arc::new(MockProvider::new(vec![MockProvider::text_response("nope")]));
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let mut opts = options(2, 2);
        opts.profile_id = "missing-profile".into();
        let runner = AgentSubagentRunner::new(
            provider,
            Arc::new(default_registry()),
            storage,
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(ws.clone(), true),
            opts,
        );
        let err = runner.run(request("work", None), None).await.unwrap_err();
        assert!(
            err.message.contains("creating subagent session"),
            "err: {}",
            err.message
        );
        assert!(err.child_session_id.is_none());
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn start_audit_redacts_secret_shaped_tool_names() {
        let ws = temp_ws("audit-redact");
        let provider = Arc::new(MockProvider::new(vec![MockProvider::text_response("ok")]));
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let runner = AgentSubagentRunner::new(
            provider,
            Arc::new(default_registry()),
            storage.clone(),
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(ws.clone(), true),
            options(2, 2),
        );
        let secret = "sk-1234567890abcdefghijklmnop";
        let req = SubagentRequest {
            parent_session_id: Some("parent-1".into()),
            task: "do work".into(),
            max_turns: None,
            max_tool_calls: None,
            allowed_tools: Some(vec!["read_file".into(), secret.into()]),
            denied_tools: vec!["write_file".into(), secret.into()],
        };
        runner.run(req, None).await.unwrap();
        let starts = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("subagent.start".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        let detail = starts[0].detail.to_string();
        assert!(
            !detail.contains(secret),
            "subagent.start detail leaked secret: {detail}"
        );
        assert!(
            detail.contains("[REDACTED]"),
            "expected redaction marker: {detail}"
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn runner_timeout_keeps_child_session_and_emits_complete() {
        let ws = temp_ws("timeout");
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let mut opts = options(2, 2);
        opts.run_timeout_secs = 1;
        let runner = AgentSubagentRunner::new(
            Arc::new(HangingProvider { started: None }),
            Arc::new(default_registry()),
            storage.clone(),
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(ws.clone(), true),
            opts,
        );
        let started = std::time::Instant::now();
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            runner.run(request("hang", None), None),
        )
        .await
        .expect("runner must enforce its own timeout")
        .unwrap_err();
        assert!(
            started.elapsed() >= Duration::from_millis(900),
            "runner returned before its timeout: {:?}",
            started.elapsed()
        );
        assert_eq!(err.message, "subagent timed out after 1s");
        let child_id = err.child_session_id.expect("child id on timeout");
        assert!(storage.session_exists(&child_id).unwrap());
        let complete = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("subagent.complete".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0].session_id.as_deref(), Some(child_id.as_str()));
        assert_eq!(complete[0].detail["error"], json!(true));
        assert!(
            complete[0].detail["message"]
                .as_str()
                .unwrap_or("")
                .contains("timed out"),
            "detail: {}",
            complete[0].detail
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn dropping_runner_future_emits_complete_error_audit() {
        let ws = temp_ws("dropped");
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let started = Arc::new(tokio::sync::Notify::new());
        let mut opts = options(2, 2);
        opts.run_timeout_secs = 60;
        let runner = Arc::new(AgentSubagentRunner::new(
            Arc::new(HangingProvider {
                started: Some(started.clone()),
            }),
            Arc::new(default_registry()),
            storage.clone(),
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(ws.clone(), true),
            opts,
        ));
        let r2 = runner.clone();
        let h = tokio::spawn(async move { r2.run(request("hang", None), None).await });
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .expect("child provider should start");
        h.abort();
        let _ = h.await;
        let complete = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("subagent.complete".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        assert_eq!(complete.len(), 1, "drop guard must complete audit");
        assert!(complete[0].session_id.is_some());
        assert_eq!(complete[0].detail["error"], json!(true));
        assert!(
            complete[0].detail["message"]
                .as_str()
                .unwrap_or("")
                .contains("dropped"),
            "detail: {}",
            complete[0].detail
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn title_preview_normalizes_newlines_and_redacts_secrets() {
        let ws = temp_ws("title");
        let provider = Arc::new(MockProvider::new(vec![MockProvider::text_response("ok")]));
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let runner = AgentSubagentRunner::new(
            provider,
            Arc::new(default_registry()),
            storage.clone(),
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(ws.clone(), true),
            options(2, 2),
        );
        let secret = "sk-1234567890abcdefghijklmnop";
        let task = format!("line one\nline two {secret}");
        let result = runner.run(request(&task, None), None).await.unwrap();
        let sessions = storage.list_sessions("erza").unwrap();
        let child = sessions
            .iter()
            .find(|s| s.id == result.child_session_id)
            .unwrap();
        assert!(!child.title.contains('\n'), "title: {}", child.title);
        assert!(
            !child.title.contains(secret),
            "title leaked: {}",
            child.title
        );
        assert!(
            child.title.starts_with("subagent: line one line two"),
            "title: {}",
            child.title
        );
        let starts = storage
            .list_audit_log(
                "erza",
                &AuditQuery {
                    event_type: Some("subagent.start".into()),
                    ..AuditQuery::default()
                },
            )
            .unwrap();
        let preview = starts[0].detail["task_preview"].as_str().unwrap_or("");
        assert!(!preview.contains(secret), "preview leaked: {preview}");
        assert!(!preview.contains('\n'), "preview newline: {preview}");
        let _ = std::fs::remove_dir_all(&ws);
    }
}

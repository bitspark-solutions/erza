//! Agent execution loop: user input -> context -> provider -> (tools -> provider)*
//! -> final text. Persisted at every step; bounded by max turns / tool calls;
//! cancellable via a watch flag; independent of CLI and concrete providers.

use crate::error::{AgentError, Result};
use crate::prompt::ContextBuilder;
use erza_core::redact::redact_secrets;
use erza_core::{Message, StreamEvent, Usage};
use erza_llm::{collect_stream, CompletionRequest, LlmProvider};
use erza_storage::{NewAuditEvent, Storage};
use erza_tools::{ToolContext, ToolRegistry};
use futures_util::StreamExt;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

pub struct AgentLoop {
    provider: Arc<dyn LlmProvider>,
    registry: Arc<ToolRegistry>,
    storage: Arc<dyn Storage>,
    context: ContextBuilder,
    tool_ctx: ToolContext,
    profile_id: String,
    max_turns: usize,
    max_tool_calls_per_turn: usize,
    streaming: bool,
    max_tokens: u32,
    temperature: Option<f64>,
    memory_search_mode: String,
    prompt_cache_key: Option<String>,
}

/// Resolve once the watch flag is `true`. Checks the current value first so a
/// cancellation sent before the receiver was cloned is never missed.
async fn wait_for_cancel(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            // Sender dropped without cancelling: never resolve.
            std::future::pending::<()>().await;
        }
    }
}

#[derive(Debug, Clone)]
pub struct TurnOutcome {
    pub final_text: String,
    pub usage: Usage,
    pub turns_used: usize,
    pub tool_calls_made: usize,
    pub finish_reason: Option<String>,
}

impl AgentLoop {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        provider: Arc<dyn LlmProvider>,
        registry: Arc<ToolRegistry>,
        storage: Arc<dyn Storage>,
        context: ContextBuilder,
        tool_ctx: ToolContext,
        profile_id: String,
        max_turns: usize,
        max_tool_calls_per_turn: usize,
        streaming: bool,
        max_tokens: u32,
        temperature: Option<f64>,
    ) -> Self {
        Self {
            provider,
            registry,
            storage,
            context,
            tool_ctx,
            profile_id,
            max_turns,
            max_tool_calls_per_turn,
            streaming,
            max_tokens,
            temperature,
            memory_search_mode: "keyword".to_string(),
            prompt_cache_key: None,
        }
    }

    /// Memory retrieval mode: "keyword" | "semantic" | "hybrid" (Phase 6).
    pub fn set_memory_search_mode(&mut self, mode: impl Into<String>) {
        self.memory_search_mode = mode.into();
    }

    /// Stable prompt-cache key sent with every request when caching is
    /// enabled in config; `None` disables the hint (Phase 6).
    pub fn set_prompt_cache_key(&mut self, key: Option<String>) {
        self.prompt_cache_key = key;
    }

    fn check_cancelled(&self, cancel: &Option<watch::Receiver<bool>>) -> Result<()> {
        if let Some(rx) = cancel {
            if *rx.borrow() {
                return Err(AgentError::Cancelled);
            }
        }
        Ok(())
    }

    /// Run one user turn to completion. Streaming deltas (if enabled) are
    /// forwarded to `events`; the full final text is always in the outcome.
    pub async fn run_turn(
        &self,
        session_id: &str,
        user_input: &str,
        events: Option<mpsc::Sender<StreamEvent>>,
        cancel: Option<watch::Receiver<bool>>,
    ) -> Result<TurnOutcome> {
        if user_input.trim().is_empty() {
            return Err(AgentError::InvalidInput("user input is empty".into()));
        }
        self.check_cancelled(&cancel)?;
        if !self
            .storage
            .session_exists(session_id)
            .map_err(|e| AgentError::Storage(e.to_string()))?
        {
            return Err(AgentError::InvalidInput(format!(
                "session not found: {session_id}"
            )));
        }
        self.storage
            .append_message(session_id, &Message::user(user_input))
            .map_err(|e| AgentError::Storage(e.to_string()))?;

        let mut total_usage = Usage::default();
        let mut tool_calls_made = 0usize;
        let tools = self.registry.model_definitions(&self.tool_ctx);

        for turn in 1..=self.max_turns {
            self.check_cancelled(&cancel)?;
            let history = self
                .storage
                .load_messages(session_id)
                .map_err(|e| AgentError::Storage(e.to_string()))?;
            // History for context excludes nothing: ContextBuilder applies the budget.
            let memory_hits = self
                .storage
                .search_memory_mode(&self.profile_id, user_input, 5, &self.memory_search_mode)
                .unwrap_or_default();
            let mut messages = self.context.build(&history, &memory_hits);

            let req = CompletionRequest {
                messages: std::mem::take(&mut messages),
                tools: tools.clone(),
                max_tokens: self.max_tokens,
                temperature: self.temperature,
                prompt_cache_key: self.prompt_cache_key.clone(),
            };

            let response = if self.streaming {
                let stream = self
                    .provider
                    .stream(req)
                    .await
                    .map_err(|e| AgentError::Provider(e.to_string()))?;
                // Forward events while collecting; honour cancellation between
                // events and while waiting on a stalled stream.
                let mut forwarded = Vec::new();
                let mut s = Box::pin(stream);
                loop {
                    self.check_cancelled(&cancel)?;
                    let next = match &cancel {
                        Some(rx) => {
                            let mut rx = rx.clone();
                            tokio::select! {
                                ev = s.next() => ev,
                                _ = wait_for_cancel(&mut rx) => return Err(AgentError::Cancelled),
                            }
                        }
                        None => s.next().await,
                    };
                    let Some(ev) = next else { break };
                    let ev = ev.map_err(|e| AgentError::Provider(e.to_string()))?;
                    if let Some(tx) = &events {
                        let _ = tx.send(ev.clone()).await;
                    }
                    forwarded.push(Ok(ev));
                }
                collect_stream(Box::pin(futures_util::stream::iter(forwarded)))
                    .await
                    .map_err(|e| AgentError::Provider(e.to_string()))?
            } else {
                match &cancel {
                    Some(rx) => {
                        let mut rx = rx.clone();
                        tokio::select! {
                            r = self.provider.complete(req) => r.map_err(|e| AgentError::Provider(e.to_string()))?,
                            _ = wait_for_cancel(&mut rx) => return Err(AgentError::Cancelled),
                        }
                    }
                    None => self
                        .provider
                        .complete(req)
                        .await
                        .map_err(|e| AgentError::Provider(e.to_string()))?,
                }
            };

            if let Some(u) = response.usage {
                total_usage.add(u);
                let _ = self.storage.record_usage(
                    Some(session_id),
                    self.provider.name(),
                    self.provider.model(),
                    u,
                );
            }

            let assistant_msg = response.message.clone();
            self.storage
                .append_message(session_id, &assistant_msg)
                .map_err(|e| AgentError::Storage(e.to_string()))?;

            if assistant_msg.tool_calls.is_empty() {
                let text = assistant_msg.content.clone().unwrap_or_default();
                // Outbox (Phase 10): run.completed with metadata only
                // (no prompt/response content leaves via events).
                let _ = self.storage.enqueue_event(
                    &self.profile_id,
                    "run.completed",
                    Some(session_id),
                    serde_json::json!({
                        "session_id": session_id,
                        "turns_used": turn,
                        "tool_calls_made": tool_calls_made,
                        "prompt_tokens": total_usage.prompt_tokens,
                        "completion_tokens": total_usage.completion_tokens,
                        "total_tokens": total_usage.total_tokens,
                    }),
                );
                return Ok(TurnOutcome {
                    final_text: text,
                    usage: total_usage,
                    turns_used: turn,
                    tool_calls_made,
                    finish_reason: response.finish_reason,
                });
            }

            // Tool-call cycle with a hard per-turn cap (loop protection).
            if tool_calls_made + assistant_msg.tool_calls.len() > self.max_tool_calls_per_turn {
                return Err(AgentError::MaxToolCallsExceeded(
                    self.max_tool_calls_per_turn,
                ));
            }
            for call in &assistant_msg.tool_calls {
                self.check_cancelled(&cancel)?;
                tracing::info!(tool = %call.name, call_id = %call.id, "executing tool");
                let mut call_ctx = self.tool_ctx.clone();
                call_ctx.current_session_id = Some(session_id.to_string());
                call_ctx.cancel = cancel.clone();
                let out = self
                    .registry
                    .dispatch(&call.name, &call.arguments, &call_ctx)
                    .await;
                tool_calls_made += 1;
                let _ = self
                    .storage
                    .record_tool_call(session_id, call, &out.content, out.is_error);
                let arguments_summary: String = redact_secrets(&call.arguments.to_string())
                    .chars()
                    .take(300)
                    .collect();
                let _ = self.storage.append_audit_event(
                    &NewAuditEvent::new(self.profile_id.as_str(), "tool.call")
                        .session(session_id)
                        .tool(call.name.clone(), Some(call.id.clone()))
                        .detail(serde_json::json!({
                            "is_error": out.is_error,
                            "arguments_summary": arguments_summary,
                        })),
                );
                self.storage
                    .append_message(
                        session_id,
                        &Message::tool_result(&call.id, &call.name, out.content),
                    )
                    .map_err(|e| AgentError::Storage(e.to_string()))?;
            }
            // loop: model sees tool results next turn
        }
        Err(AgentError::MaxTurnsExceeded(self.max_turns))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::discover_skills;
    use erza_llm::{CompletionResponse, MockProvider};
    use erza_storage::SqliteStorage;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;
    use tokio::sync::Notify;

    fn make_agent(
        provider: Arc<dyn LlmProvider>,
        workspace: PathBuf,
        max_turns: usize,
        max_tool_calls_per_turn: usize,
        streaming: bool,
    ) -> (AgentLoop, Arc<dyn Storage>, String) {
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let sid = storage.create_session("erza", "test").unwrap();
        let _ = discover_skills(PathBuf::new().as_path());
        let agent = AgentLoop::new(
            provider,
            Arc::new(erza_tools::default_registry()),
            storage.clone(),
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(workspace, false),
            "erza".into(),
            max_turns,
            max_tool_calls_per_turn,
            streaming,
            1024,
            None,
        );
        (agent, storage, sid)
    }

    fn make_loop(
        script: Vec<CompletionResponse>,
        workspace: PathBuf,
    ) -> (AgentLoop, Arc<dyn Storage>, String) {
        make_agent(Arc::new(MockProvider::new(script)), workspace, 6, 8, false)
    }

    /// Test-only streaming provider whose events are pushed by the test through
    /// a channel, so cancellation can be exercised while the stream is stalled.
    struct ChannelStreamProvider {
        rx: Mutex<Option<mpsc::Receiver<erza_llm::error::Result<StreamEvent>>>>,
    }

    #[async_trait::async_trait]
    impl LlmProvider for ChannelStreamProvider {
        fn name(&self) -> &str {
            "test-stream"
        }
        fn model(&self) -> &str {
            "test-model"
        }
        async fn complete(
            &self,
            _req: CompletionRequest,
        ) -> erza_llm::error::Result<CompletionResponse> {
            unreachable!("this provider is only driven through stream()")
        }
        async fn stream(
            &self,
            _req: CompletionRequest,
        ) -> erza_llm::error::Result<erza_llm::provider::EventStream> {
            let rx = self
                .rx
                .lock()
                .unwrap()
                .take()
                .expect("stream() called more than once");
            let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|item| (item, rx))
            });
            Ok(Box::pin(stream))
        }
    }

    /// Test-only non-streaming provider that blocks in `complete()` until the
    /// surrounding `run_turn` future is cancelled.
    struct BlockingProvider {
        started: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl LlmProvider for BlockingProvider {
        fn name(&self) -> &str {
            "blocking"
        }
        fn model(&self) -> &str {
            "blocking-model"
        }
        async fn complete(
            &self,
            _req: CompletionRequest,
        ) -> erza_llm::error::Result<CompletionResponse> {
            self.started.notify_one();
            std::future::pending::<erza_llm::error::Result<CompletionResponse>>().await
        }
        async fn stream(
            &self,
            _req: CompletionRequest,
        ) -> erza_llm::error::Result<erza_llm::provider::EventStream> {
            unreachable!("this provider is only driven through complete()")
        }
    }

    #[tokio::test]
    async fn completes_plain_turn_and_persists() {
        let ws = std::env::temp_dir();
        let (agent, storage, sid) =
            make_loop(vec![MockProvider::text_response("hello from mock")], ws);
        let out = agent.run_turn(&sid, "hi", None, None).await.unwrap();
        assert_eq!(out.final_text, "hello from mock");
        let msgs = storage.load_messages(&sid).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].content.as_deref(), Some("hi"));
        assert_eq!(msgs[1].content.as_deref(), Some("hello from mock"));
    }

    #[tokio::test]
    async fn runs_tool_cycle_then_final_text() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let ws =
            std::env::temp_dir().join(format!("erza-loop-test-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("note.txt"), "loop-test-marker").unwrap();
        let (agent, storage, sid) = make_loop(
            vec![
                MockProvider::tool_call_response(
                    "read_file",
                    serde_json::json!({"path": "note.txt"}),
                ),
                MockProvider::text_response("I read the note."),
            ],
            ws.clone(),
        );
        let out = agent
            .run_turn(&sid, "read the note", None, None)
            .await
            .unwrap();
        assert_eq!(out.final_text, "I read the note.");
        assert_eq!(out.tool_calls_made, 1);
        let msgs = storage.load_messages(&sid).unwrap();
        assert!(msgs
            .iter()
            .any(|m| m.role == erza_core::Role::Tool
                && m.content.as_deref() == Some("loop-test-marker")));
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn tool_cycle_appends_redacted_audit_event() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let ws =
            std::env::temp_dir().join(format!("erza-loop-audit-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("note.txt"), "audit-marker").unwrap();
        let secret = "sk-1234567890abcdefghijklmnop";
        let (agent, storage, sid) = make_loop(
            vec![
                MockProvider::tool_call_response(
                    "read_file",
                    serde_json::json!({"path": "note.txt", "note": secret}),
                ),
                MockProvider::text_response("done"),
            ],
            ws.clone(),
        );
        let out = agent.run_turn(&sid, "read it", None, None).await.unwrap();
        assert_eq!(out.tool_calls_made, 1);
        let rows = storage
            .list_audit_log("erza", &erza_storage::AuditQuery::default())
            .unwrap();
        assert_eq!(rows.len(), 1, "expected one audit row: {rows:?}");
        let row = &rows[0];
        assert_eq!(row.event_type, "tool.call");
        assert_eq!(row.tool_name.as_deref(), Some("read_file"));
        assert_eq!(row.call_id.as_deref(), Some("mock-call-1"));
        assert_eq!(row.session_id.as_deref(), Some(sid.as_str()));
        assert_eq!(row.detail["is_error"], serde_json::json!(false));
        let summary = row.detail["arguments_summary"].as_str().unwrap_or("");
        assert!(
            !summary.contains(secret),
            "audit summary leaked secret: {summary}"
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[tokio::test]
    async fn streaming_turn_forwards_events_and_completes() {
        let ws = std::env::temp_dir();
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let sid = storage.create_session("erza", "stream").unwrap();
        let provider: Arc<dyn LlmProvider> =
            Arc::new(MockProvider::new(vec![MockProvider::text_response(
                "streamed!",
            )]));
        let agent = AgentLoop::new(
            provider,
            Arc::new(erza_tools::default_registry()),
            storage.clone(),
            ContextBuilder::new("sys".into(), vec![], 4000),
            ToolContext::new(ws, false),
            "erza".into(),
            4,
            4,
            true,
            1024,
            None,
        );
        let (tx, mut rx) = mpsc::channel::<StreamEvent>(16);
        let out = agent
            .run_turn(&sid, "stream please", Some(tx), None)
            .await
            .unwrap();
        assert_eq!(out.final_text, "streamed!");
        let mut got_text = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let StreamEvent::TextDelta(t) = ev {
                got_text.push_str(&t);
            }
        }
        assert_eq!(got_text, "streamed!");
    }

    #[tokio::test]
    async fn cancellation_before_start_returns_cancelled_without_appending() {
        let ws = std::env::temp_dir();
        let (agent, storage, sid) = make_loop(vec![MockProvider::text_response("never")], ws);
        let (_tx, rx) = watch::channel(true);
        let err = agent
            .run_turn(&sid, "please do not run", None, Some(rx))
            .await
            .unwrap_err();
        assert!(matches!(&err, AgentError::Cancelled), "unexpected: {err}");
        assert!(
            storage.load_messages(&sid).unwrap().is_empty(),
            "cancelled-before-start turn must not append a user message"
        );
    }

    #[tokio::test]
    async fn streaming_cancellation_between_events_returns_cancelled_promptly() {
        let ws = std::env::temp_dir();
        let (provider_tx, provider_rx) = mpsc::channel(4);
        let provider = Arc::new(ChannelStreamProvider {
            rx: Mutex::new(Some(provider_rx)),
        });
        let (agent, _storage, sid) = make_agent(provider, ws, 4, 4, true);
        provider_tx
            .send(Ok(StreamEvent::TextDelta("partial".into())))
            .await
            .unwrap();

        let (events_tx, mut events_rx) = mpsc::channel::<StreamEvent>(4);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let run = tokio::spawn(async move {
            agent
                .run_turn(&sid, "stream slowly", Some(events_tx), Some(cancel_rx))
                .await
        });

        let first = tokio::time::timeout(Duration::from_secs(2), events_rx.recv())
            .await
            .expect("first streamed event should arrive")
            .expect("event channel open");
        assert_eq!(first, StreamEvent::TextDelta("partial".into()));

        // No further provider events arrive (sender stays alive): cancellation
        // must still abort the stalled stream promptly.
        cancel_tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(2), run)
            .await
            .expect("run_turn must observe cancellation while the stream is stalled")
            .expect("run task join");
        assert!(
            matches!(&outcome, Err(AgentError::Cancelled)),
            "unexpected: {outcome:?}"
        );
        drop(provider_tx);
    }

    #[tokio::test]
    async fn non_streaming_cancellation_race_cancels_inflight_provider() {
        let ws = std::env::temp_dir();
        let started = Arc::new(Notify::new());
        let provider = Arc::new(BlockingProvider {
            started: started.clone(),
        });
        let (agent, _storage, sid) = make_agent(provider, ws, 4, 4, false);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let run = tokio::spawn(async move {
            agent
                .run_turn(&sid, "wait for provider", None, Some(cancel_rx))
                .await
        });

        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .expect("provider complete() should start");
        cancel_tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(2), run)
            .await
            .expect("run_turn must cancel an in-flight non-streaming provider")
            .expect("run task join");
        assert!(
            matches!(&outcome, Err(AgentError::Cancelled)),
            "unexpected: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn wait_for_cancel_resolves_for_already_cancelled_clone() {
        let (tx, rx) = watch::channel(false);
        tx.send(true).unwrap();
        // Clone *after* the send: a naive `changed().await` would miss the
        // already-set flag and hang forever.
        let mut clone = rx.clone();
        tokio::time::timeout(Duration::from_millis(200), wait_for_cancel(&mut clone))
            .await
            .expect("already-cancelled receiver must resolve immediately");
    }

    #[tokio::test]
    async fn max_turns_cap_returns_error() {
        let ws = std::env::temp_dir();
        let script: Vec<_> = (0..5)
            .map(|_| {
                MockProvider::tool_call_response("list_directory", serde_json::json!({"path":"."}))
            })
            .collect();
        let (agent, storage, sid) =
            make_agent(Arc::new(MockProvider::new(script)), ws, 2, 8, false);
        let err = agent
            .run_turn(&sid, "keep calling tools", None, None)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AgentError::MaxTurnsExceeded(2)),
            "unexpected: {err}"
        );
        let msgs = storage.load_messages(&sid).unwrap();
        let assistant_tool_turns = msgs
            .iter()
            .filter(|m| m.role == erza_core::Role::Assistant && !m.tool_calls.is_empty())
            .count();
        assert_eq!(assistant_tool_turns, 2, "loop must stop at max_turns");
    }

    #[tokio::test]
    async fn max_tool_calls_per_turn_cap_returns_error() {
        let ws = std::env::temp_dir();
        let two_calls = CompletionResponse {
            message: erza_core::Message {
                role: erza_core::Role::Assistant,
                content: None,
                tool_calls: vec![
                    erza_core::ToolCall {
                        id: "c1".into(),
                        name: "list_directory".into(),
                        arguments: serde_json::json!({"path":"."}),
                    },
                    erza_core::ToolCall {
                        id: "c2".into(),
                        name: "list_directory".into(),
                        arguments: serde_json::json!({"path":"."}),
                    },
                ],
                tool_call_id: None,
                name: None,
            },
            finish_reason: Some("tool_calls".into()),
            usage: None,
        };
        let (agent, _storage, sid) = make_agent(
            Arc::new(MockProvider::new(vec![two_calls])),
            ws,
            4,
            1,
            false,
        );
        let err = agent
            .run_turn(&sid, "two tool calls", None, None)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AgentError::MaxToolCallsExceeded(1)),
            "unexpected: {err}"
        );
    }
}

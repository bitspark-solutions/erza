//! Agent execution loop: user input -> context -> provider -> (tools -> provider)*
//! -> final text. Persisted at every step; bounded by max turns / tool calls;
//! cancellable via a watch flag; independent of CLI and concrete providers.

use crate::error::{AgentError, Result};
use crate::prompt::ContextBuilder;
use erza_core::{Message, StreamEvent, Usage};
use erza_llm::{collect_stream, CompletionRequest, LlmProvider};
use erza_storage::Storage;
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
                // Forward events while collecting; honour cancellation between events.
                let mut forwarded = Vec::new();
                let mut s = Box::pin(stream);
                while let Some(ev) = s.next().await {
                    self.check_cancelled(&cancel)?;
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
                            _ = rx.changed() => return Err(AgentError::Cancelled),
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
                let out = self
                    .registry
                    .dispatch(&call.name, &call.arguments, &self.tool_ctx)
                    .await;
                tool_calls_made += 1;
                let _ = self
                    .storage
                    .record_tool_call(session_id, call, &out.content, out.is_error);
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
    use erza_llm::MockProvider;
    use erza_storage::SqliteStorage;
    use std::path::PathBuf;

    fn make_loop(
        script: Vec<erza_llm::CompletionResponse>,
        workspace: PathBuf,
    ) -> (AgentLoop, Arc<dyn Storage>, String) {
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let sid = storage.create_session("erza", "test").unwrap();
        let _ = discover_skills(PathBuf::new().as_path());
        let provider: Arc<dyn LlmProvider> = Arc::new(MockProvider::new(script));
        let agent = AgentLoop::new(
            provider,
            Arc::new(erza_tools::default_registry()),
            storage.clone(),
            ContextBuilder::new("You are Erza.".into(), vec![], 4000),
            ToolContext::new(workspace, false),
            "erza".into(),
            6,
            8,
            false,
            1024,
            None,
        );
        (agent, storage, sid)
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
}

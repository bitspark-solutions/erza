//! Mock providers for tests and offline demos. No network, no credentials.

use crate::error::Result;
use crate::provider::{CompletionRequest, CompletionResponse, EventStream, LlmProvider};
use async_trait::async_trait;
use erza_core::{Message, Role, StreamEvent, ToolCall, Usage};
use std::collections::VecDeque;
use std::sync::Mutex;

/// Queue-scripted provider: returns responses in order, then a default echo.
pub struct MockProvider {
    script: Mutex<VecDeque<CompletionResponse>>,
    model: String,
}

impl MockProvider {
    pub fn new(script: Vec<CompletionResponse>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            model: "mock-model".to_string(),
        }
    }

    pub fn text_response(text: impl Into<String>) -> CompletionResponse {
        CompletionResponse {
            message: Message::assistant(text),
            finish_reason: Some("stop".into()),
            usage: Some(Usage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
            }),
        }
    }

    pub fn tool_call_response(
        name: impl Into<String>,
        arguments: serde_json::Value,
    ) -> CompletionResponse {
        CompletionResponse {
            message: Message {
                role: Role::Assistant,
                content: None,
                tool_calls: vec![ToolCall {
                    id: "mock-call-1".to_string(),
                    name: name.into(),
                    arguments,
                }],
                tool_call_id: None,
                name: None,
            },
            finish_reason: Some("tool_calls".into()),
            usage: Some(Usage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
            }),
        }
    }
}

#[async_trait]
impl LlmProvider for MockProvider {
    fn name(&self) -> &str {
        "mock"
    }
    fn model(&self) -> &str {
        &self.model
    }

    async fn complete(&self, req: CompletionRequest) -> Result<CompletionResponse> {
        let _ = req;
        Ok(self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Self::text_response("mock response (script exhausted)")))
    }

    async fn stream(&self, req: CompletionRequest) -> Result<EventStream> {
        let resp = self.complete(req).await?;
        let mut events = Vec::new();
        if let Some(c) = &resp.message.content {
            events.push(StreamEvent::TextDelta(c.clone()));
        }
        for (i, tc) in resp.message.tool_calls.iter().enumerate() {
            events.push(StreamEvent::ToolCallDelta {
                index: i,
                id: Some(tc.id.clone()),
                name: Some(tc.name.clone()),
                arguments_fragment: tc.arguments.to_string(),
            });
        }
        events.push(StreamEvent::Done {
            finish_reason: resp.finish_reason,
            usage: resp.usage,
        });
        Ok(Box::pin(futures_util::stream::iter(
            events.into_iter().map(Ok),
        )))
    }
}

/// Stateless provider for CLI demos/tests: behaviour derives purely from the
/// conversation, so it works across process restarts.
/// - If the last user message contains `TOOL_DEMO` and no tool result exists yet,
///   emits a `list_directory` call for ".".
/// - `WRITE_DEMO` -> `write_file` (scenario-output.txt); `SHELL_DEMO` ->
///   `run_command` whoami (Phase 8 dry-run scenarios); `DELEGATE_DEMO` ->
///   `delegate_task` for "echo child task" with no child tools (Phase 11).
/// - After a tool result, replies with its first line.
/// - Otherwise echoes the last user message.
pub struct EchoMock {
    model: String,
}

impl EchoMock {
    pub fn new() -> Self {
        Self {
            model: "mock-echo".to_string(),
        }
    }
}

impl Default for EchoMock {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LlmProvider for EchoMock {
    fn name(&self) -> &str {
        "mock"
    }
    fn model(&self) -> &str {
        &self.model
    }

    async fn complete(&self, req: CompletionRequest) -> Result<CompletionResponse> {
        // Only tool results *after* the last user message count as "just received"
        // (so resuming an old session with a new prompt echoes normally).
        let last_user_idx = req.messages.iter().rposition(|m| m.role == Role::User);
        let tool_after_last_user = match last_user_idx {
            Some(idx) => req
                .messages
                .iter()
                .skip(idx + 1)
                .any(|m| m.role == Role::Tool),
            None => req.messages.iter().any(|m| m.role == Role::Tool),
        };
        let has_tool_result = tool_after_last_user;
        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .and_then(|m| m.content.clone())
            .unwrap_or_default();
        if last_user.contains("DELEGATE_DEMO") && !has_tool_result {
            return Ok(MockProvider::tool_call_response(
                "delegate_task",
                serde_json::json!({
                    "task": "echo child task",
                    "allowed_tools": [],
                }),
            ));
        }
        if last_user.contains("WRITE_DEMO") && !has_tool_result {
            return Ok(MockProvider::tool_call_response(
                "write_file",
                serde_json::json!({
                    "path": "scenario-output.txt",
                    "content": "written by scenario\n",
                }),
            ));
        }
        if last_user.contains("SHELL_DEMO") && !has_tool_result {
            return Ok(MockProvider::tool_call_response(
                "run_command",
                serde_json::json!({ "command": "whoami", "args": [] }),
            ));
        }
        if last_user.contains("TOOL_DEMO") && !has_tool_result {
            return Ok(MockProvider::tool_call_response(
                "list_directory",
                serde_json::json!({ "path": "." }),
            ));
        }
        if has_tool_result {
            let tool_text = req
                .messages
                .iter()
                .rev()
                .find(|m| m.role == Role::Tool)
                .and_then(|m| m.content.clone())
                .unwrap_or_default();
            let first = tool_text.lines().next().unwrap_or("").to_string();
            return Ok(MockProvider::text_response(format!("tool result: {first}")));
        }
        Ok(MockProvider::text_response(format!("echo: {last_user}")))
    }

    async fn stream(&self, req: CompletionRequest) -> Result<EventStream> {
        let resp = self.complete(req).await?;
        let mut events = Vec::new();
        if let Some(c) = &resp.message.content {
            events.push(StreamEvent::TextDelta(c.clone()));
        }
        for (i, tc) in resp.message.tool_calls.iter().enumerate() {
            events.push(StreamEvent::ToolCallDelta {
                index: i,
                id: Some(tc.id.clone()),
                name: Some(tc.name.clone()),
                arguments_fragment: tc.arguments.to_string(),
            });
        }
        events.push(StreamEvent::Done {
            finish_reason: resp.finish_reason,
            usage: resp.usage,
        });
        Ok(Box::pin(futures_util::stream::iter(
            events.into_iter().map(Ok),
        )))
    }
}

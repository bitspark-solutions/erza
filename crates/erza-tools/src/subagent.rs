//! Subagent seam (Phase 11): a tool asks a runner to execute a bounded task
//! in an isolated child agent; only a summary + child session id returns.

use async_trait::async_trait;
use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRequest {
    pub parent_session_id: Option<String>,
    pub task: String,
    pub max_turns: Option<usize>,
    pub max_tool_calls: Option<usize>,
    /// `None` inherits the parent allowlist; `Some(vec![])` allows no tools.
    pub allowed_tools: Option<Vec<String>>,
    pub denied_tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentResult {
    pub child_session_id: String,
    pub final_text: String,
    pub turns_used: usize,
    pub tool_calls_made: usize,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentError {
    pub message: String,
    pub child_session_id: Option<String>,
}

impl SubagentError {
    pub fn new(message: impl Into<String>, child_session_id: Option<String>) -> Self {
        Self {
            message: message.into(),
            child_session_id,
        }
    }
}

#[async_trait]
pub trait SubagentRunner: Send + Sync {
    async fn run(
        &self,
        request: SubagentRequest,
        cancel: Option<watch::Receiver<bool>>,
    ) -> std::result::Result<SubagentResult, SubagentError>;
}

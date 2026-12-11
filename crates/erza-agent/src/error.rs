#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("provider error: {0}")]
    Provider(String),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("agent turn limit exceeded ({0} turns)")]
    MaxTurnsExceeded(usize),
    #[error("tool call limit exceeded ({0} calls in one turn)")]
    MaxToolCallsExceeded(usize),
    #[error("run cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, AgentError>;

impl From<crate::skills::SkillError> for AgentError {
    fn from(e: crate::skills::SkillError) -> Self {
        AgentError::InvalidInput(e.to_string())
    }
}

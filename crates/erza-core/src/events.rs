use crate::messages::Usage;

/// Normalized streaming events emitted by providers, independent of wire format.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    /// Incremental assistant text.
    TextDelta(String),
    /// Incremental tool-call fragment (index within the response).
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_fragment: String,
    },
    /// Stream finished; `usage` is present when the provider reported it.
    Done {
        finish_reason: Option<String>,
        usage: Option<Usage>,
    },
}

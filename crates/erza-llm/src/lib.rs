//! Provider abstraction. The agent loop depends only on `LlmProvider`;
//! concrete wire formats live in adapters (OpenAI-compatible first, mock for tests).

pub mod error;
pub mod mock;
pub mod openai_compat;
pub mod provider;

pub use error::ProviderError;
pub use mock::{EchoMock, MockProvider};
pub use openai_compat::OpenAiCompatProvider;
pub use provider::{
    build_provider, collect_stream, CompletionRequest, CompletionResponse, LlmProvider,
    ModelToolDef,
};

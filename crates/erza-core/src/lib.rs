//! Erza Runtime core types: messages, usage, events, configuration, errors.
//! This crate has no I/O beyond config-file parsing and must stay dependency-light.

pub mod collab;
pub mod config;
pub mod error;
pub mod events;
pub mod messages;
pub mod redact;

pub use config::{AgentConfig, CollabConfig, Config, LoggingConfig, ProviderConfig, RuntimeConfig};
pub use error::{CoreError, Result};
pub use events::StreamEvent;
pub use messages::{Message, Role, ToolCall, Usage};

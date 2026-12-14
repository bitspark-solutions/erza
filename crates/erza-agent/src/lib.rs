//! Agent runtime: prompt/context assembly, skills discovery, and the execution loop.
//! The loop is transport- and CLI-independent (testable with mock providers).

pub mod error;
pub mod loop_engine;
pub mod prompt;
pub mod skills;

pub use error::{AgentError, Result};
pub use loop_engine::{AgentLoop, TurnOutcome};
pub use prompt::{erza_system_instructions, ContextBuilder};
pub use skills::{discover_skills, SkillMeta};

//! Tool registry, dispatch, permissions, and built-in filesystem tools.
//! Tools execute only inside the configured workspace; writes require explicit permission.

pub mod builtin;
pub mod registry;
pub mod subagent;

pub use builtin::default_registry;
pub use registry::{
    Approver, Permission, SandboxMode, Tool, ToolContext, ToolOutput, ToolRegistry,
};
pub use subagent::{SubagentError, SubagentRequest, SubagentResult, SubagentRunner};

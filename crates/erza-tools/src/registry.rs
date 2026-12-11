use async_trait::async_trait;
use erza_core::redact::redact_secrets;
use erza_llm::ModelToolDef;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Minimum permission a tool requires. Ordered: Read < Write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permission {
    Read,
    Write,
}

/// Execution context handed to every tool: the workspace jail + write consent.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub workspace: PathBuf,
    pub allow_write: bool,
}

impl ToolContext {
    pub fn new(workspace: PathBuf, allow_write: bool) -> Self {
        Self {
            workspace,
            allow_write,
        }
    }
    pub fn permits(&self, required: Permission) -> bool {
        required == Permission::Read || self.allow_write
    }
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }
    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
        }
    }
}

/// A registrable tool. Implementations must be safe against untrusted arguments.
#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn input_schema(&self) -> Value;
    fn required_permission(&self) -> Permission {
        Permission::Read
    }
    fn timeout_secs(&self) -> u64 {
        30
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput;
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.name().to_string(), tool);
    }

    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<_> = self.tools.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Tool definitions visible to the model for this context (permission-filtered).
    pub fn model_definitions(&self, ctx: &ToolContext) -> Vec<ModelToolDef> {
        let mut defs: Vec<ModelToolDef> = self
            .tools
            .values()
            .filter(|t| ctx.permits(t.required_permission()))
            .map(|t| ModelToolDef {
                name: t.name().to_string(),
                description: t.description().to_string(),
                input_schema: t.input_schema(),
            })
            .collect();
        defs.sort_by(|a, b| a.name.cmp(&b.name));
        defs
    }

    /// Validate permission, enforce timeout, redact secrets from output.
    /// Failures return a tool-error output rather than crashing the runtime.
    pub async fn dispatch(&self, name: &str, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let Some(tool) = self.tools.get(name) else {
            return ToolOutput::error(format!("unknown tool: {name}"));
        };
        if !ctx.permits(tool.required_permission()) {
            return ToolOutput::error(format!(
                "permission denied: tool '{name}' requires {:?} permission, which is disabled in this profile",
                tool.required_permission()
            ));
        }
        let timeout = Duration::from_secs(tool.timeout_secs().max(1));
        let out = match tokio::time::timeout(timeout, tool.execute(args, ctx)).await {
            Ok(o) => o,
            Err(_) => ToolOutput::error(format!(
                "tool '{name}' timed out after {}s",
                timeout.as_secs()
            )),
        };
        ToolOutput {
            content: redact_secrets(&out.content),
            is_error: out.is_error,
        }
    }
}

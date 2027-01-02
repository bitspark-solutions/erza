use crate::subagent::SubagentRunner;
use async_trait::async_trait;
use erza_core::redact::redact_secrets;
use erza_llm::ModelToolDef;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Operator approval callback for Write tools: receives (tool name, redacted
/// argument summary) and returns true to allow this one call. Async so the
/// daemon can wait on an approval queue without blocking a runtime worker.
#[async_trait]
pub trait Approver: Send + Sync {
    async fn approve(&self, tool: &str, summary: &str) -> bool;
}

/// Minimum permission a tool requires. Ordered: Read < Write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permission {
    Read,
    Write,
}

/// OS-level shell sandbox mode for `run_command` (Phase 7). `Bwrap` wraps the
/// command with bubblewrap on Linux and fails closed elsewhere/unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxMode {
    #[default]
    None,
    Bwrap,
}

impl SandboxMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::None),
            "bwrap" => Some(Self::Bwrap),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Bwrap => "bwrap",
        }
    }
}

/// Execution context handed to every tool: the workspace jail + write consent.
/// Write policy (ADR-0007): pre-approved via `allow_write`, else each call may
/// be approved by the operator through `approver`, else denied.
pub struct ToolContext {
    pub workspace: PathBuf,
    pub allow_write: bool,
    pub approver: Option<Arc<dyn Approver>>,
    allowed_tools: Option<HashSet<String>>,
    denied_tools: HashSet<String>,
    pub sandbox: SandboxMode,
    pub subagent_runner: Option<Arc<dyn SubagentRunner>>,
    pub current_session_id: Option<String>,
    pub cancel: Option<tokio::sync::watch::Receiver<bool>>,
    /// Whether the runtime supports subagents even before a runner is attached
    /// (used by tool-listing surfaces).
    pub subagent_available: bool,
}

impl Clone for ToolContext {
    fn clone(&self) -> Self {
        Self {
            workspace: self.workspace.clone(),
            allow_write: self.allow_write,
            approver: self.approver.clone(),
            allowed_tools: self.allowed_tools.clone(),
            denied_tools: self.denied_tools.clone(),
            sandbox: self.sandbox,
            subagent_runner: self.subagent_runner.clone(),
            current_session_id: self.current_session_id.clone(),
            cancel: self.cancel.clone(),
            subagent_available: self.subagent_available,
        }
    }
}

impl std::fmt::Debug for ToolContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolContext")
            .field("workspace", &self.workspace)
            .field("allow_write", &self.allow_write)
            .field("approver_present", &self.approver.is_some())
            .field("allowed_tools", &self.allowed_tools)
            .field("denied_tools", &self.denied_tools)
            .field("sandbox", &self.sandbox)
            .field("subagent_runner_present", &self.subagent_runner.is_some())
            .field("current_session_id", &self.current_session_id)
            .field("cancel_present", &self.cancel.is_some())
            .field("subagent_available", &self.subagent_available)
            .finish()
    }
}

impl ToolContext {
    pub fn new(workspace: PathBuf, allow_write: bool) -> Self {
        Self {
            workspace,
            allow_write,
            approver: None,
            allowed_tools: None,
            denied_tools: HashSet::new(),
            sandbox: SandboxMode::None,
            subagent_runner: None,
            current_session_id: None,
            cancel: None,
            subagent_available: false,
        }
    }
    pub fn with_approver(mut self, approver: Arc<dyn Approver>) -> Self {
        self.approver = Some(approver);
        self
    }
    pub fn with_sandbox(mut self, sandbox: SandboxMode) -> Self {
        self.sandbox = sandbox;
        self
    }
    pub fn with_subagent_runner(mut self, runner: Arc<dyn SubagentRunner>) -> Self {
        self.subagent_runner = Some(runner);
        self.subagent_available = true;
        self
    }
    pub fn with_subagent_available(mut self, available: bool) -> Self {
        self.subagent_available = available;
        self
    }
    /// Child tool context: inherit workspace/approval/sandbox, narrow the tool
    /// policy (allowlist intersection, denylist union), and strip subagent
    /// capability to prevent recursion.
    pub fn subagent_context(
        &self,
        allowed: Option<Vec<String>>,
        denied: Vec<String>,
    ) -> ToolContext {
        let requested_allowed: Option<HashSet<String>> = allowed.map(|v| v.into_iter().collect());
        let allowed_tools = match (self.allowed_tools.as_ref(), requested_allowed) {
            (Some(parent), Some(requested)) => {
                Some(parent.intersection(&requested).cloned().collect())
            }
            (Some(parent), None) => Some(parent.clone()),
            (None, Some(requested)) => Some(requested),
            (None, None) => None,
        };
        let mut denied_tools = self.denied_tools.clone();
        denied_tools.extend(denied);
        ToolContext {
            workspace: self.workspace.clone(),
            allow_write: self.allow_write,
            approver: self.approver.clone(),
            allowed_tools,
            denied_tools,
            sandbox: self.sandbox,
            subagent_runner: None,
            current_session_id: None,
            cancel: None,
            subagent_available: false,
        }
    }
    /// Per-profile tool policy: a non-empty `allowed` list is an allowlist
    /// (only those tools may be offered/executed); `denied` always wins.
    pub fn with_tool_policy(mut self, allowed: Vec<String>, denied: Vec<String>) -> Self {
        self.allowed_tools = if allowed.is_empty() {
            None
        } else {
            Some(allowed.into_iter().collect())
        };
        self.denied_tools = denied.into_iter().collect();
        self
    }
    /// Whether the tool may be *offered* to the model. Actual Write execution
    /// still goes through per-call approval when not pre-approved.
    pub fn permits(&self, required: Permission) -> bool {
        required == Permission::Read || self.allow_write || self.approver.is_some()
    }
    pub fn can_execute_without_approval(&self, required: Permission) -> bool {
        required == Permission::Read || self.allow_write
    }
    /// Reason the per-profile tool policy rejects `name`, if any. `denied_tools`
    /// always wins over `allowed_tools`; an empty allowlist permits all tools
    /// (subject to permission checks).
    pub fn tool_policy_denial(&self, name: &str) -> Option<String> {
        if self.denied_tools.contains(name) {
            return Some(format!(
                "tool '{name}' is denied by this profile's denied_tools policy"
            ));
        }
        if let Some(allowed) = &self.allowed_tools {
            if !allowed.contains(name) {
                return Some(format!(
                    "tool '{name}' is not in this profile's allowed_tools policy"
                ));
            }
        }
        None
    }
    pub fn allows_tool(&self, name: &str) -> bool {
        self.tool_policy_denial(name).is_none()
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
    fn is_available(&self, _ctx: &ToolContext) -> bool {
        true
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
            .filter(|t| {
                ctx.allows_tool(t.name())
                    && ctx.permits(t.required_permission())
                    && t.is_available(ctx)
            })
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
        if let Some(reason) = ctx.tool_policy_denial(name) {
            return ToolOutput::error(format!("permission denied: {reason}"));
        }
        if !tool.is_available(ctx) {
            return ToolOutput::error(format!("tool '{name}' is not available in this context"));
        }
        if !ctx.permits(tool.required_permission()) {
            return ToolOutput::error(format!(
                "permission denied: tool '{name}' requires {:?} permission, which is disabled in this profile (set allow_write_tools=true or approval_mode=\"prompt\")",
                tool.required_permission()
            ));
        }
        // Per-call operator approval for Write tools that are not pre-approved.
        if !ctx.can_execute_without_approval(tool.required_permission()) {
            if let Some(approver) = &ctx.approver {
                let summary = redact_secrets(&args.to_string());
                let summary: String = summary.chars().take(300).collect();
                if !approver.approve(name, &summary).await {
                    return ToolOutput::error(format!(
                        "denied by operator: approval for tool '{name}' was refused"
                    ));
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subagent::{SubagentError, SubagentRequest, SubagentResult};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    struct FlagApprover(Arc<AtomicBool>);

    #[async_trait]
    impl Approver for FlagApprover {
        async fn approve(&self, _tool: &str, _summary: &str) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct FixedApprover(bool);

    #[async_trait]
    impl Approver for FixedApprover {
        async fn approve(&self, _tool: &str, _summary: &str) -> bool {
            self.0
        }
    }

    #[tokio::test]
    async fn approver_can_allow_and_deny_writes() {
        let dir = std::env::temp_dir().join(format!(
            "erza-approval-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let reg = crate::builtin::default_registry();

        let allow = Arc::new(AtomicBool::new(false));
        let approver: Arc<dyn Approver> = Arc::new(FlagApprover(allow));
        // Approver refuses: write denied before execution.
        let ctx = ToolContext::new(dir.clone(), false).with_approver(approver.clone());
        let out = reg
            .dispatch("write_file", &json!({"path":"a.txt","content":"x"}), &ctx)
            .await;
        assert!(out.is_error && out.content.contains("denied by operator"));
        assert!(!dir.join("a.txt").exists());

        let approver2: Arc<dyn Approver> = Arc::new(FixedApprover(true));
        let ctx2 = ToolContext::new(dir.clone(), false).with_approver(approver2);
        let out = reg
            .dispatch("write_file", &json!({"path":"a.txt","content":"x"}), &ctx2)
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(dir.join("a.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_workspace(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "erza-tool-policy-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("note.txt"), "policy-marker").unwrap();
        dir
    }

    #[tokio::test]
    async fn allowlist_filters_model_tools_and_denies_unlisted_at_dispatch() {
        let dir = temp_workspace("allow");
        let reg = crate::builtin::default_registry();
        let ctx = ToolContext::new(dir.clone(), true)
            .with_tool_policy(vec!["list_directory".into(), "read_file".into()], vec![]);

        let names: Vec<String> = reg
            .model_definitions(&ctx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, vec!["list_directory", "read_file"]);

        let allowed = reg
            .dispatch("read_file", &json!({"path": "note.txt"}), &ctx)
            .await;
        assert!(!allowed.is_error, "{}", allowed.content);
        assert!(allowed.content.contains("policy-marker"));

        let denied = reg
            .dispatch("search_files", &json!({"query": "policy"}), &ctx)
            .await;
        assert!(denied.is_error, "expected denial, got: {}", denied.content);
        assert!(
            denied.content.contains("allowed_tools"),
            "error should name the allowlist: {}",
            denied.content
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn denylist_wins_over_allowlist() {
        let dir = temp_workspace("deny");
        let reg = crate::builtin::default_registry();
        let ctx = ToolContext::new(dir.clone(), true).with_tool_policy(
            vec!["list_directory".into(), "read_file".into()],
            vec!["read_file".into()],
        );

        let names: Vec<String> = reg
            .model_definitions(&ctx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, vec!["list_directory"]);

        let denied = reg
            .dispatch("read_file", &json!({"path": "note.txt"}), &ctx)
            .await;
        assert!(denied.is_error, "expected denial, got: {}", denied.content);
        assert!(
            denied.content.contains("denied_tools"),
            "error should name the denylist: {}",
            denied.content
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn empty_tool_policy_permits_all_tools() {
        let dir = temp_workspace("empty");
        let reg = crate::builtin::default_registry();
        let ctx = ToolContext::new(dir.clone(), true).with_tool_policy(vec![], vec![]);
        let names: Vec<String> = reg
            .model_definitions(&ctx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(!names.contains(&"delegate_task".to_string()));
        assert_eq!(names.len(), reg.len() - 1);
        let out = reg
            .dispatch("search_files", &json!({"query": "policy"}), &ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("policy-marker"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct CaptureRunner {
        seen: Mutex<Option<SubagentRequest>>,
        result: SubagentResult,
    }

    #[async_trait]
    impl SubagentRunner for CaptureRunner {
        async fn run(
            &self,
            request: SubagentRequest,
            _cancel: Option<tokio::sync::watch::Receiver<bool>>,
        ) -> Result<SubagentResult, SubagentError> {
            *self.seen.lock().unwrap() = Some(request);
            Ok(self.result.clone())
        }
    }

    struct AllowAllApprover;

    #[async_trait]
    impl Approver for AllowAllApprover {
        async fn approve(&self, _tool: &str, _summary: &str) -> bool {
            true
        }
    }

    fn capture_runner() -> Arc<CaptureRunner> {
        Arc::new(CaptureRunner {
            seen: Mutex::new(None),
            result: SubagentResult {
                child_session_id: "child-1".into(),
                final_text: "child summary".into(),
                turns_used: 1,
                tool_calls_made: 0,
                prompt_tokens: 3,
                completion_tokens: 4,
            },
        })
    }

    #[tokio::test]
    async fn delegate_task_availability_filtering_and_dispatch() {
        let dir = temp_workspace("subagent-avail");
        let reg = crate::builtin::default_registry();
        let ctx = ToolContext::new(dir.clone(), true);
        let names: Vec<String> = reg
            .model_definitions(&ctx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(!names.contains(&"delegate_task".to_string()));
        let out = reg
            .dispatch("delegate_task", &json!({"task": "hello"}), &ctx)
            .await;
        assert!(out.is_error, "{}", out.content);
        assert!(
            out.content.contains("not available"),
            "unexpected error: {}",
            out.content
        );

        // Lightweight listing flag advertises it, but dispatch still needs a runner.
        let listing_ctx = ToolContext::new(dir.clone(), true).with_subagent_available(true);
        let names: Vec<String> = reg
            .model_definitions(&listing_ctx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(names.contains(&"delegate_task".to_string()));
        let out = reg
            .dispatch("delegate_task", &json!({"task": "hello"}), &listing_ctx)
            .await;
        assert!(out.is_error, "{}", out.content);
        assert!(
            out.content.contains("not available"),
            "unexpected error: {}",
            out.content
        );

        let runner = capture_runner();
        let ctx2 = ToolContext::new(dir.clone(), true).with_subagent_runner(runner.clone());
        let names: Vec<String> = reg
            .model_definitions(&ctx2)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(names.contains(&"delegate_task".to_string()));
        let out = reg
            .dispatch("delegate_task", &json!({"task": "do work"}), &ctx2)
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("subagent completed (session child-1"));
        let seen = runner.seen.lock().unwrap().clone().expect("runner called");
        assert_eq!(seen.task, "do work");
        assert_eq!(seen.parent_session_id, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_context_narrows_policy_and_strips_runner() {
        let dir = temp_workspace("subagent-context");
        let mut ctx = ToolContext::new(dir.clone(), false)
            .with_tool_policy(
                vec![
                    "read_file".into(),
                    "list_directory".into(),
                    "search_files".into(),
                ],
                vec!["search_files".into()],
            )
            .with_sandbox(SandboxMode::Bwrap)
            .with_approver(Arc::new(AllowAllApprover))
            .with_subagent_runner(capture_runner());
        ctx.current_session_id = Some("parent-1".into());
        let (_tx, rx) = tokio::sync::watch::channel(false);
        ctx.cancel = Some(rx);

        let child = ctx.subagent_context(
            Some(vec![
                "read_file".into(),
                "list_directory".into(),
                "write_file".into(),
            ]),
            vec!["read_file".into()],
        );
        assert!(child.subagent_runner.is_none());
        assert!(!child.subagent_available);
        assert!(child.current_session_id.is_none());
        assert!(child.cancel.is_none());
        assert!(child.approver.is_some());
        assert_eq!(child.workspace, dir);
        assert_eq!(child.sandbox, SandboxMode::Bwrap);
        assert!(child.permits(Permission::Write), "approver inherited");
        assert!(!child.allows_tool("read_file"));
        assert!(!child.allows_tool("search_files"));
        assert!(!child.allows_tool("write_file"));
        assert!(child.allows_tool("list_directory"));

        let no_tools = ctx.subagent_context(Some(vec![]), vec![]);
        assert!(!no_tools.allows_tool("read_file"));
        assert!(!no_tools.allows_tool("list_directory"));

        let inherit = ctx.subagent_context(None, vec![]);
        assert!(inherit.allows_tool("read_file"));
        assert!(inherit.allows_tool("list_directory"));
        assert!(!inherit.allows_tool("search_files"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_context_requested_allowlist_when_parent_has_none() {
        let dir = temp_workspace("subagent-context-none");
        let ctx = ToolContext::new(dir.clone(), true);
        let child = ctx.subagent_context(Some(vec!["read_file".into()]), vec![]);
        assert!(child.allows_tool("read_file"));
        assert!(!child.allows_tool("list_directory"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

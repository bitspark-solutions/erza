//! Built-in filesystem tools, jailed to the workspace.
//!
//! Path safety: every path is resolved against the canonical workspace root;
//! existing paths are canonicalized (resolving symlinks) and must remain inside.
//! New files resolve their parent directory the same way. Secret-bearing files
//! (`.env`, key material, credential stores) are never readable by tools.

use crate::registry::{Permission, SandboxMode, Tool, ToolContext, ToolOutput, ToolRegistry};
use crate::subagent::{SubagentRequest, SubagentResult};
use async_trait::async_trait;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_READ_BYTES: usize = 256 * 1024;
const MAX_WALK_ENTRIES: usize = 20_000;
const MAX_SEARCH_RESULTS: usize = 50;

/// Filenames (or path components) that tools may never read or write.
fn is_secret_path(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower == "id_rsa"
        || lower == "id_ed25519"
        || lower.contains("credentials")
        || lower == "secrets.toml"
}

fn canonical_workspace(ctx: &ToolContext) -> Result<PathBuf, ToolOutput> {
    std::fs::canonicalize(&ctx.workspace).map_err(|e| {
        ToolOutput::error(format!(
            "workspace {} unavailable: {e}",
            ctx.workspace.display()
        ))
    })
}

/// Resolve `user_path` inside the workspace. `must_exist` canonicalizes the full
/// path; otherwise the parent is canonicalized and the file name appended.
fn resolve(ctx: &ToolContext, user_path: &str, must_exist: bool) -> Result<PathBuf, ToolOutput> {
    if is_secret_path(Path::new(user_path)) {
        return Err(ToolOutput::error(format!(
            "access to secret-bearing file '{user_path}' is denied"
        )));
    }
    let ws = canonical_workspace(ctx)?;
    let candidate = if Path::new(user_path).is_absolute() {
        PathBuf::from(user_path)
    } else {
        ws.join(user_path)
    };
    let resolved = if must_exist {
        std::fs::canonicalize(&candidate).map_err(|e| {
            ToolOutput::error(format!(
                "path '{}' cannot be resolved: {e}",
                candidate.display()
            ))
        })?
    } else {
        let parent = candidate.parent().unwrap_or(&ws).to_path_buf();
        let canon_parent = std::fs::canonicalize(&parent).map_err(|e| {
            ToolOutput::error(format!(
                "parent directory '{}' cannot be resolved: {e}",
                parent.display()
            ))
        })?;
        match candidate.file_name() {
            Some(file) => canon_parent.join(file),
            None => canon_parent,
        }
    };
    if !resolved.starts_with(&ws) {
        return Err(ToolOutput::error(format!(
            "path traversal denied: '{}' resolves outside the workspace",
            candidate.display()
        )));
    }
    if is_secret_path(&resolved) {
        return Err(ToolOutput::error("access to secret-bearing file is denied"));
    }
    Ok(resolved)
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

fn schema(properties: Value, required: &[&str]) -> Value {
    serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

// ---- list_directory ----

pub struct ListDirectory;
#[async_trait]
impl Tool for ListDirectory {
    fn name(&self) -> &str {
        "list_directory"
    }
    fn description(&self) -> &str {
        "List entries of a directory inside the workspace. Path defaults to the workspace root."
    }
    fn input_schema(&self) -> Value {
        schema(serde_json::json!({ "path": { "type": "string" } }), &[])
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let rel = arg_str(args, "path").unwrap_or(".");
        let dir = match resolve(ctx, rel, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if !dir.is_dir() {
            return ToolOutput::error(format!("'{}' is not a directory", dir.display()));
        }
        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                let mut names: Vec<String> = Vec::new();
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let suffix = if entry.path().is_dir() { "/" } else { "" };
                    names.push(format!("{name}{suffix}"));
                }
                names.sort();
                ToolOutput::ok(names.join("\n"))
            }
            Err(e) => ToolOutput::error(format!("cannot list '{rel}': {e}")),
        }
    }
}

// ---- read_file ----

pub struct ReadFile;
#[async_trait]
impl Tool for ReadFile {
    fn name(&self) -> &str {
        "read_file"
    }
    fn description(&self) -> &str {
        "Read a UTF-8 text file inside the workspace (max 256 KiB returned)."
    }
    fn input_schema(&self) -> Value {
        schema(
            serde_json::json!({ "path": { "type": "string" } }),
            &["path"],
        )
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let Some(rel) = arg_str(args, "path") else {
            return ToolOutput::error("missing required argument: path");
        };
        let path = match resolve(ctx, rel, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if !path.is_file() {
            return ToolOutput::error(format!("'{rel}' is not a file"));
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                let truncated = bytes.len() > MAX_READ_BYTES;
                let slice = &bytes[..bytes.len().min(MAX_READ_BYTES)];
                let text = String::from_utf8_lossy(slice).into_owned();
                if truncated {
                    ToolOutput::ok(format!(
                        "{text}\n[truncated: file exceeds {MAX_READ_BYTES} bytes]"
                    ))
                } else {
                    ToolOutput::ok(text)
                }
            }
            Err(e) => ToolOutput::error(format!("cannot read '{rel}': {e}")),
        }
    }
}

// ---- search_files ----

pub struct SearchFiles;
#[async_trait]
impl Tool for SearchFiles {
    fn name(&self) -> &str {
        "search_files"
    }
    fn description(&self) -> &str {
        "Search text files in the workspace for a literal string. Returns matching path:line entries."
    }
    fn input_schema(&self) -> Value {
        schema(
            serde_json::json!({ "query": { "type": "string" }, "path": { "type": "string" } }),
            &["query"],
        )
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let Some(query) = arg_str(args, "query") else {
            return ToolOutput::error("missing required argument: query");
        };
        let rel = arg_str(args, "path").unwrap_or(".");
        let root = match resolve(ctx, rel, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let mut hits = Vec::new();
        let mut visited = 0usize;
        walk(&root, &mut |path| {
            visited += 1;
            if visited > MAX_WALK_ENTRIES
                || hits.len() >= MAX_SEARCH_RESULTS
                || is_secret_path(path)
            {
                return;
            }
            if !path.is_file() {
                return;
            }
            let Ok(bytes) = std::fs::read(path) else {
                return;
            };
            if bytes.len() > MAX_READ_BYTES || bytes.contains(&0) {
                return; // skip large/binary files
            }
            let text = String::from_utf8_lossy(&bytes);
            for (i, line) in text.lines().enumerate() {
                if line.contains(query) {
                    hits.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
                    if hits.len() >= MAX_SEARCH_RESULTS {
                        break;
                    }
                }
            }
        });
        if hits.is_empty() {
            ToolOutput::ok(format!("no matches for '{query}'"))
        } else {
            ToolOutput::ok(hits.join("\n"))
        }
    }
}

fn walk<F: FnMut(&Path)>(root: &Path, f: &mut F) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // symlink_metadata: never follow symlinked dirs out of the workspace
            let is_symlink = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
            if is_symlink {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else {
                f(&path);
            }
        }
    }
}

// ---- read_file_metadata ----

pub struct ReadFileMetadata;
#[async_trait]
impl Tool for ReadFileMetadata {
    fn name(&self) -> &str {
        "read_file_metadata"
    }
    fn description(&self) -> &str {
        "Get size, modification time, and type of a workspace path."
    }
    fn input_schema(&self) -> Value {
        schema(
            serde_json::json!({ "path": { "type": "string" } }),
            &["path"],
        )
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let Some(rel) = arg_str(args, "path") else {
            return ToolOutput::error("missing required argument: path");
        };
        let path = match resolve(ctx, rel, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        match std::fs::metadata(&path) {
            Ok(md) => {
                let kind = if md.is_dir() {
                    "directory"
                } else if md.is_file() {
                    "file"
                } else {
                    "other"
                };
                let modified = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs().to_string())
                    .unwrap_or_else(|| "unknown".into());
                ToolOutput::ok(format!(
                    "path: {}\nkind: {}\nsize_bytes: {}\nmodified_epoch_secs: {}",
                    path.display(),
                    kind,
                    md.len(),
                    modified
                ))
            }
            Err(e) => ToolOutput::error(format!("cannot stat '{rel}': {e}")),
        }
    }
}

// ---- write_file ----

pub struct WriteFile;
#[async_trait]
impl Tool for WriteFile {
    fn name(&self) -> &str {
        "write_file"
    }
    fn description(&self) -> &str {
        "Write UTF-8 content to a file inside the workspace, creating or overwriting it. Requires write permission."
    }
    fn input_schema(&self) -> Value {
        schema(
            serde_json::json!({ "path": { "type": "string" }, "content": { "type": "string" } }),
            &["path", "content"],
        )
    }
    fn required_permission(&self) -> Permission {
        Permission::Write
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let (Some(rel), Some(content)) = (arg_str(args, "path"), arg_str(args, "content")) else {
            return ToolOutput::error("missing required arguments: path and content");
        };
        let path = match resolve(ctx, rel, false) {
            Ok(p) => p,
            Err(e) => return e,
        };
        match std::fs::write(&path, content) {
            Ok(()) => ToolOutput::ok(format!("wrote {} bytes to {rel}", content.len())),
            Err(e) => ToolOutput::error(format!("cannot write '{rel}': {e}")),
        }
    }
}

// ---- apply_patch ----

pub struct ApplyPatch;
#[async_trait]
impl Tool for ApplyPatch {
    fn name(&self) -> &str {
        "apply_patch"
    }
    fn description(&self) -> &str {
        "Replace exactly one occurrence of old_string with new_string in a workspace file. Requires write permission."
    }
    fn input_schema(&self) -> Value {
        schema(
            serde_json::json!({
                "path": { "type": "string" },
                "old_string": { "type": "string" },
                "new_string": { "type": "string" },
            }),
            &["path", "old_string", "new_string"],
        )
    }
    fn required_permission(&self) -> Permission {
        Permission::Write
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let (Some(rel), Some(old), Some(new)) = (
            arg_str(args, "path"),
            arg_str(args, "old_string"),
            arg_str(args, "new_string"),
        ) else {
            return ToolOutput::error("missing required arguments: path, old_string, new_string");
        };
        if old.is_empty() {
            return ToolOutput::error("old_string must not be empty");
        }
        let path = match resolve(ctx, rel, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let Ok(original) = std::fs::read_to_string(&path) else {
            return ToolOutput::error(format!("'{rel}' is not readable UTF-8 text"));
        };
        let occurrences = original.matches(old).count();
        if occurrences == 0 {
            return ToolOutput::error(format!("old_string not found in '{rel}'"));
        }
        if occurrences > 1 {
            return ToolOutput::error(format!(
                "old_string occurs {occurrences} times in '{rel}'; patch is ambiguous"
            ));
        }
        let patched = original.replacen(old, new, 1);
        match std::fs::write(&path, patched) {
            Ok(()) => ToolOutput::ok(format!("patched '{rel}'")),
            Err(e) => ToolOutput::error(format!("cannot write '{rel}': {e}")),
        }
    }
}

// ---- run_command (Phase 7, ADR-0007) ----

pub struct RunCommand;

const MAX_COMMAND_OUTPUT: usize = 32 * 1024;
const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "HOME",
    "USERPROFILE",
    "LANG",
    "LC_ALL",
    "TZ",
    "CARGO_HOME",
    "RUSTUP_HOME",
];

#[async_trait]
impl Tool for RunCommand {
    fn name(&self) -> &str {
        "run_command"
    }
    fn description(&self) -> &str {
        "Run a command (argv array, no shell) inside the workspace with a timeout. Requires write permission/approval. Output is capped."
    }
    fn input_schema(&self) -> Value {
        schema(
            serde_json::json!({
                "command": { "type": "string" },
                "args": { "type": "array", "items": { "type": "string" } },
                "cwd": { "type": "string" },
                "timeout_secs": { "type": "integer" },
            }),
            &["command"],
        )
    }
    fn required_permission(&self) -> Permission {
        Permission::Write
    }
    fn timeout_secs(&self) -> u64 {
        300
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let Some(command) = arg_str(args, "command") else {
            return ToolOutput::error("missing required argument: command");
        };
        // argv[0] only: no paths, no shell metacharacters, no interpolation.
        if command.is_empty()
            || command.contains([
                ' ', '&', ';', '|', '<', '>', '`', '\n', '\r', '/', '\\', '\'',
            ])
        {
            return ToolOutput::error(format!("invalid command name: '{command}'"));
        }
        let mut argv: Vec<String> = Vec::new();
        if let Some(arr) = args.get("args") {
            let Some(items) = arr.as_array() else {
                return ToolOutput::error("'args' must be an array of strings");
            };
            for item in items {
                match item.as_str() {
                    Some(s) => argv.push(s.to_string()),
                    None => return ToolOutput::error("'args' must be an array of strings"),
                }
            }
        }
        let cwd_rel = arg_str(args, "cwd").unwrap_or(".");
        let cwd = match resolve(ctx, cwd_rel, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if !cwd.is_dir() {
            return ToolOutput::error(format!("cwd '{cwd_rel}' is not a directory"));
        }
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(60)
            .clamp(1, 300);

        let (program, proc_args) = match command_invocation(ctx, &cwd, command, &argv) {
            Ok(v) => v,
            Err(e) => return ToolOutput::error(e),
        };
        let mut cmd = tokio::process::Command::new(&program);
        cmd.args(&proc_args)
            .current_dir(&cwd)
            .env_clear()
            .kill_on_drop(true)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        for key in ENV_ALLOWLIST {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return ToolOutput::error(format!("cannot start '{command}' via '{program}': {e}"));
            }
        };
        match tokio::time::timeout(
            std::time::Duration::from_secs(timeout_secs),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(output)) => {
                let code = output.status.code().unwrap_or(-1);
                let stdout = truncate_bytes(&output.stdout, MAX_COMMAND_OUTPUT / 2);
                let stderr = truncate_bytes(&output.stderr, MAX_COMMAND_OUTPUT / 2);
                let body = format!("exit_code: {code}\nstdout:\n{stdout}\nstderr:\n{stderr}");
                if output.status.success() {
                    ToolOutput::ok(body)
                } else {
                    ToolOutput::error(body)
                }
            }
            Ok(Err(e)) => ToolOutput::error(format!("command '{command}' failed to run: {e}")),
            Err(_) => ToolOutput::error(format!(
                "command '{command}' timed out after {timeout_secs}s and was terminated"
            )),
        }
    }
}

/// Build the final program/argv for a shell tool call. `Bwrap` wraps the
/// command in bubblewrap with a read-only root, isolated `/dev`, `/proc`, and
/// `/tmp`, and a read-write bind of the workspace; non-Linux fails closed.
fn build_invocation(
    mode: SandboxMode,
    workspace: &Path,
    cwd: &Path,
    command: &str,
    argv: &[String],
) -> std::result::Result<(String, Vec<String>), String> {
    match mode {
        SandboxMode::None => Ok((command.to_string(), argv.to_vec())),
        SandboxMode::Bwrap => {
            if !cfg!(target_os = "linux") {
                return Err("shell_sandbox=\"bwrap\" requires Linux".to_string());
            }
            let ws = workspace.to_string_lossy().into_owned();
            let cwd = cwd.to_string_lossy().into_owned();
            let mut args: Vec<String> = vec![
                "--die-with-parent".into(),
                "--unshare-all".into(),
                "--new-session".into(),
                "--ro-bind".into(),
                "/".into(),
                "/".into(),
                "--dev".into(),
                "/dev".into(),
                "--proc".into(),
                "/proc".into(),
                "--tmpfs".into(),
                "/tmp".into(),
                "--bind".into(),
                ws.clone(),
                ws,
                "--chdir".into(),
                cwd,
                "--".into(),
                command.to_string(),
            ];
            args.extend(argv.iter().cloned());
            Ok(("bwrap".to_string(), args))
        }
    }
}

/// Build a shell invocation for the context. For `bwrap`, canonicalize the
/// workspace first so relative/symlinked workspace paths bind to the same
/// absolute path that `--chdir` uses.
fn command_invocation(
    ctx: &ToolContext,
    cwd: &Path,
    command: &str,
    argv: &[String],
) -> std::result::Result<(String, Vec<String>), String> {
    if matches!(ctx.sandbox, SandboxMode::Bwrap) {
        let workspace = canonical_workspace(ctx).map_err(|e| e.content)?;
        build_invocation(ctx.sandbox, &workspace, cwd, command, argv)
    } else {
        build_invocation(ctx.sandbox, &ctx.workspace, cwd, command, argv)
    }
}

fn truncate_bytes(bytes: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= max {
        text.into_owned()
    } else {
        format!("{}…[truncated]", &text[..max])
    }
}

// ---- delegate_task (Phase 11 subagents) ----

pub struct DelegateTask;

pub const DELEGATE_TASK_TIMEOUT_SECS: u64 = 300;
const MAX_SUBAGENT_TASK_CHARS: usize = 8_000;
const MAX_SUBAGENT_SUMMARY_CHARS: usize = 16 * 1024;

fn parse_positive_budget(
    args: &Value,
    key: &str,
) -> std::result::Result<Option<usize>, ToolOutput> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(0) | None => Err(ToolOutput::error(format!(
                "'{key}' must be an integer >= 1"
            ))),
            Some(n) if n > usize::MAX as u64 => {
                Err(ToolOutput::error(format!("'{key}' is too large")))
            }
            Some(n) => Ok(Some(n as usize)),
        },
    }
}

fn parse_tool_list(
    args: &Value,
    key: &str,
) -> std::result::Result<Option<Vec<String>>, ToolOutput> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(ToolOutput::error(format!(
                        "'{key}' must be an array of strings"
                    )));
                };
                if s.trim().is_empty() || s.trim() != s {
                    return Err(ToolOutput::error(format!(
                        "'{key}' entries must be non-empty tool names without surrounding whitespace"
                    )));
                }
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(ToolOutput::error(format!(
            "'{key}' must be an array of strings"
        ))),
    }
}

fn format_subagent_result(result: SubagentResult) -> String {
    let final_text = if result.final_text.chars().count() > MAX_SUBAGENT_SUMMARY_CHARS {
        let prefix: String = result
            .final_text
            .chars()
            .take(MAX_SUBAGENT_SUMMARY_CHARS)
            .collect();
        format!("{prefix}…[truncated]")
    } else {
        result.final_text
    };
    format!(
        "subagent completed (session {}, turns={}, tool_calls={}):\n{final_text}",
        result.child_session_id, result.turns_used, result.tool_calls_made
    )
}

#[async_trait]
impl Tool for DelegateTask {
    fn name(&self) -> &str {
        "delegate_task"
    }
    fn description(&self) -> &str {
        "Delegate a focused, independent task to an isolated subagent with its own persisted session and bounded budget. Returns only a summary and the child session id."
    }
    fn input_schema(&self) -> Value {
        schema(
            serde_json::json!({
                "task": { "type": "string" },
                "max_turns": { "type": "integer" },
                "max_tool_calls": { "type": "integer" },
                "allowed_tools": { "type": "array", "items": { "type": "string" } },
                "denied_tools": { "type": "array", "items": { "type": "string" } },
            }),
            &["task"],
        )
    }
    fn required_permission(&self) -> Permission {
        Permission::Read
    }
    fn is_available(&self, ctx: &ToolContext) -> bool {
        ctx.subagent_runner.is_some() || ctx.subagent_available
    }
    fn timeout_secs(&self) -> u64 {
        DELEGATE_TASK_TIMEOUT_SECS
    }
    async fn execute(&self, args: &Value, ctx: &ToolContext) -> ToolOutput {
        let Some(runner) = &ctx.subagent_runner else {
            return ToolOutput::error("delegate_task is not available in this context");
        };
        let Some(task) = arg_str(args, "task") else {
            return ToolOutput::error("missing required argument: task");
        };
        if task.trim().is_empty() {
            return ToolOutput::error("'task' must not be empty");
        }
        let task_len = task.chars().count();
        if task_len > MAX_SUBAGENT_TASK_CHARS {
            return ToolOutput::error(format!(
                "'task' exceeds {MAX_SUBAGENT_TASK_CHARS} characters"
            ));
        }
        let max_turns = match parse_positive_budget(args, "max_turns") {
            Ok(v) => v,
            Err(e) => return e,
        };
        let max_tool_calls = match parse_positive_budget(args, "max_tool_calls") {
            Ok(v) => v,
            Err(e) => return e,
        };
        let allowed_tools = match parse_tool_list(args, "allowed_tools") {
            Ok(v) => v,
            Err(e) => return e,
        };
        let denied_tools = match parse_tool_list(args, "denied_tools") {
            Ok(v) => v.unwrap_or_default(),
            Err(e) => return e,
        };
        let request = SubagentRequest {
            parent_session_id: ctx.current_session_id.clone(),
            task: task.to_string(),
            max_turns,
            max_tool_calls,
            allowed_tools,
            denied_tools,
        };
        match runner.run(request, ctx.cancel.clone()).await {
            Ok(result) => ToolOutput::ok(format_subagent_result(result)),
            Err(err) => {
                let content = match err.child_session_id {
                    Some(id) => format!("subagent failed (session {id}): {}", err.message),
                    None => format!("subagent failed: {}", err.message),
                };
                ToolOutput::error(content)
            }
        }
    }
}

/// Registry with all built-in tools.
pub fn default_registry() -> ToolRegistry {
    let mut r = ToolRegistry::new();
    r.register(Arc::new(ListDirectory));
    r.register(Arc::new(ReadFile));
    r.register(Arc::new(SearchFiles));
    r.register(Arc::new(ReadFileMetadata));
    r.register(Arc::new(WriteFile));
    r.register(Arc::new(ApplyPatch));
    r.register(Arc::new(RunCommand));
    r.register(Arc::new(DelegateTask));
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subagent::{SubagentError, SubagentRequest, SubagentResult, SubagentRunner};
    use serde_json::json;

    fn test_ctx() -> (ToolContext, PathBuf) {
        // Counter suffix: pid+nanos alone collide when parallel tests start
        // within the same clock tick (observed flake on Windows).
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "erza-tools-test-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        (ToolContext::new(dir.clone(), true), dir)
    }

    #[tokio::test]
    async fn traversal_is_denied() {
        let (ctx, dir) = test_ctx();
        let out = ReadFile
            .execute(&json!({"path": "../outside.txt"}), &ctx)
            .await;
        assert!(out.is_error, "expected denial, got: {}", out.content);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn secret_files_are_denied() {
        let (ctx, dir) = test_ctx();
        std::fs::write(dir.join(".env"), "KEY=should-not-leak").unwrap();
        let out = ReadFile.execute(&json!({"path": ".env"}), &ctx).await;
        assert!(out.is_error);
        assert!(!out.content.contains("should-not-leak"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn write_then_patch_round_trip() {
        let (ctx, dir) = test_ctx();
        let w = WriteFile
            .execute(&json!({"path":"sub/a.txt","content":"hello world"}), &ctx)
            .await;
        assert!(!w.is_error, "{}", w.content);
        let p = ApplyPatch
            .execute(
                &json!({"path":"sub/a.txt","old_string":"world","new_string":"erza"}),
                &ctx,
            )
            .await;
        assert!(!p.is_error, "{}", p.content);
        assert_eq!(
            std::fs::read_to_string(dir.join("sub/a.txt")).unwrap(),
            "hello erza"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn write_requires_permission_at_dispatch() {
        let (_, dir) = test_ctx();
        let readonly = ToolContext::new(dir.clone(), false);
        let reg = default_registry();
        let out = reg
            .dispatch(
                "write_file",
                &json!({"path":"x.txt","content":"nope"}),
                &readonly,
            )
            .await;
        assert!(out.is_error);
        assert!(out.content.contains("permission denied"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_command_executes_argv_and_rejects_shell_syntax() {
        let (ctx, dir) = test_ctx();
        let ok = RunCommand
            .execute(&json!({"command":"git","args":["--version"]}), &ctx)
            .await;
        assert!(!ok.is_error, "{}", ok.content);
        assert!(ok.content.contains("exit_code: 0"));
        assert!(ok.content.to_lowercase().contains("git version"));

        for bad in [
            "git; rm -rf /",
            "git && whoami",
            "../evil",
            "a/b",
            "git --help",
        ] {
            let out = RunCommand.execute(&json!({"command": bad}), &ctx).await;
            assert!(
                out.is_error,
                "command '{bad}' should be rejected: {}",
                out.content
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_command_requires_write_permission_at_dispatch() {
        let (_, dir) = test_ctx();
        let readonly = ToolContext::new(dir.clone(), false);
        let reg = default_registry();
        let out = reg
            .dispatch(
                "run_command",
                &json!({"command":"git","args":["--version"]}),
                &readonly,
            )
            .await;
        assert!(out.is_error);
        assert!(out.content.contains("permission denied"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sandbox_mode_parse_and_as_str_round_trip() {
        assert_eq!(SandboxMode::parse("none"), Some(SandboxMode::None));
        assert_eq!(SandboxMode::parse("bwrap"), Some(SandboxMode::Bwrap));
        assert_eq!(SandboxMode::parse("firejail"), None);
        assert_eq!(SandboxMode::None.as_str(), "none");
        assert_eq!(SandboxMode::Bwrap.as_str(), "bwrap");
        assert_eq!(
            ToolContext::new(PathBuf::from("."), true).sandbox,
            SandboxMode::None
        );
    }

    #[test]
    fn sandbox_invocation_passthrough_and_bwrap_wrapper() {
        let ws = PathBuf::from("/workspace");
        let cwd = ws.join("sub");
        let argv = vec!["--version".to_string(), "x y".to_string()];

        let (program, args) = build_invocation(SandboxMode::None, &ws, &cwd, "git", &argv).unwrap();
        assert_eq!(program, "git");
        assert_eq!(args, argv);

        let result = build_invocation(SandboxMode::Bwrap, &ws, &cwd, "git", &argv);
        if cfg!(target_os = "linux") {
            let (program, args) = result.expect("bwrap invocation on Linux");
            assert_eq!(program, "bwrap");
            assert!(args.contains(&"--die-with-parent".to_string()));
            assert!(args.contains(&"--unshare-all".to_string()));
            assert!(args.contains(&"--new-session".to_string()));
            let pos = |needle: &str| args.iter().position(|a| a == needle).unwrap();
            assert_eq!(
                &args[pos("--bind")..pos("--bind") + 3],
                ["--bind", "/workspace", "/workspace"]
            );
            assert_eq!(
                &args[pos("--chdir")..pos("--chdir") + 2],
                ["--chdir", "/workspace/sub"]
            );
            let sep = pos("--");
            assert_eq!(
                &args[sep + 1..],
                ["git", "--version", "x y"],
                "wrapper must pass argv verbatim without shell interpolation"
            );
        } else {
            let err = result.expect_err("bwrap must fail closed off Linux");
            assert!(err.contains("bwrap") && err.contains("Linux"), "err: {err}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bwrap_invocation_uses_canonical_workspace_for_relative_and_symlink_paths() {
        use std::os::unix::fs::symlink;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let cwd = std::env::current_dir().unwrap();
        let base = cwd
            .join("target")
            .join(format!("erza-bwrap-ws-{}-{nanos}", std::process::id()));
        let real = base.join("real");
        let sub = real.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let rel = base.strip_prefix(&cwd).unwrap().join("real");
        let ctx = ToolContext::new(rel, true).with_sandbox(SandboxMode::Bwrap);
        let argv = vec!["--version".to_string()];
        let (program, args) = command_invocation(&ctx, &sub, "git", &argv).unwrap();
        assert_eq!(program, "bwrap");
        let expected = std::fs::canonicalize(&real)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let bind = args.iter().position(|a| a == "--bind").unwrap();
        assert_eq!(&args[bind..bind + 3], ["--bind", &expected, &expected]);

        let link = base.join("link");
        symlink(&real, &link).unwrap();
        let ctx2 = ToolContext::new(link, true).with_sandbox(SandboxMode::Bwrap);
        let (_, args2) = command_invocation(&ctx2, &sub, "git", &argv).unwrap();
        let bind2 = args2.iter().position(|a| a == "--bind").unwrap();
        assert_eq!(&args2[bind2..bind2 + 3], ["--bind", &expected, &expected]);
        let _ = std::fs::remove_dir_all(&base);
    }

    struct CaptureDelegateRunner {
        seen: std::sync::Mutex<Option<SubagentRequest>>,
        saw_cancel: std::sync::atomic::AtomicBool,
        final_text: String,
        error: Option<SubagentError>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl CaptureDelegateRunner {
        fn ok(final_text: impl Into<String>) -> Self {
            Self {
                seen: std::sync::Mutex::new(None),
                saw_cancel: std::sync::atomic::AtomicBool::new(false),
                final_text: final_text.into(),
                error: None,
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
        fn err(err: SubagentError) -> Self {
            Self {
                seen: std::sync::Mutex::new(None),
                saw_cancel: std::sync::atomic::AtomicBool::new(false),
                final_text: String::new(),
                error: Some(err),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl SubagentRunner for CaptureDelegateRunner {
        async fn run(
            &self,
            request: SubagentRequest,
            cancel: Option<tokio::sync::watch::Receiver<bool>>,
        ) -> std::result::Result<SubagentResult, SubagentError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.saw_cancel
                .store(cancel.is_some(), std::sync::atomic::Ordering::SeqCst);
            *self.seen.lock().unwrap() = Some(request);
            if let Some(err) = &self.error {
                return Err(err.clone());
            }
            Ok(SubagentResult {
                child_session_id: "child-1".into(),
                final_text: self.final_text.clone(),
                turns_used: 2,
                tool_calls_made: 1,
                prompt_tokens: 10,
                completion_tokens: 5,
            })
        }
    }

    fn delegate_ctx(runner: Arc<CaptureDelegateRunner>) -> (ToolContext, PathBuf) {
        let (mut ctx, dir) = test_ctx();
        ctx.subagent_runner = Some(runner);
        ctx.subagent_available = true;
        ctx.current_session_id = Some("parent-1".into());
        let (_tx, rx) = tokio::sync::watch::channel(false);
        ctx.cancel = Some(rx);
        (ctx, dir)
    }

    #[tokio::test]
    async fn delegate_task_forwards_request_and_formats_output() {
        let runner = Arc::new(CaptureDelegateRunner::ok("child final"));
        let (ctx, dir) = delegate_ctx(runner.clone());
        let out = DelegateTask
            .execute(
                &json!({
                    "task": "do the thing",
                    "max_turns": 2,
                    "max_tool_calls": 3,
                    "allowed_tools": ["read_file"],
                    "denied_tools": ["run_command"]
                }),
                &ctx,
            )
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(
            out.content,
            "subagent completed (session child-1, turns=2, tool_calls=1):\nchild final"
        );
        let seen = runner.seen.lock().unwrap().clone().expect("runner called");
        assert_eq!(seen.parent_session_id.as_deref(), Some("parent-1"));
        assert_eq!(seen.task, "do the thing");
        assert_eq!(seen.max_turns, Some(2));
        assert_eq!(seen.max_tool_calls, Some(3));
        assert_eq!(seen.allowed_tools, Some(vec!["read_file".to_string()]));
        assert_eq!(seen.denied_tools, vec!["run_command".to_string()]);
        assert!(runner.saw_cancel.load(std::sync::atomic::Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delegate_task_truncates_long_summary() {
        let runner = Arc::new(CaptureDelegateRunner::ok("x".repeat(20_000)));
        let (ctx, dir) = delegate_ctx(runner);
        let out = DelegateTask
            .execute(&json!({"task": "long answer"}), &ctx)
            .await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.ends_with("…[truncated]"), "{}", out.content);
        assert_eq!(out.content.matches('x').count(), 16 * 1024);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delegate_task_formats_errors_with_and_without_child_id() {
        let with_id = Arc::new(CaptureDelegateRunner::err(SubagentError::new(
            "boom",
            Some("child-x".into()),
        )));
        let (ctx, dir) = delegate_ctx(with_id);
        let out = DelegateTask.execute(&json!({"task": "fail"}), &ctx).await;
        assert!(out.is_error);
        assert_eq!(out.content, "subagent failed (session child-x): boom");
        let _ = std::fs::remove_dir_all(&dir);

        let without_id = Arc::new(CaptureDelegateRunner::err(SubagentError::new("boom", None)));
        let (ctx, dir) = delegate_ctx(without_id);
        let out = DelegateTask.execute(&json!({"task": "fail"}), &ctx).await;
        assert!(out.is_error);
        assert_eq!(out.content, "subagent failed: boom");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delegate_task_rejects_invalid_arguments_without_calling_runner() {
        let runner = Arc::new(CaptureDelegateRunner::ok("should not run"));
        let (ctx, dir) = delegate_ctx(runner.clone());
        let bad_args = [
            json!({}),
            json!({"task": "   "}),
            json!({"task": "a".repeat(8001)}),
            json!({"task": "x", "max_turns": 0}),
            json!({"task": "x", "max_turns": "two"}),
            json!({"task": "x", "max_tool_calls": 0}),
            json!({"task": "x", "max_tool_calls": -1}),
            json!({"task": "x", "allowed_tools": "read_file"}),
            json!({"task": "x", "allowed_tools": [1]}),
            json!({"task": "x", "allowed_tools": [" read_file"]}),
            json!({"task": "x", "denied_tools": [""]}),
        ];
        for args in bad_args {
            let out = DelegateTask.execute(&args, &ctx).await;
            assert!(out.is_error, "args {args} should fail: {}", out.content);
        }
        assert_eq!(
            runner.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "invalid args must not spawn a child"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delegate_task_requires_runner() {
        let (ctx, dir) = test_ctx();
        let out = DelegateTask.execute(&json!({"task": "hello"}), &ctx).await;
        assert!(out.is_error);
        assert!(out.content.contains("not available"), "{}", out.content);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_command_times_out_and_kills_child_promptly() {
        let (ctx, dir) = test_ctx();
        let (command, args) = if cfg!(windows) {
            ("ping", vec!["-n", "6", "127.0.0.1"])
        } else {
            ("sleep", vec!["5"])
        };
        let started = std::time::Instant::now();
        let out = RunCommand
            .execute(
                &json!({
                    "command": command,
                    "args": args,
                    "timeout_secs": 1,
                }),
                &ctx,
            )
            .await;
        let elapsed = started.elapsed();
        assert!(out.is_error, "expected timeout error, got: {}", out.content);
        assert!(
            out.content
                .contains("timed out after 1s and was terminated"),
            "unexpected timeout output: {}",
            out.content
        );
        assert!(
            elapsed < std::time::Duration::from_secs(4),
            "timeout+kill path took too long ({elapsed:?}); command was not terminated promptly"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

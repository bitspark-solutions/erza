//! Erza CLI: init / doctor / config / run / chat / session / memory / tools / skills.
//! Thin presentation layer over erza-agent; all agent logic lives in the crates.

mod approvals;

use anyhow::{anyhow, Context, Result};
use approvals::{ApprovalQueue, QueueApprover};
use axum::response::IntoResponse;
use clap::{Parser, Subcommand};
use erza_agent::{
    discover_skills, erza_system_instructions, AgentError, AgentLoop, AgentSubagentRunner,
    ContextBuilder, SubagentOptions,
};
use erza_core::{Config, StreamEvent};
use erza_storage::{
    migrate_sqlite_to_postgres, AuditQuery, PostgresStorage, RunTurnClaim, SqliteStorage, Storage,
};
use erza_tools::{default_registry, Approver, SandboxMode, ToolContext};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, watch};

#[derive(Parser)]
#[command(
    name = "erza",
    version,
    about = "Erza Runtime — Rust-native autonomous AI agent framework"
)]
struct Cli {
    /// Path to config.toml (default: <data-dir>/config.toml).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Create a fresh Erza profile (config, workspace, skills) in the data dir.
    Init {
        /// Data directory to initialise (default: platform data dir).
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Validate configuration, database, workspace, tools, and provider wiring.
    Doctor,
    /// Show configuration (secrets redacted).
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
    /// Run one prompt through the agent (non-interactive).
    Run {
        /// Prompt text. If omitted, read from --prompt-file or stdin.
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long)]
        prompt_file: Option<PathBuf>,
        /// Resume/create this session id (default: new session).
        #[arg(long)]
        session: Option<String>,
        /// Disable streaming output.
        #[arg(long)]
        no_stream: bool,
    },
    /// Interactive chat on stdin (lines). Commands: /exit, /session <id>.
    Chat {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        no_stream: bool,
    },
    /// Run the long-running daemon: loopback-only HTTP API (Phase 9).
    Daemon {
        /// Override bind address (must be loopback, e.g. 127.0.0.1:4319).
        #[arg(long)]
        addr: Option<String>,
        /// Override port (keeps the configured loopback IP).
        #[arg(long)]
        port: Option<u16>,
    },
    /// Session management.
    Session {
        #[command(subcommand)]
        action: SessionAction,
    },
    /// Long-term memory management.
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    /// Token/session/memory usage analytics (Phase 6).
    Usage,
    /// Tool registry inspection.
    Tools {
        #[command(subcommand)]
        action: Option<ToolsAction>,
    },
    /// Skills discovery.
    Skills {
        #[command(subcommand)]
        action: Option<SkillsAction>,
    },
    /// Phase 10 outbox events: list + dispatch to a JSONL file or HTTPS URL.
    Events {
        #[command(subcommand)]
        action: EventsAction,
    },
    /// Phase 10 collaboration: plan (dry-run preview) and send (live POST).
    Collab {
        #[command(subcommand)]
        action: CollabAction,
    },
    /// Interval schedules executed by the daemon (Phase 11).
    Schedule {
        #[command(subcommand)]
        action: ScheduleAction,
    },
    /// Storage backend maintenance (P12.3 migration).
    Storage {
        #[command(subcommand)]
        action: StorageAction,
    },
    /// Audit log inspection and retention pruning (Phase 7).
    Audit {
        #[command(subcommand)]
        action: AuditAction,
    },
}

#[derive(Subcommand)]
enum AuditAction {
    /// List audit events for this profile (newest first).
    List {
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        event_type: Option<String>,
        #[arg(long)]
        tool: Option<String>,
        /// Emit the entries as a JSON array.
        #[arg(long)]
        json: bool,
    },
    /// Delete audit rows older than N days (0 prunes everything up to now).
    Prune {
        #[arg(long)]
        older_than_days: u64,
    },
}

#[derive(Subcommand)]
enum StorageAction {
    /// Copy an existing SQLite database into Postgres (POSTGRES_URL required).
    Migrate {
        /// Source SQLite database (default: <data-dir>/erza.db).
        #[arg(long)]
        sqlite: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ScheduleAction {
    Add {
        name: String,
        prompt: String,
        /// Seconds between runs.
        #[arg(long)]
        every_secs: u64,
    },
    List,
    Delete {
        id: String,
    },
}

#[derive(Subcommand)]
enum EventsAction {
    List {
        /// Only pending (undispatched) events.
        #[arg(long)]
        pending: bool,
    },
    Dispatch {
        /// Append events as JSON lines to this file, then mark them sent.
        #[arg(long)]
        file: Option<PathBuf>,
        /// POST each event as JSON to this HTTPS (or loopback HTTP) URL.
        #[arg(long)]
        url: Option<String>,
        /// Env var holding the bearer token for --url (name only, never a value).
        #[arg(long, default_value = "ERZA_SANA_TOKEN")]
        token_env: String,
    },
}

#[derive(Subcommand)]
enum CollabAction {
    /// Preview the exact request payload without sending (always dry-run).
    Plan {
        /// sana | clickup | github
        kind: String,
        title: String,
        #[arg(long, default_value = "")]
        description: String,
        /// Acceptance criterion (sana only; repeatable).
        #[arg(long)]
        criterion: Vec<String>,
    },
    /// POST the planned request (requires collab.dry_run = false and token env).
    Send {
        /// sana | clickup | github
        kind: String,
        title: String,
        #[arg(long, default_value = "")]
        description: String,
        /// Acceptance criterion (sana only; repeatable).
        #[arg(long)]
        criterion: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    Show,
}

#[derive(Subcommand)]
enum SessionAction {
    List,
    Create {
        #[arg(long, default_value = "")]
        title: String,
    },
    Show {
        id: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Subcommand)]
enum MemoryAction {
    List,
    Add {
        content: String,
        #[arg(long, default_value = "fact")]
        category: String,
    },
    Search {
        query: String,
    },
    Delete {
        id: String,
    },
}

#[derive(Subcommand)]
enum ToolsAction {
    List,
}

#[derive(Subcommand)]
enum SkillsAction {
    List,
}

fn main() -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = rt.block_on(run_cli());
    // tokio stdin() blocking reads are uninterruptible: bound runtime drain on exit so
    // an idle SIGINT never hangs joining parked stdin reader threads.
    rt.shutdown_timeout(std::time::Duration::from_millis(500));
    result
}

async fn run_cli() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => {
            // No subcommand: show help (friendly default).
            use clap::CommandFactory;
            let _ = Cli::command().print_help();
            println!();
            Ok(())
        }
        Some(cmd) => run(cmd, cli.config).await,
    }
}

fn load_config(path: Option<&Path>) -> Result<Config> {
    Config::load(path).map_err(|e| anyhow!(e))
}

fn postgres_url_from(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

/// Convert a raw `POSTGRES_URL` OS value to the connection string. Unset,
/// empty, or whitespace-only values select SQLite; non-UTF-8 values fail
/// naming the variable only (never echoing its value).
fn postgres_url_from_os(value: Option<OsString>) -> Result<Option<String>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let raw = raw
        .into_string()
        .map_err(|_| anyhow!("POSTGRES_URL is set but is not valid UTF-8"))?;
    Ok(postgres_url_from(Some(&raw)))
}

fn postgres_url_from_env() -> Result<Option<String>> {
    postgres_url_from_os(std::env::var_os("POSTGRES_URL"))
}

fn open_storage_with(cfg: &Config, postgres_url: Option<&str>) -> Result<Arc<dyn Storage>> {
    std::fs::create_dir_all(&cfg.runtime.data_dir)
        .with_context(|| format!("creating data dir {}", cfg.runtime.data_dir.display()))?;
    if let Some(url) = postgres_url {
        let storage = PostgresStorage::open(url, &cfg.agent.profile_id, &cfg.agent.name)
            .map_err(|e| anyhow!("opening postgres storage (POSTGRES_URL): {e}"))?;
        return Ok(Arc::new(storage) as Arc<dyn Storage>);
    }
    let db_path = cfg.database_path();
    SqliteStorage::open(&db_path, &cfg.agent.profile_id, &cfg.agent.name)
        .map(|s| Arc::new(s) as Arc<dyn Storage>)
        .map_err(|e| anyhow!("opening database {}: {e}", db_path.display()))
}

fn open_storage(cfg: &Config) -> Result<Arc<dyn Storage>> {
    let url = postgres_url_from_env()?;
    open_storage_with(cfg, url.as_deref())
}

/// Base tool context: workspace jail + write policy + per-profile tool policy
/// (ADR-0007). No approver installed yet.
fn base_tool_context(cfg: &Config) -> ToolContext {
    let sandbox = SandboxMode::parse(&cfg.runtime.shell_sandbox).unwrap_or(SandboxMode::None);
    ToolContext::new(cfg.runtime.workspace.clone(), cfg.runtime.allow_write_tools)
        .with_tool_policy(
            cfg.runtime.allowed_tools.clone(),
            cfg.runtime.denied_tools.clone(),
        )
        .with_sandbox(sandbox)
        .with_subagent_available(true)
}

struct StdinApprover;

#[async_trait::async_trait]
impl Approver for StdinApprover {
    async fn approve(&self, tool: &str, summary: &str) -> bool {
        let tool = tool.to_string();
        let summary = summary.to_string();
        tokio::task::spawn_blocking(move || {
            eprintln!(
                "\n[approval needed] tool '{tool}'\n  args: {summary}\nAllow this call? [y/N]"
            );
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
        })
        .await
        .unwrap_or(false)
    }
}

/// Shared CLI tool context: workspace jail + write policy from config
/// (ADR-0007). With approval_mode="prompt" (and writes not pre-approved),
/// each Write/shell call asks the operator on stderr/stdin. Best suited to
/// `erza run`; the daemon uses its queue approver instead, and in `chat` mode
/// stdin is the conversation loop, so prompting is opt-in only.
fn tool_context(cfg: &Config) -> ToolContext {
    let base = base_tool_context(cfg);
    if cfg.runtime.approval_mode == "prompt" && !cfg.runtime.allow_write_tools {
        base.with_approver(Arc::new(StdinApprover))
    } else {
        base
    }
}

/// Daemon tool context: prompt-mode Write/shell calls enqueue on the loopback
/// approval API instead of reading stdin.
fn daemon_tool_context(
    cfg: &Config,
    storage: Arc<dyn Storage>,
    approvals: Arc<ApprovalQueue>,
) -> ToolContext {
    let base = base_tool_context(cfg);
    if cfg.runtime.approval_mode == "prompt" && !cfg.runtime.allow_write_tools {
        base.with_approver(Arc::new(QueueApprover::new(
            approvals,
            storage,
            &cfg.agent.profile_id,
        )))
    } else {
        base
    }
}

fn build_agent(cfg: &Config, storage: Arc<dyn Storage>, no_stream: bool) -> Result<AgentLoop> {
    let tool_ctx = tool_context(cfg);
    build_agent_with_tool_context(cfg, storage, no_stream, tool_ctx)
}

fn build_agent_with_tool_context(
    cfg: &Config,
    storage: Arc<dyn Storage>,
    no_stream: bool,
    tool_ctx: ToolContext,
) -> Result<AgentLoop> {
    std::fs::create_dir_all(&cfg.runtime.workspace)
        .with_context(|| format!("creating workspace {}", cfg.runtime.workspace.display()))?;
    let provider = erza_llm::build_provider(cfg).map_err(|e| anyhow!(e))?;
    let registry = Arc::new(default_registry());
    // System instructions: Erza's identity is compiled into the core system
    // prompt (erza-agent) — no external identity file is read.
    let system = erza_system_instructions();
    let skills = discover_skills(&cfg.skills_dir());
    let skills_index: Vec<String> = skills
        .iter()
        .map(|s| format!("{}: {}", s.name, s.description))
        .collect();
    let ctx = ContextBuilder::new(system, skills_index, cfg.runtime.context_token_budget);
    let memory_search_mode = cfg.runtime.memory_search_mode.clone();
    let prompt_cache_key = if cfg.provider.prompt_caching {
        Some(format!("erza-{}", cfg.agent.profile_id))
    } else {
        None
    };
    let subagent_runner = Arc::new(AgentSubagentRunner::new(
        provider.clone(),
        registry.clone(),
        storage.clone(),
        ctx.clone(),
        tool_ctx.clone(),
        SubagentOptions {
            profile_id: cfg.agent.profile_id.clone(),
            max_turns: cfg
                .runtime
                .subagent_max_turns
                .min(cfg.runtime.max_turns)
                .max(1),
            max_tool_calls: cfg
                .runtime
                .subagent_max_tool_calls
                .min(cfg.runtime.max_tool_calls_per_turn)
                .max(1),
            max_tokens: cfg.provider.max_tokens,
            temperature: cfg.provider.temperature,
            memory_search_mode: memory_search_mode.clone(),
            prompt_cache_key: prompt_cache_key.clone(),
            run_timeout_secs: erza_tools::builtin::DELEGATE_TASK_TIMEOUT_SECS
                .saturating_sub(5)
                .max(1),
        },
    ));
    let tool_ctx = tool_ctx.with_subagent_runner(subagent_runner);
    let mut agent = AgentLoop::new(
        provider,
        registry,
        storage,
        ctx,
        tool_ctx,
        cfg.agent.profile_id.clone(),
        cfg.runtime.max_turns,
        cfg.runtime.max_tool_calls_per_turn,
        cfg.provider.streaming && !no_stream,
        cfg.provider.max_tokens,
        cfg.provider.temperature,
    );
    agent.set_memory_search_mode(memory_search_mode);
    agent.set_prompt_cache_key(prompt_cache_key);
    Ok(agent)
}

async fn stream_printer(mut rx: mpsc::Receiver<StreamEvent>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::TextDelta(t) => {
                    print!("{t}");
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                }
                StreamEvent::ToolCallDelta { name: Some(n), .. } => {
                    eprintln!("\n[tool call: {n}]");
                }
                _ => {}
            }
        }
    })
}

async fn run(cmd: Command, config_path: Option<PathBuf>) -> Result<()> {
    match cmd {
        Command::Init { data_dir } => cmd_init(data_dir),
        Command::Doctor => cmd_doctor(config_path.as_deref()).await,
        Command::Config { .. } => {
            let cfg = load_config(config_path.as_deref())?;
            println!("{}", cfg.redacted_summary());
            Ok(())
        }
        Command::Run {
            prompt,
            prompt_file,
            session,
            no_stream,
        } => {
            cmd_run(
                config_path.as_deref(),
                prompt,
                prompt_file,
                session,
                no_stream,
            )
            .await
        }
        Command::Chat { session, no_stream } => {
            cmd_chat(config_path.as_deref(), session, no_stream).await
        }
        Command::Daemon { addr, port } => cmd_daemon(config_path.as_deref(), addr, port).await,
        Command::Session { action } => cmd_session(config_path.as_deref(), action),
        Command::Memory { action } => cmd_memory(config_path.as_deref(), action),
        Command::Usage => {
            let cfg = load_config(config_path.as_deref())?;
            let storage = open_storage(&cfg)?;
            let usage = storage.total_usage().map_err(|e| anyhow!(e))?;
            let sessions = storage
                .list_sessions(&cfg.agent.profile_id)
                .map_err(|e| anyhow!(e))?;
            let memories = storage
                .list_memory(&cfg.agent.profile_id, 10_000)
                .map_err(|e| anyhow!(e))?;
            println!(
                "provider: {} model={}",
                cfg.provider.name, cfg.provider.model
            );
            println!("prompt_tokens:     {}", usage.prompt_tokens);
            println!("completion_tokens: {}", usage.completion_tokens);
            println!("total_tokens:      {}", usage.total_tokens);
            println!("sessions:          {}", sessions.len());
            println!("memory_items:      {}", memories.len());
            Ok(())
        }
        Command::Tools { .. } => {
            let cfg = load_config(config_path.as_deref())?;
            let reg = default_registry();
            let ctx = tool_context(&cfg);
            for def in reg.model_definitions(&ctx) {
                println!("{} — {}", def.name, def.description);
            }
            if !cfg.runtime.allow_write_tools && cfg.runtime.approval_mode != "prompt" {
                println!("(write/shell tools hidden: allow_write_tools=false, approval_mode=deny)");
            }
            Ok(())
        }
        Command::Skills { .. } => {
            let cfg = load_config(config_path.as_deref())?;
            let skills = discover_skills(&cfg.skills_dir());
            if skills.is_empty() {
                println!("no skills found in {}", cfg.skills_dir().display());
            }
            for s in skills {
                println!("{} — {}", s.name, s.description);
            }
            Ok(())
        }
        Command::Events { action } => cmd_events(config_path.as_deref(), action).await,
        Command::Collab { action } => cmd_collab(config_path.as_deref(), action).await,
        Command::Schedule { action } => cmd_schedule(config_path.as_deref(), action),
        Command::Storage { action } => cmd_storage(config_path.as_deref(), action),
        Command::Audit { action } => cmd_audit(config_path.as_deref(), action),
    }
}

/// Human-readable database line for `erza init`: names the selected backend
/// without printing `POSTGRES_URL`.
fn database_descriptor(backend: &str, sqlite_path: &Path) -> String {
    if backend == "postgres" {
        "postgres (POSTGRES_URL)".to_string()
    } else {
        format!("sqlite ({})", sqlite_path.display())
    }
}

fn cmd_init(data_dir: Option<PathBuf>) -> Result<()> {
    let data_dir = data_dir.unwrap_or_else(Config::default_data_dir);
    let cfg = Config::default_for(data_dir.clone());
    std::fs::create_dir_all(&data_dir)?;
    std::fs::create_dir_all(&cfg.runtime.workspace)?;
    std::fs::create_dir_all(cfg.skills_dir().join("engineering-coordination"))?;
    // Example skill
    let skill_path = cfg.skills_dir().join("engineering-coordination/SKILL.md");
    if !skill_path.exists() {
        std::fs::write(
            &skill_path,
            "---\nname: engineering-coordination\ndescription: \"Coordinate engineering work: clarify requirements, split tasks, define acceptance criteria, delegate, verify evidence.\"\n---\n# Engineering coordination\n\n1. Understand the request and inspect the relevant repository.\n2. Split work into small tasks with acceptance criteria.\n3. Delegate implementation to Sana with explicit context.\n4. Verify Sana's evidence (tests, diffs, CI) before marking anything done.\n",
        )?;
    }
    // config.toml (never overwrite an existing one)
    let cfg_path = data_dir.join("config.toml");
    if !cfg_path.exists() {
        std::fs::write(&cfg_path, cfg.to_toml().map_err(|e| anyhow!(e))?)?;
    }
    // Database + profile seed
    let storage = open_storage(&cfg)?;
    println!("Erza profile initialised.");
    println!("  data dir : {}", data_dir.display());
    println!("  config   : {}", cfg_path.display());
    println!("  workspace: {}", cfg.runtime.workspace.display());
    println!(
        "  database : {}",
        database_descriptor(storage.backend_name(), &cfg.database_path())
    );
    println!(
        "Next: set {} in your environment, then run `erza doctor`.",
        cfg.provider.api_key_env
    );
    println!("Offline demo (no key needed): ERZA_PROVIDER_NAME=mock erza run --prompt \"hello\"");
    Ok(())
}

async fn cmd_doctor(config_path: Option<&Path>) -> Result<()> {
    let mut failures = 0;
    let check = |ok: bool, label: &str, detail: &str, failures: &mut i32| {
        if ok {
            println!("[PASS] {label}: {detail}");
        } else {
            println!("[FAIL] {label}: {detail}");
            *failures += 1;
        }
    };
    let cfg = match load_config(config_path) {
        Ok(c) => {
            println!("[PASS] configuration: loaded and valid");
            c
        }
        Err(e) => {
            println!("[FAIL] configuration: {e:#}");
            return Err(e);
        }
    };
    if cfg.provider.name == "mock" {
        println!("[PASS] provider: mock provider (offline; no credentials required)");
    } else {
        check(
            cfg.api_key().is_some(),
            "provider credentials",
            &format!(
                "env var {} is {}",
                cfg.provider.api_key_env,
                if cfg.api_key().is_some() {
                    "set"
                } else {
                    "NOT set"
                }
            ),
            &mut failures,
        );
        println!(
            "[INFO] provider: {} model={} base_url={}",
            cfg.provider.name, cfg.provider.model, cfg.provider.base_url
        );
    }
    // Database / storage backend (opens and migrates; Postgres fails fast if configured)
    match open_storage(&cfg) {
        Ok(storage) => {
            let backend = storage.backend_name();
            let detail = if backend == "sqlite" {
                format!("{} opens and migrates", cfg.database_path().display())
            } else {
                "POSTGRES_URL connects and migrates".to_string()
            };
            println!("[PASS] database ({backend}): {detail}");
        }
        Err(e) => check(false, "database", &format!("{e:#}"), &mut failures),
    }
    // Workspace
    let ws_ok = cfg.runtime.workspace.is_dir();
    check(
        ws_ok,
        "workspace",
        &format!(
            "{} ({})",
            cfg.runtime.workspace.display(),
            if ws_ok {
                "exists"
            } else {
                "missing — run `erza init`"
            }
        ),
        &mut failures,
    );
    // Identity: compiled into the core system prompt — verify it is intact.
    check(
        erza_system_instructions().contains("AI Engineering Coordinator"),
        "identity",
        "built into the core system prompt (no external identity file)",
        &mut failures,
    );
    // Tools
    let reg = default_registry();
    println!(
        "[PASS] tools: {} built-in tools registered ({} visible to model)",
        reg.len(),
        reg.model_definitions(&tool_context(&cfg)).len()
    );
    println!(
        "[INFO] write/shell tools: {} (approval_mode={})",
        if cfg.runtime.allow_write_tools {
            "enabled (pre-approved)"
        } else if cfg.runtime.approval_mode == "prompt" {
            "per-call operator approval"
        } else {
            "disabled (allow_write_tools=false, approval_mode=deny)"
        },
        cfg.runtime.approval_mode
    );
    println!(
        "[PASS] daemon: bind {} (loopback enforced), token env {} {}",
        cfg.runtime.daemon_addr,
        cfg.runtime.daemon_token_env,
        if cfg.daemon_token().is_some() {
            "set"
        } else {
            "not set (unauthenticated loopback only)"
        }
    );
    if failures > 0 {
        return Err(anyhow!("doctor found {failures} failing check(s)"));
    }
    println!("doctor: all checks passed");
    Ok(())
}

async fn get_or_create_session(
    storage: &dyn Storage,
    cfg: &Config,
    session: Option<String>,
    title_hint: &str,
) -> Result<String> {
    match session {
        Some(id) => {
            if !storage.session_exists(&id).map_err(|e| anyhow!(e))? {
                return Err(anyhow!(
                    "session not found: {id} (create one with `erza session create`)"
                ));
            }
            Ok(id)
        }
        None => {
            let title = title_hint.chars().take(60).collect::<String>();
            let id = storage
                .create_session(&cfg.agent.profile_id, &title)
                .map_err(|e| anyhow!(e))?;
            println!("[session {id}]");
            Ok(id)
        }
    }
}

async fn cmd_run(
    config_path: Option<&Path>,
    prompt: Option<String>,
    prompt_file: Option<PathBuf>,
    session: Option<String>,
    no_stream: bool,
) -> Result<()> {
    let cfg = load_config(config_path)?;
    init_tracing(&cfg);
    let storage = open_storage(&cfg)?;
    let prompt_text = match (prompt, prompt_file) {
        (Some(p), _) => p,
        (None, Some(f)) => {
            std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?
        }
        (None, None) => {
            use tokio::io::AsyncReadExt;
            let mut buf = String::new();
            tokio::io::stdin().read_to_string(&mut buf).await?;
            buf
        }
    };
    let sid = get_or_create_session(storage.as_ref(), &cfg, session, &prompt_text).await?;
    let agent = build_agent(&cfg, storage, no_stream)?;
    let (tx, rx) = if no_stream || !cfg.provider.streaming {
        (None, None)
    } else {
        let (tx, rx) = mpsc::channel::<StreamEvent>(64);
        (Some(tx), Some(rx))
    };
    let printer = match rx {
        Some(rx) => Some(stream_printer(rx).await),
        None => None,
    };
    let (cancel_rx, watcher) = spawn_signal_canceller();
    let outcome = agent
        .run_turn(&sid, &prompt_text, tx, Some(cancel_rx))
        .await;
    // Reap the signal watcher and stream printer before returning.
    watcher.abort();
    let _ = watcher.await;
    if let Some(h) = printer {
        let _ = h.await;
        if cfg.provider.streaming && !no_stream {
            println!();
        }
    }
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(AgentError::Cancelled) => {
            eprintln!("[cancelled]");
            return Ok(());
        }
        Err(e) => return Err(anyhow!(e)),
    };
    if no_stream || !cfg.provider.streaming {
        println!("{}", outcome.final_text);
    }
    eprintln!(
        "[turns={} tool_calls={} prompt_tokens={} completion_tokens={} session={}]",
        outcome.turns_used,
        outcome.tool_calls_made,
        outcome.usage.prompt_tokens,
        outcome.usage.completion_tokens,
        sid
    );
    Ok(())
}

async fn cmd_chat(
    config_path: Option<&Path>,
    session: Option<String>,
    no_stream: bool,
) -> Result<()> {
    let cfg = load_config(config_path)?;
    init_tracing(&cfg);
    let storage = open_storage(&cfg)?;
    let sid = get_or_create_session(storage.as_ref(), &cfg, session, "chat").await?;
    let agent = build_agent(&cfg, storage.clone(), no_stream)?;
    println!("Erza chat — session {sid}. Type /exit to quit.");
    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    use std::io::Write;
    loop {
        print!("> ");
        let _ = std::io::stdout().flush();
        // Ctrl-C while idle exits cleanly; during a turn it cancels only that
        // turn and the chat loop stays usable.
        let line = tokio::select! {
            r = lines.next_line() => r?,
            _ = wait_for_termination_signal() => {
                println!("\n[chat] exiting");
                break;
            }
        };
        let Some(line) = line else { break };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        if line == "/exit" || line == "/quit" {
            break;
        }
        if let Some(id) = line.strip_prefix("/session ") {
            if storage.session_exists(id.trim()).map_err(|e| anyhow!(e))? {
                println!(
                    "(switching sessions is not supported mid-chat; use `erza chat --session {}`)",
                    id.trim()
                );
            } else {
                println!("session not found: {}", id.trim());
            }
            continue;
        }
        let (tx, rx) = if no_stream || !cfg.provider.streaming {
            (None, None)
        } else {
            let (tx, rx) = mpsc::channel::<StreamEvent>(64);
            (Some(tx), Some(rx))
        };
        let printer = match rx {
            Some(rx) => Some(stream_printer(rx).await),
            None => None,
        };
        let (cancel_rx, watcher) = spawn_signal_canceller();
        let result = agent.run_turn(&sid, &line, tx, Some(cancel_rx)).await;
        watcher.abort();
        let _ = watcher.await;
        match result {
            Ok(outcome) => {
                if let Some(h) = printer {
                    let _ = h.await;
                    println!();
                } else {
                    println!("{}", outcome.final_text);
                }
            }
            Err(AgentError::Cancelled) => {
                if let Some(h) = printer {
                    let _ = h.await;
                }
                eprintln!("[cancelled]");
            }
            Err(e) => {
                if let Some(h) = printer {
                    let _ = h.await;
                }
                eprintln!("error: {e}");
            }
        }
    }
    Ok(())
}

// ---- Phase 9 daemon: loopback-only HTTP API with token auth ----

struct DaemonState {
    cfg: Config,
    storage: Arc<dyn Storage>,
    agent: Arc<AgentLoop>,
    token: Option<String>,
    /// Phase 9 hardening: bounds concurrent /run executions (429 beyond).
    run_semaphore: Arc<tokio::sync::Semaphore>,
    /// Flips to `true` on graceful shutdown so active /run turns cancel.
    cancel_rx: watch::Receiver<bool>,
    /// Pending daemon approvals for `approval_mode="prompt"`.
    approvals: Arc<ApprovalQueue>,
}

#[derive(serde::Deserialize)]
struct RunRequest {
    session_id: Option<String>,
    prompt: String,
    /// Optional P12.4 idempotency key (activity attempt turn number).
    turn_seq: Option<i64>,
}

fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

type ApiResult = (
    axum::http::StatusCode,
    axum::response::Json<serde_json::Value>,
);

fn json_err(status: axum::http::StatusCode, msg: &str) -> ApiResult {
    (
        status,
        axum::response::Json(serde_json::json!({ "error": msg })),
    )
}

fn is_authorized(state: &DaemonState, headers: &axum::http::HeaderMap) -> bool {
    match &state.token {
        None => true, // loopback-only bind is the boundary when no token configured
        Some(t) => headers
            .get("x-erza-token")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == t),
    }
}

/// Auth middleware: every route except `/health` requires the token before
/// handler extractors run (so unauthorized malformed bodies still get 401).
async fn require_auth(
    axum::extract::State(s): axum::extract::State<Arc<DaemonState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if req.uri().path() == "/health" {
        return next.run(req).await;
    }
    if !is_authorized(&s, req.headers()) {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            axum::response::Json(serde_json::json!({"error": "invalid or missing x-erza-token"})),
        )
            .into_response();
    }
    next.run(req).await
}

async fn health(axum::extract::State(s): axum::extract::State<Arc<DaemonState>>) -> ApiResult {
    let sessions = s
        .storage
        .list_sessions(&s.cfg.agent.profile_id)
        .map(|v| v.len())
        .unwrap_or(0);
    let usage = s.storage.total_usage().unwrap_or_default();
    (
        axum::http::StatusCode::OK,
        axum::response::Json(serde_json::json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
            "profile": s.cfg.agent.profile_id,
            "auth": s.token.is_some(),
            "sessions": sessions,
            "total_tokens": usage.total_tokens,
            "approvals_pending": s.approvals.len(),
            "limits": {
                "max_body_bytes": s.cfg.runtime.daemon_max_body_bytes,
                "max_prompt_chars": s.cfg.runtime.daemon_max_prompt_chars,
                "max_concurrent_runs": s.cfg.runtime.daemon_max_concurrent_runs,
            },
        })),
    )
}

async fn list_approvals_handler(
    axum::extract::State(s): axum::extract::State<Arc<DaemonState>>,
) -> ApiResult {
    let approvals = s.approvals.list_pending();
    (
        axum::http::StatusCode::OK,
        axum::response::Json(serde_json::json!({ "approvals": approvals })),
    )
}

#[derive(serde::Deserialize)]
struct ApprovalDecisionRequest {
    approved: bool,
}

async fn resolve_approval_handler(
    axum::extract::State(s): axum::extract::State<Arc<DaemonState>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    axum::response::Json(req): axum::response::Json<ApprovalDecisionRequest>,
) -> ApiResult {
    if s.approvals.resolve(&id, req.approved) {
        (
            axum::http::StatusCode::OK,
            axum::response::Json(serde_json::json!({
                "id": id,
                "approved": req.approved,
            })),
        )
    } else {
        json_err(
            axum::http::StatusCode::NOT_FOUND,
            "approval not found or expired",
        )
    }
}

async fn list_sessions_handler(
    axum::extract::State(s): axum::extract::State<Arc<DaemonState>>,
) -> ApiResult {
    match s.storage.list_sessions(&s.cfg.agent.profile_id) {
        Ok(list) => (
            axum::http::StatusCode::OK,
            axum::response::Json(serde_json::json!({
                "sessions": list.iter().map(|x| serde_json::json!({
                    "id": x.id, "title": x.title, "message_count": x.message_count, "updated_at": x.updated_at,
                })).collect::<Vec<_>>(),
            })),
        ),
        Err(e) => json_err(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            &e.to_string(),
        ),
    }
}

/// Transcript for one session: display-safe fields only (role, content, tool
/// name, tool-call names). Returns 404 unless the session belongs to the
/// active profile — `session_exists` is not profile-scoped.
async fn get_messages_handler(
    axum::extract::State(s): axum::extract::State<Arc<DaemonState>>,
    axum::extract::Path(session_id): axum::extract::Path<String>,
) -> ApiResult {
    match s
        .storage
        .session_in_profile(&s.cfg.agent.profile_id, &session_id)
    {
        Ok(true) => {}
        Ok(false) => return json_err(axum::http::StatusCode::NOT_FOUND, "session not found"),
        Err(e) => {
            return json_err(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                &e.to_string(),
            )
        }
    }
    match s.storage.load_messages(&session_id) {
        Ok(msgs) => (
            axum::http::StatusCode::OK,
            axum::response::Json(serde_json::json!({
                "session_id": session_id,
                "messages": msgs.iter().map(|m| serde_json::json!({
                    "role": m.role.as_str(),
                    "content": m.content.clone(),
                    "name": m.name.clone(),
                    "tool_calls": m.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })),
        ),
        Err(e) => json_err(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            &e.to_string(),
        ),
    }
}

async fn run_prompt_handler(
    axum::extract::State(s): axum::extract::State<Arc<DaemonState>>,
    axum::response::Json(req): axum::response::Json<RunRequest>,
) -> ApiResult {
    if req.prompt.trim().is_empty() {
        return json_err(axum::http::StatusCode::BAD_REQUEST, "prompt is empty");
    }
    if req.prompt.chars().count() > s.cfg.runtime.daemon_max_prompt_chars {
        return json_err(
            axum::http::StatusCode::PAYLOAD_TOO_LARGE,
            "prompt exceeds daemon_max_prompt_chars",
        );
    }
    // P12.4: turn_seq idempotency requires an existing session id and a
    // positive sequence number.
    if let Some(turn_seq) = req.turn_seq {
        if turn_seq <= 0 {
            return json_err(
                axum::http::StatusCode::BAD_REQUEST,
                "turn_seq must be greater than 0",
            );
        }
        if req.session_id.is_none() {
            return json_err(
                axum::http::StatusCode::BAD_REQUEST,
                "session_id is required when turn_seq is set",
            );
        }
    }
    let session_id = match req.session_id {
        Some(id) => match s.storage.session_exists(&id) {
            Ok(true) => id,
            Ok(false) => return json_err(axum::http::StatusCode::NOT_FOUND, "session not found"),
            Err(e) => {
                return json_err(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    &e.to_string(),
                )
            }
        },
        None => {
            let title: String = req.prompt.chars().take(60).collect();
            match s.storage.create_session(&s.cfg.agent.profile_id, &title) {
                Ok(id) => id,
                Err(e) => {
                    return json_err(
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        &e.to_string(),
                    )
                }
            }
        }
    };
    let turn_key = req.turn_seq.map(|seq| (session_id.clone(), seq));
    if let Some((sid, seq)) = &turn_key {
        match s.storage.claim_run_turn(sid, *seq, unix_now_secs()) {
            Ok(RunTurnClaim::Claimed) => {}
            Ok(RunTurnClaim::Completed(result)) => {
                return (axum::http::StatusCode::OK, axum::response::Json(result));
            }
            Ok(RunTurnClaim::InProgress) => {
                return json_err(
                    axum::http::StatusCode::CONFLICT,
                    "run already in progress for this session_id and turn_seq",
                );
            }
            Err(e) => {
                return json_err(
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    &e.to_string(),
                );
            }
        }
    }
    // Phase 9 hardening: reject (429) rather than queue unbounded runs.
    let _run_permit = match s.run_semaphore.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => {
            if let Some((sid, seq)) = &turn_key {
                let _ = s.storage.release_run_turn(sid, *seq);
            }
            return json_err(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "too many concurrent runs",
            );
        }
    };
    let cancel = s.cancel_rx.clone();
    match s
        .agent
        .run_turn(&session_id, &req.prompt, None, Some(cancel))
        .await
    {
        Ok(out) => {
            let response = serde_json::json!({
                "session_id": session_id,
                "final_text": out.final_text,
                "turns_used": out.turns_used,
                "tool_calls_made": out.tool_calls_made,
                "usage": {
                    "prompt_tokens": out.usage.prompt_tokens,
                    "completion_tokens": out.usage.completion_tokens,
                    "total_tokens": out.usage.total_tokens,
                },
            });
            if let Some((sid, seq)) = &turn_key {
                if let Err(e) =
                    s.storage
                        .complete_run_turn(sid, *seq, &response.to_string(), unix_now_secs())
                {
                    return json_err(
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        &format!("recording turn result: {e}"),
                    );
                }
            }
            (axum::http::StatusCode::OK, axum::response::Json(response))
        }
        Err(AgentError::Cancelled) => {
            if let Some((sid, seq)) = &turn_key {
                let _ = s.storage.release_run_turn(sid, *seq);
            }
            json_err(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "run cancelled (daemon shutting down)",
            )
        }
        Err(e) => {
            if let Some((sid, seq)) = &turn_key {
                let _ = s.storage.release_run_turn(sid, *seq);
            }
            json_err(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                &e.to_string(),
            )
        }
    }
}

/// Phase 9 hardening: structured access log (method/path/status/latency
/// only — never headers, bodies, prompts, or tokens).
async fn access_log(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let start = std::time::Instant::now();
    let resp = next.run(req).await;
    tracing::info!(
        method = %method,
        path = %path,
        status = resp.status().as_u16(),
        elapsed_ms = start.elapsed().as_millis() as u64,
        "daemon request"
    );
    resp
}

async fn wait_for_termination_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        ctrl_c.await;
    }
}

/// Watch channel + task that flips cancellation to `true` on the next Ctrl-C
/// or termination signal. Abort/await the handle when the turn ends so no
/// signal-watcher task is left dangling.
fn spawn_signal_canceller() -> (watch::Receiver<bool>, tokio::task::JoinHandle<()>) {
    let (tx, rx) = watch::channel(false);
    let handle = tokio::spawn(async move {
        wait_for_termination_signal().await;
        let _ = tx.send(true);
    });
    (rx, handle)
}

async fn wait_watch_true(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

async fn cmd_daemon(
    config_path: Option<&Path>,
    addr: Option<String>,
    port: Option<u16>,
) -> Result<()> {
    let mut cfg = load_config(config_path)?;
    if let Some(a) = addr {
        cfg.runtime.daemon_addr = a;
    }
    if let Some(p) = port {
        let mut sa: std::net::SocketAddr = cfg
            .runtime
            .daemon_addr
            .parse()
            .map_err(|e| anyhow!("invalid daemon addr: {e}"))?;
        sa.set_port(p);
        cfg.runtime.daemon_addr = sa.to_string();
    }
    cfg.validate().map_err(|e| anyhow!(e))?;
    init_tracing(&cfg);
    let storage = open_storage(&cfg)?;
    let approvals = Arc::new(ApprovalQueue::new(cfg.runtime.daemon_approval_timeout_secs));
    let agent = Arc::new(build_agent_with_tool_context(
        &cfg,
        storage.clone(),
        true,
        daemon_tool_context(&cfg, storage.clone(), approvals.clone()),
    )?);
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let cutoff = retention_cutoff(unix_now_secs(), cfg.runtime.audit_retention_days);
    if let Err(e) = storage.prune_audit_log(&cfg.agent.profile_id, cutoff) {
        tracing::warn!(error = %e, "startup audit retention prune failed");
    }
    spawn_scheduler(
        storage.clone(),
        agent.clone(),
        cfg.agent.profile_id.clone(),
        cancel_rx.clone(),
        cfg.runtime.audit_retention_days,
    );
    let token = cfg.daemon_token();
    if token.is_none() {
        eprintln!(
            "[daemon] WARNING: no {} set — API is unauthenticated but bound to loopback {} only",
            cfg.runtime.daemon_token_env, cfg.runtime.daemon_addr
        );
    }
    let state = Arc::new(DaemonState {
        run_semaphore: Arc::new(tokio::sync::Semaphore::new(
            cfg.runtime.daemon_max_concurrent_runs.max(1),
        )),
        cfg: cfg.clone(),
        storage,
        agent,
        token,
        cancel_rx,
        approvals: approvals.clone(),
    });
    let app = axum::Router::new()
        .route("/health", axum::routing::get(health))
        .route("/sessions", axum::routing::get(list_sessions_handler))
        .route(
            "/sessions/{id}/messages",
            axum::routing::get(get_messages_handler),
        )
        .route("/run", axum::routing::post(run_prompt_handler))
        .route("/approvals", axum::routing::get(list_approvals_handler))
        .route(
            "/approvals/{id}",
            axum::routing::post(resolve_approval_handler),
        )
        // Phase 9 hardening: body-size ceiling + access logging; token auth
        // runs before handlers/extractors for every non-/health route.
        .layer(axum::extract::DefaultBodyLimit::max(
            cfg.runtime.daemon_max_body_bytes,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_auth,
        ))
        .layer(axum::middleware::from_fn(access_log))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(&cfg.runtime.daemon_addr)
        .await
        .with_context(|| format!("binding {}", cfg.runtime.daemon_addr))?;
    println!(
        "erza daemon listening on http://{} (loopback only)",
        cfg.runtime.daemon_addr
    );
    let shutdown_cancel = cancel_tx.clone();
    let shutdown_approvals = approvals.clone();
    let serve_result = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            wait_for_termination_signal().await;
            // Cancel active /run + scheduler turns so graceful shutdown does
            // not wait on long-running work.
            let _ = shutdown_cancel.send(true);
            shutdown_approvals.deny_all();
        })
        .await;
    let _ = cancel_tx.send(true);
    approvals.deny_all();
    serve_result.map_err(|e| anyhow!(e))?;
    println!("erza daemon stopped (graceful shutdown)");
    Ok(())
}

fn init_tracing(cfg: &Config) {
    use std::io::IsTerminal as _;
    let filter = std::env::var("ERZA_LOG").unwrap_or_else(|_| cfg.logging.level.clone());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        // ANSI escapes split field tokens (method\x1b..=) in redirected log files; keep ANSI on TTYs only.
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .try_init();
}

fn cmd_session(config_path: Option<&Path>, action: SessionAction) -> Result<()> {
    let cfg = load_config(config_path)?;
    let storage = open_storage(&cfg)?;
    match action {
        SessionAction::List => {
            let sessions = storage
                .list_sessions(&cfg.agent.profile_id)
                .map_err(|e| anyhow!(e))?;
            if sessions.is_empty() {
                println!("no sessions");
            }
            for s in sessions {
                println!(
                    "{}  msgs={}  updated={}  {}",
                    s.id, s.message_count, s.updated_at, s.title
                );
            }
        }
        SessionAction::Create { title } => {
            let id = storage
                .create_session(&cfg.agent.profile_id, &title)
                .map_err(|e| anyhow!(e))?;
            println!("{id}");
        }
        SessionAction::Show { id } => {
            let msgs = storage.load_messages(&id).map_err(|e| anyhow!(e))?;
            for m in msgs {
                let who = match m.role {
                    erza_core::Role::System => "system",
                    erza_core::Role::User => "user",
                    erza_core::Role::Assistant => "assistant",
                    erza_core::Role::Tool => "tool",
                };
                let text = m.content.clone().unwrap_or_else(|| {
                    m.tool_calls
                        .iter()
                        .map(|c| format!("[tool_call {} {}]", c.name, c.arguments))
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                println!("[{who}] {text}");
            }
        }
        SessionAction::Delete { id } => {
            storage.delete_session(&id).map_err(|e| anyhow!(e))?;
            println!("deleted session {id}");
        }
    }
    Ok(())
}

fn cmd_memory(config_path: Option<&Path>, action: MemoryAction) -> Result<()> {
    let cfg = load_config(config_path)?;
    let storage = open_storage(&cfg)?;
    match action {
        MemoryAction::List => {
            let items = storage
                .list_memory(&cfg.agent.profile_id, 100)
                .map_err(|e| anyhow!(e))?;
            if items.is_empty() {
                println!("no memories");
            }
            for m in items {
                println!("{}  [{}] {}", m.id, m.category, m.content);
            }
        }
        MemoryAction::Add { content, category } => {
            let id = storage
                .add_memory(&cfg.agent.profile_id, &category, &content, None)
                .map_err(|e| anyhow!(e))?;
            println!("{id}");
        }
        MemoryAction::Search { query } => {
            let hits = storage
                .search_memory_mode(
                    &cfg.agent.profile_id,
                    &query,
                    10,
                    &cfg.runtime.memory_search_mode,
                )
                .map_err(|e| anyhow!(e))?;
            if hits.is_empty() {
                println!("no matches");
            }
            for m in hits {
                println!("{}  [{}] {}", m.id, m.category, m.content);
            }
        }
        MemoryAction::Delete { id } => {
            storage.delete_memory(&id).map_err(|e| anyhow!(e))?;
            println!("deleted memory {id}");
        }
    }
    Ok(())
}

async fn cmd_events(config_path: Option<&Path>, action: EventsAction) -> Result<()> {
    use std::io::Write as _;
    let cfg = load_config(config_path)?;
    let storage = open_storage(&cfg)?;
    match action {
        EventsAction::List { pending } => {
            let events = if pending {
                storage.list_pending_events(&cfg.agent.profile_id, 100)
            } else {
                storage.list_events(&cfg.agent.profile_id, None, 100)
            }
            .map_err(|e| anyhow!(e))?;
            if events.is_empty() {
                println!("no events");
            }
            for ev in &events {
                let err = ev
                    .last_error
                    .as_deref()
                    .map(|e| format!(" error={e}"))
                    .unwrap_or_default();
                println!(
                    "{} {} status={} attempts={} session={} created={}{}",
                    ev.id,
                    ev.event_type,
                    ev.status,
                    ev.attempts,
                    ev.session_id.as_deref().unwrap_or("-"),
                    ev.created_at,
                    err
                );
            }
            Ok(())
        }
        EventsAction::Dispatch {
            file,
            url,
            token_env,
        } => {
            if file.is_some() == url.is_some() {
                return Err(anyhow!(
                    "exactly one of --file <path> or --url <https-url> is required"
                ));
            }
            let pending = storage
                .list_pending_events(&cfg.agent.profile_id, 100)
                .map_err(|e| anyhow!(e))?;
            let total = pending.len();
            let mut sent = 0usize;
            let mut failed = 0usize;
            if let Some(path) = &file {
                let mut out = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .with_context(|| format!("opening events file {}", path.display()))?;
                for ev in &pending {
                    let line = serde_json::to_string(ev).map_err(|e| anyhow!(e))?;
                    match writeln!(out, "{line}").and_then(|_| out.flush()) {
                        Ok(()) => {
                            storage.mark_event_sent(&ev.id).map_err(|e| anyhow!(e))?;
                            sent += 1;
                        }
                        Err(e) => {
                            storage
                                .mark_event_failed(&ev.id, &e.to_string())
                                .map_err(|e| anyhow!(e))?;
                            failed += 1;
                        }
                    }
                }
            } else if let Some(url) = &url {
                erza_core::collab::validate_http_endpoint(url).map_err(|e| anyhow!(e))?;
                let token = cfg.secret_from_env(&token_env);
                let client = reqwest::Client::new();
                for ev in &pending {
                    let mut req = client.post(url).json(ev);
                    if let Some(t) = &token {
                        req = req.bearer_auth(t);
                    }
                    let outcome = match req.send().await {
                        Ok(resp) if resp.status().is_success() => Ok(()),
                        Ok(resp) => Err(format!("http {}", resp.status())),
                        Err(e) => Err(e.to_string()),
                    };
                    match outcome {
                        Ok(()) => {
                            storage.mark_event_sent(&ev.id).map_err(|e| anyhow!(e))?;
                            sent += 1;
                        }
                        Err(e) => {
                            storage
                                .mark_event_failed(&ev.id, &e)
                                .map_err(|e| anyhow!(e))?;
                            failed += 1;
                        }
                    }
                }
            }
            println!("dispatched: sent={sent} failed={failed} total={total}");
            Ok(())
        }
    }
}

fn build_collab_request<'a>(
    cfg: &'a Config,
    kind: &str,
    title: &str,
    description: &str,
    criterion: &[String],
) -> Result<(erza_core::collab::PlannedRequest, &'a str)> {
    match kind {
        "sana" => {
            let planned = erza_core::collab::sana_handoff(
                &cfg.collab.sana_endpoint,
                title,
                description,
                &criterion.iter().map(String::as_str).collect::<Vec<_>>(),
            )
            .map_err(|e| anyhow!(e))?;
            Ok((planned, cfg.collab.sana_token_env.as_str()))
        }
        "clickup" => {
            let planned =
                erza_core::collab::clickup_task(&cfg.collab.clickup_endpoint, title, description)
                    .map_err(|e| anyhow!(e))?;
            Ok((planned, cfg.collab.clickup_token_env.as_str()))
        }
        "github" => {
            let planned =
                erza_core::collab::github_issue(&cfg.collab.github_endpoint, title, description)
                    .map_err(|e| anyhow!(e))?;
            Ok((planned, cfg.collab.github_token_env.as_str()))
        }
        other => Err(anyhow!(
            "unknown collab kind '{other}' (expected sana|clickup|github)"
        )),
    }
}

fn redact_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "[REDACTED]")
    }
}

/// Read at most `max_bytes` of a response body (never unbounded), and redact
/// any echo of the bearer token before surfacing it in errors.
async fn read_bounded_body(mut resp: reqwest::Response, max_bytes: usize, secret: &str) -> String {
    let mut buf = Vec::new();
    while buf.len() < max_bytes {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if chunk.is_empty() {
                    break;
                }
                let take = (max_bytes - buf.len()).min(chunk.len());
                buf.extend_from_slice(&chunk[..take]);
                if take < chunk.len() {
                    break;
                }
            }
            _ => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    redact_secret(text.trim(), secret)
}

async fn cmd_collab(config_path: Option<&Path>, action: CollabAction) -> Result<()> {
    let cfg = load_config(config_path)?;
    match action {
        CollabAction::Plan {
            kind,
            title,
            description,
            criterion,
        } => {
            let (planned, _) = build_collab_request(&cfg, &kind, &title, &description, &criterion)?;
            // Plan is always a dry-run preview: print the exact planned request,
            // send nothing, regardless of collab.dry_run.
            let payload = serde_json::json!({
                "dry_run": cfg.collab.dry_run,
                "planned_not_sent": true,
                "method": planned.method,
                "url": planned.url,
                "body": planned.body,
            });
            println!("{payload}");
            Ok(())
        }
        CollabAction::Send {
            kind,
            title,
            description,
            criterion,
        } => {
            if cfg.collab.dry_run {
                return Err(anyhow!(
                    "collab send refused: collab.dry_run is true; set collab.dry_run = false (or ERZA_COLLAB_DRY_RUN=false) to enable live sends"
                ));
            }
            let (planned, token_env) =
                build_collab_request(&cfg, &kind, &title, &description, &criterion)?;
            let token = cfg.secret_from_env(token_env).ok_or_else(|| {
                anyhow!(
                    "collab send {kind}: token env var {token_env} is not set; refusing to send"
                )
            })?;
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| anyhow!("building HTTP client: {e}"))?;
            let method = reqwest::Method::from_bytes(planned.method.as_bytes())
                .map_err(|e| anyhow!("invalid planned method '{}': {e}", planned.method))?;
            let resp = client
                .request(method, &planned.url)
                .bearer_auth(&token)
                .json(&planned.body)
                .send()
                .await
                .map_err(|e| anyhow!("collab send {kind} to {} failed: {e}", planned.url))?;
            let status = resp.status();
            if !status.is_success() {
                let snippet = read_bounded_body(resp, 512, &token).await;
                let detail = if snippet.is_empty() {
                    String::new()
                } else {
                    format!(": {snippet}")
                };
                return Err(anyhow!(
                    "collab send {kind} failed: HTTP {} from {}{detail}",
                    status.as_u16(),
                    planned.url
                ));
            }
            let summary = serde_json::json!({
                "sent": true,
                "kind": kind,
                "method": planned.method,
                "url": planned.url,
                "status": status.as_u16(),
            });
            println!("{summary}");
            Ok(())
        }
    }
}

fn cmd_schedule(config_path: Option<&Path>, action: ScheduleAction) -> Result<()> {
    let cfg = load_config(config_path)?;
    let storage = open_storage(&cfg)?;
    match action {
        ScheduleAction::Add {
            name,
            prompt,
            every_secs,
        } => {
            let id = storage
                .add_schedule(
                    &cfg.agent.profile_id,
                    &name,
                    &prompt,
                    every_secs.min(i64::MAX as u64) as i64,
                )
                .map_err(|e| anyhow!(e))?;
            println!("{id}");
        }
        ScheduleAction::List => {
            let jobs = storage
                .list_schedules(&cfg.agent.profile_id)
                .map_err(|e| anyhow!(e))?;
            if jobs.is_empty() {
                println!("no schedules");
            }
            for j in &jobs {
                println!(
                    "{} {} every={}s enabled={} next={} last={}",
                    j.id,
                    j.name,
                    j.every_secs,
                    j.enabled,
                    j.next_run_at,
                    j.last_run_at
                        .map(|t| t.to_string())
                        .unwrap_or_else(|| "-".into())
                );
            }
        }
        ScheduleAction::Delete { id } => {
            storage.delete_schedule(&id).map_err(|e| anyhow!(e))?;
            println!("deleted schedule {id}");
        }
    }
    Ok(())
}

fn retention_cutoff(now_secs: i64, days: u64) -> i64 {
    let secs = days.saturating_mul(86_400).min(i64::MAX as u64) as i64;
    now_secs.saturating_sub(secs)
}

fn cmd_audit(config_path: Option<&Path>, action: AuditAction) -> Result<()> {
    let cfg = load_config(config_path)?;
    let storage = open_storage(&cfg)?;
    match action {
        AuditAction::List {
            limit,
            event_type,
            tool,
            json,
        } => {
            let query = AuditQuery {
                event_type,
                tool_name: tool,
                since_ts: None,
                limit,
            };
            let rows = storage
                .list_audit_log(&cfg.agent.profile_id, &query)
                .map_err(|e| anyhow!(e))?;
            if json {
                println!("{}", serde_json::to_string(&rows).map_err(|e| anyhow!(e))?);
            } else if rows.is_empty() {
                println!("no audit events");
            } else {
                for row in rows {
                    println!(
                        "{} {} {} tool={} call={} session={} detail={}",
                        row.id,
                        row.created_at,
                        row.event_type,
                        row.tool_name.as_deref().unwrap_or("-"),
                        row.call_id.as_deref().unwrap_or("-"),
                        row.session_id.as_deref().unwrap_or("-"),
                        row.detail
                    );
                }
            }
            Ok(())
        }
        AuditAction::Prune { older_than_days } => {
            let cutoff = retention_cutoff(unix_now_secs(), older_than_days);
            let removed = storage
                .prune_audit_log(&cfg.agent.profile_id, cutoff)
                .map_err(|e| anyhow!(e))?;
            println!("pruned {removed} audit row(s) older than {older_than_days} day(s)");
            Ok(())
        }
    }
}

fn cmd_storage(config_path: Option<&Path>, action: StorageAction) -> Result<()> {
    match action {
        StorageAction::Migrate { sqlite } => {
            let url = postgres_url_from_env()?.ok_or_else(|| anyhow!("POSTGRES_URL is not set"))?;
            let cfg = load_config(config_path)?;
            let path = sqlite.unwrap_or_else(|| cfg.database_path());
            let report = migrate_sqlite_to_postgres(&path, &url)
                .map_err(|e| anyhow!("migrating to postgres storage (POSTGRES_URL): {e}"))?;
            for entry in &report.tables {
                println!(
                    "{}: source={} inserted={} target={}",
                    entry.table, entry.source, entry.inserted, entry.target
                );
            }
            println!("migration complete");
            Ok(())
        }
    }
}

/// Phase 11 scheduler: daemon-side tick that runs due interval jobs through
/// the agent loop, each in its own `scheduled:<name>` session. Shutdown
/// cancels active runs and stops the tick; an interrupted job remains due and
/// runs after the next daemon start.
fn spawn_scheduler(
    storage: Arc<dyn Storage>,
    agent: Arc<AgentLoop>,
    profile_id: String,
    cancel_rx: watch::Receiver<bool>,
    audit_retention_days: u64,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(5));
        let mut shutdown_rx = cancel_rx.clone();
        let mut last_prune = unix_now_secs();
        loop {
            tokio::select! {
                _ = ticker.tick() => {}
                _ = wait_watch_true(&mut shutdown_rx) => break,
            }
            if *cancel_rx.borrow() {
                break;
            }
            let now_ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if now_ts.saturating_sub(last_prune) >= 86_400 {
                let cutoff = retention_cutoff(now_ts, audit_retention_days);
                match storage.prune_audit_log(&profile_id, cutoff) {
                    Ok(removed) => {
                        tracing::info!(removed, "audit retention prune completed");
                    }
                    Err(e) => tracing::warn!(error = %e, "audit retention prune failed"),
                }
                last_prune = now_ts;
            }
            let due = storage
                .claim_due_schedules(&profile_id, now_ts)
                .unwrap_or_default();
            for job in due {
                if *cancel_rx.borrow() {
                    break;
                }
                let title = format!("scheduled:{}", job.name);
                match storage.create_session(&profile_id, &title) {
                    Ok(sid) => {
                        match agent
                            .run_turn(&sid, &job.prompt, None, Some(cancel_rx.clone()))
                            .await
                        {
                            Ok(out) => tracing::info!(
                                job = %job.name,
                                session = %sid,
                                tool_calls = out.tool_calls_made,
                                "scheduled run completed"
                            ),
                            Err(e) => tracing::warn!(
                                job = %job.name,
                                session = %sid,
                                error = %e,
                                "scheduled run failed"
                            ),
                        }
                    }
                    Err(e) => {
                        tracing::warn!(job = %job.name, error = %e, "scheduled run: session create failed")
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cfg() -> Config {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Config::default_for(
            std::env::temp_dir().join(format!("erza-cli-storage-{}-{nanos}", std::process::id())),
        )
    }

    #[test]
    fn retention_cutoff_handles_zero_and_overflow_safely() {
        assert_eq!(retention_cutoff(1000, 0), 1000);
        assert_eq!(retention_cutoff(100_000, 1), 100_000 - 86_400);
        assert_eq!(retention_cutoff(1000, u64::MAX), i64::MIN + 1001);
    }

    #[test]
    fn postgres_url_from_trims_and_ignores_empty() {
        assert_eq!(postgres_url_from(None), None);
        assert_eq!(postgres_url_from(Some("   ")), None);
        assert_eq!(
            postgres_url_from(Some(" postgres://localhost/erza ")).as_deref(),
            Some("postgres://localhost/erza")
        );
    }

    #[test]
    fn storage_selection_uses_sqlite_without_postgres_url() {
        let cfg = temp_cfg();
        let storage = open_storage_with(&cfg, None).unwrap();
        assert_eq!(storage.backend_name(), "sqlite");
    }

    #[cfg(unix)]
    fn non_utf8_os_string() -> OsString {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![b'p', 0xff, 0xfe])
    }

    #[cfg(windows)]
    fn non_utf8_os_string() -> OsString {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0xD800])
    }

    #[test]
    fn postgres_url_from_os_handles_unicode_and_empty() {
        assert_eq!(postgres_url_from_os(None).unwrap(), None);
        assert_eq!(
            postgres_url_from_os(Some(OsString::from("   "))).unwrap(),
            None
        );
        assert_eq!(
            postgres_url_from_os(Some(OsString::from(" postgres://localhost/erza "))).unwrap(),
            Some("postgres://localhost/erza".to_string())
        );
    }

    #[test]
    fn postgres_url_from_os_rejects_non_utf8_naming_variable() {
        let err = postgres_url_from_os(Some(non_utf8_os_string()))
            .unwrap_err()
            .to_string();
        assert!(err.contains("POSTGRES_URL"), "err: {err}");
        assert!(err.contains("UTF-8"), "err: {err}");
    }

    #[test]
    fn database_descriptor_reports_selected_backend() {
        let cfg = temp_cfg();
        assert_eq!(
            database_descriptor("postgres", &cfg.database_path()),
            "postgres (POSTGRES_URL)"
        );
        let sqlite = database_descriptor("sqlite", &cfg.database_path());
        assert!(sqlite.starts_with("sqlite ("), "sqlite: {sqlite}");
        assert!(
            sqlite.contains(&cfg.database_path().display().to_string()),
            "sqlite: {sqlite}"
        );
    }

    #[test]
    fn tool_context_applies_profile_tool_policy() {
        let mut cfg = temp_cfg();
        cfg.runtime.allow_write_tools = true;
        cfg.runtime.allowed_tools = vec!["read_file".into(), "list_directory".into()];
        cfg.runtime.denied_tools = vec!["read_file".into()];
        let reg = default_registry();
        let names: Vec<String> = reg
            .model_definitions(&tool_context(&cfg))
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, vec!["list_directory"]);
    }

    #[test]
    fn daemon_tool_context_uses_queue_approver_only_for_prompt_mode() {
        let mut cfg = temp_cfg();
        let storage: Arc<dyn Storage> =
            Arc::new(SqliteStorage::open_in_memory("erza", "Erza").unwrap());
        let approvals = Arc::new(ApprovalQueue::new(5));

        cfg.runtime.approval_mode = "deny".into();
        cfg.runtime.allow_write_tools = false;
        let denied_ctx = daemon_tool_context(&cfg, storage.clone(), approvals.clone());
        assert!(denied_ctx.approver.is_none());
        let names: Vec<String> = default_registry()
            .model_definitions(&denied_ctx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(!names.iter().any(|n| n == "write_file"), "names: {names:?}");

        cfg.runtime.approval_mode = "prompt".into();
        let prompt_ctx = daemon_tool_context(&cfg, storage, approvals);
        assert!(prompt_ctx.approver.is_some());
        let names: Vec<String> = default_registry()
            .model_definitions(&prompt_ctx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert!(names.iter().any(|n| n == "write_file"), "names: {names:?}");
    }

    #[test]
    fn storage_selection_fails_fast_without_leaking_url_secret() {
        let cfg = temp_cfg();
        let err =
            match open_storage_with(&cfg, Some("postgres://user:supersecret@127.0.0.1:1/erza")) {
                Ok(_) => panic!("expected connection error"),
                Err(e) => format!("{e:#}"),
            };
        assert!(err.contains("POSTGRES_URL"), "err: {err}");
        assert!(!err.contains("supersecret"), "leaked secret: {err}");
    }
}

//! Erza CLI: init / doctor / config / run / chat / session / memory / tools / skills.
//! Thin presentation layer over erza-agent; all agent logic lives in the crates.

use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use erza_agent::{discover_skills, AgentLoop, ContextBuilder};
use erza_core::{Config, StreamEvent};
use erza_storage::Storage;
use erza_tools::{default_registry, ToolContext};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

const SOUL_TEMPLATE: &str = include_str!("../../../profiles/erza/SOUL.md");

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
    /// Create a fresh Erza profile (config, SOUL.md, workspace, skills) in the data dir.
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

#[tokio::main]
async fn main() -> Result<()> {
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

fn open_storage(cfg: &Config) -> Result<Arc<Storage>> {
    std::fs::create_dir_all(&cfg.runtime.data_dir)
        .with_context(|| format!("creating data dir {}", cfg.runtime.data_dir.display()))?;
    let db_path = cfg.database_path();
    Storage::open(&db_path, &cfg.agent.profile_id, &cfg.agent.name)
        .map(Arc::new)
        .map_err(|e| anyhow!("opening database {}: {e}", db_path.display()))
}

/// Shared tool context: workspace jail + write policy from config (ADR-0007).
/// With approval_mode="prompt" (and writes not pre-approved), each Write/shell
/// call asks the operator on stderr/stdin. Best suited to `erza run`; in
/// `chat` mode stdin is the conversation loop, so prompting is opt-in only.
fn tool_context(cfg: &Config) -> ToolContext {
    let base = ToolContext::new(cfg.runtime.workspace.clone(), cfg.runtime.allow_write_tools);
    if cfg.runtime.approval_mode == "prompt" && !cfg.runtime.allow_write_tools {
        base.with_approver(Arc::new(|tool: &str, summary: &str| {
            eprintln!(
                "\n[approval needed] tool '{tool}'\n  args: {summary}\nAllow this call? [y/N]"
            );
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
        }))
    } else {
        base
    }
}

fn build_agent(cfg: &Config, storage: Arc<Storage>, no_stream: bool) -> Result<AgentLoop> {
    std::fs::create_dir_all(&cfg.runtime.workspace)
        .with_context(|| format!("creating workspace {}", cfg.runtime.workspace.display()))?;
    let provider = erza_llm::build_provider(cfg).map_err(|e| anyhow!(e))?;
    let registry = Arc::new(default_registry());
    // System instructions: base + SOUL identity (stable section).
    let mut system = String::from(
        "You are Erza, running on the Erza Runtime (a Rust-native agent framework). Follow the identity and rules below.\n",
    );
    let soul_path = cfg.soul_path();
    match std::fs::read_to_string(&soul_path) {
        Ok(soul) => {
            system.push_str("\n# Identity\n");
            system.push_str(&soul);
        }
        Err(e) => {
            tracing::warn!(
                "SOUL.md not found at {} ({e}); using minimal identity",
                soul_path.display()
            );
            system.push_str("\n# Identity\nYou are Erza, AI Engineering Coordinator.\n");
        }
    }
    let skills = discover_skills(&cfg.skills_dir());
    let skills_index: Vec<String> = skills
        .iter()
        .map(|s| format!("{}: {}", s.name, s.description))
        .collect();
    let ctx = ContextBuilder::new(system, skills_index, cfg.runtime.context_token_budget);
    let tool_ctx = tool_context(cfg);
    Ok(AgentLoop::new(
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
    ))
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
    }
}

fn cmd_init(data_dir: Option<PathBuf>) -> Result<()> {
    let data_dir = data_dir.unwrap_or_else(Config::default_data_dir);
    let cfg = Config::default_for(data_dir.clone());
    std::fs::create_dir_all(&data_dir)?;
    std::fs::create_dir_all(&cfg.runtime.workspace)?;
    std::fs::create_dir_all(cfg.skills_dir().join("engineering-coordination"))?;
    // SOUL.md
    let soul_path = cfg.soul_path();
    if let Some(parent) = soul_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !soul_path.exists() {
        std::fs::write(&soul_path, SOUL_TEMPLATE)?;
    }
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
    let _storage = open_storage(&cfg)?;
    println!("Erza profile initialised.");
    println!("  data dir : {}", data_dir.display());
    println!("  config   : {}", cfg_path.display());
    println!("  identity : {}", soul_path.display());
    println!("  workspace: {}", cfg.runtime.workspace.display());
    println!("  database : {}", cfg.database_path().display());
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
    // Database (temp-open creates schema; use a probe via open)
    match open_storage(&cfg) {
        Ok(_) => println!(
            "[PASS] database: {} opens and migrates",
            cfg.database_path().display()
        ),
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
    // SOUL
    let soul = cfg.soul_path();
    check(
        soul.is_file(),
        "identity",
        &format!("SOUL.md at {}", soul.display()),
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
    if failures > 0 {
        return Err(anyhow!("doctor found {failures} failing check(s)"));
    }
    println!("doctor: all checks passed");
    Ok(())
}

async fn get_or_create_session(
    storage: &Storage,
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
    let sid = get_or_create_session(&storage, &cfg, session, &prompt_text).await?;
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
    let outcome = agent.run_turn(&sid, &prompt_text, tx, None).await;
    if let Some(h) = printer {
        let _ = h.await;
        if cfg.provider.streaming && !no_stream {
            println!();
        }
    }
    let outcome = outcome.map_err(|e| anyhow!(e))?;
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
    let sid = get_or_create_session(&storage, &cfg, session, "chat").await?;
    let agent = build_agent(&cfg, storage.clone(), no_stream)?;
    println!("Erza chat — session {sid}. Type /exit to quit.");
    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    while let Some(line) = lines.next_line().await? {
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
        match agent.run_turn(&sid, &line, tx, None).await {
            Ok(outcome) => {
                if let Some(h) = printer {
                    let _ = h.await;
                    println!();
                } else {
                    println!("{}", outcome.final_text);
                }
            }
            Err(e) => {
                if let Some(h) = printer {
                    let _ = h.await;
                }
                eprintln!("error: {e}");
            }
        }
        print!("> ");
        use std::io::Write;
        let _ = std::io::stdout().flush();
    }
    Ok(())
}

fn init_tracing(cfg: &Config) {
    let filter = std::env::var("ERZA_LOG").unwrap_or_else(|_| cfg.logging.level.clone());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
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
                .search_memory(&cfg.agent.profile_id, &query, 10)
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

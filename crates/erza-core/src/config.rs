use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Human name of the profile, e.g. "Erza".
    pub name: String,
    /// Stable profile id; used to namespace sessions/memory in storage.
    pub profile_id: String,
    // Note: there is deliberately no identity/soul path here. Erza's
    // identity is compiled into the core system prompt
    // (`erza_agent::prompt::erza_system_instructions`), never loaded from
    // an external file. Older configs containing a `soul_path` key still
    // load: serde ignores the unknown field.
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// "openai-compatible" | "mock" (more adapters later; see ADR-0003).
    pub name: String,
    pub base_url: String,
    pub model: String,
    /// Name of the environment variable holding the API key. The secret itself
    /// is never stored in config (ADR-0004).
    #[serde(default = "default_key_env")]
    pub api_key_env: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default = "default_true")]
    pub streaming: bool,
    /// Opt-in provider prompt caching: when true, requests carry a stable
    /// per-profile `prompt_cache_key` so providers with prefix caching can
    /// reuse the (stable) system-prompt prefix. Off by default; providers
    /// that do not support the field ignore it (Phase 6).
    #[serde(default)]
    pub prompt_caching: bool,
}

fn default_key_env() -> String {
    "ERZA_API_KEY".to_string()
}
fn default_timeout() -> u64 {
    120
}
fn default_max_tokens() -> u32 {
    4096
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    pub data_dir: PathBuf,
    pub workspace: PathBuf,
    #[serde(default = "default_max_turns")]
    pub max_turns: usize,
    #[serde(default = "default_max_tool_calls")]
    pub max_tool_calls_per_turn: usize,
    /// When false, write/patch tools are denied (read-only agent) unless
    /// `approval_mode = "prompt"` asks the operator per call (ADR-0007).
    #[serde(default)]
    pub allow_write_tools: bool,
    /// Write/shell approval policy: "deny" (default) or "prompt" (ask operator).
    #[serde(default = "default_approval_mode")]
    pub approval_mode: String,
    /// Approximate token budget for history sent to the model each turn.
    #[serde(default = "default_context_budget")]
    pub context_token_budget: usize,
    /// Daemon bind address (loopback only, enforced). Phase 9.
    #[serde(default = "default_daemon_addr")]
    pub daemon_addr: String,
    /// Env var holding the daemon API token (never the token itself).
    #[serde(default = "default_daemon_token_env")]
    pub daemon_token_env: String,
    /// Memory retrieval mode: "keyword" (FTS5), "semantic" (local TF-IDF
    /// cosine over stored memories), or "hybrid" (semantic first, keyword
    /// fill). Default "keyword" (Phase 6; ADR-0006 memory seam).
    #[serde(default = "default_memory_mode")]
    pub memory_search_mode: String,
    /// Phase 9 hardening: maximum HTTP request body size for the daemon.
    #[serde(default = "default_daemon_max_body")]
    pub daemon_max_body_bytes: usize,
    /// Phase 9 hardening: maximum prompt length accepted by POST /run.
    #[serde(default = "default_daemon_max_prompt_chars")]
    pub daemon_max_prompt_chars: usize,
    /// Phase 9 hardening: maximum concurrent POST /run executions (429 beyond).
    #[serde(default = "default_daemon_max_concurrent")]
    pub daemon_max_concurrent_runs: usize,
    /// Per-profile tool allowlist (Phase 7). Empty = all permitted by
    /// permission policy; non-empty = only these tool names are offered and
    /// executable.
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// Per-profile tool denylist (Phase 7). Always wins over `allowed_tools`.
    #[serde(default)]
    pub denied_tools: Vec<String>,
    /// Audit-log retention in days (Phase 7): daemon prunes `audit_log` rows
    /// older than this on startup and at most once per 24h. CLI `erza audit
    /// prune` is explicit. Must be >= 1.
    #[serde(default = "default_audit_retention_days")]
    pub audit_retention_days: u64,
    /// Daemon approval queue wait timeout in seconds (Phase 7). Pending
    /// approvals left unresolved longer than this are denied. Must be >= 1.
    #[serde(default = "default_daemon_approval_timeout_secs")]
    pub daemon_approval_timeout_secs: u64,
    /// OS-level shell sandbox mode (Phase 7): "none" (default) or "bwrap"
    /// (bubblewrap on Linux; fails closed when unavailable/unsupported).
    #[serde(default = "default_shell_sandbox")]
    pub shell_sandbox: String,
    /// Subagent turn budget cap (Phase 11). Must be >= 1.
    #[serde(default = "default_subagent_max_turns")]
    pub subagent_max_turns: usize,
    /// Subagent tool-call budget cap (Phase 11). Must be >= 1.
    #[serde(default = "default_subagent_max_tool_calls")]
    pub subagent_max_tool_calls: usize,
}

fn default_shell_sandbox() -> String {
    "none".to_string()
}

fn default_subagent_max_turns() -> usize {
    4
}

fn default_subagent_max_tool_calls() -> usize {
    8
}

fn default_audit_retention_days() -> u64 {
    90
}

fn default_daemon_approval_timeout_secs() -> u64 {
    60
}

fn default_memory_mode() -> String {
    "keyword".to_string()
}
fn default_daemon_max_body() -> usize {
    1_048_576
}
fn default_daemon_max_prompt_chars() -> usize {
    20_000
}
fn default_daemon_max_concurrent() -> usize {
    4
}

fn default_daemon_addr() -> String {
    "127.0.0.1:4319".to_string()
}
fn default_daemon_token_env() -> String {
    "ERZA_DAEMON_TOKEN".to_string()
}

fn default_max_turns() -> usize {
    12
}
fn default_max_tool_calls() -> usize {
    16
}
fn default_context_budget() -> usize {
    24_000
}
fn default_approval_mode() -> String {
    "deny".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    #[serde(default = "default_level")]
    pub level: String,
}

fn default_level() -> String {
    "info".to_string()
}
impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: default_level(),
        }
    }
}

/// Collaboration integrations (Phase 10). Endpoints are URLs (often empty =
/// not configured); tokens are referenced by env-var *name* only (ADR-0004)
/// and resolved at dispatch time. `dry_run = true` (default) means planned
/// payloads are produced locally and nothing is sent over the network.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollabConfig {
    #[serde(default = "default_true")]
    pub dry_run: bool,
    #[serde(default)]
    pub sana_endpoint: String,
    #[serde(default = "default_sana_token_env")]
    pub sana_token_env: String,
    #[serde(default)]
    pub clickup_endpoint: String,
    #[serde(default = "default_clickup_token_env")]
    pub clickup_token_env: String,
    #[serde(default)]
    pub github_endpoint: String,
    #[serde(default = "default_github_token_env")]
    pub github_token_env: String,
}

fn default_sana_token_env() -> String {
    "ERZA_SANA_TOKEN".to_string()
}
fn default_clickup_token_env() -> String {
    "ERZA_CLICKUP_TOKEN".to_string()
}
fn default_github_token_env() -> String {
    "ERZA_GITHUB_TOKEN".to_string()
}

impl Default for CollabConfig {
    fn default() -> Self {
        Self {
            dry_run: true,
            sana_endpoint: String::new(),
            sana_token_env: default_sana_token_env(),
            clickup_endpoint: String::new(),
            clickup_token_env: default_clickup_token_env(),
            github_endpoint: String::new(),
            github_token_env: default_github_token_env(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub agent: AgentConfig,
    pub provider: ProviderConfig,
    pub runtime: RuntimeConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
    #[serde(default)]
    pub collab: CollabConfig,
    /// Directory containing the loaded config file (for relative resolution). Not persisted.
    #[serde(skip)]
    pub config_dir: PathBuf,
}

impl Config {
    /// Default data dir: `$ERZA_DATA_DIR`, else `%LOCALAPPDATA%\erza` (Windows)
    /// or `$XDG_DATA_HOME/erza` / `~/.local/share/erza` (elsewhere).
    pub fn default_data_dir() -> PathBuf {
        if let Ok(d) = std::env::var("ERZA_DATA_DIR") {
            if !d.is_empty() {
                return PathBuf::from(d);
            }
        }
        if let Ok(d) = std::env::var("XDG_DATA_HOME") {
            if !d.is_empty() {
                return PathBuf::from(d).join("erza");
            }
        }
        if let Ok(d) = std::env::var("LOCALAPPDATA") {
            if !d.is_empty() {
                return PathBuf::from(d).join("erza");
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("erza")
    }

    pub fn default_for(data_dir: PathBuf) -> Config {
        let workspace = data_dir.join("workspace");
        Config {
            agent: AgentConfig {
                name: "Erza".to_string(),
                profile_id: "erza".to_string(),
            },
            provider: ProviderConfig {
                name: "openai-compatible".to_string(),
                base_url: "https://openrouter.ai/api/v1".to_string(),
                model: "openai/gpt-4o-mini".to_string(),
                api_key_env: default_key_env(),
                timeout_secs: default_timeout(),
                max_tokens: default_max_tokens(),
                temperature: None,
                streaming: true,
                prompt_caching: false,
            },
            runtime: RuntimeConfig {
                data_dir: data_dir.clone(),
                workspace,
                max_turns: default_max_turns(),
                max_tool_calls_per_turn: default_max_tool_calls(),
                allow_write_tools: false,
                approval_mode: default_approval_mode(),
                context_token_budget: default_context_budget(),
                daemon_addr: default_daemon_addr(),
                daemon_token_env: default_daemon_token_env(),
                memory_search_mode: default_memory_mode(),
                daemon_max_body_bytes: default_daemon_max_body(),
                daemon_max_prompt_chars: default_daemon_max_prompt_chars(),
                daemon_max_concurrent_runs: default_daemon_max_concurrent(),
                allowed_tools: Vec::new(),
                denied_tools: Vec::new(),
                audit_retention_days: default_audit_retention_days(),
                daemon_approval_timeout_secs: default_daemon_approval_timeout_secs(),
                shell_sandbox: default_shell_sandbox(),
                subagent_max_turns: default_subagent_max_turns(),
                subagent_max_tool_calls: default_subagent_max_tool_calls(),
            },
            logging: LoggingConfig::default(),
            collab: CollabConfig::default(),
            config_dir: data_dir,
        }
    }

    /// Load TOML config from `path` (or defaults if the file does not exist and
    /// `path` is the conventional location), then apply environment overrides.
    pub fn load(path: Option<&Path>) -> Result<Config> {
        let cfg_path = path
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| Self::default_data_dir().join("config.toml"));
        let mut config = if cfg_path.exists() {
            let text = std::fs::read_to_string(&cfg_path)
                .map_err(|e| CoreError::Io(format!("reading {}: {e}", cfg_path.display())))?;
            toml::from_str::<Config>(&text)
                .map_err(|e| CoreError::Config(format!("parsing {}: {e}", cfg_path.display())))?
        } else {
            Config::default_for(cfg_path.parent().unwrap_or(Path::new(".")).to_path_buf())
        };
        config.config_dir = cfg_path.parent().unwrap_or(Path::new(".")).to_path_buf();
        config.apply_env_overrides();
        config.validate()?;
        Ok(config)
    }

    /// Environment overrides (highest precedence for the listed keys).
    pub fn apply_env_overrides(&mut self) {
        if let Ok(v) = std::env::var("ERZA_PROVIDER_NAME") {
            if !v.is_empty() {
                self.provider.name = v;
            }
        }
        if let Ok(v) = std::env::var("ERZA_BASE_URL") {
            if !v.is_empty() {
                self.provider.base_url = v;
            }
        }
        if let Ok(v) = std::env::var("ERZA_MODEL") {
            if !v.is_empty() {
                self.provider.model = v;
            }
        }
        if let Ok(v) = std::env::var("ERZA_WORKSPACE") {
            if !v.is_empty() {
                self.runtime.workspace = PathBuf::from(v);
            }
        }
        if let Ok(v) = std::env::var("ERZA_ALLOW_WRITE_TOOLS") {
            self.runtime.allow_write_tools = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Ok(v) = std::env::var("ERZA_APPROVAL_MODE") {
            if !v.is_empty() {
                self.runtime.approval_mode = v;
            }
        }
        if let Ok(v) = std::env::var("ERZA_PROMPT_CACHING") {
            self.provider.prompt_caching = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Ok(v) = std::env::var("ERZA_MEMORY_SEARCH_MODE") {
            if !v.is_empty() {
                self.runtime.memory_search_mode = v;
            }
        }
        if let Ok(v) = std::env::var("ERZA_COLLAB_DRY_RUN") {
            self.collab.dry_run = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Ok(v) = std::env::var("ERZA_SHELL_SANDBOX") {
            if !v.is_empty() {
                self.runtime.shell_sandbox = v;
            }
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.agent.profile_id.trim().is_empty() {
            return Err(CoreError::Config(
                "agent.profile_id must not be empty".into(),
            ));
        }
        if self.provider.model.trim().is_empty() {
            return Err(CoreError::Config("provider.model must not be empty".into()));
        }
        if self.provider.name != "mock" && self.provider.base_url.trim().is_empty() {
            return Err(CoreError::Config(
                "provider.base_url must not be empty".into(),
            ));
        }
        if self.runtime.max_turns == 0 {
            return Err(CoreError::Config("runtime.max_turns must be >= 1".into()));
        }
        // Daemon must stay on loopback (no unauthenticated network API, spec §7.9).
        match self.runtime.daemon_addr.parse::<std::net::SocketAddr>() {
            Ok(addr) if addr.ip().is_loopback() => {}
            Ok(addr) => {
                return Err(CoreError::Config(format!(
                "runtime.daemon_addr {addr} is not loopback; Erza daemon must bind loopback only"
            )))
            }
            Err(e) => {
                return Err(CoreError::Config(format!(
                    "runtime.daemon_addr '{}' is invalid: {e}",
                    self.runtime.daemon_addr
                )))
            }
        }
        if !matches!(self.runtime.approval_mode.as_str(), "deny" | "prompt") {
            return Err(CoreError::Config(format!(
                "runtime.approval_mode must be 'deny' or 'prompt', got '{}'",
                self.runtime.approval_mode
            )));
        }
        if !matches!(
            self.runtime.memory_search_mode.as_str(),
            "keyword" | "semantic" | "hybrid"
        ) {
            return Err(CoreError::Config(format!(
                "runtime.memory_search_mode must be 'keyword', 'semantic' or 'hybrid', got '{}'",
                self.runtime.memory_search_mode
            )));
        }
        if self.runtime.daemon_max_body_bytes == 0
            || self.runtime.daemon_max_prompt_chars == 0
            || self.runtime.daemon_max_concurrent_runs == 0
        {
            return Err(CoreError::Config(
                "runtime.daemon_max_* limits must all be >= 1".into(),
            ));
        }
        for (field, tools) in [
            ("allowed_tools", &self.runtime.allowed_tools),
            ("denied_tools", &self.runtime.denied_tools),
        ] {
            if tools.iter().any(|t| t.trim().is_empty() || t.trim() != t) {
                return Err(CoreError::Config(format!(
                    "runtime.{field} entries must be non-empty tool names without surrounding whitespace"
                )));
            }
        }
        if self.runtime.audit_retention_days == 0 {
            return Err(CoreError::Config(
                "runtime.audit_retention_days must be >= 1".into(),
            ));
        }
        if self.runtime.daemon_approval_timeout_secs == 0 {
            return Err(CoreError::Config(
                "runtime.daemon_approval_timeout_secs must be >= 1".into(),
            ));
        }
        if !matches!(self.runtime.shell_sandbox.as_str(), "none" | "bwrap") {
            return Err(CoreError::Config(format!(
                "runtime.shell_sandbox must be 'none' or 'bwrap', got '{}'",
                self.runtime.shell_sandbox
            )));
        }
        if self.runtime.subagent_max_turns == 0 {
            return Err(CoreError::Config(
                "runtime.subagent_max_turns must be >= 1".into(),
            ));
        }
        if self.runtime.subagent_max_tool_calls == 0 {
            return Err(CoreError::Config(
                "runtime.subagent_max_tool_calls must be >= 1".into(),
            ));
        }
        Ok(())
    }

    pub fn database_path(&self) -> PathBuf {
        self.runtime.data_dir.join("erza.db")
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.runtime.data_dir.join("skills")
    }

    /// Resolve the daemon token from its env var. Never persisted or printed.
    pub fn daemon_token(&self) -> Option<String> {
        match std::env::var(&self.runtime.daemon_token_env) {
            Ok(v) if !v.trim().is_empty() => Some(v),
            _ => None,
        }
    }

    /// Resolve any named secret env var (collab tokens etc.). Never persisted/printed.
    pub fn secret_from_env(&self, var_name: &str) -> Option<String> {
        match std::env::var(var_name) {
            Ok(v) if !v.trim().is_empty() => Some(v),
            _ => None,
        }
    }

    /// Resolve the configured API key from its environment variable. Never persisted.
    pub fn api_key(&self) -> Option<String> {
        match std::env::var(&self.provider.api_key_env) {
            Ok(v) if !v.trim().is_empty() => Some(v),
            _ => None,
        }
    }

    /// Human-readable config dump with secrets redacted (safe for `doctor`/`config show`).
    pub fn redacted_summary(&self) -> String {
        format!(
            "agent: {} ({})\nprovider: {} model={} base_url={} api_key_env={} api_key_present={}\nworkspace: {}\ndata_dir: {}\nallow_write_tools: {} approval_mode={} allowed_tools=[{}] denied_tools=[{}] audit_retention_days={} daemon_addr={} daemon_auth={} daemon_max_body={} daemon_max_prompt_chars={} daemon_max_concurrent={} daemon_approval_timeout={} shell_sandbox={} subagent_max_turns={} subagent_max_tool_calls={}\nmax_turns: {} streaming: {} prompt_caching={} memory_search={} collab_dry_run={}",
            self.agent.name,
            self.agent.profile_id,
            self.provider.name,
            self.provider.model,
            self.provider.base_url,
            self.provider.api_key_env,
            self.api_key().is_some(),
            self.runtime.workspace.display(),
            self.runtime.data_dir.display(),
            self.runtime.allow_write_tools,
            self.runtime.approval_mode,
            self.runtime.allowed_tools.join(","),
            self.runtime.denied_tools.join(","),
            self.runtime.audit_retention_days,
            self.runtime.daemon_addr,
            self.daemon_token().is_some(),
            self.runtime.daemon_max_body_bytes,
            self.runtime.daemon_max_prompt_chars,
            self.runtime.daemon_max_concurrent_runs,
            self.runtime.daemon_approval_timeout_secs,
            self.runtime.shell_sandbox,
            self.runtime.subagent_max_turns,
            self.runtime.subagent_max_tool_calls,
            self.runtime.max_turns,
            self.provider.streaming,
            self.provider.prompt_caching,
            self.runtime.memory_search_mode,
            self.collab.dry_run,
        )
    }

    pub fn to_toml(&self) -> Result<String> {
        let mut clone = self.clone();
        clone.config_dir = PathBuf::new();
        toml::to_string_pretty(&clone).map_err(|e| CoreError::Config(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_toml_and_applies_defaults() {
        let text = r#"
            [agent]
            name = "Erza"
            profile_id = "erza"
            [provider]
            name = "mock"
            base_url = ""
            model = "mock-model"
            [runtime]
            data_dir = "data"
            workspace = "ws"
        "#;
        let cfg: Config = toml::from_str(text).expect("parse");
        assert_eq!(cfg.provider.api_key_env, "ERZA_API_KEY");
        assert!(cfg.provider.streaming);
        assert!(!cfg.runtime.allow_write_tools);
        // Phase 6/9/10 defaults for configs written before those fields existed.
        assert!(!cfg.provider.prompt_caching);
        assert_eq!(cfg.runtime.memory_search_mode, "keyword");
        assert!(cfg.runtime.daemon_max_body_bytes >= 1);
        assert!(cfg.collab.dry_run);
        assert_eq!(cfg.collab.sana_token_env, "ERZA_SANA_TOKEN");
    }

    #[test]
    fn tool_policy_defaults_and_parses_from_toml() {
        let minimal = r#"
            [agent]
            name = "Erza"
            profile_id = "erza"
            [provider]
            name = "mock"
            base_url = ""
            model = "mock-model"
            [runtime]
            data_dir = "data"
            workspace = "ws"
        "#;
        let cfg: Config = toml::from_str(minimal).expect("parse minimal");
        assert!(cfg.runtime.allowed_tools.is_empty());
        assert!(cfg.runtime.denied_tools.is_empty());

        let with_policy = r#"
            [agent]
            name = "Erza"
            profile_id = "erza"
            [provider]
            name = "mock"
            base_url = ""
            model = "mock-model"
            [runtime]
            data_dir = "data"
            workspace = "ws"
            allowed_tools = ["read_file", "list_directory"]
            denied_tools = ["search_files"]
        "#;
        let cfg: Config = toml::from_str(with_policy).expect("parse policy");
        assert_eq!(
            cfg.runtime.allowed_tools,
            vec!["read_file", "list_directory"]
        );
        assert_eq!(cfg.runtime.denied_tools, vec!["search_files"]);
    }

    #[test]
    fn validate_rejects_blank_or_padded_tool_policy_entries() {
        let mut cfg = Config::default_for(PathBuf::from("data"));
        cfg.runtime.allowed_tools = vec!["".into()];
        let err = cfg.validate().expect_err("empty allowlist entry must fail");
        assert!(err.to_string().contains("allowed_tools"), "err: {err}");

        cfg.runtime.allowed_tools = vec![" read_file ".into()];
        let err = cfg
            .validate()
            .expect_err("padded allowlist entry must fail");
        assert!(err.to_string().contains("allowed_tools"), "err: {err}");

        cfg.runtime.allowed_tools = vec![];
        cfg.runtime.denied_tools = vec!["   ".into()];
        let err = cfg.validate().expect_err("blank denylist entry must fail");
        assert!(err.to_string().contains("denied_tools"), "err: {err}");

        cfg.runtime.denied_tools = vec![];
        cfg.validate().expect("empty policy is valid");
    }

    #[test]
    fn audit_retention_defaults_parses_and_validates() {
        let minimal = r#"
            [agent]
            name = "Erza"
            profile_id = "erza"
            [provider]
            name = "mock"
            base_url = ""
            model = "mock-model"
            [runtime]
            data_dir = "data"
            workspace = "ws"
        "#;
        let cfg: Config = toml::from_str(minimal).expect("parse minimal");
        assert_eq!(cfg.runtime.audit_retention_days, 90);

        let custom = minimal.replace(
            "workspace = \"ws\"",
            "workspace = \"ws\"\naudit_retention_days = 30",
        );
        let cfg: Config = toml::from_str(&custom).expect("parse custom");
        assert_eq!(cfg.runtime.audit_retention_days, 30);

        let mut cfg = Config::default_for(PathBuf::from("data"));
        cfg.runtime.audit_retention_days = 0;
        let err = cfg.validate().expect_err("0 retention days must fail");
        assert!(
            err.to_string().contains("audit_retention_days"),
            "err: {err}"
        );
    }

    #[test]
    fn daemon_approval_timeout_defaults_parses_and_validates() {
        let minimal = r#"
            [agent]
            name = "Erza"
            profile_id = "erza"
            [provider]
            name = "mock"
            base_url = ""
            model = "mock-model"
            [runtime]
            data_dir = "data"
            workspace = "ws"
        "#;
        let cfg: Config = toml::from_str(minimal).expect("parse minimal");
        assert_eq!(cfg.runtime.daemon_approval_timeout_secs, 60);

        let custom = minimal.replace(
            "workspace = \"ws\"",
            "workspace = \"ws\"\ndaemon_approval_timeout_secs = 15",
        );
        let cfg: Config = toml::from_str(&custom).expect("parse custom");
        assert_eq!(cfg.runtime.daemon_approval_timeout_secs, 15);

        let mut cfg = Config::default_for(PathBuf::from("data"));
        cfg.runtime.daemon_approval_timeout_secs = 0;
        let err = cfg.validate().expect_err("0 timeout must fail");
        assert!(
            err.to_string().contains("daemon_approval_timeout_secs"),
            "err: {err}"
        );
    }

    #[test]
    fn shell_sandbox_defaults_parses_and_validates() {
        let minimal = r#"
            [agent]
            name = "Erza"
            profile_id = "erza"
            [provider]
            name = "mock"
            base_url = ""
            model = "mock-model"
            [runtime]
            data_dir = "data"
            workspace = "ws"
        "#;
        let cfg: Config = toml::from_str(minimal).expect("parse minimal");
        assert_eq!(cfg.runtime.shell_sandbox, "none");

        let custom = minimal.replace(
            "workspace = \"ws\"",
            "workspace = \"ws\"\nshell_sandbox = \"bwrap\"",
        );
        let cfg: Config = toml::from_str(&custom).expect("parse custom");
        assert_eq!(cfg.runtime.shell_sandbox, "bwrap");

        let mut cfg = Config::default_for(PathBuf::from("data"));
        cfg.runtime.shell_sandbox = "firejail".into();
        let err = cfg.validate().expect_err("invalid sandbox must fail");
        assert!(err.to_string().contains("shell_sandbox"), "err: {err}");
    }

    #[test]
    fn subagent_limits_default_parse_and_validate() {
        let minimal = r#"
            [agent]
            name = "Erza"
            profile_id = "erza"
            [provider]
            name = "mock"
            base_url = ""
            model = "mock-model"
            [runtime]
            data_dir = "data"
            workspace = "ws"
        "#;
        let cfg: Config = toml::from_str(minimal).expect("parse minimal");
        assert_eq!(cfg.runtime.subagent_max_turns, 4);
        assert_eq!(cfg.runtime.subagent_max_tool_calls, 8);
        assert!(cfg.redacted_summary().contains("subagent_max_turns=4"));

        let custom = minimal.replace(
            "workspace = \"ws\"",
            "workspace = \"ws\"\nsubagent_max_turns = 2\nsubagent_max_tool_calls = 3",
        );
        let cfg: Config = toml::from_str(&custom).expect("parse custom");
        assert_eq!(cfg.runtime.subagent_max_turns, 2);
        assert_eq!(cfg.runtime.subagent_max_tool_calls, 3);

        let mut cfg = Config::default_for(PathBuf::from("data"));
        cfg.runtime.subagent_max_turns = 0;
        let err = cfg.validate().expect_err("0 subagent turns must fail");
        assert!(err.to_string().contains("subagent_max_turns"), "err: {err}");

        cfg.runtime.subagent_max_turns = 4;
        cfg.runtime.subagent_max_tool_calls = 0;
        let err = cfg.validate().expect_err("0 subagent tool calls must fail");
        assert!(
            err.to_string().contains("subagent_max_tool_calls"),
            "err: {err}"
        );
    }

    #[test]
    fn redacted_summary_never_contains_secret() {
        std::env::set_var("ERZA_TEST_KEY_X", "super-secret-value-123");
        let mut cfg = Config::default_for(PathBuf::from("data"));
        cfg.provider.api_key_env = "ERZA_TEST_KEY_X".into();
        let s = cfg.redacted_summary();
        assert!(s.contains("api_key_present=true"));
        assert!(!s.contains("super-secret-value-123"));
        std::env::remove_var("ERZA_TEST_KEY_X");
    }
}

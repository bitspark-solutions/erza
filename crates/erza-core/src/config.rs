use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Human name of the profile, e.g. "Erza".
    pub name: String,
    /// Stable profile id; used to namespace sessions/memory in storage.
    pub profile_id: String,
    /// Path to SOUL.md identity file (relative paths resolve against the config dir).
    #[serde(default = "default_soul")]
    pub soul_path: String,
}

fn default_soul() -> String {
    "profiles/erza/SOUL.md".to_string()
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub agent: AgentConfig,
    pub provider: ProviderConfig,
    pub runtime: RuntimeConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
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
                soul_path: default_soul(),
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
            },
            logging: LoggingConfig::default(),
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
        Ok(())
    }

    pub fn soul_path(&self) -> PathBuf {
        let p = PathBuf::from(&self.agent.soul_path);
        if p.is_absolute() {
            p
        } else {
            self.config_dir.join(p)
        }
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
            "agent: {} ({})\nprovider: {} model={} base_url={} api_key_env={} api_key_present={}\nworkspace: {}\ndata_dir: {}\nallow_write_tools: {} approval_mode={} daemon_addr={} daemon_auth={}\nmax_turns: {} streaming: {}",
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
            self.runtime.daemon_addr,
            self.daemon_token().is_some(),
            self.runtime.max_turns,
            self.provider.streaming,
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

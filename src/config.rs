//! `config.toml` load/save — card C2 step 1.
//!
//! Spec basis: desktop rev 4 §7b (settings form: corpus path, model
//! endpoint, management surface, MCP port/bind, families filter), §10
//! (config & data layout), §12 (the model-endpoint API key lives only in
//! `config.toml`, mode 0600; never logged).
//!
//! Data-dir naming (card C2 step 1): spec §10 pins `~/.local/share/fmv`
//! (XDG data dir, configurable). The binary is `vtrex` (operator-confirmed
//! rename of the spec's `fmv`), but the spec text wins for the data-dir
//! name — noted here, not silently renamed.
//!
//! Field order matters for TOML: scalar/array fields come before the
//! `[model]`/`[mcp]` tables (a value after a table does not serialize).

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Sentinel value carried by the masked config view (GET /api/config) when
/// an API key is set. A PUT carrying this value preserves the stored key —
/// the mask is never written back over a real key.
#[allow(dead_code)] // wired in step 6: GET/PUT /api/config masking
pub const PUT_PRESERVE: &str = "<redacted>";

/// Errors from config load/save/validate.
#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(toml::de::Error),
    Serialize(toml::ser::Error),
    Invalid(Vec<String>),
    NoDataDirRoot,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "config io: {e}"),
            ConfigError::Parse(e) => write!(f, "config parse: {e}"),
            ConfigError::Serialize(e) => write!(f, "config serialize: {e}"),
            ConfigError::Invalid(problems) => {
                write!(f, "config invalid: {}", problems.join("; "))
            }
            ConfigError::NoDataDirRoot => {
                write!(
                    f,
                    "no data-dir root: set VTREX_DATA_DIR, XDG_DATA_HOME, or HOME"
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(e: std::io::Error) -> Self {
        ConfigError::Io(e)
    }
}

/// Management surface preference (spec §7b/§9: `gui` | `tui`, recorded by
/// install detection, overridable per invocation). Default `tui`: the
/// daemon is headless-first-class (spec rev 4, non-goal "GUI never
/// required").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Management {
    #[default]
    Tui,
    Gui,
}

/// Keyword search mode (spec §11 / rev-4 Q4: fts5 default, scan fallback).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    #[default]
    Fts5,
    Scan,
}

/// Model endpoint settings (spec §7b). The field ships in v1; semantic
/// search/ask is gated to v1.1 (rev-4 Q3). `api_key` is optional and
/// secret: only ever at rest in `config.toml` (mode 0600), never logged
/// (the manual `Debug` impl below masks it).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEndpoint {
    /// OpenAI-compatible / Ollama / llama.cpp base URL. Empty = unset.
    #[serde(default)]
    pub base_url: String,
    /// Model name. Empty = unset.
    #[serde(default)]
    pub model: String,
    /// Optional API key. Secret — see module docs; never logged.
    #[serde(default)]
    pub api_key: String,
    /// Embedding model for v1.1 semantic search. Empty = use `model`.
    #[serde(default)]
    pub embed_model: String,
    /// Chat model for v1.1 ask mode. Empty = use `model`.
    #[serde(default)]
    pub chat_model: String,
    /// Embedding dimensions. 0 = auto-detect from the first response.
    #[serde(default)]
    pub dims: u32,
    /// Chunks per /v1/embeddings request during the build action.
    #[serde(default = "default_batch_size")]
    pub batch_size: u32,
    /// Reserved for bounded in-flight embedding requests; S1 embeds
    /// sequentially and accepts the field for forward compatibility.
    #[serde(default = "default_concurrency")]
    pub concurrency: u32,
}

fn default_batch_size() -> u32 {
    32
}

fn default_concurrency() -> u32 {
    2
}

impl Default for ModelEndpoint {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 32,
            concurrency: 2,
        }
    }
}

/// Manual Debug: the API key must never reach a log line via `{:?}`.
impl fmt::Debug for ModelEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelEndpoint")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("embed_model", &self.embed_model)
            .field("chat_model", &self.chat_model)
            .field("dims", &self.dims)
            .field("batch_size", &self.batch_size)
            .field("concurrency", &self.concurrency)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    "<unset>"
                } else {
                    "<redacted>"
                },
            )
            .finish()
    }
}

fn default_bind() -> String {
    "127.0.0.1".to_string()
}

fn default_port() -> u16 {
    8420
}

/// MCP/control-API bind + port (spec §7b/§12: loopback or tailnet; never
/// WAN without TLS — bind choice is the operator's, the daemon stays
/// headless-first-class). `auth_token`: bearer token, enforced by the
/// daemon when non-empty (remote-bind card step 3); empty = no auth.
/// `allowed_hosts`: extra Host-header values the MCP endpoint accepts
/// beyond the loopback trio (remote-bind card steps 1-2). Extras APPEND
/// only — the loopback trio of the RUSTSEC-2026-0189 fix can never be
/// removed by config. Config-file only this card: not in CONFIG_KEYS, not
/// in the TUI/GUI editors.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub auth_token: String,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            port: default_port(),
            auth_token: String::new(),
            allowed_hosts: Vec::new(),
        }
    }
}

/// Manual Debug: the bearer token is a credential and must never reach a
/// log line via `{:?}`.
impl fmt::Debug for McpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpConfig")
            .field("bind", &self.bind)
            .field("port", &self.port)
            .field(
                "auth_token",
                &if self.auth_token.is_empty() {
                    "<unset>"
                } else {
                    "<redacted>"
                },
            )
            .field("allowed_hosts", &self.allowed_hosts)
            .finish()
    }
}
/// The whole `config.toml`. Container-level `#[serde(default)]` so partial
/// files load with documented defaults (a missing `[mcp]` table still gets
/// 127.0.0.1:8420).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Corpus folder (the user's torrent-client download folder). Empty =
    /// unconfigured; readiness row 1 then says "point me at your download
    /// folder" (spec §7a).
    pub corpus_path: String,
    /// Management surface preference (install detection records it).
    pub management: Management,
    /// Families filter (spec §7b: optional subset; empty = all families).
    pub families: Vec<String>,
    /// Keyword search mode (fts5 default).
    pub search_mode: SearchMode,
    /// Model endpoint (v1 field; v1.1 features).
    pub model: ModelEndpoint,
    /// MCP bind/port/token.
    pub mcp: McpConfig,
}

impl Config {
    /// Shape validation (spec §12 security posture; catches typos at the
    /// door instead of at bind time). Enum values are validated by serde
    /// (unknown variant = load error).
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut problems = Vec::new();
        // Cross-platform absolute check (Path::is_absolute): POSIX "/..." and
        // Windows "C:\..." / UNC "\\..." per target. A literal starts_with('/')
        // rejected every Windows path — found by the 2026-12-15 Win11 e2e.
        if !self.corpus_path.is_empty() && !Path::new(&self.corpus_path).is_absolute() {
            problems
                .push("corpus_path must be an absolute path (or empty = unconfigured)".to_string());
        }
        let bind = self.mcp.bind.trim();
        if bind.is_empty() {
            problems.push("mcp.bind must not be empty".to_string());
        } else if bind.chars().any(char::is_whitespace) {
            problems.push("mcp.bind must not contain whitespace".to_string());
        }
        if self.mcp.port == 0 {
            problems.push("mcp.port must be 1-65535".to_string());
        }
        for host in &self.mcp.allowed_hosts {
            if host.trim().is_empty() {
                problems.push(
                    "mcp.allowed_hosts entries must be non-empty \"host\" or \"host:port\" \
                     strings (e.g. \"daemon.tailnet.ts.net:8420\")"
                        .to_string(),
                );
            }
        }
        let url = self.model.base_url.trim();
        if !(url.is_empty() || url.starts_with("http://") || url.starts_with("https://")) {
            problems.push("model.base_url must be http:// or https:// (or empty)".to_string());
        }
        if !self.model.base_url.trim().is_empty() {
            if self.model.batch_size == 0 {
                problems.push("model.batch_size must be at least 1 (or unset)".to_string());
            }
            if self.model.concurrency == 0 {
                problems.push("model.concurrency must be at least 1 (or unset)".to_string());
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    /// `host:port` for the daemon listener (env override `VTREX_LISTEN_ADDR`
    /// wins — C1 contract; kept for compatibility).
    pub fn listen_addr(&self) -> String {
        format!("{}:{}", self.mcp.bind, self.mcp.port)
    }
}

/// Resolve the data dir (spec §10: `~/.local/share/fmv`, XDG data dir,
/// configurable). Precedence: `VTREX_DATA_DIR` (operator/test override) >
/// `$XDG_DATA_HOME/fmv` > `$HOME/.local/share/fmv`.
pub fn data_dir() -> Result<PathBuf, ConfigError> {
    if let Ok(dir) = std::env::var("VTREX_DATA_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    if let Ok(base) = std::env::var("XDG_DATA_HOME") {
        let base = PathBuf::from(&base);
        if base.is_absolute() {
            return Ok(base.join("fmv"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(&home);
        if home.is_absolute() {
            return Ok(home.join(".local/share").join("fmv"));
        }
    }
    Err(ConfigError::NoDataDirRoot)
}

/// `<data_dir>/config.toml` (spec §10 layout).
pub fn config_path() -> Result<PathBuf, ConfigError> {
    Ok(data_dir()?.join("config.toml"))
}

/// Load `<path>`; a missing file yields `Config::default()` (first-run).
/// A present file must parse, validate, and gets its mode tightened to
/// 0600 if looser (spec §12: the API key lives in config.toml, mode 0600).
pub fn load_from(path: &Path) -> Result<Config, ConfigError> {
    if !path.exists() {
        return Ok(Config::default());
    }
    let text = fs::read_to_string(path)?;
    let config: Config = toml::from_str(&text).map_err(ConfigError::Parse)?;
    config.validate().map_err(ConfigError::Invalid)?;
    #[cfg(unix)]
    tighten_to_0600(path);
    Ok(config)
}

/// Persist `config` as pretty TOML at `<path>` (creating parent dirs),
/// mode 0600 on unix.
#[allow(dead_code)] // wired in step 6: PUT /api/config
pub fn save_to(config: &Config, path: &Path) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(config).map_err(ConfigError::Serialize)?;
    fs::write(path, text)?;
    #[cfg(unix)]
    set_mode_0600(path)?;
    Ok(())
}

/// Load via [`config_path`] (env-resolved data dir).
pub fn load() -> Result<Config, ConfigError> {
    load_from(&config_path()?)
}

/// Save via [`config_path`].
#[allow(dead_code)] // wired in step 6: PUT /api/config
pub fn save(config: &Config) -> Result<(), ConfigError> {
    save_to(config, &config_path()?)
}

#[cfg(unix)]
#[allow(dead_code)] // wired in step 6: save path
fn set_mode_0600(path: &Path) -> Result<(), ConfigError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_mode_0600(_path: &Path) -> Result<(), ConfigError> {
    Ok(())
}

/// Warn-and-tighten on load when an existing config.toml is looser than
/// 0600 (it may carry an API key — spec §12).
#[cfg(unix)]
fn tighten_to_0600(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        let mode = meta.permissions().mode() & 0o777;
        if mode != 0o600 {
            eprintln!(
                "vtrex: tightening {path:?} from mode {mode:o} to 0600 (spec §12: config.toml may carry the model API key)"
            );
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unique-per-test temp dir (parallel-safe; cleaned at test end).
    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vtrex-c2-config-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tempdir create");
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    fn sample_config() -> Config {
        Config {
            corpus_path: "/srv/fmv-vault".to_string(),
            management: Management::Gui,
            families: vec![
                "Doctrine & Field Manuals".to_string(),
                "Training & Courses".to_string(),
            ],
            search_mode: SearchMode::Scan,
            model: ModelEndpoint {
                base_url: "http://127.0.0.1:1234/v1".to_string(),
                model: "qwen3-embedding:0.6b".to_string(),
                api_key: "fixture-secret-value".to_string(),
                ..Default::default()
            },
            mcp: McpConfig {
                bind: "100.69.81.92".to_string(),
                port: 9420,
                auth_token: String::new(),
                allowed_hosts: vec!["daemon.tailnet.ts.net:8420".to_string()],
            },
        }
    }

    #[test]
    fn round_trip_preserves_every_field() {
        let dir = tempdir("roundtrip");
        let path = dir.join("config.toml");
        let config = sample_config();
        save_to(&config, &path).expect("save");
        let loaded = load_from(&path).expect("load");
        assert_eq!(loaded, config);
        assert_eq!(loaded.management, Management::Gui);
        assert_eq!(loaded.search_mode, SearchMode::Scan);
        assert_eq!(loaded.families.len(), 2);
        assert_eq!(loaded.mcp.port, 9420);
        cleanup(&dir);
    }

    #[test]
    fn missing_file_yields_documented_defaults() {
        let dir = tempdir("missing");
        let path = dir.join("nested").join("config.toml");
        let config = load_from(&path).expect("load missing");
        assert_eq!(config, Config::default());
        assert_eq!(config.management, Management::Tui); // headless-first-class
        assert_eq!(config.search_mode, SearchMode::Fts5); // rev-4 Q4
        assert_eq!(config.mcp.bind, "127.0.0.1");
        assert_eq!(config.mcp.port, 8420);
        assert!(config.families.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn partial_file_loads_with_defaults_for_missing_sections() {
        let dir = tempdir("partial");
        let path = dir.join("config.toml");
        fs::write(&path, "corpus_path = \"/tmp/vault\"\n").expect("write");
        let config = load_from(&path).expect("load partial");
        assert_eq!(config.corpus_path, "/tmp/vault");
        assert_eq!(config.mcp.bind, "127.0.0.1");
        assert_eq!(config.mcp.port, 8420);
        assert_eq!(config.management, Management::Tui);
        cleanup(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn save_sets_mode_0600_and_load_tightens_looser_modes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir("modes");
        let path = dir.join("config.toml");

        let config = sample_config();
        save_to(&config, &path).expect("save");
        let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "saved config.toml must be 0600");

        // Looser mode (as a stray chmod or an editor might leave it) gets
        // tightened on load, loudly.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod 644");
        let _loaded = load_from(&path).expect("load loose");
        let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "load must tighten 0644 -> 0600");
        cleanup(&dir);
    }

    #[test]
    fn debug_never_prints_the_api_key() {
        let config = sample_config();
        let debug = format!("{config:?}");
        assert!(
            debug.contains("<redacted>"),
            "key must mask in Debug: {debug}"
        );
        assert!(!debug.contains("fixture-secret-value"));
        let unset = Config::default();
        assert!(format!("{unset:?}").contains("<unset>"));
        // The bearer token is a credential too: masked in Debug.
        let with_token = Config {
            mcp: McpConfig {
                auth_token: "fixture-bearer-value".to_string(),
                ..McpConfig::default()
            },
            ..Config::default()
        };
        let debug = format!("{with_token:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("fixture-bearer-value"));
    }

    #[test]
    fn unknown_enum_variants_are_load_errors() {
        let dir = tempdir("enums");
        let path = dir.join("config.toml");
        fs::write(&path, "management = \"console\"\n").expect("write");
        assert!(load_from(&path).is_err(), "unknown management variant");
        fs::write(&path, "search_mode = \"elastic\"\n").expect("write");
        assert!(load_from(&path).is_err(), "unknown search_mode variant");
        cleanup(&dir);
    }

    #[test]
    fn validate_catches_shape_problems() {
        let mut config = sample_config();
        assert!(config.validate().is_ok());

        config.corpus_path = "relative/vault".to_string();
        config.mcp.bind = "127.0.0.1 evil".to_string();
        config.mcp.port = 0;
        config.model.base_url = "127.0.0.1:1234".to_string();
        let problems = config.validate().unwrap_err();
        assert_eq!(problems.len(), 4, "expected 4 problems: {problems:?}");

        // Empty corpus_path + empty base_url are legal (unconfigured).
        let blank = Config::default();
        assert!(blank.validate().is_ok());
    }

    #[test]
    fn allowed_hosts_defaults_to_empty() {
        let config = Config::default();
        assert!(
            config.mcp.allowed_hosts.is_empty(),
            "remote-bind card step 1: default is [] — loopback-only MCP"
        );
    }

    #[test]
    fn allowed_hosts_parses_from_toml() {
        let dir = tempdir("allowed-hosts");
        let path = dir.join("config.toml");
        fs::write(
            &path,
            "[mcp]\nbind = '0.0.0.0'\nallowed_hosts = ['daemon.tailnet.ts.net:8420', 'box-2']\n",
        )
        .expect("write");
        let config = load_from(&path).expect("load");
        assert_eq!(
            config.mcp.allowed_hosts,
            vec![
                "daemon.tailnet.ts.net:8420".to_string(),
                "box-2".to_string()
            ]
        );
        assert!(config.validate().is_ok());
        cleanup(&dir);
    }

    #[test]
    fn allowed_hosts_rejects_empty_string_entries() {
        let dir = tempdir("allowed-hosts-empty");
        let path = dir.join("config.toml");
        fs::write(&path, "[mcp]\nallowed_hosts = ['', 'ok-host:8420']\n").expect("write");
        let error = load_from(&path).expect_err("an empty-string entry is a config error");
        let message = error.to_string();
        assert!(
            message.contains("mcp.allowed_hosts"),
            "names the key: {message}"
        );
        assert!(
            message.contains("host:port"),
            "lists the valid form: {message}"
        );
        cleanup(&dir);
    }

    #[test]
    fn model_defaults_survive_old_config_files() {
        // A v1.0 config.toml without the v1.1 fields must deserialize to
        // working defaults (batch 32, concurrency 2, dims auto-detect).
        let dir =
            std::env::temp_dir().join(format!("vtrex-config-defaults-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "corpus_path = ''\n\n[model]\nbase_url = 'http://127.0.0.1:1234/v1'\nmodel = 'test'\napi_key = ''\n",
        )
        .unwrap();
        let config = load_from(&path).expect("load");
        assert_eq!(config.model.batch_size, 32);
        assert_eq!(config.model.concurrency, 2);
        assert_eq!(config.model.dims, 0);
        assert_eq!(config.model.embed_model, "");
        assert!(config.validate().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listen_addr_merges_bind_and_port() {
        let config = sample_config();
        assert_eq!(config.listen_addr(), "100.69.81.92:9420");
        assert_eq!(Config::default().listen_addr(), "127.0.0.1:8420");
    }

    /// Env-dependent chain resolution — one test owns the process env so
    /// parallel tests never race on it (nothing else reads these vars).
    #[test]
    fn data_dir_resolution_chain() {
        let dir = tempdir("datadir");
        // VTREX_DATA_DIR wins outright.
        std::env::set_var("VTREX_DATA_DIR", dir.join("override"));
        std::env::set_var("XDG_DATA_HOME", dir.join("xdg"));
        std::env::set_var("HOME", dir.join("home"));
        assert_eq!(data_dir().expect("data_dir"), dir.join("override"));

        // XDG_DATA_HOME/fmv next (the spec §10 XDG path).
        std::env::remove_var("VTREX_DATA_DIR");
        assert_eq!(data_dir().expect("data_dir"), dir.join("xdg").join("fmv"));

        // $HOME/.local/share/fmv last (the literal spec §10 default).
        std::env::remove_var("XDG_DATA_HOME");
        assert_eq!(
            data_dir().expect("data_dir"),
            dir.join("home").join(".local/share").join("fmv")
        );

        // No env at all -> loud error, not a silent wrong dir.
        std::env::remove_var("HOME");
        assert!(data_dir().is_err());
        cleanup(&dir);
    }
}

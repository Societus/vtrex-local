//! CLI management surfaces — card C4 (M2).
//!
//! `vtrex status` — the CLI readiness surface (spec §7a rows on a
//! terminal). Thin client over the daemon's control API (spec §4: every
//! surface is a thin client of `/api/*`): the payload of `GET
//! /api/status` is the single source of truth, and this module carries
//! ZERO readiness logic of its own. Daemon unreachable → the card's
//! actionable error ("daemon not running — start with `vtrex serve`")
//! and a nonzero exit; a rendered report exits 0 whether ready or not
//! (the report is the deliverable, not the verdict).
//!
//! `vtrex config get/set` — settings round-trip (spec §7b, §10): loads
//! `config.toml` through the SAME serde structs the daemon uses
//! (`config::load_from` / `save_to` — the functions the daemon's
//! `PUT /api/config` handler itself calls), mutates one key, validates,
//! and saves the whole struct back (one field at a time; unrelated
//! fields are never clobbered).
//!
//! Credential posture (card constraint 11, spec §12): `model.api_key`
//! and `mcp.auth_token` are secrets. `get` output shows only `<set>` /
//! `<unset>` — never the value — and `set` never echoes a secret back in
//! its confirmation. The values themselves travel only inside
//! `config.toml` (mode 0600, enforced by `config::save_to`).
//!
//! HTTP: ureq — the allowlist's one HTTP client (C3 scoped it to the
//! parity harness; C4 step 1's "calls the daemon control API" widens its
//! use to this CLI client path — the daemon's `serve` path still never
//! executes it; the Cargo.toml allowlist comment records the expansion).

use std::fmt;
use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::Value;

use crate::config;

/// Status-fetch budget: the daemon is local; five seconds is generous.
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Why `GET /api/status` could not produce a readiness report.
enum FetchError {
    /// Nothing answering at the resolved address.
    Unreachable,
    /// The daemon answered, but not with a 2xx.
    HttpStatus(u16),
    /// 2xx with a body that is not the status JSON.
    BadBody(String),
}

/// The card-mandated actionable error for an unreachable daemon (step 1).
fn unreachable_message(addr: &str) -> String {
    format!("vtrex: daemon not running — start with `vtrex serve` (tried http://{addr}/api/status)")
}

/// `GET http://{addr}/api/status` → the daemon's JSON payload.
fn fetch_status(addr: &str) -> Result<Value, FetchError> {
    let url = format!("http://{addr}/api/status");
    let agent = ureq::AgentBuilder::new().timeout(FETCH_TIMEOUT).build();
    let response = match agent.get(&url).call() {
        Ok(response) => response,
        // ureq 2 folds >=400 into Error::Status; anything else is a
        // transport failure — nothing running at that address.
        Err(ureq::Error::Status(code, _)) => return Err(FetchError::HttpStatus(code)),
        Err(_) => return Err(FetchError::Unreachable),
    };
    let text = response
        .into_string()
        .map_err(|e| FetchError::BadBody(format!("could not read response body: {e}")))?;
    serde_json::from_str(&text).map_err(|e| FetchError::BadBody(e.to_string()))
}

/// Render the status payload for a human. Every rendered field traces to
/// a payload field (the field-for-field test pins the mapping):
///
/// | payload field                          | rendered as                            |
/// |----------------------------------------|----------------------------------------|
/// | rows[].check / ready / detail          | `  ✓/✗ check: detail`                  |
/// | rows[].next_action                     | `    next: …` (when present)           |
/// | ready / next_action                    | `ready: bool — next action: …`         |
/// | action.{action,phase,done,total,message} | `action: name — phase (done/total) — message` |
/// | environment.headless / recommended_management | `environment: … — recommended management: …` |
/// | version / mcp_url                      | header parenthetical / `mcp url:` line |
fn render_status(addr: &str, value: &Value) -> String {
    let mut out = String::new();
    let version = value["version"].as_str().unwrap_or("?");
    let mcp_url = value["mcp_url"].as_str().unwrap_or("?");
    let _ = writeln!(out, "vtrex status — daemon http://{addr} (vtrex {version})");
    out.push('\n');

    if let Some(rows) = value["rows"].as_array() {
        for row in rows {
            let check = row["check"].as_str().unwrap_or("?");
            let ready = row["ready"].as_bool().unwrap_or(false);
            let detail = row["detail"].as_str().unwrap_or("?");
            let mark = if ready { '✓' } else { '✗' };
            let _ = writeln!(out, "  {mark} {check}: {detail}");
            if let Some(next) = row["next_action"].as_str() {
                let _ = writeln!(out, "    next: {next}");
            }
        }
    }
    out.push('\n');

    let ready = value["ready"].as_bool().unwrap_or(false);
    match value["next_action"].as_str() {
        Some(next) => {
            let _ = writeln!(out, "ready: {ready} — next action: {next}");
        }
        None => {
            let _ = writeln!(out, "ready: {ready}");
        }
    }

    // Action progress — the counts live here (done/total) plus the
    // per-row counts carried inside the row details.
    let action = &value["action"];
    let action_name = action["action"].as_str().unwrap_or("none");
    let phase = action["phase"].as_str().unwrap_or("?");
    let done = action["done"].as_u64().unwrap_or(0);
    let total = action["total"].as_u64().unwrap_or(0);
    let message = action["message"].as_str().unwrap_or("");
    let _ = writeln!(
        out,
        "action: {action_name} — {phase} ({done}/{total}) — {message}"
    );

    let headless = value["environment"]["headless"].as_bool().unwrap_or(false);
    let recommended = value["environment"]["recommended_management"]
        .as_str()
        .unwrap_or("?");
    let env_word = if headless { "headless" } else { "graphical" };
    let _ = writeln!(
        out,
        "environment: {env_word} — recommended management: {recommended}"
    );
    let _ = writeln!(out, "mcp url: {mcp_url}");
    out
}

/// `vtrex status` — fetch the daemon's readiness payload and render it.
/// Exits nonzero when the daemon is not running (the card's specified
/// case); a rendered report exits 0 even when the corpus is not ready.
pub fn status_command(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("vtrex status takes no arguments (got: {})", args.join(" "));
        return ExitCode::FAILURE;
    }
    let config = match config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("vtrex: config load failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    // Same resolution `serve` uses: VTREX_LISTEN_ADDR override, else the
    // configured bind:port (config::Config::listen_addr — the same struct
    // method, not a parallel address rule).
    let addr = std::env::var("VTREX_LISTEN_ADDR").unwrap_or_else(|_| config.listen_addr());
    match fetch_status(&addr) {
        Ok(payload) => {
            print!("{}", render_status(&addr, &payload));
            ExitCode::SUCCESS
        }
        Err(FetchError::Unreachable) => {
            eprintln!("{}", unreachable_message(&addr));
            ExitCode::FAILURE
        }
        Err(FetchError::HttpStatus(code)) => {
            eprintln!("vtrex: daemon at http://{addr} answered GET /api/status with HTTP {code}");
            ExitCode::FAILURE
        }
        Err(FetchError::BadBody(detail)) => {
            eprintln!("vtrex: daemon at http://{addr} sent an unreadable status payload: {detail}");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------------
// `vtrex config get [key]` / `vtrex config set key value` — step 2
// ---------------------------------------------------------------------------

/// Every settable config key, in display order (get-all prints this
/// order; the unknown-key error lists them).
const CONFIG_KEYS: [&str; 10] = [
    "corpus_path",
    "management",
    "search_mode",
    "families",
    "model.base_url",
    "model.model",
    "model.api_key",
    "mcp.bind",
    "mcp.port",
    "mcp.auth_token",
];

/// Keys whose values are credentials — masked in every CLI output path
/// (card constraint 11; spec §12).
fn is_secret_key(key: &str) -> bool {
    matches!(key, "model.api_key" | "mcp.auth_token")
}

/// The mask shown for a secret: set-ness only, never the value.
fn mask_secret(value: &str) -> &'static str {
    if value.is_empty() {
        "<unset>"
    } else {
        "<set>"
    }
}

fn management_name(m: config::Management) -> &'static str {
    match m {
        config::Management::Tui => "tui",
        config::Management::Gui => "gui",
    }
}

fn search_mode_name(s: config::SearchMode) -> &'static str {
    match s {
        config::SearchMode::Fts5 => "fts5",
        config::SearchMode::Scan => "scan",
    }
}

/// The printable value of one key (secrets masked), or `None` for an
/// unknown key.
fn key_value(cfg: &config::Config, key: &str) -> Option<String> {
    match key {
        "corpus_path" => Some(cfg.corpus_path.clone()),
        "management" => Some(management_name(cfg.management).to_string()),
        "search_mode" => Some(search_mode_name(cfg.search_mode).to_string()),
        "families" => Some(cfg.families.join(", ")),
        "model.base_url" => Some(cfg.model.base_url.clone()),
        "model.model" => Some(cfg.model.model.clone()),
        "model.api_key" => Some(mask_secret(&cfg.model.api_key).to_string()),
        "mcp.bind" => Some(cfg.mcp.bind.clone()),
        "mcp.port" => Some(cfg.mcp.port.to_string()),
        "mcp.auth_token" => Some(mask_secret(&cfg.mcp.auth_token).to_string()),
        _ => None,
    }
}

/// Failures of the config CLI surface.
enum ConfigCliError {
    /// The underlying config load/save failed.
    Config(config::ConfigError),
    /// The mutated config failed `validate()` — nothing was saved.
    Invalid(Vec<String>),
    /// A key that is not in [`CONFIG_KEYS`].
    UnknownKey(String),
    /// A value that does not fit the key's type/enum.
    BadValue { key: String, problem: String },
}

impl fmt::Display for ConfigCliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigCliError::Config(e) => write!(f, "{e}"),
            ConfigCliError::Invalid(problems) => {
                write!(f, "config invalid (nothing saved): {}", problems.join("; "))
            }
            ConfigCliError::UnknownKey(key) => write!(
                f,
                "unknown config key '{key}' — valid keys: {}",
                CONFIG_KEYS.join(", ")
            ),
            ConfigCliError::BadValue { key, problem } => {
                write!(f, "invalid value for '{key}': {problem}")
            }
        }
    }
}

impl From<config::ConfigError> for ConfigCliError {
    fn from(e: config::ConfigError) -> Self {
        ConfigCliError::Config(e)
    }
}

fn bad_value(key: &str, problem: &str) -> ConfigCliError {
    ConfigCliError::BadValue {
        key: key.to_string(),
        problem: problem.to_string(),
    }
}

/// Mutate one key of `cfg`. Everything else in the struct stays exactly
/// as loaded — the no-clobber guarantee (card pitfall 2).
fn apply_set(cfg: &mut config::Config, key: &str, value: &str) -> Result<(), ConfigCliError> {
    match key {
        "corpus_path" => cfg.corpus_path = value.to_string(),
        "management" => {
            cfg.management = match value {
                "tui" => config::Management::Tui,
                "gui" => config::Management::Gui,
                _ => return Err(bad_value(key, "expected \"tui\" or \"gui\"")),
            }
        }
        "search_mode" => {
            cfg.search_mode = match value {
                "fts5" => config::SearchMode::Fts5,
                "scan" => config::SearchMode::Scan,
                _ => return Err(bad_value(key, "expected \"fts5\" or \"scan\"")),
            }
        }
        // Comma-separated family list; empty string clears the list.
        "families" => {
            cfg.families = value
                .split(',')
                .map(str::trim)
                .filter(|family| !family.is_empty())
                .map(String::from)
                .collect();
        }
        "model.base_url" => cfg.model.base_url = value.to_string(),
        "model.model" => cfg.model.model = value.to_string(),
        "model.api_key" => cfg.model.api_key = value.to_string(),
        "mcp.bind" => cfg.mcp.bind = value.to_string(),
        "mcp.port" => {
            cfg.mcp.port = value
                .parse::<u16>()
                .map_err(|_| bad_value(key, "expected a number (1-65535)"))?
        }
        "mcp.auth_token" => cfg.mcp.auth_token = value.to_string(),
        _ => return Err(ConfigCliError::UnknownKey(key.to_string())),
    }
    Ok(())
}

/// `get` with no key: every key, display order, secrets masked.
fn config_show_all(path: &Path) -> Result<String, ConfigCliError> {
    let cfg = config::load_from(path)?;
    let mut out = String::new();
    for key in CONFIG_KEYS {
        let value = key_value(&cfg, key).expect("CONFIG_KEYS is exhaustive over key_value");
        let _ = writeln!(out, "{key} = {value}");
    }
    Ok(out)
}

/// `get <key>`: one key's value (masked when the key is a secret).
fn config_show_key(path: &Path, key: &str) -> Result<String, ConfigCliError> {
    let cfg = config::load_from(path)?;
    match key_value(&cfg, key) {
        Some(value) => Ok(format!("{key} = {value}\n")),
        None => Err(ConfigCliError::UnknownKey(key.to_string())),
    }
}

/// `set <key> <value>`: load → mutate one key → validate → save the whole
/// struct. The confirmation line masks secrets (never echoes a value back).
fn config_set(path: &Path, key: &str, value: &str) -> Result<String, ConfigCliError> {
    let mut cfg = config::load_from(path)?;
    apply_set(&mut cfg, key, value)?;
    if let Err(problems) = cfg.validate() {
        return Err(ConfigCliError::Invalid(problems));
    }
    config::save_to(&cfg, path)?;
    let shown = if is_secret_key(key) {
        mask_secret(value)
    } else {
        value
    };
    Ok(format!("{key} = {shown}\n"))
}

/// The `vtrex config` entry point core: subcommand dispatch over the
/// resolved config path; `Ok` carries the text to print.
fn config_command_inner(args: &[String]) -> Result<String, ConfigCliError> {
    let path = config::config_path()?;
    let (sub, rest) = match args.split_first() {
        // Bare `vtrex config` = get-all (masked).
        None => return config_show_all(&path),
        Some((sub, rest)) => (sub.as_str(), rest),
    };
    match (sub, rest) {
        ("get", []) => config_show_all(&path),
        ("get", [key]) => config_show_key(&path, key),
        ("set", [key, value]) => config_set(&path, key, value),
        ("get", extra) => Err(ConfigCliError::BadValue {
            key: "get".to_string(),
            problem: format!(
                "takes an optional key — usage: vtrex config get [key] (got {} extra)",
                extra.len()
            ),
        }),
        ("set", extra) => Err(ConfigCliError::BadValue {
            key: "set".to_string(),
            problem: format!(
                "needs a key and a value — usage: vtrex config set key value (got {} argument{})",
                extra.len(),
                if extra.len() == 1 { "" } else { "s" }
            ),
        }),
        (other, _) => Err(ConfigCliError::BadValue {
            key: other.to_string(),
            problem:
                "unknown subcommand — usage: vtrex config get [key] | vtrex config set key value"
                    .to_string(),
        }),
    }
}

/// `vtrex config` — get/set round-trip over `config.toml`. Prints the
/// result on success; config-path errors, unknown keys, bad values, and
/// validation failures all exit nonzero without saving.
pub fn config_command(args: &[String]) -> ExitCode {
    match config_command_inner(args) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("vtrex config: {error}");
            ExitCode::FAILURE
        }
    }
}

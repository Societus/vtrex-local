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
#[derive(Debug)]
enum FetchError {
    /// Nothing answering at the resolved address.
    Unreachable,
    /// The daemon answered, but not with a 2xx.
    HttpStatus(u16),
    /// 2xx with a body that is not the status JSON.
    BadBody(String),
}

/// The card-mandated actionable error for an unreachable daemon (step 1).
/// pub(crate) so the TUI (C5) renders the exact same wording — one
/// source for the string, no parallel copy.
pub(crate) fn unreachable_message(addr: &str) -> String {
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
/// Callers pass the emptiness bit, not the string — a credential
/// value cannot cross this boundary into any printed output.
fn mask_secret(is_set: bool) -> &'static str {
    if is_set {
        "<set>"
    } else {
        "<unset>"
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
        "model.api_key" => Some(mask_secret(!cfg.model.api_key.is_empty()).to_string()),
        "mcp.bind" => Some(cfg.mcp.bind.clone()),
        "mcp.port" => Some(cfg.mcp.port.to_string()),
        "mcp.auth_token" => Some(mask_secret(!cfg.mcp.auth_token.is_empty()).to_string()),
        _ => None,
    }
}

/// Failures of the config CLI surface.
#[derive(Debug)]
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
        mask_secret(!value.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control;
    use std::path::PathBuf;

    /// Unique-per-test temp dir (parallel-safe; cleaned at test end).
    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vtrex-c4-cli-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tempdir create");
        dir
    }

    // --- status -----------------------------------------------------------

    /// The render contract, pinned: every payload field appears in the
    /// output in its documented shape (the field-for-field mapping).
    #[test]
    fn render_status_maps_every_payload_field() {
        let value = serde_json::json!({
            "ready": false,
            "next_action": "build index",
            "rows": [
                {"check": "corpus folder", "ready": true, "detail": "/srv/vault (index.csv found)", "next_action": null},
                {"check": "verified", "ready": true, "detail": "4/4 md files matched", "next_action": null},
                {"check": "extracted", "ready": true, "detail": "MD tree at /data/md", "next_action": null},
                {"check": "keyword index", "ready": false, "detail": "not built", "next_action": "build index"},
                {"check": "semantic (v1.2)", "ready": false, "detail": "planned for v1.2 — no model endpoint configured", "next_action": null},
                {"check": "mcp server", "ready": true, "detail": "listening at http://127.0.0.1:8420/mcp", "next_action": null}
            ],
            "action": {"action": "build-index", "phase": "done", "done": 4, "total": 4, "message": "build-index: 4 pubs indexed", "started_ms": 1, "finished_ms": 2},
            "environment": {"wayland": false, "x11": false, "headless": true, "recommended_management": "tui"},
            "mcp_url": "http://127.0.0.1:8420/mcp",
            "version": "1.2.0"
        });
        let rendered = render_status("127.0.0.1:8420", &value);
        // Header: dialed address + the payload's version.
        assert!(rendered.contains("vtrex status — daemon http://127.0.0.1:8420 (vtrex 1.2.0)"));
        // Rows: ✓/✗ per ready, check + detail verbatim.
        assert!(rendered.contains("  ✓ corpus folder: /srv/vault (index.csv found)"));
        assert!(rendered.contains("  ✓ verified: 4/4 md files matched"));
        assert!(rendered.contains("  ✓ extracted: MD tree at /data/md"));
        assert!(rendered.contains("  ✗ keyword index: not built"));
        assert!(rendered
            .contains("  ✗ semantic (v1.2): planned for v1.2 — no model endpoint configured"));
        assert!(rendered.contains("  ✓ mcp server: listening at http://127.0.0.1:8420/mcp"));
        // Per-row next actions: only the rows that carry one get a line.
        assert_eq!(rendered.matches("    next: build index").count(), 1);
        // Summary: ready + the gating next action.
        assert!(rendered.contains("ready: false — next action: build index"));
        // Action progress: the counts.
        assert!(rendered.contains("action: build-index — done (4/4) — build-index: 4 pubs indexed"));
        // Environment + mcp url.
        assert!(rendered.contains("environment: headless — recommended management: tui"));
        assert!(rendered.contains("mcp url: http://127.0.0.1:8420/mcp"));

        // A fully ready daemon: no next-action segment, idle action line.
        let ready = serde_json::json!({
            "ready": true,
            "next_action": null,
            "rows": [{"check": "corpus folder", "ready": true, "detail": "ok", "next_action": null}],
            "action": {"action": null, "phase": "idle", "done": 0, "total": 0, "message": "no action run yet"},
            "environment": {"headless": true, "recommended_management": "tui"},
            "mcp_url": "http://127.0.0.1:8420/mcp",
            "version": "1.2.0"
        });
        let rendered = render_status("127.0.0.1:8420", &ready);
        assert!(rendered.contains("ready: true"));
        assert!(!rendered.contains("next action:"));
        assert!(rendered.contains("action: none — idle (0/0) — no action run yet"));
    }

    /// ACCEPTANCE: status against a RUNNING daemon on the synthetic 2×2
    /// fixture corpus — verify → extract → build-index through the
    /// control API, then the CLI's fetch path (ureq) against the live
    /// server, field-for-field against the same endpoint via the
    /// hand-rolled test client.
    #[test]
    fn status_field_for_field_against_a_running_daemon_on_the_fixture_corpus() {
        let root = tempdir("status-e2e");
        let fixture = crate::fixtures::generate(&root).expect("generate 2x2 fixture");
        let config = config::Config {
            corpus_path: fixture.corpus.display().to_string(),
            ..Default::default()
        };
        let state =
            control::AppState::new(config, fixture.data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _runtime) = control::tests::spawn_test_server(state);

        // Drive the corpus to ready through the control API.
        for action in ["verify", "extract", "build-index"] {
            let (status, body) =
                control::tests::http("POST", &base, &format!("/api/{action}"), None);
            assert_eq!(status, 202, "{action} accepted: {body}");
            let value = control::tests::wait_phase(&base, std::time::Duration::from_secs(60));
            assert_eq!(
                value["action"]["phase"], "done",
                "{action} finished: {value}"
            );
        }

        // The CLI's fetch path (ureq) vs the same endpoint via the
        // hand-rolled client: identical payloads (single source of truth).
        let addr = base.strip_prefix("http://").expect("http base");
        let payload = fetch_status(addr).expect("fetch_status against the live daemon");
        let (status, body) = control::tests::http("GET", &base, "/api/status", None);
        assert_eq!(status, 200);
        let reference = control::tests::json_of(&body);
        assert_eq!(
            payload, reference,
            "the ureq path sees the same payload as the test client"
        );

        // Field-for-field: the render maps every payload field.
        let rendered = render_status(addr, &payload);
        let rows = payload["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 6, "the six §7a rows");
        for row in rows {
            let check = row["check"].as_str().expect("check");
            let ready = row["ready"].as_bool().expect("ready");
            let detail = row["detail"].as_str().expect("detail");
            let mark = if ready { '✓' } else { '✗' };
            assert!(
                rendered.contains(&format!("  {mark} {check}: {detail}")),
                "row rendered: {check} — output:\n{rendered}"
            );
            if let Some(next) = row["next_action"].as_str() {
                assert!(
                    rendered.contains(&format!("    next: {next}")),
                    "next action rendered: {next}"
                );
            }
        }
        // Fully ready after the three actions; the summary + counts lines
        // carry the payload's own values.
        assert_eq!(
            payload["ready"], true,
            "fixture corpus fully ready: {payload}"
        );
        assert!(rendered.contains("ready: true"));
        let action = &payload["action"];
        assert!(rendered.contains(&format!(
            "action: {} — {} ({}/{}) — {}",
            action["action"].as_str().expect("action name"),
            action["phase"].as_str().expect("phase"),
            action["done"].as_u64().expect("done"),
            action["total"].as_u64().expect("total"),
            action["message"].as_str().expect("message"),
        )));
        assert!(rendered.contains(&format!(
            "mcp url: {}",
            payload["mcp_url"].as_str().expect("mcp_url")
        )));
        assert!(rendered.contains(&format!(
            "(vtrex {})",
            payload["version"].as_str().expect("version")
        )));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Daemon down → the card's actionable error, and fetch_status says
    /// Unreachable (the command maps that to exit 1).
    #[test]
    fn status_reports_unreachable_when_no_daemon_listens() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            listener.local_addr().expect("addr").port()
        };
        let addr = format!("127.0.0.1:{port}");
        match fetch_status(&addr) {
            Err(FetchError::Unreachable) => {}
            other => panic!("expected Unreachable at {addr}, got {other:?}"),
        }
        let message = unreachable_message(&addr);
        assert!(
            message.contains("daemon not running — start with `vtrex serve`"),
            "the card's wording, verbatim: {message}"
        );
        assert!(
            message.contains(&addr),
            "the tried address is named: {message}"
        );
    }

    // --- config -----------------------------------------------------------

    /// ACCEPTANCE: config round-trips — every non-secret key survives
    /// set → get, and the persisted struct matches what the daemon's own
    /// load path would read.
    #[test]
    fn config_round_trip_get_set_get() {
        let dir = tempdir("roundtrip");
        let path = dir.join("config.toml");
        config_set(&path, "corpus_path", "/srv/c4-vault").expect("set corpus_path");
        assert_eq!(
            config_show_key(&path, "corpus_path").expect("get"),
            "corpus_path = /srv/c4-vault\n"
        );
        config_set(&path, "management", "gui").expect("set management");
        assert_eq!(
            config_show_key(&path, "management").expect("get"),
            "management = gui\n"
        );
        config_set(&path, "search_mode", "scan").expect("set search_mode");
        assert_eq!(
            config_show_key(&path, "search_mode").expect("get"),
            "search_mode = scan\n"
        );
        config_set(&path, "families", "Fam A, Fam B").expect("set families");
        assert_eq!(
            config_show_key(&path, "families").expect("get"),
            "families = Fam A, Fam B\n"
        );
        config_set(&path, "model.base_url", "http://127.0.0.1:1234/v1").expect("set base_url");
        assert_eq!(
            config_show_key(&path, "model.base_url").expect("get"),
            "model.base_url = http://127.0.0.1:1234/v1\n"
        );
        config_set(&path, "model.model", "fixture-model").expect("set model");
        assert_eq!(
            config_show_key(&path, "model.model").expect("get"),
            "model.model = fixture-model\n"
        );
        config_set(&path, "mcp.bind", "100.69.81.92").expect("set bind");
        assert_eq!(
            config_show_key(&path, "mcp.bind").expect("get"),
            "mcp.bind = 100.69.81.92\n"
        );
        config_set(&path, "mcp.port", "9420").expect("set port");
        assert_eq!(
            config_show_key(&path, "mcp.port").expect("get"),
            "mcp.port = 9420\n"
        );

        // The persisted struct matches the daemon's load path.
        let loaded = config::load_from(&path).expect("load");
        assert_eq!(loaded.corpus_path, "/srv/c4-vault");
        assert_eq!(loaded.management, config::Management::Gui);
        assert_eq!(loaded.search_mode, config::SearchMode::Scan);
        assert_eq!(
            loaded.families,
            vec!["Fam A".to_string(), "Fam B".to_string()]
        );
        assert_eq!(loaded.model.base_url, "http://127.0.0.1:1234/v1");
        assert_eq!(loaded.model.model, "fixture-model");
        assert_eq!(loaded.mcp.bind, "100.69.81.92");
        assert_eq!(loaded.mcp.port, 9420);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ACCEPTANCE: key masking — secrets show `<set>`/`<unset>`, never
    /// the value, in every output path; the real values live only in the
    /// 0600 file.
    #[test]
    fn config_masks_secrets_in_every_output_path() {
        let dir = tempdir("mask");
        let path = dir.join("config.toml");
        // set: the confirmation masks too.
        let confirmation = config_set(&path, "model.api_key", "c4-fixture-key").expect("set key");
        assert_eq!(confirmation, "model.api_key = <set>\n");
        let confirmation =
            config_set(&path, "mcp.auth_token", "c4-fixture-token").expect("set token");
        assert_eq!(confirmation, "mcp.auth_token = <set>\n");
        // get-all: set-ness only.
        let all = config_show_all(&path).expect("show all");
        assert!(all.contains("model.api_key = <set>"));
        assert!(all.contains("mcp.auth_token = <set>"));
        assert!(
            !all.contains("c4-fixture-key"),
            "the api key must never print: {all}"
        );
        assert!(
            !all.contains("c4-fixture-token"),
            "the token must never print: {all}"
        );
        // get-one: same.
        assert_eq!(
            config_show_key(&path, "model.api_key").expect("get key"),
            "model.api_key = <set>\n"
        );
        assert_eq!(
            config_show_key(&path, "mcp.auth_token").expect("get token"),
            "mcp.auth_token = <set>\n"
        );
        // The real values live only on disk, at 0600.
        let text = std::fs::read_to_string(&path).expect("read file");
        assert!(text.contains("c4-fixture-key"));
        assert!(text.contains("c4-fixture-token"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "config.toml must be 0600");
        }
        // Clearing a secret shows <unset>.
        config_set(&path, "model.api_key", "").expect("clear key");
        assert_eq!(
            config_show_key(&path, "model.api_key").expect("get cleared"),
            "model.api_key = <unset>\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One field changes; everything else in the file survives the round
    /// trip (no clobber).
    #[test]
    fn config_set_changes_one_field_and_preserves_the_rest() {
        let dir = tempdir("clobber");
        let path = dir.join("config.toml");
        let seed = config::Config {
            corpus_path: "/srv/c4-vault".to_string(),
            management: config::Management::Gui,
            families: vec!["Fam A".to_string(), "Fam B".to_string()],
            search_mode: config::SearchMode::Scan,
            model: config::ModelEndpoint {
                base_url: "http://127.0.0.1:1234/v1".to_string(),
                model: "fixture-model".to_string(),
                api_key: "c4-clobber-key".to_string(),
                ..Default::default()
            },
            mcp: config::McpConfig {
                bind: "100.69.81.92".to_string(),
                port: 9420,
                auth_token: String::new(),
                ..Default::default()
            },
        };
        config::save_to(&seed, &path).expect("seed");

        config_set(&path, "corpus_path", "/other/vault").expect("set corpus_path");
        let loaded = config::load_from(&path).expect("load");
        assert_eq!(loaded.corpus_path, "/other/vault", "the one field changed");
        assert_eq!(loaded.management, seed.management);
        assert_eq!(loaded.families, seed.families);
        assert_eq!(loaded.search_mode, seed.search_mode);
        assert_eq!(loaded.model, seed.model, "the secret survived untouched");
        assert_eq!(loaded.mcp, seed.mcp);

        // The families list form.
        config_set(&path, "families", "Fam C, Fam D").expect("set families");
        let loaded = config::load_from(&path).expect("load");
        assert_eq!(
            loaded.families,
            vec!["Fam C".to_string(), "Fam D".to_string()]
        );
        assert_eq!(loaded.corpus_path, "/other/vault", "still no clobber");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bad values are rejected before anything is written; the file on
    /// disk is byte-identical afterwards.
    #[test]
    fn config_set_rejects_bad_values_without_saving() {
        let dir = tempdir("invalid");
        let path = dir.join("config.toml");
        config_set(&path, "corpus_path", "/srv/c4-vault").expect("seed");
        let before = std::fs::read_to_string(&path).expect("read");

        // Type errors.
        let error = config_set(&path, "mcp.port", "abc").unwrap_err();
        assert!(format!("{error}").contains("expected a number"), "{error}");
        let error = config_set(&path, "management", "console").unwrap_err();
        assert!(
            format!("{error}").contains("expected \"tui\" or \"gui\""),
            "{error}"
        );
        let error = config_set(&path, "search_mode", "elastic").unwrap_err();
        assert!(
            format!("{error}").contains("expected \"fts5\" or \"scan\""),
            "{error}"
        );
        // Validate-after-mutate errors (port 0, bad base_url shape).
        let error = config_set(&path, "mcp.port", "0").unwrap_err();
        assert!(format!("{error}").contains("config invalid"), "{error}");
        let error = config_set(&path, "model.base_url", "127.0.0.1:1234").unwrap_err();
        assert!(format!("{error}").contains("config invalid"), "{error}");

        // Nothing was saved through any failed attempt.
        let after = std::fs::read_to_string(&path).expect("read");
        assert_eq!(before, after, "a rejected set must not touch the file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Unknown keys error with the valid-key list (get and set).
    #[test]
    fn config_unknown_keys_error_with_the_valid_list() {
        let dir = tempdir("unknown");
        let path = dir.join("config.toml");
        let error = config_show_key(&path, "corpus").unwrap_err();
        let text = format!("{error}");
        assert!(text.contains("unknown config key 'corpus'"), "{text}");
        assert!(
            text.contains("corpus_path"),
            "the error lists the valid keys: {text}"
        );
        let error = config_set(&path, "nope", "x").unwrap_err();
        assert!(format!("{error}").contains("unknown config key 'nope'"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

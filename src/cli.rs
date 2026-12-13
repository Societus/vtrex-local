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
//! HTTP: ureq — the allowlist's one HTTP client (C3 scoped it to the
//! parity harness; C4 step 1's "calls the daemon control API" widens its
//! use to this CLI client path — the daemon's `serve` path still never
//! executes it; the Cargo.toml allowlist comment records the expansion).

use std::fmt::Write as _;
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
    format!(
        "vtrex: daemon not running — start with `vtrex serve` (tried http://{addr}/api/status)"
    )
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
    let _ = writeln!(out, "action: {action_name} — {phase} ({done}/{total}) — {message}");

    let headless = value["environment"]["headless"].as_bool().unwrap_or(false);
    let recommended = value["environment"]["recommended_management"]
        .as_str()
        .unwrap_or("?");
    let env_word = if headless { "headless" } else { "graphical" };
    let _ = writeln!(out, "environment: {env_word} — recommended management: {recommended}");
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
            eprintln!(
                "vtrex: daemon at http://{addr} sent an unreadable status payload: {detail}"
            );
            ExitCode::FAILURE
        }
    }
}
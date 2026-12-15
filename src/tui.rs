//! TUI management surface — card C5 (M3), spec §4/§7a/§7b/§7c.
//!
//! `vtrex tui` — the ratatui management surface: readiness panel (§7a
//! rows + next action), config summary (corpus path, management, MCP
//! port/bind, families), action triggers (verify/extract/build-index/
//! with progress lines), connect info (MCP URL + docs pointer).
//!
//! Single source of truth (card step 2, same rule as C4): every
//! displayed value comes from the daemon's control API (`/api/*`) — the
//! TUI is a thin client and never touches state directly. Address
//! resolution mirrors C4 exactly (`VTREX_LISTEN_ADDR` override, else
//! the configured bind:port — that is address resolution, not state);
//! the connect panel's MCP URL is the daemon's own `mcp_url` payload
//! field, and the docs pointer is derived from the daemon's address
//! (spec §4 architecture: `GET /docs`; no /docs route is mounted yet,
//! so the pointer is rendered, not linked — reported, not improvised).
//!
//! Headless-first-class (constraint 7): ratatui + crossterm are
//! unconditional deps — the TUI ships in the default build; the `gui`
//! feature stays untouched by this card. All render logic is pure
//! functions over plain structs, so the TestBackend tests need no
//! terminal (card step 4).
//!
//! Non-freezing progress (card step 5): a worker thread owns all HTTP
//! (periodic `GET /api/status` + on-demand commands over mpsc); the
//! event loop only merges updates and redraws, so a long action never
//! blocks input. crossterm raw mode + the alternate screen are restored
//! on normal exit, on caught panic (catch_unwind), and on uncaught
//! panic (chained hook) — [`cleanup_terminal_quietly`] is idempotent.
//!
//! Credentials (card constraint 11, spec §12): `model.api_key` and
//! `mcp.auth_token` arrive from `GET /api/config` already masked with
//! the `<redacted>` sentinel; the TUI shows `<set>`/`<unset>` for them
//! (never a value), masks secret input while editing, and never writes
//! a secret anywhere but the PUT body that `PUT /api/config` persists
//! at mode 0600 on the daemon's box.

use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::Paragraph,
    Frame, Terminal,
};
use serde_json::Value;

use crate::{cli, config};

/// Status/POST/PUT budget — the daemon is loopback-local; this only
/// bounds a wedged socket (same policy as C4's status fetch).
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the worker thread re-fetches `/api/status` (the progress
/// pump — card step 5: progress lines move without input).
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Event-loop tick: input latency ceiling + redraw cadence.
const TICK: Duration = Duration::from_millis(100);
/// Width of the progress bar in the ACTIONS line.
const BAR_WIDTH: usize = 10;

// ---------------------------------------------------------------------------
// Client — the only path to daemon state (card step 2)
// ---------------------------------------------------------------------------

/// A fresh ureq agent (the allowlisted client crate; C4 precedent).
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(FETCH_TIMEOUT).build()
}

/// `GET http://{addr}{path}` → parsed JSON. Transport failure maps to
/// the card's actionable wording via [`cli::unreachable_message`]; a
/// non-2xx maps to the daemon's own error text when it carries one.
fn get_json(agent: &ureq::Agent, addr: &str, path: &str) -> Result<Value, String> {
    let url = format!("http://{addr}{path}");
    let response = agent
        .get(&url)
        .call()
        .map_err(|error| transport_error(addr, error))?;
    let text = response
        .into_string()
        .map_err(|e| format!("could not read the response body: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("unreadable payload at {path}: {e}"))
}

/// One error mapping for every client call: Status → daemon text,
/// everything else → the card's "daemon not running" wording. Takes
/// the error by value (the Status variant owns the response body).
fn transport_error(addr: &str, error: ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            if let Ok(value) = serde_json::from_str::<Value>(&body) {
                if let Some(message) = value["error"].as_str() {
                    return format!("daemon answered HTTP {code}: {message}");
                }
                if let Some(errors) = value["errors"].as_array() {
                    let joined: Vec<&str> = errors.iter().filter_map(|e| e.as_str()).collect();
                    if !joined.is_empty() {
                        return format!("daemon answered HTTP {code}: {}", joined.join("; "));
                    }
                }
            }
            format!("daemon answered HTTP {code}")
        }
        _ => cli::unreachable_message(addr),
    }
}

/// `POST /api/{action}` — the action trigger. 202 → Ok; 409/other →
/// Err with the daemon's text (single-flight rule is the daemon's).
fn trigger_action(agent: &ureq::Agent, addr: &str, action: &str) -> Result<(), String> {
    let url = format!("http://{addr}/api/{action}");
    agent
        .post(&url)
        .call()
        .map_err(|error| transport_error(addr, error))?;
    Ok(())
}

/// `PUT /api/config` with the assembled body → parsed response.
fn put_config(agent: &ureq::Agent, addr: &str, body: &Value) -> Result<Value, String> {
    let url = format!("http://{addr}/api/config");
    let text = body.to_string();
    let response = agent
        .put(&url)
        .send_string(&text)
        .map_err(|error| transport_error(addr, error))?;
    let text = response
        .into_string()
        .map_err(|e| format!("could not read the response body: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("unreadable save response: {e}"))
}

// ---------------------------------------------------------------------------
// Worker thread — the only thing that talks HTTP while the TUI runs
// ---------------------------------------------------------------------------

/// Commands from the event loop to the worker.
pub enum Command {
    /// Immediate status fetch (startup).
    LoadStatus,
    /// Immediate config fetch (entering the config view).
    LoadConfig,
    /// POST an action trigger.
    Trigger { action: &'static str },
    /// PUT an assembled config body.
    SaveConfig { body: Value },
    /// End the worker loop.
    Shutdown,
}

/// Updates from the worker to the event loop.
pub enum Update {
    Status(Result<Value, String>),
    Config(Result<Value, String>),
    Triggered { action: &'static str },
    TriggerRejected { message: String },
    Saved(Result<Value, String>),
}

/// The worker: blocks on the command channel with a timeout; a timeout
/// IS the periodic status poll (step 5's progress pump). Every fetch
/// result goes back through the channel — the event loop never blocks
/// on a socket.
fn worker(addr: String, cmd_rx: mpsc::Receiver<Command>, tx: mpsc::Sender<Update>) {
    let agent = agent();
    loop {
        match cmd_rx.recv_timeout(POLL_INTERVAL) {
            Ok(Command::Shutdown) => break,
            Ok(Command::LoadStatus) => {
                let _ = tx.send(Update::Status(get_json(&agent, &addr, "/api/status")));
            }
            Ok(Command::LoadConfig) => {
                let _ = tx.send(Update::Config(get_json(&agent, &addr, "/api/config")));
            }
            Ok(Command::Trigger { action }) => match trigger_action(&agent, &addr, action) {
                Ok(()) => {
                    let _ = tx.send(Update::Triggered { action });
                    // Kick the status pump right away so the progress
                    // lines start moving without waiting a full interval.
                    let _ = tx.send(Update::Status(get_json(&agent, &addr, "/api/status")));
                }
                Err(message) => {
                    let _ = tx.send(Update::TriggerRejected { message });
                }
            },
            Ok(Command::SaveConfig { body }) => match put_config(&agent, &addr, &body) {
                Ok(value) => {
                    let _ = tx.send(Update::Saved(Ok(value)));
                    let _ = tx.send(Update::Config(get_json(&agent, &addr, "/api/config")));
                }
                Err(message) => {
                    let _ = tx.send(Update::Saved(Err(message)));
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = tx.send(Update::Status(get_json(&agent, &addr, "/api/status")));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

// ---------------------------------------------------------------------------
// Model — pure data the render functions map (card step 4)
// ---------------------------------------------------------------------------

/// One §7a readiness row, parsed from the status payload.
#[derive(Clone, Debug, Default)]
pub struct RowView {
    pub check: String,
    pub ready: bool,
    pub detail: String,
    pub next_action: Option<String>,
}

/// The action-progress view of the status payload's `action` object.
#[derive(Clone, Debug, Default)]
pub struct ActionView {
    pub action: Option<String>,
    pub phase: String,
    pub done: u64,
    pub total: u64,
    pub message: String,
}

impl ActionView {
    fn idle() -> Self {
        Self {
            action: None,
            phase: "idle".to_string(),
            done: 0,
            total: 0,
            message: "no action run yet".to_string(),
        }
    }
}

/// The dashboard's config summary (card step 1: corpus path,
/// management, MCP port/bind, families) — secrets shown as set-ness
/// only (constraint 11).
#[derive(Clone, Debug, Default)]
pub struct ConfigSummary {
    pub corpus_path: String,
    pub management: String,
    pub mcp: String,
    pub families: String,
}

/// Which surface is on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Dashboard,
    Config,
}

/// The config view's edit state machine (pure — keys move it, renders
/// read it).
#[derive(Clone, Debug, Default)]
pub struct ConfigState {
    pub selected: usize,
    pub editing: bool,
    pub input: String,
    /// Staged (field index → new value) pairs; the PUT body is built
    /// from the daemon's masked config + these overrides.
    pub staged: Vec<(usize, String)>,
}

/// Everything the TUI knows. Every field traces to a `/api/*` payload
/// field or to local key state — nothing here is read from disk.
#[derive(Debug)]
pub struct TuiModel {
    pub addr: String,
    /// Derived from the daemon's address (spec §4: GET /docs). No
    /// /docs route is mounted yet — the pointer renders as a URL.
    pub docs_url: String,
    pub version: Option<String>,
    pub ready: Option<bool>,
    pub next_action: Option<String>,
    pub rows: Vec<RowView>,
    pub action: ActionView,
    pub mcp_url: Option<String>,
    /// Set when the daemon is unreachable / answering badly; the
    /// worker keeps retrying, so this clears on recovery.
    pub status_error: Option<String>,
    /// Flash line above the footer (save results, trigger feedback).
    pub message: Option<String>,
    pub view: View,
    pub config_state: ConfigState,
    /// The raw masked config JSON (GET /api/config) — the PUT body is
    /// assembled from it so unedited fields (and `<redacted>` sentinels)
    /// round-trip untouched.
    pub config: Option<Value>,
    pub config_summary: Option<ConfigSummary>,
    pub should_quit: bool,
}

impl TuiModel {
    pub fn new(addr: &str) -> Self {
        Self {
            addr: addr.to_string(),
            docs_url: format!("http://{addr}/docs"),
            version: None,
            ready: None,
            next_action: None,
            rows: Vec::new(),
            action: ActionView::idle(),
            mcp_url: None,
            status_error: None,
            message: None,
            view: View::default(),
            config_state: ConfigState::default(),
            config: None,
            config_summary: None,
            should_quit: false,
        }
    }

    /// Merge one worker update (pure state transition; the event loop
    /// calls this per received update).
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Status(Ok(value)) => {
                self.status_error = None;
                self.version = value["version"].as_str().map(String::from);
                self.ready = value["ready"].as_bool();
                self.next_action = value["next_action"].as_str().map(String::from);
                self.rows = rows_from_payload(&value);
                self.action = action_from_payload(&value);
                self.mcp_url = value["mcp_url"].as_str().map(String::from);
            }
            Update::Status(Err(error)) => {
                self.status_error = Some(error);
            }
            Update::Config(Ok(value)) => {
                self.config_summary = Some(config_summary(&value));
                self.config = Some(value);
            }
            Update::Config(Err(message)) => {
                self.message = Some(format!("config fetch failed: {message}"));
            }
            Update::Triggered { action } => {
                self.message = Some(format!("{action}: triggered — progress below"));
            }
            Update::TriggerRejected { message } => {
                self.message = Some(format!("trigger failed: {message}"));
            }
            Update::Saved(Ok(_)) => {
                self.message = Some("saved".to_string());
                self.config_state.staged.clear();
            }
            Update::Saved(Err(message)) => {
                self.message = Some(format!("save failed: {message}"));
            }
        }
    }
}

/// Parse the payload's `rows` array (missing/malformed → empty; the
/// render says "waiting for the daemon" then).
fn rows_from_payload(value: &Value) -> Vec<RowView> {
    value["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| RowView {
                    check: row["check"].as_str().unwrap_or("?").to_string(),
                    ready: row["ready"].as_bool().unwrap_or(false),
                    detail: row["detail"].as_str().unwrap_or("?").to_string(),
                    next_action: row["next_action"].as_str().map(String::from),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse the payload's `action` object.
fn action_from_payload(value: &Value) -> ActionView {
    let action = &value["action"];
    ActionView {
        action: action["action"].as_str().map(String::from),
        phase: action["phase"].as_str().unwrap_or("idle").to_string(),
        done: action["done"].as_u64().unwrap_or(0),
        total: action["total"].as_u64().unwrap_or(0),
        message: action["message"].as_str().unwrap_or("").to_string(),
    }
}

/// A top-level string field of the config JSON ("(unset)" when empty).
fn top_str(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or("").to_string()
}

/// A nested string field: `nested_str(value, "model", "base_url")`.
fn nested_str(value: &Value, table: &str, leaf: &str) -> String {
    value[table][leaf].as_str().unwrap_or("").to_string()
}

/// The dashboard's config summary from the masked config JSON. Secret
/// fields never reach this struct (constraint 11) — the config view
/// handles their display separately.
fn config_summary(value: &Value) -> ConfigSummary {
    let corpus_path = top_str(value, "corpus_path");
    let families = match value["families"].as_array() {
        Some(list) if !list.is_empty() => list
            .iter()
            .filter_map(|entry| entry.as_str())
            .collect::<Vec<&str>>()
            .join(", "),
        _ => "(all)".to_string(),
    };
    ConfigSummary {
        corpus_path: if corpus_path.is_empty() {
            "(unset)".to_string()
        } else {
            corpus_path
        },
        management: top_str(value, "management"),
        mcp: format!(
            "{}:{}",
            nested_str(value, "mcp", "bind"),
            value["mcp"]["port"].as_u64().unwrap_or(0)
        ),
        families,
    }
}

// ---------------------------------------------------------------------------
// Config view — field table, staged edits, PUT body assembly
// ---------------------------------------------------------------------------

/// One editable settings field (spec §7b — the same key names the CLI
/// uses, minus search_mode which §7b's settings list does not carry).
pub struct FieldSpec {
    pub key: &'static str,
    pub secret: bool,
}

/// The field table, in display order.
pub const FIELDS: &[FieldSpec] = &[
    FieldSpec {
        key: "corpus_path",
        secret: false,
    },
    FieldSpec {
        key: "management",
        secret: false,
    },
    FieldSpec {
        key: "families",
        secret: false,
    },
    FieldSpec {
        key: "model.base_url",
        secret: false,
    },
    FieldSpec {
        key: "model.model",
        secret: false,
    },
    FieldSpec {
        key: "model.api_key",
        secret: true,
    },
    FieldSpec {
        key: "mcp.bind",
        secret: false,
    },
    FieldSpec {
        key: "mcp.port",
        secret: false,
    },
    FieldSpec {
        key: "mcp.auth_token",
        secret: true,
    },
];

/// The current value of field `idx` for display: a staged override
/// wins; secrets show set-ness only (sentinel → `<set>`, empty →
/// `<unset>`, anything else → `<set>` — a real value must never render
/// even if one ever leaked through the API).
fn field_value(model: &TuiModel, idx: usize) -> String {
    let spec = &FIELDS[idx];
    if let Some((_, staged)) = model
        .config_state
        .staged
        .iter()
        .rev()
        .find(|(i, _)| *i == idx)
    {
        if spec.secret {
            return "•••• (new value staged)".to_string();
        }
        return staged.clone();
    }
    let value = match &model.config {
        Some(value) => value,
        None => return "(not loaded)".to_string(),
    };
    if spec.secret {
        let raw = if spec.key.starts_with("model.") {
            nested_str(value, "model", "api_key")
        } else {
            nested_str(value, "mcp", "auth_token")
        };
        return match raw.as_str() {
            config::PUT_PRESERVE => "<set>".to_string(),
            "" => "<unset>".to_string(),
            _ => "<set>".to_string(),
        };
    }
    match spec.key {
        "families" => match value["families"].as_array() {
            Some(list) if !list.is_empty() => list
                .iter()
                .filter_map(|entry| entry.as_str())
                .collect::<Vec<&str>>()
                .join(", "),
            _ => "(all)".to_string(),
        },
        "mcp.port" => value["mcp"]["port"].as_u64().unwrap_or(0).to_string(),
        other if other.starts_with("model.") => nested_str(
            value,
            "model",
            other.split_once('.').map(|(_, l)| l).unwrap_or(other),
        ),
        other if other.starts_with("mcp.") => nested_str(
            value,
            "mcp",
            other.split_once('.').map(|(_, l)| l).unwrap_or(other),
        ),
        other => {
            let raw = top_str(value, other);
            if raw.is_empty() {
                "(unset)".to_string()
            } else {
                raw
            }
        }
    }
}

/// Assemble the PUT body: the daemon's masked config with the staged
/// overrides applied. Unedited secret fields keep their `<redacted>`
/// sentinel, which the daemon's PUT handler turns into "preserve the
/// stored secret" (control.rs) — secrets round-trip untouched.
/// `mcp.port` is typed (JSON number) and parse-checked here; every
/// other validity rule is the daemon's (its 400 text surfaces as the
/// flash message).
fn build_put_body(config: &Value, staged: &[(usize, String)]) -> Result<Value, String> {
    let mut body = config.clone();
    for (idx, value) in staged {
        let Some(spec) = FIELDS.get(*idx) else {
            return Err(format!("unknown field index {idx}"));
        };
        match spec.key {
            "mcp.port" => {
                let port: u16 = value
                    .trim()
                    .parse()
                    .map_err(|_| format!("mcp.port must be a number (1-65535), got '{value}'"))?;
                body["mcp"]["port"] = serde_json::json!(port);
            }
            "families" => {
                let list: Vec<Value> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .map(|entry| serde_json::json!(entry))
                    .collect();
                body["families"] = serde_json::json!(list);
            }
            "model.base_url" | "model.model" | "model.api_key" => {
                let leaf = spec.key.split_once('.').map(|(_, l)| l).unwrap_or(spec.key);
                body["model"][leaf] = serde_json::json!(value);
            }
            "mcp.bind" | "mcp.auth_token" => {
                let leaf = spec.key.split_once('.').map(|(_, l)| l).unwrap_or(spec.key);
                body["mcp"][leaf] = serde_json::json!(value);
            }
            other => {
                body[other] = serde_json::json!(value);
            }
        }
    }
    Ok(body)
}

// ---------------------------------------------------------------------------
// Render — pure functions over the model (card step 4)
// ---------------------------------------------------------------------------

/// A renderable block: lines in screen order, whether the fitter may
/// drop or truncate it.
struct Section {
    tag: SectionTag,
    /// The section whose lines may be truncated (readiness rows /
    /// config fields) when the terminal is too small for everything.
    grow: bool,
    lines: Vec<Line<'static>>,
}

/// Section identity — drives the small-terminal fit order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionTag {
    Header,
    EditLine,
    Readiness,
    Actions,
    ConfigSummary,
    ConfigFields,
    Connect,
    Footer,
}

/// Truncate `text` to at most `width` characters (char-boundary
/// safe; appends an ellipsis when cut).
fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

fn bold() -> Style {
    Style::new().bold()
}

fn dim() -> Style {
    Style::new().dim()
}

/// The header line(s): title + ready state, or the daemon error.
fn header_section(model: &TuiModel, width: u16) -> Section {
    let version = model.version.as_deref().unwrap_or("");
    let title = if version.is_empty() {
        format!("vtrex — {}", model.addr)
    } else {
        format!("vtrex {version} — {}", model.addr)
    };
    let mut lines = vec![Line::from(vec![Span::styled(title, bold())])];
    match (&model.status_error, model.ready) {
        (Some(error), _) => lines.push(Line::from(vec![Span::styled(
            truncate(error, width as usize),
            Style::new().fg(Color::Red),
        )])),
        (None, Some(true)) => lines.push(Line::from(vec![Span::styled(
            "ready",
            Style::new().fg(Color::Green),
        )])),
        (None, Some(false)) => {
            let next = model.next_action.as_deref().unwrap_or("see the rows below");
            lines.push(Line::from(vec![Span::styled(
                format!("not ready → {next}"),
                Style::new().fg(Color::Yellow),
            )]));
        }
        (None, None) => lines.push(Line::from(vec![Span::styled("connecting…", dim())])),
    }
    Section {
        tag: SectionTag::Header,
        grow: false,
        lines,
    }
}

/// The §7a spine: one line per row, ✓/✗ + detail; the row's next
/// action renders inline when it fits (the gating next action is also
/// in the header).
fn readiness_section(model: &TuiModel, width: u16) -> Section {
    let mut lines = vec![Line::from(vec![Span::styled("READINESS", bold())])];
    if model.rows.is_empty() {
        lines.push(Line::from(vec![Span::styled(
            "  (waiting for the daemon)",
            dim(),
        )]));
    }
    for row in &model.rows {
        let mark = if row.ready { '✓' } else { '✗' };
        let mark_style = if row.ready {
            Style::new().fg(Color::Green)
        } else {
            Style::new().fg(Color::Red)
        };
        let mut spans = vec![
            Span::styled(format!("{mark} "), mark_style),
            Span::raw(format!("{}: {}", row.check, row.detail)),
        ];
        if let Some(next) = &row.next_action {
            let used = 2 + row.check.chars().count() + 2 + row.detail.chars().count();
            if used + 3 + next.chars().count() <= width as usize {
                spans.push(Span::styled(format!(" → {next}"), dim()));
            }
        }
        lines.push(Line::from(spans));
    }
    Section {
        tag: SectionTag::Readiness,
        grow: true,
        lines,
    }
}

/// The ACTIONS line — only while an action is not idle (progress pump
/// output). Keys live in the footer.
fn actions_section(model: &TuiModel) -> Option<Section> {
    if model.action.phase == "idle" {
        return None;
    }
    let name = model.action.action.as_deref().unwrap_or("action");
    let bar = if model.action.total > 0 {
        let done = model.action.done as usize;
        let total = model.action.total as usize;
        let filled = (done.saturating_mul(BAR_WIDTH) / total).min(BAR_WIDTH);
        format!(
            " [{}{}]",
            "▰".repeat(filled),
            "▱".repeat(BAR_WIDTH - filled)
        )
    } else {
        String::new()
    };
    Some(Section {
        tag: SectionTag::Actions,
        grow: false,
        lines: vec![Line::from(vec![Span::raw(format!(
            "ACTIONS — {name} — {}{bar} ({}/{}) — {}",
            model.action.phase, model.action.done, model.action.total, model.action.message
        ))])],
    })
}

/// The dashboard's config summary (card step 1's four items).
fn config_summary_section(model: &TuiModel) -> Option<Section> {
    let summary = model.config_summary.as_ref()?;
    Some(Section {
        tag: SectionTag::ConfigSummary,
        grow: false,
        lines: vec![
            Line::from(vec![Span::styled("CONFIG", bold())]),
            Line::from(vec![Span::raw(format!(
                "  corpus path: {}",
                summary.corpus_path
            ))]),
            Line::from(vec![Span::raw(format!(
                "  management: {}",
                summary.management
            ))]),
            Line::from(vec![Span::raw(format!("  mcp: {}", summary.mcp))]),
            Line::from(vec![Span::raw(format!("  families: {}", summary.families))]),
        ],
    })
}

/// Connect info (card step 1: MCP URL + docs pointer).
fn connect_section(model: &TuiModel) -> Section {
    let mcp = model
        .mcp_url
        .as_deref()
        .unwrap_or("(unknown until the first status)");
    Section {
        tag: SectionTag::Connect,
        grow: false,
        lines: vec![
            Line::from(vec![Span::styled("CONNECT", bold())]),
            Line::from(vec![Span::raw(format!("  mcp:  {mcp}"))]),
            Line::from(vec![Span::raw(format!("  docs: {}", model.docs_url))]),
        ],
    }
}

/// The dashboard footer: flash message (when present) + key hints.
fn footer_section(model: &TuiModel) -> Section {
    let mut lines = Vec::new();
    if let Some(message) = &model.message {
        lines.push(Line::from(vec![Span::styled(
            format!("  {message}"),
            Style::new().fg(Color::Yellow),
        )]));
    }
    lines.push(Line::from(vec![Span::styled(
        "  q quit · c config · 1 verify · 2 extract · 3 build-index · 4 embeddings",
        dim(),
    )]));
    Section {
        tag: SectionTag::Footer,
        grow: false,
        lines,
    }
}

/// The dashboard's sections, in positional order (fit order is by
/// priority, not position — see [`fit_sections`]).
fn dashboard_sections(model: &TuiModel, width: u16) -> Vec<Section> {
    let mut sections = vec![
        header_section(model, width),
        readiness_section(model, width),
    ];
    if let Some(section) = actions_section(model) {
        sections.push(section);
    }
    if let Some(section) = config_summary_section(model) {
        sections.push(section);
    }
    sections.push(connect_section(model));
    sections.push(footer_section(model));
    sections
}

/// The config view's sections: header, the edit line (while editing —
/// kept near the top so truncation never hides it), the field table
/// (truncatable), the footer.
fn config_sections(model: &TuiModel) -> Vec<Section> {
    let mut sections = vec![Section {
        tag: SectionTag::Header,
        grow: false,
        lines: vec![Line::from(vec![
            Span::styled("SETTINGS", bold()),
            Span::raw(" — edits save via PUT /api/config"),
        ])],
    }];
    if model.config_state.editing {
        let spec = &FIELDS[model.config_state.selected.min(FIELDS.len() - 1)];
        let shown = if spec.secret {
            "•".repeat(model.config_state.input.chars().count())
        } else {
            model.config_state.input.clone()
        };
        sections.push(Section {
            tag: SectionTag::EditLine,
            grow: false,
            lines: vec![Line::from(vec![Span::styled(
                format!("  edit {}: {shown}", spec.key),
                Style::new().fg(Color::Cyan),
            )])],
        });
    }
    let selected = model.config_state.selected.min(FIELDS.len() - 1);
    let mut field_lines = Vec::with_capacity(FIELDS.len());
    for (idx, spec) in FIELDS.iter().enumerate() {
        let marker = if idx == selected && !model.config_state.editing {
            "▶ "
        } else {
            "  "
        };
        let mut spans = vec![
            Span::styled(
                marker,
                if idx == selected && !model.config_state.editing {
                    Style::new().fg(Color::Cyan)
                } else {
                    Style::new()
                },
            ),
            Span::raw(format!("{} = {}", spec.key, field_value(model, idx))),
        ];
        if model.config_state.staged.iter().any(|(i, _)| *i == idx) {
            spans.push(Span::styled(" ✎", Style::new().fg(Color::Yellow)));
        }
        field_lines.push(Line::from(spans));
    }
    sections.push(Section {
        tag: SectionTag::ConfigFields,
        grow: true,
        lines: field_lines,
    });
    sections.push(Section {
        tag: SectionTag::Footer,
        grow: false,
        lines: vec![Line::from(vec![Span::styled(
            "  ↑↓ select · Enter edit · s save · Esc back · q quit",
            dim(),
        )])],
    });
    sections
}

/// Small-terminal fit (card step 3): keep sections in priority order,
/// drop the least important first, truncate the growable table before
/// dropping whole sections, and never panic on any size.
///
/// Priority: header > readiness > actions > footer > config summary >
/// connect. At 40x10 that means: header, the six readiness rows, the
/// actions line (when one is running), the footer — config/connect
/// drop. At 10x3 even the readiness table shrinks to its title.
fn fit_sections(mut sections: Vec<Section>, height: usize) -> Vec<Line<'static>> {
    if height == 0 {
        return Vec::new();
    }
    let total = |secs: &[Section]| secs.iter().map(|s| s.lines.len()).sum::<usize>();
    let mut total = total(&sections);

    // A: drop the droppable sections, least important first.
    for tag in [SectionTag::Connect, SectionTag::ConfigSummary] {
        while total > height {
            match sections.iter().position(|s| s.tag == tag) {
                Some(pos) => {
                    total -= sections.remove(pos).lines.len();
                }
                None => break,
            }
        }
    }
    // B: truncate the growable table (readiness rows / config fields),
    //    keeping at least its first line.
    while total > height {
        match sections.iter().position(|s| s.grow) {
            Some(pos) if sections[pos].lines.len() > 1 => {
                sections[pos].lines.pop();
                total -= 1;
            }
            _ => break,
        }
    }
    // C: last resorts — drop the actions line, then the whole growable
    //    section, then the footer. The header always survives.
    for drop_grow in [false, true] {
        while total > height {
            let pos = if drop_grow {
                sections.iter().position(|s| s.grow)
            } else {
                sections.iter().position(|s| s.tag == SectionTag::Actions)
            };
            match pos {
                Some(pos) => {
                    total -= sections.remove(pos).lines.len();
                }
                None => break,
            }
        }
    }
    while total > height {
        match sections.iter().position(|s| s.tag == SectionTag::Footer) {
            Some(pos) => {
                total -= sections.remove(pos).lines.len();
            }
            None => break,
        }
    }
    // Absolute last resort: trim the header's status line — the title
    // line never goes (it carries the address and the ready state).
    while total > height {
        match sections.iter().position(|s| s.tag == SectionTag::Header) {
            Some(pos) if sections[pos].lines.len() > 1 => {
                sections[pos].lines.pop();
                total -= 1;
            }
            _ => break,
        }
    }
    sections.into_iter().flat_map(|s| s.lines).collect()
}

/// Render one frame (pure over the model; the TestBackend tests call
/// this with no terminal anywhere near).
pub fn render(model: &TuiModel, frame: &mut Frame) {
    let height = frame.area().height as usize;
    let width = frame.area().width;
    let lines = match model.view {
        View::Dashboard => fit_sections(dashboard_sections(model, width), height),
        View::Config => fit_sections(config_sections(model), height),
    };
    frame.render_widget(Paragraph::new(Text::from(lines)), frame.area());
}

// ---------------------------------------------------------------------------
// Key handling — pure state transitions; commands go to the worker
// ---------------------------------------------------------------------------

/// Map one key event onto the model; `Some(command)` means "send this
/// to the worker thread".
pub fn handle_key(model: &mut TuiModel, key: &KeyEvent) -> Option<Command> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    // Ctrl-C quits from anywhere (raw mode delivers it as a key).
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        model.should_quit = true;
        return None;
    }
    match model.view {
        View::Dashboard => dashboard_key(model, key.code),
        View::Config => config_key(model, key.code),
    }
}

fn dashboard_key(model: &mut TuiModel, code: KeyCode) -> Option<Command> {
    match code {
        KeyCode::Char('q') => {
            model.should_quit = true;
            None
        }
        KeyCode::Char('c') => {
            model.view = View::Config;
            Some(Command::LoadConfig)
        }
        KeyCode::Char('1') => Some(trigger(model, "verify")),
        KeyCode::Char('2') => Some(trigger(model, "extract")),
        KeyCode::Char('3') => Some(trigger(model, "build-index")),
        KeyCode::Char('4') => Some(trigger(model, "build-embeddings")),
        _ => None,
    }
}

fn trigger(model: &mut TuiModel, action: &'static str) -> Command {
    model.message = Some(format!("{action}: triggered — progress below"));
    Command::Trigger { action }
}

fn config_key(model: &mut TuiModel, code: KeyCode) -> Option<Command> {
    if model.config_state.editing {
        return match code {
            KeyCode::Enter => {
                model.config_state.commit();
                None
            }
            KeyCode::Esc => {
                model.config_state.cancel();
                None
            }
            KeyCode::Backspace => {
                model.config_state.input.pop();
                None
            }
            KeyCode::Char(c) => {
                model.config_state.input.push(c);
                None
            }
            _ => None,
        };
    }
    match code {
        KeyCode::Char('q') => {
            model.should_quit = true;
            None
        }
        KeyCode::Esc => {
            model.view = View::Dashboard;
            None
        }
        KeyCode::Up | KeyCode::Char('k') => {
            model.config_state.selected = model.config_state.selected.saturating_sub(1);
            None
        }
        KeyCode::Down | KeyCode::Char('j') => {
            model.config_state.selected = (model.config_state.selected + 1).min(FIELDS.len() - 1);
            None
        }
        KeyCode::Enter => {
            model
                .config_state
                .begin(&field_value(model, model.config_state.selected));
            None
        }
        KeyCode::Char('s') => save_staged(model),
        _ => None,
    }
}

impl ConfigState {
    fn begin(&mut self, current: &str) {
        self.editing = true;
        // Secrets never pre-fill (their stored value is a sentinel
        // anyway, and pre-filling would put a real value on screen).
        let secret = FIELDS
            .get(self.selected)
            .map(|spec| spec.secret)
            .unwrap_or(false);
        self.input = if secret {
            String::new()
        } else {
            current.to_string()
        };
    }

    fn commit(&mut self) {
        self.editing = false;
        let input = std::mem::take(&mut self.input);
        match self
            .staged
            .iter_mut()
            .find(|(idx, _)| *idx == self.selected)
        {
            Some((_, value)) => *value = input,
            None => self.staged.push((self.selected, input)),
        }
    }

    fn cancel(&mut self) {
        self.editing = false;
        self.input.clear();
    }
}

/// 's' in the config view: assemble the PUT body from the daemon's
/// masked config + the staged edits and hand it to the worker.
fn save_staged(model: &mut TuiModel) -> Option<Command> {
    if model.config_state.staged.is_empty() {
        model.message = Some("no changes staged".to_string());
        return None;
    }
    let Some(config) = &model.config else {
        model.message = Some("config not loaded yet".to_string());
        return None;
    };
    match build_put_body(config, &model.config_state.staged) {
        Ok(body) => {
            model.message = Some("saving…".to_string());
            Some(Command::SaveConfig { body })
        }
        Err(problem) => {
            model.message = Some(format!("not saved: {problem}"));
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Terminal lifecycle — setup, the loop, cleanup on exit AND panic
// ---------------------------------------------------------------------------

/// Restore the terminal. Idempotent and error-silent by design: it runs
/// on normal exit, on a caught panic, and from the panic hook (which
/// may run it before anything else has touched the terminal).
fn cleanup_terminal_quietly() {
    let _ = disable_raw_mode();
    let mut stdout = std::io::stdout();
    let _ = execute!(stdout, LeaveAlternateScreen);
    let _ = execute!(stdout, cursor::Show);
}

/// The event loop: merge updates → draw → wait for input. Never blocks
/// on a socket (the worker owns HTTP), so a long action's progress
/// lines keep moving while keys stay responsive (card step 5).
fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    model: &mut TuiModel,
    cmd_tx: &mpsc::Sender<Command>,
    upd_rx: &mpsc::Receiver<Update>,
) -> Result<(), String> {
    loop {
        while let Ok(update) = upd_rx.try_recv() {
            model.apply(update);
        }
        if model.should_quit {
            return Ok(());
        }
        terminal
            .draw(|frame| render(model, frame))
            .map_err(|error| format!("terminal render failed: {error}"))?;
        if event::poll(TICK).map_err(|error| format!("event poll failed: {error}"))? {
            if let Ok(Event::Key(key)) = event::read() {
                if let Some(command) = handle_key(model, &key) {
                    let _ = cmd_tx.send(command);
                }
            }
        }
    }
}

/// `vtrex tui` — reject arguments, resolve the daemon address exactly
/// like C4's status command (env override, else configured bind:port —
/// address resolution, not state), then run the TUI.
pub fn command(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("vtrex tui takes no arguments (got: {})", args.join(" "));
        return ExitCode::FAILURE;
    }
    let config = match config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("vtrex: config load failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let addr = std::env::var("VTREX_LISTEN_ADDR").unwrap_or_else(|_| config.listen_addr());
    run(&addr)
}

/// The whole TUI session: terminal setup → worker thread → event loop
/// → cleanup no matter how it ends (normal exit, caught panic, or the
/// error paths below).
fn run(addr: &str) -> ExitCode {
    if let Err(error) = enable_raw_mode() {
        eprintln!("vtrex tui: could not enable raw mode (is this a real terminal?): {error}");
        return ExitCode::FAILURE;
    }
    let mut stdout = std::io::stdout();
    if let Err(error) = execute!(stdout, EnterAlternateScreen) {
        cleanup_terminal_quietly();
        eprintln!("vtrex tui: could not enter the alternate screen: {error}");
        return ExitCode::FAILURE;
    }
    // Panic safety net: restore the terminal before the panic message
    // prints, so an uncaught panic never leaves the shell raw.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        cleanup_terminal_quietly();
        default_hook(info);
    }));

    let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
    let (upd_tx, upd_rx) = mpsc::channel::<Update>();
    let worker_addr = addr.to_string();
    std::thread::spawn(move || worker(worker_addr, cmd_rx, upd_tx));

    let backend = CrosstermBackend::new(std::io::stdout());
    let mut terminal = match Terminal::new(backend) {
        Ok(terminal) => terminal,
        Err(error) => {
            cleanup_terminal_quietly();
            let _ = cmd_tx.send(Command::Shutdown);
            eprintln!("vtrex tui: terminal init failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut model = TuiModel::new(addr);
    // Prime the pumps: first status + first config immediately, then
    // the worker's timeout IS the periodic poll.
    let _ = cmd_tx.send(Command::LoadStatus);
    let _ = cmd_tx.send(Command::LoadConfig);

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        event_loop(&mut terminal, &mut model, &cmd_tx, &upd_rx)
    }));

    // Restore the terminal no matter how the loop ended.
    cleanup_terminal_quietly();
    let _ = cmd_tx.send(Command::Shutdown);

    match result {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(message)) => {
            eprintln!("vtrex tui: {message}");
            ExitCode::FAILURE
        }
        Err(_) => ExitCode::FAILURE, // the chained hook already printed the panic
    }
}
// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------
//
// Card step 2 (single source of truth) + the card's acceptance round-trip.
// Everything here drives the SAME code paths the live TUI uses: the ureq
// client functions (get_json/put_config) against a real spawned daemon, and
// the pure model/render layer. TestBackend means no terminal is involved
// (card step 4's requirement, proven early).

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::fs;
    use std::path::PathBuf;

    /// Unique-per-test temp dir (parallel-safe; cleaned at test end).
    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vtrex-c5-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tempdir create");
        dir
    }

    /// Render the model into a TestBackend buffer and return the text —
    /// no terminal, no TTY (card step 4).
    fn render_text(model: &TuiModel, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal.draw(|frame| render(model, frame)).expect("draw");
        let buffer = terminal.backend().buffer();
        let width = buffer.area.width as usize;
        let mut out = String::new();
        for y in 0..buffer.area.height as usize {
            for x in 0..width {
                out.push_str(buffer.content[y * width + x].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// A status payload in the daemon's exact shape (C4's reference).
    fn status_payload() -> Value {
        serde_json::json!({
            "ready": false,
            "next_action": "build index",
            "rows": [
                {"check": "corpus folder", "ready": true, "detail": "/srv/vault (index.csv found)", "next_action": null},
                {"check": "verified", "ready": true, "detail": "4/4 md files matched", "next_action": null},
                {"check": "extracted", "ready": true, "detail": "MD tree at /data/md", "next_action": null},
                {"check": "keyword index", "ready": false, "detail": "not built", "next_action": "build index"},
                {"check": "semantic (v1.1)", "ready": false, "detail": "planned for v1.1", "next_action": null},
                {"check": "mcp server", "ready": true, "detail": "listening at http://127.0.0.1:8420/mcp", "next_action": null}
            ],
            "action": {"action": "build-index", "phase": "done", "done": 4, "total": 4, "message": "build-index: 4 pubs indexed", "started_ms": 1, "finished_ms": 2},
            "environment": {"headless": true, "recommended_management": "tui"},
            "mcp_url": "http://127.0.0.1:8420/mcp",
            "version": "0.1.0"
        })
    }

    // --- card step 2: single source of truth ------------------------------

    /// The status payload maps into the model field for field — the model
    /// adds nothing the payload does not carry (except the derived docs
    /// pointer, reported in the step-1 ledger).
    #[test]
    fn status_payload_maps_into_the_model_field_for_field() {
        let mut model = TuiModel::new("127.0.0.1:8420");
        model.apply(Update::Status(Ok(status_payload())));

        assert_eq!(model.version.as_deref(), Some("0.1.0"));
        assert_eq!(model.ready, Some(false));
        assert_eq!(model.next_action.as_deref(), Some("build index"));
        assert_eq!(model.mcp_url.as_deref(), Some("http://127.0.0.1:8420/mcp"));
        assert_eq!(model.status_error, None);
        // The docs pointer is derived from the daemon's address (spec §4
        // architecture: GET /docs; the route lands with a later card).
        assert_eq!(model.docs_url, "http://127.0.0.1:8420/docs");

        let rows = &model.rows;
        assert_eq!(rows.len(), 6, "the six §7a rows");
        let expected = [
            ("corpus folder", true, "/srv/vault (index.csv found)", None),
            ("verified", true, "4/4 md files matched", None),
            ("extracted", true, "MD tree at /data/md", None),
            ("keyword index", false, "not built", Some("build index")),
            ("semantic (v1.1)", false, "planned for v1.1", None),
            (
                "mcp server",
                true,
                "listening at http://127.0.0.1:8420/mcp",
                None,
            ),
        ];
        for (row, (check, ready, detail, next)) in rows.iter().zip(expected) {
            assert_eq!(row.check, check);
            assert_eq!(row.ready, ready);
            assert_eq!(row.detail, detail);
            assert_eq!(row.next_action.as_deref(), next);
        }

        let action = &model.action;
        assert_eq!(action.action.as_deref(), Some("build-index"));
        assert_eq!(action.phase, "done");
        assert_eq!(action.done, 4);
        assert_eq!(action.total, 4);
        assert_eq!(action.message, "build-index: 4 pubs indexed");
    }

    /// THE single-source-of-truth proof: with the daemon running and a
    /// config.toml on disk telling a different story (the exact state C4's
    /// direct-file `config set` leaves a running daemon in), the TUI's data
    /// path reports the DAEMON's view — never the file's.
    #[test]
    fn single_source_of_truth_the_tui_sees_the_daemon_not_the_file() {
        let root = tempdir("ssot");
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).expect("data dir");

        // The running daemon's truth: /daemon/view.
        let config = config::Config {
            corpus_path: "/daemon/view".to_string(),
            ..Default::default()
        };
        let state = control::AppState::new(config, data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _runtime) = control::tests::spawn_test_server(state);
        let addr = base.strip_prefix("http://").expect("http base");

        // A C4-style direct-file write lands on disk: /file/view. The
        // daemon's in-memory config is untouched — and is the truth.
        let file_config = config::Config {
            corpus_path: "/file/view".to_string(),
            ..Default::default()
        };
        config::save_to(&file_config, &data_dir.join("config.toml")).expect("file write");

        // The TUI's read path: GET /api/config reports the daemon's view.
        let agent = agent();
        let from_api = get_json(&agent, addr, "/api/config").expect("api read");
        assert_eq!(
            from_api["corpus_path"].as_str(),
            Some("/daemon/view"),
            "the API — and only the API — is the TUI's source: {from_api}"
        );

        // Same for the status rows: the corpus row names the daemon's path.
        let status = get_json(&agent, addr, "/api/status").expect("status read");
        let rows = status["rows"].as_array().expect("rows");
        let corpus_row = rows
            .iter()
            .find(|r| r["check"].as_str() == Some("corpus folder"))
            .expect("corpus row");
        let detail = corpus_row["detail"].as_str().expect("detail");
        assert!(
            detail.contains("/daemon/view"),
            "daemon path in row: {detail}"
        );
        assert!(
            !detail.contains("/file/view"),
            "file path must not leak: {detail}"
        );

        // And the model, built from that payload, carries it.
        let mut model = TuiModel::new(addr);
        model.apply(Update::Config(Ok(from_api)));
        assert_eq!(
            model.config_summary.expect("summary").corpus_path,
            "/daemon/view"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// Daemon down → the client path yields the card's verbatim wording
    /// (single source: cli::unreachable_message — the same string
    /// `vtrex status` prints).
    #[test]
    fn unreachable_daemon_renders_the_cards_wording() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            listener.local_addr().expect("addr").port()
        };
        let addr = format!("127.0.0.1:{port}");
        let agent = agent();
        let error = get_json(&agent, &addr, "/api/config").unwrap_err();
        assert_eq!(error, cli::unreachable_message(&addr));
        assert!(error.contains("daemon not running — start with `vtrex serve`"));
    }

    // --- card constraint 11: secrets render as set-ness only --------------

    #[test]
    fn secrets_render_as_setness_only_never_a_value() {
        let mut model = TuiModel::new("127.0.0.1:8420");
        model.view = View::Config;
        model.apply(Update::Config(Ok(serde_json::json!({
            "corpus_path": "/srv/vault",
            "management": "tui",
            "families": [],
            "search_mode": "fts5",
            "model": {"base_url": "http://127.0.0.1:1234/v1", "model": "fixture-model", "api_key": config::PUT_PRESERVE},
            "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": ""}
        }))));

        // Sentinel → <set>; empty → <unset>. (Field indices: 5 =
        // model.api_key, 8 = mcp.auth_token — the FIELDS order.)
        assert_eq!(field_value(&model, 5), "<set>");
        assert_eq!(field_value(&model, 8), "<unset>");

        let text = render_text(&model, 80, 24);
        assert!(text.contains("model.api_key = <set>"), "{text}");
        assert!(text.contains("mcp.auth_token = <unset>"), "{text}");

        // Adversarial: even if a non-sentinel value ever reached the
        // display path, it renders as <set> — never the raw value.
        let mut leaky = TuiModel::new("127.0.0.1:8420");
        leaky.view = View::Config;
        leaky.apply(Update::Config(Ok(serde_json::json!({
            "corpus_path": "/srv/vault",
            "management": "tui",
            "families": [],
            "search_mode": "fts5",
            "model": {"base_url": "", "model": "", "api_key": "c5-adv-marker-9e2b"},
            "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": "raw-token-leak"}
        }))));
        assert_eq!(field_value(&leaky, 5), "<set>");
        assert_eq!(field_value(&leaky, 8), "<set>");
        let text = render_text(&leaky, 80, 24);
        assert!(
            !text.contains("raw-token-leak"),
            "token must never render: {text}"
        );
        assert!(
            !text.contains("c5-adv-marker-9e2b"),
            "key value must never render: {text}"
        );

        // Secret input is masked while typing (the edit line shows
        // bullets, never the keystrokes).
        leaky.config_state.selected = 5;
        leaky.config_state.begin(""); // secret → empty pre-fill
        for c in "typed-key".chars() {
            leaky.config_state.input.push(c);
        }
        let text = render_text(&leaky, 80, 24);
        assert!(
            !text.contains("typed-key"),
            "typed secret must not render: {text}"
        );
        assert!(text.contains(&"•".repeat(9)), "bullets must render: {text}");
    }

    // --- the card's acceptance: config round-trip via PUT /api/config ------

    /// The TUI's config view round-trips through the daemon's own PUT:
    /// read the masked config → stage edits through the view's state
    /// machine → build the PUT body (sentinels preserved) → write via the
    /// TUI's client → read back: the edits persisted, the stored secret
    /// survived untouched (only on disk, at 0600).
    #[test]
    fn config_round_trip_through_the_tui_config_view_via_put() {
        let root = tempdir("put-roundtrip");
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).expect("data dir");

        // The daemon starts with a config that carries a secret.
        let config = config::Config {
            corpus_path: "/c5/seed".to_string(),
            model: config::ModelEndpoint {
                base_url: "http://127.0.0.1:1234/v1".to_string(),
                model: "fixture-model".to_string(),
                api_key: "c5-seed-marker-7f3a".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        let state = control::AppState::new(config, data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _runtime) = control::tests::spawn_test_server(state);
        let addr = base.strip_prefix("http://").expect("http base");
        let agent = agent();

        // The TUI's read path: the masked view carries the sentinel.
        let masked = get_json(&agent, addr, "/api/config").expect("read");
        assert_eq!(masked["model"]["api_key"], config::PUT_PRESERVE);

        // The config view: stage edits through its own state machine
        // (corpus_path + management; the secret field stays untouched).
        let mut model = TuiModel::new(addr);
        model.apply(Update::Config(Ok(masked)));
        model.config_state.selected = 0; // corpus_path
        model.config_state.begin("/c5/seed");
        model.config_state.input = "/c5/new-vault".to_string();
        model.config_state.commit();
        model.config_state.selected = 1; // management
        model.config_state.begin("tui");
        model.config_state.input = "gui".to_string();
        model.config_state.commit();
        assert_eq!(model.config_state.staged.len(), 2);

        // The PUT body: the masked GET as the base, edits applied, the
        // untouched secret echoed back as the preserve sentinel.
        let body = build_put_body(
            &model.config.clone().expect("config"),
            &model.config_state.staged,
        )
        .expect("build body");
        assert_eq!(body["model"]["api_key"], config::PUT_PRESERVE);
        assert_eq!(body["corpus_path"], "/c5/new-vault");
        assert_eq!(body["management"], "gui");

        // The TUI's write path.
        let saved = put_config(&agent, addr, &body).expect("put");
        assert_eq!(saved["saved"], true, "{saved}");

        // Read back through the same path: the edits persisted, the
        // secret still masked.
        let after = get_json(&agent, addr, "/api/config").expect("reread");
        assert_eq!(after["corpus_path"], "/c5/new-vault");
        assert_eq!(after["management"], "gui");
        assert_eq!(after["model"]["api_key"], config::PUT_PRESERVE);

        // The real secret survived the round trip — it lives only in the
        // 0600 file (the daemon's own save path, same as C4's assertion).
        let path = data_dir.join("config.toml");
        let loaded = config::load_from(&path).expect("load file");
        assert_eq!(loaded.corpus_path, "/c5/new-vault");
        assert_eq!(loaded.management, config::Management::Gui);
        assert_eq!(loaded.model.api_key, "c5-seed-marker-7f3a");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "config.toml must stay 0600");
        }
        let _ = fs::remove_dir_all(&root);
    }

    // --- card step 3: small terminals (80x24 and below, no panics) --------

    /// A fully populated model: status + config both applied.
    fn populated_model() -> TuiModel {
        let mut model = TuiModel::new("127.0.0.1:8420");
        model.apply(Update::Status(Ok(status_payload())));
        model.apply(Update::Config(Ok(config_payload())));
        model
    }

    fn config_payload() -> Value {
        serde_json::json!({
            "corpus_path": "/srv/vault",
            "management": "tui",
            "families": ["Fam A", "Fam B"],
            "search_mode": "fts5",
            "model": {"base_url": "http://127.0.0.1:1234/v1", "model": "fixture-model", "api_key": config::PUT_PRESERVE},
            "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": ""}
        })
    }

    /// At the reference size every section renders: header, all six
    /// readiness rows, the config summary, connect info, the footer.
    #[test]
    fn render_dashboard_at_80x24_contains_every_section() {
        let text = render_text(&populated_model(), 80, 24);
        assert!(text.contains("vtrex 0.1.0 — 127.0.0.1:8420"), "{text}");
        assert!(text.contains("READINESS"));
        for check in [
            "corpus folder",
            "verified",
            "extracted",
            "keyword index",
            "semantic (v1.1)",
            "mcp server",
        ] {
            assert!(text.contains(check), "row missing: {check}\n{text}");
        }
        assert!(text.contains("CONFIG"));
        assert!(text.contains("/srv/vault"), "{text}");
        assert!(text.contains("Fam A, Fam B"), "{text}");
        assert!(text.contains("CONNECT"));
        assert!(text.contains("http://127.0.0.1:8420/mcp"), "{text}");
        assert!(text.contains("http://127.0.0.1:8420/docs"), "{text}");
        assert!(
            text.contains("q quit · c config · 1 verify · 2 extract · 3 build-index"),
            "{text}"
        );
    }

    /// At 40x10 the priority fit keeps the spine (header, readiness,
    /// footer) and drops config + connect — graceful, not panicky.
    #[test]
    fn render_dashboard_at_40x10_keeps_the_spine_and_drops_the_extras() {
        let text = render_text(&populated_model(), 40, 10);
        assert!(text.contains("vtrex 0.1.0"), "{text}");
        assert!(text.contains("READINESS"), "{text}");
        assert!(text.contains("corpus folder"), "{text}");
        assert!(text.contains("q quit"), "{text}");
        assert!(
            !text.contains("CONNECT"),
            "connect dropped at 40x10: {text}"
        );
        assert!(
            !text.contains("Fam A"),
            "config summary dropped at 40x10: {text}"
        );
    }

    /// The card's no-panics bar: every size down to a single row renders
    /// (whatever fits fits — the header title is the line that survives
    /// everywhere; at width 1 it renders as its first character).
    #[test]
    fn render_survives_every_size_down_to_one_row() {
        let model = populated_model();
        for (width, height) in [(80, 24), (40, 10), (24, 8), (10, 3), (5, 2), (1, 1)] {
            let text = render_text(&model, width, height);
            let first_line = text.lines().next().unwrap_or("");
            assert!(
                first_line.starts_with('v'),
                "header title missing at {width}x{height}: {text:?}"
            );
        }
    }

    /// Step 5's progress guarantee at a small size: while an action runs,
    /// the progress line (phase + counts) survives the 40x10 fit.
    #[test]
    fn action_progress_line_survives_small_terminals() {
        let mut model = populated_model();
        model.apply(Update::Status(Ok(serde_json::json!({
            "ready": false,
            "next_action": null,
            "rows": [],
            "action": {"action": "verify", "phase": "running", "done": 3, "total": 12, "message": "verifying", "started_ms": 1, "finished_ms": null},
            "environment": {"headless": true, "recommended_management": "tui"},
            "mcp_url": "http://127.0.0.1:8420/mcp",
            "version": "0.1.0"
        }))));
        // The line itself survives the 40x10 fit (the section is not
        // dropped even when config/connect are). At width 40 the counts
        // clip, so the full text is checked at width 80 below.
        let small = render_text(&model, 40, 10);
        assert!(small.contains("ACTIONS"), "{small}");
        assert!(small.contains("verify"), "{small}");
        let wide = render_text(&model, 80, 10);
        assert!(wide.contains("ACTIONS — verify — running"), "{wide}");
        assert!(wide.contains("3/12"), "{wide}");
        assert!(wide.contains("verifying"), "{wide}");
    }

    /// The fit logic itself, checked through the section builder: at one
    /// row only the header survives; the footer keys survive at the
    /// 40x10 fit.
    #[test]
    fn fit_sections_prioritise_header_and_footer() {
        let model = populated_model();
        let one_row = fit_sections(dashboard_sections(&model, 80), 1);
        assert_eq!(one_row.len(), 1);
        let header: String = one_row[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(header.contains("vtrex"), "{header}");

        let small = fit_sections(dashboard_sections(&model, 40), 10);
        assert_eq!(small.len(), 10);
        let footer: String = small[small.len() - 1]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(footer.contains("q quit"), "{footer}");
    }

    /// Truncation is char-boundary safe and appends an ellipsis.
    #[test]
    fn truncate_is_char_safe_and_appends_an_ellipsis() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 6), "hello…");
        assert_eq!(truncate("héllo", 4), "hél…");
        assert_eq!(truncate("", 5), "");
    }
    // --- card step 4: headless testability — config view, state machine,
    //      PUT-body assembly, update application (all pure functions
    //      over structs; every test here touches no terminal) ---------------

    /// The config view renders its fields, the selection marker, and the
    /// staged-edit marker — all through TestBackend, no terminal.
    #[test]
    fn config_view_renders_fields_selection_and_staged_markers() {
        let mut model = populated_model();
        model.view = View::Config;
        // Stage one edit: corpus_path (field 0).
        model.config_state.selected = 0;
        model.config_state.begin("/srv/vault");
        model.config_state.input = "/srv/edited".to_string();
        model.config_state.commit();
        let text = render_text(&model, 80, 24);
        assert!(text.contains("SETTINGS"), "{text}");
        // The staged value shows in the field row, with the ✎ marker.
        assert!(text.contains("corpus_path = /srv/edited"), "{text}");
        assert!(text.contains("✎"), "staged marker: {text}");
        assert!(text.contains("▶"), "selection marker: {text}");
        // All nine §7b fields are listed (search_mode is not one of §7b's).
        for key in [
            "corpus_path",
            "management",
            "families",
            "model.base_url",
            "model.model",
            "model.api_key",
            "mcp.bind",
            "mcp.port",
            "mcp.auth_token",
        ] {
            assert!(text.contains(key), "field missing: {key}\n{text}");
        }
        assert!(text.contains("q quit"), "{text}");
    }

    /// The state machine: begin pre-fills non-secrets only (a secret
    /// field never pre-fills, even from a bogus current value), commit
    /// stages (re-commit replaces, never duplicates), cancel clears the
    /// input and leaves staged entries alone.
    #[test]
    fn config_state_machine_begin_commit_cancel() {
        let mut model = populated_model();
        model.view = View::Config;
        // Non-secret: begin pre-fills the current value.
        model.config_state.selected = 0;
        model.config_state.begin("/srv/vault");
        assert!(model.config_state.editing);
        assert_eq!(model.config_state.input, "/srv/vault");
        model.config_state.cancel();
        // Secret (field 5 = model.api_key): begin never pre-fills.
        model.config_state.selected = 5;
        model.config_state.begin("<set>");
        assert_eq!(model.config_state.input, "");
        model.config_state.cancel();
        // Commit stages; re-commit replaces, never duplicates.
        model.config_state.selected = 3; // model.base_url
        model.config_state.begin("");
        model.config_state.input = "http://100.69.81.92:1234/v1".to_string();
        model.config_state.commit();
        assert_eq!(
            model.config_state.staged,
            vec![(3, "http://100.69.81.92:1234/v1".to_string())]
        );
        model.config_state.selected = 3;
        model.config_state.begin("");
        model.config_state.input = "http://127.0.0.1:9/v1".to_string();
        model.config_state.commit();
        assert_eq!(model.config_state.staged.len(), 1, "re-commit replaces");
        assert_eq!(model.config_state.staged[0].1, "http://127.0.0.1:9/v1");
        assert!(!model.config_state.editing);
        // Cancel clears editing + input; staged survives.
        model.config_state.selected = 4;
        model.config_state.begin("");
        model.config_state.input = "temp".to_string();
        model.config_state.cancel();
        assert!(!model.config_state.editing);
        assert_eq!(model.config_state.input, "");
        assert_eq!(model.config_state.staged.len(), 1);
    }

    /// build_put_body: mcp.port input becomes a JSON number (bad input
    /// rejected), families split on commas (empties dropped), nested
    /// keys land in their tables (untouched fields preserved), unknown
    /// indices rejected.
    #[test]
    fn build_put_body_types_port_and_splits_families() {
        let config = config_payload();
        // Port: string input → JSON number.
        let body = build_put_body(&config, &[(7, "9420".to_string())]).expect("port");
        assert_eq!(body["mcp"]["port"].as_u64(), Some(9420));
        assert!(
            body["mcp"]["port"].is_number(),
            "port must be a JSON number"
        );
        // Bad port: rejected before anything is built.
        let err = build_put_body(&config, &[(7, "abc".to_string())]).unwrap_err();
        assert!(err.contains("mcp.port"), "{err}");
        // Families: comma-split, trimmed, empties dropped.
        let body = build_put_body(&config, &[(2, "Fam A, Fam B".to_string())]).expect("families");
        assert_eq!(body["families"], serde_json::json!(["Fam A", "Fam B"]));
        let body = build_put_body(&config, &[(2, "".to_string())]).expect("empty families");
        assert_eq!(body["families"], serde_json::json!([]));
        // Nested keys: model.* lands in the [model] table; the rest is
        // preserved untouched.
        let body = build_put_body(&config, &[(4, "new-model".to_string())]).expect("model name");
        assert_eq!(body["model"]["model"], "new-model");
        assert_eq!(
            body["model"]["base_url"], "http://127.0.0.1:1234/v1",
            "untouched fields preserved"
        );
        // Top-level scalars.
        let body = build_put_body(&config, &[(1, "gui".to_string())]).expect("management");
        assert_eq!(body["management"], "gui");
        // Unknown index: rejected.
        let err = build_put_body(&config, &[(99, "x".to_string())]).unwrap_err();
        assert!(err.contains("99"), "{err}");
    }

    /// model.apply covers the remaining update variants: trigger
    /// feedback, rejection, save success (message + staged cleared),
    /// save failure (staged kept for retry), config-fetch failure.
    #[test]
    fn model_apply_covers_trigger_and_save_updates() {
        let mut model = TuiModel::new("127.0.0.1:8420");
        model.apply(Update::Triggered { action: "verify" });
        assert!(model.message.as_deref().unwrap().contains("verify"));
        model.apply(Update::TriggerRejected {
            message: "an action is already running".into(),
        });
        assert!(model
            .message
            .as_deref()
            .unwrap()
            .contains("already running"));
        // Save success: message + staged cleared.
        model.config_state.staged.push((0, "/x".to_string()));
        model.apply(Update::Saved(Ok(serde_json::json!({"saved": true}))));
        assert_eq!(model.message.as_deref(), Some("saved"));
        assert!(
            model.config_state.staged.is_empty(),
            "staged cleared on save"
        );
        // Save failure: daemon's text surfaces; staged kept for retry.
        model.config_state.staged.push((0, "/x".to_string()));
        model.apply(Update::Saved(Err(
            "config invalid: mcp.port must be 1-65535".into(),
        )));
        assert!(model.message.as_deref().unwrap().contains("config invalid"));
        assert_eq!(model.config_state.staged.len(), 1, "staged kept for retry");
        // Config-fetch failure surfaces as a message.
        model.apply(Update::Config(Err("boom".into())));
        assert!(model.message.as_deref().unwrap().contains("boom"));
    }
    /// Key dispatch glue, headless: handle_key routes constructed key
    /// events to view transitions, action triggers, editing, save, and
    /// quit — no terminal, only crossterm event structs.
    #[test]
    fn handle_key_dispatches_dashboard_and_config_keys() {
        let press =
            |code: KeyCode| KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Press);
        let mut model = populated_model();

        // Dashboard: '1' triggers verify (and says so in the message).
        let cmd = handle_key(&mut model, &press(KeyCode::Char('1')));
        assert!(matches!(cmd, Some(Command::Trigger { action: "verify" })));
        assert!(model.message.as_deref().unwrap().contains("verify"));

        // Dashboard: '4' triggers the embeddings build.
        let cmd = handle_key(&mut model, &press(KeyCode::Char('4')));
        assert!(matches!(
            cmd,
            Some(Command::Trigger {
                action: "build-embeddings"
            })
        ));

        // 'c' opens the config view and asks for a config load.
        let cmd = handle_key(&mut model, &press(KeyCode::Char('c')));
        assert_eq!(model.view, View::Config);
        assert!(matches!(cmd, Some(Command::LoadConfig)));

        // Config view: Down moves the selection; Enter begins editing
        // (pre-filled with the field's current value — management = tui).
        handle_key(&mut model, &press(KeyCode::Down));
        assert_eq!(model.config_state.selected, 1);
        handle_key(&mut model, &press(KeyCode::Enter));
        assert!(model.config_state.editing);
        assert_eq!(model.config_state.input, "tui");

        // Typing appends; Enter commits (stages field 1).
        handle_key(&mut model, &press(KeyCode::Char('g')));
        handle_key(&mut model, &press(KeyCode::Enter));
        assert!(!model.config_state.editing);
        assert_eq!(model.config_state.staged, vec![(1, "tuig".to_string())]);

        // 's' with a staged edit asks for a save.
        let cmd = handle_key(&mut model, &press(KeyCode::Char('s')));
        assert!(matches!(cmd, Some(Command::SaveConfig { .. })));

        // Esc returns to the dashboard; 'q' quits from there.
        handle_key(&mut model, &press(KeyCode::Esc));
        assert_eq!(model.view, View::Dashboard);
        handle_key(&mut model, &press(KeyCode::Char('q')));
        assert!(model.should_quit);

        // Release events are ignored — only Press acts.
        let mut model2 = populated_model();
        handle_key(
            &mut model2,
            &KeyEvent::new_with_kind(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            ),
        );
        assert!(!model2.should_quit);
    }
    // --- card step 5: progress never freezes the UI + cleanup safety -------

    /// The REAL worker component (not a re-implementation): on the 2×2
    /// fixture daemon it streams status updates through the channel —
    /// the exact path the TUI's event loop consumes. The caller never
    /// blocks on a socket: every wait is a channel recv with a timeout.
    #[test]
    fn worker_streams_progress_through_the_channel() {
        let root = tempdir("worker");
        let fixture = crate::fixtures::generate(&root).expect("generate 2x2 fixture");
        let config = config::Config {
            corpus_path: fixture.corpus.display().to_string(),
            ..Default::default()
        };
        let state =
            control::AppState::new(config, fixture.data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _runtime) = control::tests::spawn_test_server(state);
        let addr = base.strip_prefix("http://").expect("http base");

        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        let (upd_tx, upd_rx) = mpsc::channel::<Update>();
        let worker_addr = addr.to_string();
        let handle = std::thread::spawn(move || worker(worker_addr, cmd_rx, upd_tx));

        // The config-load path answers on request.
        cmd_tx.send(Command::LoadStatus).expect("send LoadStatus");
        let initial = loop {
            match upd_rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Update::Status(Ok(value))) => break value,
                Ok(_) => continue,
                Err(error) => panic!("no initial status: {error}"),
            }
        };
        assert_eq!(initial["ready"], false, "fresh daemon is not ready");

        // Trigger verify; the worker acknowledges, then streams status
        // updates until the action reaches a terminal phase.
        cmd_tx
            .send(Command::Trigger { action: "verify" })
            .expect("send Trigger");
        let mut saw_triggered = false;
        let mut final_value = Value::Null;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            match upd_rx.recv_timeout(std::time::Duration::from_millis(200)) {
                Ok(Update::Triggered { action }) => {
                    assert_eq!(action, "verify");
                    saw_triggered = true;
                }
                Ok(Update::Status(Ok(value))) => {
                    let phase = value["action"]["phase"].as_str().unwrap_or("");
                    if phase == "done" || phase == "failed" {
                        final_value = value;
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => continue,
            }
        }
        assert!(saw_triggered, "the worker acknowledged the trigger");
        assert_eq!(
            final_value["action"]["phase"], "done",
            "verify finished: {final_value}"
        );
        // The terminal status carries the updated readiness truth.
        let rows = final_value["rows"].as_array().expect("rows");
        let verified = rows
            .iter()
            .find(|row| row["check"].as_str() == Some("verified"))
            .expect("verified row");
        assert_eq!(
            verified["ready"], true,
            "verified row after verify: {verified}"
        );

        // The save path answers too (the masked config round-trips).
        cmd_tx.send(Command::LoadConfig).expect("send LoadConfig");
        let config_value = loop {
            match upd_rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Update::Config(Ok(value))) => break value,
                Ok(_) => continue,
                Err(error) => panic!("no config: {error}"),
            }
        };
        assert!(config_value["corpus_path"].is_string());
        cmd_tx
            .send(Command::SaveConfig {
                body: config_value.clone(),
            })
            .expect("send SaveConfig");
        let mut saved = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            match upd_rx.recv_timeout(std::time::Duration::from_millis(200)) {
                Ok(Update::Saved(Ok(_))) => {
                    saved = true;
                    break;
                }
                Ok(_) => continue,
                Err(_) => continue,
            }
        }
        assert!(saved, "the save path answered");

        cmd_tx.send(Command::Shutdown).expect("shutdown");
        handle.join().expect("worker thread exits cleanly");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A dead daemon: the worker keeps polling and delivers the card's
    /// wording through the channel — the loop never wedges on a socket
    /// failure, and Shutdown still works afterwards.
    #[test]
    fn worker_reports_unreachable_without_wedging() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            listener.local_addr().expect("addr").port()
        };
        let addr = format!("127.0.0.1:{port}");
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        let (upd_tx, upd_rx) = mpsc::channel::<Update>();
        let handle = std::thread::spawn(move || worker(addr, cmd_rx, upd_tx));

        let mut errors = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline && errors < 2 {
            if let Ok(Update::Status(Err(message))) =
                upd_rx.recv_timeout(std::time::Duration::from_millis(300))
            {
                assert!(
                    message.contains("daemon not running"),
                    "the card's wording: {message}"
                );
                errors += 1;
            }
        }
        assert!(errors >= 1, "the worker reported the dead daemon");
        cmd_tx.send(Command::Shutdown).expect("shutdown");
        handle.join().expect("worker thread exits cleanly");
    }

    /// Raw-mode cleanup is idempotent and safe with no terminal
    /// initialized: the panic hook and the post-loop cleanup can both
    /// call it, and neither may panic (card step 5's cleanup guarantee,
    /// at its testable core).
    #[test]
    fn cleanup_terminal_is_safe_and_idempotent() {
        cleanup_terminal_quietly();
        cleanup_terminal_quietly(); // the second call must not panic
    }
}

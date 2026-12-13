//! TUI management surface — card C5 (M3), spec §4/§7a/§7b/§7c.
//!
//! `vtrex tui` — the ratatui management surface: readiness panel (§7a
//! rows + next action), config summary (corpus path, management, MCP
//! port/bind, families), action triggers (verify/extract/build-index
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
        "  q quit · c config · 1 verify · 2 extract · 3 build-index",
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

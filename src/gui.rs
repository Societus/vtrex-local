//! GUI management surface — card C6 (M3), spec §1/§4/§7a/§7b/§14.
//!
//! `vtrex gui` — the egui/eframe management surface, compiled ONLY behind
//! the default-off `gui` cargo feature (spec §4: "Those deps sit behind a
//! default-off cargo feature `gui`"). Two worlds, one subcommand:
//!
//! - **with `gui`**: a native egui window — the readiness box (§7a rows +
//!   next actions + live action progress), the ONE model-endpoint form
//!   (§7b: base URL / model name / API key password field), the corpus
//!   path / MCP port+bind / families displays, and an "open docs" button
//!   that hands the docs URL to the system browser via the `open` crate
//!   (spec §2 non-goals: no webview of any kind).
//! - **without `gui`** (the default, headless-first-class build): the
//!   subcommand prints "built without gui feature" and exits nonzero; the
//!   default tree links no eframe/winit/glow at all (card constraint 7).
//!
//! Single source of truth (card step 3, same rule as C4/C5): every
//! displayed value comes from the daemon's control API (`/api/*`) and
//! every write goes through `PUT /api/config` — the GUI is a thin client
//! and never touches state directly. A worker thread owns all HTTP (the
//! egui repaint loop only drains a channel and renders — it never blocks
//! on a socket), mirroring C5's TUI.
//!
//! Credentials (card constraint 11, spec §12): the API key field is a
//! password input; `model.api_key` arrives from `GET /api/config` already
//! masked with the `<redacted>` sentinel and is never displayed or
//! pre-filled; the real key travels only in the PUT body that the daemon
//! persists at mode 0600. Nothing secret is logged or rendered as a value.

use std::process::ExitCode;

#[cfg(feature = "gui")]
use crate::config;

/// `vtrex gui` — launch the egui surface (the `gui` feature's whole point).
///
/// Feature-gated per the card's step 1: this body exists only under
/// `#[cfg(feature = "gui")]`; the headless variant below prints the card's
/// message and exits nonzero instead.
#[cfg(feature = "gui")]
pub fn command(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("vtrex gui takes no arguments (got: {})", args.join(" "));
        return ExitCode::FAILURE;
    }
    // Address resolution mirrors C4/C5 exactly: `VTREX_LISTEN_ADDR`
    // override, else the configured bind. That is address resolution, not
    // state — every displayed value still comes from /api/*.
    let config = match config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("vtrex: config load failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let addr = std::env::var("VTREX_LISTEN_ADDR").unwrap_or_else(|_| config.listen_addr());
    impl_gui::run(&addr)
}

/// The headless world's contract (card step 1): "built without gui
/// feature" + nonzero exit. No eframe code path exists here to reach.
#[cfg(not(feature = "gui"))]
pub fn command(_args: &[String]) -> ExitCode {
    eprintln!("vtrex gui: built without gui feature (rebuild with --features gui)");
    ExitCode::FAILURE
}

// ---------------------------------------------------------------------------
// The gui feature's whole implementation. The module itself is
// cfg-gated, so with the feature off NONE of this exists: no eframe/winit/
// glow code, no worker, no model — the headless tree stays lean (card
// constraint 7, spec §4).
// ---------------------------------------------------------------------------
#[cfg(feature = "gui")]
mod impl_gui {
    use std::process::ExitCode;
    use std::sync::mpsc;
    use std::time::Duration;

    use serde_json::{json, Value};

    use crate::cli;

    /// Status/PUT budget — the daemon is loopback-local; this only bounds
    /// a wedged socket (same policy as C4's status fetch and C5's TUI).
    const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
    /// How often the worker re-fetches `/api/status` (the progress pump —
    /// the GUI never blocks on the daemon, card pitfall).
    const POLL_INTERVAL: Duration = Duration::from_millis(500);

    // -------------------------------------------------------------------------
    // Client — the allowlist's one HTTP client (ureq), C4/C5 precedent.
    // The daemon's serve path never executes any of this; only the GUI's
    // worker thread does.
    // -------------------------------------------------------------------------

    /// A fresh ureq agent with the fetch timeout.
    fn agent() -> ureq::Agent {
        ureq::AgentBuilder::new().timeout(FETCH_TIMEOUT).build()
    }

    /// `GET http://{addr}{path}` → parsed JSON. Transport errors route
    /// through [`crate::cli::unreachable_message`] (the card's daemon-down
    /// wording, single-sourced from C4); non-2xx surfaces the daemon's own
    /// error text when it carries one.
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
    /// everything else → the card's unreachable wording.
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

    // -------------------------------------------------------------------------
    // Worker — the only thread that talks HTTP (C5's shape, minus the
    // action triggers the C6 card does not ask for).
    // -------------------------------------------------------------------------

    /// Commands the UI sends to the worker.
    enum Command {
        /// Fetch `/api/status` now (startup + save follow-up).
        LoadStatus,
        /// Fetch `/api/config` now (startup + after a successful save).
        LoadConfig,
        /// PUT the assembled config body.
        SaveConfig { body: Value },
    }

    /// Updates the worker sends back to the UI.
    enum Update {
        Status(Result<Value, String>),
        Config(Result<Value, String>),
        Saved(Result<Value, String>),
    }

    /// The worker loop: blocks on the command channel with a timeout; a
    /// timeout IS the periodic status poll, so progress lines keep moving
    /// without any UI action (the card's "never block on the daemon").
    fn worker(addr: String, cmd_rx: mpsc::Receiver<Command>, tx: mpsc::Sender<Update>) {
        let agent = agent();
        loop {
            match cmd_rx.recv_timeout(POLL_INTERVAL) {
                Ok(Command::LoadStatus) => {
                    let _ = tx.send(Update::Status(get_json(&agent, &addr, "/api/status")));
                }
                Ok(Command::LoadConfig) => {
                    let _ = tx.send(Update::Config(get_json(&agent, &addr, "/api/config")));
                }
                Ok(Command::SaveConfig { body }) => match put_config(&agent, &addr, &body) {
                    Ok(value) => {
                        let _ = tx.send(Update::Saved(Ok(value)));
                        // Reload both views so the saved truth is what shows.
                        let _ = tx.send(Update::Status(get_json(&agent, &addr, "/api/status")));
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

    // -------------------------------------------------------------------------
    // Model — plain Rust structs (card step 3: immediate-mode state, no
    // framework-owned mutable state). Every field is either derived from
    // an /api/* payload or a user edit staged for the PUT body.
    // -------------------------------------------------------------------------

    /// One §7a readiness row (daemon's own wording, verbatim).
    #[derive(Clone, Debug, Default)]
    struct RowView {
        check: String,
        ready: bool,
        detail: String,
        next_action: Option<String>,
    }

    /// The status payload's `action` object (progress of a running
    /// verify/extract/build-index, wherever it was triggered from).
    #[derive(Clone, Debug, Default)]
    struct ActionView {
        action: Option<String>,
        phase: String,
        done: u64,
        total: u64,
        message: String,
    }

    /// The displays the card's step 2 names: corpus path, MCP
    /// port/bind, families filter. Secrets never appear here.
    #[derive(Clone, Debug, Default)]
    struct Displays {
        corpus_path: String,
        mcp: String,
        families: String,
    }

    /// The ONE model-endpoint form (§7b). `api_key` is the live password
    /// input: blank = keep the stored key (the PUT body then carries the
    /// `<redacted>` sentinel, which the daemon resolves to the stored
    /// value); non-blank = the new key, which travels only in the PUT
    /// body. `api_key_set` drives the field's hint (set-ness, never a
    /// value).
    #[derive(Clone, Debug, Default)]
    struct EndpointForm {
        base_url: String,
        model: String,
        api_key: String,
        api_key_set: bool,
    }

    /// The whole GUI state. Nothing here reads or writes the daemon's
    /// files directly — config arrives masked from `GET /api/config` and
    /// leaves only through `PUT /api/config`.
    #[derive(Debug, Default)]
    struct GuiModel {
        addr: String,
        docs_url: String,
        version: Option<String>,
        ready: Option<bool>,
        next_action: Option<String>,
        rows: Vec<RowView>,
        action: ActionView,
        mcp_url: Option<String>,
        status_error: Option<String>,
        message: Option<String>,
        /// The masked config JSON — the base every PUT body is built
        /// from, so unedited fields (and `<redacted>` sentinels) round-trip.
        config: Option<Value>,
        displays: Option<Displays>,
        form: EndpointForm,
    }

    impl GuiModel {
        /// Merge one worker update (the UI's only state transition).
        fn apply(&mut self, update: Update) {
            match update {
                Update::Status(Ok(value)) => {
                    self.status_error = None;
                    self.version = value["version"].as_str().map(String::from);
                    self.ready = value["ready"].as_bool();
                    self.next_action = value["next_action"].as_str().map(String::from);
                    self.rows = value["rows"]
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
                        .unwrap_or_default();
                    let action = &value["action"];
                    self.action = ActionView {
                        action: action["action"].as_str().map(String::from),
                        phase: action["phase"].as_str().unwrap_or("idle").to_string(),
                        done: action["done"].as_u64().unwrap_or(0),
                        total: action["total"].as_u64().unwrap_or(0),
                        message: action["message"].as_str().unwrap_or("").to_string(),
                    };
                    self.mcp_url = value["mcp_url"].as_str().map(String::from);
                }
                Update::Status(Err(error)) => {
                    self.status_error = Some(error);
                }
                Update::Config(Ok(value)) => {
                    self.displays = Some(displays_from_config(&value));
                    // Re-seed the form from the (masked) config: the base
                    // URL and model name echo what is stored; the API key
                    // input stays blank — a stored secret is never pulled
                    // back into the GUI (constraint 11).
                    self.form = EndpointForm {
                        base_url: value["model"]["base_url"]
                            .as_str()
                            .unwrap_or("")
                            .to_string(),
                        model: value["model"]["model"].as_str().unwrap_or("").to_string(),
                        api_key: String::new(),
                        api_key_set: !value["model"]["api_key"].as_str().unwrap_or("").is_empty(),
                    };
                    self.config = Some(value);
                }
                Update::Config(Err(message)) => {
                    self.message = Some(format!("config fetch failed: {message}"));
                }
                Update::Saved(Ok(_)) => {
                    self.message = Some("saved".to_string());
                }
                Update::Saved(Err(message)) => {
                    self.message = Some(format!("save failed: {message}"));
                }
            }
        }
    }

    /// The card's display set from the masked config: corpus path, MCP
    /// bind:port, families (empty list = "(all)").
    fn displays_from_config(value: &Value) -> Displays {
        let corpus_path = value["corpus_path"].as_str().unwrap_or("");
        let families = match value["families"].as_array() {
            Some(list) if !list.is_empty() => list
                .iter()
                .filter_map(|entry| entry.as_str())
                .collect::<Vec<&str>>()
                .join(", "),
            _ => "(all)".to_string(),
        };
        let bind = value["mcp"]["bind"].as_str().unwrap_or("");
        let port = value["mcp"]["port"].as_u64().unwrap_or(0);
        Displays {
            corpus_path: if corpus_path.is_empty() {
                "(unset)".to_string()
            } else {
                corpus_path.to_string()
            },
            mcp: format!("{bind}:{port}"),
            families,
        }
    }

    /// Assemble the PUT body: the masked config JSON is the base (so
    /// unedited fields and `<redacted>` sentinels round-trip untouched),
    /// with the form's three fields overlaid. A blank API key keeps
    /// whatever the mask carried — `<redacted>` (the daemon preserves the
    /// stored key) or "" (stays unset).
    fn build_put_body(config: &Value, form: &EndpointForm) -> Value {
        let mut body = config.clone();
        body["model"]["base_url"] = json!(form.base_url);
        body["model"]["model"] = json!(form.model);
        if !form.api_key.is_empty() {
            body["model"]["api_key"] = json!(form.api_key);
        }
        body
    }

    // -------------------------------------------------------------------------
    // The eframe app — drains the worker channel every frame, renders,
    // and asks for the next repaint at the poll interval.
    // -------------------------------------------------------------------------

    struct GuiApp {
        model: GuiModel,
        cmd_tx: mpsc::Sender<Command>,
        upd_rx: mpsc::Receiver<Update>,
    }

    impl eframe::App for GuiApp {
        fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
            // Drain everything the worker has queued (never blocks: a
            // slow daemon just means fewer updates this frame).
            while let Ok(update) = self.upd_rx.try_recv() {
                self.model.apply(update);
            }
            let cmd_tx = &self.cmd_tx;
            eframe::egui::CentralPanel::default().show(ui, |ui| {
                eframe::egui::ScrollArea::vertical().show(ui, |ui| {
                    render(&mut self.model, cmd_tx, ui);
                });
            });
            // The next frame at the poll interval — the progress pump.
            ui.ctx().request_repaint_after(POLL_INTERVAL);
        }
    }

    /// The card's step-2 content: readiness box (§7a), the ONE
    /// model-endpoint form (§7b), the corpus/MCP/families displays, and
    /// the open-docs button (system browser via `open`, NO webview).
    fn render(model: &mut GuiModel, cmd_tx: &mpsc::Sender<Command>, ui: &mut eframe::egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("vtrex — Field Manual Vault");
            if let Some(version) = &model.version {
                ui.colored_label(eframe::egui::Color32::GRAY, format!("v{version}"));
            }
        });
        if let Some(error) = &model.status_error {
            ui.colored_label(
                eframe::egui::Color32::RED,
                format!("daemon unreachable: {error}"),
            );
        } else {
            match model.ready {
                Some(true) => {
                    ui.colored_label(eframe::egui::Color32::GREEN, "READY — all v1 checks green");
                }
                Some(false) => {
                    let next = model.next_action.as_deref().unwrap_or("(no next action)");
                    ui.colored_label(
                        eframe::egui::Color32::YELLOW,
                        format!("NOT READY — next: {next}"),
                    );
                }
                None => {
                    ui.label("waiting for the daemon…");
                }
            };
        }
        ui.add_space(8.0);

        // -- readiness box (§7a) --------------------------------------------
        ui.heading("Readiness");
        if model.rows.is_empty() && model.status_error.is_none() {
            ui.label("waiting for the daemon…");
        }
        for row in &model.rows {
            let mark = if row.ready { "✓" } else { "✗" };
            let color = if row.ready {
                eframe::egui::Color32::GREEN
            } else {
                eframe::egui::Color32::RED
            };
            ui.horizontal(|ui| {
                ui.colored_label(color, mark);
                ui.label(&row.check);
                ui.label(&row.detail);
                if !row.ready {
                    if let Some(next) = &row.next_action {
                        ui.colored_label(eframe::egui::Color32::YELLOW, format!("→ {next}"));
                    }
                }
            });
        }
        if model.action.phase != "idle" || model.action.action.is_some() {
            let name = model.action.action.as_deref().unwrap_or("action");
            ui.colored_label(
                eframe::egui::Color32::LIGHT_BLUE,
                format!(
                    "{name}: {} {}/{} — {}",
                    model.action.phase, model.action.done, model.action.total, model.action.message
                ),
            );
        }
        ui.add_space(8.0);

        // -- the ONE model-endpoint form (§7b) --------------------------------
        ui.heading("Model endpoint");
        ui.label(
            "Any OpenAI-compatible endpoint. Semantic/ask ships in v1.1 once keyword parity is proven.",
        );
        ui.label("Base URL");
        ui.add(
            eframe::egui::TextEdit::singleline(&mut model.form.base_url)
                .hint_text("http://127.0.0.1:11434/v1"),
        );
        ui.label("Model name");
        ui.add(eframe::egui::TextEdit::singleline(&mut model.form.model).hint_text("llama3.1:8b"));
        ui.label("API key");
        let hint = if model.form.api_key_set {
            "<set — leave blank to keep the stored key>"
        } else {
            "<unset — optional>"
        };
        ui.add(
            eframe::egui::TextEdit::singleline(&mut model.form.api_key)
                .password(true)
                .hint_text(hint),
        );
        if ui.button("Save model endpoint").clicked() {
            if let Some(config) = &model.config {
                let body = build_put_body(config, &model.form);
                let _ = cmd_tx.send(Command::SaveConfig { body });
                model.message = Some("saving…".to_string());
            } else {
                model.message = Some("config not loaded yet — try again in a moment".to_string());
            }
        }
        if let Some(message) = &model.message {
            ui.colored_label(eframe::egui::Color32::LIGHT_BLUE, message);
        }
        ui.add_space(8.0);

        // -- displays: corpus path / MCP port+bind / families -----------------
        ui.heading("Current settings");
        match &model.displays {
            Some(displays) => {
                let corpus_path = displays.corpus_path.clone();
                let mcp = displays.mcp.clone();
                let families = displays.families.clone();
                ui.horizontal(|ui| {
                    ui.label("Corpus:");
                    ui.label(corpus_path);
                });
                ui.horizontal(|ui| {
                    ui.label("MCP:");
                    if let Some(url) = mcp_url_text(model) {
                        ui.label(format!("{mcp} ({url})"));
                    } else {
                        ui.label(mcp);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Families:");
                    ui.label(families);
                });
            }
            None => {
                ui.label("waiting for the daemon…");
            }
        }
        ui.add_space(8.0);

        // -- open docs: system browser via `open`, NO webview (spec §2) ------
        ui.horizontal(|ui| {
            if ui.button("Open docs").clicked() {
                let url = model.docs_url.clone();
                match open::that(&url) {
                    Ok(()) => model.message = Some(format!("opening {url} in your browser…")),
                    Err(error) => {
                        model.message = Some(format!("could not open the docs page: {error}"))
                    }
                }
            }
            ui.colored_label(eframe::egui::Color32::GRAY, &model.docs_url);
        });
        ui.add_space(8.0);
        ui.colored_label(
            eframe::egui::Color32::GRAY,
            format!(
                "daemon: http://{}/api/status — the GUI reads and writes only through /api/*",
                model.addr
            ),
        );
    }

    /// The MCP URL text for the MCP display line (the status payload's
    /// own `mcp_url` field — the daemon's SSOT, not a re-derived guess).
    fn mcp_url_text(model: &GuiModel) -> Option<String> {
        model.mcp_url.clone()
    }

    // -------------------------------------------------------------------------
    // Entry point (called by `gui::command`).
    // -------------------------------------------------------------------------

    /// Open the native window. The worker thread outlives the window
    /// only until the app's sender drops (window close → run_native
    /// returns → the app is dropped → the worker sees Disconnected and
    /// exits); no terminal state exists to restore (unlike the TUI).
    pub fn run(addr: &str) -> ExitCode {
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        let (upd_tx, upd_rx) = mpsc::channel::<Update>();
        let worker_addr = addr.to_string();
        std::thread::spawn(move || worker(worker_addr, cmd_rx, upd_tx));

        let model = GuiModel {
            addr: addr.to_string(),
            docs_url: format!("http://{addr}/docs"),
            ..Default::default()
        };
        let _ = cmd_tx.send(Command::LoadStatus);
        let _ = cmd_tx.send(Command::LoadConfig);
        let app = GuiApp {
            model,
            cmd_tx,
            upd_rx,
        };

        let options = eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_title("vtrex — Field Manual Vault")
                .with_inner_size([720.0, 560.0])
                .with_min_inner_size([480.0, 360.0]),
            ..Default::default()
        };
        match eframe::run_native(
            "vtrex",
            options,
            Box::new(move |_cc| Ok(Box::new(app) as Box<dyn eframe::App>)),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("vtrex gui: window failed: {error}");
                ExitCode::FAILURE
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    /// The default (headless) variant's contract: `vtrex gui` prints the
    /// card's message and exits nonzero. The eframe path is cfg'd out
    /// entirely, so this test needs no display and runs in the default
    /// suite (`cargo test --all`).
    ///
    /// Paths are explicit and no glob import lives here: under the `gui`
    /// feature this module is empty, and a bare `use super::*` there is
    /// an unused-import error under clippy `-D warnings` (caught by
    /// step 1's clippy-gui run, fixed before the step's gate tail).
    #[cfg(not(feature = "gui"))]
    #[test]
    fn gui_without_the_feature_exits_nonzero() {
        assert_eq!(super::command(&[]), std::process::ExitCode::FAILURE);
        // The feature gate outranks argument handling: even a well-formed
        // invocation still reports the missing feature.
        assert_eq!(
            super::command(&["--whatever".to_string()]),
            std::process::ExitCode::FAILURE
        );
    }
}

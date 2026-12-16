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

    /// Commands from the UI to the worker.
    #[derive(Debug)]
    pub enum Command {
        /// Fetch `/api/status` now (startup + save follow-up).
        LoadStatus,
        /// Fetch `/api/config` now (startup + after a successful save).
        LoadConfig,
        /// PUT the assembled config body.
        SaveConfig { body: Value },
    }

    /// Updates from the worker to the UI.
    #[derive(Debug)]
    pub enum Update {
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
            // ASCII marks on purpose: egui's bundled font stack (Ubuntu-Light
            // + NotoEmoji + emoji-icon-font) lacks ✓/✗/→ — the Xvfb smoke
            // caught them rendering as tofu boxes. Colored words render
            // everywhere and read unambiguously (spec §7a's ✓/✗ is the
            // status *semantic*; the TUI keeps the glyphs — terminal fonts
            // have them).
            let (mark, color) = if row.ready {
                ("OK", eframe::egui::Color32::GREEN)
            } else {
                ("NO", eframe::egui::Color32::RED)
            };
            ui.horizontal(|ui| {
                ui.colored_label(color, mark);
                ui.label(&row.check);
                ui.label(&row.detail);
                if !row.ready {
                    if let Some(next) = &row.next_action {
                        ui.colored_label(eframe::egui::Color32::YELLOW, format!("next: {next}"));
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
            "Any OpenAI-compatible endpoint. Semantic search and ask need vectors built once: POST /api/build-embeddings or TUI key 4.",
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

    // -------------------------------------------------------------------------
    // Tests — gui feature only (`cargo test --features gui`; the default
    // suite never compiles this module). Everything here drives the SAME
    // code paths the live GUI uses: the ureq client functions against a
    // real spawned daemon, the plain-struct model, and the PUT-body
    // assembly. No display, no window, no terminal (constraint 5: tests
    // stay offline by default — a loopback daemon is the only network).
    // -------------------------------------------------------------------------
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::control;
        use std::fs;

        /// Unique-per-test temp dir (parallel-safe; cleaned at test end).
        fn tempdir(tag: &str) -> std::path::PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "vtrex-c6-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("tempdir create");
            dir
        }

        /// Spawn a real daemon over the given config; return its base URL
        /// (with scheme) and keep the runtime alive.
        fn spawn_daemon(
            config: crate::config::Config,
            data_dir: std::path::PathBuf,
        ) -> (String, tokio::runtime::Runtime) {
            let state = control::AppState::new(config, data_dir, "127.0.0.1:9".to_string());
            control::tests::spawn_test_server(state)
        }

        /// The card's acceptance: settings round-trip via PUT /api/config.
        /// Masked GET → form edits → PUT body → read back: the edits
        /// persist, the stored secret survives untouched (the real value
        /// lives only in the 0600 file).
        #[test]
        fn config_round_trip_via_put() {
            let root = tempdir("roundtrip");
            let data_dir = root.join("data");
            fs::create_dir_all(&data_dir).expect("data dir");

            let config = crate::config::Config {
                corpus_path: "/c6/seed".to_string(),
                model: crate::config::ModelEndpoint {
                    base_url: "http://127.0.0.1:11434/v1".to_string(),
                    model: "fixture-model".to_string(),
                    api_key: "c6-seed-marker-7f3a".to_string(),
                    ..Default::default()
                },
                ..Default::default()
            };
            let (base, _runtime) = spawn_daemon(config, data_dir.clone());
            let addr = base.strip_prefix("http://").expect("http base");
            let agent = agent();

            // The GUI's read path: the masked view carries the sentinel.
            let masked = get_json(&agent, addr, "/api/config").expect("read");
            assert_eq!(masked["model"]["api_key"], crate::config::PUT_PRESERVE);

            // The model, fed by that payload, seeds the form: base URL and
            // model name echo what is stored; the key input stays blank —
            // a stored secret never re-enters the GUI (constraint 11).
            let mut model = GuiModel {
                addr: addr.to_string(),
                docs_url: format!("http://{addr}/docs"),
                ..Default::default()
            };
            model.apply(Update::Config(Ok(masked)));
            assert_eq!(model.form.base_url, "http://127.0.0.1:11434/v1");
            assert_eq!(model.form.model, "fixture-model");
            assert!(model.form.api_key.is_empty(), "key field must stay blank");
            assert!(model.form.api_key_set, "set-ness shows in the hint");

            // Edit the form — base URL + model name; the key field stays
            // blank, so the PUT body carries the sentinel (preserve).
            model.form.base_url = "http://10.0.0.9:1234/v1".to_string();
            model.form.model = "qwen4-35b".to_string();
            let body = build_put_body(&model.config.clone().expect("config"), &model.form);
            assert_eq!(body["model"]["api_key"], crate::config::PUT_PRESERVE);
            assert_eq!(body["model"]["base_url"], "http://10.0.0.9:1234/v1");
            assert_eq!(body["model"]["model"], "qwen4-35b");

            // The GUI's only write path.
            let saved = put_config(&agent, addr, &body).expect("put");
            assert_eq!(saved["saved"], true, "{saved}");

            // Read back through the same path.
            let after = get_json(&agent, addr, "/api/config").expect("reread");
            assert_eq!(after["model"]["base_url"], "http://10.0.0.9:1234/v1");
            assert_eq!(after["model"]["model"], "qwen4-35b");
            assert_eq!(after["model"]["api_key"], crate::config::PUT_PRESERVE);

            // The stored secret survived the round trip — only in the 0600
            // file (the daemon's own save path; C4's assertion shape).
            let path = data_dir.join("config.toml");
            let loaded = crate::config::load_from(&path).expect("load file");
            assert_eq!(loaded.model.base_url, "http://10.0.0.9:1234/v1");
            assert_eq!(loaded.model.model, "qwen4-35b");
            assert_eq!(loaded.model.api_key, "c6-seed-marker-7f3a");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&path).expect("meta").permissions().mode();
                assert_eq!(mode & 0o777, 0o600, "config.toml must stay 0600");
            }
            let _ = fs::remove_dir_all(&root);
        }

        /// Typing a new key replaces the stored one; afterward the GUI only
        /// ever sees set-ness again (the value never comes back).
        #[test]
        fn typed_key_replaces_the_stored_secret() {
            let root = tempdir("key-replace");
            let data_dir = root.join("data");
            fs::create_dir_all(&data_dir).expect("data dir");

            let config = crate::config::Config {
                model: crate::config::ModelEndpoint {
                    base_url: String::new(),
                    model: String::new(),
                    api_key: "c6-seed-marker-7f3a".to_string(),
                    ..Default::default()
                },
                ..Default::default()
            };
            let (base, _runtime) = spawn_daemon(config, data_dir.clone());
            let addr = base.strip_prefix("http://").expect("http base");
            let agent = agent();

            let masked = get_json(&agent, addr, "/api/config").expect("read");
            let mut model = GuiModel::default();
            model.apply(Update::Config(Ok(masked)));
            model.form.api_key = "c6-adv-marker-9e2b".to_string();
            let body = build_put_body(&model.config.clone().expect("config"), &model.form);
            assert_eq!(body["model"]["api_key"], "c6-adv-marker-9e2b");

            let saved = put_config(&agent, addr, &body).expect("put");
            assert_eq!(saved["saved"], true, "{saved}");

            let path = data_dir.join("config.toml");
            let loaded = crate::config::load_from(&path).expect("load file");
            assert_eq!(loaded.model.api_key, "c6-adv-marker-9e2b");

            // And the read path only ever reports set-ness now.
            let after = get_json(&agent, addr, "/api/config").expect("reread");
            assert_eq!(after["model"]["api_key"], crate::config::PUT_PRESERVE);
            let _ = fs::remove_dir_all(&root);
        }

        /// The PUT body overlays the form on the masked config; every
        /// other field round-trips untouched.
        #[test]
        fn build_put_body_overlays_the_form_on_the_masked_config() {
            let config = json!({
                "corpus_path": "/srv/vault",
                "management": "tui",
                "families": ["Fam A"],
                "search_mode": "fts5",
                "model": {"base_url": "", "model": "", "api_key": crate::config::PUT_PRESERVE},
                "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": ""}
            });
            let form = EndpointForm {
                base_url: "http://127.0.0.1:11434/v1".to_string(),
                model: "m".to_string(),
                api_key: String::new(),
                api_key_set: true,
            };
            let body = build_put_body(&config, &form);
            assert_eq!(body["corpus_path"], "/srv/vault");
            assert_eq!(body["management"], "tui");
            assert_eq!(body["families"], json!(["Fam A"]));
            assert_eq!(body["mcp"]["port"], 8420);
            assert_eq!(body["model"]["base_url"], "http://127.0.0.1:11434/v1");
            assert_eq!(body["model"]["model"], "m");
            // Blank key field → the sentinel rides through (preserve).
            assert_eq!(body["model"]["api_key"], crate::config::PUT_PRESERVE);
        }

        /// Single source of truth (card step 3): the GUI sees the daemon,
        /// not the file — a config.toml on disk telling a different story
        /// never reaches the model.
        #[test]
        fn the_gui_sees_the_daemon_not_the_file() {
            let root = tempdir("ssot");
            let data_dir = root.join("data");
            fs::create_dir_all(&data_dir).expect("data dir");

            let config = crate::config::Config {
                corpus_path: "/c6/daemon-view".to_string(),
                ..Default::default()
            };
            let (base, _runtime) = spawn_daemon(config, data_dir.clone());
            let addr = base.strip_prefix("http://").expect("http base");

            // A direct-file write lands on disk — the daemon's in-memory
            // config is untouched, and is the truth.
            let file_config = crate::config::Config {
                corpus_path: "/c6/file-view".to_string(),
                ..Default::default()
            };
            crate::config::save_to(&file_config, &data_dir.join("config.toml"))
                .expect("file write");

            let agent = agent();
            let from_api = get_json(&agent, addr, "/api/config").expect("read");
            let mut model = GuiModel::default();
            model.apply(Update::Config(Ok(from_api)));
            assert_eq!(
                model.displays.expect("displays").corpus_path,
                "/c6/daemon-view",
                "only the daemon's view is the GUI's source"
            );
            let _ = fs::remove_dir_all(&root);
        }

        /// The status payload maps field-for-field onto the model (the
        /// readiness box's data path).
        #[test]
        fn status_payload_maps_onto_the_model() {
            let mut model = GuiModel::default();
            model.apply(Update::Status(Ok(json!({
                "ready": false,
                "next_action": "run verify",
                "rows": [
                    {"check": "corpus folder", "ready": false, "detail": "/srv/vault (no index.csv there)", "next_action": "point me at your download folder"}
                ],
                "action": {"action": "verify", "phase": "hashing", "done": 12, "total": 340, "message": "sha256 pass 1"},
                "mcp_url": "http://127.0.0.1:8420/mcp",
                "version": "1.2.0"
            }))));
            assert_eq!(model.version.as_deref(), Some("1.2.0"));
            assert_eq!(model.ready, Some(false));
            assert_eq!(model.next_action.as_deref(), Some("run verify"));
            assert_eq!(model.rows.len(), 1);
            assert!(!model.rows[0].ready);
            assert_eq!(
                model.rows[0].next_action.as_deref(),
                Some("point me at your download folder")
            );
            assert_eq!(model.action.action.as_deref(), Some("verify"));
            assert_eq!(model.action.phase, "hashing");
            assert_eq!(model.action.done, 12);
            assert_eq!(model.action.total, 340);
            assert_eq!(model.mcp_url.as_deref(), Some("http://127.0.0.1:8420/mcp"));
            assert!(model.status_error.is_none());
        }

        /// The config payload drives the displays + form seeding: corpus
        /// "(unset)" when empty, families joined or "(all)", MCP bind:port,
        /// key set-ness without the value.
        #[test]
        fn config_payload_drives_displays_and_form_seeding() {
            let mut model = GuiModel::default();
            model.apply(Update::Config(Ok(json!({
                "corpus_path": "",
                "families": [],
                "model": {"base_url": "http://127.0.0.1:11434/v1", "model": "m", "api_key": ""},
                "mcp": {"bind": "100.69.81.92", "port": 8421}
            }))));
            let displays = model.displays.clone().expect("displays");
            assert_eq!(displays.corpus_path, "(unset)");
            assert_eq!(displays.families, "(all)");
            assert_eq!(displays.mcp, "100.69.81.92:8421");
            assert_eq!(model.form.base_url, "http://127.0.0.1:11434/v1");
            assert_eq!(model.form.model, "m");
            assert!(!model.form.api_key_set);
            assert!(model.form.api_key.is_empty());

            // Families present → joined; corpus present → verbatim.
            model.apply(Update::Config(Ok(json!({
                "corpus_path": "/srv/vault",
                "families": ["Fam A", "Fam B"],
                "model": {"base_url": "", "model": "", "api_key": crate::config::PUT_PRESERVE},
                "mcp": {"bind": "127.0.0.1", "port": 8420}
            }))));
            let displays = model.displays.clone().expect("displays");
            assert_eq!(displays.corpus_path, "/srv/vault");
            assert_eq!(displays.families, "Fam A, Fam B");
            assert!(model.form.api_key_set, "sentinel = set-ness, never value");
        }

        /// Error updates surface as messages/status_error — never panics.
        #[test]
        fn error_updates_surface_as_messages() {
            let mut model = GuiModel::default();
            model.apply(Update::Status(Err("daemon not running".to_string())));
            assert_eq!(model.status_error.as_deref(), Some("daemon not running"));
            model.apply(Update::Config(Err("boom".to_string())));
            assert!(model
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("config fetch failed"));
            model.apply(Update::Saved(Err("nope".to_string())));
            assert!(model
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("save failed"));
            model.apply(Update::Saved(Ok(json!({"saved": true}))));
            assert_eq!(model.message.as_deref(), Some("saved"));
        }

        /// The worker's channel machinery: a status lands without any
        /// command (the timeout IS the poll), and a save round-trips
        /// through the same channel the live GUI uses.
        #[test]
        fn worker_round_trips_status_and_save_over_its_channel() {
            let root = tempdir("worker");
            let data_dir = root.join("data");
            fs::create_dir_all(&data_dir).expect("data dir");
            let config = crate::config::Config {
                corpus_path: "/c6/worker".to_string(),
                ..Default::default()
            };
            let (base, _runtime) = spawn_daemon(config, data_dir.clone());
            let addr = base.strip_prefix("http://").expect("http base");

            let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
            let (upd_tx, upd_rx) = mpsc::channel::<Update>();
            let worker_addr = addr.to_string();
            let handle = std::thread::spawn(move || worker(worker_addr, cmd_rx, upd_tx));

            // No command sent: the first poll timeout IS a status fetch
            // (the rows array is the readiness box's data).
            let status = upd_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("poll status");
            match status {
                Update::Status(Ok(value)) => {
                    assert!(value["rows"].is_array(), "a real status payload: {value}");
                }
                other => panic!("expected a polled status, got {other:?}"),
            }

            // A save round-trips: Saved(Ok) + the reloaded config follow.
            let body = json!({
                "corpus_path": "/c6/worker-renamed",
                "management": "tui",
                "families": [],
                "search_mode": "fts5",
                "model": {"base_url": "", "model": "", "api_key": ""},
                "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": ""}
            });
            let _ = cmd_tx.send(Command::SaveConfig { body });
            let mut saw_saved = false;
            let mut saw_reload = false;
            for _ in 0..8 {
                match upd_rx
                    .recv_timeout(Duration::from_secs(10))
                    .expect("update")
                {
                    Update::Saved(Ok(_)) => saw_saved = true,
                    Update::Config(Ok(value)) if value["corpus_path"] == "/c6/worker-renamed" => {
                        saw_reload = true
                    }
                    _ => {}
                }
                if saw_saved && saw_reload {
                    break;
                }
            }
            assert!(saw_saved, "the save confirmation arrives");
            assert!(saw_reload, "the reloaded config arrives");

            // The UI going away (window close) disconnects the worker.
            drop(cmd_tx);
            handle.join().expect("worker exits on disconnect");
            let _ = fs::remove_dir_all(&root);
        }

        /// Headless render smoke (card step 4): the whole card content
        /// runs through egui's own test harness — no window, no display
        /// (the Xvfb smoke covers the real window). An empty model and a
        /// fully populated model both render without panics, which is the
        /// headless half of "controls exist and are constructed".
        /// Keyboard reachability itself is egui's built-in behaviour
        /// (Tab cycles focus; Space/Enter activate) — documented in
        /// docs/gui-accessibility.md, not reimplemented here (the card
        /// says do not over-invest).
        #[test]
        fn render_body_runs_headless_without_panics() {
            let (cmd_tx, _cmd_rx) = mpsc::channel::<Command>();

            // Empty model: every section renders its waiting state.
            let mut empty = GuiModel::default();
            eframe::egui::__run_test_ui(|ui| {
                render(&mut empty, &cmd_tx, ui);
            });

            // Populated model: readiness rows, action line, form fields,
            // displays, and both buttons all construct.
            let mut full = GuiModel {
                addr: "127.0.0.1:8420".to_string(),
                docs_url: "http://127.0.0.1:8420/docs".to_string(),
                ..Default::default()
            };
            full.apply(Update::Status(Ok(json!({
                "ready": false,
                "next_action": "run verify",
                "rows": [
                    {"check": "corpus folder", "ready": true, "detail": "/srv/vault", "next_action": null},
                    {"check": "verified", "ready": false, "detail": "never verified", "next_action": "run verify"}
                ],
                "action": {"action": null, "phase": "idle", "done": 0, "total": 0, "message": ""},
                "mcp_url": "http://127.0.0.1:8420/mcp",
                "version": "1.2.0"
            }))));
            full.apply(Update::Config(Ok(json!({
                "corpus_path": "/srv/vault",
                "families": [],
                "model": {"base_url": "http://127.0.0.1:11434/v1", "model": "m", "api_key": ""},
                "mcp": {"bind": "127.0.0.1", "port": 8420}
            }))));
            eframe::egui::__run_test_ui(|ui| {
                render(&mut full, &cmd_tx, ui);
            });
        }

        /// Daemon down → the card's unreachable wording (single-sourced
        /// from C4 via cli::unreachable_message).
        #[test]
        fn daemon_down_uses_the_cards_wording() {
            let port = {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
                listener.local_addr().expect("addr").port()
            };
            let addr = format!("127.0.0.1:{port}");
            let agent = agent();
            let error = get_json(&agent, &addr, "/api/config").unwrap_err();
            assert_eq!(error, cli::unreachable_message(&addr));
            assert!(error.contains("daemon not running"));
        }

        /// The daemon's validation text surfaces verbatim (a bad PUT never
        /// fails silently or generically).
        #[test]
        fn daemon_validation_text_surfaces_verbatim() {
            let root = tempdir("badput");
            let data_dir = root.join("data");
            fs::create_dir_all(&data_dir).expect("data dir");
            let (base, _runtime) = spawn_daemon(crate::config::Config::default(), data_dir.clone());
            let addr = base.strip_prefix("http://").expect("http base");
            let agent = agent();

            let body = json!({
                "corpus_path": "relative/path",
                "management": "tui",
                "families": [],
                "search_mode": "fts5",
                "model": {"base_url": "", "model": "", "api_key": ""},
                "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": ""}
            });
            let error = put_config(&agent, addr, &body).unwrap_err();
            assert!(error.contains("daemon answered HTTP 400"), "{error}");
            assert!(
                error.contains("corpus_path must be an absolute path"),
                "{error}"
            );
            let _ = fs::remove_dir_all(&root);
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

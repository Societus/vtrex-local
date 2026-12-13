//! GUI management surface — card C6 (M3), spec §1/§4/§7a/§7b/§14.
//!
//! `vtrex gui` — the egui/eframe management surface, compiled ONLY behind
//! the default-off `gui` cargo feature (spec §4: "Those deps sit behind a
//! default-off cargo feature `gui`"). Two worlds, one subcommand:
//!
//! - **with `gui`**: a native egui window — the readiness box (§7a), the
//!   model-endpoint form (§7b), the corpus/MCP/families displays, and an
//!   "open docs" button that hands the docs URL to the system browser via
//!   the `open` crate (spec §2 non-goals: no webview of any kind).
//! - **without `gui`** (the default, headless-first-class build): the
//!   subcommand prints "built without gui feature" and exits nonzero; the
//!   default tree links no eframe/winit/glow at all (card constraint 7).
//!
//! Single source of truth (card step 3, same rule as C4/C5): every
//! displayed value comes from the daemon's control API (`/api/*`) and
//! every write goes through `PUT /api/config` — the GUI is a thin client
//! and never touches state directly. A worker thread owns all HTTP (the
//! egui repaint loop never blocks on a socket), mirroring C5's TUI.
//!
//! Credentials (card constraint 11, spec §12): the API key field is a
//! password input; `model.api_key` arrives from `GET /api/config` already
//! masked with the `<redacted>` sentinel and is never displayed; the real
//! key travels only in the PUT body that the daemon persists at mode
//! 0600. Nothing secret is logged or rendered as a value.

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
    run(&addr)
}

/// The headless world's contract (card step 1): "built without gui
/// feature" + nonzero exit. No eframe code path exists here to reach.
#[cfg(not(feature = "gui"))]
pub fn command(_args: &[String]) -> ExitCode {
    eprintln!("vtrex gui: built without gui feature (rebuild with --features gui)");
    ExitCode::FAILURE
}

// ---------------------------------------------------------------------------
// gui feature: the eframe window
// ---------------------------------------------------------------------------

/// Open the native window and block until it closes. Step 2 replaces the
/// app body with the card's content; the worker-thread HTTP ownership
/// (card step 3's "never block the repaint loop") lands with it.
#[cfg(feature = "gui")]
fn run(addr: &str) -> ExitCode {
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
        Box::new(|_cc| Ok(Box::new(PlaceholderApp::new(addr)) as Box<dyn eframe::App>)),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("vtrex gui: window failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Step 1's proof that the feature-gated eframe path compiles, links, and
/// has a window to open. Step 2 replaces it with the card's content.
#[cfg(feature = "gui")]
struct PlaceholderApp {
    addr: String,
}

#[cfg(feature = "gui")]
impl PlaceholderApp {
    fn new(addr: &str) -> Self {
        Self {
            addr: addr.to_string(),
        }
    }
}

#[cfg(feature = "gui")]
impl eframe::App for PlaceholderApp {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        eframe::egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("vtrex — Field Manual Vault");
            ui.label(format!("daemon: http://{}/api/status", self.addr));
        });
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

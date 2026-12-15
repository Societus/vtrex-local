//! `vtrex` — Field Manual Vault: local corpus daemon with an MCP server and
//! CLI/TUI/GUI management surfaces.
//!
//! Spec: ~/.hermes/plans/2026-12-12-fmv-desktop-rust-spec.md (rev 4).
//! Card C0 (M0a) bootstrap: subcommand dispatch only. Card C4 (M2) wired
//! the two CLI surfaces: `status` (cli::status_command — thin client of
//! the daemon's GET /api/status, single source of truth) and `config`
//! (cli::config_command — masked get/set round-trip of config.toml).
//! Card C5 (M3) wired the TUI surface: `tui` (tui::command — ratatui
//! management surface, thin client of the daemon's /api/* control API).
//! Card C6 (M3) wires the GUI surface: `gui` (gui::command — egui/eframe
//! management surface, compiled ONLY behind the default-off `gui` cargo
//! feature per spec §4; without the feature the subcommand prints
//! "built without gui feature" and exits nonzero).
//! The remaining surfaces (verify/extract/build-index/
//! install-service) stay C0 stubs that print "not implemented" and exit
//! 0; real behavior lands in later cards (M1+).

use std::process::ExitCode;

mod catalog;
mod cli;
mod config;
mod control;
mod environment;
mod extract;
#[cfg(test)]
mod fixtures;
mod fts;
mod gui;
mod massguard;
mod mcp_server;
mod mcp_tools;
mod semantic;
mod tui;
mod verify;

// The daemon's bind default lives in `config::McpConfig` (127.0.0.1:8420);
// `VTREX_LISTEN_ADDR` (the C1 contract) overrides it for operators who set
// the env var. When the tailnet-bind card lands, the rmcp `allowed_hosts`
// allowlist must be extended in the same change.

/// The subcommands from the spec §4 table. `serve` is the default when no
/// subcommand is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Serve,
    Tui,
    Gui,
    Status,
    Config,
    Verify,
    Extract,
    BuildIndex,
    InstallService,
}

impl Command {
    /// Map a subcommand name to its variant. Unknown names yield `None`.
    fn parse(name: &str) -> Option<Self> {
        match name {
            "serve" => Some(Self::Serve),
            "tui" => Some(Self::Tui),
            "gui" => Some(Self::Gui),
            "status" => Some(Self::Status),
            "config" => Some(Self::Config),
            "verify" => Some(Self::Verify),
            "extract" => Some(Self::Extract),
            "build-index" => Some(Self::BuildIndex),
            "install-service" => Some(Self::InstallService),
            _ => None,
        }
    }

    /// Canonical subcommand name (stub output, usage text, tests).
    fn name(self) -> &'static str {
        match self {
            Self::Serve => "serve",
            Self::Tui => "tui",
            Self::Gui => "gui",
            Self::Status => "status",
            Self::Config => "config",
            Self::Verify => "verify",
            Self::Extract => "extract",
            Self::BuildIndex => "build-index",
            Self::InstallService => "install-service",
        }
    }
}

const USAGE: &str = concat!(
    "usage: vtrex [serve|tui|gui|status|config|verify|extract|build-index|install-service]\n",
    "  vtrex config get [key] | vtrex config set key value"
);

/// Resolve argv (excluding argv[0]) to a command. With no arguments the
/// default surface is `serve`. Unknown subcommands are an error.
fn resolve(args: &[String]) -> Result<Command, String> {
    match args.first() {
        None => Ok(Command::Serve),
        Some(name) => Command::parse(name).ok_or_else(|| format!("unknown subcommand: {name}")),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match resolve(&args) {
        Ok(Command::Serve) => serve_command(),
        // C4 (step 3): the CLI management surfaces are live — `status`
        // renders the daemon's GET /api/status payload, `config`
        // round-trips config.toml. The rest of the table stays C0 stubs
        // until their cards land.
        Ok(Command::Status) => cli::status_command(&args[1..]),
        Ok(Command::Config) => cli::config_command(&args[1..]),
        // C5 (M3): the ratatui TUI surface is live — `vtrex tui` is a
        // thin client of the daemon's /api/* control API (readiness
        // panel, config summary + edit view, action triggers with
        // progress lines, connect info).
        Ok(Command::Tui) => tui::command(&args[1..]),
        // C6 (M3): the egui/eframe GUI surface, behind the default-off
        // `gui` feature (spec §4). Without the feature the subcommand
        // prints "built without gui feature" + exits nonzero; with it,
        // the native window opens as a thin client of the daemon's
        // /api/* control API.
        Ok(Command::Gui) => gui::command(&args[1..]),
        Ok(command) => {
            // C0 stub: every other non-serve surface prints "not implemented" and exits 0.
            println!("vtrex {}: not implemented", command.name());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("vtrex: {message}");
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// `serve`: config from the data dir (C2 step 1), then the stateless
/// streamable-HTTP MCP server + `/healthz` on the resolved bind. The C2
/// control API mounts onto the same router in step 6. `VTREX_LISTEN_ADDR`
/// (the C1 contract) overrides the configured bind for operators who set it.
fn serve_command() -> ExitCode {
    let config = match config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("vtrex: config load failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let addr = std::env::var("VTREX_LISTEN_ADDR").unwrap_or_else(|_| config.listen_addr());
    let data_dir = match config::data_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("vtrex: data dir resolution failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let state = control::AppState::new(config, data_dir, addr.clone());
    // Spec §11: the catalog loads into RAM at startup. A failed load is a
    // loud warning, not a serve failure — /api/status reports the truth.
    state.load_catalog_startup();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("vtrex: failed to build tokio runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(async move {
        let listener = match tokio::net::TcpListener::bind(&addr).await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("vtrex: could not bind {addr}: {error}");
                return ExitCode::FAILURE;
            }
        };
        println!(
            "vtrex: serving MCP at http://{addr}/mcp (stateless streamable-HTTP; no Mcp-Session-Id) + /healthz + /docs + /api/* control API"
        );
        // C7 (spec §3/§8): the docs URL printed at startup so every
        // surface's "open docs" action has one obvious origin.
        println!("vtrex: docs at http://{addr}/docs");
        match axum::serve(listener, control::app(state)).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("vtrex: serve failed: {error}");
                ExitCode::FAILURE
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_known_subcommand() {
        let expected = [
            ("serve", Command::Serve),
            ("tui", Command::Tui),
            ("gui", Command::Gui),
            ("status", Command::Status),
            ("config", Command::Config),
            ("verify", Command::Verify),
            ("extract", Command::Extract),
            ("build-index", Command::BuildIndex),
            ("install-service", Command::InstallService),
        ];
        for (name, command) in expected {
            assert_eq!(Command::parse(name), Some(command), "{name}");
            assert_eq!(command.name(), name, "name round-trip");
        }
    }

    #[test]
    fn unknown_subcommands_are_rejected() {
        assert_eq!(Command::parse("frobnicate"), None);
        assert_eq!(Command::parse(""), None);
        assert_eq!(Command::parse("Serve"), None); // case-sensitive
    }

    #[test]
    fn no_arguments_defaults_to_serve() {
        assert_eq!(resolve(&[]), Ok(Command::Serve));
    }

    #[test]
    fn resolve_passes_through_known_and_rejects_unknown() {
        let args = vec!["build-index".to_string()];
        assert_eq!(resolve(&args), Ok(Command::BuildIndex));
        let args = vec!["nope".to_string()];
        assert!(resolve(&args).is_err());
    }
}

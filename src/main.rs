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

use axum::response::IntoResponse;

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
#[cfg(unix)]
mod stop;
mod tui;
mod verify;

// The daemon's bind default lives in `config::McpConfig` (127.0.0.1:8420);
// `VTREX_LISTEN_ADDR` (the C1 contract) overrides it for operators who set
// the env var. The remote-bind card (2026-12-15) extended the rmcp
// `allowed_hosts` allowlist with configured extras (step 2), enforced
// `mcp.auth_token` (step 3), added the fail-fast pairing gate below
// (step 4), and the serve pid file + `vtrex stop` (step 5, src/stop.rs).

/// The subcommands from the spec §4 table. `serve` is the default when no
/// subcommand is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Serve,
    Tui,
    Gui,
    Status,
    Config,
    Stop,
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
            "stop" => Some(Self::Stop),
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
            Self::Stop => "stop",
            Self::Verify => "verify",
            Self::Extract => "extract",
            Self::BuildIndex => "build-index",
            Self::InstallService => "install-service",
        }
    }
}

const USAGE: &str = concat!(
    "usage: vtrex [serve|tui|gui|status|config|stop|verify|extract|build-index|install-service]\n",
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
        // Remote-bind card step 5: `vtrex stop` — read the serve pid
        // file, verify the pid is a live vtrex, SIGTERM, clean up. The
        // flow lives in src/stop.rs (unix-only: /proc + kill(2)).
        #[cfg(unix)]
        Ok(Command::Stop) => stop::stop_command(&args[1..]),
        // Same subcommand on a non-unix build: no /proc, no kill(2) —
        // say so honestly instead of stubbing with a success exit.
        #[cfg(not(unix))]
        Ok(Command::Stop) => {
            eprintln!(
                "vtrex stop is unix-only — stop the daemon with this platform's service manager"
            );
            ExitCode::FAILURE
        }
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

/// Constant-time string equality (remote-bind card step 3): XOR-fold over
/// the byte pairs — the comparison time depends only on the shared length
/// (a length mismatch short-circuits, the standard accepted disclosure),
/// never on where a content difference sits. Hand-rolled on purpose: no
/// new crate dependency for one fold.
fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .fold(0u8, |diff, (x, y)| diff | (x ^ y))
        == 0
}

/// The Authorization header form the daemon requires: exactly
/// `Bearer <token>` (exact scheme spelling, single space), compared
/// constant-time.
fn bearer_matches(header_value: &str, token: &str) -> bool {
    match header_value.strip_prefix("Bearer ") {
        Some(candidate) => constant_time_eq(candidate, token),
        None => false,
    }
}

/// The bearer-auth layer (remote-bind card step 3): when `mcp.auth_token`
/// is non-empty, `/mcp` and `/api/*` require `Authorization: Bearer
/// <token>` — a missing or wrong header gets `401 unauthorized`.
/// `/healthz` (and the information-light `/docs` page) always pass. The
/// layer only ever wraps the router when a token is set, so an empty
/// token is byte-identical to today's behavior; authorized requests pass
/// through untouched (the parity fixture is byte-frozen).
fn apply_bearer_auth(app: axum::Router, token: &str) -> axum::Router {
    let token = token.to_string();
    app.layer(axum::middleware::from_fn(
        move |req: axum::extract::Request, next: axum::middleware::Next| {
            let token = token.clone();
            async move {
                let path = req.uri().path();
                let protected = path == "/mcp" || path.starts_with("/api/");
                if !protected {
                    return next.run(req).await;
                }
                let authorized = req
                    .headers()
                    .get(axum::http::header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| bearer_matches(value, &token));
                if authorized {
                    next.run(req).await
                } else {
                    (axum::http::StatusCode::UNAUTHORIZED, "unauthorized").into_response()
                }
            }
        },
    ))
}

/// Fail-fast pairing (remote-bind card step 4, before binding): a
/// non-loopback bind without `mcp.auth_token` is an unauthenticated
/// control plane on that network segment — refuse to start. The host part
/// of the resolved addr must parse as an `IpAddr`; anything that does not
/// parse is treated as NON-loopback (fail closed).
fn pairing_gate(addr: &str, auth_token: &str) -> Result<(), String> {
    let host = match addr.rsplit_once(':') {
        Some((host, _port)) => host,
        None => addr,
    };
    // Socket-address IP literals are bracketed ("[::1]:8420"); the host
    // part inside the brackets is what parses.
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let loopback = host
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false);
    if !loopback && auth_token.is_empty() {
        return Err(format!(
            "vtrex: refusing to serve on {addr} without mcp.auth_token — \
             run: vtrex config set mcp.auth_token <secret>"
        ));
    }
    Ok(())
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
    // Remote-bind card step 4: fail fast BEFORE anything listens — a
    // non-loopback bind without a token is an unauthenticated control
    // plane on that segment. One actionable line, nonzero exit, no
    // partial listen.
    if let Err(message) = pairing_gate(&addr, &config.mcp.auth_token) {
        eprintln!("{message}");
        return ExitCode::FAILURE;
    }
    // Remote-bind card step 3: the token is cloned before `config` moves
    // into the shared state; a non-empty token wraps the router in the
    // bearer layer below.
    let auth_token = config.mcp.auth_token.clone();
    let data_dir = match config::data_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("vtrex: data dir resolution failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    // Remote-bind card step 5: the pid file path needs the data dir after
    // `AppState::new` consumes its clone (unix-only, like `vtrex stop`).
    #[cfg(unix)]
    let pid_path = stop::pid_file_path(&data_dir);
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
        // Remote-bind card step 5: the pid file lands AFTER a successful
        // bind (never for a failed one) and carries this process's pid.
        // A write failure is a loud warning, not a serve failure — the
        // daemon works, `vtrex stop` will report the missing file.
        #[cfg(unix)]
        if let Err(error) = stop::write_pid_file(&pid_path, std::process::id()) {
            eprintln!(
                "vtrex: could not write pid file {}: {error} — `vtrex stop` will not work",
                pid_path.display()
            );
        }
        // Remote-bind card step 3: `Authorization: Bearer <token>` on /mcp
        // and /api/* when mcp.auth_token is set; /healthz stays open. An
        // empty token means no layer — behavior identical to before.
        let app = if auth_token.is_empty() {
            control::app(state)
        } else {
            apply_bearer_auth(control::app(state), &auth_token)
        };
        match axum::serve(listener, app).await {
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
            ("stop", Command::Stop),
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

    // ------------------------------------------------------------------
    // Remote-bind card step 3: bearer auth over the live HTTP surface.
    // Same hand-rolled-client pattern as control::tests — no HTTP client
    // crate; fixture strings only (never a real secret).
    // ------------------------------------------------------------------

    const FIXTURE_TOKEN: &str = "fixture-bearer-token";

    const MCP_INIT_BODY: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"vtrex-bind-gate","version":"0.0.0"}}}"#;

    #[test]
    fn constant_time_eq_behavior() {
        assert!(super::constant_time_eq("same", "same"));
        assert!(!super::constant_time_eq("same", "sane"));
        assert!(!super::constant_time_eq("short", "shorter"));
        assert!(!super::constant_time_eq("", "x"));
        assert!(super::constant_time_eq("", ""));
    }

    #[test]
    fn bearer_matches_requires_the_exact_bearer_form() {
        assert!(super::bearer_matches("Bearer tok", "tok"));
        assert!(
            !super::bearer_matches("bearer tok", "tok"),
            "exact scheme spelling required"
        );
        assert!(!super::bearer_matches("Bearer  tok", "tok"), "single space");
        assert!(!super::bearer_matches("Bearer tok extra", "tok"));
        assert!(!super::bearer_matches("tok", "tok"), "scheme required");
        assert!(!super::bearer_matches("Bearer", "tok"));
        assert!(!super::bearer_matches("", "tok"));
    }

    /// Hand-rolled HTTP/1.1 client with an optional Authorization bearer
    /// header + JSON body. Returns (status, body).
    fn http_auth(
        method: &str,
        base: &str,
        path: &str,
        bearer_token: Option<&str>,
        body: Option<&str>,
    ) -> (u16, String) {
        use std::io::{Read, Write};
        let addr = base.strip_prefix("http://").expect("http base");
        let mut stream = std::net::TcpStream::connect(addr).expect("connect");
        let mut request =
            format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
        request.push_str("Accept: application/json, text/event-stream\r\n");
        if let Some(token) = bearer_token {
            request.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        if let Some(body) = body {
            request.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ));
        } else {
            request.push_str("\r\n");
        }
        stream.write_all(request.as_bytes()).expect("write request");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).expect("read response");
        let text = String::from_utf8_lossy(&response).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        (status, body.to_string())
    }

    /// The full app (plus the bearer layer when a token is set) on an
    /// ephemeral loopback port. Returns (base_url, runtime, data_dir) —
    /// keep the runtime alive, clean the dir at test end.
    fn spawn_authed_server(
        auth_token: &str,
    ) -> (String, tokio::runtime::Runtime, std::path::PathBuf) {
        let data_dir = std::env::temp_dir().join(format!(
            "vtrex-bind-step3-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&data_dir);
        std::fs::create_dir_all(&data_dir).expect("data dir");
        let config = config::Config {
            mcp: config::McpConfig {
                auth_token: auth_token.to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        let state = control::AppState::new(config, data_dir.clone(), "127.0.0.1:9".to_string());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let app = if auth_token.is_empty() {
            control::app(state)
        } else {
            apply_bearer_auth(control::app(state), auth_token)
        };
        let base = rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind");
            let port = listener.local_addr().expect("addr").port();
            tokio::spawn(async move {
                axum::serve(listener, app).await.ok();
            });
            format!("http://127.0.0.1:{port}")
        });
        (base, rt, data_dir)
    }

    #[test]
    fn bearer_gate_401_on_missing_header() {
        let (base, _rt, dir) = spawn_authed_server(FIXTURE_TOKEN);
        let (status, body) = http_auth("GET", &base, "/api/status", None, None);
        assert_eq!(status, 401);
        assert_eq!(body, "unauthorized");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bearer_gate_401_on_wrong_token() {
        let (base, _rt, dir) = spawn_authed_server(FIXTURE_TOKEN);
        let (status, body) = http_auth("GET", &base, "/api/status", Some("wrong-token"), None);
        assert_eq!(status, 401);
        assert_eq!(body, "unauthorized");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bearer_gate_200_with_right_token_on_api_and_mcp() {
        let (base, _rt, dir) = spawn_authed_server(FIXTURE_TOKEN);
        let (status, _body) = http_auth("GET", &base, "/api/status", Some(FIXTURE_TOKEN), None);
        assert_eq!(status, 200);
        // MCP initialize with the bearer set: the layer must not alter the
        // response for authorized requests (parity fixture is byte-frozen).
        let (mcp_status, mcp_body) = http_auth(
            "POST",
            &base,
            "/mcp",
            Some(FIXTURE_TOKEN),
            Some(MCP_INIT_BODY),
        );
        assert_eq!(
            mcp_status, 200,
            "initialize with the right token: {mcp_body}"
        );
        assert!(
            mcp_body.contains("vtrex-local"),
            "initialize must reach the MCP server: {mcp_body}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn healthz_stays_open_regardless_of_token() {
        let (base, _rt, dir) = spawn_authed_server(FIXTURE_TOKEN);
        let (status, body) = http_auth("GET", &base, "/healthz", None, None);
        assert_eq!(status, 200, "healthz with no header: {body}");
        let (status, _) = http_auth("GET", &base, "/healthz", Some("wrong-token"), None);
        assert_eq!(status, 200, "healthz with a wrong header");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_token_passes_through_everywhere() {
        let (base, _rt, dir) = spawn_authed_server("");
        let (status, body) = http_auth("GET", &base, "/api/status", None, None);
        assert_eq!(status, 200, "no layer when mcp.auth_token is empty: {body}");
        let (mcp_status, mcp_body) = http_auth("POST", &base, "/mcp", None, Some(MCP_INIT_BODY));
        assert_eq!(mcp_status, 200, "bare /mcp still answers: {mcp_body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ------------------------------------------------------------------
    // Remote-bind card step 4: fail-fast pairing gate (pure function).
    // ------------------------------------------------------------------

    #[test]
    fn pairing_gate_allows_loopback_bind_with_empty_token() {
        assert!(super::pairing_gate("127.0.0.1:8420", "").is_ok());
        assert!(super::pairing_gate("[::1]:18420", "").is_ok());
        assert!(
            super::pairing_gate("127.0.0.1", "").is_ok(),
            "no port: bare host"
        );
    }

    #[test]
    fn pairing_gate_refuses_non_loopback_bind_without_token() {
        let error = super::pairing_gate("100.69.81.92:9420", "")
            .expect_err("non-loopback + empty token must refuse to serve");
        assert_eq!(
            error,
            "vtrex: refusing to serve on 100.69.81.92:9420 without mcp.auth_token — run: vtrex config set mcp.auth_token <secret>"
        );
        // 0.0.0.0 (unspecified) is not loopback — every interface.
        assert!(super::pairing_gate("0.0.0.0:8420", "").is_err());
    }

    #[test]
    fn pairing_gate_allows_non_loopback_bind_with_token() {
        assert!(super::pairing_gate("100.69.81.92:9420", "fixture-token").is_ok());
        assert!(super::pairing_gate("0.0.0.0:8420", "fixture-token").is_ok());
    }

    #[test]
    fn pairing_gate_fails_closed_on_unparseable_host() {
        // A hostname is not an IP literal: treated non-loopback (fail
        // closed), per the card.
        assert!(super::pairing_gate("daemon.tailnet.ts.net:8420", "").is_err());
        assert!(super::pairing_gate("localhost:8420", "").is_err());
    }
}

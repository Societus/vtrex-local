//! Control API — card C2 step 6.
//!
//! The daemon's HTTP control surface (spec §7a readiness rows, §4 API
//! table) merged onto C1's stateless MCP routes:
//!
//! - `GET /healthz` — C1's base payload with a live corpus line.
//! - `GET /docs` — the internal docs page (spec §4 route table, §8):
//!   static HTML embedded at build time; the daemon never writes it.
//! - `GET /api/status` — readiness rows + next action + action progress.
//! - `GET /api/config` — the config with secrets masked (`<redacted>`).
//! - `PUT /api/config` — full config object; validates, persists at mode
//!   0600, updates in-memory state. The mask sentinel `PUT_PRESERVE`
//!   preserves a stored secret when echoed back.
//!
//!   **Replace semantics (QA finding F-02 — the contract, stated
//!   plainly):** the body IS the new config. Unspecified fields reset to
//!   their struct defaults (`#[serde(default)]` on `config::Config` and
//!   its nested structs); they do not keep their current values. A
//!   partial body like `{"families": ["Fam A"]}` resets `corpus_path` to
//!   "" and `mcp.port` to 8420. Secrets survive only via the `<redacted>`
//!   sentinel echo: a masked-GET → edit → full-PUT cycle preserves them;
//!   a body that omits a secret field wipes it. Every shipped surface
//!   writes whole configs — the TUI and GUI PUT the complete masked
//!   config after edits, and the CLI loads the whole struct, mutates one
//!   key, and saves the whole struct back (it never writes a partial
//!   config) — so no shipped flow hits the reset. A hand-rolled client
//!   must send the complete object.
//! - `GET /api/connect` — MCP URL + per-client snippets (spec §4 route
//!   table, §7c; QA finding F-01 — the route the card chain dropped):
//!   the live streamable-HTTP URL (the same config SSOT `GET /api/status`
//!   serves) plus copy-paste guidance per client — Hermes one-liner,
//!   Claude connector, ChatGPT developer mode, Grok, generic
//!   streamable-HTTP client. Credential-free by construction: the route
//!   never reads or ships `model.api_key` / `mcp.auth_token`.
//! - `POST /api/verify` / `/api/extract` / `/api/build-index` — start an
//!   action (202) or 409 when one is already running; progress is polled
//!   via `GET /api/status` (`action.phase/done/total/message`).
//!
//! Security posture (spec §7b / §12): the model API key and the MCP
//! auth token never appear in any response, log line, or error message —
//! only the `<redacted>` sentinel. Actions are single-flight: the daemon
//! is a single-writer box; a second concurrent action is rejected, not
//! queued.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::{catalog, config, environment, extract, fts, mcp_server, verify};

/// Cap on ids listed in API surfaces (status detail, verify summary).
const ID_CAP: usize = 50;

/// The informational row that never gates v1 readiness (semantic search
/// ships in v1.2 — rev-4 Q3).
const SEMANTIC_CHECK: &str = "semantic (v1.2)";

/// One readiness row (spec §7a spine).
#[derive(Clone, serde::Serialize)]
pub struct ReadinessRow {
    pub check: &'static str,
    pub ready: bool,
    pub detail: String,
    pub next_action: Option<String>,
}

/// Progress of the current (or last) action — polled via `GET /api/status`.
#[derive(Clone, serde::Serialize)]
pub struct ActionProgress {
    pub action: Option<String>,
    pub phase: String,
    pub done: usize,
    pub total: usize,
    pub message: String,
    pub started_ms: Option<u64>,
    pub finished_ms: Option<u64>,
}

impl Default for ActionProgress {
    fn default() -> Self {
        Self {
            action: None,
            phase: "idle".to_string(),
            done: 0,
            total: 0,
            message: "no action run yet".to_string(),
            started_ms: None,
            finished_ms: None,
        }
    }
}

/// The stored result of the last verify run (feeds the verified row).
#[derive(Clone, serde::Serialize)]
pub struct VerifySummary {
    pub ready: bool,
    pub checked: usize,
    pub matched: usize,
    pub mismatched_total: usize,
    pub mismatched_ids: Vec<String>,
    pub missing_count: usize,
    pub quarantined_count: usize,
    pub catalog_rejected: usize,
    pub finished_ms: u64,
}

#[derive(Default)]
struct ActionState {
    running: bool,
    progress: ActionProgress,
}

/// Shared daemon state. Cheap to clone (one `Arc`).
#[derive(Clone)]
pub struct AppState {
    inner: Arc<AppInner>,
}

struct AppInner {
    config: RwLock<config::Config>,
    config_path: PathBuf,
    data_dir: PathBuf,
    listen_addr: String,
    /// (corpus_path, catalog) of the last successful catalog load.
    catalog: RwLock<Option<(String, Arc<catalog::Catalog>)>>,
    action: Mutex<ActionState>,
    last_verify: Mutex<Option<VerifySummary>>,
}

impl AppState {
    pub fn new(config: config::Config, data_dir: PathBuf, listen_addr: String) -> Self {
        let config_path = data_dir.join("config.toml");
        Self {
            inner: Arc::new(AppInner {
                config: RwLock::new(config),
                config_path,
                data_dir,
                listen_addr,
                catalog: RwLock::new(None),
                action: Mutex::new(ActionState::default()),
                last_verify: Mutex::new(None),
            }),
        }
    }

    pub fn read_config(&self) -> config::Config {
        self.inner
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_progress(&self, phase: &str, message: &str) {
        let mut slot = self.inner.action.lock().unwrap_or_else(|e| e.into_inner());
        slot.progress.phase = phase.to_string();
        slot.progress.message = message.to_string();
    }

    fn set_progress_counts(&self, done: usize, total: usize, message: &str) {
        let mut slot = self.inner.action.lock().unwrap_or_else(|e| e.into_inner());
        slot.progress.done = done;
        slot.progress.total = total;
        slot.progress.message = message.to_string();
    }

    fn progress_snapshot(&self) -> ActionProgress {
        self.inner
            .action
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .progress
            .clone()
    }

    fn catalog_read(
        &self,
    ) -> std::sync::RwLockReadGuard<'_, Option<(String, Arc<catalog::Catalog>)>> {
        self.inner.catalog.read().unwrap_or_else(|e| e.into_inner())
    }

    fn catalog_write(
        &self,
    ) -> std::sync::RwLockWriteGuard<'_, Option<(String, Arc<catalog::Catalog>)>> {
        self.inner
            .catalog
            .write()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The catalog for the configured corpus (loads on first use; a failed
    /// load is the error string, surfaced to the caller).
    pub fn catalog_arc(&self) -> Result<Arc<catalog::Catalog>, String> {
        self.ensure_catalog()
    }

    /// The data dir (the extracted MD tree + fts5 index live under it).
    pub fn data_dir_path(&self) -> &Path {
        &self.inner.data_dir
    }

    /// Startup catalog load (spec §11): logs the outcome; a failure is a
    /// loud warning, not a serve failure — `/api/status` reports the truth.
    pub fn load_catalog_startup(&self) {
        match self.ensure_catalog() {
            Ok(cat) => println!(
                "vtrex: catalog loaded — {} pubs from {}",
                cat.pubs.len(),
                self.read_config().corpus_path
            ),
            Err(error) => eprintln!(
                "vtrex: catalog not loaded: {error} — run POST /api/verify once a corpus is configured"
            ),
        }
    }

    /// The catalog for the currently configured corpus, (re)loading it
    /// when the corpus path changed since the last load.
    fn ensure_catalog(&self) -> Result<Arc<catalog::Catalog>, String> {
        let corpus_path = self.read_config().corpus_path;
        if corpus_path.is_empty() {
            return Err("no corpus path configured — point me at your download folder".to_string());
        }
        if let Some((cached, cat)) = &*self.catalog_read() {
            if *cached == corpus_path {
                return Ok(cat.clone());
            }
        }
        let loaded = catalog::load(Path::new(&corpus_path))
            .map_err(|e| format!("catalog load failed: {e}"))?;
        // Malformed rows are rejected loudly (spec: never silently skip).
        if loaded.report.pubs_rejected > 0 {
            eprintln!(
                "vtrex: catalog loaded with {} rejected pub rows — see /api/status",
                loaded.report.pubs_rejected
            );
        }
        let cat = Arc::new(loaded);
        *self.catalog_write() = Some((corpus_path, cat.clone()));
        Ok(cat)
    }
}

/// The docs page (spec §4 route table, §8): static HTML embedded at build
/// time. The source of truth is docs/vtrex-docs.md (the copy that passes
/// burstiness_check.py); docs/vtrex-docs.html is generated from it by
/// .chain/c7-md2html.py, whose text-equivalence check fails loudly on any
/// drift. The daemon never writes this page, and it carries zero corpus
/// data.
const DOCS_HTML: &str = include_str!("../docs/vtrex-docs.html");

/// The whole HTTP app: control API + live healthz + C1's `/mcp` routes
/// (C3: the MCP routes share this state so tools/call reaches the catalog
/// and the extracted MD tree).
pub fn app(state: AppState) -> Router {
    let mcp_routes = mcp_server::routes(state.clone());
    Router::new()
        .route("/healthz", get(healthz))
        .route("/docs", get(docs_page))
        .route("/api/status", get(status))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/connect", get(connect))
        .route("/api/verify", post(start_verify))
        .route("/api/extract", post(start_extract))
        .route("/api/build-index", post(start_build_index))
        .route("/api/build-embeddings", post(start_build_embeddings))
        .with_state(state)
        .merge(mcp_routes)
}

/// GET /docs — the internal docs page as text/html (spec §8). Static
/// content: the daemon remains the only writer of state.
async fn docs_page() -> axum::response::Html<&'static str> {
    axum::response::Html(DOCS_HTML)
}

/// C1's base health payload with a live corpus line (C1's static string
/// stays the base; the function-level unit test in mcp_server is untouched).
async fn healthz(State(state): State<AppState>) -> Json<serde_json::Value> {
    let mut payload = mcp_server::health_payload();
    let cfg = state.read_config();
    let corpus = if cfg.corpus_path.is_empty() {
        "not loaded — no corpus path configured".to_string()
    } else if let Some((path, cat)) = &*state.catalog_read() {
        format!("{} pubs loaded from {path}", cat.pubs.len())
    } else {
        format!("not loaded — {} (run POST /api/verify)", cfg.corpus_path)
    };
    payload["corpus"] = json!(corpus);
    Json(payload)
}

/// Readiness rows + next action + current action progress.
async fn status(State(state): State<AppState>) -> Json<serde_json::Value> {
    let rows = readiness_rows(&state);
    let gating: Vec<&ReadinessRow> = rows.iter().filter(|r| r.check != SEMANTIC_CHECK).collect();
    let ready = gating.iter().all(|r| r.ready);
    let next_action = gating
        .iter()
        .find(|r| !r.ready)
        .and_then(|r| r.next_action.clone());
    Json(json!({
        "ready": ready,
        "next_action": next_action,
        "rows": rows,
        "action": state.progress_snapshot(),
        "environment": environment::describe(),
        "mcp_url": format!("http://{}/mcp", state.inner.listen_addr),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

fn readiness_rows(state: &AppState) -> Vec<ReadinessRow> {
    let cfg = state.read_config();
    let data_dir = state.inner.data_dir.clone();
    let mut rows = Vec::with_capacity(6);

    // 1. Corpus folder: configured + index.csv present.
    let corpus_set = !cfg.corpus_path.is_empty();
    let index_csv_ok = corpus_set && Path::new(&cfg.corpus_path).join("index.csv").is_file();
    rows.push(ReadinessRow {
        check: "corpus folder",
        ready: index_csv_ok,
        detail: if !corpus_set {
            "no corpus path configured".to_string()
        } else if index_csv_ok {
            format!("{} (index.csv found)", cfg.corpus_path)
        } else {
            format!("{} (no index.csv there)", cfg.corpus_path)
        },
        next_action: if index_csv_ok {
            None
        } else {
            Some("point me at your download folder".to_string())
        },
    });

    // 2. Verified: sha256 match + zero malformed rows.
    let last = state
        .inner
        .last_verify
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let (verified_ready, detail, next_action) = match last {
        None => (
            false,
            "never verified — run POST /api/verify".to_string(),
            Some("run verify".to_string()),
        ),
        Some(summary) => {
            let mut detail = format!("{}/{} md files matched", summary.matched, summary.checked);
            if summary.mismatched_total > 0 {
                let listed: Vec<&str> = summary
                    .mismatched_ids
                    .iter()
                    .take(ID_CAP)
                    .map(String::as_str)
                    .collect();
                detail.push_str(&format!(
                    ", {} mismatched (ids: {}{})",
                    summary.mismatched_total,
                    listed.join(", "),
                    if summary.mismatched_total > listed.len() {
                        ", …"
                    } else {
                        ""
                    }
                ));
            }
            if summary.missing_count > 0 {
                detail.push_str(&format!(", {} missing", summary.missing_count));
            }
            if summary.quarantined_count > 0 {
                detail.push_str(&format!(", {} quarantined", summary.quarantined_count));
            }
            if summary.catalog_rejected > 0 {
                detail.push_str(&format!(
                    ", {} malformed rows rejected",
                    summary.catalog_rejected
                ));
            }
            let ready = summary.ready;
            (
                ready,
                detail,
                if ready {
                    None
                } else {
                    Some("re-download the flagged files, then run verify".to_string())
                },
            )
        }
    };
    rows.push(ReadinessRow {
        check: "verified",
        ready: verified_ready,
        detail,
        next_action,
    });

    // 3. Extracted: MD tree present.
    let md_dir = data_dir.join("md");
    let extracted = fs::read_dir(&md_dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    rows.push(ReadinessRow {
        check: "extracted",
        ready: extracted,
        detail: if extracted {
            format!("MD tree at {}", md_dir.display())
        } else {
            "no MD tree yet".to_string()
        },
        next_action: if extracted {
            None
        } else {
            Some("run extract".to_string())
        },
    });

    // 4. Keyword index: fts5 db present and non-empty.
    let db = data_dir.join("index").join("fts5.db");
    let (indexed, detail) = if db.is_file() {
        let len = fs::metadata(&db).map(|m| m.len()).unwrap_or(0);
        (len > 0, format!("fts5.db ({} KB)", len / 1024))
    } else {
        (false, "not built".to_string())
    };
    rows.push(ReadinessRow {
        check: "keyword index",
        ready: indexed,
        detail,
        next_action: if indexed {
            None
        } else {
            Some("build index".to_string())
        },
    });

    // 5. Semantic (v1.2) — informational; never gates v1 readiness.
    let model_configured = !cfg.model.base_url.is_empty() && !cfg.model.model.is_empty();
    let counts = crate::semantic::Store::counts_if_exists(&data_dir);
    let (ready, detail, next_action) = if !model_configured {
        (
            false,
            "v1.2 feature — no model endpoint configured; keyword search is the v1 default"
                .to_string(),
            None,
        )
    } else if counts.total == 0 {
        (
            false,
            "model endpoint configured; no chunk vectors built yet".to_string(),
            Some("run POST /api/build-embeddings (TUI key 4)".to_string()),
        )
    } else if counts.embedded < counts.total {
        (
            false,
            format!(
                "{} of {} chunks embedded — the build resumes where it stopped",
                counts.embedded, counts.total
            ),
            Some("re-run POST /api/build-embeddings (TUI key 4) to finish".to_string()),
        )
    } else {
        (
            true,
            format!(
                "{} chunks embedded — semantic search and ask are available",
                counts.embedded
            ),
            None,
        )
    };
    rows.push(ReadinessRow {
        check: SEMANTIC_CHECK,
        ready,
        detail,
        next_action,
    });

    // 6. MCP server: live by definition while we are serving.
    rows.push(ReadinessRow {
        check: "mcp server",
        ready: true,
        detail: format!("listening at http://{}/mcp", state.inner.listen_addr),
        next_action: None,
    });

    rows
}

/// The config with every secret replaced by the mask sentinel.
fn masked_config(cfg: &config::Config) -> serde_json::Value {
    let mut value = serde_json::to_value(cfg).expect("Config must serialize");
    if !cfg.model.api_key.is_empty() {
        value["model"]["api_key"] = json!(config::PUT_PRESERVE);
    }
    if !cfg.mcp.auth_token.is_empty() {
        value["mcp"]["auth_token"] = json!(config::PUT_PRESERVE);
    }
    value
}

async fn get_config(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(masked_config(&state.read_config()))
}

/// PUT /api/config — replace semantics (QA finding F-02, documented in
/// the module docs): the body IS the new config; omitted fields reset to
/// struct defaults; secrets survive only via the `<redacted>` sentinel
/// echo. Every shipped surface writes whole configs — see module docs.
async fn put_config(
    State(state): State<AppState>,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let text = String::from_utf8_lossy(&body).into_owned();
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"saved": false, "errors": [format!("invalid JSON body: {e}")]})),
            )
        }
    };
    let mut incoming: config::Config = match serde_json::from_value(value) {
        Ok(config) => config,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"saved": false, "errors": [format!("config shape error: {e}")]})),
            )
        }
    };
    // Mask sentinel echo → preserve the stored secret.
    {
        let existing = state.read_config();
        if incoming.model.api_key == config::PUT_PRESERVE {
            incoming.model.api_key = existing.model.api_key;
        }
        if incoming.mcp.auth_token == config::PUT_PRESERVE {
            incoming.mcp.auth_token = existing.mcp.auth_token;
        }
    }
    if let Err(issues) = incoming.validate() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"saved": false, "errors": issues})),
        );
    }
    if let Err(e) = config::save_to(&incoming, &state.inner.config_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"saved": false, "errors": [format!("could not save config: {e}")]})),
        );
    }
    *state
        .inner
        .config
        .write()
        .unwrap_or_else(|e| e.into_inner()) = incoming.clone();
    (
        StatusCode::OK,
        Json(json!({"saved": true, "config": masked_config(&incoming)})),
    )
}

/// GET /api/connect — MCP URL + per-client snippets (spec §4 route table,
/// §7c; QA finding F-01). The MCP URL is the same config SSOT
/// `GET /api/status` serves; the snippets mirror the docs page's connect
/// section (docs/vtrex-docs.md, "Connecting your AI"). Credential-free by
/// construction (card constraint 11 / spec §12): the route never reads
/// `model.api_key` or `mcp.auth_token` — the auth line is posture text,
/// never a value.
async fn connect(State(state): State<AppState>) -> Json<serde_json::Value> {
    let url = format!("http://{}/mcp", state.inner.listen_addr);
    Json(json!({
        "mcp_url": url,
        "transport": "stateless streamable-HTTP — POST /mcp (JSON-RPC 2.0; no Mcp-Session-Id)",
        "clients": [
            {
                "name": "hermes",
                "snippet": format!("hermes config set mcp_servers.fmv_local.url {url}"),
            },
            {
                "name": "claude",
                "snippet": format!("Claude connector: add the MCP server URL {url}."),
            },
            {
                "name": "chatgpt",
                "snippet": format!("ChatGPT developer mode: add the MCP server URL {url}."),
            },
            {
                "name": "grok",
                "snippet": format!("Grok: add the MCP server URL {url}."),
            },
            {
                "name": "generic_mcp_client",
                "snippet": format!("Any MCP client that speaks streamable-HTTP: point it at {url}."),
            },
        ],
        "auth": "bearer tokens are implemented and off by default; bind loopback or tailnet, never WAN without TLS (spec §12).",
    }))
}

async fn start_verify(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    start_action(state, "verify")
}

async fn start_extract(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    start_action(state, "extract")
}

async fn start_build_index(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    start_action(state, "build-index")
}

async fn start_build_embeddings(
    State(state): State<AppState>,
) -> (StatusCode, Json<serde_json::Value>) {
    start_action(state, "build-embeddings")
}

/// Single-flight action start: 202 + background run, or 409 when busy.
fn start_action(state: AppState, action: &'static str) -> (StatusCode, Json<serde_json::Value>) {
    {
        let mut slot = state.inner.action.lock().unwrap_or_else(|e| e.into_inner());
        if slot.running {
            let current = slot
                .progress
                .action
                .clone()
                .unwrap_or_else(|| "unknown".to_string());
            return (
                StatusCode::CONFLICT,
                Json(
                    json!({"accepted": false, "error": format!("an action is already running ({current}) — wait for it to finish")}),
                ),
            );
        }
        slot.running = true;
        slot.progress = ActionProgress {
            action: Some(action.to_string()),
            phase: "loading".to_string(),
            done: 0,
            total: 0,
            message: format!("{action}: starting"),
            started_ms: Some(now_ms()),
            finished_ms: None,
        };
    }
    let st = state.clone();
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || run_action(st, action)).await;
        let mut slot = state.inner.action.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(Ok(message)) => {
                slot.progress.phase = "done".to_string();
                slot.progress.message = message;
            }
            Ok(Err(message)) => {
                slot.progress.phase = "failed".to_string();
                slot.progress.message = message;
            }
            Err(join_error) => {
                slot.progress.phase = "failed".to_string();
                slot.progress.message = format!("worker failed: {join_error}");
            }
        }
        slot.progress.finished_ms = Some(now_ms());
        slot.running = false;
    });
    (
        StatusCode::ACCEPTED,
        Json(json!({"accepted": true, "action": action})),
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The action body (blocking; runs on the blocking pool). Returns the
/// summary message on success, or the failure reason (→ phase "failed").
fn run_action(state: AppState, action: &str) -> Result<String, String> {
    // build-embeddings must fail fast on an unconfigured [model] before the
    // shared catalog load — the failure has to name its next action, not the
    // corpus error.
    if action == "build-embeddings" {
        let cfg = state.read_config();
        if cfg.model.base_url.trim().is_empty() || cfg.model.model.is_empty() {
            return Err(
                "semantic is not configured: set [model] base_url and model in config.toml, then re-run"
                    .to_string(),
            );
        }
    }
    state.set_progress("loading", "loading catalog…");
    let catalog = state.ensure_catalog()?;
    let cfg = state.read_config();
    let corpus_root = PathBuf::from(&cfg.corpus_path);
    let families = cfg.families.clone();
    let data_dir = state.inner.data_dir.clone();
    state.set_progress("running", action);

    match action {
        "build-embeddings" => {
            let outcome = crate::semantic::build_embeddings(
                &data_dir,
                &catalog,
                &families,
                &cfg.model,
                |done, total| state.set_progress_counts(done, total, "embedding"),
            )
            .map_err(|e| format!("embeddings failed: {e}"))?;
            let took = if outcome.duration_ms < 60_000 {
                format!("{} ms", outcome.duration_ms)
            } else {
                format!("{:.1} min", outcome.duration_ms as f64 / 60_000.0)
            };
            Ok(format!(
                "embeddings: {} chunks across {} pubs (dims {}, {} embedded now, {} without md, took {took}) — vectors ready for semantic search",
                outcome.chunks,
                outcome.pubs_chunked,
                outcome.dims,
                outcome.embedded_now,
                outcome.missing_md
            ))
        }
        "verify" => {
            let outcome =
                verify::verify_corpus(&corpus_root, &data_dir, &catalog, |done, total| {
                    state.set_progress_counts(done, total, "verifying")
                })
                .map_err(|e| format!("verify failed: {e}"))?;
            let summary = VerifySummary {
                ready: outcome.is_ready() && catalog.report.pubs_rejected == 0,
                checked: outcome.checked,
                matched: outcome.matched,
                mismatched_total: outcome.mismatched.len(),
                mismatched_ids: outcome
                    .mismatched
                    .iter()
                    .take(ID_CAP)
                    .map(|m| m.id.clone())
                    .collect(),
                missing_count: outcome.missing.len(),
                quarantined_count: outcome.quarantined.len(),
                catalog_rejected: catalog.report.pubs_rejected,
                finished_ms: now_ms(),
            };
            *state
                .inner
                .last_verify
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(summary.clone());
            let mut message = format!(
                "verify: {} checked, {} matched — verdict {}",
                outcome.checked,
                outcome.matched,
                if outcome.is_ready() {
                    "ready"
                } else {
                    "not_ready"
                }
            );
            if !outcome.mismatched.is_empty() {
                message.push_str(&format!(
                    ", {} mismatched (quarantined {})",
                    outcome.mismatched.len(),
                    outcome.quarantined.len()
                ));
            }
            if !outcome.missing.is_empty() {
                message.push_str(&format!(", {} missing", outcome.missing.len()));
            }
            if catalog.report.pubs_rejected > 0 {
                message.push_str(&format!(
                    ", {} malformed rows rejected",
                    catalog.report.pubs_rejected
                ));
            }
            Ok(message)
        }
        "extract" => {
            let outcome = extract::extract(
                &corpus_root,
                &data_dir,
                &catalog,
                &families,
                |done, total| state.set_progress_counts(done, total, "extracting"),
            )
            .map_err(|e| format!("extract failed: {e}"))?;
            let message = format!(
                "extract: {} written, {} already present, {} skipped (non-md), {} filtered out",
                outcome.extracted,
                outcome.already_present,
                outcome.skipped_non_md,
                outcome.filtered_out
            );
            if outcome.failed.is_empty() {
                Ok(message)
            } else {
                let ids: Vec<&str> = outcome
                    .failed
                    .iter()
                    .take(ID_CAP)
                    .map(|f| f.id.as_str())
                    .collect();
                Err(format!(
                    "{message}; {} failed (ids: {}{})",
                    outcome.failed.len(),
                    ids.join(", "),
                    if outcome.failed.len() > ids.len() {
                        ", …"
                    } else {
                        ""
                    }
                ))
            }
        }
        "build-index" => {
            let outcome = fts::build(&data_dir, &catalog, &families, |done, total| {
                state.set_progress_counts(done, total, "building index")
            })
            .map_err(|e| format!("build-index failed: {e}"))?;
            let mut message = format!(
                "build-index: {} pubs indexed -> {}",
                outcome.pubs_indexed,
                outcome.db_path.display()
            );
            if !outcome.skipped_missing_md.is_empty() {
                message.push_str(&format!(
                    "; {} skipped (no extracted md — run extract)",
                    outcome.skipped_missing_md.len()
                ));
            }
            Ok(message)
        }
        other => Err(format!("unknown action '{other}'")),
    }
}

#[cfg(test)]
// pub(crate) for cross-module test reuse (C4: cli.rs's status test drives
// the live daemon through these helpers instead of duplicating the
// scaffolding). Test builds only — zero production impact.
pub(crate) mod tests {
    use super::*;

    /// Hand-rolled HTTP/1.1 client (loopback, `Connection: close`) — no
    /// HTTP client crate needed for tests; offline by construction.
    pub(crate) fn http(method: &str, base: &str, path: &str, body: Option<&str>) -> (u16, String) {
        use std::io::{Read, Write};
        let addr = base.strip_prefix("http://").expect("http base");
        let mut stream = std::net::TcpStream::connect(addr).expect("connect");
        let mut request =
            format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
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

    /// Like `http` but also returns the response head (for content-type
    /// checks); no request body.
    pub(crate) fn http_with_head(method: &str, base: &str, path: &str) -> (u16, String, String) {
        use std::io::{Read, Write};
        let addr = base.strip_prefix("http://").expect("http base");
        let mut stream = std::net::TcpStream::connect(addr).expect("connect");
        let request =
            format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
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
        (status, head.to_string(), body.to_string())
    }

    pub(crate) fn json_of(body: &str) -> serde_json::Value {
        serde_json::from_str(body).expect("response JSON")
    }

    /// Spawn the full app on an ephemeral loopback port; returns
    /// (base_url, runtime) — keep the runtime alive for the test's duration.
    pub(crate) fn spawn_test_server(state: AppState) -> (String, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let app = app(state);
        let handle = rt.handle().clone();
        let base = rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind");
            let port = listener.local_addr().expect("addr").port();
            handle.spawn(async move {
                axum::serve(listener, app).await.ok();
            });
            format!("http://127.0.0.1:{port}")
        });
        (base, rt)
    }

    /// Poll `/api/status` until the action reaches a terminal phase.
    pub(crate) fn wait_phase(base: &str, timeout: std::time::Duration) -> serde_json::Value {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let (status, body) = http("GET", base, "/api/status", None);
            assert_eq!(status, 200);
            let value = json_of(&body);
            let phase = value["action"]["phase"].as_str().unwrap_or("").to_string();
            if phase == "done" || phase == "failed" {
                return value;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "action never reached a terminal phase; last status: {value}"
            );
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    const HEADER: &str = "id,designation,title,edition_date,status,collection,branch,pub_type,family,group,pdf_path,epub_path,md_path,sha256_pdf,sha256_epub,sha256_md";

    /// Minimal synthetic corpus: one pub, one deflate zip, correct sha256_md.
    fn mini_corpus(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c2-ctl-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let corpus = root.join("corpus");
        let data_dir = root.join("data");
        fs::create_dir_all(corpus.join("MD").join("Fam A")).expect("corpus");
        fs::create_dir_all(&data_dir).expect("data");
        let md = "---\nid: pub_x\ndesignation: FM pub_x\n---\n\n# Rocks\n\nThe rocks tumble down the hill.\n";
        let sha = sha256_hex(md.as_bytes());
        let zip_path = corpus.join("MD").join("Fam A").join("pub_x.zip");
        let file = fs::File::create(&zip_path).expect("zip");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer
            .start_file("pub_x.md", options)
            .expect("start md entry");
        std::io::Write::write_all(&mut writer, md.as_bytes()).expect("write md");
        writer.finish().expect("finish zip");
        fs::write(
            corpus.join("index.csv"),
            format!(
                "{HEADER}\npub_x,FM pub_x,Rocks title,2020-01-01,active,fixture,army,FM,Fam A,G,,,MD/Fam A/pub_x.zip/pub_x.md,,,{sha}\n"
            ),
        )
        .expect("index.csv");
        (corpus, data_dir)
    }

    #[test]
    fn status_rows_cover_the_spec_spine() {
        let state = AppState::new(
            config::Config::default(),
            PathBuf::from("/tmp/vtrex-c2-ctl-nope"),
            "127.0.0.1:9".to_string(),
        );
        let (base, _rt) = spawn_test_server(state);
        let (status, body) = http("GET", &base, "/api/status", None);
        assert_eq!(status, 200);
        let value = json_of(&body);
        let rows = value["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 6);
        let checks: Vec<&str> = rows.iter().map(|r| r["check"].as_str().unwrap()).collect();
        assert_eq!(
            checks,
            [
                "corpus folder",
                "verified",
                "extracted",
                "keyword index",
                "semantic (v1.2)",
                "mcp server"
            ]
        );
        assert_eq!(value["ready"], false);
        assert_eq!(value["next_action"], "point me at your download folder");
        // The MCP server row is live; the semantic row never gates in v1.
        assert_eq!(rows[5]["ready"], true);
        assert_eq!(rows[4]["ready"], false);
        assert_eq!(value["mcp_url"], "http://127.0.0.1:9/mcp");
        assert!(value["environment"]["recommended_management"].is_string());
    }

    #[test]
    fn config_get_masks_secrets_and_put_round_trips() {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c2-ctl-cfg-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).expect("data");
        let state = AppState::new(
            config::Config::default(),
            data_dir.clone(),
            "127.0.0.1:9".to_string(),
        );
        let (base, _rt) = spawn_test_server(state);

        let put_body = json!({
            "corpus_path": "/tmp/vtrex-c2-ctl-corpus",
            "management": "tui",
            "families": [],
            "search_mode": "fts5",
            "model": {"base_url": "http://127.0.0.1:1234/v1", "model": "fixture-model", "api_key": "fixture-key-put"},
            "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": "fixture-token-put"},
        });
        let (status, body) = http("PUT", &base, "/api/config", Some(&put_body.to_string()));
        assert_eq!(status, 200, "put: {body}");
        let value = json_of(&body);
        assert_eq!(value["saved"], true);
        // The response masks both secrets.
        assert_eq!(value["config"]["model"]["api_key"], "<redacted>");
        assert_eq!(value["config"]["mcp"]["auth_token"], "<redacted>");

        // GET returns the same masked view — the real secrets never ship.
        let (status, body) = http("GET", &base, "/api/config", None);
        assert_eq!(status, 200);
        let value = json_of(&body);
        assert_eq!(value["model"]["api_key"], "<redacted>");
        assert_eq!(value["mcp"]["auth_token"], "<redacted>");

        // The file on disk carries the real values at mode 0600.
        let path = data_dir.join("config.toml");
        let text = fs::read_to_string(&path).expect("config file");
        let parsed: toml::Value = toml::from_str(&text).expect("toml");
        assert_eq!(
            parsed["model"]["api_key"].as_str().unwrap(),
            "fixture-key-put"
        );
        assert_eq!(
            parsed["mcp"]["auth_token"].as_str().unwrap(),
            "fixture-token-put"
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        // Echoing the mask sentinel back preserves the stored secrets.
        let preserving = json!({
            "corpus_path": "/tmp/vtrex-c2-ctl-corpus",
            "management": "gui",
            "families": ["Fam A"],
            "search_mode": "scan",
            "model": {"base_url": "http://127.0.0.1:1234/v1", "model": "fixture-model", "api_key": "<redacted>"},
            "mcp": {"bind": "127.0.0.1", "port": 8420, "auth_token": "<redacted>"},
        });
        let (status, body) = http("PUT", &base, "/api/config", Some(&preserving.to_string()));
        assert_eq!(status, 200, "preserving put: {body}");
        let text = fs::read_to_string(&path).expect("config file");
        let parsed: toml::Value = toml::from_str(&text).expect("toml");
        assert_eq!(
            parsed["model"]["api_key"].as_str().unwrap(),
            "fixture-key-put"
        );
        assert_eq!(
            parsed["mcp"]["auth_token"].as_str().unwrap(),
            "fixture-token-put"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn put_rejects_invalid_config() {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c2-ctl-bad-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).expect("data");
        let state = AppState::new(
            config::Config::default(),
            data_dir.clone(),
            "127.0.0.1:9".to_string(),
        );
        let (base, _rt) = spawn_test_server(state);

        let bad = json!({
            "corpus_path": "relative/path",
            "management": "tui",
            "families": [],
            "search_mode": "fts5",
            "model": {"base_url": "not-a-url", "model": "m", "api_key": "<redacted>"},
            "mcp": {"bind": "127.0.0.1", "port": 0, "auth_token": "<redacted>"},
        });
        let (status, body) = http("PUT", &base, "/api/config", Some(&bad.to_string()));
        assert_eq!(status, 400);
        let value = json_of(&body);
        assert_eq!(value["saved"], false);
        let errors = value["errors"].as_array().expect("errors");
        assert!(!errors.is_empty());
        // Nothing was written.
        assert!(!data_dir.join("config.toml").exists());

        // Malformed JSON also 400s.
        let (status, _) = http("PUT", &base, "/api/config", Some("not json"));
        assert_eq!(status, 400);
        let _ = fs::remove_dir_all(&root);
    }

    /// C8b step 2 (QA F-02): the PUT /api/config replace contract, now
    /// documented in the module docs — pinned as executable proof. A
    /// partial body replaces, it does not merge: unspecified fields reset
    /// to struct defaults, and secrets survive only via the `<redacted>`
    /// sentinel echo (the preservation path itself is pinned by
    /// config_get_masks_secrets_and_put_round_trips above).
    #[test]
    fn put_config_partial_body_replaces_not_merges() {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c8b-put-semantics-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).expect("data");
        // Neutral fixture marker for the stored secret — never a real
        // credential (card constraint 11 test fixture).
        let stored_marker = "fixture-alpha-marker";
        // A fully populated starting config: corpus set, non-default port,
        // the marker stored as the auth token.
        let config = config::Config {
            corpus_path: "/tmp/vtrex-c8b-semantics-corpus".to_string(),
            mcp: config::McpConfig {
                port: 9420,
                auth_token: stored_marker.to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        let state = AppState::new(config, data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _rt) = spawn_test_server(state);

        // The F-02 repro shape: a partial body (families only).
        let partial = json!({"families": ["Fam A"]});
        let (status, body) = http("PUT", &base, "/api/config", Some(&partial.to_string()));
        assert_eq!(status, 200, "partial put: {body}");
        let value = json_of(&body);
        assert_eq!(value["saved"], true);
        // Replace, not merge: every unspecified field reset to its default.
        assert_eq!(value["config"]["corpus_path"], "", "corpus_path reset");
        assert_eq!(
            value["config"]["mcp"]["port"].as_u64(),
            Some(8420),
            "port reset to default"
        );
        assert_eq!(value["config"]["families"][0], "Fam A");
        // Secrets survive only via the sentinel echo: the partial body
        // omitted the secret field, so the stored token was wiped.
        assert_eq!(
            value["config"]["mcp"]["auth_token"], "",
            "secret wiped when the body omits it"
        );
        // And on disk: the replacement persisted; the old values are gone.
        let text = fs::read_to_string(data_dir.join("config.toml")).expect("config file");
        assert!(
            !text.contains("vtrex-c8b-semantics-corpus"),
            "old corpus path gone from disk"
        );
        assert!(!text.contains(stored_marker), "wiped marker gone from disk");
        assert!(text.contains("Fam A"), "new families persisted");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn second_action_gets_conflict() {
        let state = AppState::new(
            config::Config::default(),
            PathBuf::from("/tmp/vtrex-c2-ctl-busy"),
            "127.0.0.1:9".to_string(),
        );
        {
            let mut slot = state.inner.action.lock().expect("action lock");
            slot.running = true;
            slot.progress.action = Some("verify".to_string());
            slot.progress.phase = "running".to_string();
        }
        let (base, _rt) = spawn_test_server(state);
        let (status, body) = http("POST", &base, "/api/verify", None);
        assert_eq!(status, 409, "busy slot must reject: {body}");
        let value = json_of(&body);
        assert_eq!(value["accepted"], false);
        assert!(value["error"].as_str().unwrap().contains("already running"));
    }

    #[test]
    fn build_embeddings_unconfigured_fails_with_next_action() {
        let state = AppState::new(
            config::Config::default(),
            PathBuf::from("/tmp/vtrex-semantic-unconfigured"),
            "127.0.0.1:9".to_string(),
        );
        let (base, _rt) = spawn_test_server(state);
        let (status, body) = http("POST", &base, "/api/build-embeddings", None);
        assert_eq!(status, 202, "single-flight accepts: {body}");
        let value = wait_phase(&base, std::time::Duration::from_secs(10));
        assert_eq!(value["action"]["phase"], "failed");
        assert!(
            value["action"]["message"]
                .as_str()
                .unwrap()
                .contains("not configured"),
            "failure must name the next action: {}",
            value["action"]["message"]
        );
    }

    #[test]
    fn verify_extract_build_index_run_end_to_end_through_the_api() {
        let (corpus, data_dir) = mini_corpus("e2e");
        let config = config::Config {
            corpus_path: corpus.display().to_string(),
            ..Default::default()
        };
        let state = AppState::new(config, data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _rt) = spawn_test_server(state);

        let (status, body) = http("POST", &base, "/api/verify", None);
        assert_eq!(status, 202, "verify accepted: {body}");
        let value = wait_phase(&base, std::time::Duration::from_secs(30));
        assert_eq!(value["action"]["phase"], "done", "verify message: {value}");
        let rows = value["rows"].as_array().expect("rows");
        let verified = rows
            .iter()
            .find(|r| r["check"] == "verified")
            .expect("verified row");
        assert_eq!(verified["ready"], true, "verified row: {verified}");

        let (status, _) = http("POST", &base, "/api/extract", None);
        assert_eq!(status, 202);
        let value = wait_phase(&base, std::time::Duration::from_secs(30));
        assert_eq!(value["action"]["phase"], "done", "extract message: {value}");
        assert!(
            data_dir.join("md").join("pub_x.md").is_file(),
            "extracted md exists"
        );

        let (status, _) = http("POST", &base, "/api/build-index", None);
        assert_eq!(status, 202);
        let value = wait_phase(&base, std::time::Duration::from_secs(30));
        assert_eq!(
            value["action"]["phase"], "done",
            "build-index message: {value}"
        );
        assert!(
            data_dir.join("index").join("fts5.db").is_file(),
            "fts5 db exists"
        );

        // Final status: fully ready; no next action.
        let (status, body) = http("GET", &base, "/api/status", None);
        assert_eq!(status, 200);
        let value = json_of(&body);
        assert_eq!(value["ready"], true, "final status: {value}");
        assert_eq!(value["next_action"], serde_json::Value::Null);
        if let Some(root) = corpus.parent() {
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn healthz_reports_live_corpus_state() {
        let (corpus, data_dir) = mini_corpus("healthz");
        let config = config::Config {
            corpus_path: corpus.display().to_string(),
            ..Default::default()
        };
        let state = AppState::new(config, data_dir.clone(), "127.0.0.1:9".to_string());
        state.load_catalog_startup();
        let (base, _rt) = spawn_test_server(state);
        let (status, body) = http("GET", &base, "/healthz", None);
        assert_eq!(status, 200);
        let value = json_of(&body);
        assert_eq!(value["status"], "ok");
        let corpus_line = value["corpus"].as_str().expect("corpus line");
        assert!(
            corpus_line.contains("1 pubs loaded from"),
            "live line: {corpus_line}"
        );
        if let Some(root) = corpus.parent() {
            let _ = fs::remove_dir_all(root);
        }
    }

    /// C7: GET /docs serves the embedded docs page as text/html (spec §4
    /// route table, §8). Static content — the daemon remains the only
    /// writer of state, and the page carries zero corpus data.
    #[test]
    fn docs_page_serves_embedded_html() {
        let data_dir = std::env::temp_dir().join(format!(
            "vtrex-c7-docs-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let state = AppState::new(
            config::Config::default(),
            data_dir.clone(),
            "127.0.0.1:0".to_string(),
        );
        let (base, _rt) = spawn_test_server(state);
        let (status, head, body) = http_with_head("GET", &base, "/docs");
        assert_eq!(status, 200);
        assert!(
            head.to_ascii_lowercase()
                .contains("content-type: text/html"),
            "content-type head: {head}"
        );
        assert!(body.contains("<h1>vtrex docs</h1>"), "docs h1 present");
        assert!(
            body.contains("<h2>Quickstart</h2>"),
            "docs open with the plain-language Quickstart (operator tone-read revision)"
        );
        assert!(
            body.contains(
                "<h2>If you'd rather your AI assistant know how it works, and would rather not be bothered</h2>"
            ),
            "operator's deep-dive heading present verbatim"
        );
        assert!(
            body.contains("Where to start"),
            "docs carry the where-to-start framing"
        );
        assert!(
            body.contains("hermes config set mcp_servers.fmv_local.url"),
            "docs carries the Hermes connect line"
        );
        let _ = fs::remove_dir_all(&data_dir);
    }

    /// C8b step 1 (QA F-01, spec §4 + §7c): GET /api/connect — the route
    /// the card chain dropped. 200 + the MCP URL (the same config SSOT
    /// /api/status serves) + per-client snippets consistent with the docs
    /// page. Credential-free by construction (constraint 11): with secrets
    /// configured, the response carries neither the values nor even the
    /// mask sentinel — the route never touches secrets.
    #[test]
    fn connect_route_serves_url_and_snippets_without_credentials() {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c8b-connect-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        // Secrets configured, so the credential-free claim is a real test.
        let config = config::Config {
            model: config::ModelEndpoint {
                api_key: "fixture-connect-key".to_string(),
                ..Default::default()
            },
            mcp: config::McpConfig {
                auth_token: "fixture-connect-token".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        let state = AppState::new(config, root.clone(), "127.0.0.1:9".to_string());
        let (base, _rt) = spawn_test_server(state);

        let (status, body) = http("GET", &base, "/api/connect", None);
        assert_eq!(status, 200, "connect route live: {body}");
        let value = json_of(&body);
        // The MCP URL — the same config SSOT /api/status serves.
        assert_eq!(value["mcp_url"], "http://127.0.0.1:9/mcp");
        assert!(value["transport"]
            .as_str()
            .unwrap()
            .contains("streamable-HTTP"));

        // Per-client snippets (spec §7c): the five clients, each carrying
        // the live URL; the Hermes one-liner is the docs page's exact shape.
        let clients = value["clients"].as_array().expect("clients array");
        assert_eq!(clients.len(), 5);
        let names: Vec<&str> = clients
            .iter()
            .map(|c| c["name"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            names,
            ["hermes", "claude", "chatgpt", "grok", "generic_mcp_client"]
        );
        let hermes = clients
            .iter()
            .find(|c| c["name"] == "hermes")
            .expect("hermes entry");
        assert_eq!(
            hermes["snippet"].as_str().unwrap(),
            "hermes config set mcp_servers.fmv_local.url http://127.0.0.1:9/mcp",
            "Hermes one-liner matches the docs page shape"
        );
        for client in clients {
            let snippet = client["snippet"].as_str().unwrap_or_default();
            assert!(
                snippet.contains("http://127.0.0.1:9/mcp"),
                "snippet carries the live URL: {snippet}"
            );
        }

        // Constraint 11: no credentials anywhere in the response — not the
        // values, not even the mask sentinel.
        assert!(!body.contains("fixture-connect-key"), "api key leaked");
        assert!(!body.contains("fixture-connect-token"), "auth token leaked");
        assert!(!body.contains("<redacted>"), "no sentinel in connect info");
        let _ = fs::remove_dir_all(&root);
    }

    /// ACCEPTANCE: the synthetic fixture corpus — 2 families × 2 pubs
    /// (fixtures.rs, step 9) — passes verify → extract → build-index
    /// end-to-end through the control API and finishes READY.
    #[test]
    fn two_by_two_fixture_corpus_e2e_through_the_api() {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c2-ctl-2x2-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let fixture = crate::fixtures::generate(&root).expect("generate 2x2 fixture");
        assert_eq!(fixture.pub_ids.len(), 4, "2 families x 2 pubs");
        let config = config::Config {
            corpus_path: fixture.corpus.display().to_string(),
            ..Default::default()
        };
        let state = AppState::new(config, fixture.data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _rt) = spawn_test_server(state);

        // verify — all four hashes match.
        let (status, body) = http("POST", &base, "/api/verify", None);
        assert_eq!(status, 202, "verify accepted: {body}");
        let value = wait_phase(&base, std::time::Duration::from_secs(60));
        assert_eq!(value["action"]["phase"], "done", "verify: {value}");
        let rows = value["rows"].as_array().expect("rows");
        let verified = rows
            .iter()
            .find(|r| r["check"] == "verified")
            .expect("verified row");
        assert_eq!(verified["ready"], true, "verified row: {verified}");

        // extract — all four md files land under md/.
        let (status, body) = http("POST", &base, "/api/extract", None);
        assert_eq!(status, 202, "extract accepted: {body}");
        let value = wait_phase(&base, std::time::Duration::from_secs(60));
        assert_eq!(value["action"]["phase"], "done", "extract: {value}");
        for id in &fixture.pub_ids {
            assert!(
                fixture
                    .data_dir
                    .join("md")
                    .join(format!("{id}.md"))
                    .is_file(),
                "{id} extracted"
            );
        }

        // build-index — the fts5 db lands under index/.
        let (status, body) = http("POST", &base, "/api/build-index", None);
        assert_eq!(status, 202, "build-index accepted: {body}");
        let value = wait_phase(&base, std::time::Duration::from_secs(60));
        assert_eq!(value["action"]["phase"], "done", "build-index: {value}");
        assert!(
            fixture.data_dir.join("index").join("fts5.db").is_file(),
            "fts5 db exists"
        );

        // Final status: fully ready, no next action.
        let (status, body) = http("GET", &base, "/api/status", None);
        assert_eq!(status, 200);
        let value = json_of(&body);
        assert_eq!(value["ready"], true, "final status: {value}");
        assert_eq!(value["next_action"], serde_json::Value::Null);
        let _ = fs::remove_dir_all(&root);
    }

    /// ACCEPTANCE (negative): a corrupt MD zip (valid zip, wrong content)
    /// quarantines + blocks readiness through the control API — the corpus
    /// never serves partial data silently.
    #[test]
    fn corrupt_zip_quarantines_and_blocks_readiness_through_the_api() {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c2-ctl-corrupt-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let fixture = crate::fixtures::generate(&root).expect("generate 2x2 fixture");
        // Tamper with pub_a1's zip: valid deflate zip whose content differs
        // from index.csv's sha256_md (damaged-download simulation, verify.rs
        // test parity).
        let zip_path = fixture.corpus.join("MD/Fam A/pub_a1.zip");
        let file = fs::File::create(&zip_path).expect("recreate zip");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("pub_a1.md", options).expect("start");
        std::io::Write::write_all(&mut writer, b"tampered different bytes\n").expect("write");
        writer.finish().expect("finish zip");

        let config = config::Config {
            corpus_path: fixture.corpus.display().to_string(),
            ..Default::default()
        };
        let state = AppState::new(config, fixture.data_dir.clone(), "127.0.0.1:9".to_string());
        let (base, _rt) = spawn_test_server(state);

        let (status, body) = http("POST", &base, "/api/verify", None);
        assert_eq!(status, 202, "verify accepted: {body}");
        let value = wait_phase(&base, std::time::Duration::from_secs(60));
        assert_eq!(value["action"]["phase"], "done", "verify: {value}");

        // Not ready; the offender is listed; the next action points at
        // re-download (never silent partial serving).
        assert_eq!(value["ready"], false, "must not be ready: {value}");
        let next = value["next_action"].as_str().expect("next_action");
        assert!(next.contains("re-download"), "next action: {next}");
        let rows = value["rows"].as_array().expect("rows");
        let verified = rows
            .iter()
            .find(|r| r["check"] == "verified")
            .expect("verified row");
        assert_eq!(verified["ready"], false);
        let detail = verified["detail"].as_str().expect("detail");
        assert!(detail.contains("pub_a1"), "offender listed: {detail}");
        assert!(
            detail.contains("quarantined"),
            "quarantine counted: {detail}"
        );

        // Quarantine MOVED the zip (never deleted silently) and logged
        // id/expected/actual.
        assert!(!zip_path.exists(), "corrupt zip left the corpus");
        let quarantined: Vec<_> = fs::read_dir(fixture.data_dir.join("quarantine"))
            .expect("quarantine dir")
            .map(|e| e.expect("entry").path())
            .collect();
        assert_eq!(quarantined.len(), 1, "one file quarantined");
        let log = fs::read_to_string(fixture.data_dir.join("state/quarantine-log.jsonl"))
            .expect("quarantine log");
        assert!(log.contains("pub_a1"), "log has the id: {log}");
        assert!(log.contains("expected"), "log has expected: {log}");
        assert!(log.contains("actual"), "log has actual: {log}");
        let _ = fs::remove_dir_all(&root);
    }
}

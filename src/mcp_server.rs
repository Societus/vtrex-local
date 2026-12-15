//! Stateless streamable-HTTP MCP server — card C1 (M0b spike).
//!
//! Spec basis: desktop rev 4 §6 (MCP parity surface) and rev-1 §7.1/§7.2
//! (transport + verbatim tool schemas). SDK choice + security rationale:
//! `docs/adr/0001-mcp-sdk.md` (rmcp is the official Rust SDK; pinned to the
//! 3.x line, comfortably above the ≥1.4.0 floor carrying the RUSTSEC-2026-0189
//! Host-header check).
//!
//! Hard requirements from card C1:
//! - **Stateless** (step 4): never require or issue `Mcp-Session-Id`. Upstream
//!   is stateless (verified live 2026-12-12); `legacy_session_mode(false)`
//!   guarantees no session is ever created, and per SEP-2567 protocol
//!   versions ≥2026-07-28 are always served statelessly.
//! - **Verbatim schemas** (steps 1/3): `tools/list` serves the four rev-1 §7.2
//!   tool definitions exactly as captured in `docs/parity/upstream-tools-rev1.json`
//!   — raw pass-through into `rmcp::model::Tool`, no schemars regeneration.
//! - **Host allowlist**: `StreamableHttpServerConfig` keeps the loopback
//!   trio of the 1.4.0 DNS-rebinding fix; configured `mcp.allowed_hosts`
//!   extras APPEND only (remote-bind card step 2). Never disable it.
//! - Stub tool results are honest stubs (M2 lands the real implementations).

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};

use rmcp::model::{
    CallToolResponse, Implementation, JsonObject, ListToolsResult, PaginatedRequestParams,
    ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};

/// Committed verbatim capture of the upstream `tools/list` result (card C1
/// step 1). The `tools` array is the parity diff target; served field names
/// and structure must match it exactly.
const TOOL_FIXTURE_JSON: &str = include_str!("../docs/parity/upstream-tools-rev1.json");

/// Committed verbatim capture of the upstream `initialize` result. The
/// `instructions` text is adapted below (upstream base + local-mirror notes).
const INIT_FIXTURE_JSON: &str = include_str!("../docs/parity/upstream-initialize-rev1.json");

/// `serverInfo.name` per card C1 step 3 ("name reflects vtrex-local").
const SERVER_NAME: &str = "vtrex-local";

/// Local-mirror limitations + honest divergences appended to the upstream
/// instructions text. Required content per desktop spec rev 4 §6: corpus
/// description (upstream base), quote-and-name citation convention (upstream
/// base), superseded-edition caveat (upstream base + reinforced here), and
/// the local-mirror limitations: figures omitted w/ captions kept, source
/// text-layer glyph artifacts (1→l), PDF/EPUB links point at public T.REX
/// files, heading-based TOC without page numbers, page counts omitted,
/// `function` filter best-effort (rev-1 §7.3 parity matrix).
const LOCAL_MIRROR_NOTES: &str = "\
Local mirror notes (vtrex-local): this server is a local, Markdown-only mirror \
of the public T.REX ARMS Field Manual Vault.
- The PDF/ and EPUB/ folders are not stored locally. Links to PDF and EPUB \
files point at the public T.REX files on files.trex-arms.com and stay reachable.
- Answers must come from the indexed text and cite the publication id. Any \
trex-arms.com URLs in tool results are informational and need internet; offline, \
the id is the locator for the local copy.
- Figures and diagrams are omitted from the Markdown; their captions are kept. \
For a figure, point the reader to the PDF.
- The source text layers contain glyph artifacts (most notably the digit 1 \
rendered as a lowercase l in some passages), inherited from the PDFs. Keyword \
search may miss near-matches on digits; do not treat l/1 differences as typos \
to silently correct.
- Divergences from the upstream Vault, stated plainly: the table of contents \
is heading-based (the Markdown carries no page markers, so no page numbers); \
page counts are not carried; the `function` filter is best-effort, mapped onto \
family/group where the upstream taxonomy has no local column.
- Editions: the `status` field says whether an edition is active or superseded; \
say so when quoting a superseded edition.";

/// The upstream `instructions` text, parsed once from the committed capture.
fn upstream_instructions() -> &'static str {
    static INSTRUCTIONS: OnceLock<String> = OnceLock::new();
    INSTRUCTIONS.get_or_init(|| {
        let doc: serde_json::Value = serde_json::from_str(INIT_FIXTURE_JSON)
            .expect("embedded upstream-initialize fixture must be valid JSON");
        doc["result"]["instructions"]
            .as_str()
            .map(str::to_owned)
            .expect("upstream-initialize fixture must carry result.instructions")
    })
}

/// The `instructions` string served in `initialize`: upstream base text
/// (captured verbatim) + local-mirror notes (spec rev 4 §6 requirements).
pub fn instructions() -> String {
    format!("{}\n\n{}", upstream_instructions(), LOCAL_MIRROR_NOTES)
}

/// Parse one upstream tool entry into an `rmcp::model::Tool` with the
/// captured `inputSchema` passed through raw (field names and structure
/// verbatim — no schema regeneration).
fn tool_from_fixture(entry: &serde_json::Value) -> Tool {
    let name = entry["name"]
        .as_str()
        .unwrap_or_else(|| panic!("tool fixture entry missing name: {entry}"))
        .to_string();
    let description = entry["description"].as_str().map(str::to_string);
    let input_schema: Arc<JsonObject> = Arc::new(
        serde_json::from_value::<JsonObject>(entry["inputSchema"].clone())
            .unwrap_or_else(|e| panic!("tool '{name}' inputSchema must be a JSON object: {e}")),
    );
    let mut tool = Tool::new_with_raw(name, description.map(Cow::from), input_schema);
    if let Some(title) = entry["title"].as_str() {
        tool = tool.with_title(title.to_string());
    }
    if let Some(annotations) = entry["annotations"].as_object() {
        // Mirror exactly the hint keys the fixture carries; unset hints stay
        // `None` (absent on the wire), matching upstream — never invent them.
        let annotations = ToolAnnotations::from_raw(
            annotations
                .get("title")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            bool_hint(annotations, "readOnlyHint"),
            bool_hint(annotations, "destructiveHint"),
            bool_hint(annotations, "idempotentHint"),
            bool_hint(annotations, "openWorldHint"),
        );
        tool = tool.with_annotations(annotations);
    }
    tool
}

fn bool_hint(map: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<bool> {
    map.get(key).and_then(serde_json::Value::as_bool)
}

/// The v1.1 additive tools — our own schemas, appended after the four
/// frozen upstream entries (parity divergence class: additive tools).
fn vtrex_tools() -> Vec<Tool> {
    vec![
        tool_from_fixture(&serde_json::json!({
            "name": "semantic_search",
            "description": "Meaning search over the Vault's chunk vectors (v1.1). Embeds the query via the configured [model] endpoint, ranks chunks by cosine similarity, and returns the best section per publication with a similarity score. Requires built vectors: run POST /api/build-embeddings (or TUI key 4) once after indexing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Free-text meaning query" },
                    "k": { "type": "integer", "description": "Max chunks to return, 1-25 (default 10)" }
                },
                "required": ["query"]
            }
        })),
        tool_from_fixture(&serde_json::json!({
            "name": "ask_vault",
            "description": "Question answering grounded in Vault passages (v1.1). Hybrid retrieval (semantic vectors + keyword index) selects passages; the configured [model] endpoint answers from those passages only, cites each source as [pub_id], and the reply lists the sources. Requires built vectors: run POST /api/build-embeddings (or TUI key 4) once after indexing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "question": { "type": "string", "description": "The question to answer from the Vault" },
                    "k": { "type": "integer", "description": "Passages to retrieve, 1-12 (default 6)" }
                },
                "required": ["question"]
            }
        })),
    ]
}

/// Everything `tools/list` serves: the four upstream-identical tools first
/// (parity), then the additive v1.1 tools.
fn all_tools() -> Vec<Tool> {
    let mut tools = fixture_tools();
    tools.extend(vtrex_tools());
    tools
}

/// The four rev-1 §7.2 tool definitions, parsed once from the committed
/// fixture and served verbatim by `tools/list`.
pub fn fixture_tools() -> Vec<Tool> {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS
        .get_or_init(|| {
            let doc: serde_json::Value = serde_json::from_str(TOOL_FIXTURE_JSON)
                .expect("embedded upstream-tools fixture must be valid JSON");
            let entries = doc["tools"]
                .as_array()
                .expect("tools fixture must carry a tools array");
            entries.iter().map(tool_from_fixture).collect()
        })
        .clone()
}

/// The `serve` daemon's MCP handler. `get_info` carries serverInfo +
/// instructions; `list_tools` serves the verbatim fixture; `call_tool`
/// dispatches to the card C3 implementations (src/mcp_tools.rs) against
/// the daemon's shared state (catalog + data dir).
#[derive(Clone)]
pub struct VtrexServer {
    state: crate::control::AppState,
}

impl VtrexServer {
    pub fn new(state: crate::control::AppState) -> Self {
        Self { state }
    }
}

impl ServerHandler for VtrexServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
            .with_instructions(instructions())
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: all_tools(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let result =
            crate::mcp_tools::call_tool(&self.state, &request.name, request.arguments.as_ref())
                .await;
        Ok(result.into())
    }
}

/// The rmcp loopback trio — the baseline Host allowlist of the
/// RUSTSEC-2026-0189 DNS-rebinding fix. Configured extras append after
/// these; nothing in config can remove them.
const LOOPBACK_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// The effective MCP Host allowlist: the loopback trio first, then the
/// configured `mcp.allowed_hosts` entries appended in order, deduped
/// (first occurrence wins — an entry equal to a loopback host or a
/// repeated extra adds nothing). The trio can never be removed by config
/// (extras append only — the RUSTSEC fix stays armed).
fn effective_allowed_hosts(extra_hosts: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = LOOPBACK_HOSTS.iter().map(|host| host.to_string()).collect();
    for extra in extra_hosts {
        if !hosts.contains(extra) {
            hosts.push(extra.clone());
        }
    }
    hosts
}

/// The stateless server config (card C1 steps 3-4; remote-bind card step 2):
/// - `legacy_session_mode(false)` — no sessions are ever created, so no
///   `Mcp-Session-Id` is ever issued or required (versions ≥2026-07-28 are
///   always stateless per SEP-2567 regardless of this flag).
/// - `allowed_hosts` is the loopback trio plus the configured extras
///   (RUSTSEC-2026-0189 fix stays armed). Never call
///   `disable_allowed_hosts()`.
fn stateless_config(extra_hosts: &[String]) -> StreamableHttpServerConfig {
    StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_allowed_hosts(effective_allowed_hosts(extra_hosts))
}

/// The `/mcp` routes: stateless streamable-HTTP backed by the C3 tool
/// implementations, sharing the daemon's `AppState` (catalog + data dir).
/// The extra Hosts come from the state's config (`mcp.allowed_hosts`).
pub fn routes(state: crate::control::AppState) -> axum::Router {
    let extra_hosts = state.read_config().mcp.allowed_hosts;
    let service = StreamableHttpService::new(
        move || Ok(VtrexServer::new(state.clone())),
        Arc::new(LocalSessionManager::default()),
        stateless_config(&extra_hosts),
    );
    axum::Router::new().route_service("/mcp", service)
}

/// Health payload for `GET /healthz`: information-light status (rev-1 §10 —
/// no corpus content). Honest about the corpus not being loaded yet.
pub fn health_payload() -> serde_json::Value {
    serde_json::json!({
        "status": "ok",
        "server": SERVER_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "mcp": {
            "path": "/mcp",
            "transport": "streamable-http",
            "stateless": true,
        },
        "tools": all_tools().len(),
        "corpus": "not loaded — catalog/verify/index land in M1",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_doc() -> serde_json::Value {
        serde_json::from_str(TOOL_FIXTURE_JSON).expect("fixture must parse")
    }

    #[test]
    fn fixture_tools_are_the_four_verbatim_entries() {
        let tools = fixture_tools();
        assert_eq!(tools.len(), 4);
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(
            names,
            [
                "search_vault",
                "get_publication",
                "read_publication",
                "get_citations"
            ]
        );
    }

    #[test]
    fn served_input_schemas_round_trip_identical_to_fixture() {
        let entries = fixture_doc()["tools"].as_array().unwrap().clone();
        for (tool, entry) in fixture_tools().iter().zip(entries) {
            let served = serde_json::to_value(&tool.input_schema).unwrap();
            assert_eq!(
                served, entry["inputSchema"],
                "inputSchema drift for tool {}",
                tool.name
            );
        }
    }

    #[test]
    fn titles_and_annotations_mirror_fixture_exactly() {
        let entries = fixture_doc()["tools"].as_array().unwrap().clone();
        for (tool, entry) in fixture_tools().iter().zip(entries) {
            assert_eq!(
                tool.title.as_deref(),
                entry["title"].as_str(),
                "title drift for {}",
                tool.name
            );
            let served = serde_json::to_value(tool.annotations.as_ref().unwrap()).unwrap();
            assert_eq!(
                served, entry["annotations"],
                "annotations drift for {}",
                tool.name
            );
        }
        // No invented hints: upstream carries only readOnlyHint/openWorldHint.
        let tools = fixture_tools();
        let ann = tools[0].annotations.as_ref().unwrap();
        assert_eq!(ann.read_only_hint, Some(true));
        assert_eq!(ann.open_world_hint, Some(false));
        assert_eq!(ann.destructive_hint, None);
        assert_eq!(ann.idempotent_hint, None);
    }

    #[test]
    fn instructions_cover_every_spec_section_6_element() {
        let text = instructions();
        // Corpus description (upstream base).
        assert!(text.contains("military publications"));
        // Quote-and-name citation convention (upstream base).
        assert!(text.contains("name each source by its designation and title"));
        // Superseded-edition caveat.
        assert!(text.contains("superseded"));
        // Figures omitted, captions kept.
        assert!(text.contains("figures"));
        assert!(text.contains("captions"));
        // Source text-layer glyph artifacts (1→l).
        assert!(text.contains("glyph artifacts"));
        assert!(text.contains("lowercase l"));
        // PDF/EPUB links point at public T.REX files.
        assert!(text.contains("files.trex-arms.com"));
        // Clients cite ids; URLs are informational (the offline locator).
        assert!(text.contains("the id is the locator"));
        // Parity-matrix divergences (rev-1 §7.3): heading-based TOC without
        // page numbers, page counts omitted, function filter best-effort.
        assert!(text.contains("page numbers"));
        assert!(text.contains("page counts"));
        assert!(text.contains("best-effort"));
    }

    #[test]
    fn server_info_reflects_vtrex_local() {
        let state = crate::control::AppState::new(
            crate::config::Config::default(),
            std::path::PathBuf::from("/tmp/vtrex-c3-mcp-server-info"),
            "127.0.0.1:9".to_string(),
        );
        let info = VtrexServer::new(state).get_info();
        assert_eq!(info.server_info.name, "vtrex-local");
        assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
        assert!(info.capabilities.tools.is_some());
        assert!(info.instructions.is_some());
    }

    #[test]
    fn config_is_stateless_and_keeps_the_host_allowlist() {
        let config = stateless_config(&[]);
        assert!(
            !config.legacy_session_mode,
            "card C1 step 4: never require or issue Mcp-Session-Id"
        );
        // RUSTSEC-2026-0189 fix must stay armed (loopback allowlist).
        for host in ["localhost", "127.0.0.1", "::1"] {
            assert!(
                config.allowed_hosts.iter().any(|h| h == host),
                "allowed_hosts must keep loopback entry {host}"
            );
        }
    }

    #[test]
    fn effective_allowlist_appends_extras_in_order() {
        let extras = vec![
            "daemon.tailnet.ts.net:8420".to_string(),
            "box-2".to_string(),
        ];
        let hosts = effective_allowed_hosts(&extras);
        // Extras come after the loopback trio, config order preserved.
        assert_eq!(
            hosts,
            [
                "localhost",
                "127.0.0.1",
                "::1",
                "daemon.tailnet.ts.net:8420",
                "box-2"
            ]
            .map(str::to_string)
        );
    }

    #[test]
    fn effective_allowlist_keeps_loopback_trio_with_extras_set() {
        let extras = vec!["daemon.tailnet.ts.net:8420".to_string()];
        let hosts = effective_allowed_hosts(&extras);
        // Extras append only — the RUSTSEC fix can never be disarmed.
        assert_eq!(
            &hosts[..3],
            &["localhost", "127.0.0.1", "::1"].map(str::to_string)
        );
    }

    #[test]
    fn effective_allowlist_empty_extras_is_exactly_the_loopback_trio() {
        let hosts = effective_allowed_hosts(&[]);
        assert_eq!(hosts, vec!["localhost", "127.0.0.1", "::1"]);
    }

    #[test]
    fn effective_allowlist_dedupes_preserving_first_order() {
        let extras = vec![
            "localhost".to_string(),
            "box-2".to_string(),
            "box-2".to_string(),
        ];
        let hosts = effective_allowed_hosts(&extras);
        assert_eq!(
            hosts,
            ["localhost", "127.0.0.1", "::1", "box-2"].map(str::to_string)
        );
    }

    #[test]
    fn health_payload_is_information_light_and_honest() {
        let payload = health_payload();
        assert_eq!(payload["status"], "ok");
        assert_eq!(payload["server"], "vtrex-local");
        assert_eq!(payload["tools"], 6);
        assert_eq!(payload["mcp"]["stateless"], true);
        assert!(payload["corpus"].as_str().unwrap().contains("not loaded"));
    }
}

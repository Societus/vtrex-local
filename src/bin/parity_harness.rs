//! C3 step 3 — the parity harness: local daemon vs upstream
//! https://vault.trex-arms.com/mcp, field by field, with an honest
//! divergence report.
//!
//! What it does (card C3 step 3 + the coordinator ruling of 2026-12-12):
//!
//! 1. Builds a corpus OUTSIDE the repo's committed tree: the audit
//!    publication `navedtra_14027_1998-10` plus at least two more, found
//!    via upstream browse and fetched through the audit-verified loose
//!    pattern (the upstream `PDF:` URL with `/pdf/` -> `/md/` and
//!    `.pdf` -> `.md` — the same derivation the audit's pick_random.py
//!    uses). Fetched copies live under a gitignored runtime dir
//!    (`.parity-runtime/`, `--runtime-root` to move it); they are never
//!    committed (card constraints 4-5).
//! 2. Mirrors the citation graph from upstream `get_citations` responses
//!    into `citation-map/nodes.csv` + `edges.csv` (the torrent's real
//!    citation-map CSVs are 404 over loose HTTPS — verified 2026-12-12),
//!    and synthesizes `index.csv` rows from the fetched frontmatter.
//!    The mirror's provenance and its circularity caveat (the citation
//!    comparison checks local rendering/semantics against data sourced
//!    from upstream itself) are recorded in the report.
//! 3. Starts the local daemon (`vtrex serve`) against that corpus,
//!    drives verify -> extract -> build-index through the control API,
//!    then calls all four tools on both sides and diffs field by field.
//! 4. Writes an honest divergence report to docs/parity/ and exits:
//!    nonzero on schema/structural mismatch or a local error; documented
//!    data divergences are recorded, not failures.
//!
//! Expected divergences (card step 3): TOC page numbers, page counts,
//! proponent, function taxonomy. Everything else that differs is either
//! recorded as a data divergence or fails the run — nothing is smoothed
//! over silently.
//!
//! Network posture (card constraint 5): this binary is the ONLY thing
//! besides C10 that may touch the upstream MCP or the loose files host.
//! Every upstream call is stateless: no `Mcp-Session-Id` is issued or
//! sent, and any session id in a response is a structural failure.
//! No credentials are used anywhere (constraint 11).
//!
//! Usage:
//!   cargo build            (builds vtrex + parity_harness)
//!   ./target/debug/parity_harness [--vtrex-bin PATH] [--runtime-root PATH]
//!        [--port N] [--report PATH] [--fresh] [--skip-upstream]
//!
//! `--skip-upstream` re-runs the local side against an existing runtime
//! corpus without touching the network (the report says so).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const UPSTREAM_MCP: &str = "https://vault.trex-arms.com/mcp";
const UA: &str = "vtrex-local-c3-parity-harness/0.1";
const AUDIT_PUB: &str = "navedtra_14027_1998-10";
const BROWSE_BRANCHES: [&str; 5] = ["army", "af", "usmc", "joint", "navy"];
const MAX_CANDIDATES_PER_BRANCH: usize = 12;

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

struct Options {
    vtrex_bin: PathBuf,
    runtime_root: PathBuf,
    port: u16,
    report: PathBuf,
    fresh: bool,
    skip_upstream: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut vtrex_bin: Option<PathBuf> = None;
    let mut runtime_root: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    let mut report: Option<PathBuf> = None;
    let mut fresh = false;
    let mut skip_upstream = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| -> Result<String, String> {
            args.next()
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match arg.as_str() {
            "--vtrex-bin" => vtrex_bin = Some(PathBuf::from(value("--vtrex-bin")?)),
            "--runtime-root" => runtime_root = Some(PathBuf::from(value("--runtime-root")?)),
            "--port" => {
                let raw = value("--port")?;
                port = Some(
                    raw.parse()
                        .map_err(|_| format!("--port is not a number: {raw}"))?,
                );
            }
            "--report" => report = Some(PathBuf::from(value("--report")?)),
            "--fresh" => fresh = true,
            "--skip-upstream" => skip_upstream = true,
            "--help" | "-h" => {
                println!("usage: parity_harness [--vtrex-bin PATH] [--runtime-root PATH] [--port N] [--report PATH] [--fresh] [--skip-upstream]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let vtrex_bin = vtrex_bin.unwrap_or_else(|| {
        let mut exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("parity_harness"));
        exe.pop();
        exe.push("vtrex");
        exe
    });
    if !vtrex_bin.is_file() {
        return Err(format!(
            "vtrex binary not found at {} — run `cargo build` first (or pass --vtrex-bin)",
            vtrex_bin.display()
        ));
    }
    let runtime_root = runtime_root
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".parity-runtime"));
    let port = port.unwrap_or(18420);
    let report = report.unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("parity")
            .join(format!("divergence-report-{}.md", utc_date()))
    });
    Ok(Options {
        vtrex_bin,
        runtime_root,
        port,
        report,
        fresh,
        skip_upstream,
    })
}

fn utc_date() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn utc_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    let rem = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// days-since-epoch -> (year, month, day); Howard Hinnant's civil algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ---------------------------------------------------------------------------
// Verdicts + report rows
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Match,
    /// Recorded, not a failure (expected category or documented data drift).
    Divergence,
    /// Structural mismatch or local error — fails the run.
    Mismatch,
}

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Verdict::Match => "MATCH",
            Verdict::Divergence => "DIVERGENCE",
            Verdict::Mismatch => "MISMATCH",
        }
    }
}

struct Row {
    item: String,
    upstream: String,
    local: String,
    verdict: Verdict,
    note: String,
}

impl Row {
    fn new(item: &str, upstream: &str, local: &str, verdict: Verdict, note: &str) -> Self {
        Self {
            item: item.to_string(),
            upstream: upstream.to_string(),
            local: local.to_string(),
            verdict,
            note: note.to_string(),
        }
    }

    fn render(&self) -> String {
        format!(
            "| {} | {} | {} | **{}** | {} |",
            md_cell(&self.item),
            md_cell(&self.upstream),
            md_cell(&self.local),
            self.verdict.label(),
            md_cell(&self.note)
        )
    }
}

/// Markdown table cell: escape pipes, collapse newlines, truncate long
/// values (the report carries field data, never corpus bulk).
fn md_cell(value: &str) -> String {
    let flat = value.replace('|', "\\|").replace('\n', " ");
    if flat.chars().count() > 160 {
        let head: String = flat.chars().take(70).collect();
        let tail: String = flat.chars().skip(flat.chars().count() - 60).collect();
        format!("{head}…{tail}")
    } else {
        flat
    }
}

// ---------------------------------------------------------------------------
// HTTP + MCP plumbing (ureq — the allowlist's one HTTP client)
// ---------------------------------------------------------------------------

struct McpReply {
    text: String,
    is_error: bool,
    session_id: Option<String>,
}

fn mcp_headers(req: ureq::Request) -> ureq::Request {
    req.set("Content-Type", "application/json")
        .set("Accept", "application/json, text/event-stream")
        .set("User-Agent", UA)
}

/// One stateless tools/call against the given endpoint. Asserts (via the
/// returned session_id) that no session was issued; the caller treats a
/// Some() as a structural failure.
fn mcp_call(endpoint: &str, tool: &str, arguments: Value) -> Result<McpReply, String> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": tool, "arguments": arguments},
    });
    let response = mcp_headers(ureq::post(endpoint))
        .timeout(Duration::from_secs(180))
        .send_string(&body.to_string())
        .map_err(|e| format!("{tool} @ {endpoint}: {e}"))?;
    let session_id = response
        .header("mcp-session-id")
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let content_type = response.header("content-type").unwrap_or("").to_string();
    let raw = response
        .into_string()
        .map_err(|e| format!("{tool} @ {endpoint}: body read failed: {e}"))?;
    // The streamable-HTTP transport answers with SSE for plain requests;
    // pull the data: line, else parse the raw JSON.
    let payload = if content_type.contains("text/event-stream") {
        raw.lines()
            .find_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .ok_or_else(|| format!("{tool}: SSE response carried no data: line"))?
            .to_string()
    } else {
        raw
    };
    let envelope: Value = serde_json::from_str(&payload)
        .map_err(|e| format!("{tool}: unparseable JSON-RPC envelope: {e}"))?;
    if let Some(error) = envelope.get("error") {
        return Err(format!("{tool}: JSON-RPC error: {error}"));
    }
    let result = &envelope["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .ok_or_else(|| format!("{tool}: result carried no text content block"))?
        .to_string();
    let is_error = result["isError"].as_bool().unwrap_or(false);
    Ok(McpReply {
        text,
        is_error,
        session_id,
    })
}

fn http_get(endpoint: &str) -> Result<(u16, Vec<u8>, Option<String>), String> {
    let response = ureq::get(endpoint)
        .set("User-Agent", UA)
        .timeout(Duration::from_secs(600))
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("HTTP {code} from {endpoint}"),
            other => format!("GET {endpoint}: {other}"),
        })?;
    let code = response.status();
    let mut bytes = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("GET {endpoint}: body read failed: {e}"))?;
    let sha = if code == 200 {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(&bytes);
        Some(digest.iter().map(|b| format!("{b:02x}")).collect())
    } else {
        None
    };
    Ok((code, bytes, sha))
}

/// Public Vault page URL for a publication id — same construction rule
/// the tool layer implements (verified against upstream 2026-12-12:
/// field-manual-vault/navedtra-14027-1998-10 for the id
/// navedtra_14027_1998-10).
fn vault_url(id: &str) -> String {
    format!(
        "https://www.trex-arms.com/field-manual-vault/{}",
        id.to_ascii_lowercase().replace('_', "-")
    )
}

// ---------------------------------------------------------------------------
// Corpus model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct CiteLine {
    /// The upstream line verbatim (report provenance).
    raw: String,
    designation: String,
    title: Option<String>,
    count: u64,
    /// Some() when the target is held in the Vault ("; id X" in the line).
    target_id: Option<String>,
    url: Option<String>,
    held: bool,
    /// Cited-by lines only: the citing publication's id.
    source_id: Option<String>,
}

#[derive(Clone, Debug)]
struct CorpusPub {
    id: String,
    designation: String,
    title: String,
    edition_date: String,
    status: String,
    branch: String,
    pub_type: String,
    collection: String,
    family: String,
    group: String,
    md_url: String,
    md_bytes: Vec<u8>,
    sha256_md: String,
    /// Corpus-relative zip path: MD/<family-slug>/<id>.zip
    zip_rel: String,
    /// index.csv md_path: <zip_rel>/<id>.md
    md_path: String,
    cites: Vec<CiteLine>,
    cited_by: Vec<CiteLine>,
    cited_by_count: usize,
    fetched_at: String,
}

fn frontmatter_of(bytes: &[u8]) -> BTreeMap<String, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = BTreeMap::new();
    let Some(body) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return out;
    };
    let mut scan = body;
    while let Some(nl) = scan.find('\n') {
        let line = &scan[..nl];
        scan = &scan[nl + 1..];
        let trimmed = line.trim_end_matches('\r');
        if trimmed == "---" {
            break;
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            out.insert(key.trim().to_string(), value.to_string());
        }
    }
    out
}

/// One publication's upstream get_publication text, parsed to fields.
#[derive(Clone, Default, Debug)]
struct PubRecord {
    designation: String,
    title: String,
    id: Option<String>,
    edition: Option<String>,
    branch_line: Option<String>,
    proponent: Option<String>,
    distribution: Option<String>,
    purpose: Option<String>,
    vault_page: Option<String>,
    pdf: Option<String>,
    epub: Option<String>,
    cites_line: Option<String>,
    contents: Vec<String>,
    other_editions: Vec<String>,
}

fn parse_pub_record(text: &str) -> PubRecord {
    let mut rec = PubRecord::default();
    let mut section = String::new();
    for (idx, line) in text.lines().enumerate() {
        if idx == 0 {
            if let Some(rest) = line.strip_prefix("# ") {
                if let Some((desig, title)) = rest.split_once(": ") {
                    rec.designation = desig.to_string();
                    rec.title = title.to_string();
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("## ") {
            section = rest.trim().to_string();
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match section.as_str() {
            "Contents" => {
                if let Some(entry) = trimmed.strip_prefix("- ") {
                    rec.contents.push(entry.to_string());
                }
            }
            "Other editions" => {
                if let Some(entry) = trimmed.strip_prefix("- ") {
                    rec.other_editions.push(entry.to_string());
                }
            }
            _ => {
                if let Some(rest) = trimmed.strip_prefix("id: ") {
                    rec.id = Some(rest.to_string());
                } else if let Some(rest) = trimmed.strip_prefix("Edition: ") {
                    rec.edition = Some(rest.to_string());
                } else if let Some(rest) = trimmed.strip_prefix("Proponent: ") {
                    rec.proponent = Some(rest.to_string());
                } else if let Some(rest) = trimmed.strip_prefix("Distribution: ") {
                    rec.distribution = Some(rest.to_string());
                } else if let Some(rest) = trimmed.strip_prefix("Purpose: ") {
                    rec.purpose = Some(rest.to_string());
                } else if let Some(rest) = trimmed.strip_prefix("Vault page: ") {
                    rec.vault_page = Some(rest.to_string());
                } else if let Some(rest) = trimmed.strip_prefix("PDF: ") {
                    rec.pdf = Some(rest.to_string());
                } else if let Some(rest) = trimmed.strip_prefix("EPUB: ") {
                    rec.epub = Some(rest.to_string());
                } else if trimmed.starts_with("Cites ") {
                    rec.cites_line = Some(trimmed.to_string());
                } else if rec.edition.is_some()
                    && rec.branch_line.is_none()
                    && !trimmed.starts_with("##")
                {
                    // The branch/pub_type(/pages) line sits right after Edition.
                    rec.branch_line = Some(trimmed.to_string());
                }
            }
        }
    }
    rec
}

/// One publication's upstream get_citations text, parsed.
struct Citations {
    cites: Vec<CiteLine>,
    cited_by: Vec<CiteLine>,
    cites_count: usize,
    cited_by_count: usize,
}

fn parse_cite_line(raw: &str) -> Option<CiteLine> {
    let rest = raw.strip_prefix("- ")?;
    // Cited-by shape: "- DESIG: TITLE (id SOURCE) URL"
    if let Some(paren) = rest.find(" (id ") {
        let prefix = &rest[..paren];
        let after = &rest[paren + 1..]; // "(id SOURCE) URL..."
        let close = after.find(')')?;
        let source_id = after["(id ".len()..close].to_string();
        let tail = after[close + 1..].trim();
        let (designation, title) = split_desig_title(prefix);
        return Some(CiteLine {
            raw: raw.to_string(),
            designation,
            title,
            count: 1,
            target_id: None,
            url: if tail.is_empty() {
                None
            } else {
                Some(tail.to_string())
            },
            held: true,
            source_id: Some(source_id),
        });
    }
    // Cites shape: "- [DESIG: TITLE ](cited Nx; ...)"
    let paren = rest.find(" (cited ")?;
    let prefix = &rest[..paren];
    let after = &rest[paren + 1..]; // "(cited Nx; ..."
    let close = after.find(')')?;
    let inner = &after["(cited ".len()..close];
    let tail = after[close + 1..].trim();
    let (designation, title) = split_desig_title(prefix);
    // The count token leads the inner text in BOTH shapes — held
    // ("3x; id fm_3-0_2025-03") and unheld ("2x; not in the Vault").
    // Parse it outside the held branch: the old code took the count
    // only via "; id ", mirroring unheld mentions as 0 (run 2026-12-13:
    // navedtra's TM 5-811-1 rendered "cited 0x" against upstream
    // "cited 2x", and adp_1's AR 840-10 sank below the 1x entries in
    // the count sort).
    let head = inner.split(';').next().unwrap_or_default();
    let count = head
        .trim()
        .trim_end_matches('x')
        .trim()
        .parse()
        .unwrap_or(0);
    let held = !inner.contains("not in the Vault");
    let target_id = if held {
        inner
            .split_once("; id ")
            .map(|(_, id)| id.trim().to_string())
    } else {
        None
    };
    Some(CiteLine {
        raw: raw.to_string(),
        designation,
        title,
        count,
        target_id,
        url: if tail.is_empty() {
            None
        } else {
            Some(tail.to_string())
        },
        held,
        source_id: None,
    })
}

fn split_desig_title(prefix: &str) -> (String, Option<String>) {
    match prefix.split_once(": ") {
        Some((desig, title)) if !desig.is_empty() && !title.is_empty() => {
            (desig.to_string(), Some(title.to_string()))
        }
        _ => (prefix.to_string(), None),
    }
}

fn parse_citations(text: &str) -> Citations {
    let mut cites = Vec::new();
    let mut cited_by = Vec::new();
    let mut cites_count = 0;
    let mut cited_by_count = 0;
    let mut section = String::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## Cites (") {
            cites_count = rest.trim_end_matches(')').trim().parse().unwrap_or(0);
            section = "cites".to_string();
            continue;
        }
        if let Some(rest) = line.strip_prefix("## Cited by (") {
            cited_by_count = rest.trim_end_matches(')').trim().parse().unwrap_or(0);
            section = "cited_by".to_string();
            continue;
        }
        if line.starts_with("## ") {
            section = String::new();
            continue;
        }
        if !line.starts_with("- ") {
            continue;
        }
        match (section.as_str(), parse_cite_line(line)) {
            ("cites", Some(entry)) => cites.push(entry),
            ("cited_by", Some(entry)) => cited_by.push(entry),
            _ => {}
        }
    }
    Citations {
        cites,
        cited_by,
        cites_count,
        cited_by_count,
    }
}

// ---------------------------------------------------------------------------
// Corpus acquisition (network — this binary only)
// ---------------------------------------------------------------------------

fn md_url_from_pdf(pdf: &str) -> Option<String> {
    let md = pdf.replace("/pdf/", "/md/");
    let md = md.strip_suffix(".pdf")?;
    Some(format!("{md}.md"))
}

fn fetch_pub_record(id: &str) -> Result<(String, PubRecord), String> {
    let reply = mcp_call(UPSTREAM_MCP, "get_publication", json!({"id": id}))
        .map_err(|e| format!("get_publication {id}: {e}"))?;
    if reply.session_id.is_some() {
        return Err(format!(
            "get_publication {id}: upstream issued a session id — statelessness broken"
        ));
    }
    if reply.is_error {
        return Err(format!(
            "get_publication {id}: upstream answered isError: {}",
            reply.text
        ));
    }
    let record = parse_pub_record(&reply.text);
    if record.id.as_deref() != Some(id) {
        return Err(format!(
            "get_publication {id}: record id mismatch: {:?}",
            record.id
        ));
    }
    Ok((reply.text, record))
}

fn fetch_citations(id: &str) -> Result<(String, Citations), String> {
    let reply = mcp_call(UPSTREAM_MCP, "get_citations", json!({"id": id}))
        .map_err(|e| format!("get_citations {id}: {e}"))?;
    if reply.session_id.is_some() {
        return Err(format!("get_citations {id}: upstream issued a session id"));
    }
    if reply.is_error {
        return Err(format!(
            "get_citations {id}: upstream answered isError: {}",
            reply.text
        ));
    }
    let text = reply.text;
    Ok((text.clone(), parse_citations(&text)))
}

/// Fetch one publication end-to-end: record + loose MD + citations.
/// A missing MD (404) is an Err carrying the status — the caller moves to
/// the next candidate and the report records the attempt.
fn fetch_pub(id: &str) -> Result<CorpusPub, String> {
    let (_record_text, record) = fetch_pub_record(id)?;
    let pdf = record
        .pdf
        .as_deref()
        .ok_or_else(|| format!("get_publication {id}: no PDF: line — cannot derive the MD URL"))?;
    let md_url =
        md_url_from_pdf(pdf).ok_or_else(|| format!("PDF URL is not a .pdf path: {pdf}"))?;
    let (code, bytes, sha) = http_get(&md_url).map_err(|e| format!("MD fetch {id}: {e}"))?;
    if code != 200 {
        return Err(format!("MD fetch {id}: HTTP {code} from {md_url}"));
    }
    let sha256_md = sha.ok_or_else(|| format!("MD fetch {id}: no sha256"))?;
    let front = frontmatter_of(&bytes);
    if front.get("id").map(String::as_str) != Some(id) {
        return Err(format!(
            "MD {id}: frontmatter id {:?} does not match the requested id",
            front.get("id")
        ));
    }
    let (_citations_text, citations) = fetch_citations(id)?;
    let family_slug = slug(front.get("family").map(String::as_str).unwrap_or("general"));
    let zip_rel = format!("MD/{family_slug}/{id}.zip");
    Ok(CorpusPub {
        id: id.to_string(),
        designation: record.designation.clone(),
        title: record.title.clone(),
        edition_date: front.get("edition_date").cloned().unwrap_or_default(),
        status: front.get("status").cloned().unwrap_or_default(),
        branch: front.get("branch").cloned().unwrap_or_default(),
        pub_type: front.get("pub_type").cloned().unwrap_or_default(),
        collection: front.get("collection").cloned().unwrap_or_default(),
        family: front.get("family").cloned().unwrap_or_default(),
        group: front.get("group").cloned().unwrap_or_default(),
        md_url,
        md_bytes: bytes,
        sha256_md,
        zip_rel: zip_rel.clone(),
        md_path: format!("{zip_rel}/{id}.md"),
        cites: citations.cites,
        cited_by: citations.cited_by,
        cited_by_count: citations.cited_by_count,
        fetched_at: utc_timestamp(),
    })
}

fn slug(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "general".to_string()
    } else {
        out.to_ascii_lowercase()
    }
}

/// Search for browse candidates: ids in result order.
fn browse_ids(branch: &str, page: u32) -> Result<Vec<String>, String> {
    let reply = mcp_call(
        UPSTREAM_MCP,
        "search_vault",
        json!({"branch": branch, "page": page}),
    )
    .map_err(|e| format!("search_vault browse {branch}/{page}: {e}"))?;
    if reply.session_id.is_some() {
        return Err("upstream issued a session id".to_string());
    }
    if reply.is_error {
        return Err(format!("browse isError: {}", reply.text));
    }
    Ok(reply
        .text
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .map(|rest| rest.split_whitespace().next().unwrap_or("").to_string())
        .filter(|id| !id.is_empty())
        .collect())
}

/// The corpus: the audit publication plus at least two more, found by
/// deterministic browse (branch order fixed, page 1, candidates in result
/// order) and fetched through the loose MD pattern.
fn build_corpus(fresh: bool, runtime_root: &Path) -> Result<(Vec<CorpusPub>, Vec<String>), String> {
    let corpus_dir = runtime_root.join("corpus");
    if !fresh && corpus_dir.join("index.csv").is_file() {
        // Reuse: the runtime corpus already exists (report says fetched-when).
        return Ok((
            Vec::new(),
            vec!["reused existing runtime corpus".to_string()],
        ));
    }
    let mut notes = Vec::new();
    let mut pubs: Vec<CorpusPub> = Vec::new();

    let audit = fetch_pub(AUDIT_PUB).map_err(|e| format!("audit publication: {e}"))?;
    notes.push(format!(
        "audit publication {} fetched live from {}",
        audit.id, audit.md_url
    ));
    pubs.push(audit);

    'branches: for branch in BROWSE_BRANCHES {
        if pubs.len() >= 3 {
            break;
        }
        let ids = match browse_ids(branch, 1) {
            Ok(ids) => ids,
            Err(error) => {
                notes.push(format!("browse {branch}: {error}"));
                continue;
            }
        };
        for id in ids.into_iter().take(MAX_CANDIDATES_PER_BRANCH) {
            if pubs.len() >= 3 {
                break 'branches;
            }
            if pubs.iter().any(|p| p.id == id) {
                continue;
            }
            match fetch_pub(&id) {
                Ok(pub_) => {
                    notes.push(format!("{} fetched from {}", pub_.id, pub_.md_url));
                    pubs.push(pub_);
                }
                Err(error) => notes.push(format!("candidate {id}: {error}")),
            }
        }
    }

    if pubs.len() < 3 {
        return Err(format!(
            "corpus incomplete: {} publications fetched (need >= 3) — notes: {}",
            pubs.len(),
            notes.join("; ")
        ));
    }
    write_corpus(&corpus_dir, &pubs)?;
    Ok((pubs, notes))
}

/// Write the harness corpus: MD zips + synthesized index.csv + mirrored
/// citation-map CSVs + a provenance record (the report's corpus table and
/// `--skip-upstream` reuse read it).
fn write_corpus(corpus_dir: &Path, pubs: &[CorpusPub]) -> Result<(), String> {
    fs::create_dir_all(corpus_dir).map_err(|e| format!("corpus dir: {e}"))?;
    for pub_ in pubs {
        let zip_path = corpus_dir.join(&pub_.zip_rel);
        if let Some(parent) = zip_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("zip parent: {e}"))?;
        }
        let file = fs::File::create(&zip_path).map_err(|e| format!("zip create: {e}"))?;
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer
            .start_file(format!("{}.md", pub_.id), options)
            .map_err(|e| format!("zip start_file: {e}"))?;
        writer
            .write_all(&pub_.md_bytes)
            .map_err(|e| format!("zip write: {e}"))?;
        writer.finish().map_err(|e| format!("zip finish: {e}"))?;
    }

    // index.csv — synthesized from the fetched frontmatter + record fields
    // (the torrent's index.csv is 404 over loose HTTPS; sha256_md is the
    // hash of the fetched bytes, verified live by the daemon's verify gate).
    let index_path = corpus_dir.join("index.csv");
    let mut writer = csv::Writer::from_path(&index_path).map_err(|e| format!("index.csv: {e}"))?;
    writer
        .write_record([
            "id",
            "designation",
            "title",
            "edition_date",
            "status",
            "collection",
            "branch",
            "pub_type",
            "family",
            "group",
            "md_path",
            "sha256_md",
        ])
        .map_err(|e| format!("index.csv header: {e}"))?;
    for pub_ in pubs {
        writer
            .write_record([
                pub_.id.as_str(),
                pub_.designation.as_str(),
                pub_.title.as_str(),
                pub_.edition_date.as_str(),
                pub_.status.as_str(),
                pub_.collection.as_str(),
                pub_.branch.as_str(),
                pub_.pub_type.as_str(),
                pub_.family.as_str(),
                pub_.group.as_str(),
                pub_.md_path.as_str(),
                pub_.sha256_md.as_str(),
            ])
            .map_err(|e| format!("index.csv row: {e}"))?;
    }
    writer
        .flush()
        .map_err(|e| format!("index.csv flush: {e}"))?;

    // citation-map mirror — from the upstream get_citations responses.
    let map_dir = corpus_dir.join("citation-map");
    fs::create_dir_all(&map_dir).map_err(|e| format!("citation-map dir: {e}"))?;

    let mut nodes: Vec<Vec<String>> = Vec::new();
    let mut seen_nodes: HashSet<String> = HashSet::new();
    let mut edges: Vec<Vec<String>> = Vec::new();
    // Dedupe key = the full (source, designation, target) triple: the
    // cites pass and the cited-by pass describe the same fact from
    // opposite sides, and a two-field key let a corpus-internal pair be
    // stored twice (run 2026-12-13: adp_1-01→ADP 1 mirrored as 1x + 2x,
    // and the tool's mention sum floated it to "cited 3x" against the
    // upstream 2x).
    let mut seen_edges: HashSet<(String, String, String)> = HashSet::new();

    // Pass 1: every corpus publication's own row FIRST — its mirrored
    // cited-by count must survive (run 2026-12-13: first-wins dedupe let a
    // citing publication's reference row pin adp_1-01's count at 0 while
    // upstream said 83).
    for pub_ in pubs {
        push_node(
            &mut nodes,
            &mut seen_nodes,
            vec![
                pub_.id.clone(),
                "publication".to_string(),
                pub_.designation.clone(),
                pub_.title.clone(),
                "true".to_string(),
                pub_.cited_by_count.to_string(),
                vault_url(&pub_.id),
            ],
        );
    }
    // Pass 2a: every publication's CITES list first — these edges carry
    // the true mention counts, and the cited-by pass below skips pairs
    // they already recorded.
    for pub_ in pubs {
        for line in &pub_.cites {
            // Cited target: a designation row (node key = the cited
            // designation; the tool layer looks titles/urls up by it).
            push_node(
                &mut nodes,
                &mut seen_nodes,
                vec![
                    line.designation.clone(),
                    "designation".to_string(),
                    line.designation.clone(),
                    line.title.clone().unwrap_or_default(),
                    if line.held { "true" } else { "false" }.to_string(),
                    "0".to_string(),
                    line.url.clone().unwrap_or_default(),
                ],
            );
            let target = line.target_id.clone().unwrap_or_default();
            let edge_key = (pub_.id.clone(), line.designation.clone(), target.clone());
            if seen_edges.insert(edge_key) {
                edges.push(vec![
                    pub_.id.clone(),
                    line.designation.clone(),
                    target,
                    line.count.to_string(),
                ]);
            }
        }
    }
    // Pass 2b: cited-by lists. Node rows still land for every citing
    // publication (the cited-by render needs them), but an edge whose
    // (source, designation, target) triple the cites side already
    // recorded is skipped — the cited-by placeholder's mentions=1 must
    // not dilute the true count.
    for pub_ in pubs {
        for line in &pub_.cited_by {
            let Some(source_id) = line.source_id.clone() else {
                continue;
            };
            push_node(
                &mut nodes,
                &mut seen_nodes,
                vec![
                    source_id.clone(),
                    "publication".to_string(),
                    line.designation.clone(),
                    line.title.clone().unwrap_or_default(),
                    "true".to_string(),
                    "0".to_string(),
                    line.url.clone().unwrap_or_else(|| vault_url(&source_id)),
                ],
            );
            let edge_key = (source_id.clone(), pub_.designation.clone(), pub_.id.clone());
            if seen_edges.insert(edge_key) {
                edges.push(vec![
                    source_id,
                    pub_.designation.clone(),
                    pub_.id.clone(),
                    "1".to_string(),
                ]);
            }
        }
    }

    let nodes_path = map_dir.join("nodes.csv");
    let mut writer = csv::Writer::from_path(&nodes_path).map_err(|e| format!("nodes.csv: {e}"))?;
    writer
        .write_record([
            "node",
            "kind",
            "designation",
            "title",
            "held",
            "cited_by_count",
            "vault_url",
        ])
        .map_err(|e| format!("nodes.csv header: {e}"))?;
    for row in &nodes {
        let cells: Vec<&str> = row.iter().map(String::as_str).collect();
        writer
            .write_record(cells)
            .map_err(|e| format!("nodes.csv row: {e}"))?;
    }
    writer
        .flush()
        .map_err(|e| format!("nodes.csv flush: {e}"))?;

    let edges_path = map_dir.join("edges.csv");
    let mut writer = csv::Writer::from_path(&edges_path).map_err(|e| format!("edges.csv: {e}"))?;
    writer
        .write_record(["source_id", "cited_designation", "target_id", "mentions"])
        .map_err(|e| format!("edges.csv header: {e}"))?;
    for row in &edges {
        let cells: Vec<&str> = row.iter().map(String::as_str).collect();
        writer
            .write_record(cells)
            .map_err(|e| format!("edges.csv row: {e}"))?;
    }
    writer
        .flush()
        .map_err(|e| format!("edges.csv flush: {e}"))?;

    // Provenance record (report corpus table + --skip-upstream reuse).
    let records: Vec<Value> = pubs
        .iter()
        .map(|pub_| {
            json!({
                "id": pub_.id,
                "designation": pub_.designation,
                "title": pub_.title,
                "branch": pub_.branch,
                "edition_date": pub_.edition_date,
                "md_url": pub_.md_url,
                "sha256_md": pub_.sha256_md,
                "bytes": pub_.md_bytes.len(),
                "fetched_at": pub_.fetched_at,
            })
        })
        .collect();
    fs::write(
        corpus_dir.join("PROVENANCE.json"),
        serde_json::to_string_pretty(&records).unwrap_or_else(|_| "[]".to_string()),
    )
    .map_err(|e| format!("PROVENANCE.json: {e}"))?;
    Ok(())
}

fn push_node(nodes: &mut Vec<Vec<String>>, seen: &mut HashSet<String>, row: Vec<String>) {
    if seen.insert(row[0].clone()) {
        nodes.push(row);
    }
}

// ---------------------------------------------------------------------------
// Daemon orchestration
// ---------------------------------------------------------------------------

struct Daemon {
    child: Child,
    base_url: String,
    log_path: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_daemon(options: &Options) -> Result<Daemon, String> {
    let data_dir = options.runtime_root.join("data");
    fs::create_dir_all(&data_dir).map_err(|e| format!("data dir: {e}"))?;
    let corpus_dir = options.runtime_root.join("corpus");
    let config = format!(
        "corpus_path = {}\nmanagement = \"tui\"\nfamilies = []\nsearch_mode = \"fts5\"\n\n[model]\nbase_url = \"\"\nmodel = \"\"\napi_key = \"\"\n\n[mcp]\nbind = \"127.0.0.1\"\nport = {}\nauth_token = \"\"\n",
        toml_string(&corpus_dir.display().to_string()),
        options.port
    );
    fs::write(data_dir.join("config.toml"), config).map_err(|e| format!("config.toml: {e}"))?;

    let log_path = options.runtime_root.join("daemon.log");
    let log = fs::File::create(&log_path).map_err(|e| format!("daemon.log: {e}"))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("daemon.log clone: {e}"))?;
    let child = Command::new(&options.vtrex_bin)
        .arg("serve")
        .env("VTREX_DATA_DIR", &data_dir)
        .env("VTREX_LISTEN_ADDR", format!("127.0.0.1:{}", options.port))
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .map_err(|e| format!("spawn {}: {e}", options.vtrex_bin.display()))?;

    let base_url = format!("http://127.0.0.1:{}", options.port);
    for _ in 0..60 {
        if let Ok(response) = ureq::get(&format!("{base_url}/healthz"))
            .timeout(Duration::from_secs(2))
            .call()
        {
            if response.status() == 200 {
                return Ok(Daemon {
                    child,
                    base_url,
                    log_path,
                });
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(format!(
        "daemon never became ready at {base_url} — see {}",
        log_path.display()
    ))
}

fn toml_string(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// POST one control action and poll /api/status until it finishes.
fn run_action(daemon: &Daemon, action: &str) -> Result<String, String> {
    let endpoint = format!("{}/api/{action}", daemon.base_url);
    let response = ureq::post(&endpoint)
        .timeout(Duration::from_secs(30))
        .call()
        .map_err(|e| format!("POST /api/{action}: {e}"))?;
    let code = response.status();
    if code == 409 {
        return Err(format!("/api/{action}: 409 — an action is already running"));
    }
    if code != 202 {
        return Err(format!("/api/{action}: HTTP {code} (expected 202)"));
    }
    for _ in 0..600 {
        let status_raw = ureq::get(&format!("{}/api/status", daemon.base_url))
            .timeout(Duration::from_secs(10))
            .call()
            .map_err(|e| format!("GET /api/status: {e}"))?
            .into_string()
            .map_err(|e| format!("GET /api/status: body read: {e}"))?;
        let status: Value = serde_json::from_str(&status_raw)
            .map_err(|e| format!("GET /api/status: bad JSON: {e}"))?;
        let phase = status["action"]["phase"].as_str().unwrap_or("");
        let message = status["action"]["message"]
            .as_str()
            .unwrap_or("")
            .to_string();
        match phase {
            "done" => return Ok(message),
            "failed" => return Err(message),
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    }
    Err(format!("/api/{action}: timed out waiting for completion"))
}

// ---------------------------------------------------------------------------
// Local/upstream calls + comparison
// ---------------------------------------------------------------------------

fn call_local(daemon: &Daemon, tool: &str, arguments: Value) -> Result<McpReply, String> {
    mcp_call(&format!("{}/mcp", daemon.base_url), tool, arguments)
}

fn call_upstream(tool: &str, arguments: Value) -> Result<McpReply, String> {
    mcp_call(UPSTREAM_MCP, tool, arguments)
}

/// Parse a read_publication answer: heading, chars line, body, meta.
struct ReadFrame {
    heading: String,
    start: Option<u64>,
    end: Option<u64>,
    total: Option<u64>,
    body: String,
    meta: String,
}

fn parse_read_frame(text: &str) -> Result<ReadFrame, String> {
    let mut lines = text.lines();
    let heading = lines.next().ok_or("empty read answer")?.to_string();
    let chars = lines
        .next()
        .ok_or("read answer without a Characters line")?
        .to_string();
    let rest: Vec<&str> = lines.collect();
    // Meta = last non-empty line; body = everything between, blank-trimmed.
    let mut meta_idx = None;
    for (idx, line) in rest.iter().enumerate().rev() {
        let trimmed = line.trim();
        if trimmed.starts_with("Continue with start:") || trimmed == "End of the publication." {
            meta_idx = Some(idx);
            break;
        }
    }
    let meta_idx = meta_idx.ok_or("read answer without a continue/end meta line")?;
    let body = rest[..meta_idx].join("\n");
    let body = body.trim_matches(|c| c == '\n' || c == '\r').to_string();
    let meta = rest[meta_idx].trim().to_string();

    // "Characters 0 to 11,881 of 655,091.  Vault page: ..."
    let after_chars = chars.trim_start_matches("Characters ");
    let strip_commas = |v: &str| v.replace(',', "");
    let start = after_chars
        .split(" to ")
        .next()
        .and_then(|v| strip_commas(v.trim()).parse::<u64>().ok());
    let after_to = after_chars.split(" to ").nth(1).unwrap_or("");
    let (end_str, total_str) = match after_to.split_once(" of ") {
        Some((end, total)) => (end, total.split_whitespace().next().unwrap_or("")),
        None => (after_to, ""),
    };
    Ok(ReadFrame {
        heading,
        start,
        end: strip_commas(end_str).parse().ok(),
        total: strip_commas(total_str.trim_end_matches('.')).parse().ok(),
        body,
        meta,
    })
}

fn parse_search(text: &str) -> (String, Vec<String>) {
    let header = text.lines().next().unwrap_or("").to_string();
    let ids: Vec<String> = text
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .map(|rest| rest.split_whitespace().next().unwrap_or("").to_string())
        .filter(|id| !id.is_empty())
        .collect();
    (header, ids)
}

fn compare_get_publication(local: &str, upstream: &str, rows: &mut Vec<Row>) -> bool {
    let l = parse_pub_record(local);
    let u = parse_pub_record(upstream);
    let mut ok = true;

    let heading_same = l.designation == u.designation && l.title == u.title;
    rows.push(Row::new(
        "get_publication heading",
        &format!("# {}: {}", u.designation, u.title),
        &format!("# {}: {}", l.designation, l.title),
        if heading_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if heading_same {
            ""
        } else {
            "heading fields differ"
        },
    ));
    ok &= heading_same;

    for (name, lval, uval) in [
        (
            "id",
            l.id.as_deref().unwrap_or(""),
            u.id.as_deref().unwrap_or(""),
        ),
        (
            "Edition",
            l.edition.as_deref().unwrap_or(""),
            u.edition.as_deref().unwrap_or(""),
        ),
        (
            "Vault page",
            l.vault_page.as_deref().unwrap_or(""),
            u.vault_page.as_deref().unwrap_or(""),
        ),
        (
            "Distribution",
            l.distribution.as_deref().unwrap_or(""),
            u.distribution.as_deref().unwrap_or(""),
        ),
        (
            "Cites line",
            l.cites_line.as_deref().unwrap_or(""),
            u.cites_line.as_deref().unwrap_or(""),
        ),
    ] {
        rows.push(Row::new(
            &format!("get_publication {name}"),
            uval,
            lval,
            verdict_for_strict(name, lval, uval),
            note_for(name, lval, uval),
        ));
    }
    ok &= strict_fields_match(&l, &u);

    // Branch/pub_type/pages line: local omits the page count (documented
    // divergence — the MD carries no page markers).
    let lbranch = l.branch_line.clone().unwrap_or_default();
    let ubranch = u.branch_line.clone().unwrap_or_default();
    let branch_ok = lbranch == ubranch
        || ubranch
            .strip_suffix(|c: char| c.is_ascii_digit())
            .map(|prefix| lbranch == prefix.trim_end_matches(", "))
            .unwrap_or(false)
        || (ubranch.starts_with(&lbranch) && !lbranch.is_empty());
    rows.push(Row::new(
        "get_publication branch/pub_type/pages",
        &ubranch,
        &lbranch,
        if branch_ok {
            Verdict::Match
        } else {
            Verdict::Divergence
        },
        if lbranch == ubranch {
            ""
        } else {
            "local omits the page count (MD has no page markers — documented divergence)"
        },
    ));
    if !branch_ok {
        ok = false;
    }

    // Proponent: expected divergence category (frontmatter-driven; the
    // card lists proponent among the expected divergences).
    match (&l.proponent, &u.proponent) {
        (Some(lp), Some(up)) => {
            let same = lp == up;
            rows.push(Row::new(
                "get_publication Proponent",
                up,
                lp,
                if same {
                    Verdict::Match
                } else {
                    Verdict::Divergence
                },
                if same {
                    ""
                } else {
                    "proponent text differs (expected-divergence category)"
                },
            ));
        }
        (None, Some(up)) => {
            rows.push(Row::new(
                "get_publication Proponent",
                up,
                "(absent locally)",
                Verdict::Divergence,
                "proponent is an expected divergence (frontmatter-driven; local MD may not carry it)",
            ));
        }
        (Some(lp), None) => {
            rows.push(Row::new(
                "get_publication Proponent",
                "(absent upstream)",
                lp,
                Verdict::Divergence,
                "local carries a proponent upstream does not show",
            ));
        }
        (None, None) => {}
    }

    // Purpose: upstream joins multiple PREFACE paragraphs; the local
    // mirror extracts the first paragraph under the anchor heading.
    match (&l.purpose, &u.purpose) {
        (Some(lp), Some(up)) if lp == up => {
            rows.push(Row::new(
                "get_publication Purpose",
                up,
                lp,
                Verdict::Match,
                "",
            ));
        }
        (Some(lp), Some(up)) => {
            let related = up.starts_with(lp)
                || lp.starts_with(up)
                || lp.split_whitespace().take(8).collect::<Vec<_>>().join(" ")
                    == up.split_whitespace().take(8).collect::<Vec<_>>().join(" ");
            rows.push(Row::new(
                "get_publication Purpose",
                up,
                lp,
                Verdict::Divergence,
                if related {
                    "upstream joins multiple PREFACE paragraphs; the local mirror takes the first paragraph (documented data divergence)"
                } else {
                    "purpose text differs (documented data divergence)"
                },
            ));
        }
        (None, Some(up)) => {
            rows.push(Row::new(
                "get_publication Purpose",
                up,
                "(absent locally)",
                Verdict::Divergence,
                "local MD carries no anchor-heading paragraph to extract (documented data divergence)",
            ));
        }
        (Some(lp), None) => {
            rows.push(Row::new(
                "get_publication Purpose",
                "(absent upstream)",
                lp,
                Verdict::Divergence,
                "local carries a purpose upstream does not show",
            ));
        }
        (None, None) => {}
    }

    // PDF/EPUB links: local derives them from the fetched frontmatter.
    for (name, lval, uval) in [
        (
            "PDF",
            l.pdf.as_deref().unwrap_or(""),
            u.pdf.as_deref().unwrap_or(""),
        ),
        (
            "EPUB",
            l.epub.as_deref().unwrap_or(""),
            u.epub.as_deref().unwrap_or(""),
        ),
    ] {
        if lval.is_empty() && uval.is_empty() {
            continue;
        }
        let same = lval == uval;
        rows.push(Row::new(
            &format!("get_publication {name} link"),
            uval,
            if lval.is_empty() {
                "(absent locally)"
            } else {
                lval
            },
            if same {
                Verdict::Match
            } else {
                Verdict::Divergence
            },
            if same {
                ""
            } else {
                "link text differs (frontmatter-derived vs upstream metadata)"
            },
        ));
    }

    // Contents: heading-derived locally (no page numbers), PDF-page-derived
    // upstream — an expected divergence by construction.
    let toc_ok = !l.contents.is_empty() && !u.contents.is_empty();
    rows.push(Row::new(
        "get_publication Contents",
        &format!("{} entries (PDF page numbers)", u.contents.len()),
        &format!("{} entries (heading-derived, no page numbers)", l.contents.len()),
        if toc_ok { Verdict::Divergence } else { Verdict::Mismatch },
        if toc_ok {
            "expected divergence: local TOC is heading-derived without page numbers (MD carries no page markers); entry sets inherently differ"
        } else {
            "a Contents section is missing on one side"
        },
    ));
    if !toc_ok {
        ok = false;
    }

    // Other editions: presence compared; content noted as subset-limited.
    let l_other = !l.other_editions.is_empty();
    let u_other = !u.other_editions.is_empty();
    if l_other || u_other {
        let same = l_other == u_other;
        let u_disp = if u_other {
            format!("{} entries", u.other_editions.len())
        } else {
            "(none)".to_string()
        };
        let l_disp = if l_other {
            format!("{} entries", l.other_editions.len())
        } else {
            "(none)".to_string()
        };
        rows.push(Row::new(
            "get_publication Other editions",
            &u_disp,
            &l_disp,
            if same {
                Verdict::Match
            } else {
                Verdict::Divergence
            },
            if same {
                ""
            } else {
                "the local corpus is a subset — editions outside it are unknown locally"
            },
        ));
    }
    ok
}

fn verdict_for_strict(name: &str, lval: &str, uval: &str) -> Verdict {
    if lval == uval {
        return Verdict::Match;
    }
    match name {
        // Frontmatter-derived text vs upstream metadata: data divergence.
        "Distribution" => Verdict::Divergence,
        // id/Edition/Vault page/Cites-line differences are structural:
        // the mirror must reproduce them.
        _ => Verdict::Mismatch,
    }
}

fn note_for(name: &str, lval: &str, uval: &str) -> &'static str {
    if lval == uval {
        ""
    } else {
        match name {
            "Distribution" => "distribution text differs (frontmatter-derived)",
            "Cites line" => "citation counts differ from upstream",
            _ => "field differs or is missing",
        }
    }
}

fn strict_fields_match(l: &PubRecord, u: &PubRecord) -> bool {
    l.id == u.id
        && l.edition == u.edition
        && l.vault_page == u.vault_page
        && !l.id.as_deref().unwrap_or("").is_empty()
}

fn compare_read(local: &str, upstream: &str, variant: &str, rows: &mut Vec<Row>) -> bool {
    let (lf, uf) = match (parse_read_frame(local), parse_read_frame(upstream)) {
        (Ok(lf), Ok(uf)) => (lf, uf),
        (l, u) => {
            let note = match (l, u) {
                (Ok(_), Err(e)) => format!("local parsed; upstream parse failed: {e}"),
                (Err(e), Ok(_)) => format!("upstream parsed; local parse failed: {e}"),
                (Err(e1), Err(e2)) => format!("both parse failed: local {e1}; upstream {e2}"),
                (Ok(_), Ok(_)) => "unreachable: both frames parsed".to_string(),
            };
            rows.push(Row::new(
                &format!("read_publication [{variant}] frame"),
                "—",
                "—",
                Verdict::Mismatch,
                &note,
            ));
            return false;
        }
    };

    let mut ok = true;

    let heading_same = lf.heading == uf.heading;
    rows.push(Row::new(
        &format!("read_publication [{variant}] heading"),
        &uf.heading,
        &lf.heading,
        if heading_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if heading_same { "" } else { "headings differ" },
    ));
    ok &= heading_same;

    // TOTAL must match exactly: same bytes -> same normalized length.
    let total_same = lf.total == uf.total && lf.total.is_some();
    rows.push(Row::new(
        &format!("read_publication [{variant}] TOTAL"),
        &uf.total.map(|t| t.to_string()).unwrap_or_default(),
        &lf.total.map(|t| t.to_string()).unwrap_or_default(),
        if total_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if total_same {
            ""
        } else {
            "normalized totals differ — the MD bytes are not identical"
        },
    ));
    ok &= total_same;

    let start_same = lf.start == uf.start && lf.start.is_some();
    rows.push(Row::new(
        &format!("read_publication [{variant}] start"),
        &uf.start.map(|t| t.to_string()).unwrap_or_default(),
        &lf.start.map(|t| t.to_string()).unwrap_or_default(),
        if start_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if start_same {
            ""
        } else {
            "window start differs (read semantics are a parity target)"
        },
    ));
    ok &= start_same;

    let end_same = lf.end == uf.end && lf.end.is_some();
    rows.push(Row::new(
        &format!("read_publication [{variant}] end"),
        &uf.end.map(|t| t.to_string()).unwrap_or_default(),
        &lf.end.map(|t| t.to_string()).unwrap_or_default(),
        if end_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if end_same {
            ""
        } else {
            "window end differs (the ~12k line-backoff rule is a parity target)"
        },
    ));
    ok &= end_same;

    let body_same = lf.body == uf.body;
    rows.push(Row::new(
        &format!("read_publication [{variant}] body"),
        &format!("{} chars", uf.body.chars().count()),
        &format!("{} chars", lf.body.chars().count()),
        if body_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if body_same {
            ""
        } else {
            "window bodies differ byte-for-byte"
        },
    ));
    ok &= body_same;

    let meta_same = lf.meta == uf.meta;
    rows.push(Row::new(
        &format!("read_publication [{variant}] meta"),
        &uf.meta,
        &lf.meta,
        if meta_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if meta_same {
            ""
        } else {
            "continue/end meta differs"
        },
    ));
    ok &= meta_same;
    ok
}

fn compare_citations(local: &str, upstream: &str, rows: &mut Vec<Row>) -> bool {
    let l = parse_citations(local);
    let u = parse_citations(upstream);
    let mut ok = true;

    let cites_same = l.cites_count == u.cites_count;
    rows.push(Row::new(
        "get_citations Cites count",
        &u.cites_count.to_string(),
        &l.cites_count.to_string(),
        if cites_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if cites_same {
            ""
        } else {
            "cited-count differs from the mirrored graph"
        },
    ));
    ok &= cites_same;

    let l_lines: Vec<&str> = l.cites.iter().map(|c| c.raw.as_str()).collect();
    let u_lines: Vec<&str> = u.cites.iter().map(|c| c.raw.as_str()).collect();
    let cites_lines_same = l_lines == u_lines;
    let cites_diff_note = if cites_lines_same {
        String::new()
    } else {
        match l_lines.iter().zip(u_lines.iter()).position(|(a, b)| a != b) {
            Some(i) => format!(
                "first differing line {}: upstream {:?} vs local {:?}",
                i + 1,
                u_lines[i],
                l_lines[i]
            ),
            None => format!(
                "line count differs: upstream {} vs local {}",
                u_lines.len(),
                l_lines.len()
            ),
        }
    };
    rows.push(Row::new(
        "get_citations Cites lines",
        &format!("{} lines", u_lines.len()),
        &format!("{} lines", l_lines.len()),
        if cites_lines_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if cites_lines_same {
            ""
        } else {
            &cites_diff_note
        },
    ));
    ok &= cites_lines_same;

    let cited_by_same = l.cited_by_count == u.cited_by_count;
    rows.push(Row::new(
        "get_citations Cited by count",
        &u.cited_by_count.to_string(),
        &l.cited_by_count.to_string(),
        if cited_by_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if cited_by_same {
            ""
        } else {
            "cited-by count differs from the mirrored graph"
        },
    ));
    ok &= cited_by_same;

    let l_by: Vec<&str> = l.cited_by.iter().map(|c| c.raw.as_str()).collect();
    let u_by: Vec<&str> = u.cited_by.iter().map(|c| c.raw.as_str()).collect();
    let cited_by_lines_same = l_by == u_by;
    rows.push(Row::new(
        "get_citations Cited by lines",
        &format!("{} lines", u_by.len()),
        &format!("{} lines", l_by.len()),
        if cited_by_lines_same {
            Verdict::Match
        } else {
            Verdict::Mismatch
        },
        if cited_by_lines_same {
            ""
        } else {
            "cited-by line text/order differs from upstream"
        },
    ));
    ok &= cited_by_lines_same;
    ok
}

fn compare_search(
    local_header: &str,
    local_ids: &[String],
    upstream_header: &str,
    upstream_ids: &[String],
    query: &str,
    browse: bool,
    rows: &mut Vec<Row>,
) -> bool {
    let mut ok = true;
    let local_count: usize = local_header
        .split_whitespace()
        .next()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let upstream_count: usize = upstream_header
        .split_whitespace()
        .next()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    if browse {
        // Shape-only: the local mirror is a subset and page-1 ordering
        // legitimately differs. Verify both answers are well-formed and
        // record the slice difference; no inclusion assertion.
        let well_formed =
            local_header.contains("publications match") || local_header == "No publications match.";
        rows.push(Row::new(
            &format!("search_vault [{query}] browse shape"),
            &format!("{upstream_count} match (page 1 slice)"),
            &format!("{local_count} match (page 1 slice)"),
            if well_formed {
                Verdict::Divergence
            } else {
                Verdict::Mismatch
            },
            if well_formed {
                "shape-only comparison: the local mirror is a subset of the upstream corpus; page-1 slices legitimately differ (documented)"
            } else {
                "local browse answer is not well-formed"
            },
        ));
        ok &= well_formed;
        return ok;
    }

    // Local entries must all appear upstream (same query, superset index).
    let mut missing: Vec<&String> = Vec::new();
    for id in local_ids {
        if !upstream_ids.contains(id) {
            missing.push(id);
        }
    }
    let extra_note = if upstream_ids.len() > local_ids.len() {
        format!(
            "upstream returned {} more ids (its index spans the full corpus; the local mirror is a {}-publication subset)",
            upstream_ids.len() - local_ids.len(),
            local_ids.len()
        )
    } else {
        String::new()
    };
    rows.push(Row::new(
        &format!("search_vault [{query}] result sets"),
        &format!("{upstream_count} match: {}", upstream_ids.join(", ")),
        &format!("{local_count} match: {}", local_ids.join(", ")),
        if missing.is_empty() {
            Verdict::Divergence
        } else {
            Verdict::Mismatch
        },
        if missing.is_empty() {
            if extra_note.is_empty() {
                "local result set equals upstream"
            } else {
                extra_note.as_str()
            }
        } else {
            "local ids absent from upstream results (index divergence — local text matches but upstream does not return them)"
        },
    ));
    if !missing.is_empty() {
        ok = false;
    }
    ok
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

struct Report {
    started_at: String,
    corpus_notes: Vec<String>,
    pubs: Vec<CorpusPub>,
    rows: Vec<Row>,
    schema_rows: Vec<Row>,
    local_errors: Vec<String>,
    daemon_log: PathBuf,
    verdict_note: String,
}

impl Report {
    fn write(&self, path: &Path) -> Result<(), String> {
        let mut out = String::new();
        let _ = writeln!(out, "# Field Manual Vault parity — divergence report");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Run: {} · harness: `parity_harness` (vtrex-local card C3 step 3) · daemon log: `{}`",
            self.started_at,
            self.daemon_log.display()
        );
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Upstream: {UPSTREAM_MCP} (stateless streamable-HTTP; no `Mcp-Session-Id` \
issued or sent; every upstream call checked). Local: the daemon spawned from the \
runtime corpus below."
        );
        let _ = writeln!(out);

        let _ = writeln!(out, "## Corpus (fetched outside the repo; never committed)");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "| id | designation | branch | edition | MD source | sha256 (MD) | bytes | fetched |"
        );
        let _ = writeln!(out, "|---|---|---|---|---|---|---|---|");
        for pub_ in &self.pubs {
            let md_source = if pub_.md_url.is_empty() {
                "—".to_string()
            } else {
                format!("`{}`", pub_.md_url)
            };
            let bytes = if pub_.md_bytes.is_empty() {
                "—".to_string()
            } else {
                format!("{}", pub_.md_bytes.len())
            };
            let fetched = if pub_.fetched_at.is_empty() {
                "—".to_string()
            } else {
                pub_.fetched_at.clone()
            };
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | {} | {} | `{}` | {} | {} |",
                pub_.id,
                md_cell(&pub_.designation),
                pub_.branch,
                pub_.edition_date,
                md_source,
                pub_.sha256_md,
                bytes,
                fetched
            );
        }
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "index.csv is synthesized from the fetched frontmatter + upstream records \
(the torrent's index.csv is 404 over loose HTTPS); sha256_md is the hash of the \
fetched bytes and the daemon's verify gate checked it live. Citation-map CSVs are \
mirrored from the upstream get_citations responses of the same run — the torrent's \
citation-map CSVs are also 404, so the citation comparison checks local rendering \
and semantics against upstream-sourced data: structural fidelity, not independent \
graph truth. That circularity is inherent to the 404 situation and is flagged here \
rather than papered over."
        );
        let _ = writeln!(out);
        for note in &self.corpus_notes {
            let _ = writeln!(out, "- {note}");
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "## Field-by-field comparison");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "MATCH = identical. DIVERGENCE = recorded, not a failure (expected \
categories: TOC page numbers, page counts, proponent, function taxonomy; plus the \
documented local-only additions and data drifts noted per row). MISMATCH = \
structural difference or local error — fails the run."
        );
        let _ = writeln!(out);
        let _ = writeln!(out, "| Field | Upstream | Local | Verdict | Note |");
        let _ = writeln!(out, "|---|---|---|---|---|");
        for row in &self.rows {
            let _ = writeln!(out, "{}", row.render());
        }
        let _ = writeln!(out);

        let _ = writeln!(out, "## Tool schemas vs the C1 rev-1 fixture");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "| Field | Upstream (fixture) | Local (live tools/list) | Verdict | Note |"
        );
        let _ = writeln!(out, "|---|---|---|---|---|");
        for row in &self.schema_rows {
            let _ = writeln!(out, "{}", row.render());
        }
        let _ = writeln!(out);

        if !self.local_errors.is_empty() {
            let _ = writeln!(out, "## Local errors (fail the run)");
            let _ = writeln!(out);
            for error in &self.local_errors {
                let _ = writeln!(out, "- {error}");
            }
            let _ = writeln!(out);
        }

        let _ = writeln!(out, "## Verdict");
        let _ = writeln!(out);
        let _ = writeln!(out, "{}", self.verdict_note);
        let _ = writeln!(out);

        let _ = writeln!(out, "## Reproduction");
        let _ = writeln!(out);
        let _ = writeln!(out, "```");
        let _ = writeln!(out, "cargo build");
        let _ = writeln!(
            out,
            "./target/debug/parity_harness   # or: cargo run --bin parity_harness"
        );
        let _ = writeln!(out, "```");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "The runtime corpus (gitignored `.parity-runtime/`) is kept for \
inspection; `--fresh` rebuilds it, `--skip-upstream` re-runs the local side \
against it without touching the network."
        );

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("report dir: {e}"))?;
        }
        fs::write(path, out).map_err(|e| format!("report write: {e}"))?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Schema comparison (live tools/list vs the committed rev-1 fixture)
// ---------------------------------------------------------------------------

fn compare_tools_list(local_tools: &Value, fixture_tools: &Value, rows: &mut Vec<Row>) -> bool {
    let mut ok = true;
    let fixture_names: Vec<&str> = fixture_tools
        .as_array()
        .map(|arr| arr.iter().filter_map(|t| t["name"].as_str()).collect())
        .unwrap_or_default();
    let local_names: Vec<&str> = local_tools
        .as_array()
        .map(|arr| arr.iter().filter_map(|t| t["name"].as_str()).collect())
        .unwrap_or_default();

    let names_same = fixture_names == local_names;
    // v1.2 additive-tools class: the fixture's entries must be the local
    // list's same-order prefix; extra local tools are recorded as a
    // divergence, never a failure. The per-tool field loop below still
    // enforces byte-identity for every upstream entry.
    let additive = !names_same
        && local_names.len() > fixture_names.len()
        && fixture_names
            .iter()
            .enumerate()
            .all(|(i, name)| local_names.get(i) == Some(name));
    let (verdict, note) = if names_same {
        (Verdict::Match, String::new())
    } else if additive {
        let extras = local_names[fixture_names.len()..].join(", ");
        (
            Verdict::Divergence,
            format!("additive tools; upstream four untouched (local extras: {extras})"),
        )
    } else {
        (
            Verdict::Mismatch,
            "tool surface differs from the rev-1 fixture".to_string(),
        )
    };
    rows.push(Row::new(
        "tools/list names+order",
        &fixture_names.join(", "),
        &local_names.join(", "),
        verdict,
        &note,
    ));
    ok &= names_same || additive;

    for fixture in fixture_tools
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
    {
        let name = fixture["name"].as_str().unwrap_or("?");
        let local = local_tools
            .as_array()
            .and_then(|arr| arr.iter().find(|t| t["name"].as_str() == Some(name)));
        let Some(local) = local else {
            rows.push(Row::new(
                &format!("tool '{name}'"),
                "present",
                "missing",
                Verdict::Mismatch,
                "tool absent from the live surface",
            ));
            ok = false;
            continue;
        };
        for field in [
            "title",
            "description",
            "inputSchema",
            "annotations",
            "outputSchema",
        ] {
            let fval = &fixture[field];
            let lval = &local[field];
            if fval.is_null() && lval.is_null() {
                continue;
            }
            let same = fval == lval;
            let f_disp = if same {
                "identical".to_string()
            } else {
                fval.to_string()
            };
            let l_disp = if same {
                "identical".to_string()
            } else {
                lval.to_string()
            };
            rows.push(Row::new(
                &format!("tool '{name}' {field}"),
                &f_disp,
                &l_disp,
                if same {
                    Verdict::Match
                } else {
                    Verdict::Mismatch
                },
                if same {
                    ""
                } else {
                    "schema field differs from the rev-1 fixture"
                },
            ));
            ok &= same;
        }
    }
    ok
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("parity_harness: {error}");
            return ExitCode::FAILURE;
        }
    };

    let started_at = utc_timestamp();
    println!("parity_harness: run {started_at}");

    if options.fresh {
        let runtime = &options.runtime_root;
        if runtime.exists() {
            if let Err(error) = fs::remove_dir_all(runtime) {
                eprintln!(
                    "parity_harness: --fresh could not clear {}: {error}",
                    runtime.display()
                );
                return ExitCode::FAILURE;
            }
        }
    }
    if let Err(error) = fs::create_dir_all(&options.runtime_root) {
        eprintln!(
            "parity_harness: runtime root {}: {error}",
            options.runtime_root.display()
        );
        return ExitCode::FAILURE;
    }

    let mut report = Report {
        started_at,
        corpus_notes: Vec::new(),
        pubs: Vec::new(),
        rows: Vec::new(),
        schema_rows: Vec::new(),
        local_errors: Vec::new(),
        daemon_log: options.runtime_root.join("daemon.log"),
        verdict_note: String::new(),
    };

    // 1. Corpus (network unless reusing/skipping).
    let (pubs, notes) = if options.skip_upstream {
        let corpus_dir = options.runtime_root.join("corpus");
        if !corpus_dir.join("index.csv").is_file() {
            eprintln!(
                "parity_harness: --skip-upstream needs an existing runtime corpus at {}",
                corpus_dir.display()
            );
            return ExitCode::FAILURE;
        }
        (
            Vec::new(),
            vec!["--skip-upstream: reusing the existing runtime corpus".to_string()],
        )
    } else {
        match build_corpus(options.fresh, &options.runtime_root) {
            Ok(result) => result,
            Err(error) => {
                eprintln!("parity_harness: corpus build failed: {error}");
                report.verdict_note = format!("FAIL — corpus build failed: {error}");
                let _ = report.write(&options.report);
                return ExitCode::FAILURE;
            }
        }
    };
    report.corpus_notes = notes;
    let target_pubs: Vec<CorpusPub> = if pubs.is_empty() {
        match read_corpus_index(&options.runtime_root.join("corpus")) {
            Ok(reused) => reused,
            Err(error) => {
                eprintln!("parity_harness: {error}");
                report.verdict_note = format!("FAIL — {error}");
                let _ = report.write(&options.report);
                return ExitCode::FAILURE;
            }
        }
    } else {
        pubs
    };
    report.pubs = target_pubs.clone();
    println!(
        "parity_harness: corpus ready ({} publications)",
        target_pubs.len()
    );

    // 2. Daemon.
    let daemon = match spawn_daemon(&options) {
        Ok(daemon) => daemon,
        Err(error) => {
            eprintln!("parity_harness: {error}");
            report.verdict_note = format!("FAIL — daemon: {error}");
            let _ = report.write(&options.report);
            return ExitCode::FAILURE;
        }
    };
    println!("parity_harness: daemon up at {}", daemon.base_url);
    println!("parity_harness: daemon log: {}", daemon.log_path.display());

    let mut failure = false;

    // 3. verify -> extract -> build-index through the control API.
    for action in ["verify", "extract", "build-index"] {
        match run_action(&daemon, action) {
            Ok(message) => {
                if action == "verify" && !message.contains("verdict ready") {
                    report.local_errors.push(format!("/api/verify: {message}"));
                    failure = true;
                    break;
                }
                println!("parity_harness: {action}: {message}");
            }
            Err(error) => {
                eprintln!("parity_harness: {action} failed: {error}");
                report.local_errors.push(format!("/api/{action}: {error}"));
                failure = true;
                break;
            }
        }
    }
    if failure {
        report.verdict_note =
            "FAIL — the corpus pipeline did not complete (see Local errors).".to_string();
        let _ = report.write(&options.report);
        return ExitCode::FAILURE;
    }

    // 4. Tool schemas vs the committed fixture.
    let fixture = match fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/parity/upstream-tools-rev1.json"),
    ) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("parity_harness: fixture read failed: {error}");
            report.verdict_note = format!("FAIL — fixture unreadable: {error}");
            let _ = report.write(&options.report);
            return ExitCode::FAILURE;
        }
    };
    let fixture_tools = serde_json::from_str::<Value>(&fixture)
        .map(|v| v["tools"].clone())
        .unwrap_or(Value::Null);
    // tools/list is a method, not a tool — call it over the same transport.
    let list_reply = ureq::post(&format!("{}/mcp", daemon.base_url))
        .set("Content-Type", "application/json")
        .set("Accept", "application/json, text/event-stream")
        .set("User-Agent", UA)
        .send_string(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}).to_string(),
        );
    match list_reply {
        Ok(response) => {
            let content_type = response.header("content-type").unwrap_or("").to_string();
            let raw = response.into_string().unwrap_or_default();
            let payload = if content_type.contains("text/event-stream") {
                raw.lines()
                    .find_map(|l| l.strip_prefix("data:"))
                    .map(str::trim)
                    .unwrap_or("{}")
            } else {
                &raw
            };
            let envelope: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
            let local_tools = envelope["result"]["tools"].clone();
            if !compare_tools_list(&local_tools, &fixture_tools, &mut report.schema_rows) {
                failure = true;
            }
        }
        Err(error) => {
            report
                .local_errors
                .push(format!("tools/list call failed: {error}"));
            failure = true;
        }
    }

    // 5. Per-publication comparisons.
    for pub_ in &target_pubs {
        println!("parity_harness: comparing {}", pub_.id);
        let id = json!({"id": pub_.id});

        // get_publication
        match (
            call_local(&daemon, "get_publication", id.clone()),
            if options.skip_upstream {
                Err("skipped (--skip-upstream)".to_string())
            } else {
                call_upstream("get_publication", id.clone())
            },
        ) {
            (Ok(local), Ok(upstream)) => {
                check_session(&mut report, &local, &upstream, "get_publication");
                compare_get_publication(&local.text, &upstream.text, &mut report.rows);
            }
            (Err(error), _) => report
                .local_errors
                .push(format!("get_publication {} local: {error}", pub_.id)),
            (_, Err(error)) => report
                .local_errors
                .push(format!("get_publication {} upstream: {error}", pub_.id)),
        }

        // read_publication: default + a heading find + a word find.
        let local_record =
            parse_pub_record(&fetch_local_text(&daemon, "get_publication", id.clone()));
        // A mid-document heading (not the title H1) exercises heading mode.
        let heading_find = local_record
            .contents
            .get(1)
            .or_else(|| local_record.contents.first())
            .cloned()
            .unwrap_or_else(|| pub_.title.clone());
        let word_find = distinctive_words(&pub_.title);
        for (variant, arguments) in [
            ("default", json!({"id": pub_.id})),
            ("find=heading", json!({"id": pub_.id, "find": heading_find})),
            ("find=words", json!({"id": pub_.id, "find": word_find})),
        ] {
            match (
                call_local(&daemon, "read_publication", arguments.clone()),
                if options.skip_upstream {
                    Err("skipped".to_string())
                } else {
                    call_upstream("read_publication", arguments.clone())
                },
            ) {
                (Ok(local), Ok(upstream)) => {
                    check_session(&mut report, &local, &upstream, "read_publication");
                    compare_read(&local.text, &upstream.text, variant, &mut report.rows);
                }
                (Err(error), _) => report.local_errors.push(format!(
                    "read_publication {} [{}] local: {error}",
                    pub_.id, variant
                )),
                (_, Err(error)) => report.local_errors.push(format!(
                    "read_publication {} [{}] upstream: {error}",
                    pub_.id, variant
                )),
            }
        }

        // get_citations
        match (
            call_local(&daemon, "get_citations", id.clone()),
            if options.skip_upstream {
                Err("skipped".to_string())
            } else {
                call_upstream("get_citations", id.clone())
            },
        ) {
            (Ok(local), Ok(upstream)) => {
                check_session(&mut report, &local, &upstream, "get_citations");
                compare_citations(&local.text, &upstream.text, &mut report.rows);
            }
            (Err(error), _) => report
                .local_errors
                .push(format!("get_citations {} local: {error}", pub_.id)),
            (_, Err(error)) => report
                .local_errors
                .push(format!("get_citations {} upstream: {error}", pub_.id)),
        }
    }

    // 6. Search comparison (local subset vs upstream superset).
    if !options.skip_upstream {
        let queries: Vec<(String, bool, Value)> = vec![
            (
                "construction electrician".to_string(),
                false,
                json!({"query": "construction electrician"}),
            ),
            (
                "browse navy".to_string(),
                true,
                json!({"branch": "navy", "page": 1}),
            ),
        ];
        for (label, browse, arguments) in queries {
            match (
                call_local(&daemon, "search_vault", arguments.clone()),
                call_upstream("search_vault", arguments.clone()),
            ) {
                (Ok(local), Ok(upstream)) => {
                    check_session(&mut report, &local, &upstream, "search_vault");
                    let (lh, lid) = parse_search(&local.text);
                    let (uh, uid) = parse_search(&upstream.text);
                    compare_search(&lh, &lid, &uh, &uid, &label, browse, &mut report.rows);
                }
                (Err(error), _) => report
                    .local_errors
                    .push(format!("search_vault [{label}] local: {error}")),
                (_, Err(error)) => report
                    .local_errors
                    .push(format!("search_vault [{label}] upstream: {error}")),
            }
        }
    }

    // 7. Verdict + report.
    let mismatch_count = report
        .rows
        .iter()
        .chain(report.schema_rows.iter())
        .filter(|row| row.verdict == Verdict::Mismatch)
        .count();
    let divergence_count = report
        .rows
        .iter()
        .chain(report.schema_rows.iter())
        .filter(|row| row.verdict == Verdict::Divergence)
        .count();
    failure |= mismatch_count > 0 || !report.local_errors.is_empty();
    report.verdict_note = if failure {
        format!(
            "FAIL — {mismatch_count} structural mismatch(es), {} local error(s). \
Divergences recorded: {divergence_count} (recorded, not failures).",
            report.local_errors.len()
        )
    } else {
        format!(
            "PASS — zero structural mismatches, zero local errors. Divergences \
recorded: {divergence_count} (expected categories + documented data drifts; all \
recorded, none silently resolved)."
        )
    };
    let _ = report.write(&options.report);
    println!(
        "parity_harness: {} — report: {}",
        report.verdict_note,
        options.report.display()
    );
    if failure {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn check_session(report: &mut Report, local: &McpReply, upstream: &McpReply, tool: &str) {
    if local.session_id.is_some() {
        report
            .local_errors
            .push(format!("{tool}: LOCAL issued an Mcp-Session-Id"));
    }
    if upstream.session_id.is_some() {
        report.local_errors.push(format!(
            "{tool}: upstream issued an Mcp-Session-Id (statelessness broken)"
        ));
    }
}

fn fetch_local_text(daemon: &Daemon, tool: &str, arguments: Value) -> String {
    call_local(daemon, tool, arguments)
        .map(|reply| reply.text)
        .unwrap_or_default()
}

/// A few title words for the word-mode find variant.
fn distinctive_words(title: &str) -> String {
    title
        .split_whitespace()
        .filter(|w| w.chars().count() > 4)
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

/// --skip-upstream: the corpus ids from index.csv (no fetched records).
fn read_corpus_index(corpus_dir: &Path) -> Result<Vec<CorpusPub>, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(corpus_dir.join("index.csv"))
        .map_err(|e| format!("index.csv: {e}"))?;
    let headers = reader
        .headers()
        .map_err(|e| format!("index.csv headers: {e}"))?
        .clone();
    let cols: HashMap<String, usize> = headers
        .iter()
        .enumerate()
        .map(|(i, name)| (name.trim().to_string(), i))
        .collect();
    let mut pubs = Vec::new();
    // Provenance overlay: when the runtime corpus was built by an earlier
    // harness run, recover the fetch URLs/timestamps for the report.
    let provenance: Vec<Value> = serde_json::from_str(
        &fs::read_to_string(corpus_dir.join("PROVENANCE.json"))
            .unwrap_or_else(|_| "[]".to_string()),
    )
    .unwrap_or_default();
    for record in reader.records() {
        let record = record.map_err(|e| format!("index.csv record: {e}"))?;
        let get = |name: &str| -> String {
            cols.get(name)
                .and_then(|&i| record.get(i))
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let id = get("id");
        if id.is_empty() {
            continue;
        }
        let provenance_row = provenance
            .iter()
            .find(|row| row["id"].as_str() == Some(id.as_str()));
        pubs.push(CorpusPub {
            id: id.clone(),
            designation: get("designation"),
            title: get("title"),
            edition_date: get("edition_date"),
            status: get("status"),
            branch: get("branch"),
            pub_type: get("pub_type"),
            collection: get("collection"),
            family: get("family"),
            group: get("group"),
            md_url: provenance_row
                .and_then(|row| row["md_url"].as_str())
                .unwrap_or("")
                .to_string(),
            md_bytes: Vec::new(),
            sha256_md: get("sha256_md"),
            zip_rel: String::new(),
            md_path: get("md_path"),
            cites: Vec::new(),
            cited_by: Vec::new(),
            cited_by_count: 0,
            fetched_at: provenance_row
                .and_then(|row| row["fetched_at"].as_str())
                .unwrap_or("")
                .to_string(),
        });
    }
    if pubs.is_empty() {
        return Err("no publications in the runtime index.csv".to_string());
    }
    Ok(pubs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names_json(names: &[&str]) -> serde_json::Value {
        serde_json::json!(names
            .iter()
            .map(|name| serde_json::json!({ "name": name }))
            .collect::<Vec<_>>())
    }

    #[test]
    fn tools_list_treats_additive_extras_as_divergence_not_failure() {
        let fixture = names_json(&["search_vault", "get_publication"]);
        let mut rows = Vec::new();

        // Exact match stays a match.
        assert!(compare_tools_list(&fixture, &fixture, &mut rows));
        assert_eq!(rows[0].verdict, Verdict::Match);

        // Additive extras after the fixture prefix: divergence, still ok.
        rows.clear();
        let local = names_json(&[
            "search_vault",
            "get_publication",
            "semantic_search",
            "ask_vault",
        ]);
        assert!(compare_tools_list(&local, &fixture, &mut rows));
        assert_eq!(rows[0].verdict, Verdict::Divergence);
        assert!(rows[0].note.contains("additive tools"));
        assert!(rows[0].note.contains("semantic_search, ask_vault"));

        // Extras in the wrong position: mismatch (the prefix rule fails).
        rows.clear();
        let reordered = names_json(&["semantic_search", "search_vault", "get_publication"]);
        assert!(!compare_tools_list(&reordered, &fixture, &mut rows));
        assert_eq!(rows[0].verdict, Verdict::Mismatch);

        // A missing upstream entry: mismatch, as before.
        rows.clear();
        let missing = names_json(&["search_vault"]);
        assert!(!compare_tools_list(&missing, &fixture, &mut rows));
        assert_eq!(rows[0].verdict, Verdict::Mismatch);
    }
}

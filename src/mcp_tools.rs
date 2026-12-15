//! The four MCP tools — card C3 step 1 (spec rev 4 §6; rev-1 §7.2).
//!
//! # Result shapes: provenance
//!
//! Upstream (https://vault.trex-arms.com/mcp) answers every `tools/call`
//! with ONE text content block of Markdown — not JSON. The templates below
//! were captured verbatim by three rounds of stateless live probes on
//! 2026-12-12 (raw envelopes in the pruned-at-24h scratch dir; the design
//! decisions they pin are recorded in `.chain/PROGRESS.md`, C3 step 1):
//!
//! - search_vault: `"{N} publications match; {X} to {Y} below."` header,
//!   `## {designation}: {title}` entries with
//!   `id: {id} ({year}, {status}, {Branch}, {pub_type}[, {pages} pages])`,
//!   the Vault page URL, and a `> {passage}` line; `More: page {n}.`
//!   footer; zero results is `No publications match.`
//! - get_publication: `# {designation}: {title}` + id/Edition/Branch/
//!   pub_type field block + optional Proponent + Distribution + Purpose +
//!   Vault page/PDF/EPUB links + `Cites {X} publications and is cited by
//!   {Y}; get_citations lists them.` + `## Contents`.
//! - read_publication: `# {designation}: {title}` +
//!   `Characters {A} to {B} of {TOTAL}.  Vault page: {url}` (two spaces
//!   before "Vault page", comma-grouped numbers) + the text window +
//!   `Continue with start: {B}` or `End of the publication.`
//! - get_citations: `## Cites ({X})` / `## Cited by ({Y})` sections;
//!   held entries `- {designation}: {title} (cited {n}x; id {tid}) {url}`,
//!   not-held `- {designation} (cited {n}x; not in the Vault)`, cited-by
//!   entries `- {designation}: {title} (id {sid}) {url}` (no count),
//!   `Nothing in the Vault.` when a section is empty.
//! - unknown id: `No publication "{id}" in the Vault.  Use the id
//!   search_vault gives.` (plain success content, not an error).
//! - argument validation: isError=true with `Input validation error:
//!   Invalid arguments for tool {tool}: {field}: {message}` (the page
//!   message is upstream's verbatim; the others are the local convention).
//!
//! # Read frame of reference (probe-verified against the audit MD)
//!
//! The indexed text is the WHOLE file — frontmatter included — with CRLF
//! normalized to LF; every offset in every answer is a CHARACTER offset
//! into that text. Probe evidence (navedtra_14027_1998-10): TOTAL =
//! 655,091 chars = the CRLF->LF char count exactly (raw file: 666,682
//! chars / 667,573 bytes / 11,591 CRLFs); the title heading sits at 1,015
//! and the "### Minimum Cover Requirements" heading at 227,690 — upstream's
//! heading-mode start (1,015) and word-mode start (227,690) match to the
//! character.
//!
//! Window rules (every observed answer reproduces exactly):
//! - a window start aligns BACK to the beginning of the line containing it
//!   (start=650,000 renders from 649,970);
//! - a window runs to ~12,000 characters, trimmed back to the last newline
//!   at or below the cap (0 -> 11,881; 227,461 -> 239,386);
//! - the body is returned without trailing newlines, then a blank line and
//!   the meta line (`Continue with start: {B}` / `End of the publication.`).
//!
//! `find` resolution (probe-verified): a heading match wins first — exact
//! normalized match, then containment, case-insensitive (find="cover"
//! reads the "Minimum Cover Requirements" section: 227,690..232,091 = that
//! heading's section to the next same-or-higher-level heading). Words that
//! name no heading go to the first place they appear (the phrase, then the
//! first line holding every word, then the densest passage), skipping
//! contents regions.
//!
//! # Divergences (rev-1 §7.3 parity matrix + card C3; recorded, never
//! fabricated)
//!
//! - TOC: heading-derived, NO page numbers (the MD carries no page markers;
//!   upstream's page-numbered TOC comes from the PDF layer).
//! - Page counts: not carried locally; the `(... pages)` slot is omitted
//!   where upstream shows one.
//! - Proponent: from frontmatter when present, else the line is omitted.
//! - Purpose: best-effort — the first qualifying paragraph under the first
//!   preface/introduction/summary-of-changes heading (upstream shows the
//!   same paragraph for the probe corpus; publications without such a
//!   heading, e.g. AFDD 2-3's FOREWORD, get no Purpose line — matching
//!   upstream's observed output).
//! - `function` filter: best-effort alias mapping onto family/group (below);
//!   the upstream taxonomy has no local column and "other" matches nothing
//!   — never a fake taxonomy.
//! - `category` filter: upstream's category enum names the library's
//!   top-level categories (probe: `category="Training & Courses"` -> 406
//!   matches; `category="engineering"` -> none), i.e. the local `family`
//!   column — NOT the frontmatter `category` key. The card's
//!   "frontmatter-built map" is satisfied by the catalog column (rev-1
//!   §7.2 anticipated category might miss index.csv; `family` is in it).
//!   Reported in the divergence report rather than silently resolved.
//! - Search entries additionally carry `Local MD:`/`PDF:`/`EPUB:` lines
//!   (card step 1 + rev-1 §7.2: "results carry id + local md path + public
//!   Vault/PDF URLs + matched passage"); upstream's observed wire shows
//!   only the Vault URL — a recorded local addition.
//! - Scope semantics: title-scope entries show the purpose passage
//!   (upstream's observed title-scope passages are purpose paragraphs);
//!   body/unscoped entries show a match passage.
//! - Edition grouping: publications sharing a designation fold under their
//!   best-ranked match (observed upstream pages never showed two editions
//!   of one designation, so the folded entry keeps the best edition only;
//!   the full edition list is get_publication's job).
//! - Browse ordering (no query): designation, then edition_date descending,
//!   then id (a local convention — upstream's browse order was only
//!   observed on one page).
//! - Vault URLs are constructed from the id (lowercase, `_`->`-`), which
//!   reproduces upstream for dated ids; "undated" ids carry edition-dated
//!   URLs upstream that cannot be reconstructed (flagged when encountered).
//! - Citations: the harness corpus mirrors citation data from upstream
//!   responses (the torrent's citation-map CSVs are not fetchable over
//!   loose HTTPS — 404, verified 2026-12-12); the mirror's provenance and
//!   its circularity caveat live in the divergence report.
//! - Glyph artifacts (source text layers render some digit 1 as lowercase
//!   l): a DOCUMENTED limitation only. Search never applies blanket l<->1
//!   substitution — "platoon" has a legitimate l (spec §11, audit finding).
//!   See docs/glyph-artifacts.md (step 2). Numeric-only query variant
//!   expansion is a v1.1 candidate, not built here.
//! - Publications without Markdown would be read as PDF-extracted text
//!   upstream; the local mirror has no PDF text layer (spec §2 non-goal:
//!   no conversion/OCR) — the tool says so plainly.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use rmcp::model::{CallToolResult, ContentBlock};

use crate::catalog::{self, Catalog, Pub};
use crate::config::ModelEndpoint;
use crate::control::AppState;
use crate::fts;

/// Search page size (rev-1 §7.2: 10 results/page).
const PAGE_SIZE: usize = 10;

/// Page ceiling the schema enforces (minimum 1, maximum 50).
const PAGE_MAX: i64 = 50;

/// read_publication's window (~12,000 characters, probe-verified).
const WINDOW: usize = 12_000;

/// FTS candidate cap per query (pagination happens after filtering; a
/// larger match set is truncated — documented, honest).
const FTS_LIMIT: usize = 5_000;

/// Densest-passage scan geometry (word-mode fallback).
const DENSE_WINDOW: usize = 4_000;
const DENSE_STEP: usize = 500;

/// What a tool run produced.
pub(crate) enum Outcome {
    /// Plain success content (upstream: isError absent/false).
    Text(String),
    /// Argument validation failure (upstream: isError=true).
    Validation(String),
}

fn validation(tool: &str, field: &str, message: &str) -> Outcome {
    Outcome::Validation(format!(
        "Input validation error: Invalid arguments for tool {tool}: {field}: {message}"
    ))
}

/// The daemon's tools/call entry point: run the implementation on the
/// blocking pool (file reads + sqlite) and wrap the answer in ONE text
/// content block — upstream's shape.
pub async fn call_tool(
    state: &AppState,
    name: &str,
    arguments: Option<&serde_json::Map<String, serde_json::Value>>,
) -> CallToolResult {
    let name = name.to_string();
    let owned_args: Option<serde_json::Map<String, serde_json::Value>> = arguments.cloned();
    let st = state.clone();
    let joined = tokio::task::spawn_blocking(move || {
        let catalog = match st.catalog_arc() {
            Ok(catalog) => catalog,
            Err(error) => {
                return Outcome::Text(format!(
                    "The Vault corpus is not loaded: {error} — point the daemon at a download \
                     folder and run verify/extract/build-index."
                ))
            }
        };
        execute(&name, owned_args.as_ref(), &catalog, &st)
    })
    .await;
    match joined {
        Ok(Outcome::Text(text)) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Ok(Outcome::Validation(text)) => {
            // rmcp's CallToolResult is #[non_exhaustive]: build via the
            // constructor, then flag the error (upstream: isError=true).
            let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
            result.is_error = Some(true);
            result
        }
        Err(error) => CallToolResult::success(vec![ContentBlock::text(format!(
            "the tool worker failed: {error}"
        ))]),
    }
}

fn execute(
    name: &str,
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    catalog: &Arc<Catalog>,
    state: &AppState,
) -> Outcome {
    match name {
        "search_vault" => search_vault(args, catalog, state),
        "get_publication" => get_publication(args, catalog, state),
        "read_publication" => read_publication(args, catalog, state),
        "get_citations" => get_citations(args, catalog),
        "semantic_search" => semantic_search(args, catalog, state),
        "ask_vault" => ask_vault(args, catalog, state),
        other => Outcome::Text(format!(
            "Unknown tool '{other}'. The Vault serves: search_vault, get_publication, \
             read_publication, get_citations, semantic_search, ask_vault."
        )),
    }
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn arg_str(args: Option<&serde_json::Map<String, serde_json::Value>>, key: &str) -> Option<String> {
    args.and_then(|map| map.get(key))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// Integer argument; the Err message carries no field name (callers add it).
fn arg_int(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    key: &str,
) -> Result<Option<i64>, String> {
    match args.and_then(|map| map.get(key)) {
        None => Ok(None),
        Some(value) => match value {
            serde_json::Value::Number(n) => n
                .as_i64()
                .map(Some)
                .ok_or_else(|| "not an integer".to_string()),
            other => Err(format!("expected a number, got {other}")),
        },
    }
}

/// Required `id` (get_publication / read_publication / get_citations).
fn arg_id(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    tool: &str,
) -> Result<String, Outcome> {
    match arg_str(args, "id") {
        Some(id) if !id.trim().is_empty() => Ok(id),
        _ => Err(validation(tool, "id", "Field required")),
    }
}

// ---------------------------------------------------------------------------
// search_vault
// ---------------------------------------------------------------------------

fn search_vault(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    catalog: &Arc<Catalog>,
    state: &AppState,
) -> Outcome {
    let scope = arg_str(args, "scope");
    if let Some(scope) = &scope {
        if scope != "title" && scope != "body" {
            return validation("search_vault", "scope", "expected one of: title, body");
        }
    }
    let page = match arg_int(args, "page") {
        Ok(Some(page)) => page,
        Ok(None) => 1,
        Err(message) => return validation("search_vault", "page", &message),
    };
    if page < 1 {
        return validation(
            "search_vault",
            "page",
            "Too small: expected number to be >=1",
        );
    }
    if page > PAGE_MAX {
        // Upstream's verbatim validation message (probe 33, 2026-12-12).
        return validation(
            "search_vault",
            "page",
            "Too big: expected number to be <=50",
        );
    }
    let year_min = match arg_int(args, "year_min") {
        Ok(v) => v,
        Err(message) => return validation("search_vault", "year_min", &message),
    };
    let year_max = match arg_int(args, "year_max") {
        Ok(v) => v,
        Err(message) => return validation("search_vault", "year_max", &message),
    };
    let query = arg_str(args, "query")
        .map(|q| q.trim().to_string())
        .filter(|q| !q.is_empty());
    let branch = arg_str(args, "branch");
    let status = arg_str(args, "status");
    let pub_type = arg_str(args, "pub_type");
    let category = arg_str(args, "category");
    let function = arg_str(args, "function");

    // Catalog filters: exact on the catalog columns (category maps onto
    // `family` — module docs record the probe evidence).
    let eq = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let filtered: Vec<usize> = catalog
        .pubs
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            branch.as_deref().map(|b| eq(&p.branch, b)).unwrap_or(true)
                && status.as_deref().map(|s| eq(&p.status, s)).unwrap_or(true)
                && pub_type
                    .as_deref()
                    .map(|t| eq(&p.pub_type, t))
                    .unwrap_or(true)
                && category
                    .as_deref()
                    .map(|c| eq(&p.family, c))
                    .unwrap_or(true)
                && function
                    .as_deref()
                    .map(|f| function_matches(f, &p.family, &p.group))
                    .unwrap_or(true)
                && year_min
                    .map(|y| p.year.map(|py| i64::from(py) >= y).unwrap_or(false))
                    .unwrap_or(true)
                && year_max
                    .map(|y| p.year.map(|py| i64::from(py) <= y).unwrap_or(false))
                    .unwrap_or(true)
        })
        .map(|(idx, _)| idx)
        .collect();

    // Match set: fts5 (query given) or catalog order (browse).
    let ranked: Vec<usize> = match query.as_deref() {
        None => browse_order(catalog, &filtered),
        Some(q) => {
            let Some(expression) = build_match(q) else {
                // A query with nothing searchable in it (punctuation only)
                // matches nothing — an honest empty result, never a browse
                // of the whole catalog dressed up as a match.
                return Outcome::Text("No publications match.".to_string());
            };
            let db_path = state.data_dir_path().join("index").join("fts5.db");
            if !db_path.is_file() {
                return Outcome::Text(
                    "The keyword index is not built yet — run build-index \
                     (POST /api/build-index)."
                        .to_string(),
                );
            }
            let pattern = match scope.as_deref() {
                Some("title") => format!("{{designation title}} : ({expression})"),
                Some("body") => format!("body : ({expression})"),
                _ => expression,
            };
            let ids = match fts::query(&db_path, &pattern, FTS_LIMIT) {
                Ok(ids) => ids,
                Err(error) => return Outcome::Text(format!("keyword search failed: {error}")),
            };
            let filtered_set: HashSet<usize> = filtered.iter().copied().collect();
            let mut matched: Vec<usize> = Vec::new();
            for id in &ids {
                if let Some(&idx) = catalog.by_id.get(id) {
                    if filtered_set.contains(&idx) {
                        matched.push(idx);
                    }
                }
            }
            if designation_shaped(query.as_deref().unwrap_or("")) {
                promote_designation(&mut matched, catalog, query.as_deref().unwrap_or(""));
            }
            matched
        }
    };

    // Edition grouping: same designation folds into its best-ranked match.
    let mut folded: Vec<usize> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for idx in ranked {
        let key = designation_key(&catalog.pubs[idx].designation);
        if seen.insert(key) {
            folded.push(idx);
        }
    }

    let total = folded.len();
    if total == 0 {
        return Outcome::Text("No publications match.".to_string());
    }
    let start = ((page - 1) * PAGE_SIZE as i64) as usize;
    let end = (start + PAGE_SIZE).min(total);
    let mut out = format!(
        "{total} publications match; {} to {} below.",
        start + 1,
        end
    );
    for idx in &folded[start..end] {
        out.push_str("\n\n");
        out.push_str(&search_entry(
            state,
            catalog,
            *idx,
            scope.as_deref(),
            query.as_deref(),
        ));
    }
    if end < total {
        out.push_str(&format!("\n\nMore: page {}.", page + 1));
    }
    Outcome::Text(out)
}

/// Catalog-order listing for a filter-only browse.
fn browse_order(catalog: &Arc<Catalog>, indices: &[usize]) -> Vec<usize> {
    let mut all: Vec<usize> = indices.to_vec();
    all.sort_by(|&a, &b| {
        let pa = &catalog.pubs[a];
        let pb = &catalog.pubs[b];
        normalize_space(&pa.designation.to_ascii_lowercase())
            .cmp(&normalize_space(&pb.designation.to_ascii_lowercase()))
            .then_with(|| pb.edition_date.cmp(&pa.edition_date))
            .then_with(|| pa.id.cmp(&pb.id))
    });
    all
}

/// One search entry (upstream template + the card's local additions).
fn search_entry(
    state: &AppState,
    catalog: &Arc<Catalog>,
    idx: usize,
    scope: Option<&str>,
    query: Option<&str>,
) -> String {
    let p = &catalog.pubs[idx];
    let year = p
        .year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "?".to_string());
    let mut entry = format!("## {}: {}", p.designation, p.title);
    entry.push_str(&format!(
        "\nid: {} ({year}, {}, {}, {})",
        p.id,
        p.status,
        branch_display(&p.branch),
        p.pub_type
    ));
    entry.push_str(&format!("\n{}", vault_url(&p.id)));

    // Local MD path + public PDF/EPUB URLs come from the extracted file
    // (frontmatter); a missing extraction simply leaves those lines out —
    // never invented.
    if let Ok(text) = read_md_normalized(state.data_dir_path(), p) {
        if let Some(local) = md_file(state.data_dir_path(), p) {
            entry.push_str(&format!("\nLocal MD: {}", local.display()));
        }
        let frontmatter = parse_frontmatter(&text);
        if let Some(pdf) = frontmatter.get("pdf").filter(|u| !u.is_empty()) {
            entry.push_str(&format!("\nPDF: {pdf}"));
            if let Some(epub) = epub_url_from_pdf(pdf) {
                entry.push_str(&format!("\nEPUB: {epub}"));
            }
        }
        // Passage rules (probe-derived): title-scope entries show the
        // purpose paragraph ("Purpose: ..."); body/unscoped query entries
        // show the match context; browse entries show the purpose.
        let passage = match (scope, query) {
            (Some("title"), _) => purpose_passage(&text),
            (_, Some(q)) => passage_for(&text, q).or_else(|| purpose_passage(&text)),
            (None, None) => purpose_passage(&text),
            (Some(_), None) => purpose_passage(&text),
        };
        if let Some(passage) = passage {
            entry.push_str(&format!("\n> {passage}"));
        }
    }
    entry
}

/// `function` filter, best-effort onto family/group (documented divergence:
/// the upstream taxonomy has no local column; "other" and unknown values
/// match nothing — never a fake taxonomy, never everything).
fn function_matches(function: &str, family: &str, group: &str) -> bool {
    let needles: &[&str] = match function.trim().to_ascii_lowercase().as_str() {
        "sustainment" => &["sustain", "supply", "maintenance"],
        "comms-signal" => &["signal", "communicat", "telecom"],
        "small-unit-tactics" => &["tactic", "infantry", "small unit"],
        "fires" => &["fire", "artillery", "missile", "mortar"],
        "engineering" => &["engineer"],
        "doctrine-philosophy" => &["doctrine", "philosophy"],
        "leadership-training" => &["leadership", "leader"],
        "marksmanship-weapons" => &["marksmanship", "weapon", "small arms", "shooting"],
        "medical-tccc" => &["medical", "casualty", "tccc", "health"],
        "recon-intel" => &["recon", "intel", "intelligence"],
        "aviation" => &["aviation", "aircraft", "flight"],
        "cbrn" => &["cbrn", "chemical", "biological", "radiological", "nuclear"],
        "fieldcraft-survival" => &["fieldcraft", "survival", "evade", "evasion"],
        _ => return false,
    };
    let hay = format!("{family} {group}").to_ascii_lowercase();
    needles.iter().any(|needle| hay.contains(needle))
}

/// FTS5 MATCH expression builder: quoted phrases stay together; bare words
/// become quoted single tokens (special-char safe; porter still stems them
/// — verified against the bundled SQLite).
fn build_match(query: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut rest = query;
    loop {
        let Some(open) = rest.find('"') else {
            for word in rest.split_whitespace() {
                push_word(&mut parts, word);
            }
            break;
        };
        for word in rest[..open].split_whitespace() {
            push_word(&mut parts, word);
        }
        rest = &rest[open + 1..];
        let Some(close) = rest.find('"') else {
            // Unterminated quote: the remainder is bare words.
            for word in rest.split_whitespace() {
                push_word(&mut parts, word);
            }
            break;
        };
        let phrase = rest[..close].trim();
        if !phrase.is_empty() {
            parts.push(format!("\"{}\"", phrase.replace('"', "")));
        }
        rest = &rest[close + 1..];
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}

/// Push one bare word as a quoted FTS5 token. Words with no ASCII
/// alphanumerics (bare "&", "-", em dashes) are DROPPED: quoting them
/// would build an empty phrase whose AND collapses the whole query to no
/// matches (verified against the tokenizer 2026-12-13). Quoted phrases
/// keep every character — the user's explicit grouping wins.
fn push_word(parts: &mut Vec<String>, word: &str) {
    let cleaned: String = word.chars().filter(|c| *c != '"').collect();
    if cleaned.is_empty() {
        return;
    }
    if !cleaned.chars().any(|c| c.is_ascii_alphanumeric()) {
        return;
    }
    parts.push(format!("\"{cleaned}\""));
}

/// Designation-shaped query ("FM 3-21.8", "NAVEDTRA 14027", "JP 3-09.3").
fn designation_shaped(query: &str) -> bool {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.len() < 2 {
        return false;
    }
    let first = tokens[0];
    if !(2..=10).contains(&first.len()) {
        return false;
    }
    if !first.chars().all(|c| c.is_ascii_uppercase()) {
        return false;
    }
    tokens[1..].iter().all(|token| {
        !token.is_empty()
            && token.chars().any(|c| c.is_ascii_digit())
            && token
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
    })
}

/// Promotion for designation-shaped queries: exact designation first, then
/// designation containment, then title containment, then the rest — stable
/// within tiers (FTS rank order preserved). Upstream shows the same shape
/// (the exact "FM 3-21.8" tops a 113-match result set).
fn promote_designation(candidates: &mut [usize], catalog: &Arc<Catalog>, query: &str) {
    let needle = normalize_space(&query.trim().to_ascii_lowercase());
    let tier_of = |idx: usize| -> u8 {
        let p = &catalog.pubs[idx];
        let designation = normalize_space(&p.designation.to_ascii_lowercase());
        let title = normalize_space(&p.title.to_ascii_lowercase());
        if designation == needle {
            0
        } else if designation.contains(&needle) {
            1
        } else if title.contains(&needle) {
            2
        } else {
            3
        }
    };
    candidates.sort_by_key(|idx| tier_of(*idx));
}

// ---------------------------------------------------------------------------
// get_publication
// ---------------------------------------------------------------------------

fn get_publication(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    catalog: &Arc<Catalog>,
    state: &AppState,
) -> Outcome {
    let id = match arg_id(args, "get_publication") {
        Ok(id) => id,
        Err(outcome) => return outcome,
    };
    let Some(p) = catalog.get(&id) else {
        return unknown_publication(&id);
    };
    let text = match read_md_normalized(state.data_dir_path(), p) {
        Ok(text) => text,
        Err(error) => {
            return Outcome::Text(format!(
                "cannot read the Markdown for {id}: {error} — run extract \
                 (POST /api/extract)."
            ))
        }
    };
    let frontmatter = parse_frontmatter(&text);
    let headings = headings_of(&text);

    let mut out = format!("# {}: {}\n", p.designation, p.title);
    out.push_str(&format!("id: {}\n", p.id));
    out.push_str(&format!("Edition: {} ({})\n", p.edition_date, p.status));
    out.push_str(&format!("{}, {}\n", branch_display(&p.branch), p.pub_type));
    if let Some(proponent) = frontmatter.get("proponent").filter(|v| !v.is_empty()) {
        out.push_str(&format!("Proponent: {proponent}\n"));
    }
    if let Some(distribution) = frontmatter
        .get("distribution_statement")
        .filter(|v| !v.is_empty())
    {
        out.push_str(&format!("Distribution: {distribution}\n"));
    }
    if let Some(purpose) = extract_purpose(&text) {
        out.push_str(&format!("\nPurpose: {purpose}\n"));
    }

    out.push_str(&format!("\nVault page: {}\n", vault_url(&p.id)));
    if let Some(pdf) = frontmatter.get("pdf").filter(|v| !v.is_empty()) {
        out.push_str(&format!("PDF: {pdf}\n"));
        if let Some(epub) = epub_url_from_pdf(pdf) {
            out.push_str(&format!("EPUB: {epub}\n"));
        }
    }

    let cites = distinct_cites(catalog, &p.id).len();
    let cited_by = catalog.cited_by.get(&p.id).copied().unwrap_or(0);
    let publications = if cites == 1 {
        "publication"
    } else {
        "publications"
    };
    out.push_str(&format!(
        "\nCites {cites} {publications} and is cited by {cited_by}; get_citations lists them.\n"
    ));

    // Heading-derived TOC — NO page numbers (documented divergence: the MD
    // carries no page markers; upstream's numbers come from the PDF layer).
    out.push_str("\n## Contents\n");
    if headings.is_empty() {
        out.push_str("- (no headings found)\n");
    } else {
        for h in &headings {
            let indent = "  ".repeat(usize::from(h.level) - 1);
            out.push_str(&format!("{indent}- {}\n", h.title));
        }
    }

    // Other editions: same designation, different edition_date. Only when
    // any exist (upstream shows no such section for single-edition pubs).
    let key = designation_key(&p.designation);
    let mut others: Vec<&Pub> = catalog
        .pubs
        .iter()
        .filter(|o| o.id != p.id && designation_key(&o.designation) == key)
        .collect();
    others.sort_by(|a, b| {
        b.edition_date
            .cmp(&a.edition_date)
            .then_with(|| a.id.cmp(&b.id))
    });
    if !others.is_empty() {
        out.push_str("\n## Other editions\n");
        for o in others {
            out.push_str(&format!("- {} ({}, {})\n", o.id, o.edition_date, o.status));
        }
    }

    Outcome::Text(out)
}

fn unknown_publication(id: &str) -> Outcome {
    Outcome::Text(format!(
        "No publication \"{id}\" in the Vault.  Use the id search_vault gives."
    ))
}

// ---------------------------------------------------------------------------
// read_publication
// ---------------------------------------------------------------------------

fn read_publication(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    catalog: &Arc<Catalog>,
    state: &AppState,
) -> Outcome {
    let id = match arg_id(args, "read_publication") {
        Ok(id) => id,
        Err(outcome) => return outcome,
    };
    let Some(p) = catalog.get(&id) else {
        return unknown_publication(&id);
    };
    let text = match read_md_normalized(state.data_dir_path(), p) {
        Ok(text) => text,
        Err(error) => {
            return Outcome::Text(format!(
                "cannot read the Markdown for {id}: {error} — run extract \
                 (POST /api/extract)."
            ))
        }
    };

    let find = arg_str(args, "find")
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty());
    let start_arg = match arg_int(args, "start") {
        Ok(v) => v,
        Err(message) => return validation("read_publication", "start", &message),
    };
    if start_arg.map(|s| s < 0).unwrap_or(false) {
        return validation(
            "read_publication",
            "start",
            "Too small: expected number to be >=0",
        );
    }

    let total_chars = text.chars().count();
    let charmap = CharMap::new(&text);

    let (start_byte, end_byte) = if let Some(find) = find.as_deref() {
        // Heading mode wins: exact normalized match, then containment.
        let headings = headings_of(&text);
        if let Some(idx) = find_heading(&headings, find) {
            let h = &headings[idx];
            let mut end = headings[idx + 1..]
                .iter()
                .find(|n| n.level <= h.level)
                .map(|n| n.byte)
                .unwrap_or(text.len());
            if end - h.byte > WINDOW {
                end = window_end(&text, h.byte);
            }
            (h.byte, end)
        } else if let Some((pos, section_end)) = word_mode_start(&text, find) {
            // Heading hits return their containing section (probe round 5);
            // other hits take the ~12k window, line-backoff aligned.
            let mut end = section_end.unwrap_or_else(|| window_end(&text, pos));
            if end - pos > WINDOW {
                end = window_end(&text, pos);
            }
            (pos, end)
        } else {
            return Outcome::Text(format!(
                "\"{find}\" isn't in {}: {} ({} characters).  Try other \
                 words, a heading from get_publication, or search_vault.",
                p.designation,
                p.title,
                thousands(total_chars)
            ));
        }
    } else if let Some(start) = start_arg {
        let start_char = start as usize;
        if start_char >= total_chars {
            return Outcome::Text(format!(
                "\"start\" {start} is past the end of the publication \
                 ({total} characters).",
                total = thousands(total_chars)
            ));
        }
        let start = line_start_of(&text, charmap.byte_of(start_char));
        (start, window_end(&text, start))
    } else {
        (0, window_end(&text, 0))
    };

    let body = text[start_byte..end_byte].trim_end_matches('\n');
    let continue_line = if end_byte < text.len() {
        // Upstream prints the raw offset with NO thousands separators
        // (probe round 4, 2026-12-13: "Continue with start: 11881"), while
        // the frame header groups its digits ("Characters 0 to 11,881").
        format!("Continue with start: {}", charmap.char_of(end_byte))
    } else {
        "End of the publication.".to_string()
    };
    let out = format!(
        "# {}: {}\nCharacters {} to {} of {}.  Vault page: {}\n\n{}\n\n{continue_line}",
        p.designation,
        p.title,
        thousands(charmap.char_of(start_byte)),
        thousands(charmap.char_of(end_byte)),
        thousands(total_chars),
        vault_url(&p.id),
        body
    );
    Outcome::Text(out)
}

/// Heading match: exact normalized equality first, then containment in
/// document order (find="cover" matches the "Minimum Cover Requirements"
/// heading — probe-verified 2026-12-12).
fn find_heading(headings: &[Heading], find: &str) -> Option<usize> {
    let needle = normalize_space(&find.trim().to_ascii_lowercase());
    if needle.is_empty() {
        return None;
    }
    if let Some(idx) = headings
        .iter()
        .position(|h| normalize_space(&h.title.to_ascii_lowercase()) == needle)
    {
        return Some(idx);
    }
    headings
        .iter()
        .position(|h| normalize_space(&h.title.to_ascii_lowercase()).contains(&needle))
}

/// Word-mode start: phrase first, then the first line holding every word,
/// then the densest passage; frontmatter and contents regions are skipped.
/// Returns (line-start of the hit, section end when the hit sits on a
/// heading line). Probe round 5 (2026-12-13): upstream's word mode
/// returns the CONTAINING SECTION for heading hits — navedtra's title
/// heading at 1,015 runs to the next same-or-higher-level heading (PREFACE
/// at 4,089; body 3,072 chars = 4,089 - 1,015 - 2 after rstrip) — and
/// never searches the frontmatter (local phrase hits at 63/51 were the
/// frontmatter title lines).
fn word_mode_start(text: &str, find: &str) -> Option<(usize, Option<usize>)> {
    let fm_end = frontmatter_end(text);
    let lower = text.to_ascii_lowercase();
    let regions = contents_regions(text);
    let words: Vec<String> = find
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect();
    if words.is_empty() {
        return None;
    }
    let headings = headings_of(text);
    let section_end_at = |start: usize| -> Option<usize> {
        let idx = headings.iter().position(|h| h.byte == start)?;
        headings[idx + 1..]
            .iter()
            .find(|n| n.level <= headings[idx].level)
            .map(|n| n.byte)
    };
    // 1. The phrase as given (trimmed, case-folded substring).
    let needle = find.trim().to_ascii_lowercase();
    if let Some(pos) = first_outside(&lower, &needle, &regions, fm_end) {
        let start = line_start_of(text, pos);
        return Some((start, section_end_at(start)));
    }
    // 2. The first line holding every word (frontmatter/contents skipped).
    let mut offset = fm_end;
    for line in text[fm_end..].split_inclusive('\n') {
        let in_toc = regions.iter().any(|(s, e)| offset >= *s && offset < *e);
        if !in_toc {
            let line_lower = &lower[offset..offset + line.len()];
            if words.iter().all(|w| line_lower.contains(w.as_str())) {
                let start = line_start_of(text, offset);
                return Some((start, section_end_at(start)));
            }
        }
        offset += line.len();
    }
    // 3. The passage with the most of them (densest window; earliest wins).
    let mut best: Option<(usize, usize)> = None;
    let mut pos = fm_end;
    while pos < lower.len() {
        let win_end = (pos + DENSE_WINDOW).min(lower.len());
        let window = &lower[pos..win_end];
        let score = words.iter().filter(|w| window.contains(w.as_str())).count();
        let in_toc = regions.iter().any(|(s, e)| pos >= *s && pos < *e);
        if score > 0 && !in_toc && best.map(|(s, _)| score > s).unwrap_or(true) {
            best = Some((score, pos));
        }
        if win_end >= lower.len() {
            break;
        }
        pos += DENSE_STEP;
    }
    best.map(|(_, pos)| (line_start_of(text, pos), None))
}

/// The byte offset just past the leading frontmatter block (0 when there
/// is none). Word search never reads the frontmatter (probe round 5).
fn frontmatter_end(text: &str) -> usize {
    let (prefix_len, body) = if let Some(rest) = text.strip_prefix("---\n") {
        (4, rest)
    } else if let Some(rest) = text.strip_prefix("---\r\n") {
        (5, rest)
    } else {
        return 0;
    };
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        if line.trim_end_matches(['\n', '\r']) == "---" {
            return prefix_len + offset + line.len();
        }
        offset += line.len();
    }
    0
}

fn first_outside(
    lower: &str,
    needle: &str,
    regions: &[(usize, usize)],
    from: usize,
) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let mut pos = from;
    while pos < lower.len() {
        let rel = lower[pos..].find(needle)?;
        pos += rel;
        if !regions.iter().any(|(s, e)| pos >= *s && pos < *e) {
            return Some(pos);
        }
        pos += 1;
    }
    None
}

/// Headings whose text is a contents marker (region = marker to the next
/// same-or-higher-level heading).
fn contents_regions(text: &str) -> Vec<(usize, usize)> {
    let headings = headings_of(text);
    let mut regions = Vec::new();
    for (idx, h) in headings.iter().enumerate() {
        let title = h.title.trim().to_ascii_lowercase();
        if title == "contents" || title.starts_with("table of contents") {
            let end = headings[idx + 1..]
                .iter()
                .find(|n| n.level <= h.level)
                .map(|n| n.byte)
                .unwrap_or(text.len());
            regions.push((h.byte, end));
        }
    }
    regions
}

// ---------------------------------------------------------------------------
// get_citations
// ---------------------------------------------------------------------------

fn get_citations(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    catalog: &Arc<Catalog>,
) -> Outcome {
    let id = match arg_id(args, "get_citations") {
        Ok(id) => id,
        Err(outcome) => return outcome,
    };
    let Some(p) = catalog.get(&id) else {
        return unknown_publication(&id);
    };

    // Cites: edges aggregated by cited_designation (mentions summed;
    // first-appearance order preserved for the stable count sort).
    let mut order: Vec<String> = Vec::new();
    let mut mentions: HashMap<String, u64> = HashMap::new();
    let mut targets: HashMap<String, Option<String>> = HashMap::new();
    for edge in &catalog.edges {
        if edge.source_id != id {
            continue;
        }
        *mentions.entry(edge.cited_designation.clone()).or_insert(0) += edge.mentions;
        if !targets.contains_key(&edge.cited_designation) {
            targets.insert(edge.cited_designation.clone(), edge.target_id.clone());
            order.push(edge.cited_designation.clone());
        }
    }
    let mut cited: Vec<(String, u64)> = order.iter().map(|d| (d.clone(), mentions[d])).collect();
    cited.sort_by_key(|a| std::cmp::Reverse(a.1));

    // Cited-by: edges landing on this id, unique citing publications,
    // sorted by designation (upstream's cited-by order is alphabetical).
    let mut citing: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for edge in &catalog.edges {
        if edge.target_id.as_deref() == Some(id.as_str()) && seen.insert(edge.source_id.clone()) {
            let designation = catalog
                .node_rows
                .get(&edge.source_id)
                .and_then(|n| {
                    if n.designation.is_empty() {
                        None
                    } else {
                        Some(n.designation.clone())
                    }
                })
                .or_else(|| {
                    catalog
                        .get(&edge.source_id)
                        .map(|pub_| pub_.designation.clone())
                })
                .unwrap_or_else(|| edge.source_id.clone());
            citing.push((edge.source_id.clone(), designation));
        }
    }
    // Upstream's cited-by order is case-SENSITIVE designation order —
    // verified live 2026-12-13: "FM 3-04…" precedes "Fit to Serve…"
    // ('M' < 'i'); a case-insensitive key misplaced 25 of adp_1-01's 83
    // lines. Stable sort keeps the upstream list order for equal
    // designations.
    citing.sort_by(|a, b| a.1.cmp(&b.1));

    let mut out = format!("# {}: {}\n", p.designation, p.title);
    out.push_str(&format!("\n## Cites ({})\n", cited.len()));
    if cited.is_empty() {
        out.push_str("Nothing in the Vault.\n");
    } else {
        for (designation, count) in &cited {
            let node = catalog.node_rows.get(designation);
            let title = node.map(|n| n.title.trim()).filter(|t| !t.is_empty());
            match targets.get(designation).and_then(|t| t.as_ref()) {
                Some(target_id) => {
                    let mut line = String::from("- ");
                    match title {
                        Some(title) => line.push_str(&format!("{designation}: {title}")),
                        None => line.push_str(designation),
                    }
                    line.push_str(&format!(" (cited {count}x; id {target_id})"));
                    if let Some(url) = node.and_then(|n| n.vault_url.clone()) {
                        line.push_str(&format!(" {url}"));
                    }
                    out.push_str(&line);
                    out.push('\n');
                }
                None => {
                    out.push_str(&format!(
                        "- {designation} (cited {count}x; not in the Vault)\n"
                    ));
                }
            }
        }
    }

    out.push_str(&format!("\n## Cited by ({})\n", citing.len()));
    if citing.is_empty() {
        out.push_str("Nothing in the Vault.\n");
    } else {
        for (source_id, designation) in &citing {
            let node = catalog.node_rows.get(source_id);
            let title = node
                .map(|n| n.title.trim())
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    catalog
                        .get(source_id)
                        .map(|pub_| pub_.title.trim().to_string())
                        .filter(|t| !t.is_empty())
                });
            let url = node
                .and_then(|n| n.vault_url.clone())
                .unwrap_or_else(|| vault_url(source_id));
            let mut line = String::from("- ");
            match title {
                Some(title) => line.push_str(&format!("{designation}: {title}")),
                None => line.push_str(designation),
            }
            line.push_str(&format!(" (id {source_id}) {url}"));
            out.push_str(&line);
            out.push('\n');
        }
    }

    Outcome::Text(out)
}

fn distinct_cites(catalog: &Arc<Catalog>, id: &str) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    for edge in &catalog.edges {
        if edge.source_id == id {
            seen.insert(edge.cited_designation.clone());
        }
    }
    seen.into_iter().collect()
}

// ---------------------------------------------------------------------------
// Markdown helpers
// ---------------------------------------------------------------------------

/// One MD heading (byte offset of its `#`, level 1-6, trimmed title).
struct Heading {
    byte: usize,
    level: u8,
    title: String,
}

fn headings_of(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if let Some(rest) = trimmed.strip_prefix('#') {
            // Count the stripped '#' too: "# X" is level 1. Counting only the
            // remainder gave H1s level 0, which failed the 1..=6 gate and
            // dropped every H1 from the heading list.
            let level = 1 + rest.chars().take_while(|&c| c == '#').count();
            if (1..=6).contains(&level) {
                let after = &rest[level - 1..];
                if after.starts_with(' ') {
                    let title = after.trim();
                    if !title.is_empty() {
                        out.push(Heading {
                            byte: offset,
                            level: level as u8,
                            title: title.to_string(),
                        });
                    }
                }
            }
        }
        offset += line.len();
    }
    out
}

/// The leading YAML frontmatter block as key -> value (single-line values;
/// quoted values unquoted; first `:` splits key from value). Limitation,
/// documented: folded/multi-line YAML values are not supported (the corpus
/// does not carry them).
fn parse_frontmatter(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let rest = if let Some(r) = text.strip_prefix("---\n") {
        r
    } else if let Some(r) = text.strip_prefix("---\r\n") {
        r
    } else {
        return map;
    };
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed == "---" {
            break;
        }
        if trimmed.starts_with('#') {
            continue; // comment
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let mut value = value.trim().to_string();
            let bytes = value.as_bytes();
            if bytes.len() >= 2
                && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
                    || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
            {
                value = value[1..value.len() - 1].to_string();
            }
            map.insert(key.to_string(), value);
        }
    }
    map
}

/// The extracted MD file for a publication (traversal-safe inner path).
fn md_file(data_dir: &Path, p: &Pub) -> Option<PathBuf> {
    let (_zip_rel, inner) = catalog::split_zip_path(&p.md_path)?;
    let escapes = Path::new(inner).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    });
    if escapes {
        return None;
    }
    Some(data_dir.join("md").join(inner))
}

/// The publication's Markdown with CRLF normalized to LF (the read frame —
/// probe-verified: offsets and totals line up with upstream exactly).
fn read_md_normalized(data_dir: &Path, p: &Pub) -> Result<String, String> {
    let path = md_file(data_dir, p).ok_or_else(|| "md_path is not usable".to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).replace("\r\n", "\n"))
}

/// Purpose (best-effort): the first qualifying paragraph under the first
/// preface/introduction/summary-of-changes heading. Publications without
/// such a heading get no Purpose line (upstream's AFDD 2-3 shows the same
/// absence).
fn extract_purpose(text: &str) -> Option<String> {
    let headings = headings_of(text);
    let anchor = headings.iter().find(|h| {
        let title = h.title.trim().to_ascii_lowercase();
        title.starts_with("preface")
            || title.starts_with("introduction")
            || title.starts_with("summary of change")
    })?;
    let mut paragraph: Vec<&str> = Vec::new();
    for line in text[anchor.byte..].lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if let Some(joined) = take_paragraph(&mut paragraph) {
                return Some(joined);
            }
            continue;
        }
        if paragraph.is_empty() && is_block_marker(trimmed) {
            continue; // headings/quotes/tables do not start a paragraph
        }
        paragraph.push(trimmed);
    }
    take_paragraph(&mut paragraph)
}

fn take_paragraph(paragraph: &mut Vec<&str>) -> Option<String> {
    if paragraph.is_empty() {
        return None;
    }
    let joined = paragraph.join(" ");
    let qualifies = joined.chars().count() >= 40 && !is_block_marker(paragraph[0]);
    paragraph.clear();
    if qualifies {
        Some(joined)
    } else {
        None
    }
}

fn is_block_marker(line: &str) -> bool {
    line.starts_with('#')
        || line.starts_with('>')
        || line.starts_with('<')
        || line.starts_with('-')
        || line.starts_with('|')
        || line.starts_with("---")
}

/// Search-entry passage: ~300 characters around the query (phrase first,
/// then the first word), leading/trailing ellipses where truncated.
fn passage_for(text: &str, query: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut needles: Vec<String> = vec![query.trim().to_lowercase()];
    if let Some(first) = query.split_whitespace().next() {
        let first = first.to_lowercase();
        if first != needles[0] {
            needles.push(first);
        }
    }
    for needle in needles {
        let Some(pos) = lower.find(&needle) else {
            continue;
        };
        // Back up to a word boundary so the passage does not start mid-word.
        let mut start = pos;
        while start > 0 && !text.as_bytes()[start - 1].is_ascii_whitespace() {
            start -= 1;
        }
        let mut end = (start + 300).min(text.len());
        if end < text.len() {
            if let Some(rel) = text[end..].find(char::is_whitespace) {
                end += rel;
            }
        }
        let mut out = String::new();
        if start > 0 {
            out.push('…');
        }
        out.push_str(text[start..end].trim());
        if end < text.len() {
            out.push('…');
        }
        if !out.trim().is_empty() {
            return Some(out);
        }
    }
    None
}

/// Purpose passage for browse entries (upstream shows "Purpose: ..." where
/// a purpose paragraph exists; nothing where it does not).
fn purpose_passage(text: &str) -> Option<String> {
    extract_purpose(text).map(|purpose| {
        let count = purpose.chars().count();
        if count <= 300 {
            return format!("Purpose: {purpose}");
        }
        let taken: String = purpose.chars().take(300).collect();
        let boundary = taken.rfind(' ').unwrap_or(taken.len());
        format!("Purpose: {}…", taken[..boundary].trim_end())
    })
}

// ---------------------------------------------------------------------------
// Formatting + offset helpers
// ---------------------------------------------------------------------------

fn normalize_space(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn designation_key(designation: &str) -> String {
    normalize_space(&designation.trim().to_ascii_lowercase())
}

/// Comma-grouped integer ("655,091") — upstream's number style.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Public Vault page URL for a publication id (lowercase, `_`->`-`; the
/// pattern the probe corpus confirms for dated ids).
fn vault_url(id: &str) -> String {
    format!(
        "https://www.trex-arms.com/field-manual-vault/{}",
        id.to_ascii_lowercase().replace('_', "-")
    )
}

// ---------------------------------------------------------------------------
// semantic_search (v1.1 — additive; the four upstream tools stay frozen)
// ---------------------------------------------------------------------------

const SEMANTIC_K_DEFAULT: i64 = 10;
const SEMANTIC_K_MAX: i64 = 25;

pub(crate) fn semantic_search(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    catalog: &Arc<Catalog>,
    state: &AppState,
) -> Outcome {
    let Some(query) = arg_str(args, "query").filter(|q| !q.trim().is_empty()) else {
        return validation("semantic_search", "query", "Field required");
    };
    let k = match arg_int(args, "k") {
        Err(e) => return validation("semantic_search", "k", &e),
        Ok(Some(v)) if !(1..=SEMANTIC_K_MAX).contains(&v) => {
            return validation(
                "semantic_search",
                "k",
                &format!("expected 1..={SEMANTIC_K_MAX}"),
            )
        }
        Ok(v) => v.unwrap_or(SEMANTIC_K_DEFAULT),
    };
    let cfg = state.read_config();
    let data_dir = state.data_dir_path().to_path_buf();
    let hits = match crate::semantic::search_chunks(&data_dir, &cfg.model, &query, k as usize) {
        Ok(hits) => hits,
        Err(message) => return Outcome::Text(message),
    };
    let counts = crate::semantic::Store::counts_if_exists(&data_dir);
    let mut out = format!(
        "semantic search: top {} chunk{} across the Vault ({} vectors scanned)\n",
        hits.len(),
        if hits.len() == 1 { "" } else { "s" },
        counts.embedded
    );
    let mut pubs = std::collections::BTreeSet::new();
    for hit in &hits {
        match catalog.get(&hit.pub_id) {
            Some(pub_) => {
                pubs.insert(hit.pub_id.clone());
                out.push_str(&format!(
                    "\n## {} {}\nid: {} · score {:.3} · section: {}\n{}\n{}\n",
                    pub_.designation,
                    pub_.title,
                    hit.pub_id,
                    hit.score,
                    if hit.heading.is_empty() {
                        "(top)"
                    } else {
                        &hit.heading
                    },
                    hit.snippet,
                    vault_url(&hit.pub_id),
                ));
            }
            None => {
                out.push_str(&format!(
                    "\nid: {} · score {:.3} (stale: publication left the catalog — rebuild embeddings)\n{}\n",
                    hit.pub_id,
                    hit.score,
                    vault_url(&hit.pub_id)
                ));
            }
        }
    }
    if !pubs.is_empty() {
        out.push_str(&format!(
            "\n{} publication{} matched. For full text: read_publication with the id.",
            pubs.len(),
            if pubs.len() == 1 { "" } else { "s" }
        ));
    }
    Outcome::Text(out)
}

// ---------------------------------------------------------------------------
// ask_vault (v1.1 — additive; the four upstream tools stay frozen)
// ---------------------------------------------------------------------------

const ASK_K_DEFAULT: i64 = 6;
const ASK_K_MAX: i64 = 12;

/// One grounding passage for the ask prompt: the full chunk text (the
/// display snippet is for search output only) plus its section heading.
struct Passage {
    pub_id: String,
    heading: String,
    text: String,
}

/// Hybrid retrieval for ask: the semantic side (cosine over the built
/// vectors) first, then the keyword side fills any remaining slots with
/// FTS-ranked publications the semantic side missed. One passage per
/// publication — the best-scoring chunk for semantic hits, the first
/// stored chunk for keyword-only pubs. Errors name the next action (they
/// inherit `search_chunks` wording); a missing keyword index degrades
/// the supplement, never the answer (readiness tracks the index apart).
fn ask_passages(
    data_dir: &Path,
    model: &ModelEndpoint,
    question: &str,
    k: usize,
) -> Result<Vec<Passage>, String> {
    let mut passages: Vec<Passage> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Semantic side: ask for 2k hits so per-publication dedup still has a
    // chance to fill k passages.
    let hits = crate::semantic::search_chunks(data_dir, model, question, k * 2)?;
    let store = crate::semantic::Store::open(data_dir)
        .map_err(|e| format!("could not open vector store: {e}"))?;
    for hit in &hits {
        if passages.len() >= k {
            break;
        }
        if !seen.insert(hit.pub_id.clone()) {
            continue;
        }
        let (heading, text) = store
            .chunk_get(&hit.pub_id, hit.seq)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        passages.push(Passage {
            pub_id: hit.pub_id.clone(),
            heading,
            text,
        });
    }

    // Keyword side: the same FTS expression search_vault builds.
    if passages.len() < k {
        if let Some(pattern) = build_match(question) {
            let db = data_dir.join("index").join("fts5.db");
            if db.is_file() {
                // 4x headroom: top ranks overlap the semantic hits often.
                let ids = fts::query(&db, &pattern, k * 4).unwrap_or_default();
                for id in ids {
                    if passages.len() >= k {
                        break;
                    }
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    // Keyword-only pub: its first stored chunk.
                    let Some((heading, text)) =
                        store.chunk_get(&id, 0).map_err(|e| e.to_string())?
                    else {
                        continue;
                    };
                    passages.push(Passage {
                        pub_id: id,
                        heading,
                        text,
                    });
                }
            }
        }
    }
    Ok(passages)
}

/// The grounding protocol for the ask prompt: passages only, cite by id,
/// admit gaps. Kept as a system turn so the user turn stays pure data.
fn build_ask_prompt(question: &str, passages: &[Passage]) -> Vec<crate::semantic::ChatMessage> {
    let mut user = format!("Question: {question}\n");
    for (i, p) in passages.iter().enumerate() {
        let heading = if p.heading.is_empty() {
            "(top)"
        } else {
            &p.heading
        };
        user.push_str(&format!(
            "\nPassage {} [{}] — section: {heading}\n{}\n",
            i + 1,
            p.pub_id,
            p.text
        ));
    }
    vec![
        crate::semantic::ChatMessage {
            role: "system".to_string(),
            content: "You are a research assistant for the T.REX ARMS Field Manual Vault. \
Answer the question using ONLY the passages supplied below. Cite each source with its \
publication id in square brackets, e.g. [pub_id]. If the passages do not answer the \
question, say that the Vault passages do not cover it — do not guess and do not use \
outside knowledge."
                .to_string(),
        },
        crate::semantic::ChatMessage {
            role: "user".to_string(),
            content: user,
        },
    ]
}

/// Cited publication ids from the model's answer: every bracketed token
/// that exactly matches a supplied passage id, first-seen order, deduped.
/// Unknown bracket tokens are prose, not cites.
fn parse_citations(answer: &str, supplied: &[String]) -> Vec<String> {
    let mut cited: Vec<String> = Vec::new();
    let mut rest = answer;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else { break };
        let span = &after[..close];
        for token in span.split([',', ';', '\n', '\r', '\t', ' ']) {
            if token.is_empty() {
                continue;
            }
            if supplied.iter().any(|id| id == token) && !cited.iter().any(|c| c == token) {
                cited.push(token.to_string());
            }
        }
        rest = &after[close + 1..];
    }
    cited
}

pub(crate) fn ask_vault(
    args: Option<&serde_json::Map<String, serde_json::Value>>,
    catalog: &Arc<Catalog>,
    state: &AppState,
) -> Outcome {
    let Some(question) = arg_str(args, "question").filter(|q| !q.trim().is_empty()) else {
        return validation("ask_vault", "question", "Field required");
    };
    let k = match arg_int(args, "k") {
        Err(e) => return validation("ask_vault", "k", &e),
        Ok(Some(v)) if !(1..=ASK_K_MAX).contains(&v) => {
            return validation("ask_vault", "k", &format!("expected 1..={ASK_K_MAX}"))
        }
        Ok(v) => v.unwrap_or(ASK_K_DEFAULT),
    };
    let cfg = state.read_config();
    if cfg.model.base_url.trim().is_empty() || cfg.model.model.is_empty() {
        return Outcome::Text(
            "ask is not configured: set [model] base_url and model in config.toml".to_string(),
        );
    }
    let data_dir = state.data_dir_path().to_path_buf();
    let passages = match ask_passages(&data_dir, &cfg.model, &question, k as usize) {
        Ok(passages) if !passages.is_empty() => passages,
        Ok(_) => {
            return Outcome::Text(
                "ask found no passages for this question — try search_vault for keyword \
matches, or rephrase the question"
                    .to_string(),
            );
        }
        Err(message) => return Outcome::Text(message),
    };
    let client = crate::semantic::ChatClient::new(&cfg.model);
    let answer = match client.complete(&build_ask_prompt(&question, &passages)) {
        Ok(answer) if !answer.trim().is_empty() => answer,
        Ok(_) => {
            return Outcome::Text(
                "the chat model returned an empty answer — retry, or check [model] chat_model"
                    .to_string(),
            );
        }
        Err(message) => return Outcome::Text(message),
    };
    // Sources: what the answer cited; if it cited nothing, fall back to
    // every supplied passage so provenance never disappears.
    let supplied: Vec<String> = passages.iter().map(|p| p.pub_id.clone()).collect();
    let cited = parse_citations(&answer, &supplied);
    let sources: Vec<String> = if cited.is_empty() { supplied } else { cited };
    let mut out = answer.trim().to_string();
    out.push_str("\n\nSources:\n");
    for id in &sources {
        match catalog.get(id) {
            Some(pub_) => out.push_str(&format!(
                "- {}: {} (id: {}) {}\n",
                pub_.designation,
                pub_.title,
                id,
                vault_url(id)
            )),
            None => out.push_str(&format!(
                "- {id} (stale: publication left the catalog — rebuild embeddings) {}\n",
                vault_url(id)
            )),
        }
    }
    Outcome::Text(out)
}

/// Branch display names (probe corpus: "Navy", "Army", "Joint",
/// "Air Force"; "Marine Corps" is the documented guess for usmc — no
/// usmc pub was in the probe corpus).
fn branch_display(branch: &str) -> String {
    match branch.trim().to_ascii_lowercase().as_str() {
        "navy" => "Navy".to_string(),
        "army" => "Army".to_string(),
        "joint" => "Joint".to_string(),
        "af" => "Air Force".to_string(),
        "usmc" => "Marine Corps".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => "-".to_string(),
            }
        }
    }
}

/// EPUB URL from a frontmatter PDF URL (audit-verified same-path pattern).
fn epub_url_from_pdf(pdf: &str) -> Option<String> {
    if !pdf.starts_with("https://files.trex-arms.com/pdf/") {
        return None;
    }
    let epub = pdf.replacen("/pdf/", "/epub/", 1);
    epub.strip_suffix(".pdf").map(|base| format!("{base}.epub"))
}

/// Line start (byte) containing `pos`.
fn line_start_of(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0)
}

/// Window end: at most WINDOW characters from `start`, trimmed back to the
/// last newline at or below the cap (probe-verified: 0 -> 11,881).
fn window_end(text: &str, start: usize) -> usize {
    let total = text.len();
    let cap = (start + WINDOW).min(total);
    if cap >= total {
        return total;
    }
    match text[..cap].rfind('\n') {
        Some(nl) if nl > start => nl,
        _ => cap,
    }
}

/// Byte <-> character offset mapping (every offset in every answer is a
/// character offset — probe-verified against upstream's numbers).
struct CharMap(Vec<usize>);

impl CharMap {
    fn new(text: &str) -> Self {
        Self(text.char_indices().map(|(i, _)| i).collect())
    }

    /// Character index of the character starting at `byte`.
    fn char_of(&self, byte: usize) -> usize {
        self.0.partition_point(|&b| b < byte)
    }

    /// Byte offset of character `ch` (clamped to the text end).
    fn byte_of(&self, ch: usize) -> usize {
        self.0.get(ch).copied().unwrap_or_else(|| {
            self.0.last().copied().unwrap_or(0) + usize::from(!self.0.is_empty())
        })
    }
}

// ---------------------------------------------------------------------------
// Step 2 (glyph artifact) + step 5 (offline suite) tests — synthetic
// fixtures only (card constraint 4); fully offline (constraint 5).
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use sha2::{Digest, Sha256};
    use std::io::Write;

    /// Unique-per-test temp dir (parallel-safe; cleaned at test end).
    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vtrex-c3-tools-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tempdir create");
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// One synthetic publication for the offline tool tests.
    struct FakePub {
        id: &'static str,
        designation: &'static str,
        title: &'static str,
        body: &'static str,
    }

    const HEADER: &str = "id,designation,title,edition_date,status,collection,branch,pub_type,family,group,pdf_path,epub_path,md_path,sha256_pdf,sha256_epub,sha256_md";

    /// Build a synthetic corpus (index.csv + MD zips), extract it, build
    /// the fts5 index, and hand back an AppState wired to it.
    fn tool_env(root: &Path, pubs: &[FakePub]) -> AppState {
        let corpus = root.join("corpus");
        let data_dir = root.join("data");
        std::fs::create_dir_all(corpus.join("MD").join("glyph")).expect("MD dir");
        std::fs::create_dir_all(&data_dir).expect("data dir");

        let mut rows: Vec<String> = Vec::new();
        for pub_ in pubs {
            let zip_rel = format!("MD/glyph/{}.zip", pub_.id);
            let file = std::fs::File::create(corpus.join(&zip_rel)).expect("zip create");
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::FileOptions::<()>::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file(format!("{}.md", pub_.id), options)
                .expect("start_file");
            writer.write_all(pub_.body.as_bytes()).expect("write body");
            writer.finish().expect("finish zip");
            let sha = sha256_hex(pub_.body.as_bytes());
            rows.push(format!(
                "{},{},{},2020-01-01,active,glyph,army,FM,glyph,G,,,{}/{id}.md,,,{sha}",
                pub_.id,
                pub_.designation,
                pub_.title,
                zip_rel,
                id = pub_.id,
                sha = sha
            ));
        }
        let mut csv = String::from(HEADER);
        csv.push('\n');
        for row in rows {
            csv.push_str(&row);
            csv.push('\n');
        }
        std::fs::write(corpus.join("index.csv"), csv).expect("index.csv");

        let catalog = catalog::load(&corpus).expect("catalog load");
        assert_eq!(catalog.pubs.len(), pubs.len(), "every fake pub loaded");
        crate::extract::extract(&corpus, &data_dir, &catalog, &[], |_, _| {}).expect("extract");
        fts::build(&data_dir, &catalog, &[], |_, _| {}).expect("fts build");

        AppState::new(
            config::Config {
                corpus_path: corpus.display().to_string(),
                ..config::Config::default()
            },
            data_dir,
            "127.0.0.1:0".to_string(),
        )
    }

    /// Run one tool call and pull the single text block out (upstream's
    /// shape). Panics on an `isError` answer — the offline suite never
    /// expects tool errors except where a test asks for one.
    fn call(state: &AppState, tool: &str, arguments: serde_json::Value) -> String {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let result = runtime
            .block_on(call_tool(state, tool, arguments.as_object()))
            .clone();
        assert_ne!(
            result.is_error,
            Some(true),
            "{tool} returned an error answer"
        );
        let mut text = String::new();
        for block in &result.content {
            if let Some(content) = block.as_text() {
                text.push_str(&content.text);
            }
        }
        text
    }

    // -- glyph artifact policy (step 2) --------------------------------------

    const GLYPH_ALPHA: FakePub = FakePub {
        id: "pub_alpha",
        designation: "FM 7-0",
        title: "Alpha With A Glyph Artifact",
        // No stray digit-1 anywhere in alpha (heading says "Chapter One")
        // so the bare "1 & 3" AND-query tests exactly the artifact.
        body: "---\nid: pub_alpha\n---\n\n# Chapter One\n\nThe platoon advances at first light. Phase row: l&3 in the source text layer (digit one rendered as lowercase L).\n",
    };
    const GLYPH_BETA: FakePub = FakePub {
        id: "pub_beta",
        designation: "FM 7-1",
        title: "Beta With Clean Digits",
        body: "---\nid: pub_beta\n---\n\n# Chapter 1\n\nSection 1 & 3 covers the clean digits case without artifacts.\n",
    };

    #[test]
    fn extract_purpose_finds_the_first_preface_paragraph() {
        let text = "---\nid: x\n---\n\n# TITLE\n\nintro text\n\n# PREFACE\n\nBy enrolling in this self-study course, you demonstrate a desire to improve yourself.\n\nSecond paragraph.\n";
        assert_eq!(
            extract_purpose(text).as_deref(),
            Some("By enrolling in this self-study course, you demonstrate a desire to improve yourself.")
        );
        // No anchor heading -> None (never invented).
        let no_anchor = "---\nid: y\n---\n\n# TITLE\n\njust text\n";
        assert_eq!(extract_purpose(no_anchor), None);
    }

    #[test]
    fn word_mode_skips_frontmatter_and_returns_sections_for_heading_hits() {
        let text = "---\nid: x\ntitle: \"Construction Electrician Intermediate\"\n---\n\n# TITLE HEADING Construction Electrician Intermediate\n\nbody text\n\n# NEXT SECTION\nmore\n";
        // The phrase lives in the frontmatter title AND the H1 heading —
        // the hit must skip the frontmatter and land on the heading line.
        let (start, section_end) =
            word_mode_start(text, "Construction Electrician Intermediate").unwrap();
        assert!(
            text[start..].starts_with("# TITLE HEADING"),
            "frontmatter leaked into the hit: {start}"
        );
        // Heading hit -> the containing section (to the next same-or-higher
        // level heading), probe round 5 semantics.
        assert_eq!(section_end, Some(text.find("# NEXT SECTION").unwrap()));
        // A body-only phrase gets no section (the caller takes the ~12k window).
        let (start2, section_end2) = word_mode_start(text, "body text").unwrap();
        assert!(text[start2..].starts_with("body text"));
        assert_eq!(section_end2, None);
    }

    #[test]
    fn glyph_lookalikes_are_never_conflated_in_either_direction() {
        let root = tempdir("conflate");
        let state = tool_env(&root, &[GLYPH_ALPHA, GLYPH_BETA]);

        // A legitimate l reaches the legitimate word...
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "platoon"}),
        );
        assert!(hits.contains("pub_alpha"), "{hits}");
        assert!(!hits.contains("pub_beta"), "{hits}");

        // ...and a query with the digit-1 substituted for it does NOT
        // reach that word (no blanket l->1 substitution, ever).
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "plat10on"}),
        );
        assert_eq!(hits, "No publications match.", "{hits}");

        // The artifact form is searchable in its own shape only.
        let hits = call(&state, "search_vault", serde_json::json!({"query": "l&3"}));
        assert!(hits.contains("pub_alpha"), "{hits}");
        assert!(!hits.contains("pub_beta"), "{hits}");

        // A clean "1 & 3" query matches the clean-digits publication and
        // NOT the artifact one — the limitation is real, not paper.
        // (Bare words AND together; the quoted phrase demands adjacency.)
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "1 & 3"}),
        );
        assert!(hits.contains("pub_beta"), "{hits}");
        assert!(!hits.contains("pub_alpha"), "{hits}");
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "\"1 & 3\""}),
        );
        assert!(hits.contains("pub_beta"), "{hits}");
        assert!(!hits.contains("pub_alpha"), "{hits}");
        // The artifact stays searchable as a phrase too.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "\"l&3\""}),
        );
        assert!(hits.contains("pub_alpha"), "{hits}");
        assert!(!hits.contains("pub_beta"), "{hits}");

        cleanup(&root);
    }

    #[test]
    fn read_publication_never_rewrites_corpus_text() {
        let root = tempdir("verbatim");
        let state = tool_env(&root, &[GLYPH_ALPHA]);

        let text = call(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_alpha"}),
        );
        assert!(
            text.contains("The platoon advances at first light."),
            "verbatim sentence missing: {text}"
        );
        assert!(text.contains("l&3"), "artifact form missing: {text}");
        assert!(!text.contains("plat10on"), "substitution leaked in: {text}");
        assert!(!text.contains("platl00n"), "substitution leaked in: {text}");
        assert!(!text.contains("Phase row: 1&3"), "digits invented: {text}");

        // get_publication carries the designation digits untouched too.
        let detail = call(
            &state,
            "get_publication",
            serde_json::json!({"id": "pub_alpha"}),
        );
        assert!(detail.contains("FM 7-0"), "{detail}");

        cleanup(&root);
    }

    #[test]
    fn match_builder_keeps_lookalikes_and_drops_punctuation_words() {
        assert_eq!(build_match("platoon").as_deref(), Some("\"platoon\""));
        assert_eq!(build_match("plat10on").as_deref(), Some("\"plat10on\""));
        // Bare punctuation words are dropped (an empty phrase would AND
        // the whole query to nothing); alphanumeric words survive.
        assert_eq!(build_match("1 & 3").as_deref(), Some("\"1\" AND \"3\""));
        // Quoted phrases keep every character — explicit grouping wins.
        assert_eq!(build_match("\"l&3\"").as_deref(), Some("\"l&3\""));
        // Punctuation-only queries build nothing at all.
        assert_eq!(build_match("???"), None);
        assert_eq!(build_match("&"), None);
        // Whitespace normalization never touches characters.
        assert_eq!(normalize_space("l  1"), "l 1");
    }

    #[test]
    fn punctuation_only_queries_match_nothing_not_everything() {
        let root = tempdir("punct");
        let state = tool_env(&root, &[GLYPH_ALPHA, GLYPH_BETA]);
        for query in ["???", "&", "-"] {
            let hits = call(&state, "search_vault", serde_json::json!({"query": query}));
            assert_eq!(hits, "No publications match.", "query {query:?}: {hits}");
        }
        cleanup(&root);
    }

    // -- step 5: filters, phrase integrity, designation matching, edition
    //    grouping, read paging, citation graph — synthetic fixtures only,
    //    no network, no corpus data.

    /// Full-column row spec — the filter/edition/pagination tests need
    /// catalog variation the fixed glyph fixtures can't express.
    struct ToolRow {
        id: String,
        designation: String,
        title: String,
        edition_date: String,
        status: String,
        branch: String,
        pub_type: String,
        family: String,
        group: String,
        body: String,
    }

    impl ToolRow {
        fn new(id: &str, designation: &str, title: &str, body: &str) -> Self {
            Self {
                id: id.to_string(),
                designation: designation.to_string(),
                title: title.to_string(),
                edition_date: "2020-01-01".to_string(),
                status: "active".to_string(),
                branch: "army".to_string(),
                pub_type: "FM".to_string(),
                family: "glyph".to_string(),
                group: "G".to_string(),
                body: body.to_string(),
            }
        }
    }

    /// tool_env with per-row catalog columns and an optional
    /// citation-map/{nodes,edges}.csv pair for the citation-graph test.
    fn tool_env_rows(
        root: &Path,
        rows: &[ToolRow],
        citation_map: Option<(&str, &str)>,
    ) -> AppState {
        let corpus = root.join("corpus");
        let data_dir = root.join("data");
        std::fs::create_dir_all(corpus.join("MD").join("glyph")).expect("MD dir");
        std::fs::create_dir_all(&data_dir).expect("data dir");

        let mut csv = String::from(HEADER);
        csv.push('\n');
        for row in rows {
            let zip_rel = format!("MD/glyph/{}.zip", row.id);
            let file = std::fs::File::create(corpus.join(&zip_rel)).expect("zip create");
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::FileOptions::<()>::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file(format!("{}.md", row.id), options)
                .expect("start_file");
            writer.write_all(row.body.as_bytes()).expect("write body");
            writer.finish().expect("finish zip");
            let sha = sha256_hex(row.body.as_bytes());
            csv.push_str(&format!(
                "{},{},{},{},{},glyph,{},{},{},{},,,{}/{id}.md,,,{sha}\n",
                row.id,
                row.designation,
                row.title,
                row.edition_date,
                row.status,
                row.branch,
                row.pub_type,
                row.family,
                row.group,
                zip_rel,
                id = row.id,
                sha = sha
            ));
        }
        std::fs::write(corpus.join("index.csv"), csv).expect("index.csv");
        if let Some((nodes, edges)) = citation_map {
            let map_dir = corpus.join("citation-map");
            std::fs::create_dir_all(&map_dir).expect("citation-map dir");
            std::fs::write(map_dir.join("nodes.csv"), nodes).expect("nodes.csv");
            std::fs::write(map_dir.join("edges.csv"), edges).expect("edges.csv");
        }

        let catalog = catalog::load(&corpus).expect("catalog load");
        assert_eq!(catalog.pubs.len(), rows.len(), "every row loaded");
        crate::extract::extract(&corpus, &data_dir, &catalog, &[], |_, _| {}).expect("extract");
        fts::build(&data_dir, &catalog, &[], |_, _| {}).expect("fts build");

        AppState::new(
            config::Config {
                corpus_path: corpus.display().to_string(),
                ..config::Config::default()
            },
            data_dir,
            "127.0.0.1:0".to_string(),
        )
    }

    /// A tool call expected to answer `isError`; returns its text.
    fn call_err(state: &AppState, tool: &str, arguments: serde_json::Value) -> String {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let result = runtime
            .block_on(call_tool(state, tool, arguments.as_object()))
            .clone();
        assert_eq!(result.is_error, Some(true), "{tool} should have errored");
        let mut text = String::new();
        for block in &result.content {
            if let Some(content) = block.as_text() {
                text.push_str(&content.text);
            }
        }
        text
    }

    #[test]
    fn catalog_filters_narrow_the_browse_set() {
        let root = tempdir("filters");
        let mut navy = ToolRow::new(
            "pub_navy",
            "NTTP 1-01",
            "Navy Tactics",
            "Naval doctrine text.",
        );
        navy.edition_date = "2015-06-01".to_string();
        navy.status = "superseded".to_string();
        navy.branch = "navy".to_string();
        navy.pub_type = "NTTP".to_string();
        navy.family = "tactics".to_string();
        navy.group = "Naval Doctrine".to_string();
        let mut support = ToolRow::new("pub_support", "ATP 4-0", "Army Support", "Supply text.");
        support.edition_date = "2010-01-01".to_string();
        support.pub_type = "ATP".to_string();
        support.family = "sustainment".to_string();
        support.group = "Supply".to_string();
        let doctrine = ToolRow::new("pub_doctrine", "FM 7-0", "Army Fitness", "Fitness text.");
        let state = tool_env_rows(&root, &[navy, support, doctrine], None);

        // Exact catalog columns narrow the set.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"branch": "navy"}),
        );
        assert!(hits.contains("pub_navy"), "{hits}");
        assert!(
            !hits.contains("pub_support") && !hits.contains("pub_doctrine"),
            "{hits}"
        );

        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"status": "superseded"}),
        );
        assert!(hits.contains("pub_navy"), "{hits}");
        assert!(
            !hits.contains("pub_support") && !hits.contains("pub_doctrine"),
            "{hits}"
        );

        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"pub_type": "ATP"}),
        );
        assert!(hits.contains("pub_support"), "{hits}");
        assert!(
            !hits.contains("pub_navy") && !hits.contains("pub_doctrine"),
            "{hits}"
        );

        // category maps onto the family column.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"category": "sustainment"}),
        );
        assert!(hits.contains("pub_support"), "{hits}");
        assert!(
            !hits.contains("pub_navy") && !hits.contains("pub_doctrine"),
            "{hits}"
        );

        // function is best-effort onto family/group — and an unknown
        // function matches nothing, never a fake taxonomy.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"function": "sustainment"}),
        );
        assert!(hits.contains("pub_support"), "{hits}");
        assert!(
            !hits.contains("pub_navy") && !hits.contains("pub_doctrine"),
            "{hits}"
        );
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"function": "quantum"}),
        );
        assert_eq!(hits, "No publications match.", "{hits}");

        // Year windows read edition_date's first 4 digits.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"year_min": 2016}),
        );
        assert!(hits.contains("pub_doctrine"), "{hits}");
        assert!(
            !hits.contains("pub_navy") && !hits.contains("pub_support"),
            "{hits}"
        );
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"year_max": 2012}),
        );
        assert!(hits.contains("pub_support"), "{hits}");
        assert!(
            !hits.contains("pub_navy") && !hits.contains("pub_doctrine"),
            "{hits}"
        );

        // Filters intersect.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"branch": "army", "pub_type": "FM"}),
        );
        assert!(hits.contains("pub_doctrine"), "{hits}");
        assert!(
            !hits.contains("pub_navy") && !hits.contains("pub_support"),
            "{hits}"
        );

        // A bad scope value is a validation error, never ignored.
        let err = call_err(
            &state,
            "search_vault",
            serde_json::json!({"scope": "everything"}),
        );
        assert!(err.contains("expected one of: title, body"), "{err}");

        cleanup(&root);
    }

    #[test]
    fn page_size_is_ten_and_page_caps_at_fifty() {
        let root = tempdir("pagination");
        let rows: Vec<ToolRow> = (1..=12u8)
            .map(|i| {
                ToolRow::new(
                    &format!("pub_{i:02}"),
                    &format!("ZZ-{i:02}"),
                    &format!("Pagination Test {i:02}"),
                    "Shared doctrine body text.",
                )
            })
            .collect();
        let state = tool_env_rows(&root, &rows, None);

        // Ten results per page with honest counts and an onward pointer.
        let first = call(&state, "search_vault", serde_json::json!({}));
        assert!(
            first.starts_with("12 publications match; 1 to 10 below."),
            "{first}"
        );
        assert!(first.contains("More: page 2."), "{first}");
        assert_eq!(first.matches("\n\n## ").count(), 10, "{first}");
        assert!(!first.contains("pub_12"), "{first}");

        let second = call(&state, "search_vault", serde_json::json!({"page": 2}));
        assert!(
            second.starts_with("12 publications match; 11 to 12 below."),
            "{second}"
        );
        assert!(!second.contains("More: page"), "{second}");
        assert_eq!(second.matches("\n\n## ").count(), 2, "{second}");

        // The schema bounds, verbatim.
        let err = call_err(&state, "search_vault", serde_json::json!({"page": 51}));
        assert!(err.contains("Too big: expected number to be <=50"), "{err}");
        let err = call_err(&state, "search_vault", serde_json::json!({"page": 0}));
        assert!(
            err.contains("Too small: expected number to be >=1"),
            "{err}"
        );

        cleanup(&root);
    }

    #[test]
    fn quoted_phrase_stays_together_and_bare_words_do_not() {
        let root = tempdir("phrase");
        let adjacent = ToolRow::new(
            "pub_adjacent",
            "FM 1-1",
            "Adjacent Words",
            "---\nid: pub_adjacent\n---\n\n# Chapter One\n\nThe platoon advances at first light.\n",
        );
        let scattered = ToolRow::new(
            "pub_scattered",
            "FM 1-2",
            "Scattered Words",
            "---\nid: pub_scattered\n---\n\n# Chapter One\n\nPlatoon logistics support advances separately from the main body.\n",
        );
        let state = tool_env_rows(&root, &[adjacent, scattered], None);

        // The quoted phrase demands adjacency — only the doc that has it
        // qualifies.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "\"platoon advances\""}),
        );
        assert!(hits.contains("pub_adjacent"), "{hits}");
        assert!(!hits.contains("pub_scattered"), "{hits}");

        // The same words unquoted AND together — both docs qualify.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "platoon advances"}),
        );
        assert!(hits.contains("pub_adjacent"), "{hits}");
        assert!(hits.contains("pub_scattered"), "{hits}");

        cleanup(&root);
    }

    #[test]
    fn designation_shaped_query_matches_and_promotes() {
        let root = tempdir("designation");
        let exact = ToolRow::new(
            "pub_exact",
            "FM 3-21.8",
            "The Infantry Rifle Platoon and Squad",
            "---\nid: pub_exact\n---\n\n# Chapter One\n\nSmall unit tactics for the rifle platoon.\n",
        );
        let crossref = ToolRow::new(
            "pub_crossref",
            "FM 21-12",
            "FM 3-21.8 Cross-Reference Notes",
            "---\nid: pub_crossref\n---\n\n# Chapter One\n\nLogistics mechanics for the rifle platoon.\n",
        );
        let state = tool_env_rows(&root, &[exact, crossref], None);

        // A designation-shaped query matches via the designation and
        // title columns...
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "FM 3-21.8"}),
        );
        assert!(hits.contains("pub_exact"), "{hits}");
        assert!(hits.contains("pub_crossref"), "{hits}");
        // ...and the exact-designation match is promoted to the top
        // regardless of rank order.
        let first_entry = hits.split("\n\n## ").nth(1).expect("first entry");
        assert!(first_entry.starts_with("FM 3-21.8:"), "{hits}");

        // scope=title restricts to the designation+title columns.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "FM 3-21.8", "scope": "title"}),
        );
        assert!(hits.contains("pub_exact"), "{hits}");
        assert!(hits.contains("pub_crossref"), "{hits}");

        // A non-designation-shaped query gets no promotion — both docs
        // still match on body text.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "rifle platoon"}),
        );
        assert!(hits.contains("pub_exact"), "{hits}");
        assert!(hits.contains("pub_crossref"), "{hits}");

        cleanup(&root);
    }

    #[test]
    fn edition_grouping_folds_and_other_editions_list() {
        let root = tempdir("editions");
        let mut old = ToolRow::new(
            "pub_fm70_old",
            "FM 7-0",
            "Army Fitness",
            "---\nid: pub_fm70_old\n---\n\n# Chapter One\n\nThe platoon advances doctrine.\n",
        );
        old.edition_date = "2010-01-01".to_string();
        let fresh = ToolRow::new(
            "pub_fm70_new",
            "FM 7-0",
            "Army Fitness",
            "---\nid: pub_fm70_new\n---\n\n# Chapter One\n\nThe platoon advances doctrine.\n",
        );
        let other = ToolRow::new(
            "pub_fm71",
            "FM 7-1",
            "Unit Training",
            "---\nid: pub_fm71\n---\n\n# Chapter One\n\nDifferent designation entirely.\n",
        );
        let state = tool_env_rows(&root, &[old, fresh, other], None);

        // Browse folds same-designation editions to one; the newer
        // edition ranks first (browse_order sorts edition_date DESC).
        let hits = call(&state, "search_vault", serde_json::json!({}));
        assert!(
            hits.starts_with("2 publications match; 1 to 2 below."),
            "{hits}"
        );
        let first_entry = hits.split("\n\n## ").nth(1).expect("first entry");
        assert!(first_entry.contains("id: pub_fm70_new"), "{hits}");
        assert!(!hits.contains("pub_fm70_old"), "{hits}");

        // A query hitting both editions folds them the same way.
        let hits = call(
            &state,
            "search_vault",
            serde_json::json!({"query": "platoon advances"}),
        );
        assert!(
            hits.starts_with("1 publications match; 1 to 1 below."),
            "{hits}"
        );

        // get_publication lists the sibling edition, never itself.
        let detail = call(
            &state,
            "get_publication",
            serde_json::json!({"id": "pub_fm70_old"}),
        );
        assert!(detail.contains("## Other editions"), "{detail}");
        assert!(
            detail.contains("- pub_fm70_new (2020-01-01, active)"),
            "{detail}"
        );
        assert!(!detail.contains("- pub_fm70_old ("), "{detail}");

        // A single-edition designation shows no such section.
        let detail = call(
            &state,
            "get_publication",
            serde_json::json!({"id": "pub_fm71"}),
        );
        assert!(!detail.contains("## Other editions"), "{detail}");

        cleanup(&root);
    }

    #[test]
    fn read_heading_mode_spans_to_next_same_level_heading() {
        let root = tempdir("heading");
        let pub_ = ToolRow::new(
            "pub_head",
            "FM 9-9",
            "Heading Test",
            "---\nid: pub_head\n---\n\n# Chapter One\n\nPlatoon text one.\n\n## Section A\n\nSubsection text A.\n\n## Section B\n\nSubsection text B.\n\n# Chapter Two\n\nChapter two text stays out.\n",
        );
        let state = tool_env_rows(&root, &[pub_], None);

        // Heading mode: the section plus its subsections, stopping before
        // the next same-level heading.
        let text = call(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_head", "find": "Chapter One"}),
        );
        assert!(text.contains("# Chapter One"), "{text}");
        assert!(text.contains("Platoon text one."), "{text}");
        assert!(text.contains("Subsection text A."), "{text}");
        assert!(text.contains("Subsection text B."), "{text}");
        assert!(!text.contains("Chapter two text stays out."), "{text}");

        // Containment: the first heading containing the needle wins.
        let text = call(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_head", "find": "chapter"}),
        );
        assert!(text.contains("Subsection text A."), "{text}");
        assert!(!text.contains("Chapter two text stays out."), "{text}");

        cleanup(&root);
    }

    #[test]
    fn read_word_mode_finds_occurrences_and_reports_misses() {
        let root = tempdir("wordmode");
        let pub_ = ToolRow::new(
            "pub_word",
            "FM 4-4",
            "Word Mode Test",
            "---\nid: pub_word\ntitle: \"Word Mode Test\"\n---\n\n# Chapter One\n\nintro sentence\n\n# Chapter Two\n\nThe target phrase lives here.\n",
        );
        let state = tool_env_rows(&root, &[pub_], None);

        // Word mode: first occurrence outside frontmatter/contents.
        let text = call(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_word", "find": "target phrase"}),
        );
        assert!(text.contains("The target phrase lives here."), "{text}");
        assert!(!text.contains("intro sentence"), "{text}");

        // A miss reports the honest not-found shape.
        let text = call(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_word", "find": "zzz-nonexistent"}),
        );
        assert!(text.contains("isn't in FM 4-4"), "{text}");

        cleanup(&root);
    }

    #[test]
    fn read_offsets_window_advance_and_terminate() {
        let root = tempdir("offsets");
        // ~17k chars: 400 marker lines, comfortably past the 12k window.
        let mut body = String::from("---\nid: pub_long\n---\n\n# Chapter One\n\n");
        for i in 0..400 {
            body.push_str(&format!(
                "Line {i:03} MARK-{i:03} padding padding padding.\n"
            ));
        }
        let total = body.chars().count();
        assert!(total > 12_000, "fixture must exceed the window");
        let long = ToolRow::new("pub_long", "FM 5-5", "Long Test", &body);
        let state = tool_env_rows(&root, &[long], None);

        // Default read: the ~12k window from the top, continue offset
        // equal to the header's end character (raw vs grouped).
        let first = call(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_long"}),
        );
        assert!(first.contains("Characters 0 to "), "{first}");
        assert!(first.contains("MARK-000"), "{first}");
        assert!(!first.contains("MARK-399"), "{first}");
        let header_end: String = first
            .lines()
            .find(|l| l.starts_with("Characters "))
            .and_then(|l| l.split(" to ").nth(1))
            .and_then(|rest| rest.split(" of ").next())
            .map(|s| s.replace(',', ""))
            .expect("header end");
        let cont = first
            .lines()
            .find_map(|l| l.strip_prefix("Continue with start: "))
            .and_then(|n| n.trim().parse::<usize>().ok())
            .expect("continue offset");
        assert_eq!(
            header_end,
            cont.to_string(),
            "header end == continue offset"
        );
        assert!(cont > 0 && cont <= 12_000, "window near 12k: {cont}");

        // Walking the continue offsets advances every hop and ends with
        // the terminal line — no stall, no overlap loop.
        let mut start = cont;
        let mut chunks = 1usize;
        let mut last = first;
        while chunks < 6 {
            if last.contains("End of the publication.") {
                break;
            }
            let next = call(
                &state,
                "read_publication",
                serde_json::json!({"id": "pub_long", "start": start}),
            );
            chunks += 1;
            if let Some(next_cont) = next
                .lines()
                .find_map(|l| l.strip_prefix("Continue with start: "))
                .and_then(|n| n.trim().parse::<usize>().ok())
            {
                assert!(
                    next_cont > start,
                    "windows must advance: {start} -> {next_cont}"
                );
                start = next_cont;
            } else {
                assert!(
                    next.contains("End of the publication."),
                    "chunk has neither continue nor end: {next}"
                );
            }
            last = next;
        }
        assert!(last.contains("End of the publication."), "walk terminated");
        assert!(last.contains("MARK-399"), "final chunk holds the last line");
        assert_eq!(chunks, 2, "a ~17k body pages in two windows");

        // Past-the-end is an honest message; negative starts are rejected.
        let beyond = call(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_long", "start": total + 100}),
        );
        assert!(beyond.contains("past the end"), "{beyond}");
        let err = call_err(
            &state,
            "read_publication",
            serde_json::json!({"id": "pub_long", "start": -5}),
        );
        assert!(
            err.contains("Too small: expected number to be >=0"),
            "{err}"
        );

        cleanup(&root);
    }

    #[test]
    fn get_citations_renders_counts_held_and_cited_by_order() {
        let root = tempdir("citations");
        let pubs = [
            ToolRow::new(
                "pub_a",
                "FM 1-1",
                "Alpha",
                "---\nid: pub_a\n---\n\n# A\n\nAlpha body.\n",
            ),
            ToolRow::new(
                "pub_b",
                "FM 2-2",
                "Beta",
                "---\nid: pub_b\n---\n\n# B\n\nBeta body.\n",
            ),
            ToolRow::new(
                "pub_c",
                "ATP 4-0",
                "Charlie",
                "---\nid: pub_c\n---\n\n# C\n\nCharlie body.\n",
            ),
        ];
        let nodes = "node,kind,designation,title,held,cited_by_count,vault_url\n\
pub_a,publication,FM 1-1,Alpha,true,3,https://vault.test/a\n\
pub_b,publication,FM 2-2,Beta,true,0,https://vault.test/b\n\
pub_c,publication,ATP 4-0,Charlie,true,0,https://vault.test/c\n\
TM 5-811-1,designation,TM 5-811-1,Legacy,false,0,\n\
ATP 4-0,designation,ATP 4-0,Charlie,true,0,https://vault.test/c\n\
src_navy,publication,FM 3-04,Navy Variant,true,0,https://vault.test/n\n\
src_fit,publication,Fit to Serve,History,true,0,https://vault.test/f\n";
        let edges = "source_id,cited_designation,target_id,mentions\n\
pub_a,TM 5-811-1,,2\n\
pub_a,ATP 4-0,pub_c,3\n\
pub_b,FM 1-1,pub_a,1\n\
src_navy,FM 1-1,pub_a,1\n\
src_fit,Fit to Serve,pub_a,1\n";
        let state = tool_env_rows(&root, &pubs, Some((nodes, edges)));

        let cites = call(&state, "get_citations", serde_json::json!({"id": "pub_a"}));
        assert!(cites.contains("# FM 1-1: Alpha"), "{cites}");
        assert!(cites.contains("## Cites (2)"), "{cites}");
        assert!(cites.contains("## Cited by (3)"), "{cites}");
        // Count-desc puts the 3x held line before the 2x unheld one; the
        // unheld line keeps its exact "not in the Vault" shape.
        let held_pos = cites
            .find("- ATP 4-0: Charlie (cited 3x; id pub_c) https://vault.test/c")
            .expect("held line");
        let unheld_pos = cites
            .find("- TM 5-811-1 (cited 2x; not in the Vault)")
            .expect("unheld line");
        assert!(held_pos < unheld_pos, "{cites}");
        // Cited-by sorts case-SENSITIVELY by designation: "FM 3-04"
        // precedes "Fit to Serve" ('M' < 'i') — the upstream order.
        let navy_pos = cites
            .find("- FM 3-04: Navy Variant (id src_navy) https://vault.test/n")
            .expect("navy line");
        let fit_pos = cites
            .find("- Fit to Serve: History (id src_fit) https://vault.test/f")
            .expect("fit line");
        assert!(navy_pos < fit_pos, "{cites}");
        assert!(
            cites.contains("- FM 2-2: Beta (id pub_b) https://vault.test/b"),
            "{cites}"
        );

        // get_publication's counts line reads the same graph.
        let detail = call(
            &state,
            "get_publication",
            serde_json::json!({"id": "pub_a"}),
        );
        assert!(
            detail.contains("Cites 2 publications and is cited by 3;"),
            "{detail}"
        );

        // A publication that cites nothing and is cited once.
        let charlie = call(&state, "get_citations", serde_json::json!({"id": "pub_c"}));
        assert!(charlie.contains("## Cites (0)"), "{charlie}");
        assert!(charlie.contains("## Cited by (1)"), "{charlie}");
        assert!(
            charlie.contains("- FM 1-1: Alpha (id pub_a) https://vault.test/a"),
            "{charlie}"
        );
        assert!(charlie.contains("Nothing in the Vault."), "{charlie}");

        cleanup(&root);
    }

    #[test]
    fn ask_prompt_labels_passages_with_ids_and_sections() {
        let passages = vec![
            Passage {
                pub_id: "pub_a1".to_string(),
                heading: "Chapter".to_string(),
                text: "rocks and fish".to_string(),
            },
            Passage {
                pub_id: "pub_b2".to_string(),
                heading: String::new(),
                text: "second body".to_string(),
            },
        ];
        let messages = build_ask_prompt("what about rocks?", &passages);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "system");
        assert!(
            messages[0].content.contains("ONLY"),
            "{}",
            messages[0].content
        );
        assert!(
            messages[0].content.contains("[pub_id]"),
            "{}",
            messages[0].content
        );
        let user = &messages[1].content;
        assert!(user.contains("Question: what about rocks?"), "{user}");
        assert!(
            user.contains("Passage 1 [pub_a1] — section: Chapter"),
            "{user}"
        );
        assert!(
            user.contains("Passage 2 [pub_b2] — section: (top)"),
            "{user}"
        );
        assert!(user.contains("rocks and fish"), "{user}");
        assert!(user.contains("second body"), "{user}");
    }

    #[test]
    fn parse_citations_pulls_supplied_ids_in_order_and_dedupes() {
        let supplied = vec![
            "pub_a1".to_string(),
            "pub_b2".to_string(),
            "undated_x".to_string(),
        ];
        let answer = "First [pub_b2], then [pub_a1]; again [pub_b2], plus prose [not_a_pub] and [pub_a1,pub_b2].";
        assert_eq!(
            parse_citations(answer, &supplied),
            vec!["pub_b2".to_string(), "pub_a1".to_string()]
        );
        assert!(parse_citations("no brackets at all", &supplied).is_empty());
    }
}

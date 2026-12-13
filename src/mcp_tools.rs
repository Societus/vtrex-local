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
enum Outcome {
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
        other => Outcome::Text(format!(
            "Unknown tool '{other}'. The Vault serves: search_vault, get_publication, \
             read_publication, get_citations."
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

    // Match set: fts5 (query given) or catalog order (browse). A query
    // with nothing word-shaped in it (punctuation only) browses.
    let expression = query.as_deref().and_then(build_match);
    let ranked: Vec<usize> = match expression {
        None => browse_order(catalog, &filtered),
        Some(expression) => {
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

fn push_word(parts: &mut Vec<String>, word: &str) {
    let cleaned: String = word.chars().filter(|c| *c != '"').collect();
    if !cleaned.is_empty() {
        parts.push(format!("\"{cleaned}\""));
    }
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
        } else if let Some(pos) = word_mode_start(&text, find) {
            (pos, window_end(&text, pos))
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
        format!(
            "Continue with start: {}",
            thousands(charmap.char_of(end_byte))
        )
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
/// then the densest passage; contents regions are skipped. Returns the
/// LINE START of the hit (probe-verified alignment).
fn word_mode_start(text: &str, find: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    let regions = contents_regions(text);
    let words: Vec<String> = find
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect();
    if words.is_empty() {
        return None;
    }
    // 1. The phrase as given (trimmed, case-folded substring).
    let needle = find.trim().to_ascii_lowercase();
    if let Some(pos) = first_outside(&lower, &needle, &regions) {
        return Some(line_start_of(text, pos));
    }
    // 2. The first line holding every word (contents skipped).
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let in_toc = regions.iter().any(|(s, e)| offset >= *s && offset < *e);
        if !in_toc {
            let line_lower = &lower[offset..offset + line.len()];
            if words.iter().all(|w| line_lower.contains(w.as_str())) {
                return Some(offset);
            }
        }
        offset += line.len();
    }
    // 3. The passage with the most of them (densest window; earliest wins).
    let mut best: Option<(usize, usize)> = None;
    let mut pos = 0;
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
    best.map(|(_, pos)| line_start_of(text, pos))
}

fn first_outside(lower: &str, needle: &str, regions: &[(usize, usize)]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let mut from = 0;
    while from < lower.len() {
        let pos = from + lower[from..].find(needle)?;
        if !regions.iter().any(|(s, e)| pos >= *s && pos < *e) {
            return Some(pos);
        }
        from = pos + 1;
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
    cited.sort_by(|a, b| b.1.cmp(&a.1));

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
    citing.sort_by(|a, b| {
        normalize_space(&a.1.to_ascii_lowercase()).cmp(&normalize_space(&b.1.to_ascii_lowercase()))
    });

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
            let level = rest.chars().take_while(|&c| c == '#').count();
            if (1..=6).contains(&level) {
                let after = &rest[level..];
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

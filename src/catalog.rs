//! Catalog loader — index.csv + citation-map/{nodes,edges}.csv → RAM.
//!
//! Spec: desktop rev 4 §11 (catalog loaded to RAM at startup, ~6.5k rows,
//! tens of MB) and card C2 step 2. Behavior parity target: `app/catalog.py`
//! in the public Rangermike96/field-manual-vault-explorer repo (fetched
//! 2026-12-12; behavior parity only — no code copying). Parity elements:
//! - index.csv columns: id, designation, title, edition_date, status,
//!   collection, branch, pub_type, family, group, pdf_path, epub_path,
//!   md_path, sha256_pdf, sha256_epub, sha256_md.
//! - `html.unescape` on designation + title (here: [`html_unescape`]).
//! - year = first 4 digits of edition_date (`_year` regex `^(\d{4})`).
//! - nodes.csv: `kind == "publication"` rows feed the cited_by map; other
//!   kinds are designation nodes (designation/title/held/cited_by_count);
//!   empty cited_by_count means 0 (`int(r.get(...) or 0)`).
//! - edges.csv: source_id, cited_designation, target_id (empty → None),
//!   mentions (empty → 1).
//! - nodes/edges lookup: `<corpus>/<name>` then `<corpus>/citation-map/<name>`
//!   (`_find` parity); a missing map is a warning, not an error.
//!
//! Card requirement beyond parity: malformed rows are rejected LOUDLY with
//! counts (explorer crashes on them instead). A row is rejected when a
//! required value is missing (id, md_path, sha256_md — the verify gate
//! cannot run without them), when the id duplicates an earlier row, or when
//! a numeric field does not parse. Required columns missing from the header
//! fail the whole load (a file without them is not an index.csv).

// Step 6 (control API) wires these entry points into `serve`; until then
// this staged allow keeps `-D warnings` green (card step order). Drop it
// when the wiring lands if nothing else needs it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// One index.csv row, in RAM. Field order mirrors the column order above.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Pub {
    pub id: String,
    /// HTML-unescaped at load (designation queries match the clean form).
    pub designation: String,
    /// HTML-unescaped at load.
    pub title: String,
    pub edition_date: String,
    /// First 4 digits of `edition_date`, when present (explorer `_year`).
    pub year: Option<u32>,
    pub status: String,
    pub collection: String,
    pub branch: String,
    pub pub_type: String,
    pub family: String,
    pub group: String,
    pub pdf_path: String,
    pub epub_path: String,
    /// `MD/<family>/<zip>.zip/<inner>.md`-shaped (explorer `split_path`).
    pub md_path: String,
    pub sha256_pdf: Option<String>,
    pub sha256_epub: Option<String>,
    /// Required — the sha256 verify gate (step 3) cannot run without it.
    pub sha256_md: String,
}

/// A nodes.csv row that is not `kind == "publication"`: a designation node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CitationNode {
    pub node: String,
    pub kind: String,
    pub designation: String,
    pub title: String,
    /// `held == "true"` in the CSV (explorer: held publications are flagged).
    pub held: bool,
    pub cited_by_count: u64,
    /// Optional extra column the harness corpus mirrors carry (the public
    /// Vault page URL of the cited publication). The real torrent CSVs do
    /// not have it; absent -> None, never invented.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault_url: Option<String>,
}

/// An edges.csv row: source publication cites `cited_designation`, landing
/// on `target_id` when the map resolves it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Edge {
    pub source_id: String,
    pub cited_designation: String,
    pub target_id: Option<String>,
    pub mentions: u64,
}

/// What a [`load`] run did — counts for the control API and the tests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadReport {
    pub pubs_loaded: usize,
    pub pubs_rejected: usize,
    /// Rejection reasons, capped at [`REJECTION_CAP`] entries (the rest are
    /// counted only). Each entry: `"<file> line <n>: <reason>"`.
    pub rejections: Vec<String>,
    pub nodes_loaded: usize,
    pub nodes_rejected: usize,
    pub edges_loaded: usize,
    pub edges_rejected: usize,
    /// True only when both nodes.csv and edges.csv were found.
    pub citation_map_present: bool,
    pub warnings: Vec<String>,
}

/// How many rejection strings the report keeps (console output caps at the
/// same number; totals live in the counters).
pub const REJECTION_CAP: usize = 25;

/// The loaded corpus: publications + citation graph + the load report.
#[derive(Clone, Debug)]
pub struct Catalog {
    pub pubs: Vec<Pub>,
    pub by_id: HashMap<String, usize>,
    pub nodes: Vec<CitationNode>,
    /// publication id → cited_by_count (nodes.csv `kind == "publication"`).
    pub cited_by: HashMap<String, u64>,
    /// Every nodes.csv row by `node` key — designation rows AND publication
    /// rows (the latter with designation/title/held/vault_url filled when
    /// the file carries them; the real torrent CSVs leave them empty for
    /// publication rows). C3's get_citations reads citing-publication
    /// display fields from here.
    pub node_rows: HashMap<String, CitationNode>,
    pub edges: Vec<Edge>,
    pub report: LoadReport,
}

impl Catalog {
    /// Look up a publication by id.
    pub fn get(&self, id: &str) -> Option<&Pub> {
        self.by_id.get(id).map(|&idx| &self.pubs[idx])
    }

    /// Publications whose family is in `families` (empty filter = all —
    /// the families filter gates extraction/indexing, spec §5.1 parity).
    pub fn publications_in_families(&self, families: &[String]) -> Vec<&Pub> {
        self.pubs
            .iter()
            .filter(|pub_| family_selected(families, &pub_.family))
            .collect()
    }
}

/// Families filter semantics (empty filter = every family; otherwise an
/// exact family-name match).
pub fn family_selected(families: &[String], family: &str) -> bool {
    families.is_empty() || families.iter().any(|f| f == family)
}

/// Explorer `vaultfs.split_path` parity: split a catalog `md_path` shaped
/// `"<zip_rel>.zip/<inner>"` at the FIRST `.zip/` occurrence (same as
/// Python's `str.partition`). Returns (`"<zip_rel>.zip"`, `"<inner>"`),
/// or None when the separator is absent.
pub(crate) fn split_zip_path(md_path: &str) -> Option<(String, &str)> {
    let (zip_base, inner) = md_path.split_once(".zip/")?;
    Some((format!("{zip_base}.zip"), inner))
}

/// Load errors.
#[derive(Debug)]
pub enum CatalogError {
    Io(std::io::Error),
    Csv(csv::Error),
    MissingIndexCsv(PathBuf),
    MissingColumn { file: String, column: &'static str },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CatalogError::Io(e) => write!(f, "catalog io: {e}"),
            CatalogError::Csv(e) => write!(f, "catalog csv: {e}"),
            CatalogError::MissingIndexCsv(p) => write!(f, "index.csv not found at {}", p.display()),
            CatalogError::MissingColumn { file, column } => {
                write!(f, "{file}: required column missing: {column}")
            }
        }
    }
}

impl std::error::Error for CatalogError {}

impl From<std::io::Error> for CatalogError {
    fn from(e: std::io::Error) -> Self {
        CatalogError::Io(e)
    }
}

impl From<csv::Error> for CatalogError {
    fn from(e: csv::Error) -> Self {
        CatalogError::Csv(e)
    }
}

// ---------------------------------------------------------------------------
// html_unescape — behavior parity with Python's `html.unescape` for the
// entities that occur in corpus metadata.
//
// Divergence, stated plainly (card rule: report, never silently resolve):
// Python's html5 entity table carries ~2,200 named entities; this covers
// the XML predefines, the common HTML4 symbols, and numeric references
// (decimal + hex). An unrecognized entity is left verbatim — never mangled.
// Numeric references out of char range become U+FFFD (Python parity);
// non-numeric digit strings are left verbatim. Legacy no-semicolon names
// work only for amp/lt/gt/quot/apos.
// ---------------------------------------------------------------------------

/// Named entities recognized by [`html_unescape`].
fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "deg" => "°",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201C}",
        "rdquo" => "\u{201D}",
        "bull" => "•",
        "dagger" => "†",
        "Dagger" => "‡",
        "permil" => "‰",
        "euro" => "€",
        "pound" => "£",
        "yen" => "¥",
        "cent" => "¢",
        "sect" => "§",
        "para" => "¶",
        "middot" => "·",
        "laquo" => "«",
        "raquo" => "»",
        "times" => "×",
        "divide" => "÷",
        "plusmn" => "±",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "sup1" => "¹",
        "sup2" => "²",
        "sup3" => "³",
        "micro" => "µ",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        _ => return None,
    })
}

/// Entities Python also unescapes without a trailing semicolon.
fn legacy_no_semicolon(name: &str) -> bool {
    matches!(name, "amp" | "lt" | "gt" | "quot" | "apos")
}

/// Unescape HTML entities in a string (designation/title fields). Single
/// pass, left to right; replacements are never re-scanned.
pub fn html_unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        // Entity bodies are ASCII ('&' + name/digits + optional ';'); scan
        // bytes so multi-byte characters elsewhere can't break boundaries.
        let bytes = rest.as_bytes();
        let mut semi = None;
        for (i, b) in bytes.iter().enumerate().take(34).skip(1) {
            if *b == b';' {
                semi = Some(i);
                break;
            }
        }
        match semi {
            Some(end) => {
                // `end` indexes the ';' (ASCII) — a char boundary by
                // definition, so the slice below is safe.
                let body = &rest[1..end];
                let replacement = if let Some(digits) = body.strip_prefix('#') {
                    let codepoint: Option<u32> =
                        if let Some(hex) = digits.strip_prefix(|c: char| c == 'x' || c == 'X') {
                            u32::from_str_radix(hex, 16).ok()
                        } else {
                            digits.parse::<u32>().ok()
                        };
                    // Unparseable digits (e.g. "&#abc;") stay verbatim → None.
                    codepoint.map(|cp| char::from_u32(cp).unwrap_or('\u{FFFD}').to_string())
                } else {
                    named_entity(body).map(str::to_string)
                };
                match replacement {
                    Some(s) => out.push_str(&s),
                    None => {
                        out.push('&');
                        out.push_str(body);
                        out.push(';');
                    }
                }
                rest = &rest[end + 1..];
            }
            None => {
                // No ';' nearby: legacy no-semicolon names only.
                let name: String = rest[1..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect();
                match named_entity(&name) {
                    Some(repl) if !name.is_empty() && legacy_no_semicolon(&name) => {
                        out.push_str(repl);
                        rest = &rest[1 + name.len()..];
                    }
                    _ => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                }
            }
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// CSV loading
// ---------------------------------------------------------------------------

/// Columns every index.csv must carry (a file missing one is not an
/// index.csv — hard error, not a row rejection).
const REQUIRED_INDEX_COLUMNS: [&str; 5] = ["id", "designation", "title", "md_path", "sha256_md"];

/// Column map built from a header row (names trimmed).
fn column_map(headers: &csv::StringRecord) -> HashMap<&str, usize> {
    headers
        .iter()
        .enumerate()
        .map(|(idx, name)| (name.trim(), idx))
        .collect()
}

/// Field lookup by column name, trimmed; None when the column is absent.
/// (Trimming is a small deliberate divergence from explorer's raw
/// DictReader values — it absorbs stray padding in hand-edited CSVs.)
fn field<'a>(
    record: &'a csv::StringRecord,
    cols: &HashMap<&str, usize>,
    name: &str,
) -> Option<&'a str> {
    cols.get(name)
        .and_then(|&idx| record.get(idx))
        .map(str::trim)
}

/// Load a corpus root: `index.csv` at the top, nodes/edges at the top or
/// under `citation-map/` (explorer `_find` parity).
pub fn load(corpus: &Path) -> Result<Catalog, CatalogError> {
    let index_path = corpus.join("index.csv");
    if !index_path.is_file() {
        return Err(CatalogError::MissingIndexCsv(index_path));
    }
    let mut report = LoadReport::default();
    let mut pubs: Vec<Pub> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();

    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(&index_path)
        .map_err(CatalogError::Csv)?;
    let headers = reader.headers().map_err(CatalogError::Csv)?.clone();
    let cols = column_map(&headers);
    for required in REQUIRED_INDEX_COLUMNS {
        if !cols.contains_key(required) {
            return Err(CatalogError::MissingColumn {
                file: "index.csv".to_string(),
                column: required,
            });
        }
    }

    for (line_idx, result) in reader.records().enumerate() {
        let line = line_idx + 2; // +1 header row, +1 one-based
        let record = match result {
            Ok(record) => record,
            Err(e) => {
                note_rejection(
                    &mut report,
                    "index.csv",
                    line,
                    &format!("CSV parse error: {e}"),
                );
                report.pubs_rejected += 1;
                continue;
            }
        };
        let id = field(&record, &cols, "id").unwrap_or("").to_string();
        let md_path = field(&record, &cols, "md_path").unwrap_or("").to_string();
        let sha256_md = field(&record, &cols, "sha256_md").unwrap_or("").to_string();
        let reason = if id.is_empty() {
            Some("missing id".to_string())
        } else if md_path.is_empty() {
            Some("missing md_path (cannot locate the publication's Markdown)".to_string())
        } else if sha256_md.is_empty() {
            Some("missing sha256_md (verify gate cannot run)".to_string())
        } else if by_id.contains_key(&id) {
            Some(format!("duplicate id '{id}'"))
        } else {
            None
        };
        if let Some(reason) = reason {
            note_rejection(&mut report, "index.csv", line, &reason);
            report.pubs_rejected += 1;
            continue;
        }
        let edition_date = field(&record, &cols, "edition_date")
            .unwrap_or("")
            .to_string();
        let year = first_four_digits(&edition_date);
        let optional = |name: &str| field(&record, &cols, name).unwrap_or("").to_string();
        let sha = |name: &str| {
            let value = optional(name);
            if value.is_empty() {
                None
            } else {
                Some(value)
            }
        };
        pubs.push(Pub {
            id: id.clone(),
            designation: html_unescape(field(&record, &cols, "designation").unwrap_or("")),
            title: html_unescape(field(&record, &cols, "title").unwrap_or("")),
            edition_date,
            year,
            status: optional("status"),
            collection: optional("collection"),
            branch: optional("branch"),
            pub_type: optional("pub_type"),
            family: optional("family"),
            group: optional("group"),
            pdf_path: optional("pdf_path"),
            epub_path: optional("epub_path"),
            md_path,
            sha256_pdf: sha("sha256_pdf"),
            sha256_epub: sha("sha256_epub"),
            sha256_md,
        });
        by_id.insert(id, pubs.len() - 1);
    }
    report.pubs_loaded = pubs.len();

    // Citation map: a missing file is a warning, never a hard error.
    let mut nodes: Vec<CitationNode> = Vec::new();
    let mut cited_by: HashMap<String, u64> = HashMap::new();
    let mut node_rows: HashMap<String, CitationNode> = HashMap::new();
    let mut edges: Vec<Edge> = Vec::new();
    let nodes_path = find_map_file(corpus, "nodes.csv");
    let edges_path = find_map_file(corpus, "edges.csv");
    report.citation_map_present = nodes_path.is_some() && edges_path.is_some();
    if nodes_path.is_none() || edges_path.is_none() {
        report.warnings.push(
            "citation map incomplete (nodes.csv and/or edges.csv missing); editions and citations will be limited".to_string(),
        );
    }
    if let Some(path) = &nodes_path {
        load_nodes(path, &mut nodes, &mut cited_by, &mut node_rows, &mut report)?;
    }
    if let Some(path) = &edges_path {
        load_edges(path, &mut edges, &mut report)?;
    }

    Ok(Catalog {
        pubs,
        by_id,
        nodes,
        cited_by,
        node_rows,
        edges,
        report,
    })
}

/// `<corpus>/<name>` first, then `<corpus>/citation-map/<name>` (explorer
/// `_find` parity).
fn find_map_file(corpus: &Path, name: &str) -> Option<PathBuf> {
    [corpus.join(name), corpus.join("citation-map").join(name)]
        .into_iter()
        .find(|candidate| candidate.is_file())
}

#[allow(clippy::type_complexity)]
fn load_nodes(
    path: &Path,
    nodes: &mut Vec<CitationNode>,
    cited_by: &mut HashMap<String, u64>,
    node_rows: &mut HashMap<String, CitationNode>,
    report: &mut LoadReport,
) -> Result<(), CatalogError> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(path)
        .map_err(CatalogError::Csv)?;
    let headers = reader.headers().map_err(CatalogError::Csv)?.clone();
    let cols = column_map(&headers);
    for required in ["node", "kind"] {
        if !cols.contains_key(required) {
            return Err(CatalogError::MissingColumn {
                file: "nodes.csv".to_string(),
                column: required,
            });
        }
    }
    for (line_idx, result) in reader.records().enumerate() {
        let line = line_idx + 2;
        let record = match result {
            Ok(record) => record,
            Err(e) => {
                note_rejection(report, "nodes.csv", line, &format!("CSV parse error: {e}"));
                report.nodes_rejected += 1;
                continue;
            }
        };
        let node = field(&record, &cols, "node").unwrap_or("").to_string();
        let kind = field(&record, &cols, "kind").unwrap_or("").to_string();
        if node.is_empty() || kind.is_empty() {
            note_rejection(report, "nodes.csv", line, "missing node or kind");
            report.nodes_rejected += 1;
            continue;
        }
        // Explorer: `int(r.get("cited_by_count") or 0)` — empty means 0.
        let count_field = field(&record, &cols, "cited_by_count").unwrap_or("");
        let cited_by_count = if count_field.is_empty() {
            0
        } else {
            match parse_count(count_field) {
                Ok(n) => n,
                Err(reason) => {
                    note_rejection(report, "nodes.csv", line, &reason);
                    report.nodes_rejected += 1;
                    continue;
                }
            }
        };
        if kind == "publication" {
            cited_by.insert(node.clone(), cited_by_count);
            // Publication rows keep their full shape in node_rows (the real
            // CSVs leave designation/title empty there; harness mirrors fill
            // them so get_citations can render citing publications).
            node_rows.insert(
                node.clone(),
                CitationNode {
                    node,
                    kind,
                    designation: field(&record, &cols, "designation")
                        .unwrap_or("")
                        .to_string(),
                    title: field(&record, &cols, "title").unwrap_or("").to_string(),
                    held: field(&record, &cols, "held") == Some("true"),
                    cited_by_count,
                    vault_url: non_empty(field(&record, &cols, "vault_url")).map(str::to_string),
                },
            );
        } else {
            let row = CitationNode {
                node,
                kind,
                designation: field(&record, &cols, "designation")
                    .unwrap_or("")
                    .to_string(),
                title: field(&record, &cols, "title").unwrap_or("").to_string(),
                held: field(&record, &cols, "held") == Some("true"),
                cited_by_count,
                vault_url: non_empty(field(&record, &cols, "vault_url")).map(str::to_string),
            };
            node_rows.insert(row.node.clone(), row.clone());
            nodes.push(row);
        }
        report.nodes_loaded += 1;
    }
    Ok(())
}

/// Trimmed field value, or None when empty (optional-column reads).
fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

fn load_edges(
    path: &Path,
    edges: &mut Vec<Edge>,
    report: &mut LoadReport,
) -> Result<(), CatalogError> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(path)
        .map_err(CatalogError::Csv)?;
    let headers = reader.headers().map_err(CatalogError::Csv)?.clone();
    let cols = column_map(&headers);
    if !cols.contains_key("source_id") {
        return Err(CatalogError::MissingColumn {
            file: "edges.csv".to_string(),
            column: "source_id",
        });
    }
    for (line_idx, result) in reader.records().enumerate() {
        let line = line_idx + 2;
        let record = match result {
            Ok(record) => record,
            Err(e) => {
                note_rejection(report, "edges.csv", line, &format!("CSV parse error: {e}"));
                report.edges_rejected += 1;
                continue;
            }
        };
        let source_id = field(&record, &cols, "source_id").unwrap_or("").to_string();
        if source_id.is_empty() {
            note_rejection(report, "edges.csv", line, "missing source_id");
            report.edges_rejected += 1;
            continue;
        }
        // Explorer: `int(r["mentions"] or 1)` — empty means 1.
        let mentions_field = field(&record, &cols, "mentions").unwrap_or("");
        let mentions = if mentions_field.is_empty() {
            1
        } else {
            match parse_count(mentions_field) {
                Ok(n) => n,
                Err(reason) => {
                    note_rejection(report, "edges.csv", line, &reason);
                    report.edges_rejected += 1;
                    continue;
                }
            }
        };
        let target = field(&record, &cols, "target_id").unwrap_or("");
        edges.push(Edge {
            source_id,
            cited_designation: field(&record, &cols, "cited_designation")
                .unwrap_or("")
                .to_string(),
            target_id: if target.is_empty() {
                None
            } else {
                Some(target.to_string())
            },
            mentions,
        });
        report.edges_loaded += 1;
    }
    Ok(())
}

fn parse_count(value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("numeric field does not parse: '{value}'"))
}

/// Explorer `_year` parity: `^(\d{4})` on edition_date — the first four
/// digits, even when more follow ("18991" → 1899); fewer than four → None.
fn first_four_digits(value: &str) -> Option<u32> {
    let digits: String = value.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 4 {
        Some(
            digits[..4]
                .parse()
                .expect("first 4 ASCII digits parse as u32"),
        )
    } else {
        None
    }
}

/// Record a rejection reason (console-echoed up to the cap, then counted
/// only). Callers bump the file-specific counter.
fn note_rejection(report: &mut LoadReport, file: &str, line: usize, reason: &str) {
    let entry = format!("{file} line {line}: {reason}");
    if report.rejections.len() < REJECTION_CAP {
        report.rejections.push(entry.clone());
        eprintln!("vtrex: catalog: rejecting {entry}");
    } else if report.rejections.len() == REJECTION_CAP {
        report
            .rejections
            .push("… further rejections counted only".to_string());
        eprintln!("vtrex: catalog: further rejections counted only");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Unique-per-test temp dir (parallel-safe; cleaned at test end).
    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vtrex-c2-catalog-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create tempdir");
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    fn write(path: &Path, content: &str) {
        fs::write(path, content).expect("write fixture");
    }

    const HEADER: &str = "id,designation,title,edition_date,status,collection,branch,pub_type,family,group,pdf_path,epub_path,md_path,sha256_pdf,sha256_epub,sha256_md";

    fn row(
        id: &str,
        designation: &str,
        title: &str,
        family: &str,
        md_path: &str,
        sha: &str,
    ) -> String {
        format!(
            "{id},{designation},{title},1998-10-01,superseded,recent-archive,navy,NAVEDTRA,{family},Engineering,/pdf/{id}.zip/{id}.pdf,/epub/{id}.zip/{id}.epub,{md_path},,,{sha}"
        )
    }

    #[test]
    fn happy_path_loads_pubs_nodes_edges() {
        let dir = tempdir("happy");
        write(
            &dir.join("index.csv"),
            &format!(
                "{HEADER}\n{}\n{}\n",
                row(
                    "pub_a",
                    "FM 3-21.8",
                    "Rifle Platoon",
                    "Doctrine & Field Manuals",
                    "MD/Doctrine & Field Manuals/X.zip/pub_a.md",
                    "aaa"
                ),
                row(
                    "pub_b",
                    "NAVEDTRA 14027",
                    "Construction Electrician Intermediate",
                    "Training & Courses",
                    "MD/Training & Courses/X.zip/pub_b.md",
                    "bbb"
                ),
            ),
        );
        fs::create_dir_all(dir.join("citation-map")).expect("mkdir citation-map");
        write(
            dir.join("citation-map/nodes.csv").as_path(),
            "node,kind,designation,title,held,cited_by_count\npub_a,publication,,,false,7\nFM 3-21.8,designation,FM 3-21.8,Rifle Platoon,true,3\n",
        );
        write(
            dir.join("citation-map/edges.csv").as_path(),
            "source_id,cited_designation,target_id,mentions\npub_a,FM 3-21.8,pub_b,2\npub_b,TC 21-304,,1\n",
        );
        let catalog = load(&dir).expect("load");
        assert_eq!(catalog.pubs.len(), 2);
        assert_eq!(catalog.report.pubs_loaded, 2);
        assert_eq!(catalog.report.pubs_rejected, 0);
        assert_eq!(catalog.get("pub_a").unwrap().year, Some(1998));
        assert_eq!(catalog.get("pub_b").unwrap().family, "Training & Courses");
        assert_eq!(catalog.cited_by.get("pub_a"), Some(&7));
        assert_eq!(catalog.nodes.len(), 1); // designation node only
        assert!(catalog.nodes[0].held);
        assert_eq!(catalog.nodes[0].cited_by_count, 3);
        assert_eq!(catalog.edges.len(), 2);
        assert_eq!(catalog.edges[0].mentions, 2);
        assert_eq!(catalog.edges[1].target_id, None);
        assert!(catalog.report.citation_map_present);
        assert!(catalog.report.warnings.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn designation_and_title_are_html_unescaped() {
        let dir = tempdir("unescape");
        write(
            &dir.join("index.csv"),
            &format!(
                "{HEADER}\npub_u,FM 6-25&amp;TC 3-21.20,Drill &amp; Ceremonies &lt;1998&gt; &#169; Edition,2020-01-01,active,modern,army,FM,Doctrine & Field Manuals,Ops,/p.zip/p.pdf,/e.zip/e.epub,/m.zip/m.md,,,{sha}\n",
                sha = "ccc",
            ),
        );
        let catalog = load(&dir).expect("load");
        let pub_ = catalog.get("pub_u").unwrap();
        assert_eq!(pub_.designation, "FM 6-25&TC 3-21.20");
        assert_eq!(pub_.title, "Drill & Ceremonies <1998> © Edition");
        cleanup(&dir);
    }

    #[test]
    fn malformed_rows_are_rejected_loudly_with_counts() {
        let dir = tempdir("malformed");
        let good = row(
            "pub_g",
            "TC 21-304",
            "First Aid",
            "Training & Courses",
            "MD/T/X.zip/pub_g.md",
            "ddd",
        );
        let dup = row(
            "pub_dup",
            "TC 21-304",
            "First Aid",
            "Training & Courses",
            "MD/T/X.zip/pub_dup.md",
            "eee",
        );
        // Missing id (empty first field); missing sha256_md (empty last).
        let noid = ",TC 21-304,No Id Field,2020-01-01,active,modern,army,FM,T,X,/p.zip/p.pdf,/e.zip/e.epub,/m.zip/m.md,,,eee";
        let nosh = "pub_nosh,TC 21-304,No Sha,2020-01-01,active,modern,army,FM,T,X,/p.zip/p.pdf,/e.zip/e.epub,/m.zip/m.md,,,";
        let csv_text = format!("{HEADER}\n{good}\n{noid}\n{dup}\n{dup}\n{nosh}\n");
        write(&dir.join("index.csv"), &csv_text);
        let catalog = load(&dir).expect("load");
        // pub_g + pub_dup load; noid, second dup, and nosh are rejected.
        assert_eq!(catalog.pubs.len(), 2);
        assert_eq!(catalog.report.pubs_loaded, 2);
        assert_eq!(catalog.report.pubs_rejected, 3);
        assert!(catalog
            .report
            .rejections
            .iter()
            .any(|r| r.contains("missing id")));
        assert!(catalog
            .report
            .rejections
            .iter()
            .any(|r| r.contains("duplicate id")));
        assert!(catalog
            .report
            .rejections
            .iter()
            .any(|r| r.contains("missing sha256_md")));
        cleanup(&dir);
    }

    #[test]
    fn missing_index_csv_is_an_error() {
        let dir = tempdir("noindex");
        match load(&dir) {
            Err(CatalogError::MissingIndexCsv(_)) => {}
            other => panic!("expected MissingIndexCsv, got {other:?}"),
        }
        cleanup(&dir);
    }

    #[test]
    fn missing_citation_map_is_a_warning_not_an_error() {
        let dir = tempdir("nocitations");
        write(
            &dir.join("index.csv"),
            &format!(
                "{HEADER}\n{}\n",
                row(
                    "pub_x",
                    "FM 7-22",
                    "Tank Platoon",
                    "Doctrine & Field Manuals",
                    "MD/D/X.zip/pub_x.md",
                    "fff"
                ),
            ),
        );
        let catalog = load(&dir).expect("load");
        assert_eq!(catalog.pubs.len(), 1);
        assert!(!catalog.report.citation_map_present);
        assert_eq!(catalog.report.warnings.len(), 1);
        assert!(catalog.report.warnings[0].contains("citation map"));
        cleanup(&dir);
    }

    #[test]
    fn column_order_does_not_matter() {
        let dir = tempdir("shuffled");
        write(
            &dir.join("index.csv"),
            "md_path,sha256_md,id,title,designation,notes,edition_date\n/m.zip/m.md,ggg,pub_s,Shuffled Title,FM 9-99,ignore me,2001-02-03\n",
        );
        let catalog = load(&dir).expect("load");
        let pub_ = catalog.get("pub_s").unwrap();
        assert_eq!(pub_.title, "Shuffled Title");
        assert_eq!(pub_.sha256_md, "ggg");
        assert_eq!(pub_.year, Some(2001));
        cleanup(&dir);
    }

    #[test]
    fn html_unescape_covers_the_parity_cases() {
        assert_eq!(html_unescape("A &amp; B"), "A & B");
        assert_eq!(html_unescape("&lt;tag&gt;"), "<tag>");
        assert_eq!(html_unescape("&#65;&#x42;"), "AB");
        assert_eq!(html_unescape("café &copy; 2026"), "café © 2026");
        // Unknown named entity: left verbatim.
        assert_eq!(html_unescape("&notaentity;"), "&notaentity;");
        // Bare ampersand: literal.
        assert_eq!(html_unescape("R&D"), "R&D");
        // Legacy no-semicolon forms for the five predefines.
        assert_eq!(html_unescape("a&amp b"), "a& b");
        assert_eq!(html_unescape("&lt"), "<");
        // Unknown name without semicolon: verbatim (greedy match fails).
        assert_eq!(html_unescape("a&ampb"), "a&ampb");
        // Numeric reference out of range: U+FFFD (Python parity).
        assert_eq!(html_unescape("&#xD800;"), "\u{FFFD}");
        // Non-numeric digit string: verbatim.
        assert_eq!(html_unescape("&#abc;"), "&#abc;");
        // Empty and entity-free: identity.
        assert_eq!(html_unescape(""), "");
        assert_eq!(html_unescape("plain"), "plain");
        // Multi-byte text after an unescaped ampersand must not panic.
        assert_eq!(html_unescape("café & naïve"), "café & naïve");
    }

    #[test]
    fn first_four_digits_matches_explorer_year() {
        assert_eq!(first_four_digits("1998-10-01"), Some(1998));
        assert_eq!(first_four_digits("1899"), Some(1899));
        assert_eq!(first_four_digits("18991"), Some(1899)); // regex takes first 4
        assert_eq!(first_four_digits(""), None);
        assert_eq!(first_four_digits("no-date"), None);
        assert_eq!(first_four_digits("99"), None);
    }

    #[test]
    fn empty_counts_use_explorer_defaults() {
        let dir = tempdir("defaults");
        write(
            &dir.join("index.csv"),
            &format!(
                "{HEADER}\n{}\n",
                row("pub_d", "FM 1", "One", "F", "/m.zip/m.md", "hhh"),
            ),
        );
        write(
            dir.join("nodes.csv").as_path(),
            "node,kind,designation,title,held,cited_by_count\npub_d,publication,,,false,\n",
        );
        write(
            dir.join("edges.csv").as_path(),
            "source_id,cited_designation,target_id,mentions\npub_d,FM 1,,\n",
        );
        let catalog = load(&dir).expect("load");
        assert_eq!(catalog.cited_by.get("pub_d"), Some(&0)); // empty → 0
        assert_eq!(catalog.edges[0].mentions, 1); // empty → 1
        cleanup(&dir);
    }

    #[test]
    fn families_filter_is_exact_match_with_empty_meaning_all() {
        assert!(family_selected(&[], "anything"));
        let filter = vec!["Doctrine & Field Manuals".to_string()];
        assert!(family_selected(&filter, "Doctrine & Field Manuals"));
        assert!(!family_selected(&filter, "Training & Courses"));
    }
}

//! Verify gate — sha256 of every publication's Markdown content vs the
//! `sha256_md` recorded in index.csv (card C2 step 3; spec §5 verify gate:
//! "sha256 vs index.csv. Mismatch → quarantine the file, mark corpus
//! NOT-READY with the offending id; never serve partial data silently").
//!
//! What gets hashed: the `.md` CONTENT, streamed out of the MD zip (MD
//! zips are deflate — reading the entry whole is the honest path, per the
//! card's pitfall note; PDF/EPUB zips are never opened here). `sha256_md`
//! is the hash of the Markdown content: rev-1 §5.2.2 verifies "every
//! extracted `.md`", and the loose per-publication MD files at
//! files.trex-arms.com hash to the same value.
//!
//! On mismatch: the offending zip is MOVED to `<data_dir>/quarantine/`
//! (rename, falling back to copy+remove across devices — a move either
//! way; the original is only removed after the copy is confirmed), the
//! event is appended to `<data_dir>/state/quarantine-log.jsonl` recording
//! id/expected/actual, and the verdict is NOT-READY.
//!
//! Reported divergences / decisions:
//! - The zip stays the source of truth for verification even when an
//!   extracted tree exists — `md/` is derived and rebuildable (spec §10),
//!   and re-extract overwrites it. A missing zip is reported as `missing`
//!   (also NOT-READY); re-download restores it.
//! - `md_path` entries that escape the corpus root (path traversal in a
//!   hostile index.csv) are refused as `missing`, never opened.
//! - Inner entry names are looked up raw first, then html-unescaped
//!   (the explorer survey's "needs-html-unescape" case); same for the zip
//!   path itself.
//! - A zip that cannot be opened or read is `missing` ("unreadable"), not
//!   quarantined — quarantine is reserved for established hash mismatches.

// Step 6 (control API) wires this into `serve`; until then the module is
// test-only in non-test builds. Same pattern as catalog.rs.
#![allow(dead_code)]

use std::collections::HashSet;
use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::catalog::{self, Catalog};

/// One publication whose content hash does not match `sha256_md`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatch {
    pub id: String,
    /// The `sha256_md` value from index.csv (lowercased).
    pub expected: String,
    /// The hash actually computed from the zip entry.
    pub actual: String,
    /// The zip as resolved under the corpus root.
    pub zip_path: PathBuf,
    /// Where the zip was moved. None when the zip was already quarantined
    /// for an earlier publication (zips can be shared) or the move failed
    /// (see [`VerifyOutcome::quarantine_errors`]).
    pub quarantined_to: Option<PathBuf>,
}

/// One publication whose Markdown could not be located or read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    pub id: String,
    pub reason: String,
    pub md_path: String,
}

/// Corpus readiness after a verify run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ready,
    NotReady,
}

/// The full result of a verify pass.
#[derive(Debug)]
pub struct VerifyOutcome {
    pub checked: usize,
    pub matched: usize,
    pub mismatched: Vec<Mismatch>,
    pub missing: Vec<Missing>,
    /// Zips moved into the quarantine dir, in move order.
    pub quarantined: Vec<PathBuf>,
    /// Quarantine move failures (recorded, never silent).
    pub quarantine_errors: Vec<String>,
    pub verdict: Verdict,
}

impl VerifyOutcome {
    pub fn is_ready(&self) -> bool {
        self.verdict == Verdict::Ready
    }
}

/// Verify every publication in the catalog against its `sha256_md`.
///
/// `on_progress(done, total)` fires per publication (control API progress
/// reporting). Quarantined zips and the jsonl log land under `data_dir`.
pub fn verify_corpus(
    corpus: &Path,
    data_dir: &Path,
    catalog: &Catalog,
    mut on_progress: impl FnMut(usize, usize),
) -> io::Result<VerifyOutcome> {
    let mut outcome = VerifyOutcome {
        checked: 0,
        matched: 0,
        mismatched: Vec::new(),
        missing: Vec::new(),
        quarantined: Vec::new(),
        quarantine_errors: Vec::new(),
        verdict: Verdict::Ready,
    };
    let mut quarantined_zips: HashSet<PathBuf> = HashSet::new();
    let total = catalog.pubs.len();

    for (done, pub_) in catalog.pubs.iter().enumerate() {
        on_progress(done, total);
        outcome.checked += 1;

        // md_path must be "<zip_rel>.zip/<inner>" (explorer split_path).
        let Some((zip_rel, inner)) = split_zip_path(&pub_.md_path) else {
            outcome.missing.push(Missing {
                id: pub_.id.clone(),
                reason: "md_path is not a '<zip>.zip/<inner>' path".to_string(),
                md_path: pub_.md_path.clone(),
            });
            continue;
        };

        // Never open anything outside the corpus root (hostile index.csv).
        let escapes = Path::new(&zip_rel)
            .components()
            .any(|c| matches!(c, Component::ParentDir));
        if escapes {
            outcome.missing.push(Missing {
                id: pub_.id.clone(),
                reason: "md_path escapes the corpus root — refused".to_string(),
                md_path: pub_.md_path.clone(),
            });
            continue;
        }

        let Some(zip_path) = locate_zip(corpus, &zip_rel) else {
            outcome.missing.push(Missing {
                id: pub_.id.clone(),
                reason: "zip not found under corpus root".to_string(),
                md_path: pub_.md_path.clone(),
            });
            continue;
        };

        match hash_md_entry(&zip_path, inner) {
            Ok(actual) => {
                let expected = pub_.sha256_md.trim().to_lowercase();
                if actual == expected {
                    outcome.matched += 1;
                    continue;
                }
                // Mismatch → quarantine the zip (once per zip), log it.
                let mut quarantined_to = None;
                if !quarantined_zips.contains(&zip_path) {
                    match quarantine_zip(&zip_path, corpus, data_dir) {
                        Ok(Some(dest)) => {
                            quarantined_zips.insert(zip_path.clone());
                            log_quarantine(
                                data_dir, &pub_.id, &zip_path, &expected, &actual, &dest,
                            )?;
                            outcome.quarantined.push(dest.clone());
                            quarantined_to = Some(dest);
                        }
                        Ok(None) => {}
                        Err(e) => outcome
                            .quarantine_errors
                            .push(format!("{}: {e}", zip_path.display())),
                    }
                }
                outcome.mismatched.push(Mismatch {
                    id: pub_.id.clone(),
                    expected,
                    actual,
                    zip_path,
                    quarantined_to,
                });
            }
            Err(e) => outcome.missing.push(Missing {
                id: pub_.id.clone(),
                reason: format!("zip entry unreadable: {e}"),
                md_path: pub_.md_path.clone(),
            }),
        }
    }

    on_progress(total, total);
    outcome.verdict = if outcome.mismatched.is_empty() && outcome.missing.is_empty() {
        Verdict::Ready
    } else {
        Verdict::NotReady
    };
    Ok(outcome)
}

/// Explorer `split_path` parity: `"<a>.zip/<b>"` → (`"<a>.zip"`, `"<b>"`).
/// First `.zip/` occurrence wins (same as Python's `str.partition`).
fn split_zip_path(md_path: &str) -> Option<(String, &str)> {
    let (zip_base, inner) = md_path.split_once(".zip/")?;
    Some((format!("{zip_base}.zip"), inner))
}

/// Locate the zip under the corpus root: raw path first, then the
/// html-unescaped variant (explorer survey parity).
fn locate_zip(corpus: &Path, zip_rel: &str) -> Option<PathBuf> {
    let direct = corpus.join(zip_rel);
    if direct.is_file() {
        return Some(direct);
    }
    let unescaped = catalog::html_unescape(zip_rel);
    let alt = corpus.join(&unescaped);
    if alt.is_file() {
        return Some(alt);
    }
    None
}

/// Stream the entry's decompressed content and hash it. Raw name first,
/// then the html-unescaped name.
fn hash_md_entry(zip_path: &Path, inner: &str) -> io::Result<String> {
    let file = fs::File::open(zip_path)?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    // Raw name first, then the html-unescaped name (explorer survey's
    // needs-html-unescape case). `is_ok()` drops the first attempt's
    // borrow before the second lookup borrows the archive again.
    let unescaped = catalog::html_unescape(inner);
    let has_raw = archive.by_name(inner).is_ok();
    let target = if has_raw { inner } else { unescaped.as_str() };
    let mut reader = archive.by_name(target).map_err(|e| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("entry not found in zip: {inner:?}: {e}"),
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// Move a mismatched zip into `<data_dir>/quarantine/` (never delete from
/// the corpus without the quarantine copy in place). Returns the
/// destination, or None when the source is already gone (a shared zip an
/// earlier publication already quarantined).
fn quarantine_zip(zip_path: &Path, corpus: &Path, data_dir: &Path) -> io::Result<Option<PathBuf>> {
    if !zip_path.is_file() {
        return Ok(None);
    }
    let quarantine_dir = data_dir.join("quarantine");
    fs::create_dir_all(&quarantine_dir)?;
    let rel = zip_path.strip_prefix(corpus).unwrap_or(zip_path);
    let flat = flatten_rel(rel);
    let mut dest = quarantine_dir.join(&flat);
    let mut suffix = 2;
    while dest.exists() {
        dest = quarantine_dir.join(format!("{flat}-{suffix}"));
        suffix += 1;
    }
    move_file(zip_path, &dest)?;
    Ok(Some(dest))
}

/// Corpus-relative zip name flattened for the quarantine dir: path
/// separators become `__` (`MD/Fam/Publications.zip` →
/// `MD__Fam__Publications.zip`).
fn flatten_rel(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("__")
}

/// Move = rename when possible; across devices, copy then remove the
/// original (the quarantine copy is confirmed in place before the original
/// goes — this is a move, not a delete-on-mismatch).
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            fs::copy(from, to)?;
            fs::remove_file(from)?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Append one jsonl record to `<data_dir>/state/quarantine-log.jsonl`.
#[allow(clippy::too_many_arguments)]
fn log_quarantine(
    data_dir: &Path,
    id: &str,
    zip_path: &Path,
    expected: &str,
    actual: &str,
    quarantined_to: &Path,
) -> io::Result<()> {
    let state_dir = data_dir.join("state");
    fs::create_dir_all(&state_dir)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let record = json!({
        "ts": ts,
        "id": id,
        "zip": zip_path.to_string_lossy(),
        "expected": expected,
        "actual": actual,
        "quarantined_to": quarantined_to.to_string_lossy(),
    });
    let mut line = serde_json::to_string(&record).map_err(io::Error::other)?;
    line.push('\n');
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir.join("quarantine-log.jsonl"))?;
    file.write_all(line.as_bytes())
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Lowercase hex encoding (no hex crate on the allowlist).
fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use zip::write::FileOptions;
    use zip::{CompressionMethod, ZipWriter};

    /// Minimal index.csv header (same 16 columns the loader requires).
    const HEADER: &str = "id,designation,title,edition_date,status,collection,branch,pub_type,family,group,pdf_path,epub_path,md_path,sha256_pdf,sha256_epub,sha256_md";

    struct Env {
        corpus: PathBuf,
        data_dir: PathBuf,
        index_rows: Vec<String>,
    }

    impl Env {
        fn new(name: &str) -> Env {
            let base = std::env::temp_dir().join(format!(
                "vtrex-c2-verify-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&base);
            let corpus = base.join("corpus");
            let data_dir = base.join("data");
            fs::create_dir_all(&corpus).expect("corpus dir");
            fs::create_dir_all(&data_dir).expect("data dir");
            Env {
                corpus,
                data_dir,
                index_rows: Vec::new(),
            }
        }

        /// Write one MD zip (deflate — the real MD-zip compression) and
        /// record an index.csv row for it.
        fn add_pub(
            &mut self,
            id: &str,
            family: &str,
            zip_rel: &str,
            entries: &[(&str, Vec<u8>)],
        ) -> String {
            let zip_path = self.corpus.join(zip_rel);
            fs::create_dir_all(zip_path.parent().expect("zip parent")).expect("mkdir");
            let file = fs::File::create(&zip_path).expect("create zip");
            let mut writer = ZipWriter::new(file);
            for (name, data) in entries {
                let options =
                    FileOptions::<()>::default().compression_method(CompressionMethod::Deflated);
                writer.start_file(*name, options).expect("start file");
                writer.write_all(data).expect("write entry");
            }
            writer.finish().expect("finish zip");
            // sha256 of the FIRST entry's content (the publication's .md).
            let (inner, content) = &entries[0];
            let sha = hex_lower(&Sha256::digest(content));
            let md_path = format!("{zip_rel}/{inner}");
            self.index_rows.push(format!(
                "{id},FM {id},{id} title,2020-01-01,active,fixture,army,FM,{family},G,/p.zip/p.pdf,/e.zip/e.epub,{md_path},,,{sha}"
            ));
            md_path
        }

        fn write_index(&self) {
            let mut text = String::from(HEADER);
            text.push('\n');
            for row in &self.index_rows {
                text.push_str(row);
                text.push('\n');
            }
            fs::write(self.corpus.join("index.csv"), text).expect("write index");
        }

        fn catalog(&self) -> Catalog {
            self.write_index();
            catalog::load(&self.corpus).expect("catalog load")
        }

        fn verify(&self, cat: &Catalog) -> VerifyOutcome {
            verify_corpus(&self.corpus, &self.data_dir, cat, |_, _| {}).expect("verify run")
        }

        fn cleanup(&self) {
            let _ = fs::remove_dir_all(&self.corpus);
            let _ = fs::remove_dir_all(&self.data_dir);
        }
    }

    fn md(content: &str) -> Vec<u8> {
        content.as_bytes().to_vec()
    }

    #[test]
    fn all_matching_corpus_is_ready() {
        let mut env = Env::new("ready");
        env.add_pub(
            "pub_a",
            "Fam A",
            "MD/Fam A/PubA.zip",
            &[(
                "pub_a.md",
                md("---\nid: pub_a\n---\n\n# Alpha\n\nzebrafish content\n"),
            )],
        );
        env.add_pub(
            "pub_b",
            "Fam B",
            "MD/Fam B/PubB.zip",
            &[(
                "pub_b.md",
                md("---\nid: pub_b\n---\n\n# Beta\n\nplatypus content\n"),
            )],
        );
        let cat = env.catalog();
        let outcome = env.verify(&cat);
        assert_eq!(outcome.verdict, Verdict::Ready);
        assert_eq!(outcome.checked, 2);
        assert_eq!(outcome.matched, 2);
        assert!(outcome.mismatched.is_empty());
        assert!(outcome.missing.is_empty());
        assert!(
            !env.data_dir.join("quarantine").exists(),
            "no quarantine on ready"
        );
        env.cleanup();
    }

    #[test]
    fn mismatch_quarantines_and_blocks_readiness() {
        let mut env = Env::new("mismatch");
        env.add_pub(
            "pub_bad",
            "Fam A",
            "MD/Fam A/Bad.zip",
            &[("pub_bad.md", md("original content\n"))],
        );
        // Corrupt the zip content AFTER recording the sha (simulates a
        // damaged download: index.csv says X, the zip holds Y).
        let zip_path = env.corpus.join("MD/Fam A/Bad.zip");
        let file = fs::File::create(&zip_path).expect("recreate zip");
        let mut writer = ZipWriter::new(file);
        writer
            .start_file(
                "pub_bad.md",
                FileOptions::<()>::default().compression_method(CompressionMethod::Deflated),
            )
            .expect("start");
        writer.write_all(b"tampered content\n").expect("write");
        writer.finish().expect("finish");

        let cat = env.catalog();
        let outcome = env.verify(&cat);
        assert_eq!(outcome.verdict, Verdict::NotReady);
        assert_eq!(outcome.mismatched.len(), 1);
        let m = &outcome.mismatched[0];
        assert_eq!(m.id, "pub_bad");
        assert_eq!(m.expected.len(), 64);
        assert_eq!(m.actual.len(), 64);
        assert_ne!(m.expected, m.actual);
        // The zip moved into quarantine; the corpus no longer holds it.
        assert!(!zip_path.exists(), "mismatched zip must leave the corpus");
        let quarantined = env.data_dir.join("quarantine");
        let moved: Vec<_> = fs::read_dir(&quarantined)
            .expect("quarantine dir")
            .map(|e| e.expect("entry").path())
            .collect();
        assert_eq!(moved.len(), 1);
        assert_eq!(Some(moved[0].clone()), m.quarantined_to);
        // The log recorded id/expected/actual.
        let log = fs::read_to_string(env.data_dir.join("state/quarantine-log.jsonl"))
            .expect("quarantine log");
        let rec: serde_json::Value = serde_json::from_str(log.trim()).expect("jsonl record");
        assert_eq!(rec["id"], "pub_bad");
        assert_eq!(rec["expected"], m.expected);
        assert_eq!(rec["actual"], m.actual);
        assert!(rec["quarantined_to"].is_string());
        env.cleanup();
    }

    #[test]
    fn missing_zip_and_missing_entry_report_not_ready() {
        let mut env = Env::new("missing");
        // Row pointing at a zip that was never downloaded.
        env.index_rows.push(
            "pub_gone,FM pub_gone,gone title,2020-01-01,active,fixture,army,FM,Fam,G,/p.zip/p.pdf,/e.zip/e.epub,MD/Fam/Gone.zip/pub_gone.md,,,abc".to_string(),
        );
        // Row whose zip exists but lacks the entry.
        env.add_pub(
            "pub_noid",
            "Fam B",
            "MD/Fam B/Other.zip",
            &[("other.md", md("other\n"))],
        );
        env.index_rows.push(
            "pub_badentry,FM pub_badentry,bad entry,2020-01-01,active,fixture,army,FM,Fam B,G,/p.zip/p.pdf,/e.zip/e.epub,MD/Fam B/Other.zip/not_here.md,,,def".to_string(),
        );
        let cat = env.catalog();
        let outcome = env.verify(&cat);
        assert_eq!(outcome.verdict, Verdict::NotReady);
        assert_eq!(outcome.missing.len(), 2);
        assert!(outcome
            .missing
            .iter()
            .any(|m| m.id == "pub_gone" && m.reason.contains("zip not found")));
        assert!(outcome
            .missing
            .iter()
            .any(|m| m.id == "pub_badentry" && m.reason.contains("entry not found")));
        assert_eq!(outcome.matched, 1); // pub_noid still verifies fine
        env.cleanup();
    }

    #[test]
    fn shared_zip_quarantined_once_second_pub_reports_missing() {
        let mut env = Env::new("shared");
        // Two publications sharing one zip. Build the zip with tampered
        // content for both entries; index.csv rows carry the hashes of the
        // ORIGINAL content (simulating a damaged download).
        let zip_path = env.corpus.join("MD/Fam A/Shared.zip");
        fs::create_dir_all(zip_path.parent().expect("zip parent")).expect("mkdir");
        let file = fs::File::create(&zip_path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        for (name, body) in [("pub_x.md", "x tampered\n"), ("pub_y.md", "y tampered\n")] {
            writer
                .start_file(
                    name,
                    FileOptions::<()>::default().compression_method(CompressionMethod::Deflated),
                )
                .expect("start");
            writer.write_all(body.as_bytes()).expect("write");
        }
        writer.finish().expect("finish");
        for (id, original) in [("pub_x", "x original\n"), ("pub_y", "y original\n")] {
            let sha = hex_lower(&Sha256::digest(original));
            env.index_rows.push(format!(
                "{id},FM {id},{id},2020-01-01,active,fixture,army,FM,Fam A,G,/p.zip/p.pdf,/e.zip/e.epub,MD/Fam A/Shared.zip/{id}.md,,,{sha}"
            ));
        }
        let cat = env.catalog();
        let outcome = env.verify(&cat);
        assert_eq!(outcome.verdict, Verdict::NotReady);
        // pub_x: mismatch + quarantined; pub_y: zip gone → missing.
        assert_eq!(outcome.mismatched.len(), 1);
        assert_eq!(outcome.mismatched[0].id, "pub_x");
        assert!(outcome.mismatched[0].quarantined_to.is_some());
        assert_eq!(outcome.missing.len(), 1);
        assert_eq!(outcome.missing[0].id, "pub_y");
        assert!(outcome.missing[0].reason.contains("zip not found"));
        let moved: Vec<_> = fs::read_dir(env.data_dir.join("quarantine"))
            .expect("quarantine")
            .collect();
        assert_eq!(moved.len(), 1, "shared zip quarantined exactly once");
        env.cleanup();
    }

    #[test]
    fn traversal_md_path_is_refused() {
        let mut env = Env::new("traversal");
        env.index_rows.push(
            "pub_evil,FM pub_evil,evil,2020-01-01,active,fixture,army,FM,Fam,G,/p.zip/p.pdf,/e.zip/e.epub,../../evil.zip/evil.md,,,abc".to_string(),
        );
        let cat = env.catalog();
        let outcome = env.verify(&cat);
        assert_eq!(outcome.verdict, Verdict::NotReady);
        assert_eq!(outcome.missing.len(), 1);
        assert!(outcome.missing[0].reason.contains("escapes"));
        env.cleanup();
    }

    #[test]
    fn unescaped_inner_and_zip_names_resolve() {
        let mut env = Env::new("unescape");
        // Zip entry name holds a literal "&"; index.csv stores "&amp;"
        // (the explorer survey's needs-html-unescape case). The zip path
        // itself is also stored escaped.
        env.add_pub(
            "pub_amp",
            "Fam A",
            "MD/Fam A/Amp.zip",
            &[("Drill & Ceremonies.md", md("ampersand content\n"))],
        );
        // Rewrite the row with escaped names.
        let row = env.index_rows.pop().expect("row");
        let escaped = row.replace(
            "MD/Fam A/Amp.zip/Drill & Ceremonies.md",
            "MD/Fam A/Amp.zip/Drill &amp; Ceremonies.md",
        );
        env.index_rows.push(escaped);
        let cat = env.catalog();
        let outcome = env.verify(&cat);
        assert_eq!(outcome.verdict, Verdict::Ready, "{:?}", outcome.missing);
        assert_eq!(outcome.matched, 1);
        env.cleanup();
    }

    #[test]
    fn expected_sha_case_is_tolerated() {
        let mut env = Env::new("case");
        let md_path = env.add_pub(
            "pub_case",
            "Fam A",
            "MD/Fam A/Case.zip",
            &[("pub_case.md", md("case content\n"))],
        );
        let row = env.index_rows.pop().expect("row");
        // Uppercase the sha in the row.
        let parts: Vec<&str> = row.split(',').collect();
        let upper_sha = parts[15].to_uppercase();
        let mut new_row = parts.join(",");
        new_row = format!("{},{}", &new_row[..new_row.rfind(',').unwrap()], upper_sha);
        env.index_rows.push(new_row);
        let _ = md_path;
        let cat = env.catalog();
        let outcome = env.verify(&cat);
        assert_eq!(outcome.verdict, Verdict::Ready);
        assert_eq!(outcome.matched, 1);
        env.cleanup();
    }

    #[test]
    fn hex_lower_matches_sha256_known_vector() {
        // sha256("") = e3b0c442... (known vector, guards the hex encoder).
        assert_eq!(
            hex_lower(&Sha256::digest([])),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}

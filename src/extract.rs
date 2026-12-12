//! Extract gate — expand the corpus's MD zips into the data dir's `md/`
//! tree (card C2 step 4; spec §5.2.3: preserve the in-zip relative path,
//! frontmatter YAML stays in-file — a byte copy keeps it).
//!
//! MD entries ONLY (card pitfall note): a zip is opened only when its
//! path carries an `MD` component — PDF/EPUB zips are never opened (they
//! are stored uncompressed; opening them wastes time and disk, and the
//! vault's MD zips are the deflate-compressed ones this gate reads whole).
//! Entries inside the MD zips that do not end in `.md` are skipped and
//! counted.
//!
//! Idempotent: a target that already exists with the entry's uncompressed
//! size is left alone (counted `already_present`); otherwise it is (re)
//! written. Everything under `md/` is derived and rebuildable (spec §10).

// Step 6 (control API) wires this into `serve`; until then the module is
// test-only in non-test builds. Same pattern as catalog.rs/verify.rs.
#![allow(dead_code)]

use std::fs;
use std::io::{self, BufReader};
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

use crate::catalog::{self, Catalog};

/// One publication that could not be extracted (reason kept loud).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub id: String,
    pub reason: String,
}

/// Result of one extract pass.
#[derive(Debug, Default)]
pub struct ExtractOutcome {
    /// Publications targeted this pass (after the families filter).
    pub total: usize,
    pub extracted: usize,
    pub already_present: usize,
    /// In-zip entries that did not end in `.md` (skipped, counted).
    pub skipped_non_md: usize,
    /// md_path values whose zip is not under an `MD/` component — refused.
    pub refused_not_md_zip: usize,
    /// Publications the families filter left out of this pass.
    pub filtered_out: usize,
    pub failed: Vec<Failure>,
    pub md_root: PathBuf,
}

impl ExtractOutcome {
    pub fn clean(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Extract every targeted publication's MD zip into `<data_dir>/md/`,
/// preserving in-zip relative paths. `families` gates which publications
/// are targeted (empty = all — spec §5.1 parity with the explorer).
pub fn extract(
    corpus: &Path,
    data_dir: &Path,
    catalog: &Catalog,
    families: &[String],
    mut on_progress: impl FnMut(usize, usize),
) -> io::Result<ExtractOutcome> {
    let md_root = data_dir.join("md");
    fs::create_dir_all(&md_root)?;
    let mut outcome = ExtractOutcome {
        md_root: md_root.clone(),
        ..Default::default()
    };
    let pubs = catalog.publications_in_families(families);
    outcome.filtered_out = catalog.pubs.len() - pubs.len();
    outcome.total = pubs.len();
    let total = pubs.len();

    for (done, pub_) in pubs.iter().enumerate() {
        on_progress(done, total);
        let fail = |reason: String| Failure {
            id: pub_.id.clone(),
            reason,
        };

        // md_path = "<zip_rel>.zip/<inner>" (explorer split_path parity).
        let Some((zip_rel, inner)) = catalog::split_zip_path(&pub_.md_path) else {
            outcome.failed.push(fail(
                "md_path is not a '<zip>.zip/<inner>' path".to_string(),
            ));
            continue;
        };

        // MD-only guard: never open a zip that is not under an MD/ component
        // (the card's PDF/EPUB pitfall).
        let under_md = Path::new(&zip_rel)
            .components()
            .any(|c| matches!(c, Component::Normal(name) if name == "MD"));
        if !under_md {
            outcome.refused_not_md_zip += 1;
            outcome.failed.push(fail(format!(
                "refused to open non-MD zip '{zip_rel}' (MD entries only)"
            )));
            continue;
        }

        let zip_path = corpus.join(&zip_rel);
        let file = match fs::File::open(&zip_path) {
            Ok(file) => file,
            Err(e) => {
                outcome.failed.push(fail(format!("zip open failed: {e}")));
                continue;
            }
        };
        let mut archive = match ZipArchive::new(BufReader::new(file)) {
            Ok(archive) => archive,
            Err(e) => {
                outcome.failed.push(fail(format!("zip unreadable: {e}")));
                continue;
            }
        };

        // Entry name: raw first, then html-unescaped (verify parity).
        let unescaped = catalog::html_unescape(inner);
        let has_raw = archive.by_name(inner).is_ok();
        let entry_name: &str = if has_raw { inner } else { unescaped.as_str() };

        // MD entries only: skip (and count) anything not ending in `.md`.
        if !entry_name.to_ascii_lowercase().ends_with(".md") {
            outcome.skipped_non_md += 1;
            continue;
        }

        // Zip-slip guard: the entry must stay under md/.
        let escapes = Path::new(entry_name).components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        });
        if escapes {
            outcome.failed.push(fail(format!(
                "entry name '{entry_name}' escapes the md/ root — refused"
            )));
            continue;
        }

        let mut reader = match archive.by_name(entry_name) {
            Ok(reader) => reader,
            Err(e) => {
                outcome
                    .failed
                    .push(fail(format!("entry not found in zip: {e}")));
                continue;
            }
        };

        let target = md_root.join(entry_name);
        let uncompressed = reader.size();
        let already_there = fs::metadata(&target)
            .map(|m| m.len())
            .is_ok_and(|len| len == uncompressed);
        if already_there {
            outcome.already_present += 1;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = match fs::File::create(&target) {
            Ok(file) => file,
            Err(e) => {
                outcome.failed.push(fail(format!("write failed: {e}")));
                continue;
            }
        };
        if let Err(e) = io::copy(&mut reader, &mut file) {
            outcome.failed.push(fail(format!("copy failed: {e}")));
            continue;
        }
        outcome.extracted += 1;
    }

    on_progress(total, total);
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::FileOptions;
    use zip::{CompressionMethod, ZipWriter};

    const HEADER: &str = "id,designation,title,edition_date,status,collection,branch,pub_type,family,group,pdf_path,epub_path,md_path,sha256_pdf,sha256_epub,sha256_md";

    struct Env {
        corpus: PathBuf,
        data_dir: PathBuf,
        rows: Vec<String>,
    }

    impl Env {
        fn new(name: &str) -> Env {
            let base = std::env::temp_dir().join(format!(
                "vtrex-c2-extract-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&base);
            let corpus = base.join("corpus");
            let data_dir = base.join("data");
            fs::create_dir_all(&corpus).expect("corpus");
            fs::create_dir_all(&data_dir).expect("data");
            Env {
                corpus,
                data_dir,
                rows: Vec::new(),
            }
        }

        fn add_zip(&mut self, zip_rel: &str, entries: &[(&str, Vec<u8>)]) {
            let zip_path = self.corpus.join(zip_rel);
            fs::create_dir_all(zip_path.parent().expect("parent")).expect("mkdir");
            let file = fs::File::create(&zip_path).expect("create zip");
            let mut writer = ZipWriter::new(file);
            for (name, data) in entries {
                writer
                    .start_file(
                        *name,
                        FileOptions::<()>::default()
                            .compression_method(CompressionMethod::Deflated),
                    )
                    .expect("start");
                writer.write_all(data).expect("write");
            }
            writer.finish().expect("finish");
        }

        fn add_pub(&mut self, id: &str, family: &str, md_path: &str) {
            self.rows.push(format!(
                "{id},FM {id},{id} title,2020-01-01,active,fixture,army,FM,{family},G,/p.zip/p.pdf,/e.zip/e.epub,{md_path},,,abc"
            ));
        }

        fn catalog(&self) -> Catalog {
            let mut text = String::from(HEADER);
            text.push('\n');
            for row in &self.rows {
                text.push_str(row);
                text.push('\n');
            }
            fs::write(self.corpus.join("index.csv"), text).expect("write index");
            catalog::load(&self.corpus).expect("load")
        }

        fn extract(&self, cat: &Catalog, families: &[String]) -> ExtractOutcome {
            extract(&self.corpus, &self.data_dir, cat, families, |_, _| {}).expect("extract")
        }

        fn cleanup(&self) {
            let _ = fs::remove_dir_all(&self.corpus);
            let _ = fs::remove_dir_all(&self.data_dir);
        }
    }

    #[test]
    fn writes_tree_preserving_paths_and_frontmatter() {
        let mut env = Env::new("writes");
        let front = b"---\nid: pub_a\ndesignation: FM pub_a\n---\n\n# Heading\n\nbody text\n";
        // One shared per-family zip (the real vault shape): two
        // publications inside it plus a non-md entry that no md_path
        // references. Extraction is md_path-driven: each publication
        // extracts exactly the entry its catalog row points at.
        env.add_zip(
            "MD/Fam A/PubA.zip",
            &[
                ("pub_a.md", front.to_vec()),
                ("notes.txt", b"not markdown".to_vec()),
                ("nested/deep.md", b"deep body\n".to_vec()),
            ],
        );
        env.add_pub("pub_a", "Fam A", "MD/Fam A/PubA.zip/pub_a.md");
        env.add_pub("pub_b", "Fam A", "MD/Fam A/PubA.zip/nested/deep.md");
        env.add_pub("pub_c", "Fam A", "MD/Fam A/PubA.zip/notes.txt");
        let cat = env.catalog();
        let outcome = env.extract(&cat, &[]);
        assert_eq!(outcome.extracted, 2); // pub_a.md + nested/deep.md
        assert_eq!(outcome.skipped_non_md, 1); // pub_c's md_path is not .md
        assert!(outcome.clean());
        let written = fs::read(env.data_dir.join("md/pub_a.md")).expect("pub_a.md");
        assert_eq!(written, front, "frontmatter YAML stays in-file, byte-exact");
        let deep = fs::read(env.data_dir.join("md/nested/deep.md")).expect("deep");
        assert_eq!(deep, b"deep body\n", "in-zip relative paths preserved");
        env.cleanup();
    }

    #[test]
    fn second_run_is_idempotent() {
        let mut env = Env::new("idempotent");
        env.add_zip("MD/F/X.zip", &[("pub_b.md", b"content\n".to_vec())]);
        env.add_pub("pub_b", "F", "MD/F/X.zip/pub_b.md");
        let cat = env.catalog();
        let first = env.extract(&cat, &[]);
        assert_eq!((first.extracted, first.already_present), (1, 0));
        let second = env.extract(&cat, &[]);
        assert_eq!((second.extracted, second.already_present), (0, 1));
        env.cleanup();
    }

    #[test]
    fn family_filter_gates_targets() {
        let mut env = Env::new("filter");
        env.add_zip("MD/Fam A/A.zip", &[("pub_a.md", b"a\n".to_vec())]);
        env.add_zip("MD/Fam B/B.zip", &[("pub_b.md", b"b\n".to_vec())]);
        env.add_pub("pub_a", "Fam A", "MD/Fam A/A.zip/pub_a.md");
        env.add_pub("pub_b", "Fam B", "MD/Fam B/B.zip/pub_b.md");
        let cat = env.catalog();
        let only_a: Vec<String> = vec!["Fam A".to_string()];
        let outcome = env.extract(&cat, &only_a);
        assert_eq!(outcome.total, 1);
        assert_eq!(outcome.filtered_out, 1);
        assert_eq!(outcome.extracted, 1);
        assert!(env.data_dir.join("md/pub_a.md").is_file());
        assert!(!env.data_dir.join("md/pub_b.md").exists());
        env.cleanup();
    }

    #[test]
    fn non_md_zip_is_refused_not_opened() {
        let mut env = Env::new("refuse");
        // A PDF-shaped zip path (stored content is irrelevant — it must
        // never be opened at all).
        env.add_zip("PDF/Fam A/A.zip", &[("pub_c.pdf", vec![0u8; 64])]);
        env.add_pub("pub_c", "Fam A", "PDF/Fam A/A.zip/pub_c.pdf");
        let cat = env.catalog();
        let outcome = env.extract(&cat, &[]);
        assert_eq!(outcome.refused_not_md_zip, 1);
        assert_eq!(outcome.extracted, 0);
        assert!(outcome.failed[0].reason.contains("non-MD zip"));
        env.cleanup();
    }

    #[test]
    fn zip_slip_entry_is_refused() {
        let mut env = Env::new("slip");
        env.add_zip("MD/F/S.zip", &[("ok.md", b"ok\n".to_vec())]);
        env.add_pub("pub_s", "F", "MD/F/S.zip/../evil.md");
        let cat = env.catalog();
        let outcome = env.extract(&cat, &[]);
        assert_eq!(outcome.extracted, 0);
        assert!(outcome.failed.iter().any(|f| f.reason.contains("escapes")));
        assert!(!env.data_dir.join("md/../evil.md").exists());
        env.cleanup();
    }

    #[test]
    fn missing_zip_reports_failure() {
        let mut env = Env::new("missing");
        env.add_pub("pub_g", "F", "MD/F/Gone.zip/pub_g.md");
        let cat = env.catalog();
        let outcome = env.extract(&cat, &[]);
        assert_eq!(outcome.extracted, 0);
        assert!(outcome.failed[0].reason.contains("open failed"));
        env.cleanup();
    }
}

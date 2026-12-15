//! fts5 keyword index build — the default index (spec §11, rev-4 Q4;
//! card C2 step 5).
//!
//! rusqlite with the bundled SQLite; an FTS5 virtual table over each
//! publication's extracted Markdown body with the porter stemmer
//! (`tokenize = 'porter unicode61'`). The index lives at
//! `<data_dir>/index/fts5.db`, built to a temporary file and renamed into
//! place — a rebuild never leaves a half-written index behind, and the
//! whole index is derived/rebuildable (spec §10: only config.toml is
//! precious).
//!
//! Body = the extracted `.md` file's content with the leading YAML
//! frontmatter block stripped (frontmatter stays in-file per spec §5.2.3;
//! indexing it would let metadata fields pollute text search).
//! Publications whose extracted file is missing are skipped and counted —
//! the index never invents content.

// Step 6 (control API) wires this into `serve`; until then the module is
// test-only in non-test builds. Same pattern as catalog.rs/verify.rs/extract.rs.
#![allow(dead_code)]

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use rusqlite::{params, Connection};

use crate::catalog::{self, Catalog};

/// Result of one index build.
#[derive(Debug)]
pub struct BuildOutcome {
    pub db_path: PathBuf,
    pub pubs_indexed: usize,
    /// Pub ids whose extracted `.md` file is not under `<data_dir>/md/`
    /// (or whose md_path is malformed/unsafe). Never invented content.
    pub skipped_missing_md: Vec<String>,
    pub filtered_out: usize,
    pub size_bytes: u64,
    pub duration_ms: u128,
}

const SCHEMA: &str = "\
CREATE VIRTUAL TABLE pubs_fts USING fts5(
    id UNINDEXED,
    designation,
    title,
    body,
    tokenize = 'porter unicode61'
);";

/// Build (or rebuild) the index from the extracted `md/` tree.
/// `families` gates which publications are indexed (empty = all).
pub fn build(
    data_dir: &Path,
    catalog: &Catalog,
    families: &[String],
    mut on_progress: impl FnMut(usize, usize),
) -> rusqlite::Result<BuildOutcome> {
    let start = Instant::now();
    let index_dir = data_dir.join("index");
    fs::create_dir_all(&index_dir)?;
    let db_path = index_dir.join("fts5.db");
    let tmp_path = index_dir.join("fts5.db.building");
    // A stale temp file from an interrupted build must not survive.
    let _ = fs::remove_file(&tmp_path);

    let mut conn = Connection::open(&tmp_path)?;
    conn.execute_batch(SCHEMA)?;

    let pubs = catalog.publications_in_families(families);
    let total = pubs.len();
    let filtered_out = catalog.pubs.len() - total;
    let mut skipped_missing_md = Vec::new();
    let md_root = data_dir.join("md");

    // One transaction for the whole build (single writer, fast).
    let tx = conn.transaction()?;
    for (done, pub_) in pubs.iter().enumerate() {
        on_progress(done, total);
        let Some((_zip_rel, inner)) = catalog::split_zip_path(&pub_.md_path) else {
            skipped_missing_md.push(pub_.id.clone());
            continue;
        };
        let escapes = Path::new(inner).components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        });
        if escapes {
            skipped_missing_md.push(pub_.id.clone());
            continue;
        }
        let md_file = md_root.join(inner);
        let Ok(body_bytes) = fs::read(&md_file) else {
            skipped_missing_md.push(pub_.id.clone());
            continue;
        };
        let body = String::from_utf8_lossy(&body_bytes);
        let body = strip_frontmatter(&body);
        tx.execute(
            "INSERT INTO pubs_fts (id, designation, title, body) VALUES (?1, ?2, ?3, ?4)",
            params![pub_.id, pub_.designation, pub_.title, body],
        )?;
    }
    tx.commit()?;
    // Close before the rename so the moved file is never open.
    drop(conn);

    // Atomic swap: the live index is never half-written.
    fs::rename(&tmp_path, &db_path)?;

    let size_bytes = fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    Ok(BuildOutcome {
        db_path,
        pubs_indexed: total - skipped_missing_md.len(),
        skipped_missing_md,
        filtered_out,
        size_bytes,
        duration_ms: start.elapsed().as_millis(),
    })
}

/// Keyword query against a built index (M2 wraps this with catalog
/// filters). `pattern` uses FTS5 MATCH syntax; best-ranked first.
pub fn query(db_path: &Path, pattern: &str, limit: usize) -> rusqlite::Result<Vec<String>> {
    let conn = Connection::open(db_path)?;
    let mut stmt =
        conn.prepare("SELECT id FROM pubs_fts WHERE pubs_fts MATCH ?1 ORDER BY rank LIMIT ?2")?;
    let rows = stmt.query_map(params![pattern, limit as i64], |row| {
        row.get::<_, String>(0)
    })?;
    let mut ids = Vec::new();
    for id in rows {
        ids.push(id?);
    }
    Ok(ids)
}

/// Strip the leading YAML frontmatter block (`---` … `---` on their own
/// lines; LF or CRLF). No opening or no closing delimiter → unchanged.
pub(crate) fn strip_frontmatter(text: &str) -> &str {
    if !text.starts_with("---") {
        return text;
    }
    let body = if let Some(rest) = text.strip_prefix("---\n") {
        rest
    } else if let Some(rest) = text.strip_prefix("---\r\n") {
        rest
    } else {
        return text;
    };
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed == "---" {
            return &body[offset + line.len()..];
        }
        offset += line.len();
    }
    text // No closing delimiter — not frontmatter after all.
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    const HEADER: &str = "id,designation,title,edition_date,status,collection,branch,pub_type,family,group,pdf_path,epub_path,md_path,sha256_pdf,sha256_epub,sha256_md";

    struct Env {
        corpus: PathBuf,
        data_dir: PathBuf,
        rows: Vec<String>,
    }

    impl Env {
        fn new(name: &str) -> Env {
            let base = std::env::temp_dir().join(format!(
                "vtrex-c2-fts-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&base);
            let corpus = base.join("corpus");
            let data_dir = base.join("data");
            fs::create_dir_all(&corpus).expect("corpus");
            fs::create_dir_all(data_dir.join("md")).expect("md");
            Env {
                corpus,
                data_dir,
                rows: Vec::new(),
            }
        }

        /// Place an extracted md file (what `extract` would have written).
        fn add_extracted(&self, inner: &str, content: &str) {
            let path = self.data_dir.join("md").join(inner);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(path, content).expect("write md");
        }

        fn add_pub(&mut self, id: &str, family: &str, inner: &str) {
            self.rows.push(format!(
                "{id},FM {id},{id} title,2020-01-01,active,fixture,army,FM,{family},G,/p.zip/p.pdf,/e.zip/e.epub,MD/F/F.zip/{inner},,,abc"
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

        fn build(&self, cat: &Catalog, families: &[String]) -> BuildOutcome {
            build(&self.data_dir, cat, families, |_, _| {}).expect("build")
        }

        fn cleanup(&self) {
            let _ = fs::remove_dir_all(&self.corpus);
            let _ = fs::remove_dir_all(&self.data_dir);
        }
    }

    #[test]
    fn builds_and_porter_stems_queries() {
        let mut env = Env::new("build");
        env.add_extracted(
            "pub_a.md",
            "---\nid: pub_a\ndesignation: FM pub_a\n---\n\n# Chapter\n\nThe rocks tumble down the hill.\n",
        );
        env.add_extracted(
            "pub_b.md",
            "---\nid: pub_b\n---\n\nzebrafish swim quietly.\n",
        );
        env.add_pub("pub_a", "Fam A", "pub_a.md");
        env.add_pub("pub_b", "Fam B", "pub_b.md");
        let cat = env.catalog();
        let outcome = env.build(&cat, &[]);
        assert_eq!(outcome.pubs_indexed, 2);
        assert!(outcome.skipped_missing_md.is_empty());
        assert!(outcome.db_path.is_file());
        assert!(outcome.size_bytes > 0);
        // Porter: "rocks" in the body stems to match the query "rock".
        let rocks = query(&outcome.db_path, "rock", 10).expect("query");
        assert_eq!(rocks, vec!["pub_a".to_string()]);
        let fish = query(&outcome.db_path, "zebrafish", 10).expect("query");
        assert_eq!(fish, vec!["pub_b".to_string()]);
        env.cleanup();
    }

    #[test]
    fn frontmatter_is_not_indexed() {
        let mut env = Env::new("frontmatter");
        env.add_extracted(
            "pub_f.md",
            "---\nid: pub_f\nnotes: zzzfrontmatteronly\n---\n\ngggbodonly content here.\n",
        );
        env.add_pub("pub_f", "F", "pub_f.md");
        let cat = env.catalog();
        let outcome = env.build(&cat, &[]);
        assert!(query(&outcome.db_path, "zzzfrontmatteronly", 10)
            .expect("q")
            .is_empty());
        assert_eq!(
            query(&outcome.db_path, "gggbodonly", 10).expect("q"),
            vec!["pub_f".to_string()]
        );
        env.cleanup();
    }

    #[test]
    fn missing_md_files_are_skipped_not_invented() {
        let mut env = Env::new("missing");
        env.add_extracted("pub_here.md", "body text present.\n");
        env.add_pub("pub_here", "F", "pub_here.md");
        env.add_pub("pub_gone", "F", "pub_gone.md"); // no extracted file
        let cat = env.catalog();
        let outcome = env.build(&cat, &[]);
        assert_eq!(outcome.pubs_indexed, 1);
        assert_eq!(outcome.skipped_missing_md, vec!["pub_gone".to_string()]);
        env.cleanup();
    }

    #[test]
    fn families_filter_gates_indexing() {
        let mut env = Env::new("filter");
        env.add_extracted("pub_a.md", "alpha content.\n");
        env.add_extracted("pub_b.md", "beta content.\n");
        env.add_pub("pub_a", "Fam A", "pub_a.md");
        env.add_pub("pub_b", "Fam B", "pub_b.md");
        let cat = env.catalog();
        let only_a: Vec<String> = vec!["Fam A".to_string()];
        let outcome = env.build(&cat, &only_a);
        assert_eq!(outcome.pubs_indexed, 1);
        assert_eq!(outcome.filtered_out, 1);
        env.cleanup();
    }

    #[test]
    fn rebuild_replaces_without_duplicates() {
        let mut env = Env::new("rebuild");
        env.add_extracted("pub_r.md", "repeat content.\n");
        env.add_pub("pub_r", "F", "pub_r.md");
        let cat = env.catalog();
        let first = env.build(&cat, &[]);
        assert_eq!(query(&first.db_path, "repeat", 10).expect("q").len(), 1);
        let second = env.build(&cat, &[]);
        assert_eq!(second.db_path, first.db_path);
        assert_eq!(query(&second.db_path, "repeat", 10).expect("q").len(), 1);
        env.cleanup();
    }

    #[test]
    fn frontmatter_stripper_edge_cases() {
        assert_eq!(strip_frontmatter("---\na: 1\n---\nbody"), "body");
        assert_eq!(strip_frontmatter("---\r\na: 1\r\n---\r\nbody"), "body");
        // No closing delimiter -> unchanged (not frontmatter).
        assert_eq!(
            strip_frontmatter("---\na: 1\nunclosed"),
            "---\na: 1\nunclosed"
        );
        // Not starting with --- -> unchanged.
        assert_eq!(strip_frontmatter("# heading\nbody"), "# heading\nbody");
        // Bare --- -> unchanged.
        assert_eq!(strip_frontmatter("---"), "---");
    }
}

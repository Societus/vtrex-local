//! Synthetic fixture generator — card C2 step 9 (constraint 4: the corpus
//! never lives in the repo; fixtures are tiny generated zips + synthetic
//! index.csv rows, produced at test time).
//!
//! Builds the acceptance-corpus shape: **2 families × 2 pubs × tiny
//! zips + synthetic index.csv with correct sha256_md**. Zips are deflate
//! (the real MD-zip shape) and each carries exactly one `.md` entry with
//! frontmatter + body. Test-time only (`#[cfg(test)]` in main).
#![cfg(test)]

use std::io::Write;
use std::path::{Path, PathBuf};

const HEADER: &str = "id,designation,title,edition_date,status,collection,branch,pub_type,family,group,pdf_path,epub_path,md_path,sha256_pdf,sha256_epub,sha256_md";

/// The generated fixture: corpus root + data dir + the pub ids inside.
pub struct Fixture {
    pub corpus: PathBuf,
    pub data_dir: PathBuf,
    pub pub_ids: Vec<String>,
}

/// Generate the 2×2 synthetic corpus under `root` (created fresh).
pub fn generate(root: &Path) -> std::io::Result<Fixture> {
    let corpus = root.join("corpus");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&corpus)?;
    std::fs::create_dir_all(data_dir.join("md"))?;

    let families = ["Fam A", "Fam B"];
    let mut rows = Vec::new();
    let mut pub_ids = Vec::new();
    for (fi, family) in families.iter().enumerate() {
        let family_dir = corpus.join("MD").join(family);
        std::fs::create_dir_all(&family_dir)?;
        for pi in 0..2 {
            let id = format!("pub_{}{}", char::from(b'a' + fi as u8), pi + 1);
            let md = format!(
                "---\nid: {id}\ndesignation: FM {id}\ntitle: Fixture {id}\n---\n\n# Chapter\n\nThe {family} fixture body for {id} mentions rocks and fish.\n"
            );
            let zip_rel = format!("MD/{family}/{id}.zip");
            let zip_path = corpus.join(&zip_rel);
            let file = std::fs::File::create(&zip_path)?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::FileOptions::<()>::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file(format!("{id}.md"), options)?;
            writer.write_all(md.as_bytes())?;
            writer.finish()?;
            let sha = sha256_hex_impl(md.as_bytes());
            // 16 columns matching the header: empty pdf/epub paths + sha
            // columns, then md_path, then sha256_md (verify.rs test shape).
            rows.push(format!(
                "{id},FM {id},Fixture {id} title,2020-0{}-01,active,fixture,army,FM,{family},G,,,{zip_rel}/{id}.md,,,{sha}",
                pi + 1
            ));
            pub_ids.push(id);
        }
    }

    let mut index = String::from(HEADER);
    index.push('\n');
    for row in rows {
        index.push_str(&row);
        index.push('\n');
    }
    std::fs::write(corpus.join("index.csv"), index)?;
    Ok(Fixture {
        corpus,
        data_dir,
        pub_ids,
    })
}

/// The sha256 helper shared with the control tests (test-only build).
pub(crate) fn sha256_hex_impl(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "vtrex-c2-fix-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        root
    }

    #[test]
    fn generated_corpus_loads_clean_and_verifies() {
        let root = fresh_root("load");
        let fixture = generate(&root).expect("generate");
        assert_eq!(fixture.pub_ids.len(), 4);
        assert_eq!(
            fixture.pub_ids,
            ["pub_a1", "pub_a2", "pub_b1", "pub_b2"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<String>>()
        );

        let catalog = crate::catalog::load(&fixture.corpus).expect("load");
        assert_eq!(catalog.pubs.len(), 4);
        assert_eq!(catalog.report.pubs_rejected, 0);

        let outcome =
            crate::verify::verify_corpus(&fixture.corpus, &fixture.data_dir, &catalog, |_, _| {})
                .expect("verify");
        assert!(outcome.is_ready(), "verify must pass clean: {outcome:?}");
        assert_eq!(outcome.checked, 4);
        assert_eq!(outcome.matched, 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn full_chain_extract_and_index_over_the_synthetic_corpus() {
        let root = fresh_root("chain");
        let fixture = generate(&root).expect("generate");
        let catalog = crate::catalog::load(&fixture.corpus).expect("load");

        let outcome =
            crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
                .expect("extract");
        assert_eq!(outcome.extracted, 4);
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

        let outcome =
            crate::fts::build(&fixture.data_dir, &catalog, &[], |_, _| {}).expect("build");
        assert_eq!(outcome.pubs_indexed, 4);
        let hits = crate::fts::query(&outcome.db_path, "rocks", 10).expect("query");
        assert_eq!(hits.len(), 4, "all four bodies mention rocks");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn families_filter_isolates_one_family() {
        let root = fresh_root("filter");
        let fixture = generate(&root).expect("generate");
        let catalog = crate::catalog::load(&fixture.corpus).expect("load");
        let only_a = vec!["Fam A".to_string()];
        let outcome =
            crate::fts::build(&fixture.data_dir, &catalog, &only_a, |_, _| {}).expect("build");
        assert_eq!(outcome.pubs_indexed, 0); // nothing extracted yet
        let _ = std::fs::remove_dir_all(&root);
    }
}

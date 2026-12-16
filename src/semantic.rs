//! Semantic layer (v1.2): deterministic chunker, vector store, embeddings
//! client, chat client, and the resumable build orchestrator.
//!
//! Spec basis: rev-4 §7b (the `[model]` endpoint — any OpenAI-compatible
//! server) and §v1.1 (vectors over chunks; brute-force cosine over
//! precomputed norms is explicitly blessed at ~6.5k docs). Implementation
//! plan: `~/.hermes/plans/2026-12-15-semantic-ask-mode.md`.
//!
//! Design notes:
//! - Chunk identity is (pub_id, seq) with a content hash; the build action
//!   re-chunks the whole corpus every run and preserves stored vectors for
//!   unchanged chunks, so an interrupted build resumes instead of restarting.
//! - `vectors.db` is derived state (rebuildable from `md/` + the endpoint);
//!   losing it costs only build time, never corpus data.
//! - Embedding dimensions come from the endpoint's first response unless
//!   `[model] dims` is set; a dims or model change mid-life is an error that
//!   names the fix (delete `semantic/vectors.db`), never silent mixing.
//! - The HTTP client is ureq — the allowlist's one HTTP client (C3), here
//!   widened to the daemon's action path for outbound calls to the
//!   operator-configured `[model]` endpoint only (see Cargo.toml note).

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

use crate::catalog;
use crate::config::ModelEndpoint;
use crate::fts;

/// Sections above this many chars are split on paragraph boundaries.
pub const MAX_CHUNK_CHARS: usize = 1600;

/// One deterministic chunk of an MD file. `text` is always an exact slice
/// of the input: `&body[start_byte..start_byte + text.len()]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub seq: usize,
    pub heading: String,
    pub start_byte: usize,
    pub text: String,
}

// ---------------------------------------------------------------------------
// Chunker
// ---------------------------------------------------------------------------

/// Split Markdown into heading-scoped chunks (≤ [`MAX_CHUNK_CHARS`] chars),
/// splitting oversized sections on paragraph boundaries and oversized
/// paragraphs at char boundaries. Lines inside ``` fences never count as
/// headings (shell comments in code blocks stay in their section).
pub fn chunk_markdown(body: &str) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = Vec::new();
    let mut heading = String::new();
    // Section span [start, body.len()) — the heading line itself is part of
    // its section, so chunk text carries heading context to the embedder.
    let mut section_start = 0usize;
    let mut in_fence = false;

    let mut offset = 0usize;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
        }
        if !in_fence && is_heading(trimmed) {
            flush_section(&mut out, &heading, body, section_start, offset);
            heading = trimmed.trim_start_matches('#').trim().to_string();
            section_start = offset;
        }
        offset += line.len();
    }
    flush_section(&mut out, &heading, body, section_start, body.len());
    out
}

fn is_heading(line: &str) -> bool {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes)
        && line[hashes..]
            .chars()
            .next()
            .is_some_and(|c| c == ' ' || c == '\t')
}

/// Trim the span's tail, split to ≤ MAX chars, and push exact slices.
fn flush_section(out: &mut Vec<Chunk>, heading: &str, body: &str, start: usize, end: usize) {
    let span = body[start..end].trim_end();
    if span.is_empty() {
        return;
    }
    for (rel, piece) in split_span(span) {
        out.push(Chunk {
            seq: out.len(),
            heading: heading.to_string(),
            start_byte: start + rel,
            text: piece.to_string(),
        });
    }
}

/// Split a span into ≤ MAX_CHUNK_CHARS pieces at paragraph boundaries
/// (`\n\n`), hard-splitting any single oversized paragraph at a char
/// boundary. Returns (byte offset within the span, slice) pairs.
fn split_span(span: &str) -> Vec<(usize, &str)> {
    let mut pieces = Vec::new();
    if span.chars().count() <= MAX_CHUNK_CHARS {
        pieces.push((0, span));
        return pieces;
    }
    let mut start = 0usize; // byte offset of the accumulating piece
    let mut chars = 0usize; // chars in the accumulating piece
    for para in split_paragraph_ranges(span) {
        let para_chars = span[para.0..para.1].chars().count();
        if para_chars > MAX_CHUNK_CHARS {
            // Oversized single paragraph: hard-split at char boundaries,
            // carrying any accumulated prefix into the first piece.
            let mut pos = start;
            loop {
                let remaining = span[pos..para.1].chars().count();
                if remaining <= MAX_CHUNK_CHARS {
                    pieces.push((pos, &span[pos..para.1]));
                    start = para.1;
                    chars = 0;
                    break;
                }
                let cut = pos
                    + span[pos..para.1]
                        .char_indices()
                        .nth(MAX_CHUNK_CHARS)
                        .map(|(i, _)| i)
                        .unwrap_or(para.1 - pos);
                pieces.push((pos, &span[pos..cut]));
                pos = cut;
            }
            continue;
        }
        if chars > 0 && chars + para_chars > MAX_CHUNK_CHARS {
            pieces.push((start, &span[start..para.0]));
            start = para.0;
            chars = 0;
        }
        chars += para_chars;
    }
    if start < span.len() {
        pieces.push((start, &span[start..]));
    }
    pieces
}

/// Byte ranges of paragraphs: spans of text separated by blank lines.
fn split_paragraph_ranges(span: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start: Option<usize> = None;
    let mut offset = 0usize;
    for line in span.split_inclusive('\n') {
        let blank = line.trim().is_empty();
        if !blank && start.is_none() {
            start = Some(offset);
        }
        if blank {
            if let Some(s) = start.take() {
                ranges.push((s, offset));
            }
        }
        offset += line.len();
    }
    if let Some(s) = start {
        ranges.push((s, span.len()));
    }
    ranges
}

pub fn content_hash(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    let digest = h.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Vector store
// ---------------------------------------------------------------------------

/// `semantic/vectors.db` — derived state, rebuildable from `md/` plus the
/// endpoint. One row per chunk; `vec`/`dim`/`norm` are NULL until embedded.
pub struct Store {
    conn: Connection,
}

pub struct PendingChunk {
    pub pub_id: String,
    pub seq: usize,
    pub text: String,
}

pub struct Counts {
    pub total: usize,
    pub embedded: usize,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chunks (
  pub_id       TEXT NOT NULL,
  seq          INTEGER NOT NULL,
  heading      TEXT NOT NULL,
  start_byte   INTEGER NOT NULL,
  len          INTEGER NOT NULL,
  content_hash TEXT NOT NULL,
  text         TEXT NOT NULL,
  dim          INTEGER,
  norm         REAL,
  vec          BLOB,
  PRIMARY KEY (pub_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_chunks_pending ON chunks(pub_id, seq) WHERE vec IS NULL;
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

impl Store {
    /// Open (creating dirs/schema as needed).
    pub fn open(data_dir: &Path) -> rusqlite::Result<Self> {
        let dir = data_dir.join("semantic");
        std::fs::create_dir_all(&dir).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })?;
        let conn = Connection::open(dir.join("vectors.db"))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    /// Counts without creating the store (readiness probes call this).
    pub fn counts_if_exists(data_dir: &Path) -> Counts {
        let path = data_dir.join("semantic").join("vectors.db");
        if !path.exists() {
            return Counts {
                total: 0,
                embedded: 0,
            };
        }
        match Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
            Ok(conn) => {
                let (total, embedded): (i64, i64) = conn
                    .query_row("SELECT COUNT(*), COUNT(vec) FROM chunks", [], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .unwrap_or((0, 0));
                Counts {
                    total: total as usize,
                    embedded: embedded as usize,
                }
            }
            Err(_) => Counts {
                total: 0,
                embedded: 0,
            },
        }
    }

    /// Upsert one publication's chunks. Existing rows keep their vector iff
    /// the content hash is unchanged; rows at seq ≥ chunks.len() are dropped.
    pub fn sync_chunks(&self, pub_id: &str, chunks: &[Chunk]) -> rusqlite::Result<()> {
        // One transaction per publication: plain autocommit turned every row
        // into its own fsync, and on the live corpus the writes — not the
        // chunking — dominated wall time (~5.5 pubs/min, measured
        // 2026-12-15 on zor-office-5070).
        let tx = self.conn.unchecked_transaction()?;
        for c in chunks {
            tx.execute(
                "INSERT INTO chunks (pub_id, seq, heading, start_byte, len, content_hash, text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(pub_id, seq) DO UPDATE SET
                   heading = excluded.heading,
                   start_byte = excluded.start_byte,
                   len = excluded.len,
                   text = excluded.text,
                   content_hash = excluded.content_hash,
                   vec = CASE WHEN chunks.content_hash = excluded.content_hash
                               AND chunks.vec IS NOT NULL THEN chunks.vec ELSE NULL END,
                   dim = CASE WHEN chunks.content_hash = excluded.content_hash
                               AND chunks.vec IS NOT NULL THEN chunks.dim ELSE NULL END,
                   norm = CASE WHEN chunks.content_hash = excluded.content_hash
                               AND chunks.vec IS NOT NULL THEN chunks.norm ELSE NULL END",
                params![
                    pub_id,
                    c.seq as i64,
                    c.heading,
                    c.start_byte as i64,
                    c.text.len() as i64,
                    content_hash(&c.text),
                    c.text
                ],
            )?;
        }
        tx.execute(
            "DELETE FROM chunks WHERE pub_id = ?1 AND seq >= ?2",
            params![pub_id, chunks.len() as i64],
        )?;
        tx.commit()
    }

    /// Drop chunk rows whose publication left the (filtered) catalog.
    pub fn purge_missing(&self, valid_pub_ids: &[String]) -> rusqlite::Result<()> {
        self.conn
            .execute_batch("CREATE TEMP TABLE IF NOT EXISTS valid_ids (id TEXT PRIMARY KEY);")?;
        self.conn.execute("DELETE FROM valid_ids", [])?;
        for id in valid_pub_ids {
            self.conn
                .execute("INSERT INTO valid_ids (id) VALUES (?1)", params![id])?;
        }
        self.conn.execute(
            "DELETE FROM chunks WHERE pub_id NOT IN (SELECT id FROM valid_ids)",
            [],
        )?;
        Ok(())
    }

    /// The next batch of un-embedded chunks, oldest publication first.
    pub fn pending(&self, limit: usize) -> rusqlite::Result<Vec<PendingChunk>> {
        let mut stmt = self.conn.prepare(
            "SELECT pub_id, seq, text FROM chunks WHERE vec IS NULL ORDER BY pub_id, seq LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(PendingChunk {
                pub_id: r.get(0)?,
                seq: r.get::<_, i64>(1)? as usize,
                text: r.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// Store one embed batch's vectors in a single transaction. One
    /// autocommit per row put an fsync behind every chunk; per batch it is
    /// one commit.
    pub fn store_vecs(&self, items: &[(String, usize, Vec<f32>)]) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (pub_id, seq, vec) in items {
            let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
            let bytes: Vec<u8> = vec.iter().flat_map(|f| f.to_le_bytes()).collect();
            tx.execute(
                "UPDATE chunks SET dim = ?1, norm = ?2, vec = ?3 WHERE pub_id = ?4 AND seq = ?5",
                params![vec.len() as i64, norm as f64, bytes, pub_id, *seq as i64],
            )?;
        }
        tx.commit()
    }

    pub fn counts(&self) -> rusqlite::Result<Counts> {
        self.conn
            .query_row("SELECT COUNT(*), COUNT(vec) FROM chunks", [], |r| {
                Ok(Counts {
                    total: r.get::<_, i64>(0)? as usize,
                    embedded: r.get::<_, i64>(1)? as usize,
                })
            })
    }

    pub fn meta_get(&self, key: &str) -> rusqlite::Result<Option<String>> {
        let mut stmt = self.conn.prepare("SELECT value FROM meta WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        match rows.next()? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    pub fn meta_set(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// One chunk's heading + text (snippet materialization for top-k hits).
    pub fn chunk_get(
        &self,
        pub_id: &str,
        seq: usize,
    ) -> rusqlite::Result<Option<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT heading, text FROM chunks WHERE pub_id = ?1 AND seq = ?2")?;
        let mut rows = stmt.query(params![pub_id, seq as i64])?;
        match rows.next()? {
            Some(row) => Ok(Some((row.get(0)?, row.get(1)?))),
            None => Ok(None),
        }
    }
}

// ---------------------------------------------------------------------------
// Embeddings client (OpenAI-compatible /v1/embeddings)
// ---------------------------------------------------------------------------

/// Blocking client for one endpoint + one embedding model. Follows the
/// cli.rs ureq idiom: explicit JSON body, `into_string` + `serde_json`.
pub struct EmbedClient {
    agent: ureq::Agent,
    url: String,
    api_key: String,
    model: String,
    attempts: u32,
    backoff_ms: u64,
}

impl EmbedClient {
    pub fn new(model: &ModelEndpoint, embed_model: &str) -> Self {
        let base = model.base_url.trim().trim_end_matches('/');
        let url = if base.ends_with("/v1") {
            format!("{base}/embeddings")
        } else {
            format!("{base}/v1/embeddings")
        };
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(120))
                .build(),
            url,
            api_key: model.api_key.clone(),
            model: embed_model.to_string(),
            attempts: 3,
            backoff_ms: 1_000,
        }
    }

    /// Test hook: fast retry timings (offline suite only; the bin build
    /// never calls it, hence the allow).
    #[allow(dead_code)]
    pub fn set_retry(&mut self, attempts: u32, backoff_ms: u64) {
        self.attempts = attempts;
        self.backoff_ms = backoff_ms;
    }

    /// Embed a batch; returns one vector per input, all of equal length.
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = serde_json::json!({ "model": self.model, "input": texts }).to_string();
        let mut last_err = String::new();
        for attempt in 0..self.attempts {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(
                    self.backoff_ms * 2u64.pow(attempt - 1),
                ));
            }
            let mut req = self
                .agent
                .post(&self.url)
                .set("Content-Type", "application/json");
            if !self.api_key.is_empty() {
                req = req.set("Authorization", &format!("Bearer {}", self.api_key));
            }
            let response = match req.send(body.as_bytes()) {
                Ok(r) => r,
                Err(ureq::Error::Status(code, r)) => {
                    // 4xx = configuration/endpoint problem; retrying cannot fix it.
                    let text = r.into_string().unwrap_or_default();
                    if (400..500).contains(&code) {
                        return Err(format!(
                            "embeddings request rejected ({}): {} — check [model] base_url/model/api_key",
                            code,
                            text.chars().take(300).collect::<String>()
                        ));
                    }
                    last_err = format!("embeddings endpoint returned {code}");
                    continue;
                }
                Err(e) => {
                    last_err = format!("embeddings endpoint unreachable: {e}");
                    continue;
                }
            };
            let text = response
                .into_string()
                .map_err(|e| format!("could not read embeddings response: {e}"))?;
            let parsed: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| format!("embeddings response is not JSON: {e}"))?;
            let data = parsed
                .get("data")
                .and_then(|d| d.as_array())
                .ok_or_else(|| "embeddings response has no \"data\" array".to_string())?;
            let mut vectors = Vec::with_capacity(data.len());
            for item in data {
                let embedding = item
                    .get("embedding")
                    .and_then(|e| e.as_array())
                    .ok_or_else(|| {
                        "embeddings response item has no \"embedding\" array".to_string()
                    })?;
                let mut vec = Vec::with_capacity(embedding.len());
                for v in embedding {
                    let f = v
                        .as_f64()
                        .ok_or_else(|| "embedding value is not a number".to_string())?;
                    vec.push(f as f32);
                }
                vectors.push(vec);
            }
            if vectors.len() != texts.len() {
                return Err(format!(
                    "embeddings response count mismatch: sent {}, got {}",
                    texts.len(),
                    vectors.len()
                ));
            }
            return Ok(vectors);
        }
        Err(format!("{last_err} after {} attempts", self.attempts))
    }
}

// ---------------------------------------------------------------------------
// Chat client (v1.2 ask mode)
// ---------------------------------------------------------------------------

/// One chat turn for [`ChatClient::complete`]. `role` is `"system"` or
/// `"user"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// Chat-completion client for the `[model]` endpoint. Same doctrine as
/// [`EmbedClient`]: 4xx fails fast (a config or key problem — retrying
/// cannot fix it), 5xx and transport errors retry with exponential
/// backoff. Non-streaming replies arrive as one silent block and
/// generation runs long on slow endpoints, so the read ceiling is 300 s.
pub struct ChatClient {
    agent: ureq::Agent,
    url: String,
    api_key: String,
    model: String,
    attempts: u32,
    backoff_ms: u64,
}

impl ChatClient {
    /// `chat_model` wins when set; otherwise the embedding model name is
    /// reused (many OpenAI-compatible servers serve both from one name).
    pub fn new(model: &ModelEndpoint) -> Self {
        let base = model.base_url.trim().trim_end_matches('/');
        let url = if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        };
        let chat_model = if model.chat_model.trim().is_empty() {
            model.model.clone()
        } else {
            model.chat_model.clone()
        };
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(300))
                .build(),
            url,
            api_key: model.api_key.clone(),
            model: chat_model,
            attempts: 3,
            backoff_ms: 1_000,
        }
    }

    /// Test hook: shorten the retry loop (the daemon path never calls it,
    /// hence the allow — mirrors `EmbedClient::set_retry`).
    #[allow(dead_code)]
    pub fn set_retry(&mut self, attempts: u32, backoff_ms: u64) {
        self.attempts = attempts;
        self.backoff_ms = backoff_ms;
    }

    /// One completion; returns `choices[0].message.content` as text.
    pub fn complete(&self, messages: &[ChatMessage]) -> Result<String, String> {
        let turns: Vec<serde_json::Value> = messages
            .iter()
            .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
            .collect();
        let body = serde_json::json!({ "model": self.model, "messages": turns }).to_string();
        let mut last_err = String::new();
        for attempt in 0..self.attempts {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(
                    self.backoff_ms * 2u64.pow(attempt - 1),
                ));
            }
            let mut req = self
                .agent
                .post(&self.url)
                .set("Content-Type", "application/json");
            if !self.api_key.is_empty() {
                req = req.set("Authorization", &format!("Bearer {}", self.api_key));
            }
            let response = match req.send(body.as_bytes()) {
                Ok(r) => r,
                Err(ureq::Error::Status(code, r)) => {
                    // 4xx = configuration/endpoint problem; retrying cannot fix it.
                    let text = r.into_string().unwrap_or_default();
                    if (400..500).contains(&code) {
                        return Err(format!(
                            "chat request rejected ({code}): {} — check [model] base_url/model/api_key and chat_model",
                            text.chars().take(300).collect::<String>()
                        ));
                    }
                    last_err = format!("chat endpoint returned {code}");
                    continue;
                }
                Err(e) => {
                    last_err = format!("chat endpoint unreachable: {e}");
                    continue;
                }
            };
            let text = response
                .into_string()
                .map_err(|e| format!("could not read chat response: {e}"))?;
            let parsed: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| format!("chat response is not JSON: {e}"))?;
            let content = parsed
                .get("choices")
                .and_then(|choices| choices.get(0))
                .and_then(|choice| choice.get("message"))
                .and_then(|message| message.get("content"))
                .and_then(serde_json::Value::as_str);
            return match content {
                Some(content) => Ok(content.to_string()),
                None => Err(
                    "chat response has no choices[0].message.content — check [model] chat_model"
                        .to_string(),
                ),
            };
        }
        Err(format!(
            "{last_err} after {} attempts — check [model] base_url",
            self.attempts
        ))
    }
}

// ---------------------------------------------------------------------------
// Build orchestrator
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct BuildSummary {
    pub pubs_chunked: usize,
    pub chunks: usize,
    pub embedded_now: usize,
    /// Consumed by the S2 semantic-search merge; not surfaced yet.
    #[allow(dead_code)]
    pub embedded_total: usize,
    pub dims: usize,
    pub missing_md: usize,
    /// Surfaced in the build-embeddings completion message.
    pub duration_ms: u128,
}

/// Re-chunk the corpus, embed everything not yet embedded, resume-safe.
/// Blocking; runs inside the `build-embeddings` action (single-flight).
pub fn build_embeddings(
    data_dir: &Path,
    catalog: &catalog::Catalog,
    families: &[String],
    model: &ModelEndpoint,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<BuildSummary, String> {
    let start = Instant::now();
    if model.base_url.trim().is_empty() || model.model.is_empty() {
        return Err(
            "semantic is not configured: set [model] base_url and model in config.toml, then re-run"
                .to_string(),
        );
    }
    let embed_model = if model.embed_model.is_empty() {
        model.model.clone()
    } else {
        model.embed_model.clone()
    };
    let client = EmbedClient::new(model, &embed_model);
    let store = Store::open(data_dir).map_err(|e| format!("could not open vector store: {e}"))?;

    // A model switch must never mix vector spaces: name the fix instead.
    if let Some(prev) = store.meta_get("model").map_err(|e| e.to_string())? {
        if prev != embed_model {
            return Err(format!(
                "embedding model changed (was {prev:?}, now {embed_model:?}) — delete {} and re-run to rebuild",
                data_dir.join("semantic").join("vectors.db").display()
            ));
        }
    }
    store
        .meta_set("model", &embed_model)
        .map_err(|e| e.to_string())?;

    // Walk the corpus exactly like fts::build (same skip rules).
    let pubs = catalog.publications_in_families(families);
    let md_root = data_dir.join("md");
    let mut valid_ids: Vec<String> = Vec::with_capacity(pubs.len());
    let mut missing_md = 0usize;
    for pub_ in &pubs {
        let Some((_zip_rel, inner)) = catalog::split_zip_path(&pub_.md_path) else {
            missing_md += 1;
            continue;
        };
        let escapes = Path::new(&inner).components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        });
        if escapes {
            missing_md += 1;
            continue;
        }
        let md_file = md_root.join(inner);
        let Ok(body_bytes) = std::fs::read(md_file) else {
            missing_md += 1;
            continue;
        };
        let body = String::from_utf8_lossy(&body_bytes);
        let body = fts::strip_frontmatter(&body);
        let chunks = chunk_markdown(body);
        store
            .sync_chunks(&pub_.id, &chunks)
            .map_err(|e| e.to_string())?;
        valid_ids.push(pub_.id.clone());
    }
    store.purge_missing(&valid_ids).map_err(|e| e.to_string())?;

    let batch_size = model.batch_size.max(1) as usize;
    let before = store.counts().map_err(|e| e.to_string())?;
    let mut dims: usize = if model.dims > 0 {
        model.dims as usize
    } else {
        0
    };
    if dims == 0 {
        if let Some(prev) = store.meta_get("dims").map_err(|e| e.to_string())? {
            dims = prev.parse::<usize>().unwrap_or(0);
        }
    }

    let mut embedded_now = 0usize;
    loop {
        let batch = store.pending(batch_size).map_err(|e| e.to_string())?;
        if batch.is_empty() {
            break;
        }
        let texts: Vec<String> = batch.iter().map(|c| c.text.clone()).collect();
        let vectors = client.embed(&texts)?;
        let got = vectors.first().map(|v| v.len()).unwrap_or(0);
        if dims == 0 {
            dims = got;
            store
                .meta_set("dims", &dims.to_string())
                .map_err(|e| e.to_string())?;
        }
        if got != dims {
            return Err(format!(
                "embedding dimensions changed (expected {dims}, got {got}) — delete {} and re-run",
                data_dir.join("semantic").join("vectors.db").display()
            ));
        }
        let mut rows: Vec<(String, usize, Vec<f32>)> = Vec::with_capacity(batch.len());
        for (chunk, vec) in batch.iter().zip(vectors) {
            if vec.len() != dims {
                return Err(format!(
                    "embedding dimensions changed (expected {dims}, got {}) — delete {} and re-run",
                    vec.len(),
                    data_dir.join("semantic").join("vectors.db").display()
                ));
            }
            rows.push((chunk.pub_id.clone(), chunk.seq, vec));
        }
        store.store_vecs(&rows).map_err(|e| e.to_string())?;
        embedded_now += batch.len();
        on_progress(before.embedded + embedded_now, before.total);
    }

    let after = store.counts().map_err(|e| e.to_string())?;
    Ok(BuildSummary {
        pubs_chunked: valid_ids.len(),
        chunks: after.total,
        embedded_now,
        embedded_total: after.embedded,
        dims,
        missing_md,
        duration_ms: start.elapsed().as_millis(),
    })
}

// ---------------------------------------------------------------------------
// Semantic search (query-time)
// ---------------------------------------------------------------------------

/// Snippet length carried per hit (full text stays in the store).
const SNIPPET_CHARS: usize = 240;

/// One ranked chunk hit. Consumers merge per publication.
#[derive(Debug, Clone)]
pub struct ChunkHit {
    pub pub_id: String,
    /// The chunk's position: ask passage assembly fetches the full chunk
    /// text with `Store::chunk_get` (the hit's snippet is display-only).
    pub seq: usize,
    pub heading: String,
    pub score: f32,
    pub snippet: String,
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Embed `query` and rank every embedded chunk by cosine similarity,
/// best first, at most `k` hits. Every degraded state names its next
/// action (readiness doctrine §7).
pub fn search_chunks(
    data_dir: &Path,
    model: &ModelEndpoint,
    query: &str,
    k: usize,
) -> Result<Vec<ChunkHit>, String> {
    if model.base_url.trim().is_empty() || model.model.is_empty() {
        return Err(
            "semantic search is not configured: set [model] base_url and model in config.toml"
                .to_string(),
        );
    }
    let store = Store::open(data_dir).map_err(|e| format!("could not open vector store: {e}"))?;
    let counts = store.counts().map_err(|e| e.to_string())?;
    if counts.embedded == 0 {
        return Err(
            "no chunk vectors built yet — run POST /api/build-embeddings (TUI key 4) first"
                .to_string(),
        );
    }
    let embed_model = if model.embed_model.is_empty() {
        model.model.clone()
    } else {
        model.embed_model.clone()
    };
    if let Some(prev) = store.meta_get("model").map_err(|e| e.to_string())? {
        if prev != embed_model {
            return Err(format!(
                "embedding model changed (was {prev:?}, now {embed_model:?}) — rebuild vectors: delete {} and re-run build-embeddings",
                data_dir.join("semantic").join("vectors.db").display()
            ));
        }
    }
    let client = EmbedClient::new(model, &embed_model);
    let mut qv = client.embed(&[query.to_string()])?;
    let Some(qv) = qv.pop() else {
        return Err("embeddings endpoint returned an empty response".to_string());
    };
    let qnorm = dot(&qv, &qv).sqrt();
    if qnorm <= 0.0 {
        return Err("query embedded to a zero vector — try a different query".to_string());
    }

    // Pass 1: score everything, keep only (score, id) tuples.
    let mut scored: Vec<(f32, String, usize)> = Vec::new();
    {
        let mut stmt = store
            .conn
            .prepare("SELECT pub_id, seq, norm, vec FROM chunks WHERE vec IS NOT NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (pub_id, seq, norm, bytes) = row.map_err(|e| e.to_string())?;
            let norm = norm as f32;
            if norm <= 0.0 {
                continue;
            }
            let vec: Vec<f32> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            if vec.len() != qv.len() {
                return Err(format!(
                    "stored vectors have {} dims but the query has {} — delete {} and re-run build-embeddings",
                    vec.len(),
                    qv.len(),
                    data_dir.join("semantic").join("vectors.db").display()
                ));
            }
            let score = dot(&qv, &vec) / (qnorm * norm);
            scored.push((score, pub_id, seq as usize));
        }
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(k);

    // Pass 2: materialize only the survivors.
    Ok(scored
        .into_iter()
        .map(|(score, pub_id, seq)| {
            let (heading, text) = store
                .chunk_get(&pub_id, seq)
                .ok()
                .flatten()
                .unwrap_or_default();
            let snippet: String = text.chars().take(SNIPPET_CHARS).collect();
            ChunkHit {
                pub_id,
                seq,
                heading,
                score,
                snippet,
            }
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Tests — offline only; the stub server is an in-process axum app.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# Guide

Intro paragraph.

## Targeting

Aim small.

```bash
# not a heading — fence comment
echo hi
```

## References

Tail section.
";

    #[test]
    fn chunks_carry_exact_slices_and_headings() {
        let chunks = chunk_markdown(SAMPLE);
        assert_eq!(chunks[0].heading, "Guide");
        assert_eq!(chunks[1].heading, "Targeting");
        // Fence lines stay inside their section; the '#' there is not a heading.
        assert!(chunks[1].text.contains("# not a heading"));
        assert_eq!(chunks.last().unwrap().heading, "References");
        for c in &chunks {
            assert_eq!(&SAMPLE[c.start_byte..c.start_byte + c.text.len()], c.text);
        }
        let seqs: Vec<usize> = chunks.iter().map(|c| c.seq).collect();
        assert_eq!(seqs, (0..chunks.len()).collect::<Vec<_>>());
    }

    #[test]
    fn chunking_is_deterministic() {
        assert_eq!(chunk_markdown(SAMPLE), chunk_markdown(SAMPLE));
    }

    #[test]
    fn oversized_sections_split_at_paragraph_boundaries() {
        let para = "word ".repeat(200); // ~1000 chars
        let body = format!("# Big\n\n{para}\n\n{para}\n\n{para}\n");
        let chunks = chunk_markdown(&body);
        assert!(
            chunks.len() >= 3,
            "expected ≥3 chunks, got {}",
            chunks.len()
        );
        for c in &chunks {
            assert!(c.text.chars().count() <= MAX_CHUNK_CHARS);
            assert_eq!(&body[c.start_byte..c.start_byte + c.text.len()], c.text);
        }
    }

    #[test]
    fn oversized_paragraph_hard_splits_at_char_boundaries() {
        let para = "x".repeat(MAX_CHUNK_CHARS * 2 + 7);
        let body = format!("# Solo\n\n{para}\n");
        let chunks = chunk_markdown(&body);
        assert!(chunks.len() == 3);
        let joined: String = chunks.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(joined.len(), para.len() + "# Solo\n\n".len());
        for c in &chunks {
            assert!(c.text.is_char_boundary(c.text.len()));
        }
    }

    fn tmpdir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("vtrex-semantic-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn store_roundtrip_and_resume() {
        let dir = tmpdir("roundtrip");
        let store = Store::open(&dir).unwrap();
        let chunks = chunk_markdown(SAMPLE);
        store.sync_chunks("pub_a", &chunks).unwrap();
        let c0 = store.counts().unwrap();
        assert_eq!(c0.total, chunks.len());
        assert_eq!(c0.embedded, 0);

        let batch = store.pending(10).unwrap();
        assert_eq!(batch.len(), chunks.len());
        let items: Vec<(String, usize, Vec<f32>)> = batch
            .iter()
            .map(|c| (c.pub_id.clone(), c.seq, vec![1.0, 0.0, 0.5]))
            .collect();
        store.store_vecs(&items).unwrap();
        let c1 = store.counts().unwrap();
        assert_eq!(c1.embedded, chunks.len());
        assert!(store.pending(10).unwrap().is_empty());

        // Re-run with unchanged content: vectors survive.
        store.sync_chunks("pub_a", &chunks).unwrap();
        assert_eq!(store.counts().unwrap().embedded, chunks.len());

        // Changed content at seq 1: that row reverts to pending, the rest stay.
        let mut changed = chunks.clone();
        changed[1].text = "rewritten section".to_string();
        changed[1].start_byte = 0; // offset consistency is the chunker's job
        store.sync_chunks("pub_a", &changed).unwrap();
        let c2 = store.counts().unwrap();
        assert_eq!(c2.embedded, chunks.len() - 1);
        assert_eq!(store.pending(10).unwrap().len(), 1);

        // Shrinking the chunk list drops the orphan tail rows.
        store.sync_chunks("pub_a", &chunks[..1]).unwrap();
        assert_eq!(store.counts().unwrap().total, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn purge_drops_rows_for_removed_pubs() {
        let dir = tmpdir("purge");
        let store = Store::open(&dir).unwrap();
        let chunks = chunk_markdown(SAMPLE);
        store.sync_chunks("keep", &chunks).unwrap();
        store.sync_chunks("gone", &chunks).unwrap();
        store.purge_missing(&["keep".to_string()]).unwrap();
        let c = store.counts().unwrap();
        assert_eq!(c.total, chunks.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn counts_if_exists_tolerates_missing_store() {
        let dir = tmpdir("missing");
        let c = Store::counts_if_exists(&dir);
        assert_eq!((c.total, c.embedded), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// In-process axum stub serving canned /v1/embeddings responses.
    /// Returns (addr, runtime) — dropping the runtime stops the server.
    fn stub_embeddings(fail_first: usize) -> (std::net::SocketAddr, tokio::runtime::Runtime) {
        use axum::{routing::post, Router};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_for_handler = hits.clone();
        let app = Router::new().route(
            "/v1/embeddings",
            post(move |body: String| {
                let hits = hits_for_handler.clone();
                async move {
                    let n = hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if n < fail_first {
                        return axum::response::IntoResponse::into_response(
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        );
                    }
                    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
                    let count = parsed["input"].as_array().map(|a| a.len()).unwrap_or(1);
                    let items: Vec<serde_json::Value> = (0..count)
                        .map(|_| serde_json::json!({ "embedding": [0.25, -0.5, 1.0] }))
                        .collect();
                    axum::response::IntoResponse::into_response((
                        axum::http::StatusCode::OK,
                        axum::Json(serde_json::json!({ "data": items })),
                    ))
                }
            }),
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let _listener = tokio::net::TcpListener::from_std(listener).unwrap();
        tokio::spawn(async move {
            axum::serve(_listener, app).await.unwrap();
        });
        (addr, rt)
    }

    fn client_for(addr: std::net::SocketAddr) -> EmbedClient {
        let model = ModelEndpoint {
            base_url: format!("http://{addr}/v1"),
            model: "test-embed".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let mut client = EmbedClient::new(&model, "test-embed");
        client.set_retry(3, 10);
        client
    }

    #[test]
    fn client_parses_openai_shape_and_batches() {
        let (addr, _rt) = stub_embeddings(0);
        let client = client_for(addr);
        let vecs = client
            .embed(&["a".to_string(), "b".to_string(), "c".to_string()])
            .unwrap();
        assert_eq!(vecs.len(), 3);
        assert_eq!(vecs[0], vec![0.25, -0.5, 1.0]);
    }

    #[test]
    fn client_retries_transient_500s() {
        let (addr, _rt) = stub_embeddings(2); // fail twice, then succeed
        let client = client_for(addr);
        let vecs = client.embed(&["only".to_string()]).unwrap();
        assert_eq!(vecs.len(), 1);
    }

    #[test]
    fn client_4xx_fails_fast_with_status() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let app = axum::Router::new().route(
            "/v1/embeddings",
            axum::routing::post(|| async { (axum::http::StatusCode::UNAUTHORIZED, "bad key") }),
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let l = tokio::net::TcpListener::from_std(listener).unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        drop(_guard);

        let model = ModelEndpoint {
            base_url: format!("http://{addr}"), // no /v1 → client appends it
            model: "m".into(),
            api_key: "wrong".into(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let mut client = EmbedClient::new(&model, "m");
        client.set_retry(2, 1);
        let err = client.embed(&["x".to_string()]).unwrap_err();
        assert!(err.contains("401"), "error should carry the status: {err}");
    }

    #[test]
    fn embeddings_url_appends_v1_when_missing() {
        let model = ModelEndpoint {
            base_url: "http://host:1234".into(),
            model: "m".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let client = EmbedClient::new(&model, "m");
        assert!(client.url.ends_with("/v1/embeddings"));
        let model2 = ModelEndpoint {
            base_url: "http://host:1234/v1/".into(),
            ..model
        };
        let client2 = EmbedClient::new(&model2, "m");
        assert_eq!(client2.url, "http://host:1234/v1/embeddings");
    }

    #[test]
    fn build_refuses_unconfigured_endpoint() {
        let root = tmpdir("unconfigured");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = crate::catalog::load(&fixture.corpus).unwrap();
        let model = ModelEndpoint::default();
        let err =
            build_embeddings(&fixture.data_dir, &catalog, &[], &model, |_, _| {}).unwrap_err();
        assert!(err.contains("not configured"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn build_end_to_end_with_stub_endpoint() {
        let root = tmpdir("e2e");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = crate::catalog::load(&fixture.corpus).unwrap();
        crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
            .expect("extract");
        let (addr, _rt) = stub_embeddings(0);
        let model = ModelEndpoint {
            base_url: format!("http://{addr}/v1"),
            model: "test-embed".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 3,
            concurrency: 1,
        };
        let mut progress = Vec::new();
        let summary = build_embeddings(&fixture.data_dir, &catalog, &[], &model, |d, t| {
            progress.push((d, t))
        })
        .expect("build");
        assert_eq!(summary.pubs_chunked, 4);
        assert_eq!(summary.chunks, 4);
        assert_eq!(summary.embedded_total, 4);
        assert_eq!(summary.dims, 3);
        assert_eq!(summary.missing_md, 0);
        assert!(
            progress.contains(&(4, 4)),
            "progress must reach (4, 4): {progress:?}"
        );

        // Idempotent re-run: everything embedded, nothing to do.
        let again = build_embeddings(&fixture.data_dir, &catalog, &[], &model, |_, _| {}).unwrap();
        assert_eq!(again.embedded_now, 0);
        assert_eq!(again.embedded_total, 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn tool_args(
        pairs: &[(&str, serde_json::Value)],
    ) -> serde_json::Map<String, serde_json::Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn unwrap_text(outcome: crate::mcp_tools::Outcome) -> String {
        match outcome {
            crate::mcp_tools::Outcome::Text(text) => text,
            crate::mcp_tools::Outcome::Validation(text) => text,
        }
    }

    fn semantic_state(root: &std::path::Path, base_url: &str) -> crate::control::AppState {
        let fixture_corpus = root.join("corpus");
        crate::control::AppState::new(
            crate::config::Config {
                corpus_path: fixture_corpus.display().to_string(),
                model: crate::config::ModelEndpoint {
                    base_url: base_url.to_string(),
                    model: "test-embed".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            root.join("data"),
            "127.0.0.1:0".to_string(),
        )
    }

    #[test]
    fn semantic_search_guides_when_unconfigured() {
        let root = tmpdir("s2-unconfigured");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        let state = crate::control::AppState::new(
            crate::config::Config::default(),
            fixture.data_dir.clone(),
            "127.0.0.1:0".to_string(),
        );
        let args = tool_args(&[("query", "rocks".into())]);
        let text = unwrap_text(crate::mcp_tools::semantic_search(
            Some(&args),
            &catalog,
            &state,
        ));
        assert!(text.contains("not configured"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn semantic_search_names_the_build_step_when_vectors_are_missing() {
        let root = tmpdir("s2-novectors");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        let state = semantic_state(&root, "http://127.0.0.1:9/v1");
        let args = tool_args(&[("query", "rocks".into())]);
        let text = unwrap_text(crate::mcp_tools::semantic_search(
            Some(&args),
            &catalog,
            &state,
        ));
        assert!(text.contains("no chunk vectors built yet"), "{text}");
        assert!(text.contains("build-embeddings"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn semantic_search_ranks_built_vectors_through_the_tool_layer() {
        let root = tmpdir("s2-e2e");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
            .expect("extract");
        let (addr, _rt) = stub_embeddings(0);
        let state = semantic_state(&root, &format!("http://{addr}/v1"));
        crate::semantic::build_embeddings(
            &fixture.data_dir,
            &catalog,
            &[],
            &state.read_config().model,
            |_, _| {},
        )
        .expect("embeddings");

        let args = tool_args(&[("query", "rocks and fish".into()), ("k", 3.into())]);
        let text = unwrap_text(crate::mcp_tools::semantic_search(
            Some(&args),
            &catalog,
            &state,
        ));
        assert!(text.contains("semantic search:"), "{text}");
        assert_eq!(
            text.matches("id: pub_").count(),
            3,
            "k=3 caps the hit count: {text}"
        );
        assert!(text.contains("score"), "{text}");
        assert!(!text.contains("trex-arms.com"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    // -- v1.2 ask mode: chat client + ask_vault end-to-end -------------------

    /// Stub for the `[model]` endpoint: `/v1/embeddings` always answers
    /// (fixed 3-dim vector); `/v1/chat/completions` answers with `answer`
    /// and fails the first `fail_first` requests with `fail_status`. The
    /// last chat request body is captured for prompt assertions.
    fn stub_model(
        answer: &str,
        fail_first: usize,
        fail_status: u16,
    ) -> (
        std::net::SocketAddr,
        tokio::runtime::Runtime,
        std::sync::Arc<std::sync::Mutex<Option<serde_json::Value>>>,
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let answer = answer.to_string();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let chat_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let embed_app = axum::Router::new().route(
            "/v1/embeddings",
            axum::routing::post(|body: String| async move {
                let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
                let count = parsed["input"].as_array().map(|a| a.len()).unwrap_or(1);
                let items: Vec<serde_json::Value> = (0..count)
                    .map(|_| serde_json::json!({ "embedding": [0.25, -0.5, 1.0] }))
                    .collect();
                axum::response::IntoResponse::into_response((
                    axum::http::StatusCode::OK,
                    axum::Json(serde_json::json!({ "data": items })),
                ))
            }),
        );
        let chat_captured = captured.clone();
        let chat_app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |body: String| {
                let captured = chat_captured.clone();
                let chat_hits = chat_hits.clone();
                let answer = answer.clone();
                async move {
                    let n = chat_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if n < fail_first {
                        return axum::response::IntoResponse::into_response((
                            axum::http::StatusCode::from_u16(fail_status).unwrap(),
                            "stub failure",
                        ));
                    }
                    *captured.lock().unwrap() = serde_json::from_str(&body).ok();
                    let content = serde_json::json!({
                        "choices": [{ "message": { "role": "assistant", "content": answer } }]
                    });
                    axum::response::IntoResponse::into_response((
                        axum::http::StatusCode::OK,
                        axum::Json(content),
                    ))
                }
            }),
        );
        let app = embed_app.merge(chat_app);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let l = tokio::net::TcpListener::from_std(listener).unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (addr, rt, captured)
    }

    #[test]
    fn chat_client_parses_content_and_prefers_chat_model() {
        let (addr, _rt, captured) = stub_model("the answer", 0, 500);
        let model = ModelEndpoint {
            base_url: format!("http://{addr}/v1"),
            model: "test-embed".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: "test-chat".into(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let client = ChatClient::new(&model);
        let messages = vec![
            ChatMessage {
                role: "system".into(),
                content: "protocol".into(),
            },
            ChatMessage {
                role: "user".into(),
                content: "the question".into(),
            },
        ];
        let answer = client.complete(&messages).unwrap();
        assert_eq!(answer, "the answer");
        let body = captured
            .lock()
            .unwrap()
            .clone()
            .expect("chat request captured");
        assert_eq!(body["model"], "test-chat", "chat_model wins");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "protocol");
        assert_eq!(body["messages"][1]["content"], "the question");
    }

    #[test]
    fn chat_client_falls_back_to_the_model_name() {
        let (addr, _rt, captured) = stub_model("ok", 0, 500);
        let model = ModelEndpoint {
            base_url: format!("http://{addr}"), // no /v1 — the client appends it
            model: "test-embed".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let client = ChatClient::new(&model);
        client
            .complete(&[ChatMessage {
                role: "user".into(),
                content: "q".into(),
            }])
            .unwrap();
        let body = captured.lock().unwrap().clone().unwrap();
        assert_eq!(body["model"], "test-embed");
    }

    #[test]
    fn chat_client_4xx_fails_fast_with_the_status() {
        let (addr, _rt, _captured) = stub_model("unused", 1, 401);
        let model = ModelEndpoint {
            base_url: format!("http://{addr}/v1"),
            model: "m".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let client = ChatClient::new(&model);
        let err = client
            .complete(&[ChatMessage {
                role: "user".into(),
                content: "q".into(),
            }])
            .unwrap_err();
        assert!(err.contains("401"), "{err}");
        assert!(err.contains("[model]"), "{err}");
    }

    #[test]
    fn chat_client_retries_500s_then_succeeds() {
        let (addr, _rt, _captured) = stub_model("recovered", 2, 500);
        let model = ModelEndpoint {
            base_url: format!("http://{addr}/v1"),
            model: "m".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let mut client = ChatClient::new(&model);
        client.set_retry(3, 10);
        let answer = client
            .complete(&[ChatMessage {
                role: "user".into(),
                content: "q".into(),
            }])
            .unwrap();
        assert_eq!(answer, "recovered");
    }

    #[test]
    fn chat_url_appends_v1_when_missing() {
        let model = ModelEndpoint {
            base_url: "http://host:1234".into(),
            model: "m".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        let client = ChatClient::new(&model);
        assert!(client.url.ends_with("/v1/chat/completions"));
        let model2 = ModelEndpoint {
            base_url: "http://host:1234/v1/".into(),
            ..model
        };
        let client2 = ChatClient::new(&model2);
        assert_eq!(client2.url, "http://host:1234/v1/chat/completions");
    }

    #[test]
    fn ask_vault_validates_question_and_k() {
        let root = tmpdir("ask-validate");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        let state = semantic_state(&root, "http://127.0.0.1:9/v1");
        // Question missing.
        let outcome = crate::mcp_tools::ask_vault(Some(&tool_args(&[])), &catalog, &state);
        let crate::mcp_tools::Outcome::Validation(text) = outcome else {
            panic!("expected a validation outcome");
        };
        assert!(text.contains("question"), "{text}");
        // k out of range.
        let args = tool_args(&[("question", "rocks".into()), ("k", 13.into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Validation(text) = outcome else {
            panic!("expected a validation outcome");
        };
        assert!(text.contains("1..=12"), "{text}");
        // k of the wrong type.
        let args = tool_args(&[("question", "rocks".into()), ("k", "many".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Validation(text) = outcome else {
            panic!("expected a validation outcome");
        };
        assert!(text.contains("expected a number"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_vault_unconfigured_names_the_config_step() {
        let root = tmpdir("ask-unconfigured");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        let state = semantic_state(&root, "");
        let args = tool_args(&[("question", "rocks and fish".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Text(text) = outcome else {
            panic!("expected a text outcome");
        };
        assert!(text.contains("not configured"), "{text}");
        assert!(text.contains("config.toml"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_vault_names_the_build_step_when_vectors_are_missing() {
        let root = tmpdir("ask-novectors");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        let state = semantic_state(&root, "http://127.0.0.1:9/v1");
        let args = tool_args(&[("question", "rocks and fish".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Text(text) = outcome else {
            panic!("expected a text outcome");
        };
        assert!(text.contains("no chunk vectors built yet"), "{text}");
        assert!(text.contains("build-embeddings"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_vault_answers_and_cites_from_supplied_passages() {
        let root = tmpdir("ask-e2e");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
            .expect("extract");
        crate::fts::build(&fixture.data_dir, &catalog, &[], |_, _| {}).expect("fts build");
        let (addr, _rt, captured) =
            stub_model("The manuals mention rocks and fish. [pub_a1]", 0, 500);
        let state = semantic_state(&root, &format!("http://{addr}/v1"));
        crate::semantic::build_embeddings(
            &fixture.data_dir,
            &catalog,
            &[],
            &state.read_config().model,
            |_, _| {},
        )
        .expect("embeddings");
        let args = tool_args(&[("question", "rocks and fish".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Text(text) = outcome else {
            panic!("expected a text outcome");
        };
        assert!(
            text.contains("The manuals mention rocks and fish."),
            "{text}"
        );
        assert!(text.contains("Sources:"), "{text}");
        assert!(
            text.contains("- FM pub_a1: Fixture pub_a1 title (id: pub_a1)"),
            "{text}"
        );
        // No public vault URLs in the sources: the id is the locator.
        assert!(!text.contains("https://"), "{text}");
        // Only the cited publication makes it into the sources list.
        assert!(!text.contains("pub_a2"), "{text}");
        // The captured request carries the protocol + every supplied passage.
        let body = captured
            .lock()
            .unwrap()
            .clone()
            .expect("chat request captured");
        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages[0]["role"], "system");
        let system = messages[0]["content"].as_str().expect("system content");
        assert!(system.contains("ONLY"), "{system}");
        assert!(system.contains("[pub_id]"), "{system}");
        let user = messages[1]["content"].as_str().expect("user content");
        assert!(user.contains("Question: rocks and fish"), "{user}");
        for id in ["pub_a1", "pub_a2", "pub_b1", "pub_b2"] {
            assert!(
                user.contains(&format!("[{id}]")),
                "passage {id} missing: {user}"
            );
        }
        assert!(user.contains("section: Chapter"), "{user}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_vault_lists_every_supplied_passage_when_nothing_is_cited() {
        let root = tmpdir("ask-nocite");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
            .expect("extract");
        crate::fts::build(&fixture.data_dir, &catalog, &[], |_, _| {}).expect("fts build");
        let (addr, _rt, _captured) = stub_model("Rocks and fish, plainly.", 0, 500);
        let state = semantic_state(&root, &format!("http://{addr}/v1"));
        crate::semantic::build_embeddings(
            &fixture.data_dir,
            &catalog,
            &[],
            &state.read_config().model,
            |_, _| {},
        )
        .expect("embeddings");
        let args = tool_args(&[("question", "rocks and fish".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Text(text) = outcome else {
            panic!("expected a text outcome");
        };
        assert!(text.contains("Rocks and fish, plainly."), "{text}");
        for id in ["pub_a1", "pub_a2", "pub_b1", "pub_b2"] {
            assert!(
                text.contains(&format!("(id: {id})")),
                "source {id} missing: {text}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_vault_reports_chat_rejection_with_the_next_action() {
        let root = tmpdir("ask-chatfail");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
            .expect("extract");
        crate::fts::build(&fixture.data_dir, &catalog, &[], |_, _| {}).expect("fts build");
        // Embeddings stay healthy; the chat route rejects its first request.
        let (addr, _rt, _captured) = stub_model("unused", 1, 401);
        let state = semantic_state(&root, &format!("http://{addr}/v1"));
        crate::semantic::build_embeddings(
            &fixture.data_dir,
            &catalog,
            &[],
            &state.read_config().model,
            |_, _| {},
        )
        .expect("embeddings");
        let args = tool_args(&[("question", "rocks and fish".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Text(text) = outcome else {
            panic!("expected a text outcome");
        };
        assert!(text.contains("401"), "{text}");
        assert!(text.contains("[model]"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_vault_rejects_an_empty_chat_answer() {
        let root = tmpdir("ask-empty");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
            .expect("extract");
        crate::fts::build(&fixture.data_dir, &catalog, &[], |_, _| {}).expect("fts build");
        let (addr, _rt, _captured) = stub_model("   ", 0, 500);
        let state = semantic_state(&root, &format!("http://{addr}/v1"));
        crate::semantic::build_embeddings(
            &fixture.data_dir,
            &catalog,
            &[],
            &state.read_config().model,
            |_, _| {},
        )
        .expect("embeddings");
        let args = tool_args(&[("question", "rocks and fish".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Text(text) = outcome else {
            panic!("expected a text outcome");
        };
        assert!(text.contains("empty answer"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_vault_fills_keyword_only_pubs_from_the_chunks_table() {
        let root = tmpdir("ask-hybrid");
        let fixture = crate::fixtures::generate(&root).unwrap();
        let catalog = std::sync::Arc::new(crate::catalog::load(&fixture.corpus).unwrap());
        crate::extract::extract(&fixture.corpus, &fixture.data_dir, &catalog, &[], |_, _| {})
            .expect("extract");
        crate::fts::build(&fixture.data_dir, &catalog, &[], |_, _| {}).expect("fts build");
        // Embed only Fam A, then re-sync Fam B's chunks as pending — the
        // state an interrupted build leaves: rows exist with text but no
        // vectors, so the semantic side cannot score them and the keyword
        // side must supply them from the chunks table.
        let (addr, _rt, captured) = stub_model("answer", 0, 500);
        let model = ModelEndpoint {
            base_url: format!("http://{addr}/v1"),
            model: "test-embed".into(),
            api_key: String::new(),
            embed_model: String::new(),
            chat_model: String::new(),
            dims: 0,
            batch_size: 2,
            concurrency: 1,
        };
        crate::semantic::build_embeddings(
            &fixture.data_dir,
            &catalog,
            &["Fam A".to_string()],
            &model,
            |_, _| {},
        )
        .expect("embeddings");
        let store = crate::semantic::Store::open(&fixture.data_dir).unwrap();
        let revised_b1 = crate::semantic::chunk_markdown(
            "# Chapter\n\nThe Fam B fixture body for pub_b1 mentions rocks and fish. (revised)",
        );
        store.sync_chunks("pub_b1", &revised_b1).unwrap();
        let revised_b2 = crate::semantic::chunk_markdown(
            "# Chapter\n\nThe Fam B fixture body for pub_b2 mentions rocks and fish. (revised)",
        );
        store.sync_chunks("pub_b2", &revised_b2).unwrap();
        drop(store);
        let state = semantic_state(&root, &format!("http://{addr}/v1"));
        let args = tool_args(&[("question", "rocks and fish".into())]);
        let outcome = crate::mcp_tools::ask_vault(Some(&args), &catalog, &state);
        let crate::mcp_tools::Outcome::Text(text) = outcome else {
            panic!("expected a text outcome");
        };
        // Sources fall back to every supplied passage (the stub cites none).
        for id in ["pub_a1", "pub_a2", "pub_b1", "pub_b2"] {
            assert!(
                text.contains(&format!("(id: {id})")),
                "source {id} missing: {text}"
            );
        }
        // The keyword-only pubs joined with their FIRST STORED chunk — the
        // revised text, not the original body the FTS index still holds.
        let body = captured
            .lock()
            .unwrap()
            .clone()
            .expect("chat request captured");
        let messages = body["messages"].as_array().expect("messages array");
        let user = messages[1]["content"].as_str().expect("user content");
        assert!(
            user.contains("(revised)"),
            "keyword-only passage must come from the chunks table: {user}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

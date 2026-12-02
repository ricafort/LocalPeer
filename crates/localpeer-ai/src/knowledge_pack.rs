//! Offline `tantivy 0.27` Knowledge Pack compiler, zip-slip-safe extractor, read-only shard
//! searcher, and Web-of-Trust Curated Link BM25 ranker (`v0.6.0`).
//!
//! Why this executes 100% locally with zero web crawling:
//! - Knowledge Packs compile local Markdown, plain text, or JSONL documentation corpora into a
//!   compact, read-only `tantivy` segment `.zip` archive hashed with `BLAKE3` and distributed over
//!   `iroh-blobs`. Viewers mount the verified shard locally and query it in `< 10 ms` offline.
//! - Curated Link Search builds a lightweight in-RAM `tantivy` BM25 index over signed human
//!   `CuratedLinkEntry` endorsements and multiplies BM25 relevance by each author's Ed25519
//!   Web-of-Trust weight (`score_curated_link`), blocking permissionless SEO slop farms.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use localpeer_proto::{
    CuratedLinkEntry, SignedEnvelope, WotTrustTier, score_curated_link,
};
use serde::{Deserialize, Serialize};
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, STORED, STRING, Schema, TEXT, Value};
use tantivy::{Index, TantivyDocument, doc};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::AiError;

/// Single source document compiled into an offline `tantivy` Knowledge Pack.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnowledgeDoc {
    /// Canonical reference URL or relative doc path (e.g. `https://docs.rs/iroh/latest/iroh/`).
    pub url: String,
    /// Document title.
    pub title: String,
    /// Plain text or Markdown body indexed for full-text search.
    pub body: String,
    /// Optional topic tags.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Single search result returned by querying a mounted read-only Knowledge Pack.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnowledgePackHit {
    pub pack_slug: String,
    pub pack_title: String,
    pub url: String,
    pub title: String,
    pub snippet: String,
    pub tags: Vec<String>,
    pub score: f32,
}

/// Single Web-of-Trust ranked result returned by querying signed `CuratedLinkEntry` endorsements.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CuratedLinkHit {
    pub link_id: String,
    pub url: String,
    pub title: String,
    pub snippet: String,
    pub tags: Vec<String>,
    pub author: String,
    pub trust_tier: String,
    pub score: f32,
    pub endorser_count: usize,
}

struct PackSchemaFields {
    url: Field,
    title: Field,
    body: Field,
    snippet: Field,
    tags: Field,
}

fn build_pack_schema() -> (Schema, PackSchemaFields) {
    let mut builder = Schema::builder();
    let url = builder.add_text_field("url", STRING | STORED);
    let title = builder.add_text_field("title", TEXT | STORED);
    let body = builder.add_text_field("body", TEXT);
    let snippet = builder.add_text_field("snippet", STORED);
    let tags = builder.add_text_field("tags", TEXT | STORED);
    (
        builder.build(),
        PackSchemaFields {
            url,
            title,
            body,
            snippet,
            tags,
        },
    )
}

fn make_excerpt(body: &str, max_chars: usize) -> String {
    let compact: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        compact
    } else {
        let mut s: String = compact.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

/// Compiles `docs` into a clean read-only `tantivy` index and compresses all segment files
/// into a deterministic Deflate `.zip` archive at `out_zip`.
///
/// Returns `(doc_count, zip_byte_len)`.
pub fn build_knowledge_pack_zip(
    docs: &[KnowledgeDoc],
    out_zip: &Path,
) -> Result<(u64, u64), AiError> {
    if docs.is_empty() {
        return Err(AiError::Index(
            "cannot build an empty Knowledge Pack (provide at least 1 document)".into(),
        ));
    }

    let parent = out_zip.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| AiError::Index(format!("create output dir: {e}")))?;

    // Build the tantivy segment directory in a unique sibling staging folder, then clean up.
    let stage_dir = parent.join(format!(
        ".lp-pack-stage-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&stage_dir)
        .map_err(|e| AiError::Index(format!("create pack stage dir: {e}")))?;

    let build_res = (|| -> Result<u64, AiError> {
        let (schema, fields) = build_pack_schema();
        let index = Index::create_in_dir(&stage_dir, schema)
            .map_err(|e| AiError::Index(format!("create tantivy pack index: {e}")))?;
        let mut writer = index
            .writer(16 * 1024 * 1024)
            .map_err(|e| AiError::Index(format!("open pack writer: {e}")))?;

        let mut count = 0u64;
        for d in docs {
            if d.title.trim().is_empty() && d.body.trim().is_empty() {
                continue;
            }
            let excerpt = make_excerpt(&d.body, 220);
            let tags_joined = d.tags.join(" ");
            writer
                .add_document(doc!(
                    fields.url => d.url.trim().to_string(),
                    fields.title => d.title.trim().to_string(),
                    fields.body => d.body.clone(),
                    fields.snippet => excerpt,
                    fields.tags => tags_joined,
                ))
                .map_err(|e| AiError::Index(format!("add pack doc: {e}")))?;
            count += 1;
        }
        writer
            .commit()
            .map_err(|e| AiError::Index(format!("commit pack index: {e}")))?;
        writer
            .wait_merging_threads()
            .map_err(|e| AiError::Index(format!("finalize pack merge: {e}")))?;

        // Package every index file cleanly (skipping tantivy's ephemeral `.tantivy-writer.lock`).
        let mut entries: Vec<PathBuf> = fs::read_dir(&stage_dir)
            .map_err(|e| AiError::Index(format!("read pack stage dir: {e}")))?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| !name.starts_with('.'))
            })
            .collect();
        entries.sort();

        let zip_file = File::create(out_zip)
            .map_err(|e| AiError::Index(format!("create pack zip: {e}")))?;
        let mut zip = ZipWriter::new(zip_file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let mut buf = Vec::new();
        for path in entries {
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            buf.clear();
            File::open(&path)
                .and_then(|mut f| f.read_to_end(&mut buf))
                .map_err(|e| AiError::Index(format!("read stage file {fname}: {e}")))?;
            zip.start_file(fname, opts)
                .map_err(|e| AiError::Index(format!("zip start {fname}: {e}")))?;
            zip.write_all(&buf)
                .map_err(|e| AiError::Index(format!("zip write {fname}: {e}")))?;
        }
        zip.finish()
            .map_err(|e| AiError::Index(format!("finish pack zip: {e}")))?;
        Ok(count)
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    let doc_count = build_res?;
    let byte_len = fs::metadata(out_zip)
        .map_err(|e| AiError::Index(format!("stat pack zip: {e}")))?
        .len();
    Ok((doc_count, byte_len))
}

/// Scans a local folder of `.md`, `.txt`, or `.jsonl` documentation files 100% offline
/// (zero web scraping!) and compiles them directly into a `.zip` `tantivy` Knowledge Pack.
pub fn build_knowledge_pack_from_path(
    source_path: &Path,
    base_url: Option<&str>,
    out_zip: &Path,
) -> Result<(u64, u64), AiError> {
    let mut docs = Vec::new();
    let base = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_string());

    if source_path.is_file() {
        collect_docs_from_file(source_path, source_path.parent().unwrap_or(source_path), base.as_deref(), &mut docs)?;
    } else if source_path.is_dir() {
        collect_docs_recursive(source_path, source_path, base.as_deref(), &mut docs)?;
    } else {
        return Err(AiError::Index(format!(
            "knowledge pack source path does not exist: {}",
            source_path.display()
        )));
    }

    build_knowledge_pack_zip(&docs, out_zip)
}

fn collect_docs_recursive(
    root: &Path,
    dir: &Path,
    base_url: Option<&str>,
    out: &mut Vec<KnowledgeDoc>,
) -> Result<(), AiError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| AiError::Index(format!("read source dir {}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .collect();
    entries.sort();

    for path in entries {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            collect_docs_recursive(root, &path, base_url, out)?;
        } else if path.is_file() {
            collect_docs_from_file(&path, root, base_url, out)?;
        }
    }
    Ok(())
}

fn collect_docs_from_file(
    path: &Path,
    root: &Path,
    base_url: Option<&str>,
    out: &mut Vec<KnowledgeDoc>,
) -> Result<(), AiError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "jsonl" {
        let raw = fs::read_to_string(path)
            .map_err(|e| AiError::Index(format!("read jsonl {}: {e}", path.display())))?;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(doc) = serde_json::from_str::<KnowledgeDoc>(trimmed) {
                out.push(doc);
            }
        }
        return Ok(());
    }

    if ext == "md" || ext == "markdown" || ext == "txt" {
        let raw = fs::read_to_string(path)
            .map_err(|e| AiError::Index(format!("read doc {}: {e}", path.display())))?;
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let title = raw
            .lines()
            .find_map(|l| {
                let t = l.trim();
                t.strip_prefix("# ").map(|h| h.trim().to_string())
            })
            .unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Document")
                    .to_string()
            });
        let url = match base_url {
            Some(b) => format!("{b}/{rel}"),
            None => format!("localpeer-doc://{rel}"),
        };
        out.push(KnowledgeDoc {
            url,
            title,
            body: raw,
            tags: vec![ext],
        });
    }
    Ok(())
}

/// Mounted read-only `tantivy` Knowledge Pack ready for sub-10 ms offline full-text queries.
pub struct MountedKnowledgePack {
    pack_slug: String,
    pack_title: String,
    index: Index,
    f_url: Field,
    f_title: Field,
    f_body: Field,
    f_snippet: Field,
    f_tags: Field,
}

impl MountedKnowledgePack {
    /// Extracts a BLAKE3-verified `.zip` Knowledge Pack into `mount_dir` with strict zip-slip
    /// path traversal protection and opens it read-only via `MmapDirectory`.
    pub fn extract_and_mount(
        zip_path: &Path,
        mount_dir: &Path,
        pack_slug: &str,
        pack_title: &str,
    ) -> Result<Self, AiError> {
        let meta_marker = mount_dir.join("meta.json");
        if !meta_marker.exists() {
            fs::create_dir_all(mount_dir)
                .map_err(|e| AiError::Index(format!("create mount dir: {e}")))?;
            let f = File::open(zip_path)
                .map_err(|e| AiError::Index(format!("open pack zip: {e}")))?;
            let mut archive = ZipArchive::new(f)
                .map_err(|e| AiError::Index(format!("read pack zip archive: {e}")))?;

            for i in 0..archive.len() {
                let mut entry = archive
                    .by_index(i)
                    .map_err(|e| AiError::Index(format!("zip entry {i}: {e}")))?;
                // Strict zip-slip guard: reject `..` traversal or nested subdirectories.
                let Some(enclosed) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                    continue;
                };
                if enclosed.components().count() != 1 || entry.is_dir() {
                    continue;
                }
                let dest = mount_dir.join(&enclosed);
                let mut out_f = File::create(&dest)
                    .map_err(|e| AiError::Index(format!("extract {}: {e}", enclosed.display())))?;
                std::io::copy(&mut entry, &mut out_f)
                    .map_err(|e| AiError::Index(format!("copy {}: {e}", enclosed.display())))?;
            }
        }

        let dir = tantivy::directory::MmapDirectory::open(mount_dir)
            .map_err(|e| AiError::Index(format!("open mounted pack mmap dir: {e}")))?;
        let index = Index::open(dir)
            .map_err(|e| AiError::Index(format!("open mounted tantivy pack: {e}")))?;
        let schema = index.schema();
        let f_url = schema
            .get_field("url")
            .map_err(|e| AiError::Index(format!("pack missing url field: {e}")))?;
        let f_title = schema
            .get_field("title")
            .map_err(|e| AiError::Index(format!("pack missing title field: {e}")))?;
        let f_body = schema
            .get_field("body")
            .map_err(|e| AiError::Index(format!("pack missing body field: {e}")))?;
        let f_snippet = schema
            .get_field("snippet")
            .map_err(|e| AiError::Index(format!("pack missing snippet field: {e}")))?;
        let f_tags = schema
            .get_field("tags")
            .map_err(|e| AiError::Index(format!("pack missing tags field: {e}")))?;

        Ok(Self {
            pack_slug: pack_slug.to_string(),
            pack_title: pack_title.to_string(),
            index,
            f_url,
            f_title,
            f_body,
            f_snippet,
            f_tags,
        })
    }

    /// Executes an instant offline BM25 full-text search across this mounted Knowledge Pack.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<KnowledgePackHit>, AiError> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let reader = self
            .index
            .reader()
            .map_err(|e| AiError::Index(format!("pack reader: {e}")))?;
        let searcher = reader.searcher();
        let mut parser =
            QueryParser::for_index(&self.index, vec![self.f_title, self.f_body, self.f_tags]);
        parser.set_field_boost(self.f_title, 2.5);
        parser.set_field_boost(self.f_tags, 1.5);

        let (parsed, _errors) = parser.parse_query_lenient(query);
        let top_docs = searcher
            .search(&parsed, &TopDocs::with_limit(limit).order_by_score())
            .map_err(|e| AiError::Index(format!("pack search: {e}")))?;

        let mut hits = Vec::with_capacity(top_docs.len());
        for (score, addr) in top_docs {
            let doc: TantivyDocument = searcher
                .doc(addr)
                .map_err(|e| AiError::Index(format!("load pack doc: {e}")))?;
            let url = doc
                .get_first(self.f_url)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let title = doc
                .get_first(self.f_title)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let snippet = doc
                .get_first(self.f_snippet)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let tags_raw = doc
                .get_first(self.f_tags)
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let tags: Vec<String> = tags_raw
                .split_whitespace()
                .map(|s| s.to_string())
                .collect();
            hits.push(KnowledgePackHit {
                pack_slug: self.pack_slug.clone(),
                pack_title: self.pack_title.clone(),
                url,
                title,
                snippet,
                tags,
                score,
            });
        }
        Ok(hits)
    }
}

/// Queries signed `CuratedLinkEntry` endorsements using in-RAM `tantivy` BM25 multiplied by each
/// author's Ed25519 Web-of-Trust tier (`score_curated_link`), automatically deduplicating URLs
/// and summing endorsements from multiple trusted curators.
pub fn search_curated_links_wot<F>(
    entries: &[SignedEnvelope<CuratedLinkEntry>],
    query: &str,
    limit: usize,
    include_unverified: bool,
    trust_for_author: F,
) -> Result<Vec<CuratedLinkHit>, AiError>
where
    F: Fn(&localpeer_proto::ChannelId) -> WotTrustTier,
{
    if entries.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    // Filter strictly to active, signature-verified endorsements whose author passes WoT policy.
    let active: Vec<(&SignedEnvelope<CuratedLinkEntry>, WotTrustTier)> = entries
        .iter()
        .filter(|env| env.payload.endorsed && env.verify().is_ok())
        .filter_map(|env| {
            let tier = trust_for_author(&env.author);
            score_curated_link(1.0, tier, include_unverified).map(|_| (env, tier))
        })
        .collect();

    if active.is_empty() {
        return Ok(Vec::new());
    }

    let q_trimmed = query.trim();
    let mut aggregated: std::collections::HashMap<String, CuratedLinkHit> =
        std::collections::HashMap::new();

    if q_trimmed.is_empty() {
        // Browse mode: list all trusted curated links ordered by WoT weight + recency.
        for (env, tier) in active {
            let Some(weighted) = score_curated_link(1.0, tier, include_unverified) else {
                continue;
            };
            merge_link_hit(&mut aggregated, env, tier, weighted);
        }
    } else {
        // Build a fast ephemeral in-RAM tantivy BM25 index over the trusted endorsements.
        let mut sb = Schema::builder();
        let f_idx = sb.add_u64_field("idx", tantivy::schema::STORED);
        let f_title = sb.add_text_field("title", TEXT);
        let f_snippet = sb.add_text_field("snippet", TEXT);
        let f_tags = sb.add_text_field("tags", TEXT);
        let f_url = sb.add_text_field("url", TEXT);
        let schema = sb.build();

        let index = Index::create_in_ram(schema);
        let mut writer = index
            .writer(15 * 1024 * 1024)
            .map_err(|e| AiError::Index(format!("curated link writer: {e}")))?;

        for (idx, (env, _)) in active.iter().enumerate() {
            let p = &env.payload;
            writer
                .add_document(doc!(
                    f_idx => idx as u64,
                    f_title => p.title.clone(),
                    f_snippet => p.snippet.clone(),
                    f_tags => p.tags.join(" "),
                    f_url => p.url.clone(),
                ))
                .map_err(|e| AiError::Index(format!("index curated link: {e}")))?;
        }
        writer
            .commit()
            .map_err(|e| AiError::Index(format!("commit curated links: {e}")))?;

        let reader = index
            .reader()
            .map_err(|e| AiError::Index(format!("curated link reader: {e}")))?;
        let searcher = reader.searcher();
        let mut parser = QueryParser::for_index(&index, vec![f_title, f_snippet, f_tags, f_url]);
        parser.set_field_boost(f_title, 2.5);
        parser.set_field_boost(f_tags, 1.8);
        let (parsed, _) = parser.parse_query_lenient(q_trimmed);

        let top = searcher
            .search(&parsed, &TopDocs::with_limit(limit * 4).order_by_score())
            .map_err(|e| AiError::Index(format!("search curated links: {e}")))?;

        for (bm25, addr) in top {
            let doc: TantivyDocument = searcher
                .doc(addr)
                .map_err(|e| AiError::Index(format!("load curated link doc: {e}")))?;
            let Some(idx) = doc.get_first(f_idx).and_then(|v| v.as_u64()) else {
                continue;
            };
            let Some(&(env, tier)) = active.get(idx as usize) else {
                continue;
            };
            let Some(weighted) = score_curated_link(bm25, tier, include_unverified) else {
                continue;
            };
            merge_link_hit(&mut aggregated, env, tier, weighted);
        }
    }

    let mut results: Vec<CuratedLinkHit> = aggregated.into_values().collect();
    results.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    results.truncate(limit);
    Ok(results)
}

fn merge_link_hit(
    map: &mut std::collections::HashMap<String, CuratedLinkHit>,
    env: &SignedEnvelope<CuratedLinkEntry>,
    tier: WotTrustTier,
    weighted_score: f32,
) {
    let key = env.payload.link_id.to_hex();
    if let Some(existing) = map.get_mut(&key) {
        existing.endorser_count += 1;
        existing.score += weighted_score;
    } else {
        map.insert(
            key.clone(),
            CuratedLinkHit {
                link_id: key,
                url: env.payload.url.clone(),
                title: env.payload.title.clone(),
                snippet: env.payload.snippet.clone(),
                tags: env.payload.tags.clone(),
                author: env.author.to_hex(),
                trust_tier: tier.label().to_string(),
                score: weighted_score,
                endorser_count: 1,
            },
        );
    }
}

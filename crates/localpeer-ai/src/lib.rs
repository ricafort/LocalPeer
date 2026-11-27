//! 100% On-Device Edge-AI search, chaptering, and advisory labeling for `LocalPeer`.
//!
//! Why 100% local/on-device (`SPEC.md` §8.4):
//! Runs `tantivy 0.27` full-text search, WebVTT chapter suggestion, and advisory spam/NSFW
//! labeling strictly on the user's own hardware (0 outbound network requests, 0 project-operated
//! cloud AI endpoints), staying comfortably inside a 4-6 GB mini-PC RAM envelope.
//!
//! Non-ban invariant:
//! `AdvisoryLabeler` ONLY emits toggleable local `AdvisoryLabel` metadata — it NEVER deletes
//! blobs or bans any `ChannelId`.

use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};

use localpeer_proto::{AdvisoryLabel, BlobHash, ChannelId, ChapterSegment, CreationManifest};
use serde::{Deserialize, Serialize};
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, STORED, STRING, Schema, TEXT, Value};
use tantivy::{Index, IndexWriter, TantivyDocument, Term, doc};
use thiserror::Error;

/// Errors returned by local search indexing or edge-AI inference.
#[derive(Debug, Error)]
pub enum AiError {
    /// Full-text or vector index failure.
    #[error("index error: {0}")]
    Index(String),

    /// Local model weights missing or inference failed.
    #[error("inference error: {0}")]
    Inference(String),
}

/// Single search hit returned by the local `tantivy` + semantic index.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchHit {
    /// Channel that published the matching creation.
    pub creator: ChannelId,
    /// Stable creation slug.
    pub slug: String,
    /// Creation title.
    pub title: String,
    /// Relevance score computed locally.
    pub score: f32,
}

/// Local full-text (`tantivy`) + optional embedding search contract.
pub trait SearchIndex: Send + Sync {
    /// Index or update a creation manifest and optional transcript text.
    fn index_creation(
        &self,
        creator: ChannelId,
        manifest: &CreationManifest,
        transcript_text: Option<&str>,
    ) -> impl Future<Output = Result<(), AiError>> + Send;

    /// Query indexed creations locally with zero outbound network traffic.
    fn search(
        &self,
        query: &str,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<SearchHit>, AiError>> + Send;
}

/// Offline speech-to-text `.vtt` caption generator (e.g., local Whisper in M4).
pub trait CaptionGenerator: Send + Sync {
    /// Transcribe an audio/video file into WebVTT (`.vtt`) text locally.
    fn generate_vtt(
        &self,
        media_path: &Path,
        language_hint: Option<&str>,
    ) -> impl Future<Output = Result<String, AiError>> + Send;
}

/// Local chapter timestamp suggester operating on WebVTT transcripts.
pub trait ChapterSuggester: Send + Sync {
    /// Propose `ChapterSegment` markers from a `.vtt` transcript.
    fn suggest_chapters(
        &self,
        vtt_text: &str,
    ) -> impl Future<Output = Result<Vec<ChapterSegment>, AiError>> + Send;
}

/// Client-side advisory classifier (never bans accounts; only emits toggleable labels).
pub trait AdvisoryLabeler: Send + Sync {
    /// Score untrusted text/metadata and return zero or more non-destructive `AdvisoryLabel`s.
    fn classify(
        &self,
        target_hash: BlobHash,
        text: &str,
    ) -> impl Future<Output = Result<Vec<AdvisoryLabel>, AiError>> + Send;
}

/// Persistent or in-memory `tantivy 0.27` local search engine (zero network calls).
#[derive(Clone)]
pub struct TantivySearchIndex {
    index: Index,
    writer: Arc<Mutex<IndexWriter>>,
    f_doc_key: Field,
    f_creator: Field,
    f_slug: Field,
    f_title: Field,
    f_description: Field,
    f_tags: Field,
    f_transcript: Field,
}

impl TantivySearchIndex {
    /// Open or create a persistent local `tantivy` search index directory.
    pub fn open(index_dir: &Path) -> Result<Self, AiError> {
        std::fs::create_dir_all(index_dir)
            .map_err(|e| AiError::Index(format!("create index dir: {e}")))?;
        let (schema, fields) = build_schema();
        let index = Index::open_or_create(
            tantivy::directory::MmapDirectory::open(index_dir)
                .map_err(|e| AiError::Index(format!("open mmap dir: {e}")))?,
            schema,
        )
        .map_err(|e| AiError::Index(format!("open tantivy index: {e}")))?;
        Self::from_index(index, fields)
    }

    /// Create an in-memory `tantivy` search index (ideal for fast unit tests).
    pub fn open_in_memory() -> Result<Self, AiError> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        Self::from_index(index, fields)
    }

    fn from_index(index: Index, fields: SchemaFields) -> Result<Self, AiError> {
        // 16 MiB writer heap keeps memory footprint well inside the 4-6 GB mini-PC ceiling.
        let writer = index
            .writer(16 * 1024 * 1024)
            .map_err(|e| AiError::Index(format!("create tantivy writer: {e}")))?;
        Ok(Self {
            index,
            writer: Arc::new(Mutex::new(writer)),
            f_doc_key: fields.doc_key,
            f_creator: fields.creator,
            f_slug: fields.slug,
            f_title: fields.title,
            f_description: fields.description,
            f_tags: fields.tags,
            f_transcript: fields.transcript,
        })
    }
}

struct SchemaFields {
    doc_key: Field,
    creator: Field,
    slug: Field,
    title: Field,
    description: Field,
    tags: Field,
    transcript: Field,
}

fn build_schema() -> (Schema, SchemaFields) {
    let mut builder = Schema::builder();
    let doc_key = builder.add_text_field("doc_key", STRING | STORED);
    let creator = builder.add_text_field("creator", STRING | STORED);
    let slug = builder.add_text_field("slug", STRING | STORED);
    let title = builder.add_text_field("title", TEXT | STORED);
    let description = builder.add_text_field("description", TEXT);
    let tags = builder.add_text_field("tags", TEXT);
    let transcript = builder.add_text_field("transcript", TEXT);
    (
        builder.build(),
        SchemaFields {
            doc_key,
            creator,
            slug,
            title,
            description,
            tags,
            transcript,
        },
    )
}

impl SearchIndex for TantivySearchIndex {
    async fn index_creation(
        &self,
        creator: ChannelId,
        manifest: &CreationManifest,
        transcript_text: Option<&str>,
    ) -> Result<(), AiError> {
        let creator_hex = creator.to_hex();
        let doc_key = format!("{creator_hex}/{}", manifest.slug);
        let tags_joined = manifest.tags.join(" ");
        let transcript = transcript_text.unwrap_or("");

        let mut writer = self
            .writer
            .lock()
            .map_err(|_| AiError::Index("tantivy writer mutex poisoned".to_string()))?;

        // Delete any prior version of `(creator, slug)` so updates replace cleanly.
        writer.delete_term(Term::from_field_text(self.f_doc_key, &doc_key));
        writer
            .add_document(doc!(
                self.f_doc_key => doc_key,
                self.f_creator => creator_hex,
                self.f_slug => manifest.slug.clone(),
                self.f_title => manifest.title.clone(),
                self.f_description => manifest.description_md.clone(),
                self.f_tags => tags_joined,
                self.f_transcript => transcript.to_string(),
            ))
            .map_err(|e| AiError::Index(format!("add tantivy doc: {e}")))?;
        writer
            .commit()
            .map_err(|e| AiError::Index(format!("commit tantivy index: {e}")))?;
        Ok(())
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, AiError> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let reader = self
            .index
            .reader()
            .map_err(|e| AiError::Index(format!("open tantivy reader: {e}")))?;
        let searcher = reader.searcher();
        let parser = QueryParser::for_index(
            &self.index,
            vec![self.f_title, self.f_description, self.f_tags, self.f_transcript],
        );
        let parsed = parser
            .parse_query(query)
            .map_err(|e| AiError::Index(format!("parse query '{query}': {e}")))?;
        let top_docs = searcher
            .search(&parsed, &TopDocs::with_limit(limit).order_by_score())
            .map_err(|e| AiError::Index(format!("execute search: {e}")))?;

        let mut hits = Vec::with_capacity(top_docs.len());
        for (score, addr) in top_docs {
            let doc: TantivyDocument = searcher
                .doc(addr)
                .map_err(|e| AiError::Index(format!("load doc: {e}")))?;
            let Some(creator_hex) = doc.get_first(self.f_creator).and_then(|v| v.as_str()) else {
                continue;
            };
            let Ok(creator) = ChannelId::from_hex(creator_hex) else {
                continue;
            };
            let slug = doc
                .get_first(self.f_slug)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let title = doc
                .get_first(self.f_title)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            hits.push(SearchHit {
                creator,
                slug,
                title,
                score,
            });
        }
        Ok(hits)
    }
}

/// Offline WebVTT chapter suggester grouping transcript cues by pause gaps (>= 4s).
#[derive(Clone, Debug, Default)]
pub struct HeuristicChapterSuggester;

impl ChapterSuggester for HeuristicChapterSuggester {
    async fn suggest_chapters(&self, vtt_text: &str) -> Result<Vec<ChapterSegment>, AiError> {
        let cues = parse_vtt_cues(vtt_text);
        if cues.is_empty() {
            return Ok(Vec::new());
        }

        let mut chapters = Vec::new();
        let mut cur_start = cues[0].0;
        let mut cur_end = cues[0].1;
        let mut cur_title = cues[0].2.clone();

        for (start, end, text) in cues.into_iter().skip(1) {
            // Start a new chapter whenever there is a >= 4 second silence gap between cues.
            if start.saturating_sub(cur_end) >= 4_000 {
                chapters.push(ChapterSegment {
                    start_ms: cur_start,
                    end_ms: cur_end,
                    title: truncate_chapter_title(&cur_title),
                });
                cur_start = start;
                cur_title = text;
            }
            cur_end = end.max(cur_end);
        }

        chapters.push(ChapterSegment {
            start_ms: cur_start,
            end_ms: cur_end,
            title: truncate_chapter_title(&cur_title),
        });
        Ok(chapters)
    }
}

fn parse_vtt_cues(vtt: &str) -> Vec<(u64, u64, String)> {
    let mut cues = Vec::new();
    let lines: Vec<&str> = vtt.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if let Some((raw_start, raw_end)) = line.split_once("-->")
            && let (Some(start), Some(end)) = (parse_vtt_ms(raw_start), parse_vtt_ms(raw_end))
        {
            i += 1;
            let mut text_parts = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                text_parts.push(lines[i].trim());
                i += 1;
            }
            let text = text_parts.join(" ");
            if !text.is_empty() {
                cues.push((start, end, text));
            }
            continue;
        }
        i += 1;
    }
    cues
}

fn parse_vtt_ms(raw: &str) -> Option<u64> {
    let tok = raw.split_whitespace().next()?;
    let (hms, ms_str) = tok.split_once('.').unwrap_or((tok, "0"));
    let ms: u64 = ms_str.chars().take(3).collect::<String>().parse().ok()?;
    let parts: Vec<u64> = hms.split(':').map(|p| p.parse::<u64>().ok()).collect::<Option<_>>()?;
    match parts.as_slice() {
        [m, s] => Some((m * 60 + s) * 1000 + ms),
        [h, m, s] => Some((h * 3600 + m * 60 + s) * 1000 + ms),
        _ => None,
    }
}

fn truncate_chapter_title(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= 48 {
        trimmed.to_string()
    } else {
        let mut short: String = trimmed.chars().take(45).collect();
        short.push_str("...");
        short
    }
}

/// Local non-destructive advisory spam/NSFW classifier (emits toggleable labels ONLY).
///
/// Why this NEVER causes YouTube-style false bans:
/// Emits advisory tags scoped purely to the viewer's own UI filter preferences and never
/// touches direct subscriptions or any creator's channel state.
#[derive(Clone, Debug, Default)]
pub struct HeuristicAdvisoryLabeler;

impl AdvisoryLabeler for HeuristicAdvisoryLabeler {
    async fn classify(
        &self,
        target_hash: BlobHash,
        text: &str,
    ) -> Result<Vec<AdvisoryLabel>, AiError> {
        let lower = text.to_ascii_lowercase();
        let mut labels = Vec::new();

        // Detect high-signal commercial scam / crypto-phishing patterns without flagging normal links.
        let link_count = lower.matches("http://").count() + lower.matches("https://").count();
        let scam_keywords = [
            "double your crypto",
            "whatsapp recovery",
            "telegram unban",
            "guaranteed profit",
            "free giveaway claim now",
        ];
        if link_count >= 3 || scam_keywords.iter().any(|kw| lower.contains(kw)) {
            labels.push(AdvisoryLabel {
                target_hash,
                label: "spam-link".to_string(),
                confidence_bps: if link_count >= 3 { 8000 } else { 9200 },
            });
        }

        if lower.contains("[nsfw]") || lower.contains("#nsfw") {
            labels.push(AdvisoryLabel {
                target_hash,
                label: "nsfw".to_string(),
                confidence_bps: 9000,
            });
        }

        Ok(labels)
    }
}

// TODO(M4+): Add optional on-device ONNX Runtime sub-4B advisory labeler weights loader.

/// 100% offline local `whisper-cli` (`whisper.cpp`) WebVTT caption generator.
///
/// Why a local CLI wrapper:
/// Invokes the user's locally installed `whisper-cli` binary + GGML model file with zero
/// outbound network traffic, keeping `localpeer-ai` strictly on-device (`SPEC.md` §8.4).
#[derive(Clone, Debug)]
pub struct WhisperCliCaptionGenerator {
    whisper_bin: String,
    model_path: std::path::PathBuf,
}

impl WhisperCliCaptionGenerator {
    /// Configure a local `whisper-cli` runner pointing at a local GGML model file.
    pub fn new(whisper_bin: impl Into<String>, model_path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            whisper_bin: whisper_bin.into(),
            model_path: model_path.into(),
        }
    }
}

impl CaptionGenerator for WhisperCliCaptionGenerator {
    async fn generate_vtt(
        &self,
        media_path: &Path,
        language_hint: Option<&str>,
    ) -> Result<String, AiError> {
        if !self.model_path.exists() {
            return Err(AiError::Inference(format!(
                "local Whisper model not found at {}",
                self.model_path.display()
            )));
        }

        let mut cmd = tokio::process::Command::new(&self.whisper_bin);
        cmd.arg("-m")
            .arg(&self.model_path)
            .arg("-f")
            .arg(media_path)
            .arg("--output-vtt")
            .arg("--no-prints");
        if let Some(lang) = language_hint {
            cmd.arg("-l").arg(lang);
        }

        let output = cmd.output().await.map_err(|e| {
            AiError::Inference(format!("failed to invoke local whisper-cli: {e}"))
        })?;
        if !output.status.success() {
            return Err(AiError::Inference(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }

        let expected_vtt = media_path.with_extension("vtt");
        if expected_vtt.exists() {
            tokio::fs::read_to_string(&expected_vtt)
                .await
                .map_err(|e| AiError::Inference(format!("read generated .vtt: {e}")))
        } else {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
    }
}

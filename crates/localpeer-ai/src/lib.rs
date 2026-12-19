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

use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub mod knowledge_pack;
pub mod visual_nsfw;
pub use knowledge_pack::{
    CuratedLinkHit, KnowledgeDoc, KnowledgePackHit, MountedKnowledgePack,
    build_knowledge_pack_from_path, build_knowledge_pack_zip, search_curated_links_wot,
};
pub use visual_nsfw::{
    LocalVisionScannerStatus, RGB64_DIM, RGB64_FRAME_BYTES, RGB64_PIXELS, RGBA64_FRAME_BYTES,
    VISUAL_NSFW_LABEL, VISUAL_NSFW_MULTI_FRAME_THRESHOLD_BPS,
    VISUAL_NSFW_SINGLE_FRAME_THRESHOLD_BPS, VisualNsfwScanReport, probe_local_vision_scanner,
    rgba64_to_rgb64, scan_media_file_visual_nsfw, scan_rgb64_frames,
};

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
    reader: tantivy::IndexReader,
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
    /// Remove a creation `(creator, slug)` from the local `tantivy` search index (used when a
    /// creator deletes an upload or when `purge_refused_blob` scrubs refused content).
    pub async fn remove_creation(&self, creator: ChannelId, slug: &str) -> Result<(), AiError> {
        let this = self.clone();
        let doc_key = format!("{}/{}", creator.to_hex(), slug);
        tokio::task::spawn_blocking(move || {
            let mut writer = this
                .writer
                .lock()
                .map_err(|_| AiError::Index("tantivy writer mutex poisoned".to_string()))?;
            writer.delete_term(Term::from_field_text(this.f_doc_key, &doc_key));
            writer
                .commit()
                .map_err(|e| AiError::Index(format!("commit tantivy delete: {e}")))?;
            drop(writer);
            this.reader
                .reload()
                .map_err(|e| AiError::Index(format!("reload tantivy reader: {e}")))?;
            Ok(())
        })
        .await
        .map_err(|e| AiError::Index(format!("tantivy delete task join: {e}")))?
    }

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
        // Reuse one persistent `IndexReader` with manual reload after commits (`W2-P2-2`) instead
        // of spawning background reload threads on every search query.
        let reader = index
            .reader_builder()
            .reload_policy(tantivy::ReloadPolicy::Manual)
            .try_into()
            .map_err(|e| AiError::Index(format!("create tantivy reader: {e}")))?;
        // 16 MiB writer heap keeps memory footprint well inside the 4-6 GB mini-PC ceiling.
        let writer = index
            .writer(16 * 1024 * 1024)
            .map_err(|e| AiError::Index(format!("create tantivy writer: {e}")))?;
        Ok(Self {
            index,
            reader,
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
        let this = self.clone();
        let creator_hex = creator.to_hex();
        let slug = manifest.slug.clone();
        let title = manifest.title.clone();
        let description_md = manifest.description_md.clone();
        let doc_key = format!("{creator_hex}/{slug}");
        let tags_joined = manifest.tags.join(" ");
        let transcript = transcript_text.unwrap_or("").to_string();

        // Offload synchronous tantivy commit + reader reload to blocking thread pool (`W2-P2-2`).
        tokio::task::spawn_blocking(move || {
            let mut writer = this
                .writer
                .lock()
                .map_err(|_| AiError::Index("tantivy writer mutex poisoned".to_string()))?;

            // Delete any prior version of `(creator, slug)` so updates replace cleanly.
            writer.delete_term(Term::from_field_text(this.f_doc_key, &doc_key));
            writer
                .add_document(doc!(
                    this.f_doc_key => doc_key,
                    this.f_creator => creator_hex,
                    this.f_slug => slug,
                    this.f_title => title,
                    this.f_description => description_md,
                    this.f_tags => tags_joined,
                    this.f_transcript => transcript,
                ))
                .map_err(|e| AiError::Index(format!("add tantivy doc: {e}")))?;
            writer
                .commit()
                .map_err(|e| AiError::Index(format!("commit tantivy index: {e}")))?;
            drop(writer);
            this.reader
                .reload()
                .map_err(|e| AiError::Index(format!("reload tantivy reader: {e}")))?;
            Ok(())
        })
        .await
        .map_err(|e| AiError::Index(format!("tantivy index task join: {e}")))?
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, AiError> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let this = self.clone();
        let query_owned = query.to_string();
        tokio::task::spawn_blocking(move || {
            let searcher = this.reader.searcher();
            let parser = QueryParser::for_index(
                &this.index,
                vec![this.f_title, this.f_description, this.f_tags, this.f_transcript],
            );
            // Lenient parsing prevents user input with `:`, `"`, or `[` from returning errors (`W2-P1-8`).
            let (parsed, _errs) = parser.parse_query_lenient(&query_owned);
            let top_docs = searcher
                .search(&parsed, &TopDocs::with_limit(limit).order_by_score())
                .map_err(|e| AiError::Index(format!("execute search: {e}")))?;

            let mut hits = Vec::with_capacity(top_docs.len());
            for (score, addr) in top_docs {
                let doc: TantivyDocument = searcher
                    .doc(addr)
                    .map_err(|e| AiError::Index(format!("load doc: {e}")))?;
                let Some(creator_hex) = doc.get_first(this.f_creator).and_then(|v| v.as_str())
                else {
                    continue;
                };
                let Ok(creator) = ChannelId::from_hex(creator_hex) else {
                    continue;
                };
                let slug = doc
                    .get_first(this.f_slug)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let title = doc
                    .get_first(this.f_title)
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
        })
        .await
        .map_err(|e| AiError::Index(format!("tantivy search task join: {e}")))?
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
    let (hms, frac_str) = tok
        .split_once('.')
        .or_else(|| tok.split_once(','))
        .unwrap_or((tok, "0"));
    // Right-pad fractional seconds to 3 digits so `00:01.5` -> 500ms (not 5ms!) (`W2-P1-8`).
    let frac_digits: String = frac_str.chars().take(3).collect();
    if frac_digits.is_empty() || !frac_digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let ms_val: u64 = frac_digits.parse().ok()?;
    let ms = match frac_digits.len() {
        1 => ms_val * 100,
        2 => ms_val * 10,
        _ => ms_val,
    };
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

// Optional local ONNX / vision CLI upgrade implemented in `visual_nsfw.rs` (`VULN-7`).

/// Extracts clean spoken text from a WebVTT (`.vtt`) file (stripping `WEBVTT` headers and
/// timestamp arrows) so `TantivySearchIndex` indexes spoken dialogue cleanly for local search.
pub fn extract_plain_transcript(vtt: &str) -> String {
    let cues = parse_vtt_cues(vtt);
    cues.into_iter()
        .map(|(_, _, text)| text)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Formats `ChapterSegment` markers into creator-friendly `MM:SS Title` lines for Studio editing.
pub fn format_chapters_text(chapters: &[ChapterSegment]) -> String {
    chapters
        .iter()
        .map(|c| {
            let total_secs = c.start_ms / 1000;
            let hrs = total_secs / 3600;
            let mins = (total_secs % 3600) / 60;
            let secs = total_secs % 60;
            if hrs > 0 {
                format!("{hrs:02}:{mins:02}:{secs:02} {}", c.title)
            } else {
                format!("{mins:02}:{secs:02} {}", c.title)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Local on-device Whisper availability report (100% offline — zero cloud endpoints).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalWhisperStatus {
    /// True if a local Whisper binary + model (or Python `whisper` CLI) was detected.
    pub available: bool,
    /// Detected backend (`"whisper-cli"`, `"whisper"`, or `"none"`).
    pub backend: String,
    /// Path to detected local GGML model file if using `whisper-cli`.
    pub model_path: Option<String>,
    /// Recommended local directory where users can place `ggml-base.en.bin` weights.
    pub models_dir: String,
}

/// Probes the local machine for `whisper-cli` (`whisper.cpp`) + a `.bin` GGML model inside
/// `models_dir` (or `LOCALPEER_WHISPER_MODEL`), falling back to local Python `whisper` CLI.
pub async fn probe_local_whisper(models_dir: &Path) -> LocalWhisperStatus {
    let models_dir_str = models_dir.to_string_lossy().to_string();

    // Check explicit env override first, then scan `<data_dir>/models/*.bin`.
    let mut found_model: Option<std::path::PathBuf> = std::env::var("LOCALPEER_WHISPER_MODEL")
        .ok()
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file());

    if found_model.is_none()
        && let Ok(entries) = std::fs::read_dir(models_dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("bin"))
            {
                found_model = Some(p);
                break;
            }
        }
    }

    let has_whisper_cli = tokio::process::Command::new("whisper-cli")
        .arg("--help")
        .kill_on_drop(true)
        .output()
        .await
        .is_ok();

    if has_whisper_cli && let Some(model) = found_model {
        return LocalWhisperStatus {
            available: true,
            backend: "whisper-cli".to_string(),
            model_path: Some(model.to_string_lossy().to_string()),
            models_dir: models_dir_str,
        };
    }

    let has_py_whisper = tokio::process::Command::new("whisper")
        .arg("--help")
        .kill_on_drop(true)
        .output()
        .await
        .is_ok();
    if has_py_whisper {
        return LocalWhisperStatus {
            available: true,
            backend: "whisper".to_string(),
            model_path: None,
            models_dir: models_dir_str,
        };
    }

    LocalWhisperStatus {
        available: false,
        backend: "none".to_string(),
        model_path: found_model.map(|p| p.to_string_lossy().to_string()),
        models_dir: models_dir_str,
    }
}

/// 100% offline local `whisper-cli` (`whisper.cpp`) WebVTT caption generator.
///
/// Why a local CLI wrapper with automatic 16 kHz WAV extraction:
/// Invokes the user's locally installed `whisper-cli` binary + GGML model file with zero
/// outbound network traffic (`SPEC.md` §8.4), and automatically runs local `ffmpeg` to decode
/// `.mp4`/`.mkv`/`.webm` inputs into 16 kHz mono PCM WAV required by `whisper.cpp`.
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

static WHISPER_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Drop guard that always removes temporary Whisper WAV / `.vtt` files even on error or task abort.
struct TempCleanupGuard(Vec<PathBuf>);
impl Drop for TempCleanupGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Appends `.vtt` to a `whisper-cli -of <prefix>` path without clobbering dots inside `<prefix>`
/// (`Path::with_extension("vtt")` would replace `.lp_captions` instead of appending `.vtt`!).
pub fn whisper_vtt_output_path(out_prefix: &Path) -> PathBuf {
    let mut os = OsString::from(out_prefix.as_os_str());
    os.push(".vtt");
    PathBuf::from(os)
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

        let seq = WHISPER_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir();
        let mut cleanup = TempCleanupGuard(Vec::new());

        // Convert non-WAV media files to 16 kHz mono WAV inside `temp_dir()` so we never write
        // into read-only media folders or collide across concurrent transcription jobs (`W2-P1-1`).
        let is_wav = media_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        let input_for_whisper = if is_wav {
            media_path.to_path_buf()
        } else {
            let wav_path = tmp_dir.join(format!("localpeer-whisper-{pid}-{seq}.wav"));
            cleanup.0.push(wav_path.clone());
            let ff = tokio::process::Command::new("ffmpeg")
                .args(["-nostdin", "-y", "-hide_banner", "-i"])
                .arg(media_path)
                .args(["-vn", "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"])
                .arg(&wav_path)
                .kill_on_drop(true)
                .output()
                .await
                .map_err(|e| AiError::Inference(format!("ffmpeg wav extraction failed: {e}")))?;
            if !ff.status.success() || !wav_path.exists() {
                return Err(AiError::Inference(format!(
                    "ffmpeg audio extraction failed: {}",
                    String::from_utf8_lossy(&ff.stderr)
                )));
            }
            wav_path
        };

        let out_prefix = tmp_dir.join(format!("localpeer-whisper-out-{pid}-{seq}"));
        let expected_vtt = whisper_vtt_output_path(&out_prefix);
        cleanup.0.push(expected_vtt.clone());

        let mut cmd = tokio::process::Command::new(&self.whisper_bin);
        cmd.arg("-m")
            .arg(&self.model_path)
            .arg("-f")
            .arg(&input_for_whisper)
            .arg("--output-vtt")
            .arg("-of")
            .arg(&out_prefix)
            .arg("--no-prints")
            .kill_on_drop(true);
        if let Some(lang) = language_hint
            && !lang.trim().is_empty()
        {
            // Prevent flag injection if a malformed language hint begins with `-`.
            let clean_lang = lang.trim();
            if clean_lang
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && !clean_lang.starts_with('-')
            {
                cmd.arg("-l").arg(clean_lang);
            }
        }

        let output = cmd.output().await.map_err(|e| {
            AiError::Inference(format!("failed to invoke local whisper-cli: {e}"))
        })?;
        if !output.status.success() {
            return Err(AiError::Inference(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }

        let fallback_vtt = media_path.with_extension("vtt");
        let vtt_result = if expected_vtt.exists() {
            tokio::fs::read_to_string(&expected_vtt)
                .await
                .map_err(|e| AiError::Inference(format!("read generated .vtt: {e}")))?
        } else if fallback_vtt.exists() {
            tokio::fs::read_to_string(&fallback_vtt)
                .await
                .map_err(|e| AiError::Inference(format!("read generated .vtt: {e}")))?
        } else {
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        Ok(vtt_result)
    }
}

//! Edge-AI search, captioning, chapter suggestion, and advisory labeling for `LocalPeer`.
//!
//! Why this crate exists:
//! Runs all search indexing (`tantivy`), Whisper `.vtt` subtitle generation, chapter
//! suggestions, and spam/NSFW classification strictly on the user's own hardware within
//! a lean 4-6 GB mini-PC memory envelope.
//!
//! Non-ban invariant:
//! `AdvisoryLabeler` may ONLY emit local advisory metadata (`AdvisoryLabel`) that a
//! viewer chooses to filter or display — it NEVER deletes files or bans a `ChannelId`.

use std::future::Future;
use std::path::Path;

use localpeer_proto::{AdvisoryLabel, BlobHash, ChannelId, ChapterSegment, CreationManifest};
use serde::{Deserialize, Serialize};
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

/// Offline speech-to-text `.vtt` caption generator (e.g., local Whisper).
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

// TODO(M2): Implement `TantivySearchIndex` and deterministic heuristic `AdvisoryLabeler`.
// TODO(M4): Add local `whisper.cpp` caption runner and optional ONNX sub-4B advisory classifier.

//! 100% offline test double for YouTube resumable uploads and Atom XML RSS feeds.
//!
//! Why this crate exists:
//! Protects the workspace's strict Google/YouTube quarantine invariant by binding
//! exclusively to `127.0.0.1` and implementing the exact 2-step `uploadType=resumable`
//! HTTP contract and `/feeds/videos.xml?channel_id=UC...` Atom XML responses locally.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Configuration for the offline localhost `mock-youtube` server.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MockYouTubeConfig {
    /// Bind address — MUST remain loopback (`127.0.0.1:0` for ephemeral test ports).
    pub bind_addr: SocketAddr,
}

impl Default for MockYouTubeConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        }
    }
}

/// Recorded upload captured by `mock-youtube` for offline test assertions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MockUploadRecord {
    /// Synthetic YouTube video ID returned to the client.
    pub video_id: String,
    /// Title extracted from the initial `POST ?uploadType=resumable` JSON body.
    pub title: String,
    /// Total media bytes received via `PUT /upload-session/<id>`.
    pub bytes_received: u64,
}

/// Errors produced by the offline mock server.
#[derive(Debug, Error)]
pub enum MockYouTubeError {
    /// Refused to bind to a non-loopback interface.
    #[error("mock-youtube may only bind to loopback addresses, got {0}")]
    NonLoopbackBind(SocketAddr),

    /// Underlying socket bind or server error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Validates that `cfg.bind_addr` is strictly loopback before starting the test double.
pub fn validate_loopback(cfg: &MockYouTubeConfig) -> Result<(), MockYouTubeError> {
    if !cfg.bind_addr.ip().is_loopback() {
        return Err(MockYouTubeError::NonLoopbackBind(cfg.bind_addr));
    }
    Ok(())
}

// TODO(M2): Implement `MockYouTubeServer::spawn` using `axum` with:
// 1. `POST /upload/youtube/v3/videos?uploadType=resumable&part=snippet,status`
// 2. `PUT /upload-session/:session_id` (Content-Range chunk assembly)
// 3. `GET /feeds/videos.xml?channel_id=...` (synthetic Atom XML fixtures)

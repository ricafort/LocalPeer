//! Zero-central-server creator-owned passive mirror uploader (Cloudflare R2 / S3 SigV4 + Blossom PUT).
//!
//! Why this module exists (`artifacts/peertube_gap_closure_plan.md` Phase C):
//! When a creator's laptop sleeps, at least one online copy of their BLAKE3 blobs must exist for
//! 24/7 availability and instant iPhone/Chrome browser playback via creator-hosted static sites
//! (`localpeerd export-site`) or `--public-web`.
//! Cloudflare R2 gives every creator 10 GB free storage + $0 egress forever. Uploading each
//! content-addressed blob under its 64-char hex BLAKE3 hash (`/{blake3_hex}`) lets both
//! `HttpRangeGateway` (BLAKE3-verified fallback) and creator-hosted static sites stream
//! seamlessly—with zero LocalPeer-operated cloud servers and zero vendor lock-in.
//!
//! Security & memory invariants:
//! - Pure-Rust RFC 2104 HMAC-SHA256 + AWS SigV4 (`AWS4-HMAC-SHA256`) using existing `sha2` crate
//!   (MIT/Apache-2.0, zero extra dependencies).
//! - Streams large video files directly from `tokio::fs::File` with `Content-Length` +
//!   `x-amz-content-sha256: UNSIGNED-PAYLOAD` so 4K VODs never buffer into RAM.
//! - Allowlists `https://` and `http://` endpoints only and never logs secret keys.

use std::fmt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use localpeer_proto::BlobHash;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{BridgeError, sha256_hex};

/// Upload protocol for creator-owned passive HTTP mirrors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorUploadMode {
    /// S3-compatible `PUT /{bucket}/{blake3_hex}` signed with AWS Signature Version 4
    /// (works with Cloudflare R2, Backblaze B2, MinIO, Garage, and AWS S3).
    #[default]
    S3R2,
    /// Direct HTTP `PUT {endpoint_url}/{blake3_hex}` with optional `Authorization` header
    /// (for custom Blossom-style or WebDAV/Caddy/Worker mirror endpoints).
    BlossomPut,
}

/// Persisted creator configuration for automatic passive mirroring on publish.
///
/// Stored strictly inside the creator's local `<data_dir>/mirror_upload.json` and NEVER
/// exported to `public-web`, static site exports, or gossip announcements.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorUploadConfig {
    /// Master switch: when `true`, newly published public media/thumbnails/captions are
    /// automatically mirrored to the creator's own bucket after local `iroh-blobs` import.
    #[serde(default)]
    pub enabled: bool,
    /// Upload protocol (`s3_r2` or `blossom_put`).
    #[serde(default)]
    pub mode: MirrorUploadMode,
    /// Upload API endpoint base URL:
    /// - Cloudflare R2: `https://<account_id>.r2.cloudflarestorage.com`
    /// - MinIO / S3: `https://s3.us-east-1.amazonaws.com` or `http://127.0.0.1:9000`
    /// - Blossom/HTTP PUT: `https://mirror.example.com/blobs`
    #[serde(default)]
    pub endpoint_url: String,
    /// Bucket name (required for `s3_r2`, ignored for `blossom_put`).
    #[serde(default)]
    pub bucket: String,
    /// Signing region (`"auto"` for Cloudflare R2; e.g. `"us-east-1"` for S3/MinIO).
    #[serde(default = "default_r2_region")]
    pub region: String,
    /// Public read-only HTTPS base URL advertised in `ChannelProfile.blossom_mirrors`
    /// (e.g., `https://pub-xxxx.r2.dev` or `https://media.yourdomain.com`).
    /// Viewers fetch `{public_base_url}/{blake3_hex}` and verify every byte with BLAKE3.
    #[serde(default)]
    pub public_base_url: String,
    /// S3/R2 Access Key ID (`s3_r2` mode).
    #[serde(default)]
    pub access_key_id: String,
    /// S3/R2 Secret Access Key (`s3_r2` mode). Redacted in all UI `GET` responses.
    #[serde(default)]
    pub secret_access_key: String,
    /// Optional `Authorization` header value (`Bearer ...` or `Nostr ...`) for `blossom_put`.
    #[serde(default)]
    pub auth_header: String,
}

impl fmt::Debug for MirrorUploadConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MirrorUploadConfig")
            .field("enabled", &self.enabled)
            .field("mode", &self.mode)
            .field("endpoint_url", &self.endpoint_url)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("public_base_url", &self.public_base_url)
            .field("access_key_id", &self.access_key_id)
            .field(
                "secret_access_key",
                &if self.secret_access_key.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field(
                "auth_header",
                &if self.auth_header.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .finish()
    }
}

fn default_r2_region() -> String {
    "auto".to_string()
}

fn is_loopback_mirror_url(url: &reqwest::Url) -> bool {
    match url.host_str() {
        Some(h) if h.eq_ignore_ascii_case("localhost") => true,
        Some(h) => h
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

impl MirrorUploadConfig {
    /// Validate that required URLs and credentials are well-formed before saving or uploading.
    /// Enforces `https://` for non-loopback credentialed endpoints (`W2-P0-4`).
    pub fn validate(&self) -> Result<(), BridgeError> {
        let ep = self.endpoint_url.trim();
        let parsed_ep = reqwest::Url::parse(ep)
            .map_err(|e| BridgeError::InvalidFormat(format!("invalid endpoint_url: {e}")))?;
        if !parsed_ep.username().is_empty() || parsed_ep.password().is_some() {
            return Err(BridgeError::InvalidFormat(
                "endpoint_url must not contain embedded credentials".to_string(),
            ));
        }
        let has_creds = self.mode == MirrorUploadMode::S3R2 || !self.auth_header.trim().is_empty();
        match parsed_ep.scheme() {
            "https" => {}
            "http" if is_loopback_mirror_url(&parsed_ep) || !has_creds => {}
            "http" => {
                return Err(BridgeError::InvalidFormat(
                    "non-loopback credentialed mirror endpoint_url must use https://".to_string(),
                ));
            }
            _ => {
                return Err(BridgeError::InvalidFormat(
                    "endpoint_url must start with https:// or http://".to_string(),
                ));
            }
        }
        let pub_url = self.public_base_url.trim();
        if !pub_url.is_empty() {
            let parsed_pub = reqwest::Url::parse(pub_url).map_err(|e| {
                BridgeError::InvalidFormat(format!("invalid public_base_url: {e}"))
            })?;
            if !matches!(parsed_pub.scheme(), "https" | "http") {
                return Err(BridgeError::InvalidFormat(
                    "public_base_url must start with https:// or http://".to_string(),
                ));
            }
        }
        if self.mode == MirrorUploadMode::S3R2 {
            let bucket = self.bucket.trim();
            if bucket.is_empty()
                || !bucket
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
            {
                return Err(BridgeError::InvalidFormat(
                    "bucket must be a valid non-empty S3/R2 bucket name".to_string(),
                ));
            }
            if self.access_key_id.trim().is_empty() || self.secret_access_key.trim().is_empty() {
                return Err(BridgeError::InvalidFormat(
                    "access_key_id and secret_access_key are required for S3 / Cloudflare R2 mode"
                        .to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Public viewer-facing URL for a mirrored BLAKE3 blob (`{public_base_url}/{blake3_hex}`).
    pub fn public_blob_url(&self, blob: &BlobHash) -> String {
        let base = self.public_base_url.trim().trim_end_matches('/');
        if !base.is_empty() {
            return format!("{base}/{}", blob.to_hex());
        }
        let ep = self.endpoint_url.trim().trim_end_matches('/');
        match self.mode {
            MirrorUploadMode::S3R2 => format!("{ep}/{}/{}", self.bucket.trim(), blob.to_hex()),
            MirrorUploadMode::BlossomPut => format!("{ep}/{}", blob.to_hex()),
        }
    }
}

/// Receipt returned after uploading a single BLAKE3-addressed blob to a creator mirror.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorUploadReceipt {
    pub blob_hex: String,
    pub bytes_uploaded: u64,
    pub public_url: String,
    pub skipped_existing: bool,
}

/// Async HTTP client for mirroring BLAKE3 blobs to a creator's own R2/S3 or Blossom endpoint.
#[derive(Clone, Debug)]
pub struct MirrorUploader {
    client: reqwest::Client,
}

impl Default for MirrorUploader {
    fn default() -> Self {
        Self::new()
    }
}

impl MirrorUploader {
    /// Construct a new uploader with generous streaming timeouts and redirects disabled so
    /// S3/R2/Blossom credentials can never leak across origins (`W2-P0-4`).
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }

    /// Upload in-memory bytes (ideal for thumbnails, `.vtt` captions, or small files) keyed by
    /// `blob.to_hex()`. Computes exact SHA-256 payload digest for SigV4 integrity.
    pub async fn upload_bytes(
        &self,
        cfg: &MirrorUploadConfig,
        blob: &BlobHash,
        mime_type: &str,
        bytes: Vec<u8>,
    ) -> Result<MirrorUploadReceipt, BridgeError> {
        cfg.validate()?;
        let byte_len = bytes.len() as u64;
        let payload_hash = sha256_hex(&bytes);
        self.execute_put(
            cfg,
            blob,
            mime_type,
            byte_len,
            &payload_hash,
            reqwest::Body::from(bytes),
        )
        .await
    }

    /// Stream a file directly from disk to the creator's mirror without buffering it in RAM.
    /// Uses `UNSIGNED-PAYLOAD` (standard S3/R2 streaming mode) + exact `Content-Length`.
    pub async fn upload_file(
        &self,
        cfg: &MirrorUploadConfig,
        blob: &BlobHash,
        mime_type: &str,
        path: &Path,
    ) -> Result<MirrorUploadReceipt, BridgeError> {
        cfg.validate()?;
        let meta = tokio::fs::metadata(path).await?;
        let byte_len = meta.len();
        let file = tokio::fs::File::open(path).await?;
        self.execute_put(
            cfg,
            blob,
            mime_type,
            byte_len,
            "UNSIGNED-PAYLOAD",
            reqwest::Body::from(file),
        )
        .await
    }

    /// Check whether `blob` already exists on the remote mirror via `HEAD` (avoids re-uploading
    /// already-mirrored videos during 1-click catalog backfill).
    pub async fn head_exists(
        &self,
        cfg: &MirrorUploadConfig,
        blob: &BlobHash,
    ) -> Result<bool, BridgeError> {
        cfg.validate()?;
        let key = blob.to_hex();
        let (url, host, canonical_uri) = build_target_url(cfg, &key)?;
        let mut req = self.client.head(&url);

        match cfg.mode {
            MirrorUploadMode::S3R2 => {
                let (amz_date, date_stamp) = utc_amz_timestamps(SystemTime::now());
                let empty_sha = sha256_hex(b"");
                let region = effective_region(&cfg.region);
                let auth = sign_aws_v4(
                    "HEAD",
                    &canonical_uri,
                    &host,
                    &empty_sha,
                    &amz_date,
                    &date_stamp,
                    region,
                    cfg.access_key_id.trim(),
                    cfg.secret_access_key.trim(),
                );
                req = req
                    .header("x-amz-content-sha256", empty_sha)
                    .header("x-amz-date", amz_date)
                    .header(reqwest::header::AUTHORIZATION, auth);
            }
            MirrorUploadMode::BlossomPut => {
                let auth = cfg.auth_header.trim();
                if !auth.is_empty() {
                    req = req.header(reqwest::header::AUTHORIZATION, auth);
                }
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("mirror HEAD {key} failed: {e}")))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(true);
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(false);
        }
        // Surface 401/403/5xx auth or endpoint failures instead of falsely reporting "not found" (`W2-P1-7`).
        Err(BridgeError::Http(format!(
            "mirror HEAD {key} returned HTTP {status}"
        )))
    }

    async fn execute_put(
        &self,
        cfg: &MirrorUploadConfig,
        blob: &BlobHash,
        mime_type: &str,
        byte_len: u64,
        payload_hash: &str,
        body: reqwest::Body,
    ) -> Result<MirrorUploadReceipt, BridgeError> {
        let key = blob.to_hex();
        let (url, host, canonical_uri) = build_target_url(cfg, &key)?;

        let mut req = self
            .client
            .put(&url)
            .header(reqwest::header::CONTENT_TYPE, mime_type)
            .header(reqwest::header::CONTENT_LENGTH, byte_len.to_string())
            .header(
                reqwest::header::CACHE_CONTROL,
                "public, max-age=31536000, immutable",
            )
            .body(body);

        match cfg.mode {
            MirrorUploadMode::S3R2 => {
                let (amz_date, date_stamp) = utc_amz_timestamps(SystemTime::now());
                let region = effective_region(&cfg.region);
                let auth = sign_aws_v4(
                    "PUT",
                    &canonical_uri,
                    &host,
                    payload_hash,
                    &amz_date,
                    &date_stamp,
                    region,
                    cfg.access_key_id.trim(),
                    cfg.secret_access_key.trim(),
                );
                req = req
                    .header("x-amz-content-sha256", payload_hash)
                    .header("x-amz-date", amz_date)
                    .header(reqwest::header::AUTHORIZATION, auth);
            }
            MirrorUploadMode::BlossomPut => {
                let auth = cfg.auth_header.trim();
                if !auth.is_empty() {
                    req = req.header(reqwest::header::AUTHORIZATION, auth);
                }
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("mirror PUT {key} failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            let snippet: String = detail.chars().take(240).collect();
            return Err(BridgeError::Http(format!(
                "mirror PUT {key} rejected with HTTP {status}: {snippet}"
            )));
        }

        Ok(MirrorUploadReceipt {
            blob_hex: key,
            bytes_uploaded: byte_len,
            public_url: cfg.public_blob_url(blob),
            skipped_existing: false,
        })
    }
}

fn effective_region(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() { "auto" } else { trimmed }
}

/// AWS SigV4 RFC 3986 path-segment percent-encoding (preserves `/` and unreserved `A-Za-z0-9-_.~`).
fn aws_uri_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

/// Builds `(full_url, host_header, canonical_uri)` for `PUT`/`HEAD` against `cfg`.
fn build_target_url(
    cfg: &MirrorUploadConfig,
    object_key: &str,
) -> Result<(String, String, String), BridgeError> {
    let parsed = reqwest::Url::parse(cfg.endpoint_url.trim())
        .map_err(|e| BridgeError::InvalidFormat(format!("invalid endpoint_url: {e}")))?;
    let host_str = parsed
        .host_str()
        .ok_or_else(|| BridgeError::InvalidFormat("endpoint_url missing host".to_string()))?;
    // AWS SigV4 requires the Host header to include non-default ports (critical for localhost/MinIO).
    let host_header = match parsed.port() {
        Some(p) => format!("{host_str}:{p}"),
        None => host_str.to_string(),
    };

    let base_path = parsed.path().trim_end_matches('/');
    let raw_uri = match cfg.mode {
        MirrorUploadMode::S3R2 => format!("{base_path}/{}/{object_key}", cfg.bucket.trim()),
        MirrorUploadMode::BlossomPut => format!("{base_path}/{object_key}"),
    };
    let normalized_uri = if raw_uri.starts_with('/') {
        raw_uri
    } else {
        format!("/{raw_uri}")
    };
    let canonical_uri = aws_uri_encode_path(&normalized_uri);

    let scheme = parsed.scheme();
    let full_url = format!("{scheme}://{host_header}{canonical_uri}");
    Ok((full_url, host_header, canonical_uri))
}

/// RFC 2104 HMAC-SHA256 implemented cleanly over `sha2::Sha256` (zero extra dependencies).
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut k_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        k_block[..32].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let outer_hash = outer.finalize();

    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_hash);
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes the AWS Signature Version 4 `Authorization` header for S3 / Cloudflare R2 requests.
///
/// Tricky SigV4 details enforced here:
/// - Canonical headers are strictly lowercase, sorted lexicographically (`host`,
///   `x-amz-content-sha256`, `x-amz-date`), and each terminated with `\n`.
/// - Derives the 4-step signing key: `AWS4<secret>` -> `date` -> `region` -> `s3` -> `aws4_request`.
#[allow(clippy::too_many_arguments)]
pub fn sign_aws_v4(
    method: &str,
    canonical_uri: &str,
    host: &str,
    payload_hash: &str,
    amz_date: &str,
    date_stamp: &str,
    region: &str,
    access_key_id: &str,
    secret_access_key: &str,
) -> String {
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_headers = format!(
        "host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
    );
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let canonical_request_hash = sha256_hex(canonical_request.as_bytes());
    let credential_scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign =
        format!("AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{canonical_request_hash}");

    let k_secret = format!("AWS4{secret_access_key}");
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    )
}

/// Formats a UTC `SystemTime` into AWS SigV4 `(YYYYMMDDTHHMMSSZ, YYYYMMDD)` strings without
/// external date/time dependencies (Howard Hinnant's proleptic Gregorian `civil_from_days`).
pub fn utc_amz_timestamps(time: SystemTime) -> (String, String) {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let (year, month, day) = civil_from_days(days);
    let date_stamp = format!("{year:04}{month:02}{day:02}");
    let amz_date = format!("{date_stamp}T{hour:02}{minute:02}{second:02}Z");
    (amz_date, date_stamp)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_sha256_matches_rfc4231_test_vectors() {
        // RFC 4231 Test Case 1
        let key1 = [0x0bu8; 20];
        let mac1 = hex_lower(&hmac_sha256(&key1, b"Hi There"));
        assert_eq!(
            mac1,
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );

        // RFC 4231 Test Case 2
        let mac2 = hex_lower(&hmac_sha256(b"Jefe", b"what do ya want for nothing?"));
        assert_eq!(
            mac2,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn utc_amz_timestamps_formats_known_dates_accurately() {
        assert_eq!(
            utc_amz_timestamps(UNIX_EPOCH),
            ("19700101T000000Z".to_string(), "19700101".to_string())
        );
        // 2015-08-30T12:36:00Z = 1440938160
        let t = UNIX_EPOCH + Duration::from_secs(1_440_938_160);
        assert_eq!(
            utc_amz_timestamps(t),
            ("20150830T123600Z".to_string(), "20150830".to_string())
        );
        // Leap day: 2024-02-29T23:59:59Z = 1709251199
        let leap = UNIX_EPOCH + Duration::from_secs(1_709_251_199);
        assert_eq!(
            utc_amz_timestamps(leap),
            ("20240229T235959Z".to_string(), "20240229".to_string())
        );
    }

    #[test]
    fn aws_sigv4_produces_expected_authorization_format() {
        let auth = sign_aws_v4(
            "PUT",
            "/my-bucket/abcdef0123",
            "account.r2.cloudflarestorage.com",
            "UNSIGNED-PAYLOAD",
            "20261202T010203Z",
            "20261202",
            "auto",
            "AKIAEXAMPLE",
            "SECRETEXAMPLE",
        );
        assert!(auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20261202/auto/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="
        ));
        let sig = auth.rsplit("Signature=").next().unwrap();
        assert_eq!(sig.len(), 64);
        assert!(sig.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

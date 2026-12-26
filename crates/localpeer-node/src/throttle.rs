//! Lock-light async token-bucket rate limiter for home-ISP upload bandwidth caps.
//!
//! Why this exists:
//! Creators and subscriber co-seeders running `localpeerd` or the desktop app on residential
//! fiber/cable links need a predictable ceiling on outbound P2P (`iroh-blobs`) and `--public-web`
//! HTTP media traffic so co-seeding never saturates their household uplink.
//!
//! Units:
//! Configured in **kilobits per second** (`kbps`), matching ISP plan specs (`1 Mbps = 1_000 kbps
//! = 125_000 bytes/sec`). Setting `0` disables throttling completely with a zero-lock fast path.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Minimum token burst (32 KiB) so individual 16 KiB Bao chunks don't stall needlessly while
/// sustained throughput still converges tightly to the configured cap.
const MIN_BURST_BYTES: f64 = 32_768.0;

/// Burst window in seconds (250 ms).
const BURST_WINDOW_SECS: f64 = 0.25;

/// Maximum slice size acquired per iteration in `acquire()` so raising or disabling the cap
/// mid-transfer takes effect promptly even for multi-megabyte HTTP response chunks.
const MAX_ACQUIRE_SLICE_BYTES: u64 = 65_536;

/// Converts kilobits per second (`kbps`) into bytes per second (`1 kbps = 125 B/s`).
#[inline]
pub const fn kbps_to_bytes_per_sec(kbps: u64) -> u64 {
    kbps.saturating_mul(125)
}

#[derive(Debug)]
struct BucketState {
    tokens: f64,
    last_refill: Instant,
}

#[derive(Debug)]
struct LimiterInner {
    max_upload_kbps: AtomicU64,
    bucket: Mutex<BucketState>,
}

/// Cloneable async token-bucket limiter shared across `BlobsProtocol` throttle intercepts
/// and optional `--public-web` outbound HTTP streaming.
#[derive(Clone, Debug)]
pub struct UploadBandwidthLimiter {
    inner: Arc<LimiterInner>,
}

impl UploadBandwidthLimiter {
    /// Creates a new limiter configured to `max_upload_kbps` (`0` = unlimited).
    pub fn new(max_upload_kbps: u64) -> Self {
        let initial_tokens = burst_bytes_for_kbps(max_upload_kbps);
        Self {
            inner: Arc::new(LimiterInner {
                max_upload_kbps: AtomicU64::new(max_upload_kbps),
                bucket: Mutex::new(BucketState {
                    tokens: initial_tokens,
                    last_refill: Instant::now(),
                }),
            }),
        }
    }

    /// Returns the active upload cap in kilobits per second (`0` = unlimited).
    #[inline]
    pub fn max_upload_kbps(&self) -> u64 {
        self.inner.max_upload_kbps.load(Ordering::Relaxed)
    }

    /// Returns the active upload cap in bytes per second (`0` = unlimited).
    #[inline]
    pub fn max_bytes_per_sec(&self) -> u64 {
        kbps_to_bytes_per_sec(self.max_upload_kbps())
    }

    /// Updates the upload cap at runtime and resets token debt immediately so raising or
    /// disabling a cap takes effect without waiting for prior sleep debt to drain.
    pub fn set_max_upload_kbps(&self, kbps: u64) {
        self.inner.max_upload_kbps.store(kbps, Ordering::Relaxed);
        if let Ok(mut guard) = self.inner.bucket.lock() {
            guard.tokens = burst_bytes_for_kbps(kbps);
            guard.last_refill = Instant::now();
        }
    }

    /// Reserves `bytes` from the token bucket without sleeping or holding the mutex across `.await`.
    ///
    /// Returns `Duration::ZERO` when unlimited or when burst tokens cover the request; otherwise
    /// returns how long the caller should sleep before releasing the bytes on the wire.
    pub fn reserve(&self, bytes: u64) -> Duration {
        let kbps = self.max_upload_kbps();
        if bytes == 0 || kbps == 0 {
            return Duration::ZERO;
        }
        let rate_bps = kbps_to_bytes_per_sec(kbps) as f64;
        if rate_bps <= 0.0 {
            return Duration::ZERO;
        }
        let burst = burst_bytes_for_kbps(kbps);
        let now = Instant::now();

        let Ok(mut guard) = self.inner.bucket.lock() else {
            return Duration::ZERO;
        };
        let elapsed = now
            .saturating_duration_since(guard.last_refill)
            .as_secs_f64();
        guard.last_refill = now;
        // Refill up to `burst` (never lose debt when `tokens < 0`, so concurrent callers space out evenly).
        guard.tokens = (guard.tokens + elapsed * rate_bps).min(burst);
        guard.tokens -= bytes as f64;

        if guard.tokens >= 0.0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64((-guard.tokens) / rate_bps)
        }
    }

    /// Asynchronously paces sending `bytes` across the configured upload cap.
    ///
    /// Splits large buffers into `<= 64 KiB` slices so dynamic cap updates take effect rapidly.
    pub async fn acquire(&self, bytes: u64) {
        if bytes == 0 || self.max_upload_kbps() == 0 {
            return;
        }
        let mut remaining = bytes;
        while remaining > 0 {
            if self.max_upload_kbps() == 0 {
                return;
            }
            let step = remaining.min(MAX_ACQUIRE_SLICE_BYTES);
            let wait = self.reserve(step);
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            remaining -= step;
        }
    }
}

#[inline]
fn burst_bytes_for_kbps(kbps: u64) -> f64 {
    if kbps == 0 {
        return 0.0;
    }
    let rate_bps = kbps_to_bytes_per_sec(kbps) as f64;
    (rate_bps * BURST_WINDOW_SECS).max(MIN_BURST_BYTES)
}

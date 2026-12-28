//! Headless 24/7 `localpeerd` CLI entrypoint (`SPEC.md` §5).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use localpeer_node::{NodeConfig, RelaySetting, ReplicaStore};
use localpeer_proto::{
    ChannelId, MediaKind, SponsorSlotManifest, SponsorTarget, format_handle, normalize_slug,
};
use localpeerd::{DaemonRpc, LocalDaemon, PublishRequest, load_or_create_identity};

/// LocalPeer headless 24/7 seedbox, edge-AI indexer, `irpc 1.0` server, and MCP daemon.
#[derive(Debug, Parser)]
#[command(name = "localpeerd", version, about)]
struct Cli {
    /// Data directory for vault blobs, SQLite replica store, and node identity.
    #[arg(long, default_value = ".localpeer")]
    vault: PathBuf,

    /// Channel slug used when formatting your Layer-1 `@slug#tag` handle.
    #[arg(long, default_value = "creator")]
    slug: String,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Generate (or load) an Ed25519 channel identity and print its deterministic `@slug#tag` handle.
    Init,
    /// Start the 24/7 P2P seedbox, loopback HTTP 206 streaming gateway, and wait for Ctrl-C.
    Start {
        /// Subscriber auto-pin storage budget in GiB (falls back to `LOCALPEER_PIN_BUDGET_GB`, default `10`).
        #[arg(long)]
        pin_budget_gb: Option<u64>,
        /// Optional home-ISP upload bandwidth cap in Mbps (`0` = unlimited; falls back to `LOCALPEER_MAX_UPLOAD_MBPS`).
        #[arg(long)]
        max_upload_mbps: Option<u64>,
        /// Loopback HTTP 206 gateway port (`0` selects an ephemeral port).
        #[arg(long, default_value_t = 0)]
        http_port: u16,
        /// Run strictly offline (no public relays or DHT).
        #[arg(long, default_value_t = false)]
        offline: bool,
        /// Privacy Mode (Hide Home IP): strip direct IPv4/IPv6 UDP transports (`clear_ip_transports`)
        /// and route all encrypted QUIC connections strictly through relays
        /// (also enabled when `LOCALPEER_RELAY_ONLY=true`).
        #[arg(long, default_value_t = false)]
        relay_only: bool,
        /// Optional custom self-hosted `iroh-relay` URL(s) (also reads comma-separated `LOCALPEER_RELAY_URLS`).
        #[arg(long = "relay-url")]
        relay_urls: Vec<String>,
        /// Optional read-only public web watch server bind address (e.g. `0.0.0.0:4780`) for
        /// instant browser/iPhone playback, OpenGraph preview cards, and `/rss.xml`
        /// (also reads `LOCALPEER_PUBLIC_WEB`).
        #[arg(long)]
        public_web: Option<std::net::SocketAddr>,
        /// Optional canonical public HTTPS base URL (e.g. `https://videos.mychannel.com`) used
        /// in OpenGraph `og:image` tags and `/rss.xml` when `--public-web` is enabled
        /// (also reads `LOCALPEER_PUBLIC_BASE_URL`).
        #[arg(long)]
        public_base_url: Option<String>,
        /// Optional creator `ChannelId`(s) to continuously mirror & auto-pin 24/7
        /// (also reads comma/whitespace-separated `LOCALPEER_MIRROR_CHANNELS` or `MIRROR_CHANNEL`).
        #[arg(long = "mirror")]
        mirror_channels: Vec<String>,
    },
    /// Hash, sign, and seed a local file into the vault.
    Publish {
        /// Path to the media or bundle file to publish.
        file: PathBuf,
        /// Creation title.
        #[arg(long)]
        title: String,
        /// Optional Markdown description.
        #[arg(long, default_value = "")]
        description: String,
        /// Media kind: video | clip | audio | article | bundle.
        #[arg(long, default_value = "video")]
        kind: String,
    },
    /// Subscribe to a creator `ChannelId` (64-char hex).
    Subscribe {
        /// Target channel ID in hex.
        channel_hex: String,
        /// Automatically pin and co-seed newest uploads within the configured disk budget (`true`/`false`).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        auto_pin: bool,
    },
    /// Post a signed, micro-PoW-stamped Markdown comment on a creation.
    Comment {
        /// Target creation reference (`<channel_hex>/<slug>`).
        target: String,
        /// Markdown comment body.
        #[arg(long)]
        body: String,
    },
    /// Manage hot-swappable `SponsorSlotManifest` campaigns.
    Sponsor {
        #[command(subcommand)]
        action: SponsorCommand,
    },
    /// Export your public channel catalog as a $0/month static website (GitHub Pages / Cloudflare Pages)
    /// with OpenGraph preview cards, Google-indexable transcripts, `sitemap.xml`, `rss.xml`, and `.well-known/localpeer.json`.
    ExportSite {
        /// Destination folder for the generated static website.
        #[arg(long, default_value = "static-site")]
        out: PathBuf,
        /// Optional canonical public HTTPS base URL (e.g. `https://ricafort.github.io/LocalPeer`).
        #[arg(long)]
        public_base_url: Option<String>,
        /// Optional max file size (MiB) for bundling small videos directly into `media/` (`0` = off).
        #[arg(long, default_value_t = 0)]
        bundle_media_max_mb: u64,
        /// Optional path to a creator-supplied `ads.txt` file for custom-domain static hosting.
        #[arg(long)]
        ads_txt_file: Option<PathBuf>,
        /// Optional path to a creator-supplied HTML banner snippet (e.g. EthicalAds / Carbon Ads)
        /// rendered ONLY on exported static pages.
        #[arg(long)]
        web_banner_file: Option<PathBuf>,
    },
    /// Sync all public videos, thumbnails, and captions in this vault to your own Cloudflare R2 /
    /// S3-compatible or Blossom HTTP mirror (using saved `mirror_upload.json` or CLI flags).
    MirrorSync {
        /// Upload protocol: `s3_r2` (default) or `blossom_put`.
        #[arg(long)]
        mode: Option<String>,
        /// Upload API endpoint base URL (e.g. `https://<account>.r2.cloudflarestorage.com`).
        #[arg(long)]
        endpoint_url: Option<String>,
        /// S3 / Cloudflare R2 bucket name.
        #[arg(long)]
        bucket: Option<String>,
        /// Signing region (`auto` for Cloudflare R2).
        #[arg(long)]
        region: Option<String>,
        /// Public read-only HTTPS base URL advertised in your signed ChannelProfile (`https://pub-...r2.dev`).
        #[arg(long)]
        public_base_url: Option<String>,
        /// S3/R2 Access Key ID (or set `LOCALPEER_MIRROR_ACCESS_KEY_ID` env var).
        #[arg(long)]
        access_key_id: Option<String>,
        /// S3/R2 Secret Access Key (or set `LOCALPEER_MIRROR_SECRET_ACCESS_KEY` env var).
        #[arg(long)]
        secret_access_key: Option<String>,
        /// Optional Authorization header for `blossom_put` mode (or `LOCALPEER_MIRROR_AUTH_HEADER`).
        #[arg(long)]
        auth_header: Option<String>,
    },
    /// Replace the primary video/audio file of an existing creation in-place while keeping its
    /// permanent slug, comments, likes, share URL, and sponsor targets 100% intact.
    ReplaceMedia {
        /// Existing creation slug (e.g. `my-video-ep-1`).
        slug: String,
        /// Path to the replacement media file (v2 master).
        file: PathBuf,
    },
    /// Announce an existing public creation to your Mastodon / Fediverse account (`POST /api/v1/statuses`).
    Announce {
        /// Existing creation slug to announce.
        slug: String,
        /// Mastodon / GoToSocial / Pleroma instance URL (e.g. `https://fosstodon.org`).
        #[arg(long)]
        instance: String,
        /// Personal access token (`write:statuses` scope) or `LOCALPEER_MASTODON_TOKEN` env var.
        #[arg(long)]
        token: Option<String>,
        /// Optional public channel base URL (e.g. `https://videos.mychannel.com`).
        #[arg(long)]
        public_base_url: Option<String>,
        /// Post visibility (`public`, `unlisted`, or `private`).
        #[arg(long, default_value = "public")]
        visibility: String,
    },
    /// Manage local Zero-Server Safety Suite (Family PIN Mode, Safe Mode, Mute/Refusal lists & Safety Labelers).
    Safety {
        #[command(subcommand)]
        action: SafetyCommand,
    },
    /// Zero-Server Encrypted Multi-Device Sync (`.lpsync` bundles, 60s ephemeral P2P pairing & revocable sub-keys).
    DeviceSync {
        #[command(subcommand)]
        action: DeviceSyncCommand,
    },
    /// Web-of-Trust Curated Links ("Signed Human Endorsements" — zero web crawling).
    Wot {
        #[command(subcommand)]
        action: WotCommand,
    },
    /// Compile a local folder of `.md`/`.txt`/`.jsonl` docs into a BLAKE3-verified offline `tantivy` Knowledge Pack and seed it via `iroh-blobs`.
    PackIndex {
        /// Source folder or `.jsonl`/`.md` file to compile offline (zero web scraping).
        #[arg(long)]
        source: PathBuf,
        /// Stable pack slug (e.g. `rust-docs-2026`).
        #[arg(long)]
        slug: String,
        /// Human-readable pack title.
        #[arg(long)]
        title: String,
        /// Short pack description.
        #[arg(long, default_value = "Offline community tantivy Knowledge Pack")]
        description: String,
        /// Optional base URL prefixed onto relative file paths (e.g. `https://docs.example.org`).
        #[arg(long)]
        base_url: Option<String>,
        /// Topic tags (repeatable).
        #[arg(long = "topic")]
        topics: Vec<String>,
        /// Open corpus license (e.g. `CC-BY-SA-4.0` or `MIT OR Apache-2.0`).
        #[arg(long, default_value = "MIT OR Apache-2.0")]
        license: String,
        /// Optional output path to write the signed `SearchPackManifest` JSON for sharing.
        #[arg(long)]
        manifest_out: Option<PathBuf>,
    },
    /// Verify and install a signed `SearchPackManifest` JSON (fetching its BLAKE3 shard over `iroh-blobs` if needed).
    PackInstall {
        /// Path to the signed `SearchPackManifest` JSON file.
        #[arg(long)]
        manifest: PathBuf,
        /// Optional peer ticket or 64-hex ChannelId seeding the BLAKE3 shard.
        #[arg(long)]
        peer: Option<String>,
    },
    /// Search all locally installed offline `tantivy` Knowledge Packs in < 10 ms.
    PackSearch {
        /// Full-text search query.
        query: String,
        /// Maximum hits per pack.
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Print Honest 3-Tier View Analytics (Direct P2P Streams, Outbound Seeded, Swarm Views, Web Plays & Engagement).
    Analytics,
    /// Control a remote 24/7 `localpeerd` seedbox over authenticated `irpc 1.0` (`LOCALPEER_RPC_ALPN`).
    Remote {
        /// Target seedbox 64-hex `ChannelId` or `EndpointAddr` JSON ticket.
        #[arg(long)]
        peer: String,
        /// Run strictly offline (no public relays or DHT; direct LAN / JSON ticket only).
        #[arg(long, default_value_t = false)]
        offline: bool,
        /// Emit raw JSON output instead of human-readable text.
        #[arg(long, default_value_t = false)]
        json: bool,
        #[command(subcommand)]
        action: RemoteCommand,
    },
    /// Inspect whether the vault's Ed25519 identity seed is stored in the OS keyring or `0600` `identity.key`.
    IdentityStatus,
    /// Migrate `<vault>/identity.key` into OS secure storage (Windows Credential Manager / macOS Keychain / Linux keyutils).
    ProtectKey,
    /// Export an OS-keyring-protected identity back to `<vault>/identity.key` (`0600`) for Docker/NAS portability.
    UnprotectKey,
    /// Run the Model Context Protocol (`stdio`) server.
    Mcp,
}

#[derive(Debug, Subcommand)]
enum RemoteCommand {
    /// Inspect remote seedbox identity, uptime, disk/auto-pin stats, upload cap, and views.
    Status,
    /// List creations hosted by the remote seedbox (own channel + mirrored subscriptions).
    Creations {
        /// Optional 64-hex `ChannelId` filter.
        #[arg(long)]
        channel: Option<String>,
        /// Maximum creations to return (`1..=500`).
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Update the remote seedbox's auto-pin storage budget and co-seeding toggle.
    SetBudget {
        /// Auto-pin disk budget in GiB.
        #[arg(long)]
        budget_gb: u64,
        /// Enable or disable automatic co-seeding (`true`/`false`).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        auto_pin: bool,
    },
    /// Set the remote seedbox's home-ISP upload bandwidth cap (`0` = unlimited).
    SetUploadLimit {
        /// Upload cap in Mbps (`1 Mbps = 1_000 kbps`; `0` = unlimited).
        #[arg(long)]
        mbps: Option<u64>,
        /// Upload cap in kbps (`0` = unlimited).
        #[arg(long)]
        kbps: Option<u64>,
    },
    /// Instruct the remote seedbox to subscribe, sync, and optionally auto-pin a channel.
    Mirror {
        /// Target creator 64-hex `ChannelId` or `EndpointAddr` JSON ticket.
        #[arg(long)]
        channel: String,
        /// Auto-pin the creator's media blobs (`true`/`false`).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        auto_pin: bool,
    },
    /// Stop mirroring a channel on the remote seedbox.
    Unmirror {
        /// 64-hex `ChannelId` to stop mirroring.
        #[arg(long)]
        channel: String,
    },
    /// List verified peer-to-peer `DisputeNotice` entries received by the remote seedbox.
    Disputes,
}

#[derive(Debug, Subcommand)]
enum WotCommand {
    /// Sign and publish a curated link endorsement (`https://` or `http://`).
    Endorse {
        #[arg(long)]
        url: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        snippet: String,
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// Soft-retract an endorsed link by its 64-hex `link_id`.
    Retract {
        #[arg(long)]
        link_id: String,
    },
    /// Search Web-of-Trust curated links using local `tantivy` BM25 * trust weight.
    Search {
        query: String,
        #[arg(long)]
        include_unverified: bool,
    },
    /// List all locally stored curated link endorsements.
    List,
}

#[derive(Debug, Subcommand)]
enum DeviceSyncCommand {
    /// Export an XChaCha20-Poly1305 encrypted `.lpsync` library bundle (never exports root LP1 key).
    Export {
        /// Passphrase protecting the encrypted `.lpsync` file (min 4 chars; prefers `LOCALPEER_SYNC_PASSPHRASE` env var to avoid process-list exposure).
        #[arg(long)]
        passphrase: Option<String>,
        /// Destination file path (e.g. `my-library.lpsync`).
        #[arg(long)]
        out: PathBuf,
    },
    /// Decrypt and idempotently merge an `.lpsync` library bundle into this vault.
    Import {
        /// Passphrase used when exporting the `.lpsync` file (or set `LOCALPEER_SYNC_PASSPHRASE`).
        #[arg(long)]
        passphrase: Option<String>,
        /// Source `.lpsync` file path.
        #[arg(long)]
        file: PathBuf,
    },
    /// Stage a 60-second ephemeral P2P pairing code (`LPPAIR1-...`) and 4-digit visual SAS code.
    PairStart {
        /// Friendly name for the joining device (e.g. `"Laptop"`).
        #[arg(long, default_value = "Paired Device")]
        device_name: String,
        /// Role for the joining device (`viewer` or `seedbox`).
        #[arg(long, default_value = "viewer")]
        role: String,
    },
    /// Redeem a 60-second `LPPAIR1-...` pairing code directly over `iroh 1.5` QUIC.
    PairJoin {
        /// `LPPAIR1-...` ephemeral pairing token from the host device.
        #[arg(long)]
        code: String,
        /// Optional 4-digit visual verification code displayed on the host screen.
        #[arg(long)]
        sas: Option<String>,
    },
    /// List authorized and revoked secondary device sub-keys.
    Devices,
    /// Authorize a revocable secondary device sub-key (`64-hex ChannelId`).
    Authorize {
        /// Secondary device's 64-hex public key.
        #[arg(long)]
        device_key: String,
        /// Friendly device name.
        #[arg(long, default_value = "Secondary Device")]
        name: String,
        /// Permission role (`viewer` or `seedbox`).
        #[arg(long, default_value = "viewer")]
        role: String,
        /// Validity window in days (default: 365).
        #[arg(long, default_value_t = 365)]
        days: u64,
    },
    /// Permanently revoke a lost or retired secondary device sub-key (`seq + 1, revoked = true`).
    Revoke {
        /// Secondary device's 64-hex public key to revoke.
        #[arg(long)]
        device_key: String,
    },
}

#[derive(Debug, Subcommand)]
enum SafetyCommand {
    /// Print current local safety policy (Safe Mode, Family PIN Mode, muted channels, refused blobs, labelers).
    Status,
    /// Enable or disable default Safe Mode (blurs NSFW/scam items from unsubscribed channels).
    SetSafeMode {
        /// Whether Safe Mode is enabled (`true` or `false`).
        #[arg(long, action = clap::ArgAction::Set)]
        enabled: bool,
    },
    /// Enable Family / Kids PIN Mode (allowlist-only viewing, hides comments & disables global search).
    EnableFamilyMode {
        /// Parental PIN (4..16 characters; prefers `LOCALPEER_FAMILY_PIN` env var; stored only as salted 65,536-round BLAKE3 hash).
        #[arg(long)]
        pin: Option<String>,
        /// Allowed 64-hex ChannelIds (repeatable).
        #[arg(long = "allow")]
        allow: Vec<String>,
        /// Keep comments hidden while Family Mode is active (`true`/`false`, default: true).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        hide_comments: bool,
        /// Disable global internet DHT search while Family Mode is active (`true`/`false`, default: true).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        disable_global_search: bool,
    },
    /// Unlock and disable Family / Kids Mode by verifying the configured PIN.
    DisableFamilyMode {
        /// Parental PIN to verify (or set `LOCALPEER_FAMILY_PIN` env var).
        #[arg(long)]
        pin: Option<String>,
    },
    /// Locally mute a 64-hex ChannelId on this device only (never bans globally).
    MuteChannel {
        /// 64-hex ChannelId to mute locally.
        channel_id: String,
    },
    /// Remove a 64-hex ChannelId from this device's local mute list.
    UnmuteChannel {
        /// 64-hex ChannelId to unmute locally.
        channel_id: String,
    },
    /// Locally refuse a 64-hex BLAKE3 blob hash (blocks playback AND auto-pin co-seeding).
    RefuseBlob {
        /// 64-hex BLAKE3 blob hash to refuse on this device.
        blob_hash: String,
    },
    /// Refuse a blob/channel/pHash locally, physically purge cached bytes from disk (`FsStore` +
    /// SQLite), and print a zero-custody cryptographic metadata receipt + official hotline URLs.
    BlockAndReport {
        /// 64-hex BLAKE3 blob hash to refuse and purge from this device.
        #[arg(long)]
        blob_hash: String,
        /// Optional 64-hex ChannelId to mute locally and include in the receipt.
        #[arg(long)]
        channel_id: Option<String>,
        /// Optional 32-hex perceptual hash(es) (`pHash` / `frame_phashes`) to refuse locally.
        #[arg(long = "phash")]
        phashes: Vec<String>,
        /// Short local reason note recorded in the forensic metadata receipt.
        #[arg(long, default_value = "Suspected illegal content blocked and purged locally")]
        reason: String,
    },
    /// Run the 100% offline multi-frame visual NSFW / bait-and-switch scanner (`VULN-7`) on a local file.
    ScanVisual {
        /// Path to local video or image file to inspect offline.
        file: PathBuf,
        /// Optional known media duration in milliseconds (improves 8-frame timeline spacing).
        #[arg(long)]
        duration_ms: Option<u64>,
        /// Maximum timeline keyframes to sample (`1..=8`).
        #[arg(long, default_value_t = 8)]
        max_frames: usize,
    },
    /// Sign a composable Ed25519 `SafetyLabelList` JSON pack using this node's identity.
    SignLabelList {
        /// Human-readable pack name (e.g. `"Community Safe Pack"`).
        #[arg(long)]
        name: String,
        /// Short policy description.
        #[arg(long, default_value = "Community-signed advisory safety label pack")]
        description: String,
        /// Optional target 64-hex ChannelId.
        #[arg(long)]
        target_channel: Option<String>,
        /// Optional target 64-hex BLAKE3 blob hash.
        #[arg(long)]
        target_blob: Option<String>,
        /// Hash targets using irreversible BadBits double-hashing (`OpaqueChannel` / `OpaqueBlob`)
        /// so illegal-content refusal lists can never be scraped as a content directory.
        #[arg(long, default_value_t = false)]
        opaque: bool,
        /// Label kind: `nsfw`, `scam`, `impersonator`, `spam`, or `refused`.
        #[arg(long, default_value = "nsfw")]
        kind: String,
        /// Human-readable reason note.
        #[arg(long, default_value = "Labeled by community steward")]
        reason: String,
        /// Output file path for the signed JSON envelope.
        #[arg(long)]
        out: PathBuf,
    },
    /// Verify and subscribe to an Ed25519-signed `SafetyLabelList` JSON pack locally.
    ImportLabelList {
        /// Path to the signed `SafetyLabelList` JSON file.
        #[arg(long)]
        file: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum SponsorCommand {
    /// Sign and publish a dynamic sponsor slot manifest across all or selected creations.
    Set {
        /// Campaign identifier.
        #[arg(long, default_value = "default-campaign")]
        campaign_id: String,
        /// Sponsor brand name.
        #[arg(long, default_value = "Sponsor")]
        sponsor_name: String,
        /// Target `"all"` or comma-separated creation slugs.
        #[arg(long, default_value = "all")]
        target: String,
        /// Call-to-action card headline.
        #[arg(long)]
        cta_title: String,
        /// Call-to-action destination URL.
        #[arg(long)]
        cta_url: String,
        /// Optional promo code.
        #[arg(long)]
        promo_code: Option<String>,
        /// Campaign expiry as Unix timestamp (seconds).
        #[arg(long)]
        expires: u64,
    },
}

fn main() {
    // Run the multi-command CLI state machine on a Tokio worker thread with an 8 MiB stack
    // so Windows debug builds never overflow the default 1 MiB main-thread stack.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .expect("build tokio runtime");
    let handle = rt.spawn(async move { run().await.map_err(|e| e.to_string()) });
    match rt.block_on(handle) {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            eprintln!("localpeerd error: {err}");
            std::process::exit(1);
        }
        Err(join_err) => {
            eprintln!("localpeerd runtime panic: {join_err}");
            std::process::exit(1);
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let slug = normalize_slug(&cli.slug)?;

    match cli.command {
        Command::Init => {
            let id = load_or_create_identity(&cli.vault)?;
            let handle = format_handle(&slug, &id.channel_id())?;
            println!("Vault:      {}", cli.vault.display());
            println!("ChannelId:  {}", id.channel_id());
            println!("Handle:     {handle}");
        }
        Command::Start {
            pin_budget_gb,
            max_upload_mbps,
            http_port,
            offline,
            relay_only,
            mut relay_urls,
            public_web,
            public_base_url,
            mut mirror_channels,
        } => {
            // Why resolve env fallbacks explicitly instead of via `clap(env = ...)`:
            // Home-server App Stores (Umbrel 2.0, CasaOS/ZimaOS, Portainer) frequently pass
            // optional environment fields as empty strings `""`. Handling them here ensures an
            // empty optional env var never crashes container boot while keeping CLI flags highest priority.
            let effective_pin_budget_gb = pin_budget_gb
                .or_else(|| {
                    std::env::var("LOCALPEER_PIN_BUDGET_GB")
                        .ok()
                        .and_then(|v| v.trim().parse::<u64>().ok())
                        .filter(|&n| n > 0)
                })
                .unwrap_or(10);
            let explicit_max_upload_mbps = max_upload_mbps.or_else(|| {
                std::env::var("LOCALPEER_MAX_UPLOAD_MBPS")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .and_then(|v| v.parse::<u64>().ok())
            });
            let effective_relay_only = relay_only
                || std::env::var("LOCALPEER_RELAY_ONLY")
                    .ok()
                    .map(|v| {
                        matches!(
                            v.trim().to_ascii_lowercase().as_str(),
                            "1" | "true" | "yes" | "on"
                        )
                    })
                    .unwrap_or(false);
            if relay_urls.is_empty()
                && let Ok(raw) = std::env::var("LOCALPEER_RELAY_URLS")
            {
                for entry in raw.split([',', ';', ' ', '\n', '\r']) {
                    let trimmed = entry.trim();
                    if !trimmed.is_empty() {
                        relay_urls.push(trimmed.to_string());
                    }
                }
            }
            let effective_public_web = match public_web {
                Some(addr) => Some(addr),
                None => std::env::var("LOCALPEER_PUBLIC_WEB")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .map(|v| {
                        v.parse::<std::net::SocketAddr>()
                            .map_err(|e| format!("invalid LOCALPEER_PUBLIC_WEB `{v}`: {e}"))
                    })
                    .transpose()?,
            };
            let effective_public_base_url = public_base_url.or_else(|| {
                std::env::var("LOCALPEER_PUBLIC_BASE_URL")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            });
            for env_key in ["LOCALPEER_MIRROR_CHANNELS", "MIRROR_CHANNEL"] {
                if let Ok(raw) = std::env::var(env_key) {
                    for entry in raw.split([',', ';', ' ', '\n', '\r']) {
                        let trimmed = entry.trim();
                        if !trimmed.is_empty() && !mirror_channels.iter().any(|x| x == trimmed) {
                            mirror_channels.push(trimmed.to_string());
                        }
                    }
                }
            }

            let relay = if offline {
                RelaySetting::Disabled
            } else if !relay_urls.is_empty() {
                RelaySetting::Custom(relay_urls)
            } else {
                RelaySetting::Default
            };
            let cfg = NodeConfig {
                data_dir: cli.vault,
                auto_pin_budget_bytes: effective_pin_budget_gb * 1024 * 1024 * 1024,
                max_upload_kbps: explicit_max_upload_mbps
                    .unwrap_or(0)
                    .saturating_mul(1_000),
                http_gateway_port: http_port,
                relay,
                relay_only: effective_relay_only,
                enable_mdns: !offline && !effective_relay_only,
                enable_mainline_dht: !offline,
                bootstrap_peers: mirror_channels.clone(),
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            // Explicit `--max-upload-mbps 0` / `LOCALPEER_MAX_UPLOAD_MBPS=0` clears any persisted cap.
            if explicit_max_upload_mbps == Some(0) {
                daemon.node().set_max_upload_kbps(0)?;
            }
            let status = daemon.status().await?;
            let active_kbps = daemon.node().max_upload_kbps();
            let upload_cap_label = if active_kbps == 0 {
                "Unlimited".to_string()
            } else {
                format!("{} Mbps ({active_kbps} kbps)", active_kbps / 1_000)
            };
            println!("localpeerd online");
            println!("  Handle:      {}", status.handle);
            println!("  ChannelId:   {}", status.channel_id);
            println!("  Pin Budget:  {} GiB", effective_pin_budget_gb);
            println!("  Upload Cap:  {upload_cap_label}");
            println!("  RPC ALPN:    localpeer/rpc/1 (irpc 1.0, DeviceSubKeyGrant auth)");
            println!("  HTTP 206:    {}/blob/<hash>", status.http_gateway_url);
            println!("  OBS Alerts:  {}/obs-alerts", status.http_gateway_url);
            // Print direct QUIC EndpointAddr ticket in offline mode (or when explicitly requested)
            // so headless E2E tests and LAN seedbox setups can connect without mDNS/DHT.
            if (offline || std::env::var("LOCALPEER_PRINT_TICKET").is_ok_and(|v| v.trim() == "1"))
                && let Ok(ticket) = serde_json::to_string(&daemon.node().endpoint_addr())
            {
                println!("  Peer Ticket: {ticket}");
            }
            if effective_relay_only {
                println!("  Privacy:     Relay-Only (direct IP transports cleared)");
            }

            let public_web_handle = if let Some(bind_addr) = effective_public_web {
                let (bound, handle) = localpeerd::public_web::serve_public_web(
                    daemon.node(),
                    bind_addr,
                    effective_public_base_url,
                )
                .await?;
                println!(
                    "  Public Web:  http://{bound}/ (watch: /watch/<slug>, RSS: /rss.xml, health: /health)"
                );
                Some(handle)
            } else {
                None
            };

            // Auto-pin any configured `--mirror <channel_id>` targets immediately and refresh
            // every 60s so newly published creator uploads stay co-seeded 24/7.
            let mut mirror_targets = Vec::new();
            for raw in &mirror_channels {
                match localpeer_node::node::parse_peer_target(raw) {
                    Ok((ch, addr)) => {
                        println!("  Mirroring:   {ch} (auto-pin enabled)");
                        mirror_targets.push((ch, addr));
                    }
                    Err(err) => {
                        eprintln!("  Warning: ignoring invalid --mirror target `{raw}`: {err}");
                    }
                }
            }
            if !mirror_targets.is_empty() {
                for (ch, addr) in &mirror_targets {
                    let _ = daemon.node().subscribe_and_sync(*ch, addr.clone(), true).await;
                }
            }

            println!("Press Ctrl+C (or send SIGTERM) to shut down cleanly.");
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
            ticker.tick().await;
            let shutdown_sig = wait_for_shutdown_signal();
            tokio::pin!(shutdown_sig);
            loop {
                tokio::select! {
                    _ = &mut shutdown_sig => break,
                    _ = ticker.tick(), if !mirror_targets.is_empty() => {
                        for (ch, addr) in &mirror_targets {
                            let _ = daemon.node().subscribe_and_sync(*ch, addr.clone(), true).await;
                        }
                    }
                }
            }
            if let Some(handle) = public_web_handle {
                handle.abort();
            }
            daemon.shutdown().await?;
        }
        Command::Publish {
            file,
            title,
            description,
            kind,
        } => {
            let media_kind = match kind.to_ascii_lowercase().as_str() {
                "video" => MediaKind::Video,
                "clip" => MediaKind::ShortClip,
                "audio" => MediaKind::Audio,
                "article" => MediaKind::Article,
                "bundle" => MediaKind::AssetBundle,
                other => return Err(format!("unsupported media kind: {other}").into()),
            };
            let cfg = NodeConfig {
                data_dir: cli.vault,
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            let env = daemon
                .publish(PublishRequest {
                    file_path: file,
                    title,
                    description_md: description,
                    kind: media_kind,
                    slug: None,
                })
                .await?;
            let blob = env
                .payload
                .renditions
                .first()
                .map(|r| r.blob.to_hex())
                .unwrap_or_else(|| "<none>".to_string());
            println!("Published creation:");
            println!("  Slug: {}", env.payload.slug);
            println!("  Blob: {blob}");
            daemon.shutdown().await?;
        }
        Command::Subscribe {
            channel_hex,
            auto_pin,
        } => {
            let channel = ChannelId::from_hex(&channel_hex)?;
            let cfg = NodeConfig {
                data_dir: cli.vault,
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            daemon.subscribe(channel, auto_pin).await?;
            println!("Subscribed to {channel} (auto_pin={auto_pin})");
            daemon.shutdown().await?;
        }
        Command::Comment { target, body } => {
            let (chan_hex, creation_slug) = target
                .split_once('/')
                .ok_or("target must be '<channel_hex>/<slug>'")?;
            let channel = ChannelId::from_hex(chan_hex)?;
            let cfg = NodeConfig {
                data_dir: cli.vault,
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            let env = daemon
                .post_comment(channel, creation_slug.to_string(), body)
                .await?;
            println!("Signed & stored comment {}", env.payload.comment_id);
            daemon.shutdown().await?;
        }
        Command::Sponsor { action } => match action {
            SponsorCommand::Set {
                campaign_id,
                sponsor_name,
                target,
                cta_title,
                cta_url,
                promo_code,
                expires,
            } => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
                let target_spec = if target.eq_ignore_ascii_case("all") {
                    SponsorTarget::AllCatalog
                } else {
                    SponsorTarget::Slugs(
                        target
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect(),
                    )
                };
                let cfg = NodeConfig {
                    data_dir: cli.vault,
                    relay: RelaySetting::Disabled,
                    enable_mdns: false,
                    enable_mainline_dht: false,
                    ..NodeConfig::default()
                };
                let daemon = LocalDaemon::start(slug, cfg).await?;
                let env = daemon
                    .set_sponsor_slot(SponsorSlotManifest {
                        campaign_id,
                        target: target_spec,
                        sponsor_name,
                        clip_blob: None,
                        insert_at_chapter_index: None,
                        insert_at_ms: None,
                        cta_title,
                        cta_url,
                        promo_code,
                        active_from: now,
                        expires_at: expires,
                        seq: now,
                    })
                    .await?;
                println!(
                    "Published SponsorSlotManifest '{}' (expires_at={})",
                    env.payload.campaign_id, env.payload.expires_at
                );
                daemon.shutdown().await?;
            }
        },
        Command::ExportSite {
            out,
            public_base_url,
            bundle_media_max_mb,
            ads_txt_file,
            web_banner_file,
        } => {
            let ads_txt = match ads_txt_file {
                Some(p) => Some(std::fs::read_to_string(p)?),
                None => None,
            };
            let web_banner_html = match web_banner_file {
                Some(p) => Some(std::fs::read_to_string(p)?),
                None => None,
            };
            let cfg = NodeConfig {
                data_dir: cli.vault,
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            let report = localpeerd::static_export::export_static_channel_site(
                daemon.node(),
                localpeerd::static_export::StaticSiteExportOptions {
                    output_dir: out,
                    public_base_url,
                    bundle_media_max_mb,
                    ads_txt,
                    web_banner_html,
                },
            )
            .await?;
            println!("Exported static channel website to {}", report.output_dir);
            println!(
                "  Pages: {} | Thumbs: {} | Captions: {} | Bundled Media: {} | Total Files: {}",
                report.pages_written,
                report.thumbs_written,
                report.captions_written,
                report.media_bundled,
                report.files.len()
            );
            daemon.shutdown().await?;
        }
        Command::MirrorSync {
            mode,
            endpoint_url,
            bucket,
            region,
            public_base_url,
            access_key_id,
            secret_access_key,
            auth_header,
        } => {
            let mut mirror_cfg = localpeerd::mirror_sync::load_mirror_upload_config(&cli.vault);
            if let Some(m) = mode {
                mirror_cfg.mode = if m.eq_ignore_ascii_case("blossom_put") {
                    localpeer_bridge::MirrorUploadMode::BlossomPut
                } else {
                    localpeer_bridge::MirrorUploadMode::S3R2
                };
            }
            if let Some(v) = endpoint_url {
                mirror_cfg.endpoint_url = v;
            }
            if let Some(v) = bucket {
                mirror_cfg.bucket = v;
            }
            if let Some(v) = region {
                mirror_cfg.region = v;
            }
            if let Some(v) = public_base_url {
                mirror_cfg.public_base_url = v;
            }
            if let Some(v) = access_key_id
                .or_else(|| std::env::var("LOCALPEER_MIRROR_ACCESS_KEY_ID").ok())
            {
                mirror_cfg.access_key_id = v;
            }
            if let Some(v) = secret_access_key
                .or_else(|| std::env::var("LOCALPEER_MIRROR_SECRET_ACCESS_KEY").ok())
            {
                mirror_cfg.secret_access_key = v;
            }
            if let Some(v) = auth_header
                .or_else(|| std::env::var("LOCALPEER_MIRROR_AUTH_HEADER").ok())
            {
                mirror_cfg.auth_header = v;
            }

            let cfg = NodeConfig {
                data_dir: cli.vault,
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            let report = localpeerd::mirror_sync::mirror_all_public_creations(
                daemon.node(),
                &mirror_cfg,
            )
            .await?;
            println!(
                "Mirror sync complete: uploaded={} skipped={} failed={} bytes_uploaded={}",
                report.uploaded, report.skipped, report.failed, report.bytes_uploaded
            );
            if let Some(pub_url) = report.public_base_url {
                println!("  Public mirror URL advertised: {pub_url}");
            }
            for err in &report.errors {
                eprintln!("  Error: {err}");
            }
            daemon.shutdown().await?;
        }
        Command::ReplaceMedia {
            slug: creation_slug,
            file,
        } => {
            let cfg = NodeConfig {
                data_dir: cli.vault,
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            let env = daemon
                .node()
                .replace_creation_media(&creation_slug, &file, None, None)
                .await?;
            let (new_blob, new_bytes) = env
                .payload
                .renditions
                .first()
                .map(|r| (r.blob.to_hex(), r.byte_len))
                .unwrap_or_else(|| ("<none>".to_string(), 0));
            println!(
                "Replaced media in-place for '{}' -> new BLAKE3 {} ({} bytes, updated_at={})",
                env.payload.slug, new_blob, new_bytes, env.payload.updated_at,
            );
            daemon.shutdown().await?;
        }
        Command::Announce {
            slug: creation_slug,
            instance,
            token,
            public_base_url,
            visibility,
        } => {
            let tok = token
                .or_else(|| std::env::var("LOCALPEER_MASTODON_TOKEN").ok())
                .unwrap_or_default();
            let cfg = NodeConfig {
                data_dir: cli.vault,
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            let ch = daemon.node().channel_id();
            let env = daemon
                .node()
                .store()
                .get_creation(&ch, &creation_slug)?
                .ok_or_else(|| {
                    localpeer_node::NodeError::NotFound(format!(
                        "creation '{creation_slug}' not found"
                    ))
                })?;
            // Guard privacy boundary: never accidentally announce encrypted members-only releases
            // onto a public Mastodon / Fediverse timeline.
            if env.payload.member_tier_key_id.is_some() {
                let _ = daemon.shutdown().await;
                return Err(format!(
                    "refused to announce members-only creation '{}' to public Fediverse",
                    env.payload.slug
                )
                .into());
            }
            let watch_url = if let Some(base) = public_base_url {
                format!("{}/watch/{}", base.trim().trim_end_matches('/'), env.payload.slug)
            } else {
                let blob_hex = env
                    .payload
                    .renditions
                    .first()
                    .map(|r| r.blob.to_hex())
                    .unwrap_or_default();
                format!(
                    "https://ricafort.github.io/LocalPeer/#watch/{}/{blob_hex}",
                    ch.to_hex()
                )
            };
            let status_text = localpeer_bridge::build_announcement_text(
                &env.payload.title,
                &watch_url,
                &env.payload.tags,
            );
            let ann_cfg = localpeer_bridge::SocialAnnounceConfig {
                mastodon_instance_url: instance,
                mastodon_access_token: tok,
                visibility,
                public_base_url: String::new(),
                auto_announce_on_publish: false,
            };
            let receipt = localpeer_bridge::MastodonAnnouncer::new()
                .post_status(&ann_cfg, &status_text)
                .await
                .map_err(|e| localpeer_node::NodeError::Transport(e.to_string()))?;
            println!(
                "Announced '{}' on {} (id={}, url={})",
                env.payload.title,
                receipt.platform,
                receipt.status_id,
                receipt.status_url.as_deref().unwrap_or("-")
            );
            daemon.shutdown().await?;
        }
        Command::Safety { action } => {
            let mut policy = localpeer_node::LocalSafetyPolicy::load_from_dir(&cli.vault);
            match action {
                SafetyCommand::Status => {
                    println!("Safe Mode Default:     {}", policy.safe_mode_default);
                    println!("Web-of-Trust Ranking:  {}", policy.wot_ranking_enabled);
                    println!("Family PIN Mode:       {}", policy.family_mode_enabled);
                    println!("Family Allowlist:      {} channel(s)", policy.family_allowlist.len());
                    println!("Muted Channels:        {}", policy.muted_channels.len());
                    println!("Refused BLAKE3 Blobs:  {}", policy.refused_blobs.len());
                    println!("Subscribed Labelers:   {}", policy.subscribed_labelers.len());
                    for env in &policy.subscribed_labelers {
                        println!(
                            "  - {} ({} entries, signed by {})",
                            env.payload.list_name,
                            env.payload.entries.len(),
                            env.author.to_hex()
                        );
                    }
                }
                SafetyCommand::SetSafeMode { enabled } => {
                    policy.safe_mode_default = enabled;
                    policy.save_to_dir(&cli.vault)?;
                    println!("Safe Mode default set to {enabled}");
                }
                SafetyCommand::EnableFamilyMode {
                    pin,
                    allow,
                    hide_comments,
                    disable_global_search,
                } => {
                    let effective_pin = pin
                        .or_else(|| std::env::var("LOCALPEER_FAMILY_PIN").ok())
                        .filter(|s| !s.is_empty())
                        .ok_or("missing --pin (or set LOCALPEER_FAMILY_PIN env var)")?;
                    policy.enable_family_mode(
                        &effective_pin,
                        allow,
                        hide_comments,
                        disable_global_search,
                    )?;
                    policy.save_to_dir(&cli.vault)?;
                    println!(
                        "Family PIN Mode ENABLED ({} allowlisted channel(s), hide_comments={}, disable_global_search={})",
                        policy.family_allowlist.len(),
                        policy.family_hide_comments,
                        policy.family_disable_global_search
                    );
                }
                SafetyCommand::DisableFamilyMode { pin } => {
                    let effective_pin = pin
                        .or_else(|| std::env::var("LOCALPEER_FAMILY_PIN").ok())
                        .filter(|s| !s.is_empty())
                        .ok_or("missing --pin (or set LOCALPEER_FAMILY_PIN env var)")?;
                    policy.disable_family_mode(&effective_pin)?;
                    policy.save_to_dir(&cli.vault)?;
                    println!("Family PIN Mode DISABLED.");
                }
                SafetyCommand::MuteChannel { channel_id } => {
                    let parsed = localpeer_proto::ChannelId::from_hex(channel_id.trim())?;
                    let hex = parsed.to_hex();
                    if !policy.muted_channels.contains(&hex) {
                        policy.muted_channels.push(hex.clone());
                    }
                    policy.save_to_dir(&cli.vault)?;
                    println!("Muted channel {hex} locally.");
                }
                SafetyCommand::UnmuteChannel { channel_id } => {
                    let needle = channel_id.trim().to_ascii_lowercase();
                    policy.muted_channels.retain(|c| c != &needle);
                    policy.save_to_dir(&cli.vault)?;
                    println!("Unmuted channel {needle} locally.");
                }
                SafetyCommand::RefuseBlob { blob_hash } => {
                    let parsed = localpeer_proto::BlobHash::from_hex(blob_hash.trim())?;
                    let hex = parsed.to_hex();
                    let opaque_hex = localpeer_proto::opaque_deny_hash_blob(&parsed).to_hex();
                    if !policy.refused_blobs.contains(&hex) {
                        policy.refused_blobs.push(hex.clone());
                    }
                    if !policy.refused_opaque_blobs.contains(&opaque_hex) {
                        policy.refused_opaque_blobs.push(opaque_hex);
                    }
                    policy.save_to_dir(&cli.vault)?;
                    println!("Refused BLAKE3 blob {hex} locally (blocked from playback & co-seeding).");
                }
                SafetyCommand::ScanVisual {
                    file,
                    duration_ms,
                    max_frames,
                } => {
                    let dummy_hash = localpeer_proto::BlobHash::of_bytes(
                        file.to_string_lossy().as_bytes(),
                    );
                    let (report, labels) = localpeer_ai::scan_media_file_visual_nsfw(
                        dummy_hash,
                        &file,
                        duration_ms,
                        max_frames,
                    )
                    .await?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "file": file.to_string_lossy(),
                            "report": report,
                            "advisory_labels": labels,
                            "recommended_tag": if report.flagged { Some("#nsfw") } else { None },
                        }))?
                    );
                }
                SafetyCommand::BlockAndReport {
                    blob_hash,
                    channel_id,
                    phashes,
                    reason,
                } => {
                    let parsed_blob = localpeer_proto::BlobHash::from_hex(blob_hash.trim())?;
                    let blob_hex = parsed_blob.to_hex();
                    let opaque_blob = localpeer_proto::opaque_deny_hash_blob(&parsed_blob).to_hex();
                    if !policy.refused_blobs.contains(&blob_hex) {
                        policy.refused_blobs.push(blob_hex.clone());
                    }
                    if !policy.refused_opaque_blobs.contains(&opaque_blob) {
                        policy.refused_opaque_blobs.push(opaque_blob.clone());
                    }

                    let mut parsed_ch_hex = None;
                    let mut opaque_ch_hex = None;
                    if let Some(raw_ch) = channel_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        let ch = localpeer_proto::ChannelId::from_hex(raw_ch)?;
                        let ch_hex = ch.to_hex();
                        if !policy.muted_channels.contains(&ch_hex) {
                            policy.muted_channels.push(ch_hex.clone());
                        }
                        opaque_ch_hex = Some(localpeer_proto::opaque_deny_hash_channel(&ch).to_hex());
                        parsed_ch_hex = Some(ch_hex);
                    }

                    let mut clean_phashes = Vec::new();
                    for raw_p in phashes {
                        let p = localpeer_proto::PerceptualHash::from_hex(raw_p.trim())?;
                        let p_hex = p.to_hex();
                        if !policy.refused_phashes.contains(&p_hex) {
                            policy.refused_phashes.push(p_hex.clone());
                        }
                        clean_phashes.push(p_hex);
                    }
                    policy.save_to_dir(&cli.vault)?;

                    let offline_cfg = NodeConfig {
                        data_dir: cli.vault.clone(),
                        relay: RelaySetting::Disabled,
                        enable_mdns: false,
                        enable_mainline_dht: false,
                        ..NodeConfig::default()
                    };
                    let daemon = LocalDaemon::start(slug.clone(), offline_cfg).await?;
                    let (disk_purged, _) = daemon.node().purge_refused_blob(parsed_blob).await?;
                    daemon.shutdown().await?;

                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let receipt = localpeer_proto::ZeroCustodyEvidenceReceipt {
                        schema: "localpeer/zero-custody-safety-evidence/v1".to_string(),
                        zero_media_bytes_policy:
                            "ZERO media bytes or thumbnails included. Submit hashes directly to statutory authorities; never send prohibited files to developers.".to_string(),
                        reported_at_unix: now,
                        blob_hash_blake3: blob_hex,
                        opaque_badbits_hash: opaque_blob,
                        channel_id_ed25519: parsed_ch_hex,
                        opaque_channel_hash: opaque_ch_hex,
                        slug: None,
                        provenance_phash: clean_phashes.first().cloned(),
                        frame_phashes: clean_phashes,
                        reason,
                        local_disk_purged: disk_purged,
                        official_hotlines: localpeer_proto::official_illegal_content_hotlines(),
                    };
                    println!("{}", serde_json::to_string_pretty(&receipt)?);
                }
                SafetyCommand::SignLabelList {
                    name,
                    description,
                    target_channel,
                    target_blob,
                    opaque,
                    kind,
                    reason,
                    out,
                } => {
                    let label_kind = localpeer_proto::SafetyLabelKind::parse_loose(&kind)
                        .ok_or_else(|| format!("unknown safety label kind: {kind}"))?;
                    let mut entries = Vec::new();
                    if let Some(ch_hex) = target_channel {
                        let ch = localpeer_proto::ChannelId::from_hex(ch_hex.trim())?;
                        let target = if opaque {
                            localpeer_proto::SafetyLabelTarget::OpaqueChannel(
                                localpeer_proto::opaque_deny_hash_channel(&ch),
                            )
                        } else {
                            localpeer_proto::SafetyLabelTarget::Channel(ch)
                        };
                        entries.push(localpeer_proto::SafetyLabelEntry {
                            target,
                            kind: label_kind,
                            reason: reason.clone(),
                        });
                    }
                    if let Some(blob_hex) = target_blob {
                        let bh = localpeer_proto::BlobHash::from_hex(blob_hex.trim())?;
                        let target = if opaque {
                            localpeer_proto::SafetyLabelTarget::OpaqueBlob(
                                localpeer_proto::opaque_deny_hash_blob(&bh),
                            )
                        } else {
                            localpeer_proto::SafetyLabelTarget::Blob(bh)
                        };
                        entries.push(localpeer_proto::SafetyLabelEntry {
                            target,
                            kind: label_kind,
                            reason,
                        });
                    }
                    if entries.is_empty() {
                        return Err("specify --target-channel and/or --target-blob".into());
                    }
                    let id = load_or_create_identity(&cli.vault)?;
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let list = localpeer_proto::SafetyLabelList {
                        list_name: name,
                        description,
                        entries,
                        seq: now,
                    };
                    let env = localpeer_proto::SignedEnvelope::sign(&id, now, list)?;
                    let raw = serde_json::to_string_pretty(&env)?;
                    std::fs::write(&out, raw)?;
                    println!(
                        "Signed SafetyLabelList '{}' by {} -> {}",
                        env.payload.list_name,
                        id.channel_id().to_hex(),
                        out.display()
                    );
                }
                SafetyCommand::ImportLabelList { file } => {
                    let raw = std::fs::read_to_string(&file)?;
                    let env: localpeer_proto::SignedEnvelope<localpeer_proto::SafetyLabelList> =
                        serde_json::from_str(&raw)?;
                    let name = env.payload.list_name.clone();
                    let count = env.payload.entries.len();
                    let author = env.author.to_hex();
                    policy.import_signed_labeler(env)?;
                    policy.save_to_dir(&cli.vault)?;
                    println!("Verified & subscribed to SafetyLabelList '{name}' ({count} entries, signed by {author}).");
                }
            }
        }
        Command::DeviceSync { action } => {
            let offline_cfg = NodeConfig {
                data_dir: cli.vault.clone(),
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            match action {
                DeviceSyncCommand::Export { passphrase, out } => {
                    let effective_pass = passphrase
                        .or_else(|| std::env::var("LOCALPEER_SYNC_PASSPHRASE").ok())
                        .filter(|s| !s.is_empty())
                        .ok_or("missing --passphrase (or set LOCALPEER_SYNC_PASSPHRASE env var)")?;
                    let daemon = LocalDaemon::start(slug, offline_cfg).await?;
                    let bundle = daemon
                        .node()
                        .export_encrypted_sync_bundle(&effective_pass)
                        .await?;
                    let raw = serde_json::to_string_pretty(&bundle)?;
                    std::fs::write(&out, raw)?;
                    println!(
                        "Exported encrypted .lpsync bundle from {} -> {}",
                        bundle.source_channel,
                        out.display()
                    );
                    daemon.shutdown().await?;
                }
                DeviceSyncCommand::Import { passphrase, file } => {
                    let effective_pass = passphrase
                        .or_else(|| std::env::var("LOCALPEER_SYNC_PASSPHRASE").ok())
                        .filter(|s| !s.is_empty())
                        .ok_or("missing --passphrase (or set LOCALPEER_SYNC_PASSPHRASE env var)")?;
                    let raw = std::fs::read_to_string(&file)?;
                    let bundle: localpeer_node::EncryptedSyncBundle = serde_json::from_str(&raw)?;
                    let daemon = LocalDaemon::start(slug, offline_cfg).await?;
                    let rep = daemon
                        .node()
                        .import_encrypted_sync_bundle(&bundle, &effective_pass)
                        .await?;
                    println!(
                        "Imported .lpsync from {}: {} sub(s), {} playlist(s), {} watch-later, {} history, {} pass(es), {} grant(s).",
                        rep.source_channel,
                        rep.subscriptions_merged,
                        rep.playlists_merged,
                        rep.watch_later_merged,
                        rep.watch_history_merged,
                        rep.membership_passes_merged,
                        rep.device_grants_merged
                    );
                    daemon.shutdown().await?;
                }
                DeviceSyncCommand::PairStart { device_name, role } => {
                    let parsed_role = localpeer_proto::DeviceSubKeyRole::parse_loose(&role)
                        .ok_or_else(|| format!("unknown device role: {role}"))?;
                    let live_cfg = NodeConfig {
                        data_dir: cli.vault,
                        ..NodeConfig::default()
                    };
                    let daemon = LocalDaemon::start(slug, live_cfg).await?;
                    let offer = daemon
                        .node()
                        .create_ephemeral_pairing_offer(device_name, parsed_role)
                        .await?;
                    println!("4-Digit Visual SAS Code: {}", offer.sas_code);
                    println!("Expires At (Unix):       {} (60s window)", offer.expires_at);
                    println!("Pairing Code:            {}", offer.pairing_code);
                    println!("Serving pairing blob for 60 seconds (Ctrl+C to cancel)...");
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                    }
                    daemon.shutdown().await?;
                }
                DeviceSyncCommand::PairJoin { code, sas } => {
                    let live_cfg = NodeConfig {
                        data_dir: cli.vault,
                        ..NodeConfig::default()
                    };
                    let daemon = LocalDaemon::start(slug, live_cfg).await?;
                    let rep = daemon
                        .node()
                        .redeem_ephemeral_pairing_code(&code, sas.as_deref())
                        .await?;
                    println!(
                        "Paired with {} (SAS {}): merged {} sub(s), {} playlist(s), {} pass(es).",
                        rep.host_channel,
                        rep.sas_code,
                        rep.import_report.subscriptions_merged,
                        rep.import_report.playlists_merged,
                        rep.import_report.membership_passes_merged
                    );
                    daemon.shutdown().await?;
                }
                DeviceSyncCommand::Devices => {
                    let grants = localpeer_node::load_device_grants(&cli.vault);
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    println!("Device Sub-Key Grants: {}", grants.len());
                    for g in grants {
                        let active = localpeer_proto::is_device_grant_active(&g, now);
                        println!(
                            "  - {} [{}] role={} seq={} status={}",
                            g.payload.device_name,
                            g.payload.device_key.to_hex(),
                            g.payload.role.as_str(),
                            g.payload.seq,
                            if g.payload.revoked {
                                "REVOKED"
                            } else if active {
                                "ACTIVE"
                            } else {
                                "EXPIRED"
                            }
                        );
                    }
                }
                DeviceSyncCommand::Authorize {
                    device_key,
                    name,
                    role,
                    days,
                } => {
                    let parsed_key = localpeer_proto::ChannelId::from_hex(device_key.trim())?;
                    let parsed_role = localpeer_proto::DeviceSubKeyRole::parse_loose(&role)
                        .ok_or_else(|| format!("unknown device role: {role}"))?;
                    let daemon = LocalDaemon::start(slug, offline_cfg).await?;
                    let env = daemon.node().authorize_device_subkey(
                        parsed_key,
                        name,
                        parsed_role,
                        days,
                    )?;
                    println!(
                        "Authorized device '{}' ({}) role={} seq={}",
                        env.payload.device_name,
                        env.payload.device_key.to_hex(),
                        env.payload.role.as_str(),
                        env.payload.seq
                    );
                    daemon.shutdown().await?;
                }
                DeviceSyncCommand::Revoke { device_key } => {
                    let parsed_key = localpeer_proto::ChannelId::from_hex(device_key.trim())?;
                    let daemon = LocalDaemon::start(slug, offline_cfg).await?;
                    let env = daemon.node().revoke_device_subkey(parsed_key)?;
                    println!(
                        "REVOKED device '{}' ({}) at seq={}",
                        env.payload.device_name,
                        env.payload.device_key.to_hex(),
                        env.payload.seq
                    );
                    daemon.shutdown().await?;
                }
            }
        }
        Command::Wot { action } => {
            let offline_cfg = NodeConfig {
                data_dir: cli.vault.clone(),
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, offline_cfg).await?;
            match action {
                WotCommand::Endorse {
                    url,
                    title,
                    snippet,
                    tags,
                } => {
                    let env = daemon
                        .node()
                        .endorse_curated_link(&url, title, snippet, tags)?;
                    println!(
                        "Endorsed '{}' ({}) link_id={} seq={}",
                        env.payload.title,
                        env.payload.url,
                        env.payload.link_id.to_hex(),
                        env.payload.seq
                    );
                }
                WotCommand::Retract { link_id } => {
                    let bh = localpeer_proto::BlobHash::from_hex(link_id.trim())?;
                    let env = daemon.node().retract_curated_link(bh)?;
                    println!(
                        "Retracted link_id={} (seq={})",
                        env.payload.link_id.to_hex(),
                        env.payload.seq
                    );
                }
                WotCommand::List => {
                    let links = daemon.node().list_curated_links();
                    println!("Curated Links: {}", links.len());
                    for l in links {
                        println!(
                            "  - [{}] {} ({}) by {}",
                            if l.payload.endorsed { "endorsed" } else { "retracted" },
                            l.payload.title,
                            l.payload.url,
                            l.author.to_hex()
                        );
                    }
                }
                WotCommand::Search {
                    query,
                    include_unverified,
                } => {
                    let links = daemon.node().list_curated_links();
                    let self_ch = daemon.node().channel_id();
                    let (direct_subs, two_hop) = daemon.node().wot_follow_graph().await;
                    let hits = localpeer_ai::search_curated_links_wot(
                        &links,
                        &query,
                        20,
                        include_unverified,
                        |author| {
                            localpeer_node::resolve_wot_tier(
                                &self_ch,
                                &direct_subs,
                                &two_hop,
                                author,
                            )
                        },
                    )?;
                    println!("Web-of-Trust Curated Hits ({}):", hits.len());
                    for h in hits {
                        println!(
                            "  - [{:.2} · {}] {} -> {}",
                            h.score, h.trust_tier, h.title, h.url
                        );
                    }
                }
            }
            daemon.shutdown().await?;
        }
        Command::PackIndex {
            source,
            slug: pack_slug,
            title,
            description,
            base_url,
            topics,
            license,
            manifest_out,
        } => {
            // Strictly sanitize `pack_slug` before joining into `<vault>/search_packs/` so a
            // malicious `--slug ../../outside` argument can never write outside the vault.
            let safe_pack_slug = sanitize_pack_slug(&pack_slug)?;
            let tmp_zip = cli
                .vault
                .join(localpeer_node::SEARCH_PACKS_DIR)
                .join(format!("{safe_pack_slug}.build.zip"));
            let _cleanup = TmpFileCleanup(tmp_zip.clone());
            let (doc_count, byte_len) = localpeer_ai::build_knowledge_pack_from_path(
                &source,
                base_url.as_deref(),
                &tmp_zip,
            )?;
            let offline_cfg = NodeConfig {
                data_dir: cli.vault.clone(),
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, offline_cfg).await?;
            let env = daemon
                .node()
                .publish_search_pack(
                    safe_pack_slug,
                    title,
                    description,
                    topics,
                    license,
                    doc_count,
                    &tmp_zip,
                )
                .await?;
            let _ = std::fs::remove_file(&tmp_zip);
            if let Some(out_path) = manifest_out {
                std::fs::write(&out_path, serde_json::to_string_pretty(&env)?)?;
            }
            println!(
                "Published Knowledge Pack '{}' ({} docs, {} bytes, BLAKE3={})",
                env.payload.pack_slug,
                doc_count,
                byte_len,
                env.payload.archive_blob.to_hex()
            );
            daemon.shutdown().await?;
        }
        Command::PackInstall { manifest, peer } => {
            let raw = std::fs::read_to_string(&manifest)?;
            let env: localpeer_proto::SignedEnvelope<localpeer_proto::SearchPackManifest> =
                serde_json::from_str(&raw)?;
            let cfg = NodeConfig {
                data_dir: cli.vault.clone(),
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            let zip_path = daemon
                .node()
                .install_search_pack(env.clone(), peer.as_deref())
                .await?;
            let mount_dir = localpeer_node::search_pack_mount_dir(&cli.vault, &env.payload);
            let _mounted = localpeer_ai::MountedKnowledgePack::extract_and_mount(
                &zip_path,
                &mount_dir,
                &env.payload.pack_slug,
                &env.payload.title,
            )?;
            println!(
                "Installed & mounted offline Knowledge Pack '{}' ({} docs) at {}",
                env.payload.title,
                env.payload.doc_count,
                mount_dir.display()
            );
            daemon.shutdown().await?;
        }
        Command::PackSearch { query, limit } => {
            let packs = localpeer_node::load_search_packs(&cli.vault);
            let t0 = std::time::Instant::now();
            let mut all_hits = Vec::new();
            for env in &packs {
                let zip_path = localpeer_node::search_pack_zip_path(&cli.vault, &env.payload);
                if !zip_path.exists() {
                    continue;
                }
                let mount_dir = localpeer_node::search_pack_mount_dir(&cli.vault, &env.payload);
                if let Ok(pack) = localpeer_ai::MountedKnowledgePack::extract_and_mount(
                    &zip_path,
                    &mount_dir,
                    &env.payload.pack_slug,
                    &env.payload.title,
                ) && let Ok(mut hits) = pack.search(&query, limit)
                {
                    all_hits.append(&mut hits);
                }
            }
            all_hits.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            all_hits.truncate(limit);
            println!(
                "Offline Knowledge Pack Search ({} hit(s) across {} pack(s) in {:.2} ms):",
                all_hits.len(),
                packs.len(),
                t0.elapsed().as_secs_f64() * 1000.0
            );
            for h in all_hits {
                println!("  - [{} · {:.2}] {} -> {}", h.pack_slug, h.score, h.title, h.url);
            }
        }
        Command::Analytics => {
            let offline_cfg = NodeConfig {
                data_dir: cli.vault.clone(),
                relay: RelaySetting::Disabled,
                enable_mdns: false,
                enable_mainline_dht: false,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, offline_cfg).await?;
            let ch = daemon.node().channel_id();
            let summary = daemon.node().store().channel_analytics_summary(&ch)?;
            println!("LocalPeer Honest 3-Tier Analytics ({ch}):");
            println!(
                "  Total Views:       {} (Direct P2P: {} · Swarm 30s PoW: {} · Web Portal: {})",
                summary.total_views,
                summary.total_direct_p2p_streams,
                summary.total_swarm_views,
                summary.total_web_portal_views
            );
            println!(
                "  Outbound Seeded:   {} bytes across {} video(s)",
                summary.total_outbound_bytes_seeded, summary.total_creations
            );
            println!(
                "  Engagement:        {} subscribers · {} likes · {} dislikes · {} comments",
                summary.total_subscribers,
                summary.total_likes,
                summary.total_dislikes,
                summary.total_comments
            );
            let creations = daemon.node().store().list_creations(&ch).await?;
            for env in creations {
                let v = daemon
                    .node()
                    .store()
                    .video_view_stats(&ch, &env.payload.slug)?;
                println!(
                    "  - {} [views={} (p2p={}, swarm={}, web={}), seeded_out={} B]",
                    env.payload.title,
                    v.total_views,
                    v.direct_p2p_streams,
                    v.swarm_views,
                    v.web_portal_views,
                    v.outbound_bytes_seeded
                );
            }
            daemon.shutdown().await?;
        }
        Command::Remote {
            peer,
            offline,
            json,
            action,
        } => {
            Box::pin(run_remote_command(cli.vault, slug, peer, offline, json, action)).await?;
        }
        Command::IdentityStatus => {
            let info = localpeerd::inspect_identity_storage(&cli.vault);
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        Command::ProtectKey => {
            let info = localpeerd::migrate_identity_to_keyring(&cli.vault)?;
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        Command::UnprotectKey => {
            let info = localpeerd::export_keyring_to_file(&cli.vault)?;
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
        Command::Mcp => {
            let cfg = NodeConfig {
                data_dir: cli.vault,
                ..NodeConfig::default()
            };
            let daemon = LocalDaemon::start(slug, cfg).await?;
            localpeerd::mcp::run_stdio_server(&daemon).await?;
            daemon.shutdown().await?;
        }
    }

    Ok(())
}

/// Runs `localpeerd remote` in its own boxed future to keep `run()`'s stack frame compact.
async fn run_remote_command(
    vault: PathBuf,
    slug: String,
    peer: String,
    offline: bool,
    json: bool,
    action: RemoteCommand,
) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = NodeConfig {
        data_dir: vault,
        http_gateway_port: 0,
        public_discovery: false,
        relay: if offline {
            RelaySetting::Disabled
        } else {
            RelaySetting::Default
        },
        enable_mdns: !offline,
        enable_mainline_dht: !offline,
        ..NodeConfig::default()
    };
    let daemon = LocalDaemon::start(slug, cfg).await?;
    let (_peer_ch, client) = daemon.node().remote_rpc_client(&peer)?;
    let run_res: Result<(), Box<dyn std::error::Error + Send + Sync>> = async {
        match action {
            RemoteCommand::Status => {
                let st = client.status().await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&st)?);
                } else {
                    println!("Remote Seedbox Status:");
                    println!("  Handle:      {}", st.handle);
                    println!("  ChannelId:   {}", st.channel_id);
                    println!("  Uptime:      {}s", st.uptime_secs);
                    println!("  Creations:   {}", st.total_creations);
                    println!(
                        "  Auto-Pin:    {} / {} bytes ({} blobs, enabled={})",
                        st.auto_pinned_bytes,
                        st.auto_pin_budget_bytes,
                        st.auto_pinned_blobs,
                        st.auto_pin_enabled
                    );
                    println!(
                        "  Upload Cap:  {}",
                        if st.max_upload_kbps == 0 {
                            "Unlimited".to_string()
                        } else {
                            format!("{} kbps", st.max_upload_kbps)
                        }
                    );
                    println!(
                        "  Session I/O: up={} B, down={} B",
                        st.bytes_uploaded, st.bytes_downloaded
                    );
                    println!("  Mirrored:    {} channels", st.mirrored_channels.len());
                    println!("  Views:       {}", st.total_views);
                }
            }
            RemoteCommand::Creations { channel, limit } => {
                let list = client.list_creations(channel, limit).await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else {
                    for item in list {
                        println!(
                            "{}  {}  ({} B, {})",
                            item.slug, item.title, item.byte_len, item.kind
                        );
                    }
                }
            }
            RemoteCommand::SetBudget {
                budget_gb,
                auto_pin,
            } => {
                let budget_bytes = budget_gb.clamp(1, 500) * 1024 * 1024 * 1024;
                let res = client
                    .update_vault_settings(budget_bytes, auto_pin, None)
                    .await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    println!(
                        "Updated remote auto-pin budget to {} GiB (enabled={}, evicted={})",
                        res.auto_pin_budget_bytes / (1024 * 1024 * 1024),
                        res.auto_pin_enabled,
                        res.evicted_blobs
                    );
                }
            }
            RemoteCommand::SetUploadLimit { mbps, kbps } => {
                let target_kbps = match (kbps, mbps) {
                    (Some(k), _) => k,
                    (None, Some(m)) => m.saturating_mul(1_000),
                    (None, None) => {
                        return Err("specify either --mbps <N> or --kbps <N> (0 = unlimited)".into());
                    }
                };
                let applied = client.set_upload_limit(target_kbps).await?;
                if json {
                    println!("{}", serde_json::json!({ "max_upload_kbps": applied }));
                } else if applied == 0 {
                    println!("Remote upload bandwidth cap disabled (unlimited).");
                } else {
                    println!("Remote upload bandwidth cap set to {applied} kbps.");
                }
            }
            RemoteCommand::Mirror { channel, auto_pin } => {
                let res = client.mirror_channel(channel, auto_pin).await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&res)?);
                } else {
                    println!(
                        "Mirrored {}: ingested={} records, pinned={} blobs, evicted={}",
                        res.channel_id,
                        res.records_ingested,
                        res.blobs_pinned,
                        res.blobs_evicted
                    );
                }
            }
            RemoteCommand::Unmirror { channel } => {
                let ok = client.unmirror_channel(channel.clone()).await?;
                if json {
                    println!(
                        "{}",
                        serde_json::json!({ "unmirrored": ok, "channel_id": channel })
                    );
                } else {
                    println!("Stopped mirroring {channel}");
                }
            }
            RemoteCommand::Disputes => {
                let list = client.list_disputes().await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else if list.is_empty() {
                    println!("No disputes in remote inbox.");
                } else {
                    for d in list {
                        println!(
                            "[{}] {} ({}) on {} — {}",
                            if d.resolved { "resolved" } else { "open" },
                            d.dispute_id,
                            d.claimant_name,
                            d.target_slug,
                            d.claim_summary
                        );
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    let _ = daemon.shutdown().await;
    run_res.map_err(|e| e as Box<dyn std::error::Error>)
}

/// RAII guard removing a temporary build artifact on early return or error.
struct TmpFileCleanup(PathBuf);

impl Drop for TmpFileCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Strictly validates a Knowledge Pack slug so it can never traverse directories when joined
/// into `<vault>/search_packs/<slug>.build.zip`.
fn sanitize_pack_slug(raw: &str) -> Result<String, Box<dyn std::error::Error>> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 80
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        return Err(format!(
            "invalid pack slug '{raw}': only 1..80 ASCII [a-z0-9_-] characters are allowed"
        )
        .into());
    }
    Ok(trimmed)
}

/// Waits for `Ctrl+C` on all platforms and `SIGTERM` on Unix (Docker/systemd/Umbrel stop signals)
/// so SQLite checkpoints and iroh endpoints shut down cleanly without losing buffered state.
async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

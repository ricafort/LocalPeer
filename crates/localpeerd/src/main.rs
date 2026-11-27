//! Headless 24/7 `localpeerd` CLI entrypoint.
//!
//! Matches the canonical command surface specified in `SPEC.md` §5.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// LocalPeer headless 24/7 seedbox, edge-AI indexer, `irpc 1.0` server, and MCP daemon.
#[derive(Debug, Parser)]
#[command(name = "localpeerd", version, about)]
struct Cli {
    /// Data directory for vault blobs, SQLite replica store, and node identity.
    #[arg(long, default_value = ".localpeer")]
    vault: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Generate an Ed25519 channel identity and print its deterministic `@slug#tag` handle.
    Init {
        /// Desired channel slug (`[a-z0-9_-]{3,32}`).
        #[arg(long, default_value = "creator")]
        slug: String,
    },
    /// Start the 24/7 P2P seedbox, loopback HTTP 206 streaming gateway, and `irpc 1.0` server.
    Start {
        /// Subscriber auto-pin storage budget in GiB.
        #[arg(long, default_value_t = 10)]
        pin_budget_gb: u64,
        /// Loopback HTTP 206 gateway port (`0` selects an ephemeral port).
        #[arg(long, default_value_t = 0)]
        http_port: u16,
    },
    /// Hash, sign, and seed a local file onto the LocalPeer network.
    Publish {
        /// Path to the media or bundle file to publish.
        file: PathBuf,
        /// Creation title.
        #[arg(long)]
        title: String,
        /// Media kind: video | clip | audio | article | bundle.
        #[arg(long, default_value = "video")]
        kind: String,
    },
    /// Subscribe to a creator `ChannelId` (hex) or `@slug#tag` handle.
    Subscribe {
        /// Target channel ID or handle.
        channel: String,
        /// Automatically pin and co-seed newest uploads within the configured disk budget.
        #[arg(long, default_value_t = true)]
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
    /// Run the Model Context Protocol (`stdio`) server so coding/creator agents can drive `localpeerd`.
    Mcp,
}

#[derive(Debug, Subcommand)]
enum SponsorCommand {
    /// Sign and publish a dynamic sponsor slot manifest across all or selected creations.
    Set {
        /// Target `"all"` or comma-separated creation slugs.
        #[arg(long, default_value = "all")]
        target: String,
        /// Optional path to a short sponsor clip file.
        #[arg(long)]
        clip: Option<PathBuf>,
        /// Call-to-action card headline.
        #[arg(long)]
        cta_title: String,
        /// Call-to-action destination URL.
        #[arg(long)]
        cta_url: String,
        /// Campaign expiry as Unix timestamp (seconds).
        #[arg(long)]
        expires: u64,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    // TODO(M1B): Wire CLI subcommands to `LocalPeerNode`, `SqliteReplicaStore`, and `DaemonRpc`.
    match cli.command {
        Command::Init { slug } => {
            println!(
                "localpeerd init stub (vault={}, slug={}) — full identity initialization lands in M1B",
                cli.vault.display(),
                slug
            );
        }
        other => {
            println!(
                "localpeerd stub (vault={}): {:?} — runtime wiring lands in M1B",
                cli.vault.display(),
                other
            );
        }
    }
}

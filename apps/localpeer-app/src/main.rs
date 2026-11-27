//! Desktop shell entrypoint launching an embedded `LocalDaemon` and the clean-room
//! `LocalPeer` Viewer + 6-tab Studio interface.
//!
//! Supports running multiple independent LocalPeer identities side-by-side on one machine
//! (different `--data-dir`, `--handle`, `--port`) as well as `--internet-only` mode
//! (disabling LAN mDNS so even two tabs on one PC prove real internet Mainline DHT + relay
//! discovery).

use std::path::PathBuf;

use clap::Parser;
use localpeer_app::serve_local_shell;
use localpeer_node::NodeConfig;
use localpeerd::{DaemonRpc, LocalDaemon};

/// LocalPeer clean-room Viewer & Studio desktop shell.
#[derive(Debug, Parser)]
#[command(name = "localpeer-app", version, about)]
struct AppArgs {
    /// Directory storing this identity's key, SQLite replica DB, and BLAKE3 blob vault.
    #[arg(long, default_value = ".localpeer")]
    data_dir: PathBuf,

    /// Preferred handle slug (`[a-z0-9_-]{3,32}`), e.g., `alice` or `ricafort`.
    #[arg(long, default_value = "creator")]
    handle: String,

    /// Loopback HTTP port for the Viewer & Studio shell (`127.0.0.1:<port>`).
    #[arg(long, default_value_t = 4780)]
    port: u16,

    /// Disable LAN mDNS so discovery uses strictly the public internet Mainline DHT + iroh relays.
    #[arg(long, default_value_t = false)]
    internet_only: bool,

    /// Disable broadcasting this channel's metadata to the public P2P discovery gossip mesh.
    #[arg(long, default_value_t = false)]
    private_channel: bool,

    /// Optional initial peer(s) to join on startup (64-hex `ChannelId` or Peer Ticket JSON).
    #[arg(long = "bootstrap")]
    bootstrap_peers: Vec<String>,
}

#[tokio::main]
async fn main() {
    let args = AppArgs::parse();
    let config = NodeConfig {
        data_dir: args.data_dir,
        enable_mdns: !args.internet_only,
        enable_mainline_dht: true,
        public_discovery: !args.private_channel,
        bootstrap_peers: args.bootstrap_peers,
        ..NodeConfig::default()
    };

    let daemon = match LocalDaemon::start(args.handle, config).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("failed to start embedded localpeerd: {e}");
            std::process::exit(1);
        }
    };

    let status = daemon.status().await.ok();
    match serve_local_shell(daemon, args.port).await {
        Ok((addr, _handle)) => {
            println!("LocalPeer Viewer & Studio running at http://{addr}");
            if let Some(st) = status {
                println!("  Handle:    {}", st.handle);
                println!("  ChannelId: {}", st.channel_id.to_hex());
            }
            println!(
                "  Discovery: {}",
                if args.internet_only {
                    "Internet-Only (BitTorrent Mainline DHT + iroh Relay)"
                } else {
                    "LAN mDNS + Global BitTorrent Mainline DHT + iroh-gossip"
                }
            );
            println!("Press Ctrl+C to exit.");
            let _ = tokio::signal::ctrl_c().await;
        }
        Err(e) => {
            eprintln!("failed to start LocalPeer Studio shell: {e}");
            std::process::exit(1);
        }
    }
}

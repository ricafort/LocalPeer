//! Desktop shell entrypoint launching an embedded `LocalDaemon` and the clean-room
//! `LocalPeer` Viewer + 6-tab Studio interface on `127.0.0.1:4780`.

use std::path::PathBuf;

use localpeer_app::serve_local_shell;
use localpeer_node::NodeConfig;
use localpeerd::LocalDaemon;

#[tokio::main]
async fn main() {
    let config = NodeConfig {
        data_dir: PathBuf::from(".localpeer"),
        ..NodeConfig::default()
    };
    let daemon = match LocalDaemon::start("creator".to_string(), config).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("failed to start embedded localpeerd: {e}");
            std::process::exit(1);
        }
    };

    match serve_local_shell(daemon, 4780).await {
        Ok((addr, _handle)) => {
            println!("LocalPeer Viewer & Studio running at http://{addr}");
            println!("Press Ctrl+C to exit.");
            let _ = tokio::signal::ctrl_c().await;
        }
        Err(e) => {
            eprintln!("failed to start LocalPeer Studio shell: {e}");
            std::process::exit(1);
        }
    }
}

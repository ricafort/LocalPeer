//! Desktop shell entrypoint launching an embedded `LocalDaemon`, native System Tray icon
//! (on Windows for 24/7 background seeding), and the clean-room `LocalPeer` Viewer + Studio.
//!
//! Zero-terminal UX:
//! - Double-clicking `LocalPeer.exe` stores data in the OS user app-data directory
//!   (`%LOCALAPPDATA%\LocalPeer` on Windows, `~/Library/Application Support/LocalPeer` on macOS,
//!   `~/.local/share/localpeer` on Linux) so downloads/desktop folders stay clean.
//! - Keeps seeding quietly in the Windows System Tray even when you close the browser tab
//!   (click the tray icon anytime to reopen LocalPeer, toggle Start with Windows, or Quit).
//! - Registers per-user `localpeer://` URI handling on Windows (`HKCU\Software\Classes\localpeer`,
//!   zero admin rights required) so `localpeer://watch/<creator>/<blob>` links launch or focus
//!   LocalPeer directly and start streaming immediately.

mod tray;

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use localpeer_app::{
    load_persisted_network_settings, parse_localpeer_uri, relay_setting_from_persisted,
    serve_local_shell_with_shutdown,
};
use localpeer_node::{NodeConfig, RelaySetting};
use localpeerd::{DaemonRpc, LocalDaemon};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// LocalPeer clean-room Viewer & Studio desktop shell.
#[derive(Debug, Parser)]
#[command(name = "localpeer-app", version, about)]
struct AppArgs {
    /// Optional native deep-link URI passed by the OS (e.g., `localpeer://watch/<creator>/<blob>`).
    uri: Option<String>,

    /// Directory storing this identity's key, SQLite replica DB, and BLAKE3 blob vault.
    /// Defaults to your OS user app-data folder (`%LOCALAPPDATA%/LocalPeer` on Windows).
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Preferred handle slug (`[a-z0-9_-]{3,32}`), e.g., `alice` or `ricafort`.
    #[arg(long, default_value = "creator")]
    handle: String,

    /// Loopback HTTP port for the Viewer & Studio shell (`127.0.0.1:<port>`).
    /// When omitted, tries `4780..=4795` automatically so double-clicking never collides.
    #[arg(long)]
    port: Option<u16>,

    /// Disable LAN mDNS so discovery uses strictly the public internet Mainline DHT + iroh relays.
    #[arg(long, default_value_t = false)]
    internet_only: bool,

    /// Disable broadcasting this channel's metadata to the public P2P discovery gossip mesh.
    #[arg(long, default_value_t = false)]
    private_channel: bool,

    /// Do not automatically open the web browser on launch.
    #[arg(long, default_value_t = false)]
    no_browser: bool,

    /// Launch silently in the System Tray (keep seeding in background without popping a browser).
    #[arg(long, default_value_t = false)]
    background: bool,

    /// Keep the Windows console window visible even when launched by double-clicking.
    #[arg(long, default_value_t = false)]
    console: bool,

    /// Skip automatic per-user `localpeer://` OS URI protocol registration.
    #[arg(long, default_value_t = false)]
    no_register_protocol: bool,

    /// Optional initial peer(s) to join on startup (64-hex `ChannelId` or Peer Ticket JSON).
    #[arg(long = "bootstrap")]
    bootstrap_peers: Vec<String>,

    /// Optional custom self-hosted `iroh-relay` URL(s) (overrides persisted network settings).
    /// Example: `--relay-url https://relay.yourcompany.com`
    #[arg(long = "relay-url")]
    relay_urls: Vec<String>,
}

/// Resolves a persistent, OS-standard default data directory when `--data-dir` is omitted.
fn default_os_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
            && !local_app_data.trim().is_empty()
        {
            return PathBuf::from(local_app_data).join("LocalPeer");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("LocalPeer");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("localpeer");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("localpeer");
        }
    }
    PathBuf::from(".localpeer")
}

/// Best-effort open `url` in the user's default system browser without extra dependencies.
fn open_in_default_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// Best-effort per-user `localpeer://` OS protocol handler registration (zero admin rights).
fn register_localpeer_uri_handler() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe.to_string_lossy().to_string();

    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Classes\localpeer",
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                "URL:LocalPeer P2P Protocol",
                "/f",
            ])
            .output();
        let _ = std::process::Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Classes\localpeer",
                "/v",
                "URL Protocol",
                "/t",
                "REG_SZ",
                "/d",
                "",
                "/f",
            ])
            .output();
        let cmd_val = format!("\"{exe_str}\" \"%1\"");
        let _ = std::process::Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Classes\localpeer\shell\open\command",
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                &cmd_val,
                "/f",
            ])
            .output();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let apps_dir = PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("applications");
            if std::fs::create_dir_all(&apps_dir).is_ok() {
                let desktop = format!(
                    "[Desktop Entry]\nType=Application\nName=LocalPeer\nExec=\"{exe_str}\" %u\nTerminal=false\nMimeType=x-scheme-handler/localpeer;\n"
                );
                let _ = std::fs::write(apps_dir.join("localpeer.desktop"), desktop);
                let _ = std::process::Command::new("xdg-mime")
                    .args(["default", "localpeer.desktop", "x-scheme-handler/localpeer"])
                    .output();
            }
        }
    }
}

/// Checks whether an existing LocalPeer instance is already serving `/api/health` on `4780..=4785`.
async fn detect_running_localpeer_port() -> Option<u16> {
    for port in 4780..=4785 {
        let Ok(Ok(mut stream)) = tokio::time::timeout(
            Duration::from_millis(250),
            tokio::net::TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        else {
            continue;
        };
        let req = format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        if stream.write_all(req.as_bytes()).await.is_err() {
            continue;
        }
        let mut buf = [0u8; 256];
        if let Ok(Ok(n)) =
            tokio::time::timeout(Duration::from_millis(300), stream.read(&mut buf)).await
            && n > 0
        {
            let resp = String::from_utf8_lossy(&buf[..n]);
            if resp.contains("200 OK") && resp.contains("\"channel_id\"") {
                return Some(port);
            }
        }
    }
    None
}

/// Choose a free loopback port, honoring an explicit `--port` or scanning `4780..=4795`.
fn pick_loopback_port(explicit: Option<u16>) -> u16 {
    if let Some(p) = explicit {
        return p;
    }
    for candidate in 4780..=4795 {
        if std::net::TcpListener::bind(("127.0.0.1", candidate)).is_ok() {
            return candidate;
        }
    }
    0
}

/// On Windows, hide the freshly spawned black console window when the user double-clicked
/// `LocalPeer.exe` from Explorer (`GetConsoleProcessList == 1`), while preserving stdout
/// whenever launched from an existing PowerShell / cmd terminal (`count >= 2`).
#[cfg(target_os = "windows")]
fn maybe_hide_doubleclick_console(keep_console: bool) {
    if keep_console {
        return;
    }
    use windows_sys::Win32::System::Console::{GetConsoleProcessList, GetConsoleWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    // SAFETY: Standard Win32 console inspection & hide call when Explorer owns our sole console.
    unsafe {
        let mut pids = [0u32; 4];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32);
        if count == 1 {
            let hwnd = GetConsoleWindow();
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn maybe_hide_doubleclick_console(_keep_console: bool) {}

/// Append a concise startup line to `<data_dir>/localpeer.log` so hidden-console runs stay diagnosable.
fn append_startup_log(data_dir: &std::path::Path, msg: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(data_dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("localpeer.log"))
    {
        let _ = writeln!(f, "{msg}");
    }
}

#[tokio::main]
async fn main() {
    let args = AppArgs::parse();
    maybe_hide_doubleclick_console(args.console);

    if !args.no_register_protocol {
        register_localpeer_uri_handler();
    }

    let parsed_uri = args.uri.as_deref().and_then(parse_localpeer_uri);
    let suppress_browser = args.no_browser || args.background;

    // If invoked via `localpeer://watch/...` and LocalPeer is already running locally,
    // hand off immediately to the running instance without launching a duplicate node!
    if let Some((kind, ref target)) = parsed_uri
        && args.port.is_none()
        && let Some(running_port) = detect_running_localpeer_port().await
    {
        let handoff_url = format!("http://127.0.0.1:{running_port}/?{kind}={target}");
        if !suppress_browser {
            open_in_default_browser(&handoff_url);
        }
        println!("Handed off localpeer:// link to running instance at {handoff_url}");
        return;
    }

    let data_dir = args.data_dir.unwrap_or_else(default_os_data_dir);
    let chosen_port = pick_loopback_port(args.port);
    let persisted_net = load_persisted_network_settings(&data_dir);
    let relay_setting = if !args.relay_urls.is_empty() {
        RelaySetting::Custom(args.relay_urls)
    } else {
        relay_setting_from_persisted(&persisted_net)
    };

    let config = NodeConfig {
        data_dir: data_dir.clone(),
        relay: relay_setting,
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
    let handle_display = status
        .as_ref()
        .map(|s| s.handle.clone())
        .unwrap_or_else(|| "@creator".to_string());

    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

    match serve_local_shell_with_shutdown(daemon, chosen_port, Some(shutdown_tx.clone())).await {
        Ok((addr, server_handle)) => {
            let base_url = format!("http://{addr}");
            let launch_url = match parsed_uri {
                Some((kind, target)) => format!("{base_url}/?{kind}={target}"),
                None => base_url.clone(),
            };

            tray::spawn_system_tray(
                tray::TrayConfig {
                    base_url: base_url.clone(),
                    handle: handle_display.clone(),
                    shutdown_tx: shutdown_tx.clone(),
                    shutdown_rx: shutdown_rx.clone(),
                },
                open_in_default_browser,
            );

            println!("LocalPeer Viewer & Studio running at {base_url}");
            println!("  Data Dir:  {}", data_dir.display());
            append_startup_log(
                &data_dir,
                &format!("Started LocalPeer at {base_url} (handle: {handle_display})"),
            );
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
            if !suppress_browser {
                open_in_default_browser(&launch_url);
            }
            println!("Seeding in background (System Tray active on Windows). Press Ctrl+C or use Tray -> Quit to stop.");

            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    let _ = shutdown_tx.send(true);
                }
                _ = async {
                    while !*shutdown_rx.borrow() {
                        if shutdown_rx.changed().await.is_err() {
                            break;
                        }
                    }
                } => {}
            }
            server_handle.abort();
            println!("LocalPeer stopped cleanly.");
        }
        Err(e) => {
            eprintln!("failed to start LocalPeer Studio shell: {e}");
            std::process::exit(1);
        }
    }
}

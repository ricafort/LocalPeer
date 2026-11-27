//! Clean-room UI shell definitions for `LocalPeer` Viewer and `LocalPeer Studio`.
//!
//! Why this stub stays Tauri-build-free in Milestone 1A:
//! `tauri::generate_context!()` requires `tauri.conf.json`, frontend `dist/` assets,
//! and application icons that land in Milestone 2. Keeping the canonical 6-tab Studio
//! layout, player hotkey bindings, and connection config typed in Rust now lets the
//! entire 8-crate workspace compile and test cleanly from commit #1.

use serde::{Deserialize, Serialize};

/// Canonical 6-tab navigation sidebar for `LocalPeer Studio` (`SPEC.md` §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StudioTab {
    /// Live swarm viewers, co-seeder totals, and 24/7 `localpeerd` node health.
    Dashboard,
    /// Unified all-media catalog (Videos, Clips, Live, Audio, Articles, Bundles) + Takeout wizard.
    Content,
    /// Verifiable P2P swarm concurrency, bandwidth offloaded, and auto-pin retention.
    SwarmAnalytics,
    /// Comment triage (Pin/Heart/thread-scoped Hide), PoW slider, and signed `DisputeNotice` inbox.
    CommunityAndInbox,
    /// Hot-swappable `SponsorSlotManifest` manager, `#sponsor-bounties`, payment links, OBS alerts.
    Earn,
    /// Profile, `@slug#tag` / `@domain` verification, disk budget slider, remote node QR pairing.
    ChannelAndVaultSettings,
}

/// Familiar muscle-memory media player shortcuts implemented clean-room (`SPEC.md` §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerHotkey {
    /// `J` — Seek backward 10 seconds.
    SeekBack10s,
    /// `K` or `Space` — Toggle play/pause.
    PlayPause,
    /// `L` — Seek forward 10 seconds.
    SeekForward10s,
    /// `F` — Toggle fullscreen.
    Fullscreen,
    /// `T` — Toggle theater mode.
    TheaterMode,
    /// `M` — Toggle mute.
    Mute,
    /// `0`–`9` — Jump to 0%–90% of creation duration.
    JumpPercent(u8),
    /// `,` / `.` — Step one frame backward / forward while paused.
    FrameStep(i8),
}

/// Connection configuration allowing `localpeer-app` to drive either an embedded node
/// or a 24/7 headless `localpeerd` mini-PC over LAN/Tailscale `irpc 1.0`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppShellConfig {
    /// Optional remote `localpeerd` node endpoint ticket; `None` uses local embedded daemon.
    pub remote_daemon_ticket: Option<String>,
    /// Whether consensual creator sponsor slots play by default (`Support Mode`).
    pub support_mode_enabled: bool,
}

impl Default for AppShellConfig {
    fn default() -> Self {
        Self {
            remote_daemon_ticket: None,
            support_mode_enabled: true,
        }
    }
}

// TODO(M2): Add `tauri = "2.12"`, `tauri.conf.json`, Lucide icon frontend, dark obsidian/slate +
// cyan/emerald Cinema Player, and 6-tab LocalPeer Studio views wired to `DaemonRpc`.

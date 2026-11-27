//! Native System Tray icon & background seeding menu for `LocalPeer`.
//!
//! Why Windows-native `tray-icon` (MIT OR Apache-2.0):
//! Creators want their P2P channel to stay online 24/7 even after closing the browser tab.
//! On Windows, `tray-icon` uses native Win32 `Shell_NotifyIconW` with zero external DLLs or
//! GTK runtime dependencies, keeping cross-platform builds fast and self-contained.

use tokio::sync::watch;

/// Configuration passed into the native system tray thread.
pub struct TrayConfig {
    pub base_url: String,
    pub handle: String,
    pub shutdown_tx: watch::Sender<bool>,
    pub shutdown_rx: watch::Receiver<bool>,
}

/// Spawn the native System Tray icon & Win32 message pump on a dedicated OS thread.
#[cfg(target_os = "windows")]
pub fn spawn_system_tray(cfg: TrayConfig, open_browser_fn: fn(&str)) {
    std::thread::spawn(move || {
        use std::time::Duration;
        use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
        use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };

        let Ok(icon) = build_localpeer_tray_icon() else {
            return;
        };

        let item_open = MenuItem::new("Open LocalPeer", true, None);
        let item_studio = MenuItem::new("Open LocalPeer Studio", true, None);
        let item_live = MenuItem::new("Go Live (OBS / Browser)", true, None);
        let item_autostart = CheckMenuItem::new(
            "Start with Windows (Keep Seeding)",
            true,
            localpeer_app::is_autostart_enabled(),
            None,
        );
        let item_quit = MenuItem::new("Quit LocalPeer (Stop Seeding)", true, None);

        let menu = Menu::new();
        let _ = menu.append(&item_open);
        let _ = menu.append(&item_studio);
        let _ = menu.append(&item_live);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_autostart);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let tooltip = format!("LocalPeer — Seeding P2P ({})", cfg.handle);
        let _tray = match TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(tooltip)
            .with_icon(icon)
            .build()
        {
            Ok(t) => t,
            Err(_) => return,
        };

        let open_id = item_open.id().clone();
        let studio_id = item_studio.id().clone();
        let live_id = item_live.id().clone();
        let autostart_id = item_autostart.id().clone();
        let quit_id = item_quit.id().clone();

        let menu_rx = MenuEvent::receiver();
        let tray_rx = TrayIconEvent::receiver();

        // Pump Win32 tray messages while watching for menu clicks, tray icon clicks, and shutdown.
        loop {
            if *cfg.shutdown_rx.borrow() {
                break;
            }

            // SAFETY: Standard Win32 non-blocking message pump for the tray's hidden HWND on this thread.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            while let Ok(ev) = menu_rx.try_recv() {
                if ev.id == open_id {
                    open_browser_fn(&cfg.base_url);
                } else if ev.id == studio_id {
                    open_browser_fn(&format!("{}/#studio", cfg.base_url));
                } else if ev.id == live_id {
                    open_browser_fn(&format!("{}/#live", cfg.base_url));
                } else if ev.id == autostart_id {
                    let desired = item_autostart.is_checked();
                    if localpeer_app::set_autostart_enabled(desired).is_err() {
                        item_autostart.set_checked(!desired);
                    }
                } else if ev.id == quit_id {
                    let _ = cfg.shutdown_tx.send(true);
                    return;
                }
            }

            while let Ok(ev) = tray_rx.try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    open_browser_fn(&cfg.base_url);
                }
            }

            std::thread::sleep(Duration::from_millis(40));
        }
    });
}

/// Procedurally draw LocalPeer's 32x32 Obsidian/Cyan/Emerald emblem (zero external .ico dependency).
#[cfg(target_os = "windows")]
fn build_localpeer_tray_icon() -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let center = (SIZE as f32 - 1.0) / 2.0;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * SIZE + x) * 4) as usize;

            if dist <= 5.5 {
                // Inner emerald P2P node core (#10b981)
                rgba[idx..idx + 4].copy_from_slice(&[0x10, 0xb9, 0x81, 0xff]);
            } else if dist <= 10.0 {
                // Deep obsidian slate ring (#0f172a)
                rgba[idx..idx + 4].copy_from_slice(&[0x0f, 0x17, 0x2a, 0xff]);
            } else if dist <= 13.8 {
                // Bright cyan outer swarm ring (#22d3ee)
                rgba[idx..idx + 4].copy_from_slice(&[0x22, 0xd3, 0xee, 0xff]);
            } else if dist <= 15.2 {
                // Dark border halo (#070b14)
                rgba[idx..idx + 4].copy_from_slice(&[0x07, 0x0b, 0x14, 0xff]);
            }
        }
    }

    tray_icon::Icon::from_rgba(rgba, SIZE, SIZE)
}

/// Graceful no-op tray stub on non-Windows targets (keeps Linux/macOS CI zero-GTK-dependency).
#[cfg(not(target_os = "windows"))]
pub fn spawn_system_tray(_cfg: TrayConfig, _open_browser_fn: fn(&str)) {}

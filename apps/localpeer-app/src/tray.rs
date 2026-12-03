//! Native System Tray (Windows) and Menu Bar (macOS) icon & background seeding menu for `LocalPeer`.
//!
//! Why native `tray-icon` (MIT OR Apache-2.0):
//! Creators want their P2P channel to stay online 24/7 even after closing the browser tab.
//! - On Windows, `tray-icon` uses native Win32 `Shell_NotifyIconW` on a dedicated thread.
//! - On macOS, AppKit (`NSStatusItem` + `NSApplicationDelegate`) MUST run on the main thread,
//!   which also lets `LocalPeer.app` receive native `localpeer://` URLs (`application:openURLs:`)
//!   and reopen the browser when the user re-clicks `LocalPeer.app` in Applications / Spotlight.

use tokio::sync::watch;

/// Configuration passed into the native system tray / menu bar controller.
///
/// Why `allow(dead_code)` on non-Windows/macOS targets: Linux uses a zero-GTK no-op
/// `spawn_system_tray` stub so headless servers and Linux CI require no desktop GTK libraries.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
pub struct TrayConfig {
    pub base_url: String,
    pub handle: String,
    pub shutdown_tx: watch::Sender<bool>,
    pub shutdown_rx: watch::Receiver<bool>,
}

/// Spawn the native System Tray icon & Win32 message pump on a dedicated OS thread (Windows).
/// Returns the `JoinHandle` so `main` can join it during graceful shutdown, dropping the tray
/// icon cleanly from the taskbar without leaving a stale ghost icon (`W3-P0-6`).
#[cfg(target_os = "windows")]
pub fn spawn_system_tray(
    cfg: TrayConfig,
    open_browser_fn: fn(&str),
) -> Option<std::thread::JoinHandle<()>> {
    Some(std::thread::spawn(move || {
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
    }))
}

/// Run the native macOS Menu Bar icon, `localpeer://` URL delegate, and AppKit event pump
/// on the main thread until shutdown is signaled (Menu Bar Quit, Web UI Quit, or Ctrl+C).
#[cfg(target_os = "macos")]
pub fn run_macos_menu_bar_loop(cfg: TrayConfig, open_browser_fn: fn(&str)) {
    use std::time::Duration;

    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::ProtocolObject;
    use objc2::{DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSEventMask,
    };
    use objc2_foundation::{NSArray, NSDate, NSDefaultRunLoopMode, NSObject, NSObjectProtocol, NSURL};
    use tray_icon::TrayIconBuilder;
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};

    struct DelegateIvars {
        base_url: String,
        open_browser_fn: fn(&str),
    }

    define_class!(
        // SAFETY: `LocalPeerAppDelegate` subclasses `NSObject` on the main thread and only
        // implements optional `NSApplicationDelegate` callbacks for `localpeer://` URLs and reopen.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = DelegateIvars]
        struct LocalPeerAppDelegate;

        unsafe impl NSObjectProtocol for LocalPeerAppDelegate {}

        unsafe impl NSApplicationDelegate for LocalPeerAppDelegate {
            #[allow(non_snake_case)]
            #[unsafe(method(application:openURLs:))]
            fn application_openURLs(&self, _application: &NSApplication, urls: &NSArray<NSURL>) {
                let ivars = self.ivars();
                for url in urls.iter() {
                    if let Some(raw) = url.absoluteString()
                        && let Some((kind, target)) =
                            localpeer_app::parse_localpeer_uri(&raw.to_string())
                    {
                        let target_url = format!("{}/?{kind}={target}", ivars.base_url);
                        (ivars.open_browser_fn)(&target_url);
                    }
                }
            }

            #[allow(non_snake_case)]
            #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
            fn applicationShouldHandleReopen_hasVisibleWindows(
                &self,
                _sender: &NSApplication,
                _has_visible_windows: bool,
            ) -> bool {
                let ivars = self.ivars();
                (ivars.open_browser_fn)(&ivars.base_url);
                true
            }
        }
    );

    impl LocalPeerAppDelegate {
        fn new(
            mtm: MainThreadMarker,
            base_url: String,
            open_browser_fn: fn(&str),
        ) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(DelegateIvars {
                base_url,
                open_browser_fn,
            });
            // SAFETY: Standard `-[NSObject init]` on freshly allocated subclass.
            unsafe { msg_send![super(this), init] }
        }
    }

    // Allow headless CI / SSH runs to opt out of AppKit menu bar cleanly.
    let tray_disabled = std::env::var_os("LOCALPEER_NO_TRAY").is_some();
    let Some(mtm) = MainThreadMarker::new() else {
        wait_for_shutdown_blocking(&cfg.shutdown_rx);
        return;
    };
    if tray_disabled {
        wait_for_shutdown_blocking(&cfg.shutdown_rx);
        return;
    }

    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let delegate = LocalPeerAppDelegate::new(mtm, cfg.base_url.clone(), open_browser_fn);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.finishLaunching();

    let Ok(icon) = build_localpeer_tray_icon() else {
        app.setDelegate(None);
        wait_for_shutdown_blocking(&cfg.shutdown_rx);
        return;
    };

    let item_open = MenuItem::new("Open LocalPeer", true, None);
    let item_studio = MenuItem::new("Open LocalPeer Studio", true, None);
    let item_live = MenuItem::new("Go Live (OBS / Browser)", true, None);
    let item_autostart = CheckMenuItem::new(
        "Start at Login (Keep Seeding)",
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
        Err(_) => {
            app.setDelegate(None);
            wait_for_shutdown_blocking(&cfg.shutdown_rx);
            return;
        }
    };

    let open_id = item_open.id().clone();
    let studio_id = item_studio.id().clone();
    let live_id = item_live.id().clone();
    let autostart_id = item_autostart.id().clone();
    let quit_id = item_quit.id().clone();
    let menu_rx = MenuEvent::receiver();

    // Pump AppKit events in 50ms slices so Ctrl+C and Web UI shutdown exit promptly.
    while !*cfg.shutdown_rx.borrow() {
        autoreleasepool(|_| {
            let until = NSDate::dateWithTimeIntervalSinceNow(0.05);
            // SAFETY: `NSDefaultRunLoopMode` is an immutable AppKit/Foundation static constant.
            let mode = unsafe { NSDefaultRunLoopMode };
            if let Some(ev) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&until),
                mode,
                true,
            ) {
                app.sendEvent(&ev);
            }
        });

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
                break;
            }
        }
    }

    drop(_tray);
    app.setDelegate(None);
    let _ = Duration::from_millis(0);
}

#[cfg(target_os = "macos")]
fn wait_for_shutdown_blocking(shutdown_rx: &watch::Receiver<bool>) {
    while !*shutdown_rx.borrow() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Procedurally draw LocalPeer's 32x32 Obsidian/Cyan/Emerald emblem (zero external .ico dependency).
#[cfg(any(target_os = "windows", target_os = "macos"))]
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

/// Graceful no-op tray stub on Linux/other targets (keeps Linux CI zero-GTK-dependency).
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn spawn_system_tray(
    _cfg: TrayConfig,
    _open_browser_fn: fn(&str),
) -> Option<std::thread::JoinHandle<()>> {
    None
}

# Contributing to LocalPeer

Thank you for helping build **LocalPeer** — a 100% open-source (`MIT OR Apache-2.0`), zero-server peer-to-peer creator media app, Studio, and 24/7 seedbox!

---

## Non-Negotiable Project Invariants

Before opening a Pull Request, please review our core engineering rules:

1. **Permissive Dual License Only (`MIT OR Apache-2.0`):**
   Every crate, asset, and icon added to this repository must be compatible with `MIT OR Apache-2.0`. Do not add GPL/AGPL crates or copy code from GPL/AGPL projects.
2. **Zero-Server / Zero-Ban Architecture:**
   Never introduce mandatory central servers, central user registries, global ban lists, or account-suspension switches. Moderation is strictly client-side (advisory labels, viewer mute lists, micro-PoW for unknown keys) or thread-scoped (`ThreadModerationList`).
3. **Strict Offline Google / YouTube Quarantine:**
   Never require a live Google/YouTube login, embed Google OAuth client IDs/secrets, or call authenticated `googleapis.com` endpoints in code, tests, or CI. All bridge/sync tests MUST run 100% offline against `crates/mock-youtube` and local `127.0.0.1` servers.
4. **Clean-Room Originality:**
   Do not copy YouTube CSS, HTML templates, proprietary SVG icons, or `#FF0000` red play-button trade dress. Keep LocalPeer's Obsidian/Cyan/Emerald identity and clean-room icons.

---

## Development Setup (Rust `1.91+`)

```bash
git clone https://github.com/ricafort/LocalPeer.git
cd LocalPeer

# Run the desktop Studio & Viewer shell locally (opens http://127.0.0.1:4780)
cargo run -p localpeer-app

# Run the headless 24/7 seedbox / MCP daemon
cargo run -p localpeerd -- --help
```

### Mandatory Verification Gates (Run Before Opening a PR)

```bash
cargo check --workspace
cargo check -p localpeer-proto --target wasm32-unknown-unknown
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## High-Impact Areas Looking for Contributors

- **macOS & Linux Native System Tray + Auto-Start** (`apps/localpeer-app/src/tray.rs`)
- **Mobile Companion / Tauri v2 iOS & Android Packaging**
- **24/7 Home Server App Store Packages** (Umbrel, CasaOS / ZimaOS, Start9, TrueNAS, Synology Docker templates)
- **Local Whisper & FFmpeg Hardware Encoder Profiles** (Apple VideoToolbox, Intel Arc / Quick Sync, AMD VCN, NVIDIA NVENC)
- **Internationalization (i18n)** for Studio & Viewer UI

---

## Brand & Trademark Notice

While LocalPeer's source code is freely licensed under **`MIT OR Apache-2.0`**, the **LocalPeer** name, logo emblem, and official release channels (`https://github.com/ricafort/LocalPeer` and `https://ricafort.github.io/LocalPeer`) remain trademarks of the project creator. Forks are always welcome under the license, provided they clearly distinguish their name and branding from official LocalPeer releases.

---

## Support the Project

If LocalPeer helps protect your channel or powers your home seedbox, consider sponsoring development via the **`♥ Sponsor`** button at the top of the GitHub repository!

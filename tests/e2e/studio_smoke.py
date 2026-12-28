#!/usr/bin/env python3
"""100% Offline Playwright Browser E2E Smoke Suite for LocalPeer v0.8.0.

Why this script exists:
Rust API tests validate backend invariants, while real Chromium verification catches
ES-module import errors, strict CSP regressions, DOM wiring mistakes, F5 hash persistence,
and end-to-end `irpc 1.0` remote seedbox control over `LOCALPEER_RPC_ALPN`.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import List, Optional

from playwright.sync_api import sync_playwright


def default_binary(name: str) -> Path:
    repo_root = Path(__file__).resolve().parents[2]
    suffix = ".exe" if os.name == "nt" else ""
    return repo_root / "target" / "debug" / f"{name}{suffix}"


class LogCollector:
    """Reads a subprocess stdout stream on a daemon thread without blocking or deadlocking."""

    def __init__(self, proc: subprocess.Popen[str]) -> None:
        self.lines: List[str] = []
        self._lock = threading.Lock()
        self._thread = threading.Thread(target=self._pump, args=(proc,), daemon=True)
        self._thread.start()

    def _pump(self, proc: subprocess.Popen[str]) -> None:
        assert proc.stdout is not None
        for line in proc.stdout:
            with self._lock:
                self.lines.append(line.rstrip("\r\n"))

    def wait_for_regex(self, pattern: str, timeout_s: float = 20.0) -> str:
        compiled = re.compile(pattern)
        deadline = time.monotonic() + timeout_s
        while time.monotonic() < deadline:
            with self._lock:
                for line in self.lines:
                    m = compiled.search(line)
                    if m:
                        return m.group(1)
            time.sleep(0.05)
        with self._lock:
            snapshot = "\n".join(self.lines[-40:])
        raise RuntimeError(f"Timed out waiting for /{pattern}/. Recent output:\n{snapshot}")

    def dump(self) -> str:
        with self._lock:
            return "\n".join(self.lines)


def terminate_process(proc: Optional[subprocess.Popen[str]]) -> None:
    if proc is None or proc.poll() is not None:
        return
    try:
        proc.terminate()
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5)


def run_smoke(app_bin: Path, daemon_bin: Path) -> None:
    if not app_bin.exists():
        raise FileNotFoundError(f"Missing app binary: {app_bin}")
    if not daemon_bin.exists():
        raise FileNotFoundError(f"Missing daemon binary: {daemon_bin}")

    studio_tmp = tempfile.TemporaryDirectory(prefix="lp_e2e_studio_")
    seedbox_tmp = tempfile.TemporaryDirectory(prefix="lp_e2e_seedbox_")
    app_proc: Optional[subprocess.Popen[str]] = None
    seedbox_proc: Optional[subprocess.Popen[str]] = None

    try:
        # 1. Start localpeer-app offline, headless, with no OS tray or protocol edits.
        app_proc = subprocess.Popen(
            [
                str(app_bin),
                "--offline",
                "--no-tray",
                "--no-browser",
                "--no-register-protocol",
                "--port",
                "0",
                "--data-dir",
                studio_tmp.name,
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        app_logs = LogCollector(app_proc)
        base_url = app_logs.wait_for_regex(r"running at (http://127\.0\.0\.1:\d+)")
        studio_channel_id = app_logs.wait_for_regex(r"ChannelId:\s+([0-9a-f]{64})")
        print(f"[e2e] localpeer-app ready: {base_url} (channel={studio_channel_id[:12]}...)")

        # 2. Initialize seedbox vault, authorize Studio as SeedboxMirror, and start offline.
        subprocess.run(
            [str(daemon_bin), "--vault", seedbox_tmp.name, "--slug", "e2ebox", "init"],
            check=True,
            capture_output=True,
            text=True,
        )
        subprocess.run(
            [
                str(daemon_bin),
                "--vault",
                seedbox_tmp.name,
                "--slug",
                "e2ebox",
                "device-sync",
                "authorize",
                "--device-key",
                studio_channel_id,
                "--name",
                "E2E Studio",
                "--role",
                "seedbox",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        seedbox_proc = subprocess.Popen(
            [
                str(daemon_bin),
                "--vault",
                seedbox_tmp.name,
                "--slug",
                "e2ebox",
                "start",
                "--offline",
                "--http-port",
                "0",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        seedbox_logs = LogCollector(seedbox_proc)
        seedbox_ticket = seedbox_logs.wait_for_regex(r"Peer Ticket:\s*(\{.*\})")
        print(f"[e2e] localpeerd seedbox ready (ticket len={len(seedbox_ticket)})")

        # 3. Drive real headless Chromium across ES modules, CSP, routing, bandwidth cap & irpc.
        page_errors: List[str] = []
        console_errors: List[str] = []
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=True)
            context = browser.new_context(viewport={"width": 1280, "height": 900})
            page = context.new_page()
            page.on("pageerror", lambda err: page_errors.append(str(err)))
            page.on(
                "console",
                lambda msg: console_errors.append(msg.text) if msg.type == "error" else None,
            )

            try:
                # Check 1: Boot, strict CSP, zero inline onclick=, native ES module loaded cleanly.
                page.goto(base_url, wait_until="domcontentloaded")
                page.wait_for_function(
                    "() => (document.getElementById('studio-side-handle')?.textContent || '').includes('@creator#')",
                    timeout=15000,
                )
                inline_onclick_count = page.locator("[onclick]").count()
                assert inline_onclick_count == 0, f"Found {inline_onclick_count} inline onclick elements"
                module_src = page.locator("script[type='module']").get_attribute("src")
                assert module_src == "/assets/app.js", f"Unexpected module script src: {module_src}"
                print("[e2e] Check 1 passed: ES modules loaded with 0 inline onclick handlers")

                # Check 2: Navigation across Viewer + Studio and F5 reload hash persistence.
                page.click("button.nav-btn[data-tab='subscriptions']")
                page.wait_for_selector("#tab-subscriptions.active")
                page.click("button.nav-btn[data-tab='playlists']")
                page.wait_for_selector("#tab-playlists.active")
                page.click("#btn-enter-studio")
                page.wait_for_selector("#tab-dashboard.active")
                page.click("button.nav-btn[data-tab='settings']")
                page.wait_for_selector("#tab-settings.active")
                assert page.evaluate("() => window.location.hash") == "#studio/customization"
                page.reload(wait_until="domcontentloaded")
                page.wait_for_selector("#tab-settings.active", timeout=15000)
                print("[e2e] Check 2 passed: navigation + F5 reload persistence")

                # Check 3: Home-ISP upload bandwidth cap persists across reload.
                page.fill("#vault-upload-mbps", "15")
                page.click("#btn-save-bandwidth")
                page.wait_for_function(
                    "() => (document.getElementById('bandwidth-action-status')?.textContent || '').includes('15 Mbps')",
                    timeout=10000,
                )
                page.reload(wait_until="domcontentloaded")
                page.wait_for_selector("#tab-settings.active", timeout=15000)
                page.wait_for_function(
                    "() => document.getElementById('vault-upload-mbps')?.value === '15'",
                    timeout=10000,
                )
                print("[e2e] Check 3 passed: upload bandwidth cap persisted (15 Mbps)")

                # Check 4: Live irpc 1.0 remote seedbox control over LOCALPEER_RPC_ALPN.
                page.fill("#seedbox-target-input", seedbox_ticket)
                page.click("#btn-seedbox-rpc-status")
                page.wait_for_function(
                    "() => (document.getElementById('seedbox-rpc-status-box')?.textContent || '').includes('@e2ebox#')",
                    timeout=15000,
                )
                page.fill("#seedbox-rpc-budget-gb", "4")
                page.fill("#seedbox-rpc-upload-mbps", "9")
                page.click("#btn-seedbox-rpc-apply")
                page.wait_for_function(
                    "() => (document.getElementById('seedbox-rpc-action-status')?.textContent || '').includes('9 Mbps')",
                    timeout=15000,
                )
                page.click("#btn-seedbox-rpc-status")
                page.wait_for_function(
                    "() => { const t = document.getElementById('seedbox-rpc-status-box')?.textContent || ''; return t.includes('9 Mbps (9000 kbps)') && t.includes('budget 4 GiB'); }",
                    timeout=15000,
                )
                print("[e2e] Check 4 passed: live irpc 1.0 remote seedbox status & settings applied")

                # Check 5: Zero-Install Web Links persistence + Upload modal open/close.
                page.fill("#zero-install-base-url", "https://videos.example.org")
                page.click("#btn-save-zero-install-url")
                page.wait_for_function(
                    "() => (document.getElementById('zero-install-status')?.textContent || '').includes('Saved!')",
                    timeout=10000,
                )
                page.reload(wait_until="domcontentloaded")
                page.wait_for_selector("#tab-settings.active", timeout=15000)
                page.wait_for_function(
                    "() => document.getElementById('zero-install-base-url')?.value === 'https://videos.example.org'",
                    timeout=10000,
                )
                page.click("#btn-open-upload")
                page.wait_for_selector("#upload-modal.open", timeout=10000)
                page.click("#btn-close-modal")
                page.wait_for_function(
                    "() => !document.getElementById('upload-modal')?.classList.contains('open')",
                    timeout=10000,
                )
                print("[e2e] Check 5 passed: Zero-Install Web URL persisted & upload modal toggled")

                # Check 6: Publish offline post + Watch Player + Comment + Like.
                pub = page.evaluate(
                    """async () => {
                        const r = await fetch('/api/posts/publish', {
                            method: 'POST',
                            headers: { 'Content-Type': 'application/json' },
                            body: JSON.stringify({
                                title: 'E2E Smoke Post',
                                body_md: 'Hello from Playwright E2E! 00:05',
                                tags: ['e2e'],
                            }),
                        });
                        if (!r.ok) throw new Error(await r.text());
                        return await r.json();
                    }"""
                )
                assert pub.get("slug"), f"Expected published slug, got: {pub}"
                page.goto(
                    f"{base_url}/#watch/{studio_channel_id}/{pub['blob']}",
                    wait_until="domcontentloaded",
                )
                page.reload(wait_until="domcontentloaded")
                page.wait_for_selector("#tab-viewer.active", timeout=15000)
                page.wait_for_function(
                    "() => (document.getElementById('now-playing-title')?.textContent || '').includes('E2E Smoke Post')",
                    timeout=15000,
                )
                page.fill("#comment-input", "Playwright comment works!")
                page.click("#btn-comment")
                page.wait_for_function(
                    "() => (document.getElementById('comments-list')?.textContent || '').includes('Playwright comment works!')",
                    timeout=15000,
                )
                page.click("#btn-like")
                page.wait_for_function(
                    "() => parseInt(document.getElementById('like-count')?.textContent || '0', 10) >= 1",
                    timeout=10000,
                )
                print("[e2e] Check 6 passed: post published, opened in Watch Player, commented & liked")

                # Check 7: Earn Hub multi-sponsor campaign creation.
                page.click("#btn-enter-studio")
                page.wait_for_selector("#tab-dashboard.active", timeout=10000)
                page.click("button.nav-btn[data-tab='earn']")
                page.wait_for_selector("#tab-earn.active", timeout=10000)
                page.fill("#sp-name", "OpenHardware Lab")
                page.fill("#sp-cta", "20% off Mini PCs")
                page.fill("#sp-url", "https://example.org/offer")
                page.fill("#sp-code", "LOCAL20")
                page.click("#btn-sponsor")
                page.wait_for_function(
                    "() => parseInt(document.getElementById('earn-kpi-sponsors')?.textContent || '0', 10) >= 1",
                    timeout=15000,
                )
                print("[e2e] Check 7 passed: Earn Hub sponsor campaign created")

                # Check 8: Playlists creation + reload persistence + Live Studio tab.
                page.click("#btn-exit-studio")
                page.wait_for_selector("#tab-discover.active", timeout=10000)
                page.click("button.nav-btn[data-tab='playlists']")
                page.wait_for_selector("#tab-playlists.active", timeout=10000)
                page.fill("#pl-new-title", "E2E Playlist")
                page.fill("#pl-new-desc", "Playwright smoke playlist")
                page.click("#btn-create-playlist")
                page.wait_for_function(
                    "() => (document.getElementById('playlists-container')?.textContent || '').includes('E2E Playlist')",
                    timeout=15000,
                )
                page.reload(wait_until="domcontentloaded")
                page.wait_for_selector("#tab-playlists.active", timeout=15000)
                page.wait_for_function(
                    "() => (document.getElementById('playlists-container')?.textContent || '').includes('E2E Playlist')",
                    timeout=15000,
                )
                page.click("#btn-enter-studio")
                page.click("button.nav-btn[data-tab='live-studio']")
                page.wait_for_selector("#tab-live-studio.active", timeout=10000)
                page.wait_for_function(
                    "() => (document.getElementById('live-studio-badge')?.textContent || '').trim().length > 0",
                    timeout=10000,
                )
                print("[e2e] Check 8 passed: playlist persisted across reload & Live Studio tab rendered")

                # Check 9: OS Keychain status badge & Live Studio low-latency chunk selector render cleanly.
                page.click("button.nav-btn[data-tab='live-studio']")
                page.wait_for_selector("#tab-live-studio.active", timeout=10000)
                page.wait_for_function(
                    "() => { const s = document.getElementById('live-chunk-ms'); return s && s.options.length >= 2 && s.value === '2000'; }",
                    timeout=10000,
                )
                page.click("button.nav-btn[data-tab='settings']")
                page.wait_for_selector("#tab-settings.active", timeout=10000)
                page.wait_for_function(
                    "() => (document.getElementById('identity-storage-badge')?.textContent || '').includes('File (0600 identity.key)')",
                    timeout=10000,
                )
                print("[e2e] Check 9 passed: OS Keychain storage badge & Live low-latency selector rendered")
            except Exception:
                if page_errors:
                    print(f"[e2e] page_errors: {page_errors}", file=sys.stderr)
                if console_errors:
                    print(f"[e2e] console_errors: {console_errors}", file=sys.stderr)
                raise
            finally:
                # Gracefully shut down localpeer-app with a same-origin browser fetch (satisfies CSRF guard).
                try:
                    page.evaluate("() => fetch('/api/shutdown', { method: 'POST' }).catch(() => {})")
                except Exception:
                    pass
                browser.close()

        assert not page_errors, f"Uncaught page errors detected: {page_errors}"
        assert not console_errors, f"Console errors detected: {console_errors}"
        print("[e2e] ALL CHECKS PASSED (0 page errors, 0 console errors)")
    finally:
        terminate_process(app_proc)
        terminate_process(seedbox_proc)
        studio_tmp.cleanup()
        seedbox_tmp.cleanup()


def main() -> None:
    parser = argparse.ArgumentParser(description="Offline Playwright E2E smoke suite for LocalPeer")
    parser.add_argument("--app-bin", type=Path, default=default_binary("localpeer-app"))
    parser.add_argument("--daemon-bin", type=Path, default=default_binary("localpeerd"))
    args = parser.parse_args()
    run_smoke(args.app_bin, args.daemon_bin)


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(f"[e2e] FAILED: {exc}", file=sys.stderr)
        sys.exit(1)

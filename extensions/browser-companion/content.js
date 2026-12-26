// LocalPeer Companion — Clean-Room Manifest V3 Content Script (v0.7.4)
// 1. Auto-detects explicit creator `localpeer:@handle#tag`, `localpeer://channel/<64-hex>`,
//    `localpeer://watch/<64-hex>/<64-hex>`, and `#watch/...` links in YouTube descriptions/bios.
// 2. Detects active, deleted, 404, age-gated, or terminated YouTube videos/channels and queries
//    strictly the user's local `127.0.0.1` LocalPeer daemon (zero central servers, zero telemetry).
// 3. Cross-browser Promise/callback wrappers ensure 100% Firefox MV3 + Chromium compatibility.
(function () {
  const BADGE_ID = "localpeer-companion-badge-wrap";
  const isFirefoxPromiseApi = typeof browser !== "undefined" && Boolean(browser?.runtime?.sendMessage);
  const extApi = isFirefoxPromiseApi ? browser : chrome;

  let lastUrl = "";
  let dismissedForUrl = "";
  let autoRedirectedForUrl = "";
  let navGeneration = 0;
  let pendingTimers = [];
  // Track whether an in-page YouTube SPA transition occurred; server-rendered `<head><meta>` tags
  // become stale after SPA navigation and must not be trusted for subsequent pages.
  let hasSpaNavigated = false;

  // Strictly match canonical LocalPeer bio/description markers without scraping unrelated text.
  const RE_LP_HANDLE = /\blocalpeer:(@[a-z0-9][a-z0-9._-]{0,47}#[a-z0-9]{4,12})\b/i;
  const RE_LP_WATCH = /\blocalpeer:\/\/watch\/([a-f0-9]{64})\/([a-f0-9]{64})\b/i;
  const RE_LP_PAGES_WATCH = /ricafort\.github\.io\/LocalPeer\/?#watch\/([a-f0-9]{64})\/([a-f0-9]{64})/i;
  const RE_LP_CHANNEL = /\blocalpeer:\/\/channel\/([a-f0-9]{64})\b/i;

  function storageGet(defaults) {
    try {
      if (isFirefoxPromiseApi) {
        return extApi.storage.local
          .get(defaults)
          .then((items) => ({ ...defaults, ...(items || {}) }))
          .catch(() => ({ ...defaults }));
      }
      return new Promise((resolve) => {
        try {
          extApi.storage.local.get(defaults, (items) => {
            if (extApi.runtime?.lastError) resolve({ ...defaults });
            else resolve({ ...defaults, ...(items || {}) });
          });
        } catch {
          resolve({ ...defaults });
        }
      });
    } catch {
      return Promise.resolve({ ...defaults });
    }
  }

  function sendRuntimeMessage(message) {
    if (!extApi?.runtime?.sendMessage) return Promise.resolve(null);
    try {
      if (isFirefoxPromiseApi) {
        return extApi.runtime.sendMessage(message).catch(() => null);
      }
      return new Promise((resolve) => {
        try {
          extApi.runtime.sendMessage(message, (res) => {
            if (extApi.runtime?.lastError) resolve(null);
            else resolve(res || null);
          });
        } catch {
          resolve(null);
        }
      });
    } catch {
      return Promise.resolve(null);
    }
  }

  function currentVideoTimestampSec() {
    const videoEl = document.querySelector("video");
    return videoEl && Number.isFinite(videoEl.currentTime) && videoEl.currentTime > 0
      ? Math.floor(videoEl.currentTime)
      : 0;
  }

  function withDynamicTimestamp(rawUrl) {
    try {
      const parsed = new URL(rawUrl);
      if (!parsed.searchParams.has("watch")) return rawUrl;
      const t = currentVideoTimestampSec();
      if (t > 0) parsed.searchParams.set("t", String(t));
      else parsed.searchParams.delete("t");
      return parsed.toString();
    } catch {
      return rawUrl;
    }
  }

  function scanPageForLocalPeerMarkers() {
    // Collect visible description/about text + anchor hrefs (capped for zero DOM jank).
    const chunks = [];
    const selectors = [
      "#description",
      "#description-inline-expander",
      "ytd-text-inline-expander",
      "#channel-tagline",
      "#about-container",
      "ytd-channel-about-metadata-renderer",
      "yt-description-preview-view-model",
    ];
    // Only inspect server-rendered `<meta name="description">` on initial document load (before SPA hops).
    if (!hasSpaNavigated) {
      selectors.push("meta[name='description']");
    }
    for (const sel of selectors) {
      document.querySelectorAll(sel).forEach((node) => {
        const txt = node.tagName === "META" ? node.content : node.innerText;
        if (txt) chunks.push(txt.slice(0, 8000));
      });
    }
    const anchorHrefs = [];
    document.querySelectorAll("a[href]").forEach((a) => {
      if (anchorHrefs.length < 200) {
        const href = a.getAttribute("href") || "";
        if (
          href.includes("localpeer") ||
          href.includes("LocalPeer") ||
          href.includes("ricafort.github.io")
        ) {
          anchorHrefs.push(href);
        }
      }
    });
    const combined = `${chunks.join("\n")}\n${anchorHrefs.join("\n")}`;

    let lp_watch = "";
    const wm = combined.match(RE_LP_WATCH) || combined.match(RE_LP_PAGES_WATCH);
    if (wm) lp_watch = `${wm[1].toLowerCase()}/${wm[2].toLowerCase()}`;

    let lp_channel = "";
    const cm = combined.match(RE_LP_CHANNEL);
    if (cm) lp_channel = cm[1].toLowerCase();

    let lp_handle = "";
    const hm = combined.match(RE_LP_HANDLE);
    if (hm) lp_handle = hm[1].toLowerCase();

    return { lp_watch, lp_channel, lp_handle };
  }

  function extractYouTubeContext() {
    const url = new URL(window.location.href);
    let v = url.searchParams.get("v") || "";
    const shortsMatch = url.pathname.match(/^\/shorts\/([A-Za-z0-9_-]{11})/);
    if (!v && shortsMatch) v = shortsMatch[1];

    let channel = "";
    const chanMatch = url.pathname.match(/^\/channel\/(UC[A-Za-z0-9_-]{20,})/);
    if (chanMatch) channel = chanMatch[1];
    // Avoid reading stale `<meta itemprop="channelId">` after YouTube SPA navigations.
    if (!channel && !hasSpaNavigated) {
      const metaChan = document.querySelector('meta[itemprop="channelId"]');
      if (metaChan?.content) channel = metaChan.content.trim();
    }

    let handle = "";
    const handleMatch = url.pathname.match(/^\/@([A-Za-z0-9._-]+)/);
    if (handleMatch) handle = handleMatch[1];

    const t = currentVideoTimestampSec();

    const bodyText = (document.body?.innerText || "").slice(0, 12000).toLowerCase();
    const looksUnavailable =
      bodyText.includes("this account has been terminated") ||
      bodyText.includes("this channel is not available") ||
      bodyText.includes("this channel does not exist") ||
      bodyText.includes("this video is no longer available") ||
      bodyText.includes("this video isn't available anymore") ||
      bodyText.includes("this video has been removed") ||
      bodyText.includes("video unavailable") ||
      bodyText.includes("sign in to confirm your age") ||
      document.title.toLowerCase().includes("404 not found");

    const markers = scanPageForLocalPeerMarkers();
    return { v, channel, handle, t, looksUnavailable, ...markers };
  }

  function removeBadge() {
    document.getElementById(BADGE_ID)?.remove();
  }

  function upsertBadge(text, targetUrl, highlight) {
    if (dismissedForUrl === window.location.href) return;

    let wrap = document.getElementById(BADGE_ID);
    let link;
    if (!wrap) {
      wrap = document.createElement("div");
      wrap.id = BADGE_ID;
      Object.assign(wrap.style, {
        position: "fixed",
        bottom: "20px",
        right: "20px",
        zIndex: "2147483647",
        display: "inline-flex",
        alignItems: "center",
        gap: "6px",
        borderRadius: "999px",
        padding: "4px 6px 4px 14px",
        fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', Inter, sans-serif",
        fontSize: "13px",
        fontWeight: "600",
        boxShadow: "0 10px 30px rgba(0, 0, 0, 0.45)",
      });

      link = document.createElement("a");
      link.id = `${BADGE_ID}-link`;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      Object.assign(link.style, {
        color: "inherit",
        textDecoration: "none",
        padding: "5px 4px",
      });
      // Dynamically refresh `&t=<currentTime>` at click/mousedown time so clicking after
      // watching for 5 minutes opens LocalPeer at the exact current second (`W4-P1-2`).
      const refreshLinkTimestamp = () => {
        if (link.dataset.baseUrl) {
          link.href = withDynamicTimestamp(link.dataset.baseUrl);
        }
      };
      link.addEventListener("mousedown", refreshLinkTimestamp);
      link.addEventListener("click", refreshLinkTimestamp);

      const closeBtn = document.createElement("button");
      closeBtn.type = "button";
      closeBtn.title = "Dismiss on this page";
      closeBtn.textContent = "×";
      Object.assign(closeBtn.style, {
        background: "transparent",
        border: "none",
        color: "inherit",
        cursor: "pointer",
        fontSize: "16px",
        lineHeight: "1",
        padding: "4px 8px",
        borderRadius: "999px",
        opacity: "0.8",
      });
      closeBtn.addEventListener("click", (e) => {
        e.preventDefault();
        e.stopPropagation();
        dismissedForUrl = window.location.href;
        removeBadge();
      });

      wrap.appendChild(link);
      wrap.appendChild(closeBtn);
      document.body.appendChild(wrap);
    } else {
      link = document.getElementById(`${BADGE_ID}-link`);
    }

    if (link) {
      link.dataset.baseUrl = targetUrl;
      link.href = withDynamicTimestamp(targetUrl);
      link.textContent = text;
    }

    if (highlight === "rescue") {
      wrap.style.background = "linear-gradient(135deg, #f59e0b, #10b981)";
      wrap.style.color = "#041019";
      wrap.style.border = "1px solid #f59e0b";
    } else if (highlight === "matched") {
      wrap.style.background = "linear-gradient(135deg, #22d3ee, #10b981)";
      wrap.style.color = "#041019";
      wrap.style.border = "1px solid #22d3ee";
    } else {
      wrap.style.background = "#0f172a";
      wrap.style.color = "#22d3ee";
      wrap.style.border = "1px solid #10b981";
    }
  }

  async function checkLocalPeer(expectedGen) {
    if (expectedGen !== navGeneration) return;
    const expectedHref = window.location.href;
    const ctx = extractYouTubeContext();
    const defaults = { autoRedirectOnRemoved: false, showOnlyOnMatch: false };
    const prefs = await storageGet(defaults);
    if (expectedGen !== navGeneration || window.location.href !== expectedHref) return;

    const res = await sendRuntimeMessage({ type: "LOCALPEER_RESOLVE_YOUTUBE", payload: ctx });
    // Discard stale responses if user already navigated to another video/channel.
    if (expectedGen !== navGeneration || window.location.href !== expectedHref) return;

    if (!res || res.offline) {
      removeBadge();
      return;
    }

    const targetUrl =
      res.watch_url || res.channel_url || res.app_url || "http://127.0.0.1:4780/";

    // Opt-in automatic Lifeboat rescue when a YouTube video/channel is deleted, 404, or terminated.
    if (
      ctx.looksUnavailable &&
      res.matched &&
      prefs.autoRedirectOnRemoved &&
      autoRedirectedForUrl !== expectedHref
    ) {
      autoRedirectedForUrl = expectedHref;
      window.location.assign(withDynamicTimestamp(targetUrl));
      return;
    }

    if (ctx.looksUnavailable) {
      const label = res.matched
        ? `Unavailable on YouTube — Watch ${res.creator_handle || "Archive"} in LocalPeer P2P`
        : "Removed / 404 — Recover in LocalPeer P2P";
      upsertBadge(label, targetUrl, "rescue");
    } else if (res.matched && res.match_kind === "video") {
      upsertBadge("Open Creator's Official LocalPeer Mirror", res.watch_url, "matched");
    } else if (res.matched && res.match_kind === "bio_handle") {
      upsertBadge(
        `Found ${res.creator_handle} — Open in LocalPeer P2P`,
        res.channel_url,
        "matched"
      );
    } else if (res.matched && res.match_kind === "channel") {
      upsertBadge(
        `Open ${res.creator_handle || "Channel"} in LocalPeer P2P`,
        res.channel_url,
        "matched"
      );
    } else if (prefs.showOnlyOnMatch) {
      removeBadge();
    } else {
      upsertBadge("Open LocalPeer P2P", targetUrl, "idle");
    }
  }

  function onNavigate() {
    if (window.location.href === lastUrl) return;
    if (lastUrl !== "") hasSpaNavigated = true;
    lastUrl = window.location.href;
    navGeneration += 1;
    const gen = navGeneration;
    // Cancel pending scan timers from the previous page so stale results never flash.
    for (const id of pendingTimers) clearTimeout(id);
    pendingTimers = [];
    // Allow YouTube SPA DOM + description/about metadata to settle before scanning.
    pendingTimers.push(setTimeout(() => checkLocalPeer(gen), 750));
    pendingTimers.push(setTimeout(() => checkLocalPeer(gen), 2200));
  }

  window.addEventListener("yt-navigate-finish", onNavigate);
  setInterval(onNavigate, 2000);
  onNavigate();
})();

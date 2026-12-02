// LocalPeer Companion — Clean-Room Manifest V3 Content Script (v0.3.0)
// 1. Auto-detects explicit creator `localpeer:@handle#tag`, `localpeer://channel/<64-hex>`,
//    `localpeer://watch/<64-hex>/<64-hex>`, and `#watch/...` links in YouTube descriptions/bios.
// 2. Detects active, deleted, 404, age-gated, or terminated YouTube videos/channels and queries
//    strictly the user's local `127.0.0.1` LocalPeer daemon (zero central servers, zero telemetry).
(function () {
  const BADGE_ID = "localpeer-companion-badge-wrap";
  const extApi = typeof browser !== "undefined" ? browser : chrome;

  let lastUrl = "";
  let dismissedForUrl = "";
  let autoRedirectedForUrl = "";

  // Strictly match canonical LocalPeer bio/description markers without scraping unrelated text.
  const RE_LP_HANDLE = /\blocalpeer:(@[a-z0-9][a-z0-9._-]{0,47}#[a-z0-9]{4,12})\b/i;
  const RE_LP_WATCH = /\blocalpeer:\/\/watch\/([a-f0-9]{64})\/([a-f0-9]{64})\b/i;
  const RE_LP_PAGES_WATCH = /ricafort\.github\.io\/LocalPeer\/?#watch\/([a-f0-9]{64})\/([a-f0-9]{64})/i;
  const RE_LP_CHANNEL = /\blocalpeer:\/\/channel\/([a-f0-9]{64})\b/i;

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
      "meta[name='description']",
    ];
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
    if (!channel) {
      const metaChan = document.querySelector('meta[itemprop="channelId"]');
      if (metaChan?.content) channel = metaChan.content.trim();
    }

    let handle = "";
    const handleMatch = url.pathname.match(/^\/@([A-Za-z0-9._-]+)/);
    if (handleMatch) handle = handleMatch[1];

    const videoEl = document.querySelector("video");
    const t =
      videoEl && Number.isFinite(videoEl.currentTime)
        ? Math.floor(videoEl.currentTime)
        : 0;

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
      link.href = targetUrl;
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

  function loadSettings(cb) {
    const defaults = { autoRedirectOnRemoved: false, showOnlyOnMatch: false };
    try {
      extApi.storage.local.get(defaults, (items) => cb({ ...defaults, ...(items || {}) }));
    } catch {
      cb(defaults);
    }
  }

  function checkLocalPeer() {
    const ctx = extractYouTubeContext();
    if (!extApi?.runtime?.sendMessage) return;

    loadSettings((prefs) => {
      extApi.runtime.sendMessage(
        { type: "LOCALPEER_RESOLVE_YOUTUBE", payload: ctx },
        (res) => {
          if (extApi.runtime.lastError || !res || res.offline) {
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
            autoRedirectedForUrl !== window.location.href
          ) {
            autoRedirectedForUrl = window.location.href;
            window.location.assign(targetUrl);
            return;
          }

          if (ctx.looksUnavailable) {
            const label = res.matched
              ? `Unavailable on YouTube — Watch ${res.creator_handle || "Archive"} in LocalPeer P2P`
              : "Removed / 404 — Recover in LocalPeer P2P";
            upsertBadge(label, targetUrl, "rescue");
          } else if (res.matched && res.match_kind === "video") {
            upsertBadge("Watch Ad-Free in LocalPeer P2P", res.watch_url, "matched");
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
      );
    });
  }

  function onNavigate() {
    if (window.location.href === lastUrl) return;
    lastUrl = window.location.href;
    // Allow YouTube SPA DOM + description/about metadata to settle before scanning.
    setTimeout(checkLocalPeer, 750);
    setTimeout(checkLocalPeer, 2200);
  }

  window.addEventListener("yt-navigate-finish", onNavigate);
  setInterval(onNavigate, 2000);
  onNavigate();
})();

// LocalPeer Companion — Clean-Room Manifest V3 Content Script
// Detects active or terminated YouTube videos/channels and queries strictly the user's local
// `127.0.0.1` LocalPeer daemon via `background.js` (zero central servers, zero telemetry).
(function () {
  const BADGE_ID = "localpeer-companion-badge";
  let lastUrl = "";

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
    const t = videoEl && Number.isFinite(videoEl.currentTime) ? Math.floor(videoEl.currentTime) : 0;

    const bodyText = (document.body?.innerText || "").toLowerCase();
    const looksTerminated =
      bodyText.includes("this account has been terminated") ||
      bodyText.includes("this channel is not available") ||
      bodyText.includes("this video is no longer available because the youtube account");

    return { v, channel, handle, t, looksTerminated };
  }

  function upsertBadge(text, targetUrl, highlight) {
    let el = document.getElementById(BADGE_ID);
    if (!el) {
      el = document.createElement("a");
      el.id = BADGE_ID;
      el.target = "_blank";
      el.rel = "noopener noreferrer";
      Object.assign(el.style, {
        position: "fixed",
        bottom: "20px",
        right: "20px",
        zIndex: "2147483647",
        padding: "10px 16px",
        borderRadius: "999px",
        fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
        fontSize: "13px",
        fontWeight: "600",
        textDecoration: "none",
        boxShadow: "0 10px 30px rgba(0, 0, 0, 0.45)",
      });
      document.body.appendChild(el);
    }

    el.href = targetUrl;
    el.textContent = text;
    if (highlight === "rescue") {
      el.style.background = "linear-gradient(135deg, #f59e0b, #10b981)";
      el.style.color = "#041019";
      el.style.border = "1px solid #f59e0b";
    } else if (highlight === "matched") {
      el.style.background = "linear-gradient(135deg, #22d3ee, #10b981)";
      el.style.color = "#041019";
      el.style.border = "1px solid #22d3ee";
    } else {
      el.style.background = "#0f172a";
      el.style.color = "#22d3ee";
      el.style.border = "1px solid #10b981";
    }
  }

  function removeBadge() {
    document.getElementById(BADGE_ID)?.remove();
  }

  function checkLocalPeer() {
    const ctx = extractYouTubeContext();
    if (!chrome?.runtime?.sendMessage) return;

    chrome.runtime.sendMessage(
      { type: "LOCALPEER_RESOLVE_YOUTUBE", payload: ctx },
      (res) => {
        if (chrome.runtime.lastError || !res || res.offline) {
          removeBadge();
          return;
        }
        const fallbackUrl = res.watch_url || res.channel_url || res.app_url || "http://127.0.0.1:4780/";
        if (ctx.looksTerminated) {
          const label = res.matched
            ? `Channel Removed — Watch ${res.creator_handle || "Archive"} in LocalPeer P2P`
            : "Channel Removed — Recover in LocalPeer P2P";
          upsertBadge(label, fallbackUrl, "rescue");
        } else if (res.matched && res.match_kind === "video") {
          upsertBadge("Watch Ad-Free in LocalPeer P2P", res.watch_url, "matched");
        } else if (res.matched && res.match_kind === "channel") {
          upsertBadge(
            `Open ${res.creator_handle || "Channel"} in LocalPeer P2P`,
            res.channel_url,
            "matched"
          );
        } else {
          upsertBadge("Open LocalPeer P2P", fallbackUrl, "idle");
        }
      }
    );
  }

  function onNavigate() {
    if (window.location.href === lastUrl) return;
    lastUrl = window.location.href;
    // Allow YouTube SPA DOM + metadata a short moment to settle before inspecting.
    setTimeout(checkLocalPeer, 700);
  }

  window.addEventListener("yt-navigate-finish", onNavigate);
  setInterval(onNavigate, 2000);
  onNavigate();
})();

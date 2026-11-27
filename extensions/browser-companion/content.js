// LocalPeer Companion — Clean-Room Manifest V3 Content Script
// Queries strictly loopback `127.0.0.1` (`localpeer-app` / `localpeerd`) with zero telemetry.
(function () {
  const LOOPBACK_API = "http://127.0.0.1:4780/api/status";
  const BADGE_ID = "localpeer-companion-badge";

  function injectBadge(text, targetUrl) {
    if (document.getElementById(BADGE_ID)) return;
    const el = document.createElement("a");
    el.id = BADGE_ID;
    el.href = targetUrl;
    el.target = "_blank";
    el.rel = "noopener noreferrer";
    el.textContent = text;
    Object.assign(el.style, {
      position: "fixed",
      bottom: "20px",
      right: "20px",
      zIndex: "2147483647",
      padding: "10px 16px",
      borderRadius: "999px",
      background: "#0f172a",
      color: "#22d3ee",
      border: "1px solid #10b981",
      fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
      fontSize: "13px",
      fontWeight: "600",
      textDecoration: "none",
      boxShadow: "0 10px 30px rgba(0, 0, 0, 0.45)",
    });
    document.body.appendChild(el);
  }

  async function checkLocalPeer() {
    try {
      const res = await fetch(LOOPBACK_API);
      if (!res.ok) return;
      const bodyText = (document.body?.innerText || "").toLowerCase();
      const looksTerminated =
        bodyText.includes("this account has been terminated") ||
        bodyText.includes("this channel is not available");

      if (looksTerminated) {
        injectBadge("Channel Removed — Recover in LocalPeer P2P", "http://127.0.0.1:4780/");
      } else {
        injectBadge("Switch to LocalPeer P2P", "http://127.0.0.1:4780/");
      }
    } catch {
      // Local daemon not running; stay completely silent.
    }
  }

  checkLocalPeer();
})();

// LocalPeer Companion — MV3 Popup Script (zero inline scripts for strict MV3 CSP)
(function () {
  const extApi = typeof browser !== "undefined" ? browser : chrome;
  const pill = document.getElementById("status-pill");
  const desc = document.getElementById("status-desc");
  const openBtn = document.getElementById("open-app-btn");
  const cbAuto = document.getElementById("opt-autoredirect");
  const cbOnly = document.getElementById("opt-onlymatch");

  const defaults = { autoRedirectOnRemoved: false, showOnlyOnMatch: false };

  // 1. Load & bind local-only preferences (stored strictly in browser local storage).
  extApi.storage.local.get(defaults, (items) => {
    const prefs = { ...defaults, ...(items || {}) };
    cbAuto.checked = Boolean(prefs.autoRedirectOnRemoved);
    cbOnly.checked = Boolean(prefs.showOnlyOnMatch);
  });

  cbAuto.addEventListener("change", () => {
    extApi.storage.local.set({ autoRedirectOnRemoved: cbAuto.checked });
  });
  cbOnly.addEventListener("change", () => {
    extApi.storage.local.set({ showOnlyOnMatch: cbOnly.checked });
  });

  // 2. Probe local 127.0.0.1:4780..4783 node health.
  extApi.runtime.sendMessage({ type: "LOCALPEER_HEALTH" }, (res) => {
    if (extApi.runtime.lastError || !res || !res.online) {
      pill.textContent = "○ Offline";
      pill.className = "pill off";
      desc.textContent =
        "LocalPeer Desktop is not running on 127.0.0.1:4780. Launch LocalPeer to enable 1-click P2P switching and Lifeboat recovery.";
      return;
    }
    pill.textContent = `● Online :${res.port}`;
    pill.className = "pill on";
    if (res.app_url) openBtn.href = res.app_url;
    if (res.handle) {
      desc.textContent = `Connected to your local LocalPeer node (${res.handle}) on 127.0.0.1:${res.port}. Zero central servers or telemetry.`;
    }
  });
})();

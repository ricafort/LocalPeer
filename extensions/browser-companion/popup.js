// LocalPeer Companion — MV3 Popup Script (zero inline scripts for strict MV3 CSP)
// Supports both Firefox MV3 Promise-based `browser.*` APIs and Chromium callback `chrome.*` APIs.
(function () {
  const isFirefoxPromiseApi = typeof browser !== "undefined" && Boolean(browser?.runtime?.sendMessage);
  const extApi = isFirefoxPromiseApi ? browser : chrome;
  const pill = document.getElementById("status-pill");
  const desc = document.getElementById("status-desc");
  const openBtn = document.getElementById("open-app-btn");
  const cbAuto = document.getElementById("opt-autoredirect");
  const cbOnly = document.getElementById("opt-onlymatch");

  const defaults = { autoRedirectOnRemoved: false, showOnlyOnMatch: false };

  function storageGet(defs) {
    try {
      if (isFirefoxPromiseApi) {
        return extApi.storage.local
          .get(defs)
          .then((items) => ({ ...defs, ...(items || {}) }))
          .catch(() => ({ ...defs }));
      }
      return new Promise((resolve) => {
        try {
          extApi.storage.local.get(defs, (items) => {
            if (extApi.runtime?.lastError) resolve({ ...defs });
            else resolve({ ...defs, ...(items || {}) });
          });
        } catch {
          resolve({ ...defs });
        }
      });
    } catch {
      return Promise.resolve({ ...defs });
    }
  }

  function storageSet(patch) {
    try {
      const maybePromise = extApi.storage.local.set(patch);
      if (maybePromise && typeof maybePromise.catch === "function") {
        maybePromise.catch(() => {});
      }
    } catch {}
  }

  function sendRuntimeMessage(message) {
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

  // 1. Load & bind local-only preferences (stored strictly in browser local storage).
  storageGet(defaults).then((prefs) => {
    cbAuto.checked = Boolean(prefs.autoRedirectOnRemoved);
    cbOnly.checked = Boolean(prefs.showOnlyOnMatch);
  });

  cbAuto.addEventListener("change", () => {
    storageSet({ autoRedirectOnRemoved: cbAuto.checked });
  });
  cbOnly.addEventListener("change", () => {
    storageSet({ showOnlyOnMatch: cbOnly.checked });
  });

  // 2. Probe local 127.0.0.1:4780..4795 node health.
  sendRuntimeMessage({ type: "LOCALPEER_HEALTH" }).then((res) => {
    if (!res || !res.online) {
      pill.textContent = "○ Offline";
      pill.className = "pill off";
      desc.textContent =
        "LocalPeer Desktop is not running on 127.0.0.1:4780..4795. Launch LocalPeer to enable 1-click P2P switching and Lifeboat recovery.";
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

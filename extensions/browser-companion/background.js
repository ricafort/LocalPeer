// LocalPeer Companion — MV3 Background Service Worker (Chrome / Brave / Edge / Firefox)
// Routes strictly read-only probes to the user's loopback LocalPeer desktop node
// (ports 4780..4795) with zero central servers, zero YouTube API calls, and zero telemetry.

const CANDIDATE_PORTS = Array.from({ length: 16 }, (_, i) => 4780 + i);
let cachedPort = 4780;

const isFirefoxPromiseApi = typeof browser !== "undefined" && Boolean(browser?.runtime?.onMessage);
const extApi = isFirefoxPromiseApi ? browser : chrome;

async function fetchJsonWithTimeout(url, timeoutMs = 1000) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const res = await fetch(url, { signal: ctrl.signal });
    clearTimeout(timer);
    if (!res.ok) return null;
    return await res.json();
  } catch {
    clearTimeout(timer);
    return null;
  }
}

async function queryLoopbackResolve(port, params) {
  const qs = new URLSearchParams();
  if (params.v) qs.set("v", params.v);
  if (params.channel) qs.set("channel", params.channel);
  if (params.handle) qs.set("handle", params.handle);
  if (params.t && params.t > 0) qs.set("t", String(params.t));
  if (params.lp_handle) qs.set("lp_handle", params.lp_handle);
  if (params.lp_channel) qs.set("lp_channel", params.lp_channel);
  if (params.lp_watch) qs.set("lp_watch", params.lp_watch);

  const data = await fetchJsonWithTimeout(
    `http://127.0.0.1:${port}/api/resolve-youtube?${qs.toString()}`
  );
  // Require expected LocalPeer response shape so unrelated local servers on 478x are skipped.
  if (!data || typeof data.matched !== "boolean") return null;
  cachedPort = port;
  return { port, ...data };
}

async function resolveOnLocalPeer(params) {
  const ordered = [cachedPort, ...CANDIDATE_PORTS.filter((p) => p !== cachedPort)];
  for (const port of ordered) {
    const result = await queryLoopbackResolve(port, params);
    if (result) return result;
  }
  return { offline: true };
}

async function probeLocalPeerHealth() {
  const ordered = [cachedPort, ...CANDIDATE_PORTS.filter((p) => p !== cachedPort)];
  for (const port of ordered) {
    const data = await fetchJsonWithTimeout(`http://127.0.0.1:${port}/api/health`);
    // Verify `channel_id` (64-char hex) so unrelated services returning HTTP 200 are never misidentified.
    if (
      data &&
      data.ok !== false &&
      typeof data.channel_id === "string" &&
      /^[a-f0-9]{64}$/i.test(data.channel_id)
    ) {
      cachedPort = port;
      return { online: true, port, app_url: `http://127.0.0.1:${port}/`, ...data };
    }
  }
  return { online: false, app_url: "http://127.0.0.1:4780/" };
}

// Dual-compatible MV3 message handler: returns a Promise directly on Firefox (`browser.*`),
// and uses `sendResponse` + `return true` on Chromium (`chrome.*`).
extApi.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  let promise = null;
  if (msg?.type === "LOCALPEER_RESOLVE_YOUTUBE") {
    promise = resolveOnLocalPeer(msg.payload || {});
  } else if (msg?.type === "LOCALPEER_HEALTH") {
    promise = probeLocalPeerHealth();
  }
  if (!promise) return false;

  if (isFirefoxPromiseApi) {
    return promise;
  }
  promise
    .then(sendResponse)
    .catch(() => sendResponse({ offline: true, online: false }));
  return true;
});

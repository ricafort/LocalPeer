// LocalPeer Companion — MV3 Background Service Worker (Chrome / Brave / Edge / Firefox)
// Routes strictly read-only probes to the user's loopback LocalPeer desktop node
// (ports 4780..4783) with zero central servers, zero YouTube API calls, and zero telemetry.

const CANDIDATE_PORTS = [4780, 4781, 4782, 4783];
let cachedPort = 4780;

const extApi = typeof browser !== "undefined" ? browser : chrome;

async function fetchJsonWithTimeout(url, timeoutMs = 1200) {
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
  if (!data) return null;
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
    if (data && data.ok !== false) {
      cachedPort = port;
      return { online: true, port, app_url: `http://127.0.0.1:${port}/`, ...data };
    }
  }
  return { online: false, app_url: "http://127.0.0.1:4780/" };
}

extApi.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.type === "LOCALPEER_RESOLVE_YOUTUBE") {
    resolveOnLocalPeer(msg.payload || {}).then(sendResponse);
    return true;
  }
  if (msg?.type === "LOCALPEER_HEALTH") {
    probeLocalPeerHealth().then(sendResponse);
    return true;
  }
  return false;
});

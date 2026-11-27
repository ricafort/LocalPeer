// LocalPeer Companion — MV3 Background Service Worker
// Routes read-only YouTube video/channel resolution strictly to the user's loopback LocalPeer node
// (scanning ports 4780..4783) with zero remote servers and zero telemetry.

const CANDIDATE_PORTS = [4780, 4781, 4782, 4783];
let cachedPort = 4780;

async function queryLoopbackPort(port, params) {
  const qs = new URLSearchParams();
  if (params.v) qs.set("v", params.v);
  if (params.channel) qs.set("channel", params.channel);
  if (params.handle) qs.set("handle", params.handle);
  if (params.t && params.t > 0) qs.set("t", String(params.t));

  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 1200);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/api/resolve-youtube?${qs.toString()}`, {
      signal: ctrl.signal,
    });
    clearTimeout(timer);
    if (!res.ok) return null;
    const data = await res.json();
    cachedPort = port;
    return { port, ...data };
  } catch {
    clearTimeout(timer);
    return null;
  }
}

async function resolveOnLocalPeer(params) {
  const ordered = [cachedPort, ...CANDIDATE_PORTS.filter((p) => p !== cachedPort)];
  for (const port of ordered) {
    const result = await queryLoopbackPort(port, params);
    if (result) return result;
  }
  return { offline: true };
}

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.type === "LOCALPEER_RESOLVE_YOUTUBE") {
    resolveOnLocalPeer(msg.payload || {}).then(sendResponse);
    return true; // Keep message channel open for async response.
  }
  return false;
});

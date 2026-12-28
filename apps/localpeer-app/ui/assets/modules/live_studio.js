// Live Streaming Studio (OBS RTMP + Browser MediaRecorder + Live Viewer, Chat & SuperChats).

import { appState } from "./state.js";
import { escapeHtml, safeHref } from "./utils.js";

let activeLiveSession = null;
let browserCaptureStream = null;
let browserRecorder = null;
let browserSegSeq = 0;
let watchingLive = null;
let livePollInFlight = false;
let livePollTimer = null;
let liveEventSource = null;
let playedLiveSeqs = new Set();

// Continuous MSE live playback state (falls back cleanly to chunked `<video src>` if unsupported).
let mseMediaSource = null;
let mseSourceBuffer = null;
let mseObjectUrl = null;
let mseMimeType = null;
let mseFailed = false;
let mseQueue = [];
let mseAppending = false;
let mseEnqueuedSeqs = new Set();
let msePendingSegments = new Map();

function pickLiveRecorderMime() {
  if (typeof MediaRecorder === "undefined" || !MediaRecorder.isTypeSupported) return "";
  const candidates = [
    "video/webm;codecs=vp9,opus",
    "video/webm;codecs=vp8,opus",
    "video/webm",
    "video/mp4",
  ];
  return candidates.find((m) => MediaRecorder.isTypeSupported(m)) || "";
}

function resetMsePlayer() {
  if (liveEventSource) {
    liveEventSource.close();
    liveEventSource = null;
  }
  mseQueue = [];
  mseAppending = false;
  mseEnqueuedSeqs = new Set();
  msePendingSegments = new Map();
  mseFailed = false;
  mseMimeType = null;
  mseSourceBuffer = null;
  if (mseObjectUrl) {
    try { URL.revokeObjectURL(mseObjectUrl); } catch (_) {}
    mseObjectUrl = null;
  }
  mseMediaSource = null;
}

function detectMseMime(bytes) {
  // EBML header (`0x1A 0x45 0xDF 0xA3`) identifies WebM/Matroska; otherwise assume fMP4/CMAF.
  const isWebm = bytes.length >= 4 && bytes[0] === 0x1a && bytes[1] === 0x45 && bytes[2] === 0xdf && bytes[3] === 0xa3;
  const candidates = isWebm
    ? ["video/webm;codecs=vp9,opus", "video/webm;codecs=vp8,opus", "video/webm"]
    : ['video/mp4;codecs="avc1.42E01E,mp4a.40.2"', "video/mp4"];
  if (typeof MediaSource === "undefined" || !MediaSource.isTypeSupported) return null;
  return candidates.find((m) => MediaSource.isTypeSupported(m)) || null;
}

function drainMseQueue(lp) {
  if (!mseSourceBuffer || mseAppending || mseSourceBuffer.updating || !mseQueue.length) return;
  const nextBytes = mseQueue.shift();
  mseAppending = true;
  try {
    // Evict older buffered media beyond 30s so long livestreams stay memory-bounded.
    if (lp && mseSourceBuffer.buffered && mseSourceBuffer.buffered.length > 0 && lp.currentTime > 35) {
      const start = mseSourceBuffer.buffered.start(0);
      const cut = lp.currentTime - 30;
      if (cut > start + 2) {
        mseSourceBuffer.remove(start, cut);
        mseQueue.unshift(nextBytes);
        return;
      }
    }
    mseSourceBuffer.appendBuffer(nextBytes);
  } catch (_) {
    mseAppending = false;
    mseFailed = true;
  }
}

async function ensureMseInitialized(lp, mime) {
  if (mseMediaSource && mseSourceBuffer) return true;
  if (typeof MediaSource === "undefined" || !mime) return false;
  return new Promise((resolve) => {
    mseMimeType = mime;
    const ms = new MediaSource();
    mseMediaSource = ms;
    mseObjectUrl = URL.createObjectURL(ms);
    ms.addEventListener("sourceopen", () => {
      try {
        const sb = ms.addSourceBuffer(mime);
        sb.mode = "sequence";
        sb.addEventListener("updateend", () => {
          mseAppending = false;
          // Catch up to live edge if viewer drifts more than 4s behind.
          if (lp.buffered && lp.buffered.length > 0) {
            const liveEnd = lp.buffered.end(lp.buffered.length - 1);
            if (liveEnd - lp.currentTime > 4.0) {
              lp.currentTime = Math.max(0, liveEnd - 1.2);
            }
          }
          drainMseQueue(lp);
        });
        mseSourceBuffer = sb;
        resolve(true);
      } catch (_) {
        mseFailed = true;
        resolve(false);
      }
    }, { once: true });
    lp.src = mseObjectUrl;
    lp.play().catch(() => {});
  });
}

async function enqueueLiveSegment(seg, ended = false) {
  if (!seg || mseEnqueuedSeqs.has(seg.seq)) return;
  const lp = document.getElementById("live-player");
  const statusEl = document.getElementById("live-watch-status");
  const segPill = document.getElementById("live-watch-seg-pill");
  if (!lp) return;

  if (segPill) segPill.textContent = `Seg #${seg.seq}`;
  if (mseFailed || typeof MediaSource === "undefined") {
    if (!playedLiveSeqs.has(seg.seq)) {
      playedLiveSeqs.add(seg.seq);
      lp.src = seg.url;
      lp.play().catch(() => {});
    }
    if (statusEl) {
      statusEl.textContent = ended
        ? "Stream Ended — Saved as Permanent VOD Replay"
        : "Streaming Live over Verified P2P Chunks (Chunked)";
    }
    return;
  }

  msePendingSegments.set(seg.seq, seg);
  // Always ensure init segment (seq 0) is appended first when present.
  const ordered = Array.from(msePendingSegments.keys()).sort((a, b) => a - b);
  for (const seq of ordered) {
    if (mseEnqueuedSeqs.has(seq)) continue;
    const item = msePendingSegments.get(seq);
    mseEnqueuedSeqs.add(seq);
    try {
      const resp = await fetch(item.url);
      if (!resp.ok) continue;
      const bytes = new Uint8Array(await resp.arrayBuffer());
      const mime = mseMimeType || detectMseMime(bytes);
      const ok = await ensureMseInitialized(lp, mime);
      if (!ok) {
        mseFailed = true;
        lp.src = item.url;
        lp.play().catch(() => {});
        return;
      }
      mseQueue.push(bytes);
      playedLiveSeqs.add(seq);
      drainMseQueue(lp);
      if (statusEl) {
        statusEl.textContent = ended
          ? "Stream Ended — Saved as Permanent VOD Replay"
          : "Streaming Live · MSE Continuous (SSE Push)";
      }
    } catch (_) {
      mseFailed = true;
    }
  }
}

let deps = {
  setMode: () => {},
  switchTab: () => {},
  refresh: async () => {},
};

export function stopBrowserBroadcast() {
  if (browserRecorder && browserRecorder.state !== "inactive") browserRecorder.stop();
  browserRecorder = null;
  if (browserCaptureStream) browserCaptureStream.getTracks().forEach((t) => t.stop());
  browserCaptureStream = null;
  document.getElementById("live-preview").style.display = "none";
  document.getElementById("btn-live-stop-browser").style.display = "none";
}

async function startBrowserBroadcast(mode) {
  if (!activeLiveSession) {
    document.getElementById("live-start-status").textContent = "Click 'Start Live Session' first.";
    return;
  }
  try {
    stopBrowserBroadcast();
    browserCaptureStream = mode === "screen"
      ? await navigator.mediaDevices.getDisplayMedia({ video: true, audio: true })
      : await navigator.mediaDevices.getUserMedia({ video: true, audio: true });
    const preview = document.getElementById("live-preview");
    preview.srcObject = browserCaptureStream;
    preview.style.display = "block";
    document.getElementById("btn-live-stop-browser").style.display = "inline-block";

    const slug = activeLiveSession.slug;
    const chunkMs = Number(document.getElementById("live-chunk-ms")?.value) || 2000;
    const recMime = pickLiveRecorderMime();
    browserRecorder = recMime
      ? new MediaRecorder(browserCaptureStream, { mimeType: recMime })
      : new MediaRecorder(browserCaptureStream);
    browserRecorder.ondataavailable = async (ev) => {
      if (!ev.data || ev.data.size === 0) return;
      const seq = browserSegSeq++;
      const buf = await ev.data.arrayBuffer();
      const r = await fetch(`/api/live/ingest-segment?slug=${encodeURIComponent(slug)}&seq=${seq}&duration_ms=${chunkMs}`, {
        method: "POST",
        body: buf,
      });
      if (r.ok) {
        document.getElementById("live-seg-counter").textContent = `Segments: ${seq + 1}`;
      }
    };
    browserRecorder.start(chunkMs);
    document.getElementById("live-start-status").textContent = `Broadcasting live ${chunkMs / 1000}s P2P segments (${recMime || "default codec"})!`;
  } catch (err) {
    document.getElementById("live-start-status").textContent = "Capture canceled or blocked: " + err.message;
  }
}

async function pollLiveWatch() {
  if (!watchingLive || livePollInFlight) return;
  livePollInFlight = true;
  try {
    const targetLive = watchingLive;
    const [segRes, socRes] = await Promise.all([
      fetch(`/api/live/segments/${encodeURIComponent(targetLive.creator)}/${encodeURIComponent(targetLive.stream_slug)}`),
      fetch(`/api/social/${encodeURIComponent(targetLive.creator)}/${encodeURIComponent(targetLive.stream_slug)}`),
    ]);
    if (!watchingLive || watchingLive.stream_slug !== targetLive.stream_slug) return;
    if (segRes.ok) {
      const data = await segRes.json();
      const segs = data.segments || [];
      const latest = segs[segs.length - 1];
      const statusEl = document.getElementById("live-watch-status");
      if (latest) {
        if (mseFailed || !mseSourceBuffer) {
          // Ensure initial segment arrives even if SSE is unavailable or test bytes are synthetic.
          for (const seg of segs) enqueueLiveSegment(seg, !!data.ended);
        }
      } else {
        statusEl.textContent = "Waiting for broadcaster's first live segment...";
      }

      const viewersEl = document.getElementById("live-watch-viewers");
      if (viewersEl) {
        const meshTxt = data.mesh_seeders > 0 ? ` · ${data.mesh_seeders} mesh re-seeding` : "";
        viewersEl.textContent = `${data.online_viewers || 1} watching${meshTxt}`;
      }

      const tipLinksBox = document.getElementById("live-tip-links");
      if (tipLinksBox) {
        const links = data.payment_links || [];
        if (!links.length) {
          tipLinksBox.innerHTML = `<span class="muted" style="font-size:12px">Creator hasn't added a Ko-fi / Stripe / Lightning link yet (set in Studio → Customization).</span>`;
        } else {
          tipLinksBox.innerHTML = "";
          for (const p of links) {
            if (p.kind === "fiat") {
              const a = document.createElement("a");
              a.className = "btn sm";
              a.href = safeHref(p.value);
              a.target = "_blank";
              a.rel = "noopener noreferrer";
              a.textContent = `Tip via ${p.label} (0% Cut)`;
              tipLinksBox.appendChild(a);
            } else {
              const b = document.createElement("button");
              b.className = "btn secondary sm";
              b.textContent = `Copy ${p.label}`;
              b.onclick = () => {
                navigator.clipboard?.writeText(p.value);
                b.textContent = "Copied!";
                setTimeout(() => (b.textContent = `Copy ${p.label}`), 1500);
              };
              tipLinksBox.appendChild(b);
            }
          }
        }
      }

      const boostsBox = document.getElementById("live-boosts-box");
      boostsBox.innerHTML = (data.boosts || []).slice(0, 6).map((b) => {
        const tierCls = b.tier === "amber" ? "tier-amber" : b.tier === "emerald" ? "tier-emerald" : "tier-cyan";
        const amtColor = b.tier === "amber" ? "var(--amber)" : b.tier === "emerald" ? "var(--emerald)" : "var(--cyan)";
        return `
          <div class="boost-card ${tierCls}">
            <div><strong style="color:${amtColor}">★ ${escapeHtml(b.display_amount)}</strong> <span class="pill">${escapeHtml(b.payment_rail)} · Verified</span></div>
            <div style="margin-top:4px;font-size:13px">${escapeHtml(b.message)}</div>
          </div>
        `;
      }).join("");
    }
    if (socRes.ok) {
      const soc = await socRes.json();
      const list = document.getElementById("live-chat-list");
      const comments = (soc.comments || []).filter((c) => !c.hidden);
      if (!comments.length) {
        list.innerHTML = `<div class="muted">Live chat is quiet — say hello!</div>`;
      } else {
        list.innerHTML = "";
        for (const c of comments) {
          const row = document.createElement("div");
          row.style.cssText = "padding:6px 0;border-bottom:1px solid var(--border);font-size:13px;display:flex;justify-content:space-between;gap:8px;align-items:flex-start";
          row.innerHTML = `
            <div style="min-width:0;flex:1">
              ${c.pinned ? '<span class="badge pin" style="margin-left:0;margin-right:4px">Pinned</span>' : ""}
              <strong>${escapeHtml(c.author_handle)}</strong>: ${escapeHtml(c.body_md)}
            </div>
            ${soc.is_owner ? `<div style="display:flex;gap:4px;flex-shrink:0"><button class="btn secondary sm" style="padding:2px 6px;font-size:10.5px" data-lmod="pin">${c.pinned ? "Unpin" : "Pin"}</button><button class="btn secondary sm" style="padding:2px 6px;font-size:10.5px" data-lmod="hide">Hide</button></div>` : ""}
          `;
          row.querySelector('[data-lmod="pin"]')?.addEventListener("click", async () => {
            await fetch("/api/moderate", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ creation_slug: watchingLive.stream_slug, comment_id: c.comment_id, action: "pin" }) });
            pollLiveWatch();
          });
          row.querySelector('[data-lmod="hide"]')?.addEventListener("click", async () => {
            await fetch("/api/moderate", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ creation_slug: watchingLive.stream_slug, comment_id: c.comment_id, action: "hide" }) });
            pollLiveWatch();
          });
          list.appendChild(row);
        }
      }
    }
  } finally {
    livePollInFlight = false;
  }
}

export function openLiveWatch(stream) {
  if (appState.isStudioMode) deps.setMode(false);
  resetMsePlayer();
  watchingLive = stream;
  playedLiveSeqs = new Set();
  document.getElementById("live-watch-title").textContent = stream.title;
  document.getElementById("live-watch-creator").textContent = stream.creator_handle;
  deps.switchTab("live-watch");

  // Push-based SSE live segment feed (<50ms delivery latency).
  if (typeof EventSource !== "undefined") {
    const sseUrl = `/api/live/events/${encodeURIComponent(stream.creator)}/${encodeURIComponent(stream.stream_slug)}`;
    liveEventSource = new EventSource(sseUrl);
    liveEventSource.addEventListener("snapshot", (ev) => {
      try {
        const snap = JSON.parse(ev.data);
        for (const seg of snap.segments || []) enqueueLiveSegment(seg, !!snap.ended);
      } catch (_) {}
    });
    liveEventSource.addEventListener("segment", (ev) => {
      try {
        enqueueLiveSegment(JSON.parse(ev.data), false);
      } catch (_) {}
    });
    liveEventSource.addEventListener("ended", (ev) => {
      try {
        const data = JSON.parse(ev.data);
        const statusEl = document.getElementById("live-watch-status");
        if (statusEl) statusEl.textContent = "Stream Ended — Saved as Permanent VOD Replay";
        if (mseMediaSource && mseMediaSource.readyState === "open" && !mseAppending) {
          try { mseMediaSource.endOfStream(); } catch (_) {}
        }
        if (data?.url && mseFailed) enqueueLiveSegment(data, true);
      } catch (_) {}
    });
  }

  if (livePollTimer) clearInterval(livePollTimer);
  pollLiveWatch();
  livePollTimer = setInterval(() => {
    if (document.getElementById("tab-live-watch").classList.contains("active")) pollLiveWatch();
    else {
      clearInterval(livePollTimer);
      livePollTimer = null;
      resetMsePlayer();
    }
  }, 2200);
}

async function sendLiveChatMessage() {
  if (!watchingLive) return;
  const inp = document.getElementById("live-chat-input");
  const text = inp.value.trim();
  if (!text) return;
  const res = await fetch("/api/comment", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ creator: watchingLive.creator, slug: watchingLive.stream_slug, body_md: text }),
  });
  if (res.ok) {
    inp.value = "";
    pollLiveWatch();
  }
}

export async function refreshLiveStreams() {
  const res = await fetch("/api/live/streams");
  if (!res.ok) return;
  const data = await res.json();
  activeLiveSession = data.active_session || null;

  // Update OBS overlay URLs in Live Control Room.
  if (data.obs_overlay_url) {
    document.getElementById("live-obs-overlay-url").value = data.obs_overlay_url;
    document.getElementById("link-open-overlay").href = data.obs_overlay_url;
  }

  const badge = document.getElementById("live-studio-badge");
  const obsBox = document.getElementById("live-obs-box");
  const endBtn = document.getElementById("btn-live-end");
  if (activeLiveSession) {
    badge.textContent = `● LIVE (${activeLiveSession.segment_count} segs)`;
    badge.classList.add("online");
    obsBox.style.display = "block";
    endBtn.style.display = "inline-block";
    document.getElementById("live-rtmp-server").value = activeLiveSession.rtmp_server_url;
    document.getElementById("live-rtmp-key").value = activeLiveSession.stream_key;
    document.getElementById("live-seg-counter").textContent = `Segments: ${activeLiveSession.segment_count}`;
  } else {
    badge.textContent = "Offline";
    badge.classList.remove("online");
    obsBox.style.display = "none";
    endBtn.style.display = "none";
  }

  // Diff by stream signature first so unchanged live strips never rebuild or flicker.
  const strip = document.getElementById("live-now-strip");
  const active = (data.streams || []).filter((s) => !s.ended);
  const liveSig = active.map((s) => `${s.creator}/${s.stream_slug}:${s.segment_count}`).join("|");
  if (liveSig === appState.lastRenderedLiveSig) return;
  appState.lastRenderedLiveSig = liveSig;
  strip.innerHTML = "";
  if (!active.length) {
    strip.style.display = "none";
    return;
  }
  strip.style.display = "flex";
  for (const s of active) {
    const card = document.createElement("div");
    card.className = "live-card";
    card.innerHTML = `
      <span class="live-dot"></span>
      <div style="flex:1;min-width:0">
        <div><strong>${escapeHtml(s.title)}</strong> <span class="badge live">LIVE</span></div>
        <div class="muted">${escapeHtml(s.creator_handle)} · ${s.segment_count} P2P chunk(s)</div>
      </div>
      <button class="btn sm">Watch Live</button>
    `;
    card.addEventListener("click", () => openLiveWatch(s));
    strip.appendChild(card);
  }
}

export function initLiveStudio(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.getElementById("btn-live-start-rtmp").addEventListener("click", async () => {
    const title = document.getElementById("live-title").value.trim() || "LocalPeer Live Broadcast";
    const description_md = document.getElementById("live-desc").value.trim();
    const tags = document.getElementById("live-tags").value.split(",").map((t) => t.trim()).filter(Boolean);
    const simulcast_rtmp_url = document.getElementById("live-simulcast-url").value.trim() || null;
    const out = document.getElementById("live-start-status");
    out.textContent = "Starting P2P live session & local RTMP listener...";
    const res = await fetch("/api/live/start", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ title, description_md, tags, simulcast_rtmp_url, start_rtmp_listener: true }),
    });
    if (res.ok) {
      const info = await res.json();
      browserSegSeq = 0;
      out.textContent = info.rtmp_note;
      await refreshLiveStreams();
    } else {
      out.textContent = "Error: " + (await res.text());
    }
  });

  document.getElementById("btn-live-screen").addEventListener("click", () => startBrowserBroadcast("screen"));
  document.getElementById("btn-live-cam").addEventListener("click", () => startBrowserBroadcast("cam"));
  document.getElementById("btn-live-stop-browser").addEventListener("click", stopBrowserBroadcast);

  document.getElementById("btn-live-end").addEventListener("click", async () => {
    stopBrowserBroadcast();
    const slug = activeLiveSession?.slug || "";
    const out = document.getElementById("live-start-status");
    out.textContent = "Ending stream & archiving permanent BLAKE3 VOD replay...";
    const res = await fetch("/api/live/end", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ slug }),
    });
    if (res.ok) {
      const info = await res.json();
      out.textContent = info.vod_slug
        ? `Stream ended & published as permanent VOD replay (${info.vod_title})!`
        : "Live session ended.";
      await deps.refresh();
      await refreshLiveStreams();
    } else {
      out.textContent = "End stream error: " + (await res.text());
    }
  });

  document.getElementById("btn-copy-rtmp-server").addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("live-rtmp-server").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy Server"), 1400);
  });
  document.getElementById("btn-copy-rtmp-key").addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("live-rtmp-key").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy Stream Key"), 1400);
  });
  document.getElementById("btn-copy-overlay").addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("live-obs-overlay-url").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy"), 1400);
  });

  document.getElementById("btn-send-boost").addEventListener("click", async () => {
    const slug = activeLiveSession?.slug || appState.statusData?.creations?.[0]?.slug || "live-channel";
    const display_amount = document.getElementById("boost-amount").value.trim() || "5,000 sats";
    const payment_rail = document.getElementById("boost-rail").value;
    const message = document.getElementById("boost-msg").value.trim() || "Awesome zero-server P2P livestream!";
    const out = document.getElementById("boost-status");
    const res = await fetch("/api/live/boost", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ slug, display_amount, payment_rail, message }),
    });
    out.textContent = res.ok
      ? "Countersigned SuperChat sent to OBS Overlay & Live Chat!"
      : "Error: " + (await res.text());
    if (res.ok) document.getElementById("boost-msg").value = "";
  });

  document.getElementById("btn-live-chat-send").addEventListener("click", sendLiveChatMessage);
  document.getElementById("live-chat-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter") sendLiveChatMessage();
  });
  document.getElementById("btn-toggle-live-tip").addEventListener("click", () => {
    const box = document.getElementById("live-tip-drawer");
    box.style.display = box.style.display === "none" ? "block" : "none";
  });
  document.querySelectorAll(".live-tip-amt").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll(".live-tip-amt").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
    });
  });

  // Studio Hands-Free Donation Webhook controls.
  document.getElementById("btn-wh-gen").addEventListener("click", async () => {
    const out = document.getElementById("wh-status");
    const res = await fetch("/api/live/webhooks/config", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ generate_random: true }),
    });
    if (res.ok) {
      const info = await res.json();
      document.getElementById("wh-token-box").value = info.token;
      out.textContent = "Generated & saved webhook secret token! Paste it into Ko-fi or Stripe webhook settings.";
    } else {
      out.textContent = "Error: " + (await res.text());
    }
  });
  document.getElementById("btn-wh-save").addEventListener("click", async () => {
    const out = document.getElementById("wh-status");
    const token = document.getElementById("wh-token-box").value.trim();
    const res = await fetch("/api/live/webhooks/config", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ token }),
    });
    out.textContent = res.ok ? "Saved webhook secret token!" : "Error: " + (await res.text());
  });
  document.getElementById("btn-wh-test").addEventListener("click", async () => {
    const out = document.getElementById("wh-status");
    const token = document.getElementById("wh-token-box").value.trim();
    if (!token) { out.textContent = "Click 'Generate Secret' first."; return; }
    const slug = activeLiveSession?.slug || appState.statusData?.creations?.[0]?.slug || "live-channel";
    const res = await fetch("/api/webhooks/kofi", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        verification_token: token,
        from_name: "SupporterDemo",
        message: "Keep building sovereign P2P software!",
        amount: "25.00",
        currency: "USD",
        slug,
      }),
    });
    if (res.ok) {
      const info = await res.json();
      out.textContent = `Simulated Ko-fi webhook fired! Verified ${info.display_amount} (${info.tier} tier) sent to OBS Overlay & Live Chat.`;
    } else {
      out.textContent = "Webhook test failed: " + (await res.text());
    }
  });
}

// Cinema Watch Player: keyboard hotkeys, WebVTT caption reflow & sizing, Theater mode,
// Quality Switcher, 100% local Watch Visual Guard (`VULN-7`), Up Next / Playlist queue,
// Sponsor CTA rendering, threaded Comments, Likes/Dislikes, and Dispute submission.

import { appState } from "./state.js";
import {
  avatarInnerHtml,
  bindTimestampClicks,
  escapeHtml,
  fmtAgo,
  fmtBytes,
  fmtDuration,
  renderTextWithTimestamps,
  safeHref,
} from "./utils.js";

const video = document.getElementById("player");
const retryStreamBtn = document.getElementById("btn-retry-stream");
const CC_SIZE_CLASSES = ["cc-xs", "cc-sm", "cc-md", "cc-lg", "cc-xl"];

let currentCaptionSize = (() => {
  try {
    const saved = localStorage.getItem("localpeer_cc_size");
    return ["off", "xs", "sm", "md", "lg", "xl"].includes(saved) ? saved : "sm";
  } catch (_) { return "sm"; }
})();
let lastActiveCaptionSize = (() => {
  try {
    const saved = localStorage.getItem("localpeer_cc_last_on");
    return ["xs", "sm", "md", "lg", "xl"].includes(saved) ? saved : "sm";
  } catch (_) { return "sm"; }
})();

let activePlayerReadyLabel = "Progressive P2P stream ready (instant seek)";
let streamRetryCount = 0;
let showHiddenComments = false;
let loadCreationSeq = 0;
let visualGuardTimer = null;
const visualNsfwRevealedBlobs = new Set();
let visualGuardCanvas = null;

let deps = {
  applyModeChrome: () => {},
  switchTab: () => {},
  openChannelPage: () => {},
  refresh: async () => {},
  moderateComment: async () => {},
  toggleWatchLater: async () => {},
};

// Why toggle track.mode hidden -> showing on resize: Chromium/WebView2 caches the
// currently painted ::cue box until the cue changes or track.mode cycles, so a quick
// repaint pulse makes the new caption size take effect immediately while paused or playing.
function syncPlayerCaptionTracks() {
  const tracks = video.textTracks;
  if (!tracks) return;
  for (let i = 0; i < tracks.length; i++) {
    const tr = tracks[i];
    if (currentCaptionSize === "off") {
      tr.mode = "disabled";
    } else {
      tr.mode = "hidden";
      requestAnimationFrame(() => {
        if (currentCaptionSize !== "off") tr.mode = "showing";
      });
    }
  }
}

function applyCaptionSize(size, persist = true) {
  if (!["off", "xs", "sm", "md", "lg", "xl"].includes(size)) size = "sm";
  currentCaptionSize = size;
  if (size !== "off") lastActiveCaptionSize = size;
  const sel = document.getElementById("sel-cc-size");
  if (sel && sel.value !== size) sel.value = size;
  video.classList.remove(...CC_SIZE_CLASSES);
  if (size !== "off") video.classList.add(`cc-${size}`);
  syncPlayerCaptionTracks();
  if (persist) {
    try {
      localStorage.setItem("localpeer_cc_size", size);
      if (size !== "off") localStorage.setItem("localpeer_cc_last_on", size);
    } catch (_) {}
  }
}

export function toggleCaptions() {
  applyCaptionSize(currentCaptionSize === "off" ? lastActiveCaptionSize : "off", true);
}

// Normal short Whisper cues (<= 105 chars) are left untouched; long paragraph cues are split
// cleanly at sentence/word boundaries proportional to character count.
function reflowLongVttCues(textTrack) {
  if (!textTrack || !textTrack.cues || typeof VTTCue !== "function") return;
  const original = Array.from(textTrack.cues);
  const needsReflow = original.some((cue) => (cue.text || "").trim().length > 105 && (cue.endTime - cue.startTime) > 4.5);
  if (!needsReflow) return;
  const splitIntoChunks = (text, maxChars = 90) => {
    const clean = text.replace(/\s+/g, " ").trim();
    if (clean.length <= maxChars) return [clean];
    const sentences = clean.split(/(?<=[.!?—])\s+/);
    const chunks = [];
    let cur = "";
    for (const sent of sentences) {
      if (cur && (cur.length + 1 + sent.length) > maxChars) {
        chunks.push(cur);
        cur = "";
      }
      if (sent.length <= maxChars) {
        cur = cur ? `${cur} ${sent}` : sent;
      } else {
        if (cur) { chunks.push(cur); cur = ""; }
        const words = sent.split(" ");
        let part = "";
        for (const w of words) {
          if (part && (part.length + 1 + w.length) > maxChars) {
            chunks.push(part);
            part = w;
          } else {
            part = part ? `${part} ${w}` : w;
          }
        }
        if (part) cur = part;
      }
    }
    if (cur) chunks.push(cur);
    return chunks;
  };
  for (const cue of original) {
    const txt = (cue.text || "").trim();
    const dur = cue.endTime - cue.startTime;
    if (txt.length <= 105 || dur <= 4.5) continue;
    const parts = splitIntoChunks(txt, 90);
    if (parts.length <= 1) continue;
    const totalChars = parts.reduce((sum, p) => sum + p.length, 0) || 1;
    textTrack.removeCue(cue);
    let cursor = cue.startTime;
    parts.forEach((p, idx) => {
      const share = (p.length / totalChars) * dur;
      const nextTime = idx === parts.length - 1 ? cue.endTime : Math.min(cue.endTime, cursor + share);
      textTrack.addCue(new VTTCue(cursor, nextTime, p));
      cursor = nextTime;
    });
  }
}

export function toggleTheater() {
  document.getElementById("watch-layout").classList.toggle("theater");
}

function renderSponsor(sponsors) {
  const box = document.getElementById("sponsor-banner");
  const enabled = document.getElementById("support-mode").checked;
  const list = (sponsors || []).slice(0, 3);
  if (enabled && list.length > 0) {
    box.style.display = "flex";
    box.innerHTML = "";
    for (const sp of list) {
      const card = document.createElement("div");
      card.className = "sponsor-card";
      card.style.marginTop = "0";
      const codeHtml = sp.promo_code
        ? `<div class="muted" style="font-size:12px;margin-top:3px">Promo code: <code class="mono" style="color:var(--cyan)">${escapeHtml(sp.promo_code)}</code> <button class="btn secondary sm copy-promo-btn" data-code="${escapeHtml(sp.promo_code)}" style="padding:1px 7px;font-size:11px;margin-left:4px">Copy</button></div>`
        : "";
      card.innerHTML = `
        <div>
          <span class="pill online" style="font-size:10.5px;margin-right:6px">Sponsor</span>
          <strong>${escapeHtml(sp.sponsor_name)}</strong> — <span>${escapeHtml(sp.cta_title)}</span>
          ${codeHtml}
        </div>
        <a class="btn sm" href="${safeHref(sp.cta_url)}" target="_blank" rel="noopener noreferrer">Visit Sponsor</a>
      `;
      box.appendChild(card);
    }
    box.querySelectorAll(".copy-promo-btn").forEach((btn) => {
      btn.addEventListener("click", () => {
        navigator.clipboard?.writeText(btn.dataset.code || "");
        btn.textContent = "Copied!";
        setTimeout(() => { btn.textContent = "Copy"; }, 1400);
      });
    });
  } else {
    box.style.display = "none";
    box.innerHTML = "";
  }
}

export function renderUpNext() {
  const box = document.getElementById("upnext-list");
  const heading = document.getElementById("upnext-heading");
  box.innerHTML = "";
  if (appState.activePlaylist && appState.activePlaylist.items?.length) {
    heading.textContent = `Playlist: ${appState.activePlaylist.title} (${appState.activePlaylistIdx + 1} / ${appState.activePlaylist.items.length})`;
    appState.activePlaylist.items.forEach((item, idx) => {
      const row = document.createElement("div");
      row.className = "upnext-card";
      if (idx === appState.activePlaylistIdx) row.style.borderColor = "var(--cyan)";
      const dur = fmtDuration(item.duration_ms);
      row.innerHTML = `
        <div class="upnext-thumb">
          ${item.thumbnail_url ? `<img src="${item.thumbnail_url}" alt="" />` : `#${idx + 1}`}
          ${dur ? `<span class="dur-badge">${dur}</span>` : ""}
        </div>
        <div style="min-width:0">
          <div class="card-title" style="font-size:13px">${idx + 1}. ${escapeHtml(item.title)}</div>
          <div class="card-sub">${escapeHtml(item.creator_handle)}</div>
        </div>
      `;
      row.addEventListener("click", () => {
        appState.activePlaylistIdx = idx;
        loadCreation(item, 0, true);
      });
      box.appendChild(row);
    });
    return;
  }
  heading.textContent = "Up Next";
  const current = appState.currentCreation;
  const related = appState.allKnownItems.filter((i) => !current || !(i.creator === current.creator && i.slug === current.slug));
  if (!related.length) {
    box.innerHTML = `<div class="muted">More videos from creators across the P2P network will appear here.</div>`;
    return;
  }
  for (const item of related.slice(0, 12)) {
    const row = document.createElement("div");
    row.className = "upnext-card";
    const dur = fmtDuration(item.duration_ms);
    row.innerHTML = `
      <div class="upnext-thumb">
        ${item.thumbnail_url ? `<img src="${item.thumbnail_url}" alt="" />` : "P2P"}
        ${dur ? `<span class="dur-badge">${dur}</span>` : ""}
      </div>
      <div style="min-width:0">
        <div class="card-title" style="font-size:13px">${escapeHtml(item.title)}</div>
        <div class="card-sub">${escapeHtml(item.creator_handle)}</div>
        <div class="card-sub">${fmtAgo(item.published_at)}</div>
      </div>
    `;
    row.addEventListener("click", () => loadCreation(item));
    box.appendChild(row);
  }
}

function clearWatchVisualGuard() {
  if (visualGuardTimer) {
    clearInterval(visualGuardTimer);
    visualGuardTimer = null;
  }
  const v = document.getElementById("player");
  if (v) v.style.filter = "";
  const shield = document.getElementById("visual-nsfw-watch-shield");
  if (shield) shield.style.display = "none";
}

// 100% local `<video>` -> `64x64` `<canvas>` frame sampler for unsubscribed / unverified channels
// (`VULN-7`, catches bait-and-switch explicit frames hidden after a clean intro).
function attachWatchVisualGuard(c, mySeq) {
  clearWatchVisualGuard();
  if (!c || !c.blob || c.is_trusted_channel || visualNsfwRevealedBlobs.has(c.blob)) return;
  const v = document.getElementById("player");
  if (!v) return;

  let samplesTaken = 0;
  let scanInFlight = false;
  const sampleOnce = async () => {
    if (mySeq !== loadCreationSeq || samplesTaken >= 8 || scanInFlight) return;
    if (visualNsfwRevealedBlobs.has(c.blob)) {
      if (visualGuardTimer) { clearInterval(visualGuardTimer); visualGuardTimer = null; }
      return;
    }
    if (v.readyState < 2 || v.videoWidth <= 0 || v.videoHeight <= 0) return;
    scanInFlight = true;
    samplesTaken += 1;
    try {
      if (!visualGuardCanvas) {
        visualGuardCanvas = document.createElement("canvas");
        visualGuardCanvas.width = 64;
        visualGuardCanvas.height = 64;
      }
      const ctx = visualGuardCanvas.getContext("2d", { willReadFrequently: true });
      if (!ctx) return;
      ctx.drawImage(v, 0, 0, 64, 64);
      const rgba = ctx.getImageData(0, 0, 64, 64).data;
      let hex = "";
      for (let i = 0; i < rgba.length; i += 1) {
        hex += rgba[i].toString(16).padStart(2, "0");
      }
      const r = await fetch("/api/safety/scan-visual-frame", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          blob_hash: c.blob,
          creator_id: c.creator,
          frame_hex: hex,
        }),
      });
      if (!r.ok || mySeq !== loadCreationSeq) return;
      const verdict = await r.json();
      if (verdict.should_pause_and_blur && !visualNsfwRevealedBlobs.has(c.blob)) {
        v.pause();
        v.style.filter = "blur(26px)";
        const shield = document.getElementById("visual-nsfw-watch-shield");
        if (shield) shield.style.display = "block";
        if (visualGuardTimer) { clearInterval(visualGuardTimer); visualGuardTimer = null; }
      }
    } catch (_) {
      // Ignore canvas/CORS or transient loopback errors cleanly.
    } finally {
      scanInFlight = false;
      if (samplesTaken >= 8 && visualGuardTimer) {
        clearInterval(visualGuardTimer);
        visualGuardTimer = null;
      }
    }
  };

  v.addEventListener("loadeddata", sampleOnce, { once: true });
  visualGuardTimer = setInterval(() => {
    if (!v.paused && !v.ended) sampleOnce();
  }, 2500);
}

function buildCommentRow(c, isReply) {
  const row = document.createElement("div");
  row.className = "comment-row";
  const badges = [
    c.is_channel_owner ? '<span class="badge live" title="Cryptographically verified Ed25519 signature matching this channel owner">✓ Channel Owner</span>' : "",
    c.pinned ? '<span class="badge pin">Pinned</span>' : "",
    c.hearted ? '<span class="badge heart">♥ Creator</span>' : "",
    c.hidden ? '<span class="badge hide">Hidden by creator</span>' : "",
    ...(c.advisory_labels || []).map((l) => `<span class="badge hide">Advisory: ${escapeHtml(l)}</span>`),
  ].join("");
  const ownerControls = appState.currentSocial?.is_owner
    ? `<button class="btn secondary sm" data-mod="pin">${c.pinned ? "Unpin" : "Pin"}</button>
       <button class="btn secondary sm" data-mod="heart">${c.hearted ? "Unheart" : "♥ Heart"}</button>
       <button class="btn secondary sm" data-mod="hide">${c.hidden ? "Unhide" : "Hide"}</button>`
    : "";
  row.innerHTML = `
    <div class="avatar sm" style="cursor:pointer" data-ch="1">${avatarInnerHtml(c.author_avatar_url, c.author_handle)}</div>
    <div style="flex:1">
      <div><strong class="link-handle" data-ch="1">${escapeHtml(c.author_handle)}</strong> <span class="muted">${fmtAgo(c.created_at)}</span>${badges}</div>
      <div style="margin-top:3px" data-body="1">${renderTextWithTimestamps(c.body_md)}</div>
      <div class="row" style="margin-top:6px;gap:6px">
        ${!isReply ? `<button class="btn secondary sm" data-reply-btn="1">Reply</button>` : ""}
        ${ownerControls}
      </div>
      <div class="row" data-reply-box="1" style="display:none;margin-top:8px">
        <input data-reply-input="1" placeholder="Write a reply..." style="flex:1" />
        <button class="btn sm" data-reply-send="1">Post Reply</button>
      </div>
    </div>
  `;
  bindTimestampClicks(row.querySelector('[data-body="1"]'));
  row.querySelectorAll('[data-ch="1"]').forEach((el) => el.addEventListener("click", () => deps.openChannelPage(c.author)));
  if (!isReply) {
    const rBox = row.querySelector('[data-reply-box="1"]');
    row.querySelector('[data-reply-btn="1"]').addEventListener("click", () => {
      rBox.style.display = rBox.style.display === "none" ? "flex" : "none";
    });
    row.querySelector('[data-reply-send="1"]').addEventListener("click", async () => {
      const text = row.querySelector('[data-reply-input="1"]').value.trim();
      if (!text) return;
      await postComment(text, c.comment_id);
    });
  }
  if (appState.currentSocial?.is_owner) {
    row.querySelector('[data-mod="pin"]').addEventListener("click", () => deps.moderateComment(appState.currentCreation.slug, c.comment_id, "pin", "watch"));
    row.querySelector('[data-mod="heart"]').addEventListener("click", () => deps.moderateComment(appState.currentCreation.slug, c.comment_id, "heart", "watch"));
    row.querySelector('[data-mod="hide"]').addEventListener("click", () => deps.moderateComment(appState.currentCreation.slug, c.comment_id, "hide", "watch"));
  }
  return row;
}

function renderCommentsList() {
  const list = document.getElementById("comments-list");
  const toggleBtn = document.getElementById("btn-toggle-hidden");
  list.innerHTML = "";
  if (appState.currentSocial?.comments_disabled_by_family_mode) {
    toggleBtn.style.display = "none";
    list.innerHTML = `<div class="muted">🔒 Comments and external links are hidden while <strong>Family Mode</strong> is active.</div>`;
    return;
  }
  const all = appState.currentSocial?.comments || [];
  const hiddenCount = all.filter((c) => c.hidden).length;
  if (hiddenCount > 0) {
    toggleBtn.style.display = "inline-block";
    toggleBtn.textContent = showHiddenComments ? `Hide thread-hidden (${hiddenCount})` : `Show hidden comments (${hiddenCount})`;
  } else {
    toggleBtn.style.display = "none";
  }

  const shieldOn = document.getElementById("chk-advisory-shield")?.checked;
  const visible = (showHiddenComments ? all : all.filter((c) => !c.hidden)).filter((c) => {
    if (!shieldOn) return true;
    return !(c.advisory_labels && c.advisory_labels.length > 0);
  });
  const shieldedCount = all.filter((c) => c.advisory_labels && c.advisory_labels.length > 0).length;
  if (shieldOn && shieldedCount > 0) {
    const note = document.createElement("div");
    note.className = "muted";
    note.style.marginBottom = "8px";
    note.textContent = `Local Spam Shield tucked ${shieldedCount} advisory-flagged comment(s). Uncheck "Local Spam Shield" above to inspect.`;
    list.appendChild(note);
  }
  if (!visible.length) {
    list.innerHTML += '<div class="muted">No comments yet. Be the first to comment!</div>';
    return;
  }
  const repliesByParent = new Map();
  const topLevel = [];
  for (const c of visible) {
    if (c.parent_id) {
      if (!repliesByParent.has(c.parent_id)) repliesByParent.set(c.parent_id, []);
      repliesByParent.get(c.parent_id).push(c);
    } else {
      topLevel.push(c);
    }
  }
  for (const c of topLevel) {
    list.appendChild(buildCommentRow(c, false));
    const replies = repliesByParent.get(c.comment_id) || [];
    if (replies.length) {
      const nest = document.createElement("div");
      nest.className = "replies-nest";
      for (const r of replies) nest.appendChild(buildCommentRow(r, true));
      list.appendChild(nest);
    }
  }
}

export async function loadSocial() {
  const c = appState.currentCreation;
  if (!c) return;
  const res = await fetch(`/api/social/${encodeURIComponent(c.creator)}/${encodeURIComponent(c.slug)}`);
  appState.currentSocial = await res.json();
  document.getElementById("like-count").textContent = appState.currentSocial.likes;
  document.getElementById("dislike-count").textContent = appState.currentSocial.dislikes;
  if (appState.currentSocial.views) {
    const v = appState.currentSocial.views;
    const metaEl = document.getElementById("watch-meta-line");
    if (metaEl) {
      const viewLabel = v.total_views === 1 ? "1 view" : `${v.total_views || 0} views`;
      const breakdown = `(${v.direct_p2p_streams || 0} P2P · ${v.swarm_views || 0} Swarm · ${v.web_portal_views || 0} Web)`;
      metaEl.textContent = `${viewLabel} ${breakdown} · Published ${fmtAgo(c.published_at)} · ${fmtBytes(c.byte_len)}`;
    }
  }
  renderSponsor(appState.currentSocial.active_sponsors);

  const tipBtn = document.getElementById("btn-watch-tip");
  const tipDrawer = document.getElementById("tip-drawer");
  const tips = appState.currentSocial.payment_links || [];
  if (tips.length > 0) {
    tipBtn.style.display = "inline-block";
    tipDrawer.innerHTML = `<strong>Support ${escapeHtml(c.creator_handle)} Directly (0% Platform Cut)</strong><div class="row">` +
      tips.map((p) => p.kind === "fiat"
        ? `<a class="btn sm" href="${safeHref(p.value)}" target="_blank" rel="noopener noreferrer">${escapeHtml(p.label)}</a>`
        : `<span class="pill mono">${escapeHtml(p.label)}: ${escapeHtml(p.value.slice(0, 28))}…</span>`
      ).join("") + `</div>`;
  } else {
    tipBtn.style.display = "none";
  }
  renderCommentsList();
}

async function postComment(body_md, parent_id = null) {
  const c = appState.currentCreation;
  if (!c) return;
  const note = document.getElementById("social-sync-note");
  note.textContent = "Signing (anti-bot micro-PoW) & delivering to creator over P2P...";
  const res = await fetch("/api/comment", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ creator: c.creator, slug: c.slug, body_md, parent_id }),
  });
  if (res.ok) {
    const info = await res.json();
    document.getElementById("comment-input").value = "";
    note.textContent = info.synced_to_creator ? "Delivered to creator over P2P!" : "Saved locally.";
    await loadSocial();
  } else {
    note.textContent = "Error: " + (await res.text());
  }
}

async function react(vote) {
  const c = appState.currentCreation;
  if (!c) return;
  const note = document.getElementById("social-sync-note");
  note.textContent = "Signing & syncing reaction...";
  const res = await fetch("/api/react", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ creator: c.creator, slug: c.slug, vote }),
  });
  if (res.ok) {
    const info = await res.json();
    note.textContent = info.synced_to_creator ? "Reaction synced to creator!" : "Reaction saved locally.";
    await loadSocial();
  } else {
    note.textContent = "Error: " + (await res.text());
  }
}

export async function loadCreation(c, resumeSec = 0, keepPlaylist = false, opts = {}) {
  const mySeq = ++loadCreationSeq;
  if (appState.historyTimer) {
    clearInterval(appState.historyTimer);
    appState.historyTimer = null;
  }
  if (!keepPlaylist) appState.activePlaylist = null;
  appState.currentCreation = c;
  showHiddenComments = false;
  document.getElementById("member-lock-box").style.display = "none";
  if (appState.isStudioMode) deps.applyModeChrome(false);
  document.getElementById("social-sync-note").textContent = "";
  document.getElementById("tip-drawer").style.display = "none";
  document.getElementById("now-playing-title").textContent = c.title;
  document.getElementById("watch-creator").textContent = c.creator_handle;
  document.getElementById("watch-avatar").innerHTML = avatarInnerHtml(c.creator_avatar_url, c.creator_handle);
  document.getElementById("watch-creator").onclick = () => deps.openChannelPage(c.creator);
  document.getElementById("watch-avatar").onclick = () => deps.openChannelPage(c.creator);
  document.getElementById("btn-watch-later").textContent = c.in_watch_later ? "Saved ✓" : "+ Watch Later";

  const subBtn = document.getElementById("btn-watch-subscribe");
  const coseedBtn = document.getElementById("btn-watch-coseed");
  const muteBtn = document.getElementById("btn-watch-mute");
  subBtn.style.display = c.origin === "local" ? "none" : "inline-block";
  subBtn.textContent = c.origin === "subscription" ? "Subscribed ✓" : "Subscribe";
  if (coseedBtn) {
    coseedBtn.style.display = c.origin === "local" ? "none" : "inline-block";
    coseedBtn.textContent = c.origin === "subscription" ? "Co-Seeding ✓" : "Help Co-Seed Channel";
  }
  if (muteBtn) {
    muteBtn.style.display = c.origin === "local" ? "none" : "inline-block";
    muteBtn.textContent = "Mute Locally";
  }
  const reportIllegalBtn = document.getElementById("btn-watch-report-illegal");
  if (reportIllegalBtn) {
    reportIllegalBtn.style.display = c.origin === "local" ? "none" : "inline-block";
  }

  const chBar = document.getElementById("chapters-bar");
  chBar.innerHTML = "";
  if (c.chapters && c.chapters.length > 0) {
    chBar.style.display = "flex";
    for (const ch of c.chapters) {
      const btn = document.createElement("button");
      btn.className = "chapter-chip";
      btn.textContent = `${fmtDuration(ch.start_ms) || "0:00"} ${ch.title}`;
      btn.addEventListener("click", () => { video.currentTime = ch.start_ms / 1000; video.play().catch(() => {}); });
      chBar.appendChild(btn);
    }
  } else {
    chBar.style.display = "none";
  }

  const descBox = document.getElementById("watch-desc-box");
  descBox.style.display = "block";
  document.getElementById("watch-meta-line").textContent = `${fmtAgo(c.published_at)} · ${fmtBytes(c.byte_len)}`;
  const provRow = document.getElementById("watch-provenance-row");
  let provHtml = "";
  if (c.provenance_status === "likely_rip" && c.provenance_original_creator) {
    provHtml += `<span class="badge hide" style="margin-left:0">⚠ Earlier Original Detected (pHash)</span> <button class="btn secondary sm" id="btn-open-orig-creator" style="margin-left:6px">View Original Creator</button> `;
  } else if (c.provenance_phash) {
    provHtml += `<span class="badge live" style="margin-left:0">✓ Original Creator Proof (pHash ${escapeHtml(c.provenance_phash.slice(0, 10))}…)</span> `;
  }
  for (const rem of c.remixed_from || []) {
    provHtml += `<span class="tag" style="cursor:pointer" data-remix-ch="${escapeHtml(rem.creator)}">${escapeHtml(rem.relationship)}: ${escapeHtml(rem.slug)}</span>`;
  }
  provRow.innerHTML = provHtml;
  provRow.querySelector("#btn-open-orig-creator")?.addEventListener("click", () => deps.openChannelPage(c.provenance_original_creator));
  provRow.querySelectorAll("[data-remix-ch]").forEach((el) => {
    el.addEventListener("click", () => deps.openChannelPage(el.dataset.remixCh));
  });
  const descText = document.getElementById("watch-desc-text");
  descText.innerHTML = renderTextWithTimestamps(c.description_md || "No description provided.");
  bindTimestampClicks(descText);
  document.getElementById("watch-tags-row").innerHTML = (c.tags || []).map((t) => `<span class="tag">#${escapeHtml(t)}</span>`).join("");

  const pStatus = document.getElementById("player-status");
  const articleBox = document.getElementById("article-reader-box");
  const bundleBox = document.getElementById("bundle-drop-box");
  const controlsBar = document.getElementById("player-controls-bar");
  const qualitySel = document.getElementById("sel-quality");
  document.getElementById("dispute-form-box").style.display = "none";
  document.getElementById("disp-submit-status").textContent = "";
  articleBox.style.display = "none";
  bundleBox.style.display = "none";
  video.style.display = "block";
  clearWatchVisualGuard();
  controlsBar.style.display = "flex";
  qualitySel.style.display = "none";
  qualitySel.innerHTML = "";

  deps.switchTab("viewer", opts);
  renderUpNext();

  // Mode A: Native Markdown Community Post / Devlog reader (zero <video> required).
  if (c.kind === "article") {
    video.pause();
    video.removeAttribute("src");
    video.style.display = "none";
    controlsBar.style.display = "none";
    articleBox.style.display = "block";
    articleBox.textContent = "Loading verified Markdown post from P2P vault...";
    const aRes = await fetch(`/api/article/${encodeURIComponent(c.creator)}/${encodeURIComponent(c.blob)}`);
    if (mySeq !== loadCreationSeq) return;
    if (aRes.ok) {
      const aData = await aRes.json();
      if (mySeq !== loadCreationSeq) return;
      articleBox.textContent = aData.body_md || c.description_md || "";
    } else {
      articleBox.textContent = c.description_md || "Could not load article body.";
    }
    await loadSocial();
    return;
  }

  // Mode B: Signed Downloadable Asset Drop (.zip / .blend / game build / model).
  if (c.kind === "bundle") {
    video.pause();
    video.removeAttribute("src");
    video.style.display = "none";
    controlsBar.style.display = "none";
    bundleBox.style.display = "block";
    document.getElementById("bundle-drop-title").textContent = `${c.title} (${fmtBytes(c.byte_len)})`;
    document.getElementById("bundle-drop-hash").textContent = `BLAKE3: ${c.blob}`;
    const dlBtn = document.getElementById("bundle-download-btn");
    if (c.member_tier_key_id && !c.has_member_access) {
      dlBtn.style.display = "none";
      document.getElementById("member-lock-box").style.display = "block";
    } else {
      dlBtn.style.display = "inline-flex";
      dlBtn.href = `/api/download/${encodeURIComponent(c.creator)}/${encodeURIComponent(c.blob)}/${encodeURIComponent(c.slug + ".bin")}`;
    }
    await loadSocial();
    return;
  }

  // Mode C: Standard Video / Short / Audio player with Multi-Rendition Quality Switcher.
  if (c.renditions && c.renditions.length > 1) {
    qualitySel.style.display = "inline-block";
    for (const r of c.renditions) {
      const opt = document.createElement("option");
      opt.value = r.blob;
      opt.textContent = `${r.label} (${fmtBytes(r.byte_len)})`;
      qualitySel.appendChild(opt);
    }
  }
  pStatus.textContent = "Streaming verified P2P chunks...";
  video.querySelectorAll("track").forEach((t) => t.remove());

  const res = await fetch("/api/watch", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      creator: c.creator,
      blob: c.blob,
      byte_len: c.byte_len || 0,
      member_tier_key_id: c.member_tier_key_id || null,
    }),
  });
  if (mySeq !== loadCreationSeq) return;
  if (res.status === 403) {
    const msg = await res.text();
    if (mySeq !== loadCreationSeq) return;
    video.removeAttribute("src");
    video.load();
    document.getElementById("member-lock-box").style.display = "block";
    document.getElementById("member-lock-msg").textContent = msg;
    pStatus.textContent = "Locked Members-Only Video (import LP_PASS1 pass below)";
  } else if (res.ok) {
    const info = await res.json();
    if (mySeq !== loadCreationSeq) return;
    if (retryStreamBtn) retryStreamBtn.style.display = "none";
    activePlayerReadyLabel = info.member_decrypted
      ? "Decrypted locally via XChaCha20-Poly1305 (0% Platform Cut)"
      : info.fetched_from_network
        ? (info.progressive ? "Progressive P2P stream ready (instant seek)" : "Streamed & verified over P2P swarm")
        : "Playing from local vault";
    pStatus.textContent = info.fetched_from_network
      ? "Loading verified P2P video stream..."
      : activePlayerReadyLabel;
    video.src = info.stream_url;
    attachWatchVisualGuard(c, mySeq);
    const ccSel = document.getElementById("sel-cc-size");
    if (c.caption_url) {
      const track = document.createElement("track");
      track.kind = "subtitles";
      track.label = "English";
      track.srclang = "en";
      track.src = c.caption_url;
      track.default = currentCaptionSize !== "off";
      track.addEventListener("load", () => {
        reflowLongVttCues(track.track);
        syncPlayerCaptionTracks();
      });
      video.appendChild(track);
      if (ccSel) {
        ccSel.style.opacity = "1";
        ccSel.title = "Caption size (press C to toggle captions on/off)";
      }
      syncPlayerCaptionTracks();
    } else if (ccSel) {
      ccSel.style.opacity = "0.55";
      ccSel.title = "No captions on this video — your size choice will apply to captioned videos";
    }
    if (resumeSec > 3) {
      video.onloadedmetadata = () => { video.currentTime = resumeSec; video.onloadedmetadata = null; };
    }

    fetch("/api/history", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ creator: c.creator, slug: c.slug, position_sec: resumeSec || 0 }),
    });
    if (appState.historyTimer) clearInterval(appState.historyTimer);
    let activeWatchSecs = 0;
    let viewReceiptSent = false;
    const viewTargetSlug = c.slug;
    const viewTargetCreator = c.creator;
    const viewDurationMs = c.duration_ms || null;
    const viewThresholdSecs = (viewDurationMs && viewDurationMs > 0 && viewDurationMs < 60000)
      ? Math.max(3, Math.floor((viewDurationMs / 1000) / 2))
      : 30;
    appState.historyTimer = setInterval(() => {
      if (appState.currentCreation && appState.currentCreation.slug === viewTargetSlug && !video.paused && !video.ended && video.currentTime > 2) {
        activeWatchSecs += 10;
        fetch("/api/history", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            creator: appState.currentCreation.creator,
            slug: appState.currentCreation.slug,
            position_sec: Math.floor(video.currentTime),
          }),
        });
        if (!viewReceiptSent && activeWatchSecs >= viewThresholdSecs) {
          viewReceiptSent = true;
          fetch("/api/view-receipt", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
              creator: viewTargetCreator,
              slug: viewTargetSlug,
              watch_secs: activeWatchSecs,
              duration_ms: viewDurationMs,
            }),
          }).catch(() => {});
        }
      }
    }, 10000);
  } else {
    pStatus.textContent = "Could not stream from peer: " + (await res.text());
  }
  await loadSocial();
}

export function initWatchPlayer(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.getElementById("sel-cc-size").addEventListener("change", (e) => applyCaptionSize(e.target.value, true));
  applyCaptionSize(currentCaptionSize, false);
  document.getElementById("btn-theater").addEventListener("click", toggleTheater);
  document.getElementById("sel-speed").addEventListener("change", (e) => { video.playbackRate = Number(e.target.value || 1); });
  document.getElementById("btn-pip").addEventListener("click", () => {
    if (document.pictureInPictureElement) document.exitPictureInPicture?.();
    else video.requestPictureInPicture?.().catch(() => {});
  });

  video.addEventListener("waiting", () => {
    if (!video.getAttribute("src")) return;
    document.getElementById("player-status").textContent = "Buffering verified P2P chunks from peer...";
  });
  video.addEventListener("stalled", () => {
    if (!video.getAttribute("src") || video.paused) return;
    document.getElementById("player-status").textContent = "Waiting for next P2P chunk from peer...";
  });
  video.addEventListener("canplay", () => {
    if (!video.getAttribute("src")) return;
    streamRetryCount = 0;
    if (retryStreamBtn) retryStreamBtn.style.display = "none";
    document.getElementById("player-status").textContent = activePlayerReadyLabel;
  });
  video.addEventListener("playing", () => {
    streamRetryCount = 0;
    if (retryStreamBtn) retryStreamBtn.style.display = "none";
    document.getElementById("player-status").textContent = activePlayerReadyLabel;
  });
  video.addEventListener("error", () => {
    if (!video.getAttribute("src") || !appState.currentCreation) return;
    const pStatus = document.getElementById("player-status");
    const savedPos = Number.isFinite(video.currentTime) ? video.currentTime : 0;
    if (streamRetryCount < 1) {
      streamRetryCount += 1;
      pStatus.textContent = "Peer stream interrupted — reconnecting over P2P...";
      const retryTarget = appState.currentCreation;
      setTimeout(() => {
        if (appState.currentCreation === retryTarget) loadCreation(retryTarget, savedPos, true);
      }, 600);
      return;
    }
    pStatus.textContent = "Could not fetch video chunks from peer (peer may be slow or offline) — click Retry Stream.";
    if (retryStreamBtn) retryStreamBtn.style.display = "inline-block";
  });
  retryStreamBtn?.addEventListener("click", () => {
    if (!appState.currentCreation) return;
    streamRetryCount = 0;
    retryStreamBtn.style.display = "none";
    const savedPos = Number.isFinite(video.currentTime) ? video.currentTime : 0;
    loadCreation(appState.currentCreation, savedPos, true);
  });

  video.addEventListener("ended", () => {
    if (appState.activePlaylist && appState.activePlaylist.items && appState.activePlaylistIdx + 1 < appState.activePlaylist.items.length) {
      appState.activePlaylistIdx += 1;
      loadCreation(appState.activePlaylist.items[appState.activePlaylistIdx], 0, true);
      return;
    }
    if (document.getElementById("chk-autoplay").checked && appState.currentCreation) {
      const next = appState.allKnownItems.find((i) => !(i.creator === appState.currentCreation.creator && i.slug === appState.currentCreation.slug));
      if (next) loadCreation(next);
    }
  });

  window.addEventListener("keydown", (e) => {
    if (["INPUT", "TEXTAREA", "SELECT"].includes(document.activeElement?.tagName)) return;
    if (document.activeElement?.isContentEditable) return;
    // Scope `<video>` hotkeys strictly to the active Watch panel when no modal is open (`W4-P1-6`).
    if (!document.getElementById("tab-viewer")?.classList.contains("active")) return;
    if (document.querySelector(".modal-backdrop.open")) return;
    if (!video || video.style.display === "none") return;
    const k = e.key.toLowerCase();
    if (k === "j") video.currentTime = Math.max(0, video.currentTime - 10);
    else if (k === "l") video.currentTime = Math.min(video.duration || 0, video.currentTime + 10);
    else if (k === "k" || k === " ") { e.preventDefault(); video.paused ? video.play() : video.pause(); }
    else if (k === "m") video.muted = !video.muted;
    else if (k === "c") toggleCaptions();
    else if (k === "t") toggleTheater();
    else if (k === "f") { document.fullscreenElement ? document.exitFullscreen() : video.requestFullscreen?.(); }
    else if (k === ",") video.currentTime = Math.max(0, video.currentTime - 1 / 30);
    else if (k === ".") video.currentTime = Math.min(video.duration || 0, video.currentTime + 1 / 30);
    else if (k >= "0" && k <= "9" && video.duration) video.currentTime = (Number(k) / 10) * video.duration;
  });

  document.getElementById("support-mode").addEventListener("change", () => renderSponsor(appState.currentSocial?.active_sponsors));
  document.getElementById("btn-reveal-visual-nsfw")?.addEventListener("click", () => {
    if (appState.currentCreation?.blob) visualNsfwRevealedBlobs.add(appState.currentCreation.blob);
    const v = document.getElementById("player");
    if (v) { v.style.filter = ""; v.play().catch(() => {}); }
    const shield = document.getElementById("visual-nsfw-watch-shield");
    if (shield) shield.style.display = "none";
  });
  document.getElementById("btn-report-visual-nsfw")?.addEventListener("click", () => {
    document.getElementById("btn-watch-report-illegal")?.click();
  });

  document.getElementById("btn-watch-later").addEventListener("click", (e) => {
    if (appState.currentCreation) deps.toggleWatchLater(appState.currentCreation.creator, appState.currentCreation.slug, e.target);
  });
  document.getElementById("btn-watch-subscribe").addEventListener("click", async (e) => {
    if (!appState.currentCreation) return;
    e.target.textContent = "Subscribing...";
    const res = await fetch("/api/subscribe", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ peer_ticket: appState.currentCreation.creator, auto_pin: true }),
    });
    e.target.textContent = res.ok ? "Subscribed ✓" : "Retry";
    const coseedBtn = document.getElementById("btn-watch-coseed");
    if (coseedBtn && res.ok) coseedBtn.textContent = "Co-Seeding ✓";
    await deps.refresh();
  });
  document.getElementById("btn-watch-coseed")?.addEventListener("click", async (e) => {
    if (!appState.currentCreation) return;
    const btn = e.currentTarget;
    btn.textContent = "Pinning channel...";
    const res = await fetch("/api/subscribe", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ peer_ticket: appState.currentCreation.creator, auto_pin: true }),
    });
    if (res.ok) {
      btn.textContent = "Co-Seeding ✓";
      const subBtn = document.getElementById("btn-watch-subscribe");
      if (subBtn) subBtn.textContent = "Subscribed ✓";
      const note = document.getElementById("social-sync-note");
      if (note) note.textContent = "Co-seeding enabled! Your LocalPeer vault is now helping keep this creator's videos online within your disk budget.";
    } else {
      btn.textContent = "Retry Co-Seed";
    }
    await deps.refresh();
  });
  document.getElementById("btn-watch-tip").addEventListener("click", () => {
    const drawer = document.getElementById("tip-drawer");
    drawer.style.display = drawer.style.display === "none" ? "block" : "none";
  });
  document.getElementById("btn-share").addEventListener("click", (e) => {
    if (!appState.currentCreation) return;
    navigator.clipboard?.writeText(appState.currentCreation.share_url);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Share"), 1400);
  });

  document.getElementById("btn-toggle-hidden").addEventListener("click", () => {
    showHiddenComments = !showHiddenComments;
    renderCommentsList();
  });
  document.getElementById("chk-advisory-shield").addEventListener("change", () => renderCommentsList());
  document.getElementById("btn-comment").addEventListener("click", () => {
    const text = document.getElementById("comment-input").value.trim();
    if (text) postComment(text, null);
  });
  document.getElementById("btn-like").addEventListener("click", () => react(1));
  document.getElementById("btn-dislike").addEventListener("click", () => react(-1));

  // Quality Switcher (preserves exact playback timestamp when switching renditions).
  document.getElementById("sel-quality").addEventListener("change", async (e) => {
    if (!appState.currentCreation) return;
    const chosenBlob = e.target.value;
    const rend = (appState.currentCreation.renditions || []).find((r) => r.blob === chosenBlob);
    if (!rend) return;
    const savedTime = video.currentTime || 0;
    const wasPlaying = !video.paused;
    const res = await fetch("/api/watch", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        creator: appState.currentCreation.creator,
        blob: rend.blob,
        byte_len: rend.byte_len || 0,
        member_tier_key_id: appState.currentCreation.member_tier_key_id || null,
      }),
    });
    if (res.ok) {
      const info = await res.json();
      video.src = info.stream_url;
      video.onloadedmetadata = () => {
        video.currentTime = savedTime;
        if (wasPlaying) video.play().catch(() => {});
        video.onloadedmetadata = null;
      };
      document.getElementById("player-status").textContent = `Switched quality to ${rend.label}`;
    }
  });

  // Watch Page Human-to-Human Copyright Dispute submission.
  document.getElementById("btn-toggle-dispute").addEventListener("click", () => {
    const box = document.getElementById("dispute-form-box");
    box.style.display = box.style.display === "none" ? "block" : "none";
  });
  document.getElementById("btn-submit-dispute").addEventListener("click", async () => {
    if (!appState.currentCreation) return;
    const out = document.getElementById("disp-submit-status");
    const res = await fetch("/api/disputes/submit", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        target_creator: appState.currentCreation.creator,
        target_blob: appState.currentCreation.blob,
        target_slug: appState.currentCreation.slug,
        claimant_name: document.getElementById("disp-name").value.trim(),
        claimant_contact: document.getElementById("disp-contact").value.trim(),
        claim_summary: document.getElementById("disp-summary").value.trim(),
        evidence_url: document.getElementById("disp-evidence").value.trim() || null,
      }),
    });
    if (res.ok) {
      out.textContent = "Signed DisputeNotice recorded (human-to-human, zero automated bans).";
      document.getElementById("disp-summary").value = "";
    } else {
      out.textContent = "Error: " + (await res.text());
    }
  });
}

// Channel Pages, Library tabs (History / Watch Later / Liked), Video Cards, and Theme/Sidebar prefs.

import { appState } from "./state.js";
import { avatarInnerHtml, escapeHtml, fmtAgo, fmtBytes, fmtDuration, safeHref } from "./utils.js";

let deps = {
  applyModeChrome: () => {},
  setMode: () => {},
  switchTab: () => {},
  loadCreation: async () => {},
  refresh: async () => {},
  refreshDiscover: async () => {},
};

export async function toggleWatchLater(creator, slug, btnEl) {
  const res = await fetch("/api/watch-later", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ creator, slug }),
  });
  if (!res.ok) return;
  const data = await res.json();
  if (btnEl) {
    btnEl.classList.toggle("saved", data.saved);
    btnEl.textContent = data.saved ? "Saved ✓" : "+ Watch Later";
  }
  if (appState.currentCreation && appState.currentCreation.creator === creator && appState.currentCreation.slug === slug) {
    appState.currentCreation.in_watch_later = data.saved;
    document.getElementById("btn-watch-later").textContent = data.saved ? "Saved ✓" : "+ Watch Later";
  }
}

export function buildVideoCard(item, resumeSec = 0) {
  const card = document.createElement("div");
  card.className = "video-card";
  const dur = fmtDuration(item.duration_ms);
  const originLabel = item.origin === "network" ? "P2P Live" : item.origin === "subscription" ? "Subscribed" : "Yours";
  const isTrusted = item.is_trusted_channel !== false;
  const thumbHtml = item.thumbnail_url
    ? (isTrusted
      ? `<img src="${escapeHtml(item.thumbnail_url)}" alt="${escapeHtml(item.title)}" loading="lazy" />`
      : `<div class="thumb-fallback" data-unverified-thumb="1" style="cursor:pointer;padding:12px;text-align:center"><svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg><span style="font-size:11.5px">Unverified Peer · Click to Preview Image</span></div>`)
    : `<div class="thumb-fallback"><svg width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="6 4 20 12 6 20 6 4"></polygon></svg><span>${escapeHtml(item.creator_handle)}</span></div>`;

  const kindBadge = item.kind === "article"
    ? `<span class="badge pin" style="margin-left:0;margin-right:5px">Post</span>`
    : item.kind === "bundle"
      ? `<span class="badge pin" style="margin-left:0;margin-right:5px">Drop</span>`
      : "";
  const memberBadge = item.member_tier_key_id
    ? `<span class="badge live" style="margin-left:0;margin-right:5px">★ Members</span>`
    : "";
  const safeBlur = !!item.safety_blurred;
  const safeLabelsText = (item.safety_labels || []).join(", ");
  const safeOverlay = safeBlur
    ? `<div class="safe-blur-curtain" data-safe-reveal="1" style="position:absolute;inset:0;backdrop-filter:blur(16px);background:rgba(7,11,20,0.78);display:flex;flex-direction:column;align-items:center;justify-content:center;gap:6px;padding:12px;text-align:center;z-index:4;cursor:pointer">
         <span class="pill" style="border-color:rgba(245,158,11,0.55);color:#fbbf24">Safe Mode · ${escapeHtml(safeLabelsText || "advisory")}</span>
         <span class="muted" style="font-size:11.5px">Hidden by local Safe Mode · Click to reveal</span>
       </div>`
    : "";

  card.innerHTML = `
    <div class="thumb-wrap">
      ${thumbHtml}
      ${safeOverlay}
      <span class="origin-badge ${item.origin === "local" ? "local" : ""}">${originLabel}</span>
      <button class="wl-card-btn ${item.in_watch_later ? "saved" : ""}" data-wl="1">${item.in_watch_later ? "Saved ✓" : "+ Watch Later"}</button>
      ${dur ? `<span class="dur-badge">${dur}</span>` : ""}
    </div>
    <div class="card-body">
      <div class="avatar" data-ch="1">${avatarInnerHtml(isTrusted ? item.creator_avatar_url : null, item.creator_handle)}</div>
      <div class="card-meta">
        <div class="card-title">${memberBadge}${kindBadge}${escapeHtml(item.title)}</div>
        <div class="card-sub"><span class="link-handle" data-ch="1">${escapeHtml(item.creator_handle)}</span></div>
        <div class="card-sub">${fmtAgo(item.published_at)} · ${fmtBytes(item.byte_len)}${resumeSec > 5 ? ` · Resume ${fmtDuration(resumeSec * 1000)}` : ""}</div>
      </div>
    </div>
  `;
  card.querySelector('[data-unverified-thumb="1"]')?.addEventListener("click", (e) => {
    e.stopPropagation();
    if (!item.thumbnail_url) return;
    const img = document.createElement("img");
    const sep = item.thumbnail_url.includes("?") ? "&" : "?";
    img.src = `${item.thumbnail_url}${sep}confirm=1`;
    img.alt = item.title || "";
    img.loading = "lazy";
    e.currentTarget.replaceWith(img);
  });
  card.querySelector('[data-safe-reveal="1"]')?.addEventListener("click", (e) => {
    e.stopPropagation();
    e.currentTarget.remove();
  });
  card.querySelector('[data-wl="1"]').addEventListener("click", (e) => {
    e.stopPropagation();
    toggleWatchLater(item.creator, item.slug, e.target);
  });
  card.querySelectorAll('[data-ch="1"]').forEach((el) => {
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      openChannelPage(item.creator);
    });
  });
  card.addEventListener("click", () => deps.loadCreation(item, resumeSec));
  return card;
}

export async function loadLibrary() {
  const res = await fetch("/api/library");
  if (!res.ok) return;
  const lib = await res.json();

  const hGrid = document.getElementById("history-grid");
  hGrid.innerHTML = "";
  if (!lib.history?.length) hGrid.innerHTML = `<div class="card" style="grid-column:1/-1"><span class="muted">No watch history yet. Videos you watch are saved locally with resume position.</span></div>`;
  for (const entry of lib.history || []) hGrid.appendChild(buildVideoCard(entry.creation, entry.last_position_sec));

  const wGrid = document.getElementById("watchlater-grid");
  wGrid.innerHTML = "";
  if (!lib.watch_later?.length) wGrid.innerHTML = `<div class="card" style="grid-column:1/-1"><span class="muted">Watch Later is empty. Click "+ Watch Later" on any video to queue it here.</span></div>`;
  for (const item of lib.watch_later || []) wGrid.appendChild(buildVideoCard(item));

  const lGrid = document.getElementById("liked-grid");
  lGrid.innerHTML = "";
  if (!lib.liked?.length) lGrid.innerHTML = `<div class="card" style="grid-column:1/-1"><span class="muted">Videos you Like appear here.</span></div>`;
  for (const item of lib.liked || []) lGrid.appendChild(buildVideoCard(item));
}

export async function openChannelPage(channelId, opts = {}) {
  appState.currentChannelId = channelId;
  if (appState.isStudioMode) deps.applyModeChrome(false);
  deps.switchTab("channel", opts);
  const res = await fetch(`/api/channel/${encodeURIComponent(channelId)}`);
  if (!res.ok) return;
  const ch = await res.json();
  if (appState.currentChannelId !== channelId) return;

  const bannerEl = document.getElementById("ch-banner-art");
  bannerEl.style.backgroundImage = ch.banner_url ? `url("${ch.banner_url}")` : "";
  document.getElementById("ch-avatar").innerHTML = avatarInnerHtml(ch.avatar_url, ch.handle);
  document.getElementById("ch-display-name").textContent = ch.display_name || ch.handle;
  document.getElementById("ch-handle").textContent = `${ch.handle} · ${ch.channel_id.slice(0, 16)}…`;
  const subCnt = ch.subscriber_count || 0;
  const vidCnt = (ch.creations || []).length;
  document.getElementById("ch-stats-line").textContent =
    `${subCnt} verified ${subCnt === 1 ? "subscriber" : "subscribers"} · ${vidCnt} ${vidCnt === 1 ? "video" : "videos"}`;
  document.getElementById("ch-bio").textContent = ch.bio || "Independent creator on LocalPeer P2P.";
  const onlinePill = document.getElementById("ch-online-pill");
  onlinePill.textContent = ch.online ? "Online Now" : "Cached Offline";
  onlinePill.className = "pill " + (ch.online ? "online" : "");

  const verBadge = document.getElementById("ch-verified-badge");
  const verBtn = document.getElementById("btn-ch-verify-domain");
  if (ch.verified_domain) {
    verBadge.style.display = "inline-block";
    verBadge.textContent = `✓ Verified @${ch.verified_domain}`;
    verBtn.style.display = "none";
  } else if (ch.vanity_domain) {
    verBadge.style.display = "none";
    verBtn.style.display = "inline-block";
    const expectedChannelId = ch.channel_id;
    // Why auto-verify on channel open: in a zero-server P2P network, each viewer's own
    // node independently verifies the creator's cryptographic domain/README proof instead
    // of trusting an unverified claim or forcing viewers to click an "Unverified" button.
    const runVerifyCheck = async () => {
      verBtn.textContent = `Checking @${ch.vanity_domain}…`;
      verBtn.title = "Cryptographically checking this channel's public verification proof…";
      try {
        const r = await fetch("/api/domain-verify/check", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ domain: ch.vanity_domain, channel_id: expectedChannelId }),
        });
        // Guard against the user navigating to another channel before the check completes.
        if (appState.currentChannelId !== expectedChannelId) return;
        if (r.ok) {
          const info = await r.json();
          if (info.verified) {
            verBadge.style.display = "inline-block";
            verBadge.textContent = `✓ Verified @${info.domain}`;
            verBtn.style.display = "none";
            return;
          }
          verBtn.textContent = `Unverified (@${ch.vanity_domain})`;
          verBtn.title = info.message || "Could not verify domain proof — click to retry";
        } else {
          verBtn.textContent = `Retry verify @${ch.vanity_domain}`;
          verBtn.title = "Verification request failed — click to retry";
        }
      } catch (_) {
        if (appState.currentChannelId !== expectedChannelId) return;
        verBtn.textContent = `Retry verify @${ch.vanity_domain}`;
        verBtn.title = "Offline or network unreachable — click to retry";
      }
    };
    verBtn.onclick = runVerifyCheck;
    runVerifyCheck();
  } else {
    verBadge.style.display = "none";
    verBtn.style.display = "none";
  }

  const lookalikeBanner = document.getElementById("ch-lookalike-banner");
  if (ch.lookalike_warning) {
    lookalikeBanner.style.display = "block";
    lookalikeBanner.textContent = "⚠ " + ch.lookalike_warning;
  } else {
    lookalikeBanner.style.display = "none";
  }

  const tipRow = document.getElementById("ch-tip-links");
  tipRow.innerHTML = "";
  for (const p of ch.payment_links || []) {
    if (p.kind === "fiat") {
      const a = document.createElement("a");
      a.className = "btn secondary sm";
      a.href = safeHref(p.value);
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      a.textContent = `${p.label} (0% Cut)`;
      tipRow.appendChild(a);
    } else {
      const b = document.createElement("button");
      b.className = "btn secondary sm";
      b.textContent = `Copy ${p.label}`;
      b.onclick = () => { navigator.clipboard?.writeText(p.value); b.textContent = "Copied!"; setTimeout(() => (b.textContent = `Copy ${p.label}`), 1500); };
      tipRow.appendChild(b);
    }
  }

  const subBtn = document.getElementById("btn-ch-subscribe");
  const privSubBtn = document.getElementById("btn-ch-subscribe-private");
  const custBtn = document.getElementById("btn-ch-customize");
  subBtn.style.display = ch.is_self ? "none" : "inline-block";
  privSubBtn.style.display = (!ch.is_self && !ch.is_subscribed) ? "inline-block" : "none";
  subBtn.textContent = ch.is_subscribed ? "Subscribed ✓" : "Subscribe & Co-Seed";
  subBtn.onclick = async () => {
    if (ch.is_subscribed) {
      subBtn.textContent = "Unsubscribing...";
      const r = await fetch("/api/unsubscribe", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ channel_id: ch.channel_id, send_receipt: true }),
      });
      if (r.ok) {
        await deps.refresh();
        await openChannelPage(ch.channel_id);
      } else {
        subBtn.textContent = "Subscribed ✓";
      }
      return;
    }
    subBtn.textContent = "Subscribing...";
    const r = await fetch("/api/subscribe", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ peer_ticket: ch.channel_id, auto_pin: true, private_only: false }),
    });
    if (r.ok) {
      await deps.refresh();
      await openChannelPage(ch.channel_id);
    } else {
      subBtn.textContent = "Retry Subscribe";
    }
  };
  privSubBtn.onclick = async () => {
    privSubBtn.textContent = "Subscribing privately...";
    const r = await fetch("/api/subscribe", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ peer_ticket: ch.channel_id, auto_pin: true, private_only: true }),
    });
    if (r.ok) {
      await deps.refresh();
      await openChannelPage(ch.channel_id);
    } else {
      privSubBtn.textContent = "Subscribe Privately";
    }
  };
  custBtn.style.display = ch.is_self ? "inline-block" : "none";
  custBtn.onclick = () => { deps.setMode(true); deps.switchTab("settings"); };

  currentChannelCreations = ch.creations || [];
  activeChannelKind = "all";
  document.querySelectorAll("#ch-tabs .ch-tab-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.chKind === "all");
  });
  renderChannelGrid();
}

let currentChannelCreations = [];
let activeChannelKind = "all";
export function renderChannelGrid() {
  const grid = document.getElementById("ch-videos-grid");
  grid.innerHTML = "";
  const filtered = activeChannelKind === "all"
    ? currentChannelCreations
    : currentChannelCreations.filter((item) => item.kind === activeChannelKind);
  if (!filtered.length) {
    grid.innerHTML = `<div class="card" style="grid-column:1/-1"><span class="muted">No items in this channel tab yet.</span></div>`;
    return;
  }
  for (const item of filtered) grid.appendChild(buildVideoCard(item));
}

export function initChannelLibrary(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.querySelectorAll("#ch-tabs .ch-tab-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      activeChannelKind = btn.dataset.chKind || "all";
      document.querySelectorAll("#ch-tabs .ch-tab-btn").forEach((b) => b.classList.toggle("active", b === btn));
      renderChannelGrid();
    });
  });

  // === Persistent Theme Switcher (Obsidian Cinema / Midnight Slate / Daylight Light) & Collapsible Sidebar ===
  (function initAppearancePrefs() {
    const savedTheme = localStorage.getItem("lp_ui_theme") || "cinema";
    const sel = document.getElementById("theme-switcher");
    function applyTheme(t) {
      if (t === "midnight" || t === "light") document.documentElement.setAttribute("data-theme", t);
      else document.documentElement.removeAttribute("data-theme");
      if (sel) sel.value = t;
    }
    applyTheme(savedTheme);
    sel?.addEventListener("change", (e) => {
      const val = e.target.value;
      localStorage.setItem("lp_ui_theme", val);
      applyTheme(val);
    });
    if (localStorage.getItem("lp_sidebar_collapsed") === "1") {
      document.body.classList.add("sidebar-collapsed");
    }
    document.getElementById("btn-toggle-sidebar")?.addEventListener("click", () => {
      document.body.classList.toggle("sidebar-collapsed");
      localStorage.setItem("lp_sidebar_collapsed", document.body.classList.contains("sidebar-collapsed") ? "1" : "0");
    });
  })();
}

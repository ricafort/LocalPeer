// Playlists, 0%-Cut Encrypted Memberships (`LP_PASS1`), Day-1 Atom RSS Feed,
// Auto-Start toggle, and Graceful Quit controls.

import { appState } from "./state.js";
import { escapeHtml, safeHref } from "./utils.js";

let deps = {
  buildVideoCard: () => document.createElement("div"),
  loadCreation: async () => {},
};

export async function loadPlaylists() {
  const res = await fetch("/api/playlists");
  if (!res.ok) return;
  const data = await res.json();
  appState.cachedPlaylists = data.playlists || [];

  const sel = document.getElementById("watch-pl-select");
  sel.innerHTML = `<option value="">+ Add to Playlist...</option>` +
    appState.cachedPlaylists.map((p) => `<option value="${escapeHtml(p.playlist_id)}">${escapeHtml(p.title)} (${(p.items || []).length})</option>`).join("");

  const box = document.getElementById("playlists-container");
  box.innerHTML = "";
  if (!appState.cachedPlaylists.length) {
    box.innerHTML = `<div class="card"><span class="muted">No playlists yet. Create one above to organize series, courses, or favorites!</span></div>`;
    return;
  }
  for (const pl of appState.cachedPlaylists) {
    const card = document.createElement("div");
    card.className = "card";
    const items = pl.items || [];
    card.innerHTML = `
      <div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">
        <div>
          <h3>${escapeHtml(pl.title)} <span class="pill">${items.length} video(s)</span></h3>
          <div class="muted" style="margin-top:4px">${escapeHtml(pl.description || "")}</div>
        </div>
        <div class="row" style="margin-top:0">
          ${items.length ? `<button class="btn sm" data-play-all="1">▶ Play All</button>` : ""}
          <button class="btn danger sm" data-del-pl="1">Delete</button>
        </div>
      </div>
      <div class="video-grid" style="margin-top:12px" data-pl-grid="1"></div>
    `;
    const grid = card.querySelector('[data-pl-grid="1"]');
    items.forEach((item, idx) => {
      const vc = deps.buildVideoCard(item);
      vc.addEventListener("click", (e) => {
        if (e.target.closest("button") || e.target.closest("[data-ch]") || e.target.closest("[data-safe-reveal]")) return;
        // Stop propagation so `buildVideoCard`'s bubble listener does not wipe `activePlaylist`
        // or fire a duplicate `/api/watch` request (`W4-P1-3`).
        e.stopPropagation();
        appState.activePlaylist = pl;
        appState.activePlaylistIdx = idx;
        deps.loadCreation(item, 0, true);
      }, true);
      grid.appendChild(vc);
    });
    const playAll = card.querySelector('[data-play-all="1"]');
    if (playAll) {
      playAll.addEventListener("click", () => {
        appState.activePlaylist = pl;
        appState.activePlaylistIdx = 0;
        deps.loadCreation(items[0], 0, true);
      });
    }
    card.querySelector('[data-del-pl="1"]').addEventListener("click", async () => {
      if (!confirm(`Delete playlist "${pl.title}"?`)) return;
      await fetch("/api/playlists/delete", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ playlist_id: pl.playlist_id }),
      });
      loadPlaylists();
    });
    box.appendChild(card);
  }
}

export async function loadMemberships() {
  const res = await fetch("/api/memberships");
  if (!res.ok) return;
  const data = await res.json();
  const tbody = document.getElementById("memberships-rows");
  tbody.innerHTML = "";
  const passes = data.passes || [];
  const kpiPasses = document.getElementById("earn-kpi-passes");
  if (kpiPasses) kpiPasses.textContent = String(passes.filter((p) => p.active).length);
  if (!passes.length) {
    tbody.innerHTML = `<tr><td colspan="4" class="muted">No membership passes issued or held yet.</td></tr>`;
    return;
  }
  for (const p of passes) {
    const tr = document.createElement("tr");
    const role = p.is_issued_by_me ? "Issued by You" : "Held Pass";
    const peerHex = p.is_issued_by_me ? p.member : p.creator;
    tr.innerHTML = `<td>${role}</td><td><span class="pill">${escapeHtml(p.tier_id)}</span></td><td class="mono">${escapeHtml(peerHex.slice(0, 20))}…</td><td><span class="pill ${p.active ? "online" : ""}">${p.active ? "Active" : "Expired"}</span></td>`;
    tbody.appendChild(tr);
  }
}

export async function importPassToken(token, statusEl, reloadVideo) {
  if (!token) { statusEl.textContent = "Paste a LP_PASS1:... pass token first."; return; }
  const res = await fetch("/api/memberships/import", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ pass_token: token }),
  });
  if (res.ok) {
    const info = await res.json();
    statusEl.textContent = `Unlocked tier "${info.tier_id}"!`;
    if (reloadVideo && appState.currentCreation) await deps.loadCreation(appState.currentCreation);
  } else {
    statusEl.textContent = "Pass rejected: " + (await res.text());
  }
}

export async function loadAutoStartStatus() {
  const res = await fetch("/api/autostart");
  if (!res.ok) return;
  const data = await res.json();
  document.getElementById("toggle-autostart").checked = !!data.enabled;
}

export function initPlaylistsAndMemberships(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.getElementById("btn-create-playlist").addEventListener("click", async () => {
    const title = document.getElementById("pl-new-title").value.trim();
    const description = document.getElementById("pl-new-desc").value.trim();
    const out = document.getElementById("pl-status");
    if (!title) { out.textContent = "Enter a playlist title first."; return; }
    const res = await fetch("/api/playlists/create", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ title, description }),
    });
    if (res.ok) {
      document.getElementById("pl-new-title").value = "";
      document.getElementById("pl-new-desc").value = "";
      out.textContent = "Playlist created!";
      await loadPlaylists();
    } else {
      out.textContent = "Error: " + (await res.text());
    }
  });

  document.getElementById("watch-pl-select").addEventListener("change", async (e) => {
    const playlist_id = e.target.value;
    if (!playlist_id || !appState.currentCreation) return;
    const res = await fetch("/api/playlists/add", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        playlist_id,
        creator: appState.currentCreation.creator,
        slug: appState.currentCreation.slug,
      }),
    });
    document.getElementById("social-sync-note").textContent = res.ok ? "Added video to playlist!" : "Error: " + (await res.text());
    e.target.value = "";
    loadPlaylists();
  });

  document.getElementById("btn-issue-pass").addEventListener("click", async () => {
    const member_channel_id = document.getElementById("mem-supporter-id").value.trim();
    const tier_id = document.getElementById("mem-tier-id").value.trim() || "supporter";
    const valid_days = parseInt(document.getElementById("mem-valid-days").value || "30", 10) || 30;
    const out = document.getElementById("mem-issue-status");
    const res = await fetch("/api/memberships/issue", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ member_channel_id, tier_id, valid_days }),
    });
    if (res.ok) {
      const info = await res.json();
      document.getElementById("issued-pass-box").value = info.pass_token;
      document.getElementById("issued-pass-row").style.display = "flex";
      out.textContent = `Issued signed X25519 pass for tier "${info.tier_id}"! Send this LP_PASS1 token directly to your supporter.`;
      loadMemberships();
    } else {
      out.textContent = "Error: " + (await res.text());
    }
  });

  document.getElementById("btn-copy-issued-pass").addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("issued-pass-box").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy LP_PASS1 Token"), 1400);
  });

  document.getElementById("btn-import-pass").addEventListener("click", () => {
    importPassToken(document.getElementById("sub-pass-token").value.trim(), document.getElementById("sub-pass-status"), false);
  });
  document.getElementById("btn-watch-unlock").addEventListener("click", () => {
    importPassToken(document.getElementById("watch-pass-token").value.trim(), document.getElementById("watch-pass-status"), true);
  });

  document.getElementById("btn-poll-rss").addEventListener("click", async () => {
    const out = document.getElementById("rss-poll-status");
    const grid = document.getElementById("rss-feed-grid");
    out.textContent = "Polling unauthenticated public Atom XML feeds (zero cookies / zero Google login)...";
    const res = await fetch("/api/subscriptions/poll-rss", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ feed_urls: [] }),
    });
    if (!res.ok) { out.textContent = "RSS error: " + (await res.text()); return; }
    const data = await res.json();
    const items = data.items || [];
    out.textContent = `Polled ${data.feeds_polled} channel feed(s) -> ${items.length} recent video(s).`;
    grid.innerHTML = "";
    if (!items.length) {
      grid.innerHTML = `<div class="muted">Import YouTube / FreeTube / NewPipe / OPML subscriptions above first, then click Refresh RSS Feeds.</div>`;
      return;
    }
    for (const item of items) {
      const card = document.createElement("div");
      card.className = "card";
      card.style.marginBottom = "0";
      const p2p = item.native_p2p_match;
      card.innerHTML = `
        <div style="font-weight:600;margin-bottom:6px">${escapeHtml(item.title)}</div>
        <div class="muted" style="margin-bottom:10px">${escapeHtml(item.channel_title)} · ${escapeHtml((item.published_rfc3339 || "").slice(0, 10))}</div>
        ${p2p
          ? `<button class="btn sm" data-watch-p2p="1">Watch Ad-Free Native P2P</button>`
          : `<a class="btn secondary sm" href="${safeHref(item.watch_url)}" target="_blank" rel="noopener noreferrer">Open External Video</a>`}
      `;
      if (p2p) {
        card.querySelector('[data-watch-p2p="1"]').addEventListener("click", async () => {
          const r = await fetch(`/api/resolve-watch?target=${encodeURIComponent(p2p.watch_target)}`);
          if (r.ok) deps.loadCreation(await r.json());
        });
      }
      grid.appendChild(card);
    }
  });

  document.getElementById("toggle-autostart").addEventListener("change", async (e) => {
    const enabled = e.target.checked;
    const out = document.getElementById("autostart-status");
    const res = await fetch("/api/autostart", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled }),
    });
    out.textContent = res.ok
      ? (enabled ? "Enabled! LocalPeer will start silently in System Tray on login." : "Auto-start disabled.")
      : "Error: " + (await res.text());
  });

  document.getElementById("btn-quit-localpeer").addEventListener("click", async () => {
    if (!confirm("Stop seeding your channel and quit LocalPeer?")) return;
    await fetch("/api/shutdown", { method: "POST" }).catch(() => {});
    document.body.innerHTML = `<div style="display:flex;align-items:center;justify-content:center;width:100vw;height:100vh;color:#e2e8f0;font-family:sans-serif"><div style="text-align:center"><h2>LocalPeer Stopped</h2><p style="color:#94a3b8;margin-top:8px">You can safely close this tab.</p></div></div>`;
  });
}

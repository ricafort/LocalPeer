// Discover feed, calm pagination, quiet update banner, peers strip, and global search.

import { appState } from "./state.js";
import { avatarInnerHtml, escapeHtml, safeHref } from "./utils.js";

let deps = {
  setMode: () => {},
  buildVideoCard: () => document.createElement('div'),
  openChannelPage: async () => {},
  openUploadModal: () => {},
  renderWotKnowledgeSearch: async () => {},
  switchTab: () => {},
};

const DISCOVER_PAGE_SIZE = 24;
let discoverNextOffset = 0;
let discoverHasMore = false;
let discoverTotalItems = 0;
let discoverLoadingMore = false;
let renderedDiscoverKeys = new Set();
let dismissedNewKeysSignature = "";

function buildPeerChipEl(p) {
  const chip = document.createElement("button");
  chip.type = "button";
  chip.className = "peer-chip";
  const idStr = typeof p.channel_id === "string" ? p.channel_id : "";
  const label = p.handle || p.display_name || (idStr ? `Peer ${idStr.slice(0, 8)}…` : "Online Peer");
  chip.innerHTML = `<span class="dot ${p.online ? "" : "off"}"></span><span>${escapeHtml(label)}</span>`;
  if (idStr) chip.addEventListener("click", () => deps.openChannelPage(idStr));
  return chip;
}

// Scoped peer strip (`v0.7.3` million-peer scaling):
// Homepage `#online-peers-strip` renders ONLY `featuredPeers` (followed, verified `@domain`,
// 2-hop WoT, or LAN channels, capped at 12) so millions of global peers never clutter Home.
// Raw swarm peers live inside the collapsed `#swarm-peers-details` inspector at the bottom.
function renderPeersStrip(featuredPeers, swarmPeers, onlineCount, totalPeerCount) {
  const pill = document.getElementById("peers-pill");
  pill.textContent = `Online · ${onlineCount}`;
  pill.classList.toggle("net", onlineCount > 0);
  document.getElementById("stat-peers").textContent = onlineCount;

  const strip = document.getElementById("online-peers-strip");
  if (strip) {
    strip.innerHTML = "";
    const featured = featuredPeers || [];
    strip.style.display = featured.length > 0 ? "" : "none";
    for (const p of featured) {
      strip.appendChild(buildPeerChipEl(p));
    }
  }

  const summaryEl = document.getElementById("swarm-peers-summary");
  const total = typeof totalPeerCount === "number" ? totalPeerCount : (swarmPeers || []).length;
  if (summaryEl) {
    summaryEl.textContent = `Swarm Network Peers (${onlineCount} online · ${total} discovered)`;
  }
  const drawerList = document.getElementById("swarm-peers-drawer-list");
  if (drawerList) {
    drawerList.innerHTML = "";
    const list = swarmPeers || [];
    if (!list.length) {
      drawerList.innerHTML = `<span class="muted" style="font-size:12.5px">No remote swarm peers discovered yet.</span>`;
    } else {
      for (const p of list) {
        drawerList.appendChild(buildPeerChipEl(p));
      }
    }
  }
}

function updateDiscoverUnverifiedButton(data) {
  const unvBtn = document.getElementById("btn-toggle-unverified");
  if (!unvBtn) return;
  const qCount = Number(data.quarantined_unverified_count || 0);
  if (appState.includeUnverifiedDiscover) {
    unvBtn.textContent = "Showing Unverified (Click for Trusted Only)";
    unvBtn.style.borderColor = "rgba(245,158,11,0.55)";
    unvBtn.style.color = "#fbbf24";
  } else {
    unvBtn.textContent = qCount > 0 ? `Trusted Only ✓ (${qCount} quarantined)` : "Trusted Only ✓";
    unvBtn.style.borderColor = "";
    unvBtn.style.color = "";
  }
}

function updateDiscoverPaginationBar() {
  const bar = document.getElementById("discover-pagination-bar");
  const summary = document.getElementById("discover-pagination-summary");
  const btn = document.getElementById("btn-discover-load-more");
  if (!bar || !summary || !btn) return;
  const shown = appState.allKnownItems.length;
  const total = Math.max(discoverTotalItems, shown);
  if (!discoverHasMore && total <= DISCOVER_PAGE_SIZE) {
    bar.style.display = "none";
    return;
  }
  bar.style.display = "block";
  summary.textContent = `Showing ${shown} of ${total} videos`;
  if (discoverHasMore) {
    const remaining = Math.max(1, Math.min(DISCOVER_PAGE_SIZE, total - shown));
    btn.style.display = "inline-flex";
    btn.disabled = discoverLoadingMore;
    btn.textContent = discoverLoadingMore ? "Loading..." : `Load More Videos (+${remaining})`;
  } else {
    btn.style.display = "none";
  }
}

function hideNewVideosBanner() {
  const b = document.getElementById("new-videos-banner");
  if (b) b.style.display = "none";
}

// Quiet background update check (`v0.7.3`): NEVER clears or rebuilds `#discover-grid` on a timer!
// Updates the online peer counter silently and displays a calm YouTube/Bluesky-style banner pill
// ONLY when unseen videos arrive so the user refreshes strictly when they choose.
export async function checkDiscoverUpdatesQuietly() {
  if (document.hidden || discoverLoadingMore) return;
  const tabEl = document.getElementById("tab-discover");
  if (!tabEl || !tabEl.classList.contains("active")) return;

  const q = document.getElementById("global-search").value.trim();
  const url = `/api/discover?q=${encodeURIComponent(q)}&topic=${encodeURIComponent(appState.activeTopic)}&scope=${encodeURIComponent(appState.activeScope)}&kind=${encodeURIComponent(appState.activeKind)}&internet=false&include_unverified=${appState.includeUnverifiedDiscover ? "true" : "false"}&limit=${DISCOVER_PAGE_SIZE}&offset=0`;
  try {
    const res = await fetch(url);
    if (!res.ok) return;
    const data = await res.json();
    if (data.class1a_search_blocked) return;

    updateDiscoverUnverifiedButton(data);
    const pill = document.getElementById("peers-pill");
    const onlineCount = data.online_peer_count || 0;
    if (pill) {
      pill.textContent = `Online · ${onlineCount}`;
      pill.classList.toggle("net", onlineCount > 0);
    }
    const statPeers = document.getElementById("stat-peers");
    if (statPeers) statPeers.textContent = onlineCount;
    const summaryEl = document.getElementById("swarm-peers-summary");
    if (summaryEl) {
      const totalPeers = typeof data.total_peer_count === "number" ? data.total_peer_count : (data.peers || []).length;
      summaryEl.textContent = `Swarm Network Peers (${onlineCount} online · ${totalPeers} discovered)`;
    }

    const topKeys = Array.isArray(data.top_item_keys)
      ? data.top_item_keys
      : (data.items || []).map((i) => `${i.creator}/${i.slug}`);
    const unseen = topKeys.filter((k) => !renderedDiscoverKeys.has(k));
    if (unseen.length > 0) {
      const sig = unseen.join("|");
      if (sig !== dismissedNewKeysSignature) {
        const bannerEl = document.getElementById("new-videos-banner");
        const textEl = document.getElementById("new-videos-banner-text");
        if (bannerEl && textEl) {
          textEl.textContent =
            unseen.length === 1
              ? "1 new video discovered on the P2P network"
              : `${unseen.length} new videos discovered on the P2P network`;
          bannerEl.dataset.pendingSig = sig;
          bannerEl.style.display = "block";
        }
      }
    } else {
      hideNewVideosBanner();
    }
  } catch (_) {
    // Ignore transient loopback check errors during background polling.
  }
}

export async function refreshDiscover(searchInternet = false, appendMore = false) {
  const q = document.getElementById("global-search").value.trim();
  const banner = document.getElementById("search-banner");
  const deterrenceEl = document.getElementById("class1a-deterrence-banner");
  if (appendMore) {
    if (!discoverHasMore || discoverLoadingMore) return;
    discoverLoadingMore = true;
    updateDiscoverPaginationBar();
  } else {
    hideNewVideosBanner();
    dismissedNewKeysSignature = "";
  }

  if (searchInternet && !appendMore) {
    banner.style.display = "block";
    banner.textContent = q ? `Searching LocalPeer P2P internet for "${q}"...` : "Discovering online LocalPeer creators...";
  }

  const reqOffset = appendMore ? discoverNextOffset : 0;
  const url = `/api/discover?q=${encodeURIComponent(q)}&topic=${encodeURIComponent(appState.activeTopic)}&scope=${encodeURIComponent(appState.activeScope)}&kind=${encodeURIComponent(appState.activeKind)}&internet=${searchInternet && !appendMore ? "true" : "false"}&include_unverified=${appState.includeUnverifiedDiscover ? "true" : "false"}&limit=${DISCOVER_PAGE_SIZE}&offset=${reqOffset}`;
  try {
    const res = await fetch(url);
    if (!res.ok) return;
    const data = await res.json();

    updateDiscoverUnverifiedButton(data);

    if (data.class1a_search_blocked) {
      appState.allKnownItems = [];
      renderedDiscoverKeys.clear();
      discoverHasMore = false;
      discoverNextOffset = 0;
      discoverTotalItems = 0;
      updateDiscoverPaginationBar();
      banner.style.display = "none";
      const wotBox = document.getElementById("wot-knowledge-results");
      if (wotBox) wotBox.style.display = "none";
      if (deterrenceEl) {
        const helplinesHtml = (data.helplines || [])
          .map(
            (h) =>
              `<a class="btn secondary sm" href="${safeHref(h.url)}" target="_blank" rel="noopener noreferrer">${escapeHtml(h.agency)} ↗</a>`
          )
          .join(" ");
        deterrenceEl.innerHTML = `
          <strong style="color:#fb7185;font-size:15px">⚠ Prohibited Class 1A Search Blocked</strong>
          <p class="muted" style="margin:6px 0 12px">${escapeHtml(data.class1a_warning || "This query is blocked under illegal-content prevention standards.")}</p>
          <div class="row" style="margin-top:0;flex-wrap:wrap;gap:8px">${helplinesHtml}</div>
        `;
        deterrenceEl.style.display = "block";
      }
      document.getElementById("discover-grid").innerHTML = "";
      return;
    }
    if (deterrenceEl) {
      deterrenceEl.style.display = "none";
      deterrenceEl.innerHTML = "";
    }

    const incomingItems = data.items || [];
    discoverTotalItems = typeof data.total_items === "number" ? data.total_items : incomingItems.length;
    discoverHasMore = Boolean(data.has_more);
    discoverNextOffset = typeof data.next_offset === "number" ? data.next_offset : reqOffset + incomingItems.length;

    renderPeersStrip(
      data.featured_peers || [],
      data.peers || [],
      data.online_peer_count || 0,
      data.total_peer_count
    );

    const grid = document.getElementById("discover-grid");
    if (appendMore) {
      for (const item of incomingItems) {
        const key = `${item.creator}/${item.slug}`;
        if (!renderedDiscoverKeys.has(key)) {
          renderedDiscoverKeys.add(key);
          appState.allKnownItems.push(item);
          grid.appendChild(deps.buildVideoCard(item));
        }
      }
      updateDiscoverPaginationBar();
      return;
    }

    appState.allKnownItems = incomingItems;
    renderedDiscoverKeys = new Set(incomingItems.map((i) => `${i.creator}/${i.slug}`));
    if (searchInternet) {
      banner.textContent = q ? `Found ${discoverTotalItems} result(s) for "${q}"` : "";
      if (!banner.textContent) banner.style.display = "none";
    }

    await deps.renderWotKnowledgeSearch(q);

    grid.innerHTML = "";
    if (!appState.allKnownItems.length) {
      updateDiscoverPaginationBar();
      grid.innerHTML = `<div class="card" style="grid-column:1/-1;text-align:center;padding:34px">
        <strong style="font-size:16px">No videos found yet</strong>
        <p class="muted" style="margin:8px 0 16px">Click <strong>+ Create</strong> to upload your first video, or search any online creator by <code>@handle</code>, <code>#topic</code>, or title.</p>
        <button class="btn" id="btn-empty-create">+ Upload Video</button>
      </div>`;
      document.getElementById("btn-empty-create")?.addEventListener("click", deps.openUploadModal);
      return;
    }
    for (const item of appState.allKnownItems) grid.appendChild(deps.buildVideoCard(item));
    updateDiscoverPaginationBar();
  } finally {
    discoverLoadingMore = false;
    updateDiscoverPaginationBar();
  }
}

export function runGlobalSearch() {
  if (appState.isStudioMode) deps.setMode(false);
  deps.switchTab("discover");
  refreshDiscover(true);
}

export function initDiscover(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.getElementById("btn-global-search").addEventListener("click", runGlobalSearch);
  document.getElementById("global-search").addEventListener("keydown", (e) => {
    if (e.key === "Enter") runGlobalSearch();
  });
  document.querySelectorAll("#topic-bar .topic-pill").forEach((pill) => {
    pill.addEventListener("click", () => {
      document.querySelectorAll("#topic-bar .topic-pill").forEach((p) => p.classList.remove("active"));
      pill.classList.add("active");
      appState.activeTopic = pill.dataset.topic;
      refreshDiscover(true);
    });
  });
  document.querySelectorAll(".scope-pill").forEach((pill) => {
    pill.addEventListener("click", () => {
      document.querySelectorAll(".scope-pill").forEach((p) => p.classList.remove("active"));
      pill.classList.add("active");
      appState.activeScope = pill.dataset.scope;
      refreshDiscover(false);
    });
  });
  document.getElementById("btn-toggle-unverified")?.addEventListener("click", () => {
    appState.includeUnverifiedDiscover = !appState.includeUnverifiedDiscover;
    refreshDiscover(false);
  });
  document.getElementById("btn-refresh-discover")?.addEventListener("click", () => {
    refreshDiscover(true);
  });
  document.getElementById("btn-apply-new-videos")?.addEventListener("click", () => {
    refreshDiscover(false);
  });
  document.getElementById("btn-dismiss-new-videos")?.addEventListener("click", () => {
    const bannerEl = document.getElementById("new-videos-banner");
    if (bannerEl?.dataset?.pendingSig) {
      dismissedNewKeysSignature = bannerEl.dataset.pendingSig;
    }
    hideNewVideosBanner();
  });
  document.getElementById("btn-discover-load-more")?.addEventListener("click", () => {
    refreshDiscover(false, true);
  });

  document.getElementById("btn-dht-find").addEventListener("click", async () => {
    const target = document.getElementById("dht-target").value.trim();
    const out = document.getElementById("dht-status");
    if (!target) { out.textContent = "Paste a ChannelId or Peer Ticket first."; return; }
    out.textContent = "Connecting over iroh 1.5...";
    const res = await fetch("/api/discover-peer", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ target }),
    });
    if (res.ok) {
      const info = await res.json();
      out.textContent = `Connected to ${info.handle || info.channel_id.slice(0, 12)} (${info.creations_discovered} videos).`;
      await refreshDiscover(false);
    } else {
      out.textContent = "Error: " + (await res.text());
    }
  });

}

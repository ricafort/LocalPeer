import {
  avatarInnerHtml, avatarLetter, bindTimestampClicks, escapeHtml, fmtAgo, fmtBytes,
  fmtDuration, prepareImageForUpload, renderTextWithTimestamps, safeHref, uploadBinaryWithProgress,
} from "./modules/utils.js";
import { initSeedboxAndVault, loadVaultAndLanStatus } from "./modules/seedbox_bandwidth.js";
import { initRecoveryControls, updateRecoveryBackupUI } from "./modules/recovery.js";
import {
  applyFamilyModeChrome, closeReportIllegalModal, initSafetySuite, loadSafetyPolicy,
} from "./modules/safety_suite.js";
import { initDeviceSync, loadDeviceSyncSubkeys } from "./modules/device_sync.js";
import { initWotPacks, loadWotSummary, renderWotKnowledgeSearch } from "./modules/wot_packs.js";
import {
  initPublishSyndication, loadDomainVerifyKit, loadMirrorUploadConfig, loadNetworkScaleSettings,
  loadSocialAnnounceConfig, loadSyncConfig, openPromoteCreation, startReplaceMedia, syncPublicBaseUrlUi,
} from "./modules/publish_syndication.js";
import { appState } from "./modules/state.js";
import { initUploadWizard, openEditCreation, openUploadModal } from "./modules/upload_wizard.js";
import { initEarnHub, loadEarnMediaKit, renderEarnHub } from "./modules/earn_hub.js";
import { initLiveStudio, openLiveWatch, refreshLiveStreams } from "./modules/live_studio.js";
import {
  importPassToken, initPlaylistsAndMemberships, loadAutoStartStatus, loadMemberships, loadPlaylists,
} from "./modules/playlists_memberships.js";
import { initWatchPlayer, loadCreation } from "./modules/watch_player.js";

    let activeTopic = "all";
    let activeScope = "all";
    let activeKind = "all";
    let includeUnverifiedDiscover = false;
    let isRestoringRoute = false;

    const STUDIO_TABS = new Set(["dashboard", "content", "live-studio", "analytics", "community", "earn", "settings"]);
    const VIEWER_TABS = new Set(["discover", "subscriptions", "history", "watchlater", "liked", "playlists"]);

    function setRouteHash(nextHash, replace = false) {
      if (isRestoringRoute || !nextHash) return;
      const normalized = nextHash.startsWith("#") ? nextHash : "#" + nextHash;
      if (window.location.hash === normalized) return;
      // Preserve clean URL path without stale `?watch=` / `?channel=` query params when user navigates away.
      const basePath = window.location.pathname || "/";
      try {
        if (replace) history.replaceState(null, "", basePath + normalized);
        else history.pushState(null, "", basePath + normalized);
      } catch (_) {
        window.location.hash = normalized;
      }
    }

    function applyModeChrome(studio) {
      appState.isStudioMode = studio;
      document.getElementById("nav-viewer-mode").style.display = studio ? "none" : "block";
      document.getElementById("nav-studio-mode").style.display = studio ? "block" : "none";
      document.getElementById("mode-badge").style.display = studio ? "inline-block" : "none";
      document.getElementById("btn-mode-toggle").textContent = studio ? "Back to Viewer" : "Studio";
    }

    function setMode(studio, targetTab = null, opts = {}) {
      applyModeChrome(studio);
      switchTab(targetTab || (studio ? "dashboard" : "discover"), opts);
    }

    function switchTab(tab, opts = {}) {
      // Keep sidebar chrome aligned with the active tab even when jumped via URL hash or button.
      if (STUDIO_TABS.has(tab) && !appState.isStudioMode) applyModeChrome(true);
      else if ((VIEWER_TABS.has(tab) || tab === "viewer" || tab === "channel" || tab === "live-watch") && appState.isStudioMode) {
        applyModeChrome(false);
      }

      // Stop watch-history polling cleanly whenever leaving the Watch panel (`W4-P1-8`).
      if (tab !== "viewer" && appState.historyTimer) {
        clearInterval(appState.historyTimer);
        appState.historyTimer = null;
      }

      document.querySelectorAll(".nav-btn").forEach((b) => {
        const matchesTab = b.dataset.tab === tab;
        const matchesKind = !b.dataset.kind || b.dataset.kind === activeKind;
        b.classList.toggle("active", matchesTab && matchesKind);
      });
      document.querySelectorAll(".panel").forEach((p) => p.classList.toggle("active", p.id === "tab-" + tab));

      if (!opts.skipHash) {
        if (STUDIO_TABS.has(tab)) {
          const hashTab = tab === "settings" ? "customization" : tab;
          setRouteHash(`#studio/${hashTab}`, !!opts.replaceHash);
        } else if (VIEWER_TABS.has(tab)) {
          const kindSuffix = (tab === "discover" && activeKind && activeKind !== "all")
            ? `/${encodeURIComponent(activeKind)}`
            : "";
          setRouteHash(`#viewer/${tab}${kindSuffix}`, !!opts.replaceHash);
        } else if (tab === "channel" && appState.currentChannelId) {
          setRouteHash(`#channel/${encodeURIComponent(appState.currentChannelId)}`, !!opts.replaceHash);
        } else if (tab === "viewer" && appState.currentCreation?.creator && appState.currentCreation?.blob) {
          setRouteHash(
            `#watch/${encodeURIComponent(appState.currentCreation.creator)}/${encodeURIComponent(appState.currentCreation.blob)}`,
            !!opts.replaceHash
          );
        }
      }

      if (tab === "dashboard") loadDashboard();
      if (tab === "analytics") loadAnalytics();
      if (tab === "community") { loadSubscribers(); loadInbox(); loadDisputes(); }
      if (tab === "live-studio") refreshLiveStreams();
      if (tab === "playlists") loadPlaylists();
      if (tab === "earn") { loadMemberships(); renderEarnHub(); loadEarnMediaKit(); }
      if (["history", "watchlater", "liked"].includes(tab)) loadLibrary();
    }

    document.querySelectorAll(".nav-btn[data-tab]").forEach((btn) => {
      btn.addEventListener("click", () => {
        if (btn.dataset.kind) {
          activeKind = btn.dataset.kind;
          refreshDiscover(false);
        } else if (btn.dataset.tab === "discover" && activeKind !== "all") {
          activeKind = "all";
          refreshDiscover(false);
        }
        switchTab(btn.dataset.tab);
      });
    });
    document.getElementById("btn-enter-studio").addEventListener("click", () => setMode(true));
    document.getElementById("btn-exit-studio").addEventListener("click", () => setMode(false));
    document.getElementById("btn-mode-toggle").addEventListener("click", () => setMode(!appState.isStudioMode));
    document.getElementById("btn-go-live").addEventListener("click", () => {
      setMode(true, "live-studio");
    });
    document.getElementById("btn-my-channel").addEventListener("click", () => {
      if (appState.statusData?.channel_id) openChannelPage(appState.statusData.channel_id);
    });
    document.getElementById("top-avatar").addEventListener("click", () => {
      if (appState.statusData?.channel_id) openChannelPage(appState.statusData.channel_id);
    });
    document.getElementById("brand-home").addEventListener("click", () => {
      activeKind = "all";
      activeTopic = "all";
      document.getElementById("global-search").value = "";
      setMode(false);
      refreshDiscover(true);
    });


    async function toggleWatchLater(creator, slug, btnEl) {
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

    function buildVideoCard(item, resumeSec = 0) {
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
      card.addEventListener("click", () => loadCreation(item, resumeSec));
      return card;
    }

    async function loadLibrary() {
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

    async function openChannelPage(channelId, opts = {}) {
      appState.currentChannelId = channelId;
      if (appState.isStudioMode) applyModeChrome(false);
      switchTab("channel", opts);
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
            await refresh();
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
          await refresh();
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
          await refresh();
          await openChannelPage(ch.channel_id);
        } else {
          privSubBtn.textContent = "Subscribe Privately";
        }
      };
      custBtn.style.display = ch.is_self ? "inline-block" : "none";
      custBtn.onclick = () => { setMode(true); switchTab("settings"); };

      currentChannelCreations = ch.creations || [];
      activeChannelKind = "all";
      document.querySelectorAll("#ch-tabs .ch-tab-btn").forEach((b) => {
        b.classList.toggle("active", b.dataset.chKind === "all");
      });
      renderChannelGrid();
    }

    let currentChannelCreations = [];
    let activeChannelKind = "all";
    function renderChannelGrid() {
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
      if (idStr) chip.addEventListener("click", () => openChannelPage(idStr));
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
      if (includeUnverifiedDiscover) {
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
    async function checkDiscoverUpdatesQuietly() {
      if (document.hidden || discoverLoadingMore) return;
      const tabEl = document.getElementById("tab-discover");
      if (!tabEl || !tabEl.classList.contains("active")) return;

      const q = document.getElementById("global-search").value.trim();
      const url = `/api/discover?q=${encodeURIComponent(q)}&topic=${encodeURIComponent(activeTopic)}&scope=${encodeURIComponent(activeScope)}&kind=${encodeURIComponent(activeKind)}&internet=false&include_unverified=${includeUnverifiedDiscover ? "true" : "false"}&limit=${DISCOVER_PAGE_SIZE}&offset=0`;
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

    async function refreshDiscover(searchInternet = false, appendMore = false) {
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
      const url = `/api/discover?q=${encodeURIComponent(q)}&topic=${encodeURIComponent(activeTopic)}&scope=${encodeURIComponent(activeScope)}&kind=${encodeURIComponent(activeKind)}&internet=${searchInternet && !appendMore ? "true" : "false"}&include_unverified=${includeUnverifiedDiscover ? "true" : "false"}&limit=${DISCOVER_PAGE_SIZE}&offset=${reqOffset}`;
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
              grid.appendChild(buildVideoCard(item));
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

        await renderWotKnowledgeSearch(q);

        grid.innerHTML = "";
        if (!appState.allKnownItems.length) {
          updateDiscoverPaginationBar();
          grid.innerHTML = `<div class="card" style="grid-column:1/-1;text-align:center;padding:34px">
            <strong style="font-size:16px">No videos found yet</strong>
            <p class="muted" style="margin:8px 0 16px">Click <strong>+ Create</strong> to upload your first video, or search any online creator by <code>@handle</code>, <code>#topic</code>, or title.</p>
            <button class="btn" id="btn-empty-create">+ Upload Video</button>
          </div>`;
          document.getElementById("btn-empty-create")?.addEventListener("click", openUploadModal);
          return;
        }
        for (const item of appState.allKnownItems) grid.appendChild(buildVideoCard(item));
        updateDiscoverPaginationBar();
      } finally {
        discoverLoadingMore = false;
        updateDiscoverPaginationBar();
      }
    }

    function runGlobalSearch() {
      if (appState.isStudioMode) setMode(false);
      switchTab("discover");
      refreshDiscover(true);
    }
    document.getElementById("btn-global-search").addEventListener("click", runGlobalSearch);
    document.getElementById("global-search").addEventListener("keydown", (e) => {
      if (e.key === "Enter") runGlobalSearch();
    });
    document.querySelectorAll("#topic-bar .topic-pill").forEach((pill) => {
      pill.addEventListener("click", () => {
        document.querySelectorAll("#topic-bar .topic-pill").forEach((p) => p.classList.remove("active"));
        pill.classList.add("active");
        activeTopic = pill.dataset.topic;
        refreshDiscover(true);
      });
    });
    document.querySelectorAll(".scope-pill").forEach((pill) => {
      pill.addEventListener("click", () => {
        document.querySelectorAll(".scope-pill").forEach((p) => p.classList.remove("active"));
        pill.classList.add("active");
        activeScope = pill.dataset.scope;
        refreshDiscover(false);
      });
    });
    document.getElementById("btn-toggle-unverified")?.addEventListener("click", () => {
      includeUnverifiedDiscover = !includeUnverifiedDiscover;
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

    async function loadDashboard() {
      const [anRes, inRes] = await Promise.all([fetch("/api/analytics"), fetch("/api/inbox")]);
      if (anRes.ok) {
        const an = await anRes.json();
        const s = an.summary || {};
        document.getElementById("dash-subscribers").textContent = s.total_subscribers || 0;
        const dashViewsEl = document.getElementById("dash-views");
        if (dashViewsEl) dashViewsEl.textContent = s.total_views || 0;
        const dashViewsBreakEl = document.getElementById("dash-views-breakdown");
        if (dashViewsBreakEl) {
          dashViewsBreakEl.textContent = `Direct P2P: ${s.total_direct_p2p_streams || 0} · 30s Swarm: ${s.total_swarm_views || 0} · Web: ${s.total_web_portal_views || 0}`;
        }
        document.getElementById("dash-likes").textContent = s.total_likes || 0;
        document.getElementById("dash-comments").textContent = s.total_comments || 0;
        document.getElementById("dash-vault-line").textContent = `Vault: ${fmtBytes(s.vault_bytes || 0)} · Auto-pinned: ${fmtBytes(s.auto_pinned_bytes || 0)}`;
        const latestBox = document.getElementById("dash-latest-video");
        const v = (an.per_video || [])[0];
        if (v) {
          latestBox.innerHTML = `
            ${v.thumbnail_url ? `<img src="${v.thumbnail_url}" class="thumb-preview" style="margin-bottom:10px" />` : ""}
            <strong style="color:var(--text)">${escapeHtml(v.title)}</strong>
            <div class="muted" style="margin-top:6px">Views: ${v.views || 0} · Likes: ${v.likes} · Dislikes: ${v.dislikes} · Comments: ${v.comments}</div>
          `;
        }
      }
      if (inRes.ok) {
        const inbox = await inRes.json();
        const box = document.getElementById("dash-latest-comments");
        const top3 = (inbox.comments || []).slice(0, 3);
        box.innerHTML = top3.length
          ? top3.map((c) => `<div style="padding:8px 0;border-bottom:1px solid var(--border)"><strong style="color:var(--text)">${escapeHtml(c.author_handle)}</strong> <span class="muted">on ${escapeHtml(c.creation_title)}</span><div style="margin-top:3px;color:var(--text)">${escapeHtml(c.body_md)}</div></div>`).join("")
          : "No comments yet.";
      }
    }
    document.getElementById("btn-dash-goto-inbox").addEventListener("click", () => switchTab("community"));
    document.getElementById("btn-dash-goto-subs")?.addEventListener("click", () => switchTab("community"));
    document.getElementById("btn-dash-goto-analytics")?.addEventListener("click", () => switchTab("analytics"));

    async function loadSubscribers() {
      const res = await fetch("/api/subscribers");
      if (!res.ok) return;
      const data = await res.json();
      const totalEl = document.getElementById("comm-subs-total");
      if (totalEl) totalEl.textContent = String(data.total_subscribers || 0);
      const dashSub = document.getElementById("dash-subscribers");
      if (dashSub) dashSub.textContent = String(data.total_subscribers || 0);
      const tbody = document.getElementById("subscribers-rows");
      if (!tbody) return;
      tbody.innerHTML = "";
      const list = data.subscribers || [];
      if (!list.length) {
        tbody.innerHTML = `<tr><td colspan="5" class="muted">No public subscribers synced yet. When viewers click Subscribe on your channel, their cryptographically verified receipt appears here automatically.</td></tr>`;
        return;
      }
      for (const s of list) {
        const tr = document.createElement("tr");
        const when = s.subscribed_at ? new Date(s.subscribed_at * 1000).toLocaleDateString() : "—";
        tr.innerHTML = `
          <td>
            <div style="display:flex;align-items:center;gap:8px;cursor:pointer" class="sub-open-ch">
              <div class="avatar sm">${avatarInnerHtml(s.avatar_url, s.handle)}</div>
              <div>
                <strong>${escapeHtml(s.display_name || s.handle)}</strong>
                <div class="muted mono" style="font-size:11.5px">${escapeHtml(s.handle)}</div>
              </div>
            </div>
          </td>
          <td class="mono muted" style="font-size:12px">${escapeHtml(s.channel_id.slice(0, 18))}…</td>
          <td><span class="pill ${s.online ? "online" : ""}">${s.online ? "Online" : "Offline"}</span></td>
          <td class="muted" style="font-size:12px">${escapeHtml(when)}</td>
          <td><button class="btn secondary sm sub-issue-pass-btn">Issue Pass →</button></td>
        `;
        tr.querySelector(".sub-open-ch").addEventListener("click", () => openChannelPage(s.channel_id));
        tr.querySelector(".sub-issue-pass-btn").addEventListener("click", () => {
          switchTab("earn");
          const inp = document.getElementById("mem-supporter-id");
          if (inp) {
            inp.value = s.channel_id;
            inp.scrollIntoView({ behavior: "smooth", block: "center" });
            inp.focus();
          }
        });
        tbody.appendChild(tr);
      }
    }
    document.getElementById("btn-refresh-subs")?.addEventListener("click", loadSubscribers);

    async function loadAnalytics() {
      const res = await fetch("/api/analytics");
      if (!res.ok) return;
      const data = await res.json();
      const s = data.summary || {};
      const tvEl = document.getElementById("an-total-views");
      const vbEl = document.getElementById("an-views-breakdown");
      const soEl = document.getElementById("an-seeded-out");
      if (tvEl) tvEl.textContent = String(s.total_views || 0);
      if (vbEl) vbEl.textContent = `${s.total_direct_p2p_streams || 0} P2P · ${s.total_swarm_views || 0} Swarm · ${s.total_web_portal_views || 0} Web`;
      if (soEl) soEl.textContent = fmtBytes(s.total_outbound_bytes_seeded || 0);
      document.getElementById("an-vault-bytes").textContent = fmtBytes(s.vault_bytes || 0);
      document.getElementById("an-reactions").textContent = `${s.total_likes || 0} / ${s.total_dislikes || 0}`;
      document.getElementById("an-comments").textContent = s.total_comments || 0;
      document.getElementById("an-autopin").textContent = `${fmtBytes(s.auto_pinned_bytes || 0)} (${s.auto_pinned_blobs || 0})`;
      document.getElementById("an-peers").textContent = `${data.online_peer_count || 0} / ${data.total_peers_seen || 0}`;
      document.getElementById("an-fetched").textContent = fmtBytes(data.session_bytes_fetched || 0);

      const sh = data.swarm_health || {};
      const bySrc = sh.peers_by_source || {};
      document.getElementById("an-discovery-pill").textContent = sh.public_discovery ? "Public Discovery: ON" : "Public Discovery: Unlisted";
      document.getElementById("swarm-health-box").innerHTML = `
        <div><strong>QUIC EndpointId:</strong> <span class="mono">${escapeHtml(sh.endpoint_id || "—")}</span></div>
        <div><strong>Peers by Transport:</strong> LAN mDNS: <strong>${bySrc.lan_mdns || 0}</strong> · Gossip Mesh: <strong>${bySrc.gossip || 0}</strong> · Mainline DHT: <strong>${bySrc.dht || 0}</strong> · Bootstrap: <strong>${bySrc.bootstrap || 0}</strong></div>
        <div><strong>Auto-Pin Budget:</strong> ${fmtBytes(sh.vault_budget_bytes || 0)} (${sh.auto_pin_enabled ? "Co-Seeding Active" : "Paused"}) · <strong>Relays:</strong> ${escapeHtml((sh.relay_urls || []).join(", ") || "Direct QUIC / Offline")}</div>
      `;

      const tbody = document.getElementById("analytics-rows");
      tbody.innerHTML = "";
      if (!data.per_video?.length) {
        tbody.innerHTML = `<tr><td colspan="8" class="muted">Publish a video to see verified engagement metrics.</td></tr>`;
        return;
      }
      for (const v of data.per_video) {
        const tr = document.createElement("tr");
        const vSub = `${v.direct_p2p_streams || 0} P2P · ${v.swarm_views || 0} Swarm · ${v.web_portal_views || 0} Web`;
        tr.innerHTML = `<td><strong>${escapeHtml(v.title)}</strong></td><td><strong>${v.views || 0}</strong><div class="muted" style="font-size:11px">${vSub}</div></td><td>${fmtBytes(v.outbound_bytes_seeded || 0)}</td><td>${fmtBytes(v.byte_len)}</td><td>${v.likes}</td><td>${v.dislikes}</td><td>${v.comments}</td><td class="muted">${fmtAgo(v.published_at)}</td>`;
        tbody.appendChild(tr);
      }
    }
    document.getElementById("btn-refresh-analytics").addEventListener("click", loadAnalytics);

    async function moderateComment(slug, commentId, action, reloadTarget) {
      await fetch("/api/moderate", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ creation_slug: slug, comment_id: commentId, action }),
      });
      if (reloadTarget === "inbox") await loadInbox();
      else await loadSocial();
    }

    async function loadInbox() {
      const res = await fetch("/api/inbox");
      if (!res.ok) return;
      const data = await res.json();
      const list = document.getElementById("inbox-list");
      list.innerHTML = "";
      if (!data.comments?.length) {
        list.innerHTML = `<div class="muted">No comments received on your videos yet.</div>`;
        return;
      }
      for (const c of data.comments) {
        const row = document.createElement("div");
        row.className = "comment-row";
        const badges = [
          c.pinned ? '<span class="badge pin">Pinned</span>' : "",
          c.hearted ? '<span class="badge heart">♥ Hearted</span>' : "",
          c.hidden ? '<span class="badge hide">Hidden in thread</span>' : "",
        ].join("");
        row.innerHTML = `
          <div class="avatar sm">${escapeHtml(avatarLetter(c.author_handle))}</div>
          <div style="flex:1;min-width:0">
            <div><strong>${escapeHtml(c.author_handle)}</strong> <span class="muted">on <em>${escapeHtml(c.creation_title)}</em> · ${fmtAgo(c.created_at)}</span>${badges}</div>
            <div style="margin-top:4px">${escapeHtml(c.body_md)}</div>
            <div class="row" style="margin-top:8px">
              <button class="btn secondary sm" data-mod="pin">${c.pinned ? "Unpin" : "Pin"}</button>
              <button class="btn secondary sm" data-mod="heart">${c.hearted ? "Unheart" : "♥ Heart"}</button>
              <button class="btn secondary sm" data-mod="hide">${c.hidden ? "Unhide" : "Hide in thread"}</button>
            </div>
          </div>
        `;
        row.querySelector('[data-mod="pin"]').addEventListener("click", () => moderateComment(c.creation_slug, c.comment_id, "pin", "inbox"));
        row.querySelector('[data-mod="heart"]').addEventListener("click", () => moderateComment(c.creation_slug, c.comment_id, "heart", "inbox"));
        row.querySelector('[data-mod="hide"]').addEventListener("click", () => moderateComment(c.creation_slug, c.comment_id, "hide", "inbox"));
        list.appendChild(row);
      }
    }
    document.getElementById("btn-refresh-inbox").addEventListener("click", () => { loadInbox(); loadDisputes(); });

    async function loadDisputes() {
      const box = document.getElementById("disputes-list");
      const res = await fetch("/api/disputes");
      if (!res.ok) return;
      const data = await res.json();
      box.innerHTML = "";
      if (!data.disputes?.length) {
        box.innerHTML = `<div class="muted">No copyright or provenance disputes received.</div>`;
        return;
      }
      for (const d of data.disputes) {
        const row = document.createElement("div");
        row.className = "comment-row";
        row.innerHTML = `
          <div style="flex:1;min-width:0">
            <div>
              <strong>${escapeHtml(d.claimant_name)}</strong>
              <span class="muted">(${escapeHtml(d.claimant_contact)}) · on <em>${escapeHtml(d.target_slug)}</em> · ${fmtAgo(d.created_at)}</span>
              ${d.resolved ? '<span class="badge live">Resolved</span>' : '<span class="badge hide">Open</span>'}
            </div>
            <div style="margin-top:4px">${escapeHtml(d.claim_summary)}</div>
            ${d.evidence_url ? `<div style="margin-top:4px"><a href="${safeHref(d.evidence_url)}" target="_blank" rel="noopener noreferrer" style="color:var(--cyan);font-size:12px">View Claimant Evidence →</a></div>` : ""}
            <div class="row" style="margin-top:8px">
              <button class="btn secondary sm" data-res="1">${d.resolved ? "Reopen" : "Mark Resolved"}</button>
            </div>
          </div>
        `;
        row.querySelector('[data-res="1"]').addEventListener("click", async () => {
          await fetch("/api/disputes/resolve", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ dispute_id: d.dispute_id, resolved: !d.resolved }),
          });
          loadDisputes();
        });
        box.appendChild(row);
      }
    }
    document.getElementById("btn-refresh-disputes").addEventListener("click", loadDisputes);

    ["prof-name", "prof-slug", "prof-bio", "prof-fiat-url", "prof-bolt12", "prof-vanity-domain"].forEach((id) => {
      document.getElementById(id)?.addEventListener("input", () => {
        appState.profileFormDirty = true;
      });
    });

    async function refresh() {
      const res = await fetch("/api/status");
      if (!res.ok) return;
      appState.statusData = await res.json();
      const avHtml = avatarInnerHtml(appState.statusData.avatar_url, appState.statusData.handle);
      document.getElementById("top-avatar").innerHTML = avHtml;
      document.getElementById("studio-side-avatar").innerHTML = avHtml;
      document.getElementById("studio-side-name").textContent = appState.statusData.display_name || "Your Channel";
      document.getElementById("studio-side-handle").textContent = appState.statusData.handle;
      document.getElementById("stat-creations").textContent = appState.statusData.creations.length;
      document.getElementById("encoder-pill").textContent = "HW: " + (appState.statusData.top_encoder || "CPU");
      document.getElementById("toggle-public-discovery").checked = !!appState.statusData.public_discovery;
      // Preserve unsaved edits in the Customization profile form during background refreshes.
      if (!appState.profileFormDirty) {
        document.getElementById("prof-name").value = appState.statusData.display_name || "";
        document.getElementById("prof-slug").value = (appState.statusData.handle || "").replace(/^@/, "").split("#")[0];
        document.getElementById("prof-bio").value = appState.statusData.bio || "";
      }
      const domInput = document.getElementById("prof-vanity-domain");
      if (domInput && appState.statusData.vanity_domain && !appState.profileFormDirty) {
        domInput.value = appState.statusData.vanity_domain;
        const lowDom = appState.statusData.vanity_domain.toLowerCase();
        if (lowDom.includes("github.com/")) selectVerifyTab("github");
        else if (lowDom.includes(".github.io")) selectVerifyTab("website");
        const staticUrlInput = document.getElementById("static-export-base-url");
        if (staticUrlInput && !staticUrlInput.value && !lowDom.includes("github.com/")) {
          staticUrlInput.value = `https://${appState.statusData.vanity_domain}`;
        }
      }
      const domPill = document.getElementById("domain-verify-pill");
      if (domPill) {
        if (appState.statusData.verified_domain) {
          domPill.textContent = `✓ Verified @${appState.statusData.verified_domain}`;
          domPill.className = "pill online";
        } else if (appState.statusData.vanity_domain) {
          domPill.textContent = `Claimed: @${appState.statusData.vanity_domain} (Click Verify)`;
          domPill.className = "pill";
        } else {
          domPill.textContent = `Layer 1: ${appState.statusData.handle}`;
          domPill.className = "pill";
        }
      }
      const fiat = (appState.statusData.payment_links || []).find((p) => p.kind === "fiat");
      const b12 = (appState.statusData.payment_links || []).find((p) => p.kind === "bolt12");
      if (!appState.profileFormDirty) {
        document.getElementById("prof-fiat-url").value = fiat ? fiat.value : "";
        document.getElementById("prof-bolt12").value = b12 ? b12.value : "";
      }
      document.getElementById("channel-id-box").value = appState.statusData.channel_id;
      document.getElementById("lifeboat-snippet").value = appState.statusData.lifeboat_bio_snippet;
      document.getElementById("peer-ticket-box").value = appState.statusData.peer_ticket;
      document.getElementById("seedbox-cmd-box").value = `MIRROR_CHANNEL=${appState.statusData.channel_id} docker compose up -d   # or: localpeerd start --pin-budget-gb 50 --mirror ${appState.statusData.channel_id}`;
      document.getElementById("settings-obs").textContent = "OBS Browser Source: " + appState.statusData.http_gateway_url + "/obs-alerts";

      // Show 60-second creator onboarding card only for brand-new channels until dismissed.
      const welcomeCard = document.getElementById("welcome-card");
      const dismissed = localStorage.getItem("lp_welcome_dismissed") === "1";
      welcomeCard.style.display = (!dismissed && appState.statusData.creations.length === 0) ? "block" : "none";
      updateRecoveryBackupUI();

      const tbody = document.getElementById("catalog-rows");
      tbody.innerHTML = "";
      for (const c of appState.statusData.creations) {
        const tr = document.createElement("tr");
        const tagsHtml = (c.tags || []).map((t) => `<span class="tag">#${escapeHtml(t)}</span>`).join("");
        const thumbCell = c.thumbnail_url ? `<img class="mini-thumb" src="${c.thumbnail_url}" alt="" />` : `<div class="mini-thumb"></div>`;
        const syncBadge = c.youtube_mirror_video_id
          ? `<span class="badge live" style="margin-left:0">✓ Mirrored (${escapeHtml(c.youtube_mirror_video_id)})</span>`
          : `<span class="pill">Local Only</span>`;
        const isVideoKind = c.kind === "video" || c.kind === "short";
        const canReplaceFile = isVideoKind || c.kind === "audio";
        tr.innerHTML = `
          <td>${thumbCell}</td>
          <td><strong>${escapeHtml(c.title)}</strong><div style="margin-top:4px">${tagsHtml}</div></td>
          <td><span class="pill">${escapeHtml(c.kind)}</span></td>
          <td>${syncBadge}</td>
          <td>${fmtBytes(c.byte_len)}</td>
          <td>
            <button class="btn secondary sm" data-act="watch">Watch</button>
            ${canReplaceFile ? `<button class="btn secondary sm" data-act="replace-media" title="In-place file replacement: swap in a fixed render while keeping your URL, comments, likes &amp; sponsors intact">Replace File</button>` : ""}
            ${isVideoKind ? `<button class="btn secondary sm" data-act="sync-yt" title="Per-video sync: push this single video to your configured external target (or Dry-Run if none configured)">Sync → YT</button>` : ""}
            <button class="btn secondary sm" data-act="promote" title="Share to Bluesky / Mastodon / X or post live to your configured Mastodon account">Promote</button>
            <button class="btn secondary sm" data-act="edit">Edit</button>
            <button class="btn secondary sm" data-act="share">Link</button>
            <button class="btn secondary sm" data-act="nip71" title="Copy Nostr NIP-71 kind:21 + Blossom SHA-256 JSON">NIP-71</button>
            <button class="btn danger sm" data-act="del">Delete</button>
          </td>
        `;
        tr.querySelector('[data-act="watch"]').addEventListener("click", () => { setMode(false); loadCreation(c); });
        tr.querySelector('[data-act="replace-media"]')?.addEventListener("click", () => startReplaceMedia(c));
        tr.querySelector('[data-act="promote"]')?.addEventListener("click", () => openPromoteCreation(c));
        tr.querySelector('[data-act="sync-yt"]')?.addEventListener("click", async (e) => {
          const btn = e.target;
          const apiBase = (document.getElementById("sync-api-base")?.value || "").trim();
          const useDryRun = !apiBase;
          btn.textContent = useDryRun ? "Dry-Run..." : "Syncing...";
          const r = await fetch("/api/sync/push-video", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ slug: c.slug, dry_run: useDryRun }),
          });
          if (r.ok) {
            const info = await r.json();
            document.getElementById("sync-status").textContent = info.dry_run
              ? `Dry-Run synced "${c.title}" -> ${info.remote_id} (configure a BYO Upload Target URL above for live push).`
              : `Synced "${c.title}" -> ${info.remote_id} (${info.status})!`;
            await refresh();
          } else {
            document.getElementById("sync-status").textContent = "Per-video sync error: " + (await r.text());
            btn.textContent = "Sync → YT";
          }
        });
        tr.querySelector('[data-act="edit"]').addEventListener("click", () => openEditCreation(c));
        tr.querySelector('[data-act="share"]').addEventListener("click", (e) => {
          navigator.clipboard?.writeText(c.share_url);
          e.target.textContent = "Copied!";
          setTimeout(() => (e.target.textContent = "Link"), 1400);
        });
        tr.querySelector('[data-act="nip71"]').addEventListener("click", async (e) => {
          const r = await fetch(`/api/export/nip71/${encodeURIComponent(c.slug)}`);
          if (r.ok) {
            const payload = await r.json();
            navigator.clipboard?.writeText(JSON.stringify(payload.nip71_event, null, 2));
            e.target.textContent = "Copied!";
            setTimeout(() => (e.target.textContent = "NIP-71"), 1500);
          }
        });
        tr.querySelector('[data-act="del"]').addEventListener("click", async () => {
          if (!confirm(`Delete "${c.title}" from your channel catalog?`)) return;
          await fetch("/api/creations/delete", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ slug: c.slug }) });
          await refresh();
        });
        tbody.appendChild(tr);
      }

      const dashSub = document.getElementById("dash-subscribers");
      if (dashSub && typeof appState.statusData.total_subscribers === "number") {
        dashSub.textContent = String(appState.statusData.total_subscribers);
      }

      // Render native P2P subscriptions right at the top of Viewer -> Subscriptions
      const p2pGrid = document.getElementById("p2p-subs-grid");
      const p2pCount = document.getElementById("p2p-subs-count");
      const p2pSubs = appState.statusData.p2p_subscribed_channels || [];
      if (p2pCount) p2pCount.textContent = `${p2pSubs.length} subscribed`;
      if (p2pGrid) {
        p2pGrid.innerHTML = "";
        if (!p2pSubs.length) {
          p2pGrid.innerHTML = `<div class="muted">You haven't subscribed to any P2P channels yet. Click Subscribe on any creator's channel to see them here!</div>`;
        } else {
          for (const ch of p2pSubs) {
            const card = document.createElement("div");
            card.style.cssText = "background:var(--surface);border:1px solid var(--border);border-radius:11px;padding:12px 14px;display:flex;justify-content:space-between;align-items:center;gap:10px";
            const verBadge = ch.verified_domain ? `<span class="badge live" style="margin-left:4px">✓ @${escapeHtml(ch.verified_domain)}</span>` : "";
            card.innerHTML = `
              <div class="p2p-sub-open" style="display:flex;align-items:center;gap:10px;min-width:0;cursor:pointer;flex:1">
                <div class="avatar">${avatarInnerHtml(ch.avatar_url, ch.handle)}</div>
                <div style="min-width:0">
                  <div style="font-weight:700;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${escapeHtml(ch.display_name || ch.handle)}${verBadge}</div>
                  <div class="muted mono" style="font-size:11.5px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${escapeHtml(ch.handle)}</div>
                  <div class="muted" style="font-size:11.5px;margin-top:2px">
                    <span style="color:${ch.online ? "var(--emerald)" : "var(--muted)"}">${ch.online ? "● Online" : "○ Offline"}</span> · ${ch.video_count || 0} video(s)
                  </div>
                </div>
              </div>
              <button class="btn secondary sm p2p-unsub-btn" style="flex-shrink:0">Unsubscribe</button>
            `;
            card.querySelector(".p2p-sub-open").addEventListener("click", () => openChannelPage(ch.channel_id));
            card.querySelector(".p2p-unsub-btn").addEventListener("click", async (e) => {
              e.stopPropagation();
              e.target.textContent = "...";
              await fetch("/api/unsubscribe", {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ channel_id: ch.channel_id, send_receipt: true }),
              });
              await refresh();
            });
            p2pGrid.appendChild(card);
          }
        }
      }

      const subsBody = document.getElementById("imported-subs-rows");
      subsBody.innerHTML = "";
      for (const s of appState.statusData.imported_subscriptions || []) {
        const tr = document.createElement("tr");
        const mode = s.linked_localpeer_channel ? "Native LocalPeer P2P" : "Local Atom RSS (Auto-upgrades on Lifeboat)";
        tr.innerHTML = `<td>${escapeHtml(s.title)}</td><td class="mono">${escapeHtml(s.external_channel_id)}</td><td><span class="pill">${mode}</span></td>`;
        subsBody.appendChild(tr);
      }
      renderEarnHub();
      await refreshDiscover(false);
    }

    document.getElementById("btn-save-profile").addEventListener("click", async () => {
      const display_name = document.getElementById("prof-name").value.trim();
      const slug = document.getElementById("prof-slug").value.trim();
      const bio = document.getElementById("prof-bio").value.trim();
      const fiatUrl = document.getElementById("prof-fiat-url").value.trim();
      const bolt12 = document.getElementById("prof-bolt12").value.trim();
      const avatarFile = document.getElementById("prof-avatar-file").files?.[0];
      const bannerFile = document.getElementById("prof-banner-file").files?.[0];
      const out = document.getElementById("prof-status");
      out.textContent = "Saving & broadcasting...";
      try {
        let avatar_path = null, banner_path = null;
        if (avatarFile) {
          const optAvatar = await prepareImageForUpload(avatarFile, { maxWidth: 512, maxHeight: 512 });
          const r = await uploadBinaryWithProgress(`/api/upload-thumbnail?filename=${encodeURIComponent(avatarFile.name)}`, optAvatar);
          avatar_path = r.path;
        }
        if (bannerFile) {
          const optBanner = await prepareImageForUpload(bannerFile, { maxWidth: 2560, maxHeight: 1024 });
          const r = await uploadBinaryWithProgress(`/api/upload-thumbnail?filename=${encodeURIComponent(bannerFile.name)}`, optBanner);
          banner_path = r.path;
        }
        // Preserve non-fiat / non-bolt12 payment methods (e.g., Monero or additional crypto links)
        // when saving profile edits from the Customization form (`W4-P1-7`).
        const preservedExtras = (appState.statusData?.payment_links || [])
          .filter((p) => p.kind !== "fiat" && p.kind !== "bolt12");
        const payment_links = [...preservedExtras];
        if (fiatUrl) payment_links.push({ kind: "fiat", label: "Support Creator", value: fiatUrl });
        if (bolt12) payment_links.push({ kind: "bolt12", label: "Lightning", value: bolt12 });
        const res = await fetch("/api/profile", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ display_name, slug, bio, avatar_path, banner_path, payment_links }),
        });
        if (!res.ok) throw new Error(await res.text());
        document.getElementById("prof-avatar-file").value = "";
        document.getElementById("prof-banner-file").value = "";
        appState.profileFormDirty = false;
        out.textContent = "Channel saved & broadcast to P2P network!";
        await refresh();
      } catch (err) { out.textContent = "Error: " + err.message; }
    });

    document.getElementById("toggle-public-discovery").addEventListener("change", async (e) => {
      const public_discovery = e.target.checked;
      const res = await fetch("/api/discovery-settings", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ public_discovery }),
      });
      document.getElementById("disc-toggle-status").textContent = res.ok ? (public_discovery ? "Public ON" : "Private ON") : "Error";
    });

    document.getElementById("btn-copy-channel-id").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("channel-id-box").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy"), 1400);
    });
    document.getElementById("btn-copy-lifeboat").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("lifeboat-snippet").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy Lifeboat Tag"), 1400);
    });
    document.getElementById("btn-copy-ticket").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("peer-ticket-box").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy"), 1400);
    });
    document.getElementById("btn-copy-seedbox").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("seedbox-cmd-box").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy Command"), 1400);
    });
    document.getElementById("btn-dismiss-welcome").addEventListener("click", () => {
      localStorage.setItem("lp_welcome_dismissed", "1");
      document.getElementById("welcome-card").style.display = "none";
    });
    document.getElementById("btn-welcome-name").addEventListener("click", () => { setMode(true); switchTab("settings"); });
    document.getElementById("btn-welcome-import").addEventListener("click", () => { setMode(true); switchTab("content"); });
    document.getElementById("btn-welcome-lifeboat").addEventListener("click", (e) => {
      if (!appState.statusData) return;
      navigator.clipboard?.writeText(appState.statusData.lifeboat_bio_snippet);
      e.target.textContent = "Copied " + appState.statusData.lifeboat_bio_snippet + "!";
      setTimeout(() => (e.target.textContent = "3. Copy YouTube Lifeboat Link"), 2000);
    });

    document.getElementById("btn-subscribe").addEventListener("click", async () => {
      const peer_ticket = document.getElementById("sub-ticket").value.trim();
      const auto_pin = document.getElementById("sub-autopin").checked;
      const out = document.getElementById("sub-status");
      out.textContent = "Connecting over iroh 1.5...";
      const res = await fetch("/api/subscribe", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ peer_ticket, auto_pin }),
      });
      out.textContent = res.ok ? "Synced & auto-pinned!" : "Error: " + (await res.text());
      await refresh();
    });

    document.getElementById("btn-import-subs").addEventListener("click", async () => {
      const file = document.getElementById("sub-file").files?.[0];
      const out = document.getElementById("import-status");
      if (!file) { out.textContent = "Choose a .csv, .json, .db, or .opml file first."; return; }
      const content = await file.text();
      const res = await fetch("/api/import-subscriptions", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ content }),
      });
      out.textContent = res.ok ? "Imported! " + (await res.text()) : "Error: " + (await res.text());
      await refresh();
    });

    // Persist & restore active view across F5 refreshes, browser Back/Forward, tray deep links,
    // GitHub Pages `#watch/<creator>/<blob>`, and MV3 Companion (`?watch=...&t=...` / `?channel=...`) (`W4-P1-1`).
    async function handleInitialDeepLink(fromHistoryEvent = false) {
      isRestoringRoute = true;
      try {
        const qs = new URLSearchParams(window.location.search);
        const rawHash = (window.location.hash || "").trim();
        const hashWatch = rawHash.startsWith("#watch/")
          ? rawHash.slice("#watch/".length)
          : "";
        const hashChannel = rawHash.startsWith("#channel/")
          ? decodeURIComponent(rawHash.slice("#channel/".length))
          : "";
        const watchTarget = (fromHistoryEvent ? hashWatch : (qs.get("watch") || hashWatch || "")).trim();
        const channelTarget = (fromHistoryEvent ? hashChannel : (qs.get("channel") || hashChannel || "")).trim();
        const searchTarget = fromHistoryEvent ? "" : (qs.get("search") || "").trim();
        const tSec = Math.max(0, parseInt(qs.get("t") || "0", 10) || 0);

        if (watchTarget) {
          try {
            const res = await fetch(`/api/resolve-watch?target=${encodeURIComponent(watchTarget)}`);
            if (res.ok) {
              const dto = await res.json();
              await loadCreation(dto, tSec, false, { skipHash: true });
              return "watch";
            }
          } catch {}
        }
        if (channelTarget) {
          await openChannelPage(channelTarget, { skipHash: true });
          return "channel";
        }
        if (searchTarget) {
          const inp = document.getElementById("global-search");
          if (inp) {
            inp.value = searchTarget;
            await runGlobalSearch();
          }
          return "search";
        }
        if (rawHash === "#studio" || rawHash === "#studio/") {
          setMode(true, "dashboard", { skipHash: true });
          return "studio";
        }
        if (rawHash === "#live") {
          setMode(true, "live-studio", { skipHash: true });
          return "studio";
        }
        if (rawHash.startsWith("#studio/")) {
          const slug = rawHash.slice("#studio/".length).split("/")[0].toLowerCase();
          const aliasMap = { customization: "settings", live: "live-studio" };
          const resolved = aliasMap[slug] || slug;
          setMode(true, STUDIO_TABS.has(resolved) ? resolved : "dashboard", { skipHash: true });
          return "studio";
        }
        if (rawHash.startsWith("#viewer/")) {
          const parts = rawHash.slice("#viewer/".length).split("/");
          const tabSlug = (parts[0] || "discover").toLowerCase();
          const aliasMap = { home: "discover", "watch-later": "watchlater" };
          const resolved = aliasMap[tabSlug] || tabSlug;
          if (resolved === "discover") {
            const kindSlug = (parts[1] || "all").toLowerCase();
            activeKind = ["all", "short", "article", "bundle"].includes(kindSlug) ? kindSlug : "all";
          }
          setMode(false, VIEWER_TABS.has(resolved) ? resolved : "discover", { skipHash: true });
          return resolved === "discover" ? "discover" : "viewer-sub";
        }
        if (fromHistoryEvent) {
          activeKind = "all";
          setMode(false, "discover", { skipHash: true });
        }
        return "discover";
      } finally {
        isRestoringRoute = false;
      }
    }
    window.addEventListener("hashchange", () => { handleInitialDeepLink(true); });
    window.addEventListener("popstate", () => { handleInitialDeepLink(true); });

    // Studio Community Post / Markdown Devlog composer.
    document.getElementById("btn-publish-post").addEventListener("click", async () => {
      const title = document.getElementById("post-title").value.trim();
      const body_md = document.getElementById("post-body").value.trim();
      const tags = document.getElementById("post-tags").value.split(",").map((t) => t.trim()).filter(Boolean);
      const out = document.getElementById("post-status");
      if (!title || !body_md) { out.textContent = "Enter both a post title and Markdown body."; return; }
      out.textContent = "Signing & broadcasting Markdown post...";
      const res = await fetch("/api/posts/publish", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ title, body_md, tags }),
      });
      if (res.ok) {
        document.getElementById("post-title").value = "";
        document.getElementById("post-body").value = "";
        document.getElementById("post-tags").value = "";
        out.textContent = "Community post published & indexed!";
        await refresh();
      } else {
        out.textContent = "Post error: " + (await res.text());
      }
    });

    // Wire extracted native ES modules using shared `appState` and explicit callbacks.
    initUploadWizard({ refresh });
    initEarnHub({ refresh, switchTab });
    initLiveStudio({ setMode, switchTab, refresh });
    initPlaylistsAndMemberships({ buildVideoCard, loadCreation });
    initWatchPlayer({
      applyModeChrome,
      switchTab,
      openChannelPage,
      refresh,
      moderateComment,
      toggleWatchLater,
    });

    initSeedboxAndVault();
    initRecoveryControls({ getStatusData: () => appState.statusData, setMode, switchTab });
    initSafetySuite({ getCurrentCreation: () => appState.currentCreation, setMode, switchTab, refreshDiscover });
    initDeviceSync({ refresh, loadSafetyPolicy });
    initWotPacks();
    initPublishSyndication({
      getStatusData: () => appState.statusData,
      refresh,
      openUploadModal,
      loadSafetyPolicy,
      loadDeviceSyncSubkeys,
      loadWotSummary,
    });

    refresh().then(async () => {
      await Promise.all([refreshLiveStreams(), loadPlaylists(), loadAutoStartStatus(), loadVaultAndLanStatus(), loadSyncConfig(), loadNetworkScaleSettings(), loadSocialAnnounceConfig()]);
      const landed = await handleInitialDeepLink(false);
      // `refresh()` already populated the local catalog once; only trigger an active P2P internet
      // discovery pass on startup when the user actually landed on Discover.
      if (landed === "discover") {
        refreshDiscover(true);
      }
    });
    // Calm YouTube-style Home feed (`v0.7.3`): NEVER auto-replace `#discover-grid` on a timer.
    // Poll quietly every 30s to update online peer counts and surface a non-intrusive
    // "N new videos available — Show New Videos" banner only when unseen videos arrive.
    setInterval(() => {
      if (!document.hidden && document.getElementById("tab-discover")?.classList.contains("active")) {
        checkDiscoverUpdatesQuietly();
        refreshLiveStreams();
      }
    }, 30000);


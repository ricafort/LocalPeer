import { appState } from "./modules/state.js";
import { initSeedboxAndVault, loadVaultAndLanStatus } from "./modules/seedbox_bandwidth.js";
import { initRecoveryControls, updateRecoveryBackupUI } from "./modules/recovery.js";
import {
  applyFamilyModeChrome, closeReportIllegalModal, initSafetySuite, loadSafetyPolicy,
} from "./modules/safety_suite.js";
import { initDeviceSync, loadDeviceSyncSubkeys } from "./modules/device_sync.js";
import { initWotPacks, loadWotSummary, renderWotKnowledgeSearch } from "./modules/wot_packs.js";
import {
  initPublishSyndication, loadDomainVerifyKit, loadMirrorUploadConfig, loadNetworkScaleSettings,
  loadSocialAnnounceConfig, loadSyncConfig, openPromoteCreation, selectVerifyTab, startReplaceMedia, syncPublicBaseUrlUi,
} from "./modules/publish_syndication.js";
import { initUploadWizard, openEditCreation, openUploadModal } from "./modules/upload_wizard.js";
import { initEarnHub, loadEarnMediaKit, renderEarnHub } from "./modules/earn_hub.js";
import { initLiveStudio, openLiveWatch, refreshLiveStreams } from "./modules/live_studio.js";
import {
  importPassToken, initPlaylistsAndMemberships, loadAutoStartStatus, loadMemberships, loadPlaylists,
} from "./modules/playlists_memberships.js";
import { initWatchPlayer, loadCreation } from "./modules/watch_player.js";
import {
  buildVideoCard, initChannelLibrary, loadLibrary, openChannelPage, toggleWatchLater,
} from "./modules/channel_library.js";
import {
  checkDiscoverUpdatesQuietly, initDiscover, refreshDiscover, runGlobalSearch,
} from "./modules/discover.js";
import {
  initStudioDashboard, loadAnalytics, loadDashboard, loadDisputes, loadInbox, loadSubscribers,
  moderateComment, refresh,
} from "./modules/studio_dashboard.js";


    const STUDIO_TABS = new Set(["dashboard", "content", "live-studio", "analytics", "community", "earn", "settings"]);
    const VIEWER_TABS = new Set(["discover", "subscriptions", "history", "watchlater", "liked", "playlists"]);

    function setRouteHash(nextHash, replace = false) {
      if (appState.isRestoringRoute || !nextHash) return;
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
        const matchesKind = !b.dataset.kind || b.dataset.kind === appState.activeKind;
        b.classList.toggle("active", matchesTab && matchesKind);
      });
      document.querySelectorAll(".panel").forEach((p) => p.classList.toggle("active", p.id === "tab-" + tab));

      if (!opts.skipHash) {
        if (STUDIO_TABS.has(tab)) {
          const hashTab = tab === "settings" ? "customization" : tab;
          setRouteHash(`#studio/${hashTab}`, !!opts.replaceHash);
        } else if (VIEWER_TABS.has(tab)) {
          const kindSuffix = (tab === "discover" && appState.activeKind && appState.activeKind !== "all")
            ? `/${encodeURIComponent(appState.activeKind)}`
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
          appState.activeKind = btn.dataset.kind;
          refreshDiscover(false);
        } else if (btn.dataset.tab === "discover" && appState.activeKind !== "all") {
          appState.activeKind = "all";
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
      appState.activeKind = "all";
      appState.activeTopic = "all";
      document.getElementById("global-search").value = "";
      setMode(false);
      refreshDiscover(true);
    });



    // Persist & restore active view across F5 refreshes, browser Back/Forward, tray deep links,
    // GitHub Pages `#watch/<creator>/<blob>`, and MV3 Companion (`?watch=...&t=...` / `?channel=...`) (`W4-P1-1`).
    async function handleInitialDeepLink(fromHistoryEvent = false) {
      appState.isRestoringRoute = true;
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
            appState.activeKind = ["all", "short", "article", "bundle"].includes(kindSlug) ? kindSlug : "all";
          }
          setMode(false, VIEWER_TABS.has(resolved) ? resolved : "discover", { skipHash: true });
          return resolved === "discover" ? "discover" : "viewer-sub";
        }
        if (fromHistoryEvent) {
          appState.activeKind = "all";
          setMode(false, "discover", { skipHash: true });
        }
        return "discover";
      } finally {
        appState.isRestoringRoute = false;
      }
    }
    window.addEventListener("hashchange", () => { handleInitialDeepLink(true); });
    window.addEventListener("popstate", () => { handleInitialDeepLink(true); });

    // Wire extracted native ES modules using shared `appState` and explicit callbacks.
    initChannelLibrary({ applyModeChrome, setMode, switchTab, loadCreation, refresh, refreshDiscover });
    initDiscover({ setMode, buildVideoCard, openChannelPage, openUploadModal, renderWotKnowledgeSearch, switchTab });
    initStudioDashboard({
      setMode,
      switchTab,
      openUploadModal,
      openEditCreation,
      openPromoteCreation,
      startReplaceMedia,
      loadCreation,
      openChannelPage,
      refreshDiscover,
      renderEarnHub,
      updateRecoveryBackupUI,
      applyFamilyModeChrome,
      loadSafetyPolicy,
      loadDeviceSyncSubkeys,
      loadWotSummary,
      loadDomainVerifyKit,
      loadMirrorUploadConfig,
      syncPublicBaseUrlUi,
      loadNetworkScaleSettings,
      loadSocialAnnounceConfig,
      loadSyncConfig,
      selectVerifyTab,
    });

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


    let isStudioMode = false;
    let currentCreation = null;
    let currentSocial = null;
    let currentChannelId = null;
    let allKnownItems = [];
    let showHiddenComments = false;
    let statusData = null;
    let activeTopic = "all";
    let activeScope = "all";
    let activeKind = "all";
    let includeUnverifiedDiscover = false;
    let lastOpaquePackJson = "";
    let uploadStep = 1;
    let selectedFile = null;
    let manualFilePath = null;
    let selectedThumbBlob = null;
    let generatedVttPath = null;
    let detectedDurationMs = null;
    let editorTags = [];
    let historyTimer = null;
    let loadCreationSeq = 0;
    let livePollInFlight = false;
    let previewVideoObjectUrl = null;
    let thumbPreviewObjectUrl = null;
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
      isStudioMode = studio;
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
      if (STUDIO_TABS.has(tab) && !isStudioMode) applyModeChrome(true);
      else if ((VIEWER_TABS.has(tab) || tab === "viewer" || tab === "channel" || tab === "live-watch") && isStudioMode) {
        applyModeChrome(false);
      }

      // Stop watch-history polling cleanly whenever leaving the Watch panel (`W4-P1-8`).
      if (tab !== "viewer" && historyTimer) {
        clearInterval(historyTimer);
        historyTimer = null;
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
        } else if (tab === "channel" && currentChannelId) {
          setRouteHash(`#channel/${encodeURIComponent(currentChannelId)}`, !!opts.replaceHash);
        } else if (tab === "viewer" && currentCreation?.creator && currentCreation?.blob) {
          setRouteHash(
            `#watch/${encodeURIComponent(currentCreation.creator)}/${encodeURIComponent(currentCreation.blob)}`,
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
    document.getElementById("btn-mode-toggle").addEventListener("click", () => setMode(!isStudioMode));
    document.getElementById("btn-go-live").addEventListener("click", () => {
      setMode(true, "live-studio");
    });
    document.getElementById("btn-my-channel").addEventListener("click", () => {
      if (statusData?.channel_id) openChannelPage(statusData.channel_id);
    });
    document.getElementById("top-avatar").addEventListener("click", () => {
      if (statusData?.channel_id) openChannelPage(statusData.channel_id);
    });
    document.getElementById("brand-home").addEventListener("click", () => {
      activeKind = "all";
      activeTopic = "all";
      document.getElementById("global-search").value = "";
      setMode(false);
      refreshDiscover(true);
    });

    function fmtDuration(ms) {
      if (!ms || ms <= 0) return "";
      const sec = Math.floor(ms / 1000);
      const h = Math.floor(sec / 3600);
      const m = Math.floor((sec % 3600) / 60);
      const s = sec % 60;
      return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
    }
    function fmtBytes(b) {
      if (!b) return "0 B";
      if (b >= 1024 ** 3) return (b / 1024 ** 3).toFixed(2) + " GB";
      if (b >= 1024 ** 2) return (b / 1024 ** 2).toFixed(1) + " MB";
      if (b >= 1024) return (b / 1024).toFixed(0) + " KB";
      return b + " B";
    }
    function fmtAgo(unixSec) {
      const diff = Math.max(0, Math.floor(Date.now() / 1000) - (unixSec || 0));
      if (diff < 60) return "Just now";
      if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
      if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
      return `${Math.floor(diff / 86400)}d ago`;
    }
    function avatarLetter(handle) {
      const clean = (handle || "L").replace(/^@/, "");
      return (clean[0] || "L").toUpperCase();
    }
    function avatarInnerHtml(avatarUrl, handle) {
      return avatarUrl
        ? `<img src="${escapeHtml(avatarUrl)}" alt="" />`
        : escapeHtml(avatarLetter(handle));
    }
    function escapeHtml(s) {
      return (s || "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
    }
    function safeHref(url) {
      const trimmed = (url || "").trim();
      if (!/^https?:\/\//i.test(trimmed)) return "#";
      // Reject quotes, angle brackets, backslashes, whitespace, and control chars, then
      // HTML-attribute escape so untrusted remote P2P URLs can never break out of `href="..."`.
      if (/[\s"'<>\\`]|[\u0000-\u001f\u007f]/.test(trimmed)) return "#";
      try {
        const parsed = new URL(trimmed);
        if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return "#";
        return escapeHtml(parsed.href);
      } catch (_) {
        return "#";
      }
    }
    // Safely linkify MM:SS / H:MM:SS timestamps AFTER escaping HTML (prevents XSS).
    function renderTextWithTimestamps(raw) {
      const safe = escapeHtml(raw || "");
      return safe.replace(/\b(?:(\d{1,2}):)?([0-5]?\d):([0-5]\d)\b/g, (match, h, m, s) => {
        const secs = (h ? Number(h) * 3600 : 0) + Number(m) * 60 + Number(s);
        return `<a class="ts-link" data-seek="${secs}">${match}</a>`;
      });
    }
    function bindTimestampClicks(container) {
      container.querySelectorAll(".ts-link").forEach((el) => {
        el.addEventListener("click", () => {
          video.currentTime = Number(el.dataset.seek || 0);
          video.play().catch(() => {});
        });
      });
    }

    // Cinema Player hotkeys (J/K/L, C Captions, T Theater, F, M, 0-9, ,/.).
    const video = document.getElementById("player");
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

    function toggleCaptions() {
      applyCaptionSize(currentCaptionSize === "off" ? lastActiveCaptionSize : "off", true);
    }

    // Why reflow overly long paragraph cues: script-based or long-sentence WebVTT cues
    // (e.g., 4+ sentences spanning 18s) cover too much of the video even at small font sizes.
    // Normal short Whisper cues (<= 105 chars) are left untouched; long cues are split cleanly
    // at sentence/clause/word boundaries proportional to character count.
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
            // Split an extra-long single sentence at natural word boundaries.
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
          const nextCue = new VTTCue(cursor, nextTime, p);
          textTrack.addCue(nextCue);
          cursor = nextTime;
        });
      }
    }

    document.getElementById("sel-cc-size").addEventListener("change", (e) => {
      applyCaptionSize(e.target.value, true);
    });
    applyCaptionSize(currentCaptionSize, false);

    function toggleTheater() {
      document.getElementById("watch-layout").classList.toggle("theater");
    }
    document.getElementById("btn-theater").addEventListener("click", toggleTheater);
    document.getElementById("sel-speed").addEventListener("change", (e) => {
      video.playbackRate = Number(e.target.value || 1);
    });
    document.getElementById("btn-pip").addEventListener("click", () => {
      if (document.pictureInPictureElement) document.exitPictureInPicture?.();
      else video.requestPictureInPicture?.().catch(() => {});
    });
    let activePlaylist = null;
    let activePlaylistIdx = 0;
    let activePlayerReadyLabel = "Progressive P2P stream ready (instant seek)";
    let streamRetryCount = 0;
    const retryStreamBtn = document.getElementById("btn-retry-stream");

    // Surface real P2P buffering/error states on `<video>` instead of leaving a stale "ready"
    // message when a remote peer stalls or drops mid-stream, and auto-recover once on hiccups.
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
      if (!video.getAttribute("src") || !currentCreation) return;
      const pStatus = document.getElementById("player-status");
      const savedPos = Number.isFinite(video.currentTime) ? video.currentTime : 0;
      if (streamRetryCount < 1) {
        streamRetryCount += 1;
        pStatus.textContent = "Peer stream interrupted — reconnecting over P2P...";
        const retryTarget = currentCreation;
        setTimeout(() => {
          if (currentCreation === retryTarget) {
            loadCreation(retryTarget, savedPos, true);
          }
        }, 600);
        return;
      }
      pStatus.textContent = "Could not fetch video chunks from peer (peer may be slow or offline) — click Retry Stream.";
      if (retryStreamBtn) retryStreamBtn.style.display = "inline-block";
    });
    if (retryStreamBtn) {
      retryStreamBtn.addEventListener("click", () => {
        if (!currentCreation) return;
        streamRetryCount = 0;
        retryStreamBtn.style.display = "none";
        const savedPos = Number.isFinite(video.currentTime) ? video.currentTime : 0;
        loadCreation(currentCreation, savedPos, true);
      });
    }

    video.addEventListener("ended", () => {
      if (activePlaylist && activePlaylist.items && activePlaylistIdx + 1 < activePlaylist.items.length) {
        activePlaylistIdx += 1;
        loadCreation(activePlaylist.items[activePlaylistIdx], 0, true);
        return;
      }
      if (document.getElementById("chk-autoplay").checked && currentCreation) {
        const next = allKnownItems.find((i) => !(i.creator === currentCreation.creator && i.slug === currentCreation.slug));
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
      if (currentCreation && currentCreation.creator === creator && currentCreation.slug === slug) {
        currentCreation.in_watch_later = data.saved;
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
      currentChannelId = channelId;
      if (isStudioMode) applyModeChrome(false);
      switchTab("channel", opts);
      const res = await fetch(`/api/channel/${encodeURIComponent(channelId)}`);
      if (!res.ok) return;
      const ch = await res.json();
      if (currentChannelId !== channelId) return;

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
            if (currentChannelId !== expectedChannelId) return;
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
            if (currentChannelId !== expectedChannelId) return;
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
    let lastRenderedLiveSig = "__init__";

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
      const shown = allKnownItems.length;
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
          allKnownItems = [];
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
              allKnownItems.push(item);
              grid.appendChild(buildVideoCard(item));
            }
          }
          updateDiscoverPaginationBar();
          return;
        }

        allKnownItems = incomingItems;
        renderedDiscoverKeys = new Set(incomingItems.map((i) => `${i.creator}/${i.slug}`));
        if (searchInternet) {
          banner.textContent = q ? `Found ${discoverTotalItems} result(s) for "${q}"` : "";
          if (!banner.textContent) banner.style.display = "none";
        }

        await renderWotKnowledgeSearch(q);

        grid.innerHTML = "";
        if (!allKnownItems.length) {
          updateDiscoverPaginationBar();
          grid.innerHTML = `<div class="card" style="grid-column:1/-1;text-align:center;padding:34px">
            <strong style="font-size:16px">No videos found yet</strong>
            <p class="muted" style="margin:8px 0 16px">Click <strong>+ Create</strong> to upload your first video, or search any online creator by <code>@handle</code>, <code>#topic</code>, or title.</p>
            <button class="btn" id="btn-empty-create">+ Upload Video</button>
          </div>`;
          document.getElementById("btn-empty-create")?.addEventListener("click", openUploadModal);
          return;
        }
        for (const item of allKnownItems) grid.appendChild(buildVideoCard(item));
        updateDiscoverPaginationBar();
      } finally {
        discoverLoadingMore = false;
        updateDiscoverPaginationBar();
      }
    }

    function runGlobalSearch() {
      if (isStudioMode) setMode(false);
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

    // === 3-Step YouTube Studio Upload Modal ===
    const uploadModal = document.getElementById("upload-modal");
    const dropzone = document.getElementById("upload-dropzone");
    const filePicker = document.getElementById("file-picker");
    const previewVideo = document.getElementById("preview-video");
    const thumbPreview = document.getElementById("thumb-preview");

    function setUploadStep(step) {
      uploadStep = step;
      [1, 2, 3].forEach((n) => {
        document.getElementById(`upload-step-${n}`).style.display = n === step ? "block" : "none";
      });
      document.querySelectorAll(".step-pill").forEach((p) => p.classList.toggle("active", Number(p.dataset.step) === step));
      document.getElementById("btn-step-prev").style.display = step > 1 ? "inline-block" : "none";
      document.getElementById("btn-step-next").style.display = step < 3 ? "inline-block" : "none";
    }
    document.querySelectorAll(".step-pill").forEach((p) => p.addEventListener("click", () => setUploadStep(Number(p.dataset.step))));
    document.getElementById("btn-step-prev").addEventListener("click", () => setUploadStep(Math.max(1, uploadStep - 1)));
    document.getElementById("btn-step-next").addEventListener("click", () => setUploadStep(Math.min(3, uploadStep + 1)));

    function setPreviewVideoBlobUrl(fileOrBlob) {
      if (previewVideoObjectUrl) {
        URL.revokeObjectURL(previewVideoObjectUrl);
        previewVideoObjectUrl = null;
      }
      if (fileOrBlob) {
        previewVideoObjectUrl = URL.createObjectURL(fileOrBlob);
        previewVideo.src = previewVideoObjectUrl;
      } else {
        previewVideo.removeAttribute("src");
        previewVideo.load();
      }
    }

    function setThumbPreviewBlobUrl(blob) {
      if (thumbPreviewObjectUrl) {
        URL.revokeObjectURL(thumbPreviewObjectUrl);
        thumbPreviewObjectUrl = null;
      }
      if (blob) {
        thumbPreviewObjectUrl = URL.createObjectURL(blob);
        thumbPreview.src = thumbPreviewObjectUrl;
      } else {
        thumbPreview.removeAttribute("src");
      }
    }

    function resetUploadModal() {
      selectedFile = null;
      manualFilePath = null;
      selectedThumbBlob = null;
      generatedVttPath = null;
      detectedDurationMs = null;
      editorTags = [];
      renderEditorTags();
      filePicker.value = "";
      const setVal = (id, v) => { const el = document.getElementById(id); if (el) el.value = v; };
      const setTxt = (id, v) => { const el = document.getElementById(id); if (el) el.textContent = v; };
      setVal("pub-title", "");
      setVal("pub-desc", "");
      setVal("pub-vtt-file", "");
      setVal("pub-chapters", "");
      setVal("pub-yt-id", "");
      setVal("pub-member-tier", "");
      setVal("pub-remix-ref", "");
      setVal("pub-path-manual", "");
      setVal("thumb-picker", "");
      setVal("pub-visibility", "public");
      setTxt("ai-caption-status", "");
      setTxt("pub-status", "");
      setTxt("file-summary", "");
      setPreviewVideoBlobUrl(null);
      setThumbPreviewBlobUrl(null);
      document.getElementById("upload-progress-track").style.display = "none";
      document.getElementById("studio-editor").style.display = "none";
      dropzone.style.display = "block";
      setUploadStep(1);
    }
    function openUploadModal() {
      uploadModal.classList.add("open");
    }
    function closeUploadModal() {
      uploadModal.classList.remove("open");
      resetUploadModal();
    }
    document.getElementById("btn-open-upload").addEventListener("click", openUploadModal);
    document.getElementById("btn-dash-upload").addEventListener("click", openUploadModal);
    document.getElementById("btn-content-upload").addEventListener("click", openUploadModal);
    document.getElementById("btn-close-modal").addEventListener("click", closeUploadModal);

    function renderEditorTags() {
      const box = document.getElementById("tag-box");
      const input = document.getElementById("tag-input");
      box.querySelectorAll(".tag-chip").forEach((n) => n.remove());
      for (const tag of editorTags) {
        const chip = document.createElement("span");
        chip.className = "tag-chip";
        chip.innerHTML = `#${escapeHtml(tag)} <button type="button">&times;</button>`;
        chip.querySelector("button").addEventListener("click", () => {
          editorTags = editorTags.filter((t) => t !== tag);
          renderEditorTags();
        });
        box.insertBefore(chip, input);
      }
    }
    function addEditorTag(raw) {
      const clean = raw.trim().replace(/^#/, "").toLowerCase();
      if (clean && !editorTags.includes(clean)) { editorTags.push(clean); renderEditorTags(); }
    }
    document.getElementById("tag-input").addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === ",") { e.preventDefault(); addEditorTag(e.target.value); e.target.value = ""; }
    });
    document.querySelectorAll(".quick-tag").forEach((btn) => btn.addEventListener("click", () => addEditorTag(btn.dataset.tag)));

    function parseChaptersText(raw, totalMs) {
      const rows = [];
      for (const line of (raw || "").split(/\r?\n/)) {
        const m = line.trim().match(/^(?:(\d{1,2}):)?([0-5]?\d):([0-5]\d)\s+(.+)$/);
        if (m) {
          const secs = (m[1] ? Number(m[1]) * 3600 : 0) + Number(m[2]) * 60 + Number(m[3]);
          rows.push({ start_ms: secs * 1000, end_ms: secs * 1000, title: m[4].trim() });
        }
      }
      rows.sort((a, b) => a.start_ms - b.start_ms);
      for (let i = 0; i < rows.length; i++) {
        rows[i].end_ms = i + 1 < rows.length ? rows[i + 1].start_ms : (totalMs || rows[i].start_ms + 60000);
      }
      return rows;
    }

    function captureFrameFromPreview() {
      if (!previewVideo.videoWidth || !previewVideo.videoHeight) return;
      const canvas = document.createElement("canvas");
      canvas.width = 640; canvas.height = 360;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = "#000"; ctx.fillRect(0, 0, canvas.width, canvas.height);
      const scale = Math.max(canvas.width / previewVideo.videoWidth, canvas.height / previewVideo.videoHeight);
      const w = previewVideo.videoWidth * scale, h = previewVideo.videoHeight * scale;
      ctx.drawImage(previewVideo, (canvas.width - w) / 2, (canvas.height - h) / 2, w, h);
      canvas.toBlob((blob) => {
        if (!blob) return;
        selectedThumbBlob = blob;
        setThumbPreviewBlobUrl(blob);
      }, "image/jpeg", 0.85);
    }

    function openStudioEditorForFile(file) {
      selectedFile = file; manualFilePath = null; selectedThumbBlob = null; detectedDurationMs = null;
      const cleanTitle = file.name.replace(/\.[^.]+$/, "").replace(/[_-]+/g, " ").trim();
      // Preserve a pre-filled title (e.g. from YouTube Sync "Upload Local Copy & Link") (`W4-P1-4`).
      const titleEl = document.getElementById("pub-title");
      if (!titleEl.value.trim()) {
        titleEl.value = cleanTitle || "Untitled Video";
      }
      document.getElementById("pub-desc").value = "";
      document.getElementById("pub-status").textContent = "";
      document.getElementById("file-summary").textContent = `${file.name} · ${fmtBytes(file.size)}`;
      setThumbPreviewBlobUrl(null);
      setPreviewVideoBlobUrl(file);
      previewVideo.onloadedmetadata = () => {
        if (Number.isFinite(previewVideo.duration) && previewVideo.duration > 0) {
          detectedDurationMs = Math.round(previewVideo.duration * 1000);
          document.getElementById("file-summary").textContent = `${file.name} · ${fmtBytes(file.size)} · ${fmtDuration(detectedDurationMs)}`;
          previewVideo.currentTime = Math.min(1.5, previewVideo.duration * 0.25);
        }
      };
      previewVideo.onseeked = () => { if (!selectedThumbBlob) captureFrameFromPreview(); };
      dropzone.style.display = "none";
      document.getElementById("studio-editor").style.display = "block";
      setUploadStep(1);
    }

    document.getElementById("btn-pick-file").addEventListener("click", (e) => { e.stopPropagation(); filePicker.click(); });
    dropzone.addEventListener("click", () => filePicker.click());
    dropzone.addEventListener("dragover", (e) => { e.preventDefault(); dropzone.classList.add("dragover"); });
    dropzone.addEventListener("dragleave", () => dropzone.classList.remove("dragover"));
    dropzone.addEventListener("drop", (e) => {
      e.preventDefault(); dropzone.classList.remove("dragover");
      const file = e.dataTransfer.files?.[0];
      if (file) openStudioEditorForFile(file);
    });
    filePicker.addEventListener("change", () => { if (filePicker.files?.[0]) openStudioEditorForFile(filePicker.files[0]); });
    document.getElementById("btn-capture-frame").addEventListener("click", captureFrameFromPreview);
    document.getElementById("btn-pick-thumb").addEventListener("click", () => document.getElementById("thumb-picker").click());
    document.getElementById("thumb-picker").addEventListener("change", (e) => {
      const img = e.target.files?.[0];
      if (!img) return;
      selectedThumbBlob = img;
      setThumbPreviewBlobUrl(img);
    });
    document.getElementById("btn-use-manual-path").addEventListener("click", () => {
      const p = document.getElementById("pub-path-manual").value.trim();
      if (!p) return;
      selectedFile = null; manualFilePath = p;
      const base = p.split(/[\\/]/).pop() || "Video";
      const titleEl = document.getElementById("pub-title");
      if (!titleEl.value.trim()) {
        titleEl.value = base.replace(/\.[^.]+$/, "").replace(/[_-]+/g, " ");
      }
      document.getElementById("file-summary").textContent = "Local path: " + p;
      dropzone.style.display = "none";
      document.getElementById("studio-editor").style.display = "block";
      setUploadStep(1);
    });

    // Automatically downscale & re-encode oversized thumbnails/avatars/banners (e.g. 4K PNGs > 3.5 MB)
    // to crisp JPEG before uploading so creators never hit the server's 10 MB image cap and P2P viewers
    // fetch lightweight ~200 KB cover cards instead of multi-megabyte raw PNGs.
    async function prepareImageForUpload(blob, opts = {}) {
      if (!blob) return blob;
      const maxWidth = opts.maxWidth || 1920;
      const maxHeight = opts.maxHeight || 1080;
      const maxBytes = opts.maxBytes || (3.5 * 1024 * 1024);
      if (blob.size <= maxBytes) return blob;
      const objectUrl = URL.createObjectURL(blob);
      try {
        const img = await new Promise((resolve, reject) => {
          const el = new Image();
          el.onload = () => resolve(el);
          el.onerror = () => reject(new Error("Could not decode image for optimization"));
          el.src = objectUrl;
        });
        const scale = Math.min(1, maxWidth / (img.naturalWidth || 1), maxHeight / (img.naturalHeight || 1));
        const w = Math.max(1, Math.round((img.naturalWidth || maxWidth) * scale));
        const h = Math.max(1, Math.round((img.naturalHeight || maxHeight) * scale));
        const canvas = document.createElement("canvas");
        canvas.width = w;
        canvas.height = h;
        const ctx = canvas.getContext("2d");
        if (!ctx) return blob;
        ctx.fillStyle = "#000";
        ctx.fillRect(0, 0, w, h);
        ctx.drawImage(img, 0, 0, w, h);
        for (const q of [0.9, 0.82, 0.72]) {
          const encoded = await new Promise((resolve) => canvas.toBlob(resolve, "image/jpeg", q));
          if (encoded && encoded.size <= maxBytes) return encoded;
          if (encoded && q === 0.72) return encoded;
        }
        return blob;
      } catch (_) {
        return blob;
      } finally {
        URL.revokeObjectURL(objectUrl);
      }
    }

    function uploadBinaryWithProgress(url, blob, onProgress) {
      return new Promise((resolve, reject) => {
        const xhr = new XMLHttpRequest();
        xhr.open("POST", url);
        xhr.upload.onprogress = (ev) => { if (ev.lengthComputable && onProgress) onProgress(ev.loaded, ev.total); };
        xhr.onload = () => {
          if (xhr.status >= 200 && xhr.status < 300) resolve(JSON.parse(xhr.responseText));
          else reject(new Error(xhr.responseText || `HTTP ${xhr.status}`));
        };
        xhr.onerror = () => reject(new Error("Upload network error"));
        xhr.send(blob);
      });
    }

    document.getElementById("btn-publish").addEventListener("click", async () => {
      const pendingTag = document.getElementById("tag-input").value.trim();
      if (pendingTag) { addEditorTag(pendingTag); document.getElementById("tag-input").value = ""; }

      const title = document.getElementById("pub-title").value.trim();
      const description_md = document.getElementById("pub-desc").value.trim();
      const kind = document.getElementById("pub-kind").value;
      const optimize_mode = document.getElementById("pub-optimize").value;
      const visibility = document.getElementById("pub-visibility").value;
      const chapters = parseChaptersText(document.getElementById("pub-chapters").value, detectedDurationMs);
      const vttFile = document.getElementById("pub-vtt-file").files?.[0];
      const out = document.getElementById("pub-status");
      const btn = document.getElementById("btn-publish");
      const track = document.getElementById("upload-progress-track");
      const fill = document.getElementById("upload-progress-fill");

      if (!title) { out.textContent = "Please enter a video title."; return; }
      if (!selectedFile && !manualFilePath) { out.textContent = "Select a media file first."; return; }

      btn.disabled = true; track.style.display = "block"; fill.style.width = "8%";
      try {
        let serverFilePath = manualFilePath;
        if (selectedFile) {
          out.textContent = "Copying media to local vault...";
          const up = await uploadBinaryWithProgress(
            `/api/upload-file?filename=${encodeURIComponent(selectedFile.name)}`,
            selectedFile,
            (loaded, total) => {
              fill.style.width = Math.min(72, Math.round((loaded / total) * 72)) + "%";
              out.textContent = `Uploading ${Math.round((loaded / total) * 100)}% (${fmtBytes(loaded)} / ${fmtBytes(total)})`;
            }
          );
          serverFilePath = up.path;
          // Remember staged path so retrying after any downstream error does not duplicate the video upload.
          manualFilePath = up.path;
          selectedFile = null;
        }

        let serverThumbPath = null;
        if (selectedThumbBlob) {
          fill.style.width = "80%";
          out.textContent = "Uploading thumbnail...";
          const optimizedThumb = await prepareImageForUpload(selectedThumbBlob, { maxWidth: 1920, maxHeight: 1080 });
          const thumbName = optimizedThumb.type === "image/png" ? "thumb.png" : "thumb.jpg";
          const tRes = await uploadBinaryWithProgress(`/api/upload-thumbnail?filename=${thumbName}`, optimizedThumb);
          serverThumbPath = tRes.path;
        }

        let serverVttPath = generatedVttPath;
        if (vttFile) {
          fill.style.width = "86%";
          out.textContent = "Uploading captions...";
          const vRes = await uploadBinaryWithProgress(`/api/upload-caption?filename=${encodeURIComponent(vttFile.name)}`, vttFile);
          serverVttPath = vRes.path;
        }

        // Note (`W4-P1-5`): Do NOT mutate channel-wide `/api/discovery-settings` from per-video
        // upload visibility so publishing one direct-link video never silently hides the entire channel.
        fill.style.width = "93%";
        out.textContent = "Hashing BLAKE3, signing & broadcasting to P2P network...";
      const rawRemix = (document.getElementById("pub-remix-ref")?.value || "").trim();
      const remixed_from = [];
      if (rawRemix.includes("/")) {
        const [rCreator, rSlug] = rawRemix.split("/");
        if (rCreator && rSlug) remixed_from.push({ creator: rCreator.trim(), slug: rSlug.trim(), relationship: "remix" });
      }
      const res = await fetch("/api/publish", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            file_path: serverFilePath,
            thumbnail_path: serverThumbPath,
            caption_vtt_path: serverVttPath,
            kind,
            optimize_mode,
            title,
            description_md,
            tags: editorTags,
            duration_ms: detectedDurationMs,
            chapters,
            youtube_mirror_video_id: document.getElementById("pub-yt-id").value.trim() || null,
            member_tier_id: document.getElementById("pub-member-tier").value || null,
            remixed_from,
          }),
        });
        if (!res.ok) throw new Error(await res.text());

        fill.style.width = "100%";
        out.textContent = "Published & broadcast across LocalPeer!";
        setTimeout(() => { closeUploadModal(); refresh(); }, 700);
      } catch (err) {
        out.textContent = "Publish error: " + err.message;
      } finally {
        btn.disabled = false;
      }
    });

    document.getElementById("btn-ai-suggest-chapters").addEventListener("click", async () => {
      const vttFile = document.getElementById("pub-vtt-file").files?.[0];
      const out = document.getElementById("ai-caption-status");
      if (!vttFile) { out.textContent = "Choose a .vtt subtitle file first."; return; }
      out.textContent = "Analyzing .vtt transcript locally...";
      const vtt_text = await vttFile.text();
      const res = await fetch("/api/ai/suggest-chapters", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ vtt_text }),
      });
      if (res.ok) {
        const info = await res.json();
        document.getElementById("pub-chapters").value = info.chapters_text || "";
        out.textContent = `Suggested ${(info.chapters || []).length} chapter(s) from ${info.transcript_words || 0} spoken words!`;
      } else {
        out.textContent = "Chapter suggest error: " + (await res.text());
      }
    });

    document.getElementById("btn-ai-auto-caption").addEventListener("click", async () => {
      const out = document.getElementById("ai-caption-status");
      if (!selectedFile && !manualFilePath) { out.textContent = "Select a media file first."; return; }
      out.textContent = "Preparing local Whisper AI (0 cloud calls)...";
      try {
        let targetPath = manualFilePath;
        if (!targetPath && selectedFile) {
          const up = await uploadBinaryWithProgress(`/api/upload-file?filename=${encodeURIComponent(selectedFile.name)}`, selectedFile);
          targetPath = up.path;
          manualFilePath = targetPath;
          selectedFile = null;
        }
        out.textContent = "Transcribing locally on your device...";
        const res = await fetch("/api/ai/auto-caption", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ file_path: targetPath }),
        });
        if (!res.ok) {
          out.textContent = await res.text();
          return;
        }
        const info = await res.json();
        generatedVttPath = info.vtt_path;
        if (info.chapters_text) document.getElementById("pub-chapters").value = info.chapters_text;
        out.textContent = `Generated local Whisper .vtt + ${info.chapter_count || 0} smart chapter(s)!`;
      } catch (err) {
        out.textContent = "Local AI error: " + err.message;
      }
    });

    // Inline Edit Creation handlers.
    function openEditCreation(c) {
      document.getElementById("edit-slug").value = c.slug;
      document.getElementById("edit-title").value = c.title;
      document.getElementById("edit-desc").value = c.description_md || "";
      document.getElementById("edit-tags").value = (c.tags || []).join(", ");
      document.getElementById("edit-yt-id").value = c.youtube_mirror_video_id || "";
      document.getElementById("edit-thumb-file").value = "";
      document.getElementById("edit-status").textContent = "";
      document.getElementById("edit-creation-card").style.display = "block";
    }
    document.getElementById("btn-cancel-edit").addEventListener("click", () => { document.getElementById("edit-creation-card").style.display = "none"; });
    document.getElementById("btn-save-edit").addEventListener("click", async () => {
      const slug = document.getElementById("edit-slug").value;
      const title = document.getElementById("edit-title").value.trim();
      const description_md = document.getElementById("edit-desc").value.trim();
      const tags = document.getElementById("edit-tags").value.split(",").map((t) => t.trim()).filter(Boolean);
      const youtube_mirror_video_id = document.getElementById("edit-yt-id").value.trim();
      const thumbFile = document.getElementById("edit-thumb-file").files?.[0];
      const out = document.getElementById("edit-status");
      out.textContent = "Saving & re-signing...";
      try {
        let thumbnail_path = null;
        if (thumbFile) {
          const optThumb = await prepareImageForUpload(thumbFile, { maxWidth: 1920, maxHeight: 1080 });
          const up = await uploadBinaryWithProgress(`/api/upload-thumbnail?filename=${encodeURIComponent(thumbFile.name)}`, optThumb);
          thumbnail_path = up.path;
        }
        const res = await fetch("/api/creations/update", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ slug, title, description_md, tags, thumbnail_path, youtube_mirror_video_id }),
        });
        if (!res.ok) throw new Error(await res.text());
        out.textContent = "Saved!";
        setTimeout(() => { document.getElementById("edit-creation-card").style.display = "none"; refresh(); }, 500);
      } catch (err) { out.textContent = "Error: " + err.message; }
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

    let profileFormDirty = false;
    ["prof-name", "prof-slug", "prof-bio", "prof-fiat-url", "prof-bolt12", "prof-vanity-domain"].forEach((id) => {
      document.getElementById(id)?.addEventListener("input", () => {
        profileFormDirty = true;
      });
    });

    async function refresh() {
      const res = await fetch("/api/status");
      if (!res.ok) return;
      statusData = await res.json();
      const avHtml = avatarInnerHtml(statusData.avatar_url, statusData.handle);
      document.getElementById("top-avatar").innerHTML = avHtml;
      document.getElementById("studio-side-avatar").innerHTML = avHtml;
      document.getElementById("studio-side-name").textContent = statusData.display_name || "Your Channel";
      document.getElementById("studio-side-handle").textContent = statusData.handle;
      document.getElementById("stat-creations").textContent = statusData.creations.length;
      document.getElementById("encoder-pill").textContent = "HW: " + (statusData.top_encoder || "CPU");
      document.getElementById("toggle-public-discovery").checked = !!statusData.public_discovery;
      // Preserve unsaved edits in the Customization profile form during background refreshes.
      if (!profileFormDirty) {
        document.getElementById("prof-name").value = statusData.display_name || "";
        document.getElementById("prof-slug").value = (statusData.handle || "").replace(/^@/, "").split("#")[0];
        document.getElementById("prof-bio").value = statusData.bio || "";
      }
      const domInput = document.getElementById("prof-vanity-domain");
      if (domInput && statusData.vanity_domain && !profileFormDirty) {
        domInput.value = statusData.vanity_domain;
        const lowDom = statusData.vanity_domain.toLowerCase();
        if (lowDom.includes("github.com/")) selectVerifyTab("github");
        else if (lowDom.includes(".github.io")) selectVerifyTab("website");
        const staticUrlInput = document.getElementById("static-export-base-url");
        if (staticUrlInput && !staticUrlInput.value && !lowDom.includes("github.com/")) {
          staticUrlInput.value = `https://${statusData.vanity_domain}`;
        }
      }
      const domPill = document.getElementById("domain-verify-pill");
      if (domPill) {
        if (statusData.verified_domain) {
          domPill.textContent = `✓ Verified @${statusData.verified_domain}`;
          domPill.className = "pill online";
        } else if (statusData.vanity_domain) {
          domPill.textContent = `Claimed: @${statusData.vanity_domain} (Click Verify)`;
          domPill.className = "pill";
        } else {
          domPill.textContent = `Layer 1: ${statusData.handle}`;
          domPill.className = "pill";
        }
      }
      const fiat = (statusData.payment_links || []).find((p) => p.kind === "fiat");
      const b12 = (statusData.payment_links || []).find((p) => p.kind === "bolt12");
      if (!profileFormDirty) {
        document.getElementById("prof-fiat-url").value = fiat ? fiat.value : "";
        document.getElementById("prof-bolt12").value = b12 ? b12.value : "";
      }
      document.getElementById("channel-id-box").value = statusData.channel_id;
      document.getElementById("lifeboat-snippet").value = statusData.lifeboat_bio_snippet;
      document.getElementById("peer-ticket-box").value = statusData.peer_ticket;
      document.getElementById("seedbox-cmd-box").value = `MIRROR_CHANNEL=${statusData.channel_id} docker compose up -d   # or: localpeerd start --pin-budget-gb 50 --mirror ${statusData.channel_id}`;
      document.getElementById("settings-obs").textContent = "OBS Browser Source: " + statusData.http_gateway_url + "/obs-alerts";

      // Show 60-second creator onboarding card only for brand-new channels until dismissed.
      const welcomeCard = document.getElementById("welcome-card");
      const dismissed = localStorage.getItem("lp_welcome_dismissed") === "1";
      welcomeCard.style.display = (!dismissed && statusData.creations.length === 0) ? "block" : "none";
      updateRecoveryBackupUI();

      const tbody = document.getElementById("catalog-rows");
      tbody.innerHTML = "";
      for (const c of statusData.creations) {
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
      if (dashSub && typeof statusData.total_subscribers === "number") {
        dashSub.textContent = String(statusData.total_subscribers);
      }

      // Render native P2P subscriptions right at the top of Viewer -> Subscriptions
      const p2pGrid = document.getElementById("p2p-subs-grid");
      const p2pCount = document.getElementById("p2p-subs-count");
      const p2pSubs = statusData.p2p_subscribed_channels || [];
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
      for (const s of statusData.imported_subscriptions || []) {
        const tr = document.createElement("tr");
        const mode = s.linked_localpeer_channel ? "Native LocalPeer P2P" : "Local Atom RSS (Auto-upgrades on Lifeboat)";
        tr.innerHTML = `<td>${escapeHtml(s.title)}</td><td class="mono">${escapeHtml(s.external_channel_id)}</td><td><span class="pill">${mode}</span></td>`;
        subsBody.appendChild(tr);
      }
      renderEarnHub();
      await refreshDiscover(false);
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
    document.getElementById("support-mode").addEventListener("change", () => renderSponsor(currentSocial?.active_sponsors));

    function renderUpNext() {
      const box = document.getElementById("upnext-list");
      const heading = document.getElementById("upnext-heading");
      box.innerHTML = "";
      if (activePlaylist && activePlaylist.items?.length) {
        heading.textContent = `Playlist: ${activePlaylist.title} (${activePlaylistIdx + 1} / ${activePlaylist.items.length})`;
        activePlaylist.items.forEach((item, idx) => {
          const row = document.createElement("div");
          row.className = "upnext-card";
          if (idx === activePlaylistIdx) row.style.borderColor = "var(--cyan)";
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
          row.addEventListener("click", () => { activePlaylistIdx = idx; loadCreation(item, 0, true); });
          box.appendChild(row);
        });
        return;
      }
      heading.textContent = "Up Next";
      const related = allKnownItems.filter((i) => !currentCreation || !(i.creator === currentCreation.creator && i.slug === currentCreation.slug));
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

    let visualGuardTimer = null;
    const visualNsfwRevealedBlobs = new Set();
    let visualGuardCanvas = null;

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
    // (`VULN-7`, catches `"gts6"` bait-and-switch explicit frames hidden after a clean intro).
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

    document.getElementById("btn-reveal-visual-nsfw")?.addEventListener("click", () => {
      if (currentCreation?.blob) visualNsfwRevealedBlobs.add(currentCreation.blob);
      const v = document.getElementById("player");
      if (v) {
        v.style.filter = "";
        v.play().catch(() => {});
      }
      const shield = document.getElementById("visual-nsfw-watch-shield");
      if (shield) shield.style.display = "none";
    });
    document.getElementById("btn-report-visual-nsfw")?.addEventListener("click", () => {
      document.getElementById("btn-watch-report-illegal")?.click();
    });

    async function loadCreation(c, resumeSec = 0, keepPlaylist = false, opts = {}) {
      const mySeq = ++loadCreationSeq;
      if (historyTimer) {
        clearInterval(historyTimer);
        historyTimer = null;
      }
      if (!keepPlaylist) activePlaylist = null;
      currentCreation = c;
      showHiddenComments = false;
      document.getElementById("member-lock-box").style.display = "none";
      if (isStudioMode) applyModeChrome(false);
      document.getElementById("social-sync-note").textContent = "";
      document.getElementById("tip-drawer").style.display = "none";
      document.getElementById("now-playing-title").textContent = c.title;
      document.getElementById("watch-creator").textContent = c.creator_handle;
      document.getElementById("watch-avatar").innerHTML = avatarInnerHtml(c.creator_avatar_url, c.creator_handle);
      document.getElementById("watch-creator").onclick = () => openChannelPage(c.creator);
      document.getElementById("watch-avatar").onclick = () => openChannelPage(c.creator);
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
      provRow.querySelector("#btn-open-orig-creator")?.addEventListener("click", () => openChannelPage(c.provenance_original_creator));
      provRow.querySelectorAll("[data-remix-ch]").forEach((el) => {
        el.addEventListener("click", () => openChannelPage(el.dataset.remixCh));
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

      switchTab("viewer", opts);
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

      // Clear any previous subtitle <track> elements.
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
          // Apply saved preference immediately (handles tracks already cached by the browser).
          syncPlayerCaptionTracks();
        } else if (ccSel) {
          ccSel.style.opacity = "0.55";
          ccSel.title = "No captions on this video — your size choice will apply to captioned videos";
        }
        if (resumeSec > 3) {
          video.onloadedmetadata = () => { video.currentTime = resumeSec; video.onloadedmetadata = null; };
        }

        // Record Watch History immediately & periodically save playback position.
        fetch("/api/history", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ creator: c.creator, slug: c.slug, position_sec: resumeSec || 0 }),
        });
        if (historyTimer) clearInterval(historyTimer);
        let activeWatchSecs = 0;
        let viewReceiptSent = false;
        const viewTargetSlug = c.slug;
        const viewTargetCreator = c.creator;
        const viewDurationMs = c.duration_ms || null;
        const viewThresholdSecs = (viewDurationMs && viewDurationMs > 0 && viewDurationMs < 60000)
          ? Math.max(3, Math.floor((viewDurationMs / 1000) / 2))
          : 30;
        historyTimer = setInterval(() => {
          if (currentCreation && currentCreation.slug === viewTargetSlug && !video.paused && !video.ended && video.currentTime > 2) {
            activeWatchSecs += 10;
            fetch("/api/history", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ creator: currentCreation.creator, slug: currentCreation.slug, position_sec: Math.floor(video.currentTime) }),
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

    document.getElementById("btn-watch-later").addEventListener("click", (e) => {
      if (currentCreation) toggleWatchLater(currentCreation.creator, currentCreation.slug, e.target);
    });
    document.getElementById("btn-watch-subscribe").addEventListener("click", async (e) => {
      if (!currentCreation) return;
      e.target.textContent = "Subscribing...";
      const res = await fetch("/api/subscribe", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ peer_ticket: currentCreation.creator, auto_pin: true }),
      });
      e.target.textContent = res.ok ? "Subscribed ✓" : "Retry";
      const coseedBtn = document.getElementById("btn-watch-coseed");
      if (coseedBtn && res.ok) coseedBtn.textContent = "Co-Seeding ✓";
      await refresh();
    });
    document.getElementById("btn-watch-coseed")?.addEventListener("click", async (e) => {
      if (!currentCreation) return;
      const btn = e.currentTarget;
      btn.textContent = "Pinning channel...";
      const res = await fetch("/api/subscribe", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ peer_ticket: currentCreation.creator, auto_pin: true }),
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
      await refresh();
    });
    document.getElementById("btn-watch-tip").addEventListener("click", () => {
      const drawer = document.getElementById("tip-drawer");
      drawer.style.display = drawer.style.display === "none" ? "block" : "none";
    });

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
        const preservedExtras = (statusData?.payment_links || [])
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
        profileFormDirty = false;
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

    document.getElementById("btn-share").addEventListener("click", (e) => {
      if (!currentCreation) return;
      navigator.clipboard?.writeText(currentCreation.share_url);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Share"), 1400);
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
      if (!statusData) return;
      navigator.clipboard?.writeText(statusData.lifeboat_bio_snippet);
      e.target.textContent = "Copied " + statusData.lifeboat_bio_snippet + "!";
      setTimeout(() => (e.target.textContent = "3. Copy YouTube Lifeboat Link"), 2000);
    });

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
      const ownerControls = currentSocial?.is_owner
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
      row.querySelectorAll('[data-ch="1"]').forEach((el) => el.addEventListener("click", () => openChannelPage(c.author)));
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
      if (currentSocial?.is_owner) {
        row.querySelector('[data-mod="pin"]').addEventListener("click", () => moderateComment(currentCreation.slug, c.comment_id, "pin", "watch"));
        row.querySelector('[data-mod="heart"]').addEventListener("click", () => moderateComment(currentCreation.slug, c.comment_id, "heart", "watch"));
        row.querySelector('[data-mod="hide"]').addEventListener("click", () => moderateComment(currentCreation.slug, c.comment_id, "hide", "watch"));
      }
      return row;
    }

    function renderCommentsList() {
      const list = document.getElementById("comments-list");
      const toggleBtn = document.getElementById("btn-toggle-hidden");
      list.innerHTML = "";
      if (currentSocial?.comments_disabled_by_family_mode) {
        toggleBtn.style.display = "none";
        list.innerHTML = `<div class="muted">🔒 Comments and external links are hidden while <strong>Family Mode</strong> is active.</div>`;
        return;
      }
      const all = currentSocial?.comments || [];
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
    document.getElementById("btn-toggle-hidden").addEventListener("click", () => { showHiddenComments = !showHiddenComments; renderCommentsList(); });
    document.getElementById("chk-advisory-shield").addEventListener("change", () => renderCommentsList());

    async function loadSocial() {
      if (!currentCreation) return;
      const res = await fetch(`/api/social/${encodeURIComponent(currentCreation.creator)}/${encodeURIComponent(currentCreation.slug)}`);
      currentSocial = await res.json();
      document.getElementById("like-count").textContent = currentSocial.likes;
      document.getElementById("dislike-count").textContent = currentSocial.dislikes;
      if (currentSocial.views && currentCreation) {
        const v = currentSocial.views;
        const metaEl = document.getElementById("watch-meta-line");
        if (metaEl) {
          const viewLabel = v.total_views === 1 ? "1 view" : `${v.total_views || 0} views`;
          const breakdown = `(${v.direct_p2p_streams || 0} P2P · ${v.swarm_views || 0} Swarm · ${v.web_portal_views || 0} Web)`;
          metaEl.textContent = `${viewLabel} ${breakdown} · Published ${fmtAgo(currentCreation.published_at)} · ${fmtBytes(currentCreation.byte_len)}`;
        }
      }
      renderSponsor(currentSocial.active_sponsors);

      const tipBtn = document.getElementById("btn-watch-tip");
      const tipDrawer = document.getElementById("tip-drawer");
      const tips = currentSocial.payment_links || [];
      if (tips.length > 0) {
        tipBtn.style.display = "inline-block";
        tipDrawer.innerHTML = `<strong>Support ${escapeHtml(currentCreation.creator_handle)} Directly (0% Platform Cut)</strong><div class="row">` +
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
      if (!currentCreation) return;
      const note = document.getElementById("social-sync-note");
      note.textContent = "Signing (anti-bot micro-PoW) & delivering to creator over P2P...";
      const res = await fetch("/api/comment", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ creator: currentCreation.creator, slug: currentCreation.slug, body_md, parent_id }),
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
    document.getElementById("btn-comment").addEventListener("click", () => {
      const text = document.getElementById("comment-input").value.trim();
      if (text) postComment(text, null);
    });

    async function react(vote) {
      if (!currentCreation) return;
      const note = document.getElementById("social-sync-note");
      note.textContent = "Signing & syncing reaction...";
      const res = await fetch("/api/react", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ creator: currentCreation.creator, slug: currentCreation.slug, vote }),
      });
      if (res.ok) {
        const info = await res.json();
        note.textContent = info.synced_to_creator ? "Reaction synced to creator!" : "Reaction saved locally.";
        await loadSocial();
      } else {
        note.textContent = "Error: " + (await res.text());
      }
    }
    document.getElementById("btn-like").addEventListener("click", () => react(1));
    document.getElementById("btn-dislike").addEventListener("click", () => react(-1));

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

    // === Studio Earn Hub: Multi-Sponsor Manager, Live Preview & Local-LLM Media Kit ===
    let earnMediaKitCache = null;

    function updateSponsorPreview() {
      const name = document.getElementById("sp-name").value.trim() || "Your Sponsor Name";
      const cta = document.getElementById("sp-cta").value.trim() || "Your offer headline appears here";
      const code = document.getElementById("sp-code").value.trim();
      const mode = document.getElementById("sp-target-mode").value;
      const tag = document.getElementById("sp-target-tag").value.trim().replace(/^#/, "");
      const utm = document.getElementById("sp-append-utm").checked;

      document.getElementById("sp-prev-name").textContent = name;
      document.getElementById("sp-prev-cta").textContent = cta;
      let scopeLabel = "Entire Back Catalog";
      if (mode === "tag") scopeLabel = tag ? `Videos tagged #${tag}` : "Pick a #topic tag";
      if (mode === "slugs") {
        const picked = document.querySelectorAll("#sp-slug-picker input:checked").length;
        scopeLabel = picked ? `${picked} selected video(s)` : "Pick specific videos";
      }
      const parts = [scopeLabel];
      if (code) parts.push(`Promo code: ${code}`);
      if (utm) parts.push("Auto-UTM enabled");
      document.getElementById("sp-prev-meta").textContent = parts.join(" · ");
    }

    function syncSponsorTargetBoxes() {
      const mode = document.getElementById("sp-target-mode").value;
      document.getElementById("sp-tag-box").style.display = mode === "tag" ? "block" : "none";
      document.getElementById("sp-slugs-box").style.display = mode === "slugs" ? "block" : "none";
      updateSponsorPreview();
    }

    function resetSponsorForm() {
      document.getElementById("sp-campaign-id").value = "";
      document.getElementById("sp-name").value = "";
      document.getElementById("sp-cta").value = "";
      document.getElementById("sp-url").value = "";
      document.getElementById("sp-code").value = "";
      document.getElementById("sp-target-mode").value = "all";
      document.getElementById("sp-target-tag").value = "";
      document.getElementById("sp-duration-days").value = "30";
      document.getElementById("sp-append-utm").checked = true;
      document.querySelectorAll("#sp-slug-picker input").forEach((cb) => { cb.checked = false; });
      document.getElementById("btn-sponsor").textContent = "+ Add / Launch Sponsor Campaign";
      document.getElementById("btn-sponsor-cancel").style.display = "none";
      syncSponsorTargetBoxes();
    }

    function renderEarnHub() {
      if (!statusData) return;
      const allSponsors = statusData.all_sponsors || statusData.active_sponsors || [];
      const activeSponsors = allSponsors.filter((s) => s.status === "active");
      const tips = statusData.payment_links || [];

      const kpiSp = document.getElementById("earn-kpi-sponsors");
      if (kpiSp) kpiSp.textContent = String(activeSponsors.length);
      const kpiTips = document.getElementById("earn-kpi-tips");
      if (kpiTips) kpiTips.textContent = String(tips.length);

      // Populate #topic quick chips & video multi-select picker from the creator's catalog
      const creations = statusData.creations || [];
      const tagMap = new Map();
      for (const c of creations) {
        for (const t of c.tags || []) {
          const clean = String(t).trim().replace(/^#/, "").toLowerCase();
          if (clean) tagMap.set(clean, (tagMap.get(clean) || 0) + 1);
        }
      }
      const topicChips = document.getElementById("sp-topic-chips");
      if (topicChips) {
        topicChips.innerHTML = "";
        if (tagMap.size === 0) {
          topicChips.innerHTML = `<span class="muted" style="font-size:12px">Add #topic tags to your videos in Content to unlock topic-targeted sponsors.</span>`;
        } else {
          for (const [tag, cnt] of Array.from(tagMap.entries()).sort((a, b) => b[1] - a[1]).slice(0, 12)) {
            const btn = document.createElement("button");
            btn.type = "button";
            btn.className = "tag-chip-btn";
            btn.textContent = `#${tag} (${cnt})`;
            btn.addEventListener("click", () => {
              document.getElementById("sp-target-tag").value = tag;
              updateSponsorPreview();
            });
            topicChips.appendChild(btn);
          }
        }
      }

      const picker = document.getElementById("sp-slug-picker");
      if (picker) {
        const previouslyChecked = new Set(Array.from(picker.querySelectorAll("input:checked")).map((i) => i.value));
        picker.innerHTML = "";
        if (!creations.length) {
          picker.innerHTML = `<div class="muted" style="font-size:12px">Publish at least one video to target specific videos.</div>`;
        } else {
          for (const c of creations) {
            const lbl = document.createElement("label");
            const checked = previouslyChecked.has(c.slug) ? "checked" : "";
            lbl.innerHTML = `<input type="checkbox" value="${escapeHtml(c.slug)}" ${checked} style="width:auto" /> <span>${escapeHtml(c.title)}</span>`;
            lbl.querySelector("input").addEventListener("change", updateSponsorPreview);
            picker.appendChild(lbl);
          }
        }
      }

      // Render Active & Past Sponsor Campaigns table
      const tbody = document.getElementById("sponsors-rows");
      if (tbody) {
        tbody.innerHTML = "";
        if (!allSponsors.length) {
          tbody.innerHTML = `<tr><td colspan="6" class="muted">No sponsor campaigns yet. Launch one above—or run multiple brands by #topic!</td></tr>`;
        } else {
          for (const sp of allSponsors) {
            const tr = document.createElement("tr");
            const scope = sp.target_mode === "slugs"
              ? `${(sp.target_slugs || []).length} targeted video(s)`
              : "All Catalog";
            const endDate = sp.expires_at ? new Date(sp.expires_at * 1000).toLocaleDateString() : "—";
            const statusCls = sp.status === "active" ? "active" : (sp.status === "scheduled" ? "scheduled" : "ended");
            const statusLbl = sp.status === "active" ? "Active" : (sp.status === "scheduled" ? "Scheduled" : "Ended");
            tr.innerHTML = `
              <td><span class="status-pill ${statusCls}">${statusLbl}</span></td>
              <td>
                <strong>${escapeHtml(sp.sponsor_name)}</strong>
                <div class="muted" style="font-size:12px">${escapeHtml(sp.cta_title)}</div>
              </td>
              <td><span class="pill">${escapeHtml(scope)}</span></td>
              <td>${sp.promo_code ? `<code class="mono" style="color:var(--cyan)">${escapeHtml(sp.promo_code)}</code>` : `<span class="muted">—</span>`}</td>
              <td class="muted" style="font-size:12px">${escapeHtml(endDate)}</td>
              <td style="white-space:nowrap">
                <button class="btn secondary sm sp-edit-btn">Edit</button>
                ${sp.status === "active" ? `<button class="btn secondary sm sp-end-btn" style="margin-left:4px;color:var(--rose)">End</button>` : ""}
              </td>
            `;
            tr.querySelector(".sp-edit-btn").addEventListener("click", () => {
              document.getElementById("sp-campaign-id").value = sp.campaign_id;
              document.getElementById("sp-name").value = sp.sponsor_name;
              document.getElementById("sp-cta").value = sp.cta_title;
              document.getElementById("sp-url").value = sp.cta_url;
              document.getElementById("sp-code").value = sp.promo_code || "";
              document.getElementById("sp-target-mode").value = sp.target_mode === "slugs" ? "slugs" : "all";
              syncSponsorTargetBoxes();
              if (sp.target_mode === "slugs") {
                const wanted = new Set(sp.target_slugs || []);
                document.querySelectorAll("#sp-slug-picker input").forEach((cb) => {
                  cb.checked = wanted.has(cb.value);
                });
              }
              document.getElementById("btn-sponsor").textContent = "Save Campaign Changes";
              document.getElementById("btn-sponsor-cancel").style.display = "inline-block";
              updateSponsorPreview();
              document.getElementById("sp-name").focus();
            });
            const endBtn = tr.querySelector(".sp-end-btn");
            if (endBtn) {
              endBtn.addEventListener("click", async () => {
                const res = await fetch("/api/sponsor/end", {
                  method: "POST",
                  headers: { "Content-Type": "application/json" },
                  body: JSON.stringify({ campaign_id: sp.campaign_id }),
                });
                document.getElementById("sp-status").textContent = res.ok
                  ? `Ended "${sp.sponsor_name}" across your P2P swarm.`
                  : "Error: " + (await res.text());
                await refresh();
                loadEarnMediaKit();
              });
            }
            tbody.appendChild(tr);
          }
        }
      }

      // Render direct tip links preview inside Earn
      const tipBox = document.getElementById("earn-tips-preview");
      if (tipBox) {
        if (!tips.length) {
          tipBox.innerHTML = `<span class="muted">No direct tip links added yet. Click "Edit Tip &amp; Payment Links" to add Ko-fi, Stripe, or Lightning.</span>`;
        } else {
          tipBox.innerHTML = tips.map((p) => p.kind === "fiat"
            ? `<a class="pill online" href="${safeHref(p.value)}" target="_blank" rel="noopener noreferrer">${escapeHtml(p.label)}: ${escapeHtml(p.value)}</a>`
            : `<span class="pill mono">${escapeHtml(p.label)}: ${escapeHtml(p.value.slice(0, 32))}…</span>`
          ).join("");
        }
      }
      updateSponsorPreview();
    }

    async function loadEarnMediaKit() {
      const res = await fetch("/api/earn/media-kit");
      if (!res.ok) return;
      earnMediaKitCache = await res.json();
      const inv = document.getElementById("earn-topic-inventory");
      if (inv) {
        const topics = earnMediaKitCache.top_topics || [];
        if (!topics.length) {
          inv.innerHTML = `<span class="muted" style="font-size:12px">Your catalog has ${earnMediaKitCache.video_count || 0} video(s). Add #topic tags to bundle sponsors by topic!</span>`;
        } else {
          inv.innerHTML = topics.map((t) => `<span class="pill">#${escapeHtml(t.tag)} · ${t.count} video(s)</span>`).join("");
        }
      }
      const pre = document.getElementById("mediakit-preview");
      if (pre) pre.textContent = earnMediaKitCache.markdown || "";
    }

    ["sp-name", "sp-cta", "sp-url", "sp-code", "sp-target-tag", "sp-append-utm"].forEach((id) => {
      document.getElementById(id)?.addEventListener("input", updateSponsorPreview);
      document.getElementById(id)?.addEventListener("change", updateSponsorPreview);
    });
    document.getElementById("sp-target-mode")?.addEventListener("change", syncSponsorTargetBoxes);
    document.getElementById("btn-sponsor-cancel")?.addEventListener("click", resetSponsorForm);
    document.getElementById("btn-earn-edit-tips")?.addEventListener("click", () => switchTab("settings"));

    function applySponsorExample(name, cta, url, code, days, note) {
      document.getElementById("sp-campaign-id").value = "";
      document.getElementById("sp-name").value = name;
      document.getElementById("sp-cta").value = cta;
      document.getElementById("sp-url").value = url;
      document.getElementById("sp-code").value = code;
      document.getElementById("sp-target-mode").value = "all";
      document.getElementById("sp-duration-days").value = String(days);
      document.getElementById("sp-append-utm").checked = true;
      syncSponsorTargetBoxes();
      document.getElementById("sp-status").textContent = note;
      document.getElementById("sp-name").scrollIntoView({ behavior: "smooth", block: "center" });
    }
    document.getElementById("btn-ex-affiliate")?.addEventListener("click", () =>
      applySponsorExample(
        "Creator Gear Picks (Affiliate)",
        "My exact mic, camera & mini-PC setup — supports the channel at no extra cost",
        "https://shop.example.org/gear-list?ref=mychannel",
        "GEAR10",
        365,
        "Filled Affiliate Example! Replace the link with your real affiliate URL, then click + Add / Launch Sponsor Campaign."
      )
    );
    document.getElementById("btn-ex-brand")?.addEventListener("click", () =>
      applySponsorExample(
        "UGREEN NASync",
        "Save 20% on 4-Bay All-Flash Home Server & NAS Kits",
        "https://nas.ugreen.com/offer",
        "CREATOR20",
        30,
        "Filled Brand Sponsor Example! You can add a 2nd or 3rd sponsor right after this one."
      )
    );
    document.getElementById("btn-ex-self")?.addEventListener("click", () =>
      applySponsorExample(
        "Support This Channel Directly",
        "Grab my downloadable project files, templates & early access on Ko-fi (0% platform cut)",
        "https://ko-fi.com/yourname",
        "",
        365,
        "Filled Self-Promo Example! Replace the URL with your own Ko-fi, Stripe, merch, or course link."
      )
    );

    document.getElementById("btn-copy-mediakit")?.addEventListener("click", async () => {
      if (!earnMediaKitCache) await loadEarnMediaKit();
      const text = earnMediaKitCache?.markdown || "";
      if (text) {
        await navigator.clipboard?.writeText(text);
        document.getElementById("mediakit-status").textContent = "Copied Markdown Brand Media Kit! Paste into your sponsor pitch email or deck.";
      }
    });
    document.getElementById("btn-copy-llm-prompt")?.addEventListener("click", async () => {
      if (!earnMediaKitCache) await loadEarnMediaKit();
      const text = earnMediaKitCache?.llm_prompt || "";
      if (text) {
        await navigator.clipboard?.writeText(text);
        document.getElementById("mediakit-status").textContent = "Copied Local-LLM Pitch & Pricing Prompt! Paste into Ollama, llama.cpp, or your private AI chat.";
      }
    });
    document.getElementById("btn-toggle-mediakit-preview")?.addEventListener("click", async () => {
      if (!earnMediaKitCache) await loadEarnMediaKit();
      const pre = document.getElementById("mediakit-preview");
      pre.style.display = pre.style.display === "none" ? "block" : "none";
    });

    document.getElementById("btn-sponsor").addEventListener("click", async () => {
      const mode = document.getElementById("sp-target-mode").value;
      const target_slugs = Array.from(document.querySelectorAll("#sp-slug-picker input:checked")).map((cb) => cb.value);
      const campaign_id = document.getElementById("sp-campaign-id").value.trim() || null;
      const res = await fetch("/api/sponsor", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          campaign_id,
          sponsor_name: document.getElementById("sp-name").value.trim(),
          cta_title: document.getElementById("sp-cta").value.trim(),
          cta_url: document.getElementById("sp-url").value.trim(),
          promo_code: document.getElementById("sp-code").value.trim() || null,
          target_mode: mode,
          target_slugs: mode === "slugs" ? target_slugs : null,
          target_tag: mode === "tag" ? document.getElementById("sp-target-tag").value.trim() : null,
          duration_days: parseInt(document.getElementById("sp-duration-days").value || "30", 10) || 30,
          append_utm: document.getElementById("sp-append-utm").checked,
        }),
      });
      if (res.ok) {
        const dto = await res.json();
        document.getElementById("sp-status").textContent = `Live! "${dto.sponsor_name}" is active (0% platform cut).`;
        resetSponsorForm();
        await refresh();
        loadEarnMediaKit();
      } else {
        document.getElementById("sp-status").textContent = "Error: " + (await res.text());
      }
    });

    // === Channel Insurance Batch Importers (Takeout .zip & Local Folder) ===
    document.getElementById("btn-import-takeout").addEventListener("click", async () => {
      const zipFile = document.getElementById("takeout-zip-file").files?.[0];
      const out = document.getElementById("batch-status");
      if (!zipFile) { out.textContent = "Choose a Google Takeout .zip archive first."; return; }
      const tags = document.getElementById("batch-tags").value.split(",").map((t) => t.trim()).filter(Boolean);
      const optimize_mode = document.getElementById("batch-opt-mode").value;
      out.textContent = "Uploading Takeout .zip to local staging...";
      try {
        const up = await uploadBinaryWithProgress(
          `/api/upload-file?filename=${encodeURIComponent(zipFile.name)}`,
          zipFile,
          (loaded, total) => { out.textContent = `Staging Takeout .zip ${Math.round((loaded / total) * 100)}%...`; }
        );
        out.textContent = "Extracting videos, thumbnails & subscriptions offline...";
        const res = await fetch("/api/import-takeout-zip", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ zip_path: up.path, tags, optimize_mode }),
        });
        if (!res.ok) throw new Error(await res.text());
        const r = await res.json();
        out.textContent = `Imported ${r.videos_published} video(s), ${r.playlists_imported} playlist(s), ${r.subscriptions_imported} subscription(s)!`;
        document.getElementById("takeout-zip-file").value = "";
        await refresh();
      } catch (err) { out.textContent = "Takeout import error: " + err.message; }
    });

    document.getElementById("btn-import-folder").addEventListener("click", async () => {
      const folder_path = document.getElementById("batch-folder-path").value.trim();
      const out = document.getElementById("batch-status");
      if (!folder_path) { out.textContent = "Enter a local folder path containing your videos."; return; }
      const tags = document.getElementById("batch-tags").value.split(",").map((t) => t.trim()).filter(Boolean);
      const optimize_mode = document.getElementById("batch-opt-mode").value;
      out.textContent = "Scanning folder, generating 16:9 thumbnails & seeding to vault...";
      try {
        const res = await fetch("/api/import-folder", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ folder_path, tags, optimize_mode }),
        });
        if (!res.ok) throw new Error(await res.text());
        const r = await res.json();
        out.textContent = `Batch complete! Seeded ${r.videos_published} of ${r.total_found} media file(s).`;
        await refresh();
      } catch (err) { out.textContent = "Folder import error: " + err.message; }
    });

    // === Channel Identity Recovery Key Backup & Restore ===
    let revealedRecoveryKey = null;
    function recoveryBackupStorageKey() {
      return statusData?.channel_id ? `lp_key_backed_up_${statusData.channel_id}` : "lp_key_backed_up";
    }
    function updateRecoveryBackupUI() {
      const backedUp = localStorage.getItem(recoveryBackupStorageKey()) === "1";
      const banner = document.getElementById("recovery-reminder-banner");
      const badge = document.getElementById("recovery-backup-badge");
      if (banner) banner.style.display = backedUp ? "none" : "block";
      if (badge) {
        badge.textContent = backedUp ? "Backed Up ✓" : "Action Needed: Back Up Key";
        badge.className = "pill " + (backedUp ? "online" : "");
      }
    }
    function markRecoveryBackedUp(msg) {
      localStorage.setItem(recoveryBackupStorageKey(), "1");
      updateRecoveryBackupUI();
      const note = document.getElementById("recovery-backup-note");
      if (note && msg) note.textContent = msg;
    }
    async function fetchRecoveryKeyRaw() {
      const res = await fetch("/api/recovery/export", { method: "POST" });
      if (!res.ok) throw new Error(await res.text());
      return (await res.json()).recovery_key;
    }
    // Safe 1-click offline .txt backup without revealing the secret key on screen (livestream-safe).
    async function downloadRecoveryBackupTxt() {
      if (!statusData) return;
      const key = revealedRecoveryKey || (await fetchRecoveryKeyRaw());
      const txt = [
        "============================================================",
        "LOCALPEER CHANNEL IDENTITY RECOVERY BACKUP (PRIVATE)",
        "============================================================",
        `Handle       : ${statusData.handle}`,
        `ChannelId    : ${statusData.channel_id}`,
        `Recovery Key : ${key}`,
        `Exported At  : ${new Date().toISOString()}`,
        "",
        "SECURITY RULES:",
        "1. Store this file in a password manager (1Password/Bitwarden/KeePass),",
        "   an encrypted USB drive, or print it and keep it in a safe place.",
        "2. NEVER share this key, screenshot it on stream, or commit it to GitHub.",
        "   Anyone with this key controls your channel. LocalPeer has zero central",
        "   servers and cannot recover a lost key.",
        "",
        "HOW TO RESTORE ON A NEW PC:",
        "Open LocalPeer -> Studio -> 6. Customization -> Restore Identity,",
        "paste the Recovery Key above, and restart LocalPeer.",
        "============================================================",
        "",
      ].join("\n");
      const a = document.createElement("a");
      a.href = URL.createObjectURL(new Blob([txt], { type: "text/plain" }));
      a.download = `localpeer-recovery-${statusData.channel_id.slice(0, 8)}.txt`;
      a.click();
      markRecoveryBackedUp("Backup .txt downloaded! Move it to a password manager or encrypted USB and delete it from Downloads.");
    }
    async function printRecoveryPaperCard() {
      if (!statusData) return;
      const key = revealedRecoveryKey || (await fetchRecoveryKeyRaw());
      const w = window.open("", "_blank", "width=760,height=560");
      if (!w) return;
      w.document.write(`<!DOCTYPE html><html><head><title>LocalPeer Paper Recovery Card</title><style>
        body{font-family:system-ui,sans-serif;padding:32px;color:#0f172a;max-width:680px;margin:0 auto}
        .card{border:2px solid #0f172a;border-radius:12px;padding:24px}
        .key{font-family:monospace;font-size:15px;font-weight:700;background:#f1f5f9;padding:14px;border-radius:8px;word-break:break-all;margin:14px 0;border:1px dashed #334155}
        .warn{font-size:13px;color:#991b1b;background:#fef2f2;padding:10px 12px;border-radius:8px;border:1px solid #fecaca}
      </style></head><body><div class="card">
        <h2 style="margin:0 0 8px">LocalPeer Channel Recovery Card</h2>
        <div><strong>Handle:</strong> ${escapeHtml(statusData.handle)}</div>
        <div style="font-size:12px;color:#475569;word-break:break-all;margin-top:4px"><strong>ChannelId:</strong> ${escapeHtml(statusData.channel_id)}</div>
        <div class="key">${escapeHtml(key)}</div>
        <div class="warn"><strong>KEEP PRIVATE &amp; OFFLINE:</strong> Whoever holds this LP1 key owns this channel. LocalPeer has zero central servers and cannot reset lost keys. To restore on a new PC: Studio &rarr; 6. Customization &rarr; Restore Identity.</div>
      </div></body></html>`);
      w.document.close();
      w.focus();
      w.print();
      markRecoveryBackedUp("Paper Recovery Card sent to printer! Store it somewhere safe offline.");
    }

    document.getElementById("btn-quick-download-recovery").addEventListener("click", downloadRecoveryBackupTxt);
    document.getElementById("btn-banner-download-key").addEventListener("click", downloadRecoveryBackupTxt);
    document.getElementById("btn-print-recovery").addEventListener("click", printRecoveryPaperCard);
    document.getElementById("btn-banner-print-key").addEventListener("click", printRecoveryPaperCard);
    document.getElementById("btn-banner-open-key").addEventListener("click", () => switchTab("settings"));
    document.getElementById("btn-welcome-backup")?.addEventListener("click", () => {
      setMode(true);
      switchTab("settings");
      document.getElementById("recovery-key-box")?.scrollIntoView({ behavior: "smooth", block: "center" });
    });

    document.getElementById("btn-reveal-recovery").addEventListener("click", async (e) => {
      const box = document.getElementById("recovery-key-box");
      if (revealedRecoveryKey) {
        revealedRecoveryKey = null;
        box.value = "••••••••••••••••••••••••••••••••••••••••••••••••••••";
        e.target.textContent = "Reveal Key on Screen";
        document.getElementById("btn-copy-recovery").style.display = "none";
        document.getElementById("btn-download-recovery").style.display = "none";
        return;
      }
      revealedRecoveryKey = await fetchRecoveryKeyRaw();
      box.value = revealedRecoveryKey;
      e.target.textContent = "Hide Key";
      document.getElementById("btn-copy-recovery").style.display = "inline-block";
      document.getElementById("btn-download-recovery").style.display = "inline-block";
    });
    document.getElementById("btn-copy-recovery").addEventListener("click", (e) => {
      if (!revealedRecoveryKey) return;
      navigator.clipboard?.writeText(revealedRecoveryKey);
      e.target.textContent = "Copied!";
      markRecoveryBackedUp("Copied to clipboard! Paste into your password manager and clear your clipboard.");
      setTimeout(() => (e.target.textContent = "Copy Key"), 1500);
    });
    document.getElementById("btn-download-recovery").addEventListener("click", downloadRecoveryBackupTxt);
    document.getElementById("btn-restore-recovery").addEventListener("click", async () => {
      const recovery_input = document.getElementById("recovery-restore-input").value.trim();
      const out = document.getElementById("recovery-status");
      if (!recovery_input) { out.textContent = "Paste a LP1-... key or 12+ word passphrase first."; return; }
      if (!confirm("Restore this channel identity? Your current identity.key will be backed up to identity.key.bak.* first.")) return;
      const res = await fetch("/api/recovery/restore", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ recovery_input }),
      });
      if (res.ok) {
        const info = await res.json();
        out.textContent = `${info.message} (ChannelId: ${info.restored_channel_id.slice(0, 16)}…)`;
      } else {
        out.textContent = "Restore error: " + (await res.text());
      }
    });

    // === Live Streaming Studio (OBS RTMP + Browser MediaRecorder + Live Viewer & SuperChats) ===
    let activeLiveSession = null;
    let browserCaptureStream = null;
    let browserRecorder = null;
    let browserSegSeq = 0;
    let watchingLive = null;
    let livePollTimer = null;
    let playedLiveSeqs = new Set();

    async function refreshLiveStreams() {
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

      // Render pulsing "LIVE NOW" cards in Home & Discover for active local & P2P broadcasts.
      // Diff by stream signature first so unchanged live strips never rebuild or flicker.
      const strip = document.getElementById("live-now-strip");
      const active = (data.streams || []).filter((s) => !s.ended);
      const liveSig = active.map((s) => `${s.creator}/${s.stream_slug}:${s.segment_count}`).join("|");
      if (liveSig === lastRenderedLiveSig) return;
      lastRenderedLiveSig = liveSig;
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
        browserRecorder = new MediaRecorder(browserCaptureStream);
        browserRecorder.ondataavailable = async (ev) => {
          if (!ev.data || ev.data.size === 0) return;
          const seq = browserSegSeq++;
          const buf = await ev.data.arrayBuffer();
          const r = await fetch(`/api/live/ingest-segment?slug=${encodeURIComponent(slug)}&seq=${seq}&duration_ms=2000`, {
            method: "POST",
            body: buf,
          });
          if (r.ok) {
            document.getElementById("live-seg-counter").textContent = `Segments: ${seq + 1}`;
          }
        };
        browserRecorder.start(2000);
        document.getElementById("live-start-status").textContent = "Broadcasting live 2s P2P segments from browser!";
      } catch (err) {
        document.getElementById("live-start-status").textContent = "Capture canceled or blocked: " + err.message;
      }
    }

    function stopBrowserBroadcast() {
      if (browserRecorder && browserRecorder.state !== "inactive") browserRecorder.stop();
      browserRecorder = null;
      if (browserCaptureStream) browserCaptureStream.getTracks().forEach((t) => t.stop());
      browserCaptureStream = null;
      document.getElementById("live-preview").style.display = "none";
      document.getElementById("btn-live-stop-browser").style.display = "none";
    }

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
        await refresh();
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
      const slug = activeLiveSession?.slug || statusData?.creations?.[0]?.slug || "live-channel";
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
        const segPill = document.getElementById("live-watch-seg-pill");
        const lp = document.getElementById("live-player");
        if (latest) {
          segPill.textContent = `Seg #${latest.seq}`;
          if (!playedLiveSeqs.has(latest.seq)) {
            playedLiveSeqs.add(latest.seq);
            lp.src = latest.url;
            lp.play().catch(() => {});
          }
          statusEl.textContent = data.ended ? "Stream Ended — Saved as Permanent VOD Replay" : "Streaming Live over Verified P2P Chunks";
        } else {
          statusEl.textContent = "Waiting for broadcaster's first 2s segment...";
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

    function openLiveWatch(stream) {
      if (isStudioMode) setMode(false);
      watchingLive = stream;
      playedLiveSeqs = new Set();
      document.getElementById("live-watch-title").textContent = stream.title;
      document.getElementById("live-watch-creator").textContent = stream.creator_handle;
      switchTab("live-watch");
      if (livePollTimer) clearInterval(livePollTimer);
      pollLiveWatch();
      livePollTimer = setInterval(() => {
        if (document.getElementById("tab-live-watch").classList.contains("active")) pollLiveWatch();
        else { clearInterval(livePollTimer); livePollTimer = null; }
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
      if (res.ok) { inp.value = ""; pollLiveWatch(); }
    }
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
      const slug = activeLiveSession?.slug || statusData?.creations?.[0]?.slug || "live-channel";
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

    // === Playlists, 0%-Cut Encrypted Memberships & Day-1 RSS Feed Handlers ===
    let cachedPlaylists = [];
    async function loadPlaylists() {
      const res = await fetch("/api/playlists");
      if (!res.ok) return;
      const data = await res.json();
      cachedPlaylists = data.playlists || [];

      const sel = document.getElementById("watch-pl-select");
      sel.innerHTML = `<option value="">+ Add to Playlist...</option>` +
        cachedPlaylists.map((p) => `<option value="${escapeHtml(p.playlist_id)}">${escapeHtml(p.title)} (${(p.items || []).length})</option>`).join("");

      const box = document.getElementById("playlists-container");
      box.innerHTML = "";
      if (!cachedPlaylists.length) {
        box.innerHTML = `<div class="card"><span class="muted">No playlists yet. Create one above to organize series, courses, or favorites!</span></div>`;
        return;
      }
      for (const pl of cachedPlaylists) {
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
          const vc = buildVideoCard(item);
          vc.addEventListener("click", (e) => {
            if (e.target.closest("button") || e.target.closest("[data-ch]") || e.target.closest("[data-safe-reveal]")) return;
            // Stop propagation so `buildVideoCard`'s bubble listener does not wipe `activePlaylist`
            // or fire a duplicate `/api/watch` request (`W4-P1-3`).
            e.stopPropagation();
            activePlaylist = pl;
            activePlaylistIdx = idx;
            loadCreation(item, 0, true);
          }, true);
          grid.appendChild(vc);
        });
        const playAll = card.querySelector('[data-play-all="1"]');
        if (playAll) {
          playAll.addEventListener("click", () => {
            activePlaylist = pl;
            activePlaylistIdx = 0;
            loadCreation(items[0], 0, true);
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
      if (!playlist_id || !currentCreation) return;
      const res = await fetch("/api/playlists/add", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ playlist_id, creator: currentCreation.creator, slug: currentCreation.slug }),
      });
      document.getElementById("social-sync-note").textContent = res.ok ? "Added video to playlist!" : "Error: " + (await res.text());
      e.target.value = "";
      loadPlaylists();
    });

    async function loadMemberships() {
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

    async function importPassToken(token, statusEl, reloadVideo) {
      if (!token) { statusEl.textContent = "Paste a LP_PASS1:... pass token first."; return; }
      const res = await fetch("/api/memberships/import", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ pass_token: token }),
      });
      if (res.ok) {
        const info = await res.json();
        statusEl.textContent = `Unlocked tier "${info.tier_id}"!`;
        if (reloadVideo && currentCreation) await loadCreation(currentCreation);
      } else {
        statusEl.textContent = "Pass rejected: " + (await res.text());
      }
    }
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
            if (r.ok) loadCreation(await r.json());
          });
        }
        grid.appendChild(card);
      }
    });

    async function loadAutoStartStatus() {
      const res = await fetch("/api/autostart");
      if (!res.ok) return;
      const data = await res.json();
      document.getElementById("toggle-autostart").checked = !!data.enabled;
    }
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

    async function loadVaultAndLanStatus() {
      const [vRes, lRes, sRes] = await Promise.all([
        fetch("/api/vault"),
        fetch("/api/lan-pair"),
        fetch("/api/seedbox"),
      ]);
      if (vRes.ok) {
        const v = await vRes.json();
        document.getElementById("vault-summary-line").textContent =
          `My Uploads: ${fmtBytes(v.own_uploads_bytes)} · Co-Seeded Fan Cache: ${fmtBytes(v.auto_pinned_bytes)} (${v.auto_pinned_blobs} blob(s)) · Path: ${v.data_dir}`;
        document.getElementById("vault-autopin-enabled").checked = !!v.auto_pin_enabled;
        document.getElementById("vault-budget-slider").value = v.auto_pin_budget_gb || 10;
        document.getElementById("vault-budget-label").textContent = `${v.auto_pin_budget_gb || 10} GiB`;
      }
      if (lRes.ok) {
        const l = await lRes.json();
        renderLanPairState(l);
      }
      if (sRes.ok) {
        const s = await sRes.json();
        if (s.paired_target) document.getElementById("seedbox-target-input").value = s.paired_target;
      }
    }

    function renderLanPairState(l) {
      const btn = document.getElementById("btn-toggle-lan");
      const pinBadge = document.getElementById("lan-pin-badge");
      const urlRow = document.getElementById("lan-url-row");
      btn.dataset.active = l.active ? "1" : "0";
      btn.textContent = l.active ? "Disable Wi-Fi Mobile Viewer" : "Enable Wi-Fi Mobile Viewer";
      pinBadge.style.display = l.active ? "inline-block" : "none";
      urlRow.style.display = l.active ? "flex" : "none";
      if (l.active) {
        pinBadge.textContent = `PIN: ${l.pin}`;
        document.getElementById("lan-url-box").value = l.url;
      }
    }

    document.getElementById("vault-budget-slider").addEventListener("input", (e) => {
      document.getElementById("vault-budget-label").textContent = `${e.target.value} GiB`;
    });
    document.getElementById("btn-save-vault").addEventListener("click", async () => {
      const budget_gb = parseInt(document.getElementById("vault-budget-slider").value || "10", 10);
      const auto_pin_enabled = document.getElementById("vault-autopin-enabled").checked;
      const out = document.getElementById("vault-action-status");
      const res = await fetch("/api/vault/settings", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ budget_gb, auto_pin_enabled }),
      });
      if (res.ok) {
        const info = await res.json();
        out.textContent = `Saved (${info.auto_pin_budget_gb} GiB). Evicted ${info.evicted_blobs} stale cached blob(s).`;
        loadVaultAndLanStatus();
      } else {
        out.textContent = "Error: " + (await res.text());
      }
    });
    document.getElementById("btn-clear-cache").addEventListener("click", async () => {
      if (!confirm("Clear cached blobs from subscribed channels? Your own uploads will NOT be deleted.")) return;
      const out = document.getElementById("vault-action-status");
      const res = await fetch("/api/vault/clear-cache", { method: "POST" });
      if (res.ok) {
        const info = await res.json();
        out.textContent = `Cleared ${info.cleared_blobs} cached fan blob(s).`;
        loadVaultAndLanStatus();
      }
    });
    document.getElementById("btn-check-update").addEventListener("click", async () => {
      const out = document.getElementById("update-check-status");
      out.textContent = "Checking Dual-Rail Updates (GitHub Releases + P2P Swarm)...";
      const res = await fetch("/api/check-update");
      if (!res.ok) { out.textContent = "Update check unavailable."; return; }
      const info = await res.json();
      const triple = info.target_triple ? ` [${escapeHtml(info.target_triple)}]` : "";
      const p2pBadge = info.p2p_manifest
        ? ` · <span style="color:var(--emerald)">P2P Swarm v${escapeHtml(info.p2p_manifest.version)} available</span>`
        : "";
      if (info.update_available) {
        const directLink = info.asset_download_url
          ? ` · <a href="${safeHref(info.asset_download_url)}" target="_blank" rel="noopener noreferrer" style="color:var(--emerald)">Direct Binary</a>`
          : "";
        out.innerHTML = `Update available: <strong>v${escapeHtml(info.latest_version)}</strong> (running v${escapeHtml(info.current_version)}${triple}) — <a href="${safeHref(info.release_url)}" target="_blank" rel="noopener noreferrer" style="color:var(--cyan)">Release Notes</a>${directLink}${p2pBadge}`;
      } else if (info.offline) {
        out.innerHTML = `Current version: v${escapeHtml(info.current_version)}${triple} (GitHub offline${p2pBadge}).`;
      } else {
        out.innerHTML = `Up to date! Running v${escapeHtml(info.current_version)}${triple}${p2pBadge}.`;
      }
    });
    document.getElementById("btn-verify-stage-update")?.addEventListener("click", async () => {
      const out = document.getElementById("upd-verify-status");
      const trustedKey = document.getElementById("upd-trusted-key").value.trim();
      const source = document.getElementById("upd-source").value.trim();
      const manifestJson = document.getElementById("upd-manifest-json").value.trim();
      if (!trustedKey || !manifestJson) {
        out.textContent = "Provide both Trusted Ed25519 Key and Signed ReleaseManifest JSON.";
        return;
      }
      out.textContent = "Verifying Ed25519 signature & BLAKE3 digest...";
      const isHex64 = /^[a-fA-F0-9]{64}$/.test(source);
      const res = await fetch("/api/update/verify", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          manifest_json: manifestJson,
          trusted_release_key_hex: trustedKey,
          artifact_path: !isHex64 && source ? source : null,
          peer_hex: isHex64 ? source : null,
        }),
      });
      if (!res.ok) {
        out.textContent = `Verification REJECTED: ${await res.text()}`;
        return;
      }
      const info = await res.json();
      out.innerHTML = `<span style="color:var(--emerald)">✓ Verified v${escapeHtml(info.version)}</span> · BLAKE3 <code>${escapeHtml(info.blake3.slice(0, 16))}…</code> · Staged at <code>${escapeHtml(info.staged_path)}</code>`;
    });
    document.getElementById("btn-toggle-lan").addEventListener("click", async (e) => {
      const currentlyActive = e.target.dataset.active === "1";
      const res = await fetch("/api/lan-pair", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ enabled: !currentlyActive }),
      });
      if (res.ok) renderLanPairState(await res.json());
    });
    document.getElementById("btn-copy-lan-url").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("lan-url-box").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy Phone URL"), 1400);
    });
    document.getElementById("btn-pair-seedbox").addEventListener("click", async () => {
      const target = document.getElementById("seedbox-target-input").value.trim();
      const out = document.getElementById("seedbox-pair-status");
      if (!target) { out.textContent = "Paste your seedbox ChannelId or Peer Ticket JSON first."; return; }
      out.textContent = "Pushing signed catalog to seedbox over iroh 1.5...";
      const res = await fetch("/api/seedbox/pair", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ target }),
      });
      if (res.ok) {
        const info = await res.json();
        out.textContent = `Synced ${info.records_pushed} signed record(s) to seedbox ${info.seedbox_channel_id.slice(0, 14)}…!`;
      } else {
        out.textContent = "Seedbox sync error: " + (await res.text());
      }
    });

    // Quality Switcher (preserves exact playback timestamp when switching renditions).
    document.getElementById("sel-quality").addEventListener("change", async (e) => {
      if (!currentCreation) return;
      const chosenBlob = e.target.value;
      const rend = (currentCreation.renditions || []).find((r) => r.blob === chosenBlob);
      if (!rend) return;
      const savedTime = video.currentTime || 0;
      const wasPlaying = !video.paused;
      const res = await fetch("/api/watch", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          creator: currentCreation.creator,
          blob: rend.blob,
          byte_len: rend.byte_len || 0,
          member_tier_key_id: currentCreation.member_tier_key_id || null,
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

    // Watch Page Human-to-Human Copyright Dispute submission.
    document.getElementById("btn-toggle-dispute").addEventListener("click", () => {
      const box = document.getElementById("dispute-form-box");
      box.style.display = box.style.display === "none" ? "block" : "none";
    });
    document.getElementById("btn-submit-dispute").addEventListener("click", async () => {
      if (!currentCreation) return;
      const out = document.getElementById("disp-submit-status");
      const res = await fetch("/api/disputes/submit", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          target_creator: currentCreation.creator,
          target_blob: currentCreation.blob,
          target_slug: currentCreation.slug,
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

    // === 1-Click Layer-2 Official Channel Verification Wizard (GitHub README, Website/Pages, DNS TXT) ===
    let latestDomainKit = null;
    let activeVerifyTab = "github";

    function selectVerifyTab(tab) {
      if (!["github", "website", "dns"].includes(tab)) tab = "github";
      activeVerifyTab = tab;
      ["github", "website", "dns"].forEach((k) => {
        const btn = document.getElementById(`vtab-${k}`);
        const panel = document.getElementById(`vpanel-${k}`);
        if (btn) btn.className = k === tab ? "btn sm" : "btn secondary sm";
        if (panel) panel.style.display = k === tab ? "block" : "none";
      });
      const hint = document.getElementById("verify-method-hint");
      const inp = document.getElementById("prof-vanity-domain");
      if (tab === "github") {
        if (hint) hint.innerHTML = "<strong>Step 1:</strong> Enter your public GitHub repo or profile (e.g. <code>github.com/yourname/yourrepo</code>) and click <strong>1. Save &amp; Generate Proof</strong>.";
        if (inp) inp.placeholder = "e.g. github.com/ricafort/LocalPeer or github.com/yourname";
      } else if (tab === "website") {
        if (hint) hint.innerHTML = "<strong>Step 1:</strong> Enter your GitHub Pages site (include <code>/RepoName</code> for project sites, e.g. <code>ricafort.github.io/LocalPeer</code>) or any website, then click <strong>1. Save &amp; Generate Proof</strong>.";
        if (inp) inp.placeholder = "e.g. ricafort.github.io/LocalPeer or yourdomain.com";
      } else {
        if (hint) hint.innerHTML = "<strong>Step 1:</strong> Enter your custom domain (e.g. <code>yourdomain.com</code>) and click <strong>1. Save &amp; Generate Proof</strong> to get your DNS TXT record.";
        if (inp) inp.placeholder = "e.g. yourdomain.com";
      }
    }

    document.querySelectorAll("#verify-method-tabs [data-vtab]").forEach((btn) => {
      btn.addEventListener("click", () => selectVerifyTab(btn.dataset.vtab));
    });
    document.getElementById("prof-vanity-domain").addEventListener("input", (e) => {
      const val = (e.target.value || "").trim().toLowerCase();
      if (val.includes("github.com/")) selectVerifyTab("github");
      else if (val.includes(".github.io")) selectVerifyTab("website");
    });

    async function loadDomainVerifyKit(domain) {
      const out = document.getElementById("domain-verify-status");
      const res = await fetch(`/api/domain-verify/kit?domain=${encodeURIComponent(domain)}`);
      if (!res.ok) {
        out.style.color = "#f59e0b";
        out.textContent = "Error: " + (await res.text());
        return null;
      }
      const kit = await res.json();
      latestDomainKit = kit;
      document.getElementById("domain-kit-box").style.display = "block";
      document.getElementById("kit-wk-url").textContent = kit.well_known_url;
      document.getElementById("kit-dns-host").value = kit.dns_txt_host;
      document.getElementById("kit-dns-val").value = kit.dns_txt_value;
      document.getElementById("kit-readme-md").value = kit.readme_badge_md;
      if (kit.is_github_repo) selectVerifyTab("github");
      else if (kit.target_kind === "project_pages" || kit.host.endsWith(".github.io")) selectVerifyTab("website");
      return kit;
    }

    document.getElementById("btn-generate-domain-kit").addEventListener("click", async () => {
      const rawDom = document.getElementById("prof-vanity-domain").value.trim();
      const out = document.getElementById("domain-verify-status");
      if (!rawDom) {
        out.style.color = "#f59e0b";
        out.textContent = "Enter your GitHub repo (github.com/user/repo), GitHub Pages (user.github.io/Repo), or domain first.";
        return;
      }
      out.style.color = "var(--muted)";
      out.textContent = "Saving verification address to your signed ChannelProfile & generating proof...";
      const profRes = await fetch("/api/profile", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          display_name: document.getElementById("prof-name").value.trim() || statusData?.display_name || "LocalPeer Creator",
          slug: document.getElementById("prof-slug").value.trim() || (statusData?.handle || "creator").replace(/^@/, "").split("#")[0],
          bio: document.getElementById("prof-bio").value.trim() || statusData?.bio || "",
          vanity_domain: rawDom,
        }),
      });
      if (!profRes.ok) {
        out.style.color = "#f59e0b";
        out.textContent = "Error: " + (await profRes.text());
        return;
      }
      const kit = await loadDomainVerifyKit(rawDom);
      if (kit) {
        document.getElementById("prof-vanity-domain").value = kit.domain;
        out.style.color = "var(--cyan)";
        out.textContent = kit.is_github_repo
          ? `Proof ready for @${kit.domain}! Paste the Markdown snippet below into your GitHub README.md, then click '2. Verify Live Now'.`
          : `Proof ready for @${kit.domain}! Follow the steps below, then click '2. Verify Live Now'.`;
        await refresh();
      }
    });

    document.getElementById("btn-check-domain-live").addEventListener("click", async () => {
      const rawDom = document.getElementById("prof-vanity-domain").value.trim();
      const out = document.getElementById("domain-verify-status");
      if (!rawDom) {
        out.style.color = "#f59e0b";
        out.textContent = "Enter your GitHub repo, GitHub Pages site, or domain first.";
        return;
      }
      out.style.color = "var(--muted)";
      out.textContent = rawDom.toLowerCase().includes("github.com/")
        ? `Checking public README.md at ${rawDom} ...`
        : `Checking live verification proof for ${rawDom} ...`;
      const res = await fetch("/api/domain-verify/check", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ domain: rawDom }),
      });
      if (res.ok) {
        const info = await res.json();
        out.style.color = info.verified ? "var(--emerald)" : "#f59e0b";
        out.textContent = info.message;
        await refresh();
      } else {
        out.style.color = "#f59e0b";
        out.textContent = "Error: " + (await res.text());
      }
    });

    document.getElementById("btn-download-wk-json").addEventListener("click", () => {
      if (!latestDomainKit) return;
      const objUrl = URL.createObjectURL(new Blob([latestDomainKit.well_known_json], { type: "application/json" }));
      const a = document.createElement("a");
      a.href = objUrl;
      a.download = "localpeer.json";
      a.click();
      setTimeout(() => URL.revokeObjectURL(objUrl), 1000);
    });
    document.getElementById("btn-copy-wk-json").addEventListener("click", (e) => {
      if (!latestDomainKit) return;
      navigator.clipboard?.writeText(latestDomainKit.well_known_json);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy JSON"), 1400);
    });
    document.getElementById("btn-copy-dns-host").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("kit-dns-host").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy Host"), 1400);
    });
    document.getElementById("btn-copy-dns-val").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("kit-dns-val").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy TXT"), 1400);
    });
    document.getElementById("btn-copy-readme-md").addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("kit-readme-md").value);
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy Markdown Snippet"), 1400);
    });

    // === Two-Way & Per-Video YouTube <-> LocalPeer Sync Panel ===
    async function loadSyncConfig() {
      const res = await fetch("/api/sync/config");
      if (!res.ok) return;
      const cfg = await res.json();
      document.getElementById("sync-direction").value = cfg.direction || "bidirectional";
      document.getElementById("sync-yt-channel").value = cfg.youtube_channel_id || "";
      document.getElementById("sync-api-base").value = cfg.upload_api_base_url || "";
      document.getElementById("sync-outbox-folder").value = cfg.outbox_folder || "";
      if (cfg.has_bearer_token) {
        document.getElementById("sync-bearer").placeholder = "BYO Bearer Token saved (leave blank to keep)";
      }
    }

    async function saveSyncConfigFromUI() {
      const res = await fetch("/api/sync/config", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          direction: document.getElementById("sync-direction").value,
          youtube_channel_id: document.getElementById("sync-yt-channel").value.trim(),
          upload_api_base_url: document.getElementById("sync-api-base").value.trim(),
          bearer_token: document.getElementById("sync-bearer").value.trim() || null,
          outbox_folder: document.getElementById("sync-outbox-folder").value.trim(),
        }),
      });
      if (!res.ok) throw new Error(await res.text());
      document.getElementById("sync-bearer").value = "";
      return await res.json();
    }

    document.getElementById("btn-sync-save").addEventListener("click", async () => {
      const out = document.getElementById("sync-status");
      try {
        const cfg = await saveSyncConfigFromUI();
        out.textContent = `Saved sync settings (direction: ${cfg.direction}).`;
      } catch (e) {
        out.textContent = "Save error: " + e.message;
      }
    });

    async function runChannelSync(dryRun) {
      const out = document.getElementById("sync-status");
      out.textContent = dryRun ? "Running safe Dry-Run sync..." : "Running YouTube ↔ LocalPeer sync...";
      try {
        await saveSyncConfigFromUI();
        const direction = document.getElementById("sync-direction").value;
        const res = await fetch("/api/sync/run", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ direction, dry_run: dryRun }),
        });
        if (!res.ok) throw new Error(await res.text());
        const data = await res.json();
        const parts = [`Direction: ${data.direction}`];
        if (data.pushed_count > 0) parts.push(`Pushed ${data.pushed_count} video(s)`);
        if (data.auto_linked > 0) parts.push(`Auto-linked ${data.auto_linked} match(es)`);
        if (data.youtube_videos?.length) parts.push(`Audited ${data.youtube_videos.length} YouTube video(s)`);
        if (data.push_errors?.length) parts.push(`Push note: ${data.push_errors[0]}`);
        if (data.pull_note) parts.push(data.pull_note);
        out.textContent = parts.join(" · ");

        const wrap = document.getElementById("sync-yt-audit-wrap");
        const tbody = document.getElementById("sync-yt-audit-rows");
        tbody.innerHTML = "";
        if (data.youtube_videos?.length) {
          wrap.style.display = "block";
          for (const v of data.youtube_videos) {
            const tr = document.createElement("tr");
            const badge = v.status === "backed_up"
              ? '<span class="badge live" style="margin-left:0">✓ Backed Up</span>'
              : v.status === "auto_linked"
                ? '<span class="badge pin" style="margin-left:0">🔗 Auto-Linked</span>'
                : '<span class="badge hide" style="margin-left:0">Missing Locally</span>';
            tr.innerHTML = `
              <td><strong>${escapeHtml(v.title)}</strong></td>
              <td class="mono">${escapeHtml(v.video_id)}</td>
              <td>${badge}</td>
              <td>${v.status === "missing_locally" ? `<button class="btn secondary sm" data-import-yt="${escapeHtml(v.video_id)}">Upload Local Copy &amp; Link</button>` : `<span class="muted">${escapeHtml(v.matched_slug || "Linked")}</span>`}</td>
            `;
            tr.querySelector("[data-import-yt]")?.addEventListener("click", () => {
              openUploadModal();
              document.getElementById("pub-yt-id").value = v.video_id;
              document.getElementById("pub-title").value = v.title;
            });
            tbody.appendChild(tr);
          }
        } else {
          wrap.style.display = "none";
        }
        await refresh();
      } catch (e) {
        out.textContent = "Sync error: " + e.message;
      }
    }

    document.getElementById("btn-sync-now").addEventListener("click", () => runChannelSync(false));
    document.getElementById("btn-sync-dryrun").addEventListener("click", () => runChannelSync(true));
    document.getElementById("btn-sync-outbox").addEventListener("click", async () => {
      const out = document.getElementById("sync-status");
      try {
        await saveSyncConfigFromUI();
        out.textContent = "Scanning Outbox folder for new local renders...";
        const res = await fetch("/api/sync/scan-outbox", { method: "POST" });
        if (!res.ok) throw new Error(await res.text());
        const info = await res.json();
        out.textContent = `Outbox scan complete: published ${info.published} of ${info.scanned_new} new file(s).`;
        await refresh();
      } catch (e) {
        out.textContent = "Outbox error: " + e.message;
      }
    });

    async function loadNetworkScaleSettings() {
      try {
        const res = await fetch("/api/network/settings");
        if (!res.ok) return;
        const cfg = await res.json();
        const modeEl = document.getElementById("net-relay-mode");
        const relayOnlyEl = document.getElementById("net-relay-only");
        const relaysEl = document.getElementById("net-custom-relays");
        const mirrorsEl = document.getElementById("net-blossom-mirrors");
        const pillEl = document.getElementById("net-active-relay-pill");
        const topicsEl = document.getElementById("net-subscribed-topics");
        if (modeEl) modeEl.value = cfg.relay_mode || "default";
        if (relayOnlyEl) relayOnlyEl.checked = !!cfg.relay_only;
        if (relaysEl) relaysEl.value = (cfg.custom_relay_urls || []).join(", ");
        if (mirrorsEl) mirrorsEl.value = (cfg.blossom_mirrors || []).join(", ");
        if (pillEl) {
          const privLabel = cfg.active_relay_only ? " · Privacy: IP Hidden" : "";
          pillEl.textContent = "Relay: " + (cfg.active_relay || "default") + privLabel;
          pillEl.className = cfg.active_relay_only ? "pill online" : "pill";
        }
        if (topicsEl) {
          const t = cfg.subscribed_topics || [];
          topicsEl.textContent = "Active #topic shards: " + (t.length ? t.map((x) => "#" + x).join(" · ") : "joined automatically when you publish tagged videos");
        }
      } catch {}
      await loadMirrorUploadConfig();
      await loadSocialAnnounceConfig();
      await loadSafetyPolicy();
      await loadDeviceSyncSubkeys();
      await loadWotSummary();
    }

    function updateMirrorModeVisibility() {
      const mode = document.getElementById("mirror-upload-mode")?.value || "s3_r2";
      const s3Row = document.getElementById("mirror-s3-creds-row");
      const blRow = document.getElementById("mirror-blossom-auth-row");
      const bucketEl = document.getElementById("mirror-bucket");
      const regionEl = document.getElementById("mirror-region");
      if (s3Row) s3Row.style.display = mode === "s3_r2" ? "flex" : "none";
      if (blRow) blRow.style.display = mode === "blossom_put" ? "flex" : "none";
      if (bucketEl) bucketEl.style.display = mode === "s3_r2" ? "block" : "none";
      if (regionEl) regionEl.style.display = mode === "s3_r2" ? "block" : "none";
    }
    document.getElementById("mirror-upload-mode")?.addEventListener("change", updateMirrorModeVisibility);

    async function loadMirrorUploadConfig() {
      try {
        const res = await fetch("/api/mirror/config");
        if (!res.ok) return;
        const cfg = await res.json();
        const en = document.getElementById("mirror-upload-enabled");
        const mode = document.getElementById("mirror-upload-mode");
        const ep = document.getElementById("mirror-endpoint-url");
        const bucket = document.getElementById("mirror-bucket");
        const region = document.getElementById("mirror-region");
        const pub = document.getElementById("mirror-public-url");
        const ak = document.getElementById("mirror-access-key");
        const sk = document.getElementById("mirror-secret-key");
        const ah = document.getElementById("mirror-auth-header");
        const pill = document.getElementById("mirror-upload-pill");
        if (en) en.checked = !!cfg.enabled;
        if (mode) mode.value = cfg.mode || "s3_r2";
        if (ep) ep.value = cfg.endpoint_url || "";
        if (bucket) bucket.value = cfg.bucket || "";
        if (region) region.value = cfg.region || "auto";
        if (pub) pub.value = cfg.public_base_url || "";
        if (ak) ak.value = cfg.access_key_id || "";
        if (sk) {
          sk.value = "";
          sk.placeholder = cfg.has_secret_key ? "Secret saved (leave blank to keep existing)" : "Secret Access Key (stored locally in vault, never shared)";
        }
        if (ah) {
          ah.value = "";
          ah.placeholder = cfg.has_auth_header ? "Authorization saved (leave blank to keep)" : "Optional Authorization header (e.g. Bearer ...)";
        }
        if (pill) {
          pill.textContent = cfg.enabled ? "Auto-Mirror: Active" : "Auto-Mirror: Off";
          pill.className = cfg.enabled ? "pill online" : "pill";
        }
        updateMirrorModeVisibility();
      } catch {}
    }

    document.getElementById("btn-save-mirror-config")?.addEventListener("click", async () => {
      const out = document.getElementById("mirror-upload-status");
      const payload = {
        enabled: !!document.getElementById("mirror-upload-enabled")?.checked,
        mode: document.getElementById("mirror-upload-mode")?.value || "s3_r2",
        endpoint_url: (document.getElementById("mirror-endpoint-url")?.value || "").trim(),
        bucket: (document.getElementById("mirror-bucket")?.value || "").trim(),
        region: (document.getElementById("mirror-region")?.value || "auto").trim(),
        public_base_url: (document.getElementById("mirror-public-url")?.value || "").trim(),
        access_key_id: (document.getElementById("mirror-access-key")?.value || "").trim(),
        secret_access_key: (document.getElementById("mirror-secret-key")?.value || "").trim(),
        auth_header: (document.getElementById("mirror-auth-header")?.value || "").trim(),
      };
      out.textContent = "Saving auto-mirror configuration...";
      try {
        const res = await fetch("/api/mirror/config", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(payload),
        });
        if (!res.ok) throw new Error(await res.text());
        const info = await res.json();
        out.textContent = info.enabled
          ? "Saved! New public uploads will automatically mirror to your bucket, and your public mirror URL is now advertised to viewers."
          : "Saved! Auto-mirroring on publish is paused.";
        await loadNetworkScaleSettings();
      } catch (e) {
        out.textContent = "Save failed: " + e.message;
      }
    });

    document.getElementById("btn-sync-mirror-all")?.addEventListener("click", async () => {
      const out = document.getElementById("mirror-upload-status");
      out.textContent = "Syncing all public videos, thumbnails, and captions to your mirror...";
      try {
        const res = await fetch("/api/mirror/sync-all", { method: "POST" });
        if (!res.ok) throw new Error(await res.text());
        const rep = await res.json();
        const errSuffix = rep.failed > 0 ? ` (${rep.failed} failed: ${(rep.errors || []).slice(0, 2).join("; ")})` : "";
        out.textContent = `Mirror sync finished: ${rep.uploaded} uploaded (${fmtBytes(rep.bytes_uploaded)}), ${rep.skipped} already mirrored${errSuffix}.`;
      } catch (e) {
        out.textContent = "Sync failed: " + e.message;
      }
    });

    // === v0.5.1 In-Place Video File Replacement (keeps URL, comments, likes & sponsors intact) ===
    let replaceMediaTarget = null;
    function startReplaceMedia(creation) {
      replaceMediaTarget = creation;
      const picker = document.getElementById("replace-media-picker");
      if (!picker) return;
      picker.value = "";
      picker.click();
    }

    document.getElementById("replace-media-picker")?.addEventListener("change", async (e) => {
      const file = e.target.files?.[0];
      if (!file || !replaceMediaTarget) return;
      const target = replaceMediaTarget;
      replaceMediaTarget = null;
      const statusEl = document.getElementById("catalog-action-status");
      if (statusEl) {
        statusEl.style.color = "var(--cyan)";
        statusEl.textContent = `Staging replacement file "${file.name}" for "${target.title}"...`;
      }
      try {
        const up = await uploadBinaryWithProgress(
          `/api/upload-file?filename=${encodeURIComponent(file.name)}`,
          file,
          (loaded, total) => {
            if (statusEl) {
              statusEl.textContent = `Uploading replacement for "${target.title}": ${Math.round((loaded / total) * 100)}% (${fmtBytes(loaded)} / ${fmtBytes(total)})...`;
            }
          }
        );
        if (statusEl) statusEl.textContent = `Hashing with BLAKE3 & re-signing "${target.title}" in-place (preserving comments, likes & URL)...`;
        const res = await fetch("/api/creations/replace-media", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ slug: target.slug, file_path: up.path }),
        });
        if (!res.ok) throw new Error(await res.text());
        const rep = await res.json();
        const mirrorNote = rep.mirror_uploaded > 0 ? ` · Mirrored ${rep.mirror_uploaded} blob(s) to R2/Blossom` : "";
        if (statusEl) {
          statusEl.style.color = "var(--emerald)";
          statusEl.textContent = `Replaced "${target.title}" in-place! New BLAKE3: ${rep.blob.slice(0, 16)}… (${fmtBytes(rep.byte_len)})${mirrorNote}. URL, comments, likes & sponsors kept intact.`;
        }
        await refresh();
      } catch (err) {
        if (statusEl) {
          statusEl.style.color = "#f59e0b";
          statusEl.textContent = "In-place replace failed: " + err.message;
        }
      }
    });

    // === v0.5.1 Outbound Social Announcer & v0.7.4 Zero-Install Web Links ===
    // Keep loaded Mastodon metadata in memory so saving just the Zero-Install Web URL
    // never blanks out the creator's saved instance URL, visibility, or auto-announce flag.
    let loadedSocialAnnounceCfg = {
      mastodon_instance_url: "",
      visibility: "public",
      public_base_url: "",
      auto_announce_on_publish: false,
      has_mastodon_token: false,
    };

    function syncPublicBaseUrlUi(rawUrl) {
      const clean = (rawUrl || "").trim();
      const zeroEl = document.getElementById("zero-install-base-url");
      const baseEl = document.getElementById("social-public-base-url");
      const exportEl = document.getElementById("static-export-base-url");
      const zeroPill = document.getElementById("zero-install-web-pill");
      if (zeroEl) zeroEl.value = clean;
      if (baseEl) baseEl.value = clean;
      if (exportEl && clean) exportEl.value = clean;
      if (zeroPill) {
        if (clean) {
          zeroPill.textContent = "Share Links: Zero-Install Web ✓";
          zeroPill.className = "pill online";
        } else {
          zeroPill.textContent = "Share Links: P2P Launcher Only";
          zeroPill.className = "pill";
        }
      }
    }

    async function loadSocialAnnounceConfig() {
      try {
        const res = await fetch("/api/social-announce/config");
        if (!res.ok) return;
        const cfg = await res.json();
        loadedSocialAnnounceCfg = {
          mastodon_instance_url: cfg.mastodon_instance_url || "",
          visibility: cfg.visibility || "public",
          public_base_url: cfg.public_base_url || "",
          auto_announce_on_publish: !!cfg.auto_announce_on_publish,
          has_mastodon_token: !!cfg.has_mastodon_token,
        };
        const instEl = document.getElementById("social-mastodon-url");
        const visEl = document.getElementById("social-visibility");
        const tokEl = document.getElementById("social-mastodon-token");
        const pill = document.getElementById("social-announce-pill");
        if (instEl) instEl.value = loadedSocialAnnounceCfg.mastodon_instance_url;
        if (visEl) visEl.value = loadedSocialAnnounceCfg.visibility;
        syncPublicBaseUrlUi(loadedSocialAnnounceCfg.public_base_url);
        if (tokEl) {
          tokEl.value = "";
          tokEl.placeholder = loadedSocialAnnounceCfg.has_mastodon_token
            ? "Token saved in local vault (leave blank to keep existing)"
            : "Personal Access Token (write:statuses · stored locally)";
        }
        if (pill) {
          const ready = !!(loadedSocialAnnounceCfg.mastodon_instance_url && loadedSocialAnnounceCfg.has_mastodon_token);
          pill.textContent = ready ? "Mastodon: Ready" : "Mastodon: Not Configured";
          pill.className = ready ? "pill online" : "pill";
        }
      } catch {}
    }

    async function saveZeroInstallWebUrl(nextUrl) {
      const out = document.getElementById("zero-install-status");
      if (out) {
        out.style.color = "var(--muted)";
        out.textContent = nextUrl ? "Saving default zero-install web link..." : "Clearing default web link...";
      }
      try {
        // Send loaded Mastodon fields with empty token + `clear_token: false` so saving
        // the web URL never touches or wipes an existing Mastodon access token.
        const res = await fetch("/api/social-announce/config", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            mastodon_instance_url: loadedSocialAnnounceCfg.mastodon_instance_url || "",
            mastodon_access_token: "",
            clear_token: false,
            visibility: loadedSocialAnnounceCfg.visibility || "public",
            public_base_url: nextUrl,
            auto_announce_on_publish: !!loadedSocialAnnounceCfg.auto_announce_on_publish,
          }),
        });
        if (!res.ok) throw new Error(await res.text());
        await loadSocialAnnounceConfig();
        await refresh();
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = nextUrl
            ? "Saved! Copy Share Link on your public videos now defaults to your instant web watch URL."
            : "Cleared. Copy Share Link now defaults to the P2P launcher link (#watch/...).";
        }
      } catch (e) {
        if (out) {
          out.style.color = "#f59e0b";
          out.textContent = "Save failed: " + e.message;
        }
      }
    }

    document.getElementById("btn-save-zero-install-url")?.addEventListener("click", async () => {
      const val = (document.getElementById("zero-install-base-url")?.value || "").trim();
      await saveZeroInstallWebUrl(val);
    });
    document.getElementById("btn-clear-zero-install-url")?.addEventListener("click", async () => {
      await saveZeroInstallWebUrl("");
    });

    document.getElementById("btn-save-social-announce")?.addEventListener("click", async () => {
      const out = document.getElementById("social-announce-status");
      if (out) out.textContent = "Saving social announcer settings...";
      try {
        const res = await fetch("/api/social-announce/config", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            mastodon_instance_url: (document.getElementById("social-mastodon-url")?.value || "").trim(),
            mastodon_access_token: (document.getElementById("social-mastodon-token")?.value || "").trim(),
            clear_token: false,
            visibility: document.getElementById("social-visibility")?.value || "public",
            public_base_url: (document.getElementById("social-public-base-url")?.value || "").trim(),
            auto_announce_on_publish: !!loadedSocialAnnounceCfg.auto_announce_on_publish,
          }),
        });
        if (!res.ok) throw new Error(await res.text());
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = "Saved! Use Studio → Content → Promote on any video to post live or share to Bluesky/Mastodon/X.";
        }
        await loadSocialAnnounceConfig();
        await refresh();
      } catch (e) {
        if (out) {
          out.style.color = "#f59e0b";
          out.textContent = "Save failed: " + e.message;
        }
      }
    });

    function syncPromoteIntentLinks() {
      const msg = document.getElementById("promote-message")?.value || "";
      const enc = encodeURIComponent(msg);
      const bsky = document.getElementById("promote-bsky-link");
      const masto = document.getElementById("promote-masto-intent");
      const x = document.getElementById("promote-x-link");
      if (bsky) bsky.href = `https://bsky.app/intent/compose?text=${enc}`;
      if (masto) masto.href = `https://mastodonshare.com/?text=${enc}`;
      if (x) x.href = `https://x.com/intent/tweet?text=${enc}`;
    }
    document.getElementById("promote-message")?.addEventListener("input", syncPromoteIntentLinks);
    document.getElementById("btn-close-promote")?.addEventListener("click", () => {
      const card = document.getElementById("promote-creation-card");
      if (card) card.style.display = "none";
    });

    async function openPromoteCreation(creation) {
      const card = document.getElementById("promote-creation-card");
      const statusEl = document.getElementById("promote-status");
      if (!card) return;
      document.getElementById("promote-slug").value = creation.slug;
      document.getElementById("promote-title").textContent = creation.title;
      card.style.display = "block";
      if (statusEl) {
        statusEl.style.color = "var(--muted)";
        statusEl.textContent = "Preparing Bluesky, Mastodon & X share links...";
      }
      try {
        const res = await fetch("/api/social-announce/post", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ slug: creation.slug, post_to_mastodon: false }),
        });
        if (!res.ok) throw new Error(await res.text());
        const data = await res.json();
        document.getElementById("promote-message").value = data.intents.text;
        syncPromoteIntentLinks();
        if (statusEl) {
          statusEl.textContent = `Watch URL: ${data.watch_url} — click any platform to compose or Post Live to My Mastodon.`;
        }
        card.scrollIntoView({ behavior: "smooth", block: "nearest" });
      } catch (e) {
        if (statusEl) {
          statusEl.style.color = "#f59e0b";
          statusEl.textContent = "Failed to build share links: " + e.message;
        }
      }
    }

    document.getElementById("btn-post-mastodon-live")?.addEventListener("click", async () => {
      const slug = document.getElementById("promote-slug")?.value;
      const customMessage = (document.getElementById("promote-message")?.value || "").trim();
      const statusEl = document.getElementById("promote-status");
      if (!slug) return;
      if (statusEl) {
        statusEl.style.color = "var(--cyan)";
        statusEl.textContent = "Posting announcement to your configured Mastodon / Fediverse account...";
      }
      try {
        const res = await fetch("/api/social-announce/post", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            slug,
            post_to_mastodon: true,
            custom_message: customMessage || null,
          }),
        });
        if (!res.ok) throw new Error(await res.text());
        const data = await res.json();
        const url = data.mastodon_receipt?.status_url || "";
        if (statusEl) {
          statusEl.style.color = "var(--emerald)";
          statusEl.innerHTML = url
            ? `Posted live to Mastodon! <a href="${safeHref(url)}" target="_blank" rel="noopener noreferrer">${escapeHtml(url)}</a>`
            : "Posted live to Mastodon!";
        }
      } catch (e) {
        if (statusEl) {
          statusEl.style.color = "#f59e0b";
          statusEl.textContent = "Mastodon post failed (configure your instance & token in Studio → 6. Customization): " + e.message;
        }
      }
    });

    // === v0.5.2 Zero-Server Safety Suite (Family PIN Mode, Safe Mode, Labelers & Local Mute/Refusal) ===
    function applyFamilyModeChrome(cfg) {
      const pill = document.getElementById("family-mode-pill");
      const searchShell = document.querySelector(".search-shell");
      const active = !!cfg?.family_mode_enabled;
      if (pill) pill.style.display = active ? "inline-flex" : "none";
      if (searchShell) {
        searchShell.style.display = (active && cfg.family_disable_global_search) ? "none" : "flex";
      }
    }

    async function loadSafetyPolicy() {
      try {
        const res = await fetch("/api/safety/policy");
        if (!res.ok) return;
        const cfg = await res.json();
        const safeEl = document.getElementById("safety-safe-mode");
        const wotEl = document.getElementById("safety-wot-ranking");
        const privEl = document.getElementById("safety-watch-privately");
        const allowEl = document.getElementById("family-allowlist-input");
        const enableBtn = document.getElementById("btn-family-enable");
        const disableBtn = document.getElementById("btn-family-disable");
        const modePill = document.getElementById("safety-mode-pill");
        const sumEl = document.getElementById("safety-labelers-summary");
        if (safeEl) safeEl.checked = !!cfg.safe_mode_default;
        if (wotEl) wotEl.checked = !!cfg.wot_ranking_enabled;
        if (privEl) privEl.checked = !!cfg.watch_privately;
        if (allowEl) allowEl.value = (cfg.family_allowlist || []).join(", ");
        if (enableBtn) enableBtn.style.display = cfg.family_mode_enabled ? "none" : "inline-block";
        if (disableBtn) disableBtn.style.display = cfg.family_mode_enabled ? "inline-block" : "none";
        if (modePill) {
          modePill.textContent = cfg.family_mode_enabled
            ? "🔒 Family PIN Mode: Locked"
            : (cfg.safe_mode_default ? "Safe Mode: On" : "Safe Mode: Off");
          modePill.className = (cfg.family_mode_enabled || cfg.safe_mode_default) ? "pill online" : "pill";
        }
        if (sumEl) {
          const labs = cfg.subscribed_labelers || [];
          const labNames = labs.length ? ` (${labs.map((l) => l.list_name).join(", ")})` : "";
          sumEl.textContent = `Subscribed labelers: ${labs.length}${labNames} · Muted channels: ${(cfg.muted_channels || []).length} · Refused hashes: ${(cfg.refused_blobs || []).length}`;
        }
        applyFamilyModeChrome(cfg);
      } catch {}
    }

    document.getElementById("btn-save-safety-prefs")?.addEventListener("click", async () => {
      const out = document.getElementById("safety-action-status");
      try {
        const res = await fetch("/api/safety/policy", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            safe_mode_default: !!document.getElementById("safety-safe-mode")?.checked,
            wot_ranking_enabled: !!document.getElementById("safety-wot-ranking")?.checked,
            watch_privately: !!document.getElementById("safety-watch-privately")?.checked,
          }),
        });
        if (!res.ok) throw new Error(await res.text());
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = "Saved local safety preferences!";
        }
        await loadSafetyPolicy();
        await refreshDiscover(false);
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Save failed: " + e.message; }
      }
    });

    document.getElementById("btn-family-enable")?.addEventListener("click", async () => {
      const out = document.getElementById("safety-action-status");
      const pin = (document.getElementById("family-pin-input")?.value || "").trim();
      const allowlist = (document.getElementById("family-allowlist-input")?.value || "")
        .split(",").map((s) => s.trim()).filter(Boolean);
      try {
        const res = await fetch("/api/safety/family-mode", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ enable: true, pin, allowlist, hide_comments: true, disable_global_search: true }),
        });
        if (!res.ok) throw new Error(await res.text());
        document.getElementById("family-pin-input").value = "";
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = "Family PIN Mode locked! Only allowlisted channels are visible and comments/global search are hidden.";
        }
        await loadSafetyPolicy();
        await refreshDiscover(false);
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Lock failed: " + e.message; }
      }
    });

    async function unlockFamilyModeWithPin(pin) {
      const res = await fetch("/api/safety/family-mode", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ enable: false, pin }),
      });
      if (!res.ok) throw new Error(await res.text());
      await loadSafetyPolicy();
      await refreshDiscover(false);
    }

    document.getElementById("btn-family-disable")?.addEventListener("click", async () => {
      const out = document.getElementById("safety-action-status");
      const pin = (document.getElementById("family-pin-input")?.value || "").trim();
      try {
        await unlockFamilyModeWithPin(pin);
        document.getElementById("family-pin-input").value = "";
        if (out) { out.style.color = "var(--emerald)"; out.textContent = "Family PIN Mode unlocked."; }
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Unlock failed: " + e.message; }
      }
    });

    document.getElementById("family-mode-pill")?.addEventListener("click", async () => {
      const pin = prompt("Enter your Family Mode PIN to unlock:");
      if (!pin) return;
      try {
        await unlockFamilyModeWithPin(pin);
      } catch (e) {
        alert("Could not unlock Family Mode: " + e.message);
      }
    });

    document.getElementById("btn-import-labeler")?.addEventListener("click", async () => {
      const out = document.getElementById("safety-action-status");
      const raw = (document.getElementById("safety-labeler-json")?.value || "").trim();
      if (!raw) return;
      try {
        const res = await fetch("/api/safety/labelers/import", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ envelope_json: raw }),
        });
        if (!res.ok) throw new Error(await res.text());
        document.getElementById("safety-labeler-json").value = "";
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = "Ed25519 signature verified! Subscribed to community Safety Labeler locally.";
        }
        await loadSafetyPolicy();
        await refreshDiscover(false);
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Import failed: " + e.message; }
      }
    });

    document.getElementById("btn-refuse-blob-hash")?.addEventListener("click", async () => {
      const out = document.getElementById("safety-action-status");
      const hash = (document.getElementById("safety-refuse-hash-input")?.value || "").trim();
      if (!hash) return;
      try {
        const res = await fetch("/api/safety/refuse-blob", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ blob_hash: hash, refused: true }),
        });
        if (!res.ok) throw new Error(await res.text());
        document.getElementById("safety-refuse-hash-input").value = "";
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = "Hash added to local BLAKE3 refusal list (blocked from playback & co-seeding).";
        }
        await loadSafetyPolicy();
        await refreshDiscover(false);
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Refuse failed: " + e.message; }
      }
    });

    document.getElementById("btn-watch-mute")?.addEventListener("click", async (e) => {
      if (!currentCreation) return;
      if (!confirm(`Mute ${currentCreation.creator_handle} locally on your device? (You can unmute anytime; this never bans anyone globally.)`)) return;
      const res = await fetch("/api/safety/mute-channel", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ channel_id: currentCreation.creator, muted: true }),
      });
      if (res.ok) {
        e.currentTarget.textContent = "Muted Locally";
        await loadSafetyPolicy();
        setMode(false);
        switchTab("discover");
        await refreshDiscover(false);
      }
    });

    // === Zero-Custody "Block, Purge Disk & Report Illegal Content" Flow (VULN-5 + VULN-8) ===
    const reportIllegalModal = document.getElementById("report-illegal-modal");
    function closeReportIllegalModal() {
      reportIllegalModal?.classList.remove("open");
    }
    document.getElementById("btn-close-report-modal")?.addEventListener("click", closeReportIllegalModal);
    document.getElementById("btn-watch-report-illegal")?.addEventListener("click", () => {
      if (!currentCreation || !reportIllegalModal) return;
      // Pause playback immediately so no further byte ranges are requested while reviewing.
      video.pause();
      document.getElementById("report-target-summary").textContent =
        `ChannelId: ${currentCreation.creator} · BLAKE3: ${currentCreation.blob} · Slug: ${currentCreation.slug}`;
      document.getElementById("report-illegal-reason").value = "";
      document.getElementById("report-purge-status").textContent = "";
      document.getElementById("report-evidence-box").style.display = "none";
      const confirmBtn = document.getElementById("btn-confirm-block-purge");
      if (confirmBtn) {
        confirmBtn.disabled = false;
        confirmBtn.textContent = "Block & Purge From My Disk Now";
      }
      reportIllegalModal.classList.add("open");
    });

    document.getElementById("btn-confirm-block-purge")?.addEventListener("click", async (e) => {
      if (!currentCreation) return;
      const btn = e.currentTarget;
      const statusEl = document.getElementById("report-purge-status");
      const reason = document.getElementById("report-illegal-reason").value.trim();
      btn.disabled = true;
      btn.textContent = "Blocking & Purging Disk...";
      statusEl.textContent = "Stopping stream & erasing local FsStore chunks...";
      video.pause();
      video.removeAttribute("src");
      video.load();

      try {
        const res = await fetch("/api/safety/block-and-report", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            blob_hash: currentCreation.blob,
            channel_id: currentCreation.creator,
            slug: currentCreation.slug,
            provenance_phash: currentCreation.provenance_phash || null,
            frame_phashes: currentCreation.frame_phashes || [],
            reason,
          }),
        });
        if (!res.ok) {
          throw new Error(await res.text());
        }
        const data = await res.json();
        const receiptJson = JSON.stringify(data.receipt, null, 2);
        lastOpaquePackJson = data.signed_opaque_pack ? JSON.stringify(data.signed_opaque_pack, null, 2) : "";
        document.getElementById("report-receipt-json").value = receiptJson;
        const hotlinesContainer = document.getElementById("report-hotline-links");
        hotlinesContainer.innerHTML = "";
        for (const h of data.receipt?.official_hotlines || []) {
          const a = document.createElement("a");
          a.className = "btn secondary sm";
          a.href = safeHref(h.url);
          a.target = "_blank";
          a.rel = "noopener noreferrer";
          a.textContent = `${h.jurisdiction}: ${h.agency} ↗`;
          a.title = h.scope || "";
          hotlinesContainer.appendChild(a);
        }
        document.getElementById("report-evidence-box").style.display = "block";
        statusEl.textContent = data.local_disk_purged
          ? "Confirmed: zero bytes of this blob remain in your local vault."
          : "Blocked locally & unpinned for GC sweep.";
        btn.textContent = "Blocked & Purged ✓";
        await loadSafetyPolicy();
        await refreshDiscover(false);
      } catch (err) {
        statusEl.textContent = "Error: " + err.message;
        btn.disabled = false;
        btn.textContent = "Block & Purge From My Disk Now";
      }
    });

    document.getElementById("btn-copy-report-receipt")?.addEventListener("click", (e) => {
      const txt = document.getElementById("report-receipt-json")?.value || "";
      if (!txt) return;
      navigator.clipboard?.writeText(txt);
      const b = e.currentTarget;
      b.textContent = "Copied Receipt ✓";
      setTimeout(() => { b.textContent = "Copy Forensic Receipt JSON"; }, 1800);
    });

    document.getElementById("btn-copy-opaque-pack")?.addEventListener("click", (e) => {
      if (!lastOpaquePackJson) return;
      navigator.clipboard?.writeText(lastOpaquePackJson);
      const b = e.currentTarget;
      b.textContent = "Copied Opaque Pack ✓";
      setTimeout(() => { b.textContent = "Copy Opaque BadBits Pack"; }, 1800);
    });

    // === v0.5.2 Zero-Server Encrypted Multi-Device Sync (.lpsync, 60s Pairing & Revocable Sub-Keys) ===
    async function loadDeviceSyncSubkeys() {
      try {
        const res = await fetch("/api/device-sync/devices");
        if (!res.ok) return;
        const data = await res.json();
        const devices = data.devices || [];
        const activeCount = devices.filter((d) => d.active).length;
        const pill = document.getElementById("device-sync-count-pill");
        if (pill) {
          pill.textContent = `Paired Sub-Keys: ${activeCount}`;
          pill.className = activeCount > 0 ? "pill online" : "pill";
        }
        const tbody = document.getElementById("device-subkeys-rows");
        if (!tbody) return;
        tbody.innerHTML = "";
        if (!devices.length) {
          tbody.innerHTML = `<tr><td colspan="4" class="muted">No secondary device sub-keys authorized yet.</td></tr>`;
          return;
        }
        for (const d of devices) {
          const tr = document.createElement("tr");
          const statusBadge = d.revoked
            ? '<span class="badge hide" style="margin-left:0">Revoked</span>'
            : d.active
              ? '<span class="badge live" style="margin-left:0">Active</span>'
              : '<span class="pill">Expired</span>';
          tr.innerHTML = `
            <td><strong>${escapeHtml(d.device_name)}</strong><div class="muted mono" style="font-size:11px">${escapeHtml(d.device_key.slice(0, 18))}…</div></td>
            <td><span class="pill">${escapeHtml(d.role)}</span></td>
            <td>${statusBadge}</td>
            <td>${d.revoked ? '<span class="muted">—</span>' : `<button class="btn danger sm" data-revoke-key="${escapeHtml(d.device_key)}">Revoke</button>`}</td>
          `;
          tr.querySelector("[data-revoke-key]")?.addEventListener("click", async () => {
            const out = document.getElementById("device-sync-status");
            const r = await fetch("/api/device-sync/devices/revoke", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ device_key: d.device_key }),
            });
            if (r.ok) {
              if (out) { out.style.color = "var(--emerald)"; out.textContent = `Revoked "${d.device_name}" permanently (root LP1 key unaffected).`; }
              await loadDeviceSyncSubkeys();
            }
          });
          tbody.appendChild(tr);
        }
      } catch {}
    }

    document.getElementById("btn-lpsync-export")?.addEventListener("click", async () => {
      const out = document.getElementById("device-sync-status");
      const passphrase = (document.getElementById("lpsync-passphrase")?.value || "").trim();
      try {
        const res = await fetch("/api/device-sync/export", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ passphrase }),
        });
        if (!res.ok) throw new Error(await res.text());
        const bundle = await res.json();
        const blob = new Blob([JSON.stringify(bundle, null, 2)], { type: "application/json" });
        const a = document.createElement("a");
        a.href = URL.createObjectURL(blob);
        a.download = `localpeer-library-${bundle.created_at}.lpsync`;
        a.click();
        URL.revokeObjectURL(a.href);
        if (out) { out.style.color = "var(--emerald)"; out.textContent = "Downloaded XChaCha20-Poly1305 encrypted .lpsync library bundle!"; }
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Export failed: " + e.message; }
      }
    });

    document.getElementById("btn-lpsync-import")?.addEventListener("click", async () => {
      const out = document.getElementById("device-sync-status");
      const passphrase = (document.getElementById("lpsync-passphrase")?.value || "").trim();
      const file = document.getElementById("lpsync-file-picker")?.files?.[0];
      if (!file) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Select a .lpsync file first."; }
        return;
      }
      try {
        const bundle_json = await file.text();
        const res = await fetch("/api/device-sync/import", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ passphrase, bundle_json }),
        });
        if (!res.ok) throw new Error(await res.text());
        const rep = await res.json();
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = `Merged .lpsync: ${rep.subscriptions_merged} sub(s), ${rep.playlists_merged} playlist(s), ${rep.watch_later_merged} watch-later, ${rep.membership_passes_merged} pass(es), ${rep.device_grants_merged} device grant(s).`;
        }
        await Promise.all([refresh(), loadSafetyPolicy(), loadDeviceSyncSubkeys()]);
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Import failed: " + e.message; }
      }
    });

    document.getElementById("btn-pair-create")?.addEventListener("click", async () => {
      const out = document.getElementById("device-sync-status");
      const device_name = (document.getElementById("pair-device-name")?.value || "").trim();
      try {
        const res = await fetch("/api/device-sync/pair/create", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ device_name, role: "viewer_sync" }),
        });
        if (!res.ok) throw new Error(await res.text());
        const offer = await res.json();
        const sas = document.getElementById("pair-sas-badge");
        const row = document.getElementById("pair-offer-row");
        const box = document.getElementById("pair-code-out");
        if (sas) { sas.textContent = `SAS: ${offer.sas_code} (60s)`; sas.style.display = "inline-flex"; }
        if (box) box.value = offer.pairing_code;
        if (row) row.style.display = "flex";
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = `60-second P2P pairing code ready! Confirm visual code ${offer.sas_code} on your second device.`;
        }
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Pairing offer failed: " + e.message; }
      }
    });

    document.getElementById("btn-copy-pair-code")?.addEventListener("click", (e) => {
      navigator.clipboard?.writeText(document.getElementById("pair-code-out")?.value || "");
      e.target.textContent = "Copied!";
      setTimeout(() => (e.target.textContent = "Copy Code"), 1400);
    });

    document.getElementById("btn-pair-redeem")?.addEventListener("click", async () => {
      const out = document.getElementById("device-sync-status");
      const pairing_code = (document.getElementById("pair-code-in")?.value || "").trim();
      const expected_sas = (document.getElementById("pair-sas-in")?.value || "").trim();
      if (!pairing_code) return;
      if (out) { out.style.color = "var(--cyan)"; out.textContent = "Connecting to your other device over iroh 1.5 P2P..."; }
      try {
        const res = await fetch("/api/device-sync/pair/redeem", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ pairing_code, expected_sas: expected_sas || null }),
        });
        if (!res.ok) throw new Error(await res.text());
        const rep = await res.json();
        document.getElementById("pair-code-in").value = "";
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = `Paired over P2P (verified SAS ${rep.sas_code})! Merged ${rep.import_report.subscriptions_merged} sub(s), ${rep.import_report.playlists_merged} playlist(s), ${rep.import_report.membership_passes_merged} pass(es).`;
        }
        await Promise.all([refresh(), loadSafetyPolicy(), loadDeviceSyncSubkeys()]);
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "P2P pairing failed: " + e.message; }
      }
    });

    document.getElementById("btn-authorize-subkey")?.addEventListener("click", async () => {
      const out = document.getElementById("device-sync-status");
      const device_key = (document.getElementById("subkey-device-hex")?.value || "").trim();
      const device_name = (document.getElementById("subkey-device-name")?.value || "").trim();
      const role = document.getElementById("subkey-role")?.value || "viewer_sync";
      try {
        const res = await fetch("/api/device-sync/devices/authorize", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ device_key, device_name, role, valid_days: 365 }),
        });
        if (!res.ok) throw new Error(await res.text());
        document.getElementById("subkey-device-hex").value = "";
        document.getElementById("subkey-device-name").value = "";
        if (out) { out.style.color = "var(--emerald)"; out.textContent = "Authorized secondary device sub-key!"; }
        await loadDeviceSyncSubkeys();
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Authorize failed: " + e.message; }
      }
    });

    // === v0.6.0 Web-of-Trust Curated Links & Offline tantivy Knowledge Packs ===
    async function loadWotSummary() {
      try {
        const res = await fetch("/api/wot/search?q=&limit=1");
        if (!res.ok) return;
        const data = await res.json();
        const pill = document.getElementById("wot-packs-pill");
        if (pill) {
          pill.textContent = `${data.pack_count || 0} Pack(s) · ${data.link_count || 0} Link(s)`;
          pill.className = (data.pack_count > 0 || data.link_count > 0) ? "pill online" : "pill";
        }
      } catch {}
    }

    async function renderWotKnowledgeSearch(q) {
      const box = document.getElementById("wot-knowledge-results");
      if (!box) return;
      const trimmed = (q || "").trim();
      if (!trimmed) {
        box.style.display = "none";
        box.innerHTML = "";
        return;
      }
      try {
        const res = await fetch(`/api/wot/search?q=${encodeURIComponent(trimmed)}&limit=6`);
        if (!res.ok) return;
        const data = await res.json();
        const links = data.links || [];
        const hits = data.knowledge_hits || [];
        if (!links.length && !hits.length) {
          box.style.display = "none";
          box.innerHTML = "";
          return;
        }
        let html = `<div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:8px">
          <strong style="font-size:13.5px">Web-of-Trust Curated Links &amp; Offline Knowledge Packs</strong>
          <span class="pill online" style="font-size:11px">${data.query_ms} ms local · 0 web scraping</span>
        </div>`;
        if (links.length) {
          html += `<div style="margin-bottom:8px"><div class="muted" style="font-size:11.5px;margin-bottom:4px">CURATED LINKS (WEB-OF-TRUST)</div>`;
          for (const l of links) {
            html += `<div style="padding:7px 10px;border-radius:8px;background:var(--surface-2);border:1px solid var(--border);margin-bottom:6px">
              <div style="display:flex;justify-content:space-between;gap:8px;flex-wrap:wrap">
                <a href="${safeHref(l.url)}" target="_blank" rel="noopener noreferrer" style="font-weight:700;color:var(--cyan);text-decoration:none">${escapeHtml(l.title)} ↗</a>
                <span class="pill" style="font-size:11px">${escapeHtml(l.trust_tier)}${l.endorser_count > 1 ? ` · ${l.endorser_count} curators` : ""}</span>
              </div>
              ${l.snippet ? `<div class="muted" style="font-size:12px;margin-top:3px">${escapeHtml(l.snippet)}</div>` : ""}
              <div class="muted mono" style="font-size:11px;margin-top:2px">${escapeHtml(l.url)}</div>
            </div>`;
          }
          html += `</div>`;
        }
        if (hits.length) {
          html += `<div><div class="muted" style="font-size:11.5px;margin-bottom:4px">OFFLINE KNOWLEDGE PACKS (TANTIVY SHARDS)</div>`;
          for (const h of hits) {
            const href = /^https?:\/\//i.test(h.url) ? `<a href="${safeHref(h.url)}" target="_blank" rel="noopener noreferrer" style="font-weight:700;color:var(--emerald);text-decoration:none">${escapeHtml(h.title)} ↗</a>` : `<strong style="color:var(--emerald)">${escapeHtml(h.title)}</strong>`;
            html += `<div style="padding:7px 10px;border-radius:8px;background:var(--surface-2);border:1px solid var(--border);margin-bottom:6px">
              <div style="display:flex;justify-content:space-between;gap:8px;flex-wrap:wrap">${href}<span class="pill" style="font-size:11px">${escapeHtml(h.pack_title)}</span></div>
              ${h.snippet ? `<div class="muted" style="font-size:12px;margin-top:3px">${escapeHtml(h.snippet)}</div>` : ""}
              <div class="muted mono" style="font-size:11px;margin-top:2px">${escapeHtml(h.url)}</div>
            </div>`;
          }
          html += `</div>`;
        }
        box.innerHTML = html;
        box.style.display = "block";
      } catch {}
    }

    document.getElementById("btn-wot-endorse")?.addEventListener("click", async () => {
      const out = document.getElementById("wot-action-status");
      const pre = document.getElementById("wot-signed-output");
      const url = (document.getElementById("wot-link-url")?.value || "").trim();
      const title = (document.getElementById("wot-link-title")?.value || "").trim();
      const snippet = (document.getElementById("wot-link-snippet")?.value || "").trim();
      const tags = (document.getElementById("wot-link-tags")?.value || "").split(",").map((s) => s.trim()).filter(Boolean);
      try {
        const res = await fetch("/api/wot/links/endorse", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ url, title, snippet, tags }),
        });
        if (!res.ok) throw new Error(await res.text());
        const env = await res.json();
        document.getElementById("wot-link-url").value = "";
        document.getElementById("wot-link-title").value = "";
        document.getElementById("wot-link-snippet").value = "";
        if (out) { out.style.color = "var(--emerald)"; out.textContent = `Endorsed "${env.payload.title}"! Now searchable in the top Search bar.`; }
        if (pre) { pre.style.display = "block"; pre.textContent = JSON.stringify(env, null, 2); }
        await loadWotSummary();
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Endorse failed: " + e.message; }
      }
    });

    document.getElementById("btn-pack-build")?.addEventListener("click", async () => {
      const out = document.getElementById("wot-action-status");
      const pre = document.getElementById("wot-signed-output");
      if (out) { out.style.color = "var(--cyan)"; out.textContent = "Compiling offline tantivy Knowledge Pack & seeding via iroh-blobs..."; }
      try {
        const res = await fetch("/api/wot/packs/build", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            source_path: (document.getElementById("pack-source-path")?.value || "").trim(),
            pack_slug: (document.getElementById("pack-slug-in")?.value || "").trim(),
            title: (document.getElementById("pack-title-in")?.value || "").trim(),
            base_url: (document.getElementById("pack-base-url")?.value || "").trim() || null,
            source_license: "MIT OR Apache-2.0",
          }),
        });
        if (!res.ok) throw new Error(await res.text());
        const env = await res.json();
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = `Published & mounted Knowledge Pack "${env.payload.title}" (${env.payload.doc_count} docs, BLAKE3 ${env.payload.archive_blob.slice(0, 16)}…)! Copy the signed manifest JSON below to share.`;
        }
        if (pre) { pre.style.display = "block"; pre.textContent = JSON.stringify(env, null, 2); }
        await loadWotSummary();
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Pack build failed: " + e.message; }
      }
    });

    document.getElementById("btn-pack-install")?.addEventListener("click", async () => {
      const out = document.getElementById("wot-action-status");
      const manifest_json = (document.getElementById("pack-install-json")?.value || "").trim();
      const peer_ticket = (document.getElementById("pack-install-peer")?.value || "").trim();
      if (!manifest_json) return;
      if (out) { out.style.color = "var(--cyan)"; out.textContent = "Verifying signature, fetching BLAKE3 shard & mounting read-only tantivy index..."; }
      try {
        const res = await fetch("/api/wot/packs/install", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ manifest_json, peer_ticket: peer_ticket || null }),
        });
        if (!res.ok) throw new Error(await res.text());
        const rep = await res.json();
        document.getElementById("pack-install-json").value = "";
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = `Installed & mounted "${rep.title}" (${rep.doc_count} docs)! Search it offline anytime from the top Search bar.`;
        }
        await loadWotSummary();
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Pack install failed: " + e.message; }
      }
    });

    document.getElementById("btn-save-network-settings")?.addEventListener("click", async () => {
      const out = document.getElementById("net-settings-status");
      const mode = document.getElementById("net-relay-mode").value;
      const relayOnly = !!document.getElementById("net-relay-only")?.checked;
      const customRelays = document.getElementById("net-custom-relays").value.split(",").map((s) => s.trim()).filter(Boolean);
      const mirrors = document.getElementById("net-blossom-mirrors").value.split(",").map((s) => s.trim()).filter(Boolean);
      try {
        const res = await fetch("/api/network/settings", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ relay_mode: mode, relay_only: relayOnly, custom_relay_urls: customRelays, blossom_mirrors: mirrors }),
        });
        if (!res.ok) throw new Error(await res.text());
        out.textContent = "Saved! Passive Blossom/R2 mirrors are live now; restart LocalPeer to apply relay/privacy transport changes.";
        await loadNetworkScaleSettings();
      } catch (e) {
        out.textContent = "Save failed: " + e.message;
      }
    });

    document.getElementById("btn-join-topic-shard")?.addEventListener("click", async () => {
      const out = document.getElementById("net-settings-status");
      const input = document.getElementById("net-join-topic");
      const topic = (input.value || "").trim();
      if (!topic) return;
      try {
        const res = await fetch("/api/network/topics/join", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ topic }),
        });
        if (!res.ok) throw new Error(await res.text());
        const info = await res.json();
        input.value = "";
        out.textContent = `Joined sharded #${info.joined} discovery mesh!`;
        await loadNetworkScaleSettings();
      } catch (e) {
        out.textContent = "Join failed: " + e.message;
      }
    });

    // === 1-Click Static Channel Website Export (Google SEO, OpenGraph X/Discord Cards, RSS) ===
    document.getElementById("btn-download-static-zip")?.addEventListener("click", async () => {
      const base = (document.getElementById("static-export-base-url")?.value || "").trim();
      const bundleMb = document.getElementById("static-export-bundle-small")?.checked ? 25 : 0;
      const adsTxt = (document.getElementById("static-export-ads-txt")?.value || "").trim();
      const bannerHtml = (document.getElementById("static-export-banner-html")?.value || "").trim();
      const out = document.getElementById("static-export-status");
      if (out) {
        out.style.color = "var(--emerald)";
        out.textContent = "Generating localpeer-channel-site.zip (extract to docs/ for GitHub Pages or drag onto Cloudflare Pages)…";
      }
      if (!adsTxt && !bannerHtml) {
        const params = new URLSearchParams();
        if (base) params.set("public_base_url", base);
        if (bundleMb > 0) params.set("bundle_media_max_mb", String(bundleMb));
        window.location.href = `/api/export/static-site.zip?${params.toString()}`;
        return;
      }
      try {
        const res = await fetch("/api/export/static-site.zip", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            public_base_url: base || null,
            bundle_media_max_mb: bundleMb,
            ads_txt: adsTxt || null,
            web_banner_html: bannerHtml || null,
          }),
        });
        if (!res.ok) throw new Error(await res.text());
        const blob = await res.blob();
        const a = document.createElement("a");
        a.href = URL.createObjectURL(blob);
        a.download = "localpeer-channel-site.zip";
        a.click();
        URL.revokeObjectURL(a.href);
      } catch (e) {
        if (out) { out.style.color = "#f59e0b"; out.textContent = "Download failed: " + e.message; }
      }
    });

    document.getElementById("btn-export-static-folder")?.addEventListener("click", async () => {
      const base = (document.getElementById("static-export-base-url")?.value || "").trim();
      const bundleMb = document.getElementById("static-export-bundle-small")?.checked ? 25 : 0;
      const adsTxt = (document.getElementById("static-export-ads-txt")?.value || "").trim();
      const bannerHtml = (document.getElementById("static-export-banner-html")?.value || "").trim();
      const out = document.getElementById("static-export-status");
      if (out) {
        out.style.color = "var(--muted)";
        out.textContent = "Exporting static channel website...";
      }
      try {
        const res = await fetch("/api/export/static-site", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            public_base_url: base || null,
            bundle_media_max_mb: bundleMb,
            ads_txt: adsTxt || null,
            web_banner_html: bannerHtml || null,
          }),
        });
        if (!res.ok) throw new Error(await res.text());
        const rep = await res.json();
        if (out) {
          out.style.color = "var(--emerald)";
          out.textContent = `Exported ${rep.pages_written} page(s), ${rep.thumbs_written} thumbnail(s), ${rep.captions_written} caption(s), ${rep.media_bundled} bundled video(s) to ${rep.output_dir}`;
        }
      } catch (e) {
        if (out) {
          out.style.color = "#f59e0b";
          out.textContent = "Export failed: " + e.message;
        }
      }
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

// Replaced former inline onclick="event.stopPropagation()" so CSP can drop script-src 'unsafe-inline' (W6-P3-3).
document.getElementById("upload-manual-path-wrap")?.addEventListener("click", (e) => e.stopPropagation());

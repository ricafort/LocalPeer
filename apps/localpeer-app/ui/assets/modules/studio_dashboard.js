// Studio Dashboard, Analytics, Subscribers, Comment Inbox, Disputes, Profile & Refresh.

import { appState } from "./state.js";
import {
  avatarInnerHtml, avatarLetter, escapeHtml, fmtAgo, fmtBytes, prepareImageForUpload, safeHref, uploadBinaryWithProgress,
} from "./utils.js";

let deps = {
  setMode: () => {},
  switchTab: () => {},
  openUploadModal: () => {},
  openEditCreation: () => {},
  openPromoteCreation: () => {},
  startReplaceMedia: () => {},
  loadCreation: async () => {},
  openChannelPage: async () => {},
  refreshDiscover: async () => {},
  renderEarnHub: () => {},
  updateRecoveryBackupUI: () => {},
  applyFamilyModeChrome: () => {},
  loadSafetyPolicy: async () => {},
  loadDeviceSyncSubkeys: async () => {},
  loadWotSummary: async () => {},
  loadDomainVerifyKit: async () => {},
  loadMirrorUploadConfig: async () => {},
  syncPublicBaseUrlUi: () => {},
  loadNetworkScaleSettings: async () => {},
  loadSocialAnnounceConfig: async () => {},
  loadSyncConfig: async () => {},
  selectVerifyTab: () => {},
};

export async function loadDashboard() {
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

export async function loadSubscribers() {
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
    tr.querySelector(".sub-open-ch").addEventListener("click", () => deps.openChannelPage(s.channel_id));
    tr.querySelector(".sub-issue-pass-btn").addEventListener("click", () => {
      deps.switchTab("earn");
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

export async function loadAnalytics() {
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

export async function moderateComment(slug, commentId, action, reloadTarget) {
  await fetch("/api/moderate", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ creation_slug: slug, comment_id: commentId, action }),
  });
  if (reloadTarget === "inbox") await loadInbox();
  else await deps.loadSocial();
}

export async function loadInbox() {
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

export async function loadDisputes() {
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


export async function refresh() {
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
    if (lowDom.includes("github.com/")) deps.selectVerifyTab("github");
    else if (lowDom.includes(".github.io")) deps.selectVerifyTab("website");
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
  deps.updateRecoveryBackupUI();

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
    tr.querySelector('[data-act="watch"]').addEventListener("click", () => { deps.setMode(false); deps.loadCreation(c); });
    tr.querySelector('[data-act="replace-media"]')?.addEventListener("click", () => deps.startReplaceMedia(c));
    tr.querySelector('[data-act="promote"]')?.addEventListener("click", () => deps.openPromoteCreation(c));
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
    tr.querySelector('[data-act="edit"]').addEventListener("click", () => deps.openEditCreation(c));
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
        card.querySelector(".p2p-sub-open").addEventListener("click", () => deps.openChannelPage(ch.channel_id));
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
  deps.renderEarnHub();
  await deps.refreshDiscover(false);
}








export function initStudioDashboard(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.getElementById("btn-dash-goto-inbox").addEventListener("click", () => deps.switchTab("community"));
  document.getElementById("btn-dash-goto-subs")?.addEventListener("click", () => deps.switchTab("community"));
  document.getElementById("btn-dash-goto-analytics")?.addEventListener("click", () => deps.switchTab("analytics"));
  document.getElementById("btn-refresh-subs")?.addEventListener("click", loadSubscribers);
  document.getElementById("btn-refresh-analytics").addEventListener("click", loadAnalytics);
  document.getElementById("btn-refresh-inbox").addEventListener("click", () => { loadInbox(); loadDisputes(); });
  document.getElementById("btn-refresh-disputes").addEventListener("click", loadDisputes);
  ["prof-name", "prof-slug", "prof-bio", "prof-fiat-url", "prof-bolt12", "prof-vanity-domain"].forEach((id) => {
    document.getElementById(id)?.addEventListener("input", () => {
      appState.profileFormDirty = true;
    });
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
  document.getElementById("btn-welcome-name").addEventListener("click", () => { deps.setMode(true); deps.switchTab("settings"); });
  document.getElementById("btn-welcome-import").addEventListener("click", () => { deps.setMode(true); deps.switchTab("content"); });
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
}

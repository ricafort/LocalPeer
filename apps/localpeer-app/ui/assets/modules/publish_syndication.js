// Layer-2 Official Channel Verification Wizard, Two-Way YouTube Sync, Network Scale & Mirror
// Config, In-Place Video Replacement, Outbound Social Announcer / Zero-Install Web Links,
// and 1-Click Static Channel Website Export.

import { escapeHtml, fmtBytes, safeHref, uploadBinaryWithProgress } from "./utils.js";

let latestDomainKit = null;
let replaceMediaTarget = null;
let loadedSocialAnnounceCfg = {
  mastodon_instance_url: "",
  visibility: "public",
  public_base_url: "",
  auto_announce_on_publish: false,
  has_mastodon_token: false,
};

let deps = {
  getStatusData: () => null,
  refresh: async () => {},
  openUploadModal: () => {},
  loadSafetyPolicy: async () => {},
  loadDeviceSyncSubkeys: async () => {},
  loadWotSummary: async () => {},
};

export function selectVerifyTab(tab) {
  if (!["github", "website", "dns"].includes(tab)) tab = "github";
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

export async function loadDomainVerifyKit(domain) {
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

export async function loadSyncConfig() {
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

export async function loadMirrorUploadConfig() {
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
      sk.placeholder = cfg.has_secret_key
        ? "Secret saved (leave blank to keep existing)"
        : "Secret Access Key (stored locally in vault, never shared)";
    }
    if (ah) {
      ah.value = "";
      ah.placeholder = cfg.has_auth_header
        ? "Authorization saved (leave blank to keep)"
        : "Optional Authorization header (e.g. Bearer ...)";
    }
    if (pill) {
      pill.textContent = cfg.enabled ? "Auto-Mirror: Active" : "Auto-Mirror: Off";
      pill.className = cfg.enabled ? "pill online" : "pill";
    }
    updateMirrorModeVisibility();
  } catch {}
}

export function syncPublicBaseUrlUi(rawUrl) {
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

export async function loadSocialAnnounceConfig() {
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

export async function loadNetworkScaleSettings() {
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
  await deps.loadSafetyPolicy();
  await deps.loadDeviceSyncSubkeys();
  await deps.loadWotSummary();
}

export function startReplaceMedia(creation) {
  replaceMediaTarget = creation;
  const picker = document.getElementById("replace-media-picker");
  if (!picker) return;
  picker.value = "";
  picker.click();
}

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

export async function openPromoteCreation(creation) {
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

export function initPublishSyndication(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.querySelectorAll("#verify-method-tabs [data-vtab]").forEach((btn) => {
    btn.addEventListener("click", () => selectVerifyTab(btn.dataset.vtab));
  });
  document.getElementById("prof-vanity-domain")?.addEventListener("input", (e) => {
    const val = (e.target.value || "").trim().toLowerCase();
    if (val.includes("github.com/")) selectVerifyTab("github");
    else if (val.includes(".github.io")) selectVerifyTab("website");
  });

  document.getElementById("btn-generate-domain-kit")?.addEventListener("click", async () => {
    const statusData = deps.getStatusData();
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
      await deps.refresh();
    }
  });

  document.getElementById("btn-check-domain-live")?.addEventListener("click", async () => {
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
      await deps.refresh();
    } else {
      out.style.color = "#f59e0b";
      out.textContent = "Error: " + (await res.text());
    }
  });

  document.getElementById("btn-download-wk-json")?.addEventListener("click", () => {
    if (!latestDomainKit) return;
    const objUrl = URL.createObjectURL(new Blob([latestDomainKit.well_known_json], { type: "application/json" }));
    const a = document.createElement("a");
    a.href = objUrl;
    a.download = "localpeer.json";
    a.click();
    setTimeout(() => URL.revokeObjectURL(objUrl), 1000);
  });
  document.getElementById("btn-copy-wk-json")?.addEventListener("click", (e) => {
    if (!latestDomainKit) return;
    navigator.clipboard?.writeText(latestDomainKit.well_known_json);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy JSON"), 1400);
  });
  document.getElementById("btn-copy-dns-host")?.addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("kit-dns-host").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy Host"), 1400);
  });
  document.getElementById("btn-copy-dns-val")?.addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("kit-dns-val").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy TXT"), 1400);
  });
  document.getElementById("btn-copy-readme-md")?.addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("kit-readme-md").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy Markdown Snippet"), 1400);
  });

  document.getElementById("btn-sync-save")?.addEventListener("click", async () => {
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
            deps.openUploadModal();
            document.getElementById("pub-yt-id").value = v.video_id;
            document.getElementById("pub-title").value = v.title;
          });
          tbody.appendChild(tr);
        }
      } else {
        wrap.style.display = "none";
      }
      await deps.refresh();
    } catch (e) {
      out.textContent = "Sync error: " + e.message;
    }
  }

  document.getElementById("btn-sync-now")?.addEventListener("click", () => runChannelSync(false));
  document.getElementById("btn-sync-dryrun")?.addEventListener("click", () => runChannelSync(true));
  document.getElementById("btn-sync-outbox")?.addEventListener("click", async () => {
    const out = document.getElementById("sync-status");
    try {
      await saveSyncConfigFromUI();
      out.textContent = "Scanning Outbox folder for new local renders...";
      const res = await fetch("/api/sync/scan-outbox", { method: "POST" });
      if (!res.ok) throw new Error(await res.text());
      const info = await res.json();
      out.textContent = `Outbox scan complete: published ${info.published} of ${info.scanned_new} new file(s).`;
      await deps.refresh();
    } catch (e) {
      out.textContent = "Outbox error: " + e.message;
    }
  });

  document.getElementById("mirror-upload-mode")?.addEventListener("change", updateMirrorModeVisibility);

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
      await deps.refresh();
    } catch (err) {
      if (statusEl) {
        statusEl.style.color = "#f59e0b";
        statusEl.textContent = "In-place replace failed: " + err.message;
      }
    }
  });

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
      await deps.refresh();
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
      await deps.refresh();
    } catch (e) {
      if (out) {
        out.style.color = "#f59e0b";
        out.textContent = "Save failed: " + e.message;
      }
    }
  });

  document.getElementById("promote-message")?.addEventListener("input", syncPromoteIntentLinks);
  document.getElementById("btn-close-promote")?.addEventListener("click", () => {
    const card = document.getElementById("promote-creation-card");
    if (card) card.style.display = "none";
  });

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
}

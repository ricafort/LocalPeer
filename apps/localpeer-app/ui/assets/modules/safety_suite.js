// Zero-Server Safety Suite (Family PIN Mode, Safe Mode, Labelers & Local Mute/Refusal)
// and Zero-Custody "Block, Purge Disk & Report Illegal Content" modal flow (VULN-5 + VULN-8).

import { safeHref } from "./utils.js";

let lastOpaquePackJson = "";

export function applyFamilyModeChrome(cfg) {
  const pill = document.getElementById("family-mode-pill");
  const searchShell = document.querySelector(".search-shell");
  const active = !!cfg?.family_mode_enabled;
  if (pill) pill.style.display = active ? "inline-flex" : "none";
  if (searchShell) {
    searchShell.style.display = (active && cfg.family_disable_global_search) ? "none" : "flex";
  }
}

export async function loadSafetyPolicy() {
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

export function closeReportIllegalModal() {
  document.getElementById("report-illegal-modal")?.classList.remove("open");
}

export function initSafetySuite({ getCurrentCreation, setMode, switchTab, refreshDiscover }) {
  const reportIllegalModal = document.getElementById("report-illegal-modal");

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
    const currentCreation = getCurrentCreation();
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

  document.getElementById("btn-close-report-modal")?.addEventListener("click", closeReportIllegalModal);
  document.getElementById("btn-watch-report-illegal")?.addEventListener("click", () => {
    const currentCreation = getCurrentCreation();
    if (!currentCreation || !reportIllegalModal) return;
    // Pause playback immediately so no further byte ranges are requested while reviewing.
    const video = document.getElementById("player");
    video?.pause();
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
    const currentCreation = getCurrentCreation();
    if (!currentCreation) return;
    const btn = e.currentTarget;
    const statusEl = document.getElementById("report-purge-status");
    const reason = document.getElementById("report-illegal-reason").value.trim();
    btn.disabled = true;
    btn.textContent = "Blocking & Purging Disk...";
    statusEl.textContent = "Stopping stream & erasing local FsStore chunks...";
    const video = document.getElementById("player");
    if (video) {
      video.pause();
      video.removeAttribute("src");
      video.load();
    }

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
}

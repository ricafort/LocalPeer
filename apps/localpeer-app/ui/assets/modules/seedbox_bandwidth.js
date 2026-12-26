// Storage Vault Manager, Home-ISP Upload Bandwidth Cap, LAN Mobile Companion,
// Dual-Rail Updates, and Authenticated `irpc 1.0` Remote Seedbox Control Panel.
//
// Security note:
// Remote seedbox handles, dispute summaries, and error messages originate from peer
// responses; render them exclusively with `.textContent` / `document.createElement`.

import { escapeHtml, fmtBytes, safeHref } from "./utils.js";

function renderBandwidthStatus(kbps, bytesUploaded) {
  const statusEl = document.getElementById("bandwidth-action-status");
  if (!statusEl) return;
  const mbps = Math.floor((kbps || 0) / 1000);
  const capText = !kbps || kbps === 0
    ? "Unlimited"
    : (kbps % 1000 === 0 ? `${mbps} Mbps (${kbps} kbps)` : `${kbps} kbps`);
  statusEl.textContent = `Active cap: ${capText} · Session uploaded: ${fmtBytes(bytesUploaded || 0)}`;
}

function renderLanPairState(l) {
  const btn = document.getElementById("btn-toggle-lan");
  const pinBadge = document.getElementById("lan-pin-badge");
  const urlRow = document.getElementById("lan-url-row");
  if (!btn || !pinBadge || !urlRow) return;
  btn.dataset.active = l.active ? "1" : "0";
  btn.textContent = l.active ? "Disable Wi-Fi Mobile Viewer" : "Enable Wi-Fi Mobile Viewer";
  pinBadge.style.display = l.active ? "inline-block" : "none";
  urlRow.style.display = l.active ? "flex" : "none";
  if (l.active) {
    pinBadge.textContent = `PIN: ${l.pin}`;
    document.getElementById("lan-url-box").value = l.url;
  }
}

export async function loadVaultAndLanStatus() {
  const [vRes, bRes, lRes, sRes] = await Promise.all([
    fetch("/api/vault"),
    fetch("/api/network/bandwidth"),
    fetch("/api/lan-pair"),
    fetch("/api/seedbox"),
  ]);
  if (vRes.ok) {
    const v = await vRes.json();
    const sumEl = document.getElementById("vault-summary-line");
    if (sumEl) {
      sumEl.textContent =
        `My Uploads: ${fmtBytes(v.own_uploads_bytes)} · Co-Seeded Fan Cache: ${fmtBytes(v.auto_pinned_bytes)} (${v.auto_pinned_blobs} blob(s)) · Path: ${v.data_dir}`;
    }
    const autoPinEl = document.getElementById("vault-autopin-enabled");
    const sliderEl = document.getElementById("vault-budget-slider");
    const labelEl = document.getElementById("vault-budget-label");
    if (autoPinEl) autoPinEl.checked = !!v.auto_pin_enabled;
    if (sliderEl) sliderEl.value = v.auto_pin_budget_gb || 10;
    if (labelEl) labelEl.textContent = `${v.auto_pin_budget_gb || 10} GiB`;
    if (!bRes.ok) {
      const uploadInp = document.getElementById("vault-upload-mbps");
      if (uploadInp) uploadInp.value = Math.floor((v.max_upload_kbps || 0) / 1000);
      renderBandwidthStatus(v.max_upload_kbps || 0, v.bytes_uploaded || 0);
    }
  }
  if (bRes.ok) {
    const b = await bRes.json();
    const uploadInp = document.getElementById("vault-upload-mbps");
    if (uploadInp) uploadInp.value = b.max_upload_mbps ?? Math.floor((b.max_upload_kbps || 0) / 1000);
    renderBandwidthStatus(b.max_upload_kbps || 0, b.bytes_uploaded || 0);
  }
  if (lRes.ok) {
    renderLanPairState(await lRes.json());
  }
  if (sRes.ok) {
    const s = await sRes.json();
    const targetEl = document.getElementById("seedbox-target-input");
    if (s.paired_target && targetEl) targetEl.value = s.paired_target;
  }
}

export function initSeedboxAndVault() {
  document.getElementById("vault-budget-slider")?.addEventListener("input", (e) => {
    const label = document.getElementById("vault-budget-label");
    if (label) label.textContent = `${e.target.value} GiB`;
  });

  document.getElementById("btn-save-vault")?.addEventListener("click", async () => {
    const budget_gb = parseInt(document.getElementById("vault-budget-slider")?.value || "10", 10);
    const auto_pin_enabled = !!document.getElementById("vault-autopin-enabled")?.checked;
    const rawMbps = parseInt(document.getElementById("vault-upload-mbps")?.value || "0", 10);
    const clampedMbps = Number.isFinite(rawMbps) && rawMbps > 0 ? Math.min(rawMbps, 10000) : 0;
    const out = document.getElementById("vault-action-status");
    const res = await fetch("/api/vault/settings", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        budget_gb,
        auto_pin_enabled,
        max_upload_kbps: clampedMbps * 1000,
      }),
    });
    if (res.ok) {
      const info = await res.json();
      if (out) {
        out.textContent = `Saved (${info.auto_pin_budget_gb} GiB). Evicted ${info.evicted_blobs} stale cached blob(s).`;
      }
      await loadVaultAndLanStatus();
    } else if (out) {
      out.textContent = "Error: " + (await res.text());
    }
  });

  document.getElementById("btn-save-bandwidth")?.addEventListener("click", async () => {
    const rawMbps = parseInt(document.getElementById("vault-upload-mbps")?.value || "0", 10);
    const max_upload_mbps = Number.isFinite(rawMbps) && rawMbps > 0 ? Math.min(rawMbps, 10000) : 0;
    const out = document.getElementById("bandwidth-action-status");
    const res = await fetch("/api/network/bandwidth", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ max_upload_mbps }),
    });
    if (res.ok) {
      const info = await res.json();
      renderBandwidthStatus(info.max_upload_kbps, info.bytes_uploaded);
    } else if (out) {
      out.textContent = "Error: " + (await res.text());
    }
  });

  document.getElementById("btn-clear-cache")?.addEventListener("click", async () => {
    if (!confirm("Clear cached blobs from subscribed channels? Your own uploads will NOT be deleted.")) return;
    const out = document.getElementById("vault-action-status");
    const res = await fetch("/api/vault/clear-cache", { method: "POST" });
    if (res.ok) {
      const info = await res.json();
      if (out) out.textContent = `Cleared ${info.cleared_blobs} cached fan blob(s).`;
      await loadVaultAndLanStatus();
    }
  });

  document.getElementById("btn-check-update")?.addEventListener("click", async () => {
    const out = document.getElementById("update-check-status");
    if (!out) return;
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
    if (!out) return;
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

  document.getElementById("btn-toggle-lan")?.addEventListener("click", async (e) => {
    const currentlyActive = e.target.dataset.active === "1";
    const res = await fetch("/api/lan-pair", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled: !currentlyActive }),
    });
    if (res.ok) renderLanPairState(await res.json());
  });

  document.getElementById("btn-copy-lan-url")?.addEventListener("click", (e) => {
    navigator.clipboard?.writeText(document.getElementById("lan-url-box").value);
    e.target.textContent = "Copied!";
    setTimeout(() => (e.target.textContent = "Copy Phone URL"), 1400);
  });

  document.getElementById("btn-pair-seedbox")?.addEventListener("click", async () => {
    const target = document.getElementById("seedbox-target-input")?.value.trim() || "";
    const out = document.getElementById("seedbox-pair-status");
    if (!out) return;
    if (!target) {
      out.textContent = "Paste your seedbox ChannelId or Peer Ticket JSON first.";
      return;
    }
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

  // === v0.8.0 Authenticated `irpc 1.0` Remote Seedbox Control ===
  async function inspectRemoteSeedboxStatus() {
    const target = document.getElementById("seedbox-target-input")?.value.trim() || "";
    const box = document.getElementById("seedbox-rpc-status-box");
    const statusLine = document.getElementById("seedbox-rpc-action-status");
    if (!box) return;
    box.textContent = "Connecting to seedbox over authenticated irpc 1.0 (localpeer/rpc/1)...";
    const res = await fetch("/api/seedbox/rpc/status", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ target: target || null }),
    });
    if (!res.ok) {
      box.textContent = "Remote RPC failed: " + (await res.text());
      return;
    }
    const st = await res.json();
    const budgetGib = Math.max(1, Math.round((st.auto_pin_budget_bytes || 0) / (1024 ** 3)));
    const capKbps = st.max_upload_kbps || 0;
    const capMbps = Math.floor(capKbps / 1000);
    const capLabel = capKbps === 0 ? "Unlimited" : `${capMbps} Mbps (${capKbps} kbps)`;

    // Strictly use textContent so remote node metadata can never inject markup.
    box.textContent =
      `${st.handle} · uptime ${st.uptime_secs}s · budget ${budgetGib} GiB (auto-pin=${st.auto_pin_enabled ? "on" : "off"}) · upload cap ${capLabel} · creations ${st.total_creations} · mirrored ${(st.mirrored_channels || []).length}`;

    const budgetInp = document.getElementById("seedbox-rpc-budget-gb");
    const autoPinEl = document.getElementById("seedbox-rpc-autopin");
    const uploadInp = document.getElementById("seedbox-rpc-upload-mbps");
    if (budgetInp) budgetInp.value = budgetGib;
    if (autoPinEl) autoPinEl.checked = !!st.auto_pin_enabled;
    if (uploadInp) uploadInp.value = capMbps;
    if (statusLine && !statusLine.textContent) {
      statusLine.textContent = "Connected over authenticated irpc 1.0.";
    }
  }

  document.getElementById("btn-seedbox-rpc-status")?.addEventListener("click", inspectRemoteSeedboxStatus);

  document.getElementById("btn-seedbox-rpc-apply")?.addEventListener("click", async () => {
    const target = document.getElementById("seedbox-target-input")?.value.trim() || "";
    const budget_gb = parseInt(document.getElementById("seedbox-rpc-budget-gb")?.value || "10", 10);
    const auto_pin_enabled = !!document.getElementById("seedbox-rpc-autopin")?.checked;
    const rawMbps = parseInt(document.getElementById("seedbox-rpc-upload-mbps")?.value || "0", 10);
    const clampedMbps = Number.isFinite(rawMbps) && rawMbps > 0 ? Math.min(rawMbps, 10000) : 0;
    const out = document.getElementById("seedbox-rpc-action-status");
    if (out) out.textContent = "Applying remote settings over irpc 1.0...";
    const res = await fetch("/api/seedbox/rpc/settings", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        target: target || null,
        budget_gb,
        auto_pin_enabled,
        max_upload_kbps: clampedMbps * 1000,
      }),
    });
    if (res.ok) {
      const info = await res.json();
      const appliedGib = Math.round((info.auto_pin_budget_bytes || 0) / (1024 ** 3));
      const appliedCap = info.max_upload_kbps === 0
        ? "Unlimited"
        : `${Math.floor(info.max_upload_kbps / 1000)} Mbps (${info.max_upload_kbps} kbps)`;
      if (out) {
        out.textContent = `Applied remote settings: ${appliedGib} GiB, auto-pin=${info.auto_pin_enabled ? "on" : "off"}, upload cap=${appliedCap} (evicted ${info.evicted_blobs}).`;
      }
      await inspectRemoteSeedboxStatus();
    } else if (out) {
      out.textContent = "Remote settings error: " + (await res.text());
    }
  });

  document.getElementById("btn-seedbox-rpc-mirror")?.addEventListener("click", async () => {
    const target = document.getElementById("seedbox-target-input")?.value.trim() || "";
    const channel = document.getElementById("seedbox-rpc-mirror-channel")?.value.trim() || "";
    const out = document.getElementById("seedbox-rpc-action-status");
    if (!channel) {
      if (out) out.textContent = "Enter a creator ChannelId or Peer Ticket JSON to mirror.";
      return;
    }
    if (out) out.textContent = "Instructing remote seedbox to mirror channel...";
    const res = await fetch("/api/seedbox/rpc/mirror", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ target: target || null, channel, auto_pin: true }),
    });
    if (res.ok) {
      const info = await res.json();
      if (out) {
        out.textContent = `Mirrored ${info.channel_id.slice(0, 14)}…: ingested ${info.records_ingested} record(s), pinned ${info.blobs_pinned} blob(s).`;
      }
      await inspectRemoteSeedboxStatus();
    } else if (out) {
      out.textContent = "Remote mirror error: " + (await res.text());
    }
  });

  document.getElementById("btn-seedbox-rpc-disputes")?.addEventListener("click", async () => {
    const target = document.getElementById("seedbox-target-input")?.value.trim() || "";
    const listEl = document.getElementById("seedbox-rpc-disputes-list");
    if (!listEl) return;
    listEl.textContent = "Fetching remote disputes...";
    const res = await fetch("/api/seedbox/rpc/disputes", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ target: target || null }),
    });
    if (!res.ok) {
      listEl.textContent = "Remote disputes error: " + (await res.text());
      return;
    }
    const data = await res.json();
    const items = data.items || [];
    listEl.textContent = "";
    if (!items.length) {
      listEl.textContent = "No disputes in remote seedbox inbox.";
      return;
    }
    for (const d of items) {
      const row = document.createElement("div");
      row.style.cssText = "padding:6px 8px;border:1px solid var(--border);border-radius:8px;margin-top:4px;background:var(--surface)";
      const title = document.createElement("strong");
      title.textContent = `[${d.resolved ? "resolved" : "open"}] ${d.target_slug} — ${d.claimant_name}`;
      const body = document.createElement("div");
      body.textContent = d.claim_summary || "";
      row.appendChild(title);
      row.appendChild(body);
      listEl.appendChild(row);
    }
  });
}

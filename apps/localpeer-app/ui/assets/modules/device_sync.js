// Zero-Server Encrypted Multi-Device Sync (`.lpsync` bundles, 60s P2P pairing & revocable sub-keys).

import { escapeHtml } from "./utils.js";

export async function loadDeviceSyncSubkeys() {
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
          if (out) {
            out.style.color = "var(--emerald)";
            out.textContent = `Revoked "${d.device_name}" permanently (root LP1 key unaffected).`;
          }
          await loadDeviceSyncSubkeys();
        }
      });
      tbody.appendChild(tr);
    }
  } catch {}
}

export function initDeviceSync({ refresh, loadSafetyPolicy }) {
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
      if (out) {
        out.style.color = "var(--emerald)";
        out.textContent = "Downloaded XChaCha20-Poly1305 encrypted .lpsync library bundle!";
      }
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
}

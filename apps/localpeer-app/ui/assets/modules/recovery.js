// Channel Identity Recovery Key Backup (.txt, printable paper card) & Restore.

import { escapeHtml } from "./utils.js";

let revealedRecoveryKey = null;
let getStatusDataFn = () => null;

function recoveryBackupStorageKey() {
  const statusData = getStatusDataFn();
  return statusData?.channel_id ? `lp_key_backed_up_${statusData.channel_id}` : "lp_key_backed_up";
}

export function updateRecoveryBackupUI() {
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
  const statusData = getStatusDataFn();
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
  const statusData = getStatusDataFn();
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

export function initRecoveryControls({ getStatusData, setMode, switchTab }) {
  getStatusDataFn = getStatusData;
  document.getElementById("btn-quick-download-recovery")?.addEventListener("click", downloadRecoveryBackupTxt);
  document.getElementById("btn-banner-download-key")?.addEventListener("click", downloadRecoveryBackupTxt);
  document.getElementById("btn-print-recovery")?.addEventListener("click", printRecoveryPaperCard);
  document.getElementById("btn-banner-print-key")?.addEventListener("click", printRecoveryPaperCard);
  document.getElementById("btn-banner-open-key")?.addEventListener("click", () => switchTab("settings"));
  document.getElementById("btn-welcome-backup")?.addEventListener("click", () => {
    setMode(true);
    switchTab("settings");
    document.getElementById("recovery-key-box")?.scrollIntoView({ behavior: "smooth", block: "center" });
  });

  document.getElementById("btn-reveal-recovery")?.addEventListener("click", async (e) => {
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

  document.getElementById("btn-copy-recovery")?.addEventListener("click", (e) => {
    if (!revealedRecoveryKey) return;
    navigator.clipboard?.writeText(revealedRecoveryKey);
    e.target.textContent = "Copied!";
    markRecoveryBackedUp("Copied to clipboard! Paste into your password manager and clear your clipboard.");
    setTimeout(() => (e.target.textContent = "Copy Key"), 1500);
  });

  document.getElementById("btn-download-recovery")?.addEventListener("click", downloadRecoveryBackupTxt);

  document.getElementById("btn-restore-recovery")?.addEventListener("click", async () => {
    const recovery_input = document.getElementById("recovery-restore-input").value.trim();
    const out = document.getElementById("recovery-status");
    if (!recovery_input) {
      out.textContent = "Paste a LP1-... key or 12+ word passphrase first.";
      return;
    }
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

  // OS Keychain Ed25519 seed protection status & migration controls (`TODO(M2)`).
  async function loadIdentityStorageStatus() {
    const badge = document.getElementById("identity-storage-badge");
    const note = document.getElementById("identity-storage-note");
    const btnProtect = document.getElementById("btn-protect-keyring");
    const btnExport = document.getElementById("btn-export-keyfile");
    if (!badge) return;
    try {
      const res = await fetch("/api/identity/storage");
      if (!res.ok) return;
      const info = await res.json();
      if (info.protected_in_keyring) {
        badge.textContent = "Protected in OS Keychain";
        badge.className = "pill online";
        if (btnProtect) btnProtect.style.display = "none";
        if (btnExport) btnExport.style.display = "inline-block";
        if (note) note.textContent = `Active Ed25519 seed stored in OS keyring (${info.account || "vault"}). No plaintext identity.key on disk.`;
      } else {
        badge.textContent = "File (0600 identity.key)";
        badge.className = "pill";
        if (btnProtect) btnProtect.style.display = "inline-block";
        if (btnExport) btnExport.style.display = "none";
      }
    } catch (_) {
      badge.textContent = "Unavailable";
    }
  }

  document.getElementById("btn-protect-keyring")?.addEventListener("click", async () => {
    const note = document.getElementById("identity-storage-note");
    const res = await fetch("/api/identity/protect-keyring", { method: "POST" });
    if (res.ok) {
      await loadIdentityStorageStatus();
      if (note) note.textContent = "Moved to OS Keychain and wiped plaintext identity.key!";
    } else if (note) {
      note.textContent = "OS Keychain unavailable: " + (await res.text());
    }
  });

  document.getElementById("btn-export-keyfile")?.addEventListener("click", async () => {
    if (!confirm("Export your Ed25519 key from OS Keychain back to plaintext identity.key (0600)? Only do this for Docker/NAS migration.")) return;
    const note = document.getElementById("identity-storage-note");
    const res = await fetch("/api/identity/export-file", { method: "POST" });
    if (res.ok) {
      await loadIdentityStorageStatus();
      if (note) note.textContent = "Exported back to restrictive 0600 identity.key.";
    } else if (note) {
      note.textContent = "Export error: " + (await res.text());
    }
  });

  loadIdentityStorageStatus();
}

// Shared formatting, HTML/URL sanitization, timestamp linkification, and upload helpers.
//
// Why extracted into a native ES module:
// Avoids duplicating XSS-safe sanitizers across feature modules while keeping zero build
// steps and strict `script-src 'self'` CSP compliance inside `localpeer-app`.

export function fmtDuration(ms) {
  if (!ms || ms <= 0) return "";
  const sec = Math.floor(ms / 1000);
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  return h > 0
    ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`
    : `${m}:${String(s).padStart(2, "0")}`;
}

export function fmtBytes(b) {
  if (!b) return "0 B";
  if (b >= 1024 ** 3) return (b / 1024 ** 3).toFixed(2) + " GB";
  if (b >= 1024 ** 2) return (b / 1024 ** 2).toFixed(1) + " MB";
  if (b >= 1024) return (b / 1024).toFixed(0) + " KB";
  return b + " B";
}

export function fmtAgo(unixSec) {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - (unixSec || 0));
  if (diff < 60) return "Just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

export function avatarLetter(handle) {
  const clean = (handle || "L").replace(/^@/, "");
  return (clean[0] || "L").toUpperCase();
}

export function avatarInnerHtml(avatarUrl, handle) {
  return avatarUrl
    ? `<img src="${escapeHtml(avatarUrl)}" alt="" />`
    : escapeHtml(avatarLetter(handle));
}

export function escapeHtml(s) {
  return (s || "").replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c])
  );
}

export function safeHref(url) {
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
export function renderTextWithTimestamps(raw) {
  const safe = escapeHtml(raw || "");
  return safe.replace(/\b(?:(\d{1,2}):)?([0-5]?\d):([0-5]\d)\b/g, (match, h, m, s) => {
    const secs = (h ? Number(h) * 3600 : 0) + Number(m) * 60 + Number(s);
    return `<a class="ts-link" data-seek="${secs}">${match}</a>`;
  });
}

export function bindTimestampClicks(container) {
  container.querySelectorAll(".ts-link").forEach((el) => {
    el.addEventListener("click", () => {
      const player = document.getElementById("player");
      if (!player) return;
      player.currentTime = Number(el.dataset.seek || 0);
      player.play().catch(() => {});
    });
  });
}

// Auto-optimize oversized thumbnails/avatars/banners before upload so 4K PNGs never hit 413
// and viewers fetch lightweight ~200 KB cover cards instead of multi-megabyte raw PNGs.
export async function prepareImageForUpload(blob, opts = {}) {
  if (!blob) return blob;
  const maxWidth = opts.maxWidth || 1920;
  const maxHeight = opts.maxHeight || 1080;
  const maxBytes = opts.maxBytes || 3.5 * 1024 * 1024;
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

export function uploadBinaryWithProgress(url, blob, onProgress) {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", url);
    xhr.upload.onprogress = (ev) => {
      if (ev.lengthComputable && onProgress) onProgress(ev.loaded, ev.total);
    };
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) resolve(JSON.parse(xhr.responseText));
      else reject(new Error(xhr.responseText || `HTTP ${xhr.status}`));
    };
    xhr.onerror = () => reject(new Error("Upload network error"));
    xhr.send(blob);
  });
}

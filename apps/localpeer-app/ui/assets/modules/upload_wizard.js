// 3-Step Upload Wizard Modal, frame capture, tags, chapters, local AI auto-caption,
// and inline Edit Creation metadata panel.

import {
  escapeHtml,
  fmtBytes,
  fmtDuration,
  prepareImageForUpload,
  uploadBinaryWithProgress,
} from "./utils.js";

let uploadStep = 1;
let selectedFile = null;
let manualFilePath = null;
let selectedThumbBlob = null;
let generatedVttPath = null;
let detectedDurationMs = null;
let editorTags = [];
let previewVideoObjectUrl = null;
let thumbPreviewObjectUrl = null;

let deps = {
  refresh: async () => {},
};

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
  if (clean && !editorTags.includes(clean)) {
    editorTags.push(clean);
    renderEditorTags();
  }
}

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
  canvas.width = 640;
  canvas.height = 360;
  const ctx = canvas.getContext("2d");
  ctx.fillStyle = "#000";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  const scale = Math.max(canvas.width / previewVideo.videoWidth, canvas.height / previewVideo.videoHeight);
  const w = previewVideo.videoWidth * scale;
  const h = previewVideo.videoHeight * scale;
  ctx.drawImage(previewVideo, (canvas.width - w) / 2, (canvas.height - h) / 2, w, h);
  canvas.toBlob((blob) => {
    if (!blob) return;
    selectedThumbBlob = blob;
    setThumbPreviewBlobUrl(blob);
  }, "image/jpeg", 0.85);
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

export function openUploadModal() {
  uploadModal.classList.add("open");
}

export function closeUploadModal() {
  uploadModal.classList.remove("open");
  resetUploadModal();
}

function openStudioEditorForFile(file) {
  selectedFile = file;
  manualFilePath = null;
  selectedThumbBlob = null;
  detectedDurationMs = null;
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
  previewVideo.onseeked = () => {
    if (!selectedThumbBlob) captureFrameFromPreview();
  };
  dropzone.style.display = "none";
  document.getElementById("studio-editor").style.display = "block";
  setUploadStep(1);
}

export function openEditCreation(c) {
  document.getElementById("edit-slug").value = c.slug;
  document.getElementById("edit-title").value = c.title;
  document.getElementById("edit-desc").value = c.description_md || "";
  document.getElementById("edit-tags").value = (c.tags || []).join(", ");
  document.getElementById("edit-yt-id").value = c.youtube_mirror_video_id || "";
  document.getElementById("edit-thumb-file").value = "";
  document.getElementById("edit-status").textContent = "";
  document.getElementById("edit-creation-card").style.display = "block";
}

export function initUploadWizard(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  document.querySelectorAll(".step-pill").forEach((p) => p.addEventListener("click", () => setUploadStep(Number(p.dataset.step))));
  document.getElementById("btn-step-prev").addEventListener("click", () => setUploadStep(Math.max(1, uploadStep - 1)));
  document.getElementById("btn-step-next").addEventListener("click", () => setUploadStep(Math.min(3, uploadStep + 1)));

  document.getElementById("btn-open-upload").addEventListener("click", openUploadModal);
  document.getElementById("btn-dash-upload").addEventListener("click", openUploadModal);
  document.getElementById("btn-content-upload").addEventListener("click", openUploadModal);
  document.getElementById("btn-close-modal").addEventListener("click", closeUploadModal);
  // Replaced former inline onclick="event.stopPropagation()" so CSP can drop script-src 'unsafe-inline' (W6-P3-3).
  document.getElementById("upload-manual-path-wrap")?.addEventListener("click", (e) => e.stopPropagation());

  document.getElementById("tag-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === ",") {
      e.preventDefault();
      addEditorTag(e.target.value);
      e.target.value = "";
    }
  });
  document.querySelectorAll(".quick-tag").forEach((btn) => btn.addEventListener("click", () => addEditorTag(btn.dataset.tag)));

  document.getElementById("btn-pick-file").addEventListener("click", (e) => { e.stopPropagation(); filePicker.click(); });
  dropzone.addEventListener("click", () => filePicker.click());
  dropzone.addEventListener("dragover", (e) => { e.preventDefault(); dropzone.classList.add("dragover"); });
  dropzone.addEventListener("dragleave", () => dropzone.classList.remove("dragover"));
  dropzone.addEventListener("drop", (e) => {
    e.preventDefault();
    dropzone.classList.remove("dragover");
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
    selectedFile = null;
    manualFilePath = p;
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

  document.getElementById("btn-publish").addEventListener("click", async () => {
    const pendingTag = document.getElementById("tag-input").value.trim();
    if (pendingTag) {
      addEditorTag(pendingTag);
      document.getElementById("tag-input").value = "";
    }

    const title = document.getElementById("pub-title").value.trim();
    const description_md = document.getElementById("pub-desc").value.trim();
    const kind = document.getElementById("pub-kind").value;
    const optimize_mode = document.getElementById("pub-optimize").value;
    const chapters = parseChaptersText(document.getElementById("pub-chapters").value, detectedDurationMs);
    const vttFile = document.getElementById("pub-vtt-file").files?.[0];
    const out = document.getElementById("pub-status");
    const btn = document.getElementById("btn-publish");
    const track = document.getElementById("upload-progress-track");
    const fill = document.getElementById("upload-progress-fill");

    if (!title) { out.textContent = "Please enter a video title."; return; }
    if (!selectedFile && !manualFilePath) { out.textContent = "Select a media file first."; return; }

    btn.disabled = true;
    track.style.display = "block";
    fill.style.width = "8%";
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
      setTimeout(() => { closeUploadModal(); deps.refresh(); }, 700);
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

  document.getElementById("btn-cancel-edit").addEventListener("click", () => {
    document.getElementById("edit-creation-card").style.display = "none";
  });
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
      setTimeout(() => { document.getElementById("edit-creation-card").style.display = "none"; deps.refresh(); }, 500);
    } catch (err) {
      out.textContent = "Error: " + err.message;
    }
  });
}

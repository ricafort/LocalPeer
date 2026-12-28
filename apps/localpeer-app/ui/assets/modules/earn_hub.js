// Studio Earn Hub (Multi-Sponsor Manager, Live Preview, Beginner Presets,
// Local-LLM Media Kit) and Channel Insurance Batch Importers (Takeout .zip & Local Folder).

import { appState } from "./state.js";
import { escapeHtml, safeHref, uploadBinaryWithProgress } from "./utils.js";

let earnMediaKitCache = null;
let deps = {
  refresh: async () => {},
  switchTab: () => {},
};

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

export async function loadEarnMediaKit() {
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

export function renderEarnHub() {
  const statusData = appState.statusData;
  if (!statusData) return;
  const allSponsors = statusData.all_sponsors || statusData.active_sponsors || [];
  const activeSponsors = allSponsors.filter((s) => s.status === "active");
  const tips = statusData.payment_links || [];

  const kpiSp = document.getElementById("earn-kpi-sponsors");
  if (kpiSp) kpiSp.textContent = String(activeSponsors.length);
  const kpiTips = document.getElementById("earn-kpi-tips");
  if (kpiTips) kpiTips.textContent = String(tips.length);

  // Populate #topic quick chips & video multi-select picker from the creator's catalog.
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

  // Render Active & Past Sponsor Campaigns table.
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
            await deps.refresh();
            loadEarnMediaKit();
          });
        }
        tbody.appendChild(tr);
      }
    }
  }

  // Render direct tip links preview inside Earn.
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

export function initEarnHub(injectedDeps) {
  deps = { ...deps, ...injectedDeps };

  ["sp-name", "sp-cta", "sp-url", "sp-code", "sp-target-tag", "sp-append-utm"].forEach((id) => {
    document.getElementById(id)?.addEventListener("input", updateSponsorPreview);
    document.getElementById(id)?.addEventListener("change", updateSponsorPreview);
  });
  document.getElementById("sp-target-mode")?.addEventListener("change", syncSponsorTargetBoxes);
  document.getElementById("btn-sponsor-cancel")?.addEventListener("click", resetSponsorForm);
  document.getElementById("btn-earn-edit-tips")?.addEventListener("click", () => deps.switchTab("settings"));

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
      await deps.refresh();
      loadEarnMediaKit();
    } else {
      document.getElementById("sp-status").textContent = "Error: " + (await res.text());
    }
  });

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
      await deps.refresh();
    } catch (err) {
      out.textContent = "Takeout import error: " + err.message;
    }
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
      await deps.refresh();
    } catch (err) {
      out.textContent = "Folder import error: " + err.message;
    }
  });
}

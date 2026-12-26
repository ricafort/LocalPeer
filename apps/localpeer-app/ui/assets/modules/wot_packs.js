// Web-of-Trust Curated Links & Offline `tantivy` Knowledge Packs (`v0.6.0`).

import { escapeHtml, safeHref } from "./utils.js";

export async function loadWotSummary() {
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

export async function renderWotKnowledgeSearch(q) {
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
        const href = /^https?:\/\//i.test(h.url)
          ? `<a href="${safeHref(h.url)}" target="_blank" rel="noopener noreferrer" style="font-weight:700;color:var(--emerald);text-decoration:none">${escapeHtml(h.title)} ↗</a>`
          : `<strong style="color:var(--emerald)">${escapeHtml(h.title)}</strong>`;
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

export function initWotPacks() {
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
}

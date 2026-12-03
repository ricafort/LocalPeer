//! 1-Click Static Channel Site Export (`localpeerd export-site` / Studio Customization).
//!
//! Why this exists (`artifacts/peertube_gap_closure_plan.md` Phase D):
//! Gives every LocalPeer creator a $0/month, Google-searchable static website (ready for free
//! GitHub Pages, Cloudflare Pages, or Netlify) with:
//! - Rich OpenGraph (`og:title`, `og:description`, `og:image`, `twitter:card`) social preview cards
//!   so sharing a link on X, Reddit, Discord, or iMessage renders a full video thumbnail card.
//! - `sitemap.xml` + clean Whisper transcript text for Google/Bing indexing.
//! - `rss.xml` (RSS 2.0) for RSS readers, podcast apps, and Fediverse bridges.
//! - `.nojekyll` + signed `.well-known/localpeer.json` for automatic Layer-2 channel verification.
//! - Instant HTML5 `<video>` playback when the creator configures a passive HTTPS R2/Blossom
//!   mirror OR opts into bundling small videos (`bundle_media_max_mb > 0`).
//!
//! Security boundary:
//! Strictly exports ONLY published public creations (`member_tier_key_id.is_none()`).
//! Never exports private keys, `LP_PASS1` passes, or encrypted members-only videos.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use localpeer_node::{LocalPeerNode, NodeError, ReplicaStore};
use localpeer_proto::{MediaKind, PaymentMethod, format_handle};
use serde::{Deserialize, Serialize};

/// Configuration for exporting a creator's channel to a standalone static website directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StaticSiteExportOptions {
    /// Destination directory where `index.html`, `watch/`, `thumbs/`, `rss.xml`, `sitemap.xml`,
    /// `.nojekyll`, and `.well-known/localpeer.json` will be written.
    pub output_dir: PathBuf,
    /// Optional canonical public HTTPS base URL (e.g. `https://ricafort.github.io/LocalPeer`
    /// or `https://videos.mychannel.com`) used for OpenGraph `og:image`, `sitemap.xml`, `rss.xml`,
    /// and signing `.well-known/localpeer.json`.
    pub public_base_url: Option<String>,
    /// Optional ceiling (in MiB) for bundling small video/audio files directly into `media/` so
    /// small clips play instantly on GitHub/Cloudflare Pages without an external R2/Blossom bucket.
    /// `0` disables local media bundling (default — uses creator's R2/Blossom mirror or P2P links).
    pub bundle_media_max_mb: u64,
    /// Optional creator-supplied `ads.txt` contents written ONLY to the exported static website
    /// root for creators hosting on their own custom domain (e.g., EthicalAds, Carbon Ads, or BYO
    /// AdSense). Never used in the native LocalPeer desktop app (`VISION_AND_PRD.md` §3.6).
    #[serde(default)]
    pub ads_txt: Option<String>,
    /// Optional creator-supplied HTML banner snippet (e.g., EthicalAds/Carbon Ads/sponsor block)
    /// rendered inside `<aside class="box byo-web-slot">` on exported static pages ONLY.
    #[serde(default)]
    pub web_banner_html: Option<String>,
}

/// Summary returned after exporting a static channel website.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StaticSiteExportReport {
    pub output_dir: String,
    pub public_base_url: Option<String>,
    pub pages_written: usize,
    pub thumbs_written: usize,
    pub captions_written: usize,
    pub media_bundled: usize,
    pub files: Vec<String>,
}

const STATIC_CSS: &str = r#"
:root{--bg:#070b14;--surface:#0f172a;--surface2:#162033;--border:#24324a;--text:#e2e8f0;--muted:#94a3b8;--cyan:#22d3ee;--emerald:#10b981;}
*{box-sizing:border-box;margin:0;padding:0;}
body{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Inter,Roboto,sans-serif;background:var(--bg);color:var(--text);line-height:1.6;padding:24px 16px 56px;}
.wrap{max-width:1060px;margin:0 auto;}
header{display:flex;justify-content:space-between;align-items:center;gap:14px;flex-wrap:wrap;padding-bottom:18px;border-bottom:1px solid var(--border);margin-bottom:24px;}
a{color:var(--cyan);text-decoration:none;}
a:hover{text-decoration:underline;}
.brand{font-size:21px;font-weight:800;color:var(--text);}
.btn{display:inline-block;padding:9px 16px;border-radius:10px;font-weight:700;font-size:13px;background:linear-gradient(135deg,var(--cyan),var(--emerald));color:#041019;}
.btn.sec{background:var(--surface2);color:var(--text);border:1px solid var(--border);}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(280px,1fr));gap:16px;}
.card{background:var(--surface);border:1px solid var(--border);border-radius:14px;overflow:hidden;display:flex;flex-direction:column;transition:border-color .15s;}
.card:hover{border-color:var(--cyan);text-decoration:none;}
.thumb{width:100%;aspect-ratio:16/9;background:#050912;object-fit:cover;display:block;}
.thumb-ph{width:100%;aspect-ratio:16/9;background:linear-gradient(135deg,#0b192f,#0f2c38);display:flex;align-items:center;justify-content:center;color:var(--cyan);font-weight:700;font-size:13px;}
.card-body{padding:14px;}
.card-title{font-weight:700;font-size:15px;color:var(--text);margin-bottom:5px;}
.muted{color:var(--muted);font-size:13px;}
video{width:100%;aspect-ratio:16/9;max-height:620px;background:#000;border-radius:12px;border:1px solid var(--border);display:block;}
video::cue{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;font-size:14px;line-height:1.35;color:#f8fafc;background-color:rgba(9,13,22,0.78);}
.poster-cta{position:relative;border-radius:14px;overflow:hidden;border:1px solid var(--border);background:#050912;}
.poster-cta img{width:100%;aspect-ratio:16/9;object-fit:cover;display:block;opacity:0.78;}
.poster-bar{padding:14px 16px;background:var(--surface);display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;}
.box{background:var(--surface);border:1px solid var(--border);border-radius:14px;padding:16px;margin-top:14px;}
.sponsor-card{background:rgba(16,185,129,0.08);border:1px solid rgba(16,185,129,0.35);border-radius:12px;padding:12px 14px;margin-top:10px;display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;}
.row{display:flex;gap:10px;flex-wrap:wrap;align-items:center;margin-top:10px;}
.chip{display:inline-block;padding:4px 10px;border-radius:8px;background:var(--surface2);border:1px solid var(--border);font-size:12px;color:var(--text);}
details{margin-top:12px;}
summary{cursor:pointer;font-weight:600;color:var(--cyan);font-size:13.5px;}
footer{margin-top:32px;padding-top:16px;border-top:1px solid var(--border);font-size:12.5px;color:var(--muted);display:flex;justify-content:space-between;flex-wrap:wrap;gap:10px;}
"#;

/// Export the node's own public channel catalog into a ready-to-host static website directory.
pub async fn export_static_channel_site(
    node: &LocalPeerNode,
    opts: StaticSiteExportOptions,
) -> Result<StaticSiteExportReport, NodeError> {
    let out = &opts.output_dir;
    let watch_dir = out.join("watch");
    let thumbs_dir = out.join("thumbs");
    let vtt_dir = out.join("vtt");
    let media_dir = out.join("media");
    let wk_dir = out.join(".well-known");

    for dir in [out, &watch_dir, &thumbs_dir, &vtt_dir, &wk_dir] {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| NodeError::Storage(format!("create export dir {}: {e}", dir.display())))?;
    }

    let clean_base = crate::activitypub::sanitize_public_base_url(opts.public_base_url.as_deref());

    // Optional Bring-Your-Own static website banner slot (ONLY rendered on the creator's own
    // exported public website; native P2P desktop app remains 100% ad-free & spyware-free).
    // Security note: this field is intentionally creator-authored raw HTML for self-hosted
    // sponsor/ad widgets (e.g., EthicalAds/Carbon) on the creator's own static domain; callers
    // MUST NEVER populate it from untrusted remote P2P payloads.
    let byo_banner_block = opts
        .web_banner_html
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| format!("<aside class=\"box byo-web-slot\" aria-label=\"Creator Web Slot\">{raw}</aside>"))
        .unwrap_or_default();

    let self_ch = node.channel_id();
    let ch_hex = self_ch.to_hex();
    let profile = node.store().get_channel_profile(&self_ch).await?.map(|e| e.payload);
    let display_name = profile
        .as_ref()
        .map(|p| p.display_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LocalPeer Channel".to_string());
    let channel_slug = profile
        .as_ref()
        .map(|p| p.slug.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "creator".to_string());
    let handle = format_handle(&channel_slug, &self_ch).unwrap_or_else(|_| "@creator".to_string());
    let bio = profile
        .as_ref()
        .map(|p| p.bio.clone())
        .unwrap_or_default();
    let first_mirror = profile
        .as_ref()
        .and_then(|p| p.blossom_mirrors.first())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|m| m.starts_with("https://"));

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut files_written = Vec::new();

    // 1. Write `.nojekyll` so GitHub Pages serves `.well-known/localpeer.json` cleanly.
    tokio::fs::write(out.join(".nojekyll"), b"")
        .await
        .map_err(|e| NodeError::Storage(format!("write .nojekyll: {e}")))?;
    files_written.push(".nojekyll".to_string());

    // 2. Write signed `.well-known/localpeer.json` for automatic Layer-2 verification.
    // Extract ONLY the pure hostname (dropping any GitHub Pages subpath like `/LocalPeer`)
    // so domain-verification proofs match DNS/TLS hostnames strictly.
    let domain_for_proof = clean_base
        .as_deref()
        .and_then(|u| reqwest::Url::parse(u).ok())
        .and_then(|parsed| parsed.host_str().map(str::to_string))
        .or_else(|| profile.as_ref().and_then(|p| p.vanity_domain.clone()))
        .unwrap_or_else(|| "yourdomain.com".to_string());
    if let Ok((_dns, _cbor, wk_json)) = node.generate_domain_verification_proof(&domain_for_proof) {
        tokio::fs::write(wk_dir.join("localpeer.json"), wk_json)
            .await
            .map_err(|e| NodeError::Storage(format!("write .well-known/localpeer.json: {e}")))?;
        files_written.push(".well-known/localpeer.json".to_string());
    }

    // 3. Collect all published PUBLIC (non-members-only) creations newest-first.
    let mut creations: Vec<_> = node
        .store()
        .list_creations(&self_ch)
        .await?
        .into_iter()
        .filter(|env| env.payload.member_tier_key_id.is_none())
        .collect();
    creations.sort_by_key(|a| std::cmp::Reverse(a.created_at));

    let bundle_limit_bytes = opts.bundle_media_max_mb.saturating_mul(1024 * 1024);
    let mut pages_written = 0usize;
    let mut thumbs_written = 0usize;
    let mut captions_written = 0usize;
    let mut media_bundled = 0usize;

    let mut home_cards_html = String::new();
    let mut rss_items_xml = String::new();
    let mut sitemap_urls_xml = String::new();

    let home_abs = abs_url(clean_base.as_deref(), "/");
    sitemap_urls_xml.push_str(&format!(
        "  <url><loc>{}</loc><priority>1.0</priority></url>\n",
        escape_html(&home_abs)
    ));

    let tip_buttons_html = build_tip_buttons_html(profile.as_ref());

    for env in &creations {
        let Some(first_rend) = env.payload.renditions.first() else {
            continue;
        };
        let safe_slug = sanitize_filename_slug(&env.payload.slug);
        if safe_slug.is_empty() {
            continue;
        }
        let blob_hex = first_rend.blob.to_hex();
        let title_esc = escape_html(&env.payload.title);
        let desc_esc = escape_html(&env.payload.description_md);
        let dur_label = env
            .payload
            .duration_ms
            .filter(|&ms| ms > 0)
            .map(format_duration)
            .unwrap_or_else(|| "Video".to_string());

        // Export thumbnail image if stored locally (bounded at 10 MiB).
        let mut thumb_rel: Option<String> = None;
        if let Some(tb) = env.payload.thumbnail_blob
            && let Ok(bytes) = node.read_blob_bytes(self_ch, tb, 10 * 1024 * 1024).await
            && !bytes.is_empty()
        {
            let ext = sniff_image_ext(&bytes);
            let fname = format!("{safe_slug}.{ext}");
            tokio::fs::write(thumbs_dir.join(&fname), &bytes)
                .await
                .map_err(|e| NodeError::Storage(format!("write thumb {fname}: {e}")))?;
            thumb_rel = Some(format!("thumbs/{fname}"));
            files_written.push(format!("thumbs/{fname}"));
            thumbs_written += 1;
        }

        // Export first WebVTT caption file + extract plain text for Google Search indexing (bounded at 2 MiB).
        let mut vtt_rel: Option<(String, String, String)> = None;
        let mut transcript_plain = String::new();
        if let Some(cap) = env.payload.captions.first()
            && let Ok(bytes) = node
                .read_blob_bytes(self_ch, cap.vtt_blob, 2 * 1024 * 1024)
                .await
            && let Ok(text) = String::from_utf8(bytes)
        {
            let fname = format!("{safe_slug}.vtt");
            tokio::fs::write(vtt_dir.join(&fname), text.as_bytes())
                .await
                .map_err(|e| NodeError::Storage(format!("write vtt {fname}: {e}")))?;
            let cap_label = if cap.label.trim().is_empty() {
                "Subtitles".to_string()
            } else {
                cap.label.clone()
            };
            let cap_lang = if cap.lang.trim().is_empty() {
                "en".to_string()
            } else {
                cap.lang.clone()
            };
            vtt_rel = Some((format!("vtt/{fname}"), cap_label, cap_lang));
            transcript_plain = strip_vtt_to_plain_text(&text);
            files_written.push(format!("vtt/{fname}"));
            captions_written += 1;
        }

        // Optionally bundle small media files locally for instant GitHub/Cloudflare Pages playback.
        let mut bundled_media_rel: Option<String> = None;
        if bundle_limit_bytes > 0
            && first_rend.byte_len <= bundle_limit_bytes
            && let Ok(bytes) = node
                .read_blob_bytes(self_ch, first_rend.blob, bundle_limit_bytes as usize)
                .await
            && (bytes.len() as u64) <= bundle_limit_bytes
        {
            tokio::fs::create_dir_all(&media_dir)
                .await
                .map_err(|e| NodeError::Storage(format!("create media dir: {e}")))?;
            let ext = sniff_media_ext(&first_rend.mime_type);
            let fname = format!("{safe_slug}.{ext}");
            tokio::fs::write(media_dir.join(&fname), &bytes)
                .await
                .map_err(|e| NodeError::Storage(format!("write media {fname}: {e}")))?;
            bundled_media_rel = Some(format!("media/{fname}"));
            files_written.push(format!("media/{fname}"));
            media_bundled += 1;
        }

        let launcher_url = match &first_mirror {
            Some(m) => format!(
                "https://ricafort.github.io/LocalPeer/#watch/{ch_hex}/{blob_hex}?m={}",
                percent_encode(m)
            ),
            None => format!("https://ricafort.github.io/LocalPeer/#watch/{ch_hex}/{blob_hex}"),
        };

        // Pick best instant HTML5 playback source: bundled file -> creator R2/Blossom mirror -> poster CTA.
        let direct_video_src = bundled_media_rel
            .as_deref()
            .map(|r| format!("../{r}"))
            .or_else(|| first_mirror.as_deref().map(|m| format!("{m}/{blob_hex}")));

        let track_tag = vtt_rel
            .as_ref()
            .map(|(r, label, lang)| {
                format!(
                    "<track kind=\"subtitles\" label=\"{}\" srclang=\"{}\" src=\"../{r}\" default />",
                    escape_html(label),
                    escape_html(lang),
                )
            })
            .unwrap_or_default();

        let player_html = if let Some(src) = direct_video_src {
            let poster_attr = thumb_rel
                .as_deref()
                .map(|r| format!(" poster=\"../{r}\""))
                .unwrap_or_default();
            match env.payload.kind {
                MediaKind::Audio => format!(
                    "<audio controls style=\"width:100%\" src=\"{}\"></audio>",
                    escape_html(&src)
                ),
                _ => format!(
                    "<video controls playsinline preload=\"metadata\"{poster_attr} src=\"{}\">{track_tag}</video>",
                    escape_html(&src)
                ),
            }
        } else {
            let poster_img = thumb_rel
                .as_deref()
                .map(|r| format!("<img src=\"../{r}\" alt=\"{title_esc}\" />"))
                .unwrap_or_else(|| "<div class=\"thumb-ph\">LocalPeer P2P Video</div>".to_string());
            format!(
                "<div class=\"poster-cta\">{poster_img}<div class=\"poster-bar\"><span class=\"muted\">Streams peer-to-peer with BLAKE3 verification (0% platform cut)</span><div class=\"row\" style=\"margin-top:0\"><a class=\"btn\" href=\"localpeer://watch/{ch_hex}/{blob_hex}\">Play in LocalPeer App</a><a class=\"btn sec\" href=\"{}\">Open Web Launcher</a></div></div></div>",
                escape_html(&launcher_url)
            )
        };

        // Chapters chips (clean SEO structure).
        let chapters_html = if env.payload.chapters.is_empty() {
            String::new()
        } else {
            let chips: String = env
                .payload
                .chapters
                .iter()
                .map(|c| {
                    format!(
                        "<span class=\"chip\">{} · {}</span>",
                        format_duration(c.start_ms),
                        escape_html(&c.title)
                    )
                })
                .collect();
            format!("<div class=\"row\" style=\"margin-top:12px\">{chips}</div>")
        };

        // Matching active 0%-cut sponsor cards for this creation.
        let active_sponsors = node
            .store()
            .active_sponsor_slots(&self_ch, &env.payload.slug, now_unix)
            .await
            .unwrap_or_default();
        let mut sponsors_html = String::new();
        for sp in &active_sponsors {
            if !sp.payload.cta_url.starts_with("https://") {
                continue;
            }
            let promo = sp
                .payload
                .promo_code
                .as_deref()
                .filter(|c| !c.trim().is_empty())
                .map(|c| format!(" · Code: <code>{}</code>", escape_html(c)))
                .unwrap_or_default();
            sponsors_html.push_str(&format!(
                "<div class=\"sponsor-card\"><div><strong>{}</strong> — {}{}</div><a class=\"btn\" href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">Visit Sponsor</a></div>",
                escape_html(&sp.payload.sponsor_name),
                escape_html(&sp.payload.cta_title),
                promo,
                escape_html(&sp.payload.cta_url)
            ));
        }

        let transcript_html = if transcript_plain.is_empty() {
            String::new()
        } else {
            format!(
                "<details><summary>Read Full Transcript</summary><p class=\"muted\" style=\"margin-top:8px;white-space:pre-wrap\">{}</p></details>",
                escape_html(&transcript_plain)
            )
        };

        let watch_rel = format!("watch/{safe_slug}.html");
        let watch_abs = abs_url(clean_base.as_deref(), &format!("/{watch_rel}"));
        // Inside `watch/{safe_slug}.html`, relative URLs resolve from `watch/`, so when no
        // `public_base_url` is configured use `{safe_slug}.html` and `../thumbs/...` instead of
        // `watch/{safe_slug}.html` (which would resolve to `watch/watch/...`).
        let watch_page_url = match clean_base.as_deref() {
            Some(_) => watch_abs.clone(),
            None => format!("{safe_slug}.html"),
        };
        let og_image_meta = match &thumb_rel {
            Some(r) => {
                let abs_img = match clean_base.as_deref() {
                    Some(_) => abs_url(clean_base.as_deref(), &format!("/{r}")),
                    None => format!("../{r}"),
                };
                let img_esc = escape_html(&abs_img);
                format!(
                    "<meta property=\"og:image\" content=\"{img_esc}\" />\n<meta name=\"twitter:card\" content=\"summary_large_image\" />\n<meta name=\"twitter:image\" content=\"{img_esc}\" />"
                )
            }
            None => "<meta name=\"twitter:card\" content=\"summary\" />".to_string(),
        };

        let creator_esc = escape_html(&display_name);
        let handle_esc = escape_html(&handle);
        let meta_desc = escape_html(&truncate_chars(&env.payload.description_md, 180));

        let watch_html = format!(
            r##"<!doctype html><html lang="en"><head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{title_esc} — {creator_esc}</title>
<meta name="description" content="{meta_desc}" />
<meta property="og:title" content="{title_esc}" />
<meta property="og:description" content="{meta_desc}" />
<meta property="og:type" content="video.other" />
<meta property="og:url" content="{watch_abs_esc}" />
<meta name="theme-color" content="#070b14" />
<meta name="apple-mobile-web-app-capable" content="yes" />
<link rel="manifest" href="../manifest.webmanifest" />
<link rel="icon" type="image/svg+xml" href="../icon.svg" />
<script>if("serviceWorker"in navigator){{navigator.serviceWorker.register("../sw.js").catch(()=>{{}});}}</script>
{og_image_meta}
<link rel="canonical" href="{watch_abs_esc}" />
<link rel="alternate" type="application/rss+xml" title="{creator_esc} RSS" href="../rss.xml" />
<style>{STATIC_CSS}</style></head><body><div class="wrap">
<header>
  <a class="brand" href="../index.html">← {creator_esc}</a>
  <div class="row" style="margin-top:0">
    <a class="btn" href="localpeer://watch/{ch_hex}/{blob_hex}">Open in LocalPeer P2P</a>
    <a class="btn sec" href="../rss.xml">RSS Feed</a>
  </div>
</header>
{player_html}
{chapters_html}
{sponsors_html}
<div class="box">
  <h1 style="font-size:21px;margin-bottom:6px">{title_esc}</h1>
  <div class="muted">{creator_esc} ({handle_esc}) · {dur_label} · BLAKE3: <code>{blob_hex}</code></div>
  <p style="margin-top:12px;white-space:pre-wrap">{desc_esc}</p>
  {tip_buttons_html}
  {transcript_html}
</div>
{byo_banner_block}
<footer>
  <span>Published with LocalPeer (MIT / Apache-2.0 · 0% platform cut)</span>
  <a href="{launcher_esc}">Open in LocalPeer Web Launcher</a>
</footer>
</div></body></html>"##,
            watch_abs_esc = escape_html(&watch_page_url),
            launcher_esc = escape_html(&launcher_url),
        );

        tokio::fs::write(watch_dir.join(format!("{safe_slug}.html")), watch_html)
            .await
            .map_err(|e| NodeError::Storage(format!("write {watch_rel}: {e}")))?;
        files_written.push(watch_rel.clone());
        pages_written += 1;

        // Add card to home gallery, RSS item, and sitemap entry.
        let card_thumb = match &thumb_rel {
            Some(r) => format!("<img class=\"thumb\" src=\"{r}\" alt=\"{title_esc}\" loading=\"lazy\" />"),
            None => "<div class=\"thumb-ph\">LocalPeer Video</div>".to_string(),
        };
        home_cards_html.push_str(&format!(
            "<a class=\"card\" href=\"{watch_rel}\">{card_thumb}<div class=\"card-body\"><div class=\"card-title\">{title_esc}</div><div class=\"muted\">{dur_label}</div></div></a>"
        ));

        rss_items_xml.push_str(&format!(
            "  <item>\n    <title>{title_esc}</title>\n    <link>{}</link>\n    <guid isPermaLink=\"false\">localpeer:{ch_hex}:{safe_slug}</guid>\n    <description>{meta_desc}</description>\n  </item>\n",
            escape_html(&watch_abs)
        ));

        sitemap_urls_xml.push_str(&format!(
            "  <url><loc>{}</loc><priority>0.8</priority></url>\n",
            escape_html(&watch_abs)
        ));
    }

    if home_cards_html.is_empty() {
        home_cards_html.push_str("<div class=\"box muted\">No public videos published yet.</div>");
    }

    let creator_esc = escape_html(&display_name);
    let handle_esc = escape_html(&handle);
    let bio_esc = escape_html(&bio);
    let rss_abs = abs_url(clean_base.as_deref(), "/rss.xml");

    let index_html = format!(
        r##"<!doctype html><html lang="en"><head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{creator_esc} ({handle_esc}) — Official LocalPeer Channel</title>
<meta name="description" content="{bio_esc}" />
<meta property="og:title" content="{creator_esc} ({handle_esc})" />
<meta property="og:description" content="{bio_esc}" />
<meta property="og:type" content="website" />
<meta property="og:url" content="{home_abs_esc}" />
<meta name="theme-color" content="#070b14" />
<meta name="apple-mobile-web-app-capable" content="yes" />
<link rel="manifest" href="manifest.webmanifest" />
<link rel="icon" type="image/svg+xml" href="icon.svg" />
<script>if("serviceWorker"in navigator){{navigator.serviceWorker.register("sw.js").catch(()=>{{}});}}</script>
<link rel="alternate" type="application/rss+xml" title="{creator_esc} RSS" href="{rss_abs_esc}" />
<style>{STATIC_CSS}</style></head><body><div class="wrap">
<header>
  <div>
    <div class="brand">{creator_esc}</div>
    <div class="muted">{handle_esc} · Sovereign LocalPeer Channel</div>
  </div>
  <div class="row" style="margin-top:0">
    <a class="btn" href="localpeer://channel/{ch_hex}">Subscribe in LocalPeer P2P</a>
    <a class="btn sec" href="rss.xml">RSS Feed</a>
  </div>
</header>
<p class="muted" style="margin-bottom:18px">{bio_esc}</p>
{tip_buttons_html}
<div class="grid" style="margin-top:16px">{home_cards_html}</div>
{byo_banner_block}
<footer>
  <span>Permanent ChannelId: <code>{ch_hex}</code></span>
  <span>Verify: <a href=".well-known/localpeer.json">/.well-known/localpeer.json</a> · <a href="sitemap.xml">sitemap.xml</a></span>
</footer>
</div></body></html>"##,
        home_abs_esc = escape_html(&home_abs),
        rss_abs_esc = escape_html(&rss_abs),
    );
    tokio::fs::write(out.join("index.html"), index_html)
        .await
        .map_err(|e| NodeError::Storage(format!("write index.html: {e}")))?;
    files_written.push("index.html".to_string());
    pages_written += 1;

    let rss_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\">\n<channel>\n  <title>{creator_esc}</title>\n  <link>{}</link>\n  <description>{bio_esc}</description>\n{rss_items_xml}</channel>\n</rss>\n",
        escape_html(&home_abs)
    );
    tokio::fs::write(out.join("rss.xml"), rss_xml)
        .await
        .map_err(|e| NodeError::Storage(format!("write rss.xml: {e}")))?;
    files_written.push("rss.xml".to_string());

    let sitemap_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n{sitemap_urls_xml}</urlset>\n"
    );
    tokio::fs::write(out.join("sitemap.xml"), sitemap_xml)
        .await
        .map_err(|e| NodeError::Storage(format!("write sitemap.xml: {e}")))?;
    files_written.push("sitemap.xml".to_string());

    // Optional creator-supplied `ads.txt` for custom-domain static hosting (omitted by default).
    if let Some(raw_ads_txt) = opts.ads_txt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let content = format!("{raw_ads_txt}\n");
        tokio::fs::write(out.join("ads.txt"), content)
            .await
            .map_err(|e| NodeError::Storage(format!("write ads.txt: {e}")))?;
        files_written.push("ads.txt".to_string());
    }

    // Emit installable Mobile PWA files (`manifest.webmanifest`, `icon.svg`, `sw.js`) so iPhone
    // and Android viewers can "Add to Home Screen" directly from GitHub/Cloudflare Pages.
    let short_name: String = display_name.chars().take(16).collect();
    let pwa_manifest = serde_json::json!({
        "name": format!("{display_name} — LocalPeer"),
        "short_name": short_name,
        "start_url": "./",
        "display": "standalone",
        "background_color": "#070b14",
        "theme_color": "#070b14",
        "icons": [
            {
                "src": "icon.svg",
                "sizes": "any",
                "type": "image/svg+xml",
                "purpose": "any maskable"
            }
        ]
    });
    tokio::fs::write(
        out.join("manifest.webmanifest"),
        serde_json::to_string_pretty(&pwa_manifest).unwrap_or_default(),
    )
    .await
    .map_err(|e| NodeError::Storage(format!("write manifest.webmanifest: {e}")))?;
    files_written.push("manifest.webmanifest".to_string());

    tokio::fs::write(out.join("icon.svg"), crate::public_web::PWA_ICON_SVG)
        .await
        .map_err(|e| NodeError::Storage(format!("write icon.svg: {e}")))?;
    files_written.push("icon.svg".to_string());

    tokio::fs::write(out.join("sw.js"), crate::public_web::PWA_SERVICE_WORKER_JS)
        .await
        .map_err(|e| NodeError::Storage(format!("write sw.js: {e}")))?;
    files_written.push("sw.js".to_string());

    // Emit static read-only Fediverse / PeerTube / Mastodon discovery documents
    // (`.well-known/webfinger`, `ap/actor.json`, `ap/outbox.json`) so Fediverse users
    // can discover and share this static channel without any central backend server.
    let ap_dir = out.join("ap");
    tokio::fs::create_dir_all(&ap_dir)
        .await
        .map_err(|e| NodeError::Storage(format!("create ap export dir: {e}")))?;
    let profile_env = node.store().get_channel_profile(&self_ch).await?;
    let webfinger_jrd =
        crate::activitypub::build_webfinger_jrd(&channel_slug, clean_base.as_deref());
    tokio::fs::write(
        wk_dir.join("webfinger"),
        serde_json::to_string_pretty(&webfinger_jrd).unwrap_or_default(),
    )
    .await
    .map_err(|e| NodeError::Storage(format!("write .well-known/webfinger: {e}")))?;
    files_written.push(".well-known/webfinger".to_string());

    let actor_json = crate::activitypub::build_actor_json(
        &self_ch,
        profile_env.as_ref(),
        clean_base.as_deref(),
        None,
    );
    tokio::fs::write(
        ap_dir.join("actor.json"),
        serde_json::to_string_pretty(&actor_json).unwrap_or_default(),
    )
    .await
    .map_err(|e| NodeError::Storage(format!("write ap/actor.json: {e}")))?;
    files_written.push("ap/actor.json".to_string());

    let ap_primary_mirror = profile_env
        .as_ref()
        .and_then(|p| p.payload.blossom_mirrors.first())
        .map(|m| m.trim().trim_end_matches('/').to_string())
        .filter(|m| m.starts_with("https://") || m.starts_with("http://"));

    let ap_items: Vec<crate::activitypub::ApOutboxItem> = creations
        .iter()
        .filter_map(|env| {
            let safe_slug = sanitize_filename_slug(&env.payload.slug);
            let watch_url = abs_url(clean_base.as_deref(), &format!("/watch/{safe_slug}.html"));
            let media_url = ap_primary_mirror.as_deref().and_then(|m| {
                env.payload
                    .renditions
                    .first()
                    .map(|r| format!("{m}/{}", r.blob.to_hex()))
            });
            crate::activitypub::outbox_item_from_creation(
                &self_ch,
                &env.payload,
                watch_url,
                None,
                media_url,
            )
        })
        .collect();
    let outbox_json = crate::activitypub::build_outbox_json(clean_base.as_deref(), &ap_items);
    tokio::fs::write(
        ap_dir.join("outbox.json"),
        serde_json::to_string_pretty(&outbox_json).unwrap_or_default(),
    )
    .await
    .map_err(|e| NodeError::Storage(format!("write ap/outbox.json: {e}")))?;
    files_written.push("ap/outbox.json".to_string());

    // Also emit individual ActivityPub `Note` documents (`ap/items/{safe_slug}.json`) for
    // static-host Fediverse inspection without leaking any members-only items.
    if !ap_items.is_empty() {
        let ap_items_dir = ap_dir.join("items");
        tokio::fs::create_dir_all(&ap_items_dir)
            .await
            .map_err(|e| NodeError::Storage(format!("create ap/items export dir: {e}")))?;
        for it in &ap_items {
            let safe = sanitize_filename_slug(&it.slug);
            if safe.is_empty() {
                continue;
            }
            let note_json =
                crate::activitypub::build_note_object_json(clean_base.as_deref(), it, true);
            let rel_name = format!("ap/items/{safe}.json");
            tokio::fs::write(
                ap_items_dir.join(format!("{safe}.json")),
                serde_json::to_string_pretty(&note_json).unwrap_or_default(),
            )
            .await
            .map_err(|e| NodeError::Storage(format!("write {rel_name}: {e}")))?;
            files_written.push(rel_name);
        }
    }

    Ok(StaticSiteExportReport {
        output_dir: out.to_string_lossy().into_owned(),
        public_base_url: clean_base,
        pages_written,
        thumbs_written,
        captions_written,
        media_bundled,
        files: files_written,
    })
}

fn build_tip_buttons_html(profile: Option<&localpeer_proto::ChannelProfile>) -> String {
    let Some(p) = profile else {
        return String::new();
    };
    let mut links = String::new();
    for pm in &p.payment_links {
        if let PaymentMethod::FiatLink { label, url } = pm
            && url.starts_with("https://")
        {
            links.push_str(&format!(
                "<a class=\"btn sec\" href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">♥ {} (0% Cut)</a>",
                escape_html(url),
                escape_html(label)
            ));
        }
    }
    if links.is_empty() {
        String::new()
    } else {
        format!("<div class=\"row\" style=\"margin-top:12px\">{links}</div>")
    }
}

fn sanitize_filename_slug(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(80)
        .collect()
}

fn sniff_image_ext(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "jpg"
    }
}

fn sniff_media_ext(mime: &str) -> &'static str {
    let low = mime.to_ascii_lowercase();
    if low.contains("webm") {
        "webm"
    } else if low.contains("audio/mpeg") || low.contains("mp3") {
        "mp3"
    } else if low.contains("ogg") {
        "ogg"
    } else {
        "mp4"
    }
}

fn strip_vtt_to_plain_text(vtt: &str) -> String {
    let mut lines = Vec::new();
    for raw in vtt.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.eq_ignore_ascii_case("WEBVTT")
            || line.contains("-->")
            || line.chars().all(|c| c.is_ascii_digit())
        {
            continue;
        }
        lines.push(line);
    }
    lines.join(" ")
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut out: String = flat.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn abs_url(base: Option<&str>, path: &str) -> String {
    match base {
        Some(b) => format!("{b}{path}"),
        None => path.trim_start_matches('/').to_string(),
    }
}

fn format_duration(ms: u64) -> String {
    let total = ms / 1000;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 12);
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

/// Hard bounds on static-site zip packaging so symlinks or oversized directories cannot exhaust
/// host memory or exfiltrate files outside the exported static site directory.
const MAX_EXPORT_ZIP_DEPTH: usize = 16;
const MAX_EXPORT_ZIP_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

/// Package an exported static site directory into an in-memory `.zip` archive so Studio users
/// can click **Download Ready-to-Host .zip** directly in the browser!
pub fn zip_directory_to_bytes(root: &Path) -> Result<Vec<u8>, NodeError> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut total_bytes = 0u64;
        add_dir_recursive(&mut zip, root, root, options, 0, &mut total_bytes)?;
        zip.finish()
            .map_err(|e| NodeError::Storage(format!("finish static site zip: {e}")))?;
    }
    Ok(cursor.into_inner())
}

fn add_dir_recursive<W: std::io::Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    root: &Path,
    current: &Path,
    options: zip::write::SimpleFileOptions,
    depth: usize,
    total_bytes: &mut u64,
) -> Result<(), NodeError> {
    if depth > MAX_EXPORT_ZIP_DEPTH {
        return Err(NodeError::Storage(format!(
            "static site export directory nesting exceeded max depth {MAX_EXPORT_ZIP_DEPTH}"
        )));
    }
    let entries = std::fs::read_dir(current)
        .map_err(|e| NodeError::Storage(format!("read_dir {}: {e}", current.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| NodeError::Storage(format!("dir entry: {e}")))?;
        let path = entry.path();
        // Use `symlink_metadata` so symlinks inside the export directory are never followed
        // (prevents directory-loop recursion or archiving files outside `root`).
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| NodeError::Storage(format!("metadata {}: {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            add_dir_recursive(zip, root, &path, options, depth + 1, total_bytes)?;
        } else if meta.is_file() {
            let next_total = total_bytes.saturating_add(meta.len());
            if next_total > MAX_EXPORT_ZIP_TOTAL_BYTES {
                return Err(NodeError::Storage(format!(
                    "static site zip exceeds {MAX_EXPORT_ZIP_TOTAL_BYTES} byte safety cap"
                )));
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|e| NodeError::Storage(format!("strip_prefix: {e}")))?;
            // Always use forward slashes inside `.zip` archives for cross-OS portability.
            let name = rel.to_string_lossy().replace('\\', "/");
            zip.start_file(&name, options)
                .map_err(|e| NodeError::Storage(format!("zip start_file {name}: {e}")))?;
            let mut file = std::fs::File::open(&path)
                .map_err(|e| NodeError::Storage(format!("open {}: {e}", path.display())))?;
            let copied = std::io::copy(&mut file, zip)
                .map_err(|e| NodeError::Storage(format!("zip write {name}: {e}")))?;
            *total_bytes = total_bytes.saturating_add(copied);
            if *total_bytes > MAX_EXPORT_ZIP_TOTAL_BYTES {
                return Err(NodeError::Storage(format!(
                    "static site zip exceeds {MAX_EXPORT_ZIP_TOTAL_BYTES} byte safety cap"
                )));
            }
        }
    }
    Ok(())
}

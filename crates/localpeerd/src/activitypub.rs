//! Clean-room read-only W3C ActivityPub & RFC 7033 WebFinger discovery bridge.
//!
//! Why this exists ("Bridge, Not Rival" with PeerTube & the Fediverse):
//! Rather than treating PeerTube or Mastodon as rivals, LocalPeer exposes lightweight,
//! zero-database, read-only Fediverse discovery documents (`/.well-known/webfinger`,
//! `/ap/actor.json`, `/ap/outbox.json`) on both `localpeerd --public-web` and 1-click
//! Static Channel Site Exports. Mastodon, PeerTube, and Fediverse clients can discover,
//! index, and link directly to LocalPeer channels while creators keep 100% Ed25519 key
//! sovereignty and zero-ops P2P delivery.
//!
//! Security & license boundary:
//! - 100% clean-room `MIT OR Apache-2.0` implementation of W3C ActivityPub + RFC 7033 JRD.
//! - Strictly read-only: exposes ONLY published public creations (`member_tier_key_id.is_none()`).
//!   Never exposes members-only blobs, private keys, or Studio routes.

use localpeer_proto::{ChannelId, ChannelProfile, CreationManifest, SignedEnvelope, format_handle};
use serde_json::{Value, json};

/// Compact public item projection shared by `--public-web` and `static_export`.
pub(crate) struct ApOutboxItem {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub published_unix: u64,
    pub watch_url: String,
    pub localpeer_uri: String,
    pub thumb_url: Option<String>,
    pub media_url: Option<String>,
    pub media_mime: Option<String>,
    pub tags: Vec<String>,
}

/// Extract host (plus optional non-default port) from a public base URL for RFC 7033 `acct:slug@host`.
pub(crate) fn extract_host(public_base_url: Option<&str>) -> String {
    if let Some(raw) = public_base_url
        && let Ok(parsed) = reqwest::Url::parse(raw.trim())
        && let Some(host) = parsed.host_str()
    {
        return match parsed.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        };
    }
    "localpeer.local".to_string()
}

/// Build an RFC 7033 WebFinger JSON Resource Descriptor (`application/jrd+json`).
pub(crate) fn build_webfinger_jrd(
    slug: &str,
    public_base_url: Option<&str>,
) -> Value {
    let base = clean_base(public_base_url);
    let host = extract_host(public_base_url);
    let acct = format!("acct:{slug}@{host}");
    let actor_url = join_base(&base, "/ap/actor.json");
    let home_url = join_base(&base, "/");

    json!({
        "subject": acct,
        "aliases": [home_url, actor_url],
        "links": [
            {
                "rel": "self",
                "type": "application/activity+json",
                "href": actor_url
            },
            {
                "rel": "http://webfinger.net/rel/profile-page",
                "type": "text/html",
                "href": home_url
            }
        ]
    })
}

/// Build a W3C ActivityPub `Person` actor document (`/ap/actor.json`) with LocalPeer Ed25519
/// identity fields rendered cleanly in Mastodon/PeerTube profile metadata tables.
pub(crate) fn build_actor_json(
    channel_id: &ChannelId,
    profile: Option<&SignedEnvelope<ChannelProfile>>,
    public_base_url: Option<&str>,
    icon_url: Option<&str>,
) -> Value {
    let base = clean_base(public_base_url);
    let slug = profile
        .map(|p| p.payload.slug.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("creator");
    let display_name = profile
        .map(|p| p.payload.display_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("LocalPeer Creator");
    let bio = profile
        .map(|p| p.payload.bio.as_str())
        .unwrap_or("Sovereign zero-server P2P video creator on LocalPeer.");
    let handle = format_handle(slug, channel_id).unwrap_or_else(|_| format!("@{slug}"));
    let ch_hex = channel_id.to_hex();

    let actor_url = join_base(&base, "/ap/actor.json");
    let outbox_url = join_base(&base, "/ap/outbox.json");
    let home_url = join_base(&base, "/");
    let icon_href = icon_url
        .map(str::to_string)
        .unwrap_or_else(|| join_base(&base, "/icon.svg"));

    json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            {
                "PropertyValue": "http://schema.org#PropertyValue",
                "value": "http://schema.org#value",
                "discoverable": "http://joinmastodon.org/ns#discoverable",
                "indexable": "http://joinmastodon.org/ns#indexable"
            }
        ],
        "id": actor_url,
        "type": "Person",
        "preferredUsername": slug,
        "name": display_name,
        "summary": format!("<p>{}</p>", escape_html_basic(bio)),
        "url": home_url,
        "outbox": outbox_url,
        "discoverable": true,
        "indexable": true,
        "icon": {
            "type": "Image",
            "mediaType": if icon_href.ends_with(".svg") { "image/svg+xml" } else { "image/jpeg" },
            "url": icon_href
        },
        "attachment": [
            {
                "type": "PropertyValue",
                "name": "LocalPeer Handle",
                "value": format!("localpeer:{handle}")
            },
            {
                "type": "PropertyValue",
                "name": "Ed25519 ChannelId",
                "value": ch_hex
            }
        ]
    })
}

/// Build a single W3C ActivityPub `Note` object document (`/ap/items/{slug}`) so Mastodon,
/// PeerTube, and Fediverse resolvers dereferencing `outbox.orderedItems[*].object.id` get a
/// valid ActivityStreams `Note` instead of a 404.
pub(crate) fn build_note_object_json(
    public_base_url: Option<&str>,
    it: &ApOutboxItem,
    include_context: bool,
) -> Value {
    let base = clean_base(public_base_url);
    let actor_url = join_base(&base, "/ap/actor.json");
    let published = format_rfc3339_utc(it.published_unix);
    let note_id = join_base(&base, &format!("/ap/items/{}", it.slug));

    let mut attachments = Vec::new();
    if let Some(ref thumb) = it.thumb_url {
        attachments.push(json!({
            "type": "Image",
            "name": it.title,
            "url": thumb
        }));
    }
    if let Some(ref media) = it.media_url {
        attachments.push(json!({
            "type": "Document",
            "mediaType": it.media_mime.as_deref().unwrap_or("video/mp4"),
            "name": it.title,
            "url": media
        }));
    }

    let tags: Vec<Value> = it
        .tags
        .iter()
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            let clean = t.trim().trim_start_matches('#');
            json!({
                "type": "Hashtag",
                "href": join_base(&base, &format!("/?tag={clean}")),
                "name": format!("#{clean}")
            })
        })
        .collect();

    let summary_snippet = if it.summary.trim().is_empty() {
        String::new()
    } else {
        format!("<p>{}</p>", escape_html_basic(&it.summary))
    };
    let content = format!(
        "<p><strong>{}</strong></p>{summary_snippet}<p>Watch: <a href=\"{}\">{}</a> · P2P: <code>{}</code></p>",
        escape_html_basic(&it.title),
        escape_html_basic(&it.watch_url),
        escape_html_basic(&it.watch_url),
        escape_html_basic(&it.localpeer_uri),
    );

    if include_context {
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": note_id,
            "type": "Note",
            "published": published,
            "attributedTo": actor_url,
            "to": ["https://www.w3.org/ns/activitystreams#Public"],
            "url": it.watch_url,
            "content": content,
            "attachment": attachments,
            "tag": tags
        })
    } else {
        json!({
            "id": note_id,
            "type": "Note",
            "published": published,
            "attributedTo": actor_url,
            "to": ["https://www.w3.org/ns/activitystreams#Public"],
            "url": it.watch_url,
            "content": content,
            "attachment": attachments,
            "tag": tags
        })
    }
}

/// Build a W3C ActivityPub `OrderedCollection` outbox (`/ap/outbox.json`) listing public videos.
pub(crate) fn build_outbox_json(
    public_base_url: Option<&str>,
    items: &[ApOutboxItem],
) -> Value {
    let base = clean_base(public_base_url);
    let actor_url = join_base(&base, "/ap/actor.json");
    let outbox_url = join_base(&base, "/ap/outbox.json");

    let ordered_items: Vec<Value> = items
        .iter()
        .map(|it| {
            let published = format_rfc3339_utc(it.published_unix);
            let note_id = join_base(&base, &format!("/ap/items/{}", it.slug));
            let create_id = format!("{note_id}#create");
            let note_obj = build_note_object_json(public_base_url, it, false);

            json!({
                "id": create_id,
                "type": "Create",
                "actor": actor_url,
                "published": published,
                "to": ["https://www.w3.org/ns/activitystreams#Public"],
                "object": note_obj
            })
        })
        .collect();

    json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": outbox_url,
        "type": "OrderedCollection",
        "totalItems": ordered_items.len(),
        "orderedItems": ordered_items
    })
}

/// Helper to build an `ApOutboxItem` from a public `CreationManifest` (returns `None` for
/// members-only encrypted creations so private content can never leak into Fediverse outboxes).
pub(crate) fn outbox_item_from_creation(
    creator: &ChannelId,
    manifest: &CreationManifest,
    watch_url: String,
    thumb_url: Option<String>,
    media_url: Option<String>,
) -> Option<ApOutboxItem> {
    if manifest.member_tier_key_id.is_some() {
        return None;
    }
    let first = manifest.renditions.first()?;
    let localpeer_uri = format!(
        "localpeer://watch/{}/{}",
        creator.to_hex(),
        first.blob.to_hex()
    );
    Some(ApOutboxItem {
        slug: manifest.slug.clone(),
        title: manifest.title.clone(),
        summary: manifest.description_md.chars().take(280).collect(),
        published_unix: manifest.published_at,
        watch_url,
        localpeer_uri,
        thumb_url,
        media_url,
        media_mime: Some(first.mime_type.clone()),
        tags: manifest.tags.clone(),
    })
}

/// Strictly validates an optional `public_base_url` (`http://` or `https://`, valid host,
/// no embedded credentials, no quotes/angle-brackets/whitespace/query/fragment) so untrusted or
/// misconfigured CLI/env values can never inject HTML attributes or malformed URLs.
pub(crate) fn sanitize_public_base_url(public_base_url: Option<&str>) -> Option<String> {
    let raw = public_base_url?.trim().trim_end_matches('/');
    if raw.is_empty()
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
    {
        return None;
    }
    let parsed = reqwest::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    Some(parsed.as_str().trim_end_matches('/').to_string())
}

fn clean_base(public_base_url: Option<&str>) -> String {
    sanitize_public_base_url(public_base_url).unwrap_or_default()
}

fn join_base(base: &str, path: &str) -> String {
    if base.is_empty() {
        path.to_string()
    } else {
        format!("{base}{path}")
    }
}

fn escape_html_basic(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Formats Unix seconds into ISO-8601 / RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`) with zero extra deps.
fn format_rfc3339_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

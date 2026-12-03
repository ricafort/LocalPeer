//! Unauthenticated public Atom XML RSS poller (zero cookies, zero Google login).

use std::net::IpAddr;
use std::time::Duration;

use crate::subscriptions::unescape_xml;
use crate::{AtomFeedItem, BridgeError, RssPoller};

/// Hard ceiling (4 MiB) on an inbound Atom XML feed body so a rogue server cannot OOM the poller.
const MAX_ATOM_FEED_BYTES: usize = 4 * 1024 * 1024;

/// Cookie-free HTTP poller for public Atom XML channel feeds (tested offline via `mock-youtube`).
#[derive(Clone, Debug)]
pub struct UnauthenticatedAtomPoller {
    client: reqwest::Client,
}

impl Default for UnauthenticatedAtomPoller {
    fn default() -> Self {
        Self::new()
    }
}

impl UnauthenticatedAtomPoller {
    /// Construct a strictly unauthenticated HTTP client (no cookies, no Google credentials,
    /// no redirects, bounded timeouts).
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent("LocalPeer-RSS/0.1")
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .expect("build reqwest client");
        Self { client }
    }
}

fn validate_feed_url(feed_url: &str) -> Result<reqwest::Url, BridgeError> {
    let parsed = reqwest::Url::parse(feed_url.trim())
        .map_err(|e| BridgeError::InvalidFormat(format!("invalid feed URL: {e}")))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(BridgeError::InvalidFormat(format!(
                "unsupported feed URL scheme '{other}'"
            )));
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(BridgeError::InvalidFormat(
            "feed URL must not contain embedded credentials".to_string(),
        ));
    }
    if let Some(host) = parsed.host_str()
        && let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>()
    {
        // Block private LAN & cloud metadata SSRF (`169.254.0.0/16`, `10/8`, `192.168/16`, etc.)
        // while keeping `127.0.0.1` / `::1` allowed for offline `mock-youtube` testing.
        let blocked = match ip {
            IpAddr::V4(v4) => {
                !v4.is_loopback()
                    && (v4.is_private()
                        || v4.is_link_local()
                        || v4.is_unspecified()
                        || v4.is_multicast()
                        || v4.octets()[0] == 0)
            }
            IpAddr::V6(v6) => {
                !v6.is_loopback()
                    && (v6.is_unspecified()
                        || v6.is_multicast()
                        || (v6.segments()[0] & 0xffc0) == 0xfe80
                        || (v6.segments()[0] & 0xfe00) == 0xfc00)
            }
        };
        if blocked {
            return Err(BridgeError::InvalidFormat(format!(
                "blocked non-public RSS feed IP {ip}"
            )));
        }
    }
    Ok(parsed)
}

impl RssPoller for UnauthenticatedAtomPoller {
    async fn poll_atom_feed(&self, feed_url: &str) -> Result<Vec<AtomFeedItem>, BridgeError> {
        let parsed = validate_feed_url(feed_url)?;
        let mut resp = self
            .client
            .get(parsed)
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("fetch atom feed: {e}")))?;
        if !resp.status().is_success() {
            return Err(BridgeError::Http(format!(
                "atom feed returned HTTP {}",
                resp.status()
            )));
        }
        let mut raw = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| BridgeError::Http(format!("read atom body: {e}")))?
        {
            if raw.len().saturating_add(chunk.len()) > MAX_ATOM_FEED_BYTES {
                return Err(BridgeError::Http(format!(
                    "atom feed body exceeded {MAX_ATOM_FEED_BYTES} byte safety cap"
                )));
            }
            raw.extend_from_slice(&chunk);
        }
        let xml = String::from_utf8(raw)
            .map_err(|e| BridgeError::InvalidFormat(format!("atom feed invalid UTF-8: {e}")))?;
        parse_atom_xml(&xml)
    }
}

/// Parses YouTube-compatible Atom XML `<entry>` records cleanly with zero external XML deps,
/// supporting attributes on `<entry ...>` / `<title ...>` and `<![CDATA[...]]>` payloads (`W2-P1-7`).
pub fn parse_atom_xml(xml: &str) -> Result<Vec<AtomFeedItem>, BridgeError> {
    let mut items = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<entry") {
        let after_tag = &rest[start + "<entry".len()..];
        let Some(first_ch) = after_tag.chars().next() else {
            break;
        };
        if !matches!(first_ch, '>' | ' ' | '\t' | '\r' | '\n') {
            rest = after_tag;
            continue;
        }
        let Some(open_end) = after_tag.find('>') else {
            break;
        };
        let after = &after_tag[open_end + 1..];
        let Some(end) = after.find("</entry>") else {
            break;
        };
        let block = &after[..end];
        rest = &after[end + "</entry>".len()..];

        let video_id = extract_tag_text(block, "yt:videoId").unwrap_or_default();
        let channel_id = extract_tag_text(block, "yt:channelId").unwrap_or_default();
        let title = extract_tag_text(block, "title").unwrap_or_default();
        let published_rfc3339 = extract_tag_text(block, "published").unwrap_or_default();
        let watch_url = extract_link_href(block)
            .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={video_id}"));

        if !video_id.is_empty() {
            items.push(AtomFeedItem {
                video_id,
                channel_id,
                title,
                watch_url,
                published_rfc3339,
            });
        }
    }
    Ok(items)
}

fn extract_tag_text(block: &str, tag: &str) -> Option<String> {
    let prefix = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut cursor = block;
    while let Some(pos) = cursor.find(&prefix) {
        let after = &cursor[pos + prefix.len()..];
        let next_ch = after.chars().next()?;
        if !matches!(next_ch, '>' | ' ' | '\t' | '\r' | '\n') {
            cursor = after;
            continue;
        }
        let open_end = after.find('>')?;
        let content_start = &after[open_end + 1..];
        let end = content_start.find(&close)?;
        let raw = content_start[..end].trim();
        // Unwrap `<![CDATA[...]]>` without double-unescaping entity-like sequences inside CDATA.
        if let Some(cdata) = raw
            .strip_prefix("<![CDATA[")
            .and_then(|s| s.strip_suffix("]]>"))
        {
            return Some(cdata.trim().to_string());
        }
        return Some(unescape_xml(raw));
    }
    None
}

fn extract_link_href(block: &str) -> Option<String> {
    let pos = block.find("<link")?;
    let after = &block[pos..];
    let end = after.find('>')?;
    let tag = &after[..end];
    if let Some(idx) = tag.find("href=\"") {
        let rest = &tag[idx + "href=\"".len()..];
        let href_end = rest.find('"')?;
        return Some(unescape_xml(&rest[..href_end]));
    }
    if let Some(idx) = tag.find("href='") {
        let rest = &tag[idx + "href='".len()..];
        let href_end = rest.find('\'')?;
        return Some(unescape_xml(&rest[..href_end]));
    }
    None
}

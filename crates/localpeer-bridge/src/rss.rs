//! Unauthenticated public Atom XML RSS poller (zero cookies, zero Google login).

use crate::subscriptions::unescape_xml;
use crate::{AtomFeedItem, BridgeError, RssPoller};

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
    /// Construct a strictly unauthenticated HTTP client (no cookies, no Google credentials).
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent("LocalPeer-RSS/0.1")
            .build()
            .expect("build reqwest client");
        Self { client }
    }
}

impl RssPoller for UnauthenticatedAtomPoller {
    async fn poll_atom_feed(&self, feed_url: &str) -> Result<Vec<AtomFeedItem>, BridgeError> {
        let resp = self
            .client
            .get(feed_url)
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("fetch atom feed: {e}")))?;
        if !resp.status().is_success() {
            return Err(BridgeError::Http(format!(
                "atom feed returned HTTP {}",
                resp.status()
            )));
        }
        let xml = resp
            .text()
            .await
            .map_err(|e| BridgeError::Http(format!("read atom body: {e}")))?;
        parse_atom_xml(&xml)
    }
}

/// Parses YouTube-compatible Atom XML `<entry>` records cleanly with zero external XML deps.
pub fn parse_atom_xml(xml: &str) -> Result<Vec<AtomFeedItem>, BridgeError> {
    let mut items = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<entry>") {
        let after = &rest[start + "<entry>".len()..];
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
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)?;
    Some(unescape_xml(block[start..start + end].trim()))
}

fn extract_link_href(block: &str) -> Option<String> {
    let pos = block.find("<link")?;
    let after = &block[pos..];
    let end = after.find('>')?;
    let tag = &after[..end];
    let href_pos = tag.find("href=\"")? + "href=\"".len();
    let rest = &tag[href_pos..];
    let href_end = rest.find('"')?;
    Some(unescape_xml(&rest[..href_end]))
}

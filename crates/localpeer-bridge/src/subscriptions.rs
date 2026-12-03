//! Offline subscription importers (Takeout CSV, NewPipe JSON, FreeTube NDJSON, OPML)
//! and Lifeboat Link bio parser.

use serde::Deserialize;

use crate::{BridgeError, ImportedSubscription, SubscriptionImporter};

/// Auto-detects and parses subscriptions from Takeout CSV, NewPipe JSON, FreeTube NDJSON, or OPML.
#[derive(Clone, Debug, Default)]
pub struct UniversalSubscriptionImporter;

impl UniversalSubscriptionImporter {
    /// Create a new offline subscription importer.
    pub fn new() -> Self {
        Self
    }
}

impl SubscriptionImporter for UniversalSubscriptionImporter {
    fn import_subscriptions(&self, data: &[u8]) -> Result<Vec<ImportedSubscription>, BridgeError> {
        let text = std::str::from_utf8(data)
            .map_err(|e| BridgeError::InvalidFormat(format!("invalid UTF-8: {e}")))?;
        let trimmed = text.trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        if trimmed.starts_with('<') {
            parse_opml(trimmed)
        } else if trimmed.starts_with('{') {
            // Distinguish single-object NewPipe JSON from newline-delimited FreeTube `.db`/`.ndjson`.
            if let Ok(newpipe) = parse_newpipe_json(trimmed)
                && !newpipe.is_empty()
            {
                return Ok(newpipe);
            }
            parse_freetube_ndjson(trimmed)
        } else {
            parse_takeout_csv(data)
        }
    }
}

/// Parses Google Takeout `subscriptions.csv` (`Channel Id,Channel Url,Channel Title`).
pub fn parse_takeout_csv(data: &[u8]) -> Result<Vec<ImportedSubscription>, BridgeError> {
    let text = std::str::from_utf8(data)
        .map_err(|e| BridgeError::InvalidFormat(format!("csv UTF-8: {e}")))?;
    let mut subs = Vec::new();

    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols = split_csv_line(trimmed);
        if idx == 0 && cols.first().is_some_and(|c| c.eq_ignore_ascii_case("channel id")) {
            continue;
        }
        if cols.len() < 3 {
            continue;
        }
        let channel_id = cols[0].trim().to_string();
        let title = cols[2].trim().to_string();
        if channel_id.is_empty() {
            continue;
        }
        subs.push(ImportedSubscription {
            feed_url: Some(format!(
                "https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}"
            )),
            external_channel_id: channel_id,
            title,
            linked_localpeer_channel: None,
        });
    }
    Ok(subs)
}

#[derive(Deserialize)]
struct NewPipeExport {
    subscriptions: Vec<NewPipeSub>,
}

#[derive(Deserialize)]
struct NewPipeSub {
    url: String,
    name: String,
}

/// Parses NewPipe `newpipe-subscriptions-*.json` exports.
pub fn parse_newpipe_json(text: &str) -> Result<Vec<ImportedSubscription>, BridgeError> {
    let parsed: NewPipeExport = serde_json::from_str(text)
        .map_err(|e| BridgeError::InvalidFormat(format!("newpipe json: {e}")))?;
    let mut out = Vec::with_capacity(parsed.subscriptions.len());
    for sub in parsed.subscriptions {
        let cid = extract_uc_id_from_url(&sub.url).unwrap_or_else(|| sub.url.clone());
        let feed_url = if cid.starts_with("UC") {
            Some(format!(
                "https://www.youtube.com/feeds/videos.xml?channel_id={cid}"
            ))
        } else {
            None
        };
        out.push(ImportedSubscription {
            external_channel_id: cid,
            title: sub.name,
            feed_url,
            linked_localpeer_channel: None,
        });
    }
    Ok(out)
}

#[derive(Deserialize)]
struct FreeTubeProfileLine {
    #[serde(default)]
    subscriptions: Vec<FreeTubeSub>,
}

#[derive(Deserialize)]
struct FreeTubeSub {
    id: String,
    name: String,
}

/// Parses FreeTube `.db` / `.ndjson` profile exports (one JSON profile per line).
pub fn parse_freetube_ndjson(text: &str) -> Result<Vec<ImportedSubscription>, BridgeError> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(profile) = serde_json::from_str::<FreeTubeProfileLine>(trimmed) else {
            continue;
        };
        for sub in profile.subscriptions {
            let feed_url = if sub.id.starts_with("UC") {
                Some(format!(
                    "https://www.youtube.com/feeds/videos.xml?channel_id={}",
                    sub.id
                ))
            } else {
                None
            };
            out.push(ImportedSubscription {
                external_channel_id: sub.id,
                title: sub.name,
                feed_url,
                linked_localpeer_channel: None,
            });
        }
    }
    Ok(out)
}

/// Parses standard OPML `<outline ... xmlUrl="..." title="..." text="..."/>` subscription lists.
pub fn parse_opml(xml: &str) -> Result<Vec<ImportedSubscription>, BridgeError> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<outline") {
        let after = &rest[pos + "<outline".len()..];
        let Some(end) = after.find('>') else {
            break;
        };
        let tag_attrs = &after[..end];
        rest = &after[end + 1..];

        let Some(xml_url) = extract_xml_attr(tag_attrs, "xmlUrl") else {
            continue;
        };
        let title = extract_xml_attr(tag_attrs, "title")
            .or_else(|| extract_xml_attr(tag_attrs, "text"))
            .unwrap_or_else(|| xml_url.clone());
        let cid = extract_uc_id_from_url(&xml_url).unwrap_or_else(|| xml_url.clone());
        out.push(ImportedSubscription {
            external_channel_id: cid,
            title,
            feed_url: Some(xml_url),
            linked_localpeer_channel: None,
        });
    }
    Ok(out)
}

/// Detects a creator's cryptographic Lifeboat Link (`localpeer:@slug#tag` or `localpeer:<hex>`)
/// inside a legacy YouTube channel bio or About text.
pub fn extract_lifeboat_handle(bio_text: &str) -> Option<String> {
    for token in bio_text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';'));
        if let Some(rest) = cleaned.strip_prefix("localpeer:") {
            let value = rest.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn extract_uc_id_from_url(url: &str) -> Option<String> {
    if let Some((_, after)) = url.split_once("channel_id=") {
        let id = after.split('&').next()?.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    if let Some((_, after)) = url.split_once("/channel/") {
        let id = after.split(['/', '?', '#']).next()?.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    None
}

fn extract_xml_attr(attrs: &str, attr_name: &str) -> Option<String> {
    let double_pat = format!("{attr_name}=\"");
    if let Some(pos) = attrs.find(&double_pat) {
        let rest = &attrs[pos + double_pat.len()..];
        let end = rest.find('"')?;
        return Some(unescape_xml(&rest[..end]));
    }
    let single_pat = format!("{attr_name}='");
    if let Some(pos) = attrs.find(&single_pat) {
        let rest = &attrs[pos + single_pat.len()..];
        let end = rest.find('\'')?;
        return Some(unescape_xml(&rest[..end]));
    }
    None
}

/// Minimal RFC 4180 CSV line splitter supporting quoted fields with embedded commas.
fn split_csv_line(line: &str) -> Vec<String> {
    let mut cols = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                cols.push(std::mem::take(&mut cur));
            }
            other => cur.push(other),
        }
    }
    cols.push(cur);
    cols
}

pub(crate) fn unescape_xml(s: &str) -> String {
    // Decode `&amp;` LAST so double-encoded entities like `&amp;lt;` become `&lt;`, NOT `<` (`W2-P1-7`).
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

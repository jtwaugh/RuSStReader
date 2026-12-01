// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use roxmltree::{Document, Node};
use url::Url;

use crate::content::{extract_readable_html_text, extract_readable_xhtml_text};
use crate::error::FeedError;
use crate::models::FeedItem;

const ATOM_NAMESPACE: &str = "http://www.w3.org/2005/Atom";
const DUBLIN_CORE_NAMESPACE: &str = "http://purl.org/dc/elements/1.1/";
const CONTENT_NAMESPACE: &str = "http://purl.org/rss/1.0/modules/content/";
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

pub struct FeedParser;

impl FeedParser {
    /// Parses an RSS 2.0 or Atom 1.0 XML string into a list of `FeedItem`s.
    pub fn parse(xml: &str, base_url: Option<&Url>) -> Result<Vec<FeedItem>, FeedError> {
        let doc = parse_xml_document(xml)?;
        Self::parse_document(&doc, base_url)
    }

    /// Parses an already-parsed XML `Document`.
    pub fn parse_document(
        doc: &Document<'_>,
        base_url: Option<&Url>,
    ) -> Result<Vec<FeedItem>, FeedError> {
        let root = doc.root_element();

        if root.tag_name().name() == "rss" {
            let channel = root
                .children()
                .find(|node| node.is_element() && node.tag_name().name() == "channel")
                .ok_or_else(|| {
                    FeedError::UnsupportedFormat(
                        "The RSS document has no channel element.".to_string(),
                    )
                })?;

            let items = channel
                .children()
                .filter(|node| node.is_element() && node.tag_name().name() == "item")
                .map(|item| {
                    let pub_date_raw = find_child_text_by_local_name(item, "pubDate");
                    let dc_date_raw =
                        find_child_text_by_ns(item, DUBLIN_CORE_NAMESPACE, "date");

                    let raw_published_date = pub_date_raw.clone().or_else(|| dc_date_raw.clone());
                    let published_at = pub_date_raw
                        .as_deref()
                        .and_then(parse_date)
                        .or_else(|| dc_date_raw.as_deref().and_then(parse_date));

                    let description =
                        find_child_text_by_local_name(item, "description").unwrap_or_default();
                    let content_encoded =
                        find_child_text_by_ns(item, CONTENT_NAMESPACE, "encoded")
                            .unwrap_or_default();

                    FeedItem {
                        title: find_child_text_by_local_name(item, "title").unwrap_or_default(),
                        link: find_child_text_by_local_name(item, "link").unwrap_or_default(),
                        summary: extract_readable_html_text(&description),
                        content: extract_readable_html_text(&content_encoded),
                        raw_published_date,
                        published_at,
                        id: find_child_text_by_local_name(item, "guid").unwrap_or_default(),
                        feed_url: String::new(),
                    }
                })
                .collect();

            return Ok(items);
        }

        if root.tag_name().namespace() == Some(ATOM_NAMESPACE)
            && root.tag_name().name() == "feed"
        {
            let items = root
                .children()
                .filter(|node| {
                    node.is_element()
                        && node.tag_name().namespace() == Some(ATOM_NAMESPACE)
                        && node.tag_name().name() == "entry"
                })
                .map(|entry| {
                    let published_raw = find_child_text_by_ns(entry, ATOM_NAMESPACE, "published");
                    let updated_raw = find_child_text_by_ns(entry, ATOM_NAMESPACE, "updated");
                    let raw_published_date =
                        published_raw.clone().or_else(|| updated_raw.clone());
                    let published_at = published_raw
                        .as_deref()
                        .and_then(parse_date)
                        .or_else(|| updated_raw.as_deref().and_then(parse_date));

                    let summary_el = find_child_by_ns(entry, ATOM_NAMESPACE, "summary");
                    let content_el = find_child_by_ns(entry, ATOM_NAMESPACE, "content");

                    FeedItem {
                        title: find_child_text_by_ns(entry, ATOM_NAMESPACE, "title")
                            .unwrap_or_default(),
                        link: get_atom_link(entry, base_url),
                        summary: extract_atom_text_construct(summary_el),
                        content: extract_atom_text_construct(content_el),
                        raw_published_date,
                        published_at,
                        id: find_child_text_by_ns(entry, ATOM_NAMESPACE, "id")
                            .unwrap_or_default(),
                        feed_url: String::new(),
                    }
                })
                .collect();

            return Ok(items);
        }

        let formatted_name = match root.tag_name().namespace() {
            Some(ns) => format!("{{{ns}}}{}", root.tag_name().name()),
            None => root.tag_name().name().to_string(),
        };

        Err(FeedError::UnsupportedFormat(format!(
            "Unsupported feed format: {formatted_name}"
        )))
    }

    /// Extracts the feed title from an RSS or Atom XML string.
    pub fn parse_feed_title(xml: &str) -> Result<Option<String>, FeedError> {
        let doc = parse_xml_document(xml)?;
        Ok(Self::parse_feed_title_document(&doc))
    }

    pub fn parse_feed_title_document(doc: &Document<'_>) -> Option<String> {
        let root = doc.root_element();

        let title = if root.tag_name().name() == "rss" {
            root.children()
                .find(|node| node.is_element() && node.tag_name().name() == "channel")
                .and_then(|channel| find_child_text_by_local_name(channel, "title"))
        } else if root.tag_name().namespace() == Some(ATOM_NAMESPACE)
            && root.tag_name().name() == "feed"
        {
            find_child_text_by_ns(root, ATOM_NAMESPACE, "title")
        } else {
            None
        };

        title.and_then(|t| {
            let trimmed = t.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
    }
}

pub(crate) fn parse_xml_document(xml: &str) -> Result<Document<'_>, FeedError> {
    // Strip UTF-8 BOM if present so roxmltree parses cleanly.
    let xml_clean = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    Document::parse_with_options(xml_clean, opts)
        .map_err(|err| FeedError::MalformedXml(err.to_string()))
}

fn collect_element_text(node: Node<'_, '_>) -> String {
    let mut out = String::new();
    for descendant in node.descendants() {
        if descendant.is_text() {
            if let Some(t) = descendant.text() {
                out.push_str(t);
            }
        }
    }
    out
}

fn find_child_text_by_local_name(parent: Node<'_, '_>, local_name: &str) -> Option<String> {
    parent
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == local_name)
        .map(collect_element_text)
}

fn find_child_by_ns<'a, 'input>(
    parent: Node<'a, 'input>,
    ns: &str,
    local_name: &str,
) -> Option<Node<'a, 'input>> {
    parent.children().find(|node| {
        node.is_element()
            && node.tag_name().namespace() == Some(ns)
            && node.tag_name().name() == local_name
    })
}

fn find_child_text_by_ns(parent: Node<'_, '_>, ns: &str, local_name: &str) -> Option<String> {
    find_child_by_ns(parent, ns, local_name).map(collect_element_text)
}

fn extract_atom_text_construct(element: Option<Node<'_, '_>>) -> String {
    let Some(el) = element else {
        return String::new();
    };

    match el.attribute("type") {
        Some("html") => extract_readable_html_text(&collect_element_text(el)),
        Some("xhtml") => extract_readable_xhtml_text(el).trim().to_string(),
        _ => collect_element_text(el),
    }
}

fn get_atom_link(entry: Node<'_, '_>, base_url: Option<&Url>) -> String {
    let link = entry.children().find(|node| {
        if !node.is_element()
            || node.tag_name().namespace() != Some(ATOM_NAMESPACE)
            || node.tag_name().name() != "link"
        {
            return false;
        }
        let rel_ok = matches!(node.attribute("rel"), None | Some("alternate"));
        let href_ok = node
            .attribute("href")
            .is_some_and(|h| !h.trim().is_empty());
        rel_ok && href_ok
    });

    let Some(link_node) = link else {
        return String::new();
    };

    let href = link_node.attribute("href").unwrap_or("").trim();
    if href.is_empty() {
        return String::new();
    }

    if let Ok(abs) = Url::parse(href) {
        return abs.to_string();
    }

    if let Some(effective_base) = resolve_base_uri(link_node, base_url) {
        if let Ok(resolved) = effective_base.join(href) {
            return resolved.to_string();
        }
    }

    href.to_string()
}

fn resolve_base_uri(element: Node<'_, '_>, base_url: Option<&Url>) -> Option<Url> {
    let mut current_base = base_url.cloned();
    let ancestors: Vec<Node<'_, '_>> = element.ancestors().collect();

    for ancestor in ancestors.into_iter().rev() {
        if !ancestor.is_element() {
            continue;
        }
        let xml_base = ancestor.attribute((XML_NAMESPACE, "base"));
        let Some(xml_base) = xml_base.map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };

        if let Some(ref base) = current_base {
            if let Ok(resolved) = base.join(xml_base) {
                current_base = Some(resolved);
                continue;
            }
        }
        if let Ok(abs) = Url::parse(xml_base) {
            current_base = Some(abs);
        }
    }

    current_base
}

/// Parses common RSS (RFC 2822, EST/EDT/CST/CDT/MST/MDT/PST/PDT/GMT/UTC) and Atom (RFC 3339 / ISO 8601) timestamps.
pub fn parse_date(value: &str) -> Option<DateTime<Utc>> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Try RFC 3339 (standard Atom / Dublin Core format)
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }

    // 2. Normalize common US & UTC timezone abbreviations to numeric offsets
    let normalized = normalize_timezone_suffix(trimmed);

    // 3. Try RFC 2822 (standard RSS 2.0 format, supports single-digit days like "Mon, 9 Nov 2026 ...")
    if let Ok(dt) = DateTime::parse_from_rfc2822(&normalized) {
        return Some(dt.with_timezone(&Utc));
    }

    // 4. Fallback formats commonly seen in real-world feeds and DateTimeOffset.TryParse
    let formats_with_tz = [
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S%:z",
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%a, %d %b %Y %H:%M %z",
        "%d %b %Y %H:%M:%S %z",
        "%d %b %Y %H:%M %z",
        "%a, %d %B %Y %H:%M:%S %z",
        "%Y/%m/%d %H:%M:%S %z",
    ];
    for fmt in formats_with_tz {
        if let Ok(dt) = DateTime::parse_from_str(&normalized, fmt) {
            return Some(dt.with_timezone(&Utc));
        }
    }

    // 5. Timezone-less ISO-8601 / date formats (assume UTC, consistent with InvariantCulture)
    let naive_formats = [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%a, %d %b %Y %H:%M:%S",
        "%d %b %Y %H:%M:%S",
    ];
    for fmt in naive_formats {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(&normalized, fmt) {
            return Some(ndt.and_utc());
        }
    }

    // 6. Date-only format (e.g. "2026-11-09")
    if let Ok(date) = NaiveDate::parse_from_str(&normalized, "%Y-%m-%d") {
        if let Some(ndt) = date.and_hms_opt(0, 0, 0) {
            return Some(ndt.and_utc());
        }
    }

    None
}

fn normalize_timezone_suffix(input: &str) -> String {
    const TZ_MAP: &[(&str, &str)] = &[
        (" EST", " -0500"),
        (" EDT", " -0400"),
        (" CST", " -0600"),
        (" CDT", " -0500"),
        (" MST", " -0700"),
        (" MDT", " -0600"),
        (" PST", " -0800"),
        (" PDT", " -0700"),
        (" GMT", " +0000"),
        (" UTC", " +0000"),
        (" UT", " +0000"),
        (" Z", " +0000"),
    ];

    let upper = input.to_ascii_uppercase();
    for (suffix, offset) in TZ_MAP {
        if upper.ends_with(suffix) {
            let prefix_len = input.len() - suffix.len();
            return format!("{}{}", &input[..prefix_len], offset);
        }
    }

    input.to_string()
}

// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use roxmltree::Node;

const XHTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

const BLOCK_ELEMENTS: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "blockquote",
    "li",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "br",
];

fn is_block_element(name: &str) -> bool {
    BLOCK_ELEMENTS
        .iter()
        .any(|block| block.eq_ignore_ascii_case(name))
}

fn normalize_lines(raw: &str) -> String {
    raw.split('\n')
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Extracts readable plain text from an Atom XHTML XML node (`type="xhtml"`).
pub fn extract_readable_xhtml_text(element: Node<'_, '_>) -> String {
    let mut text = String::new();

    fn append_node(node: Node<'_, '_>, text: &mut String) {
        if node.is_text() {
            let value = node.text().unwrap_or("");
            let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");

            if !normalized.is_empty() {
                if value.chars().next().is_some_and(char::is_whitespace) {
                    text.push(' ');
                }
                text.push_str(&normalized);
                if value.chars().next_back().is_some_and(char::is_whitespace) {
                    text.push(' ');
                }
            } else if !value.is_empty() {
                text.push(' ');
            }
        } else if node.is_element() {
            let is_block = node.tag_name().namespace() == Some(XHTML_NAMESPACE)
                && is_block_element(node.tag_name().name());

            if is_block && !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }

            for child in node.children() {
                append_node(child, text);
            }

            if is_block && !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
        }
    }

    for child in element.children() {
        append_node(child, &mut text);
    }

    normalize_lines(&text)
}

/// Extracts readable plain text from an HTML snippet (RSS `<description>`, `<content:encoded>`,
/// or Atom `type="html"`). Strips `<script>` and `<style>` blocks, decodes HTML entities,
/// preserves paragraph/block breaks, and normalizes whitespace.
pub fn extract_readable_html_text(html: &str) -> String {
    if html.is_empty() {
        return String::new();
    }

    let mut text = String::new();
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut skip_until_end_tag: Option<&'static str> = None;

    while i < len {
        // If inside <script> or <style>, scan forward until matching closing tag.
        if let Some(tag_name) = skip_until_end_tag {
            if let Some(rel_pos) = find_ascii_case_insensitive(&html[i..], "</") {
                let close_start = i + rel_pos + 2;
                let after_ws = skip_ascii_whitespace(html, close_start);
                if html[after_ws..]
                    .get(..tag_name.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(tag_name))
                {
                    let after_name = after_ws + tag_name.len();
                    let next_char = html[after_name..].chars().next();
                    if next_char.is_none()
                        || next_char.is_some_and(|c| c == '>' || c.is_ascii_whitespace() || c == '/')
                    {
                        if let Some(gt_rel) = html[after_name..].find('>') {
                            i = after_name + gt_rel + 1;
                            skip_until_end_tag = None;
                            continue;
                        } else {
                            break;
                        }
                    }
                }
                i = close_start;
                continue;
            } else {
                break;
            }
        }

        if bytes[i] == b'<' {
            // HTML comment <!-- ... -->
            if html[i..].starts_with("<!--") {
                if let Some(end_rel) = html[i + 4..].find("-->") {
                    i = i + 4 + end_rel + 3;
                } else {
                    break;
                }
                continue;
            }

            // CDATA inside HTML <![CDATA[ ... ]]>
            if html[i..].starts_with("<![CDATA[") {
                if let Some(end_rel) = html[i + 9..].find("]]>") {
                    text.push_str(&html[i + 9..i + 9 + end_rel]);
                    i = i + 9 + end_rel + 3;
                } else {
                    text.push_str(&html[i + 9..]);
                    break;
                }
                continue;
            }

            // DOCTYPE or processing instruction <! ... > / <? ... >
            if i + 1 < len && (bytes[i + 1] == b'!' || bytes[i + 1] == b'?') {
                if let Some(end_rel) = html[i + 2..].find('>') {
                    i = i + 2 + end_rel + 1;
                } else {
                    break;
                }
                continue;
            }

            // Check if this looks like an actual HTML tag: `<` followed by `/` or ASCII letter.
            let next_byte = bytes.get(i + 1).copied();
            let looks_like_tag = next_byte.is_some_and(|b| b == b'/' || b.is_ascii_alphabetic());

            if looks_like_tag {
                if let Some(tag_end) = find_tag_end(html, i + 1) {
                    let inside = &html[i + 1..tag_end];
                    let trimmed = inside.trim();
                    let is_closing = trimmed.starts_with('/');
                    let name_part = if is_closing {
                        trimmed[1..].trim_start()
                    } else {
                        trimmed
                    };
                    let tag_name_end = name_part
                        .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                        .unwrap_or(name_part.len());
                    let tag_name = &name_part[..tag_name_end];
                    let is_self_closing = trimmed.ends_with('/');

                    if !is_closing && !is_self_closing {
                        if tag_name.eq_ignore_ascii_case("script") {
                            skip_until_end_tag = Some("script");
                            i = tag_end + 1;
                            continue;
                        } else if tag_name.eq_ignore_ascii_case("style") {
                            skip_until_end_tag = Some("style");
                            i = tag_end + 1;
                            continue;
                        }
                    }

                    if is_block_element(tag_name) && !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }

                    i = tag_end + 1;
                    continue;
                }
            }

            // Stray `<` that isn't a valid tag: emit literally.
            text.push('<');
            i += 1;
        } else {
            // Text run up to next `<`
            let next_lt = html[i..].find('<').map_or(len, |rel| i + rel);
            let raw_text = &html[i..next_lt];
            let decoded = html_escape::decode_html_entities(raw_text);
            text.push_str(&decoded);
            i = next_lt;
        }
    }

    normalize_lines(&text).trim().to_string()
}

fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i),
                _ => {}
            },
        }
        i += 1;
    }

    None
}

fn skip_ascii_whitespace(s: &str, mut pos: usize) -> usize {
    let bytes = s.as_bytes();
    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    pos
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    haystack.find(needle)
}

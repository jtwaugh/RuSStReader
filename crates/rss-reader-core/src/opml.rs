// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use serde::{Deserialize, Serialize};

use crate::error::{OpmlError, SubscriptionError};
use crate::models::{FeedSubscription, SubscriptionUrl};
use crate::parser::parse_xml_document;
use crate::services::SubscriptionService;
use crate::traits::SubscriptionRepository;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpmlImportStatus {
    New,
    AlreadySubscribed,
    DuplicateInFile,
    InvalidUrl,
}

impl std::fmt::Display for OpmlImportStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::New => write!(f, "New"),
            Self::AlreadySubscribed => write!(f, "AlreadySubscribed"),
            Self::DuplicateInFile => write!(f, "DuplicateInFile"),
            Self::InvalidUrl => write!(f, "InvalidUrl"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpmlImportEntry {
    pub subscription: FeedSubscription,
    pub status: OpmlImportStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpmlImportExecutionStatus {
    Added,
    AlreadySubscribed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpmlImportExecutionResult {
    pub subscription: FeedSubscription,
    pub status: OpmlImportExecutionStatus,
    pub error_message: Option<String>,
    pub planned_status: OpmlImportStatus,
}

pub struct OpmlImporter;

impl OpmlImporter {
    /// Parses OPML XML (1.0 / 1.1 / 2.0) and collects all `<outline>` elements with non-blank `xmlUrl`
    /// in document order, traversing arbitrarily nested folder outlines.
    pub fn import(xml: &str) -> Result<Vec<FeedSubscription>, OpmlError> {
        let doc = parse_xml_document(xml).map_err(|e| OpmlError::MalformedXml(e.to_string()))?;
        let root = doc.root_element();

        if root.tag_name().name() != "opml" {
            return Err(OpmlError::InvalidFormat(
                "The document is not a valid OPML document.".to_string(),
            ));
        }

        let body = root
            .children()
            .find(|node| node.is_element() && node.tag_name().name() == "body")
            .ok_or_else(|| {
                OpmlError::InvalidFormat("The OPML document has no body element.".to_string())
            })?;

        let mut subscriptions = Vec::new();

        for node in body.descendants() {
            if !node.is_element() || node.tag_name().name() != "outline" {
                continue;
            }

            let Some(url) = node.attribute("xmlUrl") else {
                continue;
            };
            if url.trim().is_empty() {
                continue;
            }

            let title = node
                .attribute("title")
                .filter(|t| !t.trim().is_empty())
                .or_else(|| node.attribute("text"))
                .unwrap_or("")
                .to_string();

            subscriptions.push(FeedSubscription::new(url.to_string(), title));
        }

        Ok(subscriptions)
    }
}

pub struct OpmlExporter;

impl OpmlExporter {
    /// Serializes subscriptions to a valid UTF-8 OPML 2.0 XML document.
    pub fn export(subscriptions: &[FeedSubscription]) -> String {
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<opml version=\"2.0\">\n  <head>\n    <title>RSS Reader Subscriptions</title>\n  </head>\n  <body>",
        );

        if subscriptions.is_empty() {
            xml.push_str("</body>\n</opml>");
            return xml;
        }

        xml.push('\n');
        for sub in subscriptions {
            let escaped_title = escape_xml_attr(&sub.title);
            let escaped_url = escape_xml_attr(&sub.url);
            xml.push_str(&format!(
                "    <outline type=\"rss\" text=\"{escaped_title}\" title=\"{escaped_title}\" xmlUrl=\"{escaped_url}\" />\n"
            ));
        }
        xml.push_str("  </body>\n</opml>");
        xml
    }
}

fn escape_xml_attr(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

pub struct OpmlImportPlanner;

impl OpmlImportPlanner {
    pub fn plan(
        candidates: &[FeedSubscription],
        existing: &[FeedSubscription],
    ) -> Vec<OpmlImportEntry> {
        let mut results = Vec::with_capacity(candidates.len());
        let mut seen_urls: Vec<String> = Vec::new();

        for candidate in candidates {
            let is_valid = SubscriptionUrl::is_valid(&candidate.url);
            let status = if !is_valid {
                OpmlImportStatus::InvalidUrl
            } else if existing
                .iter()
                .any(|sub| SubscriptionUrl::matches(&sub.url, &candidate.url))
            {
                OpmlImportStatus::AlreadySubscribed
            } else if seen_urls
                .iter()
                .any(|seen| SubscriptionUrl::matches(seen, &candidate.url))
            {
                OpmlImportStatus::DuplicateInFile
            } else {
                OpmlImportStatus::New
            };

            results.push(OpmlImportEntry {
                subscription: candidate.clone(),
                status,
            });

            if is_valid {
                seen_urls.push(candidate.url.clone());
            }
        }

        results
    }
}

pub struct OpmlImportExecutor;

impl OpmlImportExecutor {
    pub async fn execute<R: SubscriptionRepository>(
        entries: &[OpmlImportEntry],
        service: &SubscriptionService<R>,
    ) -> Vec<OpmlImportExecutionResult> {
        let mut results = Vec::with_capacity(entries.len());

        for entry in entries {
            if entry.status != OpmlImportStatus::New {
                results.push(OpmlImportExecutionResult {
                    subscription: entry.subscription.clone(),
                    status: OpmlImportExecutionStatus::Skipped,
                    error_message: None,
                    planned_status: entry.status,
                });
                continue;
            }

            match service.add(entry.subscription.clone()).await {
                Ok(true) => results.push(OpmlImportExecutionResult {
                    subscription: entry.subscription.clone(),
                    status: OpmlImportExecutionStatus::Added,
                    error_message: None,
                    planned_status: OpmlImportStatus::New,
                }),
                Ok(false) => results.push(OpmlImportExecutionResult {
                    subscription: entry.subscription.clone(),
                    status: OpmlImportExecutionStatus::AlreadySubscribed,
                    error_message: None,
                    planned_status: OpmlImportStatus::New,
                }),
                Err(err) => {
                    let message = match err {
                        SubscriptionError::Storage(msg) => msg,
                        other => other.to_string(),
                    };
                    results.push(OpmlImportExecutionResult {
                        subscription: entry.subscription.clone(),
                        status: OpmlImportExecutionStatus::Failed,
                        error_message: Some(message),
                        planned_status: OpmlImportStatus::New,
                    });
                }
            }
        }

        results
    }
}

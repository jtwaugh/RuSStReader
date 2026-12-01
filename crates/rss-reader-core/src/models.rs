// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FeedItem {
    pub title: String,
    pub link: String,
    pub summary: String,
    pub content: String,
    pub published_at: Option<DateTime<Utc>>,
    pub id: String,
    pub feed_url: String,
    pub raw_published_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedSubscription {
    pub url: String,
    pub title: String,
    pub date_added: DateTime<Utc>,
    pub last_retrieved: Option<DateTime<Utc>>,
}

impl FeedSubscription {
    pub fn new(url: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            title: title.into(),
            date_added: Utc::now(),
            last_retrieved: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddSubscriptionResult {
    Success,
    AlreadyExists,
    InvalidUrl,
    Failed,
}

/// Resolves the stable identity key for an article (`id` if non-blank, otherwise `link` if non-blank).
pub struct ArticleIdentity;

impl ArticleIdentity {
    pub fn get_id(item: &FeedItem) -> Option<&str> {
        if !item.id.trim().is_empty() {
            return Some(&item.id);
        }

        if !item.link.trim().is_empty() {
            return Some(&item.link);
        }

        None
    }
}

/// URL validation and matching rules for feed subscriptions.
pub struct SubscriptionUrl;

impl SubscriptionUrl {
    /// Case-insensitive comparison ignoring trailing slashes (`/`).
    pub fn matches(first: &str, second: &str) -> bool {
        first
            .trim_end_matches('/')
            .eq_ignore_ascii_case(second.trim_end_matches('/'))
    }

    /// Returns `true` iff `raw` is an absolute `http://` or `https://` URL with a valid host.
    pub fn is_valid(raw: &str) -> bool {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return false;
        }
        // Reject raw URLs containing leading/trailing whitespace? Note: C# Uri.TryCreate trims whitespace,
        // while rejecting relative URLs and non-http(s) schemes.
        match Url::parse(raw) {
            Ok(parsed) => {
                (parsed.scheme() == "http" || parsed.scheme() == "https")
                    && parsed.host_str().is_some()
            }
            Err(_) => false,
        }
    }
}

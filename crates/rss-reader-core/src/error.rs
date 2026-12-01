// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use thiserror::Error;

pub const MAXIMUM_FEED_SIZE_BYTES: usize = 10 * 1024 * 1024; // 10 MiB

pub const MALFORMED_XML_ERROR_MESSAGE: &str =
    "Unable to parse the feed. The server returned malformed XML.";

pub const UNSUPPORTED_FEED_FORMAT_ERROR_MESSAGE: &str =
    "Unable to parse the feed. The server returned an unsupported feed format.";

pub const FEED_TIMEOUT_ERROR_MESSAGE: &str =
    "Feed retrieval timed out. The server took too long to respond. Try again later.";

pub const FEED_SIZE_LIMIT_ERROR_MESSAGE: &str =
    "The feed exceeds the maximum supported size of 10 MiB.";

pub const DEFAULT_ARTICLE_LOAD_ERROR_MESSAGE: &str =
    "Unable to load articles. Check your connection and try again.";

pub const DEFAULT_BACKGROUND_REFRESH_ERROR_MESSAGE: &str =
    "Unable to refresh feed. Check your connection and try again.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArticleStorageOperation {
    Read,
    Write,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum FeedError {
    #[error("The feed URL must be an absolute HTTP or HTTPS URL.")]
    InvalidUrl,

    #[error("Cannot read a feed that is not subscribed to.")]
    NotSubscribed,

    #[error("Feed retrieval timed out.")]
    Timeout,

    #[error("Feed title retrieval timed out.")]
    TitleTimeout,

    #[error("The feed exceeds the maximum permitted size.")]
    SizeLimitExceeded,

    #[error("HTTP request failed (status {status:?}): {message}")]
    Http {
        status: Option<u16>,
        message: String,
    },

    #[error("Malformed XML: {0}")]
    MalformedXml(String),

    #[error("{0}")]
    UnsupportedFormat(String),

    #[error("{message}")]
    Storage {
        operation: ArticleStorageOperation,
        message: String,
    },

    #[error("Operation was cancelled.")]
    Cancelled,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SubscriptionError {
    #[error("The subscription URL must be an absolute HTTP or HTTPS URL.")]
    InvalidUrl,

    #[error("The subscription title cannot be empty.")]
    EmptyTitle,

    #[error("Storage error: {0}")]
    Storage(String),
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum OpmlError {
    #[error("The file contains malformed XML: {0}")]
    MalformedXml(String),

    #[error("{0}")]
    InvalidFormat(String),
}

/// Maps HTTP status codes to user-facing diagnostic messages matching the original application.
pub fn http_error_message(status: Option<u16>, fallback: &str) -> String {
    match status {
        Some(403) => "Feed access denied (HTTP 403). The server refused the request.".to_string(),
        Some(404) => {
            "Feed not found (HTTP 404). Check whether the subscription URL is still correct."
                .to_string()
        }
        Some(429) => {
            "Feed temporarily rate-limited (HTTP 429). Wait a while before refreshing again."
                .to_string()
        }
        Some(500) => {
            "Feed server error (HTTP 500). The server encountered an internal error. Try again later."
                .to_string()
        }
        _ => fallback.to_string(),
    }
}

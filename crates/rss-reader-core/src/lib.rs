// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

pub mod content;
pub mod error;
pub mod models;
pub mod opml;
pub mod parser;
pub mod services;
pub mod storage;
pub mod traits;
pub mod view_model;

pub use content::{extract_readable_html_text, extract_readable_xhtml_text};
pub use error::{
    ArticleStorageOperation, DEFAULT_ARTICLE_LOAD_ERROR_MESSAGE,
    DEFAULT_BACKGROUND_REFRESH_ERROR_MESSAGE, FEED_SIZE_LIMIT_ERROR_MESSAGE,
    FEED_TIMEOUT_ERROR_MESSAGE, FeedError, MALFORMED_XML_ERROR_MESSAGE, MAXIMUM_FEED_SIZE_BYTES,
    OpmlError, SubscriptionError, UNSUPPORTED_FEED_FORMAT_ERROR_MESSAGE, http_error_message,
};
pub use models::{
    AddSubscriptionResult, ArticleIdentity, FeedItem, FeedSubscription, SubscriptionUrl,
};
pub use opml::{
    OpmlExporter, OpmlImportEntry, OpmlImportExecutionResult, OpmlImportExecutionStatus,
    OpmlImportExecutor, OpmlImportPlanner, OpmlImportStatus, OpmlImporter,
};
pub use parser::{FeedParser, parse_date};
pub use services::{ArticleStateService, FeedService, SubscriptionService};
pub use storage::{LocalStore, StorageSnapshot, StoredArticleRow};
pub use traits::{ArticleRepository, ArticleStateRepository, FeedReader, SubscriptionRepository};
pub use view_model::{
    ArticleViewModel, MainUiState, MainViewModel, OpmlNotificationViewModel, SubscriptionViewModel,
};

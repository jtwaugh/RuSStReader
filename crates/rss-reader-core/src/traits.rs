// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::error::FeedError;
use crate::models::{FeedItem, FeedSubscription};

#[async_trait(?Send)]
pub trait SubscriptionRepository {
    async fn get_all(&self) -> Result<Vec<FeedSubscription>, String>;
    async fn add(&self, subscription: FeedSubscription) -> Result<(), String>;
    async fn remove(&self, url: &str) -> Result<bool, String>;
    async fn update_title(&self, url: &str, title: &str) -> Result<bool, String>;
    async fn update_last_retrieved(
        &self,
        url: &str,
        last_retrieved: DateTime<Utc>,
    ) -> Result<bool, String>;
}

#[async_trait(?Send)]
pub trait ArticleRepository {
    async fn get_by_feed(&self, feed_url: &str) -> Result<Vec<FeedItem>, String>;
    async fn save(&self, feed_url: &str, articles: &[FeedItem]) -> Result<(), String>;
}

#[async_trait(?Send)]
pub trait ArticleStateRepository {
    async fn is_read(&self, feed_url: &str, article_id: &str) -> Result<bool, String>;
    async fn mark_as_read(&self, feed_url: &str, article_id: &str) -> Result<(), String>;
    async fn mark_as_unread(&self, feed_url: &str, article_id: &str) -> Result<(), String>;
}

#[async_trait(?Send)]
pub trait FeedReader {
    async fn read(&self, feed_url: &str) -> Result<Vec<FeedItem>, FeedError>;
    async fn read_title(&self, feed_url: &str) -> Result<Option<String>, FeedError>;
}

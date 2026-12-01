// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use chrono::{DateTime, Utc};

use crate::error::{ArticleStorageOperation, FeedError, SubscriptionError};
use crate::models::{ArticleIdentity, FeedItem, FeedSubscription, SubscriptionUrl};
use crate::traits::{
    ArticleRepository, ArticleStateRepository, FeedReader, SubscriptionRepository,
};

#[derive(Clone)]
pub struct SubscriptionService<R: SubscriptionRepository> {
    repository: R,
}

impl<R: SubscriptionRepository> SubscriptionService<R> {
    pub fn new(repository: R) -> Self {
        Self { repository }
    }

    pub fn repository(&self) -> &R {
        &self.repository
    }

    pub async fn get_all(&self) -> Result<Vec<FeedSubscription>, SubscriptionError> {
        self.repository
            .get_all()
            .await
            .map_err(SubscriptionError::Storage)
    }

    pub async fn is_subscribed(&self, url: &str) -> Result<bool, SubscriptionError> {
        let subscriptions = self.get_all().await?;
        Ok(subscriptions
            .iter()
            .any(|sub| SubscriptionUrl::matches(&sub.url, url)))
    }

    pub async fn add(&self, subscription: FeedSubscription) -> Result<bool, SubscriptionError> {
        if !SubscriptionUrl::is_valid(&subscription.url) {
            return Err(SubscriptionError::InvalidUrl);
        }

        let existing = self.get_all().await?;
        if existing
            .iter()
            .any(|sub| SubscriptionUrl::matches(&sub.url, &subscription.url))
        {
            return Ok(false);
        }

        self.repository
            .add(subscription)
            .await
            .map_err(SubscriptionError::Storage)?;
        Ok(true)
    }

    pub async fn remove(&self, url: &str) -> Result<bool, SubscriptionError> {
        let existing = self.get_all().await?;
        let Some(matched) = existing
            .into_iter()
            .find(|sub| SubscriptionUrl::matches(&sub.url, url))
        else {
            return Ok(false);
        };

        self.repository
            .remove(&matched.url)
            .await
            .map_err(SubscriptionError::Storage)
    }

    pub async fn rename(&self, url: &str, title: &str) -> Result<bool, SubscriptionError> {
        if title.trim().is_empty() {
            return Err(SubscriptionError::EmptyTitle);
        }

        let existing = self.get_all().await?;
        let Some(matched) = existing
            .into_iter()
            .find(|sub| SubscriptionUrl::matches(&sub.url, url))
        else {
            return Ok(false);
        };

        self.repository
            .update_title(&matched.url, title.trim())
            .await
            .map_err(SubscriptionError::Storage)
    }

    pub async fn update_last_retrieved(
        &self,
        url: &str,
        last_retrieved: DateTime<Utc>,
    ) -> Result<bool, SubscriptionError> {
        self.repository
            .update_last_retrieved(url, last_retrieved)
            .await
            .map_err(SubscriptionError::Storage)
    }
}

#[derive(Clone)]
pub struct FeedService<SR, FR, AR>
where
    SR: SubscriptionRepository,
    FR: FeedReader,
    AR: ArticleRepository,
{
    subscription_service: SubscriptionService<SR>,
    feed_reader: FR,
    article_repository: AR,
}

impl<SR, FR, AR> FeedService<SR, FR, AR>
where
    SR: SubscriptionRepository,
    FR: FeedReader,
    AR: ArticleRepository,
{
    pub fn new(
        subscription_service: SubscriptionService<SR>,
        feed_reader: FR,
        article_repository: AR,
    ) -> Self {
        Self {
            subscription_service,
            feed_reader,
            article_repository,
        }
    }

    pub async fn get_items(&self, feed_url: &str) -> Result<Vec<FeedItem>, FeedError> {
        let is_subscribed = self
            .subscription_service
            .is_subscribed(feed_url)
            .await
            .map_err(|e| FeedError::Storage {
                operation: ArticleStorageOperation::Read,
                message: e.to_string(),
            })?;

        if !is_subscribed {
            return Err(FeedError::NotSubscribed);
        }

        let articles = self.feed_reader.read(feed_url).await?;

        self.article_repository
            .save(feed_url, &articles)
            .await
            .map_err(|msg| FeedError::Storage {
                operation: ArticleStorageOperation::Write,
                message: format!("Unable to save retrieved articles: {msg}"),
            })?;

        Ok(articles)
    }

    pub async fn get_stored_items(&self, feed_url: &str) -> Result<Vec<FeedItem>, FeedError> {
        self.article_repository
            .get_by_feed(feed_url)
            .await
            .map_err(|msg| FeedError::Storage {
                operation: ArticleStorageOperation::Read,
                message: format!("Unable to read saved articles: {msg}"),
            })
    }

    pub async fn get_feed_title(&self, feed_url: &str) -> Result<Option<String>, FeedError> {
        self.feed_reader.read_title(feed_url).await
    }
}

#[derive(Clone)]
pub struct ArticleStateService<R: ArticleStateRepository> {
    repository: R,
}

impl<R: ArticleStateRepository> ArticleStateService<R> {
    pub fn new(repository: R) -> Self {
        Self { repository }
    }

    pub async fn is_read(&self, feed_url: &str, item: &FeedItem) -> Result<bool, String> {
        let Some(article_id) = ArticleIdentity::get_id(item) else {
            return Ok(false);
        };
        self.repository.is_read(feed_url, article_id).await
    }

    pub async fn mark_as_read(&self, feed_url: &str, item: &FeedItem) -> Result<(), String> {
        let Some(article_id) = ArticleIdentity::get_id(item) else {
            return Ok(());
        };
        self.repository.mark_as_read(feed_url, article_id).await
    }

    pub async fn mark_as_unread(&self, feed_url: &str, item: &FeedItem) -> Result<(), String> {
        let Some(article_id) = ArticleIdentity::get_id(item) else {
            return Ok(());
        };
        self.repository.mark_as_unread(feed_url, article_id).await
    }
}

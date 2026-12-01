// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::models::{ArticleIdentity, FeedItem, FeedSubscription};
use crate::traits::{ArticleRepository, ArticleStateRepository, SubscriptionRepository};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredArticleRow {
    pub storage_id: u64,
    pub feed_url: String,
    pub article_id: Option<String>,
    pub link: String,
    pub title: String,
    pub summary: String,
    pub content: String,
    pub published_at: Option<DateTime<Utc>>,
    pub raw_published_date: Option<String>,
    pub identity_key: Option<String>,
}

/// Complete serializable snapshot of all RSS Reader data tables:
/// `Subscriptions`, `Articles`, and `ArticleReadState`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageSnapshot {
    pub schema_version: u32,
    pub next_storage_id: u64,
    pub subscriptions: Vec<FeedSubscription>,
    pub articles: Vec<StoredArticleRow>,
    /// Pairs of `(feed_url, article_id)` marked as read.
    pub read_states: Vec<(String, String)>,
}

#[derive(Debug, Default)]
struct InnerState {
    next_storage_id: u64,
    subscriptions: HashMap<String, FeedSubscription>,
    articles: Vec<StoredArticleRow>,
    read_states: HashSet<(String, String)>,
}

/// Shared local storage engine preserving exact SQLite repository semantics:
/// - Subscriptions ordered by `date_added ASC`
/// - Articles ordered by `published_at DESC` (nulls last), `storage_id DESC`
/// - Atomic batch upserts on `(feed_url, identity_key)` when `identity_key` is `Some`
/// - Non-destructive field-level `COALESCE(NULLIF(trim(new), ''), existing)` merge
/// - No-identity articles (`identity_key == None`) inserted without overwriting
/// - Unsubscribing never deletes archived articles or read states
#[derive(Debug, Clone, Default)]
pub struct LocalStore {
    inner: Rc<RefCell<InnerState>>,
}

impl LocalStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_snapshot(snapshot: StorageSnapshot) -> Self {
        let mut subscriptions = HashMap::new();
        for sub in snapshot.subscriptions {
            subscriptions.insert(sub.url.clone(), sub);
        }

        let max_id = snapshot
            .articles
            .iter()
            .map(|a| a.storage_id)
            .max()
            .unwrap_or(0);
        let next_storage_id = snapshot.next_storage_id.max(max_id);

        let read_states = snapshot.read_states.into_iter().collect();

        Self {
            inner: Rc::new(RefCell::new(InnerState {
                next_storage_id,
                subscriptions,
                articles: snapshot.articles,
                read_states,
            })),
        }
    }

    pub fn to_snapshot(&self) -> StorageSnapshot {
        let state = self.inner.borrow();
        let mut subscriptions: Vec<FeedSubscription> =
            state.subscriptions.values().cloned().collect();
        subscriptions.sort_by_key(|s| s.date_added);

        let mut read_states: Vec<(String, String)> = state.read_states.iter().cloned().collect();
        read_states.sort();

        StorageSnapshot {
            schema_version: 2,
            next_storage_id: state.next_storage_id,
            subscriptions,
            articles: state.articles.clone(),
            read_states,
        }
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.to_snapshot()).map_err(|e| e.to_string())
    }

    pub fn from_json(json: &str) -> Result<Self, String> {
        let snapshot: StorageSnapshot =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        Ok(Self::from_snapshot(snapshot))
    }

    pub fn load_snapshot_into(&self, snapshot: StorageSnapshot) {
        let mut state = self.inner.borrow_mut();
        state.subscriptions.clear();
        for sub in snapshot.subscriptions {
            state.subscriptions.insert(sub.url.clone(), sub);
        }
        let max_id = snapshot
            .articles
            .iter()
            .map(|a| a.storage_id)
            .max()
            .unwrap_or(0);
        state.next_storage_id = snapshot.next_storage_id.max(max_id);
        state.articles = snapshot.articles;
        state.read_states = snapshot.read_states.into_iter().collect();
    }
}

fn non_blank_or<'a>(incoming: &'a str, existing: &'a str) -> String {
    if incoming.trim().is_empty() {
        existing.to_string()
    } else {
        incoming.to_string()
    }
}

#[async_trait(?Send)]
impl SubscriptionRepository for LocalStore {
    async fn get_all(&self) -> Result<Vec<FeedSubscription>, String> {
        let state = self.inner.borrow();
        let mut list: Vec<FeedSubscription> = state.subscriptions.values().cloned().collect();
        list.sort_by_key(|s| s.date_added);
        Ok(list)
    }

    async fn add(&self, subscription: FeedSubscription) -> Result<(), String> {
        let mut state = self.inner.borrow_mut();
        if state.subscriptions.contains_key(&subscription.url) {
            return Err(format!(
                "Subscription already exists: {}",
                subscription.url
            ));
        }
        state
            .subscriptions
            .insert(subscription.url.clone(), subscription);
        Ok(())
    }

    async fn remove(&self, url: &str) -> Result<bool, String> {
        let mut state = self.inner.borrow_mut();
        // Deliberately non-destructive: removes ONLY from Subscriptions, leaving Articles & ArticleReadState intact.
        Ok(state.subscriptions.remove(url).is_some())
    }

    async fn update_title(&self, url: &str, title: &str) -> Result<bool, String> {
        let mut state = self.inner.borrow_mut();
        if let Some(sub) = state.subscriptions.get_mut(url) {
            sub.title = title.to_string();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn update_last_retrieved(
        &self,
        url: &str,
        last_retrieved: DateTime<Utc>,
    ) -> Result<bool, String> {
        let mut state = self.inner.borrow_mut();
        if let Some(sub) = state.subscriptions.get_mut(url) {
            sub.last_retrieved = Some(last_retrieved);
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[async_trait(?Send)]
impl ArticleRepository for LocalStore {
    async fn get_by_feed(&self, feed_url: &str) -> Result<Vec<FeedItem>, String> {
        let state = self.inner.borrow();
        let mut rows: Vec<&StoredArticleRow> = state
            .articles
            .iter()
            .filter(|row| row.feed_url == feed_url)
            .collect();

        // ORDER BY PublishedAt DESC (NULLs last), StorageId DESC
        rows.sort_by(|a, b| match (&b.published_at, &a.published_at) {
            (Some(bt), Some(at)) => bt.cmp(at).then_with(|| b.storage_id.cmp(&a.storage_id)),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (None, None) => b.storage_id.cmp(&a.storage_id),
        });

        Ok(rows
            .into_iter()
            .map(|row| FeedItem {
                id: row.article_id.clone().unwrap_or_default(),
                link: row.link.clone(),
                title: row.title.clone(),
                summary: row.summary.clone(),
                content: row.content.clone(),
                published_at: row.published_at,
                feed_url: row.feed_url.clone(),
                raw_published_date: row.raw_published_date.clone(),
            })
            .collect())
    }

    async fn save(&self, feed_url: &str, articles: &[FeedItem]) -> Result<(), String> {
        let mut state = self.inner.borrow_mut();
        // Work on cloned copies for atomic commit semantics.
        let mut next_id = state.next_storage_id;
        let mut staged = state.articles.clone();

        for article in articles {
            let identity_key = ArticleIdentity::get_id(article).map(str::to_string);
            let incoming_article_id = if article.id.trim().is_empty() {
                None
            } else {
                Some(article.id.clone())
            };
            let incoming_link = if article.link.trim().is_empty() {
                String::new()
            } else {
                article.link.clone()
            };
            let incoming_title = if article.title.trim().is_empty() {
                String::new()
            } else {
                article.title.clone()
            };
            let incoming_summary = if article.summary.trim().is_empty() {
                String::new()
            } else {
                article.summary.clone()
            };
            let incoming_content = if article.content.trim().is_empty() {
                String::new()
            } else {
                article.content.clone()
            };

            if let Some(ref key) = identity_key {
                if let Some(existing) = staged.iter_mut().find(|row| {
                    row.feed_url == feed_url && row.identity_key.as_deref() == Some(key.as_str())
                }) {
                    existing.article_id = incoming_article_id;
                    existing.link = non_blank_or(&incoming_link, &existing.link);
                    existing.title = non_blank_or(&incoming_title, &existing.title);
                    existing.summary = non_blank_or(&incoming_summary, &existing.summary);
                    existing.content = non_blank_or(&incoming_content, &existing.content);
                    existing.published_at = article.published_at.or(existing.published_at);
                    existing.raw_published_date = article
                        .raw_published_date
                        .clone()
                        .or_else(|| existing.raw_published_date.clone());
                    continue;
                }
            }

            next_id += 1;
            staged.push(StoredArticleRow {
                storage_id: next_id,
                feed_url: feed_url.to_string(),
                article_id: incoming_article_id,
                link: incoming_link,
                title: incoming_title,
                summary: incoming_summary,
                content: incoming_content,
                published_at: article.published_at,
                raw_published_date: article.raw_published_date.clone(),
                identity_key,
            });
        }

        state.next_storage_id = next_id;
        state.articles = staged;
        Ok(())
    }
}

#[async_trait(?Send)]
impl ArticleStateRepository for LocalStore {
    async fn is_read(&self, feed_url: &str, article_id: &str) -> Result<bool, String> {
        let state = self.inner.borrow();
        Ok(state
            .read_states
            .contains(&(feed_url.to_string(), article_id.to_string())))
    }

    async fn mark_as_read(&self, feed_url: &str, article_id: &str) -> Result<(), String> {
        let mut state = self.inner.borrow_mut();
        state
            .read_states
            .insert((feed_url.to_string(), article_id.to_string()));
        Ok(())
    }

    async fn mark_as_unread(&self, feed_url: &str, article_id: &str) -> Result<(), String> {
        let mut state = self.inner.borrow_mut();
        state
            .read_states
            .remove(&(feed_url.to_string(), article_id.to_string()));
        Ok(())
    }
}

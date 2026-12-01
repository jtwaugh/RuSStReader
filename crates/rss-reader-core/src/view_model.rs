// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use chrono::{DateTime, Local, Utc};
use url::Url;

use crate::error::{
    ArticleStorageOperation, DEFAULT_ARTICLE_LOAD_ERROR_MESSAGE,
    DEFAULT_BACKGROUND_REFRESH_ERROR_MESSAGE, FEED_SIZE_LIMIT_ERROR_MESSAGE,
    FEED_TIMEOUT_ERROR_MESSAGE, FeedError, MALFORMED_XML_ERROR_MESSAGE, OpmlError,
    SubscriptionError, UNSUPPORTED_FEED_FORMAT_ERROR_MESSAGE, http_error_message,
};
use crate::models::{AddSubscriptionResult, FeedItem, FeedSubscription, SubscriptionUrl};
use crate::opml::{
    OpmlExporter, OpmlImportEntry, OpmlImportExecutionResult, OpmlImportExecutionStatus,
    OpmlImportExecutor, OpmlImportPlanner, OpmlImportStatus, OpmlImporter,
};
use crate::services::{ArticleStateService, FeedService, SubscriptionService};
use crate::traits::{
    ArticleRepository, ArticleStateRepository, FeedReader, SubscriptionRepository,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleViewModel {
    pub item: FeedItem,
    pub is_read: bool,
}

impl ArticleViewModel {
    pub fn new(item: FeedItem, is_read: bool) -> Self {
        Self { item, is_read }
    }

    pub fn is_unread(&self) -> bool {
        !self.is_read
    }

    pub fn can_open_article_link(&self) -> bool {
        SubscriptionUrl::is_valid(&self.item.link)
    }

    pub fn display_content(&self) -> &str {
        if !self.item.content.trim().is_empty() {
            &self.item.content
        } else {
            &self.item.summary
        }
    }

    pub fn published_date_text(&self) -> String {
        if let Some(dt) = self.item.published_at {
            let local: DateTime<Local> = dt.with_timezone(&Local);
            return local.format("%Y-%m-%d %H:%M").to_string();
        }

        match self.item.raw_published_date.as_deref() {
            Some(raw) if !raw.trim().is_empty() => raw.to_string(),
            _ => "Publication date unknown".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionViewModel {
    pub item: FeedSubscription,
    pub title: String,
    pub last_retrieved: Option<DateTime<Utc>>,
    pub unread_count: Option<usize>,
    pub is_refreshing: bool,
    pub refresh_error: Option<String>,
    pub refresh_status: Option<String>,
}

impl SubscriptionViewModel {
    pub fn new(item: FeedSubscription) -> Self {
        let title = item.title.clone();
        let last_retrieved = item.last_retrieved;
        Self {
            item,
            title,
            last_retrieved,
            unread_count: None,
            is_refreshing: false,
            refresh_error: None,
            refresh_status: None,
        }
    }

    pub fn has_unread_count(&self) -> bool {
        self.unread_count.is_some()
    }

    pub fn feed_uri(&self) -> Option<Url> {
        if SubscriptionUrl::is_valid(&self.item.url) {
            Url::parse(&self.item.url).ok()
        } else {
            None
        }
    }

    pub fn last_retrieved_text(&self) -> String {
        match self.last_retrieved {
            Some(dt) => {
                let local: DateTime<Local> = dt.with_timezone(&Local);
                format!("Last retrieved: {}", local.format("%Y-%m-%d %H:%M"))
            }
            None => "Not yet retrieved".to_string(),
        }
    }

    pub fn set_title(&mut self, title: String) {
        self.item.title = title.clone();
        self.title = title;
    }

    pub fn set_last_retrieved(&mut self, dt: Option<DateTime<Utc>>) {
        self.item.last_retrieved = dt;
        self.last_retrieved = dt;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpmlNotificationViewModel {
    pub file_name: String,
    pub message: String,
    pub is_error: bool,
    pub generation: u64,
}

#[derive(Debug, Clone, Default)]
pub struct MainUiState {
    pub subscriptions: Vec<SubscriptionViewModel>,
    pub selected_subscription_url: Option<String>,
    pub articles: Vec<ArticleViewModel>,
    pub selected_article_index: Option<usize>,

    pub article_load_error: Option<String>,
    pub is_loading_articles: bool,
    pub is_refreshing_articles: bool,
    pub has_no_articles: bool,

    pub is_removing_subscription: bool,
    pub is_renaming_subscription: bool,
    pub subscription_rename_error: Option<String>,
    pub subscription_operation_error: Option<String>,
    pub article_state_error: Option<String>,

    pub is_importing_opml: bool,
    pub opml_import_status: Option<String>,
    pub opml_import_error: Option<String>,
    pub is_exporting_opml: bool,
    pub opml_export_status: Option<String>,
    pub opml_export_error: Option<String>,
    pub opml_notifications: Vec<OpmlNotificationViewModel>,
}

impl MainUiState {
    pub fn selected_subscription(&self) -> Option<&SubscriptionViewModel> {
        let url = self.selected_subscription_url.as_deref()?;
        self.subscriptions.iter().find(|s| s.item.url == url)
    }

    pub fn selected_subscription_mut(&mut self) -> Option<&mut SubscriptionViewModel> {
        let url = self.selected_subscription_url.clone()?;
        self.subscriptions.iter_mut().find(|s| s.item.url == url)
    }

    pub fn has_selected_subscription(&self) -> bool {
        self.selected_subscription().is_some()
    }

    pub fn has_no_selected_subscription(&self) -> bool {
        !self.has_selected_subscription()
    }

    pub fn selected_article(&self) -> Option<&ArticleViewModel> {
        let idx = self.selected_article_index?;
        self.articles.get(idx)
    }

    pub fn has_selected_article(&self) -> bool {
        self.selected_article().is_some()
    }

    pub fn has_no_selected_article(&self) -> bool {
        !self.has_selected_article()
    }

    pub fn can_mark_selected_article_as_read(&self) -> bool {
        self.selected_article().is_some_and(|a| !a.is_read)
    }

    pub fn can_mark_selected_article_as_unread(&self) -> bool {
        self.selected_article().is_some_and(|a| a.is_read)
    }

    pub fn can_remove_subscription(&self) -> bool {
        self.has_selected_subscription() && !self.is_removing_subscription
    }

    pub fn can_refresh_selected_feed(&self) -> bool {
        self.has_selected_subscription()
            && !self.is_loading_articles
            && !self.is_refreshing_articles
    }

    pub fn has_articles_awaiting_selection(&self) -> bool {
        self.has_selected_subscription()
            && self.has_no_selected_article()
            && !self.has_no_articles
            && !self.is_loading_articles
            && self.article_load_error.is_none()
    }

    pub fn has_opml_notifications(&self) -> bool {
        !self.opml_notifications.is_empty()
    }
}

/// Complete ViewModel / Controller mirroring `RssReader.App.ViewModels.MainViewModel`,
/// runnable both natively in unit tests and inside the WASM browser frontend.
pub struct MainViewModel<SR, FR, AR, ASR>
where
    SR: SubscriptionRepository,
    FR: FeedReader,
    AR: ArticleRepository,
    ASR: ArticleStateRepository,
{
    subscription_service: SubscriptionService<SR>,
    feed_service: FeedService<SR, FR, AR>,
    article_state_service: ArticleStateService<ASR>,
    state: Rc<RefCell<MainUiState>>,
    article_load_request_id: Rc<RefCell<u64>>,
    background_refreshes: Rc<RefCell<HashSet<String>>>,
    subscription_being_removed: Rc<RefCell<Option<String>>>,
    opml_notification_gen: Rc<RefCell<u64>>,
    on_change: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

impl<SR, FR, AR, ASR> Clone for MainViewModel<SR, FR, AR, ASR>
where
    SR: SubscriptionRepository + Clone,
    FR: FeedReader + Clone,
    AR: ArticleRepository + Clone,
    ASR: ArticleStateRepository + Clone,
{
    fn clone(&self) -> Self {
        Self {
            subscription_service: self.subscription_service.clone(),
            feed_service: self.feed_service.clone(),
            article_state_service: self.article_state_service.clone(),
            state: Rc::clone(&self.state),
            article_load_request_id: Rc::clone(&self.article_load_request_id),
            background_refreshes: Rc::clone(&self.background_refreshes),
            subscription_being_removed: Rc::clone(&self.subscription_being_removed),
            opml_notification_gen: Rc::clone(&self.opml_notification_gen),
            on_change: Rc::clone(&self.on_change),
        }
    }
}

impl<SR, FR, AR, ASR> MainViewModel<SR, FR, AR, ASR>
where
    SR: SubscriptionRepository,
    FR: FeedReader,
    AR: ArticleRepository,
    ASR: ArticleStateRepository,
{
    pub fn new(
        subscription_service: SubscriptionService<SR>,
        feed_service: FeedService<SR, FR, AR>,
        article_state_service: ArticleStateService<ASR>,
    ) -> Self {
        Self {
            subscription_service,
            feed_service,
            article_state_service,
            state: Rc::new(RefCell::new(MainUiState::default())),
            article_load_request_id: Rc::new(RefCell::new(0)),
            background_refreshes: Rc::new(RefCell::new(HashSet::new())),
            subscription_being_removed: Rc::new(RefCell::new(None)),
            opml_notification_gen: Rc::new(RefCell::new(0)),
            on_change: Rc::new(RefCell::new(None)),
        }
    }

    pub fn set_on_change<F: Fn() + 'static>(&self, callback: F) {
        *self.on_change.borrow_mut() = Some(Box::new(callback));
    }

    fn notify(&self) {
        if let Some(cb) = self.on_change.borrow().as_ref() {
            cb();
        }
    }

    pub fn with_state<T>(&self, f: impl FnOnce(&MainUiState) -> T) -> T {
        f(&self.state.borrow())
    }

    pub fn state_snapshot(&self) -> MainUiState {
        self.state.borrow().clone()
    }

    pub async fn load_subscriptions(&self) -> Result<(), SubscriptionError> {
        let subscriptions = self.subscription_service.get_all().await?;
        {
            let mut state = self.state.borrow_mut();
            for sub in subscriptions {
                let already_displayed = state
                    .subscriptions
                    .iter()
                    .any(|existing| existing.item.url.eq_ignore_ascii_case(&sub.url));
                if !already_displayed {
                    state.subscriptions.push(SubscriptionViewModel::new(sub));
                }
            }
        }
        self.notify();
        Ok(())
    }

    pub async fn add_subscription(&self, url: &str, title: &str) -> AddSubscriptionResult {
        let url_trimmed = url.trim();
        let mut subscription_title = title.trim().to_string();

        if !SubscriptionUrl::is_valid(url_trimmed) {
            return AddSubscriptionResult::InvalidUrl;
        }

        if subscription_title.is_empty() {
            subscription_title = url_trimmed.to_string();
            if let Ok(Some(discovered)) = self.feed_service.get_feed_title(url_trimmed).await {
                if !discovered.trim().is_empty() {
                    subscription_title = discovered.trim().to_string();
                }
            }
        }

        let subscription = FeedSubscription::new(url_trimmed, subscription_title);

        match self.subscription_service.add(subscription.clone()).await {
            Ok(true) => {
                {
                    let mut state = self.state.borrow_mut();
                    state
                        .subscriptions
                        .push(SubscriptionViewModel::new(subscription.clone()));
                    state.selected_subscription_url = Some(subscription.url.clone());
                }
                self.notify();
                AddSubscriptionResult::Success
            }
            Ok(false) => AddSubscriptionResult::AlreadyExists,
            Err(SubscriptionError::InvalidUrl) => AddSubscriptionResult::InvalidUrl,
            Err(_) => AddSubscriptionResult::Failed,
        }
    }

    /// Selects a subscription by URL and triggers initial article load (cached-first + network fetch).
    pub async fn select_subscription(&self, feed_url: Option<&str>) {
        match feed_url {
            Some(url) => {
                let maybe_sub = {
                    let mut state = self.state.borrow_mut();
                    let found = state
                        .subscriptions
                        .iter()
                        .find(|s| s.item.url == url)
                        .map(|s| s.item.clone());
                    state.selected_subscription_url = found.as_ref().map(|s| s.url.clone());
                    found
                };
                self.notify();
                if let Some(sub) = maybe_sub {
                    self.load_articles_safely(&sub, false).await;
                }
            }
            None => {
                self.clear_subscription_selection();
            }
        }
    }

    pub fn clear_subscription_selection(&self) {
        *self.article_load_request_id.borrow_mut() += 1;
        {
            let mut state = self.state.borrow_mut();
            state.selected_subscription_url = None;
            state.articles.clear();
            state.selected_article_index = None;
            state.article_load_error = None;
            state.is_loading_articles = false;
            state.has_no_articles = false;
            state.is_refreshing_articles = false;
            state.article_state_error = None;
        }
        self.notify();
    }

    pub fn select_article(&self, index: Option<usize>) {
        {
            let mut state = self.state.borrow_mut();
            state.selected_article_index = index.filter(|&i| i < state.articles.len());
            state.article_state_error = None;
        }
        self.notify();
    }

    pub fn clear_article_selection(&self) {
        self.select_article(None);
    }

    pub async fn refresh_selected_feed(&self) {
        let sub = {
            let state = self.state.borrow();
            if !state.can_refresh_selected_feed() {
                return;
            }
            state.selected_subscription().map(|s| s.item.clone())
        };

        if let Some(sub) = sub {
            self.load_articles_safely(&sub, true).await;
        }
    }

    async fn get_stored_article_view_models(
        &self,
        feed_url: &str,
    ) -> Result<Vec<ArticleViewModel>, FeedError> {
        let stored_items = self.feed_service.get_stored_items(feed_url).await?;
        let mut articles = Vec::with_capacity(stored_items.len());
        for item in stored_items {
            let is_read = self
                .article_state_service
                .is_read(feed_url, &item)
                .await
                .unwrap_or(false);
            articles.push(ArticleViewModel::new(item, is_read));
        }
        Ok(articles)
    }

    pub async fn load_articles_safely(&self, subscription: &FeedSubscription, is_refresh: bool) {
        let request_id = {
            let mut id = self.article_load_request_id.borrow_mut();
            *id += 1;
            *id
        };

        let (selected_article_id, selected_article_link) = {
            let mut state = self.state.borrow_mut();
            let prev_id = if is_refresh {
                state
                    .selected_article()
                    .map(|a| a.item.id.clone())
                    .filter(|s| !s.is_empty())
            } else {
                None
            };
            let prev_link = if is_refresh {
                state
                    .selected_article()
                    .map(|a| a.item.link.clone())
                    .filter(|s| !s.is_empty())
            } else {
                None
            };

            state.is_loading_articles = !is_refresh;
            state.is_refreshing_articles = is_refresh;
            if !is_refresh {
                state.articles.clear();
                state.selected_article_index = None;
                state.has_no_articles = false;
            }
            state.article_load_error = None;
            (prev_id, prev_link)
        };
        self.notify();

        let is_current = || *self.article_load_request_id.borrow() == request_id;

        // 1. Offline/cache-first load when selecting a feed
        if !is_refresh {
            if let Ok(stored_articles) =
                self.get_stored_article_view_models(&subscription.url).await
            {
                if !is_current() {
                    return;
                }
                let unread = stored_articles.iter().filter(|a| !a.is_read).count();
                {
                    let mut state = self.state.borrow_mut();
                    state.articles = stored_articles;
                    if let Some(sub_vm) = state
                        .subscriptions
                        .iter_mut()
                        .find(|s| s.item.url == subscription.url)
                    {
                        sub_vm.unread_count = Some(unread);
                    }
                }
                self.notify();
            } else if !is_current() {
                return;
            }
        }

        // 2. Fetch live articles from network and persist to local archive
        let retrieved = match self.feed_service.get_items(&subscription.url).await {
            Ok(items) => items,
            Err(err) => {
                if !is_current() {
                    return;
                }
                let error_msg = map_selected_feed_error(&err);
                {
                    let mut state = self.state.borrow_mut();
                    state.has_no_articles = false;
                    state.article_load_error = Some(error_msg);
                    state.is_loading_articles = false;
                    state.is_refreshing_articles = false;
                }
                self.notify();
                return;
            }
        };

        if !is_current() {
            return;
        }

        // 3. Reload combined archive from local storage
        let mut load_error: Option<String> = None;
        let articles = match self.feed_service.get_stored_items(&subscription.url).await {
            Ok(stored) => stored,
            Err(FeedError::Storage {
                operation: ArticleStorageOperation::Read,
                ..
            }) if !is_refresh => {
                if !is_current() {
                    return;
                }
                load_error = Some(
                    "Unable to read saved articles from local storage. Showing recently retrieved articles instead.".to_string(),
                );
                retrieved
            }
            Err(err) => {
                if !is_current() {
                    return;
                }
                let error_msg = map_selected_feed_error(&err);
                {
                    let mut state = self.state.borrow_mut();
                    state.has_no_articles = false;
                    state.article_load_error = Some(error_msg);
                    state.is_loading_articles = false;
                    state.is_refreshing_articles = false;
                }
                self.notify();
                return;
            }
        };

        if !is_current() {
            return;
        }

        // 4. Hydrate read states
        let mut loaded_articles = Vec::with_capacity(articles.len());
        let mut unread_count = 0usize;
        for article in articles {
            let is_read = self
                .article_state_service
                .is_read(&subscription.url, &article)
                .await
                .unwrap_or(false);
            if !is_current() {
                return;
            }
            if !is_read {
                unread_count += 1;
            }
            loaded_articles.push(ArticleViewModel::new(article, is_read));
        }

        if !is_current() {
            return;
        }

        let restored_selection = loaded_articles.iter().position(|article| {
            selected_article_id
                .as_deref()
                .is_some_and(|id| article.item.id == id)
                || selected_article_link
                    .as_deref()
                    .is_some_and(|link| article.item.link == link)
        });

        {
            let mut state = self.state.borrow_mut();
            state.articles = loaded_articles;
            state.selected_article_index = restored_selection;
            state.has_no_articles = state.articles.is_empty();
            state.article_load_error = load_error.clone();
            if let Some(sub_vm) = state
                .subscriptions
                .iter_mut()
                .find(|s| s.item.url == subscription.url)
            {
                sub_vm.unread_count = Some(unread_count);
            }
        }

        if load_error.is_none() {
            let now = Utc::now();
            if let Ok(true) = self
                .subscription_service
                .update_last_retrieved(&subscription.url, now)
                .await
            {
                let mut state = self.state.borrow_mut();
                if let Some(sub_vm) = state
                    .subscriptions
                    .iter_mut()
                    .find(|s| s.item.url == subscription.url)
                {
                    sub_vm.set_last_retrieved(Some(now));
                }
            }
        }

        if is_current() {
            let mut state = self.state.borrow_mut();
            state.is_loading_articles = false;
            state.is_refreshing_articles = false;
        }
        self.notify();
    }

    pub async fn remove_subscription(&self, feed_url: &str) -> bool {
        {
            let mut state = self.state.borrow_mut();
            if state.is_removing_subscription {
                return false;
            }
            state.is_removing_subscription = true;
            state.subscription_operation_error = None;
        }
        *self.subscription_being_removed.borrow_mut() = Some(feed_url.to_string());
        self.notify();

        let result = match self.subscription_service.remove(feed_url).await {
            Ok(true) => {
                let was_selected = self
                    .state
                    .borrow()
                    .selected_subscription_url
                    .as_deref()
                    == Some(feed_url);
                if was_selected {
                    self.clear_subscription_selection();
                }
                {
                    let mut state = self.state.borrow_mut();
                    state.subscriptions.retain(|s| s.item.url != feed_url);
                }
                true
            }
            Ok(false) => {
                self.state.borrow_mut().subscription_operation_error =
                    Some("The subscription could not be found.".to_string());
                false
            }
            Err(_) => {
                self.state.borrow_mut().subscription_operation_error =
                    Some("Unable to remove the subscription. Please try again.".to_string());
                false
            }
        };

        self.state.borrow_mut().is_removing_subscription = false;
        *self.subscription_being_removed.borrow_mut() = None;
        self.notify();
        result
    }

    pub async fn rename_subscription(&self, feed_url: &str, new_title: &str) -> bool {
        {
            let mut state = self.state.borrow_mut();
            if state.is_renaming_subscription {
                return false;
            }
            state.is_renaming_subscription = true;
            state.subscription_rename_error = None;
        }
        self.notify();

        let result = match self.subscription_service.rename(feed_url, new_title).await {
            Ok(true) => {
                let trimmed = new_title.trim().to_string();
                let mut state = self.state.borrow_mut();
                if let Some(sub) = state
                    .subscriptions
                    .iter_mut()
                    .find(|s| s.item.url == feed_url)
                {
                    sub.set_title(trimmed);
                }
                true
            }
            Ok(false) => {
                self.state.borrow_mut().subscription_rename_error =
                    Some("The subscription could not be found.".to_string());
                false
            }
            Err(_) => {
                self.state.borrow_mut().subscription_rename_error =
                    Some("Unable to rename the subscription. Please try again.".to_string());
                false
            }
        };

        self.state.borrow_mut().is_renaming_subscription = false;
        self.notify();
        result
    }

    pub async fn refresh_subscription_in_background(&self, feed_url: &str) {
        let key = feed_url.to_ascii_lowercase();
        {
            let mut active = self.background_refreshes.borrow_mut();
            if !active.insert(key.clone()) {
                return;
            }
        }

        let still_active = || {
            let being_removed = self
                .subscription_being_removed
                .borrow()
                .as_deref()
                .is_some_and(|u| u == feed_url);
            if being_removed {
                return false;
            }
            self.state
                .borrow()
                .subscriptions
                .iter()
                .any(|s| s.item.url == feed_url)
        };

        {
            let mut state = self.state.borrow_mut();
            if let Some(sub) = state
                .subscriptions
                .iter_mut()
                .find(|s| s.item.url == feed_url)
            {
                sub.is_refreshing = true;
                sub.refresh_status = None;
                sub.refresh_error = None;
            }
        }
        self.notify();

        let outcome: Result<(), FeedError> = async {
            self.feed_service.get_items(feed_url).await?;
            if !still_active() {
                return Ok(());
            }

            let stored_articles = self.get_stored_article_view_models(feed_url).await?;
            if !still_active() {
                return Ok(());
            }

            let unread = stored_articles.iter().filter(|a| a.is_unread()).count();
            {
                let mut state = self.state.borrow_mut();
                if let Some(sub) = state
                    .subscriptions
                    .iter_mut()
                    .find(|s| s.item.url == feed_url)
                {
                    sub.unread_count = Some(unread);
                }
            }

            let now = Utc::now();
            let updated = self
                .subscription_service
                .update_last_retrieved(feed_url, now)
                .await
                .unwrap_or(false);

            if !updated || !still_active() {
                return Ok(());
            }

            {
                let mut state = self.state.borrow_mut();
                if let Some(sub) = state
                    .subscriptions
                    .iter_mut()
                    .find(|s| s.item.url == feed_url)
                {
                    sub.set_last_retrieved(Some(now));
                    sub.refresh_status = Some("Refreshed successfully.".to_string());
                }
            }

            Ok(())
        }
        .await;

        if let Err(err) = outcome {
            if still_active() {
                let error_msg = map_background_refresh_error(&err);
                let mut state = self.state.borrow_mut();
                if let Some(sub) = state
                    .subscriptions
                    .iter_mut()
                    .find(|s| s.item.url == feed_url)
                {
                    sub.refresh_error = Some(error_msg);
                }
            }
        }

        {
            let mut state = self.state.borrow_mut();
            if let Some(sub) = state
                .subscriptions
                .iter_mut()
                .find(|s| s.item.url == feed_url)
            {
                sub.is_refreshing = false;
            }
        }
        self.background_refreshes.borrow_mut().remove(&key);
        self.notify();
    }

    pub async fn set_selected_article_read_state(&self, is_read: bool) {
        let idx = self.state.borrow().selected_article_index;
        if let Some(index) = idx {
            self.set_article_read_state(index, is_read).await;
        }
    }

    pub async fn set_article_read_state(&self, article_index: usize, is_read: bool) {
        let (feed_url, item) = {
            let state = self.state.borrow();
            let Some(url) = state.selected_subscription_url.clone() else {
                return;
            };
            let Some(article) = state.articles.get(article_index) else {
                return;
            };
            (url, article.item.clone())
        };

        self.state.borrow_mut().article_state_error = None;

        let res = if is_read {
            self.article_state_service
                .mark_as_read(&feed_url, &item)
                .await
        } else {
            self.article_state_service
                .mark_as_unread(&feed_url, &item)
                .await
        };

        match res {
            Ok(()) => {
                let mut state = self.state.borrow_mut();
                if state.selected_subscription_url.as_deref() == Some(feed_url.as_str()) {
                    if let Some(article) = state.articles.get_mut(article_index) {
                        let was_read = article.is_read;
                        article.is_read = is_read;
                        if was_read != is_read {
                            if let Some(sub) = state
                                .subscriptions
                                .iter_mut()
                                .find(|s| s.item.url == feed_url)
                            {
                                if let Some(count) = sub.unread_count {
                                    sub.unread_count = Some(if is_read {
                                        count.saturating_sub(1)
                                    } else {
                                        count + 1
                                    });
                                }
                            }
                        }
                    }
                }
            }
            Err(_) => {
                self.state.borrow_mut().article_state_error = Some(
                    "Unable to update the article's read status. Please try again.".to_string(),
                );
            }
        }
        self.notify();
    }

    pub async fn prepare_opml_import(&self, xml: &str) -> Result<Vec<OpmlImportEntry>, OpmlError> {
        let candidates = OpmlImporter::import(xml)?;
        let existing = self
            .subscription_service
            .get_all()
            .await
            .map_err(|e| OpmlError::InvalidFormat(e.to_string()))?;
        Ok(OpmlImportPlanner::plan(&candidates, &existing))
    }

    pub async fn execute_opml_import(
        &self,
        entries: &[OpmlImportEntry],
    ) -> Vec<OpmlImportExecutionResult> {
        {
            let mut state = self.state.borrow_mut();
            state.is_importing_opml = true;
            state.opml_import_status = None;
            state.opml_import_error = None;
        }
        self.notify();

        let results = OpmlImportExecutor::execute(entries, &self.subscription_service).await;
        let _ = self.load_subscriptions().await;

        let added = results
            .iter()
            .filter(|r| r.status == OpmlImportExecutionStatus::Added)
            .count();
        let already_subscribed = results
            .iter()
            .filter(|r| {
                r.status == OpmlImportExecutionStatus::Skipped
                    && r.planned_status == OpmlImportStatus::AlreadySubscribed
            })
            .count();
        let duplicates = results
            .iter()
            .filter(|r| {
                r.status == OpmlImportExecutionStatus::Skipped
                    && r.planned_status == OpmlImportStatus::DuplicateInFile
            })
            .count();
        let invalid = results
            .iter()
            .filter(|r| {
                r.status == OpmlImportExecutionStatus::Skipped
                    && r.planned_status == OpmlImportStatus::InvalidUrl
            })
            .count();
        let failed = results
            .iter()
            .filter(|r| r.status == OpmlImportExecutionStatus::Failed)
            .count();

        let word = if added == 1 {
            "subscription"
        } else {
            "subscriptions"
        };
        let mut status = format!("Imported {added} {word}.");
        if already_subscribed > 0 {
            status.push_str(&format!(" Already subscribed: {already_subscribed}."));
        }
        if duplicates > 0 {
            status.push_str(&format!(" Duplicates in file: {duplicates}."));
        }
        if invalid > 0 {
            status.push_str(&format!(" Invalid URLs: {invalid}."));
        }
        if failed > 0 {
            status.push_str(&format!(" Failed: {failed}."));
        }

        {
            let mut state = self.state.borrow_mut();
            state.is_importing_opml = false;
            state.opml_import_status = Some(status);
        }
        self.notify();
        results
    }

    pub async fn export_opml(&self) -> Result<String, SubscriptionError> {
        let subscriptions = self.subscription_service.get_all().await?;
        Ok(OpmlExporter::export(&subscriptions))
    }

    pub fn set_export_state(
        &self,
        is_exporting: bool,
        status: Option<String>,
        error: Option<String>,
    ) {
        {
            let mut state = self.state.borrow_mut();
            state.is_exporting_opml = is_exporting;
            state.opml_export_status = status;
            state.opml_export_error = error;
        }
        self.notify();
    }

    /// Shows or updates a notification for `file_name` and returns its unique `generation` token
    /// for expiring the notification later.
    pub fn show_opml_notification(&self, file_name: &str, message: &str, is_error: bool) -> u64 {
        let generation = {
            let mut g = self.opml_notification_gen.borrow_mut();
            *g += 1;
            *g
        };

        {
            let mut state = self.state.borrow_mut();
            if let Some(existing) = state
                .opml_notifications
                .iter_mut()
                .find(|n| n.file_name == file_name)
            {
                existing.message = message.to_string();
                existing.is_error = is_error;
                existing.generation = generation;
            } else {
                state.opml_notifications.push(OpmlNotificationViewModel {
                    file_name: file_name.to_string(),
                    message: message.to_string(),
                    is_error,
                    generation,
                });
            }
        }
        self.notify();
        generation
    }

    pub fn expire_opml_notification(&self, file_name: &str, generation: u64) {
        let removed = {
            let mut state = self.state.borrow_mut();
            let before = state.opml_notifications.len();
            state
                .opml_notifications
                .retain(|n| !(n.file_name == file_name && n.generation == generation));
            state.opml_notifications.len() != before
        };
        if removed {
            self.notify();
        }
    }
}

fn map_selected_feed_error(err: &FeedError) -> String {
    match err {
        FeedError::Timeout | FeedError::TitleTimeout => FEED_TIMEOUT_ERROR_MESSAGE.to_string(),
        FeedError::Storage { operation, .. } => match operation {
            ArticleStorageOperation::Read => {
                "Unable to read saved articles from local storage.".to_string()
            }
            ArticleStorageOperation::Write => {
                "Unable to save retrieved articles. Your previously saved articles are still available.".to_string()
            }
        },
        FeedError::Http { status, .. } => {
            http_error_message(*status, DEFAULT_ARTICLE_LOAD_ERROR_MESSAGE)
        }
        FeedError::SizeLimitExceeded => FEED_SIZE_LIMIT_ERROR_MESSAGE.to_string(),
        FeedError::MalformedXml(_) => MALFORMED_XML_ERROR_MESSAGE.to_string(),
        FeedError::UnsupportedFormat(_) => UNSUPPORTED_FEED_FORMAT_ERROR_MESSAGE.to_string(),
        _ => DEFAULT_ARTICLE_LOAD_ERROR_MESSAGE.to_string(),
    }
}

fn map_background_refresh_error(err: &FeedError) -> String {
    match err {
        FeedError::Timeout | FeedError::TitleTimeout => FEED_TIMEOUT_ERROR_MESSAGE.to_string(),
        FeedError::Storage { operation, .. } => match operation {
            ArticleStorageOperation::Read => {
                "Unable to read saved articles from local storage.".to_string()
            }
            ArticleStorageOperation::Write => {
                "Unable to save retrieved articles to local storage.".to_string()
            }
        },
        FeedError::Http { status, .. } => {
            http_error_message(*status, DEFAULT_BACKGROUND_REFRESH_ERROR_MESSAGE)
        }
        FeedError::SizeLimitExceeded => FEED_SIZE_LIMIT_ERROR_MESSAGE.to_string(),
        FeedError::MalformedXml(_) => MALFORMED_XML_ERROR_MESSAGE.to_string(),
        FeedError::UnsupportedFormat(_) => UNSUPPORTED_FEED_FORMAT_ERROR_MESSAGE.to_string(),
        _ => DEFAULT_BACKGROUND_REFRESH_ERROR_MESSAGE.to_string(),
    }
}

// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use futures::executor::block_on;

use rss_reader_core::{
    AddSubscriptionResult, ArticleRepository, ArticleStateRepository, ArticleStateService,
    ArticleViewModel, FeedError, FeedItem, FeedReader, FeedService, FeedSubscription, LocalStore,
    MainViewModel, SubscriptionService, SubscriptionViewModel,
};

#[derive(Clone, Default)]
struct MockFeedReader {
    responses: Rc<RefCell<HashMap<String, Result<Vec<FeedItem>, FeedError>>>>,
    titles: Rc<RefCell<HashMap<String, Result<Option<String>, FeedError>>>>,
    title_read_count: Rc<RefCell<usize>>,
}

impl MockFeedReader {
    fn set_response(&self, url: &str, res: Result<Vec<FeedItem>, FeedError>) {
        self.responses.borrow_mut().insert(url.to_string(), res);
    }
    fn set_title(&self, url: &str, res: Result<Option<String>, FeedError>) {
        self.titles.borrow_mut().insert(url.to_string(), res);
    }
}

#[async_trait(?Send)]
impl FeedReader for MockFeedReader {
    async fn read(&self, feed_url: &str) -> Result<Vec<FeedItem>, FeedError> {
        self.responses
            .borrow()
            .get(feed_url)
            .cloned()
            .unwrap_or_else(|| Ok(vec![]))
    }

    async fn read_title(&self, feed_url: &str) -> Result<Option<String>, FeedError> {
        *self.title_read_count.borrow_mut() += 1;
        self.titles
            .borrow()
            .get(feed_url)
            .cloned()
            .unwrap_or(Ok(None))
    }
}

#[derive(Clone)]
struct FlakyStateRepo {
    inner: LocalStore,
    fail_next: Rc<RefCell<bool>>,
}

#[async_trait(?Send)]
impl ArticleStateRepository for FlakyStateRepo {
    async fn is_read(&self, feed_url: &str, article_id: &str) -> Result<bool, String> {
        self.inner.is_read(feed_url, article_id).await
    }
    async fn mark_as_read(&self, feed_url: &str, article_id: &str) -> Result<(), String> {
        if *self.fail_next.borrow() {
            return Err("simulated failure".into());
        }
        self.inner.mark_as_read(feed_url, article_id).await
    }
    async fn mark_as_unread(&self, feed_url: &str, article_id: &str) -> Result<(), String> {
        if *self.fail_next.borrow() {
            return Err("simulated failure".into());
        }
        self.inner.mark_as_unread(feed_url, article_id).await
    }
}

#[derive(Clone)]
struct FlakyArticleRepo {
    inner: LocalStore,
    fail_reads: Rc<RefCell<usize>>,
    fail_writes: Rc<RefCell<bool>>,
}

#[async_trait(?Send)]
impl ArticleRepository for FlakyArticleRepo {
    async fn get_by_feed(&self, feed_url: &str) -> Result<Vec<FeedItem>, String> {
        let mut remaining = self.fail_reads.borrow_mut();
        if *remaining > 0 {
            *remaining -= 1;
            return Err("read error".into());
        }
        self.inner.get_by_feed(feed_url).await
    }
    async fn save(&self, feed_url: &str, articles: &[FeedItem]) -> Result<(), String> {
        if *self.fail_writes.borrow() {
            return Err("write error".into());
        }
        self.inner.save(feed_url, articles).await
    }
}

#[test]
fn article_view_model_display_and_dates() {
    let parsed_item = FeedItem {
        title: "A".into(),
        link: "https://example.com/a".into(),
        summary: "Summary text".into(),
        content: "Full content".into(),
        published_at: Some(Utc.with_ymd_and_hms(2026, 11, 9, 23, 2, 7).unwrap()),
        raw_published_date: Some("Raw date ignored when parsed".into()),
        ..Default::default()
    };
    let vm = ArticleViewModel::new(parsed_item, false);
    assert!(vm.is_unread());
    assert!(vm.can_open_article_link());
    assert_eq!(vm.display_content(), "Full content");
    assert_ne!(vm.published_date_text(), "Raw date ignored when parsed");
    assert_ne!(vm.published_date_text(), "Publication date unknown");

    let raw_only = FeedItem {
        summary: "Summary fallback".into(),
        raw_published_date: Some("Sometime after the purple moon".into()),
        ..Default::default()
    };
    let vm_raw = ArticleViewModel::new(raw_only, true);
    assert!(!vm_raw.can_open_article_link());
    assert_eq!(vm_raw.display_content(), "Summary fallback");
    assert_eq!(
        vm_raw.published_date_text(),
        "Sometime after the purple moon"
    );

    let blank_raw = FeedItem {
        raw_published_date: Some("   \t ".into()),
        ..Default::default()
    };
    assert_eq!(
        ArticleViewModel::new(blank_raw, false).published_date_text(),
        "Publication date unknown"
    );
}

#[test]
fn subscription_view_model_feed_uri_and_last_retrieved() {
    let valid = SubscriptionViewModel::new(FeedSubscription::new(
        "https://example.com/feed.xml",
        "Example",
    ));
    assert!(valid.feed_uri().is_some());
    assert_eq!(valid.last_retrieved_text(), "Not yet retrieved");
    assert!(!valid.has_unread_count());

    let invalid = SubscriptionViewModel::new(FeedSubscription::new("ftp://bad/feed", "Bad"));
    assert!(invalid.feed_uri().is_none());
}

#[test]
fn main_view_model_add_discover_rename_remove_and_offline_cache() {
    block_on(async {
        let store = LocalStore::new();
        let reader = MockFeedReader::default();
        reader.set_title("https://auto.example.com/rss", Ok(Some("Auto Title".into())));
        reader.set_title(
            "https://fail-title.example.com/rss",
            Err(FeedError::Timeout),
        );

        let sub_service = SubscriptionService::new(store.clone());
        let feed_service = FeedService::new(sub_service.clone(), reader.clone(), store.clone());
        let state_service = ArticleStateService::new(store.clone());
        let vm = MainViewModel::new(sub_service, feed_service, state_service);

        // Custom title skips title discovery
        let res = vm
            .add_subscription("https://custom.example.com/rss", "Custom Name")
            .await;
        assert_eq!(res, AddSubscriptionResult::Success);
        assert_eq!(*reader.title_read_count.borrow(), 0);

        // Blank title discovers feed title
        let res = vm.add_subscription("https://auto.example.com/rss", "").await;
        assert_eq!(res, AddSubscriptionResult::Success);
        assert_eq!(*reader.title_read_count.borrow(), 1);
        assert_eq!(
            vm.state_snapshot().subscriptions[1].title,
            "Auto Title"
        );

        // Failed title discovery falls back to URL
        let res = vm
            .add_subscription("https://fail-title.example.com/rss", "")
            .await;
        assert_eq!(res, AddSubscriptionResult::Success);
        assert_eq!(
            vm.state_snapshot().subscriptions[2].title,
            "https://fail-title.example.com/rss"
        );

        // Duplicate & invalid URL results
        assert_eq!(
            vm.add_subscription("https://auto.example.com/rss/", "").await,
            AddSubscriptionResult::AlreadyExists
        );
        assert_eq!(
            vm.add_subscription("not-a-url", "Bad").await,
            AddSubscriptionResult::InvalidUrl
        );

        // Rename & Remove
        assert!(
            vm.rename_subscription("https://auto.example.com/rss", "  New Auto  ")
                .await
        );
        assert_eq!(vm.state_snapshot().subscriptions[1].title, "New Auto");
        assert!(
            !vm.rename_subscription("https://missing.example.com/rss", "X")
                .await
        );
        assert_eq!(
            vm.state_snapshot().subscription_rename_error.as_deref(),
            Some("The subscription could not be found.")
        );

        // Load articles online, then go offline -> cached articles remain visible alongside error
        reader.set_response(
            "https://auto.example.com/rss",
            Ok(vec![FeedItem {
                id: "1".into(),
                title: "Cached Article".into(),
                link: "https://auto.example.com/1".into(),
                feed_url: "https://auto.example.com/rss".into(),
                ..Default::default()
            }]),
        );
        vm.select_subscription(Some("https://auto.example.com/rss"))
            .await;
        assert_eq!(vm.state_snapshot().articles.len(), 1);
        assert!(vm.state_snapshot().article_load_error.is_none());
        assert!(vm.state_snapshot().selected_subscription().unwrap().last_retrieved.is_some());

        // Select article, then refresh while remote returns empty -> archive & selection preserved!
        vm.select_article(Some(0));
        reader.set_response("https://auto.example.com/rss", Ok(vec![]));
        vm.refresh_selected_feed().await;
        let snap = vm.state_snapshot();
        assert_eq!(snap.articles.len(), 1);
        assert_eq!(snap.selected_article_index, Some(0));
        assert!(!snap.has_no_articles);

        // Simulate HTTP 404 on select -> cached article still displayed with exact HTTP 404 message
        vm.clear_subscription_selection();
        reader.set_response(
            "https://auto.example.com/rss",
            Err(FeedError::Http {
                status: Some(404),
                message: "Not Found".into(),
            }),
        );
        vm.select_subscription(Some("https://auto.example.com/rss"))
            .await;
        let snap = vm.state_snapshot();
        assert_eq!(snap.articles.len(), 1);
        assert_eq!(
            snap.article_load_error.as_deref(),
            Some("Feed not found (HTTP 404). Check whether the subscription URL is still correct.")
        );
        assert!(!snap.has_no_articles);

        // Remove currently selected subscription clears selection
        assert!(vm.remove_subscription("https://auto.example.com/rss").await);
        let snap = vm.state_snapshot();
        assert!(snap.selected_subscription_url.is_none());
        assert!(snap.articles.is_empty());
    });
}

#[test]
fn main_view_model_error_messages_and_read_state_recovery() {
    block_on(async {
        let store = LocalStore::new();
        let flaky_state = FlakyStateRepo {
            inner: store.clone(),
            fail_next: Rc::new(RefCell::new(true)),
        };
        let reader = MockFeedReader::default();
        let url = "https://errors.example.com/rss";

        let sub_service = SubscriptionService::new(store.clone());
        let feed_service = FeedService::new(sub_service.clone(), reader.clone(), store.clone());
        let state_service = ArticleStateService::new(flaky_state.clone());
        let vm = MainViewModel::new(sub_service, feed_service, state_service);

        vm.add_subscription(url, "Errors Feed").await;

        let cases = [
            (
                FeedError::Http { status: Some(403), message: String::new() },
                "Feed access denied (HTTP 403). The server refused the request.",
            ),
            (
                FeedError::Http { status: Some(429), message: String::new() },
                "Feed temporarily rate-limited (HTTP 429). Wait a while before refreshing again.",
            ),
            (
                FeedError::Http { status: Some(500), message: String::new() },
                "Feed server error (HTTP 500). The server encountered an internal error. Try again later.",
            ),
            (
                FeedError::Timeout,
                "Feed retrieval timed out. The server took too long to respond. Try again later.",
            ),
            (
                FeedError::SizeLimitExceeded,
                "The feed exceeds the maximum supported size of 10 MiB.",
            ),
            (
                FeedError::MalformedXml("bad".into()),
                "Unable to parse the feed. The server returned malformed XML.",
            ),
            (
                FeedError::UnsupportedFormat("html".into()),
                "Unable to parse the feed. The server returned an unsupported feed format.",
            ),
        ];

        for (err, expected) in cases {
            reader.set_response(url, Err(err.clone()));
            vm.select_subscription(Some(url)).await;
            assert_eq!(vm.state_snapshot().article_load_error.as_deref(), Some(expected));

            vm.refresh_subscription_in_background(url).await;
            assert_eq!(
                vm.state_snapshot().subscriptions[0].refresh_error.as_deref(),
                Some(expected)
            );
        }

        // Load a real article and verify read-state error & recovery
        reader.set_response(
            url,
            Ok(vec![FeedItem {
                id: "art-1".into(),
                title: "Article 1".into(),
                feed_url: url.into(),
                ..Default::default()
            }]),
        );
        vm.select_subscription(Some(url)).await;
        vm.select_article(Some(0));

        // Fails first
        vm.set_selected_article_read_state(true).await;
        let snap = vm.state_snapshot();
        assert!(!snap.articles[0].is_read);
        assert_eq!(snap.subscriptions[0].unread_count, Some(1));
        assert_eq!(
            snap.article_state_error.as_deref(),
            Some("Unable to update the article's read status. Please try again.")
        );

        // Succeeds next & clears error
        *flaky_state.fail_next.borrow_mut() = false;
        vm.set_selected_article_read_state(true).await;
        let snap = vm.state_snapshot();
        assert!(snap.articles[0].is_read);
        assert_eq!(snap.subscriptions[0].unread_count, Some(0));
        assert!(snap.article_state_error.is_none());

        // Background refresh success
        vm.refresh_subscription_in_background(url).await;
        let snap = vm.state_snapshot();
        assert_eq!(
            snap.subscriptions[0].refresh_status.as_deref(),
            Some("Refreshed successfully.")
        );
        assert!(snap.subscriptions[0].refresh_error.is_none());
    });
}

#[test]
fn main_view_model_storage_read_write_fallback_and_opml_status() {
    block_on(async {
        let store = LocalStore::new();
        let flaky_articles = FlakyArticleRepo {
            inner: store.clone(),
            fail_reads: Rc::new(RefCell::new(2)), // fails both initial and post-fetch read
            fail_writes: Rc::new(RefCell::new(false)),
        };
        let reader = MockFeedReader::default();
        let url = "https://storage.example.com/rss";
        reader.set_response(
            url,
            Ok(vec![FeedItem {
                id: "1".into(),
                title: "Fresh".into(),
                feed_url: url.into(),
                ..Default::default()
            }]),
        );

        let sub_service = SubscriptionService::new(store.clone());
        let feed_service =
            FeedService::new(sub_service.clone(), reader.clone(), flaky_articles.clone());
        let state_service = ArticleStateService::new(store.clone());
        let vm = MainViewModel::new(sub_service, feed_service, state_service);

        vm.add_subscription(url, "Storage Feed").await;
        vm.select_subscription(Some(url)).await;
        let snap = vm.state_snapshot();
        assert_eq!(snap.articles.len(), 1);
        assert_eq!(
            snap.article_load_error.as_deref(),
            Some("Unable to read saved articles from local storage. Showing recently retrieved articles instead.")
        );
        assert!(snap.subscriptions[0].last_retrieved.is_none());

        // Write failure message
        *flaky_articles.fail_writes.borrow_mut() = true;
        vm.refresh_selected_feed().await;
        assert_eq!(
            vm.state_snapshot().article_load_error.as_deref(),
            Some("Unable to save retrieved articles. Your previously saved articles are still available.")
        );

        // OPML import status formatting (singular + skipped reasons)
        let opml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<opml version="2.0">
  <body>
    <outline text="Brand New" xmlUrl="https://brandnew.example.com/rss" />
    <outline text="Dup" xmlUrl="https://brandnew.example.com/rss/" />
    <outline text="Existing" xmlUrl="{url}" />
    <outline text="Bad" xmlUrl="not-valid" />
  </body>
</opml>"#
        );
        let plan = vm.prepare_opml_import(&opml).await.unwrap();
        vm.execute_opml_import(&plan).await;
        assert_eq!(
            vm.state_snapshot().opml_import_status.as_deref(),
            Some("Imported 1 subscription. Already subscribed: 1. Duplicates in file: 1. Invalid URLs: 1.")
        );
    });
}

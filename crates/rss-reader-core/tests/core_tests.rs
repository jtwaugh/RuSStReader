// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use chrono::{Duration, TimeZone, Utc};
use futures::executor::block_on;
use url::Url;

use rss_reader_core::{
    ArticleIdentity, ArticleRepository, ArticleStateService, ArticleStorageOperation, FeedError,
    FeedItem, FeedParser, FeedReader, FeedService, FeedSubscription, LocalStore, OpmlError,
    OpmlExporter, OpmlImportEntry, OpmlImportExecutionStatus, OpmlImportExecutor,
    OpmlImportPlanner, OpmlImportStatus, OpmlImporter, SubscriptionError, SubscriptionRepository,
    SubscriptionService, SubscriptionUrl,
};

// ---------------------------------------------------------------------------
// URL validation & matching
// ---------------------------------------------------------------------------

#[test]
fn subscription_url_validation() {
    assert!(SubscriptionUrl::is_valid("https://example.com/feed.xml"));
    assert!(SubscriptionUrl::is_valid("http://example.com/feed.xml"));
    assert!(SubscriptionUrl::is_valid("HTTPS://example.com/feed.xml"));

    assert!(!SubscriptionUrl::is_valid("google.com"));
    assert!(!SubscriptionUrl::is_valid("not-a-valid-url"));
    assert!(!SubscriptionUrl::is_valid("not a valid url"));
    assert!(!SubscriptionUrl::is_valid(""));
    assert!(!SubscriptionUrl::is_valid("/relative/feed.xml"));
    assert!(!SubscriptionUrl::is_valid("feeds/example.xml"));
    assert!(!SubscriptionUrl::is_valid("ftp://example.com/feed.xml"));
    assert!(!SubscriptionUrl::is_valid("file:///tmp/feed.xml"));
}

#[test]
fn subscription_url_matching() {
    assert!(SubscriptionUrl::matches(
        "https://example.com/feed",
        "https://example.com/feed"
    ));
    assert!(SubscriptionUrl::matches(
        "https://example.com/feed",
        "https://example.com/feed/"
    ));
    assert!(SubscriptionUrl::matches(
        "https://example.com/feed",
        "HTTPS://EXAMPLE.COM/FEED"
    ));
    assert!(SubscriptionUrl::matches(
        "https://example.com/feed.xml",
        "https://EXAMPLE.COM/feed.xml/"
    ));
    assert!(!SubscriptionUrl::matches(
        "https://example.com/feed-a",
        "https://example.com/feed-b"
    ));
}

// ---------------------------------------------------------------------------
// Article identity & read state
// ---------------------------------------------------------------------------

#[test]
fn article_identity_resolution() {
    let with_id = FeedItem {
        id: "guid-1".into(),
        link: "https://example.com/1".into(),
        ..Default::default()
    };
    assert_eq!(ArticleIdentity::get_id(&with_id), Some("guid-1"));

    let blank_id = FeedItem {
        id: "   ".into(),
        link: "https://example.com/2".into(),
        ..Default::default()
    };
    assert_eq!(
        ArticleIdentity::get_id(&blank_id),
        Some("https://example.com/2")
    );

    let neither = FeedItem {
        id: "  ".into(),
        link: "\t".into(),
        ..Default::default()
    };
    assert_eq!(ArticleIdentity::get_id(&neither), None);
}

#[test]
fn article_state_service_isolation_idempotency_and_persistence() {
    block_on(async {
        let store = LocalStore::new();
        let state_service = ArticleStateService::new(store.clone());

        let item_a = FeedItem {
            id: "story-1".into(),
            link: "https://example.com/1".into(),
            title: "Story 1".into(),
            ..Default::default()
        };
        let no_id = FeedItem {
            title: "Anonymous".into(),
            ..Default::default()
        };

        assert!(!state_service.is_read("https://feed-a.test", &item_a).await.unwrap());
        assert!(!state_service.is_read("https://feed-a.test", &no_id).await.unwrap());

        // No-identity mark is a safe no-op
        state_service.mark_as_read("https://feed-a.test", &no_id).await.unwrap();
        assert!(!state_service.is_read("https://feed-a.test", &no_id).await.unwrap());

        // Mark read twice (idempotent)
        state_service.mark_as_read("https://feed-a.test", &item_a).await.unwrap();
        state_service.mark_as_read("https://feed-a.test", &item_a).await.unwrap();
        assert!(state_service.is_read("https://feed-a.test", &item_a).await.unwrap());
        // Isolated across feeds
        assert!(!state_service.is_read("https://feed-b.test", &item_a).await.unwrap());

        // Round-trip through JSON snapshot (simulating restart)
        let snapshot_json = store.to_json().unwrap();
        let reopened = LocalStore::from_json(&snapshot_json).unwrap();
        let reopened_state = ArticleStateService::new(reopened);

        // Content mutation with same Id preserves read state
        let mutated = FeedItem {
            id: "story-1".into(),
            title: "Updated title".into(),
            content: "Updated content".into(),
            ..Default::default()
        };
        assert!(reopened_state.is_read("https://feed-a.test", &mutated).await.unwrap());

        // Mark unread twice (idempotent)
        reopened_state.mark_as_unread("https://feed-a.test", &mutated).await.unwrap();
        reopened_state.mark_as_unread("https://feed-a.test", &mutated).await.unwrap();
        assert!(!reopened_state.is_read("https://feed-a.test", &mutated).await.unwrap());
    });
}

// ---------------------------------------------------------------------------
// Feed parsing (RSS 2.0, Atom 1.0, HTML/XHTML extraction, xml:base, dates)
// ---------------------------------------------------------------------------

#[test]
fn parse_rss_with_html_cdata_content_encoded_and_dates() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0"
     xmlns:dc="http://purl.org/dc/elements/1.1/"
     xmlns:content="http://purl.org/rss/1.0/modules/content/">
  <channel>
    <title>  Tech News  </title>
    <item>
      <title>First Article</title>
      <link>https://example.com/1</link>
      <guid>guid-1</guid>
      <description><![CDATA[<p>Fish &amp; chips&nbsp; are   delicious.</p><script>alert(1)</script><style>body{color:red}</style><p>Tea &amp; coffee.]]></description>
      <content:encoded><![CDATA[<div><p>Full body paragraph 1.</p><p>Paragraph 2.</p></div>]]></content:encoded>
      <pubDate>Mon, 9 Nov 2026 18:02:07 EST</pubDate>
    </item>
    <item>
      <title>EDT &amp; Fallback Date</title>
      <link>https://example.com/2</link>
      <pubDate>An unrecognized date</pubDate>
      <dc:date>2026-07-06T18:02:07-04:00</dc:date>
    </item>
    <item>
      <title>EDT Direct</title>
      <link>https://example.com/3</link>
      <pubDate>Mon, 6 Jul 2026 18:02:07 EDT</pubDate>
    </item>
    <item>
      <title>No Date</title>
      <link>https://example.com/4</link>
    </item>
  </channel>
</rss>"#;

    assert_eq!(
        FeedParser::parse_feed_title(xml).unwrap(),
        Some("Tech News".to_string())
    );

    let items = FeedParser::parse(xml, None).unwrap();
    assert_eq!(items.len(), 4);

    assert_eq!(items[0].id, "guid-1");
    assert_eq!(
        items[0].summary,
        "Fish & chips are delicious.\nTea & coffee."
    );
    assert_eq!(items[0].content, "Full body paragraph 1.\nParagraph 2.");
    assert_eq!(
        items[0].raw_published_date.as_deref(),
        Some("Mon, 9 Nov 2026 18:02:07 EST")
    );
    assert_eq!(
        items[0].published_at,
        Some(Utc.with_ymd_and_hms(2026, 11, 9, 23, 2, 7).unwrap())
    );

    // Invalid pubDate + valid dc:date preserves raw pubDate AND parses dc:date
    assert_eq!(
        items[1].raw_published_date.as_deref(),
        Some("An unrecognized date")
    );
    assert_eq!(
        items[1].published_at,
        Some(Utc.with_ymd_and_hms(2026, 7, 6, 22, 2, 7).unwrap())
    );

    // Direct EDT date
    assert_eq!(
        items[2].published_at,
        Some(Utc.with_ymd_and_hms(2026, 7, 6, 22, 2, 7).unwrap())
    );

    // Missing date
    assert_eq!(items[3].published_at, None);
    assert_eq!(items[3].raw_published_date, None);
}

#[test]
fn parse_atom_with_relative_links_nested_xml_base_and_text_constructs() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xml:base="https://example.com/content/">
  <title>Atom Feed</title>
  <entry xml:base="articles/">
    <id>urn:uuid:1</id>
    <title>Nested Base</title>
    <link rel="self" href="https://example.com/self" />
    <link rel="alternate" href="" />
    <link rel="alternate" xml:base="2026/" href="article-123" />
    <summary type="text">Literal &lt;angle brackets&gt; &amp; an entity.</summary>
    <content type="xhtml">
      <div xmlns="http://www.w3.org/1999/xhtml">
        <p>First paragraph.</p>
        <p>A third paragraph with
          <strong>emphasis</strong>.
        </p>
      </div>
    </content>
    <published>An unrecognized date</published>
    <updated>2026-05-10T12:00:00Z</updated>
  </entry>
  <entry>
    <id>urn:uuid:2</id>
    <title>Prefixed XHTML</title>
    <link href="/absolute-path/post" />
    <summary type="html">&lt;p&gt;First.&lt;p&gt;Second.</summary>
    <content type="xhtml" xmlns:xhtml="http://www.w3.org/1999/xhtml">
      <xhtml:div><xhtml:p>Alpha</xhtml:p><xhtml:p>Beta</xhtml:p></xhtml:div>
    </content>
    <updated>2026-05-11T15:30:00Z</updated>
  </entry>
</feed>"#;

    let base = Url::parse("https://cdn.example.com/feeds/tech.xml").unwrap();
    let items = FeedParser::parse(xml, Some(&base)).unwrap();
    assert_eq!(items.len(), 2);

    assert_eq!(
        items[0].link,
        "https://example.com/content/articles/2026/article-123"
    );
    assert_eq!(items[0].summary, "Literal <angle brackets> & an entity.");
    assert_eq!(
        items[0].content,
        "First paragraph.\nA third paragraph with emphasis."
    );
    assert_eq!(
        items[0].raw_published_date.as_deref(),
        Some("An unrecognized date")
    );
    assert_eq!(
        items[0].published_at,
        Some(Utc.with_ymd_and_hms(2026, 5, 10, 12, 0, 0).unwrap())
    );

    assert_eq!(items[1].link, "https://example.com/absolute-path/post");
    assert_eq!(items[1].summary, "First.\nSecond.");
    assert_eq!(items[1].content, "Alpha\nBeta");
    assert_eq!(
        items[1].raw_published_date.as_deref(),
        Some("2026-05-11T15:30:00Z")
    );
}

#[test]
fn parse_unsupported_and_malformed_xml() {
    let html_xml = "<html><body>Hello</body></html>";
    let err = FeedParser::parse(html_xml, None).unwrap_err();
    assert!(matches!(err, FeedError::UnsupportedFormat(_)));
    assert!(err.to_string().contains("Unsupported feed format"));

    let bad_xml = "<rss><channel><item></rss>";
    assert!(matches!(
        FeedParser::parse(bad_xml, None),
        Err(FeedError::MalformedXml(_))
    ));

    let blank_title = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>   </title></feed>"#;
    assert_eq!(FeedParser::parse_feed_title(blank_title).unwrap(), None);
}

#[test]
fn parse_repository_xml_fixtures() {
    let raw_fixture = include_str!("../../../raw-publication-date-test.xml");
    let raw_items = FeedParser::parse(raw_fixture, None).unwrap();
    assert_eq!(raw_items.len(), 4);
    assert_eq!(raw_items[0].published_at, None);
    assert_eq!(
        raw_items[0].raw_published_date.as_deref(),
        Some("Sometime after the purple moon")
    );
    assert!(raw_items[1].published_at.is_some());
    assert_eq!(raw_items[2].published_at, None);
    assert_eq!(raw_items[2].raw_published_date, None);
    assert_eq!(raw_items[3].published_at, None);
    assert_eq!(raw_items[3].raw_published_date.as_deref(), Some("   "));

    let espn_fixture = include_str!("../../../espn-debug.xml");
    assert_eq!(
        FeedParser::parse_feed_title(espn_fixture).unwrap(),
        Some("www.espn.com - TOP".to_string())
    );
    let espn_items = FeedParser::parse(espn_fixture, None).unwrap();
    assert_eq!(espn_items.len(), 35);
    assert!(espn_items.iter().all(|item| item.published_at.is_some()));
    assert!(espn_items.iter().any(|item| item.title.contains("🧌")));
    assert!(espn_items.iter().any(|item| item.title.contains("Barça")));
}

// ---------------------------------------------------------------------------
// Storage preservation, COALESCE merge, identity transitions, unsubscribe recovery
// ---------------------------------------------------------------------------

#[test]
fn storage_preserves_fields_on_blank_updates_and_preserves_archive_across_unsubscribe() {
    block_on(async {
        let store = LocalStore::new();
        let sub_service = SubscriptionService::new(store.clone());
        let state_service = ArticleStateService::new(store.clone());
        let feed_url = "https://example.com/feed.xml";

        // Subscriptions sorted by date_added ASC
        let t1 = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let t2 = t1 + Duration::hours(1);
        store
            .add(FeedSubscription {
                url: "https://newer.example.com/feed".into(),
                title: "Newer".into(),
                date_added: t2,
                last_retrieved: None,
            })
            .await
            .unwrap();
        store
            .add(FeedSubscription {
                url: feed_url.into(),
                title: "Older".into(),
                date_added: t1,
                last_retrieved: None,
            })
            .await
            .unwrap();

        let ordered = sub_service.get_all().await.unwrap();
        assert_eq!(ordered[0].title, "Older");
        assert_eq!(ordered[1].title, "Newer");

        // Save initial article
        let pub_time = Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0).unwrap();
        let original = FeedItem {
            id: "art-1".into(),
            link: "https://example.com/1".into(),
            title: "Original Title".into(),
            summary: "Original Summary".into(),
            content: "Original Content".into(),
            published_at: Some(pub_time),
            feed_url: feed_url.into(),
            raw_published_date: Some("Mon, 1 Jun 2026 10:00:00 GMT".into()),
        };
        store.save(feed_url, &[original.clone()]).await.unwrap();
        state_service.mark_as_read(feed_url, &original).await.unwrap();

        // Update with Unicode blanks (\u00A0, \u3000, \t, \r\n) and None dates -> must preserve existing values
        let blank_update = FeedItem {
            id: "art-1".into(),
            link: "\u{00A0}".into(),
            title: "\u{3000}".into(),
            summary: "\t\r\n".into(),
            content: "   ".into(),
            published_at: None,
            feed_url: feed_url.into(),
            raw_published_date: None,
        };
        store.save(feed_url, &[blank_update]).await.unwrap();

        let stored = store.get_by_feed(feed_url).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].title, "Original Title");
        assert_eq!(stored[0].summary, "Original Summary");
        assert_eq!(stored[0].content, "Original Content");
        assert_eq!(stored[0].link, "https://example.com/1");
        assert_eq!(stored[0].published_at, Some(pub_time));
        assert_eq!(
            stored[0].raw_published_date.as_deref(),
            Some("Mon, 1 Jun 2026 10:00:00 GMT")
        );

        // No-identity articles are never overwritten or deduplicated
        let anon1 = FeedItem {
            title: "Anon 1".into(),
            ..Default::default()
        };
        let anon2 = FeedItem {
            title: "Anon 2".into(),
            ..Default::default()
        };
        store.save(feed_url, &[anon1, anon2]).await.unwrap();
        assert_eq!(store.get_by_feed(feed_url).await.unwrap().len(), 3);

        // Identity transition (Link-only -> Id) preserves both rows
        let link_only = FeedItem {
            link: "https://example.com/story".into(),
            title: "Link Version".into(),
            ..Default::default()
        };
        let with_guid = FeedItem {
            id: "story-123".into(),
            link: "https://example.com/story".into(),
            title: "Guid Version".into(),
            ..Default::default()
        };
        store.save(feed_url, &[link_only]).await.unwrap();
        store.save(feed_url, &[with_guid]).await.unwrap();
        assert_eq!(store.get_by_feed(feed_url).await.unwrap().len(), 5);

        // Empty save never deletes archive
        store.save(feed_url, &[]).await.unwrap();
        assert_eq!(store.get_by_feed(feed_url).await.unwrap().len(), 5);

        // Unsubscribe -> articles and read state remain preserved; resubscribing recovers them
        assert!(sub_service.remove(feed_url).await.unwrap());
        assert_eq!(store.get_by_feed(feed_url).await.unwrap().len(), 5);
        assert!(state_service.is_read(feed_url, &original).await.unwrap());

        assert!(
            sub_service
                .add(FeedSubscription::new(feed_url, "Recovered"))
                .await
                .unwrap()
        );
        assert_eq!(store.get_by_feed(feed_url).await.unwrap().len(), 5);
        assert!(state_service.is_read(feed_url, &original).await.unwrap());
    });
}

// ---------------------------------------------------------------------------
// SubscriptionService & FeedService
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct StubFeedReader {
    result: Rc<RefCell<Result<Vec<FeedItem>, FeedError>>>,
}

#[async_trait(?Send)]
impl FeedReader for StubFeedReader {
    async fn read(&self, _feed_url: &str) -> Result<Vec<FeedItem>, FeedError> {
        self.result.borrow().clone()
    }
    async fn read_title(&self, _feed_url: &str) -> Result<Option<String>, FeedError> {
        Ok(Some("Discovered".into()))
    }
}

#[derive(Clone)]
struct FailingWriteArticleRepo;

#[async_trait(?Send)]
impl ArticleRepository for FailingWriteArticleRepo {
    async fn get_by_feed(&self, _feed_url: &str) -> Result<Vec<FeedItem>, String> {
        Ok(vec![])
    }
    async fn save(&self, _feed_url: &str, _articles: &[FeedItem]) -> Result<(), String> {
        Err("disk full".into())
    }
}

#[test]
fn subscription_and_feed_service_contracts() {
    block_on(async {
        let store = LocalStore::new();
        let sub_service = SubscriptionService::new(store.clone());

        // Invalid URL rejected
        assert_eq!(
            sub_service
                .add(FeedSubscription::new("ftp://bad.example/feed", "Bad"))
                .await,
            Err(SubscriptionError::InvalidUrl)
        );

        // Add & duplicate detection (case & trailing slash insensitive)
        assert!(
            sub_service
                .add(FeedSubscription::new("https://example.com/feed.xml", "Example"))
                .await
                .unwrap()
        );
        assert!(
            !sub_service
                .add(FeedSubscription::new("HTTPS://EXAMPLE.COM/feed.xml/", "Dup"))
                .await
                .unwrap()
        );

        // Rename rejects empty title, matches case-insensitively and preserves original URL
        assert_eq!(
            sub_service
                .rename("https://example.com/feed.xml", "   ")
                .await,
            Err(SubscriptionError::EmptyTitle)
        );
        assert!(
            sub_service
                .rename("HTTPS://EXAMPLE.COM/feed.xml/", "  Renamed Feed  ")
                .await
                .unwrap()
        );
        let subs = sub_service.get_all().await.unwrap();
        assert_eq!(subs[0].url, "https://example.com/feed.xml");
        assert_eq!(subs[0].title, "Renamed Feed");

        // FeedService refuses unsubscribed feed
        let reader = StubFeedReader {
            result: Rc::new(RefCell::new(Ok(vec![FeedItem {
                id: "1".into(),
                title: "A".into(),
                ..Default::default()
            }]))),
        };
        let feed_service = FeedService::new(sub_service.clone(), reader.clone(), store.clone());
        assert_eq!(
            feed_service.get_items("https://unsubscribed.test/rss").await,
            Err(FeedError::NotSubscribed)
        );

        // FeedService wraps repository write failures in FeedError::Storage(Write)
        let failing_service =
            FeedService::new(sub_service.clone(), reader, FailingWriteArticleRepo);
        let err = failing_service
            .get_items("https://example.com/feed.xml")
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            FeedError::Storage {
                operation: ArticleStorageOperation::Write,
                ..
            }
        ));
    });
}

// ---------------------------------------------------------------------------
// OPML Export, Import, Planner, Executor
// ---------------------------------------------------------------------------

#[test]
fn opml_export_import_plan_and_execute() {
    block_on(async {
        let initial = vec![
            FeedSubscription::new(
                "https://example.com/rss?a=1&b=2",
                "News & \"Updates\" <Beta>",
            ),
            FeedSubscription::new("https://empty-title.example.com/feed", ""),
        ];

        let exported = OpmlExporter::export(&initial);
        assert!(exported.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>"));
        let roundtripped = OpmlImporter::import(&exported).unwrap();
        assert_eq!(roundtripped.len(), 2);
        assert_eq!(roundtripped[0].url, "https://example.com/rss?a=1&b=2");
        assert_eq!(roundtripped[0].title, "News & \"Updates\" <Beta>");
        assert_eq!(roundtripped[1].title, "");

        // Nested folders, fallback title->text, preserving invalid URLs and duplicates
        let nested_opml = r#"<?xml version="1.0" encoding="utf-8"?>
<opml version="1.1">
  <body>
    <outline text="Tech Folder">
      <outline text="Fallback Title" title="   " xmlUrl="https://new.example.com/feed" />
      <outline text="Duplicate in file" xmlUrl="HTTPS://NEW.EXAMPLE.COM/feed/" />
      <outline text="Already Subscribed 1" xmlUrl="https://existing.example.com/rss" />
      <outline text="Already Subscribed 2" xmlUrl="https://EXISTING.example.com/rss/" />
      <outline text="Invalid" xmlUrl="not-a-valid-url" />
      <outline text="Empty URL" xmlUrl="   " />
    </outline>
  </body>
</opml>"#;

        let candidates = OpmlImporter::import(nested_opml).unwrap();
        assert_eq!(candidates.len(), 5);
        assert_eq!(candidates[0].title, "Fallback Title");

        let existing = vec![FeedSubscription::new(
            "https://existing.example.com/rss",
            "Existing",
        )];
        let plan: Vec<OpmlImportEntry> = OpmlImportPlanner::plan(&candidates, &existing);
        assert_eq!(plan[0].status, OpmlImportStatus::New);
        assert_eq!(plan[1].status, OpmlImportStatus::DuplicateInFile);
        // Both occurrences matching existing are AlreadySubscribed (not DuplicateInFile)
        assert_eq!(plan[2].status, OpmlImportStatus::AlreadySubscribed);
        assert_eq!(plan[3].status, OpmlImportStatus::AlreadySubscribed);
        assert_eq!(plan[4].status, OpmlImportStatus::InvalidUrl);

        let store = LocalStore::new();
        let sub_service = SubscriptionService::new(store.clone());
        sub_service.add(existing[0].clone()).await.unwrap();

        let exec_results = OpmlImportExecutor::execute(&plan, &sub_service).await;
        assert_eq!(exec_results.len(), 5);
        assert_eq!(exec_results[0].status, OpmlImportExecutionStatus::Added);
        assert_eq!(exec_results[1].status, OpmlImportExecutionStatus::Skipped);
        assert_eq!(
            exec_results[1].planned_status,
            OpmlImportStatus::DuplicateInFile
        );
        assert_eq!(exec_results[2].status, OpmlImportExecutionStatus::Skipped);
        assert_eq!(exec_results[4].status, OpmlImportExecutionStatus::Skipped);
        assert_eq!(sub_service.get_all().await.unwrap().len(), 2);

        // Invalid OPML errors
        assert!(matches!(
            OpmlImporter::import("<notOpml><body/></notOpml>"),
            Err(OpmlError::InvalidFormat(_))
        ));
        assert!(matches!(
            OpmlImporter::import("<opml><head/></opml>"),
            Err(OpmlError::InvalidFormat(_))
        ));
        assert!(matches!(
            OpmlImporter::import("<opml><body>"),
            Err(OpmlError::MalformedXml(_))
        ));
    });
}

// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::channel::oneshot;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::{IdbDatabase, IdbOpenDbRequest, IdbRequest, IdbTransactionMode};

use rss_reader_core::{
    ArticleRepository, ArticleStateRepository, FeedItem, FeedSubscription, LocalStore,
    StorageSnapshot, SubscriptionRepository,
};

const DB_NAME: &str = "RssReaderDb";
const DB_VERSION: u32 = 1;
const STORE_NAME: &str = "state";
const SNAPSHOT_KEY: &str = "snapshot";
const LOCAL_STORAGE_KEY: &str = "rss_reader_snapshot_v1";
const PROXY_STORAGE_KEY: &str = "rss_reader_cors_proxy_v1";

#[derive(Clone)]
enum PersistenceBackend {
    IndexedDb(IdbDatabase),
    LocalStorage,
}

/// Persistent browser storage backed by IndexedDB (with localStorage fallback),
/// wrapping `LocalStore` to preserve exact SQLite repository semantics offline.
#[derive(Clone)]
pub struct BrowserStore {
    local: LocalStore,
    backend: Rc<RefCell<PersistenceBackend>>,
}

impl BrowserStore {
    pub async fn open() -> Result<Self, String> {
        let local = LocalStore::new();

        match open_indexed_db().await {
            Ok(db) => {
                if let Ok(Some(json)) = idb_get(&db, SNAPSHOT_KEY).await {
                    if let Ok(snapshot) = serde_json::from_str::<StorageSnapshot>(&json) {
                        local.load_snapshot_into(snapshot);
                    }
                } else if let Some(json) = local_storage_get(LOCAL_STORAGE_KEY) {
                    // Migrate any existing localStorage data seamlessly into IndexedDB
                    if let Ok(snapshot) = serde_json::from_str::<StorageSnapshot>(&json) {
                        local.load_snapshot_into(snapshot);
                        let _ = idb_put(&db, SNAPSHOT_KEY, &json).await;
                    }
                }

                Ok(Self {
                    local,
                    backend: Rc::new(RefCell::new(PersistenceBackend::IndexedDb(db))),
                })
            }
            Err(idb_err) => {
                // Attempt localStorage fallback
                let storage = web_sys::window()
                    .and_then(|w| w.local_storage().ok().flatten())
                    .ok_or_else(|| format!("IndexedDB unavailable ({idb_err}) and localStorage unavailable"))?;

                if let Ok(Some(json)) = storage.get_item(LOCAL_STORAGE_KEY) {
                    if let Ok(snapshot) = serde_json::from_str::<StorageSnapshot>(&json) {
                        local.load_snapshot_into(snapshot);
                    }
                }

                Ok(Self {
                    local,
                    backend: Rc::new(RefCell::new(PersistenceBackend::LocalStorage)),
                })
            }
        }
    }

    async fn persist(&self) -> Result<(), String> {
        let json = self.local.to_json()?;
        let backend = self.backend.borrow().clone();
        match backend {
            PersistenceBackend::IndexedDb(db) => idb_put(&db, SNAPSHOT_KEY, &json).await,
            PersistenceBackend::LocalStorage => local_storage_set(LOCAL_STORAGE_KEY, &json),
        }
    }

    pub fn load_proxy_setting() -> Option<String> {
        local_storage_get(PROXY_STORAGE_KEY).filter(|s| !s.trim().is_empty())
    }

    pub fn save_proxy_setting(proxy: Option<&str>) {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            match proxy.map(str::trim).filter(|s| !s.is_empty()) {
                Some(val) => {
                    let _ = storage.set_item(PROXY_STORAGE_KEY, val);
                }
                None => {
                    let _ = storage.remove_item(PROXY_STORAGE_KEY);
                }
            }
        }
    }
}

#[async_trait(?Send)]
impl SubscriptionRepository for BrowserStore {
    async fn get_all(&self) -> Result<Vec<FeedSubscription>, String> {
        self.local.get_all().await
    }

    async fn add(&self, subscription: FeedSubscription) -> Result<(), String> {
        self.local.add(subscription).await?;
        self.persist().await
    }

    async fn remove(&self, url: &str) -> Result<bool, String> {
        let removed = self.local.remove(url).await?;
        if removed {
            self.persist().await?;
        }
        Ok(removed)
    }

    async fn update_title(&self, url: &str, title: &str) -> Result<bool, String> {
        let updated = self.local.update_title(url, title).await?;
        if updated {
            self.persist().await?;
        }
        Ok(updated)
    }

    async fn update_last_retrieved(
        &self,
        url: &str,
        last_retrieved: DateTime<Utc>,
    ) -> Result<bool, String> {
        let updated = self.local.update_last_retrieved(url, last_retrieved).await?;
        if updated {
            self.persist().await?;
        }
        Ok(updated)
    }
}

#[async_trait(?Send)]
impl ArticleRepository for BrowserStore {
    async fn get_by_feed(&self, feed_url: &str) -> Result<Vec<FeedItem>, String> {
        self.local.get_by_feed(feed_url).await
    }

    async fn save(&self, feed_url: &str, articles: &[FeedItem]) -> Result<(), String> {
        self.local.save(feed_url, articles).await?;
        self.persist().await
    }
}

#[async_trait(?Send)]
impl ArticleStateRepository for BrowserStore {
    async fn is_read(&self, feed_url: &str, article_id: &str) -> Result<bool, String> {
        self.local.is_read(feed_url, article_id).await
    }

    async fn mark_as_read(&self, feed_url: &str, article_id: &str) -> Result<(), String> {
        self.local.mark_as_read(feed_url, article_id).await?;
        self.persist().await
    }

    async fn mark_as_unread(&self, feed_url: &str, article_id: &str) -> Result<(), String> {
        self.local.mark_as_unread(feed_url, article_id).await?;
        self.persist().await
    }
}

fn local_storage_get(key: &str) -> Option<String> {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(key).ok().flatten())
}

fn local_storage_set(key: &str, value: &str) -> Result<(), String> {
    let storage = web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .ok_or_else(|| "localStorage unavailable".to_string())?;
    storage
        .set_item(key, value)
        .map_err(|e| format!("Failed to save to localStorage: {e:?}"))
}

async fn open_indexed_db() -> Result<IdbDatabase, String> {
    let window = web_sys::window().ok_or_else(|| "No browser window".to_string())?;
    let factory = window
        .indexed_db()
        .map_err(|e| format!("indexedDB access error: {e:?}"))?
        .ok_or_else(|| "indexedDB not supported".to_string())?;

    let open_req: IdbOpenDbRequest = factory
        .open_with_u32(DB_NAME, DB_VERSION)
        .map_err(|e| format!("indexedDB open failed: {e:?}"))?;

    let (tx, rx) = oneshot::channel::<Result<IdbDatabase, String>>();
    let tx = Rc::new(RefCell::new(Some(tx)));

    let on_upgrade = Closure::once(move |event: web_sys::Event| {
        if let Some(target) = event.target() {
            if let Ok(req) = target.dyn_into::<IdbOpenDbRequest>() {
                if let Ok(result) = req.result() {
                    if let Ok(db) = result.dyn_into::<IdbDatabase>() {
                        if !db.object_store_names().contains(STORE_NAME) {
                            let _ = db.create_object_store(STORE_NAME);
                        }
                    }
                }
            }
        }
    });
    open_req.set_onupgradeneeded(Some(on_upgrade.as_ref().unchecked_ref()));

    let tx_ok = Rc::clone(&tx);
    let on_success = Closure::once(move |event: web_sys::Event| {
        let res = event
            .target()
            .and_then(|t| t.dyn_into::<IdbOpenDbRequest>().ok())
            .and_then(|r| r.result().ok())
            .and_then(|v| v.dyn_into::<IdbDatabase>().ok())
            .ok_or_else(|| "Failed to cast IdbDatabase".to_string());
        if let Some(sender) = tx_ok.borrow_mut().take() {
            let _ = sender.send(res);
        }
    });
    open_req.set_onsuccess(Some(on_success.as_ref().unchecked_ref()));

    let tx_err = Rc::clone(&tx);
    let on_error = Closure::once(move |_event: web_sys::Event| {
        if let Some(sender) = tx_err.borrow_mut().take() {
            let _ = sender.send(Err("Failed to open IndexedDB".to_string()));
        }
    });
    open_req.set_onerror(Some(on_error.as_ref().unchecked_ref()));

    let result = rx
        .await
        .map_err(|_| "IndexedDB open channel cancelled".to_string())?;
    drop(on_upgrade);
    drop(on_success);
    drop(on_error);
    result
}

async fn idb_get(db: &IdbDatabase, key: &str) -> Result<Option<String>, String> {
    let transaction = db
        .transaction_with_str_and_mode(STORE_NAME, IdbTransactionMode::Readonly)
        .map_err(|e| format!("IDB readonly tx error: {e:?}"))?;
    let store = transaction
        .object_store(STORE_NAME)
        .map_err(|e| format!("IDB object_store error: {e:?}"))?;
    let req: IdbRequest = store
        .get(&JsValue::from_str(key))
        .map_err(|e| format!("IDB get error: {e:?}"))?;

    let (tx, rx) = oneshot::channel::<Result<Option<String>, String>>();
    let tx = Rc::new(RefCell::new(Some(tx)));

    let tx_ok = Rc::clone(&tx);
    let on_success = Closure::once(move |event: web_sys::Event| {
        let val = event
            .target()
            .and_then(|t| t.dyn_into::<IdbRequest>().ok())
            .and_then(|r| r.result().ok())
            .and_then(|v| v.as_string());
        if let Some(sender) = tx_ok.borrow_mut().take() {
            let _ = sender.send(Ok(val));
        }
    });
    req.set_onsuccess(Some(on_success.as_ref().unchecked_ref()));

    let tx_err = Rc::clone(&tx);
    let on_error = Closure::once(move |_event: web_sys::Event| {
        if let Some(sender) = tx_err.borrow_mut().take() {
            let _ = sender.send(Err("IDB get failed".to_string()));
        }
    });
    req.set_onerror(Some(on_error.as_ref().unchecked_ref()));

    let result = rx.await.map_err(|_| "IDB get cancelled".to_string())?;
    drop(on_success);
    drop(on_error);
    result
}

async fn idb_put(db: &IdbDatabase, key: &str, value: &str) -> Result<(), String> {
    let transaction = db
        .transaction_with_str_and_mode(STORE_NAME, IdbTransactionMode::Readwrite)
        .map_err(|e| format!("IDB readwrite tx error: {e:?}"))?;
    let store = transaction
        .object_store(STORE_NAME)
        .map_err(|e| format!("IDB object_store error: {e:?}"))?;
    let req: IdbRequest = store
        .put_with_key(&JsValue::from_str(value), &JsValue::from_str(key))
        .map_err(|e| format!("IDB put error: {e:?}"))?;

    let (tx, rx) = oneshot::channel::<Result<(), String>>();
    let tx = Rc::new(RefCell::new(Some(tx)));

    let tx_ok = Rc::clone(&tx);
    let on_success = Closure::once(move |_event: web_sys::Event| {
        if let Some(sender) = tx_ok.borrow_mut().take() {
            let _ = sender.send(Ok(()));
        }
    });
    req.set_onsuccess(Some(on_success.as_ref().unchecked_ref()));

    let tx_err = Rc::clone(&tx);
    let on_error = Closure::once(move |_event: web_sys::Event| {
        if let Some(sender) = tx_err.borrow_mut().take() {
            let _ = sender.send(Err("IDB put failed".to_string()));
        }
    });
    req.set_onerror(Some(on_error.as_ref().unchecked_ref()));

    let result = rx.await.map_err(|_| "IDB put cancelled".to_string())?;
    drop(on_success);
    drop(on_error);
    result
}

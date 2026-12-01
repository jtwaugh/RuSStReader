// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

mod browser_reader;
mod browser_storage;
mod ui;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::Response;

use rss_reader_core::{ArticleStateService, FeedService, MainViewModel, SubscriptionService};

use crate::browser_reader::BrowserFeedReader;
use crate::browser_storage::BrowserStore;
use crate::ui::{RssReaderApp, render_startup_error};

/// Mounts the full RSS Reader WebAssembly application into `#app`.
#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();

    spawn_local(async {
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(document) = window.document() else {
            return;
        };
        let Some(root) = document.get_element_by_id("app") else {
            web_sys::console::error_1(&JsValue::from_str("Missing #app mount element"));
            return;
        };

        let store = match BrowserStore::open().await {
            Ok(s) => s,
            Err(err) => {
                web_sys::console::error_1(&JsValue::from_str(&format!(
                    "Application startup failed: {err}"
                )));
                render_startup_error(&root, &err);
                return;
            }
        };

        // Respect saved CORS proxy setting, or auto-detect local dev-server proxy if present.
        let initial_proxy = match BrowserStore::load_proxy_setting() {
            Some(saved) => Some(saved),
            None => detect_local_proxy().await,
        };

        let reader = BrowserFeedReader::new(initial_proxy);
        let subscription_service = SubscriptionService::new(store.clone());
        let feed_service = FeedService::new(
            subscription_service.clone(),
            reader.clone(),
            store.clone(),
        );
        let article_state_service = ArticleStateService::new(store.clone());

        let vm = MainViewModel::new(subscription_service, feed_service, article_state_service);
        if let Err(err) = vm.load_subscriptions().await {
            web_sys::console::error_1(&JsValue::from_str(&format!(
                "Failed to load subscriptions: {err}"
            )));
            render_startup_error(&root, &err.to_string());
            return;
        }

        if let Err(err) = RssReaderApp::mount(root.clone(), vm, reader) {
            web_sys::console::error_1(&JsValue::from_str(&format!(
                "Failed to mount UI: {err}"
            )));
            render_startup_error(&root, &err);
        }
    });
}

async fn detect_local_proxy() -> Option<String> {
    let window = web_sys::window()?;
    let resp_val = JsFuture::from(window.fetch_with_str("/proxy/health"))
        .await
        .ok()?;
    let resp: Response = resp_val.dyn_into().ok()?;
    if resp.ok() {
        Some("/proxy?url=".to_string())
    } else {
        None
    }
}

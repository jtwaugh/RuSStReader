// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use futures::future::{Either, select};
use futures::pin_mut;
use gloo_timers::future::TimeoutFuture;
use js_sys::{Reflect, Uint8Array};
use url::Url;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AbortController, ReadableStreamDefaultReader, Request, RequestInit, RequestMode, Response,
};

use rss_reader_core::{
    FeedError, FeedItem, FeedParser, FeedReader, MAXIMUM_FEED_SIZE_BYTES, SubscriptionUrl,
};

const FETCH_TIMEOUT_MS: u32 = 30_000;

/// Browser Fetch API implementation of `FeedReader` with:
/// - 30-second timeout via `AbortController`
/// - Streaming 10 MiB size limit (`MAXIMUM_FEED_SIZE_BYTES`)
/// - Optional configurable CORS proxy prefix for cross-origin feeds
/// - Final redirect URL resolution for relative Atom links while preserving `feed_url`
#[derive(Clone)]
pub struct BrowserFeedReader {
    proxy_prefix: Rc<RefCell<Option<String>>>,
}

impl BrowserFeedReader {
    pub fn new(initial_proxy: Option<String>) -> Self {
        Self {
            proxy_prefix: Rc::new(RefCell::new(initial_proxy)),
        }
    }

    pub fn proxy_prefix(&self) -> Option<String> {
        self.proxy_prefix.borrow().clone()
    }

    pub fn set_proxy_prefix(&self, prefix: Option<String>) {
        let cleaned = prefix
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        *self.proxy_prefix.borrow_mut() = cleaned;
    }

    fn build_request_url(&self, feed_url: &str) -> (String, bool) {
        let proxy = self.proxy_prefix.borrow().clone();
        if let Some(prefix) = proxy {
            // Do not proxy same-origin requests unnecessarily
            if !is_same_origin(feed_url) {
                let encoded = js_sys::encode_uri_component(feed_url)
                    .as_string()
                    .unwrap_or_else(|| feed_url.to_string());
                return (format!("{prefix}{encoded}"), true);
            }
        }
        (feed_url.to_string(), false)
    }

    async fn fetch_bounded_xml(
        &self,
        feed_url: &str,
        is_title_fetch: bool,
    ) -> Result<(String, Url), FeedError> {
        if !SubscriptionUrl::is_valid(feed_url) {
            return Err(FeedError::InvalidUrl);
        }

        let original_url = Url::parse(feed_url).map_err(|_| FeedError::InvalidUrl)?;
        let (request_url, used_proxy) = self.build_request_url(feed_url);

        let window = web_sys::window().ok_or_else(|| FeedError::Http {
            status: None,
            message: "Browser window unavailable".to_string(),
        })?;

        let abort_controller = AbortController::new().map_err(|e| FeedError::Http {
            status: None,
            message: format!("AbortController error: {e:?}"),
        })?;

        let opts = RequestInit::new();
        opts.set_method("GET");
        opts.set_mode(RequestMode::Cors);
        opts.set_signal(Some(&abort_controller.signal()));

        let request =
            Request::new_with_str_and_init(&request_url, &opts).map_err(|e| FeedError::Http {
                status: None,
                message: format!("Failed to construct request: {e:?}"),
            })?;

        let _ = request
            .headers()
            .set("Accept", "application/rss+xml, application/atom+xml, application/xml, text/xml, */*");

        let fetch_fut = JsFuture::from(window.fetch_with_request(&request));
        let timeout_fut = TimeoutFuture::new(FETCH_TIMEOUT_MS);
        pin_mut!(fetch_fut);
        pin_mut!(timeout_fut);

        let response_val = match select(fetch_fut, timeout_fut).await {
            Either::Left((res, _)) => res.map_err(|e| FeedError::Http {
                status: None,
                message: format!("{e:?}"),
            })?,
            Either::Right((_, _)) => {
                abort_controller.abort();
                return Err(if is_title_fetch {
                    FeedError::TitleTimeout
                } else {
                    FeedError::Timeout
                });
            }
        };

        let response: Response = response_val.dyn_into().map_err(|_| FeedError::Http {
            status: None,
            message: "Invalid fetch Response object".to_string(),
        })?;

        let status = response.status();
        if !response.ok() {
            return Err(FeedError::Http {
                status: Some(status),
                message: response.status_text(),
            });
        }

        // Check declared Content-Length header first
        if let Ok(Some(cl)) = response.headers().get("content-length") {
            if let Ok(declared_size) = cl.trim().parse::<usize>() {
                if declared_size > MAXIMUM_FEED_SIZE_BYTES {
                    abort_controller.abort();
                    return Err(FeedError::SizeLimitExceeded);
                }
            }
        }

        let final_url = if used_proxy {
            // Optional header from local proxy reporting final redirected URL
            response
                .headers()
                .get("x-final-url")
                .ok()
                .flatten()
                .and_then(|u| Url::parse(&u).ok())
                .unwrap_or(original_url)
        } else {
            let resp_url = response.url();
            Url::parse(&resp_url).unwrap_or(original_url)
        };

        // Stream response body while enforcing the 10 MiB limit and timeout
        let bytes = read_bounded_body(&response, &abort_controller, is_title_fetch).await?;
        let xml = String::from_utf8_lossy(&bytes).into_owned();
        Ok((xml, final_url))
    }
}

async fn read_bounded_body(
    response: &Response,
    abort_controller: &AbortController,
    is_title_fetch: bool,
) -> Result<Vec<u8>, FeedError> {
    let Some(body) = response.body() else {
        // Fallback when ReadableStream body is unavailable
        let text_promise = response.text().map_err(|e| FeedError::Http {
            status: None,
            message: format!("Failed to read response text: {e:?}"),
        })?;
        let text_val = JsFuture::from(text_promise).await.map_err(|e| FeedError::Http {
            status: None,
            message: format!("Failed to read response body: {e:?}"),
        })?;
        let text = text_val.as_string().unwrap_or_default();
        let bytes = text.into_bytes();
        if bytes.len() > MAXIMUM_FEED_SIZE_BYTES {
            return Err(FeedError::SizeLimitExceeded);
        }
        return Ok(bytes);
    };

    let reader_obj = body.get_reader();
    let reader: ReadableStreamDefaultReader = reader_obj.dyn_into().map_err(|_| FeedError::Http {
        status: None,
        message: "Failed to acquire ReadableStreamDefaultReader".to_string(),
    })?;

    let mut buffer: Vec<u8> = Vec::new();

    loop {
        let read_fut = JsFuture::from(reader.read());
        let timeout_fut = TimeoutFuture::new(FETCH_TIMEOUT_MS);
        pin_mut!(read_fut);
        pin_mut!(timeout_fut);

        let chunk_obj = match select(read_fut, timeout_fut).await {
            Either::Left((res, _)) => res.map_err(|e| FeedError::Http {
                status: None,
                message: format!("Stream read failed: {e:?}"),
            })?,
            Either::Right((_, _)) => {
                abort_controller.abort();
                return Err(if is_title_fetch {
                    FeedError::TitleTimeout
                } else {
                    FeedError::Timeout
                });
            }
        };

        let done = Reflect::get(&chunk_obj, &JsValue::from_str("done"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        if done {
            break;
        }

        if let Ok(value) = Reflect::get(&chunk_obj, &JsValue::from_str("value")) {
            if !value.is_undefined() && !value.is_null() {
                let arr = Uint8Array::new(&value);
                let chunk_len = arr.length() as usize;
                if buffer.len() + chunk_len > MAXIMUM_FEED_SIZE_BYTES {
                    abort_controller.abort();
                    let _ = reader.cancel();
                    return Err(FeedError::SizeLimitExceeded);
                }
                let start = buffer.len();
                buffer.resize(start + chunk_len, 0);
                arr.copy_to(&mut buffer[start..]);
            }
        }
    }

    Ok(buffer)
}

fn is_same_origin(target_url: &str) -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let Ok(origin) = window.location().origin() else {
        return false;
    };
    let Ok(parsed) = Url::parse(target_url) else {
        return false;
    };
    parsed.origin().ascii_serialization() == origin
}

#[async_trait(?Send)]
impl FeedReader for BrowserFeedReader {
    async fn read(&self, feed_url: &str) -> Result<Vec<FeedItem>, FeedError> {
        let (xml, final_url) = self.fetch_bounded_xml(feed_url, false).await?;
        let mut items = FeedParser::parse(&xml, Some(&final_url))?;
        for item in &mut items {
            item.feed_url = feed_url.to_string();
        }
        Ok(items)
    }

    async fn read_title(&self, feed_url: &str) -> Result<Option<String>, FeedError> {
        let (xml, _) = self.fetch_bounded_xml(feed_url, true).await?;
        FeedParser::parse_feed_title(&xml)
    }
}

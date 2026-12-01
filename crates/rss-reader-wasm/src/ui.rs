// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.

use std::cell::RefCell;
use std::rc::Rc;

use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Blob, BlobPropertyBag, Document, Element, Event, FileReader, HtmlAnchorElement,
    HtmlButtonElement, HtmlElement, HtmlInputElement, KeyboardEvent, MouseEvent, Url as WebUrl,
};

use rss_reader_core::{
    AddSubscriptionResult, MainViewModel, OpmlError, OpmlImportEntry, OpmlImportExecutionStatus,
    OpmlImportStatus, SubscriptionUrl,
};

use crate::browser_reader::BrowserFeedReader;
use crate::browser_storage::BrowserStore;

pub type AppViewModel =
    MainViewModel<BrowserStore, BrowserFeedReader, BrowserStore, BrowserStore>;

#[derive(Clone)]
pub struct RssReaderApp {
    vm: AppViewModel,
    reader: BrowserFeedReader,
    document: Document,
    #[allow(dead_code)]
    root: Element,
    // Persistent containers so re-renders preserve layout, file input, and open modals
    sub_controls_el: Element,
    sub_list_el: Element,
    sub_details_el: Element,
    articles_header_el: Element,
    articles_status_el: Element,
    articles_list_el: Element,
    reading_pane_el: Element,
    proxy_badge_el: Element,
    modal_host_el: Element,
    context_menu_el: Element,
    file_input_el: HtmlInputElement,
}

impl RssReaderApp {
    pub fn mount(
        root: Element,
        vm: AppViewModel,
        reader: BrowserFeedReader,
    ) -> Result<Rc<Self>, String> {
        let window = web_sys::window().ok_or("No browser window")?;
        let document = window.document().ok_or("No DOM document")?;

        root.set_inner_html("");
        root.set_class_name("rss-app");

        // Header
        let header = el(&document, "header", "app-header")?;
        let title = el(&document, "h1", "app-title")?;
        title.set_text_content(Some("RSS Reader"));
        header.append_child(&title).map_err(js_err)?;

        let header_actions = el(&document, "div", "header-actions")?;
        let proxy_btn = el(&document, "button", "btn btn-subtle proxy-btn")?;
        proxy_btn.set_attribute("type", "button").map_err(js_err)?;
        proxy_btn
            .set_attribute("title", "Configure optional CORS proxy for cross-origin feeds")
            .map_err(js_err)?;
        header_actions.append_child(&proxy_btn).map_err(js_err)?;
        header.append_child(&header_actions).map_err(js_err)?;
        root.append_child(&header).map_err(js_err)?;

        // Main 3-pane workspace with 2 draggable splitters
        let workspace = el(&document, "main", "workspace-grid")?;
        workspace.set_attribute("id", "workspace-grid").map_err(js_err)?;

        // Pane 1: Subscriptions
        let sub_pane = el(&document, "section", "pane subscriptions-pane")?;
        let sub_heading = el(&document, "h2", "pane-heading")?;
        sub_heading.set_text_content(Some("Subscriptions"));
        sub_pane.append_child(&sub_heading).map_err(js_err)?;

        let sub_controls_el = el(&document, "div", "subscription-controls")?;
        sub_pane.append_child(&sub_controls_el).map_err(js_err)?;

        let sub_list_el = el(&document, "div", "listbox subscription-list")?;
        sub_list_el.set_attribute("role", "listbox").map_err(js_err)?;
        sub_list_el
            .set_attribute("aria-label", "Subscriptions")
            .map_err(js_err)?;
        sub_pane.append_child(&sub_list_el).map_err(js_err)?;

        let sub_details_el = el(&document, "div", "subscription-details")?;
        sub_pane.append_child(&sub_details_el).map_err(js_err)?;

        // Splitter 1
        let splitter1 = el(&document, "div", "splitter")?;
        splitter1.set_attribute("role", "separator").map_err(js_err)?;
        splitter1
            .set_attribute("aria-orientation", "vertical")
            .map_err(js_err)?;

        // Pane 2: Articles
        let articles_pane = el(&document, "section", "pane articles-pane")?;
        let articles_header_el = el(&document, "div", "articles-header")?;
        articles_pane
            .append_child(&articles_header_el)
            .map_err(js_err)?;

        let articles_status_el = el(&document, "div", "articles-status")?;
        articles_pane
            .append_child(&articles_status_el)
            .map_err(js_err)?;

        let articles_list_el = el(&document, "div", "listbox articles-list")?;
        articles_list_el
            .set_attribute("role", "listbox")
            .map_err(js_err)?;
        articles_list_el
            .set_attribute("aria-label", "Articles")
            .map_err(js_err)?;
        articles_pane
            .append_child(&articles_list_el)
            .map_err(js_err)?;

        // Splitter 2
        let splitter2 = el(&document, "div", "splitter")?;
        splitter2.set_attribute("role", "separator").map_err(js_err)?;
        splitter2
            .set_attribute("aria-orientation", "vertical")
            .map_err(js_err)?;

        // Pane 3: Reading pane
        let reading_pane_el = el(&document, "section", "pane reading-pane")?;

        workspace.append_child(&sub_pane).map_err(js_err)?;
        workspace.append_child(&splitter1).map_err(js_err)?;
        workspace.append_child(&articles_pane).map_err(js_err)?;
        workspace.append_child(&splitter2).map_err(js_err)?;
        workspace.append_child(&reading_pane_el).map_err(js_err)?;
        root.append_child(&workspace).map_err(js_err)?;

        // Hidden file input for OPML import
        let file_input_el: HtmlInputElement = document
            .create_element("input")
            .map_err(js_err)?
            .dyn_into()
            .map_err(|_| "input cast failed")?;
        file_input_el.set_type("file");
        file_input_el.set_accept(".opml,.xml");
        file_input_el.set_class_name("sr-only");
        root.append_child(&file_input_el).map_err(js_err)?;

        // Modal host & Context menu host
        let modal_host_el = el(&document, "div", "modal-host")?;
        let context_menu_el = el(&document, "div", "context-menu hidden")?;
        context_menu_el.set_attribute("role", "menu").map_err(js_err)?;
        root.append_child(&modal_host_el).map_err(js_err)?;
        root.append_child(&context_menu_el).map_err(js_err)?;

        let app = Rc::new(Self {
            vm: vm.clone(),
            reader,
            document: document.clone(),
            root,
            sub_controls_el,
            sub_list_el,
            sub_details_el,
            articles_header_el,
            articles_status_el,
            articles_list_el,
            reading_pane_el,
            proxy_badge_el: proxy_btn.clone(),
            modal_host_el,
            context_menu_el,
            file_input_el,
        });

        // Bind global re-render callback on ViewModel changes
        {
            let app_weak = Rc::downgrade(&app);
            vm.set_on_change(move || {
                if let Some(app_ref) = app_weak.upgrade() {
                    app_ref.render();
                }
            });
        }

        // Proxy settings button click
        {
            let app_ref = Rc::clone(&app);
            on_click(&proxy_btn, move |_| {
                app_ref.open_proxy_modal();
            });
        }

        // OPML file input change listener
        {
            let app_ref = Rc::clone(&app);
            let input_clone = app.file_input_el.clone();
            let cb = Closure::<dyn FnMut(Event)>::new(move |_| {
                let Some(files) = input_clone.files() else {
                    return;
                };
                let Some(file) = files.get(0) else {
                    return;
                };
                let file_name = file.name();
                // Reset so picking the same file again triggers change
                input_clone.set_value("");
                app_ref.handle_opml_file_selected(file_name, file);
            });
            app.file_input_el
                .add_event_listener_with_callback("change", cb.as_ref().unchecked_ref())
                .map_err(js_err)?;
            cb.forget();
        }

        // Clicking empty space in Subscription list deselects subscription
        {
            let app_ref = Rc::clone(&app);
            let list_el = app.sub_list_el.clone();
            on_click(&app.sub_list_el, move |evt| {
                if let Some(target) = evt.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                    if target == list_el {
                        app_ref.vm.clear_subscription_selection();
                    }
                }
            });
        }

        // Clicking empty space in Articles list deselects article
        {
            let app_ref = Rc::clone(&app);
            let list_el = app.articles_list_el.clone();
            on_click(&app.articles_list_el, move |evt| {
                if let Some(target) = evt.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                    if target == list_el {
                        app_ref.vm.clear_article_selection();
                    }
                }
            });
        }

        // Global click / Escape to close context menu or modal
        {
            let app_ref = Rc::clone(&app);
            let click_cb = Closure::<dyn FnMut(MouseEvent)>::new(move |evt: MouseEvent| {
                let target_node = evt.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
                let inside_menu = target_node
                    .as_ref()
                    .is_some_and(|n| app_ref.context_menu_el.contains(Some(n)));
                if !inside_menu {
                    app_ref.hide_context_menu();
                }
            });
            document
                .add_event_listener_with_callback("click", click_cb.as_ref().unchecked_ref())
                .map_err(js_err)?;
            click_cb.forget();
        }
        {
            let app_ref = Rc::clone(&app);
            let key_cb = Closure::<dyn FnMut(KeyboardEvent)>::new(move |evt: KeyboardEvent| {
                if evt.key() == "Escape" {
                    app_ref.hide_context_menu();
                    app_ref.close_modal();
                }
            });
            document
                .add_event_listener_with_callback("keydown", key_cb.as_ref().unchecked_ref())
                .map_err(js_err)?;
            key_cb.forget();
        }

        // Wire interactive draggable splitters
        setup_splitters(&document, &workspace, &splitter1, &splitter2);

        app.render();
        Ok(app)
    }

    pub fn render(self: &Rc<Self>) {
        self.render_proxy_badge();
        self.render_subscription_controls();
        self.render_subscription_list();
        self.render_subscription_details();
        self.render_articles_pane();
        self.render_reading_pane();
    }

    fn render_proxy_badge(self: &Rc<Self>) {
        match self.reader.proxy_prefix() {
            Some(prefix) => {
                self.proxy_badge_el
                    .set_text_content(Some(&format!("CORS Proxy: {prefix}")));
                self.proxy_badge_el.set_class_name("btn btn-subtle proxy-btn proxy-active");
            }
            None => {
                self.proxy_badge_el
                    .set_text_content(Some("Fetch: Direct (No Proxy)"));
                self.proxy_badge_el.set_class_name("btn btn-subtle proxy-btn");
            }
        }
    }

    fn render_subscription_controls(self: &Rc<Self>) {
        let state = self.vm.state_snapshot();
        let doc = &self.document;
        self.sub_controls_el.set_inner_html("");

        // Add subscription button
        let add_btn = create_button(doc, "Add subscription", "btn btn-full", true);
        {
            let app = Rc::clone(self);
            on_click(&add_btn, move |_| app.open_add_subscription_modal());
        }
        let _ = self.sub_controls_el.append_child(&add_btn);

        // Remove subscription button
        let remove_btn = create_button(
            doc,
            "Remove subscription",
            "btn btn-full",
            state.can_remove_subscription(),
        );
        {
            let app = Rc::clone(self);
            on_click(&remove_btn, move |_| {
                if let Some(sub) = app.vm.state_snapshot().selected_subscription() {
                    app.open_remove_subscription_modal(sub.item.url.clone(), sub.title.clone());
                }
            });
        }
        let _ = self.sub_controls_el.append_child(&remove_btn);

        if state.is_removing_subscription {
            let p = create_text(doc, "div", "status-muted", "Removing subscription...");
            let _ = self.sub_controls_el.append_child(&p);
        }
        if let Some(err) = &state.subscription_operation_error {
            let p = create_text(doc, "div", "status-error", err);
            let _ = self.sub_controls_el.append_child(&p);
        }

        // Import OPML button
        let import_btn = create_button(doc, "Import OPML...", "btn btn-full opml-gap-top", true);
        {
            let input = self.file_input_el.clone();
            on_click(&import_btn, move |_| {
                input.click();
            });
        }
        let _ = self.sub_controls_el.append_child(&import_btn);

        // Export OPML button
        let export_btn = create_button(
            doc,
            "Export OPML...",
            "btn btn-full",
            !state.is_exporting_opml,
        );
        {
            let app = Rc::clone(self);
            on_click(&export_btn, move |_| app.handle_export_opml());
        }
        let _ = self.sub_controls_el.append_child(&export_btn);

        if state.is_importing_opml {
            let p = create_text(doc, "div", "status-muted", "Importing subscriptions...");
            let _ = self.sub_controls_el.append_child(&p);
        }

        if state.has_opml_notifications() {
            if let Ok(notif_box) = el(doc, "div", "opml-notifications") {
                for notif in &state.opml_notifications {
                    if let Ok(item) = el(doc, "div", "opml-notification") {
                        let fname = create_text(doc, "div", "opml-notif-file", &notif.file_name);
                        let msg_class = if notif.is_error {
                            "opml-notif-msg status-error"
                        } else {
                            "opml-notif-msg"
                        };
                        let msg = create_text(doc, "div", msg_class, &notif.message);
                        let _ = item.append_child(&fname);
                        let _ = item.append_child(&msg);
                        let _ = notif_box.append_child(&item);
                    }
                }
                let _ = self.sub_controls_el.append_child(&notif_box);
            }
        }

        if state.is_exporting_opml {
            let p = create_text(doc, "div", "status-muted", "Exporting subscriptions...");
            let _ = self.sub_controls_el.append_child(&p);
        }
        if let Some(status) = &state.opml_export_status {
            let p = create_text(doc, "div", "status-muted", status);
            let _ = self.sub_controls_el.append_child(&p);
        }
        if let Some(err) = &state.opml_export_error {
            let p = create_text(doc, "div", "status-error", err);
            let _ = self.sub_controls_el.append_child(&p);
        }
    }

    fn render_subscription_list(self: &Rc<Self>) {
        let state = self.vm.state_snapshot();
        let doc = &self.document;
        self.sub_list_el.set_inner_html("");

        if state.subscriptions.is_empty() {
            let empty = create_text(
                doc,
                "div",
                "list-empty-hint",
                "No subscriptions yet. Click \"Add subscription\" or \"Import OPML...\" to get started.",
            );
            let _ = self.sub_list_el.append_child(&empty);
            return;
        }

        for sub in &state.subscriptions {
            let is_selected = state.selected_subscription_url.as_deref() == Some(&sub.item.url);
            let row_class = if is_selected {
                "list-item subscription-item selected"
            } else {
                "list-item subscription-item"
            };
            let Ok(row) = el(doc, "div", row_class) else {
                continue;
            };
            let _ = row.set_attribute("role", "option");
            let _ = row.set_attribute("aria-selected", if is_selected { "true" } else { "false" });

            if let Ok(top_row) = el(doc, "div", "sub-item-top") {
                let title_el = create_text(doc, "span", "sub-item-title", &sub.title);
                let _ = top_row.append_child(&title_el);

                if let Some(unread) = sub.unread_count {
                    let badge = create_text(doc, "span", "unread-badge", &unread.to_string());
                    let _ = top_row.append_child(&badge);
                }
                let _ = row.append_child(&top_row);
            }

            if sub.is_refreshing {
                let p = create_text(doc, "div", "sub-item-meta status-muted", "Refreshing...");
                let _ = row.append_child(&p);
            }
            if let Some(status) = &sub.refresh_status {
                let p = create_text(doc, "div", "sub-item-meta status-muted", status);
                let _ = row.append_child(&p);
            }
            if let Some(err) = &sub.refresh_error {
                let p = create_text(doc, "div", "sub-item-meta status-error", err);
                let _ = row.append_child(&p);
            }

            // Left click: select or toggle off if already selected
            {
                let app = Rc::clone(self);
                let url = sub.item.url.clone();
                on_click(&row, move |evt| {
                    evt.stop_propagation();
                    app.hide_context_menu();
                    let currently_selected =
                        app.vm.state_snapshot().selected_subscription_url.as_deref() == Some(&url);
                    if currently_selected {
                        app.vm.clear_subscription_selection();
                    } else {
                        let vm = app.vm.clone();
                        let u = url.clone();
                        spawn_local(async move {
                            vm.select_subscription(Some(&u)).await;
                        });
                    }
                });
            }

            // Right click: subscription context menu without changing selection
            {
                let app = Rc::clone(self);
                let url = sub.item.url.clone();
                let title = sub.title.clone();
                let has_valid_uri = sub.feed_uri().is_some();
                on_context_menu(&row, move |evt| {
                    evt.prevent_default();
                    evt.stop_propagation();
                    app.show_subscription_context_menu(
                        evt.client_x(),
                        evt.client_y(),
                        url.clone(),
                        title.clone(),
                        has_valid_uri,
                    );
                });
            }

            let _ = self.sub_list_el.append_child(&row);
        }
    }

    fn render_subscription_details(self: &Rc<Self>) {
        let state = self.vm.state_snapshot();
        let doc = &self.document;
        self.sub_details_el.set_inner_html("");

        let Some(sub) = state.selected_subscription() else {
            self.sub_details_el
                .set_class_name("subscription-details hidden");
            return;
        };

        self.sub_details_el.set_class_name("subscription-details");
        let heading = create_text(doc, "h3", "details-heading", "Subscription details");
        let title_el = create_text(doc, "div", "details-title", &sub.title);
        let url_label = create_text(doc, "div", "details-label", "Feed URL");

        let _ = self.sub_details_el.append_child(&heading);
        let _ = self.sub_details_el.append_child(&title_el);
        let _ = self.sub_details_el.append_child(&url_label);

        if let Some(uri) = sub.feed_uri() {
            if let Ok(link) = doc.create_element("a") {
                link.set_class_name("details-link");
                let _ = link.set_attribute("href", uri.as_str());
                let _ = link.set_attribute("target", "_blank");
                let _ = link.set_attribute("rel", "noopener noreferrer");
                link.set_text_content(Some(&sub.item.url));
                let _ = self.sub_details_el.append_child(&link);
            }
        } else {
            let plain = create_text(doc, "div", "details-url-plain", &sub.item.url);
            let _ = self.sub_details_el.append_child(&plain);
        }
    }

    fn render_articles_pane(self: &Rc<Self>) {
        let state = self.vm.state_snapshot();
        let doc = &self.document;

        // Header + Refresh button
        self.articles_header_el.set_inner_html("");
        let heading = create_text(doc, "h2", "pane-heading", "Articles");
        let refresh_btn = create_button(
            doc,
            "↻ Refresh",
            "btn btn-compact",
            state.can_refresh_selected_feed(),
        );
        {
            let vm = self.vm.clone();
            on_click(&refresh_btn, move |_| {
                let vm = vm.clone();
                spawn_local(async move {
                    vm.refresh_selected_feed().await;
                });
            });
        }
        let _ = self.articles_header_el.append_child(&heading);
        let _ = self.articles_header_el.append_child(&refresh_btn);

        // Status area
        self.articles_status_el.set_inner_html("");
        if state.has_no_selected_subscription() {
            let p = create_text(
                doc,
                "div",
                "status-muted",
                "Select a feed to view its articles.",
            );
            let _ = self.articles_status_el.append_child(&p);
        }
        if state.has_no_articles {
            let p = create_text(
                doc,
                "div",
                "status-muted",
                "This feed doesn't contain any articles yet.",
            );
            let _ = self.articles_status_el.append_child(&p);
        }
        if state.is_loading_articles {
            let p = create_text(doc, "div", "status-muted", "Loading articles...");
            let _ = self.articles_status_el.append_child(&p);
        }
        if state.is_refreshing_articles {
            let p = create_text(doc, "div", "status-muted", "Refreshing articles...");
            let _ = self.articles_status_el.append_child(&p);
        }
        if let Some(err) = &state.article_load_error {
            let p = create_text(doc, "div", "status-error", err);
            let _ = self.articles_status_el.append_child(&p);
        }
        if let Some(sub) = state.selected_subscription() {
            let ts = create_text(
                doc,
                "div",
                "status-muted last-retrieved",
                &sub.last_retrieved_text(),
            );
            let _ = self.articles_status_el.append_child(&ts);
        }

        // Articles list
        self.articles_list_el.set_inner_html("");
        for (idx, article) in state.articles.iter().enumerate() {
            let is_selected = state.selected_article_index == Some(idx);
            let row_class = if is_selected {
                "list-item article-item selected"
            } else {
                "list-item article-item"
            };
            let Ok(row) = el(doc, "div", row_class) else {
                continue;
            };
            let _ = row.set_attribute("role", "option");
            let _ = row.set_attribute("aria-selected", if is_selected { "true" } else { "false" });

            if let Ok(title_row) = el(doc, "div", "article-item-title-row") {
                if article.is_unread() {
                    let dot = create_text(doc, "span", "unread-dot", "●");
                    let _ = title_row.append_child(&dot);
                }
                let title_cls = if article.is_unread() {
                    "article-item-title unread"
                } else {
                    "article-item-title read"
                };
                let title_text = if article.item.title.trim().is_empty() {
                    "(Untitled article)"
                } else {
                    &article.item.title
                };
                let title_el = create_text(doc, "span", title_cls, title_text);
                let _ = title_row.append_child(&title_el);
                let _ = row.append_child(&title_row);
            }

            let date_el = create_text(
                doc,
                "div",
                "article-item-date",
                &article.published_date_text(),
            );
            let _ = row.append_child(&date_el);

            // Left click: select or toggle off if already selected
            {
                let app = Rc::clone(self);
                on_click(&row, move |evt| {
                    evt.stop_propagation();
                    app.hide_context_menu();
                    let currently_selected = app.vm.state_snapshot().selected_article_index == Some(idx);
                    if currently_selected {
                        app.vm.clear_article_selection();
                    } else {
                        app.vm.select_article(Some(idx));
                    }
                });
            }

            // Right click: article context menu
            {
                let app = Rc::clone(self);
                let link = article.item.link.clone();
                let is_read = article.is_read;
                let can_open = article.can_open_article_link();
                on_context_menu(&row, move |evt| {
                    evt.prevent_default();
                    evt.stop_propagation();
                    app.show_article_context_menu(
                        evt.client_x(),
                        evt.client_y(),
                        idx,
                        link.clone(),
                        is_read,
                        can_open,
                    );
                });
            }

            let _ = self.articles_list_el.append_child(&row);
        }
    }

    fn render_reading_pane(self: &Rc<Self>) {
        let state = self.vm.state_snapshot();
        let doc = &self.document;
        self.reading_pane_el.set_inner_html("");

        if state.has_no_selected_subscription() {
            let p = create_text(
                doc,
                "div",
                "reading-placeholder",
                "Select a subscription to view its articles.",
            );
            let _ = self.reading_pane_el.append_child(&p);
            return;
        }

        if state.has_no_articles {
            let p = create_text(
                doc,
                "div",
                "reading-placeholder",
                "No articles found. This feed was retrieved successfully, but it didn't contain any articles.",
            );
            let _ = self.reading_pane_el.append_child(&p);
            return;
        }

        if state.has_articles_awaiting_selection() {
            let p = create_text(
                doc,
                "div",
                "reading-placeholder",
                "Select an article to start reading.",
            );
            let _ = self.reading_pane_el.append_child(&p);
            return;
        }

        let Some(selected_idx) = state.selected_article_index else {
            return;
        };
        let Some(article) = state.selected_article() else {
            return;
        };

        let Ok(container) = el(doc, "article", "reading-article") else {
            return;
        };

        // Reading pane right-click context menu
        {
            let app = Rc::clone(self);
            let link = article.item.link.clone();
            let is_read = article.is_read;
            let can_open = article.can_open_article_link();
            on_context_menu(&container, move |evt| {
                evt.prevent_default();
                evt.stop_propagation();
                app.show_article_context_menu(
                    evt.client_x(),
                    evt.client_y(),
                    selected_idx,
                    link.clone(),
                    is_read,
                    can_open,
                );
            });
        }

        let title_el = create_text(doc, "h2", "reading-title", &article.item.title);
        let date_el = create_text(doc, "div", "reading-date", &article.published_date_text());
        let _ = container.append_child(&title_el);
        let _ = container.append_child(&date_el);

        if let Some(err) = &state.article_state_error {
            let err_el = create_text(doc, "div", "status-error", err);
            let _ = container.append_child(&err_el);
        }

        if let Ok(actions) = el(doc, "div", "reading-actions") {
            if article.can_open_article_link() {
                let open_btn = create_button(doc, "Open original article ↗", "btn", true);
                let link = article.item.link.clone();
                on_click(&open_btn, move |_| {
                    open_external_url(&link);
                });
                let _ = actions.append_child(&open_btn);
            }

            if state.can_mark_selected_article_as_read() {
                let read_btn = create_button(doc, "Mark as read", "btn", true);
                let vm = self.vm.clone();
                on_click(&read_btn, move |_| {
                    let vm = vm.clone();
                    spawn_local(async move {
                        vm.set_selected_article_read_state(true).await;
                    });
                });
                let _ = actions.append_child(&read_btn);
            }

            if state.can_mark_selected_article_as_unread() {
                let unread_btn = create_button(doc, "Mark as unread", "btn", true);
                let vm = self.vm.clone();
                on_click(&unread_btn, move |_| {
                    let vm = vm.clone();
                    spawn_local(async move {
                        vm.set_selected_article_read_state(false).await;
                    });
                });
                let _ = actions.append_child(&unread_btn);
            }

            let _ = container.append_child(&actions);
        }

        let content_text = article.display_content();
        let body = el(doc, "div", "reading-body").unwrap();
        if content_text.trim().is_empty() {
            let empty_msg = create_text(
                doc,
                "p",
                "status-muted",
                "No article content or summary was provided by this feed.",
            );
            let _ = body.append_child(&empty_msg);
        } else {
            for para in content_text.split('\n') {
                if !para.trim().is_empty() {
                    let p = create_text(doc, "p", "reading-paragraph", para);
                    let _ = body.append_child(&p);
                }
            }
        }
        let _ = container.append_child(&body);
        let _ = self.reading_pane_el.append_child(&container);
    }

    // -----------------------------------------------------------------------
    // Context menus
    // -----------------------------------------------------------------------

    fn hide_context_menu(&self) {
        self.context_menu_el.set_class_name("context-menu hidden");
        self.context_menu_el.set_inner_html("");
    }

    fn position_and_show_context_menu(&self, x: i32, y: i32) {
        self.context_menu_el.set_class_name("context-menu");
        if let Ok(html_el) = self.context_menu_el.clone().dyn_into::<HtmlElement>() {
            let style = html_el.style();
            let clamped_x = x.max(8);
            let clamped_y = y.max(8);
            let _ = style.set_property("left", &format!("{clamped_x}px"));
            let _ = style.set_property("top", &format!("{clamped_y}px"));
        }
    }

    fn show_subscription_context_menu(
        self: &Rc<Self>,
        x: i32,
        y: i32,
        url: String,
        title: String,
        has_valid_uri: bool,
    ) {
        let doc = &self.document;
        self.context_menu_el.set_inner_html("");

        // Refresh
        let refresh_item = create_menu_item(doc, "Refresh");
        {
            let app = Rc::clone(self);
            let u = url.clone();
            on_click(&refresh_item, move |evt| {
                evt.stop_propagation();
                app.hide_context_menu();
                let is_selected =
                    app.vm.state_snapshot().selected_subscription_url.as_deref() == Some(&u);
                let vm = app.vm.clone();
                let u2 = u.clone();
                spawn_local(async move {
                    if is_selected {
                        vm.refresh_selected_feed().await;
                    } else {
                        vm.refresh_subscription_in_background(&u2).await;
                    }
                });
            });
        }
        let _ = self.context_menu_el.append_child(&refresh_item);

        // Open feed URL
        if has_valid_uri {
            let open_item = create_menu_item(doc, "Open feed URL");
            let app = Rc::clone(self);
            let u = url.clone();
            on_click(&open_item, move |evt| {
                evt.stop_propagation();
                app.hide_context_menu();
                open_external_url(&u);
            });
            let _ = self.context_menu_el.append_child(&open_item);
        }

        if let Ok(sep) = el(doc, "div", "context-menu-sep") {
            let _ = self.context_menu_el.append_child(&sep);
        }

        // Rename
        let rename_item = create_menu_item(doc, "Rename");
        {
            let app = Rc::clone(self);
            let u = url.clone();
            let t = title.clone();
            on_click(&rename_item, move |evt| {
                evt.stop_propagation();
                app.hide_context_menu();
                app.open_rename_subscription_modal(u.clone(), t.clone());
            });
        }
        let _ = self.context_menu_el.append_child(&rename_item);

        // Remove subscription
        let remove_item = create_menu_item(doc, "Remove subscription");
        {
            let app = Rc::clone(self);
            let u = url.clone();
            let t = title.clone();
            on_click(&remove_item, move |evt| {
                evt.stop_propagation();
                app.hide_context_menu();
                app.open_remove_subscription_modal(u.clone(), t.clone());
            });
        }
        let _ = self.context_menu_el.append_child(&remove_item);

        self.position_and_show_context_menu(x, y);
    }

    fn show_article_context_menu(
        self: &Rc<Self>,
        x: i32,
        y: i32,
        article_idx: usize,
        link: String,
        is_read: bool,
        can_open: bool,
    ) {
        let doc = &self.document;
        self.context_menu_el.set_inner_html("");

        if can_open {
            let open_item = create_menu_item(doc, "Open original");
            let app = Rc::clone(self);
            let l = link.clone();
            on_click(&open_item, move |evt| {
                evt.stop_propagation();
                app.hide_context_menu();
                open_external_url(&l);
            });
            let _ = self.context_menu_el.append_child(&open_item);

            if let Ok(sep) = el(doc, "div", "context-menu-sep") {
                let _ = self.context_menu_el.append_child(&sep);
            }
        }

        let toggle_label = if is_read {
            "Mark as unread"
        } else {
            "Mark as read"
        };
        let toggle_item = create_menu_item(doc, toggle_label);
        {
            let app = Rc::clone(self);
            let target_read = !is_read;
            on_click(&toggle_item, move |evt| {
                evt.stop_propagation();
                app.hide_context_menu();
                let vm = app.vm.clone();
                spawn_local(async move {
                    vm.set_article_read_state(article_idx, target_read).await;
                });
            });
        }
        let _ = self.context_menu_el.append_child(&toggle_item);

        if can_open {
            if let Ok(sep) = el(doc, "div", "context-menu-sep") {
                let _ = self.context_menu_el.append_child(&sep);
            }
            let copy_item = create_menu_item(doc, "Copy article URL");
            let app = Rc::clone(self);
            let l = link.clone();
            on_click(&copy_item, move |evt| {
                evt.stop_propagation();
                app.hide_context_menu();
                copy_to_clipboard(l.clone());
            });
            let _ = self.context_menu_el.append_child(&copy_item);
        }

        self.position_and_show_context_menu(x, y);
    }

    // -----------------------------------------------------------------------
    // Modals (Add, Rename, Remove, OPML Import Preview, Proxy Settings)
    // -----------------------------------------------------------------------

    fn close_modal(&self) {
        self.modal_host_el.set_inner_html("");
    }

    fn open_add_subscription_modal(self: &Rc<Self>) {
        let doc = &self.document;
        self.close_modal();

        let (backdrop, dialog) = create_modal_shell(doc, "Add subscription", "modal-dialog");
        {
            let app = Rc::clone(self);
            let bd_clone = backdrop.clone();
            on_click(&backdrop, move |evt| {
                if evt.target().and_then(|t| t.dyn_into::<Element>().ok()) == Some(bd_clone.clone())
                {
                    app.close_modal();
                }
            });
        }

        let url_label = create_text(doc, "label", "field-label", "Feed URL");
        let url_input: HtmlInputElement = doc
            .create_element("input")
            .unwrap()
            .dyn_into()
            .unwrap();
        url_input.set_type("url");
        url_input.set_class_name("text-input");
        url_input.set_placeholder("https://example.com/feed.xml");

        let title_label = create_text(doc, "label", "field-label", "Display title (optional)");
        let title_input: HtmlInputElement = doc
            .create_element("input")
            .unwrap()
            .dyn_into()
            .unwrap();
        title_input.set_type("text");
        title_input.set_class_name("text-input");
        title_input.set_placeholder("My favorite feed");

        let error_box = create_text(doc, "div", "status-error hidden", "");

        let actions = el(doc, "div", "modal-actions").unwrap();
        let cancel_btn = create_button(doc, "Cancel", "btn", true);
        let submit_btn: HtmlButtonElement =
            create_button(doc, "Add subscription", "btn btn-primary", true)
                .dyn_into()
                .unwrap();

        {
            let app = Rc::clone(self);
            on_click(&cancel_btn, move |_| app.close_modal());
        }

        let do_submit: Rc<dyn Fn()> = {
            let app = Rc::clone(self);
            let url_in = url_input.clone();
            let title_in = title_input.clone();
            let err_el = error_box.clone();
            let sub_btn = submit_btn.clone();
            Rc::new(move || {
                let feed_url = url_in.value().trim().to_string();
                let feed_title = title_in.value().trim().to_string();
                err_el.set_class_name("status-error hidden");
                err_el.set_text_content(Some(""));

                if feed_url.is_empty() {
                    err_el.set_text_content(Some("Please enter a feed URL."));
                    err_el.set_class_name("status-error");
                    return;
                }

                sub_btn.set_disabled(true);
                let app2 = Rc::clone(&app);
                let err_el2 = err_el.clone();
                let sub_btn2 = sub_btn.clone();

                spawn_local(async move {
                    let result = app2.vm.add_subscription(&feed_url, &feed_title).await;
                    match result {
                        AddSubscriptionResult::Success => {
                            app2.close_modal();
                            // Trigger initial article load for the newly selected subscription
                            app2.vm.select_subscription(Some(&feed_url)).await;
                        }
                        AddSubscriptionResult::AlreadyExists => {
                            err_el2.set_text_content(Some(
                                "You're already subscribed to this feed.",
                            ));
                            err_el2.set_class_name("status-error");
                            sub_btn2.set_disabled(false);
                        }
                        AddSubscriptionResult::InvalidUrl => {
                            err_el2.set_text_content(Some(
                                "Please enter a valid HTTP or HTTPS feed URL.",
                            ));
                            err_el2.set_class_name("status-error");
                            sub_btn2.set_disabled(false);
                        }
                        AddSubscriptionResult::Failed => {
                            err_el2.set_text_content(Some(
                                "The subscription couldn't be saved. Please try again.",
                            ));
                            err_el2.set_class_name("status-error");
                            sub_btn2.set_disabled(false);
                        }
                    }
                });
            })
        };

        {
            let f = Rc::clone(&do_submit);
            on_click(submit_btn.as_ref(), move |_| f());
        }
        on_enter(&url_input, Rc::clone(&do_submit));
        on_enter(&title_input, do_submit);

        let _ = actions.append_child(&cancel_btn);
        let _ = actions.append_child(&submit_btn);

        let _ = dialog.append_child(&url_label);
        let _ = dialog.append_child(&url_input);
        let _ = dialog.append_child(&title_label);
        let _ = dialog.append_child(&title_input);
        let _ = dialog.append_child(&error_box);
        let _ = dialog.append_child(&actions);

        let _ = self.modal_host_el.append_child(&backdrop);
        let _ = url_input.focus();
    }

    fn open_rename_subscription_modal(self: &Rc<Self>, feed_url: String, current_title: String) {
        let doc = &self.document;
        self.close_modal();

        let (backdrop, dialog) = create_modal_shell(doc, "Rename subscription", "modal-dialog");
        let label = create_text(doc, "label", "field-label", "Subscription name");
        let input: HtmlInputElement = doc
            .create_element("input")
            .unwrap()
            .dyn_into()
            .unwrap();
        input.set_type("text");
        input.set_class_name("text-input");
        input.set_placeholder("Enter a subscription name");
        input.set_value(&current_title);

        let error_box = create_text(doc, "div", "status-error hidden", "");

        let actions = el(doc, "div", "modal-actions").unwrap();
        let cancel_btn = create_button(doc, "Cancel", "btn", true);
        let save_btn: HtmlButtonElement = create_button(doc, "Save", "btn btn-primary", true)
            .dyn_into()
            .unwrap();

        {
            let app = Rc::clone(self);
            on_click(&cancel_btn, move |_| app.close_modal());
        }

        let do_save: Rc<dyn Fn()> = {
            let app = Rc::clone(self);
            let input_c = input.clone();
            let err_el = error_box.clone();
            let save_b = save_btn.clone();
            let url = feed_url.clone();
            Rc::new(move || {
                let new_title = input_c.value().trim().to_string();
                if new_title.is_empty() {
                    return;
                }
                save_b.set_disabled(true);
                let app2 = Rc::clone(&app);
                let err2 = err_el.clone();
                let save2 = save_b.clone();
                let url2 = url.clone();
                spawn_local(async move {
                    if app2.vm.rename_subscription(&url2, &new_title).await {
                        app2.close_modal();
                    } else {
                        err2.set_text_content(Some(
                            "Unable to rename the subscription. Please try again.",
                        ));
                        err2.set_class_name("status-error");
                        save2.set_disabled(false);
                    }
                });
            })
        };

        {
            let f = Rc::clone(&do_save);
            on_click(save_btn.as_ref(), move |_| f());
        }
        on_enter(&input, do_save);

        let _ = actions.append_child(&cancel_btn);
        let _ = actions.append_child(&save_btn);
        let _ = dialog.append_child(&label);
        let _ = dialog.append_child(&input);
        let _ = dialog.append_child(&error_box);
        let _ = dialog.append_child(&actions);

        let _ = self.modal_host_el.append_child(&backdrop);
        let _ = input.focus();
        input.select();
    }

    fn open_remove_subscription_modal(self: &Rc<Self>, feed_url: String, title: String) {
        let doc = &self.document;
        self.close_modal();

        let (backdrop, dialog) =
            create_modal_shell(doc, "Unsubscribe from this feed?", "modal-dialog");
        let p1 = create_text(
            doc,
            "p",
            "modal-body-text",
            &format!("You are about to remove \"{title}\"."),
        );
        let p2 = create_text(
            doc,
            "p",
            "modal-body-text status-muted",
            "Your article history and downloaded content will be retained.",
        );

        let actions = el(doc, "div", "modal-actions").unwrap();
        let cancel_btn = create_button(doc, "Cancel", "btn", true);
        let confirm_btn = create_button(doc, "Unsubscribe", "btn btn-danger", true);

        {
            let app = Rc::clone(self);
            on_click(&cancel_btn, move |_| app.close_modal());
        }
        {
            let app = Rc::clone(self);
            on_click(&confirm_btn, move |_| {
                app.close_modal();
                let vm = app.vm.clone();
                let u = feed_url.clone();
                spawn_local(async move {
                    vm.remove_subscription(&u).await;
                });
            });
        }

        let _ = actions.append_child(&cancel_btn);
        let _ = actions.append_child(&confirm_btn);
        let _ = dialog.append_child(&p1);
        let _ = dialog.append_child(&p2);
        let _ = dialog.append_child(&actions);
        let _ = self.modal_host_el.append_child(&backdrop);
    }

    fn open_opml_preview_modal(
        self: &Rc<Self>,
        file_name: String,
        entries: Vec<OpmlImportEntry>,
    ) {
        let doc = &self.document;
        self.close_modal();

        let (backdrop, dialog) = create_modal_shell(
            doc,
            "Review subscriptions before importing",
            "modal-dialog modal-dialog-wide",
        );

        let list = el(doc, "div", "opml-preview-list").unwrap();
        if entries.is_empty() {
            let empty = create_text(
                doc,
                "div",
                "status-muted",
                "No feed entries were found in this OPML file.",
            );
            let _ = list.append_child(&empty);
        } else {
            for entry in &entries {
                let row = el(doc, "div", "opml-preview-item").unwrap();
                let title = if entry.subscription.title.trim().is_empty() {
                    "(No title)"
                } else {
                    &entry.subscription.title
                };
                let t = create_text(doc, "div", "opml-preview-title", title);
                let u = create_text(doc, "div", "opml-preview-url", &entry.subscription.url);
                let badge_cls = match entry.status {
                    OpmlImportStatus::New => "opml-status-badge status-new",
                    OpmlImportStatus::AlreadySubscribed => "opml-status-badge status-existing",
                    OpmlImportStatus::DuplicateInFile => "opml-status-badge status-dup",
                    OpmlImportStatus::InvalidUrl => "opml-status-badge status-invalid",
                };
                let st = create_text(doc, "span", badge_cls, &entry.status.to_string());
                let _ = row.append_child(&t);
                let _ = row.append_child(&u);
                let _ = row.append_child(&st);
                let _ = list.append_child(&row);
            }
        }

        let actions = el(doc, "div", "modal-actions").unwrap();
        let cancel_btn = create_button(doc, "Cancel", "btn", true);
        let import_btn = create_button(doc, "Import", "btn btn-primary", true);

        {
            let app = Rc::clone(self);
            on_click(&cancel_btn, move |_| app.close_modal());
        }
        {
            let app = Rc::clone(self);
            on_click(&import_btn, move |_| {
                app.close_modal();
                let app2 = Rc::clone(&app);
                let entries2 = entries.clone();
                let fname = file_name.clone();
                spawn_local(async move {
                    let results = app2.vm.execute_opml_import(&entries2).await;
                    let message = app2
                        .vm
                        .state_snapshot()
                        .opml_import_status
                        .unwrap_or_else(|| "No new subscriptions imported.".to_string());
                    let has_failures = results
                        .iter()
                        .any(|r| r.status == OpmlImportExecutionStatus::Failed);
                    app2.show_timed_opml_notification(&fname, &message, has_failures);
                });
            });
        }

        let _ = actions.append_child(&cancel_btn);
        let _ = actions.append_child(&import_btn);
        let _ = dialog.append_child(&list);
        let _ = dialog.append_child(&actions);
        let _ = self.modal_host_el.append_child(&backdrop);
    }

    fn open_proxy_modal(self: &Rc<Self>) {
        let doc = &self.document;
        self.close_modal();

        let (backdrop, dialog) = create_modal_shell(doc, "CORS Proxy Settings", "modal-dialog");
        let desc = create_text(
            doc,
            "p",
            "modal-body-text status-muted",
            "Browsers enforce CORS on cross-origin HTTP requests. Leave blank for direct browser fetch, or set a proxy prefix (such as /proxy?url= when running the included local server) to retrieve any RSS or Atom feed.",
        );
        let label = create_text(doc, "label", "field-label", "Proxy URL prefix");
        let input: HtmlInputElement = doc
            .create_element("input")
            .unwrap()
            .dyn_into()
            .unwrap();
        input.set_type("text");
        input.set_class_name("text-input");
        input.set_placeholder("/proxy?url=");
        input.set_value(&self.reader.proxy_prefix().unwrap_or_default());

        let actions = el(doc, "div", "modal-actions").unwrap();
        let clear_btn = create_button(doc, "Use Direct Fetch", "btn", true);
        let cancel_btn = create_button(doc, "Cancel", "btn", true);
        let save_btn = create_button(doc, "Save", "btn btn-primary", true);

        {
            let app = Rc::clone(self);
            on_click(&clear_btn, move |_| {
                app.reader.set_proxy_prefix(None);
                BrowserStore::save_proxy_setting(None);
                app.close_modal();
                app.render();
            });
        }
        {
            let app = Rc::clone(self);
            on_click(&cancel_btn, move |_| app.close_modal());
        }
        {
            let app = Rc::clone(self);
            let input_c = input.clone();
            on_click(&save_btn, move |_| {
                let val = input_c.value().trim().to_string();
                let opt = if val.is_empty() { None } else { Some(val) };
                app.reader.set_proxy_prefix(opt.clone());
                BrowserStore::save_proxy_setting(opt.as_deref());
                app.close_modal();
                app.render();
            });
        }

        let _ = actions.append_child(&clear_btn);
        let _ = actions.append_child(&cancel_btn);
        let _ = actions.append_child(&save_btn);
        let _ = dialog.append_child(&desc);
        let _ = dialog.append_child(&label);
        let _ = dialog.append_child(&input);
        let _ = dialog.append_child(&actions);
        let _ = self.modal_host_el.append_child(&backdrop);
        let _ = input.focus();
    }

    // -----------------------------------------------------------------------
    // OPML File Import & Export handlers
    // -----------------------------------------------------------------------

    fn handle_opml_file_selected(self: &Rc<Self>, file_name: String, file: web_sys::File) {
        let Ok(reader) = FileReader::new() else {
            self.show_timed_opml_notification(&file_name, "Unable to read the file.", true);
            return;
        };

        let app = Rc::clone(self);
        let reader_c = reader.clone();
        let fname = file_name.clone();
        let on_load = Closure::once(move |_evt: Event| {
            let xml = reader_c
                .result()
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            let app2 = Rc::clone(&app);
            let fname2 = fname.clone();
            spawn_local(async move {
                match app2.vm.prepare_opml_import(&xml).await {
                    Ok(entries) => app2.open_opml_preview_modal(fname2, entries),
                    Err(OpmlError::MalformedXml(_)) => {
                        app2.show_timed_opml_notification(
                            &fname2,
                            "The file contains malformed XML.",
                            true,
                        );
                    }
                    Err(OpmlError::InvalidFormat(_)) => {
                        app2.show_timed_opml_notification(
                            &fname2,
                            "Not a valid OPML document.",
                            true,
                        );
                    }
                }
            });
        });
        reader.set_onload(Some(on_load.as_ref().unchecked_ref()));
        on_load.forget();

        let app_err = Rc::clone(self);
        let fname_err = file_name.clone();
        let on_err = Closure::once(move |_evt: Event| {
            app_err.show_timed_opml_notification(&fname_err, "Unable to read the file.", true);
        });
        reader.set_onerror(Some(on_err.as_ref().unchecked_ref()));
        on_err.forget();

        if reader.read_as_text(&file).is_err() {
            self.show_timed_opml_notification(&file_name, "Unable to read the file.", true);
        }
    }

    fn show_timed_opml_notification(
        self: &Rc<Self>,
        file_name: &str,
        message: &str,
        is_error: bool,
    ) {
        let generation = self.vm.show_opml_notification(file_name, message, is_error);
        let duration_ms = if is_error { 15_000 } else { 10_000 };
        let vm = self.vm.clone();
        let fname = file_name.to_string();
        spawn_local(async move {
            TimeoutFuture::new(duration_ms).await;
            vm.expire_opml_notification(&fname, generation);
        });
    }

    fn handle_export_opml(self: &Rc<Self>) {
        if self.vm.state_snapshot().is_exporting_opml {
            return;
        }
        let app = Rc::clone(self);
        spawn_local(async move {
            app.vm.set_export_state(true, None, None);
            match app.vm.export_opml().await {
                Ok(xml) => match trigger_text_download(&app.document, "subscriptions.opml", &xml) {
                    Ok(()) => app.vm.set_export_state(
                        false,
                        Some("Subscriptions exported successfully.".to_string()),
                        None,
                    ),
                    Err(err) => app.vm.set_export_state(
                        false,
                        None,
                        Some(format!("Unable to export subscriptions: {err}")),
                    ),
                },
                Err(err) => app.vm.set_export_state(
                    false,
                    None,
                    Some(format!("Unable to export subscriptions: {err}")),
                ),
            }
        });
    }
}

/// Renders the exact equivalent of `StartupErrorWindow.axaml` if local storage fails to initialize.
pub fn render_startup_error(root: &Element, detail: &str) {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    root.set_inner_html("");
    root.set_class_name("rss-app startup-error-screen");

    if let Ok(card) = el(&document, "div", "startup-error-card") {
        let h1 = create_text(&document, "h1", "startup-error-title", "Unable to start RSS Reader");
        let p1 = create_text(
            &document,
            "p",
            "startup-error-text",
            "The application could not initialize its local database. Your existing data has not been intentionally deleted or reset.",
        );
        let p2 = create_text(
            &document,
            "p",
            "startup-error-text",
            "Check that browser storage (IndexedDB or localStorage) is enabled and sufficient storage space is available.",
        );
        let d = create_text(&document, "pre", "startup-error-detail", detail);
        let _ = card.append_child(&h1);
        let _ = card.append_child(&p1);
        let _ = card.append_child(&p2);
        let _ = card.append_child(&d);
        let _ = root.append_child(&card);
    }
}

// ---------------------------------------------------------------------------
// DOM & Browser Helpers
// ---------------------------------------------------------------------------

fn js_err(val: wasm_bindgen::JsValue) -> String {
    format!("{val:?}")
}

fn el(doc: &Document, tag: &str, class_name: &str) -> Result<Element, String> {
    let element = doc.create_element(tag).map_err(js_err)?;
    if !class_name.is_empty() {
        element.set_class_name(class_name);
    }
    Ok(element)
}

fn create_text(doc: &Document, tag: &str, class_name: &str, text: &str) -> Element {
    let element = doc.create_element(tag).unwrap();
    if !class_name.is_empty() {
        element.set_class_name(class_name);
    }
    element.set_text_content(Some(text));
    element
}

fn create_button(doc: &Document, label: &str, class_name: &str, enabled: bool) -> Element {
    let btn: HtmlButtonElement = doc.create_element("button").unwrap().dyn_into().unwrap();
    btn.set_type("button");
    btn.set_class_name(class_name);
    btn.set_text_content(Some(label));
    btn.set_disabled(!enabled);
    btn.into()
}

fn create_menu_item(doc: &Document, label: &str) -> Element {
    let btn = create_button(doc, label, "context-menu-item", true);
    let _ = btn.set_attribute("role", "menuitem");
    btn
}

fn create_modal_shell(doc: &Document, title: &str, dialog_class: &str) -> (Element, Element) {
    let backdrop = el(doc, "div", "modal-backdrop").unwrap();
    let dialog = el(doc, "div", dialog_class).unwrap();
    let _ = dialog.set_attribute("role", "dialog");
    let _ = dialog.set_attribute("aria-modal", "true");
    let heading = create_text(doc, "h2", "modal-title", title);
    let _ = dialog.append_child(&heading);
    let _ = backdrop.append_child(&dialog);
    (backdrop, dialog)
}

fn on_click<F: FnMut(MouseEvent) + 'static>(element: &Element, f: F) {
    let cb = Closure::<dyn FnMut(MouseEvent)>::new(f);
    let _ = element.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref());
    cb.forget();
}

fn on_context_menu<F: FnMut(MouseEvent) + 'static>(element: &Element, f: F) {
    let cb = Closure::<dyn FnMut(MouseEvent)>::new(f);
    let _ = element.add_event_listener_with_callback("contextmenu", cb.as_ref().unchecked_ref());
    cb.forget();
}

fn on_enter(input: &HtmlInputElement, f: Rc<dyn Fn()>) {
    let cb = Closure::<dyn FnMut(KeyboardEvent)>::new(move |evt: KeyboardEvent| {
        if evt.key() == "Enter" {
            evt.prevent_default();
            f();
        }
    });
    let _ = input.add_event_listener_with_callback("keydown", cb.as_ref().unchecked_ref());
    cb.forget();
}

fn open_external_url(url: &str) {
    if !SubscriptionUrl::is_valid(url) {
        return;
    }
    if let Some(window) = web_sys::window() {
        let _ = window.open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer");
    }
}

fn copy_to_clipboard(url: String) {
    if !SubscriptionUrl::is_valid(&url) {
        return;
    }
    spawn_local(async move {
        if let Some(window) = web_sys::window() {
            let clipboard = window.navigator().clipboard();
            let promise = clipboard.write_text(&url);
            let _ = JsFuture::from(promise).await;
        }
    });
}

fn trigger_text_download(doc: &Document, file_name: &str, content: &str) -> Result<(), String> {
    let parts = js_sys::Array::new();
    parts.push(&wasm_bindgen::JsValue::from_str(content));
    let bag = BlobPropertyBag::new();
    bag.set_type("application/xml;charset=utf-8");
    let blob = Blob::new_with_str_sequence_and_options(&parts, &bag).map_err(js_err)?;
    let url = WebUrl::create_object_url_with_blob(&blob).map_err(js_err)?;

    let anchor: HtmlAnchorElement = doc
        .create_element("a")
        .map_err(js_err)?
        .dyn_into()
        .map_err(|_| "anchor cast failed")?;
    anchor.set_href(&url);
    anchor.set_download(file_name);
    anchor.set_class_name("sr-only");
    if let Some(body) = doc.body() {
        let _ = body.append_child(&anchor);
        anchor.click();
        let _ = body.remove_child(&anchor);
    }
    let _ = WebUrl::revoke_object_url(&url);
    Ok(())
}

fn setup_splitters(
    doc: &Document,
    workspace: &Element,
    splitter1: &Element,
    splitter2: &Element,
) {
    let active_drag: Rc<RefCell<Option<u8>>> = Rc::new(RefCell::new(None));
    let widths = Rc::new(RefCell::new((240.0_f64, 340.0_f64)));

    {
        let drag = Rc::clone(&active_drag);
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |evt: MouseEvent| {
            evt.prevent_default();
            *drag.borrow_mut() = Some(1);
        });
        let _ = splitter1.add_event_listener_with_callback("mousedown", cb.as_ref().unchecked_ref());
        cb.forget();
    }
    {
        let drag = Rc::clone(&active_drag);
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |evt: MouseEvent| {
            evt.prevent_default();
            *drag.borrow_mut() = Some(2);
        });
        let _ = splitter2.add_event_listener_with_callback("mousedown", cb.as_ref().unchecked_ref());
        cb.forget();
    }
    {
        let drag = Rc::clone(&active_drag);
        let widths_c = Rc::clone(&widths);
        let ws = workspace.clone();
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |evt: MouseEvent| {
            let Some(which) = *drag.borrow() else {
                return;
            };
            let rect = ws.get_bounding_client_rect();
            let total = rect.width();
            let rel_x = (evt.client_x() as f64) - rect.left();
            let mut w = widths_c.borrow_mut();

            if which == 1 {
                let max_col1 = (total - 340.0).max(172.0);
                w.0 = rel_x.clamp(172.0, max_col1);
            } else if which == 2 {
                let col2 = rel_x - w.0 - 5.0;
                let max_col2 = (total - w.0 - 170.0).max(160.0);
                w.1 = col2.clamp(160.0, max_col2);
            }

            if let Ok(ws_html) = ws.clone().dyn_into::<HtmlElement>() {
                let template = format!("{}px 5px {}px 5px minmax(160px, 1fr)", w.0, w.1);
                let _ = ws_html
                    .style()
                    .set_property("grid-template-columns", &template);
            }
        });
        let _ = doc.add_event_listener_with_callback("mousemove", cb.as_ref().unchecked_ref());
        cb.forget();
    }
    {
        let drag = Rc::clone(&active_drag);
        let cb = Closure::<dyn FnMut(MouseEvent)>::new(move |_| {
            *drag.borrow_mut() = None;
        });
        let _ = doc.add_event_listener_with_callback("mouseup", cb.as_ref().unchecked_ref());
        cb.forget();
    }
}

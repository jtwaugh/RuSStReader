# RuSStReader (Rust + WebAssembly Port of RSS Reader)

A **Rust + WebAssembly (WASM)** port of [greghmn/RssReader](https://github.com/greghmn/RssReader) built from a single AI prompt, bringing the privacy-focused, local-first RSS and Atom feed reader directly to web browsers.

> **Attribution, Modification & License Notice (GNU AGPLv3 §5 & §7):**
>
> - **Original author:** RSS Reader was originally created by Greg Homan (`Copyright (C) 2026 Greg Homan`, originally written in C#, .NET, Avalonia UI, and SQLite).
> - **Modified version:** This repository (`RuSStReader`) is an independently modified version created on **2026-12-01**, porting the application to Rust and WebAssembly via a single AI prompt. It is **not** an official release by Greg Homan, and carries no sponsorship, approval, or endorsement by the original author.
> - **License:** Released under the **GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`)**, subject to the additional terms preserved in [ADDITIONAL-TERMS.md](ADDITIONAL-TERMS.md). See [LICENSE](LICENSE) and [COPYRIGHT.md](COPYRIGHT.md).

## Features

All core capabilities and non-destructive preservation semantics from the original RSS Reader are preserved:

- **RSS 2.0 & Atom 1.0 Parsing**
  - Automatic feed title discovery (falling back to feed URL if discovery fails).
  - Supports RSS `<description>`, `<content:encoded>`, `<pubDate>`, `<dc:date>`, `<guid>`, CDATA sections, and Atom `<summary>` / `<content>` (`text`, `html`, `xhtml`), `<published>` / `<updated>`, `<link rel="alternate">`, relative URL resolution, and nested `xml:base`.
  - US timezone abbreviation normalization (`EST`, `EDT`, etc.) and raw publication date preservation when timestamps are unparseable.
  - Safe HTML/XHTML readable text extraction (strips `<script>` / `<style>`, decodes HTML entities, preserves block breaks).
- **Subscription Management**
  - Add, rename, remove, and individually refresh subscriptions (foreground or background via right-click context menu).
  - Unread counts per subscription, `Last retrieved` timestamps, and full subscription details panel.
  - Case-insensitive, trailing-slash-insensitive URL deduplication (`SubscriptionUrl::matches`).
- **Reading & Non-Destructive Local Archiving**
  - Three-pane resizable desktop-style interface (Subscriptions | Articles | Reading Pane) with Light and Dark theme support (`prefers-color-scheme`).
  - Manual **Mark as read** / **Mark as unread** controls (reading pane buttons and right-click context menus) and **Copy article URL** / **Open original article**.
  - Persists subscriptions, archived articles, and read states locally in the browser using **IndexedDB** (with `localStorage` fallback).
  - Previously retrieved articles remain readable offline and are never discarded when feeds refresh or when a subscription is removed (resubscribing recovers archived articles and read states).
  - Field-level non-destructive upsert (`COALESCE` semantics) prevents blank feed updates from erasing previously saved content.
- **OPML 1.0 / 1.1 / 2.0 Import & Export**
  - Import preview dialog classifying every candidate as `New`, `AlreadySubscribed`, `DuplicateInFile`, or `InvalidUrl`.
  - Timed import notifications and UTF-8 OPML 2.0 export (`subscriptions.opml`).
- **Reliability & Safeguards**
  - 30-second request timeout (`AbortController`) and streaming 10 MiB response size limit (`MAXIMUM_FEED_SIZE_BYTES`).
  - Specific error diagnostics for HTTP 403, 404, 429, 500, timeouts, oversized feeds, malformed XML, unsupported formats, and storage initialization failures.
- **Browser CORS Handling**
  - Direct browser `fetch()` works for same-origin and CORS-enabled feeds.
  - Includes a zero-dependency local dev server (`web/dev-server.mjs`) with an optional `/proxy?url=` endpoint (auto-detected locally, configurable or toggleable in the header's **CORS Proxy** modal) so any real-world RSS/Atom feed can be fetched from the browser.

## Project Structure

| Path | Purpose |
|---|---|
| `crates/rss-reader-core` | Platform-independent Rust core library: RSS/Atom parser, HTML/XHTML extractor, OPML import/export/planner/executor, local archive storage semantics, services, ViewModel state machine, and test suite |
| `crates/rss-reader-wasm` | WebAssembly browser crate (`cdylib`): IndexedDB storage adapter, Fetch API reader (30s timeout + 10 MiB streaming limit), and full interactive DOM UI |
| `web/` | Static web host (`index.html`, `styles.css`), generated `pkg/` WASM bundle, and zero-dependency local dev server (`dev-server.mjs`) |
| `raw-publication-date-test.xml`, `espn-debug.xml` | Sample RSS fixtures used in automated tests and served at `/fixtures/...` by the local dev server |

## Building & Running

### Prerequisites

- Rust toolchain (`rustc` / `cargo`) with the `wasm32-unknown-unknown` target installed
- [`wasm-pack`](https://rustwasm.github.io/wasm-pack/)
- Node.js (for running the optional local dev server with CORS proxy support)

### Run Unit & Integration Tests

```bash
cargo test -p rss-reader-core
```

### Build the WebAssembly Bundle

```bash
wasm-pack build crates/rss-reader-wasm --target web --out-dir ../../web/pkg --release
```

### Run Locally in the Browser

```bash
node web/dev-server.mjs
```

Then open [http://127.0.0.1:8080/](http://127.0.0.1:8080/) in your browser.

Local sample feeds available immediately when using `dev-server.mjs`:
- `http://127.0.0.1:8080/fixtures/espn-debug.xml`
- `http://127.0.0.1:8080/fixtures/raw-publication-date-test.xml`

## License

Copyright © 2026 Greg Homan (original RSS Reader).  
Licensed under the **GNU Affero General Public License, version 3 or later (`AGPL-3.0-or-later`)**.  
See [LICENSE](LICENSE), [COPYRIGHT.md](COPYRIGHT.md), and [ADDITIONAL-TERMS.md](ADDITIONAL-TERMS.md).

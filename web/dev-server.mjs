#!/usr/bin/env node
// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Modified Rust/WASM port (2026-12-01) - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.
//
// Zero-dependency local dev server for the Rust/WASM RSS Reader.
// Serves static web assets (with application/wasm MIME type), sample XML fixtures,
// and an optional /proxy?url=... endpoint for fetching cross-origin RSS/Atom feeds.

import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..");
const WEB_DIR = __dirname;
const PORT = Number(process.env.PORT || 8080);
const MAX_FEED_BYTES = 10 * 1024 * 1024; // 10 MiB
const FETCH_TIMEOUT_MS = 30_000;

const MIME_TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".wasm": "application/wasm",
  ".json": "application/json; charset=utf-8",
  ".xml": "application/xml; charset=utf-8",
  ".opml": "application/xml; charset=utf-8",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
};

const FIXTURE_FILES = new Map([
  ["/fixtures/raw-publication-date-test.xml", path.join(REPO_ROOT, "raw-publication-date-test.xml")],
  ["/fixtures/espn-debug.xml", path.join(REPO_ROOT, "espn-debug.xml")],
]);

async function handleProxy(reqUrl, res) {
  const target = reqUrl.searchParams.get("url");
  if (!target) {
    res.writeHead(400, { "Content-Type": "text/plain; charset=utf-8" });
    res.end("Missing url query parameter.");
    return;
  }

  let parsed;
  try {
    parsed = new URL(target);
  } catch {
    res.writeHead(400, { "Content-Type": "text/plain; charset=utf-8" });
    res.end("Invalid URL.");
    return;
  }

  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    res.writeHead(400, { "Content-Type": "text/plain; charset=utf-8" });
    res.end("Only HTTP and HTTPS URLs are allowed.");
    return;
  }

  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS);

  try {
    const upstream = await fetch(parsed.toString(), {
      signal: controller.signal,
      redirect: "follow",
      headers: {
        "User-Agent": "RssReader-WASM/2026.12.01-beta",
        Accept: "application/rss+xml, application/atom+xml, application/xml, text/xml, */*",
      },
    });

    const contentLength = Number(upstream.headers.get("content-length") || "0");
    if (contentLength > MAX_FEED_BYTES) {
      controller.abort();
      res.writeHead(413, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("The feed exceeds the maximum supported size of 10 MiB.");
      return;
    }

    const chunks = [];
    let totalBytes = 0;
    if (upstream.body) {
      for await (const chunk of upstream.body) {
        totalBytes += chunk.byteLength;
        if (totalBytes > MAX_FEED_BYTES) {
          controller.abort();
          res.writeHead(413, { "Content-Type": "text/plain; charset=utf-8" });
          res.end("The feed exceeds the maximum supported size of 10 MiB.");
          return;
        }
        chunks.push(Buffer.from(chunk));
      }
    }

    const body = Buffer.concat(chunks);
    const contentType = upstream.headers.get("content-type") || "application/xml; charset=utf-8";
    res.writeHead(upstream.status, {
      "Content-Type": contentType,
      "X-Final-Url": upstream.url || parsed.toString(),
      "Cache-Control": "no-store",
    });
    res.end(body);
  } catch (err) {
    if (err && err.name === "AbortError") {
      res.writeHead(504, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Upstream feed request timed out.");
    } else {
      res.writeHead(502, { "Content-Type": "text/plain; charset=utf-8" });
      res.end(`Failed to fetch feed: ${err?.message || String(err)}`);
    }
  } finally {
    clearTimeout(timer);
  }
}

const server = http.createServer(async (req, res) => {
  const reqUrl = new URL(req.url || "/", `http://${req.headers.host || "localhost"}`);
  const pathname = decodeURIComponent(reqUrl.pathname);

  if (pathname === "/proxy/health") {
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ ok: true }));
    return;
  }

  if (pathname === "/proxy") {
    await handleProxy(reqUrl, res);
    return;
  }

  if (FIXTURE_FILES.has(pathname)) {
    const fixturePath = FIXTURE_FILES.get(pathname);
    if (fs.existsSync(fixturePath)) {
      res.writeHead(200, { "Content-Type": "application/xml; charset=utf-8" });
      fs.createReadStream(fixturePath).pipe(res);
      return;
    }
  }

  const relativePath = pathname === "/" ? "index.html" : pathname.replace(/^\/+/, "");
  const resolved = path.resolve(WEB_DIR, relativePath);
  if (!resolved.startsWith(WEB_DIR)) {
    res.writeHead(403);
    res.end("Forbidden");
    return;
  }

  fs.stat(resolved, (err, stat) => {
    if (err || !stat.isFile()) {
      res.writeHead(404, { "Content-Type": "text/plain; charset=utf-8" });
      res.end("Not Found");
      return;
    }

    const ext = path.extname(resolved).toLowerCase();
    res.writeHead(200, {
      "Content-Type": MIME_TYPES[ext] || "application/octet-stream",
      "Cache-Control": "no-cache",
    });
    fs.createReadStream(resolved).pipe(res);
  });
});

server.listen(PORT, "127.0.0.1", () => {
  console.log(`RSS Reader (Rust + WASM) running at http://127.0.0.1:${PORT}/`);
  console.log(`Sample fixtures:`);
  console.log(`  http://127.0.0.1:${PORT}/fixtures/espn-debug.xml`);
  console.log(`  http://127.0.0.1:${PORT}/fixtures/raw-publication-date-test.xml`);
});

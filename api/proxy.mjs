// Copyright (C) 2026 Greg Homan (original C# RSS Reader)
// Modified Rust/WASM port - SPDX-License-Identifier: AGPL-3.0-or-later
// Additional terms: See ADDITIONAL-TERMS.md in the repository root.
//
// Vercel Function: CORS proxy for fetching cross-origin RSS/Atom feeds.
// Mirrors the /proxy?url=... endpoint of web/dev-server.mjs. Served at /proxy
// and /proxy/health through rewrites in vercel.json. The WASM app probes
// /proxy/health at startup and routes feed requests through /proxy?url= when it answers.

import dns from "node:dns/promises";
import net from "node:net";

const MAX_FEED_BYTES = 10 * 1024 * 1024; // 10 MiB, matches MAXIMUM_FEED_SIZE_BYTES
const FETCH_TIMEOUT_MS = 25_000;
const MAX_REDIRECTS = 5;
const USER_AGENT = "RssReader-WASM/2026.12.01-beta (+https://russtreader.vercel.app)";

function text(status, body, extra = {}) {
  return new Response(body, {
    status,
    headers: { "Content-Type": "text/plain; charset=utf-8", "Cache-Control": "no-store", ...extra },
  });
}

// Reject loopback, private, link-local, CGNAT, multicast and other non-public ranges
// so the proxy cannot be used to reach internal services.
function isPublicAddress(address) {
  if (net.isIPv4(address)) {
    const [a, b] = address.split(".").map(Number);
    if (a === 0 || a === 10 || a === 127) return false;
    if (a === 100 && b >= 64 && b <= 127) return false; // CGNAT
    if (a === 169 && b === 254) return false; // link-local / cloud metadata
    if (a === 172 && b >= 16 && b <= 31) return false;
    if (a === 192 && b === 168) return false;
    if (a === 192 && b === 0) return false;
    if (a === 198 && (b === 18 || b === 19)) return false;
    if (a >= 224) return false; // multicast + reserved
    return true;
  }
  if (net.isIPv6(address)) {
    const lower = address.toLowerCase();
    if (lower === "::" || lower === "::1") return false;
    const mapped = lower.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/);
    if (mapped) return isPublicAddress(mapped[1]);
    // IPv4-mapped/translated in hex form, e.g. ::ffff:a00:1 (URL parsing produces this)
    const hexMapped = lower.match(/^::(?:ffff:(?:0:)?)?([0-9a-f]{1,4}):([0-9a-f]{1,4})$/);
    if (hexMapped) {
      const hi = parseInt(hexMapped[1], 16);
      const lo = parseInt(hexMapped[2], 16);
      return isPublicAddress(`${hi >> 8}.${hi & 255}.${lo >> 8}.${lo & 255}`);
    }
    if (lower.startsWith("64:ff9b:")) return false; // NAT64
    if (/^f[cd]/.test(lower)) return false; // unique local
    if (/^fe[89ab]/.test(lower)) return false; // link-local
    if (lower.startsWith("ff")) return false; // multicast
    return true;
  }
  return false;
}

async function assertPublicUrl(url) {
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    throw Object.assign(new Error("Only HTTP and HTTPS URLs are allowed."), { status: 400 });
  }
  if (url.port && url.port !== "80" && url.port !== "443") {
    throw Object.assign(new Error("Only ports 80 and 443 are allowed."), { status: 400 });
  }
  const host = url.hostname.replace(/^\[|\]$/g, "");
  const addresses = net.isIP(host)
    ? [host]
    : (await dns.lookup(host, { all: true, verbatim: true })).map((r) => r.address);
  if (addresses.length === 0 || !addresses.every(isPublicAddress)) {
    throw Object.assign(new Error("That host is not allowed."), { status: 403 });
  }
}

async function readBounded(body) {
  const chunks = [];
  let total = 0;
  if (!body) return new Uint8Array();
  for await (const chunk of body) {
    total += chunk.byteLength;
    if (total > MAX_FEED_BYTES) {
      throw Object.assign(new Error("The feed exceeds the maximum supported size of 10 MiB."), {
        status: 413,
      });
    }
    chunks.push(chunk);
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.byteLength;
  }
  return out;
}

export async function GET(request) {
  const reqUrl = new URL(request.url);

  if (reqUrl.searchParams.get("health") === "1") {
    return new Response(JSON.stringify({ ok: true }), {
      headers: { "Content-Type": "application/json", "Cache-Control": "no-store" },
    });
  }

  const target = reqUrl.searchParams.get("url");
  if (!target) return text(400, "Missing url query parameter.");

  let current;
  try {
    current = new URL(target);
  } catch {
    return text(400, "Invalid URL.");
  }

  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS);

  try {
    let upstream;
    // Follow redirects manually so every hop is checked against the address filter.
    for (let hop = 0; ; hop++) {
      await assertPublicUrl(current);
      upstream = await fetch(current, {
        signal: controller.signal,
        redirect: "manual",
        headers: {
          "User-Agent": USER_AGENT,
          Accept: "application/rss+xml, application/atom+xml, application/xml, text/xml, */*",
        },
      });
      const location = upstream.headers.get("location");
      if (upstream.status >= 300 && upstream.status < 400 && location) {
        if (hop >= MAX_REDIRECTS) return text(508, "Too many redirects.");
        await upstream.body?.cancel();
        current = new URL(location, current);
        continue;
      }
      break;
    }

    const declared = Number(upstream.headers.get("content-length") || "0");
    if (declared > MAX_FEED_BYTES) {
      await upstream.body?.cancel();
      return text(413, "The feed exceeds the maximum supported size of 10 MiB.");
    }

    const body = await readBounded(upstream.body);
    return new Response(body, {
      status: upstream.status,
      headers: {
        "Content-Type": upstream.headers.get("content-type") || "application/xml; charset=utf-8",
        "X-Final-Url": current.toString(),
        "Cache-Control": "no-store",
      },
    });
  } catch (err) {
    if (err?.name === "AbortError") return text(504, "Upstream feed request timed out.");
    if (err?.status) return text(err.status, err.message);
    return text(502, `Failed to fetch feed: ${err?.message || String(err)}`);
  } finally {
    clearTimeout(timer);
  }
}

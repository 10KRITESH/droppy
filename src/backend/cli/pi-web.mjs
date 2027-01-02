import { request as http } from "node:http";
import { request as https } from "node:https";
import { lookup } from "node:dns";
import { isIP } from "node:net";
import { execFile } from "node:child_process";

const MAX_FETCH_BYTES = 524288;
const MAX_PDF_BYTES = 262144;
const MAX_OUTPUT = 12288;
const FILLER_WORDS = new Set([
  "latest",
  "newest",
  "current",
  "recent",
  "today",
  "now",
  "what",
  "when",
  "where",
  "which",
  "who",
  "how",
  "does",
  "did",
  "with",
  "from",
  "about",
  "into",
  "this",
  "that",
  "there",
  "have",
  "has",
  "is",
  "was",
  "were",
  "are",
  "for",
  "and",
  "the",
  "you",
  "your",
  "can",
  "will",
]);
function isPrivateIpv4(ip) {
  const parts = ip.split(".").map(Number);
  if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return true;
  const [a, b, c] = parts;
  return (
    a === 0 ||
    a === 10 ||
    a === 127 ||
    a >= 224 ||
    (a === 100 && b >= 64 && b <= 127) ||
    (a === 169 && b === 254) ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 0 && (c === 0 || c === 2)) ||
    (a === 192 && b === 168) ||
    (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) ||
    (a === 203 && b === 0 && c === 113)
  );
}

function isPrivateIp(addr) {
  const raw = addr.toLowerCase().replace(/%.*$/, "");
  const kind = isIP(raw);
  if (kind === 4) return isPrivateIpv4(raw);
  if (kind !== 6) return true;
  if (raw === "::" || raw === "::1") return true;
  const v4 = raw.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/);
  if (v4) return isPrivateIpv4(v4[1]);
  const v4hex = raw.match(/^::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/);
  if (v4hex) {
    const hi = parseInt(v4hex[1], 16),
      lo = parseInt(v4hex[2], 16);
    return isPrivateIpv4(`${hi >> 8}.${hi & 255}.${lo >> 8}.${lo & 255}`);
  }
  const first = raw.split(":")[0] || "0";
  const seg = parseInt(first, 16);
  if (!Number.isFinite(seg)) return true;
  // Require global unicast. Exclude protocol assignments, documentation and transition ranges.
  if ((seg & 0xe000) !== 0x2000 || seg === 0x2002 || seg === 0x3fff) return true;
  if (seg === 0x2001 && (parseInt(raw.split(":")[1] || "0", 16) < 0x200 || raw.startsWith("2001:db8:")))
    return true;
  return false;
}

export function validatePublicUrl(raw) {
  let u;
  try {
    u = new URL(raw);
  } catch {
    throw Error("Invalid URL");
  }
  if (u.protocol !== "http:" && u.protocol !== "https:")
    throw Error("Only http and https URLs are allowed");
  if (u.username || u.password) throw Error("URLs with embedded credentials are blocked");
  const host = u.hostname.toLowerCase().replace(/^\[|\]$/g, "");
  if (!host || host === "localhost" || host.endsWith(".localhost") || host.endsWith(".local")) {
    throw Error("Local and private network URLs are blocked");
  }
  if (isIP(host)) {
    if (isPrivateIp(host)) throw Error("Private or loopback IP addresses are blocked");
  }
  u.hash = "";
  return u;
}

function decodeEntities(s) {
  return s
    .replace(/&nbsp;/gi, " ")
    .replace(/&amp;/gi, "&")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .replace(/&quot;/gi, '"')
    .replace(/&#39;|&apos;/gi, "'")
    .replace(/&#(\d+);/g, (_, n) => {
      const code = Number(n);
      return code > 0 && code < 0x110000 ? String.fromCodePoint(code) : "";
    });
}

function stripTags(html) {
  return decodeEntities(
    html
      .replace(/<\/(p|div|li|tr|h[1-6]|br)\s*>/gi, "\n")
      .replace(/<br\s*\/?>/gi, "\n")
      .replace(/<[^>]+>/g, " "),
  )
    .replace(/[ \t\f\v]+/g, " ")
    .replace(/ *\n */g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

export function htmlToText(html) {
  const cleaned = html
    .replace(/<!--[\s\S]*?-->/g, " ")
    .replace(
      /<(script|style|noscript|svg|template|nav|footer|aside|form|select|button)\b[\s\S]*?<\/\1>/gi,
      " ",
    );
  const main = cleaned.match(/<main\b[^>]*>([\s\S]*?)(?:<\/main>|$)/i);
  if (main) {
    const body = stripTags(main[1]);
    if (body.length >= 80) return body;
  }
  return stripTags(cleaned.replace(/<header\b[\s\S]*?<\/header>/gi, " "));
}

// Resolve inside the actual socket connection. Never perform a second, unchecked DNS lookup.
function publicLookup(host, options, cb) {
  lookup(host, { all: true }, (err, addresses) => {
    if (err || !addresses.length || addresses.some((a) => isPrivateIp(a.address))) {
      cb(Error("Host does not resolve exclusively to public addresses"));
      return;
    }
    if (options.all) cb(null, addresses);
    else cb(null, addresses[0].address, addresses[0].family);
  });
}

function request(url, signal) {
  return new Promise((resolve, reject) => {
    const send = url.protocol === "https:" ? https : http;
    send(
      url,
      {
        agent: false,
        signal,
        lookup: publicLookup,
        headers: {
          "User-Agent": "Droppy/1.0 (desktop assistant)",
          Accept: "*/*",
          "Accept-Encoding": "identity",
        },
      },
      resolve,
    )
      .on("error", reject)
      .end();
  });
}

async function download(raw, signal, redirects = 3) {
  let url = validatePublicUrl(raw);
  for (let hop = 0; hop <= redirects; hop++) {
    const res = await request(url, signal);
    const type = String(res.headers["content-type"] || "").toLowerCase();
    if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
      res.destroy();
      const next = validatePublicUrl(new URL(res.headers.location, url));
      if (url.protocol === "https:" && next.protocol !== "https:") throw Error("Insecure redirect");
      url = next;
      continue;
    }
    if (res.statusCode !== 200) {
      res.destroy();
      throw Error("HTTP " + res.statusCode);
    }
    const chunks = [];
    let size = 0,
      truncated = false;
    for await (const chunk of res) {
      const room = MAX_FETCH_BYTES - size;
      chunks.push(chunk.subarray(0, room));
      size += Math.min(room, chunk.length);
      if (chunk.length > room) {
        truncated = true;
        break;
      }
    }
    return { url, type, bytes: Buffer.concat(chunks), truncated };
  }
  throw Error("Too many redirects");
}

function extractPdf(bytes, signal, sandbox) {
  return new Promise((resolve, reject) => {
    const proc = execFile(
      "/usr/bin/bwrap",
      [
        ...sandbox,
        "/usr/bin/prlimit",
        "--cpu=4",
        "--as=268435456",
        "--",
        "/usr/bin/pdftotext",
        "-f",
        "1",
        "-l",
        "8",
        "-",
        "-",
      ],
      { env: {}, signal, timeout: 6000, maxBuffer: 131072, killSignal: "SIGKILL" },
      (err, text) => (err ? reject(Error("PDF extraction unavailable or failed")) : resolve(text)),
    );
    proc.stdin.on("error", () => {});
    proc.stdin.end(bytes);
  });
}
function deadline(signal) {
  const timeout = AbortSignal.timeout(15000);
  return signal ? AbortSignal.any([signal, timeout]) : timeout;
}
export async function fetchPublicUrl(raw, signal, sandbox) {
  const timeout = deadline(signal);
  const { url, type, bytes, truncated } = await download(raw, timeout);
  let body;
  if (type.includes("application/pdf") || bytes.subarray(0, 5).toString() === "%PDF-") {
    if (truncated || bytes.length > MAX_PDF_BYTES) throw Error("PDF exceeds 256 KiB");
    body = "PDF (up to 8 pages)\n" + (await extractPdf(bytes, timeout, sandbox));
  } else if (type.startsWith("text/") || /json|xml/.test(type)) {
    body = type.includes("html") ? htmlToText(bytes.toString()) : bytes.toString().trim();
  } else throw Error("Expected a text page or PDF");
  return (
    ("Source: " + url + "\n\n" + (body || "(empty page)")).slice(0, MAX_OUTPUT) +
    (truncated || body.length > MAX_OUTPUT ? "\n[excerpt]" : "")
  );
}

function field(xml, name) {
  const data = xml.match(new RegExp("<" + name + ">([\\s\\S]*?)</" + name + ">", "i"))?.[1] || "";
  return decodeEntities(data.replace(/^<!\[CDATA\[|\]\]>$/g, ""));
}
export function results(source, raw) {
  if (source === "Bing") {
    return [...raw.matchAll(/<item>([\s\S]*?)<\/item>/gi)]
      .slice(0, 10)
      .map(([, item]) => [field(item, "title"), field(item, "link"), field(item, "description")]);
  }
  const data = JSON.parse(raw);
  if (source === "Wikipedia")
    return (data.query?.search || []).map((r) => [
      r.title,
      "https://en.wikipedia.org/wiki/" + encodeURIComponent(r.title.replaceAll(" ", "_")),
      r.snippet,
    ]);
  const topics = (data.RelatedTopics || []).flatMap((t) => t.Topics || [t]);
  return [
    [data.Heading, data.AbstractURL, data.AbstractText || data.Answer],
    ...topics.slice(0, 4).map((t) => [t.Text, t.FirstURL, ""]),
  ];
}

export function queryTerms(query) {
  const words = [...new Set(query.toLowerCase().match(/[\p{L}\p{N}]+/gu) || [])].filter(
    (w) => w.length > 1,
  );
  const specific = words.filter((w) => !FILLER_WORDS.has(w));
  return specific.length ? specific : words;
}

export function simplifyQuery(query) {
  const parts = query.trim().split(/\s+/);
  const kept = parts.filter((p) => {
    const clean = p.toLowerCase().replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "");
    return clean && !FILLER_WORDS.has(clean);
  });
  return kept.join(" ");
}

function rowMatchesTerms(row, terms) {
  if (!terms.length) return true;
  const text = (String(row[0] || "") + " " + String(row[1] || "") + " " + String(row[2] || "")).toLowerCase();
  return terms.some((t) => text.includes(t));
}

export function rank(query, entries) {
  const words = [...new Set(query.toLowerCase().match(/[\p{L}\p{N}]+/gu) || [])].filter(
    (w) => w.length > 1,
  );
  const candidates = [];
  for (const [source, rows] of entries) {
    for (const [i, [title, link, snippet]] of rows.entries()) {
      if (!title || !link) continue;
      let url;
      try {
        url = validatePublicUrl(link);
      } catch {
        continue;
      }
      if (url.href.length > 1024) continue;
      for (const key of [...url.searchParams.keys()])
        if (/^(utm_|gclid|fbclid)/i.test(key)) url.searchParams.delete(key);
      const clean = (s) =>
        htmlToText(String(s || ""))
          .replace(/\s+/g, " ")
          .trim();
      const name = clean(title).slice(0, 150),
        summary = clean(snippet).slice(0, 400);
      const text = (name + " " + summary).toLowerCase();
      const hits = words.filter((w) => text.includes(w)).length;
      const score = hits * 4 + Number(url.protocol === "https:") + (source === "Bing" ? 2 : 0) - i / 10;
      candidates.push({ source, name, url, summary, score });
    }
  }
  const out = [],
    seen = new Set(),
    domains = new Map();
  for (const item of candidates.sort((a, b) => b.score - a.score)) {
    const key = item.url.href.replace(/\/$/, "");
    const host = item.url.hostname.replace(/^www\./, "");
    if (seen.has(key) || (domains.get(host) || 0) >= 2) continue;
    seen.add(key);
    domains.set(host, (domains.get(host) || 0) + 1);
    out.push(`[${out.length + 1}] ${item.name} (${item.source})\n${item.url}\n${item.summary}`);
    if (out.length === 8) break;
  }
  return out.join("\n\n").slice(0, MAX_OUTPUT);
}

export async function searchWeb(query, signal) {
  const fetchSource = async (name, url) => {
    const { bytes } = await download(url, timeout, 0);
    return [name, results(name, bytes.toString())];
  };
  const q = encodeURIComponent(query);
  const sources = [
    ["Bing", `https://www.bing.com/search?format=rss&q=${q}`],
    ["DuckDuckGo", `https://api.duckduckgo.com/?q=${q}&format=json&no_html=1&skip_disambig=1`],
    [
      "Wikipedia",
      `https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch=${q}&format=json&srlimit=5`,
    ],
  ];
  const timeout = deadline(signal);
  const responses = await Promise.allSettled(sources.map(([name, url]) => fetchSource(name, url)));
  signal?.throwIfAborted();
  const terms = queryTerms(query);
  let valid = responses.filter((r) => r.status === "fulfilled").map((r) => r.value);
  if (!valid.length) throw Error("All search sources failed");

  // Bing RSS intermittently returns unrelated cached pages (e.g. YouTube/WhatsApp)
  // for queries with filler words like "latest". Retry once without filler words
  // and drop off-topic Bing items so they are not presented as real answers.
  const bingEntry = valid.find(([name]) => name === "Bing");
  let bingRelevant = bingEntry ? bingEntry[1].filter((row) => rowMatchesTerms(row, terms)) : [];
  if (bingEntry && !bingRelevant.length) {
    const simpler = simplifyQuery(query);
    if (simpler && simpler.toLowerCase() !== query.trim().toLowerCase()) {
      try {
        const [, retryRows] = await fetchSource(
          "Bing",
          `https://www.bing.com/search?format=rss&q=${encodeURIComponent(simpler)}`,
        );
        bingRelevant = retryRows.filter((row) => rowMatchesTerms(row, terms));
      } catch {
        // Keep other sources if the retry fails.
      }
    }
    valid = valid.map(([name, rows]) => (name === "Bing" ? [name, bingRelevant] : [name, rows]));
  } else if (bingEntry && bingRelevant.length < bingEntry[1].length) {
    valid = valid.map(([name, rows]) => (name === "Bing" ? [name, bingRelevant] : [name, rows]));
  }
  const summary = rank(query, valid);
  return summary || "No matching results. Try a different or shorter query.";
}

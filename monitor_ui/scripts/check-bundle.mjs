// Builds monitor_ui twice and verifies:
// 1. Exact deterministic file set and byte-for-byte identical SHA-256 hashes across builds.
// 2. Strict CSP invariants matching `serves_the_pages_files` in `bot/tests/monitor.rs`.
// 3. Every asset referenced by the built bundle resolves to an explicitly served route.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const uiRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const staticDir = path.resolve(uiRoot, "../bot/assets/monitor");
const distDir = path.join(staticDir, "dist");
const viteBin = path.join(uiRoot, "node_modules/vite/bin/vite.js");
const staticServed = JSON.parse(
  fs.readFileSync(path.join(uiRoot, "static-assets.json"), "utf8"),
);

const EXPECTED_DIST_FILES = ["assets/app.js", "assets/style.css", "index.html"];
const COMPILED_SERVED = new Map([
  ["/assets/app.js", path.join(distDir, "assets/app.js")],
  ["/assets/style.css", path.join(distDir, "assets/style.css")],
]);
const REQUIRED_REACHED = [
  "/assets/app.js",
  "/assets/style.css",
  "/assets/archivo.woff2",
  "/assets/archivo-OFL.txt",
  "/manifest.webmanifest",
  "/sw.js",
];

// Same reference pattern as `serves_the_pages_files` in `bot/tests/monitor.rs`.
const REF_PATTERN =
  /(?:(?:from|import) ["']|(?:src=|href=|"src": ?|url\()["']?)(\.?\/[^"')\s]+)/g;

// W3C XML/DOM namespace URIs required verbatim by DOM APIs (`createElementNS` / `setAttributeNS`)
// inside Svelte 5's runtime. Allowed in JS only; never network URLs.
const ALLOWED_JS_HTTP_NAMESPACES = new Set([
  "http://www.w3.org/1999/xhtml",
  "http://www.w3.org/1999/xlink",
  "http://www.w3.org/2000/svg",
  "http://www.w3.org/1998/Math/MathML",
]);

function findDisallowedHttpUrls(text, allowDomNamespaces) {
  const disallowed = [];
  // `*` (not `+`) ensures bare `"http://"` literals are also caught.
  for (const match of text.matchAll(/http:\/\/[^\s"'`<>\\)]*/gi)) {
    const found = match[0];
    if (!allowDomNamespaces || !ALLOWED_JS_HTTP_NAMESPACES.has(found)) {
      disallowed.push(found);
    }
  }
  return disallowed;
}

function runBuild() {
  try {
    execFileSync(process.execPath, [viteBin, "build"], {
      cwd: uiRoot,
      stdio: "pipe",
      encoding: "utf8",
    });
  } catch (err) {
    if (err?.stdout) process.stderr.write(String(err.stdout));
    if (err?.stderr) process.stderr.write(String(err.stderr));
    throw err;
  }
}

function walkFiles(dir, prefix = "") {
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...walkFiles(full, rel));
    } else if (entry.isFile()) {
      results.push(rel);
    }
  }
  return results.sort();
}

function hashDist() {
  const files = walkFiles(distDir);
  const hashes = new Map();
  for (const rel of files) {
    const data = fs.readFileSync(path.join(distDir, rel));
    hashes.set(rel, {
      bytes: data.length,
      sha256: crypto.createHash("sha256").update(data).digest("hex"),
    });
  }
  return hashes;
}

function resolveServedAsset(urlPath) {
  assert.ok(urlPath.startsWith("/"), `expected root-relative path: ${urlPath}`);
  assert.ok(!urlPath.includes(".."), `path traversal in reference: ${urlPath}`);

  const compiled = COMPILED_SERVED.get(urlPath);
  if (compiled) {
    assert.ok(
      fs.existsSync(compiled) && fs.statSync(compiled).isFile(),
      `missing compiled asset: ${urlPath}`,
    );
    return compiled;
  }

  if (Object.hasOwn(staticServed, urlPath)) {
    const staticCandidate = path.join(staticDir, staticServed[urlPath].file);
    assert.ok(
      fs.existsSync(staticCandidate) && fs.statSync(staticCandidate).isFile(),
      `missing static asset on disk: ${urlPath}`,
    );
    return staticCandidate;
  }

  throw new Error(
    `Referenced asset is not on any served route in server.rs: ${urlPath}`,
  );
}

function extractRefs(text) {
  const refs = [];
  for (const match of text.matchAll(REF_PATTERN)) {
    const raw = match[1];
    if (raw.length <= 1) continue;
    refs.push(raw.startsWith("./") ? `/assets/${raw.slice(2)}` : raw);
  }
  return refs;
}

function assertHtmlCspClean(page) {
  assert.ok(
    page.includes("<title>Turu Monitor &amp; Control</title>"),
    "index.html missing expected title",
  );
  assert.ok(!/<style\b/i.test(page), "index.html contains inline <style>");
  assert.ok(!/\sstyle\s*=/i.test(page), "index.html contains inline style attribute");
  const badPageHttp = findDisallowedHttpUrls(page, false);
  assert.deepEqual(
    badPageHttp,
    [],
    `index.html contains disallowed http:// URL(s): ${badPageHttp.join(", ")}`,
  );

  // Every <script> tag must load an external local /assets/ script and have an empty body.
  const scriptTags = [
    ...page.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi),
  ];
  assert.ok(scriptTags.length > 0, "index.html missing module script tag");
  for (const [full, attrs, body] of scriptTags) {
    assert.equal(body.trim(), "", `index.html contains inline script body: ${full}`);
    assert.ok(
      /(?:^|\s)src=["']\/assets\/[^"']+["']/i.test(attrs),
      `index.html <script> must reference a local /assets/ file: ${full}`,
    );
  }
}

// 1. Build twice and verify exact file set + determinism.
runBuild();
const first = hashDist();
runBuild();
const second = hashDist();

assert.deepEqual([...first.keys()], EXPECTED_DIST_FILES, "unexpected dist file set");
assert.deepEqual([...second.keys()], EXPECTED_DIST_FILES, "unexpected dist file set on rebuild");
for (const file of EXPECTED_DIST_FILES) {
  assert.equal(
    first.get(file).sha256,
    second.get(file).sha256,
    `non-deterministic build output for ${file}`,
  );
}

// 2. Verify index.html CSP invariants and title.
const page = fs.readFileSync(path.join(distDir, "index.html"), "utf8");
assertHtmlCspClean(page);

// 3. Walk all referenced assets and check CSP / offline invariants.
const waiting = [...extractRefs(page), "/sw.js"];
const seen = new Set();

while (waiting.length > 0) {
  const urlPath = waiting.pop();
  if (seen.has(urlPath)) continue;
  seen.add(urlPath);

  const resolved = resolveServedAsset(urlPath);
  const bytes = fs.readFileSync(resolved);
  assert.ok(bytes.length > 0, `empty asset: ${urlPath}`);

  const ext = urlPath.split(".").pop();
  if (ext === "js" || ext === "css" || ext === "webmanifest") {
    const text = bytes.toString("utf8");
    assert.ok(!text.includes('style="'), `${urlPath} writes an inline style="`);
    const badHttp = findDisallowedHttpUrls(text, ext === "js");
    assert.deepEqual(
      badHttp,
      [],
      `${urlPath} contains disallowed http:// URL(s): ${badHttp.join(", ")}`,
    );
    waiting.push(...extractRefs(text));
  }
}

for (const required of REQUIRED_REACHED) {
  assert.ok(
    seen.has(required),
    `required asset ${required} was not reached (seen: ${[...seen].sort().join(", ")})`,
  );
}

const summary = EXPECTED_DIST_FILES.map(
  (file) => `${file} (${(first.get(file).bytes / 1024).toFixed(1)} KiB)`,
).join(", ");
console.log(`Bundle verified (deterministic, CSP-clean): ${summary}`);

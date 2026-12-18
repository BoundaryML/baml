#!/usr/bin/env node
// Headless Chromium E2E test for `reflect.Package.compile` in WebAssembly.
//
// Exercises the unmodified `baml build --wasm` bundle (`dist/playground.{mjs,wasm,compiler.wasm}`)
// on a real browser main thread (where V8 enforces the 8 MiB synchronous
// `WebAssembly.Instance` cap that Node.js does not).
//
// Usage:
//   NODE_PATH=/path/to/node_modules node examples/wasm-reflect-demo/e2e_browser.mjs
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import http from "node:http";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const rootDir = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".wasm": "application/wasm",
  ".mts": "text/plain; charset=utf-8",
};

function startServer() {
  const server = http.createServer(async (req, res) => {
    const urlPath = new URL(req.url, "http://127.0.0.1").pathname;
    const rel = urlPath === "/" ? "/index.html" : urlPath;
    const safePath = path.normalize(path.join(rootDir, rel));
    if (!safePath.startsWith(rootDir)) {
      res.writeHead(403).end("Forbidden");
      return;
    }
    try {
      const data = await fs.readFile(safePath);
      const ext = path.extname(safePath);
      res.writeHead(200, {
        "Content-Type": MIME[ext] ?? "application/octet-stream",
        "Cache-Control": "no-store",
      });
      res.end(data);
    } catch {
      res.writeHead(404).end("Not found");
    }
  });
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({ server, url: `http://127.0.0.1:${addr.port}` });
    });
  });
}

async function runPreset(page, presetId, expectedSubstring) {
  await page.selectOption("#preset-select", presetId);
  await page.click("#run-btn");
  await page.waitForFunction(
    (expected) => {
      const btn = document.getElementById("run-btn");
      const out = document.getElementById("output-body")?.textContent ?? "";
      return btn && !btn.disabled && out.includes(expected);
    },
    expectedSubstring,
    { timeout: 60_000 },
  );
  const timing = await page.textContent("#timing-meta");
  const output = await page.textContent("#output-body");
  console.log(`[browser-e2e] preset=${presetId} timing=${timing?.trim()}`);
  return output ?? "";
}

const { server, url } = await startServer();
const browser = await chromium.launch({ headless: true });

try {
  const page = await browser.newPage();
  const consoleErrors = [];
  const pageErrors = [];
  const failedRequests = [];

  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => {
    pageErrors.push(err.stack || err.message || String(err));
  });
  page.on("response", (resp) => {
    if (resp.status() >= 400) {
      failedRequests.push(`${resp.status()} ${resp.url()}`);
    }
  });

  await page.goto(url, { waitUntil: "domcontentloaded" });

  // Preset 1 runs automatically after `instantiate()` completes.
  await page.waitForFunction(
    () => {
      const status = document.getElementById("status-text")?.textContent ?? "";
      const btn = document.getElementById("run-btn");
      const out = document.getElementById("output-body")?.textContent ?? "";
      return status.includes("Wasm ready") && btn && !btn.disabled && out.includes("Hello, Browser!");
    },
    null,
    { timeout: 60_000 },
  );
  const p1Out = (await page.textContent("#output-body")) ?? "";
  const p1Timing = (await page.textContent("#timing-meta"))?.trim();
  console.log(`[browser-e2e] preset=hello (auto) timing=${p1Timing}`);
  assert.match(p1Out, /"sum":\s*55/);
  assert.match(p1Out, /Hello from dynamically compiled BAML inside WebAssembly!/);

  // Preset 2: mount host package via `reflect.Package.current()`.
  const p2Out = await runPreset(page, "host-mount", '"doubled": 42');
  assert.match(p2Out, /Called host\.double\(21\) => 42/);
  assert.match(p2Out, /baml_wasm_compiler\.wasm \(sidecar\)/);

  // Preset 3: `baml.json.decode` & pattern matching.
  const p3Out = await runPreset(page, "json-decode", '"Grace": "S+"');
  assert.match(p3Out, /"Ada":\s*"A"/);

  // Preset 4: async timer yielding cleanly on browser event loop.
  const p4Out = await runPreset(page, "async-sleep", "async sleep completed in browser wasm");
  assert.match(p4Out, /Step 2: resumed cleanly!/);

  // Preset 5: structured `reflect.errors.CompilationError` diagnostics.
  const p5Out = await runPreset(page, "compile-error", "[E0001]");
  assert.match(p5Out, /mismatched types/);
  assert.match(p5Out, /phase=type/);

  assert.deepEqual(failedRequests, [], `unexpected HTTP errors: ${failedRequests.join(", ")}`);
  assert.deepEqual(consoleErrors, [], `unexpected browser console errors: ${consoleErrors.join("\n")}`);
  assert.deepEqual(pageErrors, [], `unexpected browser page errors: ${pageErrors.join("\n")}`);

  console.log("[browser-e2e] ALL 5 PRESETS PASSED IN CHROMIUM");
} finally {
  await browser.close();
  await new Promise((resolve) => server.close(resolve));
}

#!/usr/bin/env node
import http from "node:http";
import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const rootDir = path.dirname(fileURLToPath(import.meta.url));
const port = Number(process.env.PORT ?? 4173);

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".wasm": "application/wasm",
  ".mts": "text/plain; charset=utf-8",
};

const server = http.createServer(async (req, res) => {
  const urlPath = new URL(req.url, `http://localhost:${port}`).pathname;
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

server.listen(port, "127.0.0.1", () => {
  console.log(`Serving wasm-reflect-demo at http://127.0.0.1:${port}`);
});

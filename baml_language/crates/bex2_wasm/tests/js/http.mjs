// The loader's HTTP import against a local Node HTTP server, through the
// completion protocol: `http_start` is called directly with an encoded
// request (u32 length, JSON head, body) and the completions the loader
// delivers to `baml_wasm_complete` are recorded. Covers a whole body, a slow
// chunked body and a server-sent-event stream delivered incrementally, abort,
// a request timeout, a connect timeout, and a request body.
// Usage: node http.mjs <runtime.wasm>. Prints one JSON line on success.

import { createServer } from "node:http";
import { Status } from "../../js/loader.mjs";
import { check, eq, instantiateCapturing, put, sleep } from "./harness.mjs";

const closed = [];
const server = createServer(async (req, res) => {
  req.on("close", () => closed.push(req.url));
  const chunks = [];
  for await (const c of req) chunks.push(c);
  const body = Buffer.concat(chunks).toString();
  switch (req.url) {
    case "/whole":
      res.writeHead(200, { "content-type": "text/plain", "x-test": "1" });
      res.end("hello whole body");
      return;
    case "/echo":
      res.writeHead(201, { "content-type": "application/json" });
      res.end(JSON.stringify({ method: req.method, body, header: req.headers["x-in"] }));
      return;
    case "/chunked":
      res.writeHead(200, { "content-type": "text/plain" });
      for (let i = 0; i < 4; i++) {
        res.write(`chunk${i};`);
        await sleep(60);
      }
      res.end();
      return;
    case "/sse":
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      for (let i = 0; i < 3; i++) {
        res.write(`data: event${i}\n\n`);
        await sleep(60);
      }
      res.end();
      return;
    case "/hang":
      res.writeHead(200, { "content-type": "text/plain" });
      res.write("first;");
      // Never ends; the client aborts or times out.
      return;
    case "/slow-head":
      await sleep(5000);
      res.end("late");
      return;
    default:
      res.writeHead(404);
      res.end("not found");
  }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;

const { rt, host, completions } = await instantiateCapturing(process.argv[2], {});
const enc = new TextEncoder();
const dec = new TextDecoder();
let nextOp = 100;

function start(spec, body = new Uint8Array()) {
  const op = nextOp++;
  const head = enc.encode(JSON.stringify(spec));
  const buf = new Uint8Array(4 + head.length + body.length);
  new DataView(buf.buffer).setUint32(0, head.length, true);
  buf.set(head, 4);
  buf.set(body, 4 + head.length);
  const ptr = put(rt, buf);
  host.http_start(op, ptr, buf.length);
  rt.exports.baml_wasm_free(ptr, buf.length);
  return op;
}
const of = (op) => completions.filter((c) => c.op === op);
async function until(op, pred, ms = 5000) {
  const t = performance.now();
  while (!pred(of(op))) {
    if (performance.now() - t > ms) throw new Error(`op ${op} timed out: ${JSON.stringify(of(op).map((c) => c.status))}`);
    await sleep(5);
  }
  return of(op);
}
const finished = (cs) => cs.some((c) => c.status !== Status.Data);
const text = (cs) => cs.slice(1).filter((c) => c.status === Status.Data).map((c) => dec.decode(c.data)).join("");
const report = {};

// Whole body: head, data, end.
{
  const op = start({ method: "GET", url: `${base}/whole`, headers: [["accept", "text/plain"]] });
  const cs = await until(op, finished);
  const head = JSON.parse(dec.decode(cs[0].data));
  eq(head.status, 200, "whole: status");
  check(head.headers.some(([k, v]) => k === "x-test" && v === "1"), "whole: headers");
  eq(text(cs), "hello whole body", "whole: body");
  eq(cs.at(-1).status, Status.End, "whole: ends with End");
}

// Request body and method.
{
  const op = start({ method: "POST", url: `${base}/echo`, headers: [["x-in", "yes"]] }, enc.encode("payload"));
  const cs = await until(op, finished);
  eq(JSON.parse(dec.decode(cs[0].data)).status, 201, "echo: status");
  eq(JSON.parse(text(cs)), { method: "POST", body: "payload", header: "yes" }, "echo: body");
}

// Slow chunked body: chunks arrive incrementally, before the end.
{
  const op = start({ method: "GET", url: `${base}/chunked`, headers: [] });
  const cs = await until(op, finished);
  eq(text(cs), "chunk0;chunk1;chunk2;chunk3;", "chunked: body");
  const data = cs.filter((c, i) => i > 0 && c.status === Status.Data);
  check(data.length >= 3, `chunked: delivered in ${data.length} completions`);
  const spread = data.at(-1).at - data[0].at;
  check(spread >= 100, `chunked: chunks spread over ${spread.toFixed(0)} ms`);
  report.chunked_completions = data.length;
}

// Server-sent events: each event is delivered as it is sent.
{
  const op = start({ method: "GET", url: `${base}/sse`, headers: [["accept", "text/event-stream"]] });
  const first = await until(op, (cs) => cs.length >= 2);
  check(!finished(first), "sse: first event arrives before the stream ends");
  eq(dec.decode(first[1].data), "data: event0\n\n", "sse: first event");
  const cs = await until(op, finished);
  eq(text(cs), "data: event0\n\ndata: event1\n\ndata: event2\n\n", "sse: all events");
}

// Abort: no completions after http_abort, and the connection closes.
{
  const op = start({ method: "GET", url: `${base}/hang`, headers: [] });
  await until(op, (cs) => cs.length >= 2);
  const n = of(op).length;
  host.http_abort(op);
  await sleep(100);
  eq(of(op).length, n, "abort: nothing delivered after abort");
  check(closed.includes("/hang"), "abort: the server saw the connection close");
}

// Request timeout while the body is streaming.
{
  const op = start({ method: "GET", url: `${base}/hang`, headers: [], timeout_ms: 150 });
  const t = performance.now();
  const cs = await until(op, finished);
  eq(cs.at(-1).status, Status.Timeout, "timeout: Timeout status");
  eq(dec.decode(cs.at(-1).data), "timeout", "timeout: payload names the limit");
  check(performance.now() - t >= 140, "timeout: not early");
}

// Connect timeout: applies until the response head arrives.
{
  const op = start({ method: "GET", url: `${base}/slow-head`, headers: [], connect_timeout_ms: 100 });
  const cs = await until(op, finished);
  eq([cs.length, cs[0].status, dec.decode(cs[0].data)], [1, Status.Timeout, "connect_timeout"], "connect timeout");
}

// Connection refused: an Error completion.
{
  const port = server.address().port;
  const op = start({ method: "GET", url: `http://127.0.0.1:${port === 1 ? 2 : 1}/`, headers: [] });
  const cs = await until(op, finished);
  eq([cs.length, cs[0].status], [1, Status.Error], "refused: Error");
}

rt.close();
server.closeAllConnections();
server.close();
report.ok = true;
report.http_start = rt.stats.http_start;
console.log(JSON.stringify(report));

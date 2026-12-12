// The loader's WebSocket imports against a local server (ws_server.mjs),
// through the completion protocol: the `ws_*` imports are called directly
// and the completions the loader delivers to `baml_wasm_complete` are
// recorded. Covers open (with and without headers), text and binary
// messages in order, events queued before `ws_recv`, a large binary
// message, close during a pending receive, send after close, the close-code
// mapping, an abrupt disconnect, a connect timeout, a refused connection, an
// invalid URL, cancelling an open, releasing an open socket, an injected
// constructor, and a host without `WebSocket`.
// Usage: node ws.mjs <runtime.wasm>. Prints one JSON line on success.

import { Status } from "../../js/loader.mjs";
import { check, eq, instantiateCapturing, put, sleep } from "./harness.mjs";
import { startWsServer } from "./ws_server.mjs";

const srv = await startWsServer();
const base = `ws://127.0.0.1:${srv.port}`;

const { rt, host, completions } = await instantiateCapturing(process.argv[2], {});
const enc = new TextEncoder();
const dec = new TextDecoder();
let nextOp = 100;

const of = (op) => completions.filter((c) => c.op === op);
async function until(op, ms = 5000) {
  const t = performance.now();
  while (of(op).length === 0) {
    if (performance.now() - t > ms) throw new Error(`op ${op} did not complete`);
    await sleep(5);
  }
  return of(op)[0];
}

function open(spec, h = host) {
  const op = nextOp++;
  const bytes = enc.encode(JSON.stringify({ headers: [], timeout_ms: null, ...spec }));
  const ptr = put(rt, bytes);
  const rc = h.ws_open(op, ptr, bytes.length);
  rt.exports.baml_wasm_free(ptr, bytes.length);
  return { op, rc };
}

async function connect(path, extra = {}) {
  const { op, rc } = open({ url: `${base}${path}`, ...extra });
  eq(rc, 0, `${path}: ws_open returns 0`);
  const c = await until(op);
  eq(c.status, Status.End, `${path}: open completes with End (${dec.decode(c.data)})`);
  eq(c.data.length, 4, `${path}: the handle is 4 bytes`);
  const handle = new DataView(c.data.buffer).getUint32(0, true);
  check(handle !== 0, "the handle is not 0");
  return handle;
}

function recv(socket) {
  const op = nextOp++;
  host.ws_recv(op, socket);
  return op;
}

async function next(socket) {
  const c = await until(recv(socket));
  if (c.status !== Status.End) return { error: c.status, message: dec.decode(c.data) };
  const d = c.data;
  switch (d[0]) {
    case 1:
      return { text: dec.decode(d.subarray(1)) };
    case 2:
      return { binary: [...d.subarray(1)] };
    case 3:
      return {
        close: new DataView(d.buffer, d.byteOffset).getUint16(1, true),
        clean: d[3] === 1,
        reason: dec.decode(d.subarray(4)),
      };
    default:
      throw new Error(`unknown event kind ${d[0]}`);
  }
}

function send(socket, data) {
  const binary = typeof data !== "string";
  const bytes = binary ? data : enc.encode(data);
  const ptr = put(rt, bytes);
  const rc = host.ws_send(socket, binary ? 2 : 1, ptr, bytes.length);
  rt.exports.baml_wasm_free(ptr, bytes.length);
  return rc;
}

function close(socket, code, reason) {
  const bytes = enc.encode(reason);
  const ptr = put(rt, bytes);
  host.ws_close(socket, code, ptr, bytes.length);
  rt.exports.baml_wasm_free(ptr, bytes.length);
}

async function endedOf(path, ms = 2000) {
  const t = performance.now();
  while (!srv.ended.has(path)) {
    if (performance.now() - t > ms) throw new Error(`the server did not see ${path} end`);
    await sleep(5);
  }
  return srv.ended.get(path);
}

const report = {};

// Echo: text and binary, in order; a pending receive completes when the
// message arrives.
{
  const s = await connect("/echo");
  const pending = recv(s);
  await sleep(30);
  eq(of(pending).length, 0, "echo: a receive waits for a message");
  eq(send(s, "hello"), 0, "echo: send text");
  eq(send(s, new Uint8Array([0, 1, 255])), 0, "echo: send binary");
  eq(send(s, ""), 0, "echo: send empty text");
  const c = await until(pending);
  eq(dec.decode(c.data.subarray(1)), "hello", "echo: text echoed");
  eq(c.data[0], 1, "echo: text tag");
  eq(await next(s), { binary: [0, 1, 255] }, "echo: binary echoed");
  eq(await next(s), { text: "" }, "echo: empty text echoed");

  // A large binary message.
  const big = new Uint8Array(1 << 20);
  for (let i = 0; i < big.length; i++) big[i] = i % 251;
  eq(send(s, big), 0, "echo: send 1 MiB");
  const got = await until(recv(s), 10000);
  eq([got.data[0], got.data.length], [2, big.length + 1], "echo: 1 MiB echoed");
  check(got.data.subarray(1).every((b, i) => b === i % 251), "echo: 1 MiB content");

  // Close during a pending receive: the receive gets the peer's echo.
  const waiting = recv(s);
  close(s, 1000, "bye");
  eq(send(s, "late"), 1, "echo: send after close is refused");
  const ev = await until(waiting);
  eq(ev.data[0], 3, "echo: close event");
  eq(await next(s), { close: 1000, clean: true, reason: "bye" }, "echo: every later receive returns the close");
  eq(await endedOf("/echo"), "1000", "echo: the server saw 1000");
  host.ws_release(s);
}

// Events that arrive before the program asks are queued, in order, and the
// close event stays queued.
{
  const s = await connect("/push");
  await sleep(100);
  eq(await next(s), { text: "a" }, "push: first");
  eq(await next(s), { text: "b" }, "push: second");
  eq(await next(s), { binary: [1, 2, 3] }, "push: third");
  eq(await next(s), { close: 4001, clean: true, reason: "server bye" }, "push: close");
  eq(await next(s), { close: 4001, clean: true, reason: "server bye" }, "push: close again");
  eq(send(s, "x"), 1, "push: send after the peer closed is refused");
  host.ws_release(s);
}

// Request headers reach the server (Node passes them to undici).
{
  const s = await connect("/headers", { headers: [["x-test", "42"]] });
  eq(await next(s), { text: "42" }, "headers: received");
  host.ws_release(s);
  const t = await connect("/headers");
  eq(await next(t), { text: "none" }, "headers: none sent");
  host.ws_release(t);
}

// Close codes the WebSocket API cannot send are sent as 1000.
{
  const s = await connect("/record");
  close(s, 1001, "going");
  eq(await next(s), { close: 1000, clean: true, reason: "going" }, "record: close echoed");
  eq(await endedOf("/record"), "1000", "record: 1001 is sent as 1000");
  host.ws_release(s);
  srv.ended.delete("/record");
  const t = await connect("/record");
  close(t, 4999, "custom");
  eq(await next(t), { close: 4999, clean: true, reason: "custom" }, "record: 4999");
  host.ws_release(t);
}

// An abrupt disconnect: the queued message, then an unclean 1006.
{
  const s = await connect("/drop");
  eq(await next(s), { text: "x" }, "drop: message before the drop");
  const ev = await next(s);
  eq([ev.close, ev.clean], [1006, false], "drop: unclean 1006");
  host.ws_release(s);
}

// Releasing an open socket closes it (a close frame without a code).
{
  srv.ended.delete("/record");
  const s = await connect("/record");
  const waiting = recv(s);
  host.ws_release(s);
  eq(await endedOf("/record"), "1005", "release: the server saw the close");
  await sleep(30);
  eq(of(waiting).length, 0, "release: the pending receive is not completed");
  const unknown = await until(recv(s));
  eq(unknown.status, Status.Error, "release: the handle is forgotten");
}

// Connect timeout.
{
  const t = performance.now();
  const { op } = open({ url: `${base}/never`, timeout_ms: 150 });
  const c = await until(op);
  eq([c.status, dec.decode(c.data)], [Status.Timeout, "timeout"], "timeout: Timeout");
  check(performance.now() - t >= 140, "timeout: not early");
}

// Refused connection and invalid URL: Error completions.
{
  const { op } = open({ url: `ws://127.0.0.1:${srv.port === 1 ? 2 : 1}/` });
  const c = await until(op);
  eq(c.status, Status.Error, "refused: Error");
  report.refused_message = dec.decode(c.data);
  const bad = open({ url: "http://[bad" });
  const b = await until(bad.op);
  eq(b.status, Status.Error, "invalid URL: Error");
  report.invalid_url_message = dec.decode(b.data);
}

// Cancelling a pending open: never completed.
{
  const { op } = open({ url: `${base}/never` });
  await sleep(30);
  host.ws_cancel(op);
  await sleep(100);
  eq(of(op).length, 0, "cancel: no completion");
}

// rt.close() closes open sockets.
{
  srv.ended.delete("/record");
  await connect("/record");
  rt.close();
  eq(await endedOf("/record"), "1005", "rt.close: the socket closed");
}

// An injected constructor receives the URL and the headers; `WebSocket:
// false` (no constructor) makes ws_open return -1.
{
  const seen = [];
  class FakeWebSocket extends EventTarget {
    constructor(url, init) {
      super();
      seen.push([url, init ?? null]);
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        this.dispatchEvent(new Event("open"));
        const m = new Event("message");
        m.data = "injected";
        this.dispatchEvent(m);
      }, 1);
    }
    send() {}
    close() {}
  }
  const fake = await instantiateCapturing(process.argv[2], { WebSocket: FakeWebSocket });
  const op = nextOp++;
  const bytes = enc.encode(JSON.stringify({ url: "ws://fake/", headers: [["a", "1"]], timeout_ms: null }));
  const ptr = put(fake.rt, bytes);
  eq(fake.host.ws_open(op, ptr, bytes.length), 0, "injected: started");
  const t = performance.now();
  while (!fake.completions.some((c) => c.op === op)) {
    if (performance.now() - t > 2000) throw new Error("injected: no completion");
    await sleep(5);
  }
  eq(seen, [["ws://fake/", { headers: [["a", "1"]] }]], "injected: constructor arguments");
  fake.rt.close();

  const none = await instantiateCapturing(process.argv[2], { WebSocket: false });
  const p2 = put(none.rt, bytes);
  eq(none.host.ws_open(nextOp++, p2, bytes.length), -1, "no WebSocket: ws_open returns -1");
  none.rt.close();
}

srv.close();
report.ok = true;
report.ws_open = rt.stats.ws_open;
console.log(JSON.stringify(report));

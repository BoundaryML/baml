// A small RFC 6455 WebSocket server for the WebSocket tests, on `node:net`
// alone. The request path picks the behaviour:
//
//   /echo     echoes text and binary messages; answers a close frame with
//             the same frame and ends the connection.
//   /headers  first sends the value of the `x-test` request header (or
//             `none`) as text, then echoes.
//   /push     right after the handshake sends "a", "b", the bytes 1 2 3,
//             and a close frame 4001 "server bye".
//   /drop     sends "x", then destroys the TCP connection without a close
//             frame.
//   /record   echoes, and records how the client ended the connection.
//   /never    never answers the handshake.
//   /status   sends how the last `/record` connection ended (as in `ended`),
//             or `open`, then echoes.
//
// Every path records how the connection ended in `ended` (path -> close
// code, `1005` for a close frame without a code, or `eof`).
//
// Run directly (`node ws_server.mjs`), it prints `port <n>`, then one line
// `ended <path> <code>` per connection that ends, until stdin closes.

import { createHash } from "node:crypto";
import { createServer } from "node:net";
import { pathToFileURL } from "node:url";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

function frame(opcode, payload) {
  const n = payload.length;
  const head = n < 126 ? Buffer.from([0x80 | opcode, n]) : n < 65536 ? Buffer.alloc(4) : Buffer.alloc(10);
  if (n >= 126) {
    head[0] = 0x80 | opcode;
    if (n < 65536) {
      head[1] = 126;
      head.writeUInt16BE(n, 2);
    } else {
      head[1] = 127;
      head.writeBigUInt64BE(BigInt(n), 2);
    }
  }
  return Buffer.concat([head, Buffer.from(payload)]);
}

function closePayload(code, reason) {
  const r = Buffer.from(reason);
  const p = Buffer.alloc(2 + r.length);
  p.writeUInt16BE(code, 0);
  r.copy(p, 2);
  return p;
}

export async function startWsServer({ onEnded } = {}) {
  const ended = new Map();
  const sockets = new Set();
  const server = createServer((sock) => {
    sockets.add(sock);
    let buf = Buffer.alloc(0);
    let path = null;
    let endedWith = "eof";
    let message = [];
    let messageOp = 0;
    const send = (op, payload) => {
      if (!sock.destroyed) sock.write(frame(op, payload));
    };
    let done = false;
    const finish = () => {
      if (path === null || done) return;
      done = true;
      ended.set(path, endedWith);
      onEnded?.(path, endedWith);
    };
    sock.on("close", finish);
    sock.on("error", () => {});
    sock.on("data", (d) => {
      buf = Buffer.concat([buf, d]);
      if (path === null) {
        const end = buf.indexOf("\r\n\r\n");
        if (end < 0) return;
        const lines = buf.subarray(0, end).toString("latin1").split("\r\n");
        buf = buf.subarray(end + 4);
        path = lines[0].split(" ")[1];
        const headers = {};
        for (const l of lines.slice(1)) {
          const i = l.indexOf(":");
          headers[l.slice(0, i).trim().toLowerCase()] = l.slice(i + 1).trim();
        }
        if (path === "/never") return;
        const accept = createHash("sha1").update(headers["sec-websocket-key"] + GUID).digest("base64");
        sock.write(
          "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
            `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
        );
        if (path === "/headers") send(1, Buffer.from(headers["x-test"] ?? "none"));
        if (path === "/status") send(1, Buffer.from(ended.get("/record") ?? "open"));
        if (path === "/push") {
          send(1, Buffer.from("a"));
          send(1, Buffer.from("b"));
          send(2, Buffer.from([1, 2, 3]));
          send(8, closePayload(4001, "server bye"));
        }
        if (path === "/drop") {
          send(1, Buffer.from("x"));
          setTimeout(() => sock.destroy(), 20);
        }
      }
      for (;;) {
        if (buf.length < 2) return;
        const fin = (buf[0] & 0x80) !== 0;
        const op = buf[0] & 0x0f;
        let len = buf[1] & 0x7f;
        let off = 2;
        if (len === 126) {
          if (buf.length < 4) return;
          len = buf.readUInt16BE(2);
          off = 4;
        } else if (len === 127) {
          if (buf.length < 10) return;
          len = Number(buf.readBigUInt64BE(2));
          off = 10;
        }
        const masked = (buf[1] & 0x80) !== 0;
        const mask = masked ? buf.subarray(off, off + 4) : null;
        if (masked) off += 4;
        if (buf.length < off + len) return;
        const payload = Buffer.from(buf.subarray(off, off + len));
        buf = buf.subarray(off + len);
        if (mask) for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i % 4];
        if (op === 8) {
          endedWith = payload.length >= 2 ? String(payload.readUInt16BE(0)) : "1005";
          if (path !== "/push") send(8, payload);
          sock.end();
          return;
        }
        if (op === 9) {
          send(10, payload);
          continue;
        }
        if (op === 1 || op === 2) {
          messageOp = op;
          message = [payload];
        } else if (op === 0) {
          message.push(payload);
        } else {
          continue;
        }
        if (fin) send(messageOp, Buffer.concat(message));
      }
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return {
    port: server.address().port,
    ended,
    close() {
      for (const s of sockets) s.destroy();
      server.close();
    },
  };
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const srv = await startWsServer({
    onEnded: (path, how) => process.stdout.write(`ended ${path} ${how}\n`),
  });
  process.stdout.write(`port ${srv.port}\n`);
  process.stdin.resume();
  process.stdin.on("end", () => {
    srv.close();
    process.exit(0);
  });
}

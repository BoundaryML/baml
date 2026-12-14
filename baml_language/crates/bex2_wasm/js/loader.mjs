// Host loader for the BAML wasm runtime module.
//
// Runs unchanged in Node 22+ and in browsers; it has no dependencies. It
// instantiates a runtime module (`runtime.wasm`) or a merged runtime-plus-
// program module produced by `baml_wasm::link`, implements the `baml_host`
// imports, delivers asynchronous completions, and drives the scheduler from
// the event loop. WASM_BACKEND.md ("Host interface", "Host loader") specifies
// the protocol.
//
//   import { BamlRuntime } from "./loader.mjs";
//   const rt = await BamlRuntime.instantiate(bytes, { env: { KEY: "v" } });
//   const result = await rt.call("my_function", { arg: 1 });
//
// `call` returns the parsed JSON result or throws a `BamlError` carrying the
// rendered BAML exception or panic.

const encoder = new TextEncoder();
const decoder = new TextDecoder();
// Environment keys keep a leading U+FEFF, which the default decoder strips.
const keyDecoder = new TextDecoder("utf-8", { ignoreBOM: true });

/** Completion status codes (`baml_wasm_complete`). */
export const Status = Object.freeze({ Data: 0, End: 1, Error: 2, Timeout: 3 });

/** VFS error codes (`baml_wasm_vfs_*`). */
const VFS_ERRORS = {
  [-1]: "ENOENT",
  [-2]: "EEXIST",
  [-3]: "ENOTDIR",
  [-4]: "EISDIR",
  [-5]: "ENOTEMPTY",
  [-6]: "EINVAL",
  [-7]: "EBUSY",
  [-8]: "EIO",
  [-9]: "ENOMEM",
};

const CHANGE_KINDS = { 1: "write", 2: "remove", 3: "mkdir", 4: "rename", 5: "overflow" };

/** A BAML call failed: an uncaught exception or panic, an `Exit`, a usage
 * error, or failed program initialization. */
export class BamlError extends Error {
  constructor(outcome) {
    const text = outcome.kind === "exit" ? `program exited with code ${outcome.exit_code}` : outcome.message;
    super(text);
    this.name = "BamlError";
    /** `uncaught`, `init`, `exit`, `arguments`, or `render`. */
    this.kind = outcome.kind;
    /** The rendered `baml.errors.Context`, or null. */
    this.context = outcome.context ?? null;
    /** The exit code a packed executable would return. */
    this.exitCode = outcome.exit_code;
  }
}

/** A VFS operation failed. `code` is a POSIX-style name such as `ENOENT`. */
export class VfsError extends Error {
  constructor(op, path, rc) {
    const code = VFS_ERRORS[rc] ?? `E${rc}`;
    super(`${op} ${path}: ${code}`);
    this.name = "VfsError";
    this.code = code;
    this.errno = rc;
  }
}

const isNode = typeof process !== "undefined" && process.versions?.node !== undefined;

/** Runs `fn` on a later macrotask, so the event loop gets a turn first. */
const nextMacrotask = (() => {
  if (typeof setImmediate === "function") return (fn) => setImmediate(fn);
  if (typeof MessageChannel === "function") {
    const queue = [];
    const ch = new MessageChannel();
    ch.port1.onmessage = () => queue.shift()?.();
    return (fn) => {
      queue.push(fn);
      ch.port2.postMessage(0);
    };
  }
  return (fn) => setTimeout(fn, 0);
})();

function defaultSink(stream) {
  if (isNode) {
    const out = stream === 1 ? process.stdout : process.stderr;
    return (bytes) => out.write(bytes);
  }
  // Browsers: buffer to whole lines for the console.
  let pending = "";
  const log = stream === 1 ? console.log : console.error;
  const dec = new TextDecoder();
  const write = (bytes) => {
    pending += dec.decode(bytes, { stream: true });
    let nl;
    while ((nl = pending.indexOf("\n")) >= 0) {
      log(pending.slice(0, nl));
      pending = pending.slice(nl + 1);
    }
  };
  // Shows a final line that has no newline; called when the runtime closes.
  write.flushDefault = () => {
    pending += dec.decode();
    if (pending !== "") log(pending);
    pending = "";
  };
  return write;
}

/** Longest delay `setTimeout` honours; larger delays fire after about 1 ms. */
const MAX_TIMEOUT_MS = 2 ** 31 - 1;

/**
 * Calls `fn` after `delayMs` milliseconds, re-arming in steps for delays
 * longer than `setTimeout` supports. Returns a function that cancels it.
 */
function longTimeout(delayMs, fn) {
  let remaining = Number.isFinite(delayMs) ? Math.max(0, delayMs) : MAX_TIMEOUT_MS;
  let handle;
  const arm = () => {
    const step = Math.min(remaining, MAX_TIMEOUT_MS);
    remaining -= step;
    handle = setTimeout(remaining > 0 ? arm : fn, step);
  };
  arm();
  return () => clearTimeout(handle);
}

function nowNs() {
  return BigInt(Math.round(performance.now() * 1e6));
}

export class BamlRuntime {
  /**
   * Instantiates `source` (bytes, a `WebAssembly.Module`, or a `Response`),
   * initializes the runtime, populates the VFS, and registers the program
   * if the module is a merged one (it exports `BAML_PROGRAM`).
   *
   * Options:
   * - `env`: object of environment variables (default: none; `TZ` defaults
   *   to the host time zone). `baml.env` and `HOME` lookups read it.
   * - `args`: what `baml.sys.args` returns (array of strings).
   * - `stdout`, `stderr`: functions that receive each write as a
   *   `Uint8Array` (default: `process.stdout`/`stderr` in Node, the console in
   *   browsers).
   * - `files`: object mapping VFS paths to contents (string or bytes).
   * - `cwd`: VFS working directory (must exist after `files` are written).
   * - `maxHeapBytes`, `initialHeapBytes`, `taskStackSize`: memory settings.
   * - `timeSliceMs`: preemption time slice; `fuel`: back-edge polls between
   *   clock checks.
   * - `tickBudgetMs`: longest a single driver run may take before the loader
   *   yields to the event loop (default 50).
   * - `gcStress`: collect at every allocation.
   * - `fetch`: the `fetch` implementation for `baml.http` (default
   *   `globalThis.fetch`).
   * - `WebSocket`: the `WebSocket` constructor for `baml.ws` (default
   *   `globalThis.WebSocket`). Request headers are passed to it as
   *   `new WebSocket(url, { headers })` (undici's extension) in Node, or
   *   when this option is given; otherwise a connect with headers fails.
   * - `descriptor`: address of the program descriptor, for a module that
   *   does not export `BAML_PROGRAM`.
   * - `register`: set to false to skip program registration (then call
   *   `registerProgram` yourself).
   */
  static async instantiate(source, options = {}) {
    const rt = new BamlRuntime(options);
    let instance;
    if (source instanceof WebAssembly.Module) {
      instance = await WebAssembly.instantiate(source, rt.#imports());
    } else if (typeof Response !== "undefined" && source instanceof Response) {
      ({ instance } = await WebAssembly.instantiateStreaming(source, rt.#imports()));
    } else {
      ({ instance } = await WebAssembly.instantiate(source, rt.#imports()));
    }
    rt.#attach(instance);
    rt.#init();
    for (const [path, data] of Object.entries(options.files ?? {})) rt.writeFile(path, data);
    if (options.cwd !== undefined) rt.setCwd(options.cwd);
    if (options.register !== false) {
      const global = instance.exports.BAML_PROGRAM;
      const desc = options.descriptor ?? (global instanceof WebAssembly.Global ? global.value : 0);
      rt.registerProgram(desc);
    }
    return rt;
  }

  #opts;
  #env;
  #stdout;
  #stderr;
  #fetch;
  #WebSocket;
  #wsHeaders;
  #sockets = new Map(); // open WebSockets: handle -> socket record (#wsOpen)
  #nextSocket = 1;
  #exports = null;
  #memory = null;
  #scratch = 0; // 16 bytes: result buffer pair at +0, deadline at +8
  #ops = new Map(); // live host operations: op -> { kind, abort?, timer? }
  #calls = new Map(); // handle -> { resolve, reject, raw }
  #tickQueued = false;
  #tickRunning = false;
  #deadlineTimer = null;
  #closed = false;
  #budgetNs;
  /** Counts of host imports called, for tests and diagnostics. */
  stats = { now_ns: 0, wall_time_ns: 0, random_fill: 0, write: 0, env_get: 0, http_start: 0, http_abort: 0, timer_start: 0, timer_cancel: 0, ws_open: 0, ws_cancel: 0, ws_recv: 0, ws_send: 0, ws_close: 0, ws_release: 0, completions: 0, ticks: 0 };

  constructor(options) {
    this.#opts = options;
    const env = { ...(options.env ?? {}) };
    if (env.TZ === undefined) {
      try {
        env.TZ = Intl.DateTimeFormat().resolvedOptions().timeZone;
      } catch {
        // No Intl time zone data: leave TZ unset.
      }
    }
    this.#env = env;
    this.#stdout = options.stdout ?? defaultSink(1);
    this.#stderr = options.stderr ?? defaultSink(2);
    this.#fetch = options.fetch ?? globalThis.fetch?.bind(globalThis);
    this.#WebSocket = options.WebSocket ?? globalThis.WebSocket;
    this.#wsHeaders = isNode || options.WebSocket !== undefined;
    this.#budgetNs = BigInt(Math.round((options.tickBudgetMs ?? 50) * 1e6));
  }

  /** The instance's exports. */
  get exports() {
    return this.#exports;
  }

  // ── Memory helpers ─────────────────────────────────────────────────────

  #u8() {
    return new Uint8Array(this.#memory.buffer);
  }

  #view() {
    return new DataView(this.#memory.buffer);
  }

  /** Copies `bytes` into a new runtime buffer; returns [ptr, len]. */
  #put(bytes) {
    if (typeof bytes === "string") bytes = encoder.encode(bytes);
    const len = bytes.length;
    if (len === 0) return [0, 0];
    const ptr = this.#exports.baml_wasm_alloc(len);
    this.#u8().set(bytes, ptr);
    return [ptr, len];
  }

  #free(ptr, len) {
    if (len > 0) this.#exports.baml_wasm_free(ptr, len);
  }

  /** Reads and frees the result buffer whose pointer and length are at the scratch slot. */
  #takeResult() {
    const v = this.#view();
    const ptr = v.getUint32(this.#scratch, true);
    const len = v.getUint32(this.#scratch + 4, true);
    const bytes = this.#u8().slice(ptr, ptr + len);
    this.#free(ptr, len);
    return bytes;
  }

  #lastError(fallback) {
    const rc = this.#exports.baml_wasm_last_error(this.#scratch);
    return rc === 0 ? decoder.decode(this.#takeResult()) : fallback;
  }

  // ── Imports ────────────────────────────────────────────────────────────

  #imports() {
    const self = this;
    const host = {
      now_ns() {
        self.stats.now_ns++;
        return nowNs();
      },
      wall_time_ns() {
        self.stats.wall_time_ns++;
        return BigInt(Date.now()) * 1000000n;
      },
      random_fill(ptr, len) {
        self.stats.random_fill++;
        // `getRandomValues` fills at most 65,536 bytes per call.
        for (let off = 0; off < len; off += 65536) {
          const n = Math.min(65536, len - off);
          crypto.getRandomValues(new Uint8Array(self.#memory.buffer, ptr + off, n));
        }
      },
      write(fd, ptr, len) {
        self.stats.write++;
        const bytes = self.#u8().slice(ptr, ptr + len);
        (fd === 2 ? self.#stderr : self.#stdout)(bytes);
      },
      env_get(kptr, klen, optr, ocap) {
        self.stats.env_get++;
        const key = keyDecoder.decode(self.#u8().subarray(kptr, kptr + klen));
        const value = Object.prototype.hasOwnProperty.call(self.#env, key) ? self.#env[key] : undefined;
        if (value === undefined || value === null) return -1;
        const bytes = typeof value === "string" ? encoder.encode(value) : value;
        self.#u8().set(bytes.subarray(0, Math.min(bytes.length, ocap)), optr);
        return bytes.length;
      },
      http_start(op, ptr, len) {
        self.stats.http_start++;
        const req = self.#u8().slice(ptr, ptr + len);
        self.#httpStart(op, req);
      },
      http_abort(op) {
        self.stats.http_abort++;
        const entry = self.#ops.get(op);
        self.#ops.delete(op);
        entry?.abort?.();
        // The request's timeouts would otherwise keep the event loop alive.
        for (const cancel of entry?.timers ?? []) cancel();
      },
      timer_start(op, delayMs) {
        self.stats.timer_start++;
        const entry = { kind: "timer" };
        entry.abort = longTimeout(delayMs, () => {
          if (self.#ops.get(op) === entry) {
            self.#ops.delete(op);
            self.complete(op, Status.End);
          }
        });
        self.#ops.set(op, entry);
      },
      timer_cancel(op) {
        self.stats.timer_cancel++;
        const entry = self.#ops.get(op);
        self.#ops.delete(op);
        entry?.abort?.();
      },
      // WebSockets (`baml.ws`); see #wsOpen.
      ws_open(op, ptr, len) {
        self.stats.ws_open++;
        if (typeof self.#WebSocket !== "function") return -1;
        self.#wsOpen(op, self.#u8().slice(ptr, ptr + len));
        return 0;
      },
      ws_cancel(op) {
        self.stats.ws_cancel++;
        const entry = self.#ops.get(op);
        self.#ops.delete(op);
        entry?.abort?.();
      },
      ws_recv(op, socket) {
        self.stats.ws_recv++;
        const sock = self.#sockets.get(socket);
        if (sock === undefined) {
          queueMicrotask(() => self.complete(op, Status.Error, "unknown WebSocket handle"));
          return;
        }
        const entry = { kind: "ws_recv", abort: () => sock.recv === op && (sock.recv = null) };
        self.#ops.set(op, entry);
        sock.recv = op;
        // Never complete from inside an import: the runtime is not re-entrant.
        if (sock.queue.length > 0) queueMicrotask(() => self.#wsDeliver(sock));
      },
      ws_send(socket, kind, ptr, len) {
        self.stats.ws_send++;
        const sock = self.#sockets.get(socket);
        if (sock === undefined || sock.ws.readyState !== 1) return 1;
        const bytes = self.#u8().slice(ptr, ptr + len);
        try {
          sock.ws.send(kind === 1 ? decoder.decode(bytes) : bytes);
        } catch {
          return 1;
        }
        return 0;
      },
      ws_close(socket, code, ptr, len) {
        self.stats.ws_close++;
        const sock = self.#sockets.get(socket);
        if (sock === undefined) return;
        const reason = decoder.decode(self.#u8().subarray(ptr, ptr + len));
        // The WebSocket API sends only 1000 and 3000-4999; the other codes
        // the runtime accepts (1001-1003, 1007-1013) are sent as 1000.
        const sendable = code === 1000 || (code >= 3000 && code <= 4999);
        try {
          sock.ws.close(sendable ? code : 1000, reason);
        } catch {
          sock.ws.close();
        }
      },
      ws_release(socket) {
        self.stats.ws_release++;
        const sock = self.#sockets.get(socket);
        if (sock === undefined) return;
        self.#sockets.delete(socket);
        self.#wsDispose(sock);
      },
      // Grows the shared function table by `delta` slots. Returns the old
      // size, or -1 if the table cannot grow.
      table_grow(delta) {
        try {
          return self.#exports.__indirect_function_table.grow(delta >>> 0);
        } catch {
          return -1;
        }
      },
      // Runtime compilation: instantiates a program module against this
      // instance's exports and completes `op` with the 4-byte little-endian
      // address held in the module's `BAML_PROGRAM` global, or with an error.
      instantiate(op, ptr, len) {
        const bytes = new Uint8Array(self.#exports.memory.buffer, ptr >>> 0, len >>> 0).slice();
        (async () => {
          const module = await WebAssembly.compile(bytes);
          const imports = {};
          for (const imp of WebAssembly.Module.imports(module)) {
            const value = self.#exports[imp.name];
            if (value === undefined) throw new Error(`runtime module does not export \`${imp.name}\``);
            (imports[imp.module] ??= {})[imp.name] = value;
          }
          const instance = await WebAssembly.instantiate(module, imports);
          const descriptor = instance.exports.BAML_PROGRAM?.value;
          if (typeof descriptor !== "number") throw new Error("module does not export BAML_PROGRAM");
          const out = new Uint8Array(4);
          new DataView(out.buffer).setUint32(0, descriptor >>> 0, true);
          return out;
        })().then(
          (out) => self.complete(op, Status.End, out),
          (e) => self.complete(op, Status.Error, `instantiate failed: ${e?.message ?? e}`),
        );
      },
    };
    return { baml_host: host };
  }

  #attach(instance) {
    this.#exports = instance.exports;
    this.#memory = instance.exports.memory;
    this.#scratch = this.#exports.baml_wasm_alloc(16);
  }

  #init() {
    const o = this.#opts;
    const cfg = {};
    if (o.maxHeapBytes !== undefined) cfg.max_heap_bytes = o.maxHeapBytes;
    if (o.initialHeapBytes !== undefined) cfg.initial_heap_size = o.initialHeapBytes;
    if (o.taskStackSize !== undefined) cfg.task_stack_size = o.taskStackSize;
    if (o.timeSliceMs !== undefined) cfg.time_slice_ns = Math.round(o.timeSliceMs * 1e6);
    if (o.fuel !== undefined) cfg.fuel = o.fuel;
    if (o.gcStress) cfg.gc_stress = true;
    if (o.args !== undefined) cfg.args = o.args.map(String);
    const [ptr, len] = this.#put(JSON.stringify(cfg));
    const rc = this.#exports.baml_wasm_init(ptr, len);
    this.#free(ptr, len);
    if (rc !== 0) throw new Error(`baml_wasm_init failed: ${this.#lastError(`code ${rc}`)}`);
  }

  /** Registers the program whose descriptor is at `descriptor` (0 creates the runtime with no program). */
  registerProgram(descriptor) {
    const rc = this.#exports.baml_wasm_register_program(descriptor >>> 0);
    if (rc !== 0) throw new Error(`baml_wasm_register_program failed: ${this.#lastError(`code ${rc}`)}`);
    this.#kick();
  }

  // ── Completions ────────────────────────────────────────────────────────

  /**
   * Delivers one completion message for host operation `op` and schedules
   * the driver. Late or unknown completions are ignored by the runtime.
   */
  complete(op, status, data) {
    if (this.#closed) return;
    this.stats.completions++;
    const [ptr, len] = data === undefined ? [0, 0] : this.#put(data);
    this.#exports.baml_wasm_complete(op >>> 0, ptr, len, status);
    this.#kick();
  }

  async #httpStart(op, req) {
    const view = new DataView(req.buffer, req.byteOffset, req.byteLength);
    let spec;
    let body;
    try {
      const n = view.getUint32(0, true);
      spec = JSON.parse(decoder.decode(req.subarray(4, 4 + n)));
      body = req.subarray(4 + n);
    } catch (e) {
      queueMicrotask(() => this.complete(op, Status.Error, `invalid HTTP request encoding: ${e.message}`));
      return;
    }
    const controller = new AbortController();
    const entry = { kind: "http", abort: () => controller.abort(), timers: [] };
    this.#ops.set(op, entry);
    const live = () => this.#ops.get(op) === entry;
    let timedOut = null;
    const finish = (status, data) => {
      if (!live()) return;
      this.#ops.delete(op);
      for (const cancel of entry.timers) cancel();
      this.complete(op, status, data);
    };
    const limit = (ms, which) => {
      if (ms === null || ms === undefined) return null;
      const cancel = longTimeout(ms, () => {
        timedOut = which;
        controller.abort();
        finish(Status.Timeout, which);
      });
      entry.timers.push(cancel);
      return cancel;
    };
    limit(spec.timeout_ms, "timeout");
    const connectTimer = limit(spec.connect_timeout_ms, "connect_timeout");
    if (!this.#fetch) {
      queueMicrotask(() => finish(Status.Error, "fetch is not available in this host"));
      return;
    }
    let resp;
    try {
      const init = {
        method: spec.method,
        headers: spec.headers ?? [],
        signal: controller.signal,
        redirect: "follow",
      };
      if (body.length > 0 && spec.method !== "GET" && spec.method !== "HEAD") init.body = body;
      resp = await this.#fetch(spec.url, init);
    } catch (e) {
      if (timedOut === null) finish(Status.Error, e?.message ?? String(e));
      return;
    }
    if (connectTimer !== null) connectTimer();
    if (!live()) return;
    const head = {
      status: resp.status,
      url: resp.url ?? "",
      headers: [...resp.headers],
    };
    this.complete(op, Status.Data, JSON.stringify(head));
    try {
      if (resp.body) {
        const reader = resp.body.getReader();
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          if (!live()) {
            reader.cancel().catch(() => {});
            return;
          }
          if (value.length > 0) this.complete(op, Status.Data, value);
        }
      }
      finish(Status.End);
    } catch (e) {
      if (timedOut === null) finish(Status.Error, e?.message ?? String(e));
    }
  }

  // ── WebSockets ─────────────────────────────────────────────────────────

  /**
   * `ws_open`: `req` is `{"url", "headers": [[name, value], ...],
   * "timeout_ms"}`. Completes `op` with `End` and the socket handle (`u32`
   * LE), `Error`, or `Timeout`. Events that arrive before the program asks
   * for them are queued on the socket record until `ws_recv`.
   */
  #wsOpen(op, req) {
    let spec;
    try {
      spec = JSON.parse(decoder.decode(req));
    } catch (e) {
      queueMicrotask(() => this.complete(op, Status.Error, `invalid WebSocket open request: ${e.message}`));
      return;
    }
    const headers = spec.headers ?? [];
    const entry = { kind: "ws_open", abort: null, timers: [] };
    this.#ops.set(op, entry);
    const live = () => this.#ops.get(op) === entry;
    const finish = (status, data) => {
      if (!live()) return;
      this.#ops.delete(op);
      for (const cancel of entry.timers) cancel();
      this.complete(op, status, data);
    };
    if (headers.length > 0 && !this.#wsHeaders) {
      queueMicrotask(() => finish(Status.Error, "this host's WebSocket cannot send request headers"));
      return;
    }
    let ws;
    try {
      ws = headers.length > 0 ? new this.#WebSocket(spec.url, { headers }) : new this.#WebSocket(spec.url);
      ws.binaryType = "arraybuffer";
    } catch (e) {
      queueMicrotask(() => finish(Status.Error, e?.message ?? String(e)));
      return;
    }
    // queue: encoded events not yet delivered; recv: the waiting `ws_recv`
    // op or null; tail: a promise while a `Blob` message is being read, so
    // later events keep their order.
    const sock = { ws, queue: [], recv: null, ended: false, released: false, tail: null };
    const abandon = () => {
      sock.released = true;
      for (const cancel of entry.timers) cancel();
      try {
        ws.close();
      } catch {
        // Already closing.
      }
    };
    entry.abort = abandon;
    if (spec.timeout_ms !== null && spec.timeout_ms !== undefined) {
      entry.timers.push(
        longTimeout(spec.timeout_ms, () => {
          if (!live()) return;
          // Finish first: closing a connecting socket fires `error` at once.
          finish(Status.Timeout, "timeout");
          abandon();
        }),
      );
    }
    let error = null;
    ws.addEventListener("open", () => {
      if (!live()) return abandon();
      let id = this.#nextSocket;
      while (id === 0 || this.#sockets.has(id)) id = (id + 1) >>> 0;
      this.#nextSocket = (id + 1) >>> 0;
      this.#sockets.set(id, sock);
      const out = new Uint8Array(4);
      new DataView(out.buffer).setUint32(0, id, true);
      finish(Status.End, out);
    });
    ws.addEventListener("error", (ev) => {
      error = ev?.message || ev?.error?.message || null;
      if (live()) {
        finish(Status.Error, error ?? "the connection failed");
        abandon();
      }
    });
    ws.addEventListener("message", (ev) => this.#wsPush(sock, ev.data));
    ws.addEventListener("close", (ev) => {
      if (live()) {
        finish(Status.Error, error ?? `the connection closed before it opened (code ${ev.code})`);
        return;
      }
      const reason = encoder.encode(ev.reason ?? "");
      const item = new Uint8Array(4 + reason.length);
      item[0] = 3;
      new DataView(item.buffer).setUint16(1, ev.code ?? 1006, true);
      item[3] = ev.wasClean ? 1 : 0;
      item.set(reason, 4);
      this.#wsPush(sock, item, true);
    });
  }

  /** Queues a message (`data` from a `message` event) or the encoded close event. */
  #wsPush(sock, data, final = false) {
    if (sock.released || sock.ended) return;
    if (final) sock.ended = true;
    const tagged = (tag, bytes) => {
      const item = new Uint8Array(1 + bytes.length);
      item[0] = tag;
      item.set(bytes, 1);
      return item;
    };
    const encode = (d) => {
      if (final) return d;
      if (typeof d === "string") return tagged(1, encoder.encode(d));
      if (d instanceof ArrayBuffer) return tagged(2, new Uint8Array(d));
      if (ArrayBuffer.isView(d)) return tagged(2, new Uint8Array(d.buffer, d.byteOffset, d.byteLength));
      return tagged(1, encoder.encode(String(d)));
    };
    const enqueue = (item) => {
      if (sock.released) return;
      sock.queue.push(item);
      this.#wsDeliver(sock);
    };
    const isBlob = !final && typeof Blob !== "undefined" && data instanceof Blob;
    if (!isBlob && sock.tail === null) {
      enqueue(encode(data));
      return;
    }
    // A constructor that ignores `binaryType` hands out `Blob`s, which are
    // read asynchronously.
    const p = (sock.tail ?? Promise.resolve())
      .then(async () => enqueue(encode(isBlob ? await data.arrayBuffer() : data)))
      .catch(() => {
        // Unreadable message: end the connection as if it dropped (1006).
        if (sock.ended && sock.queue.at(-1)?.[0] === 3) return;
        sock.ended = true;
        enqueue(tagged(3, [0xee, 0x03, 0]));
      });
    sock.tail = p;
    p.finally(() => sock.tail === p && (sock.tail = null));
  }

  /** Completes the waiting `ws_recv`, if any, with the oldest queued event. */
  #wsDeliver(sock) {
    if (sock.recv === null || sock.queue.length === 0) return;
    const op = sock.recv;
    sock.recv = null;
    this.#ops.delete(op);
    // The close event stays queued: every later receive returns it.
    const last = sock.ended && sock.queue.length === 1;
    this.complete(op, Status.End, last ? sock.queue[0] : sock.queue.shift());
  }

  /** Forgets a socket and closes it if it is still connecting or open. */
  #wsDispose(sock) {
    sock.released = true;
    sock.queue = [];
    if (sock.recv !== null) this.#ops.delete(sock.recv);
    sock.recv = null;
    if (sock.ws.readyState <= 1) {
      try {
        sock.ws.close();
      } catch {
        // Already closing.
      }
    }
  }

  // ── Driver ─────────────────────────────────────────────────────────────

  /** Schedules a driver run in a microtask (coalesced). */
  #kick() {
    if (this.#tickQueued || this.#closed) return;
    this.#tickQueued = true;
    queueMicrotask(() => {
      this.#tickQueued = false;
      this.#tick();
    });
  }

  #tick() {
    if (this.#closed || this.#tickRunning) return;
    if (this.#deadlineTimer !== null) {
      this.#deadlineTimer();
      this.#deadlineTimer = null;
    }
    this.#tickRunning = true;
    let rc;
    try {
      this.stats.ticks++;
      rc = this.#exports.baml_wasm_tick(this.#budgetNs, this.#scratch + 8);
    } catch (e) {
      this.#tickRunning = false;
      this.#failAll(e);
      return;
    }
    this.#tickRunning = false;
    this.#pollCalls();
    if (rc === 1) {
      // Yielded with tasks still ready: let the event loop run first.
      nextMacrotask(() => this.#tick());
      return;
    }
    const deadline = this.#view().getBigInt64(this.#scratch + 8, true);
    if (deadline >= 0n) {
      const delayMs = Math.max(0, Number(deadline - nowNs()) / 1e6);
      this.#deadlineTimer = longTimeout(delayMs, () => {
        this.#deadlineTimer = null;
        this.#tick();
      });
    }
  }

  /** Rejects every pending call after the module trapped. */
  #failAll(err) {
    this.#closed = true;
    let reason = err?.message ?? err;
    // A Rust panic aborts with a bare `unreachable`; the runtime keeps its
    // message (for example an exhausted heap) in a static buffer.
    let panic = null;
    try {
      if (this.#exports.baml_wasm_panic_message?.(this.#scratch) === 0) {
        const v = this.#view();
        const ptr = v.getUint32(this.#scratch, true);
        const len = v.getUint32(this.#scratch + 4, true);
        panic = decoder.decode(new Uint8Array(this.#memory.buffer, ptr, len));
        reason = `${reason} (${panic})`;
      }
    } catch {
      // Keep the engine's message.
    }
    // An exhausted heap is the program's doing, not a runtime bug: report it
    // as such, with a `code` the embedder can test.
    const oom = panic?.match(/out of memory: [^\n]*/)?.[0];
    const e = oom
      ? Object.assign(
          new Error(`${oom}. Raise it with the \`maxHeapBytes\` option.`, { cause: err }),
          { code: "BAML_OUT_OF_MEMORY" },
        )
      : new Error(`the wasm runtime trapped: ${reason}`, { cause: err });
    for (const [, c] of this.#calls) c.reject(e);
    this.#calls.clear();
    this.close();
  }

  #pollCalls() {
    for (const [handle, c] of [...this.#calls]) {
      const rc = this.#exports.baml_wasm_poll(handle, this.#scratch);
      if (rc === 0) continue;
      this.#calls.delete(handle);
      if (rc !== 1) {
        c.reject(new Error(`baml_wasm_poll failed with code ${rc}`));
        continue;
      }
      c.resolve(JSON.parse(decoder.decode(this.#takeResult())));
    }
  }

  // ── Calls ──────────────────────────────────────────────────────────────

  /**
   * Starts exported function `name` and resolves with its raw outcome:
   * `{status: "returned", json, display}` or `{status: "failed", kind,
   * message, context, exit_code}`. `args` is an object keyed by parameter
   * name or an array; with `{ cli: true }` it is an array of command-line
   * strings (`["--n", "3"]`), parsed as a packed executable would. With
   * `{ packed: true }` the program's packed entry point is called: `args`
   * is the command line after the program name (subcommand first, for a
   * program with subcommands) and `name` is the program name used in
   * messages. A JSON string is passed through unchanged.
   */
  callRaw(name, args = {}, { cli = false, packed = false } = {}) {
    if (this.#closed) return Promise.reject(new Error("the runtime is closed"));
    const [np, nl] = this.#put(name);
    const [ap, al] = this.#put(typeof args === "string" ? args : JSON.stringify(args));
    const handle = this.#exports.baml_wasm_call(np, nl, ap, al, packed ? 2 : cli ? 1 : 0);
    this.#free(np, nl);
    this.#free(ap, al);
    if (handle === 0) return Promise.reject(new Error(this.#lastError("baml_wasm_call failed")));
    const p = new Promise((resolve, reject) => this.#calls.set(handle, { resolve, reject }));
    this.#kick();
    return p;
  }

  /** Calls exported function `name`; resolves with the parsed result or throws a `BamlError`. */
  async call(name, args = {}, options = {}) {
    const outcome = await this.callRaw(name, args, options);
    if (outcome.status === "returned") return JSON.parse(outcome.json);
    throw new BamlError(outcome);
  }

  /** Stops the driver, cancels host timers, aborts HTTP requests, and closes WebSockets. Pending calls never settle. */
  close() {
    this.#closed = true;
    for (const sock of this.#sockets.values()) this.#wsDispose(sock);
    this.#sockets.clear();
    if (this.#deadlineTimer !== null) this.#deadlineTimer();
    this.#deadlineTimer = null;
    for (const [, entry] of this.#ops) {
      entry.abort?.();
      for (const cancel of entry.timers ?? []) cancel();
    }
    this.#ops.clear();
    this.#stdout.flushDefault?.();
    this.#stderr.flushDefault?.();
  }

  // ── Virtual file system ────────────────────────────────────────────────

  #withPath(op, path, fn) {
    const [pp, pl] = this.#put(path);
    try {
      const rc = fn(pp, pl);
      if (rc < 0) throw new VfsError(op, path, rc);
      return rc;
    } finally {
      this.#free(pp, pl);
    }
  }

  /** Creates or replaces a file (string or bytes), creating parent directories. */
  writeFile(path, data) {
    const [dp, dl] = this.#put(data);
    try {
      this.#withPath("writeFile", path, (pp, pl) => this.#exports.baml_wasm_vfs_write_file(pp, pl, dp, dl));
    } finally {
      this.#free(dp, dl);
    }
  }

  /** Reads a file as bytes. */
  readFile(path) {
    this.#withPath("readFile", path, (pp, pl) => this.#exports.baml_wasm_vfs_read_file(pp, pl, this.#scratch));
    return this.#takeResult();
  }

  /** Reads a file as UTF-8 text. */
  readText(path) {
    return decoder.decode(this.readFile(path));
  }

  /** `{ type: "file" | "dir", mode, size, mtimeNs }`. */
  stat(path) {
    const out = this.#exports.baml_wasm_alloc(24);
    try {
      this.#withPath("stat", path, (pp, pl) => this.#exports.baml_wasm_vfs_stat(pp, pl, out));
      const v = this.#view();
      return {
        type: v.getUint32(out, true) === 2 ? "dir" : "file",
        mode: v.getUint32(out + 4, true),
        size: Number(v.getBigUint64(out + 8, true)),
        mtimeNs: v.getBigInt64(out + 16, true),
      };
    } finally {
      this.#exports.baml_wasm_free(out, 24);
    }
  }

  /** Lists a directory: `[{ name, type: "file" | "dir" }]`, sorted by name. */
  readDir(path) {
    this.#withPath("readDir", path, (pp, pl) => this.#exports.baml_wasm_vfs_list_dir(pp, pl, this.#scratch));
    const buf = this.#takeResult();
    const v = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    const count = v.getUint32(0, true);
    const out = [];
    let off = 4;
    for (let i = 0; i < count; i++) {
      const type = v.getUint8(off) === 2 ? "dir" : "file";
      const n = v.getUint32(off + 1, true);
      out.push({ name: decoder.decode(buf.subarray(off + 5, off + 5 + n)), type });
      off += 5 + n;
    }
    return out;
  }

  /** Creates a directory and its parents. */
  mkdir(path) {
    this.#withPath("mkdir", path, (pp, pl) => this.#exports.baml_wasm_vfs_mkdir(pp, pl));
  }

  /** Removes a file or empty directory, or with `{ recursive: true }` a tree. */
  remove(path, { recursive = false } = {}) {
    this.#withPath("remove", path, (pp, pl) => this.#exports.baml_wasm_vfs_remove(pp, pl, recursive ? 1 : 0));
  }

  /** Removes everything except an empty `/tmp` and resets the working directory. */
  clearFiles() {
    this.#exports.baml_wasm_vfs_clear();
  }

  /** Sets the VFS working directory. */
  setCwd(path) {
    this.#withPath("setCwd", path, (pp, pl) => this.#exports.baml_wasm_vfs_set_cwd(pp, pl));
  }

  /** Takes the log of program writes: `[{ kind, path, to? }]`. */
  drainChanges() {
    const rc = this.#exports.baml_wasm_vfs_drain_changes(this.#scratch);
    if (rc < 0) throw new VfsError("drainChanges", "", rc);
    const buf = this.#takeResult();
    const v = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    const count = v.getUint32(0, true);
    const out = [];
    let off = 4;
    const str = () => {
      const n = v.getUint32(off, true);
      const s = decoder.decode(buf.subarray(off + 4, off + 4 + n));
      off += 4 + n;
      return s;
    };
    for (let i = 0; i < count; i++) {
      const kindCode = v.getUint8(off);
      off += 1;
      const change = { kind: CHANGE_KINDS[kindCode] ?? `unknown(${kindCode})`, path: str() };
      if (kindCode === 4) change.to = str();
      out.push(change);
    }
    return out;
  }
}

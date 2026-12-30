// Pure browser/bundler-safe ESM host loader for BAML WebAssembly modules.
//
// Zero `node:*` imports and zero top-level `await`: works unchanged in
// browsers, Vite, Webpack, Rollup, esbuild, Deno, Bun, and Node 22+.
//
//   import { BamlRuntime, createMemoryFs } from "./loader.mjs";
//   const rt = await BamlRuntime.instantiate(bytes, { env: { KEY: "v" } });
//   const result = await rt.call("my_function", { arg: 1 });

const encoder = new TextEncoder();
// `ignoreBOM` keeps a leading U+FEFF, which is part of the text.
const decoder = new TextDecoder("utf-8", { ignoreBOM: true });

const MAX_SAFE_BIGINT = BigInt(Number.MAX_SAFE_INTEGER);
const MIN_SAFE_BIGINT = BigInt(Number.MIN_SAFE_INTEGER);

function isWasmModule(val) {
  if (!val || typeof val !== "object") return false;
  try {
    WebAssembly.Module.exports(val);
    return true;
  } catch {
    return false;
  }
}

/**
 * Serializes JS call arguments to JSON following ECMA-262 `SerializeJSONProperty`
 * (`toJSON(key)` invoked at most once per property/element with its string key,
 * `undefined`/function/symbol omission in objects and `null` in arrays), while
 * emitting JS `bigint` values as exact unquoted JSON integer tokens (matching
 * the Wasm lean JSON decoder) and leaving ordinary strings quoted.
 */
function stringifyJsonWithBigInts(rawValue, key = "", seen = new Set()) {
  let value = rawValue;
  if (value !== null && (typeof value === "object" || typeof value === "bigint")) {
    const toJSON = value.toJSON;
    if (typeof toJSON === "function") {
      value = toJSON.call(value, key);
    }
  }
  if (typeof value === "bigint") return value.toString();
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  if (value instanceof BigInt) return value.valueOf().toString();
  if (value instanceof Number || value instanceof String || value instanceof Boolean) {
    return JSON.stringify(value);
  }
  if (seen.has(value)) throw new TypeError("Converting circular structure to JSON");
  seen.add(value);
  try {
    if (Array.isArray(value)) {
      const len = value.length;
      const parts = new Array(len);
      for (let i = 0; i < len; i++) {
        const serialized = stringifyJsonWithBigInts(value[i], String(i), seen);
        parts[i] = serialized === undefined ? "null" : serialized;
      }
      return `[${parts.join(",")}]`;
    }
    const parts = [];
    for (const k of Object.keys(value)) {
      const serialized = stringifyJsonWithBigInts(value[k], k, seen);
      if (serialized !== undefined) {
        parts.push(`${JSON.stringify(k)}:${serialized}`);
      }
    }
    return `{${parts.join(",")}}`;
  } finally {
    seen.delete(value);
  }
}

/**
 * Parses a JSON result string while preserving integer tokens outside
 * `±Number.MAX_SAFE_INTEGER` as exact decimal strings instead of rounding them
 * to IEEE-754 doubles.
 */
function parseJsonPreservingBigInts(src) {
  if (!/\d{16}/.test(src)) return JSON.parse(src);
  let out = "";
  let i = 0;
  const n = src.length;
  while (i < n) {
    const ch = src.charCodeAt(i);
    if (ch === 34) {
      // Quoted string: copy verbatim (handling escapes).
      const start = i++;
      while (i < n) {
        const c = src.charCodeAt(i++);
        if (c === 92) {
          if (i < n) i++;
        } else if (c === 34) {
          break;
        }
      }
      out += src.slice(start, i);
      continue;
    }
    if (ch === 45 || (ch >= 48 && ch <= 57)) {
      const start = i;
      if (ch === 45) i++;
      const digitsStart = i;
      while (i < n && src.charCodeAt(i) >= 48 && src.charCodeAt(i) <= 57) i++;
      const digitsLen = i - digitsStart;
      let isFloat = false;
      if (i < n && src.charCodeAt(i) === 46) {
        isFloat = true;
        i++;
        while (i < n && src.charCodeAt(i) >= 48 && src.charCodeAt(i) <= 57) i++;
      }
      if (i < n && (src.charCodeAt(i) === 101 || src.charCodeAt(i) === 69)) {
        isFloat = true;
        i++;
        if (i < n && (src.charCodeAt(i) === 43 || src.charCodeAt(i) === 45)) i++;
        while (i < n && src.charCodeAt(i) >= 48 && src.charCodeAt(i) <= 57) i++;
      }
      const tok = src.slice(start, i);
      if (!isFloat && digitsLen >= 16) {
        try {
          const bi = BigInt(tok);
          if (bi > MAX_SAFE_BIGINT || bi < MIN_SAFE_BIGINT) {
            out += `"${tok}"`;
            continue;
          }
        } catch {
          // Let `JSON.parse` surface any malformed number syntax.
        }
      }
      out += tok;
      continue;
    }
    out += src[i++];
  }
  return JSON.parse(out);
}

/** Completion status codes (`baml_wasm_complete`). */
export const Status = Object.freeze({ Data: 0, End: 1, Error: 2, Timeout: 3 });

/** Thin host-delegated filesystem opcodes matching `baml_native_rt::host::fs_proto`. */
export const FsOp = Object.freeze({
  READ_FILE: 1,
  WRITE_FILE: 2,
  STAT: 3,
  READ_DIR: 4,
  MKDIR: 5,
  REMOVE: 6,
  RENAME: 7,
  CANONICALIZE: 10,
  CWD: 11,
  MAKE_TEMP_DIR: 12,
  OPEN: 13,
  FILE_READ: 14,
  FILE_WRITE: 15,
  FILE_SEEK: 16,
  CHMOD: 18,
  SYMLINK: 19,
  LOCK: 21,
  FILE_CLOSE: 22,
  FILE_SET_ATTRIBUTES: 23,
});

export const FsErr = Object.freeze({
  OTHER: 0,
  NOT_FOUND: 1,
  PERMISSION_DENIED: 2,
  ALREADY_EXISTS: 3,
  IS_A_DIRECTORY: 4,
  NOT_A_DIRECTORY: 5,
  INVALID_PATH: 6,
  UNSUPPORTED: 7,
});

export const FsKind = Object.freeze({ FILE: 0, DIR: 1, SYMLINK: 2, OTHER: 3 });

/** A BAML call failed: uncaught exception/panic, Exit, usage error, or init failure. */
export class BamlError extends Error {
  constructor(outcome) {
    const text =
      outcome.kind === "exit"
        ? `program exited with code ${outcome.exit_code}`
        : outcome.message;
    super(text);
    this.name = "BamlError";
    this.kind = outcome.kind;
    this.context = outcome.context ?? null;
    this.exitCode = outcome.exit_code;
  }
}

/** Out-of-memory error raised when linear memory allocation fails. */
export class BamlOutOfMemory extends Error {
  constructor(message, options) {
    super(message, options);
    this.name = "BamlOutOfMemory";
    this.code = "BAML_OUT_OF_MEMORY";
  }
}

const isNode = typeof process !== "undefined" && process.versions?.node !== undefined;
const isCloudflareWorkers =
  typeof navigator !== "undefined" && navigator.userAgent === "Cloudflare-Workers";

/**
 * Schedules `fn` on a later macrotask so the event loop gets a turn first.
 * Initialized lazily (zero global-scope I/O at module load, required by
 * Cloudflare Workers `workerd`) and avoids cross-request `MessageChannel` reuse
 * in Workers isolates.
 */
let browserMacrotask = null;
function nextMacrotask(fn) {
  if (typeof setImmediate === "function") {
    setImmediate(fn);
    return;
  }
  if (!isCloudflareWorkers && typeof MessageChannel === "function") {
    if (browserMacrotask === null) {
      try {
        const queue = [];
        const ch = new MessageChannel();
        ch.port1.onmessage = () => queue.shift()?.();
        browserMacrotask = (cb) => {
          queue.push(cb);
          ch.port2.postMessage(0);
        };
      } catch {
        browserMacrotask = (cb) => setTimeout(cb, 0);
      }
    }
    browserMacrotask(fn);
    return;
  }
  // On Cloudflare Workers (`workerd`), a chained 0 ms timer is immediately
  // expired and can be re-dispatched back-to-back by the KJ event loop before
  // polling inbound HTTP requests. Use a 1 ms delay when yielding after a full
  // CPU tick slice so concurrent requests and I/O completions can interleave
  // (normal sub-budget requests never hit `nextMacrotask`).
  setTimeout(fn, isCloudflareWorkers ? 1 : 0);
}

function makeDefaultSink(stream) {
  if (isNode) {
    const out = stream === 1 ? process.stdout : process.stderr;
    return { write: (bytes) => out.write(bytes), flush() {} };
  }
  let pending = "";
  const log = stream === 1 ? console.log : console.error;
  const dec = new TextDecoder();
  return {
    write(bytes) {
      pending += dec.decode(bytes, { stream: true });
      let nl;
      while ((nl = pending.indexOf("\n")) >= 0) {
        log(pending.slice(0, nl));
        pending = pending.slice(nl + 1);
      }
    },
    flush() {
      pending += dec.decode();
      if (pending.length > 0) {
        log(pending);
        pending = "";
      }
    },
  };
}

/** `baml_native_rt::host::HostFact`. */
const HostFact = Object.freeze({ TIMEZONE: 1, PID: 2, STDERR_IS_TERMINAL: 3 });

/** Longest delay `setTimeout` reliably honours (2^31 - 1 ms ~ 24.8 days). */
const MAX_TIMEOUT_MS = 2 ** 31 - 1;

/**
 * Calls `fn` after `delayMs` milliseconds, re-arming in steps for delays > 24.8 days.
 * Guards `Infinity` (never fires) and `NaN`/negative (clamps to 0).
 */
function longTimeout(delayMs, fn) {
  if (delayMs === Infinity) return () => {};
  let remaining = Number.isFinite(delayMs) ? Math.max(0, delayMs) : 0;
  let handle = null;
  let cancelled = false;
  const arm = () => {
    if (cancelled) return;
    const step = Math.min(remaining, MAX_TIMEOUT_MS);
    remaining -= step;
    handle = setTimeout(remaining > 0 ? arm : fn, step);
  };
  arm();
  return () => {
    cancelled = true;
    if (handle !== null) clearTimeout(handle);
  };
}

function nowNs() {
  const ms =
    typeof performance !== "undefined" && typeof performance.now === "function"
      ? performance.now()
      : Date.now();
  return BigInt(Math.round(ms * 1e6));
}

/**
 * Wall-clock nanoseconds since the Unix epoch. `Date.now()` decides the
 * millisecond, so clock changes and fake timers are followed; `performance.now()`
 * adds the finer digits. `wallOffsetMs` is what turns the latter into the former.
 */
let wallOffsetMs = globalThis.performance?.timeOrigin ?? 0;
function wallTimeNs() {
  const ms = Date.now();
  const perf = globalThis.performance?.now?.() ?? 0;
  let fraction = wallOffsetMs + perf - ms;
  if (!(fraction >= 0 && fraction < 1)) {
    fraction = fraction >= 1 ? 0.999999 : 0;
    wallOffsetMs = ms + fraction - perf;
  }
  return BigInt(ms) * 1000000n + BigInt(Math.floor(fraction * 1e6));
}

/** Encodes a structured filesystem error (`[code, ...utf8_message]`). */
export function encodeFsError(code, message) {
  const msg = encoder.encode(String(message ?? ""));
  const out = new Uint8Array(1 + msg.length);
  out[0] = code & 0xff;
  out.set(msg, 1);
  return out;
}

/** Binary reader/writer helpers shared with `fs_proto` providers. */
export const fsCodec = Object.freeze({
  readStr(buf, off) {
    const v = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    const len = v.getUint32(off, true);
    const str = decoder.decode(buf.subarray(off + 4, off + 4 + len));
    return [str, off + 4 + len];
  },
  readBytes(buf, off) {
    const v = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    const len = v.getUint32(off, true);
    const slice = buf.subarray(off + 4, off + 4 + len);
    return [slice, off + 4 + len];
  },
  /** `mode` is left out by filesystems without permission bits. */
  encodeStat(kind, size, isExec, mtimeMs, mode) {
    const out = new Uint8Array(mode === undefined ? 19 : 23);
    const v = new DataView(out.buffer);
    out[0] = kind & 0xff;
    v.setBigUint64(1, BigInt(size), true);
    out[9] = isExec ? 1 : 0;
    if (mtimeMs !== null && mtimeMs !== undefined && Number.isFinite(mtimeMs)) {
      out[10] = 1;
      v.setBigInt64(11, BigInt(Math.trunc(mtimeMs)), true);
    } else {
      out[10] = 0;
      v.setBigInt64(11, 0n, true);
    }
    if (mode !== undefined) v.setUint32(19, mode, true);
    return out;
  },
  encodeReadDir(entries) {
    const encoded = entries.map((e) => [encoder.encode(e.name), e.kind & 0xff]);
    let total = 4;
    for (const [nb] of encoded) total += 4 + nb.length + 1;
    const out = new Uint8Array(total);
    const v = new DataView(out.buffer);
    v.setUint32(0, encoded.length, true);
    let off = 4;
    for (const [nb, kind] of encoded) {
      v.setUint32(off, nb.length, true);
      out.set(nb, off + 4);
      off += 4 + nb.length;
      out[off++] = kind;
    }
    return out;
  },
  encodeU32(n) {
    const out = new Uint8Array(4);
    new DataView(out.buffer).setUint32(0, n >>> 0, true);
    return out;
  },
  encodeU64(n) {
    const out = new Uint8Array(8);
    new DataView(out.buffer).setBigUint64(0, BigInt(n), true);
    return out;
  },
});

const fsFail = (code, message) => {
  throw { code, message };
};

/** Decodes `fs_proto` requests, calls the matching function of `host`, and encodes its reply. */
function fsProvider(host, closeHandle) {
  const call = (name, ...args) =>
    host[name]
      ? host[name](...args)
      : fsFail(FsErr.UNSUPPORTED, `this host does not support the filesystem operation '${name}'`);
  const exec = async (kind, req, signal) => {
    const v = new DataView(req.buffer, req.byteOffset, req.byteLength);
    let at = 0;
    const take = ([value, next]) => ((at = next), value);
    const str = () => take(fsCodec.readStr(req, at));
    const bytes = () => take(fsCodec.readBytes(req, at));
    const flag = () => req[at++] !== 0;
    const u32 = () => take([v.getUint32(at, true), at + 4]);
    const i64 = () => take([v.getBigInt64(at, true), at + 8]);
    switch (kind) {
      case FsOp.READ_FILE:
        return call("readFile", str());
      case FsOp.WRITE_FILE:
        await call("writeFile", str(), bytes());
        break;
      case FsOp.STAT: {
        const st = await call("stat", str(), flag());
        return fsCodec.encodeStat(st.kind, st.size, st.isExec, st.mtimeMs, st.mode);
      }
      case FsOp.READ_DIR:
        return fsCodec.encodeReadDir(await call("readDir", str()));
      case FsOp.MKDIR:
        await call("mkdir", str(), flag());
        break;
      case FsOp.REMOVE: {
        const path = str();
        await call(["unlink", "rmdir", "removeAll"][req[at]], path);
        break;
      }
      case FsOp.RENAME:
        await call("rename", str(), str());
        break;
      case FsOp.CANONICALIZE:
        return encoder.encode(await call("realpath", str()));
      case FsOp.CWD: {
        const cwd = await call("cwd");
        return typeof cwd === "string" ? encoder.encode(cwd) : new Uint8Array(cwd);
      }
      case FsOp.MAKE_TEMP_DIR:
        return encoder.encode(await call("mkdtemp", str()));
      case FsOp.CHMOD:
        await call("chmod", str(), u32());
        break;
      case FsOp.SYMLINK:
        await call("symlink", str(), str());
        break;
      case FsOp.LOCK:
        return fsCodec.encodeU32(await call("lock", str(), Number(i64()), signal));
      case FsOp.OPEN: {
        const path = str();
        const bits = u32();
        const names = ["read", "write", "create", "truncate", "append", "createNew"];
        const how = Object.fromEntries(names.map((name, i) => [name, (bits & (1 << i)) !== 0]));
        return fsCodec.encodeU32(await call("open", path, how));
      }
      case FsOp.FILE_READ:
        return call("read", u32(), u32());
      case FsOp.FILE_WRITE:
        return fsCodec.encodeU64(await call("write", u32(), bytes()));
      case FsOp.FILE_SEEK:
        return fsCodec.encodeU64(await call("seek", u32(), req[at++], i64()));
      case FsOp.FILE_SET_ATTRIBUTES: {
        const [handle, hasMode, mode, hasMtime, mtime] = [u32(), flag(), u32(), flag(), i64()];
        await call("setAttributes", handle, hasMode ? mode : null, hasMtime ? Number(mtime) : null);
        break;
      }
      case FsOp.FILE_CLOSE:
        await call("close", u32());
        break;
      default:
        fsFail(FsErr.UNSUPPORTED, `this host does not support filesystem operation ${kind}`);
    }
    return new Uint8Array(0);
  };
  return { exec, closeHandle };
}

/** Open files and locks by handle. Handles are `u32` and never 0. */
class Handles extends Map {
  #last = 0;

  add(value) {
    do {
      this.#last = this.#last >= 0xffffffff ? 1 : this.#last + 1;
    } while (this.has(this.#last));
    this.set(this.#last, value);
    return this.#last;
  }
}

/** An in-memory filesystem, for browser playgrounds and sandboxed tests. */
export function createMemoryFs(initialFiles = {}, { cwd = "/" } = {}) {
  const newDir = () => ({ children: new Map(), mode: 0o755, mtime: Date.now() });
  const newFile = () => ({ data: new Uint8Array(0), size: 0, mode: 0o644, mtime: Date.now() });
  const root = newDir();
  const handles = new Handles();
  let tmpSeq = 1;

  const split = (path) => {
    const parts = [];
    for (const name of (path.startsWith("/") ? path : `${cwd}/${path}`).split("/")) {
      if (name === "..") parts.pop();
      else if (name && name !== ".") parts.push(name);
    }
    return parts;
  };
  const walk = (parts, path, missing) =>
    parts.reduce((node, name) => {
      if (!node.children) fsFail(FsErr.NOT_A_DIRECTORY, `${path}: not a directory`);
      const child = node.children.get(name) ?? missing?.(node, name);
      return child ?? fsFail(FsErr.NOT_FOUND, `${path}: no such file or directory`);
    }, root);
  const find = (path) => walk(split(path), path);
  const findDir = (path) => {
    const node = find(path);
    return node.children ? node : fsFail(FsErr.NOT_A_DIRECTORY, `${path}: not a directory`);
  };
  const findFile = (path) => {
    const node = find(path);
    return node.children ? fsFail(FsErr.IS_A_DIRECTORY, `${path}: is a directory`) : node;
  };
  /** The folder that holds `path`, its name there, and what it is now, if anything. */
  const slot = (path) => {
    const parts = split(path);
    const name = parts.pop() ?? fsFail(FsErr.IS_A_DIRECTORY, `${path}: is the root directory`);
    const { children } = findDir(`/${parts.join("/")}`);
    return { children, name, node: children.get(name) };
  };
  const mkdirs = (path) => {
    const node = walk(split(path), path, (parent, name) => {
      const dir = newDir();
      parent.children.set(name, dir);
      return dir;
    });
    if (!node.children) fsFail(FsErr.ALREADY_EXISTS, `${path}: file exists`);
  };
  const openFile = (path) => {
    const { children, name, node } = slot(path);
    if (node) return findFile(path);
    const file = newFile();
    children.set(name, file);
    return file;
  };
  const setData = (file, data) => {
    file.data = data;
    file.size = data.length;
    file.mtime = Date.now();
  };
  const handle = (h) => handles.get(h) ?? fsFail(FsErr.OTHER, "File handle is closed");
  const remove = (path, check) => {
    const { children, name, node } = slot(path);
    check(node ?? find(path));
    children.delete(name);
  };

  const unlock = (file) => {
    const next = file.lock.shift();
    if (next) next();
    else delete file.lock;
  };
  const closeHandle = (h) => {
    const rec = handles.get(h >>> 0);
    handles.delete(h >>> 0);
    if (rec?.locked) unlock(rec.file);
  };

  mkdirs("/tmp");
  mkdirs(cwd);
  for (const [path, data] of Object.entries(initialFiles)) {
    mkdirs(`${path}/..`);
    setData(openFile(path), typeof data === "string" ? encoder.encode(data) : new Uint8Array(data));
  }

  return fsProvider(
    {
      cwd: () => cwd,
      readFile(path) {
        const file = findFile(path);
        return file.data.slice(0, file.size);
      },
      writeFile: (path, data) => setData(openFile(path), data.slice()),
      stat(path) {
        const { children, size = 0, mode, mtime } = find(path);
        const kind = children ? FsKind.DIR : FsKind.FILE;
        return { kind, size, isExec: (mode & 0o111) !== 0, mtimeMs: mtime, mode };
      },
      readDir: (path) =>
        [...findDir(path).children].map(([name, node]) => ({
          name,
          kind: node.children ? FsKind.DIR : FsKind.FILE,
        })),
      mkdir(path, recursive) {
        if (recursive) return mkdirs(path);
        if (split(path).length === 0 || slot(path).node) {
          fsFail(FsErr.ALREADY_EXISTS, `${path}: file exists`);
        }
        mkdirs(path);
      },
      unlink: (path) => remove(path, () => findFile(path)),
      rmdir: (path) =>
        remove(path, () => {
          if (findDir(path).children.size > 0) fsFail(FsErr.OTHER, `${path}: directory not empty`);
        }),
      removeAll: (path) => remove(path, () => {}),
      rename(from, to) {
        const source = slot(from);
        const target = slot(to);
        const node = source.node ?? find(from);
        if (target.node === node) return;
        if (`${split(to).join("/")}/`.startsWith(`${split(from).join("/")}/`)) {
          fsFail(FsErr.INVALID_PATH, `${from}: cannot move a directory into itself`);
        }
        if (target.node?.children && !node.children) findFile(to);
        if (target.node && node.children && findDir(to).children.size > 0) {
          fsFail(FsErr.OTHER, `${to}: directory not empty`);
        }
        source.children.delete(source.name);
        target.children.set(target.name, node);
      },
      realpath(path) {
        find(path);
        return `/${split(path).join("/")}`;
      },
      mkdtemp(prefix) {
        const tmp = findDir("/tmp").children;
        while (tmp.has(`${prefix}${tmpSeq}`)) tmpSeq++;
        const name = `${prefix}${tmpSeq}`;
        tmp.set(name, { ...newDir(), mode: 0o700 });
        return `/tmp/${name}`;
      },
      chmod(path, mode) {
        find(path).mode = mode;
      },
      open(path, how) {
        if (how.createNew && slot(path).node) fsFail(FsErr.ALREADY_EXISTS, `${path}: file exists`);
        const file = how.create || how.createNew ? openFile(path) : findFile(path);
        if (how.truncate) setData(file, new Uint8Array(0));
        return handles.add({ file, pos: 0, append: how.append });
      },
      read(h, limit) {
        const rec = handle(h);
        const start = Math.min(rec.pos, rec.file.size);
        const end = limit === 0 ? rec.file.size : Math.min(rec.file.size, start + limit);
        rec.pos = Math.max(rec.pos, end);
        return rec.file.data.slice(start, end);
      },
      write(h, chunk) {
        const rec = handle(h);
        const { file } = rec;
        const start = rec.append ? file.size : rec.pos;
        const end = start + chunk.length;
        if (chunk.length > 0) {
          if (end > file.data.length) {
            const grown = new Uint8Array(Math.max(end, file.data.length * 2));
            grown.set(file.data.subarray(0, file.size));
            file.data = grown;
          }
          file.data.set(chunk, start);
          file.size = Math.max(file.size, end);
          file.mtime = Date.now();
          rec.pos = end;
        }
        return chunk.length;
      },
      seek(h, whence, offset) {
        const rec = handle(h);
        const pos = [0, rec.pos, rec.file.size][whence] + Number(offset);
        if (pos < 0) fsFail(FsErr.INVALID_PATH, "seek before start of file");
        rec.pos = pos;
        return pos;
      },
      setAttributes(h, mode, mtimeMs) {
        const { file } = handle(h);
        file.mode = mode ?? file.mode;
        file.mtime = mtimeMs ?? file.mtime;
      },
      close: closeHandle,
      lock(path, timeoutMs, signal) {
        const file = openFile(path);
        const take = () => handles.add({ file, locked: true });
        if (!file.lock) {
          file.lock = [];
          return take();
        }
        if (timeoutMs <= 0) fsFail(FsErr.OTHER, "Timed out waiting for filesystem lock");
        return new Promise((resolve, reject) => {
          const stop = () => {
            cancelTimer();
            signal?.removeEventListener("abort", onAbort);
          };
          const grant = () => {
            stop();
            resolve(take());
          };
          const giveUp = (message) => {
            stop();
            file.lock.splice(file.lock.indexOf(grant), 1);
            reject({ code: FsErr.OTHER, message });
          };
          const onAbort = () => giveUp("Filesystem lock acquisition cancelled");
          const cancelTimer = longTimeout(timeoutMs, () => giveUp("Timed out waiting for filesystem lock"));
          file.lock.push(grant);
          if (signal?.aborted) onAbort();
          else signal?.addEventListener("abort", onAbort, { once: true });
        });
      },
    },
    closeHandle,
  );
}

const ERRNO = {
  ENOENT: FsErr.NOT_FOUND,
  EACCES: FsErr.PERMISSION_DENIED,
  EPERM: FsErr.PERMISSION_DENIED,
  EEXIST: FsErr.ALREADY_EXISTS,
  EISDIR: FsErr.IS_A_DIRECTORY,
  ENOTDIR: FsErr.NOT_A_DIRECTORY,
  EINVAL: FsErr.INVALID_PATH,
};

/**
 * Makes the plain Node filesystem calls that `fs_proto` names. The rules built on
 * them are in Rust. Takes the Node modules as arguments, because browsers and
 * Workers load this file too.
 */
export function nodeFsProvider({ fs, constants: c, os, path: { sep } }) {
  const handles = new Handles();
  // Appends to each file by `dev:ino`, so that a handle's position is the end
  // of its own write and not of a later one.
  const appends = new Map();

  const kindOf = (st) =>
    st.isFile()
      ? FsKind.FILE
      : st.isDirectory()
        ? FsKind.DIR
        : st.isSymbolicLink()
          ? FsKind.SYMLINK
          : FsKind.OTHER;
  /** Runs `fn` after what `queues` already holds for `key`. */
  const enqueue = (queues, key, fn) => {
    const result = (queues.get(key) ?? Promise.resolve()).then(fn);
    const tail = result.catch(() => {});
    queues.set(key, tail);
    tail.then(() => queues.get(key) === tail && queues.delete(key));
    return result;
  };
  const calls = new Map();
  /** Runs `fn` once the earlier calls on handle `h` are done. */
  const onHandle = (h, fn) => {
    const file = handles.get(h) ?? fsFail(FsErr.OTHER, "File handle is closed");
    return enqueue(calls, h, () => fn(file));
  };
  const close = (h) => {
    const closed = handles.has(h) ? onHandle(h, ({ fh }) => fh.close()) : undefined;
    handles.delete(h);
    return closed;
  };
  /**
   * Node cannot move the system's file position, so a file that was seeked
   * passes `pos` with each call. Others use the system's (`null`), which also
   * works for pipes and devices.
   */
  const position = (file) => (file.seeked ? file.pos : null);
  const readSome = async (file, buf, start, length) => {
    const { bytesRead } = await file.fh.read(buf, start, length, position(file));
    file.pos += bytesRead;
    return bytesRead;
  };

  const provider = fsProvider(
    {
      // As bytes: `process.cwd()` replaces what is not valid UTF-8.
      cwd: () => fs.realpath(".", { encoding: "buffer" }),
      readFile: (path) => fs.readFile(path),
      writeFile: (path, data) => fs.writeFile(path, data),
      async stat(path, follow) {
        const st = await (follow ? fs.stat(path) : fs.lstat(path));
        // Windows has no executable bit.
        const isExec = process.platform === "win32" ? st.isFile() : (st.mode & 0o111) !== 0;
        return { kind: kindOf(st), size: st.size, isExec, mtimeMs: st.mtimeMs, mode: st.mode & 0o7777 };
      },
      readDir: async (path) =>
        (await fs.readdir(path, { withFileTypes: true })).map((entry) => ({
          name: entry.name,
          kind: kindOf(entry),
        })),
      mkdir: (path, recursive) => fs.mkdir(path, { recursive }),
      unlink: (path) => fs.unlink(path),
      rmdir: (path) => fs.rmdir(path),
      removeAll: (path) => fs.rm(path, { recursive: true }),
      rename: (from, to) => fs.rename(from, to),
      realpath: (path) => fs.realpath(path),
      mkdtemp: (prefix) => fs.mkdtemp(os.tmpdir().replace(/[/\\]$/, "") + sep + prefix),
      chmod: (path, mode) => fs.chmod(path, mode),
      symlink: (target, path) => fs.symlink(target, path),
      async open(path, how) {
        const writes = how.write || how.append;
        const flags =
          (writes ? (how.read ? c.O_RDWR : c.O_WRONLY) : c.O_RDONLY) |
          (how.create ? c.O_CREAT : 0) |
          (how.truncate ? c.O_TRUNC : 0) |
          (how.append ? c.O_APPEND : 0) |
          (how.createNew ? c.O_CREAT | c.O_EXCL | (c.O_NOFOLLOW ?? 0) : 0);
        const file = { fh: await fs.open(path, flags, 0o666), pos: 0, seeked: false };
        if (how.append) {
          try {
            const { dev, ino } = await file.fh.stat();
            file.appendsTo = `${dev}:${ino}`;
          } catch (e) {
            await file.fh.close();
            throw e;
          }
        }
        return handles.add(file);
      },
      read: (h, limit) =>
        onHandle(h, async (file) => {
          if (limit > 0) {
            const buf = Buffer.allocUnsafeSlow(limit);
            return buf.subarray(0, await readSome(file, buf, 0, limit));
          }
          // The size is a hint: files in /proc, for example, report 0.
          const { size } = await file.fh.stat();
          let buf = Buffer.allocUnsafeSlow(Math.max(size - file.pos, 0) + 4096);
          let length = 0;
          for (;;) {
            const n = await readSome(file, buf, length, buf.length - length);
            if (n === 0) return buf.subarray(0, length);
            length += n;
            if (length === buf.length) buf = Buffer.concat([buf], length * 2);
          }
        }),
      write: (h, chunk) =>
        onHandle(h, async (file) => {
          if (!file.appendsTo) {
            const { bytesWritten } = await file.fh.write(chunk, 0, chunk.length, position(file));
            file.pos += bytesWritten;
            return bytesWritten;
          }
          if (chunk.length === 0) return 0;
          return enqueue(appends, file.appendsTo, async () => {
            const { bytesWritten } = await file.fh.write(chunk, 0, chunk.length, null);
            // This moved the system's position to the end of the write.
            file.pos = (await file.fh.stat()).size;
            file.seeked = false;
            return bytesWritten;
          });
        }),
      seek: (h, whence, offset) =>
        onHandle(h, async (file) => {
          const st = await file.fh.stat();
          if (st.isFIFO() || st.isSocket()) fsFail(FsErr.OTHER, "Illegal seek");
          if (st.isCharacterDevice()) return 0;
          const pos = BigInt([0, file.pos, st.size][whence]) + offset;
          if (pos < 0n) fsFail(FsErr.INVALID_PATH, "seek before start of file");
          if (pos > MAX_SAFE_BIGINT) fsFail(FsErr.OTHER, "seek offset is too large for JavaScript");
          file.pos = Number(pos);
          file.seeked = true;
          return pos;
        }),
      setAttributes: (h, mode, mtimeMs) =>
        onHandle(h, async ({ fh }) => {
          if (mtimeMs !== null) await fh.utimes(mtimeMs / 1000, mtimeMs / 1000);
          if (mode !== null) await fh.chmod(mode);
        }),
      close,
      lock: () =>
        fsFail(
          FsErr.UNSUPPORTED,
          "baml.fs.lock is not available on Node.js, which has no advisory file locks",
        ),
    },
    (h) => void close(h >>> 0)?.catch(() => {}),
  );
  return {
    ...provider,
    exec: (kind, req, signal) =>
      provider.exec(kind, req, signal).catch((e) => {
        if (typeof e?.code === "number") throw e;
        fsFail(ERRNO[e?.code] ?? FsErr.OTHER, e?.message ?? String(e));
      }),
  };
}

/** O(1) FIFO ring queue for WebSocket messages. */
class WsQueue {
  #items = [];
  #head = 0;

  get length() {
    return this.#items.length - this.#head;
  }

  peek() {
    return this.#head < this.#items.length ? this.#items[this.#head] : undefined;
  }

  peekLast() {
    return this.length > 0 ? this.#items[this.#items.length - 1] : undefined;
  }

  push(item) {
    this.#items.push(item);
  }

  shift() {
    if (this.#head >= this.#items.length) return undefined;
    const item = this.#items[this.#head];
    this.#items[this.#head] = undefined;
    this.#head++;
    if (this.#head > 64 && this.#head * 2 >= this.#items.length) {
      this.#items = this.#items.slice(this.#head);
      this.#head = 0;
    }
    return item;
  }

  clear() {
    this.#items = [];
    this.#head = 0;
  }
}

function isBufferSource(value) {
  return (
    ArrayBuffer.isView(value) ||
    value instanceof ArrayBuffer ||
    Object.prototype.toString.call(value) === "[object ArrayBuffer]"
  );
}

async function instantiateCompilerModule(module) {
  try {
    const instance = await WebAssembly.instantiate(module, {});
    return { compiler: instance, compilerModule: module };
  } catch {
    // Isolate compiler instantiation failure from host startup so non-reflective
    // exports stay usable; `reflect.Package.compile` will report the failure if called.
    return { compiler: null, compilerModule: module };
  }
}

async function resolveCompilerOption(raw) {
  let value = raw;
  if (value && typeof value.then === "function") {
    value = await value;
  }
  if (value === undefined || value === null) {
    return { compiler: null, compilerModule: null };
  }
  if (typeof value === "function") {
    return { compiler: value, compilerModule: null };
  }
  if (isWasmModule(value)) {
    return instantiateCompilerModule(value);
  }
  if (typeof Response !== "undefined" && value instanceof Response) {
    let module;
    if (typeof WebAssembly.compileStreaming === "function") {
      try {
        module = await WebAssembly.compileStreaming(value.clone());
      } catch {
        // Fallback when the server does not send `application/wasm` MIME type.
        module = await WebAssembly.compile(await value.arrayBuffer());
      }
    } else {
      module = await WebAssembly.compile(await value.arrayBuffer());
    }
    return instantiateCompilerModule(module);
  }
  if (isBufferSource(value)) {
    const module = await WebAssembly.compile(value);
    return instantiateCompilerModule(module);
  }
  return { compiler: value, compilerModule: null };
}

export class BamlRuntime {
  /**
   * Instantiates `source` (ArrayBuffer/Uint8Array, `WebAssembly.Module`,
   * `Response`, or `Promise<Response>`), initializes the runtime, and
   * registers the statically linked program (unless `options.register === false`).
   */
  static async instantiate(source, options = {}) {
    const compilerPromise =
      options.compiler !== undefined && options.compiler !== null
        ? resolveCompilerOption(options.compiler)
        : Promise.resolve(null);
    const [resolved, resolvedCompiler] = await Promise.all([
      Promise.resolve(source),
      compilerPromise,
    ]);
    let normalizedOptions = options;
    if (resolvedCompiler !== null) {
      normalizedOptions = {
        ...options,
        compiler: resolvedCompiler.compiler,
        _compilerModule: resolvedCompiler.compilerModule,
      };
    }
    const rt = new BamlRuntime(normalizedOptions);
    const imports = rt.#imports();
    let instance;
    if (resolved instanceof WebAssembly.Module) {
      instance = await WebAssembly.instantiate(resolved, imports);
    } else if (typeof Response !== "undefined" && resolved instanceof Response) {
      if (typeof WebAssembly.instantiateStreaming === "function") {
        try {
          ({ instance } = await WebAssembly.instantiateStreaming(resolved.clone(), imports));
        } catch {
          // Fallback when the server does not send `application/wasm` MIME type.
          const buf = await resolved.arrayBuffer();
          ({ instance } = await WebAssembly.instantiate(buf, imports));
        }
      } else {
        const buf = await resolved.arrayBuffer();
        ({ instance } = await WebAssembly.instantiate(buf, imports));
      }
    } else {
      ({ instance } = await WebAssembly.instantiate(resolved, imports));
    }
    rt.#attach(instance);
    rt.#init();
    if (options.register !== false) {
      let desc = options.descriptor;
      if (desc === undefined) {
        if (typeof instance.exports.baml_wasm_program_descriptor === "function") {
          desc = instance.exports.baml_wasm_program_descriptor() >>> 0;
        } else if (instance.exports.BAML_PROGRAM instanceof WebAssembly.Global) {
          desc = instance.exports.BAML_PROGRAM.value >>> 0;
        } else {
          desc = 0;
        }
      }
      rt.registerProgram(desc);
    }
    return rt;
  }

  #opts;
  #env;
  #stdoutSink;
  #stderrSink;
  #fetch;
  #WebSocket;
  #wsHeaders;
  #fs;
  #compiler;
  #compilerModule;
  #sockets = new Map();
  #nextSocket = 1;
  #exports = null;
  #memory = null;
  #scratch = 0; // 16 bytes: result pair (ptr, len) at +0, deadline i64 at +8
  #ops = new Map();
  #calls = new Map();
  #tickQueued = false;
  #yieldPending = false;
  #tickRunning = false;
  #deadlockCheckQueued = false;
  #detectDeadlocks;
  #deadlineTimer = null;
  #closed = false;
  #closeCleanupPending = false;
  #budgetNs;

  stats = {
    now_ns: 0,
    wall_time_ns: 0,
    random_fill: 0,
    write: 0,
    env_get: 0,
    host_fact: 0,
    stdin_read_line: 0,
    stdin_cancel: 0,
    http_start: 0,
    http_pull: 0,
    http_abort: 0,
    timer_start: 0,
    timer_cancel: 0,
    ws_open: 0,
    ws_cancel: 0,
    ws_recv: 0,
    ws_send: 0,
    ws_close: 0,
    ws_release: 0,
    fs_op: 0,
    fs_cancel: 0,
    fs_close_handle: 0,
    completions: 0,
    ticks: 0,
  };

  constructor(options = {}) {
    this.#opts = options;
    if (typeof options.env === "function") {
      this.#env = options.env;
    } else {
      const env = { ...(options.env ?? {}) };
      this.#env = (key) => (Object.prototype.hasOwnProperty.call(env, key) ? env[key] : undefined);
    }
    this.#stdoutSink = options.stdout
      ? { write: options.stdout, flush() {} }
      : makeDefaultSink(1);
    this.#stderrSink = options.stderr
      ? { write: options.stderr, flush() {} }
      : makeDefaultSink(2);
    this.#fetch = options.fetch ?? globalThis.fetch?.bind(globalThis);
    this.#WebSocket = options.WebSocket ?? globalThis.WebSocket;
    this.#wsHeaders = isNode || options.WebSocket !== undefined;
    this.#fs = options.fs ?? null;
    if (isWasmModule(options.compiler)) {
      this.#compilerModule = options.compiler;
      this.#compiler = null;
    } else {
      this.#compilerModule = isWasmModule(options._compilerModule) ? options._compilerModule : null;
      this.#compiler = options.compiler ?? null;
    }
    this.#budgetNs = BigInt(Math.round((options.tickBudgetMs ?? 50) * 1e6));
    this.#detectDeadlocks = options.detectDeadlocks ?? true;
  }

  get exports() {
    return this.#exports;
  }

  // ── Memory helpers (all pointers/lengths coerced with >>> 0) ───────────

  #u8() {
    return new Uint8Array(this.#memory.buffer);
  }

  #view() {
    return new DataView(this.#memory.buffer);
  }

  #alloc(len) {
    const n = len >>> 0;
    if (n === 0) return 0;
    const ptr = this.#exports.baml_wasm_alloc(n) >>> 0;
    if (ptr === 0) {
      throw new BamlOutOfMemory(
        `out of memory: host allocation of ${n} bytes failed. Raise it with the \`maxHeapBytes\` option.`,
      );
    }
    return ptr;
  }

  #put(bytes) {
    if (typeof bytes === "string") bytes = encoder.encode(bytes);
    const len = bytes.length >>> 0;
    if (len === 0) return [0, 0];
    const ptr = this.#alloc(len);
    this.#u8().set(bytes, ptr);
    return [ptr, len];
  }

  #free(ptr, len) {
    const p = ptr >>> 0;
    const n = len >>> 0;
    if (p !== 0 && n > 0) this.#exports.baml_wasm_free(p, n);
  }

  #takeResult() {
    const v = this.#view();
    const ptr = v.getUint32(this.#scratch, true) >>> 0;
    const len = v.getUint32(this.#scratch + 4, true) >>> 0;
    const bytes = len > 0 ? this.#u8().slice(ptr, ptr + len) : new Uint8Array(0);
    this.#free(ptr, len);
    return bytes;
  }

  #lastError(fallback) {
    const rc = this.#exports.baml_wasm_last_error(this.#scratch);
    return rc === 0 ? decoder.decode(this.#takeResult()) : fallback;
  }

  #trapError(err) {
    let reason = err?.message ?? String(err);
    let panic = null;
    try {
      if (this.#exports?.baml_wasm_panic_message?.(this.#scratch) === 0) {
        const v = this.#view();
        const ptr = v.getUint32(this.#scratch, true) >>> 0;
        const len = v.getUint32(this.#scratch + 4, true) >>> 0;
        panic = decoder.decode(new Uint8Array(this.#memory.buffer, ptr, len));
        reason = `${reason} (${panic})`;
      }
    } catch {
      // Keep original trap message.
    }
    const oom = panic?.match(/(?:out of memory|capacity overflow)[^\n]*/)?.[0];
    if (oom) {
      return new BamlOutOfMemory(`${oom}. Raise it with the \`maxHeapBytes\` option.`, {
        cause: err,
      });
    }
    return new Error(`the wasm runtime trapped: ${reason}`, { cause: err });
  }

  /**
   * Copies the string or bytes that `read` returns to `ptr` and returns their
   * full length, or -1 if there are none. If `read` fails, copies the reason and
   * returns `-2 - length` of the copy.
   */
  #putValue(read, ptr, cap) {
    let value;
    let failed = false;
    try {
      value = read();
      if (value === undefined || value === null) return -1;
      if (typeof value !== "string" && !(value instanceof Uint8Array)) {
        throw new TypeError(`expected a string or Uint8Array, got ${typeof value}`);
      }
    } catch (e) {
      failed = true;
      value = String(e?.message ?? e);
    }
    let bytes;
    if (value instanceof Uint8Array) {
      bytes = value;
    } else {
      // `TextEncoder` would replace a lone surrogate, so pass an invalid byte
      // that the runtime reports instead.
      bytes = value.isWellFormed?.() === false ? new Uint8Array([0xff]) : encoder.encode(value);
    }
    const copied = bytes.subarray(0, cap);
    this.#u8().set(copied, ptr);
    return failed ? -2 - copied.length : bytes.length;
  }

  #hostFact(fact) {
    const { timeZone, stderr } = this.#opts;
    switch (fact) {
      case HostFact.TIMEZONE:
        if (typeof timeZone === "function") return timeZone();
        return timeZone ?? globalThis.Intl?.DateTimeFormat().resolvedOptions().timeZone;
      case HostFact.PID:
        return isNode ? String(process.pid) : undefined;
      case HostFact.STDERR_IS_TERMINAL:
        return isNode && !stderr && process.stderr.isTTY ? "1" : "0";
      default:
        return undefined;
    }
  }

  // ── Imports (`baml_host`) ──────────────────────────────────────────────

  #imports() {
    const self = this;
    const host = {
      now_ns() {
        self.stats.now_ns++;
        return nowNs();
      },
      wall_time_ns() {
        self.stats.wall_time_ns++;
        return wallTimeNs();
      },
      random_fill(ptr, len) {
        self.stats.random_fill++;
        const base = ptr >>> 0;
        const total = len >>> 0;
        for (let off = 0; off < total; off += 65536) {
          const n = Math.min(65536, total - off);
          crypto.getRandomValues(new Uint8Array(self.#memory.buffer, base + off, n));
        }
      },
      write(fd, ptr, len) {
        self.stats.write++;
        // Suppress guest writes emitted by cancellation unwinds (e.g. `defer`
        // blocks) during `close()` cleanup; pre-close buffered output has
        // already been flushed before `#pumpCloseCleanup()` runs.
        if (self.#closed) return;
        const p = ptr >>> 0;
        const n = len >>> 0;
        const bytes = self.#u8().slice(p, p + n);
        (fd === 2 ? self.#stderrSink : self.#stdoutSink).write(bytes);
      },
      env_get(kptr, klen, optr, ocap) {
        self.stats.env_get++;
        const kp = kptr >>> 0;
        const kl = klen >>> 0;
        const op = optr >>> 0;
        const oc = ocap >>> 0;
        const key = decoder.decode(self.#u8().subarray(kp, kp + kl));
        return self.#putValue(() => self.#env(key), op, oc);
      },
      host_fact(fact, optr, ocap) {
        self.stats.host_fact++;
        return self.#putValue(() => self.#hostFact(fact), optr >>> 0, ocap >>> 0);
      },
      stdin_read_line(op) {
        self.stats.stdin_read_line++;
        const stdin = self.#opts.stdin;
        if (!stdin) return -1;
        const id = op >>> 0;
        const controller = new AbortController();
        const entry = { kind: "stdin", abort: () => controller.abort() };
        self.#ops.set(id, entry);
        const finish = (status, data) => {
          if (self.#ops.get(id) !== entry) return;
          self.#ops.delete(id);
          self.complete(id, status, data);
        };
        (async () => stdin.readLine({ signal: controller.signal }))().then(
          (line) => finish(Status.End, line ?? new Uint8Array(0)),
          (e) => finish(Status.Error, encoder.encode(e?.message ?? String(e))),
        );
        return 0;
      },
      stdin_cancel(op) {
        self.stats.stdin_cancel++;
        const id = op >>> 0;
        const entry = self.#ops.get(id);
        self.#ops.delete(id);
        entry?.abort?.();
      },
      http_start(op, ptr, len) {
        self.stats.http_start++;
        const p = ptr >>> 0;
        const n = len >>> 0;
        const req = self.#u8().slice(p, p + n);
        self.#httpStart(op >>> 0, req);
      },
      http_pull(op, credits) {
        self.stats.http_pull++;
        const entry = self.#ops.get(op >>> 0);
        if (entry?.kind === "http") {
          entry.credits += credits >>> 0;
          entry.wake?.();
        }
      },
      http_abort(op) {
        self.stats.http_abort++;
        const id = op >>> 0;
        const entry = self.#ops.get(id);
        self.#ops.delete(id);
        entry?.abort?.();
      },
      timer_start(op, delayMs) {
        self.stats.timer_start++;
        const id = op >>> 0;
        const entry = { kind: "timer", timers: [] };
        const cancel = longTimeout(delayMs, () => {
          if (self.#ops.get(id) === entry) {
            self.#ops.delete(id);
            self.complete(id, Status.End);
          }
        });
        entry.abort = cancel;
        self.#ops.set(id, entry);
      },
      timer_cancel(op) {
        self.stats.timer_cancel++;
        const id = op >>> 0;
        const entry = self.#ops.get(id);
        self.#ops.delete(id);
        entry?.abort?.();
      },
      ws_open(op, ptr, len) {
        self.stats.ws_open++;
        if (typeof self.#WebSocket !== "function") return -1;
        const p = ptr >>> 0;
        const n = len >>> 0;
        self.#wsOpen(op >>> 0, self.#u8().slice(p, p + n));
        return 0;
      },
      ws_cancel(op) {
        self.stats.ws_cancel++;
        const id = op >>> 0;
        const entry = self.#ops.get(id);
        self.#ops.delete(id);
        entry?.abort?.();
      },
      ws_recv(op, socket) {
        self.stats.ws_recv++;
        const id = op >>> 0;
        const sock = self.#sockets.get(socket >>> 0);
        if (sock === undefined) {
          self.#deferComplete(id, Status.Error, "unknown WebSocket handle");
          return;
        }
        const entry = {
          kind: "ws_recv",
          abort: () => {
            const idx = sock.recvQueue.indexOf(id);
            if (idx !== -1) sock.recvQueue.splice(idx, 1);
          },
        };
        self.#ops.set(id, entry);
        sock.recvQueue.push(id);
        if (sock.queue.length > 0) queueMicrotask(() => self.#wsDeliver(sock));
      },
      ws_send(socket, kind, ptr, len) {
        self.stats.ws_send++;
        const sock = self.#sockets.get(socket >>> 0);
        if (sock === undefined || sock.ws.readyState !== 1) return 1;
        const p = ptr >>> 0;
        const n = len >>> 0;
        const bytes = self.#u8().slice(p, p + n);
        try {
          sock.ws.send(kind === 1 ? decoder.decode(bytes) : bytes);
        } catch {
          return 1;
        }
        return 0;
      },
      ws_close(socket, code, ptr, len) {
        self.stats.ws_close++;
        const sock = self.#sockets.get(socket >>> 0);
        if (sock === undefined) return;
        const p = ptr >>> 0;
        const n = len >>> 0;
        const reason = decoder.decode(self.#u8().subarray(p, p + n));
        const c = code >>> 0;
        const sendable = c === 1000 || (c >= 3000 && c <= 4999);
        try {
          sock.ws.close(sendable ? c : 1000, reason);
        } catch {
          sock.ws.close();
        }
      },
      ws_release(socket) {
        self.stats.ws_release++;
        const sid = socket >>> 0;
        const sock = self.#sockets.get(sid);
        if (sock === undefined) return;
        self.#sockets.delete(sid);
        self.#wsDispose(sock);
      },
      fs_op(op, kind, ptr, len) {
        self.stats.fs_op++;
        if (!self.#fs) return -1;
        const id = op >>> 0;
        const p = ptr >>> 0;
        const n = len >>> 0;
        const req = self.#u8().slice(p, p + n);
        self.#fsStart(id, kind >>> 0, req);
        return 0;
      },
      fs_cancel(op) {
        self.stats.fs_cancel++;
        const id = op >>> 0;
        const entry = self.#ops.get(id);
        self.#ops.delete(id);
        entry?.abort?.();
      },
      fs_close_handle(handle) {
        self.stats.fs_close_handle++;
        self.#fs?.closeHandle?.(handle >>> 0);
      },
      table_grow(delta) {
        try {
          return self.#exports.__indirect_function_table.grow(delta >>> 0);
        } catch {
          return -1;
        }
      },
      compile_package(reqPtr, reqLen, outPairPtr) {
        let compiler = self.#compiler;
        if (!compiler && self.#compilerModule) {
          try {
            compiler = new WebAssembly.Instance(self.#compilerModule, {});
            self.#compiler = compiler;
          } catch {
            return -2;
          }
        }
        if (!compiler) return -1;
        try {
          const reqBytes = new Uint8Array(
            self.#exports.memory.buffer,
            reqPtr >>> 0,
            reqLen >>> 0,
          ).slice();
          let respBytes;
          if (typeof compiler === "function") {
            const resp = compiler(reqBytes);
            if (!(resp instanceof Uint8Array || resp instanceof ArrayBuffer || ArrayBuffer.isView(resp))) {
              return -2;
            }
            respBytes = new Uint8Array(
              resp instanceof ArrayBuffer ? resp : resp.buffer,
              resp instanceof ArrayBuffer ? 0 : resp.byteOffset,
              resp instanceof ArrayBuffer ? resp.byteLength : resp.byteLength,
            ).slice();
          } else if (
            compiler?.exports &&
            typeof compiler.exports.baml_compiler_compile === "function"
          ) {
            const cExp = compiler.exports;
            const cAlloc = cExp.baml_compiler_alloc;
            const cFree = cExp.baml_compiler_free;
            let cPtr = 0;
            let cOut = 0;
            let keepInstance = false;
            try {
              cPtr = cAlloc(reqBytes.length) >>> 0;
              if (reqBytes.length > 0 && cPtr === 0) {
                keepInstance = true;
                return -2;
              }
              cOut = cAlloc(8) >>> 0;
              if (cOut === 0) {
                keepInstance = true;
                return -2;
              }
              new Uint8Array(cExp.memory.buffer, cPtr, reqBytes.length).set(reqBytes);
              const rc = cExp.baml_compiler_compile(cPtr, reqBytes.length, cOut);
              if (rc !== 0) {
                // Normal ABI error (e.g. response allocation failure): let `finally`
                // free our input buffers once and keep the instance usable.
                keepInstance = true;
                return -2;
              }
              const dv = new DataView(cExp.memory.buffer, cOut, 8);
              const rPtr = dv.getUint32(0, true);
              const rLen = dv.getUint32(4, true);
              try {
                respBytes = new Uint8Array(cExp.memory.buffer, rPtr, rLen).slice();
              } finally {
                if (rPtr !== 0) cFree(rPtr, rLen);
              }
              keepInstance = true;
            } finally {
              // Single cleanup path for both normal and error returns; discard the
              // sidecar instance on any Wasm trap or cleanup failure.
              let cleanedUp = false;
              if (keepInstance) {
                try {
                  if (cPtr !== 0) cFree(cPtr, reqBytes.length);
                  if (cOut !== 0) cFree(cOut, 8);
                  cleanedUp = true;
                } catch {
                  cleanedUp = false;
                }
              }
              if (!cleanedUp) {
                self.#compiler = null;
                if (self.#compilerModule) {
                  // Re-instantiate asynchronously so browser main threads do not
                  // hit V8's 8 MiB synchronous `new WebAssembly.Instance()` cap
                  // on subsequent compiles after a sidecar trap.
                  WebAssembly.instantiate(self.#compilerModule, {})
                    .then((inst) => {
                      if (!self.#closed && self.#compiler === null) {
                        self.#compiler = inst;
                      }
                    })
                    .catch(() => {});
                }
              }
            }
          } else {
            return -1;
          }
          const dst = self.#alloc(respBytes.length);
          if (dst === 0 && respBytes.length > 0) return -2;
          self.#u8().set(respBytes, dst);
          const view = self.#view();
          view.setUint32(outPairPtr >>> 0, dst, true);
          view.setUint32((outPairPtr >>> 0) + 4, respBytes.length, true);
          return 0;
        } catch {
          return -2;
        }
      },
      instantiate(op, ptr, len, roBase, dataBase, tableBase, siteBase) {
        const id = op >>> 0;
        const roBaseU32 = roBase >>> 0;
        const dataBaseU32 = dataBase >>> 0;
        const tableBaseU32 = tableBase >>> 0;
        const siteBaseU32 = siteBase >>> 0;
        if (self.#closed) {
          // Runtime was closed during the same tick (e.g. from a compiler
          // callback). Defer zero-alloc cancellation so Rust retires the
          // reservation once the active tick releases its embedding borrow.
          queueMicrotask(() => self.#retireCancelledOp(id));
          return;
        }
        const entry = { kind: "instantiate" };
        self.#ops.set(id, entry);
        const bytes = new Uint8Array(self.#exports.memory.buffer, ptr >>> 0, len >>> 0).slice();
        (async () => {
          const module = await WebAssembly.compile(bytes);
          const scionGlobals = {
            __baml_ro_base: roBaseU32,
            __baml_data_base: dataBaseU32,
            __baml_table_base: tableBaseU32,
            __baml_site_base: siteBaseU32,
          };
          const imports = {};
          for (const imp of WebAssembly.Module.imports(module)) {
            let value = self.#exports[imp.name];
            if (value === undefined && imp.kind === "global") {
              if (
                imp.name === "BAML_WASM_WORKER" &&
                typeof self.#exports.baml_wasm_worker_addr === "function"
              ) {
                value = new WebAssembly.Global(
                  { value: "i32", mutable: false },
                  self.#exports.baml_wasm_worker_addr() >>> 0,
                );
              } else if (Object.prototype.hasOwnProperty.call(scionGlobals, imp.name)) {
                value = new WebAssembly.Global(
                  { value: "i32", mutable: false },
                  scionGlobals[imp.name],
                );
              }
            }
            if (value === undefined) {
              throw new Error(`runtime module does not export \`${imp.name}\``);
            }
            (imports[imp.module] ??= {})[imp.name] = value;
          }
          if (self.#closed || self.#ops.get(id) !== entry) return null;
          await WebAssembly.instantiate(module, imports);
          return new Uint8Array([1]);
        })().then(
          (out) => {
            if (out === null || self.#closed || self.#ops.get(id) !== entry) {
              if (self.#ops.get(id) === entry) self.#ops.delete(id);
              // Acknowledge cancellation back to Rust now that instantiation
              // can no longer touch the reserved memory/table slots, so Rust
              // retires the pending callback and frees its reservation even
              // after `close()`.
              self.#retireCancelledOp(id);
              return;
            }
            self.#ops.delete(id);
            self.#completeInstantiate(id, Status.End, out);
          },
          (e) => {
            if (self.#closed || self.#ops.get(id) !== entry) {
              if (self.#ops.get(id) === entry) self.#ops.delete(id);
              self.#retireCancelledOp(id);
              return;
            }
            self.#ops.delete(id);
            self.#completeInstantiate(id, Status.Error, `instantiate failed: ${e?.message ?? e}`);
          },
        );
      },
    };
    return { baml_host: host };
  }

  #attach(instance) {
    this.#exports = instance.exports;
    this.#memory = instance.exports.memory;
    this.#scratch = this.#alloc(16);
  }

  #init() {
    const o = this.#opts;
    const cfg = {};
    if (o.maxHeapBytes !== undefined) cfg.max_heap_bytes = o.maxHeapBytes;
    if (o.initialHeapBytes !== undefined) cfg.initial_heap_size = o.initialHeapBytes;
    if (o.taskStackSize !== undefined) cfg.task_stack_size = o.taskStackSize;
    if (o.timeSliceMs !== undefined) cfg.time_slice_ns = Math.round(o.timeSliceMs * 1e6);
    if (o.fuel !== undefined) cfg.fuel = o.fuel;
    if (o.maxTurnPolls !== undefined) cfg.max_turn_polls = o.maxTurnPolls;
    if (o.maxTickPolls !== undefined) cfg.max_tick_polls = o.maxTickPolls;
    if (o.gcStress) cfg.gc_stress = true;
    if (o.args !== undefined) cfg.args = o.args.map(String);
    try {
      const [ptr, len] = this.#put(JSON.stringify(cfg));
      const rc = this.#exports.baml_wasm_init(ptr, len);
      this.#free(ptr, len);
      if (rc !== 0) throw new Error(`baml_wasm_init failed: ${this.#lastError(`code ${rc}`)}`);
    } catch (e) {
      if (e instanceof BamlOutOfMemory || e instanceof Error && e.message.startsWith("baml_wasm_init")) {
        throw e;
      }
      throw this.#trapError(e);
    }
  }

  registerProgram(descriptor) {
    try {
      const rc = this.#exports.baml_wasm_register_program(descriptor >>> 0);
      if (rc !== 0) {
        throw new Error(`baml_wasm_register_program failed: ${this.#lastError(`code ${rc}`)}`);
      }
    } catch (e) {
      if (e instanceof Error && e.message.startsWith("baml_wasm_register_program")) throw e;
      throw this.#trapError(e);
    }
    this.#kick();
  }

  /** Returns `{ mode, functions }` describing the registered program's exports. */
  programInfo() {
    if (this.#closed) throw new Error("the runtime is closed");
    try {
      const rc = this.#exports.baml_wasm_program_info(this.#scratch);
      if (rc !== 0) throw new Error(`baml_wasm_program_info failed: code ${rc}`);
      return JSON.parse(decoder.decode(this.#takeResult()));
    } catch (e) {
      if (e instanceof Error && e.message.startsWith("baml_wasm_program_info")) throw e;
      throw this.#trapError(e);
    }
  }

  // ── Completions ────────────────────────────────────────────────────────

  complete(op, status, data) {
    if (this.#closed) return;
    this.stats.completions++;
    try {
      const [ptr, len] = data === undefined ? [0, 0] : this.#put(data);
      try {
        this.#exports.baml_wasm_complete(op >>> 0, status >>> 0, ptr >>> 0, len >>> 0);
      } finally {
        this.#free(ptr, len);
      }
    } catch (e) {
      this.#failAll(e);
      return;
    }
    this.#kick();
  }

  /**
   * Completes a foreign `instantiate` op, ensuring that if marshaling the
   * completion payload into Wasm linear memory throws (e.g. OOM), we still
   * retire the pending foreign op with zero allocation so Rust releases its
   * memory/table reservation (and isolate linear-memory OOM to this single op).
   */
  #completeInstantiate(op, status, data) {
    if (this.#closed) {
      this.#retireCancelledOp(op);
      return;
    }
    this.stats.completions++;
    let ptr = 0;
    let len = 0;
    try {
      [ptr, len] = data === undefined ? [0, 0] : this.#put(data);
    } catch (e) {
      this.#retireCancelledOp(op);
      if (e instanceof BamlOutOfMemory) {
        // Isolate linear-memory allocation failure to this single
        // `reflect.Package.compile` op rather than closing the whole runtime.
        this.#kick();
        return;
      }
      this.#failAll(e);
      return;
    }
    try {
      try {
        this.#exports.baml_wasm_complete(op >>> 0, status >>> 0, ptr >>> 0, len >>> 0);
      } finally {
        this.#free(ptr, len);
      }
    } catch (e) {
      this.#failAll(e);
      return;
    }
    this.#kick();
  }

  /**
   * Retires a cancelled foreign op back into Rust without waking the driver or
   * allocating in Wasm linear memory, remaining usable after `close()` (even
   * under OOM) so pending reservations are released once the host has ruled out
   * further writes.
   */
  #retireCancelledOp(op) {
    if (!this.#exports || typeof this.#exports.baml_wasm_complete !== "function") return;
    try {
      this.#exports.baml_wasm_complete(op >>> 0, Status.Error >>> 0, 0, 0);
    } catch {
      // Best-effort cleanup if the Wasm instance has already trapped.
    }
  }

  // ── Pull-based HTTP ────────────────────────────────────────────────────

  async #httpStart(op, req) {
    const view = new DataView(req.buffer, req.byteOffset, req.byteLength);
    let spec;
    let body;
    try {
      const n = view.getUint32(0, true);
      spec = JSON.parse(decoder.decode(req.subarray(4, 4 + n)));
      body = req.subarray(4 + n);
    } catch (e) {
      this.#deferComplete(op, Status.Error, `invalid HTTP request encoding: ${e.message}`);
      return;
    }
    const controller = new AbortController();
    let reader = null;
    let respBody = null;
    const entry = {
      kind: "http",
      credits: 0,
      wake: null,
      timers: [],
      abort() {
        for (const cancel of entry.timers) cancel();
        entry.timers = [];
        controller.abort();
        reader?.cancel().catch(() => {});
        if (!reader && respBody) respBody.cancel().catch(() => {});
        entry.wake?.();
      },
    };
    this.#ops.set(op, entry);
    const live = () => this.#ops.get(op) === entry;
    let timedOut = null;
    const finish = (status, data) => {
      if (!live()) return;
      this.#ops.delete(op);
      for (const cancel of entry.timers) cancel();
      entry.timers = [];
      this.complete(op, status, data);
    };
    const limit = (ms, which) => {
      if (ms === null || ms === undefined) return null;
      const cancel = longTimeout(ms, () => {
        timedOut = which;
        if (!live()) return;
        this.#ops.delete(op);
        entry.abort();
        this.complete(op, Status.Timeout, which);
      });
      entry.timers.push(cancel);
      return cancel;
    };
    limit(spec.timeout_ms, "timeout");
    // Fetch does not expose a TCP/TLS-only connect hook (it resolves only once
    // response headers arrive), so do not arm `connect_timeout_ms` here; doing
    // so would abort slow-header responses well before `timeout_ms` expires.
    if (!this.#fetch) {
      queueMicrotask(() => finish(Status.Error, "fetch is not available in this host"));
      return;
    }
    let resp;
    try {
      let fetchUrl = spec.url;
      let headers = spec.headers ? [...spec.headers] : [];
      let initialOrigin = null;
      try {
        const parsed = new URL(fetchUrl);
        initialOrigin = parsed.origin;
        if (parsed.username || parsed.password) {
          const hasAuth = headers.some(
            ([k]) => typeof k === "string" && k.toLowerCase() === "authorization",
          );
          if (!hasAuth) {
            const user = decodeURIComponent(parsed.username);
            const pass = decodeURIComponent(parsed.password);
            const bytes = encoder.encode(`${user}:${pass}`);
            let bin = "";
            for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
            headers.push(["authorization", `Basic ${btoa(bin)}`]);
          }
          parsed.username = "";
          parsed.password = "";
          fetchUrl = parsed.toString();
        }
      } catch {
        // Leave malformed URLs to fetch so it surfaces the host error.
      }
      const isCredentialHeader = (name) =>
        typeof name === "string" &&
        /^(authorization|proxy-authorization|cookie)$|(^|[-_])(auth|token|key|secret|cookie)($|[-_])/i.test(
          name,
        );
      let method = spec.method;
      let reqBody = body.length > 0 && method !== "GET" && method !== "HEAD" ? body : undefined;
      let currentUrl = fetchUrl;
      for (let redirects = 0; ; redirects++) {
        const init = {
          method,
          headers,
          signal: controller.signal,
          redirect: "manual",
        };
        if (reqBody !== undefined) init.body = reqBody;
        resp = await this.#fetch(currentUrl, init);
        const isRedirect =
          resp.status === 301 ||
          resp.status === 302 ||
          resp.status === 303 ||
          resp.status === 307 ||
          resp.status === 308;
        const location = isRedirect ? resp.headers.get("location") : null;
        if (!location) break;
        if (redirects >= 20) {
          resp.body?.cancel().catch(() => {});
          throw new Error("too many redirects");
        }
        resp.body?.cancel().catch(() => {});
        const currentParsed = new URL(currentUrl);
        const nextUrl = new URL(location, currentUrl);
        const isLoopbackHost = (u) => {
          const h = u.hostname.toLowerCase().replace(/\.$/, "");
          return (
            h === "localhost" ||
            h === "::1" ||
            h === "[::1]" ||
            /^\[?::ffff:7f[0-9a-f]{2}:[0-9a-f]{1,4}\]?$/.test(h) ||
            /^127(?:\.\d{1,3}){3}$/.test(h)
          );
        };
        const isLocalListenerHost = (u) => {
          if (isLoopbackHost(u)) return true;
          const h = u.hostname.toLowerCase();
          return (
            h === "0.0.0.0" ||
            h === "::" ||
            h === "[::]" ||
            h === "::ffff:0:0" ||
            h === "[::ffff:0:0]"
          );
        };
        const isLinkLocalMetadataHost = (u) => {
          const h = u.hostname.toLowerCase();
          return (
            h === "169.254.169.254" ||
            h === "169.254.170.2" ||
            h === "169.254.170.23" ||
            h === "::ffff:a9fe:a9fe" ||
            h === "[::ffff:a9fe:a9fe]" ||
            h === "::ffff:a9fe:aa02" ||
            h === "[::ffff:a9fe:aa02]" ||
            h === "::ffff:a9fe:aa17" ||
            h === "[::ffff:a9fe:aa17]" ||
            h === "fd00:ec2::23" ||
            h === "[fd00:ec2::23]" ||
            h === "fd00:ec2::254" ||
            h === "[fd00:ec2::254]"
          );
        };
        if (currentParsed.protocol === "https:" && nextUrl.protocol === "http:") {
          throw new Error("refused HTTPS-to-HTTP redirect");
        }
        if (initialOrigin !== null && nextUrl.origin !== initialOrigin) {
          headers = headers.filter(([k]) => !isCredentialHeader(k));
        }
        if (
          (resp.status === 303 && method !== "GET" && method !== "HEAD") ||
          ((resp.status === 301 || resp.status === 302) && method === "POST")
        ) {
          method = "GET";
          reqBody = undefined;
          headers = headers.filter(
            ([k]) =>
              typeof k !== "string" ||
              ![
                "content-length",
                "content-type",
                "content-encoding",
                "content-language",
                "content-location",
              ].includes(k.toLowerCase()),
          );
        }
        if (
          currentParsed.protocol === "http:" &&
          nextUrl.protocol === "http:" &&
          isLinkLocalMetadataHost(currentParsed) &&
          !isLoopbackHost(nextUrl) &&
          !isLinkLocalMetadataHost(nextUrl)
        ) {
          throw new Error(
            "refused redirect from link-local metadata endpoint to non-allowlisted HTTP host",
          );
        }
        if (
          currentParsed.protocol === "http:" &&
          nextUrl.protocol === "http:" &&
          isLocalListenerHost(currentParsed) &&
          nextUrl.origin !== currentParsed.origin &&
          !isLoopbackHost(nextUrl)
        ) {
          throw new Error(
            "refused loopback-HTTP redirect to non-loopback HTTP host",
          );
        }
        currentUrl = nextUrl.toString();
      }
    } catch (e) {
      if (timedOut === null) finish(Status.Error, e?.message ?? String(e));
      return;
    }
    if (!live()) {
      resp.body?.cancel().catch(() => {});
      return;
    }
    respBody = resp.body ?? null;
    const head = {
      status: resp.status,
      url: resp.url ?? "",
      headers: [...resp.headers],
    };
    this.complete(op, Status.Data, JSON.stringify(head));

    const waitCredit = () =>
      new Promise((resolve) => {
        if (!live() || entry.credits > 0) return resolve();
        entry.wake = () => {
          entry.wake = null;
          resolve();
        };
      });

    try {
      if (respBody) {
        reader = respBody.getReader();
        for (;;) {
          if (entry.credits <= 0) await waitCredit();
          if (!live()) {
            reader.cancel().catch(() => {});
            return;
          }
          entry.credits--;
          const { value, done } = await reader.read();
          if (done) break;
          if (!live()) {
            reader.cancel().catch(() => {});
            return;
          }
          if (value.length > 0) {
            this.complete(op, Status.Data, value);
          } else {
            // Empty chunk doesn't deliver a message to Rust; restore credit.
            entry.credits++;
          }
        }
      } else {
        // Wait for the consumer to pull (or abort) before delivering End so
        // response-head-only callers that drop the response don't receive an
        // unrequested body completion.
        if (entry.credits <= 0) await waitCredit();
        if (!live()) return;
      }
      finish(Status.End);
    } catch (e) {
      if (timedOut === null) finish(Status.Error, e?.message ?? String(e));
    }
  }

  // ── Thin Host-Delegated Filesystem ─────────────────────────────────────

  async #fsStart(op, kind, req) {
    let cancelled = false;
    const controller = new AbortController();
    const entry = {
      kind: "fs",
      abort() {
        cancelled = true;
        controller.abort();
      },
    };
    this.#ops.set(op, entry);
    const live = () => !cancelled && this.#ops.get(op) === entry;
    try {
      const result = await this.#fs.exec(kind, req, controller.signal);
      if (!live()) {
        if ((kind === FsOp.OPEN || kind === FsOp.LOCK) && result && result.byteLength >= 4) {
          const h = new DataView(result.buffer, result.byteOffset, result.byteLength).getUint32(
            0,
            true,
          );
          this.#fs.closeHandle?.(h);
        }
        return;
      }
      this.#ops.delete(op);
      this.complete(op, Status.End, result ?? new Uint8Array(0));
    } catch (e) {
      if (!live()) return;
      this.#ops.delete(op);
      const code = typeof e?.code === "number" ? e.code : FsErr.OTHER;
      const msg = e?.message ?? String(e);
      this.complete(op, Status.Error, encodeFsError(code, msg));
    }
  }

  // ── WebSockets (O(1) ring buffer + Blob/close ordering fix) ────────────

  #wsOpen(op, req) {
    let spec;
    try {
      spec = JSON.parse(decoder.decode(req));
    } catch (e) {
      this.#deferComplete(op, Status.Error, `invalid WebSocket open request: ${e.message}`);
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
      entry.timers = [];
      this.complete(op, status, data);
    };
    if (headers.length > 0 && !this.#wsHeaders) {
      queueMicrotask(() =>
        finish(Status.Error, "this host's WebSocket cannot send request headers"),
      );
      return;
    }
    let ws;
    try {
      ws =
        headers.length > 0
          ? new this.#WebSocket(spec.url, { headers })
          : new this.#WebSocket(spec.url);
      ws.binaryType = "arraybuffer";
    } catch (e) {
      queueMicrotask(() => finish(Status.Error, e?.message ?? String(e)));
      return;
    }
    const sock = { ws, queue: new WsQueue(), recvQueue: [], ended: false, released: false, tail: null };
    const abandon = () => {
      sock.released = true;
      for (const cancel of entry.timers) cancel();
      entry.timers = [];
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
      finish(Status.End, fsCodec.encodeU32(id));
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
      if (ArrayBuffer.isView(d)) {
        return tagged(2, new Uint8Array(d.buffer, d.byteOffset, d.byteLength));
      }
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
    const p = (sock.tail ?? Promise.resolve())
      .then(async () => enqueue(encode(isBlob ? await data.arrayBuffer() : data)))
      .catch(() => {
        if (sock.ended && sock.queue.peekLast()?.[0] === 3) return;
        sock.ended = true;
        enqueue(tagged(3, [0xee, 0x03, 0]));
      });
    sock.tail = p;
    p.finally(() => sock.tail === p && (sock.tail = null));
  }

  #wsDeliver(sock) {
    while (sock.recvQueue.length > 0 && sock.queue.length > 0) {
      const op = sock.recvQueue.shift();
      this.#ops.delete(op);
      // Keep the close event (tag 3) at the head so every subsequent recv sees it.
      // Checking `head[0] === 3` (not `sock.ended && length === 1`) guarantees a
      // Blob message decoded ahead of close is NEVER mistakenly treated as close.
      const head = sock.queue.peek();
      const item = head[0] === 3 ? head : sock.queue.shift();
      this.complete(op, Status.End, item);
    }
  }

  #wsDispose(sock) {
    sock.released = true;
    sock.queue.clear();
    for (const op of sock.recvQueue) this.#ops.delete(op);
    sock.recvQueue.length = 0;
    if (sock.ws.readyState <= 1) {
      try {
        sock.ws.close();
      } catch {
        // Already closing.
      }
    }
  }

  #deferComplete(op, status, data) {
    const entry = { kind: "deferred" };
    this.#ops.set(op, entry);
    queueMicrotask(() => {
      if (this.#ops.get(op) !== entry) return;
      this.#ops.delete(op);
      this.complete(op, status, data);
    });
  }

  // ── Driver (macrotask yield fairness + full trap protection) ───────────

  #kick() {
    // Do not preempt an explicit macrotask yield with a microtask.
    if (this.#tickQueued || this.#yieldPending || this.#closed) return;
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
    try {
      this.#pollCalls();
    } catch (e) {
      this.#failAll(e);
      return;
    }
    if (this.#closed) return;
    if (rc === 1) {
      this.#yieldPending = true;
      nextMacrotask(() => {
        this.#yieldPending = false;
        this.#tick();
      });
      return;
    }
    const deadline = this.#view().getBigInt64(this.#scratch + 8, true);
    if (deadline >= 0n) {
      const delayMs = Math.max(0, Number(deadline - nowNs()) / 1e6);
      this.#deadlineTimer = longTimeout(delayMs, () => {
        this.#deadlineTimer = null;
        this.#tick();
      });
    } else if (
      this.#detectDeadlocks &&
      this.#calls.size > 0 &&
      this.#ops.size === 0 &&
      !this.#deadlockCheckQueued
    ) {
      this.#deadlockCheckQueued = true;
      queueMicrotask(() => {
        this.#deadlockCheckQueued = false;
        if (
          this.#closed ||
          this.#tickQueued ||
          this.#yieldPending ||
          this.#tickRunning ||
          this.#deadlineTimer !== null ||
          this.#ops.size > 0 ||
          this.#calls.size === 0
        ) {
          return;
        }
        const outcome = {
          status: "failed",
          kind: "deadlock",
          message:
            "deadlock: all BAML tasks are blocked with no pending timers or host operations",
          context: null,
          exit_code: 1,
        };
        this.#stdoutSink.flush();
        this.#stderrSink.flush();
        const pending = [...this.#calls.values()];
        this.#calls.clear();
        for (const c of pending) c.resolve(outcome);
        // Retire the deadlocked runtime so abandoned Rust calls/pins cannot leak
        // across later invocations.
        this.close();
      });
    }
  }

  #failAll(err) {
    const e = err instanceof BamlOutOfMemory ? err : this.#trapError(err);
    this.#closed = true;
    this.#stdoutSink.flush();
    this.#stderrSink.flush();
    for (const [, c] of this.#calls) c.reject(e);
    this.#calls.clear();
    this.close();
  }

  #pollCalls() {
    for (const [handle, c] of [...this.#calls]) {
      const rc = this.#exports.baml_wasm_poll(handle >>> 0, this.#scratch);
      if (rc === 0) continue;
      this.#calls.delete(handle);
      this.#stdoutSink.flush();
      this.#stderrSink.flush();
      if (rc === -4) {
        this.#exports.baml_wasm_discard?.(handle >>> 0);
        c.reject(
          new BamlOutOfMemory(
            "out of memory: failed to allocate response buffer. Raise it with the `maxHeapBytes` option.",
          ),
        );
        continue;
      }
      if (rc !== 1) {
        this.#exports.baml_wasm_discard?.(handle >>> 0);
        c.reject(new Error(`baml_wasm_poll failed with code ${rc}`));
        continue;
      }
      c.resolve(JSON.parse(decoder.decode(this.#takeResult())));
    }
  }

  // ── Calls ──────────────────────────────────────────────────────────────

  callRaw(name, args = {}, { cli = false, packed = false } = {}) {
    if (this.#closed) return Promise.reject(new Error("the runtime is closed"));
    let handle;
    try {
      const [np, nl] = this.#put(name);
      let ap = 0;
      let al = 0;
      try {
        let normalizedArgs = args;
        if (Array.isArray(args)) {
          // Preserve explicit `null` for nullable parameters while trimming
          // trailing omitted `undefined` slots so defaulted parameters take
          // their BAML defaults instead of being JSON-encoded as `null`.
          let end = args.length;
          while (end > 0 && args[end - 1] === undefined) end--;
          if (end !== args.length) normalizedArgs = args.slice(0, end);
        }
        const jsonArgs =
          typeof normalizedArgs === "string"
            ? normalizedArgs
            : stringifyJsonWithBigInts(normalizedArgs);
        [ap, al] = this.#put(jsonArgs);
        handle = this.#exports.baml_wasm_call(np, nl, ap, al, packed ? 2 : cli ? 1 : 0) >>> 0;
      } finally {
        this.#free(np, nl);
        this.#free(ap, al);
      }
      if (handle === 0) {
        return Promise.reject(new Error(this.#lastError("baml_wasm_call failed")));
      }
    } catch (e) {
      this.#failAll(e);
      return Promise.reject(e instanceof BamlOutOfMemory ? e : this.#trapError(e));
    }
    const p = new Promise((resolve, reject) => this.#calls.set(handle, { resolve, reject }));
    this.#kick();
    return p;
  }

  async call(name, args = {}, options = {}) {
    const outcome = await this.callRaw(name, args, options);
    if (outcome.status === "returned") return parseJsonPreservingBigInts(outcome.json);
    throw new BamlError(outcome);
  }

  #pumpCloseCleanup(remainingTurns = 16) {
    if (!this.#exports || typeof this.#exports.baml_wasm_close !== "function") return;
    let more = 0;
    try {
      more = this.#exports.baml_wasm_close() | 0;
    } catch {
      return;
    }
    // Bound cleanup turns and unref the timer so a non-terminating static
    // initializer (`ProgramInit`) cannot loop forever or keep Node.js alive.
    if (more === 1 && remainingTurns > 1 && !this.#closeCleanupPending) {
      this.#closeCleanupPending = true;
      const timer = setTimeout(() => {
        this.#closeCleanupPending = false;
        this.#pumpCloseCleanup(remainingTurns - 1);
      }, 0);
      timer?.unref?.();
    }
  }

  close() {
    this.#closed = true;
    this.#stdoutSink.flush();
    this.#stderrSink.flush();
    for (const sock of this.#sockets.values()) this.#wsDispose(sock);
    this.#sockets.clear();
    if (this.#deadlineTimer !== null) this.#deadlineTimer();
    this.#deadlineTimer = null;
    for (const [, entry] of this.#ops) {
      entry.abort?.();
      for (const cancel of entry.timers ?? []) cancel();
    }
    this.#ops.clear();
    this.#pumpCloseCleanup();
    const pending = [...this.#calls.values()];
    this.#calls.clear();
    for (const c of pending) {
      c.reject(new Error("the runtime is closed"));
    }
  }
}

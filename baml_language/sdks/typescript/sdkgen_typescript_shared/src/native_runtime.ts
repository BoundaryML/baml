// Runtime of a BAML SDK generated with `backend = "native"`: the SDK calls a
// BAML program compiled to a shared library (`baml pack --native --shared`)
// through its `baml_lib_*` C functions (`_baml_ffi.ts`). This file loads the
// library, runs calls, watches the library's wake descriptor from the event
// loop, maps host cancellation (`AbortSignal`) and timeouts to the library,
// and turns call statuses into the errors the default back end throws. The
// same file for every program.
//
// It also exports, under the names the generated tree imports, what the
// bridge runtime (`@boundaryml/baml-bridge`) gives SDKs of the default back
// end; handle types (files, streams, media...) are placeholders that throw.

import * as net from "node:net";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

import { loadLibrary, type NativeLib } from "./_baml_ffi.js";
import {
  BamlAbortError,
  BamlCancelledError,
  BamlError,
  BamlPanic,
  BamlRefusedError,
  BamlTimeoutError,
  NativeUnavailableError,
  Reader,
  classNameOf,
  decAny,
  registry,
  unavailable,
} from "./_baml_rt.js";

export {
  BamlAbortError,
  BamlCancelledError,
  BamlError,
  BamlInvalidArgumentError,
  BamlPanic,
  BamlRefusedError,
  BamlTimeoutError,
  NativeObject,
  NativeUnavailableError,
} from "./_baml_rt.js";

/** What `_baml_codecs.ts` (generated) hands the runtime when it loads. The
 * codecs import this module, not the other way round, so the generated tree
 * has no import cycle through the runtime. */
export interface Codecs {
  FUNCS: readonly string[];
  FUNC_ARITY: readonly number[];
  WHY: Readonly<Record<string, string>>;
  SITES: string;
  SHAPES: string;
  UNION_OCCURRENCES: number;
  bindClasses(st: State, byName: Map<string, any>): void;
  bindUnions(perms: (number[] | null)[]): void;
}

let codecs: Codecs | null = null;

export function registerCodecs(c: Codecs): void {
  codecs = c;
}

// ---------------------------------------------------------------------------
// Names the generated tree imports
// ---------------------------------------------------------------------------

export type BamlType = unknown;
export type BamlTypeToken = unknown;
export type BamlHandle = unknown;

/** The binding of a function the native library cannot run (an LLM function,
 * a stream, a method, a handle type): calling it throws, with the reason. */
export function defineFunction(fqn: string, ..._rest: unknown[]): any {
  return (..._args: unknown[]) => {
    const why = codecs?.WHY[fqn];
    throw new NativeUnavailableError(
      `\`${fqn}\` is not available on the native back end${why ? `: ${why}` : ""}`,
    );
  };
}

export function defineInstanceFunction(fqn: string, ...rest: unknown[]): any {
  return defineFunction(fqn, ...rest);
}

class Placeholder {
  constructor(..._args: unknown[]) {
    unavailable(new.target.name);
  }
}

/** Media values need handles, which the native library does not have yet. */
class MediaPlaceholder extends Placeholder {
  static fromUrl(..._args: unknown[]): never {
    return unavailable(`${this.name}.fromUrl`);
  }
  static fromBase64(..._args: unknown[]): never {
    return unavailable(`${this.name}.fromBase64`);
  }
  static fromFile(..._args: unknown[]): never {
    return unavailable(`${this.name}.fromFile`);
  }
}

// Classes, not values: the generated tree uses these names as types too.
export class BamlReference extends Placeholder {}
export class BamlImage extends MediaPlaceholder {}
export class BamlAudio extends MediaPlaceholder {}
export class BamlPdf extends MediaPlaceholder {}
export class BamlVideo extends MediaPlaceholder {}
export class BamlPrompt extends Placeholder {}
export class BamlStream<_N = unknown, _Y = unknown, _F = unknown> extends Placeholder {}
export class BamlFunctionSpec<_O = unknown> extends Placeholder {}
export class BamlTypeMap extends Placeholder {}
export class reflectType extends Placeholder {}
export class TraceUsageError extends Error {}
export const registerCapture = (..._args: unknown[]): void => undefined;
export const captureFor = (..._args: unknown[]): undefined => undefined;
/** Tracing is not wired to the native library: returns the body as is. */
export function _instrument(a: unknown, b?: unknown): any {
  return typeof a === "function" ? a : b;
}
export const _currentTraceContext = (): never => unavailable("trace.current_context");
export const _currentTraceContextAsync = async (): Promise<never> => unavailable("trace.current_context");
export const _currentExecutionContext = (): never => unavailable("execution contexts");
export const _withExecutionContext = (): never => unavailable("execution contexts");
export const _currentCancelToken = (): null => null;
export const _invoke = (): never => unavailable("experimental.invoke");
export const _invokeSync = (): never => unavailable("experimental.invoke_sync");

// ---------------------------------------------------------------------------
// The library
// ---------------------------------------------------------------------------

const RETURNED = 0;
const THREW = 1;
const PANICKED = 2;
const EXITED = 3;
const CANCELLED = 4;
const TIMED_OUT = 5;
const REFUSED = 6;
const OK = 0;
const TOO_SMALL = 1;
const EMPTY = 2;
const ALREADY = 3;
const EVENT_FINISHED = 1;
/** The byte format this runtime reads (`"format"` in describe). */
const FORMAT = 2;

const OUT_CAP = 4096;

type Pending = {
  resolve: (r: [number, Buffer]) => void;
  reject: (e: unknown) => void;
};

/** Throws on an option key the function does not declare. */
export function checkOptions(opts: object, keys: readonly string[], fqn: string): void {
  for (const k of Object.keys(opts)) {
    if (k !== "$baml" && k !== "$types" && !keys.includes(k)) {
      throw new TypeError(`${fqn}: unknown option \`${k}\``);
    }
  }
}

/** Options a call reads from `$baml`. */
export interface CallOptions {
  readonly timeoutMs?: number | null;
  readonly signal?: AbortSignal | null;
  readonly [key: string]: unknown;
}

export class State {
  readonly lib: NativeLib;
  readonly path: string;
  readonly describe: any;
  readonly fids: number[] = [];
  readonly why: string[] = [];
  /** Per generated function: may it wait (sleep, I/O, await)? */
  readonly mayWait: boolean[] = [];
  private out = Buffer.alloc(OUT_CAP);
  private res = Buffer.alloc(24);
  private ev = Buffer.alloc(24);
  private evbuf = Buffer.alloc(OUT_CAP);
  private readonly pending = new Map<number, Pending>();
  private socket: net.Socket | null = null;

  constructor(libPath: string, workers: number, maxCalls: number) {
    this.path = libPath;
    this.lib = loadLibrary(libPath);
    const cfg = Buffer.alloc(12);
    cfg.writeUInt32LE(12, 0);
    cfg.writeUInt32LE(workers, 4);
    cfg.writeUInt32LE(maxCalls, 8);
    const err = Buffer.alloc(4096);
    const errLen = Buffer.alloc(8);
    const rc = this.lib.init(cfg, err, errLen);
    if (rc === ALREADY) {
      // Another SDK in this process loaded the same library file (dlopen hands
      // back the same instance). Two pumps on one wake pipe would take each
      // other's events, so refuse.
      throw new Error(
        `the BAML library ${libPath} is already loaded in this process by another SDK; load each library file from one generated package only`,
      );
    }
    if (rc !== OK) {
      const n = Math.min(errLen.readUInt32LE(0), err.length);
      throw new Error(`BAML library ${libPath} failed to start (${rc}): ${err.toString("utf8", 0, n)}`);
    }
    const size = this.lib.describe(null, 0);
    const doc = Buffer.alloc(size);
    this.lib.describe(doc, size);
    this.describe = JSON.parse(doc.toString("utf8"));
    if (this.describe.format !== FORMAT) {
      throw new Error(
        `the BAML library ${libPath} uses byte format ${this.describe.format}; this SDK reads format ${FORMAT}: regenerate the SDK with the matching BAML`,
      );
    }
    this.bind();
  }

  // -- binding the generated codecs to this build of the library -------------

  private bind(): void {
    const c = codecs;
    if (c === null) throw new Error("the SDK's codecs did not load (_baml_c.js)");
    const funcs = new Map<string, any>();
    for (const f of this.describe.functions) funcs.set(f.name, f);
    c.FUNCS.forEach((name: string, i: number) => {
      const f = funcs.get(name);
      if (f === undefined) {
        this.fids.push(-1);
        this.why.push(`the library ${path.basename(this.path)} does not export it`);
      } else if (f.params.length !== c.FUNC_ARITY[i]) {
        this.fids.push(-1);
        this.why.push("the library's signature differs from the SDK's (stale library?)");
      } else {
        this.fids.push(f.id);
        this.why.push("");
      }
      this.mayWait.push(f === undefined || f.may_wait !== false);
    });
    registry.types = this.describe.types;
    const byName = new Map<string, any>();
    for (const t of this.describe.types) byName.set(t.qualified_name, t);
    this.checkShapes(JSON.parse(c.SHAPES), funcs, byName);
    c.bindClasses(this, byName);
    const perms: (number[] | null)[] = new Array(c.UNION_OCCURRENCES).fill(null);
    for (const [owner, shape] of JSON.parse(c.SITES)) {
      let t: any;
      if (owner[0] === "r") t = funcs.get(owner[1])?.returns;
      else t = byName.get(owner[1])?.fields?.[owner[2]]?.type;
      if (t !== undefined) this.walk(shape, t, perms);
    }
    c.bindUnions(perms);
  }

  /** A library packed from another version of the program must not give
   * wrong values: every class and function the SDK knows is compared, type
   * by type, with describe; any difference fails the load. */
  private checkShapes(shapes: any, funcs: Map<string, any>, byName: Map<string, any>): void {
    const bad: string[] = [];
    for (const [qn, keys] of shapes.classes) {
      const t = byName.get(qn);
      if (t === undefined) continue;
      const got = (t.fields ?? []).map((f: any) => this.checkKey(f.type));
      if (t.kind !== "class" || got.join("\u0000") !== keys.join("\u0000")) {
        bad.push(`class ${qn}: library [${got}], SDK [${keys}]`);
      }
    }
    for (const [name, params, ret] of shapes.functions) {
      const f = funcs.get(name);
      if (f === undefined) continue;
      const got = f.params.map((p: any) => this.checkKey(p.type));
      const gotRet = this.checkKey(f.returns);
      if (got.join("\u0000") !== params.join("\u0000") || gotRet !== ret) {
        bad.push(`function ${name}: library [${got}] -> ${gotRet}, SDK [${params}] -> ${ret}`);
      }
    }
    if (bad.length > 0) {
      throw new Error(
        `the BAML library ${this.path} was built from another version of the program than this SDK (regenerate the SDK or repack the library):\n  ${bad.slice(0, 20).join("\n  ")}`,
      );
    }
  }

  /** `NTy::check_key` from a describe type: full depth, literal values,
   * sorted union members. */
  private checkKey(t: any): string {
    switch (t.kind) {
      case "optional":
        return `opt(${this.checkKey(t.of)})`;
      case "list":
        return `list(${this.checkKey(t.of)})`;
      case "map":
        return `map(${this.checkKey(t.key)},${this.checkKey(t.value)})`;
      case "tuple":
        return `tuple(${t.items.map((x: any) => this.checkKey(x)).join(",")})`;
      case "union":
        return `union(${t.members.map((x: any) => this.checkKey(x)).sort().join("|")})`;
      case "never":
        return "null";
    }
    return this.key(t, 0);
  }

  checkClass(byName: Map<string, any>, qn: string, fields: string[]): number | null {
    const t = byName.get(qn);
    if (t === undefined) return null;
    const got = (t.fields ?? []).map((f: any) => f.name);
    if (t.kind !== "class" || got.join("\u0000") !== fields.join("\u0000")) {
      throw new Error(
        `the BAML library ${this.path} does not match this SDK: class ${qn} has fields [${got}] in the library and [${fields}] in the SDK; regenerate or rebuild`,
      );
    }
    return t.id;
  }

  checkEnum(byName: Map<string, any>, qn: string, variants: string[]): number | null {
    const t = byName.get(qn);
    if (t === undefined) return null;
    const got = t.variants ?? [];
    if (t.kind !== "enum" || got.join("\u0000") !== variants.join("\u0000")) {
      throw new Error(
        `the BAML library ${this.path} does not match this SDK: enum ${qn} has variants [${got}] in the library and [${variants}] in the SDK; regenerate or rebuild`,
      );
    }
    return t.id;
  }

  private walk(shape: any, t: any, perms: (number[] | null)[]): void {
    if (!shape) return;
    const k = shape[0];
    const kind = t.kind;
    if ((k === "o" && kind === "optional") || (k === "l" && kind === "list")) {
      this.walk(shape[1], t.of, perms);
    } else if (k === "m" && kind === "map") {
      this.walk(shape[1], t.key, perms);
      this.walk(shape[2], t.value, perms);
    } else if (k === "t" && kind === "tuple") {
      shape[1].forEach((s: any, i: number) => this.walk(s, t.items[i], perms));
    } else if (k === "u" && kind === "union") {
      const [, uid, keys, members] = shape;
      const perm: number[] = [];
      const used = new Set<number>();
      for (const m of t.members) {
        const dk = this.key(m, 0);
        const g = keys.findIndex((gk: string, i: number) => gk === dk && !used.has(i));
        if (g < 0) return;
        used.add(g);
        perm.push(g);
      }
      if (perm.length !== keys.length) return;
      perms[uid] = perm;
      perm.forEach((g, d) => this.walk(members[g], t.members[d], perms));
    }
  }

  /** The structural key of a `describe` type, as the generator computes it
   * for a union member (`NTy::key`). */
  private key(t: any, depth: number): string {
    if (depth > 3) return "*";
    const d = depth + 1;
    switch (t.kind) {
      case "class":
      case "enum": {
        const qn = t.id !== null && t.id !== undefined ? this.describe.types[t.id].qualified_name : t.name;
        return `${t.kind}:${qn}`;
      }
      case "literal": {
        const v = t.value;
        if (typeof v === "number" && !Number.isInteger(v)) return "lit:float";
        return `lit:${JSON.stringify(v)}`;
      }
      case "optional":
        return `opt(${this.key(t.of, d)})`;
      case "list":
        return `list(${this.key(t.of, d)})`;
      case "map":
        return `map(${this.key(t.key, d)},${this.key(t.value, d)})`;
      case "tuple":
        return `tuple(${t.items.map((x: any) => this.key(x, d)).join(",")})`;
      case "union":
        return `union(${t.members.map((x: any) => this.key(x, d)).join("|")})`;
      case "interface":
        return "unknown";
    }
    return t.kind;
  }

  // -- calls -------------------------------------------------------------------

  private fid(fi: number, fqn: string): number {
    const fid = this.fids[fi];
    if (fid < 0) {
      throw new NativeUnavailableError(`\`${fqn}\` is not available on the native back end: ${this.why[fi]}`);
    }
    return fid;
  }

  /** Runs a call on this thread. The result is read straight from the shared
   * output buffer, before any other call can reuse it. */
  callSync(fi: number, args: Uint8Array, opts: CallOptions | null | undefined, fqn: string): Reader {
    const fid = this.fid(fi, fqn);
    if (opts) {
      checkControls(opts);
      if (opts.signal?.aborted) throw abortError("aborted before the call started");
      if (opts.timeoutMs !== null && opts.timeoutMs !== undefined) {
        return this.callSyncTimeout(fid, args, checkTimeout(opts.timeoutMs), fqn);
      }
    }
    const res = this.res;
    const rc = this.lib.callSync(0, fid, args, args.length, 0, this.out, OUT_CAP, res);
    const status = res.readUInt32LE(8);
    const n = res.readUInt32LE(16) + res.readUInt32LE(20) * 4294967296;
    let data: Buffer;
    if (rc === OK) {
      data = this.out.subarray(0, n);
    } else if (rc === TOO_SMALL) {
      data = Buffer.alloc(n);
      const call = res.readUInt32LE(0) + res.readUInt32LE(4) * 4294967296;
      this.lib.take(call, data, n, null);
    } else {
      throw new Error(`baml_lib_call_sync failed (${rc})`);
    }
    if (status !== RETURNED) throwStatus(status, data, fqn);
    return new Reader(data);
  }

  /** A sync call with a timeout: started async, then this thread drains the
   * library's events until its own arrives or the time is up. */
  private callSyncTimeout(fid: number, args: Uint8Array, timeoutMs: number, fqn: string): Reader {
    const cid = this.start(fid, args);
    let result: [number, Buffer] | null = null;
    let failure: unknown = null;
    this.pending.set(cid, { resolve: (r) => (result = r), reject: (e) => (failure = e) });
    const deadline = Date.now() + timeoutMs;
    const sleeper = new Int32Array(new SharedArrayBuffer(4));
    while (result === null) {
      this.drain();
      if (failure !== null) throw failure;
      if (result !== null) break;
      if (Date.now() >= deadline) {
        this.pending.delete(cid);
        this.lib.cancel(cid);
        throw new BamlTimeoutError(`timed out after ${timeoutMs} ms`);
      }
      Atomics.wait(sleeper, 0, 0, 1);
    }
    const [status, data] = result as [number, Buffer];
    if (status !== RETURNED) throwStatus(status, data, fqn);
    return new Reader(data);
  }

  private broken: string | null = null;

  /** The event pump cannot go on: fail every waiting call, and every later
   * call at once, instead of letting them hang. */
  private failAll(why: string): void {
    this.broken = why;
    const pending = [...this.pending.values()];
    this.pending.clear();
    for (const p of pending) p.reject(new Error(`the BAML library's event pump stopped: ${why}`));
    this.socket?.unref();
  }

  private start(fid: number, args: Uint8Array): number {
    if (this.broken !== null) throw new Error(`the BAML library's event pump stopped: ${this.broken}`);
    const cid = this.lib.call(0, fid, args, args.length, 0);
    if (cid === 0) throw new Error("the BAML library is not initialized");
    return cid;
  }

  async callAsync(fi: number, args: Uint8Array, opts: CallOptions | null | undefined, fqn: string): Promise<Reader> {
    const fid = this.fid(fi, fqn);
    if (opts) checkControls(opts);
    if (!this.mayWait[fi] && (opts?.timeoutMs ?? null) === null) {
      // A function that never waits (`may_wait` false in describe) finishes
      // on the calling thread: run it inline instead of a round trip
      // through a library worker and the wake pipe (no cancellation point
      // exists to miss: such code is not cancellable anyway).
      if (opts?.signal?.aborted) throw abortError("aborted before the call started");
      return this.callSync(fi, args, null, fqn);
    }
    const signal = opts?.signal ?? null;
    if (signal?.aborted) throw abortError("aborted before the call started");
    const timeoutMs = opts?.timeoutMs ?? null;
    if (timeoutMs !== null) checkTimeout(timeoutMs);
    this.watch();
    const cid = this.start(fid, args);
    let timer: ReturnType<typeof setTimeout> | null = null;
    let onAbort: (() => void) | null = null;
    const done = new Promise<[number, Buffer]>((resolve, reject) => {
      this.pending.set(cid, { resolve, reject });
      if (timeoutMs !== null) {
        timer = setTimeout(() => {
          if (this.pending.delete(cid)) {
            this.lib.cancel(cid);
            reject(new BamlTimeoutError(`timed out after ${timeoutMs} ms`));
            this.unwatchIfIdle();
          }
        }, timeoutMs);
      }
      if (signal !== null) {
        // Host cancellation: ask the library to stop the call where it next
        // waits. Its late event finds no waiter and is dropped.
        onAbort = () => {
          if (this.pending.delete(cid)) {
            this.lib.cancel(cid);
            reject(abortError("aborted"));
            this.unwatchIfIdle();
          }
        };
        signal.addEventListener("abort", onAbort, { once: true });
      }
    });
    try {
      const [status, data] = await done;
      if (status !== RETURNED) throwStatus(status, data, fqn);
      return new Reader(data);
    } finally {
      if (timer !== null) clearTimeout(timer);
      if (onAbort !== null) signal!.removeEventListener("abort", onAbort);
    }
  }

  /** Watches the wake descriptor while calls are pending: a `net.Socket` on
   * the library's pipe. Its `data` event fires when the library signals an
   * event (the byte it reads is only a wake-up; `baml_lib_next_event` drains
   * the queue). The socket is unref'd while no call is pending, so an idle
   * SDK does not keep the process alive. */
  private watch(): void {
    if (this.socket === null) {
      const socket = new net.Socket({ fd: this.lib.wakeFd(), readable: true, writable: false });
      socket.on("data", () => this.drain());
      socket.on("error", (e) => this.failAll(`wake pipe: ${String(e)}`));
      socket.on("close", () => this.failAll("wake pipe closed"));
      this.socket = socket;
    }
    if (this.pending.size === 0) this.socket.ref();
  }

  private unwatchIfIdle(): void {
    if (this.pending.size === 0) this.socket?.unref();
  }

  /** Pops every queued event and settles its call. */
  drain(): void {
    try {
      this.drainEvents();
    } catch (e) {
      this.failAll(String(e));
    }
  }

  private drainEvents(): void {
    const ev = this.ev;
    for (;;) {
      const rc = this.lib.nextEvent(ev, this.evbuf, this.evbuf.length);
      if (rc === EMPTY) break;
      const n = ev.readUInt32LE(16) + ev.readUInt32LE(20) * 4294967296;
      if (rc === TOO_SMALL) {
        this.evbuf = Buffer.alloc(Math.max(n, this.evbuf.length * 2));
        continue;
      }
      if (rc !== OK) {
        this.failAll(`baml_lib_next_event returned ${rc}`);
        return;
      }
      // A kind this runtime does not know (partial results, later) is skipped.
      if (ev.readUInt32LE(8) !== EVENT_FINISHED) continue;
      const cid = ev.readUInt32LE(0) + ev.readUInt32LE(4) * 4294967296;
      const waiter = this.pending.get(cid);
      if (waiter === undefined) continue;
      this.pending.delete(cid);
      waiter.resolve([ev.readUInt32LE(12), Buffer.from(this.evbuf.subarray(0, n))]);
    }
    this.unwatchIfIdle();
  }
}

function abortError(message: string): BamlAbortError {
  return new BamlAbortError(message, { reason: new BamlCancelledError("cancelled") });
}

const CONTROLS = new Set(["trace", "cancel", "timeoutMs", "signal"]);

/** `$baml` controls: `timeoutMs` and `signal` are honoured; `trace` is
 * accepted and ignored (tracing is not wired to the native library); a
 * `cancel` token needs handles, which the library does not have yet. */
function checkControls(opts: CallOptions): void {
  for (const k of Object.keys(opts)) {
    if (!CONTROLS.has(k)) throw new TypeError(`unknown $baml control \`${k}\``);
  }
  if (opts.cancel !== null && opts.cancel !== undefined) {
    unavailable("`$baml.cancel` (cancel tokens are handles)");
  }
  if (opts.signal !== null && opts.signal !== undefined && !(opts.signal instanceof AbortSignal)) {
    throw new TypeError("$baml.signal must be an AbortSignal");
  }
}

function checkTimeout(timeoutMs: unknown): number {
  if (typeof timeoutMs !== "number" || !Number.isInteger(timeoutMs) || timeoutMs < 0 || timeoutMs > 2147483647) {
    throw new RangeError("timeoutMs must be an integer in 0…2147483647");
  }
  return timeoutMs;
}

/** Turns a finished call's status into the error the default back end throws. */
function throwStatus(status: number, data: Buffer, fqn: string): never {
  switch (status) {
    case THREW: {
      const value = decAny(new Reader(data));
      const className = classNameOf(value);
      throw new BamlError(`${className ?? typeof value}: ${describeThrown(value)}`, { value, className });
    }
    case PANICKED: {
      const value = decAny(new Reader(data));
      const className = classNameOf(value);
      throw new BamlPanic(`${className ?? "panic"}: ${describeThrown(value)}`, { value, className });
    }
    case CANCELLED:
      throw new BamlCancelledError("cancelled");
    case TIMED_OUT:
      throw new BamlTimeoutError("timed out");
    case EXITED: {
      // As the default back end: a code that does not fit an i32 exits 1.
      const code = new Reader(data).i64();
      process.exit(code >= -2147483648 && code <= 2147483647 ? code : 1);
    }
    case REFUSED:
      throw new BamlRefusedError(`${fqn}: ${data.toString("utf8")}`, { value: data.toString("utf8") });
  }
  throw new Error(`${fqn}: unknown call status ${status}`);
}

function describeThrown(value: unknown): string {
  try {
    return typeof value === "string" ? value : JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

let state: State | null = null;
let options = { path: null as string | null, workers: 0, maxCalls: 0 };

function defaultLibraryPath(): string {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const ext = process.platform === "darwin" ? "dylib" : process.platform === "win32" ? "dll" : "so";
  return path.join(here, `baml_program.${ext}`);
}

/** Loads the program's library. Optional: the first call loads it with the
 * defaults. `path` defaults to `$BAML_NATIVE_LIBRARY`, else
 * `baml_program.<so|dylib|dll>` next to the generated package. `workers`
 * (0: one per core) and `maxCalls` (0: 16384) go to `baml_lib_init`. */
export function initNative(opts: { path?: string; workers?: number; maxCalls?: number } = {}): void {
  if (state !== null) throw new Error(`the BAML library is already loaded from ${state.path}`);
  options = { path: opts.path ?? null, workers: opts.workers ?? 0, maxCalls: opts.maxCalls ?? 0 };
  ensure();
}

/** Loads the library (once) and binds the codecs to it. */
export function ensure(): State {
  if (state === null) {
    const p = options.path ?? process.env.BAML_NATIVE_LIBRARY ?? defaultLibraryPath();
    state = new State(p, options.workers, options.maxCalls);
  }
  return state;
}


export function callSync(fi: number, args: Uint8Array, opts: CallOptions | null | undefined, fqn: string): Reader {
  return (state ?? ensure()).callSync(fi, args, opts, fqn);
}

export function callAsync(fi: number, args: Uint8Array, opts: CallOptions | null | undefined, fqn: string): Promise<Reader> {
  return (state ?? ensure()).callAsync(fi, args, opts, fqn);
}

// @ts-nocheck: runtime code, checked by the generator's tests; this keeps a
// project's stricter tsconfig flags from failing on it.
// Runtime of a BAML SDK generated with `backend = "native"`: the SDK calls a
// BAML program compiled to a shared library (`baml pack --native --shared`)
// through its `baml_lib_*` C functions (`_baml_ffi.ts`). This file loads the
// library, runs calls, watches the library's wake descriptor from the event
// loop, maps host cancellation (`AbortSignal`) and timeouts to the library,
// and turns call statuses into the errors the default back end throws. The
// same file for every program.
//
// Async calls always run on a library worker; their results come through
// the event pump, so the event loop never runs BAML code. `_sync` calls run
// on the calling thread.
//
// Timeouts (`$baml.timeoutMs`) end the wait, not the work: the call rejects
// on time and the library is asked to cancel it, which stops it where it
// next waits; code that only computes keeps running on a library worker
// until it ends.
//
// It also exports, under the names the generated tree imports, what the
// bridge runtime (`@boundaryml/baml-bridge`) gives SDKs of the default back
// end; handle types (files, streams, media...) are placeholders that throw.

import * as net from "node:net";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { isMainThread } from "node:worker_threads";

import { loadLibrary, OpenFailed, type NativeLib } from "./_baml_ffi.js";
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
  decAt,
  instanceByName,
  own,
  registry,
  resetDerived,
  unavailable,
} from "./_baml_rt.js";

export {
  BamlAbortError,
  BamlCancelledError,
  BamlClientError,
  BamlError,
  BamlInvalidArgumentError,
  BamlPanic,
  BamlRefusedError,
  BamlTimeoutError,
  NativeObject,
  NativeUnavailableError,
} from "./_baml_rt.js";
export { own } from "./_baml_rt.js";

/** What `_baml_codecs.ts` (generated) hands the runtime when it loads. The
 * codecs import this module, not the other way round, so the generated tree
 * has no import cycle through the runtime. */
export interface Codecs {
  FUNCS: readonly string[];
  FUNC_ARITY: readonly number[];
  WHY: Readonly<Record<string, string>>;
  SITES: string;
  SHAPES: string;
  OK: boolean[];
  UD: (((r: Reader) => any) | null)[];
  MEMBERS: ((r: Reader) => any)[][];
  bindClasses(st: State, byName: Map<string, any>): void;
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

function unavailableError(fqn: string): NativeUnavailableError {
  let why = codecs?.WHY[fqn];
  if (why === undefined && !fqn.startsWith("user.")) {
    why = "the native library exports the project's own functions only";
  }
  return new NativeUnavailableError(
    `\`${fqn}\` is not available on the native back end${why ? `: ${why}` : ""}`,
  );
}

/** The binding of a function the native library cannot run (an LLM function,
 * a stream, a method, a handle type): calling it throws, with the reason. An
 * async binding returns a rejected promise, as any other failure would. */
export function defineFunction(fqn: string, mode?: unknown, ..._rest: unknown[]): any {
  if (mode === "async") return async (..._args: unknown[]) => Promise.reject(unavailableError(fqn));
  return (..._args: unknown[]) => {
    throw unavailableError(fqn);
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
const FORMAT = 5;
const OUT_CAP = 4096;
const STALE =
  "the library was built from another version of the program (regenerate the SDK or repack the library): ";
const CANCELLED_CLASS = "baml.panics.Cancelled";

type Pending = {
  resolve: (r: [number, Buffer]) => void;
  reject: (e: unknown) => void;
};

/** Throws on an option key the function does not declare. */
export function checkOptions(opts: object, keys: readonly string[], fqn: string): void {
  if (typeof opts !== "object" || Array.isArray(opts)) {
    throw new TypeError(`${fqn}: options must be an object`);
  }
  for (const k of Object.keys(opts)) {
    if (k !== "$baml" && k !== "$types" && !keys.includes(k)) {
      throw new TypeError(`${fqn}: unknown optional argument \`${k}\``);
    }
  }
}

/** The `$baml` controls of one call, read once, before its arguments are
 * encoded: after the encode, no user code (a getter, a proxy trap) may run
 * before the bytes reach the library, since a nested call reuses the
 * writer. */
export interface Controls {
  readonly timeoutMs: number | null;
  readonly signal: AbortSignal | null;
}

/** `AbortSignal`'s own `aborted` getter: a subclass cannot run code here. */
const ABORTED = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted")!.get!;

/** Checks a call's options object and reads its `$baml` controls once. Runs
 * before the arguments are encoded. */
export function controls(opts: unknown, keys: readonly string[], fqn: string): Controls | null {
  if (opts === undefined) return null;
  // `null` is not an options object, as today.
  if (opts === null) throw new TypeError(`${fqn}: options must be an object`);
  checkOptions(opts as object, keys, fqn);
  const b = own(opts, "$baml");
  if (b === null || b === undefined) return null;
  if (typeof b !== "object" || Array.isArray(b)) throw new TypeError("$baml must be an object");
  for (const k of Object.keys(b)) {
    if (!CONTROLS.has(k)) throw new TypeError(`unknown $baml control \`${k}\``);
  }
  // Each control is read exactly once.
  const cancel = own(b, "cancel");
  const trace = own(b, "trace");
  const signal = own(b, "signal");
  const timeout = own(b, "timeoutMs");
  if (cancel !== null && cancel !== undefined) unavailable("`$baml.cancel` (cancel tokens are handles)");
  if (trace !== null && trace !== undefined) {
    throw new TypeError("$baml.trace must be a trace context (the native back end has none yet: trace.current_context is not available)");
  }
  if (signal !== null && signal !== undefined && !(signal instanceof AbortSignal)) {
    throw new TypeError("$baml.signal must be an AbortSignal");
  }
  const timeoutMs = timeout === null || timeout === undefined ? null : checkTimeout(timeout);
  if ((signal ?? null) === null && timeoutMs === null) return null;
  if (signal && ABORTED.call(signal)) throw abortError(fqn, "aborted before the call started");
  return { timeoutMs, signal: signal ?? null };
}

/** Options a call reads from `$baml`. */
export interface CallOptions {
  readonly timeoutMs?: number | null;
  readonly signal?: AbortSignal | null;
  readonly [key: string]: unknown;
}

class Mismatch extends Error {}

export class State {
  readonly lib: NativeLib;
  readonly path: string;
  readonly describe: any;
  readonly fids: number[] = [];
  /** An exported function's declared throws type, by function id. */
  readonly throwsByFid = new Map<number, any>();
  readonly why: string[] = [];
  /** Describe name of a class or enum whose shape differs -> what differs. */
  readonly bad = new Map<string, string>();
  broken: string | null = null;
  private out = Buffer.alloc(OUT_CAP);
  // `baml_lib_result` / `baml_lib_event`: 40 bytes since format 4.
  private res = Buffer.alloc(40);
  private ev = Buffer.alloc(40);
  private evbuf = Buffer.alloc(OUT_CAP);
  private readonly pending = new Map<number, Pending>();
  private socket: net.Socket | null = null;

  constructor(libPath: string, workers: number, maxCalls: number) {
    this.path = libPath;
    this.lib = loadLibrary(libPath, hereDir());
    const cfg = Buffer.alloc(12);
    cfg.writeUInt32LE(12, 0);
    cfg.writeUInt32LE(workers, 4);
    cfg.writeUInt32LE(maxCalls, 8);
    const err = Buffer.alloc(4096);
    const errLen = Buffer.alloc(8);
    const rc = this.lib.init(cfg, err, errLen);
    if (rc === ALREADY) {
      // The library has one instance per process (dlopen hands back the same
      // one): two pumps on its wake pipe would take each other's events.
      throw new Error(
        `the BAML library ${libPath} is already initialized in this process: by another generated package, ` +
          `by this package in another worker thread (each worker_threads thread loads its own copy of the SDK, ` +
          `and only one thread per process can use a library: call it from that thread), or by another host` +
          (isMainThread ? "" : " (this is a worker thread)"),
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

  /** A class, enum or function whose shape differs from the SDK's (a library
   * packed from another version of the program) is not used: the functions
   * that reach it throw, with what differs; the rest of the library works. */
  /** A class is bad when anything its fields reach is bad: an unchanged
   * class around a changed one would otherwise be read with the SDK's layout
   * of the inner one (thrown values, values through `unknown`). Then every
   * typed codec of a bad type is unregistered, so its values go by name. */
  private closeBad(): void {
    const types: any[] = this.describe.types;
    const reach = (t: any, out: Set<string>): void => {
      if (t === null || t === undefined) return;
      switch (t.kind) {
        case "class":
        case "enum": {
          const qn = types[t.id]?.qualified_name;
          if (qn !== undefined) out.add(qn);
          return;
        }
        case "optional":
        case "list":
          return reach(t.of, out);
        case "map":
          reach(t.key, out);
          return reach(t.value, out);
        case "tuple":
          for (const x of t.items ?? []) reach(x, out);
          return;
        case "union":
          for (const x of t.members ?? []) reach(x, out);
          return;
      }
    };
    const direct = new Map<string, Set<string>>();
    for (const t of types) {
      if (t.kind !== "class") continue;
      const out = new Set<string>();
      for (const f of t.fields ?? []) reach(f.type, out);
      direct.set(t.qualified_name, out);
    }
    for (let changed = true; changed; ) {
      changed = false;
      for (const [qn, refs] of direct) {
        if (this.bad.has(qn)) continue;
        for (const r of refs) {
          if (this.bad.has(r)) {
            this.bad.set(qn, `class ${qn} reaches ${r}, which differs: ${this.bad.get(r)}`);
            changed = true;
            break;
          }
        }
      }
    }
    registry.bad = new Set(this.bad.keys());
    for (const [cls, qn] of [...registry.classQn]) {
      if (this.bad.has(qn)) {
        registry.classQn.delete(cls);
        registry.sdClass.delete(cls);
      }
    }
    for (const t of types) {
      if (this.bad.has(t.qualified_name)) {
        registry.classDec.delete(t.id);
        registry.enumVals.delete(t.id);
      }
    }
  }

  private bind(): void {
    const c = codecs;
    if (c === null) throw new Error("the SDK's codecs did not load (_baml_codecs.js)");
    const funcs = new Map<string, any>();
    for (const f of this.describe.functions) {
      funcs.set(f.name, f);
      this.throwsByFid.set(f.id, f.throws);
    }
    if (c.FUNCS.length > 0 && !c.FUNCS.some((n) => funcs.has(n))) {
      throw new Error(
        `the BAML library ${this.path} was not built from this program: it exports none of the SDK's functions`,
      );
    }
    const index = new Map<string, number>();
    c.FUNCS.forEach((name, i) => {
      index.set(name, i);
      const f = funcs.get(name);
      if (f === undefined) {
        this.fids.push(-1);
        this.why.push(
          `the library ${path.basename(this.path)} does not export it (the pack left it out, or it did not compile natively)`,
        );
      } else if (f.params.length !== c.FUNC_ARITY[i]) {
        this.fids.push(-1);
        this.why.push(`${STALE}it takes ${f.params.length} parameters in the library, ${c.FUNC_ARITY[i]} in the SDK`);
      } else {
        this.fids.push(f.id);
        this.why.push("");
      }
    });
    registry.types = this.describe.types;
    resetDerived();
    const byName = new Map<string, any>();
    for (const t of this.describe.types) byName.set(t.qualified_name, t);
    const shapes = JSON.parse(c.SHAPES);
    for (const [qn, keys] of shapes.classes) {
      const t = byName.get(qn);
      if (t === undefined) continue;
      const got = (t.fields ?? []).map((f: any) => this.ckey(f.type));
      if (t.kind !== "class" || got.join("\u0000") !== keys.join("\u0000")) {
        this.bad.set(qn, `class ${qn} has fields [${got}] in the library and [${keys}] in the SDK`);
      }
    }
    c.bindClasses(this, byName);
    const badResults = new Map<string, string>();
    for (const [owner, shape] of JSON.parse(c.SITES)) {
      let t: any;
      if (owner[0] === "r") t = funcs.get(owner[1])?.returns;
      else t = byName.get(owner[1])?.fields?.[owner[2]]?.type;
      if (t === undefined) continue;
      try {
        this.walk(shape, t, c);
      } catch (e) {
        if (!(e instanceof Mismatch)) throw e;
        if (owner[0] === "r") badResults.set(owner[1], e.message);
        else if (!this.bad.has(owner[1])) this.bad.set(owner[1], `class ${owner[1]} field ${owner[2]}: ${e.message}`);
      }
    }
    this.closeBad();
    c.UD.forEach((ud, uid) => {
      if (ud === null) {
        c.UD[uid] = () => {
          throw new Error(`union occurrence ${uid}: the library does not describe its layout`);
        };
      }
    });
    for (const [name, pnames, pkeys, rkey, reach] of shapes.functions) {
      const f = funcs.get(name);
      const i = index.get(name);
      if (f === undefined || i === undefined || this.fids[i] < 0) continue;
      const gotNames = f.params.map((p: any) => p.name);
      const gotKeys = f.params.map((p: any) => this.ckey(p.type));
      const gotRet = this.ckey(f.returns);
      let why: string | undefined;
      if (gotNames.join("\u0000") !== pnames.join("\u0000")) {
        why = `its parameters are [${gotNames}] in the library and [${pnames}] in the SDK`;
      } else if (gotKeys.join("\u0000") !== pkeys.join("\u0000") || gotRet !== rkey) {
        why = `its signature is [${gotKeys}] -> ${gotRet} in the library and [${pkeys}] -> ${rkey} in the SDK`;
      } else if (badResults.has(name)) {
        why = `its result: ${badResults.get(name)}`;
      } else {
        const q = reach.find((q: string) => this.bad.has(q));
        if (q !== undefined) why = this.bad.get(q);
      }
      if (why !== undefined) {
        this.fids[i] = -1;
        this.why[i] = STALE + why;
      }
    }
    // Published last: a function is usable once every table is bound.
    this.fids.forEach((fid, i) => {
      c.OK[i] = fid >= 0;
    });
  }

  /** The type id of class `qn` when the library lists it with the SDK's
   * shape; null when it is not listed, or differs (recorded in `bad`). */
  checkClass(byName: Map<string, any>, qn: string, fields: string[]): number | null {
    const t = byName.get(qn);
    if (t === undefined) return null;
    const got = (t.fields ?? []).map((f: any) => f.name);
    if (t.kind !== "class" || got.join("\u0000") !== fields.join("\u0000")) {
      this.bad.set(qn, `class ${qn} has fields [${got}] in the library and [${fields}] in the SDK`);
    }
    return this.bad.has(qn) ? null : t.id;
  }

  checkEnum(byName: Map<string, any>, qn: string, variants: string[]): number | null {
    const t = byName.get(qn);
    if (t === undefined) return null;
    const got = t.variants ?? [];
    if (t.kind !== "enum" || got.join("\u0000") !== variants.join("\u0000")) {
      this.bad.set(qn, `enum ${qn} has variants [${got}] in the library and [${variants}] in the SDK`);
      return null;
    }
    return t.id;
  }

  /** Follows a decoding shape next to its describe type, and builds the
   * decoder of each union occurrence from the library's own layout. */
  private walk(shape: any, t: any, c: Codecs): void {
    if (!shape) return;
    const k = shape[0];
    if (k === "u") {
      const [, uid, nullable, keys, members] = shape;
      c.UD[uid] = this.unionDecoder(t, nullable, keys, members, c.MEMBERS[uid], c);
      return;
    }
    const expect = ({ o: "optional", l: "list", m: "map", t: "tuple" } as Record<string, string>)[k];
    if (t.kind !== expect) throw new Mismatch(`the library has ${t.kind} where the SDK has ${expect}`);
    if (k === "o" || k === "l") this.walk(shape[1], t.of, c);
    else if (k === "m") {
      this.walk(shape[1], t.key, c);
      this.walk(shape[2], t.value, c);
    } else {
      if (shape[1].length !== t.items.length) throw new Mismatch("tuple sizes differ");
      shape[1].forEach((s: any, i: number) => this.walk(s, t.items[i], c));
    }
  }

  /** A decoder for a union occurrence, from the library's layout: unions
   * cross flat (since format 3), so it is one presence byte when the union admits
   * null, then one member index into the flat member list `describe` gives.
   * Each member's bytes go to the generated decoder of the SDK member with
   * the same key, whatever the order. */
  private unionDecoder(
    t: any,
    nullable: boolean,
    keys: string[],
    members: any[],
    decs: ((r: Reader) => any)[],
    c: Codecs,
  ): (r: Reader) => any {
    const opt = t.kind === "optional";
    if (opt !== nullable) {
      throw new Mismatch(`the library's union ${opt ? "admits" : "does not admit"} null and the SDK's ${nullable ? "does" : "does not"}`);
    }
    const u = opt ? t.of : t;
    if (u.kind !== "union") throw new Mismatch(`the library has ${u.kind} where the SDK has a union`);
    const subs = u.members.map((m: any) => {
      const key = this.ckey(m);
      const g = keys.indexOf(key);
      if (g < 0) throw new Mismatch(`the library's union member ${key} is not one of the SDK's [${keys}]`);
      this.walk(members[g], m, c);
      return decs[g];
    });
    const read = (r: Reader) => subs[r.u32()](r);
    return opt ? (r) => (r.u8() !== 0 ? read(r) : null) : read;
  }

  /** `NTy::key` from a describe type: full depth, literal values, a union
   * as the sorted set of its (flat) member keys, `opt(...)` when it admits
   * null. */
  ckey(t: any): string {
    const k = t.kind;
    if (k === "union") return `union(${t.members.map((m: any) => this.ckey(m)).sort().join("|")})`;
    switch (k) {
      case "optional":
        return `opt(${this.ckey(t.of)})`;
      case "list":
        return `list(${this.ckey(t.of)})`;
      case "map":
        return `map(${this.ckey(t.key)},${this.ckey(t.value)})`;
      case "tuple":
        return `tuple(${t.items.map((x: any) => this.ckey(x)).join(",")})`;
      case "class":
      case "enum": {
        const qn = t.id !== null && t.id !== undefined ? this.describe.types[t.id].qualified_name : t.name;
        return `${k}:${qn}`;
      }
      case "literal":
        if (t.bigint) return `lit:${t.value}n`;
        return typeof t.value === "number" ? `lit:${String(t.value)}` : `lit:${JSON.stringify(t.value)}`;
      case "interface":
        return "unknown";
      case "never":
        return "null";
    }
    return k;
  }

  // -- calls -------------------------------------------------------------------

  unavailable(fi: number, fqn: string): never {
    throw new NativeUnavailableError(`\`${fqn}\` is not available on the native back end: ${this.why[fi]}`);
  }

  private fid(fi: number, fqn: string): number {
    if (this.broken !== null) throw new Error(`the BAML library cannot be used: ${this.broken}`);
    const fid = this.fids[fi];
    if (fid < 0) this.unavailable(fi, fqn);
    return fid;
  }

  /** Runs a call on this thread. The result is read straight from the shared
   * output buffer: the generated code decodes it before any other call (no
   * user code runs in between). */
  /** Decodes running (a result's decoder assigns fields, which runs
   * inherited setters, and one of those can call BAML): a sync call that
   * starts meanwhile gets an output buffer of its own, so it cannot
   * overwrite the bytes being decoded. */
  decoding = 0;

  callSync(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): Reader {
    const fid = this.fid(fi, fqn);
    // Aborted while the arguments were encoded (a getter can abort).
    if (ctl !== null && ctl.signal !== null && ABORTED.call(ctl.signal)) {
      throw abortError(fqn, "aborted before the call started");
    }
    if (ctl !== null && ctl.timeoutMs !== null) return this.callSyncTimeout(fid, args, ctl.timeoutMs, fqn);
    const res = this.res;
    const out = this.decoding > 0 ? Buffer.allocUnsafe(OUT_CAP) : this.out;
    const rc = this.lib.callSync(0, fid, args, args.length, 0, out, OUT_CAP, res);
    const status = res.readUInt32LE(8);
    const n = res.readUInt32LE(16) + res.readUInt32LE(20) * 4294967296;
    let data: Buffer;
    if (rc === OK) {
      data = out.subarray(0, n);
    } else if (rc === TOO_SMALL) {
      data = Buffer.alloc(n);
      const call = res.readUInt32LE(0) + res.readUInt32LE(4) * 4294967296;
      const rc2 = this.lib.take(call, data, n, null);
      if (rc2 !== OK) throw new Error(`baml_lib_take failed (${rc2})`);
    } else {
      throw new Error(`baml_lib_call_sync failed (${rc})`);
    }
    if (status !== RETURNED) {
      this.decoding++;
      try {
        throwStatus(status, data, fqn, false, fid);
      } finally {
        this.decoding--;
      }
    }
    return new Reader(data);
  }

  /** A sync call with a timeout: started async, then this thread drains the
   * library's events until its own arrives or the time is up. */
  private callSyncTimeout(fid: number, args: Uint8Array, timeoutMs: number, fqn: string): Reader {
    let result: [number, Buffer] | null = null;
    let failure: unknown = null;
    const cid = this.start(fid, args, { resolve: (r) => (result = r), reject: (e) => (failure = e) });
    const deadline = Date.now() + timeoutMs;
    const sleeper = new Int32Array(new SharedArrayBuffer(4));
    for (;;) {
      this.drain();
      if (failure !== null) throw failure;
      if (result !== null) break;
      if (Date.now() >= deadline) {
        this.pending.delete(cid);
        this.lib.cancel(cid);
        throw timeoutError(fqn, timeoutMs);
      }
      Atomics.wait(sleeper, 0, 0, 1);
    }
    const [status, data] = result as [number, Buffer];
    if (status !== RETURNED) throwStatus(status, data, fqn, false, fid);
    return new Reader(data);
  }

  /** Starts an async call and registers its waiter (nothing can read the
   * event before: this thread is the only one that drains). */
  private start(fid: number, args: Uint8Array, waiter: Pending): number {
    if (this.broken !== null) throw new Error(`the BAML library cannot be used: ${this.broken}`);
    const cid = this.lib.call(0, fid, args, args.length, 0);
    if (cid === 0) throw new Error("the BAML library is not initialized");
    this.pending.set(cid, waiter);
    return cid;
  }

  /** Every async call runs on a library worker and its result comes through
   * the event pump, so the event loop never runs BAML code. */
  async callAsync(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): Promise<Reader> {
    const fid = this.fid(fi, fqn);
    if (process.versions.bun !== undefined) {
      throw new NativeUnavailableError(
        `\`${fqn}\`: async calls under Bun are not available on the native back end yet (the event pump watches the library's pipe with node:net, which Bun does not deliver); use the _sync function`,
      );
    }
    const signal = ctl?.signal ?? null;
    const timeoutMs = ctl?.timeoutMs ?? null;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let onAbort: (() => void) | null = null;
    let cid = 0;
    const done = new Promise<[number, Buffer]>((resolve, reject) => {
      cid = this.start(fid, args, { resolve, reject });
      this.watch();
      if (timeoutMs !== null) {
        timer = setTimeout(() => {
          if (this.pending.delete(cid)) {
            this.lib.cancel(cid);
            reject(timeoutError(fqn, timeoutMs!));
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
            reject(abortError(fqn, "aborted"));
            this.unwatchIfIdle();
          }
        };
        signal.addEventListener("abort", onAbort, { once: true });
        // Aborted while the arguments were encoded (a getter can abort):
        // the event has fired already.
        if (ABORTED.call(signal)) onAbort();
      }
    });
    try {
      const [status, data] = await done;
      if (status !== RETURNED) throwStatus(status, data, fqn, true, fid);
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
      socket.on("error", (e) => this.failAll(`the event pump stopped: wake pipe: ${String(e)}`));
      socket.on("close", () => this.failAll("the event pump stopped: wake pipe closed"));
      this.socket = socket;
    }
    if (this.pending.size > 0) this.socket.ref();
  }

  private unwatchIfIdle(): void {
    if (this.pending.size === 0) this.socket?.unref();
  }

  /** The event pump cannot go on: fail every waiting call, and every later
   * call at once, instead of letting them hang. */
  private failAll(why: string): void {
    this.broken = why;
    const pending = [...this.pending.values()];
    this.pending.clear();
    for (const p of pending) p.reject(new Error(`the BAML library cannot be used: ${why}`));
    this.socket?.unref();
  }

  /** Pops every queued event and settles its call. */
  drain(): void {
    try {
      this.drainEvents();
    } catch (e) {
      this.failAll(`the event pump stopped: ${String(e)}`);
    }
    this.unwatchIfIdle();
  }

  private drainEvents(): void {
    const ev = this.ev;
    for (;;) {
      const rc = this.lib.nextEvent(ev, this.evbuf, this.evbuf.length);
      if (rc === EMPTY) {
        if (this.evbuf.length > 65536) this.evbuf = Buffer.alloc(OUT_CAP);
        return;
      }
      const n = ev.readUInt32LE(16) + ev.readUInt32LE(20) * 4294967296;
      if (rc === TOO_SMALL) {
        this.evbuf = Buffer.alloc(Math.max(n, this.evbuf.length * 2));
        continue;
      }
      if (rc !== OK) {
        this.failAll(`the event pump stopped: baml_lib_next_event returned ${rc}`);
        return;
      }
      // A kind this runtime does not know (partial results, later) is skipped.
      if (ev.readUInt32LE(8) !== EVENT_FINISHED) continue;
      const cid = ev.readUInt32LE(0) + ev.readUInt32LE(4) * 4294967296;
      const waiter = this.pending.get(cid);
      if (waiter === undefined) continue; // timed out, aborted: dropped
      this.pending.delete(cid);
      waiter.resolve([ev.readUInt32LE(12), Buffer.from(this.evbuf.subarray(0, n))]);
    }
  }
}

function cancelledValue(message: string): unknown {
  return instanceByName(CANCELLED_CLASS, { message });
}

/** As today's SDK: an aborted call rejects with `BamlAbortError` whose
 * `reason` is a `BamlCancelledError`. */
function abortError(fqn: string, message: string): BamlAbortError {
  return new BamlAbortError(`${fqn}: ${message}`, {
    reason: new BamlCancelledError(`${fqn}: cancelled`, { value: cancelledValue(`${fqn}: ${message}`), className: CANCELLED_CLASS }),
  });
}

/** As today's SDK: a call past its `timeoutMs` rejects with `BamlAbortError`
 * whose `reason` is the cancellation (a `BamlTimeoutError`, which is a
 * `BamlCancelledError`). */
function timeoutError(fqn: string, timeoutMs: number): BamlAbortError {
  const message = `${fqn}: timed out after ${timeoutMs} ms`;
  return new BamlAbortError(message, {
    reason: new BamlTimeoutError(message, { value: cancelledValue(message), className: CANCELLED_CLASS }),
  });
}

const CONTROLS = new Set(["trace", "cancel", "timeoutMs", "signal"]);

function checkTimeout(timeoutMs: unknown): number {
  if (typeof timeoutMs !== "number" || !Number.isInteger(timeoutMs) || timeoutMs < 0 || timeoutMs > 2147483647) {
    throw new TypeError("timeoutMs must be an integer in 0…2147483647");
  }
  return timeoutMs;
}

/** Turns a finished call's status into the error the default back end throws. */
function throwStatus(status: number, data: Buffer, fqn: string, asynchronous = false, fid = -1): never {
  switch (status) {
    case THREW: {
      // Read against the function's declared throws type, so a union member
      // it names (tag 16) is read.
      const value = decAt(state?.throwsByFid.get(fid), new Reader(data));
      const className = classNameOf(value);
      throw new BamlError(`${className ?? typeof value}: ${describeThrown(value)}`, { value, className });
    }
    case PANICKED: {
      const value = decAny(new Reader(data));
      const className = classNameOf(value);
      throw new BamlPanic(`${className ?? "panic"}: ${describeThrown(value)}`, { value, className });
    }
    case CANCELLED:
    case TIMED_OUT:
      throw asynchronous || status === TIMED_OUT
        ? abortError(fqn, status === CANCELLED ? "cancelled" : "timed out")
        : new BamlCancelledError(`${fqn}: cancelled`, { value: cancelledValue(`${fqn}: cancelled`), className: CANCELLED_CLASS });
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
    return typeof value === "string" ? value : (JSON.stringify(value, (_k, v) => (typeof v === "bigint" ? `${v}n` : v)) ?? String(value));
  } catch {
    return String(value);
  }
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

let state: State | null = null;
let loadError: unknown = null;
let options = { path: null as string | null, workers: 0, maxCalls: 0 };

/** The directory of the file this code is in (the package's runtime, or a
 * bundle that contains it), in an ES module or a CommonJS one, without
 * `import.meta` (a CommonJS build cannot contain it). Read from this
 * function's own stack frame, parsed from the end so a `)` or `:` in the
 * path does not cut it; a global `__dirname` (set by `node -e` and ESM
 * shims) is only a fallback. */
function hereDir(): string {
  // The stack as text, whatever the application set: a stack trace limit
  // of 0, or a `prepareStackTrace` that returns call sites.
  const E = Error as any;
  const limit = E.stackTraceLimit;
  const prepare = E.prepareStackTrace;
  let stack = "";
  try {
    E.stackTraceLimit = 10;
    E.prepareStackTrace = undefined;
    const s = new Error().stack;
    stack = typeof s === "string" ? s : "";
  } finally {
    E.stackTraceLimit = limit;
    E.prepareStackTrace = prepare;
  }
  const lines = stack.split("\n");
  // This function's frame (the first one, if a minifier renamed it).
  const frame = lines.find((l) => l.includes("hereDir")) ?? lines[1];
  const m = frame?.match(/((?:file:\/\/)?\/.*):\d+:\d+\)?\s*$/);
  if (m) return path.dirname(m[1].startsWith("file://") ? fileURLToPath(m[1]) : m[1]);
  if (typeof __dirname === "string") return __dirname;
  return process.cwd();
}

function defaultLibraryPath(): string {
  const ext = process.platform === "darwin" ? "dylib" : process.platform === "win32" ? "dll" : "so";
  return path.join(hereDir(), `baml_program.${ext}`);
}

/** Loads the program's library. Optional: the first call loads it with the
 * defaults. `path` defaults to `$BAML_NATIVE_LIBRARY`, else
 * `baml_program.<so|dylib|dll>` next to the generated package. `workers`
 * (0: one per core) and `maxCalls` (0: 16384) go to `baml_lib_init`. The
 * library has one instance per process, usable from the thread that loads
 * it (not from `worker_threads`). */
export function initNative(opts: { path?: string; workers?: number; maxCalls?: number } = {}): void {
  if (state !== null) throw new Error(`the BAML library is already loaded from ${state.path}`);
  options = { path: opts.path ?? null, workers: opts.workers ?? 0, maxCalls: opts.maxCalls ?? 0 };
  ensure();
}

/** Loads the library (once) and binds the codecs to it. A failed load is
 * remembered: later calls repeat its cause. */
export function ensure(): State {
  if (state !== null) return state;
  if (loadError !== null) {
    throw new Error(`the BAML library failed to load earlier: ${loadError instanceof Error ? loadError.message : String(loadError)}`);
  }
  try {
    const p = options.path ?? process.env.BAML_NATIVE_LIBRARY ?? defaultLibraryPath();
    state = new State(p, options.workers, options.maxCalls);
  } catch (e) {
    // Anything after the open is repeated as the cause of later calls; a
    // file that could not be opened may be given again with another path.
    if (!(e instanceof OpenFailed)) loadError = e;
    throw e;
  }
  return state;
}

/** Called by a function's argument encoder until the function is known to
 * be usable: loads the library, binds the tables, and says a function is
 * not available before its arguments are read. */
export function prepare(fi: number, fqn: string): void {
  const st = ensure();
  if (st.fids[fi] < 0) st.unavailable(fi, fqn);
}

export function callSync(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): Reader {
  return (state ?? ensure()).callSync(fi, args, ctl, fqn);
}

/** A sync call and the decode of its result, with the decode counted (see
 * `State.decoding`). */
export function callSyncDecode<T>(
  fi: number,
  args: Uint8Array,
  ctl: Controls | null,
  fqn: string,
  decode: (r: Reader) => T,
): T {
  const st = state ?? ensure();
  const r = st.callSync(fi, args, ctl, fqn);
  st.decoding++;
  try {
    return decode(r);
  } finally {
    st.decoding--;
  }
}

export function callAsync(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): Promise<Reader> {
  return (state ?? ensure()).callAsync(fi, args, ctl, fqn);
}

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
// Deadlines (`$baml.timeoutMs`) go to the library, which ends the call where
// its code next waits; the status says what ended the call, so code that
// only computes past its deadline still returns its value, as today.
//
// JS functions passed for function-typed parameters (host functions) run on
// this thread, in the async context of the call whose BAML code calls them,
// through the same event pump. As today, a `_sync` call cannot take one.

// It also exports, under the names the generated tree imports, what the
// bridge runtime (`@boundaryml/baml-bridge`) gives SDKs of the default back
// end; handle types (files, streams, media...) are placeholders that throw.

import { AsyncResource } from "node:async_hooks";
import * as net from "node:net";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { isMainThread } from "node:worker_threads";

import { loadLibrary, OpenFailed, type NativeLib } from "./_baml_ffi.js";
import {
  ArgError,
  BamlAbortError,
  BamlInvalidArgumentError,
  decodeTyped,
  beginArgs,
  BamlCancelledError,
  BamlError,
  BamlPanic,
  BamlRefusedError,
  BamlTimeoutError,
  NativeObject,
  NativeUnavailableError,
  Reader,
  Writer,
  classNameOf,
  currentFrame,
  decAny,
  decAt,
  describeValue,
  encAny,
  frameHooks,
  hooks,
  instanceByName,
  own,
  registry,
  resetDerived,
  takeArgs,
  unavailable,
  type ArgFrame,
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

/** Passed by the runtime to build an object that owns a handle. */
const HANDLE = Symbol("baml.handle");

/** The base of an opaque class (files, sockets, cancel tokens...): its
 * instances own a handle the library issued, released when the object is
 * collected. Only the library makes them. */
export class BamlReference {
  constructor(...args: unknown[]) {
    if (args[0] !== HANDLE) unavailable(`constructing ${new.target.name} (only BAML returns one)`);
  }
}

// Classes, not values: the generated tree uses these names as types too.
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
const HOST_CALL = 6;
const EVENT_FINISHED = 1;
const EVENT_HOST_CALL = 2;
const EVENT_HOST_FN_DROPPED = 3;
const EVENT_UNHANDLED = 4;
const EVENT_HOST_VALUE_DROPPED = 5;
const REPLY_RETURNED = 0;
const REPLY_THREW = 1;
const REPLY_HOST_ERROR = 2;
/** A panic of the host's own (a BAML panic a nested call raised, or a
 * contract violation the SDK found): one self-describing value. */
const REPLY_PANIC = 3;
/** Today's message for a JS function passed to a sync call. */
const SYNC_CALLBACK =
  "host callables are only supported on the async call path; use the async API instead of synchronously invoking a function that takes a callback";
/** Today's message for a sync call whose BAML code reaches a JS function an
 * earlier async call passed (kept in a closure, for example). */
const SYNC_RETAINED_CALLBACK =
  "host callables are only supported on the async call path; use the async API instead of synchronously invoking a returned closure that retains a host callback";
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

/** An async call in flight: who waits, where its host calls run (the async
 * context of the call: `AsyncLocalStorage` stores, as today), and what its
 * argument bytes sent (handles stay pinned until it ends: the library reads
 * an async call's arguments on a worker, after `baml_lib_call` returned). */
type Running = {
  waiter: Pending | null;
  /** Reads a result (a late one too: a call given up still releases the
   * handles its result brings). */
  decode: (r: Reader) => unknown;
  /** The call's declared throws type (a late thrown value may name its
   * union member). */
  throwsType: any;
  resource: AsyncResource;
  frame: ArgFrame;
};

/** A JS function passed for a function-typed parameter: what the library
 * calls it by (its id), its function type, and the async context of the call
 * that passed it (where it runs once that call has returned). */
type HostFn = {
  fn: (...args: unknown[]) => unknown;
  spec: FnSpec;
  resource: AsyncResource | null;
  name: string;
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
  /** When the options were read (`performance.now()`): as today, a call's
   * deadline counts from there, the argument encode included. */
  readonly started: number;
}

/** What is left of a call's deadline, in whole milliseconds: null when it
 * has none, 0 when it has passed. */
function remaining(ctl: Controls | null): number | null {
  if (ctl === null || ctl.timeoutMs === null) return null;
  if (ctl.timeoutMs === 0) return 0;
  return Math.max(0, Math.ceil(ctl.timeoutMs - (performance.now() - ctl.started)));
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
  return { timeoutMs, signal: signal ?? null, started: performance.now() };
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
  readonly throwsByFid: Map<number, any> = new Map();
  readonly why: string[] = [];
  /** Describe name of a class or enum whose shape differs -> what differs. */
  readonly bad: Map<string, string> = new Map();
  broken: string | null = null;
  private out = Buffer.alloc(OUT_CAP);
  // `baml_lib_result` / `baml_lib_event`: 40 bytes since format 4.
  private res = Buffer.alloc(40);
  private ev = Buffer.alloc(40);
  private evbuf = Buffer.alloc(OUT_CAP);
  /** Async calls in flight, by call id. */
  private readonly running = new Map<number, Running>();
  /** Host functions by id (ids are never reused). */
  readonly hostFns: Map<number, HostFn> = new Map();
  /** Host value token -> [the JS value, sends not yet dropped]. */
  readonly hostValues: Map<bigint, [unknown, number]> = new Map();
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
    // The event reader starts now, unref'd: a program that only makes sync
    // calls still hears of failures nobody awaited (as today, they are
    // thrown on their own) while its event loop runs.
    if (process.versions.bun === undefined) this.watch();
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
      // A method is matched by its class (`method_of`, through the type's
      // qualified name) and its own name, however `describe` spells the
      // class in the method's name (the bare class name drops the
      // namespace: `Greeter.create` for `methods_on_classes.Greeter`). The
      // Python runtime matches the same way.
      const owner = f.method_of;
      const t = owner !== null && owner !== undefined ? this.describe.types[owner] : undefined;
      if (t !== undefined) funcs.set(`${t.qualified_name}.${String(f.name).split(".").pop()}`, f);
      else funcs.set(f.name, f);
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
    // Each function type in full, from the first of its own sites the
    // library exports: union members are in the order the library indexes
    // them there (keys sort them, so two function types that differ only in
    // member order share a key).
    for (const spec of fnSpecs) {
      spec.described = null;
      for (const [name, pos] of spec.sites) {
        const f = funcs.get(name);
        const t = f === undefined ? undefined : pos < 0 ? f.returns : f.params[pos]?.type;
        if (t?.kind === "function" && t.params !== undefined && this.ckey(t) === spec.key) {
          spec.described = t;
          break;
        }
      }
    }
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
      case "function":
        // A whole parameter's or result's function type, in full.
        if (t.params !== undefined) {
          return `fn(${t.params.map((x: any) => this.ckey(x)).join(",")})->${this.ckey(t.returns)}!${this.ckey(t.throws)}`;
        }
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

  /** Decodes running (a result's decoder assigns fields, which runs
   * inherited setters, and one of those can call BAML): a sync call that
   * starts meanwhile gets an output buffer of its own, so it cannot
   * overwrite the bytes being decoded. */
  decoding = 0;

  /** Runs a call on this thread. The result is read straight from the shared
   * output buffer: the generated code decodes it before any other call (no
   * user code runs in between). */
  callSync(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): Reader {
    const frame = takeArgs();
    let fid: number;
    try {
      fid = this.fid(fi, fqn);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
    }
    return this.runSync(0, fid, args, frame, ctl, fqn, this.throwsByFid.get(fid));
  }

  /** A sync call of an export (kind 0) or a function value (kind 1). */
  runSync(
    kind: number,
    target: number | bigint,
    args: Uint8Array,
    frame: ArgFrame,
    ctl: Controls | null,
    fqn: string,
    throwsType: any = null,
  ): Reader {
    // As today: a JS function cannot be passed to a sync call (Node cannot
    // run it while the call blocks the event loop). Refused before the call.
    if (frame.hostFns.length > 0) {
      this.abortFrame(frame);
      throw new Error(SYNC_CALLBACK);
    }
    // Aborted while the arguments were encoded (a getter can abort).
    if (ctl !== null && ctl.signal !== null && ABORTED.call(ctl.signal)) {
      this.abortFrame(frame);
      throw abortError(fqn, "aborted before the call started");
    }
    const timeoutMs = remaining(ctl);
    if (timeoutMs === 0) {
      // The library reads 0 as "no deadline"; a deadline of 0 ms has passed.
      this.abortFrame(frame);
      throw timeoutError(fqn, 0);
    }
    if (this.broken !== null) {
      this.abortFrame(frame);
      throw new Error(`the BAML library cannot be used: ${this.broken}`);
    }
    const res = this.res;
    const out = this.decoding > 0 ? Buffer.allocUnsafe(OUT_CAP) : this.out;
    // The library reads a sync call's arguments before `call_sync` returns
    // (the first time): host value tokens count from there.
    this.commitTokens(frame);
    let rc = this.lib.callSync(kind, target, args, args.length, timeoutMs ?? 0, out, OUT_CAP, res);
    let refusal: Error | null = null;
    let data: Buffer;
    try {
      for (;;) {
        const n = res.readUInt32LE(16) + res.readUInt32LE(20) * 4294967296;
        const hostCall = (rc === HOST_CALL || rc === TOO_SMALL) && res.readUInt32LE(12) === EVENT_HOST_CALL;
        if (rc === OK || rc === HOST_CALL) {
          data = out.subarray(0, n);
        } else if (rc === TOO_SMALL) {
          data = Buffer.alloc(n);
          // A host call's arguments are kept by its reply id, a result by
          // its call id.
          const key = hostCall ? readU64(res, 24) : readU64(res, 0);
          const rc2 = this.lib.take(key as any, data, n, null);
          if (rc2 !== OK) throw new Error(`baml_lib_take failed (${rc2})`);
        } else {
          throw new Error(`baml_lib_call_sync failed (${rc})`);
        }
        if (!hostCall) break;
        // BAML code of this sync call reached a JS function an earlier async
        // call passed (a closure keeps it, or a task of that call): refused
        // before it runs, as today. The host call is answered at once with a
        // host error carrying that refusal, so the library holds nothing for
        // it, and the call goes on to its end; whatever that end is, the
        // caller gets the refusal.
        // The host call's reply id, read before anything can run user code
        // (formatting the refusal's stack can call a `prepareStackTrace` hook
        // that makes a sync BAML call, which reuses `res`).
        const replyId = readU64(res, 24);
        const err = refusal ?? sdkPanic(`VM internal error: bridge failure: ${SYNC_RETAINED_CALLBACK}`);
        refusal = err;
        let answer: Answer;
        try {
          answer = hostErrorBytes(this, err);
        } catch (e) {
          answer = lastResortAnswer(e);
        }
        // Counted before the reply: the call goes on inside `reply_sync`,
        // and its drop notice is read only after. (A call that had already
        // ended drops the reply unread: its token then stays counted, a few
        // bytes for the rest of the process.)
        for (const t of answer.tokens) this.countToken(t);
        rc = this.lib.replySync(replyId, REPLY_HOST_ERROR, answer.bytes, answer.bytes.length, out, OUT_CAP, res);
        if (rc < 0 || rc === 7 || rc === 8) for (const t of answer.tokens) this.dropToken(t);
      }
    } finally {
      this.finishFrame(frame);
    }
    if (refusal !== null) throw refusal;
    const status = res.readUInt32LE(8);
    if (status !== RETURNED) {
      this.decoding++;
      try {
        this.throwCall(status, data!, fqn, ctl, false, throwsType);
      } finally {
        this.decoding--;
      }
    }
    return new Reader(data!);
  }

  /** Every async call runs on a library worker and its result comes through
   * the event pump, so the event loop never runs BAML code. */
  async callAsync<T>(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string, decode: (r: Reader) => T): Promise<T> {
    const frame = takeArgs();
    let fid: number;
    try {
      fid = this.fid(fi, fqn);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
    }
    return this.runAsync(0, fid, args, frame, ctl, fqn, decode, this.throwsByFid.get(fid));
  }

  async runAsync<T>(
    kind: number,
    target: number | bigint,
    args: Uint8Array,
    frame: ArgFrame,
    ctl: Controls | null,
    fqn: string,
    decode: (r: Reader) => T,
    throwsType: any = null,
  ): Promise<T> {
    if (process.versions.bun !== undefined) {
      this.abortFrame(frame);
      throw new NativeUnavailableError(
        `\`${fqn}\`: async calls under Bun are not available on the native back end yet (the event pump watches the library's pipe with node:net, which Bun does not deliver); use the _sync function`,
      );
    }
    const signal = ctl?.signal ?? null;
    const timeoutMs = remaining(ctl);
    if (timeoutMs === 0) {
      this.abortFrame(frame);
      throw timeoutError(fqn, 0);
    }
    if (signal !== null && ABORTED.call(signal)) {
      // Aborted while the arguments were encoded (a getter can abort).
      this.abortFrame(frame);
      throw abortError(fqn, "aborted before the call started");
    }
    if (this.broken !== null) {
      this.abortFrame(frame);
      throw new Error(`the BAML library cannot be used: ${this.broken}`);
    }
    let onAbort: (() => void) | null = null;
    let cid = 0;
    const done = new Promise<[number, Buffer]>((resolve, reject) => {
      const lib = this.lib;
      cid = lib.call(kind, target, args, args.length, timeoutMs ?? 0);
      if (cid === 0) {
        this.abortFrame(frame);
        reject(new Error("the BAML library did not start the call (baml_lib_call returned 0: the library is not initialized, or the argument buffer was invalid)"));
        return;
      }
      this.commitTokens(frame);
      // A handle named in bytes the library accepted stays valid until it
      // has read them (library guarantee): the arguments' pins go now.
      this.endFrame(frame);
      // Host functions these arguments registered run in this call's async
      // context once it has returned (a task it started calls back).
      const resource = new AsyncResource("BamlCall");
      for (const id of frame.hostFns) {
        const h = this.hostFns.get(id);
        if (h !== undefined) h.resource = resource;
      }
      // Nothing can read the call's events before this: this thread is the
      // only one that drains.
      this.running.set(cid, { waiter: { resolve, reject }, decode, throwsType, resource, frame });
      this.watch();
      if (signal !== null) {
        // Host cancellation: ask the library to stop the call where it next
        // waits. Its late event finds no waiter and is dropped.
        onAbort = () => {
          if (this.abandon(cid)) reject(abortError(fqn, "aborted"));
        };
        signal.addEventListener("abort", onAbort, { once: true });
      }
    });
    try {
      const [status, data] = await done;
      if (status !== RETURNED) this.throwCall(status, data, fqn, ctl, true, throwsType);
      return decode(new Reader(data));
    } finally {
      if (onAbort !== null) signal!.removeEventListener("abort", onAbort);
    }
  }

  /** Gives up waiting for an async call (an abort): the library is asked to
   * stop it where it next waits; its end, when it arrives, only unpins what
   * its arguments sent. False when the call already ended. */
  private abandon(cid: number): boolean {
    const r = this.running.get(cid);
    if (r === undefined || r.waiter === null) return false;
    r.waiter = null;
    this.lib.cancel(cid);
    this.unwatchIfIdle();
    return true;
  }

  // -- argument frames -----------------------------------------------------------

  /** The arguments never reached the library: the host functions they
   * registered are forgotten, the handles they pinned let go, and the host
   * value tokens they would have sent are not counted. */
  abortFrame(f: ArgFrame): void {
    for (const id of f.hostFns) this.hostFns.delete(id);
    if (f.hostFns.length > 0) this.updateRef();
    for (const t of f.tokens) if (!this.hostValues.has(t)) pendingTokenValues.delete(t);
    f.hostFns.length = 0;
    this.finishFrame(f);
    f.tokens.length = 0;
  }

  /** The call that sent these arguments has ended: its pins are let go. */
  endFrame(f: ArgFrame): void {
    for (const ref of f.pins) ref.unpin();
    f.pins.length = 0;
  }

  /** The call that sent these arguments has ended: what it kept pinned to
   * its end (a function value's target) is let go too. */
  finishFrame(f: ArgFrame): void {
    this.endFrame(f);
    for (const ref of f.keep ?? []) ref.unpin();
    if (f.keep !== undefined) f.keep.length = 0;
  }

  /** The library took the bytes: each host value token in them counts once. */
  commitTokens(f: ArgFrame): void {
    for (const t of f.tokens) this.countToken(t);
    f.tokens.length = 0;
  }

  countToken(t: bigint): void {
    const e = this.hostValues.get(t);
    if (e !== undefined) e[1] += 1;
    else {
      const v = pendingTokenValues.get(t);
      this.hostValues.set(t, [v, 1]);
    }
    pendingTokenValues.delete(t);
  }

  /** One send of `t` dropped. A token at zero is forgotten after the current
   * turn: a value decoded in this turn (a result read after the event that
   * dropped it) still finds its JS value. */
  dropToken(t: bigint): void {
    const e = this.hostValues.get(t);
    if (e === undefined) return;
    e[1] -= 1;
    if (e[1] <= 0) {
      setImmediate(() => {
        const now = this.hostValues.get(t);
        if (now !== undefined && now[1] <= 0) this.hostValues.delete(t);
      });
    }
  }

  // -- the event pump ------------------------------------------------------------

  /** Watches the wake descriptor while calls are pending: a `net.Socket` on
   * the library's pipe. Its `data` event fires when the library signals an
   * event (the byte it reads is only a wake-up; `baml_lib_next_event` drains
   * the queue). The socket is unref'd while no call is pending, so an idle
   * SDK does not keep the process alive; it keeps reading meanwhile, so host
   * calls of tasks that outlived their call, and the library's notices, are
   * still read while the event loop runs. */
  private watch(): void {
    if (this.socket === null) {
      const socket = new net.Socket({ fd: this.lib.wakeFd(), readable: true, writable: false });
      socket.on("data", () => this.drain());
      socket.on("error", (e) => this.failAll(`the event pump stopped: wake pipe: ${String(e)}`));
      socket.on("close", () => this.failAll("the event pump stopped: wake pipe closed"));
      this.socket = socket;
    }
    this.updateRef();
  }

  /** The wake socket holds the event loop while a call is waited for. */
  private updateRef(): void {
    if (this.socket === null) return;
    if (this.waiting() > 0) this.socket.ref();
    else this.socket.unref();
  }

  /** Calls someone still waits for. */
  private waiting(): number {
    let n = 0;
    for (const r of this.running.values()) if (r.waiter !== null) n++;
    return n;
  }

  private unwatchIfIdle(): void {
    this.updateRef();
  }

  /** The event pump cannot go on: fail every waiting call, and every later
   * call at once, instead of letting them hang. */
  private failAll(why: string): void {
    this.broken = why;
    const running = [...this.running.values()];
    this.running.clear();
    for (const r of running) {
      this.finishFrame(r.frame);
      r.waiter?.reject(new Error(`the BAML library cannot be used: ${why}`));
    }
    this.socket?.unref();
  }

  /** Pops every queued event and handles it. */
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
      const kind = ev.readUInt32LE(8);
      const cid = ev.readUInt32LE(0) + ev.readUInt32LE(4) * 4294967296;
      // An event whose handling fails (user code that throws where nothing
      // else caught it) is that event's failure only: the pump goes on.
      // Only `baml_lib_next_event` itself or the wake pipe stop it.
      try {
        this.handleEvent(kind, cid, n);
      } catch (e) {
        console.error("BAML native SDK: an event of the library could not be handled:", e);
      }
    }
  }

  private handleEvent(kind: number, cid: number, n: number): void {
    const ev = this.ev;
    {
      switch (kind) {
        case EVENT_FINISHED: {
          const r = this.running.get(cid);
          if (r === undefined) return;
          this.running.delete(cid);
          this.finishFrame(r.frame);
          const result: [number, Buffer] = [ev.readUInt32LE(12), Buffer.from(this.evbuf.subarray(0, n))];
          if (r.waiter !== null) r.waiter.resolve(result);
          else dropLate(r, result);
          return;
        }
        case EVENT_HOST_CALL:
          this.onHostCall(cid, readU64(ev, 24), Number(readU64(ev, 32)), Buffer.from(this.evbuf.subarray(0, n)));
          return;
        case EVENT_HOST_FN_DROPPED:
          // The library let go of the closure: the JS function is released
          // (a host call to it still running holds it itself).
          {
            const id = Number(readU64(ev, 32));
            this.hostFns.delete(id);
            if (this.hostFns.size === 0) this.updateRef();
          }
          return;
        case EVENT_HOST_VALUE_DROPPED:
          this.dropToken(readU64(ev, 32));
          return;
        case EVENT_UNHANDLED:
          reportUnhandled(this, ev.readUInt32LE(12), Buffer.from(this.evbuf.subarray(0, n)));
          return;
      }
      // A kind this runtime does not know (partial results, later) is skipped.
    }
  }

  // -- host calls ------------------------------------------------------------------

  /** A host call that came as an event: BAML code of an async call (or of a
   * task that outlived its call) calls a JS function. It runs on this
   * thread, in the async context of the call running that code (as today:
   * a callback kept and reached by a later call sees that later call's
   * `AsyncLocalStorage`), or of the call that passed it once that call has
   * returned. A Promise it returns is awaited; the answer goes back with
   * `baml_lib_host_reply` (a call cancelled meanwhile refuses it: dropped). */
  private onHostCall(cid: number, reply: bigint, hid: number, data: Buffer): void {
    const h = this.hostFns.get(hid);
    // Every host call gets exactly one reply, whatever fails while it is
    // built (a reply that cannot be built is a panic saying why).
    let replied = false;
    const send = (make: () => Answer) => {
      if (replied) return;
      replied = true;
      let a: Answer;
      try {
        a = make();
      } catch (e) {
        a = lastResortAnswer(e);
      }
      const rc = this.lib.hostReply(reply, a.status, a.bytes, a.bytes.length);
      // The tokens count once the library took the reply (a call cancelled
      // meanwhile refuses it).
      if (rc === OK) for (const t of a.tokens) this.countToken(t);
      else for (const t of a.tokens) pendingTokenValues.delete(t);
      // A handle in a reply the library accepted stays valid until it has
      // read the reply, whatever the host does meanwhile (library
      // guarantee): the SDK's pins go now, accepted or not.
      for (const ref of a.pins ?? []) ref.unpin();
    };
    if (h === undefined) {
      send(() => hostErrorBytes(this, new Error(`host function ${hid} is not known (it was released)`)));
      return;
    }
    const resource = this.running.get(cid)?.resource ?? h.resource;
    const run = () => {
      let args: unknown[];
      try {
        args = hostArgs(data, h.spec.described);
      } catch (e) {
        send(() => errorAnswer(this, h, e));
        return;
      }
      let result: unknown;
      try {
        result = h.fn(...args);
      } catch (e) {
        send(() => errorAnswer(this, h, e));
        return;
      }
      // Reading `then` runs user code (a getter, a Proxy trap): a failure
      // there is the callback's error, as today.
      let thenable: boolean;
      try {
        thenable = isPromiseLike(result);
      } catch (e) {
        send(() => errorAnswer(this, h, e));
        return;
      }
      if (thenable) {
        // Adopted with `Promise.resolve`, so a thenable settles once.
        let p: Promise<unknown>;
        try {
          p = Promise.resolve(result);
        } catch (e) {
          send(() => errorAnswer(this, h, e));
          return;
        }
        p.then(
          (v) => send(() => valueAnswer(this, h, v)),
          (e) => send(() => errorAnswer(this, h, e)),
        );
      } else {
        send(() => valueAnswer(this, h, result));
      }
    };
    // Each execution gets a child context of the call's, as today: a store a
    // callback enters (`enterWith`) stays its own.
    const child = () => new AsyncResource("BamlHostCallback").runInAsyncScope(run);
    try {
      if (resource !== null) resource.runInAsyncScope(child);
      else child();
    } catch (e) {
      // Whatever escaped still gets its reply.
      send(() => lastResortAnswer(e));
    }
  }

  // -- statuses ----------------------------------------------------------------------

  /** Throws what a finished call's status means. A JS error a callback
   * threw that BAML code passed on (a `baml.errors.HostCallable` holding it
   * as a host value) comes back as the same object, as today. */
  throwCall(status: number, data: Buffer, fqn: string, ctl: Controls | null, asynchronous: boolean, throwsType: any = null): never {
    if (status === THREW) {
      // A thrown value of a call through a function value is read against
      // the function type's throws type (it may name its union member).
      const value = decAt(throwsType, new Reader(data));
      const original = hostErrorOf(this, value);
      if (original !== NONE) throw original;
      const className = classNameOf(value);
      throw new BamlError(`${className ?? typeof value}: ${describeThrown(value)}`, { value, className });
    }
    if (status === TIMED_OUT) throw timeoutError(fqn, ctl?.timeoutMs ?? 0);
    throwStatus(status, data, fqn, asynchronous);
  }
}

/** The end of a call given up (an abort): its value is read and dropped, so
 * the handles it brings are owned (and released when collected) and the host
 * values it carries are seen. */
function dropLate(r: Running, [status, data]: [number, Buffer]): void {
  try {
    if (status === RETURNED) r.decode(new Reader(data));
    else if (status === THREW) decAt(r.throwsType, new Reader(data));
    else if (status === PANICKED) decAny(new Reader(data));
  } catch {
    // nothing waits for it
  }
}

// ---------------------------------------------------------------------------
// Host functions: answers
// ---------------------------------------------------------------------------

type Answer = { status: number; bytes: Uint8Array; tokens: bigint[]; pins?: any[] };

function readU64(b: Buffer, at: number): bigint {
  return (BigInt(b.readUInt32LE(at + 4)) << BigInt(32)) | BigInt(b.readUInt32LE(at));
}

function isPromiseLike(v: unknown): v is PromiseLike<unknown> {
  return v !== null && (typeof v === "object" || typeof v === "function") && typeof (v as any).then === "function";
}

/** A host call's arguments: a count, then each self-describing, read
 * against the parameter types of its function type. */
function hostArgs(data: Buffer, described: any): unknown[] {
  const r = new Reader(data);
  const n = r.u32();
  const out: unknown[] = new Array(n);
  for (let i = 0; i < n; i++) out[i] = decAt(described?.params?.[i], r);
  return out;
}


/** Encodes with a frame of its own, so the host value tokens the bytes send
 * are known. */
function withTokens(write: (w: Writer) => void): { bytes: Uint8Array; tokens: bigint[]; pins: any[] } {
  const w = new Writer(64);
  beginArgs();
  try {
    write(w);
  } catch (e) {
    const f = takeArgs();
    for (const t of f.tokens) pendingTokenValues.delete(t);
    for (const ref of f.pins) ref.unpin();
    throw e;
  }
  const f = takeArgs();
  return { bytes: Buffer.from(w.bytes()), tokens: f.tokens, pins: f.pins };
}

/** The answer for a value a JS function returned: written against the
 * function type's result type, or as itself when it does not fit (the
 * library then ends the call with a contract violation, as today). */
function valueAnswer(st: State, h: HostFn, value: unknown): Answer {
  const violation = (why: string) =>
    panicAnswer(
      new NativeObject("baml.panics.HostContractViolation", {
        message: `the callable's return value does not inhabit its declared type: callback ${h.name} returned ${describeValue(value)}${why}`,
        class_name: null,
        language: null,
      }),
    );
  let why = "";
  try {
    const a = withTokens((w) => h.spec.ret(value, w));
    return { status: REPLY_RETURNED, ...a };
  } catch (e) {
    why = e instanceof ArgError ? `: ${e.message}` : "";
  }
  // As today: a JS number is not a bigint (the library would widen an int).
  const declared = h.spec.described?.returns;
  const base = declared?.kind === "optional" ? declared.of : declared;
  if (typeof value === "number" && (base?.kind === "bigint" || (base?.kind === "literal" && base.bigint))) {
    return violation(": expected bigint, found number");
  }
  // As itself: the library ends the call with a contract violation.
  try {
    const a = withTokens((w) => encAny(value, w));
    return { status: REPLY_RETURNED, ...a };
  } catch {
    // No BAML value at all: the SDK reports the violation itself.
  }
  return violation(why);
}

/** Today's `BamlPanic` of class `baml.panics.SdkPanic`. */
function sdkPanic(message: string): BamlPanic {
  const className = "baml.panics.SdkPanic";
  return new BamlPanic(`${className}: ${message}`, { value: instanceByName(className, { message }), className });
}

/** The reply when building one failed: a panic with a plain ASCII message. */
function lastResortAnswer(e: unknown): Answer {
  const w = new Writer(128);
  w.u8(4);
  let why = "unprintable";
  try {
    why = String(e instanceof Error ? e.message : e).replace(/[^\x20-\x7e]/g, "?");
  } catch {
    // keep "unprintable"
  }
  w.str(`the BAML SDK could not build the reply of a host call: ${why}`);
  return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: [] };
}

/** A PANIC reply: one self-describing value (a string, or an instance of a
 * `baml.panics` class the library lists). Uncaught, the call ends Panicked
 * with it, whatever the function type's throws. */
function panicAnswer(value: unknown): Answer {
  try {
    return { status: REPLY_PANIC, ...withTokens((w) => encAny(value, w)) };
  } catch {
    const w = new Writer(64);
    w.u8(4);
    w.str(safeStringify(describeThrown(value)));
    return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: [] };
  }
}

/** The answer for an error a JS function threw. A `BamlError` with a value
 * throws that value into BAML code when the function type's throws type
 * takes it; anything else is the host's own error (a host error: the
 * library builds a `baml.errors.HostCallable` holding the error object). */
function errorAnswer(st: State, h: HostFn, err: unknown): Answer {
  // A BAML panic (a nested call's DivisionByZero, say) leaves as that same
  // panic, as today: never as a host error BAML code could catch.
  if (err instanceof BamlPanic) {
    // A panic the library raised goes back as the bytes it came in (a
    // runtime panic is a tag 13 instance, possibly without fields); one
    // built in JS is written from its value.
    const raw = panicBytes.get(err);
    if (raw !== undefined) return { status: REPLY_PANIC, bytes: raw, tokens: [] };
    return panicAnswer(err.value !== null && err.value !== undefined ? err.value : err.message);
  }
  if (err instanceof BamlError && err.value !== null && err.value !== undefined) {
    // Its value, against the declared throws type; one the type does not
    // take is sent as itself and the library ends the call with a contract
    // violation, as today (never a host error BAML code could catch).
    const writers = h.spec.throws ? [h.spec.throws, encAny] : [encAny];
    for (const write of writers) {
      try {
        const a = withTokens((w) => write(err.value, w));
        return { status: REPLY_THREW, ...a };
      } catch {
        // the next form
      }
    }
    return panicAnswer(
      new NativeObject("baml.panics.HostContractViolation", {
        message: `the callable's thrown value does not inhabit its declared type: callback ${h.name} threw ${describeValue(err.value)}`,
        class_name: null,
        language: null,
      }),
    );
  }
  return hostErrorBytes(st, err);
}

/** A host error reply: `HostCallable`'s message, class name, language and
 * stack, then the error object as a host value (as today's back end
 * describes an error). */
function hostErrorBytes(st: State, err: unknown): Answer {
  let d: { className: string; message: string; stack: string | undefined };
  try {
    d = describeError(err);
  } catch (e) {
    // As today: the host call fails as a bridge failure, an SdkPanic.
    return panicAnswer(
      new NativeObject("baml.panics.SdkPanic", {
        message: `VM internal error: bridge failure: host callable dispatch failed and the error could not be reported: ${safeStringify(e)}`,
      }),
    );
  }
  const kept = err;
  // Text crosses as UTF-8: a lone surrogate is replaced, not refused.
  const wf = (x: string) => (typeof (x as any).toWellFormed === "function" ? (x as any).toWellFormed() : x.replace(/[\ud800-\udfff]/g, "\ufffd"));
  const className = wf(d.className);
  const message = wf(d.message);
  const stack = d.stack === undefined ? undefined : wf(d.stack);
  const token = newToken(kept);
  const w = new Writer(256);
  w.str(message);
  w.str(className);
  w.str("nodejs");
  if (stack === undefined) w.u8(0);
  else {
    w.u8(1);
    w.str(stack);
  }
  w.u8(17);
  w.u64(token);
  return { status: REPLY_HOST_ERROR, bytes: Buffer.from(w.bytes()), tokens: [token] };
}

/** As today's back end: `String(v)` (so `{}` is "[object Object]"), and
 * "<unstringifiable error>" when that throws. */
function safeStringify(v: unknown): string {
  try {
    return String(v);
  } catch {
    return "<unstringifiable error>";
  }
}

/** As today's back end describes a thrown value (`describeError` in the
 * bridge): it may throw (a getter, a Proxy trap), and then the host call
 * fails as a bridge failure (see `errorAnswer`). */
function describeError(err: unknown): { className: string; message: string; stack: string | undefined } {
  if (err instanceof Error) {
    const name = err.name;
    const message = err.message;
    const stack = err.stack;
    return {
      className: typeof name === "string" && name.length > 0 ? name : err.constructor.name || "Error",
      message: typeof message === "string" && message.length > 0 ? message : safeStringify(err),
      stack: stack === null || stack === undefined ? undefined : typeof stack === "string" ? stack : safeStringify(stack),
    };
  }
  if (err !== null && typeof err === "object") {
    const n = (err as any).constructor?.name;
    return { className: typeof n === "string" && n.length > 0 && n !== "Object" ? n : "Error", message: safeStringify(err), stack: undefined };
  }
  return { className: "Error", message: safeStringify(err), stack: undefined };
}

const NONE = Symbol("none");

/** Panics the library raised -> their self-describing bytes. */
const panicBytes = new WeakMap<object, Buffer>();

/** The JS error a thrown `baml.errors.HostCallable` holds, when it is one
 * this process's callbacks threw. */
function hostErrorOf(st: State, value: unknown): unknown {
  if (classNameOf(value) !== "baml.errors.HostCallable") return NONE;
  const handle = value instanceof NativeObject ? value.fields._handle : (value as any)?._handle;
  if (!(handle instanceof HostValue)) return NONE;
  const e = st.hostValues.get(handle.token);
  // As today: what the callback threw comes back as itself (a primitive
  // too); `undefined`, and an object that could not be described, stay the
  // BamlError of their HostCallable.
  if (e === undefined || e[0] === undefined) return NONE;
  return e[0];
}

/** As today: a failure of a spawned task nobody awaited is thrown on its own
 * (an uncaught exception), a cancelled one is logged. The library reports it
 * after a collection, possibly long after its call returned. */
function reportUnhandled(st: State, status: number, data: Buffer): void {
  let error: unknown;
  try {
    st.throwCall(status, data, "spawned task", null, false);
    return;
  } catch (e) {
    error = e;
  }
  queueMicrotask(() => {
    if (error instanceof BamlCancelledError || error instanceof BamlAbortError) {
      console.error(error);
      return;
    }
    throw error;
  });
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
      const panic = new BamlPanic(`${className ?? "panic"}: ${describeThrown(value)}`, { value, className });
      // Kept so a callback that lets it propagate passes the same panic on
      // (a PANIC reply carries these bytes unchanged).
      panicBytes.set(panic, Buffer.from(data));
      throw panic;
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
    case REFUSED: {
      const msg = data.toString("utf8");
      // As today: an omitted argument is an InvalidArgument error, a function
      // value of another function type a TypeMismatch.
      if (/^missing required argument `/.test(msg)) {
        throw new BamlInvalidArgumentError(`${fqn}: ${msg}`, { value: msg, className: "baml.errors.InvalidArgument" });
      }
      if (/the function value was not issued with this parameter's exact type/.test(msg)) {
        throw new BamlError(`baml.errors.TypeMismatch: ${fqn}: ${msg}`, { value: msg, className: "baml.errors.TypeMismatch" });
      }
      throw new BamlRefusedError(`${fqn}: ${msg}`, { value: msg });
    }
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
// Handles: values the library holds for the host
// ---------------------------------------------------------------------------

/** One handle the library issued, owned by one JS object. Released with
 * `baml_lib_release` when the object is collected (a `FinalizationRegistry`)
 * or let go with `release`. A call that sends it pins it until the call ends
 * (an async call's arguments are read on a library worker after
 * `baml_lib_call` returned): a release meanwhile takes effect when the last
 * call that sent it has ended. */
class HandleRef {
  pins = 0;
  closed = false;
  constructor(
    readonly id: bigint,
    readonly st: State,
  ) {}

  close(): void {
    this.closed = true;
    if (this.pins === 0) this.free();
  }

  private freed = false;
  private free(): void {
    if (this.freed) return;
    this.freed = true;
    if (this.st === state && this.st.broken === null) this.st.lib.release(this.id);
  }

  unpin(): void {
    this.pins -= 1;
    if (this.closed && this.pins === 0) this.free();
  }

  /** The handle id, pinned for the call being encoded. */
  live(what: string): bigint {
    if (this.closed) throw new ArgError(`${what} was released: its handle is gone`);
    if (this.st !== state) throw new ArgError(`${what} belongs to another load of the library`);
    const f = currentFrame();
    if (f !== null) {
      this.pins += 1;
      f.pins.push(this);
    }
    return this.id;
  }
}

/** Object -> the handle it owns. */
const owners = new WeakMap<object, HandleRef>();
/** Function values the library returned -> their function type. */
const closureSpecs = new WeakMap<object, FnSpec>();
const finalizer = new FinalizationRegistry<HandleRef>((ref) => ref.close());

function own_(o: object, id: bigint): void {
  const ref = new HandleRef(id, state!);
  owners.set(o, ref);
  finalizer.register(o, ref, ref);
}

/** An instance of the generated class `cls` that owns handle `id`: an opaque
 * class (files, sockets, cancel tokens), or a class with a private field,
 * whose fields the library does not give (only the handle crosses). */
export function handleObj(cls: any, id: bigint): unknown {
  let o: any;
  if (cls.prototype instanceof BamlReference) o = new cls(HANDLE);
  else if (registry.handleWithMethods.has(cls)) o = new cls({});
  else o = Object.create(cls.prototype);
  // Its declared fields (a class with a private field) cannot be read: the
  // library gives only the handle. A read says so instead of `undefined`.
  for (const f of registry.handleFields.get(cls) ?? []) {
    Object.defineProperty(o, f, {
      configurable: true,
      enumerable: false,
      get() {
        throw new NativeUnavailableError(
          `${cls.name}.${f} is not available with the native back end: ${cls.name} has a private field, so it crosses as a handle and the library does not give its fields`,
        );
      },
    });
  }
  own_(o, id);
  return o;
}

/** The handle an instance of `cls` holds, pinned for this call. Only an
 * object the library returned holds one: one built in JS has nothing to
 * send. */
export function handleOf(v: unknown, cls: any, what: string): bigint {
  const ref = v !== null && (typeof v === "object" || typeof v === "function") ? owners.get(v as object) : undefined;
  if (!(v instanceof cls) || ref === undefined) {
    const kind = registry.handleFields.has(cls) ? " (it has a private field)" : "";
    throw new ArgError(
      `${what} crosses as a handle with the native back end${kind}: only an instance BAML returned can be sent, not ${v instanceof cls ? "one built in JS" : describeValue(v)}`,
    );
  }
  return ref.live(`this ${what}`);
}

/** A handle the library sent with no type (tag 12, or a function value
 * inside another value): it can be released, not used. */
class NativeHandle {
  constructor(readonly kind: number) {}
}

/** Lets go of the handle a value the library returned holds, before it is
 * collected (a call using it keeps it until that call ends). Native back end
 * only. */
export function release(v: unknown): void {
  if (v !== null && (typeof v === "object" || typeof v === "function")) owners.get(v as object)?.close();
}

// ---------------------------------------------------------------------------
// Function types: host functions and function values
// ---------------------------------------------------------------------------

/** A function type the library checks every value against: its parameter
 * names, how a host function's result and thrown value are written
 * (self-describing; `throws` is null when the type declares none, any value
 * is then taken, and false for `throws never`), and how a function value's
 * arguments are written (a count, then each argument self-describing). */
export interface FnSpec {
  readonly names: readonly string[];
  readonly ret: (v: unknown, w: Writer) => void;
  readonly throws: ((v: unknown, w: Writer) => void) | null | false;
  readonly args: (xs: unknown[], w: Writer) => void;
  readonly key: string;
  /** Every site of it: a function's describe name and a parameter index
   * (-1 for the result). */
  readonly sites: readonly [string, number][];
  /** The function type as `describe` writes it in full (parameter types,
   * result, throws), bound at load: values the library sends at a union
   * position may name their member (tag 16), read against these types. */
  described: any;
}

/** Every function type of the SDK, bound to its `describe` type at load. */
const fnSpecs: FnSpec[] = [];

export function fnSpec(
  names: readonly string[],
  ret: FnSpec["ret"],
  throws: FnSpec["throws"],
  args: FnSpec["args"],
  key: string,
  sites: readonly [string, number][],
): FnSpec {
  const spec: FnSpec = { names, ret, throws, args, key, sites, described: null };
  fnSpecs.push(spec);
  return spec;
}

let nextHostFn = 1;

/** A function-typed parameter: a function value the library returned (kind
 * 0, its handle: the library checks it was issued under this type), or a JS
 * function, which becomes a host function (kind 1). */
export function encFn(v: unknown, w: Writer, spec: FnSpec): void {
  if (typeof v !== "function") throw new ArgError(`expected a function, got ${describeValue(v)}`);
  const ref = owners.get(v);
  if (ref !== undefined && closureSpecs.has(v)) {
    w.u8(0);
    w.u64(ref.live("this BAML closure"));
    return;
  }
  const st = state ?? ensure();
  const id = nextHostFn++;
  st.hostFns.set(id, { fn: v as (...a: unknown[]) => unknown, spec, resource: null, name: (v as any).name || "anonymous" });
  currentFrame()?.hostFns.push(id);
  w.u8(1);
  w.u64(id);
}

/** A BAML function value the library returned, as today: calling it runs an
 * async call (`await f(...)`), `f.callSync(...)` blocks. Arguments go by
 * position; a trailing object carries `$baml`. Its handle is released when
 * the function is collected. */
export function closure(spec: FnSpec, id: bigint): (...args: unknown[]) => Promise<unknown> {
  const call = (args: unknown[], asynchronous: boolean): any => {
    const n = spec.names.length;
    if (args.length > n + 1) {
      throw new TypeError(
        `got ${args.length} arguments but this BAML closure accepts ${n} required arguments and one optional-arguments object`,
      );
    }
    let ctl: Controls | null = null;
    if (args.length > n) {
      const opts = args[n];
      if (opts !== null && opts !== undefined && (Array.isArray(opts) || typeof opts !== "object")) {
        throw new TypeError("optional BAML closure arguments must be passed as an object");
      }
      if (opts !== null && opts !== undefined) {
        for (const k of Object.keys(opts)) {
          if (k === "$types") {
            const t = (opts as any)[k];
            if (t != null && (typeof t !== "object" || Array.isArray(t) || Object.keys(t).length)) {
              throw new TypeError("specialized BAML callable handles do not accept $types");
            }
          } else if (k !== "$baml") throw new TypeError(`unknown optional argument ${JSON.stringify(k)}`);
        }
        ctl = controls({ $baml: own(opts, "$baml") }, [], "BAML closure");
      }
    }
    if (args.length < n) {
      // As today: the call is made and refused for the missing argument.
      const e = new BamlInvalidArgumentError(
        `baml.errors.InvalidArgument: Missing argument '${spec.names[args.length]}' for function 'BAML closure'`,
        { className: "baml.errors.InvalidArgument" },
      );
      if (asynchronous) return Promise.reject(e);
      throw e;
    }
    const values = args.slice(0, n);
    const st = state ?? ensure();
    const w = new Writer(64);
    beginArgs();
    let target: bigint;
    try {
      spec.args(values, w);
    } catch (e) {
      const fr = takeArgs();
      st.abortFrame(fr);
      if (e instanceof ArgError) throw new TypeError(`BAML closure: invalid argument: ${e.message}`);
      throw e;
    }
    const frame = takeArgs();
    // The function value itself stays pinned until the call ends (its
    // arguments' handles only until the library accepted the bytes).
    try {
      target = owners.get(f)!.live("this BAML closure");
    } catch (e) {
      st.abortFrame(frame);
      throw e instanceof ArgError ? new TypeError(e.message) : e;
    }
    const tref = owners.get(f)!;
    tref.pins += 1;
    (frame.keep ??= []).push(tref);
    const bytes = Buffer.from(w.bytes());
    const ret = (r: Reader) => decAt(spec.described?.returns, r);
    if (asynchronous) return st.runAsync(1, target, bytes, frame, ctl, "BAML closure", ret, spec.described?.throws);
    const r = st.runSync(1, target, bytes, frame, ctl, "BAML closure", spec.described?.throws);
    st.decoding++;
    try {
      return ret(r);
    } finally {
      st.decoding--;
    }
  };
  const f = async (...args: unknown[]): Promise<unknown> => await call(args, true);
  // Named `closure`, as today's.
  Object.defineProperty(f, "name", { value: "closure" });
  Object.defineProperty(f, "callSync", { value: (...args: unknown[]) => call(args, false) });
  own_(f, id);
  closureSpecs.set(f, spec);
  return f;
}

// ---------------------------------------------------------------------------
// Host values (`baml.host.Value`) and host errors
// ---------------------------------------------------------------------------

/** A value the host owns that BAML holds (`baml.host.Value`), such as the
 * `_handle` of a `baml.errors.HostCallable`: as today, only one BAML gave can
 * be sent back; `value` is the JS value it stands for. */
export class BamlHandle {
  declare readonly token: bigint;
  declare readonly value: unknown;
  constructor(token: bigint, value: unknown) {
    // Not enumerable: kept out of JSON and messages, as today's has no own
    // keys.
    Object.defineProperty(this, "token", { value: token });
    Object.defineProperty(this, "value", { value });
  }
  /** Another wrapper of the same host value (as today's `clone()`). */
  clone(): BamlHandle {
    const c = new BamlHandle(this.token, this.value);
    if (issued.has(this)) issued.add(c);
    return c;
  }
  get isHostValue(): boolean {
    return true;
  }
}

/** A host value (today's class name is `BamlHandle`). */
export { BamlHandle as HostValue };
const HostValue: typeof BamlHandle = BamlHandle;
type HostValue = BamlHandle;

/** Host value wrappers BAML gave the host (and their clones). */
const issued = new WeakSet<object>();

let nextToken = BigInt(1);
/** Values of tokens being sent, until the library takes them. */
const pendingTokenValues = new Map<bigint, unknown>();

function newToken(value: unknown): bigint {
  const t = nextToken;
  nextToken += BigInt(1);
  pendingTokenValues.set(t, value);
  return t;
}

/** A `baml.host.Value`: tag 17 and its token, counted when the library takes
 * the bytes. Only one BAML gave can be sent, as today. */
export function hostValueBytes(v: unknown, w: Writer): void {
  // Only a wrapper BAML gave (or a clone of one): one built in JS would name
  // a token the host never sent, or another value's.
  if (!(v instanceof HostValue) || !issued.has(v)) {
    throw new ArgError("baml.host.Value is built only by BAML; pass the instance you received");
  }
  const st = state ?? ensure();
  if (!st.hostValues.has(v.token)) pendingTokenValues.set(v.token, v.value);
  currentFrame()?.tokens.push(v.token);
  w.u8(17);
  w.u64(v.token);
}

/** A host value read from typed bytes (tag 17, then the token). */
export function hostValueOf(r: Reader): HostValue {
  r.u8();
  return hostValueOfToken(r.u64());
}

function hostValueOfToken(token: bigint): HostValue {
  const e = state?.hostValues.get(token);
  const hv = new HostValue(token, e === undefined ? undefined : e[0]);
  issued.add(hv);
  return hv;
}

hooks.handleObj = handleObj;
hooks.handleId = (v) => (v !== null && (typeof v === "object" || typeof v === "function") ? owners.get(v as object)?.live("this value") : undefined);
hooks.untypedHandle = (id, kind) => {
  const o = new NativeHandle(kind);
  own_(o, id);
  return o;
};
hooks.isHostValue = (v) => v instanceof HostValue;
hooks.hostValueBytes = hostValueBytes;
hooks.hostValueOfToken = hostValueOfToken;
frameHooks.abort = (f) => {
  for (const t of f.tokens) {
    if (!(state?.hostValues.has(t) ?? false)) pendingTokenValues.delete(t);
  }
  if (state !== null) state.abortFrame(f);
};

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

export function callAsync<T>(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string, decode: (r: Reader) => T): Promise<T> {
  return (state ?? ensure()).callAsync(fi, args, ctl, fqn, decode);
}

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
  abortArgs,
  badArgument,
  encodeTyped,
  fqnOf,
  hostType,
  setKey,
  BamlAbortError,
  BamlInvalidArgumentError,
  decodeTyped,
  beginArgs,
  BamlCancelledError,
  BamlCycleError,
  BamlError,
  BamlPanic,
  BamlRefusedError,
  BamlTimeoutError,
  FieldNotFoundError,
  NativeObject,
  NativeUnavailableError,
  Reader,
  ReleasedHandleError,
  TypeMismatchError,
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
  markArgs,
  own,
  registry,
  resetDerived,
  rollbackArgs,
  takeArgs,
  unavailable,
  e_int,
  e_float,
  e_bool,
  e_str,
  e_bytes,
  e_bigint,
  d_int,
  d_float,
  d_bool,
  d_str,
  d_bytes,
  d_bigint,
  d_null,
  tupleValue,
  atField,
  atIndex,
  atEntry,
  type ArgFrame,
} from "./_baml_rt.js";

export {
  BamlAbortError,
  BamlCancelledError,
  BamlClientError,
  BamlCycleError,
  BamlError,
  BamlInvalidArgumentError,
  BamlPanic,
  FieldNotFoundError,
  ReleasedHandleError,
  TypeMismatchError,
  BamlRefusedError,
  BamlTimeoutError,
  NativeObject,
  NativeUnavailableError,
} from "./_baml_rt.js";
export { own } from "./_baml_rt.js";
export type { BamlProgramInfo, NativeLib } from "./_baml_ffi.js";

/** What `_baml_codecs.ts` (generated) hands the runtime when it loads. The
 * codecs import this module, not the other way round, so the generated tree
 * has no import cycle through the runtime. */
export interface Codecs {
  FUNCS: readonly string[];
  FUNC_ARITY: readonly number[];
  WHY: Readonly<Record<string, string>>;
  /** FQN -> describe name of each generic function (absent in SDKs
   * generated before generics). */
  GENERIC?: Readonly<Record<string, string>>;
  SHAPES: string;
  OK: boolean[];
  bindClasses(st: State, byName: Map<string, any>): void;
}

let codecs: Codecs | null = null;

export function registerCodecs(c: Codecs): void {
  codecs = c;
}

// ---------------------------------------------------------------------------
// Names the generated tree imports
// ---------------------------------------------------------------------------

/** A runtime spelling of a statically known BAML type, as today's SDK takes
 * it: a primitive name (`"int"`), `String` / `Boolean` / `BigInt` /
 * `Uint8Array`, a generated class or enum, `{ class, args }`, `{ list }`,
 * `{ map: [k, v] }`, `{ optional }`, `{ union: [...] }`, `{ tuple: [...] }`,
 * or a `BamlType`. */
export type BamlTypeToken = unknown;

export interface BamlTypeMetadata {
  alias?: string;
  description?: string;
  docstring?: string;
  other?: Record<string, string>;
}

/** A type with its metadata (today's row for `reflect.Class.new`). */
export class BamlTypeMetadataRow {
  constructor(
    readonly ty: BamlType,
    readonly alias: string | null,
    readonly description: string | null,
    readonly docstring: string | null,
    readonly other: Record<string, string> = {},
  ) {}
}

/** Checks a type token's shape (what can be told without the library: the
 * classes and enums it names are looked up when it is used). */
function checkToken(token: unknown): void {
  if (token instanceof BamlType) return;
  if (token === String || token === Boolean || token === BigInt || token === Uint8Array) return;
  if (typeof token === "string") {
    if (!PRIMITIVE_TOKENS.has(token)) unsupportedToken(token);
    return;
  }
  if (typeof token === "function") return;
  if (token === null || typeof token !== "object") unsupportedToken(token);
  const t = token as any;
  if ("class" in t) {
    if (t.args !== undefined && !Array.isArray(t.args)) unsupportedToken(token);
    (t.args ?? []).forEach(checkToken);
  } else if ("list" in t) checkToken(t.list);
  else if ("map" in t) {
    if (!Array.isArray(t.map) || t.map.length !== 2) unsupportedToken(token);
    t.map.forEach(checkToken);
  } else if ("optional" in t) checkToken(t.optional);
  else if ("union" in t) {
    if (!Array.isArray(t.union) || t.union.length === 0) unsupportedToken(token);
    t.union.forEach(checkToken);
  } else if ("tuple" in t) {
    if (!Array.isArray(t.tuple) || t.tuple.length === 0) unsupportedToken(token);
    t.tuple.forEach(checkToken);
  }
  // Any other object is an enum (the generated enum object), looked up
  // when the type is used.
}

/** A BAML type as a value, as today's SDK has it: made from a type token
 * (`BamlType.from({ tuple: ["int", "string"] })`) and passed where a type
 * argument goes (`$types: { T: ... }`). Its shape is checked when it is
 * made; it is read against the loaded library (the type
 * `baml_lib_instantiate` takes) when it is used. */
export class BamlType {
  readonly #token: unknown;

  private constructor(token: unknown) {
    this.#token = token;
  }

  /** @internal The token it stands for. */
  get _token(): unknown {
    return this.#token;
  }

  static from(token: BamlType | BamlTypeToken): BamlType {
    if (token instanceof BamlType) return token;
    checkToken(token);
    return new BamlType(token);
  }

  meta(options: BamlTypeMetadata = {}): BamlTypeMetadataRow {
    return new BamlTypeMetadataRow(this, options.alias ?? null, options.description ?? null, options.docstring ?? null, {
      ...(options.other ?? {}),
    });
  }

  array(): BamlType {
    return new BamlType({ list: this.#token });
  }

  optional(): BamlType {
    return new BamlType({ optional: this.#token });
  }

  toJSON(): never {
    throw new TypeError("BamlType values are runtime handles and cannot be serialized");
  }

  toString(): string {
    return "BamlType(<opaque>)";
  }
}

function unavailableError(fqn: string, fallback?: string): NativeUnavailableError {
  const why = codecs?.WHY[fqn] ?? fallback;
  return new NativeUnavailableError(
    `\`${fqn}\` is not available on the native back end${why ? `: ${why}` : ""}`,
  );
}

/** The binding of a free function or a static method. One of three:
 * - a generic one (`generics.typeParams`): a `GenericFn`, run through
 *   `baml_lib_instantiate`;
 * - a function of another package: a `DescribedFn`, bound from the library's
 *   `describe` at its first call;
 * - a function the native library cannot run (a stream, a
 *   handle type), or a static method that only its class's type parameters
 *   make generic (no receiver carries them): calling it throws, with the
 *   reason.
 * An async binding returns a rejected promise, as any other failure would. */
export function defineFunction(
  fqn: string,
  mode?: unknown,
  required?: readonly string[],
  optional?: readonly string[],
  generics?: GenericParams,
): any {
  if ((generics?.typeParams?.length ?? 0) > 0 || (generics?.classTypeParams?.length ?? 0) > 0) {
    // A free function, or a static method: no receiver, so a static method's
    // class parameters are inferred from its arguments or named in `$types`
    // (else `unknown`).
    const g = new GenericFn(fqn, mode, required ?? [], optional ?? [], generics!.typeParams ?? [], generics!.classTypeParams ?? [], false);
    return g.bind(undefined);
  }
  if (!fqn.startsWith("user.")) {
    return new DescribedFn(fqn, mode, required ?? [], optional ?? [], false).bind(undefined);
  }
  if (mode === "async") return async (..._args: unknown[]) => Promise.reject(unavailableError(fqn));
  return (..._args: unknown[]) => {
    throw unavailableError(fqn);
  };
}

/** An instance method: the generated class field calls `.bind(this)` on it.
 * Its class's type arguments come from the receiver's `$types`, its own from
 * the call's `$types` option or the values, as today. */
export function defineInstanceFunction(
  fqn: string,
  mode?: unknown,
  required?: readonly string[],
  optional?: readonly string[],
  generics?: GenericParams,
): any {
  const own0 = generics?.typeParams ?? [];
  const cls = generics?.classTypeParams ?? [];
  if (own0.length > 0 || cls.length > 0) {
    const g = new GenericFn(fqn, mode, (required ?? []).slice(1), optional ?? [], own0, cls, true);
    return { bind: (self: unknown) => g.bind(self) };
  }
  if (!fqn.startsWith("user.")) {
    const d = new DescribedFn(fqn, mode, (required ?? []).slice(1), optional ?? [], true);
    return { bind: (self: unknown) => d.bind(self) };
  }
  const f = defineFunction(fqn, mode);
  return { bind: () => f };
}

/** A function of another package: the library exports it (by default
 * `baml.spawn.CancelToken`; a library packed with
 * `BAML_BOUNDARY_EXPORT_PACKAGES` exports more), bound from `describe` at
 * its first call, its arguments and result coded from `describe`. */
class DescribedFn {
  constructor(
    readonly fqn: string,
    readonly mode: unknown,
    readonly required: readonly string[],
    readonly optional: readonly string[],
    readonly instance: boolean,
  ) {}

  bind(self: unknown): (...args: unknown[]) => unknown {
    if (this.mode === "async") {
      return async (...args: unknown[]) => {
        const [st, fid, bytes, frame, ctl, dec, throwsType] = this.prepare(self, args);
        return await st.runAsync(0, fid, bytes, frame, ctl, this.fqn, dec, throwsType);
      };
    }
    return (...args: unknown[]) => {
      const [st, fid, bytes, frame, ctl, dec, throwsType] = this.prepare(self, args);
      const r = st.runSync(0, fid, bytes, frame, ctl, this.fqn, throwsType);
      st.decoding++;
      try {
        return dec(r);
      } finally {
        st.decoding--;
      }
    };
  }

  private prepare(self: unknown, args: unknown[]): [State, number, Uint8Array, ArgFrame, Controls | null, (r: Reader) => unknown, any] {
    const limit = this.required.length;
    if (args.length > limit + 1) {
      throw new TypeError(
        `got ${args.length} positional arguments but only ${limit} positional parameter names (${JSON.stringify(this.required)})`,
      );
    }
    const opts = args.length > limit ? args[limit] : undefined;
    const ctl = controls(opts, this.optional, this.fqn);
    resolveTypesOption(opts === undefined ? undefined : own(opts, "$types"), []);
    const st = ensure();
    const entry = describedEntry(st, this.fqn);
    if (entry === undefined) {
      throw new NativeUnavailableError(
        `\`${this.fqn}\` is not available on the native back end: the library does not export it ` +
          "(of other packages a library exports `baml.spawn.CancelToken` unless it is packed with BAML_BOUNDARY_EXPORT_PACKAGES)",
      );
    }
    if ((entry.type_params ?? 0) > 0) {
      throw new NativeUnavailableError(
        `\`${this.fqn}\` is not available on the native back end: the library describes it as generic, ` +
          "but this SDK was generated without its type parameters (regenerate the SDK)",
      );
    }
    const kwargs = new Map<string, unknown>();
    if (this.instance) kwargs.set("self", self);
    for (let i = 0; i < Math.min(args.length, limit); i++) {
      if (args[i] !== undefined) kwargs.set(this.required[i], args[i]);
    }
    if (opts !== undefined) {
      for (const n of this.optional) {
        const v = own(opts, n);
        if (v !== undefined) kwargs.set(n, v);
      }
    }
    const [encs, dec] = callCodecs(st, entry);
    const [bytes, frame] = encodeParams(this.fqn, entry.params, encs, kwargs);
    return [st, entry.id, bytes, frame, ctl, dec, entry.throws ?? null];
  }
}

/** The describe entry of a function of another package, by qualified name
 * (a method by its class, `method_of`, and its own name); undefined when
 * the library does not export it. */
function describedEntry(st: State, fqn: string): any {
  const g = gen(st);
  const key = `described:${fqn}`;
  if (g.entries.has(key)) return g.entries.get(key);
  const dot = fqn.lastIndexOf(".");
  const clsQn = fqn.slice(0, dot);
  const meth = fqn.slice(dot + 1);
  let e: any;
  for (const f of st.describe.functions) {
    const mo = f.method_of;
    // A method of an interface implementation is found by its export name
    // (`<Dog as Animal>.speak`); its class's own `speak` has the short one.
    if (mo !== null && mo !== undefined && f.interface === undefined) {
      if (st.describe.types[mo]?.qualified_name === clsQn && String(f.name).split(".").pop() === meth) {
        e = f;
        break;
      }
    } else if (f.qualified_name === fqn || f.name === fqn) {
      e = f;
      break;
    }
  }
  g.entries.set(key, e);
  return e;
}

/** Argument bytes, each parameter by its encoder (`encs`, from its describe
 * type), with the frame of what they send (handles pinned, host functions
 * registered). */
function encodeParams(fqn: string, params: any[], encs: readonly Enc[], kwargs: Map<string, unknown>): [Uint8Array, ArgFrame] {
  const w = new Writer(64);
  beginArgs();
  let i = 0;
  try {
    for (; i < params.length; i++) {
      const p = params[i];
      if (kwargs.has(p.name)) {
        w.u8(1);
        encs[i](kwargs.get(p.name), w);
      } else if (p.has_default) {
        w.u8(0);
      } else {
        // `undefined` for a nullable parameter is `null`, as today.
        w.u8(1);
        encs[i](null, w);
      }
    }
  } catch (e) {
    abortArgs();
    throw badArgument(fqn, e, params[i]?.name);
  }
  return [w.bytes(), takeArgs()];
}

/** Generic-binding contract of a callable, as today's back end takes it:
 * `typeParams` are the callee's own `<...>` (the `$types` option binds
 * them), `classTypeParams` its generic class's (bound from the receiver's
 * `$types` field). */
export interface GenericParams {
  typeParams?: readonly string[];
  classTypeParams?: readonly string[];
}

// ---------------------------------------------------------------------------
// Generic functions: a derived function per list of type arguments
// (`baml_lib_instantiate`), its description driving the encode and decode.
// ---------------------------------------------------------------------------

const NOT_INSTANTIABLE = 9;
/** OR-ed into a call's target kind: its argument bytes start with an
 * options block. */
const TARGET_OPTIONS = 0x100;

/** What generic calls derive from one load of the library: a new load
 * starts afresh (derived ids belong to one library state). */
type GenState = {
  derived: Map<string, [number | bigint, any]>;
  entries: Map<string, any>;
  hostNames: Map<unknown, string> | null;
  byQn: Map<string, any>;
  /** Codecs built from describe types, by type. */
  encoders: Map<string, Enc>;
  decoders: Map<string, (r: Reader) => any>;
  /** Per described function or instance (its describe entry): its
   * parameters' encoders and its result's decoder. */
  calls: WeakMap<object, [Enc[], (r: Reader) => any]>;
};
const genStates: WeakMap<State, GenState> = new WeakMap();

function gen(st: State): GenState {
  let g = genStates.get(st);
  if (g === undefined) {
    g = { derived: new Map(), entries: new Map(), hostNames: null, byQn: new Map(), encoders: new Map(), decoders: new Map(), calls: new WeakMap() };
    for (const t of st.describe.types) g.byQn.set(t.qualified_name, t);
    genStates.set(st, g);
  }
  return g;
}

/** Host class or enum -> describe name. */
function hostNames(st: State): Map<unknown, string> {
  const g = gen(st);
  if (g.hostNames === null) {
    g.hostNames = new Map();
    for (const qn of Object.keys(registry.names)) {
      const h = hostType(qn);
      if (h !== undefined && h !== null && (typeof h === "function" || typeof h === "object")) g.hostNames.set(h, qn);
    }
  }
  return g.hostNames;
}

/** A stable key of a describe type (equality of two types). */
function tkey(t: any): string {
  if (t === null || typeof t !== "object") return JSON.stringify(t);
  if (Array.isArray(t)) return `[${t.map(tkey).join(",")}]`;
  return `{${Object.keys(t)
    .filter((k) => k !== "id" && k !== "name")
    .sort()
    .map((k) => `${JSON.stringify(k)}:${tkey(t[k])}`)
    .join(",")}}`;
}

function unsupportedToken(token: unknown): never {
  const rendered =
    typeof token === "function" ? token.name || "<anonymous constructor>" : Object.prototype.toString.call(token);
  throw new TypeError(`unsupported TypeScript type token: ${rendered}`);
}

const PRIMITIVE_TOKENS = new Set(["int", "float", "string", "bool", "null", "bytes", "bigint"]);

/** A type token (`'int'`, `{ list: T }`, a generated class...) as a
 * describe type, as `baml_lib_instantiate` takes type arguments. */
function descOfToken(st: State, token: any): any {
  if (token instanceof BamlType) return descOfToken(st, token._token);
  if (token === String) return { kind: "string" };
  if (token === Boolean) return { kind: "bool" };
  if (token === BigInt) return { kind: "bigint" };
  if (token === Uint8Array) return { kind: "bytes" };
  if (typeof token === "string") {
    if (PRIMITIVE_TOKENS.has(token)) return { kind: token };
    return unsupportedToken(token);
  }
  if (typeof token === "function") return namedDesc(st, token, []);
  if (token !== null && typeof token === "object") {
    if ("class" in token) {
      const args = token.args === undefined ? [] : token.args;
      if (!Array.isArray(args)) return unsupportedToken(token);
      return namedDesc(st, token.class, args);
    }
    if ("list" in token) return { kind: "list", of: descOfToken(st, token.list) };
    if ("map" in token) {
      if (!Array.isArray(token.map) || token.map.length !== 2) return unsupportedToken(token);
      return { kind: "map", key: descOfToken(st, token.map[0]), value: descOfToken(st, token.map[1]) };
    }
    if ("optional" in token) return { kind: "optional", of: descOfToken(st, token.optional) };
    if ("union" in token) {
      if (!Array.isArray(token.union)) return unsupportedToken(token);
      return { kind: "union", members: token.union.map((m: any) => descOfToken(st, m)) };
    }
    if ("tuple" in token) {
      if (!Array.isArray(token.tuple) || token.tuple.length === 0) return unsupportedToken(token);
      return { kind: "tuple", items: token.tuple.map((m: any) => descOfToken(st, m)) };
    }
    if (hostNames(st).has(token)) return namedDesc(st, token, []);
  }
  return unsupportedToken(token);
}

function namedDesc(st: State, host: unknown, args: readonly unknown[]): any {
  const qn = hostNames(st).get(host);
  if (qn === undefined) return unsupportedToken(host);
  const t = gen(st).byQn.get(qn);
  const node: any = { kind: t?.kind === "enum" ? "enum" : "class", qualified_name: qn };
  if (args.length > 0) node.args = args.map((a) => descOfToken(st, a));
  return node;
}

/** A describe type as today's type token (a generic instance's `$types`);
 * undefined when it has none. */
function tokenOfDesc(st: State, t: any): any {
  switch (t?.kind) {
    case "int":
    case "float":
    case "string":
    case "bool":
    case "null":
    case "bytes":
      return t.kind;
    case "bigint":
      return BigInt;
    case "list": {
      const of = tokenOfDesc(st, t.of);
      return of === undefined ? undefined : { list: of };
    }
    case "map": {
      const k = tokenOfDesc(st, t.key);
      const v = tokenOfDesc(st, t.value);
      return k === undefined || v === undefined ? undefined : { map: [k, v] };
    }
    case "optional": {
      const of = tokenOfDesc(st, t.of);
      return of === undefined ? undefined : { optional: of };
    }
    case "tuple":
    case "union": {
      const items = (t.kind === "tuple" ? t.items : t.members).map((x: any) => tokenOfDesc(st, x));
      if (items.some((x: any) => x === undefined)) return undefined;
      return t.kind === "tuple" ? { tuple: items } : { union: items };
    }
    case "class":
    case "enum": {
      const qn = t.id !== undefined ? st.describe.types[t.id]?.qualified_name : t.qualified_name;
      const host = qn === undefined ? undefined : hostType(qn);
      if (host === undefined || host === null) return undefined;
      if (!t.args || t.args.length === 0) return host;
      const args = t.args.map((a: any) => tokenOfDesc(st, a));
      return args.some((a: any) => a === undefined) ? undefined : { class: host, args };
    }
  }
  return undefined;
}

/** The join of describe types a position showed: one type, or a flat union
 * of the distinct ones in order (null when there are none). */
function join(types: any[]): any {
  const out: any[] = [];
  const keys = new Set<string>();
  for (const t of types) {
    for (const m of t.kind === "union" ? t.members : [t]) {
      const k = tkey(m);
      if (!keys.has(k)) {
        keys.add(k);
        out.push(m);
      }
    }
  }
  if (out.length === 0) return null;
  const nullable = keys.has(tkey({ kind: "null" })) && out.length > 1;
  const rest = nullable ? out.filter((m) => m.kind !== "null") : out;
  const core = rest.length === 1 ? rest[0] : { kind: "union", members: rest };
  return nullable ? { kind: "optional", of: core } : core;
}

const TWO63 = 9223372036854775808;

/** The generated class of an instance (through its prototype chain) and
 * its describe name, or undefined. */
function classOfValue(st: State, v: object): [any, string] | undefined {
  const names = hostNames(st);
  for (let p = Object.getPrototypeOf(v); p !== null && p !== Object.prototype; p = Object.getPrototypeOf(p)) {
    const ctor = Object.getOwnPropertyDescriptor(p, "constructor")?.value;
    const qn = names.get(ctor);
    if (qn !== undefined) return [ctor, qn];
  }
  return undefined;
}

/** The type a host value has, as a describe type (for inference); null
 * when the value says nothing (an empty container, an object the library
 * lists no class for). */
function descOfValue(st: State, v: any): any {
  if (v === null || v === undefined) return { kind: "null" };
  switch (typeof v) {
    case "boolean":
      return { kind: "bool" };
    case "number":
      return Number.isInteger(v) && v >= -TWO63 && v < TWO63 ? { kind: "int" } : { kind: "float" };
    case "string":
      return { kind: "string" };
    case "bigint":
      return { kind: "bigint" };
    case "function":
      return null;
  }
  if (v instanceof Uint8Array) return { kind: "bytes" };
  if (Array.isArray(v)) {
    const el = join(v.map((x) => descOfValue(st, x)).filter((t) => t !== null));
    return el === null ? null : { kind: "list", of: el };
  }
  const proto = Object.getPrototypeOf(v);
  if (proto === Object.prototype || proto === null) {
    const el = join(
      Object.keys(v)
        .map((k) => descOfValue(st, v[k]))
        .filter((t) => t !== null),
    );
    return el === null ? null : { kind: "map", key: { kind: "string" }, value: el };
  }
  const found = classOfValue(st, v);
  if (found === undefined) {
    // As today: a host object with no BAML form is refused before the call.
    if (v instanceof HostValue || owners.has(v)) return null;
    throw new NoBamlType(Object.getPrototypeOf(v)?.constructor?.name || "Object");
  }
  const [ctor, qn] = found;
  const entry = gen(st).byQn.get(qn);
  const node: any = { kind: entry?.kind === "enum" ? "enum" : "class", qualified_name: qn };
  const n = entry?.type_params ?? 0;
  if (n > 0) {
    // Its type arguments from `$types` when it carries them all, else from
    // its fields, as today's engine reads them.
    const names: readonly string[] | undefined = ctor.$generic;
    const tys = receiverTypes(v);
    if (names !== undefined && tys !== undefined && names.every((x) => tys[x] !== undefined)) {
      node.args = names.map((x) => descOfToken(st, tys[x]));
      return node;
    }
    const obs: [any, boolean][][] = Array.from({ length: n }, () => []);
    for (const f of entry.fields ?? []) infer(st, f.type, own(v, f.name), obs, false);
    const args: any[] = [];
    for (const o of obs) {
      const got = resolveObs(o, null);
      if (got === null) return node;
      args.push(got);
    }
    node.args = args;
  }
  return node;
}

/** A value inference cannot type: an object with no BAML form. */
class NoBamlType extends TypeError {}

function isParam(t: any): boolean {
  return t?.kind === "erased" && t.type_param !== undefined;
}

/** Records, per type parameter `tmpl` mentions, the type the host value `v`
 * shows there and whether the position is invariant (inside a container or
 * a class argument). */
function infer(st: State, tmpl: any, v: any, obs: [any, boolean][][], invariant: boolean): void {
  const k = tmpl?.kind;
  if (isParam(tmpl)) {
    const t = descOfValue(st, v);
    if (tmpl.type_param < obs.length && t !== null) obs[tmpl.type_param].push([t, invariant]);
    return;
  }
  if (k === "optional") {
    if (v === null || v === undefined) {
      // A null under `T | ... | null`: the parameters only that union names
      // bind `never` unless something else binds them.
      const inner = tmpl.of;
      for (const m of inner.kind === "union" ? inner.members : [inner]) {
        if (isParam(m) && m.type_param < obs.length) obs[m.type_param].push([{ kind: "never" }, false]);
      }
      return;
    }
    return infer(st, tmpl.of, v, obs, invariant);
  }
  if (v === null || v === undefined) return;
  if (k === "list" && Array.isArray(v)) {
    const el = descOfValue(st, v);
    if (el !== null && isParam(tmpl.of)) record(tmpl.of, el.of, obs, true);
    else for (const x of v) infer(st, tmpl.of, x, obs, true);
  } else if (k === "map" && typeof v === "object" && !Array.isArray(v)) {
    const el = descOfValue(st, v);
    if (el !== null && el.kind === "map" && isParam(tmpl.value)) record(tmpl.value, el.value, obs, true);
    else for (const key of Object.keys(v)) infer(st, tmpl.value, v[key], obs, true);
  } else if (k === "tuple" && Array.isArray(v)) {
    tmpl.items.forEach((t: any, i: number) => {
      if (i < v.length) infer(st, t, v[i], obs, invariant);
    });
  } else if (k === "union") {
    const params = tmpl.members.filter(isParam);
    // With two parameters in one union a value cannot say which it is.
    if (params.length === 1) {
      const got = descOfValue(st, v);
      const concrete = new Set(tmpl.members.filter((m: any) => !isParam(m)).map(tkey));
      if (got !== null && !concrete.has(tkey(got))) infer(st, params[0], v, obs, invariant);
      // A concrete sibling takes the value: nothing pins the parameter,
      // which binds `never` unless something else does.
      else if (got !== null && params[0].type_param < obs.length) obs[params[0].type_param].push([{ kind: "never" }, false]);
    }
  } else if (k === "class" && tmpl.args?.length) {
    const got = descOfValue(st, v);
    if (got?.args) tmpl.args.forEach((t: any, i: number) => i < got.args.length && record(t, got.args[i], obs, true));
  }
}

/** `t` (a describe type) seen where `tmpl` stands. */
function record(tmpl: any, t: any, obs: [any, boolean][][], invariant: boolean): void {
  if (isParam(tmpl)) {
    if (tmpl.type_param < obs.length) obs[tmpl.type_param].push([t, invariant]);
  } else if (tmpl?.kind === t?.kind) {
    for (const key of ["of", "key", "value"]) {
      if (tmpl[key] !== undefined && t[key] !== undefined) record(tmpl[key], t[key], obs, true);
    }
    const a = tmpl.args ?? [];
    const b = t.args ?? [];
    for (let i = 0; i < Math.min(a.length, b.length); i++) record(a[i], b[i], obs, true);
    const ta = tmpl.items ?? [];
    const tb = t.items ?? [];
    for (let i = 0; i < Math.min(ta.length, tb.length); i++) record(ta[i], tb[i], obs, invariant);
  }
}

/** One type parameter's binding from its observations: the invariant ones
 * must agree and take every covariant one; covariant ones alone join.
 * `conflict(detail)` throws when they cannot be reconciled. */
function resolveObs(o: [any, boolean][], conflict: ((detail: string) => never) | null): any {
  const inv: any[] = [];
  for (const [t, invariant] of o) if (invariant && !inv.some((x) => tkey(x) === tkey(t))) inv.push(t);
  const cov = o.filter(([t, invariant]) => !invariant && t.kind !== "never").map(([t]) => t);
  if (inv.length > 1) {
    if (conflict !== null) conflict(`It was seen as ${JSON.stringify(inv[0])} and as ${JSON.stringify(inv[1])}.`);
    return null;
  }
  if (inv.length === 1) {
    const allowed = new Set((inv[0].kind === "union" ? inv[0].members : [inv[0]]).map(tkey));
    for (const t of cov) {
      if (tkey(t) !== tkey(inv[0]) && !allowed.has(tkey(t))) {
        if (conflict !== null) conflict(`It was seen as ${JSON.stringify(inv[0])} and as ${JSON.stringify(t)}.`);
        return null;
      }
    }
    return inv[0];
  }
  if (cov.length > 0) return join(cov);
  if (o.some(([t]) => t.kind === "never")) return { kind: "never" };
  return null;
}

const DESC_KIND_RANK: Record<string, number> = {
  bool: 0,
  int: 1,
  bigint: 2,
  float: 3,
  string: 4,
  bytes: 5,
  literal: 6,
  class: 7,
  enum: 8,
  list: 9,
  map: 10,
  tuple: 11,
  function: 12,
  future: 13,
  type: 14,
  host_value: 15,
  unknown: 16,
  erased: 17,
};

function normalizeDescType(t: any): any {
  if (t === null || typeof t !== "object" || Array.isArray(t)) return t;
  if (t.kind === "optional") {
    const inner = normalizeDescType(t.of);
    if (inner?.kind === "optional" || inner?.kind === "null") return inner;
    return { kind: "optional", of: inner };
  }
  if (t.kind === "union") {
    const flat: [number, string, any][] = [];
    const seen = new Set<string>();
    let nullable = false;
    const add = (m: any): void => {
      const nm = normalizeDescType(m);
      if (nm === null || typeof nm !== "object") return;
      if (nm.kind === "null") {
        nullable = true;
      } else if (nm.kind === "optional") {
        nullable = true;
        add(nm.of);
      } else if (nm.kind === "union") {
        for (const sub of nm.members ?? []) add(sub);
      } else {
        const key = tkey(nm);
        if (!seen.has(key)) {
          seen.add(key);
          flat.push([DESC_KIND_RANK[nm.kind] ?? 99, key, nm]);
        }
      }
    };
    for (const m of t.members ?? []) add(m);
    if (flat.length === 0) return { kind: "null" };
    flat.sort((a, b) => (a[0] !== b[0] ? a[0] - b[0] : a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0));
    const members = flat.map((x) => x[2]);
    const core = members.length === 1 ? members[0] : { kind: "union", members };
    return nullable ? { kind: "optional", of: core } : core;
  }
  return t;
}

/** `t` with each type parameter `i` replaced by `args[i]` (a class's fields
 * over its parameters), normalized to match the library's substituted wire layout. */
function subst(t: any, args: readonly any[]): any {
  if (Array.isArray(t)) return t.map((x) => subst(x, args));
  if (t === null || typeof t !== "object") return t;
  if (isParam(t) && t.type_param < args.length) return normalizeDescType(args[t.type_param]);
  const out: any = {};
  for (const k of Object.keys(t)) out[k] = subst(t[k], args);
  return normalizeDescType(out);
}

// ---------------------------------------------------------------------------
// Codecs of describe types (a generic function's instance, a function of
// another package): built once per library state from the generated codecs
// (a class the SDK has keeps its own encoder and decoder) and small
// combinators, cached by type and per call.
// ---------------------------------------------------------------------------

/** The parameters' encoders and the result's decoder of a describe entry
 * (a function of another package, or a generic function's instance). */
function callCodecs(st: State, entry: any): [Enc[], (r: Reader) => any] {
  const g = gen(st);
  let hit = g.calls.get(entry);
  if (hit === undefined) {
    hit = [(entry.params ?? []).map((p: any) => encOf(st, p.type)), decOf(st, entry.returns)];
    g.calls.set(entry, hit);
  }
  return hit;
}

const PRIMITIVE_ENCODERS: Record<string, Enc> = {
  int: e_int,
  float: e_float,
  bool: e_bool,
  string: e_str,
  bytes: e_bytes,
  bigint: e_bigint,
};
const PRIMITIVE_DECODERS: Record<string, (r: Reader) => any> = {
  int: d_int,
  float: d_float,
  bool: d_bool,
  string: d_str,
  bytes: d_bytes,
  bigint: d_bigint,
  null: d_null,
  never: d_null,
};

/** The encoder of describe type `t` (typed form). */
function encOf(st: State, t: any): Enc {
  const cache = gen(st).encoders;
  const key = JSON.stringify(t);
  let e = cache.get(key);
  if (e === undefined) {
    // A class may name itself: the entry exists before its fields are built.
    let real: Enc | null = null;
    cache.set(key, (v, w) => real!(v, w));
    real = buildEnc(st, t);
    cache.set(key, real);
    e = real;
  }
  return e;
}

/** The decoder of describe type `t` (typed form). */
function decOf(st: State, t: any): (r: Reader) => any {
  const cache = gen(st).decoders;
  const key = JSON.stringify(t);
  let d = cache.get(key);
  if (d === undefined) {
    let real: ((r: Reader) => any) | null = null;
    cache.set(key, (r) => real!(r));
    real = buildDec(st, t);
    cache.set(key, real);
    d = real;
  }
  return d;
}

function buildEnc(st: State, t: any): Enc {
  const prim = PRIMITIVE_ENCODERS[t.kind];
  if (prim !== undefined) return prim;
  switch (t.kind) {
    case "optional": {
      const inner = encOf(st, t.of);
      return (v, w) => {
        if (v === null || v === undefined) return w.u8(0);
        w.u8(1);
        inner(v, w);
      };
    }
    case "never":
      return (v) => {
        if (v !== null && v !== undefined) throw new ArgError(`${describeValue(v)} cannot cross as never`);
      };
    case "union": {
      const members: any[] = t.members;
      // Only an instance of a generic class needs its member named (tag 16):
      // the self-describing form has no place for its type arguments.
      const generic = members.some((m) => m.kind === "class" && (registry.types[m.id]?.type_params ?? 0) > 0);
      if (!generic) return encAny;
      const typed = members.map((m) => encOf(st, m));
      return (v, w) => {
        const i = genericMember(st, members, v);
        if (i < 0) return encAny(v, w);
        w.u8(16);
        w.u32(i);
        typed[i](v, w);
      };
    }
    case "list": {
      const prims: Record<string, (w: Writer, v: unknown[]) => void> = {
        int: (w, v) => w.i64List(v),
        float: (w, v) => w.f64List(v),
        bool: (w, v) => w.boolList(v),
      };
      const list = prims[t.of.kind];
      if (list !== undefined) {
        return (v, w) => {
          if (!Array.isArray(v)) throw new ArgError(`expected an array, got ${describeValue(v)}`);
          list(w, v);
        };
      }
      const inner = encOf(st, t.of);
      return (v, w) => {
        if (!Array.isArray(v)) throw new ArgError(`expected an array, got ${describeValue(v)}`);
        const n = v.length;
        w.u32(n);
        let i = 0;
        try {
          for (; i < n; i++) inner(v[i], w);
        } catch (e) {
          atIndex(e, i);
          throw e;
        }
      };
    }
    case "map": {
      const ke = encOf(st, t.key);
      const ve = encOf(st, t.value);
      // Object keys are strings; an int-keyed map converts back.
      const numeric = t.key.kind === "int" || t.key.kind === "float";
      return (v, w) => {
        const proto = v !== null && typeof v === "object" ? Object.getPrototypeOf(v) : undefined;
        if (proto !== Object.prototype && proto !== null) throw new ArgError(`expected a map, got ${describeValue(v)}`);
        const keys = Object.keys(v);
        w.u32(keys.length);
        for (const k of keys) {
          try {
            ke(numeric ? Number(k) : k, w);
          } catch (e) {
            atEntry(e, k, false);
            throw e;
          }
          try {
            ve(v[k], w);
          } catch (e) {
            atEntry(e, k, true);
            throw e;
          }
        }
      };
    }
    case "tuple": {
      const items: Enc[] = t.items.map((it: any) => encOf(st, it));
      const n = items.length;
      return (v, w) => {
        if (!Array.isArray(v) || v.length !== n) throw new ArgError(`expected a tuple of ${n}`);
        let i = 0;
        try {
          for (; i < n; i++) items[i](v[i], w);
        } catch (e) {
          atIndex(e, i);
          throw e;
        }
      };
    }
    case "class": {
      const entry = registry.types[t.id];
      const host = entry === undefined ? undefined : hostType(entry.qualified_name);
      if (!t.args || t.args.length === 0) {
        // The SDK's own encoder of the class when it has one (it takes an
        // instance, with its method fields, or a plain object).
        const c = host === undefined ? undefined : registry.sdClass.get(host);
        if (c !== undefined) return c[1];
        return (v, w) => encodeTyped(t, v, w);
      }
      const names: string[] = (entry.fields ?? []).map((f: any) => f.name);
      const fields: [string, Enc, boolean][] = (entry.fields ?? []).map((f: any) => {
        const ft = subst(f.type, t.args);
        return [f.name, encOf(st, ft), ft.kind === "optional" || ft.kind === "null"];
      });
      return (v, w) => {
        if (v === null || typeof v !== "object") throw new ArgError(`expected a ${entry.qualified_name}, got ${describeValue(v)}`);
        // An instance's own keys include its method fields.
        const extra = typeof host === "function" && v instanceof host ? [] : Object.keys(v).filter((k) => !names.includes(k));
        if (registry.bad.has(entry.qualified_name) || extra.length > 0) {
          throw new ArgError(
            `${entry.qualified_name} cannot be sent: the library was built from another version of the program ` +
              `(fields [${names}] in the library, [${Object.keys(v)}] in this value)`,
          );
        }
        for (const [name, fe, nullable] of fields) {
          const x = own(v, name);
          if (x === undefined && !nullable) throw new ArgError(`${entry.qualified_name} requires field \`${name}\``);
          try {
            fe(x, w);
          } catch (e) {
            atField(e, name);
            throw e;
          }
        }
      };
    }
  }
  if (t.kind === "function") {
    const spec = describedFnSpec(st, t);
    if (spec !== null) return (v, w) => encFn(v, w, spec);
  }
  // Leaves the SDK has no generated codec for here (a literal, an enum by
  // its describe variants, a handle, a host value, `unknown`).
  return (v, w) => encodeTyped(t, v, w);
}

/** The function type `t` of a generic function's derived description (a
 * host function or a function value in its arguments, a function value in
 * its result), as a FnSpec: arguments and results self-describing, bound
 * to `t` for what the library sends. Null when `t` has no parts. */
function describedFnSpec(st: State, t: any): FnSpec | null {
  const full = t.params !== undefined ? t : t.signature ? { kind: "function", ...t.signature } : null;
  if (full === null) return null;
  const key = st.ckey(full);
  let spec = describedFnSpecs.get(key);
  if (spec === undefined) {
    const n: number = (full.params ?? []).length;
    const thrown = full.throws?.kind;
    spec = {
      names: Array.from({ length: n }, (_, i) => `arg${i}`),
      ret: encAny,
      throws: thrown === undefined || thrown === "unknown" ? null : thrown === "never" ? false : encAny,
      args: (xs: unknown[], w: Writer) => {
        w.u32(xs.length);
        for (const x of xs) encAny(x, w);
      },
      key,
      sites: [],
      described: full,
    };
    describedFnSpecs.set(key, spec);
  }
  return spec;
}

const describedFnSpecs = new Map<string, FnSpec>();

function buildDec(st: State, t: any): (r: Reader) => any {
  const prim = PRIMITIVE_DECODERS[t.kind];
  if (prim !== undefined) return prim;
  switch (t.kind) {
    case "optional": {
      const inner = decOf(st, t.of);
      return (r) => (r.u8() ? inner(r) : null);
    }
    case "list": {
      const inner = decOf(st, t.of);
      return (r) => {
        const n = r.u32();
        const out: unknown[] = new Array(n);
        for (let i = 0; i < n; i++) out[i] = inner(r);
        return out;
      };
    }
    case "map": {
      const kd = decOf(st, t.key);
      const vd = decOf(st, t.value);
      return (r) => {
        const n = r.u32();
        const out: Record<string, unknown> = Object.create(null);
        for (let i = 0; i < n; i++) {
          const k = kd(r);
          setKey(out, String(k), vd(r));
        }
        return out;
      };
    }
    case "tuple": {
      const items: ((r: Reader) => any)[] = t.items.map((it: any) => decOf(st, it));
      return (r) => tupleValue(items.map((d) => d(r)));
    }
    case "union": {
      const members: ((r: Reader) => any)[] = t.members.map((m: any) => decOf(st, m));
      return (r) => members[r.u32()](r);
    }
    case "class": {
      if (!t.args || t.args.length === 0) {
        // An opaque class the SDK's codecs never reached (a `CancelToken`
        // of a function bound from describe): its handle, as its class.
        const e = registry.types[t.id];
        if (e?.kind === "opaque" && !registry.handleClass.has(t.id)) {
          return (r) => {
            const cls = hostType(e.qualified_name);
            const id = r.u64();
            return typeof cls === "function" ? handleObj(cls, id) : hooks.untypedHandle(id, 2);
          };
        }
        const own_ = registry.classDec.get(t.id);
        if (own_ !== undefined) return own_;
        return (r) => decodeTyped(t, r);
      }
      const entry = registry.types[t.id];
      const fields: [string, (r: Reader) => any][] = (entry.fields ?? []).map((f: any) => [f.name, decOf(st, subst(f.type, t.args))]);
      const qn = entry.qualified_name;
      const tokens = t.args.map((a: any) => tokenOfDesc(st, a));
      return (r) => {
        const values: Record<string, unknown> = {};
        for (const [name, fd] of fields) setKey(values, name, fd(r));
        const cls = registry.bad.has(qn) ? undefined : hostType(qn);
        if (typeof cls !== "function") return new NativeObject(fqnOf(qn), values);
        if (!registry.classQn.has(cls)) registry.classQn.set(cls, qn);
        // `new`, as the generated decoders build instances: a class's
        // instance methods are fields its constructor binds.
        const o = new cls({});
        for (const k of Object.keys(values)) setKey(o, k, values[k]);
        const names: readonly string[] | undefined = cls.$generic;
        if (names !== undefined && names.length === tokens.length && tokens.every((x: any) => x !== undefined)) {
          const types: Record<string, unknown> = {};
          names.forEach((n, i) => (types[n] = tokens[i]));
          Object.defineProperty(o, "$types", { value: types, enumerable: false, writable: true, configurable: true });
        }
        return o;
      };
    }
  }
  if (t.kind === "function") {
    const spec = describedFnSpec(st, t);
    if (spec !== null) return (r) => closure(spec, r.u64());
  }
  return (r) => decodeTyped(t, r);
}

/** A describe type with classes and enums by qualified name (ids and
 * display names dropped), for comparing types. */
function normT(t: any): any {
  if (Array.isArray(t)) return t.map(normT);
  if (t === null || typeof t !== "object") return t;
  const out: any = {};
  for (const k of Object.keys(t)) if (k !== "id" && k !== "name") out[k] = normT(t[k]);
  if (t.id !== undefined && (t.kind === "class" || t.kind === "enum")) out.qualified_name = registry.types[t.id]?.qualified_name;
  return out;
}

/** The member index of a union that an instance of a generic class is, or
 * -1 (anything else crosses self-describing). */
function genericMember(st: State, members: any[], v: any): number {
  if (v === null || typeof v !== "object" || Array.isArray(v)) return -1;
  let got: any;
  try {
    got = descOfValue(st, v);
  } catch {
    return -1;
  }
  if (got?.kind !== "class" || !(gen(st).byQn.get(got.qualified_name)?.type_params > 0)) return -1;
  const want = tkey(normT(got));
  const same: number[] = [];
  members.forEach((m, i) => {
    if (m.kind === "class" && normT(m).qualified_name === got.qualified_name) same.push(i);
  });
  for (const i of same) if (tkey(normT(members[i])) === want) return i;
  return same.length === 1 ? same[0] : -1;
}

/** The derived function of generic function `fid` for `targs` (describe
 * types): its id and description, cached on the library state. */
function instantiate(st: State, fid: number, targs: any[]): [number | bigint, any] {
  const g = gen(st);
  const raw = JSON.stringify(targs);
  const key = `${fid}\u0000${raw}`;
  const hit = g.derived.get(key);
  if (hit !== undefined) return hit;
  const f = st.lib.instantiate;
  if (f === undefined) {
    throw new NativeUnavailableError(
      `generic functions are not available with the library ${st.path}: it has no baml_lib_instantiate (repack it with this BAML)`,
    );
  }
  const args = Buffer.from(raw, "utf8");
  const derived = Buffer.alloc(8);
  const len = Buffer.alloc(8);
  let cap = 1 << 14;
  let out: Buffer;
  let rc: number;
  for (;;) {
    out = Buffer.alloc(cap);
    rc = f(fid, args, derived, out, cap, len);
    const n = Number(len.readBigUInt64LE(0));
    if (rc === TOO_SMALL && n > cap) {
      cap = n;
      continue;
    }
    out = out.subarray(0, Math.min(n, cap));
    break;
  }
  const text = out.toString("utf8");
  if (rc === NOT_INSTANTIABLE) throw new TypeError(text);
  if (rc !== OK) throw new Error(`baml_lib_instantiate failed (${rc}): ${text}`);
  const id = derived.readBigUInt64LE(0);
  const res: [number | bigint, any] = [id <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(id) : id, JSON.parse(text)];
  g.derived.set(key, res);
  return res;
}

/** The generic function's describe entry: a free function by name, a
 * method by its class (`method_of`) and its own name. */
function genericEntry(st: State, dname: string): any {
  const g = gen(st);
  let e = g.entries.get(dname);
  if (e !== undefined) return e;
  const dot = dname.lastIndexOf(".");
  const clsQn = dname.slice(0, dot);
  const meth = dname.slice(dot + 1);
  for (const f of st.describe.functions) {
    const mo = f.method_of;
    // A method of an interface implementation is found by its export name
    // (`<Dog as Animal>.speak`); its class's own `speak` has the short one.
    if (mo !== null && mo !== undefined && f.interface === undefined) {
      if (st.describe.types[mo]?.qualified_name === clsQn && String(f.name).split(".").pop() === meth) {
        e = f;
        break;
      }
    } else if (f.name === dname || f.qualified_name === dname) {
      e = f;
    }
  }
  if (e === undefined) {
    throw new NativeUnavailableError(`\`${dname}\` is not available on the native back end: the library does not export it`);
  }
  g.entries.set(dname, e);
  return e;
}

/** The `$types` field of a generic receiver (its class's type arguments by
 * name), or undefined when it carries none. */
function receiverTypes(self: unknown): Record<string, unknown> | undefined {
  if (self !== null && typeof self === "object") {
    const t = (self as { $types?: unknown }).$types;
    if (t !== null && typeof t === "object") return t as Record<string, unknown>;
  }
  return undefined;
}

/** The caller's `$types` option on the callee's own parameters, in
 * declaration order; today's checks and messages. */
function resolveTypesOption(typesOpt: unknown, typeParams: readonly string[]): [string, unknown][] {
  if (typeParams.length === 0) {
    if (typesOpt !== undefined && typesOpt !== null) {
      throw new TypeError(
        "$types is not accepted here: this function/method declares no generic type parameters of its own",
      );
    }
    return [];
  }
  if (typesOpt === undefined || typesOpt === null) return [];
  const example = `{ ${JSON.stringify(typeParams[0])}: 'int' }`;
  if (typeof typesOpt !== "object" || Array.isArray(typesOpt)) {
    throw new TypeError(
      `$types must be an object mapping type-parameter names to types (e.g. $types: ${example}); got ${typeof typesOpt}`,
    );
  }
  const obj = typesOpt as Record<string, unknown>;
  const extra = Object.keys(obj).filter((k) => !typeParams.includes(k));
  if (extra.length) {
    throw new TypeError(
      `$types has unknown type parameter(s) ${JSON.stringify(extra)}; expected ${JSON.stringify(typeParams)}.`,
    );
  }
  return typeParams.filter((n) => obj[n] !== undefined).map((n) => [n, obj[n]]);
}

/** One generic function or method: each call binds its type arguments
 * (given, from the receiver, or inferred from the values), derives the
 * function for them once per library state, and calls it. */
class GenericFn {
  readonly name: string;
  constructor(
    readonly fqn: string,
    readonly mode: unknown,
    readonly required: readonly string[],
    readonly optional: readonly string[],
    readonly typeParams: readonly string[],
    readonly classTypeParams: readonly string[],
    readonly instance: boolean,
  ) {
    this.name = fqn.split(".").pop()!;
    if (mode !== "sync" && mode !== "async") throw new Error(`mode must be 'sync' or 'async', got ${JSON.stringify(mode)}`);
  }

  bind(self: unknown): (...args: unknown[]) => unknown {
    if (this.mode === "async") {
      return async (...args: unknown[]) => {
        const [st, derived, bytes, frame, ctl, dec, throwsType] = this.prepare(self, args);
        return await st.runAsync(0, derived, bytes, frame, ctl, this.fqn, dec, throwsType);
      };
    }
    return (...args: unknown[]) => {
      const [st, derived, bytes, frame, ctl, dec, throwsType] = this.prepare(self, args);
      const r = st.runSync(0, derived, bytes, frame, ctl, this.fqn, throwsType);
      st.decoding++;
      try {
        return dec(r);
      } finally {
        st.decoding--;
      }
    };
  }

  private typeArgs(st: State, entry: any, self: unknown, kwargs: Map<string, unknown>, typesOpt: unknown): any[] {
    const names: string[] = entry.type_param_names ?? [...this.classTypeParams, ...this.typeParams];
    const ncls = Math.max(0, names.length - this.typeParams.length);
    const bound: any[] = new Array(names.length).fill(null);
    const recv = this.instance && this.classTypeParams.length > 0 ? receiverTypes(self) : undefined;
    if (recv !== undefined) {
      for (let i = 0; i < ncls; i++) {
        const token = recv[this.classTypeParams[i] ?? names[i]];
        if (token !== undefined) bound[i] = descOfToken(st, token);
      }
    }
    // A static method also takes its class's parameters by name.
    const nameable = this.instance ? this.typeParams : [...this.classTypeParams, ...this.typeParams];
    const given = resolveTypesOption(typesOpt, nameable);
    if (given.length > 0 && this.instance && this.classTypeParams.length > 0 && recv === undefined) {
      throw new TypeError(
        "$types on a generic method requires a generic receiver carrying its class type args (a `$types` field on the instance)",
      );
    }
    for (const [n, token] of given) {
      const own = this.typeParams.indexOf(n);
      bound[own >= 0 ? ncls + own : names.indexOf(n)] = descOfToken(st, token);
    }
    const obs: [any, boolean][][] = names.map(() => []);
    for (const p of entry.params ?? []) {
      if (!kwargs.has(p.name)) continue;
      try {
        infer(st, p.type, kwargs.get(p.name), obs, false);
      } catch (e) {
        if (!(e instanceof NoBamlType)) throw e;
        throw new TypeError(`argument \`${p.name}\`: cannot encode ${e.message}: it has no BAML type`);
      }
    }
    const conflict = (detail: string): never => {
      throw new TypeError(`\`${this.name}\` was called with arguments whose types can't be reconciled. ${detail}`);
    };
    // A given type argument wins; a value that does not fit it is refused
    // when it is encoded.
    for (let i = 0; i < names.length; i++) if (bound[i] === null) bound[i] = resolveObs(obs[i], conflict);
    for (let i = 0; i < ncls; i++) {
      // A static method does not use its class's parameters.
      if (bound[i] === null && !this.instance) bound[i] = { kind: "unknown" };
    }
    const missing = bound.findIndex((t) => t === null);
    if (missing >= 0) {
      const ph = names.map(() => "int").join(", ");
      throw new TypeError(
        `\`${this.name}\` is a generic BAML function, and BAML could not infer a type for its type parameter ` +
          `\`${names[missing]}\` from the call arguments. Pass the type arguments explicitly, as ` +
          `\`${this.name}<${ph}>(...)\` would in BAML.`,
      );
    }
    return bound;
  }

  private prepare(self: unknown, args: unknown[]): [State, number | bigint, Uint8Array, ArgFrame, Controls | null, (r: Reader) => unknown, any] {
    const limit = this.required.length;
    if (args.length > limit + 1) {
      throw new TypeError(
        `got ${args.length} positional arguments but only ${limit} positional parameter names (${JSON.stringify(this.required)})`,
      );
    }
    const opts = args.length > limit ? args[limit] : undefined;
    const ctl = controls(opts, this.optional, this.fqn);
    const typesOpt = opts === undefined ? undefined : own(opts, "$types");
    const dname = codecs?.GENERIC?.[this.fqn];
    if (dname === undefined) throw unavailableError(this.fqn);
    const st = ensure();
    const entry = genericEntry(st, dname);
    const kwargs = new Map<string, unknown>();
    if (this.instance) kwargs.set("self", self);
    for (let i = 0; i < Math.min(args.length, limit); i++) {
      if (args[i] !== undefined) kwargs.set(this.required[i], args[i]);
    }
    if (opts !== undefined) {
      for (const n of this.optional) {
        const v = own(opts, n);
        if (v !== undefined) kwargs.set(n, v);
      }
    }
    const targs = this.typeArgs(st, entry, self, kwargs, typesOpt);
    const [derived, desc] = instantiate(st, entry.id, targs);
    const [encs, dec] = callCodecs(st, desc);
    const [bytes, frame] = encodeParams(this.fqn, desc.params, encs, kwargs);
    return [st, derived, bytes, frame, ctl, dec, desc.throws ?? entry.throws ?? null];
  }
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
/** `reflect.Type.of(token)`, as today's runtime member. */
export const reflectType = Object.freeze({
  of(token: BamlType | BamlTypeToken): BamlType {
    return BamlType.from(token);
  },
});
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
const EVENT_SYSOP = 6;

const SYSOP_POLICY_SET = 1;
const SYSOP_STATUS_DATA = 0;
const SYSOP_STATUS_END = 1;
const SYSOP_STATUS_ERROR = 2;
const SYSOP_STATUS_TIMEOUT = 3;

const SYSOP_KIND_ENV = 3;
const SYSOP_KIND_FS = 5;
const SYSOP_KIND_HTTP = 6;
const SYSOP_KIND_WS = 7;

const SYSOP_KINDS: Record<string, number> = {
  clock: 0,
  random: 1,
  output: 2,
  env: 3,
  args: 4,
  filesystem: 5,
  fs: 5,
  http: 6,
  websocket: 7,
  ws: 7,
  net: 8,
  process: 9,
  runtime_compile: 10,
};

export type SysopPolicyName = "native" | "denied";
export type SysopCompleteFn = (opId: number, status: number, data?: Uint8Array | string) => void;
export interface NativeHttpRequest {
  method: string;
  url: string;
  headers: Array<[string, string]>;
  body: Uint8Array;
  timeoutMs: number | null;
  connectTimeoutMs: number | null;
  signal?: AbortSignal;
}
export interface NativeHttpResponse {
  status: number;
  url?: string;
  headers?: Record<string, string> | Array<[string, string]>;
  body?: Uint8Array | string | ReadableStream<Uint8Array> | AsyncIterable<Uint8Array | string> | null;
}
export interface NativeSysops {
  clock?: SysopPolicyName;
  random?: SysopPolicyName;
  output?: SysopPolicyName;
  env?: SysopPolicyName | Record<string, string> | ((key: string) => string | null | undefined | Promise<string | null | undefined>);
  args?: SysopPolicyName;
  filesystem?: SysopPolicyName | ((verb: number, opId: number, data: Buffer, complete: SysopCompleteFn) => void);
  fs?: SysopPolicyName | ((verb: number, opId: number, data: Buffer, complete: SysopCompleteFn) => void);
  http?: SysopPolicyName | ((req: NativeHttpRequest) => NativeHttpResponse | Response | Promise<NativeHttpResponse | Response>);
  websocket?: SysopPolicyName | ((verb: number, opId: number, data: Buffer, complete: SysopCompleteFn) => void);
  ws?: SysopPolicyName | ((verb: number, opId: number, data: Buffer, complete: SysopCompleteFn) => void);
  net?: SysopPolicyName;
  process?: SysopPolicyName;
  runtime_compile?: SysopPolicyName;
}

function parseSysops(sysops?: NativeSysops | null): {
  sysopFlags: number;
  sysopPolicyMask: bigint;
  envOverrides: Buffer | null;
  handlers: Map<number, (...args: any[]) => any>;
} {
  const handlers = new Map<number, (...args: any[]) => any>();
  if (!sysops) return { sysopFlags: 0, sysopPolicyMask: 0n, envOverrides: null, handlers };
  let mask = 0n;
  let envOverrides: Buffer | null = null;
  for (const [rawName, val] of Object.entries(sysops)) {
    if (val === undefined) continue;
    const kind = SYSOP_KINDS[rawName.toLowerCase()];
    if (kind === undefined) throw new Error(`unknown sysop capability: ${rawName}`);
    const shift = BigInt(2 * kind);
    let pol: bigint;
    if (val === "native") {
      pol = 0n;
    } else if (val === "denied") {
      pol = 2n;
    } else if (kind === SYSOP_KIND_ENV && typeof val === "object" && val !== null) {
      pol = 1n;
      const clean: Record<string, string> = {};
      for (const [k, v] of Object.entries(val)) clean[String(k)] = String(v);
      envOverrides = Buffer.from(JSON.stringify(clean), "utf8");
    } else if (
      typeof val === "function" &&
      (kind === SYSOP_KIND_ENV || kind === SYSOP_KIND_FS || kind === SYSOP_KIND_HTTP || kind === SYSOP_KIND_WS)
    ) {
      pol = 1n;
      handlers.set(kind, val as any);
    } else {
      throw new TypeError(`unsupported sysop override for ${rawName}`);
    }
    mask = (mask & ~(3n << shift)) | (pol << shift);
  }
  return { sysopFlags: SYSOP_POLICY_SET, sysopPolicyMask: mask, envOverrides, handlers };
}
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
const FORMAT = 6;
const OUT_CAP = 4096;
const TARGET_EXPORT = 0;
const TARGET_CALLABLE = 1;
const TARGET_RETURN_HANDLE = 0x200;
const ARG_ABSENT = 0;
const ARG_PRESENT = 1;
const ARG_HANDLE = 2;
const ARG_MIXED = 3;
const VALUE_INLINE = 0;
const VALUE_HANDLE = 1;
const TAG_REF_HANDLE = 19;
const HANDLE_KIND_FUNCTION = 0;
const HANDLE_KIND_FUTURE = 1;
const HANDLE_KIND_OBJECT = 2;
const HANDLE_KIND_INSTANCE = 3;
const HANDLE_KIND_LIST = 4;
const HANDLE_KIND_MAP = 5;
const HANDLE_KIND_BYTES = 6;
const HANDLE_KIND_STRING = 7;
const HANDLE_KIND_BIGINT = 8;
const HANDLE_KIND_TUPLE = 9;
const UNKNOWN_HANDLE = 5;
const ERR_TYPE_MISMATCH = -5;
const ERR_INDEX_OUT_OF_BOUNDS = -6;
const ERR_KEY_NOT_FOUND = -7;
const ERR_CYCLE = -8;
const ERR_INVALID_OPERATION = -9;
const ERR_FIELD_NOT_FOUND = -10;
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
  /** `$baml.cancel`: a `baml.spawn.CancelToken` the library returned (sent
   * as the call's options block), or null. */
  readonly cancel?: object | null;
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
/** The key `upcast` looks a view up by: the interface token's FQN, then its
 * arguments as BAML writes them (`"user.Into string"`). */
export function viewKey(iface: unknown, args: readonly string[]): string {
  const fqn = iface !== null && typeof iface === "object" ? (iface as { __baml_interface_fqn__?: unknown }).__baml_interface_fqn__ : undefined;
  if (typeof fqn !== "string") {
    throw new TypeError(`upcast() takes a BAML interface token, not ${String(iface)}`);
  }
  for (const a of args) {
    if (typeof a !== "string") throw new TypeError(`upcast(): an interface argument is BAML type text ("string"), not ${String(a)}`);
  }
  return [fqn, ...args].join(" ");
}

/** `upcast` to an interface the class does not implement. */
export function notImplemented(self: object, iface: { readonly __baml_interface_fqn__: string }, args: readonly string[], offered: readonly string[]): never {
  const show = (key: string): string => {
    const [fqn, ...a] = key.split(" ");
    return a.length > 0 ? `${fqn}<${a.join(", ")}>` : fqn!;
  };
  const given = show(viewKey(iface, args));
  throw new TypeError(`${self.constructor.name} does not implement ${given} (it implements ${offered.map(show).join(", ")})`);
}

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
  if (cancel !== null && cancel !== undefined) {
    const Token = hostType("baml.spawn.CancelToken");
    if (typeof Token !== "function" || !(cancel instanceof Token)) {
      throw new TypeError("cancel must be a generated baml.spawn.CancelToken");
    }
  }
  if (trace !== null && trace !== undefined) {
    throw new TypeError("$baml.trace must be a trace context (the native back end has none yet: trace.current_context is not available)");
  }
  if (signal !== null && signal !== undefined && !(signal instanceof AbortSignal)) {
    throw new TypeError("$baml.signal must be an AbortSignal");
  }
  const timeoutMs = timeout === null || timeout === undefined ? null : checkTimeout(timeout);
  if ((signal ?? null) === null && timeoutMs === null && (cancel ?? null) === null) return null;
  if (signal && ABORTED.call(signal)) throw abortError(fqn, "aborted before the call started");
  return { timeoutMs, signal: signal ?? null, cancel: cancel ?? null, started: performance.now() };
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
  /** Per-State Bridge3 proxy intern table keyed on `${hid}:${typeKey}` (never process-global). */
  readonly intern = new Map<string, WeakRef<BamlRef>>();
  readonly refFinalizer = new FinalizationRegistry<HandleRef>((ref) => ref.close());
  readonly weakFinalizer = new FinalizationRegistry<{ st: State; weakId: bigint }>((entry) => {
    if (entry.st === state && entry.st.broken === null) {
      entry.st.lib.handleWeakRelease?.(entry.weakId);
    }
  });
  readonly refClassByTid = new Map<number, any>();
  readonly refClassByQn = new Map<string, any>();
  readonly ifaceRefByTid = new Map<number, any>();
  readonly ifaceRefByQn = new Map<string, any>();
  readonly ifaceMethods = new Map<string, any>();
  readonly funcParamTypes: any[][] = [];
  readonly funcRefDecoders: (((r: Reader) => unknown) | null)[] = [];
  readonly interfaceDigest: string;
  private socket: net.Socket | null = null;
  private readonly sysopHandlers: Map<number, (...args: any[]) => any>;
  private readonly httpOps = new Map<
    number,
    {
      aborted: boolean;
      credits: number;
      controller: AbortController;
      wake: (() => void) | null;
      cancelActive: (() => void) | null;
    }
  >();

  constructor(libPath: string, workers: number, maxCalls: number, sysops?: NativeSysops | null) {
    this.path = libPath;
    const parsedSysops = parseSysops(sysops);
    this.sysopHandlers = parsedSysops.handlers;
    this.lib = loadLibrary(libPath, hereDir());
    const err = Buffer.alloc(4096);
    const errLen = Buffer.alloc(8);
    const rc = this.lib.init(
      {
        workers,
        maxCalls,
        sysopFlags: parsedSysops.sysopFlags,
        sysopPolicyMask: parsedSysops.sysopPolicyMask,
        envOverrides: parsedSysops.envOverrides,
      },
      err,
      errLen,
    );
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
    this.interfaceDigest = this.lib.interfaceDigest();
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
      // A method of an interface implementation is matched by its export
      // name (`<Dog as Animal>.speak`): its class's own `speak` has the
      // short one.
      const owner = f.method_of;
      const t = owner !== null && owner !== undefined && f.interface === undefined ? this.describe.types[owner] : undefined;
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
    // A function type inside another value (a class field, a list element)
    // has no site: the first describe type with its key. Nested, `describe`
    // puts its parts under `signature`.
    const unbound = new Map<string, any[]>();
    for (const spec of fnSpecs) {
      if (spec.described === null) unbound.set(spec.key, [...(unbound.get(spec.key) ?? []), spec]);
    }
    if (unbound.size > 0) {
      const scan = (node: unknown): void => {
        if (unbound.size === 0 || node === null || typeof node !== "object") return;
        if (Array.isArray(node)) {
          for (const v of node) scan(v);
          return;
        }
        const n = node as any;
        if (n.kind === "function" && n.signature !== null && typeof n.signature === "object") {
          const full = { kind: "function", ...n.signature };
          const key = this.ckey(full);
          const specs = unbound.get(key);
          if (specs !== undefined) {
            for (const spec of specs) spec.described = full;
            unbound.delete(key);
          }
        }
        for (const v of Object.values(n)) scan(v);
      };
      scan(this.describe.types);
      scan(this.describe.functions);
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
    this.closeBad();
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
      } else {
        const q = reach.find((q: string) => this.bad.has(q));
        if (q !== undefined) why = this.bad.get(q);
      }
      if (why !== undefined) {
        this.fids[i] = -1;
        this.why[i] = STALE + why;
      }
    }
    // Bind Bridge3 *Ref classes (classes and interfaces) and per-function ref decoders & param types.
    this.refClassByTid.clear();
    this.refClassByQn.clear();
    this.ifaceRefByTid.clear();
    this.ifaceRefByQn.clear();
    this.ifaceMethods.clear();
    const refMap: Record<string, () => any> = (c as any).REF_CLASSES ?? {};
    for (const [qn, getRef] of Object.entries(refMap)) {
      const t = byName.get(qn);
      if (t !== undefined && (t.kind === "class" || t.kind === "interface")) {
        let refCls: any;
        try {
          refCls = getRef();
        } catch {
          continue;
        }
        if (typeof refCls === "function") {
          const tid = t.id;
          if (t.kind === "class") {
            this.refClassByTid.set(tid, refCls);
            this.refClassByQn.set(qn, refCls);
            refCls.$bamlTypeId = tid;
            refCls.$bamlFieldsDesc = t.fields ?? [];
            const fmap = new Map<string, number>();
            (t.fields ?? []).forEach((fd: any, idx: number) => fmap.set(fd.name, idx));
            refCls.$bamlFieldIndex = fmap;
          } else {
            this.ifaceRefByTid.set(tid, refCls);
            this.ifaceRefByQn.set(qn, refCls);
            refCls.$bamlIfaceTypeId = tid;
            const fmap = new Map<string, any>();
            for (const fd of t.fields ?? []) fmap.set(fd.name, fd.type);
            refCls.$bamlIfaceFields = fmap;
          }
        }
      }
    }
    for (const f of this.describe.functions ?? []) {
      const ifaceD = f.interface;
      const clsTid = f.class;
      const mname = f.method;
      if (ifaceD !== null && ifaceD !== undefined && typeof ifaceD === "object" && typeof clsTid === "number" && typeof mname === "string") {
        const itid = ifaceD.id;
        if (typeof itid === "number" && itid < this.describe.types.length) {
          const iqn = this.describe.types[itid].qualified_name;
          this.ifaceMethods.set(`${iqn}\0${clsTid}\0${mname}`, f);
        }
      }
    }
    this.funcParamTypes.length = 0;
    this.funcRefDecoders.length = 0;
    for (let i = 0; i < c.FUNCS.length; i++) {
      const f = funcs.get(c.FUNCS[i]);
      if (f !== undefined && this.fids[i] >= 0) {
        this.funcParamTypes.push((f.params ?? []).map((p: any) => p.type));
        const retT = f.returns;
        this.funcRefDecoders.push((r: Reader) => this.decodeTypedRef(retT, r));
      } else {
        this.funcParamTypes.push([]);
        this.funcRefDecoders.push(null);
      }
    }
    // Published last: a function is usable once every table is bound.
    this.fids.forEach((fid, i) => {
      c.OK[i] = fid >= 0;
    });
  }

  /** The type id of class `qn` when the library lists it with the SDK's
   * shape; null when it is not listed, or differs (recorded in `bad`).
   * For concrete generic instances (`argKeys` and `fieldKeys` provided),
   * also validates substituted field types against the library's generic
   * class definition before publishing `OK`. */
  checkClass(
    byName: Map<string, any>,
    qn: string,
    fields: string[],
    argKeys?: string[],
    fieldKeys?: string[],
  ): number | null {
    const t = byName.get(qn);
    if (t === undefined) return null;
    const got = (t.fields ?? []).map((f: any) => f.name);
    if (t.kind !== "class" || got.join("\u0000") !== fields.join("\u0000")) {
      this.bad.set(qn, `class ${qn} has fields [${got}] in the library and [${fields}] in the SDK`);
    } else if (argKeys !== undefined && fieldKeys !== undefined) {
      const gotTypes = (t.fields ?? []).map((f: any) => this.ckey(f.type, argKeys));
      if (gotTypes.join("\u0000") !== fieldKeys.join("\u0000")) {
        this.bad.set(
          qn,
          `class ${qn}<${argKeys.join(",")}> has field types [${gotTypes}] in the library and [${fieldKeys}] in the SDK`,
        );
      }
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

  /** `NTy::key` from a describe type: full depth, literal values, a union
   * as the sorted set of its (flat) member keys, `opt(...)` when it admits
   * null. When `typeParams` is supplied, substitutes `type_param` indices
   * for checking concrete generic class instances. */
  ckey(t: any, typeParams?: string[]): string {
    if (
      typeof t.type_param === "number" &&
      typeParams !== undefined &&
      t.type_param >= 0 &&
      t.type_param < typeParams.length
    ) {
      return typeParams[t.type_param];
    }
    const k = t.kind;
    if (k === "union") {
      let nullable = false;
      const parts: string[] = [];
      for (const m of t.members) {
        const mk = this.ckey(m, typeParams);
        if (mk === "null") {
          nullable = true;
        } else if (mk.startsWith("opt(") && mk.endsWith(")")) {
          nullable = true;
          parts.push(mk.slice(4, -1));
        } else {
          parts.push(mk);
        }
      }
      const unique = Array.from(new Set(parts)).sort();
      const inner = unique.length === 0 ? "null" : unique.length === 1 ? unique[0] : `union(${unique.join("|")})`;
      return nullable && inner !== "null" ? `opt(${inner})` : inner;
    }
    switch (k) {
      case "optional": {
        const inner = this.ckey(t.of, typeParams);
        if (inner === "null" || inner.startsWith("opt(")) return inner;
        return `opt(${inner})`;
      }
      case "list":
        return `list(${this.ckey(t.of, typeParams)})`;
      case "map":
        return `map(${this.ckey(t.key, typeParams)},${this.ckey(t.value, typeParams)})`;
      case "tuple":
        return `tuple(${t.items.map((x: any) => this.ckey(x, typeParams)).join(",")})`;
      case "class": {
        const qn = t.id !== null && t.id !== undefined ? this.describe.types[t.id].qualified_name : t.name;
        const args =
          Array.isArray(t.args) && t.args.length > 0
            ? `<${t.args.map((x: any) => this.ckey(x, typeParams)).join(",")}>`
            : "";
        return `class:${qn}${args}`;
      }
      case "enum": {
        const qn = t.id !== null && t.id !== undefined ? this.describe.types[t.id].qualified_name : t.name;
        return `enum:${qn}`;
      }
      case "literal":
        if (t.bigint) return `lit:${t.value}n`;
        return typeof t.value === "number" ? `lit:${String(t.value)}` : `lit:${JSON.stringify(t.value)}`;
      case "interface":
        return "unknown";
      case "never":
        return "null";
      case "future":
        return `future(${this.ckey(t.of, typeParams)})!${this.ckey(t.throws, typeParams)}`;
      case "function": {
        // A function type in full; inside another value, the parts are
        // under `signature`.
        const f = t.params !== undefined ? t : t.signature;
        if (f !== undefined && f !== null && f.params !== undefined) {
          return `fn(${f.params.map((x: any) => this.ckey(x, typeParams)).join(",")})->${this.ckey(f.returns, typeParams)}!${this.ckey(f.throws, typeParams)}`;
        }
        break;
      }
    }
    return k;
  }

  // -- Bridge3 v6 handle runtime ------------------------------------------------

  raiseRc(rc: number, hid?: bigint): never {
    const msg = this.lib.lastError();
    if (rc === UNKNOWN_HANDLE) {
      throw new ReleasedHandleError(msg || (hid !== undefined ? `handle 0x${hid.toString(16)} was released` : "handle was released"));
    }
    if (rc === ERR_TYPE_MISMATCH) throw new TypeMismatchError(msg || "type mismatch");
    if (rc === ERR_INDEX_OUT_OF_BOUNDS) throw new RangeError(msg || "index out of bounds");
    if (rc === ERR_KEY_NOT_FOUND) throw new BamlError(msg || "key not found");
    if (rc === ERR_CYCLE) throw new BamlCycleError(msg || "cycle detected while snapshotting live object graph");
    if (rc === ERR_FIELD_NOT_FOUND) throw new FieldNotFoundError(msg || "field not found");
    if (rc === ERR_INVALID_OPERATION) throw new BamlError(msg || "invalid handle operation");
    throw new BamlError(msg || `native handle operation failed (${rc})`);
  }

  runStaged(fn: (out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number, hid?: bigint): Buffer {
    if (this.broken !== null) throw new Error(`the BAML library cannot be used: ${this.broken}`);
    const out = Buffer.allocUnsafe(OUT_CAP);
    const outLen = Buffer.alloc(8);
    const outTakeId = Buffer.alloc(8);
    const rc = fn(out, OUT_CAP, outLen, outTakeId);
    if (rc === OK) {
      const n = Number(readU64(outLen, 0));
      return out.subarray(0, n);
    }
    if (rc === TOO_SMALL) {
      const n = Number(readU64(outLen, 0));
      const takeId = readU64(outTakeId, 0);
      const big = Buffer.allocUnsafe(n);
      const got = Buffer.alloc(8);
      const rc2 = this.lib.take(Number(takeId), big, n, got);
      if (rc2 !== OK) this.raiseRc(rc2, hid);
      return big.subarray(0, Number(readU64(got, 0)));
    }
    this.raiseRc(rc, hid);
  }

  abiInfo(): { format: number; capabilities: string[]; handles: boolean; interfaceDigest: string } {
    const caps: string[] = Array.isArray(this.describe.capabilities) ? [...this.describe.capabilities] : [];
    return {
      format: Number(this.describe.format ?? FORMAT),
      capabilities: caps,
      handles: caps.includes("handles"),
      interfaceDigest: this.interfaceDigest,
    };
  }

  internProxy<T extends BamlRef>(hid: bigint, typeKey: string, factory: (st: State, h: bigint, tk: string) => T): T {
    const key = `${hid}:${typeKey}`;
    const existing = this.intern.get(key)?.deref();
    if (existing !== undefined && !existing._released) {
      // H1 fix: release duplicate C ABI refcount immediately on intern hit.
      if (this.broken === null) this.lib.release(hid);
      return existing as T;
    }
    const proxy = factory(this, hid, typeKey);
    this.intern.set(key, new WeakRef(proxy));
    return proxy;
  }

  typeKeyOf(t: any): string {
    if (t === null || t === undefined) return "any";
    switch (t.kind) {
      case "class":
        return `instance:${t.id}`;
      case "list":
        return `list:${this.typeKeyOf(t.of)}`;
      case "map":
        return `map:${this.typeKeyOf(t.key)}:${this.typeKeyOf(t.value)}`;
      case "tuple":
        return `tuple:${(t.items ?? []).map((x: any) => this.typeKeyOf(x)).join(",")}`;
      case "future":
        return `future:${this.typeKeyOf(t.of)}:${this.typeKeyOf(t.throws)}`;
      case "optional":
        return `opt:${this.typeKeyOf(t.of)}`;
      case "union":
        return `union:${(t.members ?? []).map((m: any) => this.typeKeyOf(m)).join("|")}`;
      case "enum":
        return `enum:${t.id}`;
      case "function":
        return `fn:${this.ckey(t)}`;
      default:
        return String(t.kind);
    }
  }

  private narrowUnionMember(unionT: any, kind: number, tid: number): any {
    for (const m of unionT.members ?? []) {
      const mk = m.kind;
      if (kind === HANDLE_KIND_INSTANCE && mk === "class" && m.id === tid) return m;
      if (kind === HANDLE_KIND_LIST && mk === "list") return m;
      if (kind === HANDLE_KIND_MAP && mk === "map") return m;
      if (kind === HANDLE_KIND_BYTES && mk === "bytes") return m;
      if (kind === HANDLE_KIND_STRING && mk === "string") return m;
      if (kind === HANDLE_KIND_BIGINT && mk === "bigint") return m;
      if (kind === HANDLE_KIND_TUPLE && mk === "tuple") return m;
      if (kind === HANDLE_KIND_FUTURE && mk === "future") return m;
      if (kind === HANDLE_KIND_FUNCTION && mk === "function") return m;
      if (kind === HANDLE_KIND_OBJECT && mk === "class" && m.id === tid) return m;
    }
    return undefined;
  }

  private fnSpecForDesc(t: any): FnSpec {
    if (t === null || t === undefined) {
      return { names: [], ret: encAny, throws: null, args: (xs, w) => { w.u32(xs.length); for (const x of xs) encAny(x, w); }, key: "", sites: [], described: null };
    }
    const key = this.ckey(t);
    for (const spec of fnSpecs) {
      if (spec.key === key) return spec;
    }
    const ft = t.params !== undefined ? t : (t.signature ? { kind: "function", ...t.signature } : t);
    const params = ft?.params ?? [];
    const names = params.map((_: any, i: number) => `arg${i}`);
    return {
      names,
      ret: encAny,
      throws: null,
      args: (xs, w) => {
        w.u32(xs.length);
        for (const x of xs) encAny(x, w);
      },
      key,
      sites: [],
      described: ft,
    };
  }

  wrapRefHandle(hid: bigint, kind: number, tid: number, t?: any): unknown {
    if (t !== null && t !== undefined && t.kind === "optional") t = t.of;
    if (t !== null && t !== undefined && t.kind === "union") t = this.narrowUnionMember(t, kind, tid);
    if (t !== null && t !== undefined && t.kind === "interface") {
      const ifaceCls = this.ifaceRefByTid.get(t.id);
      if (ifaceCls !== undefined) {
        return this.internProxy(
          hid,
          `interface:${t.id}`,
          (st, h, tk) => new ifaceCls(REF_HANDLE_TOKEN, st, h, tk, kind, tid, t),
        );
      }
    }
    if (kind === HANDLE_KIND_INSTANCE) {
      const refCls = this.refClassByTid.get(tid);
      if (refCls !== undefined) {
        const proxy = this.internProxy(
          hid,
          `instance:${tid}`,
          (st, h, tk) => new refCls(REF_HANDLE_TOKEN, st, h, tk, kind, tid, t),
        ) as BamlRef;
        if (t !== null && t !== undefined && Array.isArray(t.args) && (!proxy._descTy || !Array.isArray(proxy._descTy.args))) {
          (proxy as any)._descTy = t;
        }
        return proxy;
      }
      if (tid !== 0xffffffff && tid < this.describe.types.length) {
        const td = this.describe.types[tid];
        if (td.kind === "opaque") {
          const cls = registry.handleClass.get(tid);
          return cls !== undefined ? handleObj(cls, hid) : new NativeHandle(kind);
        }
        return this.internProxy(hid, `instance:${tid}`, (st, h, tk) => new BamlRef(REF_HANDLE_TOKEN, st, h, tk, kind, tid));
      }
      return new NativeHandle(kind);
    }
    if (kind === HANDLE_KIND_LIST) {
      const elemT = t !== null && t !== undefined && t.kind === "list" ? t.of : undefined;
      const tk = `list:${this.typeKeyOf(elemT)}`;
      return this.internProxy(hid, tk, (st, h, k) => new ListRef(REF_HANDLE_TOKEN, st, h, k, elemT));
    }
    if (kind === HANDLE_KIND_MAP) {
      const keyT = t !== null && t !== undefined && t.kind === "map" ? t.key : { kind: "string" };
      const valT = t !== null && t !== undefined && t.kind === "map" ? t.value : undefined;
      const tk = `map:${this.typeKeyOf(keyT)}:${this.typeKeyOf(valT)}`;
      return this.internProxy(hid, tk, (st, h, k) => new MapRef(REF_HANDLE_TOKEN, st, h, k, keyT, valT));
    }
    if (kind === HANDLE_KIND_BYTES) {
      return this.internProxy(hid, "bytes", (st, h, k) => new BytesRef(REF_HANDLE_TOKEN, st, h, k));
    }
    if (kind === HANDLE_KIND_STRING) {
      return this.internProxy(hid, "string", (st, h, k) => new StringRef(REF_HANDLE_TOKEN, st, h, k));
    }
    if (kind === HANDLE_KIND_BIGINT) {
      return this.internProxy(hid, "bigint", (st, h, k) => new BigIntRef(REF_HANDLE_TOKEN, st, h, k));
    }
    if (kind === HANDLE_KIND_TUPLE) {
      const itemsT = t !== null && t !== undefined && t.kind === "tuple" ? t.items : undefined;
      const tk = `tuple:${itemsT ? itemsT.map((x: any) => this.typeKeyOf(x)).join(",") : ""}`;
      return this.internProxy(hid, tk, (st, h, k) => new TupleRef(REF_HANDLE_TOKEN, st, h, k, itemsT));
    }
    if (kind === HANDLE_KIND_FUTURE) {
      const okT = t !== null && t !== undefined && t.kind === "future" ? t.of : undefined;
      const errT = t !== null && t !== undefined && t.kind === "future" ? t.throws : undefined;
      const tk = `future:${this.typeKeyOf(okT)}:${this.typeKeyOf(errT)}`;
      return this.internProxy(hid, tk, (st, h, k) => new FutureRef(REF_HANDLE_TOKEN, st, h, k, okT, errT));
    }
    if (kind === HANDLE_KIND_FUNCTION) {
      return closure(this.fnSpecForDesc(t), hid);
    }
    if (kind === HANDLE_KIND_OBJECT) {
      const cls = registry.handleClass.get(tid);
      return cls !== undefined ? handleObj(cls, hid) : new NativeHandle(kind);
    }
    return new NativeHandle(kind);
  }

  decodeAtRef(t: any, r: Reader): unknown {
    if (t === undefined || t === null) return decAny(r);
    const tag = r.buf[r.p];
    let k = t.kind;
    if (k === "optional") {
      if (tag === 0) {
        r.p++;
        return null;
      }
      t = t.of;
      k = t.kind;
    }
    if (tag === TAG_REF_HANDLE) {
      r.p++;
      const hid = r.u64();
      const kind = r.u8();
      const tid = r.u32();
      return this.wrapRefHandle(hid, kind, tid, t);
    }
    if (tag === 16) {
      if (k !== "union") throw new Error(`tag 16 (union member) where declared type is ${k}`);
      r.p++;
      return this.decodeTypedRef(t.members[r.u32()], r);
    }
    return decAt(t, r);
  }

  decodeTypedRef(t: any, r: Reader): unknown {
    switch (t.kind) {
      case "int":
        return r.i64();
      case "float":
        return r.f64();
      case "bool":
        return r.bool();
      case "null":
      case "never":
        return null;
      case "enum":
        return decodeTyped(t, r);
      case "literal":
        return t.bigint ? r.bigint() : t.value;
      case "optional":
        return r.u8() ? this.decodeTypedRef(t.of, r) : null;
      case "union":
        return this.decodeTypedRef(t.members[r.u32()], r);
      case "string":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_STRING, 0xffffffff, t);
      case "bytes":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_BYTES, 0xffffffff, t);
      case "bigint":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_BIGINT, 0xffffffff, t);
      case "list":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_LIST, 0xffffffff, t);
      case "map":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_MAP, 0xffffffff, t);
      case "tuple":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_TUPLE, 0xffffffff, t);
      case "future":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_FUTURE, 0xffffffff, t);
      case "function":
        return this.wrapRefHandle(r.u64(), HANDLE_KIND_FUNCTION, 0xffffffff, t);
      case "class": {
        const td = this.describe.types[t.id];
        const kind = td?.kind === "opaque" ? HANDLE_KIND_OBJECT : HANDLE_KIND_INSTANCE;
        return this.wrapRefHandle(r.u64(), kind, t.id, t);
      }
      case "host_value":
        r.u8();
        return hostValueOfToken(r.u64());
    }
    return this.decodeAtRef(t, r);
  }

  isHandleBearingDesc(t: any): boolean {
    if (t === null || t === undefined) return false;
    switch (t.kind) {
      case "list":
      case "map":
      case "bytes":
      case "string":
      case "bigint":
      case "tuple":
      case "interface":
        return true;
      case "class":
        return this.describe.types[t.id]?.kind === "class";
      default:
        return false;
    }
  }

  matchesRefType(t: any, v: unknown): boolean {
    if (!(v instanceof BamlRef)) return false;
    switch (t.kind) {
      case "interface":
        return true;
      case "class":
        return v._kind === HANDLE_KIND_INSTANCE && v._typeId === t.id;
      case "list":
        return v._kind === HANDLE_KIND_LIST;
      case "map":
        return v._kind === HANDLE_KIND_MAP;
      case "bytes":
        return v._kind === HANDLE_KIND_BYTES;
      case "string":
        return v._kind === HANDLE_KIND_STRING;
      case "bigint":
        return v._kind === HANDLE_KIND_BIGINT;
      case "tuple":
        return v._kind === HANDLE_KIND_TUPLE;
      case "future":
        return v._kind === HANDLE_KIND_FUTURE;
      default:
        return false;
    }
  }

  encodeMixed(t: any, v: any, w: Writer): void {
    switch (t.kind) {
      case "optional":
        if (v === null || v === undefined) {
          w.u8(0);
        } else {
          w.u8(1);
          this.encodeMixed(t.of, v, w);
        }
        return;
      case "int":
        w.i64(v);
        return;
      case "float":
        w.f64(v);
        return;
      case "bool":
        w.bool(v);
        return;
      case "null":
      case "never":
        if (v !== null && v !== undefined) throw new ArgError(`expected null, got ${describeValue(v)}`);
        return;
      case "literal":
        encodeTyped(t, v, w);
        return;
      case "enum": {
        const vt = this.describe.types[t.id];
        const i = (vt.variants ?? []).indexOf(v);
        if (i < 0) throw new ArgError(`${describeValue(v)} is not a variant of ${vt.qualified_name}`);
        w.u32(i);
        return;
      }
      case "string":
        if (v instanceof StringRef) {
          w.u8(VALUE_HANDLE);
          w.u64(v._live("StringRef"));
          return;
        }
        if (v instanceof BamlRef || typeof v !== "string") {
          throw new ArgError(`expected string or StringRef, got ${describeValue(v)}`);
        }
        w.u8(VALUE_INLINE);
        w.str(v);
        return;
      case "bytes":
        if (v instanceof BytesRef) {
          w.u8(VALUE_HANDLE);
          w.u64(v._live("BytesRef"));
          return;
        }
        if (v instanceof BamlRef || !(v instanceof Uint8Array)) {
          throw new ArgError(`expected Uint8Array or BytesRef, got ${describeValue(v)}`);
        }
        w.u8(VALUE_INLINE);
        w.bytesValue(v);
        return;
      case "bigint":
        if (v instanceof BigIntRef) {
          w.u8(VALUE_HANDLE);
          w.u64(v._live("BigIntRef"));
          return;
        }
        if (v instanceof BamlRef || typeof v !== "bigint") {
          throw new ArgError(`expected bigint or BigIntRef, got ${describeValue(v)}`);
        }
        w.u8(VALUE_INLINE);
        w.bigint(v);
        return;
      case "list":
        if (v instanceof ListRef) {
          w.u8(VALUE_HANDLE);
          w.u64(v._live("ListRef"));
          return;
        }
        if (v instanceof BamlRef || !Array.isArray(v)) {
          throw new ArgError(`expected array or ListRef, got ${describeValue(v)}`);
        }
        w.u8(VALUE_INLINE);
        w.u32(v.length);
        for (let i = 0; i < v.length; i++) {
          try {
            this.encodeMixed(t.of, v[i], w);
          } catch (e) {
            atIndex(e, i);
            throw e;
          }
        }
        return;
      case "map": {
        if (v instanceof MapRef) {
          w.u8(VALUE_HANDLE);
          w.u64(v._live("MapRef"));
          return;
        }
        if (v instanceof BamlRef || v === null || typeof v !== "object") {
          throw new ArgError(`expected map object or MapRef, got ${describeValue(v)}`);
        }
        if (v instanceof Map) {
          w.u8(VALUE_INLINE);
          w.u32(v.size);
          for (const [mk, mv] of v.entries()) {
            this.encodeMixed(t.key, mk, w);
            try {
              this.encodeMixed(t.value, mv, w);
            } catch (e) {
              atEntry(e, mk, true);
              throw e;
            }
          }
          return;
        }
        const proto = Object.getPrototypeOf(v);
        if (proto !== Object.prototype && proto !== null) {
          throw new ArgError(`expected plain object, Map, or MapRef, got ${describeValue(v)}`);
        }
        const keys = Object.keys(v);
        w.u8(VALUE_INLINE);
        w.u32(keys.length);
        for (const k of keys) {
          const parsedKey =
            t.key.kind === "int" || t.key.kind === "float"
              ? Number(k)
              : t.key.kind === "bool"
                ? k === "true"
                : k;
          this.encodeMixed(t.key, parsedKey, w);
          try {
            this.encodeMixed(t.value, v[k], w);
          } catch (e) {
            atEntry(e, k, true);
            throw e;
          }
        }
        return;
      }
      case "tuple": {
        if (v instanceof TupleRef) {
          w.u8(VALUE_HANDLE);
          w.u64(v._live("TupleRef"));
          return;
        }
        const items = t.items ?? [];
        if (v instanceof BamlRef || !Array.isArray(v) || v.length !== items.length) {
          throw new ArgError(`expected tuple of ${items.length} or TupleRef, got ${describeValue(v)}`);
        }
        w.u8(VALUE_INLINE);
        for (let i = 0; i < items.length; i++) {
          try {
            this.encodeMixed(items[i], v[i], w);
          } catch (e) {
            atIndex(e, i);
            throw e;
          }
        }
        return;
      }
      case "class": {
        const td = this.describe.types[t.id];
        if (td.kind === "opaque") {
          const id = hooks.handleId(v);
          if (id === undefined) throw new ArgError(`${td.qualified_name} crosses as a handle`);
          w.u64(id);
          return;
        }
        if (v instanceof BamlRef) {
          if (v._kind !== HANDLE_KIND_INSTANCE || v._typeId !== t.id) {
            throw new ArgError(`expected ${td.qualified_name}, got ${describeValue(v)}`);
          }
          w.u8(VALUE_HANDLE);
          w.u64(v._live(td.qualified_name));
          return;
        }
        if (v === null || typeof v !== "object" || Array.isArray(v)) {
          throw new ArgError(`expected ${td.qualified_name}, got ${describeValue(v)}`);
        }
        w.u8(VALUE_INLINE);
        this.encodeClassFieldsMixed(td, v, w, t.args);
        return;
      }
      case "future":
        if (!(v instanceof FutureRef)) throw new ArgError(`expected FutureRef, got ${describeValue(v)}`);
        w.u64(v._live("FutureRef"));
        return;
      case "function":
        encFn(v, w, this.fnSpecForDesc(t));
        return;
      case "host_value":
        hostValueBytes(v, w);
        return;
      case "union": {
        const members = t.members ?? [];
        if (v instanceof BamlRef) {
          for (let i = 0; i < members.length; i++) {
            if (this.matchesRefType(members[i], v)) {
              w.u8(16);
              w.u32(i);
              this.encodeMixed(members[i], v, w);
              return;
            }
          }
          throw new ArgError(`handle ${describeValue(v)} does not match any union member`);
        }
        for (const exactOnly of [true, false]) {
          for (let i = 0; i < members.length; i++) {
            if (exactOnly && !this.exactNativeMatch(members[i], v)) continue;
            const mark = markArgs();
            const p0 = w.p;
            try {
              w.u8(16);
              w.u32(i);
              this.encodeMixed(members[i], v, w);
              return;
            } catch {
              w.p = p0;
              rollbackArgs(mark);
            }
          }
        }
        throw new ArgError(`${describeValue(v)} does not match any union member`);
      }
      default:
        encAny(v, w);
    }
  }

  private exactNativeMatch(m: any, v: any): boolean {
    switch (m.kind) {
      case "null":
        return v === null || v === undefined;
      case "bool":
        return typeof v === "boolean";
      case "int":
        return typeof v === "number" && Number.isInteger(v);
      case "float":
        return typeof v === "number";
      case "bigint":
        return typeof v === "bigint";
      case "string":
        return typeof v === "string";
      case "bytes":
        return v instanceof Uint8Array;
      case "class": {
        const td = this.describe.types[m.id];
        const cls = hostType(td.qualified_name);
        if (typeof cls === "function" && v instanceof cls) return true;
        // Also match plain objects whose own keys match all required fields of this class.
        if (v !== null && typeof v === "object" && !Array.isArray(v) && Object.getPrototypeOf(v) === Object.prototype) {
          const fnames = new Set((td.fields ?? []).map((f: any) => f.name));
          const vkeys = Object.keys(v);
          const allRequiredPresent = (td.fields ?? []).every(
            (f: any) => f.type.kind === "optional" || f.type.kind === "null" || Object.prototype.hasOwnProperty.call(v, f.name),
          );
          return allRequiredPresent && vkeys.every((k) => fnames.has(k));
        }
        return false;
      }
      case "enum": {
        const td = this.describe.types[m.id];
        return typeof v === "string" && (td.variants ?? []).includes(v);
      }
      case "literal":
        return m.bigint ? typeof v === "bigint" && String(v) === m.value : v === m.value;
      case "list":
        return Array.isArray(v);
      case "map":
        return v instanceof Map || (v !== null && typeof v === "object" && !Array.isArray(v) && Object.getPrototypeOf(v) === Object.prototype);
      case "tuple":
        return Array.isArray(v) && v.length === (m.items ?? []).length;
      default:
        return false;
    }
  }

  encodeClassFieldsMixed(td: any, v: any, w: Writer, typeArgs?: any[]): void {
    const fields = td.fields ?? [];
    for (const fd of fields) {
      const fdesc = typeArgs && typeArgs.length > 0 ? substDescTy(fd.type, typeArgs) : fd.type;
      const val = own(v, fd.name);
      if (val === undefined && fdesc.kind !== "optional" && fdesc.kind !== "null") {
        throw new ArgError(`${td.qualified_name} requires field \`${fd.name}\``);
      }
      try {
        this.encodeMixed(fdesc, val === undefined ? null : val, w);
      } catch (e) {
        atField(e, fd.name);
        throw e;
      }
    }
  }

  callSyncRef(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): unknown {
    const frame = takeArgs();
    let fid: number;
    try {
      fid = this.fid(fi, fqn);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
    }
    const r = this.runSync(TARGET_EXPORT | TARGET_RETURN_HANDLE, fid, args, frame, ctl, fqn, this.throwsByFid.get(fid));
    const dec = this.funcRefDecoders[fi]!;
    this.decoding++;
    try {
      return dec(r);
    } finally {
      this.decoding--;
    }
  }

  callAsyncRef(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): Promise<unknown> {
    const frame = takeArgs();
    let fid: number;
    try {
      fid = this.fid(fi, fqn);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
    }
    const dec = this.funcRefDecoders[fi]!;
    return this.runAsync(TARGET_EXPORT | TARGET_RETURN_HANDLE, fid, args, frame, ctl, fqn, dec, this.throwsByFid.get(fid));
  }

  async awaitFuture(fref: FutureRef<any>, timeoutMs = 0): Promise<unknown> {
    if (this.broken !== null) throw new Error(`the BAML library cannot be used: ${this.broken}`);
    const awaitFn = this.lib.futureAwait;
    if (awaitFn === undefined) throw new NativeUnavailableError("baml_lib_future_await is not available in this library");
    const hid = fref._requireLive();
    const outCall = Buffer.alloc(8);
    const frame: ArgFrame = { hostFns: [], pins: [fref._ref], tokens: [] };
    fref._ref.pins += 1;
    const rc = awaitFn(hid, TARGET_RETURN_HANDLE, BigInt(Math.max(0, Math.trunc(timeoutMs))), outCall);
    if (rc !== OK) {
      this.abortFrame(frame);
      this.raiseRc(rc, hid);
    }
    const cid = Number(readU64(outCall, 0));
    const okT = fref._okT;
    const errT = fref._errT;
    const dec = (r: Reader) => this.decodeAtRef(okT, r);
    const resource = new AsyncResource("BamlFutureAwait");
    const done = new Promise<[number, Buffer]>((resolve, reject) => {
      this.running.set(cid, {
        waiter: { resolve, reject },
        frame,
        resource,
        decode: dec,
        throwsType: errT,
      });
    });
    this.watch();
    const [status, data] = await done;
    if (status !== RETURNED) this.throwCall(status, data, "Future.await", null, true, errT);
    return dec(new Reader(data));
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

  /** `kind` and `args` with the call's options block in front (`$baml.cancel`:
   * option bit 0, one token handle, pinned with the call's arguments), or
   * unchanged when it has none. */
  private withOptions(kind: number, args: Uint8Array, frame: ArgFrame, ctl: Controls | null): [number, Uint8Array] {
    const token = ctl?.cancel ?? null;
    if (token === null) return [kind, args];
    if (!(this.describe.capabilities ?? []).includes("call_options")) {
      throw new NativeUnavailableError(
        `\`$baml.cancel\` is not available with the BAML library ${this.path}: it takes no call options (no \`call_options\` in its capabilities); repack it with this BAML`,
      );
    }
    const ref = owners.get(token);
    if (ref === undefined) {
      throw new TypeError("$baml.cancel: a CancelToken crosses as a handle: only a token the library returned can be sent");
    }
    // Pinned with this call's own frame (the frame being encoded, if any,
    // belongs to an outer call).
    if (ref.closed) throw new TypeError("$baml.cancel: this CancelToken was released: its handle is gone");
    if (ref.st !== state) throw new TypeError("$baml.cancel: this CancelToken belongs to another load of the library");
    ref.pins += 1;
    frame.pins.push(ref);
    const id = ref.id;
    const w = new Writer(20 + args.length);
    w.u32(1);
    w.u32(1);
    w.u64(id);
    w.raw(args);
    return [kind | TARGET_OPTIONS, w.bytes()];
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
    if (this.sysopHandlers.size > 0) {
      this.abortFrame(frame);
      throw new Error(
        "synchronous calls cannot run while JavaScript sysop handlers are registered (the blocked event loop cannot dispatch them); use the async function or a static env override map",
      );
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
    try {
      [kind, args] = this.withOptions(kind, args, frame, ctl);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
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
    try {
      [kind, args] = this.withOptions(kind, args, frame, ctl);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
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
        if (ABORTED.call(signal)) onAbort();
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
        case EVENT_SYSOP:
          this.onSysop(Number(readU64(ev, 24)), readU64(ev, 32), Buffer.from(this.evbuf.subarray(0, n)));
          return;
      }
      // A kind this runtime does not know (partial results, later) is skipped.
    }
  }

  private sysopComplete(opId: number, status: number, data?: Uint8Array | string): void {
    if (!this.lib.sysopComplete) return;
    const buf =
      data === undefined
        ? Buffer.alloc(0)
        : typeof data === "string"
          ? Buffer.from(data, "utf8")
          : Buffer.from(data.buffer, data.byteOffset, data.byteLength);
    this.lib.sysopComplete(opId, status, buf, buf.length);
  }

  private onSysop(opId: number, tag: bigint, data: Buffer): void {
    const kind = Number(tag & 0xffffffffn);
    const verb = Number((tag >> 32n) & 0xffffffffn);
    const handler = this.sysopHandlers.get(kind);
    if (kind === SYSOP_KIND_HTTP) {
      if (verb === 2) {
        const op = this.httpOps.get(opId);
        if (op !== undefined) {
          op.aborted = true;
          op.controller.abort();
          op.cancelActive?.();
          op.wake?.();
        }
        return;
      }
      if (verb === 1) {
        const op = this.httpOps.get(opId);
        if (op !== undefined) {
          const credits = data.length >= 4 ? data.readUInt32LE(0) : 1;
          op.credits = Math.min(0xffffffff, op.credits + credits);
          op.wake?.();
        }
        return;
      }
      if (verb === 0) {
        if (!handler) {
          this.sysopComplete(opId, SYSOP_STATUS_ERROR, "no JS HTTP sysop handler registered");
          return;
        }
        const op = {
          aborted: false,
          credits: 0,
          controller: new AbortController(),
          wake: null as (() => void) | null,
          cancelActive: null as (() => void) | null,
        };
        this.httpOps.set(opId, op);
        void this.runHttpSysop(opId, op, handler, data);
        return;
      }
    }
    if (kind === SYSOP_KIND_ENV) {
      if (verb === 1) return; // ENV_CANCEL
      if (verb === 0) {
        if (!handler) {
          this.sysopComplete(opId, SYSOP_STATUS_END);
          return;
        }
        void (async () => {
          try {
            const val = await handler(data.toString("utf8"));
            if (val === null || val === undefined) this.sysopComplete(opId, SYSOP_STATUS_END);
            else this.sysopComplete(opId, SYSOP_STATUS_DATA, String(val));
          } catch (e: any) {
            this.sysopComplete(opId, SYSOP_STATUS_ERROR, e instanceof Error ? e.message : String(e));
          }
        })();
        return;
      }
    }
    if (handler) {
      handler(verb, opId, data, (id: number, st: number, payload?: Uint8Array | string) =>
        this.sysopComplete(id, st, payload),
      );
    } else if (opId !== 0) {
      this.sysopComplete(opId, SYSOP_STATUS_ERROR, `no JS sysop handler for kind ${kind}`);
    }
  }

  private waitHttpCredit(op: {
    aborted: boolean;
    credits: number;
    wake: (() => void) | null;
  }): Promise<boolean> {
    if (op.aborted) return Promise.resolve(false);
    if (op.credits > 0) {
      if (op.credits < 0xffffffff) op.credits -= 1;
      return Promise.resolve(true);
    }
    return new Promise<boolean>((resolve) => {
      const check = () => {
        if (op.aborted) {
          op.wake = null;
          resolve(false);
        } else if (op.credits > 0) {
          op.wake = null;
          if (op.credits < 0xffffffff) op.credits -= 1;
          resolve(true);
        }
      };
      op.wake = check;
    });
  }

  private raceHttpAbort<T>(
    op: { aborted: boolean; controller: AbortController },
    promise: Promise<T>,
  ): Promise<{ aborted: true } | { aborted: false; value: T }> {
    if (op.aborted) return Promise.resolve({ aborted: true });
    return new Promise((resolve, reject) => {
      const onAbort = () => resolve({ aborted: true });
      op.controller.signal.addEventListener("abort", onAbort, { once: true });
      promise.then(
        (value) => {
          op.controller.signal.removeEventListener("abort", onAbort);
          resolve(op.aborted ? { aborted: true } : { aborted: false, value });
        },
        (err) => {
          op.controller.signal.removeEventListener("abort", onAbort);
          if (op.aborted) resolve({ aborted: true });
          else reject(err);
        },
      );
    });
  }

  private async runHttpSysop(
    opId: number,
    op: {
      aborted: boolean;
      credits: number;
      controller: AbortController;
      wake: (() => void) | null;
      cancelActive: (() => void) | null;
    },
    handler: (req: NativeHttpRequest) => any,
    data: Buffer,
  ): Promise<void> {
    try {
      if (data.length < 4) {
        this.sysopComplete(opId, SYSOP_STATUS_ERROR, "malformed HTTP sysop request");
        return;
      }
      const jsonLen = data.readUInt32LE(0);
      const meta = JSON.parse(data.toString("utf8", 4, 4 + jsonLen));
      const req: NativeHttpRequest = {
        method: String(meta.method ?? "GET"),
        url: String(meta.url ?? ""),
        headers: Array.isArray(meta.headers) ? meta.headers.map((p: any) => [String(p[0]), String(p[1])]) : [],
        body: new Uint8Array(data.subarray(4 + jsonLen)),
        timeoutMs: meta.timeout_ms ?? null,
        connectTimeoutMs: meta.connect_timeout_ms ?? null,
        signal: op.controller.signal,
      };
      const respRes = await this.raceHttpAbort(op, Promise.resolve().then(() => handler(req)));
      if (respRes.aborted) return;
      const resp = respRes.value;
      const status = Number(resp?.status ?? 200);
      const url = typeof resp?.url === "string" && resp.url.length > 0 ? resp.url : req.url;
      const headers: Array<[string, string]> = [];
      if (resp?.headers) {
        if (Array.isArray(resp.headers)) {
          for (const pair of resp.headers) headers.push([String(pair[0]), String(pair[1])]);
        } else if (typeof resp.headers.forEach === "function") {
          resp.headers.forEach((v: string, k: string) => headers.push([String(k), String(v)]));
        } else if (typeof resp.headers === "object") {
          for (const [k, v] of Object.entries(resp.headers)) headers.push([String(k), String(v)]);
        }
      }
      this.sysopComplete(opId, SYSOP_STATUS_DATA, JSON.stringify({ status, url, headers }));
      const body = resp?.body;
      if (body === null || body === undefined) {
        if (!(await this.waitHttpCredit(op))) return;
        if (typeof resp?.arrayBuffer === "function") {
          const abRes = await this.raceHttpAbort(op, Promise.resolve(resp.arrayBuffer()));
          if (abRes.aborted) return;
          this.sysopComplete(opId, SYSOP_STATUS_END, new Uint8Array(abRes.value));
        } else {
          this.sysopComplete(opId, SYSOP_STATUS_END);
        }
      } else if (typeof body === "string" || body instanceof Uint8Array) {
        if (!(await this.waitHttpCredit(op))) return;
        this.sysopComplete(opId, SYSOP_STATUS_END, body);
      } else if (typeof body.getReader === "function") {
        const reader = body.getReader();
        op.cancelActive = () => {
          void reader.cancel().catch(() => {});
        };
        try {
          for (;;) {
            if (!(await this.waitHttpCredit(op))) {
              await reader.cancel().catch(() => {});
              return;
            }
            for (;;) {
              const readRes = await this.raceHttpAbort(op, reader.read());
              if (readRes.aborted) {
                await reader.cancel().catch(() => {});
                return;
              }
              const { done, value } = readRes.value;
              if (done) {
                if (!op.aborted) this.sysopComplete(opId, SYSOP_STATUS_END);
                return;
              }
              if (value && value.length > 0) {
                this.sysopComplete(opId, SYSOP_STATUS_DATA, value);
                break;
              }
            }
          }
        } finally {
          op.cancelActive = null;
        }
      } else if (Symbol.asyncIterator in body) {
        const iter = body[Symbol.asyncIterator]();
        op.cancelActive = () => {
          if (typeof iter.return === "function") void Promise.resolve(iter.return()).catch(() => {});
        };
        try {
          for (;;) {
            if (!(await this.waitHttpCredit(op))) {
              if (typeof iter.return === "function") await Promise.resolve(iter.return()).catch(() => {});
              return;
            }
            for (;;) {
              const stepRes = await this.raceHttpAbort(op, iter.next());
              if (stepRes.aborted) {
                if (typeof iter.return === "function") await Promise.resolve(iter.return()).catch(() => {});
                return;
              }
              if (stepRes.value.done) {
                if (!op.aborted) this.sysopComplete(opId, SYSOP_STATUS_END);
                return;
              }
              const chunk = stepRes.value.value;
              if (chunk && chunk.length > 0) {
                this.sysopComplete(opId, SYSOP_STATUS_DATA, chunk);
                break;
              }
            }
          }
        } finally {
          op.cancelActive = null;
        }
      } else {
        if (!(await this.waitHttpCredit(op))) return;
        this.sysopComplete(opId, SYSOP_STATUS_END, String(body));
      }
    } catch (e: any) {
      if (op.aborted) return;
      if (e?.name === "TimeoutError" || e?.name === "AbortError") {
        this.sysopComplete(opId, SYSOP_STATUS_TIMEOUT, "timeout");
      } else {
        this.sysopComplete(opId, SYSOP_STATUS_ERROR, e instanceof Error ? e.message : String(e));
      }
    } finally {
      op.wake = null;
      op.cancelActive = null;
      this.httpOps.delete(opId);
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
    // The callback's own async resource, destroyed once it has answered (as
    // today: `destroy` comes when the execution ends, not at collection).
    let execution: AsyncResource | null = null;
    const send = (make: () => Answer) => {
      if (replied) return;
      replied = true;
      queueMicrotask(() => execution?.emitDestroy());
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
    const child = () => {
      execution = new AsyncResource("BamlHostCallback");
      return execution.runInAsyncScope(run);
    };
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
      const value = this.decodeAtRef(throwsType, new Reader(data));
      const original = hostErrorOf(this, value);
      if (original !== NONE) throw original;
      const className = classNameOf(value);
      throw new BamlError(`${className ?? typeof value}: ${describeThrown(value)}`, { value, className });
    }
    if (status === TIMED_OUT) throw timeoutError(fqn, ctl?.timeoutMs ?? 0);
    // A call its cancel token ended rejects with `BamlAbortError`, sync too,
    // as today.
    throwStatus(status, data, fqn, asynchronous || (status === CANCELLED && (ctl?.cancel ?? null) !== null));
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
  const st = state;
  for (let i = 0; i < n; i++) {
    out[i] = st !== null ? st.decodeAtRef(described?.params?.[i], r) : decAt(described?.params?.[i], r);
  }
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
    abortArgs();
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
      if (/was not issued with (?:this parameter's|the) exact type/.test(msg)) {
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
  /** How many times the host received this handle into this object: the
   * library counts each crossing of one BAML object (always the same id
   * while the host holds it), and gets one count back per crossing. */
  counts = 1;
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
    const live = liveHandles.get(this.st);
    if (live !== undefined && live.get(this.id)?.deref() === undefined) live.delete(this.id);
    if (this.st === state && this.st.broken === null) {
      for (let i = 0; i < this.counts; i++) this.st.lib.release(this.id);
    }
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

/** Per load, handle id -> the object that owns it: one BAML object is one
 * reference on the host, so a second crossing of an object the host still
 * holds gives back the same JS object (`same(h) === h`). */
const liveHandles = new WeakMap<State, Map<bigint, WeakRef<object>>>();

function own_(o: object, id: bigint): void {
  const ref = new HandleRef(id, state!);
  owners.set(o, ref);
  finalizer.register(o, ref, ref);
  let live = liveHandles.get(state!);
  if (live === undefined) liveHandles.set(state!, (live = new Map()));
  live.set(id, new WeakRef(o));
}

/** The object of this load that owns handle `id`, when the host still
 * holds it (not released): it takes one more count, given back with the
 * others when it is released or collected. */
function liveOwner(id: bigint): any {
  const o = state === null ? undefined : liveHandles.get(state)?.get(id)?.deref();
  if (o === undefined) return undefined;
  const ref = owners.get(o);
  if (ref === undefined || ref.closed) return undefined;
  ref.counts += 1;
  return o;
}

/** An instance of the generated class `cls` that owns handle `id`: an opaque
 * class (a Rust-backed class: files, sockets, cancel tokens), the only kind
 * of class that crosses as a handle. */
export function handleObj(cls: any, id: bigint): unknown {
  const same = liveOwner(id);
  if (same !== undefined) return same;
  let o: any;
  if (cls.prototype instanceof BamlReference) o = new cls(HANDLE);
  else if (registry.handleWithMethods.has(cls)) o = new cls({});
  else o = Object.create(cls.prototype);
  own_(o, id);
  return o;
}

/** The handle an instance of `cls` holds, pinned for this call. Only an
 * object the library returned holds one: one built in JS has nothing to
 * send. */
export function handleOf(v: unknown, cls: any, what: string): bigint {
  const ref = v !== null && (typeof v === "object" || typeof v === "function") ? owners.get(v as object) : undefined;
  if (!(v instanceof cls) || ref === undefined) {
    throw new ArgError(
      `${what} crosses as a handle with the native back end: only an instance BAML returned can be sent, not ${v instanceof cls ? "one built in JS" : describeValue(v)}`,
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
  if (v instanceof BamlRef || v instanceof BamlWeakRef) {
    v.release();
    return;
  }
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
  const same = liveOwner(id);
  if (same !== undefined) return same;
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
      if (!containsBamlRef(values)) {
        spec.args(values, w);
      } else {
        w.u32(values.length);
        for (const val of values) encAny(val, w);
      }
    } catch (e) {
      const fr = takeArgs();
      st.abortFrame(fr);
      if (e instanceof ArgError) throw badArgument("BAML closure", e);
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
    const ret = (r: Reader) => st.decodeAtRef(spec.described?.returns, r);
    if (asynchronous) return st.runAsync(TARGET_CALLABLE | TARGET_RETURN_HANDLE, target, bytes, frame, ctl, "BAML closure", ret, spec.described?.throws);
    const r = st.runSync(TARGET_CALLABLE | TARGET_RETURN_HANDLE, target, bytes, frame, ctl, "BAML closure", spec.described?.throws);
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
  const same = liveOwner(id);
  if (same !== undefined) return same;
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
let options = { path: null as string | null, workers: 0, maxCalls: 0, sysops: null as NativeSysops | null };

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

const DEFAULT_LIB_STEM = "baml_program";

function defaultLibraryPath(): string {
  const ext = process.platform === "darwin" ? "dylib" : process.platform === "win32" ? "dll" : "so";
  return path.join(hereDir(), `${DEFAULT_LIB_STEM}.${ext}`);
}

/** Loads the program's library. Optional: the first call loads it with the
 * defaults. `path` defaults to `$BAML_NATIVE_LIBRARY`, else
 * `baml_program.<so|dylib|dll>` next to the generated package. `workers`
 * (0: one per core) and `maxCalls` (0: 16384) go to `baml_lib_init`. The
 * library has one instance per process, usable from the thread that loads
 * it (not from `worker_threads`). */
export function initNative(opts: { path?: string; workers?: number; maxCalls?: number; sysops?: NativeSysops } = {}): void {
  if (state !== null) throw new Error(`the BAML library is already loaded from ${state.path}`);
  options = { path: opts.path ?? null, workers: opts.workers ?? 0, maxCalls: opts.maxCalls ?? 0, sysops: opts.sysops ?? null };
  ensure();
}

/** Program metadata matching the Wasm runtime's `BamlProgramInfo` shape. */
export function programInfo(): import("./_baml_ffi.js").BamlProgramInfo {
  const st = state ?? ensure();
  return {
    mode: "library",
    functions: (st.describe.functions ?? []).map((f: any) => ({
      name: String(f.name),
      doc: typeof f.doc === "string" ? f.doc : "",
      params: (f.params ?? []).map((p: any) => ({
        name: String(p.name),
        has_default: Boolean(p.has_default ?? p.default),
      })),
    })),
  };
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
    state = new State(p, options.workers, options.maxCalls, options.sysops);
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

// ---------------------------------------------------------------------------
// The body of a generated function: one routine for every function, built
// from the generated codecs of its parameters' and result's types.
// ---------------------------------------------------------------------------

/** An encoder of one type (typed form). */
export type Enc = (v: any, w: Writer) => void;
/** How an omitted argument is written: 0 absent (a default applies, or the
 * library refuses a required one), 1 a present null (an optional or
 * `unknown` parameter), 2 present with no bytes (a `null` parameter). */
export type Absent = 0 | 1 | 2;

const W = new Writer();
/** Encoders running (a getter on an argument can call another function): a
 * nested one gets a writer of its own. */
let writing = 0;

function writeAbsent(w: Writer, a: Absent): void {
  if (a === 0) w.u8(0);
  else if (a === 1) {
    w.u8(1);
    w.u8(0);
  } else w.u8(1);
}

/** Function `fi`'s call: `call(a0, ..., ctl)` for up to two parameters,
 * `call([a0, ...], ctl)` for more; `undefined` omits an argument. Built once
 * per function; no and one or two parameters get their own loop-free
 * encoder. */
export function functionSpec(
  fi: number,
  fqn: string,
  names: readonly string[],
  encoders: readonly Enc[],
  absent: readonly Absent[],
  _decode: (r: Reader) => any,
  mode: "sync" | "async" = "sync",
): any {
  let ok: boolean[] | null = codecs === null ? null : codecs.OK;
  const n = encoders.length;
  const start = (): Writer => {
    if (ok === null || !ok[fi]) {
      prepare(fi, fqn);
      ok = codecs!.OK;
    }
    const w = writing++ === 0 ? W.reset() : new Writer(64);
    beginArgs();
    return w;
  };
  const encodeOne = (stCur: State, w: Writer, name: string, enc: Enc, abs: Absent, pty: any, x: any): void => {
    if (x === undefined) {
      writeAbsent(w, abs);
      return;
    }
    if (x instanceof BamlRef && pty !== undefined && stCur.isHandleBearingDesc(pty) && stCur.matchesRefType(pty, x)) {
      w.u8(ARG_HANDLE);
      w.u64(x._live(name));
      return;
    }
    if (pty !== undefined && (x instanceof BamlRef || containsBamlRef(x) || pty.kind === "future")) {
      w.u8(ARG_MIXED);
      stCur.encodeMixed(pty, x, w);
      return;
    }
    const mark = markArgs();
    const p0 = w.p;
    try {
      w.u8(ARG_PRESENT);
      enc(x, w);
    } catch (e) {
      w.p = p0;
      rollbackArgs(mark);
      if (pty !== undefined && (x instanceof BamlRef || containsBamlRef(x))) {
        w.u8(ARG_MIXED);
        stCur.encodeMixed(pty, x, w);
      } else {
        throw e;
      }
    }
  };
  let encode: (a0?: any, a1?: any) => Uint8Array;
  if (n === 0) {
    encode = () => {
      start();
      writing--;
      return new Uint8Array(0);
    };
  } else if (n === 1) {
    const [e0] = encoders;
    const [s0] = absent;
    const [n0] = names;
    encode = (a0: any) => {
      const w = start();
      try {
        const stCur = state ?? ensure();
        const pty = stCur.funcParamTypes[fi]?.[0];
        encodeOne(stCur, w, n0, e0, s0, pty, a0);
        return w.bytes();
      } catch (e) {
        abortArgs();
        if (e instanceof ReleasedHandleError) throw e;
        throw badArgument(fqn, e, n0);
      } finally {
        writing--;
      }
    };
  } else if (n === 2) {
    const [e0, e1] = encoders;
    const [s0, s1] = absent;
    const [n0, n1] = names;
    encode = (a0: any, a1: any) => {
      const w = start();
      let curName = n0;
      try {
        const stCur = state ?? ensure();
        const ptys = stCur.funcParamTypes[fi];
        encodeOne(stCur, w, n0, e0, s0, ptys?.[0], a0);
        curName = n1;
        encodeOne(stCur, w, n1, e1, s1, ptys?.[1], a1);
        return w.bytes();
      } catch (e) {
        abortArgs();
        if (e instanceof ReleasedHandleError) throw e;
        throw badArgument(fqn, e, e instanceof ArgError && e.param !== undefined ? e.param : curName);
      } finally {
        writing--;
      }
    };
  } else {
    encode = (xs: any[]) => {
      const w = start();
      let i = 0;
      try {
        const stCur = state ?? ensure();
        const ptys = stCur.funcParamTypes[fi];
        for (; i < n; i++) {
          encodeOne(stCur, w, names[i], encoders[i], absent[i], ptys?.[i], xs[i]);
        }
        return w.bytes();
      } catch (e) {
        abortArgs();
        if (e instanceof ReleasedHandleError) throw e;
        throw badArgument(fqn, e, names[i]);
      } finally {
        writing--;
      }
    };
  }
  const sync = (bytes: Uint8Array, ctl: Controls | null): any => (state ?? ensure()).callSyncRef(fi, bytes, ctl, fqn);
  const later = (bytes: Uint8Array, ctl: Controls | null): Promise<any> => (state ?? ensure()).callAsyncRef(fi, bytes, ctl, fqn);
  if (mode === "async") {
    if (n === 0) return async (ctl: Controls | null) => await later(encode(), ctl);
    if (n === 1) return async (a0: any, ctl: Controls | null) => await later(encode(a0), ctl);
    if (n === 2) return async (a0: any, a1: any, ctl: Controls | null) => await later(encode(a0, a1), ctl);
    return async (xs: any[], ctl: Controls | null) => await later(encode(xs), ctl);
  }
  if (n === 0) return (ctl: Controls | null) => sync(encode(), ctl);
  if (n === 1) return (a0: any, ctl: Controls | null) => sync(encode(a0), ctl);
  if (n === 2) return (a0: any, a1: any, ctl: Controls | null) => sync(encode(a0, a1), ctl);
  return (xs: any[], ctl: Controls | null) => sync(encode(xs), ctl);
}

// ---------------------------------------------------------------------------
// Bridge3 v6 live handle proxies
// ---------------------------------------------------------------------------

/** Internal constructor tokens so generated `FooRef` subclasses run full JS
 * class initialization (including own method arrows) without `Object.create`. */
export const REF_HANDLE_TOKEN: unique symbol = Symbol("baml.refHandle");
export const REF_ALLOC_TOKEN: unique symbol = Symbol("baml.refAlloc");

function containsBamlRef(v: unknown, seen?: Set<unknown>): boolean {
  if (v instanceof BamlRef) return true;
  if (v === null || v === undefined || typeof v !== "object") return false;
  if (v instanceof Uint8Array || v instanceof Date) return false;
  if (seen === undefined) seen = new Set();
  if (seen.has(v)) return false;
  seen.add(v);
  if (Array.isArray(v)) {
    for (let i = 0; i < v.length; i++) if (containsBamlRef(v[i], seen)) return true;
    return false;
  }
  if (v instanceof Map) {
    for (const [k, val] of v.entries()) {
      if (containsBamlRef(k, seen) || containsBamlRef(val, seen)) return true;
    }
    return false;
  }
  for (const k of Object.keys(v)) {
    if (containsBamlRef((v as Record<string, unknown>)[k], seen)) return true;
  }
  return false;
}

function withHandleOpFrame<T>(st: State, encodeFn: (w: Writer) => void, callFn: (bytes: Uint8Array) => T): T {
  const w = new Writer(64);
  beginArgs();
  try {
    encodeFn(w);
  } catch (e) {
    const f = takeArgs();
    st.abortFrame(f);
    throw e;
  }
  const frame = takeArgs();
  const bytes = Buffer.from(w.bytes());
  try {
    const out = callFn(bytes);
    st.commitTokens(frame);
    st.finishFrame(frame);
    return out;
  } catch (e) {
    st.abortFrame(frame);
    throw e;
  }
}

function substDescTy(t: any, typeArgs?: any[]): any {
  if (!typeArgs || typeArgs.length === 0 || t === null || t === undefined || typeof t !== "object") return t;
  if (t.kind === "erased" && typeof t.type_param === "number") {
    return typeArgs[t.type_param] ?? t;
  }
  if (t.kind === "list" || t.kind === "optional") {
    return { ...t, of: substDescTy(t.of, typeArgs) };
  }
  if (t.kind === "map") {
    return { ...t, key: substDescTy(t.key, typeArgs), value: substDescTy(t.value, typeArgs) };
  }
  if (t.kind === "tuple" && Array.isArray(t.items)) {
    return { ...t, items: t.items.map((x: any) => substDescTy(x, typeArgs)) };
  }
  if (t.kind === "union" && Array.isArray(t.members)) {
    return { ...t, members: t.members.map((x: any) => substDescTy(x, typeArgs)) };
  }
  if (t.kind === "class" && Array.isArray(t.args)) {
    return { ...t, args: t.args.map((x: any) => substDescTy(x, typeArgs)) };
  }
  return t;
}

export type BamlTypeDesc =
  | { kind: "int" | "float" | "bool" | "string" | "bytes" | "bigint" | "null" }
  | { kind: "class_ref"; refCls: typeof BamlRef; args?: readonly BamlTypeDesc[] }
  | { kind: "list" | "optional"; of: BamlTypeDesc }
  | { kind: "map"; key: BamlTypeDesc; value: BamlTypeDesc }
  | { kind: "tuple"; items: readonly BamlTypeDesc[] }
  | { kind: "raw"; desc: any };

export const bamlType = {
  int: (): BamlTypeDesc => ({ kind: "int" }),
  float: (): BamlTypeDesc => ({ kind: "float" }),
  bool: (): BamlTypeDesc => ({ kind: "bool" }),
  string: (): BamlTypeDesc => ({ kind: "string" }),
  bytes: (): BamlTypeDesc => ({ kind: "bytes" }),
  bigint: (): BamlTypeDesc => ({ kind: "bigint" }),
  null: (): BamlTypeDesc => ({ kind: "null" }),
  of: (refCls: typeof BamlRef, args?: readonly BamlTypeDesc[]): BamlTypeDesc => ({ kind: "class_ref", refCls, args }),
  list: (of: BamlTypeDesc): BamlTypeDesc => ({ kind: "list", of }),
  map: (key: BamlTypeDesc, value: BamlTypeDesc): BamlTypeDesc => ({ kind: "map", key, value }),
  optional: (of: BamlTypeDesc): BamlTypeDesc => ({ kind: "optional", of }),
  tuple: (...items: BamlTypeDesc[]): BamlTypeDesc => ({ kind: "tuple", items }),
};

function resolveTypeDesc(st: State, td: BamlTypeDesc): any {
  switch (td.kind) {
    case "int":
    case "float":
    case "bool":
    case "string":
    case "bytes":
    case "bigint":
    case "null":
      return { kind: td.kind };
    case "class_ref": {
      const tid = td.refCls.$bamlTypeId;
      if (tid === null) {
        throw new NativeUnavailableError(`\`${td.refCls.name}\` is not bound in this native library`);
      }
      const out: any = { kind: "class", id: tid };
      if (td.args && td.args.length > 0) {
        out.args = td.args.map((a) => resolveTypeDesc(st, a));
      }
      return out;
    }
    case "list":
    case "optional":
      return { kind: td.kind, of: resolveTypeDesc(st, td.of) };
    case "map":
      return { kind: "map", key: resolveTypeDesc(st, td.key), value: resolveTypeDesc(st, td.value) };
    case "tuple":
      return { kind: "tuple", items: td.items.map((x) => resolveTypeDesc(st, x)) };
    case "raw":
      return td.desc;
  }
}

export const REF_ALLOC_TYPED_TOKEN = Symbol("baml.ref.alloc_typed");

export class BamlRef {
  static $bamlQn = "";
  static $bamlTypeId: number | null = null;
  static $bamlFieldsDesc: any[] = [];
  static $bamlFieldIndex = new Map<string, number>();

  readonly _st: State;
  readonly _hid: bigint;
  readonly _typeKey: string;
  readonly _ref: HandleRef;
  readonly _kind: number;
  readonly _typeId: number | null;
  readonly _descTy: any;
  _released = false;

  constructor(token: unknown, a?: any, b?: any, c?: any, d?: any, e?: any, f?: any) {
    if (token === REF_ALLOC_TYPED_TOKEN) {
      const cls: typeof BamlRef = a;
      const typeArgs: readonly BamlTypeDesc[] = b ?? [];
      const init: Record<string, unknown> = c ?? {};
      const st = state ?? ensure();
      const tid = cls.$bamlTypeId;
      if (tid === null) {
        throw new NativeUnavailableError(`\`${cls.name}\` is not bound in this native library`);
      }
      const td = st.describe.types[tid];
      const resolvedArgs = typeArgs.map((arg) => resolveTypeDesc(st, arg));
      const descTy = { kind: "class", id: tid, args: resolvedArgs };
      const typeJson = Buffer.from(JSON.stringify(descTy), "utf8");
      const outHandle = Buffer.alloc(8);
      withHandleOpFrame(
        st,
        (w) => st.encodeClassFieldsMixed(td, init, w, resolvedArgs),
        (bytes) => {
          const rc = st.lib.allocTyped!(typeJson, typeJson.length, bytes, bytes.length, outHandle);
          if (rc !== OK) st.raiseRc(rc);
        },
      );
      const hid = readU64(outHandle, 0);
      const typeKey = `instance:${tid}`;
      this._st = st;
      this._hid = hid;
      this._typeKey = typeKey;
      this._kind = HANDLE_KIND_INSTANCE;
      this._typeId = tid;
      this._descTy = descTy;
      const ref = new HandleRef(hid, st);
      this._ref = ref;
      st.refFinalizer.register(this, ref, ref);
      st.intern.set(`${hid}:${typeKey}`, new WeakRef(this));
      return;
    }
    if (token === REF_ALLOC_TOKEN) {
      const cls: typeof BamlRef = a;
      const init: Record<string, unknown> = b ?? {};
      const st = state ?? ensure();
      const tid = cls.$bamlTypeId;
      if (tid === null) {
        throw new NativeUnavailableError(`\`${cls.name}\` is not bound in this native library`);
      }
      const td = st.describe.types[tid];
      const outHandle = Buffer.alloc(8);
      withHandleOpFrame(
        st,
        (w) => st.encodeClassFieldsMixed(td, init, w),
        (bytes) => {
          const rc = st.lib.alloc!(tid, bytes, bytes.length, outHandle);
          if (rc !== OK) st.raiseRc(rc);
        },
      );
      const hid = readU64(outHandle, 0);
      const typeKey = `instance:${tid}`;
      this._st = st;
      this._hid = hid;
      this._typeKey = typeKey;
      this._kind = HANDLE_KIND_INSTANCE;
      this._typeId = tid;
      this._descTy = { kind: "class", id: tid };
      const ref = new HandleRef(hid, st);
      this._ref = ref;
      st.refFinalizer.register(this, ref, ref);
      st.intern.set(`${hid}:${typeKey}`, new WeakRef(this));
      return;
    }
    if (token !== REF_HANDLE_TOKEN || a === undefined || b === undefined || c === undefined) {
      throw new TypeError("BamlRef cannot be constructed directly");
    }
    const st: State = a;
    const hid: bigint = b;
    const typeKey: string = c;
    const kind: number | undefined = d;
    const tid: number | null | undefined = e;
    const descTy: any = f;
    this._st = st;
    this._hid = hid;
    this._typeKey = typeKey;
    const cls = this.constructor as typeof BamlRef;
    this._kind = kind ?? HANDLE_KIND_INSTANCE;
    this._typeId = tid !== undefined ? tid : cls.$bamlTypeId;
    this._descTy = descTy ?? (this._typeId !== null ? { kind: "class", id: this._typeId } : undefined);
    const ref = new HandleRef(hid, st);
    this._ref = ref;
    st.refFinalizer.register(this, ref, ref);
  }

  _requireLive(): bigint {
    if (this._released || this._ref.closed) {
      throw new ReleasedHandleError(`${this.constructor.name} handle 0x${this._hid.toString(16)} was released`);
    }
    return this._hid;
  }

  _live(what: string): bigint {
    if (this._released || this._ref.closed) {
      throw new ReleasedHandleError(`${what} handle 0x${this._hid.toString(16)} was released`);
    }
    return this._ref.live(what);
  }

  release(): void {
    if (this._released) return;
    this._released = true;
    const key = `${this._hid}:${this._typeKey}`;
    if (this._st.intern.get(key)?.deref() === this) {
      this._st.intern.delete(key);
    }
    this._st.refFinalizer.unregister(this._ref);
    this._ref.close();
  }

  [Symbol.dispose](): void {
    this.release();
  }

  equals(other: unknown): boolean {
    return other instanceof BamlRef && this._hid === other._hid && this._st === other._st;
  }

  repr(): string {
    if (this._released || this._ref.closed) {
      return `<${this.constructor.name} released 0x${this._hid.toString(16)}>`;
    }
    const fn = this._st.lib.repr;
    if (fn === undefined) return `<${this.constructor.name} 0x${this._hid.toString(16)}>`;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(this._hid, out, cap, outLen, outTake), this._hid);
    return bytes.toString("utf8");
  }

  toString(): string {
    try {
      return this.repr();
    } catch {
      return `<${this.constructor.name} 0x${this._hid.toString(16)}>`;
    }
  }

  snapshot(): any {
    const hid = this._requireLive();
    const fn = this._st.lib.snapshot!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, out, cap, outLen, outTake), hid);
    return decAny(new Reader(bytes));
  }

  downgrade(): BamlWeakRef<any> {
    const hid = this._requireLive();
    const outWeak = Buffer.alloc(8);
    const rc = this._st.lib.handleDowngrade!(hid, outWeak);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    const weakId = readU64(outWeak, 0);
    const kind = this._kind;
    const tid = this._typeId ?? 0xffffffff;
    const descTy = this._descTy;
    return new BamlWeakRef(this._st, weakId, (strongHid) => this._st.wrapRefHandle(strongHid, kind, tid, descTy) as any);
  }

  _fieldGet(fieldName: string): any {
    const hid = this._requireLive();
    const cls = this.constructor as typeof BamlRef;
    const tid = cls.$bamlTypeId!;
    const idx = cls.$bamlFieldIndex.get(fieldName)!;
    const rawDesc = cls.$bamlFieldsDesc[idx].type;
    const fdesc = this._descTy?.args ? substDescTy(rawDesc, this._descTy.args) : rawDesc;
    const fn = this._st.lib.fieldGet!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, tid, idx, out, cap, outLen, outTake), hid);
    return this._st.decodeAtRef(fdesc, new Reader(bytes));
  }

  _fieldSet(fieldName: string, value: unknown): void {
    const hid = this._requireLive();
    const cls = this.constructor as typeof BamlRef;
    const tid = cls.$bamlTypeId!;
    const idx = cls.$bamlFieldIndex.get(fieldName)!;
    const rawDesc = cls.$bamlFieldsDesc[idx].type;
    const fdesc = this._descTy?.args ? substDescTy(rawDesc, this._descTy.args) : rawDesc;
    const fn = this._st.lib.fieldSet!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(fdesc, value, w),
      (bytes) => {
        const rc = fn(hid, tid, idx, bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  static _allocInit<T extends BamlRef>(this: any, init: Record<string, unknown>): T {
    const st = state ?? ensure();
    const tid: number | null = this.$bamlTypeId;
    if (tid === null) {
      throw new NativeUnavailableError(`\`${this.name}\` is not bound in this native library`);
    }
    const td = st.describe.types[tid];
    const outHandle = Buffer.alloc(8);
    withHandleOpFrame(
      st,
      (w) => st.encodeClassFieldsMixed(td, init, w),
      (bytes) => {
        const rc = st.lib.alloc!(tid, bytes, bytes.length, outHandle);
        if (rc !== OK) st.raiseRc(rc);
      },
    );
    const hid = readU64(outHandle, 0);
    return st.internProxy(hid, `instance:${tid}`, (s, h, tk) => new this(REF_HANDLE_TOKEN, s, h, tk));
  }
}

export class InterfaceRef extends BamlRef {
  static $bamlIfaceTypeId: number | null = null;
  static $bamlIfaceFields = new Map<string, any>();

  private _concreteTypeId(): number {
    if (this._typeId !== null && this._typeId !== 0xffffffff) return this._typeId;
    const hid = this._requireLive();
    const out = Buffer.alloc(4);
    const rc = this._st.lib.handleTypeId!(hid, out);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    const tid = out.readUInt32LE(0);
    (this as any)._typeId = tid;
    return tid;
  }

  asConcrete(): BamlRef {
    const hid = this._requireLive();
    const tid = this._concreteTypeId();
    const rc = this._st.lib.handleRetain!(hid);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    return this._st.wrapRefHandle(hid, this._kind, tid) as BamlRef;
  }

  private _fieldDescForName(fieldName: string): any {
    const cls = this.constructor as typeof InterfaceRef;
    const fromIface = cls.$bamlIfaceFields.get(fieldName);
    if (fromIface !== undefined) return fromIface;
    const tid = this._concreteTypeId();
    const td = this._st.describe.types[tid];
    for (const fd of td?.fields ?? []) {
      if (fd.name === fieldName) return fd.type;
    }
    return undefined;
  }

  _fieldGetByName(fieldName: string): any {
    const hid = this._requireLive();
    const nb = Buffer.from(fieldName, "utf8");
    const fn = this._st.lib.fieldGetByName!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, nb, nb.length, out, cap, outLen, outTake), hid);
    const fdesc = this._fieldDescForName(fieldName);
    return this._st.decodeAtRef(fdesc, new Reader(bytes));
  }

  _fieldSetByName(fieldName: string, value: unknown): void {
    const hid = this._requireLive();
    const fdesc = this._fieldDescForName(fieldName);
    if (fdesc === undefined) {
      throw new FieldNotFoundError(`field \`${fieldName}\` not found on ${this.constructor.name}`);
    }
    const nb = Buffer.from(fieldName, "utf8");
    const fn = this._st.lib.fieldSetByName!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(fdesc, value, w),
      (bytes) => {
        const rc = fn(hid, nb, nb.length, bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  _callIfaceMethod(methodName: string, args: unknown[], isAsync: boolean): any {
    const hid = this._requireLive();
    const tid = this._concreteTypeId();
    const cls = this.constructor as typeof InterfaceRef;
    const f = this._st.ifaceMethods.get(`${cls.$bamlQn}\0${tid}\0${methodName}`);
    if (f === undefined) {
      const clsQn = this._st.describe.types[tid]?.qualified_name ?? String(tid);
      throw new NativeUnavailableError(`interface method \`${cls.$bamlQn}.${methodName}\` not exported for \`${clsQn}\``);
    }
    const fid: number = f.id;
    const fqn: string = f.qualified_name;
    const params: any[] = f.params ?? [];
    const allArgs = [this, ...args];
    const w = new Writer();
    beginArgs();
    let frame: ArgFrame;
    try {
      for (let i = 0; i < params.length; i++) {
        const p = params[i];
        const val = allArgs[i];
        if (i === 0) {
          w.u8(ARG_HANDLE);
          w.u64(this._live("self"));
        } else if (val instanceof BamlRef && this._st.isHandleBearingDesc(p.type) && this._st.matchesRefType(p.type, val)) {
          w.u8(ARG_HANDLE);
          w.u64(val._live(p.name));
        } else {
          w.u8(ARG_MIXED);
          this._st.encodeMixed(p.type, val, w);
        }
      }
      frame = takeArgs();
    } catch (e) {
      this._st.abortFrame(takeArgs());
      throw e;
    }
    const raw = w.bytes();
    const dec = (r: Reader) => this._st.decodeTypedRef(f.returns, r);
    const throwsT = this._st.throwsByFid.get(fid);
    if (isAsync) {
      return this._st.runAsync(TARGET_EXPORT | TARGET_RETURN_HANDLE, fid, raw, frame, null, fqn, dec, throwsT);
    }
    const r = this._st.runSync(TARGET_EXPORT | TARGET_RETURN_HANDLE, fid, raw, frame, null, fqn, throwsT);
    this._st.decoding++;
    try {
      return dec(r);
    } finally {
      this._st.decoding--;
    }
  }
}

export class BamlWeakRef<T extends BamlRef = BamlRef> {
  private readonly _st: State;
  private readonly _weakId: bigint;
  private readonly _wrap: (hid: bigint) => T;
  private readonly _token: { st: State; weakId: bigint };
  private _released = false;

  constructor(st: State, weakId: bigint, wrap: (hid: bigint) => T) {
    this._st = st;
    this._weakId = weakId;
    this._wrap = wrap;
    this._token = { st, weakId };
    st.weakFinalizer.register(this, this._token, this._token);
  }

  upgrade(): T | null {
    if (this._released) {
      throw new ReleasedHandleError(`BamlWeakRef 0x${this._weakId.toString(16)} was released`);
    }
    const outHandle = Buffer.alloc(8);
    const rc = this._st.lib.handleUpgrade!(this._weakId, outHandle);
    if (rc === EMPTY) return null;
    if (rc !== OK) this._st.raiseRc(rc, this._weakId);
    const hid = readU64(outHandle, 0);
    if (hid === 0n) return null;
    return this._wrap(hid);
  }

  release(): void {
    if (this._released) return;
    this._released = true;
    this._st.weakFinalizer.unregister(this._token);
    if (this._st === state && this._st.broken === null) {
      this._st.lib.handleWeakRelease?.(this._weakId);
    }
  }

  [Symbol.dispose](): void {
    this.release();
  }
}

export class StringRef extends BamlRef {
  constructor(token: unknown, st: State, hid: bigint, typeKey: string) {
    super(token, st, hid, typeKey, HANDLE_KIND_STRING, null, { kind: "string" });
  }

  get length(): number {
    const hid = this._requireLive();
    const out = Buffer.alloc(8);
    const rc = this._st.lib.stringLen!(hid, out);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    return Number(readU64(out, 0));
  }

  override snapshot(): string {
    return super.snapshot() as string;
  }
}

export class BytesRef extends BamlRef {
  constructor(token: unknown, st: State, hid: bigint, typeKey: string) {
    super(token, st, hid, typeKey, HANDLE_KIND_BYTES, null, { kind: "bytes" });
  }

  get length(): number {
    const hid = this._requireLive();
    const out = Buffer.alloc(8);
    const rc = this._st.lib.bytesLen!(hid, out);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    return Number(readU64(out, 0));
  }

  readAt(offset: number, length: number): Uint8Array {
    const hid = this._requireLive();
    if (offset < 0 || length < 0) throw new RangeError(`invalid range offset=${offset}, length=${length}`);
    if (length === 0) return new Uint8Array(0);
    const buf = Buffer.allocUnsafe(length);
    const outRead = Buffer.alloc(8);
    const rc = this._st.lib.bytesReadAt!(hid, BigInt(offset), buf, length, outRead);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    const n = Number(readU64(outRead, 0));
    return new Uint8Array(buf.subarray(0, n));
  }

  writeAt(offset: number, data: Uint8Array): void {
    const hid = this._requireLive();
    if (offset < 0) throw new RangeError(`negative offset ${offset}`);
    const buf = Buffer.from(data.buffer, data.byteOffset, data.byteLength);
    const rc = this._st.lib.bytesWriteAt!(hid, BigInt(offset), buf, buf.length);
    if (rc !== OK) this._st.raiseRc(rc, hid);
  }

  override snapshot(): Uint8Array {
    const hid = this._requireLive();
    const fn = this._st.lib.snapshot!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, out, cap, outLen, outTake), hid);
    const r = new Reader(bytes);
    const tag = r.u8();
    if (tag !== 5) throw new TypeMismatchError(`expected bytes snapshot tag 5, got ${tag}`);
    return r.bytesValue();
  }
}

export class BigIntRef extends BamlRef {
  constructor(token: unknown, st: State, hid: bigint, typeKey: string) {
    super(token, st, hid, typeKey, HANDLE_KIND_BIGINT, null, { kind: "bigint" });
  }

  override snapshot(): bigint {
    return super.snapshot() as bigint;
  }
}

export class ListRef<T = unknown> extends BamlRef {
  readonly _elemT: any;

  constructor(token: unknown, st: State, hid: bigint, typeKey: string, elemT: any) {
    super(token, st, hid, typeKey, HANDLE_KIND_LIST, null, { kind: "list", of: elemT });
    this._elemT = elemT;
  }

  get length(): number {
    const hid = this._requireLive();
    const out = Buffer.alloc(8);
    const rc = this._st.lib.listLen!(hid, out);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    return Number(readU64(out, 0));
  }

  get(index: number): T {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const fn = this._st.lib.listGet!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, BigInt(index), out, cap, outLen, outTake), hid);
    return this._st.decodeAtRef(this._elemT, new Reader(bytes)) as T;
  }

  set(index: number, value: unknown): void {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const elemT = this._elemT ?? { kind: "unknown" };
    const fn = this._st.lib.listSet!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(elemT, value, w),
      (bytes) => {
        const rc = fn(hid, BigInt(index), bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  push(value: unknown): void {
    const hid = this._requireLive();
    const elemT = this._elemT ?? { kind: "unknown" };
    const fn = this._st.lib.listPush!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(elemT, value, w),
      (bytes) => {
        const rc = fn(hid, bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  insert(index: number, value: unknown): void {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const elemT = this._elemT ?? { kind: "unknown" };
    const fn = this._st.lib.listInsert!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(elemT, value, w),
      (bytes) => {
        const rc = fn(hid, BigInt(index), bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  pop(): T | undefined {
    const hid = this._requireLive();
    const fn = this._st.lib.listPop!;
    const out = Buffer.allocUnsafe(OUT_CAP);
    const outLen = Buffer.alloc(8);
    const outTake = Buffer.alloc(8);
    const rc = fn(hid, out, OUT_CAP, outLen, outTake);
    if (rc === EMPTY) return undefined;
    let bytes: Buffer;
    if (rc === OK) {
      bytes = out.subarray(0, Number(readU64(outLen, 0)));
    } else if (rc === TOO_SMALL) {
      const n = Number(readU64(outLen, 0));
      const big = Buffer.allocUnsafe(n);
      const got = Buffer.alloc(8);
      const rc2 = this._st.lib.take(Number(readU64(outTake, 0)), big, n, got);
      if (rc2 !== OK) this._st.raiseRc(rc2, hid);
      bytes = big.subarray(0, Number(readU64(got, 0)));
    } else {
      this._st.raiseRc(rc, hid);
    }
    return this._st.decodeAtRef(this._elemT, new Reader(bytes)) as T;
  }

  remove(index: number): T {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const fn = this._st.lib.listRemove!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, BigInt(index), out, cap, outLen, outTake), hid);
    return this._st.decodeAtRef(this._elemT, new Reader(bytes)) as T;
  }

  slice(start: number, end: number): T[] {
    const hid = this._requireLive();
    const fn = this._st.lib.listSlice!;
    const bytes = this._st.runStaged(
      (out, cap, outLen, outTake) => fn(hid, BigInt(Math.max(0, start)), BigInt(Math.max(0, end)), out, cap, outLen, outTake),
      hid,
    );
    const r = new Reader(bytes);
    const n = r.u32();
    const res: T[] = new Array(n);
    for (let i = 0; i < n; i++) res[i] = this._st.decodeAtRef(this._elemT, r) as T;
    return res;
  }

  clear(): void {
    const hid = this._requireLive();
    const rc = this._st.lib.listClear!(hid);
    if (rc !== OK) this._st.raiseRc(rc, hid);
  }

  [Symbol.iterator](): IterableIterator<T> {
    return this.slice(0, this.length)[Symbol.iterator]();
  }
}

export class MapRef<K = string, V = unknown> extends BamlRef {
  readonly _keyT: any;
  readonly _valT: any;

  constructor(token: unknown, st: State, hid: bigint, typeKey: string, keyT: any, valT: any) {
    super(token, st, hid, typeKey, HANDLE_KIND_MAP, null, { kind: "map", key: keyT, value: valT });
    this._keyT = keyT ?? { kind: "string" };
    this._valT = valT;
  }

  get size(): number {
    const hid = this._requireLive();
    const out = Buffer.alloc(8);
    const rc = this._st.lib.mapLen!(hid, out);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    return Number(readU64(out, 0));
  }

  has(key: K): boolean {
    const hid = this._requireLive();
    const outPresent = Buffer.alloc(1);
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(this._keyT, key, w),
      (bytes) => {
        const rc = this._st.lib.mapHas!(hid, bytes, bytes.length, outPresent);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
    return outPresent[0] !== 0;
  }

  getEntry(key: K): { found: true; value: V } | { found: false } {
    const hid = this._requireLive();
    const outPresent = Buffer.alloc(1);
    const fn = this._st.lib.mapGet!;
    const bytes = withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(this._keyT, key, w),
      (kbytes) =>
        this._st.runStaged(
          (out, cap, outLen, outTake) => fn(hid, kbytes, kbytes.length, outPresent, out, cap, outLen, outTake),
          hid,
        ),
    );
    if (outPresent[0] === 0) return { found: false };
    return { found: true, value: this._st.decodeAtRef(this._valT, new Reader(bytes)) as V };
  }

  get(key: K): V | undefined {
    const e = this.getEntry(key);
    return e.found ? e.value : undefined;
  }

  set(key: K, value: unknown): void {
    const hid = this._requireLive();
    const valT = this._valT ?? { kind: "unknown" };
    const fn = this._st.lib.mapSet!;
    const kw = new Writer(32);
    const vw = new Writer(64);
    beginArgs();
    try {
      this._st.encodeMixed(this._keyT, key, kw);
      this._st.encodeMixed(valT, value, vw);
    } catch (e) {
      this._st.abortFrame(takeArgs());
      throw e;
    }
    const frame = takeArgs();
    const kbytes = Buffer.from(kw.bytes());
    const vbytes = Buffer.from(vw.bytes());
    try {
      const rc = fn(hid, kbytes, kbytes.length, vbytes, vbytes.length);
      if (rc !== OK) this._st.raiseRc(rc, hid);
      this._st.commitTokens(frame);
      this._st.finishFrame(frame);
    } catch (e) {
      this._st.abortFrame(frame);
      throw e;
    }
  }

  delete(key: K): V | undefined {
    const hid = this._requireLive();
    const outPresent = Buffer.alloc(1);
    const fn = this._st.lib.mapDelete!;
    const bytes = withHandleOpFrame(
      this._st,
      (w) => this._st.encodeMixed(this._keyT, key, w),
      (kbytes) =>
        this._st.runStaged(
          (out, cap, outLen, outTake) => fn(hid, kbytes, kbytes.length, outPresent, out, cap, outLen, outTake),
          hid,
        ),
    );
    if (outPresent[0] === 0) return undefined;
    return this._st.decodeAtRef(this._valT, new Reader(bytes)) as V;
  }

  keys(): K[] {
    const hid = this._requireLive();
    const fn = this._st.lib.mapKeys!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, out, cap, outLen, outTake), hid);
    const r = new Reader(bytes);
    const n = r.u32();
    const out: K[] = new Array(n);
    for (let i = 0; i < n; i++) out[i] = decAny(r) as K;
    return out;
  }

  entries(): [K, V][] {
    const hid = this._requireLive();
    const fn = this._st.lib.mapEntries!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, out, cap, outLen, outTake), hid);
    const r = new Reader(bytes);
    const n = r.u32();
    const out: [K, V][] = new Array(n);
    for (let i = 0; i < n; i++) {
      const k = decAny(r) as K;
      const v = this._st.decodeAtRef(this._valT, r) as V;
      out[i] = [k, v];
    }
    return out;
  }

  values(): V[] {
    return this.entries().map(([, v]) => v);
  }

  clear(): void {
    const hid = this._requireLive();
    const rc = this._st.lib.mapClear!(hid);
    if (rc !== OK) this._st.raiseRc(rc, hid);
  }

  [Symbol.iterator](): IterableIterator<[K, V]> {
    return this.entries()[Symbol.iterator]();
  }
}

export class TupleRef<T extends readonly unknown[] = readonly unknown[]> extends BamlRef {
  readonly _itemsT: any[] | undefined;

  constructor(token: unknown, st: State, hid: bigint, typeKey: string, itemsT?: any[]) {
    super(token, st, hid, typeKey, HANDLE_KIND_TUPLE, null, { kind: "tuple", items: itemsT });
    this._itemsT = itemsT;
  }

  get length(): number {
    const hid = this._requireLive();
    const out = Buffer.alloc(8);
    const rc = this._st.lib.tupleLen!(hid, out);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    return Number(readU64(out, 0));
  }

  get<I extends number>(index: I): T[I] {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const fn = this._st.lib.tupleGet!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, BigInt(index), out, cap, outLen, outTake), hid);
    const itemT = this._itemsT !== undefined ? this._itemsT[index] : undefined;
    return this._st.decodeAtRef(itemT, new Reader(bytes)) as T[I];
  }
}

/** Live handle to an in-flight BAML `Future<T, E>` on `bex2_heap`.
 * Intentionally NOT a JS thenable (no `.then()`), so `async` functions
 * returning `Promise<FutureRef<T>>` never auto-unwrap it. Call `.toPromise()`. */
export class FutureRef<T = unknown> extends BamlRef {
  readonly _okT: any;
  readonly _errT: any;

  constructor(token: unknown, st: State, hid: bigint, typeKey: string, okT: any, errT: any) {
    super(token, st, hid, typeKey, HANDLE_KIND_FUTURE, null, { kind: "future", of: okT, throws: errT });
    this._okT = okT;
    this._errT = errT;
  }

  toPromise(timeoutMs = 0): Promise<T> {
    this._requireLive();
    return this._st.awaitFuture(this, timeoutMs) as Promise<T>;
  }

  cancel(): boolean {
    const hid = this._requireLive();
    const out = Buffer.alloc(1);
    const rc = this._st.lib.futureCancel!(hid, out);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    return out[0] !== 0;
  }
}

/** Returns JSON-safe Bridge3 ABI metadata (no raw `bigint`). */
export function abiInfo(): { format: number; capabilities: string[]; handles: boolean; interfaceDigest: string } {
  return (state ?? ensure()).abiInfo();
}

/** Returns live runtime counters from `baml_lib_stats`. */
export function nativeStats(): Record<string, number> {
  return (state ?? ensure()).lib.stats();
}

hooks.refHandleEncode = (v: unknown, w: Writer): boolean => {
  if (v instanceof BamlRef) {
    const hid = v._live(v.constructor.name);
    w.u8(TAG_REF_HANDLE);
    w.u64(hid);
    w.u8(v._kind);
    w.u32(v._typeId ?? 0xffffffff);
    return true;
  }
  if (typeof v === "function") {
    const ref = owners.get(v);
    if (ref !== undefined && closureSpecs.has(v)) {
      w.u8(TAG_REF_HANDLE);
      w.u64(ref.live("this BAML closure"));
      w.u8(HANDLE_KIND_FUNCTION);
      w.u32(0xffffffff);
      return true;
    }
  }
  return false;
};

hooks.refHandleWrap = (id: bigint, kind: number, tid: number, descTy?: any): unknown => {
  return (state ?? ensure()).wrapRefHandle(id, kind, tid, descTy);
};

hooks.refClassName = (v: unknown): string | undefined => {
  if (v instanceof BamlRef) {
    const qn = (v.constructor as typeof BamlRef).$bamlQn;
    if (qn) return fqnOf(qn);
    if (v._typeId !== null && state !== null && v._typeId < state.describe.types.length) {
      return fqnOf(state.describe.types[v._typeId].qualified_name);
    }
    return v.constructor.name;
  }
  return undefined;
};

// @ts-nocheck: runtime code, checked by the generator's tests; this keeps a
// project's stricter tsconfig flags from failing on it.
// Runtime of a BAML SDK generated with `backend = "native"` (Format v7 flat
// handles-only wire protocol): loads the compiled shared library via
// `_baml_ffi.ts`, runs async/sync calls over flat wire slots, manages live
// handle proxies, pumps events, and maps statuses and handle-op error codes
// to TypeScript errors.

import { AsyncResource } from "node:async_hooks";
import * as fs from "node:fs";
import * as net from "node:net";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { isMainThread } from "node:worker_threads";

import { loadLibrary, OpenFailed, type NativeLib } from "./_baml_ffi.js";
import {
  ArgError,
  abortArgs,
  atEntry,
  atField,
  atIndex,
  badArgument,
  beginArgs,
  OMITTED,
  BamlAbortError,
  BamlCancelledError,
  BamlError,
  BamlInvalidArgumentError,
  BamlPanic,
  BamlRefusedError,
  BamlTimeoutError,
  checkJson,
  classNameOf,
  currentFrame,
  describeValue,
  describedType,
  enumByName,
  enumValue,
  FieldNotFoundError,
  fqnOf,
  frameHooks,
  hooks,
  hostType,
  instanceByName,
  markArgs,
  NativeObject,
  NativeUnavailableError,
  own,
  Reader,
  registry,
  ReleasedHandleError,
  resetDerived,
  rollbackArgs,
  setKey,
  SLOT_BIGINT,
  SLOT_BOOL,
  SLOT_BYTES,
  SLOT_ENUM,
  SLOT_FLOAT,
  SLOT_HANDLE,
  SLOT_HOST_FUNCTION,
  SLOT_HOST_VALUE,
  SLOT_INT,
  SLOT_NULL,
  SLOT_OMITTED,
  SLOT_PANIC_RECORD,
  SLOT_REF_HANDLE,
  SLOT_STRING,
  SLOT_TYPE,
  SLOT_UNLISTED_ENUM,
  takeArgs,
  TypeMismatchError,
  unavailable,
  whereText,
  Writer,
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
  FieldNotFoundError,
  NativeObject,
  NativeUnavailableError,
  own,
  ReleasedHandleError,
  TypeMismatchError,
} from "./_baml_rt.js";
export type { BamlProgramInfo, NativeLib } from "./_baml_ffi.js";

/** What `_baml_codecs.ts` (generated) hands the runtime when it loads. */
export interface Codecs {
  FUNCS: readonly string[];
  FUNC_ARITY: readonly number[];
  WHY: Readonly<Record<string, string>>;
  GENERIC?: Readonly<Record<string, string>>;
  SHAPES: string;
  OK: boolean[];
  REF_CLASSES?: Record<string, () => any>;
  bindClasses(st: State, byName: Map<string, any>): void;
}

let codecs: Codecs | null = null;

export function registerCodecs(c: Codecs): void {
  codecs = c;
}

// ---------------------------------------------------------------------------
// Names the generated tree imports
// ---------------------------------------------------------------------------

export type BamlTypeToken = unknown;

export interface BamlTypeMetadata {
  alias?: string;
  description?: string;
  docstring?: string;
  other?: Record<string, string>;
}

export class BamlTypeMetadataRow {
  constructor(
    readonly ty: BamlType,
    readonly alias: string | null,
    readonly description: string | null,
    readonly docstring: string | null,
    readonly other: Record<string, string> = {},
  ) {}
}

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
  } else if ("interface" in t) {
    if (
      t.interface === null ||
      typeof t.interface !== "object" ||
      (typeof t.interface.__baml_interface_fqn__ !== "string" &&
        typeof t.interface.$bamlInterfaceQn !== "string")
    ) {
      unsupportedToken(token);
    }
    if (t.args !== undefined && !Array.isArray(t.args)) unsupportedToken(token);
    (t.args ?? []).forEach(checkToken);
    if (t.associated_types !== undefined) {
      if (Array.isArray(t.associated_types)) {
        for (const entry of t.associated_types) {
          if (!Array.isArray(entry) || entry.length !== 2 || typeof entry[0] !== "string") {
            unsupportedToken(token);
          }
          checkToken(entry[1]);
        }
      } else if (t.associated_types !== null && typeof t.associated_types === "object") {
        for (const v of Object.values(t.associated_types)) {
          if (v !== undefined) checkToken(v);
        }
      } else {
        unsupportedToken(token);
      }
    }
  } else if (typeof t.__baml_interface_fqn__ === "string" || typeof t.$bamlInterfaceQn === "string") {
    return;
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
}

export class BamlType {
  readonly #token: unknown;

  private constructor(token: unknown) {
    this.#token = token;
  }

  /** @internal */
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

export function defineFunction(
  fqn: string,
  mode?: unknown,
  required?: readonly string[],
  optional?: readonly string[],
  generics?: GenericParams,
): any {
  if ((generics?.typeParams?.length ?? 0) > 0 || (generics?.classTypeParams?.length ?? 0) > 0) {
    const g = new GenericFn(fqn, mode, required ?? [], optional ?? [], generics!.typeParams ?? [], generics!.classTypeParams ?? [], false);
    return g.bind(undefined);
  }
  if (!fqn.startsWith("user.")) {
    return new DescribedFn(fqn, mode, required ?? [], optional ?? [], false).bind(undefined);
  }
  if (mode === "async") {
    return async () => Promise.reject(unavailableError(fqn));
  }
  return () => {
    throw unavailableError(fqn);
  };
}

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
  const fallback = defineFunction(fqn, mode);
  return {
    bind: () => fallback,
  };
}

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
        const [st, fid, bytes, frame, ctl, retType, throwsType] = this.prepare(self, args);
        return await st.runAsync(TARGET_EXPORT, fid, bytes, frame, ctl, this.fqn, retType, throwsType);
      };
    }
    return (...args: unknown[]) => {
      const [st, fid, bytes, frame, ctl, retType, throwsType] = this.prepare(self, args);
      const r = st.runSync(TARGET_EXPORT, fid, bytes, frame, ctl, this.fqn, throwsType);
      st.decoding++;
      try {
        return st.decodeSlot(r, retType);
      } finally {
        st.decoding--;
      }
    };
  }

  private prepare(
    self: unknown,
    args: unknown[],
  ): [State, number, Uint8Array, ArgFrame, Controls | null, any, any] {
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
    const [bytes, frame] = encodeKwargs(st, this.fqn, entry.params ?? [], kwargs);
    return [st, entry.id, bytes, frame, ctl, entry.returns, entry.throws ?? null];
  }
}

function describedEntry(st: State, fqn: string): any {
  const g = gen(st);
  const key = `described:${fqn}`;
  if (g.entries.has(key)) return g.entries.get(key);
  const bareFqn = fqn.startsWith("user.") ? fqn.slice(5) : fqn;
  const dot = fqn.lastIndexOf(".");
  const clsQn = fqn.slice(0, dot);
  const bareClsQn = clsQn.startsWith("user.") ? clsQn.slice(5) : clsQn;
  const meth = fqn.slice(dot + 1);
  let e: any;
  for (const f of st.describe.functions) {
    if (f.qualified_name === fqn || f.name === fqn || f.qualified_name === bareFqn || f.name === bareFqn) {
      e = f;
      break;
    }
    const mo = f.method_of;
    if (mo !== null && mo !== undefined && f.interface === undefined && f.virtual_interface === undefined) {
      const ownerQn = st.describe.types[mo]?.qualified_name;
      if ((ownerQn === clsQn || ownerQn === bareClsQn) && String(f.name).split(".").pop() === meth) {
        e = f;
        break;
      }
    }
  }
  g.entries.set(key, e);
  return e;
}

function encodeKwargs(
  st: State,
  fqn: string,
  params: any[],
  kwargs: Map<string, unknown>,
): [Uint8Array, ArgFrame] {
  const values = params.map((p) => (kwargs.has(p.name) ? kwargs.get(p.name) : undefined));
  const w = new Writer(64);
  beginArgs();
  try {
    st.encodeCallArgs(fqn, params, values, w);
  } catch (e) {
    abortArgs();
    throw e;
  }
  return [Buffer.from(w.bytes()), takeArgs()];
}

export interface GenericParams {
  typeParams?: readonly string[];
  classTypeParams?: readonly string[];
}

// ---------------------------------------------------------------------------
// Generic functions (`baml_lib_instantiate`)
// ---------------------------------------------------------------------------

const NOT_INSTANTIABLE = 9;
const TARGET_OPTIONS = 0x100;

type GenState = {
  derived: Map<string, [number | bigint, any]>;
  entries: Map<string, any>;
  hostNames: Map<unknown, string> | null;
  byQn: Map<string, any>;
};
const genStates: WeakMap<State, GenState> = new WeakMap();

function gen(st: State): GenState {
  let g = genStates.get(st);
  if (g === undefined) {
    g = { derived: new Map(), entries: new Map(), hostNames: null, byQn: new Map() };
    for (const t of st.describe.types) g.byQn.set(t.qualified_name, t);
    genStates.set(st, g);
  }
  return g;
}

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

const PRIMITIVE_TOKENS = new Set(["int", "float", "string", "bool", "null", "bytes", "uint8array", "bigint", "unknown", "never"]);

function descOfToken(st: State, token: any): any {
  if (token instanceof BamlType) return descOfToken(st, token._token);
  if (token === String) return { kind: "string" };
  if (token === Boolean) return { kind: "bool" };
  if (token === BigInt) return { kind: "bigint" };
  if (token === Uint8Array) return { kind: "bytes" };
  if (typeof token === "string") {
    if (token === "uint8array") return { kind: "bytes" };
    if (token === "json") return { kind: "alias", qualified_name: "baml.json.json" };
    if (PRIMITIVE_TOKENS.has(token)) return { kind: token };
    return unsupportedToken(token);
  }
  if (typeof token === "function") return namedDesc(st, token, []);
  if (token !== null && typeof token === "object") {
    if ("alias" in token && typeof token.alias === "string") {
      return { kind: "alias", qualified_name: token.alias };
    }
    if ("fn" in token && token.fn !== null && typeof token.fn === "object") {
      const params = Array.isArray(token.fn.params)
        ? token.fn.params.map((p: any) => descOfToken(st, p))
        : [];
      return {
        kind: "function",
        params,
        returns: descOfToken(st, token.fn.returns ?? "null"),
        throws: descOfToken(st, token.fn.throws ?? "never"),
      };
    }
    if ("class" in token) {
      const args = token.args === undefined ? [] : token.args;
      if (!Array.isArray(args)) return unsupportedToken(token);
      return namedDesc(st, token.class, args);
    }
    if ("interface" in token) {
      const args = token.args === undefined ? [] : token.args;
      if (!Array.isArray(args)) return unsupportedToken(token);
      return interfaceDesc(st, token.interface, args, token.associated_types);
    }
    if (typeof token.__baml_interface_fqn__ === "string" || typeof token.$bamlInterfaceQn === "string") {
      return interfaceDesc(st, token, []);
    }
    if ("list" in token) return { kind: "list", of: descOfToken(st, token.list) };
    if ("map" in token) {
      if (!Array.isArray(token.map) || token.map.length !== 2) return unsupportedToken(token);
      return { kind: "map", key: descOfToken(st, token.map[0]), value: descOfToken(st, token.map[1]) };
    }
    if ("optional" in token) return normalizeDescType({ kind: "optional", of: descOfToken(st, token.optional) });
    if ("union" in token) {
      if (!Array.isArray(token.union)) return unsupportedToken(token);
      return normalizeDescType({ kind: "union", members: token.union.map((m: any) => descOfToken(st, m)) });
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
  const qn =
    hostNames(st).get(host) ??
    (typeof host === "function" && typeof (host as any).$bamlQn === "string" && (host as any).$bamlQn.length > 0
      ? (host as any).$bamlQn
      : undefined);
  if (qn === undefined) return unsupportedToken(host);
  const t = gen(st).byQn.get(qn);
  const node: any = { kind: t?.kind === "enum" ? "enum" : "class", qualified_name: qn };
  if (t !== undefined) node.id = t.id;
  if (args.length > 0) node.args = args.map((a) => descOfToken(st, a));
  return node;
}

function interfaceDesc(
  st: State,
  iface: any,
  args: readonly unknown[],
  associatedTypes?: unknown,
): any {
  const rawQn =
    typeof iface?.$bamlInterfaceQn === "string" && iface.$bamlInterfaceQn.length > 0
      ? iface.$bamlInterfaceQn
      : typeof iface?.__baml_interface_fqn__ === "string"
        ? iface.__baml_interface_fqn__.startsWith("user.")
          ? iface.__baml_interface_fqn__.slice(5)
          : iface.__baml_interface_fqn__
        : undefined;
  if (rawQn === undefined) return unsupportedToken(iface);
  const t = gen(st).byQn.get(rawQn);
  const node: any = { kind: "interface", qualified_name: rawQn };
  if (t !== undefined) node.id = t.id;
  if (args.length > 0) node.args = args.map((a) => descOfToken(st, a));
  if (associatedTypes !== undefined) {
    let pairs: [string, any][];
    if (Array.isArray(associatedTypes)) {
      pairs = associatedTypes.map((entry: any) => {
        if (!Array.isArray(entry) || entry.length !== 2 || typeof entry[0] !== "string") {
          return unsupportedToken(associatedTypes);
        }
        return [entry[0], descOfToken(st, entry[1])] as [string, any];
      });
    } else if (associatedTypes !== null && typeof associatedTypes === "object") {
      pairs = Object.keys(associatedTypes)
        .filter((k) => (associatedTypes as Record<string, unknown>)[k] !== undefined)
        .map((k) => [k, descOfToken(st, (associatedTypes as Record<string, unknown>)[k])] as [string, any]);
    } else {
      return unsupportedToken(associatedTypes);
    }
    pairs.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    if (pairs.length > 0) node.associated_types = pairs;
  }
  return node;
}

function tokenOfDesc(st: State, t: any): any {
  switch (t?.kind) {
    case "int":
    case "float":
    case "string":
    case "bool":
    case "null":
    case "bytes":
    case "unknown":
    case "never":
      return t.kind;
    case "bigint":
      return BigInt;
    case "alias":
      return typeof t.qualified_name === "string" ? { alias: t.qualified_name } : undefined;
    case "function": {
      const sig = t.signature ?? t;
      const params = Array.isArray(sig.params) ? sig.params.map((p: any) => tokenOfDesc(st, p)) : [];
      if (params.some((p: any) => p === undefined)) return undefined;
      const returns = sig.returns === undefined ? "null" : tokenOfDesc(st, sig.returns);
      const throws = sig.throws === undefined ? "never" : tokenOfDesc(st, sig.throws);
      if (returns === undefined || throws === undefined) return undefined;
      return { fn: { params, returns, throws } };
    }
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
    case "interface": {
      const qn =
        t.id !== undefined
          ? (st.describe.types[t.id]?.qualified_name ?? t.qualified_name)
          : t.qualified_name;
      if (typeof qn !== "string" || qn.length === 0) return undefined;
      const rawHost = hostType(qn);
      const host =
        rawHost !== undefined &&
        rawHost !== null &&
        typeof rawHost === "object" &&
        (typeof rawHost.$bamlInterfaceQn === "string" || typeof rawHost.__baml_interface_fqn__ === "string")
          ? rawHost
          : undefined;
      const iface = host ?? Object.freeze({ $bamlInterfaceQn: qn });
      const args = t.args && t.args.length > 0 ? t.args.map((a: any) => tokenOfDesc(st, a)) : [];
      if (args.some((a: any) => a === undefined)) return undefined;
      const rawAssoc = assocTypePairs(t);
      const assoc: [string, any][] = [];
      for (const [k, v] of rawAssoc) {
        const vt = tokenOfDesc(st, v);
        if (vt === undefined) return undefined;
        assoc.push([k, vt]);
      }
      if (args.length === 0 && assoc.length === 0) {
        return host ?? BamlType.from(iface);
      }
      if (assoc.length === 0 && host !== undefined && typeof host.of === "function") {
        try {
          return host.of(...args);
        } catch {
          // Arity mismatch between runtime describe and generated wrapper; fall back to plain token.
        }
      }
      const tok: Record<string, any> = { interface: iface };
      if (args.length > 0) tok.args = args;
      if (assoc.length > 0) tok.associated_types = assoc;
      return assoc.length > 0 || host === undefined ? BamlType.from(tok) : tok;
    }
  }
  return undefined;
}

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

function classOfValue(st: State, v: object): [any, string] | undefined {
  const names = hostNames(st);
  for (let p = Object.getPrototypeOf(v); p !== null && p !== Object.prototype; p = Object.getPrototypeOf(p)) {
    const ctor = Object.getOwnPropertyDescriptor(p, "constructor")?.value;
    const qn = names.get(ctor);
    if (qn !== undefined) return [ctor, qn];
  }
  return undefined;
}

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
  if (v instanceof BamlRef) return v._descTy ?? null;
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
    if (v instanceof HostValue || owners.has(v)) return null;
    throw new NoBamlType(Object.getPrototypeOf(v)?.constructor?.name || "Object");
  }
  const [ctor, qn] = found;
  const entry = gen(st).byQn.get(qn);
  const node: any = { kind: entry?.kind === "enum" ? "enum" : "class", qualified_name: qn };
  const n = entry?.type_params ?? 0;
  if (n > 0) {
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

class NoBamlType extends TypeError {}

function isParam(t: any): boolean {
  return t?.kind === "erased" && t.type_param !== undefined;
}

function infer(st: State, tmpl: any, v: any, obs: [any, boolean][][], invariant: boolean): void {
  const k = tmpl?.kind;
  if (isParam(tmpl)) {
    const t = descOfValue(st, v);
    if (tmpl.type_param < obs.length && t !== null) obs[tmpl.type_param].push([t, invariant]);
    return;
  }
  if (k === "optional") {
    if (v === null || v === undefined) {
      const inner = tmpl.of;
      for (const m of inner.kind === "union" ? inner.members : [inner]) {
        if (isParam(m) && m.type_param < obs.length) obs[m.type_param].push([{ kind: "never" }, false]);
      }
      return;
    }
    return infer(st, tmpl.of, v, obs, invariant);
  }
  if (v === null || v === undefined) return;
  if (k === "list" && v instanceof ListRef) {
    if (v._elemT !== undefined) record(tmpl.of, v._elemT, obs, true);
  } else if (k === "list" && Array.isArray(v)) {
    const el = descOfValue(st, v);
    if (el !== null && isParam(tmpl.of)) record(tmpl.of, el.of, obs, true);
    else for (const x of v) infer(st, tmpl.of, x, obs, true);
  } else if (k === "map" && v instanceof MapRef) {
    if (v._keyT !== undefined) record(tmpl.key, v._keyT, obs, true);
    if (v._valT !== undefined) record(tmpl.value, v._valT, obs, true);
  } else if (k === "map" && typeof v === "object" && !Array.isArray(v)) {
    const el = descOfValue(st, v);
    if (el !== null && el.kind === "map" && isParam(tmpl.value)) record(tmpl.value, el.value, obs, true);
    else for (const key of Object.keys(v)) infer(st, tmpl.value, v[key], obs, true);
  } else if (k === "tuple" && v instanceof TupleRef && v._itemsT !== undefined) {
    tmpl.items.forEach((t: any, i: number) => {
      if (i < v._itemsT!.length) record(t, v._itemsT![i], obs, invariant);
    });
  } else if (k === "tuple" && Array.isArray(v)) {
    tmpl.items.forEach((t: any, i: number) => {
      if (i < v.length) infer(st, t, v[i], obs, invariant);
    });
  } else if (k === "union") {
    const params = tmpl.members.filter(isParam);
    if (params.length === 1) {
      const got = descOfValue(st, v);
      const concrete = new Set(tmpl.members.filter((m: any) => !isParam(m)).map(tkey));
      if (got !== null && !concrete.has(tkey(got))) infer(st, params[0], v, obs, invariant);
      else if (got !== null && params[0].type_param < obs.length) obs[params[0].type_param].push([{ kind: "never" }, false]);
    }
  } else if (k === "class" && tmpl.args?.length) {
    const got = descOfValue(st, v);
    if (got?.args) tmpl.args.forEach((t: any, i: number) => i < got.args.length && record(t, got.args[i], obs, true));
  } else if (k === "interface" && tmpl.args?.length) {
    const ifaceQn = tmpl.id !== undefined ? st.describe.types[tmpl.id]?.qualified_name : tmpl.qualified_name;
    const resolved = ifaceQn !== undefined ? st.resolveIfaceArgs(v, ifaceQn) : undefined;
    if (resolved !== undefined) {
      tmpl.args.forEach((t: any, i: number) => i < resolved.length && record(t, resolved[i], obs, true));
    }
  }
}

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

function assocTypePairs(t: any): [string, any][] {
  const raw = t?.associated_types;
  if (Array.isArray(raw)) {
    return raw
      .map((a: any): [string, any] | null => {
        if (Array.isArray(a) && a.length >= 2) return [String(a[0]), a[1]];
        if (a && typeof a === "object" && a.name !== undefined) {
          return [String(a.name), a.type ?? a.ty];
        }
        return null;
      })
      .filter((x: [string, any] | null): x is [string, any] => x !== null && x[1] !== undefined)
      .sort((a: [string, any], b: [string, any]) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  }
  if (raw && typeof raw === "object") {
    return Object.keys(raw)
      .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
      .filter((k) => raw[k] !== undefined)
      .map((k): [string, any] => [k, raw[k]]);
  }
  return [];
}

function subst(t: any, args: readonly any[]): any {
  if (Array.isArray(t)) return t.map((x) => subst(x, args));
  if (t === null || typeof t !== "object") return t;
  if (isParam(t) && t.type_param < args.length) return normalizeDescType(args[t.type_param]);
  const out: any = {};
  for (const k of Object.keys(t)) out[k] = subst(t[k], args);
  return normalizeDescType(out);
}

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

function genericEntry(st: State, dname: string): any {
  const g = gen(st);
  let e = g.entries.get(dname);
  if (e !== undefined) return e;
  const dot = dname.lastIndexOf(".");
  const clsQn = dname.slice(0, dot);
  const meth = dname.slice(dot + 1);
  for (const f of st.describe.functions) {
    if (f.name === dname || f.qualified_name === dname) {
      e = f;
      break;
    }
    const mo = f.method_of;
    if (mo !== null && mo !== undefined && f.interface === undefined && f.virtual_interface === undefined) {
      if (st.describe.types[mo]?.qualified_name === clsQn && String(f.name).split(".").pop() === meth) {
        e = f;
        break;
      }
    }
  }
  if (e === undefined) {
    throw new NativeUnavailableError(`\`${dname}\` is not available on the native back end: the library does not export it`);
  }
  g.entries.set(dname, e);
  return e;
}

function receiverTypes(self: unknown): Record<string, unknown> | undefined {
  if (self !== null && typeof self === "object") {
    const t = (self as { $types?: unknown }).$types;
    if (t !== null && typeof t === "object") return t as Record<string, unknown>;
  }
  return undefined;
}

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

interface DynIfaceSpec {
  readonly ifaceTypeParams: readonly string[];
  readonly defArgTemplates?: readonly any[];
  readonly specializedTokens?: readonly unknown[];
}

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
    readonly ifaceSpec?: DynIfaceSpec,
  ) {
    this.name = fqn.split(".").pop()!;
    if (mode !== "sync" && mode !== "async") throw new Error(`mode must be 'sync' or 'async', got ${JSON.stringify(mode)}`);
  }

  bind(self: unknown): (...args: unknown[]) => unknown {
    if (this.mode === "async") {
      return async (...args: unknown[]) => {
        const [st, derived, bytes, frame, ctl, retType, throwsType] = this.prepare(self, args);
        return await st.runAsync(TARGET_EXPORT, derived, bytes, frame, ctl, this.fqn, retType, throwsType);
      };
    }
    return (...args: unknown[]) => {
      const [st, derived, bytes, frame, ctl, retType, throwsType] = this.prepare(self, args);
      const r = st.runSync(TARGET_EXPORT, derived, bytes, frame, ctl, this.fqn, throwsType);
      st.decoding++;
      try {
        return st.decodeSlot(r, retType);
      } finally {
        st.decoding--;
      }
    };
  }

  private typeArgs(st: State, entry: any, self: unknown, kwargs: Map<string, unknown>, typesOpt: unknown): any[] {
    const names: string[] = entry.type_param_names ?? [...this.classTypeParams, ...this.typeParams];
    const ncls = Math.max(0, names.length - this.typeParams.length);
    const bound: any[] = new Array(names.length).fill(null);
    const isDyn = this.fqn.startsWith("<dyn ");
    const selfRef = unwrapRef(self);
    if (isDyn) {
      const ifaceSpec = this.ifaceSpec;
      const ifaceTypeParams = ifaceSpec?.ifaceTypeParams ?? this.classTypeParams;
      const defArgTemplates = ifaceSpec?.defArgTemplates;
      const paramBindings = new Map<number, any>();
      if (ifaceSpec?.specializedTokens !== undefined) {
        for (let i = 0; i < ifaceSpec.specializedTokens.length; i++) {
          paramBindings.set(i, normalizeDescType(descOfToken(st, ifaceSpec.specializedTokens[i])));
        }
        const given = resolveTypesOption(typesOpt, this.typeParams);
        for (const [n, token] of given) {
          const ownIdx = this.typeParams.indexOf(n);
          if (ownIdx >= 0) bound[ncls + ownIdx] = normalizeDescType(descOfToken(st, token));
        }
      } else {
        const nameable: string[] = [...ifaceTypeParams];
        for (const p of this.typeParams) {
          if (!nameable.includes(p)) nameable.push(p);
        }
        const given = resolveTypesOption(typesOpt, nameable);
        for (const [n, token] of given) {
          const desc = normalizeDescType(descOfToken(st, token));
          const ifaceIdx = ifaceTypeParams.indexOf(n);
          if (ifaceIdx >= 0) paramBindings.set(ifaceIdx, desc);
          const ownIdx = this.typeParams.indexOf(n);
          if (ownIdx >= 0) bound[ncls + ownIdx] = desc;
        }
      }
      if (ncls > 0) {
        for (let i = 0; i < ncls; i++) {
          const tmpl = defArgTemplates !== undefined ? defArgTemplates[i] : { kind: "erased", type_param: i };
          if (tmpl !== undefined) {
            const resolved = st.resolveDescTemplate(tmpl, paramBindings);
            if (resolved !== undefined) bound[i] = resolved;
          }
        }
        if (this.instance && bound.slice(0, ncls).some((x) => x === null)) {
          const defIfaceQn: string | undefined =
            entry.virtual_interface?.id !== undefined
              ? st.describe.types[entry.virtual_interface.id]?.qualified_name
              : this.fqn.indexOf(">") > 5
                ? this.fqn.slice(5, this.fqn.indexOf(">"))
                : undefined;
          const resolvedIfaceArgs = defIfaceQn !== undefined ? st.resolveIfaceArgs(selfRef ?? self, defIfaceQn) : undefined;
          if (resolvedIfaceArgs !== undefined) {
            for (let i = 0; i < Math.min(ncls, resolvedIfaceArgs.length); i++) {
              if (bound[i] === null) bound[i] = resolvedIfaceArgs[i];
            }
          }
        }
      }
    } else {
      const recvDescArgs: any[] | undefined =
        this.instance && this.classTypeParams.length > 0 && selfRef !== undefined && Array.isArray(selfRef._descTy?.args)
          ? selfRef._descTy.args
          : undefined;
      const recv = this.instance && this.classTypeParams.length > 0 ? receiverTypes(selfRef ?? self) : undefined;
      if (recvDescArgs !== undefined) {
        for (let i = 0; i < Math.min(ncls, recvDescArgs.length); i++) {
          bound[i] = recvDescArgs[i];
        }
      } else if (recv !== undefined) {
        for (let i = 0; i < ncls; i++) {
          const token = recv[this.classTypeParams[i] ?? names[i]];
          if (token !== undefined) bound[i] = descOfToken(st, token);
        }
      }
      const nameable = this.instance ? this.typeParams : [...this.classTypeParams, ...this.typeParams];
      const given = resolveTypesOption(typesOpt, nameable);
      if (
        given.length > 0 &&
        this.instance &&
        this.classTypeParams.length > 0 &&
        recvDescArgs === undefined &&
        recv === undefined
      ) {
        throw new TypeError(
          "$types on a generic method requires a generic receiver carrying its class type args (a `$types` field on the instance)",
        );
      }
      for (const [n, token] of given) {
        const ownIdx = this.typeParams.indexOf(n);
        bound[ownIdx >= 0 ? ncls + ownIdx : names.indexOf(n)] = descOfToken(st, token);
      }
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
    for (let i = 0; i < names.length; i++) if (bound[i] === null) bound[i] = resolveObs(obs[i], conflict);
    for (let i = 0; i < ncls; i++) {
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

  private prepare(
    self: unknown,
    args: unknown[],
  ): [State, number | bigint, Uint8Array, ArgFrame, Controls | null, any, any] {
    const limit = this.required.length;
    if (args.length > limit + 1) {
      throw new TypeError(
        `got ${args.length} positional arguments but only ${limit} positional parameter names (${JSON.stringify(this.required)})`,
      );
    }
    const opts = args.length > limit ? args[limit] : undefined;
    const ctl = controls(opts, this.optional, this.fqn);
    const typesOpt = opts === undefined ? undefined : own(opts, "$types");
    const dname = this.fqn.startsWith("<dyn ") ? this.fqn : codecs?.GENERIC?.[this.fqn];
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
    const [bytes, frame] = encodeKwargs(st, this.fqn, desc.params ?? [], kwargs);
    return [st, derived, bytes, frame, ctl, desc.returns, desc.throws ?? entry.throws ?? null];
  }
}

class Placeholder {
  constructor(..._args: unknown[]) {
    unavailable(new.target.name);
  }
}

function mediaMimeFor(source: string, fallback: string): string {
  let p = source;
  if (source.includes("://")) {
    const q = p.indexOf("?");
    if (q >= 0) p = p.slice(0, q);
    const f = p.indexOf("#");
    if (f >= 0) p = p.slice(0, f);
  }
  const dot = p.lastIndexOf(".");
  const ext = dot >= 0 ? p.slice(dot + 1) : "";
  if (ext.includes("/") || ext.includes("\\")) return fallback;
  const audio = fallback.startsWith("audio/");
  switch (ext.toLowerCase()) {
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "png":
      return "image/png";
    case "webp":
      return "image/webp";
    case "gif":
      return "image/gif";
    case "svg":
      return "image/svg+xml";
    case "wav":
      return "audio/wav";
    case "mp3":
      return "audio/mpeg";
    case "flac":
      return "audio/flac";
    case "ogg":
      return "audio/ogg";
    case "webm":
      return audio ? "audio/webm" : "video/webm";
    case "mov":
      return "video/quicktime";
    case "mp4":
      return audio ? "audio/mp4" : "video/mp4";
    case "avi":
      return "video/x-msvideo";
    case "mkv":
      return audio ? "audio/x-matroska" : "video/x-matroska";
    case "pdf":
      return "application/pdf";
    default:
      return fallback;
  }
}

function mediaFileName(filePath: string): string | null {
  let trimmed = filePath;
  while (trimmed.length > 1 && (trimmed.endsWith("/") || trimmed.endsWith("\\"))) {
    trimmed = trimmed.slice(0, -1);
  }
  const base = path.basename(trimmed);
  if (base === "" || base === "/" || base === "..") return null;
  return base;
}

class BamlMedia {
  static _defaultMime = "application/octet-stream";
  static _defaultUrlMime: string | null = null;
  _url: string | null;
  _bytes: Uint8Array | null;
  _base64: string | null;
  _mime_type: string | null;
  _name: string | null;

  constructor() {
    throw new TypeError(
      `${new.target.name} cannot be constructed directly; use fromUrl, fromBase64, fromBytes, or fromFile`,
    );
  }

  static _make<T extends BamlMedia>(
    this: (new () => T) & typeof BamlMedia,
    fields: {
      url?: string | null;
      bytes?: Uint8Array | null;
      base64?: string | null;
      mimeType?: string | null;
      name?: string | null;
    },
  ): T {
    const obj = Object.create(this.prototype) as T;
    obj._url = fields.url ?? null;
    obj._bytes = fields.bytes ?? null;
    obj._base64 = fields.base64 ?? null;
    obj._mime_type = fields.mimeType ?? null;
    obj._name = fields.name ?? null;
    return obj;
  }

  static fromUrl<T extends BamlMedia>(
    this: (new () => T) & typeof BamlMedia,
    url: string,
    mimeType?: string | null,
  ): T {
    return this._make({
      url,
      mimeType: mimeType !== undefined ? mimeType : this._defaultUrlMime,
    });
  }

  static fromBase64<T extends BamlMedia>(
    this: (new () => T) & typeof BamlMedia,
    base64: string,
    mimeType?: string | null,
  ): T {
    return this._make({ base64, mimeType: mimeType ?? null });
  }

  static fromBytes<T extends BamlMedia>(
    this: (new () => T) & typeof BamlMedia,
    bytes: Uint8Array,
    mimeType?: string | null,
  ): T {
    return this._make({ bytes: new Uint8Array(bytes), mimeType: mimeType ?? null });
  }

  static fromFile<T extends BamlMedia>(
    this: (new () => T) & typeof BamlMedia,
    filePath: string,
    mimeType?: string | null,
  ): T {
    const raw = fs.readFileSync(filePath);
    const base = mediaFileName(filePath);
    const inferred =
      mimeType !== undefined && mimeType !== null
        ? mimeType
        : mediaMimeFor(base ?? "", this._defaultMime);
    return this._make({
      bytes: new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength),
      mimeType: inferred,
      name: base,
    });
  }

  static fromFileContent<T extends BamlMedia>(
    this: (new () => T) & typeof BamlMedia,
    filePath: string,
    base64: string,
    mimeType?: string | null,
  ): T {
    const base = mediaFileName(filePath);
    const inferred =
      mimeType !== undefined && mimeType !== null
        ? mimeType
        : mediaMimeFor(base ?? "", this._defaultMime);
    return this._make({ base64, mimeType: inferred, name: base });
  }

  url(): string | null {
    return this._url;
  }

  mimeType(): string | null {
    return this._mime_type;
  }

  name(): string | null {
    return this._name;
  }

  effectiveMimeType(): string {
    if (this._mime_type !== null) return this._mime_type;
    const ctor = this.constructor as typeof BamlMedia;
    return mediaMimeFor(this._url ?? this._name ?? "", ctor._defaultMime);
  }

  bytes(): Uint8Array {
    if (this._bytes !== null) return new Uint8Array(this._bytes);
    if (this._base64 !== null) return new Uint8Array(Buffer.from(this._base64, "base64"));
    throw new Error("media holds no local bytes or base64 content");
  }

  base64(): string {
    if (this._base64 !== null) return this._base64;
    if (this._bytes !== null) return Buffer.from(this._bytes).toString("base64");
    throw new Error("media holds no local bytes or base64 content");
  }

  isUrl(): boolean {
    return this._url !== null;
  }

  isBase64(): boolean {
    return this._url === null && (this._base64 !== null || this._bytes !== null);
  }

  asUrl(): string | null {
    return this._url;
  }

  asBase64(): [string, string | null] | null {
    if (this._url !== null) return null;
    if (this._base64 !== null) return [this._base64, this._mime_type];
    if (this._bytes !== null) return [Buffer.from(this._bytes).toString("base64"), this._mime_type];
    return null;
  }
}

const HANDLE = Symbol("baml.handle");

export class BamlReference {
  constructor(...args: unknown[]) {
    if (args[0] !== HANDLE) unavailable(`constructing ${new.target.name} (only BAML returns one)`);
  }
}

// Classes, not values: the generated tree uses these names as types too.
export class BamlImage extends BamlMedia {
  static override _defaultMime = "image/png";
}
export class BamlAudio extends BamlMedia {
  static override _defaultMime = "audio/mpeg";
}
export class BamlPdf extends BamlMedia {
  static override _defaultMime = "application/pdf";
  static override _defaultUrlMime: string | null = "application/pdf";
}
export class BamlVideo extends BamlMedia {
  static override _defaultMime = "video/mp4";
}

const MEDIA_BY_QN: Record<string, typeof BamlMedia> = {
  "baml.media.Image": BamlImage,
  "baml.media.Audio": BamlAudio,
  "baml.media.Pdf": BamlPdf,
  "baml.media.Video": BamlVideo,
};

function mediaQnOf(val: BamlMedia): string | undefined {
  if (val instanceof BamlImage) return "baml.media.Image";
  if (val instanceof BamlAudio) return "baml.media.Audio";
  if (val instanceof BamlPdf) return "baml.media.Pdf";
  if (val instanceof BamlVideo) return "baml.media.Video";
  return undefined;
}
export class BamlPrompt extends Placeholder {}
export class BamlStream<_N = unknown, _Y = unknown, _F = unknown> extends Placeholder {}
export class BamlFunctionSpec<_O = unknown> extends Placeholder {}
export class BamlTypeMap extends Placeholder {}
export const reflectType = Object.freeze({
  of(token: BamlType | BamlTypeToken): BamlType {
    return BamlType.from(token);
  },
});
export class TraceUsageError extends Error {}
export const registerCapture = (..._args: unknown[]): void => undefined;
export const captureFor = (..._args: unknown[]): undefined => undefined;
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
// Wire protocol constants (Format v7)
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
const UNKNOWN_HANDLE = 5;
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
const REPLY_PANIC = 3;
const SYNC_CALLBACK =
  "host callables are only supported on the async call path; use the async API instead of synchronously invoking a function that takes a callback";
const SYNC_RETAINED_CALLBACK =
  "host callables are only supported on the async call path; use the async API instead of synchronously invoking a returned closure that retains a host callback";
const FORMAT = 7;
const OUT_CAP = 4096;
const TARGET_EXPORT = 0;
const TARGET_CALLABLE = 1;
const HANDLE_KIND_FUNCTION = 0;
const HANDLE_KIND_FUTURE = 1;
const HANDLE_KIND_OBJECT = 2;
const HANDLE_KIND_INSTANCE = 3;
const HANDLE_KIND_LIST = 4;
const HANDLE_KIND_MAP = 5;
const HANDLE_KIND_TUPLE = 6;
const ERR_TYPE_MISMATCH = -5;
const ERR_INDEX_OUT_OF_BOUNDS = -6;
const ERR_KEY_NOT_FOUND = -7;
const ERR_INVALID_OPERATION = -9;
const ERR_FIELD_NOT_FOUND = -10;
const STALE =
  "the library was built from another version of the program (regenerate the SDK or repack the library): ";
const CANCELLED_CLASS = "baml.panics.Cancelled";

type Pending = {
  resolve: (r: [number, Buffer]) => void;
  reject: (e: unknown) => void;
};

type Running = {
  waiter: Pending | null;
  retType: any;
  throwsType: any;
  resource: AsyncResource;
  frame: ArgFrame;
};

type HostFn = {
  fn: (...args: unknown[]) => unknown;
  desc: any;
  resource: AsyncResource | null;
  name: string;
};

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

export interface Controls {
  readonly timeoutMs: number | null;
  readonly signal: AbortSignal | null;
  readonly cancel?: object | null;
  readonly started: number;
}

function remaining(ctl: Controls | null): number | null {
  if (ctl === null || ctl.timeoutMs === null) return null;
  if (ctl.timeoutMs === 0) return 0;
  return Math.max(0, Math.ceil(ctl.timeoutMs - (performance.now() - ctl.started)));
}

const ABORTED = Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted")!.get!;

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
  if (opts === null) throw new TypeError(`${fqn}: options must be an object`);
  checkOptions(opts as object, keys, fqn);
  const b = own(opts, "$baml");
  if (b === null || b === undefined) return null;
  if (typeof b !== "object" || Array.isArray(b)) throw new TypeError("$baml must be an object");
  for (const k of Object.keys(b)) {
    if (!CONTROLS.has(k)) throw new TypeError(`unknown $baml control \`${k}\``);
  }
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

// ---------------------------------------------------------------------------
// Zero-dependency Borsh binary wire decoder for `baml_type::RealizedTy<WireHead>`
// (matches `crates/baml_type/src/realized_wire.rs` 1:1).
// ---------------------------------------------------------------------------

export interface RealizedNominalHead {
  readonly typeTag: bigint;
  readonly describeTypeId: number | null;
  readonly qualifiedName: string;
}

export type RealizedFreshness = "regular" | "fresh";

export type RealizedLiteralValue =
  | { readonly kind: "int"; readonly value: bigint }
  | { readonly kind: "bigint"; readonly value: bigint }
  | { readonly kind: "float"; readonly value: string }
  | { readonly kind: "string"; readonly value: string }
  | { readonly kind: "bool"; readonly value: boolean };

export interface RealizedAssociatedTypeBinding {
  readonly name: string;
  readonly ty: RealizedTy;
}

export type RealizedFunctionParamMode = "required" | "optional";

export interface RealizedFunctionParam {
  readonly name: string | null;
  readonly ty: RealizedTy;
  readonly mode: RealizedFunctionParamMode;
}

export type RealizedTy =
  | { readonly kind: "int" }
  | { readonly kind: "bigint" }
  | { readonly kind: "float" }
  | { readonly kind: "string" }
  | { readonly kind: "bool" }
  | { readonly kind: "null" }
  | { readonly kind: "uint8array" }
  | { readonly kind: "literal"; readonly literal: RealizedLiteralValue; readonly freshness: RealizedFreshness }
  | { readonly kind: "class"; readonly head: RealizedNominalHead; readonly typeArgs: readonly RealizedTy[] }
  | {
      readonly kind: "interface";
      readonly head: RealizedNominalHead;
      readonly generics: readonly RealizedTy[];
      readonly associatedTypes: readonly RealizedAssociatedTypeBinding[];
    }
  | { readonly kind: "enum"; readonly head: RealizedNominalHead }
  | { readonly kind: "enum_variant"; readonly head: RealizedNominalHead; readonly variant: string }
  | { readonly kind: "list"; readonly elem: RealizedTy }
  | { readonly kind: "map"; readonly key: RealizedTy; readonly value: RealizedTy }
  | { readonly kind: "union"; readonly members: readonly RealizedTy[] }
  | {
      readonly kind: "function";
      readonly params: readonly RealizedFunctionParam[];
      readonly ret: RealizedTy;
      readonly throws: RealizedTy;
    }
  | { readonly kind: "future"; readonly value: RealizedTy; readonly throws: RealizedTy }
  | { readonly kind: "type" }
  | { readonly kind: "resource" }
  | { readonly kind: "prompt_ast" }
  | { readonly kind: "type_alias"; readonly head: RealizedNominalHead }
  | { readonly kind: "unknown" }
  | { readonly kind: "never" }
  | { readonly kind: "tuple"; readonly elements: readonly RealizedTy[] };

const MAX_WIRE_DEPTH = 100;

const borshTextDecoder = new TextDecoder("utf-8", { fatal: true });

class BorshReader {
  pos = 0;
  readonly view: DataView;
  readonly len: number;

  constructor(readonly buf: Uint8Array) {
    this.view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    this.len = buf.byteLength;
  }

  remaining(): number {
    return this.len - this.pos;
  }

  u8(): number {
    if (this.pos >= this.len) throw new Error("borsh decode error: unexpected EOF");
    return this.buf[this.pos++];
  }

  u32(): number {
    if (this.remaining() < 4) throw new Error("borsh decode error: unexpected EOF");
    const v = this.view.getUint32(this.pos, true);
    this.pos += 4;
    return v;
  }

  u64(): bigint {
    if (this.remaining() < 8) throw new Error("borsh decode error: unexpected EOF");
    const v = this.view.getBigUint64(this.pos, true);
    this.pos += 8;
    return v;
  }

  i64(): bigint {
    if (this.remaining() < 8) throw new Error("borsh decode error: unexpected EOF");
    const v = this.view.getBigInt64(this.pos, true);
    this.pos += 8;
    return v;
  }

  bool(): boolean {
    const b = this.u8();
    if (b === 0) return false;
    if (b === 1) return true;
    throw new Error(`borsh decode error: invalid bool byte ${b}`);
  }

  optionTag(): boolean {
    const tag = this.u8();
    if (tag === 0) return false;
    if (tag === 1) return true;
    throw new Error(`borsh decode error: invalid Option tag ${tag}`);
  }

  count(): number {
    const n = this.u32();
    if (n > this.remaining()) throw new Error("borsh decode error: unexpected EOF");
    return n;
  }

  bytes(): Uint8Array {
    const len = this.u32();
    if (len > this.remaining()) throw new Error("borsh decode error: unexpected EOF");
    const slice = this.buf.subarray(this.pos, this.pos + len);
    this.pos += len;
    return slice;
  }

  str(): string {
    return borshTextDecoder.decode(this.bytes());
  }
}

function decodeBorshBigInt(bytes: Uint8Array): bigint {
  const len = bytes.length;
  if (len === 0) return 0n;
  let val = 0n;
  for (let i = len - 1; i >= 0; i--) {
    val = (val << 8n) | BigInt(bytes[i]);
  }
  if ((bytes[len - 1] & 0x80) !== 0) {
    val -= 1n << (8n * BigInt(len));
  }
  return val;
}

function decodeWireHead(r: BorshReader): RealizedNominalHead {
  const typeTag = r.u64();
  const describeTypeId = r.optionTag() ? r.u32() : null;
  const qualifiedName = r.str();
  return { typeTag, describeTypeId, qualifiedName };
}

function decodeBorshLiteral(r: BorshReader): RealizedLiteralValue {
  const tag = r.u8();
  switch (tag) {
    case 0:
      return { kind: "int", value: r.i64() };
    case 1:
      return { kind: "bigint", value: decodeBorshBigInt(r.bytes()) };
    case 2:
      return { kind: "float", value: r.str() };
    case 3:
      return { kind: "string", value: r.str() };
    case 4:
      return { kind: "bool", value: r.bool() };
    default:
      throw new Error(`borsh decode error: invalid Literal discriminant ${tag}`);
  }
}

function decodeRealizedTyNode(r: BorshReader, depth: number): RealizedTy {
  if (depth > MAX_WIRE_DEPTH) {
    throw new Error(
      `borsh decode error: realized type nesting depth exceeds maximum supported depth ${MAX_WIRE_DEPTH}`,
    );
  }
  const tag = r.u8();
  switch (tag) {
    case 0:
      return { kind: "int" };
    case 1:
      return { kind: "bigint" };
    case 2:
      return { kind: "float" };
    case 3:
      return { kind: "string" };
    case 4:
      return { kind: "bool" };
    case 5:
      return { kind: "null" };
    case 6:
      return { kind: "uint8array" };
    case 8: {
      const literal = decodeBorshLiteral(r);
      const fTag = r.u8();
      let freshness: RealizedFreshness;
      if (fTag === 0) freshness = "fresh";
      else if (fTag === 1) freshness = "regular";
      else throw new Error(`borsh decode error: invalid Freshness discriminant ${fTag}`);
      return { kind: "literal", literal, freshness };
    }
    case 9: {
      const head = decodeWireHead(r);
      const n = r.count();
      const typeArgs: RealizedTy[] = [];
      for (let i = 0; i < n; i++) typeArgs.push(decodeRealizedTyNode(r, depth + 1));
      return { kind: "class", head, typeArgs };
    }
    case 10: {
      const head = decodeWireHead(r);
      const nGen = r.count();
      const generics: RealizedTy[] = [];
      for (let i = 0; i < nGen; i++) generics.push(decodeRealizedTyNode(r, depth + 1));
      const nAssoc = r.count();
      const associatedTypes: RealizedAssociatedTypeBinding[] = [];
      for (let i = 0; i < nAssoc; i++) {
        const name = r.str();
        const ty = decodeRealizedTyNode(r, depth + 1);
        associatedTypes.push({ name, ty });
      }
      return { kind: "interface", head, generics, associatedTypes };
    }
    case 11:
      return { kind: "enum", head: decodeWireHead(r) };
    case 12: {
      const head = decodeWireHead(r);
      const variant = r.str();
      return { kind: "enum_variant", head, variant };
    }
    case 13:
      return { kind: "list", elem: decodeRealizedTyNode(r, depth + 1) };
    case 14: {
      const key = decodeRealizedTyNode(r, depth + 1);
      const value = decodeRealizedTyNode(r, depth + 1);
      return { kind: "map", key, value };
    }
    case 15: {
      const n = r.count();
      const members: RealizedTy[] = [];
      for (let i = 0; i < n; i++) members.push(decodeRealizedTyNode(r, depth + 1));
      return { kind: "union", members };
    }
    case 16: {
      const n = r.count();
      const params: RealizedFunctionParam[] = [];
      for (let i = 0; i < n; i++) {
        const name = r.optionTag() ? r.str() : null;
        const ty = decodeRealizedTyNode(r, depth + 1);
        const mTag = r.u8();
        let mode: RealizedFunctionParamMode;
        if (mTag === 0) mode = "required";
        else if (mTag === 1) mode = "optional";
        else throw new Error(`borsh decode error: invalid FunctionParamMode discriminant ${mTag}`);
        params.push({ name, ty, mode });
      }
      const ret = decodeRealizedTyNode(r, depth + 1);
      const throws = decodeRealizedTyNode(r, depth + 1);
      return { kind: "function", params, ret, throws };
    }
    case 17: {
      const value = decodeRealizedTyNode(r, depth + 1);
      const throws = decodeRealizedTyNode(r, depth + 1);
      return { kind: "future", value, throws };
    }
    case 19:
      return { kind: "type" };
    case 20:
      return { kind: "resource" };
    case 21:
      return { kind: "prompt_ast" };
    case 24:
      return { kind: "type_alias", head: decodeWireHead(r) };
    case 27:
      return { kind: "unknown" };
    case 28:
      return { kind: "never" };
    case 38: {
      const n = r.count();
      const elements: RealizedTy[] = [];
      for (let i = 0; i < n; i++) elements.push(decodeRealizedTyNode(r, depth + 1));
      return { kind: "tuple", elements };
    }
    default:
      throw new Error(`borsh decode error: unknown RealizedTy discriminant ${tag}`);
  }
}

/** Decodes a Borsh binary `baml_type::RealizedTy<WireHead>` payload into a `RealizedTy`. */
export function decodeRealizedTy(buf: Uint8Array): RealizedTy {
  const r = new BorshReader(buf);
  const out = decodeRealizedTyNode(r, 1);
  if (r.remaining() !== 0) {
    throw new Error(`borsh decode error: trailing ${r.remaining()} bytes after RealizedTy`);
  }
  return out;
}

const MIN_SAFE_BIGINT = BigInt(Number.MIN_SAFE_INTEGER);
const MAX_SAFE_BIGINT = BigInt(Number.MAX_SAFE_INTEGER);

/** Translates a decoded `RealizedTy` into the runtime's internal `TypeDesc`
 * used by `encodeSlot`, `decodeSlot`, `ListRef`, `MapRef`, `TupleRef`,
 * `FutureRef`, callable wrappers, and generic `BamlRef` classes. */
export function realizedTyToDesc(
  rt: RealizedTy,
  resolveTypeId?: (qualifiedName: string) => number | undefined,
  resolveEnumVariant?: (tid: number, variant: string) => number | undefined,
): any {
  const rec = (t: RealizedTy): any => realizedTyToDesc(t, resolveTypeId, resolveEnumVariant);
  switch (rt.kind) {
    case "int":
      return { kind: "int" };
    case "bigint":
      return { kind: "bigint" };
    case "float":
      return { kind: "float" };
    case "string":
      return { kind: "string" };
    case "bool":
      return { kind: "bool" };
    case "null":
      return { kind: "null" };
    case "uint8array":
      return { kind: "bytes" };
    case "literal": {
      const lit = rt.literal;
      switch (lit.kind) {
        case "int":
          if (lit.value >= MIN_SAFE_BIGINT && lit.value <= MAX_SAFE_BIGINT) {
            return { kind: "literal", value: Number(lit.value) };
          }
          return { kind: "literal", value: lit.value, int64: true };
        case "bigint":
          return { kind: "literal", value: lit.value.toString(), bigint: true };
        case "float":
          return { kind: "literal", value: Number(lit.value) };
        case "string":
          return { kind: "literal", value: lit.value };
        case "bool":
          return { kind: "literal", value: lit.value };
      }
    }
    case "class": {
      const tid = rt.head.describeTypeId ?? resolveTypeId?.(rt.head.qualifiedName);
      const node: any = { kind: "class", qualified_name: rt.head.qualifiedName };
      if (tid !== undefined && tid !== null) node.id = tid;
      if (rt.typeArgs.length > 0) node.args = rt.typeArgs.map(rec);
      return node;
    }
    case "interface": {
      const tid = rt.head.describeTypeId ?? resolveTypeId?.(rt.head.qualifiedName);
      const node: any = { kind: "interface", qualified_name: rt.head.qualifiedName };
      if (tid !== undefined && tid !== null) node.id = tid;
      if (rt.generics.length > 0) node.args = rt.generics.map(rec);
      if (rt.associatedTypes.length > 0) {
        node.associated_types = rt.associatedTypes.map((a) => [a.name, rec(a.ty)]);
      }
      return node;
    }
    case "enum": {
      const tid = rt.head.describeTypeId ?? resolveTypeId?.(rt.head.qualifiedName);
      const node: any = { kind: "enum", qualified_name: rt.head.qualifiedName };
      if (tid !== undefined && tid !== null) node.id = tid;
      return node;
    }
    case "enum_variant": {
      const tid = rt.head.describeTypeId ?? resolveTypeId?.(rt.head.qualifiedName);
      const node: any = { kind: "enum", qualified_name: rt.head.qualifiedName };
      if (tid !== undefined && tid !== null) {
        node.id = tid;
        const vidx = resolveEnumVariant?.(tid, rt.variant);
        if (vidx !== undefined && vidx >= 0) node.variant = vidx;
        else node.variantName = rt.variant;
      } else {
        node.variantName = rt.variant;
      }
      return node;
    }
    case "list":
      return { kind: "list", of: rec(rt.elem) };
    case "map":
      return { kind: "map", key: rec(rt.key), value: rec(rt.value) };
    case "union":
      return normalizeDescType({ kind: "union", members: rt.members.map(rec) });
    case "function":
      return {
        kind: "function",
        params: rt.params.map((p) => rec(p.ty)),
        paramMeta: rt.params.map((p, i) => ({
          name: p.name ?? `arg${i}`,
          optional: p.mode === "optional",
        })),
        returns: rec(rt.ret),
        throws: rec(rt.throws),
      };
    case "future":
      return { kind: "future", of: rec(rt.value), throws: rec(rt.throws) };
    case "type":
      return { kind: "type" };
    case "resource":
      return { kind: "resource" };
    case "prompt_ast":
      return { kind: "prompt_ast" };
    case "type_alias": {
      const tid = rt.head.describeTypeId ?? resolveTypeId?.(rt.head.qualifiedName);
      const node: any = { kind: "alias", qualified_name: rt.head.qualifiedName };
      if (tid !== undefined && tid !== null) node.id = tid;
      return node;
    }
    case "unknown":
      return { kind: "unknown" };
    case "never":
      return { kind: "never" };
    case "tuple":
      return { kind: "tuple", items: rt.elements.map(rec) };
  }
}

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
  readonly throwsByFid: Map<number, any> = new Map();
  readonly why: string[] = [];
  readonly bad: Map<string, string> = new Map();
  broken: string | null = null;
  private out = Buffer.alloc(OUT_CAP);
  private res = Buffer.alloc(40);
  private ev = Buffer.alloc(40);
  private evbuf = Buffer.alloc(OUT_CAP);
  private readonly running = new Map<number, Running>();
  readonly hostFns: Map<number, HostFn> = new Map();
  readonly hostValues: Map<bigint, [unknown, number]> = new Map();
  readonly intern = new Map<bigint, WeakRef<BamlRef>>();
  readonly realizedTypes = new Map<number, RealizedTy>();
  readonly realizedDescs = new Map<number, any>();
  readonly isTypeCache = new Map<string, boolean>();
  readonly typeIdByQn = new Map<string, number>();
  readonly typeByQn = new Map<string, any>();
  readonly impls = new Map<string, [string, any[], any[]][]>();
  readonly ifaceRequires = new Map<string, [string, any[]][]>();
  readonly refFinalizer = new FinalizationRegistry<{ st: State; hid: bigint; ref: HandleRef }>((entry) => {
    if (entry.st.intern.get(entry.hid)?.deref() === undefined) {
      entry.st.intern.delete(entry.hid);
    }
    entry.ref.close();
  });
  readonly weakFinalizer = new FinalizationRegistry<{ st: State; weakId: bigint }>((entry) => {
    if (entry.st === state && entry.st.broken === null) {
      entry.st.lib.handleWeakRelease?.(entry.weakId);
    }
  });
  readonly refClassByTid = new Map<number, any>();
  readonly refClassByQn = new Map<string, any>();
  readonly funcParams: any[][] = [];
  readonly funcRetTypes: any[] = [];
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
    if (process.versions.bun === undefined) this.watch();
  }

  // -- binding to this build of the library ----------------------------------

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
      if (this.bad.has(qn)) registry.classQn.delete(cls);
    }
    for (const t of types) {
      if (this.bad.has(t.qualified_name)) registry.enumVals.delete(t.id);
    }
  }

  private bind(): void {
    const c = codecs;
    if (c === null) throw new Error("the SDK's codecs did not load (_baml_codecs.js)");
    const funcs = new Map<string, any>();
    for (const f of this.describe.functions) {
      const owner = f.method_of;
      const t =
        owner !== null && owner !== undefined && f.interface === undefined && f.virtual_interface === undefined
          ? this.describe.types[owner]
          : undefined;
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
    resetDerived();
    this.realizedTypes.clear();
    this.realizedDescs.clear();
    this.isTypeCache.clear();
    this.typeIdByQn.clear();
    this.typeByQn.clear();
    const byName = new Map<string, any>();
    for (const t of this.describe.types) {
      byName.set(t.qualified_name, t);
      this.typeIdByQn.set(t.qualified_name, t.id);
      this.typeByQn.set(t.qualified_name, t);
    }
    const shapes = JSON.parse(c.SHAPES);
    this.loadImplMetadata(shapes);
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
    this.refClassByTid.clear();
    this.refClassByQn.clear();
    const refMap: Record<string, () => any> = c.REF_CLASSES ?? {};
    for (const [qn, getRef] of Object.entries(refMap)) {
      const t = byName.get(qn);
      if (t !== undefined && t.kind === "class") {
        let refCls: any;
        try {
          refCls = getRef();
        } catch {
          continue;
        }
        if (typeof refCls === "function") {
          const tid = t.id;
          this.refClassByTid.set(tid, refCls);
          this.refClassByQn.set(qn, refCls);
          refCls.$bamlTypeId = tid;
          refCls.$bamlFieldsDesc = t.fields ?? [];
          const fmap = new Map<string, number>();
          (t.fields ?? []).forEach((fd: any, idx: number) => fmap.set(fd.name, idx));
          refCls.$bamlFieldIndex = fmap;
        }
      }
    }
    this.funcParams.length = 0;
    this.funcRetTypes.length = 0;
    for (let i = 0; i < c.FUNCS.length; i++) {
      const f = funcs.get(c.FUNCS[i]);
      if (f !== undefined && this.fids[i] >= 0) {
        this.funcParams.push(f.params ?? []);
        this.funcRetTypes.push(f.returns);
      } else {
        this.funcParams.push([]);
        this.funcRetTypes.push(undefined);
      }
    }
    this.fids.forEach((fid, i) => {
      c.OK[i] = fid >= 0;
    });
  }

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
        const qn = t.id !== null && t.id !== undefined ? this.describe.types[t.id].qualified_name : (t.qualified_name ?? t.name ?? "");
        const args =
          Array.isArray(t.args) && t.args.length > 0
            ? `<${t.args.map((x: any) => this.ckey(x, typeParams)).join(",")}>`
            : "";
        return `class:${qn}${args}`;
      }
      case "enum": {
        const qn = t.id !== null && t.id !== undefined ? this.describe.types[t.id].qualified_name : (t.qualified_name ?? t.name ?? "");
        return `enum:${qn}`;
      }
      case "literal":
        if (t.bigint) return `lit:${t.value}n`;
        return typeof t.value === "number" ? `lit:${String(t.value)}` : `lit:${JSON.stringify(t.value)}`;
      case "interface": {
        const qn = t.id !== null && t.id !== undefined ? this.describe.types[t.id].qualified_name : (t.qualified_name ?? t.name ?? "");
        const parts: string[] = [];
        if (Array.isArray(t.args)) {
          for (const a of t.args) parts.push(this.ckey(a, typeParams));
        }
        for (const [aname, aty] of assocTypePairs(t)) {
          parts.push(`${aname}=${this.ckey(aty, typeParams)}`);
        }
        return parts.length > 0 ? `interface:${qn}<${parts.join(",")}>` : `interface:${qn}`;
      }
      case "never":
        return "null";
      case "future":
        return `future(${this.ckey(t.of, typeParams)})!${this.ckey(t.throws, typeParams)}`;
      case "function": {
        const f = t.params !== undefined ? t : t.signature;
        if (f !== undefined && f !== null && f.params !== undefined) {
          return `fn(${f.params.map((x: any) => this.ckey(x, typeParams)).join(",")})->${this.ckey(f.returns, typeParams)}!${this.ckey(f.throws, typeParams)}`;
        }
        break;
      }
    }
    return k;
  }

  // -- Format v7 flat handle runtime -----------------------------------------

  raiseRc(rc: number, hid?: bigint): never {
    const msg = this.lib.lastError();
    if (rc === UNKNOWN_HANDLE) {
      throw new ReleasedHandleError(msg || (hid !== undefined ? `handle 0x${hid.toString(16)} was released` : "handle was released"));
    }
    if (rc === -1) {
      throw new ReleasedHandleError(msg || "the BAML library is not initialized or has shut down");
    }
    if (rc === ERR_TYPE_MISMATCH) throw new TypeMismatchError(msg || "type mismatch");
    if (rc === ERR_INDEX_OUT_OF_BOUNDS) throw new RangeError(msg || "index out of bounds");
    if (rc === ERR_KEY_NOT_FOUND) throw new BamlError(msg || "key not found");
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

  handleIsType(hid: bigint, rtid: number | null, descTy: any): boolean {
    const fn = this.lib.handleIsType;
    if (fn === undefined || hid === 0n) return false;
    const tj = JSON.stringify(descTy);
    const cacheKey = rtid !== null && rtid !== 0xffffffff ? `${rtid}\u0000${tj}` : null;
    if (cacheKey !== null) {
      const hit = this.isTypeCache.get(cacheKey);
      if (hit !== undefined) return hit;
    }
    const bytes = Buffer.from(tj, "utf8");
    const outMatch = Buffer.alloc(1);
    const rc = fn(hid, bytes, bytes.length, outMatch);
    if (rc !== OK) return false;
    const matched = outMatch[0] !== 0;
    if (cacheKey !== null) this.isTypeCache.set(cacheKey, matched);
    return matched;
  }

  getRealizedType(rtid: number, hid?: bigint): RealizedTy | null {
    if (rtid !== 0xffffffff) {
      const cached = this.realizedTypes.get(rtid);
      if (cached !== undefined) return cached;
      if (this.lib.realizedType !== undefined) {
        const bytes = this.runStaged((out, cap, outLen, outTake) =>
          this.lib.realizedType!(rtid, out, cap, outLen, outTake),
        );
        const decoded = decodeRealizedTy(bytes);
        this.realizedTypes.set(rtid, decoded);
        return decoded;
      }
    }
    if (hid !== undefined && this.lib.handleType !== undefined) {
      const bytes = this.runStaged(
        (out, cap, outLen, outTake) => this.lib.handleType!(hid, out, cap, outLen, outTake),
        hid,
      );
      const decoded = decodeRealizedTy(bytes);
      if (rtid !== 0xffffffff) this.realizedTypes.set(rtid, decoded);
      return decoded;
    }
    return null;
  }

  getRealizedDesc(rtid: number, actual: RealizedTy): any {
    if (rtid !== 0xffffffff) {
      const cached = this.realizedDescs.get(rtid);
      if (cached !== undefined) return cached;
      const desc = realizedTyToDesc(
        actual,
        (qn) => this.typeIdByQn.get(qn),
        (tid, variant) => {
          const variants: string[] | undefined = this.describe.types[tid]?.variants;
          return variants ? variants.indexOf(variant) : undefined;
        },
      );
      this.realizedDescs.set(rtid, desc);
      return desc;
    }
    return realizedTyToDesc(
      actual,
      (qn) => this.typeIdByQn.get(qn),
      (tid, variant) => {
        const variants: string[] | undefined = this.describe.types[tid]?.variants;
        return variants ? variants.indexOf(variant) : undefined;
      },
    );
  }

  internProxy<T extends BamlRef>(hid: bigint, factory: (st: State, h: bigint) => T): T {
    const existing = this.intern.get(hid)?.deref();
    if (existing !== undefined && !existing._released) {
      if (this.broken === null) this.lib.release(hid);
      return existing as T;
    }
    const proxy = factory(this, hid);
    this.intern.set(hid, new WeakRef(proxy));
    return proxy;
  }

  private wrapMediaInstance(hid: bigint, tid: number, mediaCls: typeof BamlMedia): BamlMedia {
    try {
      const fn = this.lib.fieldGet!;
      const readField = (idx: number) => {
        const bytes = this.runStaged((out, cap, outLen, outTake) => fn(hid, tid, idx, out, cap, outLen, outTake), hid);
        return this.decodeSlot(new Reader(bytes), undefined);
      };
      return mediaCls._make({
        url: readField(0) as string | null,
        bytes: readField(1) as Uint8Array | null,
        base64: readField(2) as string | null,
        mimeType: readField(3) as string | null,
        name: readField(4) as string | null,
      });
    } finally {
      this.lib.release(hid);
    }
  }

  wrapRefHandle(hid: bigint, kind: number, rtid: number, _t?: any): unknown {
    // True 1:1 wrapper identity fast-path: `hid` alone uniquely identifies
    // every live `bex2_heap` object regardless of static view/union/unknown.
    const existing = this.intern.get(hid)?.deref();
    if (existing !== undefined && !existing._released) {
      if (this.broken === null) this.lib.release(hid);
      return existing;
    }
    const actual = this.getRealizedType(rtid, hid);
    if (actual !== null) {
      switch (actual.kind) {
        case "class": {
          const tid = actual.head.describeTypeId ?? this.typeIdByQn.get(actual.head.qualifiedName) ?? 0xffffffff;
          const mediaCls = MEDIA_BY_QN[actual.head.qualifiedName];
          if (mediaCls !== undefined && tid !== 0xffffffff) {
            return this.wrapMediaInstance(hid, tid, mediaCls);
          }
          const refCls =
            (tid !== 0xffffffff ? this.refClassByTid.get(tid) : undefined) ??
            this.refClassByQn.get(actual.head.qualifiedName);
          if (refCls !== undefined) {
            const desc = this.getRealizedDesc(rtid, actual);
            return this.internProxy(hid, (st, h) => new refCls(REF_HANDLE_TOKEN, st, h, actual, desc, rtid));
          }
          const td = tid !== 0xffffffff && tid < this.describe.types.length ? this.describe.types[tid] : undefined;
          if (kind === HANDLE_KIND_OBJECT || td?.kind === "opaque") {
            const cls =
              (tid !== 0xffffffff ? registry.handleClass.get(tid) : undefined) ?? hostType(actual.head.qualifiedName);
            return typeof cls === "function" ? handleObj(cls, hid) : new NativeHandle(kind);
          }
          const desc = this.getRealizedDesc(rtid, actual);
          return this.internProxy(
            hid,
            (st, h) => new BamlRef(REF_HANDLE_TOKEN, st, h, actual, desc, kind, tid === 0xffffffff ? null : tid, rtid),
          );
        }
        case "list": {
          const desc = this.getRealizedDesc(rtid, actual);
          return this.internProxy(hid, (st, h) => new ListRef(REF_HANDLE_TOKEN, st, h, actual, desc.of, rtid));
        }
        case "map": {
          const desc = this.getRealizedDesc(rtid, actual);
          return this.internProxy(hid, (st, h) => new MapRef(REF_HANDLE_TOKEN, st, h, actual, desc.key, desc.value, rtid));
        }
        case "tuple": {
          const desc = this.getRealizedDesc(rtid, actual);
          return this.internProxy(hid, (st, h) => new TupleRef(REF_HANDLE_TOKEN, st, h, actual, desc.items, rtid));
        }
        case "future": {
          const desc = this.getRealizedDesc(rtid, actual);
          return this.internProxy(hid, (st, h) => new FutureRef(REF_HANDLE_TOKEN, st, h, actual, desc.of, desc.throws, rtid));
        }
        case "function": {
          const desc = this.getRealizedDesc(rtid, actual);
          return closure(desc, hid, actual);
        }
        default: {
          const desc = this.getRealizedDesc(rtid, actual);
          return this.internProxy(hid, (st, h) => new BamlRef(REF_HANDLE_TOKEN, st, h, actual, desc, kind, null, rtid));
        }
      }
    }
    // Fallback if library does not export `baml_lib_realized_type` or `baml_lib_handle_type`.
    const tid = rtid;
    if (kind === HANDLE_KIND_INSTANCE) {
      const refCls = this.refClassByTid.get(tid);
      if (refCls !== undefined) {
        return this.internProxy(hid, (st, h) => new refCls(REF_HANDLE_TOKEN, st, h, null, undefined, null));
      }
      if (tid !== 0xffffffff && tid < this.describe.types.length) {
        const td = this.describe.types[tid];
        const mediaCls = MEDIA_BY_QN[td.qualified_name];
        if (mediaCls !== undefined) return this.wrapMediaInstance(hid, tid, mediaCls);
        if (td.kind === "opaque") {
          const cls = registry.handleClass.get(tid) ?? hostType(td.qualified_name);
          return typeof cls === "function" ? handleObj(cls, hid) : new NativeHandle(kind);
        }
        return this.internProxy(hid, (st, h) => new BamlRef(REF_HANDLE_TOKEN, st, h, null, _t, kind, tid, null));
      }
      return new NativeHandle(kind);
    }
    if (kind === HANDLE_KIND_LIST) {
      const elemT = _t?.kind === "list" ? _t.of : undefined;
      return this.internProxy(hid, (st, h) => new ListRef(REF_HANDLE_TOKEN, st, h, null, elemT, null));
    }
    if (kind === HANDLE_KIND_MAP) {
      const keyT = _t?.kind === "map" ? _t.key : { kind: "string" };
      const valT = _t?.kind === "map" ? _t.value : undefined;
      return this.internProxy(hid, (st, h) => new MapRef(REF_HANDLE_TOKEN, st, h, null, keyT, valT, null));
    }
    if (kind === HANDLE_KIND_TUPLE) {
      const itemsT = _t?.kind === "tuple" ? _t.items : undefined;
      return this.internProxy(hid, (st, h) => new TupleRef(REF_HANDLE_TOKEN, st, h, null, itemsT, null));
    }
    if (kind === HANDLE_KIND_FUTURE) {
      const okT = _t?.kind === "future" ? _t.of : undefined;
      const errT = _t?.kind === "future" ? _t.throws : undefined;
      return this.internProxy(hid, (st, h) => new FutureRef(REF_HANDLE_TOKEN, st, h, null, okT, errT, null));
    }
    if (kind === HANDLE_KIND_FUNCTION) {
      const full = _t?.params !== undefined ? _t : _t?.signature ? { kind: "function", ..._t.signature } : _t;
      return closure(full ?? null, hid);
    }
    if (kind === HANDLE_KIND_OBJECT) {
      const cls =
        registry.handleClass.get(tid) ??
        (tid !== 0xffffffff && tid < this.describe.types.length ? hostType(this.describe.types[tid].qualified_name) : undefined);
      return typeof cls === "function" ? handleObj(cls, hid) : new NativeHandle(kind);
    }
    return new NativeHandle(kind);
  }

  // -- Unified Format v7 flat slot decoder -----------------------------------

  decodeSlot(r: Reader, t?: any): unknown {
    const tag = r.u8();
    switch (tag) {
      case SLOT_NULL:
        return null;
      case SLOT_OMITTED:
        return OMITTED;
      case SLOT_BOOL:
        return r.bool();
      case SLOT_INT:
        return r.i64();
      case SLOT_FLOAT:
        return r.f64();
      case SLOT_STRING:
        return r.str();
      case SLOT_BYTES:
        return r.bytesValue();
      case SLOT_BIGINT:
        return r.bigint();
      case SLOT_ENUM: {
        const tid = r.u32();
        const idx = r.u32();
        return enumValue(tid, idx);
      }
      case SLOT_UNLISTED_ENUM: {
        const name = r.str();
        return enumByName(name, r.str());
      }
      case SLOT_REF_HANDLE: {
        const hid = r.u64();
        const kind = r.u8();
        const rtid = r.u32();
        return this.wrapRefHandle(hid, kind, rtid, t);
      }
      case SLOT_HOST_VALUE:
        return hostValueOfToken(r.u64());
      case SLOT_TYPE: {
        const desc = JSON.parse(r.str());
        const tok = tokenOfDesc(this, desc);
        return tok !== undefined ? BamlType.from(tok) : desc;
      }
      case SLOT_PANIC_RECORD: {
        const className = r.str();
        const count = r.u32();
        const fields: Record<string, unknown> = {};
        for (let i = 0; i < count; i++) {
          const fname = r.str();
          setKey(fields, fname, this.decodeSlot(r, undefined));
        }
        return instanceByName(className, fields);
      }
      default:
        throw new Error(`unknown Format v7 wire slot tag ${tag}`);
    }
  }

  // -- Unified Format v7 flat slot encoder -----------------------------------

  loadImplMetadata(shapes: any): void {
    this.impls.clear();
    this.ifaceRequires.clear();
    const implSeen = new Map<string, Set<string>>();
    const addImpl = (headQn: string, ifaceQn: string, classPatterns: any[], ifaceArgs: any[]): void => {
      const key = `${ifaceQn}\u0000${JSON.stringify(classPatterns)}\u0000${JSON.stringify(ifaceArgs)}`;
      let seen = implSeen.get(headQn);
      if (seen === undefined) {
        seen = new Set();
        implSeen.set(headQn, seen);
      }
      if (seen.has(key)) return;
      seen.add(key);
      let list = this.impls.get(headQn);
      if (list === undefined) {
        list = [];
        this.impls.set(headQn, list);
      }
      list.push([ifaceQn, classPatterns, ifaceArgs]);
    };
    if (shapes?.impls && typeof shapes.impls === "object") {
      for (const [headQn, entries] of Object.entries(shapes.impls as Record<string, any[]>)) {
        for (const [ifaceQn, classPatterns, ifaceArgs] of entries) {
          addImpl(headQn, ifaceQn, classPatterns, ifaceArgs);
        }
      }
    }
    if (shapes?.ifaceRequires && typeof shapes.ifaceRequires === "object") {
      for (const [ifaceQn, entries] of Object.entries(shapes.ifaceRequires as Record<string, any[]>)) {
        this.ifaceRequires.set(ifaceQn, entries as [string, any[]][]);
      }
    }
    for (const f of this.describe?.functions ?? []) {
      if (f.interface === undefined || f.interface === null) continue;
      const clsId = f.class ?? f.method_of;
      if (clsId === undefined || clsId === null) continue;
      const clsTd = this.describe.types?.[clsId];
      if (clsTd === undefined) continue;
      const headQn: string = clsTd.qualified_name;
      const ifaceQn: string | undefined =
        f.interface.id !== undefined ? this.describe.types?.[f.interface.id]?.qualified_name : f.interface.name;
      if (ifaceQn === undefined) continue;
      let classPatterns: any[];
      const selfParam = f.params?.[0];
      if (selfParam?.name === "self" && selfParam.type?.kind === "class" && selfParam.type?.id === clsId) {
        classPatterns = Array.isArray(selfParam.type.args) ? selfParam.type.args : [];
      } else {
        const ntp: number = clsTd.type_params ?? 0;
        classPatterns = Array.from({ length: ntp }, (_, i) => ({ kind: "erased", type_param: i }));
      }
      const ifaceArgs: any[] = Array.isArray(f.interface.args) ? f.interface.args : [];
      addImpl(headQn, ifaceQn, classPatterns, ifaceArgs);
    }
  }

  private descNominalQn(d: any): string | undefined {
    const raw =
      typeof d?.qualified_name === "string" && d.qualified_name.length > 0
        ? d.qualified_name
        : d?.id !== null && d?.id !== undefined
          ? this.describe?.types?.[d.id]?.qualified_name
          : typeof d?.name === "string" && d.name.length > 0
            ? d.name
            : undefined;
    if (raw === undefined) return undefined;
    return raw.startsWith("user.") ? raw.slice(5) : raw;
  }

  private enumVariantName(d: any): string | undefined {
    if (typeof d?.variantName === "string") return d.variantName;
    if (typeof d?.variant === "string") return d.variant;
    if (typeof d?.variant === "number") {
      const td = d.id !== null && d.id !== undefined ? this.describe?.types?.[d.id] : undefined;
      const name = td?.variants?.[d.variant];
      return typeof name === "string" ? name : String(d.variant);
    }
    return undefined;
  }

  private sameNominal(a: any, b: any): boolean {
    if (a?.id !== null && a?.id !== undefined && b?.id !== null && b?.id !== undefined) {
      return a.id === b.id;
    }
    const qa = this.descNominalQn(a);
    const qb = this.descNominalQn(b);
    return qa !== undefined && qa === qb;
  }

  /** Exact invariant structural equality on normalized `describe` type nodes.
   * Unlike `descMatches`, interfaces, aliases, and `unknown` are NEVER wildcards. */
  descEqExact(actual: any, expected: any): boolean {
    const a = normalizeDescType(actual);
    const e = normalizeDescType(expected);
    if (a === e) return true;
    if (a === null || a === undefined || e === null || e === undefined) return false;
    if (typeof a !== "object" || typeof e !== "object") return false;
    if (a.kind !== e.kind) return false;
    switch (a.kind) {
      case "class": {
        if (!this.sameNominal(a, e)) return false;
        const aargs: any[] = a.args ?? [];
        const eargs: any[] = e.args ?? [];
        return aargs.length === eargs.length && aargs.every((x, i) => this.descEqExact(x, eargs[i]));
      }
      case "interface": {
        if (!this.sameNominal(a, e)) return false;
        const aargs: any[] = a.args ?? [];
        const eargs: any[] = e.args ?? [];
        if (aargs.length !== eargs.length || !aargs.every((x, i) => this.descEqExact(x, eargs[i]))) {
          return false;
        }
        const ap = assocTypePairs(a);
        const ep = assocTypePairs(e);
        return (
          ap.length === ep.length &&
          ap.every(([k, v], i) => k === ep[i][0] && this.descEqExact(v, ep[i][1]))
        );
      }
      case "enum":
        return this.sameNominal(a, e) && this.enumVariantName(a) === this.enumVariantName(e);
      case "alias":
        return a.qualified_name !== undefined && a.qualified_name === e.qualified_name;
      case "literal":
        return Boolean(a.bigint) === Boolean(e.bigint) && a.value === e.value;
      case "optional":
      case "list":
        return this.descEqExact(a.of, e.of);
      case "map":
        return this.descEqExact(a.key, e.key) && this.descEqExact(a.value, e.value);
      case "tuple": {
        const ai: any[] = a.items ?? [];
        const ei: any[] = e.items ?? [];
        return ai.length === ei.length && ai.every((x, i) => this.descEqExact(x, ei[i]));
      }
      case "future":
        return this.descEqExact(a.of, e.of) && this.descEqExact(a.throws, e.throws);
      case "union": {
        const am: any[] = a.members ?? [];
        const em: any[] = e.members ?? [];
        if (am.length !== em.length) return false;
        return (
          am.every((x) => em.some((y) => this.descEqExact(x, y))) &&
          em.every((y) => am.some((x) => this.descEqExact(x, y)))
        );
      }
      case "function": {
        const af = a.params !== undefined ? a : a.signature;
        const ef = e.params !== undefined ? e : e.signature;
        if (!af || !ef) return Boolean(af) === Boolean(ef);
        const ap: any[] = af.params ?? [];
        const ep: any[] = ef.params ?? [];
        return (
          ap.length === ep.length &&
          ap.every((p, i) => this.descEqExact(p, ep[i])) &&
          this.descEqExact(af.returns, ef.returns) &&
          this.descEqExact(af.throws, ef.throws)
        );
      }
      case "erased":
        return a.type_param === e.type_param;
      default:
        return true;
    }
  }

  resolveDescTemplate(tmpl: any, bindings: ReadonlyMap<number, any>): any | undefined {
    if (tmpl === null || tmpl === undefined || typeof tmpl !== "object") return tmpl;
    if (isParam(tmpl)) {
      const bound = bindings.get(tmpl.type_param);
      return bound !== undefined ? normalizeDescType(bound) : undefined;
    }
    switch (tmpl.kind) {
      case "class": {
        const qn = this.descNominalQn(tmpl);
        const td = qn !== undefined ? this.typeByQn.get(qn) : tmpl.id !== undefined ? this.describe?.types?.[tmpl.id] : undefined;
        const out: any = { kind: td?.kind === "enum" ? "enum" : "class" };
        if (td !== undefined) {
          out.id = td.id;
          out.qualified_name = td.qualified_name;
        } else if (qn !== undefined) {
          out.qualified_name = qn;
        }
        if (Array.isArray(tmpl.args) && tmpl.args.length > 0) {
          const args: any[] = [];
          for (const a of tmpl.args) {
            const ra = this.resolveDescTemplate(a, bindings);
            if (ra === undefined) return undefined;
            args.push(ra);
          }
          out.args = args;
        }
        return out;
      }
      case "enum": {
        const qn = this.descNominalQn(tmpl);
        const td = qn !== undefined ? this.typeByQn.get(qn) : tmpl.id !== undefined ? this.describe?.types?.[tmpl.id] : undefined;
        const out: any = { kind: "enum" };
        if (td !== undefined) {
          out.id = td.id;
          out.qualified_name = td.qualified_name;
        } else if (qn !== undefined) {
          out.qualified_name = qn;
        }
        if (typeof tmpl.variant === "number") {
          out.variant = tmpl.variant;
        } else if (typeof tmpl.variant === "string") {
          const variants = Array.isArray(td?.variants) ? td.variants : undefined;
          const vidx = variants !== undefined ? variants.indexOf(tmpl.variant) : -1;
          out.variant = vidx >= 0 ? vidx : tmpl.variant;
        }
        return out;
      }
      case "interface": {
        const qn = this.descNominalQn(tmpl);
        const td = qn !== undefined ? this.typeByQn.get(qn) : tmpl.id !== undefined ? this.describe?.types?.[tmpl.id] : undefined;
        const out: any = { kind: "interface" };
        if (td !== undefined) {
          out.id = td.id;
          out.qualified_name = td.qualified_name;
        } else if (qn !== undefined) {
          out.qualified_name = qn;
        }
        if (Array.isArray(tmpl.args) && tmpl.args.length > 0) {
          const args: any[] = [];
          for (const a of tmpl.args) {
            const ra = this.resolveDescTemplate(a, bindings);
            if (ra === undefined) return undefined;
            args.push(ra);
          }
          out.args = args;
        }
        const pairs = assocTypePairs(tmpl);
        if (pairs.length > 0) {
          const assoc: [string, any][] = [];
          for (const [k, v] of pairs) {
            const rv = this.resolveDescTemplate(v, bindings);
            if (rv === undefined) return undefined;
            assoc.push([k, rv]);
          }
          out.associated_types = assoc;
        }
        return out;
      }
      case "optional":
      case "list": {
        const of = this.resolveDescTemplate(tmpl.of, bindings);
        if (of === undefined) return undefined;
        return normalizeDescType({ kind: tmpl.kind, of });
      }
      case "map": {
        const key = this.resolveDescTemplate(tmpl.key, bindings);
        const value = this.resolveDescTemplate(tmpl.value, bindings);
        if (key === undefined || value === undefined) return undefined;
        return { kind: "map", key, value };
      }
      case "tuple": {
        const items: any[] = [];
        for (const it of tmpl.items ?? []) {
          const ri = this.resolveDescTemplate(it, bindings);
          if (ri === undefined) return undefined;
          items.push(ri);
        }
        return { kind: "tuple", items };
      }
      case "union": {
        const members: any[] = [];
        for (const m of tmpl.members ?? []) {
          const rm = this.resolveDescTemplate(m, bindings);
          if (rm === undefined) return undefined;
          members.push(rm);
        }
        return normalizeDescType({ kind: "union", members });
      }
      case "future": {
        const of = this.resolveDescTemplate(tmpl.of, bindings);
        const throws = this.resolveDescTemplate(tmpl.throws, bindings);
        if (of === undefined || throws === undefined) return undefined;
        return { kind: "future", of, throws };
      }
      case "function": {
        const f = tmpl.params !== undefined ? tmpl : tmpl.signature;
        if (!f) return tmpl;
        const params: any[] = [];
        for (const p of f.params ?? []) {
          const rp = this.resolveDescTemplate(p, bindings);
          if (rp === undefined) return undefined;
          params.push(rp);
        }
        const returns = this.resolveDescTemplate(f.returns, bindings);
        const throws = this.resolveDescTemplate(f.throws, bindings);
        if (returns === undefined || throws === undefined) return undefined;
        const sig = { params, returns, throws };
        return tmpl.params !== undefined ? { kind: "function", ...sig } : { kind: "function", signature: sig };
      }
      default:
        return tmpl;
    }
  }

  private matchDescPattern(pattern: any, actual: any, bindings: Map<number, any>): number | null {
    const p = normalizeDescType(pattern);
    const a = normalizeDescType(actual);
    if (isParam(p)) {
      const idx: number = p.type_param;
      if (bindings.has(idx)) {
        return this.descEqExact(bindings.get(idx), a) ? 0 : null;
      }
      bindings.set(idx, a);
      return 0;
    }
    if (p === null || p === undefined || a === null || a === undefined) {
      return p === a ? 1 : null;
    }
    if (typeof p !== "object" || typeof a !== "object" || p.kind !== a.kind) return null;
    switch (p.kind) {
      case "class": {
        if (!this.sameNominal(p, a)) return null;
        const pargs: any[] = p.args ?? [];
        const aargs: any[] = a.args ?? [];
        if (pargs.length !== aargs.length) return null;
        let score = 1;
        for (let i = 0; i < pargs.length; i++) {
          const s = this.matchDescPattern(pargs[i], aargs[i], bindings);
          if (s === null) return null;
          score += s;
        }
        return score;
      }
      case "interface": {
        if (!this.sameNominal(p, a)) return null;
        const pargs: any[] = p.args ?? [];
        const aargs: any[] = a.args ?? [];
        if (pargs.length !== aargs.length) return null;
        let score = 1;
        for (let i = 0; i < pargs.length; i++) {
          const s = this.matchDescPattern(pargs[i], aargs[i], bindings);
          if (s === null) return null;
          score += s;
        }
        const pp = assocTypePairs(p);
        const ap = assocTypePairs(a);
        if (pp.length !== ap.length) return null;
        for (let i = 0; i < pp.length; i++) {
          if (pp[i][0] !== ap[i][0]) return null;
          const s = this.matchDescPattern(pp[i][1], ap[i][1], bindings);
          if (s === null) return null;
          score += s;
        }
        return score;
      }
      case "enum":
        return this.sameNominal(p, a) && this.enumVariantName(p) === this.enumVariantName(a) ? 1 : null;
      case "alias":
        return p.qualified_name !== undefined && p.qualified_name === a.qualified_name ? 1 : null;
      case "literal":
        return Boolean(p.bigint) === Boolean(a.bigint) && p.value === a.value ? 1 : null;
      case "optional":
      case "list": {
        const s = this.matchDescPattern(p.of, a.of, bindings);
        return s === null ? null : 1 + s;
      }
      case "map": {
        const sk = this.matchDescPattern(p.key, a.key, bindings);
        if (sk === null) return null;
        const sv = this.matchDescPattern(p.value, a.value, bindings);
        return sv === null ? null : 1 + sk + sv;
      }
      case "tuple": {
        const pi: any[] = p.items ?? [];
        const ai: any[] = a.items ?? [];
        if (pi.length !== ai.length) return null;
        let score = 1;
        for (let i = 0; i < pi.length; i++) {
          const s = this.matchDescPattern(pi[i], ai[i], bindings);
          if (s === null) return null;
          score += s;
        }
        return score;
      }
      case "future": {
        const so = this.matchDescPattern(p.of, a.of, bindings);
        if (so === null) return null;
        const st = this.matchDescPattern(p.throws, a.throws, bindings);
        return st === null ? null : 1 + so + st;
      }
      case "union": {
        const pm: any[] = p.members ?? [];
        const am: any[] = a.members ?? [];
        if (pm.length !== am.length) return null;
        const used = new Array<boolean>(am.length).fill(false);
        const search = (pi: number, cur: Map<number, any>): [number, Map<number, any>] | null => {
          if (pi === pm.length) return [1, cur];
          for (let ai = 0; ai < am.length; ai++) {
            if (used[ai]) continue;
            const next = new Map(cur);
            const s = this.matchDescPattern(pm[pi], am[ai], next);
            if (s === null) continue;
            used[ai] = true;
            const rest = search(pi + 1, next);
            used[ai] = false;
            if (rest !== null) return [s + rest[0], rest[1]];
          }
          return null;
        };
        const res = search(0, bindings);
        if (res === null) return null;
        bindings.clear();
        for (const [k, v] of res[1]) bindings.set(k, v);
        return res[0];
      }
      case "function": {
        const pf = p.params !== undefined ? p : p.signature;
        const af = a.params !== undefined ? a : a.signature;
        if (!pf || !af) return Boolean(pf) === Boolean(af) ? 1 : null;
        const pp: any[] = pf.params ?? [];
        const ap: any[] = af.params ?? [];
        if (pp.length !== ap.length) return null;
        let score = 1;
        for (let i = 0; i < pp.length; i++) {
          const s = this.matchDescPattern(pp[i], ap[i], bindings);
          if (s === null) return null;
          score += s;
        }
        const sr = this.matchDescPattern(pf.returns, af.returns, bindings);
        if (sr === null) return null;
        const st = this.matchDescPattern(pf.throws, af.throws, bindings);
        if (st === null) return null;
        return score + sr + st;
      }
      default:
        return 1;
    }
  }

  /** Resolve a concrete receiver handle's implemented-interface type arguments
   * for `ifaceQn`, directly or transitively through `requires`, preferring more
   * specific (non-TypeVar) impl patterns over generic ones. */
  resolveIfaceArgs(receiver: unknown, ifaceQn: string): any[] | undefined {
    const ref = unwrapRef(receiver);
    if (ref === undefined) return undefined;
    const targetQn = ifaceQn.startsWith("user.") ? ifaceQn.slice(5) : ifaceQn;
    let headQn: string | undefined;
    let concreteArgs: any[] = [];
    if (ref._kind === HANDLE_KIND_INSTANCE) {
      const td = ref._typeId !== null ? this.describe?.types?.[ref._typeId] : undefined;
      headQn = td?.qualified_name ?? this.descNominalQn(ref._descTy);
      concreteArgs = Array.isArray(ref._descTy?.args) ? ref._descTy.args : [];
    } else if (ref._kind === HANDLE_KIND_LIST) {
      headQn = "$list";
      concreteArgs = (ref as ListRef)._elemT !== undefined ? [(ref as ListRef)._elemT] : [];
    } else if (ref._kind === HANDLE_KIND_MAP) {
      headQn = "$map";
      const m = ref as MapRef;
      if (m._keyT !== undefined && m._valT !== undefined) concreteArgs = [m._keyT, m._valT];
    } else if (ref._kind === HANDLE_KIND_TUPLE) {
      headQn = "$tuple";
      concreteArgs = (ref as TupleRef)._itemsT ?? [];
    } else if (ref._kind === HANDLE_KIND_FUTURE) {
      headQn = "$future";
      const f = ref as FutureRef;
      if (f._okT !== undefined && f._errT !== undefined) concreteArgs = [f._okT, f._errT];
    }
    if (headQn === undefined) return undefined;
    const entries = this.impls.get(headQn);
    if (entries === undefined || entries.length === 0) return undefined;

    const directBest = new Map<string, { score: number; argsList: Map<string, any[]> }>();
    for (const [implIfaceQn, classPatterns, ifaceArgTemplates] of entries) {
      if (classPatterns.length !== concreteArgs.length) continue;
      const bindings = new Map<number, any>();
      let score = 0;
      let matched = true;
      for (let i = 0; i < classPatterns.length; i++) {
        const s = this.matchDescPattern(classPatterns[i], concreteArgs[i], bindings);
        if (s === null) {
          matched = false;
          break;
        }
        score += s;
      }
      if (!matched) continue;
      const resolvedArgs: any[] = [];
      let allResolved = true;
      for (const tmpl of ifaceArgTemplates) {
        const r = this.resolveDescTemplate(tmpl, bindings);
        if (r === undefined) {
          allResolved = false;
          break;
        }
        resolvedArgs.push(r);
      }
      if (!allResolved) continue;
      const argsKey = resolvedArgs.map((a) => this.ckey(a)).join("\u0000");
      const cur = directBest.get(implIfaceQn);
      if (cur === undefined || score > cur.score) {
        const argsList = new Map<string, any[]>();
        argsList.set(argsKey, resolvedArgs);
        directBest.set(implIfaceQn, { score, argsList });
      } else if (score === cur.score) {
        cur.argsList.set(argsKey, resolvedArgs);
      }
    }

    const directHit = directBest.get(targetQn);
    if (directHit !== undefined) {
      return directHit.argsList.size === 1 ? directHit.argsList.values().next().value : undefined;
    }

    const startNodes: [string, any[], number][] = [];
    for (const [implIfaceQn, { score, argsList }] of directBest) {
      for (const args of argsList.values()) {
        startNodes.push([implIfaceQn, args, score]);
      }
    }
    startNodes.sort((a, b) => b[2] - a[2]);

    let bestScore = -1;
    const found = new Map<string, any[]>();
    const visited = new Set<string>();
    const queue: [string, any[], number][] = [];
    for (const node of startNodes) {
      const k = `${node[0]}\u0000${node[1].map((a) => this.ckey(a)).join("\u0000")}`;
      if (visited.has(k)) continue;
      visited.add(k);
      queue.push(node);
    }
    while (queue.length > 0) {
      const [curQn, curArgs, score] = queue.shift()!;
      if (curQn === targetQn) {
        const argsKey = curArgs.map((a) => this.ckey(a)).join("\u0000");
        if (score > bestScore) {
          bestScore = score;
          found.clear();
          found.set(argsKey, curArgs);
        } else if (score === bestScore) {
          found.set(argsKey, curArgs);
        }
        continue;
      }
      const reqs = this.ifaceRequires.get(curQn);
      if (reqs === undefined) continue;
      const reqBindings = new Map<number, any>();
      for (let i = 0; i < curArgs.length; i++) reqBindings.set(i, curArgs[i]);
      for (const [reqQn, reqTemplates] of reqs) {
        const nextArgs: any[] = [];
        let ok = true;
        for (const tmpl of reqTemplates) {
          const r = this.resolveDescTemplate(tmpl, reqBindings);
          if (r === undefined) {
            ok = false;
            break;
          }
          nextArgs.push(r);
        }
        if (!ok) continue;
        const k = `${reqQn}\u0000${nextArgs.map((a) => this.ckey(a)).join("\u0000")}`;
        if (visited.has(k)) continue;
        visited.add(k);
        queue.push([reqQn, nextArgs, score]);
      }
    }
    return found.size === 1 ? found.values().next().value : undefined;
  }

  descMatches(expected: any, actual: any): boolean {
    if (expected === actual) return true;
    if (expected === null || expected === undefined || actual === null || actual === undefined) return true;
    if (
      expected.kind === "unknown" ||
      expected.kind === "interface" ||
      expected.kind === "alias" ||
      actual.kind === "alias"
    ) {
      return true;
    }
    if (expected.kind !== actual.kind) return false;
    switch (expected.kind) {
      case "class": {
        const eqId =
          expected.id !== undefined && actual.id !== undefined
            ? expected.id === actual.id
            : expected.qualified_name === actual.qualified_name;
        if (!eqId) return false;
        const eargs: any[] = expected.args ?? [];
        const aargs: any[] = actual.args ?? [];
        if (eargs.length === 0 && aargs.length === 0) return true;
        return eargs.length === aargs.length && eargs.every((a, i) => this.descMatches(a, aargs[i]));
      }
      case "enum": {
        const eqId =
          expected.id !== undefined && actual.id !== undefined
            ? expected.id === actual.id
            : expected.qualified_name === actual.qualified_name;
        return eqId && (expected.variant === undefined || actual.variant === undefined || expected.variant === actual.variant);
      }
      case "literal":
        return Boolean(expected.bigint) === Boolean(actual.bigint) && expected.value === actual.value;
      case "optional":
      case "list":
        return this.descMatches(expected.of, actual.of);
      case "map":
        return this.descMatches(expected.key, actual.key) && this.descMatches(expected.value, actual.value);
      case "tuple": {
        const ei: any[] = expected.items ?? [];
        const ai: any[] = actual.items ?? [];
        return ei.length === ai.length && ei.every((x, i) => this.descMatches(x, ai[i]));
      }
      case "future":
        return this.descMatches(expected.of, actual.of) && this.descMatches(expected.throws, actual.throws);
      case "union": {
        const em: any[] = expected.members ?? [];
        const am: any[] = actual.members ?? [];
        if (em.length !== am.length) return false;
        return em.every((m) => am.some((a) => this.descMatches(m, a)));
      }
      case "function": {
        const ef = expected.params !== undefined ? expected : expected.signature;
        const af = actual.params !== undefined ? actual : actual.signature;
        if (!ef || !af) return true;
        const ep: any[] = ef.params ?? [];
        const ap: any[] = af.params ?? [];
        return (
          ep.length === ap.length &&
          ep.every((p, i) => this.descMatches(p, ap[i])) &&
          this.descMatches(ef.returns, af.returns) &&
          this.descMatches(ef.throws, af.throws)
        );
      }
      default:
        return true;
    }
  }

  matchesRefType(t: any, v: unknown): boolean {
    const ref = unwrapRef(v);
    if (ref === undefined) return false;
    switch (t.kind) {
      case "class":
        if (ref._kind !== HANDLE_KIND_INSTANCE || ref._typeId !== t.id) return false;
        if (t.args?.length) {
          if (!ref._descTy?.args?.length) return false;
          return this.descMatches(t, ref._descTy);
        }
        return true;
      case "interface": {
        const hid = ref._requireLive();
        const rtid = ref._rtid ?? (ref._kind === HANDLE_KIND_INSTANCE && !ref._descTy?.args?.length ? ref._typeId : null);
        return this.handleIsType(hid, rtid, t);
      }
      case "list":
        return ref._kind === HANDLE_KIND_LIST && this.descMatches(t.of, (ref as ListRef)._elemT);
      case "map":
        return (
          ref._kind === HANDLE_KIND_MAP &&
          this.descMatches(t.key, (ref as MapRef)._keyT) &&
          this.descMatches(t.value, (ref as MapRef)._valT)
        );
      case "tuple": {
        if (ref._kind !== HANDLE_KIND_TUPLE) return false;
        const itemsT = (ref as TupleRef)._itemsT;
        if (itemsT === undefined) return true;
        const want = t.items ?? [];
        return itemsT.length === want.length && want.every((w: any, i: number) => this.descMatches(w, itemsT[i]));
      }
      case "future":
        return (
          ref._kind === HANDLE_KIND_FUTURE &&
          this.descMatches(t.of, (ref as FutureRef)._okT) &&
          this.descMatches(t.throws, (ref as FutureRef)._errT)
        );
      case "unknown":
      case "alias":
        return true;
      default:
        return false;
    }
  }

  private exactNativeMatch(m: any, v: any): boolean {
    switch (m.kind) {
      case "null":
        return v === null || v === undefined;
      case "bool":
        return typeof v === "boolean";
      case "int":
        return typeof v === "number" && Number.isInteger(v) && v >= -TWO63 && v < TWO63;
      case "float":
        return typeof v === "number" && !Number.isInteger(v);
      case "bigint":
        return typeof v === "bigint";
      case "string":
        return typeof v === "string";
      case "bytes":
        return v instanceof Uint8Array;
      case "class": {
        const td = this.describe.types[m.id];
        if (td?.kind === "opaque") {
          const cls = registry.handleClass.get(m.id) ?? hostType(td.qualified_name);
          return typeof cls === "function" && v instanceof cls;
        }
        return false;
      }
      case "enum": {
        const td = this.describe.types[m.id];
        return typeof v === "string" && (td.variants ?? []).includes(v);
      }
      case "literal":
        return m.bigint ? typeof v === "bigint" && String(v) === m.value : v === m.value;
      case "function":
        return typeof v === "function";
      case "host_value":
        return v instanceof HostValue;
      case "type":
        return v instanceof BamlType;
      default:
        return false;
    }
  }

  /** Allocates a BAML class instance (`baml_lib_alloc` or `baml_lib_alloc_typed`
   * for generic classes) from an initializer object passed to `new ClassName(init)`.
   * Field values must already be inline scalars/leaves or live `BamlRef` handles. */
  allocClass(ty: any, td: any, val: any): bigint {
    if (val === null || typeof val !== "object" || Array.isArray(val)) {
      throw new ArgError(`expected ${td.qualified_name} init object, got ${describeValue(val)}`);
    }
    const fields: any[] = td.fields ?? [];
    const libNames: string[] = fields.map((f: any) => f.name);
    const allowTypesKey = (td.type_params ?? 0) > 0;
    const keys = Object.keys(val).filter((k) => !(allowTypesKey && k === "$types"));
    const extra = keys.filter((k) => !libNames.includes(k));
    if (registry.bad.has(td.qualified_name) || extra.length > 0) {
      if (registry.bad.has(td.qualified_name)) {
        throw new ArgError(
          `${td.qualified_name} cannot be constructed: the library was built from another version of the program ` +
            `(fields [${libNames}] in the library, [${keys}] in this value)`,
        );
      }
      throw new ArgError(`${td.qualified_name} has no field \`${extra[0]}\``);
    }
    const targs: any[] | undefined = ty?.args?.length ? ty.args : undefined;
    const w = new Writer(64);
    beginArgs();
    try {
      w.u32(fields.length);
      for (const fd of fields) {
        const fty = targs !== undefined ? subst(fd.type, targs) : fd.type;
        const fv = own(val, fd.name);
        if (fv === undefined && fty.kind !== "optional" && fty.kind !== "null") {
          throw new ArgError(`${td.qualified_name} requires field \`${fd.name}\``);
        }
        try {
          this.encodeSlot(fv === undefined ? null : fv, fty, w);
        } catch (e) {
          atField(e, fd.name);
          throw e;
        }
      }
    } catch (e) {
      const f = takeArgs();
      this.abortFrame(f);
      throw e;
    }
    const frame = takeArgs();
    const bytes = Buffer.from(w.bytes());
    const outHandle = Buffer.alloc(8);
    try {
      let rc: number;
      if (targs === undefined) {
        rc = this.lib.alloc!(td.id, bytes, bytes.length, outHandle);
      } else {
        const tj = Buffer.from(JSON.stringify(ty), "utf8");
        rc = this.lib.allocTyped!(tj, tj.length, bytes, bytes.length, outHandle);
      }
      if (rc !== OK) this.raiseRc(rc);
      this.commitTokens(frame);
      this.finishFrame(frame);
      return readU64(outHandle, 0);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
    }
  }

  /** Allocates a container (`list`, `map`, `tuple`) via `baml_lib_alloc_typed`. */
  allocTypedContainer(ty: any, writeBody: (w: Writer) => void): bigint {
    const w = new Writer(64);
    beginArgs();
    try {
      writeBody(w);
    } catch (e) {
      const f = takeArgs();
      this.abortFrame(f);
      throw e;
    }
    const frame = takeArgs();
    const bytes = Buffer.from(w.bytes());
    const tj = Buffer.from(JSON.stringify(ty), "utf8");
    const outHandle = Buffer.alloc(8);
    try {
      const rc = this.lib.allocTyped!(tj, tj.length, bytes, bytes.length, outHandle);
      if (rc !== OK) this.raiseRc(rc);
      this.commitTokens(frame);
      this.finishFrame(frame);
      return readU64(outHandle, 0);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
    }
  }

  /** Encodes an untyped / `unknown` value into one flat Format v7 slot.
   * Strict handle-only: accepts inline scalars/leaves (`null`, `boolean`,
   * `number`, `string`, `Uint8Array`, `bigint`), live `BamlRef` handles,
   * opaque handles, `HostValue`, `BamlType`, and BAML closures. */
  private encodeAnySlot(val: unknown, w: Writer): void {
    if (val === null || val === undefined) {
      w.u8(SLOT_NULL);
      return;
    }
    switch (typeof val) {
      case "boolean":
        w.u8(SLOT_BOOL);
        w.u8(val ? 1 : 0);
        return;
      case "number":
        if (Number.isInteger(val) && val >= -TWO63 && val < TWO63) {
          w.u8(SLOT_INT);
          w.i64(val);
        } else {
          w.u8(SLOT_FLOAT);
          w.f64(val);
        }
        return;
      case "string":
        w.u8(SLOT_STRING);
        w.str(val);
        return;
      case "bigint":
        w.u8(SLOT_BIGINT);
        w.bigint(val);
        return;
    }
    if (val instanceof Uint8Array) {
      w.u8(SLOT_BYTES);
      w.bytesValue(val);
      return;
    }
    if (val instanceof BamlRef) {
      w.u8(SLOT_HANDLE);
      w.u64(val._live(val.constructor.name));
      return;
    }
    if (val instanceof BamlMedia) {
      const qn = mediaQnOf(val);
      const td = qn !== undefined ? this.describe.types.find((t: any) => t.qualified_name === qn) : undefined;
      if (td === undefined) throw new ArgError(`${val.constructor.name} is not listed by this native library`);
      this.encodeMediaSlot(td.id, val, w);
      return;
    }
    if (val instanceof HostValue) {
      hostValueBytes(val, w);
      return;
    }
    if (val instanceof BamlType) {
      w.u8(SLOT_TYPE);
      w.str(JSON.stringify(descOfToken(this, val)));
      return;
    }
    if (typeof val === "function") {
      const ref = owners.get(val);
      if (ref !== undefined && closureSpecs.has(val)) {
        w.u8(SLOT_HANDLE);
        w.u64(ref.live("this BAML closure"));
        return;
      }
      throw new ArgError("a function cannot cross as an untyped value (only where a function type is declared)");
    }
    const own0 = Object.getPrototypeOf(val);
    for (let proto = own0; proto !== null && proto !== Object.prototype; proto = Object.getPrototypeOf(proto)) {
      const ctor = Object.getOwnPropertyDescriptor(proto, "constructor")?.value;
      const htid = registry.handleTid.get(ctor);
      if (htid !== undefined) {
        const id = owners.get(val as object)?.live(describeValue(val));
        if (id === undefined) {
          throw new ArgError(`${describeValue(val)} crosses as a handle: only a value the library returned can be sent back`);
        }
        w.u8(SLOT_HANDLE);
        w.u64(id);
        return;
      }
    }
    throw new ArgError(
      `${describeValue(val)} cannot cross the boundary directly: construct a BamlRef / ListRef / MapRef / TupleRef handle`,
    );
  }

  private encodeMediaSlot(tid: number, val: BamlMedia, w: Writer): void {
    const cw = new Writer();
    cw.u32(5);
    this.encodeAnySlot(val._url, cw);
    this.encodeAnySlot(val._bytes, cw);
    this.encodeAnySlot(val._base64, cw);
    this.encodeAnySlot(val._mime_type, cw);
    this.encodeAnySlot(val._name, cw);
    const raw = Buffer.from(cw.bytes());
    const outHandle = Buffer.alloc(8);
    const rc = this.lib.alloc!(tid, raw, raw.length, outHandle);
    if (rc !== OK) this.raiseRc(rc);
    const hid = readU64(outHandle, 0);
    const ref = new HandleRef(hid, this);
    w.u8(SLOT_HANDLE);
    w.u64(ref.live(val.constructor.name));
    ref.close();
  }

  /** Encodes `val` against describe type `ty` into one flat Format v7 slot.
   * Strict handle-only: inline values (`null`, `boolean`, `number`, `string`,
   * `Uint8Array`, `bigint`, `enum`, `HostValue`, `BamlType`, host functions)
   * cross inline; composite types (`class`, `list`, `map`, `tuple`, `future`)
   * require existing live `BamlRef` handles. */
  encodeSlot(val: unknown, ty: any, w: Writer): void {
    const unwrapped = unwrapRef(val);
    if (unwrapped !== undefined) val = unwrapped;
    if (ty === null || ty === undefined || ty.kind === "unknown" || ty.kind === "erased") {
      this.encodeAnySlot(val, w);
      return;
    }
    if (ty.kind === "alias") {
      if (ty.qualified_name === "baml.json.json") checkJson(val);
      this.encodeAnySlot(val, w);
      return;
    }
    switch (ty.kind) {
      case "optional":
        if (val === null || val === undefined) {
          w.u8(SLOT_NULL);
          return;
        }
        this.encodeSlot(val, ty.of, w);
        return;
      case "null":
      case "never":
        if (val !== null && val !== undefined) throw new ArgError(`expected ${ty.kind}, got ${describeValue(val)}`);
        w.u8(SLOT_NULL);
        return;
      case "bool":
        w.u8(SLOT_BOOL);
        w.bool(val);
        return;
      case "int":
        w.u8(SLOT_INT);
        w.i64(val);
        return;
      case "float":
        w.u8(SLOT_FLOAT);
        w.f64(val);
        return;
      case "string":
        if (typeof val !== "string") {
          throw new ArgError(`expected string, got ${describeValue(val)}`);
        }
        w.u8(SLOT_STRING);
        w.str(val);
        return;
      case "bytes":
        if (!(val instanceof Uint8Array)) {
          throw new ArgError(`expected Uint8Array, got ${describeValue(val)}`);
        }
        w.u8(SLOT_BYTES);
        w.bytesValue(val);
        return;
      case "bigint":
        if (typeof val !== "bigint") {
          throw new ArgError(`expected bigint, got ${describeValue(val)}`);
        }
        w.u8(SLOT_BIGINT);
        w.bigint(val);
        return;
      case "literal":
        if (ty.bigint) {
          if (typeof val !== "bigint" || String(val) !== ty.value) {
            throw new ArgError(`expected ${ty.value}n, got ${describeValue(val)}`);
          }
          w.u8(SLOT_BIGINT);
          w.bigint(val);
          return;
        }
        if (ty.int64 && typeof ty.value === "bigint") {
          if (
            !(
              (typeof val === "bigint" && val === ty.value) ||
              (typeof val === "number" && Number.isInteger(val) && BigInt(val) === ty.value)
            )
          ) {
            throw new ArgError(`expected ${ty.value}, got ${describeValue(val)}`);
          }
          w.u8(SLOT_INT);
          w.i64(val);
          return;
        }
        if (typeof ty.value === "string") {
          if (val !== ty.value) throw new ArgError(`expected ${JSON.stringify(ty.value)}, got ${describeValue(val)}`);
          w.u8(SLOT_STRING);
          w.str(val);
          return;
        }
        if (typeof ty.value === "boolean") {
          if (val !== ty.value) throw new ArgError(`expected ${ty.value}, got ${describeValue(val)}`);
          w.u8(SLOT_BOOL);
          w.bool(val);
          return;
        }
        if (typeof ty.value === "number") {
          if (!(val === ty.value || (typeof val === "bigint" && val === BigInt(ty.value)))) {
            throw new ArgError(`expected ${ty.value}, got ${describeValue(val)}`);
          }
          if (Number.isInteger(ty.value)) {
            w.u8(SLOT_INT);
            w.i64(val);
          } else {
            w.u8(SLOT_FLOAT);
            w.f64(val);
          }
          return;
        }
        throw new ArgError(`expected ${JSON.stringify(ty.value)}, got ${describeValue(val)}`);
      case "enum": {
        if (ty.id === undefined || ty.id === null) {
          if (typeof val !== "string" || (ty.variantName !== undefined && val !== ty.variantName)) {
            throw new ArgError(`${describeValue(val)} is not a variant of ${ty.qualified_name ?? "enum"}`);
          }
          w.u8(SLOT_UNLISTED_ENUM);
          w.str(ty.qualified_name ?? "");
          w.str(val);
          return;
        }
        const vt = this.describe.types[ty.id];
        const idx = (vt.variants ?? []).indexOf(val);
        if (idx < 0 || (ty.variant !== undefined && idx !== ty.variant) || (ty.variantName !== undefined && val !== ty.variantName)) {
          throw new ArgError(`${describeValue(val)} is not a variant of ${vt.qualified_name}`);
        }
        w.u8(SLOT_ENUM);
        w.u32(ty.id);
        w.u32(idx);
        return;
      }
      case "host_value":
        hostValueBytes(val, w);
        return;
      case "type":
        w.u8(SLOT_TYPE);
        w.str(JSON.stringify(descOfToken(this, val)));
        return;
      case "future":
        if (!(val instanceof FutureRef)) throw new ArgError(`expected FutureRef, got ${describeValue(val)}`);
        w.u8(SLOT_HANDLE);
        w.u64(val._live("FutureRef"));
        return;
      case "function": {
        if (typeof val !== "function") throw new ArgError(`expected a function, got ${describeValue(val)}`);
        const ref = owners.get(val);
        if (ref !== undefined && closureSpecs.has(val)) {
          w.u8(SLOT_HANDLE);
          w.u64(ref.live("this BAML closure"));
          return;
        }
        const full = ty.params !== undefined ? ty : ty.signature ? { kind: "function", ...ty.signature } : ty;
        const id = nextHostFn++;
        this.hostFns.set(id, {
          fn: val as (...a: unknown[]) => unknown,
          desc: full,
          resource: null,
          name: (val as any).name || "anonymous",
        });
        currentFrame()?.hostFns.push(id);
        w.u8(SLOT_HOST_FUNCTION);
        w.u64(id);
        return;
      }
      case "interface": {
        if (!(val instanceof BamlRef)) {
          throw new ArgError(`expected interface ${ty.qualified_name ?? ""}, got ${describeValue(val)}`);
        }
        if (!this.matchesRefType(ty, val)) {
          throw new ArgError(
            `expected ${ty.qualified_name ?? "interface"}, got ${describeValue(val)}`,
          );
        }
        w.u8(SLOT_HANDLE);
        w.u64(val._live(ty.qualified_name ?? val.constructor.name));
        return;
      }
      case "class": {
        const td = this.describe.types[ty.id];
        const mediaCls = MEDIA_BY_QN[td.qualified_name];
        if (mediaCls !== undefined) {
          if (!(val instanceof mediaCls)) {
            throw new ArgError(`expected ${td.qualified_name}, got ${describeValue(val)}`);
          }
          this.encodeMediaSlot(ty.id, val, w);
          return;
        }
        if (td.kind === "opaque") {
          const cls = registry.handleClass.get(ty.id) ?? hostType(td.qualified_name);
          const hid = cls !== undefined ? handleOf(val, cls, td.qualified_name) : owners.get(val as object)?.live(td.qualified_name);
          if (hid === undefined) throw new ArgError(`${td.qualified_name} crosses as a handle`);
          w.u8(SLOT_HANDLE);
          w.u64(hid);
          return;
        }
        if (!(val instanceof BamlRef) || val._kind !== HANDLE_KIND_INSTANCE || val._typeId !== ty.id) {
          throw new ArgError(`expected ${td.qualified_name}, got ${describeValue(val)}`);
        }
        if (ty.args?.length && (!val._descTy?.args?.length || !this.descMatches(ty, val._descTy))) {
          throw new ArgError(`expected ${td.qualified_name} with matching type arguments, got ${describeValue(val)}`);
        }
        w.u8(SLOT_HANDLE);
        w.u64(val._live(td.qualified_name));
        return;
      }
      case "list": {
        if (!(val instanceof ListRef) || !this.matchesRefType(ty, val)) {
          throw new ArgError(`expected ListRef, got ${describeValue(val)}`);
        }
        w.u8(SLOT_HANDLE);
        w.u64(val._live("ListRef"));
        return;
      }
      case "map": {
        if (!(val instanceof MapRef) || !this.matchesRefType(ty, val)) {
          throw new ArgError(`expected MapRef, got ${describeValue(val)}`);
        }
        w.u8(SLOT_HANDLE);
        w.u64(val._live("MapRef"));
        return;
      }
      case "tuple": {
        if (!(val instanceof TupleRef) || !this.matchesRefType(ty, val)) {
          throw new ArgError(`expected TupleRef, got ${describeValue(val)}`);
        }
        w.u8(SLOT_HANDLE);
        w.u64(val._live("TupleRef"));
        return;
      }
      case "union": {
        const members: any[] = ty.members ?? [];
        if (val instanceof BamlRef) {
          for (const ifacePass of [false, true]) {
            for (let i = 0; i < members.length; i++) {
              const isIface = members[i]?.kind === "interface";
              if (isIface !== ifacePass) continue;
              if (this.matchesRefType(members[i], val)) {
                w.u8(SLOT_HANDLE);
                w.u64(val._live(val.constructor.name));
                return;
              }
            }
          }
          throw new ArgError(`handle ${describeValue(val)} does not match any union member`);
        }
        let firstErr: ArgError | null = null;
        for (const exactOnly of [true, false]) {
          for (const m of members) {
            if (exactOnly && !this.exactNativeMatch(m, val)) continue;
            const mark = markArgs();
            const p0 = w.p;
            try {
              this.encodeSlot(val, m, w);
              return;
            } catch (e) {
              w.p = p0;
              rollbackArgs(mark);
              if (!(e instanceof ArgError)) throw e;
              if (firstErr === null) firstErr = e;
            }
          }
        }
        throw new ArgError(
          `${describeValue(val)} does not match any union member${firstErr !== null ? `: ${firstErr.message}` : ""}`,
        );
      }
      default:
        this.encodeAnySlot(val, w);
    }
  }

  /** Encodes export call arguments (`u32 count` + `count` flat slots). */
  encodeCallArgs(fqn: string, params: any[], values: readonly unknown[], w: Writer): void {
    w.u32(params.length);
    for (let i = 0; i < params.length; i++) {
      const p = params[i];
      const v = values[i];
      if (v === undefined) {
        if (p.has_default) {
          w.u8(SLOT_OMITTED);
        } else if (p.type.kind === "optional" || p.type.kind === "null" || p.type.kind === "unknown") {
          w.u8(SLOT_NULL);
        } else {
          w.u8(SLOT_OMITTED);
        }
        continue;
      }
      try {
        this.encodeSlot(v, p.type, w);
      } catch (e) {
        if (e instanceof ReleasedHandleError) throw e;
        throw badArgument(fqn, e, p.name);
      }
    }
  }

  // -- Calls ------------------------------------------------------------------

  unavailable(fi: number, fqn: string): never {
    throw new NativeUnavailableError(`\`${fqn}\` is not available on the native back end: ${this.why[fi]}`);
  }

  private fid(fi: number, fqn: string): number {
    if (this.broken !== null) throw new Error(`the BAML library cannot be used: ${this.broken}`);
    const fid = this.fids[fi];
    if (fid < 0) this.unavailable(fi, fqn);
    return fid;
  }

  decoding = 0;

  callSyncRef(fi: number, args: Uint8Array, ctl: Controls | null, fqn: string): unknown {
    const frame = takeArgs();
    let fid: number;
    try {
      fid = this.fid(fi, fqn);
    } catch (e) {
      this.abortFrame(frame);
      throw e;
    }
    const r = this.runSync(TARGET_EXPORT, fid, args, frame, ctl, fqn, this.throwsByFid.get(fid));
    const retType = this.funcRetTypes[fi];
    this.decoding++;
    try {
      return this.decodeSlot(r, retType);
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
    const retType = this.funcRetTypes[fi];
    return this.runAsync(TARGET_EXPORT, fid, args, frame, ctl, fqn, retType, this.throwsByFid.get(fid));
  }

  async awaitFuture(fref: FutureRef<any>, timeoutMs = 0): Promise<unknown> {
    if (this.broken !== null) throw new Error(`the BAML library cannot be used: ${this.broken}`);
    const awaitFn = this.lib.futureAwait;
    if (awaitFn === undefined) throw new NativeUnavailableError("baml_lib_future_await is not available in this library");
    const hid = fref._requireLive();
    const outCall = Buffer.alloc(8);
    const frame: ArgFrame = { hostFns: [], pins: [fref._ref], tokens: [] };
    fref._ref.pins += 1;
    const rc = awaitFn(hid, 0, BigInt(Math.max(0, Math.trunc(timeoutMs))), outCall);
    if (rc !== OK) {
      this.abortFrame(frame);
      this.raiseRc(rc, hid);
    }
    const cid = Number(readU64(outCall, 0));
    const okT = fref._okT;
    const errT = fref._errT;
    const resource = new AsyncResource("BamlFutureAwait");
    const done = new Promise<[number, Buffer]>((resolve, reject) => {
      this.running.set(cid, {
        waiter: { resolve, reject },
        frame,
        resource,
        retType: okT,
        throwsType: errT,
      });
    });
    this.watch();
    const [status, data] = await done;
    if (status !== RETURNED) this.throwCall(status, data, "Future.await", null, true, errT);
    return this.decodeSlot(new Reader(data), okT);
  }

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

  runSync(
    kind: number,
    target: number | bigint,
    args: Uint8Array,
    frame: ArgFrame,
    ctl: Controls | null,
    fqn: string,
    throwsType: any = null,
  ): Reader {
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
    if (ctl !== null && ctl.signal !== null && ABORTED.call(ctl.signal)) {
      this.abortFrame(frame);
      throw abortError(fqn, "aborted before the call started");
    }
    const timeoutMs = remaining(ctl);
    if (timeoutMs === 0) {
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
          const key = hostCall ? readU64(res, 24) : readU64(res, 0);
          const rc2 = this.lib.take(key as any, data, n, null);
          if (rc2 !== OK) throw new Error(`baml_lib_take failed (${rc2})`);
        } else {
          throw new Error(`baml_lib_call_sync failed (${rc})`);
        }
        if (!hostCall) break;
        const replyId = readU64(res, 24);
        const err = refusal ?? sdkPanic(`VM internal error: bridge failure: ${SYNC_RETAINED_CALLBACK}`);
        refusal = err;
        let answer: Answer;
        try {
          answer = hostErrorBytes(this, err);
        } catch (e) {
          answer = lastResortAnswer(e);
        }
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

  async runAsync(
    kind: number,
    target: number | bigint,
    args: Uint8Array,
    frame: ArgFrame,
    ctl: Controls | null,
    fqn: string,
    retType: any = undefined,
    throwsType: any = null,
  ): Promise<unknown> {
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
      cid = this.lib.call(kind, target, args, args.length, timeoutMs ?? 0);
      if (cid === 0) {
        this.abortFrame(frame);
        reject(new Error("the BAML library did not start the call (baml_lib_call returned 0: the library is not initialized, or the argument buffer was invalid)"));
        return;
      }
      this.commitTokens(frame);
      this.endFrame(frame);
      const resource = new AsyncResource("BamlCall");
      for (const id of frame.hostFns) {
        const h = this.hostFns.get(id);
        if (h !== undefined) h.resource = resource;
      }
      this.running.set(cid, { waiter: { resolve, reject }, retType, throwsType, resource, frame });
      this.watch();
      if (signal !== null) {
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
      return this.decodeSlot(new Reader(data), retType);
    } finally {
      if (onAbort !== null) signal!.removeEventListener("abort", onAbort);
    }
  }

  private abandon(cid: number): boolean {
    const r = this.running.get(cid);
    if (r === undefined || r.waiter === null) return false;
    r.waiter = null;
    this.lib.cancel(cid);
    this.unwatchIfIdle();
    return true;
  }

  // -- Argument frames -------------------------------------------------------

  abortFrame(f: ArgFrame): void {
    for (const id of f.hostFns) this.hostFns.delete(id);
    if (f.hostFns.length > 0) this.updateRef();
    for (const t of f.tokens) if (!this.hostValues.has(t)) pendingTokenValues.delete(t);
    f.hostFns.length = 0;
    this.finishFrame(f);
    f.tokens.length = 0;
  }

  endFrame(f: ArgFrame): void {
    for (const ref of f.pins) ref.unpin();
    f.pins.length = 0;
  }

  finishFrame(f: ArgFrame): void {
    this.endFrame(f);
    for (const ref of f.keep ?? []) ref.unpin();
    if (f.keep !== undefined) f.keep.length = 0;
  }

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

  // -- Event pump ------------------------------------------------------------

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

  private updateRef(): void {
    if (this.socket === null) return;
    if (this.waiting() > 0) this.socket.ref();
    else this.socket.unref();
  }

  private waiting(): number {
    let n = 0;
    for (const r of this.running.values()) if (r.waiter !== null) n++;
    return n;
  }

  private unwatchIfIdle(): void {
    this.updateRef();
  }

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
      try {
        this.handleEvent(kind, cid, n);
      } catch (e) {
        console.error("BAML native SDK: an event of the library could not be handled:", e);
      }
    }
  }

  private handleEvent(kind: number, cid: number, n: number): void {
    const ev = this.ev;
    switch (kind) {
      case EVENT_FINISHED: {
        const r = this.running.get(cid);
        if (r === undefined) return;
        this.running.delete(cid);
        this.finishFrame(r.frame);
        const result: [number, Buffer] = [ev.readUInt32LE(12), Buffer.from(this.evbuf.subarray(0, n))];
        if (r.waiter !== null) r.waiter.resolve(result);
        else this.dropLate(result);
        return;
      }
      case EVENT_HOST_CALL:
        this.onHostCall(cid, readU64(ev, 24), Number(readU64(ev, 32)), Buffer.from(this.evbuf.subarray(0, n)));
        return;
      case EVENT_HOST_FN_DROPPED: {
        const id = Number(readU64(ev, 32));
        this.hostFns.delete(id);
        if (this.hostFns.size === 0) this.updateRef();
        return;
      }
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
  }

  /** Releases any handle returned by an abandoned async call immediately. */
  private dropLate([status, data]: [number, Buffer]): void {
    if ((status === RETURNED || status === THREW) && data.length >= 14 && data[0] === SLOT_REF_HANDLE) {
      if (this.broken === null) this.lib.release(readU64(data, 1));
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
      if (verb === 1) return;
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

  // -- Host calls ------------------------------------------------------------

  private onHostCall(cid: number, reply: bigint, hid: number, data: Buffer): void {
    const h = this.hostFns.get(hid);
    let replied = false;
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
      if (rc === OK) for (const t of a.tokens) this.countToken(t);
      else for (const t of a.tokens) pendingTokenValues.delete(t);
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
        args = this.hostArgs(data, h.desc);
      } catch (e) {
        send(() => errorAnswer(this, h, e));
        return;
      }
      let result: unknown;
      try {
        result = callHostFn(this, h, args);
      } catch (e) {
        send(() => errorAnswer(this, h, e));
        return;
      }
      let thenable: boolean;
      try {
        thenable = isPromiseLike(result);
      } catch (e) {
        send(() => errorAnswer(this, h, e));
        return;
      }
      if (thenable) {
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
    const child = () => {
      execution = new AsyncResource("BamlHostCallback");
      return execution.runInAsyncScope(run);
    };
    try {
      if (resource !== null) resource.runInAsyncScope(child);
      else child();
    } catch (e) {
      send(() => lastResortAnswer(e));
    }
  }

  private hostArgs(data: Buffer, described: any): unknown[] {
    const r = new Reader(data);
    const n = r.u32();
    const out: unknown[] = new Array(n);
    for (let i = 0; i < n; i++) {
      out[i] = this.decodeSlot(r, described?.params?.[i]);
    }
    return out;
  }

  // -- Statuses --------------------------------------------------------------

  throwCall(
    status: number,
    data: Buffer,
    fqn: string,
    ctl: Controls | null,
    asynchronous: boolean,
    throwsType: any = null,
  ): never {
    if (status === THREW) {
      const value = this.decodeSlot(new Reader(data), throwsType);
      const original = hostErrorOf(this, value);
      if (original !== NONE) throw original;
      const className = classNameOf(value);
      throw new BamlError(`${className ?? typeof value}: ${describeThrown(value)}`, { value, className });
    }
    if (status === TIMED_OUT) throw timeoutError(fqn, ctl?.timeoutMs ?? 0);
    this.throwStatus(status, data, fqn, asynchronous || (status === CANCELLED && (ctl?.cancel ?? null) !== null));
  }

  private throwStatus(status: number, data: Buffer, fqn: string, asynchronous = false): never {
    switch (status) {
      case PANICKED: {
        const r = new Reader(data);
        const value = this.decodeSlot(r, undefined);
        const className = classNameOf(value);
        const panic = new BamlPanic(`${className ?? "panic"}: ${describeThrown(value)}`, { value, className });
        panicBytes.set(panic, Buffer.from(data.subarray(0, r.p)));
        throw panic;
      }
      case CANCELLED:
      case TIMED_OUT:
        throw asynchronous || status === TIMED_OUT
          ? abortError(fqn, status === CANCELLED ? "cancelled" : "timed out")
          : new BamlCancelledError(`${fqn}: cancelled`, { value: cancelledValue(`${fqn}: cancelled`), className: CANCELLED_CLASS });
      case EXITED: {
        const code = new Reader(data).i64();
        process.exit(code >= -2147483648 && code <= 2147483647 ? code : 1);
      }
      case REFUSED: {
        const msg = data.toString("utf8");
        if (/^missing required argument `/.test(msg)) {
          throw new BamlInvalidArgumentError(`${fqn}: ${msg}`, { value: msg, className: "baml.errors.InvalidArgument" });
        }
        if (/was not issued with (?:this parameter's|the) exact type|does not match expected type/.test(msg)) {
          throw new BamlError(`baml.errors.TypeMismatch: ${fqn}: ${msg}`, { value: msg, className: "baml.errors.TypeMismatch" });
        }
        throw new BamlRefusedError(`${fqn}: ${msg}`, { value: msg });
      }
    }
    throw new Error(`${fqn}: unknown call status ${status}`);
  }
}

// ---------------------------------------------------------------------------
// Host functions: answers (Format v7 flat slots)
// ---------------------------------------------------------------------------

type Answer = { status: number; bytes: Uint8Array; tokens: bigint[]; pins?: any[] };

function readU64(b: Buffer, at: number): bigint {
  return (BigInt(b.readUInt32LE(at + 4)) << BigInt(32)) | BigInt(b.readUInt32LE(at));
}

function isPromiseLike(v: unknown): v is PromiseLike<unknown> {
  return v !== null && (typeof v === "object" || typeof v === "function") && typeof (v as any).then === "function";
}

function withReplyFrame(
  write: (w: Writer) => void,
): { bytes: Uint8Array; tokens: bigint[]; pins: any[] } {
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

function valueAnswer(st: State, h: HostFn, value: unknown): Answer {
  const violation = (why: string) =>
    panicAnswer(
      new NativeObject("baml.panics.HostContractViolation", {
        message: `the callable's return value does not inhabit its declared type: callback ${h.name} returned ${describeValue(value)}${why}`,
        class_name: null,
        language: null,
      }),
    );
  const declared = h.desc?.returns;
  const base = declared?.kind === "optional" ? declared.of : declared;
  if (typeof value === "number" && (base?.kind === "bigint" || (base?.kind === "literal" && base.bigint))) {
    return violation(": expected bigint, found number");
  }
  let why = "";
  try {
    const a = withReplyFrame((w) => st.encodeSlot(value, declared, w));
    return { status: REPLY_RETURNED, ...a };
  } catch (e) {
    why = e instanceof ArgError ? `: ${e.message}` : "";
  }
  try {
    const a = withReplyFrame((w) => st.encodeSlot(value, { kind: "unknown" }, w));
    return { status: REPLY_RETURNED, ...a };
  } catch {
    // No BAML value at all: report contract violation directly.
  }
  return violation(why);
}

function sdkPanic(message: string): BamlPanic {
  const className = "baml.panics.SdkPanic";
  return new BamlPanic(`${className}: ${message}`, { value: instanceByName(className, { message }), className });
}

function lastResortAnswer(e: unknown): Answer {
  const w = new Writer(128);
  w.u8(SLOT_STRING);
  let why = "unprintable";
  try {
    why = String(e instanceof Error ? e.message : e).replace(/[^\x20-\x7e]/g, "?");
  } catch {
    // keep "unprintable"
  }
  w.str(`the BAML SDK could not build the reply of a host call: ${why}`);
  return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: [] };
}

function writeLeafSlot(w: Writer, v: unknown): void {
  if (v === null || v === undefined) {
    w.u8(SLOT_NULL);
  } else if (typeof v === "boolean") {
    w.u8(SLOT_BOOL);
    w.u8(v ? 1 : 0);
  } else if (typeof v === "number") {
    if (Number.isInteger(v) && v >= -TWO63 && v < TWO63) {
      w.u8(SLOT_INT);
      w.i64(v);
    } else {
      w.u8(SLOT_FLOAT);
      w.f64(v);
    }
  } else if (typeof v === "bigint") {
    w.u8(SLOT_BIGINT);
    w.bigint(v);
  } else if (v instanceof Uint8Array) {
    w.u8(SLOT_BYTES);
    w.bytesValue(v);
  } else {
    w.u8(SLOT_STRING);
    w.str(safeStringify(v));
  }
}

function panicAnswer(value: unknown): Answer {
  try {
    if (typeof value === "string") {
      const w = new Writer(64);
      w.u8(SLOT_STRING);
      w.str(value);
      return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: [] };
    }
    if (value instanceof BamlRef) {
      const w = new Writer(16);
      beginArgs();
      try {
        w.u8(SLOT_HANDLE);
        w.u64(value._live(value.constructor.name));
      } catch (e) {
        abortArgs();
        throw e;
      }
      const f = takeArgs();
      return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: f.tokens, pins: f.pins };
    }
    if (value instanceof NativeObject) {
      const keys = Object.keys(value.fields);
      const w = new Writer(128);
      w.u8(SLOT_PANIC_RECORD);
      w.str(value.className);
      w.u32(keys.length);
      for (const k of keys) {
        w.str(k);
        writeLeafSlot(w, value.fields[k]);
      }
      return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: [] };
    }
    const qn = classNameOf(value);
    if (qn !== undefined && value !== null && typeof value === "object") {
      const td = describedType(qn);
      const fnames: string[] = td?.fields ? td.fields.map((f: any) => f.name) : Object.keys(value as object);
      const w = new Writer(128);
      w.u8(SLOT_PANIC_RECORD);
      w.str(qn);
      w.u32(fnames.length);
      for (const k of fnames) {
        w.str(k);
        writeLeafSlot(w, own(value, k) ?? null);
      }
      return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: [] };
    }
  } catch {
    // fall through to string panic
  }
  const w = new Writer(64);
  w.u8(SLOT_STRING);
  w.str(safeStringify(describeThrown(value)));
  return { status: REPLY_PANIC, bytes: Buffer.from(w.bytes()), tokens: [] };
}

function errorAnswer(st: State, h: HostFn, err: unknown): Answer {
  if (err instanceof BamlPanic) {
    const raw = panicBytes.get(err);
    if (raw !== undefined) return { status: REPLY_PANIC, bytes: raw, tokens: [] };
    return panicAnswer(err.value !== null && err.value !== undefined ? err.value : err.message);
  }
  if (err instanceof BamlError && err.value !== null && err.value !== undefined) {
    const declaredThrows = h.desc?.throws;
    const targets =
      declaredThrows !== undefined && declaredThrows !== null && declaredThrows.kind !== "never"
        ? [declaredThrows, { kind: "unknown" }]
        : [{ kind: "unknown" }];
    for (const ty of targets) {
      try {
        const a = withReplyFrame((w) => st.encodeSlot(err.value, ty, w));
        return { status: REPLY_THREW, ...a };
      } catch {
        // try fallback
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

/** Format v7 `REPLY_HOST_ERROR`: `u32 field_count` + `field_count` flat slots
 * for `baml.errors.HostCallable`. */
function hostErrorBytes(st: State, err: unknown): Answer {
  let d: { className: string; message: string; stack: string | undefined };
  try {
    d = describeError(err);
  } catch (e) {
    return panicAnswer(
      new NativeObject("baml.panics.SdkPanic", {
        message: `VM internal error: bridge failure: host callable dispatch failed and the error could not be reported: ${safeStringify(e)}`,
      }),
    );
  }
  const wf = (x: string) =>
    typeof (x as any).toWellFormed === "function" ? (x as any).toWellFormed() : x.replace(/[\ud800-\udfff]/g, "\ufffd");
  const className = wf(d.className);
  const message = wf(d.message);
  const stack = d.stack === undefined ? undefined : wf(d.stack);
  const token = newToken(err);
  const td = describedType("baml.errors.HostCallable");
  const fieldNames: string[] = td?.fields?.length
    ? td.fields.map((f: any) => f.name)
    : ["message", "class_name", "language", "traceback", "_handle"];
  const w = new Writer(256);
  w.u32(fieldNames.length);
  for (const name of fieldNames) {
    if (name === "message") {
      w.u8(SLOT_STRING);
      w.str(message);
    } else if (name === "class_name") {
      w.u8(SLOT_STRING);
      w.str(className);
    } else if (name === "language") {
      w.u8(SLOT_STRING);
      w.str("nodejs");
    } else if (name === "traceback") {
      if (stack === undefined) w.u8(SLOT_NULL);
      else {
        w.u8(SLOT_STRING);
        w.str(stack);
      }
    } else if (name === "_handle") {
      w.u8(SLOT_HOST_VALUE);
      w.u64(token);
    } else {
      w.u8(SLOT_NULL);
    }
  }
  return { status: REPLY_HOST_ERROR, bytes: Buffer.from(w.bytes()), tokens: [token] };
}

function safeStringify(v: unknown): string {
  try {
    return String(v);
  } catch {
    return "<unstringifiable error>";
  }
}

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
const panicBytes = new WeakMap<object, Buffer>();

function hostErrorOf(st: State, value: unknown): unknown {
  if (classNameOf(value) !== "baml.errors.HostCallable") return NONE;
  let handle: unknown;
  if (value instanceof NativeObject) {
    handle = value.fields._handle;
  } else if (value instanceof BamlRef) {
    const tid = value._typeId;
    if (tid !== null && tid < st.describe.types.length) {
      const fields: any[] = st.describe.types[tid]?.fields ?? [];
      const idx = fields.findIndex((f: any) => f.name === "_handle");
      if (idx >= 0) {
        const bytes = st.runStaged(
          (out, cap, outLen, outTake) => st.lib.fieldGet!(value._hid, tid, idx, out, cap, outLen, outTake),
          value._hid,
        );
        handle = st.decodeSlot(new Reader(bytes), fields[idx].type);
      }
    }
  } else {
    handle = (value as any)?._handle;
  }
  if (!(handle instanceof HostValue)) return NONE;
  const e = st.hostValues.get(handle.token);
  if (e === undefined || e[0] === undefined) return NONE;
  if (value instanceof BamlRef) value.release();
  return e[0];
}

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

function abortError(fqn: string, message: string): BamlAbortError {
  return new BamlAbortError(`${fqn}: ${message}`, {
    reason: new BamlCancelledError(`${fqn}: cancelled`, { value: cancelledValue(`${fqn}: ${message}`), className: CANCELLED_CLASS }),
  });
}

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

function describeThrown(value: unknown): string {
  if (value instanceof BamlRef) {
    try {
      if ("message" in value) {
        const msg = (value as Record<string, unknown>).message;
        if (typeof msg === "string") return msg;
      }
      return value.repr();
    } catch {
      return String(value);
    }
  }
  try {
    return typeof value === "string" ? value : (JSON.stringify(value, (_k, v) => (typeof v === "bigint" ? `${v}n` : v)) ?? String(value));
  } catch {
    return String(value);
  }
}

// ---------------------------------------------------------------------------
// Handles: values the library holds for the host
// ---------------------------------------------------------------------------

class HandleRef {
  pins = 0;
  closed = false;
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

const owners = new WeakMap<object, HandleRef>();
const closureSpecs = new WeakMap<object, any>();
const finalizer = new FinalizationRegistry<HandleRef>((ref) => ref.close());
const liveHandles = new WeakMap<State, Map<bigint, WeakRef<object>>>();

function own_(o: object, id: bigint): void {
  const ref = new HandleRef(id, state!);
  owners.set(o, ref);
  finalizer.register(o, ref, ref);
  let live = liveHandles.get(state!);
  if (live === undefined) liveHandles.set(state!, (live = new Map()));
  live.set(id, new WeakRef(o));
}

function liveOwner(id: bigint): any {
  const o = state === null ? undefined : liveHandles.get(state)?.get(id)?.deref();
  if (o === undefined) return undefined;
  const ref = owners.get(o);
  if (ref === undefined || ref.closed) return undefined;
  if (state !== null && state.broken === null) state.lib.release(id);
  return o;
}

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

export function handleOf(v: unknown, cls: any, what: string): bigint {
  const ref = v !== null && (typeof v === "object" || typeof v === "function") ? owners.get(v as object) : undefined;
  if (!(v instanceof cls) || ref === undefined) {
    throw new ArgError(
      `${what} crosses as a handle with the native back end: only an instance BAML returned can be sent, not ${v instanceof cls ? "one built in JS" : describeValue(v)}`,
    );
  }
  return ref.live(`this ${what}`);
}

class NativeHandle {
  constructor(readonly kind: number) {}
}

export function release(v: unknown): void {
  if (v instanceof BamlRef || v instanceof BamlWeakRef) {
    v.release();
    return;
  }
  if (v !== null && (typeof v === "object" || typeof v === "function")) owners.get(v as object)?.close();
}

// ---------------------------------------------------------------------------
// Function values (BAML closures)
// ---------------------------------------------------------------------------

let nextHostFn = 1;

function callHostFn(st: State, h: HostFn, args: unknown[]): unknown {
  const layout: readonly [string, boolean][] | undefined = h.desc?.paramMeta?.some((p: any) => p.optional)
    ? (h.desc.paramMeta as Array<{ name: string; optional: boolean }>).map((p): [string, boolean] => [p.name, p.optional])
    : h.desc !== null && h.desc !== undefined
      ? registry.fnParamLayout[st.ckey(h.desc)]
      : undefined;
  if (layout === undefined || !layout.some(([, opt]) => opt)) {
    return h.fn(...args);
  }
  const pos: unknown[] = [];
  const optsObj: Record<string, unknown> = {};
  let hasOpts = false;
  for (let i = 0; i < args.length; i++) {
    const entry = layout[i];
    if (entry !== undefined && entry[1]) {
      if (args[i] !== OMITTED) {
        setKey(optsObj, entry[0], args[i]);
        hasOpts = true;
      }
    } else {
      pos.push(args[i]);
    }
  }
  return hasOpts ? h.fn(...pos, optsObj) : h.fn(...pos);
}

function closure(desc: any, id: bigint, realizedTy?: RealizedTy | null): (...args: unknown[]) => Promise<unknown> {
  const same = liveOwner(id);
  if (same !== undefined) return same;
  const paramTypes: any[] = desc?.params ?? [];
  const paramMeta: Array<{ name: string; optional: boolean }> | undefined = Array.isArray(desc?.paramMeta)
    ? desc.paramMeta
    : undefined;
  const hasOptional = paramMeta?.some((p) => p.optional) ?? false;
  const reqCount = hasOptional ? paramMeta!.filter((p) => !p.optional).length : paramTypes.length;
  const optionalNames = hasOptional ? paramMeta!.filter((p) => p.optional).map((p) => p.name) : [];
  const call = (args: unknown[], asynchronous: boolean): any => {
    if (desc !== null && args.length > reqCount + 1) {
      throw new TypeError(
        `got ${args.length} arguments but this BAML closure accepts ${reqCount} required arguments and one optional-arguments object`,
      );
    }
    let ctl: Controls | null = null;
    const opts = desc !== null && args.length > reqCount ? args[reqCount] : undefined;
    if (desc !== null && args.length > reqCount) {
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
          } else if (k !== "$baml" && !optionalNames.includes(k)) {
            throw new TypeError(`unknown optional argument ${JSON.stringify(k)}`);
          }
        }
        ctl = controls({ $baml: own(opts, "$baml") }, [], "BAML closure");
      }
    }
    if (desc !== null && args.length < reqCount) {
      const e = new BamlInvalidArgumentError(
        `baml.errors.InvalidArgument: Missing argument 'arg${args.length}' for function 'BAML closure'`,
        { className: "baml.errors.InvalidArgument" },
      );
      if (asynchronous) return Promise.reject(e);
      throw e;
    }
    const st = state ?? ensure();
    const w = new Writer(64);
    beginArgs();
    let target: bigint;
    try {
      if (desc !== null && hasOptional) {
        w.u32(paramTypes.length);
        let posIdx = 0;
        for (let i = 0; i < paramTypes.length; i++) {
          const pm = paramMeta![i];
          if (pm.optional) {
            const v = opts !== null && opts !== undefined ? own(opts, pm.name) : undefined;
            if (v === undefined) {
              w.u8(SLOT_OMITTED);
            } else {
              try {
                st.encodeSlot(v, paramTypes[i], w);
              } catch (e) {
                if (e instanceof ArgError) e.param = pm.name;
                throw e;
              }
            }
          } else {
            try {
              st.encodeSlot(args[posIdx++], paramTypes[i], w);
            } catch (e) {
              if (e instanceof ArgError) e.param = pm.name;
              throw e;
            }
          }
        }
      } else {
        const values = desc !== null ? args.slice(0, reqCount) : args;
        w.u32(values.length);
        for (let i = 0; i < values.length; i++) {
          try {
            st.encodeSlot(values[i], paramTypes[i], w);
          } catch (e) {
            if (e instanceof ArgError) e.param = `arg${i}`;
            throw e;
          }
        }
      }
    } catch (e) {
      const fr = takeArgs();
      st.abortFrame(fr);
      if (e instanceof ReleasedHandleError) throw e;
      if (e instanceof ArgError) throw badArgument("BAML closure", e);
      throw e;
    }
    const frame = takeArgs();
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
    if (asynchronous) {
      return st.runAsync(TARGET_CALLABLE, target, bytes, frame, ctl, "BAML closure", desc?.returns, desc?.throws);
    }
    const r = st.runSync(TARGET_CALLABLE, target, bytes, frame, ctl, "BAML closure", desc?.throws);
    st.decoding++;
    try {
      return st.decodeSlot(r, desc?.returns);
    } finally {
      st.decoding--;
    }
  };
  const f = async (...args: unknown[]): Promise<unknown> => await call(args, true);
  Object.defineProperty(f, "name", { value: "closure" });
  Object.defineProperty(f, "callSync", { value: (...args: unknown[]) => call(args, false) });
  if (realizedTy !== undefined && realizedTy !== null) {
    Object.defineProperty(f, "$bamlRealizedTy", { value: realizedTy, enumerable: false });
    Object.defineProperty(f, "realizedType", { value: () => realizedTy, enumerable: false });
  }
  own_(f, id);
  closureSpecs.set(f, desc ?? true);
  return f;
}

// ---------------------------------------------------------------------------
// Host values (`baml.host.Value`)
// ---------------------------------------------------------------------------

export class BamlHandle {
  declare readonly token: bigint;
  declare readonly value: unknown;
  constructor(token: bigint, value: unknown) {
    Object.defineProperty(this, "token", { value: token });
    Object.defineProperty(this, "value", { value });
  }
  clone(): BamlHandle {
    const c = new BamlHandle(this.token, this.value);
    if (issued.has(this)) issued.add(c);
    return c;
  }
  get isHostValue(): boolean {
    return true;
  }
}

export { BamlHandle as HostValue };
const HostValue: typeof BamlHandle = BamlHandle;
type HostValue = BamlHandle;

const issued = new WeakSet<object>();
let nextToken = BigInt(1);
const pendingTokenValues = new Map<bigint, unknown>();

function newToken(value: unknown): bigint {
  const t = nextToken;
  nextToken += BigInt(1);
  pendingTokenValues.set(t, value);
  return t;
}

function hostValueBytes(v: unknown, w: Writer): void {
  if (!(v instanceof HostValue) || !issued.has(v)) {
    throw new ArgError("baml.host.Value is built only by BAML; pass the instance you received");
  }
  const st = state ?? ensure();
  if (!st.hostValues.has(v.token)) pendingTokenValues.set(v.token, v.value);
  currentFrame()?.tokens.push(v.token);
  w.u8(SLOT_HOST_VALUE);
  w.u64(v.token);
}

function hostValueOfToken(token: bigint): HostValue {
  const e = state?.hostValues.get(token);
  const hv = new HostValue(token, e === undefined ? undefined : e[0]);
  issued.add(hv);
  return hv;
}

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

function hereDir(): string {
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

export function initNative(opts: { path?: string; workers?: number; maxCalls?: number; sysops?: NativeSysops } = {}): void {
  if (state !== null) throw new Error(`the BAML library is already loaded from ${state.path}`);
  options = { path: opts.path ?? null, workers: opts.workers ?? 0, maxCalls: opts.maxCalls ?? 0, sysops: opts.sysops ?? null };
  ensure();
}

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

export function ensure(): State {
  if (state !== null) return state;
  if (loadError !== null) {
    throw new Error(`the BAML library failed to load earlier: ${loadError instanceof Error ? loadError.message : String(loadError)}`);
  }
  try {
    const p = options.path ?? process.env.BAML_NATIVE_LIBRARY ?? defaultLibraryPath();
    state = new State(p, options.workers, options.maxCalls, options.sysops);
  } catch (e) {
    if (!(e instanceof OpenFailed)) loadError = e;
    throw e;
  }
  return state;
}

export function prepare(fi: number, fqn: string): void {
  const st = ensure();
  if (st.fids[fi] < 0) st.unavailable(fi, fqn);
}

// ---------------------------------------------------------------------------
// Generated function call wrapper (`functionSpec`)
// ---------------------------------------------------------------------------

const W = new Writer();
let writing = 0;

export function functionSpec(
  fi: number,
  fqn: string,
  names: readonly string[],
  mode: "sync" | "async" = "sync",
): any {
  let ok: boolean[] | null = codecs === null ? null : codecs.OK;
  const n = names.length;
  const encodeValues = (values: readonly unknown[]): Uint8Array => {
    if (ok === null || !ok[fi]) {
      prepare(fi, fqn);
      ok = codecs!.OK;
    }
    const stCur = state ?? ensure();
    const w = writing++ === 0 ? W.reset() : new Writer(64);
    beginArgs();
    try {
      stCur.encodeCallArgs(fqn, stCur.funcParams[fi] ?? [], values, w);
      return Buffer.from(w.bytes());
    } catch (e) {
      abortArgs();
      throw e;
    } finally {
      writing--;
    }
  };
  const sync = (values: readonly unknown[], ctl: Controls | null): any => {
    const bytes = encodeValues(values);
    return (state ?? ensure()).callSyncRef(fi, bytes, ctl, fqn);
  };
  const later = (values: readonly unknown[], ctl: Controls | null): Promise<any> => {
    const bytes = encodeValues(values);
    return (state ?? ensure()).callAsyncRef(fi, bytes, ctl, fqn);
  };
  if (mode === "async") {
    if (n === 0) return async (ctl: Controls | null) => await later([], ctl);
    if (n === 1) return async (a0: any, ctl: Controls | null) => await later([a0], ctl);
    if (n === 2) return async (a0: any, a1: any, ctl: Controls | null) => await later([a0, a1], ctl);
    return async (xs: any[], ctl: Controls | null) => await later(xs, ctl);
  }
  if (n === 0) return (ctl: Controls | null) => sync([], ctl);
  if (n === 1) return (a0: any, ctl: Controls | null) => sync([a0], ctl);
  if (n === 2) return (a0: any, a1: any, ctl: Controls | null) => sync([a0, a1], ctl);
  return (xs: any[], ctl: Controls | null) => sync(xs, ctl);
}

// ---------------------------------------------------------------------------
// Bridge3 live handle proxies (Format v7)
// ---------------------------------------------------------------------------

export const REF_HANDLE_TOKEN: unique symbol = Symbol("baml.refHandle");
export const REF_ALLOC_TOKEN: unique symbol = Symbol("baml.refAlloc");

function withHandleOpFrame<T>(
  st: State,
  encodeFn: (w: Writer) => void,
  callFn: (bytes: Uint8Array) => T,
): T {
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

export interface BamlInterfaceHandle {
  readonly $bamlRealizedTy: RealizedTy;
  realizedType(): RealizedTy;
  asConcrete(): BamlRef;
  asConcrete<C extends BamlRef>(
    ctor: abstract new (...args: any[]) => C,
    ...typeArgs: BamlTypeToken[]
  ): C | null;
}

export class BamlRef {
  static $bamlQn = "";
  static $bamlTypeId: number | null = null;
  static $bamlFieldsDesc: any[] = [];
  static $bamlFieldIndex = new Map<string, number>();

  readonly _st: State;
  readonly _hid: bigint;
  readonly _ref: HandleRef;
  readonly _kind: number;
  readonly _typeId: number | null;
  readonly _rtid: number | null;
  readonly _descTy: any;
  _realizedTy: RealizedTy | null;
  _released = false;

  constructor(token: unknown, a?: any, b?: any, c?: any, d?: any, e?: any, f?: any, g?: any) {
    if (token === REF_ALLOC_TOKEN) {
      const cls: typeof BamlRef = a;
      const init: Record<string, unknown> = b ?? {};
      const st = state ?? ensure();
      const tid = cls.$bamlTypeId;
      if (tid === null) {
        throw new NativeUnavailableError(`\`${cls.name}\` is not bound in this native library`);
      }
      const td = st.describe.types[tid];
      let classTy: any = { kind: "class", id: tid };
      const typesOpt = (td.type_params ?? 0) > 0 ? own(init, "$types") : undefined;
      if ((td.type_params ?? 0) > 0) {
        const gnames: readonly string[] | undefined = (cls as any).$generic;
        if (typesOpt === undefined || typesOpt === null || typeof typesOpt !== "object") {
          throw new TypeError(
            `\`${cls.name}\` is generic and requires \`$types\` (${gnames ? `{ ${gnames.map((n) => `${n}: ...`).join(", ")} }` : "..."})`,
          );
        }
        if (gnames !== undefined) {
          const args = gnames.map((n) => {
            const tok = (typesOpt as Record<string, unknown>)[n];
            if (tok === undefined) {
              throw new TypeError(`\`${cls.name}\` requires \`$types.${n}\``);
            }
            return normalizeDescType(descOfToken(st, tok));
          });
          classTy = { kind: "class", id: tid, args };
        }
      }
      let hid: bigint;
      try {
        hid = st.allocClass(classTy, td, init);
      } catch (err) {
        if (err instanceof ArgError) {
          throw new TypeError(`${td.qualified_name}: ${whereText(err)}`);
        }
        throw err;
      }
      this._st = st;
      this._hid = hid;
      this._kind = HANDLE_KIND_INSTANCE;
      this._typeId = tid;
      this._rtid = (td.type_params ?? 0) === 0 ? tid : null;
      this._descTy = classTy;
      this._realizedTy = this._rtid !== null ? (st.realizedTypes.get(this._rtid) ?? null) : null;
      if (typesOpt !== undefined) (this as any).$types = typesOpt;
      const ref = new HandleRef(hid, st);
      this._ref = ref;
      st.refFinalizer.register(this, { st, hid, ref }, ref);
      st.intern.set(hid, new WeakRef(this));
      return;
    }
    if (token !== REF_HANDLE_TOKEN || a === undefined || b === undefined) {
      throw new TypeError("BamlRef cannot be constructed directly");
    }
    const st: State = a;
    const hid: bigint = b;
    const realizedTy: RealizedTy | null = c ?? null;
    const descTy: any = d;
    const kind: number | undefined = e;
    const tid: number | null | undefined = f;
    const rtid: number | null | undefined = g;
    this._st = st;
    this._hid = hid;
    this._realizedTy = realizedTy;
    const cls = this.constructor as typeof BamlRef;
    this._kind = kind ?? HANDLE_KIND_INSTANCE;
    this._typeId =
      tid !== undefined
        ? tid
        : realizedTy?.kind === "class"
          ? (realizedTy.head.describeTypeId ?? cls.$bamlTypeId)
          : cls.$bamlTypeId;
    this._rtid =
      rtid !== undefined
        ? rtid
        : this._kind === HANDLE_KIND_INSTANCE && !(descTy?.args?.length)
          ? this._typeId
          : null;
    this._descTy =
      descTy ??
      (realizedTy !== null
        ? st.getRealizedDesc(this._rtid ?? 0xffffffff, realizedTy)
        : this._typeId !== null
          ? { kind: "class", id: this._typeId }
          : undefined);
    const gnames: readonly string[] | undefined = (cls as any).$generic;
    if (gnames !== undefined && Array.isArray(this._descTy?.args) && this._descTy.args.length > 0) {
      const typesObj: Record<string, unknown> = {};
      let populated = false;
      for (let i = 0; i < Math.min(gnames.length, this._descTy.args.length); i++) {
        const tok = tokenOfDesc(st, this._descTy.args[i]);
        if (tok !== undefined) {
          typesObj[gnames[i]] = tok;
          populated = true;
        }
      }
      if (populated) (this as any).$types = typesObj;
    }
    const ref = new HandleRef(hid, st);
    this._ref = ref;
    st.refFinalizer.register(this, { st, hid, ref }, ref);
  }

  /** Concrete runtime `RealizedTy` of this live handle (zero-FFI for all
   * handles returned from BAML). */
  get $bamlRealizedTy(): RealizedTy {
    return this.realizedType();
  }

  /** Returns the concrete runtime `RealizedTy` of this live handle (zero-FFI
   * for all handles returned from BAML; caches on first query for
   * host-allocated handles). */
  realizedType(): RealizedTy {
    if (this._realizedTy !== null) return this._realizedTy;
    const hid = this._requireLive();
    const rt = this._st.getRealizedType(this._rtid ?? 0xffffffff, hid);
    if (rt === null) {
      throw new NativeUnavailableError("realizedType() requires baml_lib_realized_type or baml_lib_handle_type");
    }
    this._realizedTy = rt;
    return rt;
  }

  /** Zero-FFI concrete downcast: with no argument returns this canonical
   * concrete handle; with a class constructor (and optional generic type-arg
   * tokens) returns `this` if this handle matches, else `null`. */
  asConcrete(): this;
  asConcrete<C extends BamlRef>(ctor: abstract new (...args: any[]) => C, ...typeArgs: BamlTypeToken[]): C | null;
  asConcrete<C extends BamlRef>(
    ctor?: abstract new (...args: any[]) => C,
    ...typeArgs: BamlTypeToken[]
  ): this | C | null {
    if (ctor === undefined) return this;
    if (!(this instanceof ctor)) return null;
    if (typeArgs.length > 0) {
      const wantArgs = typeArgs.map((a) => normalizeDescType(descOfToken(this._st, a)));
      const gotArgs = this._descTy?.args;
      if (!Array.isArray(gotArgs) || gotArgs.length !== wantArgs.length) return null;
      for (let i = 0; i < wantArgs.length; i++) {
        if (!this._st.descEqExact(gotArgs[i], wantArgs[i])) return null;
      }
    }
    return this as unknown as C;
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
    if (this._st.intern.get(this._hid)?.deref() === this) {
      this._st.intern.delete(this._hid);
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

  downgrade(): BamlWeakRef<any> {
    const hid = this._requireLive();
    const outWeak = Buffer.alloc(8);
    const rc = this._st.lib.handleDowngrade!(hid, outWeak);
    if (rc !== OK) this._st.raiseRc(rc, hid);
    const weakId = readU64(outWeak, 0);
    const kind = this._kind;
    const rtid = this._rtid ?? 0xffffffff;
    const descTy = this._descTy;
    return new BamlWeakRef(this._st, weakId, (strongHid) => this._st.wrapRefHandle(strongHid, kind, rtid, descTy) as any);
  }

  _fieldGet(fieldName: string): any {
    const hid = this._requireLive();
    const cls = this.constructor as typeof BamlRef;
    const tid = cls.$bamlTypeId!;
    const idx = cls.$bamlFieldIndex.get(fieldName)!;
    let fdesc = cls.$bamlFieldsDesc[idx].type;
    if (this._descTy?.args?.length) fdesc = subst(fdesc, this._descTy.args);
    const fn = this._st.lib.fieldGet!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, tid, idx, out, cap, outLen, outTake), hid);
    return this._st.decodeSlot(new Reader(bytes), fdesc);
  }

  _fieldSet(fieldName: string, value: unknown): void {
    const hid = this._requireLive();
    const cls = this.constructor as typeof BamlRef;
    const tid = cls.$bamlTypeId!;
    const idx = cls.$bamlFieldIndex.get(fieldName)!;
    let fdesc = cls.$bamlFieldsDesc[idx].type;
    if (this._descTy?.args?.length) fdesc = subst(fdesc, this._descTy.args);
    const fn = this._st.lib.fieldSet!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeSlot(value, fdesc, w),
      (bytes) => {
        const rc = fn(hid, tid, idx, bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  _ifaceFieldGet(ifaceQn: string, fieldName: string): any {
    const hid = this._requireLive();
    const td = this._st.typeByQn.get(ifaceQn);
    if (td === undefined) throw new FieldNotFoundError(`interface \`${ifaceQn}\` not found in native library`);
    const fields: any[] = td.fields ?? [];
    const idx = fields.findIndex((f) => f.name === fieldName);
    if (idx < 0) throw new FieldNotFoundError(`interface \`${ifaceQn}\` has no field \`${fieldName}\``);
    let fdesc = fields[idx].type;
    const ifaceArgs = this._st.resolveIfaceArgs(this, ifaceQn);
    if (ifaceArgs !== undefined && ifaceArgs.length > 0) fdesc = subst(fdesc, ifaceArgs);
    const fn = this._st.lib.fieldGet!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, td.id, idx, out, cap, outLen, outTake), hid);
    return this._st.decodeSlot(new Reader(bytes), fdesc);
  }

  _ifaceFieldSet(ifaceQn: string, fieldName: string, value: unknown): void {
    const hid = this._requireLive();
    const td = this._st.typeByQn.get(ifaceQn);
    if (td === undefined) throw new FieldNotFoundError(`interface \`${ifaceQn}\` not found in native library`);
    const fields: any[] = td.fields ?? [];
    const idx = fields.findIndex((f) => f.name === fieldName);
    if (idx < 0) throw new FieldNotFoundError(`interface \`${ifaceQn}\` has no field \`${fieldName}\``);
    let fdesc = fields[idx].type;
    const ifaceArgs = this._st.resolveIfaceArgs(this, ifaceQn);
    if (ifaceArgs !== undefined && ifaceArgs.length > 0) fdesc = subst(fdesc, ifaceArgs);
    const fn = this._st.lib.fieldSet!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeSlot(value, fdesc, w),
      (bytes) => {
        const rc = fn(hid, td.id, idx, bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }
}

function unwrapRef(val: unknown): BamlRef | undefined {
  if (val instanceof BamlRef) return val;
  if (val !== null && typeof val === "object" && "$bamlTarget" in (val as any)) {
    const t = (val as any).$bamlTarget;
    if (t instanceof BamlRef) return t;
  }
  return undefined;
}

export function defineInterface(
  fqn: string,
  qn: string,
  typeParams: readonly string[],
  methods: readonly (readonly [
    string,
    string,
    string,
    readonly string[],
    readonly string[],
    readonly string[],
    (readonly string[])?,
    (readonly any[])?,
  ])[],
): any {
  const obj: Record<string, any> = {
    __baml_interface_fqn__: fqn,
    $bamlInterfaceQn: qn,
  };
  const check = (val: unknown, args: readonly unknown[]): boolean => {
    const ref = unwrapRef(val);
    if (ref === undefined || ref._released) return false;
    const st = ref._st;
    const desc = interfaceDesc(st, obj, args);
    const rtid = ref._rtid ?? (ref._kind === HANDLE_KIND_INSTANCE && !ref._descTy?.args?.length ? ref._typeId : null);
    return st.handleIsType(ref._hid, rtid, desc);
  };
  if (typeParams.length === 0) {
    obj.is = (val: unknown): boolean => check(val, []);
  }
  const makeMethod = (
    m: readonly [
      string,
      string,
      string,
      readonly string[],
      readonly string[],
      readonly string[],
      (readonly string[])?,
      (readonly any[])?,
    ],
    specializedTokens?: readonly unknown[],
  ) => {
    const [, dname, mode, required, optional, defTypeParams, methodTypeParams = [], defArgTemplates] = m;
    if (defTypeParams.length > 0 || methodTypeParams.length > 0) {
      const g = new GenericFn(dname, mode, required.slice(1), optional, methodTypeParams, defTypeParams, true, {
        ifaceTypeParams: typeParams,
        defArgTemplates,
        specializedTokens,
      });
      return (self: unknown, ...rest: unknown[]) => g.bind(self)(...rest);
    }
    const d = new DescribedFn(dname, mode, required.slice(1), optional, true);
    return (self: unknown, ...rest: unknown[]) => d.bind(self)(...rest);
  };
  for (const m of methods) {
    obj[m[0]] = makeMethod(m);
  }
  if (typeParams.length > 0) {
    obj.of = (...args: unknown[]) => {
      if (args.length !== typeParams.length) {
        throw new TypeError(`\`${qn}.of(...)\` expects ${typeParams.length} type argument(s), got ${args.length}`);
      }
      const frozenArgs = Object.freeze([...args]);
      const inst: Record<string, any> = {
        interface: obj,
        args: frozenArgs,
        is: (val: unknown): boolean => check(val, frozenArgs),
      };
      for (const m of methods) {
        inst[m[0]] = makeMethod(m, frozenArgs);
      }
      return Object.freeze(inst);
    };
  }
  return Object.freeze(obj);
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

export class ListRef<T = unknown> extends BamlRef {
  readonly _elemT: any;

  constructor(elemType: BamlType | BamlTypeToken, items?: Iterable<T>);
  /** @internal */
  constructor(token: typeof REF_HANDLE_TOKEN, st: State, hid: bigint, realizedTy: RealizedTy | null, elemT: any, rtid?: number | null);
  constructor(a: any, b?: any, c?: any, d?: any, e?: any, f?: any) {
    if (a === REF_HANDLE_TOKEN) {
      super(REF_HANDLE_TOKEN, b, c, d, { kind: "list", of: e }, HANDLE_KIND_LIST, null, f);
      this._elemT = e;
      return;
    }
    const st = state ?? ensure();
    const elemT = normalizeDescType(descOfToken(st, a));
    const listTy = { kind: "list", of: elemT };
    const items = b === undefined ? [] : Array.isArray(b) ? b : Array.from(b as Iterable<unknown>);
    let hid: bigint;
    try {
      hid = st.allocTypedContainer(listTy, (cw) => {
        cw.u32(items.length);
        for (let i = 0; i < items.length; i++) {
          try {
            st.encodeSlot(items[i], elemT, cw);
          } catch (err) {
            atIndex(err, i);
            throw err;
          }
        }
      });
    } catch (err) {
      if (err instanceof ArgError) {
        throw new TypeError(`ListRef: ${whereText(err)}`);
      }
      throw err;
    }
    super(REF_HANDLE_TOKEN, st, hid, null, listTy, HANDLE_KIND_LIST, null, null);
    this._elemT = elemT;
    st.intern.set(hid, new WeakRef(this));
  }

  override downgrade(): BamlWeakRef<ListRef<T>> {
    return super.downgrade() as BamlWeakRef<ListRef<T>>;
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
    return this._st.decodeSlot(new Reader(bytes), this._elemT) as T;
  }

  set(index: number, value: T): void {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const elemT = this._elemT ?? { kind: "unknown" };
    const fn = this._st.lib.listSet!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeSlot(value, elemT, w),
      (bytes) => {
        const rc = fn(hid, BigInt(index), bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  push(value: T): void {
    const hid = this._requireLive();
    const elemT = this._elemT ?? { kind: "unknown" };
    const fn = this._st.lib.listPush!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeSlot(value, elemT, w),
      (bytes) => {
        const rc = fn(hid, bytes, bytes.length);
        if (rc !== OK) this._st.raiseRc(rc, hid);
      },
    );
  }

  insert(index: number, value: T): void {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const elemT = this._elemT ?? { kind: "unknown" };
    const fn = this._st.lib.listInsert!;
    withHandleOpFrame(
      this._st,
      (w) => this._st.encodeSlot(value, elemT, w),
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
    return this._st.decodeSlot(new Reader(bytes), this._elemT) as T;
  }

  remove(index: number): T {
    const hid = this._requireLive();
    if (index < 0) throw new RangeError(`negative index ${index}`);
    const fn = this._st.lib.listRemove!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, BigInt(index), out, cap, outLen, outTake), hid);
    return this._st.decodeSlot(new Reader(bytes), this._elemT) as T;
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
    for (let i = 0; i < n; i++) res[i] = this._st.decodeSlot(r, this._elemT) as T;
    return res;
  }

  clear(): void {
    const hid = this._requireLive();
    const rc = this._st.lib.listClear!(hid);
    if (rc !== OK) this._st.raiseRc(rc, hid);
  }

  [Symbol.iterator](): IterableIterator<T> {
    const hid = this._requireLive();
    const fn = this._st.lib.listSlice!;
    const bytes = this._st.runStaged(
      (out, cap, outLen, outTake) => fn(hid, 0n, BigInt("18446744073709551615"), out, cap, outLen, outTake),
      hid,
    );
    const r = new Reader(bytes);
    const n = r.u32();
    const res: T[] = new Array(n);
    for (let i = 0; i < n; i++) res[i] = this._st.decodeSlot(r, this._elemT) as T;
    return res[Symbol.iterator]();
  }
}

export class MapRef<K = string, V = unknown> extends BamlRef {
  readonly _keyT: any;
  readonly _valT: any;

  constructor(
    keyType: BamlType | BamlTypeToken,
    valueType: BamlType | BamlTypeToken,
    entries?: Iterable<[K, V]> | ReadonlyMap<K, V> | Record<string, V>,
  );
  /** @internal */
  constructor(token: typeof REF_HANDLE_TOKEN, st: State, hid: bigint, realizedTy: RealizedTy | null, keyT: any, valT: any, rtid?: number | null);
  constructor(a: any, b?: any, c?: any, d?: any, e?: any, f?: any, g?: any) {
    if (a === REF_HANDLE_TOKEN) {
      super(REF_HANDLE_TOKEN, b, c, d, { kind: "map", key: e, value: f }, HANDLE_KIND_MAP, null, g);
      this._keyT = e ?? { kind: "string" };
      this._valT = f;
      return;
    }
    const st = state ?? ensure();
    const keyT = normalizeDescType(descOfToken(st, a));
    const valT = normalizeDescType(descOfToken(st, b));
    const mapTy = { kind: "map", key: keyT, value: valT };
    const pairs: [unknown, unknown][] = [];
    if (c !== undefined && c !== null) {
      if (c instanceof Map) {
        for (const [k, v] of c.entries()) pairs.push([k, v]);
      } else if (typeof (c as any)[Symbol.iterator] === "function") {
        for (const pair of c as Iterable<[unknown, unknown]>) {
          if (!Array.isArray(pair) || pair.length !== 2) {
            throw new TypeError(`MapRef entries must be [key, value] pairs, got ${describeValue(pair)}`);
          }
          pairs.push([pair[0], pair[1]]);
        }
      } else if (typeof c === "object") {
        for (const k of Object.keys(c)) {
          let parsedKey: unknown = k;
          if (keyT.kind === "int" || keyT.kind === "float") parsedKey = Number(k);
          else if (keyT.kind === "bool") {
            if (k !== "true" && k !== "false") {
              throw new TypeError(`expected bool map key ("true" or "false"), got ${JSON.stringify(k)}`);
            }
            parsedKey = k === "true";
          } else if (keyT.kind === "bigint") {
            try {
              parsedKey = BigInt(k);
            } catch {
              throw new TypeError(`expected bigint map key, got ${JSON.stringify(k)}`);
            }
          }
          pairs.push([parsedKey, (c as Record<string, unknown>)[k]]);
        }
      } else {
        throw new TypeError(`MapRef entries must be an iterable of [key, value], Map, or plain object, got ${describeValue(c)}`);
      }
    }
    let hid: bigint;
    try {
      hid = st.allocTypedContainer(mapTy, (cw) => {
        cw.u32(pairs.length);
        for (const [k, v] of pairs) {
          try {
            st.encodeSlot(k, keyT, cw);
          } catch (err) {
            atEntry(err, k, false);
            throw err;
          }
          try {
            st.encodeSlot(v, valT, cw);
          } catch (err) {
            atEntry(err, k, true);
            throw err;
          }
        }
      });
    } catch (err) {
      if (err instanceof ArgError) {
        throw new TypeError(`MapRef: ${whereText(err)}`);
      }
      throw err;
    }
    super(REF_HANDLE_TOKEN, st, hid, null, mapTy, HANDLE_KIND_MAP, null, null);
    this._keyT = keyT;
    this._valT = valT;
    st.intern.set(hid, new WeakRef(this));
  }

  override downgrade(): BamlWeakRef<MapRef<K, V>> {
    return super.downgrade() as BamlWeakRef<MapRef<K, V>>;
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
      (w) => this._st.encodeSlot(key, this._keyT, w),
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
      (w) => this._st.encodeSlot(key, this._keyT, w),
      (kbytes) =>
        this._st.runStaged(
          (out, cap, outLen, outTake) => fn(hid, kbytes, kbytes.length, outPresent, out, cap, outLen, outTake),
          hid,
        ),
    );
    if (outPresent[0] === 0) return { found: false };
    return { found: true, value: this._st.decodeSlot(new Reader(bytes), this._valT) as V };
  }

  get(key: K): V | undefined {
    const e = this.getEntry(key);
    return e.found ? e.value : undefined;
  }

  set(key: K, value: V): void {
    const hid = this._requireLive();
    const valT = this._valT ?? { kind: "unknown" };
    const fn = this._st.lib.mapSet!;
    const kw = new Writer(32);
    const vw = new Writer(64);
    beginArgs();
    try {
      this._st.encodeSlot(key, this._keyT, kw);
      this._st.encodeSlot(value, valT, vw);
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
      (w) => this._st.encodeSlot(key, this._keyT, w),
      (kbytes) =>
        this._st.runStaged(
          (out, cap, outLen, outTake) => fn(hid, kbytes, kbytes.length, outPresent, out, cap, outLen, outTake),
          hid,
        ),
    );
    if (outPresent[0] === 0) return undefined;
    return this._st.decodeSlot(new Reader(bytes), this._valT) as V;
  }

  keys(): K[] {
    const hid = this._requireLive();
    const fn = this._st.lib.mapKeys!;
    const bytes = this._st.runStaged((out, cap, outLen, outTake) => fn(hid, out, cap, outLen, outTake), hid);
    const r = new Reader(bytes);
    const n = r.u32();
    const out: K[] = new Array(n);
    for (let i = 0; i < n; i++) out[i] = this._st.decodeSlot(r, this._keyT) as K;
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
      const k = this._st.decodeSlot(r, this._keyT) as K;
      const v = this._st.decodeSlot(r, this._valT) as V;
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

  constructor(itemTypes: readonly (BamlType | BamlTypeToken)[], items: T);
  /** @internal */
  constructor(token: typeof REF_HANDLE_TOKEN, st: State, hid: bigint, realizedTy: RealizedTy | null, itemsT?: any[], rtid?: number | null);
  constructor(a: any, b?: any, c?: any, d?: any, e?: any, f?: any) {
    if (a === REF_HANDLE_TOKEN) {
      super(REF_HANDLE_TOKEN, b, c, d, { kind: "tuple", items: e }, HANDLE_KIND_TUPLE, null, f);
      this._itemsT = e;
      return;
    }
    if (!Array.isArray(a) || a.length === 0) {
      throw new TypeError("TupleRef itemTypes must be a non-empty array of type tokens");
    }
    if (!Array.isArray(b) || b.length !== a.length) {
      throw new TypeError(`TupleRef expected ${a.length} items, got ${describeValue(b)}`);
    }
    const st = state ?? ensure();
    const itemsT = a.map((tok: any) => normalizeDescType(descOfToken(st, tok)));
    const tupleTy = { kind: "tuple", items: itemsT };
    let hid: bigint;
    try {
      hid = st.allocTypedContainer(tupleTy, (cw) => {
        cw.u32(itemsT.length);
        for (let i = 0; i < itemsT.length; i++) {
          try {
            st.encodeSlot(b[i], itemsT[i], cw);
          } catch (err) {
            atIndex(err, i);
            throw err;
          }
        }
      });
    } catch (err) {
      if (err instanceof ArgError) {
        throw new TypeError(`TupleRef: ${whereText(err)}`);
      }
      throw err;
    }
    super(REF_HANDLE_TOKEN, st, hid, null, tupleTy, HANDLE_KIND_TUPLE, null, null);
    this._itemsT = itemsT;
    st.intern.set(hid, new WeakRef(this));
  }

  override downgrade(): BamlWeakRef<TupleRef<T>> {
    return super.downgrade() as BamlWeakRef<TupleRef<T>>;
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
    return this._st.decodeSlot(new Reader(bytes), itemT) as T[I];
  }
}

/** Live handle to an in-flight BAML `Future<T, E>` on `bex2_heap`.
 * Intentionally NOT a JS thenable (no `.then()`), so `async` functions
 * returning `Promise<FutureRef<T>>` never auto-unwrap it. Call `.toPromise()`. */
export class FutureRef<T = unknown> extends BamlRef {
  readonly _okT: any;
  readonly _errT: any;

  constructor(
    token: unknown,
    st: State,
    hid: bigint,
    realizedTy: RealizedTy | null,
    okT: any,
    errT: any,
    rtid?: number | null,
  ) {
    super(token, st, hid, realizedTy, { kind: "future", of: okT, throws: errT }, HANDLE_KIND_FUTURE, null, rtid);
    this._okT = okT;
    this._errT = errT;
  }

  override downgrade(): BamlWeakRef<FutureRef<T>> {
    return super.downgrade() as BamlWeakRef<FutureRef<T>>;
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

export function abiInfo(): { format: number; capabilities: string[]; handles: boolean; interfaceDigest: string } {
  return (state ?? ensure()).abiInfo();
}

export function nativeStats(): Record<string, number> {
  return (state ?? ensure()).lib.stats();
}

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

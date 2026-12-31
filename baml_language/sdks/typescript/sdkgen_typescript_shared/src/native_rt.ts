// @ts-nocheck: runtime code, checked by the generator's tests; this keeps a
// project's stricter tsconfig flags from failing on it.
// Runtime of a BAML SDK generated with `backend = "native"` (Format v7 flat
// handles-only wire protocol): errors, byte writer/reader, slot tags, argument
// frames, and type registry metadata.

/** Flat Format v7 wire slot tags (strictly non-recursive). */
export const SLOT_NULL = 0;
export const SLOT_BOOL = 1;
export const SLOT_INT = 2;
export const SLOT_FLOAT = 3;
export const SLOT_STRING = 4;
export const SLOT_BYTES = 5;
export const SLOT_BIGINT = 6;
export const SLOT_ENUM = 7;
export const SLOT_UNLISTED_ENUM = 8;
export const SLOT_HANDLE = 9;
export const SLOT_REF_HANDLE = 10;
export const SLOT_HOST_FUNCTION = 11;
export const SLOT_HOST_VALUE = 12;
export const SLOT_TYPE = 13;
export const SLOT_OMITTED = 14;
export const SLOT_PANIC_RECORD = 15;

/** Structured detail of a thrown `BamlError` / `BamlPanic`. */
export interface BamlErrorDetail {
  value?: unknown;
  bamlTrace?: string[];
  className?: string;
}

/** A BAML function threw a value. `value` is the thrown value (an instance of
 * the generated class when the SDK has one), `className` its BAML name. The
 * native library reports no BAML stack, so `bamlTrace` is empty. */
export class BamlError extends Error {
  readonly value: unknown;
  readonly bamlTrace: string[];
  readonly className: string | undefined;

  constructor(message: string, detail?: BamlErrorDetail) {
    super(message);
    this.name = "BamlError";
    this.value = detail?.value;
    this.bamlTrace = detail?.bamlTrace ? [...detail.bamlTrace] : [];
    this.className = detail?.className;
  }
}

export class BamlInvalidArgumentError extends BamlError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "BamlInvalidArgumentError";
  }
}

/** The library did not run the call (an argument it could not read, too many
 * calls in flight, a function that waits on a platform that cannot switch
 * tasks...), or could not copy the result back. `value` is its message. */
export class BamlClientError extends BamlError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "BamlClientError";
  }
}

export class BamlRefusedError extends BamlInvalidArgumentError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "BamlRefusedError";
  }
}

export class ReleasedHandleError extends BamlError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "ReleasedHandleError";
  }
}

export class TypeMismatchError extends BamlError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "TypeMismatchError";
  }
}

export class FieldNotFoundError extends BamlError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "FieldNotFoundError";
  }
}

export class BamlCancelledError extends BamlError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "BamlCancelledError";
  }
}

/** The call ran past its `timeoutMs`. */
export class BamlTimeoutError extends BamlCancelledError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "BamlTimeoutError";
  }
}

/** A BAML panic (division by zero, `baml.sys.panic`, ...). */
export class BamlPanic extends BamlError {
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "BamlPanic";
  }
}

/** The host aborted the call (`$baml.signal`). `reason` is a
 * `BamlCancelledError`. */
export class BamlAbortError extends Error {
  readonly reason: unknown;

  constructor(message: string, options?: { reason?: unknown }) {
    super(message);
    this.name = "AbortError";
    this.reason = options?.reason;
  }
}

/** This part of the SDK does not exist on the native back end yet: an LLM
 * function, a stream, a method, a handle type, or a function the library was
 * built without. */
export class NativeUnavailableError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "NativeUnavailableError";
  }
}

export function unavailable(what: string): never {
  throw new NativeUnavailableError(`${what} is not available on the native back end`);
}

/** A value the SDK refuses while it encodes arguments (a wrong type, a
 * member that does not fit). Private: a union tries the next member only on
 * this, and only this is reported as an invalid argument; an error thrown by
 * user code (a getter, a proxy, a nested BAML call) passes through
 * unchanged. */
export class ArgError extends TypeError {
  /** The path to the refused value inside the argument (`.tags`, `[1]`),
   * outermost first: each container adds its part as the error leaves it,
   * in a `catch` (nothing on the success path). */
  where: string[] = [];
  /** The parameter, where the encoder of several arguments sets it. */
  param: string | undefined = undefined;
}

/** `e` left the field `name` of a class value. */
export function atField(e: unknown, name: string): void {
  if (e instanceof ArgError) e.where.unshift(`.${name}`);
}

/** `e` left item `i` of a list or tuple. */
export function atIndex(e: unknown, i: number): void {
  if (e instanceof ArgError) e.where.unshift(`[${i}]`);
}

/** `e` left the entry of key `k` of a map: its value, else (`keyOk` false)
 * the key itself. */
export function atEntry(e: unknown, k: unknown, keyOk: boolean): void {
  if (!(e instanceof ArgError)) return;
  let text = JSON.stringify(k) ?? String(k);
  if (text.length > 40) text = `${text.slice(0, 37)}...`;
  e.where.unshift(keyOk ? `[${text}]` : ` (key ${text})`);
}

/** `e` with the path to the refused value: `.tags[1]: expected a string,
 * got number 7`. */
export function whereText(e: ArgError): string {
  return e.where.length === 0 ? e.message : `${e.where.join("")}: ${e.message}`;
}

/** A `baml.json.json` position: the value must be json, as today's back end
 * checks it (`null`, booleans, finite numbers, bigints, strings, arrays of
 * json and plain objects, at most 256 levels deep). Throws ArgError naming
 * the first place that is not json. */
export function checkJson(v: unknown): void {
  const stack: [unknown, string, number][] = [[v, "$", 0]];
  while (stack.length > 0) {
    const [x, at, depth] = stack.pop()!;
    if (depth > 256) throw new ArgError(`a json value is nested too deeply (at ${at})`);
    if (x === null || typeof x === "boolean" || typeof x === "string" || typeof x === "bigint") continue;
    if (typeof x === "number") {
      if (!Number.isFinite(x)) throw new ArgError(`a json value cannot hold ${x} (at ${at}): NaN and infinities are not json`);
      continue;
    }
    if (Array.isArray(x)) {
      for (let k = x.length - 1; k >= 0; k--) stack.push([x[k], `${at}[${k}]`, depth + 1]);
      continue;
    }
    if (
      typeof x === "object" &&
      x !== null &&
      typeof (x as { _kind?: unknown })._kind === "number" &&
      ((x as { _kind: number })._kind === 4 || (x as { _kind: number })._kind === 5)
    ) {
      continue;
    }
    if (typeof x === "object" && (Object.getPrototypeOf(x) === Object.prototype || Object.getPrototypeOf(x) === null)) {
      for (const [k, y] of Object.entries(x as Record<string, unknown>)) stack.push([y, `${at}[${JSON.stringify(k)}]`, depth + 1]);
      continue;
    }
    throw new ArgError(`${describeValue(x)} is not a json value (at ${at})`);
  }
}

/** An argument the encoder could not write (wrong type, out of range),
 * with where: `p.tags[1]: expected a string, got number 7`. */
export function badArgument(fqn: string, err: unknown, param?: string): unknown {
  if (!(err instanceof ArgError)) return err;
  const p = param ?? err.param;
  const where = p === undefined ? whereText(err) : `${p}${err.where.join("")}: ${err.message}`;
  return new TypeError(`${fqn}: invalid argument: ${where}`);
}

// ---------------------------------------------------------------------------
// Bytes. Integers are little-endian; an i64 crosses as two 32-bit halves
// so BAML `int` stays a JS number.
// ---------------------------------------------------------------------------

const TWO32 = 4294967296;
const TWO63 = 9223372036854775808; // 2^63, exact as a double
const B0 = BigInt(0);
const B8 = BigInt(8);
const BFF = BigInt(255);
const I64_MIN = -(BigInt(2) ** BigInt(63));
const I64_MAX = BigInt(2) ** BigInt(63) - BigInt(1);
const B32 = BigInt(32);
const MASK32 = BigInt(4294967295);

/** An own enumerable property (inherited and non-enumerable properties are not fields). */
export function own(v: any, k: string): any {
  return v !== null && v !== undefined && Object.prototype.propertyIsEnumerable.call(v, k) ? v[k] : undefined;
}

export class Writer {
  buf!: Buffer;
  dv!: DataView;
  cap = 0;
  p = 0;

  constructor(cap = 1024) {
    this.alloc(cap);
  }

  private alloc(cap: number): void {
    this.buf = Buffer.allocUnsafeSlow(cap);
    this.dv = new DataView(this.buf.buffer, this.buf.byteOffset, cap);
    this.cap = cap;
  }

  reset(): this {
    this.p = 0;
    return this;
  }

  /** The bytes written so far (a view: valid until the next `reset`). */
  bytes(): Buffer {
    return this.buf.subarray(0, this.p);
  }

  ensure(n: number): void {
    if (this.p + n > this.cap) this.grow(n);
  }

  private grow(n: number): void {
    let c = this.cap * 2;
    while (c < this.p + n) c *= 2;
    const old = this.buf;
    this.alloc(c);
    old.copy(this.buf, 0, 0, this.p);
  }

  u8(x: number): void {
    this.ensure(1);
    this.buf[this.p++] = x;
  }

  bool(x: unknown): void {
    if (typeof x !== "boolean") throw new ArgError(`expected a boolean, got ${describeValue(x)}`);
    this.ensure(1);
    this.buf[this.p++] = x ? 1 : 0;
  }

  u32(x: number): void {
    this.ensure(4);
    this.dv.setUint32(this.p, x, true);
    this.p += 4;
  }

  /** An int: a whole number in [-2^63, 2^63), or a bigint in the i64 range. */
  i64(x: unknown): void {
    if (typeof x === "number" && Number.isInteger(x) && !Number.isSafeInteger(x) && x >= -TWO63 && x < TWO63) {
      x = BigInt(x);
    }
    if (typeof x === "bigint") {
      if (x < I64_MIN || x > I64_MAX) throw new ArgError(`expected int, got ${x} (outside the 64-bit range)`);
      this.ensure(8);
      const u = BigInt.asUintN(64, x);
      this.dv.setUint32(this.p, Number(u & MASK32), true);
      this.dv.setUint32(this.p + 4, Number(u >> B32), true);
      this.p += 8;
      return;
    }
    if (typeof x !== "number" || !Number.isSafeInteger(x)) {
      throw new ArgError(`expected int, got ${describeValue(x)}`);
    }
    this.ensure(8);
    const dv = this.dv;
    const p = this.p;
    dv.setUint32(p, x >>> 0, true);
    dv.setInt32(p + 4, Math.floor(x / TWO32), true);
    this.p = p + 8;
  }

  f64(x: unknown): void {
    if (typeof x !== "number") throw new ArgError(`expected a number, got ${describeValue(x)}`);
    this.ensure(8);
    this.dv.setFloat64(this.p, x, true);
    this.p += 8;
  }

  /** `len` then UTF-8. An ASCII loop beats `utf8Write` 2x on short strings;
   * it falls back on the first non-ASCII character. */
  str(s: unknown): void {
    if (typeof s !== "string") throw new ArgError(`expected a string, got ${describeValue(s)}`);
    const n = s.length;
    this.ensure(4 + n * 3);
    const b = this.buf;
    const start = this.p + 4;
    let p = start;
    for (let i = 0; i < n; i++) {
      const c = s.charCodeAt(i);
      if (c >= 0x80) {
        if (typeof (s as any).isWellFormed === "function" && !(s as any).isWellFormed()) {
          throw new ArgError("expected a string, got one with a lone surrogate");
        }
        p = start + (b as any).utf8Write(s, start);
        break;
      }
      b[p++] = c;
    }
    this.dv.setUint32(this.p, p - start, true);
    this.p = p;
  }

  bytesValue(x: unknown): void {
    if (!(x instanceof Uint8Array)) throw new ArgError(`expected a Uint8Array, got ${describeValue(x)}`);
    this.u32(x.length);
    this.ensure(x.length);
    this.buf.set(x, this.p);
    this.p += x.length;
  }

  /** `u8` sign, `len`, magnitude little-endian. */
  bigint(x: unknown): void {
    if (typeof x !== "bigint") throw new ArgError(`expected a bigint, got ${describeValue(x)}`);
    let v = x;
    const neg = v < B0;
    if (neg) v = -v;
    const mag: number[] = [];
    while (v > B0) {
      mag.push(Number(v & BFF));
      v >>= B8;
    }
    this.u8(neg ? 1 : 0);
    this.u32(mag.length);
    this.ensure(mag.length);
    for (const byte of mag) this.buf[this.p++] = byte;
  }

  raw(b: Uint8Array): void {
    this.ensure(b.length);
    this.buf.set(b, this.p);
    this.p += b.length;
  }

  /** A `u64` (a handle, a host function id, a host value token). */
  u64(x: bigint | number): void {
    const v = BigInt(x);
    this.ensure(8);
    this.dv.setUint32(this.p, Number(v & MASK32), true);
    this.dv.setUint32(this.p + 4, Number((v >> B32) & MASK32), true);
    this.p += 8;
  }
}

export class Reader {
  buf: Buffer;
  dv: DataView;
  p = 0;

  constructor(buf: Buffer) {
    this.buf = buf;
    this.dv = new DataView(buf.buffer, buf.byteOffset, buf.length);
  }

  u8(): number {
    return this.buf[this.p++];
  }

  bool(): boolean {
    return this.buf[this.p++] !== 0;
  }

  u32(): number {
    const v = this.dv.getUint32(this.p, true);
    this.p += 4;
    return v;
  }

  i64(): number {
    const dv = this.dv;
    const p = this.p;
    this.p = p + 8;
    return dv.getInt32(p + 4, true) * TWO32 + dv.getUint32(p, true);
  }

  f64(): number {
    const v = this.dv.getFloat64(this.p, true);
    this.p += 8;
    return v;
  }

  str(): string {
    const n = this.u32();
    const p = this.p;
    this.p = p + n;
    return (this.buf as any).utf8Slice(p, p + n);
  }

  /** A copy: the buffer behind the reader is reused. */
  bytesValue(): Uint8Array {
    const n = this.u32();
    const p = this.p;
    this.p = p + n;
    return new Uint8Array(this.buf.subarray(p, p + n));
  }

  u64(): bigint {
    const lo = this.dv.getUint32(this.p, true);
    const hi = this.dv.getUint32(this.p + 4, true);
    this.p += 8;
    return (BigInt(hi) << B32) | BigInt(lo);
  }

  bigint(): bigint {
    const neg = this.u8() !== 0;
    const n = this.u32();
    let v = B0;
    for (let i = n - 1; i >= 0; i--) v = (v << B8) | BigInt(this.buf[this.p + i]);
    this.p += n;
    return neg ? -v : v;
  }
}

/** Arrays decoded from a BAML tuple: JavaScript has no tuples, so one sent
 * back through `unknown` allocates a BAML tuple rather than a list. */
const tuples = new WeakSet<object>();
const tupleTypes = new WeakMap<object, Uint8Array>();

/** `items`, marked as a BAML tuple. */
export function tupleValue<T extends unknown[]>(items: T): T {
  tuples.add(items);
  return items;
}

export function isTupleValue(v: object): boolean {
  return tuples.has(v);
}

/** `m[k] = v` that keeps a key named `__proto__` as an own property. */
export function setKey(m: Record<string, unknown>, k: string, v: unknown): void {
  if (k === "__proto__") Object.defineProperty(m, k, { value: v, enumerable: true, writable: true, configurable: true });
  else m[k] = v;
}

export function describeValue(x: unknown): string {
  if (x === null) return "null";
  if (Array.isArray(x)) return "an array";
  if (typeof x === "object") return Object.getPrototypeOf(x)?.constructor?.name ?? "an object";
  return `${typeof x} ${String(x).slice(0, 40)}`;
}

/** A class instance the SDK has no class for (a runtime error class of the
 * library, for example): its BAML name and fields. */
export class NativeObject {
  constructor(
    readonly className: string,
    readonly fields: Record<string, unknown>,
  ) {
    for (const k of Object.keys(fields)) {
      if (k !== "className" && k !== "fields") setKey(this as any, k, fields[k]);
    }
  }
}

// ---------------------------------------------------------------------------
// Type metadata registry (populated by `_baml_codecs.ts` and `State.bind`).
// ---------------------------------------------------------------------------

export interface Registry {
  enumVals: Map<number, readonly unknown[]>;
  classQn: Map<unknown, string>;
  types: any[];
  names: Record<string, [() => any, string]>;
  classMethods: Record<string, readonly string[]>;
  bad: Set<string>;
  handleClass: Map<number, any>;
  handleTid: Map<unknown, number>;
  handleWithMethods: Set<unknown>;
  fnParamLayout: Record<string, readonly [string, boolean][]>;
}

export const registry: Registry = {
  /** Type id -> host enum values in declaration order. */
  enumVals: new Map<number, readonly unknown[]>(),
  /** Host class -> describe name. */
  classQn: new Map<unknown, string>(),
  /** The library's types (describe). */
  types: [] as any[],
  /** describe name -> [host class or enum getter, BAML name]. */
  names: {} as Record<string, [() => any, string]>,
  /** describe name -> own generated instance-method field names of that class. */
  classMethods: {} as Record<string, readonly string[]>,
  /** describe names of the classes and enums that differ in the library. */
  bad: new Set<string>(),
  /** Type id of an opaque class -> its host class (values are handles). */
  handleClass: new Map<number, any>(),
  /** Host class of an opaque class -> its type id. */
  handleTid: new Map<unknown, number>(),
  /** Host classes of handle values whose constructor sets up instance methods. */
  handleWithMethods: new Set<unknown>(),
  /** Canonical function type key -> [[paramName, isOptional], ...] for callbacks with optional params. */
  fnParamLayout: {} as Record<string, readonly [string, boolean][]>,
};

export const hooks = {
  /** Returns the BAML class name of a `BamlRef`, if any. */
  refClassName: null as ((v: unknown) => string | undefined) | null,
};

// ---------------------------------------------------------------------------
// Argument frames: what one call's argument bytes send that must outlive the
// encode (host functions registered for it, handles it pins, host value
// tokens it counts).
// ---------------------------------------------------------------------------

export interface ArgFrame {
  /** Host function ids registered by these bytes. */
  hostFns: number[];
  /** Handle owners pinned by these bytes (unpinned when the call ends). */
  pins: any[];
  /** Host value tokens these bytes send (counted when the library takes them). */
  tokens: bigint[];
  /** Handle owners pinned until the call ends (a function value's target). */
  keep?: any[];
}

const frames: ArgFrame[] = [];

export function beginArgs(): void {
  frames.push({ hostFns: [], pins: [], tokens: [] });
}

/** The frame being encoded (null outside an argument encode). */
export function currentFrame(): ArgFrame | null {
  return frames.length > 0 ? frames[frames.length - 1] : null;
}

/** Ends the encode: the frame goes to the call that sends the bytes. */
export function takeArgs(): ArgFrame {
  return frames.pop() ?? { hostFns: [], pins: [], tokens: [] };
}

/** Called when the arguments failed to encode: the frame's effects are undone. */
export const frameHooks = {
  abort: null as unknown as (f: ArgFrame) => void,
};

export function abortArgs(): void {
  const f = frames.pop();
  if (f !== undefined && frameHooks.abort !== null) frameHooks.abort(f);
}

export function markArgs(): [number, number, number] {
  const f = currentFrame();
  if (f === null) return [0, 0, 0];
  return [f.hostFns.length, f.pins.length, f.tokens.length];
}

export function rollbackArgs(mark: [number, number, number]): void {
  const f = currentFrame();
  if (f === null) return;
  const partial: ArgFrame = {
    hostFns: f.hostFns.splice(mark[0]),
    pins: f.pins.splice(mark[1]),
    tokens: f.tokens.splice(mark[2]),
  };
  if (
    (partial.hostFns.length > 0 || partial.pins.length > 0 || partial.tokens.length > 0) &&
    frameHooks.abort !== null
  ) {
    frameHooks.abort(partial);
  }
}

let hostToName: Map<unknown, string> | null = null;
let typeByName: Map<string, any> | null = null;

/** Resets what is derived from one build of the library (at load). */
export function resetDerived(): void {
  hostToName = null;
  typeByName = null;
}

/** The describe name of a generated class, from its host class. */
export function nameOfHost(cls: unknown): string | undefined {
  if (hostToName === null) {
    hostToName = new Map();
    for (const qn of Object.keys(registry.names)) {
      const h = hostType(qn);
      if (typeof h === "function") hostToName.set(h, qn);
    }
  }
  return hostToName.get(cls);
}

export function describedType(qn: string): any {
  if (typeByName === null) {
    typeByName = new Map();
    for (const t of registry.types) typeByName.set(t.qualified_name, t);
  }
  return typeByName.get(qn);
}

/** Sentinel returned for an omitted optional argument (wire slot tag 14). */
export const OMITTED: unique symbol = Symbol("baml.omitted");

export function hostType(qn: string): any {
  const entry = registry.names[qn];
  if (entry === undefined) return undefined;
  try {
    return entry[0]();
  } catch {
    return undefined;
  }
}

export function fqnOf(qn: string): string {
  return registry.names[qn]?.[1] ?? qn;
}

export function instanceByName(qn: string, fields: Record<string, unknown>): unknown {
  const cls = registry.bad.has(qn) ? undefined : hostType(qn);
  if (typeof cls === "function" && !(typeof (cls as any).$bamlQn === "string" && (cls as any).$bamlQn.length > 0)) {
    if (!registry.classQn.has(cls)) registry.classQn.set(cls, qn);
    const methods = registry.classMethods[qn];
    const o = methods !== undefined && methods.length > 0 ? new cls({}) : Object.create(cls.prototype);
    for (const k of Object.keys(fields)) setKey(o, k, fields[k]);
    return o;
  }
  return new NativeObject(fqnOf(qn), fields);
}

export function enumValue(tid: number, idx: number): unknown {
  const vals = registry.enumVals.get(tid);
  if (vals !== undefined) return vals[idx];
  const t = registry.types[tid];
  return enumByName(t.qualified_name, t.variants[idx]);
}

export function enumByName(qn: string, variant: string): unknown {
  const e = hostType(qn);
  if (e !== undefined && e !== null && typeof e === "object" && variant in e) return e[variant];
  return variant;
}

export function classNameOf(value: unknown): string | undefined {
  if (hooks.refClassName !== null) {
    const rn = hooks.refClassName(value);
    if (rn !== undefined) return rn;
  }
  if (value instanceof NativeObject) return value.className;
  if (value !== null && typeof value === "object") {
    const qn = registry.classQn.get(Object.getPrototypeOf(value)?.constructor);
    if (qn !== undefined) return fqnOf(qn);
  }
  return undefined;
}

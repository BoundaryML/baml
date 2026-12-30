// @ts-nocheck: runtime code, checked by the generator's tests; this keeps a
// project's stricter tsconfig flags from failing on it.
// Runtime of a BAML SDK generated with `backend = "native"`: the parts that
// do not touch the library. Errors, the byte writer and reader, and the
// self-describing form. The same file for every program; `_baml_codecs.ts`
// (generated) builds on it, `_baml_native.ts` runs the calls.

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

export class BamlCycleError extends BamlError {
  readonly isCycleError = true;
  constructor(message: string, detail?: BamlErrorDetail) {
    super(message, detail);
    this.name = "BamlCycleError";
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

/** An argument the encoder could not write (wrong type, out of range). */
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
// (2.5x faster than BigInt, measured), so BAML `int` stays a JS number.
// ---------------------------------------------------------------------------

const TWO32 = 4294967296;
const TWO63 = 9223372036854775808; // 2^63, exact as a double
// BigInt() rather than literals: targets below ES2020 have no `1n`.
const B0 = BigInt(0);
const B8 = BigInt(8);
const BFF = BigInt(255);
const I64_MIN = -(BigInt(2) ** BigInt(63));
const I64_MAX = BigInt(2) ** BigInt(63) - BigInt(1);
const B32 = BigInt(32);
const MASK32 = BigInt(4294967295);

/** `v[k]` when `k` is `v`'s own property (never an inherited one such as
 * `toString`), else `undefined`. */
/** An own enumerable property (as today's SDK reads fields and options:
 * inherited and non-enumerable properties are not fields). */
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

  /** An int, as today's SDK accepts it: a whole number in [-2^63, 2^63)
   * (a double above 2^53 is still an exact integer, just a sparse one), or a
   * bigint in the i64 range. */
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
        // A lone surrogate is not text: refuse it, as today's SDK does.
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

  /** `u8` sign, `len`, magnitude little-endian. A bigint parameter takes a
   * bigint, as today's SDK. */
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

  /** A list of ints: its length, then each element as `i64` takes it, with
   * room reserved once (a safe integer is written here, anything else goes
   * through `i64`, which converts or refuses it). */
  i64List(v: readonly unknown[]): void {
    const n = v.length;
    this.ensure(4 + n * 8);
    let dv = this.dv;
    let p = this.p;
    dv.setUint32(p, n, true);
    p += 4;
    for (let i = 0; i < n; i++) {
      const x = v[i];
      if (typeof x === "number" && Number.isSafeInteger(x)) {
        dv.setUint32(p, x >>> 0, true);
        dv.setInt32(p + 4, Math.floor(x / TWO32), true);
        p += 8;
      } else {
        this.p = p;
        try {
          this.i64(x);
        } catch (e) {
          atIndex(e, i);
          throw e;
        }
        dv = this.dv;
        p = this.p;
      }
    }
    this.p = p;
  }

  /** A list of floats, as `f64` takes each. */
  f64List(v: readonly unknown[]): void {
    const n = v.length;
    this.ensure(4 + n * 8);
    const dv = this.dv;
    let p = this.p;
    dv.setUint32(p, n, true);
    p += 4;
    for (let i = 0; i < n; i++) {
      const x = v[i];
      if (typeof x !== "number") {
        this.p = p;
        try {
          this.f64(x);
        } catch (e) {
          atIndex(e, i);
          throw e;
        }
      }
      dv.setFloat64(p, x as number, true);
      p += 8;
    }
    this.p = p;
  }

  /** A list of booleans, as `bool` takes each. */
  boolList(v: readonly unknown[]): void {
    const n = v.length;
    this.ensure(4 + n);
    const b = this.buf;
    this.dv.setUint32(this.p, n, true);
    let p = this.p + 4;
    for (let i = 0; i < n; i++) {
      const x = v[i];
      if (typeof x !== "boolean") {
        this.p = p;
        try {
          this.bool(x);
        } catch (e) {
          atIndex(e, i);
          throw e;
        }
      }
      b[p++] = x ? 1 : 0;
    }
    this.p = p;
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

/** The arrays decoded from a BAML tuple: JavaScript has no tuples, so one
 * sent back through `unknown` (or anywhere a value is self-described) is
 * written as a tuple, as today's back end does, not as a list. */
const tuples = new WeakSet<object>();

/** `items`, marked as a BAML tuple. */
export function tupleValue<T extends unknown[]>(items: T): T {
  tuples.add(items);
  return items;
}

// The codecs of the primitive types, which a generated function names for
// its parameters and result (`e_int`, `d_str`, ...).
export const e_int = (v: unknown, w: Writer): void => w.i64(v);
export const e_float = (v: unknown, w: Writer): void => w.f64(v);
export const e_bool = (v: unknown, w: Writer): void => w.bool(v);
export const e_str = (v: unknown, w: Writer): void => w.str(v);
export const e_bytes = (v: unknown, w: Writer): void => w.bytesValue(v);
export const e_bigint = (v: unknown, w: Writer): void => w.bigint(v);
export const d_int = (r: Reader): number => r.i64();
export const d_float = (r: Reader): number => r.f64();
export const d_bool = (r: Reader): boolean => r.bool();
export const d_str = (r: Reader): string => r.str();
export const d_bytes = (r: Reader): Uint8Array => r.bytesValue();
export const d_bigint = (r: Reader): bigint => r.bigint();
export const d_null = (_r: Reader): null => null;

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
    // Copy fields as convenience properties without overwriting the metadata
    // properties (`className` and `fields`); all original fields remain in `fields`.
    for (const k of Object.keys(fields)) {
      if (k !== "className" && k !== "fields") setKey(this as any, k, fields[k]);
    }
  }
}

// ---------------------------------------------------------------------------
// The self-describing form, and the registry it needs (filled when the
// library loads: type ids belong to one build of it).
// ---------------------------------------------------------------------------

/** The registry's shape (written out for `isolatedDeclarations`). */
export interface Registry {
  sdClass: Map<unknown, [Uint8Array, (v: any, w: Writer) => void]>;
  classDec: Map<number, (r: Reader) => unknown>;
  enumVals: Map<number, readonly unknown[]>;
  classQn: Map<unknown, string>;
  types: any[];
  names: Record<string, [() => any, string]>;
  classMethods: Record<string, readonly string[]>;
  bad: Set<string>;
  handleClass: Map<number, any>;
  handleTid: Map<unknown, number>;
  handleWithMethods: Set<unknown>;
}

export const registry: Registry = {
  /** Host class -> [tag 10 + type id prefix, typed encoder]. */
  sdClass: new Map<unknown, [Uint8Array, (v: any, w: Writer) => void]>(),
  /** Type id -> typed decoder. */
  classDec: new Map<number, (r: Reader) => unknown>(),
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
  /** describe names of the classes and enums that differ in the library (or
   * reach one that does): their values are built by name, never with the
   * SDK's layout or class. */
  bad: new Set<string>(),
  /** Type id of an opaque class -> its host class (values are handles). */
  handleClass: new Map<number, any>(),
  /** Host class of an opaque class -> its type id. */
  handleTid: new Map<unknown, number>(),
  /** Host classes of handle values whose constructor sets up instance
   * methods (built with `new C({})`, not `Object.create`). */
  handleWithMethods: new Set<unknown>(),
};

/** What the self-describing form needs from the part of the runtime that
 * owns the library (`_baml_native.ts` fills it when it loads): handles and
 * host values belong to one load of the library. */
export const hooks = {
  /** An object of host class `cls` owning handle `id`. */
  handleObj: null as unknown as (cls: any, id: bigint) => unknown,
  /** The handle a value holds, pinned for the call being encoded; undefined
   * when it holds none. */
  handleId: null as unknown as (v: unknown) => bigint | undefined,
  /** A handle the library sent with no type (tag 12). */
  untypedHandle: null as unknown as (id: bigint, kind: number) => unknown,
  isHostValue: null as unknown as (v: unknown) => boolean,
  hostValueBytes: null as unknown as (v: unknown, w: Writer) => void,
  hostValueOfToken: null as unknown as (token: bigint) => unknown,
  /** Bridge3 v6: encodes a `BamlRef` / `FnRef` as `TAG_REF_HANDLE (19)`. Returns true if handled. */
  refHandleEncode: null as ((v: unknown, w: Writer) => boolean) | null,
  /** Bridge3 v6: wraps a `TAG_REF_HANDLE (19)` handle `(id, kind, tid, descTy)` into an interned proxy. */
  refHandleWrap: null as ((id: bigint, kind: number, tid: number, descTy?: any) => unknown) | null,
  /** Bridge3 v6: returns the BAML class name of a `BamlRef`, if any. */
  refClassName: null as ((v: unknown) => string | undefined) | null,
};

// ---------------------------------------------------------------------------
// Argument frames: what one call's argument bytes send that must outlive the
// encode (host functions registered for it, handles it pins, host value
// tokens it counts). A frame per encode: a getter on an argument can start
// another call, whose frame is opened and taken inside the outer encode.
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

/** Called when the arguments failed to encode: the frame's effects are undone
 * by whoever registered them (`onAbort`). */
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
function nameOfHost(cls: unknown): string | undefined {
  if (hostToName === null) {
    hostToName = new Map();
    for (const qn of Object.keys(registry.names)) {
      const h = hostType(qn);
      if (typeof h === "function") hostToName.set(h, qn);
    }
  }
  return hostToName.get(cls);
}

function describedType(qn: string): any {
  if (typeByName === null) {
    typeByName = new Map();
    for (const t of registry.types) typeByName.set(t.qualified_name, t);
  }
  return typeByName.get(qn);
}

/** Writes `v` in the typed form of a describe type: for a class the SDK has
 * no codec for (one reached only through `unknown`, or one that differs in
 * the library), read by field names. */
export function encodeTyped(t: any, v: any, w: Writer): void {
  switch (t.kind) {
    case "int":
      return w.i64(v);
    case "float":
      return w.f64(v);
    case "bool":
      return w.bool(v);
    case "string":
      return w.str(v);
    case "bytes":
      return w.bytesValue(v);
    case "bigint":
      return w.bigint(v);
    case "null":
      if (v !== null && v !== undefined) throw new ArgError(`expected null, got ${describeValue(v)}`);
      return;
    case "literal":
      if (t.bigint) {
        if (typeof v !== "bigint" || String(v) !== t.value) throw new ArgError(`expected ${t.value}n, got ${describeValue(v)}`);
        return w.bigint(v);
      }
      if (!(v === t.value || (typeof t.value === "number" && typeof v === "bigint" && v === BigInt(t.value)))) {
        throw new ArgError(`expected ${JSON.stringify(t.value)}, got ${describeValue(v)}`);
      }
      return;
    case "optional":
      if (v === null || v === undefined) return w.u8(0);
      w.u8(1);
      return encodeTyped(t.of, v, w);
    case "list": {
      if (!Array.isArray(v)) throw new ArgError(`expected an array, got ${describeValue(v)}`);
      const n = v.length;
      w.u32(n);
      for (let i = 0; i < n; i++) encodeTyped(t.of, v[i], w);
      return;
    }
    case "map": {
      const proto = v !== null && typeof v === "object" ? Object.getPrototypeOf(v) : undefined;
      if (proto !== Object.prototype && proto !== null) throw new ArgError(`expected a map, got ${describeValue(v)}`);
      const keys = Object.keys(v);
      w.u32(keys.length);
      for (const k of keys) {
        encodeTyped(t.key, t.key.kind === "int" || t.key.kind === "float" ? Number(k) : k, w);
        encodeTyped(t.value, v[k], w);
      }
      return;
    }
    case "tuple": {
      if (!Array.isArray(v) || v.length !== t.items.length) throw new ArgError(`expected a tuple of ${t.items.length}`);
      for (let i = 0; i < t.items.length; i++) encodeTyped(t.items[i], v[i], w);
      return;
    }
    case "class":
      return encodeInstance(registry.types[t.id], v, w);
    case "enum": {
      const vt = registry.types[t.id];
      const i = (vt.variants ?? []).indexOf(v);
      if (i < 0) throw new ArgError(`${describeValue(v)} is not a variant of ${vt.qualified_name}`);
      return w.u32(i);
    }
    case "union":
    case "unknown":
    case "interface":
      return encAny(v, w);
    case "host_value":
      return hooks.hostValueBytes(v, w);
  }
  throw new ArgError(`${describeValue(v)} cannot cross as ${t.kind}`);
}

function encodeInstance(t: any, v: any, w: Writer): void {
  if (v === null || typeof v !== "object") throw new ArgError(`expected a ${t.qualified_name}, got ${describeValue(v)}`);
  if (t.kind === "opaque") {
    const id = hooks.handleId(v);
    if (id === undefined) throw new ArgError(`${t.qualified_name} crosses as a handle: only a value the library returned can be sent back`);
    w.u64(id);
    return;
  }
  // A class that differs in the library (or reaches one that does) is never
  // sent, and neither is a value with a field the library's class lacks: a
  // renamed field would arrive as null and the SDK's value would be dropped,
  // with no error.
  const libNames: string[] = (t.fields ?? []).map((f: any) => f.name);
  const cls = hostType(t.qualified_name);
  const methodNames =
    typeof cls === "function" && v instanceof cls ? registry.classMethods[t.qualified_name] : undefined;
  const keys =
    methodNames === undefined ? Object.keys(v) : Object.keys(v).filter((k) => !methodNames.includes(k));
  const extra = keys.filter((k) => !libNames.includes(k));
  if (registry.bad.has(t.qualified_name) || extra.length > 0) {
    throw new ArgError(
      `${t.qualified_name} cannot be sent: the library was built from another version of the program ` +
        `(fields [${libNames}] in the library, [${keys}] in this value)`,
    );
  }
  for (const f of t.fields ?? []) {
    const x = own(v, f.name);
    if (x === undefined && f.type.kind !== "optional" && f.type.kind !== "null") {
      throw new ArgError(`${t.qualified_name} requires field \`${f.name}\``);
    }
    encodeTyped(f.type, x, w);
  }
}

export function encAny(v: unknown, w: Writer): void {
  if (v === null || v === undefined) {
    w.u8(0);
    return;
  }
  switch (typeof v) {
    case "boolean":
      w.u8(1);
      w.u8(v ? 1 : 0);
      return;
    case "number":
      // As today's SDK: a whole number in the i64 range is a BAML int (a
      // double above 2^53 is still an exact integer); anything else a float.
      if (Number.isInteger(v) && v >= -TWO63 && v < TWO63) {
        w.u8(2);
        w.i64(v);
      } else {
        w.u8(3);
        w.f64(v);
      }
      return;
    case "string":
      w.u8(4);
      w.str(v);
      return;
    case "bigint":
      // As today's SDK: a JS bigint is a BAML bigint, whatever its size, so
      // BAML code that matches on the type sees `bigint`.
      w.u8(6);
      w.bigint(v);
      return;
  }
  if (v instanceof Uint8Array) {
    w.u8(5);
    w.bytesValue(v);
    return;
  }
  if (hooks.refHandleEncode !== null && hooks.refHandleEncode(v, w)) {
    return;
  }
  if (hooks.isHostValue !== null && hooks.isHostValue(v)) {
    hooks.hostValueBytes(v, w);
    return;
  }
  if (typeof v === "function") {
    throw new ArgError("a function cannot cross as a self-described value (only as a whole parameter of a function type)");
  }
  if (Array.isArray(v)) {
    // By index: an Array subclass's own iterator is not what today reads.
    // An array the SDK decoded from a BAML tuple goes back as a tuple (tag
    // 9), as today's back end keeps it; any other array is a list.
    const n = v.length;
    w.u8(tuples.has(v) ? 9 : 7);
    w.u32(n);
    for (let i = 0; i < n; i++) encAny(v[i], w);
    return;
  }
  // The class comes from the prototype chain, never from an own property
  // (user data routinely has a `constructor` key). A subclass of a generated
  // class crosses as that class, as today.
  const own0 = Object.getPrototypeOf(v);
  for (let proto = own0; proto !== null && proto !== Object.prototype; proto = Object.getPrototypeOf(proto)) {
    const ctor = Object.getOwnPropertyDescriptor(proto, "constructor")?.value;
    // A value that crosses as a handle: tag 10, its type id, the handle.
    const htid = registry.handleTid.get(ctor);
    if (htid !== undefined) {
      const id = hooks.handleId(v);
      if (id === undefined) {
        throw new ArgError(`${describeValue(v)} crosses as a handle: only a value the library returned can be sent back`);
      }
      w.u8(10);
      w.u32(htid);
      w.u64(id);
      return;
    }
    const cls = registry.sdClass.get(ctor);
    if (cls !== undefined) {
      w.raw(cls[0]);
      cls[1](v, w);
      return;
    }
    // A generated class the SDK has no codec for (reached only through
    // `unknown`, or different in the library): written from describe, by
    // field names, when the library lists it.
    const qn = nameOfHost(ctor);
    if (qn !== undefined) {
      const t = describedType(qn);
      if (t === undefined || t.kind !== "class") {
        throw new ArgError(`${qn} cannot cross as a self-described value: the library does not list it`);
      }
      w.u8(10);
      w.u32(t.id);
      encodeInstance(t, v, w);
      return;
    }
  }
  // An instance of a class the SDK has no class for (a `baml.panics` value
  // read back): tag 10 when the library lists its class.
  if (v instanceof NativeObject) {
    const t = describedType(v.className);
    if (t !== undefined && t.kind === "class") {
      w.u8(10);
      w.u32(t.id);
      encodeInstance(t, v.fields, w);
      return;
    }
  }
  // A Map is not a map here, as today: only a plain object is.
  if (own0 === Object.prototype || own0 === null) {
    const keys = Object.keys(v as object);
    w.u8(8);
    w.u32(keys.length);
    for (const k of keys) {
      encAny(k, w);
      encAny((v as Record<string, unknown>)[k], w);
    }
    return;
  }
  throw new ArgError(
    `${describeValue(v)} cannot cross as a self-described value: the library lists no class for it`,
  );
}

export function decAny(r: Reader): unknown {
  const tag = r.u8();
  switch (tag) {
    case 0:
      return null;
    case 1:
      return r.bool();
    case 2:
      // As today's SDK: a BAML int is a number (it rounds above 2^53, as a
      // typed int does), so a result's type does not depend on its size.
      return r.i64();
    case 3:
      return r.f64();
    case 4:
      return r.str();
    case 5:
      // A Buffer, as today's SDK gives bytes through `unknown`.
      return Buffer.from(r.bytesValue().buffer);
    case 6:
      return r.bigint();
    case 7: {
      const n = r.u32();
      const out: unknown[] = new Array(n);
      for (let i = 0; i < n; i++) out[i] = decAny(r);
      return out;
    }
    case 8: {
      const n = r.u32();
      // No prototype, as today: a lookup keyed by user data never finds an
      // inherited `constructor` or `toString`.
      const out: Record<string, unknown> = Object.create(null);
      for (let i = 0; i < n; i++) {
        const k = decAny(r);
        setKey(out, String(k), decAny(r));
      }
      return out;
    }
    case 9: {
      const n = r.u32();
      const out: unknown[] = new Array(n);
      for (let i = 0; i < n; i++) out[i] = decAny(r);
      return tupleValue(out);
    }
    case 10:
      return decodeInstance(r.u32(), r);
    case 11: {
      const tid = r.u32();
      return enumValue(tid, r.u32());
    }
    case 13: {
      const name = r.str();
      const n = r.u32();
      const fields: Record<string, unknown> = {};
      for (let i = 0; i < n; i++) {
        const k = r.str();
        setKey(fields, k, decAny(r));
      }
      return instanceByName(name, fields);
    }
    case 14: {
      const name = r.str();
      return enumByName(name, r.str());
    }
    case 12: {
      const id = r.u64();
      return hooks.untypedHandle(id, r.u8());
    }
    case 17:
      return hooks.hostValueOfToken(r.u64());
    case 19: {
      const id = r.u64();
      const kind = r.u8();
      const tid = r.u32();
      if (hooks.refHandleWrap !== null) return hooks.refHandleWrap(id, kind, tid, undefined);
      return hooks.untypedHandle(id, kind);
    }
  }
  throw new Error(`unknown self-describing tag ${tag}`);
}

/** Reads a self-describing value at a position declared `t` (a describe
 * type, undefined when not known). At a union position the library writes
 * tag 16: a member index into the flat member list `describe` gives there,
 * then the value in that member's typed form (an empty list under
 * `string[] | int[]` says which member it is). Other tags are read as
 * `decAny` reads them, following `t` into lists, maps and tuples, whose
 * items may be union positions too. */
export function decAt(t: any, r: Reader): unknown {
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
  if (tag === 16) {
    if (k !== "union") throw new Error(`tag 16 (a union member) where the declared type is ${k}`);
    r.p++;
    return decodeTyped(t.members[r.u32()], r);
  }
  if (tag === 7 && k === "list") {
    r.p++;
    const n = r.u32();
    const out: unknown[] = new Array(n);
    for (let i = 0; i < n; i++) out[i] = decAt(t.of, r);
    return out;
  }
  if (tag === 8 && k === "map") {
    r.p++;
    const n = r.u32();
    const out: Record<string, unknown> = Object.create(null);
    for (let i = 0; i < n; i++) {
      const key = decAt(t.key, r);
      setKey(out, String(key), decAt(t.value, r));
    }
    return out;
  }
  if (tag === 9 && k === "tuple") {
    r.p++;
    const n = r.u32();
    const items = t.items ?? [];
    const out: unknown[] = new Array(n);
    for (let i = 0; i < n; i++) out[i] = decAt(items[i], r);
    return tupleValue(out);
  }
  return decAny(r);
}

export function decodeInstance(tid: number, r: Reader): unknown {
  const dec = registry.classDec.get(tid);
  if (dec !== undefined) return dec(r);
  const t = registry.types[tid];
  if (t !== undefined && t.kind === "opaque") {
    const cls = registry.handleClass.get(tid);
    const id = r.u64();
    return cls !== undefined ? hooks.handleObj(cls, id) : hooks.untypedHandle(id, 2);
  }
  const fields: Record<string, unknown> = {};
  for (const f of t.fields ?? []) setKey(fields, f.name, decodeTyped(f.type, r));
  return instanceByName(t.qualified_name, fields);
}

/** Reads a typed value against a `describe` type (for classes the SDK has
 * no codec for). */
export function decodeTyped(t: any, r: Reader): unknown {
  switch (t.kind) {
    case "int":
      return r.i64();
    case "float":
      return r.f64();
    case "bool":
      return r.bool();
    case "string":
      return r.str();
    case "bytes":
      return r.bytesValue();
    case "bigint":
      return r.bigint();
    case "null":
    case "never":
      return null;
    case "literal":
      return t.bigint ? r.bigint() : t.value;
    case "class":
      return decodeInstance(t.id, r);
    case "enum":
      return enumValue(t.id, r.u32());
    case "optional":
      return r.u8() ? decodeTyped(t.of, r) : null;
    case "list": {
      const n = r.u32();
      const out: unknown[] = new Array(n);
      for (let i = 0; i < n; i++) out[i] = decodeTyped(t.of, r);
      return out;
    }
    case "map": {
      const n = r.u32();
      const out: Record<string, unknown> = Object.create(null);
      for (let i = 0; i < n; i++) {
        const k = decodeTyped(t.key, r);
        setKey(out, String(k), decodeTyped(t.value, r));
      }
      return out;
    }
    case "tuple":
      return tupleValue(t.items.map((item: any) => decodeTyped(item, r)));
    case "union":
      return decodeTyped(t.members[r.u32()], r);
    case "host_value":
      r.u8();
      return hooks.hostValueOfToken(r.u64());
    case "function":
      return hooks.untypedHandle(r.u64(), 0);
  }
  return decAny(r);
}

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
  // The SDK's class only when the library's fields are the SDK's: a value
  // of a class that differs is a NativeObject with the library's fields.
  if (typeof cls === "function") {
    // So a thrown or panicked instance of it names its class.
    if (!registry.classQn.has(cls)) registry.classQn.set(cls, qn);
    // Construct classes whose constructor binds own instance-method fields;
    // otherwise skip the constructor and assign fields directly.
    const methods = registry.classMethods[qn];
    const o = methods !== undefined && methods.length > 0 ? new cls({}) : Object.create(cls.prototype);
    // Not `Object.assign`: a field named `__proto__` must stay a field.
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

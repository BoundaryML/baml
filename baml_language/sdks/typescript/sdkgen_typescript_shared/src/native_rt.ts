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
export function badArgument(fqn: string, err: unknown): TypeError {
  const msg = err instanceof Error ? err.message : String(err);
  return new TypeError(`${fqn}: invalid argument: ${msg}`);
}

// ---------------------------------------------------------------------------
// Bytes. Integers are little-endian; an i64 crosses as two 32-bit halves
// (2.5x faster than BigInt, measured), so BAML `int` stays a JS number.
// ---------------------------------------------------------------------------

const TWO32 = 4294967296;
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
export function own(v: any, k: string): any {
  return v !== null && v !== undefined && Object.prototype.hasOwnProperty.call(v, k) ? v[k] : undefined;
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
    if (typeof x !== "boolean") throw new TypeError(`expected a boolean, got ${describeValue(x)}`);
    this.ensure(1);
    this.buf[this.p++] = x ? 1 : 0;
  }

  u32(x: number): void {
    this.ensure(4);
    this.dv.setUint32(this.p, x, true);
    this.p += 4;
  }

  /** An int: a number within ±(2^53 - 1) (beyond, a number is not exact),
   * or a bigint within the i64 range, as today's SDK accepts them. */
  i64(x: unknown): void {
    if (typeof x === "bigint") {
      if (x < I64_MIN || x > I64_MAX) throw new TypeError(`expected int, got ${x} (outside the 64-bit range)`);
      this.ensure(8);
      const u = BigInt.asUintN(64, x);
      this.dv.setUint32(this.p, Number(u & MASK32), true);
      this.dv.setUint32(this.p + 4, Number(u >> B32), true);
      this.p += 8;
      return;
    }
    if (typeof x !== "number" || !Number.isSafeInteger(x)) {
      throw new TypeError(`expected int, got ${describeValue(x)}`);
    }
    this.ensure(8);
    const dv = this.dv;
    const p = this.p;
    dv.setUint32(p, x >>> 0, true);
    dv.setInt32(p + 4, Math.floor(x / TWO32), true);
    this.p = p + 8;
  }

  f64(x: unknown): void {
    if (typeof x !== "number") throw new TypeError(`expected a number, got ${describeValue(x)}`);
    this.ensure(8);
    this.dv.setFloat64(this.p, x, true);
    this.p += 8;
  }

  /** `len` then UTF-8. An ASCII loop beats `utf8Write` 2x on short strings;
   * it falls back on the first non-ASCII character. */
  str(s: unknown): void {
    if (typeof s !== "string") throw new TypeError(`expected a string, got ${describeValue(s)}`);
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
          throw new TypeError("expected a string, got one with a lone surrogate");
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
    if (!(x instanceof Uint8Array)) throw new TypeError(`expected a Uint8Array, got ${describeValue(x)}`);
    this.u32(x.length);
    this.ensure(x.length);
    this.buf.set(x, this.p);
    this.p += x.length;
  }

  /** `u8` sign, `len`, magnitude little-endian. A bigint parameter takes a
   * bigint, as today's SDK. */
  bigint(x: unknown): void {
    if (typeof x !== "bigint") throw new TypeError(`expected a bigint, got ${describeValue(x)}`);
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

  /** An i64 as a number when it is exact, else as a bigint (self-described
   * ints, as today's SDK gives them). */
  i64Exact(): number | bigint {
    const dv = this.dv;
    const p = this.p;
    const hi = dv.getInt32(p + 4, true);
    const lo = dv.getUint32(p, true);
    this.p = p + 8;
    const n = hi * TWO32 + lo;
    if (Number.isSafeInteger(n)) return n;
    return (BigInt(hi) << B32) | BigInt(lo);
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

  bigint(): bigint {
    const neg = this.u8() !== 0;
    const n = this.u32();
    let v = B0;
    for (let i = n - 1; i >= 0; i--) v = (v << B8) | BigInt(this.buf[this.p + i]);
    this.p += n;
    return neg ? -v : v;
  }
}

/** `m[k] = v` that keeps a key named `__proto__` as an own property. */
export function setKey(m: Record<string, unknown>, k: string, v: unknown): void {
  if (k === "__proto__") Object.defineProperty(m, k, { value: v, enumerable: true, writable: true, configurable: true });
  else m[k] = v;
}

export function describeValue(x: unknown): string {
  if (x === null) return "null";
  if (Array.isArray(x)) return "an array";
  if (typeof x === "object") return (x as object).constructor?.name ?? "an object";
  return `${typeof x} ${String(x).slice(0, 40)}`;
}

/** A class instance the SDK has no class for (a runtime error class of the
 * library, for example): its BAML name and fields. */
export class NativeObject {
  constructor(
    readonly className: string,
    readonly fields: Record<string, unknown>,
  ) {
    for (const k of Object.keys(fields)) setKey(this as any, k, fields[k]);
  }
}

// ---------------------------------------------------------------------------
// The self-describing form, and the registry it needs (filled when the
// library loads: type ids belong to one build of it).
// ---------------------------------------------------------------------------

export const registry = {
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
};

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
      if (Number.isInteger(v)) {
        if (!Number.isSafeInteger(v)) {
          throw new TypeError(`${v} is beyond 2^53 and not exact as an int: pass a bigint`);
        }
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
      if (v >= I64_MIN && v <= I64_MAX) {
        w.u8(2);
        w.i64(v);
      } else {
        w.u8(6);
        w.bigint(v);
      }
      return;
  }
  if (v instanceof Uint8Array) {
    w.u8(5);
    w.bytesValue(v);
    return;
  }
  if (Array.isArray(v)) {
    w.u8(7);
    w.u32(v.length);
    for (const x of v) encAny(x, w);
    return;
  }
  const ctor = (v as object).constructor;
  const cls = registry.sdClass.get(ctor);
  if (cls !== undefined) {
    w.raw(cls[0]);
    cls[1](v, w);
    return;
  }
  if (v instanceof Map) {
    w.u8(8);
    w.u32(v.size);
    for (const [k, x] of v) {
      encAny(k, w);
      encAny(x, w);
    }
    return;
  }
  if (ctor === Object || ctor === undefined) {
    const keys = Object.keys(v as object);
    w.u8(8);
    w.u32(keys.length);
    for (const k of keys) {
      encAny(k, w);
      encAny((v as Record<string, unknown>)[k], w);
    }
    return;
  }
  throw new TypeError(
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
      return r.i64Exact();
    case 3:
      return r.f64();
    case 4:
      return r.str();
    case 5:
      return r.bytesValue();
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
      const out: Record<string, unknown> = {};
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
      return out;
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
  }
  throw new Error(`unknown self-describing tag ${tag}`);
}

export function decodeInstance(tid: number, r: Reader): unknown {
  const dec = registry.classDec.get(tid);
  if (dec !== undefined) return dec(r);
  const t = registry.types[tid];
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
      return t.value;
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
      const out: Record<string, unknown> = {};
      for (let i = 0; i < n; i++) {
        const k = decodeTyped(t.key, r);
        setKey(out, String(k), decodeTyped(t.value, r));
      }
      return out;
    }
    case "tuple":
      return t.items.map((item: any) => decodeTyped(item, r));
    case "union":
      return decodeTyped(t.members[r.u32()], r);
  }
  return decAny(r);
}

function hostType(qn: string): any {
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
  const cls = hostType(qn);
  if (typeof cls === "function") {
    // So a thrown or panicked instance of it names its class.
    if (!registry.classQn.has(cls)) registry.classQn.set(cls, qn);
    const o = Object.create(cls.prototype);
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
  if (value instanceof NativeObject) return value.className;
  if (value !== null && typeof value === "object") {
    const qn = registry.classQn.get((value as object).constructor);
    if (qn !== undefined) return fqnOf(qn);
  }
  return undefined;
}

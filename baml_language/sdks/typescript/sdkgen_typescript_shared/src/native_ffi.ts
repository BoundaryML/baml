// @ts-nocheck: runtime code, checked by the generator's tests; this keeps a
// project's stricter tsconfig flags from failing on it.
// The C functions of a BAML library built with `baml build --shared`
// (`baml_lib.h`), behind one small interface so another FFI (Bun, Deno,
// Node's built-in `node:ffi`) or Wasm host can plug in cleanly. Today:
// koffi, the only native dependency of a native-back-end SDK.

import { createRequire } from "node:module";
import * as path from "node:path";

/** Program metadata shape shared with the Wasm runtime (`BamlProgramInfo`). */
export interface BamlProgramInfo {
  mode: "library" | "single" | "subcommands";
  functions: Array<{
    name: string;
    doc: string;
    params: Array<{ name: string; has_default: boolean }>;
  }>;
}

export interface NativeInitConfig {
  workers: number;
  maxCalls: number;
  sysopFlags?: number;
  sysopPolicyMask?: bigint;
  envOverrides?: Buffer | null;
}

/** The library, as the runtime uses it. Buffers are passed by pointer for the
 * length of one call; nothing keeps a pointer into library memory after. */
export interface NativeLib {
  /** Returns the `baml_lib_init` code; writes the message length to `errLen`. */
  init(config: NativeInitConfig, err: Buffer, errLen: Buffer): number;
  describe(out: Buffer | null, cap: number): number;
  call(kind: number, target: number | bigint, args: Uint8Array, len: number, timeoutMs: number): number;
  callSync(
    kind: number,
    target: number | bigint,
    args: Uint8Array,
    len: number,
    timeoutMs: number,
    out: Buffer,
    cap: number,
    result: Buffer,
  ): number;
  take(call: number, out: Buffer, cap: number, len: Buffer | null): number;
  cancel(call: number): number;
  wakeFd(): number;
  nextEvent(ev: Buffer, out: Buffer, cap: number): number;
  /** Forgets a handle the library issued. */
  release(handle: bigint): number;
  /** Answers a host call that came as an event. */
  hostReply(reply: bigint, status: number, bytes: Uint8Array, len: number): number;
  /** Answers a host call `callSync` / `replySync` returned, then waits for
   * the call as `callSync` does. */
  replySync(
    reply: bigint,
    status: number,
    bytes: Uint8Array,
    len: number,
    out: Buffer,
    cap: number,
    result: Buffer,
  ): number;
  /** Completes or streams a chunk for a host-delegated sysop (`EVENT_SYSOP`). */
  sysopComplete?: (opId: number, status: number, data: Uint8Array, len: number) => number;
  /** The library's counters (JSON), for tests and monitoring. */
  stats(): any;
  /** Raw SHA-256 interface digest (32 bytes -> 64-char hex string). */
  interfaceDigest(): string;
  /** Last Bridge3 handle-op error JSON from TLS. */
  lastError(): string;
  alloc?: (typeId: number, bytes: Uint8Array, len: number, outHandle: Buffer) => number;
  allocTyped?: (typeJson: Uint8Array, typeJsonLen: number, bytes: Uint8Array, len: number, outHandle: Buffer) => number;
  instanceFields?: (handle: bigint, expectedTypeId: number, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  repr?: (handle: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  fieldGet?: (handle: bigint, expectedTypeId: number, fieldIdx: number, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  fieldSet?: (handle: bigint, expectedTypeId: number, fieldIdx: number, bytes: Uint8Array, len: number) => number;
  listLen?: (handle: bigint, outLen: Buffer) => number;
  listGet?: (handle: bigint, index: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  listSet?: (handle: bigint, index: bigint, bytes: Uint8Array, len: number) => number;
  listInsert?: (handle: bigint, index: bigint, bytes: Uint8Array, len: number) => number;
  listPush?: (handle: bigint, bytes: Uint8Array, len: number) => number;
  listPop?: (handle: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  listRemove?: (handle: bigint, index: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  listSlice?: (handle: bigint, start: bigint, end: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  listClear?: (handle: bigint) => number;
  mapLen?: (handle: bigint, outLen: Buffer) => number;
  mapHas?: (handle: bigint, key: Uint8Array, keyLen: number, outPresent: Buffer) => number;
  mapGet?: (handle: bigint, key: Uint8Array, keyLen: number, outPresent: Buffer, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  mapSet?: (handle: bigint, key: Uint8Array, keyLen: number, val: Uint8Array, valLen: number) => number;
  mapDelete?: (handle: bigint, key: Uint8Array, keyLen: number, outPresent: Buffer, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  mapKeys?: (handle: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  mapEntries?: (handle: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  mapClear?: (handle: bigint) => number;
  bytesAlloc?: (data: Uint8Array, len: number, outHandle: Buffer) => number;
  bytesLen?: (handle: bigint, outLen: Buffer) => number;
  bytesReadAt?: (handle: bigint, offset: bigint, out: Buffer, cap: number, outRead: Buffer) => number;
  bytesWriteAt?: (handle: bigint, offset: bigint, data: Uint8Array, len: number) => number;
  stringAlloc?: (utf8: Uint8Array, len: number, outHandle: Buffer) => number;
  stringLen?: (handle: bigint, outLen: Buffer) => number;
  stringReadUtf8?: (handle: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  bigintFromWords?: (negative: number, leMag: Uint8Array, len: number, outHandle: Buffer) => number;
  bigintToWords?: (handle: bigint, outNegative: Buffer, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  tupleLen?: (handle: bigint, outLen: Buffer) => number;
  tupleGet?: (handle: bigint, index: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  tupleElements?: (handle: bigint, out: Buffer, cap: number, outLen: Buffer, outTakeId: Buffer) => number;
  handleRetain?: (handle: bigint) => number;
  handleKind?: (handle: bigint, outKind: Buffer) => number;
  handleTypeId?: (handle: bigint, outTypeId: Buffer) => number;
  handleSame?: (a: bigint, b: bigint, outSame: Buffer) => number;
  handleDowngrade?: (handle: bigint, outWeak: Buffer) => number;
  handleUpgrade?: (weak: bigint, outHandle: Buffer) => number;
  handleWeakRelease?: (weak: bigint) => number;
  futureAwait?: (handle: bigint, flags: number, timeoutMs: bigint, outCall: Buffer) => number;
  futureCancel?: (handle: bigint, outCancelled: Buffer) => number;
  /** Derives a function from a generic one: the `baml_lib_instantiate`
   * code; the derived id goes to `derived` (u64), the description (or the
   * refusal) to `out`, its length to `len` (size_t). Undefined when the
   * library has no such function (built before generics). */
  instantiate?: (fn: number, typeArgs: Buffer, derived: Buffer, out: Buffer, cap: number, len: Buffer) => number;
}

/** The library file could not be opened (koffi missing, no such file, not
 * a library): nothing was loaded, so a later attempt may succeed. */
export class OpenFailed extends Error {}

/** Loads the library at `libPath` with koffi. `packageDir` is the
 * generated package's directory, where `koffi` is looked up first. */
export function loadLibrary(libPath: string, packageDir: string): NativeLib {
  // `require` in a CommonJS build. In an ES module (no `import.meta`, which
  // a CommonJS build cannot contain), resolve from the package's directory,
  // then from the working directory.
  const from = (dir: string) => createRequire(path.join(dir, "__baml_native_resolve__.js"));
  // Every loader in turn: an ES module bundle (esbuild) defines a `require`
  // that throws, so a defined `require` is no reason to stop.
  const loaders: ((id: string) => any)[] = [];
  if (typeof require === "function") loaders.push(require);
  loaders.push(from(packageDir), from(process.cwd()));
  let koffi: any;
  let failure: unknown = null;
  for (const load of loaders) {
    try {
      koffi = load("koffi");
      break;
    } catch (e) {
      failure = e;
    }
  }
  if (koffi === undefined) {
    throw new OpenFailed(
      `the native BAML SDK needs the \`koffi\` package to load ${libPath} (npm install koffi): ${String(failure)}`,
    );
  }
  let lib: any;
  try {
    lib = koffi.load(libPath);
  } catch (e) {
    throw new OpenFailed(`cannot open the BAML library ${libPath}: ${String(e)}`);
  }
  const f = (sig: string) => lib.func(sig);
  const ConfigStruct = koffi.struct({
    size: "uint32",
    workers: "uint32",
    max_calls: "uint32",
    sysop_flags: "uint32",
    sysop_policy_mask: "uint64",
    env_overrides: "const uint8 *",
    env_overrides_len: "size_t",
  });
  const configSize = koffi.sizeof(ConfigStruct);
  const init = lib.func("baml_lib_init", "int32", [
    koffi.pointer(ConfigStruct),
    "void *",
    "size_t",
    "void *",
  ]);
  const describe = f("size_t baml_lib_describe(void *out, size_t cap)");
  const call = f("uint64 baml_lib_call(uint32 kind, uint64 target, void *args, size_t len, uint64 timeout)");
  const callSync = f(
    "int32 baml_lib_call_sync(uint32 kind, uint64 target, void *args, size_t len, uint64 timeout, void *out, size_t cap, void *result)",
  );
  const take = f("int32 baml_lib_take(uint64 call, void *out, size_t cap, void *len)");
  const cancel = f("int32 baml_lib_cancel(uint64 call)");
  const wakeFd = f("int32 baml_lib_wake_fd()");
  const nextEvent = f("int32 baml_lib_next_event(void *ev, void *out, size_t cap)");
  const release = f("int32 baml_lib_release(uint64 handle)");
  const hostReply = f("int32 baml_lib_host_reply(uint64 reply, uint32 status, void *bytes, size_t len)");
  const replySync = f(
    "int32 baml_lib_reply_sync(uint64 reply, uint32 status, void *bytes, size_t len, void *out, size_t cap, void *result)",
  );
  const stats = f("size_t baml_lib_stats(void *out, size_t cap)");
  const opt = (sig: string) => {
    try {
      return f(sig);
    } catch {
      return undefined;
    }
  };
  const interfaceDigestFn = opt("size_t baml_lib_interface_digest(void *out, size_t cap)");
  const lastErrorFn = opt("size_t baml_lib_last_error(void *out, size_t cap)");
  const alloc = opt("int32 baml_lib_alloc(uint32 typeId, void *bytes, size_t len, void *outHandle)");
  const allocTyped = opt("int32 baml_lib_alloc_typed(void *typeJson, size_t typeJsonLen, void *bytes, size_t len, void *outHandle)");
  const instanceFields = opt("int32 baml_lib_instance_fields(uint64 handle, uint32 expectedTypeId, void *out, size_t cap, void *outLen, void *outTakeId)");
  const repr = opt("int32 baml_lib_repr(uint64 handle, void *out, size_t cap, void *outLen, void *outTakeId)");
  const fieldGet = opt("int32 baml_lib_field_get(uint64 handle, uint32 expectedTypeId, uint32 fieldIdx, void *out, size_t cap, void *outLen, void *outTakeId)");
  const fieldSet = opt("int32 baml_lib_field_set(uint64 handle, uint32 expectedTypeId, uint32 fieldIdx, void *bytes, size_t len)");
  const listLen = opt("int32 baml_lib_list_len(uint64 handle, void *outLen)");
  const listGet = opt("int32 baml_lib_list_get(uint64 handle, uint64 index, void *out, size_t cap, void *outLen, void *outTakeId)");
  const listSet = opt("int32 baml_lib_list_set(uint64 handle, uint64 index, void *bytes, size_t len)");
  const listInsert = opt("int32 baml_lib_list_insert(uint64 handle, uint64 index, void *bytes, size_t len)");
  const listPush = opt("int32 baml_lib_list_push(uint64 handle, void *bytes, size_t len)");
  const listPop = opt("int32 baml_lib_list_pop(uint64 handle, void *out, size_t cap, void *outLen, void *outTakeId)");
  const listRemove = opt("int32 baml_lib_list_remove(uint64 handle, uint64 index, void *out, size_t cap, void *outLen, void *outTakeId)");
  const listSlice = opt("int32 baml_lib_list_slice(uint64 handle, uint64 start, uint64 end, void *out, size_t cap, void *outLen, void *outTakeId)");
  const listClear = opt("int32 baml_lib_list_clear(uint64 handle)");
  const mapLen = opt("int32 baml_lib_map_len(uint64 handle, void *outLen)");
  const mapHas = opt("int32 baml_lib_map_has(uint64 handle, void *key, size_t keyLen, void *outPresent)");
  const mapGet = opt("int32 baml_lib_map_get(uint64 handle, void *key, size_t keyLen, void *outPresent, void *out, size_t cap, void *outLen, void *outTakeId)");
  const mapSet = opt("int32 baml_lib_map_set(uint64 handle, void *key, size_t keyLen, void *val, size_t valLen)");
  const mapDelete = opt("int32 baml_lib_map_delete(uint64 handle, void *key, size_t keyLen, void *outPresent, void *out, size_t cap, void *outLen, void *outTakeId)");
  const mapKeys = opt("int32 baml_lib_map_keys(uint64 handle, void *out, size_t cap, void *outLen, void *outTakeId)");
  const mapEntries = opt("int32 baml_lib_map_entries(uint64 handle, void *out, size_t cap, void *outLen, void *outTakeId)");
  const mapClear = opt("int32 baml_lib_map_clear(uint64 handle)");
  const bytesAlloc = opt("int32 baml_lib_bytes_alloc(void *data, size_t len, void *outHandle)");
  const bytesLen = opt("int32 baml_lib_bytes_len(uint64 handle, void *outLen)");
  const bytesReadAt = opt("int32 baml_lib_bytes_read_at(uint64 handle, uint64 offset, void *out, size_t cap, void *outRead)");
  const bytesWriteAt = opt("int32 baml_lib_bytes_write_at(uint64 handle, uint64 offset, void *data, size_t len)");
  const stringAlloc = opt("int32 baml_lib_string_alloc(void *utf8, size_t len, void *outHandle)");
  const stringLen = opt("int32 baml_lib_string_len(uint64 handle, void *outLen)");
  const stringReadUtf8 = opt("int32 baml_lib_string_read_utf8(uint64 handle, void *out, size_t cap, void *outLen, void *outTakeId)");
  const bigintFromWords = opt("int32 baml_lib_bigint_from_words(uint8 negative, void *leMag, size_t len, void *outHandle)");
  const bigintToWords = opt("int32 baml_lib_bigint_to_words(uint64 handle, void *outNegative, void *out, size_t cap, void *outLen, void *outTakeId)");
  const tupleLen = opt("int32 baml_lib_tuple_len(uint64 handle, void *outLen)");
  const tupleGet = opt("int32 baml_lib_tuple_get(uint64 handle, uint64 index, void *out, size_t cap, void *outLen, void *outTakeId)");
  const tupleElements = opt("int32 baml_lib_tuple_elements(uint64 handle, void *out, size_t cap, void *outLen, void *outTakeId)");
  const handleRetain = opt("int32 baml_lib_handle_retain(uint64 handle)");
  const handleKind = opt("int32 baml_lib_handle_kind(uint64 handle, void *outKind)");
  const handleTypeId = opt("int32 baml_lib_handle_type_id(uint64 handle, void *outTypeId)");
  const handleSame = opt("int32 baml_lib_handle_same(uint64 a, uint64 b, void *outSame)");
  const handleDowngrade = opt("int32 baml_lib_handle_downgrade(uint64 handle, void *outWeak)");
  const handleUpgrade = opt("int32 baml_lib_handle_upgrade(uint64 weak, void *outHandle)");
  const handleWeakRelease = opt("int32 baml_lib_handle_weak_release(uint64 weak)");
  const futureAwait = opt("int32 baml_lib_future_await(uint64 handle, uint32 flags, uint64 timeoutMs, void *outCall)");
  const futureCancel = opt("int32 baml_lib_future_cancel(uint64 handle, void *outCancelled)");
  let instantiate: any;
  try {
    instantiate = f(
      "int32 baml_lib_instantiate(uint64 fn, void *targs, size_t len, void *derived, void *out, size_t cap, void *outLen)",
    );
  } catch {
    instantiate = undefined;
  }
  let sysopComplete: any;
  try {
    sysopComplete = f("int32 baml_lib_sysop_complete(uint32 opId, uint32 status, void *data, size_t len)");
  } catch {
    sysopComplete = undefined;
  }
  return {
    init: (config, err, errLen) => {
      const envBuf = config.envOverrides ?? null;
      return init(
        {
          size: configSize,
          workers: config.workers,
          max_calls: config.maxCalls,
          sysop_flags: config.sysopFlags ?? 0,
          sysop_policy_mask: config.sysopPolicyMask ?? 0n,
          env_overrides: envBuf,
          env_overrides_len: envBuf ? envBuf.length : 0,
        },
        err,
        err.length,
        errLen,
      );
    },
    describe: (out, cap) => Number(describe(out, cap)),
    call: (kind, target, args, len, timeoutMs) => Number(call(kind, target, args, len, timeoutMs)),
    callSync,
    take,
    cancel: (c) => cancel(c),
    wakeFd: () => wakeFd(),
    nextEvent,
    release: (h) => release(h),
    hostReply: (reply, status, bytes, len) => hostReply(reply, status, bytes, len),
    replySync,
    sysopComplete:
      sysopComplete === undefined
        ? undefined
        : (opId, status, data, len) => sysopComplete(opId, status, data, len),
    instantiate:
      instantiate === undefined
        ? undefined
        : (fn, typeArgs, derived, out, cap, len) => instantiate(fn, typeArgs, typeArgs.length, derived, out, cap, len),
    stats: () => {
      for (let cap = 1024; ; cap *= 2) {
        const out = Buffer.alloc(cap);
        const n = Number(stats(out, cap));
        if (n <= cap) return JSON.parse(out.toString("utf8", 0, n));
      }
    },
    interfaceDigest: () => {
      if (interfaceDigestFn === undefined) return "";
      const n = Number(interfaceDigestFn(null, 0));
      if (n <= 0) return "";
      const out = Buffer.alloc(n);
      interfaceDigestFn(out, n);
      return out.subarray(0, n).toString("hex");
    },
    lastError: () => {
      if (lastErrorFn === undefined) return "";
      const n = Number(lastErrorFn(null, 0));
      if (n <= 0) return "";
      const out = Buffer.alloc(n);
      const got = Number(lastErrorFn(out, n));
      if (got <= 0) return "";
      const raw = out.toString("utf8", 0, Math.min(got, n));
      try {
        const doc = JSON.parse(raw);
        return typeof doc?.message === "string" && doc.message.length > 0 ? doc.message : raw;
      } catch {
        return raw;
      }
    },
    alloc,
    allocTyped,
    instanceFields,
    repr,
    fieldGet,
    fieldSet,
    listLen,
    listGet,
    listSet,
    listInsert,
    listPush,
    listPop,
    listRemove,
    listSlice,
    listClear,
    mapLen,
    mapHas,
    mapGet,
    mapSet,
    mapDelete,
    mapKeys,
    mapEntries,
    mapClear,
    bytesAlloc,
    bytesLen,
    bytesReadAt,
    bytesWriteAt,
    stringAlloc,
    stringLen,
    stringReadUtf8,
    bigintFromWords,
    bigintToWords,
    tupleLen,
    tupleGet,
    tupleElements,
    handleRetain,
    handleKind,
    handleTypeId,
    handleSame,
    handleDowngrade,
    handleUpgrade,
    handleWeakRelease,
    futureAwait,
    futureCancel,
  };
}

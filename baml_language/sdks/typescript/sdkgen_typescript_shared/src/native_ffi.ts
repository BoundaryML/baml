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
  };
}

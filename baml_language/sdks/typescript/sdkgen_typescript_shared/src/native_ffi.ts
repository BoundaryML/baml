// @ts-nocheck: runtime code, checked by the generator's tests; this keeps a
// project's stricter tsconfig flags from failing on it.
// The C functions of a BAML library built with `baml pack --native --shared`
// (`baml_lib.h`), behind one small interface so another FFI (Bun, Deno,
// Node's built-in `node:ffi`) can be added without touching the rest. Today:
// koffi, the only native dependency of a native-back-end SDK.

import { createRequire } from "node:module";
import * as path from "node:path";

/** The library, as the runtime uses it. Buffers are passed by pointer for the
 * length of one call; nothing keeps a pointer into library memory after. */
export interface NativeLib {
  /** Returns the `baml_lib_init` code; writes the message length to `errLen`. */
  init(config: Buffer, err: Buffer, errLen: Buffer): number;
  describe(out: Buffer | null, cap: number): number;
  call(kind: number, target: number, args: Uint8Array, len: number, timeoutMs: number): number;
  callSync(
    kind: number,
    target: number,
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
}

/** Loads the library at `libPath` with koffi. */
export function loadLibrary(libPath: string): NativeLib {
  // `require` in a CommonJS build; in an ES module, resolve from the
  // application (no `import.meta`, which a CommonJS build cannot contain).
  const load =
    typeof require === "function"
      ? require
      : createRequire(path.join(process.cwd(), "__baml_native_resolve__.js"));
  let koffi: any;
  try {
    koffi = load("koffi");
  } catch (e) {
    throw new Error(
      `the native BAML SDK needs the \`koffi\` package to load ${libPath} (npm install koffi): ${String(e)}`,
    );
  }
  const lib = koffi.load(libPath);
  const f = (sig: string) => lib.func(sig);
  const init = f("int32 baml_lib_init(void *config, void *err, size_t cap, void *len)");
  const describe = f("size_t baml_lib_describe(void *out, size_t cap)");
  const call = f("uint64 baml_lib_call(uint32 kind, uint64 target, void *args, size_t len, uint64 timeout)");
  const callSync = f(
    "int32 baml_lib_call_sync(uint32 kind, uint64 target, void *args, size_t len, uint64 timeout, void *out, size_t cap, void *result)",
  );
  const take = f("int32 baml_lib_take(uint64 call, void *out, size_t cap, void *len)");
  const cancel = f("int32 baml_lib_cancel(uint64 call)");
  const wakeFd = f("int32 baml_lib_wake_fd()");
  const nextEvent = f("int32 baml_lib_next_event(void *ev, void *out, size_t cap)");
  return {
    init: (config, err, errLen) => init(config, err, err.length, errLen),
    describe: (out, cap) => Number(describe(out, cap)),
    call: (kind, target, args, len, timeoutMs) => Number(call(kind, target, args, len, timeoutMs)),
    callSync,
    take,
    cancel: (c) => cancel(c),
    wakeFd: () => wakeFd(),
    nextEvent,
  };
}

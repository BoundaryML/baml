import "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import {
  MaybeFn,
  Scaler,
  apply_all_sync,
  apply_scaler_sync,
  count_records_sync,
  make_fns_sync,
  make_maybe_sync,
  make_scaler_sync,
  run_maybe_sync,
} from "./baml_sdk/nested_functions/index.js";
import { isTestRuntime } from "./test_runtime.js";

// Function values inside other values: a class field, an optional field, a
// list element. The host calls them (`await scaler.scale(3)`, or
// `scaler.scale.callSync(3)`), and sends the value back with them; a host
// function can be one too.
const CSV = "a,b\n1,2\n3\n5,6\n"; // the second record has one cell: skipped
// The default back end's bridge cannot convert a host closure inside a
// returned value (SdkPanic); the native back end can.
let native = false;
if (isTestRuntime("node")) {
  const { existsSync } = await import("node:fs");
  native = existsSync(new URL("./baml_sdk/_baml_native.ts", import.meta.url));
}

describe("function_calls — nested functions", () => {
  // SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
  it("nested_functions_call_the_field", async () => {
    const scaler = make_scaler_sync(3);
    expect(scaler.factor).toBe(3);
    expect(await scaler.scale(4)).toBe(12);
    expect((scaler.scale as any).callSync(5)).toBe(15);
  });

  // SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
  it("nested_functions_send_the_instance_back", () => {
    expect(apply_scaler_sync(make_scaler_sync(3), 7)).toBe(21);
  });

  // SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
  it("nested_functions_host_function_inside_a_class", async () => {
    const scaler = new Scaler({ factor: 2, scale: (x: number) => x * 100 });
    // A host function is called from the library's thread: async binding.
    const { apply_scaler } = await import("./baml_sdk/nested_functions/index.js");
    expect(await apply_scaler(scaler, 3)).toBe(300);
  });

  // SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
  it("nested_functions_optional_field", async () => {
    const withFn = make_maybe_sync(true);
    expect(withFn.f).not.toBeNull();
    expect((withFn.f as any).callSync(1)).toBe(2);
    expect(run_maybe_sync(withFn, 10)).toBe(11);
    const without = make_maybe_sync(false);
    expect(without.f).toBeNull();
    expect(run_maybe_sync(without, 10)).toBe(-1);
    const { run_maybe } = await import("./baml_sdk/nested_functions/index.js");
    expect(await run_maybe(new MaybeFn({ name: "host", f: (x: number) => x * 2 }), 10)).toBe(20);
  });

  // SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
  it("nested_functions_list_elements", () => {
    const fns = make_fns_sync(3);
    expect(fns.map((f) => (f as any).callSync(2))).toEqual([5, 6]);
    expect(apply_all_sync(fns, 2)).toBe(11);
  });

  // SDK_PARITY_LINT(skip): nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md)
  it.runIf(isTestRuntime("node"))("nested_functions_csv_reader_with_on_skip", async (ctx) => {
    if (!native) ctx.skip();
    const skipped: unknown[] = [];
    // Async: a host callback runs on this event loop (TypeScript takes host
    // callbacks on the async call path only).
    const { count_records, reader_with_on_skip } = await import("./baml_sdk/nested_functions/index.js");
    const reader = await reader_with_on_skip(CSV, (error) => {
      skipped.push(error);
      return null;
    });
    // The reader, with the host's callback in its `_on_skip` field, goes
    // back to a BAML function that reads it.
    expect(await count_records(reader)).toBe(2);
    expect(skipped.length).toBe(1);
  });
});

import "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import { apply, apply_sync } from "./baml_sdk/generic_tests/index.js";

// A function value as a generic function's argument: `apply<T, R>(f: (T)
// -> R, x: T) -> R` with `T` and `R` given, a host function for `f`.
describe("function_calls — generic function arguments", () => {
  // SDK_PARITY_LINT(skip): Python's test_generic_inference_apply_closure_typevars_specified_succeeds is the same case (review/gap-ledger)
  it("generic_inference_apply_closure_typevars_specified_succeeds", async () => {
    // A host callback runs on the async call path (TypeScript takes host
    // callbacks there only).
    expect(await apply((v: number) => v + 1, 5, { $types: { T: "int", R: "int" } })).toBe(6);
    expect(await apply((v: string) => v.length, "four", { $types: { T: "string", R: "int" } })).toBe(4);
    expect(() => apply_sync((v: number) => v, 1, { $types: { T: "int", R: "int" } })).toThrow(/async/);
  });
});

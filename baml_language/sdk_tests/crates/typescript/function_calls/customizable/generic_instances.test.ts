import "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import {
  Holder,
  describe_holder_sync,
  hold_reordered_sync,
  hold_union_sync,
  ok_outcome_sync,
  outcome_value_sync,
} from "./baml_sdk/generic_instances/index.js";

// Generic classes instantiated with a union or `never` type argument, both
// ways: each union's members are numbered in its own canonical order.
describe("function_calls — generic instances", () => {
  // SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
  it("generic_instances_union_type_argument", () => {
    const h = hold_union_sync("x");
    expect(h.value).toBe("x");
    expect(h.values).toEqual([1, "two", "x"]);
    expect(h.maybe ?? null).toBeNull();
    expect(describe_holder_sync(h)).toBe("1;two;x;");
    const built = new Holder<number | string>({ value: 3, values: ["a", 2], maybe: null, $types: { T: "int | string" } });
    expect(describe_holder_sync(built)).toBe("a;2;");
  });

  // SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
  it("generic_instances_union_written_in_another_order", () => {
    const h = hold_reordered_sync(7);
    expect(h.value).toBe(7);
    expect(h.values).toEqual([true, "s", 3]);
    expect(h.maybe).toBe(7);
    expect(hold_reordered_sync(false).value).toBe(false);
  });

  // SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
  it("generic_instances_never_type_argument", () => {
    const o = ok_outcome_sync(5);
    expect(o.value).toBe(5);
    expect(o.error ?? null).toBeNull();
    expect(outcome_value_sync(o)).toBe(5);
  });
});

import { ListRef } from "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import {
  Holder,
  describe_holder,
  hold_reordered,
  hold_union,
  ok_outcome,
  outcome_value,
} from "./baml_sdk/generic_instances/index.js";

// Generic classes instantiated with a union or `never` type argument, both
// ways: each union's members are numbered in its own canonical order.
describe("function_calls — generic instances", async () => {
  // SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
  it("generic_instances_union_type_argument", async () => {
    const h = await hold_union("x");
    expect(h.value).toBe("x");
    expect([...h.values]).toEqual([1, "two", "x"]);
    expect(h.maybe ?? null).toBeNull();
    expect(await describe_holder(h)).toBe("1;two;x;");
    const built = new Holder<number | string>({
      value: 3,
      values: new ListRef<number | string>({ union: ["int", "string"] }, ["a", 2]),
      maybe: null,
      $types: { T: { union: ["int", "string"] } },
    });
    expect(await describe_holder(built)).toBe("a;2;");
  });

  // SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
  it("generic_instances_union_written_in_another_order", async () => {
    const h = await hold_reordered(7);
    expect(h.value).toBe(7);
    expect([...h.values]).toEqual([true, "s", 3]);
    expect(h.maybe).toBe(7);
    expect((await hold_reordered(false)).value).toBe(false);
  });

  // SDK_PARITY_LINT(skip): generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger)
  it("generic_instances_never_type_argument", async () => {
    const o = await ok_outcome(5);
    expect(o.value).toBe(5);
    expect(o.error ?? null).toBeNull();
    expect(await outcome_value(o)).toBe(5);
  });
});

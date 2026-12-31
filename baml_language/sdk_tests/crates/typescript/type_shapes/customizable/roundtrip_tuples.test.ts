import { BamlError, BamlType  } from "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  TupleHolder,
  TuplePairBox,
  TupleBox,
  round_trip_pair,
  round_trip_single,
  round_trip_repeated,
  round_trip_nested,
  round_trip_optional_slot,
  round_trip_optional_tuple,
  round_trip_tuple_list,
  round_trip_tuple_map,
  round_trip_tuple_or_string,
  round_trip_tuple_arms,
  tuple_or_list_is_tuple,
  round_trip_holder,
  round_trip_tuple_box,
  make_pair,
  make_tuple_swapper,
  swap_pair,
  pair_first,
  call_tuple_callback,
  throw_pair,
  round_trip_wide,
  tuple_as_unknown,
  unknown_has_carried_tuple_type,
  value_has_type,
  call_unknown_tuple_callback,
} from "./baml_sdk/tuples/index.js";

describe("roundtrip tuples", async () => {
  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_pair", async () => {
    expect(await round_trip_pair([1, "a"])).toEqual([1, "a"]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_pair_async", async () => {
    expect(await round_trip_pair([2, "b"])).toEqual([2, "b"]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_single_and_repeated", async () => {
    expect(await round_trip_single(["only"])).toEqual(["only"]);
    expect(await round_trip_repeated([1, 2, 3])).toEqual([1, 2, 3]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_nested", async () => {
    expect(await round_trip_nested([[1, "a"], true])).toEqual([[1, "a"], true]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_optional_slot_and_optional_tuple", async () => {
    expect(await round_trip_optional_slot([1, null])).toEqual([1, null]);
    expect(await round_trip_optional_tuple(null)).toBeNull();
    expect(await round_trip_optional_tuple([1, "a"])).toEqual([1, "a"]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_containers", async () => {
    expect(await round_trip_tuple_list([["a", 1], ["b", 2]])).toEqual([["a", 1], ["b", 2]]);
    expect(await round_trip_tuple_map({ k: [1, true] })).toEqual({ k: [1, true] });
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_wide", async () => {
    const wide: [number, string, number, string, number, string, number, string, number, string, number, string, number] =
      [1, "a", 2, "b", 3, "c", 4, "d", 5, "e", 6, "f", 7];
    expect(await round_trip_wide(wide)).toEqual([...wide]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_union_arms", async () => {
    expect(await round_trip_tuple_or_string([1, "a"])).toEqual([1, "a"]);
    expect(await round_trip_tuple_or_string("s")).toBe("s");
    expect(await round_trip_tuple_arms([1, "a"])).toEqual([1, "a"]);
    expect(await round_trip_tuple_arms(["a", 1])).toEqual(["a", 1]);
    await expect(round_trip_tuple_arms([true, 1] as never)).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): only a TypeScript array is both a list and a tuple
  it("tuples_array_fitting_tuple_and_list_is_tuple", async () => {
    expect(await tuple_or_list_is_tuple([1, 2])).toBe(true);
    expect(await tuple_or_list_is_tuple([1, 2, 3])).toBe(false);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_class_fields", async () => {
    const holder = new TupleHolder({
      pair: [1, "a"],
      nested: [[2, "b"], false],
      maybe: [3, null],
      pairs: [["x", 4]],
    });
    expect(await round_trip_holder(holder)).toEqual(holder);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_generic_argument", async () => {
    const box = new TupleBox<[number, string]>({ value: [1, "a"] });
    const back = await round_trip_tuple_box(box);
    expect(back).toEqual(box);
    expect((back as unknown as { $types?: unknown }).$types).toEqual({ T: { tuple: ["int", "string"] } });
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_make_swap_and_index", async () => {
    expect(await make_pair(1, "a")).toEqual([1, "a"]);
    expect(await swap_pair([1, "a"])).toEqual(["a", 1]);
    expect(await pair_first([7, "a"])).toBe(7);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_wrong_arity_and_slots_rejected", async () => {
    await expect(round_trip_pair([1] as never)).rejects.toThrow();
    await expect(round_trip_pair([1, "a", 2] as never)).rejects.toThrow();
    await expect(round_trip_pair(["a", 1] as never)).rejects.toThrow();
    await expect(round_trip_optional_slot([1] as never)).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_host_callback_args_and_results", async () => {
    const seen: unknown[] = [];
    const swapped = await call_tuple_callback((t) => {
      seen.push(t);
      return [t[1], t[0]];
    }, [1, "a"]);
    expect(seen).toEqual([[1, "a"]]);
    expect(swapped).toEqual(["a", 1]);
    await expect(call_tuple_callback(() => ["a"] as never, [1, "a"])).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_thrown_value", async () => {
    try {
      await throw_pair([1, "a"]);
      expect.unreachable();
    } catch (error) {
      expect(error).toBeInstanceOf(BamlError);
      expect((error as BamlError).value).toEqual([1, "a"]);
    }
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_dynamic_value_keeps_carried_type", async () => {
    const held = await tuple_as_unknown([1, true]);
    expect(held).toEqual([1, true]);
    expect(await unknown_has_carried_tuple_type(held)).toBe(true);
    expect(await unknown_has_carried_tuple_type([1, true])).toBe(false);
    expect(await call_unknown_tuple_callback((v) => v, [1, true])).toBe(true);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_reflected_type_token", async () => {
    expect(BamlType.from({ tuple: ["int", "string"] })).toBeInstanceOf(BamlType);
    expect(() => BamlType.from({ tuple: [] })).toThrow();
    const pair = await make_pair(1, "a");
    expect(await value_has_type(pair, { $types: { T: { tuple: ["int", "string"] } } })).toBe(true);
    expect(await value_has_type(pair, { $types: { T: { tuple: ["string", "int"] } } })).toBe(false);
    expect(await value_has_type(pair, { $types: { T: { list: { union: ["int", "string"] } } } })).toBe(false);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_method_round_trip", async () => {
    const box = new TuplePairBox({ a: 1, b: "a" });
    expect(await box.as_pair()).toEqual([1, "a"]);
    expect(await box.with_pair([2, "b"])).toMatchObject({ a: 2, b: "b" });
    expect(await TuplePairBox.from_pair([3, "c"])).toBeInstanceOf(TuplePairBox);
    expect(await TuplePairBox.from_pair([3, "c"])).toMatchObject({ a: 3, b: "c" });
    expect(await box.as_pair()).toEqual([1, "a"]);
    expect(await box.with_pair([4, "d"])).toMatchObject({ a: 4, b: "d" });
    expect(await TuplePairBox.from_pair([5, "e"])).toMatchObject({ a: 5, b: "e" });
    await expect(box.with_pair([1] as never)).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_function_handle_round_trip", async () => {
    const swap = await make_tuple_swapper();
    expect(typeof swap).toBe("function");
    expect(swap.callSync([1, "a"])).toEqual(["a", 1]);
    expect(swap.callSync([2, "b"])).toEqual(["b", 2]);
    expect(await swap([3, "c"])).toEqual(["c", 3]);
    expect(() => swap.callSync(["a", 1] as never)).toThrow();
  });
});

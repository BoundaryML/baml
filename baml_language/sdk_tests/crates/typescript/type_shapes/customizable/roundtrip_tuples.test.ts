import { BamlError, BamlType, ListRef, MapRef, TupleRef } from "./baml_sdk/index.js";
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

function tupleToArray(t: TupleRef<readonly unknown[]>): unknown[] {
  const out: unknown[] = [];
  for (let i = 0; i < t.length; i++) out.push(t.get(i));
  return out;
}

describe("roundtrip tuples", async () => {
  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_pair", async () => {
    const t = new TupleRef<[number, string]>(["int", "string"], [1, "a"]);
    const back = await round_trip_pair(t);
    expect(back).toBe(t);
    expect(tupleToArray(back)).toEqual([1, "a"]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_pair_async", async () => {
    const t = new TupleRef<[number, string]>(["int", "string"], [2, "b"]);
    const back = await round_trip_pair(t);
    expect(back).toBe(t);
    expect(tupleToArray(back)).toEqual([2, "b"]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_single_and_repeated", async () => {
    const single = new TupleRef<[string]>(["string"], ["only"]);
    const backSingle = await round_trip_single(single);
    expect(backSingle).toBe(single);
    expect(tupleToArray(backSingle)).toEqual(["only"]);

    const rep = new TupleRef<[number, number, number]>(["int", "int", "int"], [1, 2, 3]);
    const backRep = await round_trip_repeated(rep);
    expect(backRep).toBe(rep);
    expect(tupleToArray(backRep)).toEqual([1, 2, 3]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_nested", async () => {
    const inner = new TupleRef<[number, string]>(["int", "string"], [1, "a"]);
    const nested = new TupleRef<[TupleRef<[number, string]>, boolean]>(
      [{ tuple: ["int", "string"] }, "bool"],
      [inner, true],
    );
    const back = await round_trip_nested(nested);
    expect(back).toBe(nested);
    expect(back.get(0)).toBe(inner);
    expect(tupleToArray(back.get(0))).toEqual([1, "a"]);
    expect(back.get(1)).toBe(true);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_optional_slot_and_optional_tuple", async () => {
    const optSlot = new TupleRef<[number, string | null]>(["int", { optional: "string" }], [1, null]);
    const backSlot = await round_trip_optional_slot(optSlot);
    expect(backSlot).toBe(optSlot);
    expect(tupleToArray(backSlot)).toEqual([1, null]);

    expect(await round_trip_optional_tuple(null)).toBeNull();
    const pair = new TupleRef<[number, string]>(["int", "string"], [1, "a"]);
    const backPair = await round_trip_optional_tuple(pair);
    expect(backPair).toBe(pair);
    expect(tupleToArray(backPair!)).toEqual([1, "a"]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_containers", async () => {
    const p1 = new TupleRef<[string, number]>(["string", "int"], ["a", 1]);
    const p2 = new TupleRef<[string, number]>(["string", "int"], ["b", 2]);
    const xs = new ListRef<TupleRef<[string, number]>>({ tuple: ["string", "int"] }, [p1, p2]);
    const backXs = await round_trip_tuple_list(xs);
    expect(backXs).toBe(xs);
    expect([...backXs].map(tupleToArray)).toEqual([["a", 1], ["b", 2]]);

    const mv = new TupleRef<[number, boolean]>(["int", "bool"], [1, true]);
    const m = new MapRef<string, TupleRef<[number, boolean]>>("string", { tuple: ["int", "bool"] }, [["k", mv]]);
    const backM = await round_trip_tuple_map(m);
    expect(backM).toBe(m);
    expect(tupleToArray(backM.get("k")!)).toEqual([1, true]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_wide", async () => {
    const wideValues: [number, string, number, string, number, string, number, string, number, string, number, string, number] =
      [1, "a", 2, "b", 3, "c", 4, "d", 5, "e", 6, "f", 7];
    const wide = new TupleRef<typeof wideValues>(
      ["int", "string", "int", "string", "int", "string", "int", "string", "int", "string", "int", "string", "int"],
      wideValues,
    );
    const back = await round_trip_wide(wide);
    expect(back).toBe(wide);
    expect(tupleToArray(back)).toEqual([...wideValues]);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_union_arms", async () => {
    const t1 = new TupleRef<[number, string]>(["int", "string"], [1, "a"]);
    const back1 = await round_trip_tuple_or_string(t1);
    expect(back1).toBe(t1);
    expect(await round_trip_tuple_or_string("s")).toBe("s");

    const t2 = new TupleRef<[string, number]>(["string", "int"], ["a", 1]);
    expect(await round_trip_tuple_arms(t1)).toBe(t1);
    const back2 = await round_trip_tuple_arms(t2);
    expect(back2.equals(t2)).toBe(true);
    expect(tupleToArray(back2)).toEqual(["a", 1]);
    const bad = new TupleRef<[boolean, number]>(["bool", "int"], [true, 1]);
    await expect(round_trip_tuple_arms(bad as never)).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): only a TypeScript array is both a list and a tuple
  it("tuples_array_fitting_tuple_and_list_is_tuple", async () => {
    expect(await tuple_or_list_is_tuple(new TupleRef<[number, number]>(["int", "int"], [1, 2]))).toBe(true);
    expect(await tuple_or_list_is_tuple(new ListRef<number>("int", [1, 2, 3]))).toBe(false);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_class_fields", async () => {
    const holder = new TupleHolder({
      pair: new TupleRef<[number, string]>(["int", "string"], [1, "a"]),
      nested: new TupleRef<[TupleRef<[number, string]>, boolean]>(
        [{ tuple: ["int", "string"] }, "bool"],
        [new TupleRef<[number, string]>(["int", "string"], [2, "b"]), false],
      ),
      maybe: new TupleRef<[number, string | null]>(["int", { optional: "string" }], [3, null]),
      pairs: new ListRef<TupleRef<[string, number]>>(
        { tuple: ["string", "int"] },
        [new TupleRef<[string, number]>(["string", "int"], ["x", 4])],
      ),
    });
    expect(await round_trip_holder(holder)).toBe(holder);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_round_trip_generic_argument", async () => {
    const box = new TupleBox<TupleRef<[number, string]>>({
      value: new TupleRef<[number, string]>(["int", "string"], [1, "a"]),
      $types: { T: { tuple: ["int", "string"] } },
    });
    const back = await round_trip_tuple_box(box);
    expect(back).toBe(box);
    expect((back as unknown as { $types?: unknown }).$types).toEqual({ T: { tuple: ["int", "string"] } });
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_make_swap_and_index", async () => {
    expect(tupleToArray(await make_pair(1, "a"))).toEqual([1, "a"]);
    const pair = new TupleRef<[number, string]>(["int", "string"], [1, "a"]);
    expect(tupleToArray(await swap_pair(pair))).toEqual(["a", 1]);
    expect(await pair_first(new TupleRef<[number, string]>(["int", "string"], [7, "a"]))).toBe(7);
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_wrong_arity_and_slots_rejected", async () => {
    await expect(round_trip_pair([1] as never)).rejects.toThrow();
    await expect(round_trip_pair(new TupleRef<[number]>(["int"], [1]) as never)).rejects.toThrow();
    await expect(
      round_trip_pair(new TupleRef<[number, string, number]>(["int", "string", "int"], [1, "a", 2]) as never),
    ).rejects.toThrow();
    await expect(round_trip_pair(new TupleRef<[string, number]>(["string", "int"], ["a", 1]) as never)).rejects.toThrow();
    await expect(round_trip_optional_slot(new TupleRef<[number]>(["int"], [1]) as never)).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_host_callback_args_and_results", async () => {
    const seen: unknown[] = [];
    const input = new TupleRef<[number, string]>(["int", "string"], [1, "a"]);
    const swapped = await call_tuple_callback((t) => {
      seen.push(tupleToArray(t));
      return new TupleRef<[string, number]>(["string", "int"], [t.get(1), t.get(0)]);
    }, input);
    expect(seen).toEqual([[1, "a"]]);
    expect(tupleToArray(swapped)).toEqual(["a", 1]);
    await expect(
      call_tuple_callback(() => new TupleRef<[string]>(["string"], ["a"]) as never, input),
    ).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_thrown_value", async () => {
    const pair = new TupleRef<[number, string]>(["int", "string"], [1, "a"]);
    try {
      await throw_pair(pair);
      expect.unreachable();
    } catch (error) {
      expect(error).toBeInstanceOf(BamlError);
      const thrown = (error as BamlError).value;
      expect(thrown).toBeInstanceOf(TupleRef);
      expect(tupleToArray(thrown as TupleRef)).toEqual([1, "a"]);
    }
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_dynamic_value_keeps_carried_type", async () => {
    const tup = new TupleRef<[number | string, boolean]>([{ union: ["int", "string"] }, "bool"], [1, true]);
    const held = await tuple_as_unknown(tup);
    expect(held).toBeInstanceOf(TupleRef);
    expect(tupleToArray(held as TupleRef)).toEqual([1, true]);
    expect(await unknown_has_carried_tuple_type(held)).toBe(true);
    expect(await unknown_has_carried_tuple_type(new ListRef({ union: ["int", "bool"] }, [1, true]))).toBe(false);
    expect(await call_unknown_tuple_callback((v) => v, tup)).toBe(true);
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
    expect(tupleToArray(await box.as_pair())).toEqual([1, "a"]);
    const updated = await box.with_pair(new TupleRef<[number, string]>(["int", "string"], [2, "b"]));
    expect(updated.a).toBe(2);
    expect(updated.b).toBe("b");
    const from3 = await TuplePairBox.from_pair(new TupleRef<[number, string]>(["int", "string"], [3, "c"]));
    expect(from3).toBeInstanceOf(TuplePairBox);
    expect(from3.a).toBe(3);
    expect(from3.b).toBe("c");
    expect(tupleToArray(await box.as_pair())).toEqual([1, "a"]);
    const updated4 = await box.with_pair(new TupleRef<[number, string]>(["int", "string"], [4, "d"]));
    expect(updated4.a).toBe(4);
    expect(updated4.b).toBe("d");
    const from5 = await TuplePairBox.from_pair(new TupleRef<[number, string]>(["int", "string"], [5, "e"]));
    expect(from5.a).toBe(5);
    expect(from5.b).toBe("e");
    await expect(box.with_pair([1] as never)).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
  it("tuples_function_handle_round_trip", async () => {
    const swap = await make_tuple_swapper();
    expect(typeof swap).toBe("function");
    expect(tupleToArray(swap.callSync(new TupleRef<[number, string]>(["int", "string"], [1, "a"])))).toEqual(["a", 1]);
    expect(tupleToArray(swap.callSync(new TupleRef<[number, string]>(["int", "string"], [2, "b"])))).toEqual(["b", 2]);
    expect(tupleToArray(await swap(new TupleRef<[number, string]>(["int", "string"], [3, "c"])))).toEqual(["c", 3]);
    expect(() => swap.callSync(new TupleRef<[string, number]>(["string", "int"], ["a", 1]) as never)).toThrow();
  });
});

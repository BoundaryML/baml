// Roundtrip coverage for baml_sdk/generics — ported from test_generics.py.
// (Concretely-instantiated generic class round trips with explicit `$types`.)
import { ListRef } from "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Wrapper,
  GenericLinkedList,
  GenericBinaryTree,
  Box,
  NestedGenerics,
  DifferingInstantiation,
  round_trip_wrapper_int,
  round_trip_generic_linked_list_int,
  round_trip_generic_binary_tree_int,
  round_trip_box_int,
  round_trip_nested_generics,
  round_trip_differing_instantiation,
} from "./baml_sdk/generics/index.js";

describe("roundtrip generics", async () => {
  it("generics_round_trip_wrapper_int", async () => {
    const w = new Wrapper<number>({ value: 5, $types: { T: "int" } });
    expect(await round_trip_wrapper_int(w)).toBe(w);
  });
  it("generics_round_trip_generic_linked_list_int", async () => {
    const ll = new GenericLinkedList<number>({
      value: 1,
      next: new GenericLinkedList<number>({ value: 2, next: null, $types: { T: "int" } }),
      $types: { T: "int" },
    });
    expect(await round_trip_generic_linked_list_int(ll)).toBe(ll);
  });
  it("generics_round_trip_generic_binary_tree_int", async () => {
    const t = new GenericBinaryTree<number>({ value: 1, left: null, right: null, $types: { T: "int" } });
    expect(await round_trip_generic_binary_tree_int(t)).toBe(t);
  });
  it("generics_round_trip_box_int", async () => {
    const b = new Box<number>({
      value: 3,
      wrapped: new Wrapper<number>({ value: 4, $types: { T: "int" } }),
      $types: { T: "int" },
    });
    expect(await round_trip_box_int(b)).toBe(b);
  });
  it("generics_round_trip_nested_generics", async () => {
    const n = new NestedGenerics({
      ww: new Wrapper<Wrapper<number>>({
        value: new Wrapper<number>({ value: 1, $types: { T: "int" } }),
        $types: { T: { class: Wrapper, args: ["int"] } },
      }),
      wl: new Wrapper<ListRef<number>>({
        value: new ListRef<number>("int", [1, 2]),
        $types: { T: { list: "int" } },
      }),
      wr: new Wrapper<GenericLinkedList<number>>({
        value: new GenericLinkedList<number>({ value: 9, next: null, $types: { T: "int" } }),
        $types: { T: { class: GenericLinkedList, args: ["int"] } },
      }),
    });
    expect(await round_trip_nested_generics(n)).toBe(n);
  });
  it("generics_round_trip_differing_instantiation", async () => {
    const d = new DifferingInstantiation({
      list: new GenericLinkedList<Wrapper<number>>({
        value: new Wrapper<number>({ value: 1, $types: { T: "int" } }),
        next: null,
        $types: { T: { class: Wrapper, args: ["int"] } },
      }),
    });
    expect(await round_trip_differing_instantiation(d)).toBe(d);
  });
});

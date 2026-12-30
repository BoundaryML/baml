// Roundtrip coverage for baml_sdk/recursion — ported from test_recursion.py.
import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  IntBinaryTree,
  A,
  B,
  T1,
  T2,
  T3,
  T4,
  T5,
  T6,
  round_trip_int_binary_tree,
  round_trip_a,
  round_trip_b,
  round_trip_t1,
  round_trip_t2,
  round_trip_t3,
  round_trip_t4,
  round_trip_t5,
  round_trip_t6,
} from "./baml_sdk/recursion/index.js";

describe("roundtrip recursion", async () => {
  it("recursion_round_trip_int_binary_tree", async () => {
    const t = new IntBinaryTree({
      value: 1,
      left: new IntBinaryTree({ value: 2, left: null, right: null }),
      right: null,
    });
    expect(await round_trip_int_binary_tree(t)).toEqual(t);
  });
  it("recursion_int_binary_tree_deeper_than_the_wire_is_refused", async () => {
    // The native binary format limits value nesting to 256 levels (each
    // recursive tree node adds 2 levels: class field + optional). A chain of
    // 127 trees crosses; 129 and 300 are refused cleanly without panicking.
    const leftChain = (nodes: number): IntBinaryTree => {
      let tree = new IntBinaryTree({ value: nodes, left: null, right: null });
      for (let value = nodes - 1; value > 0; value--) {
        tree = new IntBinaryTree({ value, left: tree, right: null });
      }
      return tree;
    };
    const atTheLimit = leftChain(127);
    expect(await round_trip_int_binary_tree(atTheLimit)).toEqual(atTheLimit);
    for (const nodes of [129, 300]) {
      await expect(round_trip_int_binary_tree(leftChain(nodes))).rejects.toThrow(/nested deeper than 256/);
    }
  });
  it("recursion_round_trip_mutual_recursion", async () => {
    const a = new A({ b: new B({ a: null }) });
    const b = new B({ a: new A({ b: null }) });
    expect(await round_trip_a(a)).toEqual(a);
    expect(await round_trip_b(b)).toEqual(b);
  });
  it("recursion_round_trip_scc_t1_t2_t3", async () => {
    const t1 = new T1({ via2: new T2({ via1: null, via3: null }), via3: null });
    const t2 = new T2({ via1: null, via3: new T3({ via1: null, via2: null }) });
    const t3 = new T3({ via1: null, via2: null });
    expect(await round_trip_t1(t1)).toEqual(t1);
    expect(await round_trip_t2(t2)).toEqual(t2);
    expect(await round_trip_t3(t3)).toEqual(t3);
  });
  it("recursion_round_trip_scc_t4_t5_t6", async () => {
    const t4 = new T4({ via5: new T5({ via4: null, via6: null }), via6: null });
    const t5 = new T5({ via4: null, via6: new T6({ via4: null, via5: null }) });
    const t6 = new T6({ via4: null, via5: null });
    expect(await round_trip_t4(t4)).toEqual(t4);
    expect(await round_trip_t5(t5)).toEqual(t5);
    expect(await round_trip_t6(t6)).toEqual(t6);
  });
});

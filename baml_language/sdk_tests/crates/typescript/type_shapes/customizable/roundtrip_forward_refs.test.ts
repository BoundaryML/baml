// Roundtrip coverage for baml_sdk/forward_refs — ported from test_forward_refs.py.
// `round_trip_node` is uninhabitable (required self-ref); import-only.
import { ListRef } from "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Other,
  GNode,
  type RecList,
  type RecListWithOther,
  round_trip_other,
  round_trip_rec_list,
  round_trip_rec_list_with_other,
  round_trip_node, // eslint-disable-line @typescript-eslint/no-unused-vars
  round_trip_g_node_int,
} from "./baml_sdk/forward_refs/index.js";

void round_trip_node; // import-only: required self-ref is uninhabitable host-side

describe("roundtrip forward_refs", async () => {
  it("forward_refs_round_trip_other", async () => {
    const o = new Other({ v: 7 });
    expect(await round_trip_other(o)).toBe(o);
  });
  it("forward_refs_round_trip_rec_list", async () => {
    const inner = new ListRef<RecList>({ alias: "forward_refs.RecList" }, [2, 3]);
    const outer = new ListRef<RecList>({ alias: "forward_refs.RecList" }, [1, inner]);
    const back = (await round_trip_rec_list(outer)) as ListRef<RecList>;
    expect(back).toBeInstanceOf(ListRef);
    expect(back.equals(outer)).toBe(true);
    expect(back.get(0)).toBe(1);
    expect([...(back.get(1) as ListRef<RecList>)]).toEqual([2, 3]);
  });
  it("forward_refs_round_trip_rec_list_with_other", async () => {
    // RecListWithOther = int | Other | RecListWithOther[]
    expect(await round_trip_rec_list_with_other(1)).toBe(1);
    const list = new ListRef<RecListWithOther>({ alias: "forward_refs.RecListWithOther" }, [1, 2]);
    const back = (await round_trip_rec_list_with_other(list)) as ListRef<RecListWithOther>;
    expect(back).toBeInstanceOf(ListRef);
    expect(back.equals(list)).toBe(true);
    expect([...back]).toEqual([1, 2]);
  });
  // `GNode<int>` is a generic class passed directly as an argument. The TS
  // encoder now sends it as a FQN-tagged `class_value` with the value-level
  // class type-args channel (`class_ty`), so the engine decodes it to an
  // `Instance` and accepts it into the generic class slot. (No `$types` is
  // passed, so the arg lowers to the unknown/top wildcard.)
  it("forward_refs_round_trip_g_node_int", async () => {
    // Leaf node carries children=[] — exercises the empty-list round trip.
    const leaf = new GNode<number>({
      children: new ListRef<GNode<number>>({ class: GNode, args: ["int"] }, []),
      $types: { T: "int" },
    });
    const g = new GNode<number>({
      children: new ListRef<GNode<number>>({ class: GNode, args: ["int"] }, [leaf]),
      $types: { T: "int" },
    });
    expect(await round_trip_g_node_int(g)).toBe(g);
  });
});

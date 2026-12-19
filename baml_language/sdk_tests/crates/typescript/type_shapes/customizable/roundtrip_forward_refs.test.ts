import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Other,
  GNode,
  round_trip_other_sync,
  round_trip_rec_list_sync,
  round_trip_rec_list_with_other_sync,
  round_trip_node_sync, // eslint-disable-line @typescript-eslint/no-unused-vars
  round_trip_g_node_int_sync,
} from "./baml_sdk/forward_refs/index.js";

void round_trip_node_sync;

describe("roundtrip forward_refs", () => {
  it("forward_refs_round_trip_other", () => {
    const o = new Other({ v: 7 });
    expect(round_trip_other_sync(o)).toEqual(o);
  });
  it("forward_refs_round_trip_rec_list", () =>
    expect(round_trip_rec_list_sync([1, [2, 3]])).toEqual([1, [2, 3]]));
  it("forward_refs_round_trip_rec_list_with_other", () => {
    expect(round_trip_rec_list_with_other_sync(1)).toBe(1);
    expect(round_trip_rec_list_with_other_sync([1, 2])).toEqual([1, 2]);
  });
  it("forward_refs_round_trip_g_node_int", () => {
    const g = new GNode<number>({ children: [new GNode<number>({ children: [] })] });
    expect(round_trip_g_node_int_sync(g)).toEqual(g);
  });
});

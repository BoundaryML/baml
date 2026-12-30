// Roundtrip coverage for baml_sdk/class_refs — ported from test_class_refs.py.
import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import { Inner, Outer, make_outer, round_trip_inner, round_trip_outer  } from "./baml_sdk/class_refs/index.js";

describe("roundtrip class_refs", async () => {
  it("class_refs_make_outer", async () => {
    const o = await make_outer(5);
    expect(o.inner.value).toBe(5);
  });
  it("class_refs_round_trip_inner", async () => {
    const i = new Inner({ value: 3 });
    expect(await round_trip_inner(i)).toEqual(i);
  });
  it("class_refs_round_trip_outer", async () => {
    const o = new Outer({ inner: new Inner({ value: 9 }) });
    expect(await round_trip_outer(o)).toEqual(o);
  });
});

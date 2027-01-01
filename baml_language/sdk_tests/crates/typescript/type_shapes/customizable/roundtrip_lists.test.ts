// Roundtrip coverage for baml_sdk/lists — ported from test_lists.py.
import { ListRef } from "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  ListContainer,
  round_trip_ints,
  round_trip_optional_strings,
  round_trip_union_list,
  round_trip_list_container,
} from "./baml_sdk/lists/index.js";

describe("roundtrip lists", async () => {
  it("lists_round_trip_ints", async () => {
    const xs = new ListRef<number>("int", [1, 2, 3]);
    const back = await round_trip_ints(xs);
    expect(back).toBe(xs);
    expect([...back]).toEqual([1, 2, 3]);
  });
  it("lists_round_trip_empty_list", async () => {
    const xs = new ListRef<number>("int", []);
    const back = await round_trip_ints(xs);
    expect(back).toBe(xs);
    expect([...back]).toEqual([]);
  });
  it("lists_round_trip_optional_strings", async () => {
    const xs = new ListRef<string | null>({ optional: "string" }, ["a", null, "b"]);
    const back = await round_trip_optional_strings(xs);
    expect(back).toBe(xs);
    expect([...back]).toEqual(["a", null, "b"]);
  });
  it("lists_round_trip_union_list", async () => {
    const xs = new ListRef<number | string>({ union: ["int", "string"] }, [1, "two", 3]);
    const back = await round_trip_union_list(xs);
    expect(back).toBe(xs);
    expect([...back]).toEqual([1, "two", 3]);
  });
  it("lists_round_trip_list_container", async () => {
    const c = new ListContainer({
      ints: new ListRef<number>("int", [1, 2]),
      optional_strings: new ListRef<string | null>({ optional: "string" }, [null, "z"]),
      union_list: new ListRef<number | string>({ union: ["int", "string"] }, [1, "x"]),
    });
    const back = await round_trip_list_container(c);
    expect(back).toBe(c);
    expect([...back.ints]).toEqual([1, 2]);
    expect([...back.optional_strings]).toEqual([null, "z"]);
    expect([...back.union_list]).toEqual([1, "x"]);
  });
});

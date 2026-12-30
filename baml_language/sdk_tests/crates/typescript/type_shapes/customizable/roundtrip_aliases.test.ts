// Roundtrip coverage for baml_sdk/aliases — ported from test_aliases.py.
import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  AliasContainer,
  round_trip_string_list,
  round_trip_rec_list,
  round_trip_alias_container,
} from "./baml_sdk/aliases/index.js";

describe("roundtrip aliases", async () => {
  it("aliases_round_trip_string_list", async () =>
    expect(await round_trip_string_list(["a", "b"])).toEqual(["a", "b"]));
  it("aliases_round_trip_rec_list", async () => {
    // RecList = int | RecList[]
    expect(await round_trip_rec_list(1)).toBe(1);
    expect(await round_trip_rec_list([1, [2, 3]])).toEqual([1, [2, 3]]);
  });
  it("aliases_round_trip_alias_container", async () => {
    const c = new AliasContainer({ list_field: ["x"], rec_field: [1, [2]] });
    expect(await round_trip_alias_container(c)).toEqual(c);
  });
});

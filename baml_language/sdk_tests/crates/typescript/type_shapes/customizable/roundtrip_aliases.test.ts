// Roundtrip coverage for baml_sdk/aliases — ported from test_aliases.py.
import { ListRef } from "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  AliasContainer,
  type RecList,
  round_trip_string_list,
  round_trip_rec_list,
  round_trip_alias_container,
} from "./baml_sdk/aliases/index.js";

const REC_LIST = { alias: "aliases.RecList" };

describe("roundtrip aliases", async () => {
  it("aliases_round_trip_string_list", async () => {
    const s = new ListRef<string>("string", ["a", "b"]);
    const back = await round_trip_string_list(s);
    expect(back).toBe(s);
    expect([...back]).toEqual(["a", "b"]);
  });
  it("aliases_round_trip_rec_list", async () => {
    // RecList = int | RecList[]
    expect(await round_trip_rec_list(1)).toBe(1);
    const inner = new ListRef<RecList>(REC_LIST, [2, 3]);
    const outer = new ListRef<RecList>(REC_LIST, [1, inner]);
    const back = (await round_trip_rec_list(outer)) as ListRef<RecList>;
    expect(back).toBeInstanceOf(ListRef);
    expect(back.equals(outer)).toBe(true);
    expect(back.get(0)).toBe(1);
    expect([...(back.get(1) as ListRef<RecList>)]).toEqual([2, 3]);
  });
  it("aliases_round_trip_alias_container", async () => {
    const c = new AliasContainer({
      list_field: new ListRef<string>("string", ["x"]),
      rec_field: new ListRef<RecList>(REC_LIST, [1, new ListRef<RecList>(REC_LIST, [2])]),
    });
    expect(await round_trip_alias_container(c)).toBe(c);
  });
});

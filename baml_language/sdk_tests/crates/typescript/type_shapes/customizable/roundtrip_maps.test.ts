// Roundtrip coverage for baml_sdk/maps — ported from test_maps.py.
import { ListRef, MapRef } from "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Sentiment,
  Resume,
  MapContainer,
  round_trip_simple_map,
  round_trip_enum_keyed_map,
  round_trip_list_valued_map,
  round_trip_sentiment,
  round_trip_resume,
  round_trip_map_container,
} from "./baml_sdk/maps/index.js";

describe("roundtrip maps", async () => {
  it("maps_round_trip_simple_map", async () => {
    const m = new MapRef<string, number>("string", "int", { a: 1, b: 2 });
    const back = await round_trip_simple_map(m);
    expect(back).toBe(m);
    expect(back.get("a")).toBe(1);
    expect(back.get("b")).toBe(2);
    expect(back.size).toBe(2);
  });
  it("maps_round_trip_enum_keyed_map", async () => {
    const up = new Resume({ name: "up" });
    const m = new MapRef<string, Resume>("string", Resume, [[Sentiment.Positive, up]]);
    const back = await round_trip_enum_keyed_map(m);
    expect(back).toBe(m);
    expect(back.get(Sentiment.Positive)).toBe(up);
  });
  it("maps_round_trip_list_valued_map", async () => {
    const vals = new ListRef<number>("int", [1, 2]);
    const m = new MapRef<string, ListRef<number>>("string", { list: "int" }, [["k", vals]]);
    const back = await round_trip_list_valued_map(m);
    expect(back).toBe(m);
    expect([...back.get("k")!]).toEqual([1, 2]);
  });
  it("maps_round_trip_sentiment", async () =>
    expect(await round_trip_sentiment(Sentiment.Positive)).toBe(Sentiment.Positive));
  it("maps_round_trip_resume", async () => {
    const r = new Resume({ name: "n" });
    expect(await round_trip_resume(r)).toBe(r);
  });
  it("maps_round_trip_map_container", async () => {
    const dn = new Resume({ name: "dn" });
    const enumKeyed = new MapRef<string, Resume>("string", Resume, [[Sentiment.Negative, dn]]);
    const c = new MapContainer({
      simple: new MapRef<string, number>("string", "int", { a: 1 }),
      enum_keyed: enumKeyed,
      list_valued: new MapRef<string, ListRef<number>>("string", { list: "int" }, [
        ["k", new ListRef<number>("int", [3])],
      ]),
    });
    const back = await round_trip_map_container(c);
    expect(back).toBe(c);
    expect(back.simple.get("a")).toBe(1);
    expect(back.enum_keyed.get(Sentiment.Negative)).toBe(dn);
    expect([...back.list_valued.get("k")!]).toEqual([3]);
  });
});

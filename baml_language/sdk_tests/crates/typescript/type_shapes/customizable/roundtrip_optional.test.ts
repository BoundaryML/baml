// Roundtrip coverage for baml_sdk/optional — ported from test_optional.py.
import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Resume,
  OptionalContainer,
  round_trip_optional_int,
  round_trip_optional_resume,
  round_trip_optional_union,
  round_trip_resume,
  round_trip_optional_container,
} from "./baml_sdk/optional/index.js";

describe("roundtrip optional", async () => {
  it("optional_round_trip_optional_int", async () => {
    expect(await round_trip_optional_int(5)).toBe(5);
    expect(await round_trip_optional_int(null)).toBeNull();
  });
  it("optional_round_trip_optional_resume", async () => {
    const r = new Resume({ name: "ada" });
    expect(await round_trip_optional_resume(r)).toEqual(r);
    expect(await round_trip_optional_resume(null)).toBeNull();
  });
  it("optional_round_trip_optional_union", async () => {
    expect(await round_trip_optional_union(3)).toBe(3);
    expect(await round_trip_optional_union("s")).toBe("s");
    expect(await round_trip_optional_union(null)).toBeNull();
  });
  it("optional_round_trip_resume", async () => {
    const r = new Resume({ name: "grace" });
    expect(await round_trip_resume(r)).toEqual(r);
  });
  it("optional_round_trip_optional_container", async () => {
    const c = new OptionalContainer({
      optional_int: null,
      optional_class: new Resume({ name: "x" }),
      optional_union: "y",
    });
    expect(await round_trip_optional_container(c)).toEqual(c);
  });
  // SDK_PARITY_LINT(skip): TypeScript constructor inits may leave nullable keys out
  it("optional_omitted_nullable_keys_read_as_null", async () => {
    // Constructor init type-checks without nullable keys, and the runtime reads
    // each omitted key as `null`. Plain object literals are strictly rejected at
    // the Bridge3 v7 handle boundary.
    const empty = new OptionalContainer({});
    const backEmpty = await round_trip_optional_container(empty);
    expect(backEmpty).toBe(empty);
    expect(backEmpty.optional_int).toBeNull();
    expect(backEmpty.optional_class).toBeNull();
    expect(backEmpty.optional_union).toBeNull();

    const r = new Resume({ name: "x" });
    const partial = new OptionalContainer({ optional_class: r });
    const backPartial = await round_trip_optional_container(partial);
    expect(backPartial).toBe(partial);
    expect(backPartial.optional_int).toBeNull();
    expect(backPartial.optional_class).toBe(r);
    expect(backPartial.optional_class?.name).toBe("x");
    expect(backPartial.optional_union).toBeNull();

    await expect(
      round_trip_optional_container({} as unknown as OptionalContainer),
    ).rejects.toThrow(TypeError);
  });
  // SDK_PARITY_LINT(skip): only TypeScript has a type-level check that a required key is present
  it("optional_omitted_required_key_is_rejected", async () => {
    // `tsc` fails if either `@ts-expect-error` stops being needed, so a
    // required key cannot silently become optional.
    // @ts-expect-error `name` is required (and plain objects are rejected)
    await expect(round_trip_resume({})).rejects.toThrow(TypeError);
    // @ts-expect-error `name` is required
    expect(() => new Resume({})).toThrow(/requires field `name`/);
  });
});

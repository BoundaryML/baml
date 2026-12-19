import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Resume,
  OptionalContainer,
  round_trip_optional_int_sync,
  round_trip_optional_resume_sync,
  round_trip_optional_union_sync,
  round_trip_resume_sync,
  round_trip_optional_container_sync,
} from "./baml_sdk/optional/index.js";

describe("roundtrip optional", () => {
  it("optional_round_trip_optional_int", () => {
    expect(round_trip_optional_int_sync(5)).toBe(5);
    expect(round_trip_optional_int_sync(null)).toBeNull();
  });
  it("optional_round_trip_optional_resume", () => {
    const r = new Resume({ name: "ada" });
    expect(round_trip_optional_resume_sync(r)).toEqual(r);
    expect(round_trip_optional_resume_sync(null)).toBeNull();
  });
  it("optional_round_trip_optional_union", () => {
    expect(round_trip_optional_union_sync(3)).toBe(3);
    expect(round_trip_optional_union_sync("s")).toBe("s");
    expect(round_trip_optional_union_sync(null)).toBeNull();
  });
  it("optional_round_trip_resume", () => {
    const r = new Resume({ name: "grace" });
    expect(round_trip_resume_sync(r)).toEqual(r);
  });
  it("optional_round_trip_optional_container", () => {
    const c = new OptionalContainer({
      optional_int: null,
      optional_class: new Resume({ name: "x" }),
      optional_union: "y",
    });
    expect(round_trip_optional_container_sync(c)).toEqual(c);
  });
  it("optional_omitted_nullable_keys_read_as_null", () => {
    const allNull = new OptionalContainer({
      optional_int: null,
      optional_class: null,
      optional_union: null,
    });
    expect(round_trip_optional_container_sync({})).toEqual(allNull);
    expect(round_trip_optional_container_sync(new OptionalContainer({}))).toEqual(allNull);
    expect(round_trip_optional_container_sync({ optional_class: { name: "x" } })).toEqual(
      new OptionalContainer({
        optional_int: null,
        optional_class: new Resume({ name: "x" }),
        optional_union: null,
      }),
    );
  });
  it("optional_omitted_required_key_is_rejected", () => {
    // @ts-expect-error `name` is required
    expect(() => round_trip_resume_sync({})).toThrow(/requires field `name`/);
    // @ts-expect-error `name` is required
    expect(() => round_trip_resume_sync(new Resume({}))).toThrow(/requires field `name`/);
  });
});

// Roundtrip coverage for baml_sdk/primitives — ported from
// python_pydantic2/.../roundtrip_tests/test_primitives.py.
import "./baml_sdk/index.js"; // initializes the BAML runtime
import { describe, it, expect } from "vitest";
import {
  Primitives,
  return_int,
  return_float,
  return_string,
  return_bool,
  return_null,
  round_trip_uint8_array,
  round_trip_int,
  round_trip_float,
  round_trip_string,
  round_trip_bool,
  round_trip_null,
  round_trip_primitives,
} from "./baml_sdk/primitives/index.js";

describe("roundtrip primitives", async () => {
  it("primitives_return_int", async () => expect(await return_int()).toBeCloseTo(42));
  it("primitives_return_float", async () => expect(await return_float()).toBeCloseTo(3.14));
  it("primitives_return_string", async () => expect(await return_string()).toBe("hello"));
  it("primitives_return_bool", async () => expect(await return_bool()).toBe(true));
  it("primitives_return_null", async () => expect(await return_null()).toBeNull());

  it("primitives_round_trip_int", async () => expect(await round_trip_int(7)).toBeCloseTo(7));
  it("primitives_round_trip_float", async () =>
    expect(await round_trip_float(2.5)).toBeCloseTo(2.5));
  it("primitives_round_trip_string", async () => expect(await round_trip_string("hi")).toBe("hi"));
  it("primitives_round_trip_bool", async () => expect(await round_trip_bool(false)).toBe(false));
  it("primitives_round_trip_null", async () => expect(await round_trip_null(null)).toBeNull());

  it("primitives_round_trip_uint8_array", async () => {
    const r = await round_trip_uint8_array(new Uint8Array([0, 1, 2]));
    expect(Array.from(r as Uint8Array)).toEqual([0, 1, 2]);
  });

  it("primitives_round_trip_primitives", async () => {
    const p = new Primitives({
      int_field: 1,
      float_field: 1.5,
      string_field: "s",
      bool_field: true,
      null_field: null,
      uint8array_field: new Uint8Array([97, 98]),
    });
    const r = await round_trip_primitives(p);
    expect(r).toBeInstanceOf(Primitives);
    expect(r.int_field).toBeCloseTo(1);
    expect(r.float_field).toBeCloseTo(1.5);
    expect(r.string_field).toBe("s");
    expect(r.bool_field).toBe(true);
    expect(r.null_field).toBeNull();
    expect(Array.from(r.uint8array_field as Uint8Array)).toEqual([97, 98]);
  });
});

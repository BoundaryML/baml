import "./baml_sdk/index.js";
import { BamlPanic } from "@boundaryml/baml-bridge";
import { describe, expect, it } from "vitest";
import type { json } from "./baml_sdk/baml/json/index.js";
import {
  call_json_callback,
  json_callback_kind,
  json_kind_sync,
  json_path_string_sync,
  json_path_string_or_sync,
  round_trip_json_sync,
  round_trip_json,
} from "./baml_sdk/go_json_tests/index.js";

describe("function_calls — host-supplied json typed narrowing", () => {
  const object = {
    type: "ok",
    nested: { list: [1, { deep: "found" }] },
  };

  it("host_supplied_json_supports_typed_narrowing", () => {
    expect(json_kind_sync(object)).toBe("object");
    expect(json_kind_sync([1])).toBe("array");
    expect(json_kind_sync("text")).toBe("string");
    expect(json_kind_sync(3)).toBe("other");

    expect(json_path_string_sync(object, ".type")).toBe("ok");
    expect(json_path_string_sync(object, ".nested.list[1].deep")).toBe("found");
    expect(json_path_string_or_sync(object, ".missing", "fallback")).toBe("fallback");

    expect(() => json_path_string_sync(object, ".absent")).toThrow(/missing field/);
  });

  it("json_returned_from_host_callback_supports_typed_narrowing", async () => {
    await expect(
      json_callback_kind((value) => ({ wrapped: value }), "payload"),
    ).resolves.toBe("object");
  });
});

function nestedJson(depth: number): json {
  let value: json = 1;
  for (let level = 0; level < depth; level += 1) value = [value];
  return value;
}

describe("function_calls — json nested deeper than the wire carries", () => {
  it("json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument", async () => {
    expect(round_trip_json_sync(nestedJson(30))).toEqual(nestedJson(30));
    await expect(round_trip_json(nestedJson(30))).resolves.toEqual(nestedJson(30));
    for (const depth of [60, 1000]) {
      expect(() => round_trip_json_sync(nestedJson(depth))).toThrow(
        /round_trip_json: argument `value`.*nested too deeply for the boundary/,
      );
      await expect(round_trip_json(nestedJson(depth))).rejects.toThrow(
        /round_trip_json: argument `value`.*nested too deeply for the boundary/,
      );
    }
  });

  it("json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result", async () => {
    await expect(
      call_json_callback(() => nestedJson(30), 1),
    ).resolves.toEqual(nestedJson(30));
    for (const depth of [60, 200]) {
      try {
        await call_json_callback(() => nestedJson(depth), 1);
        expect.unreachable(`a callback result nested ${depth} deep crossed`);
      } catch (caught) {
        expect(caught).toBeInstanceOf(BamlPanic);
        expect((caught as BamlPanic).className).toMatch(/^baml\.panics\./);
        expect((caught as BamlPanic).message).toMatch(/result.*nested too deeply for the boundary/);
      }
    }
  });
});

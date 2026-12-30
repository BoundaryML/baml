// Host-supplied json must materialize with `json` container typing.
//
// Inbound objects/arrays from the TypeScript bridge carry no element-type
// annotation on the wire; the engine must re-annotate them with the
// `baml.json.json` alias so typed narrowing inside BAML — `match (j) {
// let m: map<string, json> => ... }`, and therefore `baml.json.path` /
// `path_or` — treats them exactly like BAML-born `baml.json.parse` values.
import { BamlPanic  } from "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import type { json } from "./baml_sdk/baml/json/index.js";
import {
  call_json_callback,
  json_callback_kind,
  json_kind,
  json_path_string,
  json_path_string_or,
  round_trip_json,
} from "./baml_sdk/go_json_tests/index.js";

describe("function_calls — host-supplied json typed narrowing", async () => {
  const object = {
    type: "ok",
    nested: { list: [1, { deep: "found" }] },
  };

  it("host_supplied_json_supports_typed_narrowing", async () => {
    expect(await json_kind(object)).toBe("object");
    expect(await json_kind([1])).toBe("array");
    expect(await json_kind("text")).toBe("string");
    expect(await json_kind(3)).toBe("other");

    expect(await json_path_string(object, ".type")).toBe("ok");
    expect(await json_path_string(object, ".nested.list[1].deep")).toBe("found");
    expect(await json_path_string_or(object, ".missing", "fallback")).toBe("fallback");

    await expect(json_path_string(object, ".absent")).rejects.toThrow(/missing field/);
  });

  it("json_returned_from_host_callback_supports_typed_narrowing", async () => {
    // json returned from a host callback converts on the host-return path
    // (no argument coercion pass); it must narrow identically.
    await expect(
      json_callback_kind((value) => ({ wrapped: value }), "payload"),
    ).resolves.toBe("object");
  });
});

/** A json value whose lists nest `depth` deep around a `1`. */
function nestedJson(depth: number): json {
  let value: json = 1;
  for (let level = 0; level < depth; level += 1) value = [value];
  return value;
}

// The native binary format limits value nesting to 256 levels, so a value
// nested 30 deep fits and one nested 260 deep is refused cleanly.
describe("function_calls — json nested deeper than the wire carries", async () => {
  it("json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument", async () => {
    // Well inside the bound, the value crosses both ways.
    expect(await round_trip_json(nestedJson(30))).toEqual(nestedJson(30));
    await expect(round_trip_json(nestedJson(30))).resolves.toEqual(nestedJson(30));
    // Past 256 levels: refused cleanly without exhausting the stack.
    for (const depth of [260, 1000]) {
      await expect(round_trip_json(nestedJson(depth))).rejects.toThrow(
        /nested (?:too deeply|deeper than 256)/,
      );
      await expect(round_trip_json(nestedJson(depth))).rejects.toThrow(
        /nested (?:too deeply|deeper than 256)/,
      );
    }
  });

  it("json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result", async () => {
    // Well inside the bound, the callback's result crosses back into BAML.
    await expect(
      call_json_callback(() => nestedJson(30), 1),
    ).resolves.toEqual(nestedJson(30));
    // Past 256 levels, the boundary refuses the result and raises a BamlPanic.
    for (const depth of [260, 400]) {
      try {
        await call_json_callback(() => nestedJson(depth), 1);
        expect.unreachable(`a callback result nested ${depth} deep crossed`);
      } catch (caught) {
        expect(caught).toBeInstanceOf(BamlPanic);
        expect((caught as BamlPanic).className).toMatch(/^baml\.panics\./);
        expect((caught as BamlPanic).message).toMatch(/nested deeper than 256/);
      }
    }
  });
});

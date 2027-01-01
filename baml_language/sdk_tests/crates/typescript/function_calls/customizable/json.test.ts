// Host-supplied json must materialize with `json` container typing.
//
// In Bridge3 Format v7, composite json values cross as typed `ListRef<json>`
// and `MapRef<string, json>` handles constructed with the `"json"` type token,
// so typed narrowing inside BAML — `match (j) { let m: map<string, json> => ... }`,
// and therefore `baml.json.path` / `path_or` — treats them identically to
// BAML-born `baml.json.parse` values.
import { ListRef, MapRef } from "./baml_sdk/index.js";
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

function makeObject(): MapRef<string, json> {
  return new MapRef<string, json>("string", "json", [
    ["type", "ok"],
    [
      "nested",
      new MapRef<string, json>("string", "json", [
        [
          "list",
          new ListRef<json>("json", [
            1,
            new MapRef<string, json>("string", "json", [["deep", "found"]]),
          ]),
        ],
      ]),
    ],
  ]);
}

describe("function_calls — host-supplied json typed narrowing", async () => {
  it("host_supplied_json_supports_typed_narrowing", async () => {
    const object = makeObject();
    expect(await json_kind(object)).toBe("object");
    expect(await json_kind(new ListRef<json>("json", [1]))).toBe("array");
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
      json_callback_kind(
        (value) => new MapRef<string, json>("string", "json", [["wrapped", value]]),
        "payload",
      ),
    ).resolves.toBe("object");
  });
});

/** A json value whose lists nest `depth` deep around a `1`. */
function nestedJson(depth: number): json {
  let value: json = 1;
  for (let level = 0; level < depth; level += 1) value = new ListRef<json>("json", [value]);
  return value;
}

// Bridge3 Format v7 uses flat non-recursive handles on bex2_heap: each
// `ListRef<json>` crosses as a single u64 handle ID, so deep chains (30, 260,
// 400, 1000) cross cleanly both as arguments and as callback results without
// hitting the old 256-level recursive wire limit.
describe("function_calls — json nested deeper than the wire carries", async () => {
  it("json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument", async () => {
    for (const depth of [30, 260, 1000]) {
      const value = nestedJson(depth) as ListRef<json>;
      const back = (await round_trip_json(value)) as ListRef<json>;
      expect(back).toBeInstanceOf(ListRef);
      expect(back.equals(value)).toBe(true);
    }
  });

  it("json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result", async () => {
    for (const depth of [30, 260, 400]) {
      const value = nestedJson(depth) as ListRef<json>;
      const back = (await call_json_callback(() => value, 1)) as ListRef<json>;
      expect(back).toBeInstanceOf(ListRef);
      expect(back.equals(value)).toBe(true);
    }
  });
});

// Instances the runtime keeps to itself (`baml.hash.DefaultHasher`) cross as
// references: one passed back is the same instance, wherever a class can sit.
// Its state shows which instance a call reached: one hasher fed "a" and then
// "b" hashes as a fresh one fed "ab".
import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import { DefaultHasher  } from "./baml_sdk/baml/hash/index.js";
import {
  HasherMarker,
  describe_hasher_or_marker,
  hash_after,
  hasher_or_marker,
  hasher_through_callback,
  hasher_twice,
  hasher_under,
  hold_hasher,
  make_hasher,
  maybe_hasher,
  same_hasher,
} from "./baml_sdk/references/index.js";

describe("function_calls — references", async () => {
  it("references_a_returned_instance_passed_back_is_the_same_instance", async () => {
    const hasher = await make_hasher();
    await hash_after(hasher, "a");
    const fedTwice = await hash_after(hasher, "b");
    expect(fedTwice).toBe(await hash_after(await make_hasher(), "ab"));
    // Negative control: a fresh hasher fed only "b" differs.
    expect(fedTwice).not.toBe(await hash_after(await make_hasher(), "b"));
  });

  it("references_one_engine_instance_is_one_reference", async () => {
    const hasher = await make_hasher();
    expect(hasher).toBeInstanceOf(DefaultHasher);
    expect(await same_hasher(hasher)).toBe(hasher);
    expect(await make_hasher()).not.toBe(hasher);
  });

  it("references_containers_hold_the_instance", async () => {
    const hasher = await make_hasher();
    expect(await maybe_hasher(true)).toBeInstanceOf(DefaultHasher);
    expect(await maybe_hasher(false)).toBeNull();
    const twice = await hasher_twice(hasher);
    expect(twice.length).toBe(2);
    expect(twice.get(0)).toBe(hasher);
    expect(twice.get(1)).toBe(hasher);
    expect((await hasher_under("key", hasher)).get("key")).toBe(hasher);
  });

  it("references_a_field_holds_the_instance", async () => {
    const hasher = await make_hasher();
    const holder = await hold_hasher("label", hasher);
    expect(holder.label).toBe("label");
    expect(holder.hasher).toBe(hasher);
  });

  it("references_a_union_selects_the_instance_arm", async () => {
    expect(await hasher_or_marker(true)).toBeInstanceOf(DefaultHasher);
    const marker = await hasher_or_marker(false);
    expect(marker).toBeInstanceOf(HasherMarker);
    expect((marker as HasherMarker).tag).toBe("marker");
    expect(await describe_hasher_or_marker(await make_hasher())).toBe("hasher");
    expect(await describe_hasher_or_marker(new HasherMarker({ tag: "marker" }))).toBe("marker");
  });

  it("references_a_callback_receives_and_returns_the_instance", async () => {
    const hasher = await make_hasher();
    const received: DefaultHasher[] = [];
    const callback = (value: DefaultHasher) => {
      received.push(value);
      return value;
    };
    await expect(hasher_through_callback(hasher, callback)).resolves.toBe(hasher);
    expect(received).toEqual([hasher]);
    expect(received[0]).toBe(hasher);
  });
});

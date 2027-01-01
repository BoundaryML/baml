import { ListRef } from "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import {
  CountSource,
  Plain,
  TextSource,
  Wrap,
  take_any,
  take_list,
  take_pair,
  take_pinned,
} from "./baml_sdk/projection/index.js";

// A generic function whose result is a projection the bound does not fix:
// `take_any<T extends Source>(source: T): T.Item`, typed by a conditional
// type over the implementations of `Source`
// (`T extends TextSource ? string : T extends CountSource ? number : ...`).
describe("function_calls — projection", async () => {
  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_any_text_source", async () => {
    const got: string = await take_any(new TextSource({ text: "hi" }));
    expect(got).toBe("hi");
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_any_count_source", async () => {
    const got: number = await take_any(new CountSource({ count: 3 }));
    expect(got).toBe(3);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_any_async", async () => {
    expect(await take_any(new TextSource({ text: "async" }))).toBe("async");
    expect(await take_any(new CountSource({ count: 4 }))).toBe(4);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_pinned", async () => {
    expect(await take_pinned(new TextSource({ text: "pinned" }))).toBe("pinned");
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_generic_implementor", async () => {
    const got: ListRef<number> = await take_any(
      new Wrap<number>({ items: new ListRef<number>("int", [1, 2, 3]), $types: { U: "int" } }),
      { $types: { T: { class: Wrap, args: ["int"] } } },
    );
    expect([...got]).toEqual([1, 2, 3]);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_list", async () => {
    const got: ListRef<string> = await take_list(new TextSource({ text: "x" }));
    expect([...got]).toEqual(["x", "x"]);
    expect([...(await take_list(new CountSource({ count: 2 })))]).toEqual([2, 2]);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_parameter", async () => {
    const got: ListRef<number> = await take_pair(new CountSource({ count: 1 }), 5);
    expect([...got]).toEqual([1, 5]);
    expect([...(await take_pair(new TextSource({ text: "a" }), "b"))]).toEqual(["a", "b"]);
    // @ts-expect-error `item` is the source's item: a number for `CountSource`.
    await expect(take_pair(new CountSource({ count: 1 }), "b")).rejects.toThrow();
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_broken_bound_refused", async () => {
    // `Plain` implements no `Source`: the library refuses the instance.
    await expect(take_any(new Plain({ text: "no" }) as any)).rejects.toThrow();
  });
});

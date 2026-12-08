import "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import {
  CountSource,
  Plain,
  TextSource,
  Wrap,
  take_any,
  take_any_sync,
  take_list_sync,
  take_pair_sync,
  take_pinned_sync,
} from "./baml_sdk/projection/index.js";

// A generic function whose result is a projection the bound does not fix:
// `take_any<T extends Source>(source: T): T.Item`, typed by a conditional
// type over the implementations of `Source`
// (`T extends TextSource ? string : T extends CountSource ? number : ...`).
describe("function_calls — projection", () => {
  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_any_text_source", () => {
    const got: string = take_any_sync(new TextSource({ text: "hi" }));
    expect(got).toBe("hi");
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_any_count_source", () => {
    const got: number = take_any_sync(new CountSource({ count: 3 }));
    expect(got).toBe(3);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_any_async", async () => {
    expect(await take_any(new TextSource({ text: "async" }))).toBe("async");
    expect(await take_any(new CountSource({ count: 4 }))).toBe(4);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_take_pinned", () => {
    expect(take_pinned_sync(new TextSource({ text: "pinned" }))).toBe("pinned");
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_generic_implementor", () => {
    const got: number[] = take_any_sync(new Wrap<number>({ items: [1, 2, 3] }), { $types: { T: { class: Wrap, args: ["int"] } } });
    expect(got).toEqual([1, 2, 3]);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_list", () => {
    const got: string[] = take_list_sync(new TextSource({ text: "x" }));
    expect(got).toEqual(["x", "x"]);
    expect(take_list_sync(new CountSource({ count: 2 }))).toEqual([2, 2]);
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_parameter", () => {
    const got: number[] = take_pair_sync(new CountSource({ count: 1 }), 5);
    expect(got).toEqual([1, 5]);
    expect(take_pair_sync(new TextSource({ text: "a" }), "b")).toEqual(["a", "b"]);
    // @ts-expect-error `item` is the source's item: a number for `CountSource`.
    expect(() => take_pair_sync(new CountSource({ count: 1 }), "b")).toThrow();
  });

  // SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
  it("projection_broken_bound_refused", () => {
    // `Plain` implements no `Source`: the library refuses the instance.
    expect(() => take_any_sync(new Plain({ text: "no" }) as any)).toThrow();
  });
});

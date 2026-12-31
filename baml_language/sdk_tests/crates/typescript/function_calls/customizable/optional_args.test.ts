import "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import { OptBox, optional_args_probe  } from "./baml_sdk/index.js";

describe("function_calls — optional_args_probe", async () => {
  it("optional_args_covers_the_runtime_matrix", async () => {
    expect([...(await optional_args_probe(1))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, {}))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, undefined))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: null }))]).toEqual([1, null, 99]);
    expect([...(await optional_args_probe(1, { opt1: 8 }))]).toEqual([1, 8, 99]);
    expect([...(await optional_args_probe(1, { opt2: null }))]).toEqual([1, 5, null]);
    expect([...(await optional_args_probe(1, { opt2: 9 }))]).toEqual([1, 5, 9]);
    expect([...(await optional_args_probe(1, { opt1: null, opt2: null }))]).toEqual([1, null, null]);
    expect([...(await optional_args_probe(1, { opt1: 8, opt2: 9 }))]).toEqual([1, 8, 9]);
  });

  it("optional_args_treats_undefined_as_omitted_and_keeps_null_distinct", async () => {
    expect([...(await optional_args_probe(1, { opt1: undefined }))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: undefined, opt2: null }))]).toEqual([1, 5, null]);
  });

  it("optional_args_async_samples", async () => {
    expect([...(await optional_args_probe(1))]).toEqual([1, 5, 99]);
    expect([...(await optional_args_probe(1, { opt1: null }))]).toEqual([1, null, 99]);
    expect([...(await optional_args_probe(1, { opt2: 9 }))]).toEqual([1, 5, 9]);
  });

  it("optional_args_rejects_invalid_runtime_calls_that_bypass_types", async () => {
    await expect((optional_args_probe as any)(1, { opt3: 1 })).rejects.toThrow();
    await expect((optional_args_probe as any)()).rejects.toThrow();
  });
});

describe("function_calls — OptBox optional method args", async () => {
  it("optional_args_covers_static_and_instance_optional_args", async () => {
    const box = await OptBox.make(10);
    expect(box.base).toBe(17);

    const box2 = await OptBox.make(10, { opt1: 0 });
    expect(box2.base).toBe(10);
    expect([...(await box2.probe(1))]).toEqual([10, 1, 5]);
    expect([...(await box2.probe(1, { opt1: 8 }))]).toEqual([10, 1, 8]);
  });
});

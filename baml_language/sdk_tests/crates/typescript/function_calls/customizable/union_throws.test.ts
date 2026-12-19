import "./baml_sdk/index.js";
import { raises_test } from "./baml_sdk/index.js";
import { BamlError } from "@boundaryml/baml-bridge";
import { describe, expect, it } from "vitest";

describe("function_calls — union throws className", () => {
  it("errors_union_throws_preserves_class_name", () => {
    let single: BamlError | undefined;
    try {
      raises_test.Reparse_sync("x");
    } catch (e) {
      single = e as BamlError;
    }
    let union: BamlError | undefined;
    try {
      raises_test.LoadDoc_sync("x");
    } catch (e) {
      union = e as BamlError;
    }

    expect(single).toBeInstanceOf(BamlError);
    expect(union).toBeInstanceOf(BamlError);
    expect(single!.className).toBe("user.raises_test.ParseError");
    expect(union!.className).toBe(single!.className);
    expect(union!.value).toBeInstanceOf(raises_test.ParseError);
  });
});

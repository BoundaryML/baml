// Roundtrip coverage for baml_sdk/literals — ported from test_literals.py.
import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Literals,
  return_literal42,
  return_literal_neg_one,
  return_literal_draft,
  return_literal_escaped,
  return_literal_true,
  return_literal_false,
  round_trip_literal42,
  round_trip_literal_draft,
  round_trip_literal_escaped,
  round_trip_literal_true,
  round_trip_literal_false,
  round_trip_literals,
} from "./baml_sdk/literals/index.js";

describe("roundtrip literals", async () => {
  it("literals_return_literals", async () => {
    expect(await return_literal42()).toBe(42);
    expect(await return_literal_neg_one()).toBe(-1);
    expect(await return_literal_draft()).toBe("draft");
    expect(await return_literal_escaped()).toBe('has "quotes"');
    expect(await return_literal_true()).toBe(true);
    expect(await return_literal_false()).toBe(false);
  });
  it("literals_round_trip_literal42", async () => expect(await round_trip_literal42(42)).toBe(42));
  it("literals_round_trip_literal_draft", async () =>
    expect(await round_trip_literal_draft("draft")).toBe("draft"));
  it("literals_round_trip_literal_escaped", async () =>
    expect(await round_trip_literal_escaped('has "quotes"')).toBe('has "quotes"'));
  it("literals_round_trip_literal_true", async () => expect(await round_trip_literal_true(true)).toBe(true));
  it("literals_round_trip_literal_false", async () =>
    expect(await round_trip_literal_false(false)).toBe(false));
  it("literals_round_trip_literals", async () => {
    const lit = new Literals({
      literal_42: 42,
      literal_draft: "draft",
      literal_escaped: 'has "quotes"',
      literal_true: true,
      literal_false: false,
    });
    expect(await round_trip_literals(lit)).toEqual(lit);
  });
});

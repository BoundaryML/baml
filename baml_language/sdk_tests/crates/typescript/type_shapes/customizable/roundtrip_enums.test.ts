// Roundtrip coverage for baml_sdk/enums — ported from test_enums.py.
import "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  Sentiment,
  Enums,
  pick_sentiment,
  pick_positive,
  round_trip_sentiment,
  round_trip_sentiment_positive,
  round_trip_enums,
} from "./baml_sdk/enums/index.js";

describe("roundtrip enums", async () => {
  it("enums_pick_sentiment", async () => {
    expect(await pick_sentiment(true)).toBe(Sentiment.Positive);
    expect(await pick_sentiment(false)).toBe(Sentiment.Negative);
  });
  it("enums_pick_positive", async () => expect(await pick_positive()).toBe(Sentiment.Positive));
  it("enums_round_trip_sentiment", async () =>
    expect(await round_trip_sentiment(Sentiment.Negative)).toBe(Sentiment.Negative));
  it("enums_round_trip_sentiment_positive", async () =>
    expect(await round_trip_sentiment_positive(Sentiment.Positive)).toBe(Sentiment.Positive));
  it("enums_round_trip_enums", async () => {
    const e = new Enums({ bare_enum: Sentiment.Positive, variant_as_type: Sentiment.Positive });
    expect(await round_trip_enums(e)).toEqual(e);
  });
});

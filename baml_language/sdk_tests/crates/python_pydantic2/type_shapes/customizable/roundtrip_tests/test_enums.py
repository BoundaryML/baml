"""Roundtrip coverage for `baml_sdk.enums` — enums + EnumVariant-as-type."""

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.enums import (
    Sentiment,
    Enums,
    pick_sentiment,
    pick_positive,
    round_trip_sentiment,
    round_trip_sentiment_positive,
    round_trip_enums,
)


async def test_enums_pick_sentiment():
    assert await pick_sentiment(b=True) == Sentiment.Positive
    assert await pick_sentiment(b=False) == Sentiment.Negative


async def test_enums_pick_positive():
    assert await pick_positive() == Sentiment.Positive


async def test_enums_round_trip_sentiment():
    assert await round_trip_sentiment(s=Sentiment.Negative) == Sentiment.Negative


async def test_enums_round_trip_sentiment_positive():
    # EnumVariant-as-type: the variant tag is dropped during TIR→codegen,
    # so the Python type is just `Sentiment`.
    assert await round_trip_sentiment_positive(s=Sentiment.Positive) == Sentiment.Positive


async def test_enums_round_trip_enums():
    e = Enums(bare_enum=Sentiment.Positive, variant_as_type=Sentiment.Positive)
    assert await round_trip_enums(e=e) == e

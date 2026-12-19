
import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.maps import (
    Sentiment,
    Resume,
    round_trip_simple_map_sync,
    round_trip_list_valued_map_sync,
    round_trip_sentiment_sync,
    round_trip_resume_sync,
)

def test_maps_round_trip_simple_map():
    assert round_trip_simple_map_sync(m={"a": 1, "b": 2}) == {"a": 1, "b": 2}


def test_maps_round_trip_list_valued_map():
    assert round_trip_list_valued_map_sync(m={"k": [1, 2]}) == {"k": [1, 2]}


def test_maps_round_trip_sentiment():
    assert round_trip_sentiment_sync(s=Sentiment.Positive) == Sentiment.Positive


def test_maps_round_trip_resume():
    r = Resume(name="n")
    assert round_trip_resume_sync(r=r) == r

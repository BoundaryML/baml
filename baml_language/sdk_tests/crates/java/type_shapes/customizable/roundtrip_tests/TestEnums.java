package roundtrip_tests;

import static org.junit.jupiter.api.Assertions.assertEquals;

import baml_sdk.enums.Enums;
import baml_sdk.enums.Fns;
import baml_sdk.enums.Sentiment;
import org.junit.jupiter.api.Test;

class TestEnums {

    @Test
    void test_enums_pick_sentiment() {
        assertEquals(Sentiment.Positive, Fns.pick_sentiment(true));
        assertEquals(Sentiment.Negative, Fns.pick_sentiment(false));
    }

    @Test
    void test_enums_pick_positive() {
        assertEquals(Sentiment.Positive, Fns.pick_positive());
    }

    @Test
    void test_enums_round_trip_sentiment() {
        assertEquals(Sentiment.Negative, Fns.round_trip_sentiment(Sentiment.Negative));
    }

    @Test
    void test_enums_round_trip_sentiment_positive() {
        assertEquals(
                Sentiment.Positive, Fns.round_trip_sentiment_positive(Sentiment.Positive));
    }

    @Test
    void test_enums_round_trip_enums() {
        Enums e = new Enums(Sentiment.Positive, Sentiment.Positive);
        assertEquals(e, Fns.round_trip_enums(e));
    }
}

package roundtrip_tests;

import static org.junit.jupiter.api.Assertions.assertEquals;

import baml_sdk.maps.Fns;
import baml_sdk.maps.Resume;
import baml_sdk.maps.Sentiment;
import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Test;

class TestMaps {

    @Test
    void test_maps_round_trip_simple_map() {
        assertEquals(
                Map.of("a", 1L, "b", 2L), Fns.round_trip_simple_map(Map.of("a", 1L, "b", 2L)));
    }

    @Test
    void test_maps_round_trip_list_valued_map() {
        assertEquals(
                Map.of("k", List.of(1L, 2L)),
                Fns.round_trip_list_valued_map(Map.of("k", List.of(1L, 2L))));
    }

    @Test
    void test_maps_round_trip_sentiment() {
        assertEquals(Sentiment.Positive, Fns.round_trip_sentiment(Sentiment.Positive));
    }

    @Test
    void test_maps_round_trip_resume() {
        Resume r = new Resume("n");
        assertEquals(r, Fns.round_trip_resume(r));
    }
}

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.BamlError;
import baml_bridge.BamlPanic;
import baml_sdk.baml.json.PathError;
import baml_sdk.baml.json.json;
import baml_sdk.baml.panics.SdkPanic;
import baml_sdk.go_json_tests.Fns;
import java.math.BigInteger;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.function.Function;
import org.junit.jupiter.api.Test;

class TestJson {

    private static json narrowingFixture() {
        json deep = new json.jsonMapValue(Map.of("deep", new json.StringValue("found")));
        json list = new json.jsonListValue(List.of(new json.IntValue(1L), deep));
        json nested = new json.jsonMapValue(Map.of("list", list));
        return new json.jsonMapValue(
                Map.of("type", new json.StringValue("ok"), "nested", nested));
    }

    @Test
    void test_host_supplied_json_supports_typed_narrowing() {
        json obj = narrowingFixture();

        assertEquals("object", Fns.json_kind(obj));
        assertEquals("array", Fns.json_kind(new json.jsonListValue(List.of(new json.IntValue(1L)))));
        assertEquals("string", Fns.json_kind(new json.StringValue("text")));
        assertEquals("other", Fns.json_kind(new json.IntValue(3L)));

        assertEquals("ok", Fns.json_path_string(obj, ".type"));
        assertEquals("found", Fns.json_path_string(obj, ".nested.list[1].deep"));
        assertEquals("fallback", Fns.json_path_string_or(obj, ".missing", "fallback"));

        BamlError exc =
                assertThrows(BamlError.class, () -> Fns.json_path_string(obj, ".absent"));
        PathError pathError = assertInstanceOf(PathError.class, exc.value());
        assertTrue(pathError.message().contains("missing field"), pathError.message());
    }

    @Test
    void test_json_returned_from_host_callback_supports_typed_narrowing() {
        Function<json, json> cb = v -> new json.jsonMapValue(Map.of("wrapped", v));

        assertEquals("object", Fns.json_callback_kind(cb, new json.StringValue("payload")));
    }

    @Test
    void test_empty_json_containers_round_trip() {
        json emptyArray = new json.jsonListValue(List.of());
        json emptyObject = new json.jsonMapValue(Map.of());
        assertEquals(emptyArray, Fns.round_trip_json(emptyArray));
        assertEquals(emptyObject, Fns.round_trip_json(emptyObject));
        assertEquals("array", Fns.json_kind(emptyArray));
        assertEquals("object", Fns.json_kind(emptyObject));
        assertEquals(emptyArray, Fns.round_trip_json_alias(emptyArray));

        json nested = new json.jsonListValue(List.of(emptyArray));
        assertEquals(nested, Fns.round_trip_json(nested));
        json mixed = new json.jsonMapValue(
                Map.of("items", emptyArray, "meta", emptyObject, "n", new json.IntValue(1L)));
        assertEquals(mixed, Fns.round_trip_json(mixed));

        assertEquals(List.of(), Fns.round_trip_json_list(List.of()));
        assertEquals(List.of(emptyArray, emptyObject), Fns.round_trip_json_list(List.of(emptyArray, emptyObject)));
        assertEquals(Map.of("k", emptyArray), Fns.round_trip_json_map(Map.of("k", emptyArray)));

        assertEquals("array", Fns.json_callback_kind(v -> new json.jsonListValue(List.of()), emptyObject));
    }

    @Test
    void test_json_bigint_round_trips_as_bigint() {
        json small = new json.BigintValue(BigInteger.valueOf(5));
        assertEquals(small, Fns.round_trip_json(small));
    }

    private static json nestedJson(int depth) {
        json value = new json.IntValue(1L);
        for (int i = 0; i < depth; i++) {
            value = new json.jsonListValue(List.of(value));
        }
        return value;
    }

    private static json nestedJsonObjects(int depth) {
        json value = new json.IntValue(1L);
        for (int i = 0; i < depth; i++) {
            value = new json.jsonMapValue(Map.of("k", value));
        }
        return value;
    }

    private static void assertRefusedAsTooDeep(Throwable error) {
        IllegalArgumentException refused = assertInstanceOf(IllegalArgumentException.class, error);
        assertTrue(
                refused.getMessage().startsWith("cannot encode argument 'value': ")
                        && refused.getMessage().contains("nested too deeply"),
                refused.getMessage());
    }

    private static void assertBridgeFailure(BamlPanic panic) {
        assertEquals("baml.panics.SdkPanic", panic.class_name());
        SdkPanic failure = assertInstanceOf(SdkPanic.class, panic.value());
        assertTrue(failure.message().contains("nested too deeply"), failure.message());
    }

    @Test
    void test_json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument() {
        assertEquals(nestedJson(30), Fns.round_trip_json(nestedJson(30)));
        for (int depth : new int[] {60, 1000}) {
            json value = nestedJson(depth);
            assertRefusedAsTooDeep(assertThrows(Throwable.class, () -> Fns.round_trip_json(value)));
        }
        ExecutionException failed = assertThrows(
                ExecutionException.class,
                () -> Fns.round_trip_json_async(nestedJson(60)).get(60, TimeUnit.SECONDS));
        assertRefusedAsTooDeep(failed.getCause());
    }

    @Test
    void test_json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result() {
        assertEquals(
                nestedJson(30),
                Fns.call_json_callback(v -> nestedJson(30), new json.IntValue(1L)));
        for (int depth : new int[] {60, 200}) {
            assertBridgeFailure(assertThrows(
                    BamlPanic.class,
                    () -> Fns.call_json_callback(v -> nestedJson(depth), new json.IntValue(1L))));
        }
    }

    @Test
    void test_json_nested_at_the_wire_limit_crosses_and_one_level_more_is_refused() {
        assertEquals(nestedJson(48), Fns.round_trip_json(nestedJson(48)));
        assertEquals(nestedJsonObjects(32), Fns.round_trip_json(nestedJsonObjects(32)));
        assertRefusedAsTooDeep(assertThrows(Throwable.class, () -> Fns.round_trip_json(nestedJson(49))));
        assertRefusedAsTooDeep(
                assertThrows(Throwable.class, () -> Fns.round_trip_json(nestedJsonObjects(33))));

        assertEquals(nestedJson(48), Fns.call_json_callback(v -> nestedJson(48), new json.IntValue(1L)));
        assertEquals(
                nestedJsonObjects(32),
                Fns.call_json_callback(v -> nestedJsonObjects(32), new json.IntValue(1L)));
        assertBridgeFailure(assertThrows(
                BamlPanic.class,
                () -> Fns.call_json_callback(v -> nestedJson(49), new json.IntValue(1L))));
        assertBridgeFailure(assertThrows(
                BamlPanic.class,
                () -> Fns.call_json_callback(v -> nestedJsonObjects(33), new json.IntValue(1L))));
    }
}

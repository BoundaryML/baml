package roundtrip_tests;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;

import baml_bridge.Union2;
import baml_sdk.unions.Fns;
import baml_sdk.unions.T;
import baml_sdk.unions.UnionContainer;
import java.util.List;
import org.junit.jupiter.api.Test;

class TestUnions {

    @Test
    void test_unions_round_trip_null_to_end() {
        assertEquals(
                new Union2.Arm0<Long, String>(1L),
                Fns.round_trip_null_to_end(new Union2.Arm0<Long, String>(1L)));
        assertEquals(
                new Union2.Arm1<Long, String>("s"),
                Fns.round_trip_null_to_end(new Union2.Arm1<Long, String>("s")));
        assertNull(Fns.round_trip_null_to_end(null));
    }

    @Test
    void test_unions_round_trip_dedup() {
        assertEquals(
                new Union2.Arm0<Long, String>(2L),
                Fns.round_trip_dedup(new Union2.Arm0<Long, String>(2L)));
        assertEquals(
                new Union2.Arm1<Long, String>("x"),
                Fns.round_trip_dedup(new Union2.Arm1<Long, String>("x")));
    }

    @Test
    void test_unions_round_trip_singleton_unwrap() {
        assertEquals(7L, Fns.round_trip_singleton_unwrap(7L));
    }

    @Test
    void test_unions_round_trip_optional_plus_null() {
        assertEquals(
                new Union2.Arm0<T, String>(new T(1L)),
                Fns.round_trip_optional_plus_null(new Union2.Arm0<T, String>(new T(1L))));
        assertEquals(
                new Union2.Arm1<T, String>("s"),
                Fns.round_trip_optional_plus_null(new Union2.Arm1<T, String>("s")));
        assertNull(Fns.round_trip_optional_plus_null(null));
    }

    @Test
    void test_unions_round_trip_str_or_int_list() {
        assertEquals(
                new Union2.Arm1<List<String>, List<Long>>(List.of(1L, 2L, 3L)),
                Fns.round_trip_str_or_int_list(
                        new Union2.Arm1<List<String>, List<Long>>(List.of(1L, 2L, 3L))));
        assertEquals(
                new Union2.Arm0<List<String>, List<Long>>(List.of("a", "b")),
                Fns.round_trip_str_or_int_list(
                        new Union2.Arm0<List<String>, List<Long>>(List.of("a", "b"))));
        assertEquals(
                new Union2.Arm0<List<String>, List<Long>>(List.of()),
                Fns.round_trip_str_or_int_list(
                        new Union2.Arm0<List<String>, List<Long>>(List.of())));
        assertEquals(
                new Union2.Arm1<List<String>, List<Long>>(List.of()),
                Fns.round_trip_str_or_int_list(
                        new Union2.Arm1<List<String>, List<Long>>(List.of())));
    }

    @Test
    void test_unions_round_trip_t() {
        assertEquals(new T(4L), Fns.round_trip_t(new T(4L)));
    }

    @Test
    void test_unions_round_trip_union_container() {
        UnionContainer c =
                new UnionContainer(
                        null,
                        new Union2.Arm1<Long, String>("d"),
                        5L,
                        new Union2.Arm0<T, String>(new T(2L)));
        assertEquals(c, Fns.round_trip_union_container(c));
    }
}

package roundtrip_tests;

import static org.junit.jupiter.api.Assertions.assertEquals;

import baml_sdk.aliases.AliasContainer;
import baml_sdk.aliases.Fns;
import baml_sdk.aliases.RecList;
import java.util.List;
import org.junit.jupiter.api.Test;

class TestAliases {

    @Test
    void test_aliases_round_trip_string_list() {
        assertEquals(List.of("a", "b"), Fns.round_trip_string_list(List.of("a", "b")));
    }

    @Test
    void test_aliases_round_trip_rec_list() {
        assertEquals(
                new RecList.IntValue(1L), Fns.round_trip_rec_list(new RecList.IntValue(1L)));

        RecList nested =
                new RecList.RecListListValue(
                        List.of(
                                new RecList.IntValue(1L),
                                new RecList.RecListListValue(
                                        List.of(
                                                new RecList.IntValue(2L),
                                                new RecList.IntValue(3L)))));
        assertEquals(nested, Fns.round_trip_rec_list(nested));

        RecList empty = new RecList.RecListListValue(List.of());
        assertEquals(empty, Fns.round_trip_rec_list(empty));
        RecList emptyInside =
                new RecList.RecListListValue(List.of(empty, new RecList.IntValue(1L), empty));
        assertEquals(emptyInside, Fns.round_trip_rec_list(emptyInside));
    }

    @Test
    void test_aliases_round_trip_alias_container() {
        AliasContainer c =
                new AliasContainer(
                        List.of("x"),
                        new RecList.RecListListValue(
                                List.of(
                                        new RecList.IntValue(1L),
                                        new RecList.RecListListValue(List.of(new RecList.IntValue(2L))))));
        assertEquals(c, Fns.round_trip_alias_container(c));
    }
}

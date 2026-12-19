import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.BamlType;
import baml_bridge.BamlTypes;
import baml_sdk.generic_tests.ContainerShapes;
import baml_sdk.generic_tests.Fns;
import baml_sdk.generic_tests.GenericBox;
import baml_sdk.generic_tests.GenericPair;
import baml_sdk.generic_tests.GenericRecursive;
import baml_sdk.generic_tests.GenericTriple;
import baml_sdk.generic_tests.NamedStatic;
import baml_sdk.generic_tests.StringIntPair;
import baml_sdk.raises_test.ParseError;
import java.util.List;
import java.util.Map;
import org.junit.jupiter.api.Test;

class TestGenericCalls {

    @Test
    void test_generic_calls_identity_explicit() {
        assertEquals(5L, Fns.identity(5L, BamlTypes.of("T", BamlType.INT)));
        assertEquals("hi", Fns.identity("hi", BamlTypes.of("T", BamlType.STRING)));

        StringIntPair pair = new StringIntPair("a", 1L);
        assertEquals(pair, Fns.identity(pair, BamlTypes.of("T", BamlType.of(StringIntPair.class))));

        GenericBox<GenericBox<String>> box =
                GenericBox.of(
                        BamlType.of(GenericBox.class, BamlType.STRING),
                        GenericBox.of(BamlType.STRING, "hello"));
        assertEquals(
                box,
                Fns.identity(
                        box,
                        BamlTypes.of(
                                "T",
                                BamlType.of(
                                        GenericBox.class,
                                        BamlType.of(GenericBox.class, BamlType.STRING)))));

        GenericTriple<GenericBox<String>, Double, Boolean> triple =
                GenericTriple.of(
                        BamlType.of(GenericBox.class, BamlType.STRING),
                        BamlType.FLOAT,
                        BamlType.BOOL,
                        GenericBox.of(BamlType.STRING, "hello"),
                        List.of(1.1, 2.2),
                        Map.of("lorem", true, "ipsum", false));
        assertEquals(
                triple,
                Fns.identity(
                        triple,
                        BamlTypes.of(
                                "T",
                                BamlType.of(
                                        GenericTriple.class,
                                        BamlType.of(GenericBox.class, BamlType.STRING),
                                        BamlType.FLOAT,
                                        BamlType.BOOL))));
    }

    @Test
    void test_generic_calls_identity_explicit_class_cannot_restate_an_instance() {
        ParseError error = new ParseError("boom");
        IllegalArgumentException ex =
                assertThrows(
                        IllegalArgumentException.class,
                        () ->
                                Fns.<Object>identity(
                                        error,
                                        BamlTypes.of(
                                                "T",
                                                BamlType.classByFqn(
                                                        "user.method_self_edges.MethodSelfError"))));
        String message = String.valueOf(ex.getMessage());
        assertTrue(message.contains("'x'"), message);
        assertTrue(message.contains("user.raises_test.ParseError"), message);
        assertTrue(message.contains("user.method_self_edges.MethodSelfError"), message);
    }

    @Test
    void test_generic_calls_identity_async_explicit() {
        assertEquals(7L, Fns.identity_async(7L, BamlTypes.of("T", BamlType.INT)).join());
    }

    @Test
    void test_generic_calls_tag_or_value_explicit() {
        assertEquals("int", Fns.tag_or_value(5L, BamlTypes.of("T", BamlType.INT)));
        assertEquals("string", Fns.tag_or_value("plain", BamlTypes.of("T", BamlType.STRING)));
        StringIntPair pair = new StringIntPair("b", 2L);
        assertTrue(
                Fns.tag_or_value(pair, BamlTypes.of("T", BamlType.of(StringIntPair.class)))
                        .contains("StringIntPair"));
    }

    @Test
    void test_generic_calls_make_triple_explicit() {
        var t =
                Fns.make_triple(
                        1L,
                        List.of("a", "b"),
                        Map.of("k", true),
                        BamlTypes.of("A", BamlType.INT)
                                .and("B", BamlType.STRING)
                                .and("C", BamlType.BOOL));
        assertInstanceOf(GenericTriple.class, t);
        assertEquals(1L, t.first());
        assertEquals(List.of("a", "b"), t.second());
        assertEquals(Map.of("k", true), t.third());
    }

    @Test
    void test_generic_calls_one_type_arg_explicit() {
        assertEquals("int", Fns.one_type_arg(BamlTypes.of("T", BamlType.INT)));
        assertEquals("string", Fns.one_type_arg(BamlTypes.of("T", BamlType.STRING)));
        String nested =
                Fns.one_type_arg(BamlTypes.of("T", BamlType.of(GenericBox.class, BamlType.INT)));
        assertTrue(nested.contains("GenericBox") && nested.contains("int"));
    }

    @Test
    void test_generic_calls_two_type_args_explicit() {
        assertEquals(
                "int | string",
                Fns.two_type_args(BamlTypes.of("A", BamlType.INT).and("B", BamlType.STRING)));
    }

    @Test
    void test_generic_calls_generic_free_fn_requires_binding() {
        IllegalArgumentException excOne =
                assertThrows(IllegalArgumentException.class, () -> Fns.one_type_arg());
        assertTrue(excOne.getMessage().contains("could not infer a type"));
        assertTrue(excOne.getMessage().contains("one_type_arg"));
        IllegalArgumentException excTwo =
                assertThrows(IllegalArgumentException.class, () -> Fns.two_type_args());
        assertTrue(excTwo.getMessage().contains("could not infer a type"));
    }

    @Test
    void test_generic_calls_subscript_wrong_arity_raises() {
        assertThrows(
                IllegalArgumentException.class,
                () -> Fns.two_type_args(BamlTypes.of("A", BamlType.INT)));
    }

    @Test
    void test_generic_calls_consume_int_wrapper_baseline() {
        assertEquals(9L, Fns.consume_int_wrapper(GenericBox.of(BamlType.INT, 9L)));
    }

    @Test
    void test_generic_calls_genericbox_get_explicit() {
        GenericBox<Long> b = GenericBox.of(BamlType.INT, 5L);
        assertEquals("int", b.get());
    }

    @Test
    void test_generic_calls_genericbox_pair_with_explicit() {
        GenericBox<Long> b = GenericBox.of(BamlType.INT, 5L);
        assertEquals("int | string", b.pair_with("hello world", BamlTypes.of("U", BamlType.STRING)));
    }

    @Test
    void test_generic_calls_genericbox_new_static_explicit() {
        GenericBox<Long> box = GenericBox.new$(5L, BamlTypes.of("V", BamlType.INT));
        assertInstanceOf(GenericBox.class, box);
        assertEquals(5L, box.value());
    }

    @Test
    void test_generic_calls_generic_static_infers_binding() {
        GenericBox<Long> box = GenericBox.new$(5L);
        assertInstanceOf(GenericBox.class, box);
        assertEquals(5L, box.value());
    }

    @Test
    void test_generic_calls_named_static_distinct_typevar_names() {
        assertEquals(
                "int | string",
                NamedStatic.make(1L, "x", BamlTypes.of("D", BamlType.INT).and("E", BamlType.STRING)));
    }

    @Test
    void test_generic_calls_instance_method_unparameterized_receiver_raises() {
        GenericBox<Long> unbound = new GenericBox<>(5L);
        IllegalArgumentException exc =
                assertThrows(
                        IllegalArgumentException.class,
                        () -> unbound.pair_with("x", BamlTypes.of("U", BamlType.STRING)));
        assertTrue(exc.getMessage().contains("receiver"));
    }

    @Test
    void test_generic_calls_extract_explicit() {
        GenericPair<GenericPair<Long, String>, GenericPair<Boolean, Double>> pair =
                GenericPair.of(
                        BamlType.of(GenericPair.class, BamlType.INT, BamlType.STRING),
                        BamlType.of(GenericPair.class, BamlType.BOOL, BamlType.FLOAT),
                        GenericPair.of(BamlType.INT, BamlType.STRING, 1L, "a"),
                        GenericPair.of(BamlType.BOOL, BamlType.FLOAT, true, 1.5));
        assertEquals(
                "int | string | bool | float",
                Fns.extract(
                        pair,
                        BamlTypes.of("A", BamlType.INT)
                                .and("B", BamlType.STRING)
                                .and("C", BamlType.BOOL)
                                .and("D", BamlType.FLOAT)));
    }

    @Test
    void test_generic_calls_parse_as_explicit() {
        StringIntPair pair =
                Fns.parse_as(
                        "{\"my_string\": \"x\", \"my_int\": 3}",
                        BamlTypes.of("T", BamlType.of(StringIntPair.class)));
        assertEquals(new StringIntPair("x", 3L), pair);
        assertEquals(42L, Fns.<Long>parse_as("42", BamlTypes.of("T", BamlType.INT)));
    }

    @Test
    void test_generic_calls_second_of_explicit() {
        assertEquals(
                "hi",
                Fns.second_of(
                        GenericPair.of(BamlType.INT, BamlType.STRING, 1L, "hi"),
                        BamlTypes.of("T", BamlType.STRING)));
        StringIntPair pair = new StringIntPair("z", 9L);
        GenericPair<Long, StringIntPair> p =
                GenericPair.of(BamlType.INT, BamlType.of(StringIntPair.class), 0L, pair);
        assertEquals(pair, Fns.second_of(p, BamlTypes.of("T", BamlType.of(StringIntPair.class))));
    }

    @Test
    void test_generic_calls_list_head_explicit() {
        GenericRecursive<Long> linkedList =
                GenericRecursive.of(
                        BamlType.INT, 7L, GenericRecursive.of(BamlType.INT, 8L, null));
        assertEquals(7L, Fns.list_head(linkedList, BamlTypes.of("T", BamlType.INT)));
    }

    @Test
    void test_generic_calls_choose_explicit() {
        assertEquals(1L, Fns.choose(1L, 2L, BamlTypes.of("T", BamlType.INT)));
        assertEquals("a", Fns.choose("a", "b", BamlTypes.of("T", BamlType.STRING)));
    }

    @Test
    void test_generic_calls_read_items_explicit() {
        ContainerShapes<Long> container =
                ContainerShapes.of(BamlType.INT, 1L, List.of(1L, 2L, 3L), Map.of("k", 4L), null, null);
        assertEquals(List.of(1L, 2L, 3L), Fns.read_items(container, BamlTypes.of("T", BamlType.INT)));
    }

    @Test
    void test_generic_calls_wrap_explicit() {
        GenericBox<Long> w = Fns.wrap(5L, BamlTypes.of("T", BamlType.INT));
        assertInstanceOf(GenericBox.class, w);
        assertEquals(5L, w.value());
    }

    @Test
    void test_generic_calls_make_int_box_reified() {
        GenericBox<Long> box = Fns.make_int_box();
        assertInstanceOf(GenericBox.class, box);
        assertEquals(List.of(BamlType.INT), box.bamlTypeArgs());
        assertEquals(7L, box.value());
    }

    @Test
    void test_generic_calls_make_int_container_reified() {
        ContainerShapes<Long> c = Fns.make_int_container();
        assertInstanceOf(ContainerShapes.class, c);
        assertEquals(List.of(BamlType.INT), c.bamlTypeArgs());
        assertEquals(1L, c.item());
        assertEquals(List.of(1L, 2L, 3L), c.items());
        assertEquals(Map.of("k", 4L), c.by_key());
        org.junit.jupiter.api.Assertions.assertNull(c.maybe());
        assertEquals(5L, c.mixed());
    }

    @Test
    void test_generic_calls_make_nested_box_reified() {
        GenericBox<GenericBox<Long>> outer = Fns.make_nested_box();
        assertInstanceOf(GenericBox.class, outer);
        assertEquals(List.of(BamlType.of(GenericBox.class, BamlType.INT)), outer.bamlTypeArgs());
        GenericBox<Long> inner = outer.value();
        assertInstanceOf(GenericBox.class, inner);
        assertEquals(List.of(BamlType.INT), inner.bamlTypeArgs());
        assertEquals(9L, inner.value());
    }

    @Test
    void test_generic_calls_make_int_str_bool_triple_reified() {
        GenericTriple<Long, String, Boolean> t = Fns.make_int_str_bool_triple();
        assertInstanceOf(GenericTriple.class, t);
        assertEquals(List.of(BamlType.INT, BamlType.STRING, BamlType.BOOL), t.bamlTypeArgs());
        assertEquals(1L, t.first());
        assertEquals(List.of("a", "b"), t.second());
        assertEquals(Map.of("k", true), t.third());
    }
}

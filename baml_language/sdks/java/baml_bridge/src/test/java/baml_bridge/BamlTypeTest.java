package baml_bridge;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.internal.WireWriter;

import java.math.BigInteger;

import org.junit.jupiter.api.Test;

class BamlTypeTest {
    private static final int TY_CLASS = 2;
    private static final int TY_MEDIA = 11;
    private static final int CLASS_NAME = 1;
    private static final int CLASS_TYPE_ARGS = 2;
    private static final int PRIM_KIND = 1;
    private static final int TY_PRIMITIVE = 1;
    private static final int PRIM_NULL = 5;

    private static byte[] classTyWire(String fqn, byte[]... typeArgs) {
        WireWriter cls = new WireWriter();
        cls.writeString(CLASS_NAME, fqn);
        for (byte[] arg : typeArgs) {
            cls.writeMessage(CLASS_TYPE_ARGS, arg);
        }
        WireWriter ty = new WireWriter();
        ty.writeMessage(TY_CLASS, cls.toByteArray());
        return ty.toByteArray();
    }

    private static void assertRoundTrips(BamlType token) {
        byte[] wire = token.toWireTy();
        BamlType back = BamlType.fromWireTy(wire);
        assertNotNull(back, () -> "fromWireTy returned null for " + token);
        assertEquals(token, back);
        assertArrayEquals(wire, back.toWireTy());
    }

    @Test
    void primitives_round_trip() {
        assertRoundTrips(BamlType.INT);
        assertRoundTrips(BamlType.BIGINT);
        assertRoundTrips(BamlType.STRING);
        assertRoundTrips(BamlType.BOOL);
        assertRoundTrips(BamlType.FLOAT);
    }

    @Test
    void int_wire_bytes_are_exact() {
        assertArrayEquals(new byte[] {0x0A, 0x02, 0x08, 0x02}, BamlType.INT.toWireTy());
    }

    @Test
    void list_round_trips_and_wire_bytes_are_exact() {
        assertRoundTrips(BamlType.list(BamlType.INT));
        assertArrayEquals(
                new byte[] {0x22, 0x06, 0x0A, 0x04, 0x0A, 0x02, 0x08, 0x02},
                BamlType.list(BamlType.INT).toWireTy());
    }

    @Test
    void map_round_trips() {
        assertRoundTrips(BamlType.map(BamlType.STRING, BamlType.INT));
        BamlType m = BamlType.fromWireTy(BamlType.map(BamlType.STRING, BamlType.BOOL).toWireTy());
        assertEquals(BamlType.map(BamlType.STRING, BamlType.BOOL), m);
        assertNotEquals(BamlType.map(BamlType.BOOL, BamlType.STRING), m);
    }

    @Test
    void optional_round_trips_and_models_T_question() {
        assertRoundTrips(BamlType.optional(BamlType.INT));
        byte[] wire = BamlType.optional(BamlType.INT).toWireTy();
        assertEquals(0x32, wire[0] & 0xFF);
    }

    @Test
    void union_round_trips_in_order() {
        BamlType u = BamlType.union(BamlType.INT, BamlType.STRING, BamlType.BOOL);
        assertRoundTrips(u);
        assertNotEquals(u, BamlType.union(BamlType.STRING, BamlType.INT, BamlType.BOOL));
    }

    @Test
    void nested_containers_round_trip() {
        assertRoundTrips(BamlType.list(BamlType.list(BamlType.STRING)));
        assertRoundTrips(
                BamlType.map(BamlType.STRING, BamlType.list(BamlType.optional(BamlType.INT))));
        assertRoundTrips(
                BamlType.union(
                        BamlType.list(BamlType.INT), BamlType.map(BamlType.STRING, BamlType.BOOL)));
    }

    @Test
    void literals_round_trip() {
        assertRoundTrips(BamlType.literalString("draft"));
        assertRoundTrips(BamlType.literalInt(3));
        assertRoundTrips(BamlType.literalBool(true));
        assertRoundTrips(BamlType.literalBool(false));
        assertRoundTrips(BamlType.literalBigint(new BigInteger("170141183460469231731687303715884105727")));
        assertRoundTrips(BamlType.literalFloat("1.5"));
    }

    @Test
    void literal_int_wire_bytes_are_exact() {
        assertArrayEquals(new byte[] {0x42, 0x02, 0x10, 0x03}, BamlType.literalInt(3).toWireTy());
    }

    @Test
    void distinct_literals_are_unequal() {
        assertNotEquals(BamlType.literalInt(3), BamlType.literalInt(4));
        assertNotEquals(BamlType.literalString("a"), BamlType.literalString("b"));
        assertNotEquals(BamlType.literalString("3"), BamlType.literalInt(3));
    }

    @Test
    void class_type_arg_can_be_a_container() {
        byte[] wire = classTyWire("foo.Bar", BamlType.list(BamlType.INT).toWireTy());
        BamlType token = BamlType.fromWireTy(wire);
        assertNotNull(token);
        assertArrayEquals(wire, token.toWireTy());

        byte[] wire2 =
                classTyWire(
                        "foo.Baz",
                        BamlType.optional(BamlType.STRING).toWireTy(),
                        BamlType.map(BamlType.STRING, BamlType.INT).toWireTy());
        BamlType token2 = BamlType.fromWireTy(wire2);
        assertNotNull(token2);
        assertArrayEquals(wire2, token2.toWireTy());
    }

    @Test
    void out_of_grammar_arms_decode_to_null() {
        WireWriter media = new WireWriter();
        media.writeMessage(TY_MEDIA, new byte[0]);
        assertNull(BamlType.fromWireTy(media.toByteArray()));
    }

    @Test
    void null_and_uint8array_are_types_on_the_wire() {
        for (BamlType primitive : new BamlType[] {BamlType.NULL, BamlType.BYTES}) {
            assertEquals(primitive, BamlType.fromWireTy(primitive.toWireTy()));
        }
        WireWriter prim = new WireWriter();
        prim.writeInt64(PRIM_KIND, PRIM_NULL);
        WireWriter nullPrim = new WireWriter();
        nullPrim.writeMessage(TY_PRIMITIVE, prim.toByteArray());
        assertEquals(BamlType.NULL, BamlType.fromWireTy(nullPrim.toByteArray()));
        BamlType bytesOrString = BamlType.union(BamlType.BYTES, BamlType.STRING);
        assertEquals(bytesOrString, BamlType.fromWireTy(bytesOrString.toWireTy()));
        assertTrue(BamlType.INT.matchesStructural(BamlType.union(BamlType.INT, BamlType.NULL)));
    }

    @Test
    void anonymous_declarations_are_held_but_never_stated() {
        WireWriter cls = new WireWriter();
        cls.writeString(4, "Anon#1");
        WireWriter ty = new WireWriter();
        ty.writeMessage(2, cls.toByteArray());
        assertEquals(BamlType.adoptWireTy(ty.toByteArray()), BamlType.fromWireTy(ty.toByteArray()));
        assertTrue(!BamlType.classByFqn("user.x.Anon").matchesStructural(BamlType.fromWireTy(ty.toByteArray())));
        BamlType held = BamlType.adoptWireTy(ty.toByteArray());
        assertEquals("Anon#1", held.toString());
        assertNull(held.fqn());
        assertTrue(!held.isStatable());
        assertTrue(!BamlType.list(held).isStatable());
        assertThrows(IllegalArgumentException.class, held::toWireTy);
        assertEquals(held, BamlType.adoptWireTy(ty.toByteArray()));
    }

    @Test
    void a_type_value_the_grammar_cannot_hold_is_refused() {
        WireWriter ty = new WireWriter();
        ty.writeMessage(15, new byte[0]);
        assertThrows(IllegalStateException.class, () -> BamlType.adoptWireTy(ty.toByteArray()));
    }

    @Test
    void class_with_out_of_grammar_type_arg_poisons_the_token() {
        WireWriter media = new WireWriter();
        media.writeMessage(TY_MEDIA, new byte[0]);
        byte[] wire = classTyWire("foo.Bar", media.toByteArray());
        assertNull(BamlType.fromWireTy(wire));
    }

    @Test
    void decode_only_hints_never_encode() {
        IllegalStateException tv = assertThrows(
                IllegalStateException.class, () -> BamlType.typeVar("T").toWireTy());
        assertTrue(tv.getMessage().contains("decode-only"), tv.getMessage());
        assertTrue(BamlType.UNKNOWN.matchesStructural(BamlType.INT));
        assertTrue(BamlType.typeVar("T").matchesStructural(BamlType.list(BamlType.STRING)));
    }

    @Test
    void class_by_fqn_needs_no_registration_and_has_value_semantics() {
        BamlType a = BamlType.classByFqn("ai.stream.Stream");
        assertEquals(BamlType.classByFqn("ai.stream.Stream"), a);
        assertEquals("ai.stream.Stream", a.fqn());
        BamlType g = BamlType.classByFqn("user.g.Wrapper", BamlType.INT);
        assertNotEquals(BamlType.classByFqn("user.g.Wrapper"), g);
        assertNotEquals(g, BamlType.classByFqn("user.g.Wrapper", BamlType.STRING));
    }

    @Test
    void compare_to_is_structural_and_consistent_with_equals() {
        assertEquals(0, BamlType.INT.compareTo(BamlType.INT));
        assertNotEquals(0, BamlType.INT.compareTo(BamlType.STRING));
        assertEquals(
                -BamlType.STRING.compareTo(BamlType.INT),
                BamlType.INT.compareTo(BamlType.STRING));
        assertNotEquals(0, BamlType.literalInt(1).compareTo(BamlType.literalInt(2)));
        java.util.List<BamlType> a = new java.util.ArrayList<>(
                java.util.List.of(BamlType.STRING, BamlType.INT, BamlType.INT));
        java.util.List<BamlType> b = new java.util.ArrayList<>(
                java.util.List.of(BamlType.INT, BamlType.STRING));
        a = a.stream().distinct().sorted().toList();
        b = b.stream().distinct().sorted().toList();
        assertEquals(a, b);
        assertEquals(a.hashCode(), b.hashCode());
    }

    @Test
    void function_and_unknown_round_trip() {
        BamlType fn = BamlType.function(
                java.util.List.of(
                        new BamlType.Param(null, BamlType.INT, false),
                        new BamlType.Param("limit", BamlType.optional(BamlType.INT), true)),
                BamlType.STRING,
                BamlType.UNKNOWN);
        BamlType back = BamlType.fromWireTy(fn.toWireTy());
        assertEquals(fn, back);
        assertEquals(BamlType.Kind.FUNCTION, back.kind());
        assertEquals("limit", back.functionParams().get(1).name());
        assertEquals(BamlType.UNKNOWN, back.functionThrows());
        assertEquals("(int, limit: int? = ...) -> string throws unknown", fn.toString());
        assertArrayEquals(new byte[] {0x52, 0x00}, BamlType.UNKNOWN.toWireTy());
    }
}

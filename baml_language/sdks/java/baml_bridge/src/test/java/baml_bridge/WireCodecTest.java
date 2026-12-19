package baml_bridge;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.internal.ProtoReader;
import baml_bridge.internal.ProtoWriter;
import baml_bridge.internal.WireDepth;
import baml_bridge.internal.WireWriter;
import baml_sdk.baml.media.Image;

import java.math.BigInteger;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.junit.jupiter.api.BeforeAll;
import org.junit.jupiter.api.Test;

class WireCodecTest {
    private static final int OV_NULL = 2;
    private static final int OV_STRING = 3;
    private static final int OV_INT = 4;
    private static final int OV_FLOAT = 5;
    private static final int OV_BOOL = 6;
    private static final int OV_CLASS = 7;
    private static final int OV_ENUM = 8;
    private static final int OV_LITERAL = 9;
    private static final int OV_LIST = 11;
    private static final int OV_MAP = 12;
    private static final int OV_UNION = 13;
    private static final int OV_UINT8ARRAY = 19;
    private static final int OV_BIGINT = 20;

    private static byte[] okEnvelope(byte[] outboundValue) {
        WireWriter w = new WireWriter();
        w.writeMessage(1, outboundValue);
        return w.toByteArray();
    }

    private static byte[] ovInt(long v) {
        WireWriter w = new WireWriter();
        w.writeInt64(OV_INT, v);
        return w.toByteArray();
    }

    private static byte[] ovBigint(BigInteger v) {
        WireWriter w = new WireWriter();
        w.writeString(OV_BIGINT, v.toString(16));
        return w.toByteArray();
    }

    @Test
    void decode_ok_int() {
        assertEquals(42L, ProtoReader.decodeOutboundResult(okEnvelope(ovInt(42))));
    }

    @Test
    void decode_ok_negative_int() {
        assertEquals(-7L, ProtoReader.decodeOutboundResult(okEnvelope(ovInt(-7))));
    }

    @Test
    void bigint_type_token_matches_only_bigint_values() {
        assertTrue(ProtoReader.armMatchesValue(BamlType.BIGINT, ovBigint(BigInteger.TEN)));
        assertFalse(ProtoReader.armMatchesValue(BamlType.BIGINT, ovString("10")));
    }

    @Test
    void decode_ok_string() {
        WireWriter w = new WireWriter();
        w.writeString(OV_STRING, "héllo");
        assertEquals("héllo", ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_bool() {
        WireWriter w = new WireWriter();
        w.writeBool(OV_BOOL, true);
        assertEquals(Boolean.TRUE, ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_double() {
        WireWriter w = new WireWriter();
        w.writeDouble(OV_FLOAT, 3.5);
        assertEquals(3.5, ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_null() {
        WireWriter nullMsg = new WireWriter();
        WireWriter w = new WireWriter();
        w.writeMessage(OV_NULL, nullMsg.toByteArray());
        assertNull(ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_absent_oneof_is_null() {
        assertNull(ProtoReader.decodeOutboundResult(new byte[0]));
    }

    @Test
    void decode_ok_bytes() {
        WireWriter w = new WireWriter();
        w.writeBytes(OV_UINT8ARRAY, new byte[] {0, 1, 2, (byte) 0xFF});
        assertArrayEquals(
                new byte[] {0, 1, 2, (byte) 0xFF},
                (byte[]) ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_bigint() {
        BigInteger big = new BigInteger("123456789012345678901234567890");
        WireWriter w = new WireWriter();
        w.writeString(OV_BIGINT, big.toString(16));
        assertEquals(big, ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void bigint_cap_matches_workspace_formula() {
        assertEquals((1 << 28) / 4 + 2, ProtoReader.MAX_BIGINT_HEX_LEN);
    }

    @Test
    void bigint_at_cap_length_decodes() {
        String hex = "0".repeat(ProtoReader.MAX_BIGINT_HEX_LEN - 2) + "ff";
        assertEquals(ProtoReader.MAX_BIGINT_HEX_LEN, hex.length());
        assertEquals(BigInteger.valueOf(255), ProtoReader.parseHexBigInt(hex));
    }

    @Test
    void bigint_over_cap_length_rejects() {
        String hex = "f".repeat(ProtoReader.MAX_BIGINT_HEX_LEN + 1);
        IllegalStateException ex =
                assertThrows(IllegalStateException.class, () -> ProtoReader.parseHexBigInt(hex));
        assertTrue(ex.getMessage().contains("exceeds the workspace cap"));
        assertTrue(ex.getMessage().length() < 200);
    }

    @Test
    void bigint_malformed_hex_message_is_length_bounded() {
        String bad = "z".repeat(5000);
        IllegalStateException ex =
                assertThrows(IllegalStateException.class, () -> ProtoReader.parseHexBigInt(bad));
        assertTrue(ex.getMessage().contains("invalid bigint hex string"), ex.getMessage());
        assertTrue(ex.getMessage().contains("5000 chars"), ex.getMessage());
        assertTrue(ex.getMessage().length() < 200, "message too long: " + ex.getMessage());
        assertFalse(ex.getMessage().contains(bad));
    }

    @Test
    void bigint_malformed_hex_rejects() {
        for (String bad : new String[] {"12xz", "", "0x1f", " 1f", "1f ", "+1f", "-", "1_000"}) {
            assertThrows(
                    IllegalStateException.class,
                    () -> ProtoReader.parseHexBigInt(bad),
                    () -> "expected reject for " + '"' + bad + '"');
        }
    }

    @Test
    void bigint_negative_hex_round_trips() {
        assertEquals(BigInteger.valueOf(-42), ProtoReader.parseHexBigInt("-2a"));
        assertEquals(BigInteger.ZERO, ProtoReader.parseHexBigInt("0"));
    }

    @Test
    void decode_bigint_value_site_rejects_malformed() {
        WireWriter w = new WireWriter();
        w.writeString(OV_BIGINT, "not-a-number");
        assertThrows(
                IllegalStateException.class,
                () -> ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_literal_bigint_site_rejects_malformed() {
        WireWriter lit = new WireWriter();
        lit.writeString(4, "not-a-number");
        WireWriter w = new WireWriter();
        w.writeMessage(OV_LITERAL, lit.toByteArray());
        assertThrows(
                IllegalStateException.class,
                () -> ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_literal_int_unwraps() {
        WireWriter lit = new WireWriter();
        lit.writeInt64(2, 99);
        WireWriter w = new WireWriter();
        w.writeMessage(OV_LITERAL, lit.toByteArray());
        assertEquals(99L, ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_literal_float_from_source_text() {
        WireWriter lit = new WireWriter();
        lit.writeString(5, "2.75");
        WireWriter w = new WireWriter();
        w.writeMessage(OV_LITERAL, lit.toByteArray());
        assertEquals(2.75, ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_list() {
        WireWriter list = new WireWriter();
        list.writeMessage(2, ovInt(1));
        list.writeMessage(2, ovInt(2));
        list.writeMessage(2, ovInt(3));
        WireWriter w = new WireWriter();
        w.writeMessage(OV_LIST, list.toByteArray());
        assertEquals(
                List.of(1L, 2L, 3L),
                ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_ok_map() {
        WireWriter entry = new WireWriter();
        entry.writeString(1, "k");
        entry.writeMessage(2, ovInt(5));
        WireWriter map = new WireWriter();
        map.writeMessage(3, entry.toByteArray());
        WireWriter w = new WireWriter();
        w.writeMessage(OV_MAP, map.toByteArray());
        assertEquals(
                Map.of("k", 5L),
                ProtoReader.decodeOutboundResult(okEnvelope(w.toByteArray())));
    }

    @Test
    void decode_error_arm_throws_baml_error() {
        WireWriter messageField = new WireWriter();
        messageField.writeString(1, "message");
        WireWriter messageValue = new WireWriter();
        messageValue.writeString(OV_STRING, "boom");
        messageField.writeMessage(2, messageValue.toByteArray());

        WireWriter classValue = new WireWriter();
        classValue.writeString(1, "baml.errors.GenericSdkError");
        classValue.writeMessage(2, messageField.toByteArray());

        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_CLASS, classValue.toByteArray());

        WireWriter err = new WireWriter();
        err.writeMessage(1, ov.toByteArray());
        err.writeString(2, "File \"x.baml\", line 1, in f");

        WireWriter envelope = new WireWriter();
        envelope.writeMessage(2, err.toByteArray());

        BamlError thrown = assertThrows(
                BamlError.class,
                () -> ProtoReader.decodeOutboundResult(envelope.toByteArray()));
        assertEquals("baml.errors.GenericSdkError", thrown.class_name());
        assertEquals(List.of("File \"x.baml\", line 1, in f"), thrown.baml_trace());
        assertEquals(Map.of("message", "boom"), thrown.value());
    }

    @Test
    void inbound_encodes_call_id_and_kwargs() {
        byte[] bytes = ProtoWriter.encodeCallFunctionArgs(
                new String[] {"n"}, new Object[] {7L}, 123L);
        assertTrue(bytes.length > 0);
    }

    @Test
    void inbound_null_argument_is_absent_value() {
        byte[] bytes = ProtoWriter.encodeInboundValue(null);
        assertEquals(0, bytes.length);
    }

    @Test
    void inbound_null_kwarg_encodes_as_absent_value_entry() {
        byte[] got = ProtoWriter.encodeCallFunctionArgs(
                new String[] {"opt1"}, new Object[] {null}, 1L);

        WireWriter entry = new WireWriter();
        entry.writeString(1, "opt1");
        WireWriter expected = new WireWriter();
        expected.writeMessage(1, entry.toByteArray());
        expected.writeInt64(2, 1L);

        WireWriter invocation = new WireWriter();
        invocation.writeInt64(4, 0L); invocation.writeInt64(5, 1L);
        expected.writeMessage(6, invocation.toByteArray());
        assertArrayEquals(expected.toByteArray(), got);
    }

    @Test
    void inbound_bigint_in_range_uses_bigint_channel() {
        WireWriter five = new WireWriter();
        five.writeString(12, "5");
        assertArrayEquals(five.toByteArray(), ProtoWriter.encodeInboundValue(BigInteger.valueOf(5)));
        WireWriter minusTen = new WireWriter();
        minusTen.writeString(12, "-a");
        assertArrayEquals(minusTen.toByteArray(), ProtoWriter.encodeInboundValue(BigInteger.valueOf(-10)));
        assertNotEquals(
                java.util.Arrays.toString(ProtoWriter.encodeInboundValue(5L)),
                java.util.Arrays.toString(ProtoWriter.encodeInboundValue(BigInteger.valueOf(5))));
        assertArrayEquals(
                BamlType.list(BamlType.BIGINT).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(BigInteger.ONE))));
    }

    @Test
    void inbound_prompt_reuses_portable_prompt_ast_payload() {
        byte[] promptAst = {0x0a, 0x01, 0x78};
        byte[] got = ProtoWriter.encodeInboundValue(BamlPrompt.fromWire(promptAst));

        WireWriter expected = new WireWriter();
        expected.writeMessage(16, promptAst);
        assertArrayEquals(expected.toByteArray(), got);
    }

    @Test
    void inbound_unsupported_type_throws() {
        IllegalArgumentException ex = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeInboundValue(new Object()));
        assertTrue(
                ex.getMessage().contains("unsupported Java type java.lang.Object"),
                ex.getMessage());
    }

    private static Object nested(int levels, boolean maps) {
        Object value = 1L;
        for (int i = 0; i < levels; i++) {
            value = maps ? Map.of("k", value) : List.of(value);
        }
        return value;
    }

    @Test
    void the_depth_measure_counts_messages_as_the_decoder_does() {
        for (int levels : new int[] {1, 2, 10, 48, 49}) {
            assertEquals(2 * levels + 2, WireDepth.inboundValueDepth(
                    ProtoWriter.encodeInboundValue(nested(levels, false))));
            assertEquals(3 * levels + 1, WireDepth.inboundValueDepth(
                    ProtoWriter.encodeInboundValue(nested(levels, true))));
        }
        assertEquals(0, WireDepth.inboundValueDepth(ProtoWriter.encodeInboundValue(1L)));
    }

    @Test
    void inbound_value_nested_past_the_wire_bound_is_refused() {
        for (boolean maps : new boolean[] {false, true}) {
            int deepest = maps ? 32 : 48;
            ProtoWriter.encodeCallFunctionArgs(
                    new String[] {"value"}, new Object[] {nested(deepest, maps)}, 123L);
            ProtoWriter.encodeResult(nested(deepest, maps), BamlType.UNKNOWN);
            for (int levels : new int[] {deepest + 1, 51, 5000}) {
                Object value = nested(levels, maps);
                IllegalArgumentException argument = assertThrows(
                        IllegalArgumentException.class,
                        () -> ProtoWriter.encodeCallFunctionArgs(
                                new String[] {"value"}, new Object[] {value}, 123L));
                assertTrue(
                        argument.getMessage().startsWith("cannot encode argument 'value': ")
                                && argument.getMessage().contains("nested too deeply"),
                        argument.getMessage());
                ProtoWriter.WireFaultException result = assertThrows(
                        ProtoWriter.WireFaultException.class,
                        () -> ProtoWriter.encodeResult(value, BamlType.UNKNOWN));
                assertTrue(result.getMessage().contains("nested too deeply"), result.getMessage());
            }
        }
        assertThrows(
                ProtoWriter.WireFaultException.class,
                () -> ProtoWriter.encodeInboundValue(nested(5000, false)));
    }

    @Test
    void inbound_unsupported_argument_names_the_argument() {
        IllegalArgumentException ex = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeCallFunctionArgs(
                        new String[] {"tool"},
                        new Object[] {new java.util.Date()},
                        123L));
        assertEquals(
                "cannot encode argument 'tool': unsupported Java type java.util.Date",
                ex.getMessage());
    }

    @Test
    void inbound_unsupported_nested_element_names_top_level_argument() {
        IllegalArgumentException ex = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeCallFunctionArgs(
                        new String[] {"items"},
                        new Object[] {java.util.List.of(1L, new java.util.Date())},
                        123L));
        assertEquals(
                "cannot encode argument 'items': unsupported Java type java.util.Date",
                ex.getMessage());
    }

    public static final class Resume {
        private final String name;
        private final long age;

        public Resume(String name, long age) {
            this.name = name;
            this.age = age;
        }

        public String name() {
            return name;
        }

        public long age() {
            return age;
        }
    }

    public enum Sentiment {
        Positive,
        new$
    }

    public sealed interface IntOrString permits IntOrString.IntValue, IntOrString.StringValue {
        record IntValue(long value) implements IntOrString {}

        record StringValue(String value) implements IntOrString {}
    }

    public sealed interface Tree permits Tree.IntValue, Tree.TreeListValue, Tree.TreeMapValue {
        record IntValue(long value) implements Tree {}

        record TreeListValue(List<Tree> value) implements Tree {}

        record TreeMapValue(Map<String, Tree> value) implements Tree {}
    }

    public sealed interface ListUnion permits ListUnion.IntListValue, ListUnion.StrListValue {
        record IntListValue(List<Long> value) implements ListUnion {}

        record StrListValue(List<String> value) implements ListUnion {}
    }

    public static final class Box {
        private final Object payload;

        public Box(Object payload) {
            this.payload = payload;
        }

        public Object payload() {
            return payload;
        }
    }

    private static final String RESUME_FQN = "user.lorem.Resume";
    private static final String SENTIMENT_FQN = "user.ipsum.Sentiment";
    private static final String BOX_FQN = "user.test.Box";
    private static final String SHAPES_FQN = "user.test.Shapes";
    private static final BamlType TREE = BamlType.typeAlias("user.test.Tree");
    private static final BamlType LISTS = BamlType.typeAlias("user.test.Lists");

    record Shapes(List<?> items) {}

    @BeforeAll
    static void registerFixtures() {
        TypeRegistry.registerClass(
                RESUME_FQN, Resume.class.getName(), new String[] {"name", "age"});
        TypeRegistry.registerClass(
                BOX_FQN,
                Box.class.getName(),
                new String[] {"payload"},
                new BamlType[] {BamlType.union(BamlType.INT, BamlType.STRING)});
        TypeRegistry.registerClass(
                SHAPES_FQN,
                Shapes.class.getName(),
                new String[] {"items"},
                new BamlType[] {BamlType.list(BamlType.typeVar("T"))},
                new String[] {"T"});
        TypeRegistry.registerEnum(
                SENTIMENT_FQN,
                Sentiment.class.getName(),
                new String[] {"Positive", "new$"},
                new String[] {"Positive", "new"});
        TypeRegistry.registerUnion(
                IntOrString.class.getName(),
                new BamlType[] {BamlType.INT, BamlType.STRING},
                new String[] {
                    IntOrString.IntValue.class.getName(), IntOrString.StringValue.class.getName()
                });
        BamlType[] treeArms = {
            BamlType.INT,
            BamlType.list(BamlType.classByFqn(TREE.fqn())),
            BamlType.map(BamlType.STRING, BamlType.classByFqn(TREE.fqn()))
        };
        String[] treeRecords = {
            Tree.IntValue.class.getName(),
            Tree.TreeListValue.class.getName(),
            Tree.TreeMapValue.class.getName()
        };
        TypeRegistry.registerUnion(Tree.class.getName(), treeArms, treeRecords);
        TypeRegistry.registerUnionAlias(TREE.fqn(), Tree.class.getName(), treeArms, treeRecords);
        TypeRegistry.registerAliasBody(
                TREE.fqn(),
                BamlType.optional(BamlType.union(
                        BamlType.INT, BamlType.list(TREE), BamlType.map(BamlType.STRING, TREE))));
        TypeRegistry.registerAliasBody(
                LISTS.fqn(), BamlType.union(BamlType.list(BamlType.INT), BamlType.list(LISTS)));
        TypeRegistry.registerUnion(
                ListUnion.class.getName(),
                new BamlType[] {BamlType.list(BamlType.INT), BamlType.list(BamlType.STRING)},
                new String[] {
                    ListUnion.IntListValue.class.getName(),
                    ListUnion.StrListValue.class.getName()
                });
    }

    @Test
    void inbound_class_value_layout() {
        byte[] got = ProtoWriter.encodeInboundValue(new Resume("Alice", 30L));

        WireWriter nameVal = new WireWriter();
        nameVal.writeString(2, "Alice");
        WireWriter nameEntry = new WireWriter();
        nameEntry.writeString(1, "name");
        nameEntry.writeMessage(6, nameVal.toByteArray());

        WireWriter ageVal = new WireWriter();
        ageVal.writeInt64(3, 30L);
        WireWriter ageEntry = new WireWriter();
        ageEntry.writeString(1, "age");
        ageEntry.writeMessage(6, ageVal.toByteArray());

        WireWriter classTy = new WireWriter();
        classTy.writeString(1, RESUME_FQN);

        WireWriter classType = new WireWriter();
        classType.writeMessage(2, classTy.toByteArray());

        WireWriter classMsg = new WireWriter();
        classMsg.writeMessage(2, nameEntry.toByteArray());
        classMsg.writeMessage(2, ageEntry.toByteArray());

        WireWriter expected = new WireWriter();
        expected.writeMessage(1, classType.toByteArray());
        expected.writeMessage(8, classMsg.toByteArray());

        assertArrayEquals(expected.toByteArray(), got);
    }

    @Test
    void inbound_class_value_carries_reified_type_args() {
        Resume r = new Resume("Alice", 30L);
        TypeRegistry.bindTypeArgs(r, List.of(BamlType.INT));
        byte[] got = ProtoWriter.encodeInboundValue(r);

        WireWriter nameVal = new WireWriter();
        nameVal.writeString(2, "Alice");
        WireWriter nameEntry = new WireWriter();
        nameEntry.writeString(1, "name");
        nameEntry.writeMessage(6, nameVal.toByteArray());

        WireWriter ageVal = new WireWriter();
        ageVal.writeInt64(3, 30L);
        WireWriter ageEntry = new WireWriter();
        ageEntry.writeString(1, "age");
        ageEntry.writeMessage(6, ageVal.toByteArray());

        WireWriter classTy = new WireWriter();
        classTy.writeString(1, RESUME_FQN);
        classTy.writeMessage(2, BamlType.INT.toWireTy());

        WireWriter classType = new WireWriter();
        classType.writeMessage(2, classTy.toByteArray());

        WireWriter classMsg = new WireWriter();
        classMsg.writeMessage(2, nameEntry.toByteArray());
        classMsg.writeMessage(2, ageEntry.toByteArray());

        WireWriter expected = new WireWriter();
        expected.writeMessage(1, classType.toByteArray());
        expected.writeMessage(8, classMsg.toByteArray());

        assertArrayEquals(expected.toByteArray(), got);
    }

    @Test
    void inbound_enum_value_layout_escaped_variant() {
        byte[] got = ProtoWriter.encodeInboundValue(Sentiment.new$);

        WireWriter enumMsg = new WireWriter();
        enumMsg.writeString(1, SENTIMENT_FQN);
        enumMsg.writeString(2, "new");

        WireWriter expected = new WireWriter();
        expected.writeMessage(9, enumMsg.toByteArray());

        assertArrayEquals(expected.toByteArray(), got);
    }

    @Test
    void inbound_unregistered_enum_throws() {
        assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeInboundValue(UnregisteredEnum.A));
    }

    private enum UnregisteredEnum {
        A
    }

    @Test
    void decode_class_value_constructs_registered_class() {
        WireWriter nameVal = new WireWriter();
        nameVal.writeString(OV_STRING, "Alice");
        WireWriter nameEntry = new WireWriter();
        nameEntry.writeString(1, "name");
        nameEntry.writeMessage(2, nameVal.toByteArray());

        WireWriter ageVal = new WireWriter();
        ageVal.writeInt64(OV_INT, 30L);
        WireWriter ageEntry = new WireWriter();
        ageEntry.writeString(1, "age");
        ageEntry.writeMessage(2, ageVal.toByteArray());

        WireWriter cls = new WireWriter();
        cls.writeString(1, RESUME_FQN);
        cls.writeMessage(2, nameEntry.toByteArray());
        cls.writeMessage(2, ageEntry.toByteArray());

        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_CLASS, cls.toByteArray());

        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ov.toByteArray()));
        Resume r = assertInstanceOf(Resume.class, decoded);
        assertEquals("Alice", r.name());
        assertEquals(30L, r.age());
    }

    @Test
    void decode_class_value_unknown_fqn_falls_back_to_map() {
        WireWriter fieldVal = new WireWriter();
        fieldVal.writeString(OV_STRING, "boom");
        WireWriter fieldEntry = new WireWriter();
        fieldEntry.writeString(1, "message");
        fieldEntry.writeMessage(2, fieldVal.toByteArray());

        WireWriter cls = new WireWriter();
        cls.writeString(1, "unknown.Nope");
        cls.writeMessage(2, fieldEntry.toByteArray());

        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_CLASS, cls.toByteArray());

        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ov.toByteArray()));
        Map<String, Object> expected = new LinkedHashMap<>();
        expected.put("message", "boom");
        assertEquals(expected, decoded);
    }

    @Test
    void decode_enum_value_maps_wire_variant_to_constant() {
        assertEquals(Sentiment.Positive, decodeEnum(SENTIMENT_FQN, "Positive"));
        assertEquals(Sentiment.new$, decodeEnum(SENTIMENT_FQN, "new"));
    }

    @Test
    void decode_enum_value_unknown_fqn_falls_back_to_string() {
        assertEquals("Whatever", decodeEnum("unknown.Mood", "Whatever"));
    }

    private static Object decodeEnum(String fqn, String wireVariant) {
        WireWriter en = new WireWriter();
        en.writeString(1, fqn);
        en.writeString(2, wireVariant);
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_ENUM, en.toByteArray());
        return ProtoReader.decodeOutboundResult(okEnvelope(ov.toByteArray()));
    }

    private static final int PRIM_STRING = 1;
    private static final int PRIM_INT = 2;
    private static final int PRIM_BOOL = 4;

    private static byte[] tyPrimitive(int kind) {
        WireWriter prim = new WireWriter();
        prim.writeInt64(1, kind);
        WireWriter ty = new WireWriter();
        ty.writeMessage(1, prim.toByteArray());
        return ty.toByteArray();
    }

    private static byte[] tyStringLiteral(String s) {
        WireWriter lit = new WireWriter();
        lit.writeString(1, s);
        WireWriter ty = new WireWriter();
        ty.writeMessage(8, lit.toByteArray());
        return ty.toByteArray();
    }

    private static byte[] tyUnion(byte[]... options) {
        WireWriter u = new WireWriter();
        for (byte[] o : options) {
            u.writeMessage(1, o);
        }
        WireWriter ty = new WireWriter();
        ty.writeMessage(7, u.toByteArray());
        return ty.toByteArray();
    }

    private static byte[] ovUnion(byte[] selfType, byte[] innerValue) {
        WireWriter uv = new WireWriter();
        uv.writeMessage(4, selfType);
        if (innerValue != null) {
            uv.writeMessage(6, innerValue);
        }
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_UNION, uv.toByteArray());
        return ov.toByteArray();
    }

    private static byte[] ovUnionSelected(byte[] selfType, int selectedIndex, byte[] innerValue) {
        WireWriter uv = new WireWriter();
        uv.writeMessage(4, selfType);
        uv.writeMessage(6, innerValue);
        uv.writeInt64(8, selectedIndex);
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_UNION, uv.toByteArray());
        return ov.toByteArray();
    }

    private static byte[] ovString(String s) {
        WireWriter w = new WireWriter();
        w.writeString(OV_STRING, s);
        return w.toByteArray();
    }

    private static byte[] ovLiteralString(String s) {
        WireWriter lit = new WireWriter();
        lit.writeString(1, s);
        WireWriter w = new WireWriter();
        w.writeMessage(OV_LITERAL, lit.toByteArray());
        return w.toByteArray();
    }

    private static byte[] ovNull() {
        WireWriter w = new WireWriter();
        w.writeMessage(OV_NULL, new WireWriter().toByteArray());
        return w.toByteArray();
    }

    @Test
    void decode_union_selecting_uint8array_lands_on_its_arm() {
        byte[] selfType = tyUnion(BamlType.BYTES.toWireTy(), tyPrimitive(PRIM_STRING));
        WireWriter bytes = new WireWriter();
        bytes.writeBytes(OV_UINT8ARRAY, new byte[] {1, 2});
        Object decoded = ProtoReader.decodeOutboundResult(
                okEnvelope(ovUnionSelected(selfType, 0, bytes.toByteArray())),
                BamlType.union(BamlType.BYTES, BamlType.STRING));
        Union2.Arm0<?, ?> arm = assertInstanceOf(Union2.Arm0.class, decoded);
        assertArrayEquals(new byte[] {1, 2}, (byte[]) arm.value());
        Object text = ProtoReader.decodeOutboundResult(
                okEnvelope(ovUnionSelected(selfType, 1, ovString("hi"))),
                BamlType.union(BamlType.BYTES, BamlType.STRING));
        assertEquals("hi", assertInstanceOf(Union2.Arm1.class, text).value());
    }

    @Test
    void decode_union_int_arm_constructs_record() {
        byte[] selfType = tyUnion(tyPrimitive(PRIM_INT), tyPrimitive(PRIM_STRING));
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, ovInt(1))));
        IntOrString.IntValue v = assertInstanceOf(IntOrString.IntValue.class, decoded);
        assertEquals(1L, v.value());
    }

    @Test
    void decode_union_string_arm_constructs_record() {
        byte[] selfType = tyUnion(tyPrimitive(PRIM_INT), tyPrimitive(PRIM_STRING));
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, ovString("hi"))));
        IntOrString.StringValue v = assertInstanceOf(IntOrString.StringValue.class, decoded);
        assertEquals("hi", v.value());
    }

    @Test
    void decode_union_unknown_signature_falls_back_to_bare_inner() {
        byte[] selfType = tyUnion(tyPrimitive(PRIM_INT), tyPrimitive(PRIM_BOOL));
        assertEquals(7L, ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, ovInt(7)))));
    }

    @Test
    void decode_union_literal_arms_fall_back_to_bare_inner() {
        byte[] selfType = tyUnion(tyStringLiteral("draft"), tyStringLiteral("sent"));
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, ovLiteralString("draft"))));
        assertEquals("draft", decoded);
    }

    @Test
    void encode_union_record_unwraps_to_bare_inner() {
        byte[] wrapped = ProtoWriter.encodeInboundValue(new IntOrString.IntValue(5L));
        byte[] bare = ProtoWriter.encodeInboundValue(5L);
        assertArrayEquals(bare, wrapped);
    }

    @Test
    void encode_generic_union_second_empty_list_arm_has_exact_node_type() {
        BamlType unionType = BamlType.union(
                BamlType.list(BamlType.STRING), BamlType.list(BamlType.INT));
        byte[] got = ProtoWriter.encodeInboundValue(new BamlTypedValue(
                new Union2.Arm1<List<String>, List<Long>>(List.of()), unionType));

        WireWriter expected = new WireWriter();
        expected.writeMessage(1, BamlType.list(BamlType.INT).toWireTy());
        expected.writeMessage(6, new byte[0]);
        assertArrayEquals(expected.toByteArray(), got);
    }

    private static byte[] valueTypeOf(byte[] inbound) {
        baml_bridge.internal.WireReader r = new baml_bridge.internal.WireReader(inbound);
        while (r.hasRemaining()) {
            int tag = r.readTag();
            if (baml_bridge.internal.WireReader.fieldOf(tag) == 1) {
                return r.readBytes();
            }
            r.skipField(baml_bridge.internal.WireReader.wireOf(tag));
        }
        return null;
    }

    @Test
    void encode_container_of_leaves_states_their_type() {
        assertArrayEquals(
                BamlType.list(BamlType.BYTES).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(new byte[] {1}, new byte[] {2}))));
        assertArrayEquals(
                BamlType.map(BamlType.STRING, BamlType.BYTES).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(Map.of("k", new byte[] {1}))));
        long key = HostCalls.registerCallable(
                new BamlTypedCallable((java.util.function.Supplier<Long>) () -> 1L,
                        BamlType.function(List.of(), BamlType.INT, BamlType.UNKNOWN)));
        BamlHandle opaque = new BamlHandle(key, BamlHandle.HOST_VALUE_OPAQUE);
        assertArrayEquals(
                BamlType.list(BamlType.UNKNOWN).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(opaque))));
        assertArrayEquals(
                BamlType.list(BamlType.list(BamlType.UNKNOWN)).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(List.of(opaque)))));
        IllegalArgumentException open = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        List.of(opaque), BamlType.list(BamlType.typeVar("T")))));
        assertTrue(open.getMessage().contains("could not infer a type for `T`"), open.getMessage());
        HostCalls.release(key, Long.MAX_VALUE);
        assertArrayEquals(
                BamlType.list(BamlType.TYPE).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(BamlType.INT))));
        WireWriter simple = new WireWriter();
        simple.writeString(1, "hi");
        WireWriter prompt = new WireWriter();
        prompt.writeMessage(1, simple.toByteArray());
        assertArrayEquals(
                BamlType.list(BamlType.PROMPT_AST).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(BamlPrompt.fromWire(prompt.toByteArray())))));
    }

    @Test
    void encode_container_under_open_slot_states_its_natural_type() {
        assertArrayEquals(
                BamlType.list(BamlType.INT).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(1L, 2L))));
        assertArrayEquals(
                BamlType.list(BamlType.UNKNOWN).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of())));
        assertArrayEquals(
                BamlType.list(BamlType.UNKNOWN).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(), BamlType.UNKNOWN))));
        IllegalArgumentException openList = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        List.of(), BamlType.list(BamlType.typeVar("T")))));
        assertTrue(openList.getMessage().contains("could not infer a type for `T`"), openList.getMessage());
        IllegalArgumentException openMap = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        Map.of(), BamlType.map(BamlType.STRING, BamlType.typeVar("T")))));
        assertTrue(openMap.getMessage().contains("could not infer a type for `T`"), openMap.getMessage());
        assertArrayEquals(
                BamlType.list(BamlType.union(BamlType.INT, BamlType.STRING)).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(1L, "a", 2L))));
        assertArrayEquals(
                BamlType.list(BamlType.optional(BamlType.STRING)).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(java.util.Arrays.asList("a", null))));
        assertArrayEquals(
                BamlType.map(BamlType.STRING, BamlType.INT).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(Map.of("a", 1L))));
        assertArrayEquals(
                BamlType.list(BamlType.list(BamlType.FLOAT)).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(List.of(1.5)))));

        assertArrayEquals(
                BamlType.list(BamlType.INT).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        List.of(1L), BamlType.list(BamlType.typeVar("T"))))));
        assertArrayEquals(
                BamlType.list(BamlType.INT).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        List.of(1L), BamlType.UNKNOWN))));
    }

    @Test
    void encode_container_under_exact_slot_states_the_slot() {
        BamlType ints = BamlType.list(BamlType.INT);
        assertArrayEquals(
                ints.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(1L), ints))));
        assertArrayEquals(
                ints.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(), ints))));
        BamlType intsOrStrings = BamlType.list(BamlType.union(BamlType.INT, BamlType.STRING));
        assertArrayEquals(
                intsOrStrings.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        List.of(1L), intsOrStrings))));
        BamlType stringToInt = BamlType.map(BamlType.STRING, BamlType.INT);
        assertArrayEquals(
                stringToInt.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        Map.of("a", 1L), stringToInt))));
    }

    private static byte[] fieldOf(byte[] message, int field) {
        baml_bridge.internal.WireReader r = new baml_bridge.internal.WireReader(message);
        while (r.hasRemaining()) {
            int tag = r.readTag();
            if (baml_bridge.internal.WireReader.fieldOf(tag) == field) {
                return r.readBytes();
            }
            r.skipField(baml_bridge.internal.WireReader.wireOf(tag));
        }
        throw new AssertionError("no field " + field);
    }

    private static byte[] firstListItemOf(byte[] inbound) {
        return fieldOf(fieldOf(inbound, 6), 1);
    }

    private static byte[] firstMapValueOf(byte[] inbound) {
        return fieldOf(fieldOf(fieldOf(inbound, 7), 1), 6);
    }

    @Test
    void encode_empty_container_under_recursive_alias_states_the_alias_member() {
        BamlType treeList = BamlType.list(TREE);
        BamlType treeMap = BamlType.map(BamlType.STRING, TREE);
        Tree emptyList = new Tree.TreeListValue(List.of());

        assertArrayEquals(
                treeList.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(emptyList, TREE))));
        assertArrayEquals(
                treeMap.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(
                        new BamlTypedValue(new Tree.TreeMapValue(Map.of()), TREE))));
        assertArrayEquals(
                treeList.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(), TREE))));

        byte[] nested = ProtoWriter.encodeInboundValue(
                new BamlTypedValue(new Tree.TreeListValue(List.of(emptyList)), TREE));
        assertArrayEquals(treeList.toWireTy(), valueTypeOf(nested));
        assertArrayEquals(treeList.toWireTy(), valueTypeOf(firstListItemOf(nested)));

        byte[] inMap = ProtoWriter.encodeInboundValue(new BamlTypedValue(
                new Tree.TreeMapValue(Map.of("a", emptyList)), TREE));
        assertArrayEquals(treeMap.toWireTy(), valueTypeOf(inMap));
        assertArrayEquals(treeList.toWireTy(), valueTypeOf(firstMapValueOf(inMap)));

        byte[] inExact = ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(emptyList), treeList));
        assertArrayEquals(treeList.toWireTy(), valueTypeOf(inExact));
        assertArrayEquals(treeList.toWireTy(), valueTypeOf(firstListItemOf(inExact)));

        assertArrayEquals(
                treeList.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(
                        new BamlTypedValue(List.of(), BamlType.union(TREE, BamlType.STRING)))));
        assertArrayEquals(
                treeMap.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(
                        new BamlTypedValue(Map.of(), BamlType.optional(TREE)))));
    }

    @Test
    void encode_container_under_recursive_alias_states_the_alias_member() {
        BamlType treeList = BamlType.list(TREE);
        byte[] got = ProtoWriter.encodeInboundValue(new BamlTypedValue(
                new Tree.TreeListValue(List.of(new Tree.IntValue(1L), new Tree.TreeListValue(List.of()))),
                TREE));
        assertArrayEquals(treeList.toWireTy(), valueTypeOf(got));
        assertArrayEquals(ProtoWriter.encodeInboundValue(1L), firstListItemOf(got));
        assertArrayEquals(
                treeList.toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(1L), TREE))));
        assertArrayEquals(
                BamlType.map(BamlType.STRING, TREE).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(
                        new Tree.TreeMapValue(Map.of("a", new Tree.IntValue(1L))), TREE))));
    }

    @Test
    void encode_container_under_union_without_a_single_shaped_member() {
        IllegalArgumentException ambiguous = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(), LISTS)));
        assertTrue(ambiguous.getMessage().contains("ambiguous"), ambiguous.getMessage());
        assertArrayEquals(
                BamlType.list(BamlType.INT).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(1L), LISTS))));

        BamlType intsOrT = BamlType.union(BamlType.list(BamlType.INT), BamlType.typeVar("T"));
        assertArrayEquals(
                BamlType.list(BamlType.STRING).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of("a"), intsOrT))));
        assertArrayEquals(
                BamlType.list(BamlType.INT).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(new BamlTypedValue(List.of(), intsOrT))));

        assertArrayEquals(
                BamlType.list(BamlType.UNKNOWN).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(
                        new BamlTypedValue(List.of(), BamlType.union(BamlType.INT, BamlType.STRING)))));
    }

    @Test
    void encode_container_under_unregistered_alias_is_a_bridge_fault() {
        IllegalStateException ex = assertThrows(
                IllegalStateException.class,
                () -> ProtoWriter.encodeInboundValue(
                        new BamlTypedValue(List.of(), BamlType.typeAlias("user.test.Unregistered"))));
        assertTrue(ex.getMessage().contains("user.test.Unregistered"), ex.getMessage());
    }

    @Test
    void encode_scalar_under_union_arm_states_nothing() {
        BamlType unionType = BamlType.union(BamlType.INT, BamlType.STRING);
        byte[] got = ProtoWriter.encodeInboundValue(
                new BamlTypedValue(new Union2.Arm0<Long, String>(5L), unionType));
        assertArrayEquals(ProtoWriter.encodeInboundValue(5L), got);
    }

    @Test
    void encode_callable_without_a_function_type_is_refused() {
        java.util.function.Function<Long, Long> cb = x -> x + 1;
        IllegalArgumentException ex = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeCallFunctionArgs(
                        new String[] {"callback"}, new Object[] {cb}, 7L));
        assertEquals(
                "cannot encode argument 'callback': a callable has no type of its own; "
                        + "declare the slot as a function type",
                ex.getMessage());
    }

    private static byte[] firstFieldValueTypeOf(byte[] inbound) {
        baml_bridge.internal.WireReader r = new baml_bridge.internal.WireReader(inbound);
        while (r.hasRemaining()) {
            int tag = r.readTag();
            if (baml_bridge.internal.WireReader.fieldOf(tag) != 8) {
                r.skipField(baml_bridge.internal.WireReader.wireOf(tag));
                continue;
            }
            baml_bridge.internal.WireReader cls = r.readMessage();
            while (cls.hasRemaining()) {
                int fieldTag = cls.readTag();
                if (baml_bridge.internal.WireReader.fieldOf(fieldTag) != 2) {
                    cls.skipField(baml_bridge.internal.WireReader.wireOf(fieldTag));
                    continue;
                }
                baml_bridge.internal.WireReader entry = cls.readMessage();
                while (entry.hasRemaining()) {
                    int entryTag = entry.readTag();
                    if (baml_bridge.internal.WireReader.fieldOf(entryTag) == 6) {
                        return valueTypeOf(entry.readBytes());
                    }
                    entry.skipField(baml_bridge.internal.WireReader.wireOf(entryTag));
                }
            }
        }
        return null;
    }

    @Test
    void encode_generic_class_fields_are_typed_by_the_bound_arguments() {
        Shapes bound = new Shapes(List.of());
        TypeRegistry.bindTypeArgs(bound, List.of(BamlType.INT));
        assertArrayEquals(
                BamlType.list(BamlType.INT).toWireTy(),
                firstFieldValueTypeOf(ProtoWriter.encodeInboundValue(bound)));

        Shapes unbound = new Shapes(List.of());
        IllegalArgumentException open = assertThrows(
                IllegalArgumentException.class, () -> ProtoWriter.encodeInboundValue(unbound));
        assertTrue(open.getMessage().contains("do not determine its type argument `T`"), open.getMessage());
    }

    @Test
    void encode_natural_type_names_registered_classes() {
        assertArrayEquals(
                BamlType.list(BamlType.classByFqn(RESUME_FQN)).toWireTy(),
                valueTypeOf(ProtoWriter.encodeInboundValue(List.of(new Resume("Alice", 30L)))));
    }

    @Test
    void decode_union_null_inner_is_null() {
        byte[] selfType = tyUnion(tyPrimitive(PRIM_INT), tyPrimitive(PRIM_STRING));
        assertNull(ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, ovNull()))));
    }

    private static byte[] ovBool(boolean b) {
        WireWriter w = new WireWriter();
        w.writeBool(OV_BOOL, b);
        return w.toByteArray();
    }

    private static byte[] ovResume(String name, long age) {
        WireWriter nameVal = new WireWriter();
        nameVal.writeString(OV_STRING, name);
        WireWriter nameEntry = new WireWriter();
        nameEntry.writeString(1, "name");
        nameEntry.writeMessage(2, nameVal.toByteArray());

        WireWriter ageVal = new WireWriter();
        ageVal.writeInt64(OV_INT, age);
        WireWriter ageEntry = new WireWriter();
        ageEntry.writeString(1, "age");
        ageEntry.writeMessage(2, ageVal.toByteArray());

        WireWriter cls = new WireWriter();
        cls.writeString(1, RESUME_FQN);
        cls.writeMessage(2, nameEntry.toByteArray());
        cls.writeMessage(2, ageEntry.toByteArray());

        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_CLASS, cls.toByteArray());
        return ov.toByteArray();
    }

    @Test
    void decode_desc_union_bare_int_arm0() {
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovInt(1)), BamlType.union(BamlType.INT, BamlType.STRING));
        Union2.Arm0<?, ?> arm = assertInstanceOf(Union2.Arm0.class, decoded);
        assertEquals(1L, arm.value());
    }

    @Test
    void decode_desc_union_bare_string_arm1() {
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovString("hi")), BamlType.union(BamlType.INT, BamlType.STRING));
        Union2.Arm1<?, ?> arm = assertInstanceOf(Union2.Arm1.class, decoded);
        assertEquals("hi", arm.value());
    }

    @Test
    void decode_desc_union_variant_wrapped_int_arm0() {
        byte[] selfType = tyUnion(tyPrimitive(PRIM_INT), tyPrimitive(PRIM_STRING));
        Object decoded = ProtoReader.decodeOutboundResult(
                okEnvelope(ovUnion(selfType, ovInt(7))), BamlType.union(BamlType.INT, BamlType.STRING));
        Union2.Arm0<?, ?> arm = assertInstanceOf(Union2.Arm0.class, decoded);
        assertEquals(7L, arm.value());
    }

    @Test
    void decode_desc_union_variant_wrapped_string_arm1() {
        byte[] selfType = tyUnion(tyPrimitive(PRIM_INT), tyPrimitive(PRIM_STRING));
        Object decoded = ProtoReader.decodeOutboundResult(
                okEnvelope(ovUnion(selfType, ovString("yo"))), BamlType.union(BamlType.INT, BamlType.STRING));
        Union2.Arm1<?, ?> arm = assertInstanceOf(Union2.Arm1.class, decoded);
        assertEquals("yo", arm.value());
    }

    @Test
    void decode_desc_optional_collapses_to_base() {
        assertEquals(42L, ProtoReader.decodeOutboundResult(okEnvelope(ovInt(42)), BamlType.INT));
    }

    @Test
    void decode_desc_optional_null_is_null() {
        assertNull(ProtoReader.decodeOutboundResult(okEnvelope(ovNull()), BamlType.INT));
    }

    @Test
    void decode_desc_union_class_arm_via_fqn() {
        Object decoded = ProtoReader.decodeOutboundResult(
                okEnvelope(ovResume("Alice", 30L)), BamlType.union(BamlType.classByFqn(RESUME_FQN), BamlType.STRING));
        Union2.Arm0<?, ?> arm = assertInstanceOf(Union2.Arm0.class, decoded);
        Resume r = assertInstanceOf(Resume.class, arm.value());
        assertEquals("Alice", r.name());
        assertEquals(30L, r.age());
    }

    @Test
    void decode_desc_union_no_arm_match_throws() {
        assertThrows(
                BamlError.class,
                () -> ProtoReader.decodeOutboundResult(okEnvelope(ovBool(true)), BamlType.union(BamlType.INT, BamlType.STRING)));
    }

    @Test
    void decode_desc_fqn_constructs_registered_class() {
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovResume("Bob", 40L)), BamlType.classByFqn(RESUME_FQN));
        Resume r = assertInstanceOf(Resume.class, decoded);
        assertEquals("Bob", r.name());
        assertEquals(40L, r.age());
    }

    @Test
    void decode_desc_class_field_uses_field_descs() {
        WireWriter payloadVal = new WireWriter();
        payloadVal.writeString(OV_STRING, "wrapped");
        WireWriter payloadEntry = new WireWriter();
        payloadEntry.writeString(1, "payload");
        payloadEntry.writeMessage(2, payloadVal.toByteArray());

        WireWriter cls = new WireWriter();
        cls.writeString(1, BOX_FQN);
        cls.writeMessage(2, payloadEntry.toByteArray());

        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_CLASS, cls.toByteArray());

        Object decoded = ProtoReader.decodeOutboundResult(
                okEnvelope(ov.toByteArray()), BamlType.classByFqn(BOX_FQN));
        Box box = assertInstanceOf(Box.class, decoded);
        Union2.Arm1<?, ?> arm = assertInstanceOf(Union2.Arm1.class, box.payload());
        assertEquals("wrapped", arm.value());
    }

    @Test
    void decode_null_desc_keeps_wire_driven_registered_record() {
        byte[] selfType = tyUnion(tyPrimitive(PRIM_INT), tyPrimitive(PRIM_STRING));
        byte[] envelope = okEnvelope(ovUnion(selfType, ovInt(3)));
        Object oneArg = ProtoReader.decodeOutboundResult(envelope);
        IntOrString.IntValue a = assertInstanceOf(IntOrString.IntValue.class, oneArg);
        assertEquals(3L, a.value());
        Object nullDesc = ProtoReader.decodeOutboundResult(envelope, null);
        IntOrString.IntValue b = assertInstanceOf(IntOrString.IntValue.class, nullDesc);
        assertEquals(3L, b.value());
    }

    @Test
    void decode_wildcard_desc_falls_back_to_wire_driven() {
        byte[] envelope = okEnvelope(ovInt(9));
        assertEquals(9L, ProtoReader.decodeOutboundResult(envelope, BamlType.typeVar("T")));
        assertEquals(9L, ProtoReader.decodeOutboundResult(envelope, BamlType.UNKNOWN));
    }

    @Test
    void decode_desc_union_literal_with_structural_char_matches_raw() {
        Object decoded = ProtoReader.decodeOutboundResult(
                okEnvelope(ovLiteralString("a;b")),
                BamlType.union(BamlType.literalString("a;b"), BamlType.INT));
        Union2.Arm0<?, ?> arm = assertInstanceOf(Union2.Arm0.class, decoded);
        assertEquals("a;b", arm.value());
    }

    @Test
    void register_union_conflicting_sealed_interface_throws() {
        TypeRegistry.registerUnion(
                "baml_sdk.x.UnionA",
                new BamlType[] {BamlType.INT},
                new String[] {"baml_sdk.x.UnionA$IntValue"});
        TypeRegistry.registerUnion(
                "baml_sdk.x.UnionA",
                new BamlType[] {BamlType.INT},
                new String[] {"baml_sdk.x.UnionA$IntValue"});
        IllegalStateException ex = assertThrows(
                IllegalStateException.class,
                () -> TypeRegistry.registerUnion(
                        "baml_sdk.x.UnionB",
                        new BamlType[] {BamlType.INT},
                        new String[] {"baml_sdk.x.UnionB$IntValue"}));
        assertTrue(ex.getMessage().contains("conflicting union registration"), ex.getMessage());
    }

    private static byte[] ovListTyped(byte[] itemTy, byte[]... items) {
        WireWriter list = new WireWriter();
        list.writeMessage(1, itemTy);
        for (byte[] it : items) {
            list.writeMessage(2, it);
        }
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_LIST, list.toByteArray());
        return ov.toByteArray();
    }

    private static byte[] ovListUntyped(byte[]... items) {
        WireWriter list = new WireWriter();
        for (byte[] it : items) {
            list.writeMessage(2, it);
        }
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_LIST, list.toByteArray());
        return ov.toByteArray();
    }

    private static byte[] tyMap(byte[] keyTy, byte[] valueTy) {
        WireWriter map = new WireWriter();
        map.writeMessage(1, keyTy);
        map.writeMessage(2, valueTy);
        WireWriter ty = new WireWriter();
        ty.writeMessage(5, map.toByteArray());
        return ty.toByteArray();
    }

    private static byte[] ovMapTyped(byte[] keyTy, byte[] valueTy) {
        WireWriter map = new WireWriter();
        map.writeMessage(1, keyTy);
        map.writeMessage(2, valueTy);
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_MAP, map.toByteArray());
        return ov.toByteArray();
    }

    @Test
    void decode_desc_union_empty_typed_int_list_picks_int_arm() {
        byte[] env = okEnvelope(ovListTyped(tyPrimitive(PRIM_INT)));
        Object decoded =
                ProtoReader.decodeOutboundResult(env, BamlType.union(BamlType.list(BamlType.STRING), BamlType.list(BamlType.INT)));
        Union2.Arm1<?, ?> arm = assertInstanceOf(Union2.Arm1.class, decoded);
        assertEquals(List.of(), arm.value());
    }

    @Test
    void decode_desc_union_empty_typed_string_list_picks_string_arm_regardless_of_order() {
        byte[] env = okEnvelope(ovListTyped(tyPrimitive(PRIM_STRING)));
        Object decoded =
                ProtoReader.decodeOutboundResult(env, BamlType.union(BamlType.list(BamlType.INT), BamlType.list(BamlType.STRING)));
        Union2.Arm1<?, ?> arm = assertInstanceOf(Union2.Arm1.class, decoded);
        assertEquals(List.of(), arm.value());
    }

    @Test
    void decode_desc_union_untyped_list_falls_back_to_first_list_arm() {
        byte[] env = okEnvelope(ovListUntyped(ovInt(1)));
        Object decoded =
                ProtoReader.decodeOutboundResult(env, BamlType.union(BamlType.list(BamlType.STRING), BamlType.list(BamlType.INT)));
        Union2.Arm0<?, ?> arm = assertInstanceOf(Union2.Arm0.class, decoded);
        assertEquals(List.of(1L), arm.value());
    }

    @Test
    void decode_desc_union_empty_typed_map_picks_matching_value_type_arm() {
        byte[] env = okEnvelope(ovMapTyped(tyPrimitive(PRIM_STRING), tyPrimitive(PRIM_INT)));
        Object decoded = ProtoReader.decodeOutboundResult(
                env, BamlType.union(BamlType.map(BamlType.STRING, BamlType.STRING), BamlType.map(BamlType.STRING, BamlType.INT)));
        Union2.Arm1<?, ?> arm = assertInstanceOf(Union2.Arm1.class, decoded);
        assertEquals(Map.of(), arm.value());
    }

    @Test
    void decode_union_empty_typed_string_list_arm_constructs_registered_record() {
        byte[] selfType =
                tyUnion(tyList(tyPrimitive(PRIM_INT)), tyList(tyPrimitive(PRIM_STRING)));
        byte[] inner = ovListTyped(tyPrimitive(PRIM_STRING));
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, inner)));
        ListUnion.StrListValue v = assertInstanceOf(ListUnion.StrListValue.class, decoded);
        assertEquals(List.of(), v.value());
    }

    @Test
    void decode_union_typed_int_list_arm_constructs_registered_record() {
        byte[] selfType =
                tyUnion(tyList(tyPrimitive(PRIM_INT)), tyList(tyPrimitive(PRIM_STRING)));
        byte[] inner = ovListTyped(tyPrimitive(PRIM_INT), ovInt(1), ovInt(2));
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, inner)));
        ListUnion.IntListValue v = assertInstanceOf(ListUnion.IntListValue.class, decoded);
        assertEquals(List.of(1L, 2L), v.value());
    }

    @Test
    void decode_union_untyped_list_arm_falls_back_to_first_registered_record() {
        byte[] selfType =
                tyUnion(tyList(tyPrimitive(PRIM_INT)), tyList(tyPrimitive(PRIM_STRING)));
        byte[] inner = ovListUntyped(ovString("x"));
        Object decoded =
                ProtoReader.decodeOutboundResult(okEnvelope(ovUnion(selfType, inner)));
        assertInstanceOf(ListUnion.IntListValue.class, decoded);
    }

    @Test
    void decode_union_selected_index_preserves_second_empty_list_arm() {
        byte[] selfType =
                tyUnion(tyList(tyPrimitive(PRIM_INT)), tyList(tyPrimitive(PRIM_STRING)));
        Object decoded = ProtoReader.decodeOutboundResult(
                okEnvelope(ovUnionSelected(selfType, 1, ovListUntyped())));
        ListUnion.StrListValue value =
                assertInstanceOf(ListUnion.StrListValue.class, decoded);
        assertEquals(List.of(), value.value());
    }

    private static final int OV_HANDLE = 16;
    private static final int ADT_MEDIA_IMAGE = 6;
    private static final int ADT_MEDIA_PDF = 9;
    private static final int ADT_TAGGED_HEAP_HANDLE = 14;
    private static final int FUNCTION_REF = 5;

    private static byte[] handleMsg(long key, int handleType) {
        return handleMsg(key, handleType, null);
    }

    private static byte[] handleMsg(long key, int handleType, byte[] ty) {
        WireWriter h = new WireWriter();
        h.writeInt64(1, key);
        h.writeInt64(2, handleType);
        if (ty != null) {
            h.writeMessage(3, ty);
        }
        return h.toByteArray();
    }

    private static byte[] ovHandle(long key, int handleType) {
        return ovHandle(key, handleType, null);
    }

    private static byte[] ovHandle(long key, int handleType, byte[] ty) {
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_HANDLE, handleMsg(key, handleType, ty));
        return ov.toByteArray();
    }

    private static final int OV_MEDIA = 17;
    private static final int OV_PROMPT_AST = 18;
    private static final int OV_TY = 21;

    private static byte[] ovMedia(int kind) {
        WireWriter media = new WireWriter();
        media.writeInt64(1, kind);
        media.writeString(3, "https://example.com/asset");
        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_MEDIA, media.toByteArray());
        return ov.toByteArray();
    }

    private static byte[] ovEmpty(int field) {
        WireWriter ov = new WireWriter();
        ov.writeMessage(field, new byte[0]);
        return ov.toByteArray();
    }

    private static byte[] tyIntToInt() {
        return BamlType.function(
                        List.of(new BamlType.Param("x", BamlType.INT, false)),
                        BamlType.INT,
                        BamlType.NEVER)
                .toWireTy();
    }

    @Test
    void union_arm_matching_knows_runtime_owned_values() {
        BamlType image = BamlType.media(1);
        BamlType video = BamlType.media(3);
        BamlType pdf = BamlType.media(4);
        BamlType anyMedia = BamlType.media(5);
        assertTrue(ProtoReader.armMatchesValue(pdf, ovMedia(3)));
        assertTrue(ProtoReader.armMatchesValue(anyMedia, ovMedia(3)));
        assertFalse(ProtoReader.armMatchesValue(video, ovMedia(3)));
        assertFalse(ProtoReader.armMatchesValue(BamlType.STRING, ovMedia(3)));
        assertTrue(ProtoReader.armMatchesValue(pdf, ovHandle(1, ADT_MEDIA_PDF)));
        assertFalse(ProtoReader.armMatchesValue(image, ovHandle(1, ADT_MEDIA_PDF)));
        assertTrue(ProtoReader.armMatchesValue(anyMedia, ovHandle(1, ADT_MEDIA_PDF)));
        assertFalse(ProtoReader.armMatchesValue(anyMedia, ovMedia(5)));
        assertFalse(ProtoReader.armMatchesValue(anyMedia, ovHandle(1, 10)));

        BamlType callable = BamlType.function(
                List.of(new BamlType.Param(null, BamlType.INT, false)), BamlType.INT, BamlType.NEVER);
        assertTrue(ProtoReader.armMatchesValue(callable, ovHandle(1, FUNCTION_REF, tyIntToInt())));
        assertFalse(ProtoReader.armMatchesValue(callable, ovString("f")));
        assertFalse(ProtoReader.armMatchesValue(callable, ovHandle(1, ADT_MEDIA_PDF)));

        byte[] stream = ovHandle(1, ADT_TAGGED_HEAP_HANDLE, tyClass("ai.stream.Stream"));
        assertTrue(ProtoReader.armMatchesValue(BamlType.classByFqn("ai.stream.Stream"), stream));
        assertFalse(ProtoReader.armMatchesValue(BamlType.classByFqn("user.Other"), stream));

        assertTrue(ProtoReader.armMatchesValue(BamlType.classByFqn("ai.Prompt"), ovEmpty(OV_PROMPT_AST)));
        assertFalse(ProtoReader.armMatchesValue(BamlType.classByFqn("reflect.Type"), ovEmpty(OV_PROMPT_AST)));
        assertTrue(ProtoReader.armMatchesValue(BamlType.classByFqn("reflect.Type"), ovEmpty(OV_TY)));

        WireWriter bytes = new WireWriter();
        bytes.writeBytes(OV_UINT8ARRAY, new byte[] {1, 2});
        assertTrue(ProtoReader.armMatchesValue(BamlType.BYTES, bytes.toByteArray()));
    }

    @Test
    void union_value_no_option_matches_throws() {
        BamlType declared = BamlType.union(BamlType.INT, BamlType.STRING);
        byte[] envelope = okEnvelope(ovHandle(1, FUNCTION_REF, tyIntToInt()));
        assertThrows(BamlError.class, () -> ProtoReader.decodeOutboundResult(envelope, declared));
    }

    @Test
    void decode_stream_handle_retains_carried_class_fqn() {
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ovHandle(
                101L,
                ADT_TAGGED_HEAP_HANDLE,
                tyClass("ai.stream.Stream", tyPrimitive(PRIM_STRING), tyPrimitive(PRIM_STRING)))));
        BamlStream<?> stream = assertInstanceOf(BamlStream.class, decoded);
        assertEquals("ai.stream.Stream", stream.bamlClassFqn());
        assertEquals("ai.stream.Stream.next", stream.methodFqn("next"));
        assertEquals("ai.stream.Stream.final", stream.methodFqn("final"));
    }

    @Test
    void decode_stream_handle_reads_its_value_type() {
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ovHandle(
                103L, ADT_TAGGED_HEAP_HANDLE, tyClass("ai.stream.Stream", tyPrimitive(PRIM_INT)))));
        assertEquals(BamlType.INT, assertInstanceOf(BamlStream.class, decoded).valueType());
        Object bare = ProtoReader.decodeOutboundResult(
                okEnvelope(ovHandle(104L, ADT_TAGGED_HEAP_HANDLE, tyClass("ai.stream.Stream"))));
        assertNull(assertInstanceOf(BamlStream.class, bare).valueType());
    }

    @Test
    void decode_stream_handle_rejects_missing_class_fqn() {
        IllegalArgumentException ex = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoReader.decodeOutboundResult(
                        okEnvelope(ovHandle(102L, ADT_TAGGED_HEAP_HANDLE))));
        assertTrue(ex.getMessage().contains("missing its carried BAML class identity"));
    }

    @Test
    void decode_media_handle_constructs_image() {
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ovHandle(4242L, ADT_MEDIA_IMAGE)));
        Image img = assertInstanceOf(Image.class, decoded);
        assertEquals("baml.media.Image", img.bamlFqn());
        assertEquals(4242L, img.bamlHandle().key());
        assertEquals(ADT_MEDIA_IMAGE, img.bamlHandle().handleType());
    }

    @Test
    void decode_unknown_handle_type_falls_back_to_bare_handle() {
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ovHandle(9L, FUNCTION_REF)));
        BamlHandle h = assertInstanceOf(BamlHandle.class, decoded);
        assertEquals(9L, h.key());
        assertEquals(FUNCTION_REF, h.handleType());
    }

    private static final int ADT_RUNTIME_VALUE = 18;
    private static final String PKG_FQN = "reflect.Package";

    static final class Pkg extends BamlOpaque {
        static {
            TypeRegistry.bindOpaqueFactory(PKG_FQN, Pkg::new);
        }

        private Pkg(BamlHandle handle) {
            super(handle);
        }
    }

    @Test
    void decode_opaque_handle_at_typed_position_constructs_wrapper() {
        TypeRegistry.registerOpaqueClass(PKG_FQN, Pkg.class.getName());
        byte[] wire = okEnvelope(ovHandle(31L, ADT_RUNTIME_VALUE, tyClass(PKG_FQN)));
        Pkg pkg = assertInstanceOf(
                Pkg.class, ProtoReader.decodeOutboundResult(wire, BamlType.classByFqn(PKG_FQN)));
        assertEquals(31L, pkg.bamlHandle().key());
        assertEquals(PKG_FQN, BamlType.of(Pkg.class).fqn());
        Pkg same = assertInstanceOf(
                Pkg.class, ProtoReader.decodeOutboundResult(wire, BamlType.optional(BamlType.classByFqn(PKG_FQN))));
        assertEquals(pkg, same);
        assertEquals(pkg.hashCode(), same.hashCode());
        Object other = ProtoReader.decodeOutboundResult(
                okEnvelope(ovHandle(32L, ADT_RUNTIME_VALUE, tyClass(PKG_FQN))),
                BamlType.classByFqn(PKG_FQN));
        assertNotEquals(pkg, other);
        assertEquals(pkg, assertInstanceOf(Pkg.class, ProtoReader.decodeOutboundResult(wire)));
        BamlHandle bare = assertInstanceOf(
                BamlHandle.class,
                ProtoReader.decodeOutboundResult(
                        okEnvelope(ovHandle(34L, ADT_RUNTIME_VALUE, tyClass("user.RuntimeDeclared")))));
        assertEquals(ADT_RUNTIME_VALUE, bare.handleType());
    }

    @Test
    void decode_opaque_handle_keeps_its_type_arguments() {
        TypeRegistry.registerOpaqueClass(PKG_FQN, Pkg.class.getName());
        byte[] wire = okEnvelope(ovHandle(
                35L, ADT_RUNTIME_VALUE, tyClass(PKG_FQN, tyPrimitive(PRIM_INT), tyPrimitive(PRIM_STRING))));
        Pkg pkg = assertInstanceOf(
                Pkg.class, ProtoReader.decodeOutboundResult(wire, BamlType.classByFqn(PKG_FQN)));
        assertEquals(List.of(BamlType.INT, BamlType.STRING), TypeRegistry.typeArgsOf(pkg));
    }

    @Test
    void decode_opaque_position_refuses_other_values() {
        TypeRegistry.registerOpaqueClass(PKG_FQN, Pkg.class.getName());
        assertThrows(BamlError.class, () -> ProtoReader.decodeOutboundResult(
                okEnvelope(ovInt(1)), BamlType.classByFqn(PKG_FQN)));
        assertThrows(BamlError.class, () -> ProtoReader.decodeOutboundResult(
                okEnvelope(ovHandle(33L, ADT_RUNTIME_VALUE, tyClass("reflect.CompileArtifact"))),
                BamlType.classByFqn(PKG_FQN)));
    }

    @Test
    void baml_type_primitive_value_equality() {
        assertEquals(BamlType.INT, BamlType.INT);
        assertEquals(BamlType.INT.hashCode(), BamlType.INT.hashCode());
        assertNotEquals(BamlType.INT, BamlType.STRING);
        assertNotEquals(BamlType.INT, BamlType.FLOAT);
        assertNotEquals(BamlType.BOOL, BamlType.INT);
        assertEquals("int", BamlType.INT.toString());
        assertEquals("string", BamlType.STRING.toString());
        assertEquals("bool", BamlType.BOOL.toString());
        assertEquals("float", BamlType.FLOAT.toString());
    }

    @Test
    void baml_type_of_registered_class_and_enum() {
        BamlType resume = BamlType.of(Resume.class);
        assertEquals(BamlType.of(Resume.class), resume);
        assertEquals(BamlType.of(Resume.class).hashCode(), resume.hashCode());
        assertEquals(RESUME_FQN, resume.toString());

        BamlType sentiment = BamlType.of(Sentiment.class);
        assertEquals(BamlType.of(Sentiment.class), sentiment);
        assertEquals(SENTIMENT_FQN, sentiment.toString());
        assertNotEquals(resume, sentiment);
    }

    @Test
    void baml_type_reified_generic_distinct_from_bare() {
        BamlType bare = BamlType.of(Resume.class);
        BamlType reified = BamlType.of(Resume.class, BamlType.INT);
        assertNotEquals(bare, reified);
        assertEquals(BamlType.of(Resume.class, BamlType.INT), reified);
        assertEquals(RESUME_FQN + "<int>", reified.toString());
    }

    @Test
    void baml_type_nested_reified_equality_and_hashcode() {
        BamlType a = BamlType.of(Box.class, BamlType.of(Resume.class, BamlType.INT));
        BamlType b = BamlType.of(Box.class, BamlType.of(Resume.class, BamlType.INT));
        assertEquals(a, b);
        assertEquals(a.hashCode(), b.hashCode());
        BamlType c = BamlType.of(Box.class, BamlType.of(Resume.class, BamlType.STRING));
        assertNotEquals(a, c);
    }

    @Test
    void baml_type_of_unregistered_class_throws() {
        IllegalArgumentException ex =
                assertThrows(IllegalArgumentException.class, () -> BamlType.of(String.class));
        assertTrue(ex.getMessage().contains(String.class.getName()));
        assertThrows(
                IllegalArgumentException.class, () -> BamlType.of(String.class, BamlType.INT));
    }

    @Test
    void baml_types_ordering_and_chaining() {
        BamlTypes types = BamlTypes.of("T", BamlType.INT).and("U", BamlType.STRING);
        List<String> names = new ArrayList<>();
        List<BamlType> values = new ArrayList<>();
        for (Map.Entry<String, BamlType> e : types.bindings()) {
            names.add(e.getKey());
            values.add(e.getValue());
        }
        assertEquals(List.of("T", "U"), names);
        assertEquals(List.of(BamlType.INT, BamlType.STRING), values);
        assertFalse(types.isEmpty());
    }

    @Test
    void baml_types_chaining_is_immutable() {
        BamlTypes one = BamlTypes.of("T", BamlType.INT);
        BamlTypes two = one.and("U", BamlType.STRING);
        assertEquals(1, one.bindings().size());
        assertEquals(2, two.bindings().size());
    }

    @Test
    void baml_types_duplicate_name_rejected() {
        assertThrows(
                IllegalArgumentException.class,
                () -> BamlTypes.of("T", BamlType.INT).and("T", BamlType.STRING));
    }

    @Test
    void encode_call_args_with_type_args() {
        byte[] got = ProtoWriter.encodeCallFunctionArgs(
                new String[] {"x"}, new Object[] {7L}, 5L, BamlTypes.of("T", BamlType.INT));

        WireWriter xVal = new WireWriter();
        xVal.writeInt64(3, 7L);
        WireWriter xEntry = new WireWriter();
        xEntry.writeString(1, "x");
        xEntry.writeMessage(6, xVal.toByteArray());

        WireWriter prim = new WireWriter();
        prim.writeInt64(1, PRIM_INT);
        WireWriter ty = new WireWriter();
        ty.writeMessage(1, prim.toByteArray());
        WireWriter tyArg = new WireWriter();
        tyArg.writeString(1, "T");
        tyArg.writeMessage(2, ty.toByteArray());

        WireWriter expected = new WireWriter();
        expected.writeMessage(1, xEntry.toByteArray());
        expected.writeInt64(2, 5L);
        WireWriter invocation = new WireWriter();
        invocation.writeInt64(4, 0L); invocation.writeInt64(5, 5L);
        expected.writeMessage(6, invocation.toByteArray());
        expected.writeMessage(3, tyArg.toByteArray());

        assertArrayEquals(expected.toByteArray(), got);
    }

    @Test
    void encode_call_args_reified_class_type_value() {
        byte[] got = ProtoWriter.encodeCallFunctionArgs(
                new String[0],
                new Object[0],
                9L,
                BamlTypes.of("T", BamlType.of(Resume.class, BamlType.INT)));

        WireWriter argPrim = new WireWriter();
        argPrim.writeInt64(1, PRIM_INT);
        WireWriter argTy = new WireWriter();
        argTy.writeMessage(1, argPrim.toByteArray());
        WireWriter classTy = new WireWriter();
        classTy.writeString(1, RESUME_FQN);
        classTy.writeMessage(2, argTy.toByteArray());
        WireWriter ty = new WireWriter();
        ty.writeMessage(2, classTy.toByteArray());
        WireWriter tyArg = new WireWriter();
        tyArg.writeString(1, "T");
        tyArg.writeMessage(2, ty.toByteArray());

        WireWriter expected = new WireWriter();
        expected.writeInt64(2, 9L);
        WireWriter invocation = new WireWriter();
        invocation.writeInt64(4, 0L); invocation.writeInt64(5, 9L);
        expected.writeMessage(6, invocation.toByteArray());
        expected.writeMessage(3, tyArg.toByteArray());

        assertArrayEquals(expected.toByteArray(), got);
    }

    @Test
    void encode_call_args_explicit_class_refuses_an_instance_of_another_class() {
        IllegalArgumentException ex = assertThrows(
                IllegalArgumentException.class,
                () -> ProtoWriter.encodeCallFunctionArgs(
                        new String[] {"x"},
                        new Object[] {new BamlTypedValue(new Resume("Alice", 30L), BamlType.typeVar("T"))},
                        5L,
                        BamlTypes.of("T", BamlType.classByFqn(BOX_FQN))));
        assertEquals(
                "cannot encode argument 'x': a " + RESUME_FQN + " instance is not a " + BOX_FQN,
                ex.getMessage());
    }

    @Test
    void encode_bound_instance_states_its_own_type_args_under_an_explicit_class() {
        Shapes shapes = new Shapes(List.of(1L));
        TypeRegistry.bindTypeArgs(shapes, List.of(BamlType.INT));
        byte[] got = ProtoWriter.encodeInboundValue(
                new BamlTypedValue(shapes, BamlType.classByFqn(SHAPES_FQN, BamlType.STRING)));
        assertArrayEquals(
                BamlType.classByFqn(SHAPES_FQN, BamlType.INT).toWireTy(), valueTypeOf(got));
    }

    @Test
    void encode_call_args_without_type_args_is_byte_identical() {
        byte[] threeArg =
                ProtoWriter.encodeCallFunctionArgs(new String[] {"n"}, new Object[] {7L}, 123L);
        byte[] nullBag = ProtoWriter.encodeCallFunctionArgs(
                new String[] {"n"}, new Object[] {7L}, 123L, null);
        assertArrayEquals(threeArg, nullBag);
    }

    @Test
    void decode_class_value_binds_reified_type_args() {
        byte[] classValue = ovResumeWithTypeArgs(
                "Alice", 30L, tyPrimitive(PRIM_INT), tyClass(RESUME_FQN), tyEnum(SENTIMENT_FQN));
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(classValue));
        Resume r = assertInstanceOf(Resume.class, decoded);
        assertEquals(
                List.of(BamlType.INT, BamlType.of(Resume.class), BamlType.of(Sentiment.class)),
                TypeRegistry.typeArgsOf(r));
    }

    @Test
    void decode_class_value_binds_nested_reified_type_arg() {
        byte[] nestedClassTy = tyClass(RESUME_FQN, tyPrimitive(PRIM_INT));
        byte[] classValue = ovResumeWithTypeArgs("Nim", 5L, nestedClassTy);
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(classValue));
        Resume r = assertInstanceOf(Resume.class, decoded);
        assertEquals(
                List.of(BamlType.of(Resume.class, BamlType.INT)), TypeRegistry.typeArgsOf(r));
    }

    @Test
    void decode_class_value_without_type_args_has_empty_side_table() {
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(ovResume("Bob", 40L)));
        Resume r = assertInstanceOf(Resume.class, decoded);
        assertEquals(List.of(), TypeRegistry.typeArgsOf(r));
    }

    @Test
    void decode_class_value_container_type_arg_binds_with_widened_grammar() {
        byte[] listTy = tyList(tyPrimitive(PRIM_INT));
        byte[] classValue = ovResumeWithTypeArgs("Cara", 22L, tyPrimitive(PRIM_INT), listTy);
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(classValue));
        Resume r = assertInstanceOf(Resume.class, decoded);
        assertEquals(
                List.of(BamlType.INT, BamlType.list(BamlType.INT)), TypeRegistry.typeArgsOf(r));
    }

    @Test
    void decode_class_value_out_of_grammar_type_arg_skips_binding() {
        byte[] mediaTy = tyMedia();
        byte[] classValue = ovResumeWithTypeArgs("Cara", 22L, tyPrimitive(PRIM_INT), mediaTy);
        Object decoded = ProtoReader.decodeOutboundResult(okEnvelope(classValue));
        Resume r = assertInstanceOf(Resume.class, decoded);
        assertEquals(List.of(), TypeRegistry.typeArgsOf(r));
    }

    @Test
    void type_args_of_unbound_instance_is_empty() {
        assertEquals(List.of(), TypeRegistry.typeArgsOf(new Resume("x", 1L)));
        assertEquals(List.of(), TypeRegistry.typeArgsOf(null));
    }

    private static byte[] tyClass(String fqn, byte[]... typeArgs) {
        WireWriter cls = new WireWriter();
        cls.writeString(1, fqn);
        for (byte[] a : typeArgs) {
            cls.writeMessage(2, a);
        }
        WireWriter ty = new WireWriter();
        ty.writeMessage(2, cls.toByteArray());
        return ty.toByteArray();
    }

    private static byte[] tyEnum(String fqn) {
        WireWriter en = new WireWriter();
        en.writeString(1, fqn);
        WireWriter ty = new WireWriter();
        ty.writeMessage(3, en.toByteArray());
        return ty.toByteArray();
    }

    private static byte[] tyList(byte[] itemTy) {
        WireWriter list = new WireWriter();
        list.writeMessage(1, itemTy);
        WireWriter ty = new WireWriter();
        ty.writeMessage(4, list.toByteArray());
        return ty.toByteArray();
    }

    private static byte[] tyMedia() {
        WireWriter ty = new WireWriter();
        ty.writeMessage(11, new byte[0]);
        return ty.toByteArray();
    }

    private static byte[] ovResumeWithTypeArgs(String name, long age, byte[]... typeArgs) {
        WireWriter nameVal = new WireWriter();
        nameVal.writeString(OV_STRING, name);
        WireWriter nameEntry = new WireWriter();
        nameEntry.writeString(1, "name");
        nameEntry.writeMessage(2, nameVal.toByteArray());

        WireWriter ageVal = new WireWriter();
        ageVal.writeInt64(OV_INT, age);
        WireWriter ageEntry = new WireWriter();
        ageEntry.writeString(1, "age");
        ageEntry.writeMessage(2, ageVal.toByteArray());

        WireWriter cls = new WireWriter();
        cls.writeString(1, RESUME_FQN);
        cls.writeMessage(2, nameEntry.toByteArray());
        cls.writeMessage(2, ageEntry.toByteArray());
        for (byte[] a : typeArgs) {
            cls.writeMessage(3, a);
        }

        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_CLASS, cls.toByteArray());
        return ov.toByteArray();
    }
}

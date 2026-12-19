package baml_bridge;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.internal.BamlTraceback;
import baml_bridge.internal.ProtoReader;
import baml_bridge.internal.WireWriter;

import java.io.PrintWriter;
import java.io.StringWriter;
import java.util.List;

import org.junit.jupiter.api.MethodOrderer;
import org.junit.jupiter.api.Order;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.TestMethodOrder;

@TestMethodOrder(MethodOrderer.OrderAnnotation.class)
class ErrorMappingTest {
    private static final int OV_STRING = 3;
    private static final int OV_CLASS = 7;

    private static final String TYPE_MISMATCH_FQN = "baml.errors.TypeMismatch";

    public static final class TypeMismatchLike {
        private final String message;

        public TypeMismatchLike(String message) {
            this.message = message;
        }

        public String message() {
            return message;
        }
    }

    private static byte[] errorEnvelope(String classFqn, String message, String... traceLines) {
        WireWriter messageValue = new WireWriter();
        messageValue.writeString(OV_STRING, message);
        WireWriter messageEntry = new WireWriter();
        messageEntry.writeString(1, "message");
        messageEntry.writeMessage(2, messageValue.toByteArray());

        WireWriter classValue = new WireWriter();
        classValue.writeString(1, classFqn);
        classValue.writeMessage(2, messageEntry.toByteArray());

        WireWriter ov = new WireWriter();
        ov.writeMessage(OV_CLASS, classValue.toByteArray());

        WireWriter err = new WireWriter();
        err.writeMessage(1, ov.toByteArray());
        for (String line : traceLines) {
            err.writeString(2, line);
        }

        WireWriter envelope = new WireWriter();
        envelope.writeMessage(2, err.toByteArray());
        return envelope.toByteArray();
    }

    @Test
    @Order(1)
    void type_mismatch_unregistered_remaps_to_iae_with_map_message() {
        byte[] envelope =
                errorEnvelope(TYPE_MISMATCH_FQN, "could not infer a type: T");

        IllegalArgumentException iae =
                assertThrows(
                        IllegalArgumentException.class,
                        () -> ProtoReader.decodeOutboundResult(envelope));
        assertEquals("could not infer a type: T", iae.getMessage());
        assertFalse(BamlError.class.isInstance(iae), "TypeMismatch must not surface as BamlError");
    }

    @Test
    @Order(2)
    void type_mismatch_registered_instance_message_via_accessor() {
        TypeRegistry.registerClass(
                TYPE_MISMATCH_FQN, TypeMismatchLike.class.getName(), new String[] {"message"});

        byte[] envelope = errorEnvelope(TYPE_MISMATCH_FQN, "boundary type mismatch");

        IllegalArgumentException iae =
                assertThrows(
                        IllegalArgumentException.class,
                        () -> ProtoReader.decodeOutboundResult(envelope));
        assertEquals("boundary type mismatch", iae.getMessage());
    }

    @Test
    @Order(3)
    void non_type_mismatch_error_stays_baml_error() {
        byte[] envelope =
                errorEnvelope("baml.errors.GenericSdkError", "boom");
        BamlError err =
                assertThrows(
                        BamlError.class, () -> ProtoReader.decodeOutboundResult(envelope));
        assertEquals("baml.errors.GenericSdkError", err.class_name());
    }

    @Test
    @Order(4)
    void type_mismatch_iae_stack_trace_carries_baml_frame() {
        byte[] envelope =
                errorEnvelope(
                        TYPE_MISMATCH_FQN,
                        "mismatch",
                        "File \"resume.baml\", line 12, in user.extract");
        IllegalArgumentException iae =
                assertThrows(
                        IllegalArgumentException.class,
                        () -> ProtoReader.decodeOutboundResult(envelope));

        String rendered = renderStackTrace(iae);
        assertTrue(rendered.contains("resume.baml"), rendered);
        assertTrue(rendered.contains("user.extract"), rendered);
    }

    @Test
    @Order(5)
    void baml_error_stack_trace_carries_baml_frame() {
        byte[] envelope =
                errorEnvelope(
                        "baml.errors.GenericSdkError",
                        "boom",
                        "File \"types.baml\", line 3, in user.throws_test.ParseJson");
        BamlError err =
                assertThrows(
                        BamlError.class, () -> ProtoReader.decodeOutboundResult(envelope));

        String rendered = renderStackTrace(err);
        assertTrue(rendered.contains("types.baml"), rendered);
        assertTrue(rendered.contains("user.throws_test.ParseJson"), rendered);
        assertFalse(err.baml_trace().isEmpty());
    }

    @Test
    void splice_parses_dotted_frame_into_namespace_and_leaf() {
        RuntimeException exc = new RuntimeException("x");
        BamlTraceback.splice(exc, List.of("File \"a.baml\", line 5, in ns.mid.leaf"));

        StackTraceElement top = exc.getStackTrace()[0];
        assertEquals("ns.mid", top.getClassName());
        assertEquals("leaf", top.getMethodName());
        assertEquals("a.baml", top.getFileName());
        assertEquals(5, top.getLineNumber());
        assertTrue(top.toString().contains("ns.mid.leaf(a.baml:5)"), top.toString());
    }

    @Test
    void splice_bare_function_uses_baml_sentinel_declaring_class() {
        RuntimeException exc = new RuntimeException("x");
        BamlTraceback.splice(exc, List.of("File \"x.baml\", line 3, in bare"));

        StackTraceElement top = exc.getStackTrace()[0];
        assertEquals("<baml>", top.getClassName());
        assertEquals("bare", top.getMethodName());
        assertEquals(3, top.getLineNumber());
    }

    @Test
    void splice_reverses_to_most_recent_first() {
        RuntimeException exc = new RuntimeException("x");
        int realDepth = exc.getStackTrace().length;
        BamlTraceback.splice(
                exc,
                List.of(
                        "File \"o.baml\", line 1, in ns.outer",
                        "File \"i.baml\", line 2, in ns.throwing"));

        StackTraceElement[] st = exc.getStackTrace();
        assertEquals("throwing", st[0].getMethodName());
        assertEquals("outer", st[1].getMethodName());
        assertEquals(realDepth + 2, st.length);
    }

    @Test
    void splice_skips_malformed_lines() {
        RuntimeException exc = new RuntimeException("x");
        int realDepth = exc.getStackTrace().length;
        BamlTraceback.splice(
                exc,
                List.of(
                        "not a trace line",
                        "File \"g.baml\", line 9, in ns.good",
                        "File \"bad\", line notanumber, in ns.nope"));

        StackTraceElement[] st = exc.getStackTrace();
        assertEquals(realDepth + 1, st.length);
        assertEquals("good", st[0].getMethodName());
        assertEquals("g.baml", st[0].getFileName());
    }

    @Test
    void splice_empty_trace_leaves_stack_untouched() {
        RuntimeException exc = new RuntimeException("x");
        StackTraceElement[] before = exc.getStackTrace();
        BamlTraceback.splice(exc, List.of());
        assertArrayEquals(before, exc.getStackTrace());
    }

    @Test
    void splice_null_trace_is_noop() {
        RuntimeException exc = new RuntimeException("x");
        StackTraceElement[] before = exc.getStackTrace();
        RuntimeException returned = BamlTraceback.splice(exc, null);
        assertSame(exc, returned);
        assertArrayEquals(before, exc.getStackTrace());
    }

    @Test
    void splice_all_malformed_leaves_stack_untouched() {
        RuntimeException exc = new RuntimeException("x");
        StackTraceElement[] before = exc.getStackTrace();
        BamlTraceback.splice(exc, List.of("garbage", "also garbage"));
        assertArrayEquals(before, exc.getStackTrace());
    }

    @Test
    void baml_panic_is_error_not_exception() {
        BamlPanic panic = new BamlPanic("boom", List.of(), "baml.panics.SdkPanic");
        assertInstanceOf(Error.class, panic);
        assertInstanceOf(Throwable.class, panic);
        assertFalse(Exception.class.isInstance(panic), "BamlPanic must not be an Exception");
        assertFalse(
                RuntimeException.class.isInstance(panic),
                "BamlPanic must not be a RuntimeException");
        assertEquals("boom", panic.value());
        assertNotNull(panic.baml_trace());
        assertEquals("baml.panics.SdkPanic", panic.class_name());
    }

    private static String renderStackTrace(Throwable t) {
        StringWriter sw = new StringWriter();
        t.printStackTrace(new PrintWriter(sw));
        return sw.toString();
    }
}

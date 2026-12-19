import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_sdk.BamlOptions;
import baml_sdk.baml.spawn.CancelToken;
import baml_bridge.BamlCancelledError;
import baml_bridge.BamlError;
import baml_bridge.BamlPanic;
import baml_sdk.baml.panics.UserPanic;
import baml_sdk.raises_test.ParseError;
import baml_sdk.throws_test.MyError;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import org.junit.jupiter.api.Disabled;
import org.junit.jupiter.api.Test;

class TestErrors {

    private static final String BAD_JSON = "{not valid json";

    private static final Pattern TRACE_LINE =
            Pattern.compile("File \"(?<file>[^\"]*)\", line (?<line>\\d+), in (?<func>[^\"]+)");

    @Test
    void test_errors_stdlib_error_surfaces_as_baml_error() {
        BamlError exc =
                assertThrows(BamlError.class, () -> baml_sdk.throws_test.Fns.ParseJson(BAD_JSON));
        assertInstanceOf(baml_sdk.baml.json.ParseError.class, exc.value());
    }

    @Test
    void test_errors_user_throw_surfaces_declared_instance() {
        BamlError exc =
                assertThrows(BamlError.class, () -> baml_sdk.throws_test.Fns.ThrowMyError());
        assertInstanceOf(MyError.class, exc.value());
    }

    @Test
    void test_errors_union_throws_preserves_class_name() {
        BamlError single =
                assertThrows(BamlError.class, () -> baml_sdk.raises_test.Fns.Reparse("x"));
        BamlError union =
                assertThrows(BamlError.class, () -> baml_sdk.raises_test.Fns.LoadDoc("x"));

        assertEquals("user.raises_test.ParseError", single.class_name());
        assertEquals(single.class_name(), union.class_name());
        assertInstanceOf(ParseError.class, union.value());
    }

    @Disabled(
            "java-port note: Python triggers a host-side invalid argument by "
                    + "passing an undeclared kwarg (`hello_world(not_a_param=2)`), which "
                    + "bypasses static typing and surfaces at runtime as a BamlError "
                    + "wrapping baml.errors.InvalidArgument. Java is nominally typed: an "
                    + "undeclared argument is a COMPILE error, not a runtime one, so this "
                    + "specific host-synthesized InvalidArgument path has no runtime "
                    + "call-site analog. (The encode-time IllegalArgumentException path is "
                    + "covered by TestGenericInference.test_host_only_object_not_encodable.)")
    @Test
    void test_errors_host_invalid_argument_wraps_baml_errors_invalid_argument() {
    }

    @Test
    void test_errors_user_panic_surfaces_as_baml_panic() {
        BamlPanic exc =
                assertThrows(
                        BamlPanic.class,
                        () -> baml_sdk.throws_test.Fns.DoPanic("user-initiated boom"));
        assertInstanceOf(UserPanic.class, exc.value());
    }

    @Test
    void test_errors_cancellation_surfaces_as_baml_panic() {
        CancelToken ctx = CancelToken.new$();
        CompletableFuture<Void> future = baml_sdk.throws_test.Fns.SleepMs_async(2000L, BamlOptions.builder().cancel(ctx).build());
        CompletableFuture.runAsync(
                () -> {
                    try {
                        Thread.sleep(100);
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                    }
                    ctx.cancel();
                });

        assertThrows(BamlCancelledError.class, future::join);
    }

    @Test
    void test_errors_str_is_non_empty() {
        BamlError exc =
                assertThrows(BamlError.class, () -> baml_sdk.throws_test.Fns.ParseJson(BAD_JSON));
        assertFalse(exc.toString().isEmpty());
    }

    @Test
    void test_errors_baml_error_carries_baml_trace() {
        BamlError exc =
                assertThrows(BamlError.class, () -> baml_sdk.throws_test.Fns.ThrowMyError());
        List<String> trace = exc.baml_trace();
        assertNotNull(trace);
        assertFalse(trace.isEmpty(), "expected a non-empty list");

        Matcher m = TRACE_LINE.matcher(trace.get(trace.size() - 1));
        assertTrue(m.matches(), "trace line not in `File ..., line N, in fn` form");
        assertTrue(m.group("file").endsWith("types.baml"), m.group("file"));
        assertEquals("user.throws_test.ThrowMyError", m.group("func"));
        assertTrue(Integer.parseInt(m.group("line")) >= 1);
    }

    @Test
    void test_errors_baml_trace_spliced_into_python_traceback() {
        BamlError exc =
                assertThrows(BamlError.class, () -> baml_sdk.throws_test.Fns.ParseJson(BAD_JSON));

        assertFalse(exc.baml_trace().isEmpty());

        StringWriter sw = new StringWriter();
        exc.printStackTrace(new PrintWriter(sw));
        String rendered = sw.toString();

        assertTrue(rendered.contains("types.baml"), rendered);
        assertTrue(rendered.contains("user.throws_test.ParseJson"), rendered);
    }

    @Test
    void test_errors_clean_exit_terminates_process_with_code_0() throws Exception {
        assertCleanExitTerminatesProcessWithCode(0);
    }

    @Test
    void test_errors_clean_exit_terminates_process_with_code_7() throws Exception {
        assertCleanExitTerminatesProcessWithCode(7);
    }

    private void assertCleanExitTerminatesProcessWithCode(int code) throws Exception {
        String javaBin = System.getProperty("java.home") + "/bin/java";
        String classpath = System.getProperty("java.class.path");

        Process process =
                new ProcessBuilder(
                                javaBin,
                                "-cp",
                                classpath,
                                "TestErrors$ExitSnippet",
                                String.valueOf(code))
                        .start();

        String stdout = new String(process.getInputStream().readAllBytes(), StandardCharsets.UTF_8);
        int returnCode = process.waitFor();

        assertEquals(code, returnCode, "stdout=" + stdout);
        assertFalse(stdout.contains("UNREACHABLE"));
    }

    public static final class ExitSnippet {
        public static void main(String[] args) {
            long code = Long.parseLong(args[0]);
            baml_sdk.throws_test.Fns.DoExit(code);
            System.out.println("UNREACHABLE");
        }
    }
}

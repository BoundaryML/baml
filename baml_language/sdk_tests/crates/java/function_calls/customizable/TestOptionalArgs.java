import static org.junit.jupiter.api.Assertions.assertEquals;

import baml_sdk.Fns;
import baml_sdk.OptBox;
import java.math.BigInteger;
import java.util.Arrays;
import org.junit.jupiter.api.Disabled;
import org.junit.jupiter.api.Test;

class TestOptionalArgs {

    @Test
    void test_optional_args_runtime_matrix() {
        assertEquals(Arrays.asList(1L, 5L, 99L), Fns.optional_args_probe(1L));
        assertEquals(Arrays.asList(1L, 5L, 99L), Fns.optional_args_probe(1L, o -> {}));
        assertEquals(Arrays.asList(1L, 5L, 99L), Fns.optional_args_probe(1L));
        assertEquals(Arrays.asList(1L, null, 99L), Fns.optional_args_probe(1L, o -> o.opt1(null)));
        assertEquals(Arrays.asList(1L, 8L, 99L), Fns.optional_args_probe(1L, o -> o.opt1(8L)));
        assertEquals(Arrays.asList(1L, 5L, null), Fns.optional_args_probe(1L, o -> o.opt2(null)));
        assertEquals(Arrays.asList(1L, 5L, 9L), Fns.optional_args_probe(1L, o -> o.opt2(9L)));
        assertEquals(
                Arrays.asList(1L, null, null),
                Fns.optional_args_probe(1L, o -> {
                    o.opt1(null);
                    o.opt2(null);
                }));
        assertEquals(
                Arrays.asList(1L, 8L, 9L),
                Fns.optional_args_probe(1L, o -> {
                    o.opt1(8L);
                    o.opt2(9L);
                }));
    }

    @Test
    void test_optional_args_bigint_in_i64_range() {
        assertEquals(
                BigInteger.valueOf(7),
                Fns.default_args_matrix(o -> o.bigint_value(BigInteger.valueOf(7))).bigint_value());
        assertEquals(
                BigInteger.valueOf(Long.MIN_VALUE),
                Fns.default_args_matrix(o -> o.bigint_value(BigInteger.valueOf(Long.MIN_VALUE)))
                        .bigint_value());
        BigInteger returned = Fns.default_args_matrix().bigint_value();
        assertEquals(BigInteger.valueOf(11), returned);
        assertEquals(returned, Fns.default_args_matrix(o -> o.bigint_value(returned)).bigint_value());
    }

    @Test
    void test_optional_args_python_unset_and_none_differ_in_one_call() {
        assertEquals(Arrays.asList(1L, 5L, null), Fns.optional_args_probe(1L, o -> o.opt2(null)));
        assertEquals(Arrays.asList(1L, null, 99L), Fns.optional_args_probe(1L, o -> o.opt1(null)));
    }

    @Test
    void test_optional_args_async_samples() {
        assertEquals(Arrays.asList(1L, 5L, 99L), Fns.optional_args_probe_async(1L).join());
        assertEquals(
                Arrays.asList(1L, null, 99L),
                Fns.optional_args_probe_async(1L, o -> o.opt1(null)).join());
        assertEquals(
                Arrays.asList(1L, 5L, 9L),
                Fns.optional_args_probe_async(1L, o -> o.opt2(9L)).join());
    }

    @Test
    void test_optional_args_opt_box_method_matrix() {
        OptBox box = OptBox.make(10L);
        assertEquals(17L, box.base());

        OptBox box2 = OptBox.make(10L, o -> o.opt1(0L));
        assertEquals(10L, box2.base());
        assertEquals(Arrays.asList(10L, 1L, 5L), box2.probe(1L));
        assertEquals(Arrays.asList(10L, 1L, 8L), box2.probe(1L, o -> o.opt1(8L)));
    }

    @Disabled(
            "java-port note: Python's three negative cases all bypass static "
                    + "typing via dict-splat / duplicate kwargs, so they fail only at "
                    + "runtime. In Java each is a COMPILE error, not a runtime one: "
                    + "`optional_args_probe(1L, o -> o.opt3(1L))` (no such setter), "
                    + "`optional_args_probe()` (missing required arg0), and a duplicated "
                    + "arg0 all fail javac. The compile-surface analog is documented in "
                    + "OptionalArgsStatic.java, mirroring optional_args_static.py.")
    @Test
    void test_optional_args_negative_runtime_cases_reject() {
    }
}

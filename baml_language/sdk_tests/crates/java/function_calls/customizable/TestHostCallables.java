import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotSame;
import static org.junit.jupiter.api.Assertions.assertSame;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.BamlCancelledError;
import baml_bridge.BamlError;
import baml_bridge.BamlPanic;
import baml_bridge.HostCalls;
import baml_sdk.baml.panics.Cancelled;
import baml_sdk.baml.panics.UserPanic;
import baml_sdk.host_callable_tests.Fns;
import baml_sdk.host_callable_tests.IntOptCallback;
import baml_sdk.host_callable_tests.IntStringBooleanCallback;
import baml_sdk.host_callable_tests.Person;
import baml_sdk.host_callable_tests.ValidationError;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.NoSuchElementException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.function.BiConsumer;
import java.util.function.BiFunction;
import java.util.function.Consumer;
import java.util.function.Function;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;

class TestHostCallables {

    static final class MyDomainError extends RuntimeException {
        final long code;

        MyDomainError(String message, long code) {
            super(message);
            this.code = code;
        }
    }

    @Test
    void test_host_callables_simple_sync_callable_returns_string() {
        Function<Long, String> cb = x -> "got " + x;

        String result = Fns.call_with_callback(cb, 5L);
        assertEquals("got 5", result);
    }

    @Test
    void test_host_callables_two_arg_callable_unpacks_positional_args() {
        BiFunction<Long, String, String> cb = (x, prefix) -> prefix + ":" + x;

        String result = Fns.call_with_two_args(cb, 7L, "answer");
        assertEquals("answer:7", result);
    }

    @Test
    void test_host_callables_int_return_callable_round_trip() {
        Function<Long, Long> cb = x -> x * 2;

        long result = Fns.call_int_callback(cb, 21L);
        assertEquals(42L, result);
    }

    @Test
    void test_baml_closure_is_a_native_callable_with_host_language_arguments() {
        var addTen = Fns.make_adder(10L);
        assertEquals(15L, addTen.apply(5L));
        assertEquals(17L, addTen.apply(7L));
    }

    @Test
    void test_baml_closure_decodes_multiple_args_and_structured_return_values() {
        var build = Fns.make_pair_builder(30L);
        assertEquals(new Person("Ada", 42L), build.apply(12L, "Ada"));
        assertEquals(new Person("Grace", 35L), build.apply(5L, "Grace"));
    }

    @Test
    void test_baml_closure_is_reusable_and_retains_mutable_captures() {
        var nextValue = Fns.make_counter(40L);
        assertEquals(41L, nextValue.call());
        assertEquals(42L, nextValue.call());
    }

    @Test
    void test_host_callable_hof_receives_a_baml_closure() {
        List<Function<Long, Long>> received = new ArrayList<>();
        Function<Function<Long, Long>, Long> cb = f -> {
            received.add(f);
            return f.apply(41L) * 100 + f.andThen(y -> y * 2).apply(1L);
        };
        assertEquals(4204L, Fns.hof(cb));
        assertEquals(1, received.size());
    }

    @Test
    void test_host_callable_two_cbs_callbacks_named_f_and_f_returns_both_run() {
        Function<Long, Long> f = x -> x * 10;
        Function<Long, Long> fReturns = x -> x * 100;
        assertEquals(210L, Fns.two_cbs(f, fReturns));
    }

    @Test
    void test_host_callable_void_signatures() {
        List<String> seen = Collections.synchronizedList(new ArrayList<>());
        Consumer<Long> one = value -> seen.add(String.valueOf(value));
        BiConsumer<Long, String> two = (value, label) -> seen.add(value + ":" + label);
        IntStringBooleanCallback three =
                (value, label, flag) -> seen.add(value + ":" + label + ":" + flag);

        assertEquals(1L, Fns.call_void_callback(one, 1L));
        assertEquals(2L, Fns.call_void_callback_two_args(two, 2L, "two"));
        assertEquals(3L, Fns.call_void_callback_three_args(three, 3L, "three", true));

        Fns.call_throwing_void_callback(one, 4L);
        RuntimeException raised = new RuntimeException("void failed");
        Consumer<Long> failing = value -> {
            throw raised;
        };
        RuntimeException caught =
                assertThrows(
                        RuntimeException.class,
                        () -> Fns.call_throwing_void_callback(failing, 4L));
        assertSame(raised, caught);

        Fns.make_void_callback().apply();

        var forward = Fns.make_void_forwarder(two);
        forward.apply(5L, "five");
        forward.apply(6L, "six");

        assertEquals(List.of("1", "2:two", "3:three:true", "4", "5:five", "6:six"), seen);
    }

    @Test
    void test_host_callables_throwing_callable_round_trips_original_python_exception() {
        RuntimeException raised = new RuntimeException("nope");

        Function<Long, String> cb = x -> {
            throw raised;
        };

        RuntimeException caught =
                assertThrows(RuntimeException.class, () -> Fns.call_with_callback(cb, 1L));
        assertSame(raised, caught);
        assertEquals("nope", caught.getMessage());
    }

    @Test
    void test_host_callables_throwing_callable_keyerror_round_trips_with_identity() {
        NoSuchElementException raised = new NoSuchElementException("missing");

        Function<Long, String> cb = x -> {
            throw raised;
        };

        NoSuchElementException caught =
                assertThrows(NoSuchElementException.class, () -> Fns.call_with_callback(cb, 1L));
        assertSame(raised, caught);
    }

    @Test
    void test_host_callables_throwing_callable_custom_python_exception_round_trips_with_identity() {
        MyDomainError raised = new MyDomainError("custom domain failure", 42L);

        Function<Long, String> cb = x -> {
            throw raised;
        };

        MyDomainError caught =
                assertThrows(MyDomainError.class, () -> Fns.call_with_callback(cb, 1L));
        assertSame(raised, caught);
        assertEquals(42L, caught.code);
    }

    @Test
    void test_host_callables_throwing_callable_bamlerror_wrapping_codegenned_class_is_caught_in_baml() {
        Function<Long, String> cb = x -> {
            throw new BamlError(
                    new ValidationError(4L, "bad shape", List.of("name", "age", "email", "phone")));
        };

        String result = Fns.call_with_typed_throws(cb, 1L);
        assertEquals("caught: bad shape", result);
    }

    @Test
    void test_host_callables_throwing_callable_bamlerror_propagates_back_with_typed_fields() {
        BamlError raised =
                new BamlError(new ValidationError(7L, "propagated through", List.of("x", "y")));

        Function<Long, String> cb = x -> {
            throw raised;
        };

        BamlError caught =
                assertThrows(
                        BamlError.class, () -> Fns.call_with_typed_throws_propagating(cb, 1L));
        ValidationError decoded = assertInstanceOf(ValidationError.class, caught.value());
        assertEquals(7L, decoded.code());
        assertEquals("propagated through", decoded.message());
        assertEquals(List.of("x", "y"), decoded.fields());
    }

    @Test
    void test_host_callables_forwarded_panic_stays_a_panic_under_a_declared_throws_class() {
        Function<Long, String> cb = x -> {
            baml_sdk.throws_test.Fns.DoPanic("forwarded");
            return "unreachable";
        };
        BamlPanic panic = assertThrows(
                BamlPanic.class, () -> Fns.call_with_typed_throws_propagating(cb, 1L));
        assertEquals("baml.panics.UserPanic", panic.class_name());
        assertEquals("forwarded", assertInstanceOf(UserPanic.class, panic.value()).message());
    }

    @Test
    void test_host_callables_forwarded_async_cancellation_stays_a_panic() {
        Function<Long, String> cb = x -> {
            throw new BamlCancelledError(
                    new Cancelled("stopped"), List.of(), "baml.panics.Cancelled");
        };
        BamlPanic panic = assertThrows(
                BamlPanic.class, () -> Fns.call_with_typed_throws_propagating(cb, 1L));
        assertEquals("baml.panics.Cancelled", panic.class_name());
        assertEquals("stopped", assertInstanceOf(Cancelled.class, panic.value()).message());
    }

    @Test
    void test_host_callables_forwarded_type_mismatch_crosses_as_the_baml_error_it_is() {
        IllegalArgumentException[] nested = new IllegalArgumentException[1];
        Function<Long, String> cb = x -> {
            try {
                baml_sdk.generic_tests.Fns.parse_as("42");
            } catch (IllegalArgumentException mismatch) {
                nested[0] = mismatch;
                throw mismatch;
            }
            return "unreachable";
        };
        IllegalArgumentException outer =
                assertThrows(IllegalArgumentException.class, () -> Fns.call_with_callback(cb, 1L));
        assertNotSame(nested[0], outer);
        assertEquals(nested[0].getMessage(), outer.getMessage());
    }

    @Test
    void test_host_callables_throwing_async_callable_round_trips_original_python_exception() {
        RuntimeException raised = new RuntimeException("async nope");

        Function<Long, String> cb = x -> {
            throw raised;
        };

        RuntimeException caught =
                assertThrows(RuntimeException.class, () -> Fns.call_with_callback(cb, 1L));
        assertSame(raised, caught);
    }

    @Test
    void test_host_callables_multiple_throws_in_flight_do_not_collide_in_registry() {
        RuntimeException raisedFirst = new RuntimeException("first");
        RuntimeException raisedSecond = new RuntimeException("second");

        Function<Long, String> cbFirst = x -> {
            throw raisedFirst;
        };
        Function<Long, String> cbSecond = x -> {
            throw raisedSecond;
        };

        RuntimeException ei1 =
                assertThrows(RuntimeException.class, () -> Fns.call_with_callback(cbFirst, 1L));
        RuntimeException ei2 =
                assertThrows(RuntimeException.class, () -> Fns.call_with_callback(cbSecond, 2L));
        assertSame(raisedFirst, ei1);
        assertSame(raisedSecond, ei2);
        assertNotSame(ei1, ei2);
    }

    @Test
    @Timeout(value = 60, unit = TimeUnit.SECONDS)
    void test_host_callables_concurrent_throws_in_flight_rehydrate_to_their_own_object() throws Exception {
        RuntimeException raisedFirst = new RuntimeException("first-concurrent");
        RuntimeException raisedSecond = new RuntimeException("second-concurrent");

        Function<Long, String> cbFirst = x -> {
            throw raisedFirst;
        };
        Function<Long, String> cbSecond = x -> {
            throw raisedSecond;
        };

        int rounds = 32;
        ExecutorService pool = Executors.newFixedThreadPool(2);
        try {
            List<Future<?>> futures = new ArrayList<>();
            for (int i = 0; i < rounds; i++) {
                futures.add(
                        pool.submit(
                                () -> {
                                    RuntimeException caught =
                                            assertThrows(
                                                    RuntimeException.class,
                                                    () -> Fns.call_with_callback(cbFirst, 1L));
                                    assertSame(raisedFirst, caught);
                                }));
                futures.add(
                        pool.submit(
                                () -> {
                                    RuntimeException caught =
                                            assertThrows(
                                                    RuntimeException.class,
                                                    () -> Fns.call_with_callback(cbSecond, 2L));
                                    assertSame(raisedSecond, caught);
                                }));
            }
            for (Future<?> f : futures) {
                f.get();
            }
        } finally {
            pool.shutdownNow();
        }
    }

    static void awaitReleased(Object value) throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(30);
        while (HostCalls.holds(value)) {
            assertTrue(System.nanoTime() < deadline, "the host value was never released");
            baml_sdk.baml.sys.Fns.collect_garbage();
            Thread.sleep(10);
        }
    }

    @Test
    @Timeout(value = 60, unit = TimeUnit.SECONDS)
    void test_host_callables_release_fires_on_drop_of_callable() throws InterruptedException {
        Function<Long, String> cb = x -> "seen:" + x;
        assertEquals("seen:1", Fns.call_with_callback(cb, 1L));
        awaitReleased(cb);
    }

    @Test
    @Timeout(value = 60, unit = TimeUnit.SECONDS)
    void test_host_callables_raised_exception_is_released_after_its_round_trip() throws InterruptedException {
        RuntimeException raised = new RuntimeException("released");
        Function<Long, String> cb = x -> {
            throw raised;
        };
        for (int i = 0; i < 8; i++) {
            RuntimeException caught =
                    assertThrows(RuntimeException.class, () -> Fns.propagate_throwing_callback(cb, 1L));
            assertSame(raised, caught);
        }
        awaitReleased(raised);
        awaitReleased(cb);
    }

    @Test
    void test_host_callables_lambda_round_trip() {
        String result = Fns.call_with_callback(x -> "lambda-" + x, 99L);
        assertEquals("lambda-99", result);
    }

    @Test
    void test_host_callables_async_callable_runs_to_completion() {
        String result =
                Fns.call_with_callback(
                        x -> CompletableFuture.supplyAsync(() -> "async-" + x).join(), 4L);
        assertEquals("async-4", result);
    }

    @Test
    void test_host_callables_async_callable_returning_future_is_awaited_by_bridge() {
        Function<Long, CompletableFuture<String>> asyncCb =
                x -> CompletableFuture.supplyAsync(() -> "async-future-" + x);
        @SuppressWarnings("unchecked")
        Function<Long, String> cb = (Function<Long, String>) (Function<Long, ?>) asyncCb;

        String result = Fns.call_with_callback(cb, 7L);
        assertEquals("async-future-7", result);
    }

    @Test
    void test_host_callables_async_callable_future_completing_exceptionally_round_trips_original() {
        RuntimeException raised = new RuntimeException("async-future-boom");
        Function<Long, CompletableFuture<String>> asyncCb =
                x -> CompletableFuture.failedFuture(raised);
        @SuppressWarnings("unchecked")
        Function<Long, String> cb = (Function<Long, String>) (Function<Long, ?>) asyncCb;

        RuntimeException caught =
                assertThrows(RuntimeException.class, () -> Fns.call_with_callback(cb, 1L));
        assertSame(raised, caught);
        assertEquals("async-future-boom", caught.getMessage());
    }

    @Test
    void test_host_callables_multiple_callable_keys_are_distinct() {
        long[] counterA = {0};
        long[] counterB = {0};

        Function<Long, String> cbA = x -> {
            counterA[0] += 1;
            return "a:" + x;
        };
        Function<Long, String> cbB = x -> {
            counterB[0] += 1;
            return "b:" + x;
        };

        assertEquals("a:1", Fns.call_with_callback(cbA, 1L));
        assertEquals("b:2", Fns.call_with_callback(cbB, 2L));
        assertEquals(1L, counterA[0]);
        assertEquals(1L, counterB[0]);
    }

    @Test
    void test_host_callables_class_callback_round_trips_pydantic_model() {
        Function<Person, String> cb = p -> p.name() + " is " + p.age();

        Person person = new Person("Ada", 37L);
        String result = Fns.call_with_class_callback(cb, person);
        assertEquals("Ada is 37", result);
    }

    @Test
    void test_host_callables_call_repeatedly_invokes_callback_n_times() {
        List<Long> invocations = new ArrayList<>();
        Function<Long, String> cb = x -> {
            invocations.add(x);
            return "item-" + x;
        };

        List<String> results = Fns.call_repeatedly(cb, 5L);
        assertEquals(List.of("item-0", "item-1", "item-2", "item-3", "item-4"), results);
        assertEquals(List.of(0L, 1L, 2L, 3L, 4L), invocations);
    }

    @Test
    void test_host_callables_call_repeatedly_with_zero_n_returns_empty_list() {
        List<Long> invocations = new ArrayList<>();
        Function<Long, String> cb = x -> {
            invocations.add(x);
            return "";
        };

        List<String> results = Fns.call_repeatedly(cb, 0L);
        assertEquals(List.of(), results);
        assertEquals(List.of(), invocations);
    }

    @Test
    void test_host_callables_call_with_throwing_in_baml_catches_host_callable_error() {
        Function<Long, String> cb = x -> {
            throw new RuntimeException("boom from host");
        };

        String result = Fns.call_with_throwing(cb, 1L);
        assertEquals("caught:RuntimeException", result);
    }

    private static final IntOptCallback optional_args_cb =
            (x, $opts) ->
                    x * 100
                            + ($opts.y() != null ? $opts.y() : 8) * 10
                            + ($opts.z() != null ? $opts.z() : 9);

    @Test
    void test_host_callables_optional_args_all_unset_apply_host_defaults() {
        assertEquals(
                List.of(589L),
                Fns.call_callback_with_optional_args_all_unset(optional_args_cb, 5L));
    }

    @Test
    void test_host_callables_optional_args_partially_set_deliver_by_name() {
        assertEquals(
                List.of(529L, 583L),
                Fns.call_callback_with_optional_args_partially_set(optional_args_cb, 5L));
    }

    @Test
    void test_host_callables_optional_args_all_set_deliver_both() {
        assertEquals(
                List.of(523L),
                Fns.call_callback_with_optional_args_all_set(optional_args_cb, 5L));
    }
}

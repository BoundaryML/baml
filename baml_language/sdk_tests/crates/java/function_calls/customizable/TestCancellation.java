import static org.junit.jupiter.api.Assertions.assertDoesNotThrow;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_sdk.BamlOptions;
import baml_sdk.baml.spawn.CancelToken;
import baml_bridge.BamlCancelledError;
import baml_bridge.BamlPanic;
import baml_sdk.baml.panics.Cancelled;
import baml_sdk.throws_test.Fns;
import java.util.Timer;
import java.util.TimerTask;
import java.util.concurrent.CancellationException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import org.junit.jupiter.api.Test;

class TestCancellation {

    private static final long MAX_CANCELLATION_MILLIS = 5000;

    private static void assertCancelledPanic(BamlPanic exc) {
        assertInstanceOf(Cancelled.class, exc.value());
    }

    private static void assertCancelledReason(BamlCancelledError reason) {
        assertInstanceOf(Cancelled.class, reason.value());
    }

    private static void assertFastCancellation(long startNanos) {
        double elapsedMillis = (System.nanoTime() - startNanos) / 1_000_000.0;
        assertTrue(
                elapsedMillis < MAX_CANCELLATION_MILLIS,
                "cancellation took " + elapsedMillis + "ms");
    }

    private static void sleepMillis(long millis) {
        try {
            Thread.sleep(millis);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new RuntimeException(e);
        }
    }

    @Test
    void test_cancellation_sync_call_returns_none() {
        assertDoesNotThrow(() -> Fns.SleepMs(1L));
    }

    @Test
    void test_cancellation_async_call_returns_none() {
        assertNull(Fns.SleepMs_async(1L).join());
    }

    @Test
    void test_cancellation_sync_cancel_via_call_context() {
        long start = System.nanoTime();
        CancelToken ctx = CancelToken.new$();
        Timer timer = new Timer();
        timer.schedule(
                new TimerTask() {
                    @Override
                    public void run() {
                        ctx.cancel();
                    }
                },
                50);

        try {
            BamlPanic exc =
                    assertThrows(BamlPanic.class, () -> Fns.SleepMs(60000L, BamlOptions.builder().cancel(ctx).build()));
            assertCancelledPanic(exc);
        } finally {
            timer.cancel();
        }

        assertFastCancellation(start);
    }

    @Test
    void test_cancellation_async_cancel_via_call_context() {
        long start = System.nanoTime();
        CancelToken ctx = CancelToken.new$();
        CompletableFuture<Void> future = Fns.SleepMs_async(60000L, BamlOptions.builder().cancel(ctx).build());

        sleepMillis(50);
        ctx.cancel();

        BamlCancelledError reason = assertThrows(BamlCancelledError.class, future::join);
        assertCancelledReason(reason);
        assertTrue(future.isCancelled());
        assertFastCancellation(start);
    }

    @Test
    void test_cancellation_async_cancel_via_task_cancel() {
        long start = System.nanoTime();
        CompletableFuture<Void> future = Fns.SleepMs_async(60000L);

        sleepMillis(50);
        future.cancel(true);

        assertThrows(CancellationException.class, future::join);
        assertFastCancellation(start);
    }

    @Test
    void test_cancellation_async_cancel_via_task_group_sibling() {
        long start = System.nanoTime();

        CompletableFuture<Void> sleep = Fns.SleepMs_async(60000L);
        CompletableFuture<Void> failSoon =
                CompletableFuture.runAsync(
                        () -> {
                            sleepMillis(50);
                            throw new RuntimeException("cancel siblings");
                        });
        failSoon.whenComplete(
                (v, ex) -> {
                    if (ex != null) {
                        sleep.cancel(true);
                    }
                });

        assertThrows(
                CompletionException.class,
                () -> CompletableFuture.allOf(sleep, failSoon).join());
        CompletionException sibEx = assertThrows(CompletionException.class, failSoon::join);
        assertInstanceOf(RuntimeException.class, sibEx.getCause());
        assertTrue(sleep.isCancelled());
        assertFastCancellation(start);
    }

    @Test
    void test_cancellation_async_cancel_via_asyncio_timeout() {
        long start = System.nanoTime();
        CompletableFuture<Void> future = Fns.SleepMs_async(60000L);

        try {
            assertThrows(TimeoutException.class, () -> future.get(50, TimeUnit.MILLISECONDS));
        } finally {
            future.cancel(true);
        }

        assertFastCancellation(start);
    }
}

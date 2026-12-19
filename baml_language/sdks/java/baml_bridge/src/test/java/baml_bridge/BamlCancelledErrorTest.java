package baml_bridge;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.List;
import java.util.concurrent.CancellationException;
import java.util.concurrent.CompletableFuture;
import org.junit.jupiter.api.Test;

class BamlCancelledErrorTest {

    @Test
    void isCancellationExceptionNotBamlError() {
        BamlCancelledError err =
                new BamlCancelledError("cancelled", List.of("frame"), "baml.panics.Cancelled");
        assertInstanceOf(CancellationException.class, err);
        assertInstanceOf(RuntimeException.class, err);
        assertFalse(BamlError.class.isInstance(err), "Design B drops the BamlError parentage");
        assertEquals("cancelled", err.value());
        assertEquals(List.of("frame"), err.baml_trace());
        assertEquals("baml.panics.Cancelled", err.class_name());
    }

    @Test
    void futureCompletedWithItReadsAsCancelled() {
        BamlCancelledError err =
                new BamlCancelledError("cancelled", List.of(), "baml.panics.Cancelled");
        CompletableFuture<Object> future = new CompletableFuture<>();
        future.completeExceptionally(err);

        assertTrue(future.isCancelled(), "a CancellationException completion reads as cancelled");
        CancellationException thrown = assertThrows(CancellationException.class, future::join);
        assertTrue(
                thrown == err || thrown.getCause() == err,
                "join() must surface the BamlCancelledError (directly or as cause)");
    }

    @Test
    void nullTraceBecomesEmptyList() {
        BamlCancelledError err = new BamlCancelledError(null, null, null);
        assertNotNull(err.baml_trace());
        assertTrue(err.baml_trace().isEmpty());
    }
}

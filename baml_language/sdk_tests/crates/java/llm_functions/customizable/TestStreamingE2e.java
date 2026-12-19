import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.BamlStream;
import baml_sdk.ai.stream.Done;
import baml_sdk.lorem.Fns;
import baml_sdk.lorem.StreamE2ECollectResult;
import baml_sdk.lorem.StreamingDoc;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;

@Timeout(value = 30, unit = TimeUnit.SECONDS)
class TestStreamingE2e {

    @Test
    void test_streaming_e2e_stream() throws Exception {
        try (ReplayHarness h = ReplayHarness.start("replay_extract_string")) {
            AtomicInteger events = new AtomicInteger();
            BamlStream<String> stream =
                    Fns.stream_e2e_extract_stream(
                            "ignored-by-replay-server",
                            opts -> opts.on_event(event -> events.incrementAndGet()));
            int results = 0;
            while (true) {
                Object v = stream.next();
                if (v instanceof Done) {
                    break;
                }
                results += 1;
                assertInstanceOf(String.class, v);
                assertTrue(results < 10_000, "stream.next() failed to terminate");
            }
            assertTrue(results >= 10, "expected stream.next() to yield at least 10 partials");
            assertTrue(events.get() > 0, "flat stream on_event callback was not invoked");
            assertInstanceOf(String.class, stream.get_final());
        }
    }

    @Test
    void test_streaming_e2e_stream_async() throws Exception {
        try (ReplayHarness h = ReplayHarness.start("replay_extract_string")) {
            BamlStream<String> stream =
                    Fns.stream_e2e_extract_stream_async("ignored-by-replay-server").join();
            int results = 0;
            while (true) {
                Object v = stream.next_async().join();
                if (v instanceof Done) {
                    break;
                }
                results += 1;
                assertInstanceOf(String.class, v);
                assertTrue(results < 10_000, "stream.next_async() failed to terminate");
            }
            assertTrue(results >= 10, "expected stream.next_async() to yield at least 10 partials");
            assertInstanceOf(String.class, stream.get_final_async().join());
        }
    }

    @Test
    void test_streaming_e2e_stream_collect_in_baml() throws Exception {
        try (ReplayHarness h = ReplayHarness.start("replay_extract_string")) {
            StreamE2ECollectResult result = Fns.stream_e2e_collect("ignored-by-replay-server");
            assertInstanceOf(StreamE2ECollectResult.class, result);
            assertTrue(result.next_calls().size() >= 10, "expected at least 10 collected partials");
            for (String item : result.next_calls()) {
                assertInstanceOf(String.class, item);
            }
            assertInstanceOf(String.class, result.final_call());
        }
    }

    @Test
    void test_streaming_e2e_stream_doc() throws Exception {
        try (ReplayHarness h = ReplayHarness.start("replay_extract_doc")) {
            BamlStream<StreamingDoc> stream =
                    Fns.stream_e2e_extract_doc_stream("ignored-by-replay-server");
            int results = 0;
            while (true) {
                Object v = stream.next();
                if (v instanceof Done) {
                    break;
                }
                results += 1;
                assertInstanceOf(StreamingDoc.class, v, "unexpected partial: " + v);
                assertTrue(results < 10_000, "stream.next() failed to terminate");
            }
            assertTrue(results >= 10, "expected stream.next() to yield at least 10 partials");
            assertInstanceOf(StreamingDoc.class, stream.get_final());
        }
    }

    @Test
    void test_streaming_e2e_stream_doc_async() throws Exception {
        try (ReplayHarness h = ReplayHarness.start("replay_extract_doc")) {
            BamlStream<StreamingDoc> stream =
                    Fns.stream_e2e_extract_doc_stream_async("ignored-by-replay-server").join();
            int results = 0;
            while (true) {
                Object v = stream.next_async().join();
                if (v instanceof Done) {
                    break;
                }
                results += 1;
                assertInstanceOf(StreamingDoc.class, v, "unexpected partial: " + v);
                assertTrue(results < 10_000, "stream.next_async() failed to terminate");
            }
            assertTrue(results >= 10, "expected stream.next_async() to yield at least 10 partials");
            assertInstanceOf(StreamingDoc.class, stream.get_final_async().join());
        }
    }

    @Test
    void test_streaming_e2e_stream_doc_collect_in_baml() throws Exception {
        try (ReplayHarness h = ReplayHarness.start("replay_extract_doc")) {
            Object result = Fns.stream_e2e_collect_doc("ignored-by-replay-server");
            assertInstanceOf(StreamingDoc.class, result);
        }
    }
}

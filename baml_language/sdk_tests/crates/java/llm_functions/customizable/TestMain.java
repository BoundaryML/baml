import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.BamlPrompt;
import baml_sdk.ipsum.Sentiment;
import baml_sdk.lorem.Resume;
import baml_sdk.lorem.StreamingDoc;
import baml_sdk.ai.PromptMessage;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.stream.Collectors;
import org.junit.jupiter.api.Test;

class TestMain {

    private static boolean hasMethod(Class<?> holder, String name) {
        for (Method m : holder.getMethods()) {
            if (m.getName().equals(name)) {
                return true;
            }
        }
        return false;
    }

    private static boolean classExists(String fqcn) {
        try {
            Class.forName(fqcn);
            return true;
        } catch (ClassNotFoundException e) {
            return false;
        }
    }

    private static Set<String> fieldNames(Class<?> c) {
        return Arrays.stream(c.getDeclaredFields())
                .filter(f -> !f.isSynthetic())
                .map(Field::getName)
                .collect(Collectors.toSet());
    }

    private static Map<String, String> lowerKeys(Map<String, String> headers) {
        Map<String, String> out = new LinkedHashMap<>();
        for (Map.Entry<String, String> e : headers.entrySet()) {
            out.put(e.getKey().toLowerCase(Locale.ROOT), e.getValue());
        }
        return out;
    }

    @Test
    void test_main_root_imports_cleanly() throws ClassNotFoundException {
        assertNotNull(Class.forName("baml_sdk.Baml", true, TestMain.class.getClassLoader()));
    }

    @Test
    void test_main_namespaces_reachable_via_explicit_import() {
        assertNotNull(Resume.class);
        assertNotNull(Sentiment.class);
    }

    @Test
    void test_main_lorem_resume_class_shape() {
        assertEquals(Set.of("name", "email"), fieldNames(Resume.class));
    }

    @Test
    void test_main_lorem_streaming_doc_class_shape() {
        assertEquals(Set.of("title", "body", "word_count"), fieldNames(StreamingDoc.class));
    }

    @Test
    void test_main_ipsum_sentiment_enum_shape() {
        assertTrue(Sentiment.class.isEnum());
        Set<String> names =
                Arrays.stream(Sentiment.values()).map(Enum::name).collect(Collectors.toSet());
        assertEquals(Set.of("POSITIVE", "NEGATIVE", "NEUTRAL"), names);
        assertEquals("POSITIVE", Sentiment.POSITIVE.name());
    }

    @Test
    void test_main_extract_resume_factory_bindings() {
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "ExtractResume"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "ExtractResume_async"));
    }

    @Test
    void test_main_extract_resume_operation_bindings() {
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "ExtractResume_spec"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "ExtractResume_spec_async"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "ExtractResume_stream"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "ExtractResume_stream_async"));
        for (String oldName :
                List.of(
                        "ExtractResume$spec",
                        "ExtractResume$stream",
                        "ExtractResume$render_prompt",
                        "ExtractResume$build_request",
                        "ExtractResume$parse")) {
            assertTrue(!hasMethod(baml_sdk.lorem.Fns.class, oldName), "legacy binding survived " + oldName);
        }
    }

    @Test
    void test_main_flat_stream_controls_live_on_the_stream_options() {
        assertTrue(hasMethod(baml_sdk.lorem.Fns.ExtractResume_stream$Opts.class, "client"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.ExtractResume_stream$Opts.class, "on_event"));
    }

    @Test
    void test_main_function_spec_prompt_is_portable_and_reusable() {
        BamlPrompt prompt = baml_sdk.lorem.Fns.ExtractResume_spec("Ada Lovelace").prompt();
        String firstText = prompt.text();
        String secondText = prompt.text();
        assertTrue(!firstText.isEmpty());
        assertEquals(firstText, secondText);

        List<PromptMessage> firstMessages = prompt.messages();
        List<PromptMessage> secondMessages = prompt.messages();
        assertTrue(!firstMessages.isEmpty());
        assertEquals(firstMessages, secondMessages);

        assertFalse(classExists("baml_sdk.ai.Prompt"));
    }

    @Test
    void test_main_streaming_extract_factory_bindings() {
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "StreamingExtract"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "StreamingExtract_async"));
    }

    @Test
    void test_main_streaming_extract_operation_bindings() {
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "StreamingExtract_spec"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "StreamingExtract_spec_async"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "StreamingExtract_stream"));
        assertTrue(hasMethod(baml_sdk.lorem.Fns.class, "StreamingExtract_stream_async"));
    }

    @Test
    void test_main_classify_sentiment_factory_bindings() {
        assertTrue(hasMethod(baml_sdk.ipsum.Fns.class, "ClassifySentiment"));
        assertTrue(hasMethod(baml_sdk.ipsum.Fns.class, "ClassifySentiment_async"));
    }

    @Test
    void test_main_replay_server_namespace_bindings() {
        for (String name :
                List.of(
                        "replay_serve_until_shutdown",
                        "replay_serve_until_shutdown_async",
                        "replay_serve_detached",
                        "replay_serve_detached_async")) {
            assertTrue(
                    hasMethod(baml_sdk.replay.Fns.class, name),
                    "missing replay-server binding " + name);
        }
    }

}

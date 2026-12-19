import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_sdk.docs.Doc;
import baml_sdk.docs.Note;
import baml_sdk.docs.Priority;
import baml_sdk.docs.Sentiment;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Set;
import java.util.stream.Collectors;
import org.junit.jupiter.api.Test;

class TestMain {

    private static String readSource(String file) throws IOException {
        return Files.readString(Path.of("baml_sdk", "docs", file));
    }

    private static String javadocOf(String source, String declSubstring) {
        int declIdx = source.indexOf(declSubstring);
        assertTrue(declIdx >= 0, "declaration not found: " + declSubstring);
        int open = source.lastIndexOf("/**", declIdx);
        assertTrue(open >= 0, "no Javadoc block precedes: " + declSubstring);
        int close = source.indexOf("*/", open);
        assertTrue(close > open, "unterminated Javadoc block before: " + declSubstring);

        String block = source.substring(open + 3, close);
        List<String> lines = new ArrayList<>();
        for (String raw : block.split("\n", -1)) {
            String s = raw.replaceFirst("^\\s*\\*", "");
            if (s.startsWith(" ")) {
                s = s.substring(1);
            }
            s = s.replaceAll("\\s+$", "");
            lines.add(s);
        }
        int start = 0;
        int end = lines.size();
        while (start < end && lines.get(start).isEmpty()) {
            start++;
        }
        while (end > start && lines.get(end - 1).isEmpty()) {
            end--;
        }
        return String.join("\n", lines.subList(start, end));
    }

    private static int countJavadocBlocks(String source) {
        int count = 0;
        int idx = source.indexOf("/**");
        while (idx >= 0) {
            count++;
            idx = source.indexOf("/**", idx + 3);
        }
        return count;
    }

    @Test
    void test_main_imports_symbols_reachable() {
        assertNotNull(Doc.class);
        assertNotNull(Note.class);
        assertNotNull(Priority.class);
        assertNotNull(Sentiment.class);
    }

    @Test
    void test_main_class_doc_summary_and_attributes_section() throws IOException {
        String src = readSource("Doc.java");
        String doc = javadocOf(src, "class Doc");
        String expected =
                "A document with a title and an optional body.\n"
                        + "\n"
                        + "Attributes:\n"
                        + "    title: Title shown in lists and search results.\n"
                        + "    body: Free-form body text.";
        assertEquals(expected, doc, "got:\n" + doc);
    }

    @Test
    void test_main_undocumented_field_listed_as_bare_name_under_attributes() throws IOException {
        String src = readSource("Note.java");
        String doc = javadocOf(src, "class Note");
        assertTrue(doc.startsWith("A multi-line summary.\nContinuation line"), "got:\n" + doc);
        assertTrue(doc.contains("\n\nAttributes:\n    id: Stable identifier"), "got:\n" + doc);
        assertTrue(doc.stripTrailing().endsWith("\n    text"), "got:\n" + doc);
    }

    @Test
    void test_main_enum_doc_summary_and_members_section() throws IOException {
        String src = readSource("Sentiment.java");
        String doc = javadocOf(src, "enum Sentiment");
        String expected =
                "Sentiment labels surfaced by the model.\n"
                        + "\n"
                        + "Members:\n"
                        + "    HAPPY: Smiling face.\n"
                        + "    SAD: Frowning face.\n"
                        + "    NEUTRAL";
        assertEquals(expected, doc, "got:\n" + doc);
    }

    @Test
    void test_main_enum_summary_only_omits_members_section()
            throws IOException {
        String src = readSource("Priority.java");
        String doc = javadocOf(src, "enum Priority");
        assertEquals(
                "Pin the \"summary only, no member rollup\" case: this enum has a\n"
                        + "class-level `///` but every variant is bare.",
                doc,
                "got:\n" + doc);
        assertFalse(doc.contains("Members:"), "Members: section leaked in:\n" + doc);
        Set<String> values =
                Arrays.stream(Priority.values()).map(Enum::name).collect(Collectors.toSet());
        assertEquals(Set.of("HIGH", "MEDIUM", "LOW"), values);
    }

    @Test
    void test_main_no_inline_field_or_variant_doc_artifacts() throws IOException {
        for (String file : List.of("Doc.java", "Note.java", "Sentiment.java", "Priority.java")) {
            String src = readSource(file);
            assertFalse(src.contains("// Title shown in lists"), src);
            assertFalse(src.contains("// Smiling face"), src);
            assertEquals(1, countJavadocBlocks(src), "unexpected Javadoc-block count in " + file);
        }
    }
}

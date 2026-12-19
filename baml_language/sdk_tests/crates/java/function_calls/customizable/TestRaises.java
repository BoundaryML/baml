import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_sdk.raises_test.DocLoader;
import baml_sdk.raises_test.Fns;
import baml_sdk.raises_test.ParseError;
import baml_sdk.raises_test.TimeoutError;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import org.junit.jupiter.api.Test;

class TestRaises {

    private static String source(String simpleName) throws IOException {
        Path path = Paths.get("baml_sdk", "raises_test", simpleName + ".java");
        return Files.readString(path);
    }

    private static String javadocFor(String src, String methodMarker) {
        int mIdx = src.indexOf(methodMarker);
        if (mIdx < 0) {
            return "";
        }
        int docStart = src.lastIndexOf("/**", mIdx);
        if (docStart < 0) {
            return "";
        }
        int docEnd = src.indexOf("*/", docStart);
        if (docEnd < 0 || docEnd > mIdx) {
            return "";
        }
        return src.substring(docStart, mIdx);
    }

    @Test
    void test_raises_imports_symbols_reachable() {
        assertNotNull(Fns.class);
        assertNotNull(DocLoader.class);
        assertNotNull(ParseError.class);
        assertNotNull(TimeoutError.class);
    }

    @Test
    void test_raises_union_throws_lists_all_names() throws IOException {
        String block = javadocFor(source("Fns"), "LoadDoc(");
        assertTrue(block.contains("@throws ParseError"), block);
        assertTrue(block.contains("@throws TimeoutError"), block);
    }

    @Test
    void test_raises_async_sibling_also_has_raises() throws IOException {
        String block = javadocFor(source("Fns"), "LoadDoc_async(");
        assertTrue(block.contains("@throws ParseError"), block);
        assertTrue(block.contains("@throws TimeoutError"), block);
    }

    @Test
    void test_raises_single_throws() throws IOException {
        String block = javadocFor(source("Fns"), "Reparse(");
        assertTrue(block.contains("@throws ParseError"), block);
    }

    @Test
    void test_raises_summary_precedes_raises_block() throws IOException {
        String block = javadocFor(source("Fns"), "LoadDoc(");
        int summaryAt = block.indexOf("Load a document from a path.");
        int throwsAt = block.indexOf("@throws");
        assertTrue(summaryAt >= 0, block);
        assertTrue(throwsAt >= 0, block);
        assertTrue(summaryAt < throwsAt, block);
    }

    @Test
    void test_raises_inferred_contract_without_clause_still_raises() throws IOException {
        String block = javadocFor(source("Fns"), "InferredThrow(");
        assertTrue(block.contains("@throws ParseError"), block);
    }

    @Test
    void test_raises_non_throwing_function_has_no_raises_block() throws IOException {
        String block = javadocFor(source("Fns"), "PureLen(");
        assertTrue(!block.contains("@throws"), block);
    }

    @Test
    void test_raises_method_raises_block_in_pyi() throws IOException {
        String src = source("DocLoader");

        String loadBlock = javadocFor(src, "load(");
        assertTrue(loadBlock.contains("@throws ParseError"), loadBlock);

        String createBlock = javadocFor(src, "create(");
        assertTrue(createBlock.contains("@throws TimeoutError"), createBlock);
    }
}

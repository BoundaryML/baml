import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import org.junit.jupiter.api.Test;

class TestStdlibEntrypoints {

    private static String generatedSdkFile(String relPath) throws IOException {
        Path path = Paths.get("baml_sdk", relPath);
        if (!Files.exists(path)) {
            return null;
        }
        return Files.readString(path);
    }

    @Test
    void test_stdlib_entrypoints_native_argv_callable_as_entry_point() {
        assertNotNull(baml_sdk.baml.sys.Fns.argv());
    }

    @Test
    void test_stdlib_entrypoints_sysop_fs_exists_callable_as_entry_point() {
        assertTrue(baml_sdk.baml.fs.Fns.exists("."));
    }

    @Test
    void test_stdlib_entrypoints_compiler_intrinsics_are_not_emitted_as_entry_points() throws IOException {
        String[][] forbidden = {
            {"vendor/log/Fns.java", "\"log.info\""},
            {"vendor/log/Fns.java", "\"log.debug\""},
            {"vendor/log/Fns.java", "\"log.warn\""},
            {"vendor/log/Fns.java", "\"log.error\""},
            {"vendor/log/Fns.java", "info("},
            {"vendor/log/Fns.java", "debug("},
            {"vendor/log/Fns.java", "warn("},
            {"vendor/log/Fns.java", "error("},
            {"baml/events/Fns.java", "\"baml.events.send\""},
            {"baml/events/Fns.java", "send("},
        };

        for (String[] entry : forbidden) {
            String contents = generatedSdkFile(entry[0]);
            assertTrue(contents == null || !contents.contains(entry[1]));
        }
    }
}

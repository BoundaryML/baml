package roundtrip_tests;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import baml_bridge.Union2;
import baml_sdk.baml.fs.File;
import baml_sdk.baml.fs.Fns;
import baml_sdk.baml.http.Response;
import baml_sdk.baml.media.Image;
import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import org.junit.jupiter.api.Test;

class TestHandles {

    private static final String PNG_B64 =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk"
                    + "+M8AAAQEAQB9eIv5AAAAAElFTkSuQmCC";

    @Test
    void test_handles_image_from_base64_roundtrips_payload() {
        Image img = Image.from_base64(PNG_B64, "image/png");
        assertEquals("image/png", img.mime_type());
    }

    private static final byte[] HTTP_BODY =
            "hello from localhost".getBytes(StandardCharsets.UTF_8);

    @Test
    void test_handles_http_get_response_fields_and_methods() throws IOException {
        HttpServer server = HttpServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
        server.createContext(
                "/",
                exchange -> {
                    exchange.getResponseHeaders().add("Content-Type", "text/plain");
                    exchange.sendResponseHeaders(200, HTTP_BODY.length);
                    try (OutputStream os = exchange.getResponseBody()) {
                        os.write(HTTP_BODY);
                    }
                });
        server.start();
        try {
            String url = "http://127.0.0.1:" + server.getAddress().getPort() + "/";
            Response resp = baml_sdk.baml.http.Fns.fetch(new Union2.Arm0<>(url));
            assertEquals(200L, resp.status_code());
            assertTrue(resp.ok());
            assertEquals(new String(HTTP_BODY, StandardCharsets.UTF_8), resp.text());
        } finally {
            server.stop(0);
        }
    }

    @Test
    void test_handles_open_file_returns_file_handle() throws IOException {
        Path dir = Files.createTempDirectory("baml-handles-test");
        Path path = dir.resolve("digits.txt");
        Files.writeString(path, "0123456789");
        try {
            File f = Fns.open(path.toString(), "r");
            f.close();
        } finally {
            Files.deleteIfExists(path);
            Files.deleteIfExists(dir);
        }
    }

    @Test
    void test_handles_file_cursor_state_persists_across_calls() throws IOException {
        Path dir = Files.createTempDirectory("baml-handles-test");
        Path path = dir.resolve("digits.txt");
        Files.writeString(path, "0123456789");
        File f = null;
        try {
            f = Fns.open(path.toString(), "r");

            assertEquals(3L, f.seek_from("current", 3L));
            assertEquals(6L, f.seek_from("current", 3L));

            assertEquals(0L, f.seek_from("start", 0L));
            assertEquals(2L, f.seek_from("current", 2L));

            assertEquals("23456789", f.text());

            f.close();
            f = null;
        } finally {
            if (f != null) {
                f.close();
            }
            Files.deleteIfExists(path);
            Files.deleteIfExists(dir);
        }
    }
}

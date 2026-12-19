import baml_bridge.BridgeEnv;
import java.io.IOException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

final class ReplayHarness implements AutoCloseable {

    private final String addr;
    private final Thread serverThread;
    private final Path addrFile;

    private ReplayHarness(String addr, Thread serverThread, Path addrFile) {
        this.addr = addr;
        this.serverThread = serverThread;
        this.addrFile = addrFile;
    }

    static Path recording_path(String name) {
        Path start = Path.of("").toAbsolutePath();
        for (Path p = start; p != null; p = p.getParent()) {
            Path fileName = p.getFileName();
            if (fileName != null && fileName.toString().equals("sdk_tests")) {
                Path rec =
                        p.resolve("fixtures")
                                .resolve("llm_functions")
                                .resolve("recordings")
                                .resolve(name + ".snap.sse");
                if (!Files.exists(rec)) {
                    throw new IllegalStateException("missing recording " + rec);
                }
                return rec;
            }
        }
        throw new IllegalStateException("could not locate the sdk_tests/ ancestor directory");
    }

    static ReplayHarness start(String recording) {
        Path rec = recording_path(recording);
        Path addrFile =
                Path.of(
                        System.getProperty("java.io.tmpdir"),
                        "baml_replay_"
                                + ProcessHandle.current().pid()
                                + "_"
                                + Thread.currentThread().getId()
                                + "_"
                                + recording);
        try {
            Files.deleteIfExists(addrFile);
        } catch (IOException ignored) {
        }

        List<Throwable> error = Collections.synchronizedList(new ArrayList<>());
        Thread thread =
                new Thread(
                        () -> {
                            try {
                                baml_sdk.replay.Fns.replay_serve_until_shutdown(
                                        rec.toString(), addrFile.toString());
                            } catch (Throwable t) {
                                error.add(t);
                            }
                        });
        thread.setDaemon(true);
        thread.start();

        String addr = null;
        long deadline = System.nanoTime() + Duration.ofSeconds(10).toNanos();
        while (System.nanoTime() < deadline) {
            if (!error.isEmpty()) {
                throw new RuntimeException("replay server thread failed", error.get(0));
            }
            try {
                if (Files.exists(addrFile)) {
                    String text = Files.readString(addrFile).strip();
                    if (!text.isEmpty()) {
                        addr = text;
                        break;
                    }
                }
            } catch (IOException ignored) {
            }
            try {
                Thread.sleep(20);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new RuntimeException(e);
            }
        }
        if (addr == null) {
            throw new RuntimeException("replay server did not bind within 10s");
        }

        BridgeEnv.set("BAML_REPLAY_BASE_URL", "http://" + addr);
        BridgeEnv.set("BAML_REPLAY_API_KEY", "replay-test-key");

        return new ReplayHarness(addr, thread, addrFile);
    }

    String address() {
        return addr;
    }

    @Override
    public void close() {
        try {
            HttpClient.newHttpClient()
                    .send(
                            HttpRequest.newBuilder(
                                            URI.create("http://" + addr + "/__replay__/shutdown"))
                                    .POST(HttpRequest.BodyPublishers.noBody())
                                    .timeout(Duration.ofSeconds(5))
                                    .build(),
                            HttpResponse.BodyHandlers.discarding());
        } catch (Exception ignored) {
        }
        try {
            serverThread.join(Duration.ofSeconds(10).toMillis());
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        try {
            Files.deleteIfExists(addrFile);
        } catch (IOException ignored) {
        }
        BridgeEnv.unset("BAML_REPLAY_BASE_URL");
        BridgeEnv.unset("BAML_REPLAY_API_KEY");
    }
}

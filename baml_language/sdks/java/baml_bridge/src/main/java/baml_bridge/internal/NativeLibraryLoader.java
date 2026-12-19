package baml_bridge.internal;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.util.Locale;

public final class NativeLibraryLoader {
    public static final String LIB_BASE_NAME = "bridge_java";

    private NativeLibraryLoader() {}

    public static void load(String propertyName, String envVarName) {
        String prop = System.getProperty(propertyName);
        if (prop != null && !prop.isEmpty()) {
            System.load(prop);
            return;
        }
        String env = System.getenv(envVarName);
        if (env != null && !env.isEmpty()) {
            System.load(env);
            return;
        }
        String resourcePath = nativeResourcePath();
        File extracted;
        try {
            extracted = extractResource(resourcePath, libFileName());
        } catch (IOException e) {
            throw new IllegalStateException(
                    "failed to extract the bundled bridge_java native library from classpath resource "
                            + resourcePath,
                    e);
        }
        if (extracted != null) {
            System.load(extracted.getAbsolutePath());
            return;
        }

        throw new IllegalStateException(
                "could not locate the bridge_java native library. Tried, in order:\n"
                        + "  (1) system property '" + propertyName + "' (unset or empty)\n"
                        + "  (2) environment variable '" + envVarName + "' (unset or empty)\n"
                        + "  (3) classpath resource '" + resourcePath + "' (not found)\n"
                        + "Fixes: for a dev build pass -D" + propertyName + "=<path to " + libFileName()
                        + "> (e.g. target/release/" + libFileName() + "), or add the matching per-platform "
                        + "native jar com.boundaryml.baml:baml-bridge:<version>:natives-" + platformDir()
                        + " to the classpath.");
    }

    public static File extractResource(String resourcePath, String targetFileName) throws IOException {
        try (InputStream in = NativeLibraryLoader.class.getResourceAsStream(resourcePath)) {
            if (in == null) {
                return null;
            }
            Path dir = Files.createTempDirectory("baml-bridge-native");
            dir.toFile().deleteOnExit();
            Path out = dir.resolve(targetFileName);
            Files.copy(in, out, StandardCopyOption.REPLACE_EXISTING);
            File file = out.toFile();
            file.deleteOnExit();
            return file;
        }
    }

    public static String nativeResourcePath() {
        return "/native/" + platformDir() + "/" + libFileName();
    }

    public static String platformDir() {
        return mapOs(System.getProperty("os.name")) + "-" + mapArch(System.getProperty("os.arch"));
    }

    public static String libFileName() {
        return System.mapLibraryName(LIB_BASE_NAME);
    }

    public static String mapOs(String osName) {
        String n = osName == null ? "" : osName.toLowerCase(Locale.ROOT);
        if (n.contains("mac") || n.contains("darwin") || n.contains("osx")) {
            return "macos";
        }
        if (n.contains("win")) {
            return "windows";
        }
        if (n.contains("linux") || n.contains("nix") || n.contains("nux")) {
            return "linux";
        }
        return n.replaceAll("[^a-z0-9]+", "");
    }

    public static String mapArch(String osArch) {
        String a = osArch == null ? "" : osArch.toLowerCase(Locale.ROOT);
        switch (a) {
            case "amd64":
            case "x86_64":
            case "x64":
                return "x86_64";
            case "aarch64":
            case "arm64":
                return "aarch64";
            default:
                return a.replaceAll("[^a-z0-9]+", "");
        }
    }
}

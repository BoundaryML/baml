package com.boundaryml.baml.gradle;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.stream.Collectors;
import org.gradle.testkit.runner.BuildResult;
import org.gradle.testkit.runner.GradleRunner;
import org.gradle.testkit.runner.TaskOutcome;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

class BamlPluginFunctionalTest {

    @TempDir Path projectDir;

    @Test
    void pluginAppliesAndRegistersGenerateTask() throws IOException {
        writeSettings("consumer");
        writeFile("build.gradle.kts", """
            plugins {
                id("com.boundaryml.baml")
            }
            """);

        BuildResult result = runner("tasks", "--group", "baml").build();

        assertTrue(
            result.getOutput().contains("generateBaml"),
            () -> "expected generateBaml to be registered; output was:\n" + result.getOutput());
    }

    @Test
    void generatesCompilesAndIsUpToDateOnRerun() throws IOException {
        writeSettings("consumer");
        writeFile("build.gradle.kts", """
            plugins {
                id("com.boundaryml.baml")
            }

            baml {
                manageDependencies.set(false)
            }
            """);
        writeFile("baml.toml", """
            [package]
            name = "consumer"

            [bridge.java_client]
            language = "java"
            destination = "."
            naming_convention = "preserve-case"
            """);
        writeFile("baml_src/main.baml", """
            function add(a: int, b: int) -> int {
              a + b
            }
            """);
        writeFile("src/main/java/consumer/App.java", """
            package consumer;

            public final class App {
                public static void main(String[] args) {
                    System.out.println(baml_sdk.Baml.hello());
                }
            }
            """);

        Map<String, String> env = envWithFakeBamlOnPath();

        BuildResult first = runner("classes", "--stacktrace")
            .withEnvironment(env)
            .build();

        assertEquals(
            TaskOutcome.SUCCESS,
            first.task(":generateBaml").getOutcome(),
            () -> "generateBaml should run first time; output:\n" + first.getOutput());

        assertTrue(
            buildFile("generated/sources/baml/java/main/baml_sdk/Baml.java").exists(),
            "generated Baml.java should exist");
        assertTrue(
            buildFile("classes/java/main/baml_sdk/Baml.class").exists(),
            "generated Baml.class should be compiled");
        assertTrue(
            buildFile("classes/java/main/consumer/App.class").exists(),
            "consumer App.class should be compiled against the generated SDK");
        assertTrue(
            buildFile("resources/main/baml_sdk/inlinedbaml.b64").exists(),
            "inlinedbaml.b64 should be packaged as a resource");

        BuildResult second = runner("classes", "--stacktrace")
            .withEnvironment(env)
            .build();

        assertEquals(
            TaskOutcome.UP_TO_DATE,
            second.task(":generateBaml").getOutcome(),
            () -> "generateBaml should be UP-TO-DATE on rerun; output:\n" + second.getOutput());
    }

    @Test
    void onlyWhatTheCliReadsRegenerates() throws IOException {
        writeConsumer("build.gradle.kts", "baml.toml", "");
        writeFile("baml_src/main.baml", "function one() -> int { 1 }\n");
        Map<String, String> env = envWithFakeBamlOnPath();

        assertGenerate(TaskOutcome.SUCCESS, env);
        assertGenerate(TaskOutcome.UP_TO_DATE, env);

        writeFile("baml_src/billing/fees.baml", "function two() -> int { 2 }\n");
        assertGenerate(TaskOutcome.SUCCESS, env);

        writeFile("notes.txt", "hello\n");
        writeFile("build/resources/main/baml_src/copy.baml", "function three() -> int { 3 }\n");
        assertGenerate(TaskOutcome.UP_TO_DATE, env);

        writeFile(".gitignore", "fees.baml\n");
        assertGenerate(TaskOutcome.SUCCESS, env);
        writeFile(".ignore", "fees.baml\n");
        assertGenerate(TaskOutcome.SUCCESS, env);
    }

    @Test
    void aChangeInTheWorkspaceRegenerates() throws IOException {
        writeConsumer(
            "build.gradle.kts",
            "desk/apps/bot/baml.toml",
            "srcDir.set(layout.projectDirectory.dir(\"desk/apps/bot\"))");
        writeFile("desk/baml.workspace.toml", "");
        writeFile("desk/apps/bot/baml_src/main.baml", "function one() -> int { 1 }\n");
        writeFile("desk/packages/auth/baml.toml", "[package]\nname = \"auth\"\n");
        writeFile("desk/packages/auth/baml_src/user.baml", "class User { id string }\n");
        Map<String, String> env = envWithFakeBamlOnPath();

        assertGenerate(TaskOutcome.SUCCESS, env);
        assertGenerate(TaskOutcome.UP_TO_DATE, env);

        writeFile("desk/packages/auth/baml_src/user.baml", "class User { id int }\n");
        assertGenerate(TaskOutcome.SUCCESS, env);

        writeFile("desk/baml.workspace.toml", "[dependencies]\n");
        assertGenerate(TaskOutcome.SUCCESS, env);
    }

    @Test
    void theToolchainOfThePackageFolderCounts() throws IOException {
        writeConsumer(
            "build.gradle.kts", "bot/baml.toml", "srcDir.set(layout.projectDirectory.dir(\"bot\"))");
        writeFile("bot/baml_src/main.baml", "function one() -> int { 1 }\n");
        writeFile("bot/selected-toolchain", "one\n");
        Map<String, String> env = envWithFakeBamlOnPath();

        assertGenerate(TaskOutcome.SUCCESS, env);
        assertGenerate(TaskOutcome.UP_TO_DATE, env);

        writeFile("bot/selected-toolchain", "two\n");
        assertGenerate(TaskOutcome.SUCCESS, env);
    }

    private void writeConsumer(String script, String manifest, String settings) throws IOException {
        writeSettings("consumer");
        writeFile(script, "plugins {\n    id(\"com.boundaryml.baml\")\n}\n"
            + "baml {\n    manageDependencies.set(false)\n    " + settings + "\n}\n");
        writeFile(manifest, """
            [package]
            name = "consumer"

            [bridge.java_client]
            language = "java"
            destination = "."
            naming_convention = "preserve-case"
            """);
    }

    private void assertGenerate(TaskOutcome expected, Map<String, String> env) {
        BuildResult result = runner("generateBaml", "--stacktrace").withEnvironment(env).build();
        assertEquals(
            expected,
            result.task(":generateBaml").getOutcome(),
            () -> "unexpected outcome; output:\n" + result.getOutput());
    }

    @Test
    void missingExecutableFailsTaskWithInstallHint() throws IOException {
        writeSettings("consumer");
        writeFile("build.gradle.kts", """
            plugins {
                id("com.boundaryml.baml")
            }

            baml {
                bamlExecutable.set("baml-does-not-exist-xyzzy")
            }
            """);
        writeFile("baml.toml", """
            [package]
            name = "consumer"

            [bridge.java_client]
            language = "java"
            destination = "."
            naming_convention = "preserve-case"
            """);
        writeFile("baml_src/main.baml", """
            function add(a: int, b: int) -> int {
              a + b
            }
            """);

        BuildResult result = runner("generateBaml").buildAndFail();

        assertEquals(
            TaskOutcome.FAILED,
            result.task(":generateBaml").getOutcome(),
            () -> "generateBaml should fail; output:\n" + result.getOutput());
        assertTrue(
            result.getOutput().contains("curl -fsSL https://pkg.boundaryml.com/install.sh"),
            () -> "failure should carry the install hint; output:\n" + result.getOutput());
    }

    @Test
    void generatedSourceRootIsBackedByGenerateBamlTask() throws IOException {
        writeSettings("consumer");
        writeFile("build.gradle.kts", """
            plugins {
                id("com.boundaryml.baml")
            }

            tasks.register("printBamlWiring") {
                val javaSrc = sourceSets["main"].java
                val genDir = layout.buildDirectory
                    .dir("generated/sources/baml/java/main").get().asFile
                doLast {
                    println("BAML_SRC_HAS_GENERATED=" + javaSrc.srcDirs.contains(genDir))
                    val depNames = javaSrc.buildDependencies.getDependencies(null)
                        .map { it.name }.toSortedSet()
                    println("BAML_SRC_TASK_BACKED=" + depNames.contains("generateBaml"))
                    println("BAML_SRC_BUILD_DEPS=" + depNames)
                }
            }
            """);

        BuildResult result = runner("printBamlWiring", "--stacktrace").build();

        assertEquals(
            TaskOutcome.SUCCESS,
            result.task(":printBamlWiring").getOutcome(),
            () -> "printBamlWiring should succeed; output:\n" + result.getOutput());
        assertTrue(
            result.getOutput().contains("BAML_SRC_HAS_GENERATED=true"),
            () -> "the generated dir should be a registered java source root; output:\n"
                + result.getOutput());
        assertTrue(
            result.getOutput().contains("BAML_SRC_TASK_BACKED=true"),
            () -> "the java source set should carry generateBaml as an inferred build "
                + "dependency (srcDir(taskProvider)) so IntelliJ generates on sync; output:\n"
                + result.getOutput());
    }

    @Test
    void defaultInjectsBridgeAndHostNativeJar() throws IOException {
        String out = runPrintBamlDeps("").getOutput();

        String version = BamlPlugin.pluginVersion();
        String host = BamlPlugin.detectPlatform();

        assertTrue(
            implDeps(out).contains("com.boundaryml:baml-bridge:" + version),
            () -> "expected implementation com.boundaryml:baml-bridge:" + version + "; output:\n" + out);
        assertEquals(
            List.of("natives-" + host),
            nativeClassifiers(out),
            () -> "expected exactly the host native classifier natives-" + host + "; output:\n" + out);
        assertFalse(
            out.contains("com.boundaryml:baml-bridge-kotlin"),
            () -> "a non-Kotlin consumer should not get baml-bridge-kotlin; output:\n" + out);
    }

    @Test
    void kotlinConsumerAlsoGetsBamlBridgeKotlin() throws IOException {
        writeSettings("consumer");
        writeFile("build.gradle.kts",
            "plugins {\n"
                + "    id(\"com.boundaryml.baml\")\n"
                + "    id(\"org.jetbrains.kotlin.jvm\") version \"1.9.25\"\n"
                + "}\n"
                + "\n"
                + PRINT_BAML_DEPS_TASK);

        String out = runner("printBamlDeps", "--stacktrace").build().getOutput();

        String version = BamlPlugin.pluginVersion();
        assertTrue(
            implDeps(out).contains("com.boundaryml:baml-bridge-kotlin:" + version),
            () -> "a Kotlin consumer should get baml-bridge-kotlin:" + version + "; output:\n" + out);
        assertTrue(
            implDeps(out).contains("com.boundaryml:baml-bridge:" + version),
            () -> "baml-bridge should still be injected for a Kotlin consumer; output:\n" + out);
    }

    @Test
    void explicitBamlBridgeKotlinSuppressesKotlinInjection() throws IOException {
        writeSettings("consumer");
        writeFile("build.gradle.kts",
            "plugins {\n"
                + "    id(\"com.boundaryml.baml\")\n"
                + "    id(\"org.jetbrains.kotlin.jvm\") version \"1.9.25\"\n"
                + "}\n"
                + "\n"
                + "dependencies {\n"
                + "    implementation(\"com.boundaryml:baml-bridge-kotlin:7.7.7-consumer-pin\")\n"
                + "}\n"
                + "\n"
                + PRINT_BAML_DEPS_TASK);

        String out = runner("printBamlDeps", "--stacktrace").build().getOutput();

        assertTrue(
            implDeps(out).contains("com.boundaryml:baml-bridge-kotlin:7.7.7-consumer-pin"),
            () -> "the consumer's explicit baml-bridge-kotlin should remain; output:\n" + out);
        assertFalse(
            implDeps(out).contains("com.boundaryml:baml-bridge-kotlin:" + BamlPlugin.pluginVersion()),
            () -> "the plugin must not inject its own baml-bridge-kotlin when one is explicit; output:\n"
                + out);
        assertTrue(
            implDeps(out).contains("com.boundaryml:baml-bridge:" + BamlPlugin.pluginVersion()),
            () -> "baml-bridge should still be injected; output:\n" + out);
    }

    @Test
    void nativePlatformsOverrideReplacesDetection() throws IOException {
        String out = runPrintBamlDeps("""
            baml {
                nativePlatforms.set(listOf("macos-aarch64", "windows-x86_64"))
            }
            """).getOutput();

        assertTrue(
            implDeps(out).contains("com.boundaryml:baml-bridge:" + BamlPlugin.pluginVersion()),
            () -> "baml-bridge implementation should still be injected; output:\n" + out);
        assertEquals(
            List.of("natives-macos-aarch64", "natives-windows-x86_64"),
            nativeClassifiers(out),
            () -> "explicit nativePlatforms should replace detection; output:\n" + out);
    }

    @Test
    void nativePlatformsAllExpandsToEveryKnownPlatform() throws IOException {
        String out = runPrintBamlDeps("""
            baml {
                nativePlatforms.set(listOf("all"))
            }
            """).getOutput();

        List<String> expected = BamlPlugin.ALL_PLATFORMS.stream()
            .map(p -> "natives-" + p)
            .collect(Collectors.toList());
        assertEquals(
            expected,
            nativeClassifiers(out),
            () -> "nativePlatforms=[\"all\"] should add every known platform; output:\n" + out);
    }

    @Test
    void manageDependenciesFalseInjectsNothing() throws IOException {
        String out = runPrintBamlDeps("""
            baml {
                manageDependencies.set(false)
            }
            """).getOutput();

        assertFalse(
            out.contains("com.boundaryml:baml-bridge"),
            () -> "manageDependencies=false should inject no baml-bridge dependency; output:\n" + out);
        assertTrue(
            nativeClassifiers(out).isEmpty(),
            () -> "manageDependencies=false should inject no native jar; output:\n" + out);
    }

    @Test
    void preExistingBridgeDependencySuppressesInjection() throws IOException {
        String out = runPrintBamlDeps("""
            dependencies {
                implementation("com.boundaryml:baml-bridge:9.9.9-consumer-pin")
            }
            """).getOutput();

        assertTrue(
            implDeps(out).contains("com.boundaryml:baml-bridge:9.9.9-consumer-pin"),
            () -> "the consumer's explicit baml-bridge should remain; output:\n" + out);
        assertFalse(
            implDeps(out).contains("com.boundaryml:baml-bridge:" + BamlPlugin.pluginVersion()),
            () -> "the plugin must not inject its own baml-bridge when one is explicit; output:\n" + out);
        assertTrue(
            nativeClassifiers(out).isEmpty(),
            () -> "no native jar should be injected when baml-bridge is explicit; output:\n" + out);
    }

    private BuildResult runPrintBamlDeps(String extraBuildScript) throws IOException {
        writeSettings("consumer");
        writeFile("build.gradle.kts",
            "plugins {\n"
                + "    id(\"com.boundaryml.baml\")\n"
                + "}\n"
                + "\n"
                + extraBuildScript
                + "\n"
                + PRINT_BAML_DEPS_TASK);
        return runner("printBamlDeps", "--stacktrace").build();
    }

    private static List<String> implDeps(String output) {
        return output.lines()
            .filter(l -> l.startsWith("IMPL="))
            .map(l -> l.substring("IMPL=".length()))
            .collect(Collectors.toList());
    }

    private static List<String> nativeClassifiers(String output) {
        return output.lines()
            .filter(l -> l.startsWith("RUNTIME="))
            .map(l -> l.substring(l.indexOf('|') + 1))
            .filter(c -> !c.isEmpty())
            .collect(Collectors.toList());
    }

    private GradleRunner runner(String... args) {
        return GradleRunner.create()
            .withProjectDir(projectDir.toFile())
            .withPluginClasspath()
            .withArguments(args);
    }

    private void writeSettings(String rootName) throws IOException {
        writeFile("settings.gradle.kts", "rootProject.name = \"" + rootName + "\"\n");
    }

    private void writeFile(String relativePath, String content) throws IOException {
        Path target = projectDir.resolve(relativePath);
        Files.createDirectories(target.getParent());
        Files.writeString(target, content, StandardCharsets.UTF_8);
    }

    private File buildFile(String relativePath) {
        return projectDir.resolve("build").resolve(relativePath).toFile();
    }

    private Map<String, String> envWithFakeBamlOnPath() throws IOException {
        Path binDir = projectDir.resolve("fake-bin");
        Files.createDirectories(binDir);
        Path script = binDir.resolve("baml");
        Files.writeString(script, FAKE_BAML_SCRIPT, StandardCharsets.UTF_8);
        assertTrue(script.toFile().setExecutable(true), "fake baml should be executable");

        Map<String, String> env = new HashMap<>(System.getenv());
        String existingPath = env.getOrDefault("PATH", "");
        env.put("PATH", binDir.toAbsolutePath() + File.pathSeparator + existingPath);
        return env;
    }

    private static final String FAKE_BAML_SCRIPT =
        "#!/usr/bin/env bash\n"
        + "set -euo pipefail\n"
        + "\n"
        + "if [ \"${1:-}\" = \"--version\" ]; then\n"
        + "  echo \"baml 0.0.0-testfixture $(cat selected-toolchain 2>/dev/null || true)\"\n"
        + "  exit 0\n"
        + "fi\n"
        + "\n"
        + "# Expected: bridge build --project-dir <dir> --destination <outdir> [...]\n"
        + "OUT=\"\"\n"
        + "while [ \"$#\" -gt 0 ]; do\n"
        + "  case \"$1\" in\n"
        + "    -o|--output|--destination)\n"
        + "      OUT=\"${2:-}\"\n"
        + "      shift 2\n"
        + "      ;;\n"
        + "    *)\n"
        + "      shift\n"
        + "      ;;\n"
        + "  esac\n"
        + "done\n"
        + "\n"
        + "if [ -z \"$OUT\" ]; then\n"
        + "  echo \"fake baml: no -o argument\" >&2\n"
        + "  exit 1\n"
        + "fi\n"
        + "\n"
        + "mkdir -p \"$OUT\"\n"
        + "\n"
        + "cat > \"$OUT/Baml.java\" <<'JAVA'\n"
        + "package baml_sdk;\n"
        + "\n"
        + "/** Minimal fake of the generated runtime anchor (test fixture). */\n"
        + "public final class Baml {\n"
        + "    private Baml() {}\n"
        + "\n"
        + "    public static String hello() {\n"
        + "        return \"hello from generated baml_sdk\";\n"
        + "    }\n"
        + "}\n"
        + "JAVA\n"
        + "\n"
        + "printf '%s\\n' 'ZmFrZS1iYW1sLWJ5dGVjb2Rl' > \"$OUT/inlinedbaml.b64\"\n";

    private static final String PRINT_BAML_DEPS_TASK =
        "tasks.register(\"printBamlDeps\") {\n"
        + "    doLast {\n"
        + "        configurations.getByName(\"implementation\").dependencies.forEach { d ->\n"
        + "            println(\"IMPL=\" + d.group + \":\" + d.name + \":\" + d.version)\n"
        + "        }\n"
        + "        configurations.getByName(\"runtimeOnly\").dependencies.forEach { d ->\n"
        + "            val classifier = (d as? org.gradle.api.artifacts.ModuleDependency)\n"
        + "                ?.artifacts?.joinToString(\",\") { it.classifier ?: \"\" } ?: \"\"\n"
        + "            println(\"RUNTIME=\" + d.group + \":\" + d.name + \":\" + d.version + \"|\" + classifier)\n"
        + "        }\n"
        + "    }\n"
        + "}\n";
}

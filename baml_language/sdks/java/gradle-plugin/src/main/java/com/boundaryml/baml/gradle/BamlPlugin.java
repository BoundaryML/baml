package com.boundaryml.baml.gradle;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Properties;
import java.util.Set;
import java.util.concurrent.TimeUnit;
import org.gradle.api.Plugin;
import org.gradle.api.Project;
import org.gradle.api.artifacts.Configuration;
import org.gradle.api.artifacts.Dependency;
import org.gradle.api.artifacts.dsl.DependencyHandler;
import org.gradle.api.file.Directory;
import org.gradle.api.file.FileTree;
import org.gradle.api.plugins.JavaPlugin;
import org.gradle.api.plugins.JavaPluginExtension;
import org.gradle.api.provider.Provider;
import org.gradle.api.provider.ProviderFactory;
import org.gradle.api.tasks.SourceSet;
import org.gradle.api.tasks.TaskProvider;
import org.gradle.language.jvm.tasks.ProcessResources;

public class BamlPlugin implements Plugin<Project> {

    private static final String BAML_SRC_DIR = "baml_src";

    private static final String EXTENSION_NAME = "baml";
    private static final String TASK_NAME = "generateBaml";
    private static final String OUTPUT_DIR = "generated/sources/baml/java/main";

    static final String BRIDGE_GROUP = "com.boundaryml";
    static final String BRIDGE_ARTIFACT = "baml-bridge";

    static final String KOTLIN_ARTIFACT = "baml-bridge-kotlin";

    static final String KOTLIN_JVM_PLUGIN_ID = "org.jetbrains.kotlin.jvm";

    static final List<String> ALL_PLATFORMS = List.of(
        "linux-x86_64",
        "linux-aarch64",
        "macos-x86_64",
        "macos-aarch64",
        "windows-x86_64",
        "windows-aarch64");

    @Override
    public void apply(Project project) {
        project.getPluginManager().apply(JavaPlugin.class);

        BamlExtension extension = project.getExtensions().create(EXTENSION_NAME, BamlExtension.class);
        extension.getSrcDir().convention(project.getLayout().getProjectDirectory());
        extension.getBamlExecutable().convention("baml");
        extension.getOutputType().convention("java");
        extension.getManageDependencies().convention(true);

        ProviderFactory providers = project.getProviders();
        Provider<String> executable = extension.getBamlExecutable();
        File projectDir = project.getProjectDir();

        TaskProvider<GenerateBamlTask> generateBaml = project.getTasks().register(
            TASK_NAME, GenerateBamlTask.class, task -> {
                task.setGroup("baml");
                task.setDescription(
                    "Generates the typed BAML Java SDK from baml_src/ into "
                        + "build/" + OUTPUT_DIR + ".");
                task.getBamlExecutable().set(executable);
                task.getBamlVersion().set(
                    providers.provider(() -> resolveVersion(
                        executable.get(), projectDir, extension.getSrcDir().get().getAsFile())));
                task.getSrcDir().set(extension.getSrcDir());
                task.getBamlToml().set(extension.getSrcDir().file("baml.toml"));
                task.getBamlSources().from(
                    extension.getSrcDir().map(dir -> {
                        File packageDir = dir.getAsFile();
                        return project.files(
                            bamlFiles(project, packageDir), ignoreFiles(packageDir));
                    }));
                task.getOutputDir().set(
                    project.getLayout().getBuildDirectory().dir(OUTPUT_DIR));
            });

        Provider<Directory> outputDir = generateBaml.flatMap(GenerateBamlTask::getOutputDir);

        JavaPluginExtension java = project.getExtensions().getByType(JavaPluginExtension.class);
        SourceSet main = java.getSourceSets().getByName(SourceSet.MAIN_SOURCE_SET_NAME);

        main.getJava().srcDir(generateBaml);

        project.getTasks().named(
            main.getProcessResourcesTaskName(), ProcessResources.class, task -> {
                task.dependsOn(generateBaml);
                task.from(outputDir, spec -> spec.include("baml_sdk/**/*.b64"));
            });

        project.getTasks().named(main.getCompileJavaTaskName())
            .configure(task -> task.dependsOn(generateBaml));

        project.afterEvaluate(p -> manageDependencies(p, extension));
    }

    private static FileTree bamlFiles(Project project, File packageDir) {
        File top = workspaceOf(packageDir);
        return project.fileTree(top == null ? packageDir : top, tree -> {
            tree.include(
                "**/" + BAML_SRC_DIR + "/**", "**/baml.toml", "**/baml.workspace.toml", "**/.ignore");
            tree.exclude("**/.*/**/*");
            Path root = tree.getDir().toPath().toAbsolutePath().normalize();
            Path build = project.getLayout().getBuildDirectory().get().getAsFile()
                .toPath().toAbsolutePath().normalize();
            if (build.startsWith(root) && !build.equals(root)) {
                tree.exclude(
                    root.relativize(build).toString().replace(File.separatorChar, '/') + "/**");
            }
        });
    }

    private static List<File> ignoreFiles(File packageDir) {
        List<File> files = new ArrayList<>();
        for (File at = packageDir.getAbsoluteFile(); at != null; at = at.getParentFile()) {
            files.add(new File(at, ".ignore"));
            files.add(new File(at, ".gitignore"));
        }
        return files;
    }

    private static File workspaceOf(File dir) {
        for (File at = dir.getAbsoluteFile(); at != null; at = at.getParentFile()) {
            if (new File(at, "baml.workspace.toml").isFile()) {
                return at;
            }
        }
        return null;
    }

    private static void manageDependencies(Project project, BamlExtension extension) {
        if (!extension.getManageDependencies().getOrElse(true)) {
            project.getLogger().info(
                "baml: manageDependencies = false; not injecting the baml-bridge runtime "
                    + "(you own the com.boundaryml:baml-bridge dependencies).");
            return;
        }
        if (hasExplicitBridgeDependency(project)) {
            project.getLogger().info(
                "baml: found an explicit com.boundaryml:baml-bridge dependency; deferring to it "
                    + "and not injecting the managed runtime.");
            return;
        }

        String version = pluginVersion();
        DependencyHandler dependencies = project.getDependencies();

        dependencies.add(
            JavaPlugin.IMPLEMENTATION_CONFIGURATION_NAME,
            BRIDGE_GROUP + ":" + BRIDGE_ARTIFACT + ":" + version);

        for (String platform : resolveNativePlatforms(extension)) {
            dependencies.add(
                JavaPlugin.RUNTIME_ONLY_CONFIGURATION_NAME,
                BRIDGE_GROUP + ":" + BRIDGE_ARTIFACT + ":" + version + ":natives-" + platform);
        }

        if (project.getPluginManager().hasPlugin(KOTLIN_JVM_PLUGIN_ID)
            && !hasExplicitDependency(project, KOTLIN_ARTIFACT)) {
            dependencies.add(
                JavaPlugin.IMPLEMENTATION_CONFIGURATION_NAME,
                BRIDGE_GROUP + ":" + KOTLIN_ARTIFACT + ":" + version);
        }
    }

    static List<String> resolveNativePlatforms(BamlExtension extension) {
        List<String> configured = extension.getNativePlatforms().getOrElse(List.of());
        if (configured.isEmpty()) {
            return List.of(detectPlatform());
        }
        boolean requestedAll = configured.stream()
            .anyMatch(p -> "all".equalsIgnoreCase(p == null ? "" : p.trim()));
        if (requestedAll) {
            return ALL_PLATFORMS;
        }
        Set<String> ordered = new LinkedHashSet<>();
        for (String p : configured) {
            if (p != null && !p.trim().isEmpty()) {
                ordered.add(p.trim());
            }
        }
        return new ArrayList<>(ordered);
    }

    private static boolean hasExplicitBridgeDependency(Project project) {
        return hasExplicitDependency(project, BRIDGE_ARTIFACT);
    }

    private static boolean hasExplicitDependency(Project project, String artifact) {
        for (Configuration configuration : project.getConfigurations()) {
            for (Dependency dependency : configuration.getDependencies()) {
                if (BRIDGE_GROUP.equals(dependency.getGroup())
                    && artifact.equals(dependency.getName())) {
                    return true;
                }
            }
        }
        return false;
    }

    private static final String VERSION_RESOURCE = "baml-plugin.properties";
    private static final String FALLBACK_VERSION = "0.0.0-dev";

    static String pluginVersion() {
        try (InputStream in = BamlPlugin.class.getResourceAsStream(VERSION_RESOURCE)) {
            if (in != null) {
                Properties props = new Properties();
                props.load(in);
                String version = props.getProperty("version");
                if (version != null && !version.isBlank()) {
                    return version.trim();
                }
            }
        } catch (IOException ignored) {
        }
        Package pkg = BamlPlugin.class.getPackage();
        String implVersion = pkg == null ? null : pkg.getImplementationVersion();
        if (implVersion != null && !implVersion.isBlank()) {
            return implVersion.trim();
        }
        return FALLBACK_VERSION;
    }

    static String detectPlatform() {
        return mapOs(System.getProperty("os.name")) + "-" + mapArch(System.getProperty("os.arch"));
    }

    static String mapOs(String osName) {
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

    static String mapArch(String osArch) {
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

    static String resolveVersion(String executable, File projectDir, File packageDir) {
        String command = executable.contains(File.separator) && !new File(executable).isAbsolute()
            ? new File(projectDir, executable).getPath()
            : executable;
        try {
            Process process = new ProcessBuilder(command, "--version")
                .directory(packageDir.isDirectory() ? packageDir : projectDir)
                .redirectError(ProcessBuilder.Redirect.DISCARD)
                .start();
            byte[] stdout;
            try (var in = process.getInputStream()) {
                stdout = in.readAllBytes();
            }
            if (!process.waitFor(60, TimeUnit.SECONDS)) {
                process.destroyForcibly();
                return "";
            }
            if (process.exitValue() != 0) {
                return "";
            }
            return new String(stdout, StandardCharsets.UTF_8).trim();
        } catch (Exception e) {
            return "";
        }
    }
}

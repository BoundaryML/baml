package com.boundaryml.baml.gradle;

import java.io.File;
import javax.inject.Inject;
import org.gradle.api.DefaultTask;
import org.gradle.api.GradleException;
import org.gradle.api.file.ConfigurableFileCollection;
import org.gradle.api.file.DirectoryProperty;
import org.gradle.api.file.FileSystemOperations;
import org.gradle.api.file.RegularFileProperty;
import org.gradle.api.provider.Property;
import org.gradle.api.tasks.CacheableTask;
import org.gradle.api.tasks.Input;
import org.gradle.api.tasks.InputFile;
import org.gradle.api.tasks.InputFiles;
import org.gradle.api.tasks.Internal;
import org.gradle.api.tasks.OutputDirectory;
import org.gradle.api.tasks.PathSensitive;
import org.gradle.api.tasks.PathSensitivity;
import org.gradle.api.tasks.TaskAction;
import org.gradle.process.ExecOperations;

@CacheableTask
public abstract class GenerateBamlTask extends DefaultTask {

    @Internal
    public abstract Property<String> getBamlExecutable();

    @Internal
    public abstract DirectoryProperty getSrcDir();

    @InputFile
    @PathSensitive(PathSensitivity.RELATIVE)
    public abstract RegularFileProperty getBamlToml();

    @InputFiles
    @PathSensitive(PathSensitivity.RELATIVE)
    public abstract ConfigurableFileCollection getBamlSources();

    @Input
    public abstract Property<String> getBamlVersion();

    @OutputDirectory
    public abstract DirectoryProperty getOutputDir();

    @Inject
    public abstract ExecOperations getExecOperations();

    @Inject
    public abstract FileSystemOperations getFileSystemOperations();

    @TaskAction
    public void generate() {
        String executable = getBamlExecutable().get();

        String version = getBamlVersion().getOrElse("");
        if (version.isBlank()) {
            throw new GradleException(missingExecutableMessage(executable));
        }

        String resolvedExecutable = executable;
        if (!isPathQualified(executable)) {
            File onPath = findOnPath(executable);
            if (onPath == null) {
                throw new GradleException(missingExecutableMessage(executable));
            }
            resolvedExecutable = onPath.getAbsolutePath();
        }
        final String executablePath = resolvedExecutable;

        File outputRoot = getOutputDir().get().getAsFile();

        getFileSystemOperations().delete(spec -> spec.delete(outputRoot));

        File sdkDir = new File(outputRoot, "baml_sdk");
        //noinspection ResultOfMethodCallIgnored
        sdkDir.mkdirs();

        File from = getSrcDir().get().getAsFile();

        getExecOperations().exec(spec -> {
            spec.setExecutable(executablePath);
            spec.args(
                "bridge",
                "build",
                "--project-dir", from.getAbsolutePath(),
                "--destination", sdkDir.getAbsolutePath());
        });
    }

    private static boolean isPathQualified(String executable) {
        return new File(executable).isAbsolute() || executable.contains(File.separator);
    }

    private static File findOnPath(String executable) {
        String path = System.getenv("PATH");
        if (path == null) {
            return null;
        }
        for (String dir : path.split(File.pathSeparator)) {
            if (dir.isEmpty()) {
                continue;
            }
            File candidate = new File(dir, executable);
            if (candidate.isFile() && candidate.canExecute()) {
                return candidate;
            }
        }
        return null;
    }

    private static String missingExecutableMessage(String executable) {
        return "BAML executable '" + executable + "' was not found (or failed to run).\n"
            + "\n"
            + "Install the BAML CLI, e.g.:\n"
            + "    curl -fsSL https://pkg.boundaryml.com/install.sh | sh\n"
            + "\n"
            + "(see scripts/install.sh), then re-run the build. Alternatively set the\n"
            + "executable explicitly in your build script:\n"
            + "\n"
            + "    baml {\n"
            + "        bamlExecutable.set(\"/absolute/path/to/baml\")\n"
            + "    }\n"
            + "\n"
            + "or add the `baml` binary to your PATH.";
    }
}

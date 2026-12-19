# BAML Gradle plugin (`com.boundaryml.baml`)

Generate the typed BAML Java SDK from `baml_src/` at build time. The plugin
registers a cacheable `generateBaml` task that runs the installed `baml` CLI,
writes generated sources into `build/generated/sources/baml/java/main`, wires
them into the `main` source set, and manages the matching `baml-bridge` runtime
dependencies. Generation is incremental (`UP-TO-DATE` when inputs and the CLI
version have not changed) so generated code does not need to be checked into
version control.

## Apply

In `build.gradle.kts`:

```kotlin
plugins {
    id("com.boundaryml.baml") version "0.15.0-nightly.1"
}

repositories {
    mavenCentral()
}
```

Ensure your project has a `baml.toml` with a Java bridge entry (for example):

```toml
[package]
name = "my_app"

[bridge.java_client]
language = "java"
destination = "."
naming_convention = "preserve-case"
```

Applying the plugin:

- applies the `java` plugin automatically;
- injects `implementation("com.boundaryml:baml-bridge:<pluginVersion>")` at the
  plugin's own version (the plugin, `baml-bridge`, and `baml-bridge-kotlin`
  publish from the same release pipeline at the same version);
- injects `runtimeOnly("com.boundaryml:baml-bridge:<pluginVersion>:natives-<platform>")`
  for the build machine's OS/architecture, detected from `os.name` and
  `os.arch`;
- if `org.jetbrains.kotlin.jvm` is also applied, injects
  `implementation("com.boundaryml:baml-bridge-kotlin:<pluginVersion>")`
  (unless you already declare an explicit `baml-bridge-kotlin` dependency).

Build as usual:

```sh
gradle build          # runs generateBaml before compileJava and processResources
```

Nightly builds publish to Maven Central rather than the Gradle Plugin Portal.
To resolve the plugin from Maven Central as well as the Portal, configure
`pluginManagement` in `settings.gradle.kts`:

```kotlin
pluginManagement {
    repositories {
        gradlePluginPortal()
        mavenCentral()
    }
}
```

## Configuration

The optional `baml { ... }` extension exposes:

| Option               | Type                   | Default                 | Meaning                                                                                                                                     |
| -------------------- | ---------------------- | ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `srcDir`             | `DirectoryProperty`    | `layout.projectDirectory` | Directory containing `baml.toml` and `baml_src/`; passed to the CLI via `--project-dir`.                                                    |
| `bamlExecutable`     | `Property<String>`     | `"baml"`                | CLI binary to invoke: a bare name resolved on `PATH`, a project-relative path, or an absolute path.                                         |
| `outputType`         | `Property<String>`     | `"java"`                | Informational only. Actual bridge configuration lives in `baml.toml` under `[bridge.<name>]`.                                               |
| `nativePlatforms`    | `ListProperty<String>` | *(empty → detect host)* | Native jar classifiers to add. Empty auto-detects the host; an explicit list replaces detection; `["all"]` adds every standard platform.     |
| `manageDependencies` | `Property<Boolean>`    | `true`                  | Whether the plugin auto-injects `baml-bridge`, native jars, and (when Kotlin JVM is applied) `baml-bridge-kotlin`. Set `false` to opt out. |

Example:

```kotlin
baml {
    srcDir.set(layout.projectDirectory)
    bamlExecutable.set("baml")

    // Cross-platform artifact: include every standard platform's native jar.
    // The runtime loader selects the matching library by OS/arch at runtime.
    nativePlatforms.set(listOf("all"))
    // Or list specific platforms: listOf("linux-x86_64", "macos-aarch64")
}
```

Standard `nativePlatforms` classifiers (expanded by `["all"]`):
`linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64`,
`windows-x86_64`, `windows-aarch64`. Experimental musl classifiers (e.g.
`linux-x86_64-musl`, `linux-aarch64-musl`) are not auto-detected and are not
included in `"all"`; list them explicitly when targeting Alpine/musl.

### Opting out of dependency management

- **Explicit `baml-bridge` dependency**: if any configuration already declares
  `com.boundaryml:baml-bridge`, the plugin logs at `info` and skips all
  managed dependency injection (`baml-bridge`, native jars, and
  `baml-bridge-kotlin`).
- **Explicit `baml-bridge-kotlin` dependency**: if `baml-bridge` is still
  managed by the plugin but you declare `com.boundaryml:baml-bridge-kotlin`
  yourself, the plugin keeps your Kotlin bridge declaration and still manages
  `baml-bridge` and the native jars.
- **Full manual control**: set `manageDependencies.set(false)` and declare all
  runtime dependencies yourself:

```kotlin
baml {
    manageDependencies.set(false)
}

dependencies {
    implementation("com.boundaryml:baml-bridge:0.15.0-nightly.1")
    runtimeOnly("com.boundaryml:baml-bridge:0.15.0-nightly.1:natives-linux-x86_64")
}
```

## What `generateBaml` does

`generateBaml` (task group `baml`, `@CacheableTask`):

- **Inputs**:
  - `srcDir/baml.toml` (`@InputFile`, relative path sensitivity);
  - `bamlSources` (`@InputFiles`, relative path sensitivity): `**/baml_src/**`,
    `**/baml.toml`, `**/baml.workspace.toml`, and `**/.ignore` (excluding hidden
    directories and the Gradle build directory) rooted at the nearest ancestor
    containing `baml.workspace.toml` if the package is part of a BAML workspace,
    or `srcDir` otherwise, plus `.ignore` and `.gitignore` in `srcDir` and its
    ancestor directories;
  - `bamlVersion` (`@Input`): stdout of `<bamlExecutable> --version` executed in
    `srcDir` (falling back to the Gradle project directory).
  - Changes outside the tracked tree (for example, external path dependencies
    outside the workspace or `.gitignore` files outside `srcDir` and its
    ancestors) are not tracked automatically; run `gradle generateBaml --rerun`
    after modifying those.
- **Output**: `build/generated/sources/baml/java/main`. Before running codegen,
  the task deletes this directory so renamed or deleted BAML types do not leave
  stale `.java` files behind, then runs:
  ```sh
  baml bridge build --project-dir <srcDir> --destination <outputDir>/baml_sdk
  ```
  Generated sources declare `package baml_sdk.*`, so `<outputDir>` is the Java
  source root.
- **Wiring**:
  - registers `generateBaml` on `sourceSets.main.java` (`srcDir(generateBaml)`),
    so `compileJava`, other source-consuming tasks, and IDE sync infer the task
    dependency;
  - configures `processResources` to depend on `generateBaml` and include
    `baml_sdk/**/*.b64` (packaged on the runtime classpath at
    `/baml_sdk/inlinedbaml.b64`);
  - configures `compileJava` to depend on `generateBaml`.

### Missing CLI

If `bamlExecutable` cannot be found or fails to run `--version`, project
configuration still succeeds and `generateBaml` fails at execution time with an
install hint:

```sh
curl -fsSL https://pkg.boundaryml.com/install.sh | sh
```

(see `scripts/install.sh` at the repository root). Install `baml` onto `PATH` or
set `baml { bamlExecutable.set("/absolute/path/to/baml") }`.

## Development & testing

The plugin targets Java 17 (`options.release.set(17)`). Run the JUnit 5 /
Gradle TestKit suite from this directory:

```sh
gradle test
```

## Publishing

The release pipeline (`.github/workflows/release-baml-language.yml`) publishes
the plugin to two repositories:

- **Gradle Plugin Portal** (`com.gradle.plugin-publish` → `publishPlugins`) —
  canonical home for `id("com.boundaryml.baml")`. Runs on non-nightly release
  channels (`canary`/`main`) using `GRADLE_PUBLISH_KEY` and
  `GRADLE_PUBLISH_SECRET`.
- **Maven Central** — stages `com.boundaryml:baml-gradle-plugin` (JAR, sources,
  javadoc, POM) and the Gradle plugin marker
  (`com.boundaryml.baml:com.boundaryml.baml.gradle.plugin`) into the same signed
  Central bundle as `baml-bridge` and `baml-bridge-kotlin`, making nightly
  versions resolvable via `mavenCentral()`.

For manual Portal releases (including initial plugin-id approval), use
`.github/workflows/publish-gradle-plugin-manual.yml` (`workflow_dispatch` with
`version` and optional `ref` inputs).

Local rehearsal commands:

```sh
# Publish to ~/.m2 (no credentials or signing required).
gradle publishToMavenLocal -PbamlVersion=0.15.0-nightly.1

# Validate Portal metadata without publishing (requires Portal credentials).
gradle publishPlugins --validate-only -PbamlVersion=0.15.0-nightly.1

# Stage Maven Central layout (into build/staging-deploy, or a shared tree via -PbamlStagingDir).
gradle publishAllPublicationsToStagingRepository -PbamlVersion=0.15.0-nightly.1
```

| Property         | Default                | Meaning                                                                             |
| ---------------- | ---------------------- | ----------------------------------------------------------------------------------- |
| `bamlVersion`    | `0.0.0-dev`            | Published version (embedded into `baml-plugin.properties` for runtime dep version). |
| `bamlStagingDir` | `build/staging-deploy` | Local directory target for the `staging` Maven repository.                          |
| `bamlSign`       | *(unset)*              | When present, GPG-signs publications using the local `gpg` agent.                   |

Signing supports two paths (mirroring `../baml_bridge/PUBLISHING.md`):

1. **In-memory key (CI)**: if `GPG_PRIVATE_KEY` (and optional `GPG_PASSPHRASE`)
   is set in the environment, it takes precedence.
2. **Local GPG agent**: pass `-PbamlSign` alongside
   `-Psigning.gnupg.keyName=<KEYID>`.

When neither is configured, the `sign*` tasks are skipped so
`publishToMavenLocal`, `publishPlugins`, and `test` run without GPG setup.

# BAML Java Quickstart

Minimal Gradle project showing how to define BAML functions in `baml_src/`, generate the typed Java SDK at build time with the `com.boundaryml.baml` Gradle plugin, and call them from Java.

## Project Layout

- `baml.toml` — Declares the BAML package and the `[bridge.java_client]` target (`language = "java"`, `destination = "."`, `naming_convention = "preserve-case"`).
- `baml_src/main.baml` — Defines `add(a: int, b: int) -> int` and `greet(name: string) -> string`.
- `src/main/java/quickstart/Main.java` — Calls `baml_sdk.Fns.add(2L, 3L)` and `baml_sdk.Fns.greet("Maven")`.
- `build.gradle.kts` — Applies `java`, `application`, and `com.boundaryml.baml`, targeting JDK 17.
- `settings.gradle.kts` — Configures `pluginManagement` with both `mavenCentral()` and `gradlePluginPortal()`.

## Setup

The Gradle setup is a single plugin declaration in `build.gradle.kts`:

```kotlin
plugins {
    java
    application
    id("com.boundaryml.baml") version "<baml-version>"
}

repositories {
    mavenCentral()
}
```

> The Gradle plugin, `com.boundaryml:baml-bridge` (plus its `natives-<platform>` jars and `baml-bridge-kotlin`), and the `baml` CLI are published together at one version. Set the plugin version in `build.gradle.kts` to match your installed `baml` CLI version (check with `baml --version`). Note that `build.gradle.kts` in this directory currently pins an older nightly (`0.15.1-nightly.20260723.g`) from before the `[bridge.*]` / `baml bridge build` CLI surface — update it to your installed CLI version before running.
>
> Stable plugin releases resolve from the Gradle Plugin Portal; nightlies publish to Maven Central, which is why `settings.gradle.kts` includes both repositories in `pluginManagement`.

## What the Plugin Does

Applying `com.boundaryml.baml` automatically:

1. Applies the `java` plugin and registers the cacheable `generateBaml` task.
2. Runs `baml bridge build --project-dir <srcDir> --destination build/generated/sources/baml/java/main/baml_sdk` before `compileJava` and `processResources`. Generation is incremental and skipped as `UP-TO-DATE` when `baml_src/`, `baml.toml` (plus workspace manifests/sources if in a `baml.workspace.toml` workspace), `.ignore`/`.gitignore`, and the resolved `baml --version` have not changed.
3. Registers `build/generated/sources/baml/java/main` as a Java source directory and packages `baml_sdk/**/*.b64` into runtime resources.
4. Injects version-locked `com.boundaryml:baml-bridge` (`implementation`) and `com.boundaryml:baml-bridge:<version>:natives-<platform>` (`runtimeOnly`) for the host OS/architecture, plus `com.boundaryml:baml-bridge-kotlin` when the `org.jetbrains.kotlin.jvm` plugin is applied.

Defaults can be customized via the `baml {}` extension (`srcDir`, `bamlExecutable`, `nativePlatforms`, `manageDependencies`). See `../../gradle-plugin/README.md` for full configuration details.

## Requirements

- JDK 17+
- Gradle
- `baml` CLI on `PATH` matching the plugin version in `build.gradle.kts` (install with `curl -fsSL https://pkg.boundaryml.com/install.sh | sh`)

## Run

```console
gradle run
```

Expected output:

```text
add(2, 3) = 5
Hello, Maven!
```

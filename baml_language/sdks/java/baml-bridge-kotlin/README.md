# baml-bridge-kotlin

Kotlin-idiomatic extensions over [`com.boundaryml:baml-bridge`](../baml_bridge) —
the JVM BAML runtime (JVM 17+). **Runtime-type extensions only**:

- Coroutine bridges for `BamlStream` (`asFlow`, `awaitFinal`)
- Exhaustive `fold` and `armNOrNull` helpers over `Union2`–`Union10`
- Coroutine cancellation and BAML invocation-frame propagation (`bamlCall`,
  `InvocationCapture.asContextElement()`, `suspendCallback`)

Per-generated-function sugar is out of scope; the generated Java SDK is directly
callable from Kotlin.

Published to Maven Central as `com.boundaryml:baml-bridge-kotlin` alongside
`com.boundaryml:baml-bridge` and `com.boundaryml:baml-gradle-plugin` from the
same release pipeline at one version.

## Setup

### With the BAML Gradle plugin (recommended)

Applying the Kotlin JVM plugin alongside the BAML Gradle plugin is enough — the
plugin automatically injects `com.boundaryml:baml-bridge-kotlin` at its own
version (unless `manageDependencies` is `false` or you declare an explicit
`com.boundaryml:baml-bridge` or `com.boundaryml:baml-bridge-kotlin` dependency):

```kotlin
// build.gradle.kts
plugins {
    id("org.jetbrains.kotlin.jvm") version "…"
    id("com.boundaryml.baml") version "<version>"
}

repositories {
    mavenCentral()
}
```

Stable plugin versions resolve from the Gradle Plugin Portal; nightlies publish
to Maven Central. To resolve either, add both repositories to `pluginManagement`
in `settings.gradle.kts` (see [`../gradle-plugin/README.md`](../gradle-plugin/README.md)
for full plugin options):

```kotlin
// settings.gradle.kts
pluginManagement {
    repositories {
        gradlePluginPortal()
        mavenCentral()
    }
}
```

### Direct dependency (without the Gradle plugin)

`baml-bridge-kotlin` declares `com.boundaryml:baml-bridge`,
`kotlinx-coroutines-core`, and `kotlinx-coroutines-jdk8` as `api` dependencies.
You also need the `natives-<platform>` classifier artifact for your target
platform(s):

```kotlin
dependencies {
    implementation("com.boundaryml:baml-bridge-kotlin:<version>")
    runtimeOnly("com.boundaryml:baml-bridge:<version>:natives-linux-x86_64")
}
```

## Usage

All extensions live in package `com.boundaryml.baml.kotlin`:

```kotlin
import com.boundaryml.baml.kotlin.arm0OrNull
import com.boundaryml.baml.kotlin.asContextElement
import com.boundaryml.baml.kotlin.asFlow
import com.boundaryml.baml.kotlin.awaitFinal
import com.boundaryml.baml.kotlin.bamlCall
import com.boundaryml.baml.kotlin.fold
import com.boundaryml.baml.kotlin.suspendCallback
import kotlinx.coroutines.withContext

// Cancellation-aware async call:
// Checks coroutineContext.ensureActive() before starting the call, then awaits
// the returned CompletableFuture. Cancelling the coroutine cancels the future,
// which cancels the in-flight engine call. (Plain CompletableFuture.await()
// also works directly on *_async bindings.)
val answer = bamlCall { baml_sdk.Fns.extract_async(input) }

// Stream a BAML function as a cold Flow of partials, then await the final value:
val stream = baml_sdk.Fns.summarize_stream(doc)
stream.asFlow().collect { partial -> render(partial) }
val finalValue = stream.awaitFinal()

// Exhaustive fold over anonymous unions (Union2 through Union10):
val label: String = result.fold(
    { i -> "int:$i" },
    { s -> "str:$s" },
)
// Or narrow a single arm without a full fold:
val maybeInt: Long? = result.arm0OrNull()

// Propagate the active BAML invocation frame (trace/cancel context) across
// coroutine dispatchers inside a Kotlin host callback:
val hostCallback: (String) -> java.util.concurrent.CompletableFuture<String> = { arg ->
    suspendCallback(appScope) {
        fetchAsync(arg)
    }
}

// Or bridge an explicitly captured Invocation into an existing coroutine scope:
val captured = baml_sdk.Invocation.current().orElseThrow()
withContext(captured.asContextElement()) {
    // BAML calls launched here inherit the captured invocation frame.
}
```

## Building and testing

This is a standalone Gradle project with a composite build
(`includeBuild("../baml_bridge")` in `settings.gradle.kts`) so local builds
resolve `baml-bridge` from the workspace while the published POM references
`com.boundaryml:baml-bridge:<bamlVersion>`.

From the repository root (using JDK and Gradle from the root `mise.toml` and
sharing the workspace Gradle cache):

```sh
export GRADLE_USER_HOME="$PWD/baml_language/target/gradle-home"
mise exec -- gradle -p baml_language/sdks/java/baml-bridge-kotlin test
```

All unit tests run offline with no native engine required:

- `UnionFoldTest` — `fold` and `arm*OrNull` across `Union2`–`Union10`
- `BamlCallTest` — `bamlCall` single-start, pre-cancelled job short-circuiting,
  cancellation propagation to the underlying `CompletableFuture`, and error
  propagation
- `StreamFlowTest` — `asFlow` cold drain loop and `baml_sdk.ai.stream.Done`
  sentinel handling via the internal `streamFlow` seam

### Publishing properties

| Property          | Default                | Meaning                                                                             |
| ----------------- | ---------------------- | ----------------------------------------------------------------------------------- |
| `bamlVersion`     | `0.0.0-dev`            | Maven publication version (and `com.boundaryml:baml-bridge` dependency version).    |
| `bamlStagingDir`  | `build/staging-deploy` | Destination directory for the `staging` Maven repository used in Central bundles.   |
| `bamlSign`        | *(unset)*              | When present, signs the publication via local `gpg` (CI uses `GPG_PRIVATE_KEY`/`GPG_PASSPHRASE`). |

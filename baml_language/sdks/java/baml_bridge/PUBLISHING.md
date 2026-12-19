# Publishing `baml-bridge` to Maven Central

The BAML Java runtime ships as a Maven Central artifact family under
`com.boundaryml:baml-bridge`:

- the pure-Java **main jar** (`BamlFfi`, the error hierarchy, `BamlStream`,
  media wrappers, and the hand-rolled wire/protobuf codec), accompanied by
  `-sources.jar` and `-javadoc.jar`, plus
- one **per-platform native classifier jar** per target
  (`natives-<platform>`) carrying the `bridge_java` cdylib.

There is no all-platforms fat jar — bundling every target's native engine into
one jar would be an unreasonable download.

In CI, `com.boundaryml:baml-bridge` is staged and uploaded to Maven Central in
a single bundle alongside sibling JVM coordinates at the same release version:
`com.boundaryml:baml-gradle-plugin` (plus its plugin marker POM) and
`com.boundaryml:baml-bridge-kotlin`.

## Native load ladder (self-contained runtime)

On first use, `BamlFfi`'s static initializer resolves and `System.load`s the
`bridge_java` cdylib via `baml_bridge.internal.NativeLibraryLoader`, **first
hit wins**:

1. **System property `baml.bridge.lib`** — dev override; absolute path to the
   `.so`/`.dylib`/`.dll`.
2. **Environment variable `BAML_BRIDGE_PATH`** — dev/test override with the
   same meaning. (The Gradle `test` task forwards `BAML_BRIDGE_PATH` to the
   test JVM as `-Dbaml.bridge.lib`.)
3. **Classpath resource `/native/{os}-{arch}/{libname}`** — the bundled path
   inside a `natives-*` jar. The loader extracts it into a temp directory
   created with `Files.createTempDirectory("baml-bridge-native")` (marked
   `deleteOnExit`) and loads the extracted file.

Tokens:

- `{os}` ∈ `{linux, macos, windows}`, normalized from `os.name`.
- `{arch}` ∈ `{x86_64, aarch64}`, normalized from `os.arch`
  (`amd64`/`x64` → `x86_64`, `arm64`/`aarch64` → `aarch64`).
- `{libname}` = `System.mapLibraryName("bridge_java")` →
  `libbridge_java.so` / `libbridge_java.dylib` / `bridge_java.dll`.

If none of the three resolves, the loader throws an `IllegalStateException`
listing all three attempted sources (property name, env var name, and the exact
classpath resource path).

A consumer with `baml-bridge` **and** the matching `natives-<platform>` jar on
the classpath needs no environment configuration — step 3 handles it. A
developer testing against a locally built cdylib uses step 1 or 2.

## How consumers pick the native jar

- **BAML Gradle plugin (`com.boundaryml.baml`)** — recommended for Gradle
  projects. Applying the plugin auto-injects
  `implementation("com.boundaryml:baml-bridge:<version>")` and
  `runtimeOnly("com.boundaryml:baml-bridge:<version>:natives-<platform>")` for
  the host platform (or explicit `nativePlatforms`). See
  `../gradle-plugin/README.md`.
- **Manual Maven / Gradle classifier** — depend on
  `com.boundaryml:baml-bridge:<version>` alongside
  `com.boundaryml:baml-bridge:<version>:natives-<os>-<arch>`.
- **Gradle Module Metadata variants** — automatic OS/arch variant selection
  from a bare `com.boundaryml:baml-bridge:<version>` dependency is not wired;
  the published `.module` describes only the main/sources/javadoc artifacts,
  while native jars are classifier artifacts.

## Local build and publish

Build the release `bridge_java` cdylib first from `baml_language/`:

```sh
cargo build -p bridge_java --release
# → baml_language/target/release/libbridge_java.so (or .dylib / bridge_java.dll)
```

Then publish to `~/.m2` from `baml_language/sdks/java/baml_bridge`:

```sh
mise exec -- gradle publishToMavenLocal \
  -PbamlVersion=0.15.0-nightly.local \
  -PbamlNativePlatform=linux-x86_64 \
  -PbamlNativeLib=/abs/path/to/baml_language/target/release/libbridge_java.so
```

Optionally export `GRADLE_USER_HOME=<repo>/baml_language/target/gradle-home` to
share Gradle caches with `sdk_test_java`.

This publishes under `~/.m2/repository/com/boundaryml/baml-bridge/<version>/`:

- `baml-bridge-<version>.jar` — main jar,
- `baml-bridge-<version>-sources.jar` — sources jar,
- `baml-bridge-<version>-javadoc.jar` — javadoc jar,
- `baml-bridge-<version>-natives-linux-x86_64.jar` — native jar containing
  `native/linux-x86_64/libbridge_java.so`,
- `baml-bridge-<version>.pom` and `.module`.

To rehearse the Maven Central staging layout (writing to
`build/staging-deploy/`, optionally GPG-signed):

```sh
mise exec -- gradle publishMavenPublicationToStagingRepository \
  -PbamlVersion=0.15.0-nightly.local \
  -PbamlNativeLib=/abs/path/to/baml_language/target/release/libbridge_java.so \
  -PbamlSign \
  -Psigning.gnupg.keyName=A5006CD3995646B6
```

### Gradle properties and signing environment variables

| Property / Env Var   | Default        | Meaning                                                                                                  |
| -------------------- | -------------- | -------------------------------------------------------------------------------------------------------- |
| `bamlVersion`        | `0.0.0-dev`    | Published Maven version.                                                                                 |
| `bamlNativePlatform` | `linux-x86_64` | Classifier/target platform: `<os>-<arch>` (e.g. `linux-x86_64`, `macos-aarch64`, `windows-x86_64`, or `linux-<arch>-musl`). |
| `bamlNativeLib`      | *(unset)*      | Path to a single built `bridge_java` cdylib to package via `nativeJar` and attach to the publication.    |
| `bamlNativeJarsDir`  | *(unset)*      | Directory of pre-built `baml-bridge-<version>-natives-*.jar` files to attach as classifier artifacts in one staging run (used by CI). |
| `bamlSign`           | *(unset)*      | When present (and `GPG_PRIVATE_KEY` is unset), signs the `maven` publication via the local `gpg` agent (`useGpgCmd()`). |
| `GPG_PRIVATE_KEY` / `GPG_PASSPHRASE` | *(unset)* | Env vars for in-memory PGP signing (`useInMemoryPgpKeys`). Takes precedence over `-PbamlSign` when `GPG_PRIVATE_KEY` is non-blank. |

If `bamlNativeLib` is unset, the `nativeJar` task skips gracefully with a
lifecycle message and the publication contains only the main/sources/javadoc
jars and POM/module — so a plain `gradle publishToMavenLocal` works without a
native build.

The plain `jar` task's output file name is pinned to `baml-bridge.jar` (no
version suffix) because the `sdk_test_java` Gradle templates link
`sdks/java/baml_bridge/build/libs/baml-bridge.jar` by exact name. Maven
publication rewrites the published artifact name to
`baml-bridge-<version>.jar` independently.

## CI release pipeline

Java SDK builds and Maven Central publishing run as part of
`.github/workflows/release-baml-language.yml`:

1. **Version** — `scripts/baml-language-version` writes the frozen
   `release-plan.json`; `.registry_versions.maven` uses the canonical SemVer
   (plain e.g. `0.15.0` for canary/stable, suffixed e.g.
   `0.15.0-nightly.YYYYMMDD.a` for nightlies).
2. **Build (`build-java-sdk` → `.github/workflows/build2-java-sdk.reusable.yaml`)**
   - Derives its 8-target matrix from `release/platforms.json` (`artifacts.java`):
     5 required (`macos-aarch64`, `macos-x86_64`, `linux-aarch64`,
     `linux-x86_64`, `windows-x86_64`) and 3 experimental (`linux-aarch64-musl`,
     `linux-x86_64-musl`, `windows-aarch64`).
   - `build-natives` compiles `bridge_java` per target (using `cross` and
     `-C target-feature=-crt-static` for musl targets), packages each cdylib
     via `gradle --no-daemon nativeJar -PbamlVersion=... -PbamlNativePlatform=... -PbamlNativeLib=...`,
     and uploads `java-sdk-natives-<platform>`.
   - `build-main` runs `gradle --no-daemon build sourcesJar javadocJar -PbamlVersion=...`
     and uploads `java-sdk-main`.
3. **Stage and publish (`publish-maven`)**
   - Checks `https://repo1.maven.org/maven2/com/boundaryml/<artifact>/<version>/`
     independently for `baml-bridge`, `baml-gradle-plugin`, and
     `baml-bridge-kotlin` so re-runs only stage/upload missing coordinates.
   - Downloads all `java-sdk-natives-*` artifacts into `dist/natives` and runs
     a single `gradle --no-daemon publishMavenPublicationToStagingRepository -PbamlVersion="$VERSION" -PbamlNativeJarsDir=...`,
     which stages the main/sources/javadoc/POM/module plus every downloaded
     `natives-*` classifier jar into `build/staging-deploy/`, signed in memory
     via `MAVEN_CENTRAL_GPG_PRIVATE_KEY` / `MAVEN_CENTRAL_GPG_PASSPHRASE`
     (passed as `GPG_PRIVATE_KEY` / `GPG_PASSPHRASE`).
   - Stages `baml-gradle-plugin` (and its plugin marker) and
     `baml-bridge-kotlin` into the same `build/staging-deploy/` tree via
     `-PbamlStagingDir`.
   - Strips `maven-metadata.xml*`, zips `com/` into `central-bundle.zip`,
     uploads it to the Sonatype Central Portal Publisher API
     (`POST https://central.sonatype.com/api/v1/publisher/upload?publishingType=AUTOMATIC&name=baml-java-$VERSION`)
     using `MAVEN_CENTRAL_USERNAME` / `MAVEN_CENTRAL_PASSWORD`, and polls
     `/api/v1/publisher/status` until `PUBLISHED` or `PUBLISHING`.

## Signing key pin

When signing locally with `-PbamlSign` (`useGpgCmd()`), always pass
`-Psigning.gnupg.keyName=<KEYID>` — otherwise `gpg` signs with its *default*
secret key, which on a dev machine may be a personal key that no keyserver
knows (Maven Central then rejects every signature with *"could not find a
public key by the key fingerprint"*).

The BoundaryML publishing key is `A5006CD3995646B6` (fingerprint
`3B14D8AC406FCE34249AC7E8A5006CD3995646B6`), published to
`keyserver.ubuntu.com` and `keys.openpgp.org`. CI signs in memory using its
secret key (`MAVEN_CENTRAL_GPG_PRIVATE_KEY` / `MAVEN_CENTRAL_GPG_PASSPHRASE`).

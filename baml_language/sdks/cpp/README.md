# BAML C++ SDK

`baml bridge build` emits a self-contained C++17 source tree (`baml_sdk/`):
the typed API (`include/baml_sdk.h`, `src/bindings.cc`), the embedded BAML
bytecode and project metadata (`src/_inlinedbaml.cc`), the vendored
header-only bridge runtime (`include/baml/`, `include/baml_cffi.h`), and
generated protobuf-lite bindings (`include/baml_bridge/`, `src/pb/`). There is
no C++ package to install; the bridge dynamically loads (`dlopen` /
`LoadLibrary`) the shared `bridge_cffi` runtime at first use.

## Generating the SDK

Configure a C++ bridge in `baml.toml` with `baml bridge add`, then build it:

```sh
baml bridge add --language cpp --destination ./
baml bridge build
```

Or emit one ad hoc without editing `baml.toml`:

```sh
baml bridge build --language cpp --destination ./
```

C++ bridges use `naming_convention = "preserve-case"` and always emit into
`baml_sdk/` (`package_name` is not supported for C++ yet).

## CMake integration

```cmake
add_subdirectory(baml_sdk)
target_link_libraries(app PRIVATE baml::sdk)
```

```sh
BAML_BRIDGE_PATH=/path/to/libbridge_cffi.dylib ./app
```

Requirements: CMake 3.16+ and a C++17 (or later) compiler (clang, gcc, or
MSVC).

The SDK's wire layer uses `protobuf-lite`, built from source at a pinned
version (`v31.1`) by `baml_sdk/cmake/fetch_protobuf.cmake` via `FetchContent`
(first configure clones `protobuf` and `abseil-cpp`; subsequent builds reuse
the build cache). Building from source with your compiler and C++ standard
avoids protobuf ABI/version mismatches, and the lite runtime has no global
descriptor pool so it does not collide with a host application's own protobuf.

Offline / air-gapped builds can pass standard `FetchContent` overrides:

```sh
cmake -DFETCHCONTENT_SOURCE_DIR_PROTOBUF=/path/to/protobuf-31.1 \
      -DFETCHCONTENT_SOURCE_DIR_ABSL=/path/to/abseil-cpp ...
```

## Bound specs and streaming

An authored LLM function exposes its ordinary call plus bound spec and stream
companions (`Fn_spec` / `Fn_spec_async` and `Fn_stream` / `Fn_stream_async`,
backed by the compiler-synthesized `Fn@spec` and `Fn@stream` entries):

```cpp
auto spec = baml_sdk::lorem::Extract_spec(input);
auto prompt = spec.prompt();
auto request =
    spec.build_request<baml_sdk::baml::http::Request>();

// Calls the compiler-synthesized Extract@stream companion directly.
auto stream = baml_sdk::lorem::Extract_stream(input);
for (;;) {
  auto item = stream.next();
  if (item.done()) break;
  const auto& partial = item.value();
  // Consume the typed partial value.
}
auto result = stream.final_();
```

- `baml::function_spec<Out>` owns `call`, `parse`, `prompt`, `build_request`,
  and `name` (plus `_async` variants returning `baml::future<...>`).
- `baml::stream<T>` exposes `next` / `next_async` (yielding
  `baml::stream_item<T>`) and `final_` / `final_async` using the single type
  `T` shared by partials and the final value.
- No `$spec`, `$stream`, `$parse`, `$render_prompt`, or `$build_request`
  declarations are generated.
- Injected parameters (such as `client` and `on_event`) are omitted from the
  generated C++ signatures and use the companion's defaults.

## Runtime resolution

At the first BAML call, the bridge locates the shared runtime
(`libbridge_cffi.dylib` on macOS, `libbridge_cffi.so` on Linux,
`bridge_cffi.dll` on Windows) in this order:

1. `baml::set_runtime_path(path)` (programmatic; must be called before first
   use, otherwise throws `BAML_RUNTIME_ALREADY_LOADED`)
2. `BAML_BRIDGE_PATH` (must be an absolute path; if set, a missing or invalid
   library fails immediately with no fallback)
3. Next to the executable (application-bundled deployment)
4. The shared BAML cache:
   `$BAML_HOME/bridges/<version>/<target>/<filename>` (`BAML_HOME` defaults to
   `$HOME/.baml` on Unix and `%USERPROFILE%\.baml` on Windows; `<version>` is
   the toolchain version compiled into `baml/version.h`)

The bridge itself **never downloads anything**. A resolution miss throws a
`baml::runtime_error` with a stable error code and the searched paths. Provide
the runtime by bundling `bridge_cffi` next to your binary, placing it in the
`$BAML_HOME/bridges/<version>/<target>/` cache, setting `BAML_BRIDGE_PATH`, or
calling `baml::set_runtime_path(...)`.

The loader resolves `baml_get_api_v1`, validates the `BamlApiV1` ABI version,
struct size, and required function pointers, and registers the bridge
(language `cpp` and the SDK's canonical toolchain version) before
initialization. A version mismatch between the generated SDK and the loaded
runtime fails closed with both versions named. When testing against a locally
built runtime of a different version, set
`DEV_BAML_BRIDGE_SKIP_VERSION_CHECK=1` together with `BAML_BRIDGE_PATH` (or
`baml::set_runtime_path`); it skips only the toolchain-version match, never
the ABI check.

## Deployment

Ship the `bridge_cffi` shared library alongside your executable (or configure
`BAML_BRIDGE_PATH` / `baml::set_runtime_path`). In containers, copy the target
runtime library into the image at build time. Prebuilt `bridge_cffi` libraries
are published with each BAML release, or can be built from source via
`cargo build --release -p bridge_cffi`.

## Errors

- **Runtime loading**: `baml::runtime_error` (subclass of `baml::error`)
  exposes `code()` with stable codes: `BAML_RUNTIME_NOT_FOUND`,
  `BAML_RUNTIME_LOAD_FAILED`, `BAML_RUNTIME_ABI_MISMATCH`,
  `BAML_RUNTIME_VERSION_MISMATCH`, `BAML_RUNTIME_CONFIG_INVALID`, and
  `BAML_RUNTIME_ALREADY_LOADED`.
- **BAML-level failures**: `baml::error` (`baml::thrown<U>` for declared
  throws), `baml::panic`, and `baml::cancelled` (subclass of `baml::panic`),
  with typed inspection via `is<T>()` and `get<T>()`. Host callbacks can raise
  typed BAML throws via `baml::host_throw<T>`.
- **Bridge encoding failures**: values the bridge cannot carry across the wire
  (such as values nested beyond the 100-message wire limit or handles that fail
  to clone) throw `baml::bridge_error`. A host callback that triggers a bridge
  error fails its call with `baml.panics.SdkPanic`.

## Layout and tests

| Path | Purpose |
|---|---|
| `bridge_cpp/include/baml/` | Header-only C++17 bridge runtime (vendored into generated SDKs) |
| `bridge_cpp/cmake/fetch_protobuf.cmake` | Pinned `FetchContent` setup for `protobuf-lite` |
| `bridge_cpp/pb/` | Checked-in protobuf-lite C++ sources for `crates/bridge_ctypes/types/` |
| `bridge_cpp/tests/` | Bridge-core smoke test (`run.sh`, `runtime_smoke.cc`) |
| `sdkgen_cpp/` | C++ SDK code generator crate |
| `STYLE.md` | C++ style guide (Google formatting + ISO stdlib `snake_case` naming + exceptions) |

Common test commands (from `baml_language/`):

```sh
# Fixture parity suite (end-to-end codegen + CMake build + C++ tests)
cargo nextest run -p sdk_test_cpp

# Bridge-core smoke test
sdks/cpp/bridge_cpp/tests/run.sh

# Generator unit tests and checked-in protobuf-lite drift check
cargo test -p sdkgen_cpp

# Regenerate bridge_cpp/pb/ after changing crates/bridge_ctypes/types/*.proto
cargo test -p sdkgen_cpp --test pb_generation regenerate -- --ignored --exact
```

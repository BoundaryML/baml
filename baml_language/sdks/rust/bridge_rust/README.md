# baml_bridge

The BAML runtime bridge for Rust. Generated Rust SDK crates (`baml bridge build`
with `language = "rust"`) depend on this crate: it loads and boots the native
BAML engine, converts values across the boundary via the `BamlValue` trait, and
surfaces BAML's typed `throws` contracts as `Result<T, baml_bridge::Error<E>>`.

You normally don't add this crate by hand — the generated SDK crate pins the
matching version and re-exports it (`pub use baml_bridge;`). Add a Rust bridge
to `baml.toml` (or run `baml bridge add --language rust`) and build it with
`baml bridge build`. The generated crate is named `baml_sdk` unless the bridge
sets `package_name`, which names the output directory, Cargo package, and Rust
library you `use`:

```toml
[bridge.rust]
language = "rust"
naming_convention = "language"
package_name = "alien_api"   # written to ./alien_api; `use alien_api::...`
```

Name the bridge types in the SDK's signatures (`Error`, `OptionalArg`, …)
through that re-export, such as `baml_sdk::baml_bridge::Error`, so they always
match the bridge version the SDK was built with.

See the BAML documentation for getting started:
<https://developer.boundaryml.com>.

## Building generated structs

Each BAML data class becomes a Rust struct with public fields and a `new`
constructor (opaque runtime-held classes are emitted as reference wrappers with
no constructor). `new` takes the required fields in declaration order and sets
every optional field to `None`. Set optional fields with struct update syntax:

```rust
let request = CreateSetupLinkRequest {
    max_deployments: Some(5),
    ..CreateSetupLinkRequest::new(project_id, name)
};
```

Prefer this to a struct literal that lists every field. A literal stops
compiling when the class gains a field, even an optional one. A `new` call
keeps compiling until a required field is added. Generated structs don't
implement `Default`, so a forgotten required field is a compile error rather
than silently sending `""` or `0`.

If one of the class's methods already uses the name `new`, the method keeps its
name. The constructor gets one more trailing underscore until the name is free:
`new_`, or `new__` if a method also uses `new_`.

## Native library loading

At runtime, `baml_bridge` dynamically loads the native CFFI engine library
(`libbridge_cffi.so`, `libbridge_cffi.dylib`, or `bridge_cffi.dll`) on Linux,
macOS, and Windows (`x86_64` and `aarch64`), checking in order:

1. An explicit path set before initialization via
   `baml_bridge::loader::set_shared_library_path(...)`.
2. `BAML_BRIDGE_PATH` (must be an absolute path).
3. The local cache at `$BAML_HOME/bridges/<version>/<target>/` (`$BAML_HOME`
   defaults to `~/.baml`). If not cached, `baml_bridge` downloads and
   SHA-256-verifies the matching release artifact automatically unless
   `BAML_BRIDGE_DISABLE_DOWNLOAD=1` is set.

Call `baml_bridge::loader::preload()` to load the library eagerly or
`baml_bridge::loader::ensure_library_cached()` to resolve and cache it ahead of
time.

## Logging

This crate prints nothing on its own. It logs through the
[`log`](https://docs.rs/log) facade with targets under `baml_bridge`, so
messages appear in whatever logger your application installs (`env_logger`, or
a `tracing` subscriber with `tracing-log`, which `tracing-subscriber` enables
by default). Try `RUST_LOG=baml_bridge=debug` to see how the BAML library is
found and loaded.

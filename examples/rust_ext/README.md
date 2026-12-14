# Native Rust Extension Examples (BEP-092)

Six self-contained BAML projects demonstrating external `rust function` / `rust class` wrappers — from simple pure-Rust crate bindings to real Tokio async file/TCP I/O, bidirectional BAML ↔ Rust callbacks, direct GC heap mutation, and multi-package composition via `baml.toml` `[dependencies]`:

1. **`pkg_regex/`** — wraps [`regex`](https://crates.io/crates/regex)
   - Opaque `rust class Pattern` (backed by `regex::Regex`, cleaned up via Rust `Drop`)
   - Typed `throws PatternError` (`OwnedThrow` + `from_display`)
   - Free `rust function parse_token` returning a union (`int | string | null`)
2. **`pkg_hash/`** — wraps [`sha2`](https://crates.io/crates/sha2) and [`hex`](https://crates.io/crates/hex)
   - `//rust:async` functions using zero-copy `StrLease` + `spawn_blocking`
   - BAML wrapper adding a default parameter value (`prefix_len: int = 12`)
3. **`pkg_semver/`** — wraps [`semver`](https://crates.io/crates/semver)
   - Returning a BAML `class VersionInfo` from Rust
   - `rust function` method on an ordinary BAML `class ReleaseTag`
   - Typed `throws SemverError`
4. **`pkg_io/`** — wraps [`tokio`](https://crates.io/crates/tokio) + [`serde_json`](https://crates.io/crates/serde_json) (`features = ["tokio", "serde"]`)
   - Stateful `rust class FileStore` with async `tokio::fs` JSON persistence (serializing generated `KvRecord::Owned` directly via `serde`, temp dir cleaned up in `Drop`)
   - Stateful `rust class EchoServer` binding a real `tokio::net::TcpListener` on `127.0.0.1:0` (graceful shutdown in `Drop`) and performing async `tokio::net::TcpStream` round-trips
5. **`pkg_callbacks/`** — bidirectional BAML ↔ Rust callbacks + direct GC mutation (`//rust:gc` + `//rust:async`)
   - `retry_with_backoff`: Rust drives a BAML closure via `cx.call0(&op).await`, catches BAML exceptions (`Call0Error::Thrown`), sleeps asynchronously on Tokio between attempts, and returns a BAML class or throws `RetryError`
   - `collect_steps`: Rust pulls values repeatedly from a stateful BAML closure into a GC `string[]`
   - `append_tags`: sync `//rust:gc` function mutating a BAML `string[]` directly in place on the GC heap (`xs.push_owned`)
6. **`app/`** — pure-BAML application depending on all five via `baml.toml`:
   ```toml
   [dependencies]
   pkg_regex = { path = "../pkg_regex" }
   pkg_hash = { path = "../pkg_hash" }
   pkg_semver = { path = "../pkg_semver" }
   pkg_io = { path = "../pkg_io" }
   pkg_callbacks = { path = "../pkg_callbacks" }
   ```
   Exercises full re-entrant ping-pong: **BAML → Rust (`pkg_callbacks.retry_with_backoff`) → BAML closure → Rust (`pkg_io` async file JSON + TCP socket + `pkg_hash` + `pkg_regex` + `pkg_semver`) → BAML**, all linked into a single native binary with zero duplicate Rust symbols.

## Running Each Example

Every library package works completely standalone:

```sh
cd examples/rust_ext/pkg_io
baml check --native
baml test --native
baml run --native main
baml pack --native -o ./pkg_io_bin
```

(Same commands work in `pkg_regex/`, `pkg_hash/`, `pkg_semver/`, and `pkg_callbacks/`.)

## Running the Combined 5-Dependency App (`app/`)

```sh
cd examples/rust_ext/app
baml check --native
baml test --native
baml run --native main -- --artifact "baml-runtime" --version "2.1.0-rc.1"
baml pack --native -o ./app_bin
./app_bin --artifact "baml-runtime" --version "2.1.0-rc.1"
```

After a fresh `git clone`, materialize `baml_native/generated/` for `rust-analyzer` in any package with:

```sh
baml pack --native --codegen-only
```

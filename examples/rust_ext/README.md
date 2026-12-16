# Rust functions in BAML

A workspace with one app and five packages that wrap Rust libraries. Each package has its Rust code next to its BAML code, in `baml_src/`.

| Package | Wraps | Shows |
|---|---|---|
| `pkg_regex` | `regex` | a Rust class, a typed error, a result that is one of several types |
| `pkg_semver` | `semver` | returning a BAML class, a Rust method on a BAML class |
| `pkg_hash` | `sha2` | slow work on another thread with `spawn_blocking` |
| `pkg_io` | `tokio`, `serde_json` | files, sockets, and Rust classes that clean up after themselves |
| `pkg_callbacks` | | calling BAML functions from Rust, and changing a BAML list in place |

`apps/app` uses all five. BAML calls Rust, which calls a BAML function, which calls Rust again.

## Run it

```sh
baml check --rust
baml test --native
baml run --native -p app main -- --artifact "baml-runtime" --version "2.1.0-rc.1"
```

You need [rustup](https://rustup.rs). After a fresh clone, run `baml check` once, so that your editor and plain `cargo check` work too.

`Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` and the `.rs` files are committed. What baml generates is in `.baml/`, which git ignores.

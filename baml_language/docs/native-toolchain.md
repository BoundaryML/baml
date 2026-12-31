# Native builds (`--native`) from an installed toolchain

`baml check/test/run/pack --native` compiles BAML to machine code with Cranelift and links it with prebuilt Rust archives. Projects that declare `rust function` / `rust class` items (or depend on packages that do, such as `examples/rust_ext`) also build their Rust crates with Cargo against the BAML Rust SDK.

## What a toolchain archive ships

Each `baml-language-<version>-<target>` archive, installed at `$BAML_HOME/toolchains/<version>/`, contains:

| Path | Used for |
|---|---|
| `bin/baml-cli`, `bin/baml-pack-host` | the compiler, and the VM host for non-native `baml pack` |
| `lib/<target>/libbex2_runtime.a` (`bex2_runtime.lib` on Windows) | runtime linked into every native program |
| `lib/<target>/libbex2_boundary.a` (`bex2_boundary.lib` on Windows) | linked in the runtime's place into the shared libraries of `baml build --shared` and `baml bridge build` |
| `lib/<target>/libstd_<capability>.a` | one per native stdlib crate (`std_fs`, `std_http`, …), linked when a program uses it |
| `lib/<target>/native-libs.json` | the list of archives above |
| `lib/<target>/sysroot/` (Linux musl targets) | for zero-setup cross-linking from other hosts: musl CRT objects, `libc.a`, LLVM `compiler-rt` `crtbegin`/`crtend`, and LLVM `libunwind.a` (MIT + Apache-2.0 with LLVM-exception) |
| `rust/` | standalone Rust SDK: `baml_native_rt` and the crates it depends on, plus `rust-toolchain.toml` |

`baml-cli` finds these beside itself, so an installed toolchain needs no environment variables. The crates that baml generates in `.baml/rust/` depend on the SDK by its absolute path. Git ignores that folder and `Cargo.lock` records no paths, so nothing machine-specific is committed.

The archives come from `scripts/baml-native-toolchain` (`build-libs`, `stage-sdk`, `check`), run by `.github/workflows/build2-toolchain.reusable.yaml`. Linux musl archives bundle Rust's self-contained musl CRT/`libc.a` sysroot so other hosts can cross-link static Linux binaries with no extra C toolchain.

## Prerequisites

| Building | Needs |
|---|---|
| Pure-BAML programs for the host | a system C linker driver: Xcode Command Line Tools on macOS, `cc` (gcc or clang) on Linux, Visual Studio Build Tools (MSVC) on Windows |
| Projects with `rust` items | the above, plus Rust via [rustup](https://rustup.rs). `baml-cli` pins the Rust version that built the release (currently 1.100.1) and rustup installs it on first use. Without rustup, set `BAML_RUSTC` to a `rustc` of exactly that version. Cargo downloads crates.io dependencies on the first build. With `--offline`, neither Cargo nor rustup downloads anything, so Rust and, for a cross build, its standard library for the target have to be installed already. Homebrew's `rustup` keeps `cargo` in `$(brew --prefix rustup)/bin`, which must be on `PATH`. |

## Cross-compiling (`--target <triple>`)

An archive carries only its own target's `lib/<target>/`. Building for another release target downloads that target's `lib/<target>/` from the same release once, into the installed toolchain (the same source `baml pack --target` uses for `baml-pack-host`).

| From → to | Linker | Extra requirements |
|---|---|---|
| macOS → other macOS arch | Apple `cc -arch` | for `rust` items: rustup installs `<target>` automatically (with `--offline`, run `rustup target add <target> --toolchain <version>` before) |
| any → `*-linux-musl` | `rust-lld` from rustup (or `ld.lld` on `PATH`) | rustup or `ld.lld`; for `rust` items: rustup installs `<target>` automatically |
| any → `*-linux-gnu` | `rust-lld` from rustup (or `ld.lld` on `PATH`), or `BAML_CC` | supply a target glibc sysroot via `BAML_SYSROOT` (or an external cross-linker via `BAML_CC`); for zero-setup Linux cross-builds, target `*-unknown-linux-musl` |
| any → `*-windows-msvc` | none bundled | set `BAML_CC` to an MSVC-compatible linker |

Host builds on Linux go through `cc`. If rustup has the Rust version above, `cc` links with its `rust-lld`, which is faster, and with its own linker if that fails or if `BAML_CC` or `CC` is set.

`baml-lld` is not shipped: `rust-lld` needs LLVM's ~100 MB shared library, and rustup already provides it.

## Release verification

`.github/workflows/verify2-native-toolchain.reusable.yaml` gates every release before anything publishes. On each covered platform it runs `scripts/baml-verify-native-release`, which:

1. serves the candidate wrapper and toolchain archives from a loopback manifest server,
2. installs them into an empty `BAML_HOME` with `scripts/install.sh` (`install.ps1` on Windows),
3. copies `examples/rust_ext` into a directory outside any checkout (the job's checkout is sparse and has no `baml_language/`), and removes every development override (`BAML_RUST_SDK_DIR`, `BAML_RUNTIME_LIB`, …),
4. for `pkg_regex`, `pkg_io` and `app`, runs `check --rust`, `test`, `run main` and `pack` with `--native`, then runs the packed binary, checks its output, and builds the package with `--shared`.

| Platform | Status |
|---|---|
| `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | required |
| `x86_64-pc-windows-msvc` | runs, best-effort (does not block a release yet) |
| `aarch64-apple-darwin` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-pack (`pure_baml`, `stdlib_cross` with `baml.fs`+`baml.http`, `pkg_regex`), run on Linux x86_64 and arm64 | runs, best-effort |
| `x86_64-unknown-linux-gnu` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-pack, run on Linux x86_64 and arm64 | runs, best-effort |
| `aarch64-unknown-linux-musl`, `aarch64-pc-windows-msvc` | not run: no native runner; archives still pass the layout check |

To verify a published release, install it from the public manifest instead of local archives:

```sh
python3 scripts/baml-verify-native-release \
  --target aarch64-apple-darwin \
  --version 0.28.1-nightly.20261212.b \
  --manifest-base-url https://pkg.boundaryml.com/manifest/v1
```

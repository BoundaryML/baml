# Native builds (`--native`) from an installed toolchain

`baml check/test/run/pack --native` compiles BAML to machine code with Cranelift and links it with prebuilt Rust archives. Projects that declare `rust function` / `rust class` items (or depend on packages that do, such as `examples/rust_ext`) also build their Rust crates with Cargo against the BAML Rust SDK.

## What a toolchain archive ships

Each `baml-language-<version>-<target>` archive, installed at `$BAML_HOME/toolchains/<version>/`, contains:

| Path | Used for |
|---|---|
| `bin/baml-cli`, `bin/baml-pack-host` | the compiler, and the VM host for non-native `baml pack` |
| `lib/<target>/libbex2_runtime.a` (`bex2_runtime.lib` on Windows) | runtime linked into every native program |
| `lib/<target>/libstd_<capability>.a` | one per native stdlib crate (`std_fs`, `std_http`, …), linked when a program uses it |
| `lib/<target>/native-libs.json` | the list of archives above |
| `lib/<target>/sysroot/` (Linux targets) | for zero-setup cross-linking from other hosts. musl: CRT objects, `libc.a`, LLVM `compiler-rt` `crtbegin`/`crtend`, and LLVM `libunwind.a`. GNU: glibc CRT objects, gcc's `crtbegin`/`crtend`, and the shared libraries and linker scripts `rustc` links (`libc`, `libm`, `libpthread`, `libdl`, `librt`, `libutil`, `libgcc_s`, `libgcc.a`), taken from the glibc the release is built against (2.17 on x86_64, 2.28 on aarch64) |
| `rust/` | standalone Rust SDK: `baml_native_rt` and the crates it depends on, plus `rust-toolchain.toml` |

`baml-cli` finds these beside itself, so an installed toolchain needs no environment variables. Generated crates under `baml_native/generated/` depend on the SDK by its absolute path; `generated/` is rebuilt on every build and `Cargo.lock` records no paths, so nothing machine-specific is committed.

The archives come from `scripts/baml-native-toolchain` (`build-libs`, `stage-sdk`, `check`), run by `.github/workflows/build2-toolchain.reusable.yaml`. Linux musl archives bundle Rust's self-contained musl CRT/`libc.a` sysroot, and GNU sysroots are staged flat with glibc's linker scripts rewritten from absolute paths to bare names that `rust-lld` finds through `-L` (the x86_64 one is read from the `cross` build image via `--glibc-image`).

## Prerequisites

| Building | Needs |
|---|---|
| Pure-BAML programs for the host | a system C linker driver: Xcode Command Line Tools on macOS, `cc` (gcc or clang) on Linux, Visual Studio Build Tools (MSVC) on Windows |
| Projects with `rust` items | the above, plus Rust via [rustup](https://rustup.rs). The SDK pins the Rust version that built the release (`rust/rust-toolchain.toml`; currently 1.98.0) and rustup installs it on first use. Without rustup, `BAML_RUSTC` or `rustc` on `PATH` must be at least 1.91.1. Cargo downloads crates.io dependencies on the first build. Homebrew's `rustup` keeps `cargo` in `$(brew --prefix rustup)/bin`, which must be on `PATH`. |

## Cross-compiling (`--target <triple>`)

An archive carries only its own target's `lib/<target>/`. Building for another release target downloads that target's `lib/<target>/` from the same release once, into the installed toolchain (the same source `baml pack --target` uses for `baml-pack-host`).

| From → to | Linker | Extra requirements |
|---|---|---|
| macOS → other macOS arch | Apple `cc -arch` | for `rust` items: rustup installs `<target>` automatically (or `rustup target add <target>` offline) |
| any → `*-linux-musl` | `rust-lld` from rustup (or `ld.lld` on `PATH`) | rustup or `ld.lld`; for `rust` items: rustup installs `<target>` automatically |
| any → `*-linux-gnu` | `rust-lld` from rustup (or `ld.lld` on `PATH`) | rustup or `ld.lld`; for `rust` items: rustup installs `<target>` automatically. Binaries need the target's glibc floor (2.17 x86_64, 2.28 aarch64) or newer |
| any → `*-windows-msvc` | none bundled | set `BAML_CC` to an MSVC-compatible linker |

`baml-lld` is not shipped: `rust-lld` needs LLVM's ~100 MB shared library, and rustup already provides it.

## Release verification

`.github/workflows/verify2-native-toolchain.reusable.yaml` gates every release before anything publishes. On each covered platform it runs `scripts/baml-verify-native-release`, which:

1. serves the candidate wrapper and toolchain archives from a loopback manifest server,
2. installs them into an empty `BAML_HOME` with `scripts/install.sh` (`install.ps1` on Windows),
3. copies `examples/rust_ext` into a directory outside any checkout (the job's checkout is sparse and has no `baml_language/`), and removes every development override (`BAML_RUST_SDK_DIR`, `BAML_RUNTIME_LIB`, …),
4. for `pkg_regex`, `pkg_io` and `app`, runs `check`, `test`, `run main` and `pack` with `--native`, then runs the packed binary and checks its output.

| Platform | Status |
|---|---|
| `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | required |
| `x86_64-pc-windows-msvc` | runs, best-effort (does not block a release yet) |
| `aarch64-apple-darwin` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-pack (`pure_baml`, `stdlib_cross` with `baml.fs`+`baml.http`, `pkg_regex`), run on Linux x86_64 and arm64 | runs, best-effort |
| `x86_64-unknown-linux-gnu` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-pack, run on Linux x86_64 and arm64 | runs, best-effort |
| `aarch64-apple-darwin` → `x86_64-unknown-linux-gnu` cross-pack, run on Linux x86_64 | runs, best-effort |
| `x86_64-unknown-linux-gnu` → `aarch64-unknown-linux-gnu` cross-pack, run on Linux arm64 | runs, best-effort |
| `aarch64-unknown-linux-musl`, `aarch64-pc-windows-msvc` | not run: no native runner; archives still pass the layout check |

To verify a published release, install it from the public manifest instead of local archives:

```sh
python3 scripts/baml-verify-native-release \
  --target aarch64-apple-darwin \
  --version 0.28.1-nightly.20261212.b \
  --manifest-base-url https://pkg.boundaryml.com/manifest/v1
```

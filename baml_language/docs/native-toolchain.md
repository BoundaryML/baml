# Native builds from an installed toolchain

Native compilation lowers BAML to machine code with Cranelift and links it with prebuilt Rust static archives:

- `baml build`, `baml run`, and `baml test` use the native backend by default (pass `--wasm`, `--recipe`, or `--target wasm32-unknown-unknown` where supported for WebAssembly, or `baml build --shared` for a native shared library).
- `baml check --native` opts into checking that BAML code compiles to machine code (and `baml check --rust` runs `cargo check` on the project's Rust crates).

Projects that declare `rust function` / `rust class` items (or depend on packages that do, such as `examples/rust_ext`) also compile their Rust crates with Cargo against the bundled BAML Rust SDK.

## What a toolchain archive ships

Each `baml-language-<version>-<target>` release archive (for the targets in `release/platforms.json`), installed at `$BAML_HOME/toolchains/<version>/`, contains:

| Path | Used for |
|---|---|
| `bin/baml-cli` (`baml-cli.exe` on Windows) | the compiler and CLI |
| `lib/<target>/libbex2_runtime.a` (`bex2_runtime.lib` on Windows) | runtime static archive linked into every native binary |
| `lib/<target>/libbaml_native_compiler.a` (`baml_native_compiler.lib` on Windows) | native dynamic-compiler static archive, linked only when a program uses `reflect.Package.compile` |
| `lib/<target>/libbex2_boundary.a` (`bex2_boundary.lib` on Windows) | linked in the runtime's place into the shared libraries of `baml build --shared` and `baml bridge build` |
| `lib/<target>/libstd_<capability>.a` (`std_<capability>.lib` on Windows) | one per native stdlib crate (`std_fs`, `std_http`, …), linked when a program uses it |
| `lib/<target>/native-libs.json` | manifest listing the runtime, compiler, and stdlib archives |
| `lib/<target>/sysroot/` (Linux musl targets) | self-contained musl CRT objects, `libc.a`, LLVM `compiler-rt` `crtbegin`/`crtend`, and `libunwind.a` (MIT + Apache-2.0 with LLVM-exception) for zero-setup static Linux cross-linking |
| `rust/` | standalone Rust SDK: `baml_native_rt` and its internal dependency closure, plus `rust-toolchain.toml` |
| `assets/baml-vscode.vsix` | bundled VS Code extension package for `baml ide install` |
| `VERSION`, `LICENSE` | canonical release version (used by `baml-cli` to verify the installed toolchain root before lazily downloading additional target libraries) and license file |

`baml-cli` discovers these beside its own executable (or via `BAML_TOOLCHAIN_DIR` / `$BAML_HOME/toolchains/<version>/`), so an installed toolchain needs no environment variables. Generated Cargo crates under `.baml/rust/` reference the SDK by absolute path; `baml-cli` writes `.baml/.gitignore` (`*`) and `Cargo.lock` records no path-dependency paths, so nothing machine-specific is committed.

The native archives and SDK are built and validated by `scripts/baml-native-toolchain` (`build-libs`, `stage-sdk`, `check`), invoked from `.github/workflows/build2-toolchain.reusable.yaml`. For Linux musl targets, `build-libs` copies Rust's self-contained musl sysroot (`lib/rustlib/<target>/lib/self-contained`) and strips debug info from the archives and sysroot objects.

`scripts/baml-native-toolchain` also supports `--target wasm32-unknown-unknown` to stage `lib/wasm32-unknown-unknown/` (`libbex2_wasm_runtime.a`, `libstd_*.a`, `baml_wasm_compiler.wasm`, and `native-libs.json`). When a release manifest includes `target_libs["wasm32-unknown-unknown"]`, WebAssembly builds (`baml build --wasm`, `--recipe`, or `--target wasm32-unknown-unknown`, as well as `baml run` / `baml test` with `--wasm` or `--recipe`) download it lazily into the installed toolchain on first use.

## Prerequisites

| Building | Needs |
|---|---|
| Pure-BAML native programs for the host | A system linker: Xcode Command Line Tools (`cc`) on macOS; `cc` (gcc or clang) on Linux; `lld-link` on `PATH` or Visual Studio Build Tools (MSVC C++ workload, `link.exe`, auto-discovered if not on `PATH`) on Windows. Override with `BAML_CC` (or `CC` on non-Windows host builds). |
| Projects with `rust` items | The above, plus Rust via [rustup](https://rustup.rs). `baml-cli` pins the Rust version that built the release (currently `1.100.1`, matching `baml_language/rust-toolchain.toml`) and invokes `rustup run --install` on first use. Without rustup, set `BAML_RUSTC` to a `rustc` of that exact version with `cargo` on `PATH`. Cargo downloads crates.io dependencies on the first build when needed. With `--offline`, neither Cargo nor rustup downloads anything, so the pinned Rust toolchain and any cross-compilation target stdlib must already be installed. Homebrew's `rustup` keeps `cargo` in `$(brew --prefix rustup)/bin`, which must be on `PATH`. |

## Cross-compiling (`--target <triple>`)

Each release archive ships only its own target's `lib/<target>/`. Running `baml build --target <triple>` for another supported release target lazily downloads that target's `lib/<target>/` from the same release manifest once and installs it into the toolchain directory.

| From → to | Linker | Extra requirements |
|---|---|---|
| macOS → other macOS arch | Apple `cc -arch` | For `rust` items: rustup installs `<target>` automatically (with `--offline`, run `rustup target add <target> --toolchain <version>` first) |
| any → `*-linux-musl` | `rust-lld` from rustup (or `ld.lld` on `PATH`, or `BAML_LLD`) | `rustup` or `ld.lld` (the musl sysroot is downloaded with `lib/<target>/`); for `rust` items, rustup installs `<target>` automatically |
| any → `*-linux-gnu` | `rust-lld` from rustup (or `ld.lld` on `PATH`, or `BAML_LLD`), or `BAML_CC` | Supply a target glibc sysroot via `BAML_SYSROOT` (or an external cross-linker via `BAML_CC`); for zero-setup static Linux cross-builds, target `*-unknown-linux-musl` |
| any → `*-windows-msvc` | None bundled | Set `BAML_CC` to an MSVC-compatible cross-linker |

Host builds on Linux go through `cc`. If rustup has the pinned Rust version, `cc` links with its `rust-lld`, which is faster, and with its own linker if that fails or if `BAML_CC` or `CC` is set.

`baml-lld` is not shipped in toolchain archives because `rust-lld` depends on LLVM's shared library (~100 MB) and rustup already provides it (`baml-cli` checks `BAML_LLD`, an optional `baml-lld`, rustup's `rust-lld`, and `ld.lld` on `PATH`).

## Release verification

`.github/workflows/verify2-native-toolchain.reusable.yaml` runs in `.github/workflows/release-baml-language.yml` and gates the `all-builds` job before anything publishes. On each covered platform it invokes `scripts/baml-verify-native-release`, which:

1. serves the candidate wrapper and toolchain archives from a local loopback manifest server,
2. installs them into an empty `BAML_HOME` using `scripts/install.sh` (`scripts/install.ps1` on Windows),
3. copies `examples/rust_ext` outside the checkout (the CI job uses a sparse checkout with no `baml_language/`) and scrubs development overrides (`BAML_RUST_SDK_DIR`, `BAML_RUNTIME_LIB`, `BAML_NATIVE_STD_LIB_DIR`, `BAML_TOOLCHAIN_DIR`, `BAML_SYSROOT`, `BAML_LLD`, `BAML_CC`, etc.),
4. for `packages/pkg_regex`, `packages/pkg_io`, and `apps/app`, runs `check`, `test`, `run main`, and `build -o <bin>`, then executes the built binary and checks its output.

Passing `--verify-wasm` (or supplying a `baml-language-<version>-wasm32-unknown-unknown.tar.gz` archive) also verifies lazy `wasm32-unknown-unknown` target-libs installation and `--target wasm32-unknown-unknown`, `--wasm`, `--recipe cloudflare-workers`, and `--recipe node-wasm` builds, runs, and tests (including dynamic `reflect.Package.compile` via `baml_wasm_compiler.wasm`).

| Platform / job | Status |
|---|---|
| `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | required |
| `x86_64-pc-windows-msvc` | runs, best-effort (`continue-on-error`) |
| `aarch64-apple-darwin` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-build (`pure_baml`, `stdlib_cross` with `baml.fs`+`baml.http`, `pkg_regex`), executed on Linux x86_64 and arm64 | runs, best-effort |
| `x86_64-unknown-linux-gnu` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-build, executed on Linux x86_64 and arm64 | runs, best-effort |
| `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` (native host) | not run natively (exercised as cross-build targets above; archives pass the layout check) |
| `aarch64-pc-windows-msvc` | not run: no native verification job; archive still passes the layout check |

To verify a published release directly against the public manifest instead of local archives:

```sh
python3 scripts/baml-verify-native-release \
  --target aarch64-apple-darwin \
  --version <version> \
  --manifest-base-url https://pkg.boundaryml.com/manifest/v1
```

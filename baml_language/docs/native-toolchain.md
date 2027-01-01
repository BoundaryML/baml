# Native builds from an installed toolchain

Native compilation lowers BAML to machine code with Cranelift and links it with prebuilt Rust static archives. Pure BAML programs need nothing but the installed toolchain, for the host and for every other release target:

- `baml build`, `baml run`, and `baml test` use the native backend by default (pass `--wasm`, `--recipe`, or `--target wasm32-unknown-unknown` where supported for WebAssembly, or `baml build --shared` for a native shared library).
- `baml check --native` opts into checking that BAML code compiles to machine code (and `baml check --rust` runs `cargo check` on the project's Rust crates).

Projects that declare `rust function` / `rust class` items (or depend on packages that do, such as `examples/rust_ext`) also compile their Rust crates with Cargo against the bundled BAML Rust SDK.

## What a toolchain archive ships

Each `baml-language-<version>-<target>` release archive (for the targets in `release/platforms.json`), installed at `$BAML_HOME/toolchains/<version>/`, contains:

| Path | Used for |
|---|---|
| `bin/baml-cli` (`baml-cli.exe` on Windows) | the compiler and CLI |
| `bin/baml-lld` (`baml-lld.exe` on Windows) | the LLVM linker, built by `scripts/baml-lld`; it runs on this archive's target and links for all of them |
| `lib/<target>/libbex2_runtime.a` (`bex2_runtime.lib` on Windows) | runtime static archive linked into every native binary |
| `lib/<target>/libbaml_native_compiler.a` (`baml_native_compiler.lib` on Windows) | native dynamic-compiler static archive, linked only when a program uses `reflect.Package.compile` |
| `lib/<target>/libstd_<capability>.a` (`std_<capability>.lib` on Windows) | one per native stdlib crate (`std_fs`, `std_http`, …), linked when a program uses it |
| `lib/<target>/native-libs.json` | manifest listing the runtime, compiler, and stdlib archives, and the files of `sysroot/` |
| `lib/<target>/sysroot/` (macOS, Linux glibc and Windows targets) | stub libraries that say which system library has each symbol our archives import, and the startup code a program needs; the real libraries load at run time |
| `lib/<target>/sysroot/` (Linux musl targets) | self-contained musl CRT objects, `libc.a`, LLVM `compiler-rt` `crtbegin`/`crtend`, and `libunwind.a` (MIT + Apache-2.0 with LLVM-exception) for zero-setup static Linux cross-linking |
| `rust/` | standalone Rust SDK: `baml_native_rt` and its internal dependency closure, plus `rust-toolchain.toml` |
| `assets/baml-vscode.vsix` | bundled VS Code extension package for `baml ide install` |
| `licenses/baml-lld.txt` | licenses of the code in `baml-lld` |
| `VERSION`, `LICENSE` | canonical release version (used by `baml-cli` to verify the installed toolchain root before lazily downloading additional target libraries) and license file |

`baml-cli` discovers these beside its own executable (or via `BAML_TOOLCHAIN_DIR` / `$BAML_HOME/toolchains/<version>/`), so an installed toolchain needs no environment variables. Generated Cargo crates under `.baml/rust/` reference the SDK by absolute path; `baml-cli` writes `.baml/.gitignore` (`*`) and `Cargo.lock` records no path-dependency paths, so nothing machine-specific is committed.

The native archives and SDK are built and validated by `scripts/baml-native-toolchain` (`build-libs`, `stage-sdk`, `check`), invoked from `.github/workflows/build2-toolchain.reusable.yaml`. For Linux musl targets, `build-libs` copies Rust's self-contained musl sysroot (`lib/rustlib/<target>/lib/self-contained`) and strips debug info from the archives and sysroot objects.

For the other targets, `build-libs` calls the target's module in `scripts/link_stubs` (`linux_gnu.py`, `macos.py` or `windows.py`). Its `stage(target, lib_dir, out_dir)` reads the undefined symbols of the staged archives and writes `sysroot/`. No file comes from Apple's or Microsoft's SDK, glibc or gcc. When an archive starts to import a symbol that the module cannot place, the build fails and names it. On a machine with glibc 2.38 or newer, a local `*-linux-gnu` build fails that way unless `BAML_LINK_STUBS_GLIBC` is set to that glibc version; its programs then need it too. `check` then requires every file that `native-libs.json` lists, and `bin/baml-lld` in a complete toolchain.

`scripts/baml-native-toolchain` also supports `--target wasm32-unknown-unknown` to stage `lib/wasm32-unknown-unknown/` (`libbex2_wasm_runtime.a`, `libstd_*.a`, `baml_wasm_compiler.wasm`, and `native-libs.json`). When a release manifest includes `target_libs["wasm32-unknown-unknown"]`, WebAssembly builds (`baml build --wasm`, `--recipe`, or `--target wasm32-unknown-unknown`, as well as `baml run` / `baml test` with `--wasm` or `--recipe`) download it lazily into the installed toolchain on first use.

## Prerequisites

| Building | Needs |
|---|---|
| Pure-BAML native programs, for any target | Nothing else: `baml-lld` and `lib/<target>/sysroot/` come with the toolchain. |
| Projects with `rust` items | A system linker: Xcode Command Line Tools (`cc`) on macOS; `cc` (gcc or clang) on Linux; `lld-link` on `PATH` or Visual Studio Build Tools (MSVC C++ workload, `link.exe`, auto-discovered if not on `PATH`) on Windows. Override it with `BAML_CC` (or `CC` on non-Windows hosts). Also Rust via [rustup](https://rustup.rs). `baml-cli` pins the Rust version that built the release (currently `1.100.1`, matching `baml_language/rust-toolchain.toml`) and invokes `rustup run --install` on first use. Without rustup, set `BAML_RUSTC` to a `rustc` of that exact version with `cargo` on `PATH`. Cargo downloads crates.io dependencies on the first build when needed. With `--offline`, neither Cargo nor rustup downloads anything, so the pinned Rust toolchain and any cross-compilation target stdlib must already be installed. Homebrew's `rustup` keeps `cargo` in `$(brew --prefix rustup)/bin`, which must be on `PATH`. |

## Which linker a build uses

The first row that applies:

| Build | Linker |
|---|---|
| WebAssembly | `BAML_LLD`, or `rust-lld` from rustup when the Rust version that built the archives is installed, because it links them over twice as fast. Otherwise the toolchain's `baml-lld`, with the same output. |
| `BAML_CC` is set | That command, as a C compiler driver (macOS, Linux) or an MSVC-style linker (Windows). It brings its own system libraries. |
| Pure BAML, for the host, with an archive from outside the toolchain (`--boundary-lib`, `--runtime-lib`, `--std-lib-dir`, or their variables) | The system linker, unless `BAML_LLD` or `BAML_SYSROOT` is set. The stubs only have what the toolchain's own archives import. Linux musl uses the next row, as its sysroot has all of libc. |
| Other pure BAML | `BAML_LLD`, or the toolchain's `baml-lld`, with `BAML_SYSROOT`, or `lib/<target>/sysroot/` |
| `rust` items, for the host | The system linker, or the one in `CC` (not on Windows). Linux uses `BAML_LLD` when that is set. |
| `rust` items, for another target | See [Cross-compiling](#cross-compiling---target-triple). |

- Builds that use `baml-lld` ignore `CC`, which often names a compiler for something else.
- `BAML_LLD` names any LLVM linker: a program called `ld.lld`, `ld64.lld` or `lld-link` is used as that linker, and any other name is called with `-flavor`.
- `BAML_SYSROOT` holds libraries for the target: on Linux, startup objects and libc; on macOS, an SDK; on Windows, a folder of `.lib` files, all of which are linked.
- `baml-lld` uses no libraries of Visual Studio or Xcode, so a program links the same way on every machine.
- If an installed toolchain lacks `baml-lld` or the sysroot, the build fails and says how to repair it. A source checkout has neither until `scripts/baml-native-toolchain` stages them, so its host builds use the system linker instead.

`baml build --shared` links in the same way.

## Cross-compiling (`--target <triple>`)

Each release archive ships only its own target's `lib/<target>/`. Running `baml build --target <triple>` for another supported release target lazily downloads that target's `lib/<target>/`, with its `sysroot/`, from the same release manifest once and installs it into the toolchain directory. `baml-lld` is the host's own and is not downloaded again.

Pure BAML programs need nothing else, from any host to any target. For projects with `rust` items:

| From → to | Linker | Extra requirements |
|---|---|---|
| macOS → other macOS arch | Apple `cc -arch` | rustup installs `<target>` automatically (with `--offline`, run `rustup target add <target> --toolchain <version>` first) |
| any → `*-linux-musl` | `rust-lld` from rustup (or `BAML_LLD`) | rustup installs `<target>` automatically |
| any → `*-linux-gnu` | `rust-lld` from rustup (or `BAML_LLD`), or `BAML_CC` | The bundled stubs have only what BAML itself imports. If the Rust code needs more of glibc, supply a sysroot via `BAML_SYSROOT` (or an external cross-linker via `BAML_CC`) |
| any → `*-windows-msvc`, or another system → macOS | None | Set `BAML_CC` to a cross-linker for the target |

## Release verification

`.github/workflows/verify2-native-toolchain.reusable.yaml` runs in `.github/workflows/release-baml-language.yml` and gates the `all-builds` job before anything publishes. On each covered platform it invokes `scripts/baml-verify-native-release`, which:

1. serves the candidate wrapper and toolchain archives from a local loopback manifest server,
2. installs them into an empty `BAML_HOME` using `scripts/install.sh` (`scripts/install.ps1` on Windows),
3. copies `examples/rust_ext` outside the checkout (the CI job uses a sparse checkout with no `baml_language/`) and scrubs development overrides (`BAML_RUST_SDK_DIR`, `BAML_RUNTIME_LIB`, `BAML_NATIVE_STD_LIB_DIR`, `BAML_TOOLCHAIN_DIR`, `BAML_SYSROOT`, `BAML_LLD`, `BAML_CC`, etc.),
4. for `packages/pkg_regex`, `packages/pkg_io`, and `apps/app`, runs `check`, `test`, `run main`, and `build -o <bin>`, then executes the built binary and checks its output,
5. builds the pure BAML programs in `scripts/cross_link_fixtures` with no compiler on `PATH`, which only the bundled `baml-lld` and `sysroot/` can link, then runs them and checks their output.

Passing `--verify-wasm` (or supplying a `baml-language-<version>-wasm32-unknown-unknown.tar.gz` archive) also verifies lazy `wasm32-unknown-unknown` target-libs installation and `--target wasm32-unknown-unknown`, `--wasm`, `--recipe cloudflare-workers`, and `--recipe node-wasm` builds, runs, and tests (including dynamic `reflect.Package.compile` via `baml_wasm_compiler.wasm`).

| Platform / job | Status |
|---|---|
| `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | required |
| `x86_64-pc-windows-msvc` | runs, best-effort (`continue-on-error`) |
| `aarch64-apple-darwin` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-build (`pure_baml`, `stdlib_cross` with `baml.fs`+`baml.http`, `pkg_regex`), executed on Linux x86_64 and arm64 | runs, best-effort |
| `x86_64-unknown-linux-gnu` → `x86_64-unknown-linux-musl` & `aarch64-unknown-linux-musl` cross-build, executed on Linux x86_64 and arm64 | runs, best-effort |
| macOS arm64, Linux x86_64 and Windows x86_64 hosts with no compiler, linker or SDK → each macOS, linux-gnu and windows-msvc target (18 pairs), run on the target | runs, best-effort |
| `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` (native host) | not run natively (exercised as cross-build targets above; archives pass the layout check) |
| `aarch64-pc-windows-msvc` (native host) | not run as a build host; programs built for it run on a `windows-11-arm` runner |

To verify a published release directly against the public manifest instead of local archives:

```sh
python3 scripts/baml-verify-native-release \
  --target aarch64-apple-darwin \
  --version <version> \
  --manifest-base-url https://pkg.boundaryml.com/manifest/v1
```

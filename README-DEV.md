# Development Setup Guide

This guide covers setting up your local BAML development environment and running common workflows across the Rust (`baml_language/`) and TypeScript (`typescript2/`) workspaces.

## Quick Start

```bash
# Clone the repository
git clone https://github.com/BoundaryML/baml.git
cd baml

# Install rustup if you do not already have it and activate Cargo in this shell
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

# Install mise (if needed), trust mise.toml, and install pinned tools
./scripts/setup-dev.sh

# Reload your shell (or open a new terminal) so mise and direnv are on PATH,
# ensure your shell has the direnv hook (e.g. `eval "$(direnv hook zsh)"` or
# `eval "$(direnv hook bash)"`), then allow .envrc and install root JS deps
direnv allow
pnpm install

# Optional: install pre-commit hooks (prek is installed by mise)
prek install

# Verify the Rust workspace builds and passes library unit tests
cd baml_language
cargo nextest run --lib --workspace
```

## Toolchain & Environment

Three tools manage the local development environment:

- **[mise](https://mise.jdx.dev/)** — installs and pins every non-Rust tool (Go, Python, `uv`, Ruby, Node.js, `pnpm`, Java, Gradle, .NET, Clang/CMake/Ninja, `protoc`, `sccache`, `wasm-pack`, `cargo-nextest`, `cargo-insta`, `prek`, etc.). See [`mise.toml`](./mise.toml) for the exact pinned versions.
- **[direnv](https://direnv.net/)** — loads [`.envrc`](./.envrc), which activates `mise`, adds `tools/` to `PATH`, configures `baml-sccache` as `RUSTC_WRAPPER` (on POSIX; or the native `tools_sccache` wrapper on Windows once built), sets `DO_NOT_TRACK=1`, and configures `.gitconfig`.
- **[rustup](https://rustup.rs/)** — manages the Rust toolchain. Rust is intentionally not in `mise.toml`; [`baml_language/rust-toolchain.toml`](./baml_language/rust-toolchain.toml) pins the channel, `wasm32-unknown-unknown` target, and `clippy` / `rust-analyzer` / `rustfmt` components.

### Rust Workspace Toolchain

Because the Rust toolchain pin lives in `baml_language/rust-toolchain.toml`, run `cargo` / `rustc` commands from inside `baml_language/` so `rustup` automatically selects and installs the pinned toolchain on first use. Commands run from the repository root must explicitly select a toolchain or run inside `baml_language/`.

### Common `mise` Commands

```bash
mise trust            # Trust mise.toml after changes
mise install          # Install or sync all tools declared in mise.toml
mise list             # List installed tools
mise current          # Show active tool versions in the current directory
mise where <tool>     # Print the install path for a tool
mise doctor           # Diagnose PATH or tool-version issues
```

## Platform & Manual Setup Notes

If you cannot run `./scripts/setup-dev.sh`, install `rustup` and `mise`, then run `mise trust && mise install` from the repo root. Refer to [`mise.toml`](./mise.toml) and [`baml_language/rust-toolchain.toml`](./baml_language/rust-toolchain.toml) for exact tool versions.

- **macOS:** `./scripts/setup-dev.sh` installs `libyaml` and `openssl@3` via Homebrew (if `brew` is available, required for Ruby) and `bundler` via `gem`. Xcode Command Line Tools provide the system C linker driver (`cc`) required for native builds.
- **Linux:** Install your distribution's standard C/C++ build tools (including a system linker driver `cc` via GCC or Clang for native builds) and OpenSSL/libyaml development headers if building Ruby extensions.
- **Windows:** Native builds require `lld-link` on `PATH` or Visual Studio Build Tools (MSVC C++ workload, `link.exe`). See [`baml_language/docs/native-toolchain.md`](./baml_language/docs/native-toolchain.md) for details.
- **Root vs. `typescript2/` JS dependencies:** Root [`pnpm-workspace.yaml`](./pnpm-workspace.yaml) covers `baml_language/crates/baml_cli` (installed by root `pnpm install`). The VS Code extension, grammars, docs, and web apps live in a separate workspace under `typescript2/` with its own `pnpm install`.

## Development Workflow

### Rust Workspace (`baml_language/`)

The compiler (`compiler2`), BEX2 native Cranelift and WebAssembly runtimes, `baml-cli`, LSP server (`baml_lsp_server`), and host-language SDK code generators and runtimes (`sdks/`) live in `baml_language/`.

Run the following commands from `baml_language/`:

```bash
# Fast library unit tests across the workspace
cargo nextest run --lib --workspace

# Or with plain cargo test
cargo test --lib

# Unit tests for a single crate
cargo nextest run --lib -p baml_compiler2_hir_ty

# Full test suite (nextest runs the bex2_runtime_lib setup script from .config/nextest.toml)
cargo nextest run --workspace

# CLI end-to-end tests that require prebuilt native runtime archives (uses nextest setup scripts)
cargo nextest run -p baml_cli --test pack_native_e2e --test rust_packages_e2e

# Release build
cargo build --release
```

Workspace maintenance tasks are defined in [`baml_language/mise.toml`](./baml_language/mise.toml) (run from `baml_language/`):

```bash
mise run fmt                # Format Rust code with the repo's import grouping rules
mise run clippy             # Run workspace clippy with -D warnings
mise run clippy-fix         # Auto-fix clippy warnings
mise run clippy-wasm        # Run WASM clippy check across WASM-enabled crates
mise run stow               # Validate/fix workspace crate dependency layout (cargo-stow)
mise run insta-update       # Update insta snapshots (INSTA_UPDATE=always)
mise run fmt-stdlib         # Format BAML standard library sources
mise run validate-markdown  # Validate markdown files in baml_language/
```

Key references in `baml_language/`:

- [`baml_language/ARCHITECTURE.md`](./baml_language/ARCHITECTURE.md) — compiler pipeline, layer boundaries, and design invariants.
- [`baml_language/TEST_INSTRUCTIONS.md`](./baml_language/TEST_INSTRUCTIONS.md) — test organization, BAML `test` blocks, and snapshot-testing workflow.
- [`baml_language/sdks/README.md`](./baml_language/sdks/README.md) — native SDK code generators (Python, TypeScript, Go, Rust), `baml bridge`, and SDK test commands.
- [`baml_language/docs/native-toolchain.md`](./baml_language/docs/native-toolchain.md) — native Cranelift & WebAssembly compilation, cross-compiling, and toolchain archive layout.
- [`baml_language/ENV_VARS.md`](./baml_language/ENV_VARS.md) — environment variable conventions and reference.
- [`baml_language/TYPE_SYSTEM.md`](./baml_language/TYPE_SYSTEM.md) — BAML type system specification.

### TypeScript Workspace (`typescript2/`)

The VS Code extension (`app-vscode-ext`), grammars (`pkg-grammar`, `pkg-grammar-hljs`, `pkg-grammar-treesitter`), shared LSP helpers (`pkg-lsp`), developer docs (`app-developer-docs`), website (`app-website`), and supporting web apps (`app-beps`, `app-product-metrics`, `app-speedtest`) live in `typescript2/`.

```bash
cd typescript2
pnpm install
pnpm build         # Build workspace packages via Turborepo
pnpm typecheck     # Type-check all packages
pnpm format        # Check formatting/linting with Biome (pnpm format:fix to autofix)
pnpm test          # Run workspace tests
```

See [`typescript2/README.md`](./typescript2/README.md) for VS Code extension watch/debug workflows (`pnpm dev:vscode`) and local VSIX packaging/installation (`pnpm vscode:package`, `pnpm vscode:install`).

### Pre-Commit Hooks (`prek`)

This repository uses `prek` (configured in [`.pre-commit-config.yaml`](./.pre-commit-config.yaml)) for local pre-commit checks (`cargo fmt`, `cargo clippy`, `cargo stow`, `baml fmt` on stdlib sources, markdown validation, grammar sync, and `main` branch protection).

```bash
prek install             # Install the git pre-commit hook
prek run --all-files     # Run all hooks manually
```

## IDE Setup

- **VS Code / Cursor:** Open [`baml_language.code-workspace`](./baml_language.code-workspace) to load both `baml_language/` and `typescript2/` with preconfigured `rust-analyzer` settings, build tasks, and the VS Code extension debug launch configuration.
- **IntelliJ / RustRover:**
  - Rust: managed by `rustup` (locate via `rustup show home`).
  - Other toolchains (Go, Python, Node, Java, Ruby, .NET): locate exact `mise` install paths with `mise where <tool>` (under `~/.local/share/mise/installs/`).

## Troubleshooting

### `mise` & `direnv`

- **`mise: command not found`:** `./scripts/setup-dev.sh` installs `mise` to `~/.local/bin`. Ensure `~/.local/bin` is in your `PATH` and reload your shell (`source ~/.bashrc` or `source ~/.zshrc`).
- **`mise trust required`:** Run `mise trust` in the repository root.
- **Tool version conflicts or stale shims:** Run `mise doctor` to inspect active paths, or `mise install --force` to reinstall tools.
- **`.envrc` not loaded:** Ensure `direnv` is hooked into your shell and run `direnv allow` in the repository root.

### Language & Build Issues

- **Rust compilation or toolchain mismatch:** Run `rustc --version` inside `baml_language/` to confirm it matches [`baml_language/rust-toolchain.toml`](./baml_language/rust-toolchain.toml). If builds behave strangely, check `sccache --show-stats` or run `cargo clean`.
- **CLI or Cranelift integration test failures under `cargo test`:** Use `cargo nextest run` instead of `cargo test` for `baml_cli` integration tests and `cranelift_e2e` — their setup script that builds the `bex2_runtime` and `std_*` static archives is defined in [`baml_language/.config/nextest.toml`](./baml_language/.config/nextest.toml).
- **Go module issues:** Run `go clean -modcache`.
- **Python / `uv` issues:** Run `uv cache clean` and `uv sync --reinstall`.
- **Ruby / bundler issues:** Run `bundle clean --force` and `bundle install --force`.

## Keeping Your Environment Updated

When tool versions or dependencies change upstream:

```bash
git pull
mise install
```

Re-run `./scripts/setup-dev.sh` anytime to re-verify tools, then ensure `mise` is activated and run `pnpm install` from the repository root (plus `pnpm install` inside `typescript2/` when TypeScript workspace dependencies change).

## Getting Help

1. Read [CONTRIBUTING.md](./CONTRIBUTING.md).
2. Search existing [GitHub issues](https://github.com/BoundaryML/baml/issues).
3. Ask in the `#contributing` channel on [Discord](https://discord.gg/BTNBeXGuaS).

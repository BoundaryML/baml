# Development Setup Guide

This guide covers setting up your local BAML development environment and running common workflows across the Rust (`baml_language/`) and TypeScript (`typescript2/`) workspaces.

## Quick Start

```bash
# Clone the repository
git clone https://github.com/BoundaryML/baml.git
cd baml

# Install rustup if you do not already have it
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Install mise (if needed), trust mise.toml, install tools, and run root pnpm install
./scripts/setup-dev.sh

# Reload your shell (or open a new terminal) so mise is on PATH, then allow .envrc
direnv allow

# Optional: install pre-commit hooks (prek is installed by mise)
prek install

# Verify the Rust workspace builds and passes unit tests
cd baml_language
cargo nextest run --lib --workspace --exclude 'sdk_test_*' --exclude baml_bridge
```

## Toolchain & Environment

Three tools manage the local development environment:

- **[mise](https://mise.jdx.dev/)** — installs and pins every non-Rust tool (Go, Python, `uv`, Ruby, Node.js, `pnpm`, Java, Gradle, .NET, Clang/CMake/Ninja, `protoc`, `sccache`, `wasm-pack`, `cargo-nextest`, `cargo-insta`, `prek`, etc.). See [`mise.toml`](./mise.toml) for the exact pinned versions.
- **[direnv](https://direnv.net/)** — loads [`.envrc`](./.envrc), which activates `mise`, adds `tools/` to `PATH`, configures `baml-sccache` as `RUSTC_WRAPPER` (on Unix), sets `DO_NOT_TRACK=1`, and configures `.gitconfig`.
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

- **macOS:** `./scripts/setup-dev.sh` installs `libyaml` and `openssl@3` via Homebrew (required for building Ruby gems/extensions) and `bundler` via `gem`. Xcode Command Line Tools provide the system C linker driver for native builds.
- **Linux:** Install your distribution's standard C/C++ build tools and OpenSSL/libyaml development headers if building Ruby or native extensions. Pure-BAML native builds (`--native`) require a system C linker driver (`cc` via GCC or Clang).
- **Root vs. `typescript2/` JS dependencies:** Root [`pnpm-workspace.yaml`](./pnpm-workspace.yaml) covers `baml_language/crates/baml_cli` and `baml_language/sdks/typescript/bridge_typescript` (installed by root `pnpm install`). The apps and editor packages live in a separate workspace under `typescript2/` with its own `pnpm install`.

## Development Workflow

### Rust Workspace (`baml_language/`)

The compiler (`compiler2`), BEX VM & native Cranelift runtime, `baml-cli`, LSP server, multi-language bridges/SDKs (`sdks/`), and SDK test harnesses (`sdk_tests/`) live in `baml_language/`.

Run the following commands from `baml_language/`:

```bash
# Fast library unit tests (excluding SDK harnesses and baml_bridge, which need setup scripts)
cargo nextest run --lib --workspace --exclude 'sdk_test_*' --exclude baml_bridge

# Or with plain cargo test (build bridge_cffi first if testing baml_bridge)
cargo build -p bridge_cffi
cargo test --lib --workspace --exclude 'sdk_test_*'

# Unit tests for a single crate
cargo nextest run --lib -p bex_project

# SDK harnesses (nextest automatically runs per-language setup scripts from .config/nextest.toml)
cargo nextest run -p 'sdk_test_*'
cargo nextest run -p sdk_test_typescript

# CLI end-to-end tests that require packed host/runtime artifacts (uses nextest setup scripts)
cargo nextest run -p baml_cli --test pack_e2e --test pack_native_e2e

# Check browser WASM compatibility
cargo check --target wasm32-unknown-unknown -p bridge_wasm

# Release build
cargo build --release
```

Workspace maintenance tasks are defined in [`baml_language/mise.toml`](./baml_language/mise.toml) (run from `baml_language/`):

```bash
mise run fmt             # Format Rust code with the repo's import grouping rules
mise run clippy          # Run workspace clippy with -D warnings
mise run clippy-fix      # Auto-fix clippy warnings
mise run clippy-wasm     # Run WASM clippy check across WASM-enabled crates
mise run stow            # Validate/fix workspace crate dependency layout (cargo-stow)
mise run insta-update    # Update insta snapshots (INSTA_UPDATE=always)
mise run fmt-stdlib      # Format BAML standard library sources
mise run fmt-cpp         # Format hand-written C++ SDK sources with clang-format
mise run type-quiz-test  # Run the offline type-quiz conformance suite
```

Key references in `baml_language/`:

- [`baml_language/ARCHITECTURE.md`](./baml_language/ARCHITECTURE.md) — compiler pipeline, layer boundaries, and design invariants.
- [`baml_language/TEST_INSTRUCTIONS.md`](./baml_language/TEST_INSTRUCTIONS.md) — test organization and snapshot-testing workflow.
- [`baml_language/docs/native-toolchain.md`](./baml_language/docs/native-toolchain.md) — native `--native` compilation, cross-compiling, and toolchain archive layout.
- [`baml_language/ENV_VARS.md`](./baml_language/ENV_VARS.md) — environment variable conventions and reference.
- [`baml_language/TYPE_SYSTEM.md`](./baml_language/TYPE_SYSTEM.md) — BAML type system specification.

### TypeScript Workspace (`typescript2/`)

The VS Code extension (`app-vscode-ext`), webview (`app-vscode-webview`), standalone playground (`app-promptfiddle`), grammars (`pkg-grammar*`), developer docs (`app-developer-docs`), and website (`app-website`) live in `typescript2/`.

```bash
cd typescript2
pnpm install
pnpm build:wasm    # Build bridge_wasm into pkg-playground/wasm
pnpm build         # Build workspace packages via Turborepo
pnpm typecheck     # Type-check all packages
pnpm format        # Check formatting/linting with Biome (pnpm format:fix to autofix)
pnpm test          # Run workspace tests
```

See [`typescript2/README.md`](./typescript2/README.md) for VS Code extension dev/watch workflows, VSIX packaging, and Playwright browser test instructions.

### Pre-Commit Hooks (`prek`)

This repository uses `prek` (configured in [`.pre-commit-config.yaml`](./.pre-commit-config.yaml)) for local pre-commit checks (`cargo fmt`, `cargo clippy`, `cargo stow`, `clang-format`, `baml fmt`, grammar sync, and branch protection).

```bash
prek install             # Install the git pre-commit hook
prek run --all-files     # Run all hooks manually
```

See [`docs/git-hooks.md`](./docs/git-hooks.md) for skipping specific hooks and troubleshooting.

## IDE Setup

- **VS Code / Cursor:** Open [`baml_language.code-workspace`](./baml_language.code-workspace) to load both `baml_language/` and `typescript2/` with preconfigured `rust-analyzer` settings, build tasks, and the VS Code extension debug launch configuration.
- **IntelliJ / RustRover:**
  - Rust: managed by `rustup` (locate via `rustup show home`).
  - Other SDKs (Go, Python, Node, Java, Ruby, .NET): locate exact `mise` install paths with `mise where <tool>` (under `~/.local/share/mise/installs/`).

## Troubleshooting

### `mise` & `direnv`

- **`mise: command not found`:** `./scripts/setup-dev.sh` installs `mise` to `~/.local/bin`. Ensure `~/.local/bin` is in your `PATH` and reload your shell (`source ~/.bashrc` or `source ~/.zshrc`).
- **`mise trust required`:** Run `mise trust` in the repository root.
- **Tool version conflicts or stale shims:** Run `mise doctor` to inspect active paths, or `mise install --force` to reinstall tools.
- **`.envrc` not loaded:** Ensure `direnv` is hooked into your shell and run `direnv allow` in the repository root.

### Language & Build Issues

- **Rust compilation or toolchain mismatch:** Run `rustc --version` inside `baml_language/` to confirm it matches [`baml_language/rust-toolchain.toml`](./baml_language/rust-toolchain.toml). If builds behave strangely, check `sccache --show-stats` or run `cargo clean`.
- **SDK or CLI E2E test failures under `cargo test`:** Use `cargo nextest run` instead of `cargo test` for `sdk_test_*`, `baml_bridge`, `pack_e2e`, `pack_native_e2e`, and `rust_packages_e2e` — their required setup scripts are defined in [`baml_language/.config/nextest.toml`](./baml_language/.config/nextest.toml).
- **Go module issues:** Run `go clean -modcache`.
- **Python / `uv` issues:** Run `uv cache clean` and `uv sync --reinstall`.
- **Ruby / bundler issues:** Run `bundle clean --force` and `bundle install --force`.

## Keeping Your Environment Updated

When tool versions or dependencies change upstream:

```bash
git pull
mise install
```

Re-run `./scripts/setup-dev.sh` anytime to re-verify tools and root `pnpm` dependencies, and run `pnpm install` inside `typescript2/` when TypeScript workspace dependencies change.

## Getting Help

1. Read [CONTRIBUTING.md](./CONTRIBUTING.md).
2. Search existing [GitHub issues](https://github.com/BoundaryML/baml/issues).
3. Ask in the `#contributing` channel on [Discord](https://discord.gg/BTNBeXGuaS).

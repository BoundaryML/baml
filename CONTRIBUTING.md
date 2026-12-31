# Contributing to BAML

Thanks for your interest in contributing to BAML! We appreciate all the help we
can get in building a fast, native programming language for AI agents and
applications.

Please join our [Discord](https://discord.gg/BTNBeXGuaS) and introduce yourself
in the `#contributing` channel. Let us know what you're interested in working
on, and we can help you get started.

## AI Usage

We welcome and encourage contributors to use AI to support BAML development.
However, due to excessive spam on our repository, robot-generated **drive-by
pull requests will be rejected**.

Please remember that BAML is maintained by humans and is used in production for
critical workloads. We expect contributors to understand and verify their
changes and engage with us on Discord, issues, or pull requests.

## Repository Layout

- **`baml_language/`** — Rust Cargo workspace for the compiler (`compiler2`),
  BEX2 native Cranelift runtime and WASM backend, `baml-cli`, LSP server
  (`baml_lsp_server`), SDK code generators and host runtimes (`sdks/`), and CLI
  wrapper (`wrapper/`). See
  [`baml_language/ARCHITECTURE.md`](./baml_language/ARCHITECTURE.md) for the
  compiler pipeline,
  [`baml_language/TEST_INSTRUCTIONS.md`](./baml_language/TEST_INSTRUCTIONS.md)
  for how tests are structured, and
  [`baml_language/sdks/README.md`](./baml_language/sdks/README.md) for SDK
  development and testing.
- **`typescript2/`** — pnpm/Turborepo workspace for the VS Code extension,
  syntax grammars, shared LSP client helpers, website, and developer docs. See
  [`typescript2/README.md`](./typescript2/README.md).

## Getting Started

See [README-DEV.md](./README-DEV.md) for full environment setup, IDE
configuration, and troubleshooting. In short:

```bash
# 1. Install rustup if you do not already have it (Rust is pinned in
#    baml_language/rust-toolchain.toml, not in mise.toml) and activate Cargo
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

# 2. Install mise (if needed), trust mise.toml, and install tools
./scripts/setup-dev.sh

# 3. Reload your shell, hook direnv if not already enabled, allow .envrc, install root JS deps, and optionally install pre-commit hooks
direnv allow
pnpm install
prek install
```

## Before Opening a Pull Request

Create a feature branch rather than committing directly to `main`.

### PR Descriptions

Before opening a PR, read
[.github/PR_DESCRIPTION_GUIDE.md](./.github/PR_DESCRIPTION_GUIDE.md). Every PR
description should show what a BAML user sees before and after the change,
copied from real runs on the base commit and your branch.

### Rust (`baml_language/`)

Run commands from inside `baml_language/` so `rustup` picks up
`baml_language/rust-toolchain.toml`:

```bash
cd baml_language

# Format and lint (tasks defined in baml_language/mise.toml)
mise run fmt
mise run clippy

# Run library unit tests
cargo nextest run --lib --workspace
# (or `cargo test --lib`)

# Run targeted crate tests as needed
cargo nextest run -p baml_tests
```

`mise run fmt` runs:

```bash
cargo fmt --all -- --config imports_granularity=Crate --config group_imports=StdExternalCrate
```

For new BAML language behavior tests, prefer adding a BAML `test` block under
`baml_language/crates/baml_tests/baml_src/` (see
[`baml_language/TEST_INSTRUCTIONS.md`](./baml_language/TEST_INSTRUCTIONS.md)).

### TypeScript (`typescript2/`)

From the repository root:

```bash
cd typescript2
pnpm install
pnpm format       # or `pnpm format:fix` to autofix with Biome
pnpm typecheck
pnpm test
```

### Pre-Commit & CI Checks (`prek`)

CI runs the hooks configured in
[`.pre-commit-config.yaml`](./.pre-commit-config.yaml) (`cargo fmt`,
`cargo clippy`, `cargo stow`, `baml fmt` for the stdlib, markdown validation,
grammar sync, and branch protection for `main`). You can run them locally from
the repository root before pushing:

```bash
# Default local pre-commit stage (includes branch protection for `main`):
prek run --all-files

# Match CI (skips `no-commit-to-branch` and includes manual-stage hooks such as `cargo-clippy-wasm`):
SKIP=no-commit-to-branch prek run --all-files --hook-stage manual
```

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

Please remember that BAML is maintained by humans and used in production for
critical workloads. We expect contributors to understand and verify their
changes and engage with us on Discord, issues, or pull requests.

## Repository Layout

- **`baml_language/`** — Rust Cargo workspace for the compiler (`compiler2`),
  BEX VM and native Cranelift runtime, `baml-cli`, LSP server, multi-language
  SDKs (`sdks/`), SDK test harnesses (`sdk_tests/`), and CLI wrapper
  (`wrapper/`). See
  [`baml_language/ARCHITECTURE.md`](./baml_language/ARCHITECTURE.md) for the
  compiler pipeline and
  [`baml_language/TEST_INSTRUCTIONS.md`](./baml_language/TEST_INSTRUCTIONS.md)
  for how tests are structured.
- **`typescript2/`** — pnpm/Turborepo workspace for the VS Code extension,
  playground webview, PromptFiddle, syntax grammars, website, and developer
  docs. See [`typescript2/README.md`](./typescript2/README.md).

## Getting Started

See [README-DEV.md](./README-DEV.md) for full environment setup, IDE
configuration, and troubleshooting. In short:

```bash
# 1. Install rustup if you do not already have it (Rust is pinned in
#    baml_language/rust-toolchain.toml, not in mise.toml)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 2. Install mise (if needed), trust mise.toml, install tools, and run root pnpm install
./scripts/setup-dev.sh

# 3. Reload your shell, allow .envrc, and optionally install git pre-commit hooks
direnv allow
prek install
```

## Before Opening a Pull Request

Create a feature branch rather than committing directly to `canary` or `main`.

### Rust (`baml_language/`)

Run commands from inside `baml_language/` so `rustup` picks up
`baml_language/rust-toolchain.toml`:

```bash
cd baml_language

# Format and lint (tasks defined in baml_language/mise.toml)
mise run fmt
mise run clippy

# Run library unit tests (excluding SDK harnesses and baml_bridge, which use nextest setup scripts)
cargo nextest run --lib --workspace --exclude 'sdk_test_*' --exclude baml_bridge

# Run targeted crate or SDK harness tests as needed
cargo nextest run -p baml_tests
cargo nextest run -p sdk_test_typescript
```

For new BAML language behavior tests, prefer adding a BAML `test` block under
`baml_language/crates/baml_tests/baml_src/` (see
[`baml_language/TEST_INSTRUCTIONS.md`](./baml_language/TEST_INSTRUCTIONS.md)).

### TypeScript (`typescript2/`)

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
`cargo clippy`, `cargo stow`, `clang-format`, `baml fmt`, grammar sync, and
branch protection). You can run them locally from the repository root before
pushing:

```bash
prek run --all-files
```

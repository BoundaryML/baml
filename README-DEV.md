# Development Setup Guide

This guide provides detailed instructions for setting up your BAML development environment.

## Quick Start

```bash
# Clone the repository
git clone https://github.com/BoundaryML/baml.git
cd baml

mise trust
pnpm setup-dev
pnpm install

# Start developing!
cd baml_language && cargo test --lib
```

## Tool Management with mise

We use [mise](https://mise.jdx.dev/) (formerly rtx) as our polyglot tool version manager. This ensures all developers use the exact same versions of tools, preventing "works on my machine" issues.

### Toolchain

Three tools manage the dev environment:

- **mise** — versions of every tool except Rust, declared in `mise.toml`.
- **direnv** — loads `.envrc`, which activates mise and sets the build
  environment.
- **rustup** — the Rust toolchain. Rust is not in `mise.toml`; `baml_language/`
  pins its version in `baml_language/rust-toolchain.toml` and rustup installs it on
  first use. See [Rust workspace toolchain](#rust-workspace-toolchain).

### What is mise?

mise is a tool version manager that can handle multiple programming languages and tools in one place. It replaces the need for nvm, rbenv, pyenv, and other version managers, except rustup.

### Configuration

Tool versions are declared in [`mise.toml`](./mise.toml); see that file for the
current set.

### Common mise Commands

```bash
# List all installed tools
mise list

# Install/update all tools to match mise.toml
mise install

# Show current tool versions
mise current

# Upgrade tools to latest versions (respecting version constraints)
mise upgrade

# Trust the configuration file (required after changes)
mise trust
```

### Rust workspace toolchain

The `baml_language/` workspace pins its Rust toolchain in `baml_language/rust-toolchain.toml`. Run commands that rely on rustup directory discovery from `baml_language/`. Commands run from the repository root must select an explicit toolchain or use a setup action that provides one.

## Manual Setup (Not Recommended)

If you prefer to install tools manually or need to understand what the setup script does:

### Required Tools

1. **Rust** — install rustup; each workspace's `rust-toolchain.toml` pins
   the version.
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

2. **Go** (1.23)
   - Download from https://golang.org/dl/
   - Install protoc-gen-go: `go install google.golang.org/protobuf/cmd/protoc-gen-go@v1.36.6`

3. **Python** (3.12)
   - Install Python 3.12
   - Install uv: `curl -LsSf https://astral.sh/uv/install.sh | sh`

4. **Ruby** (3.2.2)
   - Install Ruby 3.2.2
   - Install bundler: `gem install bundler`

5. **Node.js** (LTS)
   - Install Node.js LTS
   - pnpm will be installed via mise

### Platform-Specific Dependencies

**macOS:**
```bash
brew install libyaml openssl@3
```

**Linux:**
Dependencies vary by distribution. The setup script will guide you.

## Development Workflow

### TypeScript Workspace (`typescript2/`)

The TypeScript apps and packages (VS Code extension, webview, playground, website, developer docs) live in the `typescript2/` pnpm workspace:

```bash
cd typescript2
pnpm install
pnpm build
```

### Rust Workspace (`baml_language/`)

The compiler, engine, and LSP server live in the `baml_language/` Cargo
workspace. Common commands (run from `baml_language/`):

```bash
# Rust library tests (SDK harnesses need nextest's setup scripts)
cargo build -p bridge_cffi  # Rust bridge tests load this local engine library
cargo test --lib --workspace --exclude 'sdk_test_*'

# SDK harnesses: generates fixtures and installs each language's dependencies
cargo nextest run -p 'sdk_test_*'

# Unit tests for one crate
cargo test --lib -p bex_project

# Format with the repo's import style (fixes most lints)
cargo fmt -- --config imports_granularity="Crate" --config group_imports="StdExternalCrate"

# The LSP/runtime crates must also compile for the browser playground
cargo check --target wasm32-unknown-unknown -p bridge_wasm
```

Start with `baml_language/ARCHITECTURE.md` for the compiler pipeline and
`baml_language/TEST_INSTRUCTIONS.md` for the snapshot-test workflow. Design
documents for larger subsystems (e.g. the LSP server's locking and rebuild
pipeline) live in `docs/design/`.

### Building

```bash
# Build Rust components
cd baml_language && cargo build --release

# Build TypeScript components
cd typescript2 && pnpm build
```

## Troubleshooting

### mise Issues

**"mise: command not found"**
- The setup script installs mise to `~/.local/bin`. Make sure this is in your PATH.
- Try: `source ~/.bashrc` or `source ~/.zshrc`

**"mise trust required"**
- Run: `mise trust` in the project root

**Tool version conflicts**
- Run: `mise doctor` to diagnose issues
- Try: `mise install --force` to reinstall tools

### Language-Specific Issues

**Rust compilation errors**
- Ensure you're using the correct Rust version: `rustc --version`
- Clear cargo cache: `cargo clean`

**Go module errors**
- Clear module cache: `go clean -modcache`
- Ensure GOPATH is set correctly

**Python/uv issues**
- Clear uv cache: `uv cache clean`
- Reinstall dependencies: `uv sync --reinstall`

**Ruby/bundler issues**
- Clear bundler cache: `bundle clean --force`
- Reinstall gems: `bundle install --force`

### Getting Help

1. Check the [CONTRIBUTING.md](./CONTRIBUTING.md) guide
2. Search existing [GitHub issues](https://github.com/BoundaryML/baml/issues)
3. Ask in our [Discord #contributing channel](https://discord.gg/BTNBeXGuaS)

### IDE Setup

**VSCode:**
- Install recommended extensions when prompted
- mise tools will be automatically detected

**IntelliJ/RustRover:**
- Configure SDK paths to use mise-installed versions
- Go: `~/.local/share/mise/installs/go/1.23/`
- Rust: managed by rustup, not mise (`rustup show home`)
- Python: `~/.local/share/mise/installs/python/3.12/`
- Ruby: `~/.local/share/mise/installs/ruby/3.2.2/`

**Other IDEs:**
- Point to tool installations in `~/.local/share/mise/installs/`

## Keeping Your Environment Updated

When other developers update tool versions:

1. Pull the latest changes
2. Run: `mise install`
3. Restart your terminal/IDE if needed

The setup script can be run anytime to ensure your environment is up to date.

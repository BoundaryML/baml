# GitHub Actions — Composite Setup Actions

Shared composite actions used by workflows in `.github/workflows/`. Each action encapsulates toolchain installation, caching, or build environment setup for a specific part of the BAML stack.

## Available Actions

### `setup-mise`

Installs `mise` and tools pinned in `mise.toml`, sharing a `mise-baml3` cache scope across workflows (cache saves run on `main`; PR and merge-queue runs restore `main`'s caches when `cache: 'true'`). Keeps mise shims off `PATH` (`add_shims_to_path: false`), installs `cargo-binstall` when `install_args` is empty or includes `cargo:`, and exports `MISE_TASK_RUN_AUTO_INSTALL=false` so CI jobs explicitly declare the tools they need.

```yaml
- uses: ./.github/actions/setup-mise
  with:
    install_args: 'github:rustwasm/wasm-pack' # Optional, default: '' (installs all tools in mise.toml)
    cache: 'true'                             # Optional, default: 'true'
```

Pass the narrowest `install_args` your job needs — installing everything in `mise.toml` pulls several `cargo:*` tools that may compile from source or hit crates.io rate limits.

### `setup-rust`

Sets up the Rust toolchain for `baml_language` (including `rustfmt`, `rustup` bootstrap on Windows ARM64, `export-build-fingerprint`, and `Swatinem/rust-cache`). By default it also installs `cross` and `protoc`.

```yaml
- uses: ./.github/actions/setup-rust
  with:
    toolchain: '1.100.1'       # Optional, default: '1.100.1'
    targets: ''                # Optional, default: '' (space-separated additional Rust targets)
    workspace: 'baml_language' # Optional, default: 'baml_language'
    enable-cache: 'true'       # Optional, default: 'true'
    prefix-key: 'key-1'        # Optional, default: 'key-1'
    cache-on-failure: 'false'  # Optional, default: 'false'
    enable-wasm: 'false'       # Optional, default: 'false' (adds wasm32-unknown-unknown + wasm-pack via setup-mise)
    enable-cross: 'true'       # Optional, default: 'true' (installs pinned cross-rs via cargo install)
    skip-protoc: 'false'       # Optional, default: 'false' (runs setup-protoc unless 'true')
```

### `export-build-fingerprint`

Exports `BAML_GIT_SHA` (the full checked-out Git commit SHA) to `GITHUB_ENV`. `baml_artifact` stamps this fingerprint into every compiler and bridge build; `canary` and `dev` release channels enforce matching fingerprints and refuse to compile without a commit SHA.

Every job that builds BAML Rust crates without calling `setup-rust` must run this after checkout, and steps that build inside a container (`cross`, `maturin`) must forward `BAML_GIT_SHA` into it.

```yaml
- uses: ./.github/actions/export-build-fingerprint
```

### `setup-musl-cross`

Installs `musl-tools` via `apt-get` and exports `CC_<target>=musl-gcc` and `CARGO_TARGET_<TARGET>_LINKER=musl-gcc` (with `-` converted to `_`) to `GITHUB_ENV` for static Linux builds.

```yaml
- uses: ./.github/actions/setup-musl-cross
  with:
    target: 'x86_64-unknown-linux-musl' # Required
```

### `setup-protoc`

Downloads pinned `protoc` `23.4` directly from GitHub Releases (without querying the GitHub API), verifies its SHA-256 checksum, and adds it to `GITHUB_PATH`. Supports Linux (X64/ARM64), macOS (X64/ARM64), and Windows (X64/ARM64). Called automatically by `setup-rust` unless `skip-protoc: 'true'`.

```yaml
- uses: ./.github/actions/setup-protoc
```

### `setup-node2`

Sets up Node.js 24 and pnpm for the `typescript2/` workspace (or another working directory) and runs `pnpm install --frozen-lockfile`.

```yaml
- uses: ./.github/actions/setup-node2
  with:
    working-directory: 'typescript2' # Optional, default: 'typescript2'
    pnpm-version: '11.1.3'           # Optional, default: '11.1.3'
```

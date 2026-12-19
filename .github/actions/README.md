# GitHub Actions — Composite Setup Actions

Shared composite actions used by workflows in `.github/workflows/`. Each action encapsulates toolchain installation, caching, or build environment setup for a specific part of the BAML stack.

## Available Actions

### `setup-mise`

Installs `mise` and tools pinned in `mise.toml`, sharing a `mise-baml3` cache scope across workflows (cache saves run on `canary` and `main`). Also installs `cargo-binstall` when `install_args` is empty or includes `cargo:`, and exports `MISE_TASK_RUN_AUTO_INSTALL=false` so CI jobs explicitly declare the tools they need.

```yaml
- uses: ./.github/actions/setup-mise
  with:
    install_args: 'github:rustwasm/wasm-pack' # Optional, default: '' (installs all tools in mise.toml)
    cache: 'true'                             # Optional, default: 'true'
```

Pass the narrowest `install_args` your job needs — installing everything in `mise.toml` pulls several `cargo:*` tools that may compile from source or hit crates.io rate limits.

### `setup-rust`

Sets up the Rust toolchain for `baml_language` (including `rustfmt`, `rustup` bootstrap on Windows ARM64, `Swatinem/rust-cache`, and `export-build-fingerprint`). By default it also installs `cross` and `protoc`.

```yaml
- uses: ./.github/actions/setup-rust
  with:
    toolchain: '1.100.1'            # Optional, default: '1.100.1'
    targets: ''                     # Optional, default: '' (space-separated Rust targets)
    workspace: 'baml_language'      # Optional, default: 'baml_language'
    enable-cache: 'true'            # Optional, default: 'true'
    prefix-key: 'key-1'             # Optional, default: 'key-1'
    cache-on-failure: 'false'       # Optional, default: 'false'
    enable-wasm: 'false'            # Optional, default: 'false' (adds wasm32-unknown-unknown + wasm-pack via setup-mise)
    enable-cross: 'true'            # Optional, default: 'true' (installs pinned cross-rs via cargo install)
    skip-protoc: 'false'            # Optional, default: 'false' (runs setup-protoc unless 'true')
```

### `export-build-fingerprint`

Exports `BAML_GIT_SHA` (the full checked-out Git commit SHA) to `GITHUB_ENV`. `baml_artifact` stamps this fingerprint into every compiler and bridge build; `canary` and `dev` channels enforce matching fingerprints and refuse to compile without a commit SHA.

Every job that builds BAML Rust crates without calling `setup-rust` must run this after checkout, and steps that build inside a container (`cross`, `maturin`) must forward `BAML_GIT_SHA` into the container.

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

### `setup-node`

Sets up Node.js, pnpm, and optional Turbo build caching for the root workspace (`pnpm-lock.yaml`).

```yaml
- uses: ./.github/actions/setup-node
  with:
    node-version: '20'           # Optional, default: '20'
    pnpm-version: '9.12.0'       # Optional, default: '9.12.0'
    install-dependencies: 'true' # Optional, default: 'true'
    frozen-lockfile: 'true'      # Optional, default: 'true'
    enable-turbo-cache: 'true'   # Optional, default: 'true'
    turbo-cache-path: '.turbo'   # Optional, default: '.turbo'
```

### `setup-python`

Sets up Python and optionally `uv`. When `use-uv` is `'true'`, also installs `maturin==1.16.0` and `ruff==0.15.22` globally via `uv tool install`.

```yaml
- uses: ./.github/actions/setup-python
  with:
    python-version: '3.13' # Optional, default: '3.13'
    use-uv: 'true'         # Optional, default: 'true'
    cache: 'true'          # Optional, default: 'true' (defined in action.yml; currently unused by steps)
```

### `setup-go`

Sets up Go with `**/*.sum` module caching, optional `GOOS`/`GOARCH` cross-compilation environment variables, and optional `goimports@v0.36.0`.

```yaml
- uses: ./.github/actions/setup-go
  with:
    go-version: '1.26.10'     # Optional, default: '1.26.10'
    cache: 'true'             # Optional, default: 'true'
    install-goimports: 'true' # Optional, default: 'true'
    architecture: ''          # Optional, default: '' (e.g. 'x64', 'x86', 'arm64')
    target-os: ''             # Optional, default: '' (sets GOOS, e.g. 'linux', 'darwin', 'windows')
    target-arch: ''           # Optional, default: '' (sets GOARCH, e.g. 'amd64', 'arm64', '386')
```

### `setup-ruby`

Sets up Ruby via `ruby/setup-ruby@v1`.

```yaml
- uses: ./.github/actions/setup-ruby
  with:
    ruby-version: '3.4' # Optional, default: '3.4'
```

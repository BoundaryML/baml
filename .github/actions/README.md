# GitHub Actions - Setup Actions

This directory contains modular setup actions for the BAML project. Each action is focused on setting up a specific technology stack, allowing for better composability and caching strategies.

## Available Actions

### setup-node
Sets up Node.js with pnpm for the root workspace.

```yaml
- name: Setup Node.js
  uses: ./.github/actions/setup-node
  with:
    node-version: '20'              # Optional, default: '20'
    pnpm-version: '9.12.0'          # Optional, default: '9.12.0'
    install-dependencies: 'true'     # Optional, default: 'true'
    frozen-lockfile: 'true'          # Optional, default: 'true'
    enable-turbo-cache: 'true'       # Optional, default: 'true'
    turbo-cache-path: '.turbo'       # Optional, default: '.turbo'
```

### setup-node2
Sets up Node.js 24 with pnpm for the `typescript2/` workspace.

```yaml
- name: Setup Node.js for typescript2
  uses: ./.github/actions/setup-node2
  with:
    working-directory: 'typescript2' # Optional, default: 'typescript2'
    pnpm-version: '11.1.3'           # Optional, default: '11.1.3'
```

### setup-rust
Sets up the BAML Language Rust toolchain with caching and optional WASM support.

```yaml
- name: Setup Rust
  uses: ./.github/actions/setup-rust
  with:
    toolchain: '1.100.1'                         # Optional, default: '1.100.1'
    enable-wasm: 'false'                         # Optional, default: 'false'
    targets: 'x86_64-pc-windows-msvc'           # Optional, space-separated targets
    workspace: 'baml_language'                   # Optional, default: 'baml_language'
```

Also exports the build fingerprint (see `export-build-fingerprint`).

### export-build-fingerprint
Exports `BAML_GIT_SHA`, the checked-out commit that `baml_artifact` stamps into every compiler and bridge build. Canary builds only load artifacts from the same commit and refuse to compile without one, so every job that builds BAML Rust without `setup-rust` must run this after checkout. Steps that build in their own container (`cross`, maturin) must also forward `BAML_GIT_SHA` into it.

```yaml
- uses: ./.github/actions/export-build-fingerprint
```

### setup-ruby
Sets up Ruby for BAML Language workflows.

```yaml
- name: Setup Ruby
  uses: ./.github/actions/setup-ruby
  with:
    ruby-version: '3.4'                          # Optional, default: '3.4'
```

### setup-python
Sets up Python with optional uv package manager.

```yaml
- name: Setup Python
  uses: ./.github/actions/setup-python
  with:
    python-version: '3.13'          # Optional, default: '3.13'
    use-uv: 'false'                 # Optional, default: 'false'
    cache: 'true'                   # Optional, default: 'true'
```

### setup-go
Sets up Go with optional `protoc-gen-go` and `goimports`.

```yaml
- name: Setup Go
  uses: ./.github/actions/setup-go
  with:
    go-version: '1.26.10'           # Optional
    install-protoc-gen-go: 'true'   # Optional
    cache: 'true'                   # Optional, default: 'true'
```

### setup-mise
Installs `mise` and pinned tools from `mise.toml`, sharing a cache scope across `baml_language` workflows.

### setup-protoc
Installs a pinned `protoc` binary with SHA-256 verification.

### setup-musl-cross
Sets up musl cross-compilation toolchains for static Linux builds.

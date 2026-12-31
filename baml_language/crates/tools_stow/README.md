<div align="center">
  <h1>cargo-stow</h1>
  <p><strong>Workspace linting and structure validation for Rust monorepos</strong></p>

  <a href="https://crates.io/crates/cargo-stow"><img src="https://img.shields.io/crates/v/cargo-stow.svg" alt="crates.io"></a>
  <a href="https://crates.io/crates/cargo-stow"><img src="https://img.shields.io/crates/d/cargo-stow.svg" alt="downloads"></a>
  <a href="#license"><img src="https://img.shields.io/crates/l/cargo-stow.svg" alt="license"></a>
</div>

## Features

- **Workspace structure validation** - Enforce flat crate layouts, folder/package name matching, naming conventions, and test crate pairing
- **Workspace dependency enforcement** - Require `{ workspace = true }` declarations and flag unused entries in `[workspace.dependencies]`
- **Dependency rules** - Restrict which crates can depend on specific internal or external dependencies (glob patterns and exclusions)
- **Dependency sorting & auto-fix** - Keep dependencies grouped (internal first, then external, sorted alphabetically) and format `Cargo.toml` files with Taplo

## Installation

```bash
cargo install cargo-stow
```

When working inside the BAML repository (`baml_language/`), you can run it directly from the workspace:

```bash
cargo run -p cargo-stow -- stow          # Validate
cargo run -p cargo-stow -- stow --fix    # Auto-fix and validate
mise run stow                            # Shortcut for --fix
```

## Quick Start

```bash
cargo stow init                # Generate stow.toml in workspace root
cargo stow init --minimal      # Generate a minimal stow.toml
cargo stow                     # Validate workspace (same as --check)
cargo stow --verbose           # Validate with per-crate progress output
cargo stow --fix               # Auto-fix sortable/workspace-dep issues, then validate
```

## Why cargo-stow?

| Feature | cargo-stow | cargo-deny | cargo-machete |
|---------|:----------:|:----------:|:-------------:|
| Dependency sorting & TOML formatting | ✅ | ❌ | ❌ |
| Workspace structure & naming validation | ✅ | ❌ | ❌ |
| Dependency restriction rules | ✅ | ✅ | ❌ |
| Unused `[workspace.dependencies]` detection | ✅ | ❌ | ❌ |
| Unused per-crate dependency detection | ❌ | ❌ | ✅ |
| License & advisory checking | ❌ | ✅ | ❌ |

Use `cargo-stow` alongside `cargo-deny` and `cargo-machete` for complete workspace hygiene.

## Configuration

`cargo-stow` loads configuration from `stow.toml` at the Cargo workspace root, falling back to `[workspace.metadata.stow]` in the root `Cargo.toml`.

```toml
# Crates (glob patterns) excluded from validation and fixing
ignore_crates = ["vendored_*", "generated_*"]

# Define namespace(s) for workspace crates
[[namespaces]]
name = "myapp"
approved_prefixes = ["api", "cli"]
approved_suffixes = ["http_v2"]
test_crate_exceptions = ["myapp_tests"]
name_exceptions = { "myapp_tool" = "cargo-myapp" }

# Namespace-scoped dependency rules (apply to crates in this namespace)
[[namespaces.dependency_rules]]
pattern = { select = "runtime_*", exclude = ["runtime_types"] }
allowed_prefixes = ["cli"]
allowed_crates = ["myapp_api_server"]
regular_deps_only = true
reason = "Only CLI and server crates may depend on runtime internals."

# Global dependency rules (apply to all workspace crates)
[[dependency_rules]]
pattern = "anyhow"
allowed_crates = ["*_cli"]
regular_deps_only = true
reason = "Use thiserror for library crates."
```

### Rule Matching Notes

- `pattern` accepts either a glob string (e.g., `"anyhow"`, `"myapp_internal_*"`) or `{ select = "<glob>", exclude = ["<glob>", ...] }`.
- `allowed_prefixes` matches crates named `<ns>_<prefix>` or `<ns>_<prefix>_*` for any configured namespace.
- `allowed_crates` matches crate names using `*` glob wildcards.
- `regular_deps_only = true` restricts the check to `[dependencies]` (skipping `[dev-dependencies]` and `[build-dependencies]`).
- Test crates (`*_test`, `*_tests`) are automatically exempt from dependency restriction rules.

## Validation Rules

1. **Flat Crate Structure** — All workspace member crates must be directly under their workspace member root directory (no nested crates).
2. **Crate Name Matches Folder** — `[package].name` must match the crate's folder name unless mapped in a namespace's `name_exceptions`.
3. **Naming Convention** — Crate names (outside `name_exceptions`) must start with `<namespace>_` and follow:
   - `<namespace>_<word>` (simple lowercase word or an approved prefix)
   - `<namespace>_<approved_prefix>_<word>`
   - Either form with an auto-allowed `_types`, `_test`, or `_tests` suffix
   - `<namespace>_<approved_suffix>` for entries listed in `approved_suffixes`
4. **Test Crate Pairing** — Crates ending in `_test` or `_tests` must have a matching base crate in the workspace, unless listed in `test_crate_exceptions`.
5. **Workspace Dependencies** — All dependencies in `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`, and `[target.<cfg>.*-dependencies]` must use `{ workspace = true }`.
6. **Dependency Restrictions** — Enforces global `[[dependency_rules]]` and namespace-scoped `[[namespaces.dependency_rules]]` across `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]`.
7. **Dependency Sorting** — Within `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]`, internal (namespaced) dependencies must come before external dependencies, with each group sorted alphabetically (case-insensitive).
8. **Unused Workspace Dependencies** — Every non-member entry in `[workspace.dependencies]` must be used by at least one non-ignored workspace crate.

## What `--fix` Does

Running `cargo stow --fix`:

- Converts dependencies in `[dependencies]`, `[dev-dependencies]`, and `[build-dependencies]` to `{ workspace = true }` (preserving `features`) when the dependency is defined in `[workspace.dependencies]`
- Sorts dependencies (internal first, then external, alphabetically)
- Formats the workspace `Cargo.toml` and crate `Cargo.toml` files using Taplo (when fixes are applied)
- Re-runs full validation afterward

## CI Integration

```yaml
- name: Install cargo-stow
  run: cargo install cargo-stow

- name: Validate workspace structure
  run: cargo stow
```

## Exit Codes

- `0` - All validations passed (or `init` succeeded)
- `1` - Validation errors found, missing/invalid configuration, or command error

## License

MIT

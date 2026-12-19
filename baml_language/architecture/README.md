# Architecture Diagram

`architecture.svg` is a generated crate dependency graph for the `baml_language` Rust workspace, rendered by [`cargo-stow`](../crates/tools_stow) using Graphviz (`dot`).

## Regenerating

Requires Graphviz (`dot`) on `PATH`.

From `baml_language/`:

```bash
./architecture/generate.sh
```

Or run `cargo-stow` directly (required when passing extra flags):

```bash
cargo run -p cargo-stow -- stow --graph architecture/architecture.svg
```

### Options

- `--include-tests` — Include test crates (`*_test`, `*_tests`), which are excluded by default.

## Reading the Graph

The graph is configured by [`stow.toml`](../stow.toml) and shows normal (`[dependencies]`) edges for workspace crates (excluding `ignore_crates`):

- **Namespace clusters**: Local workspace crates grouped into clusters by their `[[namespaces]]` entry in `stow.toml` (such as `baml`, `bex`, `bex2`, `std`, `btel`, `bcs`, `baml_lsp`, `bridge`, `sys`, `sdkgen`, `surface`, `tools`, `forked_aws`, and `forked_google`).
- **Node colors**: Border color identifies the namespace; fill color identifies the crate's tag/sub-prefix (derived from `approved_prefixes` or `_types`/`_test`/`_tests` suffixes, or the namespace fill if untagged).
- **External dependencies**: Third-party crates listed in `[graph] external_deps` in `stow.toml` are placed inside each namespace cluster that depends on them, showing any crate-specific features added on top of workspace defaults.
- **Cross-namespace dependencies & proxy nodes**: Cross-namespace edges are drawn as dashed lines with midpoint directional arrows. Crates listed in a namespace's `link_crates` or `embed_crates` appear as dashed proxy nodes inside the target cluster to reduce visual clutter.
- **Edge reduction**: Intra-namespace transitive reduction removes redundant same-namespace edges (preserving cross-namespace edges), and `[graph.implied_deps]` in `stow.toml` hides edges already implied by a higher-level dependency.

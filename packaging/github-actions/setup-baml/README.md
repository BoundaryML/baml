# setup-baml

`BoundaryML/setup-baml` is a thin composite GitHub Action that installs the official BAML wrapper, selects and installs a managed BAML toolchain, and adds `baml` to `PATH` on Linux, macOS, and Windows runners. It does not run project checks, formatting, bridge builds, or tests; keep those operations in later workflow steps (or use [`BoundaryML/baml-action`](https://github.com/BoundaryML/baml-action) for an all-in-one CI step).

## Usage

```yaml
steps:
  - uses: actions/checkout@v7

  - uses: BoundaryML/setup-baml@v1
    with:
      toolchain: nightly

  - run: baml check
  - run: baml fmt --check
  - run: baml test
```

`toolchain` accepts an exact version, `canary`, or `nightly` (local-path selectors are rejected):

```yaml
- uses: BoundaryML/setup-baml@v1
  with:
    toolchain: 0.28.0
```

An explicit `toolchain` input overrides any conflicting project selector for subsequent workflow steps by setting `BAML_TOOLCHAIN` in `GITHUB_ENV`.

When `toolchain` is omitted, `setup-baml` clears `BAML_TOOLCHAIN` and lets the wrapper resolve the project selector from the nearest `baml.toml` or enclosing `baml.workspace.toml`:

```toml
[toolchain]
channel = "nightly"
```

```yaml
- uses: BoundaryML/setup-baml@v1
```

If no project selector is configured, the wrapper's default selector is used; an isolated installation starts with `canary`.

## Inputs

| Input | Required | Description |
| --- | --- | --- |
| `toolchain` | No | BAML toolchain selector: `canary`, `nightly`, or an exact version. When omitted, resolved from `baml.toml` / `baml.workspace.toml`, falling back to the wrapper's configured default (`canary` for a fresh isolated installation). |

## Outputs

| Output | Description |
| --- | --- |
| `version` | Resolved concrete BAML toolchain version |
| `path` | Absolute path to the `baml` wrapper added to `PATH` |
| `toolchain-path` | Absolute path to the resolved `baml-cli` binary |

```yaml
- uses: BoundaryML/setup-baml@v1
  id: baml
  with:
    toolchain: nightly
- run: echo "BAML ${{ steps.baml.outputs.version }}"
```

In addition to adding `${{ runner.tool_cache }}/setup-baml/bin` to `GITHUB_PATH`, the action exports `BAML_HOME`, `BAML_TOOLCHAIN` (the validated input or empty when omitted), and `BAML_MANIFEST_BASE_URL` (`https://pkg.boundaryml.com/manifest/v1`) to `GITHUB_ENV` for subsequent steps.

## Pinning and security

Use the moving major tag for automatic compatible updates:

```yaml
- uses: BoundaryML/setup-baml@v1
```

For stronger supply-chain reproducibility, pin the action to a full commit SHA and let Dependabot or Renovate propose updates:

```yaml
- uses: BoundaryML/setup-baml@0123456789abcdef0123456789abcdef01234567 # replace with a reviewed commit
```

The action downloads the official installer (`install.sh` on Unix, `install.ps1` on Windows) over HTTPS from `https://pkg.boundaryml.com`, the same endpoints documented in the [BAML quickstart](https://boundaryml.com/quickstart). The installer fetches the official wrapper through the BAML release manifest, verifies its SHA-256 checksum, and validates archive layouts; the wrapper applies the same manifest, checksum, and archive-safety checks to toolchains.

Before running the installer, the action clears `BAML_MANIFEST_BASE_URL` and `BAML_TOOLCHAIN`. It validates selectors before passing them as process arguments, does not evaluate action input as shell code, and verifies that both the wrapper and resolved `baml-cli` binary exist before exporting outputs.

The action installs under `${{ runner.tool_cache }}/setup-baml` and does not use `actions/cache`: hosted runners are ephemeral, channel manifests move, and caching the small wrapper state would add invalidation complexity without a reliable installation-time benefit.

## Wrapper compatibility

When `toolchain` is omitted, `setup-baml` runs `baml toolchain list` to perform the wrapper's canonical `baml.toml` / `baml.workspace.toml` lookup and parses its text output via `lib/wrapper-output.mjs`. After installing with `baml toolchain use --global <selector>`, it parses the concrete version from `baml --version` (supporting both wrapper 0.3+ `baml-cli <version>` output and older wrapper 0.2 `baml toolchain ...` output). Although current wrappers also expose machine-readable JSON via `baml toolchain status --install --output-format json` and `baml toolchain list --output-format json`, `setup-baml` currently retains text parsing for compatibility across wrapper versions and never duplicates the wrapper's manifest traversal, download, checksum, or extraction logic.

## Contributing

This repository is a read-only mirror. Open changes against [`packaging/github-actions/setup-baml`](https://github.com/BoundaryML/baml/tree/main/packaging/github-actions/setup-baml) in `BoundaryML/baml`.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE).

# Git Hooks Setup

This repository uses [prek](https://prek.j178.dev/) configured in [`.pre-commit-config.yaml`](../.pre-commit-config.yaml) for local pre-commit checks and CI validation (the `prek` job in [`.github/workflows/ci.yaml`](../.github/workflows/ci.yaml)).

## Setup

`prek` is pinned in [`mise.toml`](../mise.toml) and installed by `./scripts/setup-dev.sh` (or `mise install`). See [`README-DEV.md`](../README-DEV.md) for full toolchain setup.

From the repository root, install the Git pre-commit hook:

```bash
prek install
```

Once installed, hooks run automatically on `git commit` for matching staged files.

> **Note:** `prek` does not auto-stage files modified by auto-fixing hooks. If a hook formats or updates files, review the changes, `git add` them, and commit again.

## Configured Hooks

All hooks are defined in [`.pre-commit-config.yaml`](../.pre-commit-config.yaml). Global exclusions skip `crates/.*/snapshots/.*` and `baml_language/.*\.pyi`.

### Built-in Hooks

| Hook ID | Behavior |
| --- | --- |
| `no-commit-to-branch` | Blocks direct commits to `canary` and `main` (always runs, fail-fast). |
| `trailing-whitespace` | Strips trailing whitespace under `baml_language/` (preserving Markdown line breaks; excludes test fixtures, snapshot `.snap` files, and `class.rs`/`enum.rs`). |
| `check-merge-conflict` | Rejects files containing Git merge conflict markers. |
| `check-toml` | Validates TOML syntax. |
| `check-yaml` | Validates YAML syntax (`--allow-multiple-documents`). |

### Local Hooks

Most local hooks delegate to tasks in [`baml_language/mise.toml`](../baml_language/mise.toml):

| Hook ID | Trigger | Command / Task | Mode |
| --- | --- | --- | --- |
| `grammar-single-source` | Grammar files in `typescript2/pkg-grammar/` or `typescript2/app-vscode-ext/` | `node typescript2/pkg-grammar/scripts/sync.mjs --check` | Check only |
| `cargo-fmt` | Rust files under `baml_language/` | `cd baml_language && mise run fmt` (`cargo fmt --all` with Crate import granularity and `StdExternalCrate` grouping) | Auto-fixes |
| `clang-format-cpp` | `.h`/`.cc` files under `baml_language/sdks/cpp/` or `baml_language/sdk_tests/crates/cpp/` | `cd baml_language && mise run fmt-cpp` (`clang-format -i` on hand-written C++ SDK sources) | Auto-fixes |
| `baml-fmt-stdlib` | `.baml` files under `baml_language/crates/baml_builtins2/baml_std/` | `cd baml_language && mise run fmt-stdlib` (`baml_cli fmt`) | Auto-fixes |
| `baml-fmt-type-quiz` | `.baml` files under `baml_language/tools/type_quiz/` | `cd baml_language && mise run fmt-type-quiz` (`baml_cli fmt`) | Auto-fixes |
| `cargo-stow` | `Cargo.toml`, `stow.toml`, or `crates/tools_stow/` under `baml_language/` | `cd baml_language && mise run stow` (`cargo run -p cargo-stow -- stow --fix`) | Auto-fixes |
| `validate-markdown` | `.md` files or `.markdown-whitelist` under `baml_language/` | `cd baml_language && mise run validate-markdown` | Check only |
| `cargo-clippy` | Rust files under `baml_language/` | `cd baml_language && mise run clippy` (`cargo clippy --workspace --all-targets --all-features -- -D warnings`) | Check only |
| `cargo-clippy-wasm` | Rust files under `baml_language/` (`stages: [manual]`) | `cd baml_language && mise run clippy-wasm` (WASM clippy with [`baml_language/clippy-wasm/clippy.toml`](../baml_language/clippy-wasm/clippy.toml)) | Check only (manual / CI) |

## Running Hooks Manually

Run hooks from the repository root:

```bash
# Run all default-stage hooks on all files
prek run --all-files

# Run a specific hook by ID
prek run cargo-fmt --all-files

# Run a manual-stage hook (not run automatically on git commit)
prek run cargo-clippy-wasm --hook-stage manual --all-files

# Match the CI prek job locally (includes manual-stage hooks, skips branch protection)
SKIP=no-commit-to-branch prek run --all-files --show-diff-on-failure --hook-stage manual
```

## Fixing Common Hook Failures

- **`cargo-clippy`:** The hook runs clippy in check-only mode (`-D warnings`). To apply automatic clippy fixes before fixing remaining warnings by hand:
  ```bash
  cd baml_language
  mise run clippy-fix
  ```
- **`grammar-single-source`:** Canonical TextMate grammar files live in `typescript2/pkg-grammar/`. Sync the copies in `typescript2/app-vscode-ext/` and stage them:
  ```bash
  cd typescript2
  pnpm --filter @b/pkg-grammar sync
  ```
- **`validate-markdown`:** Under `baml_language/`, only `README.md` files and paths listed in [`baml_language/.markdown-whitelist`](../baml_language/.markdown-whitelist) are allowed. Remove temporary markdown files or add intentional long-term docs to `.markdown-whitelist`.
- **Auto-fixing hooks (`cargo-fmt`, `clang-format-cpp`, `baml-fmt-*`, `cargo-stow`, `trailing-whitespace`):** Review the updated files with `git diff`, stage them with `git add`, and commit again.

## Bypassing Hooks

When committing work-in-progress or skipping slow checks temporarily:

### Skip all hooks for one commit

```bash
git commit --no-verify -m "WIP: experimental changes"
```

### Skip specific hooks by ID

Pass a comma-separated list of hook IDs via `SKIP` (or `PREK_SKIP`):

```bash
SKIP=cargo-clippy git commit -m "message"
# or
PREK_SKIP=cargo-clippy git commit -m "message"

# Multiple hooks
SKIP=cargo-clippy,cargo-fmt git commit -m "message"
```

## Troubleshooting

If hooks are not running or fail to find tools:

1. Confirm you ran `prek install` from the repository root and that `.git/hooks/pre-commit` exists and is executable.
2. Check that `git config core.hooksPath` is not overriding `.git/hooks`.
3. Ensure `mise` and its tools (`prek`, `clang-format`, `node`, `uv`, etc.) are installed and on your `PATH` (`mise install`, `mise doctor`, and `direnv allow` if using `direnv`).

## Disabling Hooks Permanently (Not Recommended)

To disable Git hooks locally:

```bash
git config core.hooksPath /dev/null
```

To re-enable them:

```bash
git config --unset core.hooksPath
prek install
```

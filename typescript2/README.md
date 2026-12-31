# TypeScript Workspace (`typescript2/`)

pnpm and Turborepo workspace for the BAML VS Code extension, syntax grammars,
developer documentation, and web applications.

## Workspace Layout

### Applications (`app-*`)

| Directory | Package Name | Purpose |
| --- | --- | --- |
| `app-vscode-ext/` | `baml-language` | VS Code extension (BAML LSP client and syntax highlighting) |
| `app-developer-docs/` | `app-developer-docs` | Next.js + Fumadocs developer documentation site |
| `app-website/` | `app-website` | Next.js Boundary / BAML website (`boundaryml.com`) |
| `app-beps/` | `beps-app` | Next.js + Convex app for BAML Enhancement Proposals (BEPs) |
| `app-product-metrics/` | `app-product-metrics` | Product metrics dashboard, daily sync jobs, and Slack reporting service |
| `app-speedtest/` | `app-speedtest` | Vite timing and benchmark visualization app |

### Shared Packages (`pkg-*`)

| Directory | Package Name | Purpose |
| --- | --- | --- |
| `pkg-lsp/` | `@b/pkg-lsp` | Shared LSP client helpers (`StdlibDocuments` for `baml-stdlib:` virtual docs) |
| `pkg-grammar/` | `@b/pkg-grammar` | Canonical TextMate grammar, Sublime syntax generator, and sync scripts |
| `pkg-grammar-hljs/` | `@b/pkg-grammar-hljs` | highlight.js language definition for BAML |
| `pkg-grammar-treesitter/` | `@b/pkg-grammar-treesitter` | tree-sitter grammar for BAML |

Root helper scripts live in `scripts/` (`install-vscode-extension.mjs` and its
Node test suite).

## Common Commands

Run these from `typescript2/`:

```bash
# Install workspace dependencies
pnpm install

# Build all workspace packages via Turborepo
pnpm build

# Type-check all workspace packages
pnpm typecheck

# Run root script tests and workspace package tests
pnpm test

# Check or autofix formatting/linting with Biome
pnpm format
pnpm format:fix

# Run package lint tasks
pnpm lint

# Clean VS Code extension build outputs
pnpm run vscode:package:clean

# Or remove workspace build directories and Turborepo cache directly
rm -rf .turbo */dist */.next */.next-build
```

Syntax grammars in `@b/pkg-grammar` are built and synced into `app-vscode-ext/`
via `pnpm --filter @b/pkg-grammar build` (also triggered automatically by
`prebuild`/`predev` in `app-vscode-ext` and `prebuild`/`pretest`/`pretypecheck`
in `app-developer-docs`).

## VS Code Extension Development

From `typescript2/`, start the combined Turborepo dev workflow:

```bash
pnpm dev:vscode
```

`pnpm dev:vscode` runs watch/dev processes together for:

- `baml-language` (`app-vscode-ext`, `tsup --watch --sourcemap`, syncing
  grammars via `predev`)
- `//#dev:cargo` (`cargo watch` rebuilding `baml_cli` in `baml_language/`)

You can also run the Cargo watcher alone with `pnpm dev:cargo`.

Then, in VS Code, press `F5` and select **"Launch VS Code extension (v2)"**
(configured in `.vscode/launch.json` and `baml_language.code-workspace`). The
launch configuration sets `BAML_CLI_PATH` to
`baml_language/target/debug/baml-cli`.

### Installing the Local Extension

From `typescript2/`, build, package, and install the extension into your local
VS Code instance:

```bash
pnpm vscode:install
```

This runs `scripts/install-vscode-extension.mjs`, which verifies that the VS
Code `code` CLI is on `PATH`, runs `pnpm run vscode:package`, locates the
generated `.vsix`, and installs it with `code --install-extension <vsix> --force`.

### Building a Local VSIX

From `typescript2/`, build and package the extension without installing it:

```bash
pnpm vscode:package
```

The VSIX is written to `app-vscode-ext/baml-language-<version>.vsix`.

`pnpm vscode:package` runs three scripts in sequence:

1. `vscode:package:clean` — removes stale `app-vscode-ext/dist` and `app-vscode-ext/*.vsix`.
2. `vscode:package:build` — builds `baml-language` (`pnpm --filter baml-language build`, which syncs `@b/pkg-grammar` via `prebuild`).
3. `vscode:package:vsix` — runs `pnpm dlx @vscode/vsce package --no-dependencies --allow-missing-repository --skip-license` in `app-vscode-ext/`.

The packaged VSIX is platform-neutral and bundles `dist/extension.js`. It does
not bundle `baml-cli`; at runtime the extension launches `baml lsp` using
`BAML_CLI_PATH`, the `baml.cliPath` VS Code setting, or `baml` on `PATH` (in
that precedence order), so the same VSIX works across supported platforms and
project toolchain pins.

## Other Dev Servers

```bash
# Boundary / BAML website
pnpm dev:website
```

## Testing

```bash
# From typescript2/ — runs node --test scripts/*.test.mjs && turbo run test
pnpm test

# Run tests for individual packages
pnpm --filter @b/pkg-lsp test
pnpm --filter @b/pkg-grammar test
pnpm --filter @b/pkg-grammar-hljs test
pnpm --filter @b/pkg-grammar-treesitter test
```

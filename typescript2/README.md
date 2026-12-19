# TypeScript Workspace (`typescript2/`)

pnpm and Turborepo workspace for the BAML VS Code extension, playground apps,
syntax grammars, developer documentation, and web applications.

## Workspace Layout

### Applications (`app-*`)

| Directory | Package Name | Purpose |
| --- | --- | --- |
| `app-vscode-ext/` | `baml-language` | VS Code / Cursor extension (LSP client + playground webview host) |
| `app-vscode-webview/` | `app-vscode-webview` | Vite + React playground webview embedded in the VS Code extension |
| `app-promptfiddle/` | `app-promptfiddle` | Standalone Next.js web playground (PromptFiddle) |
| `app-fiddleproxy/` | `app-fiddleproxy` | LLM proxy service for PromptFiddle |
| `app-developer-docs/` | `app-developer-docs` | Next.js developer documentation site |
| `app-website/` | `app-website` | Next.js Boundary / BAML website |
| `app-beps/` | `beps-app` | Next.js + Convex app for BAML Enhancement Proposals (BEPs) |
| `app-stdlib-matrix/` | `app-stdlib-matrix` | Vite viewer for `tools/stdlib-matrix` standard library comparisons |
| `app-type-quiz/` | `app-type-quiz` | Vite front end for `baml_language/tools/type_quiz` |
| `app-speedtest/` | `app-speedtest` | Vite timing and benchmark visualization app |
| `app-product-metrics/` | `app-product-metrics` | Product metrics collection and Slack reporting service |

### Shared Packages (`pkg-*`)

| Directory | Package Name | Purpose |
| --- | --- | --- |
| `pkg-playground/` | `@b/pkg-playground` | Shared playground UI/logic and `wasm-pack` output (`wasm/`) |
| `pkg-editor/` | `@b/pkg-editor` | Shared Monaco editor components and execution panel helpers |
| `pkg-lsp/` | `@b/pkg-lsp` | Shared LSP utilities (such as `StdlibDocuments` for `baml-stdlib:` virtual docs) |
| `pkg-proto/` | `@b/pkg-proto` | Protobuf TypeScript bindings generated via `buf` from `baml_language/crates/bridge_ctypes/types` |
| `pkg-grammar/` | `@b/pkg-grammar` | Canonical TextMate grammar, Sublime syntax generator, and sync scripts |
| `pkg-grammar-hljs/` | `@b/pkg-grammar-hljs` | highlight.js language definition for BAML |
| `pkg-grammar-treesitter/` | `@b/pkg-grammar-treesitter` | tree-sitter grammar for BAML |

Root helper scripts live in `scripts/` (including `install-vscode-extension.mjs` and its Node test suite).

## Common Commands

Run these from `typescript2/`:

```bash
# Install workspace dependencies
pnpm install

# Build bridge_wasm into pkg-playground/wasm (required before building/testing web apps)
pnpm build:wasm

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

# Clean workspace build outputs
pnpm clean
```

Generated artifacts that downstream packages rely on:

- **WASM runtime (`pkg-playground/wasm/`):** `pnpm build:wasm` runs `wasm-pack` against `baml_language/crates/bridge_wasm`.
- **Protobuf bindings (`pkg-proto`):** `pnpm --filter @b/pkg-proto generate` generates TypeScript bindings from `baml_language/crates/bridge_ctypes/types`.
- **Syntax grammars (`pkg-grammar`):** `pnpm --filter @b/pkg-grammar build` builds and syncs the TextMate and Sublime grammars (also triggered automatically by `prebuild`/`predev` in `app-vscode-ext` and `app-developer-docs`).

## VS Code Extension Development

From `typescript2/`, start the combined Turborepo dev workflow:

```bash
pnpm dev:vscode
```

`pnpm dev:vscode` builds `app-vscode-webview` once and then runs watch/dev
processes together for:

- `baml-language` (`app-vscode-ext`, `tsup --watch`)
- `app-vscode-webview` (Vite dev server on port `4000`)
- `@b/pkg-playground` (`tsc --watch`)
- `//#dev:cargo` (`cargo watch` rebuilding `baml_cli` in `baml_language/`)

If you are also editing `baml_language/crates/bridge_wasm`, run the WASM watcher
in a second terminal (or run `pnpm build:wasm` once beforehand):

```bash
pnpm dev:wasm
```

You can also run the Vite webview server or Cargo watcher individually with
`pnpm dev:webview` or `pnpm dev:cargo`.

Then, in VS Code, press `F5` and select **"Launch VS Code extension (v2)"**
(configured in `.vscode/launch.json` and `baml_language.code-workspace`). The
launch configuration points `BAML_CLI_PATH` at
`baml_language/target/debug/baml-cli` and sets `DEV_BAML_PLAYGROUND_PORT=4000`.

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

`pnpm vscode:package` runs four scripts in sequence:

1. `vscode:package:clean` — removes stale `app-vscode-webview/dist`, `app-vscode-ext/dist`, and `app-vscode-ext/*.vsix`.
2. `vscode:package:build` — builds `bridge_wasm` (`pnpm run build:wasm`), generates `@b/pkg-proto` bindings, builds `app-vscode-webview`, and builds `baml-language` (which syncs `@b/pkg-grammar` via `prebuild`).
3. `vscode:package:stage` — copies `app-vscode-webview/dist/` into `app-vscode-ext/dist/playground/`.
4. `vscode:package:vsix` — runs `pnpm dlx @vscode/vsce package --no-dependencies --allow-missing-repository --skip-license` in `app-vscode-ext/`.

The packaged VSIX is platform-neutral and bundles `dist/extension.js` and
`dist/playground`. It does not bundle `baml-cli`; at runtime the extension
launches `baml lsp` using `BAML_CLI_PATH`, the `baml.cliPath` VS Code setting,
or `baml` on `PATH`.

## Other Dev Servers

```bash
# PromptFiddle (runs app-promptfiddle, @b/pkg-playground, and //#dev:wasm)
pnpm dev:promptfiddle

# Boundary / BAML website
pnpm dev:website
```

## Testing

### All Workspace Tests

```bash
# From typescript2/
pnpm test
```

This runs `node --test scripts/*.test.mjs` followed by `turbo run test`.

### VS Code Extension Tests (`baml-language`)

The VS Code extension package (`app-vscode-ext/`, package name `baml-language`)
uses [Vitest](https://vitest.dev/) with tests in `app-vscode-ext/src/**/__tests__/`:

```bash
pnpm --filter baml-language test      # watch mode
pnpm --filter baml-language test:run  # single run
```

### Webview Tests (`app-vscode-webview`)

`app-vscode-webview` defines two Vitest projects in `app-vscode-webview/vitest.config.ts`,
both of which initialize `@b/bridge_wasm` in `beforeAll` (run `pnpm build:wasm`
first):

```bash
pnpm --filter app-vscode-webview test:unit         # jsdom unit tests (watch)
pnpm --filter app-vscode-webview test:unit:run     # jsdom unit tests (single run)
pnpm --filter app-vscode-webview test:browser      # Playwright Chromium tests (watch)
pnpm --filter app-vscode-webview test:browser:run  # Playwright Chromium tests (single run)
pnpm --filter app-vscode-webview test:run          # both unit and browser projects
```

- **Unit tests (`src/**/*.test.{ts,tsx}`, excluding `*.browser.test.*`)** run
  under `jsdom` with React Testing Library. `vitest.setup.ts` shims
  `globalThis.fetch` to load `pkg-playground/wasm/bridge_wasm_bg.wasm` from disk.
- **Browser tests (`src/**/*.browser.test.{ts,tsx}`)** run in headless Chromium
  via Playwright (`@vitest/browser-playwright`) for tests that require real
  browser rendering or APIs.
- `test:unit:run` and `test:browser:run` automatically run
  `pnpm --filter @b/pkg-proto generate` via `pretest:*` hooks; before running
  `test:run` directly, ensure `@b/pkg-proto` bindings have been generated.

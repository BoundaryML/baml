# BAML TypeScript Workspace

VSCode extension, TextMate/tree-sitter grammars, and web apps for BAML.

## Project Structure

```
typescript2/
├── app-vscode-ext/          # VSCode extension (BAML LSP client)
├── app-website/             # boundaryml.com Next.js site
├── app-developer-docs/      # Developer documentation site
├── pkg-grammar/             # Canonical TextMate grammar
├── pkg-grammar-hljs/        # highlight.js grammar
├── pkg-grammar-treesitter/  # Tree-sitter grammar
└── pkg-lsp/                 # Shared LSP client helpers (stdlib documents)
```

## Development

```bash
# Install dependencies
pnpm install

# Build all packages
pnpm build

# Type check all packages
pnpm typecheck
```

### VSCode Extension Development

```bash
# Watch-build the extension and CLI
pnpm dev:vscode
```

Then in VSCode, press `F5` and select **"Launch VS Code extension (v2)"**.

### Installing the Local Extension

From `typescript2/`, build, package, and install the local extension in VS Code with:

```bash
pnpm vscode:install
```

The command requires the VS Code `code` CLI on `PATH` and uses `--force` so it can replace an installed extension with the same version.

### Building a Local VSIX

From `typescript2/`, build and package the VS Code extension with:

```bash
pnpm vscode:package
```

The VSIX is written to `app-vscode-ext/` as:

```text
baml-language-<version>.vsix
```

What `pnpm vscode:package` does:

1. Removes stale packaged outputs:

   ```bash
   rm -rf app-vscode-ext/dist app-vscode-ext/*.vsix
   ```

2. Builds the VS Code extension host bundle (including syncing grammar files):

   ```bash
   pnpm --filter baml-language build
   ```

   The VSIX is platform-neutral. It does not bundle `baml-cli`; the extension launches `baml lsp` through the configured `baml` wrapper or `baml` on PATH.

3. Packages the VSIX:

   ```bash
   cd app-vscode-ext
   pnpm dlx @vscode/vsce package --no-dependencies --allow-missing-repository --skip-license
   ```

The packaged extension includes `dist/extension.js` and launches `baml lsp` through the wrapper, so the same VSIX can work across supported platforms and project toolchain pins.

## Testing Instructions

```bash
# From the typescript2 directory
pnpm test
pnpm --filter @b/pkg-lsp test
pnpm --filter @b/pkg-grammar test
```

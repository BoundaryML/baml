# BAML TypeScript Workspace (v2)

VS Code extension and web apps for BAML.

## Project Structure

```
typescript2/
├── app-vscode-ext/      # VS Code extension (LSP client and grammar)
├── app-website/         # boundaryml.com website
└── pkg-grammar/         # Canonical BAML TextMate grammar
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
# Watch-build the extension and CLI/LSP binary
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

## Testing Instructions

### VSCode Extension Tests

The VSCode extension uses [Vitest](https://vitest.dev/) for unit testing.

```bash
pnpm --filter baml-language test      # watch mode
pnpm --filter baml-language test:run  # single run
```

Tests are located in `app-vscode-ext/src/**/__tests__/`.

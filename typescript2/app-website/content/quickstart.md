# BAML Quickstart

This guide installs the BAML toolchain, initializes a project, configures agent guidance, and runs the default entry point.

Web page: https://boundaryml.com/quickstart

## 1. Install the BAML toolchain

Choose one method for your operating system.

### Homebrew on macOS or Linux

```sh
brew install baml
```

### Install script on macOS or Linux

```sh
curl -fsSL https://pkg.boundaryml.com/install.sh | sh -s
```

### Arch Linux (AUR)

```sh
paru -S baml-bin
# or
yay -S baml-bin
```

### Windows PowerShell

```powershell
irm https://pkg.boundaryml.com/install.ps1 | iex
```

Confirm that the executable is available:

```sh
baml --version
```

## 2. Install version-matched agent guidance

From the repository where you want to use BAML, run:

```sh
baml skill add
```

This installs the BAML skill for supported coding agents, including Claude Code and Codex. The installed skill belongs with the project and matches its BAML toolchain.

When an agent works on `.baml` files, it should use:

- The installed BAML skill for language and workflow guidance
- `baml describe` to inspect definitions, signatures, dependencies, and references
- `baml run` to execute functions
- `baml test` to run tests

Do not rely on unrelated or older online documentation when it disagrees with the installed toolchain.

## 3. Initialize a project

Run:

```sh
baml init
```

This creates the initial BAML project structure. BAML namespaces follow the filesystem, so an agent can inspect the project layout directly with tools such as `ls`.

## 4. Run the project

Run the default `main` function:

```sh
baml run main
```

Any BAML function can be run as a CLI target. Its parameters become command-line flags:

```sh
baml run greet -- --name "world"
baml run greet -- --help
```

For small experiments, execute a BAML expression without creating a file:

```sh
baml run -e '"a,b,c".split(",")'
```

## 5. Configure an editor

Editor support is optional. Agents work through the CLI, and you can run functions and tests from the terminal with `baml run` and `baml test`.

### VS Code

```sh
baml ide install --code
```

### Cursor

```sh
baml ide install --cursor
```

### Other VS Code-compatible editors

Save the extension as a `.vsix` file in the current directory:

```sh
baml ide install --path .
```

Install the generated VSIX through the editor's Extensions interface.

### Zed, JetBrains, Neovim, and other LSP clients

Run BAML as a language server:

```sh
baml lsp
```

Configure the editor to launch that command as its language server for `.baml` files.

### CLI only (no editor)

If you do not want editor integration, run functions and tests directly from the terminal:

```sh
baml test
```

## What to write in BAML first

We recommend your AI workflows or agents. Write the prompts, the tools, and the steps between them as BAML functions, and leave the rest of your app in the language it is in.

BAML generates a typed SDK for most languages, so your existing code calls those functions like its own. See the incremental adoption guide at https://boundaryml.com/adopt#incremental.

## 6. Install the BAML code quality action

`BoundaryML/baml-action` checks, format-checks, and tests the project on each pull request, then comments with how its code quality (cognitive complexity, cyclomatic complexity, NPath, nesting, and exits) compares to the base branch.

Add this workflow as `.github/workflows/baml.yml`:

```yaml
name: BAML
on: [pull_request]
permissions:
  contents: read
  pull-requests: write # for the code health comment
jobs:
  baml:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
      - uses: BoundaryML/baml-action@v1
```

Inputs, outputs, and multi-project setups are documented at https://github.com/BoundaryML/baml-action.

## Running BAML in production

Boundary Cloud traces every BAML call and adds dashboards, alerts, and experiments. [Request early access](https://boundaryml.com/eap) or join an optional live walkthrough.

## Keeping BAML updated

The top-level `baml` wrapper is a version manager, so it rarely needs updating.

With Homebrew:

```sh
brew upgrade baml
```

Or use the built-in updater:

```sh
baml self update
```

After changing project toolchain versions, run the `baml skill add` refresh command suggested by the CLI (including any `--project-dir` argument) if it tells you the installed agent guidance needs refreshing.

## Getting help

- [Open the demo repository](https://github.com/boundaryml/baml-demos)
- [Join the BAML Discord](https://boundaryml.com/discord)

When asking for help, include the output of `baml --version` and the command or file that produced the problem.

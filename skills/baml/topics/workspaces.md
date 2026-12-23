# Workspaces

Use one for several BAML packages, or to add BAML to a repo with several parts. One package needs only `baml init`.

```text
baml.workspace.toml              # marks the top; may be empty
apps/triage/{baml.toml,baml_src/}      # things you run; nothing can depend on an app
packages/tickets/{baml.toml,baml_src/} # code that packages share
web/  data/  packages/ui-kit/    # other code can sit anywhere, and is ignored
```

```bash
baml init --workspace            # at the top; also creates a first package, named like the folder: in apps/,
                                 #   or in packages/ next to code in another language (package.json, go.mod, ...)
baml new tickets                 # packages/tickets/
baml new --app triage            # apps/triage/
baml init                        # inside an existing folder of packages/ or apps/: makes it a package
```

- **Names** have lowercase letters, digits and `_`. `baml new my-tools` makes the folder `my-tools` and the package `my_tools`.
- **Dependencies** go in the `baml.toml` of the package that uses them, and code uses that name: `tickets.Ticket`.

```toml
[dependencies]
tickets = { path = "../../packages/tickets" }   # from an app; from a package: "../tickets"
```

  To write a path once, list it in `[dependencies]` of `baml.workspace.toml` (`tickets = { path = "packages/tickets" }`) and use `tickets = { workspace = true }` in each package.
- **Inside its own code a package is `root`**, never its name: `root.Ticket` or just `Ticket` in `tickets`, `tickets.Ticket` (not `root.tickets.Ticket`) in the packages that depend on it. There are no imports.
- **Only `baml_src/` is read.** A `.baml` file in no package is an error (move it, delete it, or ignore it with `.gitignore`); one next to a `baml_src/` is skipped with a warning.
- **From the top**, `baml check`, `test` and `fmt` cover every package; `-p <package>` picks one. `baml run`, `build`, `bridge build`, `bridge add`, `codequality`, and `describe` for a package's own names need `-p <package>`. Inside a package's folder, all of them act on that package.
- **`baml test` in a git repo runs only the tests that your uncommitted changes can affect.** A package that uses code of other packages always runs all its tests. `baml test --all` runs everything.
- **Results start with the package**, as in `triage root::sorts`. The selector is the part after it: `baml test -p triage -i "root::sorts"`.
- **`baml build -p triage`** writes the binary to the current folder; `-o <path>` puts it elsewhere.
- **Paths.** A bridge's `destination` is relative to its package's `baml.toml`. Relative paths in a program resolve from the folder where the command runs, also with `-p`.
- **Recordings.** `baml run` and `baml test` write to `.baml/` in each package. Add `.baml/` to `.gitignore`.

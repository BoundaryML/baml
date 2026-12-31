# cargo-stow

Checks a Rust workspace's crate names, layout and dependencies.

```bash
cargo install cargo-stow
cargo stow
```

It prints one `file: problem` line for each problem and exits with `1` if there
are any. It never changes a file.

## What it checks

- **Names.** A crate's name matches a pattern in `names` and equals its folder's
  name. `x_types`, `x_test` and `x_tests` are named after `x`, and a test crate
  needs an `x` to test. A name listed in full always passes.
- **Layout.** A `members` entry of the workspace covers each crate's folder, so a
  crate nested in another is reported.
- **Dependencies.** Each is `{ workspace = true }`. Crates of the workspace come
  first, then the others, each group in alphabetical order.
- **Rules.** Only the crates a rule allows use the dependencies it names. Rules
  see a renamed dependency under its real name, and cover target-specific ones.
  Test crates may use anything.
- **Leftovers.** Some crate uses each `[workspace.dependencies]` entry from
  outside the workspace, and each crate a rule allows needs it.

## `stow.toml`

It goes next to the workspace's `Cargo.toml`.

```toml
# Crates to skip.
ignore = ["vendored_*"]

# Here `*` is one lowercase word: `myapp_*` fits `myapp_core`, but not
# `myapp_api_client`.
names = ["myapp_*", "myapp_api_*"]

# Folders whose crate has another name, which need not fit `names`.
[renamed]
myapp_tool = "cargo-myapp"

[[rules]]
crates = ["myapp_*"]        # Whom the rule is for. Default: every crate.
deps = ["anyhow"]           # What it restricts.
allow = ["*_cli"]           # Who may use it. Default: nobody.
allow_dev = ["*"]           # Who may use it as a dev or build dependency only.
reason = "Use thiserror."   # Printed with the problem.
```

In `ignore` and in rules, `*` matches anything and `!` marks an exception:
`["myapp_*", "!myapp_core"]`.

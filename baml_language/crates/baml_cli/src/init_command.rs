// `baml init` / `baml new` — start a project, or add a package to one.
//
//   - `baml init [PATH]` works *in place* (`PATH` defaults to `.`): one
//     package, or with `--workspace` a workspace holding its first package.
//   - `baml new <PATH>` creates a folder for a new package: in a workspace in
//     its `packages/` (or `apps/` with `--app`), elsewhere at `PATH`.
//
// Everything is checked before anything is written, and one writer (`Layout`)
// puts the files down.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use baml_db::{
    BAML_SRC_DIR, BAML_TOML, BAML_WORKSPACE_TOML, discover_baml_files_in_tree,
    workspace::{self, APPS_DIR, NativeFiles, PACKAGES_DIR, Problems, ProjectFiles as _},
};
use clap::Args;

use crate::{
    output::{Command, CommandContext, Outcome},
    reporter::Reporter,
};

/// Start a BAML project in the given directory (default `.`).
///
/// In an empty directory, creates `baml.toml` and `main.baml`. Next to an app
/// in another language, keeps the BAML files apart from it in `baml_src/`.
/// Stops if the directory already has a BAML project.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Initialize the current directory:
    baml init

  Start a workspace, for a project with several packages:
    baml init --workspace

  Initialize a directory with an explicit project name:
    baml init ./my-project --name my_project")]
pub struct InitArgs {
    /// Directory to initialize. Defaults to the current directory.
    #[arg(value_name = "PATH", default_value = ".")]
    pub path: PathBuf,

    /// Name of the package, written to its `baml.toml`. Defaults to the name
    /// of the directory.
    #[arg(long, help_heading = "Project options")]
    pub name: Option<String>,

    /// Create a workspace, which holds several packages, with its first
    /// package in `apps/`, or in `packages/` next to an app in another
    /// language.
    #[arg(long, help_heading = "Project options")]
    pub workspace: bool,
}

impl Command for InitArgs {
    type Output = ();

    fn run(&self, _cx: &CommandContext) -> Result<Outcome<()>> {
        let root = future_path(&self.path)?;
        let name = package_name(self.name.as_deref(), &root)?;
        refuse_existing_project(&root)?;
        let location = workspace::locate(&NativeFiles, &root);
        if let Some(package) = &location.package {
            return Err(inside_a_package(package, "baml init"));
        }
        if let Some(top) = &location.workspace {
            if self.workspace {
                anyhow::bail!(
                    "`{}` is in the workspace `{}`, and a workspace can't contain another one. \
                     Add a package to it with `baml new <NAME>`.",
                    root.display(),
                    top.display()
                );
            }
            refuse_outside_package_folders(top, &root)?;
            refuse_taken_name(top, &name)?;
        }

        let in_app = is_existing_app(&root);
        let layout = if self.workspace {
            let strays = discover_baml_files_in_tree(&root);
            if let Some(stray) = strays.first() {
                anyhow::bail!(
                    "`{}` is a BAML file already in this folder, and in a workspace every one \
                     belongs to a package. Use `baml init` without `--workspace`, or move the \
                     BAML files out first.",
                    stray.display()
                );
            }
            let folder = if in_app { PACKAGES_DIR } else { APPS_DIR };
            let package = root.join(folder).join(&name);
            if package.exists() {
                anyhow::bail!(
                    "`{}` already exists, and that is where the first package would go. Pass \
                     `--name <NAME>` to call it something else.",
                    package.display()
                );
            }
            Layout {
                workspace: Some(root.clone()),
                package,
                src: None,
                name,
            }
        } else {
            Layout {
                workspace: None,
                src: in_app.then_some(BAML_SRC_DIR),
                package: root.clone(),
                name,
            }
        };
        layout.write()?;
        warn_of_unread_files(&layout);
        Reporter::new().finish(
            "Initialized",
            format!("{} ({})", root.display(), layout.name),
        );
        Ok(Outcome::ok(()))
    }
}

/// Create a package in a new directory.
///
/// In a workspace, creates it in `packages/`, or with `--app` in `apps/`.
/// Outside any project, creates a project of one package. Stops if the
/// directory already exists; use `baml init` there.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Create a project directory:
    baml new ./my-project

  Add a package to a workspace, in packages/auth:
    baml new auth

  Add something to run to a workspace, in apps/web:
    baml new --app web

  Set an explicit project name:
    baml new ./my-project --name my_project")]
pub struct NewArgs {
    /// Directory to create. Errors if it already exists.
    #[arg(value_name = "PATH")]
    pub path: PathBuf,

    /// Name of the package, written to its `baml.toml`. Defaults to the name
    /// of the directory.
    #[arg(long, help_heading = "Project options")]
    pub name: Option<String>,

    /// Create it in the workspace's `apps/`, for something you run or ship.
    #[arg(long, help_heading = "Project options")]
    pub app: bool,
}

impl Command for NewArgs {
    type Output = ();

    fn run(&self, _cx: &CommandContext) -> Result<Outcome<()>> {
        let mut target = future_path(&self.path)?;
        let name = package_name(self.name.as_deref(), &target)?;
        let parent = target.parent().unwrap_or(&target).to_path_buf();
        let location = workspace::locate(&NativeFiles, &parent);
        if let Some(top) = &location.workspace {
            // A bare name says what to call it; the workspace says where.
            let is_bare = self.path.components().count() == 1;
            if is_bare {
                let folder = if self.app { APPS_DIR } else { PACKAGES_DIR };
                target = top.join(folder).join(&self.path);
            } else if self.app && parent != top.join(APPS_DIR) {
                crate::usage_bail!(
                    "`--app` creates the package in `{APPS_DIR}/`; pass only its name, such as \
                     `baml new --app {name}`."
                );
            } else {
                refuse_outside_package_folders(top, &target)?;
            }
        } else if let Some(package) = &location.package {
            return Err(inside_a_package(package, "baml new"));
        } else if self.app {
            crate::usage_bail!(
                "`--app` chooses a folder of a workspace, and this isn't one. Leave it out to \
                 create a project of one package, or start a workspace with \
                 `baml init --workspace`."
            );
        }
        if target.exists() {
            anyhow::bail!(
                "destination `{}` already exists. Use `baml init` to initialize inside an \
                 existing directory, or pick a new path.",
                target.display()
            );
        }
        if let Some(top) = &location.workspace {
            refuse_taken_name(top, &name)?;
        } else if !parent.is_dir() {
            anyhow::bail!(
                "`{}` does not exist. Create it first, or pick another path.",
                parent.display()
            );
        }

        let layout = Layout {
            workspace: None,
            package: target,
            src: None,
            name,
        };
        layout.write()?;
        Reporter::new().finish(
            "Created",
            format!("{} ({})", layout.package.display(), layout.name),
        );
        Ok(Outcome::ok(()))
    }
}

/// `path` in full, with links resolved as far as it exists.
fn future_path(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)
        .with_context(|| format!("could not resolve path: {}", path.display()))?;
    let mut rest = Vec::new();
    let mut existing = absolute.as_path();
    loop {
        if let Ok(mut real) = std::fs::canonicalize(existing) {
            real.extend(rest.iter().rev());
            return Ok(real);
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                existing = parent;
            }
            _ => anyhow::bail!("could not resolve path: {}", path.display()),
        }
    }
}

/// The name asked for, or one made from the name of the folder.
fn package_name(explicit: Option<&str>, folder: &Path) -> Result<String> {
    let Some(name) = explicit else {
        return Ok(workspace::name_for_folder(folder));
    };
    if let Some(reason) = workspace::why_not_a_package_name(name) {
        crate::usage_bail!(
            "`{name}` can't be a package name: {reason}. You could use `--name {}`.",
            workspace::package_name_like(name)
        );
    }
    Ok(name.to_string())
}

fn refuse_existing_project(root: &Path) -> Result<()> {
    for manifest in [BAML_TOML, BAML_WORKSPACE_TOML] {
        if root.join(manifest).exists() {
            anyhow::bail!(
                "`{}` already exists, so there is already a BAML project here. Nothing was \
                 changed.",
                root.join(manifest).display()
            );
        }
    }
    if root.join(BAML_SRC_DIR).is_dir() {
        let problem = workspace::missing_manifest(&NativeFiles, root);
        return Err(Problems(vec![problem]).into());
    }
    Ok(())
}

/// Packages are only directly in `apps/` and `packages/` of the workspace at
/// `top`.
fn refuse_outside_package_folders(top: &Path, target: &Path) -> Result<()> {
    let parent = target.parent();
    if [APPS_DIR, PACKAGES_DIR]
        .iter()
        .any(|folder| parent == Some(&top.join(folder)))
    {
        return Ok(());
    }
    anyhow::bail!(
        "`{}` is in the workspace `{}`, whose packages are only directly in `{APPS_DIR}/` and \
         `{PACKAGES_DIR}/`. Run `baml new <NAME>` to create one in `{PACKAGES_DIR}/`, or \
         `baml new --app <NAME>` for something you run.",
        target.display(),
        top.display()
    );
}

fn refuse_taken_name(top: &Path, name: &str) -> Result<()> {
    let workspace = workspace::load_workspace(&NativeFiles, top);
    if let Some(taken) = workspace
        .packages
        .iter()
        .find(|package| package.name == name)
    {
        anyhow::bail!(
            "`{}` is already called `{name}`, and two packages of a workspace can't share a \
             name. Pass `--name <NAME>` to call the new one something else.",
            taken.root.display()
        );
    }
    Ok(())
}

/// Why nothing can be added inside the single package at `root`, and how to
/// turn it into a workspace.
fn inside_a_package(root: &Path, command: &str) -> anyhow::Error {
    let manifest = std::fs::read_to_string(root.join(BAML_TOML))
        .ok()
        .and_then(|text| baml_db::manifest::parse(&text).ok());
    let package = manifest
        .as_ref()
        .and_then(|manifest| manifest.package.as_ref());
    let name = package
        .and_then(|package| package.name.clone())
        .filter(|name| workspace::why_not_a_package_name(name).is_none())
        .unwrap_or_else(|| workspace::name_for_folder(root));
    let files = match package.and_then(|package| package.src.as_deref()) {
        Some(src) if !matches!(src, "." | "./") => {
            format!("`{BAML_TOML}` and `{}/`", src.trim_end_matches('/'))
        }
        _ => format!("`{BAML_TOML}` and the `.baml` files"),
    };
    let mut steps = vec![format!(
        "Move {files} into `{APPS_DIR}/{name}/` if you run it, or `{PACKAGES_DIR}/{name}/` \
             if other packages use it."
    )];
    if manifest.is_some_and(|manifest| {
        manifest
            .dependencies
            .values()
            .any(|dependency| dependency.path.is_some())
    }) {
        steps.push(format!(
            "Update each `path` in its `{BAML_TOML}`, because the folder moved."
        ));
    }
    steps.push(format!(
        "Create an empty `{BAML_WORKSPACE_TOML}` in `{}`.",
        root.display()
    ));
    steps.push(format!("Run `{command}` again."));
    let steps: Vec<String> = steps
        .iter()
        .enumerate()
        .map(|(index, step)| format!("  {}. {step}", index + 1))
        .collect();
    anyhow::anyhow!(
        "`{}` is a single package, and a package can't contain another one. Nothing was \
         changed. To have several packages, make it a workspace:\n\n{}",
        root.display(),
        steps.join("\n")
    )
}

/// Files that mark the folder of an app in another language.
const APP_FILES: [&str; 18] = [
    "package.json",
    "deno.json",
    "pyproject.toml",
    "requirements.txt",
    "setup.py",
    "Pipfile",
    "go.mod",
    "Cargo.toml",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
    "Gemfile",
    "composer.json",
    "mix.exs",
    "Package.swift",
    "CMakeLists.txt",
];
/// The same, for files that have a name of their own.
const APP_EXTENSIONS: [&str; 4] = ["csproj", "fsproj", "sln", "slnx"];

/// Whether `root` already holds an app in another language, whose folders are
/// not BAML namespaces.
fn is_existing_app(root: &Path) -> bool {
    APP_FILES
        .iter()
        .any(|file| NativeFiles.is_file(&root.join(file)))
        || std::fs::read_dir(root).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|ext| APP_EXTENSIONS.iter().any(|known| ext == *known))
            })
        })
}

/// BAML files next to the app were there before `src` was chosen.
fn warn_of_unread_files(layout: &Layout) {
    let Some(src) = layout.src else { return };
    let source_root = layout.package.join(src);
    if let Some(unread) = discover_baml_files_in_tree(&layout.package)
        .iter()
        .find(|file| !file.starts_with(&source_root))
    {
        crate::reporter::print_warning(format_args!(
            "`{}` is outside `{src}/`, so baml doesn't read it; move your BAML files there",
            unread.display()
        ));
    }
}

/// What to create.
struct Layout {
    /// The top of a workspace to start.
    workspace: Option<PathBuf>,
    /// The folder of the package.
    package: PathBuf,
    /// Its `src`, if that isn't the package's own folder.
    src: Option<&'static str>,
    name: String,
}

impl Layout {
    fn write(&self) -> Result<()> {
        let reporter = Reporter::new();
        let source_root = self.package.join(self.src.unwrap_or_default());
        std::fs::create_dir_all(&source_root)
            .with_context(|| format!("failed to create directory {}", source_root.display()))?;
        if let Some(top) = &self.workspace {
            write(&reporter, &top.join(BAML_WORKSPACE_TOML), WORKSPACE_TOML)?;
        }
        write(
            &reporter,
            &self.package.join(BAML_TOML),
            &render_baml_toml(&self.name, self.src),
        )?;
        // Files that are already there are the package's code.
        if discover_baml_files_in_tree(&source_root).is_empty() {
            write(&reporter, &source_root.join("main.baml"), STARTER_MAIN_BAML)?;
        }
        Ok(())
    }
}

fn write(reporter: &Reporter, path: &Path, text: &str) -> Result<()> {
    reporter.spin("Creating", path.display().to_string());
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
}

fn render_baml_toml(name: &str, src: Option<&str>) -> String {
    let src = src
        .map(|src| format!("src = \"{src}\"\n"))
        .unwrap_or_default();
    format!(
        r#"[package]
name = "{name}"
{src}
# [scripts]
# dev = "-f main"

# Add a client generator, then generate its SDK:
#   baml generate add python/pydantic2
#   baml generate
#
# Run `baml generate add --help` to see every supported output type.
"#,
    )
}

const WORKSPACE_TOML: &str = r#"# The top of a BAML workspace. Its packages are the folders in `apps/` (things
# you run) and `packages/` (code they share) that have a `baml.toml`.

# Share a dependency, then use it in a package with `auth = { workspace = true }`:
# [dependencies]
# auth = { path = "packages/auth" }
"#;

const STARTER_MAIN_BAML: &str = r#"function main() -> string {
  "hello from baml"
}
"#;

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn new(files: &[(&str, &str)]) -> Self {
            let folder = Self(tempfile::tempdir().unwrap());
            for (path, text) in files {
                folder.write(path, text);
            }
            folder
        }

        fn path(&self, path: &str) -> PathBuf {
            fs::canonicalize(self.0.path()).unwrap().join(path)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.path(path)).unwrap()
        }

        /// Every file, sorted.
        fn files(&self) -> Vec<String> {
            fn walk(dir: &Path, root: &Path, files: &mut Vec<String>) {
                for entry in fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        walk(&path, root, files);
                    } else {
                        let relative = path.strip_prefix(root).unwrap();
                        files.push(relative.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
            let mut files = Vec::new();
            walk(&self.path(""), &self.path(""), &mut files);
            files.sort();
            files
        }

        fn init(&self, path: &str, workspace: bool) -> Result<()> {
            self.init_named(path, workspace, None)
        }

        fn init_named(&self, path: &str, workspace: bool, name: Option<&str>) -> Result<()> {
            InitArgs {
                path: self.path(path),
                name: name.map(str::to_string),
                workspace,
            }
            .run(&CommandContext::for_test(None))
            .map(|_| ())
        }

        fn add(&self, path: &str, app: bool) -> Result<()> {
            NewArgs {
                path: self.path(path),
                name: None,
                app,
            }
            .run(&CommandContext::for_test(None))
            .map(|_| ())
        }

        /// `path` loads as a package called `name`.
        fn assert_package(&self, path: &str, name: &str) {
            let package = workspace::load_package(&NativeFiles, &self.path(path)).unwrap();
            assert_eq!(package.name, name);
            assert!(!baml_db::discover_baml_files(&package.source_root()).is_empty());
        }

        fn assert_workspace_works(&self, names: &[&str]) {
            let workspace = workspace::load_workspace(&NativeFiles, &self.path(""));
            assert_eq!(workspace.problems, []);
            let found: Vec<_> = workspace
                .packages
                .iter()
                .map(|package| package.name.as_str())
                .collect();
            assert_eq!(found, names);
        }
    }

    const PACKAGE: &str = "[package]\nname = \"prior\"\n";

    // ── baml init ─────────────────────────────────────────────────────────

    #[test]
    fn init_in_an_empty_folder_makes_one_flat_package() {
        let folder = Folder::new(&[]);
        folder.init("my-cool-app", false).unwrap();
        assert_eq!(
            folder.files(),
            ["my-cool-app/baml.toml", "my-cool-app/main.baml"]
        );
        folder.assert_package("my-cool-app", "my_cool_app");
        assert!(
            folder
                .read("my-cool-app/baml.toml")
                .contains("baml generate add python/pydantic2")
        );
    }

    /// The app's own folders don't become namespaces.
    #[test]
    fn init_in_an_app_keeps_the_baml_in_baml_src() {
        for file in ["package.json", "pyproject.toml", "go.mod", "Shop.csproj"] {
            let folder = Folder::new(&[(&format!("shop/{file}"), ""), ("shop/src/a.ts", "")]);
            folder.init("shop", false).unwrap();
            folder.assert_package("shop", "shop");
            assert!(folder.path("shop/baml_src/main.baml").is_file(), "{file}");
            assert!(folder.read("shop/baml.toml").contains("src = \"baml_src\""));
            assert!(!folder.path("shop/main.baml").exists());
        }
    }

    #[test]
    fn init_workspace_in_an_empty_folder_makes_an_app() {
        let folder = Folder::new(&[]);
        folder.init_named("", true, Some("desk")).unwrap();
        assert_eq!(
            folder.files(),
            [
                "apps/desk/baml.toml",
                "apps/desk/main.baml",
                "baml.workspace.toml"
            ]
        );
        folder.assert_workspace_works(&["desk"]);
    }

    #[test]
    fn init_workspace_in_an_app_makes_a_package() {
        let folder = Folder::new(&[("package.json", "{}")]);
        folder.init_named("", true, Some("desk")).unwrap();
        assert_eq!(
            folder.files(),
            [
                "baml.workspace.toml",
                "package.json",
                "packages/desk/baml.toml",
                "packages/desk/main.baml"
            ]
        );
        folder.assert_workspace_works(&["desk"]);
    }

    #[test]
    fn init_stops_where_there_is_a_project() {
        for (file, text) in [
            ("baml.toml", PACKAGE),
            ("baml.workspace.toml", ""),
            ("baml_src/main.baml", "// mine"),
        ] {
            for workspace in [false, true] {
                let folder = Folder::new(&[(file, text)]);
                let error = folder.init("", workspace).unwrap_err().to_string();
                assert!(
                    error.contains("already") || error.contains("Create"),
                    "{error}"
                );
                assert_eq!(folder.files(), [file]);
                assert_eq!(folder.read(file), text);
            }
        }
    }

    /// A `baml_src/` without a manifest is an earlier project: the error has
    /// the file it is missing.
    #[test]
    fn init_next_to_baml_src_prints_the_manifest_to_create() {
        let folder = Folder::new(&[("my-app/baml_src/main.baml", "")]);
        let error = folder.init("my-app", false).unwrap_err().to_string();
        assert!(
            error.ends_with("name = \"my_app\"\n    src = \"baml_src\""),
            "{error}"
        );
    }

    #[test]
    fn init_keeps_baml_files_that_are_there() {
        let folder = Folder::new(&[("chat.baml", "// mine")]);
        folder.init_named("", false, Some("app")).unwrap();
        assert_eq!(folder.files(), ["baml.toml", "chat.baml"]);

        // In a workspace they would be in no package.
        let folder = Folder::new(&[("chat.baml", "// mine")]);
        let error = folder.init("", true).unwrap_err().to_string();
        assert!(error.contains("chat.baml"), "{error}");
        assert_eq!(folder.files(), ["chat.baml"]);
    }

    #[test]
    fn init_in_a_workspace_only_makes_packages_where_they_belong() {
        let folder = Folder::new(&[
            ("baml.workspace.toml", ""),
            ("apps/web/package.json", "{}"),
            ("tools/report/notes.md", ""),
        ]);
        folder.init("apps/web", false).unwrap();
        assert!(folder.path("apps/web/baml_src/main.baml").is_file());
        folder.assert_workspace_works(&["web"]);

        for (path, workspace) in [
            ("tools/report", false),
            ("packages/a/b", false),
            ("x", true),
        ] {
            let before = folder.files();
            let error = folder.init(path, workspace).unwrap_err().to_string();
            assert!(error.contains("baml new"), "{error}");
            assert_eq!(folder.files(), before);
        }
    }

    // ── Names ─────────────────────────────────────────────────────────────

    #[test]
    fn a_name_that_can_not_be_used_is_refused_before_anything_is_written() {
        for (name, instead) in [
            ("bad name", "bad_name"),
            ("my-app", "my_app"),
            ("App1", "app1"),
            ("1st", "my_1st"),
            ("class", "my_class"),
            ("my\"app", "my_app"),
        ] {
            let folder = Folder::new(&[]);
            let error = folder
                .init_named("new", false, Some(name))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains(&format!("--name {instead}")),
                "{name}: {error}"
            );
            assert!(folder.files().is_empty());
            assert!(!folder.path("new").exists());
        }
    }

    #[test]
    fn a_folder_name_becomes_a_valid_package_name() {
        for (path, name) in [("my-app", "my_app"), ("ai", "my_ai"), ("test", "my_test")] {
            let folder = Folder::new(&[]);
            folder.add(path, false).unwrap();
            folder.assert_package(path, name);
        }
    }

    // ── baml new ──────────────────────────────────────────────────────────

    #[test]
    fn new_outside_any_project_makes_one_flat_package() {
        let folder = Folder::new(&[]);
        folder.add("auth", false).unwrap();
        assert_eq!(folder.files(), ["auth/baml.toml", "auth/main.baml"]);

        let error = folder.add("web", true).unwrap_err().to_string();
        assert!(error.contains("baml init --workspace"), "{error}");
        assert!(!folder.path("web").exists());
    }

    #[test]
    fn new_in_a_workspace_takes_the_path_of_a_package() {
        let folder = Folder::new(&[("baml.workspace.toml", "")]);
        folder.add("packages/auth", false).unwrap();
        folder.add("apps/web", true).unwrap();
        folder.assert_workspace_works(&["web", "auth"]);

        for (path, app) in [("auth/x", false), ("tools/x", false), ("packages/x", true)] {
            assert!(folder.add(path, app).is_err(), "{path}");
        }
        // Another package is already called this.
        let error = folder.add("apps/auth", true).unwrap_err().to_string();
        assert!(error.contains("--name"), "{error}");
        folder.assert_workspace_works(&["web", "auth"]);
    }

    #[test]
    fn new_in_a_single_package_explains_how_to_grow() {
        let folder = Folder::new(&[
            (
                "baml.toml",
                "[package]\nname = \"shop\"\nsrc = \"baml_src\"\n[dependencies]\na = { path = \"../a\" }\n",
            ),
            ("baml_src/main.baml", ""),
        ]);
        let before = folder.files();
        for path in ["auth", "baml_src/auth"] {
            let error = folder.add(path, false).unwrap_err().to_string();
            for part in [
                "`baml.toml` and `baml_src/`",
                "`apps/shop/`",
                "`packages/shop/`",
                "Update each `path`",
                "empty `baml.workspace.toml`",
            ] {
                assert!(error.contains(part), "{part}: {error}");
            }
            assert_eq!(folder.files(), before);
        }
    }

    #[test]
    fn new_refuses_a_path_that_is_there() {
        let folder = Folder::new(&[("file", ""), ("folder/notes.md", "")]);
        for path in ["file", "folder"] {
            let error = folder.add(path, false).unwrap_err().to_string();
            assert!(error.contains("already exists"), "{error}");
            assert!(error.contains("baml init"), "{error}");
        }
        let error = folder.add("missing/app", false).unwrap_err().to_string();
        assert!(error.contains("does not exist"), "{error}");
    }
}

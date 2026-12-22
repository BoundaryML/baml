//! BAML packages with functions written in Rust.
//!
//! What they do is tested in BAML, in `rust_packages/` and `examples/rust_ext`.
//! This file runs those tests, and checks what baml says when a project is wrong.

mod common;
#[path = "common/native.rs"]
#[expect(dead_code, reason = "pack_native_e2e needs more of it")]
mod native;

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use native::{baml_cli_cmd, ensure_native_built};

#[test]
fn library_and_client() {
    // One of its functions is not written, to test what a call to it does.
    baml_tests_pass(&manifest_dir().join("tests/rust_packages"), &[]);
}

#[test]
fn examples() {
    baml_tests_pass(
        &manifest_dir().join("../../../examples/rust_ext"),
        &["--strict"],
    );
}

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Runs the BAML tests of a workspace, in a copy that keeps its Cargo output
/// for the next run.
fn baml_tests_pass(workspace: &Path, options: &[&str]) {
    let copy = Path::new(env!("CARGO_TARGET_TMPDIR")).join(workspace.file_name().unwrap());
    copy_sources(workspace, &copy);
    for command in [["check", "--rust"], ["test", "--native"]] {
        // Compiled BAML cannot switch between tasks on Windows yet.
        if cfg!(windows) && command[0] == "test" {
            continue;
        }
        let args = [&command, options].concat();
        let output = run(&copy, &args);
        assert!(output.status.success(), "{args:?}\n{}", text(&output));
    }
}

/// Makes `to` the same as `from`, except for the output of baml and Cargo.
fn copy_sources(from: &Path, to: &Path) {
    let sources_in = |folder: &Path| {
        let entries = fs::read_dir(folder).unwrap().map(Result::unwrap);
        entries.filter(|entry| {
            ![".baml", "target"]
                .map(OsStr::new)
                .contains(&&*entry.file_name())
        })
    };
    fs::create_dir_all(to).unwrap();
    for old in sources_in(to) {
        let is_dir = old.file_type().unwrap().is_dir();
        let new = from.join(old.file_name());
        if new.exists() && new.is_dir() == is_dir {
            continue;
        }
        if is_dir {
            fs::remove_dir_all(old.path()).unwrap();
        } else {
            fs::remove_file(old.path()).unwrap();
        }
    }
    for entry in sources_in(from) {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_sources(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn run(project: &Path, args: &[&str]) -> Output {
    command(project, args).output().expect("run baml")
}

fn command(project: &Path, args: &[&str]) -> Command {
    let mut command = baml_cli_cmd(&ensure_native_built().baml_cli, args);
    command
        .current_dir(project)
        // As on many CI machines. The tests also read what Cargo prints.
        .env("CARGO_TERM_COLOR", "always");
    command
}

fn text(output: &Output) -> String {
    let (stdout, stderr) = (&output.stdout, &output.stderr);
    let text = String::from_utf8_lossy(stdout).into_owned() + &String::from_utf8_lossy(stderr);
    if cfg!(windows) {
        // The tests look for paths with `/`.
        text.replace('\\', "/")
    } else {
        text
    }
}

/// A folder with a package `auth` that has one Rust function.
struct Project(tempfile::TempDir);

impl Project {
    fn empty() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn new() -> Self {
        let project = Self::empty();
        project.add_package("", "auth");
        project
    }

    /// A workspace with the packages `packages/auth` and `packages/search`.
    fn workspace() -> Self {
        let project = Self::empty();
        project.write("baml.workspace.toml", "");
        for name in ["auth", "search"] {
            let folder = format!("packages/{name}/");
            project.add_package(&folder, name);
            project.write(&format!("{folder}baml_src/lib.rs"), &name_function(name));
        }
        project
    }

    fn add_package(&self, folder: &str, name: &str) {
        self.write(
            &format!("{folder}baml.toml"),
            &format!("[package]\nname = \"{name}\"\n"),
        );
        self.write(
            &format!("{folder}baml_src/main.baml"),
            "rust function hash(text: string) -> string\n\
             function main() -> string { hash(\"hi\") }\n",
        );
    }

    /// A package `app` or `other`, after its folder, without Rust.
    fn add_app(&self, folder: &str, dependencies: &str, main: &str) {
        let name = folder.trim_end_matches('/').rsplit('/').next().unwrap();
        self.write(
            &format!("{folder}baml.toml"),
            &format!("[package]\nname = \"{name}\"\n\n[dependencies]\n{dependencies}\n"),
        );
        self.write(
            &format!("{folder}baml_src/main.baml"),
            &format!("function main() -> string {{ {main} }}\n"),
        );
    }

    /// Every file in `folder`, with its text.
    fn files(&self, folder: &str) -> BTreeMap<PathBuf, String> {
        let everything = format!("{}/**/*", self.path(folder).display());
        glob::glob(&everything)
            .unwrap()
            .map(Result::unwrap)
            .filter(|path| path.is_file())
            .map(|path| (path.clone(), fs::read_to_string(path).unwrap()))
            .collect()
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn replace(&self, path: &str, from: &str, to: &str) {
        let text = fs::read_to_string(self.path(path)).unwrap();
        assert!(text.contains(from), "no {from:?} in {path}\n{text}");
        self.write(path, &text.replace(from, to));
    }

    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    /// Runs a command in `folder`, and returns what it prints.
    #[track_caller]
    fn works(&self, folder: &str, args: &[&str]) -> String {
        let output = run(&self.path(folder), args);
        assert!(output.status.success(), "{args:?}\n{}", text(&output));
        text(&output)
    }

    /// Runs a command that has to fail, and checks what it says.
    #[track_caller]
    fn fails(&self, folder: &str, args: &[&str], expected: &[&str]) {
        let output = run(&self.path(folder), args);
        let text = text(&output);
        assert!(!output.status.success(), "{args:?} should fail\n{text}");
        for expected in expected {
            assert!(text.contains(expected), "no {expected:?} in\n{text}");
        }
        assert!(!text.contains("panicked at crates"), "{text}");
    }
}

/// A `lib.rs` for [`Project::add_package`].
fn name_function(name: &str) -> String {
    format!(
        "use baml_{name}::{{BamlStr, impls}};\n\
         baml_{name}::link!(pub struct Package);\n\
         impl impls::root::Namespace for Package {{\n    \
             fn hash(text: BamlStr) -> BamlStr {{ format!(\"{name} {{text}}\").into() }}\n\
         }}\n"
    )
}

#[test]
fn check_creates_files_that_compile() {
    let project = Project::new();
    project.works("", &["check", "--rust"]);
    for path in [
        "Cargo.toml",
        "rust-toolchain.toml",
        "baml_src/lib.rs",
        ".baml/rust/generated/baml_auth/Cargo.toml",
    ] {
        assert!(project.path(path).is_file(), "{path} is missing");
    }

    let not_written = "`root.hash` isn't written yet";
    project.fails("", &["run", "main", "--native"], &["Todo", not_written]);
    project.fails(
        "",
        &["check", "--rust", "--strict"],
        &[not_written, "baml_src/lib.rs"],
    );
}

#[test]
fn rust_functions_need_native() {
    let project = Project::new();
    let expected = [
        "`auth` has Rust functions, which only run in compiled programs",
        "--native",
    ];
    project.fails("", &["run", "main"], &expected);
    project.fails("", &["test"], &expected);
}

#[test]
fn rust_code_that_does_not_fit() {
    let project = Project::new();
    project.write(
        "baml_src/lib.rs",
        "baml_auth::link!(pub struct Package);\n\
         impl baml_auth::impls::root::Namespace for Package {}\n",
    );
    project.fails(
        "",
        &["check", "--rust"],
        &["missing: `hash`", "baml_src/lib.rs"],
    );

    project.write("baml_src/lib.rs", "baml_auth::link!(pub struct Package);\n");
    project.fails(
        "",
        &["run", "main", "--native"],
        &["the Rust code of `root` is missing"],
    );
}

#[test]
fn files_that_baml_cannot_use() {
    let project = Project::new();
    project.write("rust-toolchain.toml", "[toolchain]\nchannel = \"1.80.0\"\n");
    project.fails("", &["check"], &["rust-toolchain.toml", "1.80.0"]);

    let project = Project::new();
    project.write("Cargo.toml", "[package]\nname = \"something-else\"\n");
    project.fails("", &["check"], &["Cargo.toml"]);
}

#[test]
fn a_cargo_file_that_has_nothing_to_do_with_baml() {
    let project = Project::empty();
    project.write("baml.toml", "[package]\nname = \"app\"\n");
    project.write(
        "baml_src/main.baml",
        "// Not in rust.\nfunction main() -> int { 1 }\n",
    );
    project.write("Cargo.toml", "[package\n");
    project.works("", &["check"]);

    project.write("baml_src/rust.baml", "rust function f() -> int\n");
    project.fails("", &["check"], &["Cargo.toml"]);
}

#[test]
fn rust_that_uses_the_rust_of_another_package() {
    let project = Project::workspace();
    project.replace(
        "packages/auth/baml.toml",
        "name = \"auth\"\n",
        "name = \"auth\"\n\n[dependencies]\nsearch = { path = \"../search\" }\n",
    );
    project.works("", &["check"]);
    project.replace(
        "packages/auth/Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\nbaml_search = { workspace = true }\n",
    );
    project.replace(
        "packages/auth/baml_src/lib.rs",
        "pub struct Package);\n",
        "pub struct Package);\nuse baml_search::impls as _;\n",
    );
    // BAML's own code does not call `search`, and nothing is generated yet.
    fs::remove_dir_all(project.path(".baml")).unwrap();
    let printed = project.works("packages/auth", &["run", "main", "--native"]);
    assert!(printed.contains("auth hi"), "{printed}");
}

#[test]
fn another_package_was_checked_by_an_older_baml() {
    let project = Project::workspace();
    // The second gets the name of the first one's generated crate.
    project.add_package("packages/baml_auth/", "baml_auth");
    project.works("", &["check"]);
    let manifest = project.path(".baml/rust/generated/baml_search/Cargo.toml");
    let current = fs::read_to_string(&manifest).unwrap();
    let moved = current.replace("baml_native_rt\", features", "moved\", features");
    assert_ne!(moved, current);
    fs::write(&manifest, moved).unwrap();
    project.works("packages/auth", &["check", "--rust"]);
    assert_eq!(fs::read_to_string(&manifest).unwrap(), current);
}

#[test]
fn only_one_package_after_a_fresh_clone() {
    let project = Project::workspace();
    project.works("", &["check"]);
    fs::remove_dir_all(project.path(".baml")).unwrap();
    project.works("packages/auth", &["check", "--rust"]);

    // As if baml had stopped in between.
    let search = ".baml/rust/generated/baml_search/src/lib.rs";
    fs::remove_file(project.path(search)).unwrap();
    project.works("packages/auth", &["check", "--rust"]);

    fs::remove_dir_all(project.path(".baml")).unwrap();
    let printed = project.works("packages/auth", &["run", "main", "--native"]);
    assert!(printed.contains("auth hi"), "{printed}");
}

#[test]
fn two_builds_at_the_same_time() {
    let project = Project::workspace();
    project.works("", &["check"]);
    std::thread::scope(|scope| {
        for name in ["auth", "search"] {
            let project = &project;
            scope.spawn(move || {
                for _ in 0..3 {
                    let folder = format!("packages/{name}");
                    let printed = project.works(&folder, &["run", "main", "--native"]);
                    assert!(printed.contains(&format!("{name} hi")), "{printed}");
                }
            });
        }
    });
}

#[test]
fn an_outside_package_that_its_author_has_not_finished() {
    let project = Project::empty();
    project.add_package("theirs/", "auth");
    project.add_app(
        "app/",
        "auth = { path = \"../theirs\" }",
        "auth.hash(\"app\")",
    );
    project.works("app", &["check", "--rust"]);
    let run = ["run", "main", "--native"];
    project.fails("app", &run, &["`auth`", "no `Cargo.toml`", "Its author"]);
    let files = project.files("theirs");
    assert_eq!(files.len(), 2, "{files:?}");

    project.works("theirs", &["check"]);
    project.write(
        "theirs/baml_src/lib.rs",
        "use baml_auth::impls;\nbaml_auth::link!(pub struct Package);\n\
         impl impls::root::Namespace for Package {}\n",
    );
    project.fails("app", &run, &["`hash`", "theirs. Its author has to fix it"]);
}

/// `theirs/` is a workspace with the package `packages/auth`, which uses most
/// of what a `Cargo.toml` can have.
fn their_workspace(project: &Project) {
    project.write("theirs/baml.workspace.toml", "");
    project.add_package("theirs/packages/auth/", "auth");
    project.write(
        "theirs/Cargo.toml",
        "[workspace]\nmembers = [\"packages/auth\", \"shared\"]\n\n\
         [workspace.package]\nversion = \"1.2.3\"\nedition = \"2024\"\n\n\
         [workspace.dependencies]\n\
         baml_auth = { path = \".baml/rust/generated/baml_auth\" }\n\
         shared = { path = \"shared\" }\nhex = \"=0.4.2\"\n\n\
         [workspace.lints.rust]\nunused = \"deny\"\n",
    );
    project.write(
        "theirs/shared/Cargo.toml",
        "[package]\nname = \"shared\"\nversion.workspace = true\nedition.workspace = true\n\n\
         [lints]\nworkspace = true\n",
    );
    project.write(
        "theirs/shared/src/lib.rs",
        "pub const NAME: &str = \"shared\";\n",
    );
    project.write(
        "theirs/packages/auth/Cargo.toml",
        "[package]\nname = \"auth\"\nversion.workspace = true\nedition.workspace = true\n\n\
         [lib]\npath = \"baml_src/lib.rs\"\n\n\
         [dependencies]\nbaml_auth = { workspace = true }\nhex = { workspace = true }\n\
         shared = { workspace = true }\n\n[lints]\nworkspace = true\n",
    );
    project.write(
        "theirs/packages/auth/build.rs",
        "fn main() {\n    println!(\"cargo::rerun-if-changed=data/word.txt\");\n    \
         let word = std::fs::read_to_string(\"data/word.txt\").unwrap();\n    \
         println!(\"cargo::rustc-env=WORD={}\", word.trim());\n}\n",
    );
    project.write("theirs/packages/auth/data/word.txt", "one\n");
    // Not how `cargo fmt` would write it.
    project.write(
        "theirs/packages/auth/baml_src/lib.rs",
        "use baml_auth::{BamlStr, impls};\nbaml_auth::link!(pub struct Package);\n\
         impl impls::root::Namespace for Package {\n\
         fn hash(text: BamlStr) -> BamlStr {\n\
         let unused = 1;\n\
         format!(\"{} {} {} {} {text}\", hex::encode(\"a\"), shared::NAME,\n\
         env!(\"WORD\"), env!(\"CARGO_PKG_VERSION\")).into() }\n}\n",
    );
}

#[test]
fn an_outside_package_is_never_changed() {
    let project = Project::empty();
    their_workspace(&project);
    project.add_app(
        "app/",
        "auth = { path = \"../theirs/packages/auth\" }",
        "auth.hash(\"app\")",
    );
    let before = project.files("theirs");
    let run = ["run", "main", "--native"];
    let printed = project.works("app", &run);
    assert!(printed.contains("61 shared one 1.2.3 app"), "{printed}");
    assert!(!printed.contains("unused"), "{printed}");

    // A project without Rust gets the versions, and no other Cargo files.
    let lock = fs::read_to_string(project.path("app/Cargo.lock")).unwrap();
    assert!(
        lock.contains("name = \"hex\"\nversion = \"0.4.2\""),
        "{lock}"
    );
    assert!(!lock.contains("auth"), "{lock}");
    let ours = fs::read_dir(project.path("app")).unwrap();
    let mut ours: Vec<_> = ours.map(|entry| entry.unwrap().file_name()).collect();
    ours.sort();
    assert_eq!(ours, [".baml", "Cargo.lock", "baml.toml", "baml_src"]);

    // As after a fresh clone.
    fs::remove_dir_all(project.path("app/.baml")).unwrap();
    project.works("app", &["run", "main", "--native", "--locked"]);
    project.works("app", &["check", "--rust"]);
    let again = fs::read_to_string(project.path("app/Cargo.lock")).unwrap();
    assert_eq!(again, lock);
    assert_eq!(project.files("theirs"), before);

    // Changes are in the next build.
    project.write("theirs/packages/auth/data/word.txt", "two\n");
    project.replace("theirs/shared/src/lib.rs", "shared", "common");
    let printed = project.works("app", &run);
    assert!(printed.contains("61 common two 1.2.3 app"), "{printed}");
    project.replace("theirs/packages/auth/baml_src/lib.rs", "{text}", "{text}!");
    let printed = project.works("app", &run);
    assert!(printed.contains("1.2.3 app!"), "{printed}");

    fs::remove_file(project.path("app/Cargo.lock")).unwrap();
    project.fails(
        "app",
        &["run", "main", "--native", "--locked"],
        &["--locked"],
    );
    assert!(!project.path("app/Cargo.lock").exists());

    // And nothing stays when it is no longer used.
    project.works("app", &run);
    project.write("app/baml.toml", "[package]\nname = \"app\"\n");
    project.add_package("app/", "app");
    project.works("app", &["check"]);
    assert!(project.files("app/.baml/rust/outside").is_empty());
    assert!(!project.path("app/.baml/rust/generated/baml_auth").exists());
}

#[test]
fn outside_packages_with_the_names_of_ours() {
    let project = Project::workspace();
    their_workspace(&project);
    project.add_app(
        "apps/app/",
        "auth = { path = \"../../packages/auth\" }\n\
         theirs = { path = \"../../theirs/packages/auth\" }",
        "auth.hash(theirs.hash(\"app\"))",
    );
    project.add_app(
        "apps/other/",
        "auth = { path = \"../../packages/auth\" }",
        "auth.hash(\"other\")",
    );
    // A workspace cannot be inside another one.
    let outer = Project::empty();
    fs::rename(project.path("theirs"), outer.path("theirs")).unwrap();
    let theirs = outer.path("theirs/packages/auth");
    let theirs = theirs.display().to_string().replace('\\', "/");
    project.replace("apps/app/baml.toml", "../../theirs/packages/auth", &theirs);

    let before = outer.files("theirs");
    let printed = project.works("apps/app", &["run", "main", "--native"]);
    assert!(
        printed.contains("auth 61 shared one 1.2.3 app"),
        "{printed}"
    );

    // The lockfile does not depend on what is built.
    let lock = || fs::read_to_string(project.path("Cargo.lock")).unwrap();
    let first = lock();
    assert!(first.contains("name = \"hex\""), "{first}");
    let printed = project.works("apps/other", &["run", "main", "--native", "--locked"]);
    assert!(printed.contains("auth other"), "{printed}");
    assert_eq!(lock(), first);
    // This one has not been looked at before.
    project.works("", &["check", "--rust"]);
    let first = lock();
    assert!(first.contains("name = \"hex\""), "{first}");
    project.works("", &["check", "--rust", "--locked"]);

    // Plain Cargo commands leave their code alone too.
    for args in [&["fmt"][..], &["check", "--locked"], &["test", "--locked"]] {
        let output = std::process::Command::new("cargo")
            .args(args)
            .current_dir(project.path(""))
            .output()
            .unwrap();
        let text = text(&output);
        assert!(output.status.success(), "{args:?}\n{text}");
        assert!(!text.contains("hex"), "{args:?}\n{text}");
    }
    assert_eq!(lock(), first);
    assert_eq!(outer.files("theirs"), before);

    // Only BAML can use their Rust.
    project.write(
        "packages/search/baml.toml",
        &format!(
            "[package]\nname = \"search\"\n\n[dependencies]\ntheirs = {{ path = \"{theirs}\" }}\n"
        ),
    );
    project.replace(
        "Cargo.toml",
        "[workspace.dependencies]\n",
        &format!("[workspace.dependencies]\nauth = {{ path = \"{theirs}\" }}\n"),
    );
    project.replace(
        "packages/search/Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\nauth = { workspace = true }\n",
    );
    project.fails("", &["check"], &["Only BAML can call such a package"]);
}

#[test]
fn outside_packages_that_use_each_other() {
    let project = Project::empty();
    their_workspace(&project);
    let packages = "theirs/packages";
    project.write(
        &format!("{packages}/login/baml.toml"),
        "[package]\nname = \"login\"\n\n[dependencies]\nauth = { path = \"../auth\" }\n",
    );
    project.write(
        &format!("{packages}/login/baml_src/main.baml"),
        "rust function login() -> string\n",
    );
    project.works("theirs", &["check"]);
    project.replace(
        "theirs/Cargo.toml",
        "[workspace.dependencies]\n",
        "[workspace.dependencies]\nauth = { path = \"packages/auth\" }\n",
    );
    project.replace(
        "theirs/packages/login/Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\nauth = { workspace = true }\n",
    );
    project.replace(
        "theirs/packages/auth/baml_src/lib.rs",
        "use baml_auth",
        "pub const ID: &str = \"id\";\nuse baml_auth",
    );
    project.write(
        "theirs/packages/login/baml_src/lib.rs",
        "use baml_login::{BamlStr, impls};\nbaml_login::link!(pub struct Package);\n\
         impl impls::root::Namespace for Package {\n    \
         fn login() -> BamlStr { auth::ID.into() }\n}\n",
    );
    project.add_app(
        "app/",
        "login = { path = \"../theirs/packages/login\" }",
        "login.login()",
    );
    let before = project.files("theirs");
    let printed = project.works("app", &["run", "main", "--native"]);
    assert!(printed.contains("id"), "{printed}");
    assert_eq!(project.files("theirs"), before);

    // A build that stopped after the first file of `versions`: one crate is
    // missing, and one has no `lib.rs`.
    let versions = project.path("app/.baml/rust/versions");
    let crates: Vec<_> = fs::read_dir(&versions)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(crates.len(), 2, "{crates:?}");
    fs::remove_dir_all(&crates[0]).unwrap();
    fs::remove_file(crates[1].join("lib.rs")).unwrap();
    let printed = project.works("app", &["run", "main", "--native"]);
    assert!(printed.contains("id"), "{printed}");
    // Or before it, by an older version of baml.
    fs::remove_file(versions.join("Cargo.toml")).unwrap();
    fs::remove_file(versions.join("lib.rs")).unwrap();
    let printed = project.works("app", &["run", "main", "--native"]);
    assert!(printed.contains("id"), "{printed}");

    // BAML never calls `auth`, but its author is still the one to fix it.
    project.replace("theirs/packages/auth/baml_src/lib.rs", "\"id\"", "1");
    project.fails(
        "app",
        &["run", "main", "--native"],
        &[
            "`auth` is outside this project",
            "packages/auth. Its author",
        ],
    );
}

#[test]
fn what_outside_packages_need_from_their_authors_workspace() {
    let project = Project::empty();
    their_workspace(&project);
    // A package with only a Rust library, which `auth` uses.
    project.write(
        "theirs/packages/helper/baml.toml",
        "[package]\nname = \"helper\"\n",
    );
    project.write(
        "theirs/packages/helper/baml_src/main.baml",
        "function one() -> int { 1 }\n",
    );
    project.write(
        "theirs/packages/helper/Cargo.toml",
        "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [lib]\npath = \"baml_src/lib.rs\"\n\n[dependencies]\nbaml_helper = { workspace = true }\n",
    );
    project.write(
        "theirs/packages/helper/baml_src/lib.rs",
        "pub const WORD: &str = \"helper\";\n",
    );
    // And a BAML package with Rust, whose generated crate `auth` uses.
    project.add_package("theirs/packages/search/", "search");
    project.replace(
        "theirs/packages/auth/baml.toml",
        "name = \"auth\"\n",
        "name = \"auth\"\n\n[dependencies]\nhelper = { path = \"../helper\" }\n\
         search = { path = \"../search\" }\n",
    );
    project.works("theirs", &["check"]);
    project.replace(
        "theirs/Cargo.toml",
        "shared = { path = \"shared\" }\n",
        "shared = { path = \"shared\" }\nhelper = { path = \"packages/helper\" }\n",
    );
    project.replace(
        "theirs/packages/auth/Cargo.toml",
        "shared = { workspace = true }\n",
        "shared = { workspace = true }\nhelper = { workspace = true }\n\
         baml_search = { workspace = true }\n",
    );
    project.replace(
        "theirs/packages/auth/baml_src/lib.rs",
        "baml_auth::link!(pub struct Package);",
        "baml_auth::link!(pub struct Package);\nuse baml_search::impls as _;\n\
         pub const HELPER: &str = helper::WORD;",
    );
    project.add_app(
        "app/",
        "auth = { path = \"../theirs/packages/auth\" }",
        "auth.hash(\"app\")",
    );
    let printed = project.works("app", &["run", "main", "--native"]);
    assert!(printed.contains("61 shared one 1.2.3 app"), "{printed}");
}

#[test]
fn a_native_check_of_every_package_of_a_workspace() {
    let project = Project::workspace();
    for name in ["a", "b", "c", "d"] {
        project.write(
            &format!("packages/{name}/baml.toml"),
            &format!("[package]\nname = \"{name}\"\n"),
        );
        project.write(
            &format!("packages/{name}/baml_src/main.baml"),
            &format!("function {name}(x: int) -> string {{ `{name} ${{x}}` }}\n"),
        );
    }
    let printed = project.works("", &["check", "--native", "--workspace"]);
    assert!(printed.contains("(native)"), "{printed}");
}

fn slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// Writes the library `name` in `library`, with `features`. Its `build.rs`
/// adds a line to `log` each time it runs: the features it was compiled with.
fn library_with_build_script(library: &Project, name: &str, features: &[&str], log: &Path) {
    let declared: Vec<String> = features.iter().map(|f| format!("{f} = []\n")).collect();
    library.write(
        &format!("{name}/Cargo.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [features]\n{}",
            declared.concat()
        ),
    );
    library.write(
        &format!("{name}/src/lib.rs"),
        &format!("pub const WORD: &str = \"{name}\";\n"),
    );
    library.write(
        &format!("{name}/build.rs"),
        &format!(
            "use std::io::Write;\n\
             fn main() {{\n    \
             let all: &[&str] = &{features:?};\n    \
             let features: Vec<&str> = all.iter().copied()\n        \
             .filter(|name| std::env::var_os(format!(\"CARGO_FEATURE_{{}}\", name.to_uppercase())).is_some())\n        \
             .collect();\n    \
             let mut file = std::fs::OpenOptions::new().create(true).append(true)\n        \
             .open(\"{}\").unwrap();\n    \
             writeln!(file, \"{{}}\", features.join(\" \")).unwrap();\n}}\n",
            slashes(log)
        ),
    );
}

#[test]
fn check_and_native_builds_run_a_build_script_once() {
    let project = Project::new();
    project.write("baml_src/lib.rs", &name_function("auth"));
    // A library with a `build.rs`, outside the project like one from crates.io.
    let library = Project::empty();
    let count = library.path("count");
    library_with_build_script(&library, "slow", &[], &count);
    project.works("", &["check"]);
    project.replace(
        "Cargo.toml",
        "[dependencies]\n",
        &format!(
            "[dependencies]\nslow = {{ path = \"{}\" }}\n",
            slashes(&library.path("slow"))
        ),
    );
    project.write(
        "baml_src/run_once.baml",
        "test \"run once\" { assert.equal(main(), main()) }\n",
    );
    let runs = || {
        fs::read_to_string(&count)
            .unwrap_or_default()
            .lines()
            .count()
    };
    // Compiled BAML cannot switch between tasks on Windows yet.
    let native: &[&str] = if cfg!(windows) {
        &["run", "main", "--native"]
    } else {
        &["test", "--native"]
    };
    for command in [
        &["check", "--rust"][..],
        native,
        &["check", "--rust"],
        native,
    ] {
        project.works("", command);
        assert_eq!(runs(), 1, "{command:?}");
    }
    assert!(!project.path("target").exists());

    // And the other way round.
    fs::remove_dir_all(project.path(".baml/rust/target")).unwrap();
    fs::remove_file(&count).unwrap();
    project.works("", native);
    project.works("", &["check", "--rust"]);
    assert_eq!(runs(), 1);
}

#[test]
fn programs_share_what_cargo_compiled() {
    // Compiled BAML cannot switch between tasks on Windows yet.
    if cfg!(windows) {
        return;
    }
    let project = Project::workspace();
    let both = |first: &str, second: &str| {
        format!(
            "{first} = {{ path = \"../../packages/{first}\" }}\n\
             {second} = {{ path = \"../../packages/{second}\" }}"
        )
    };
    // The same packages, in both orders.
    project.add_app(
        "apps/app/",
        &both("auth", "search"),
        "auth.hash(search.hash(\"app\"))",
    );
    project.add_app(
        "apps/other/",
        &both("search", "auth"),
        "search.hash(auth.hash(\"other\"))",
    );
    for folder in [
        "packages/auth/",
        "packages/search/",
        "apps/app/",
        "apps/other/",
    ] {
        project.write(
            &format!("{folder}baml_src/same.baml"),
            "test \"same\" { assert.equal(main(), main()) }\n",
        );
    }
    // Libraries from outside, like those from crates.io. `auth` and `search`
    // each use one that turns on another feature of `shared`, whose `build.rs`
    // writes down the features that it was compiled with.
    let library = Project::empty();
    let log = library.path("runs");
    library_with_build_script(&library, "shared", &["auth", "search"], &log);
    let mut libraries = Vec::new();
    for name in ["auth", "search"] {
        library.write(
            &format!("via_{name}/Cargo.toml"),
            &format!(
                "[package]\nname = \"via_{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                 [dependencies]\nshared = {{ path = \"../shared\", features = [\"{name}\"] }}\n"
            ),
        );
        library.write(&format!("via_{name}/src/lib.rs"), "pub use shared::WORD;\n");
        let path = slashes(&library.path(&format!("via_{name}")));
        libraries.push(format!("via_{name} = {{ path = \"{path}\" }}\n"));
    }
    project.works("", &["check"]);
    project.replace(
        "Cargo.toml",
        "[workspace.dependencies]\n",
        &format!("[workspace.dependencies]\n{}", libraries.concat()),
    );
    for name in ["auth", "search"] {
        project.replace(
            &format!("packages/{name}/Cargo.toml"),
            "[dependencies]\n",
            &format!("[dependencies]\nvia_{name} = {{ workspace = true }}\n"),
        );
        project.replace(
            &format!("packages/{name}/baml_src/lib.rs"),
            "pub struct Package);\n",
            &format!("pub struct Package);\nuse via_{name} as _;\n"),
        );
    }
    let runs = || -> Vec<String> {
        let text = fs::read_to_string(&log).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    };

    project.works("", &["test", "--native", "--workspace"]);
    assert_eq!(runs(), ["auth search"]);
    for folder in ["packages/search", "apps/other", "packages/auth", "apps/app"] {
        project.works(folder, &["test", "--native"]);
    }
    project.works("", &["check", "--rust"]);
    assert_eq!(runs(), ["auth search"]);
    // `auth`, `search`, and both, whatever the order.
    assert_eq!(
        fs::read_dir(project.path(".baml/rust/program"))
            .unwrap()
            .count(),
        3
    );

    // On another computer, where baml has not looked at the other packages yet.
    let start_again = || {
        fs::remove_dir_all(project.path(".baml")).unwrap();
        fs::remove_file(&log).unwrap();
    };
    start_again();
    project.works("", &["check", "--rust"]);
    project.works("packages/auth", &["test", "--native"]);
    project.works("", &["test", "--native", "--workspace"]);
    assert_eq!(runs(), ["auth search"]);
    start_again();
    for folder in ["packages/search", "packages/auth", "apps/app"] {
        project.works(folder, &["test", "--native"]);
    }
    assert_eq!(runs(), ["auth search"]);

    // The Rust of a package that the program does not use is not compiled.
    start_again();
    let code = "use via_search as _;\n";
    let broken = "use via_search as _;\ncompile_error!(\"not finished\");\n";
    project.replace("packages/search/baml_src/lib.rs", code, broken);
    project.works("packages/auth", &["test", "--native"]);
    project.fails("packages/search", &["test", "--native"], &["not finished"]);
    let printed = text(&run(
        &project.path("packages/search"),
        &["test", "--native"],
    ));
    assert!(!printed.contains("profile package spec"), "{printed}");
    project.replace("packages/search/baml_src/lib.rs", broken, code);
    project.works("packages/search", &["test", "--native"]);
    assert_eq!(runs(), ["auth search"]);
}

/// Stable Cargo ignores `[unstable]`, so baml must not make Cargo follow it.
#[test]
fn nightly_settings_of_the_user() {
    let project = Project::empty();
    project.add_package("", "auth");
    project.write("baml_src/lib.rs", &name_function("auth"));
    project.works("", &["run", "main", "--native"]);
    project.write(
        ".cargo/config.toml",
        "[unstable]\nbuild-std = [\"no_such_crate\"]\n",
    );
    fs::remove_dir_all(project.path(".baml/rust/target")).unwrap();
    project.works("", &["run", "main", "--native"]);
}

/// What baml does to share libraries must not reach a Cargo that a `build.rs`
/// runs.
#[test]
fn a_build_script_that_runs_cargo() {
    let project = Project::empty();
    project.add_package("", "auth");
    project.write("baml_src/lib.rs", &name_function("auth"));
    project.works("", &["check", "--rust"]);
    project.write(
        "tool/Cargo.toml",
        "[package]\nname = \"tool\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
    );
    project.write("tool/src/lib.rs", "");
    // Only a nightly Cargo follows this.
    project.write(
        "tool/.cargo/config.toml",
        "[unstable]\nbuild-std = [\"no_such_crate\"]\n",
    );
    project.write(
        "build.rs",
        "use std::{env, path::Path, process::Command};\n\
         fn main() {\n    \
             let tool = Path::new(&env::var(\"CARGO_MANIFEST_DIR\").unwrap()).join(\"tool\");\n    \
             let out = env::var(\"OUT_DIR\").unwrap();\n    \
             let mut cargo = Command::new(env::var(\"CARGO\").unwrap());\n    \
             cargo.args([\"check\", \"--target-dir\", &out]).current_dir(tool);\n    \
             assert!(cargo.status().unwrap().success());\n\
         }\n",
    );
    project.works("", &["run", "main", "--native"]);

    // This one needs the real channel of its Cargo.
    project.write(
        "build.rs",
        "fn main() {\n    \
             let name = \"__CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS\";\n    \
             assert!(std::env::var_os(name).is_none());\n\
         }\n",
    );
    project.works("", &["run", "main", "--native"]);
    // One that really fails says why.
    project.write("build.rs", "fn main() { panic!(\"no compiler for it\") }\n");
    project.fails("", &["run", "main", "--native"], &["no compiler for it"]);
}

/// Baml has a crate in a folder with this name.
#[test]
fn a_package_named_every_package() {
    let project = Project::empty();
    project.add_package("", "every_package");
    project.write("baml_src/lib.rs", &name_function("every_package"));
    project.works("", &["run", "main", "--native"]);
}

/// The project is in a folder of another Cargo workspace, and uses one of its
/// crates.
#[test]
fn a_project_inside_another_cargo_workspace() {
    let project = Project::empty();
    project.write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"a_tool\"]\n\n\
         [workspace.package]\nedition = \"2024\"\n",
    );
    project.write(
        "a_tool/Cargo.toml",
        "[package]\nname = \"a_tool\"\nversion = \"0.1.0\"\nedition.workspace = true\n\n\
         [features]\ndefault = [\"word\"]\nword = []\n",
    );
    project.write(
        "a_tool/src/lib.rs",
        "#[cfg(feature = \"word\")]\npub const WORD: &str = \"tool\";\n",
    );
    project.write("baml/baml.workspace.toml", "");
    project.add_package("baml/packages/auth/", "auth");
    project.write(
        "baml/packages/auth/baml_src/lib.rs",
        &name_function("auth").replace("\"auth {text}\"", "\"{} {text}\", a_tool::WORD"),
    );
    project.works("baml", &["check"]);
    project.replace(
        "baml/Cargo.toml",
        "[workspace.dependencies]\n",
        "[workspace.dependencies]\na_tool = { path = \"../a_tool\" }\n",
    );
    project.replace(
        "baml/packages/auth/Cargo.toml",
        "[dependencies]\n",
        "[dependencies]\na_tool = { workspace = true }\n",
    );
    let printed = project.works("baml/packages/auth", &["run", "main", "--native"]);
    assert!(printed.contains("tool hi"), "{printed}");
}

#[test]
fn an_unfinished_outside_package_that_nothing_calls() {
    let project = Project::new();
    project.add_package("theirs/", "other");
    project.write("baml_src/lib.rs", &name_function("auth"));
    project.write(
        "baml.toml",
        "[package]\nname = \"auth\"\n\n[dependencies]\nother = { path = \"theirs\" }\n",
    );
    let outer = Project::empty();
    fs::rename(project.path("theirs"), outer.path("theirs")).unwrap();
    let theirs = outer.path("theirs").display().to_string();
    let theirs = theirs.replace('\\', "/");
    project.replace("baml.toml", "\"theirs\"", &format!("\"{theirs}\""));
    let printed = project.works("", &["run", "main", "--native"]);
    assert!(printed.contains("auth hi"), "{printed}");

    // With a `Cargo.toml` that has nothing to do with BAML, `--locked` has no
    // `Cargo.lock` to check against.
    let unrelated = Project::empty();
    unrelated.write("baml.toml", "[package]\nname = \"app\"\n\n[dependencies]\n");
    unrelated.replace(
        "baml.toml",
        "[dependencies]\n",
        &format!(
            "[dependencies]\nauth = {{ path = \"{}\" }}\n",
            project.path("").display().to_string().replace('\\', "/")
        ),
    );
    unrelated.write(
        "baml_src/main.baml",
        "function main() -> string { auth.main() }\n",
    );
    unrelated.write(
        "Cargo.toml",
        "[package]\nname = \"unrelated\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    unrelated.write("src/main.rs", "fn main() {}\n");
    unrelated.fails(
        "",
        &["run", "main", "--native", "--locked"],
        &["has nothing to do with BAML"],
    );
    let printed = unrelated.works("", &["run", "main", "--native"]);
    assert!(printed.contains("auth hi"), "{printed}");
    assert!(!unrelated.path("Cargo.lock").exists());

    // Only BAML can use its Rust, also without a workspace.
    outer.works("theirs", &["check"]);
    project.replace(
        "Cargo.toml",
        "[dependencies]\n",
        &format!("[dependencies]\nother = {{ path = \"{theirs}\" }}\n"),
    );
    project.fails("", &["check"], &["Only BAML can call such a package"]);
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_project_is_never_written_to() {
    let project = Project::empty();
    project.add_package("auth/", "auth");
    project.works("auth", &["check"]);
    let own = fs::read_to_string(project.path("auth/baml_src/lib.rs")).unwrap();
    project.write("other/lib.rs", &own);
    fs::remove_file(project.path("auth/baml_src/lib.rs")).unwrap();
    let link = project.path("auth/baml_src/lib.rs");
    std::os::unix::fs::symlink(project.path("other/lib.rs"), link).unwrap();
    project.works("auth", &["check"]);

    project.write("auth/baml_src/oauth.rs", "");
    let expected = ["baml_src/lib.rs", "other/lib.rs", "outside this project"];
    project.fails("auth", &["check"], &expected);
    let other = || fs::read_to_string(project.path("other/lib.rs")).unwrap();
    assert_eq!(other(), own);

    // A link inside the project stays a link.
    let project = Project::empty();
    project.write("baml.workspace.toml", "");
    project.add_package("packages/auth/", "auth");
    project.write("packages/shared.rs", &own);
    let link = project.path("packages/auth/baml_src/lib.rs");
    std::os::unix::fs::symlink("../../shared.rs", &link).unwrap();
    project.write("packages/auth/baml_src/oauth.rs", "");
    project.works("packages/auth", &["check"]);
    assert!(link.is_symlink());
    let shared = fs::read_to_string(project.path("packages/shared.rs")).unwrap();
    assert!(shared.contains("pub mod oauth;"), "{shared}");
}

#[cfg(unix)]
#[test]
fn a_linked_output_folder_outside_the_project_stays_as_it_is() {
    let project = Project::empty();
    project.add_package("auth/", "auth");
    project.add_package("other/", "other");
    project.works("other", &["check"]);
    let everything = format!("{}/**/*", project.path("other").display());
    let files = || -> Vec<PathBuf> {
        let files = glob::glob(&everything).unwrap();
        files.map(Result::unwrap).collect()
    };
    let before = files();
    for folder in [".baml", ".baml/rust", ".baml/rust/generated"] {
        let link = project.path("auth").join(folder);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(project.path("other").join(folder), &link).unwrap();
        project.fails("auth", &["check"], &["outside this project"]);
        assert_eq!(files(), before);
        fs::remove_file(link).unwrap();
    }

    project.write("other/precious", "text");
    project.works("auth", &["check"]);
    let lock = project.path("auth/.baml/rust/lock");
    fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(project.path("other/precious"), &lock).unwrap();
    project.fails("auth", &["check"], &["outside this project"]);
    let precious = fs::read_to_string(project.path("other/precious")).unwrap();
    assert_eq!(precious, "text");
    fs::remove_file(project.path("other/precious")).unwrap();
    project.fails("auth", &["check"], &["outside this project"]);
    assert!(!project.path("other/precious").exists());
}

#[test]
fn two_packages_with_the_same_name() {
    let project = Project::empty();
    project.write("home/baml.workspace.toml", "");
    project.add_package("home/packages/util/", "util");
    project.write("home/packages/util/baml_src/lib.rs", &name_function("util"));
    project.write("other/baml.toml", "[package]\nname = \"util\"\n");
    project.write(
        "other/baml_src/main.baml",
        "function name() -> string { \"other\" }\n",
    );
    project.write(
        "home/apps/app/baml.toml",
        "[package]\nname = \"app\"\n\n[dependencies]\n\
         util = { path = \"../../packages/util\" }\nother = { path = \"../../../other\" }\n",
    );
    project.write(
        "home/apps/app/baml_src/main.baml",
        "function main() -> string { util.hash(other.name()) }\n",
    );
    let printed = project.works("home/apps/app", &["run", "main", "--native"]);
    assert!(printed.contains("util other"), "{printed}");

    // The same, with Rust that the program does not use.
    project.write(
        "other/baml_src/unused.baml",
        "rust function unused() -> int\n",
    );
    let printed = project.works("home/apps/app", &["run", "main", "--native"]);
    assert!(printed.contains("util other"), "{printed}");
}

/// Tests, and what `baml test` adds to run them, change nothing about the Rust.
#[test]
fn tests_do_not_change_the_rust_of_a_package() {
    // Compiled BAML cannot switch between tasks on Windows yet.
    if cfg!(windows) {
        return;
    }
    let project = Project::workspace();
    project.add_app(
        "apps/app/",
        "auth = { path = \"../../packages/auth\" }",
        "auth.hash(\"app\")",
    );
    project.works("apps/app", &["run", "main", "--native"]);
    let generated = project.files(".baml/rust/generated");

    let works_without_compiling = |folder: &str, args: &[&str]| {
        let printed = project.works(folder, args);
        assert!(!printed.contains("Compiled"), "{args:?}\n{printed}");
    };
    for text in ["first", "second"] {
        project.write(
            "packages/auth/baml_src/some.baml",
            &format!("test \"{text}\" {{ assert.equal(main(), \"auth hi\") }}\n"),
        );
        works_without_compiling("packages/auth", &["test", "--native"]);
        works_without_compiling("packages/auth", &["run", "main", "--native"]);
        works_without_compiling("apps/app", &["run", "main", "--native"]);
    }
    assert_eq!(project.files(".baml/rust/generated"), generated);
}

/// Another baml writes new Rust after this one has read the old BAML code, and
/// before Cargo compiles. The two must not end up in one program.
#[cfg(unix)]
#[test]
fn rust_for_another_interface_is_not_linked() {
    use std::os::unix::fs::PermissionsExt as _;

    let project = Project::empty();
    project.add_package("", "auth");
    let baml = "rust function size(of: int) -> int\nfunction main() -> int { size(7) }\n";
    let rust = "use baml_auth::{BamlStr, impls};\n\
                baml_auth::link!(pub struct Package);\n\
                type Of = i64;\n\
                const _: Option<BamlStr> = None;\n\
                impl impls::root::Namespace for Package {\n    \
                    fn size(_of: Of) -> i64 { 1 }\n\
                }\n";
    project.write("baml_src/main.baml", baml);
    project.write("baml_src/lib.rs", rust);
    let new_baml = baml
        .replace("of: int", "of: string")
        .replace('7', "\"seven\"");
    project.write("new/main.baml", &new_baml);
    project.write("new/lib.rs", &rust.replace("Of = i64", "Of = BamlStr"));

    let rustup =
        String::from_utf8(Command::new("which").arg("rustup").output().unwrap().stdout).unwrap();
    project.write(
        "bin/rustup",
        &format!(
            "#!/bin/sh\n\
             case \"$*\" in *\"cargo rustc\"*)\n\
             if mv '{0}/new' '{0}/used' 2>/dev/null; then\n\
             cp '{0}/used/main.baml' '{0}/used/lib.rs' '{0}/baml_src/'\n\
             (cd '{0}' && '{1}' check) >/dev/null 2>&1\n\
             fi;;\n\
             esac\n\
             exec '{2}' \"$@\"\n",
            project.path("").display(),
            ensure_native_built().baml_cli.display(),
            rustup.trim()
        ),
    );
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(project.path("bin/rustup"), executable).unwrap();
    let path = std::env::var("PATH").unwrap();
    let output = command(&project.path(""), &["run", "main", "--native"])
        .env_remove("BAML_RUSTC")
        .env("PATH", format!("{}:{path}", project.path("bin").display()))
        .output()
        .unwrap();
    assert!(project.path("used").exists(), "{}", text(&output));
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("link failed"), "{}", text(&output));
    // Without another baml, the new code works.
    project.works("", &["run", "main", "--native"]);
}

#[test]
fn a_new_file_gets_a_mod_line() {
    let project = Project::new();
    project.works("", &["check"]);
    let lib_rs = || fs::read_to_string(project.path("baml_src/lib.rs")).unwrap();
    let before = lib_rs();

    project.write(
        "baml_src/oauth/github.rs",
        "pub fn f() -> i64 { \"text\" }\n",
    );
    project.fails("", &["check", "--rust"], &["Updated", "github.rs:1"]);
    let modules = "pub mod oauth {\n    pub mod github;\n}\n// </baml>\n";
    assert_eq!(lib_rs(), before.replace("// </baml>\n", modules));

    fs::remove_dir_all(project.path("baml_src/oauth")).unwrap();
    project.works("", &["check", "--rust"]);
    assert_eq!(lib_rs(), before);

    let without = before.replace(
        "// <baml> Written by baml. Edits in here are replaced.\n",
        "",
    );
    project.write(
        "baml_src/lib.rs",
        &without.replace("// </baml>\n", "mod listed;\n"),
    );
    let own = lib_rs();
    project.write("baml_src/listed.rs", "");
    project.write("baml_src/.ignore", "scratch.rs\n");
    project.write("baml_src/scratch.rs", "not Rust");
    project.write("baml_src/forgotten.rs", "");
    let printed = project.works("", &["check"]);
    assert!(
        printed.contains("forgotten.rs, because no `mod`"),
        "{printed}"
    );
    assert!(!printed.contains("listed.rs,"), "{printed}");
    assert!(!printed.contains("scratch.rs"), "{printed}");
    assert_eq!(lib_rs(), own);
}

#[test]
fn starter_code_for_names_that_rust_uses_too() {
    let project = Project::new();
    let classes = "rust class Session { rust function id(self) -> int }\n\
                   rust class Handle { rust function id(self) -> int }\n\
                   rust class Package { rust function id(self) -> int }\n";
    project.write(
        "baml_src/main.baml",
        &format!(
            "{classes}class User {{ name: string }}\n\
             //rust:async\nrust function save(user: User, session: Session) -> Session\n"
        ),
    );
    project.write("baml_src/oauth/oauth.baml", classes);
    project.works("", &["check", "--rust"]);

    project.write("baml_src/Namespace/main.baml", classes);
    project.fails("", &["check"], &["Namespace", "Rename"]);
}

#[test]
fn a_workspace_that_has_cargo_files_already() {
    let project = Project::empty();
    project.write("baml.workspace.toml", "");
    let manifest = "# ours\n[workspace]\nresolver = \"2\"\nmembers = [\"tools\"]\n";
    project.write("Cargo.toml", manifest);
    project.write("tools/Cargo.toml", "[package]\nname = \"tools\"\n");
    project.write("tools/src/lib.rs", "");
    project.add_package("packages/auth/", "auth");
    project.works("", &["check", "--rust"]);
    project.fails(
        "",
        &["run", "-p", "auth", "main", "--native"],
        &["`root.hash` isn't written yet"],
    );
}

#[test]
fn a_package_that_moves_into_a_workspace() {
    let project = Project::empty();
    project.add_package("packages/auth/", "auth");
    project.works("packages/auth", &["check"]);
    project.write("baml.workspace.toml", "");

    let manifest = "packages/auth/Cargo.toml";
    project.fails("", &["check"], &["Remove the line `[workspace]`"]);
    project.replace(manifest, "[workspace]", "#");
    let line = "baml_auth = { workspace = true }";
    project.fails("", &["check"], &[line]);
    let old_line = "baml_auth = { path = \".baml/rust/generated/baml_auth\" }";
    project.replace(manifest, old_line, line);
    project.works("", &["check", "--rust"]);

    project.replace("Cargo.toml", "\".baml", "\"packages/auth/.baml");
    project.fails("", &["check"], &["the wrong path", old_line]);
}

#[test]
fn checks_at_the_same_time_add_every_package() {
    let project = Project::empty();
    project.write("baml.workspace.toml", "");
    let names = ["one", "two", "three", "four"];
    for name in names {
        project.add_package(&format!("packages/{name}/"), name);
    }
    std::thread::scope(|scope| {
        for name in names {
            let project = &project;
            scope.spawn(move || project.works("", &["check", "-p", name]));
        }
    });
    let manifest = fs::read_to_string(project.path("Cargo.toml")).unwrap();
    for name in names {
        assert!(
            manifest.contains(&format!("\nbaml_{name} = ")),
            "{manifest}"
        );
    }
}

#[test]
fn a_renamed_package() {
    let project = Project::new();
    project.write("baml_src/lib.rs", &name_function("auth"));
    project.works("", &["check", "--rust"]);

    let not_ours = ".baml/rust/generated/mine/notes.txt";
    project.write(not_ours, "");
    project.replace("baml.toml", "auth", "login");
    let line = "baml_login = { path = \".baml/rust/generated/baml_login\" }";
    project.fails("", &["check", "--rust"], &["Cargo.toml", line]);

    let old_line = line.replace("login", "auth");
    project.replace("Cargo.toml", &old_line, line);
    project.replace("baml_src/lib.rs", "baml_auth", "baml_login");
    project.works("", &["check", "--rust"]);
    assert!(!project.path(".baml/rust/generated/baml_auth").exists());
    assert!(project.path(not_ours).exists());
}

#[test]
fn a_generated_crate_for_some_platforms_only() {
    let project = Project::new();
    project.write("baml_src/lib.rs", &name_function("auth"));
    project.works("", &["check"]);
    project.replace(
        "Cargo.toml",
        "[dependencies]",
        "[target.'cfg(any(unix, windows))'.dependencies]",
    );
    project.works("", &["check", "--rust"]);
}

#[test]
fn library_versions_belong_in_the_root() {
    let project = Project::workspace();
    project.works("", &["check"]);
    let manifest = "packages/auth/Cargo.toml";
    let types = "baml_auth = { workspace = true }\n";

    let with_itoa = format!("{types}itoa = {{ version = \"1.0.19\", optional = true }}\n");
    project.replace(manifest, types, &with_itoa);
    project.fails(
        "",
        &["check"],
        &[
            "auth sets its own version of `itoa`",
            "  [workspace.dependencies]\n  itoa = \"1.0.19\"\n",
            "  itoa = { workspace = true, optional = true }",
        ],
    );

    let root = "[workspace.dependencies]\n";
    let shared = "tool = { path = \"tools/tool\", features = [\"base\", \"both\"] }\n";
    project.replace("Cargo.toml", root, &format!("{root}{shared}"));
    let with_tool =
        format!("{types}tool = {{ workspace = true, features = [\"both\", \"extra\"] }}\n");
    project.replace(manifest, &with_itoa, &with_tool);
    project.fails(
        "",
        &["check"],
        &[
            "auth sets its own features of `tool`",
            "features = [\"base\", \"both\", \"extra\"]",
            "path = \"tools/tool\"",
            "  tool = { workspace = true }",
        ],
    );
    project.replace("Cargo.toml", shared, "");

    project.replace(
        manifest,
        &with_tool,
        &format!("{types}search = {{ workspace = true }}\n"),
    );
    project.replace(
        "Cargo.toml",
        "[workspace.dependencies]\n",
        "[workspace.dependencies]\nsearch = { path = \"packages/search\" }\n",
    );
    project.fails("", &["check"], &["it has to depend on that", "baml.toml"]);
}

#[test]
fn locked_never_changes_the_lockfile() {
    let project = Project::new();
    project.write("baml_src/lib.rs", &name_function("auth"));
    let locked = ["run", "main", "--native", "--locked"];
    project.fails("", &locked, &["--locked"]);
    assert!(!project.path("Cargo.lock").exists());

    project.works("", &["run", "main", "--native"]);
    project.works("", &locked);
    project.fails("", &["run", "main", "--locked"], &["`--native`"]);
}

#[test]
fn offline_never_installs_rust() {
    let project = Project::new();
    let no_rust = tempfile::tempdir().unwrap();
    let args = ["check", "--rust", "--offline"];
    let output = baml_cli_cmd(&ensure_native_built().baml_cli, &args)
        .current_dir(project.path(""))
        .env_remove("BAML_RUSTC")
        .env("RUSTUP_HOME", no_rust.path())
        // Stops a download that should not happen.
        .env("RUSTUP_DIST_SERVER", "http://127.0.0.1:9")
        .output()
        .expect("run baml");
    let text = text(&output);
    assert!(!output.status.success(), "{text}");
    assert!(text.contains("Run `rustup toolchain install"), "{text}");

    project.works("", &args);
}

#[test]
fn fmt_formats_the_rust_of_a_package_and_no_other() {
    let project = Project::new();
    let files = [
        "baml_src/lib.rs",
        "baml_src/nested/more.rs",
        "other/main.rs",
    ];
    for file in files {
        project.write(file, "fn  f( ) { }\nmod   missing;\n");
    }
    let unformatted = run(project.path("").as_path(), &["fmt", "--check"]);
    assert!(!unformatted.status.success(), "{}", text(&unformatted));

    let formatted = run(project.path("").as_path(), &["fmt", "."]);
    assert!(formatted.status.success(), "{}", text(&formatted));
    let read = |file: &str| fs::read_to_string(project.path(file)).unwrap();
    assert_eq!(read(files[0]), "fn f() {}\nmod missing;\n");
    assert_eq!(read(files[1]), read(files[0]));
    assert_eq!(read(files[2]), "fn  f( ) { }\nmod   missing;\n");

    project.write("baml_src/lib.rs", "fn f( {\n");
    let broken = run(project.path("").as_path(), &["fmt"]);
    assert!(!broken.status.success());
    assert!(text(&broken).contains("lib.rs:1"), "{}", text(&broken));
}

#[test]
fn incremental_rust_tier1_tier2_and_unannotated_why() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(
        "baml.toml",
        "[package]\nname = \"incr_rust\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(".gitignore", ".baml/\n");
    project.write(
        "baml_src/main.baml",
        r#"
//baml:effects none
rust function alpha(x: int) -> int

//baml:effects none
rust function beta(x: int) -> int

rust function mystery(x: int) -> int

test "calls alpha" {
    assert.equal(alpha(2), 5)
}

test "calls beta" {
    assert.equal(beta(2), 14)
}

test "calls mystery" {
    assert.equal(mystery(2), 2)
}

test "pure baml" {
    assert.equal(1 + 1, 2)
}
"#,
    );
    project.write(
        "baml_src/lib.rs",
        r#"
use baml_incr_rust::impls;

baml_incr_rust::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn alpha(x: i64) -> i64 {
        x.wrapping_mul(2).wrapping_add(1)
    }

    fn beta(x: i64) -> i64 {
        x.wrapping_mul(7)
    }

    fn mystery(x: i64) -> i64 {
        x
    }
}
"#,
    );

    let run_cli = |args: &[&str]| {
        command(&dir, args)
            .env("CI", "1")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .output()
            .expect("run baml")
    };

    // Scaffold Cargo.toml / Cargo.lock / rust-toolchain.toml via `baml check --rust`.
    let check = run_cli(&["check", "--rust"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    // 1. Warm the native build & Tier 1/Tier 2 baseline on clean HEAD via `--all`.
    let warm = run_cli(&["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));
    let snap_files: Vec<_> = glob::glob(&format!(
        "{}/.baml/rust/target/*/*/symbol-hashes/*.json",
        dir.display()
    ))
    .unwrap()
    .flatten()
    .collect();
    assert!(
        !snap_files.is_empty(),
        "expected Tier 2 symbol-hashes snapshot to be persisted after clean native build"
    );

    // 2. Clean HEAD: `--list --why` selects ONLY "calls mystery" (unannotated),
    //    pruning "calls alpha", "calls beta", and "pure baml", and prints
    //    actionable `//baml:effects none` advice instead of `ignore_effects`.
    let why_out = run_cli(&["test", "--native", "--list", "--why", "--since", "HEAD"]);
    assert!(why_out.status.success(), "{}", text(&why_out));
    let why_stdout = String::from_utf8_lossy(&why_out.stdout);
    let why_stderr = String::from_utf8_lossy(&why_out.stderr);
    assert!(why_stdout.contains("root::calls mystery"), "{why_stdout}");
    assert!(!why_stdout.contains("root::calls alpha"), "{why_stdout}");
    assert!(!why_stdout.contains("root::calls beta"), "{why_stdout}");
    assert!(!why_stdout.contains("root::pure baml"), "{why_stdout}");
    assert!(
        why_stdout.contains("[unannotated rust] root.mystery"),
        "{why_stdout}"
    );
    assert!(
        why_stderr.contains("call unannotated rust functions (root.mystery: 1)"),
        "{why_stderr}"
    );
    assert!(why_stderr.contains("//baml:effects none"), "{why_stderr}");
    assert!(!why_stderr.contains("ignore_effects"), "{why_stderr}");

    // 3. Edit ONLY `alpha` in `baml_src/lib.rs` (leaving `beta` untouched).
    //    Tier 2 compiled symbol-closure diff narrows selection to ONLY
    //    `calls alpha` (+ unannotated `calls mystery`), pruning BOTH
    //    `pure baml` AND `calls beta`!
    project.write(
        "baml_src/lib.rs",
        r#"
use baml_incr_rust::impls;

baml_incr_rust::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn alpha(x: i64) -> i64 {
        x.wrapping_mul(3).wrapping_add(99)
    }

    fn beta(x: i64) -> i64 {
        x.wrapping_mul(7)
    }

    fn mystery(x: i64) -> i64 {
        x
    }
}
"#,
    );
    let tier2 = run_cli(&["test", "--native", "--list", "--why", "--since", "HEAD"]);
    assert!(tier2.status.success(), "{}", text(&tier2));
    let tier2_stdout = String::from_utf8_lossy(&tier2.stdout);
    let snap_json = fs::read_to_string(&snap_files[0]).unwrap();
    assert!(tier2_stdout.contains("root::calls alpha"), "{tier2_stdout}");
    assert!(
        tier2_stdout.contains("root::calls mystery"),
        "{tier2_stdout}"
    );
    assert!(
        !tier2_stdout.contains("root::calls beta"),
        "Tier 2 should prune untouched Rust fn `beta`:\nstdout:\n{tier2_stdout}\nsnap:\n{snap_json}"
    );
    assert!(
        !tier2_stdout.contains("root::pure baml"),
        "Tier 2 should prune pure BAML test: {tier2_stdout}"
    );

    // 4. Remove cached symbol-hashes -> Tier 1 fallback still prunes `pure baml`
    //    while conservatively selecting both `calls alpha` and `calls beta`.
    for entry in glob::glob(&format!(
        "{}/.baml/rust/target/*/*/symbol-hashes",
        dir.display()
    ))
    .unwrap()
    .flatten()
    {
        fs::remove_dir_all(entry).unwrap();
    }
    let tier1 = run_cli(&["test", "--native", "--list", "--since", "HEAD"]);
    assert!(tier1.status.success(), "{}", text(&tier1));
    let tier1_stdout = String::from_utf8_lossy(&tier1.stdout);
    assert!(tier1_stdout.contains("root::calls alpha"), "{tier1_stdout}");
    assert!(tier1_stdout.contains("root::calls beta"), "{tier1_stdout}");
    assert!(
        tier1_stdout.contains("root::calls mystery"),
        "{tier1_stdout}"
    );
    assert!(
        !tier1_stdout.contains("root::pure baml"),
        "Tier 1 should still prune pure BAML test: {tier1_stdout}"
    );
}

fn run_ci_cli(dir: &Path, args: &[&str]) -> Output {
    command(dir, args)
        .env("CI", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .output()
        .expect("run baml")
}

fn clear_symbol_hashes(dir: &Path) {
    for entry in glob::glob(&format!(
        "{}/.baml/rust/target/*/*/symbol-hashes",
        dir.display()
    ))
    .unwrap()
    .flatten()
    {
        fs::remove_dir_all(entry).unwrap();
    }
}

#[test]
fn incremental_rust_direct_dep_prunes_pure_and_untouched_dep_fns() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(
        "baml.workspace.toml",
        "[rust]\nprofile = \"dev\"\n\n[dependencies]\ncrypto = { path = \"packages/crypto\" }\n",
    );
    project.write(".gitignore", ".baml/\n");
    project.write(
        "packages/crypto/baml.toml",
        "[package]\nname = \"crypto\"\n",
    );
    project.write(
        "packages/crypto/baml_src/lib.baml",
        r#"
//baml:effects none
rust function sign(n: int) -> int

//baml:effects none
rust function verify(n: int) -> int
"#,
    );
    project.write(
        "packages/crypto/baml_src/lib.rs",
        r#"
use baml_crypto::impls;

baml_crypto::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn sign(n: i64) -> i64 {
        n.wrapping_mul(3).wrapping_add(1)
    }

    fn verify(n: i64) -> i64 {
        n.wrapping_mul(5)
    }
}
"#,
    );
    project.write(
        "apps/app/baml.toml",
        "[package]\nname = \"app\"\n\n[dependencies]\ncrypto = { workspace = true }\n",
    );
    project.write(
        "apps/app/baml_src/main.baml",
        r#"
test "calls sign" {
    assert.equal(crypto.sign(2), 7)
}

test "calls verify" {
    assert.equal(crypto.verify(2), 10)
}

test "pure local" {
    assert.equal(1 + 1, 2)
}
"#,
    );

    let check = run_ci_cli(&dir, &["check", "--rust", "-p", "app"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    // Warm Tier 2 baseline snapshot on clean HEAD.
    let warm = run_ci_cli(&dir, &["test", "--native", "-p", "app", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));

    // Edit ONLY `sign` in `packages/crypto/baml_src/lib.rs`.
    project.write(
        "packages/crypto/baml_src/lib.rs",
        r#"
use baml_crypto::impls;

baml_crypto::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn sign(n: i64) -> i64 {
        n.wrapping_mul(11).wrapping_add(7)
    }

    fn verify(n: i64) -> i64 {
        n.wrapping_mul(5)
    }
}
"#,
    );

    // Tier 2: ONLY "calls sign" runs; both "calls verify" and "pure local" are pruned!
    let tier2 = run_ci_cli(
        &dir,
        &["test", "--native", "-p", "app", "--list", "--since", "HEAD"],
    );
    assert!(tier2.status.success(), "{}", text(&tier2));
    let tier2_out = String::from_utf8_lossy(&tier2.stdout);
    assert!(tier2_out.contains("root::calls sign"), "{tier2_out}");
    assert!(
        !tier2_out.contains("root::calls verify"),
        "Tier 2 should prune untouched dep Rust fn `verify`: {tier2_out}"
    );
    assert!(
        !tier2_out.contains("root::pure local"),
        "Tier 2 should prune pure local test: {tier2_out}"
    );

    // Clear symbol-hashes -> Tier 1 selects both dep Rust callers, still pruning "pure local".
    clear_symbol_hashes(&dir);
    let tier1 = run_ci_cli(
        &dir,
        &["test", "--native", "-p", "app", "--list", "--since", "HEAD"],
    );
    assert!(tier1.status.success(), "{}", text(&tier1));
    let tier1_out = String::from_utf8_lossy(&tier1.stdout);
    assert!(tier1_out.contains("root::calls sign"), "{tier1_out}");
    assert!(tier1_out.contains("root::calls verify"), "{tier1_out}");
    assert!(
        !tier1_out.contains("root::pure local"),
        "Tier 1 should still prune pure local test: {tier1_out}"
    );
}

#[test]
fn incremental_rust_transitive_dep_chain_baml_and_rust() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(
        "baml.workspace.toml",
        "[rust]\nprofile = \"dev\"\n\n[dependencies]\nleaf = { path = \"packages/leaf\" }\nmid = { path = \"packages/mid\" }\n",
    );
    project.write(".gitignore", ".baml/\n");
    project.write("packages/leaf/baml.toml", "[package]\nname = \"leaf\"\n");
    let leaf_baml = r#"
function tag_a() -> string { "a1" }
function tag_b() -> string { "b1" }

//baml:effects none
rust function compute_a(x: int) -> int

//baml:effects none
rust function compute_b(x: int) -> int
"#;
    project.write("packages/leaf/baml_src/leaf.baml", leaf_baml);
    project.write(
        "packages/leaf/baml_src/lib.rs",
        r#"
use baml_leaf::impls;

baml_leaf::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn compute_a(x: i64) -> i64 {
        x.wrapping_add(10)
    }

    fn compute_b(x: i64) -> i64 {
        x.wrapping_mul(4)
    }
}
"#,
    );
    project.write(
        "packages/mid/baml.toml",
        "[package]\nname = \"mid\"\n\n[dependencies]\nleaf = { workspace = true }\n",
    );
    project.write(
        "packages/mid/baml_src/mid.baml",
        r#"
function get_tag_a() -> string { leaf.tag_a() }
function get_tag_b() -> string { leaf.tag_b() }
function run_a(x: int) -> int { leaf.compute_a(x) }
function run_b(x: int) -> int { leaf.compute_b(x) }
"#,
    );
    project.write(
        "apps/app/baml.toml",
        "[package]\nname = \"app\"\n\n[dependencies]\nmid = { workspace = true }\n",
    );
    project.write(
        "apps/app/baml_src/main.baml",
        r#"
test "via mid baml a" { assert.equal(mid.get_tag_a(), "a1") }
test "via mid baml b" { assert.equal(mid.get_tag_b(), "b1") }
test "via mid rust a" { assert.equal(mid.run_a(2), 12) }
test "via mid rust b" { assert.equal(mid.run_b(2), 8) }
test "app local" { assert.equal(2 + 2, 4) }
"#,
    );

    let check = run_ci_cli(&dir, &["check", "--rust", "-p", "app"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    let warm = run_ci_cli(&dir, &["test", "--native", "-p", "app", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));

    // 1. Edit ONLY `leaf.tag_a` (BAML in transitive dep's dep).
    project.write(
        "packages/leaf/baml_src/leaf.baml",
        &leaf_baml.replace("\"a1\"", "\"a2\""),
    );
    let baml_edit = run_ci_cli(
        &dir,
        &["test", "--native", "-p", "app", "--list", "--since", "HEAD"],
    );
    assert!(baml_edit.status.success(), "{}", text(&baml_edit));
    let baml_out = String::from_utf8_lossy(&baml_edit.stdout);
    assert!(baml_out.contains("root::via mid baml a"), "{baml_out}");
    assert!(!baml_out.contains("root::via mid baml b"), "{baml_out}");
    assert!(!baml_out.contains("root::via mid rust a"), "{baml_out}");
    assert!(!baml_out.contains("root::via mid rust b"), "{baml_out}");
    assert!(!baml_out.contains("root::app local"), "{baml_out}");

    // 2. Revert BAML and edit ONLY `leaf.compute_a` (Rust in transitive dep's dep).
    project.write("packages/leaf/baml_src/leaf.baml", leaf_baml);
    project.write(
        "packages/leaf/baml_src/lib.rs",
        r#"
use baml_leaf::impls;

baml_leaf::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn compute_a(x: i64) -> i64 {
        x.wrapping_add(99)
    }

    fn compute_b(x: i64) -> i64 {
        x.wrapping_mul(4)
    }
}
"#,
    );
    let rust_edit = run_ci_cli(
        &dir,
        &["test", "--native", "-p", "app", "--list", "--since", "HEAD"],
    );
    assert!(rust_edit.status.success(), "{}", text(&rust_edit));
    let rust_out = String::from_utf8_lossy(&rust_edit.stdout);
    assert!(rust_out.contains("root::via mid rust a"), "{rust_out}");
    assert!(
        !rust_out.contains("root::via mid rust b"),
        "Tier 2 should prune untouched transitive Rust fn: {rust_out}"
    );
    assert!(!rust_out.contains("root::via mid baml a"), "{rust_out}");
    assert!(!rust_out.contains("root::via mid baml b"), "{rust_out}");
    assert!(!rust_out.contains("root::app local"), "{rust_out}");
}

#[test]
fn incremental_rust_class_drop_impl_marks_callers_dirty_tier2() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(
        "baml.toml",
        "[package]\nname = \"drop_test\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(".gitignore", ".baml/\n");
    project.write(
        "baml_src/main.baml",
        r#"
rust class Counter {
    //baml:effects none
    rust function create(n: int) -> Counter
    //baml:effects none
    rust function value(self) -> int
}

//baml:effects none
rust function other(x: int) -> int

test "uses counter" {
    let c = Counter.create(5);
    assert.equal(c.value(), 5)
}

test "uses other" {
    assert.equal(other(3), 9)
}

test "pure baml" {
    assert.equal(1 + 1, 2)
}
"#,
    );
    let make_lib = |drop_delta: i64| {
        format!(
            r#"
use std::sync::{{
    Arc,
    atomic::{{AtomicI64, Ordering::Relaxed}},
}};

use baml_drop_test::impls;

baml_drop_test::link!(pub struct Package);

static DROPPED: AtomicI64 = AtomicI64::new(0);

pub struct Counter {{
    n: i64,
}}

impl Drop for Counter {{
    fn drop(&mut self) {{
        DROPPED.fetch_add({drop_delta}, Relaxed);
    }}
}}

impl impls::root::Namespace for Package {{
    type Counter = Counter;

    fn other(x: i64) -> i64 {{
        x.wrapping_mul(3)
    }}
}}

impl impls::root::Counter for Counter {{
    fn create(n: i64) -> Arc<Self> {{
        Arc::new(Self {{ n }})
    }}

    fn value(self: Arc<Self>) -> i64 {{
        self.n
    }}
}}
"#
        )
    };
    project.write("baml_src/lib.rs", &make_lib(1));

    let check = run_ci_cli(&dir, &["check", "--rust"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    let warm = run_ci_cli(&dir, &["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));

    // Edit ONLY `impl Drop for Counter` (leaving `create`, `value`, and `other` untouched).
    project.write("baml_src/lib.rs", &make_lib(42));

    let tier2 = run_ci_cli(&dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(tier2.status.success(), "{}", text(&tier2));
    let out = String::from_utf8_lossy(&tier2.stdout);
    assert!(
        out.contains("root::uses counter"),
        "editing Drop for rust class Counter must dirty Counter callers: {out}"
    );
    assert!(
        !out.contains("root::uses other"),
        "editing Drop for Counter should not dirty unrelated fn `other`: {out}"
    );
    assert!(!out.contains("root::pure baml"), "{out}");
}

#[test]
fn incremental_rust_sibling_path_crate_tier1_and_tier2() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(".gitignore", ".baml/\nshared_rust/target/\n");
    project.write(
        "shared_rust/Cargo.toml",
        "[package]\nname = \"shared_rust\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    project.write(
        "shared_rust/src/lib.rs",
        r#"
#[inline(never)]
pub fn shared_a(x: i64) -> i64 {
    x.wrapping_add(1)
}

#[inline(never)]
pub fn shared_b(x: i64) -> i64 {
    x.wrapping_mul(2)
}
"#,
    );
    project.write(
        "baml_app/baml.toml",
        "[package]\nname = \"baml_app\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(
        "baml_app/baml_src/main.baml",
        r#"
//baml:effects none
rust function fn_a(x: int) -> int

//baml:effects none
rust function fn_b(x: int) -> int

test "calls a" { assert.equal(fn_a(2), 3) }
test "calls b" { assert.equal(fn_b(2), 4) }
test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    project.write(
        "baml_app/baml_src/lib.rs",
        r#"
use baml_baml_app::impls;

baml_baml_app::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn fn_a(x: i64) -> i64 {
        shared_rust::shared_a(x)
    }

    fn fn_b(x: i64) -> i64 {
        shared_rust::shared_b(x)
    }
}
"#,
    );

    let app_dir = dir.join("baml_app");
    // Scaffold `baml_app/Cargo.toml` first, then add sibling path dep `shared_rust`.
    let _ = run_ci_cli(&app_dir, &["check"]);
    let cargo_toml_path = app_dir.join("Cargo.toml");
    let cargo_toml = fs::read_to_string(&cargo_toml_path).unwrap();
    fs::write(
        &cargo_toml_path,
        cargo_toml.replace(
            "[dependencies]\n",
            "[dependencies]\nshared_rust = { path = \"../shared_rust\" }\n",
        ),
    )
    .unwrap();
    let check = run_ci_cli(&app_dir, &["check", "--rust"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    let warm = run_ci_cli(&app_dir, &["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));

    // Edit ONLY `shared_a` in external sibling crate `../shared_rust/src/lib.rs`.
    project.write(
        "shared_rust/src/lib.rs",
        r#"
#[inline(never)]
pub fn shared_a(x: i64) -> i64 {
    x.wrapping_add(100)
}

#[inline(never)]
pub fn shared_b(x: i64) -> i64 {
    x.wrapping_mul(2)
}
"#,
    );

    // Tier 2: narrows across sibling path crate to ONLY "calls a"!
    let tier2 = run_ci_cli(&app_dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(tier2.status.success(), "{}", text(&tier2));
    let tier2_out = String::from_utf8_lossy(&tier2.stdout);
    assert!(tier2_out.contains("root::calls a"), "{tier2_out}");
    assert!(
        !tier2_out.contains("root::calls b"),
        "Tier 2 should prune untouched sibling fn `shared_b`: {tier2_out}"
    );
    assert!(!tier2_out.contains("root::pure baml"), "{tier2_out}");

    // Clear symbol-hashes -> Tier 1 detects sibling path crate edit, prunes "pure baml".
    clear_symbol_hashes(&app_dir);
    let tier1 = run_ci_cli(&app_dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(tier1.status.success(), "{}", text(&tier1));
    let tier1_out = String::from_utf8_lossy(&tier1.stdout);
    assert!(tier1_out.contains("root::calls a"), "{tier1_out}");
    assert!(tier1_out.contains("root::calls b"), "{tier1_out}");
    assert!(!tier1_out.contains("root::pure baml"), "{tier1_out}");
}

#[test]
fn incremental_rust_scoped_cargo_lock_ignores_unrelated_crate_bump() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(".gitignore", ".baml/\n");
    project.write("baml.workspace.toml", "[rust]\nprofile = \"dev\"\n");
    project.write(
        "packages/lock_scope/baml.toml",
        "[package]\nname = \"lock_scope\"\n",
    );
    project.write(
        "packages/lock_scope/baml_src/main.baml",
        r#"
//baml:effects none
rust function fmt_num(n: int) -> string

test "calls rust" { assert.equal(fmt_num(7), "7") }
test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    project.write(
        "packages/lock_scope/baml_src/lib.rs",
        r#"
use baml_lock_scope::{BamlStr, impls};

baml_lock_scope::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn fmt_num(n: i64) -> BamlStr {
        let mut buf = itoa::Buffer::new();
        buf.format(n).into()
    }
}
"#,
    );
    project.write(
        "packages/other_crate/baml.toml",
        "[package]\nname = \"other_crate\"\n",
    );
    project.write(
        "packages/other_crate/baml_src/main.baml",
        r#"
//baml:effects none
rust function ping() -> int
"#,
    );
    project.write(
        "packages/other_crate/baml_src/lib.rs",
        r#"
use baml_other_crate::impls;

baml_other_crate::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn ping() -> i64 { 1 }
}
"#,
    );

    let lock_scope_dir = dir.join("packages/lock_scope");
    let other_dir = dir.join("packages/other_crate");
    let _ = run_ci_cli(&dir, &["check"]);
    let root_cargo_toml = dir.join("Cargo.toml");
    let root_toml = fs::read_to_string(&root_cargo_toml).unwrap();
    fs::write(
        &root_cargo_toml,
        root_toml.replace(
            "[workspace.dependencies]\n",
            "[workspace.dependencies]\nitoa = \"1\"\n",
        ),
    )
    .unwrap();
    let app_cargo_toml = lock_scope_dir.join("Cargo.toml");
    let cargo_toml = fs::read_to_string(&app_cargo_toml).unwrap();
    fs::write(
        &app_cargo_toml,
        cargo_toml.replace(
            "[dependencies]\n",
            "[dependencies]\nitoa = { workspace = true }\n",
        ),
    )
    .unwrap();
    let check = run_ci_cli(&dir, &["check", "--rust", "--offline"]);
    assert!(check.status.success(), "{}", text(&check));

    let lock_path = dir.join("Cargo.lock");
    let orig_lock = fs::read_to_string(&lock_path).unwrap();
    let other_cargo_toml_path = other_dir.join("Cargo.toml");
    let orig_other_cargo_toml = fs::read_to_string(&other_cargo_toml_path).unwrap();

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    // Warm the native build on clean HEAD so content-addressed Tier 1
    // provenance is recorded for `lock_scope`, then clear Tier 2 symbol-hashes
    // so step 2 specifically tests Tier 1 scoped Cargo.lock detection.
    let warm = run_ci_cli(&lock_scope_dir, &["test", "--native", "--offline", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));
    clear_symbol_hashes(&dir);

    // 1. Bump ONLY unrelated workspace member `other_crate` in `Cargo.lock`
    //    (keeping `Cargo.lock` valid under `cargo metadata --locked --offline`)
    //    -> 0 tests selected for `lock_scope`!
    assert!(
        orig_other_cargo_toml.contains("version = \"0.0.0\""),
        "unexpected other_crate Cargo.toml: {orig_other_cargo_toml}"
    );
    fs::write(
        &other_cargo_toml_path,
        orig_other_cargo_toml.replacen("version = \"0.0.0\"", "version = \"0.1.0\"", 1),
    )
    .unwrap();
    let recheck = run_ci_cli(&dir, &["check", "--rust", "--offline"]);
    assert!(recheck.status.success(), "{}", text(&recheck));
    assert_ne!(
        fs::read_to_string(&lock_path).unwrap(),
        orig_lock,
        "bumping other_crate version must update Cargo.lock"
    );

    let out_unrelated = run_ci_cli(
        &lock_scope_dir,
        &["test", "--native", "--offline", "--list", "--since", "HEAD"],
    );
    assert!(out_unrelated.status.success(), "{}", text(&out_unrelated));
    let unrelated_stdout = String::from_utf8_lossy(&out_unrelated.stdout);
    assert!(
        !unrelated_stdout.contains("root::calls rust")
            && !unrelated_stdout.contains("root::pure baml"),
        "unrelated Cargo.lock bump must select 0 tests: {unrelated_stdout}"
    );

    // Restore clean `other_crate` manifest & lockfile before step 2.
    fs::write(&other_cargo_toml_path, &orig_other_cargo_toml).unwrap();
    fs::write(&lock_path, &orig_lock).unwrap();

    // 2. Commit a base where `itoa` (in `lock_scope`'s Cargo closure) had a
    //    different checksum, then restore the real valid `Cargo.lock` in the
    //    working tree so `cargo metadata --locked --offline` succeeds cleanly
    //    while `--since HEAD` sees `itoa` changed -> selects "calls rust" and
    //    still prunes "pure baml"!
    let mut lock_table: toml::Table = orig_lock.parse().unwrap();
    let pkgs = lock_table["package"].as_array_mut().unwrap();
    let mut touched_itoa = false;
    for pkg in pkgs {
        if pkg.get("name").and_then(toml::Value::as_str) == Some("itoa") {
            pkg.as_table_mut().unwrap().insert(
                "checksum".into(),
                toml::Value::String(
                    "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc".into(),
                ),
            );
            touched_itoa = true;
        }
    }
    assert!(touched_itoa, "itoa must be present in Cargo.lock");
    fs::write(&lock_path, toml::to_string(&lock_table).unwrap()).unwrap();
    common::git(&dir, &["add", "Cargo.lock"]);
    common::git(&dir, &["commit", "--quiet", "-m", "old itoa checksum"]);
    // Restore the real valid `Cargo.lock` in the working tree.
    fs::write(&lock_path, &orig_lock).unwrap();

    let out_itoa = run_ci_cli(
        &lock_scope_dir,
        &["test", "--native", "--offline", "--list", "--since", "HEAD"],
    );
    assert!(out_itoa.status.success(), "{}", text(&out_itoa));
    let itoa_stdout = String::from_utf8_lossy(&out_itoa.stdout);
    assert!(
        itoa_stdout.contains("root::calls rust"),
        "in-closure Cargo.lock change must select Rust caller: {itoa_stdout}"
    );
    assert!(
        !itoa_stdout.contains("root::pure baml"),
        "in-closure Cargo.lock change should still prune pure BAML test: {itoa_stdout}"
    );
}

#[test]
fn incremental_rust_dep_info_include_str_outside_crate_dir() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(".gitignore", ".baml/\n");
    project.write("data.txt", "hello-v1");
    project.write(
        "app/baml.toml",
        "[package]\nname = \"incl_app\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(
        "app/baml_src/main.baml",
        r#"
//baml:effects none
rust function greeting() -> string

test "calls rust" { assert.equal(greeting(), "hello-v1") }
test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    project.write(
        "app/baml_src/lib.rs",
        r#"
use baml_incl_app::{BamlStr, impls};

baml_incl_app::link!(pub struct Package);

const DATA: &str = include_str!("../../data.txt");

impl impls::root::Namespace for Package {
    fn greeting() -> BamlStr {
        DATA.into()
    }
}
"#,
    );

    let app_dir = dir.join("app");
    let check = run_ci_cli(&app_dir, &["check", "--rust"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    // Warm build writes `.d` dep-info files into `.baml/rust/target/`.
    let warm = run_ci_cli(&app_dir, &["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));
    // Clear Tier 2 snapshots so we specifically test Tier 1 `.d` dep-info detection!
    clear_symbol_hashes(&app_dir);

    // Edit `data.txt` outside the crate directory without touching any `.rs` or `.baml`.
    project.write("data.txt", "hello-v2");

    let out = run_ci_cli(&app_dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("root::calls rust"),
        "editing external include_str! input tracked in .d must dirty Rust package: {stdout}"
    );
    assert!(
        !stdout.contains("root::pure baml"),
        "pure BAML test should stay pruned: {stdout}"
    );

    // Also verify missing `.baml/rust/target` (no `.d` dep-info at all) does NOT
    // treat external `data.txt` as unchanged: annotated Rust caller must still run!
    fs::remove_dir_all(app_dir.join(".baml/rust/target")).unwrap();
    let out_no_target = run_ci_cli(&app_dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(out_no_target.status.success(), "{}", text(&out_no_target));
    let stdout_no_target = String::from_utf8_lossy(&out_no_target.stdout);
    assert!(
        stdout_no_target.contains("root::calls rust"),
        "absent .baml/rust/target must conservatively select Rust caller: {stdout_no_target}"
    );
    assert!(
        !stdout_no_target.contains("root::pure baml"),
        "pure BAML test should stay pruned even without target dir: {stdout_no_target}"
    );
}

#[test]
fn incremental_rust_adding_new_rust_function_prunes_existing_tier2() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(
        "baml.toml",
        "[package]\nname = \"add_fn\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(".gitignore", ".baml/\n");
    project.write(
        "baml_src/main.baml",
        r#"
//baml:effects none
rust function alpha(x: int) -> int

//baml:effects none
rust function beta(x: int) -> int

test "calls alpha" { assert.equal(alpha(2), 5) }
test "calls beta" { assert.equal(beta(2), 14) }
test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    project.write(
        "baml_src/lib.rs",
        r#"
use baml_add_fn::impls;

baml_add_fn::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn alpha(x: i64) -> i64 {
        x.wrapping_mul(2).wrapping_add(1)
    }

    fn beta(x: i64) -> i64 {
        x.wrapping_mul(7)
    }
}
"#,
    );

    let check = run_ci_cli(&dir, &["check", "--rust"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    let warm = run_ci_cli(&dir, &["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));

    // Add a brand-new `rust function gamma`, rotating `rust_interface_digest`
    // and every connector's mangled symbol name.
    project.write(
        "baml_src/main.baml",
        r#"
//baml:effects none
rust function alpha(x: int) -> int

//baml:effects none
rust function beta(x: int) -> int

//baml:effects none
rust function gamma(x: int) -> int

test "calls alpha" { assert.equal(alpha(2), 5) }
test "calls beta" { assert.equal(beta(2), 14) }
test "calls gamma" { assert.equal(gamma(2), 20) }
test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    project.write(
        "baml_src/lib.rs",
        r#"
use baml_add_fn::impls;

baml_add_fn::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn alpha(x: i64) -> i64 {
        x.wrapping_mul(2).wrapping_add(1)
    }

    fn beta(x: i64) -> i64 {
        x.wrapping_mul(7)
    }

    fn gamma(x: i64) -> i64 {
        x.wrapping_mul(10)
    }
}
"#,
    );

    let out = run_ci_cli(&dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("root::calls gamma"), "{stdout}");
    assert!(
        !stdout.contains("root::calls alpha"),
        "adding new rust function should keep untouched `alpha` pruned under Tier 2: {stdout}"
    );
    assert!(
        !stdout.contains("root::calls beta"),
        "adding new rust function should keep untouched `beta` pruned under Tier 2: {stdout}"
    );
    assert!(!stdout.contains("root::pure baml"), "{stdout}");
}

#[test]
fn incremental_rust_comment_only_edit_invalidates_fs_read_test() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(
        "baml.toml",
        "[package]\nname = \"fs_rust\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(".gitignore", ".baml/\n");
    project.write(
        "baml_src/main.baml",
        r#"
//baml:effects none
rust function alpha(x: int) -> int

test "calls alpha" { assert.equal(alpha(2), 5) }

test "reads lib rs" {
    let f = baml.fs.open("baml_src/lib.rs", "r");
    let text = f.text();
    assert.is_true(text.length() > 0)
}

test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    let lib_rs = r#"
use baml_fs_rust::impls;

baml_fs_rust::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn alpha(x: i64) -> i64 {
        x.wrapping_mul(2).wrapping_add(1)
    }
}
"#;
    project.write("baml_src/lib.rs", lib_rs);

    let check = run_ci_cli(&dir, &["check", "--rust"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    // Warm Tier 2 baseline snapshot on clean HEAD.
    let warm = run_ci_cli(&dir, &["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));

    // Comment-only edit to `baml_src/lib.rs`: Tier 2 returns Clean for `alpha`,
    // but the `baml.fs.open` test reads `baml_src/lib.rs` directly and MUST run!
    project.write(
        "baml_src/lib.rs",
        &format!("// doc comment changed\n{lib_rs}"),
    );

    let out = run_ci_cli(&dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("root::reads lib rs"),
        "comment-only Rust edit must invalidate FsRead test even when Tier 2 is Clean: {stdout}"
    );
    assert!(
        !stdout.contains("root::calls alpha"),
        "comment-only Rust edit should keep untouched annotated Rust caller pruned: {stdout}"
    );
    assert!(
        !stdout.contains("root::pure baml"),
        "comment-only Rust edit should keep pure BAML test pruned: {stdout}"
    );
}

#[test]
fn incremental_rust_build_script_rerun_if_changed_outside_crate_dir() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(".gitignore", ".baml/\n");
    project.write("ext_config.txt", "cfg-v1");
    project.write(
        "app/baml.toml",
        "[package]\nname = \"build_rs_app\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(
        "app/baml_src/main.baml",
        r#"
//baml:effects none
rust function ext_value() -> string

test "calls rust" { assert.equal(ext_value(), "cfg-v1") }
test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    project.write(
        "app/build.rs",
        r#"
fn main() {
    println!("cargo:rerun-if-changed=../ext_config.txt");
    let val = std::fs::read_to_string("../ext_config.txt").expect("ext_config.txt");
    println!("cargo:rustc-env=BAML_EXT_VAL={}", val.trim());
}
"#,
    );
    project.write(
        "app/baml_src/lib.rs",
        r#"
use baml_build_rs_app::{BamlStr, impls};

baml_build_rs_app::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn ext_value() -> BamlStr {
        env!("BAML_EXT_VAL").into()
    }
}
"#,
    );

    let app_dir = dir.join("app");
    let check = run_ci_cli(&app_dir, &["check", "--rust"]);
    assert!(check.status.success(), "{}", text(&check));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    let warm = run_ci_cli(&app_dir, &["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));
    clear_symbol_hashes(&app_dir);

    // Clean HEAD should select 0 tests.
    let clean = run_ci_cli(
        &app_dir,
        &["test", "--native", "--list", "--since", "HEAD", "--why"],
    );
    assert!(clean.status.success(), "{}", text(&clean));
    let clean_out = String::from_utf8_lossy(&clean.stdout);
    let git_st = String::from_utf8_lossy(
        &Command::new("git")
            .current_dir(&dir)
            .args(["status", "--short"])
            .output()
            .unwrap()
            .stdout,
    )
    .into_owned();
    assert!(
        !clean_out.contains("root::calls rust"),
        "clean HEAD should prune rust test:\nstdout={clean_out}\nstderr={}\ngit_status={git_st}",
        String::from_utf8_lossy(&clean.stderr)
    );

    // Edit `../ext_config.txt` read only by `build.rs` (tracked via `cargo:rerun-if-changed`).
    project.write("ext_config.txt", "cfg-v2");

    let out = run_ci_cli(&app_dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("root::calls rust"),
        "editing build.rs rerun-if-changed external file must dirty Rust package: {stdout}"
    );
    assert!(
        !stdout.contains("root::pure baml"),
        "pure BAML test should stay pruned: {stdout}"
    );
}

#[test]
fn incremental_rust_sibling_comment_only_edit_invalidates_fs_read_test() {
    if cfg!(windows) {
        return;
    }
    let project = Project::empty();
    let dir = project.path("");
    project.write(".gitignore", ".baml/\n");
    project.write(
        "sibling/Cargo.toml",
        "[package]\nname = \"sib_fs\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    let sib_src = "pub fn compute(x: i64) -> i64 { x.wrapping_mul(3) }\n";
    project.write("sibling/src/lib.rs", sib_src);
    project.write(
        "app/baml.toml",
        "[package]\nname = \"app_sib_fs\"\n\n[rust]\nprofile = \"dev\"\n",
    );
    project.write(
        "app/baml_src/main.baml",
        r#"
//baml:effects none
rust function calc(x: int) -> int

test "calls calc" { assert.equal(calc(4), 12) }

test "reads sibling rs" {
    let f = baml.fs.open("../sibling/src/lib.rs", "r");
    let text = f.text();
    assert.is_true(text.length() > 0)
}

test "pure baml" { assert.equal(1 + 1, 2) }
"#,
    );
    project.write(
        "app/baml_src/lib.rs",
        r#"
use baml_app_sib_fs::impls;

baml_app_sib_fs::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn calc(x: i64) -> i64 {
        sib_fs::compute(x)
    }
}
"#,
    );

    let app_dir = dir.join("app");
    // Scaffold `app/Cargo.toml` first, then add sibling path dep `sib_fs`.
    let _ = run_ci_cli(&app_dir, &["check"]);
    let cargo_toml_path = app_dir.join("Cargo.toml");
    let cargo_toml = fs::read_to_string(&cargo_toml_path).unwrap();
    fs::write(
        &cargo_toml_path,
        cargo_toml.replace(
            "[dependencies]\n",
            "[dependencies]\nsib_fs = { path = \"../sibling\" }\n",
        ),
    )
    .unwrap();

    let check2 = run_ci_cli(&app_dir, &["check", "--rust"]);
    assert!(check2.status.success(), "{}", text(&check2));

    common::git(&dir, &["init", "--quiet", "--initial-branch=main"]);
    common::git(&dir, &["add", "."]);
    common::git(&dir, &["commit", "--quiet", "-m", "base"]);

    // Warm Tier 2 snapshot on clean HEAD.
    let warm = run_ci_cli(&app_dir, &["test", "--native", "--all"]);
    assert!(warm.status.success(), "{}", text(&warm));

    // Comment-only edit in the sibling path crate: Tier 2 narrows compiled Rust
    // impact to Clean, but Tier 1 saw the sibling edit, so the FsRead test MUST run!
    project.write(
        "sibling/src/lib.rs",
        &format!("// sibling comment edit\n{sib_src}"),
    );

    let out = run_ci_cli(&app_dir, &["test", "--native", "--list", "--since", "HEAD"]);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("root::reads sibling rs"),
        "comment-only sibling crate edit must keep Tier 1 raw-file signal for FsRead tests: {stdout}"
    );
    assert!(
        !stdout.contains("root::calls calc"),
        "comment-only sibling edit should keep untouched annotated Rust caller pruned via Tier 2: {stdout}"
    );
    assert!(
        !stdout.contains("root::pure baml"),
        "pure BAML test should stay pruned: {stdout}"
    );
}

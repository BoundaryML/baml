//! BAML packages with functions written in Rust.
//!
//! What they do is tested in BAML, in `rust_packages/` and `examples/rust_ext`.
//! This file runs those tests, and checks what baml says when a project is wrong.

mod common;
#[path = "common/native.rs"]
#[expect(dead_code, reason = "pack_native_e2e needs more of it")]
mod native;

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Output,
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
        let args = [&command, options].concat();
        let output = run(&copy, &args);
        assert!(output.status.success(), "{args:?}\n{}", text(&output));
    }
}

fn copy_sources(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if [".baml", "target"].map(OsStr::new).contains(&&*name) {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            copy_sources(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn run(project: &Path, args: &[&str]) -> Output {
    baml_cli_cmd(&ensure_native_built().baml_cli, args)
        .current_dir(project)
        .output()
        .expect("run baml")
}

fn text(output: &Output) -> String {
    let (stdout, stderr) = (&output.stdout, &output.stderr);
    String::from_utf8_lossy(stdout).into_owned() + &String::from_utf8_lossy(stderr)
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
fn only_one_package_after_a_fresh_clone() {
    let project = Project::workspace();
    project.works("", &["check"]);
    fs::remove_dir_all(project.path(".baml")).unwrap();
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
fn another_cargo_project_stays_as_it_is() {
    let project = Project::empty();
    project.add_package("auth/", "auth");
    project.write("auth/baml_src/lib.rs", &name_function("auth"));
    project.write(
        "app/baml.toml",
        "[package]\nname = \"app\"\n\n[dependencies]\nauth = { path = \"../auth\" }\n",
    );
    project.write(
        "app/baml_src/main.baml",
        "function main() -> string { auth.hash(\"app\") }\n",
    );
    let manifest = "[package]\nname = \"server\"\n\n[dependencies]\nno-such-library = \"1\"\n";
    project.write("app/Cargo.toml", manifest);

    let printed = project.works("app", &["run", "main", "--native"]);
    assert!(printed.contains("auth app"), "{printed}");
    assert_eq!(
        fs::read_to_string(project.path("app/Cargo.toml")).unwrap(),
        manifest
    );
    assert!(!project.path("app/Cargo.lock").exists());
    assert!(project.path("app/.baml/.gitignore").is_file());
}

#[test]
fn a_renamed_package() {
    let project = Project::new();
    project.write("baml_src/lib.rs", &name_function("auth"));
    project.works("", &["check", "--rust"]);

    project.replace("baml.toml", "auth", "login");
    let line = "baml_login = { path = \".baml/rust/generated/baml_login\" }";
    project.fails("", &["check", "--rust"], &["Cargo.toml", line]);

    let old_line = line.replace("login", "auth");
    project.replace("Cargo.toml", &old_line, line);
    project.replace("baml_src/lib.rs", "baml_auth", "baml_login");
    project.works("", &["check", "--rust"]);
    assert!(!project.path(".baml/rust/generated/baml_auth").exists());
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
            "  itoa = { workspace = true }",
        ],
    );

    project.replace(
        manifest,
        &with_itoa,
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

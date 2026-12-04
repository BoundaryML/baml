//! The Rust generator's native back end against real libraries: `baml
//! generate` an SDK from one version of a program, `baml pack --native
//! --shared` a library from the same or a changed version, build a small
//! host on the SDK, run it, and compare what every call returned.
//!
//! Each test holds the programs of a review finding: thrown values that
//! reach a changed class or enum (they must be refused, never decoded
//! wrongly), and thrown tuples.
#![cfg(all(unix, not(target_env = "musl")))]
#![allow(clippy::missing_panics_doc)]

mod common;

use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, OpenOptions},
    hash::{Hash, Hasher},
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant, SystemTime},
};

const BAML_TOML: &str = r#"[package]
name = "native_run"

[generator.rust]
output_type = "rust"
naming_convention = "preserve-case"
backend = "native"
output_dir = "sdk"
"#;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn scratch(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_sdk_run")
        .join(format!("{name}-{}", std::process::id()))
}

fn baml(args: &[&str]) -> std::process::Output {
    Command::new(common::baml_cli())
        .args(args)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env_remove("BAML_BOUNDARY_LIB")
        .env_remove("BAML_IO_LIB")
        .output()
        .expect("run baml-cli")
}

fn assert_ran(out: &std::process::Output, what: &str) {
    assert!(
        out.status.success(),
        "{what} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write_project(dir: &Path, source: &str) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir.join("baml_src")).unwrap();
    fs::write(dir.join("baml.toml"), BAML_TOML).unwrap();
    fs::write(dir.join("baml_src/main.baml"), source).unwrap();
}

/// A lock file shared by every test binary that builds the static
/// libraries `pack --shared` links.
struct BuildLock(PathBuf);

impl BuildLock {
    fn acquire(path: PathBuf) -> Self {
        let deadline = Instant::now() + Duration::from_mins(15);
        loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Self(path),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    if fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .is_ok_and(|t| {
                            SystemTime::now()
                                .duration_since(t)
                                .is_ok_and(|age| age > Duration::from_mins(20))
                        })
                    {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for the build lock"
                    );
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(err) => panic!("lock {}: {err}", path.display()),
            }
        }
    }
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Builds `libbex2_boundary.a` and `libbex2_io.a` next to `baml-cli`, where
/// `pack --shared` looks for them (as `pack_shared_e2e` does).
fn ensure_static_libraries() {
    static BUILT: OnceLock<()> = OnceLock::new();
    BUILT.get_or_init(|| {
        let bin_dir = common::baml_cli().parent().unwrap().to_path_buf();
        let prebuilt = std::env::var("BAML_BOUNDARY_LIB_PREBUILT").is_ok_and(|v| v == "1");
        if prebuilt
            && bin_dir.join("libbex2_boundary.a").is_file()
            && bin_dir.join("libbex2_io.a").is_file()
        {
            return;
        }
        let tmpdir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let target_root = tmpdir.parent().unwrap().canonicalize().unwrap();
        let rel: Vec<String> = bin_dir
            .canonicalize()
            .unwrap()
            .strip_prefix(&target_root)
            .map(|rel| {
                rel.components()
                    .filter_map(|c| match c {
                        Component::Normal(s) => s.to_str().map(str::to_string),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let (triple, profile) = match rel.as_slice() {
            [profile] => (None, profile.clone()),
            [triple, profile] => (Some(triple.clone()), profile.clone()),
            _ => (None, "debug".to_string()),
        };
        let mut hasher = DefaultHasher::new();
        bin_dir.hash(&mut hasher);
        let _lock = BuildLock::acquire(
            tmpdir.join(format!("baml-runtime-lib-{:016x}.lock", hasher.finish())),
        );
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        for (pkg, features) in [("bex2_boundary", "library,checks"), ("bex2_io", "checks")] {
            let mut cmd = Command::new(&cargo);
            cmd.args(["build", "-p", pkg, "--features", features]);
            if let Some(t) = &triple {
                cmd.args(["--target", t]);
            }
            match profile.as_str() {
                "debug" => {}
                "release" => {
                    cmd.arg("--release");
                }
                other => {
                    cmd.args(["--profile", other]);
                }
            }
            assert!(
                cmd.status().unwrap().success(),
                "cargo build -p {pkg} failed"
            );
        }
    });
}

/// Generates the native SDK of `source` in `dir/sdk/baml_sdk`, pointed at
/// the checkout's runtime crate; returns the generate log.
fn generate(dir: &Path, source: &str) -> String {
    write_project(dir, source);
    let out = baml(&["generate", "--project-dir", dir.to_str().unwrap()]);
    assert_ran(&out, "baml generate");
    let manifest = dir.join("sdk/baml_sdk/Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    let runtime = workspace_root().join("sdks/rust/bridge_native");
    let patched: Vec<String> = text
        .lines()
        .map(|line| {
            if line.starts_with("baml_bridge = { package = \"baml_native\"") {
                format!(
                    "baml_bridge = {{ package = \"baml_native\", path = \"{}\" }}",
                    runtime.display()
                )
            } else {
                line.to_string()
            }
        })
        .collect();
    fs::write(&manifest, patched.join("\n")).unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Packs `source` into a shared library in `dir`; returns its path.
fn pack(dir: &Path, source: &str) -> PathBuf {
    ensure_static_libraries();
    write_project(dir, source);
    let ext = if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };
    let out_path = dir.join(format!("libnative_run.{ext}"));
    let out = baml(&[
        "pack",
        "--native",
        "--shared",
        "--project-dir",
        dir.to_str().unwrap(),
        "-o",
        out_path.to_str().unwrap(),
    ]);
    assert_ran(&out, "baml pack --native --shared");
    out_path
}

/// Builds a host crate named `name` with `main_rs` on the SDK in `sdk_dir`;
/// returns the binary.
fn build_host(name: &str, sdk_dir: &Path, main_rs: &str) -> PathBuf {
    let krate = scratch(name);
    let _ = fs::remove_dir_all(&krate);
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n\
             [workspace]\n\n[dependencies]\nbaml_sdk = {{ path = \"{}\" }}\n\
             futures = {{ version = \"0.3\", features = [\"executor\"] }}\n",
            sdk_dir.join("sdk/baml_sdk").display()
        ),
    )
    .unwrap();
    fs::write(krate.join("src/main.rs"), main_rs).unwrap();
    fs::copy(
        workspace_root().join("Cargo.lock"),
        krate.join("Cargo.lock"),
    )
    .unwrap();
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("native_sdk_run/target");
    let build = |offline: bool| {
        let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string()));
        cmd.args(["build", "--message-format", "short"])
            .current_dir(&krate)
            .env("CARGO_TARGET_DIR", &target)
            .env_remove("RUSTC_WORKSPACE_WRAPPER");
        if offline {
            cmd.arg("--offline");
        }
        cmd.output().unwrap()
    };
    let mut out = build(true);
    if !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("offline") {
        out = build(false);
    }
    assert_ran(&out, "cargo build of the host");
    target.join("debug").join(name)
}

/// Runs `host` on `library`; returns its output, one `label: value` line
/// per call. The host gets 120 s.
fn run_host(host: &Path, library: &Path) -> String {
    let mut child = Command::new(host)
        .arg(library)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let out = child.wait_with_output().unwrap();
            panic!("the host hung:\n{}", String::from_utf8_lossy(&out.stdout));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().unwrap();
    assert_ran(&out, "the host");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The line of `output` for `label`.
fn line<'a>(output: &'a str, label: &str) -> &'a str {
    let prefix = format!("{label}: ");
    output
        .lines()
        .find_map(|l| l.strip_prefix(prefix.as_str()))
        .unwrap_or_else(|| panic!("no `{label}` in:\n{output}"))
}

/// The reviewer's NC1 program (`t1`), and a thrown tuple.
const THROWN: &str = r#"
class Inner { a int  b int }
class TE { i Inner }
enum Col { X  Y }
class TE2 { c Col }
class TE3 { l Inner[] }
class TE4 { m map<string, Inner> }
class TE5 { o Inner? }
class Wrap { w TE }
class Unrel { z int }

function th_tr(k: int) -> int throws TE { throw TE { i: Inner { a: k, b: k + 100 } } }
function th_tr_enum(k: int) -> int throws TE2 { if (k == 0) { throw TE2 { c: Col.X } } throw TE2 { c: Col.Y } }
function th_tr_list(k: int) -> int throws TE3 { throw TE3 { l: [Inner { a: k, b: k + 100 }] } }
function th_tr_map(k: int) -> int throws TE4 { throw TE4 { m: { "q": Inner { a: k, b: k + 100 } } } }
function th_tr_opt(k: int) -> int throws TE5 { throw TE5 { o: Inner { a: k, b: k + 100 } } }
function th_tr2(k: int) -> int throws Wrap { throw Wrap { w: TE { i: Inner { a: k, b: k + 100 } } } }
function th_list(k: int) -> int throws Inner[] { throw [Inner { a: k, b: k + 100 }] }
function th_union(k: int) -> int throws TE | string { throw TE { i: Inner { a: k, b: k + 100 } } }
function th_col(k: int) -> int throws Col { if (k == 0) { throw Col.X } throw Col.Y }
function th_unrel(k: int) -> int throws Unrel { throw Unrel { z: k } }
function th_tuple(k: int) -> int throws (int, string) { throw (k, "t") }
function th_tuples(k: int) -> int throws (Unrel, int[])[] { throw [(Unrel { z: k }, [k, k])] }
function plain(k: int) -> int { k + 1 }
"#;

const THROWN_HOST: &str = r#"
use baml_sdk::*;
fn show<T: std::fmt::Debug, E: std::fmt::Debug>(label: &str, r: Result<T, baml_bridge::Error<E>>) {
    match r {
        Ok(v) => println!("{label}: Ok({v:?})"),
        Err(baml_bridge::Error::Thrown { value, .. }) => println!("{label}: Thrown({value:?})"),
        Err(e) => println!("{label}: Err({e:?})"),
    }
}
fn main() {
    init_with_path(std::env::args().nth(1).unwrap()).unwrap();
    show("th_tr", th_tr_sync(5));
    show("th_tr async", futures::executor::block_on(th_tr(5)));
    show("th_tr_enum", th_tr_enum_sync(0));
    show("th_tr_list", th_tr_list_sync(5));
    show("th_tr_map", th_tr_map_sync(5));
    show("th_tr_opt", th_tr_opt_sync(5));
    show("th_tr2", th_tr2_sync(5));
    show("th_list", th_list_sync(5));
    show("th_union", th_union_sync(5));
    show("th_col", th_col_sync(0));
    show("th_unrel", th_unrel_sync(5));
    show("th_tuple", th_tuple_sync(5));
    show("th_tuples", th_tuples_sync(5));
    show("plain", plain_sync(5));
}
"#;

#[test]
fn thrown_values_that_reach_a_changed_type_are_refused() {
    let sdk = scratch("thrown-sdk");
    generate(&sdk, THROWN);
    let same = pack(&scratch("thrown-same"), THROWN);
    let changed_source = THROWN
        .replace(
            "class Inner { a int  b int }",
            "class Inner { b int  a int }",
        )
        .replace("enum Col { X  Y }", "enum Col { Y  X }");
    let changed = pack(&scratch("thrown-changed"), &changed_source);
    let host = build_host("thrown_host", &sdk, THROWN_HOST);

    // Same program: every thrown value arrives as thrown.
    let out = run_host(&host, &same);
    for (label, value) in [
        ("th_tr", "Thrown(TE { i: Inner { a: 5, b: 105 } })"),
        ("th_tr async", "Thrown(TE { i: Inner { a: 5, b: 105 } })"),
        ("th_tr_enum", "Thrown(TE2 { c: X })"),
        ("th_tr_list", "Thrown(TE3 { l: [Inner { a: 5, b: 105 }] })"),
        (
            "th_tr_opt",
            "Thrown(TE5 { o: Some(Inner { a: 5, b: 105 }) })",
        ),
        (
            "th_tr2",
            "Thrown(Wrap { w: TE { i: Inner { a: 5, b: 105 } } })",
        ),
        ("th_list", "Thrown([Inner { a: 5, b: 105 }])"),
        ("th_col", "Thrown(X)"),
        ("th_unrel", "Thrown(Unrel { z: 5 })"),
        ("th_tuple", "Thrown((5, \"t\"))"),
        ("th_tuples", "Thrown([(Unrel { z: 5 }, [5, 5])])"),
        ("plain", "Ok(6)"),
    ] {
        assert_eq!(line(&out, label), value, "{label}, same library:\n{out}");
    }
    assert!(line(&out, "th_tr_map").starts_with("Thrown(TE4"), "{out}");
    assert!(
        line(&out, "th_union").contains("Inner { a: 5, b: 105 }"),
        "{out}"
    );

    // Changed `Inner` and `Col`: a thrown value that reaches either is an
    // error naming the change, never a value; the rest is unaffected.
    let out = run_host(&host, &changed);
    for label in [
        "th_tr",
        "th_tr async",
        "th_tr_enum",
        "th_tr_list",
        "th_tr_map",
        "th_tr_opt",
        "th_tr2",
        "th_list",
        "th_union",
        "th_col",
    ] {
        let value = line(&out, label);
        assert!(
            value.starts_with("Err(Decode(TypeMismatch") && value.contains("differs"),
            "{label} must be refused against the changed library, got {value}"
        );
    }
    assert_eq!(line(&out, "th_unrel"), "Thrown(Unrel { z: 5 })", "{out}");
    assert_eq!(line(&out, "th_tuple"), "Thrown((5, \"t\"))", "{out}");
    assert_eq!(line(&out, "plain"), "Ok(6)", "{out}");
}

/// Unions the library lists flat: a member repeated through an alias is
/// listed once, and a null anywhere is one presence byte, whose null is the
/// outermost `None` (as on the bridge back end).
const UNIONS: &str = r#"
type A1 = int | bool
type AN = int | null
function rep_alias(k: int) -> A1 | bool { if (k == 0) { return true } k }
function rep_alias_list(k: int) -> (A1 | bool)[] { [k, true] }
function null_twice(k: int) -> AN | null { if (k == 0) { return null } k }
function null_twice_list(k: int) -> (AN | null)[] { [null, k] }
"#;

const UNIONS_HOST: &str = r#"
use baml_sdk::*;
fn show<T: std::fmt::Debug, E: std::fmt::Debug>(label: &str, r: Result<T, baml_bridge::Error<E>>) {
    match r {
        Ok(v) => println!("{label}: Ok({v:?})"),
        Err(e) => println!("{label}: Err({e:?})"),
    }
}
fn main() {
    init_with_path(std::env::args().nth(1).unwrap()).unwrap();
    show("rep_alias true", rep_alias_sync(0));
    show("rep_alias 5", rep_alias_sync(5));
    show("rep_alias_list", rep_alias_list_sync(5));
    show("null_twice null", null_twice_sync(0));
    show("null_twice 5", null_twice_sync(5));
    show("null_twice_list", null_twice_list_sync(5));
}
"#;

#[test]
fn unions_with_repeated_members_and_nested_nulls_decode() {
    let dir = scratch("unions");
    let log = generate(&dir, UNIONS);
    assert!(!log.contains("skipped `"), "nothing may be skipped:\n{log}");
    let library = pack(&scratch("unions-lib"), UNIONS);
    let host = build_host("unions_host", &dir, UNIONS_HOST);
    let out = run_host(&host, &library);
    // `A1 | bool`: the library lists `int | bool`, so `true` is `A1`'s.
    assert_eq!(line(&out, "rep_alias true"), "Ok(A1(Bool(true)))", "{out}");
    assert_eq!(line(&out, "rep_alias 5"), "Ok(A1(Int(5)))", "{out}");
    assert_eq!(
        line(&out, "rep_alias_list"),
        "Ok([A1(Int(5)), A1(Bool(true))])",
        "{out}"
    );
    assert_eq!(line(&out, "null_twice null"), "Ok(None)", "{out}");
    assert_eq!(line(&out, "null_twice 5"), "Ok(Some(Some(5)))", "{out}");
    assert_eq!(
        line(&out, "null_twice_list"),
        "Ok([None, Some(Some(5))])",
        "{out}"
    );
}

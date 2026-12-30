//! The Rust generator's native back end against real libraries: `baml
//! generate` an SDK from one version of a program, `baml pack --native
//! --shared` a library from the same or a changed version, build a small
//! host on the SDK, run it, and compare what every call returned.
//!
//! Each test holds the programs of a review finding: thrown values that
//! reach a changed class or enum (they must be refused, never decoded
//! wrongly), thrown tuples, unions nested and repeated through aliases and
//! optionals (format 3 lists them flat), `unknown` inside such values, and
//! a library shut down and started again with async calls in flight.
#![cfg(all(unix, not(target_env = "musl")))]
#![allow(clippy::missing_panics_doc)]

mod common;

use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, File, OpenOptions, TryLockError},
    hash::{Hash, Hasher},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::{Duration, Instant},
};

const BAML_TOML: &str = r#"[package]
name = "native_run"

[bridge.rust]
language = "rust"
naming_convention = "preserve-case"
client_mode = "async"
backend = "native"
destination = "sdk"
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
    baml_with(args, &[])
}

/// [`baml`] with extra environment variables.
fn baml_with(args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
    Command::new(common::baml_cli())
        .args(args)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env_remove("BAML_BOUNDARY_LIB")
        .env_remove("BAML_IO_LIB")
        .envs(env.iter().copied())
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

/// Acquires a lock file shared by every test binary that builds the static
/// libraries `pack --shared` links, using the same advisory-lock protocol as
/// `common/native.rs` (never unlinking the lock file on drop).
fn acquire_build_lock(path: &Path) -> File {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create lock directory");
    }
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .unwrap_or_else(|err| panic!("open build lock {}: {err}", path.display()));
    let deadline = Instant::now() + Duration::from_mins(15);
    loop {
        match file.try_lock() {
            Ok(()) => return file,
            Err(TryLockError::WouldBlock) => {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for the build lock at {}",
                    path.display()
                );
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(err)) => {
                panic!("lock {}: {err}", path.display());
            }
        }
    }
}

/// The archives `pack --shared` links: `libbex2_boundary.a` (built with
/// its `library` feature, in its own cargo invocation so it does not get
/// `bex2_runtime`'s `entry`, then copied aside: a later build without the
/// feature overwrites it) and the `libstd_*.a` archives of the standard
/// library. `BAML_BOUNDARY_LIB` and `BAML_NATIVE_STD_LIB_DIR` name prebuilt
/// ones (as `bex2_boundary/tests/run-skeleton.sh` sets them).
struct StaticLibraries {
    boundary: PathBuf,
    std_dir: PathBuf,
}

const STD_CRATES: &[&str] = &[
    "std_core",
    "std_env",
    "std_io",
    "std_sys",
    "std_process",
    "std_fs",
    "std_net",
    "std_http",
    "std_ws",
    "std_json",
    "std_time",
    "std_random",
    "std_regex",
    "std_crypto",
    "std_csv",
    "std_toml",
    "std_yaml",
    "std_glob",
    "std_archive",
    "std_sap",
];

fn ensure_static_libraries() -> &'static StaticLibraries {
    static BUILT: OnceLock<StaticLibraries> = OnceLock::new();
    BUILT.get_or_init(|| {
        if let (Ok(boundary), Ok(std_dir)) = (
            std::env::var("BAML_BOUNDARY_LIB"),
            std::env::var("BAML_NATIVE_STD_LIB_DIR"),
        ) {
            return StaticLibraries {
                boundary: PathBuf::from(boundary),
                std_dir: PathBuf::from(std_dir),
            };
        }
        let bin_dir = common::baml_cli().parent().unwrap().to_path_buf();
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
        let _lock = acquire_build_lock(
            &tmpdir.join(format!("baml-runtime-lib-{:016x}.lock", hasher.finish())),
        );
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let build = |args: &[&str]| {
            let mut cmd = Command::new(&cargo);
            cmd.arg("build").args(args);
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
                "cargo build {args:?} failed"
            );
        };
        let prebuilt = std::env::var("BAML_RUNTIME_LIB_PREBUILT").is_ok_and(|v| v == "1");
        let all_std_present = STD_CRATES
            .iter()
            .all(|c| bin_dir.join(format!("lib{c}.a")).is_file());
        if !(prebuilt && all_std_present) {
            let mut std_args = Vec::new();
            for c in STD_CRATES {
                std_args.extend(["-p", c]);
            }
            build(&std_args);
        }
        let bin_boundary = bin_dir.join("libbex2_boundary.a");
        if !(prebuilt && bin_boundary.is_file()) {
            build(&["-p", "bex2_boundary", "--features", "library"]);
        }
        let aside = bin_dir.join("native-sdk-run");
        fs::create_dir_all(&aside).unwrap();
        let boundary = aside.join("libbex2_boundary.a");
        let tmp_boundary = aside.join(format!("libbex2_boundary.{}.a.tmp", std::process::id()));
        fs::copy(&bin_boundary, &tmp_boundary).unwrap();
        fs::rename(&tmp_boundary, &boundary).unwrap();
        StaticLibraries {
            boundary,
            std_dir: bin_dir,
        }
    })
}

/// Generates the native SDK of `source` in `dir/sdk/baml_sdk`, pointed at
/// the checkout's runtime crate; returns the generate log.
fn generate(dir: &Path, source: &str) -> String {
    write_project(dir, source);
    let out = baml(&[
        "bridge",
        "build",
        "--sdk-only",
        "--project-dir",
        dir.to_str().unwrap(),
    ]);
    assert_ran(&out, "baml bridge build");
    let manifest = dir.join("sdk/baml_sdk/Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    assert!(
        !text.contains("baml_native") && !text.contains("baml_bridge"),
        "generated native SDK must not depend on an external BAML runtime crate:\n{text}"
    );
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Packs `source` into a shared library in `dir`; returns its path.
fn pack(dir: &Path, source: &str) -> PathBuf {
    pack_exporting(dir, source, None)
}

/// [`pack`], exporting the functions of other packages under `packages`
/// (`BAML_BOUNDARY_EXPORT_PACKAGES`, a comma-separated list of prefixes)
/// besides the default ones.
fn pack_exporting(dir: &Path, source: &str, packages: Option<&str>) -> PathBuf {
    let libs = ensure_static_libraries();
    write_project(dir, source);
    let ext = if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };
    let out_path = dir.join(format!("libnative_run.{ext}"));
    let exported = packages.map(|p| format!("baml.spawn.CancelToken,{p}"));
    let env: Vec<(&str, &str)> = exported
        .as_deref()
        .map(|p| ("BAML_BOUNDARY_EXPORT_PACKAGES", p))
        .into_iter()
        .collect();
    let out = baml_with(
        &[
            "build",
            "--shared",
            "--project-dir",
            dir.to_str().unwrap(),
            "-o",
            out_path.to_str().unwrap(),
            "--boundary-lib",
            libs.boundary.to_str().unwrap(),
            "--std-lib-dir",
            libs.std_dir.to_str().unwrap(),
        ],
        &env,
    );
    assert_ran(&out, "baml build --shared");
    out_path
}

/// Builds a host crate named `name` with `main_rs` on the SDK in `sdk_dir`;
/// returns the binary.
fn build_host(name: &str, sdk_dir: &Path, main_rs: &str) -> PathBuf {
    build_host_with(name, sdk_dir, main_rs, "")
}

/// [`build_host`] with more dependency lines.
fn build_host_with(name: &str, sdk_dir: &Path, main_rs: &str, deps: &str) -> PathBuf {
    let krate = scratch(name);
    let _ = fs::remove_dir_all(&krate);
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n\
             [workspace]\n\n[dependencies]\nbaml_sdk = {{ path = \"{}\" }}\n\
             futures = {{ version = \"0.3\", features = [\"executor\"] }}\n\
             libloading = \"0.8\"\n{deps}",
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
    let exe_dir = match std::env::var("CARGO_BUILD_TARGET") {
        Ok(triple) if !triple.is_empty() => target.join(triple).join("debug"),
        _ => target.join("debug"),
    };
    exe_dir.join(name)
}

/// Runs `host` on `library`; returns its output, one `label: value` line
/// per call. The host gets 120 s.
fn run_host(host: &Path, library: &Path) -> String {
    run_host_with(host, library, &[])
}

/// [`run_host`] with more arguments after the library path.
#[cfg_attr(
    not(any(target_arch = "aarch64", target_arch = "x86_64")),
    allow(dead_code)
)]
fn run_host_with(host: &Path, library: &Path, args: &[&str]) -> String {
    use std::io::Read as _;
    let mut child = Command::new(host)
        .arg(library)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout_pipe = child.stdout.take().unwrap();
    let mut stderr_pipe = child.stderr.take().unwrap();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            let stdout = out_reader.join().unwrap_or_default();
            let stderr = err_reader.join().unwrap_or_default();
            panic!(
                "the host hung:\n{}\n{}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = std::process::Output {
        status,
        stdout: out_reader.join().unwrap_or_default(),
        stderr: err_reader.join().unwrap_or_default(),
    };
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
class Inner { a: int  b: int }
class TE { i: Inner }
enum Col { X  Y }
class TE2 { c: Col }
class TE3 { l: Inner[] }
class TE4 { m: map<string, Inner> }
class TE5 { o: Inner? }
class Wrap { w: TE }
class Unrel { z: int }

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
function th_list_union(k: int) -> int throws (int | string)[] { throw [k, "x"] }
function th_map_union(k: int) -> int throws map<string, int | bool> { throw {"a": k, "b": true} }
function th_tuple_union(k: int) -> int throws (int | string, bool | int) { throw ("s", k) }
function th_union_order(k: int) -> int throws TE | string { throw "s" }
function th_kept(k: int) -> int throws null[] | int { throw k }
function th_kept_list(k: int) -> int throws ("a" | string)[] { throw ["a", "z"] }
type LitA = "a"
function th_lit(k: int) -> int throws LitA { throw "a" }
function th_lit_int(k: int) -> int throws 3 { throw 3 }
function th_lit_bool(k: int) -> int throws true { throw true }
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
    use futures::executor::block_on;
    init_with_path(std::env::args().nth(1).unwrap()).unwrap();
    show("th_tr", block_on(th_tr(5)));
    show("th_tr async", block_on(th_tr(5)));
    show("th_tr_enum", block_on(th_tr_enum(0)));
    show("th_tr_list", block_on(th_tr_list(5)));
    show("th_tr_map", block_on(th_tr_map(5)));
    show("th_tr_opt", block_on(th_tr_opt(5)));
    show("th_tr2", block_on(th_tr2(5)));
    show("th_list", block_on(th_list(5)));
    show("th_union", block_on(th_union(5)));
    show("th_col", block_on(th_col(0)));
    show("th_unrel", block_on(th_unrel(5)));
    show("th_tuple", block_on(th_tuple(5)));
    show("th_tuples", block_on(th_tuples(5)));
    show("plain", block_on(plain(5)));
    show("th_list_union", block_on(th_list_union(5)));
    show("th_map_union", block_on(th_map_union(5)));
    show("th_tuple_union", block_on(th_tuple_union(5)));
    show("th_union_order", block_on(th_union_order(5)));
    show("th_kept", block_on(th_kept(5)));
    show("th_kept_list", block_on(th_kept_list(5)));
    show("th_lit", block_on(th_lit(5)));
    show("th_lit_int", block_on(th_lit_int(5)));
    show("th_lit_bool", block_on(th_lit_bool(5)));
}
"#;

#[test]
fn thrown_values_that_reach_a_changed_type_are_refused() {
    let sdk = scratch("thrown-sdk");
    generate(&sdk, THROWN);
    let same = pack(&scratch("thrown-same"), THROWN);
    let changed_source = THROWN
        .replace(
            "class Inner { a: int  b: int }",
            "class Inner { b: int  a: int }",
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
        // Unions inside a thrown value name their member too (library
        // 0a27d6e98f), in the library's member order.
        ("th_list_union", "Thrown([Int(5), String(\"x\")])"),
        ("th_map_union", "Thrown({\"a\": Int(5), \"b\": Bool(true)})"),
        ("th_tuple_union", "Thrown((String(\"s\"), Int(5)))"),
        ("th_union_order", "Thrown(String(\"s\"))"),
        // A throws union whose Rust error type keeps one member.
        ("th_kept", "Thrown(5)"),
        ("th_kept_list", "Thrown([\"a\", \"z\"])"),
        ("th_lit", "Thrown(\"a\")"),
        ("th_lit_int", "Thrown(3)"),
        ("th_lit_bool", "Thrown(true)"),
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

type A9 = bool | null
class C0 { a: int }
type A12 = null | C0
class HoldOne {
  v: A9 | bool
  l: (A12 | C0)[]
  m: map<string, A9 | bool>
}
function one_mk(k: int) -> A9 | bool { if (k == 0) { return null } true }
function one_id(x: A9 | bool) -> A9 | bool { x }
function one_cls(x: A12 | C0) -> A12 | C0 { x }
function one_hold(h: HoldOne) -> HoldOne { h }
function one_th(k: int) -> int throws A9 | bool { throw true }
"#;

const UNIONS_HOST: &str = r#"
use baml_sdk::*;
fn show<T: std::fmt::Debug, E: std::fmt::Debug>(label: &str, r: Result<T, baml_bridge::Error<E>>) {
    match r {
        Ok(v) => println!("{label}: Ok({v:?})"),
        Err(baml_bridge::Error::Thrown { value, .. }) => println!("{label}: Thrown({value:?})"),
        Err(e) => println!("{label}: Err({e:?})"),
    }
}
fn main() {
    use futures::executor::block_on;
    init_with_path(std::env::args().nth(1).unwrap()).unwrap();
    show("rep_alias true", block_on(rep_alias(0)));
    show("rep_alias 5", block_on(rep_alias(5)));
    show("rep_alias_list", block_on(rep_alias_list(5)));
    show("null_twice null", block_on(null_twice(0)));
    show("null_twice 5", block_on(null_twice(5)));
    show("null_twice_list", block_on(null_twice_list(5)));
    show("one_mk null", block_on(one_mk(0)));
    show("one_mk true", block_on(one_mk(1)));
    show("one_id bool", block_on(one_id(Some(false))));
    show("one_id null", block_on(one_id(None)));
    show("one_cls class", block_on(one_cls(Some(C0 { a: 1 }))));
    show("one_cls null", block_on(one_cls(None)));
    let mut m = baml_bridge::Map::new();
    m.insert("k".to_string(), Some(false));
    let h = HoldOne {
        v: Some(true),
        l: vec![Some(C0 { a: 1 }), None],
        m,
    };
    show("one_hold", block_on(one_hold(&h)));
    show("one_th", block_on(one_th(0)));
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
    // `A1 | bool` is `int | bool`: the alias is spliced, `bool` listed once.
    assert_eq!(line(&out, "rep_alias true"), "Ok(Bool(true))", "{out}");
    assert_eq!(line(&out, "rep_alias 5"), "Ok(Int(5))", "{out}");
    assert_eq!(
        line(&out, "rep_alias_list"),
        "Ok([Int(5), Bool(true)])",
        "{out}"
    );
    assert_eq!(line(&out, "null_twice null"), "Ok(None)", "{out}");
    assert_eq!(line(&out, "null_twice 5"), "Ok(Some(Some(5)))", "{out}");
    assert_eq!(
        line(&out, "null_twice_list"),
        "Ok([None, Some(Some(5))])",
        "{out}"
    );
    // `A9 | bool` and `A12 | C0` are `bool?` and `C0?`, as the library
    // lists them: one member and `null`, so an `Option`.
    assert_eq!(line(&out, "one_mk null"), "Ok(None)", "{out}");
    assert_eq!(line(&out, "one_mk true"), "Ok(Some(true))", "{out}");
    assert_eq!(line(&out, "one_id bool"), "Ok(Some(false))", "{out}");
    assert_eq!(line(&out, "one_id null"), "Ok(None)", "{out}");
    assert_eq!(
        line(&out, "one_cls class"),
        "Ok(Some(C0 { a: 1 }))",
        "{out}"
    );
    assert_eq!(line(&out, "one_cls null"), "Ok(None)", "{out}");
    assert_eq!(
        line(&out, "one_hold"),
        r#"Ok(HoldOne { v: Some(true), l: [Some(C0 { a: 1 }), None], m: {"k": Some(false)} })"#,
        "{out}"
    );
    assert!(
        line(&out, "one_th").starts_with("Thrown(Some(true))"),
        "{out}"
    );
}

/// The reviewer's `n` program (unions holding optional unions, `unknown`
/// around them), and the unions the library lists flat with a member
/// repeated or a null deep inside.
const NESTED: &str = r#"
class A { x: int }
class B { x: int }
type OAB = (A | B)?
class N { v: OAB | int }
class H { u: unknown  v: OAB | int }
type OIS = (int | string)?
type L2 = (OIS | bool)?
type L3 = L2 | float

function mk_v(k: int) -> OAB | int {
  if (k == 0) { return A { x: 1 } }
  if (k == 1) { return B { x: 2 } }
  if (k == 2) { return 3 }
  null
}
function mk_n(k: int) -> N { N { v: mk_v(k) } }
function mk_h(k: int) -> H { H { u: N { v: mk_v(k) }, v: mk_v(k) } }
function mk_hu(k: int) -> unknown { N { v: mk_v(k) } }
function th_u(k: int) -> int throws unknown { let u: unknown = N { v: mk_v(k) }; throw u }
function th_h(k: int) -> int throws H { throw H { u: N { v: mk_v(k) }, v: mk_v(k) } }
function th_n(k: int) -> int throws N { throw N { v: mk_v(k) } }
function mk_list(k: int) -> N[] { [N { v: mk_v(k) }, N { v: mk_v(k) }] }
function mk_tuple(k: int) -> (N, OAB | int) { (N { v: mk_v(k) }, mk_v(k)) }
function id_n(x: N) -> N { x }
function mk_l3(k: int) -> L3 {
  if (k == 0) { return 1 }
  if (k == 1) { return "s" }
  if (k == 2) { return true }
  if (k == 3) { return 2.5 }
  null
}
function id_l3(x: L3) -> L3 { x }
function id_l3s(x: L3[]) -> L3[] { x }

function rep_opt(k: int) -> (int | bool)? | bool {
  if (k == 0) { return true }
  if (k == 1) { return null }
  k
}
function id_rep_opt(x: (int | bool)? | bool) -> (int | bool)? | bool { x }
function deep_null(k: int) -> ((bool | null) | int) | bool {
  if (k == 0) { return true }
  if (k == 1) { return null }
  k
}
function id_deep_null(x: ((bool | null) | int) | bool) -> ((bool | null) | int) | bool { x }
"#;

const NESTED_HOST: &str = r#"
use baml_sdk::*;
fn show<T: std::fmt::Debug, E: std::fmt::Debug>(label: &str, r: Result<T, baml_bridge::Error<E>>) {
    match r {
        Ok(v) => println!("{label}: Ok({v:?})"),
        Err(baml_bridge::Error::Thrown { value, .. }) => println!("{label}: Thrown({value:?})"),
        Err(e) => println!("{label}: Err({e:?})"),
    }
}
fn main() {
    use futures::executor::block_on;
    init_with_path(std::env::args().nth(1).unwrap()).unwrap();
    for k in 0..4 {
        show(&format!("mk_v {k}"), block_on(mk_v(k)));
        show(&format!("mk_n {k}"), block_on(mk_n(k)));
        show(&format!("mk_h {k}"), block_on(mk_h(k)));
        show(&format!("mk_h async {k}"), block_on(mk_h(k)));
        show(&format!("mk_hu {k}"), block_on(mk_hu(k)));
        show(&format!("th_u {k}"), block_on(th_u(k)));
        show(&format!("th_h {k}"), block_on(th_h(k)));
        show(&format!("th_n {k}"), block_on(th_n(k)));
        show(&format!("mk_list {k}"), block_on(mk_list(k)));
        show(&format!("mk_tuple {k}"), block_on(mk_tuple(k)));
        let n = block_on(mk_n(k)).unwrap();
        println!("id_n {k}: {}", block_on(id_n(&n)).unwrap() == n);
    }
    let mut all = Vec::new();
    for k in 0..5 {
        let v = block_on(mk_l3(k)).unwrap();
        println!("mk_l3 {k}: {v:?}");
        println!("id_l3 {k}: {}", block_on(id_l3(v.clone())).unwrap() == v);
        all.push(v);
    }
    println!("id_l3s: {}", block_on(id_l3s(all.clone())).unwrap() == all);
    for k in [0, 1, 5] {
        let v = block_on(rep_opt(k)).unwrap();
        println!("rep_opt {k}: {v:?}");
        println!("id_rep_opt {k}: {}", block_on(id_rep_opt(v.clone())).unwrap() == v);
        let v = block_on(deep_null(k)).unwrap();
        println!("deep_null {k}: {v:?}");
        println!("id_deep_null {k}: {}", block_on(id_deep_null(v.clone())).unwrap() == v);
    }
}
"#;

#[test]
fn nested_and_repeated_unions_round_trip() {
    let dir = scratch("nested");
    let log = generate(&dir, NESTED);
    assert!(!log.contains("skipped `"), "nothing may be skipped:\n{log}");
    let library = pack(&scratch("nested-lib"), NESTED);
    let host = build_host("nested_host", &dir, NESTED_HOST);
    let out = run_host(&host, &library);
    let v = [
        // `OAB | int` with `OAB = (A | B)?` is `(A | B | int)?`: an
        // `Option` of the flat union.
        (
            "Some(A(A { x: 1 }))",
            r#"Instance { class: "A", fields: [("x", Int(1))] }"#,
        ),
        (
            "Some(B(B { x: 2 }))",
            r#"Instance { class: "B", fields: [("x", Int(2))] }"#,
        ),
        ("Some(Int(3))", "Int(3)"),
        ("None", "Null"),
    ];
    for (k, (typed, dynamic)) in v.iter().enumerate() {
        let n = format!("N {{ v: {typed} }}");
        let u = format!(r#"Instance {{ class: "N", fields: [("v", {dynamic})] }}"#);
        assert_eq!(
            line(&out, &format!("mk_v {k}")),
            format!("Ok({typed})"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("mk_n {k}")),
            format!("Ok({n})"),
            "{out}"
        );
        let h = format!("H {{ u: {u}, v: {typed} }}");
        assert_eq!(
            line(&out, &format!("mk_h {k}")),
            format!("Ok({h})"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("mk_h async {k}")),
            format!("Ok({h})"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("mk_hu {k}")),
            format!("Ok({u})"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("th_u {k}")),
            format!("Thrown({u})"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("th_h {k}")),
            format!("Thrown({h})"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("th_n {k}")),
            format!("Thrown({n})"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("mk_list {k}")),
            format!("Ok([{n}, {n}])"),
            "{out}"
        );
        assert_eq!(
            line(&out, &format!("mk_tuple {k}")),
            format!("Ok(({n}, {typed}))"),
            "{out}"
        );
        assert_eq!(line(&out, &format!("id_n {k}")), "true", "{out}");
    }
    for (k, value) in [
        // `L3` is flat too: `(bool | float | int | string)?`.
        "Some(Int(1))",
        "Some(String(\"s\"))",
        "Some(Bool(true))",
        "Some(Float(2.5))",
        "None",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(line(&out, &format!("mk_l3 {k}")), *value, "{out}");
        assert_eq!(line(&out, &format!("id_l3 {k}")), "true", "{out}");
    }
    assert_eq!(line(&out, "id_l3s"), "true", "{out}");
    for (k, rep, deep) in [
        (0, "Some(Bool(true))", "Some(Bool(true))"),
        (1, "None", "None"),
        (5, "Some(Int(5))", "Some(Int(5))"),
    ] {
        assert_eq!(line(&out, &format!("rep_opt {k}")), rep, "{out}");
        assert_eq!(line(&out, &format!("id_rep_opt {k}")), "true", "{out}");
        assert_eq!(line(&out, &format!("deep_null {k}")), deep, "{out}");
        assert_eq!(line(&out, &format!("id_deep_null {k}")), "true", "{out}");
    }
}

/// The reviewer's `lhost`: the host shuts the library down and starts it
/// again through the C functions (the SDK has no shutdown), with async
/// calls in flight. Those calls must fail, not hang, and async calls must
/// work again on the new start.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
const RESTART: &str = r#"
function nap(ms: int) -> int { baml.sys.sleep(baml.time.Duration.from_milliseconds(ms)); ms }
function ident<T>(x: T) -> T { x }
function first_of<T>(xs: T[]) -> T { xs[0] }
"#;

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
const RESTART_HOST: &str = r#"
use std::{path::PathBuf, sync::mpsc, time::{Duration, Instant}};
type InitFn = unsafe extern "C" fn(*const u8, *mut u8, usize, *mut usize) -> i32;
type StatsFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
struct C { shutdown: unsafe extern "C" fn(), init: InitFn, stats: StatsFn }
fn c(lib: &PathBuf) -> C {
    unsafe {
        let l = libloading::Library::new(lib).unwrap();
        let r = C {
            shutdown: *l.get(b"baml_lib_shutdown").unwrap(),
            init: *l.get(b"baml_lib_init").unwrap(),
            stats: *l.get(b"baml_lib_stats").unwrap(),
        };
        std::mem::forget(l);
        r
    }
}
fn calls_in_flight(c: &C) -> usize {
    let mut buf = vec![0u8; 4096];
    let len = unsafe { (c.stats)(buf.as_mut_ptr(), buf.len()) };
    if len == 0 { return 0; }
    let s = String::from_utf8_lossy(&buf[..len.min(buf.len())]);
    let key = "\"calls_in_flight\":";
    let Some(pos) = s.find(key) else { return 0; };
    s[pos + key.len()..]
        .trim_start()
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}
fn wait_in_flight(c: &C, want: usize) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while calls_in_flight(c) < want {
        assert!(Instant::now() < deadline, "timed out waiting for {want} calls_in_flight");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn reinit(c: &C) -> i32 { unsafe { (c.init)(std::ptr::null(), std::ptr::null_mut(), 0, std::ptr::null_mut()) } }
type InstFn = unsafe extern "C" fn(u64, *const u8, usize, *mut u64, *mut u8, usize, *mut usize) -> i32;
/// After a restart derived ids are gone: another instantiation made first
/// takes the position the SDK's cached one had, so a stale id would call
/// the wrong function. The SDK must instantiate again.
fn generics_after_restart(lib: &PathBuf) -> bool {
    let inst: InstFn = unsafe {
        let l = libloading::Library::new(lib).unwrap();
        let f = *l.get(b"baml_lib_instantiate").unwrap();
        std::mem::forget(l);
        f
    };
    let ids = [0u64, 1, 2];
    let args = "[{\"kind\":\"bool\"}]".as_bytes();
    for id in ids {
        let (mut d, mut n) = (0u64, 0usize);
        let mut out = vec![0u8; 8192];
        unsafe { inst(id, args.as_ptr(), args.len(), &mut d, out.as_mut_ptr(), out.len(), &mut n) };
    }
    futures::executor::block_on(baml_sdk::ident(7i64)).ok() == Some(7)
        && futures::executor::block_on(baml_sdk::first_of(vec!["a".to_string()])).ok().as_deref() == Some("a")
        && futures::executor::block_on(baml_sdk::ident("b".to_string())).ok().as_deref() == Some("b")
}
fn pending(n: usize, ms: i64) -> mpsc::Receiver<(Vec<bool>, Duration)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let t = Instant::now();
        let r = futures::executor::block_on(futures::future::join_all((0..n).map(|_| baml_sdk::nap(ms))));
        let _ = tx.send((r.iter().map(Result::is_ok).collect(), t.elapsed()));
    });
    rx
}
fn wait(label: &str, rx: mpsc::Receiver<(Vec<bool>, Duration)>, secs: u64) {
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok((ok, _)) => println!("{label}: {ok:?}"),
        Err(_) => println!("{label}: HANG"),
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let lib = PathBuf::from(&a[1]);
    baml_sdk::init_with_path(&lib).unwrap();
    let c = c(&lib);
    assert_eq!(futures::executor::block_on(baml_sdk::nap(1)).unwrap(), 1);
    // Instantiated before the restart, so the SDK holds derived ids.
    assert_eq!(futures::executor::block_on(baml_sdk::ident(1i64)).unwrap(), 1);
    assert_eq!(futures::executor::block_on(baml_sdk::first_of(vec![1i64])).unwrap(), 1);
    match a[2].as_str() {
        "fast" => {
            let rx = pending(3, 3000);
            wait_in_flight(&c, 3);
            unsafe { (c.shutdown)() };
            println!("init: {}", reinit(&c));
            wait("in flight", rx, 8);
            wait("new async", pending(1, 1), 5);
            println!("new sync: {:?}", futures::executor::block_on(baml_sdk::nap(1)).is_ok());
            println!("generics: {}", generics_after_restart(&lib));
        }
        "slow" => {
            let rx = pending(3, 3000);
            wait_in_flight(&c, 3);
            unsafe { (c.shutdown)() };
            wait("in flight", rx, 8);
            std::thread::sleep(Duration::from_millis(1500));
            println!("init: {}", reinit(&c));
            wait("new async", pending(1, 1), 5);
            println!("new sync: {:?}", futures::executor::block_on(baml_sdk::nap(1)).is_ok());
            println!("generics: {}", generics_after_restart(&lib));
        }
        "cycles" => {
            let mut bad = 0;
            for _ in 0..10 {
                let rx = pending(2, 3000);
                wait_in_flight(&c, 2);
                unsafe { (c.shutdown)() };
                let rc = reinit(&c);
                let old = rx.recv_timeout(Duration::from_secs(5));
                let new = pending(1, 1).recv_timeout(Duration::from_secs(5));
                if rc != 0
                    || !matches!(old, Ok((ref ok, _)) if ok == &[false, false])
                    || !matches!(new, Ok((ref ok, _)) if ok == &[true])
                {
                    bad += 1;
                }
            }
            println!("bad cycles: {bad}");
        }
        _ => unreachable!(),
    }
}
"#;

// `nap` waits, and bex2 switches tasks on aarch64 and x86-64.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn a_library_shut_down_and_started_again_serves_async_calls() {
    let dir = scratch("restart");
    generate(&dir, RESTART);
    let library = pack(&scratch("restart-lib"), RESTART);
    let host = build_host("restart_host", &dir, RESTART_HOST);
    for mode in ["fast", "slow"] {
        let out = run_host_with(&host, &library, &[mode]);
        assert_eq!(line(&out, "init"), "0", "{mode}:\n{out}");
        assert_eq!(
            line(&out, "in flight"),
            "[false, false, false]",
            "{mode}:\n{out}"
        );
        assert_eq!(line(&out, "new async"), "[true]", "{mode}:\n{out}");
        assert_eq!(line(&out, "new sync"), "true", "{mode}:\n{out}");
        assert_eq!(line(&out, "generics"), "true", "{mode}:\n{out}");
    }
    let out = run_host_with(&host, &library, &["cycles"]);
    assert_eq!(line(&out, "bad cycles"), "0", "{out}");
}

/// The last review's NC3 (a recursive class with an optional union field:
/// the union is boxed) and NC4 (`type N = int?; type M = N | C0` used as a
/// union member: the null sits in `M`'s own `N` member, and the library
/// writes one presence byte for the whole value).
const BOXED: &str = r#"
class Node { v: (int | Node)? }
class P { q: (int | Q)?  l: (int | P)[]  m: map<string, (P | string)?>  t: ((P | bool)?, int) }
class Q { p: (P | bool)? }
function mk_node(k: int) -> Node {
  if (k == 0) { return Node { v: null } }
  if (k == 1) { return Node { v: 5 } }
  Node { v: Node { v: 7 } }
}
function id_node(x: Node) -> Node { x }
function mk_p(k: int) -> P {
  P { q: Q { p: P { q: k, l: [], m: {}, t: (null, 1) } }, l: [k, P { q: null, l: [], m: {}, t: (true, 2) }], m: { "a": "s", "b": null }, t: (P { q: null, l: [], m: {}, t: (null, 3) }, 4) }
}
function id_p(x: P) -> P { x }
function th_node(k: int) -> int throws Node { throw mk_node(k) }

class C0 { a: int }
type N = int?
type M = N | C0
class F { v: M | string }
function mk_m(k: int) -> M | bool {
  if (k == 0) { return null }
  if (k == 1) { return 3 }
  if (k == 2) { return C0 { a: 1 } }
  true
}
function id_m(x: M | bool) -> M | bool { x }
function mk_mo(k: int) -> M? | bool {
  if (k == 0) { return null }
  if (k == 1) { return 3 }
  if (k == 2) { return C0 { a: 1 } }
  true
}
function id_mo(x: M? | bool) -> M? | bool { x }
function id_ml(x: (M | bool)[]) -> (M | bool)[] { x }
function id_mm(x: map<string, M | bool>) -> map<string, M | bool> { x }
function id_mt(x: (M | bool, int)) -> (M | bool, int) { x }
function mk_f(k: int) -> F {
  if (k == 0) { return F { v: null } }
  if (k == 1) { return F { v: 3 } }
  if (k == 2) { return F { v: C0 { a: 1 } } }
  F { v: "s" }
}
function id_f(x: F) -> F { x }
function mk_alone(k: int) -> M { if (k == 0) { return null } 3 }
function id_alone(x: M) -> M { x }
function th_m(k: int) -> int throws M | bool { throw mk_m(k) }
"#;

const BOXED_HOST: &str = r#"
use baml_sdk::*;
fn show<T: std::fmt::Debug, E: std::fmt::Debug>(label: &str, r: Result<T, baml_bridge::Error<E>>) {
    match r {
        Ok(v) => println!("{label}: Ok({v:?})"),
        Err(baml_bridge::Error::Thrown { value, .. }) => println!("{label}: Thrown({value:?})"),
        Err(e) => println!("{label}: Err({e:?})"),
    }
}
fn main() {
    use futures::executor::block_on;
    init_with_path(std::env::args().nth(1).unwrap()).unwrap();
    for k in 0..3 {
        let n = block_on(mk_node(k)).unwrap();
        println!("mk_node {k}: {n:?}");
        println!("id_node {k}: {}", block_on(id_node(&n)).unwrap() == n);
        show(&format!("th_node {k}"), block_on(th_node(k)));
    }
    let p = block_on(mk_p(9)).unwrap();
    println!("mk_p: {p:?}");
    println!("id_p: {}", block_on(id_p(&p)).unwrap() == p);
    let mut all = Vec::new();
    for k in 0..4 {
        let m = block_on(mk_m(k)).unwrap();
        println!("mk_m {k}: {m:?}");
        println!("id_m {k}: {}", block_on(id_m(m.clone())).unwrap() == m);
        let mo = block_on(mk_mo(k)).unwrap();
        println!("mk_mo {k}: {mo:?}");
        println!("id_mo {k}: {}", block_on(id_mo(mo.clone())).unwrap() == mo);
        let f = block_on(mk_f(k)).unwrap();
        println!("mk_f {k}: {f:?}");
        println!("id_f {k}: {}", block_on(id_f(&f)).unwrap() == f);
        show(&format!("th_m {k}"), block_on(th_m(k)));
        all.push(m);
    }
    println!("id_ml: {}", block_on(id_ml(all.clone())).unwrap() == all);
    let mut map = baml_bridge::Map::new();
    for (i, m) in all.iter().enumerate() {
        map.insert(format!("k{i}"), m.clone());
    }
    println!("id_mm: {}", block_on(id_mm(map.clone())).unwrap() == map);
    for (i, m) in all.iter().enumerate() {
        let t = (m.clone(), i as i64);
        println!("id_mt {i}: {}", block_on(id_mt(t.clone())).unwrap() == t);
    }
    for k in 0..2 {
        let a = block_on(mk_alone(k)).unwrap();
        println!("mk_alone {k}: {a:?}");
        println!("id_alone {k}: {}", block_on(id_alone(a.clone())).unwrap() == a);
    }
}
"#;

#[test]
fn boxed_unions_and_nulls_inside_alias_unions_round_trip() {
    let dir = scratch("boxed");
    let log = generate(&dir, BOXED);
    assert!(!log.contains("skipped `"), "nothing may be skipped:\n{log}");
    let library = pack(&scratch("boxed-lib"), BOXED);
    let host = build_host("boxed_host", &dir, BOXED_HOST);
    let out = run_host(&host, &library);
    for (k, node) in [
        "Node { v: None }",
        "Node { v: Some(Int(5)) }",
        "Node { v: Some(Node(Node { v: Some(Int(7)) })) }",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(line(&out, &format!("mk_node {k}")), *node, "{out}");
        assert_eq!(line(&out, &format!("id_node {k}")), "true", "{out}");
        assert_eq!(
            line(&out, &format!("th_node {k}")),
            format!("Thrown({node})"),
            "{out}"
        );
    }
    assert!(
        line(&out, "mk_p").contains("q: Some(Q(Q { p: Some(P(P { q: Some(Int(9))"),
        "{out}"
    );
    assert_eq!(line(&out, "id_p"), "true", "{out}");
    // `M = N | C0` with `N = int?` is `(C0 | int)?`, and `M | bool` is
    // `(bool | C0 | int)?`: the library's one presence byte is the outer
    // `Option`, its null `None`.
    for (k, m, mo, f) in [
        (0, "None", "None", "F { v: None }"),
        (1, "Some(Int(3))", "Some(Int(3))", "F { v: Some(Int(3)) }"),
        (
            2,
            "Some(C0(C0 { a: 1 }))",
            "Some(C0(C0 { a: 1 }))",
            "F { v: Some(C0(C0 { a: 1 })) }",
        ),
        (
            3,
            "Some(Bool(true))",
            "Some(Bool(true))",
            "F { v: Some(String(\"s\")) }",
        ),
    ] {
        assert_eq!(line(&out, &format!("mk_m {k}")), m, "{out}");
        assert_eq!(line(&out, &format!("id_m {k}")), "true", "{out}");
        assert_eq!(line(&out, &format!("mk_mo {k}")), mo, "{out}");
        assert_eq!(line(&out, &format!("id_mo {k}")), "true", "{out}");
        assert_eq!(line(&out, &format!("mk_f {k}")), f, "{out}");
        assert_eq!(line(&out, &format!("id_f {k}")), "true", "{out}");
        assert_eq!(line(&out, &format!("id_mt {k}")), "true", "{out}");
    }
    assert_eq!(line(&out, "th_m 1"), "Thrown(Some(Int(3)))", "{out}");
    assert_eq!(line(&out, "th_m 3"), "Thrown(Some(Bool(true)))", "{out}");
    assert_eq!(line(&out, "id_ml"), "true", "{out}");
    assert_eq!(line(&out, "id_mm"), "true", "{out}");
    assert_eq!(line(&out, "mk_alone 0"), "None", "{out}");
    assert_eq!(line(&out, "mk_alone 1"), "Some(Int(3))", "{out}");
    assert_eq!(line(&out, "id_alone 0"), "true", "{out}");
    assert_eq!(line(&out, "id_alone 1"), "true", "{out}");
}

/// Every call feature of the library against a real one: Rust closures BAML
/// calls (sync and async, from tasks, after the call returned, re-entrant,
/// failing, cancelled, under a deadline, thousands from many concurrent
/// calls), function values, handles (inside function types too), methods,
/// host values, unions that name their member, deadlines and panics, under
/// tokio (both flavours) and `block_on`. It ends with every host function,
/// host value, handle and call released. Host functions need task
/// switching, which the library has on aarch64 and x86-64.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn calls_callbacks_handles_and_methods() {
    const SOURCE: &str = include_str!("fixtures/native_sdk_calls/main.baml");
    const HOST: &str = include_str!("fixtures/native_sdk_calls/host.rs");
    let dir = scratch("calls");
    let log = generate(&dir, SOURCE);
    // `Cyborg` gets no plain `speak` (Animal and Robot both give it): only
    // the traits have it.
    let lib = std::fs::read_to_string(dir.join("sdk/baml_sdk/src/lib.rs")).unwrap_or_default();
    let cyborg = lib
        .split("impl Cyborg {")
        .nth(1)
        .and_then(|rest| rest.split("\nimpl ").next())
        .unwrap_or("");
    assert!(
        !cyborg.is_empty()
            && !cyborg.contains("fn speak(")
            && cyborg.contains("pub async fn greet("),
        "Cyborg's inherent methods: {cyborg}"
    );
    // Nothing of the program is skipped.
    let skipped: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("skipped `user."))
        .collect();
    assert!(skipped.is_empty(), "skipped: {skipped:?}");
    // `baml.csv.Reader`'s methods are called from the host.
    let lib = pack_exporting(
        &scratch("calls_lib"),
        SOURCE,
        Some("baml.csv.Reader,baml.net.TcpStream"),
    );
    let host = build_host_with(
        "calls_host",
        &dir,
        HOST,
        "tokio = { version = \"1\", features = [\"rt\", \"rt-multi-thread\", \"macros\", \"time\"] }\n",
    );
    let out = run_host_allowing_failure(&host, &lib);
    let failed: Vec<&str> = out.lines().filter(|l| l.contains(": FAIL")).collect();
    assert!(failed.is_empty(), "{}", out);
    assert!(out.contains("everything released: ok"), "{out}");
}

/// Runs `host` on `library` (600 s at most: the first start of a freshly
/// linked debug binary can wait on the system's code assessment under
/// load); its output, whatever its exit.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn run_host_allowing_failure(host: &Path, library: &Path) -> String {
    use std::io::Read as _;
    let mut child = Command::new(host)
        .arg(library)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout_pipe = child.stdout.take().unwrap();
    let mut stderr_pipe = child.stderr.take().unwrap();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(600);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            let stdout = out_reader.join().unwrap_or_default();
            let stderr = err_reader.join().unwrap_or_default();
            panic!(
                "the host hung:\n{}\n{}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let stdout = out_reader.join().unwrap_or_default();
    let _ = err_reader.join();
    String::from_utf8_lossy(&stdout).into_owned()
}

/// Host-overridable sysops from a generated Rust native SDK:
/// - Mode `"static"`: static `with_env_overrides` (zero FFI roundtrip),
///   custom `with_http_handler` (sync + async calls), and denied filesystem.
/// - Mode `"dynamic"`: dynamic `with_env_handler` closure via `EVENT_SYSOP`.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn native_sysop_overrides_rust() {
    const SOURCE: &str = r#"
function read_env(key: string) -> string? {
    baml.env.get(key)
}

function fetch_text(url: string) -> string {
    let resp = baml.http.send(baml.http.Request {
        method: "POST",
        url: url,
        headers: { "x-from-baml": "yes" },
        body: "ping-rust"
    });
    resp.text()
}

function try_fs(path: string) -> string {
    let f = baml.fs.open(path, "r");
    f.text()
}
"#;

    const HOST: &str = r#"
use baml_sdk::baml_bridge::{HttpResponse, InitConfig, SysopKind, SysopPolicy};

fn main() {
    let mut args = std::env::args().skip(1);
    let lib_path = args.next().expect("library path");
    let mode = args.next().unwrap_or_else(|| "static".to_string());

    if mode == "dynamic" {
        let cfg = InitConfig::new()
            .with_path(&lib_path)
            .with_env_handler(|key| match key {
                "DYN_KEY" => Some("from-rust-closure".to_string()),
                _ => None,
            });
        baml_sdk::init_with_config(cfg).expect("init_with_config dynamic");

        let hit = futures::executor::block_on(baml_sdk::read_env("DYN_KEY".to_string())).expect("dyn hit");
        let miss = futures::executor::block_on(baml_sdk::read_env("MISSING".to_string())).expect("dyn miss");
        println!("dyn_hit: {hit:?}");
        println!("dyn_miss: {miss:?}");
        return;
    }

    let cfg = InitConfig::new()
        .with_path(&lib_path)
        .with_env_overrides([("STATIC_KEY", "from-rust-map")])
        .with_http_handler(|req| {
            let body = String::from_utf8_lossy(&req.body);
            let hdr = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("x-from-baml"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("missing");
            let reply = format!("{}|{}|{}|{}", req.method, req.url, hdr, body);
            Ok(HttpResponse::new(200, reply.into_bytes())
                .with_header("content-type", "text/plain"))
        })
        .with_sysop_policy(SysopKind::Filesystem, SysopPolicy::Denied);
    baml_sdk::init_with_config(cfg).expect("init_with_config static");

    let env_hit = futures::executor::block_on(baml_sdk::read_env("STATIC_KEY".to_string())).expect("static hit");
    let env_miss = futures::executor::block_on(baml_sdk::read_env("PATH".to_string())).expect("static miss");
    println!("env_hit: {env_hit:?}");
    println!("env_miss: {env_miss:?}");

    let http_sync = futures::executor::block_on(baml_sdk::fetch_text("https://mock.rust.local/sync".to_string()))
        .expect("http sync");
    println!("http_sync: {http_sync}");

    let http_async = futures::executor::block_on(baml_sdk::fetch_text(
        "https://mock.rust.local/async".to_string(),
    ))
    .expect("http async");
    println!("http_async: {http_async}");

    let fs_res = futures::executor::block_on(baml_sdk::try_fs("/etc/hosts".to_string()));
    println!("fs_denied: {}", fs_res.is_err());
}
"#;

    let dir = scratch("sysops");
    let _ = generate(&dir, SOURCE);
    let lib = pack(&scratch("sysops_lib"), SOURCE);
    let host = build_host("sysops_host", &dir, HOST);

    let out_static = run_host_with(&host, &lib, &["static"]);
    assert_eq!(
        line(&out_static, "env_hit"),
        "Some(\"from-rust-map\")",
        "{out_static}"
    );
    assert_eq!(line(&out_static, "env_miss"), "None", "{out_static}");
    assert_eq!(
        line(&out_static, "http_sync"),
        "POST|https://mock.rust.local/sync|yes|ping-rust",
        "{out_static}"
    );
    assert_eq!(
        line(&out_static, "http_async"),
        "POST|https://mock.rust.local/async|yes|ping-rust",
        "{out_static}"
    );
    assert_eq!(line(&out_static, "fs_denied"), "true", "{out_static}");

    let out_dynamic = run_host_with(&host, &lib, &["dynamic"]);
    assert_eq!(
        line(&out_dynamic, "dyn_hit"),
        "Some(\"from-rust-closure\")",
        "{out_dynamic}"
    );
    assert_eq!(line(&out_dynamic, "dyn_miss"), "None", "{out_dynamic}");
}

#[test]
fn self_contained_rust_sdk_auto_loads_built_shared_library() {
    const SOURCE: &str = r#"
function add(a: int, b: int) -> int {
    a + b
}
"#;
    const HOST: &str = r#"
fn main() {
    // Do NOT call init_with_path or set BAML_SDK_LIBRARY: the generated crate
    // embeds its runtime and automatically finds libbaml_sdk.{so,dylib,dll}
    // emitted inside its own directory by `baml bridge build`.
    let got = futures::executor::block_on(baml_sdk::add(19, 23)).expect("add");
    println!("add: {got}");
    let got_async = futures::executor::block_on(baml_sdk::add(100, 23)).expect("add");
    println!("add_async: {got_async}");
}
"#;

    let libs = ensure_static_libraries();
    let dir = scratch("self_contained");
    write_project(&dir, SOURCE);
    let out = baml_with(
        &["bridge", "build", "--project-dir", dir.to_str().unwrap()],
        &[
            ("BAML_BOUNDARY_LIB", libs.boundary.to_str().unwrap()),
            ("BAML_NATIVE_STD_LIB_DIR", libs.std_dir.to_str().unwrap()),
        ],
    );
    assert_ran(&out, "baml bridge build (self-contained)");

    let manifest = fs::read_to_string(dir.join("sdk/baml_sdk/Cargo.toml")).unwrap();
    assert!(
        !manifest.contains("baml_native") && !manifest.contains("baml_bridge"),
        "generated Cargo.toml must not depend on an external BAML runtime crate:\n{manifest}"
    );

    let host = build_host("self_contained_host", &dir, HOST);
    let run = Command::new(&host)
        .env_remove("BAML_SDK_LIBRARY")
        .output()
        .expect("run self_contained_host");
    assert_ran(&run, "self_contained_host");
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(line(&stdout, "add"), "42", "{stdout}");
    assert_eq!(line(&stdout, "add_async"), "123", "{stdout}");
}

#[test]
fn two_different_generated_rust_sdks_are_fully_isolated() {
    let libs = ensure_static_libraries();
    let dir = scratch("two_rust_sdks");
    let _ = fs::remove_dir_all(&dir);

    let alpha_dir = dir.join("proj_alpha");
    fs::create_dir_all(alpha_dir.join("baml_src")).unwrap();
    fs::write(
        alpha_dir.join("baml.toml"),
        "[package]\nname = \"alpha\"\n\n\
         [bridge.rust]\nlanguage = \"rust\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\npackage_name = \"sdk_alpha\"\nbackend = \"native\"\ndestination = \"sdk\"\n",
    )
    .unwrap();
    fs::write(
        alpha_dir.join("baml_src/main.baml"),
        "class Tag {\n\
             label: string\n\
             count: int\n\
         }\n\
         function describe(t: Tag) -> string {\n\
             `alpha:${t.label}:${t.count}`\n\
         }\n\
         function apply(x: int, cb: (int) -> int) -> int {\n\
             cb(x) + 100\n\
         }\n\
         function read_env(key: string) -> string? {\n\
             baml.env.get(key)\n\
         }\n",
    )
    .unwrap();

    let beta_dir = dir.join("proj_beta");
    fs::create_dir_all(beta_dir.join("baml_src")).unwrap();
    fs::write(
        beta_dir.join("baml.toml"),
        "[package]\nname = \"beta\"\n\n\
         [bridge.rust]\nlanguage = \"rust\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\npackage_name = \"sdk_beta\"\nbackend = \"native\"\ndestination = \"sdk\"\n",
    )
    .unwrap();
    fs::write(
        beta_dir.join("baml_src/main.baml"),
        "class Tag {\n\
             code: int\n\
             active: bool\n\
         }\n\
         function describe(t: Tag) -> string {\n\
             `beta:${t.code}:${t.active}`\n\
         }\n\
         function apply(x: int, cb: (int) -> int) -> int {\n\
             cb(x) + 200\n\
         }\n\
         function read_env(key: string) -> string? {\n\
             baml.env.get(key)\n\
         }\n",
    )
    .unwrap();

    for (name, proj) in [("alpha", &alpha_dir), ("beta", &beta_dir)] {
        let out = baml_with(
            &["bridge", "build", "--project-dir", proj.to_str().unwrap()],
            &[
                ("BAML_BOUNDARY_LIB", libs.boundary.to_str().unwrap()),
                ("BAML_NATIVE_STD_LIB_DIR", libs.std_dir.to_str().unwrap()),
            ],
        );
        assert_ran(&out, &format!("baml bridge build ({name})"));
    }

    let krate = dir.join("host");
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        format!(
            "[package]\nname = \"two_rust_sdks_host\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n\
             [workspace]\n\n[dependencies]\n\
             sdk_alpha = {{ path = \"{}\" }}\n\
             sdk_beta = {{ path = \"{}\" }}\n\
             futures = {{ version = \"0.3\", features = [\"executor\"] }}\n",
            alpha_dir.join("sdk/sdk_alpha").display(),
            beta_dir.join("sdk/sdk_beta").display(),
        ),
    )
    .unwrap();
    fs::write(
        krate.join("src/main.rs"),
        r#"
use std::collections::HashMap;

fn main() {
    sdk_alpha::init_with_config(
        sdk_alpha::baml_bridge::InitConfig::new().with_env_overrides(HashMap::from([(
            "SDK_TAG".to_string(),
            "from-alpha".to_string(),
        )])),
    )
    .expect("init sdk_alpha");
    sdk_beta::init_with_config(
        sdk_beta::baml_bridge::InitConfig::new().with_env_overrides(HashMap::from([(
            "SDK_TAG".to_string(),
            "from-beta".to_string(),
        )])),
    )
    .expect("init sdk_beta");

    let handles: Vec<_> = (0..4)
        .map(|i| {
            std::thread::spawn(move || {
                futures::executor::block_on(async move {
                    let d_a = sdk_alpha::describe(sdk_alpha::Tag {
                        label: "hi".to_string(),
                        count: i,
                    })
                    .await
                    .expect("alpha describe");
                    assert_eq!(d_a, format!("alpha:hi:{i}"));

                    let d_b = sdk_beta::describe(sdk_beta::Tag {
                        code: i,
                        active: true,
                    })
                    .await
                    .expect("beta describe");
                    assert_eq!(d_b, format!("beta:{i}:true"));

                    let app_a = sdk_alpha::apply(i, |x| Ok::<i64, std::convert::Infallible>(x * 2))
                        .await
                        .expect("alpha apply");
                    assert_eq!(app_a, i * 2 + 100);

                    let app_b = sdk_beta::apply(i, |x| Ok::<i64, std::convert::Infallible>(x * 3))
                        .await
                        .expect("beta apply");
                    assert_eq!(app_b, i * 3 + 200);

                    let env_a = sdk_alpha::read_env("SDK_TAG".to_string())
                        .await
                        .expect("alpha env");
                    assert_eq!(env_a.as_deref(), Some("from-alpha"));

                    let env_b = sdk_beta::read_env("SDK_TAG".to_string())
                        .await
                        .expect("beta env");
                    assert_eq!(env_b.as_deref(), Some("from-beta"));
                });
            })
        })
        .collect();
    for h in handles {
        h.join().expect("worker thread");
    }

    // Pointing sdk_beta's runtime at sdk_alpha's already-initialized library
    // must fail loudly instead of starting a conflicting second event reader.
    static EMPTY_PROG: sdk_beta::baml_bridge::Program = sdk_beta::baml_bridge::Program {
        functions: &[],
        types: &[],
    };
    let alpha_lib = std::env::var("ALPHA_LIB_PATH").expect("ALPHA_LIB_PATH");
    let err = sdk_beta::baml_bridge::Library::load(std::path::Path::new(&alpha_lib), &EMPTY_PROG)
        .err()
        .expect("loading alpha's already-initialized library from beta must fail");
    assert!(
        err.to_string()
            .contains("already initialized in this process by another SDK"),
        "unexpected error: {err}"
    );
    println!("ok: isolated");
}
"#,
    )
    .unwrap();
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
    assert_ran(&out, "cargo build of two_rust_sdks_host");
    let exe_dir = match std::env::var("CARGO_BUILD_TARGET") {
        Ok(triple) if !triple.is_empty() => target.join(triple).join("debug"),
        _ => target.join("debug"),
    };
    let alpha_lib = fs::read_dir(alpha_dir.join("sdk/sdk_alpha"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("so" | "dylib" | "dll")
            )
        })
        .expect("find sdk_alpha shared library");
    let run = Command::new(exe_dir.join("two_rust_sdks_host"))
        .env_remove("BAML_SDK_LIBRARY")
        .env("ALPHA_LIB_PATH", &alpha_lib)
        .output()
        .expect("run two_rust_sdks_host");
    assert_ran(&run, "two_rust_sdks_host");
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(line(&stdout, "ok"), "isolated", "{stdout}");
}

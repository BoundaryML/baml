//! End to end for the native back end of the Go generator: `baml generate`
//! with `backend = "native"`, `baml pack --native --shared` of the same
//! project, then the Go tests in `fixtures/native_go/go` call the library
//! through the generated package: callbacks (sync and async, re-entrant,
//! from spawned tasks and after the call returned, failing, cancelled,
//! thousands from concurrent calls), function values, methods, host values,
//! handles (released while a call uses them, inside function types),
//! deadlines, panics and failures nobody awaited. Each test runs the suite
//! once: with the pure-Go loader, with cgo, and under the race detector.
//!
//! Go is not part of the workspace, so the tests run only when
//! `BAML_NATIVE_E2E_GO` names a `go` binary (1.25 or later, with the modules
//! of `sdks/go/baml_go` in its module cache), and say so when they skip.
//!
//! Functions that wait need task switching, which the native runtime has on
//! aarch64 only.
#![cfg(all(unix, target_arch = "aarch64"))]
// The tests report Go test output and why they skip.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/native_go");
const GO_SDK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sdks/go/baml_go");

struct Project {
    module: PathBuf,
    lib: PathBuf,
}

static PROJECT: OnceLock<Project> = OnceLock::new();

fn cli(args: &[&str]) -> std::process::Output {
    cli_with(args, &[])
}

fn cli_with(args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
    Command::new(common::baml_cli())
        .args(args)
        .envs(env.iter().copied())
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

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

struct Libs {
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

/// The static libraries `pack --shared` links: `libbex2_boundary.a` (built
/// with `library` in its own cargo invocation and copied aside, since a later
/// build without the feature overwrites it) and the `libstd_*.a` archives.
/// `BAML_BOUNDARY_LIB` and `BAML_NATIVE_STD_LIB_DIR` name prebuilt ones.
fn ensure_libs() -> &'static Libs {
    static LIBS: OnceLock<Libs> = OnceLock::new();
    LIBS.get_or_init(|| {
        let bin_dir = common::baml_cli().parent().expect("bin dir").to_path_buf();
        if let (Ok(b), Ok(s)) = (
            std::env::var("BAML_BOUNDARY_LIB"),
            std::env::var("BAML_NATIVE_STD_LIB_DIR"),
        ) {
            return Libs {
                boundary: PathBuf::from(b),
                std_dir: PathBuf::from(s),
            };
        }
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let build = |args: &[&str]| {
            let mut cmd = Command::new(&cargo);
            cmd.arg("build").args(args);
            if !cfg!(debug_assertions) {
                cmd.arg("--release");
            }
            assert!(
                cmd.status().expect("spawn cargo").success(),
                "cargo build {args:?} failed"
            );
        };
        let mut std_args = Vec::new();
        for c in STD_CRATES {
            std_args.extend(["-p", c]);
        }
        build(&std_args);
        build(&["-p", "bex2_boundary", "--features", "library"]);
        let aside = bin_dir.join("native-go-e2e");
        fs::create_dir_all(&aside).unwrap();
        let boundary = aside.join("libbex2_boundary.a");
        fs::copy(bin_dir.join("libbex2_boundary.a"), &boundary).unwrap();
        Libs {
            boundary,
            std_dir: bin_dir,
        }
    })
}

/// Generates the Go package, packs the library and lays out the Go module,
/// once.
fn project() -> &'static Project {
    PROJECT.get_or_init(|| {
        let libs = ensure_libs();
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("native_go_e2e")
            .join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        copy_dir(&Path::new(FIXTURE).join("baml_src"), &dir.join("baml_src"));
        fs::write(
            dir.join("baml.toml"),
            "[package]\nname = \"native_go\"\n\n\
             [generator.go]\noutput_type = \"go\"\nnaming_convention = \"language\"\n\
             sdk_import_path = \"baml.local/sdk/baml_sdk\"\nbackend = \"native\"\noutput_dir = \"gen\"\n",
        )
        .unwrap();
        let d = dir.to_str().unwrap();
        let out = cli(&["generate", "--project-dir", d]);
        assert!(
            out.status.success(),
            "generate failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let lib = dir.join(if cfg!(target_os = "macos") {
            "libnative_go.dylib"
        } else {
            "libnative_go.so"
        });
        // `baml.net.TcpStream`'s and `baml.csv.Reader`'s own and
        // `implements` methods too (`<baml.net.TcpStream as
        // baml.io.Read>.read`), for the interface methods and nested
        // functions tests, with the default `baml.spawn.CancelToken`.
        let out = cli_with(
            &[
                "pack",
                "-q",
                "--native",
                "--shared",
                "--project-dir",
                d,
                "-o",
                lib.to_str().unwrap(),
                "--boundary-lib",
                libs.boundary.to_str().unwrap(),
                "--std-lib-dir",
                libs.std_dir.to_str().unwrap(),
            ],
            &[(
                "BAML_BOUNDARY_EXPORT_PACKAGES",
                "baml.spawn.CancelToken,baml.net.TcpStream,<baml.net.TcpStream,baml.csv.Reader,<baml.csv.Reader",
            )],
        );
        assert!(
            out.status.success(),
            "pack failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let module = dir.join("module");
        copy_dir(&dir.join("gen/baml_sdk"), &module.join("baml_sdk"));
        for entry in fs::read_dir(Path::new(FIXTURE).join("go")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), module.join(entry.file_name())).unwrap();
        }
        let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
        let sdk = sdk.to_str().unwrap();
        fs::write(
            module.join("go.mod"),
            format!(
                "module baml.local/sdk\n\ngo 1.25.0\n\nrequire (\n\
                 \tgithub.com/boundaryml/baml-go v0.0.0\n\
                 \tgithub.com/boundaryml/baml-go/bamllib v0.0.0\n\
                 \tgithub.com/ebitengine/purego v0.11.3 // indirect\n\
                 \tgoogle.golang.org/protobuf v1.36.6 // indirect\n)\n\n\
                 replace github.com/boundaryml/baml-go => {sdk}\n\n\
                 replace github.com/boundaryml/baml-go/bamllib => {sdk}/bamllib\n"
            ),
        )
        .unwrap();
        let mut sum = fs::read_to_string(Path::new(sdk).join("go.sum")).unwrap();
        sum.push_str(&fs::read_to_string(Path::new(sdk).join("bamllib/go.sum")).unwrap());
        fs::write(module.join("go.sum"), sum).unwrap();
        Project { module, lib }
    })
}

/// Runs the fixture's Go tests with `args`, or says why it skips.
fn go_test(what: &str, args: &[&str]) {
    let Ok(go) = std::env::var("BAML_NATIVE_E2E_GO") else {
        eprintln!("skipping the Go native e2e ({what}): set BAML_NATIVE_E2E_GO to a go binary");
        return;
    };
    let project = project();
    let out = Command::new(&go)
        .arg("test")
        .args(args)
        .args(["-count=1", "-timeout", "600s", "."])
        .current_dir(&project.module)
        .env("BAML_LIBRARY", &project.lib)
        .env("GOFLAGS", "-mod=mod")
        .env("GOTOOLCHAIN", "local")
        .output()
        .expect("run go test");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    println!("{stdout}{stderr}");
    assert!(out.status.success(), "go test ({what}) failed");
}

#[test]
fn go_native_calls_purego() {
    go_test("purego", &["-v"]);
}

#[test]
fn go_native_calls_cgo() {
    go_test("cgo", &["-tags", "bamllib_cgo"]);
}

#[test]
fn go_native_calls_race() {
    go_test("race", &["-race"]);
}

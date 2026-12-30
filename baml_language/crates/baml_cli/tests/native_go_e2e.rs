//! End to end for the native back end of the Go generator: `baml bridge build`
//! with `backend = "native"`, `baml build --shared` of the same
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
//! aarch64 and x86-64.
#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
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
        .env("CI", "true")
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
        let tmpdir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let target_dir = tmpdir.parent().unwrap_or(&tmpdir);
        let rel: Vec<String> = bin_dir
            .strip_prefix(target_dir)
            .ok()
            .map(|p| {
                p.components()
                    .filter_map(|c| match c {
                        std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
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
                cmd.status().expect("spawn cargo").success(),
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
        let aside = bin_dir
            .join("native-go-e2e")
            .join(std::process::id().to_string());
        fs::create_dir_all(&aside).unwrap();
        let boundary = aside.join("libbex2_boundary.a");
        fs::copy(&bin_boundary, &boundary).unwrap();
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
             [bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\n\
             sdk_import_path = \"baml.local/sdk/baml_sdk\"\nbackend = \"native\"\ndestination = \"gen\"\n",
        )
        .unwrap();
        let d = dir.to_str().unwrap();
        let out = cli(&["bridge", "build", "--sdk-only", "--project-dir", d]);
        assert!(
            out.status.success(),
            "bridge build failed: {}",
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
                "build",
                "-q",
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
            "build --shared failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let module = dir.join("module");
        copy_dir(&dir.join("gen/baml_sdk"), &module.join("baml_sdk"));
        for entry in fs::read_dir(Path::new(FIXTURE).join("go")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), module.join(entry.file_name())).unwrap();
        }
        fs::write(
            module.join("go.mod"),
            "module baml.local/sdk\n\ngo 1.25.0\n\nrequire (\n\
             \tgithub.com/ebitengine/purego v0.11.3\n\
             \tgoogle.golang.org/protobuf v1.36.6\n)\n",
        )
        .unwrap();
        let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
        let mut sum = fs::read_to_string(sdk.join("go.sum")).unwrap();
        sum.push_str(&fs::read_to_string(sdk.join("bamllib/go.sum")).unwrap());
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

#[test]
fn go_native_sysop_overrides() {
    let Ok(go) = std::env::var("BAML_NATIVE_E2E_GO") else {
        eprintln!("skipping go_native_sysop_overrides: set BAML_NATIVE_E2E_GO to a go binary");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_go_sysops")
        .join(std::process::id().to_string());
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("baml_src")).unwrap();
    fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"go_sysops\"\n\n\
         [bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\nsdk_import_path = \"baml.local/sysops/baml_sdk\"\ndestination = \"gen\"\nbackend = \"native\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("baml_src/main.baml"),
        "function read_env(key: string) -> string? {\n\
             baml.env.get(key)\n\
         }\n\
         function fetch_text(url: string) -> string {\n\
             let resp = baml.http.fetch(url);\n\
             resp.text()\n\
         }\n\
         function check_file(path: string) -> bool {\n\
             baml.fs.exists(path)\n\
         }\n",
    )
    .unwrap();

    let libs = ensure_libs();
    let out = Command::new(common::baml_cli())
        .args(["bridge", "build", "--project-dir", dir.to_str().unwrap()])
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_BOUNDARY_LIB", &libs.boundary)
        .env("BAML_NATIVE_STD_LIB_DIR", &libs.std_dir)
        .output()
        .expect("run baml bridge build for go sysops");
    assert!(
        out.status.success(),
        "go bridge build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let module = dir.join("module");
    copy_dir(&dir.join("gen/baml_sdk"), &module.join("baml_sdk"));
    let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
    fs::write(
        module.join("go.mod"),
        "module baml.local/sysops\n\ngo 1.25.0\n\nrequire (\n\
         \tgithub.com/ebitengine/purego v0.11.3\n\
         \tgoogle.golang.org/protobuf v1.36.6\n)\n",
    )
    .unwrap();
    let mut sum = fs::read_to_string(sdk.join("go.sum")).unwrap();
    sum.push_str(&fs::read_to_string(sdk.join("bamllib/go.sum")).unwrap());
    fs::write(module.join("go.sum"), sum).unwrap();
    fs::write(
        module.join("sysops_test.go"),
        r#"package sysops_test

import (
	"context"
	"io"
	"net/http"
	"strings"
	"testing"

	"baml.local/sysops/baml_sdk"
	"baml.local/sysops/baml_sdk/baml_go/bamllib"
	"baml.local/sysops/baml_sdk/native"
)

type roundTripFunc func(*http.Request) (*http.Response, error)

func (f roundTripFunc) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }

func TestGoSysopOverrides(t *testing.T) {
	native.Program.SetConfig(bamllib.Config{
		Sysops: &bamllib.SysopsConfig{
			Env: map[string]string{"MY_SECRET": "from-go-map"},
			HTTP: roundTripFunc(func(req *http.Request) (*http.Response, error) {
				body := "go:" + req.Method + ":" + req.URL.String()
				return &http.Response{
					StatusCode: 200,
					Header:     http.Header{"Content-Type": {"text/plain"}},
					Body:       io.NopCloser(strings.NewReader(body)),
					Request:    req,
				}, nil
			}),
			Policy: map[bamllib.SysopKind]bamllib.SysopPolicy{
				bamllib.SysopFilesystem: bamllib.SysopPolicyDenied,
			},
		},
	})
	// Do NOT call native.Load or set BAML_LIBRARY: verify DefaultPath discovers
	// the compiled shared library emitted inside baml_sdk/ automatically.
	ctx := context.Background()
	gotEnv, err := baml_sdk.ReadEnv(ctx, "MY_SECRET")
	if err != nil || gotEnv == nil || *gotEnv != "from-go-map" {
		t.Fatalf("ReadEnv(MY_SECRET) = %v, %v", gotEnv, err)
	}
	missing, err := baml_sdk.ReadEnv(ctx, "PATH")
	if err != nil || missing != nil {
		t.Fatalf("ReadEnv(PATH) = %v, %v, want nil", missing, err)
	}
	gotHTTP, err := baml_sdk.FetchText(ctx, "https://example.invalid/go")
	if err != nil || gotHTTP != "go:GET:https://example.invalid/go" {
		t.Fatalf("FetchText = %q, %v", gotHTTP, err)
	}
	if _, err := baml_sdk.CheckFile(ctx, "/tmp"); err == nil || !strings.Contains(err.Error(), "disabled by host policy") {
		t.Fatalf("CheckFile expected denied policy error, got %v", err)
	}
}
"#,
    )
    .unwrap();

    for (label, tags) in [("purego", vec![]), ("cgo", vec!["-tags", "bamllib_cgo"])] {
        let out = Command::new(&go)
            .arg("test")
            .args(&tags)
            .args(["-v", "-count=1", "."])
            .current_dir(&module)
            .env_remove("BAML_LIBRARY")
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go sysop test");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        println!("{stdout}{stderr}");
        assert!(out.status.success(), "go sysop test ({label}) failed");
    }
}

#[test]
fn two_different_generated_go_sdks_are_fully_isolated() {
    let Ok(go) = std::env::var("BAML_NATIVE_E2E_GO") else {
        eprintln!(
            "skipping two_different_generated_go_sdks_are_fully_isolated: set BAML_NATIVE_E2E_GO to a go binary"
        );
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_go_two_sdks")
        .join(std::process::id().to_string());
    let _ = fs::remove_dir_all(&dir);

    let alpha_dir = dir.join("proj_alpha");
    fs::create_dir_all(alpha_dir.join("baml_src")).unwrap();
    fs::write(
        alpha_dir.join("baml.toml"),
        "[package]\nname = \"alpha\"\n\n\
         [bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\npackage_name = \"sdk_alpha\"\nsdk_import_path = \"baml.local/multi/sdk_alpha\"\ndestination = \"gen\"\nbackend = \"native\"\n",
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
         [bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\npackage_name = \"sdk_beta\"\nsdk_import_path = \"baml.local/multi/sdk_beta\"\ndestination = \"gen\"\nbackend = \"native\"\n",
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

    let libs = ensure_libs();
    for (name, proj) in [("alpha", &alpha_dir), ("beta", &beta_dir)] {
        let out = Command::new(common::baml_cli())
            .args(["bridge", "build", "--project-dir", proj.to_str().unwrap()])
            .env("BAML_HOME", common::shared_baml_home())
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("CI", "true")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .env("DO_NOT_TRACK", "1")
            .env("BAML_TELEMETRY", "off")
            .env("BAML_BOUNDARY_LIB", &libs.boundary)
            .env("BAML_NATIVE_STD_LIB_DIR", &libs.std_dir)
            .output()
            .expect("run baml bridge build for go multi-sdk");
        assert!(
            out.status.success(),
            "go bridge build ({name}) failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let module = dir.join("module");
    copy_dir(&alpha_dir.join("gen/sdk_alpha"), &module.join("sdk_alpha"));
    copy_dir(&beta_dir.join("gen/sdk_beta"), &module.join("sdk_beta"));
    let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
    fs::write(
        module.join("go.mod"),
        "module baml.local/multi\n\ngo 1.25.0\n\nrequire (\n\
         \tgithub.com/ebitengine/purego v0.11.3\n\
         \tgoogle.golang.org/protobuf v1.36.6\n)\n",
    )
    .unwrap();
    let mut sum = fs::read_to_string(sdk.join("go.sum")).unwrap();
    sum.push_str(&fs::read_to_string(sdk.join("bamllib/go.sum")).unwrap());
    fs::write(module.join("go.sum"), sum).unwrap();
    fs::write(
        module.join("multi_test.go"),
        r#"package multi_test

import (
	"context"
	"os"
	"strings"
	"sync"
	"testing"

	"baml.local/multi/sdk_alpha"
	alpha_bamllib "baml.local/multi/sdk_alpha/baml_go/bamllib"
	alpha_native "baml.local/multi/sdk_alpha/native"
	"baml.local/multi/sdk_beta"
	beta_bamllib "baml.local/multi/sdk_beta/baml_go/bamllib"
	beta_native "baml.local/multi/sdk_beta/native"
)

func TestTwoGoSDKsAreFullyIsolated(t *testing.T) {
	alpha_native.Program.SetConfig(alpha_bamllib.Config{
		Sysops: &alpha_bamllib.SysopsConfig{
			Env: map[string]string{"SDK_TAG": "from-alpha"},
		},
	})
	beta_native.Program.SetConfig(beta_bamllib.Config{
		Sysops: &beta_bamllib.SysopsConfig{
			Env: map[string]string{"SDK_TAG": "from-beta"},
		},
	})

	ctx := context.Background()
	var wg sync.WaitGroup
	errs := make(chan error, 8)
	for i := 0; i < 4; i++ {
		i := i
		wg.Add(2)
		go func() {
			defer wg.Done()
			got, err := sdk_alpha.Describe(ctx, sdk_alpha.Tag{Label: "hi", Count: int64(i)})
			if err != nil {
				errs <- err
				return
			}
			want := "alpha:hi:" + string(rune('0'+i))
			if got != want {
				t.Errorf("alpha.Describe = %q, want %q", got, want)
			}
			applied, err := sdk_alpha.Apply(ctx, int64(i), func(_ context.Context, x int64) int64 { return x * 2 })
			if err != nil {
				errs <- err
				return
			}
			if applied != int64(i*2+100) {
				t.Errorf("alpha.Apply(%d) = %d, want %d", i, applied, i*2+100)
			}
			env, err := sdk_alpha.ReadEnv(ctx, "SDK_TAG")
			if err != nil || env == nil || *env != "from-alpha" {
				t.Errorf("alpha.ReadEnv = %v, %v", env, err)
			}
		}()
		go func() {
			defer wg.Done()
			got, err := sdk_beta.Describe(ctx, sdk_beta.Tag{Code: int64(i), Active: true})
			if err != nil {
				errs <- err
				return
			}
			want := "beta:" + string(rune('0'+i)) + ":true"
			if got != want {
				t.Errorf("beta.Describe = %q, want %q", got, want)
			}
			applied, err := sdk_beta.Apply(ctx, int64(i), func(_ context.Context, x int64) int64 { return x * 3 })
			if err != nil {
				errs <- err
				return
			}
			if applied != int64(i*3+200) {
				t.Errorf("beta.Apply(%d) = %d, want %d", i, applied, i*3+200)
			}
			env, err := sdk_beta.ReadEnv(ctx, "SDK_TAG")
			if err != nil || env == nil || *env != "from-beta" {
				t.Errorf("beta.ReadEnv = %v, %v", env, err)
			}
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Fatal(err)
	}
	if alpha_native.Program.Library() == nil || beta_native.Program.Library() == nil {
		t.Fatal("expected both libraries to be loaded")
	}

	// Pointing sdk_beta's runtime at sdk_alpha's already-initialized library
	// must fail loudly instead of starting a conflicting second event pump.
	alphaLib := os.Getenv("ALPHA_LIB_PATH")
	if err := beta_bamllib.NewProgram(beta_bamllib.Manifest{}).Load(alphaLib); err == nil ||
		!strings.Contains(err.Error(), "already initialized in this process by another SDK") {
		t.Fatalf("expected already-initialized error loading %s from beta, got: %v", alphaLib, err)
	}
}
"#,
    )
    .unwrap();

    let alpha_lib = fs::read_dir(module.join("sdk_alpha"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("so" | "dylib" | "dll")
            )
        })
        .expect("find sdk_alpha shared library");

    for (label, tags) in [("purego", vec![]), ("cgo", vec!["-tags", "bamllib_cgo"])] {
        let out = Command::new(&go)
            .arg("test")
            .args(&tags)
            .args(["-v", "-count=1", "."])
            .current_dir(&module)
            .env_remove("BAML_LIBRARY")
            .env("ALPHA_LIB_PATH", &alpha_lib)
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go multi-sdk test");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        println!("{stdout}{stderr}");
        assert!(out.status.success(), "go multi-sdk test ({label}) failed");
    }
}

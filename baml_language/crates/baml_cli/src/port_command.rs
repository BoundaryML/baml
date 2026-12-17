use std::{
    fs,
    path::{Path, PathBuf},
    process::Command as Process,
};

use anyhow::{Context, Result, ensure};
use baml_db::{CheckedWorld, ProjectDiagnostics};
use clap::Args;

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style},
};

const TOOLCHAIN: &str = "nightly-2026-09-11";

#[path = "port/files.rs"]
mod files;
#[path = "port/project.rs"]
mod project;

#[derive(Debug, Args)]
#[command(after_long_help = "\
Reads a Cargo project or a standalone Rust crate root. Only port trusted
projects: Cargo runs their build scripts and procedural macros. Uses
the host target for cfg selection. On Apple Silicon, supported 16-lane
NEON byte operations become scalar BAML operations on int arrays.
Follows local calls and specializes generic helpers for concrete argument types.
Supports a subset of usize, f64, bool, &str, char and Vec<usize> operations. Arithmetic
must fit BAML int; Rust overflow behavior is not emulated. Writes checked
BAML to stdout unless Rust bindings are needed; pass --out-dir to write
a project with native bindings and native test execution.
For a binary target, private Rust bindings use a staged library copy of
the selected sources. Path dependencies still refer to the original checkout.
Port related entrypoints together so they share one native type registry.

Setup: rustup toolchain install nightly-2026-09-11 --component rustc-dev
Examples:
  baml port . --package my-lib --function score --tests
  baml port ./ripgrep -p globset --tests --probe-tests
  baml port ./ripgrep -p globset --tests --test-case pathutil::tests::name1 --out-dir paths
  baml port ./ripgrep -p grep-matcher --all --tests --out-dir matcher
  baml port ./ripgrep --bin rg --function main --out-dir search
  baml port src/lib.rs --function osa_distance --tests > distance.baml")]
pub(crate) struct PortArgs {
    /// Project directory, Cargo.toml, or standalone .rs file.
    source: PathBuf,
    /// Create a new BAML project instead of writing source to stdout.
    #[arg(long)]
    out_dir: Option<PathBuf>,
    /// Compatibility flag. Cargo ports now use native bindings by default.
    #[arg(long, hide = true)]
    native: bool,
    /// Prefer registered BAML equivalents to calling the original Rust functions.
    #[arg(long, conflicts_with = "native")]
    prefer_builtins: bool,
    /// Cargo workspace member.
    #[arg(short, long)]
    package: Option<String>,
    /// Cargo binary target (defaults to the library, then the sole binary).
    #[arg(long)]
    bin: Option<String>,
    /// Cargo integration test target.
    #[arg(long, requires = "tests", conflicts_with = "bin")]
    test_target: Option<String>,
    /// Cargo features to enable.
    #[arg(short = 'F', long, value_delimiter = ',')]
    features: Vec<String>,
    /// Disable Cargo's default features.
    #[arg(long)]
    no_default_features: bool,
    /// Crate-relative function path. Repeat to share types across entrypoints.
    /// Generics require concrete calls from --tests.
    #[arg(long, required_unless_present_any = ["all", "test_module", "test_case", "probe_tests"])]
    function: Vec<String>,
    /// Port unit tests under a crate-relative module and their reachable code.
    #[arg(long, requires = "tests", conflicts_with_all = ["function", "all"])]
    test_module: Option<String>,
    /// Port an exact Rust test name and its reachable code. Repeat to batch tests.
    #[arg(long, requires = "tests", conflicts_with_all = ["function", "all", "test_module"])]
    test_case: Vec<String>,
    /// Probe each Cargo test independently. TSV: name, then lowering error
    /// (empty for candidates; does not type-check or execute generated tests).
    #[arg(long, requires = "tests", conflicts_with_all = ["function", "all", "test_module", "test_case", "out_dir"])]
    probe_tests: bool,
    /// Port all public non-generic free functions and, with --tests, all unit tests.
    #[arg(long, conflicts_with = "function")]
    all: bool,
    /// Include Rust unit tests calling the function directly or through private helpers.
    #[arg(long)]
    tests: bool,
    /// Rust edition for a standalone file (default: 2021).
    #[arg(long, value_parser = ["2015", "2018", "2021", "2024"])]
    edition: Option<String>,
    /// Lower monomorphized MIR (the v2 porter, `port/DESIGN.md`).
    #[arg(long, hide = true)]
    mir: bool,
}

#[derive(serde::Serialize)]
#[serde(transparent)]
pub(crate) struct Source(String);

impl Report for Source {
    fn text(&self, out: &mut dyn std::io::Write, _: &Style) -> std::io::Result<()> {
        out.write_all(self.0.as_bytes())
    }
}

fn rustup(tool: &str) -> Process {
    let mut cmd = Process::new("rustup");
    cmd.args(["run", TOOLCHAIN, tool]);
    cmd
}

/// A sysroot whose std encodes unoptimized MIR for every item, as Miri's
/// does: optimized std MIR has its internals inlined into every caller, and
/// non-generic functions would have none. Built once from `rust-src`.
fn mir_sysroot(sysroot: &Path) -> Result<PathBuf> {
    if let Some(path) = baml_env::os_var("BAML_PORT_MIR_SYSROOT") {
        return Ok(path.into());
    }
    let triple = crate::native_link::host_target_triple();
    let home = std::env::home_dir().context("no home directory for the MIR sysroot cache")?;
    let out = home.join(".cache/baml/port-sysroot").join(TOOLCHAIN);
    let lib = out.join("lib/rustlib").join(&triple).join("lib");
    let done = lib.join(".complete");
    if done.is_file() {
        return Ok(out);
    }
    let library = sysroot.join("lib/rustlib/src/rust/library");
    ensure!(
        library.is_dir(),
        "the MIR porter needs std's source; run `rustup component add rust-src --toolchain {TOOLCHAIN}`"
    );
    let work = tempfile::tempdir()?;
    fs::create_dir_all(work.path().join("src"))?;
    fs::create_dir_all(work.path().join(".cargo"))?;
    fs::write(
        work.path().join("Cargo.toml"),
        "[package]\nname = \"sysroot\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )?;
    fs::write(work.path().join("src/lib.rs"), "")?;
    fs::write(
        work.path().join(".cargo/config.toml"),
        format!(
            "[source.crates-io]\nreplace-with = \"vendored\"\n[source.vendored]\ndirectory = {:?}\n",
            library.join("vendor")
        ),
    )?;
    let build = rustup("cargo")
        .current_dir(work.path())
        .args([
            "build",
            "--quiet",
            "--release",
            "-Zbuild-std=std,panic_unwind,test",
            "--target",
        ])
        .arg(&triple)
        .env(
            "RUSTFLAGS",
            "-Zalways-encode-mir -Zmir-opt-level=0 -Zinline-mir=no",
        )
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .context("failed to run Cargo for the MIR sysroot")?;
    ensure!(
        build.status.success(),
        "cannot build the MIR sysroot:\n{}",
        String::from_utf8_lossy(&build.stderr).trim()
    );
    if lib.exists() {
        fs::remove_dir_all(&lib)?;
    }
    fs::create_dir_all(&lib)?;
    let mut pending = vec![work.path().join("target").join(&triple).join("release")];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                pending.push(path.clone());
            } else if name.starts_with("lib")
                && !name.starts_with("libsysroot-")
                && (name.ends_with(".rlib") || name.ends_with(".rmeta"))
            {
                fs::copy(&path, lib.join(name))?;
            }
        }
    }
    fs::write(done, "")?;
    Ok(out)
}

impl PortArgs {
    fn cargo_source(
        &self,
        manifest: &Path,
        dir: &Path,
        driver: &Path,
        sysroot: &Path,
        target: &str,
    ) -> Result<(String, project::Dependencies)> {
        let root = manifest.parent().context("missing manifest directory")?;
        let mut metadata = cargo_metadata::MetadataCommand::new();
        metadata
            .current_dir(root)
            .other_options(vec![
                "--filter-platform".into(),
                crate::native_link::host_target_triple(),
            ])
            .manifest_path(manifest)
            .cargo_path(sysroot.join("bin/cargo"))
            .env("RUSTUP_TOOLCHAIN", TOOLCHAIN);
        if self.no_default_features {
            metadata.features(cargo_metadata::CargoOpt::NoDefaultFeatures);
        }
        if !self.features.is_empty() {
            metadata.features(cargo_metadata::CargoOpt::SomeFeatures(
                self.features.clone(),
            ));
        }
        let workspace = metadata.exec().context("failed to read Cargo workspace")?;
        let members = workspace.workspace_packages();
        let package = if let Some(name) = &self.package {
            members
                .iter()
                .copied()
                .find(|p| p.name.as_str() == name)
                .with_context(|| format!("no workspace package named `{name}`"))?
        } else if let Some(p) = members
            .iter()
            .copied()
            .find(|p| p.manifest_path.as_std_path() == manifest)
        {
            p
        } else if let [p] = members.as_slice() {
            *p
        } else {
            anyhow::bail!("select a workspace member with --package");
        };
        let binaries = package
            .targets
            .iter()
            .filter(|t| t.is_bin())
            .collect::<Vec<_>>();
        let unit = if let Some(name) = &self.test_target {
            package
                .targets
                .iter()
                .find(|t| t.is_test() && t.name == *name)
                .with_context(|| format!("no integration test `{name}` in `{}`", package.name))?
        } else if let Some(bin) = &self.bin {
            binaries
                .iter()
                .copied()
                .find(|t| &t.name == bin)
                .with_context(|| format!("no binary `{bin}` in `{}`", package.name))?
        } else if let Some(lib) = package.targets.iter().find(|t| t.is_lib() || t.is_rlib()) {
            lib
        } else if let [bin] = binaries.as_slice() {
            *bin
        } else {
            anyhow::bail!("select a binary target with --bin");
        };

        // A fresh target directory forces wrapper callbacks even when the user
        // has warm Cargo artifacts, without invalidating their normal build.
        let mut cmd = rustup("cargo");
        cmd.current_dir(root)
            .args(["check", "--quiet", "--manifest-path"])
            .arg(manifest)
            .arg("--package")
            .arg(package.name.as_str())
            .arg("--target-dir")
            .arg(dir.join("target"))
            .env("CARGO_INCREMENTAL", "0")
            .env("RUSTC", sysroot.join("bin/rustc"))
            .env("RUSTC_WRAPPER", driver)
            .env("RUSTC_WORKSPACE_WRAPPER", "")
            .env_remove("BAML_PORT_MEMCHR")
            .env_remove("BAML_PORT_BSTR")
            .env_remove("BAML_PORT_BINARY")
            .env_remove("BAML_PORT_BUILD_SCRIPT")
            .env_remove("BAML_PORT_ITEM")
            .env_remove("BAML_PORT_ARGS")
            .env("BAML_PORT_DIR", dir)
            .env("BAML_PORT_ROOT", unit.src_path.canonicalize()?)
            .env("BAML_PORT_SYSROOT", sysroot)
            .env(
                "BAML_PORT_PREFER_BUILTINS",
                if self.prefer_builtins { "1" } else { "0" },
            )
            .env("BAML_PORT_FUNCTION", target)
            .env("BAML_PORT_TESTS", if self.tests { "1" } else { "0" });
        if self.mir {
            cmd.env("BAML_PORT_MIR", "1")
                .env("BAML_PORT_MIR_SYSROOT", mir_sysroot(sysroot)?);
        } else {
            cmd.env_remove("BAML_PORT_MIR");
        }
        let mut dependencies = project::configure(&mut cmd, &workspace)?;
        if self.tests {
            // Unlike --tests this checks only the selected target's unit tests.
            cmd.args(["--profile", "test"]);
        }
        if unit.is_test() {
            cmd.arg("--test").arg(&unit.name);
        } else if unit.is_bin() {
            cmd.env("BAML_PORT_BINARY", &unit.name);
            if let Some(build) = package
                .targets
                .iter()
                .find(|target| target.is_custom_build())
            {
                cmd.env("BAML_PORT_BUILD_SCRIPT", build.src_path.canonicalize()?);
            }
            cmd.arg("--bin").arg(&unit.name);
        } else {
            cmd.arg("--lib");
        }
        if self.no_default_features {
            cmd.arg("--no-default-features");
        }
        if !self.features.is_empty() {
            cmd.arg("--features").arg(self.features.join(","));
        }
        let output = cmd.output().context("failed to run Cargo check")?;
        if let Ok(error) = fs::read_to_string(dir.join("error")) {
            anyhow::bail!("{error}");
        }
        ensure!(
            output.status.success(),
            "Cargo check failed:\n{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        if self.probe_tests {
            let report = fs::read_to_string(dir.join("probe.tsv"))
                .context("Cargo did not analyze the test target")?;
            return Ok((report, dependencies));
        }
        if dir.join("binary.rs").is_file() && self.out_dir.is_some() {
            ensure!(
                !self.features.iter().any(|f| f.contains('/')),
                "binary shims require package features; select a named package feature instead of a dependency/feature override"
            );
            dependencies.binary = Some(project::binary_manifest(dir, &workspace, package, unit)?);
        }
        if self.out_dir.is_none()
            && fs::read_dir(dir)?.any(|file| {
                file.is_ok_and(|file| file.path().extension().is_some_and(|ext| ext == "bridge"))
            })
        {
            anyhow::bail!(
                "this port requires native Rust bindings; pass --out-dir <NEW_DIRECTORY>"
            );
        }
        let source = fs::read_to_string(dir.join("output.baml")).with_context(|| {
            format!(
                "Cargo did not analyze `{}`; check target features and test settings",
                unit.name
            )
        })?;
        Ok((source, dependencies))
    }
}

impl Command for PortArgs {
    type Output = Source;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<Source>> {
        let path = cx
            .project_dir
            .clone()
            .unwrap_or_default()
            .join(&self.source);
        let path = path
            .canonicalize()
            .with_context(|| format!("cannot open {}", path.display()))?;
        let path = if path.is_dir() {
            path.join("Cargo.toml")
        } else {
            path
        };
        let cargo = path.file_name().is_some_and(|name| name == "Cargo.toml");
        let destination = self
            .out_dir
            .as_ref()
            .map(|p| cx.project_dir.clone().unwrap_or_default().join(p));
        if let Some(dest) = &destination {
            ensure!(
                !dest.try_exists()?,
                "output path already exists: {}",
                dest.display()
            );
        }
        ensure!(
            path.is_file() && (cargo || path.extension().is_some_and(|e| e == "rs")),
            "expected a directory containing Cargo.toml, Cargo.toml, or a .rs file"
        );
        ensure!(
            !cargo || self.edition.is_none(),
            "Cargo selects the edition from the manifest"
        );
        ensure!(
            cargo
                || (self.package.is_none()
                    && self.bin.is_none()
                    && self.test_target.is_none()
                    && !self.probe_tests
                    && self.features.is_empty()
                    && !self.prefer_builtins
                    && !self.no_default_features),
            "Cargo options require a manifest or project directory"
        );

        // Compile the embedded driver separately: the CLI itself never links
        // rustc_private, and the driver always matches the selected sysroot.
        let dir = tempfile::tempdir()?;
        let driver = dir
            .path()
            .join(format!("driver{}", std::env::consts::EXE_SUFFIX));
        fs::write(
            dir.path().join("builtins.rs"),
            include_str!("port/builtins.rs"),
        )?;
        fs::write(dir.path().join("driver.rs"), include_str!("port/driver.rs"))?;
        fs::write(
            dir.path().join("baml_codegen.rs"),
            baml_codegen::MODULE_SOURCE,
        )?;
        fs::write(dir.path().join("format.rs"), include_str!("port/format.rs"))?;
        fs::write(dir.path().join("emit.rs"), include_str!("port/emit.rs"))?;
        fs::write(dir.path().join("encode.rs"), include_str!("port/encode.rs"))?;
        fs::write(dir.path().join("files.rs"), include_str!("port/files.rs"))?;
        fs::write(dir.path().join("drops.rs"), include_str!("port/drops.rs"))?;
        fs::write(
            dir.path().join("dynamic.rs"),
            include_str!("port/dynamic.rs"),
        )?;
        fs::write(dir.path().join("ir.rs"), include_str!("port/ir.rs"))?;
        fs::write(dir.path().join("clone.rs"), include_str!("port/clone.rs"))?;
        fs::write(dir.path().join("time.rs"), include_str!("port/time.rs"))?;
        fs::write(
            dir.path().join("iterators.rs"),
            include_str!("port/iterators.rs"),
        )?;
        fs::write(dir.path().join("neon.rs"), include_str!("port/neon.rs"))?;
        fs::write(dir.path().join("native.rs"), include_str!("port/native.rs"))?;
        fs::write(dir.path().join("shim.rs"), include_str!("port/shim.rs"))?;
        fs::write(
            dir.path().join("patterns.rs"),
            include_str!("port/patterns.rs"),
        )?;
        fs::write(
            dir.path().join("wrapper.rs"),
            include_str!("port/wrapper.rs"),
        )?;
        fs::create_dir_all(dir.path().join("mir"))?;
        for (name, text) in [
            ("mod.rs", include_str!("port/mir/mod.rs")),
            ("body.rs", include_str!("port/mir/body.rs")),
            ("consts.rs", include_str!("port/mir/consts.rs")),
            ("leaf.rs", include_str!("port/mir/leaf.rs")),
            ("dynamic.rs", include_str!("port/mir/dynamic.rs")),
            ("repr.rs", include_str!("port/mir/repr.rs")),
            ("fmt.rs", include_str!("port/mir/fmt.rs")),
            ("sync.rs", include_str!("port/mir/sync.rs")),
            ("collections.rs", include_str!("port/mir/collections.rs")),
        ] {
            fs::write(dir.path().join("mir").join(name), text)?;
        }
        let setup =
            format!("install with `rustup toolchain install {TOOLCHAIN} --component rustc-dev`");
        let root = rustup("rustc")
            .args(["--print", "sysroot"])
            .output()
            .context("baml port requires rustup")?;
        ensure!(
            root.status.success(),
            "{setup}\n{}",
            String::from_utf8_lossy(&root.stderr)
        );
        let root = String::from_utf8(root.stdout)?;
        let sysroot = PathBuf::from(root.trim());
        let build = rustup("rustc")
            .current_dir(dir.path())
            .args(["--edition=2024", "driver.rs", "-Crpath=yes", "-L"])
            .arg(sysroot.join("lib"))
            .arg("-o")
            .arg(&driver)
            .output()?;
        ensure!(
            build.status.success(),
            "cannot build Rust driver; {setup}\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let module = self
            .test_module
            .as_ref()
            .map(|name| format!("tests:{name}"));
        let functions = if self.probe_tests {
            "probe:".to_string()
        } else if self.test_case.is_empty() {
            self.function.join(",")
        } else {
            format!("cases:{}", self.test_case.join(","))
        };
        let target = if functions.is_empty() {
            module.as_deref().unwrap_or("*")
        } else {
            functions.as_str()
        };
        let (source, dependencies) = if cargo {
            self.cargo_source(&path, dir.path(), &driver, &sysroot, target)?
        } else {
            let path = path.to_str().context("non-UTF-8 Rust source path")?;
            let output = rustup(driver.to_str().context("non-UTF-8 driver path")?)
                .arg(target)
                .arg("--sysroot")
                .arg(if self.mir {
                    mir_sysroot(&sysroot)?
                } else {
                    sysroot
                })
                .arg("--edition")
                .arg(self.edition.as_deref().unwrap_or("2021"))
                .args(self.tests.then_some("--test"))
                .arg(path)
                .envs(self.mir.then_some(("BAML_PORT_MIR", "1")))
                .output()?;
            ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            (
                String::from_utf8(output.stdout)?,
                project::Dependencies::default(),
            )
        };
        if self.probe_tests {
            return Ok(Outcome::ok(Source(source)));
        }
        let formatted = files::split(&source)
            .into_iter()
            .map(|(path, text)| {
                let text = baml_fmt::format(&text, &Default::default()).map_err(|e| {
                    anyhow::anyhow!("invalid generated BAML in {}: {e:?}", path.display())
                })?;
                Ok((path, text))
            })
            .collect::<Result<Vec<_>>>()?;
        if let Some(dest) = destination {
            project::write(&dest, dir.path(), &formatted, dependencies)?;
            return Ok(Outcome::ok(Source(format!("{}\n", dest.display()))));
        }
        let (mut db, package) = crate::project_load::workspace_db(dir.path());
        for (path, text) in &formatted {
            db.add_or_update_file_in(package, &dir.path().join(path), text);
        }
        let diagnostics = ProjectDiagnostics::collect(&db);
        if let Err(refused) = CheckedWorld::check(&diagnostics, package) {
            anyhow::bail!(
                "generated BAML failed type checking:\n{}",
                crate::check_command::render_project_diagnostics(&db, refused.errors())
            );
        }
        let joined = formatted.into_iter().map(|(_, text)| text).collect();
        Ok(Outcome::new(Source(joined), ExitCode::Success))
    }
}

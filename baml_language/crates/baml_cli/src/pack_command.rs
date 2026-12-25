// `baml pack` — compile one or more BAML functions into a single
// self-contained executable.
//
// Target resolution mirrors `baml run`'s shape minus two things:
//   - `-e` is not packageable (no persistent target to bake in).
//   - `[scripts]` are not packageable — scripts are a dev-time dispatch
//     mechanism, not an entry-point concept.
//
// Targets are picked via repeatable `-f/--function` flags. With multiple
// `-f` the packed binary becomes a multi-subcommand CLI (`./cli foo …`,
// `./cli bar …`); with a single `-f` it's the same shape with one
// subcommand. A bare positional `<TARGET>` runs a single function as the
// binary's only entry point (no subcommand layer).
//
// Standalone single-file sources are loaded via `--file <PATH>`, which
// is mutually exclusive with `--project-dir <DIR>`. Without either, the project
// at the current directory is loaded.
//
// The output is the host binary (baml-pack-host) with a `PackEnvelope`
// (borsh-serialized) appended in an OS-native section. At runtime the
// host extracts the envelope, initializes the engine, and invokes the
// baked-in target with an auto-CLI parser driven by its signature.

#![allow(clippy::print_stderr)]

use std::{
    collections::HashMap,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::{FuncId, FuncKey, mir::MirFunctionKind};
use baml_db::{ProjectDatabase, ProjectDiagnostics, SourceRoot};
use baml_exec::{PACK_SECTION_NAME, PackEnvelope, validate_help_param, validate_help_param_names};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use bex_engine::BexEngine;
use clap::Args;
use serde::Serialize;
use sys_native::SysOpsExt;

use crate::{
    commands::release_version,
    native_build::{NativeBuildConfig, NativeBuildProfile},
    output::{Command, CommandContext, Outcome, Report, Style},
    project_load::{Scope, validate_file_project_flags},
    reporter::Reporter,
    rust::RustOptions,
};

/// Shared `--native` build/linking flags flattened into `pack`, `run`, and `test`.
///
/// `--native` stays on each command struct so each command preserves its own
/// help wording and `Build options` ordering.
#[derive(Args, Clone, Debug, Default)]
pub struct NativeBuildFlags {
    #[command(flatten)]
    pub rust: RustOptions,

    /// Path to prebuilt `libbex2_runtime.a` (or `bex2_runtime.lib`) for
    /// `--native` linking.
    #[arg(long, value_name = "PATH", hide = true)]
    pub runtime_lib: Option<PathBuf>,

    /// Directory containing prebuilt native stdlib static archives
    /// (`libstd_*.a` / `std_*.lib`) for `--native` linking.
    #[arg(long, value_name = "DIR", hide = true)]
    pub std_lib_dir: Option<PathBuf>,
}

impl NativeBuildFlags {
    /// Reject native/wasm build flags when none of `--native`, `--wasm`, or `--recipe` is enabled.
    pub(crate) fn validate(&self, enabled: bool) -> Result<()> {
        self.rust
            .require("`--native`, `--wasm`, or `--recipe`", enabled)?;
        if !enabled {
            if self.runtime_lib.is_some() {
                crate::usage_bail!(
                    "`--runtime-lib` can only be used with `--native`, `--wasm`, or `--recipe`."
                );
            }
            if self.std_lib_dir.is_some() {
                crate::usage_bail!(
                    "`--std-lib-dir` can only be used with `--native`, `--wasm`, or `--recipe`."
                );
            }
        }
        Ok(())
    }

    pub(crate) fn build_config<'a>(
        &'a self,
        target_triple: &'a str,
        profile: NativeBuildProfile,
        reporter: &'a Reporter,
    ) -> NativeBuildConfig<'a> {
        NativeBuildConfig {
            target_triple,
            profile,
            opt_level: crate::project_session::CLI_OPT_LEVEL,
            runtime_lib: self.runtime_lib.as_deref(),
            std_lib_dir: self.std_lib_dir.as_deref(),
            rust: self.rust,
            reporter,
        }
    }
}

/// A freshly compiled temporary native executable cleaned up on drop.
pub(crate) struct TempNativeExe {
    _temp_dir: tempfile::TempDir,
    pub(crate) path: PathBuf,
}

/// Load either a standalone `--file` or a project at `project_dir`, exclude
/// tests, run diagnostic checks, and invoke `compile` with the checked world.
pub(crate) fn load_checked_world<T>(
    file: Option<&Path>,
    project_dir: Option<&Path>,
    error_context: &str,
    compile: impl FnOnce(&baml_db::CheckedWorld<'_>) -> Result<T>,
) -> Result<(ProjectDatabase, SourceRoot, T, bool)> {
    let (mut db, package, needs_format_hint) = if let Some(file) = file {
        let standalone = crate::run_command::load_standalone_source(file)?;
        (
            standalone.db,
            standalone.package,
            standalone.needs_format_hint,
        )
    } else {
        let session =
            crate::project_session::ProjectSession::open(project_dir, None, "baml build")?;
        if session.is_empty() {
            anyhow::bail!("no `.baml` files found in {}", session.root().display());
        }
        let needs_format_hint = session.needs_format_hint();
        (session.db, session.package, needs_format_hint)
    };
    db.exclude_tests(package);
    let output = {
        let diagnostics = ProjectDiagnostics::collect(&db);
        let world = crate::check_command::checked_world(&diagnostics, package, error_context)?;
        compile(&world)?
    };
    Ok((db, package, output, needs_format_hint))
}

/// Load and lower a standalone `--file` or project to [`LinkedMirProgram`].
pub(crate) fn load_linked_mir(
    file: Option<&Path>,
    project_dir: Option<&Path>,
    error_context: &str,
) -> Result<(ProjectDatabase, SourceRoot, LinkedMirProgram, bool)> {
    load_checked_world(file, project_dir, error_context, |world| {
        world
            .compile_linked_mir(crate::project_session::CLI_OPT_LEVEL)
            .map_err(|e| anyhow!("compilation failed: {e}"))
    })
}

/// Load and link a standalone `--file` or project to an unoptimized (`O0`)
/// [`LinkedMirProgram`], so the caller can determine [`baml_cranelift::CompileRoots`]
/// and optimize only the reachable closure via [`crate::native_build::optimize_for_roots`].
pub(crate) fn load_linked_mir_unoptimized(
    file: Option<&Path>,
    project_dir: Option<&Path>,
    error_context: &str,
) -> Result<(ProjectDatabase, SourceRoot, LinkedMirProgram, bool)> {
    load_checked_world(file, project_dir, error_context, |world| {
        world
            .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
            .map_err(|e| anyhow!("compilation failed: {e}"))
    })
}

/// Compile a temporary host-native executable (`Dev` profile) for `run --native`
/// or `test --native`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_temp_native_exe(
    prefix: &str,
    bin_stem: &str,
    db: &ProjectDatabase,
    package: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &baml_cranelift::CompileRoots,
    pack_mode: &baml_cranelift::PackMode,
    native_flags: &NativeBuildFlags,
    opt_level: baml_bcu::mir::OptLevel,
    reporter: &Reporter,
) -> Result<TempNativeExe> {
    let temp_dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .context("failed to create temporary directory for native build")?;
    let target_triple = crate::native_link::host_target_triple();
    let bin_name = if crate::native_link::is_windows_msvc(&target_triple) {
        format!("{bin_stem}.exe")
    } else {
        bin_stem.to_string()
    };
    let exe_path = temp_dir.path().join(bin_name);
    let mut config = native_flags.build_config(&target_triple, NativeBuildProfile::Dev, reporter);
    config.opt_level = opt_level;
    crate::native_build::build_native_artifact(
        db,
        package,
        linked,
        roots,
        Some(pack_mode),
        &exe_path,
        crate::native_link::NativeOutputKind::Executable,
        &config,
    )?;
    Ok(TempNativeExe {
        _temp_dir: temp_dir,
        path: exe_path,
    })
}

/// Build one or more BAML targets as a standalone executable, WebAssembly
/// module, or deployment recipe bundle.
///
/// A positional target produces a single-entry artifact. One or more
/// `--function` flags produce an artifact whose generated CLI has one
/// subcommand per function. Pass `--recipe cloudflare-workers` to emit a
/// Cloudflare Workers bundle (`<stem>.wasm`, `index.mjs`, `worker.mjs`,
/// `wrangler.jsonc`).
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Build one function:
    baml build main

  Choose the output path:
    baml build main --output ./my-tool

  Build multiple functions as subcommands:
    baml build --function Extract --function Classify --output ./baml-tools

  Build a function from a standalone file:
    baml build --file script.baml main

  Build a raw WebAssembly binary:
    baml build --target wasm32-unknown-unknown --output ./app.wasm

  Build a Cloudflare Workers bundle:
    baml build --recipe cloudflare-workers --output ./worker")]
pub struct PackArgs {
    #[command(flatten)]
    pub telemetry: crate::embed_telemetry::EmbedTelemetryArgs,
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    #[command(flatten)]
    pub package: crate::project_load::PackageArg,

    /// Function to package as the executable's only entry point.
    ///
    /// Defaults to `main` when the project or file has one. Mutually exclusive
    /// with `--function`.
    #[arg(value_name = "FUNCTION")]
    pub target: Option<String>,

    /// Add a function as a generated executable subcommand. Repeatable.
    ///
    /// Even one `--function` creates a subcommand. Use a positional `<TARGET>`
    /// to produce an executable with no subcommand layer.
    #[arg(
        short = 'f',
        long = "function",
        value_name = "NAME",
        help_heading = "Target options"
    )]
    pub functions: Vec<String>,

    /// Load one standalone source file instead of discovering a project.
    ///
    /// Mutually exclusive with `--project-dir`.
    #[arg(long, value_name = "PATH", help_heading = "Project options")]
    pub file: Option<PathBuf>,

    /// Path for the packaged executable.
    ///
    /// Defaults to `[package].name`, the project directory name, or the source
    /// file stem, depending on the project mode.
    #[arg(short, long, help_heading = "Build options")]
    pub output: Option<PathBuf>,

    /// Target triple for the packaged executable.
    ///
    /// Defaults to the host platform. Cross-compilation downloads the matching
    /// pack host from the BAML release artifacts.
    #[arg(long = "target", value_name = "TRIPLE", help_heading = "Build options")]
    pub target_triple: Option<String>,

    /// Use this explicitly built pack host instead of downloading one. The
    /// caller must supply a host built from the same source for `--target`.
    #[arg(long, value_name = "PATH", help_heading = "Build options")]
    pub host_binary: Option<PathBuf>,

    /// Compile directly to a standalone native executable via Cranelift (AOT).
    /// This is the default backend when neither `--vm`, `--wasm`, nor `--recipe` is passed.
    #[arg(long, help_heading = "Build options")]
    pub native: bool,

    /// Embed the BAML VM pack host instead of compiling natively via Cranelift.
    #[arg(long, help_heading = "Build options")]
    pub vm: bool,

    /// Compile directly to WebAssembly (`.wasm` + `.mjs` + `.d.mts`) via
    /// `baml_wasm` and `baml-lld`.
    #[arg(long, help_heading = "Build options")]
    pub wasm: bool,

    /// Embed gzip-compressed `.wasm` inside a single self-contained `.mjs`
    /// bundle (requires `--wasm`).
    #[arg(long, help_heading = "Build options")]
    pub wasm_embed: bool,

    /// Build using a named deployment recipe (implies `--wasm` for WebAssembly
    /// recipes such as `cloudflare-workers`).
    #[arg(
        long,
        value_enum,
        value_name = "RECIPE",
        hide_possible_values = true,
        help = "Build using a named deployment recipe [possible values: cloudflare-workers, node-wasm]",
        help_heading = "Build options"
    )]
    pub recipe: Option<crate::recipe::Recipe>,

    /// Optimize the linked `.wasm` binary with `wasm-opt -Os` (requires `--wasm`
    /// or a WebAssembly `--recipe`).
    #[arg(long, help_heading = "Build options")]
    pub wasm_opt: bool,

    /// Build a shared library (`.so`, `.dylib`, or `.dll`) instead of an
    /// executable (requires `--native`, needs no `main` entrypoint).
    #[arg(long, help_heading = "Build options")]
    pub shared: bool,

    /// Path to prebuilt `libbex2_boundary.a` (or `bex2_boundary.lib`, built
    /// with `--features library`) for `--shared` linking.
    #[arg(long, value_name = "PATH", hide = true)]
    pub boundary_lib: Option<PathBuf>,

    /// Additional non-root packages/prefixes to export from a `--shared`
    /// library (`none`, `all`, or a comma-separated list of qualified-name
    /// prefixes; defaults to `baml.spawn.CancelToken`).
    #[arg(long, value_name = "SPEC", help_heading = "Build options")]
    pub export_packages: Option<String>,

    #[command(flatten)]
    pub native_flags: NativeBuildFlags,

    /// The global `--project-dir`, set by [`Command::run`].
    #[arg(skip)]
    pub project_dir: Option<PathBuf>,

    #[arg(short = 'e', long = "expression", value_name = "EXPR", hide = true)]
    pub expression: Option<String>,
}

/// Structured output emitted by `baml pack` under `--output-format json`.
///
/// In `text` mode, `pack` reports status solely via `stderr` (`Reporter`), so
/// [`Report::text`] is a no-op.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum PackReport {
    Silent,
    Artifact {
        artifact_path: PathBuf,
        kind: &'static str,
        target: String,
        backend: &'static str,
        size_bytes: u64,
    },
}

impl Report for PackReport {
    fn is_silent(&self) -> bool {
        matches!(self, Self::Silent)
    }

    fn text(&self, _out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        Ok(())
    }
}

/// One resolved entry point baked into a packed binary.
#[derive(Debug, Clone)]
struct ResolvedPackTarget {
    qualified_name: String,
    /// Display name (qualified, `user.` prefix stripped).
    display_name: String,
    /// CLI subcommand name (last `.`-segment of `display_name`).
    subcommand_name: String,
}

/// One resolved entry point for `baml pack --native` / `baml run --native`,
/// resolved directly from [`LinkedMirProgram`] without instantiating [`BexEngine`].
#[derive(Debug, Clone)]
pub(crate) struct ResolvedNativeTarget {
    pub(crate) func_id: FuncId,
    pub(crate) qualified_name: String,
    pub(crate) display_name: String,
    pub(crate) subcommand_name: String,
    pub(crate) is_root_pkg: bool,
}

impl Command for PackArgs {
    type Output = PackReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<PackReport>> {
        let mut args = self.clone();
        args.project_dir.clone_from(&cx.project_dir);
        args.validate_flags()?;
        if args.file.is_none() {
            args.project_dir = crate::project_load::one_project_dir(
                args.project_dir.as_deref(),
                args.package.package.as_deref(),
                "baml build",
            )?;
        }
        args.run_with_reporter(&Reporter::new())
    }
}

/// Resolved compilation backend for `baml build`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildBackend {
    Native,
    Vm,
    Wasm,
    /// Raw `.wasm` binary only (`baml build --target wasm32-unknown-unknown`),
    /// without JS loader or `.d.mts` companions.
    WasmRaw,
    Recipe(crate::recipe::Recipe),
}

impl PackArgs {
    fn resolve_backend(&self) -> Result<BuildBackend> {
        let target_is_wasm =
            self.target_triple.as_deref() == Some(crate::native_link::WASM_TARGET_TRIPLE);
        if self.native && self.vm {
            crate::usage_bail!("`--native` and `--vm` are mutually exclusive.");
        }
        if self.native && self.wasm {
            crate::usage_bail!("`--native` and `--wasm` are mutually exclusive.");
        }
        if self.native && self.recipe.is_some() {
            crate::usage_bail!("`--native` and `--recipe` are mutually exclusive.");
        }
        if self.native && target_is_wasm {
            crate::usage_bail!(
                "`--native` cannot be combined with `--target {}`; omit `--native` to build a \
                 raw `.wasm` binary.",
                crate::native_link::WASM_TARGET_TRIPLE
            );
        }
        if self.vm && self.wasm {
            crate::usage_bail!("`--vm` and `--wasm` are mutually exclusive.");
        }
        if self.vm && self.recipe.is_some() {
            crate::usage_bail!("`--vm` and `--recipe` are mutually exclusive.");
        }
        if self.vm && target_is_wasm {
            crate::usage_bail!(
                "`--vm` cannot be combined with `--target {}`.",
                crate::native_link::WASM_TARGET_TRIPLE
            );
        }
        if let Some(recipe) = self.recipe {
            if let Some(triple) = self.target_triple.as_deref()
                && triple != crate::native_link::WASM_TARGET_TRIPLE
            {
                crate::usage_bail!(
                    "`--recipe {recipe}` only supports `--target {}`, got `{triple}`.",
                    crate::native_link::WASM_TARGET_TRIPLE
                );
            }
            Ok(BuildBackend::Recipe(recipe))
        } else if self.wasm {
            if let Some(triple) = self.target_triple.as_deref()
                && triple != crate::native_link::WASM_TARGET_TRIPLE
            {
                crate::usage_bail!(
                    "`--wasm` only supports `--target {}`, got `{triple}`.",
                    crate::native_link::WASM_TARGET_TRIPLE
                );
            }
            Ok(BuildBackend::Wasm)
        } else if target_is_wasm {
            Ok(BuildBackend::WasmRaw)
        } else if self.vm {
            Ok(BuildBackend::Vm)
        } else {
            Ok(BuildBackend::Native)
        }
    }

    fn warn_ignored_vm_gc_settings(&self, backend: BuildBackend, reporter: &Reporter) {
        let backend_label = match backend {
            BuildBackend::Vm => return,
            BuildBackend::Native => "native builds",
            BuildBackend::Wasm => "`baml build --wasm`",
            BuildBackend::WasmRaw => "`baml build --target wasm32-unknown-unknown`",
            BuildBackend::Recipe(_) => "`baml build --recipe`",
        };
        let Ok(manifest) = self.artifact_manifest() else {
            return;
        };
        if let Some(build) = manifest.get("build").and_then(toml::Value::as_table) {
            if let Some(gc) = build.get("gc").and_then(toml::Value::as_table) {
                for key in ["growth", "min_growth"] {
                    if gc.contains_key(key) {
                        reporter.warning(format!(
                            "`[build.gc].{key}` is only used by the VM backend and is ignored by {backend_label}; run `baml build --vm` to bake VM GC settings."
                        ));
                    }
                }
            }
            if let Some(names) = build.get("env_var_names").and_then(toml::Value::as_table) {
                for key in ["BAML_GC_GROWTH", "BAML_GC_MIN_GROWTH"] {
                    if names.contains_key(key) {
                        reporter.warning(format!(
                            "`[build.env_var_names].{key}` is only used by the VM backend and is ignored by {backend_label}; run `baml build --vm` to bake VM GC settings."
                        ));
                    }
                }
            }
        }
        if let Some(pack) = manifest.get("pack").and_then(toml::Value::as_table) {
            if let Some(gc) = pack.get("gc").and_then(toml::Value::as_table) {
                for key in ["growth", "min_growth"] {
                    if gc.contains_key(key) {
                        reporter.warning(format!(
                            "legacy `[pack.gc].{key}` is ignored by {backend_label}; move it to `[build.gc].{key}` and run `baml build --vm` to bake VM GC settings."
                        ));
                    }
                }
            }
            if let Some(names) = pack.get("env_var_names").and_then(toml::Value::as_table) {
                for key in ["BAML_GC_GROWTH", "BAML_GC_MIN_GROWTH"] {
                    if names.contains_key(key) {
                        reporter.warning(format!(
                            "legacy `[pack.env_var_names].{key}` is ignored by {backend_label}; move it to `[build.env_var_names].{key}` and run `baml build --vm` to bake VM GC settings."
                        ));
                    }
                }
            }
        }
    }

    fn run_with_reporter(&self, reporter: &Reporter) -> Result<Outcome<PackReport>> {
        let backend = self.validate_flags()?;
        self.warn_ignored_vm_gc_settings(backend, reporter);
        match backend {
            BuildBackend::Recipe(recipe) => return self.run_recipe(recipe, reporter),
            BuildBackend::Native => return self.run_native(reporter),
            BuildBackend::Wasm => return self.run_wasm(reporter),
            BuildBackend::WasmRaw => return self.run_wasm_raw(reporter),
            BuildBackend::Vm => {}
        }
        let manifest = self.artifact_manifest()?;
        let mut telemetry = btel_settings::artifact::ArtifactTelemetry::from_manifest(
            &manifest,
            btel_settings::artifact::ArtifactKind::Pack,
        )?;
        self.telemetry.apply(
            &mut telemetry,
            &manifest,
            btel_settings::artifact::ArtifactKind::Pack,
        )?;
        let gc = baml_exec::PackGc::from_manifest(&manifest)?;
        let log = baml_exec::PackLog::from_manifest(&manifest)?;

        let (db, root, mut program, needs_format_hint) = load_checked_world(
            self.file.as_deref(),
            self.project_dir.as_deref(),
            "cannot pack: compilation errors found",
            |world| {
                world
                    .compile(crate::project_session::CLI_OPT_LEVEL)
                    .map_err(|e| anyhow!("compilation failed: {e}"))
            },
        )?;
        // The build registers before the artifact is written, so the
        // artifact carries the build to every process that runs it.
        crate::build_record::register(
            &db,
            root,
            &mut program,
            btel_types::BuildOrigin::Pack,
            &telemetry,
            db.root_directory(root),
        );
        // Mirror `baml run`'s format advisory: if any source file
        // round-trips through `baml fmt` differently, surface a
        // non-fatal warning so users learn to keep packaged
        // projects formatted. Pack is a release-shaped operation,
        // so a clean tree matters at least as much as for run.
        if needs_format_hint {
            reporter.warning(crate::run_command::FORMAT_HINT);
        }

        // Signature info for target resolution / reserved `help` check. This
        // engine never runs a target, so the packer's own `BAML_GC_*` must
        // neither fail the pack nor matter: it uses the default policy.
        let engine = BexEngine::new_with_config(
            program.clone(),
            Arc::new(sys_native::SysOps::native()),
            vec![],
            bex_engine::EngineConfig {
                gc: bex_engine::GcConfig::fixed(bex_engine::gc_settings::GcSettings::default()),
                ..Default::default()
            },
        )
        .map_err(|e| anyhow!("failed to initialize engine for resolution: {e:?}"))?;

        let (mode, targets) = self.resolve_targets(&engine)?;
        for t in &targets {
            validate_help_param(&engine, &t.qualified_name)?;
        }

        let envelope = PackEnvelope {
            program,
            mode: mode.clone(),
            targets: targets
                .iter()
                .map(|t| baml_exec::TargetEntry {
                    qualified_name: t.qualified_name.clone(),
                    display_name: t.display_name.clone(),
                    subcommand_name: t.subcommand_name.clone(),
                })
                .collect(),
            telemetry,
            gc,
            log,
        };

        let serialized =
            baml_artifact::encode(baml_artifact::ArtifactKind::PackedProgram, &envelope)
                .map_err(|e| anyhow!("failed to serialize pack envelope: {e}"))?;

        drop(db);
        let label = format_target_label(&targets, |t| (&t.display_name, &t.subcommand_name));
        reporter.spin("Packaging", &label);
        let target_triple = self.resolved_target_triple()?;
        let basename = self.resolve_output_basename()?;
        let output_path = self
            .output
            .clone()
            .unwrap_or_else(|| default_output_path(&basename, target_triple));

        let host_bytes = read_host_binary(target_triple, self.host_binary.as_deref(), reporter)?;
        let mut output_file = std::fs::File::create(&output_path)
            .with_context(|| format!("failed to create {}", output_path.display()))?;
        write_executable(&host_bytes, &serialized, &mut output_file, target_triple)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&output_path, std::fs::Permissions::from_mode(0o755))
                .with_context(|| {
                    format!("failed to set permissions on {}", output_path.display())
                })?;
        }

        // Cargo's `Finished` is `<artifact-or-profile> [metadata]
        // in <elapsed>`. Mirror that: the artifact location is the
        // primary fact, with target name + triple in brackets so
        // the user can see what was packed and for which platform
        // without parsing an ambiguous arrow.
        reporter.finish(
            "Finished",
            format!("{} [{label}, {}]", output_path.display(), target_triple),
        );
        let size_bytes = std::fs::metadata(&output_path)
            .map(|m| m.len())
            .unwrap_or(0);
        Ok(Outcome::ok(PackReport::Artifact {
            artifact_path: output_path,
            kind: "executable",
            target: target_triple.to_string(),
            backend: "vm",
            size_bytes,
        }))
    }

    /// Native AOT packaging pipeline: `LinkedMirProgram` -> `baml_cranelift` ->
    /// link `.o` + the Rust of its packages + `libbex2_runtime.a` ->
    /// standalone executable.
    fn run_native(&self, reporter: &Reporter) -> Result<Outcome<PackReport>> {
        let (db, package, mut linked, needs_format_hint) = load_linked_mir_unoptimized(
            self.file.as_deref(),
            self.project_dir.as_deref(),
            "cannot pack: compilation errors found",
        )?;
        if needs_format_hint {
            reporter.warning(crate::run_command::FORMAT_HINT);
        }

        let target_triple_owned = self.resolved_native_target_triple()?;
        let target_triple = target_triple_owned.as_str();
        let basename = self.resolve_output_basename()?;

        let config =
            self.native_flags
                .build_config(target_triple, NativeBuildProfile::Release, reporter);

        if self.shared {
            let selected_roots: Option<Vec<baml_bcu::FuncId>> =
                if self.target.is_some() || !self.functions.is_empty() {
                    let (_, targets) = self.resolve_native_targets(&linked)?;
                    Some(targets.into_iter().map(|t| t.func_id).collect())
                } else {
                    None
                };
            let plan = crate::boundary_manifest::plan_exports_for_targets(
                &linked,
                self.export_packages.as_deref(),
                selected_roots.as_deref(),
            );
            let manifest = crate::boundary_manifest::manifest_json(&linked, &plan);
            let roots = baml_cranelift::CompileRoots {
                funcs: plan.funcs.iter().map(|(f, _)| *f).collect(),
                types: plan.types.clone(),
                globals: Vec::new(),
            };
            let output_path = self
                .output
                .clone()
                .unwrap_or_else(|| default_shared_output_path(&basename, target_triple));
            crate::native_build::optimize_for_roots(
                &mut linked,
                &roots,
                crate::project_session::CLI_OPT_LEVEL,
            );
            reporter.spin("Packaging", &basename);
            let size_bytes = crate::native_build::build_native_boundary_shared_library(
                &db,
                package,
                &linked,
                &roots,
                &manifest,
                self.boundary_lib.as_deref(),
                &output_path,
                &config,
            )?;
            reporter.finish(
                "Finished",
                format!(
                    "{} [{basename}, {target_triple}, native, shared]",
                    output_path.display(),
                ),
            );
            return Ok(Outcome::ok(PackReport::Artifact {
                artifact_path: output_path,
                kind: "shared-library",
                target: target_triple.to_string(),
                backend: "native",
                size_bytes,
            }));
        }

        let (pack_mode, targets) = self.resolve_native_targets(&linked)?;
        validate_native_help_params(&linked, &targets)?;
        let label = format_target_label(&targets, |t| (&t.display_name, &t.subcommand_name));
        let output_path = self
            .output
            .clone()
            .unwrap_or_else(|| default_output_path(&basename, target_triple));
        let roots = baml_cranelift::CompileRoots {
            funcs: targets.iter().map(|t| t.func_id).collect(),
            types: Vec::new(),
            globals: Vec::new(),
        };
        crate::native_build::optimize_for_roots(
            &mut linked,
            &roots,
            crate::project_session::CLI_OPT_LEVEL,
        );

        reporter.spin("Packaging", &label);

        let size_bytes = crate::native_build::build_native_artifact(
            &db,
            package,
            &linked,
            &roots,
            Some(&pack_mode),
            &output_path,
            crate::native_link::NativeOutputKind::Executable,
            &config,
        )?;
        reporter.finish(
            "Finished",
            format!(
                "{} [{label}, {target_triple}, native]",
                output_path.display()
            ),
        );
        Ok(Outcome::ok(PackReport::Artifact {
            artifact_path: output_path,
            kind: "executable",
            target: target_triple.to_string(),
            backend: "native",
            size_bytes,
        }))
    }

    /// WebAssembly packaging pipeline: `LinkedMirProgram` -> `baml_wasm` `.o`
    /// -> `baml-lld -flavor wasm --gc-sections` (+ optional BEP-092 user crate
    /// umbrella on `wasm32-unknown-unknown`) -> `.wasm` + `.mjs` + `.d.mts`.
    fn run_wasm(&self, reporter: &Reporter) -> Result<Outcome<PackReport>> {
        let (db, package, mut linked, needs_format_hint) = load_linked_mir_unoptimized(
            self.file.as_deref(),
            self.project_dir.as_deref(),
            "cannot pack: compilation errors found",
        )?;
        if needs_format_hint {
            reporter.warning(crate::run_command::FORMAT_HINT);
        }

        let basename = self.resolve_output_basename()?;
        let (pack_mode, targets) = self.resolve_native_targets(&linked)?;
        validate_native_help_params(&linked, &targets)?;
        let label = format_target_label(&targets, |t| (&t.display_name, &t.subcommand_name));
        let output_base = self
            .output
            .clone()
            .unwrap_or_else(|| PathBuf::from(&basename));
        let roots = baml_cranelift::CompileRoots {
            funcs: targets.iter().map(|t| t.func_id).collect(),
            types: Vec::new(),
            globals: Vec::new(),
        };
        crate::native_build::optimize_for_roots(
            &mut linked,
            &roots,
            crate::project_session::CLI_OPT_LEVEL,
        );

        reporter.spin("Packaging", format!("{label} (wasm)"));
        let crate::wasm_build::WasmPackOutcome {
            entrypoint_mjs,
            wasm_path,
            compiler_wasm_path,
            dts_path,
            size_bytes,
        } = crate::wasm_build::pack_wasm_artifacts(
            &db,
            package,
            &linked,
            &roots,
            Some(&pack_mode),
            &output_base,
            &basename,
            self.wasm_embed,
            self.wasm_opt,
            &self.native_flags,
            reporter,
        )?;
        let detail = if let Some(wp) = wasm_path {
            let mut companions = vec![
                wp.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ];
            if let Some(cp) = compiler_wasm_path {
                companions.push(
                    cp.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            companions.push(
                dts_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            );
            format!(
                "{} (+ {}) [{label}, wasm32]",
                entrypoint_mjs.display(),
                companions.join(", "),
            )
        } else {
            format!(
                "{} (embedded gzip, + {}) [{label}, wasm32]",
                entrypoint_mjs.display(),
                dts_path.file_name().unwrap_or_default().to_string_lossy(),
            )
        };
        reporter.finish("Finished", detail);
        Ok(Outcome::ok(PackReport::Artifact {
            artifact_path: entrypoint_mjs,
            kind: "wasm",
            target: crate::native_link::WASM_TARGET_TRIPLE.to_string(),
            backend: "wasm",
            size_bytes,
        }))
    }

    /// Raw WebAssembly binary pipeline (`baml build --target wasm32-unknown-unknown`):
    /// emits only the linked `.wasm` binary with no JS loader or `.d.mts`.
    fn run_wasm_raw(&self, reporter: &Reporter) -> Result<Outcome<PackReport>> {
        let (db, package, mut linked, needs_format_hint) = load_linked_mir_unoptimized(
            self.file.as_deref(),
            self.project_dir.as_deref(),
            "cannot build: compilation errors found",
        )?;
        if needs_format_hint {
            reporter.warning(crate::run_command::FORMAT_HINT);
        }

        let basename = self.resolve_output_basename()?;
        let (pack_mode, targets) = self.resolve_native_targets(&linked)?;
        validate_native_help_params(&linked, &targets)?;
        let label = format_target_label(&targets, |t| (&t.display_name, &t.subcommand_name));
        let output_path = self
            .output
            .clone()
            .unwrap_or_else(|| PathBuf::from(format!("{basename}.wasm")));
        let roots = baml_cranelift::CompileRoots {
            funcs: targets.iter().map(|t| t.func_id).collect(),
            types: Vec::new(),
            globals: Vec::new(),
        };
        crate::native_build::optimize_for_roots(
            &mut linked,
            &roots,
            crate::project_session::CLI_OPT_LEVEL,
        );

        reporter.spin("Building", format!("{label} (wasm32-unknown-unknown)"));
        let crate::wasm_build::RawWasmPackOutcome {
            wasm_path,
            size_bytes,
        } = crate::wasm_build::pack_raw_wasm(
            &db,
            package,
            &linked,
            &roots,
            Some(&pack_mode),
            &output_path,
            self.wasm_opt,
            &self.native_flags,
            reporter,
        )?;
        reporter.finish(
            "Finished",
            format!("{} [{label}, wasm32-unknown-unknown]", wasm_path.display()),
        );
        Ok(Outcome::ok(PackReport::Artifact {
            artifact_path: wasm_path,
            kind: "wasm",
            target: crate::native_link::WASM_TARGET_TRIPLE.to_string(),
            backend: "wasm",
            size_bytes,
        }))
    }

    /// Recipe build pipeline (e.g. `baml build --recipe cloudflare-workers`).
    fn run_recipe(
        &self,
        recipe: crate::recipe::Recipe,
        reporter: &Reporter,
    ) -> Result<Outcome<PackReport>> {
        let (db, package, mut linked, needs_format_hint) = load_linked_mir_unoptimized(
            self.file.as_deref(),
            self.project_dir.as_deref(),
            "cannot build: compilation errors found",
        )?;
        if needs_format_hint {
            reporter.warning(crate::run_command::FORMAT_HINT);
        }

        let basename = self.resolve_output_basename()?;
        let roots = crate::recipe::collect_recipe_roots(
            &linked,
            recipe,
            self.target.as_deref(),
            &self.functions,
        )?;
        crate::native_build::optimize_for_roots(
            &mut linked,
            &roots,
            crate::project_session::CLI_OPT_LEVEL,
        );
        let dest_dir = self
            .output
            .clone()
            .unwrap_or_else(|| PathBuf::from(recipe.default_destination()));

        match recipe {
            crate::recipe::Recipe::CloudflareWorkers => {
                reporter.spin("Building", format!("{basename} ({recipe})"));
                let crate::recipe::RecipeBuildOutcome {
                    dest_dir,
                    entrypoint,
                    wasm_path,
                    size_bytes,
                    ..
                } = crate::recipe::build_cloudflare_workers_recipe(
                    &db,
                    package,
                    &linked,
                    &roots,
                    &dest_dir,
                    &basename,
                    self.target.as_deref(),
                    NativeBuildProfile::Release,
                    None,
                    self.wasm_opt,
                    &self.native_flags,
                    reporter,
                )?;
                reporter.finish(
                    "Finished",
                    format!(
                        "{} (+ {}) [{recipe}, wasm32]",
                        dest_dir.display(),
                        wasm_path.file_name().unwrap_or_default().to_string_lossy(),
                    ),
                );
                Ok(Outcome::ok(PackReport::Artifact {
                    artifact_path: entrypoint,
                    kind: "cloudflare-workers",
                    target: crate::native_link::WASM_TARGET_TRIPLE.to_string(),
                    backend: "wasm",
                    size_bytes,
                }))
            }
            crate::recipe::Recipe::NodeWasm => {
                let output_base = if dest_dir.extension().is_some_and(|e| e == "mjs") {
                    dest_dir.clone()
                } else {
                    std::fs::create_dir_all(&dest_dir).with_context(|| {
                        format!("failed to create output directory {}", dest_dir.display())
                    })?;
                    dest_dir.join(&basename)
                };
                let pack_mode = if self.target.is_some() || !self.functions.is_empty() {
                    resolve_native_targets(&linked, self.target.as_deref(), &self.functions)?.0
                } else {
                    let callables = collect_native_callables(&linked);
                    let specs: Vec<_> = roots
                        .funcs
                        .iter()
                        .filter_map(|fid| callables.iter().find(|c| c.func_id == *fid))
                        .map(|c| baml_cranelift::PackTargetSpec {
                            subcommand_name: c.subcommand_name.clone(),
                            display_name: c.display_name.clone(),
                            func: c.func_id,
                        })
                        .collect();
                    if let Some(main_spec) = specs.iter().find(|s| s.display_name == "main") {
                        baml_cranelift::PackMode::Single {
                            func: main_spec.func,
                            display_name: main_spec.display_name.clone(),
                        }
                    } else {
                        check_unique_subcommand_names(&specs, |s| {
                            (s.subcommand_name.as_str(), s.display_name.as_str())
                        })?;
                        baml_cranelift::PackMode::Subcommands(specs)
                    }
                };
                let prog_name = output_base
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&basename);
                reporter.spin("Building", format!("{prog_name} ({recipe})"));
                let crate::wasm_build::WasmPackOutcome {
                    entrypoint_mjs,
                    wasm_path,
                    size_bytes,
                    ..
                } = crate::wasm_build::pack_wasm_artifacts(
                    &db,
                    package,
                    &linked,
                    &roots,
                    Some(&pack_mode),
                    &output_base,
                    prog_name,
                    false,
                    self.wasm_opt,
                    &self.native_flags,
                    reporter,
                )?;
                let wasm_note = wasm_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| format!(" (+ {})", n.to_string_lossy()))
                    .unwrap_or_default();
                reporter.finish(
                    "Finished",
                    format!("{}{wasm_note} [{recipe}, wasm32]", entrypoint_mjs.display()),
                );
                Ok(Outcome::ok(PackReport::Artifact {
                    artifact_path: entrypoint_mjs,
                    kind: "node-wasm",
                    target: crate::native_link::WASM_TARGET_TRIPLE.to_string(),
                    backend: "wasm",
                    size_bytes,
                }))
            }
        }
    }

    /// Validate flag combinations the clap-side `Args` derive can't catch.
    fn validate_flags(&self) -> Result<BuildBackend> {
        if self.expression.is_some() {
            crate::usage_bail!(
                "expression mode (`-e` / `--expression`) is not buildable; \
                 pass a positional `<TARGET>` or `-f <NAME>` instead."
            );
        }
        let backend = self.resolve_backend()?;
        let is_native = matches!(backend, BuildBackend::Native);
        let is_vm = matches!(backend, BuildBackend::Vm);
        let is_wasm = matches!(backend, BuildBackend::Wasm);
        let wasm_enabled = matches!(
            backend,
            BuildBackend::Wasm | BuildBackend::WasmRaw | BuildBackend::Recipe(_)
        );

        if self.wasm_embed && !is_wasm {
            crate::usage_bail!("`--wasm-embed` can only be used with `--wasm`.");
        }
        if self.wasm_opt && !wasm_enabled {
            crate::usage_bail!(
                "`--wasm-opt` can only be used with `--wasm`, `--target {}`, or `--recipe`.",
                crate::native_link::WASM_TARGET_TRIPLE
            );
        }
        if !is_vm && self.host_binary.is_some() {
            crate::usage_bail!(
                "`--host-binary` can only be used with `--vm` — `--native`, `--wasm`, and \
                 `--recipe` compile and link directly without embedding a pack host binary."
            );
        }
        if self.shared && !is_native {
            crate::usage_bail!("`--shared` can only be used with `--native` (default).");
        }
        if !self.shared && self.boundary_lib.is_some() {
            crate::usage_bail!("`--boundary-lib` can only be used with `--shared`.");
        }
        if !self.shared && self.export_packages.is_some() {
            crate::usage_bail!("`--export-packages` can only be used with `--shared`.");
        }
        self.native_flags.validate(!is_vm)?;
        if !is_vm && self.telemetry.embed_telemetry {
            crate::usage_bail!(
                "`--embed-telemetry` is only supported with `--vm` (not `--native`, `--wasm`, or `--recipe`) yet."
            );
        }
        // `--file` and `--project-dir` both name a source location. Reject the
        // combination up front instead of silently preferring one. Same rule
        // as `baml run`.
        validate_file_project_flags(self.file.as_deref(), self.project_dir.as_deref())?;
        if self.file.is_some() && self.package.package.is_some() {
            crate::usage_bail!("`--file` loads one file and no package; leave out `-p`.");
        }
        if let Some(target) = self.target.as_deref() {
            if looks_like_path(target) {
                crate::usage_bail!(
                    "positional `<TARGET>` is a function name, not a file path. \
                     For a single-file source, use `--file {target}` and pass the \
                     function via `-f <NAME>`. For example:\n\
                     \n    `baml build --file {target} -f <NAME>`\n",
                );
            }
            if !self.functions.is_empty() {
                crate::usage_bail!(
                    "positional `<TARGET>` and `-f/--function` are mutually exclusive — \
                     use one or the other (positional builds a single-entry binary; \
                     `-f` produces a subcommand binary)."
                );
            }
        }
        Ok(backend)
    }

    fn resolved_target_triple(&self) -> Result<&str> {
        match self.target_triple.as_deref() {
            Some(target) => validate_release_target_triple(target),
            None => release_host_target_triple(),
        }
    }

    fn resolved_native_target_triple(&self) -> Result<String> {
        match self.target_triple.as_deref() {
            Some(target) => Ok(validate_release_target_triple(target)?.to_string()),
            None => Ok(crate::native_link::host_target_triple()),
        }
    }

    fn artifact_manifest(&self) -> Result<toml::Value> {
        if self.file.is_some() {
            return Ok(toml::Value::Table(toml::Table::new()));
        }
        let Some(root) = crate::project_load::find_project_root_from(self.project_dir.as_deref())?
        else {
            return Ok(toml::Value::Table(toml::Table::new()));
        };
        let path = root.join("baml.toml");
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                Ok(toml::from_str(&content)
                    .with_context(|| format!("Invalid {}", path.display()))?)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(toml::Value::Table(toml::Table::new()))
            }
            Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
        }
    }

    /// Resolve native targets directly against [`LinkedMirProgram`], matching
    /// [`Self::resolve_targets`] without constructing a [`BexEngine`].
    fn resolve_native_targets(
        &self,
        linked: &LinkedMirProgram,
    ) -> Result<(baml_cranelift::PackMode, Vec<ResolvedNativeTarget>)> {
        resolve_native_targets_with_options(
            linked,
            self.target.as_deref(),
            &self.functions,
            !self.shared,
        )
    }

    /// Resolve into `(mode, targets)`. Positional `<TARGET>`, or `main` when
    /// nothing is named → [`PackMode::Single`] with one entry; one-or-more `-f` →
    /// [`PackMode::Subcommand`] (a single `-f` still gets the subcommand
    /// layer per the spec).
    fn resolve_targets(
        &self,
        engine: &BexEngine,
    ) -> Result<(baml_exec::PackMode, Vec<ResolvedPackTarget>)> {
        if let Some(target) = self.target.as_deref() {
            let resolved = resolve_one(engine, target)?;
            return Ok((baml_exec::PackMode::Single, vec![resolved]));
        }
        if self.functions.is_empty() {
            use crate::run_command::ENTRY_POINT;
            if engine.find_user_function(ENTRY_POINT).is_none() {
                crate::usage_bail!(
                    "no target specified and there is no `{ENTRY_POINT}` to default to. Pass a \
                     positional `<TARGET>` to pack one function as the binary's only entry \
                     point, or one or more `-f <NAME>` flags to pack a subcommand binary."
                );
            }
            let resolved = resolve_one(engine, ENTRY_POINT)?;
            return Ok((baml_exec::PackMode::Single, vec![resolved]));
        }

        // Subcommand mode. Resolve each `-f` and reject duplicate subcommand names.
        let mut resolved: Vec<ResolvedPackTarget> = Vec::with_capacity(self.functions.len());
        for func in &self.functions {
            resolved.push(resolve_one(engine, func)?);
        }
        check_unique_subcommand_names(&resolved, |r| {
            (r.subcommand_name.as_str(), r.display_name.as_str())
        })?;
        Ok((baml_exec::PackMode::Subcommand, resolved))
    }

    /// Pick the default output basename.
    ///
    /// - `--file <PATH>` single-file mode: file stem (e.g. `foo.baml` →
    ///   `foo`). `baml.toml` isn't consulted — single-file packs are
    ///   intentionally hermetic.
    /// - Project mode: the package's `name`, else the name of its folder.
    fn resolve_output_basename(&self) -> Result<String> {
        if let Some(file) = self.file.as_deref() {
            // Keep `--file` hermetic: derive the name from the file path
            // alone, never from `--project-dir`/project markers. A path with no
            // usable file-name component (no stem, e.g. `..`, or a non-UTF-8
            // name) can't be named automatically — bail rather than leak the
            // cwd's project context into a single-file pack.
            return file
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "cannot derive an output name from `{}`; pass `-o <PATH>` to name the output.",
                        file.display()
                    )
                });
        }
        Ok(Scope::open(self.project_dir.as_deref())?
            .one(None, "baml build")?
            .name
            .clone())
    }
}

/// Resolve native targets directly against [`LinkedMirProgram`], matching
/// [`PackArgs::resolve_targets`] without constructing a [`BexEngine`].
pub(crate) fn resolve_native_targets(
    linked: &LinkedMirProgram,
    target: Option<&str>,
    functions: &[String],
) -> Result<(baml_cranelift::PackMode, Vec<ResolvedNativeTarget>)> {
    resolve_native_targets_with_options(linked, target, functions, true)
}

pub(crate) fn resolve_native_targets_with_options(
    linked: &LinkedMirProgram,
    target: Option<&str>,
    functions: &[String],
    require_unique_subcommands: bool,
) -> Result<(baml_cranelift::PackMode, Vec<ResolvedNativeTarget>)> {
    let callables = collect_native_callables(linked);

    if let Some(target) = target {
        let resolved = resolve_one_native(&callables, target)?;
        let mode = baml_cranelift::PackMode::Single {
            func: resolved.func_id,
            display_name: resolved.display_name.clone(),
        };
        return Ok((mode, vec![resolved]));
    }

    if functions.is_empty() {
        use crate::run_command::ENTRY_POINT;
        let Some(resolved) = find_native_callable(&callables, ENTRY_POINT)? else {
            crate::usage_bail!(
                "no target specified and there is no `{ENTRY_POINT}` to default to. Pass a \
                 positional `<TARGET>` to pack one function as the binary's only entry \
                 point, or one or more `-f <NAME>` flags to pack a subcommand binary."
            );
        };
        let mode = baml_cranelift::PackMode::Single {
            func: resolved.func_id,
            display_name: resolved.display_name.clone(),
        };
        return Ok((mode, vec![resolved]));
    }

    let mut resolved: Vec<ResolvedNativeTarget> = Vec::with_capacity(functions.len());
    for func in functions {
        resolved.push(resolve_one_native(&callables, func)?);
    }
    if require_unique_subcommands {
        check_unique_subcommand_names(&resolved, |r| {
            (r.subcommand_name.as_str(), r.display_name.as_str())
        })?;
    }
    let specs = resolved
        .iter()
        .map(|r| baml_cranelift::PackTargetSpec {
            func: r.func_id,
            display_name: r.display_name.clone(),
            subcommand_name: r.subcommand_name.clone(),
        })
        .collect();
    Ok((baml_cranelift::PackMode::Subcommands(specs), resolved))
}

/// Reject any native target whose parameter list declares the reserved `help` name.
pub(crate) fn validate_native_help_params(
    linked: &LinkedMirProgram,
    targets: &[ResolvedNativeTarget],
) -> Result<()> {
    for target in targets {
        let (_, lf) = linked.func(target.func_id);
        if let Some(sig) = &lf.body.signature {
            validate_help_param_names(
                &target.qualified_name,
                sig.param_names.iter().map(String::as_str),
            )?;
        }
    }
    Ok(())
}

fn check_unique_subcommand_names<'a, T>(
    targets: &'a [T],
    names: impl Fn(&'a T) -> (&'a str, &'a str),
) -> Result<()> {
    let mut seen: HashMap<&'a str, &'a str> = HashMap::new();
    for target in targets {
        let (subcommand, display) = names(target);
        if let Some(prev) = seen.insert(subcommand, display) {
            anyhow::bail!(
                "two targets share subcommand name `{subcommand}` (`{prev}` and `{display}`). \
                 Subcommand names come from the last `.`-segment of the function name; \
                 rename one of them so the binary's subcommands stay unambiguous.",
            );
        }
    }
    Ok(())
}

fn function_not_found_error(func: &str, suggestions: &[String]) -> anyhow::Error {
    if suggestions.is_empty() {
        anyhow!(
            "function `{func}` not found. Use `baml run --list` to see \
             available targets."
        )
    } else {
        anyhow!(
            "function `{func}` not found. Did you mean one of:\n{}",
            suggestions
                .iter()
                .map(|s| format!("  - {s}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }
}

/// Resolve a single function-name string against the engine; returns
/// canonical qualified/display/subcommand-name triple.
fn resolve_one(engine: &BexEngine, func: &str) -> Result<ResolvedPackTarget> {
    if engine.find_user_function(func).is_none() {
        return Err(function_not_found_error(
            func,
            &function_suggestions(engine, func),
        ));
    }
    let qualified_name = canonicalize_function_name(engine, func);
    let display_name = qualified_name
        .strip_prefix("user.")
        .unwrap_or(&qualified_name)
        .to_string();
    let subcommand_name = display_name
        .rsplit('.')
        .next()
        .unwrap_or(&display_name)
        .to_string();
    Ok(ResolvedPackTarget {
        qualified_name,
        display_name,
        subcommand_name,
    })
}

/// Label for status output: `display_name` for single targets,
/// `a,b,c` for subcommand packs.
fn format_target_label<'a, T>(
    targets: &'a [T],
    names: impl Fn(&'a T) -> (&'a str, &'a str),
) -> String {
    match targets {
        [single] => names(single).0.to_string(),
        _ => targets
            .iter()
            .map(|t| names(t).1)
            .collect::<Vec<_>>()
            .join(","),
    }
}

pub(crate) fn collect_native_callables(linked: &LinkedMirProgram) -> Vec<ResolvedNativeTarget> {
    let root = linked.package(linked.root_package);
    let mut packages = Vec::with_capacity(1 + root.edges.len());
    packages.push((root.display_name.as_str(), linked.root_package, true));
    for edge in &root.edges {
        if edge.target == linked.root_package {
            continue;
        }
        if !matches!(linked.package(edge.target).kind, PackageKind::Ordinary) {
            continue;
        }
        packages.push((edge.name.as_str(), edge.target, false));
    }

    let mut out = Vec::new();
    for (spelling, pkg_idx, is_root_pkg) in packages {
        let pkg = linked.package(pkg_idx);
        for raw in pkg.func_range.clone() {
            let func_id = FuncId::new(raw);
            let (_, lf) = linked.func(func_id);
            let FuncKey::Free(wire) = &lf.key else {
                continue;
            };
            if !lf.body.origin.is_user_callable()
                || !matches!(lf.body.kind, MirFunctionKind::Bytecode(_))
            {
                continue;
            }
            let local_path = if wire.namespace().is_empty() {
                wire.name().to_string()
            } else {
                let ns: Vec<&str> = wire.namespace().iter().map(baml_db::Name::as_str).collect();
                format!("{}.{}", ns.join("."), wire.name())
            };
            let qualified_name = format!("{spelling}.{local_path}");
            let display_name = if is_root_pkg {
                local_path
            } else {
                qualified_name.clone()
            };
            let subcommand_name = display_name
                .rsplit('.')
                .next()
                .unwrap_or(&display_name)
                .to_string();
            out.push(ResolvedNativeTarget {
                func_id,
                qualified_name,
                display_name,
                subcommand_name,
                is_root_pkg,
            });
        }
    }
    out
}

pub(crate) fn find_native_callable(
    callables: &[ResolvedNativeTarget],
    query: &str,
) -> Result<Option<ResolvedNativeTarget>> {
    // 1. Exact qualified match (`pkg.foo`, `user.main`, `dep.bar`).
    if let Some(found) = callables.iter().find(|c| c.qualified_name == query) {
        return Ok(Some(found.clone()));
    }
    // 2. Unqualified root-package display name (`main`, `llm.Summarize`).
    if let Some(found) = callables
        .iter()
        .find(|c| c.is_root_pkg && c.display_name == query)
    {
        return Ok(Some(found.clone()));
    }
    // 3. Explicit `user.` prefix referring to the root package even when
    //    `baml.toml` gives the root package a custom `[package].name`.
    if let Some(stripped) = query.strip_prefix("user.")
        && let Some(found) = callables
            .iter()
            .find(|c| c.is_root_pkg && c.display_name == stripped)
    {
        return Ok(Some(found.clone()));
    }
    // 4. Unambiguous suffix match (`.Summarize` -> `llm.Summarize`).
    let suffix = format!(".{query}");
    let suffix_matches: Vec<&ResolvedNativeTarget> = callables
        .iter()
        .filter(|c| c.qualified_name.ends_with(&suffix))
        .collect();
    match suffix_matches.as_slice() {
        [single] => Ok(Some((*single).clone())),
        [] => Ok(None),
        many => anyhow::bail!(
            "function `{query}` is ambiguous. Specify one of:\n{}",
            many.iter()
                .map(|m| format!("  - {}", m.display_name))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

pub(crate) fn resolve_one_native(
    callables: &[ResolvedNativeTarget],
    func: &str,
) -> Result<ResolvedNativeTarget> {
    if let Some(found) = find_native_callable(callables, func)? {
        return Ok(found);
    }
    let suggestions =
        rank_function_suggestions(callables.iter().map(|c| c.display_name.clone()), func);
    Err(function_not_found_error(func, &suggestions))
}

fn rank_function_suggestions(names: impl Iterator<Item = String>, query: &str) -> Vec<String> {
    let mut hits: Vec<String> = names
        .filter(|name| {
            name.contains(query)
                || query.contains(name.as_str())
                || strsim::jaro_winkler(name, query) > 0.7
        })
        .collect();
    hits.sort();
    hits.dedup();
    hits.truncate(5);
    hits
}

/// Suggest user functions whose name is similar to `query`. Ranked by
/// substring containment first, then jaro-winkler similarity. Returns up
/// to 5 display names, sorted.
fn function_suggestions(engine: &BexEngine, query: &str) -> Vec<String> {
    rank_function_suggestions(
        engine.user_functions().into_iter().map(|f| f.display_name),
        query,
    )
}

fn canonicalize_function_name(engine: &BexEngine, name: &str) -> String {
    engine
        .find_user_function(name)
        .map(|info| info.qualified_name)
        .unwrap_or_else(|| name.to_string())
}

fn read_host_binary(
    target_triple: &str,
    explicit_host: Option<&Path>,
    reporter: &Reporter,
) -> Result<Vec<u8>> {
    if let Some(path) = explicit_host {
        return std::fs::read(path)
            .with_context(|| format!("failed to read pack host {}", path.display()));
    }
    let exe = std::env::current_exe().context("failed to locate current executable")?;
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow!("cannot determine directory of current executable"))?;
    let host_name = host_binary_name(target_triple);
    let host_path = dir.join(&host_name);
    let is_native = target_triple == release_host_target_triple()?;
    if is_native && host_path.exists() {
        return std::fs::read(&host_path)
            .with_context(|| format!("failed to read {}", host_path.display()));
    }

    // A workspace-built host sits next to the CLI but we're skipping it
    // because the requested `--target` isn't this machine's platform, so we
    // download a release host for that target instead. Surface it: a dev who
    // expected their local host embedded would otherwise silently get
    // released bytes — exactly the kind of skip that hides host-side bugs
    // from local testing. (No local host => nothing skipped; stay quiet, the
    // "Downloading" line below already explains the fetch.)
    if !is_native && host_path.exists() {
        reporter.warning(format_args!(
            "ignoring local `{}` (built for this machine) — packing for `{target_triple}` \
             downloads a matching release host instead.",
            host_path.display()
        ));
    }

    // Cargo emits `Downloading <crate>` when it has to fetch a missing
    // dependency from crates.io; same shape here so users see *why*
    // pack just paused. Routed through `reporter.spin` so the line
    // persists to scrollback above the still-ticking spinner.
    reporter.spin("Downloading", &host_name);
    download_host_binary_from_release(target_triple, &host_name)
}

fn host_binary_name(target_triple: &str) -> String {
    if crate::native_link::is_windows_msvc(target_triple) {
        "baml-pack-host.exe".to_string()
    } else {
        "baml-pack-host".to_string()
    }
}

fn download_host_binary_from_release(target: &str, host_name: &str) -> Result<Vec<u8>> {
    let fetcher = baml_release::Fetcher::from_toolchain_manifest(baml_release::ReleaseSpec {
        version: release_version().to_string(),
        target: target.to_string(),
    })
    .map_err(|err| anyhow!("{err}"))?;
    fetcher
        .fetch_binary(host_name)
        .map_err(|err| anyhow!("{err}"))
}

fn release_host_target_triple() -> Result<&'static str> {
    baml_release::release_host_target_triple()
}

fn validate_release_target_triple(target: &str) -> Result<&str> {
    baml_release::validate_release_target_triple(target)
        .map_err(|err| anyhow!("unsupported pack target `{target}`. {err}"))
}

/// Heuristic: does this positional `<TARGET>` look like a filesystem
/// path rather than a function name? Triggers when the user typed
/// something like `baml_src/main.baml` and we want to redirect them to
/// `--file`. Function names can't contain `/` or `\`, and the `.baml`
/// suffix is the strong signal — namespaced functions like `llm.Foo`
/// use `.` but never end in `.baml`.
fn looks_like_path(target: &str) -> bool {
    target.contains('/') || target.contains('\\') || target.ends_with(".baml")
}

fn default_output_path(default_basename: &str, target_triple: &str) -> PathBuf {
    let mut path = PathBuf::from(default_basename);
    if crate::native_link::is_windows_msvc(target_triple)
        && path.extension().and_then(|ext| ext.to_str()) != Some("exe")
    {
        path.set_extension("exe");
    }
    path
}

fn default_shared_output_path(default_basename: &str, target_triple: &str) -> PathBuf {
    if crate::native_link::is_windows_msvc(target_triple) {
        let mut path = PathBuf::from(default_basename);
        if path.extension().and_then(|ext| ext.to_str()) != Some("dll") {
            path.set_extension("dll");
        }
        return path;
    }
    let ext = if target_triple.contains("apple-darwin") {
        "dylib"
    } else {
        "so"
    };
    let stem = default_basename
        .strip_prefix("lib")
        .unwrap_or(default_basename);
    let stem = stem.strip_suffix(&format!(".{ext}")).unwrap_or(stem);
    PathBuf::from(format!("lib{stem}.{ext}"))
}

fn write_executable(
    host_bytes: &[u8],
    data: &[u8],
    writer: &mut std::fs::File,
    target_triple: &str,
) -> Result<()> {
    if target_triple.contains("linux") {
        libsui::Elf::new(host_bytes)
            .append(PACK_SECTION_NAME, data, writer)
            .context("failed to write ELF binary")?;
    } else if target_triple.contains("windows") {
        libsui::PortableExecutable::from(host_bytes)
            .context("failed to parse PE binary")?
            .write_resource(PACK_SECTION_NAME, data.to_vec())
            .context("failed to write PE resource")?
            .build(writer)
            .context("failed to build PE binary")?;
    } else if target_triple.contains("apple-darwin") {
        libsui::Macho::from(host_bytes.to_vec())
            .context("failed to parse Mach-O binary")?
            .write_section(PACK_SECTION_NAME, data.to_vec())
            .context("failed to write Mach-O section")?
            .build_and_sign(writer)
            .context("failed to build Mach-O binary")?;
    } else {
        anyhow::bail!("unsupported pack target `{target_triple}`");
    }
    Ok(())
}
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_from_source(source: &str) -> BexEngine {
        let snapshot = baml_tests::engine::compile_source(source);
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("BexEngine::new should succeed")
    }

    /// Build an engine from a multi-file project so we can exercise
    /// namespaced functions (`<name>/foo.baml` → `<name>.foo`). Single
    /// `engine_from_source` can't express folder-based namespaces.
    fn engine_from_files(files: &[(&str, &str)]) -> BexEngine {
        let snapshot = baml_tests::stdlib_prefix::compile_multi_file(files);
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("BexEngine::new should succeed")
    }

    fn pack_args() -> PackArgs {
        PackArgs {
            telemetry: Default::default(),
            compiler: crate::commands::CompilerArgs::default(),
            target: None,
            functions: Vec::new(),
            file: None,
            output: None,
            target_triple: None,
            host_binary: None,
            native: false,
            vm: false,
            wasm: false,
            wasm_embed: false,
            recipe: None,
            wasm_opt: false,
            shared: false,
            boundary_lib: None,
            export_packages: None,
            native_flags: NativeBuildFlags::default(),
            project_dir: None,
            package: crate::project_load::PackageArg::default(),
            expression: None,
        }
    }

    // ── Target resolution ─────────────────────────────────────────────

    /// Positional `<TARGET>` → single-target pack with the function
    /// name as both display and subcommand.
    #[test]
    fn test_build_binary_positional_single_target() {
        let engine = engine_from_source("function main() -> int { 42 }");
        let mut args = pack_args();
        args.target = Some("main".to_string());
        let (mode, targets) = args.resolve_targets(&engine).unwrap();
        assert!(matches!(mode, baml_exec::PackMode::Single));
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].qualified_name, "user.main");
        assert_eq!(targets[0].display_name, "main");
        assert_eq!(targets[0].subcommand_name, "main");
    }

    /// `--file` + `--project-dir` rejected (both name a source).
    #[test]
    fn test_build_binary_rejects_file_plus_explicit_from() {
        let mut args = pack_args();
        args.functions = vec!["main".into()];
        args.file = Some(PathBuf::from("a.baml"));
        args.project_dir = Some(PathBuf::from("./project"));
        let err = args.validate_flags().unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("mutually exclusive"), "got: {msg}");
        assert!(msg.contains("--file"), "got: {msg}");
    }

    /// `-e` is rejected before any other validation runs.
    #[test]
    fn test_build_binary_rejects_expression_mode() {
        let mut args = pack_args();
        args.expression = Some("2 + 2".to_string());
        let err = args.run_with_reporter(&Reporter::new()).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("not buildable"),
            "error should mention non-buildable; got: {msg}"
        );
        assert!(
            msg.contains("-e") || msg.contains("--expression"),
            "error should name the rejected flag; got: {msg}"
        );
    }

    /// No positional and no `-f` packs `main` as the only entry point.
    #[test]
    fn test_build_binary_no_target_defaults_to_main() {
        let engine = engine_from_source("function main() -> int { 42 }");
        let args = pack_args();
        args.validate_flags().unwrap();
        let (mode, targets) = args.resolve_targets(&engine).unwrap();
        assert!(matches!(mode, baml_exec::PackMode::Single));
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].display_name, "main");
    }

    /// With no `main` to default to, the user gets a clean "no target" error.
    #[test]
    fn test_build_binary_no_target_without_main_errors() {
        let engine = engine_from_source("function other() -> int { 42 }");
        let err = pack_args().resolve_targets(&engine).unwrap_err();
        assert!(err.is::<crate::UsageError>(), "{err}");
        let msg = format!("{err}");
        assert!(msg.contains("no target"), "got: {msg}");
        assert!(msg.contains("-f"), "got: {msg}");
    }

    /// Positional + `-f` is rejected.
    #[test]
    fn test_build_binary_positional_plus_function_errors() {
        let mut args = pack_args();
        args.target = Some("main".to_string());
        args.functions = vec!["Summarize".to_string()];
        let err = args.validate_flags().unwrap_err();
        assert!(format!("{err}").contains("mutually exclusive"));
    }

    /// Path-shaped positional → redirect to `--file`, not the generic
    /// "mutually exclusive" message. Covers the common confusion of
    /// `baml pack baml_src/main.baml -f main`.
    #[test]
    fn test_build_binary_path_positional_suggests_file_flag() {
        let mut args = pack_args();
        args.target = Some("baml_src/main.baml".to_string());
        args.functions = vec!["main".to_string()];
        let err = args.validate_flags().unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("--file"), "expected --file hint; got: {msg}");
        assert!(
            msg.contains("baml_src/main.baml"),
            "expected the path echoed back; got: {msg}",
        );
    }

    /// Same redirect when the path-shaped positional appears alone (no `-f`).
    /// The hint should win over the generic "no target specified" path.
    #[test]
    fn test_build_binary_bare_path_positional_suggests_file_flag() {
        let mut args = pack_args();
        args.target = Some("./hello.baml".to_string());
        let err = args.validate_flags().unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("--file"), "got: {msg}");
    }

    #[test]
    fn test_looks_like_path_signal() {
        assert!(looks_like_path("baml_src/main.baml"));
        assert!(looks_like_path("hello.baml"));
        assert!(looks_like_path("./x"));
        assert!(looks_like_path(r"C:\foo"));
        // Function names don't look like paths.
        assert!(!looks_like_path("main"));
        assert!(!looks_like_path("llm.Summarize"));
        assert!(!looks_like_path("user.llm.Summarize"));
    }

    /// Single `-f` → subcommand mode with one entry (subcommand layer
    /// retained, per the spec).
    #[test]
    fn test_build_binary_single_function_uses_subcommand_mode() {
        let engine = engine_from_source(
            r#"
                function main() -> int { 1 }
                function Summarize(text: string) -> string { text }
            "#,
        );
        let mut args = pack_args();
        args.functions = vec!["Summarize".to_string()];
        let (mode, targets) = args.resolve_targets(&engine).unwrap();
        assert!(matches!(mode, baml_exec::PackMode::Subcommand));
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].subcommand_name, "Summarize");
    }

    /// Multiple `-f` → subcommand mode, one entry per `-f`.
    #[test]
    fn test_build_binary_multi_function_subcommand_mode() {
        let engine = engine_from_source(
            r#"
                function Summarize(text: string) -> string { text }
                function Categorize(text: string) -> string { text }
            "#,
        );
        let mut args = pack_args();
        args.functions = vec!["Summarize".to_string(), "Categorize".to_string()];
        let (mode, targets) = args.resolve_targets(&engine).unwrap();
        assert!(matches!(mode, baml_exec::PackMode::Subcommand));
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].subcommand_name, "Summarize");
        assert_eq!(targets[1].subcommand_name, "Categorize");
    }

    /// Subcommand name canonicalizes to the last `.`-segment of the
    /// display name regardless of how the user spelled the `-f` flag.
    #[test]
    fn test_build_binary_function_flag_strips_user_prefix() {
        let engine = engine_from_source("function Summarize(text: string) -> string { text }");
        let mut args = pack_args();
        args.functions = vec!["user.Summarize".to_string()];
        let (_mode, targets) = args.resolve_targets(&engine).unwrap();
        assert_eq!(targets[0].display_name, "Summarize");
        assert_eq!(targets[0].subcommand_name, "Summarize");
    }

    /// Unknown function → error.
    #[test]
    fn test_build_binary_function_unknown_errors() {
        let engine = engine_from_source("function main() -> int { 1 }");
        let mut args = pack_args();
        args.functions = vec!["DoesNotExist".to_string()];
        let err = args.resolve_targets(&engine).unwrap_err();
        assert!(format!("{err}").contains("not found"));
    }

    // ── Namespaced targets (folder-based, `<name>/`) ──────────────

    /// Positional `<TARGET>` resolves a namespaced function by display
    /// name. The packed binary's `argv[1]` (identifier / subcommand
    /// name) is the *last* `.`-segment — `llm.Summarize` → `Summarize`.
    #[test]
    fn test_build_binary_namespaced_positional() {
        let engine = engine_from_files(&[(
            "llm/summarize.baml",
            "function Summarize(text: string) -> string { text }",
        )]);
        let mut args = pack_args();
        args.target = Some("llm.Summarize".to_string());
        let (mode, targets) = args.resolve_targets(&engine).unwrap();
        assert!(matches!(mode, baml_exec::PackMode::Single));
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].qualified_name, "user.llm.Summarize");
        assert_eq!(targets[0].display_name, "llm.Summarize");
        assert_eq!(targets[0].subcommand_name, "Summarize");
    }

    /// `-f` with namespaced names produces subcommand-mode targets keyed
    /// on each function's last `.`-segment.
    #[test]
    fn test_build_binary_namespaced_multi_function() {
        let engine = engine_from_files(&[
            (
                "llm/summarize.baml",
                "function Summarize(text: string) -> string { text }",
            ),
            (
                "util/greet.baml",
                "function Greet(name: string) -> string { name }",
            ),
        ]);
        let mut args = pack_args();
        args.functions = vec!["llm.Summarize".into(), "util.Greet".into()];
        let (mode, targets) = args.resolve_targets(&engine).unwrap();
        assert!(matches!(mode, baml_exec::PackMode::Subcommand));
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].display_name, "llm.Summarize");
        assert_eq!(targets[0].subcommand_name, "Summarize");
        assert_eq!(targets[1].display_name, "util.Greet");
        assert_eq!(targets[1].subcommand_name, "Greet");
    }

    /// Two namespaces exporting the same leaf name → subcommand-name
    /// collision is rejected with a clear message that names both
    /// fully-qualified targets so the user can rename one.
    #[test]
    fn test_build_binary_namespaced_subcommand_name_collision_errors() {
        let engine = engine_from_files(&[
            ("llm/foo.baml", "function Foo() -> int { 1 }"),
            ("util/foo.baml", "function Foo() -> int { 2 }"),
        ]);
        let mut args = pack_args();
        args.functions = vec!["llm.Foo".into(), "util.Foo".into()];
        let err = args.resolve_targets(&engine).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("share subcommand name `Foo`"), "got: {msg}");
        assert!(msg.contains("llm.Foo"), "got: {msg}");
        assert!(msg.contains("util.Foo"), "got: {msg}");
    }

    /// Bare-name lookup also resolves namespaced targets via the
    /// shared resolver's suffix scan — `Summarize` finds `llm.Summarize`
    /// when it's the unique match.
    #[test]
    fn test_build_binary_namespaced_resolves_via_bare_name() {
        let engine = engine_from_files(&[(
            "llm/summarize.baml",
            "function Summarize(text: string) -> string { text }",
        )]);
        let mut args = pack_args();
        args.functions = vec!["Summarize".into()];
        let (_, targets) = args.resolve_targets(&engine).unwrap();
        assert_eq!(targets[0].qualified_name, "user.llm.Summarize");
        assert_eq!(targets[0].subcommand_name, "Summarize");
    }

    /// Two `-f`s with the same trailing segment → error.
    #[test]
    fn test_build_binary_duplicate_subcommand_names_error() {
        // Without namespaces in `compile_source` we can only exercise the
        // duplicate path by repeating the same function. Engine accepts
        // duplicates in the input list — `resolve_targets` is what rejects.
        let engine = engine_from_source("function Foo() -> int { 1 }");
        let mut args = pack_args();
        args.functions = vec!["Foo".to_string(), "Foo".to_string()];
        let err = args.resolve_targets(&engine).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("share subcommand name"), "got: {msg}");
    }

    // ── Reserved `help` parameter — BEP-027 §"Auto-CLI conventions" ───

    /// A target whose signature declares `help` is rejected at pack time.
    #[test]
    fn test_validate_help_param_rejects_reserved_name() {
        let engine = engine_from_source(r#"function Entry(help: string) -> string { help }"#);
        let err = validate_help_param(&engine, "user.Entry").unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("`help`"), "got: {msg}");
        assert!(msg.to_lowercase().contains("rename"), "got: {msg}");
    }

    /// A target without a `help` parameter passes the check.
    #[test]
    fn test_validate_help_param_allows_unrelated_names() {
        let engine =
            engine_from_source(r#"function Entry(text: string, verbose: bool) -> string { text }"#);
        validate_help_param(&engine, "user.Entry").unwrap();
    }

    /// Parameterless `main()` has no params at all → passes trivially.
    #[test]
    fn test_validate_help_param_parameterless_ok() {
        let engine = engine_from_source("function main() -> int { 1 }");
        validate_help_param(&engine, "user.main").unwrap();
    }

    #[test]
    fn test_build_binary_target_triple_flag_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: PackArgs,
        }
        let parsed =
            Wrapper::try_parse_from(["baml-pack", "--target", "x86_64-pc-windows-msvc"]).unwrap();
        assert_eq!(
            parsed.args.target_triple.as_deref(),
            Some("x86_64-pc-windows-msvc")
        );
    }

    /// `-f` / `--function` are repeatable through the clap derive — same
    /// regression coverage as `RunArgs`.
    #[test]
    fn test_build_binary_dash_f_is_repeatable() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: PackArgs,
        }
        let parsed =
            Wrapper::try_parse_from(["baml-pack", "-f", "a", "-f", "b", "--function", "c"])
                .unwrap();
        assert_eq!(parsed.args.functions, vec!["a", "b", "c"]);
        assert!(parsed.args.target.is_none());
    }

    /// `--file` binds to the PathBuf field on `PackArgs`.
    #[test]
    fn test_build_binary_file_flag_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: PackArgs,
        }
        let parsed =
            Wrapper::try_parse_from(["baml-pack", "-f", "foo", "--file", "x.baml"]).unwrap();
        assert_eq!(parsed.args.functions, vec!["foo"]);
        assert_eq!(parsed.args.file.as_deref(), Some(Path::new("x.baml")));
    }

    // ── Output basename resolution ────────────────────────────────────

    /// Project mode (`baml.toml` with `[package].name`) → use that name
    /// directly. No fallback to function name; manifest validation up
    /// front guarantees the field is there.
    #[test]
    fn test_build_binary_resolve_basename_uses_package_name() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"my_app\"\n",
        )
        .unwrap();
        std::fs::create_dir(tmp.path().join("baml_src")).unwrap();
        let mut args = pack_args();
        args.project_dir = Some(tmp.path().to_path_buf());
        assert_eq!(args.resolve_output_basename().unwrap(), "my_app");
    }

    /// `--file foo.baml` → file stem.
    #[test]
    fn test_build_binary_file_mode_defaults_to_file_stem() {
        let mut args = pack_args();
        args.file = Some(PathBuf::from("scripts/foo.baml"));
        assert_eq!(args.resolve_output_basename().unwrap(), "foo");
    }

    /// `--file` ignores adjacent `baml.toml` — single-file packs are
    /// hermetic by intent.
    #[test]
    fn test_build_binary_file_mode_ignores_adjacent_baml_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let baml_file = tmp.path().join("hello.baml");
        std::fs::write(&baml_file, "function describe() -> int { 1 }").unwrap();
        std::fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"unrelated\"\n",
        )
        .unwrap();

        let mut args = pack_args();
        args.file = Some(baml_file);
        // `--project-dir` is omitted, and file mode short-circuits project lookup.
        // Stem wins.
        assert_eq!(args.resolve_output_basename().unwrap(), "hello");
    }

    /// A `--file` path with no usable file-name component (here `..`, which
    /// has no `file_stem`) must error rather than fall back to the project
    /// name — `--file` stays hermetic. Even with a valid `baml.toml` in
    /// `--project-dir`, the result is an error, not the package name.
    #[test]
    fn test_build_binary_file_mode_nameless_errors_instead_of_consulting_project() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"should-not-be-used\"\n",
        )
        .unwrap();

        let mut args = pack_args();
        args.project_dir = Some(tmp.path().to_path_buf());
        args.file = Some(PathBuf::from("..")); // no file_stem

        let err = args.resolve_output_basename().unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("-o"), "expected a `-o` hint, got: {msg}");
        assert!(
            !msg.contains("should-not-be-used"),
            "must not consult the project manifest in --file mode, got: {msg}"
        );
    }

    #[test]
    fn test_validate_release_target_triple_accepts_supported_targets() {
        for target in baml_release::SUPPORTED_RELEASE_TARGETS {
            assert_eq!(validate_release_target_triple(target).unwrap(), *target);
        }
    }

    #[test]
    fn test_validate_release_target_triple_rejects_unknown_target() {
        let err = validate_release_target_triple("wasm32-unknown-unknown").unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("unsupported pack target"), "got: {msg}");
        assert!(msg.contains("x86_64-unknown-linux-gnu"), "got: {msg}");
    }

    #[test]
    fn test_host_binary_name_follows_target_triple() {
        assert_eq!(
            host_binary_name("x86_64-unknown-linux-gnu"),
            "baml-pack-host"
        );
        assert_eq!(
            host_binary_name("x86_64-pc-windows-msvc"),
            "baml-pack-host.exe"
        );
    }

    #[test]
    fn test_default_output_path_adds_exe_for_windows_target() {
        assert_eq!(
            default_output_path("main", "x86_64-pc-windows-msvc"),
            PathBuf::from("main.exe")
        );
        assert_eq!(
            default_output_path("main.exe", "x86_64-pc-windows-msvc"),
            PathBuf::from("main.exe")
        );
        assert_eq!(
            default_output_path("main", "x86_64-unknown-linux-gnu"),
            PathBuf::from("main")
        );
    }

    // ── Envelope roundtrip ────────────────────────────────────────────

    /// The versioned `PackedProgram` artifact envelope is the wire contract
    /// between `baml pack` and the pack host. A regression here breaks every
    /// packaged binary, so it gets its own roundtrip test.
    #[test]
    fn test_build_binary_envelope_roundtrip() {
        let snapshot = baml_tests::engine::compile_source("function main() -> int { 1 }");
        let envelope = PackEnvelope {
            program: snapshot,
            mode: baml_exec::PackMode::Single,
            targets: vec![baml_exec::TargetEntry {
                qualified_name: "user.main".to_string(),
                display_name: "main".to_string(),
                subcommand_name: "main".to_string(),
            }],
            telemetry: Default::default(),
            gc: baml_exec::PackGc::from_manifest(
                &"[build.gc]\ngrowth = 1.5\nmin_growth = \"8MiB\"\n[build.env_var_names]\nBAML_GC_GROWTH = \"ACME_GC_GROWTH\""
                    .parse()
                    .unwrap(),
            )
            .unwrap(),
            log: baml_exec::PackLog::from_manifest(
                &"[build.env_var_names]\nBAML_LOG = \"ACME_LOG\"".parse().unwrap(),
            )
            .unwrap(),
        };
        let bytes =
            baml_artifact::encode(baml_artifact::ArtifactKind::PackedProgram, &envelope).unwrap();
        let decoded: PackEnvelope =
            baml_artifact::decode(baml_artifact::ArtifactKind::PackedProgram, &bytes).unwrap();
        assert!(matches!(decoded.mode, baml_exec::PackMode::Single));
        assert_eq!(decoded.targets.len(), 1);
        assert_eq!(decoded.targets[0].qualified_name, "user.main");
        assert_eq!(decoded.targets[0].subcommand_name, "main");
        assert_eq!(decoded.gc, envelope.gc);
        assert_eq!(decoded.gc.growth_hundredths, Some(150));
        assert_eq!(decoded.gc.min_growth_bytes, Some(8 << 20));
        assert_eq!(decoded.gc.growth_env_var, "ACME_GC_GROWTH");
        assert_eq!(decoded.gc.min_growth_env_var, "BAML_GC_MIN_GROWTH");
        assert_eq!(decoded.log, envelope.log);
        assert_eq!(decoded.log.env_var(), Ok("ACME_LOG"));
    }

    // ── canonicalize_function_name ────────────────────────────────────

    /// Bare name resolves to whatever qualified form the engine stores.
    /// The engine uses the `user.` prefix for user functions, so lookup
    /// by either form should produce the same canonical qualified name.
    #[test]
    fn test_canonicalize_function_name_resolves_bare_and_qualified() {
        let engine = engine_from_source("function Greet(x: string) -> string { x }");
        let canonical_bare = canonicalize_function_name(&engine, "Greet");
        let canonical_qualified = canonicalize_function_name(&engine, "user.Greet");
        assert_eq!(
            canonical_bare, canonical_qualified,
            "both spellings must canonicalize to the same name",
        );
    }

    /// Unknown names pass through unchanged; callers surface the error
    /// elsewhere (`function_exists` check in `resolve_target`).
    #[test]
    fn test_canonicalize_function_name_unknown_passes_through() {
        let engine = engine_from_source("function main() -> int { 1 }");
        let name = canonicalize_function_name(&engine, "DoesNotExist");
        assert_eq!(name, "DoesNotExist");
    }

    // ── project / load_standalone error paths ─────────────────────────

    /// An empty directory has no `.baml` files → project loading errors
    /// before ever reaching compilation.
    #[test]
    fn test_load_project_empty_dir_errors() {
        let tmp = tempfile::tempdir().unwrap();
        // Write a valid manifest so the project root is recognized, but
        // no `.baml` files in `baml_src/`.
        std::fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"empty\"\n",
        )
        .unwrap();
        std::fs::create_dir(tmp.path().join("baml_src")).unwrap();

        let mut args = pack_args();
        args.project_dir = Some(tmp.path().to_path_buf());
        let err = load_linked_mir(
            args.file.as_deref(),
            args.project_dir.as_deref(),
            "cannot pack: compilation errors found",
        )
        .unwrap_err();
        assert!(
            format!("{err}").contains("no `.baml` files"),
            "expected no-files error; got: {err}",
        );
    }

    /// A nonexistent `.baml` file surfaces the filesystem error rather
    /// than silently returning an empty project.
    #[test]
    fn test_load_standalone_missing_file_errors() {
        let err = load_linked_mir(
            Some(Path::new("/nonexistent/ghost/path.baml")),
            None,
            "cannot pack: compilation errors found",
        )
        .unwrap_err();
        let msg = format!("{err:?}"); // use debug to capture the full context chain
        assert!(
            msg.contains("file not found") || msg.contains("nonexistent"),
            "expected file-not-found error; got: {msg}",
        );
    }

    // ── Did-you-mean suggestions for unknown `--function` ────────────

    /// A typo close to an existing function name yields a suggestion.
    #[test]
    fn test_build_binary_resolve_function_flag_unknown_with_suggestion() {
        let engine = engine_from_source(
            r#"
                function Summarize(text: string) -> string { text }
                function Categorize(text: string) -> string { text }
            "#,
        );
        let mut args = pack_args();
        args.functions = vec!["Summarise".to_string()]; // British spelling
        let err = args.resolve_targets(&engine).unwrap_err();
        let msg = format!("{err}");
        assert!(
            msg.contains("Did you mean"),
            "expected suggestion; got: {msg}"
        );
        assert!(
            msg.contains("Summarize"),
            "expected Summarize in list; got: {msg}"
        );
    }

    /// A truly unrelated name falls back to the no-suggestions message
    /// (which still points at `baml run --list`).
    #[test]
    fn test_build_binary_resolve_function_flag_unknown_with_no_suggestions() {
        let engine = engine_from_source("function Greet() -> int { 1 }");
        let mut args = pack_args();
        args.functions = vec!["totally_unrelated_xyz".to_string()];
        let err = args.resolve_targets(&engine).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("not found"), "got: {msg}");
        assert!(
            msg.contains("--list"),
            "expected --list pointer; got: {msg}"
        );
    }

    /// `function_suggestions` returns substring-containing candidates
    /// first, then jaro-winkler matches, deduplicated.
    #[test]
    fn test_build_binary_function_suggestions_matches_substrings_and_similar() {
        let engine = engine_from_source(
            r#"
                function Summarize(text: string) -> string { text }
                function ParseSummary() -> string { "x" }
                function Categorize(text: string) -> string { text }
            "#,
        );
        let hits = function_suggestions(&engine, "Summary");
        assert!(
            hits.iter().any(|n| n == "Summarize"),
            "expected Summarize (similar); got: {hits:?}"
        );
        assert!(
            hits.iter().any(|n| n == "ParseSummary"),
            "expected ParseSummary (contains query); got: {hits:?}"
        );
    }

    // ── `--native` flag validation & LinkedMirProgram target resolution ──

    #[test]
    fn test_build_binary_defaults_to_native_and_rejects_host_binary() {
        let mut args = pack_args();
        assert_eq!(args.validate_flags().unwrap(), BuildBackend::Native);
        args.host_binary = Some(PathBuf::from("/tmp/baml-pack-host"));
        let err = args.validate_flags().unwrap_err();
        assert!(err.is::<crate::UsageError>(), "expected UsageError: {err}");
        let msg = format!("{err}");
        assert!(msg.contains("--native"), "got: {msg}");
        assert!(msg.contains("--host-binary"), "got: {msg}");

        // `--vm` accepts `--host-binary`.
        args.vm = true;
        assert_eq!(args.validate_flags().unwrap(), BuildBackend::Vm);
    }

    #[test]
    fn test_build_binary_runtime_lib_rejected_with_vm() {
        let mut args = pack_args();
        args.vm = true;
        args.native_flags.runtime_lib = Some(PathBuf::from("/tmp/libbex2_runtime.a"));
        let err = args.validate_flags().unwrap_err();
        assert!(err.is::<crate::UsageError>(), "expected UsageError: {err}");
        let msg = format!("{err}");
        assert!(msg.contains("--runtime-lib"), "got: {msg}");
        assert!(msg.contains("--native"), "got: {msg}");
    }

    #[test]
    fn test_build_binary_std_lib_dir_rejected_with_vm() {
        let mut args = pack_args();
        args.vm = true;
        args.native_flags.std_lib_dir = Some(PathBuf::from("/tmp"));
        let err = args.validate_flags().unwrap_err();
        assert!(err.is::<crate::UsageError>(), "expected UsageError: {err}");
        let msg = format!("{err}");
        assert!(msg.contains("--std-lib-dir"), "got: {msg}");
        assert!(msg.contains("--native"), "got: {msg}");
    }

    #[test]
    fn test_build_binary_native_rejects_embed_telemetry() {
        let mut args = pack_args();
        args.telemetry.embed_telemetry = true;
        let err = args.validate_flags().unwrap_err();
        assert!(err.is::<crate::UsageError>(), "expected UsageError: {err}");
        let msg = format!("{err}");
        assert!(msg.contains("--embed-telemetry"), "got: {msg}");
        assert!(msg.contains("--native"), "got: {msg}");
    }

    #[test]
    fn test_build_binary_native_and_runtime_lib_flags_parse() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: PackArgs,
        }
        let parsed = Wrapper::try_parse_from([
            "baml-pack",
            "main",
            "--native",
            "--runtime-lib",
            "/opt/libbex2_runtime.a",
        ])
        .unwrap();
        assert!(parsed.args.native);
        assert_eq!(
            parsed.args.native_flags.runtime_lib.as_deref(),
            Some(Path::new("/opt/libbex2_runtime.a"))
        );
        parsed.args.validate_flags().unwrap();
    }

    #[test]
    fn test_build_binary_native_resolves_targets_from_linked_mir() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("script.baml");
        std::fs::write(
            &file,
            r#"
function add(a: int, b: int) -> int { a + b }
function mul(a: int, b: int) -> int { a * b }
function main() -> int { add(1, 2) }
"#,
        )
        .unwrap();

        let mut args = pack_args();
        args.native = true;
        args.file = Some(file);
        let (_, _, linked, _) = load_linked_mir(
            args.file.as_deref(),
            args.project_dir.as_deref(),
            "cannot pack: compilation errors found",
        )
        .unwrap();

        // Default to `main`.
        let (mode, targets) = args.resolve_native_targets(&linked).unwrap();
        assert!(matches!(
            mode,
            baml_cranelift::PackMode::Single { func, .. } if func == targets[0].func_id
        ));
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].display_name, "main");

        // Subcommand mode.
        args.functions = vec!["add".into(), "mul".into()];
        let (mode, targets) = args.resolve_native_targets(&linked).unwrap();
        let baml_cranelift::PackMode::Subcommands(specs) = mode else {
            panic!("expected PackMode::Subcommands");
        };
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].func, targets[0].func_id);
        assert_eq!(specs[0].subcommand_name, "add");
        assert_eq!(specs[1].func, targets[1].func_id);
        assert_eq!(specs[1].subcommand_name, "mul");
        assert_eq!(targets.len(), 2);

        // Duplicate subcommand rejected for executables...
        args.functions = vec!["add".into(), "user.add".into()];
        let err = args.resolve_native_targets(&linked).unwrap_err();
        assert!(format!("{err}").contains("share subcommand name"), "{err}");

        // ...but allowed for `--shared` libraries (no CLI subcommand dispatch).
        args.shared = true;
        let (_, shared_targets) = args.resolve_native_targets(&linked).unwrap();
        assert_eq!(shared_targets.len(), 2);
        args.shared = false;

        // Unknown function suggests similar names.
        args.functions = vec!["mull".into()];
        let err = args.resolve_native_targets(&linked).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("Did you mean"), "{msg}");
        assert!(msg.contains("mul"), "{msg}");
    }

    #[test]
    fn test_build_binary_shared_requires_native_and_parses_with_target() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: PackArgs,
        }

        let mut args = pack_args();
        args.vm = true;
        args.shared = true;
        let err = args.validate_flags().unwrap_err();
        assert!(err.is::<crate::UsageError>(), "expected UsageError: {err}");
        let msg = format!("{err}");
        assert!(msg.contains("--shared"), "got: {msg}");
        assert!(msg.contains("--native"), "got: {msg}");

        // Bare `baml build --shared` works because native is the default.
        let mut default_shared = pack_args();
        default_shared.shared = true;
        assert_eq!(
            default_shared.validate_flags().unwrap(),
            BuildBackend::Native
        );

        let parsed = Wrapper::try_parse_from([
            "baml-pack",
            "--native",
            "--shared",
            "--target",
            "x86_64-unknown-linux-gnu",
        ])
        .unwrap();
        assert!(parsed.args.native);
        assert!(parsed.args.shared);
        assert_eq!(
            parsed.args.target_triple.as_deref(),
            Some("x86_64-unknown-linux-gnu")
        );
        parsed.args.validate_flags().unwrap();
    }

    #[test]
    fn test_default_shared_output_path_matches_target() {
        assert_eq!(
            default_shared_output_path("my_pkg", "x86_64-unknown-linux-gnu"),
            PathBuf::from("libmy_pkg.so")
        );
        assert_eq!(
            default_shared_output_path("libmy_pkg", "aarch64-unknown-linux-musl"),
            PathBuf::from("libmy_pkg.so")
        );
        assert_eq!(
            default_shared_output_path("my_pkg", "aarch64-apple-darwin"),
            PathBuf::from("libmy_pkg.dylib")
        );
        assert_eq!(
            default_shared_output_path("my_pkg", "x86_64-pc-windows-msvc"),
            PathBuf::from("my_pkg.dll")
        );
    }

    #[test]
    fn test_target_wasm32_selects_raw_wasm_backend_and_validates_conflicts() {
        let mut raw = pack_args();
        raw.target_triple = Some("wasm32-unknown-unknown".into());
        assert_eq!(raw.validate_flags().unwrap(), BuildBackend::WasmRaw);

        // `--target wasm32-unknown-unknown` allows `--wasm-opt`.
        let mut raw_opt = pack_args();
        raw_opt.target_triple = Some("wasm32-unknown-unknown".into());
        raw_opt.wasm_opt = true;
        assert_eq!(raw_opt.validate_flags().unwrap(), BuildBackend::WasmRaw);

        // `--target wasm32-unknown-unknown --wasm` selects the JS+Wasm bundle.
        let mut with_wasm = pack_args();
        with_wasm.target_triple = Some("wasm32-unknown-unknown".into());
        with_wasm.wasm = true;
        assert_eq!(with_wasm.validate_flags().unwrap(), BuildBackend::Wasm);

        // `--target wasm32-unknown-unknown --recipe cloudflare-workers` selects the recipe.
        let mut with_recipe = pack_args();
        with_recipe.target_triple = Some("wasm32-unknown-unknown".into());
        with_recipe.recipe = Some(crate::recipe::Recipe::CloudflareWorkers);
        assert_eq!(
            with_recipe.validate_flags().unwrap(),
            BuildBackend::Recipe(crate::recipe::Recipe::CloudflareWorkers)
        );

        // Conflicting `--target wasm32-unknown-unknown --native` fails.
        let mut conflict_native = pack_args();
        conflict_native.target_triple = Some("wasm32-unknown-unknown".into());
        conflict_native.native = true;
        assert!(conflict_native.validate_flags().is_err());

        // Conflicting `--target wasm32-unknown-unknown --vm` fails.
        let mut conflict_vm = pack_args();
        conflict_vm.target_triple = Some("wasm32-unknown-unknown".into());
        conflict_vm.vm = true;
        assert!(conflict_vm.validate_flags().is_err());

        // Conflicting `--target x86_64-unknown-linux-musl --wasm` fails.
        let mut conflict_cross = pack_args();
        conflict_cross.target_triple = Some("x86_64-unknown-linux-musl".into());
        conflict_cross.wasm = true;
        assert!(conflict_cross.validate_flags().is_err());
    }
}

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
// The output is a native executable (or shared library / WebAssembly module)
// compiled from MIR with Cranelift or the WASM backend and linked against
// `bex2_runtime`.

#![allow(clippy::print_stderr)]

use std::{
    collections::HashMap,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::{FuncId, FuncKey, mir::MirFunctionKind};
use baml_cranelift::PackMode;
use baml_db::{ProjectDatabase, ProjectDiagnostics, SourceRoot};
use baml_mir_linker::{LinkedMirProgram, PackageKind};
use clap::Args;
use serde::Serialize;

use crate::{
    native_build::{Artifact, NativeBuildConfig, NativeBuildProfile, Program},
    native_link::{self, WASM_TARGET_TRIPLE},
    output::{Command, CommandContext, Outcome, Report, Style},
    project_load::{Scope, validate_file_project_flags},
    project_session::CLI_OPT_LEVEL,
    recipe::Recipe,
    reporter::Reporter,
    rust::RustOptions,
};

pub(crate) fn validate_help_param_names<'a>(
    function_name: &str,
    param_names: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    if param_names.into_iter().any(|name| name == "help") {
        anyhow::bail!(
            "Target `{function_name}` declares a parameter named `help`, \
             which collides with the auto-derived `--help` flag. \
             Rename this parameter to be used as an entry point."
        );
    }
    Ok(())
}

/// Shared native build/linking flags flattened into `build`, `run`, and `test`.
#[derive(Args, Clone, Debug, Default)]
pub struct NativeBuildFlags {
    #[command(flatten)]
    pub rust: RustOptions,

    /// Path to prebuilt `libbex2_runtime.a` (or `bex2_runtime.lib`) for
    /// native linking.
    #[arg(long, value_name = "PATH", hide = true)]
    pub runtime_lib: Option<PathBuf>,

    /// Directory containing prebuilt native stdlib static archives
    /// (`libstd_*.a` / `std_*.lib`) for native linking.
    #[arg(long, value_name = "DIR", hide = true)]
    pub std_lib_dir: Option<PathBuf>,
}

impl NativeBuildFlags {
    pub(crate) fn validate(&self, enabled: bool) -> Result<()> {
        self.rust
            .require("native, `--wasm`, or `--recipe`", enabled)?;
        if !enabled {
            if self.runtime_lib.is_some() {
                crate::usage_bail!(
                    "`--runtime-lib` can only be used with native, `--wasm`, or `--recipe` builds."
                );
            }
            if self.std_lib_dir.is_some() {
                crate::usage_bail!(
                    "`--std-lib-dir` can only be used with native, `--wasm`, or `--recipe` builds."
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
            runtime_lib: self.runtime_lib.as_deref(),
            std_lib_dir: self.std_lib_dir.as_deref(),
            rust: self.rust,
            for_macros: false,
            ignore_env: false,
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

/// Load and link a standalone `--file` or project to an unoptimized (`O0`)
/// [`LinkedMirProgram`], for a [`Program`] that has only what the caller needs of it.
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
pub(crate) fn compile_temp_native_exe(
    prefix: &str,
    bin_stem: &str,
    program: &Program<'_>,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<TempNativeExe> {
    let temp_dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .context("failed to create temporary directory for native build")?;
    let target_triple = native_link::host_target_triple();
    let path = temp_dir
        .path()
        .join(format!("{bin_stem}{}", std::env::consts::EXE_SUFFIX));
    let config = native_flags.build_config(&target_triple, NativeBuildProfile::Dev, reporter);
    program.build(&Artifact::Executable, &path, &config)?;
    Ok(TempNativeExe {
        _temp_dir: temp_dir,
        path,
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

    /// Target triple for the built executable or shared library.
    ///
    /// Defaults to the host platform.
    #[arg(long = "target", value_name = "TRIPLE", help_heading = "Build options")]
    pub target_triple: Option<String>,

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
    pub recipe: Option<Recipe>,

    /// Optimize the linked `.wasm` binary with `wasm-opt -Os` (requires `--wasm`
    /// or a WebAssembly `--recipe`).
    #[arg(long, help_heading = "Build options")]
    pub wasm_opt: bool,

    /// Build a shared library (`.so`, `.dylib`, or `.dll`) instead of an
    /// executable (needs no `main` entrypoint).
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

/// One resolved entry point for `baml build` / `baml run`,
/// resolved directly from [`LinkedMirProgram`].
#[derive(Debug, Clone)]
pub(crate) struct ResolvedNativeTarget {
    pub(crate) func_id: FuncId,
    pub(crate) qualified_name: String,
    pub(crate) display_name: String,
    pub(crate) subcommand_name: String,
    pub(crate) is_root_pkg: bool,
}

impl ResolvedNativeTarget {
    /// The command line that runs only this function.
    pub(crate) fn entry(&self) -> PackMode {
        PackMode::Single {
            func: self.func_id,
            display_name: self.display_name.clone(),
        }
    }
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
    Wasm,
    /// Raw `.wasm` binary only (`baml build --target wasm32-unknown-unknown`),
    /// without JS loader or `.d.mts` companions.
    WasmRaw,
    Recipe(Recipe),
}

/// The checked program that `baml build` packages.
struct Input<'db> {
    db: &'db ProjectDatabase,
    root: SourceRoot,
    linked: LinkedMirProgram,
    /// The output's name, unless `--output` gives one.
    basename: String,
}

/// What `baml build` made, for its report.
struct Packed {
    path: PathBuf,
    kind: &'static str,
    size_bytes: u64,
    summary: String,
}

fn file_name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name().unwrap_or_default().to_string_lossy()
}

impl PackArgs {
    fn resolve_backend(&self) -> Result<BuildBackend> {
        let target_is_wasm = self.target_triple.as_deref() == Some(WASM_TARGET_TRIPLE);
        if let Some(recipe) = self.recipe {
            if let Some(triple) = self.target_triple.as_deref()
                && triple != WASM_TARGET_TRIPLE
            {
                crate::usage_bail!(
                    "`--recipe {recipe}` only supports `--target {}`, got `{triple}`.",
                    WASM_TARGET_TRIPLE
                );
            }
            Ok(BuildBackend::Recipe(recipe))
        } else if self.wasm {
            if let Some(triple) = self.target_triple.as_deref()
                && triple != WASM_TARGET_TRIPLE
            {
                crate::usage_bail!(
                    "`--wasm` only supports `--target {}`, got `{triple}`.",
                    WASM_TARGET_TRIPLE
                );
            }
            Ok(BuildBackend::Wasm)
        } else if target_is_wasm {
            Ok(BuildBackend::WasmRaw)
        } else {
            Ok(BuildBackend::Native)
        }
    }

    fn run_with_reporter(&self, reporter: &Reporter) -> Result<Outcome<PackReport>> {
        let backend = self.validate_flags()?;
        let is_native = backend == BuildBackend::Native;
        let target = if is_native {
            self.resolved_native_target_triple()?
        } else {
            WASM_TARGET_TRIPLE.to_string()
        };
        let is_cross = is_native && target != native_link::host_target_triple();
        crate::macros::configure(self.native_flags.rust, is_cross);
        let refused = match backend {
            BuildBackend::Native | BuildBackend::Wasm => "cannot pack: compilation errors found",
            BuildBackend::WasmRaw | BuildBackend::Recipe(_) => {
                "cannot build: compilation errors found"
            }
        };
        let (db, root, linked, needs_format_hint) = load_linked_mir_unoptimized(
            self.file.as_deref(),
            self.project_dir.as_deref(),
            refused,
        )?;
        if needs_format_hint {
            reporter.warning(crate::run_command::FORMAT_HINT);
        }
        let input = Input {
            db: &db,
            root,
            linked,
            basename: self.resolve_output_basename()?,
        };
        let packed = match backend {
            BuildBackend::Native if self.shared => {
                self.pack_shared_library(input, &target, reporter)
            }
            BuildBackend::Native => self.pack_executable(input, &target, reporter),
            BuildBackend::Wasm => self.pack_wasm(input, reporter),
            BuildBackend::WasmRaw => self.pack_raw_wasm(input, reporter),
            BuildBackend::Recipe(recipe) => self.pack_recipe(recipe, input, reporter),
        }?;
        reporter.finish("Finished", packed.summary);
        Ok(Outcome::ok(PackReport::Artifact {
            artifact_path: packed.path,
            kind: packed.kind,
            target,
            backend: if is_native { "native" } else { "wasm" },
            size_bytes: packed.size_bytes,
        }))
    }

    /// The program that runs the requested targets, and a label for them.
    fn entry_program<'db>(&self, input: Input<'db>) -> Result<(Program<'db>, String)> {
        let Input {
            db, root, linked, ..
        } = input;
        let (entry, targets) = self.resolve_native_targets(&linked)?;
        validate_native_help_params(&linked, &targets)?;
        let label = format_target_label(&targets, |t| (&t.display_name, &t.subcommand_name));
        let program = Program::with_entry(db, root, linked, entry, CLI_OPT_LEVEL);
        Ok((program, label))
    }

    fn pack_shared_library(
        &self,
        input: Input<'_>,
        target: &str,
        reporter: &Reporter,
    ) -> Result<Packed> {
        let Input {
            db,
            root,
            linked,
            basename,
        } = input;
        let requested = if self.target.is_some() || !self.functions.is_empty() {
            self.resolve_native_targets(&linked)?.1
        } else {
            Vec::new()
        };
        let requested_funcs: Vec<FuncId> = requested.iter().map(|t| t.func_id).collect();
        let plan = crate::boundary_manifest::plan_exports_for_targets(
            &linked,
            self.export_packages.as_deref(),
            (!requested.is_empty()).then_some(requested_funcs.as_slice()),
        );
        for target in &requested {
            plan.require(target.func_id, &target.display_name)?;
        }
        let manifest = crate::boundary_manifest::manifest_json(&linked, &plan);
        let program = Program::new(db, root, linked, plan.roots(), None, CLI_OPT_LEVEL);
        let path = self
            .output
            .clone()
            .unwrap_or_else(|| default_shared_output_path(&basename, target));
        reporter.spin("Packaging", &basename);
        let artifact = Artifact::SharedLibrary {
            manifest: &manifest,
            boundary_lib: self.boundary_lib.as_deref(),
        };
        let config = self
            .native_flags
            .build_config(target, NativeBuildProfile::Release, reporter);
        let built = program.build(&artifact, &path, &config)?;
        Ok(Packed {
            summary: format!("{} [{basename}, {target}, native, shared]", path.display()),
            path,
            kind: "shared-library",
            size_bytes: built.size_bytes,
        })
    }

    fn pack_executable(
        &self,
        input: Input<'_>,
        target: &str,
        reporter: &Reporter,
    ) -> Result<Packed> {
        let path = self
            .output
            .clone()
            .unwrap_or_else(|| default_output_path(&input.basename, target));
        let (program, label) = self.entry_program(input)?;
        reporter.spin("Packaging", &label);
        let config = self
            .native_flags
            .build_config(target, NativeBuildProfile::Release, reporter);
        let built = program.build(&Artifact::Executable, &path, &config)?;
        Ok(Packed {
            summary: format!("{} [{label}, {target}, native]", path.display()),
            path,
            kind: "executable",
            size_bytes: built.size_bytes,
        })
    }

    /// `.wasm` + `.mjs` + `.d.mts`, or with `--wasm-embed` the last two.
    fn pack_wasm(&self, input: Input<'_>, reporter: &Reporter) -> Result<Packed> {
        let basename = input.basename.clone();
        let output_base = self
            .output
            .clone()
            .unwrap_or_else(|| PathBuf::from(&basename));
        let (program, label) = self.entry_program(input)?;
        reporter.spin("Packaging", format!("{label} (wasm)"));
        let packed = crate::wasm_build::pack_wasm_artifacts(
            &program,
            &output_base,
            &basename,
            self.wasm_embed,
            self.wasm_opt,
            &self.native_flags,
            reporter,
        )?;
        let embedded = if self.wasm_embed {
            "embedded gzip, "
        } else {
            ""
        };
        let companions: Vec<_> = [&packed.wasm_path, &packed.compiler_wasm_path]
            .into_iter()
            .flatten()
            .chain([&packed.dts_path])
            .map(|path| file_name(path))
            .collect();
        Ok(Packed {
            summary: format!(
                "{} ({embedded}+ {}) [{label}, wasm32]",
                packed.entrypoint_mjs.display(),
                companions.join(", "),
            ),
            path: packed.entrypoint_mjs,
            kind: "wasm",
            size_bytes: packed.size_bytes,
        })
    }

    /// Only the `.wasm` (`--target wasm32-unknown-unknown`).
    fn pack_raw_wasm(&self, input: Input<'_>, reporter: &Reporter) -> Result<Packed> {
        let path = self
            .output
            .clone()
            .unwrap_or_else(|| PathBuf::from(format!("{}.wasm", input.basename)));
        let (program, label) = self.entry_program(input)?;
        reporter.spin("Building", format!("{label} ({WASM_TARGET_TRIPLE})"));
        let size_bytes = crate::wasm_build::pack_raw_wasm(
            &program,
            &path,
            self.wasm_opt,
            &self.native_flags,
            reporter,
        )?;
        Ok(Packed {
            summary: format!("{} [{label}, {WASM_TARGET_TRIPLE}]", path.display()),
            path,
            kind: "wasm",
            size_bytes,
        })
    }

    fn pack_recipe(&self, recipe: Recipe, input: Input<'_>, reporter: &Reporter) -> Result<Packed> {
        let Input {
            db,
            root,
            linked,
            basename,
        } = input;
        let (roots, entry) = crate::recipe::recipe_targets(
            &linked,
            recipe,
            self.target.as_deref(),
            &self.functions,
        )?;
        let program = Program::new(db, root, linked, roots, entry, CLI_OPT_LEVEL);
        let dest_dir = self
            .output
            .clone()
            .unwrap_or_else(|| PathBuf::from(recipe.default_destination()));
        match recipe {
            Recipe::CloudflareWorkers => {
                reporter.spin("Building", format!("{basename} ({recipe})"));
                let built = crate::recipe::build_cloudflare_workers_recipe(
                    &program,
                    &dest_dir,
                    &basename,
                    self.target.as_deref(),
                    NativeBuildProfile::Release,
                    self.wasm_opt,
                    &self.native_flags,
                    reporter,
                )?;
                Ok(Packed {
                    summary: format!(
                        "{} (+ {}) [{recipe}, wasm32]",
                        dest_dir.display(),
                        file_name(&built.wasm_path),
                    ),
                    path: built.entrypoint,
                    kind: "cloudflare-workers",
                    size_bytes: built.size_bytes,
                })
            }
            Recipe::NodeWasm => {
                let output_base = if dest_dir.extension().is_some_and(|e| e == "mjs") {
                    dest_dir
                } else {
                    std::fs::create_dir_all(&dest_dir).with_context(|| {
                        format!("failed to create output directory {}", dest_dir.display())
                    })?;
                    dest_dir.join(&basename)
                };
                let prog_name = output_base
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&basename);
                reporter.spin("Building", format!("{prog_name} ({recipe})"));
                let packed = crate::wasm_build::pack_wasm_artifacts(
                    &program,
                    &output_base,
                    prog_name,
                    false,
                    self.wasm_opt,
                    &self.native_flags,
                    reporter,
                )?;
                let wasm_note = packed
                    .wasm_path
                    .as_deref()
                    .map(|path| format!(" (+ {})", file_name(path)))
                    .unwrap_or_default();
                Ok(Packed {
                    summary: format!(
                        "{}{wasm_note} [{recipe}, wasm32]",
                        packed.entrypoint_mjs.display()
                    ),
                    path: packed.entrypoint_mjs,
                    kind: "node-wasm",
                    size_bytes: packed.size_bytes,
                })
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
                WASM_TARGET_TRIPLE
            );
        }
        if self.shared && !is_native {
            crate::usage_bail!("`--shared` cannot be combined with `--wasm` or `--recipe`.");
        }
        if !self.shared && self.boundary_lib.is_some() {
            crate::usage_bail!("`--boundary-lib` can only be used with `--shared`.");
        }
        if !self.shared && self.export_packages.is_some() {
            crate::usage_bail!("`--export-packages` can only be used with `--shared`.");
        }
        self.native_flags.validate(true)?;
        if self.telemetry.embed_telemetry {
            crate::usage_bail!("`--embed-telemetry` is not supported yet.");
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

    fn resolved_native_target_triple(&self) -> Result<String> {
        match self.target_triple.as_deref() {
            Some(target) => Ok(validate_release_target_triple(target)?.to_string()),
            None => Ok(native_link::host_target_triple()),
        }
    }

    /// Resolve native targets directly against [`LinkedMirProgram`].
    fn resolve_native_targets(
        &self,
        linked: &LinkedMirProgram,
    ) -> Result<(PackMode, Vec<ResolvedNativeTarget>)> {
        resolve_native_targets_with_options(
            linked,
            self.target.as_deref(),
            &self.functions,
            !self.shared,
        )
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
) -> Result<(PackMode, Vec<ResolvedNativeTarget>)> {
    resolve_native_targets_with_options(linked, target, functions, true)
}

pub(crate) fn resolve_native_targets_with_options(
    linked: &LinkedMirProgram,
    target: Option<&str>,
    functions: &[String],
    require_unique_subcommands: bool,
) -> Result<(PackMode, Vec<ResolvedNativeTarget>)> {
    let callables = collect_native_callables(linked);

    let single = if let Some(target) = target {
        Some(resolve_one_native(&callables, target)?)
    } else if functions.is_empty() {
        use crate::run_command::ENTRY_POINT;
        let Some(resolved) = find_native_callable(&callables, ENTRY_POINT)? else {
            crate::usage_bail!(
                "no target specified and there is no `{ENTRY_POINT}` to default to. Pass a \
                 positional `<TARGET>` to pack one function as the binary's only entry \
                 point, or one or more `-f <NAME>` flags to pack a subcommand binary."
            );
        };
        Some(resolved)
    } else {
        None
    };
    if let Some(resolved) = single {
        return Ok((resolved.entry(), vec![resolved]));
    }

    let resolved = functions
        .iter()
        .map(|func| resolve_one_native(&callables, func))
        .collect::<Result<Vec<_>>>()?;
    Ok((
        subcommands(&resolved, require_unique_subcommands)?,
        resolved,
    ))
}

/// A command line with one subcommand for each of `targets`.
pub(crate) fn subcommands(
    targets: &[ResolvedNativeTarget],
    require_unique: bool,
) -> Result<PackMode> {
    if require_unique {
        check_unique_subcommand_names(targets, |t| (&t.subcommand_name, &t.display_name))?;
    }
    let specs = targets
        .iter()
        .map(|t| baml_cranelift::PackTargetSpec {
            func: t.func_id,
            display_name: t.display_name.clone(),
            subcommand_name: t.subcommand_name.clone(),
        })
        .collect();
    Ok(PackMode::Subcommands(specs))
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
    if native_link::is_windows_msvc(target_triple) {
        with_suffix(default_basename, ".exe")
    } else {
        PathBuf::from(default_basename)
    }
}

/// `name` ending in `suffix`. What follows another dot in `name` stays, so
/// `tool.v1` and `tool.v2` give two files.
fn with_suffix(name: &str, suffix: &str) -> PathBuf {
    let stem = name.strip_suffix(suffix).unwrap_or(name);
    PathBuf::from(format!("{stem}{suffix}"))
}

fn default_shared_output_path(default_basename: &str, target_triple: &str) -> PathBuf {
    if native_link::is_windows_msvc(target_triple) {
        return with_suffix(default_basename, ".dll");
    }
    let suffix = if target_triple.contains("apple-darwin") {
        ".dylib"
    } else {
        ".so"
    };
    let stem = default_basename
        .strip_prefix("lib")
        .unwrap_or(default_basename);
    with_suffix(&format!("lib{stem}"), suffix)
}
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_args() -> PackArgs {
        PackArgs {
            telemetry: Default::default(),
            compiler: crate::commands::CompilerArgs::default(),
            target: None,
            functions: Vec::new(),
            file: None,
            output: None,
            target_triple: None,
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

    // ── Flag validation ───────────────────────────────────────────────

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
    fn default_windows_output_keeps_the_whole_name() {
        let target = "x86_64-pc-windows-msvc";
        assert_eq!(
            default_output_path("tool.v1", target),
            PathBuf::from("tool.v1.exe")
        );
        assert_eq!(
            default_shared_output_path("tool.v1", target),
            PathBuf::from("tool.v1.dll")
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
        let err = load_linked_mir_unoptimized(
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
        let err = load_linked_mir_unoptimized(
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

    // ── Native flag validation & LinkedMirProgram target resolution ──

    #[test]
    fn test_build_binary_defaults_to_native() {
        let args = pack_args();
        assert_eq!(args.validate_flags().unwrap(), BuildBackend::Native);
    }

    #[test]
    fn test_build_binary_native_rejects_embed_telemetry() {
        let mut args = pack_args();
        args.telemetry.embed_telemetry = true;
        let err = args.validate_flags().unwrap_err();
        assert!(err.is::<crate::UsageError>(), "expected UsageError: {err}");
        let msg = format!("{err}");
        assert!(msg.contains("--embed-telemetry"), "got: {msg}");
    }

    #[test]
    fn test_build_binary_runtime_lib_flag_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: PackArgs,
        }
        let parsed = Wrapper::try_parse_from([
            "baml-pack",
            "main",
            "--runtime-lib",
            "/opt/libbex2_runtime.a",
        ])
        .unwrap();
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
        args.file = Some(file);
        let (_, _, linked, _) = load_linked_mir_unoptimized(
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
    fn test_build_binary_shared_parses_with_target() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: PackArgs,
        }

        // Bare `baml build --shared` works because native is the default.
        let mut default_shared = pack_args();
        default_shared.shared = true;
        assert_eq!(
            default_shared.validate_flags().unwrap(),
            BuildBackend::Native
        );

        let parsed = Wrapper::try_parse_from([
            "baml-pack",
            "--shared",
            "--target",
            "x86_64-unknown-linux-gnu",
        ])
        .unwrap();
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
        with_recipe.recipe = Some(Recipe::CloudflareWorkers);
        assert_eq!(
            with_recipe.validate_flags().unwrap(),
            BuildBackend::Recipe(Recipe::CloudflareWorkers)
        );

        // Conflicting `--target x86_64-unknown-linux-musl --wasm` fails.
        let mut conflict_cross = pack_args();
        conflict_cross.target_triple = Some("x86_64-unknown-linux-musl".into());
        conflict_cross.wasm = true;
        assert!(conflict_cross.validate_flags().is_err());
    }
}

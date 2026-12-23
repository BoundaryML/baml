#![allow(clippy::print_stderr)]

use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, anyhow};
use baml_db::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRoot};
use baml_exec::log_output::{LogFilter, LogOutput};
use bex_engine::{
    BexEngine, FunctionCallContext, FunctionCallContextBuilder, UserFunctionCatalog,
    UserFunctionInfo, logger::TraceLogger,
};
// `surface_clap_error` is defined later in this file.
use clap::Args;
use sys_native::CallId;

use crate::{
    output::{CommandContext, RawCommand, Report, Style},
    project_load::{
        find_project_root_from, is_in_project, one_project_dir, resolve_standalone_file,
        validate_file_project_flags, workspace_db,
    },
    project_session::ProjectSession,
    reporter::Reporter,
};

// ============================================================================
// Script expansion types
// ============================================================================

/// Parsed script body from `[scripts]` in `baml.toml`.
#[derive(Debug, Clone)]
struct ScriptExpansion {
    /// --function value, if present in the script body.
    function: Option<String>,
    /// Arguments after `--` in the script body.
    extra_args: Vec<String>,
}

/// Signals cancel the root call; the first one first prints where every task
/// is, so a run interrupted because it hung says why.
fn install_interrupts(
    rt: &tokio::runtime::Runtime,
    engine: &Arc<BexEngine>,
) -> Result<baml_exec::Interrupts> {
    let _guard = rt.enter();
    let engine = Arc::clone(engine);
    let report: baml_exec::InterruptReport = Box::new(move || {
        let engine = Arc::clone(&engine);
        Box::pin(async move { print_task_report(&engine).await })
    });
    baml_exec::Interrupts::install_with_report(Some(report))
        .context("failed to install signal handlers")
}

/// Print every unfinished task's stack, what it waits for, and any deadlock.
async fn print_task_report(engine: &Arc<BexEngine>) {
    match engine.task_report().await {
        Some(report) if report.is_empty() => {}
        Some(report) => eprint!("\ninterrupted: {report}"),
        None => eprintln!("\ninterrupted: could not pause every task to report where it is"),
    }
}

/// A failed run ended the process with a panic when one escaped a root call.
fn failure_status(engine: &BexEngine) -> bex_engine::ProcessStatus {
    if engine.root_panicked() {
        bex_engine::ProcessStatus::Panicked
    } else {
        bex_engine::ProcessStatus::Error
    }
}

fn report_unhandled_spawn_errors(engine: &BexEngine, reporter: &Reporter) -> bool {
    let mut failed = false;
    for report in engine.take_unhandled_spawn_errors() {
        if report.cancelled {
            let error = report.into_engine_error();
            reporter.warning(format_args!("cancelled spawned task failed: {error}"));
        } else {
            let error = report.into_engine_error();
            crate::reporter::print_error(format_args!("unhandled spawned task failed: {error}"));
            failed = true;
        }
    }
    failed
}

/// Parse a script body (as pre-split tokens) into its components.
///
/// Tokens are `baml run` arguments without the `baml run` prefix.
/// They come from the `[scripts]` section of `baml.toml`, which supports two
/// forms (following the same convention as Cargo's `[alias]`):
///
/// **String form** — tokenized via `split_whitespace` (no shell-style quoting):
/// ```toml
/// [scripts]
/// Backfill = "--function scripts.Backfill -- --verbose=true"
/// ```
///
/// **Array form** — each element is one argument, so values with spaces work:
/// ```toml
/// [scripts]
/// Backfill = ["--function", "scripts.Backfill", "--", "--name", "Ada Lovelace"]
/// ```
fn parse_script_body(tokens: &[String]) -> Result<ScriptExpansion> {
    let mut function = None;
    let mut extra_args = Vec::new();
    let mut after_separator = false;
    let mut i = 0;

    while i < tokens.len() {
        let token = tokens[i].as_str();
        // BEP-027 §"Scripts in `baml.toml`": only the *first* `--` is the
        // separator; subsequent literal `--` tokens pass through as
        // ordinary post-`--` content so a script can legitimately pass a
        // `--` token to the target if it wants.
        if token == "--" && !after_separator {
            after_separator = true;
            i += 1;
            continue;
        }
        if after_separator {
            extra_args.push(token.to_string());
            i += 1;
            continue;
        }

        // Pre-separator: only `--function <value>` is recognized as a
        // run-verb flag inside a script body in v1. Other run-verb flags
        // (`--json-args`, `--include-generated`, etc.) are deliberately rejected
        // here rather than silently dropped — the toml loader is the
        // last chance to surface a typo before the script runs.
        if token == "--function" {
            i += 1;
            if i < tokens.len() {
                function = Some(tokens[i].clone());
                i += 1;
            } else {
                anyhow::bail!("script body has `--function` without a value");
            }
            continue;
        }

        if let Some(stripped) = token.strip_prefix("--") {
            anyhow::bail!(
                "unknown run-verb flag `--{stripped}` in script body. \
                 Only `--function <name>` is recognized before `--`; \
                 put target arguments after `--`."
            );
        }

        anyhow::bail!(
            "unexpected token `{token}` in script body. \
             Script bodies have the shape `[--function <name>] [-- <target-args>...]`."
        );
    }

    Ok(ScriptExpansion {
        function,
        extra_args,
    })
}

// ============================================================================
// CLI Args
// ============================================================================

/// The function `run` and `pack` use when no target is named.
pub(crate) const ENTRY_POINT: &str = "main";

/// Run a BAML function, script, or expression.
///
/// Choose one execution mode: a positional function or script, one or more
/// `--function` targets, or an inline `--expression`. Function parameters come
/// after `--` and are parsed by an auto-generated CLI based on each signature.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Use `baml run <target> -- --help` to display the target's generated arguments.

Examples:
  Run a function:
    baml run main -- --name Ada

  Run multiple functions:
    baml run --function Extract -- Extract --text input.txt

  Evaluate an expression:
    baml run -e '1 + 2'

  Run a standalone file:
    baml run --file script.baml

  List available targets:
    baml run --list

  Run the web app of a workspace:
    baml run -p web")]
pub struct RunArgs {
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    #[command(flatten)]
    pub package: crate::project_load::PackageArg,

    /// Function or script to run as the sole entry point.
    ///
    /// Defaults to `main` when the project or file has one. Mutually exclusive with `--function` and `--expression`.
    #[arg(value_name = "TARGET")]
    pub target: Option<String>,

    /// Add a function to the generated target CLI. Repeatable.
    ///
    /// Unlike a positional target, `--function` always creates a subcommand
    /// after `--`, even when passed once. Mutually exclusive with `<TARGET>`
    /// and `--expression`.
    #[arg(
        short = 'f',
        long = "function",
        value_name = "NAME",
        help_heading = "Target options"
    )]
    pub functions: Vec<String>,

    /// Evaluate a BAML expression.
    ///
    /// Optionally, combine with `--file` or `--project-dir` to make existing BAML
    /// functions available to the expression.
    ///
    /// Use `-e @file` to read an expression from a file or `-e -` for standard
    /// input. Mutually exclusive with `<TARGET>` and `--function`.
    #[arg(
        short = 'e',
        long = "expression",
        allow_hyphen_values = true,
        help_heading = "Target options"
    )]
    pub expression: Option<String>,

    /// Set process launch context from JSON; overrides BAML_CONTEXT.
    ///
    /// Accepts `distinct_id` (string or null) and `metadata` (a map whose values
    /// are strings, integers, floats, or booleans).
    ///
    /// Use `--context @file` to read JSON from a file or `--context -` for
    /// standard input.
    #[arg(
        long,
        env = baml_exec::CONTEXT_ENV,
        hide_env = true,
        value_name = "SOURCE",
        help_heading = "Target options"
    )]
    pub context: Option<String>,

    /// Watch the project's files and hot swap each save into the running
    /// program.
    #[arg(long, help_heading = "Target options", conflicts_with = "expression")]
    pub hot: bool,

    /// Load one standalone source file instead of discovering a project.
    ///
    /// Mutually exclusive with `--project-dir`.
    #[arg(long, value_name = "PATH", help_heading = "Project options")]
    pub file: Option<PathBuf>,

    /// List runnable targets (scripts, functions).
    #[arg(long, help_heading = "Target options")]
    pub list: bool,

    /// The global `--output-format`, set by [`RawCommand::run`]. Formats the
    /// returned value only: the program's own stdout passes through.
    #[arg(skip)]
    pub output_format: OutputFormat,

    /// Print BAML `log.*` events at or above this level: to stdout as text,
    /// to stderr when stdout is structured.
    #[arg(
        long = "log",
        env = baml_exec::log_output::LOG_ENV,
        value_enum,
        default_value_t = LogFilter::Info,
        ignore_case = true,
        value_name = "LEVEL",
        help = "Set the BAML log level; overrides BAML_LOG [default: info] [possible values: off, error, warn, info, debug, trace]",
        hide_default_value = true,
        hide_env = true,
        hide_possible_values = true,
        help_heading = "Run output options"
    )]
    pub log: LogFilter,

    #[command(flatten)]
    pub shutdown: crate::shutdown::ShutdownArgs,

    /// Include compiler-synthesized functions in `--list` output.
    #[arg(long, help_heading = "Run output options")]
    pub include_generated: bool,

    /// Compile and run natively via Cranelift (AOT) instead of the VM.
    #[arg(long, help_heading = "Build options")]
    pub native: bool,

    /// Compile and run as WebAssembly (via `baml_wasm` + `baml-lld` + Node.js).
    #[arg(long, help_heading = "Build options")]
    pub wasm: bool,

    /// Compile and run inside a named recipe environment (e.g. Cloudflare Workers).
    #[arg(
        long,
        value_enum,
        value_name = "RECIPE",
        hide_possible_values = true,
        help = "Compile and run inside a recipe environment [possible values: cloudflare-workers, node-wasm]",
        help_heading = "Build options"
    )]
    pub recipe: Option<crate::recipe::Recipe>,

    #[command(flatten)]
    pub native_flags: crate::pack_command::NativeBuildFlags,

    /// The global `--project-dir`, set by [`RawCommand::run`].
    #[arg(skip)]
    pub project_dir: Option<PathBuf>,

    /// Arguments for the generated target CLI.
    ///
    /// With `--function`, the first value is the target subcommand name.
    #[arg(last = true)]
    pub target_args: Vec<String>,
}

pub use baml_exec::OutputFormat;

// ============================================================================
// Main entry point
// ============================================================================

/// Compiled sources and recording metadata, without executing package init.
struct Prepared {
    db: ProjectDatabase,
    package: SourceRoot,
    program: bex_vm_types::Program,
    recording_root: PathBuf,
    recording_sources: Vec<(String, String)>,
    launch_context: btel_types::context::Context,
    /// Whether any source would change under `baml fmt`.
    needs_format_hint: bool,
}

struct ResolvedInvocation {
    function_name: String,
    argv: Vec<String>,
    args: baml_exec::ParsedTargetArgs,
}

impl Prepared {
    fn into_engine(self, argv: Vec<String>) -> Result<BexEngine> {
        let mut program = self.program;
        let build = crate::build_record::provider(
            &self.db,
            self.package,
            &mut program,
            btel_types::BuildOrigin::Run,
        );
        crate::runtime_telemetry::create_engine_with_context(
            program,
            argv,
            &self.recording_root,
            self.recording_sources,
            build,
            self.launch_context,
        )
        .context("failed to create engine")
    }
}

/// A standalone source loaded into its own workspace database.
pub(crate) struct StandaloneSource {
    pub(crate) db: ProjectDatabase,
    pub(crate) package: SourceRoot,
    file: PathBuf,
    /// The text compiled, which `--hot` compares later saves with.
    content: String,
    root: PathBuf,
    pub(crate) needs_format_hint: bool,
}

impl RunArgs {
    /// Where the logs of a run that renders its value as `format` go. They
    /// share the program's stdout as text. A structured stdout carries the
    /// program's own output and the returned value only, so there the logs
    /// are status.
    fn log_output(&self, format: OutputFormat) -> LogOutput {
        match format {
            OutputFormat::Text => LogOutput::passthrough(self.log, "run"),
            OutputFormat::Json => LogOutput::status(self.log, "run"),
        }
    }

    fn call_context(
        log_output: LogOutput,
        interrupts: &baml_exec::Interrupts,
    ) -> (FunctionCallContext, Option<TraceLogger>) {
        let builder =
            FunctionCallContextBuilder::new(CallId::next()).with_cancel_token(interrupts.token());
        log_output.call_context(builder)
    }

    /// Emit the "your code is unformatted" advisory. This is the one
    /// user-facing warning `baml run` keeps on successful execution.
    fn emit_format_hint_if_needed(reporter: &Reporter, needs_format_hint: bool) {
        if needs_format_hint {
            reporter.warning(FORMAT_HINT);
        }
    }

    fn launch_context(&self) -> Result<btel_types::context::Context> {
        self.context
            .as_deref()
            .map(|source| baml_exec::load_launch_context(source).context("invalid --context"))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    /// Point `--project-dir` at the package `-p`, or the folder, stands for.
    fn choose_package(&mut self) -> Result<()> {
        let name = self.package.package.as_deref();
        if self.file.is_some() {
            if name.is_some() {
                crate::usage_bail!("`--file` loads one file and no package; leave out `-p`.");
            }
            return Ok(());
        }
        // An expression that needs no package runs anywhere.
        if name.is_some() || self.expression.is_none() {
            self.project_dir = one_project_dir(self.project_dir.as_deref(), name, "baml run")?;
        }
        Ok(())
    }

    fn validate_stdin_consumer(&self, input_source: Option<&str>, input_flag: &str) -> Result<()> {
        baml_exec::ensure_single_stdin_consumer(
            self.context.as_deref(),
            "--context",
            input_source,
            input_flag,
        )
        .map_err(|error| crate::UsageError::new(error.to_string()).into())
    }
}

/// `run` owns stdout: the program's own output passes through untouched, and
/// the returned value follows it in the selected format.
impl RawCommand for RunArgs {
    fn run(&self, cx: &CommandContext) -> Result<crate::ExitCode> {
        let mut args = self.clone();
        args.project_dir.clone_from(&cx.project_dir);
        args.choose_package()?;
        args.output_format = match cx.format {
            crate::output::OutputFormat::Text => OutputFormat::Text,
            crate::output::OutputFormat::Json | crate::output::OutputFormat::Jsonl => {
                OutputFormat::Json
            }
        };
        args.run_with_reporter(&Reporter::new())
    }
}

impl RunArgs {
    fn run_with_reporter(&self, reporter: &Reporter) -> Result<crate::ExitCode> {
        if self.hot {
            // Before anything compiles: no caller may look through a function
            // a save can replace.
            baml_env::set_hotswap_enabled();
        }
        // Dispatch modes are mutually exclusive. Positional target /
        // `-f` (one or many) / `-e` all replace each other.
        let dispatch_modes: &[(&str, bool)] = &[
            ("`<target>`", self.target.is_some()),
            ("`-f`", !self.functions.is_empty()),
            ("`-e`", self.expression.is_some()),
        ];
        let used: Vec<&str> = dispatch_modes
            .iter()
            .filter_map(|(name, given)| given.then_some(*name))
            .collect();
        if used.len() > 1 {
            crate::usage_bail!(
                "{} are mutually exclusive dispatch modes — pick one.",
                used.join(" and ")
            );
        }

        // `--file` is the standalone-source alternative to `--project-dir`. Both
        // pointing at sources would be ambiguous (which one wins?), so
        // reject an explicit combination up front.
        validate_file_project_flags(self.file.as_deref(), self.project_dir.as_deref())?;

        if self.native && self.wasm {
            crate::usage_bail!("`--native` and `--wasm` are mutually exclusive.");
        }
        if self.native && self.recipe.is_some() {
            crate::usage_bail!("`--native` and `--recipe` are mutually exclusive.");
        }
        if (self.native || self.wasm || self.recipe.is_some()) && self.hot {
            crate::usage_bail!(
                "`--native`/`--wasm`/`--recipe` and `--hot` are mutually exclusive."
            );
        }
        self.native_flags
            .validate(self.native || self.wasm || self.recipe.is_some())?;
        if self.recipe.is_some() && self.expression.is_some() {
            crate::usage_bail!("`--recipe` cannot be combined with `-e`/`--expression`.");
        }

        if self.expression.is_some() && self.list {
            crate::usage_bail!(
                "`-e` is not compatible with `--list`. Expression mode \
                 evaluates an expression; `--list` enumerates targets — \
                 pick one."
            );
        }

        if let Some(expr_source) = &self.expression {
            self.validate_stdin_consumer(Some(expr_source), "--expression")?;
            // `-e -` reads stdin / `-e @file` reads file. Load once so
            // the engine compile and `argv[1]` see the same text.
            let expr_body = load_expression_source(expr_source)?;
            return if self.native || self.wasm {
                self.run_native_expression(&expr_body, reporter)
            } else {
                self.run_expression(&expr_body, reporter)
            };
        }

        // `--list` does not execute anything; always use the shared listing
        // path even when `--native` is passed.
        if self.list {
            let Prepared {
                db,
                package,
                program,
                ..
            } = self.load_and_compile()?;
            let catalog = UserFunctionCatalog::from_program(&program)?;
            // `--file` mode is hermetic — skip the project `[scripts]`
            // lookup the same way `run_single_target` does.
            let scripts = if self.file.is_some() {
                HashMap::new()
            } else {
                let (_toml_path, toml_content) = Self::project_toml(&db, package);
                Self::parse_scripts(&toml_content)
            };
            let namespaces = collect_namespaces(&catalog);
            let mut functions = catalog.user_functions();
            functions.sort_by(|a, b| a.display_name.cmp(&b.display_name));
            crate::output::write(
                self.output_format.into(),
                &TargetList {
                    functions,
                    scripts,
                    namespaces,
                    include_generated: self.include_generated,
                },
            )?;
            return Ok(crate::ExitCode::Success);
        }

        // Helpful redirect when the user typed a path as the positional
        // (e.g. `baml run baml_src/main.baml`). Positional `<TARGET>` is
        // always a function name; for a `.baml` source use `--file`.
        if let Some(target) = &self.target
            && looks_like_path(target)
        {
            crate::usage_bail!(
                "positional `<TARGET>` is a function name, not a file path. \
                 For a single-file source, use `--file {target}` and pass the \
                 function via `-f <NAME>`. For example:\n\
                 \n    `baml run --file {target} -f <NAME>`\n",
            );
        }

        if let Some(recipe) = self.recipe {
            return self.run_recipe(recipe, reporter);
        }

        if self.native || self.wasm {
            return self.run_native(reporter);
        }

        if self.target.is_none() && self.functions.is_empty() {
            return self.run_default_target(reporter);
        }

        if let Some(target) = &self.target {
            return self.run_single_target(target, reporter);
        }
        self.run_subcommand_targets(reporter)
    }

    // ========================================================================
    // Recipe execution (`baml run --recipe cloudflare-workers`)
    // ========================================================================

    fn run_recipe(
        &self,
        recipe: crate::recipe::Recipe,
        reporter: &Reporter,
    ) -> Result<crate::ExitCode> {
        if self.context.is_some() {
            crate::usage_bail!("`--context` is not supported with `--recipe` yet.");
        }
        let is_default = self.target.is_none() && self.functions.is_empty();
        let print_help = || {
            Self::print_run_help_to_stderr();
            Ok(crate::ExitCode::Failure)
        };
        if is_default
            && self.file.is_none()
            && find_project_root_from(self.project_dir.as_deref())?.is_none()
        {
            return print_help();
        }

        let (db, package, mut linked, needs_format_hint) =
            crate::pack_command::load_linked_mir_unoptimized(
                self.file.as_deref(),
                self.project_dir.as_deref(),
                "cannot run: compilation errors found",
            )?;
        Self::emit_format_hint_if_needed(reporter, needs_format_hint);

        let (resolved, effective_args) = if !self.functions.is_empty() {
            let (_, targets) =
                crate::pack_command::resolve_native_targets(&linked, None, &self.functions)?;
            let (chosen, rest) = if let Some(first) = self.target_args.first()
                && let Some(found) = targets
                    .iter()
                    .find(|t| t.subcommand_name == *first || t.display_name == *first)
            {
                (found.clone(), self.target_args[1..].to_vec())
            } else if targets.len() == 1 {
                (targets[0].clone(), self.target_args.clone())
            } else {
                crate::usage_bail!(
                    "pass the target function name after `--` when multiple `-f` targets are given"
                );
            };
            (chosen, rest)
        } else {
            let target = self.target.as_deref().unwrap_or(ENTRY_POINT);
            let callables = crate::pack_command::collect_native_callables(&linked);
            if is_default
                && self.file.is_none()
                && crate::pack_command::find_native_callable(&callables, ENTRY_POINT)?.is_none()
            {
                return print_help();
            }
            let found = if let Some(found) =
                crate::pack_command::find_native_callable(&callables, target)?
            {
                found
            } else if !target.ends_with(&format!(".{ENTRY_POINT}"))
                && let Some(found) = crate::pack_command::find_native_callable(
                    &callables,
                    &format!("{target}.{ENTRY_POINT}"),
                )?
            {
                found
            } else {
                return Err(
                    crate::pack_command::resolve_one_native(&callables, target).unwrap_err()
                );
            };
            (found, self.target_args.clone())
        };

        let roots = baml_cranelift::CompileRoots {
            funcs: vec![resolved.func_id],
            types: Vec::new(),
            globals: Vec::new(),
        };
        crate::native_build::optimize_for_roots(
            &mut linked,
            &roots,
            crate::project_session::CLI_OPT_LEVEL,
        );

        match recipe {
            crate::recipe::Recipe::CloudflareWorkers => {
                let (pkg, lf) = linked.func(resolved.func_id);
                let wasm_export_name = baml_wasm::format_func_display_name(&linked, *pkg, &lf.key);
                let guest_argv = self.build_argv(&resolved.display_name);
                crate::recipe::run_cloudflare_workers_recipe(
                    &db,
                    package,
                    &linked,
                    &roots,
                    &wasm_export_name,
                    resolved.func_id,
                    &effective_args,
                    &guest_argv,
                    matches!(self.output_format, OutputFormat::Json),
                    &self.native_flags,
                    reporter,
                )
            }
            crate::recipe::Recipe::NodeWasm => {
                let pack_mode = baml_cranelift::PackMode::Single {
                    func: resolved.func_id,
                    display_name: resolved.display_name.clone(),
                };
                let (output_override, forwarded_args) =
                    prepare_wasm_cli_args(&linked, &pack_mode, &effective_args)?;
                let effective_format = output_override.unwrap_or(self.output_format);
                let run_opts = crate::wasm_build::TempWasmRunOptions {
                    guest_argv: Some(self.build_argv(&resolved.display_name)),
                    output_format_json: matches!(effective_format, OutputFormat::Json),
                    opt_level: None,
                };
                let runner = crate::wasm_build::compile_temp_wasm_runner(
                    "baml-run-node-wasm-",
                    "baml_run_node_wasm",
                    &db,
                    package,
                    &linked,
                    &roots,
                    &pack_mode,
                    &self.native_flags,
                    &run_opts,
                    reporter,
                )?;
                let status = std::process::Command::new("node")
                    .arg(&runner.entry_mjs)
                    .args(&forwarded_args)
                    .stdin(std::process::Stdio::inherit())
                    .stdout(std::process::Stdio::inherit())
                    .stderr(std::process::Stdio::inherit())
                    .status()
                    .with_context(|| {
                        format!(
                            "failed to execute `node {}` (ensure Node.js 22+ is installed on PATH)",
                            runner.entry_mjs.display()
                        )
                    })?;
                drop(runner);
                if status.success() {
                    Ok(crate::ExitCode::Success)
                } else {
                    match status.code() {
                        Some(1) => Ok(crate::ExitCode::Failure),
                        Some(2) => Ok(crate::ExitCode::Usage),
                        Some(code) => std::process::exit(code),
                        None => Ok(crate::ExitCode::Failure),
                    }
                }
            }
        }
    }

    // ========================================================================
    // Native AOT execution (`baml run --native`)
    // ========================================================================

    fn run_native(&self, reporter: &Reporter) -> Result<crate::ExitCode> {
        let is_default = self.target.is_none() && self.functions.is_empty();
        let print_help = || {
            Self::print_run_help_to_stderr();
            Ok(crate::ExitCode::Failure)
        };
        if is_default && self.file.is_none() && !is_in_project(self.project_dir.as_deref())? {
            return print_help();
        }

        let (db, package, mut linked, needs_format_hint) =
            crate::pack_command::load_linked_mir_unoptimized(
                self.file.as_deref(),
                self.project_dir.as_deref(),
                "cannot run: compilation errors found",
            )?;

        if !self.functions.is_empty() {
            Self::emit_format_hint_if_needed(reporter, needs_format_hint);
            let (pack_mode, resolved) =
                crate::pack_command::resolve_native_targets(&linked, None, &self.functions)?;
            crate::pack_command::validate_native_help_params(&linked, &resolved)?;
            let roots = baml_cranelift::CompileRoots {
                funcs: resolved.iter().map(|r| r.func_id).collect(),
                types: Vec::new(),
                globals: Vec::new(),
            };
            crate::native_build::optimize_for_roots(
                &mut linked,
                &roots,
                crate::project_session::CLI_OPT_LEVEL,
            );
            let entry_token = self.target_args.first().map(String::as_str).unwrap_or("");
            return self.compile_and_exec_native(
                &db,
                package,
                &linked,
                &roots,
                &pack_mode,
                entry_token,
                &self.target_args,
                reporter,
            );
        }

        let target = self.target.as_deref().unwrap_or(ENTRY_POINT);
        let callables = crate::pack_command::collect_native_callables(&linked);
        let scripts = if self.file.is_some() {
            HashMap::new()
        } else {
            let (_toml_path, content) = Self::project_toml(&db, package);
            Self::parse_scripts(&content)
        };
        if is_default
            && self.file.is_none()
            && crate::pack_command::find_native_callable(&callables, ENTRY_POINT)?.is_none()
            && !scripts.contains_key(ENTRY_POINT)
        {
            return print_help();
        }

        Self::emit_format_hint_if_needed(reporter, needs_format_hint);
        let (resolved, effective_args) = if let Some(script_tokens) = scripts.get(target) {
            let expansion = parse_script_body(script_tokens)?;
            let func_name = expansion
                .function
                .or_else(|| {
                    crate::pack_command::find_native_callable(&callables, ENTRY_POINT)
                        .ok()
                        .flatten()
                        .map(|_| ENTRY_POINT.to_owned())
                })
                .ok_or_else(|| {
                    anyhow!(
                        "script `{target}` has no `--function` and the project has no \
                         `{ENTRY_POINT}`. Add `--function <name>` to the script body."
                    )
                })?;
            let found = crate::pack_command::resolve_one_native(&callables, &func_name)?;
            let mut merged = expansion.extra_args;
            merged.extend(self.target_args.iter().cloned());
            (found, merged)
        } else if let Some(found) = crate::pack_command::find_native_callable(&callables, target)? {
            (found, self.target_args.clone())
        } else if !target.ends_with(&format!(".{ENTRY_POINT}"))
            && let Some(found) = crate::pack_command::find_native_callable(
                &callables,
                &format!("{target}.{ENTRY_POINT}"),
            )?
        {
            (found, self.target_args.clone())
        } else {
            return Err(crate::pack_command::resolve_one_native(&callables, target).unwrap_err());
        };

        crate::pack_command::validate_native_help_params(&linked, std::slice::from_ref(&resolved))?;
        let roots = baml_cranelift::CompileRoots {
            funcs: vec![resolved.func_id],
            types: Vec::new(),
            globals: Vec::new(),
        };
        crate::native_build::optimize_for_roots(
            &mut linked,
            &roots,
            crate::project_session::CLI_OPT_LEVEL,
        );
        let pack_mode = baml_cranelift::PackMode::Single {
            func: resolved.func_id,
            display_name: resolved.display_name,
        };
        self.compile_and_exec_native(
            &db,
            package,
            &linked,
            &roots,
            &pack_mode,
            target,
            &effective_args,
            reporter,
        )
    }

    fn run_native_expression(
        &self,
        expr_body: &str,
        reporter: &Reporter,
    ) -> Result<crate::ExitCode> {
        if self.context.is_some() {
            crate::usage_bail!("`--context` is not supported with `--native` yet.");
        }
        let ExpressionDb { db, package, .. } =
            expression_db(self.file.as_deref(), self.project_dir.as_deref(), expr_body)?;
        let mut linked = {
            let diagnostics = ProjectDiagnostics::collect(&db);
            let world = crate::check_command::checked_world(
                &diagnostics,
                package,
                "cannot evaluate expression: compilation errors",
            )?;
            world
                .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
                .map_err(|e| anyhow!("compilation failed: {e}"))?
        };
        let callables = crate::pack_command::collect_native_callables(&linked);
        let entry = crate::pack_command::find_native_callable(&callables, EXPRESSION_ENTRY)?
            .ok_or_else(|| anyhow!("synthetic expression entry `{EXPRESSION_ENTRY}` not found"))?;
        let roots = baml_cranelift::CompileRoots {
            funcs: vec![entry.func_id],
            types: Vec::new(),
            globals: Vec::new(),
        };
        crate::native_build::optimize_for_roots(
            &mut linked,
            &roots,
            crate::project_session::CLI_OPT_LEVEL,
        );
        let pack_mode = baml_cranelift::PackMode::Single {
            func: entry.func_id,
            display_name: entry.display_name,
        };
        self.compile_and_exec_native(
            &db,
            package,
            &linked,
            &roots,
            &pack_mode,
            expr_body,
            &[],
            reporter,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_and_exec_native(
        &self,
        db: &ProjectDatabase,
        package: SourceRoot,
        linked: &baml_mir_linker::LinkedMirProgram,
        roots: &baml_cranelift::CompileRoots,
        pack_mode: &baml_cranelift::PackMode,
        entry_token: &str,
        child_args: &[String],
        reporter: &Reporter,
    ) -> Result<crate::ExitCode> {
        let status = if self.wasm {
            let (output_override, forwarded_args) =
                prepare_wasm_cli_args(linked, pack_mode, child_args)?;
            let effective_format = output_override.unwrap_or(self.output_format);
            let run_opts = crate::wasm_build::TempWasmRunOptions {
                guest_argv: Some(self.build_argv(entry_token)),
                output_format_json: matches!(effective_format, OutputFormat::Json),
                opt_level: None,
            };
            let runner = crate::wasm_build::compile_temp_wasm_runner(
                "baml-run-wasm-",
                "baml_run_wasm",
                db,
                package,
                linked,
                roots,
                pack_mode,
                &self.native_flags,
                &run_opts,
                reporter,
            )?;
            let st = crate::wasm_build::spawn_node_inherited(&runner.entry_mjs, &forwarded_args)?;
            drop(runner);
            st
        } else {
            let exe = crate::pack_command::compile_temp_native_exe(
                "baml-run-native-",
                "baml_run_native",
                db,
                package,
                linked,
                roots,
                pack_mode,
                &self.native_flags,
                crate::project_session::CLI_OPT_LEVEL,
                btel_types::BuildOrigin::Run,
                reporter,
            )?;
            let recording_root = if self.file.is_some() {
                crate::project_load::find_project_root_from(self.project_dir.as_deref())?
                    .map_or_else(std::env::current_dir, Ok)?
            } else {
                db.root_directory(package).to_owned()
            };
            let mut child = std::process::Command::new(&exe.path);
            if self.context.is_some() {
                let context = self.launch_context()?;
                child.env(
                    baml_exec::CONTEXT_ENV,
                    btel_types::context::launch_context_json(&context).to_string(),
                );
            }
            let st = child
                .args(child_args)
                .env(
                    "BAML_NATIVE_TELEMETRY_ROOT",
                    crate::project_load::baml_home(&recording_root),
                )
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit())
                .status()
                .with_context(|| {
                    format!("failed to execute native binary {}", exe.path.display())
                })?;
            // Drop temporary directory before returning or exiting.
            drop(exe);
            st
        };
        if status.success() {
            return Ok(crate::ExitCode::Success);
        }
        match status.code() {
            Some(1) => Ok(crate::ExitCode::Failure),
            Some(2) => Ok(crate::ExitCode::Usage),
            Some(code) => std::process::exit(code),
            None => Ok(crate::ExitCode::Failure),
        }
    }

    /// Positional `<TARGET>` path: one function, no subcommand layer.
    /// `[scripts]` aliases are resolved here too (positional only).
    /// With no target, `main` is the entry point. A project that has no
    /// `main`, or a directory that is not a project, gets the help instead.
    fn run_default_target(&self, reporter: &Reporter) -> Result<crate::ExitCode> {
        let print_help = || {
            Self::print_run_help_to_stderr();
            Ok(crate::ExitCode::Failure)
        };
        if self.file.is_some() {
            return self.run_single_target(ENTRY_POINT, reporter);
        }
        if !is_in_project(self.project_dir.as_deref())? {
            return print_help();
        }
        let prepared = self.load_and_compile()?;
        let catalog = UserFunctionCatalog::from_program(&prepared.program)?;
        let (_toml_path, toml_content) = Self::project_toml(&prepared.db, prepared.package);
        if catalog.find_user_function(ENTRY_POINT).is_none()
            && !Self::parse_scripts(&toml_content).contains_key(ENTRY_POINT)
        {
            return print_help();
        }
        self.run_prepared_target(ENTRY_POINT, prepared, reporter)
    }

    fn run_single_target(&self, target: &str, reporter: &Reporter) -> Result<crate::ExitCode> {
        let prepared = self.load_and_compile()?;
        self.run_prepared_target(target, prepared, reporter)
    }

    fn run_prepared_target(
        &self,
        target: &str,
        prepared: Prepared,
        reporter: &Reporter,
    ) -> Result<crate::ExitCode> {
        let mut argv = self.build_argv(target);
        let catalog = UserFunctionCatalog::from_program(&prepared.program)?;
        Self::emit_format_hint_if_needed(reporter, prepared.needs_format_hint);
        let project_root = Self::project_root(&prepared.db, prepared.package);

        // `[scripts]` are a project-mode concept. In `--file` (standalone)
        // mode the project's `baml.toml` shouldn't be consulted — the
        // file is hermetic by intent — so an empty `scripts` map skips
        // both expansion and validation.
        let (toml_path, toml_content, scripts) = if self.file.is_some() {
            (
                project_root.join("baml.toml"),
                String::new(),
                HashMap::new(),
            )
        } else {
            let (toml_path, content) = Self::project_toml(&prepared.db, prepared.package);
            let parsed = Self::parse_scripts(&content);
            (toml_path, content, parsed)
        };
        self.validate_scripts(&catalog, &scripts, &toml_path, &toml_content)?;

        // Resolve to (function_name, effective_args, was_script).
        let (function_name, effective_target_args, was_script) =
            if let Some(script_tokens) = scripts.get(target) {
                let expansion = parse_script_body(script_tokens)?;
                // Validation accepts a script without `--function` when the
                // project has the entry point; run it the same way.
                let func = expansion
                    .function
                    .or_else(|| {
                        catalog
                            .find_user_function(ENTRY_POINT)
                            .map(|_| ENTRY_POINT.to_owned())
                    })
                    .ok_or_else(|| {
                        anyhow!(
                            "script `{target}` has no `--function` and the project has no \
                             `{ENTRY_POINT}`. Add `--function <name>` to the script body."
                        )
                    })?;
                if catalog.find_user_function(&func).is_none() {
                    return Err(Self::function_not_found_error(&catalog, &func));
                }
                let mut merged_args = expansion.extra_args;
                merged_args.extend(self.target_args.iter().cloned());
                (func, merged_args, true)
            } else if catalog.find_user_function(target).is_some() {
                (target.to_string(), self.target_args.clone(), false)
            } else {
                return Err(Self::target_not_found_error_in(
                    &scripts,
                    &catalog,
                    target,
                    &project_root,
                ));
            };

        // Patch `argv[1]` to the engine-canonical display name (strips
        // `user.` prefix) so scripts and the direct path agree.
        if let Some(info) = catalog.find_user_function(&function_name) {
            let display = info.display_name.clone();
            if argv.len() >= 2 && (was_script || display != *target) {
                argv[1] = display;
            }
        }

        let func_info = catalog
            .find_user_function(&function_name)
            .ok_or_else(|| anyhow!("function `{function_name}` not found"))?;
        baml_exec::validate_help_param_names(
            &function_name,
            func_info.param_names.iter().map(String::as_str),
        )?;

        let target_is_typed = !func_info.param_names.is_empty();
        let parsed = if target_is_typed {
            let display = function_name
                .strip_prefix("user.")
                .unwrap_or(&function_name);
            let bin_name = format!("baml run {display} --");
            match baml_exec::parse_target_argv(
                &bin_name,
                &function_name,
                &func_info,
                &effective_target_args,
            ) {
                Ok(p) => p,
                Err(err) => return surface_clap_error(err),
            }
        } else {
            baml_exec::ParsedTargetArgs::default()
        };

        self.execute_invocation(
            prepared,
            ResolvedInvocation {
                function_name,
                argv,
                args: parsed,
            },
            reporter,
        )
    }

    /// `-f` mode: build a multi-subcommand parser, dispatch the chosen one.
    fn run_subcommand_targets(&self, reporter: &Reporter) -> Result<crate::ExitCode> {
        let mut argv = self.build_argv("");
        let prepared = self.load_and_compile()?;
        let catalog = UserFunctionCatalog::from_program(&prepared.program)?;
        Self::emit_format_hint_if_needed(reporter, prepared.needs_format_hint);

        let (entries, lookups) = self.resolve_subcommand_targets(&catalog)?;

        // Build the parse bin_name as the reinvocation prefix so the
        // help text is copy-pasteable.
        let bin_name = format!(
            "baml run {} --",
            self.functions
                .iter()
                .map(|f| format!("-f {f}"))
                .collect::<Vec<_>>()
                .join(" "),
        );
        let (chosen, parsed) = match baml_exec::parse_multi_target_argv(
            &bin_name,
            &entries,
            &lookups,
            &self.target_args,
        ) {
            Ok(v) => v,
            Err(err) => return surface_clap_error(err),
        };

        // Patch argv[1] to the chosen subcommand name.
        let chosen_entry = entries
            .iter()
            .find(|e| e.qualified_name == chosen)
            .expect("parse returned an unregistered subcommand");
        if argv.len() >= 2 {
            argv[1] = chosen_entry.subcommand_name.clone();
        }

        self.execute_invocation(
            prepared,
            ResolvedInvocation {
                function_name: chosen,
                argv,
                args: parsed,
            },
            reporter,
        )
    }

    /// Walk `self.functions`, resolve each to an engine-canonical
    /// `(TargetEntry, UserFunctionInfo)` pair, and reject duplicate
    /// subcommand names. Mirrors `pack_command::resolve_targets`'
    /// `-f` path so `baml run -f` and `baml pack -f` see the same
    /// resolution shape; kept as a method here rather than hoisted to
    /// `baml_exec` because the error messages reference `baml run`'s
    /// help text.
    fn resolve_subcommand_targets(
        &self,
        catalog: &UserFunctionCatalog,
    ) -> Result<(
        Vec<baml_exec::TargetEntry>,
        HashMap<String, UserFunctionInfo>,
    )> {
        let mut entries: Vec<baml_exec::TargetEntry> = Vec::with_capacity(self.functions.len());
        let mut lookups: HashMap<String, UserFunctionInfo> = HashMap::new();
        for func in &self.functions {
            let Some(info) = catalog.find_user_function(func) else {
                return Err(Self::function_not_found_error(catalog, func));
            };
            baml_exec::validate_help_param_names(
                &info.qualified_name,
                info.param_names.iter().map(String::as_str),
            )?;
            let display = info
                .qualified_name
                .strip_prefix("user.")
                .unwrap_or(&info.qualified_name)
                .to_string();
            let subcommand = display.rsplit('.').next().unwrap_or(&display).to_string();
            if let Some(prev) = entries.iter().find(|e| e.subcommand_name == subcommand) {
                anyhow::bail!(
                    "two `-f` targets share subcommand name `{subcommand}` \
                     (`{}` and `{}`). Subcommand names come from the last `.`-segment \
                     of the function name; rename one of them.",
                    prev.display_name,
                    display,
                );
            }
            entries.push(baml_exec::TargetEntry {
                qualified_name: info.qualified_name.clone(),
                display_name: display.clone(),
                subcommand_name: subcommand,
            });
            lookups.insert(info.qualified_name.clone(), info);
        }
        Ok((entries, lookups))
    }

    fn execute_invocation(
        &self,
        mut prepared: Prepared,
        invocation: ResolvedInvocation,
        reporter: &Reporter,
    ) -> Result<crate::ExitCode> {
        self.validate_stdin_consumer(invocation.args.json_source.as_deref(), "--json-args")?;
        let json_args = invocation
            .args
            .json_source
            .as_deref()
            .map(baml_exec::load_json_source)
            .transpose()?;
        prepared.launch_context = self.launch_context()?;
        let hot_watch = if self.hot {
            Some(crate::hot_reload::HotWatch {
                files: match &self.file {
                    Some(file) => crate::hot_reload::HotFiles::File(resolve_standalone_file(file)?),
                    None => crate::hot_reload::HotFiles::Project(prepared.recording_root.clone()),
                },
                built: prepared.recording_sources.iter().cloned().collect(),
            })
        } else {
            None
        };
        let engine = prepared.into_engine(invocation.argv)?;
        self.dispatch_and_finish(
            engine,
            hot_watch,
            &invocation.function_name,
            invocation.args,
            json_args,
            reporter,
        )
    }

    /// Shared tail: spawn the runtime and run dispatch. The program runs
    /// silently — its own stdout is the output that matters.
    fn dispatch_and_finish(
        &self,
        engine: BexEngine,
        hot_watch: Option<crate::hot_reload::HotWatch>,
        function_name: &str,
        args: baml_exec::ParsedTargetArgs,
        json_args: Option<serde_json::Value>,
        reporter: &Reporter,
    ) -> Result<crate::ExitCode> {
        // Preserve the old cleanup call shape before program output.

        let rt = tokio::runtime::Runtime::new().context("failed to create tokio runtime")?;
        let engine = Arc::new(engine);
        let output_format = args.output_format.unwrap_or(self.output_format);
        let interrupts = install_interrupts(&rt, &engine)?;
        let log_output = self.log_output(output_format);
        let (call_context, logs) = Self::call_context(log_output, &interrupts);
        let hot_watcher =
            hot_watch.map(|watch| crate::hot_reload::spawn(&rt, Arc::clone(&engine), watch));
        let dispatch_result = log_output.block_on(
            &rt,
            baml_exec::dispatch_target_with_context(
                Arc::clone(&engine),
                function_name,
                args.cli_values,
                json_args,
                output_format,
                call_context,
                || log_output.print(logs.as_ref()),
            ),
            logs.as_ref(),
        );
        if let Some(watcher) = hot_watcher {
            watcher.abort();
        }
        interrupts.root_finished();
        let status = match &dispatch_result {
            Ok(baml_exec::DispatchResult::Ok | baml_exec::DispatchResult::Exit(0)) => {
                bex_engine::ProcessStatus::Success
            }
            _ => failure_status(&engine),
        };
        let unhandled_spawn_failed =
            self.shutdown_and_report(&rt, &engine, log_output, logs.as_ref(), reporter, status)?;

        match dispatch_result {
            Ok(baml_exec::DispatchResult::Ok) if !unhandled_spawn_failed => {
                Ok(crate::ExitCode::Success)
            }
            Ok(baml_exec::DispatchResult::Ok) => Ok(crate::ExitCode::Failure),
            Ok(baml_exec::DispatchResult::TargetError) => Ok(crate::ExitCode::Failure),
            Ok(baml_exec::DispatchResult::Exit(code)) => {
                std::process::exit(baml_exec::clamp_exit_code(code));
            }
            Ok(baml_exec::DispatchResult::Interrupted) => match interrupts.received() {
                Some(interrupt) => interrupt.terminate(),
                None => Ok(crate::ExitCode::Failure),
            },
            Err(e) => {
                crate::reporter::print_error(format_args!("{e:#}"));
                Ok(crate::ExitCode::Failure)
            }
        }
    }

    fn shutdown_and_report(
        &self,
        rt: &tokio::runtime::Runtime,
        engine: &Arc<BexEngine>,
        log_output: LogOutput,
        logs: Option<&TraceLogger>,
        reporter: &Reporter,
        status: bex_engine::ProcessStatus,
    ) -> Result<bool> {
        log_output.block_on(
            rt,
            crate::shutdown::shutdown_engine_future(
                engine,
                reporter,
                status,
                self.shutdown.shutdown_timeout,
            ),
            logs,
        );
        if let Some(error) = engine.initial_cloud_authorization_error() {
            return Err(error.into());
        }
        Ok(report_unhandled_spawn_errors(engine, reporter))
    }

    /// Build the argv vector exposed to BAML via `baml.sys.argv()`.
    ///
    /// Per BEP-027 §"`baml.argv`":
    ///   [0] = path to the `baml` executable
    ///   [1] = entry path (`target`, `expr_body`, or `""` placeholder patched
    ///         after subcommand parsing)
    ///   [2+] = user tokens after `--`, verbatim
    fn build_argv(&self, entry: &str) -> Vec<String> {
        let executable = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "baml".to_string());
        let mut argv = vec![executable, entry.to_string()];
        argv.extend(self.target_args.iter().cloned());
        argv
    }

    /// Load the project (or standalone `--file`), check diagnostics,
    /// and compile to bytecode without executing user code.
    fn load_and_compile(&self) -> Result<Prepared> {
        let (db, package, recording_root, recording_sources, needs_format_hint, err_ctx) =
            if let Some(file_path) = self.file.as_deref() {
                let StandaloneSource {
                    db,
                    package,
                    root,
                    needs_format_hint,
                    file,
                    content,
                } = load_standalone_source(file_path)?;
                let recording_sources = if baml_env::hotswap_enabled() {
                    vec![(crate::hot_reload::file_key(&file), content)]
                } else {
                    Vec::new()
                };
                (
                    db,
                    package,
                    root,
                    recording_sources,
                    needs_format_hint,
                    format!("cannot run: compilation errors in {}", file_path.display()),
                )
            } else {
                let session = crate::project_session::ProjectSession::open(
                    self.project_dir.as_deref(),
                    None,
                    "baml run",
                )?;
                if session.is_empty() {
                    anyhow::bail!("no `.baml` files found in {}", session.root().display());
                }
                let needs_format_hint = session.needs_format_hint();
                let recording_root = session.root().to_path_buf();
                let recording_sources = crate::runtime_telemetry::session_sources(&session);
                (
                    session.db,
                    session.package,
                    recording_root,
                    recording_sources,
                    needs_format_hint,
                    "cannot run: compilation errors found".to_string(),
                )
            };

        // `baml run` keeps the compile phase silent; only errors stop the run.
        let program = {
            let diagnostics = ProjectDiagnostics::collect(&db);
            let world = crate::check_command::checked_world(&diagnostics, package, &err_ctx)?;
            world
                .compile(crate::project_session::CLI_OPT_LEVEL)
                .map_err(|e| anyhow!("compilation failed: {e}"))?
        };
        Ok(Prepared {
            db,
            package,
            program,
            recording_root,
            launch_context: Default::default(),
            recording_sources,
            needs_format_hint,
        })
    }

    // ========================================================================
    // Expression mode (-e)
    // ========================================================================

    /// Evaluate a BAML expression.
    ///
    /// Wraps the expression in a synthetic function (see
    /// [`expression_source`]) and compiles/runs it. An explicit `--file` is
    /// compiled with the expression as its standalone context. Otherwise, expressions are first
    /// compiled with only the standard library in scope, so unrelated project
    /// errors cannot block an independent probe. If that fails and a project is
    /// available, retry with project context so expressions can reference its
    /// declarations.
    ///
    /// `expr_body` is the resolved expression text — already de-referenced
    /// from inline / `@file` / stdin by the caller. We avoid re-reading
    /// because `-e -` reads stdin once.
    fn run_expression(&self, expr_body: &str, reporter: &Reporter) -> Result<crate::ExitCode> {
        let ExpressionDb {
            db,
            package,
            discovered_root,
        } = expression_db(self.file.as_deref(), self.project_dir.as_deref(), expr_body)?;

        // BEP-027 §"`baml.argv`": `argv[1]` for `-e` is "the expression
        // source" — the loaded body text, not the `@path` reference. This
        // matches the inline case: `-e '2 + 2'` and `-e @file` (with
        // `file` containing `2 + 2`) produce the same argv.
        // Never use the synthetic temporary compilation root as the recording root.
        let recording_root = discovered_root.map_or_else(std::env::current_dir, Ok)?;
        let program = {
            let diagnostics = ProjectDiagnostics::collect(&db);
            let world = crate::check_command::checked_world(
                &diagnostics,
                package,
                "cannot evaluate expression: compilation errors",
            )?;
            world
                .compile(crate::project_session::CLI_OPT_LEVEL)
                .map_err(|e| anyhow!("compilation failed: {e}"))?
        };
        let prepared = Prepared {
            db,
            package,
            program,
            recording_root,
            launch_context: self.launch_context()?,
            recording_sources: Vec::new(),
            needs_format_hint: false,
        };
        let engine = prepared.into_engine(self.build_argv(expr_body))?;

        let rt = tokio::runtime::Runtime::new().context("failed to create tokio runtime")?;
        let engine = Arc::new(engine);
        let output_format = self.output_format;
        let interrupts = install_interrupts(&rt, &engine)?;
        let log_output = self.log_output(output_format);
        let (call_context, logs) = Self::call_context(log_output, &interrupts);
        let host_cancel = call_context.cancel.clone();
        let helper_context = baml_exec::HelperCallContext::from_call_context(&call_context);
        let call_result = log_output.block_on(
            &rt,
            engine.call_function(EXPRESSION_ENTRY, vec![], call_context, true),
            logs.as_ref(),
        );
        interrupts.root_finished();
        let output_succeeded: std::result::Result<bool, bex_engine::EngineError> = log_output
            .block_on(
                &rt,
                async {
                    let value = call_result?;
                    // An expression always prints its value: the synthetic
                    // main is declared `-> unknown`, so there is no unit
                    // return type to elide the way a named target's is.
                    if let Err(e) = baml_exec::write_output_with_context(
                        &engine,
                        value,
                        output_format,
                        &helper_context,
                        || log_output.print(logs.as_ref()),
                    )
                    .await
                    {
                        crate::reporter::print_error(format_args!(
                            "failed to serialize output: {e}"
                        ));
                        return Ok(false);
                    }
                    Ok(true)
                },
                logs.as_ref(),
            );
        let status = match &output_succeeded {
            Ok(true) | Err(bex_engine::EngineError::Exit { code: 0 }) => {
                bex_engine::ProcessStatus::Success
            }
            _ => failure_status(&engine),
        };
        let unhandled_spawn_failed =
            self.shutdown_and_report(&rt, &engine, log_output, logs.as_ref(), reporter, status)?;

        match output_succeeded {
            Ok(true) if !unhandled_spawn_failed => Ok(crate::ExitCode::Success),
            Ok(_) => Ok(crate::ExitCode::Failure),
            Err(bex_engine::EngineError::Exit { code }) => {
                std::process::exit(baml_exec::clamp_exit_code(code));
            }
            Err(e) if host_cancel.is_cancelled() && bex_engine::is_cancelled_engine_error(&e) => {
                match interrupts.received() {
                    Some(interrupt) => interrupt.terminate(),
                    None => Ok(crate::ExitCode::Failure),
                }
            }
            Err(e) => {
                crate::reporter::print_error(format_args!("{e:#}"));
                Ok(crate::ExitCode::Failure)
            }
        }
    }

    // ========================================================================
    // `[scripts]` parsing
    // ========================================================================

    /// Parse `[scripts]` from raw `baml.toml` content.
    ///
    /// Parse failures leave the scripts map empty so a typo in `baml.toml`
    /// does not block direct function execution. `baml run` stays quiet on
    /// successful execution; validation errors are surfaced separately.
    fn parse_scripts(content: &str) -> HashMap<String, Vec<String>> {
        let manifest = match baml_db::manifest::parse(content) {
            Ok(m) => m,
            Err(_e) => {
                return HashMap::new();
            }
        };
        manifest
            .scripts
            .into_iter()
            .filter_map(|(name, script)| {
                let tokens = script.tokens();
                // Empty bodies (e.g. `g = ""` or `g = []`) carry nothing to
                // run; drop them so they don't shadow a real target.
                (!tokens.is_empty()).then_some((name, tokens))
            })
            .collect()
    }

    /// Find the 1-based line number of a `[scripts]` key in `baml.toml`.
    fn find_script_line(content: &str, key: &str) -> Option<usize> {
        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with(key) && trimmed[key.len()..].trim_start().starts_with('=') {
                return Some(i + 1);
            }
            if trimmed.starts_with(&format!("\"{key}\""))
                && trimmed[key.len() + 2..].trim_start().starts_with('=')
            {
                return Some(i + 1);
            }
        }
        None
    }

    /// Format a script error with file:line reference when available.
    fn script_error(toml_path: &Path, content: &str, name: &str, msg: &str) -> String {
        match Self::find_script_line(content, name) {
            Some(line) => format!("{}:{line}: [scripts] `{name}`: {msg}", toml_path.display()),
            None => format!("{}: [scripts] `{name}`: {msg}", toml_path.display()),
        }
    }

    /// The project root: the directory the package's root was added at.
    fn project_root(db: &ProjectDatabase, package: SourceRoot) -> PathBuf {
        db.root_directory(package).to_path_buf()
    }

    fn project_toml(db: &ProjectDatabase, package: SourceRoot) -> (PathBuf, String) {
        let toml_path = Self::project_root(db, package).join("baml.toml");
        let content = std::fs::read_to_string(&toml_path).unwrap_or_default();
        (toml_path, content)
    }

    /// Validate `[scripts]` entries at load time per BEP-027.
    fn validate_scripts(
        &self,
        catalog: &UserFunctionCatalog,
        scripts: &HashMap<String, Vec<String>>,
        toml_path: &Path,
        toml_content: &str,
    ) -> Result<()> {
        if scripts.is_empty() {
            return Ok(());
        }

        let mut errors: Vec<String> = Vec::new();

        for (name, tokens) in scripts {
            if RESERVED_VERBS.contains(&name.as_str()) {
                errors.push(Self::script_error(
                    toml_path,
                    toml_content,
                    name,
                    "name is a reserved verb and cannot be used as a script name",
                ));
                continue;
            }

            match parse_script_body(tokens) {
                Ok(expansion) => {
                    let target_func = if let Some(func) = &expansion.function {
                        if catalog.find_user_function(func).is_none() {
                            errors.push(Self::script_error(
                                toml_path,
                                toml_content,
                                name,
                                &format!("--function target `{func}` not found"),
                            ));
                            None
                        } else {
                            Some(func.as_str())
                        }
                    } else if catalog.find_user_function(ENTRY_POINT).is_some() {
                        Some(ENTRY_POINT)
                    } else {
                        None
                    };

                    if let Some(func_name) = target_func
                        && let Some(info) = catalog.find_user_function(func_name)
                    {
                        let param_names = info.param_names;
                        let flag_keys = extract_flag_keys(&expansion.extra_args);
                        for flag in flag_keys
                            .iter()
                            .filter(|k| k.as_str() != "json-args" && !param_names.contains(k))
                        {
                            errors.push(Self::script_error(
                                toml_path,
                                toml_content,
                                name,
                                &format!(
                                    "unknown parameter `--{flag}` for function `{func_name}` \
                                     (available: {})",
                                    param_names.join(", ")
                                ),
                            ));
                        }
                    }
                }
                Err(e) => {
                    errors.push(Self::script_error(
                        toml_path,
                        toml_content,
                        name,
                        &e.to_string(),
                    ));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            let joined = errors.join("\n  ");
            anyhow::bail!("invalid `[scripts]` in `baml.toml`:\n  {joined}");
        }
    }

    fn target_not_found_error(
        scripts: &HashMap<String, Vec<String>>,
        catalog: &UserFunctionCatalog,
        name: &str,
    ) -> anyhow::Error {
        Self::target_not_found_error_in(scripts, catalog, name, Path::new("."))
    }

    /// Error for an unknown `--function` argument. Suggestion candidates
    /// are **functions only** — scripts and namespaces aren't reachable
    /// via `--function`, so suggesting them is misleading. Spec §"Target
    /// resolution"'s did-you-mean rule mixes three sets, but that's for
    /// *positional* targets (script / namespace / file). The `--function`
    /// dispatch path has its own one-set candidate space.
    fn function_not_found_error(catalog: &UserFunctionCatalog, name: &str) -> anyhow::Error {
        let mut candidates: Vec<String> = catalog
            .user_functions()
            .into_iter()
            .map(|f| f.display_name)
            .collect();
        candidates.sort();
        candidates.dedup();

        let suggestions: Vec<&str> = candidates
            .iter()
            .filter(|c| {
                c.contains(name) || name.contains(c.as_str()) || strsim::jaro_winkler(c, name) > 0.7
            })
            .take(5)
            .map(String::as_str)
            .collect();

        if suggestions.is_empty() {
            anyhow!(
                "function `{name}` not found.\n\
                 use `baml run --list` to see available targets."
            )
        } else {
            anyhow!(
                "function `{name}` not found. Did you mean one of:\n{}",
                suggestions
                    .iter()
                    .map(|s| format!("  - {s}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
    }

    fn target_not_found_error_in(
        scripts: &HashMap<String, Vec<String>>,
        catalog: &UserFunctionCatalog,
        name: &str,
        cwd: &Path,
    ) -> anyhow::Error {
        let namespaces = collect_namespaces(catalog);
        struct Candidate {
            name: String,
            label: String,
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        for script_name in scripts.keys() {
            candidates.push(Candidate {
                name: script_name.clone(),
                label: format!("{script_name} (script)"),
            });
        }
        for ns in namespaces {
            candidates.push(Candidate {
                name: ns.clone(),
                label: format!("{ns} (namespace)"),
            });
        }
        for f in &catalog.user_functions() {
            candidates.push(Candidate {
                name: f.display_name.clone(),
                label: f.display_name.clone(),
            });
        }
        // BEP-027 §"Target resolution": did-you-mean also matches against
        // `.baml` files resolvable from the current directory.
        for entry in std::fs::read_dir(cwd).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("baml")
                && let Some(file_name) = path.file_name().and_then(|n| n.to_str())
            {
                candidates.push(Candidate {
                    name: file_name.to_string(),
                    label: format!("{file_name} (file)"),
                });
            }
        }
        candidates.sort_by(|a, b| a.name.cmp(&b.name));

        let suggestions: Vec<&str> = candidates
            .iter()
            .filter(|c| {
                c.name.contains(name)
                    || name.contains(&c.name)
                    || strsim::jaro_winkler(&c.name, name) > 0.7
            })
            .take(5)
            .map(|c| c.label.as_str())
            .collect();

        if suggestions.is_empty() {
            anyhow!(
                "no runnable target `{name}` found.\n\
                 use `baml run --list` to see available targets."
            )
        } else {
            anyhow!(
                "no runnable target `{name}` found. Did you mean one of:\n{}",
                suggestions
                    .iter()
                    .map(|s| format!("  - {s}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
    }

    // ========================================================================
    // --list
    // ========================================================================

    /// Just/npm-style flat list of runnable targets, grouped by kind
    /// (scripts → namespaces → functions) under bold-purple section
    /// headers. Auto-derived `to_json` / `from_json`, companion
    /// constructors, and other compiler-synthesized helpers are hidden
    /// by default — `--include-generated` shows them.
    fn write_list(
        out: &mut dyn Write,
        style: &Style,
        functions: &[UserFunctionInfo],
        scripts: &HashMap<String, Vec<String>>,
        namespaces: &HashSet<String>,
        include_generated: bool,
    ) -> io::Result<()> {
        if functions.is_empty() && scripts.is_empty() && namespaces.is_empty() {
            return writeln!(out, "no runnable targets found");
        }
        use bex_vm_types::FunctionOrigin;

        let header = |out: &mut dyn Write, s: &str| writeln!(out, "{}", style.accent(s));

        // Visible by default: user-authored entries only. Pass
        // `--include-generated` to expose compiler-synthesized helpers
        // (autoderive `to_json` / `from_json` per class, companion
        // `$new` constructors per client, internal `$init` etc).
        let visible: Vec<&UserFunctionInfo> = if include_generated {
            functions.iter().collect()
        } else {
            functions
                .iter()
                .filter(|f| matches!(f.origin, FunctionOrigin::UserDefined))
                .collect()
        };

        // BEP-027 §"Auto-CLI conventions" / `--list`: a namespace
        // shows up here only when it has a `main`, since `baml run
        // <ns>` runs `<ns>.main`. Plain namespaces with no `main`
        // aren't directly runnable so we leave them out.
        let mut namespace_mains: Vec<&str> = visible
            .iter()
            .filter_map(|f| {
                f.display_name
                    .strip_suffix(".main")
                    .filter(|ns| namespaces.contains(*ns))
            })
            .collect();
        namespace_mains.sort();
        namespace_mains.dedup();

        if !scripts.is_empty() {
            header(out, "Scripts")?;
            let mut names: Vec<&String> = scripts.keys().collect();
            names.sort();
            for name in names {
                writeln!(out, "  {name}")?;
            }
            writeln!(out)?;
        }

        if !namespace_mains.is_empty() {
            header(out, "Namespaces")?;
            for ns in &namespace_mains {
                writeln!(out, "  {ns}")?;
            }
            writeln!(out)?;
        }

        if !visible.is_empty() {
            header(out, "Functions")?;
            for func in &visible {
                let params: Vec<String> = func
                    .param_names
                    .iter()
                    .zip(func.display_param_types.iter())
                    .enumerate()
                    .map(|(idx, (name, ty))| {
                        let opt = if func.param_has_default.get(idx).copied().unwrap_or(false) {
                            " [optional]"
                        } else {
                            ""
                        };
                        format!("{name}: {ty}{opt}")
                    })
                    .collect();
                let generic_suffix = if func.display_type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", func.display_type_params.join(", "))
                };
                let suffix = if func.is_llm {
                    format!("  {}", style.dim("[llm]"))
                } else {
                    String::new()
                };
                writeln!(
                    out,
                    "  {}{}({}) -> {}{suffix}",
                    func.display_name,
                    generic_suffix,
                    params.join(", "),
                    func.display_return_type,
                )?;
            }
            writeln!(out)?;
        }

        // When the default filter hid everything, surface that fact
        // rather than leaving the user staring at an empty section.
        if !include_generated && visible.is_empty() && !functions.is_empty() {
            writeln!(
                out,
                "{}",
                style.dim(format!(
                    "(hiding {} compiler-synthesized function(s); pass --include-generated to show them)",
                    functions.len()
                ))
            )?;
        }
        Ok(())
    }

    /// The JSON shape of `--list`, split out so the
    /// JSON shape (including the empty-targets case, per BEP-027 §`--list`)
    /// can be unit-tested without capturing stdout. Always returns the
    /// same three keys (`scripts`, `namespaces`, `functions`); when
    /// every input is empty the arrays are empty — scripted callers must
    /// still get a parseable document, never the human-readable "No
    /// runnable targets found." text.
    fn build_list_json_value(
        functions: &[UserFunctionInfo],
        scripts: &HashMap<String, Vec<String>>,
        namespaces: &HashSet<String>,
        include_generated: bool,
    ) -> serde_json::Value {
        use bex_vm_types::FunctionOrigin;

        let function_items: Vec<serde_json::Value> = functions
            .iter()
            .filter(|function| {
                include_generated || matches!(function.origin, FunctionOrigin::UserDefined)
            })
            .map(|f| {
                let params: Vec<serde_json::Value> = f
                    .param_names
                    .iter()
                    .zip(f.display_param_types.iter())
                    .map(|(name, ty)| {
                        serde_json::json!({
                            "name": name,
                            "type": ty,
                        })
                    })
                    .collect();

                serde_json::json!({
                    "name": f.display_name,
                    "qualified_name": f.qualified_name,
                    "generic_params": &f.display_type_params,
                    "params": params,
                    "return_type": &f.display_return_type,
                })
            })
            .collect();

        let script_items: Vec<serde_json::Value> = {
            let mut names: Vec<&String> = scripts.keys().collect();
            names.sort();
            names
                .into_iter()
                .map(|name| serde_json::json!({ "name": name }))
                .collect()
        };

        // BEP-027 §"Auto-CLI conventions" / `--list` enumerates
        // "namespace mains" — namespaces that have a `main` function and
        // are therefore valid `baml run <name>` positional targets.
        let namespace_mains_items: Vec<serde_json::Value> = {
            let mut namespace_mains: Vec<String> = functions
                .iter()
                .filter(|function| {
                    include_generated || matches!(function.origin, FunctionOrigin::UserDefined)
                })
                .filter(|f| f.display_name.ends_with(".main"))
                .filter_map(|f| {
                    f.display_name
                        .strip_suffix(".main")
                        .filter(|ns| namespaces.contains(*ns))
                        .map(String::from)
                })
                .collect();
            namespace_mains.sort();
            namespace_mains.dedup();
            namespace_mains
                .into_iter()
                .map(|ns| serde_json::json!({ "name": ns }))
                .collect()
        };

        serde_json::json!({
            "scripts": script_items,
            "namespaces": namespace_mains_items,
            "functions": function_items,
        })
    }

    /// Guidance for a `baml run` that found nothing to run. The command
    /// failed, so stdout stays empty.
    fn print_run_help_to_stderr() {
        let mut command = crate::commands::RuntimeCli::command();
        command.build();
        let Some(run) = command.find_subcommand("run") else {
            return;
        };
        let help = run.clone().render_help();
        let _ = write!(std::io::stderr(), "{help}");
    }
}

// ============================================================================
// Reserved verbs & namespace helpers
// ============================================================================

pub(crate) const FORMAT_HINT: &str = "code is unformatted; run `baml fmt`";

pub(crate) fn source_needs_format_hint(source: &str) -> bool {
    let options = baml_fmt::FormatOptions::default();
    match baml_fmt::format(source, &options) {
        Ok(formatted) => formatted != source,
        Err(_) => false,
    }
}

/// BEP-027 Appendix A: names that cannot be used as `[scripts]` keys.
const RESERVED_VERBS: &[&str] = &[
    "run", "pack", "test", "repl", "init", "help", "version", "fmt", "lint", "check", "build",
    "generate", "dev", "start", "serve", "add", "remove", "install", "update", "publish",
    "upgrade", "deps", "clean", "config", "info", "search", "new", "doc", "docs",
];

/// Extract the set of namespace prefixes from the engine's function list.
///
/// A function named `foo.Bar` contributes namespace `foo`; `main` (no dot)
/// contributes nothing.
fn collect_namespaces(catalog: &UserFunctionCatalog) -> HashSet<String> {
    catalog
        .user_functions()
        .iter()
        .filter_map(|f| {
            f.display_name
                .rfind('.')
                .map(|i| f.display_name[..i].to_string())
        })
        .collect()
}

// ============================================================================
// Script flag extraction (only path that still lives in run_command after
// the rest of the auto-CLI / JSON coercion logic moved into `baml_exec`).
// ============================================================================

/// Extract flag names (`--key value` or `--key=value`) from a token list,
/// skipping bare (non-flag) tokens. Used by `validate_scripts` to check
/// that script-body flag keys reference real parameter names.
fn extract_flag_keys(tokens: &[String]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = &tokens[i];
        if let Some(raw) = token.strip_prefix("--") {
            let key = raw.split('=').next().unwrap_or(raw);
            if !key.is_empty() {
                keys.push(key.to_string());
            }
            if !raw.contains('=') {
                i += 1; // skip the value token
            }
        }
        i += 1;
    }
    keys
}

/// Heuristic: does the positional `<TARGET>` look like a filesystem
/// path rather than a function name? See pack_command's twin helper —
/// kept duplicated rather than hoisted so each command owns its own
/// "redirect to --file" hint message.
fn looks_like_path(target: &str) -> bool {
    target.contains('/') || target.contains('\\') || target.ends_with(".baml")
}

/// Render a clap error and return the matching CLI exit code.
/// Help / version requests render to stdout and exit success; all other
/// kinds go to stderr with a non-zero exit.
fn surface_clap_error(err: clap::Error) -> Result<crate::ExitCode> {
    use baml_exec::clap_reexport::ErrorKind;
    let kind = err.kind();
    let _ = err.print();
    Ok(match kind {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => crate::ExitCode::Success,
        _ => crate::ExitCode::Usage,
    })
}

/// Load one standalone source into a fresh workspace database.
pub(crate) fn load_standalone_source(file_path: &Path) -> Result<StandaloneSource> {
    let canonical = resolve_standalone_file(file_path)?;

    let content = std::fs::read_to_string(&canonical)
        .with_context(|| format!("failed to read {}", canonical.display()))?;
    let needs_format_hint = source_needs_format_hint(&content);

    // Project root is the file's parent so relative imports resolve.
    let parent = canonical.parent().unwrap_or_else(|| Path::new("."));

    let (mut db, package) = workspace_db(parent);
    db.add_or_update_file_in(package, &canonical, &content)?;
    Ok(StandaloneSource {
        db,
        package,
        root: parent.to_path_buf(),
        file: canonical,
        content,
        needs_format_hint,
    })
}

/// The database a `-e` expression compiles in, and the project root found
/// for it, if any.
pub(crate) struct ExpressionDb {
    pub(crate) db: ProjectDatabase,
    pub(crate) package: SourceRoot,
    pub(crate) discovered_root: Option<PathBuf>,
}

/// Loads `expr_body` as [`expression_source`] wraps it. An explicit `file` is
/// compiled with the expression as its standalone context. Otherwise the
/// expression is first compiled with only the standard library in scope, so
/// unrelated project errors cannot block an independent probe; if that fails
/// and a project is found, it is compiled in that project so it can refer to
/// the project's declarations. A database whose expression does not compile is
/// returned as it is, for the caller's check to report.
pub(crate) fn expression_db(
    file: Option<&Path>,
    project_dir: Option<&Path>,
    expr_body: &str,
) -> Result<ExpressionDb> {
    // BUG: isolation first means a path reads differently from the project
    // it runs beside: `log.info("x")` is the stdlib here but the project's
    // own `log` item in a function of the project (an item of the root
    // namespace shadows the package). Compile in the project when it is
    // found and compiles, and fall back to isolation only on its errors.
    let standalone = file.map(load_standalone_source).transpose()?;
    let discovered_root = if standalone.is_none() {
        find_project_root_from(project_dir)?
    } else {
        None
    };
    let isolated_root = standalone
        .as_ref()
        .map(|standalone| standalone.root.clone())
        .or_else(|| discovered_root.clone())
        .unwrap_or_else(|| std::env::temp_dir().join("baml_expr"));
    if standalone.is_none() && discovered_root.is_none() {
        std::fs::create_dir_all(&isolated_root).ok();
    }

    let expression_path = match standalone.as_ref() {
        Some(source) => {
            synthetic_expression_path(&isolated_root, std::slice::from_ref(&source.file))
        }
        None => synthetic_expression_path(&isolated_root, &[]),
    };
    let (mut expression_db, expression_workspace) = match standalone {
        Some(standalone) => (standalone.db, standalone.package),
        None => workspace_db(&isolated_root),
    };
    let synthetic = expression_source(
        &mut expression_db,
        expression_workspace,
        &expression_path,
        expr_body,
    )?;
    // The isolated compile's verdict decides whether the expression needs
    // the surrounding project.
    let isolated = CheckedWorld::check(
        &ProjectDiagnostics::collect(&expression_db),
        expression_workspace,
    )
    .is_ok();
    if isolated || file.is_some() || !is_in_project(project_dir)? {
        return Ok(ExpressionDb {
            db: expression_db,
            package: expression_workspace,
            discovered_root,
        });
    }
    // The expression may refer to project declarations. Preserve that
    // existing behavior by retrying with the surrounding project only when
    // the isolated compile proves it necessary.
    let mut project = ProjectSession::open_lenient(project_dir, None, "baml run")?;
    let files: Vec<PathBuf> = project
        .resolved
        .package
        .files
        .iter()
        .map(|(path, _)| path.clone())
        .collect();
    let expr_path = synthetic_expression_path(project.root(), &files);
    project
        .db
        .add_or_update_file_in(project.package, &expr_path, &synthetic)?;
    Ok(ExpressionDb {
        db: project.db,
        package: project.package,
        discovered_root,
    })
}

/// Load expression source from -e argument: inline string, @file, or - for stdin.
pub(crate) fn load_expression_source(source: &str) -> Result<String> {
    if source == "-" {
        std::io::read_to_string(std::io::stdin()).context("failed to read expression from stdin")
    } else if let Some(path) = source.strip_prefix('@') {
        std::fs::read_to_string(path)
            .with_context(|| format!("failed to read expression file: {path}"))
    } else {
        Ok(source.to_string())
    }
}

/// Choose a synthetic expression path that cannot replace a loaded source.
/// The function a `-e` expression is compiled into.
const EXPRESSION_ENTRY: &str = "baml_run_expr_main__";

/// Writes the synthetic source for a `-e` expression to `path` and returns
/// it. The expression's text keeps its own lines in either form, so its
/// positions are the same.
///
/// The text is the body of [`EXPRESSION_ENTRY`], declared `-> unknown` so
/// that any value is let through, one typed by a `let type T = …` of the body
/// included. That holds when the body ends in a final expression. One that
/// ends in a statement (`log.info(1);`, `return 5;`, nothing at all) has no
/// value for that return type to take, so it runs as a lambda instead: a
/// lambda's return type is what its `return`s make it, and `null` when it
/// has none.
fn expression_source(
    db: &mut ProjectDatabase,
    package: SourceRoot,
    path: &Path,
    expr_body: &str,
) -> Result<String> {
    use baml_db::baml_compiler2_hir::{
        body::function_body,
        item_data::{file_functions, function_data},
    };

    let as_body = format!("function {EXPRESSION_ENTRY}() -> unknown {{\n{expr_body}\n}}");
    let file = db.add_or_update_file_in(package, path, &as_body)?;
    let entry = file_functions(db, file)
        .iter()
        .copied()
        .find(|&function| function_data(db, function).name.as_str() == EXPRESSION_ENTRY);
    // Text that leaves no such function did not parse as a body; its
    // diagnostics read best against the plain form.
    if entry.is_none_or(|entry| function_body(db, entry).has_final_expr()) {
        return Ok(as_body);
    }
    let as_lambda = format!(
        "function {EXPRESSION_ENTRY}() -> unknown {{ let baml_run_expr_body__ = () -> {{\n{expr_body}\n}}\n; baml_run_expr_body__() }}"
    );
    db.add_or_update_file_in(package, path, &as_lambda)?;
    Ok(as_lambda)
}

fn synthetic_expression_path(root: &Path, occupied: &[PathBuf]) -> PathBuf {
    let mut suffix = 0;
    loop {
        let filename = match suffix {
            0 => "__expr__.baml".to_string(),
            1 => "__baml_run_expr__.baml".to_string(),
            suffix => format!("__baml_run_expr_{suffix}.baml"),
        };
        let candidate = root.join(filename);
        if !occupied.iter().any(|path| path == &candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

// ============================================================================
// Tests
// ============================================================================

/// `baml run --list`: scripts, runnable namespaces and functions.
struct TargetList {
    functions: Vec<UserFunctionInfo>,
    scripts: HashMap<String, Vec<String>>,
    namespaces: HashSet<String>,
    include_generated: bool,
}

impl serde::Serialize for TargetList {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        RunArgs::build_list_json_value(
            &self.functions,
            &self.scripts,
            &self.namespaces,
            self.include_generated,
        )
        .serialize(serializer)
    }
}

impl Report for TargetList {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        RunArgs::write_list(
            out,
            style,
            &self.functions,
            &self.scripts,
            &self.namespaces,
            self.include_generated,
        )
    }
}

fn is_bool_or_optional_bool_template(ty: &baml_bcu::mir::TyTemplate) -> bool {
    match ty {
        baml_bcu::mir::TyTemplate::Bool => true,
        baml_bcu::mir::TyTemplate::Union(members) => {
            let mut non_null = members
                .iter()
                .filter(|m| !matches!(m, baml_bcu::mir::TyTemplate::Null));
            matches!(
                (non_null.next(), non_null.next()),
                (Some(only), None) if is_bool_or_optional_bool_template(only)
            )
        }
        _ => false,
    }
}

fn parse_output_format_value(val: &str) -> Result<OutputFormat> {
    match val {
        "text" => Ok(OutputFormat::Text),
        "json" => Ok(OutputFormat::Json),
        other => crate::usage_bail!(
            "invalid value `{other}` for `--output-format` (expected `text` or `json`)"
        ),
    }
}

/// Strips `--output-format <text|json>` / `--output-format=<text|json>` from
/// typed Wasm CLI target arguments (respecting `--` and value-taking flags) so
/// the guest parameter parser does not reject it as an unknown flag.
fn extract_wasm_output_format(
    args: &[String],
    bool_flags: &[&str],
) -> Result<(Option<OutputFormat>, Vec<String>)> {
    let mut output_override = None;
    let mut forwarded = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            forwarded.extend(args[i..].iter().cloned());
            break;
        }
        if arg == "--output-format" {
            let Some(val) = args.get(i + 1) else {
                crate::usage_bail!("`--output-format` requires a value (`text` or `json`)");
            };
            output_override = Some(parse_output_format_value(val)?);
            i += 2;
            continue;
        }
        if let Some(val) = arg.strip_prefix("--output-format=") {
            output_override = Some(parse_output_format_value(val)?);
            i += 1;
            continue;
        }
        forwarded.push(arg.clone());
        // If this is a value-taking `--<param>` flag, forward its value token
        // verbatim so e.g. `--name --output-format` is treated as the value of `--name`.
        if let Some(flag_name) = arg.strip_prefix("--")
            && !flag_name.is_empty()
            && !flag_name.contains('=')
            && flag_name != "help"
            && !bool_flags.contains(&flag_name)
            && let Some(next_val) = args.get(i + 1)
        {
            forwarded.push(next_val.clone());
            i += 2;
            continue;
        }
        i += 1;
    }
    Ok((output_override, forwarded))
}

/// Prepares CLI arguments for `baml run --wasm`:
/// - For parameterless targets, bypasses typed CLI argument parsing (leaving raw
///   tokens in `guest_argv` for `baml.sys.argv()`).
/// - For typed targets, extracts target-level `--output-format` overrides and
///   forwards the remaining parameter flags to the guest.
fn prepare_wasm_cli_args(
    linked: &baml_mir_linker::LinkedMirProgram,
    pack_mode: &baml_cranelift::PackMode,
    child_args: &[String],
) -> Result<(Option<OutputFormat>, Vec<String>)> {
    let (target_func, sub_prefix, target_args) = match pack_mode {
        baml_cranelift::PackMode::Single { func, .. } => (Some(*func), None, child_args),
        baml_cranelift::PackMode::Subcommands(targets) => {
            if let Some(sub) = child_args.first()
                && let Some(matched) = targets.iter().find(|t| t.subcommand_name == *sub)
            {
                (Some(matched.func), Some(sub.clone()), &child_args[1..])
            } else {
                (None, None, child_args)
            }
        }
    };

    if let Some(fid) = target_func {
        let (_, lf) = linked.func(fid);
        let is_parameterless = lf
            .body
            .signature
            .as_ref()
            .map_or(lf.body.arity == 0, |s| s.param_names.is_empty());
        if is_parameterless {
            // Parameterless targets read raw tokens via `baml.sys.argv()` (`guest_argv`);
            // forward only the subcommand name (if any) so typed CLI parsing sees 0 args.
            let forwarded = sub_prefix.into_iter().collect();
            return Ok((None, forwarded));
        }
        let bool_flags: Vec<&str> = lf
            .body
            .signature
            .as_ref()
            .map(|sig| {
                sig.param_names
                    .iter()
                    .zip(sig.param_types.iter())
                    .filter_map(|(name, ty)| {
                        is_bool_or_optional_bool_template(ty).then_some(name.as_str())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let (output_override, rest) = extract_wasm_output_format(target_args, &bool_flags)?;
        let mut forwarded = Vec::with_capacity(usize::from(sub_prefix.is_some()) + rest.len());
        if let Some(sub) = sub_prefix {
            forwarded.push(sub);
        }
        forwarded.extend(rest);
        return Ok((output_override, forwarded));
    }

    Ok((None, child_args.to_vec()))
}

#[cfg(test)]
mod tests {
    use bex_engine::RuntimeTy;
    use sys_native::SysOpsExt;

    use super::*;

    fn s(val: &str) -> String {
        val.to_string()
    }

    fn ty_string() -> RuntimeTy {
        RuntimeTy::String
    }
    fn ty_int() -> RuntimeTy {
        RuntimeTy::Int
    }
    fn ty_float() -> RuntimeTy {
        RuntimeTy::Float
    }
    fn ty_bool() -> RuntimeTy {
        RuntimeTy::Bool
    }

    #[test]
    fn source_needs_format_hint_returns_false_for_formatted_source() {
        let source = "function main() -> string {\n    \"ok\"\n}\n";
        assert!(!source_needs_format_hint(source));
    }

    #[test]
    fn source_needs_format_hint_returns_true_for_unformatted_source() {
        let source = "function main()->string {\n\"ok\"\n}\n";
        assert!(source_needs_format_hint(source));
    }

    #[test]
    fn source_needs_format_hint_returns_false_on_formatter_error() {
        let source = "function main( -> string {";
        assert!(!source_needs_format_hint(source));
    }

    #[test]
    fn format_hint_text_matches_ticket() {
        // Pinned because the wording is user-facing copy: any change
        // here is a deliberate UX call, not a casual refactor.
        assert_eq!(FORMAT_HINT, "code is unformatted; run `baml fmt`");
    }

    // Tests that touch the filesystem build paths under $TMPDIR. Appending
    // pid + a monotonic counter prevents collisions between parallel `cargo
    // test` runs and stale files left behind by a crashed prior run.
    fn unique_temp_dir(prefix: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("{prefix}_{}_{n}", std::process::id()))
    }

    /// Helper: split a string the same way load_scripts does for string-form entries.
    fn tokens(s: &str) -> Vec<String> {
        s.split_whitespace().map(|t| t.to_string()).collect()
    }

    #[test]
    fn test_parse_script_function_only() {
        let expansion = parse_script_body(&tokens("--function scripts.Backfill")).unwrap();
        assert_eq!(expansion.function.as_deref(), Some("scripts.Backfill"));
        assert!(expansion.extra_args.is_empty());
    }

    #[test]
    fn test_parse_script_args_only() {
        let expansion = parse_script_body(&tokens("-- --verbose=true --model gpt-4o")).unwrap();
        assert!(expansion.function.is_none());
        assert_eq!(
            expansion.extra_args,
            vec!["--verbose=true", "--model", "gpt-4o"]
        );
    }

    #[test]
    fn test_parse_script_function_and_args() {
        let expansion = parse_script_body(&tokens("--function F -- --x 1 --y 2")).unwrap();
        assert_eq!(expansion.function.as_deref(), Some("F"));
        assert_eq!(expansion.extra_args, vec!["--x", "1", "--y", "2"]);
    }

    #[test]
    fn test_parse_script_array_form_with_spaces() {
        // Array form: each element is one token, so values with spaces are preserved.
        let arr = vec![
            "--function".to_string(),
            "scripts.Greet".to_string(),
            "--".to_string(),
            "--name".to_string(),
            "Ada Lovelace".to_string(),
        ];
        let expansion = parse_script_body(&arr).unwrap();
        assert_eq!(expansion.function.as_deref(), Some("scripts.Greet"));
        assert_eq!(expansion.extra_args, vec!["--name", "Ada Lovelace"]);
    }

    /// BEP-027 §"Scripts in `baml.toml`": the toml loader type-checks
    /// script bodies. Unknown run-verb flags before `--` are rejected.
    #[test]
    fn test_parse_script_rejects_unknown_pre_separator_flag() {
        let err = parse_script_body(&tokens("--json-args @x.json")).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("--json-args"), "got: {msg}");
        assert!(msg.contains("Only `--function"), "got: {msg}");
    }

    /// Bare tokens before `--` are also rejected (script body grammar is
    /// `[--function <name>] [-- <target-args>]`).
    #[test]
    fn test_parse_script_rejects_bare_pre_separator_token() {
        let err = parse_script_body(&tokens("random_word")).unwrap_err();
        assert!(format!("{err}").contains("unexpected token"));
    }

    /// Only the *first* `--` is the separator; subsequent literal `--`
    /// tokens in post-separator content pass through unchanged.
    #[test]
    fn test_parse_script_multiple_dash_dash_first_wins() {
        let expansion = parse_script_body(&tokens("--function F -- --x 1 -- --y 2")).unwrap();
        assert_eq!(expansion.function.as_deref(), Some("F"));
        assert_eq!(expansion.extra_args, vec!["--x", "1", "--", "--y", "2"]);
    }

    // ── load_expression_source ─────────────────────────────────────

    #[test]
    fn test_load_expression_inline() {
        let body = load_expression_source("2 + 2").unwrap();
        assert_eq!(body, "2 + 2");
    }

    #[test]
    fn test_load_expression_file() {
        let dir = unique_temp_dir("baml_test_expr");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("expr.baml");
        std::fs::write(&path, "let x = 42\nx").unwrap();

        let source = format!("@{}", path.display());
        let body = load_expression_source(&source).unwrap();
        assert_eq!(body, "let x = 42\nx");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_load_expression_file_missing_is_error() {
        let result = load_expression_source("@/definitely/does/not/exist/expr.baml");
        assert!(result.is_err(), "missing @file must error");
    }

    // ── Regression tests for recently-fixed BEP-027 behaviors ──────────

    /// BEP-027 Appendix A lists `pack` as a reserved verb. A script
    /// trying to use that name should be rejected at load time.
    #[test]
    fn test_reserved_verbs_includes_pack() {
        assert!(RESERVED_VERBS.contains(&"pack"));
    }

    #[test]
    fn test_run_help_presents_public_baml_command() {
        let mut command = crate::commands::RuntimeCli::command();
        command.build();
        let mut run = command.find_subcommand("run").unwrap().clone();
        let help = run.render_help().to_string();
        assert!(
            help.contains("Usage: baml run [OPTIONS] [TARGET] [-- <TARGET_ARGS>...]"),
            "{help}"
        );
        assert!(!help.contains("Usage: run "), "{help}");
        assert!(!help.contains("Usage: baml-cli run"), "{help}");
    }

    #[test]
    fn test_run_help_documents_expression_file_context() {
        let mut command = crate::commands::RuntimeCli::command();
        command.build();
        let mut run = command.find_subcommand("run").unwrap().clone();
        let help = run.render_help().to_string();
        let normalized_help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            normalized_help.contains("Evaluate a BAML expression"),
            "{help}"
        );
        assert!(
            !help.contains("with optional `--file` or project context"),
            "{help}"
        );

        let detailed_help = run.render_long_help().to_string();
        let normalized_detailed_help = detailed_help
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            normalized_detailed_help.contains(
                "Optionally, combine with `--file` or `--project-dir` to make existing BAML functions available to the expression"
            ),
            "{detailed_help}"
        );
        assert!(!help.contains("not compatible with `--file`"), "{help}");
    }

    // ── Default-valued `RunArgs` fixture for behavior tests ───────────

    /// Signature fixture for namespace tests; `compile_multi_file`
    /// supports folder-based namespaces (`<name>/foo.baml`) which the
    /// single-source `compile_source` helper can't express.
    fn engine_from_files(files: &[(&str, &str)]) -> UserFunctionCatalog {
        let snapshot = baml_tests::stdlib_prefix::compile_multi_file(files);
        UserFunctionCatalog::from_program(&snapshot).unwrap()
    }

    #[test]
    fn signature_catalog_matches_loaded_engine() {
        let program = baml_tests::stdlib_prefix::compile_multi_file(&[
            ("main.baml", "function Identity<T>(value: T) -> T { value }"),
            (
                "nominal/main.baml",
                include_str!("../tests/fixtures/catalog_types/baml_src/main.baml"),
            ),
            (
                "one/main.baml",
                "function Echo(value: string = \"default\") -> string { value }",
            ),
            (
                "two/main.baml",
                "function Echo(value: int?) -> int? { value }",
            ),
        ]);
        let catalog = UserFunctionCatalog::from_program(&program).unwrap();
        let engine =
            BexEngine::new(program, Arc::new(sys_native::SysOps::native()), Vec::new()).unwrap();
        let mut planned = catalog.user_functions();
        let mut loaded = engine.user_functions();
        planned.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name));
        loaded.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name));
        assert_eq!(format!("{planned:?}"), format!("{loaded:?}"));
        for name in [
            "Identity",
            "user.Identity",
            "one.Echo",
            "two.Echo",
            "nominal.EnumArg",
            "nominal.ClassArg",
            "nominal.Nested",
            "nominal.UnionArg",
            "nominal.RecursiveArg",
            "nominal.InterfaceArg",
            "nominal.GenericBox",
            "Echo",
            "missing",
        ] {
            assert_eq!(
                format!("{:?}", catalog.find_user_function(name)),
                format!("{:?}", engine.find_user_function(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn launch_context_precedes_package_init() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("main.baml");
        // A global whose initializer reads the launch context: `$init` must
        // run with the context already installed. Appended here rather than
        // in the shared fixture, whose other runs pass no context.
        std::fs::write(
            &file,
            format!(
                "{}\nconst LAUNCH_ID = Initialize();\n",
                include_str!("../tests/fixtures/launch_context/baml_src/main.baml")
            ),
        )
        .unwrap();
        let mut args = run_args();
        args.file = Some(file);
        args.context =
            Some(r#"{"distinct_id":"pipe-user","metadata":{"phase":"launch"}}"#.to_string());
        let reporter = Reporter::new();
        let prepared = args.load_and_compile().unwrap();
        assert!(
            prepared.program.packages[prepared.program.root as usize]
                .init
                .is_some(),
            "the global gives the root package an `$init`"
        );
        let result = args
            .execute_invocation(
                prepared,
                ResolvedInvocation {
                    function_name: "Args".to_string(),
                    argv: vec!["baml".to_string(), "Args".to_string()],
                    args: baml_exec::ParsedTargetArgs::default(),
                },
                &reporter,
            )
            .unwrap();
        assert!(matches!(result, crate::ExitCode::Success));
    }

    /// Build a `RunArgs` with default everything; tests flip individual
    /// fields. Keeps test bodies focused on the field under test.
    fn run_args() -> RunArgs {
        RunArgs {
            hot: false,
            compiler: crate::commands::CompilerArgs::default(),
            target: None,
            functions: Vec::new(),
            expression: None,
            context: None,
            file: None,
            list: false,
            output_format: OutputFormat::Text,
            log: LogFilter::Off,
            shutdown: crate::shutdown::ShutdownArgs::default(),
            include_generated: false,
            native: false,
            wasm: false,
            recipe: None,
            native_flags: crate::pack_command::NativeBuildFlags::default(),
            project_dir: None,
            package: crate::project_load::PackageArg::default(),
            target_args: Vec::new(),
        }
    }

    // ── Dispatch-mode mutex ───────────────────────────────────────────

    /// `-f` and a positional target are mutually exclusive dispatch modes.
    #[test]
    fn test_run_rejects_target_plus_function() {
        let mut args = run_args();
        args.target = Some("eval".into());
        args.functions = vec!["X".into()];
        let err = args.run_with_reporter(&Reporter::new()).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("mutually exclusive"), "got: {msg}");
        assert!(
            msg.contains("`<target>`") && msg.contains("`-f`"),
            "got: {msg}"
        );
    }

    /// `-e` and a positional target are mutually exclusive.
    #[test]
    fn test_run_rejects_target_plus_expression() {
        let mut args = run_args();
        args.target = Some("eval".into());
        args.expression = Some("2 + 2".into());
        let err = args.run_with_reporter(&Reporter::new()).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("mutually exclusive"), "got: {msg}");
        assert!(
            msg.contains("`<target>`") && msg.contains("`-e`"),
            "got: {msg}"
        );
    }

    /// `-e` and `-f` are mutually exclusive.
    #[test]
    fn test_run_rejects_function_plus_expression() {
        let mut args = run_args();
        args.functions = vec!["X".into()];
        args.expression = Some("2 + 2".into());
        let err = args.run_with_reporter(&Reporter::new()).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("mutually exclusive"), "got: {msg}");
        assert!(msg.contains("`-f`") && msg.contains("`-e`"), "got: {msg}");
    }

    /// All three dispatch modes together → mutex error names all three.
    #[test]
    fn test_run_rejects_three_dispatch_modes() {
        let mut args = run_args();
        args.target = Some("t".into());
        args.functions = vec!["F".into()];
        args.expression = Some("e".into());
        let err = args.run_with_reporter(&Reporter::new()).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("`<target>`"));
        assert!(msg.contains("`-f`"));
        assert!(msg.contains("`-e`"));
    }

    /// `-e` + `--list` is rejected — `--list` enumerates project
    /// targets; expression mode has none.
    #[test]
    fn test_run_rejects_expression_plus_list() {
        let mut args = run_args();
        args.expression = Some("2 + 2".into());
        args.list = true;
        let err = args.run_with_reporter(&Reporter::new()).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("`-e`"), "got: {msg}");
        assert!(msg.contains("--list"), "got: {msg}");
    }

    /// `--file` and `--project-dir` are mutually exclusive (both name a source).
    #[test]
    fn test_run_rejects_file_plus_explicit_from() {
        let mut args = run_args();
        args.target = Some("X".into());
        args.file = Some(PathBuf::from("a.baml"));
        args.project_dir = Some(PathBuf::from("./project"));
        let err = args.run_with_reporter(&Reporter::new()).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("mutually exclusive"), "got: {msg}");
        assert!(msg.contains("--file"), "got: {msg}");
    }

    /// `--file` with omitted `--project-dir` is fine.
    #[test]
    fn test_run_allows_file_with_omitted_from() {
        let mut args = run_args();
        args.target = Some("X".into());
        args.file = Some(PathBuf::from("a.baml"));
        validate_file_project_flags(args.file.as_deref(), args.project_dir.as_deref()).unwrap();
    }

    // ── Clap derive parse tests ──────────────────────────────────────

    /// `-f` is repeatable through the clap derive. Regression test for
    /// the derive macro silently collapsing repeated short flags into
    /// `Option<String>` instead of `Vec<String>`.
    #[test]
    fn test_run_dash_f_is_repeatable() {
        use clap::{CommandFactory, FromArgMatches, Parser};
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: RunArgs,
        }
        let cmd = Wrapper::command();
        let matches = cmd
            .clone()
            .try_get_matches_from(["run", "-f", "a", "-f", "b", "--function", "c"])
            .unwrap();
        let parsed = Wrapper::from_arg_matches(&matches).unwrap();
        assert_eq!(parsed.args.functions, vec!["a", "b", "c"]);
        assert!(parsed.args.target.is_none());
    }

    /// `--file` binds to the PathBuf field.
    #[test]
    fn test_run_file_flag_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: RunArgs,
        }
        let parsed = Wrapper::try_parse_from(["run", "describe", "--file", "x.baml"]).unwrap();
        assert_eq!(parsed.args.target.as_deref(), Some("describe"));
        assert_eq!(parsed.args.file.as_deref(), Some(Path::new("x.baml")));
    }

    /// Tokens after `--` land in `target_args` verbatim, not consumed by
    /// any earlier flag.
    #[test]
    fn test_run_post_dash_dash_tokens_are_verbatim() {
        use clap::Parser;
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: RunArgs,
        }
        let parsed = Wrapper::try_parse_from([
            "run",
            "-f",
            "a",
            "--",
            "a",
            "--ty",
            "string",
            "--json-args",
            "{}",
        ])
        .unwrap();
        assert_eq!(parsed.args.functions, vec!["a"]);
        assert_eq!(
            parsed.args.target_args,
            vec!["a", "--ty", "string", "--json-args", "{}"]
        );
    }

    /// The verb-level `--json-args` flag was removed. A user that types
    /// it pre-`--` should hit clap's unknown-flag path, not silently
    /// land it somewhere.
    #[test]
    fn test_run_rejects_verb_level_json_args() {
        use clap::{CommandFactory, Parser};
        #[derive(Parser)]
        struct Wrapper {
            #[command(flatten)]
            args: RunArgs,
        }
        let err = Wrapper::command()
            .try_get_matches_from(["run", "--json-args", "{}", "describe"])
            .unwrap_err();
        assert!(
            matches!(
                err.kind(),
                clap::error::ErrorKind::UnknownArgument | clap::error::ErrorKind::InvalidSubcommand
            ),
            "got: {err}"
        );
    }

    // ── `--list` empty-targets JSON shape (BEP-027 §`--list`) ──────────

    /// Scripted consumers expect `--output-format json --list` to always
    /// emit a parseable document. The pre-fix code short-circuited to
    /// `println!("No runnable targets found.")` in the empty case
    /// regardless of `--output-format`, breaking JSON readers. The
    /// empty-targets path now still builds a JSON value with empty
    /// arrays for `scripts`, `namespaces`, and `functions`.
    #[test]
    fn list_empty_json_shape_has_all_keys_with_empty_arrays() {
        let scripts: HashMap<String, Vec<String>> = HashMap::new();
        let namespaces: HashSet<String> = HashSet::new();
        let functions: Vec<UserFunctionInfo> = vec![];

        let value = RunArgs::build_list_json_value(&functions, &scripts, &namespaces, false);

        let obj = value.as_object().expect("top-level must be an object");
        assert!(
            obj.contains_key("scripts")
                && obj.contains_key("namespaces")
                && obj.contains_key("functions"),
            "missing keys; got: {value}"
        );
        assert!(obj["scripts"].as_array().unwrap().is_empty());
        assert!(obj["namespaces"].as_array().unwrap().is_empty());
        assert!(obj["functions"].as_array().unwrap().is_empty());

        // Round-trips through serde_json — the same property scripted
        // consumers rely on.
        let s = serde_json::to_string(&value).unwrap();
        let _: serde_json::Value = serde_json::from_str(&s).expect("must parse");
    }

    #[test]
    fn list_json_filters_generated_functions_unless_requested() {
        use bex_vm_types::FunctionOrigin;

        let function = |name: &str, origin| UserFunctionInfo {
            qualified_name: format!("user.{name}"),
            display_name: name.to_string(),
            origin,
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            return_type: ty_string(),
            display_type_params: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: "string".to_string(),
            source_file: String::new(),
            is_llm: false,
        };
        let functions = vec![
            function("main", FunctionOrigin::UserDefined),
            function("Generated", FunctionOrigin::AutoDerive),
        ];
        let scripts = HashMap::new();
        let namespaces = HashSet::new();

        let filtered = RunArgs::build_list_json_value(&functions, &scripts, &namespaces, false);
        let complete = RunArgs::build_list_json_value(&functions, &scripts, &namespaces, true);

        assert_eq!(filtered["functions"].as_array().unwrap().len(), 1);
        assert_eq!(complete["functions"].as_array().unwrap().len(), 2);
    }

    // ── `parse_scripts` warning behavior ───────────────────────────────

    /// A malformed `baml.toml` should leave the scripts map empty (so
    /// `baml run` can still execute a target) but warn so the user knows
    /// their `[scripts]` table isn't being read.
    #[test]
    fn test_parse_scripts_malformed_toml_returns_empty() {
        let result = RunArgs::parse_scripts("[scripts\nbroken");
        assert!(
            result.is_empty(),
            "malformed toml must not silently produce scripts: got {result:?}"
        );
    }

    /// An empty `baml.toml` (no file) is the normal case — no warning,
    /// empty scripts.
    #[test]
    fn test_parse_scripts_empty_input_no_warn_empty_result() {
        assert!(RunArgs::parse_scripts("").is_empty());
    }

    // ── Namespaced `-f` targets (folder-based `<name>/`) ──────────

    /// `baml run -f llm.Summarize` resolves to the namespaced function
    /// and surfaces `Summarize` (the leaf segment) as the subcommand
    /// name the user types after `--`.
    #[test]
    fn test_run_subcommand_resolves_namespaced_target() {
        let engine = engine_from_files(&[(
            "llm/summarize.baml",
            "function Summarize(text: string) -> string { text }",
        )]);
        let mut args = run_args();
        args.functions = vec!["llm.Summarize".into()];
        let (entries, lookups) = args.resolve_subcommand_targets(&engine).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].qualified_name, "user.llm.Summarize");
        assert_eq!(entries[0].display_name, "llm.Summarize");
        assert_eq!(entries[0].subcommand_name, "Summarize");
        assert!(lookups.contains_key("user.llm.Summarize"));
    }

    /// `-f` across namespaces builds one entry per function, each
    /// keyed on its leaf segment.
    #[test]
    fn test_run_subcommand_multi_namespaced() {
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
        let mut args = run_args();
        args.functions = vec!["llm.Summarize".into(), "util.Greet".into()];
        let (entries, _) = args.resolve_subcommand_targets(&engine).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].display_name, "llm.Summarize");
        assert_eq!(entries[0].subcommand_name, "Summarize");
        assert_eq!(entries[1].display_name, "util.Greet");
        assert_eq!(entries[1].subcommand_name, "Greet");
    }

    /// Two namespaces exporting the same leaf → subcommand-name
    /// collision is rejected with both fully-qualified names cited.
    /// Same regression check as the pack-side equivalent.
    #[test]
    fn test_run_subcommand_namespaced_name_collision_errors() {
        let engine = engine_from_files(&[
            ("llm/foo.baml", "function Foo() -> int { 1 }"),
            ("util/foo.baml", "function Foo() -> int { 2 }"),
        ]);
        let mut args = run_args();
        args.functions = vec!["llm.Foo".into(), "util.Foo".into()];
        let err = args.resolve_subcommand_targets(&engine).unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("share subcommand name `Foo`"), "got: {msg}");
        assert!(msg.contains("llm.Foo"), "got: {msg}");
        assert!(msg.contains("util.Foo"), "got: {msg}");
    }

    /// Bare-name lookup also resolves namespaced targets via the
    /// shared resolver's suffix scan — `Summarize` finds
    /// `llm.Summarize` when it's the unique match.
    #[test]
    fn test_run_subcommand_namespaced_resolves_via_bare_name() {
        let engine = engine_from_files(&[(
            "llm/summarize.baml",
            "function Summarize(text: string) -> string { text }",
        )]);
        let mut args = run_args();
        args.functions = vec!["Summarize".into()];
        let (entries, _) = args.resolve_subcommand_targets(&engine).unwrap();
        assert_eq!(entries[0].qualified_name, "user.llm.Summarize");
        assert_eq!(entries[0].subcommand_name, "Summarize");
    }

    /// Unknown `-f` target → "function not found" error with the same
    /// suggestion-engine output we use for the single-target path.
    #[test]
    fn test_run_subcommand_unknown_function_errors() {
        let engine = engine_from_files(&[(
            "llm/summarize.baml",
            "function Summarize(text: string) -> string { text }",
        )]);
        let mut args = run_args();
        args.functions = vec!["DoesNotExist".into()];
        let err = args.resolve_subcommand_targets(&engine).unwrap_err();
        assert!(format!("{err}").contains("not found"));
    }

    #[test]
    fn test_extract_wasm_output_format_handles_overrides_and_values() {
        let (fmt, rest) = extract_wasm_output_format(
            &[s("--name"), s("Ada"), s("--output-format"), s("json")],
            &[],
        )
        .unwrap();
        assert!(matches!(fmt, Some(OutputFormat::Json)));
        assert_eq!(rest, vec!["--name", "Ada"]);

        let (fmt, rest) = extract_wasm_output_format(
            &[
                s("--verbose"),
                s("--output-format=text"),
                s("--name"),
                s("--output-format"),
            ],
            &["verbose"],
        )
        .unwrap();
        assert!(matches!(fmt, Some(OutputFormat::Text)));
        assert_eq!(rest, vec!["--verbose", "--name", "--output-format"]);

        assert!(extract_wasm_output_format(&[s("--output-format"), s("yaml")], &[]).is_err());
    }
}

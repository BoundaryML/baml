#![allow(clippy::print_stderr)]

use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::mir::{FunctionMeta, FunctionOrigin};
use baml_db::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRoot};
use clap::Args;

use crate::{
    output::{CommandContext, RawCommand, Report, Style},
    project_load::{
        find_project_root_from, is_in_project, one_project_dir, resolve_standalone_file,
        validate_file_project_flags, workspace_db,
    },
    project_session::ProjectSession,
    reporter::Reporter,
};

pub(crate) const LOG_ENV: &str = "BAML_LOG";

#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogFilter {
    Off,
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogFilter {
    pub(crate) const fn as_env_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
}

impl From<OutputFormat> for crate::output::OutputFormat {
    fn from(format: OutputFormat) -> Self {
        match format {
            OutputFormat::Text => Self::Text,
            OutputFormat::Json => Self::Json,
        }
    }
}

/// Metadata for one runnable function shown by `baml run --list`.
#[derive(Clone, Debug)]
struct ListedFunction {
    qualified_name: String,
    display_name: String,
    origin: FunctionOrigin,
    param_names: Vec<String>,
    param_has_default: Vec<bool>,
    display_type_params: Vec<String>,
    display_param_types: Vec<String>,
    display_return_type: String,
    is_llm: bool,
}

fn listed_functions(linked: &baml_mir_linker::LinkedMirProgram) -> Vec<ListedFunction> {
    let root = linked.package(linked.root_package);
    let mut packages = Vec::with_capacity(1 + root.edges.len());
    packages.push((root.display_name.as_str(), linked.root_package, true));
    for edge in &root.edges {
        if edge.target == linked.root_package {
            continue;
        }
        if !matches!(
            linked.package(edge.target).kind,
            baml_mir_linker::PackageKind::Ordinary
        ) {
            continue;
        }
        packages.push((edge.name.as_str(), edge.target, false));
    }

    let mut out = Vec::new();
    for (spelling, pkg_idx, is_root_pkg) in packages {
        let pkg = linked.package(pkg_idx);
        for raw in pkg.func_range.clone() {
            let func_id = baml_bcu::FuncId::new(raw);
            let (_, lf) = linked.func(func_id);
            if !lf.body.origin.is_user_callable()
                || !matches!(lf.body.kind, baml_bcu::mir::MirFunctionKind::Bytecode(_))
            {
                continue;
            }
            let local_path = match &lf.key {
                baml_bcu::FuncKey::Free(wire) => {
                    if wire.namespace().is_empty() {
                        wire.name().to_string()
                    } else {
                        let ns: Vec<&str> =
                            wire.namespace().iter().map(baml_db::Name::as_str).collect();
                        format!("{}.{}", ns.join("."), wire.name())
                    }
                }
                baml_bcu::FuncKey::Method { class, name } => {
                    let (_, td) = linked.type_def(*class);
                    if td.namespace.is_empty() {
                        format!("{}.{}", td.name, name)
                    } else {
                        let ns: Vec<&str> =
                            td.namespace.iter().map(baml_db::Name::as_str).collect();
                        format!("{}.{}.{}", ns.join("."), td.name, name)
                    }
                }
                _ => continue,
            };
            let qualified_name = format!("{spelling}.{local_path}");
            let display_name = if is_root_pkg {
                local_path
            } else {
                qualified_name.clone()
            };
            let sig = lf.body.signature.as_ref();
            out.push(ListedFunction {
                qualified_name,
                display_name,
                origin: lf.body.origin,
                param_names: sig.map(|s| s.param_names.clone()).unwrap_or_default(),
                param_has_default: sig.map(|s| s.param_has_default.clone()).unwrap_or_default(),
                display_type_params: sig
                    .map(|s| s.display_type_params.clone())
                    .unwrap_or_default(),
                display_param_types: sig
                    .map(|s| s.display_param_types.clone())
                    .unwrap_or_default(),
                display_return_type: sig
                    .map(|s| s.display_return_type.clone())
                    .unwrap_or_else(|| "void".to_string()),
                is_llm: matches!(lf.body.body_meta, Some(FunctionMeta::Llm)),
            });
        }
    }
    out
}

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
        env = LOG_ENV,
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

    /// Include compiler-synthesized functions in `--list` output.
    #[arg(long, help_heading = "Run output options")]
    pub include_generated: bool,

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

// ============================================================================
// Main entry point
// ============================================================================

/// A standalone source loaded into its own workspace database.
pub(crate) struct StandaloneSource {
    pub(crate) db: ProjectDatabase,
    pub(crate) package: SourceRoot,
    file: PathBuf,
    content: String,
    root: PathBuf,
    pub(crate) needs_format_hint: bool,
}

impl RunArgs {
    /// Emit the "your code is unformatted" advisory. This is the one
    /// user-facing warning `baml run` keeps on successful execution.
    fn emit_format_hint_if_needed(reporter: &Reporter, needs_format_hint: bool) {
        if needs_format_hint {
            reporter.warning(FORMAT_HINT);
        }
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

        self.native_flags.validate(true)?;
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
            let expr_body = load_expression_source(expr_source)?;
            return self.run_native_expression(&expr_body, reporter);
        }

        if self.list {
            let (db, package, linked, _) = crate::pack_command::load_linked_mir_unoptimized(
                self.file.as_deref(),
                self.project_dir.as_deref(),
                "cannot run: compilation errors found",
            )?;
            let mut functions = listed_functions(&linked);
            functions.sort_by(|a, b| a.display_name.cmp(&b.display_name));
            let scripts = if self.file.is_some() {
                HashMap::new()
            } else {
                let (_toml_path, toml_content) = Self::project_toml(&db, package);
                Self::parse_scripts(&toml_content)
            };
            let namespaces = collect_namespaces(&functions);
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

        self.run_native(reporter)
    }

    // ========================================================================
    // Recipe execution (`baml run --recipe cloudflare-workers`)
    // ========================================================================

    fn run_recipe(
        &self,
        recipe: crate::recipe::Recipe,
        reporter: &Reporter,
    ) -> Result<crate::ExitCode> {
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
                    prepare_cli_args(&linked, &pack_mode, &effective_args, false)?;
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
                prepare_cli_args(linked, pack_mode, child_args, false)?;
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
            let (output_override, forwarded_args) =
                prepare_cli_args(linked, pack_mode, child_args, true)?;
            let effective_format = output_override.unwrap_or(self.output_format);
            let quiet = Reporter::quiet();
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
                &quiet,
            )?;
            let mut cmd = std::process::Command::new(&exe.path);
            cmd.args(&forwarded_args)
                .env(LOG_ENV, self.log.as_env_str())
                .stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit());
            if matches!(effective_format, OutputFormat::Json) {
                cmd.env("BAML_CLI_OUTPUT_FORMAT", "json")
                    .env("BAML_LOG_STREAM", "stderr");
            } else {
                cmd.env_remove("BAML_CLI_OUTPUT_FORMAT")
                    .env("BAML_LOG_STREAM", "stdout");
            }
            let st = cmd.status().with_context(|| {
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
        functions: &[ListedFunction],
        scripts: &HashMap<String, Vec<String>>,
        namespaces: &HashSet<String>,
        include_generated: bool,
    ) -> io::Result<()> {
        if functions.is_empty() && scripts.is_empty() && namespaces.is_empty() {
            return writeln!(out, "no runnable targets found");
        }

        let header = |out: &mut dyn Write, s: &str| writeln!(out, "{}", style.accent(s));

        // Visible by default: user-authored entries only. Pass
        // `--include-generated` to expose compiler-synthesized helpers
        // (autoderive `to_json` / `from_json` per class, companion
        // `$new` constructors per client, internal `$init` etc).
        let visible: Vec<&ListedFunction> = if include_generated {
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
        functions: &[ListedFunction],
        scripts: &HashMap<String, Vec<String>>,
        namespaces: &HashSet<String>,
        include_generated: bool,
    ) -> serde_json::Value {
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
fn collect_namespaces(functions: &[ListedFunction]) -> HashSet<String> {
    functions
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
    use clap::error::ErrorKind;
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
    functions: Vec<ListedFunction>,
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
fn prepare_cli_args(
    linked: &baml_mir_linker::LinkedMirProgram,
    pack_mode: &baml_cranelift::PackMode,
    child_args: &[String],
    keep_parameterless_args: bool,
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
            if keep_parameterless_args {
                return Ok((None, child_args.to_vec()));
            }
            // Parameterless Wasm targets read raw tokens via `baml.sys.argv()` (`guest_argv`);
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
    use super::*;

    fn s(val: &str) -> String {
        val.to_string()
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

    /// Build a `RunArgs` with default everything; tests flip individual
    /// fields. Keeps test bodies focused on the field under test.
    fn run_args() -> RunArgs {
        RunArgs {
            compiler: crate::commands::CompilerArgs::default(),
            target: None,
            functions: Vec::new(),
            expression: None,
            file: None,
            list: false,
            output_format: OutputFormat::Text,
            log: LogFilter::Off,
            include_generated: false,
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
        let functions: Vec<ListedFunction> = vec![];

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
        let function = |name: &str, origin| ListedFunction {
            qualified_name: format!("user.{name}"),
            display_name: name.to_string(),
            origin,
            param_names: Vec::new(),
            param_has_default: Vec::new(),
            display_type_params: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: "string".to_string(),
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

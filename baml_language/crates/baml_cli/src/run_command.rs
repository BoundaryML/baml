#![allow(clippy::print_stderr)]

use std::{
    collections::BTreeMap,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::mir::FunctionOrigin;
use baml_cranelift::PackMode;
use baml_db::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRoot};
use baml_mir_linker::LinkedMirProgram;
use clap::Args;
use serde::Serialize;

use crate::{
    ExitCode,
    native_build::Program,
    output::{CommandContext, RawCommand, Report, Style},
    pack_command::{
        ResolvedNativeTarget, collect_functions, collect_native_callables, find_native_callable,
        link, load_linked_mir, resolve_native_targets, resolve_one_native,
        validate_native_help_params,
    },
    project_load::{
        ResolvedProject, Source, not_in_a_project, resolve_standalone_file,
        validate_file_project_flags, workspace_db,
    },
    project_session::{CLI_OPT_LEVEL, ProjectSession},
    recipe::Recipe,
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
    pub recipe: Option<Recipe>,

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

/// What the program of `baml run` does.
struct Invocation {
    entry: PackMode,
    /// How the command line spells what to run: `baml.sys.argv()[1]`.
    name: String,
    /// The program's own arguments.
    args: Vec<String>,
}

/// `run` owns stdout: the program's own output passes through untouched, and
/// the returned value follows it in the selected format.
impl RawCommand for RunArgs {
    fn run(&self, cx: &CommandContext) -> Result<ExitCode> {
        let mut args = self.clone();
        args.project_dir.clone_from(&cx.project_dir);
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
    fn run_with_reporter(&self, reporter: &Reporter) -> Result<ExitCode> {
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
        crate::macros::configure(self.native_flags.rust, false);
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

        let name = self.package.package.as_deref();
        if self.file.is_some() && name.is_some() {
            crate::usage_bail!("`--file` loads one file and no package; leave out `-p`.");
        }
        let (file, project_dir) = (self.file.as_deref(), self.project_dir.as_deref());

        if let Some(source) = &self.expression {
            let expression = load_expression_source(source)?;
            let (db, package) = expression_db(file, project_dir, name, &expression)?;
            let linked = link(
                &db,
                package,
                "cannot evaluate expression: compilation errors",
            )?;
            let entry = resolve_one_native(&collect_native_callables(&linked), EXPRESSION_ENTRY)?;
            let invocation = Invocation {
                entry: entry.entry(),
                name: expression,
                args: self.target_args.clone(),
            };
            return self.launch(&db, package, linked, invocation, reporter);
        }

        // Helpful redirect when the user typed a path as the positional
        // (e.g. `baml run baml_src/main.baml`). Positional `<TARGET>` is
        // always a function name; for a `.baml` source use `--file`.
        if let Some(target) = &self.target
            && !self.list
            && looks_like_path(target)
        {
            crate::usage_bail!(
                "positional `<TARGET>` is a function name, not a file path. \
                 For a single-file source, use `--file {target}` and pass the \
                 function via `-f <NAME>`. For example:\n\
                 \n    `baml run --file {target} -f <NAME>`\n",
            );
        }

        let Some(source) = Source::find(file, project_dir, name, "baml run")? else {
            if self.target.is_none() && self.functions.is_empty() && !self.list {
                return Ok(Self::print_run_help());
            }
            return Err(not_in_a_project(project_dir)?);
        };
        let scripts = match &source {
            Source::File(_) => BTreeMap::new(),
            Source::Package(package) => Self::parse_scripts(package.text.as_deref().unwrap_or("")),
        };
        let (db, package, linked) =
            load_linked_mir(&source, "cannot run: compilation errors found")?;
        if self.list {
            let targets = TargetList::new(&linked, scripts, self.include_generated);
            crate::output::write(self.output_format.into(), &targets)?;
            return Ok(ExitCode::Success);
        }
        let Some(invocation) = self.resolve(&linked, scripts)? else {
            return Ok(Self::print_run_help());
        };
        // The one warning `baml run` keeps when all goes well.
        if needs_format_hint(&db, package) {
            reporter.warning(FORMAT_HINT);
        }
        self.launch(&db, package, linked, invocation, reporter)
    }

    /// What the command line asks to run. `None` if it names nothing, and there
    /// is no `main` to run instead.
    fn resolve(
        &self,
        linked: &LinkedMirProgram,
        mut scripts: BTreeMap<String, Vec<String>>,
    ) -> Result<Option<Invocation>> {
        if !self.functions.is_empty() {
            let (entry, targets) = resolve_native_targets(linked, None, &self.functions)?;
            validate_native_help_params(linked, &targets)?;
            if self.recipe.is_some() {
                return self.pick(&targets).map(Some);
            }
            return Ok(Some(Invocation {
                entry,
                name: self.target_args.first().cloned().unwrap_or_default(),
                args: self.target_args.clone(),
            }));
        }

        let callables = collect_native_callables(linked);
        let target = self.target.as_deref().unwrap_or(ENTRY_POINT);
        let mut args = Vec::new();
        let found = if let Some(script) = scripts.remove(target) {
            let ScriptExpansion {
                function,
                extra_args,
            } = parse_script_body(&script)?;
            args = extra_args;
            match function {
                Some(function) => resolve_one_native(&callables, &function)?,
                None => find_native_callable(&callables, ENTRY_POINT)?.ok_or_else(|| {
                    anyhow!(
                        "script `{target}` has no `--function` and the project has no \
                         `{ENTRY_POINT}`. Add `--function <name>` to the script body."
                    )
                })?,
            }
        } else if let Some(found) = find_native_callable(&callables, target)? {
            found
        } else if self.target.is_none() && self.file.is_none() {
            return Ok(None);
        } else if !target.ends_with(&format!(".{ENTRY_POINT}"))
            && let Some(found) =
                find_native_callable(&callables, &format!("{target}.{ENTRY_POINT}"))?
        {
            found
        } else {
            resolve_one_native(&callables, target)?
        };
        validate_native_help_params(linked, std::slice::from_ref(&found))?;
        args.extend(self.target_args.iter().cloned());
        Ok(Some(Invocation {
            entry: found.entry(),
            name: target.to_owned(),
            args,
        }))
    }

    /// A recipe runs one function: of several `-f`, the one named after `--`.
    fn pick(&self, targets: &[ResolvedNativeTarget]) -> Result<Invocation> {
        let named = self.target_args.first().and_then(|first| {
            targets
                .iter()
                .find(|target| [&target.subcommand_name, &target.display_name].contains(&first))
        });
        let (target, args) = match (named, targets) {
            (Some(target), _) => (target, &self.target_args[1..]),
            (None, [only]) => (only, &self.target_args[..]),
            (None, _) => crate::usage_bail!(
                "pass the target function name after `--` when multiple `-f` targets are given"
            ),
        };
        Ok(Invocation {
            entry: target.entry(),
            name: target.display_name.clone(),
            args: args.to_vec(),
        })
    }

    /// Builds the program and runs it in this one's place.
    fn launch(
        &self,
        db: &ProjectDatabase,
        package: SourceRoot,
        linked: LinkedMirProgram,
        invocation: Invocation,
        reporter: &Reporter,
    ) -> Result<ExitCode> {
        let Invocation { entry, name, args } = invocation;
        let program = Program::with_entry(db, package, linked, entry, CLI_OPT_LEVEL);
        let guest_argv = Self::build_argv(name, &args);
        let flags = &self.native_flags;
        let is_wasm = self.wasm || self.recipe.is_some();
        let (format, args) = match self.recipe {
            // Its arguments are the body of a request.
            Some(Recipe::CloudflareWorkers) => (None, args),
            _ => prepare_cli_args(&program, &args, !is_wasm)?,
        };
        let is_json = format.unwrap_or(self.output_format) == OutputFormat::Json;

        let mut runnable = match self.recipe {
            Some(Recipe::CloudflareWorkers) => {
                crate::recipe::compile_temp_cloudflare_workers_runner(
                    "baml-run-cf-worker-",
                    &program,
                    &args,
                    Some(&guest_argv),
                    is_json,
                    flags,
                    reporter,
                )?
            }
            _ if is_wasm => {
                let options = crate::wasm_build::TempWasmRunOptions {
                    guest_argv: Some(guest_argv),
                    output_format_json: is_json,
                };
                let mut runnable = crate::wasm_build::compile_temp_wasm_runner(
                    "baml-run-wasm-",
                    "baml_run_wasm",
                    &program,
                    flags,
                    &options,
                    reporter,
                )?;
                runnable.command.args(&args);
                runnable
            }
            _ => {
                let mut runnable = crate::pack_command::compile_temp_native_exe(
                    "baml-run-native-",
                    "baml_run_native",
                    &program,
                    flags,
                    &Reporter::quiet(),
                )?;
                let command = runnable.command.args(&args);
                if is_json {
                    command
                        .env("BAML_CLI_OUTPUT_FORMAT", "json")
                        .env("BAML_LOG_STREAM", "stderr");
                } else {
                    command
                        .env_remove("BAML_CLI_OUTPUT_FORMAT")
                        .env("BAML_LOG_STREAM", "stdout");
                }
                runnable
            }
        };
        runnable.command.env(LOG_ENV, self.log.as_env_str());
        let ended = crate::launch::Launched::spawn(&mut runnable.command)?.wait()?;
        Ok(ended.status.into())
    }

    /// Build the argv vector exposed to BAML via `baml.sys.argv()`.
    ///
    /// Per BEP-027 §"`baml.argv`":
    ///   [0] = path to the `baml` executable
    ///   [1] = entry path (`target`, `expr_body`, or `""` placeholder patched
    ///         after subcommand parsing)
    ///   [2+] = the arguments of the script, if it is one, and the user tokens
    ///         after `--`, verbatim
    fn build_argv(entry: String, args: &[String]) -> Vec<String> {
        let executable = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "baml".to_string());
        let mut argv = vec![executable, entry];
        argv.extend(args.iter().cloned());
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
    fn parse_scripts(content: &str) -> BTreeMap<String, Vec<String>> {
        let manifest = match baml_db::manifest::parse(content) {
            Ok(m) => m,
            Err(_e) => {
                return BTreeMap::new();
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

    /// Guidance for a `baml run` that found nothing to run. The command
    /// failed, so stdout stays empty.
    fn print_run_help() -> ExitCode {
        let mut command = crate::commands::RuntimeCli::command();
        command.build();
        let run = command.find_subcommand("run").expect("this is `run`");
        let _ = write!(io::stderr(), "{}", run.clone().render_help());
        ExitCode::Failure
    }
}

// ============================================================================
// Sources
// ============================================================================

pub(crate) const FORMAT_HINT: &str = "code is unformatted; run `baml fmt`";

pub(crate) fn source_needs_format_hint(source: &str) -> bool {
    let options = baml_fmt::FormatOptions::default();
    match baml_fmt::format(source, &options) {
        Ok(formatted) => formatted != source,
        Err(_) => false,
    }
}

/// Whether `baml fmt` would change any file of `package`.
pub(crate) fn needs_format_hint(db: &ProjectDatabase, package: SourceRoot) -> bool {
    use rayon::prelude::*;
    let sources: Vec<&str> = package
        .files(db)
        .iter()
        .map(|file| file.text(db).as_ref())
        .collect();
    sources.into_par_iter().any(source_needs_format_hint)
}

/// Heuristic: does the positional `<TARGET>` look like a filesystem
/// path rather than a function name? See pack_command's twin helper —
/// kept duplicated rather than hoisted so each command owns its own
/// "redirect to --file" hint message.
fn looks_like_path(target: &str) -> bool {
    target.contains('/') || target.contains('\\') || target.ends_with(".baml")
}

/// Load one standalone source into a fresh workspace database.
pub(crate) fn load_standalone_source(file_path: &Path) -> Result<(ProjectDatabase, SourceRoot)> {
    let canonical = resolve_standalone_file(file_path)?;
    let content = std::fs::read_to_string(&canonical)
        .with_context(|| format!("failed to read {}", canonical.display()))?;
    // Project root is the file's parent so relative imports resolve.
    let parent = canonical.parent().unwrap_or_else(|| Path::new("."));
    let (mut db, package) = workspace_db(parent);
    db.add_or_update_file_in(package, &canonical, &content)?;
    crate::macros::expand(&mut db);
    Ok((db, package))
}

/// The database a `-e` expression compiles in: that of `file`, or of the project
/// around it, where names mean what they do in the project's own code. An
/// expression that doesn't compile there may still do with only the standard
/// library, so a broken project doesn't get in the way of one that doesn't need
/// it. If it compiles nowhere, the project's errors are for the caller to report.
///
/// One that can't name anything of the project means the same without it, which
/// is tried first because it is faster.
pub(crate) fn expression_db(
    file: Option<&Path>,
    project_dir: Option<&Path>,
    name: Option<&str>,
    expression: &str,
) -> Result<(ProjectDatabase, SourceRoot)> {
    let compiles = |(db, package): &(ProjectDatabase, SourceRoot)| {
        CheckedWorld::check(&ProjectDiagnostics::collect(db), *package).is_ok()
    };
    let add_to = |(mut db, package): (ProjectDatabase, SourceRoot)| {
        add_expression(&mut db, package, expression)?;
        Ok((db, package))
    };
    if let Some(file) = file {
        return add_to(load_standalone_source(file)?);
    }
    let mut project = match ProjectSession::read_lenient(project_dir, name, "baml run") {
        Ok(None) if name.is_some() => return Err(not_in_a_project(project_dir)?),
        Err(error) if name.is_some() => return Err(error),
        read => read.transpose(),
    };
    let (folder, alone_first) = match &project {
        Some(Ok(project)) => (
            project.package.root.clone(),
            !may_refer_to(expression, project),
        ),
        _ => {
            let folder = std::env::temp_dir().join("baml_expr");
            std::fs::create_dir_all(&folder).ok();
            (folder, true)
        }
    };
    let mut refused = None;
    for alone in [alone_first, !alone_first] {
        let loaded = if alone {
            add_to(workspace_db(&folder))
        } else if let Some(project) = project.take() {
            project
                .and_then(ProjectSession::from_resolved)
                .and_then(|session| add_to((session.db, session.package)))
        } else {
            continue;
        };
        if loaded.as_ref().is_ok_and(compiles) {
            return loaded;
        }
        if !alone || refused.is_none() {
            refused = Some(loaded);
        }
    }
    refused.expect("it is always tried alone")
}

/// Whether `expression` may use something that `project` or a dependency defines,
/// or ask about the program it is in. Without any of their words it can't: a
/// package can only extend the types of another with names of its own. What macros
/// make can have any name.
fn may_refer_to(expression: &str, project: &ResolvedProject) -> bool {
    fn words(text: &str) -> impl Iterator<Item = &str> {
        text.split(|char: char| !char.is_alphanumeric() && char != '_')
            .filter(|word| !word.is_empty())
    }
    let tokens = baml_syntax::lexer::lex(expression);
    let used: std::collections::HashSet<&str> = tokens
        .iter()
        .filter(|&token| !tokens.kind(token).is_trivia() && !tokens.kind(token).is_keyword())
        .flat_map(|token| words(tokens.text(expression, token)))
        .filter(|word| !word.starts_with(|char: char| char.is_ascii_digit()))
        .collect();
    if used.is_empty() {
        return false;
    }
    let mut packages = project.dependencies.iter().chain([&project.package]);
    used.contains("reflect")
        || used.contains("testing")
        || packages.any(|package| {
            let mut aliases = package.dep_edges.iter();
            aliases.any(|(alias, _)| used.contains(alias.as_str()))
                || package.files.iter().any(|(_, source)| {
                    source.contains("#[") || words(source).any(|word| used.contains(word))
                })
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

/// The function a `-e` expression is compiled into.
const EXPRESSION_ENTRY: &str = "baml_run_expr_main__";

/// Adds the synthetic source for a `-e` expression to `package`. The expression's
/// text keeps its own lines in either form, so its positions are the same.
///
/// The text is the body of [`EXPRESSION_ENTRY`], declared `-> unknown` so
/// that any value is let through, one typed by a `let type T = …` of the body
/// included. That holds when the body ends in a final expression. One that
/// ends in a statement (`log.info(1);`, `return 5;`, nothing at all) has no
/// value for that return type to take, so it runs as a lambda instead: a
/// lambda's return type is what its `return`s make it, and `null` when it
/// has none.
fn add_expression(db: &mut ProjectDatabase, package: SourceRoot, expr_body: &str) -> Result<()> {
    use baml_db::baml_compiler2_hir::{
        body::function_body,
        item_data::{file_functions, function_data},
    };

    let path = synthetic_expression_path(db, package);
    let as_body = format!("function {EXPRESSION_ENTRY}() -> unknown {{\n{expr_body}\n}}");
    let file = db.add_or_update_file_in(package, &path, &as_body)?;
    let entry = file_functions(db, file)
        .iter()
        .copied()
        .find(|&function| function_data(db, function).name.as_str() == EXPRESSION_ENTRY);
    // Text that leaves no such function did not parse as a body; its
    // diagnostics read best against the plain form.
    if entry.is_none_or(|entry| function_body(db, entry).has_final_expr()) {
        return Ok(());
    }
    let as_lambda = format!(
        "function {EXPRESSION_ENTRY}() -> unknown {{ let baml_run_expr_body__ = () -> {{\n{expr_body}\n}}\n; baml_run_expr_body__() }}"
    );
    db.add_or_update_file_in(package, &path, &as_lambda)?;
    Ok(())
}

/// A path in `package` that none of its files has.
fn synthetic_expression_path(db: &ProjectDatabase, package: SourceRoot) -> PathBuf {
    let root = db.root_directory(package);
    let files = package.files(db);
    let mut suffix = 0;
    loop {
        let filename = match suffix {
            0 => "__expr__.baml".to_string(),
            1 => "__baml_run_expr__.baml".to_string(),
            suffix => format!("__baml_run_expr_{suffix}.baml"),
        };
        let candidate = root.join(filename);
        if !files
            .iter()
            .any(|file| db.file_location(*file) == candidate)
        {
            return candidate;
        }
        suffix += 1;
    }
}

// ============================================================================
// --list
// ============================================================================

#[derive(Serialize)]
struct ListedScript {
    name: String,
}

/// A namespace with a `main`, which `baml run <namespace>` runs.
#[derive(Serialize)]
struct ListedNamespace {
    name: String,
}

#[derive(Serialize)]
struct ListedFunction {
    name: String,
    qualified_name: String,
    generic_params: Vec<String>,
    params: Vec<ListedParam>,
    return_type: String,
}

#[derive(Serialize)]
struct ListedParam {
    name: String,
    #[serde(rename = "type")]
    ty: String,
    #[serde(skip)]
    is_optional: bool,
}

/// `baml run --list`: what there is to run, each kind sorted by name. A program
/// with nothing to run still has all three lists.
#[derive(Serialize)]
struct TargetList {
    scripts: Vec<ListedScript>,
    namespaces: Vec<ListedNamespace>,
    functions: Vec<ListedFunction>,
    /// How many functions the compiler made (such as `to_json`) are left out.
    #[serde(skip)]
    hidden: usize,
}

impl TargetList {
    fn new(
        linked: &LinkedMirProgram,
        scripts: BTreeMap<String, Vec<String>>,
        include_generated: bool,
    ) -> Self {
        let mut functions = collect_functions(linked);
        let total = functions.len();
        functions.retain(|function| {
            let origin = linked.func(function.func_id).1.body.origin;
            include_generated || matches!(origin, FunctionOrigin::UserDefined)
        });
        functions.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        Self {
            hidden: total - functions.len(),
            scripts: scripts
                .into_keys()
                .map(|name| ListedScript { name })
                .collect(),
            namespaces: functions
                .iter()
                .filter_map(|function| function.display_name.strip_suffix(".main"))
                .map(|name| ListedNamespace {
                    name: name.to_owned(),
                })
                .collect(),
            functions: functions
                .into_iter()
                .map(|function| ListedFunction::new(linked, function))
                .collect(),
        }
    }
}

impl ListedFunction {
    fn new(linked: &LinkedMirProgram, function: ResolvedNativeTarget) -> Self {
        let signature = linked.func(function.func_id).1.body.signature.as_ref();
        let params = signature.map_or_else(Vec::new, |signature| {
            let names = signature.param_names.iter();
            names
                .zip(&signature.display_param_types)
                .enumerate()
                .map(|(index, (name, ty))| ListedParam {
                    name: name.clone(),
                    ty: ty.clone(),
                    is_optional: signature.param_has_default.get(index) == Some(&true),
                })
                .collect()
        });
        Self {
            name: function.display_name,
            qualified_name: function.qualified_name,
            generic_params: signature
                .map(|signature| signature.display_type_params.clone())
                .unwrap_or_default(),
            params,
            return_type: signature.map_or_else(
                || "void".to_owned(),
                |signature| signature.display_return_type.clone(),
            ),
        }
    }
}

impl Report for TargetList {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        if self.functions.is_empty() && self.scripts.is_empty() && self.hidden == 0 {
            return writeln!(out, "no runnable targets found");
        }
        let mut section = |title: &str, lines: Vec<String>| {
            if lines.is_empty() {
                return Ok(());
            }
            writeln!(out, "{}", style.accent(title))?;
            for line in lines {
                writeln!(out, "  {line}")?;
            }
            writeln!(out)
        };
        let names = self.scripts.iter().map(|script| script.name.clone());
        section("Scripts", names.collect())?;
        let names = self
            .namespaces
            .iter()
            .map(|namespace| namespace.name.clone());
        section("Namespaces", names.collect())?;
        section(
            "Functions",
            self.functions.iter().map(ToString::to_string).collect(),
        )?;
        if self.functions.is_empty() && self.hidden > 0 {
            let hidden = format!(
                "(hiding {} compiler-synthesized function(s); pass --include-generated to show them)",
                self.hidden
            );
            writeln!(out, "{}", style.dim(hidden))?;
        }
        Ok(())
    }
}

impl std::fmt::Display for ListedFunction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)?;
        if !self.generic_params.is_empty() {
            write!(f, "<{}>", self.generic_params.join(", "))?;
        }
        let params: Vec<String> = self
            .params
            .iter()
            .map(
                |ListedParam {
                     name,
                     ty,
                     is_optional,
                 }| {
                    let suffix = if *is_optional { " [optional]" } else { "" };
                    format!("{name}: {ty}{suffix}")
                },
            )
            .collect();
        write!(f, "({}) -> {}", params.join(", "), self.return_type)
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
    program: &Program<'_>,
    child_args: &[String],
    keep_parameterless_args: bool,
) -> Result<(Option<OutputFormat>, Vec<String>)> {
    let (target_func, sub_prefix, target_args) = match &program.entry {
        None => (None, None, child_args),
        Some(PackMode::Single { func, .. }) => (Some(*func), None, child_args),
        Some(PackMode::Subcommands(targets)) => {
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
        let (_, lf) = program.linked.func(fid);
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
        let value = serde_json::to_value(TargetList {
            scripts: Vec::new(),
            namespaces: Vec::new(),
            functions: Vec::new(),
            hidden: 0,
        })
        .unwrap();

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
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("main.baml");
        std::fs::write(
            &file,
            "function made() -> int { 1 }\nfunction main() -> string { \"\" }\n",
        )
        .unwrap();
        let (_db, _, mut linked) = load_linked_mir(&Source::File(file), "cannot list").unwrap();
        // Nothing in the language makes such a function at the moment.
        for (_, function) in &mut linked.funcs {
            if matches!(&function.key, baml_bcu::FuncKey::Free(key) if key.name() == "made") {
                function.body.origin = FunctionOrigin::AutoDerive;
            }
        }
        let names = |include_generated| {
            let targets = TargetList::new(&linked, BTreeMap::new(), include_generated);
            let names = targets.functions.into_iter().map(|function| function.name);
            (names.collect::<Vec<_>>(), targets.hidden)
        };

        let (filtered, hidden) = names(false);
        assert_eq!(filtered, ["main"]);
        assert_eq!(hidden, 1);
        assert_eq!(names(true), (vec!["made".to_owned(), "main".to_owned()], 0));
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

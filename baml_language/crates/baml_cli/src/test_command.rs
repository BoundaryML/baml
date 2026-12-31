#![allow(clippy::print_stderr)]

use std::{
    ffi::OsString,
    io::{self, BufRead, Write},
    path::PathBuf,
    process::Stdio,
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::mir::OptLevel;
use baml_db::{
    CheckedWorld, Dependency, Name, ProjectDatabase, ProjectDiagnostics, SourceRoot,
    SourceRootKind, SourceRootSpec,
    baml_compiler_diagnostics::{Diagnostic, DiagnosticId},
};
use clap::{Args, FromArgMatches};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    ExitCode,
    check_command::render_project_diagnostics,
    commands::{Commands, RuntimeCli},
    launch::Launched,
    native_build::Program,
    output::{Command, CommandContext, Outcome, Report, Style},
    pack_command::{collect_native_callables, resolve_one_native},
    project_load::{
        Loading, PackagesArgs, ResolvedProject, Scope, SourceCache, build_db_from_packages,
        resolve_package,
    },
    recipe::Recipe,
    reporter::Reporter,
    run_command::{LOG_ENV, LogFilter},
};

/// Run BAML tests.
///
/// With no filters, runs every test selected by the active profile, or every
/// test when no profile is configured. In a workspace, runs the tests of the
/// package you are in, or of every package from anywhere else. Use `--list` to
/// discover the canonical IDs accepted by `--include` and `--exclude`.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = r#"SELECTORS:
  Test IDs are case-sensitive and canonical: `root[.namespace]::testset::test`.
  Plain selectors match anywhere in the full ID. A selector containing `*` is
  an anchored full-ID glob, and `*` also matches `::`. Repeated includes are OR.
  Excludes always win. With no includes, every non-excluded test is selected.

PROFILES:
  Profile names are case-sensitive. A profile is preset `baml test` argv, parsed
  without shell expansion:

    [test]
    default = "regular"

    [test.profiles.regular]
    args = ["-x", "::integration::", "--color", "never"]

  Profile includes establish the initial candidates; direct CLI includes narrow
  them. Excludes accumulate and always win. Direct scalar options override
  profile scalar options. Profile args cannot contain --profile, --no-profile,
  --project-dir, --package, --workspace, --output-format, or --help.
  With no default profile, all tests are selected.

WORKSPACES:
  Each result starts with its package. Selectors match in every package that is
  selected; `-p` picks the packages. A package that doesn't define the profile
  `--profile` names uses its own default.

Examples:
  List available tests:
    baml test --list

  Run the tests of one package of a workspace:
    baml test -p auth

  Run tests in the payments namespace:
    baml test -i "root.payments::*"

  Run integration tests except slow tests:
    baml test -i "*::integration::*" -x "slow""#)]
pub struct TestArgs {
    #[command(flatten)]
    packages: PackagesArgs,

    /// Apply a named test profile from `baml.toml`.
    ///
    /// Profile arguments establish the initial test set; command-line filters
    /// further narrow it.
    #[arg(
        long,
        value_name = "NAME",
        conflicts_with = "no_profile",
        help_heading = "Profile options"
    )]
    profile: Option<String>,

    /// Do not apply the default profile configured in `baml.toml`.
    #[arg(
        long,
        default_value_t = false,
        conflicts_with = "profile",
        help_heading = "Profile options"
    )]
    no_profile: bool,

    /// List selected test IDs instead of running them.
    ///
    /// Each canonical ID is valid as an `--include` or `--exclude` selector.
    #[arg(long, default_value_t = false, help_heading = "Selection options")]
    list: bool,

    #[arg(long, short = 'i', help_heading = "Selection options")]
    /// Include tests matching a canonical-ID selector. Repeatable.
    pub include: Vec<String>,

    #[arg(long, short = 'x', help_heading = "Selection options")]
    /// Exclude tests matching a selector. Exclusions take precedence.
    pub exclude: Vec<String>,

    /// The options of the command line, for a profile to be put before them.
    #[arg(skip)]
    pub(crate) given: Vec<OsString>,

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
        help_heading = "Test output options"
    )]
    pub log: LogFilter,

    /// Fail any single test that runs longer than this.
    ///
    /// Accepts durations such as `500ms`, `30s` or `15m`; `none` disables the
    /// per-test deadline.
    #[arg(
        long = "test-timeout",
        value_name = "DURATION",
        default_value = "5m",
        help_heading = "Execution options"
    )]
    test_timeout: crate::optional_duration::OptionalDuration,

    /// Run at most this many test bodies at once.
    ///
    /// Defaults to twice the available CPU parallelism.
    #[arg(
        long = "max-concurrency",
        value_name = "N",
        value_parser = clap::value_parser!(u32).range(1..),
        help_heading = "Execution options"
    )]
    max_concurrency: Option<u32>,

    /// Stop starting tests after a failure; tests already running finish.
    ///
    /// `immediate` starts nothing new after the first failure. `off` runs every
    /// test. A failure inside a testset with a runner (such as `PassRate`)
    /// counts only once that testset's own verdict fails.
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "immediate",
        help_heading = "Execution options"
    )]
    fail_fast: Option<FailFast>,

    /// Optimization level for MIR and native codegen (`0`, `1`, or `2`).
    ///
    /// Defaults to `0` (fastest compile/test loop).
    #[arg(long, value_enum, value_name = "LEVEL", help_heading = "Build options")]
    opt: Option<TestOptLevel>,

    /// Compile and run tests inside a named recipe environment (e.g. Node.js Wasm or Cloudflare Workers).
    #[arg(
        long,
        value_enum,
        value_name = "RECIPE",
        hide_possible_values = true,
        help = "Compile and run tests inside a recipe environment [possible values: cloudflare-workers, node-wasm]",
        help_heading = "Build options"
    )]
    recipe: Option<crate::recipe::Recipe>,

    #[command(flatten)]
    native_flags: crate::pack_command::NativeBuildFlags,
}

/// When `--fail-fast` stops starting tests.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum FailFast {
    // Start nothing new after the first failure.
    Immediate,
    // Run every test.
    Off,
}

impl FailFast {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Immediate => "immediate",
        }
    }
}

/// Optimization level accepted by `baml test --opt`.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum TestOptLevel {
    #[value(name = "0")]
    O0,
    #[value(name = "1")]
    O1,
    #[value(name = "2")]
    O2,
}

impl TestOptLevel {
    fn to_mir_opt_level(self) -> baml_bcu::mir::OptLevel {
        match self {
            Self::O0 => baml_bcu::mir::OptLevel::Zero,
            Self::O1 => baml_bcu::mir::OptLevel::One,
            Self::O2 => baml_bcu::mir::OptLevel::Two,
        }
    }
}

/// How to run the tests of one package.
#[derive(Clone, Debug)]
struct TestInvocation {
    /// The package the tests are in, to name it in messages; `None` outside a
    /// workspace.
    package: Option<String>,
    /// The options of its profile and of the command line together.
    args: TestArgs,
    output: crate::output::OutputArgs,
    is_quiet: bool,
    profile_include: Vec<String>,
    profile_exclude: Vec<String>,
}

fn validate_selectors<'a>(selectors: impl Iterator<Item = &'a String>) -> Result<()> {
    for selector in selectors {
        let is_canonical_root =
            selector == "root" || selector.starts_with("root.") || selector.starts_with("root::");
        // Canonical ids may contain a literal `/` inside a user-provided test
        // name. Only diagnose the recognizable legacy shape: an unrooted
        // two-column selector whose test tail used `/` for further nesting.
        if selector.contains('/')
            && selector.contains("::")
            && !selector.contains('*')
            && !is_canonical_root
        {
            anyhow::bail!(
                "test selector `{selector}` uses the old `/` hierarchy separator; use `::` instead (for example `{}`)",
                selector.replace('/', "::")
            );
        }
    }
    Ok(())
}

/// The selected tests and, unless `--list`, how they went.
#[derive(Debug, Default, Serialize)]
pub(crate) struct TestReport {
    pub tests: Vec<TestResult>,
    /// Absent for `--list`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<TestSummary>,
}

#[derive(Debug, Serialize)]
pub(crate) struct TestResult {
    /// The package the test is in; absent outside a workspace.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// The canonical ID, valid as an `--include` or `--exclude` selector.
    pub id: String,
    /// Absent for `--list`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<TestStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TestStatus {
    Pass,
    /// Failed, but its testset runner still passed the suite.
    Tolerated,
    Fail,
    /// Never started: `--fail-fast` stopped the run, or a `FailFast` runner
    /// abandoned its testset.
    Skipped,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct TestSummary {
    /// The aggregate verdict of the testset runners.
    pub outcome: String,
    pub passed: usize,
    pub failed: usize,
    pub tolerated: usize,
    /// Selected tests that never started; not counted in `total`.
    pub skipped: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skipped_unknown: bool,
    pub total: usize,
    pub messages: Vec<String>,
    /// Whether the run counts as failed, also when no test did.
    #[serde(skip)]
    command_failed: bool,
}

impl TestSummary {
    /// For a package whose tests could not be started.
    fn could_not_run(package: &str) -> Self {
        Self {
            outcome: "fail".to_owned(),
            messages: vec![format!("the tests of `{package}` could not be run")],
            command_failed: true,
            ..Self::default()
        }
    }

    fn nothing_selected(&self) -> bool {
        self.total == 0 && self.skipped == 0 && !self.skipped_unknown
    }

    /// Count `other`, the summary of another package, in this one.
    fn merge(&mut self, other: Self) {
        self.passed += other.passed;
        self.failed += other.failed;
        self.tolerated += other.tolerated;
        self.skipped += other.skipped;
        self.skipped_unknown |= other.skipped_unknown;
        self.total += other.total;
        self.messages.extend(other.messages);
        self.command_failed |= other.command_failed;
        if self.outcome == "pass" || self.outcome.is_empty() {
            self.outcome = other.outcome;
        }
    }
}

impl TestReport {
    /// Add the results of another package.
    fn merge(&mut self, other: Self) {
        self.tests.extend(other.tests);
        match (&mut self.summary, other.summary) {
            (Some(summary), Some(other)) => summary.merge(other),
            (summary @ None, other) => *summary = other,
            (Some(_), None) => {}
        }
    }
}

impl Report for TestReport {
    const JSONL: bool = true;

    fn text(&self, out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        for test in &self.tests {
            let ms = test
                .duration_ms
                .map(|ms| format!(" ({ms}ms)"))
                .unwrap_or_default();
            let id = match &test.package {
                Some(package) => format!("{package} {}", test.id),
                None => test.id.clone(),
            };
            match test.status {
                None => writeln!(out, "  {id}  (<testset>)")?,
                Some(TestStatus::Pass) => writeln!(out, "PASS {id}{ms}")?,
                Some(TestStatus::Tolerated) => writeln!(out, "TOLERATED {id}{ms}")?,
                Some(TestStatus::Fail) => writeln!(out, "FAIL {id}{ms}")?,
                Some(TestStatus::Skipped) => writeln!(out, "SKIP {id}")?,
            }
        }
        let Some(summary) = &self.summary else {
            return Ok(());
        };
        if summary.total == 0 {
            return Ok(());
        }
        if summary.outcome != "pass" {
            writeln!(out, "AGGREGATE FAIL [outcome={}]", summary.outcome)?;
        } else if summary.tolerated > 0 {
            writeln!(
                out,
                "AGGREGATE PASS [outcome=pass; {} tolerated {}]",
                summary.tolerated,
                pluralize(summary.tolerated, "failure", "failures")
            )?;
        }
        Ok(())
    }

    /// One object per test, then a terminal `{"summary": ...}` frame.
    fn jsonl(&self) -> Vec<serde_json::Value> {
        let mut lines: Vec<serde_json::Value> = self
            .tests
            .iter()
            .map(|test| serde_json::to_value(test).expect("a test result serializes"))
            .collect();
        if let Some(summary) = &self.summary {
            lines.push(serde_json::json!({ "summary": summary }));
        }
        lines
    }
}

impl Command for TestArgs {
    type Output = TestReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<TestReport>> {
        let mut report = TestReport::default();
        let status = self.execute(cx, &mut report)?;
        Ok(Outcome::new(report, status))
    }
}

/// The tests of one package, and what is known about them before they run.
struct Tests {
    name: String,
    invocation: TestInvocation,
    state: State,
}

enum State {
    /// It can't be loaded, which has been reported.
    Unloadable,
    /// It has no code, and nor does anything it uses. This is its folder.
    Empty(String),
    /// It doesn't compile.
    Refused(Vec<Diagnostic>),
    Ready {
        root: SourceRoot,
        /// Whether it only works as the root of a program of its own.
        is_alone: bool,
    },
}

impl Tests {
    fn is_immediate(&self) -> bool {
        self.invocation.args.fail_fast == Some(FailFast::Immediate)
    }

    /// Whether one program can run the tests of both packages.
    fn can_join(&self, other: &Self) -> bool {
        let joins = |tests: &Self| {
            matches!(
                tests.state,
                State::Ready {
                    is_alone: false,
                    ..
                }
            ) && tests.invocation.args.recipe.is_none()
        };
        let (this, that) = (&self.invocation.args, &other.invocation.args);
        joins(self)
            && joins(other)
            && this.opt == that.opt
            && this.log == that.log
            && this.native_flags == that.native_flags
    }
}

/// How the tests of one package went. A report without a summary is of tests that
/// could not be started, or were only listed.
type Results = (ExitCode, TestReport);

enum Ran {
    /// The results of the first packages, at least one. The tests of the others
    /// have not been started.
    Until(Vec<Results>),
    /// A signal stopped it.
    Interrupted(i32),
}

impl TestArgs {
    fn execute(&self, cx: &CommandContext, report: &mut TestReport) -> Result<ExitCode> {
        let reporter = Reporter::new();
        let scope = Scope::open(cx.project_dir.as_deref(), Loading::Strict)?;
        let in_workspace = scope.workspace.is_some();
        let packages = scope.many(&self.packages)?;
        let several = packages.len() > 1;

        // 1. Every package's profile is read before any test runs.
        let profile_exists = self.profile.as_ref().is_none_or(|name| {
            packages
                .iter()
                .any(|package| package.manifest.test.profiles.contains_key(name))
        });
        if several && !profile_exists {
            anyhow::bail!(
                "none of the selected packages defines the test profile `{}`. Add \
                 `[test.profiles.{0}]` to the `baml.toml` of the packages it is for.",
                self.profile.as_deref().unwrap_or_default()
            );
        }
        let mut invocations = Vec::new();
        for package in &packages {
            let mut args = self.clone();
            // A package without the profile uses its own default.
            if several
                && let Some(name) = &args.profile
                && !package.manifest.test.profiles.contains_key(name)
            {
                args.profile = None;
            }
            let mut invocation = args.resolve_invocation(package.text.as_deref(), &package.root)?;
            invocation.package = in_workspace.then(|| package.name.clone());
            invocations.push(invocation);
        }
        if let Some(invocation) = invocations.first() {
            crate::output::init(invocation.output)?;
            crate::reporter::init(invocation.is_quiet);
        }

        // 2. All packages share one database, and are checked once.
        let mut sources = SourceCache::new();
        let mut loaded = Vec::new();
        for package in &packages {
            match resolve_package(package, Loading::Strict, &mut sources) {
                Ok(resolved) => loaded.push(Some(resolved)),
                // The other packages still have results to give.
                Err(error) if several => {
                    crate::reporter::print_anyhow_error(&error);
                    loaded.push(None);
                }
                Err(error) => return Err(error),
            }
        }
        let with_code: Vec<ResolvedProject> = loaded
            .iter()
            .flatten()
            .filter(|resolved| !resolved.is_empty())
            .cloned()
            .collect();
        let (mut db, roots) = build_db_from_packages(&with_code)?;
        let mut tests = Vec::new();
        {
            let diagnostics = ProjectDiagnostics::collect(&db);
            let mut ready = with_code.iter().zip(roots);
            for ((package, invocation), resolved) in packages.iter().zip(invocations).zip(&loaded) {
                let state = match resolved {
                    None => State::Unloadable,
                    Some(resolved) if resolved.is_empty() => {
                        State::Empty(resolved.package.root.display().to_string())
                    }
                    Some(_) => {
                        let (resolved, root) = ready.next().expect("one for each with code");
                        match CheckedWorld::check(&diagnostics, root) {
                            Err(refused) => State::Refused(refused.errors().to_vec()),
                            Ok(_) => State::Ready {
                                root,
                                is_alone: needs_own_program(resolved)
                                    || init_can_throw(&diagnostics, root),
                            },
                        }
                    }
                };
                tests.push(Tests {
                    name: package.name.clone(),
                    invocation,
                    state,
                });
            }
        }

        // 3. Neighbours that can share a program do. The rest have one each.
        let mut status = ExitCode::Success;
        let mut unfinished = Vec::new();
        let mut refused: Vec<Diagnostic> = Vec::new();
        let mut next = 0;
        // Up to here, packages don't share: their common program can't be built.
        let mut separate_until = 0;
        while let Some(first) = tests.get(next) {
            let mut end = next + 1;
            while next >= separate_until
                && tests.get(end).is_some_and(|other| first.can_join(other))
            {
                end += 1;
            }
            let ran = match &first.state {
                State::Empty(_) => {
                    next = end;
                    continue;
                }
                State::Unloadable => Vec::new(),
                State::Refused(errors) => {
                    for error in errors {
                        if !refused.contains(error) {
                            refused.push(error.clone());
                        }
                    }
                    Vec::new()
                }
                State::Ready { .. } => match run_together(&mut db, &tests[next..end], &reporter) {
                    Ok(Ran::Until(results)) => results,
                    Ok(Ran::Interrupted(signal)) => return Ok(ExitCode::Signal(signal)),
                    // One of them may be to blame, and the others do without it.
                    Err(_) if end - next > 1 => {
                        separate_until = end;
                        continue;
                    }
                    Err(error) if several => {
                        crate::reporter::print_anyhow_error(&error);
                        Vec::new()
                    }
                    Err(error) => return Err(error),
                },
            };
            let ran = match ran.is_empty() {
                true => vec![(ExitCode::Failure, TestReport::default())],
                false => ran,
            };
            for (exit, mut part) in ran {
                let tests_of = &tests[next];
                next += 1;
                let failed = exit != ExitCode::Success;
                if failed && part.summary.is_none() {
                    unfinished.push(format!("`{}`", tests_of.name));
                    if several && !tests_of.invocation.args.list {
                        part.summary = Some(TestSummary::could_not_run(&tests_of.name));
                    }
                }
                if status == ExitCode::Success {
                    status = exit;
                }
                for test in &mut part.tests {
                    test.package.clone_from(&tests_of.invocation.package);
                }
                report.merge(part);
                if failed && tests_of.is_immediate() {
                    // How many tests the packages after this one have is unknown.
                    if let Some(summary) = &mut report.summary
                        && next < tests.len()
                    {
                        summary.skipped_unknown = true;
                    }
                    next = tests.len();
                }
            }
        }

        // 4. The compile errors, each once however many packages have it, and one
        // closing line.
        let empty: Vec<&str> = tests
            .iter()
            .filter_map(|tests| match &tests.state {
                State::Empty(folder) => Some(folder.as_str()),
                _ => None,
            })
            .collect();
        if report.tests.is_empty()
            && report.summary.is_none()
            && unfinished.is_empty()
            && !empty.is_empty()
        {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                empty.join(", ")
            ));
            return Ok(ExitCode::Failure);
        }
        if !refused.is_empty() {
            eprintln!("{}", render_project_diagnostics(&db, &refused));
        }
        if let Some(summary) = &report.summary {
            if unfinished.is_empty() || !summary.nothing_selected() {
                print_summary(summary, &reporter);
            }
        } else if status == ExitCode::Success
            && tests.iter().any(|tests| tests.invocation.args.list)
        {
            match report.tests.len() {
                0 => reporter.finish("Finished", "no tests selected"),
                count => reporter.status("Selected", format!("{count} test(s)")),
            }
        }
        if several && !unfinished.is_empty() {
            crate::reporter::print_error(format_args!(
                "could not run the tests of {}; see the errors above",
                unfinished.join(", ")
            ));
        }
        Ok(status)
    }

    fn resolve_invocation(
        &self,
        manifest_text: Option<&str>,
        project_root: &std::path::Path,
    ) -> Result<TestInvocation> {
        let manifest = manifest_text
            .map(baml_db::manifest::parse)
            .transpose()
            .with_context(|| {
                format!(
                    "failed to read test profiles from {}",
                    project_root.join("baml.toml").display()
                )
            })?;

        let selected_name = if self.no_profile {
            None
        } else if let Some(name) = &self.profile {
            Some(name.as_str())
        } else {
            manifest.as_ref().and_then(|m| m.test.default.as_deref())
        };

        let profile_args: &[String] = if let Some(name) = selected_name {
            let manifest = manifest.as_ref().ok_or_else(|| {
                anyhow!(
                    "test profile `{name}` was requested, but {} does not exist",
                    project_root.join("baml.toml").display()
                )
            })?;
            let profile = manifest.test.profiles.get(name).ok_or_else(|| {
                let available = if manifest.test.profiles.is_empty() {
                    "none configured".to_string()
                } else {
                    manifest
                        .test
                        .profiles
                        .keys()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                anyhow!(
                    "test profile `{name}` is not defined in {} (available: {available})",
                    project_root.join("baml.toml").display()
                )
            })?;
            Self::parse_profile_args(name, &profile.args).with_context(|| {
                format!(
                    "{}: invalid [test.profiles.{name}].args",
                    project_root.join("baml.toml").display()
                )
            })?;
            profile.args.as_slice()
        } else {
            &[]
        };

        // Of an option given twice, the later one counts.
        let given = profile_args.iter().map(OsString::from);
        let all = Self::parse(given.chain(self.given.iter().cloned()))?;
        let Commands::Test(args) = all.command else {
            unreachable!("only the options of `test` were parsed")
        };
        validate_selectors(args.include.iter().chain(&args.exclude))?;
        args.native_flags.validate(true)?;
        crate::macros::configure(args.native_flags.rust, false);
        // The selectors of the profile come first.
        let of_profile = |all: &[String], given: &[String]| all[..all.len() - given.len()].to_vec();
        Ok(TestInvocation {
            package: None,
            profile_include: of_profile(&args.include, &self.include),
            profile_exclude: of_profile(&args.exclude, &self.exclude),
            args,
            output: all.output,
            is_quiet: all.global.quiet,
        })
    }

    fn parse(options: impl IntoIterator<Item = OsString>) -> Result<RuntimeCli, clap::Error> {
        let arguments = ["baml", "test"].into_iter().map(OsString::from);
        let matches = RuntimeCli::command()
            .mut_subcommand("test", |test| test.args_override_self(true))
            .try_get_matches_from(arguments.chain(options))?;
        RuntimeCli::from_arg_matches(&matches)
    }

    /// Checks the arguments of a profile with the grammar of `baml test` itself.
    fn parse_profile_args(name: &str, tokens: &[String]) -> Result<RuntimeCli> {
        let refuse = |argument: &str| {
            anyhow!(
                "invalid argument `{argument}` in test profile `{name}`: profile args cannot contain --profile, --no-profile, --project-dir, --package, --workspace, --output-format, or --help"
            )
        };
        let parsed =
            Self::parse(tokens.iter().map(OsString::from)).map_err(|error| match error.kind() {
                clap::error::ErrorKind::DisplayHelp => refuse("--help"),
                _ => anyhow!("invalid args in test profile `{name}`: {error}"),
            })?;
        let Commands::Test(test) = &parsed.command else {
            unreachable!("only the options of `test` were parsed")
        };
        let refused = [
            ("--profile", test.profile.is_some()),
            ("--no-profile", test.no_profile),
            ("--project-dir", parsed.global.project_dir.is_some()),
            ("--package", !test.packages.packages.is_empty()),
            ("--workspace", test.packages.workspace),
            (
                "--output-format",
                parsed.output.format != crate::output::OutputFormat::default()
                    || tokens
                        .iter()
                        .any(|token| token.starts_with("--output-format")),
            ),
        ];
        match refused.iter().find(|(_, is_given)| *is_given) {
            Some((argument, _)) => Err(refuse(argument)),
            None => Ok(parsed),
        }
    }
}

/// Whether code of the package, or of what it uses, asks which package is the
/// root of the program (`Package.root`, `Package.current`), or which tests the
/// program has (`testing.registry`). The answers are only right in a program of
/// its own.
fn needs_own_program(resolved: &ResolvedProject) -> bool {
    let packages = resolved.dependencies.iter().chain([&resolved.package]);
    packages
        .flat_map(|package| package.files.iter())
        .any(|(_, source)| source_mentions_reflection_api(source))
}

fn source_mentions_reflection_api(source: &str) -> bool {
    // Few sources do, and most don't have to be lexed to see it.
    if !source.contains("Package") && !source.contains("testing") {
        return false;
    }
    let tokens = baml_syntax::lexer::lex(source);
    let words: Vec<&str> = tokens
        .iter()
        .filter(|&token| !tokens.kind(token).is_trivia())
        .map(|token| tokens.text(source, token))
        .collect();
    words.windows(3).any(|words| {
        matches!(
            words,
            ["Package", ".", "root" | "current"] | ["testing", ".", "registry"]
        )
    })
}

/// Whether starting the program can fail in the code of `root` or of what it uses,
/// which would take the tests of other packages with it.
fn init_can_throw(diagnostics: &ProjectDiagnostics<'_>, root: SourceRoot) -> bool {
    let db = diagnostics.db();
    let mut throwing = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.id == DiagnosticId::InitThrowNotHandled)
        .peekable();
    if throwing.peek().is_none() {
        return false;
    }
    let files: std::collections::HashSet<_> =
        baml_db::baml_compiler2_hir::package::world_files(db, root)
            .iter()
            .map(|file| file.file_id(db))
            .collect();
    throwing.any(|diagnostic| {
        diagnostic
            .primary_span()
            .is_none_or(|span| files.contains(&span.file_id))
    })
}

const NATIVE_TEST_DRIVER_FN: &str = "__baml_native_test_driver__";
const WORKSPACE_NATIVE_TEST_DRIVER_FN: &str = "__baml_workspace_test_driver__";

/// `base`, with a number after it if it `is_taken`.
fn free_name(base: &str, is_taken: impl Fn(&str) -> bool) -> String {
    std::iter::once(base.to_owned())
        .chain((1..).map(|number| format!("{base}{number}")))
        .find(|name| !is_taken(name))
        .expect("there are endless names")
}

/// Runs the tests of `tests`, which are [`State::Ready`], in one program. An error
/// means that no test was started.
fn run_together(db: &mut ProjectDatabase, tests: &[Tests], reporter: &Reporter) -> Result<Ran> {
    let args = &tests[0].invocation.args;
    // Tests write to stdout too, so what the CLI has to read is marked.
    let mark = format!("__BAML_TESTS_{}__", uuid::Uuid::new_v4().simple());
    let mut added = Vec::new();
    let built = build_driver(db, tests, &mark, reporter, &mut added);
    // The next program must not have the drivers of this one.
    for driver in &added {
        db.remove_file(driver);
    }
    let mut runnable = built?;

    reporter.spin(
        if args.list { "Discovering" } else { "Running" },
        match (args.recipe, tests.len()) {
            (Some(recipe), _) => format!("tests ({recipe})"),
            (None, 1) => "tests".to_owned(),
            (None, count) => format!("tests ({count} packages)"),
        },
    );
    runnable
        .command
        .env(LOG_ENV, args.log.as_env_str())
        .env("BAML_LOG_STREAM", "stderr")
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    let mut launched = Launched::spawn(&mut runnable.command)?;
    let stdout = launched.take_stdout().expect("it is piped");
    let frames = read_frames(io::BufReader::new(stdout), &mark);
    let ended = launched.wait();

    // From here on a test may have run, so nothing is an error to try again after.
    let (frames, ended) = match frames.and_then(|frames| Ok((frames, ended?))) {
        Ok(ran) => ran,
        Err(error) => {
            let reason = format!("failed to read the output of the test runner: {error}");
            return Ok(Ran::Until(vec![runner_crash(reason)]));
        }
    };
    if let Some(signal) = ended.interrupted_by {
        return Ok(Ran::Interrupted(signal));
    }
    let status = ended.status;
    let is_complete = frames.len() == tests.len();
    let mut results = Vec::new();
    for (tests, frame) in tests.iter().zip(&frames) {
        let ran = read_results(frame, &tests.invocation)
            .unwrap_or_else(|error| runner_crash(format!("unreadable test report: {error}")));
        let stops = tests.is_immediate() && ran.0 != ExitCode::Success;
        results.push(ran);
        if stops {
            return Ok(Ran::Until(results));
        }
    }
    if !status.success() {
        // It ended in the tests of the package without results. With all results
        // there, those of the last one can't be trusted.
        if is_complete {
            results.pop();
        }
        results.push(runner_crash(if is_complete {
            format!("native test runner exited with status {status} after emitting output")
        } else {
            format!(
                "native test runner crashed or exited abnormally ({status}) without emitting a test report"
            )
        }));
    } else if !is_complete {
        results.push(runner_crash(
            "native test runner exited without emitting a test report".to_owned(),
        ));
    }
    Ok(Ran::Until(results))
}

/// Builds the program that runs `tests`. The files it adds to `db` are `added`.
fn build_driver(
    db: &mut ProjectDatabase,
    tests: &[Tests],
    mark: &str,
    reporter: &Reporter,
    added: &mut Vec<PathBuf>,
) -> Result<crate::launch::Runnable> {
    let args = &tests[0].invocation.args;
    let is_shared = tests.len() > 1;
    let mut entries = Vec::new();
    for (index, tests) in tests.iter().enumerate() {
        let State::Ready { root, .. } = tests.state else {
            unreachable!("only packages that compile are run")
        };
        let driver = free_name(NATIVE_TEST_DRIVER_FN, |name| {
            root.files(db)
                .iter()
                .any(|file| file.text(db).contains(name))
        });
        let source = render_driver(&driver, mark, &tests.invocation, is_shared);
        let path = db.root_directory(root).join(format!("{driver}.baml"));
        added.push(path.clone());
        if is_shared {
            db.add_or_update_file_in(root, &path, &source)?;
        } else {
            db.add_test_driver(root, &path, &source)?;
        }
        entries.push(Entry {
            root,
            package: format!("__baml_ws_pkg_{index}"),
            driver,
            is_immediate: tests.is_immediate(),
        });
    }
    let (root, driver) = if is_shared {
        (
            add_shared_driver(db, &entries, added)?,
            WORKSPACE_NATIVE_TEST_DRIVER_FN,
        )
    } else {
        (entries[0].root, entries[0].driver.as_str())
    };

    reporter.spin(
        "Checking",
        if is_shared {
            format!("{} workspace packages", tests.len())
        } else {
            "BAML sources".to_owned()
        },
    );
    let linked = {
        let diagnostics = ProjectDiagnostics::collect(db);
        CheckedWorld::check(&diagnostics, root)
            .map_err(|refused| {
                anyhow!(
                    "the test driver doesn't compile:\n{}",
                    render_project_diagnostics(db, refused.errors())
                )
            })?
            .compile_linked_mir(OptLevel::Zero)
            .map_err(|error| anyhow!("compilation failed: {error}"))?
    };
    let entry = resolve_one_native(&collect_native_callables(&linked), driver)?.entry();
    let opt_level = match (args.opt, args.recipe) {
        (Some(level), _) => level.to_mir_opt_level(),
        (None, Some(_)) => crate::project_session::CLI_OPT_LEVEL,
        // The fastest edit -> test loop.
        (None, None) => OptLevel::Zero,
    };
    let program = Program::with_entry(db, root, linked, entry, opt_level);
    let flags = &args.native_flags;
    match args.recipe {
        Some(Recipe::NodeWasm) => crate::wasm_build::compile_temp_wasm_runner(
            "baml-test-node-wasm-",
            "baml_test_node_wasm",
            &program,
            flags,
            &crate::wasm_build::TempWasmRunOptions::default(),
            reporter,
        ),
        Some(Recipe::CloudflareWorkers) => crate::recipe::compile_temp_cloudflare_workers_runner(
            "baml-test-cf-worker-",
            &program,
            &[],
            None,
            false,
            flags,
            reporter,
        ),
        None => crate::pack_command::compile_temp_native_exe(
            "baml-test-native-",
            "baml_test_native",
            &program,
            flags,
            reporter,
        ),
    }
}

/// A package in a program that runs the tests of several.
struct Entry {
    root: SourceRoot,
    /// What the program calls the package.
    package: String,
    driver: String,
    /// Whether the first failure stops the program.
    is_immediate: bool,
}

/// Adds a package that depends on all of `entries` and runs the driver of each.
fn add_shared_driver(
    db: &mut ProjectDatabase,
    entries: &[Entry],
    added: &mut Vec<PathBuf>,
) -> Result<SourceRoot> {
    // A folder that doesn't exist, so no other package has it.
    let folder = db.root_directory(entries[0].root).join(format!(
        "__baml_workspace_test_harness_{}__",
        uuid::Uuid::new_v4().simple()
    ));
    let root = db.add_source_root(SourceRootSpec::new(&folder, SourceRootKind::Workspace))?;
    for entry in entries {
        let dependency = Dependency {
            name: Name::new(&entry.package),
            root: entry.root,
        };
        db.add_dependency(root, dependency)?;
    }
    let path = folder.join(format!("{WORKSPACE_NATIVE_TEST_DRIVER_FN}.baml"));
    added.push(path.clone());
    db.add_test_driver(root, &path, &render_shared_driver(entries))?;
    Ok(root)
}

/// Each package's results are written as soon as they are there, so a crash in the
/// tests of a later one can't take them away.
fn render_shared_driver(entries: &[Entry]) -> String {
    use std::fmt::Write as _;

    let mut body = String::new();
    for (index, entry) in entries.iter().enumerate() {
        let Entry {
            package, driver, ..
        } = entry;
        let _ = writeln!(body, "    let __r_{index} = {package}.{driver}();");
        let _ = writeln!(body, "    baml.io.println(__r_{index}.0);");
        if entry.is_immediate {
            let _ = writeln!(body, "    if (__r_{index}.1) {{ return \"\"; }}");
        }
    }
    format!("function {WORKSPACE_NATIVE_TEST_DRIVER_FN}() -> string {{\n{body}    \"\"\n}}\n")
}

/// The function that runs or lists the tests of one package, and returns the
/// results as JSON between two of `mark`. In a program with other packages, it
/// also returns whether the tests failed.
fn render_driver(name: &str, mark: &str, invocation: &TestInvocation, is_shared: bool) -> String {
    let args = &invocation.args;
    let literal = |text: &str| serde_json::to_string(text).expect("a string serializes");
    let list = |items: &[String]| serde_json::to_string(items).expect("strings serialize");
    let selectors = format!(
        "{}, {}, {}, {}",
        list(&invocation.profile_include),
        list(&invocation.profile_exclude),
        list(&args.include[invocation.profile_include.len()..]),
        list(&args.exclude[invocation.profile_exclude.len()..]),
    );
    let (results, failed) = if args.list {
        (format!("reg.list_filtered({selectors})"), "false")
    } else {
        let run = format!(
            "reg.run_filtered({selectors}, {}, {}, {})",
            resolved_max_concurrency(args.max_concurrency),
            resolved_test_timeout_ms(args.test_timeout),
            literal(args.fail_fast.unwrap_or(FailFast::Off).as_str()),
        );
        (run, "__results.outcome != \"pass\"")
    };
    let (registry, ty, value) = if is_shared {
        (
            "testing.registry(package = reflect.Package.current())",
            "(string, bool)",
            format!("(__frame, {failed})"),
        )
    } else {
        ("testing.registry()", "string", "__frame".to_owned())
    };
    let mark = literal(mark);
    format!(
        "\
function {name}() -> {ty} {{
    let reg = {registry};
    let __results = {results};
    let __frame = {mark} + baml.json.stringify(__results) + {mark};
    {value}
}}
"
    )
}

/// The JSON documents between two of `mark`, in order. Reads to the end, so that
/// the program can write all it wants to.
fn read_frames(mut output: impl BufRead, mark: &str) -> io::Result<Vec<String>> {
    let mut frames = Vec::new();
    let mut line = Vec::new();
    while output.read_until(b'\n', &mut line)? > 0 {
        let text = String::from_utf8_lossy(&line);
        // What a test writes without a line end comes before the first mark.
        let mut parts = text.split(mark).skip(1);
        while let (Some(frame), Some(_)) = (parts.next(), parts.next()) {
            frames.push(frame.to_owned());
        }
        line.clear();
    }
    Ok(frames)
}

fn read_results(frame: &str, invocation: &TestInvocation) -> Result<Results> {
    fn read<T: DeserializeOwned>(frame: &str) -> Result<T> {
        serde_json::from_str(frame).with_context(|| format!("`{frame}`"))
    }
    if invocation.args.list {
        let tests = read::<Vec<String>>(frame)?.into_iter();
        let report = TestReport {
            tests: tests
                .map(|id| TestResult {
                    package: None,
                    id,
                    status: None,
                    duration_ms: None,
                })
                .collect(),
            summary: None,
        };
        return Ok((ExitCode::Success, report));
    }
    let mut report = TestReport::default();
    let mut summary = TestSummary::default();
    let failed = consume_flat_report(read(frame)?, &mut report, &mut summary);
    summary.command_failed = failed;
    // Tests that were selected but all skipped still report as skipped.
    let exit = match failed && !summary.nothing_selected() {
        true => ExitCode::Failure,
        false => ExitCode::Success,
    };
    report.summary = Some(summary);
    Ok((exit, report))
}

/// The results of a package whose tests were started and gave none.
fn runner_crash(reason: String) -> Results {
    crate::reporter::print_error(&reason);
    let summary = TestSummary {
        outcome: "fail".to_owned(),
        failed: 1,
        total: 1,
        messages: vec![reason],
        command_failed: true,
        ..TestSummary::default()
    };
    let report = TestReport {
        tests: Vec::new(),
        summary: Some(summary),
    };
    (ExitCode::Failure, report)
}

fn resolved_max_concurrency(max_concurrency: Option<u32>) -> i64 {
    // Cap concurrently RUNNING test bodies, by default at twice the core
    // count. The runner admits a leaf only when a slot is free, so a
    // five-thousand-test corpus holds ~2N live VM threads instead of five
    // thousand, which keeps per-thread GC costs bounded and keeps wall-clock
    // timing assertions meaningful under full-corpus load.
    max_concurrency.map_or_else(
        || {
            i64::try_from(
                std::thread::available_parallelism().map_or(8, std::num::NonZero::get) * 2,
            )
            .unwrap_or(16)
        },
        i64::from,
    )
}

fn resolved_test_timeout_ms(timeout: crate::optional_duration::OptionalDuration) -> i64 {
    // The stdlib treats a non-positive timeout as "no deadline".
    timeout.0.map_or(0, |limit| {
        i64::try_from(limit.as_millis()).unwrap_or(i64::MAX).max(1)
    })
}

/// The closing line of a run.
fn print_summary(summary: &TestSummary, reporter: &Reporter) {
    let &TestSummary {
        passed,
        failed,
        tolerated,
        skipped,
        skipped_unknown,
        total,
        command_failed,
        ..
    } = summary;
    if summary.nothing_selected() {
        reporter.finish("Finished", "no tests selected");
        return;
    }

    let line = if command_failed && tolerated > 0 {
        format!(
            "{passed} passed, {failed} failed, {tolerated} tolerated {}, {total} total",
            pluralize(tolerated, "failure", "failures")
        )
    } else if !command_failed && tolerated > 0 {
        format!(
            "aggregate passed — {passed} passed, {tolerated} tolerated {}, {total} total",
            pluralize(tolerated, "failure", "failures")
        )
    } else {
        format!("{passed} passed, {failed} failed, {total} total")
    };
    let line = if skipped_unknown {
        format!("{line}, skipped count unavailable")
    } else if skipped > 0 {
        format!("{line}, {skipped} skipped")
    } else {
        line
    };
    if command_failed {
        // `reporter.finish` styles success — print as an error so the
        // bold-red `Error:` carries the visual weight of "tests failed".
        crate::reporter::print_error(format_args!("test failures: {line}"));
    } else {
        reporter.finish("Finished", line);
    }
}

/// Fold a flat report into the test report and its summary; returns whether
/// the aggregate failed.
///
/// Both filtered and unfiltered runs go through the same aggregate path
/// (filtered selections still run under their testset runners), so a failing
/// leaf whose runner still passes the suite is reported as a *tolerated*
/// failure: kept out of the hard `failed` count and not failing the command.
/// Every test uses the canonical ID emitted by `baml test --list`.
fn consume_flat_report(
    flat: FlatReport,
    report: &mut TestReport,
    summary: &mut TestSummary,
) -> bool {
    summary.passed += flat.passed;
    summary.failed += flat.failed;
    summary.tolerated += flat.tolerated;
    summary.skipped += flat.skipped_names.len();
    summary.skipped_unknown |= !flat.skipped_names_known;
    summary.total += flat.total;
    summary.outcome = flat.outcome;

    // Durations come from the parallel `*_ms` arrays; a missing or negative
    // entry (fallback-correlated identities, expansion sentinels) has none.
    let mut record = |names: Vec<String>, ms: &[i64], status| {
        report
            .tests
            .extend(names.into_iter().enumerate().map(|(i, id)| TestResult {
                package: None,
                id,
                status: Some(status),
                duration_ms: ms.get(i).copied().filter(|ms| *ms >= 0),
            }));
    };
    record(flat.passed_names, &flat.passed_ms, TestStatus::Pass);
    record(
        flat.tolerated_names,
        &flat.tolerated_ms,
        TestStatus::Tolerated,
    );
    record(flat.failed_names, &flat.failed_ms, TestStatus::Fail);
    record(flat.skipped_names, &[], TestStatus::Skipped);

    // An empty selection aggregates to a vacuous `pass` over zero tests; the
    // caller's "no tests selected" guard speaks for it. A zero-test report
    // with a non-pass outcome is still a real failure.
    // A tolerated failure keeps its message in the report; only a failed
    // aggregate also prints them.
    let aggregate_passed = summary.outcome == "pass";
    if !aggregate_passed {
        for message in &flat.messages {
            eprintln!("  => {message}");
        }
    }
    summary.messages.extend(flat.messages);
    !aggregate_passed
}

fn pluralize(n: usize, singular: &str, plural: &str) -> String {
    if n == 1 {
        singular.to_string()
    } else {
        plural.to_string()
    }
}

// ---------------------------------------------------------------------------
// Flat report parsing
//
// `FlatTestReport` (baml_std/testing/types.baml) is intentionally shallow:
// primitive fields only, already aggregated (including the tolerated-failure
// split), so the driver reads it directly instead of walking a nested,
// union-wrapped `TestReport | TestSetReport` tree.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FlatReport {
    pub(crate) outcome: String,
    pub(crate) skipped_names: Vec<String>,
    pub(crate) skipped_names_known: bool,
    pub(crate) passed: usize,
    pub(crate) failed: usize,
    pub(crate) tolerated: usize,
    pub(crate) total: usize,
    pub(crate) passed_names: Vec<String>,
    pub(crate) failed_names: Vec<String>,
    pub(crate) tolerated_names: Vec<String>,
    /// Per-leaf durations parallel to the matching name arrays; may be
    /// shorter (or empty) when identities came from the registry's fallback
    /// correlation, and `-1` marks a leaf with no measured run — print the
    /// duration only when a non-negative entry exists at the name's index.
    pub(crate) passed_ms: Vec<i64>,
    pub(crate) failed_ms: Vec<i64>,
    pub(crate) tolerated_ms: Vec<i64>,
    pub(crate) messages: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_report(
        outcome: &str,
        passed: usize,
        failed: usize,
        tolerated: usize,
        total: usize,
        failed_names: Vec<String>,
        messages: Vec<String>,
    ) -> FlatReport {
        FlatReport {
            outcome: outcome.to_string(),
            skipped_names: Vec::new(),
            skipped_names_known: true,
            passed,
            failed,
            tolerated,
            total,
            passed_names: Vec::new(),
            failed_names,
            tolerated_names: Vec::new(),
            passed_ms: Vec::new(),
            failed_ms: Vec::new(),
            tolerated_ms: Vec::new(),
            messages,
        }
    }

    fn consume(flat: FlatReport) -> (usize, usize, usize, usize, bool) {
        let (mut report, mut summary) = (TestReport::default(), TestSummary::default());
        let command_failed = consume_flat_report(flat, &mut report, &mut summary);
        (
            summary.passed,
            summary.failed,
            summary.tolerated,
            summary.total,
            command_failed,
        )
    }

    #[test]
    fn consume_empty_report_folds_zero_counts_without_printing_pass() {
        let parsed = flat_report("pass", 0, 0, 0, 0, Vec::new(), Vec::new());
        assert_eq!(consume(parsed), (0, 0, 0, 0, false));
    }

    #[test]
    fn consume_empty_report_with_fail_outcome_still_propagates_failure() {
        let parsed = flat_report("fail", 0, 1, 0, 1, Vec::new(), Vec::new());
        assert_eq!(consume(parsed), (0, 1, 0, 1, true));
    }

    #[test]
    fn consume_aggregate_pass_with_tolerated_failure() {
        let parsed = flat_report("pass", 2, 0, 1, 3, Vec::new(), Vec::new());
        assert_eq!(consume(parsed), (2, 0, 1, 3, false));
    }

    #[test]
    fn consume_aggregate_fail_keeps_tolerated_out_of_failed() {
        let parsed = flat_report(
            "fail",
            1,
            1,
            1,
            3,
            vec!["hard/fails".to_string()],
            Vec::new(),
        );
        assert_eq!(consume(parsed), (1, 1, 1, 3, true));
    }

    #[test]
    fn profile_args_use_real_test_cli_grammar_and_reject_bootstrap_flags() {
        let tokens = vec![
            "-i".to_string(),
            "root::integration::*".to_string(),
            "-x".to_string(),
            "*::flaky::*".to_string(),
            "--log".to_string(),
            "info".to_string(),
        ];
        let Commands::Test(parsed) = TestArgs::parse_profile_args("ci", &tokens).unwrap().command
        else {
            panic!("expected test command")
        };
        assert_eq!(parsed.include, vec!["root::integration::*"]);
        assert_eq!(parsed.exclude, vec!["*::flaky::*"]);
        assert_eq!(parsed.log, LogFilter::Info);

        let globals = TestArgs::parse_profile_args(
            "globals",
            &[
                "--color".to_string(),
                "never".to_string(),
                "--diagnostic-format".to_string(),
                "concise".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(
            globals.output.color,
            Some(crate::output::ColorChoice::Never)
        );
        assert_eq!(
            globals.output.diagnostic_format,
            Some(crate::output::DiagnosticFormatChoice::Concise)
        );

        let error = TestArgs::parse_profile_args(
            "bad_format",
            &["--output-format".to_string(), "json".to_string()],
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("cannot contain") && error.contains("--output-format"),
            "{error}"
        );

        let error = TestArgs::parse_profile_args("bad", &["--profile=other".to_string()])
            .unwrap_err()
            .to_string();
        assert!(error.contains("cannot contain --profile"), "{error}");

        for argument in [
            "-pauth",
            "--workspace",
            "--no-profile",
            "--project-dir=.",
            "-h",
        ] {
            let error = TestArgs::parse_profile_args("bad", &[argument.to_string()])
                .unwrap_err()
                .to_string();
            assert!(error.contains("cannot contain"), "{argument}: {error}");
        }
    }

    fn invocation(command_line: &[&str], profile: &[&str]) -> TestInvocation {
        let command_line = ["baml", "test", "--profile", "ci"]
            .iter()
            .chain(command_line);
        let cli = RuntimeCli::parse_from_smart(command_line.map(ToString::to_string).collect());
        let Commands::Test(args) = cli.command else {
            panic!("expected test command")
        };
        let manifest = format!("[test.profiles.ci]\nargs = {profile:?}\n");
        args.resolve_invocation(Some(&manifest), std::path::Path::new("/project"))
            .unwrap()
    }

    #[test]
    fn every_option_of_a_profile_counts_unless_the_command_line_has_it() {
        let profile = [
            "--test-timeout",
            "200ms",
            "--max-concurrency",
            "1",
            "--fail-fast",
            "--opt=1",
            "--strict",
            "-q",
            "-i",
            "a",
        ];
        let from_profile = invocation(&["-i", "b"], &profile);
        assert_eq!(
            resolved_test_timeout_ms(from_profile.args.test_timeout),
            200
        );
        assert_eq!(from_profile.args.max_concurrency, Some(1));
        assert_eq!(from_profile.args.fail_fast, Some(FailFast::Immediate));
        assert_eq!(from_profile.args.opt, Some(TestOptLevel::O1));
        assert!(from_profile.args.native_flags.rust.strict && from_profile.is_quiet);
        assert_eq!(from_profile.profile_include, ["a"]);
        assert_eq!(from_profile.args.include, ["a", "b"]);

        let command_line = [
            "--test-timeout=1s",
            "--fail-fast=off",
            "--strict",
            "--opt",
            "2",
        ];
        let overridden = invocation(&command_line, &profile);
        assert_eq!(resolved_test_timeout_ms(overridden.args.test_timeout), 1000);
        assert_eq!(overridden.args.max_concurrency, Some(1));
        assert_eq!(overridden.args.fail_fast, Some(FailFast::Off));
        assert_eq!(overridden.args.opt, Some(TestOptLevel::O2));
    }

    #[test]
    fn explicit_cli_scalar_overrides_profile_scalar() {
        let cli = crate::commands::RuntimeCli::parse_from_smart(vec![
            "baml".into(),
            "test".into(),
            "--profile".into(),
            "ci".into(),
            "--color".into(),
            "always".into(),
            "--log".into(),
            "debug".into(),
        ]);
        let crate::commands::Commands::Test(args) = cli.command else {
            panic!("expected test command")
        };
        let invocation = args
            .resolve_invocation(
                Some(
                    r#"
[test.profiles.ci]
args = ["--color", "never", "--log", "warn"]
"#,
                ),
                std::path::Path::new("/project"),
            )
            .unwrap();
        assert_eq!(
            invocation.output.color,
            Some(crate::output::ColorChoice::Always)
        );
        assert_eq!(invocation.args.log, LogFilter::Debug);
    }

    #[test]
    fn native_test_driver_wires_filters_without_replace() {
        let invocation = invocation(
            &["--fail-fast", "-i", "fast"],
            &["-i", "root::suite::*", "-x", "slow"],
        );
        let src = render_driver(NATIVE_TEST_DRIVER_FN, "MARK", &invocation, false);
        assert!(
            src.contains(r#"(["root::suite::*"], ["slow"], ["fast"], [], "#),
            "{src}"
        );
        assert!(src.contains("\"immediate\""), "{src}");
        assert!(
            !src.contains("replace"),
            "native test driver must never pull in std_regex via string.replace:\n{src}"
        );
    }

    #[test]
    fn native_test_framing_parses_report_and_ignores_unstructured_stdout() {
        let report = serde_json::json!({
            "outcome": "fail", "passed": 1, "failed": 1, "tolerated": 0, "total": 2,
            "passed_names": ["root::a"], "failed_names": ["root::b"], "tolerated_names": [],
            "passed_ms": [5], "failed_ms": [12], "tolerated_ms": [],
            "messages": ["line1\n\"quoted\"\tline2"],
            "skipped_names": [], "skipped_names_known": true,
        });
        let stdout = format!("{{\"hello\": \"world\"}}\nno line endMARK{report}MARK\nmore\n");
        let frames = read_frames(stdout.as_bytes(), "MARK").unwrap();
        let [frame] = frames.as_slice() else {
            panic!("one frame: {frames:?}")
        };
        let (exit, report) = read_results(frame, &invocation(&[], &[])).unwrap();
        assert_eq!(exit, ExitCode::Failure);
        let results: Vec<_> = report
            .tests
            .iter()
            .map(|test| (test.id.as_str(), test.status, test.duration_ms))
            .collect();
        assert_eq!(
            results,
            [
                ("root::a", Some(TestStatus::Pass), Some(5)),
                ("root::b", Some(TestStatus::Fail), Some(12)),
            ]
        );
        let summary = report.summary.unwrap();
        assert_eq!((summary.passed, summary.failed, summary.total), (1, 1, 2));
        assert_eq!(summary.messages, ["line1\n\"quoted\"\tline2"]);

        // Missing framing reports a crash/failure (never an empty green report).
        for crashed in ["panicked before report\n", "MARK{\"outcome\":\"pa"] {
            assert!(read_frames(crashed.as_bytes(), "MARK").unwrap().is_empty());
        }
        let (exit, crashed) = runner_crash("runner crashed".to_string());
        assert_eq!(exit, ExitCode::Failure);
        let summary = crashed.summary.expect("crash summary");
        assert_eq!(summary.outcome, "fail");
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.total, 1);
    }

    #[test]
    fn synthetic_test_driver_fn_name_avoids_user_collisions() {
        let name = |source: &str| free_name(NATIVE_TEST_DRIVER_FN, |name| source.contains(name));
        assert_eq!(name("function main() -> int { 1 }"), NATIVE_TEST_DRIVER_FN);
        assert_eq!(
            name(
                "function __baml_native_test_driver__() -> int { 1 }\n\
                 function __baml_native_test_driver__1() -> int { 2 }"
            ),
            format!("{NATIVE_TEST_DRIVER_FN}2")
        );
    }

    #[test]
    fn native_test_multi_framing_parses_multiple_packages_and_early_stop() {
        let stream = "noise before\nMARK0MARK\nbetween\nxMARK1MARKtrailing\nMARKunfinished";
        assert_eq!(read_frames(stream.as_bytes(), "MARK").unwrap(), ["0", "1"]);
    }

    #[test]
    fn workspace_native_harness_wires_packages_and_immediate_fail_fast() {
        let (_db, root) = crate::project_load::workspace_db(std::path::Path::new("/project"));
        let entry = |package: &str, is_immediate| Entry {
            root,
            package: package.to_owned(),
            driver: NATIVE_TEST_DRIVER_FN.to_owned(),
            is_immediate,
        };
        let src = render_shared_driver(&[
            entry("__baml_ws_pkg_0", true),
            entry("__baml_ws_pkg_1", false),
        ]);
        assert!(src.contains("function __baml_workspace_test_driver__() -> string"));
        assert!(src.contains("__baml_ws_pkg_0.__baml_native_test_driver__()"));
        assert!(src.contains("if (__r_0.1) { return \"\"; }"));
        assert!(src.contains("__baml_ws_pkg_1.__baml_native_test_driver__()"));
        assert!(!src.contains("if (__r_1.1)"));
    }

    #[test]
    fn reflection_api_detector_matches_compact_and_spaced_spellings() {
        assert!(source_mentions_reflection_api(
            "let p = reflect.Package.root();"
        ));
        assert!(source_mentions_reflection_api(
            "let p = reflect.Package . \n root();"
        ));
        assert!(source_mentions_reflection_api(
            "let p = Package/*c*/.current();"
        ));
        assert!(source_mentions_reflection_api(
            "let r = testing . registry();"
        ));
        // `//` inside a quoted or raw string literal must not swallow the rest of the line.
        assert!(source_mentions_reflection_api(
            "let url = \"https://example.test\"; let p = reflect.Package.root();"
        ));
        assert!(source_mentions_reflection_api(
            "let url = #\"https://example.test\"#; let p = reflect.Package.root();"
        ));
        assert!(source_mentions_reflection_api(
            "let s = \"escaped \\\" //\"; let r = testing.registry();"
        ));
        assert!(!source_mentions_reflection_api(
            "let s = \"reflect.Package.root()\";"
        ));
        assert!(!source_mentions_reflection_api(
            "// Package.root()\nfunction f() -> int { 1 }"
        ));
        assert!(!source_mentions_reflection_api("let x = my_package.foo();"));
        // A quote in a template string opens nothing, and its interpolations are code.
        assert!(source_mentions_reflection_api(
            "let q = `\"`; let p = reflect.Package.root();"
        ));
        assert!(source_mentions_reflection_api(
            "let q = `${reflect.Package.root().name}`;"
        ));
        assert!(!source_mentions_reflection_api(
            "let q = `reflect.Package.root()`;"
        ));
    }
}

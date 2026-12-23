#![allow(clippy::print_stderr)]

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context, Result, anyhow};
use baml_exec::log_output::{LogFilter, LogOutput};
use bex_engine::{
    BexEngine, BexExternalValue, CancellationToken, FunctionCallContext,
    FunctionCallContextBuilder, WireTy, logger::TraceLogger,
};
use clap::{Args, FromArgMatches};
use serde::{Deserialize, Serialize};
use sys_native::CallId;

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style},
    project_load::{
        PackagesArgs, ResolvedProject, Scope, Selected, build_db_from_packages, resolve_package,
    },
    project_session::ProjectSession,
    reporter::Reporter,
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
  --project-dir, --package, --workspace, --features, --output-format, or --help.
  With no default profile, all tests are selected.

WORKSPACES:
  Each result starts with its package. Selectors match in every package that is
  selected; `-p` picks the packages. A package that doesn't define the profile
  `--profile` names uses its own default.

INCREMENTAL TESTING:
  In a git repository, `baml test` runs only the tests the changes since
  `--since` (default `HEAD`) can affect, most likely affected first, and stops
  soon after a failure. `--all` runs every test. In CI, pass the revision the
  change is based on, such as a pull request's base: `--since "$BASE_SHA"`.
  Use `--list --why` to inspect why each test was selected and what blocks
  further pruning.

  Selection is conservative. A project can vouch for facts the analysis
  cannot prove in baml.toml, whatever profile is active:

    [test.incremental]
    # Tests never affect each other through globals.
    assume_isolated_globals = true
    # Effects selection ignores (FsRead, FsWrite, Lock, Net, Process, Env,
    # Clock, Random, ...): no test runs on every run, shares external state,
    # or reads the sources because of them.
    ignore_effects = ["Clock", "FsRead", "Process", "Random"]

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
    pub compiler: crate::commands::CompilerArgs,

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

    /// Explain why incremental selection picked each test and rank blockers.
    ///
    /// Useful with `--list` to see which unannotated `rust function`s, effects,
    /// or shared mutable globals prevent further test pruning.
    #[arg(long, default_value_t = false, help_heading = "Selection options")]
    why: bool,

    #[arg(long, short = 'i', help_heading = "Selection options")]
    /// Include tests matching a canonical-ID selector. A direct include
    /// bypasses incremental pruning; a profile include filters its candidates.
    /// Repeatable.
    pub include: Vec<String>,

    #[arg(long, short = 'x', help_heading = "Selection options")]
    /// Exclude tests matching a selector. Exclusions take precedence.
    pub exclude: Vec<String>,

    /// Run every selected test, not only those the changes since `--since`
    /// can affect, and without `--fail-fast` unless it is given.
    ///
    /// `--include` and `--exclude` still apply: `--all -x slow` runs every
    /// test but the slow ones. Outside a git repository, `baml test` always
    /// runs this way.
    #[arg(long, default_value_t = false, help_heading = "Selection options")]
    all: bool,

    /// Accepted for compatibility: narrowing is the default; `--all` turns
    /// it off.
    #[arg(long, hide = true)]
    incremental: bool,

    /// Explicit global output options, injected by the top-level parser so
    /// direct scalar values can override the selected profile's values.
    #[arg(skip)]
    pub(crate) cli_output: TestOutputOverrides,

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
        help_heading = "Test output options"
    )]
    pub log: LogFilter,

    /// Explicit command-line log level, injected by the top-level parser so a
    /// direct scalar value can override the selected profile's value.
    #[arg(skip)]
    pub(crate) cli_log: Option<LogFilter>,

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

    /// Compare with this git revision [default: HEAD].
    ///
    /// Compares the commit REV names with the working tree, including staged,
    /// unstaged and untracked files, and runs only the tests the changes can
    /// affect: every test whose code, or code it reaches, changed. A test
    /// that shares mutable global state, files or other outside state with a
    /// changed test also runs. A test that reads input from outside the source
    /// (environment variables, the clock, randomness, processes, the network)
    /// always runs. Runs every test when a non-`.baml` file under the project
    /// root changed, or with `--all`. A direct `--include` bypasses pruning.
    /// Profile includes filter the incremental selection. Excludes still apply.
    ///
    /// Tests run most likely affected first: tests that are new or edited,
    /// then tests by how directly they call the edited functions.
    #[arg(long, value_name = "REV", help_heading = "Execution options")]
    since: Option<String>,

    /// Run in registry order, ignoring `--since` priorities.
    // ponytail: temporary, for profiling prioritization; remove with it.
    #[arg(long, hide = true, requires = "since")]
    no_prioritization: bool,

    /// Stop starting tests after a failure; tests already running finish.
    ///
    /// On by default (`tiered`), except with `--all` or outside a git
    /// repository. `tiered` keeps starting tests at least half as likely to
    /// be affected by the change as the failing one, so related tests still
    /// report; with nothing to compare with it acts as `immediate`.
    /// `immediate` starts nothing new. `off` runs every test. A failure inside
    /// a testset with a runner (such as `PassRate`) counts only once that
    /// testset's own verdict fails.
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "tiered",
        help_heading = "Execution options"
    )]
    fail_fast: Option<FailFast>,

    /// `tiered`: after a failure at priority p, keep starting tests above
    /// this fraction of p.
    // ponytail: uncalibrated; tune with replays of real CI failures.
    // Unset: the profile's, else 0.5.
    #[arg(long, hide = true)]
    fail_fast_ratio: Option<f64>,

    /// Bypass the BEP-91 pure-test result cache and re-execute tests.
    ///
    /// Can also be disabled via `BAML_NO_CACHE=1`.
    #[arg(long, default_value_t = false, help_heading = "Execution options")]
    no_cache: bool,

    /// Compile and run tests natively via Cranelift (AOT) instead of the VM.
    #[arg(long, help_heading = "Build options")]
    native: bool,

    /// Optimization level for MIR and native codegen (`0`, `1`, or `2`).
    ///
    /// Defaults to `0` for `--native` (fastest compile/test loop) and `2` otherwise.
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

    #[command(flatten)]
    shutdown: crate::shutdown::ShutdownArgs,
}

/// When `--fail-fast` stops starting tests.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum FailFast {
    // Finish the tests related to the failure, then stop.
    Tiered,
    // Start nothing new after the first failure.
    Immediate,
    // Run every test.
    Off,
}

impl FailFast {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Tiered => "tiered",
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

#[derive(Clone, Debug)]
struct TestInvocation {
    /// The package the tests are in, to name it in messages; `None` outside a
    /// workspace.
    package: Option<String>,
    native: bool,
    recipe: Option<crate::recipe::Recipe>,
    native_flags: crate::pack_command::NativeBuildFlags,
    opt: Option<TestOptLevel>,
    no_cache: bool,
    list: bool,
    why: bool,
    /// The revision to compare with: `--since`, else `HEAD` unless `--all`
    /// or there is none.
    since: Option<String>,
    /// Whether `since` was chosen (on the command line or in the profile).
    since_explicit: bool,
    /// Whether to run only the tests the changes since `since` can affect.
    narrow: bool,
    fail_fast: FailFast,
    /// Whether `--fail-fast` was chosen (on the command line or in the
    /// profile), not defaulted from `--since`.
    fail_fast_explicit: bool,
    fail_fast_ratio: f64,
    /// What `[test.incremental]` vouches for.
    assumptions: baml_test_impact::Assumptions,
    no_prioritization: bool,
    profile_include: Vec<String>,
    profile_exclude: Vec<String>,
    cli_include: Vec<String>,
    cli_exclude: Vec<String>,
    output: crate::output::OutputArgs,
    logs: LogFilter,
}

#[derive(Debug)]
struct ParsedProfileArgs {
    test: TestArgs,
    output: TestOutputOverrides,
    logs: Option<LogFilter>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TestOutputOverrides {
    pub(crate) preset: Option<crate::output::OutputPreset>,
    pub(crate) color: Option<crate::output::ColorChoice>,
    pub(crate) hyperlinks: Option<crate::output::HyperlinkChoice>,
    pub(crate) diagnostic_format: Option<crate::output::DiagnosticFormatChoice>,
}

impl TestOutputOverrides {
    fn from_matches_where(
        matches: &clap::ArgMatches,
        output: crate::output::OutputArgs,
        keep: impl Fn(clap::parser::ValueSource) -> bool,
    ) -> Self {
        let include = |id| matches.value_source(id).is_some_and(&keep);
        Self {
            preset: include("preset").then_some(output.preset),
            color: include("color").then_some(output.color).flatten(),
            hyperlinks: include("hyperlinks").then_some(output.hyperlinks).flatten(),
            diagnostic_format: include("diagnostic_format")
                .then_some(output.diagnostic_format)
                .flatten(),
        }
    }

    pub(crate) fn from_cli_matches(
        matches: &clap::ArgMatches,
        output: crate::output::OutputArgs,
    ) -> Self {
        Self::from_matches_where(matches, output, |source| {
            source != clap::parser::ValueSource::DefaultValue
        })
    }

    fn from_profile_matches(matches: &clap::ArgMatches, output: crate::output::OutputArgs) -> Self {
        Self::from_matches_where(matches, output, |source| {
            source == clap::parser::ValueSource::CommandLine
        })
    }

    fn apply_to(self, output: &mut crate::output::OutputArgs) {
        if let Some(preset) = self.preset {
            output.preset = preset;
        }
        if let Some(color) = self.color {
            output.color = Some(color);
        }
        if let Some(hyperlinks) = self.hyperlinks {
            output.hyperlinks = Some(hyperlinks);
        }
        if let Some(diagnostic_format) = self.diagnostic_format {
            output.diagnostic_format = Some(diagnostic_format);
        }
    }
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

/// Bundle of the engine + tokio runtime + cancellation token shared by every
/// test invocation. Kept as a struct rather than separate arguments so the
/// helper functions don't trip `clippy::too_many_arguments`.
struct RunCtx<'a> {
    engine: &'a Arc<BexEngine>,
    rt: &'a tokio::runtime::Runtime,
    cancel: &'a CancellationToken,
    unhandled_spawn_failures: &'a AtomicUsize,
    logs: LogFilter,
    shutdown_timeout: crate::optional_duration::OptionalDuration,
    test_timeout: crate::optional_duration::OptionalDuration,
    max_concurrency: Option<u32>,
    /// Each leaf id's priority from `--since`; empty without it.
    priorities: &'a [(String, f64)],
    fail_fast: FailFast,
    fail_fast_ratio: f64,
}

impl RunCtx<'_> {
    fn call_context(&self, call_id: CallId) -> (FunctionCallContext, Option<TraceLogger>) {
        let builder =
            FunctionCallContextBuilder::new(call_id).with_cancel_token(self.cancel.clone());
        LogOutput::status(self.logs, "test").call_context(builder)
    }

    fn block_on_with_logs<T>(
        &self,
        future: impl std::future::Future<Output = T>,
        producer: Option<&TraceLogger>,
    ) -> T {
        LogOutput::status(self.logs, "test").block_on(self.rt, future, producer)
    }
}

fn finish_engine(
    ctx: &RunCtx<'_>,
    reporter: &Reporter,
    status: bex_engine::ProcessStatus,
) -> usize {
    crate::shutdown::shutdown_engine(ctx.rt, ctx.engine, reporter, status, ctx.shutdown_timeout);
    if let Some(error) = ctx.engine.initial_cloud_authorization_error() {
        crate::reporter::print_error(format_args!("{error}"));
        return ctx
            .unhandled_spawn_failures
            .load(Ordering::SeqCst)
            .saturating_add(1);
    }
    ctx.unhandled_spawn_failures.load(Ordering::SeqCst)
}

/// The selected tests and, unless `--list`, how they went.
#[derive(Debug, Default, Serialize)]
pub(crate) struct TestReport {
    pub tests: Vec<TestResult>,
    /// Absent for `--list`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<TestSummary>,
    /// Present when `--why` is passed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub why: Vec<WhyPackage>,
}

/// Explanation of incremental test selection for one package (`--why`).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct WhyPackage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub since: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fallback_reasons: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<WhyTest>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<WhyBlocker>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct WhyTest {
    pub declaration: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct WhyBlocker {
    pub kind: &'static str,
    pub name: String,
    pub tests: usize,
    pub suggestion: String,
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
    /// How likely the test is to be affected by the changes `--since` names,
    /// from 0 to 1; absent without `--since`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<f64>,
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

    /// For a package short-circuited with zero selected tests.
    fn no_tests_selected() -> Self {
        Self {
            outcome: "pass".to_owned(),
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
        self.why.extend(other.why);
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
        if let Some(summary) = &self.summary
            && summary.total > 0
        {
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
        }
        for entry in &self.why {
            let in_pkg = entry
                .package
                .as_deref()
                .map_or_else(String::new, |p| format!(" of `{p}`"));
            writeln!(
                out,
                "\nWhy tests{in_pkg} were selected since `{}`:",
                entry.since
            )?;
            if !entry.fallback_reasons.is_empty() {
                for reason in &entry.fallback_reasons {
                    writeln!(out, "  fallback (all tests): {reason}")?;
                }
            } else if entry.selected.is_empty() {
                writeln!(out, "  (no test declarations affected)")?;
            } else {
                for item in &entry.selected {
                    writeln!(out, "  {} — {}", item.declaration, item.reason)?;
                }
            }
            if !entry.blockers.is_empty() {
                writeln!(out, "Pruning blockers:")?;
                for blocker in &entry.blockers {
                    writeln!(
                        out,
                        "  {} {}: [{}] {} — {}",
                        blocker.tests,
                        pluralize(blocker.tests, "test", "tests"),
                        blocker.kind,
                        blocker.name,
                        blocker.suggestion
                    )?;
                }
            }
        }
        Ok(())
    }

    /// One object per test, optional `{"why": ...}` frame, then a terminal
    /// `{"summary": ...}` frame (omitted for `--list`).
    fn jsonl(&self) -> Vec<serde_json::Value> {
        let mut lines: Vec<serde_json::Value> = self
            .tests
            .iter()
            .map(|test| serde_json::to_value(test).expect("a test result serializes"))
            .collect();
        if !self.why.is_empty() {
            lines.push(serde_json::json!({ "why": self.why }));
        }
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

impl TestArgs {
    fn execute(&self, cx: &CommandContext, report: &mut TestReport) -> Result<ExitCode> {
        let reporter = Reporter::new();
        let scope = Scope::open(cx.project_dir.as_deref())?;
        let workspace_root = scope.workspace.clone();
        let in_workspace = workspace_root.is_some();
        let packages = scope.many(&self.packages)?;
        let several = packages.len() > 1;

        // Every package's profile is read before any test runs.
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
        let mut runs = Vec::new();
        for package in packages {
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
            runs.push((package, invocation));
        }
        if let Some((_, invocation)) = runs.first() {
            crate::output::init(invocation.output)?;
        }

        // Unified `1..N` pipeline:
        // - Multi-package native host runs share ONE Salsa DB, ONE workspace
        //   impact graph, pure cache hits, safe short-circuiting, and ONE
        //   unified native binary (parallel `spawn` for pure batches).
        // - Multi-package VM (or mixed) runs share ONE Salsa DB, ONE workspace
        //   impact graph, safe short-circuiting, deduplicated output, ONE
        //   `tokio::Runtime`, and concurrent execution for pure active packages.
        let unified_native = several
            && runs
                .iter()
                .all(|(_, inv)| inv.native && inv.recipe.is_none())
            && runs.windows(2).all(|w| {
                w[0].1.opt == w[1].1.opt
                    && w[0].1.native_flags.rust == w[1].1.native_flags.rust
                    && w[0].1.native_flags.runtime_lib == w[1].1.native_flags.runtime_lib
                    && w[0].1.native_flags.std_lib_dir == w[1].1.native_flags.std_lib_dir
            });
        if unified_native {
            return self.execute_native_workspace(
                workspace_root.as_deref(),
                runs,
                &reporter,
                report,
            );
        }
        if several {
            return self.execute_vm_workspace(runs, &reporter, report);
        }

        // Single-package (`N == 1`) execution.
        let mut status = ExitCode::Success;
        let mut listed = false;
        let mut empty = Vec::new();
        let mut unfinished = Vec::new();
        let mut loaded = Vec::new();
        let mut refused = false;
        let mut runs = runs.into_iter();
        while let Some((package, invocation)) = runs.next() {
            let immediate = invocation.fail_fast == FailFast::Immediate;
            listed |= invocation.list;
            let (name, label) = (package.name.clone(), invocation.package.clone());
            let mut part = TestReport::default();
            let ran = ProjectSession::open_package(&package).and_then(|session| {
                if several {
                    loaded.push(session.resolved.clone());
                }
                if session.is_empty() {
                    empty.push(session.root().display().to_string());
                    return Ok(None);
                }
                let mut errors = None;
                let ran = self.execute_package(
                    session,
                    invocation,
                    None,
                    &reporter,
                    &mut part,
                    &mut errors,
                );
                match errors {
                    Some(_) if several => refused = true,
                    Some(errors) => eprintln!("{errors}"),
                    None => {}
                }
                ran.map(Some)
            });
            let ran = match ran {
                Ok(Some(ran)) => ran,
                Ok(None) => continue,
                // The other packages still have results to give.
                Err(error) if several => {
                    crate::reporter::print_anyhow_error(&error);
                    ExitCode::Failure
                }
                Err(error) => return Err(error),
            };
            if ran != ExitCode::Success {
                if part.summary.is_none() {
                    unfinished.push(format!("`{name}`"));
                    if several && !listed {
                        part.summary = Some(TestSummary::could_not_run(&name));
                    }
                }
                if status == ExitCode::Success {
                    status = ran;
                }
            }
            for test in &mut part.tests {
                test.package.clone_from(&label);
            }
            report.merge(part);
            if immediate && ran != ExitCode::Success {
                // How many tests the packages after this one have is unknown.
                if let Some(summary) = &mut report.summary
                    && runs.next().is_some()
                {
                    summary.skipped_unknown = true;
                }
                break;
            }
        }
        if report.tests.is_empty()
            && report.summary.is_none()
            && unfinished.is_empty()
            && !empty.is_empty()
        {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                empty.join(", ")
            ));
            return Ok(crate::ExitCode::Failure);
        }

        // 2. The compile errors, and one closing line for all of them.
        if refused {
            let (db, _) = build_db_from_packages(&loaded)?;
            let mut errors = baml_db::collect_diagnostics(&db);
            errors.retain(|error| {
                error.severity == baml_db::baml_compiler_diagnostics::Severity::Error
            });
            eprintln!(
                "{}",
                crate::check_command::render_project_diagnostics(&db, &errors)
            );
        }
        if let Some(summary) = &report.summary {
            if unfinished.is_empty() || !summary.nothing_selected() {
                print_summary(summary, &reporter);
            }
        } else if listed && status == ExitCode::Success {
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

    /// Run or list one package's tests. A failure that leaves no summary has
    /// been printed, or is in `errors` if the package doesn't compile.
    fn execute_package(
        &self,
        session: ProjectSession,
        invocation: TestInvocation,
        precomputed: Option<PrecomputedImpact>,
        reporter: &Reporter,
        report: &mut TestReport,
        errors: &mut Option<String>,
    ) -> Result<ExitCode> {
        let db = &session.db;
        let package = session.package;
        // ── 1. Diagnostics ─────────────────────────────────────────────
        let diagnostics = baml_db::ProjectDiagnostics::collect(db);
        let world = match baml_db::CheckedWorld::check(&diagnostics, package) {
            Ok(world) => world,
            Err(refused) => {
                *errors = Some(crate::check_command::render_project_diagnostics(
                    db,
                    refused.errors(),
                ));
                return Ok(crate::ExitCode::Failure);
            }
        };
        let has_throwing_init = world_has_throwing_init(&diagnostics, db, package);

        // ── 2. Impact analysis (reusing shared `db`, or precomputed from workspace) ──
        let (mut precomputed, static_facts) = match precomputed {
            Some(pre) => (pre, None),
            None => {
                if let Some(rev) = invocation.since.as_deref()
                    && invocation.narrow
                {
                    let req = crate::since::PackageImpactRequest {
                        root: package,
                        resolved: session.resolved.clone(),
                        rev: rev.to_string(),
                        assumptions: invocation.assumptions.clone(),
                        rust_ctx: rust_since_context(&invocation),
                    };
                    let mut ws_res = match crate::since::analyze_workspace(db, &[req]) {
                        Ok(res) => res,
                        Err(e) => {
                            crate::reporter::print_anyhow_error(&e);
                            return Ok(ExitCode::Failure);
                        }
                    };
                    if let Some(err) = ws_res.per_package_errors.remove(&package) {
                        crate::reporter::print_anyhow_error(&err);
                        return Ok(ExitCode::Failure);
                    }
                    let facts = ws_res.static_facts.remove(&package);
                    let impact = ws_res.per_package.remove(&package);
                    let mut fail_fast = invocation.fail_fast;
                    let mut why = Vec::new();
                    let (selected, tier2_guards) = match impact {
                        Some(imp) => apply_single_impact_selection(
                            imp,
                            &invocation,
                            &mut fail_fast,
                            invocation.fail_fast_explicit,
                            reporter,
                            invocation.package.as_deref(),
                            invocation.since_explicit,
                            invocation.why.then_some(&mut why),
                        ),
                        None => (None, Vec::new()),
                    };
                    (
                        PrecomputedImpact {
                            selected,
                            fail_fast,
                            why,
                            tier2_guards,
                        },
                        facts,
                    )
                } else {
                    (
                        PrecomputedImpact {
                            selected: None,
                            fail_fast: invocation.fail_fast,
                            why: Vec::new(),
                            tier2_guards: Vec::new(),
                        },
                        None,
                    )
                }
            }
        };
        precomputed.invalidate_if_stale(invocation.fail_fast_explicit, reporter);
        report.why.extend(precomputed.why);

        // Safe short-circuit for single-package runs when 0 test sites are
        // selected and `$init` is provably infallible & non-registering.
        let lib_overrides_ok = if invocation.native && invocation.recipe.is_none() {
            let target_triple = crate::native_link::host_target_triple();
            crate::test_cache::native_lib_overrides_valid(
                invocation.native_flags.runtime_lib.as_deref(),
                invocation.native_flags.std_lib_dir.as_deref(),
                &target_triple,
            )
        } else {
            invocation.recipe.is_none()
        };
        if let Some(facts) = static_facts
            && lib_overrides_ok
            && can_short_circuit_package(has_throwing_init, facts, precomputed.selected.as_ref())
        {
            if !invocation.list {
                report.summary = Some(TestSummary::no_tests_selected());
            }
            return Ok(ExitCode::Success);
        }
        let ranking = match &invocation.since {
            Some(rev) if !invocation.no_prioritization => {
                Some(spawn_change_priorities(&session, rev))
            }
            _ => None,
        };

        if invocation.native || invocation.recipe.is_some() {
            drop(world);
            drop(diagnostics);
            return self.execute_native(
                session,
                invocation,
                precomputed.selected,
                precomputed.fail_fast,
                precomputed.tier2_guards,
                ranking,
                reporter,
                report,
            );
        }

        // 3. Compile + engine + runtime
        let vm_opt = invocation.opt.map_or(
            crate::project_session::CLI_OPT_LEVEL,
            TestOptLevel::to_mir_opt_level,
        );
        let mut program = world
            .compile(vm_opt)
            .map_err(|e| anyhow!("compilation failed: {e}"))?;

        let build = crate::build_record::provider(
            &session.db,
            session.package,
            &mut program,
            btel_types::BuildOrigin::Test,
        );
        let engine = Arc::new(
            crate::runtime_telemetry::create_engine(
                program,
                Vec::new(),
                session.root(),
                crate::runtime_telemetry::session_sources(&session),
                build,
            )
            .context("failed to create engine")?,
        );
        let priorities = join_priorities(ranking, reporter);
        let unhandled_spawn_failures = Arc::new(AtomicUsize::new(0));
        let unhandled_spawn_failures_for_handler = Arc::clone(&unhandled_spawn_failures);
        engine.set_unhandled_spawn_error_handler(Some(Arc::new(move |report| {
            let cancelled = report.cancelled;
            let error = report.into_engine_error();
            if cancelled {
                eprintln!("WARN cancelled spawned task failed: {error}");
            } else {
                eprintln!("FAIL testing::unhandled_spawn_error");
                eprintln!("  => {error}");
                unhandled_spawn_failures_for_handler.fetch_add(1, Ordering::SeqCst);
            }
        })));
        let rt = tokio::runtime::Runtime::new().context("failed to create tokio runtime")?;
        let cancel = CancellationToken::new();
        let run_ctx = RunCtx {
            engine: &engine,
            rt: &rt,
            cancel: &cancel,
            unhandled_spawn_failures: &unhandled_spawn_failures,
            logs: invocation.logs,
            shutdown_timeout: self.shutdown.shutdown_timeout,
            test_timeout: self.test_timeout,
            max_concurrency: self.max_concurrency,
            priorities: &priorities,
            fail_fast: precomputed.fail_fast,
            fail_fast_ratio: invocation.fail_fast_ratio,
        };

        // ── 5. Resolve the testset registry handle ─────────────────────────
        reporter.spin("Discovering", "tests");
        let registry = match rt.block_on(
            engine.call_function_bound_args(
                "testing.registry",
                vec![bex_engine::BexCallArg::OmittedDefault],
                FunctionCallContextBuilder::new(CallId::next())
                    .with_cancel_token(cancel.clone())
                    .build(),
                false,
            ),
        ) {
            Ok(handle @ BexExternalValue::Handle(_)) => Some(handle),
            Ok(other) => {
                reporter.warning(format_args!(
                    "unexpected testing.registry result: {}",
                    other.type_name()
                ));
                None
            }
            Err(e) => {
                crate::reporter::print_error(format_args!("testset discovery failed: {e}"));
                finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Error);
                return Ok(crate::ExitCode::Failure);
            }
        };

        if let (Some(reg), Some(selected)) = (&registry, &precomputed.selected)
            && let Err(e) = retain_registry_sites(&run_ctx, reg, selected)
        {
            crate::reporter::print_error(format_args!("{e}"));
            finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Error);
            return Ok(crate::ExitCode::Failure);
        }

        // 5. List mode
        if invocation.list {
            let testset_names = match &registry {
                Some(reg) => match list_selected_testset_names(&run_ctx, reg, &invocation) {
                    Ok(names) => names,
                    Err(e) => {
                        crate::reporter::print_error(format_args!("failed to list tests: {e}"));
                        finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Error);
                        return Ok(crate::ExitCode::Failure);
                    }
                },
                None => Vec::new(),
            };

            if finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Success) != 0 {
                return Ok(crate::ExitCode::Failure);
            }

            let status = list_tests(testset_names, report);
            attach_priorities(report, &priorities);
            return Ok(status);
        }

        // 6. Execute
        // Test execution writes per-test PASS/FAIL lines to stdout; clear the
        // spinner so those lines don't fight with the ticks.

        let mut command_failed = false;
        let mut summary = TestSummary::default();

        // Tests run inside the stdlib: a single `run_filtered` call
        // expands, filters, runs (concurrently via spawn/await), and aggregates
        // (honoring testset runners), returning a tolerated-aware flat report.
        if let Some(reg) = &registry {
            match run_filtered_report(&run_ctx, reg, &invocation) {
                Ok(value) => match parse_flat_report(&value) {
                    Some(flat) => {
                        command_failed = consume_flat_report(flat, report, &mut summary);
                    }
                    None => {
                        crate::reporter::print_error("could not read the test report");
                        summary.failed += 1;
                        summary.total += 1;
                        command_failed = true;
                    }
                },
                Err(e) => {
                    crate::reporter::print_error(format_args!("{e}"));
                    summary.failed += 1;
                    summary.total += 1;
                    command_failed = true;
                }
            }
        }

        let status = if summary.failed == 0 {
            bex_engine::ProcessStatus::Success
        } else {
            bex_engine::ProcessStatus::Error
        };
        let unhandled_spawn_failure_count = finish_engine(&run_ctx, reporter, status);
        if unhandled_spawn_failure_count != 0 {
            summary.failed += unhandled_spawn_failure_count;
            summary.total += unhandled_spawn_failure_count;
            command_failed = true;
            summary.outcome = "fail".to_owned();
        }
        Ok(finalize_test_report(
            summary,
            command_failed,
            &priorities,
            report,
        ))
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

        let profile_args = if let Some(name) = selected_name {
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
            })?
        } else {
            None
        };

        let assumptions = manifest
            .as_ref()
            .map(|m| &m.test.incremental)
            .map_or_else(
                || Ok(baml_test_impact::Assumptions::default()),
                |facts| {
                    baml_test_impact::Assumptions::new(
                        facts.assume_isolated_globals,
                        &facts.ignore_effects,
                    )
                },
            )
            .map_err(|e| {
                anyhow!(
                    "{}: invalid [test.incremental].ignore_effects: {e}",
                    project_root.join("baml.toml").display()
                )
            })?;

        let mut output = crate::output::OutputArgs::default();
        if let Some(profile) = &profile_args {
            profile.output.apply_to(&mut output);
        }
        self.cli_output.apply_to(&mut output);

        // Without `--all`, run only what the changes since `--since` (else
        // `HEAD`) can affect, failing fast; without a revision to compare
        // with, as with `--all`, run everything. Tests named on the command
        // line run whether or not they are affected.
        let all = self.all || profile_args.as_ref().is_some_and(|p| p.test.all);
        let chosen_since = self
            .since
            .clone()
            .or_else(|| profile_args.as_ref().and_then(|p| p.test.since.clone()));
        let since_explicit = chosen_since.is_some();
        let since = chosen_since.or_else(|| {
            (!all && crate::since::head_exists(project_root)).then(|| "HEAD".to_string())
        });
        let narrow = !all && since.is_some() && self.include.is_empty();
        let explicit_fail_fast = self
            .fail_fast
            .or_else(|| profile_args.as_ref().and_then(|p| p.test.fail_fast));
        let fail_fast = explicit_fail_fast.unwrap_or(if !all && since.is_some() {
            FailFast::Tiered
        } else {
            FailFast::Off
        });

        let native = self.native || profile_args.as_ref().is_some_and(|p| p.test.native);
        let recipe = self
            .recipe
            .or_else(|| profile_args.as_ref().and_then(|p| p.test.recipe));
        if native && recipe.is_some() {
            crate::usage_bail!("`--native` and `--recipe` are mutually exclusive.");
        }
        let native_flags = crate::pack_command::NativeBuildFlags {
            rust: profile_args
                .as_ref()
                .map_or(self.native_flags.rust, |profile| {
                    self.native_flags.rust.or(profile.test.native_flags.rust)
                }),
            runtime_lib: self.native_flags.runtime_lib.clone(),
            std_lib_dir: self.native_flags.std_lib_dir.clone(),
        };
        native_flags.validate(native || recipe.is_some())?;

        let invocation = TestInvocation {
            package: None,
            native,
            recipe,
            native_flags,
            opt: self
                .opt
                .or_else(|| profile_args.as_ref().and_then(|p| p.test.opt)),
            no_cache: self.no_cache || profile_args.as_ref().is_some_and(|p| p.test.no_cache),
            // Boolean flags compose naturally. Future value-taking scalar test
            // options should use clap value-source tracking so an explicit CLI
            // value overrides the profile value.
            list: self.list || profile_args.as_ref().is_some_and(|p| p.test.list),
            why: self.why || profile_args.as_ref().is_some_and(|p| p.test.why),
            since,
            since_explicit,
            narrow,
            fail_fast,
            fail_fast_explicit: explicit_fail_fast.is_some(),
            fail_fast_ratio: self
                .fail_fast_ratio
                .or_else(|| profile_args.as_ref().and_then(|p| p.test.fail_fast_ratio))
                .unwrap_or(0.5),
            assumptions,
            no_prioritization: self.no_prioritization
                || profile_args
                    .as_ref()
                    .is_some_and(|p| p.test.no_prioritization),
            profile_include: profile_args
                .as_ref()
                .map(|p| p.test.include.clone())
                .unwrap_or_default(),
            profile_exclude: profile_args
                .as_ref()
                .map(|p| p.test.exclude.clone())
                .unwrap_or_default(),
            cli_include: self.include.clone(),
            cli_exclude: self.exclude.clone(),
            output,
            logs: self
                .cli_log
                .or_else(|| profile_args.as_ref().and_then(|p| p.logs))
                .unwrap_or(self.log),
        };
        validate_selectors(
            invocation
                .profile_include
                .iter()
                .chain(&invocation.profile_exclude)
                .chain(&invocation.cli_include)
                .chain(&invocation.cli_exclude),
        )?;
        Ok(invocation)
    }

    fn parse_profile_args(name: &str, tokens: &[String]) -> Result<Option<ParsedProfileArgs>> {
        for token in tokens {
            let bootstrap = matches!(
                token.as_str(),
                "--profile"
                    | "--no-profile"
                    | "--project-dir"
                    | "--package"
                    | "--workspace"
                    | "--features"
                    | "--output-format"
                    | "--help"
                    | "-h"
            ) || token.starts_with("--profile=")
                || token.starts_with("--project-dir=")
                || token.starts_with("--package=")
                || (token.starts_with("-p") && !token.starts_with("--"))
                || token.starts_with("--features=")
                || token.starts_with("--output-format=");
            if bootstrap {
                anyhow::bail!(
                    "invalid argument `{token}` in test profile `{name}`: profile args cannot contain --profile, --no-profile, --project-dir, --package, --workspace, --features, --output-format, or --help"
                );
            }
        }
        if tokens.is_empty() {
            return Ok(None);
        }
        // Parse with the real top-level command grammar so options shown by
        // `baml test --help` are validated the same way in a profile.
        let command = crate::commands::RuntimeCli::command();
        let matches = command
            .try_get_matches_from(
                ["baml", "test"]
                    .into_iter()
                    .chain(tokens.iter().map(String::as_str)),
            )
            .map_err(|e| anyhow!("invalid args in test profile `{name}`: {e}"))?;
        let logs_is_explicit = matches
            .subcommand_matches("test")
            .and_then(|matches| matches.value_source("log"))
            == Some(clap::parser::ValueSource::CommandLine);
        let parsed = crate::commands::RuntimeCli::from_arg_matches(&matches)
            .map_err(|e| anyhow!("invalid args in test profile `{name}`: {e}"))?;
        let output = TestOutputOverrides::from_profile_matches(&matches, parsed.output);
        let crate::commands::Commands::Test(test) = parsed.command else {
            unreachable!("synthetic profile argv always selects the test command")
        };
        Ok(Some(ParsedProfileArgs {
            logs: logs_is_explicit.then_some(test.log),
            test,
            output,
        }))
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn execute_native(
        &self,
        mut session: ProjectSession,
        invocation: TestInvocation,
        mut selected_impact: Option<baml_test_impact::SelectedTests>,
        mut fail_fast: FailFast,
        tier2_guards: Vec<crate::rust::impact::DiscoveryInputGuard>,
        ranking: Option<std::thread::JoinHandle<Result<Vec<(String, f64)>>>>,
        reporter: &Reporter,
        report: &mut TestReport,
    ) -> Result<ExitCode> {
        let priorities = join_priorities(ranking, reporter);

        let max_concurrency = resolved_max_concurrency(self.max_concurrency);
        let test_timeout_ms = resolved_test_timeout_ms(self.test_timeout);
        let opt_level = invocation.opt.map_or(
            if invocation.recipe.is_some() {
                crate::project_session::CLI_OPT_LEVEL
            } else {
                // Default native tests to O0 for the fastest edit -> test loop.
                baml_bcu::mir::OptLevel::Zero
            },
            TestOptLevel::to_mir_opt_level,
        );

        // 1b. Check compiler-stamped BEP-91 pure-test cache BEFORE synthesizing
        //     the driver or lowering MIR / running Cranelift.
        if selected_impact.is_some() && !tier2_guards_fresh(&tier2_guards) {
            selected_impact = None;
            replace_why_with_stale_fallback(&mut report.why);
            if !invocation.fail_fast_explicit {
                fail_fast = FailFast::Off;
            }
            reporter.warning(STALE_TIER2_FALLBACK_WARNING);
        }
        let mut cache_slot = if !invocation.list
            && invocation.recipe.is_none()
            && !invocation.no_cache
            && !crate::test_cache::env_disables_cache()
            && crate::test_cache::is_package_pure(&session.db, session.package)
        {
            let target_triple = crate::native_link::host_target_triple();
            if crate::test_cache::native_lib_overrides_valid(
                invocation.native_flags.runtime_lib.as_deref(),
                invocation.native_flags.std_lib_dir.as_deref(),
                &target_triple,
            ) {
                let retain_ref = selected_impact
                    .as_ref()
                    .map(|s| (s.sites.as_slice(), &s.nested_only, s.known.as_deref()));
                if let Some(key) = crate::test_cache::compute_cache_key(
                    &session.db,
                    session.package,
                    &crate::test_cache::CacheKeyInputs {
                        target_triple: &target_triple,
                        opt_level,
                        runtime_lib: invocation.native_flags.runtime_lib.as_deref(),
                        std_lib_dir: invocation.native_flags.std_lib_dir.as_deref(),
                        profile_include: &invocation.profile_include,
                        profile_exclude: &invocation.profile_exclude,
                        cli_include: &invocation.cli_include,
                        cli_exclude: &invocation.cli_exclude,
                        retain_sites: retain_ref,
                        priorities: &priorities,
                        max_concurrency,
                        fail_fast: fail_fast.as_str(),
                        fail_fast_ratio: invocation.fail_fast_ratio,
                        test_timeout_ms,
                    },
                ) {
                    let dir = crate::test_cache::cache_dir(session.root());
                    if let Some(mut cached) = crate::test_cache::read_cached_report(&dir, &key) {
                        cached.priorities.clear();
                        cached.passed_ms.clear();
                        cached.failed_ms.clear();
                        cached.tolerated_ms.clear();
                        let mut summary = TestSummary::default();
                        let command_failed = consume_flat_report(cached, report, &mut summary);
                        return Ok(finalize_test_report(
                            summary,
                            command_failed,
                            &priorities,
                            report,
                        ));
                    }
                    Some((dir, key))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        // 2-4. Synthesize, compile, and build the test runner, re-verifying
        //      Tier 2 discovery input guards BOTH before driver synthesis and
        //      immediately after compilation finishes so any Rust source or
        //      manifest edit made before or during the build falls back to
        //      running every test rather than executing a stale pruned driver.
        let framing = NativeTestFraming::fresh();
        let driver_fn_name = synthetic_test_driver_fn_name(&session.resolved.package.files);
        let occupied: Vec<PathBuf> = session
            .resolved
            .package
            .files
            .iter()
            .map(|(p, _)| p.clone())
            .collect();
        let driver_path = synthetic_test_driver_path(session.root(), &occupied);
        let (mut child, _temp_guard, exe_display) = loop {
            if selected_impact.is_some() && !tier2_guards_fresh(&tier2_guards) {
                selected_impact = None;
                cache_slot = None;
                replace_why_with_stale_fallback(&mut report.why);
                if !invocation.fail_fast_explicit {
                    fail_fast = FailFast::Off;
                }
                reporter.warning(STALE_TIER2_FALLBACK_WARNING);
            }
            let driver_source = render_native_test_driver(
                &driver_fn_name,
                &framing,
                &invocation,
                selected_impact
                    .as_ref()
                    .map(|s| (s.sites.as_slice(), &s.nested_only, s.known.as_deref())),
                &priorities,
                max_concurrency,
                test_timeout_ms,
                fail_fast,
            );
            session
                .db
                .add_test_driver(session.package, &driver_path, &driver_source)?;

            // 3. Re-check with synthetic driver and lower to linked MIR.
            reporter.spin("Checking", "BAML sources");
            let mut linked = {
                let diagnostics = baml_db::ProjectDiagnostics::collect(&session.db);
                let world = match baml_db::CheckedWorld::check(&diagnostics, session.package) {
                    Ok(world) => world,
                    Err(refused) => {
                        let rendered = crate::check_command::render_project_diagnostics(
                            &session.db,
                            refused.errors(),
                        );
                        eprintln!("{rendered}");
                        return Ok(ExitCode::Failure);
                    }
                };
                world
                    .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
                    .map_err(|e| anyhow!("compilation failed: {e}"))?
            };

            let callables = crate::pack_command::collect_native_callables(&linked);
            let driver_target =
                crate::pack_command::find_native_callable(&callables, &driver_fn_name)?
                    .ok_or_else(|| {
                        anyhow!("synthetic native test driver `{driver_fn_name}` not found")
                    })?;

            // 4. Build native test runner executable into a tempdir (Dev profile).
            let roots = baml_cranelift::CompileRoots {
                funcs: vec![driver_target.func_id],
                types: Vec::new(),
                globals: Vec::new(),
            };
            crate::native_build::optimize_for_roots(&mut linked, &roots, opt_level);
            let pack_mode = baml_cranelift::PackMode::Single {
                func: driver_target.func_id,
                display_name: driver_target.display_name.clone(),
            };
            // 4-5. Build and run child test runner (native binary or recipe runtime).
            enum BuiltRunner {
                NodeWasm(crate::wasm_build::TempWasmRun),
                CloudflareWorkers(crate::recipe::TempWorkersRun),
                Native(crate::pack_command::TempNativeExe),
            }
            let built_runner = match invocation.recipe {
                Some(crate::recipe::Recipe::NodeWasm) => {
                    BuiltRunner::NodeWasm(crate::wasm_build::compile_temp_wasm_runner(
                        "baml-test-node-wasm-",
                        "baml_test_node_wasm",
                        &session.db,
                        session.package,
                        &linked,
                        &roots,
                        &pack_mode,
                        &invocation.native_flags,
                        &crate::wasm_build::TempWasmRunOptions {
                            opt_level: Some(opt_level),
                            ..Default::default()
                        },
                        reporter,
                    )?)
                }
                Some(crate::recipe::Recipe::CloudflareWorkers) => BuiltRunner::CloudflareWorkers(
                    crate::recipe::compile_temp_cloudflare_workers_runner(
                        "baml-test-cf-worker-",
                        &session.db,
                        session.package,
                        &linked,
                        &roots,
                        &driver_target.display_name,
                        &serde_json::json!({}),
                        None,
                        false,
                        Some(opt_level),
                        &invocation.native_flags,
                        reporter,
                    )?,
                ),
                None => BuiltRunner::Native(crate::pack_command::compile_temp_native_exe(
                    "baml-test-native-",
                    "baml_test_native",
                    &session.db,
                    session.package,
                    &linked,
                    &roots,
                    &pack_mode,
                    &invocation.native_flags,
                    opt_level,
                    reporter,
                )?),
            };
            // Re-verify Tier 2 discovery guards AFTER compiling the test binary:
            // if any Rust source, manifest profile, or watched file changed while
            // rendering or compiling the pruned driver, discard it and rebuild
            // once with every test selected.
            if selected_impact.is_some() && !tier2_guards_fresh(&tier2_guards) {
                selected_impact = None;
                cache_slot = None;
                replace_why_with_stale_fallback(&mut report.why);
                if !invocation.fail_fast_explicit {
                    fail_fast = FailFast::Off;
                }
                reporter
                    .warning("Rust inputs changed after discovery; rebuilding to run every test");
                continue;
            }
            break match built_runner {
                BuiltRunner::NodeWasm(runner) => {
                    reporter.spin(
                        if invocation.list {
                            "Discovering"
                        } else {
                            "Running"
                        },
                        "tests (node-wasm)",
                    );
                    let display = runner.entry_mjs.display().to_string();
                    let child = std::process::Command::new("node")
                        .arg(&runner.entry_mjs)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::inherit())
                        .spawn()
                        .with_context(|| {
                            format!("failed to execute node-wasm test runner {display}")
                        })?;
                    (child, Box::new(runner) as Box<dyn std::any::Any>, display)
                }
                BuiltRunner::CloudflareWorkers(runner) => {
                    reporter.spin(
                        if invocation.list {
                            "Discovering"
                        } else {
                            "Running"
                        },
                        "tests (cloudflare-workers)",
                    );
                    let display = runner.runner_mjs.display().to_string();
                    let child = std::process::Command::new("node")
                        .args(["--experimental-vm-modules", "--no-warnings"])
                        .arg(&runner.runner_mjs)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::inherit())
                        .spawn()
                        .with_context(|| {
                            format!("failed to execute cloudflare-workers test runner {display}")
                        })?;
                    (child, Box::new(runner) as Box<dyn std::any::Any>, display)
                }
                BuiltRunner::Native(exe) => {
                    reporter.spin(
                        if invocation.list {
                            "Discovering"
                        } else {
                            "Running"
                        },
                        "tests",
                    );
                    let display = exe.path.display().to_string();
                    let child = std::process::Command::new(&exe.path)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::inherit())
                        .spawn()
                        .with_context(|| {
                            format!("failed to execute native test binary {display}")
                        })?;
                    (child, Box::new(exe) as Box<dyn std::any::Any>, display)
                }
            };
        };
        let stdout = child.stdout.take().expect("piped test stdout");
        let mut reader = std::io::BufReader::new(stdout);
        let read_res = framing.read_payload_from(&mut reader);
        drop(reader);
        let status = child
            .wait()
            .with_context(|| format!("failed waiting for test runner {exe_display}"))?;
        drop(_temp_guard);
        let framed = read_res.with_context(|| {
            format!("failed to read output from native test binary {exe_display}")
        })?;

        let Some(payload) = framed else {
            let reason = if status.success() {
                "native test runner exited without emitting a test report".to_string()
            } else {
                format!(
                    "native test runner crashed or exited abnormally ({status}) without emitting a test report"
                )
            };
            crate::reporter::print_error(&reason);
            record_runner_crash(report, reason);
            return Ok(ExitCode::Failure);
        };

        if !status.success() {
            let reason =
                format!("native test runner exited with status {status} after emitting output");
            crate::reporter::print_error(&reason);
            record_runner_crash(report, reason);
            return Ok(ExitCode::Failure);
        }

        if invocation.list {
            let tests = parse_native_list_payload(&payload, &framing)?;
            let status = list_tests(tests, report);
            attach_priorities(report, &priorities);
            return Ok(status);
        }

        let flat = parse_native_flat_report_payload(&payload, &framing)?;
        let cache_copy = (cache_slot.is_some() && flat.failed == 0).then(|| flat.clone());
        let mut summary = TestSummary::default();
        let command_failed = consume_flat_report(flat, report, &mut summary);
        if !command_failed && let (Some((dir, key)), Some(cached_flat)) = (cache_slot, cache_copy) {
            crate::test_cache::write_cached_report(&dir, &key, &cached_flat);
        }
        Ok(finalize_test_report(
            summary,
            command_failed,
            &priorities,
            report,
        ))
    }

    /// Unified single-binary host-native test execution for multi-package
    /// workspace runs (`baml test --native --workspace` / `-p a -p b`).
    ///
    /// Opens all selected packages in ONE [`baml_db::ProjectDatabase`], serves
    /// BEP-91 pure-test cache hits before any compilation, and compiles all
    /// remaining uncached packages into ONE native test binary (falling back to
    /// isolated per-package drivers only for packages that directly inspect
    /// `reflect.Package.root()`/`current()` or `testing.registry()`).
    #[allow(clippy::too_many_lines)]
    fn execute_native_workspace(
        &self,
        workspace_root: Option<&Path>,
        runs: Vec<(Selected, TestInvocation)>,
        reporter: &Reporter,
        report: &mut TestReport,
    ) -> Result<ExitCode> {
        enum Slot {
            LoadError {
                selected: Selected,
                invocation: Box<TestInvocation>,
                error: anyhow::Error,
            },
            Empty {
                path: String,
                selected: Selected,
                invocation: Box<TestInvocation>,
            },
            Resolved {
                selected: Selected,
                invocation: Box<TestInvocation>,
                resolved_idx: usize,
            },
        }

        enum PkgResult {
            Empty(String),
            Done {
                name: String,
                label: Option<String>,
                immediate: bool,
                list: bool,
                exit: ExitCode,
                part: TestReport,
            },
            CompileFailed {
                name: String,
                immediate: bool,
                list: bool,
                resolved_idx: usize,
            },
            Batched {
                name: String,
                label: Option<String>,
                immediate: bool,
                batch_idx: usize,
            },
            Isolated {
                selected: Selected,
                invocation: Box<TestInvocation>,
                precomputed: Option<Box<PrecomputedImpact>>,
            },
            SkippedByImmediate,
        }

        struct BatchedPkg {
            selected: Selected,
            root: baml_db::SourceRoot,
            resolved_idx: usize,
            invocation: TestInvocation,
            fail_fast: FailFast,
            selected_impact: Option<baml_test_impact::SelectedTests>,
            tier2_guards: Vec<crate::rust::impact::DiscoveryInputGuard>,
            priorities: Vec<(String, f64)>,
            why: Vec<WhyPackage>,
            is_pure: bool,
            cache_slot: Option<(PathBuf, String)>,
            framing: NativeTestFraming,
            driver_fn_name: String,
            edge_name: String,
        }

        let max_concurrency = resolved_max_concurrency(self.max_concurrency);
        let test_timeout_ms = resolved_test_timeout_ms(self.test_timeout);
        let opt_level = runs.first().and_then(|(_, inv)| inv.opt).map_or(
            baml_bcu::mir::OptLevel::Zero,
            TestOptLevel::to_mir_opt_level,
        );
        let native_flags = runs
            .first()
            .map(|(_, inv)| inv.native_flags.clone())
            .unwrap_or_default();

        let target_triple = crate::native_link::host_target_triple();
        let lib_overrides_valid = crate::test_cache::native_lib_overrides_valid(
            native_flags.runtime_lib.as_deref(),
            native_flags.std_lib_dir.as_deref(),
            &target_triple,
        );
        let env_no_cache = crate::test_cache::env_disables_cache();

        let mut status = ExitCode::Success;
        let mut listed = false;
        let mut empty = Vec::new();
        let mut unfinished = Vec::new();
        let mut refused_rendered: Vec<String> = Vec::new();
        let mut remaining_runs: Vec<(Selected, TestInvocation, bool)> = runs
            .into_iter()
            .map(|(selected, invocation)| (selected, invocation, false))
            .collect();

        'waves: while !remaining_runs.is_empty() {
            // Bound speculative resolution to the first package previously hinted
            // to break the wave (impure, non-short-circuiting) so N consecutive
            // impure packages resolve in O(N) total work instead of O(N^2).
            // Hints are strictly non-semantic: every wave still re-resolves its
            // slice fresh from disk and detects any newly impure package.
            let wave_len = remaining_runs
                .iter()
                .position(|(_, _, hint_break)| *hint_break)
                .map_or(remaining_runs.len(), |idx| idx + 1);
            let tail_runs = remaining_runs.split_off(wave_len);

            // 1. Resolve this wave's packages once.
            let mut slots = Vec::with_capacity(remaining_runs.len());
            let mut resolved_projects: Vec<ResolvedProject> = Vec::new();
            for (selected, invocation, _) in remaining_runs {
                match resolve_package(&selected) {
                    Ok(resolved) => {
                        let is_empty = resolved.package.files.is_empty()
                            && resolved.dependencies.iter().all(|dep| dep.files.is_empty());
                        if is_empty {
                            slots.push(Slot::Empty {
                                path: resolved.package.root.display().to_string(),
                                selected,
                                invocation: Box::new(invocation),
                            });
                        } else {
                            let resolved_idx = resolved_projects.len();
                            resolved_projects.push(resolved);
                            slots.push(Slot::Resolved {
                                selected,
                                invocation: Box::new(invocation),
                                resolved_idx,
                            });
                        }
                    }
                    Err(error) => {
                        slots.push(Slot::LoadError {
                            selected,
                            invocation: Box::new(invocation),
                            error,
                        });
                    }
                }
            }

            // 2. Build ONE shared Salsa database and collect diagnostics ONCE for this wave.
            let mut shared_db = if resolved_projects.is_empty() {
                None
            } else {
                Some(build_db_from_packages(&resolved_projects)?)
            };

            let mut refused_errors: Vec<Vec<baml_db::baml_compiler_diagnostics::Diagnostic>> =
                vec![Vec::new(); resolved_projects.len()];
            let mut valid_worlds: Vec<bool> = vec![false; resolved_projects.len()];
            let mut has_throwing_init: Vec<bool> = vec![false; resolved_projects.len()];
            if let Some((db, roots)) = &shared_db {
                let diagnostics = baml_db::ProjectDiagnostics::collect(db);
                for (idx, &root) in roots.iter().enumerate() {
                    match baml_db::CheckedWorld::check(&diagnostics, root) {
                        Ok(_) => {
                            valid_worlds[idx] = true;
                            let world_file_ids: std::collections::HashSet<_> =
                                baml_db::baml_compiler2_hir::package::world_files(db, root)
                                    .iter()
                                    .map(|f| f.file_id(db))
                                    .collect();
                            has_throwing_init[idx] = diagnostics.iter().any(|d| {
                                d.id
                                    == baml_db::baml_compiler_diagnostics::DiagnosticId::InitThrowNotHandled
                                    && d.primary_span()
                                        .is_none_or(|span| world_file_ids.contains(&span.file_id))
                            });
                        }
                        Err(refused) => {
                            refused_errors[idx] = refused.errors().to_vec();
                        }
                    }
                }
            }

            // 3. Run ONE shared workspace impact analysis across this wave's valid
            //    packages (deferring summary emission until wave boundaries are
            //    fixed so deferred packages are never printed twice).
            //
            //    Allow Tier 2 speculative Cargo builds for slot 0 and for any
            //    subsequent slot preceded only by valid, pure, non-`Immediate`
            //    packages (which cannot fail-fast or mutate files before this
            //    slot's turn).
            let mut tier2_planned: std::collections::HashSet<usize> =
                std::collections::HashSet::new();
            let mut computed_plan = if let Some((db, roots)) = &shared_db {
                let mut plan_items: Vec<WorkspacePlanInput<'_>> = Vec::new();
                let mut can_run_tier2_ahead = true;
                for slot in &slots {
                    match slot {
                        Slot::Empty { .. } => {}
                        Slot::LoadError { invocation, .. } => {
                            can_run_tier2_ahead = false;
                            if invocation.fail_fast == FailFast::Immediate {
                                break;
                            }
                        }
                        Slot::Resolved {
                            selected,
                            invocation,
                            resolved_idx,
                        } => {
                            if !valid_worlds[*resolved_idx] {
                                can_run_tier2_ahead = false;
                                if invocation.fail_fast == FailFast::Immediate {
                                    break;
                                }
                                continue;
                            }
                            let allow_tier2_build = can_run_tier2_ahead;
                            if allow_tier2_build {
                                tier2_planned.insert(*resolved_idx);
                            }
                            plan_items.push(WorkspacePlanInput {
                                resolved_idx: *resolved_idx,
                                root: roots[*resolved_idx],
                                name: &selected.name,
                                resolved: &resolved_projects[*resolved_idx],
                                invocation,
                                allow_tier2_build,
                            });
                            if invocation.fail_fast == FailFast::Immediate
                                || !crate::test_cache::is_package_pure(db, roots[*resolved_idx])
                            {
                                can_run_tier2_ahead = false;
                            }
                        }
                    }
                }
                match compute_workspace_impacts(db, &plan_items) {
                    Ok(planned) => planned,
                    Err(e) => {
                        crate::reporter::print_anyhow_error(&e);
                        return Ok(ExitCode::Failure);
                    }
                }
            } else {
                ComputedWorkspacePlan::default()
            };

            let mut pkg_results: Vec<PkgResult> = Vec::with_capacity(slots.len());
            let mut batched: Vec<BatchedPkg> = Vec::new();
            let mut stopped_early = false;
            let mut seen_impure_executor = false;
            let mut tier2_blocked_by_earlier = false;
            let mut next_wave_runs: Vec<(Selected, TestInvocation, bool)> = Vec::new();
            let mut planned_in_wave: std::collections::HashSet<usize> =
                std::collections::HashSet::new();

            for slot in slots {
                if stopped_early {
                    pkg_results.push(PkgResult::SkippedByImmediate);
                    continue;
                }
                // Once an earlier impure package may write files on disk (during
                // test execution OR impure `--list` collector evaluation), defer
                // all remaining packages to the next wave so they are reopened
                // fresh from disk TOGETHER in ONE shared Salsa DB instead of one
                // DB per package, and without printing duplicate summaries.
                if seen_impure_executor {
                    let (selected, invocation, hint_wave_break) = match slot {
                        Slot::Empty {
                            selected,
                            invocation,
                            ..
                        }
                        | Slot::LoadError {
                            selected,
                            invocation,
                            ..
                        } => (selected, *invocation, false),
                        Slot::Resolved {
                            selected,
                            invocation,
                            resolved_idx,
                        } => {
                            let hint_break = if valid_worlds[resolved_idx]
                                && let Some((db, roots)) = &shared_db
                            {
                                let is_pure =
                                    crate::test_cache::is_package_pure(db, roots[resolved_idx]);
                                let facts = computed_plan.static_facts.get(&resolved_idx).copied();
                                let may_mutate = if invocation.list {
                                    !is_pure && facts.is_none_or(|f| f.has_impure_discovery)
                                } else {
                                    !is_pure
                                };
                                let short_circuits = facts.is_some_and(|f| {
                                    lib_overrides_valid
                                        && can_short_circuit_package(
                                            has_throwing_init[resolved_idx],
                                            f,
                                            computed_plan
                                                .precomputed
                                                .get(&resolved_idx)
                                                .and_then(|p| p.selected.as_ref()),
                                        )
                                });
                                !short_circuits && may_mutate
                            } else {
                                false
                            };
                            (selected, *invocation, hint_break)
                        }
                    };
                    next_wave_runs.push((selected, invocation, hint_wave_break));
                    continue;
                }
                match slot {
                    Slot::Empty { path, .. } => pkg_results.push(PkgResult::Empty(path)),
                    Slot::LoadError {
                        selected,
                        invocation,
                        error,
                    } => {
                        let immediate = invocation.fail_fast == FailFast::Immediate;
                        let list = invocation.list;
                        tier2_blocked_by_earlier = true;
                        crate::reporter::print_anyhow_error(&error);
                        pkg_results.push(PkgResult::Done {
                            name: selected.name.clone(),
                            label: None,
                            immediate,
                            list,
                            exit: ExitCode::Failure,
                            part: TestReport::default(),
                        });
                        if immediate {
                            stopped_early = true;
                        }
                    }
                    Slot::Resolved {
                        selected,
                        invocation,
                        resolved_idx,
                    } => {
                        let name = selected.name.clone();
                        let label = invocation.package.clone();
                        let immediate = invocation.fail_fast == FailFast::Immediate;
                        let list = invocation.list;
                        if !valid_worlds[resolved_idx] {
                            tier2_blocked_by_earlier = true;
                            pkg_results.push(PkgResult::CompileFailed {
                                name,
                                immediate,
                                list,
                                resolved_idx,
                            });
                            if immediate {
                                stopped_early = true;
                            }
                            continue;
                        }

                        planned_in_wave.insert(resolved_idx);

                        if let Some(err) = computed_plan.errors.remove(&resolved_idx) {
                            tier2_blocked_by_earlier = true;
                            crate::reporter::print_anyhow_error(&err);
                            pkg_results.push(PkgResult::Done {
                                name,
                                label: None,
                                immediate,
                                list,
                                exit: ExitCode::Failure,
                                part: TestReport::default(),
                            });
                            if immediate {
                                stopped_early = true;
                            }
                            continue;
                        }

                        let (db, roots) = shared_db
                            .as_ref()
                            .expect("shared_db exists when resolved_projects is non-empty");
                        let root = roots[resolved_idx];
                        let resolved = &resolved_projects[resolved_idx];

                        let mut precomputed = computed_plan
                            .precomputed
                            .remove(&resolved_idx)
                            .unwrap_or(PrecomputedImpact {
                                selected: None,
                                fail_fast: invocation.fail_fast,
                                why: Vec::new(),
                                tier2_guards: Vec::new(),
                            });
                        let mut facts = computed_plan.static_facts.get(&resolved_idx).copied();

                        let is_pure = crate::test_cache::is_package_pure(db, root);

                        // If Tier 2 was deferred in upfront planning because an
                        // earlier slot was conservatively non-pure, but every
                        // earlier slot turned out to short-circuit or have pure
                        // discovery (so no earlier slot can fail-fast or mutate
                        // disk before this slot's turn), upgrade this slot with
                        // Tier 2 narrowing BEFORE short-circuiting or emitting
                        // the wave summary.
                        let has_selected_or_all = precomputed
                            .selected
                            .as_ref()
                            .is_none_or(|s| s.selected_count() > 0);
                        if !is_pure
                            && !tier2_planned.contains(&resolved_idx)
                            && !tier2_blocked_by_earlier
                            && has_selected_or_all
                            && invocation.since.is_some()
                            && invocation.narrow
                        {
                            let upgrade_item = WorkspacePlanInput {
                                resolved_idx,
                                root,
                                name: &selected.name,
                                resolved,
                                invocation: &invocation,
                                allow_tier2_build: true,
                            };
                            if let Ok(mut upgraded) = compute_workspace_impacts(db, &[upgrade_item])
                            {
                                if let Some(new_pre) = upgraded.precomputed.remove(&resolved_idx) {
                                    precomputed = new_pre;
                                }
                                if let Some(new_facts) =
                                    upgraded.static_facts.get(&resolved_idx).copied()
                                {
                                    facts = Some(new_facts);
                                }
                                computed_plan.replace_slot_summary(resolved_idx, upgraded);
                            }
                        }

                        let may_mutate_disk = if list {
                            !is_pure && facts.is_none_or(|f| f.has_impure_discovery)
                        } else {
                            !is_pure
                        };

                        // Re-verify Tier 2 discovery guards before short-circuiting.
                        precomputed.invalidate_if_stale(invocation.fail_fast_explicit, reporter);

                        // Safe short-circuit before cache/priorities/compile/link!
                        if let Some(facts) = facts
                            && lib_overrides_valid
                            && can_short_circuit_package(
                                has_throwing_init[resolved_idx],
                                facts,
                                precomputed.selected.as_ref(),
                            )
                        {
                            let part = TestReport {
                                tests: Vec::new(),
                                summary: (!list).then(TestSummary::no_tests_selected),
                                why: precomputed.why,
                            };
                            pkg_results.push(PkgResult::Done {
                                name,
                                label,
                                immediate,
                                list,
                                exit: ExitCode::Success,
                                part,
                            });
                            continue;
                        }

                        if immediate || may_mutate_disk {
                            tier2_blocked_by_earlier = true;
                        }

                        let can_use_cache = !list
                            && !invocation.no_cache
                            && !env_no_cache
                            && lib_overrides_valid
                            && is_pure;
                        let needs_isolated = has_throwing_init[resolved_idx]
                            || package_needs_isolated_native_runner(resolved);
                        if needs_isolated && !can_use_cache {
                            if may_mutate_disk {
                                seen_impure_executor = true;
                            }
                            pkg_results.push(PkgResult::Isolated {
                                selected,
                                invocation,
                                precomputed: Some(Box::new(precomputed)),
                            });
                            continue;
                        }

                        let ranking = match &invocation.since {
                            Some(rev) if !invocation.no_prioritization => {
                                Some(spawn_change_priorities_for_root(
                                    db,
                                    root,
                                    &resolved.package.root,
                                    rev,
                                ))
                            }
                            _ => None,
                        };
                        let priorities = join_priorities(ranking, reporter);
                        precomputed.invalidate_if_stale(invocation.fail_fast_explicit, reporter);
                        let fail_fast = precomputed.fail_fast;
                        let pkg_why = precomputed.why;
                        let selected_impact = precomputed.selected;
                        let tier2_guards = precomputed.tier2_guards;

                        let cache_slot = if can_use_cache {
                            let retain_ref = selected_impact
                                .as_ref()
                                .map(|s| (s.sites.as_slice(), &s.nested_only, s.known.as_deref()));
                            if let Some(key) = crate::test_cache::compute_cache_key(
                                db,
                                root,
                                &crate::test_cache::CacheKeyInputs {
                                    target_triple: &target_triple,
                                    opt_level,
                                    runtime_lib: native_flags.runtime_lib.as_deref(),
                                    std_lib_dir: native_flags.std_lib_dir.as_deref(),
                                    profile_include: &invocation.profile_include,
                                    profile_exclude: &invocation.profile_exclude,
                                    cli_include: &invocation.cli_include,
                                    cli_exclude: &invocation.cli_exclude,
                                    retain_sites: retain_ref,
                                    priorities: &priorities,
                                    max_concurrency,
                                    fail_fast: fail_fast.as_str(),
                                    fail_fast_ratio: invocation.fail_fast_ratio,
                                    test_timeout_ms,
                                },
                            ) {
                                let dir = crate::test_cache::cache_dir(&resolved.package.root);
                                if let Some(mut cached) =
                                    crate::test_cache::read_cached_report(&dir, &key)
                                {
                                    cached.priorities.clear();
                                    cached.passed_ms.clear();
                                    cached.failed_ms.clear();
                                    cached.tolerated_ms.clear();
                                    let mut part = TestReport {
                                        why: pkg_why,
                                        ..Default::default()
                                    };
                                    let mut summary = TestSummary::default();
                                    let command_failed =
                                        consume_flat_report(cached, &mut part, &mut summary);
                                    let exit = finalize_test_report(
                                        summary,
                                        command_failed,
                                        &priorities,
                                        &mut part,
                                    );
                                    pkg_results.push(PkgResult::Done {
                                        name,
                                        label,
                                        immediate,
                                        list,
                                        exit,
                                        part,
                                    });
                                    if immediate && exit != ExitCode::Success {
                                        stopped_early = true;
                                    }
                                    continue;
                                }
                                Some((dir, key))
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        if needs_isolated {
                            if may_mutate_disk {
                                seen_impure_executor = true;
                            }
                            pkg_results.push(PkgResult::Isolated {
                                selected,
                                invocation,
                                precomputed: Some(Box::new(PrecomputedImpact {
                                    selected: selected_impact,
                                    fail_fast,
                                    why: pkg_why,
                                    tier2_guards,
                                })),
                            });
                        } else {
                            if may_mutate_disk {
                                seen_impure_executor = true;
                            }
                            let batch_idx = batched.len();
                            let driver_fn_name =
                                synthetic_test_driver_fn_name(&resolved.package.files);
                            batched.push(BatchedPkg {
                                selected,
                                root,
                                resolved_idx,
                                invocation: *invocation,
                                fail_fast,
                                selected_impact,
                                tier2_guards,
                                priorities,
                                why: pkg_why,
                                is_pure,
                                cache_slot,
                                framing: NativeTestFraming::fresh(),
                                driver_fn_name,
                                edge_name: format!("__baml_ws_pkg_{batch_idx}"),
                            });
                            pkg_results.push(PkgResult::Batched {
                                name,
                                label,
                                immediate,
                                batch_idx,
                            });
                        }
                    }
                }
            }

            // Emit ONE deduplicated summary for ONLY the packages in this wave.
            computed_plan.emit_summary(&planned_in_wave, reporter);

            // 4. Execute and merge this wave's packages in exact selection order.
            let mut reached_refused_errors: Vec<baml_db::baml_compiler_diagnostics::Diagnostic> =
                Vec::new();
            let mut shared_db_poisoned = false;
            let mut stopped_by_immediate = false;
            let mut occupied_harness_roots: Vec<PathBuf> = resolved_projects
                .iter()
                .flat_map(|proj| {
                    std::iter::once(proj.package.root.clone())
                        .chain(proj.dependencies.iter().map(|d| d.root.clone()))
                })
                .collect();

            let mut iter = pkg_results.into_iter().peekable();
            'merge: while let Some(entry) = iter.next() {
                match entry {
                    PkgResult::Empty(path) => empty.push(path),
                    PkgResult::SkippedByImmediate => {
                        stopped_by_immediate = true;
                        break;
                    }
                    PkgResult::CompileFailed {
                        name,
                        immediate,
                        list,
                        resolved_idx,
                    } => {
                        listed |= list;
                        for diag in &refused_errors[resolved_idx] {
                            if !reached_refused_errors.contains(diag) {
                                reached_refused_errors.push(diag.clone());
                            }
                        }
                        let mut part = TestReport::default();
                        unfinished.push(format!("`{name}`"));
                        if !listed {
                            part.summary = Some(TestSummary::could_not_run(&name));
                        }
                        if status == ExitCode::Success {
                            status = ExitCode::Failure;
                        }
                        report.merge(part);
                        if immediate {
                            if let Some(summary) = &mut report.summary
                                && (iter.peek().is_some()
                                    || !next_wave_runs.is_empty()
                                    || !tail_runs.is_empty())
                            {
                                summary.skipped_unknown = true;
                            }
                            stopped_by_immediate = true;
                            break;
                        }
                    }
                    PkgResult::Done {
                        name,
                        label,
                        immediate,
                        list,
                        exit,
                        mut part,
                    } => {
                        listed |= list;
                        if exit != ExitCode::Success {
                            if part.summary.is_none() {
                                unfinished.push(format!("`{name}`"));
                                if !listed {
                                    part.summary = Some(TestSummary::could_not_run(&name));
                                }
                            }
                            if status == ExitCode::Success {
                                status = exit;
                            }
                        }
                        for test in &mut part.tests {
                            test.package.clone_from(&label);
                        }
                        report.merge(part);
                        if immediate && exit != ExitCode::Success {
                            if let Some(summary) = &mut report.summary
                                && (iter.peek().is_some()
                                    || !next_wave_runs.is_empty()
                                    || !tail_runs.is_empty())
                            {
                                summary.skipped_unknown = true;
                            }
                            stopped_by_immediate = true;
                            break;
                        }
                    }
                    PkgResult::Batched {
                        name,
                        label,
                        immediate,
                        batch_idx,
                    } => {
                        let mut run = vec![(name, label, immediate, batch_idx)];
                        while matches!(iter.peek(), Some(PkgResult::Batched { .. })) {
                            if let Some(PkgResult::Batched {
                                name,
                                label,
                                immediate,
                                batch_idx,
                            }) = iter.next()
                            {
                                run.push((name, label, immediate, batch_idx));
                            }
                        }

                        // Re-verify Tier 2 discovery input guards for this batch right
                        // before driver rendering (after any earlier isolated packages
                        // have finished executing) so an earlier package mutating a
                        // later package's Rust source falls back to running every test.
                        for (_, _, _, bi) in &run {
                            let item = &mut batched[*bi];
                            if item.selected_impact.is_some()
                                && !tier2_guards_fresh(&item.tier2_guards)
                            {
                                item.selected_impact = None;
                                item.cache_slot = None;
                                replace_why_with_stale_fallback(&mut item.why);
                                if !item.invocation.fail_fast_explicit {
                                    item.fail_fast = FailFast::Off;
                                }
                                reporter.warning(STALE_TIER2_FALLBACK_WARNING);
                            }
                        }

                        // Try ONE unified binary for this contiguous batch of >= 2 packages.
                        type BatchedOutcome = Option<(ExitCode, TestReport)>;
                        let mut unified_outputs: Option<Vec<BatchedOutcome>> = None;
                        if run.len() >= 2
                            && !shared_db_poisoned
                            && let Some((db, _)) = shared_db.as_mut()
                        {
                            let batch_all_pure =
                                run.iter().all(|(_, _, _, bi)| batched[*bi].is_pure);
                            let no_immediate = run.iter().all(|(_, _, _, bi)| {
                                batched[*bi].invocation.fail_fast != FailFast::Immediate
                            });
                            let any_cached = run
                                .iter()
                                .any(|(_, _, _, bi)| batched[*bi].cache_slot.is_some());
                            let total_conc = usize::try_from(max_concurrency).unwrap_or(1).max(1);
                            // When per-package result caching is enabled, run each
                            // package's driver at the full `max_concurrency` budget
                            // (`active_pkgs = 1`) inside the single unified binary so
                            // cached passes strictly match standalone `-p <pkg>` runs.
                            // When caching is inactive (`--no-cache`, `--list`, `--since`),
                            // split the concurrency budget across concurrent pure packages.
                            let active_pkgs = if batch_all_pure
                                && no_immediate
                                && !any_cached
                                && run.len() >= 2
                            {
                                total_conc.min(run.len()).max(1)
                            } else {
                                1
                            };
                            // Split concurrency budget across active package drivers so
                            // `active_pkgs * pkg_max_concurrency <= total_conc`.
                            let pkg_max_concurrency =
                                i64::try_from((total_conc / active_pkgs).max(1)).unwrap_or(1);
                            let unified_attempt: Result<Option<Vec<BatchedOutcome>>> = (|| {
                                let mut harness_entries = Vec::with_capacity(run.len());
                                for (_, _, _, bi) in &run {
                                    let item = &batched[*bi];
                                    let resolved = &resolved_projects[item.resolved_idx];
                                    let driver_source = render_native_test_driver_with_mode(
                                        &item.driver_fn_name,
                                        &item.framing,
                                        &item.invocation,
                                        item.selected_impact.as_ref().map(|s| {
                                            (s.sites.as_slice(), &s.nested_only, s.known.as_deref())
                                        }),
                                        &item.priorities,
                                        pkg_max_concurrency,
                                        test_timeout_ms,
                                        item.fail_fast,
                                        true,
                                        true,
                                    );
                                    let occupied: Vec<PathBuf> = resolved
                                        .package
                                        .files
                                        .iter()
                                        .map(|(p, _)| p.clone())
                                        .collect();
                                    let driver_path = synthetic_test_driver_path(
                                        &resolved.package.root,
                                        &occupied,
                                    );
                                    db.add_or_update_file_in(
                                        item.root,
                                        &driver_path,
                                        &driver_source,
                                    )?;
                                    harness_entries.push((
                                        item.edge_name.as_str(),
                                        item.driver_fn_name.as_str(),
                                        item.invocation.fail_fast == FailFast::Immediate,
                                    ));
                                }

                                let harness_base = workspace_root.unwrap_or_else(|| {
                                    resolved_projects[batched[run[0].3].resolved_idx]
                                        .package
                                        .root
                                        .as_path()
                                });
                                let harness_dir =
                                    unique_harness_dir(harness_base, &occupied_harness_roots);
                                occupied_harness_roots.push(harness_dir.clone());
                                let harness_root = db
                                    .add_source_root(baml_db::SourceRootSpec::new(
                                        &harness_dir,
                                        baml_db::SourceRootKind::Workspace,
                                    ))
                                    .map_err(|e| {
                                        anyhow!("failed to register unified test harness root: {e}")
                                    })?;
                                for (_, _, _, bi) in &run {
                                    let item = &batched[*bi];
                                    db.add_dependency(
                                        harness_root,
                                        baml_db::Dependency {
                                            name: baml_db::Name::new(&item.edge_name),
                                            root: item.root,
                                        },
                                    )
                                    .map_err(|e| {
                                        anyhow!(
                                            "failed to wire unified test harness dependency: {e}"
                                        )
                                    })?;
                                }
                                let harness_source =
                                    render_workspace_native_harness(&harness_entries, active_pkgs);
                                let harness_file =
                                    harness_dir.join("__baml_workspace_test_driver__.baml");
                                db.add_test_driver(harness_root, &harness_file, &harness_source)?;

                                reporter
                                    .spin("Checking", format!("{} workspace packages", run.len()));
                                let mut linked = {
                                    let diagnostics = baml_db::ProjectDiagnostics::collect(db);
                                    let world =
                                        baml_db::CheckedWorld::check(&diagnostics, harness_root)
                                            .map_err(|refused| {
                                                anyhow!(
                                            "unified native test harness failed to compile:\n{}",
                                            crate::check_command::render_project_diagnostics(
                                                db,
                                                refused.errors()
                                            )
                                        )
                                            })?;
                                    world
                                        .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
                                        .map_err(|e| anyhow!("compilation failed: {e}"))?
                                };

                                let callables =
                                    crate::pack_command::collect_native_callables(&linked);
                                let driver_target = crate::pack_command::find_native_callable(
                                &callables,
                                WORKSPACE_NATIVE_TEST_DRIVER_FN,
                            )?
                            .ok_or_else(|| {
                                anyhow!(
                                    "synthetic workspace test driver `{WORKSPACE_NATIVE_TEST_DRIVER_FN}` not found"
                                )
                            })?;

                                let roots = baml_cranelift::CompileRoots {
                                    funcs: vec![driver_target.func_id],
                                    types: Vec::new(),
                                    globals: Vec::new(),
                                };
                                crate::native_build::optimize_for_roots(
                                    &mut linked,
                                    &roots,
                                    opt_level,
                                );
                                let pack_mode = baml_cranelift::PackMode::Single {
                                    func: driver_target.func_id,
                                    display_name: driver_target.display_name.clone(),
                                };
                                let exe = crate::pack_command::compile_temp_native_exe(
                                    "baml-test-ws-native-",
                                    "baml_test_ws_native",
                                    db,
                                    harness_root,
                                    &linked,
                                    &roots,
                                    &pack_mode,
                                    &native_flags,
                                    opt_level,
                                    reporter,
                                )?;
                                // Re-verify Tier 2 discovery guards AFTER compiling
                                // the unified binary: if any guarded Rust input
                                // changed during driver synthesis or Cargo build,
                                // fall back to fresh per-package execution so every
                                // test runs.
                                let all_guards_fresh = run.iter().all(|(_, _, _, bi)| {
                                    let item = &batched[*bi];
                                    item.selected_impact.is_none()
                                        || tier2_guards_fresh(&item.tier2_guards)
                                });
                                if !all_guards_fresh {
                                    reporter.warning(STALE_TIER2_RECOMPUTE_WARNING);
                                    return Ok(None);
                                }
                                let any_list =
                                    run.iter().all(|(_, _, _, bi)| batched[*bi].invocation.list);
                                reporter.spin(
                                    if any_list { "Discovering" } else { "Running" },
                                    format!("tests ({} packages)", run.len()),
                                );
                                let exe_display = exe.path.display().to_string();
                                let mut child = std::process::Command::new(&exe.path)
                                .stdin(std::process::Stdio::null())
                                .stdout(std::process::Stdio::piped())
                                .stderr(std::process::Stdio::inherit())
                                .spawn()
                                .with_context(|| {
                                    format!(
                                        "failed to execute unified native test binary {exe_display}"
                                    )
                                })?;
                                let stdout = child.stdout.take().expect("piped test stdout");
                                let mut reader = std::io::BufReader::new(stdout);
                                let framings: Vec<NativeTestFraming> = run
                                    .iter()
                                    .map(|(_, _, _, bi)| batched[*bi].framing.clone())
                                    .collect();
                                let read_res = NativeTestFraming::read_multi_payloads_from(
                                    &framings,
                                    &mut reader,
                                );
                                drop(reader);
                                let child_status = match child.wait() {
                                    Ok(status) => status,
                                    Err(err) => {
                                        if batch_all_pure {
                                            return Ok(None);
                                        }
                                        let reason = format!(
                                            "failed waiting for unified test runner {exe_display}: {err}"
                                        );
                                        crate::reporter::print_error(&reason);
                                        let mut outputs = Vec::with_capacity(run.len());
                                        for _ in &run {
                                            let mut part = TestReport::default();
                                            record_runner_crash(&mut part, reason.clone());
                                            outputs.push(Some((ExitCode::Failure, part)));
                                        }
                                        return Ok(Some(outputs));
                                    }
                                };
                                drop(exe);
                                if !child_status.success() {
                                    if batch_all_pure {
                                        // Pure packages have no side effects, so isolated
                                        // per-package fallback is safe and preserves healthy
                                        // packages' results.
                                        return Ok(None);
                                    }
                                    // Impure batch: do not re-run started side-effecting tests;
                                    // record the runner crash across the batch.
                                    let reason = format!(
                                        "native test runner crashed or exited abnormally ({child_status}) without emitting a test report"
                                    );
                                    crate::reporter::print_error(&reason);
                                    let mut outputs = Vec::with_capacity(run.len());
                                    for _ in &run {
                                        let mut part = TestReport::default();
                                        record_runner_crash(&mut part, reason.clone());
                                        outputs.push(Some((ExitCode::Failure, part)));
                                    }
                                    return Ok(Some(outputs));
                                }
                                let payloads = match read_res {
                                    Ok(payloads) => payloads,
                                    Err(err) => {
                                        if batch_all_pure {
                                            return Ok(None);
                                        }
                                        // Impure batch already spawned and exited: report the
                                        // post-spawn framing/read failure instead of rerunning
                                        // side-effecting tests.
                                        let reason = format!(
                                            "failed to read output from unified native test binary {exe_display}: {err}"
                                        );
                                        crate::reporter::print_error(&reason);
                                        let mut outputs = Vec::with_capacity(run.len());
                                        for _ in &run {
                                            let mut part = TestReport::default();
                                            record_runner_crash(&mut part, reason.clone());
                                            outputs.push(Some((ExitCode::Failure, part)));
                                        }
                                        return Ok(Some(outputs));
                                    }
                                };

                                let mut outputs: Vec<BatchedOutcome> =
                                    (0..run.len()).map(|_| None).collect();
                                let mut immediate_failed = false;
                                for (pos, ((_, _, _, bi), maybe_payload)) in
                                    run.iter().zip(payloads).enumerate()
                                {
                                    if immediate_failed {
                                        break;
                                    }
                                    let item = &batched[*bi];
                                    let Some(payload) = maybe_payload else {
                                        if batch_all_pure {
                                            // Unexpected missing frame (e.g. early exit(0));
                                            // pure batch can safely fall back per package.
                                            return Ok(None);
                                        }
                                        let mut part = TestReport::default();
                                        let reason =
                                        "native test runner exited without emitting a test report"
                                            .to_string();
                                        crate::reporter::print_error(&reason);
                                        record_runner_crash(&mut part, reason);
                                        outputs[pos] = Some((ExitCode::Failure, part));
                                        continue;
                                    };
                                    let mut part = TestReport::default();
                                    let exit = if item.invocation.list {
                                        let tests = match parse_native_list_payload(
                                            &payload,
                                            &item.framing,
                                        ) {
                                            Ok(tests) => tests,
                                            Err(err) => {
                                                if batch_all_pure {
                                                    return Ok(None);
                                                }
                                                let reason = format!(
                                                    "failed to parse list output from unified native test binary {exe_display}: {err}"
                                                );
                                                crate::reporter::print_error(&reason);
                                                record_runner_crash(&mut part, reason);
                                                outputs[pos] = Some((ExitCode::Failure, part));
                                                continue;
                                            }
                                        };
                                        let st = list_tests(tests, &mut part);
                                        attach_priorities(&mut part, &item.priorities);
                                        st
                                    } else {
                                        let flat = match parse_native_flat_report_payload(
                                            &payload,
                                            &item.framing,
                                        ) {
                                            Ok(flat) => flat,
                                            Err(err) => {
                                                if batch_all_pure {
                                                    return Ok(None);
                                                }
                                                let reason = format!(
                                                    "failed to parse test report from unified native test binary {exe_display}: {err}"
                                                );
                                                crate::reporter::print_error(&reason);
                                                record_runner_crash(&mut part, reason);
                                                outputs[pos] = Some((ExitCode::Failure, part));
                                                continue;
                                            }
                                        };
                                        // Only publish a cached pass under `item.cache_slot`
                                        // (which is keyed by `max_concurrency`) when this
                                        // driver actually ran with the full `max_concurrency`
                                        // budget; skip writing when concurrency was divided
                                        // across concurrent packages in the batch.
                                        let cache_copy = (pkg_max_concurrency == max_concurrency
                                            && item.cache_slot.is_some()
                                            && flat.failed == 0)
                                            .then(|| flat.clone());
                                        let mut summary = TestSummary::default();
                                        let command_failed =
                                            consume_flat_report(flat, &mut part, &mut summary);
                                        if !command_failed
                                            && let (Some((dir, key)), Some(cached_flat)) =
                                                (&item.cache_slot, cache_copy)
                                        {
                                            crate::test_cache::write_cached_report(
                                                dir,
                                                key,
                                                &cached_flat,
                                            );
                                        }
                                        finalize_test_report(
                                            summary,
                                            command_failed,
                                            &item.priorities,
                                            &mut part,
                                        )
                                    };
                                    if item.invocation.fail_fast == FailFast::Immediate
                                        && exit != ExitCode::Success
                                    {
                                        immediate_failed = true;
                                    }
                                    outputs[pos] = Some((exit, part));
                                }
                                Ok(Some(outputs))
                            })(
                            );
                            match unified_attempt {
                                Ok(Some(outputs)) => {
                                    unified_outputs = Some(outputs);
                                }
                                Ok(None) | Err(_) => {
                                    shared_db_poisoned = true;
                                }
                            }
                        }

                        let run_len = run.len();
                        for (pos, (name, label, immediate, batch_idx)) in
                            run.into_iter().enumerate()
                        {
                            listed |= batched[batch_idx].invocation.list;
                            let (exit, mut part) = if let Some(outputs) = unified_outputs.as_mut() {
                                let Some((exit, mut part)) = outputs[pos].take() else {
                                    break 'merge;
                                };
                                part.why = std::mem::take(&mut batched[batch_idx].why);
                                (exit, part)
                            } else if !shared_db_poisoned && let Some((db, _)) = shared_db.as_mut()
                            {
                                let item = &mut batched[batch_idx];
                                let resolved = &resolved_projects[item.resolved_idx];
                                let run_single = (|| -> Result<(ExitCode, TestReport)> {
                                    let occupied: Vec<PathBuf> = resolved
                                        .package
                                        .files
                                        .iter()
                                        .map(|(p, _)| p.clone())
                                        .collect();
                                    let driver_path = synthetic_test_driver_path(
                                        &resolved.package.root,
                                        &occupied,
                                    );
                                    let exe = loop {
                                        if item.selected_impact.is_some()
                                            && !tier2_guards_fresh(&item.tier2_guards)
                                        {
                                            item.selected_impact = None;
                                            item.cache_slot = None;
                                            replace_why_with_stale_fallback(&mut item.why);
                                            if !item.invocation.fail_fast_explicit {
                                                item.fail_fast = FailFast::Off;
                                            }
                                            reporter.warning(STALE_TIER2_FALLBACK_WARNING);
                                        }
                                        let driver_source = render_native_test_driver(
                                            &item.driver_fn_name,
                                            &item.framing,
                                            &item.invocation,
                                            item.selected_impact.as_ref().map(|s| {
                                                (
                                                    s.sites.as_slice(),
                                                    &s.nested_only,
                                                    s.known.as_deref(),
                                                )
                                            }),
                                            &item.priorities,
                                            max_concurrency,
                                            test_timeout_ms,
                                            item.fail_fast,
                                        );
                                        db.add_test_driver(
                                            item.root,
                                            &driver_path,
                                            &driver_source,
                                        )?;

                                        reporter.spin("Checking", "BAML sources");
                                        let mut linked = {
                                            let diagnostics =
                                                baml_db::ProjectDiagnostics::collect(db);
                                            let world = match baml_db::CheckedWorld::check(
                                                &diagnostics,
                                                item.root,
                                            ) {
                                                Ok(world) => world,
                                                Err(refused) => {
                                                    for diag in refused.errors() {
                                                        if !reached_refused_errors.contains(diag) {
                                                            reached_refused_errors
                                                                .push(diag.clone());
                                                        }
                                                    }
                                                    return Ok((
                                                        ExitCode::Failure,
                                                        TestReport::default(),
                                                    ));
                                                }
                                            };
                                            world
                                                .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
                                                .map_err(|e| anyhow!("compilation failed: {e}"))?
                                        };
                                        let callables =
                                            crate::pack_command::collect_native_callables(&linked);
                                        let driver_target =
                                            crate::pack_command::find_native_callable(
                                                &callables,
                                                &item.driver_fn_name,
                                            )?
                                            .ok_or_else(|| {
                                                anyhow!(
                                                    "synthetic native test driver `{}` not found",
                                                    item.driver_fn_name
                                                )
                                            })?;
                                        let roots = baml_cranelift::CompileRoots {
                                            funcs: vec![driver_target.func_id],
                                            types: Vec::new(),
                                            globals: Vec::new(),
                                        };
                                        crate::native_build::optimize_for_roots(
                                            &mut linked,
                                            &roots,
                                            opt_level,
                                        );
                                        let pack_mode = baml_cranelift::PackMode::Single {
                                            func: driver_target.func_id,
                                            display_name: driver_target.display_name.clone(),
                                        };
                                        let exe = crate::pack_command::compile_temp_native_exe(
                                            "baml-test-native-",
                                            "baml_test_native",
                                            db,
                                            item.root,
                                            &linked,
                                            &roots,
                                            &pack_mode,
                                            &native_flags,
                                            opt_level,
                                            reporter,
                                        )?;
                                        if item.selected_impact.is_some()
                                            && !tier2_guards_fresh(&item.tier2_guards)
                                        {
                                            item.selected_impact = None;
                                            item.cache_slot = None;
                                            replace_why_with_stale_fallback(&mut item.why);
                                            if !item.invocation.fail_fast_explicit {
                                                item.fail_fast = FailFast::Off;
                                            }
                                            reporter.warning(
                                                "Rust inputs changed after discovery; rebuilding to run every test",
                                            );
                                            continue;
                                        }
                                        break exe;
                                    };
                                    reporter.spin(
                                        if item.invocation.list {
                                            "Discovering"
                                        } else {
                                            "Running"
                                        },
                                        "tests",
                                    );
                                    let exe_display = exe.path.display().to_string();
                                    let mut child = std::process::Command::new(&exe.path)
                                        .stdin(std::process::Stdio::null())
                                        .stdout(std::process::Stdio::piped())
                                        .stderr(std::process::Stdio::inherit())
                                        .spawn()
                                        .with_context(|| {
                                            format!(
                                                "failed to execute native test binary {exe_display}"
                                            )
                                        })?;
                                    let stdout = child.stdout.take().expect("piped test stdout");
                                    let mut reader = std::io::BufReader::new(stdout);
                                    let read_res = item.framing.read_payload_from(&mut reader);
                                    drop(reader);
                                    let child_status = child.wait().with_context(|| {
                                        format!("failed waiting for test runner {exe_display}")
                                    })?;
                                    drop(exe);
                                    let framed = read_res.with_context(|| {
                                    format!(
                                        "failed to read output from native test binary {exe_display}"
                                    )
                                })?;
                                    let mut part = TestReport::default();
                                    let exit = match framed {
                                        None => {
                                            let reason = if child_status.success() {
                                                "native test runner exited without emitting a test report"
                                                .to_string()
                                            } else {
                                                format!(
                                                    "native test runner crashed or exited abnormally ({child_status}) without emitting a test report"
                                                )
                                            };
                                            crate::reporter::print_error(&reason);
                                            record_runner_crash(&mut part, reason);
                                            ExitCode::Failure
                                        }
                                        Some(_) if !child_status.success() => {
                                            let reason = format!(
                                                "native test runner exited with status {child_status} after emitting output"
                                            );
                                            crate::reporter::print_error(&reason);
                                            record_runner_crash(&mut part, reason);
                                            ExitCode::Failure
                                        }
                                        Some(payload) if item.invocation.list => {
                                            let tests =
                                                parse_native_list_payload(&payload, &item.framing)?;
                                            let st = list_tests(tests, &mut part);
                                            attach_priorities(&mut part, &item.priorities);
                                            st
                                        }
                                        Some(payload) => {
                                            let flat = parse_native_flat_report_payload(
                                                &payload,
                                                &item.framing,
                                            )?;
                                            let cache_copy = (item.cache_slot.is_some()
                                                && flat.failed == 0)
                                                .then(|| flat.clone());
                                            let mut summary = TestSummary::default();
                                            let command_failed =
                                                consume_flat_report(flat, &mut part, &mut summary);
                                            if !command_failed
                                                && let (Some((dir, key)), Some(cached_flat)) =
                                                    (&item.cache_slot, cache_copy)
                                            {
                                                crate::test_cache::write_cached_report(
                                                    dir,
                                                    key,
                                                    &cached_flat,
                                                );
                                            }
                                            finalize_test_report(
                                                summary,
                                                command_failed,
                                                &item.priorities,
                                                &mut part,
                                            )
                                        }
                                    };
                                    Ok((exit, part))
                                })();
                                let (exit, mut part) = match run_single {
                                    Ok(res) => res,
                                    Err(error) => {
                                        crate::reporter::print_anyhow_error(&error);
                                        (ExitCode::Failure, TestReport::default())
                                    }
                                };
                                part.why = std::mem::take(&mut batched[batch_idx].why);
                                (exit, part)
                            } else {
                                // Unified build/run failed (mutating `shared_db`), so
                                // open a clean per-package session to isolate errors.
                                let item = &batched[batch_idx];
                                let mut part = TestReport::default();
                                let pre = PrecomputedImpact {
                                    selected: item.selected_impact.clone(),
                                    fail_fast: item.fail_fast,
                                    why: item.why.clone(),
                                    tier2_guards: item.tier2_guards.clone(),
                                };
                                let ran = ProjectSession::open_package(&item.selected).and_then(
                                    |session| {
                                        let mut errors = None;
                                        let ran = self.execute_package(
                                            session,
                                            item.invocation.clone(),
                                            Some(pre),
                                            reporter,
                                            &mut part,
                                            &mut errors,
                                        );
                                        if let Some(errs) = errors
                                            && !refused_rendered.contains(&errs)
                                        {
                                            refused_rendered.push(errs);
                                        }
                                        ran
                                    },
                                );
                                let exit = match ran {
                                    Ok(ran) => ran,
                                    Err(error) => {
                                        crate::reporter::print_anyhow_error(&error);
                                        ExitCode::Failure
                                    }
                                };
                                (exit, part)
                            };
                            if exit != ExitCode::Success {
                                if part.summary.is_none() {
                                    unfinished.push(format!("`{name}`"));
                                    if !listed {
                                        part.summary = Some(TestSummary::could_not_run(&name));
                                    }
                                }
                                if status == ExitCode::Success {
                                    status = exit;
                                }
                            }
                            for test in &mut part.tests {
                                test.package.clone_from(&label);
                            }
                            report.merge(part);
                            if immediate && exit != ExitCode::Success {
                                if let Some(summary) = &mut report.summary
                                    && (pos + 1 < run_len
                                        || iter.peek().is_some()
                                        || !next_wave_runs.is_empty()
                                        || !tail_runs.is_empty())
                                {
                                    summary.skipped_unknown = true;
                                }
                                stopped_by_immediate = true;
                                break 'merge;
                            }
                        }
                    }
                    PkgResult::Isolated {
                        selected,
                        invocation,
                        precomputed,
                    } => {
                        let immediate = invocation.fail_fast == FailFast::Immediate;
                        listed |= invocation.list;
                        let (name, label) = (selected.name.clone(), invocation.package.clone());
                        let mut part = TestReport::default();
                        let resolved_fresh = match resolve_package(&selected) {
                            Ok(resolved) => {
                                let is_empty = resolved.package.files.is_empty()
                                    && resolved.dependencies.iter().all(|dep| dep.files.is_empty());
                                if is_empty {
                                    empty.push(resolved.package.root.display().to_string());
                                    continue;
                                }
                                Ok(resolved)
                            }
                            Err(error) => Err(error),
                        };
                        let ran = resolved_fresh
                            .and_then(ProjectSession::from_resolved)
                            .and_then(|session| {
                                let mut errors = None;
                                let ran = self.execute_package(
                                    session,
                                    *invocation,
                                    precomputed.map(|p| *p),
                                    reporter,
                                    &mut part,
                                    &mut errors,
                                );
                                if let Some(errs) = errors
                                    && !refused_rendered.contains(&errs)
                                {
                                    refused_rendered.push(errs);
                                }
                                ran
                            });
                        let ran = match ran {
                            Ok(ran) => ran,
                            Err(error) => {
                                crate::reporter::print_anyhow_error(&error);
                                ExitCode::Failure
                            }
                        };
                        if ran != ExitCode::Success {
                            if part.summary.is_none() {
                                unfinished.push(format!("`{name}`"));
                                if !listed {
                                    part.summary = Some(TestSummary::could_not_run(&name));
                                }
                            }
                            if status == ExitCode::Success {
                                status = ran;
                            }
                        }
                        for test in &mut part.tests {
                            test.package.clone_from(&label);
                        }
                        report.merge(part);
                        if immediate && ran != ExitCode::Success {
                            if let Some(summary) = &mut report.summary
                                && (iter.peek().is_some()
                                    || !next_wave_runs.is_empty()
                                    || !tail_runs.is_empty())
                            {
                                summary.skipped_unknown = true;
                            }
                            stopped_by_immediate = true;
                            break;
                        }
                    }
                }
            }

            if !reached_refused_errors.is_empty()
                && let Some((db, _)) = &shared_db
            {
                let shared_rendered =
                    crate::check_command::render_project_diagnostics(db, &reached_refused_errors);
                if !refused_rendered.contains(&shared_rendered) {
                    refused_rendered.push(shared_rendered);
                }
            }

            if stopped_by_immediate {
                break 'waves;
            }
            next_wave_runs.extend(tail_runs);
            remaining_runs = next_wave_runs;
        }

        if report.tests.is_empty()
            && report.summary.is_none()
            && unfinished.is_empty()
            && !empty.is_empty()
        {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                empty.join(", ")
            ));
            return Ok(crate::ExitCode::Failure);
        }

        for rendered in &refused_rendered {
            eprintln!("{rendered}");
        }
        if let Some(summary) = &report.summary {
            if unfinished.is_empty() || !summary.nothing_selected() {
                print_summary(summary, reporter);
            }
        } else if listed && status == ExitCode::Success {
            match report.tests.len() {
                0 => reporter.finish("Finished", "no tests selected"),
                count => reporter.status("Selected", format!("{count} test(s)")),
            }
        }
        if !unfinished.is_empty() {
            crate::reporter::print_error(format_args!(
                "could not run the tests of {}; see the errors above",
                unfinished.join(", ")
            ));
        }
        Ok(status)
    }

    /// Unified multi-package VM (or mixed) workspace execution:
    /// - Resolves all selected packages once into ONE [`baml_db::ProjectDatabase`]
    ///   and collects diagnostics ONCE.
    /// - Runs ONE [`crate::since::analyze_workspace`] pass across all valid packages
    ///   and prints ONE deduplicated selection summary (omitting 0-declaration
    ///   library packages).
    /// - Short-circuits untouched and 0-test packages before compiling or booting
    ///   any VM engine when `$init` is provably infallible and non-registering.
    /// - Shares ONE `tokio::Runtime`, emits ONE phase line, and executes contiguous
    ///   pure active packages concurrently while merging reports in canonical order.
    #[allow(clippy::too_many_lines)]
    fn execute_vm_workspace(
        &self,
        runs: Vec<(Selected, TestInvocation)>,
        reporter: &Reporter,
        report: &mut TestReport,
    ) -> Result<ExitCode> {
        use rayon::prelude::*;

        enum Slot {
            LoadError {
                selected: Selected,
                invocation: Box<TestInvocation>,
                error: anyhow::Error,
            },
            Empty {
                path: String,
                selected: Selected,
                invocation: Box<TestInvocation>,
            },
            Resolved {
                selected: Selected,
                invocation: Box<TestInvocation>,
                resolved_idx: usize,
            },
        }

        enum VmAction {
            Empty(String),
            Done {
                name: String,
                label: Option<String>,
                immediate: bool,
                list: bool,
                exit: ExitCode,
                part: TestReport,
            },
            CompileFailed {
                name: String,
                immediate: bool,
                list: bool,
                resolved_idx: usize,
            },
            RunVm {
                name: String,
                label: Option<String>,
                immediate: bool,
                list: bool,
                is_pure: bool,
                resolved_idx: usize,
                invocation: Box<TestInvocation>,
                precomputed: Box<PrecomputedImpact>,
            },
            RunOther {
                selected: Selected,
                invocation: Box<TestInvocation>,
            },
            SkippedByImmediate,
        }

        let mut status = ExitCode::Success;
        let mut listed = false;
        let mut empty = Vec::new();
        let mut unfinished = Vec::new();
        let mut refused_rendered: Vec<String> = Vec::new();
        let mut remaining_runs: Vec<(Selected, TestInvocation, bool)> = runs
            .into_iter()
            .map(|(selected, invocation)| (selected, invocation, false))
            .collect();

        'waves: while !remaining_runs.is_empty() {
            // Bound speculative resolution to the first package previously hinted
            // to break the wave (impure, non-short-circuiting) so N consecutive
            // impure packages resolve in O(N) total work instead of O(N^2).
            // Hints are strictly non-semantic: every wave still re-resolves its
            // slice fresh from disk and detects any newly impure package.
            let wave_len = remaining_runs
                .iter()
                .position(|(_, _, hint_break)| *hint_break)
                .map_or(remaining_runs.len(), |idx| idx + 1);
            let tail_runs = remaining_runs.split_off(wave_len);

            // 1. Resolve this wave's packages once.
            let mut slots = Vec::with_capacity(remaining_runs.len());
            let mut resolved_projects: Vec<ResolvedProject> = Vec::new();
            for (selected, invocation, _) in remaining_runs {
                match resolve_package(&selected) {
                    Ok(resolved) => {
                        let is_empty = resolved.package.files.is_empty()
                            && resolved.dependencies.iter().all(|dep| dep.files.is_empty());
                        if is_empty {
                            slots.push(Slot::Empty {
                                path: resolved.package.root.display().to_string(),
                                selected,
                                invocation: Box::new(invocation),
                            });
                        } else {
                            let resolved_idx = resolved_projects.len();
                            resolved_projects.push(resolved);
                            slots.push(Slot::Resolved {
                                selected,
                                invocation: Box::new(invocation),
                                resolved_idx,
                            });
                        }
                    }
                    Err(error) => {
                        slots.push(Slot::LoadError {
                            selected,
                            invocation: Box::new(invocation),
                            error,
                        });
                    }
                }
            }

            // 2. ONE shared Salsa DB + ONE diagnostics pass for this wave.
            let shared_db = if resolved_projects.is_empty() {
                None
            } else {
                Some(build_db_from_packages(&resolved_projects)?)
            };
            let mut refused_errors: Vec<Vec<baml_db::baml_compiler_diagnostics::Diagnostic>> =
                vec![Vec::new(); resolved_projects.len()];
            let mut valid_worlds: Vec<bool> = vec![false; resolved_projects.len()];
            let mut has_throwing_init: Vec<bool> = vec![false; resolved_projects.len()];
            let diagnostics = shared_db
                .as_ref()
                .map(|(db, _)| baml_db::ProjectDiagnostics::collect(db));
            if let (Some((db, roots)), Some(diags)) = (&shared_db, &diagnostics) {
                for (idx, &root) in roots.iter().enumerate() {
                    match baml_db::CheckedWorld::check(diags, root) {
                        Ok(_) => {
                            valid_worlds[idx] = true;
                            has_throwing_init[idx] = world_has_throwing_init(diags, db, root);
                        }
                        Err(refused) => {
                            refused_errors[idx] = refused.errors().to_vec();
                        }
                    }
                }
            }

            // 3. ONE workspace impact analysis (summary deferred until wave
            //    boundaries are fixed so deferred packages are never printed twice).
            let mut computed_plan = if let Some((db, roots)) = &shared_db {
                let mut plan_items: Vec<WorkspacePlanInput<'_>> = Vec::new();
                for slot in &slots {
                    match slot {
                        Slot::Empty { .. } => {}
                        Slot::LoadError { invocation, .. } => {
                            if invocation.fail_fast == FailFast::Immediate {
                                break;
                            }
                        }
                        Slot::Resolved {
                            selected,
                            invocation,
                            resolved_idx,
                        } => {
                            if !valid_worlds[*resolved_idx] {
                                if invocation.fail_fast == FailFast::Immediate {
                                    break;
                                }
                                continue;
                            }
                            // Leave native/recipe packages in a mixed workspace
                            // out of upfront VM planning so they run full
                            // single-package analysis (including Tier 2 Rust
                            // narrowing) at their turn via `RunOther` without
                            // premature Cargo builds or overly-broad Tier 1 plans.
                            if invocation.native || invocation.recipe.is_some() {
                                continue;
                            }
                            plan_items.push(WorkspacePlanInput {
                                resolved_idx: *resolved_idx,
                                root: roots[*resolved_idx],
                                name: &selected.name,
                                resolved: &resolved_projects[*resolved_idx],
                                invocation,
                                allow_tier2_build: false,
                            });
                        }
                    }
                }
                match compute_workspace_impacts(db, &plan_items) {
                    Ok(planned) => planned,
                    Err(e) => {
                        crate::reporter::print_anyhow_error(&e);
                        return Ok(ExitCode::Failure);
                    }
                }
            } else {
                ComputedWorkspacePlan::default()
            };

            // 4. Plan actions + safe short-circuiting.
            let mut actions: Vec<VmAction> = Vec::with_capacity(slots.len());
            let mut stopped_early = false;
            let mut seen_impure_executor = false;
            let mut next_wave_runs: Vec<(Selected, TestInvocation, bool)> = Vec::new();
            let mut planned_in_wave: std::collections::HashSet<usize> =
                std::collections::HashSet::new();
            let mut active_vm_indices: Vec<(usize, String)> = Vec::new();
            let mut active_vm_count = 0usize;
            let mut active_vm_all_list = true;

            for slot in slots {
                if stopped_early {
                    actions.push(VmAction::SkippedByImmediate);
                    continue;
                }
                // Once an earlier impure package may write files on disk (during
                // test execution OR impure `--list` collector evaluation), defer
                // remaining packages to the next wave so they reopen fresh from
                // disk TOGETHER in ONE shared Salsa DB instead of one DB per
                // package.
                if seen_impure_executor {
                    let (selected, invocation, hint_wave_break) = match slot {
                        Slot::Empty {
                            selected,
                            invocation,
                            ..
                        }
                        | Slot::LoadError {
                            selected,
                            invocation,
                            ..
                        } => (selected, *invocation, false),
                        Slot::Resolved {
                            selected,
                            invocation,
                            resolved_idx,
                        } => {
                            let hint_break = if valid_worlds[resolved_idx]
                                && let Some((db, roots)) = &shared_db
                            {
                                let is_pure =
                                    crate::test_cache::is_package_pure(db, roots[resolved_idx]);
                                let facts = computed_plan.static_facts.get(&resolved_idx).copied();
                                let may_mutate = if invocation.list {
                                    !is_pure && facts.is_none_or(|f| f.has_impure_discovery)
                                } else {
                                    !is_pure
                                };
                                let lib_overrides_ok =
                                    !invocation.native && invocation.recipe.is_none();
                                let short_circuits = facts.is_some_and(|f| {
                                    lib_overrides_ok
                                        && can_short_circuit_package(
                                            has_throwing_init[resolved_idx],
                                            f,
                                            computed_plan
                                                .precomputed
                                                .get(&resolved_idx)
                                                .and_then(|p| p.selected.as_ref()),
                                        )
                                });
                                !short_circuits && may_mutate
                            } else {
                                false
                            };
                            (selected, *invocation, hint_break)
                        }
                    };
                    next_wave_runs.push((selected, invocation, hint_wave_break));
                    continue;
                }
                match slot {
                    Slot::Empty { path, .. } => actions.push(VmAction::Empty(path)),
                    Slot::LoadError {
                        selected,
                        invocation,
                        error,
                    } => {
                        let immediate = invocation.fail_fast == FailFast::Immediate;
                        let list = invocation.list;
                        crate::reporter::print_anyhow_error(&error);
                        actions.push(VmAction::Done {
                            name: selected.name.clone(),
                            label: None,
                            immediate,
                            list,
                            exit: ExitCode::Failure,
                            part: TestReport::default(),
                        });
                        if immediate {
                            stopped_early = true;
                        }
                    }
                    Slot::Resolved {
                        selected,
                        invocation,
                        resolved_idx,
                    } => {
                        let name = selected.name.clone();
                        let label = invocation.package.clone();
                        let immediate = invocation.fail_fast == FailFast::Immediate;
                        let list = invocation.list;
                        if !valid_worlds[resolved_idx] {
                            actions.push(VmAction::CompileFailed {
                                name,
                                immediate,
                                list,
                                resolved_idx,
                            });
                            if immediate {
                                stopped_early = true;
                            }
                            continue;
                        }

                        planned_in_wave.insert(resolved_idx);

                        if let Some(err) = computed_plan.errors.remove(&resolved_idx) {
                            crate::reporter::print_anyhow_error(&err);
                            actions.push(VmAction::Done {
                                name,
                                label: None,
                                immediate,
                                list,
                                exit: ExitCode::Failure,
                                part: TestReport::default(),
                            });
                            if immediate {
                                stopped_early = true;
                            }
                            continue;
                        }

                        let mut precomputed = computed_plan
                            .precomputed
                            .remove(&resolved_idx)
                            .unwrap_or(PrecomputedImpact {
                                selected: None,
                                fail_fast: invocation.fail_fast,
                                why: Vec::new(),
                                tier2_guards: Vec::new(),
                            });
                        precomputed.invalidate_if_stale(invocation.fail_fast_explicit, reporter);
                        let facts = computed_plan.static_facts.get(&resolved_idx).copied();
                        let lib_overrides_ok = if invocation.native && invocation.recipe.is_none() {
                            let target_triple = crate::native_link::host_target_triple();
                            crate::test_cache::native_lib_overrides_valid(
                                invocation.native_flags.runtime_lib.as_deref(),
                                invocation.native_flags.std_lib_dir.as_deref(),
                                &target_triple,
                            )
                        } else {
                            invocation.recipe.is_none()
                        };
                        let (db, roots) = shared_db
                            .as_ref()
                            .expect("shared_db exists when resolved_projects is non-empty");
                        let is_pure = crate::test_cache::is_package_pure(db, roots[resolved_idx]);
                        let may_mutate_disk = if list {
                            !is_pure && facts.is_none_or(|f| f.has_impure_discovery)
                        } else {
                            !is_pure
                        };
                        if let Some(facts) = facts
                            && lib_overrides_ok
                            && can_short_circuit_package(
                                has_throwing_init[resolved_idx],
                                facts,
                                precomputed.selected.as_ref(),
                            )
                        {
                            let part = TestReport {
                                tests: Vec::new(),
                                summary: (!list).then(TestSummary::no_tests_selected),
                                why: precomputed.why,
                            };
                            actions.push(VmAction::Done {
                                name,
                                label,
                                immediate,
                                list,
                                exit: ExitCode::Success,
                                part,
                            });
                            continue;
                        }

                        if may_mutate_disk {
                            seen_impure_executor = true;
                        }
                        if invocation.native || invocation.recipe.is_some() {
                            actions.push(VmAction::RunOther {
                                selected,
                                invocation,
                            });
                        } else {
                            if let Some(rev) = &invocation.since
                                && !invocation.no_prioritization
                            {
                                active_vm_indices.push((resolved_idx, rev.clone()));
                            }
                            active_vm_count += 1;
                            active_vm_all_list &= list;
                            actions.push(VmAction::RunVm {
                                name,
                                label,
                                immediate,
                                list,
                                is_pure,
                                resolved_idx,
                                invocation,
                                precomputed: Box::new(precomputed),
                            });
                        }
                    }
                }
            }

            // Emit ONE deduplicated summary for ONLY this wave's planned VM packages.
            computed_plan.emit_summary(&planned_in_wave, reporter);

            // 5. Compute change priorities ONLY for active VM packages (in parallel).
            let mut priorities_by_idx: std::collections::HashMap<usize, Vec<(String, f64)>> =
                std::collections::HashMap::new();
            if let Some((db, roots)) = &shared_db
                && !active_vm_indices.is_empty()
            {
                baml_db::prime_inference_parallel(db);
                let prio_jobs: Vec<(
                    usize,
                    baml_db::ProjectDatabase,
                    baml_db::SourceRoot,
                    PathBuf,
                    String,
                )> = active_vm_indices
                    .into_iter()
                    .map(|(resolved_idx, rev)| {
                        (
                            resolved_idx,
                            db.clone(),
                            roots[resolved_idx],
                            resolved_projects[resolved_idx].package.root.clone(),
                            rev,
                        )
                    })
                    .collect();
                let computed: Vec<_> = prio_jobs
                    .into_par_iter()
                    .map(|(resolved_idx, db_snap, root, pkg_root, rev)| {
                        let res = change_priorities(&db_snap, root, &pkg_root, &rev);
                        (resolved_idx, res)
                    })
                    .collect();
                for (idx, res) in computed {
                    match res {
                        Ok(p) => {
                            priorities_by_idx.insert(idx, p);
                        }
                        Err(e) => {
                            reporter.warning(format_args!(
                            "test prioritization failed: {e:#}; running tests in registration order"
                        ));
                        }
                    }
                }
            }

            // 6. Execute active packages with ONE shared `tokio::Runtime` and ONE phase line.
            let shared_rt = if active_vm_count > 0 {
                reporter.spin(
                    if active_vm_all_list {
                        "Discovering"
                    } else {
                        "Running"
                    },
                    if active_vm_count > 1 {
                        format!("tests ({active_vm_count} packages)")
                    } else {
                        "tests".to_string()
                    },
                );
                Some(tokio::runtime::Runtime::new().context("failed to create tokio runtime")?)
            } else {
                None
            };

            let mut reached_refused_errors: Vec<baml_db::baml_compiler_diagnostics::Diagnostic> =
                Vec::new();
            let mut stopped_by_immediate = false;

            let mut iter = actions.into_iter().peekable();
            'merge: while let Some(action) = iter.next() {
                match action {
                    VmAction::Empty(path) => empty.push(path),
                    VmAction::SkippedByImmediate => {
                        stopped_by_immediate = true;
                        break;
                    }
                    VmAction::CompileFailed {
                        name,
                        immediate,
                        list,
                        resolved_idx,
                    } => {
                        listed |= list;
                        for diag in &refused_errors[resolved_idx] {
                            if !reached_refused_errors.contains(diag) {
                                reached_refused_errors.push(diag.clone());
                            }
                        }
                        let mut part = TestReport::default();
                        unfinished.push(format!("`{name}`"));
                        if !listed {
                            part.summary = Some(TestSummary::could_not_run(&name));
                        }
                        if status == ExitCode::Success {
                            status = ExitCode::Failure;
                        }
                        report.merge(part);
                        if immediate {
                            if let Some(summary) = &mut report.summary
                                && (iter.peek().is_some()
                                    || !next_wave_runs.is_empty()
                                    || !tail_runs.is_empty())
                            {
                                summary.skipped_unknown = true;
                            }
                            stopped_by_immediate = true;
                            break;
                        }
                    }
                    VmAction::Done {
                        name,
                        label,
                        immediate,
                        list,
                        exit,
                        mut part,
                    } => {
                        listed |= list;
                        if exit != ExitCode::Success {
                            if part.summary.is_none() {
                                unfinished.push(format!("`{name}`"));
                                if !listed {
                                    part.summary = Some(TestSummary::could_not_run(&name));
                                }
                            }
                            if status == ExitCode::Success {
                                status = exit;
                            }
                        }
                        for test in &mut part.tests {
                            test.package.clone_from(&label);
                        }
                        report.merge(part);
                        if immediate && exit != ExitCode::Success {
                            if let Some(summary) = &mut report.summary
                                && (iter.peek().is_some()
                                    || !next_wave_runs.is_empty()
                                    || !tail_runs.is_empty())
                            {
                                summary.skipped_unknown = true;
                            }
                            stopped_by_immediate = true;
                            break;
                        }
                    }
                    VmAction::RunVm {
                        name,
                        label,
                        immediate,
                        list,
                        is_pure,
                        resolved_idx,
                        invocation,
                        precomputed,
                    } => {
                        // Collect contiguous pure non-fail-fast-immediate VM packages
                        // to execute concurrently on the shared `tokio::Runtime`.
                        let mut pure_batch = vec![(
                            name,
                            label,
                            immediate,
                            list,
                            resolved_idx,
                            invocation,
                            precomputed,
                        )];
                        if is_pure && !immediate {
                            while matches!(
                                iter.peek(),
                                Some(VmAction::RunVm {
                                    is_pure: true,
                                    immediate: false,
                                    ..
                                })
                            ) {
                                if let Some(VmAction::RunVm {
                                    name,
                                    label,
                                    immediate,
                                    list,
                                    resolved_idx,
                                    invocation,
                                    precomputed,
                                    ..
                                }) = iter.next()
                                {
                                    pure_batch.push((
                                        name,
                                        label,
                                        immediate,
                                        list,
                                        resolved_idx,
                                        invocation,
                                        precomputed,
                                    ));
                                }
                            }
                        }

                        let (db, roots) = shared_db
                            .as_ref()
                            .expect("shared_db exists for active VM package");
                        let diags = diagnostics
                            .as_ref()
                            .expect("diagnostics exist for active VM package");
                        let rt = shared_rt
                            .as_ref()
                            .expect("shared_rt exists for active VM package");

                        let batch_len = pure_batch.len();
                        if batch_len >= 2 {
                            let results = self.run_pure_vm_batch(
                                db,
                                roots,
                                diags,
                                &resolved_projects,
                                &mut priorities_by_idx,
                                pure_batch,
                                rt,
                                reporter,
                            );
                            for (name, label, list, exit, mut part) in results {
                                listed |= list;
                                if exit != ExitCode::Success {
                                    if part.summary.is_none() {
                                        unfinished.push(format!("`{name}`"));
                                        if !listed {
                                            part.summary = Some(TestSummary::could_not_run(&name));
                                        }
                                    }
                                    if status == ExitCode::Success {
                                        status = exit;
                                    }
                                }
                                for test in &mut part.tests {
                                    test.package.clone_from(&label);
                                }
                                report.merge(part);
                            }
                        } else {
                            let (
                                name,
                                label,
                                immediate,
                                list,
                                resolved_idx,
                                invocation,
                                precomputed,
                            ) = pure_batch.into_iter().next().expect("non-empty batch");
                            listed |= list;
                            let priorities =
                                priorities_by_idx.remove(&resolved_idx).unwrap_or_default();
                            let (exit, mut part) = self.run_single_vm_package(
                                db,
                                roots[resolved_idx],
                                diags,
                                &resolved_projects[resolved_idx],
                                *invocation,
                                *precomputed,
                                priorities,
                                self.max_concurrency,
                                rt,
                                reporter,
                            );
                            if exit != ExitCode::Success {
                                if part.summary.is_none() {
                                    unfinished.push(format!("`{name}`"));
                                    if !listed {
                                        part.summary = Some(TestSummary::could_not_run(&name));
                                    }
                                }
                                if status == ExitCode::Success {
                                    status = exit;
                                }
                            }
                            for test in &mut part.tests {
                                test.package.clone_from(&label);
                            }
                            report.merge(part);
                            if immediate && exit != ExitCode::Success {
                                if let Some(summary) = &mut report.summary
                                    && (iter.peek().is_some()
                                        || !next_wave_runs.is_empty()
                                        || !tail_runs.is_empty())
                                {
                                    summary.skipped_unknown = true;
                                }
                                stopped_by_immediate = true;
                                break 'merge;
                            }
                        }
                    }
                    VmAction::RunOther {
                        selected,
                        invocation,
                    } => {
                        let immediate = invocation.fail_fast == FailFast::Immediate;
                        listed |= invocation.list;
                        let (name, label) = (selected.name.clone(), invocation.package.clone());
                        let mut part = TestReport::default();
                        let resolved_fresh = match resolve_package(&selected) {
                            Ok(resolved) => {
                                let is_empty = resolved.package.files.is_empty()
                                    && resolved.dependencies.iter().all(|dep| dep.files.is_empty());
                                if is_empty {
                                    empty.push(resolved.package.root.display().to_string());
                                    continue;
                                }
                                Ok(resolved)
                            }
                            Err(error) => Err(error),
                        };
                        let ran = resolved_fresh
                            .and_then(ProjectSession::from_resolved)
                            .and_then(|session| {
                                let mut errors = None;
                                let ran = self.execute_package(
                                    session,
                                    *invocation,
                                    None,
                                    reporter,
                                    &mut part,
                                    &mut errors,
                                );
                                if let Some(errs) = errors
                                    && !refused_rendered.contains(&errs)
                                {
                                    refused_rendered.push(errs);
                                }
                                ran
                            });
                        let ran = match ran {
                            Ok(ran) => ran,
                            Err(error) => {
                                crate::reporter::print_anyhow_error(&error);
                                ExitCode::Failure
                            }
                        };
                        if ran != ExitCode::Success {
                            if part.summary.is_none() {
                                unfinished.push(format!("`{name}`"));
                                if !listed {
                                    part.summary = Some(TestSummary::could_not_run(&name));
                                }
                            }
                            if status == ExitCode::Success {
                                status = ran;
                            }
                        }
                        for test in &mut part.tests {
                            test.package.clone_from(&label);
                        }
                        report.merge(part);
                        if immediate && ran != ExitCode::Success {
                            if let Some(summary) = &mut report.summary
                                && (iter.peek().is_some()
                                    || !next_wave_runs.is_empty()
                                    || !tail_runs.is_empty())
                            {
                                summary.skipped_unknown = true;
                            }
                            stopped_by_immediate = true;
                            break;
                        }
                    }
                }
            }

            if !reached_refused_errors.is_empty()
                && let Some((db, _)) = &shared_db
            {
                let shared_rendered =
                    crate::check_command::render_project_diagnostics(db, &reached_refused_errors);
                if !refused_rendered.contains(&shared_rendered) {
                    refused_rendered.push(shared_rendered);
                }
            }

            if stopped_by_immediate {
                break 'waves;
            }
            next_wave_runs.extend(tail_runs);
            remaining_runs = next_wave_runs;
        }

        if report.tests.is_empty()
            && report.summary.is_none()
            && unfinished.is_empty()
            && !empty.is_empty()
        {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                empty.join(", ")
            ));
            return Ok(crate::ExitCode::Failure);
        }

        for rendered in &refused_rendered {
            eprintln!("{rendered}");
        }
        if let Some(summary) = &report.summary {
            if unfinished.is_empty() || !summary.nothing_selected() {
                print_summary(summary, reporter);
            }
        } else if listed && status == ExitCode::Success {
            match report.tests.len() {
                0 => reporter.finish("Finished", "no tests selected"),
                count => reporter.status("Selected", format!("{count} test(s)")),
            }
        }
        if !unfinished.is_empty() {
            crate::reporter::print_error(format_args!(
                "could not run the tests of {}; see the errors above",
                unfinished.join(", ")
            ));
        }
        Ok(status)
    }

    /// Compile and run one VM package on `rt` using an already-checked shared `db`.
    #[allow(clippy::too_many_arguments)]
    fn run_single_vm_package(
        &self,
        db: &baml_db::ProjectDatabase,
        root: baml_db::SourceRoot,
        diagnostics: &baml_db::ProjectDiagnostics,
        resolved: &ResolvedProject,
        invocation: TestInvocation,
        precomputed: PrecomputedImpact,
        priorities: Vec<(String, f64)>,
        max_concurrency: Option<u32>,
        rt: &tokio::runtime::Runtime,
        reporter: &Reporter,
    ) -> (ExitCode, TestReport) {
        let mut part = TestReport {
            why: precomputed.why,
            ..Default::default()
        };
        let compiled = (|| -> Result<Arc<BexEngine>> {
            let world = baml_db::CheckedWorld::check(diagnostics, root)
                .map_err(|_| anyhow!("package failed diagnostics"))?;
            let vm_opt = invocation.opt.map_or(
                crate::project_session::CLI_OPT_LEVEL,
                TestOptLevel::to_mir_opt_level,
            );
            let mut program = world
                .compile(vm_opt)
                .map_err(|e| anyhow!("compilation failed: {e}"))?;
            let build = crate::build_record::provider(
                db,
                root,
                &mut program,
                btel_types::BuildOrigin::Test,
            );
            let engine = crate::runtime_telemetry::create_engine(
                program,
                Vec::new(),
                &resolved.package.root,
                resolved_sources(resolved),
                build,
            )
            .context("failed to create engine")?;
            Ok(Arc::new(engine))
        })();
        let engine = match compiled {
            Ok(engine) => engine,
            Err(error) => {
                crate::reporter::print_anyhow_error(&error);
                return (ExitCode::Failure, part);
            }
        };

        let unhandled_spawn_failures = Arc::new(AtomicUsize::new(0));
        let unhandled_for_handler = Arc::clone(&unhandled_spawn_failures);
        engine.set_unhandled_spawn_error_handler(Some(Arc::new(move |report| {
            let cancelled = report.cancelled;
            let error = report.into_engine_error();
            if cancelled {
                eprintln!("WARN cancelled spawned task failed: {error}");
            } else {
                eprintln!("FAIL testing::unhandled_spawn_error");
                eprintln!("  => {error}");
                unhandled_for_handler.fetch_add(1, Ordering::SeqCst);
            }
        })));
        let cancel = CancellationToken::new();
        let run_ctx = RunCtx {
            engine: &engine,
            rt,
            cancel: &cancel,
            unhandled_spawn_failures: &unhandled_spawn_failures,
            logs: invocation.logs,
            shutdown_timeout: self.shutdown.shutdown_timeout,
            test_timeout: self.test_timeout,
            max_concurrency,
            priorities: &priorities,
            fail_fast: precomputed.fail_fast,
            fail_fast_ratio: invocation.fail_fast_ratio,
        };

        let registry = match rt.block_on(
            engine.call_function_bound_args(
                "testing.registry",
                vec![bex_engine::BexCallArg::OmittedDefault],
                FunctionCallContextBuilder::new(CallId::next())
                    .with_cancel_token(cancel.clone())
                    .build(),
                false,
            ),
        ) {
            Ok(handle @ BexExternalValue::Handle(_)) => Some(handle),
            Ok(other) => {
                reporter.warning(format_args!(
                    "unexpected testing.registry result: {}",
                    other.type_name()
                ));
                None
            }
            Err(e) => {
                crate::reporter::print_error(format_args!("testset discovery failed: {e}"));
                finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Error);
                return (ExitCode::Failure, part);
            }
        };

        if let (Some(reg), Some(selected)) = (&registry, &precomputed.selected)
            && let Err(e) = retain_registry_sites(&run_ctx, reg, selected)
        {
            crate::reporter::print_error(format_args!("{e}"));
            finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Error);
            return (ExitCode::Failure, part);
        }

        if invocation.list {
            let testset_names = match &registry {
                Some(reg) => match list_selected_testset_names(&run_ctx, reg, &invocation) {
                    Ok(names) => names,
                    Err(e) => {
                        crate::reporter::print_error(format_args!("failed to list tests: {e}"));
                        finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Error);
                        return (ExitCode::Failure, part);
                    }
                },
                None => Vec::new(),
            };
            if finish_engine(&run_ctx, reporter, bex_engine::ProcessStatus::Success) != 0 {
                return (ExitCode::Failure, part);
            }
            let exit = list_tests(testset_names, &mut part);
            attach_priorities(&mut part, &priorities);
            return (exit, part);
        }

        let mut command_failed = false;
        let mut summary = TestSummary::default();
        if let Some(reg) = &registry {
            match run_filtered_report(&run_ctx, reg, &invocation) {
                Ok(value) => match parse_flat_report(&value) {
                    Some(flat) => {
                        command_failed = consume_flat_report(flat, &mut part, &mut summary);
                    }
                    None => {
                        crate::reporter::print_error("could not read the test report");
                        summary.failed += 1;
                        summary.total += 1;
                        command_failed = true;
                    }
                },
                Err(e) => {
                    crate::reporter::print_error(format_args!("{e}"));
                    summary.failed += 1;
                    summary.total += 1;
                    command_failed = true;
                }
            }
        }
        let status = if summary.failed == 0 {
            bex_engine::ProcessStatus::Success
        } else {
            bex_engine::ProcessStatus::Error
        };
        let unhandled = finish_engine(&run_ctx, reporter, status);
        if unhandled != 0 {
            summary.failed += unhandled;
            summary.total += unhandled;
            command_failed = true;
            summary.outcome = "fail".to_owned();
        }
        let exit = finalize_test_report(summary, command_failed, &priorities, &mut part);
        (exit, part)
    }

    /// Execute a contiguous batch of `>= 2` pure, non-fail-fast-immediate VM
    /// packages concurrently on ONE shared `tokio::Runtime`, returning results
    /// in exact canonical package order.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn run_pure_vm_batch(
        &self,
        db: &baml_db::ProjectDatabase,
        roots: &[baml_db::SourceRoot],
        diagnostics: &baml_db::ProjectDiagnostics,
        resolved_projects: &[ResolvedProject],
        priorities_by_idx: &mut std::collections::HashMap<usize, Vec<(String, f64)>>,
        batch: Vec<(
            String,
            Option<String>,
            bool,
            bool,
            usize,
            Box<TestInvocation>,
            Box<PrecomputedImpact>,
        )>,
        rt: &tokio::runtime::Runtime,
        reporter: &Reporter,
    ) -> Vec<(String, Option<String>, bool, ExitCode, TestReport)> {
        let total_conc = usize::try_from(resolved_max_concurrency(self.max_concurrency))
            .unwrap_or(1)
            .max(1);
        let active_pkgs = total_conc.min(batch.len()).max(1);
        // Bound concurrent package runners to `active_pkgs` and divide slots so
        // `active_pkgs * per_pkg_conc <= total_conc` always holds (including `--max-concurrency 1`).
        let per_pkg_conc = i64::try_from((total_conc / active_pkgs).max(1)).unwrap_or(1);
        let test_timeout_ms = resolved_test_timeout_ms(self.test_timeout);

        struct PreparedVm {
            name: String,
            label: Option<String>,
            list: bool,
            invocation: TestInvocation,
            precomputed: PrecomputedImpact,
            priorities: Vec<(String, f64)>,
            engine: Result<Arc<BexEngine>>,
            unhandled: Arc<AtomicUsize>,
        }

        enum AsyncOutcome {
            CompileErr(anyhow::Error),
            DiscoveryErr(String),
            RetainErr(String),
            UnexpectedRegistry(String),
            ListErr(String),
            Listed(Vec<TestResult>),
            RunErr(String),
            RunValue(Box<BexExternalValue>),
            Empty,
        }

        // Compile, run, and shut down in bounded chunks of `active_pkgs` so at
        // most `active_pkgs` compiled `BexEngine`s are live in memory at once
        // while preserving exact canonical package order.
        let mut results = Vec::with_capacity(batch.len());
        let mut remaining = batch.into_iter();
        loop {
            let mut prepared = Vec::with_capacity(active_pkgs);
            for (name, label, _immediate, list, resolved_idx, invocation, precomputed) in
                remaining.by_ref().take(active_pkgs)
            {
                let priorities = priorities_by_idx.remove(&resolved_idx).unwrap_or_default();
                let unhandled = Arc::new(AtomicUsize::new(0));
                let unhandled_for_handler = Arc::clone(&unhandled);
                let engine = (|| -> Result<Arc<BexEngine>> {
                    let root = roots[resolved_idx];
                    let resolved = &resolved_projects[resolved_idx];
                    let world = baml_db::CheckedWorld::check(diagnostics, root)
                        .map_err(|_| anyhow!("package failed diagnostics"))?;
                    let vm_opt = invocation.opt.map_or(
                        crate::project_session::CLI_OPT_LEVEL,
                        TestOptLevel::to_mir_opt_level,
                    );
                    let mut program = world
                        .compile(vm_opt)
                        .map_err(|e| anyhow!("compilation failed: {e}"))?;
                    let build = crate::build_record::provider(
                        db,
                        root,
                        &mut program,
                        btel_types::BuildOrigin::Test,
                    );
                    let engine = Arc::new(
                        crate::runtime_telemetry::create_engine(
                            program,
                            Vec::new(),
                            &resolved.package.root,
                            resolved_sources(resolved),
                            build,
                        )
                        .context("failed to create engine")?,
                    );
                    engine.set_unhandled_spawn_error_handler(Some(Arc::new(move |report| {
                        let cancelled = report.cancelled;
                        let error = report.into_engine_error();
                        if cancelled {
                            eprintln!("WARN cancelled spawned task failed: {error}");
                        } else {
                            eprintln!("FAIL testing::unhandled_spawn_error");
                            eprintln!("  => {error}");
                            unhandled_for_handler.fetch_add(1, Ordering::SeqCst);
                        }
                    })));
                    Ok(engine)
                })();
                prepared.push(PreparedVm {
                    name,
                    label,
                    list,
                    invocation: *invocation,
                    precomputed: *precomputed,
                    priorities,
                    engine,
                    unhandled,
                });
            }
            if prepared.is_empty() {
                break;
            }

            let mut async_outcomes: Vec<Option<AsyncOutcome>> =
                (0..prepared.len()).map(|_| None).collect();

            rt.block_on(async {
                let mut join_set = tokio::task::JoinSet::new();
                for (pos, item) in prepared.iter().enumerate() {
                    let Ok(engine) = &item.engine else {
                        continue;
                    };
                    let engine = Arc::clone(engine);
                    let invocation = item.invocation.clone();
                    let selected = item.precomputed.selected.clone();
                    let fail_fast = item.precomputed.fail_fast;
                    let priorities = item.priorities.clone();
                    join_set.spawn(async move {
                        let cancel = CancellationToken::new();
                        let registry = match engine
                            .call_function_bound_args(
                                "testing.registry",
                                vec![bex_engine::BexCallArg::OmittedDefault],
                                FunctionCallContextBuilder::new(CallId::next())
                                    .with_cancel_token(cancel.clone())
                                    .build(),
                                false,
                            )
                            .await
                        {
                            Ok(handle @ BexExternalValue::Handle(_)) => Some(handle),
                            Ok(other) => {
                                return (
                                    pos,
                                    AsyncOutcome::UnexpectedRegistry(other.type_name().to_string()),
                                );
                            }
                            Err(e) => return (pos, AsyncOutcome::DiscoveryErr(e.to_string())),
                        };

                        if let (Some(reg), Some(sel)) = (&registry, &selected) {
                            let call_ctx = FunctionCallContextBuilder::new(CallId::next())
                                .with_cancel_token(cancel.clone())
                                .build();
                            if let Err(e) = engine
                                .call_function(
                                    "testing.TestRegistry.retain_site_tree",
                                    vec![
                                        reg.clone(),
                                        string_array(&sel.sites),
                                        nested_only_map(&sel.nested_only),
                                        sel.known
                                            .as_deref()
                                            .map_or(BexExternalValue::Null, string_array),
                                    ],
                                    call_ctx,
                                    true,
                                )
                                .await
                            {
                                return (
                                    pos,
                                    AsyncOutcome::RetainErr(format!(
                                        "retain_site_tree failed: {e}"
                                    )),
                                );
                            }
                        }

                        let Some(reg) = registry else {
                            return (pos, AsyncOutcome::Empty);
                        };

                        let [priority_names, priority_values] = priority_arguments(&priorities);
                        let log_output = LogOutput::status(invocation.logs, "test");
                        let (call_ctx, logger) = log_output.call_context(
                            FunctionCallContextBuilder::new(CallId::next())
                                .with_cancel_token(cancel.clone()),
                        );
                        if invocation.list {
                            let list_fut = engine.call_function(
                                "testing.TestRegistry.list_filtered_ranked",
                                vec![
                                    reg,
                                    string_array(&invocation.profile_include),
                                    string_array(&invocation.profile_exclude),
                                    string_array(&invocation.cli_include),
                                    string_array(&invocation.cli_exclude),
                                    priority_names,
                                    priority_values,
                                ],
                                call_ctx,
                                true,
                            );
                            let list_res =
                                poll_with_periodic_logs(list_fut, log_output, logger.as_ref())
                                    .await;
                            let value = match list_res {
                                Ok(v) => v,
                                Err(e) => {
                                    return (
                                        pos,
                                        AsyncOutcome::ListErr(format!(
                                            "list_filtered_ranked failed: {e}"
                                        )),
                                    );
                                }
                            };
                            let BexExternalValue::Tuple { items, .. } = value else {
                                return (
                                    pos,
                                    AsyncOutcome::ListErr(
                                        "expected test names and their priorities".to_string(),
                                    ),
                                );
                            };
                            let [names, prios] = items.as_slice() else {
                                return (
                                    pos,
                                    AsyncOutcome::ListErr(
                                        "expected test names and their priorities".to_string(),
                                    ),
                                );
                            };
                            let prios = float_map_values(prios);
                            let results = string_array_values(names)
                                .into_iter()
                                .map(|id| TestResult {
                                    package: None,
                                    priority: prios.get(&id).copied(),
                                    id,
                                    status: None,
                                    duration_ms: None,
                                })
                                .collect();
                            (pos, AsyncOutcome::Listed(results))
                        } else {
                            let run_fut = engine.call_function(
                                "testing.TestRegistry.run_filtered",
                                vec![
                                    reg,
                                    string_array(&invocation.profile_include),
                                    string_array(&invocation.profile_exclude),
                                    string_array(&invocation.cli_include),
                                    string_array(&invocation.cli_exclude),
                                    BexExternalValue::Int(per_pkg_conc),
                                    BexExternalValue::Int(test_timeout_ms),
                                    priority_names,
                                    priority_values,
                                    BexExternalValue::String(fail_fast.as_str().into()),
                                    BexExternalValue::Float(invocation.fail_fast_ratio),
                                ],
                                call_ctx,
                                true,
                            );
                            let run_res =
                                poll_with_periodic_logs(run_fut, log_output, logger.as_ref()).await;
                            match run_res {
                                Ok(val) => (pos, AsyncOutcome::RunValue(Box::new(val))),
                                Err(e) => (
                                    pos,
                                    AsyncOutcome::RunErr(format!("run_filtered failed: {e}")),
                                ),
                            }
                        }
                    });
                }
                while let Some(res) = join_set.join_next().await {
                    if let Ok((pos, outcome)) = res {
                        async_outcomes[pos] = Some(outcome);
                    }
                }
            });

            // Finalize and shutdown this chunk's engines in canonical package order.
            for (item, outcome_slot) in prepared.into_iter().zip(async_outcomes) {
                let mut part = TestReport {
                    why: item.precomputed.why,
                    ..Default::default()
                };
                let engine = match item.engine {
                    Ok(e) => e,
                    Err(err) => {
                        crate::reporter::print_anyhow_error(&err);
                        results.push((item.name, item.label, item.list, ExitCode::Failure, part));
                        continue;
                    }
                };
                let outcome = outcome_slot.unwrap_or_else(|| {
                    AsyncOutcome::CompileErr(anyhow!("concurrent test task panicked"))
                });
                let shutdown = |proc_status: bex_engine::ProcessStatus| -> usize {
                    crate::shutdown::shutdown_engine(
                        rt,
                        &engine,
                        reporter,
                        proc_status,
                        self.shutdown.shutdown_timeout,
                    );
                    if let Some(error) = engine.initial_cloud_authorization_error() {
                        crate::reporter::print_error(format_args!("{error}"));
                        return item.unhandled.load(Ordering::SeqCst).saturating_add(1);
                    }
                    item.unhandled.load(Ordering::SeqCst)
                };

                let exit = match outcome {
                    AsyncOutcome::CompileErr(e) => {
                        crate::reporter::print_anyhow_error(&e);
                        shutdown(bex_engine::ProcessStatus::Error);
                        ExitCode::Failure
                    }
                    AsyncOutcome::DiscoveryErr(e) => {
                        crate::reporter::print_error(format_args!("testset discovery failed: {e}"));
                        shutdown(bex_engine::ProcessStatus::Error);
                        ExitCode::Failure
                    }
                    AsyncOutcome::RetainErr(e) => {
                        crate::reporter::print_error(format_args!("{e}"));
                        shutdown(bex_engine::ProcessStatus::Error);
                        ExitCode::Failure
                    }
                    AsyncOutcome::UnexpectedRegistry(ty) => {
                        reporter.warning(format_args!("unexpected testing.registry result: {ty}"));
                        let mut summary = TestSummary::default();
                        let unhandled = shutdown(bex_engine::ProcessStatus::Success);
                        if item.list {
                            if unhandled != 0 {
                                ExitCode::Failure
                            } else {
                                ExitCode::Success
                            }
                        } else {
                            let mut command_failed = false;
                            if unhandled != 0 {
                                summary.failed += unhandled;
                                summary.total += unhandled;
                                command_failed = true;
                                summary.outcome = "fail".to_owned();
                            }
                            finalize_test_report(
                                summary,
                                command_failed,
                                &item.priorities,
                                &mut part,
                            )
                        }
                    }
                    AsyncOutcome::ListErr(e) => {
                        crate::reporter::print_error(format_args!("failed to list tests: {e}"));
                        shutdown(bex_engine::ProcessStatus::Error);
                        ExitCode::Failure
                    }
                    AsyncOutcome::Listed(names) => {
                        if shutdown(bex_engine::ProcessStatus::Success) != 0 {
                            ExitCode::Failure
                        } else {
                            let st = list_tests(names, &mut part);
                            attach_priorities(&mut part, &item.priorities);
                            st
                        }
                    }
                    AsyncOutcome::Empty => {
                        let unhandled = shutdown(bex_engine::ProcessStatus::Success);
                        if item.list {
                            if unhandled != 0 {
                                ExitCode::Failure
                            } else {
                                ExitCode::Success
                            }
                        } else {
                            let mut summary = TestSummary::default();
                            let mut command_failed = false;
                            if unhandled != 0 {
                                summary.failed += unhandled;
                                summary.total += unhandled;
                                command_failed = true;
                                summary.outcome = "fail".to_owned();
                            }
                            finalize_test_report(
                                summary,
                                command_failed,
                                &item.priorities,
                                &mut part,
                            )
                        }
                    }
                    AsyncOutcome::RunErr(e) => {
                        crate::reporter::print_error(format_args!("{e}"));
                        let mut summary = TestSummary {
                            failed: 1,
                            total: 1,
                            ..Default::default()
                        };
                        let unhandled = shutdown(bex_engine::ProcessStatus::Error);
                        summary.failed += unhandled;
                        summary.total += unhandled;
                        summary.outcome = "fail".to_owned();
                        finalize_test_report(summary, true, &item.priorities, &mut part)
                    }
                    AsyncOutcome::RunValue(value) => {
                        let mut summary = TestSummary::default();
                        let mut command_failed = match parse_flat_report(&value) {
                            Some(flat) => consume_flat_report(flat, &mut part, &mut summary),
                            None => {
                                crate::reporter::print_error("could not read the test report");
                                summary.failed += 1;
                                summary.total += 1;
                                true
                            }
                        };
                        let proc_status = if summary.failed == 0 {
                            bex_engine::ProcessStatus::Success
                        } else {
                            bex_engine::ProcessStatus::Error
                        };
                        let unhandled = shutdown(proc_status);
                        if unhandled != 0 {
                            summary.failed += unhandled;
                            summary.total += unhandled;
                            command_failed = true;
                            summary.outcome = "fail".to_owned();
                        }
                        finalize_test_report(summary, command_failed, &item.priorities, &mut part)
                    }
                };
                results.push((item.name, item.label, item.list, exit, part));
            }
        }
        results
    }
}

/// Impact selection result precomputed once per package in a workspace run.
struct PrecomputedImpact {
    selected: Option<baml_test_impact::SelectedTests>,
    fail_fast: FailFast,
    why: Vec<WhyPackage>,
    tier2_guards: Vec<crate::rust::impact::DiscoveryInputGuard>,
}

impl PrecomputedImpact {
    fn invalidate_if_stale(&mut self, fail_fast_explicit: bool, reporter: &Reporter) {
        if self.selected.is_some() && !tier2_guards_fresh(&self.tier2_guards) {
            self.selected = None;
            replace_why_with_stale_fallback(&mut self.why);
            if !fail_fast_explicit {
                self.fail_fast = FailFast::Off;
            }
            reporter.warning(STALE_TIER2_FALLBACK_WARNING);
        }
    }
}

struct WorkspacePlanInput<'a> {
    resolved_idx: usize,
    root: baml_db::SourceRoot,
    name: &'a str,
    resolved: &'a ResolvedProject,
    invocation: &'a TestInvocation,
    allow_tier2_build: bool,
}

/// Poll `future` to completion while draining `logger` every 50ms (matching
/// `LogOutput::block_on`) so long-running batched VM packages emit logs live
/// and never overflow the bounded trace-logger buffer.
async fn poll_with_periodic_logs<T>(
    future: impl std::future::Future<Output = T>,
    log_output: LogOutput,
    logger: Option<&TraceLogger>,
) -> T {
    let Some(logger) = logger else {
        return future.await;
    };
    tokio::pin!(future);
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(50));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            result = &mut future => {
                log_output.print(Some(logger));
                return result;
            }
            _ = interval.tick() => log_output.print(Some(logger)),
        }
    }
}

fn world_has_throwing_init(
    diagnostics: &baml_db::ProjectDiagnostics,
    db: &baml_db::ProjectDatabase,
    root: baml_db::SourceRoot,
) -> bool {
    let world_file_ids: std::collections::HashSet<_> =
        baml_db::baml_compiler2_hir::package::world_files(db, root)
            .iter()
            .map(|f| f.file_id(db))
            .collect();
    diagnostics.iter().any(|d| {
        d.id == baml_db::baml_compiler_diagnostics::DiagnosticId::InitThrowNotHandled
            && d.primary_span()
                .is_none_or(|span| world_file_ids.contains(&span.file_id))
    })
}

/// True when a package can safely skip compilation and execution with 0 tests:
/// `$init` cannot throw/panic, no global reaches `testing.registry`, and either
/// the package declares 0 tests or incremental selection pruned every site.
fn can_short_circuit_package(
    has_throwing_init: bool,
    facts: baml_test_impact::StaticTestFacts,
    selected: Option<&baml_test_impact::SelectedTests>,
) -> bool {
    if has_throwing_init
        || facts.has_dynamic_test_registration
        || facts.has_potentially_failing_init
    {
        return false;
    }
    facts.test_decl_count == 0 || selected.is_some_and(|s| s.sites.is_empty())
}

fn resolved_sources(resolved: &ResolvedProject) -> Vec<(String, String)> {
    let root = &resolved.package.root;
    resolved
        .package
        .files
        .iter()
        .map(|(path, content)| {
            let rel = path.strip_prefix(root).unwrap_or(path);
            (rel.to_string_lossy().into_owned(), content.clone())
        })
        .collect()
}

/// Emit single-package selection output and return the narrowed `SelectedTests`
/// together with any Tier 2 discovery input guards.
#[allow(clippy::too_many_arguments)]
fn apply_single_impact_selection(
    mut impact: crate::since::Impact,
    invocation: &TestInvocation,
    fail_fast: &mut FailFast,
    fail_fast_explicit: bool,
    reporter: &Reporter,
    package: Option<&str>,
    since_explicit: bool,
    why_out: Option<&mut Vec<WhyPackage>>,
) -> (
    Option<baml_test_impact::SelectedTests>,
    Vec<crate::rust::impact::DiscoveryInputGuard>,
) {
    impact.verify_tier2_freshness();
    let in_package = package.map_or_else(String::new, |name| format!(" of `{name}`"));
    match impact.selection {
        baml_test_impact::Selection::All { reasons } => {
            if let Some(why) = why_out {
                why.push(WhyPackage {
                    package: package.map(str::to_owned),
                    since: impact.rev.clone(),
                    fallback_reasons: reasons.clone(),
                    selected: Vec::new(),
                    blockers: Vec::new(),
                });
            }
            if impact.uses_others && !since_explicit {
                crate::reporter::print_note(format_args!(
                    "Selected every test{in_package}, because it uses code of other packages"
                ));
            } else {
                for reason in reasons {
                    reporter.warning(format_args!(
                        "running every test{in_package}, since changes since `{}` cannot be narrowed: {reason}",
                        impact.rev
                    ));
                }
            }
            if !fail_fast_explicit {
                *fail_fast = FailFast::Off;
            }
            (None, Vec::new())
        }
        baml_test_impact::Selection::Some(selected) => {
            if let Some(why) = why_out {
                why.push(build_why_package(
                    package,
                    &impact.rev,
                    &selected,
                    &impact.assumptions,
                    invocation,
                ));
            }
            if package.is_none() || selected.total > 0 || !selected.sites.is_empty() {
                crate::reporter::print_note(format_args!(
                    "Selected {} of {} test declarations{in_package} affected by changes since `{}`{}{}; `baml test --all` runs every test",
                    selected.selected_count(),
                    selected.total,
                    impact.rev,
                    reason_breakdown(&selected.reasons),
                    impact
                        .assumptions
                        .describe()
                        .map_or_else(String::new, |note| format!(", {note}")),
                ));
            }
            if let Some(warning) = avoidable_selection(&selected, &impact.assumptions, invocation) {
                reporter.warning(warning);
            }
            (Some(selected), impact.tier2_guards)
        }
    }
}

struct WorkspaceFallbackEntry {
    resolved_idx: usize,
    name: String,
    implicit_others: bool,
    rev: String,
    reason: String,
}

struct WorkspaceNarrowedEntry {
    resolved_idx: usize,
    name: String,
    rev: String,
    selected: baml_test_impact::SelectedTests,
    assumptions: baml_test_impact::Assumptions,
    invocation: TestInvocation,
}

#[derive(Default)]
struct ComputedWorkspacePlan {
    precomputed: std::collections::HashMap<usize, PrecomputedImpact>,
    static_facts: std::collections::HashMap<usize, baml_test_impact::StaticTestFacts>,
    errors: std::collections::HashMap<usize, anyhow::Error>,
    fallbacks: Vec<WorkspaceFallbackEntry>,
    narrowed: Vec<WorkspaceNarrowedEntry>,
}

impl ComputedWorkspacePlan {
    /// Replace any previously stored summary entries for `resolved_idx` with
    /// those from an upgraded single-slot Tier 2 plan.
    fn replace_slot_summary(&mut self, resolved_idx: usize, upgraded: Self) {
        self.fallbacks.retain(|fb| fb.resolved_idx != resolved_idx);
        self.narrowed.retain(|n| n.resolved_idx != resolved_idx);
        self.fallbacks.extend(upgraded.fallbacks);
        self.narrowed.extend(upgraded.narrowed);
    }

    /// Emit deduplicated fallback warnings and ONE aggregated selection summary
    /// restricted to packages in `included_resolved_indices` (so packages
    /// deferred to a later wave are never printed twice).
    fn emit_summary(
        &self,
        included_resolved_indices: &std::collections::HashSet<usize>,
        reporter: &Reporter,
    ) {
        let mut grouped_fallbacks: std::collections::BTreeMap<(bool, String, String), Vec<&str>> =
            std::collections::BTreeMap::new();
        for fb in &self.fallbacks {
            if included_resolved_indices.contains(&fb.resolved_idx) {
                grouped_fallbacks
                    .entry((fb.implicit_others, fb.rev.clone(), fb.reason.clone()))
                    .or_default()
                    .push(fb.name.as_str());
            }
        }
        for ((implicit_others, rev, reason), pkgs) in grouped_fallbacks {
            let pkg_list = pkgs
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ");
            if implicit_others {
                crate::reporter::print_note(format_args!(
                    "Selected every test of {pkg_list}, because they use code of other packages"
                ));
            } else {
                reporter.warning(format_args!(
                    "running every test of {pkg_list}, since changes since `{rev}` cannot be narrowed: {reason}"
                ));
            }
        }

        let narrowed_entries: Vec<&WorkspaceNarrowedEntry> = self
            .narrowed
            .iter()
            .filter(|e| included_resolved_indices.contains(&e.resolved_idx))
            .collect();
        if !narrowed_entries.is_empty() {
            let mut rev_order: Vec<&str> = Vec::new();
            let mut by_rev: std::collections::HashMap<&str, Vec<&WorkspaceNarrowedEntry>> =
                std::collections::HashMap::new();
            for &entry in &narrowed_entries {
                if !by_rev.contains_key(entry.rev.as_str()) {
                    rev_order.push(entry.rev.as_str());
                }
                by_rev.entry(entry.rev.as_str()).or_default().push(entry);
            }
            for rev in rev_order {
                let entries = &by_rev[rev];
                let sel_total: usize = entries.iter().map(|e| e.selected.selected_count()).sum();
                let decl_total: usize = entries.iter().map(|e| e.selected.total).sum();
                let scope_label = if entries.len() == 1 {
                    format!(" of `{}`", entries[0].name)
                } else {
                    format!(" across {} packages", entries.len())
                };
                let breakdown =
                    reason_breakdown_iter(entries.iter().flat_map(|e| e.selected.reasons.values()));
                let assumptions_note = {
                    let mut notes: Vec<String> = entries
                        .iter()
                        .filter_map(|e| e.assumptions.describe())
                        .collect();
                    notes.sort();
                    notes.dedup();
                    if notes.is_empty() {
                        String::new()
                    } else {
                        format!(", {}", notes.join("; "))
                    }
                };
                crate::reporter::print_note(format_args!(
                    "Selected {sel_total} of {decl_total} test declarations{scope_label} affected by changes since `{rev}`{breakdown}{assumptions_note}; `baml test --all` runs every test"
                ));
            }

            let avoid_refs: Vec<(
                &baml_test_impact::SelectedTests,
                &baml_test_impact::Assumptions,
                &TestInvocation,
            )> = narrowed_entries
                .iter()
                .map(|e| (&e.selected, &e.assumptions, &e.invocation))
                .collect();
            if let Some(warning) = avoidable_selection_many(&avoid_refs) {
                reporter.warning(warning);
            }
        }
    }
}

/// Run ONE [`crate::since::analyze_workspace`] pass across all valid workspace
/// packages and compute `StaticTestFacts` for non-`--since` packages too,
/// returning raw summary entries for wave-scoped emission via
/// [`ComputedWorkspacePlan::emit_summary`].
fn compute_workspace_impacts(
    db: &baml_db::ProjectDatabase,
    items: &[WorkspacePlanInput<'_>],
) -> Result<ComputedWorkspacePlan> {
    let mut requests = Vec::new();
    let mut non_since_roots = Vec::new();
    for item in items {
        if let Some(rev) = item.invocation.since.as_deref()
            && item.invocation.narrow
        {
            let mut rust_ctx = rust_since_context(item.invocation);
            if let Some(ctx) = rust_ctx.as_mut() {
                ctx.allow_tier2_build = item.allow_tier2_build;
            }
            requests.push(crate::since::PackageImpactRequest {
                root: item.root,
                resolved: item.resolved.clone(),
                rev: rev.to_string(),
                assumptions: item.invocation.assumptions.clone(),
                rust_ctx,
            });
        } else {
            non_since_roots.push(item.root);
        }
    }

    let mut ws_result = if !requests.is_empty() {
        crate::since::analyze_workspace(db, &requests)?
    } else {
        crate::since::WorkspaceImpactResult {
            per_package: std::collections::HashMap::new(),
            per_package_errors: std::collections::HashMap::new(),
            static_facts: std::collections::HashMap::new(),
        }
    };

    if !non_since_roots.is_empty() {
        baml_db::prime_inference_parallel(db);
        let graph = baml_test_impact::WorkspaceImpactGraph::build(
            db,
            &non_since_roots,
            &baml_test_impact::RustImpact::default(),
        );
        for &sr in &non_since_roots {
            ws_result.static_facts.insert(sr, graph.static_facts(sr));
        }
    }

    let mut plan = ComputedWorkspacePlan::default();

    for item in items {
        let facts = ws_result.static_facts.get(&item.root).copied();
        if let Some(f) = facts {
            plan.static_facts.insert(item.resolved_idx, f);
        }
        if let Some(err) = ws_result.per_package_errors.remove(&item.root) {
            plan.errors.insert(item.resolved_idx, err);
            continue;
        }
        let Some(mut impact) = ws_result.per_package.remove(&item.root) else {
            plan.precomputed.insert(
                item.resolved_idx,
                PrecomputedImpact {
                    selected: None,
                    fail_fast: item.invocation.fail_fast,
                    why: Vec::new(),
                    tier2_guards: Vec::new(),
                },
            );
            continue;
        };
        impact.verify_tier2_freshness();

        let mut fail_fast = item.invocation.fail_fast;
        let mut why = Vec::new();
        let pkg_label = item.invocation.package.as_deref();
        match impact.selection {
            baml_test_impact::Selection::All { reasons } => {
                if item.invocation.why {
                    why.push(WhyPackage {
                        package: pkg_label.map(str::to_owned),
                        since: impact.rev.clone(),
                        fallback_reasons: reasons.clone(),
                        selected: Vec::new(),
                        blockers: Vec::new(),
                    });
                }
                // Omit fallback warnings for 0-declaration libraries that cannot
                // register dynamic tests.
                let has_tests =
                    facts.is_none_or(|f| f.test_decl_count > 0 || f.has_dynamic_test_registration);
                if has_tests {
                    let implicit_others = impact.uses_others && !item.invocation.since_explicit;
                    if implicit_others {
                        plan.fallbacks.push(WorkspaceFallbackEntry {
                            resolved_idx: item.resolved_idx,
                            name: item.name.to_string(),
                            implicit_others: true,
                            rev: impact.rev.clone(),
                            reason: String::new(),
                        });
                    } else {
                        for reason in reasons {
                            plan.fallbacks.push(WorkspaceFallbackEntry {
                                resolved_idx: item.resolved_idx,
                                name: item.name.to_string(),
                                implicit_others: false,
                                rev: impact.rev.clone(),
                                reason,
                            });
                        }
                    }
                }
                if !item.invocation.fail_fast_explicit {
                    fail_fast = FailFast::Off;
                }
                plan.precomputed.insert(
                    item.resolved_idx,
                    PrecomputedImpact {
                        selected: None,
                        fail_fast,
                        why,
                        tier2_guards: Vec::new(),
                    },
                );
            }
            baml_test_impact::Selection::Some(selected) => {
                if item.invocation.why {
                    why.push(build_why_package(
                        pkg_label,
                        &impact.rev,
                        &selected,
                        &impact.assumptions,
                        item.invocation,
                    ));
                }
                if selected.total > 0 || !selected.sites.is_empty() {
                    plan.narrowed.push(WorkspaceNarrowedEntry {
                        resolved_idx: item.resolved_idx,
                        name: item.name.to_string(),
                        rev: impact.rev,
                        selected: selected.clone(),
                        assumptions: impact.assumptions,
                        invocation: item.invocation.clone(),
                    });
                }
                plan.precomputed.insert(
                    item.resolved_idx,
                    PrecomputedImpact {
                        selected: Some(selected),
                        fail_fast,
                        why,
                        tier2_guards: impact.tier2_guards,
                    },
                );
            }
        }
    }

    Ok(plan)
}

const NATIVE_TEST_DRIVER_FN: &str = "__baml_native_test_driver__";
const WORKSPACE_NATIVE_TEST_DRIVER_FN: &str = "__baml_workspace_test_driver__";

/// Per-run collision-free delimiter framing for the native test driver.
#[derive(Debug, Clone)]
struct NativeTestFraming {
    begin_tag: String,
    end_tag: String,
    record_sep: String,
    field_sep: String,
}

impl NativeTestFraming {
    fn fresh() -> Self {
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        Self {
            begin_tag: format!("__BAML_NT_BEGIN_{nonce}__"),
            end_tag: format!("__BAML_NT_END_{nonce}__"),
            record_sep: format!("__BAML_NT_REC_{nonce}__"),
            field_sep: format!("__BAML_NT_FLD_{nonce}__"),
        }
    }

    fn read_payload_from<R: std::io::BufRead>(
        &self,
        reader: &mut R,
    ) -> std::io::Result<Option<String>> {
        let mut line_buf = Vec::new();
        let mut captured = String::new();
        // 0 = before begin marker, 1 = capturing inside markers, 2 = completed
        let mut state = 0u8;

        loop {
            line_buf.clear();
            let n = reader.read_until(b'\n', &mut line_buf)?;
            if n == 0 {
                break;
            }
            if state == 2 {
                // Drain remaining stdout without retaining it so the child exits cleanly.
                continue;
            }
            let line = String::from_utf8_lossy(&line_buf);
            if state == 0 {
                if let Some((_, after_begin)) = line.split_once(&self.begin_tag) {
                    if let Some((payload, _)) = after_begin.split_once(&self.end_tag) {
                        captured.push_str(payload);
                        state = 2;
                    } else {
                        captured.push_str(after_begin);
                        state = 1;
                    }
                }
            } else if let Some((before_end, _)) = line.split_once(&self.end_tag) {
                captured.push_str(before_end);
                state = 2;
            } else {
                captured.push_str(&line);
            }
        }

        if state == 2 {
            Ok(Some(captured))
        } else {
            Ok(None)
        }
    }

    /// Streams multiple ordered framed payloads from a single unified native
    /// test binary, ignoring unrelated stdout noise before, between, or after
    /// framed payloads and handling both single-line and multi-line layouts.
    fn read_multi_payloads_from<R: std::io::BufRead>(
        framings: &[Self],
        reader: &mut R,
    ) -> std::io::Result<Vec<Option<String>>> {
        let mut results = vec![None; framings.len()];
        let mut line_buf = Vec::new();
        let mut captured = String::new();
        let mut idx = 0usize;
        let mut capturing = false;

        loop {
            line_buf.clear();
            let n = reader.read_until(b'\n', &mut line_buf)?;
            if n == 0 {
                break;
            }
            if idx >= framings.len() {
                // Drain remaining stdout so the child exits cleanly.
                continue;
            }
            let line = String::from_utf8_lossy(&line_buf);
            let mut rest = line.as_ref();
            while idx < framings.len() && !rest.is_empty() {
                if !capturing {
                    if let Some((_, after_begin)) = rest.split_once(&framings[idx].begin_tag) {
                        captured.clear();
                        capturing = true;
                        rest = after_begin;
                    } else {
                        break;
                    }
                } else if let Some((before_end, after_end)) =
                    rest.split_once(&framings[idx].end_tag)
                {
                    captured.push_str(before_end);
                    results[idx] = Some(std::mem::take(&mut captured));
                    capturing = false;
                    idx += 1;
                    rest = after_end;
                } else {
                    captured.push_str(rest);
                    break;
                }
            }
        }

        Ok(results)
    }

    #[cfg(test)]
    fn extract_payload<'a>(&self, stdout: &'a str) -> Option<&'a str> {
        let (_, after_begin) = stdout.split_once(&self.begin_tag)?;
        let (payload, _) = after_begin.split_once(&self.end_tag)?;
        Some(payload)
    }
}

fn synthetic_test_driver_fn_name(sources: &[(PathBuf, String)]) -> String {
    let mut suffix = 0usize;
    loop {
        let candidate = match suffix {
            0 => NATIVE_TEST_DRIVER_FN.to_string(),
            n => format!("{NATIVE_TEST_DRIVER_FN}{n}"),
        };
        if !sources.iter().any(|(_, text)| text.contains(&candidate)) {
            return candidate;
        }
        suffix += 1;
    }
}

fn record_runner_crash(report: &mut TestReport, reason: String) {
    report.summary = Some(TestSummary {
        outcome: "fail".to_string(),
        passed: 0,
        failed: 1,
        tolerated: 0,
        skipped: 0,
        skipped_unknown: false,
        total: 1,
        messages: vec![reason],
        command_failed: true,
    });
}

fn synthetic_test_driver_path(root: &Path, occupied: &[PathBuf]) -> PathBuf {
    let mut suffix = 0usize;
    loop {
        let filename = match suffix {
            0 => "__baml_native_test_driver__.baml".to_string(),
            n => format!("__baml_native_test_driver_{n}__.baml"),
        };
        let candidate = root.join(filename);
        if !occupied.iter().any(|p| p == &candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

fn baml_float_literal(value: f64) -> String {
    let finite = if value.is_finite() { value } else { 0.0 };
    let rendered = format!("{finite:?}");
    if rendered.contains('.') || rendered.contains('e') || rendered.contains('E') {
        rendered
    } else {
        format!("{rendered}.0")
    }
}

/// Whether a package's own sources (or its non-stdlib dependencies) directly
/// inspect `reflect.Package.root()`, `reflect.Package.current()`, or
/// `testing.registry()` and therefore must run in an isolated single-package
/// binary where the package itself is the program root and its synthetic driver
/// is hidden via `SourceRoot::test_driver`.
fn package_needs_isolated_native_runner(resolved: &ResolvedProject) -> bool {
    resolved
        .package
        .files
        .iter()
        .chain(
            resolved
                .dependencies
                .iter()
                .flat_map(|dep| dep.files.iter()),
        )
        .any(|(_, text)| source_mentions_reflection_api(text))
}

/// Token-based check for `Package.root`, `Package.current`, or
/// `testing.registry` that ignores whitespace, comments, and string literals
/// (e.g. `reflect.Package . root()` or `let url = "https://x"; Package.root()`).
fn source_mentions_reflection_api(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut prev_prev: Option<&str> = None;
    let mut prev: Option<&str> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Skip `//` line comments.
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Skip `/* ... */` block comments.
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        // Skip double-quoted string literals `"..."` (so `//` inside URLs does
        // not swallow the rest of the line and strings do not false-positive).
        if b == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            prev_prev = prev;
            prev = None;
            continue;
        }
        // Skip raw string literals `#"..."#` (one or more `#` followed by `"`).
        if b == b'#' {
            let mut hashes = 0usize;
            while i + hashes < bytes.len() && bytes[i + hashes] == b'#' {
                hashes += 1;
            }
            if i + hashes < bytes.len() && bytes[i + hashes] == b'"' {
                i += hashes + 1;
                while i < bytes.len() {
                    if bytes[i] == b'"'
                        && i + 1 + hashes <= bytes.len()
                        && bytes[i + 1..i + 1 + hashes].iter().all(|&c| c == b'#')
                    {
                        i += 1 + hashes;
                        break;
                    }
                    i += 1;
                }
                prev_prev = prev;
                prev = None;
                continue;
            }
        }
        let tok = if b == b'.' {
            i += 1;
            "."
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            &text[start..i]
        } else {
            i += 1;
            ""
        };
        if prev == Some(".")
            && matches!(
                (prev_prev, tok),
                (Some("Package"), "root" | "current") | (Some("testing"), "registry")
            )
        {
            return true;
        }
        prev_prev = prev;
        prev = if tok.is_empty() { None } else { Some(tok) };
    }
    false
}

fn unique_harness_dir(base: &Path, occupied: &[PathBuf]) -> PathBuf {
    let mut suffix = 0usize;
    loop {
        let name = match suffix {
            0 => "__baml_workspace_test_harness__".to_string(),
            n => format!("__baml_workspace_test_harness_{n}__"),
        };
        let candidate = base.join(name);
        let canonical = baml_db::canonicalize_lossy(&candidate);
        if !occupied
            .iter()
            .any(|p| baml_db::canonicalize_lossy(p) == canonical)
        {
            return candidate;
        }
        suffix += 1;
    }
}

fn render_workspace_native_harness(
    entries: &[(&str, &str, bool)],
    max_parallel_pkgs: usize,
) -> String {
    use std::fmt::Write as _;

    if max_parallel_pkgs >= 2 && entries.len() >= 2 && entries.iter().all(|&(_, _, stop)| !stop) {
        let mut body = String::new();
        for (wave_idx, chunk) in entries.chunks(max_parallel_pkgs).enumerate() {
            if chunk.len() == 1 {
                let (edge_name, fn_name, _) = chunk[0];
                let _ = writeln!(body, "    let __w_{wave_idx} = {edge_name}.{fn_name}();");
                let _ = writeln!(body, "    __parts.push(__w_{wave_idx}.0);");
            } else {
                let _ = writeln!(body, "    let __futs_{wave_idx} = [");
                for &(edge_name, fn_name, _) in chunk {
                    let _ = writeln!(body, "        spawn {{ {edge_name}.{fn_name}() }},");
                }
                let _ = writeln!(body, "    ];");
                let _ = writeln!(
                    body,
                    "    let __res_{wave_idx} = await baml.future.all(__futs_{wave_idx});"
                );
                let _ = writeln!(body, "    for (let __r in __res_{wave_idx}) {{");
                let _ = writeln!(body, "        __parts.push(__r.0);");
                let _ = writeln!(body, "    }}");
            }
        }
        return format!(
            "\
function {WORKSPACE_NATIVE_TEST_DRIVER_FN}() -> string {{
    let __parts: string[] = [];
{body}    __parts.join(\"\\n\")
}}
"
        );
    }

    let mut body = String::new();
    for (idx, &(edge_name, fn_name, stop_on_failure)) in entries.iter().enumerate() {
        let _ = writeln!(body, "    let __r_{idx} = {edge_name}.{fn_name}();");
        let _ = writeln!(body, "    __parts.push(__r_{idx}.0);");
        if stop_on_failure {
            let _ = writeln!(
                body,
                "    if (__r_{idx}.1) {{ return __parts.join(\"\\n\"); }}"
            );
        }
    }
    format!(
        "\
function {WORKSPACE_NATIVE_TEST_DRIVER_FN}() -> string {{
    let __parts: string[] = [];
{body}    __parts.join(\"\\n\")
}}
"
    )
}

type RetainSitesArg<'a> = (
    &'a [String],
    &'a std::collections::BTreeMap<String, Vec<String>>,
    Option<&'a [String]>,
);

#[allow(clippy::too_many_arguments)]
fn render_native_test_driver(
    driver_fn_name: &str,
    framing: &NativeTestFraming,
    invocation: &TestInvocation,
    retain_sites: Option<RetainSitesArg<'_>>,
    priorities: &[(String, f64)],
    max_concurrency: i64,
    test_timeout_ms: i64,
    fail_fast: FailFast,
) -> String {
    render_native_test_driver_with_mode(
        driver_fn_name,
        framing,
        invocation,
        retain_sites,
        priorities,
        max_concurrency,
        test_timeout_ms,
        fail_fast,
        false,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_native_test_driver_with_mode(
    driver_fn_name: &str,
    framing: &NativeTestFraming,
    invocation: &TestInvocation,
    retain_sites: Option<RetainSitesArg<'_>>,
    priorities: &[(String, f64)],
    max_concurrency: i64,
    test_timeout_ms: i64,
    fail_fast: FailFast,
    use_current_package: bool,
    return_failed_flag: bool,
) -> String {
    use std::fmt::Write as _;

    fn json_str(s: &str) -> String {
        serde_json::to_string(s).expect("string serializes")
    }
    fn json_strs(items: &[String]) -> String {
        serde_json::to_string(items).expect("string slice serializes")
    }
    let prio_names: Vec<String> = priorities.iter().map(|(id, _)| id.clone()).collect();
    let prio_vals: Vec<String> = priorities
        .iter()
        .map(|&(_, p)| baml_float_literal(p))
        .collect();

    let retain_block = match retain_sites {
        Some((sites, nested_only, known)) => {
            let known_lit = known.map_or_else(|| "null".to_string(), json_strs);
            if nested_only.is_empty() {
                format!(
                    "    let __sites: string[] = {};\n    let __known: string[]? = {known_lit};\n    reg.retain_sites(__sites, __known);\n",
                    json_strs(sites),
                )
            } else {
                let mut entries = String::new();
                for (parent_site, kept) in nested_only {
                    let _ = writeln!(
                        entries,
                        "        {}: {},",
                        json_str(parent_site),
                        json_strs(kept)
                    );
                }
                format!(
                    "    let __sites: string[] = {};\n    let __nested_only: map<string, string[]> = {{\n{entries}    }};\n    let __known: string[]? = {known_lit};\n    reg.retain_site_tree(__sites, __nested_only, __known);\n",
                    json_strs(sites),
                )
            }
        }
        None => String::new(),
    };

    let body = if invocation.list {
        "\
    let __ranked = reg.list_filtered_ranked(__p_inc, __p_exc, __c_inc, __c_exc, __prio_names, __prio_vals);
    let __names = __ranked.0;
    let __prios = __ranked.1;
    for (let __name in __names) {
        let __p_str = match (__prios.get(__name)) {
            let __v: float => `${__v}`,
            null => \"\",
        };
        __out.push(`L${__fsep}${__name}${__fsep}${__p_str}`);
    }\n"
            .to_string()
    } else {
        let mut loops = String::new();
        for (tag, names_field, ms_field) in [
            ("P", "passed_names", "passed_ms"),
            ("T", "tolerated_names", "tolerated_ms"),
            ("F", "failed_names", "failed_ms"),
        ] {
            let _ = write!(
                loops,
                "\
    let __i_{tag} = 0;
    while (__i_{tag} < __flat.{names_field}.length()) {{
        let __n = __flat.{names_field}[__i_{tag}];
        let __ms = if (__i_{tag} < __flat.{ms_field}.length()) {{ `${{__flat.{ms_field}[__i_{tag}]}}` }} else {{ \"\" }};
        __out.push(`{tag}${{__fsep}}${{__n}}${{__fsep}}${{__ms}}`);
        __i_{tag} = __i_{tag} + 1;
    }}\n"
            );
        }
        format!(
            "\
    let __flat = reg.run_filtered(__p_inc, __p_exc, __c_inc, __c_exc, {max_concurrency}, {test_timeout_ms}, __prio_names, __prio_vals, {}, {});
    __out.push(`S${{__fsep}}${{__flat.outcome}}${{__fsep}}${{__flat.passed}}${{__fsep}}${{__flat.failed}}${{__fsep}}${{__flat.tolerated}}${{__fsep}}${{__flat.total}}${{__fsep}}${{__flat.skipped_names_known}}`);
{loops}    for (let __sk in __flat.skipped_names) {{
        __out.push(`K${{__fsep}}${{__sk}}`);
    }}
    for (let __msg in __flat.messages) {{
        __out.push(`M${{__fsep}}${{__msg}}`);
    }}
    for (let (let __pk, let __pv) in __flat.priorities.entries()) {{
        __out.push(`R${{__fsep}}${{__pk}}${{__fsep}}${{__pv}}`);
    }}\n",
            json_str(fail_fast.as_str()),
            baml_float_literal(invocation.fail_fast_ratio),
        )
    };

    let reg_expr = if use_current_package {
        "testing.registry(package = reflect.Package.current())"
    } else {
        "testing.registry()"
    };
    let ret_ty = if return_failed_flag {
        "(string, bool)"
    } else {
        "string"
    };
    let ret_expr = if return_failed_flag {
        if invocation.list {
            "(__out.join(__rsep), false)"
        } else {
            "(__out.join(__rsep), __flat.outcome != \"pass\")"
        }
    } else {
        "__out.join(__rsep)"
    };

    format!(
        "\
function {driver_fn_name}() -> {ret_ty} {{
    let reg = {reg_expr};
{retain_block}    let __p_inc: string[] = {};
    let __p_exc: string[] = {};
    let __c_inc: string[] = {};
    let __c_exc: string[] = {};
    let __prio_names: string[] = {};
    let __prio_vals: float[] = [{}];
    let __fsep: string = {};
    let __rsep: string = {};
    let __out: string[] = [];
    __out.push({});
{body}    __out.push({});
    {ret_expr}
}}
",
        json_strs(&invocation.profile_include),
        json_strs(&invocation.profile_exclude),
        json_strs(&invocation.cli_include),
        json_strs(&invocation.cli_exclude),
        json_strs(&prio_names),
        prio_vals.join(", "),
        json_str(&framing.field_sep),
        json_str(&framing.record_sep),
        json_str(&framing.begin_tag),
        json_str(&framing.end_tag),
    )
}

fn parse_native_list_payload(
    payload: &str,
    framing: &NativeTestFraming,
) -> Result<Vec<TestResult>> {
    let mut results = Vec::new();
    for record in payload.split(&framing.record_sep) {
        if record.is_empty() {
            continue;
        }
        let fields: Vec<&str> = record.split(&framing.field_sep).collect();
        if fields.first().copied() != Some("L") || fields.len() < 3 {
            anyhow::bail!("malformed native test list record");
        }
        let priority = if fields[2].is_empty() {
            None
        } else {
            fields[2].parse::<f64>().ok()
        };
        results.push(TestResult {
            package: None,
            id: fields[1].to_string(),
            status: None,
            duration_ms: None,
            priority,
        });
    }
    Ok(results)
}

fn parse_native_flat_report_payload(
    payload: &str,
    framing: &NativeTestFraming,
) -> Result<FlatReport> {
    let mut outcome: Option<String> = None;
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut tolerated = 0usize;
    let mut total = 0usize;
    let mut skipped_unknown = false;
    let mut passed_names = Vec::new();
    let mut failed_names = Vec::new();
    let mut tolerated_names = Vec::new();
    let mut skipped_names = Vec::new();
    let mut passed_ms = Vec::new();
    let mut failed_ms = Vec::new();
    let mut tolerated_ms = Vec::new();
    let mut messages = Vec::new();
    let mut priorities = std::collections::HashMap::new();

    for record in payload.split(&framing.record_sep) {
        if record.is_empty() {
            continue;
        }
        let fields: Vec<&str> = record.split(&framing.field_sep).collect();
        match fields.first().copied() {
            Some("S") if fields.len() >= 7 => {
                outcome = Some(fields[1].to_string());
                passed = fields[2].parse().context("invalid passed count")?;
                failed = fields[3].parse().context("invalid failed count")?;
                tolerated = fields[4].parse().context("invalid tolerated count")?;
                total = fields[5].parse().context("invalid total count")?;
                let skipped_known = fields[6] == "true";
                skipped_unknown = !skipped_known;
            }
            Some("P" | "T" | "F") if fields.len() >= 3 => {
                let (names, ms_list) = match fields[0] {
                    "P" => (&mut passed_names, &mut passed_ms),
                    "T" => (&mut tolerated_names, &mut tolerated_ms),
                    "F" => (&mut failed_names, &mut failed_ms),
                    _ => unreachable!(),
                };
                names.push(fields[1].to_string());
                if let Ok(ms) = fields[2].parse::<i64>() {
                    ms_list.push(ms);
                }
            }
            Some("K") if fields.len() >= 2 => {
                skipped_names.push(fields[1].to_string());
            }
            Some("M") if fields.len() >= 2 => {
                messages.push(fields[1].to_string());
            }
            Some("R") if fields.len() >= 3 => {
                if let Ok(v) = fields[2].parse::<f64>() {
                    priorities.insert(fields[1].to_string(), v);
                }
            }
            _ => anyhow::bail!("malformed native test report record"),
        }
    }

    let outcome = outcome.ok_or_else(|| anyhow!("missing summary record in native test report"))?;
    Ok(FlatReport {
        outcome,
        skipped_names,
        skipped_unknown,
        passed,
        failed,
        tolerated,
        total,
        passed_names,
        failed_names,
        tolerated_names,
        passed_ms,
        failed_ms,
        tolerated_ms,
        messages,
        priorities,
    })
}

/// Record each test's `--since` priority in the report, for tools that replay
/// or audit the ordering.
fn attach_priorities(report: &mut TestReport, priorities: &[(String, f64)]) {
    if priorities.is_empty() {
        return;
    }
    let by_id: std::collections::HashMap<&str, f64> = priorities
        .iter()
        .map(|(id, priority)| (id.as_str(), *priority))
        .collect();
    // As the runtime's `_Schedule.priority_of` reads them: exactly, then a
    // repeat's `name#<n>` as `name`, then a computed name through a pattern
    // with `*` segments (`root::*::inner`).
    let lookup = |id: &str| -> f64 {
        by_id
            .get(id)
            .or_else(|| id.rsplit_once('#').and_then(|(base, _)| by_id.get(base)))
            .copied()
            .or_else(|| {
                priorities
                    .iter()
                    .filter(|(pattern, _)| pattern.contains('*') && pattern_matches(pattern, id))
                    .map(|&(_, p)| p)
                    .reduce(f64::max)
            })
            .unwrap_or(0.0)
    };
    for test in &mut report.tests {
        if test.priority.is_none() {
            test.priority = Some(lookup(test.id.as_str()));
        }
    }
}

/// Whether the change analysis's id `pattern` names the runtime id `id`,
/// segment by segment: `*` stands for any one computed name, and `x` also
/// matches a repeat `x#<n>`. Mirrors `testing._pattern_matches`.
fn pattern_matches(pattern: &str, id: &str) -> bool {
    let want: Vec<&str> = pattern.split("::").collect();
    let have: Vec<&str> = id.split("::").collect();
    want.len() == have.len()
        && want.iter().zip(&have).all(|(w, h)| {
            *w == "*" || w == h || h.strip_prefix(w).is_some_and(|rest| rest.starts_with('#'))
        })
}

/// Record the selected `--list` IDs.
fn list_tests(tests: Vec<TestResult>, report: &mut TestReport) -> ExitCode {
    report.tests = tests;
    ExitCode::Success
}

// ---------------------------------------------------------------------------
// Testset entry points: a single BAML call does discovery + filtering +
// concurrent execution + aggregation, returning a flat report.
//
// `testing.TestRegistry.run_filtered(registry, profile filters, CLI filters)` and
// `testing.TestRegistry.list_filtered_ranked(...)` are defined in
// baml_std/testing/registry.baml. `self` is passed as the first positional
// argument (the live registry handle).
// ---------------------------------------------------------------------------

/// A panic in the `--since` analyses is a bug in them, never a reason to
/// stop `baml test`: it falls back to what the command does without them.
fn warn_analysis_panicked(reporter: &Reporter, analysis: &str, fallback: &str) {
    reporter.warning(format_args!("{analysis} panicked; {fallback}"));
}

/// Start ranking the tests for the changes since `rev` ([`change_priorities`])
/// on a thread of its own, over its own handle on the session's database.
fn spawn_change_priorities(
    session: &crate::project_session::ProjectSession,
    rev: &str,
) -> std::thread::JoinHandle<Result<Vec<(String, f64)>>> {
    spawn_change_priorities_for_root(&session.db, session.package, session.root(), rev)
}

fn spawn_change_priorities_for_root(
    db: &baml_db::ProjectDatabase,
    package: baml_db::SourceRoot,
    root: &Path,
    rev: &str,
) -> std::thread::JoinHandle<Result<Vec<(String, f64)>>> {
    let db = db.clone();
    let root = root.to_path_buf();
    let rev = rev.to_string();
    std::thread::Builder::new()
        .name("baml-test-priorities".into())
        // Analysis recurses over syntax trees as deep as the compiler does.
        .stack_size(64 * 1024 * 1024)
        .spawn(move || change_priorities(&db, package, &root, &rev))
        .expect("spawning a thread")
}

/// Each test's priority for the changes since `rev`, by leaf id.
fn change_priorities(
    db: &baml_db::ProjectDatabase,
    package: baml_db::SourceRoot,
    root: &std::path::Path,
    rev: &str,
) -> Result<Vec<(String, f64)>> {
    // The ranking walks every body on this thread; infer them in parallel
    // first, as `check` does.
    baml_db::prime_inference_parallel(db);
    let files = package.files(db).clone();
    let before = crate::since::files_at(
        root,
        rev,
        files
            .iter()
            .map(|file| db.file_location(*file).to_path_buf()),
    )?;
    Ok(baml_ide::metrics::shadow::test_priorities(
        db,
        &files,
        &|file| before.get(db.file_location(file)).cloned().flatten(),
    ))
}

#[allow(clippy::type_complexity)]
fn join_priorities(
    ranking: Option<std::thread::JoinHandle<Result<Vec<(String, f64)>>>>,
    reporter: &Reporter,
) -> Vec<(String, f64)> {
    match ranking.map(std::thread::JoinHandle::join) {
        None => Vec::new(),
        Some(Ok(Ok(priorities))) => priorities,
        // Ranking only orders the run: an error (a revision missing from
        // the checkout, say) must not stop it.
        Some(Ok(Err(e))) => {
            reporter.warning(format_args!(
                "test prioritization failed: {e:#}; running tests in registration order"
            ));
            Vec::new()
        }
        Some(Err(_)) => {
            warn_analysis_panicked(
                reporter,
                "test prioritization",
                "running tests in registration order",
            );
            Vec::new()
        }
    }
}

fn rust_since_context(
    invocation: &TestInvocation,
) -> Option<crate::rust::impact::RustSinceContext> {
    (invocation.native && invocation.recipe.is_none()).then(|| {
        crate::rust::impact::RustSinceContext {
            rust: invocation.native_flags.rust,
            target_triple: crate::native_link::host_target_triple(),
            allow_tier2_build: true,
        }
    })
}

fn tier2_guards_fresh(guards: &[crate::rust::impact::DiscoveryInputGuard]) -> bool {
    guards
        .iter()
        .all(crate::rust::impact::DiscoveryInputGuard::still_matches)
}

const STALE_TIER2_FALLBACK_REASON: &str =
    "Rust sources or build configuration changed after discovery";
const STALE_TIER2_FALLBACK_WARNING: &str =
    "Rust inputs changed after discovery; running every test";
const STALE_TIER2_RECOMPUTE_WARNING: &str =
    "Rust inputs changed after discovery; recomputing test selection in fresh package sessions";

fn replace_why_with_stale_fallback(why: &mut [WhyPackage]) {
    for entry in why {
        entry.selected.clear();
        entry.blockers.clear();
        entry.fallback_reasons = vec![STALE_TIER2_FALLBACK_REASON.to_owned()];
    }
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

/// Keep one package's summary in its report.
fn finalize_test_report(
    mut summary: TestSummary,
    command_failed: bool,
    priorities: &[(String, f64)],
    report: &mut TestReport,
) -> ExitCode {
    // No flat report was read: nothing ran, or the run itself failed.
    if summary.outcome.is_empty() {
        summary.outcome = if command_failed { "fail" } else { "pass" }.to_owned();
    }
    summary.command_failed = command_failed;
    // Tests that were selected but all skipped still report as skipped.
    let nothing_selected = summary.nothing_selected();
    report.summary = Some(summary);
    attach_priorities(report, priorities);
    if command_failed && !nothing_selected {
        ExitCode::Failure
    } else {
        ExitCode::Success
    }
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

fn run_filtered_report(
    ctx: &RunCtx,
    registry: &BexExternalValue,
    invocation: &TestInvocation,
) -> Result<BexExternalValue> {
    let (call_ctx, logs) = ctx.call_context(CallId::next());
    let max_concurrency = resolved_max_concurrency(ctx.max_concurrency);
    let test_timeout_ms = resolved_test_timeout_ms(ctx.test_timeout);
    let [priority_names, priority_values] = priority_arguments(ctx.priorities);
    let result = ctx.block_on_with_logs(
        ctx.engine.call_function(
            "testing.TestRegistry.run_filtered",
            vec![
                registry.clone(),
                string_array(&invocation.profile_include),
                string_array(&invocation.profile_exclude),
                string_array(&invocation.cli_include),
                string_array(&invocation.cli_exclude),
                BexExternalValue::Int(max_concurrency),
                BexExternalValue::Int(test_timeout_ms),
                priority_names,
                priority_values,
                BexExternalValue::String(ctx.fail_fast.as_str().into()),
                BexExternalValue::Float(ctx.fail_fast_ratio),
            ],
            call_ctx,
            true,
        ),
        logs.as_ref(),
    );
    result.map_err(|e| anyhow!("run_filtered failed: {e}"))
}

/// Keep only the impact-selected test sites (and nested `testset` site filters)
/// in the live VM registry.
fn retain_registry_sites(
    ctx: &RunCtx,
    registry: &BexExternalValue,
    selected: &baml_test_impact::SelectedTests,
) -> Result<()> {
    let call_ctx = FunctionCallContextBuilder::new(CallId::next())
        .with_cancel_token(ctx.cancel.clone())
        .build();
    ctx.rt
        .block_on(ctx.engine.call_function(
            "testing.TestRegistry.retain_site_tree",
            vec![
                registry.clone(),
                string_array(&selected.sites),
                nested_only_map(&selected.nested_only),
                selected
                    .known
                    .as_deref()
                    .map_or(BexExternalValue::Null, string_array),
            ],
            call_ctx,
            true,
        ))
        .map_err(|e| anyhow!("retain_site_tree failed: {e}"))?;
    Ok(())
}

/// How many selected tests each kind of reason accounts for, as
/// ` (1 new, 2 reach changed code, 3 share mutable state)`, or nothing when
/// no test was selected.
fn reason_breakdown(
    reasons: &std::collections::BTreeMap<String, baml_test_impact::Reason>,
) -> String {
    reason_breakdown_iter(reasons.values())
}

fn reason_breakdown_iter<'a>(
    reasons: impl IntoIterator<Item = &'a baml_test_impact::Reason>,
) -> String {
    use baml_test_impact::Reason;
    let (mut added, mut changed, mut unannotated_rust, mut effects, mut shared) = (0, 0, 0, 0, 0);
    for reason in reasons {
        match reason {
            Reason::Added => added += 1,
            Reason::Changed | Reason::CollectorChanged { .. } | Reason::ContainerRunner { .. } => {
                changed += 1
            }
            Reason::HasEffects {
                unannotated_rust: fns,
                ..
            } if !fns.is_empty() => unannotated_rust += 1,
            Reason::HasEffects { .. } => effects += 1,
            Reason::SharedState { .. } | Reason::RequiredWriter { .. } => shared += 1,
        }
    }
    let parts: Vec<String> = [
        (added, "new"),
        (changed, "reach changed code"),
        (unannotated_rust, "call unannotated rust functions"),
        (effects, "have effects"),
        (shared, "share mutable state"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

/// Glob matcher mirroring `testing/registry.baml`'s `_glob_match`.
fn test_selector_matches(subject: &str, pattern: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return subject.contains(pattern);
    }
    let first = parts[0];
    let last = parts[parts.len() - 1];
    if !subject.starts_with(first) || !subject.ends_with(last) {
        return false;
    }
    let start = first.len();
    let Some(end_limit) = subject.len().checked_sub(last.len()) else {
        return false;
    };
    if start > end_limit {
        return false;
    }
    let mut pos = start;
    for part in &parts[1..parts.len() - 1] {
        if !part.is_empty() {
            let Some(idx) = subject[pos..end_limit].find(part) else {
                return false;
            };
            pos += idx + part.len();
        }
    }
    true
}

fn parse_decl_literal_name(rest: &str) -> Option<String> {
    let raw = rest
        .rsplit_once('#')
        .filter(|(_, suffix)| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
        .map_or(rest, |(head, _)| head)
        .trim();
    serde_json::from_str(raw).ok()
}

/// Extract the unnumbered canonical runtime ID (`<owner>::<name>`) for a
/// statically named top-level `test` or `testset` declaration key, ignoring any
/// analyzer `#N` suffix so numbering can be computed with the runtime's
/// separate leaf and testset registration counters.
fn decl_base_canonical_id(decl: &str) -> Option<String> {
    let (rel, rest) = decl
        .split_once("::test:")
        .or_else(|| decl.split_once("::testset:"))?;
    let name = parse_decl_literal_name(rest)?;
    let owner = baml_db::namespace::namespace_path(std::path::Path::new(rel))
        .iter()
        .fold("root".to_string(), |owner, seg| format!("{owner}.{seg}"));
    Some(format!("{owner}::{name}"))
}

/// Extract the static leaf/testset segment name of a nested declaration `decl`
/// directly beneath `parent_key`.
fn nested_decl_segment_name(decl: &str, parent_key: &str) -> Option<String> {
    let after_parent = decl.strip_prefix(parent_key)?;
    let rest = after_parent
        .strip_prefix("::test:")
        .or_else(|| after_parent.strip_prefix("::testset:"))?;
    parse_decl_literal_name(rest)
}

/// Mirrors `_claim_test_name` in `testing/registry.baml`: numbers duplicates as
/// `name`, `name#2`, `name#3`, ... and counts every `#`-delimited prefix.
fn claim_runtime_test_name(
    counts: &mut std::collections::HashMap<String, usize>,
    full_name: &str,
) -> String {
    let count = counts.get(full_name).copied().unwrap_or(0);
    let final_name = if count > 0 {
        format!("{full_name}#{}", count + 1)
    } else {
        full_name.to_owned()
    };
    let mut parts = final_name.split('#');
    if let Some(first) = parts.next() {
        let mut counted = first.to_owned();
        for part in parts {
            *counts.entry(counted.clone()).or_default() += 1;
            counted.push('#');
            counted.push_str(part);
        }
        *counts.entry(counted).or_default() += 1;
    }
    final_name
}

/// Statically resolved canonical runtime ID for a test/testset declaration.
enum ResolvedDeclId {
    /// Exact single-registration runtime ID (top-level declarations, which
    /// always execute once in package registration order).
    Exact(String),
    /// Base runtime ID for a unique nested declaration inside a `testset`
    /// collector whose body may execute the declaration zero, one, or multiple
    /// times (`base`, `base#2`, ...). Kept unless every possible instance is
    /// excluded.
    NestedBase(String),
}

impl ResolvedDeclId {
    fn as_str(&self) -> &str {
        match self {
            ResolvedDeclId::Exact(s) | ResolvedDeclId::NestedBase(s) => s.as_str(),
        }
    }
}

/// Compute runtime canonical IDs for statically named test/testset roots using
/// per-collector separate leaf and testset counters (mirroring `TestCollector`
/// in `testing/registry.baml`).
///
/// Top-level declarations execute exactly once in package registration order,
/// so they receive `ResolvedDeclId::Exact`. Nested declarations inside a
/// `testset` collector can be registered multiple times (e.g. inside loops), so
/// a first static occurrence receives `ResolvedDeclId::NestedBase` and
/// subsequent static duplicates in the same collector are left unresolved
/// (conservative fallback) rather than guessing an exact `#N` suffix.
fn canonical_ids_for_selection(
    selected: &baml_test_impact::SelectedTests,
) -> std::collections::HashMap<String, ResolvedDeclId> {
    type CollectorCounts = (
        std::collections::HashMap<String, usize>,
        std::collections::HashMap<String, usize>,
    );
    let mut per_collector: std::collections::HashMap<Option<&str>, CollectorCounts> =
        std::collections::HashMap::new();
    let mut out = std::collections::HashMap::new();
    if selected.ordered_roots.is_empty() {
        let (test_counts, testset_counts) = per_collector.entry(None).or_default();
        for decl in selected.reasons.keys() {
            let is_testset = selected.testsets.contains(decl.as_str());
            if let Some(base) = decl_base_canonical_id(decl) {
                let counts = if is_testset {
                    &mut *testset_counts
                } else {
                    &mut *test_counts
                };
                out.insert(
                    decl.clone(),
                    ResolvedDeclId::Exact(claim_runtime_test_name(counts, &base)),
                );
            }
        }
        return out;
    }
    for entry in &selected.ordered_roots {
        let parent_key = entry.parent.as_deref();
        let full_name = match parent_key {
            None => decl_base_canonical_id(&entry.key),
            Some(pk) => out.get(pk).and_then(|parent_id: &ResolvedDeclId| {
                let seg = nested_decl_segment_name(&entry.key, pk)?;
                Some(format!("{}::{seg}", parent_id.as_str()))
            }),
        };
        if let Some(base) = full_name {
            let (test_counts, testset_counts) = per_collector.entry(parent_key).or_default();
            let counts = if entry.is_testset {
                testset_counts
            } else {
                test_counts
            };
            let existing = counts.get(&base).copied().unwrap_or(0);
            let claimed = claim_runtime_test_name(counts, &base);
            if parent_key.is_none() {
                out.insert(entry.key.clone(), ResolvedDeclId::Exact(claimed));
            } else if existing == 0 {
                // First static occurrence in this nested collector: runtime
                // registrations may be `base` or `base#k` if inside a loop,
                // so preserve conservative matching across both forms.
                out.insert(entry.key.clone(), ResolvedDeclId::NestedBase(base));
            }
            // Nested static duplicate (`existing > 0`): omit from `out` so
            // `why_decl_passes_filters` falls back conservatively instead of
            // guessing a `#N` suffix that an earlier loop could shift.
        }
    }
    out
}

fn decl_layer_matches(id: &str, is_testset: bool, include: &[String], exclude: &[String]) -> bool {
    if is_testset {
        let descendant_prefix = format!("{id}::");
        // Mirrors `_subtree_excluded` in `testing/registry.baml`:
        // only exclude a testset when the pattern provably excludes every
        // descendant below `id::` (never from a container-only glob like `*suite`).
        for pat in exclude {
            if (!pat.contains('*') && descendant_prefix.contains(pat.as_str()))
                || (pat.ends_with('*') && test_selector_matches(&descendant_prefix, pat))
            {
                return false;
            }
        }
        if include.is_empty() {
            return true;
        }
        // Mirrors `_pattern_may_match_descendant` in `testing/registry.baml`:
        // plain substring selectors can match any future child name, and globs
        // must have a literal prefix compatible with `id::`.
        return include.iter().any(|pat| match pat.find('*') {
            None => true,
            Some(star) => {
                let literal = &pat[..star];
                descendant_prefix.starts_with(literal) || literal.starts_with(&descendant_prefix)
            }
        });
    }
    // Mirrors `_leaf_selected` in `testing/registry.baml`.
    for pat in exclude {
        if test_selector_matches(id, pat) {
            return false;
        }
    }
    if include.is_empty() {
        return true;
    }
    include.iter().any(|pat| test_selector_matches(id, pat))
}

fn why_decl_passes_filters(
    decl: &str,
    is_testset: bool,
    canonical_ids: &std::collections::HashMap<String, ResolvedDeclId>,
    invocation: &TestInvocation,
) -> bool {
    if invocation.profile_include.is_empty()
        && invocation.profile_exclude.is_empty()
        && invocation.cli_include.is_empty()
        && invocation.cli_exclude.is_empty()
    {
        return true;
    }
    let Some(resolved) = canonical_ids.get(decl) else {
        // Dynamic or multiplicity-ambiguous test names cannot be resolved
        // statically; keep conservatively.
        return true;
    };
    let matches_both_layers = |id: &str| {
        decl_layer_matches(
            id,
            is_testset,
            &invocation.profile_include,
            &invocation.profile_exclude,
        ) && decl_layer_matches(
            id,
            is_testset,
            &invocation.cli_include,
            &invocation.cli_exclude,
        )
    };
    match resolved {
        ResolvedDeclId::Exact(id) => matches_both_layers(id),
        ResolvedDeclId::NestedBase(base) => {
            matches_both_layers(base) || matches_both_layers(&format!("{base}#2"))
        }
    }
}

/// Build the structured `--why` explanation and ranked pruning-blocker list
/// for one narrowed package, applying active profile and CLI `--include` /
/// `--exclude` filters so filtered-out declarations are not reported as
/// selected tests or pruning blockers.
fn build_why_package(
    package: Option<&str>,
    since: &str,
    selected: &baml_test_impact::SelectedTests,
    assumptions: &baml_test_impact::Assumptions,
    invocation: &TestInvocation,
) -> WhyPackage {
    use std::collections::BTreeMap;

    use baml_test_impact::Reason;

    let canonical_ids = canonical_ids_for_selection(selected);
    let filtered_reasons: Vec<(&String, &Reason)> = selected
        .reasons
        .iter()
        .filter(|(decl, _)| {
            why_decl_passes_filters(
                decl,
                selected.testsets.contains(decl.as_str()),
                &canonical_ids,
                invocation,
            )
        })
        .collect();

    let selected_tests: Vec<WhyTest> = filtered_reasons
        .iter()
        .map(|(decl, reason)| WhyTest {
            declaration: (*decl).clone(),
            reason: reason.to_string(),
        })
        .collect();

    let mut unannotated_fns: BTreeMap<&str, usize> = BTreeMap::new();
    let mut globals: BTreeMap<&str, usize> = BTreeMap::new();
    let mut captured_locals: BTreeMap<&str, usize> = BTreeMap::new();
    let mut effects: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, reason) in filtered_reasons {
        match reason {
            Reason::Added
            | Reason::Changed
            | Reason::CollectorChanged { .. }
            | Reason::ContainerRunner { .. } => {}
            Reason::HasEffects {
                effects: named,
                unannotated_rust,
            } => {
                if !unannotated_rust.is_empty() {
                    for func in unannotated_rust {
                        *unannotated_fns.entry(func.as_str()).or_default() += 1;
                    }
                } else {
                    for effect in named {
                        *effects.entry(effect.as_str()).or_default() += 1;
                    }
                }
            }
            Reason::SharedState {
                state,
                effects: named,
                unannotated_rust,
                ..
            } => {
                if state.starts_with(baml_test_impact::CAPTURED_LOCAL_PREFIX) {
                    *captured_locals.entry(state.as_str()).or_default() += 1;
                } else if !baml_test_impact::is_external_state(state) {
                    *globals.entry(state.as_str()).or_default() += 1;
                } else if !unannotated_rust.is_empty() {
                    for func in unannotated_rust {
                        *unannotated_fns.entry(func.as_str()).or_default() += 1;
                    }
                } else {
                    for effect in named {
                        *effects.entry(effect.as_str()).or_default() += 1;
                    }
                }
            }
            Reason::RequiredWriter {
                state,
                effects: named,
                unannotated_rust,
                ..
            } => {
                if state.starts_with(baml_test_impact::CAPTURED_LOCAL_PREFIX) {
                    *captured_locals.entry(state.as_str()).or_default() += 1;
                } else if !baml_test_impact::is_external_state(state) {
                    *globals.entry(state.as_str()).or_default() += 1;
                } else if !unannotated_rust.is_empty() {
                    for func in unannotated_rust {
                        *unannotated_fns.entry(func.as_str()).or_default() += 1;
                    }
                } else {
                    for effect in named {
                        *effects.entry(effect.as_str()).or_default() += 1;
                    }
                }
            }
        }
    }

    let mut blockers = Vec::new();
    for (func, count) in unannotated_fns {
        blockers.push(WhyBlocker {
            kind: "unannotated rust",
            name: func.to_owned(),
            tests: count,
            suggestion: "verify this function's effects and add `//baml:effects none` only if it is pure, or specific tags like `//baml:effects FsRead` above this declaration".to_owned(),
        });
    }
    for (capture, count) in captured_locals {
        blockers.push(WhyBlocker {
            kind: "captured local",
            name: capture.to_owned(),
            tests: count,
            suggestion: "keep shared testset locals immutable or move mutable state inside each test (not affected by `assume_isolated_globals`)".to_owned(),
        });
    }
    for (global, count) in globals {
        let suggestion = if assumptions.isolated_globals {
            "shared mutable global".to_owned()
        } else {
            "set `assume_isolated_globals = true` under `[test.incremental]` in baml.toml if tests do not mutate this global across tests".to_owned()
        };
        blockers.push(WhyBlocker {
            kind: "mutable global",
            name: global.to_owned(),
            tests: count,
            suggestion,
        });
    }
    for (effect, count) in effects {
        let suggestion = if effect == baml_test_impact::UNKNOWN_EFFECTS {
            "comes from code the analysis cannot follow and cannot be ignored".to_owned()
        } else {
            format!(
                "add \"{effect}\" to `ignore_effects` under `[test.incremental]` in baml.toml if tests are isolated from it"
            )
        };
        blockers.push(WhyBlocker {
            kind: "effect",
            name: effect.to_owned(),
            tests: count,
            suggestion,
        });
    }
    blockers.sort_by(|a, b| b.tests.cmp(&a.tests).then(a.name.cmp(&b.name)));

    WhyPackage {
        package: package.map(str::to_owned),
        since: since.to_owned(),
        fallback_reasons: Vec::new(),
        selected: selected_tests,
        blockers,
    }
}

/// The share of all tests, selected only for their effects or for sharing
/// state, past which [`avoidable_selection`] warns.
// ponytail: uncalibrated threshold; tune against real projects.
const AVOIDABLE_SHARE: f64 = 0.10;

/// A warning when many tests were selected only because of unannotated Rust
/// functions, effects, or shared globals that annotations or
/// `[test.incremental]` in baml.toml could rule out; `None` below
/// [`AVOIDABLE_SHARE`].
fn avoidable_selection(
    selected: &baml_test_impact::SelectedTests,
    assumptions: &baml_test_impact::Assumptions,
    invocation: &TestInvocation,
) -> Option<String> {
    avoidable_selection_many(&[(selected, assumptions, invocation)])
}

fn avoidable_selection_many(
    items: &[(
        &baml_test_impact::SelectedTests,
        &baml_test_impact::Assumptions,
        &TestInvocation,
    )],
) -> Option<String> {
    use std::collections::BTreeMap;

    use baml_test_impact::Reason;
    let mut total_decls = 0usize;
    let mut any_not_isolated_globals = false;
    let mut avoidable = 0usize;
    let mut globals = 0usize;
    let mut unannotated_tests = 0usize;
    let mut unannotated_fns: BTreeMap<&str, usize> = BTreeMap::new();
    let mut effects: BTreeMap<&str, usize> = BTreeMap::new();
    let mut ignorable = std::collections::BTreeSet::new();

    for &(selected, assumptions, invocation) in items {
        total_decls += selected.total;
        if !assumptions.isolated_globals {
            any_not_isolated_globals = true;
        }
        let canonical_ids = canonical_ids_for_selection(selected);
        for (decl, reason) in &selected.reasons {
            if !why_decl_passes_filters(
                decl,
                selected.testsets.contains(decl.as_str()),
                &canonical_ids,
                invocation,
            ) {
                continue;
            }
            let (named, unannotated, through_global) = match reason {
                Reason::Added
                | Reason::Changed
                | Reason::CollectorChanged { .. }
                | Reason::ContainerRunner { .. } => continue,
                Reason::HasEffects {
                    effects,
                    unannotated_rust,
                } => (effects.as_slice(), unannotated_rust.as_slice(), false),
                Reason::SharedState {
                    state,
                    effects,
                    unannotated_rust,
                    ..
                } => {
                    if state.starts_with(baml_test_impact::CAPTURED_LOCAL_PREFIX) {
                        continue;
                    }
                    let global = !baml_test_impact::is_external_state(state);
                    if global {
                        globals += 1;
                    }
                    (effects.as_slice(), unannotated_rust.as_slice(), global)
                }
                Reason::RequiredWriter {
                    state,
                    effects,
                    unannotated_rust,
                    ..
                } => {
                    if state.starts_with(baml_test_impact::CAPTURED_LOCAL_PREFIX) {
                        continue;
                    }
                    let global = !baml_test_impact::is_external_state(state);
                    if global {
                        globals += 1;
                    }
                    (effects.as_slice(), unannotated_rust.as_slice(), global)
                }
            };
            avoidable += 1;
            if !through_global && !unannotated.is_empty() {
                unannotated_tests += 1;
                for func in unannotated {
                    *unannotated_fns.entry(func.as_str()).or_default() += 1;
                }
                continue;
            }
            for effect in named {
                *effects.entry(effect.as_str()).or_default() += 1;
                if !through_global && effect.as_str() != baml_test_impact::UNKNOWN_EFFECTS {
                    ignorable.insert(effect.as_str());
                }
            }
        }
    }
    #[allow(clippy::cast_precision_loss)]
    if total_decls == 0 || (avoidable as f64) < AVOIDABLE_SHARE * total_decls as f64 {
        return None;
    }
    let mut causes = Vec::new();
    if unannotated_tests > 0 {
        let mut ranked: Vec<(&str, usize)> = unannotated_fns.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        const MAX_SHOWN: usize = 5;
        let shown: Vec<String> = ranked
            .iter()
            .take(MAX_SHOWN)
            .map(|(name, n)| format!("{name}: {n}"))
            .collect();
        let more = ranked
            .len()
            .checked_sub(MAX_SHOWN)
            .filter(|&n| n > 0)
            .map_or_else(String::new, |n| format!(", +{n} more"));
        causes.push(format!(
            "call unannotated rust functions ({}{more})",
            shown.join(", ")
        ));
    }
    if globals > 0 {
        causes.push(format!("share mutable globals ({globals})"));
    }
    if !effects.is_empty() {
        let counts: Vec<String> = effects.iter().map(|(e, n)| format!("{e}: {n}")).collect();
        causes.push(format!(
            "have effects whose results can differ between runs or that share outside state ({})",
            counts.join(", ")
        ));
    }
    if causes.is_empty() {
        return None;
    }
    let ignorable: Vec<&str> = ignorable.into_iter().collect();
    let mut advice = Vec::new();
    if globals > 0 && any_not_isolated_globals {
        advice.push(
            "if tests never affect each other through globals, set `assume_isolated_globals = true`"
                .to_string(),
        );
    }
    if !ignorable.is_empty() {
        advice.push(format!(
            "add {} to `ignore_effects` only if tests do not depend on those effects for per-run inputs, shared external state, or source-file reads",
            ignorable.join(", ")
        ));
    }
    let mut message = format!(
        "{avoidable} of {} test declarations ({:.0}%) were selected only because they {}.",
        total_decls,
        avoidable as f64 * 100.0 / total_decls as f64,
        causes.join(" or ")
    );
    if unannotated_tests > 0 {
        message.push_str(
            "\n  Verify each `rust function`'s effects and add `//baml:effects none` only if it is pure (or specific tags like `//baml:effects FsRead`) above those declarations so `baml test` can prune tests that call them; run `baml test --list --why` for details.",
        );
    }
    if !advice.is_empty() {
        let mut advice = advice.join("; ");
        advice[..1].make_ascii_uppercase();
        message.push_str(&format!(
            "\n  {advice} (under [test.incremental] in baml.toml)."
        ));
    }
    if effects.contains_key(baml_test_impact::UNKNOWN_EFFECTS) {
        message.push_str(&format!(
            "\n  `{}` effects come from code the analysis cannot follow and cannot be ignored.",
            baml_test_impact::UNKNOWN_EFFECTS
        ));
    }
    Some(message)
}

fn list_selected_testset_names(
    ctx: &RunCtx,
    registry: &BexExternalValue,
    invocation: &TestInvocation,
) -> Result<Vec<TestResult>> {
    let call_ctx = FunctionCallContextBuilder::new(CallId::next())
        .with_cancel_token(ctx.cancel.clone())
        .build();
    let [priority_names, priority_values] = priority_arguments(ctx.priorities);
    let value = ctx
        .rt
        .block_on(ctx.engine.call_function(
            "testing.TestRegistry.list_filtered_ranked",
            vec![
                registry.clone(),
                string_array(&invocation.profile_include),
                string_array(&invocation.profile_exclude),
                string_array(&invocation.cli_include),
                string_array(&invocation.cli_exclude),
                priority_names,
                priority_values,
            ],
            call_ctx,
            true,
        ))
        .map_err(|e| anyhow!("list_filtered_ranked failed: {e}"))?;
    let BexExternalValue::Tuple { items, .. } = value else {
        anyhow::bail!("expected test names and their priorities");
    };
    let [names, priorities] = items.as_slice() else {
        anyhow::bail!("expected test names and their priorities");
    };
    let priorities = float_map_values(priorities);
    Ok(string_array_values(names)
        .into_iter()
        .map(|id| TestResult {
            package: None,
            priority: priorities.get(&id).copied(),
            id,
            status: None,
            duration_ms: None,
        })
        .collect())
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
    summary.skipped_unknown |= flat.skipped_unknown;
    summary.total += flat.total;
    summary.outcome = flat.outcome;

    // Durations come from the parallel `*_ms` arrays; a missing or negative
    // entry (fallback-correlated identities, expansion sentinels) has none.
    let mut record = |names: Vec<String>, ms: &[i64], status| {
        report
            .tests
            .extend(names.into_iter().enumerate().map(|(i, id)| TestResult {
                package: None,
                priority: flat.priorities.get(&id).copied(),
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
    pub(crate) skipped_unknown: bool,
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
    pub(crate) priorities: std::collections::HashMap<String, f64>,
}

fn parse_flat_report(value: &BexExternalValue) -> Option<FlatReport> {
    let BexExternalValue::Instance { fields, .. } = unwrap_union(value) else {
        return None;
    };
    let strs = |k| fields.get(k).map(string_array_values).unwrap_or_default();
    let ints = |k| fields.get(k).map(int_array_values).unwrap_or_default();
    // Counts are always present in a well-formed FlatTestReport; treat a missing
    // one as an FFI contract break (parse fails -> reported, not silently zeroed).
    Some(FlatReport {
        outcome: fields
            .get("outcome")
            .and_then(|v| as_string(unwrap_union(v)))?
            .to_string(),
        passed: fields.get("passed").and_then(as_usize)?,
        failed: fields.get("failed").and_then(as_usize)?,
        tolerated: fields.get("tolerated").and_then(as_usize)?,
        total: fields.get("total").and_then(as_usize)?,
        passed_names: strs("passed_names"),
        failed_names: strs("failed_names"),
        tolerated_names: strs("tolerated_names"),
        passed_ms: ints("passed_ms"),
        failed_ms: ints("failed_ms"),
        tolerated_ms: ints("tolerated_ms"),
        messages: strs("messages"),
        skipped_names: strs("skipped_names"),
        skipped_unknown: matches!(
            fields.get("skipped_names_known").map(unwrap_union),
            Some(BexExternalValue::Bool(false))
        ),
        priorities: fields
            .get("priorities")
            .map(float_map_values)
            .unwrap_or_default(),
    })
}

// ---------------------------------------------------------------------------
// FFI value helpers
// ---------------------------------------------------------------------------

fn string_array(items: &[String]) -> BexExternalValue {
    BexExternalValue::Array {
        element_type: WireTy::string(),
        items: items
            .iter()
            .map(|s| BexExternalValue::String(s.as_str().into()))
            .collect(),
    }
}

fn nested_only_map(nested: &std::collections::BTreeMap<String, Vec<String>>) -> BexExternalValue {
    let entries = nested
        .iter()
        .map(|(k, v)| (k.clone(), string_array(v)))
        .collect();
    BexExternalValue::Map {
        key_type: WireTy::string(),
        value_type: WireTy::list(WireTy::string()),
        entries,
    }
}

fn priority_arguments(priorities: &[(String, f64)]) -> [BexExternalValue; 2] {
    [
        BexExternalValue::Array {
            element_type: WireTy::string(),
            items: priorities
                .iter()
                .map(|(name, _)| BexExternalValue::String(name.as_str().into()))
                .collect(),
        },
        BexExternalValue::Array {
            element_type: WireTy::Float,
            items: priorities
                .iter()
                .map(|&(_, priority)| BexExternalValue::Float(priority))
                .collect(),
        },
    ]
}

fn float_map_values(value: &BexExternalValue) -> std::collections::HashMap<String, f64> {
    let BexExternalValue::Map { entries, .. } = unwrap_union(value) else {
        return std::collections::HashMap::new();
    };
    entries
        .iter()
        .filter_map(|(name, value)| match unwrap_union(value) {
            BexExternalValue::Float(priority) => Some((name.clone(), *priority)),
            _ => None,
        })
        .collect()
}

fn int_array_values(value: &BexExternalValue) -> Vec<i64> {
    match unwrap_union(value) {
        BexExternalValue::Array { items, .. } => items
            .iter()
            .filter_map(|item| match unwrap_union(item) {
                BexExternalValue::Int(i) => Some(*i),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn string_array_values(value: &BexExternalValue) -> Vec<String> {
    match unwrap_union(value) {
        BexExternalValue::Array { items, .. } => items
            .iter()
            .filter_map(|item| as_string(unwrap_union(item)).map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// Strip a leading `Union { value, … }` wrapper. Union-typed values (e.g. the
/// `Outcome = "pass" | "fail" | "error"` field) come back wrapped when
/// deep-copied across the FFI boundary.
fn unwrap_union(value: &BexExternalValue) -> &BexExternalValue {
    match value {
        BexExternalValue::Union { value, .. } => unwrap_union(value),
        other => other,
    }
}

fn as_string(value: &BexExternalValue) -> Option<&str> {
    match value {
        BexExternalValue::String(s) => Some(s.as_str()),
        BexExternalValue::Union { value, .. } => as_string(value),
        _ => None,
    }
}

fn as_usize(value: &BexExternalValue) -> Option<usize> {
    match unwrap_union(value) {
        BexExternalValue::Int(i) => usize::try_from(*i).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use bex_engine::WireTy;

    use super::*;

    fn string(value: &str) -> BexExternalValue {
        BexExternalValue::String(value.into())
    }

    fn int(value: i64) -> BexExternalValue {
        BexExternalValue::Int(value)
    }

    #[test]
    fn attaches_priorities_beneath_computed_testset_names() {
        let mut report = TestReport {
            tests: [
                "root::outer 1::inner 2::leaf",
                "root::outer 1::inner 3::leaf#1",
                "root::outer 1::inner 2::other",
            ]
            .into_iter()
            .map(|id| TestResult {
                package: None,
                id: id.to_string(),
                status: Some(TestStatus::Pass),
                duration_ms: None,
                priority: None,
            })
            .collect(),
            ..TestReport::default()
        };
        attach_priorities(
            &mut report,
            &[
                ("root::*::*::leaf".to_string(), 0.8),
                ("root::outer 1::inner 2::leaf".to_string(), 0.4),
            ],
        );
        let priorities: Vec<_> = report.tests.iter().map(|test| test.priority).collect();
        assert_eq!(priorities, [Some(0.4), Some(0.8), Some(0.0)]);
    }

    fn array(items: Vec<BexExternalValue>) -> BexExternalValue {
        BexExternalValue::Array {
            element_type: WireTy::unknown(),
            items,
        }
    }

    fn instance(class_name: &str, fields: Vec<(&str, BexExternalValue)>) -> BexExternalValue {
        BexExternalValue::Instance {
            class_name: class_name.to_string(),
            type_args: Vec::new(),
            fields: fields
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn flat_report(
        outcome: &str,
        passed: i64,
        failed: i64,
        tolerated: i64,
        total: i64,
        failed_names: Vec<BexExternalValue>,
        messages: Vec<BexExternalValue>,
    ) -> BexExternalValue {
        instance(
            "testing.FlatTestReport",
            vec![
                ("outcome", string(outcome)),
                ("passed", int(passed)),
                ("failed", int(failed)),
                ("tolerated", int(tolerated)),
                ("total", int(total)),
                ("passed_names", array(Vec::new())),
                ("failed_names", array(failed_names)),
                ("tolerated_names", array(Vec::new())),
                ("messages", array(messages)),
            ],
        )
    }

    #[test]
    fn parses_flat_report_fields() {
        let value = flat_report(
            "fail",
            1,
            1,
            1,
            3,
            vec![string("hard/fails")],
            vec![string("assertion failed")],
        );

        let parsed = parse_flat_report(&value).expect("should parse");
        assert_eq!(parsed.outcome, "fail");
        assert_eq!(
            (parsed.passed, parsed.failed, parsed.tolerated, parsed.total),
            (1, 1, 1, 3)
        );
        assert_eq!(parsed.failed_names, vec!["hard/fails".to_string()]);
        assert_eq!(parsed.messages, vec!["assertion failed".to_string()]);
    }

    #[test]
    fn parse_flat_report_unwraps_union_wrapped_outcome() {
        // Union-typed fields (Outcome) arrive wrapped across the FFI boundary.
        let wrapped_outcome = BexExternalValue::union(
            string("pass"),
            [WireTy::string(), WireTy::int()],
            WireTy::string(),
        );
        let value = instance(
            "testing.FlatTestReport",
            vec![
                ("outcome", wrapped_outcome),
                ("passed", int(1)),
                ("failed", int(0)),
                ("tolerated", int(0)),
                ("total", int(1)),
                ("passed_names", array(vec![string("root::passes")])),
                ("failed_names", array(Vec::new())),
                ("tolerated_names", array(Vec::new())),
                ("skipped_names_known", BexExternalValue::Bool(false)),
                ("messages", array(Vec::new())),
            ],
        );

        let parsed = parse_flat_report(&value).expect("should parse");
        assert_eq!(parsed.outcome, "pass");
        assert_eq!(parsed.total, 1);
        assert_eq!(parsed.passed_names, ["root::passes"]);
        assert!(parsed.skipped_unknown);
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
        // A no-match selector aggregates to a vacuous `pass` over zero tests.
        // Folding it must leave every counter at zero (so the caller's
        // `total == 0` guard fires "no tests selected") and must NOT print a
        // green aggregate pass line when nothing ran (B-628).
        let parsed =
            parse_flat_report(&flat_report("pass", 0, 0, 0, 0, Vec::new(), Vec::new())).unwrap();
        assert_eq!(consume(parsed), (0, 0, 0, 0, false));
    }

    #[test]
    fn consume_empty_report_with_fail_outcome_still_propagates_failure() {
        // The vacuous-pass skip must NOT swallow a report with no leaf that
        // reports a failure: it has to fall through to the FAIL branch and
        // set `command_failed`. The stdlib counts the failed verdict itself
        // as one failure, which is the count this report carries.
        let parsed =
            parse_flat_report(&flat_report("fail", 0, 1, 0, 1, Vec::new(), Vec::new())).unwrap();
        assert_eq!(consume(parsed), (0, 1, 0, 1, true));
    }

    #[test]
    fn consume_aggregate_pass_with_tolerated_failure() {
        // PassRate-style: aggregate passes; the failing leaf is tolerated, not hard.
        let parsed =
            parse_flat_report(&flat_report("pass", 2, 0, 1, 3, Vec::new(), Vec::new())).unwrap();
        assert_eq!(consume(parsed), (2, 0, 1, 3, false));
    }

    #[test]
    fn consume_aggregate_fail_keeps_tolerated_out_of_failed() {
        // A hard sibling fails the command; tolerated stays separate from failed.
        let parsed = parse_flat_report(&flat_report(
            "fail",
            1,
            1,
            1,
            3,
            vec![string("hard/fails")],
            Vec::new(),
        ))
        .unwrap();
        assert_eq!(consume(parsed), (1, 1, 1, 3, true));
    }

    #[test]
    fn a_computed_name_pattern_matches_at_any_depth() {
        assert!(pattern_matches("root::*::inner", "root::dyn 1::inner"));
        assert!(pattern_matches("root::set::*", "root::set::case 3"));
        assert!(pattern_matches("root::*::inner", "root::dyn::inner#2"));
        assert!(!pattern_matches("root::*::inner", "root::dyn::other"));
        assert!(!pattern_matches("root::*", "root::a::b"));
    }

    #[test]
    fn profile_supplies_fail_fast_ratio_and_no_prioritization() {
        let manifest = r#"[package]
name = "p"

[test]
default = "ci"

[test.profiles.ci]
args = ["--since", "HEAD", "--fail-fast-ratio", "0.8", "--no-prioritization"]
"#;
        let root = tempfile::tempdir().unwrap();
        let cli = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
            TestArgs::parse_profile_args("cli", &args)
                .unwrap()
                .unwrap()
                .test
        };
        // (Empty profile args parse to nothing, so pass a neutral flag.)
        let from_profile = cli(&["--log", "info"])
            .resolve_invocation(Some(manifest), root.path())
            .unwrap();
        assert!((from_profile.fail_fast_ratio - 0.8).abs() < 1e-12);
        assert!(from_profile.no_prioritization);
        assert!(!from_profile.fail_fast_explicit);

        let overridden = cli(&["--fail-fast-ratio", "0.3", "--fail-fast=immediate"])
            .resolve_invocation(Some(manifest), root.path())
            .unwrap();
        assert!((overridden.fail_fast_ratio - 0.3).abs() < 1e-12);
        assert!(overridden.fail_fast_explicit);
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
        let parsed = TestArgs::parse_profile_args("ci", &tokens)
            .unwrap()
            .unwrap();
        assert_eq!(parsed.test.include, vec!["root::integration::*"]);
        assert_eq!(parsed.test.exclude, vec!["*::flaky::*"]);
        assert_eq!(parsed.logs, Some(LogFilter::Info));

        let globals = TestArgs::parse_profile_args(
            "globals",
            &[
                "--color".to_string(),
                "never".to_string(),
                "--diagnostic-format".to_string(),
                "concise".to_string(),
            ],
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            globals.output.color,
            Some(crate::output::ColorChoice::Never)
        );
        assert_eq!(
            globals.output.diagnostic_format,
            Some(crate::output::DiagnosticFormatChoice::Concise)
        );

        let error = TestArgs::parse_profile_args("bad_features", &["--features=beta".to_string()])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("cannot contain") && error.contains("--features"),
            "{error}"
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
        assert_eq!(invocation.logs, LogFilter::Debug);
    }

    #[test]
    fn native_test_driver_wires_since_impact_and_priorities_without_replace() {
        let framing = NativeTestFraming::fresh();
        let invocation = TestInvocation {
            package: None,
            native: true,
            recipe: None,
            native_flags: crate::pack_command::NativeBuildFlags::default(),
            opt: None,
            no_cache: false,
            list: false,
            why: false,
            since: Some("HEAD".to_string()),
            since_explicit: false,
            narrow: true,
            fail_fast: FailFast::Tiered,
            fail_fast_explicit: false,
            fail_fast_ratio: 0.5,
            assumptions: baml_test_impact::Assumptions::default(),
            no_prioritization: false,
            profile_include: vec!["root::suite::*".to_string()],
            profile_exclude: vec!["slow".to_string()],
            cli_include: vec!["fast".to_string()],
            cli_exclude: vec![],
            output: crate::output::OutputArgs::default(),
            logs: LogFilter::Info,
        };
        let sites = vec!["main.baml:10".to_string()];
        let known = vec!["main.baml:10".to_string(), "main.baml:20".to_string()];
        let priorities = vec![("root::suite::fast".to_string(), 0.9)];

        let nested = std::collections::BTreeMap::new();
        let src = render_native_test_driver(
            NATIVE_TEST_DRIVER_FN,
            &framing,
            &invocation,
            Some((sites.as_slice(), &nested, Some(known.as_slice()))),
            &priorities,
            4,
            30_000,
            FailFast::Tiered,
        );
        assert!(src.contains("reg.retain_sites(__sites, __known)"), "{src}");
        assert!(src.contains("\"main.baml:10\""), "{src}");
        assert!(src.contains("\"root::suite::fast\""), "{src}");
        assert!(src.contains("0.9"), "{src}");
        assert!(
            !src.contains("replace"),
            "native test driver must never pull in std_regex via string.replace:\n{src}"
        );
    }

    #[test]
    fn native_test_framing_parses_report_and_ignores_unstructured_stdout() {
        let framing = NativeTestFraming::fresh();
        let r = &framing.record_sep;
        let f = &framing.field_sep;
        let stdout = format!(
            "unstructured print: {{\"hello\": \"world\"}}\n\
             {}{r}S{f}fail{f}1{f}1{f}0{f}2{f}true{r}P{f}root::a{f}5{r}F{f}root::b{f}12{r}M{f}line1\n\"quoted\"\tline2{r}R{f}root::b{f}0.75{r}{}",
            framing.begin_tag, framing.end_tag
        );
        let payload = framing.extract_payload(&stdout).expect("framed payload");
        let flat = parse_native_flat_report_payload(payload, &framing).unwrap();
        assert_eq!(flat.outcome, "fail");
        assert_eq!(flat.passed, 1);
        assert_eq!(flat.failed, 1);
        assert_eq!(flat.total, 2);
        assert_eq!(flat.passed_names, vec!["root::a"]);
        assert_eq!(flat.passed_ms, vec![5]);
        assert_eq!(flat.failed_names, vec!["root::b"]);
        assert_eq!(flat.failed_ms, vec![12]);
        assert_eq!(flat.messages, vec!["line1\n\"quoted\"\tline2"]);
        assert_eq!(flat.priorities.get("root::b"), Some(&0.75));

        // Streaming reader extracts the exact same framed payload while discarding unrelated lines.
        let mut cursor = std::io::Cursor::new(stdout.as_bytes());
        let streamed = framing.read_payload_from(&mut cursor).unwrap().unwrap();
        assert_eq!(streamed, payload);

        // Missing framing reports a crash/failure (never an empty green report).
        assert!(framing.extract_payload("panicked before report").is_none());
        let mut bad_cursor = std::io::Cursor::new(b"panicked before report\n".as_slice());
        assert!(
            framing
                .read_payload_from(&mut bad_cursor)
                .unwrap()
                .is_none()
        );
        let mut crashed = TestReport::default();
        record_runner_crash(&mut crashed, "runner crashed".to_string());
        let summary = crashed.summary.expect("crash summary");
        assert_eq!(summary.outcome, "fail");
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.total, 1);
    }

    #[test]
    fn synthetic_test_driver_fn_name_avoids_user_collisions() {
        let clean = vec![(
            PathBuf::from("main.baml"),
            "function main() -> int { 1 }".into(),
        )];
        assert_eq!(synthetic_test_driver_fn_name(&clean), NATIVE_TEST_DRIVER_FN);

        let colliding = vec![(
            PathBuf::from("main.baml"),
            "function __baml_native_test_driver__() -> int { 1 }\n\
             function __baml_native_test_driver__1() -> int { 2 }"
                .into(),
        )];
        assert_eq!(
            synthetic_test_driver_fn_name(&colliding),
            format!("{NATIVE_TEST_DRIVER_FN}2")
        );
    }

    #[test]
    fn native_test_multi_framing_parses_multiple_packages_and_early_stop() {
        let f0 = NativeTestFraming::fresh();
        let f1 = NativeTestFraming::fresh();
        let f2 = NativeTestFraming::fresh();
        let stream = format!(
            "noise before\n{}payload_0\nline2{}between{}payload_1{}trailing\n",
            f0.begin_tag, f0.end_tag, f1.begin_tag, f1.end_tag
        );
        let mut cursor = std::io::Cursor::new(stream.as_bytes());
        let got = NativeTestFraming::read_multi_payloads_from(&[f0, f1, f2], &mut cursor).unwrap();
        assert_eq!(
            got,
            vec![
                Some("payload_0\nline2".to_string()),
                Some("payload_1".to_string()),
                None,
            ]
        );
    }

    #[test]
    fn workspace_native_harness_wires_packages_and_immediate_fail_fast() {
        let src = render_workspace_native_harness(
            &[
                ("__baml_ws_pkg_0", "__baml_native_test_driver__", true),
                ("__baml_ws_pkg_1", "__baml_native_test_driver__", false),
            ],
            1,
        );
        assert!(src.contains("function __baml_workspace_test_driver__() -> string"));
        assert!(src.contains("__baml_ws_pkg_0.__baml_native_test_driver__()"));
        assert!(src.contains("if (__r_0.1) { return __parts.join(\"\\n\"); }"));
        assert!(src.contains("__baml_ws_pkg_1.__baml_native_test_driver__()"));
        assert!(!src.contains("if (__r_1.1)"));
    }

    #[test]
    fn workspace_native_harness_runs_pure_packages_in_concurrency_bounded_waves() {
        let src = render_workspace_native_harness(
            &[
                ("__baml_ws_pkg_0", "__baml_native_test_driver__", false),
                ("__baml_ws_pkg_1", "__baml_native_test_driver__", false),
                ("__baml_ws_pkg_2", "__baml_native_test_driver__", false),
            ],
            2,
        );
        assert!(src.contains("spawn { __baml_ws_pkg_0.__baml_native_test_driver__() }"));
        assert!(src.contains("spawn { __baml_ws_pkg_1.__baml_native_test_driver__() }"));
        assert!(src.contains("await baml.future.all(__futs_0)"));
        // Third package runs in wave 1 (sequential singleton wave) so at most 2 run concurrently.
        assert!(src.contains("let __w_1 = __baml_ws_pkg_2.__baml_native_test_driver__();"));

        // `max_parallel_pkgs == 1` falls back to sequential execution (no `spawn`).
        let seq = render_workspace_native_harness(
            &[
                ("__baml_ws_pkg_0", "__baml_native_test_driver__", false),
                ("__baml_ws_pkg_1", "__baml_native_test_driver__", false),
            ],
            1,
        );
        assert!(!seq.contains("spawn {"));
    }

    #[test]
    fn short_circuit_summary_preserves_pass_outcome_when_merged() {
        let mut combined = TestSummary {
            outcome: "pass".into(),
            passed: 2,
            total: 2,
            ..TestSummary::default()
        };
        combined.merge(TestSummary::no_tests_selected());
        assert_eq!(combined.outcome, "pass");
        assert_eq!(combined.passed, 2);
        assert_eq!(combined.total, 2);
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
    }

    #[test]
    fn jsonl_keeps_summary_as_terminal_frame_when_why_present() {
        let with_summary = TestReport {
            tests: vec![TestResult {
                package: None,
                id: "root::t".into(),
                status: Some(TestStatus::Pass),
                duration_ms: Some(1),
                priority: None,
            }],
            summary: Some(TestSummary {
                outcome: "pass".into(),
                total: 1,
                passed: 1,
                ..TestSummary::default()
            }),
            why: vec![WhyPackage {
                package: None,
                since: "HEAD".into(),
                fallback_reasons: vec![],
                selected: vec![],
                blockers: vec![],
            }],
        };
        let frames = with_summary.jsonl();
        assert_eq!(frames.len(), 3);
        assert!(frames[1].get("why").is_some(), "why must precede summary");
        assert!(
            frames.last().unwrap().get("summary").is_some(),
            "summary must remain the terminal JSONL frame"
        );

        let list_report = TestReport {
            summary: None,
            ..with_summary
        };
        let list_frames = list_report.jsonl();
        assert_eq!(list_frames.len(), 2);
        assert!(list_frames.iter().all(|f| f.get("summary").is_none()));
        assert!(list_frames.last().unwrap().get("why").is_some());
    }

    #[test]
    fn captured_local_blockers_are_not_misclassified_as_globals() {
        use std::collections::BTreeMap;

        use baml_test_impact::{Assumptions, Reason, SelectedTests};

        let mut reasons = BTreeMap::new();
        reasons.insert(
            "suite/t1".to_string(),
            Reason::SharedState {
                state: "$capture:suite::x".to_string(),
                via: "suite/t2".to_string(),
                effects: vec![],
                unannotated_rust: vec![],
            },
        );
        reasons.insert(
            "suite/t2".to_string(),
            Reason::RequiredWriter {
                state: "$capture:suite::x".to_string(),
                for_test: "suite/t1".to_string(),
                effects: vec![],
                unannotated_rust: vec![],
            },
        );
        let selected = SelectedTests {
            sites: vec!["suite".to_string()],
            nested_only: BTreeMap::new(),
            site_filters: BTreeMap::new(),
            reasons,
            total: 2,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: Vec::new(),
        };
        let assumptions = Assumptions::default();

        // `build_why_package` must classify them as "captured local" rather than "mutable global".
        let inv = TestInvocation {
            package: None,
            profile_include: Vec::new(),
            profile_exclude: Vec::new(),
            cli_include: Vec::new(),
            cli_exclude: Vec::new(),
            list: true,
            fail_fast: FailFast::Off,
            fail_fast_explicit: false,
            fail_fast_ratio: 0.25,
            since: Some("HEAD".to_string()),
            since_explicit: true,
            narrow: true,
            no_prioritization: false,
            why: true,
            assumptions: Assumptions::default(),
            native: false,
            recipe: None,
            opt: None,
            native_flags: Default::default(),
            no_cache: false,
            output: Default::default(),
            logs: LogFilter::Info,
        };
        // Captured locals cannot be suppressed by `assume_isolated_globals`, so
        // `avoidable_selection` must not emit a misleading global-isolation hint.
        assert!(avoidable_selection(&selected, &assumptions, &inv).is_none());

        let why = build_why_package(Some("pkg"), "HEAD", &selected, &assumptions, &inv);
        assert_eq!(why.blockers.len(), 1);
        assert_eq!(why.blockers[0].kind, "captured local");
        assert_eq!(why.blockers[0].name, "$capture:suite::x");
        assert_eq!(why.blockers[0].tests, 2);
        assert!(
            why.blockers[0]
                .suggestion
                .contains("not affected by `assume_isolated_globals`")
        );
    }

    #[test]
    fn external_required_writer_populates_why_and_avoidable_causes() {
        use std::collections::BTreeMap;

        use baml_test_impact::{Assumptions, Reason, SelectedTests};

        let mut reasons = BTreeMap::new();
        reasons.insert(
            "writer".to_string(),
            Reason::RequiredWriter {
                state: "$external-fs".to_string(),
                for_test: "reader".to_string(),
                effects: vec!["FsWrite".to_string()],
                unannotated_rust: vec![],
            },
        );
        let selected = SelectedTests {
            sites: vec!["writer".to_string()],
            nested_only: BTreeMap::new(),
            site_filters: BTreeMap::new(),
            reasons,
            total: 1,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: Vec::new(),
        };
        let assumptions = Assumptions::default();

        let inv = TestInvocation {
            package: None,
            profile_include: Vec::new(),
            profile_exclude: Vec::new(),
            cli_include: Vec::new(),
            cli_exclude: Vec::new(),
            list: true,
            fail_fast: FailFast::Off,
            fail_fast_explicit: false,
            fail_fast_ratio: 0.25,
            since: Some("HEAD".to_string()),
            since_explicit: true,
            narrow: true,
            no_prioritization: false,
            why: true,
            assumptions: Assumptions::default(),
            native: false,
            recipe: None,
            opt: None,
            native_flags: Default::default(),
            no_cache: false,
            output: Default::default(),
            logs: LogFilter::Info,
        };
        let why = build_why_package(Some("pkg"), "HEAD", &selected, &assumptions, &inv);
        assert_eq!(why.blockers.len(), 1);
        assert_eq!(why.blockers[0].kind, "effect");
        assert_eq!(why.blockers[0].name, "FsWrite");

        let msg = avoidable_selection(&selected, &assumptions, &inv)
            .expect("external RequiredWriter with FsWrite should produce a warning");
        assert!(msg.contains("FsWrite: 1"), "unexpected msg: {msg}");
        assert!(
            !msg.contains("because they ."),
            "warning must not have empty cause: {msg}"
        );

        // Even if an external RequiredWriter has no effects or unannotated_rust
        // recorded, `avoidable_selection` must return `None` instead of emitting
        // a malformed `"because they ."` sentence.
        let mut empty_reasons = BTreeMap::new();
        empty_reasons.insert(
            "writer".to_string(),
            Reason::RequiredWriter {
                state: "$external-fs".to_string(),
                for_test: "reader".to_string(),
                effects: vec![],
                unannotated_rust: vec![],
            },
        );
        let empty_selected = SelectedTests {
            reasons: empty_reasons,
            ..selected
        };
        assert!(avoidable_selection(&empty_selected, &assumptions, &inv).is_none());
    }

    #[test]
    fn build_why_package_respects_cli_exclude_and_include_filters() {
        let mut reasons = std::collections::BTreeMap::new();
        reasons.insert(
            "main.baml::test:\"env_a\"".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        reasons.insert(
            "main.baml::test:\"env_b\"".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        let selected = baml_test_impact::SelectedTests {
            sites: vec!["s1".to_string(), "s2".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 2,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: Vec::new(),
            reasons,
        };
        let mut inv = TestInvocation {
            package: None,
            profile_include: Vec::new(),
            profile_exclude: Vec::new(),
            cli_include: Vec::new(),
            cli_exclude: vec!["env_b".to_string()],
            list: true,
            fail_fast: FailFast::Off,
            fail_fast_explicit: false,
            fail_fast_ratio: 0.25,
            since: Some("HEAD".to_string()),
            since_explicit: true,
            narrow: true,
            no_prioritization: false,
            why: true,
            assumptions: baml_test_impact::Assumptions::default(),
            native: false,
            recipe: None,
            opt: None,
            native_flags: Default::default(),
            no_cache: false,
            output: Default::default(),
            logs: LogFilter::Info,
        };

        let why = build_why_package(
            None,
            "HEAD",
            &selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(why.selected.len(), 1);
        assert_eq!(why.selected[0].declaration, "main.baml::test:\"env_a\"");
        assert_eq!(why.blockers.len(), 1);
        assert_eq!(why.blockers[0].name, "EnvRead");
        assert_eq!(why.blockers[0].tests, 1);

        inv.cli_exclude.clear();
        inv.cli_include = vec!["env_b".to_string()];
        let why_inc = build_why_package(
            None,
            "HEAD",
            &selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(why_inc.selected.len(), 1);
        assert_eq!(why_inc.selected[0].declaration, "main.baml::test:\"env_b\"");
        assert_eq!(why_inc.blockers[0].tests, 1);

        // Descendant-only exclude patterns (`root::env_a::*`, `env_a::`) must NOT
        // exclude the top-level leaf `root::env_a`, matching runtime registry rules.
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root::env_a::*".to_string(), "env_a::".to_string()];
        let why_leaf = build_why_package(
            None,
            "HEAD",
            &selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(why_leaf.selected.len(), 2);

        // Descendant-only include patterns (`root::env_a::child`, `root::env_a::*`)
        // must NOT select the top-level leaf `root::env_a`.
        inv.cli_exclude.clear();
        inv.cli_include = vec![
            "root::env_a::child".to_string(),
            "root::env_a::*".to_string(),
        ];
        let why_leaf_inc = build_why_package(
            None,
            "HEAD",
            &selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert!(why_leaf_inc.selected.is_empty());
        assert!(
            avoidable_selection(&selected, &baml_test_impact::Assumptions::default(), &inv)
                .is_none(),
            "avoidable_selection must ignore tests filtered out by CLI include/exclude"
        );

        // Testsets DO match descendant subtree exclude and include patterns.
        let mut ts_reasons = std::collections::BTreeMap::new();
        ts_reasons.insert(
            "main.baml::test:\"suite\"".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        let ts_selected = baml_test_impact::SelectedTests {
            sites: vec!["s1".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 1,
            known: None,
            testsets: std::collections::BTreeSet::from(["main.baml::test:\"suite\"".to_string()]),
            ordered_roots: Vec::new(),
            reasons: ts_reasons,
        };
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root::suite::*".to_string()];
        let why_ts_excl = build_why_package(
            None,
            "HEAD",
            &ts_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert!(why_ts_excl.selected.is_empty());

        // A container-only glob (`root::*suite`) does NOT prove descendants are
        // excluded (e.g. `root::suite::child` does not end in `suite`).
        inv.cli_exclude = vec!["root::*suite".to_string()];
        let why_ts_container_glob = build_why_package(
            None,
            "HEAD",
            &ts_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(why_ts_container_glob.selected.len(), 1);

        // Plain child includes (`child`) keep testsets eligible, while
        // incompatible glob prefixes (`root::other::*`) exclude them.
        inv.cli_exclude.clear();
        inv.cli_include = vec!["child".to_string()];
        let why_ts_plain = build_why_package(
            None,
            "HEAD",
            &ts_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(why_ts_plain.selected.len(), 1);

        inv.cli_include = vec!["root::other::*".to_string()];
        let why_ts_other_glob = build_why_package(
            None,
            "HEAD",
            &ts_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert!(why_ts_other_glob.selected.is_empty());

        inv.cli_include = vec!["root::suite::child".to_string()];
        let why_ts_inc = build_why_package(
            None,
            "HEAD",
            &ts_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(why_ts_inc.selected.len(), 1);

        // Folder namespaces follow `baml_base::namespace::namespace_path` (`root.<dir>::<name>`).
        let mut ns_reasons = std::collections::BTreeMap::new();
        ns_reasons.insert(
            "oauth/login.baml::test:\"same\"".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        let ns_selected = baml_test_impact::SelectedTests {
            sites: vec!["s1".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 1,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: Vec::new(),
            reasons: ns_reasons,
        };
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root.oauth::same".to_string()];
        let why_ns = build_why_package(
            None,
            "HEAD",
            &ns_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert!(why_ns.selected.is_empty());
        assert!(why_ns.blockers.is_empty());

        // Same-kind duplicate declarations (`#1` in analyzer) map to runtime `#2` IDs,
        // while a leaf `test "same"` followed by `testset "same"` keep separate counters
        // so the testset stays `root::same` (matching `testing/registry.baml`).
        let mut dup_reasons = std::collections::BTreeMap::new();
        dup_reasons.insert(
            "main.baml::test:\"same\"".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        dup_reasons.insert(
            "main.baml::test:\"same\"#1".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        let dup_selected = baml_test_impact::SelectedTests {
            sites: vec!["s1".to_string(), "s2".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 2,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: vec![
                baml_test_impact::OrderedRoot {
                    key: "main.baml::test:\"same\"".to_string(),
                    parent: None,
                    is_testset: false,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::test:\"same\"#1".to_string(),
                    parent: None,
                    is_testset: false,
                },
            ],
            reasons: dup_reasons,
        };
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root::same#2".to_string()];
        let why_dup = build_why_package(
            None,
            "HEAD",
            &dup_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(why_dup.selected.len(), 1);
        assert_eq!(why_dup.selected[0].declaration, "main.baml::test:\"same\"");
        assert_eq!(why_dup.blockers.len(), 1);
        assert_eq!(why_dup.blockers[0].tests, 1);

        // Mixed leaf `test "same"` + `testset "same"`: testset stays `root::same`.
        let mut mixed_reasons = std::collections::BTreeMap::new();
        mixed_reasons.insert(
            "main.baml::testset:\"same\"".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        let mixed_selected = baml_test_impact::SelectedTests {
            sites: vec!["s2".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 2,
            known: None,
            testsets: std::collections::BTreeSet::from(["main.baml::testset:\"same\"".to_string()]),
            ordered_roots: vec![
                baml_test_impact::OrderedRoot {
                    key: "main.baml::test:\"same\"".to_string(),
                    parent: None,
                    is_testset: false,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"same\"".to_string(),
                    parent: None,
                    is_testset: true,
                },
            ],
            reasons: mixed_reasons,
        };
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root::same::*".to_string()];
        let why_mixed = build_why_package(
            None,
            "HEAD",
            &mixed_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert!(
            why_mixed.selected.is_empty(),
            "testset following same-named leaf must remain root::same and match root::same::*"
        );
        assert!(why_mixed.blockers.is_empty());

        // Static nested leaf `root::suite::leaf` resolves through its parent testset
        // so `-x root::suite::leaf` removes it from `--why` and avoidable warnings.
        let mut nested_reasons = std::collections::BTreeMap::new();
        nested_reasons.insert(
            "main.baml::testset:\"suite\"::test:\"leaf\"".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        let nested_selected = baml_test_impact::SelectedTests {
            sites: vec!["s1".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 1,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: vec![
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"suite\"".to_string(),
                    parent: None,
                    is_testset: true,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"suite\"::test:\"leaf\"".to_string(),
                    parent: Some("main.baml::testset:\"suite\"".to_string()),
                    is_testset: false,
                },
            ],
            reasons: nested_reasons,
        };
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root::suite::leaf".to_string()];
        let why_nested = build_why_package(
            None,
            "HEAD",
            &nested_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert!(
            why_nested.selected.is_empty(),
            "excluded nested static leaf must be filtered out of --why"
        );
        assert!(why_nested.blockers.is_empty());
        assert!(
            avoidable_selection(
                &nested_selected,
                &baml_test_impact::Assumptions::default(),
                &inv,
            )
            .is_none(),
            "excluded nested static leaf must not trigger avoidable_selection"
        );

        // Collector-scoped counters: a nested child inside `testset "foo#x"` must
        // NOT increment the top-level counter for `root::foo`, so the second
        // top-level `test "foo"` remains `root::foo#2` (not `#3`).
        let mut scoped_reasons = std::collections::BTreeMap::new();
        scoped_reasons.insert(
            "main.baml::test:\"foo\"#1".to_string(),
            baml_test_impact::Reason::HasEffects {
                effects: vec!["EnvRead".to_string()],
                unannotated_rust: Vec::new(),
            },
        );
        let scoped_selected = baml_test_impact::SelectedTests {
            sites: vec!["s3".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 3,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: vec![
                baml_test_impact::OrderedRoot {
                    key: "main.baml::test:\"foo\"".to_string(),
                    parent: None,
                    is_testset: false,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"foo#x\"".to_string(),
                    parent: None,
                    is_testset: true,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"foo#x\"::test:\"child\"".to_string(),
                    parent: Some("main.baml::testset:\"foo#x\"".to_string()),
                    is_testset: false,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::test:\"foo\"#1".to_string(),
                    parent: None,
                    is_testset: false,
                },
            ],
            reasons: scoped_reasons,
        };
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root::foo#2".to_string()];
        let why_scoped = build_why_package(
            None,
            "HEAD",
            &scoped_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert!(
            why_scoped.selected.is_empty(),
            "nested test under foo#x must not shift top-level root::foo#2 count"
        );

        // Nested static duplicate (e.g. second `test "case"` after a loop):
        // do NOT guess `#2`, so `-x root::many::case#2` preserves its explanation.
        let mut loop_dup_reasons = std::collections::BTreeMap::new();
        loop_dup_reasons.insert(
            "main.baml::testset:\"many\"::test:\"case\"#1".to_string(),
            baml_test_impact::Reason::Changed,
        );
        let loop_dup_selected = baml_test_impact::SelectedTests {
            sites: vec!["s2".to_string()],
            nested_only: std::collections::BTreeMap::new(),
            site_filters: std::collections::BTreeMap::new(),
            total: 2,
            known: None,
            testsets: std::collections::BTreeSet::new(),
            ordered_roots: vec![
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"many\"".to_string(),
                    parent: None,
                    is_testset: true,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"many\"::test:\"case\"".to_string(),
                    parent: Some("main.baml::testset:\"many\"".to_string()),
                    is_testset: false,
                },
                baml_test_impact::OrderedRoot {
                    key: "main.baml::testset:\"many\"::test:\"case\"#1".to_string(),
                    parent: Some("main.baml::testset:\"many\"".to_string()),
                    is_testset: false,
                },
            ],
            reasons: loop_dup_reasons,
        };
        inv.cli_include.clear();
        inv.cli_exclude = vec!["root::many::case#2".to_string()];
        let why_loop_dup = build_why_package(
            None,
            "HEAD",
            &loop_dup_selected,
            &baml_test_impact::Assumptions::default(),
            &inv,
        );
        assert_eq!(
            why_loop_dup.selected.len(),
            1,
            "nested duplicate declaration must fall back conservatively rather than guessing #2"
        );
    }
}

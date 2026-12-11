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
use serde::Serialize;
use sys_native::CallId;

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style},
    reporter::Reporter,
};

/// Run BAML tests.
///
/// With no filters, runs every test selected by the active profile, or every
/// project test when no profile is configured. Use `--list` to discover the
/// canonical IDs accepted by `--include` and `--exclude`.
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
  --project-dir, --agent-skill-check, --features, --output-format, or --help.
  With no default profile, all tests are selected.

INCREMENTAL TESTING:
  In a git repository, `baml test` runs only the tests the changes since
  `--since` (default `HEAD`) can affect, most likely affected first, and stops
  soon after a failure. `--all` runs every test. In CI, pass the revision the
  change is based on, such as a pull request's base: `--since "$BASE_SHA"`.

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

  Run tests in the payments namespace:
    baml test -i "root.payments::*"

  Run integration tests except slow tests:
    baml test -i "*::integration::*" -x "slow""#)]
pub struct TestArgs {
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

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

    /// Compile and run tests natively via Cranelift (AOT) instead of the VM.
    #[arg(long, help_heading = "Build options")]
    native: bool,

    /// Continue building native Rust extensions even when fresh `todo!()`
    /// scaffolds were just written (requires `--native`).
    #[arg(long, help_heading = "Build options")]
    allow_todo: bool,

    /// Path to prebuilt `libbex2_runtime.a` (or `bex2_runtime.lib`) for
    /// `--native` linking.
    #[arg(long, value_name = "PATH", hide = true)]
    runtime_lib: Option<PathBuf>,

    /// Directory containing prebuilt native stdlib static archives
    /// (`libstd_*.a` / `std_*.lib`) for `--native` linking.
    #[arg(long, value_name = "DIR", hide = true)]
    std_lib_dir: Option<PathBuf>,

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

#[derive(Debug)]
struct TestInvocation {
    native: bool,
    allow_todo: bool,
    list: bool,
    /// The revision to compare with: `--since`, else `HEAD` unless `--all`
    /// or there is none.
    since: Option<String>,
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
    pub(crate) fn from_cli_matches(
        matches: &clap::ArgMatches,
        output: crate::output::OutputArgs,
    ) -> Self {
        let explicitly_set = |id| {
            matches
                .value_source(id)
                .is_some_and(|source| source != clap::parser::ValueSource::DefaultValue)
        };
        Self {
            preset: explicitly_set("preset").then_some(output.preset),
            color: explicitly_set("color").then_some(output.color).flatten(),
            hyperlinks: explicitly_set("hyperlinks")
                .then_some(output.hyperlinks)
                .flatten(),
            diagnostic_format: explicitly_set("diagnostic_format")
                .then_some(output.diagnostic_format)
                .flatten(),
        }
    }

    fn from_profile_matches(matches: &clap::ArgMatches, output: crate::output::OutputArgs) -> Self {
        let supplied =
            |id| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
        Self {
            preset: supplied("preset").then_some(output.preset),
            color: supplied("color").then_some(output.color).flatten(),
            hyperlinks: supplied("hyperlinks")
                .then_some(output.hyperlinks)
                .flatten(),
            diagnostic_format: supplied("diagnostic_format")
                .then_some(output.diagnostic_format)
                .flatten(),
        }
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
}

#[derive(Debug, Serialize)]
pub(crate) struct TestResult {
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
}

impl Report for TestReport {
    const JSONL: bool = true;

    fn text(&self, out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        for test in &self.tests {
            let ms = test
                .duration_ms
                .map(|ms| format!(" ({ms}ms)"))
                .unwrap_or_default();
            match test.status {
                None => writeln!(out, "  {}  (<testset>)", test.id)?,
                Some(TestStatus::Pass) => writeln!(out, "PASS {}{ms}", test.id)?,
                Some(TestStatus::Tolerated) => writeln!(out, "TOLERATED {}{ms}", test.id)?,
                Some(TestStatus::Fail) => writeln!(out, "FAIL {}{ms}", test.id)?,
                Some(TestStatus::Skipped) => writeln!(out, "SKIP {}", test.id)?,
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

impl TestArgs {
    fn execute(&self, cx: &CommandContext, report: &mut TestReport) -> Result<ExitCode> {
        let reporter = Reporter::new();
        // ── 1. Load project ────────────────────────────────────────────────
        let session = crate::project_session::ProjectSession::open(cx.project_dir.as_deref())?;
        let invocation =
            self.resolve_invocation(session.resolved.manifest.as_deref(), session.root())?;
        crate::output::init(invocation.output)?;
        if session.is_empty() {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                session.root().display()
            ));
            return Ok(crate::ExitCode::Failure);
        }

        // Narrowing analyzes the change on its own thread while the
        // priorities are ranked and the engine compiles and starts.
        let impact = match &invocation.since {
            Some(rev) if invocation.narrow => Some(crate::since::spawn(
                &session.resolved,
                rev,
                invocation.assumptions.clone(),
            )),
            _ => None,
        };
        let ranking = match &invocation.since {
            Some(rev) if !invocation.no_prioritization => {
                Some(spawn_change_priorities(&session, rev))
            }
            _ => None,
        };

        let db = &session.db;
        let package = session.package;
        // ── 2. Diagnostics ─────────────────────────────────────────────
        // Keep `baml test` quiet during the compile phase. `baml check`
        // and `baml generate` own the compile/count progress lines.
        let diagnostics = baml_db::ProjectDiagnostics::collect(db);
        // A refused world renders its errors as run/pack do; `test`
        // reports the failure through its exit code.
        let world = match baml_db::CheckedWorld::check(&diagnostics, package) {
            Ok(world) => world,
            Err(refused) => {
                let rendered =
                    crate::check_command::render_project_diagnostics(db, refused.errors());
                eprintln!("{rendered}");
                return Ok(crate::ExitCode::Failure);
            }
        };

        if invocation.native {
            drop(world);
            drop(diagnostics);
            return self
                .execute_native(cx, session, invocation, impact, ranking, &reporter, report);
        }

        // 3. Compile + engine + runtime
        let mut program = world
            .compile(crate::project_session::CLI_OPT_LEVEL)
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
        let priorities = match ranking.map(std::thread::JoinHandle::join) {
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
                    &reporter,
                    "test prioritization",
                    "running tests in registration order",
                );
                Vec::new()
            }
        };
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
        let mut run_ctx = RunCtx {
            engine: &engine,
            rt: &rt,
            cancel: &cancel,
            unhandled_spawn_failures: &unhandled_spawn_failures,
            logs: invocation.logs,
            shutdown_timeout: self.shutdown.shutdown_timeout,
            test_timeout: self.test_timeout,
            max_concurrency: self.max_concurrency,
            priorities: &priorities,
            fail_fast: invocation.fail_fast,
            fail_fast_ratio: invocation.fail_fast_ratio,
        };

        // ── 5. Resolve the testset registry handle ─────────────────────────
        // `testing.registry()` returns a live `testing.TestRegistry` handle
        // for the root package (empty when it declares no tests). All
        // discovery/filtering/execution then happens inside that package via
        // `run_filtered` / `list_filtered`.
        reporter.spin("Discovering", "tests");
        let registry = match rt.block_on(
            engine.call_function_bound_args(
                "testing.registry",
                vec![bex_engine::BexCallArg::OmittedDefault],
                FunctionCallContextBuilder::new(CallId::next())
                    .with_cancel_token(cancel.clone())
                    .build(),
                false, // a handle to the live registry, not a deep copy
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
                // A failure resolving the registry (vs. a project with no
                // tests, which returns Null) is a real error — don't silently
                // continue as if there were no testset tests.
                crate::reporter::print_error(format_args!("testset discovery failed: {e}"));
                finish_engine(&run_ctx, &reporter, bex_engine::ProcessStatus::Error);
                return Ok(crate::ExitCode::Failure);
            }
        };

        // Narrow the registry to the tests the change can affect.
        let impact = impact.and_then(|thread| match thread.join() {
            Ok(result) => Some(result),
            Err(_) => {
                warn_analysis_panicked(&reporter, "test impact analysis", "running every test");
                // The fallback promises every test, so the default cutoff
                // must not skip any.
                if !invocation.fail_fast_explicit {
                    run_ctx.fail_fast = FailFast::Off;
                }
                None
            }
        });
        if let Some(impact) = impact {
            match impact {
                Ok(impact) => {
                    if let Some(reg) = &registry {
                        match apply_impact(&run_ctx, &reporter, reg, &impact) {
                            Ok(false) if !invocation.fail_fast_explicit => {
                                run_ctx.fail_fast = FailFast::Off;
                            }
                            Ok(_) => {}
                            Err(e) => {
                                crate::reporter::print_error(format_args!("{e}"));
                                finish_engine(
                                    &run_ctx,
                                    &reporter,
                                    bex_engine::ProcessStatus::Error,
                                );
                                return Ok(crate::ExitCode::Failure);
                            }
                        }
                    }
                }
                Err(e) => {
                    crate::reporter::print_anyhow_error(&e);
                    finish_engine(&run_ctx, &reporter, bex_engine::ProcessStatus::Error);
                    return Ok(crate::ExitCode::Failure);
                }
            }
        }

        // 5. List mode
        if invocation.list {
            let testset_names = match &registry {
                Some(reg) => match list_selected_testset_names(&run_ctx, reg, &invocation) {
                    Ok(names) => names,
                    Err(e) => {
                        crate::reporter::print_error(format_args!("failed to list tests: {e}"));
                        finish_engine(&run_ctx, &reporter, bex_engine::ProcessStatus::Error);
                        return Ok(crate::ExitCode::Failure);
                    }
                },
                None => Vec::new(),
            };

            if finish_engine(&run_ctx, &reporter, bex_engine::ProcessStatus::Success) != 0 {
                return Ok(crate::ExitCode::Failure);
            }

            let status = list_tests(&reporter, testset_names, report);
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
        let unhandled_spawn_failure_count = finish_engine(&run_ctx, &reporter, status);
        if unhandled_spawn_failure_count != 0 {
            summary.failed += unhandled_spawn_failure_count;
            summary.total += unhandled_spawn_failure_count;
            command_failed = true;
            summary.outcome = "fail".to_owned();
        }
        // No flat report was read: nothing ran, or the run itself failed.
        if summary.outcome.is_empty() {
            summary.outcome = if command_failed { "fail" } else { "pass" }.to_owned();
        }
        let TestSummary {
            passed,
            failed,
            tolerated,
            skipped,
            skipped_unknown,
            total,
            ..
        } = summary;
        report.summary = Some(summary);
        attach_priorities(report, &priorities);

        // Tests that were selected but all skipped still report as skipped.
        if total == 0 && skipped == 0 && !skipped_unknown {
            reporter.finish("Finished", "no tests selected");
            return Ok(crate::ExitCode::Success);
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
            Ok(crate::ExitCode::Failure)
        } else {
            reporter.finish("Finished", line);
            Ok(crate::ExitCode::Success)
        }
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
        let since = self
            .since
            .clone()
            .or_else(|| profile_args.as_ref().and_then(|p| p.test.since.clone()))
            .or_else(|| {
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
        let allow_todo =
            self.allow_todo || profile_args.as_ref().is_some_and(|p| p.test.allow_todo);
        if !native {
            if allow_todo {
                crate::usage_bail!("`--allow-todo` can only be used with `--native`.");
            }
            if self.runtime_lib.is_some() {
                crate::usage_bail!("`--runtime-lib` can only be used with `--native`.");
            }
            if self.std_lib_dir.is_some() {
                crate::usage_bail!("`--std-lib-dir` can only be used with `--native`.");
            }
        }

        let invocation = TestInvocation {
            native,
            allow_todo,
            // Boolean flags compose naturally. Future value-taking scalar test
            // options should use clap value-source tracking so an explicit CLI
            // value overrides the profile value.
            list: self.list || profile_args.as_ref().is_some_and(|p| p.test.list),
            since,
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
                    | "--agent-skill-check"
                    | "--features"
                    | "--output-format"
                    | "--help"
                    | "-h"
            ) || token.starts_with("--profile=")
                || token.starts_with("--project-dir=")
                || token.starts_with("--agent-skill-check=")
                || token.starts_with("--features=")
                || token.starts_with("--output-format=");
            if bootstrap {
                anyhow::bail!(
                    "invalid argument `{token}` in test profile `{name}`: profile args cannot contain --profile, --no-profile, --project-dir, --agent-skill-check, --features, --output-format, or --help"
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
        _cx: &CommandContext,
        mut session: crate::project_session::ProjectSession,
        invocation: TestInvocation,
        impact: Option<std::thread::JoinHandle<Result<crate::since::Impact>>>,
        ranking: Option<std::thread::JoinHandle<Result<Vec<(String, f64)>>>>,
        reporter: &Reporter,
        report: &mut TestReport,
    ) -> Result<ExitCode> {
        // 1. Collect `--since` priorities and impact selection before synthesizing
        //    the native test driver so both are baked directly into the driver call.
        let priorities = match ranking.map(std::thread::JoinHandle::join) {
            None => Vec::new(),
            Some(Ok(Ok(priorities))) => priorities,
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
        };

        let mut fail_fast = invocation.fail_fast;
        let impact_result = impact.and_then(|thread| match thread.join() {
            Ok(result) => Some(result),
            Err(_) => {
                warn_analysis_panicked(reporter, "test impact analysis", "running every test");
                if !invocation.fail_fast_explicit {
                    fail_fast = FailFast::Off;
                }
                None
            }
        });

        let retain_sites: Option<(Vec<String>, Option<Vec<String>>)> = match impact_result {
            None => None,
            Some(Err(e)) => {
                crate::reporter::print_anyhow_error(&e);
                return Ok(ExitCode::Failure);
            }
            Some(Ok(impact)) => match &impact.selection {
                baml_test_impact::Selection::All { reasons } => {
                    for reason in reasons {
                        reporter.warning(format_args!(
                            "running every test, since changes since `{}` cannot be narrowed: {reason}",
                            impact.rev
                        ));
                    }
                    if !invocation.fail_fast_explicit {
                        fail_fast = FailFast::Off;
                    }
                    None
                }
                baml_test_impact::Selection::Some(selected) => {
                    crate::reporter::print_note(format_args!(
                        "Selected {} of {} test declarations affected by changes since `{}`{}{}; `baml test --all` runs every test",
                        selected.sites.len(),
                        selected.total,
                        impact.rev,
                        reason_breakdown(&selected.reasons),
                        impact
                            .assumptions
                            .describe()
                            .map_or_else(String::new, |note| format!(", {note}")),
                    ));
                    if let Some(warning) = avoidable_selection(selected, &impact.assumptions) {
                        reporter.warning(warning);
                    }
                    Some((selected.sites.clone(), selected.known.clone()))
                }
            },
        };

        let max_concurrency = self.max_concurrency.map_or_else(
            || {
                i64::try_from(
                    std::thread::available_parallelism().map_or(8, std::num::NonZero::get) * 2,
                )
                .unwrap_or(16)
            },
            i64::from,
        );
        let test_timeout_ms = self.test_timeout.0.map_or(0, |limit| {
            i64::try_from(limit.as_millis()).unwrap_or(i64::MAX).max(1)
        });

        // 2. Synthesize pure-delimiter-framed native test driver (never uses
        //    `baml.string.replace`, so pure-BAML tests never pull in `std_regex`).
        let framing = NativeTestFraming::fresh();
        let driver_source = render_native_test_driver(
            &framing,
            &invocation,
            retain_sites
                .as_ref()
                .map(|(s, k)| (s.as_slice(), k.as_deref())),
            &priorities,
            max_concurrency,
            test_timeout_ms,
            fail_fast,
        );
        let occupied: Vec<PathBuf> = session
            .resolved
            .files
            .iter()
            .map(|(p, _)| p.clone())
            .collect();
        let driver_path = synthetic_test_driver_path(session.root(), &occupied);
        session
            .db
            .add_or_update_file_in(session.package, &driver_path, &driver_source);

        // 3. Re-check with synthetic driver and lower to linked MIR.
        let linked = {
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
                .compile_linked_mir(crate::project_session::CLI_OPT_LEVEL)
                .map_err(|e| anyhow!("compilation failed: {e}"))?
        };

        let callables = crate::pack_command::collect_native_callables(&linked);
        let driver_target =
            crate::pack_command::find_native_callable(&callables, NATIVE_TEST_DRIVER_FN)?
                .ok_or_else(|| {
                    anyhow!("synthetic native test driver `{NATIVE_TEST_DRIVER_FN}` not found")
                })?;

        // 4. Build native test runner executable into a tempdir (Dev profile).
        let temp_dir = tempfile::Builder::new()
            .prefix("baml-test-native-")
            .tempdir()
            .context("failed to create temporary directory for native tests")?;
        let target_triple = crate::native_link::host_target_triple();
        let bin_name = if target_triple.contains("windows-msvc") {
            "baml_test_native.exe"
        } else {
            "baml_test_native"
        };
        let exe_path = temp_dir.path().join(bin_name);

        let roots = baml_cranelift::CompileRoots {
            funcs: vec![driver_target.func_id],
            types: Vec::new(),
            globals: Vec::new(),
        };
        let pack_mode = baml_cranelift::PackMode::Single {
            func_index: 0,
            display_name: driver_target.display_name,
        };
        let config = crate::native_build::NativeBuildConfig {
            target_triple: &target_triple,
            profile: crate::native_build::NativeBuildProfile::Dev,
            runtime_lib: self.runtime_lib.as_deref(),
            std_lib_dir: self.std_lib_dir.as_deref(),
            allow_todo: invocation.allow_todo,
            reporter,
        };

        let built_path = match crate::native_build::build_native_executable(
            &session.db,
            session.package,
            &linked,
            &roots,
            &pack_mode,
            &exe_path,
            &config,
        )? {
            crate::native_build::NativeBuildOutcome::Built { output_path, .. } => output_path,
            crate::native_build::NativeBuildOutcome::Scaffolded { .. } => {
                drop(temp_dir);
                return Ok(ExitCode::Usage);
            }
        };

        // 5. Run child test binary with captured stdout so unstructured program
        //    prints never corrupt structured JSON/JSONL CLI output.
        reporter.spin(
            if invocation.list {
                "Discovering"
            } else {
                "Running"
            },
            "tests (native)",
        );
        let output = std::process::Command::new(&built_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .output()
            .with_context(|| {
                format!(
                    "failed to execute native test binary {}",
                    built_path.display()
                )
            })?;
        drop(temp_dir);

        let stdout_text = String::from_utf8_lossy(&output.stdout);
        let framed = framing.extract_payload(&stdout_text);
        let Some(payload) = framed else {
            let reason = if output.status.success() {
                "native test runner exited without emitting a test report".to_string()
            } else {
                format!(
                    "native test runner crashed or exited abnormally ({}) without emitting a test report",
                    output.status
                )
            };
            crate::reporter::print_error(&reason);
            record_runner_crash(report, reason);
            return Ok(ExitCode::Failure);
        };

        if !output.status.success() {
            let reason = format!(
                "native test runner exited with status {} after emitting output",
                output.status
            );
            crate::reporter::print_error(&reason);
            record_runner_crash(report, reason);
            return Ok(ExitCode::Failure);
        }

        if invocation.list {
            let tests = parse_native_list_payload(payload, &framing)?;
            let status = list_tests(reporter, tests, report);
            attach_priorities(report, &priorities);
            return Ok(status);
        }

        let flat = parse_native_flat_report_payload(payload, &framing)?;
        let mut summary = TestSummary::default();
        let command_failed = consume_flat_report(flat, report, &mut summary);
        if summary.outcome.is_empty() {
            summary.outcome = if command_failed { "fail" } else { "pass" }.to_owned();
        }
        let TestSummary {
            passed,
            failed,
            tolerated,
            skipped,
            skipped_unknown,
            total,
            ..
        } = summary;
        report.summary = Some(summary);
        attach_priorities(report, &priorities);

        if total == 0 && skipped == 0 && !skipped_unknown {
            reporter.finish("Finished", "no tests selected");
            return Ok(ExitCode::Success);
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
            crate::reporter::print_error(format_args!("test failures: {line}"));
            Ok(ExitCode::Failure)
        } else {
            reporter.finish("Finished", line);
            Ok(ExitCode::Success)
        }
    }
}

const NATIVE_TEST_DRIVER_FN: &str = "__baml_native_test_driver__";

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

    fn extract_payload<'a>(&self, stdout: &'a str) -> Option<&'a str> {
        let (_, after_begin) = stdout.split_once(&self.begin_tag)?;
        let (payload, _) = after_begin.split_once(&self.end_tag)?;
        Some(payload)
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

fn baml_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn baml_string_array_literal(items: &[String]) -> String {
    let inner = items
        .iter()
        .map(|s| baml_string_literal(s))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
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

fn baml_float_array_literal(values: &[f64]) -> String {
    let inner = values
        .iter()
        .map(|&v| baml_float_literal(v))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{inner}]")
}

#[allow(clippy::too_many_arguments)]
fn render_native_test_driver(
    framing: &NativeTestFraming,
    invocation: &TestInvocation,
    retain_sites: Option<(&[String], Option<&[String]>)>,
    priorities: &[(String, f64)],
    max_concurrency: i64,
    test_timeout_ms: i64,
    fail_fast: FailFast,
) -> String {
    use std::fmt::Write as _;

    let prio_names: Vec<String> = priorities.iter().map(|(id, _)| id.clone()).collect();
    let prio_vals: Vec<f64> = priorities.iter().map(|(_, p)| *p).collect();

    let mut src = String::new();
    let _ = writeln!(src, "function {NATIVE_TEST_DRIVER_FN}() -> string {{");
    let _ = writeln!(src, "    let reg = testing.registry();");

    if let Some((sites, known)) = retain_sites {
        let _ = writeln!(
            src,
            "    let __sites: string[] = {};",
            baml_string_array_literal(sites)
        );
        match known {
            Some(known_sites) => {
                let _ = writeln!(
                    src,
                    "    let __known: string[]? = {};",
                    baml_string_array_literal(known_sites)
                );
            }
            None => {
                let _ = writeln!(src, "    let __known: string[]? = null;");
            }
        }
        let _ = writeln!(src, "    reg.retain_sites(__sites, __known);");
    }

    let _ = writeln!(
        src,
        "    let __p_inc: string[] = {};",
        baml_string_array_literal(&invocation.profile_include)
    );
    let _ = writeln!(
        src,
        "    let __p_exc: string[] = {};",
        baml_string_array_literal(&invocation.profile_exclude)
    );
    let _ = writeln!(
        src,
        "    let __c_inc: string[] = {};",
        baml_string_array_literal(&invocation.cli_include)
    );
    let _ = writeln!(
        src,
        "    let __c_exc: string[] = {};",
        baml_string_array_literal(&invocation.cli_exclude)
    );
    let _ = writeln!(
        src,
        "    let __prio_names: string[] = {};",
        baml_string_array_literal(&prio_names)
    );
    let _ = writeln!(
        src,
        "    let __prio_vals: float[] = {};",
        baml_float_array_literal(&prio_vals)
    );
    let _ = writeln!(
        src,
        "    let __fsep: string = {};",
        baml_string_literal(&framing.field_sep)
    );
    let _ = writeln!(
        src,
        "    let __rsep: string = {};",
        baml_string_literal(&framing.record_sep)
    );
    let _ = writeln!(src, "    let __out: string[] = [];");
    let _ = writeln!(
        src,
        "    __out.push({});",
        baml_string_literal(&framing.begin_tag)
    );

    if invocation.list {
        let _ = writeln!(
            src,
            "    let __ranked = reg.list_filtered_ranked(__p_inc, __p_exc, __c_inc, __c_exc, __prio_names, __prio_vals);"
        );
        let _ = writeln!(src, "    let __names = __ranked.0;");
        let _ = writeln!(src, "    let __prios = __ranked.1;");
        let _ = writeln!(src, "    for (let __name in __names) {{");
        let _ = writeln!(src, "        let __p_str = match (__prios.get(__name)) {{");
        let _ = writeln!(src, "            let __v: float => `${{__v}}`,");
        let _ = writeln!(src, "            null => \"\",");
        let _ = writeln!(src, "        }};");
        let _ = writeln!(
            src,
            "        __out.push(`L${{__fsep}}${{__name}}${{__fsep}}${{__p_str}}`);"
        );
        let _ = writeln!(src, "    }}");
    } else {
        let _ = writeln!(
            src,
            "    let __flat = reg.run_filtered(__p_inc, __p_exc, __c_inc, __c_exc, {max_concurrency}, {test_timeout_ms}, __prio_names, __prio_vals, {}, {});",
            baml_string_literal(fail_fast.as_str()),
            baml_float_literal(invocation.fail_fast_ratio),
        );
        let _ = writeln!(
            src,
            "    __out.push(`S${{__fsep}}${{__flat.outcome}}${{__fsep}}${{__flat.passed}}${{__fsep}}${{__flat.failed}}${{__fsep}}${{__flat.tolerated}}${{__fsep}}${{__flat.total}}${{__fsep}}${{__flat.skipped_names_known}}`);"
        );
        for (tag, names_field, ms_field) in [
            ("P", "passed_names", "passed_ms"),
            ("T", "tolerated_names", "tolerated_ms"),
            ("F", "failed_names", "failed_ms"),
        ] {
            let _ = writeln!(src, "    let __i_{tag} = 0;");
            let _ = writeln!(
                src,
                "    while (__i_{tag} < __flat.{names_field}.length()) {{"
            );
            let _ = writeln!(src, "        let __n = __flat.{names_field}[__i_{tag}];");
            let _ = writeln!(
                src,
                "        let __ms = if (__i_{tag} < __flat.{ms_field}.length()) {{ `${{__flat.{ms_field}[__i_{tag}]}}` }} else {{ \"\" }};"
            );
            let _ = writeln!(
                src,
                "        __out.push(`{tag}${{__fsep}}${{__n}}${{__fsep}}${{__ms}}`);"
            );
            let _ = writeln!(src, "        __i_{tag} = __i_{tag} + 1;");
            let _ = writeln!(src, "    }}");
        }
        let _ = writeln!(src, "    for (let __sk in __flat.skipped_names) {{");
        let _ = writeln!(src, "        __out.push(`K${{__fsep}}${{__sk}}`);");
        let _ = writeln!(src, "    }}");
        let _ = writeln!(src, "    for (let __msg in __flat.messages) {{");
        let _ = writeln!(src, "        __out.push(`M${{__fsep}}${{__msg}}`);");
        let _ = writeln!(src, "    }}");
        let _ = writeln!(
            src,
            "    for (let (let __pk, let __pv) in __flat.priorities.entries()) {{"
        );
        let _ = writeln!(
            src,
            "        __out.push(`R${{__fsep}}${{__pk}}${{__fsep}}${{__pv}}`);"
        );
        let _ = writeln!(src, "    }}");
    }

    let _ = writeln!(
        src,
        "    __out.push({});",
        baml_string_literal(&framing.end_tag)
    );
    let _ = writeln!(src, "    __out.join(__rsep)");
    let _ = writeln!(src, "}}");
    src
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
            Some("P") if fields.len() >= 3 => {
                passed_names.push(fields[1].to_string());
                if !fields[2].is_empty()
                    && let Ok(ms) = fields[2].parse::<i64>()
                {
                    passed_ms.push(ms);
                }
            }
            Some("T") if fields.len() >= 3 => {
                tolerated_names.push(fields[1].to_string());
                if !fields[2].is_empty()
                    && let Ok(ms) = fields[2].parse::<i64>()
                {
                    tolerated_ms.push(ms);
                }
            }
            Some("F") if fields.len() >= 3 => {
                failed_names.push(fields[1].to_string());
                if !fields[2].is_empty()
                    && let Ok(ms) = fields[2].parse::<i64>()
                {
                    failed_ms.push(ms);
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
fn list_tests(reporter: &Reporter, tests: Vec<TestResult>, report: &mut TestReport) -> ExitCode {
    if tests.is_empty() {
        reporter.finish("Finished", "no tests selected");
        return ExitCode::Success;
    }
    reporter.status("Selected", format!("{} test(s)", tests.len()));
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
    let db = session.db.clone();
    let package = session.package;
    let root = session.root().clone();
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
    let before = crate::since::files_at(root, rev, files.iter().map(|file| file.path(db)))?;
    Ok(baml_ide::metrics::shadow::test_priorities(
        db,
        &files,
        &|file| before.get(&file.path(db)).cloned().flatten(),
    ))
}

fn run_filtered_report(
    ctx: &RunCtx,
    registry: &BexExternalValue,
    invocation: &TestInvocation,
) -> Result<BexExternalValue> {
    let (call_ctx, logs) = ctx.call_context(CallId::next());
    // Cap concurrently RUNNING test bodies, by default at twice the core
    // count. The runner admits a leaf only when a slot is free, so a
    // five-thousand-test corpus holds ~2N live VM threads instead of five
    // thousand, which keeps per-thread GC costs bounded and keeps wall-clock
    // timing assertions meaningful under full-corpus load.
    let max_concurrency = ctx.max_concurrency.map_or_else(
        || {
            i64::try_from(
                std::thread::available_parallelism().map_or(8, std::num::NonZero::get) * 2,
            )
            .unwrap_or(16)
        },
        i64::from,
    );
    // The stdlib treats a non-positive timeout as "no deadline".
    let test_timeout_ms = ctx.test_timeout.0.map_or(0, |limit| {
        i64::try_from(limit.as_millis()).unwrap_or(i64::MAX).max(1)
    });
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

/// Report `impact`'s selection and, when it narrows, keep only the selected
/// tests in the registry.
fn apply_impact(
    ctx: &RunCtx,
    reporter: &Reporter,
    registry: &BexExternalValue,
    impact: &crate::since::Impact,
) -> Result<bool> {
    let rev = &impact.rev;
    let selected = match &impact.selection {
        baml_test_impact::Selection::All { reasons } => {
            for reason in reasons {
                reporter.warning(format_args!(
                    "running every test, since changes since `{rev}` cannot be narrowed: {reason}"
                ));
            }
            return Ok(false);
        }
        baml_test_impact::Selection::Some(selected) => selected,
    };
    crate::reporter::print_note(format_args!(
        "Selected {} of {} test declarations affected by changes since `{rev}`{}{}; `baml test --all` runs every test",
        selected.sites.len(),
        selected.total,
        reason_breakdown(&selected.reasons),
        impact
            .assumptions
            .describe()
            .map_or_else(String::new, |note| format!(", {note}")),
    ));
    if let Some(warning) = avoidable_selection(selected, &impact.assumptions) {
        reporter.warning(warning);
    }
    let call_ctx = FunctionCallContextBuilder::new(CallId::next())
        .with_cancel_token(ctx.cancel.clone())
        .build();
    ctx.rt
        .block_on(ctx.engine.call_function(
            "testing.TestRegistry.retain_sites",
            vec![
                registry.clone(),
                string_array(&selected.sites),
                selected
                    .known
                    .as_deref()
                    .map_or(BexExternalValue::Null, string_array),
            ],
            call_ctx,
            true,
        ))
        .map_err(|e| anyhow!("retain_sites failed: {e}"))?;
    Ok(true)
}

/// How many selected tests each kind of reason accounts for, as
/// ` (1 new, 2 reach changed code, 3 share mutable state)`, or nothing when
/// no test was selected.
fn reason_breakdown(
    reasons: &std::collections::BTreeMap<String, baml_test_impact::Reason>,
) -> String {
    use baml_test_impact::Reason;
    let (mut added, mut changed, mut effects, mut shared) = (0, 0, 0, 0);
    for reason in reasons.values() {
        match reason {
            Reason::Added => added += 1,
            Reason::Changed => changed += 1,
            Reason::HasEffects { .. } => effects += 1,
            Reason::SharedState { .. } => shared += 1,
        }
    }
    let parts: Vec<String> = [
        (added, "new"),
        (changed, "reach changed code"),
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

/// The share of all tests, selected only for their effects or for sharing
/// state, past which [`avoidable_selection`] warns.
// ponytail: uncalibrated threshold; tune against real projects.
const AVOIDABLE_SHARE: f64 = 0.10;

/// A warning when many tests were selected only because of effects or shared
/// globals that `[test.incremental]` in baml.toml could rule out, naming the
/// settings that would; `None` below [`AVOIDABLE_SHARE`].
fn avoidable_selection(
    selected: &baml_test_impact::SelectedTests,
    assumptions: &baml_test_impact::Assumptions,
) -> Option<String> {
    use std::collections::BTreeMap;

    use baml_test_impact::Reason;
    let mut avoidable = 0usize;
    let mut globals = 0usize;
    let mut effects: BTreeMap<&str, usize> = BTreeMap::new();
    // Effects whose ignoring would deselect a test: not those of a test that
    // a shared global keeps selected anyway.
    let mut ignorable = std::collections::BTreeSet::new();
    for reason in selected.reasons.values() {
        let (named, through_global) = match reason {
            Reason::Added | Reason::Changed => continue,
            Reason::HasEffects { effects } => (effects, false),
            Reason::SharedState { state, effects, .. } => {
                let global = state != baml_test_impact::EXTERNAL_STATE;
                if global {
                    globals += 1;
                }
                (effects, global)
            }
        };
        avoidable += 1;
        for effect in named {
            *effects.entry(effect.as_str()).or_default() += 1;
            if !through_global && effect.as_str() != baml_test_impact::UNKNOWN_EFFECTS {
                ignorable.insert(effect.as_str());
            }
        }
    }
    #[allow(clippy::cast_precision_loss)]
    if selected.total == 0 || (avoidable as f64) < AVOIDABLE_SHARE * selected.total as f64 {
        return None;
    }
    let mut causes = Vec::new();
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
    let ignorable: Vec<&str> = ignorable.into_iter().collect();
    let mut advice = Vec::new();
    if globals > 0 && !assumptions.isolated_globals {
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
        selected.total,
        avoidable as f64 * 100.0 / selected.total as f64,
        causes.join(" or ")
    );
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

struct FlatReport {
    outcome: String,
    skipped_names: Vec<String>,
    skipped_unknown: bool,
    passed: usize,
    failed: usize,
    tolerated: usize,
    total: usize,
    passed_names: Vec<String>,
    failed_names: Vec<String>,
    tolerated_names: Vec<String>,
    /// Per-leaf durations parallel to the matching name arrays; may be
    /// shorter (or empty) when identities came from the registry's fallback
    /// correlation, and `-1` marks a leaf with no measured run — print the
    /// duration only when a non-negative entry exists at the name's index.
    passed_ms: Vec<i64>,
    failed_ms: Vec<i64>,
    tolerated_ms: Vec<i64>,
    messages: Vec<String>,
    priorities: std::collections::HashMap<String, f64>,
}

fn parse_flat_report(value: &BexExternalValue) -> Option<FlatReport> {
    let BexExternalValue::Instance { fields, .. } = unwrap_union(value) else {
        return None;
    };
    let outcome = fields
        .get("outcome")
        .and_then(|v| as_string(unwrap_union(v)))?
        .to_string();
    // Counts are always present in a well-formed FlatTestReport; treat a missing
    // one as an FFI contract break (parse fails -> reported, not silently zeroed).
    let passed = fields.get("passed").and_then(as_usize)?;
    let failed = fields.get("failed").and_then(as_usize)?;
    let tolerated = fields.get("tolerated").and_then(as_usize)?;
    let total = fields.get("total").and_then(as_usize)?;
    let passed_names = fields
        .get("passed_names")
        .map(string_array_values)
        .unwrap_or_default();
    let failed_names = fields
        .get("failed_names")
        .map(string_array_values)
        .unwrap_or_default();
    let tolerated_names = fields
        .get("tolerated_names")
        .map(string_array_values)
        .unwrap_or_default();
    let passed_ms = fields
        .get("passed_ms")
        .map(int_array_values)
        .unwrap_or_default();
    let failed_ms = fields
        .get("failed_ms")
        .map(int_array_values)
        .unwrap_or_default();
    let tolerated_ms = fields
        .get("tolerated_ms")
        .map(int_array_values)
        .unwrap_or_default();
    let messages = fields
        .get("messages")
        .map(string_array_values)
        .unwrap_or_default();
    let skipped_names = fields
        .get("skipped_names")
        .map(string_array_values)
        .unwrap_or_default();
    Some(FlatReport {
        skipped_names,
        skipped_unknown: matches!(
            fields.get("skipped_names_known").map(unwrap_union),
            Some(BexExternalValue::Bool(false))
        ),
        outcome,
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

        let error = TestArgs::parse_profile_args(
            "bad_skill_check",
            &["--agent-skill-check=off".to_string()],
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("cannot contain") && error.contains("--agent-skill-check"),
            "{error}"
        );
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
            native: true,
            allow_todo: false,
            list: false,
            since: Some("HEAD".to_string()),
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

        let src = render_native_test_driver(
            &framing,
            &invocation,
            Some((sites.as_slice(), Some(known.as_slice()))),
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

        // Missing framing reports a crash/failure (never an empty green report).
        assert!(framing.extract_payload("panicked before report").is_none());
        let mut crashed = TestReport::default();
        record_runner_crash(&mut crashed, "runner crashed".to_string());
        let summary = crashed.summary.expect("crash summary");
        assert_eq!(summary.outcome, "fail");
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.total, 1);
    }
}

#![allow(clippy::print_stderr)]

use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context, Result, anyhow};
use bex_engine::{
    BexEngine, BexExternalValue, CancellationToken, FunctionCallContext,
    FunctionCallContextBuilder, WireTy, logger::TraceLogger,
};
use clap::{Args, FromArgMatches};
use serde::Serialize;
use sys_native::CallId;

use crate::{
    ExitCode,
    bytecode_cache::CacheContext,
    log_output::{LogLevel as TestLogLevel, LogOutput},
    output::{Command, CommandContext, Outcome, Report, Style},
    reporter::Reporter,
    test_filter::TestFilter,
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
    /// Include tests matching a canonical-ID selector. Repeatable.
    pub include: Vec<String>,

    #[arg(long, short = 'x', help_heading = "Selection options")]
    /// Exclude tests matching a selector. Exclusions take precedence.
    pub exclude: Vec<String>,

    /// Run only the tests that changes since a git revision can affect.
    ///
    /// Compares the commit REV names with the working tree, including staged,
    /// unstaged and untracked files, and runs every test whose code, or code
    /// it reaches, changed. A test that shares mutable global state, files or
    /// other outside state with a changed test also runs. A test that reads
    /// input from outside the source (environment variables, the clock,
    /// randomness, processes, the network) always runs. Runs every test when
    /// a non-`.baml` file under the project root changed. Composes with
    /// `--include` and `--exclude`.
    #[arg(long, value_name = "REV", help_heading = "Selection options")]
    changed_since: Option<String>,

    /// Explicit global output options, injected by the top-level parser so
    /// direct scalar values can override the selected profile's values.
    #[arg(skip)]
    pub(crate) cli_output: TestOutputOverrides,

    #[arg(
        long = "log",
        env = "BAML_LOG",
        value_enum,
        default_value_t = TestLogLevel::Info,
        ignore_case = true,
        value_name = "LEVEL",
        help = "Set the BAML log level; overrides BAML_LOG [default: info] [possible values: off, error, warn, info, debug, trace]",
        hide_default_value = true,
        hide_env = true,
        hide_possible_values = true,
        help_heading = "Test output options"
    )]
    pub log: TestLogLevel,

    /// Explicit command-line log level, injected by the top-level parser so a
    /// direct scalar value can override the selected profile's value.
    #[arg(skip)]
    pub(crate) cli_log: Option<TestLogLevel>,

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

    #[command(flatten)]
    shutdown: crate::shutdown::ShutdownArgs,
}

#[derive(Debug, Default)]
struct TestInvocation {
    list: bool,
    changed_since: Option<String>,
    profile_include: Vec<String>,
    profile_exclude: Vec<String>,
    cli_include: Vec<String>,
    cli_exclude: Vec<String>,
    output: crate::output::OutputArgs,
    logs: TestLogLevel,
}

#[derive(Debug)]
struct ParsedProfileArgs {
    test: TestArgs,
    output: TestOutputOverrides,
    logs: Option<TestLogLevel>,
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

impl TestInvocation {
    fn includes_id(&self, id: &str) -> bool {
        TestFilter::includes_patterns(id, &self.profile_include, &self.profile_exclude)
            && TestFilter::includes_patterns(id, &self.cli_include, &self.cli_exclude)
    }

    fn has_filters(&self) -> bool {
        !self.profile_include.is_empty()
            || !self.profile_exclude.is_empty()
            || !self.cli_include.is_empty()
            || !self.cli_exclude.is_empty()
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
    logs: TestLogLevel,
    shutdown_timeout: crate::optional_duration::OptionalDuration,
    test_timeout: crate::optional_duration::OptionalDuration,
    max_concurrency: Option<u32>,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TestStatus {
    Pass,
    /// Failed, but its testset runner still passed the suite.
    Tolerated,
    Fail,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct TestSummary {
    /// The aggregate verdict of the testset runners.
    pub outcome: String,
    pub passed: usize,
    pub failed: usize,
    pub tolerated: usize,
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
        let mut session = crate::project_session::ProjectSession::open(
            cx.project_dir.as_deref(),
            crate::project_session::CacheUse::ReadWrite,
        )?;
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

        // Warm `--list` fast path. The fully-expanded test leaf names are a pure
        // function of the compiled
        // Program, cached under its key. On a hit we render + select directly
        // and skip engine boot, `$init`/`$init_test`, and in-VM testset
        // expansion entirely — the whole `--list` discovery floor. Gated off
        // under DEV_BAML_BUILD_CACHE_VERIFY=always (the oracle must run honest
        // discovery); any miss/corruption falls through to the
        // honest path below.
        // `--changed-since` analyzes the change on its own thread while the
        // engine compiles and starts.
        let impact = invocation
            .changed_since
            .as_deref()
            .map(|rev| crate::changed_since::spawn(&session.resolved, rev));

        if invocation.list && impact.is_none() {
            if let Some(names) = self.try_cached_list(session.cache.as_ref(), &invocation) {
                return Ok(list_tests(&reporter, names, report));
            }
        }

        let cached_program = session.try_cached_program();

        let cached_engine = cached_program.and_then(|program| {
            // Bytecode-cache hit: the Program carries the in-VM test registry,
            // so the database (typecheck, HIR discovery, emit) is skipped.
            let build = crate::build_record::provider(
                &session.db,
                session.package,
                &program,
                btel_types::BuildOrigin::Test,
            );
            match crate::runtime_telemetry::create_engine(
                program,
                Vec::new(),
                session.root(),
                crate::runtime_telemetry::session_sources(&session),
                build,
            ) {
                Ok(engine) => Some(Arc::new(engine)),
                Err(_) => None,
            }
        });

        let engine = if let Some(hit) = cached_engine {
            hit
        } else {
            let warmth = session.warm_prep();
            let (served, stdlib_interface_hit) = (warmth.served, warmth.stdlib_interface_hit);
            let db = &session.db;
            let package = session.package;
            let cache = &session.cache;
            // ── 2. Diagnostics ─────────────────────────────────────────────
            // Keep `baml test` quiet during the compile phase. `baml check`
            // and `baml generate` own the compile/count progress lines. With a
            // cache, gate through the incremental collector (serve the check
            // rows of an unchanged project, check every file otherwise, and
            // carry the fresh per-file blobs into the manifest); without one,
            // run the honest full check. The merged set is byte-identical.
            let (diagnostics, fresh_diagnostics) = if let Some(ctx) = cache {
                let incremental = ctx.collect_diagnostics_incremental(db, package, served.as_ref());
                (incremental.merged, Some(incremental.fresh_by_file))
            } else {
                (baml_db::ProjectDiagnostics::collect(db), None)
            };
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

            // 3. Compile + engine + runtime
            let program = crate::bytecode_cache::compile_program(&world, cache.as_ref())
                .map_err(|e| anyhow!("compilation failed: {e}"))?;
            if let Some(ctx) = cache {
                let fresh = fresh_diagnostics
                    .as_ref()
                    .expect("a cache is present, so fresh diagnostics were computed");
                ctx.verify_and_store(
                    &session,
                    &program,
                    fresh,
                    served.as_ref(),
                    stdlib_interface_hit,
                )?;
            }

            let build = crate::build_record::provider(
                &session.db,
                session.package,
                &program,
                btel_types::BuildOrigin::Test,
            );
            Arc::new(
                crate::runtime_telemetry::create_engine(
                    program,
                    Vec::new(),
                    session.root(),
                    crate::runtime_telemetry::session_sources(&session),
                    build,
                )
                .context("failed to create engine")?,
            )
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
        let run_ctx = RunCtx {
            engine: &engine,
            rt: &rt,
            cancel: &cancel,
            unhandled_spawn_failures: &unhandled_spawn_failures,
            logs: invocation.logs,
            shutdown_timeout: self.shutdown.shutdown_timeout,
            test_timeout: self.test_timeout,
            max_concurrency: self.max_concurrency,
        };

        // ── 5. Resolve the testset registry handle ─────────────────────────
        // `collect_tests` runs `$init_test`, returning a live `testing.TestRegistry`
        // handle (or `Null` when the project declares no tests). All testset
        // discovery/filtering/execution then happens inside that package via
        // `run_filtered` / `list_filtered`.
        reporter.spin("Discovering", "tests");
        let registry = match rt.block_on(engine.collect_tests(CallId::next(), cancel.clone())) {
            Ok(BexExternalValue::Null) => None,
            Ok(handle @ BexExternalValue::Handle(_)) => Some(handle),
            Ok(other) => {
                reporter.warning(format_args!(
                    "unexpected collect_tests result: {}",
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
        if let Some(impact) = impact {
            let impact = impact
                .join()
                .map_err(|_| anyhow!("the test impact analysis panicked"))
                .and_then(|result| result);
            match impact {
                Ok(impact) => {
                    if let Some(reg) = &registry
                        && let Err(e) = apply_impact(&run_ctx, &reporter, reg, &impact)
                    {
                        crate::reporter::print_error(format_args!("{e}"));
                        finish_engine(&run_ctx, &reporter, bex_engine::ProcessStatus::Error);
                        return Ok(crate::ExitCode::Failure);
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

            // Write-through the discovery cache (+ DEV_BAML_BUILD_CACHE_VERIFY=always oracle) so a
            // later `--list` skips engine boot entirely. The cached datum is the
            // UNFILTERED flattened list, so any -i/-x is served from one entry;
            // with no filters the display list above already IS the unfiltered
            // list, so no extra VM call. Written only from an error-free
            // discovery (never-save-on-error).
            // A filtered/profiled discovery may have deliberately pruned lazy,
            // expensive testsets. Do not defeat that guarantee by expanding the
            // excluded tree merely to populate an unfiltered cache entry. A
            // cache produced by an earlier unfiltered run can still serve this
            // invocation through the fast path above.
            if let Some(ctx) = &session.cache
                && !invocation.has_filters()
                && invocation.changed_since.is_none()
                && !testset_names
                    .iter()
                    .any(|name| name.ends_with("::(failed to expand)"))
            {
                let disco = crate::bytecode_cache::TestDiscovery {
                    testset_leaf_names: testset_names.clone(),
                };
                ctx.verify_test_discovery(&disco)?;
                ctx.store_test_discovery(&disco);
            }

            return Ok(list_tests(&reporter, testset_names, report));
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
            total,
            ..
        } = summary;
        report.summary = Some(summary);

        if total == 0 {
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

        let mut output = crate::output::OutputArgs::default();
        if let Some(profile) = &profile_args {
            profile.output.apply_to(&mut output);
        }
        self.cli_output.apply_to(&mut output);

        let invocation = TestInvocation {
            // Boolean flags compose naturally. Future value-taking scalar test
            // options should use clap value-source tracking so an explicit CLI
            // value overrides the profile value.
            list: self.list || profile_args.as_ref().is_some_and(|p| p.test.list),
            changed_since: self.changed_since.clone().or_else(|| {
                profile_args
                    .as_ref()
                    .and_then(|p| p.test.changed_since.clone())
            }),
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

    /// Warm `--list` fast path: render the flattened test list straight from the
    /// discovery cache and skip engine boot entirely. The include/exclude filter
    /// is re-applied live in Rust via [`TestFilter`] — which mirrors the BAML
    /// `testing.leaf_selected` used on the honest path, so the selection (and
    /// hence stdout) is byte-identical to a cold run. Returns `None` when the
    /// cache is absent/disabled, under `DEV_BAML_BUILD_CACHE_VERIFY=always`, or on a discovery
    /// miss/corruption — every case falls through to honest discovery.
    fn try_cached_list(
        &self,
        cache: Option<&CacheContext>,
        invocation: &TestInvocation,
    ) -> Option<Vec<String>> {
        if CacheContext::verify_enabled() {
            return None;
        }
        let disco = cache?.load_test_discovery()?;
        Some(
            disco
                .testset_leaf_names
                .into_iter()
                .filter(|name| invocation.includes_id(name))
                .collect(),
        )
    }
}

/// Record the selected `--list` IDs. Shared by the honest path and the warm
/// discovery-cache path so both produce byte-identical stdout.
fn list_tests(reporter: &Reporter, names: Vec<String>, report: &mut TestReport) -> ExitCode {
    if names.is_empty() {
        reporter.finish("Finished", "no tests selected");
        return ExitCode::Success;
    }
    reporter.status("Selected", format!("{} test(s)", names.len()));
    report.tests = names
        .into_iter()
        .map(|id| TestResult {
            id,
            status: None,
            duration_ms: None,
        })
        .collect();
    ExitCode::Success
}

// ---------------------------------------------------------------------------
// Testset entry points: a single BAML call does discovery + filtering +
// concurrent execution + aggregation, returning a flat report.
//
// `testing.TestRegistry.run_filtered(registry, profile filters, CLI filters)` and
// `testing.TestRegistry.list_filtered(...)` are defined in
// baml_std/testing/registry.baml. `self` is passed as the first positional
// argument (the live registry handle).
// ---------------------------------------------------------------------------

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
    impact: &crate::changed_since::Impact,
) -> Result<()> {
    let rev = &impact.rev;
    let selected = match &impact.selection {
        baml_test_impact::Selection::All { reasons } => {
            for reason in reasons {
                reporter.warning(format_args!(
                    "running every test, since changes since `{rev}` cannot be narrowed: {reason}"
                ));
            }
            return Ok(());
        }
        baml_test_impact::Selection::Some(selected) => selected,
    };
    crate::reporter::print_note(format_args!(
        "{} of {} test declarations can be affected by changes since `{rev}`{}",
        selected.sites.len(),
        selected.total,
        reason_breakdown(&selected.reasons),
    ));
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
    Ok(())
}

/// How many selected tests each kind of reason accounts for, as
/// ` (1 new, 2 reach changed code, 3 share mutable state)`, or nothing when
/// no test was selected.
fn reason_breakdown(
    reasons: &std::collections::BTreeMap<String, baml_test_impact::Reason>,
) -> String {
    use baml_test_impact::Reason;
    let (mut added, mut changed, mut environment, mut sources, mut shared) = (0, 0, 0, 0, 0);
    for reason in reasons.values() {
        match reason {
            Reason::Added => added += 1,
            Reason::Changed => changed += 1,
            Reason::ReadsEnvironment => environment += 1,
            Reason::ReadsSources => sources += 1,
            Reason::SharedState { .. } => shared += 1,
        }
    }
    let parts: Vec<String> = [
        (added, "new"),
        (changed, "reach changed code"),
        (environment, "read outside input"),
        (sources, "read files"),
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

fn list_selected_testset_names(
    ctx: &RunCtx,
    registry: &BexExternalValue,
    invocation: &TestInvocation,
) -> Result<Vec<String>> {
    let call_ctx = FunctionCallContextBuilder::new(CallId::next())
        .with_cancel_token(ctx.cancel.clone())
        .build();
    let value = ctx
        .rt
        .block_on(ctx.engine.call_function(
            "testing.TestRegistry.list_filtered",
            vec![
                registry.clone(),
                string_array(&invocation.profile_include),
                string_array(&invocation.profile_exclude),
                string_array(&invocation.cli_include),
                string_array(&invocation.cli_exclude),
            ],
            call_ctx,
            true,
        ))
        .map_err(|e| anyhow!("list_filtered failed: {e}"))?;
    Ok(string_array_values(&value))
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
    summary.total += flat.total;
    summary.outcome = flat.outcome;

    // Durations come from the parallel `*_ms` arrays; a missing or negative
    // entry (fallback-correlated identities, expansion sentinels) has none.
    let mut record = |names: Vec<String>, ms: &[i64], status| {
        report
            .tests
            .extend(names.into_iter().enumerate().map(|(i, id)| TestResult {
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
    if aggregate_passed {
        return false;
    }
    // A testset runner can fail the aggregate without marking any child
    // failed. Count that verdict as one failure so the summary does not read
    // "0 failed" when the aggregate itself failed.
    if flat.failed == 0 {
        summary.failed += 1;
        summary.total += 1;
    }
    true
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
    Some(FlatReport {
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
                ("messages", array(Vec::new())),
            ],
        );

        let parsed = parse_flat_report(&value).expect("should parse");
        assert_eq!(parsed.outcome, "pass");
        assert_eq!(parsed.total, 1);
        assert_eq!(parsed.passed_names, ["root::passes"]);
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
        // The vacuous-pass skip must NOT swallow a zero-test report that
        // reports a failure. A `total == 0 && outcome == "fail"` report has to
        // fall through to the FAIL branch: it sets `command_failed` and
        // synthesizes one displayed failure (so the summary isn't "0 failed"
        // while the aggregate failed). Regression guard for the narrowed guard.
        let parsed =
            parse_flat_report(&flat_report("fail", 0, 0, 0, 0, Vec::new(), Vec::new())).unwrap();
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
    fn consume_fail_with_zero_hard_failed_synthesizes_one() {
        // Runner fails the aggregate without marking any child failed.
        let parsed =
            parse_flat_report(&flat_report("fail", 1, 0, 0, 1, Vec::new(), Vec::new())).unwrap();
        assert_eq!(consume(parsed), (1, 1, 0, 2, true));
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
        assert_eq!(parsed.logs, Some(TestLogLevel::Info));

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
        assert_eq!(invocation.logs, TestLogLevel::Debug);
    }
}

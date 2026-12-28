#![allow(clippy::print_stderr)]

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use clap::{Args, FromArgMatches};
use serde::{Deserialize, Serialize};

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style},
    project_load::{
        PackagesArgs, ResolvedProject, Scope, Selected, build_db_from_packages, resolve_package,
    },
    project_session::ProjectSession,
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
  --project-dir, --package, --workspace, --features, --output-format, or --help.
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

    #[arg(long, short = 'i', help_heading = "Selection options")]
    /// Include tests matching a canonical-ID selector. Repeatable.
    pub include: Vec<String>,

    #[arg(long, short = 'x', help_heading = "Selection options")]
    /// Exclude tests matching a selector. Exclusions take precedence.
    pub exclude: Vec<String>,

    /// Explicit global output options, injected by the top-level parser so
    /// direct scalar values can override the selected profile's values.
    #[arg(skip)]
    pub(crate) cli_output: TestOutputOverrides,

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

#[derive(Clone, Debug)]
struct TestInvocation {
    /// The package the tests are in, to name it in messages; `None` outside a
    /// workspace.
    package: Option<String>,
    recipe: Option<crate::recipe::Recipe>,
    native_flags: crate::pack_command::NativeBuildFlags,
    opt: Option<TestOptLevel>,
    list: bool,
    fail_fast: FailFast,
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

        // Fast path for multi-package native host test runs: share a single
        // Salsa database, serve pure cache hits up front, and compile all
        // remaining uncached packages into ONE unified native test binary.
        let unified_native = several
            && runs.iter().all(|(_, inv)| inv.recipe.is_none())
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

        // 1. Run each package's tests.
        let mut status = ExitCode::Success;
        let mut listed = false;
        let mut empty = Vec::new();
        let mut unfinished = Vec::new();
        // The packages loaded so far, and whether any has compile errors.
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
                let ran =
                    self.execute_package(session, invocation, &reporter, &mut part, &mut errors);
                match errors {
                    // Packages share dependencies, so the errors of all are
                    // printed at the end, each once.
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
        reporter: &Reporter,
        report: &mut TestReport,
        errors: &mut Option<String>,
    ) -> Result<ExitCode> {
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
                *errors = Some(crate::check_command::render_project_diagnostics(
                    db,
                    refused.errors(),
                ));
                return Ok(crate::ExitCode::Failure);
            }
        };

        drop(world);
        drop(diagnostics);
        self.execute_native(session, invocation, reporter, report)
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

        let fail_fast = self
            .fail_fast
            .or_else(|| profile_args.as_ref().and_then(|p| p.test.fail_fast))
            .unwrap_or(FailFast::Off);

        let recipe = self
            .recipe
            .or_else(|| profile_args.as_ref().and_then(|p| p.test.recipe));
        let native_flags = crate::pack_command::NativeBuildFlags {
            rust: profile_args
                .as_ref()
                .map_or(self.native_flags.rust, |profile| {
                    self.native_flags.rust.or(profile.test.native_flags.rust)
                }),
            runtime_lib: self.native_flags.runtime_lib.clone(),
            std_lib_dir: self.native_flags.std_lib_dir.clone(),
        };
        native_flags.validate(true)?;

        let invocation = TestInvocation {
            package: None,
            recipe,
            native_flags,
            opt: self
                .opt
                .or_else(|| profile_args.as_ref().and_then(|p| p.test.opt)),
            // Boolean flags compose naturally. Future value-taking scalar test
            // options should use clap value-source tracking so an explicit CLI
            // value overrides the profile value.
            list: self.list || profile_args.as_ref().is_some_and(|p| p.test.list),
            fail_fast,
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
        reporter: &Reporter,
        report: &mut TestReport,
    ) -> Result<ExitCode> {
        let fail_fast = invocation.fail_fast;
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

        // 2. Synthesize pure-delimiter-framed native test driver (never uses
        //    `baml.string.replace`, so pure-BAML tests never pull in `std_regex`).
        let framing = NativeTestFraming::fresh();
        let driver_fn_name = synthetic_test_driver_fn_name(&session.resolved.package.files);
        let driver_source = render_native_test_driver(
            &driver_fn_name,
            &framing,
            &invocation,
            max_concurrency,
            test_timeout_ms,
            fail_fast,
        );
        let occupied: Vec<PathBuf> = session
            .resolved
            .package
            .files
            .iter()
            .map(|(p, _)| p.clone())
            .collect();
        let driver_path = synthetic_test_driver_path(session.root(), &occupied);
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
        let driver_target = crate::pack_command::find_native_callable(&callables, &driver_fn_name)?
            .ok_or_else(|| anyhow!("synthetic native test driver `{driver_fn_name}` not found"))?;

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
        let (mut child, _temp_guard, exe_display) = match invocation.recipe {
            Some(crate::recipe::Recipe::NodeWasm) => {
                let runner = crate::wasm_build::compile_temp_wasm_runner(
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
                )?;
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
            Some(crate::recipe::Recipe::CloudflareWorkers) => {
                let runner = crate::recipe::compile_temp_cloudflare_workers_runner(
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
                )?;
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
            None => {
                let exe = crate::pack_command::compile_temp_native_exe(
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
                )?;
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
                    .env(crate::run_command::LOG_ENV, invocation.logs.as_env_str())
                    .env("BAML_LOG_STREAM", "stderr")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::inherit())
                    .spawn()
                    .with_context(|| format!("failed to execute native test binary {display}"))?;
                (child, Box::new(exe) as Box<dyn std::any::Any>, display)
            }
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
            return Ok(list_tests(tests, report));
        }

        let flat = parse_native_flat_report_payload(&payload, &framing)?;
        let mut summary = TestSummary::default();
        let command_failed = consume_flat_report(flat, report, &mut summary);
        Ok(finalize_test_report(summary, command_failed, report))
    }

    /// Unified single-binary host-native test execution for multi-package
    /// workspace runs (`baml test --native --workspace` / `-p a -p b`).
    ///
    /// Opens all selected packages in ONE [`baml_db::ProjectDatabase`] and
    /// compiles all eligible packages into ONE native test binary (falling back
    /// to isolated per-package drivers only for packages that directly inspect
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
                name: String,
                immediate: bool,
                list: bool,
            },
            Empty(String),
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
            },
            SkippedByImmediate,
        }

        struct BatchedPkg {
            selected: Selected,
            root: baml_db::SourceRoot,
            resolved_idx: usize,
            invocation: TestInvocation,
            fail_fast: FailFast,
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

        // 1. Resolve every selected package once.
        let mut slots = Vec::with_capacity(runs.len());
        let mut resolved_projects: Vec<ResolvedProject> = Vec::new();
        for (selected, invocation) in runs {
            let name = selected.name.clone();
            let immediate = invocation.fail_fast == FailFast::Immediate;
            let list = invocation.list;
            match resolve_package(&selected) {
                Ok(resolved) => {
                    let is_empty = resolved.package.files.is_empty()
                        && resolved.dependencies.iter().all(|dep| dep.files.is_empty());
                    if is_empty {
                        slots.push(Slot::Empty(resolved.package.root.display().to_string()));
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
                    crate::reporter::print_anyhow_error(&error);
                    slots.push(Slot::LoadError {
                        name,
                        immediate,
                        list,
                    });
                }
            }
        }

        // 2. Build ONE shared Salsa database and collect diagnostics ONCE.
        let mut shared_db = if resolved_projects.is_empty() {
            None
        } else {
            Some(build_db_from_packages(&resolved_projects)?)
        };

        let mut refused_rendered: Option<String> = None;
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

        // 3. Classify each selected package as batched vs isolated.
        let mut pkg_results: Vec<PkgResult> = Vec::with_capacity(slots.len());
        let mut batched: Vec<BatchedPkg> = Vec::new();
        let mut stopped_early = false;

        for slot in slots {
            if stopped_early {
                pkg_results.push(PkgResult::SkippedByImmediate);
                continue;
            }
            match slot {
                Slot::Empty(path) => pkg_results.push(PkgResult::Empty(path)),
                Slot::LoadError {
                    name,
                    immediate,
                    list,
                } => {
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

                    let (_db, roots) = shared_db
                        .as_ref()
                        .expect("shared_db exists when resolved_projects is non-empty");
                    let root = roots[resolved_idx];
                    let resolved = &resolved_projects[resolved_idx];
                    let fail_fast = invocation.fail_fast;

                    let needs_isolated = has_throwing_init[resolved_idx]
                        || package_needs_isolated_native_runner(resolved);
                    if needs_isolated {
                        pkg_results.push(PkgResult::Isolated {
                            selected,
                            invocation,
                        });
                    } else {
                        let batch_idx = batched.len();
                        let driver_fn_name = synthetic_test_driver_fn_name(&resolved.package.files);
                        batched.push(BatchedPkg {
                            selected,
                            root,
                            resolved_idx,
                            invocation: *invocation,
                            fail_fast,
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

        // 4. Execute and merge packages in exact selection order. Contiguous
        //    runs of >= 2 eligible packages are compiled and run in ONE unified
        //    native binary at their exact position in selection order (never
        //    crossing an isolated package). Pre-launch build/link errors fall
        //    back to clean per-package sessions. Post-launch abnormal exits or
        //    unexpected missing frames record the runner crash without
        //    repeating started side effects.
        let mut status = ExitCode::Success;
        let mut listed = false;
        let mut empty = Vec::new();
        let mut unfinished = Vec::new();
        let mut reached_refused_errors: Vec<baml_db::baml_compiler_diagnostics::Diagnostic> =
            Vec::new();
        let mut shared_db_poisoned = false;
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
                PkgResult::SkippedByImmediate => break,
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
                            && iter.peek().is_some()
                        {
                            summary.skipped_unknown = true;
                        }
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
                            && iter.peek().is_some()
                        {
                            summary.skipped_unknown = true;
                        }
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

                    // Try ONE unified binary for this contiguous batch of >= 2 packages.
                    type BatchedOutcome = Option<(ExitCode, TestReport)>;
                    let mut unified_outputs: Option<Vec<BatchedOutcome>> = None;
                    if run.len() >= 2
                        && !shared_db_poisoned
                        && let Some((db, _)) = shared_db.as_mut()
                    {
                        let unified_attempt: Result<Option<Vec<BatchedOutcome>>> = (|| {
                            let mut harness_entries = Vec::with_capacity(run.len());
                            for (_, _, _, bi) in &run {
                                let item = &batched[*bi];
                                let resolved = &resolved_projects[item.resolved_idx];
                                let driver_source = render_native_test_driver_with_mode(
                                    &item.driver_fn_name,
                                    &item.framing,
                                    &item.invocation,
                                    max_concurrency,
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
                                let driver_path =
                                    synthetic_test_driver_path(&resolved.package.root, &occupied);
                                db.add_or_update_file_in(item.root, &driver_path, &driver_source)?;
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
                                    anyhow!("failed to wire unified test harness dependency: {e}")
                                })?;
                            }
                            let harness_source = render_workspace_native_harness(&harness_entries);
                            let harness_file =
                                harness_dir.join("__baml_workspace_test_driver__.baml");
                            db.add_test_driver(harness_root, &harness_file, &harness_source)?;

                            reporter.spin("Checking", format!("{} workspace packages", run.len()));
                            let mut linked =
                                {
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

                            let callables = crate::pack_command::collect_native_callables(&linked);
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
                            crate::native_build::optimize_for_roots(&mut linked, &roots, opt_level);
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
                            let any_list =
                                run.iter().all(|(_, _, _, bi)| batched[*bi].invocation.list);
                            reporter.spin(
                                if any_list { "Discovering" } else { "Running" },
                                format!("tests ({} packages)", run.len()),
                            );
                            let exe_display = exe.path.display().to_string();
                            let batch_log = run
                                .first()
                                .map_or(self.log, |(_, _, _, bi)| batched[*bi].invocation.logs);
                            let mut child = std::process::Command::new(&exe.path)
                                .env(crate::run_command::LOG_ENV, batch_log.as_env_str())
                                .env("BAML_LOG_STREAM", "stderr")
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
                            let read_res =
                                NativeTestFraming::read_multi_payloads_from(&framings, &mut reader);
                            drop(reader);
                            let child_status = child.wait().with_context(|| {
                                format!("failed waiting for unified test runner {exe_display}")
                            })?;
                            drop(exe);
                            if !child_status.success() {
                                // Do not re-run started side-effecting tests;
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
                            let payloads = read_res.with_context(|| {
                                format!(
                                    "failed to read output from unified native test binary {exe_display}"
                                )
                            })?;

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
                                    let tests = parse_native_list_payload(&payload, &item.framing)?;
                                    list_tests(tests, &mut part)
                                } else {
                                    let flat =
                                        parse_native_flat_report_payload(&payload, &item.framing)?;
                                    let mut summary = TestSummary::default();
                                    let command_failed =
                                        consume_flat_report(flat, &mut part, &mut summary);
                                    finalize_test_report(summary, command_failed, &mut part)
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
                    for (pos, (name, label, immediate, batch_idx)) in run.into_iter().enumerate() {
                        listed |= batched[batch_idx].invocation.list;
                        let (exit, mut part) = if let Some(outputs) = unified_outputs.as_mut() {
                            let Some(res) = outputs[pos].take() else {
                                break 'merge;
                            };
                            res
                        } else if !shared_db_poisoned && let Some((db, _)) = shared_db.as_mut() {
                            let item = &batched[batch_idx];
                            let resolved = &resolved_projects[item.resolved_idx];
                            let run_single = (|| -> Result<(ExitCode, TestReport)> {
                                let driver_source = render_native_test_driver(
                                    &item.driver_fn_name,
                                    &item.framing,
                                    &item.invocation,
                                    max_concurrency,
                                    test_timeout_ms,
                                    item.fail_fast,
                                );
                                let occupied: Vec<PathBuf> = resolved
                                    .package
                                    .files
                                    .iter()
                                    .map(|(p, _)| p.clone())
                                    .collect();
                                let driver_path =
                                    synthetic_test_driver_path(&resolved.package.root, &occupied);
                                db.add_test_driver(item.root, &driver_path, &driver_source)?;

                                reporter.spin("Checking", "BAML sources");
                                let mut linked = {
                                    let diagnostics = baml_db::ProjectDiagnostics::collect(db);
                                    let world =
                                        match baml_db::CheckedWorld::check(&diagnostics, item.root)
                                        {
                                            Ok(world) => world,
                                            Err(refused) => {
                                                for diag in refused.errors() {
                                                    if !reached_refused_errors.contains(diag) {
                                                        reached_refused_errors.push(diag.clone());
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
                                let driver_target = crate::pack_command::find_native_callable(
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
                                    .env(
                                        crate::run_command::LOG_ENV,
                                        item.invocation.logs.as_env_str(),
                                    )
                                    .env("BAML_LOG_STREAM", "stderr")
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
                                        list_tests(tests, &mut part)
                                    }
                                    Some(payload) => {
                                        let flat = parse_native_flat_report_payload(
                                            &payload,
                                            &item.framing,
                                        )?;
                                        let mut summary = TestSummary::default();
                                        let command_failed =
                                            consume_flat_report(flat, &mut part, &mut summary);
                                        finalize_test_report(summary, command_failed, &mut part)
                                    }
                                };
                                Ok((exit, part))
                            })();
                            match run_single {
                                Ok(res) => res,
                                Err(error) => {
                                    crate::reporter::print_anyhow_error(&error);
                                    (ExitCode::Failure, TestReport::default())
                                }
                            }
                        } else {
                            // Unified build/run failed (mutating `shared_db`), so
                            // open a clean per-package session to isolate errors.
                            let item = &batched[batch_idx];
                            let mut part = TestReport::default();
                            let ran =
                                ProjectSession::open_package(&item.selected).and_then(|session| {
                                    let mut errors = None;
                                    let ran = self.execute_package(
                                        session,
                                        item.invocation.clone(),
                                        reporter,
                                        &mut part,
                                        &mut errors,
                                    );
                                    if let Some(errs) = errors
                                        && refused_rendered.is_none()
                                    {
                                        refused_rendered = Some(errs);
                                    }
                                    ran
                                });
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
                                && (pos + 1 < run_len || iter.peek().is_some())
                            {
                                summary.skipped_unknown = true;
                            }
                            break 'merge;
                        }
                    }
                }
                PkgResult::Isolated {
                    selected,
                    invocation,
                } => {
                    let immediate = invocation.fail_fast == FailFast::Immediate;
                    listed |= invocation.list;
                    let (name, label) = (selected.name.clone(), invocation.package.clone());
                    let mut part = TestReport::default();
                    let ran = ProjectSession::open_package(&selected).and_then(|session| {
                        let mut errors = None;
                        let ran = self.execute_package(
                            session,
                            *invocation,
                            reporter,
                            &mut part,
                            &mut errors,
                        );
                        if let Some(errs) = errors
                            && refused_rendered.is_none()
                        {
                            refused_rendered = Some(errs);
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
                            && iter.peek().is_some()
                        {
                            summary.skipped_unknown = true;
                        }
                        break;
                    }
                }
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

        if !reached_refused_errors.is_empty()
            && let Some((db, _)) = &shared_db
        {
            refused_rendered = Some(crate::check_command::render_project_diagnostics(
                db,
                &reached_refused_errors,
            ));
        }

        if let Some(rendered) = refused_rendered {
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

fn render_workspace_native_harness(entries: &[(&str, &str, bool)]) -> String {
    use std::fmt::Write as _;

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

#[allow(clippy::too_many_arguments)]
fn render_native_test_driver(
    driver_fn_name: &str,
    framing: &NativeTestFraming,
    invocation: &TestInvocation,
    max_concurrency: i64,
    test_timeout_ms: i64,
    fail_fast: FailFast,
) -> String {
    render_native_test_driver_with_mode(
        driver_fn_name,
        framing,
        invocation,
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

    let body = if invocation.list {
        "\
    let __names = reg.list_filtered(__p_inc, __p_exc, __c_inc, __c_exc);
    for (let __name in __names) {
        __out.push(`L${__fsep}${__name}`);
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
    let __flat = reg.run_filtered(__p_inc, __p_exc, __c_inc, __c_exc, {max_concurrency}, {test_timeout_ms}, [], [], {}, 0.0);
    __out.push(`S${{__fsep}}${{__flat.outcome}}${{__fsep}}${{__flat.passed}}${{__fsep}}${{__flat.failed}}${{__fsep}}${{__flat.tolerated}}${{__fsep}}${{__flat.total}}${{__fsep}}${{__flat.skipped_names_known}}`);
{loops}    for (let __sk in __flat.skipped_names) {{
        __out.push(`K${{__fsep}}${{__sk}}`);
    }}
    for (let __msg in __flat.messages) {{
        __out.push(`M${{__fsep}}${{__msg}}`);
    }}\n",
            json_str(fail_fast.as_str()),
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
    let __p_inc: string[] = {};
    let __p_exc: string[] = {};
    let __c_inc: string[] = {};
    let __c_exc: string[] = {};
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
        if fields.first().copied() != Some("L") || fields.len() < 2 {
            anyhow::bail!("malformed native test list record");
        }
        results.push(TestResult {
            package: None,
            id: fields[1].to_string(),
            status: None,
            duration_ms: None,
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
    })
}

/// Record the selected `--list` IDs.
fn list_tests(tests: Vec<TestResult>, report: &mut TestReport) -> ExitCode {
    report.tests = tests;
    ExitCode::Success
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
            skipped_unknown: false,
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
    fn native_test_driver_wires_filters_without_replace() {
        let framing = NativeTestFraming::fresh();
        let invocation = TestInvocation {
            package: None,
            recipe: None,
            native_flags: crate::pack_command::NativeBuildFlags::default(),
            opt: None,
            list: false,
            fail_fast: FailFast::Immediate,
            profile_include: vec!["root::suite::*".to_string()],
            profile_exclude: vec!["slow".to_string()],
            cli_include: vec!["fast".to_string()],
            cli_exclude: vec![],
            output: crate::output::OutputArgs::default(),
            logs: LogFilter::Info,
        };

        let src = render_native_test_driver(
            NATIVE_TEST_DRIVER_FN,
            &framing,
            &invocation,
            4,
            30_000,
            FailFast::Immediate,
        );
        assert!(src.contains("\"root::suite::*\""), "{src}");
        assert!(src.contains("\"immediate\""), "{src}");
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
             {}{r}S{f}fail{f}1{f}1{f}0{f}2{f}true{r}P{f}root::a{f}5{r}F{f}root::b{f}12{r}M{f}line1\n\"quoted\"\tline2{r}{}",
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
        let src = render_workspace_native_harness(&[
            ("__baml_ws_pkg_0", "__baml_native_test_driver__", true),
            ("__baml_ws_pkg_1", "__baml_native_test_driver__", false),
        ]);
        assert!(src.contains("function __baml_workspace_test_driver__() -> string"));
        assert!(src.contains("__baml_ws_pkg_0.__baml_native_test_driver__()"));
        assert!(src.contains("if (__r_0.1) { return __parts.join(\"\\n\"); }"));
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
    }
}

//! `baml codequality`: code complexity metrics, broad to narrow. The default
//! view summarizes the project; `--files` gives one row per file and
//! `--functions` one row per function, worst first.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use baml_db::{ProjectDatabase, SourceFile, line_index::LineIndex};
use baml_ide::{
    DefinitionKind,
    metrics::{FileMetrics, FunctionMetrics, ProjectMetrics, project_metrics},
};
use clap::{Args, ValueEnum};
use num_bigint::BigUint;
use serde::{Serialize, Serializer};

use crate::{
    output::{
        Command, CommandContext, Outcome, Report,
        layout::{self, Align, Column, Table},
    },
    paint::Painter,
    project_load::PackageArg,
    project_session::ProjectSession,
    reporter::Reporter,
};

/// Rows a list view shows without `--all`.
const TOP: usize = 10;

/// Print code quality metrics.
#[derive(Args, Debug)]
#[command(after_long_help = "\
Examples:
  Summarize the project:
    baml codequality

  The files with the most complex functions:
    baml codequality --files

  Every function under one directory, by nesting depth:
    baml codequality --functions --all --metrics nesting,cognitive baml_src/agents

  One package of a workspace:
    baml codequality -p auth

  Every metric as JSON, for other tools:
    baml codequality --output-format json")]
pub(crate) struct CodeQualityArgs {
    /// Only report functions and files under these paths. Calls from the rest
    /// of the project still count toward fan-in.
    pub(crate) paths: Vec<PathBuf>,

    #[command(flatten)]
    pub(crate) package: PackageArg,

    /// One row per file.
    #[arg(long, conflicts_with = "functions", help_heading = "Output options")]
    pub(crate) files: bool,

    /// One row per function.
    #[arg(long, help_heading = "Output options")]
    pub(crate) functions: bool,

    /// Metrics to show, comma-separated. Rows sort worst first by the first
    /// one. Defaults to `cognitive,cyclomatic,nesting,npath,exits,lines`, plus
    /// `tests,test-lines` outside `--functions`.
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "LIST",
        help_heading = "Output options"
    )]
    pub(crate) metrics: Vec<Metric>,

    /// Show every row instead of the worst 10.
    #[arg(long, help_heading = "Output options")]
    pub(crate) all: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Metric {
    /// Lines holding code. For a file or the project, lines outside test
    /// blocks.
    Lines,
    /// `test` blocks. Files and the project only.
    Tests,
    /// Lines holding code inside `test` and `testset` blocks. Files and the
    /// project only.
    TestLines,
    /// Declared parameters.
    Params,
    /// Decisions plus one: each `if`, loop, extra `match` arm, `catch` arm,
    /// `&&`, `||`, `??` and `?.` (McCabe 1976).
    Cyclomatic,
    /// How hard the code is to follow: each branch or loop costs 1 plus its
    /// nesting depth (SonarSource 2017). Flatten nesting to lower it.
    Cognitive,
    /// The most branches and loops open at once.
    Nesting,
    /// Distinct paths through the function, which is how many cases a test
    /// suite needs to cover them all (Nejmeh 1988).
    Npath,
    /// Places the function can return: each `return` and `throw`, plus the
    /// end.
    Exits,
    /// Distinct functions in the project that call this one.
    FanIn,
    /// Distinct functions this one calls, stdlib included.
    FanOut,
}

impl Metric {
    fn name(self) -> String {
        self.to_possible_value()
            .map(|value| value.get_name().to_owned())
            .unwrap_or_default()
    }

    /// The name as a heading reads it: `test lines`, not `test-lines`.
    fn label(self) -> String {
        self.name().replace('-', " ")
    }

    /// Whether summing it over functions means anything. A sum of nesting
    /// depths or of path counts does not.
    fn additive(self) -> bool {
        !matches!(self, Self::Nesting | Self::Npath)
    }

    /// Whether this metric belongs to files rather than functions. `lines`
    /// is both; at file level it is the file's own count.
    fn file_only(self) -> bool {
        matches!(self, Self::Tests | Self::TestLines)
    }

    fn file_total(self) -> bool {
        matches!(self, Self::Lines | Self::Tests | Self::TestLines)
    }

    fn of_function(self, f: &FunctionMetrics) -> BigUint {
        match self {
            Self::Lines => f.lines.into(),
            Self::Tests | Self::TestLines => BigUint::ZERO,
            Self::Params => f.params.into(),
            Self::Cyclomatic => f.cyclomatic.into(),
            Self::Cognitive => f.cognitive.into(),
            Self::Nesting => f.nesting.into(),
            Self::Npath => f.npath.clone(),
            Self::Exits => f.exits.into(),
            Self::FanIn => f.fan_in.into(),
            Self::FanOut => f.fan_out.into(),
        }
    }

    fn of_file(self, f: &FileMetrics) -> BigUint {
        match self {
            Self::Tests => f.tests.into(),
            Self::TestLines => f.test_lines.into(),
            _ => f.lines.into(),
        }
    }
}

const FUNCTION_DEFAULT: [Metric; 6] = [
    Metric::Cognitive,
    Metric::Cyclomatic,
    Metric::Nesting,
    Metric::Npath,
    Metric::Exits,
    Metric::Lines,
];

const FILE_DEFAULT: [Metric; 8] = [
    Metric::Cognitive,
    Metric::Cyclomatic,
    Metric::Nesting,
    Metric::Npath,
    Metric::Exits,
    Metric::Lines,
    Metric::Tests,
    Metric::TestLines,
];

/// Which text view to render. JSON always holds everything.
#[derive(Debug, Clone, Copy)]
enum Show {
    Summary,
    Files,
    Functions,
}

/// The measured project plus the text view the caller asked for.
pub(crate) struct CodeQualityReport {
    view: View,
    show: Show,
    metrics: Vec<Metric>,
    all: bool,
}

impl Serialize for CodeQualityReport {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.view.dump().serialize(serializer)
    }
}

impl Report for CodeQualityReport {
    fn text(&self, out: &mut dyn Write, style: &Painter) -> std::io::Result<()> {
        match self.show {
            Show::Functions => self
                .view
                .write_functions(out, style, &self.metrics, self.all),
            Show::Files => self.view.write_files(out, style, &self.metrics, self.all),
            Show::Summary => self.view.write_summary(out, style, &self.metrics),
        }
    }
}

impl Command for CodeQualityArgs {
    type Output = CodeQualityReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<CodeQualityReport>> {
        let metrics = self.selected()?;
        let reporter = Reporter::new();
        let session = ProjectSession::open(
            cx.project_dir.as_deref(),
            self.package.package.as_deref(),
            "baml codequality",
        )?;
        if session.is_empty() {
            bail!("no .baml files found in {}", session.root().display());
        }
        let only = requested(&session.db, &self.paths)?;
        reporter.spin("Measuring", format!("{} file(s)", session.file_count()));
        let view = View::new(session, &only);
        reporter.finish(
            "Finished",
            format!(
                "measured {} function(s) in {} file(s)",
                view.metrics.functions.len(),
                view.metrics.files.len()
            ),
        );
        let show = if self.functions {
            Show::Functions
        } else if self.files {
            Show::Files
        } else {
            Show::Summary
        };
        Ok(Outcome::ok(CodeQualityReport {
            view,
            show,
            metrics,
            all: self.all,
        }))
    }
}

impl CodeQualityArgs {
    fn selected(&self) -> Result<Vec<Metric>> {
        if self.metrics.is_empty() {
            return Ok(if self.functions {
                FUNCTION_DEFAULT.to_vec()
            } else {
                FILE_DEFAULT.to_vec()
            });
        }
        if self.functions
            && let Some(metric) = self.metrics.iter().find(|m| m.file_only())
        {
            bail!(
                "`{}` is measured per file; use it without --functions",
                metric.name()
            );
        }
        Ok(self.metrics.clone())
    }
}

/// The requested paths, spelled as the project keeps its files, so a symlink or
/// `..` in one still matches.
fn requested(db: &ProjectDatabase, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    paths
        .iter()
        .map(|path| {
            std::fs::metadata(path)
                .and_then(|_| without_parents(&std::path::absolute(path)?))
                .map(|path| db.location(&path))
                .with_context(|| format!("path not found: {}", path.display()))
        })
        .collect()
}

/// `path` up to its last `..` as the file system resolves it, and as it is
/// written after that. The parent of a link is that of its target, which
/// dropping `link/..` from the path would miss.
fn without_parents(path: &Path) -> std::io::Result<PathBuf> {
    let parts: Vec<std::path::Component> = path.components().collect();
    let is_parent = |part: &std::path::Component| *part == std::path::Component::ParentDir;
    let Some(last) = parts.iter().rposition(is_parent) else {
        return Ok(path.to_path_buf());
    };
    let resolved = std::fs::canonicalize(parts[..=last].iter().collect::<PathBuf>())?;
    Ok(resolved.join(parts[last + 1..].iter().collect::<PathBuf>()))
}

/// The measured project, narrowed to the requested paths.
pub(crate) struct View {
    session: ProjectSession,
    metrics: ProjectMetrics,
}

impl View {
    pub(crate) fn new(session: ProjectSession, only: &[PathBuf]) -> Self {
        let db = &session.db;
        let files = session.package.files(db).clone();
        let mut metrics = project_metrics(db, &files);
        let keep = |file: SourceFile| {
            only.is_empty() || only.iter().any(|p| db.file_location(file).starts_with(p))
        };
        metrics.functions.retain(|f| keep(f.file));
        metrics.files.retain(|f| keep(f.file));
        Self { session, metrics }
    }

    fn db(&self) -> &ProjectDatabase {
        &self.session.db
    }

    fn root(&self) -> &Path {
        self.session.root()
    }

    fn path(&self, file: SourceFile) -> String {
        let path = self.db().file_location(file);
        path.strip_prefix(self.root())
            .unwrap_or(path)
            .display()
            .to_string()
    }

    /// The first and the last line of a function, as the user wrote it.
    fn lines(&self, f: &FunctionMetrics) -> (u32, u32) {
        let lines = LineIndex::new(f.file.written_text(self.db()));
        let span = f.file.written_range(self.db(), f.span);
        // The span's end is exclusive.
        let last = u32::from(span.end()).saturating_sub(1);
        (lines.line(span.start().into()) + 1, lines.line(last) + 1)
    }

    fn line(&self, f: &FunctionMetrics) -> u32 {
        self.lines(f).0
    }

    /// Every function and file with every metric, for `--output-format json`.
    pub(crate) fn dump(&self) -> Dump {
        Dump {
            functions: self
                .metrics
                .functions
                .iter()
                .map(|f| {
                    let (start_line, end_line) = self.lines(f);
                    FunctionRow {
                        name: f.name.to_string(),
                        file: self.path(f.file),
                        start_line,
                        end_line,
                        lines: f.lines,
                        params: f.params,
                        cyclomatic: f.cyclomatic,
                        cognitive: f.cognitive,
                        nesting: f.nesting,
                        npath: f.npath.clone(),
                        exits: f.exits,
                        fan_in: f.fan_in,
                        fan_out: f.fan_out,
                    }
                })
                .collect(),
            files: self
                .metrics
                .files
                .iter()
                .map(|f| FileRow {
                    file: self.path(f.file),
                    lines: f.lines,
                    tests: f.tests,
                    test_lines: f.test_lines,
                })
                .collect(),
        }
    }

    /// `path:line` of a function's first line, a hyperlink where the
    /// terminal supports one.
    fn location(&self, painter: &Painter, f: &FunctionMetrics) -> String {
        painter.location(
            self.db().file_location(f.file),
            &self.path(f.file),
            &self.line(f).to_string(),
        )
    }

    fn name(painter: &Painter, f: &FunctionMetrics) -> String {
        let kind = if f.name.contains('.') {
            DefinitionKind::Method
        } else {
            DefinitionKind::Function
        };
        painter.fqn(&f.name, kind)
    }

    pub(crate) fn write_summary(
        &self,
        w: &mut dyn Write,
        painter: &Painter,
        metrics: &[Metric],
    ) -> std::io::Result<()> {
        let functions = &self.metrics.functions;

        let mut overview = vec![
            vec!["functions".to_owned(), count(&functions.len().into())],
            vec!["files".to_owned(), count(&self.metrics.files.len().into())],
        ];
        overview.extend(metrics.iter().filter(|m| m.file_total()).map(|&m| {
            let total: BigUint = self.metrics.files.iter().map(|f| m.of_file(f)).sum();
            vec![m.label(), count(&total)]
        }));
        Table::new(vec![Column::text(""), Column::number("")], overview)
            .heading(painter.accent("Overview"))
            .write(w, painter)?;
        writeln!(w)?;

        let spread: Vec<Vec<String>> = metrics
            .iter()
            .filter(|m| !m.file_total())
            .map(|&m| {
                // Reversed so a tie names the first function listed.
                let worst = functions.iter().rev().max_by_key(|f| m.of_function(f));
                let (name, location) = worst
                    .map(|f| (Self::name(painter, f), self.location(painter, f)))
                    .unwrap_or_default();
                vec![
                    m.label(),
                    total(functions, m),
                    average(functions, m),
                    maximum(functions, m),
                    name,
                    painter.dim(location),
                ]
            })
            .collect();
        if !spread.is_empty() {
            let columns = vec![
                Column::text(""),
                Column::number("total"),
                Column::number("avg"),
                Column::number("max"),
                Column::text("worst"),
                Column::text(""),
            ];
            Table::new(columns, spread)
                .heading(painter.accent("Complexity"))
                .write(w, painter)?;
            writeln!(w)?;
        }

        layout::hint(
            w,
            painter,
            "More detail: --files, or --functions [PATHS...]",
        )
    }

    pub(crate) fn write_files(
        &self,
        w: &mut dyn Write,
        painter: &Painter,
        metrics: &[Metric],
        all: bool,
    ) -> std::io::Result<()> {
        let functions_in = |file: SourceFile| -> Vec<&FunctionMetrics> {
            self.metrics
                .functions
                .iter()
                .filter(|f| f.file == file)
                .collect()
        };
        let mut rows: Vec<(&FileMetrics, Vec<&FunctionMetrics>)> = self
            .metrics
            .files
            .iter()
            .map(|file| (file, functions_in(file.file)))
            .collect();
        let first = metrics[0];
        let key = |(file, functions): &(&FileMetrics, Vec<&FunctionMetrics>)| {
            if first.file_total() {
                first.of_file(file)
            } else {
                functions
                    .iter()
                    .map(|f| first.of_function(f))
                    .max()
                    .unwrap_or_default()
            }
        };
        rows.sort_by(|a, b| {
            key(b)
                .cmp(&key(a))
                .then_with(|| self.path(a.0.file).cmp(&self.path(b.0.file)))
        });

        // Numbers first and the path last, so a long path cannot push the
        // columns out of line.
        let mut columns = vec![Column::number("functions")];
        columns.extend(metrics.iter().map(|m| Column::new(m.label(), Align::Right)));
        columns.push(Column::text("file"));
        let shown = if all { rows.len() } else { rows.len().min(TOP) };
        let cells: Vec<Vec<String>> = rows[..shown]
            .iter()
            .map(|(file, functions)| {
                let mut row = vec![count(&functions.len().into())];
                row.extend(metrics.iter().map(|&m| {
                    if m.file_total() {
                        count(&m.of_file(file))
                    } else {
                        maximum(functions, m)
                    }
                }));
                row.push(self.path(file.file));
                row
            })
            .collect();

        Table::new(columns, cells)
            .heading(painter.accent(format!("Files, worst {} first", first.label())))
            .write(w, painter)?;
        writeln!(w)?;
        if metrics.iter().any(|m| !m.file_total()) {
            layout::hint(
                w,
                painter,
                "Complexity columns show each file's worst function.",
            )?;
        }
        cut(w, painter, shown, rows.len(), "files")?;
        layout::hint(w, painter, "More detail: --functions [PATHS...]")
    }

    pub(crate) fn write_functions(
        &self,
        w: &mut dyn Write,
        painter: &Painter,
        metrics: &[Metric],
        all: bool,
    ) -> std::io::Result<()> {
        let mut rows: Vec<&FunctionMetrics> = self.metrics.functions.iter().collect();
        let first = metrics[0];
        rows.sort_by(|a, b| {
            first
                .of_function(b)
                .cmp(&first.of_function(a))
                .then_with(|| self.path(a.file).cmp(&self.path(b.file)))
                .then_with(|| self.line(a).cmp(&self.line(b)))
        });

        // Numbers first, as in the files view.
        let mut columns: Vec<Column> = metrics
            .iter()
            .map(|m| Column::new(m.label(), Align::Right))
            .collect();
        columns.extend([Column::text("function"), Column::text("location")]);
        let shown = if all { rows.len() } else { rows.len().min(TOP) };
        let cells: Vec<Vec<String>> = rows[..shown]
            .iter()
            .map(|f| {
                let mut row: Vec<String> =
                    metrics.iter().map(|m| count(&m.of_function(f))).collect();
                row.push(Self::name(painter, f));
                row.push(painter.dim(self.location(painter, f)));
                row
            })
            .collect();

        Table::new(columns, cells)
            .heading(painter.accent(format!("Functions, worst {} first", first.label())))
            .write(w, painter)?;
        writeln!(w)?;
        cut(w, painter, shown, rows.len(), "functions")
    }
}

/// The `--output-format json` document.
#[derive(Debug, Serialize)]
pub(crate) struct Dump {
    functions: Vec<FunctionRow>,
    files: Vec<FileRow>,
}

#[derive(Debug, Serialize)]
struct FunctionRow {
    /// `Owner.method` for methods.
    name: String,
    file: String,
    /// One-based and inclusive.
    start_line: u32,
    end_line: u32,
    lines: u32,
    params: u32,
    cyclomatic: u32,
    cognitive: u32,
    nesting: u32,
    #[serde(serialize_with = "json_integer")]
    npath: BigUint,
    exits: u32,
    fan_in: u32,
    fan_out: u32,
}

/// `n` as a JSON integer of any size, where `BigUint`'s own `Serialize`
/// writes a list of digits.
fn json_integer<S: Serializer>(n: &BigUint, serializer: S) -> Result<S::Ok, S::Error> {
    let number: serde_json::Number = n
        .to_string()
        .parse()
        .map_err(<S::Error as serde::ser::Error>::custom)?;
    number.serialize(serializer)
}

#[derive(Debug, Serialize)]
struct FileRow {
    file: String,
    lines: u32,
    tests: u32,
    test_lines: u32,
}

/// How many rows a list view cut, if any.
fn cut(
    w: &mut dyn Write,
    painter: &Painter,
    shown: usize,
    total: usize,
    what: &str,
) -> std::io::Result<()> {
    if shown < total {
        layout::hint(
            w,
            painter,
            &format!("{shown} of {total} {what} shown. Pass --all for every row."),
        )?;
    }
    Ok(())
}

fn total<F: std::borrow::Borrow<FunctionMetrics>>(functions: &[F], metric: Metric) -> String {
    if !metric.additive() {
        return "-".to_owned();
    }
    let sum: BigUint = functions
        .iter()
        .map(|f| metric.of_function(f.borrow()))
        .sum();
    count(&sum)
}

fn average<F: std::borrow::Borrow<FunctionMetrics>>(functions: &[F], metric: Metric) -> String {
    if functions.is_empty() {
        return "-".to_owned();
    }
    let sum: BigUint = functions
        .iter()
        .map(|f| metric.of_function(f.borrow()))
        .sum();
    let len = BigUint::from(functions.len());
    let half = &len / 2u32;
    if sum < &len * 100u32 {
        let tenths = (sum * 10u32 + half) / len;
        format!("{}.{}", &tenths / 10u32, tenths % 10u32)
    } else {
        count(&((sum + half) / len))
    }
}

fn maximum<F: std::borrow::Borrow<FunctionMetrics>>(functions: &[F], metric: Metric) -> String {
    functions
        .iter()
        .map(|f| metric.of_function(f.borrow()))
        .max()
        .map_or_else(|| "-".to_owned(), |n| count(&n))
}

/// `n` for a reader: digits grouped by thousands up to a million, then one
/// decimal and a suffix (`2.7M`, `273.0B`), then scientific notation past a
/// thousand trillion, where `npath` ends up.
fn count(n: &BigUint) -> String {
    let digits = n.to_string();
    let (exponent, suffix) = match digits.len() {
        0..=6 => {
            let mut out = String::new();
            for (i, digit) in digits.chars().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(digit);
            }
            return out;
        }
        7..=9 => (6, "M"),
        10..=12 => (9, "B"),
        13..=15 => (12, "T"),
        len => {
            let mut exponent = len - 1;
            let mut tenths = tenths_of(n, exponent);
            // Rounding can carry into a new digit: `9.96e18` reads `1.0e19`.
            if tenths >= BigUint::from(100u32) {
                tenths /= 10u32;
                exponent += 1;
            }
            return format!("{}.{}e{exponent}", &tenths / 10u32, tenths % 10u32);
        }
    };
    let tenths = tenths_of(n, exponent);
    format!("{}.{}{suffix}", &tenths / 10u32, tenths % 10u32)
}

/// `n / 10^exponent` in tenths, rounded half up.
fn tenths_of(n: &BigUint, exponent: usize) -> BigUint {
    let unit = (1..exponent).fold(BigUint::from(1u32), |p, _| p * 10u32);
    (n + &unit / 2u32) / unit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = dir.path().join("baml_src").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    fn render(
        dir: &Path,
        only: &[&str],
        show: impl Fn(&View, &mut Vec<u8>, &Painter) -> std::io::Result<()>,
    ) -> String {
        let session = ProjectSession::open(Some(dir), None, "baml codequality").unwrap();
        let only: Vec<PathBuf> = only.iter().map(|p| session.root().join(p)).collect();
        let view = View::new(session, &only);
        let mut out = Vec::new();
        show(&view, &mut out, &Painter::new(false, false)).unwrap();
        // Paths print with the native separator; the snapshots use `/`.
        String::from_utf8(out)
            .unwrap()
            .replace(std::path::MAIN_SEPARATOR, "/")
    }

    /// A link in the package is a file of it, and is asked for as one.
    #[cfg(unix)]
    #[test]
    fn a_link_is_measured_when_it_is_asked_for() {
        let dir = project(&[("main.baml", MAIN)]);
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("target.baml");
        std::fs::write(&target, "function linked() -> int { 1 }\n").unwrap();
        let link = dir.path().join("baml_src/linked.baml");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let session = ProjectSession::open(Some(dir.path()), None, "baml codequality").unwrap();
        let only = requested(&session.db, &[link]).unwrap();
        let view = View::new(session, &only);
        let files: Vec<String> = view
            .metrics
            .files
            .iter()
            .map(|file| view.path(file.file))
            .collect();
        assert_eq!(files, ["baml_src/linked.baml"]);
    }

    /// `link/../main.baml` is beside the link's target, and not the project's
    /// own file of that name.
    #[cfg(unix)]
    #[test]
    fn the_parent_of_a_link_is_that_of_its_target() {
        let dir = project(&[("main.baml", MAIN)]);
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("sub")).unwrap();
        std::fs::write(outside.path().join("main.baml"), "").unwrap();
        let link = dir.path().join("baml_src/link");
        std::os::unix::fs::symlink(outside.path().join("sub"), &link).unwrap();

        let session = ProjectSession::open(Some(dir.path()), None, "baml codequality").unwrap();
        let own = session.root().join("baml_src/main.baml");
        let ask = |path: PathBuf| requested(&session.db, &[path]).unwrap().remove(0);
        assert_eq!(
            ask(link.join("../main.baml")),
            outside.path().canonicalize().unwrap().join("main.baml")
        );
        assert_eq!(ask(dir.path().join("baml_src/../baml_src/main.baml")), own);
        assert!(requested(&session.db, &[link.join("../missing.baml")]).is_err());
    }

    const MAIN: &str = "\
function pick(n: int) -> string {
    if (n > 1) {
        \"many\"
    } else {
        \"one\"
    }
}

class Counter {
    n: int,

    function bump(self) -> int {
        self.n += 1;
        pick(self.n).length()
    }
}

test \"pick\" {
    assert.equal(pick(2), \"many\");
}
";

    const CALLER: &str = "function twice() -> string {\n    pick(1) + pick(2)\n}\n";

    #[test]
    fn counts_read_as_people_write_them() {
        let past_u64 = BigUint::from(u64::MAX) * 1_000_000_000u32;
        let shown: Vec<String> = [
            0u64.into(),
            999u64.into(),
            3_170u64.into(),
            999_999u64.into(),
            2_700_000u64.into(),
            273_049_159_680u64.into(),
            9_960_000_000_000_000_000u64.into(),
            u64::MAX.into(),
            past_u64,
        ]
        .iter()
        .map(count)
        .collect();
        assert_eq!(
            shown,
            [
                "0", "999", "3,170", "999,999", "2.7M", "273.0B", "1.0e19", "1.8e19", "1.8e28"
            ]
        );
    }

    #[test]
    fn summary() {
        let dir = project(&[("main.baml", MAIN), ("caller.baml", CALLER)]);
        let out = render(dir.path(), &[], |view, w, painter| {
            view.write_summary(w, painter, &FILE_DEFAULT)
        });
        insta::assert_snapshot!(out, @"
        Overview
          functions    3
          files        2
          lines       17
          tests        1
          test lines   3

        Complexity
                      total  avg  max  worst
          cognitive       2  0.7    2  pick   baml_src/main.baml:1
          cyclomatic      4  1.3    2  pick   baml_src/main.baml:1
          nesting         -  0.3    1  pick   baml_src/main.baml:1
          npath           -  1.3    2  pick   baml_src/main.baml:1
          exits           3  1.0    1  twice  baml_src/caller.baml:1

        More detail: --files, or --functions [PATHS...]
        ");
    }

    /// 65 sequential `if`s give 2^65 paths, past `u64::MAX`.
    #[test]
    fn npath_past_u64_stays_exact() {
        let branches = "    if (a) { x = 1; }\n".repeat(65);
        let source =
            format!("function f(a: bool) -> int {{\n    let x = 0;\n{branches}    x\n}}\n");
        let dir = project(&[("main.baml", &source)]);
        let json = render(dir.path(), &[], |view, w, _| {
            serde_json::to_writer(&mut *w, &view.dump())?;
            Ok(())
        });
        let npath = format!("\"npath\":{}", BigUint::from(1u32) << 65);
        assert!(json.contains(&npath), "{json}");
        let table = render(dir.path(), &[], |view, w, painter| {
            view.write_functions(w, painter, &[Metric::Npath], false)
        });
        assert!(table.contains("3.7e19"), "{table}");
    }

    #[test]
    fn json_dumps_every_function_and_file() {
        let dir = project(&[("main.baml", MAIN), ("caller.baml", CALLER)]);
        // Normalized before serializing: JSON escapes a Windows `\` to `\\`,
        // which the replace in `render` would turn into `//`.
        let out = render(dir.path(), &[], |view, w, _| {
            let mut dump = view.dump();
            for f in &mut dump.functions {
                f.file = f.file.replace(std::path::MAIN_SEPARATOR, "/");
            }
            for f in &mut dump.files {
                f.file = f.file.replace(std::path::MAIN_SEPARATOR, "/");
            }
            serde_json::to_writer_pretty(&mut *w, &dump)?;
            Ok(())
        });
        insta::assert_snapshot!(out, @r#"
        {
          "functions": [
            {
              "name": "twice",
              "file": "baml_src/caller.baml",
              "start_line": 1,
              "end_line": 3,
              "lines": 3,
              "params": 0,
              "cyclomatic": 1,
              "cognitive": 0,
              "nesting": 0,
              "npath": 1,
              "exits": 1,
              "fan_in": 0,
              "fan_out": 1
            },
            {
              "name": "pick",
              "file": "baml_src/main.baml",
              "start_line": 1,
              "end_line": 7,
              "lines": 7,
              "params": 1,
              "cyclomatic": 2,
              "cognitive": 2,
              "nesting": 1,
              "npath": 2,
              "exits": 1,
              "fan_in": 2,
              "fan_out": 0
            },
            {
              "name": "Counter.bump",
              "file": "baml_src/main.baml",
              "start_line": 12,
              "end_line": 15,
              "lines": 4,
              "params": 1,
              "cyclomatic": 1,
              "cognitive": 0,
              "nesting": 0,
              "npath": 1,
              "exits": 1,
              "fan_in": 0,
              "fan_out": 2
            }
          ],
          "files": [
            {
              "file": "baml_src/caller.baml",
              "lines": 3,
              "tests": 0,
              "test_lines": 0
            },
            {
              "file": "baml_src/main.baml",
              "lines": 14,
              "tests": 1,
              "test_lines": 3
            }
          ]
        }
        "#);
    }

    #[test]
    fn files_sort_by_first_metric() {
        let dir = project(&[("main.baml", MAIN), ("caller.baml", CALLER)]);
        let metrics = [Metric::Lines, Metric::Cognitive];
        let out = render(dir.path(), &[], |view, w, painter| {
            view.write_files(w, painter, &metrics, false)
        });
        insta::assert_snapshot!(out, @"
        Files, worst lines first
          functions  lines  cognitive  file
                  2     14          2  baml_src/main.baml
                  1      3          0  baml_src/caller.baml

        Complexity columns show each file's worst function.
        More detail: --functions [PATHS...]
        ");
    }

    #[test]
    fn functions_keep_fan_in_from_filtered_files() {
        let dir = project(&[("main.baml", MAIN), ("caller.baml", CALLER)]);
        let metrics = [Metric::FanIn, Metric::FanOut, Metric::Lines];
        let out = render(dir.path(), &["baml_src/main.baml"], |view, w, painter| {
            view.write_functions(w, painter, &metrics, false)
        });
        // `twice` is filtered out but still counts as a caller of `pick`.
        insta::assert_snapshot!(out, @"
        Functions, worst fan in first
          fan in  fan out  lines  function      location
               2        0      7  pick          baml_src/main.baml:1
               0        2      4  Counter.bump  baml_src/main.baml:12
        ");
    }
}

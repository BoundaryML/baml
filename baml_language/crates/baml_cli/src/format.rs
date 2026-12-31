use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::Result;
use baml_db::{
    BAML_TOML, discover_baml_files, discover_baml_files_in_tree, discover_rust_files,
    discover_rust_files_in_tree, is_rust_file, project_source_root,
};
use baml_fmt::FormatOptions;
use clap::Args;
use serde::Serialize;

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style},
    project_load::{PackagesArgs, Scope, not_in_a_project},
    reporter::Reporter,
    rust::Rustfmt,
};

/// Format BAML source files, and the Rust files beside them.
///
/// With explicit paths, formats those files or directories. With no paths,
/// formats the package you are in, or every package from anywhere else in a
/// workspace. If no project is found, the command succeeds without changing anything.
#[derive(Args, Debug)]
#[command(after_long_help = "\
Examples:
  Format the nearest project:
    baml fmt

  Format a specific file:
    baml fmt baml_src/main.baml

  Format one package of a workspace:
    baml fmt -p auth

  Preview formatted output:
    baml fmt --dry-run

  Fail if any file needs formatting, without writing (for CI):
    baml fmt --check")]
pub struct FormatArgs {
    #[arg(
        help = "Specific files to format. If omitted, all `.baml` and `.rs` files in the project's `baml_src` are formatted."
    )]
    pub paths: Vec<PathBuf>,

    #[command(flatten)]
    pub packages: PackagesArgs,

    #[arg(
        short = 'n',
        long = "dry-run",
        help = "Write formatter changes to stdout instead of files.",
        default_value = "false",
        help_heading = "Output options"
    )]
    pub dry_run: bool,

    #[arg(
        long = "check",
        help = "Write nothing; list files that would be reformatted and exit with status 1 if there are any.",
        conflicts_with = "dry_run",
        help_heading = "Output options"
    )]
    pub check: bool,
}

/// What `baml fmt` did to each file.
#[derive(Debug, Default, Serialize)]
pub(crate) struct FormatReport {
    pub files: Vec<FormattedFile>,
    #[serde(skip)]
    mode: Mode,
}

#[derive(Debug, Serialize)]
pub(crate) struct FormattedFile {
    pub path: PathBuf,
    pub status: FileStatus,
    /// The formatted source, for `--dry-run`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formatted: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FileStatus {
    /// Already formatted.
    Unchanged,
    /// Rewritten on disk.
    Formatted,
    /// Formatting would change it (`--check`, `--dry-run`).
    Unformatted,
    /// Could not be read, parsed or written.
    Failed,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Write,
    Check,
    DryRun,
}

impl Report for FormatReport {
    /// Writing files in place has no result beyond the files.
    fn is_silent(&self) -> bool {
        self.mode == Mode::Write
    }

    fn text(&self, out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        // A file can be left as it is, and then may not end its last line.
        let mut is_line_open = false;
        for file in &self.files {
            match self.mode {
                Mode::Write => {}
                Mode::Check if file.status == FileStatus::Unformatted => {
                    writeln!(out, "{}", file.path.display())?;
                }
                Mode::Check => {}
                Mode::DryRun => {
                    if let Some(formatted) = &file.formatted {
                        if is_line_open {
                            writeln!(out)?;
                        }
                        write!(out, "{formatted}")?;
                        is_line_open = !formatted.is_empty() && !formatted.ends_with('\n');
                    }
                }
            }
        }
        Ok(())
    }
}

impl Command for FormatArgs {
    type Output = FormatReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<FormatReport>> {
        let mode = if self.check {
            Mode::Check
        } else if self.dry_run {
            Mode::DryRun
        } else {
            Mode::Write
        };
        let mut report = FormatReport {
            files: Vec::new(),
            mode,
        };
        // Cargo-style default: with no positional paths, discover every
        // source file of the project and format the lot. The
        // project-marker rule keeps `baml fmt` from silently rewriting
        // every `.baml` under cwd from an unrelated directory; with no
        // marker there's simply nothing to format (a no-op success).
        let paths = if self.paths.is_empty() {
            match discover_project_files(cx.project_dir.as_deref(), &self.packages)? {
                Some(files) => files,
                None => {
                    // A no-op success beats a hard error for a command agents
                    // run reflexively; pass explicit file paths to format
                    // loose `.baml` files.
                    Reporter::new().finish("Finished", "no BAML project found; nothing to format");
                    return Ok(Outcome::ok(report));
                }
            }
        } else if self.packages.is_explicit() {
            crate::usage_bail!("pass either paths or packages to format, not both.");
        } else {
            expand_explicit_paths(&self.paths)
        };

        if paths.is_empty() {
            let search_root = if self.paths.is_empty() {
                cx.project_dir
                    .as_deref()
                    .unwrap_or_else(|| Path::new("."))
                    .display()
                    .to_string()
            } else {
                self.paths
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            crate::reporter::print_error(format_args!("no .baml files found in {search_root}"));
            return Ok(Outcome::new(report, ExitCode::Failure));
        }

        let reporter = Reporter::new();
        // BAML files can be formatted without Rust being installed.
        let rustfmt = paths
            .iter()
            .any(|path| is_rust_file(path))
            .then(Rustfmt::find)
            .transpose()
            .unwrap_or_else(|error| {
                crate::reporter::print_error(format_args!("cannot format Rust files: {error:#}"));
                None
            });
        for path in &paths {
            if mode == Mode::Write {
                reporter.spin("Formatting", path.display().to_string());
            }
            let (status, formatted) = match (is_rust_file(path), &rustfmt) {
                (false, _) => format_file(path, mode, |source| {
                    Ok(baml_fmt::format(source, &FormatOptions::default())?)
                }),
                (true, Some(rustfmt)) => {
                    format_file(path, mode, |source| rustfmt.format(path, source))
                }
                (true, None) => (FileStatus::Failed, None),
            };
            report.files.push(FormattedFile {
                path: path.clone(),
                status,
                formatted,
            });
        }

        let count = |status| report.files.iter().filter(|f| f.status == status).count();
        let total = paths.len();
        let failed = count(FileStatus::Failed);
        let unformatted = count(FileStatus::Unformatted);
        let verb = if self.check { "checked" } else { "formatted" };
        let status = if failed > 0 {
            crate::reporter::print_error(format_args!(
                "{verb} {} of {total} file(s); {failed} failed",
                total - failed
            ));
            ExitCode::Failure
        } else if mode == Mode::Check && unformatted > 0 {
            crate::reporter::print_error(format_args!(
                "{unformatted} of {total} file(s) would be reformatted; run `baml fmt` without `--check` to fix"
            ));
            ExitCode::Failure
        } else {
            match mode {
                Mode::Check => {
                    reporter.finish("Finished", format!("{total} file(s) already formatted"));
                }
                Mode::Write => reporter.finish("Finished", format!("formatted {total} file(s)")),
                Mode::DryRun => {}
            }
            ExitCode::Success
        };
        Ok(Outcome::new(report, status))
    }
}

fn format_file(
    path: &Path,
    mode: Mode,
    format: impl Fn(&str) -> Result<String>,
) -> (FileStatus, Option<String>) {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) => {
            crate::reporter::print_error(format_args!("failed to read {}: {err}", path.display()));
            return (FileStatus::Failed, None);
        }
    };
    let formatted = match format(&source) {
        Ok(formatted) => formatted,
        Err(err) => {
            crate::reporter::print_error(format_args!("formatting {}: {err:#}", path.display()));
            return (FileStatus::Failed, None);
        }
    };
    let changed = formatted != source;
    match mode {
        Mode::DryRun => {
            let status = if changed {
                FileStatus::Unformatted
            } else {
                FileStatus::Unchanged
            };
            (status, Some(formatted))
        }
        Mode::Check if changed => (FileStatus::Unformatted, None),
        Mode::Write if changed => match fs::write(path, formatted) {
            Ok(()) => (FileStatus::Formatted, None),
            Err(err) => {
                crate::reporter::print_error(format_args!(
                    "failed to write formatted source to {}: {err}",
                    path.display()
                ));
                (FileStatus::Failed, None)
            }
        },
        Mode::Check | Mode::Write => (FileStatus::Unchanged, None),
    }
}

fn expand_explicit_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut expanded = Vec::new();

    for path in paths {
        if path.is_dir() {
            expanded.extend(discover_baml_files_in_tree(path));
            let rust = discover_rust_files_in_tree(path).into_iter();
            expanded.extend(rust.filter(|file| is_in_package_source(file)));
        } else {
            expanded.push(path.clone());
        }
    }

    let mut seen = HashSet::new();
    expanded.retain(|path| seen.insert(path.clone()));
    expanded
}

/// Whether a file is in the source folder of a BAML package. Other Rust code
/// in the repository isn't ours to format.
fn is_in_package_source(file: &Path) -> bool {
    let Ok(file) = std::path::absolute(file) else {
        return false;
    };
    let package = file
        .ancestors()
        .skip(1)
        .find(|dir| dir.join(BAML_TOML).is_file());
    package.is_some_and(|dir| file.starts_with(project_source_root(dir)))
}

/// The source files of the packages that `chosen` and `from` (or cwd when
/// omitted) stand for.
///
/// Returns `Ok(None)` when there is no project and none was chosen, so
/// `baml fmt` doesn't rewrite every `.baml` below an unrelated cwd. The caller
/// turns `None` into a no-op success rather than a hard error.
fn discover_project_files(
    from: Option<&Path>,
    chosen: &PackagesArgs,
) -> Result<Option<Vec<PathBuf>>> {
    let Some(scope) = Scope::find(from)? else {
        if chosen.is_explicit() {
            return Err(not_in_a_project(from)?);
        }
        return Ok(None);
    };
    let files = scope
        .many(chosen)?
        .iter()
        .flat_map(|package| {
            let source = project_source_root(&package.root);
            let mut files = discover_baml_files(&source);
            files.extend(discover_rust_files(&source));
            files
        })
        .collect();
    Ok(Some(files))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn explicit_directory_formats_baml_files_recursively() {
        let tmp = tempfile::tempdir().unwrap();
        let baml_src = tmp.path().join("baml_src");
        let nested_dir = baml_src.join("nested");
        fs::create_dir_all(&nested_dir).unwrap();

        let main = baml_src.join("main.baml");
        let nested = nested_dir.join("nested.baml");
        let ignored = nested_dir.join("ignored.txt");
        let main_source = "function main() -> string { \"hello\" }\n";
        let nested_source = "function nested() -> int { 1 }\n";
        let ignored_source = "function ignored() -> int { 1 }\n";

        fs::write(&main, main_source).unwrap();
        fs::write(&nested, nested_source).unwrap();
        fs::write(&ignored, ignored_source).unwrap();

        let args = FormatArgs {
            paths: vec![baml_src],
            packages: PackagesArgs::default(),
            dry_run: false,
            check: false,
        };
        let outcome = args
            .run(&CommandContext::for_test(Some(tmp.path())))
            .unwrap();

        assert_eq!(outcome.status, crate::ExitCode::Success);
        assert_eq!(
            fs::read_to_string(&main).unwrap(),
            baml_fmt::format(main_source, &FormatOptions::default()).unwrap()
        );
        assert_eq!(
            fs::read_to_string(&nested).unwrap(),
            baml_fmt::format(nested_source, &FormatOptions::default()).unwrap()
        );
        assert_eq!(fs::read_to_string(ignored).unwrap(), ignored_source);
    }

    /// `baml fmt --dry-run main.baml > main.baml.new` is the formatted file.
    #[test]
    fn a_dry_run_prints_exactly_what_would_be_written() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main.baml");
        let ignored = tmp.path().join("ignored.baml");
        let source = "function main() -> int {   1 }\n";
        let ignored_source = "function f() -> int {   1 }\n// baml-format: ignore";
        fs::write(&main, source).unwrap();
        fs::write(&ignored, ignored_source).unwrap();
        let print = |paths: &[&PathBuf]| {
            let args = FormatArgs {
                paths: paths.iter().map(|path| path.to_path_buf()).collect(),
                packages: PackagesArgs::default(),
                dry_run: true,
                check: false,
            };
            let outcome = args
                .run(&CommandContext::for_test(Some(tmp.path())))
                .unwrap();
            let mut printed = Vec::new();
            let style = crate::paint::Painter::new(false, false);
            outcome.value.text(&mut printed, &style).unwrap();
            String::from_utf8(printed).unwrap()
        };

        let formatted = baml_fmt::format(source, &FormatOptions::default()).unwrap();
        assert_eq!(print(&[&main]), formatted);
        assert_eq!(print(&[&ignored]), ignored_source);
        assert_eq!(
            print(&[&ignored, &main]),
            format!("{ignored_source}\n{formatted}")
        );
    }

    #[test]
    fn explicit_overlapping_paths_are_deduplicated() {
        let tmp = tempfile::tempdir().unwrap();
        let baml_src = tmp.path().join("baml_src");
        let nested_dir = baml_src.join("nested");
        fs::create_dir_all(&nested_dir).unwrap();

        let main = baml_src.join("main.baml");
        let nested = nested_dir.join("nested.baml");
        fs::write(&main, "function main() -> string { \"hello\" }\n").unwrap();
        fs::write(&nested, "function nested() -> int { 1 }\n").unwrap();

        let expanded = expand_explicit_paths(&[
            baml_src.clone(),
            main.clone(),
            nested_dir.clone(),
            nested.clone(),
        ]);

        assert_eq!(expanded, vec![main, nested]);
    }

    #[test]
    fn default_discovery_walks_up_from_nested_dir() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join("baml.toml"),
            "[package]\nname = \"fmt_test\"\n",
        )
        .unwrap();
        let nested_dir = tmp.path().join("baml_src/nested");
        fs::create_dir_all(&nested_dir).unwrap();
        let main = tmp.path().join("baml_src/main.baml");
        fs::write(&main, "function main() -> string { \"hello\" }\n").unwrap();
        let main = fs::canonicalize(main).unwrap();

        let files = discover_project_files(Some(&nested_dir), &PackagesArgs::default())
            .unwrap()
            .unwrap();
        assert_eq!(files, vec![main]);
    }

    #[test]
    fn a_project_is_formatted_without_the_packages_inside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let inner = root.join("baml_src/inner");
        fs::create_dir_all(inner.join("baml_src")).unwrap();
        for dir in [&root, &inner] {
            fs::write(dir.join("baml.toml"), "[package]\nname = \"fmt_test\"\n").unwrap();
            fs::write(dir.join("baml_src/main.baml"), "").unwrap();
        }
        fs::write(root.join("stray.baml"), "").unwrap();
        let (outer, inner) = (
            root.join("baml_src/main.baml"),
            inner.join("baml_src/main.baml"),
        );

        let files = discover_project_files(Some(&root), &PackagesArgs::default())
            .unwrap()
            .unwrap();
        assert_eq!(files, vec![outer.clone()]);
        // A path on the command line means everything below it.
        assert_eq!(
            expand_explicit_paths(&[root.join("baml_src")]),
            vec![inner, outer]
        );

        fs::remove_dir_all(root.join("baml_src")).unwrap();
        let error = discover_project_files(Some(&root), &PackagesArgs::default()).unwrap_err();
        assert!(error.to_string().contains("has no `baml_src/` folder"));
    }
}

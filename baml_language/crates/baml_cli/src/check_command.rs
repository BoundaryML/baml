use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use anyhow::Result;
use baml_db::{
    CheckedWorld, FileId, ProjectDatabase, ProjectDiagnostics, SourceRoot, WorldHasErrors,
    baml_compiler_diagnostics::{Diagnostic, DiagnosticId, render},
    workspace::{NativeFiles, Packages},
};
use clap::Args;
use rayon::prelude::*;

use crate::{
    ExitCode,
    access::{AccessRule, Pass},
    output::{Command, CommandContext, Outcome},
    project_load::{PackagesArgs, Scope, build_db_from_packages, resolve_package},
    reporter::Reporter,
    rust::{self, RustOptions, Written},
};

/// Check BAML source files for compiler errors.
///
/// Checks the package you are in, or every package from anywhere else in a
/// workspace, and prints compiler errors and warnings.
#[derive(Args, Debug)]
#[command(after_long_help = "\
Examples:
  Check the nearest project:
    baml check

  Check one package of a workspace:
    baml check -p auth

  Check a specific project:
    baml check --project-dir ./my-project")]
pub struct CheckArgs {
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    #[command(flatten)]
    pub packages: PackagesArgs,

    /// Also check that the BAML compiles to machine code. Does not run Cargo.
    #[arg(long, help_heading = "Build options")]
    pub native: bool,

    /// Also run `cargo check` on the Rust code of the packages.
    #[arg(long, help_heading = "Build options")]
    pub rust: bool,

    #[command(flatten)]
    pub rust_options: RustOptions,
}

impl Command for CheckArgs {
    const ACCESS: AccessRule = AccessRule::NeedsSkill;
    type Output = ();

    fn run(&self, cx: &CommandContext, pass: Pass<Self>) -> Result<Outcome<()>> {
        self.rust_options.require("`--rust`", self.rust)?;
        let reporter = Reporter::new();
        let packages = Scope::open(cx.project_dir.as_deref())?
            .many(&self.packages)?
            .iter()
            .map(resolve_package)
            .collect::<Result<Vec<_>>>()?;
        let no_files = packages.iter().all(|package| {
            package.package.files.is_empty()
                && package
                    .dependencies
                    .iter()
                    .all(|dependency| dependency.files.is_empty())
        });
        if no_files {
            let folders: Vec<_> = packages
                .iter()
                .map(|package| package.package.root.display().to_string())
                .collect();
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                folders.join(", ")
            ));
            return Ok(Outcome::new((), ExitCode::Failure));
        }
        let file_count: usize = packages
            .iter()
            .map(|package| package.package.files.len())
            .sum();
        let what = match packages.len() {
            1 => format!("{file_count} file(s)"),
            count => format!("{file_count} file(s) in {count} packages"),
        };
        // One database for all of them, so an error in a package that others
        // depend on is reported once.
        let (db, roots) = build_db_from_packages(&packages)?;

        reporter.spin("Checking", &what);
        let diagnostics = ProjectDiagnostics::collect(&db);
        if !diagnostics.is_empty() {
            let rendered = render_project_diagnostics(&db, &diagnostics);
            #[allow(clippy::print_stderr)]
            {
                eprintln!("{rendered}");
            }
        }

        // Every diagnostic is rendered above; the worlds' checks are the verdict.
        let worlds: Vec<_> = roots
            .iter()
            .map(|&root| CheckedWorld::check(&diagnostics, root))
            .collect();
        let Ok(worlds) = worlds.into_iter().collect::<Result<Vec<_>, _>>() else {
            pass.remind_subagent();
            return Ok(Outcome::new((), ExitCode::Failure));
        };

        let home = rust::home_of(&db, roots[0]);
        // Nothing in the project's own Rust needs the Rust of packages outside it.
        let packages = rust::sync_all(&db, &roots, &home)?;
        for package in &packages {
            for (written, path) in &package.written {
                let verb = match written {
                    Written::Created => "Created",
                    Written::Updated => "Updated",
                };
                reporter.status(verb, path.display().to_string());
            }
        }
        if self.rust {
            reporter.spin("Checking", format!("{what} and their Rust"));
            rust::check(&packages, &home, self.rust_options)?;
        } else if !packages.is_empty() {
            crate::reporter::print_note("run `baml check --rust` to check the Rust code too");
        }

        if self.native {
            reporter.spin("Checking", format!("{what} (native)"));
            // Each package on its own thread, with its own handle to the
            // database. The first failure in the order of the packages counts,
            // as if they were checked one after the other.
            let jobs: Vec<_> = worlds
                .iter()
                .map(|world| (db.clone(), world.detach()))
                .collect();
            let checked = first_error_in_order(jobs, |(db, world)| {
                let mut linked = world
                    .in_db(&db)
                    .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
                    .map_err(|err| format!("native check failed: {err}"))?;
                let roots = baml_cranelift::CompileRoots::root_package(&linked);
                crate::native_build::optimize_for_roots(
                    &mut linked,
                    &roots,
                    crate::project_session::CLI_OPT_LEVEL,
                );
                crate::native_build::check_native_readonly(&linked).map_err(|err| err.to_string())
            });
            if let Err(err) = checked {
                crate::reporter::print_error(format_args!("{err}"));
                return Ok(Outcome::new((), ExitCode::Failure));
            }
            reporter.finish("Finished", format!("checked {what} (native)"));
            return Ok(Outcome::ok(()));
        }

        reporter.finish("Finished", format!("checked {what}"));
        Ok(Outcome::ok(()))
    }
}

/// Runs `check` on every job at the same time. The error of the first job that
/// fails, in the order of `jobs`, whichever finished first.
fn first_error_in_order<T: Send, E: Send>(
    jobs: Vec<T>,
    check: impl Fn(T) -> Result<(), E> + Sync + Send,
) -> Result<(), E> {
    let results: Vec<Result<(), E>> = jobs.into_par_iter().map(check).collect();
    results.into_iter().collect()
}

/// The world `package` heads, admitted by its check
/// ([`CheckedWorld::check`]); a refused world has its errors rendered and the
/// command bails with `context`.
pub(crate) fn checked_world<'db>(
    diagnostics: &ProjectDiagnostics<'db>,
    package: SourceRoot,
    context: &str,
) -> Result<CheckedWorld<'db>> {
    CheckedWorld::check(diagnostics, package)
        .map_err(|refused| refused_world_error(diagnostics.db(), &refused, context))
}

/// Renders a refused world's errors and returns the command's error.
pub(crate) fn refused_world_error(
    db: &ProjectDatabase,
    refused: &WorldHasErrors,
    context: &str,
) -> anyhow::Error {
    let rendered = render_project_diagnostics(db, refused.errors());
    #[expect(
        clippy::print_stderr,
        reason = "a refused compile's diagnostics are the command's error output"
    )]
    {
        eprintln!("{rendered}");
    }
    anyhow::anyhow!("{context}")
}

/// `diagnostics`, where the first unknown name and the first unknown type of each
/// package that is there but not in `[dependencies]` say what to do.
fn with_undeclared_packages(
    diagnostics: &[Diagnostic],
    sources: &HashMap<FileId, String>,
    file_paths: &HashMap<FileId, PathBuf>,
) -> Vec<Diagnostic> {
    let mut given = HashSet::new();
    let mut packages = Packages::new(&NativeFiles);
    let mut advice_for = |diagnostic: &Diagnostic| {
        if !matches!(
            diagnostic.id,
            DiagnosticId::UnknownVariable | DiagnosticId::UnknownType
        ) {
            return None;
        }
        let span = diagnostic.primary_span()?;
        let written = sources
            .get(&span.file_id)?
            .get(span.range.start().into()..)?;
        // Only the start of a path can be a package.
        let (name, _) = written.split_once('.')?;
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let file = file_paths.get(&span.file_id)?;
        packages
            .undeclared(file, name)
            .filter(|advice| given.insert((diagnostic.id, advice.clone())))
    };
    diagnostics
        .iter()
        .map(|diagnostic| {
            let mut diagnostic = diagnostic.clone();
            if let Some(advice) = advice_for(&diagnostic) {
                let end = if diagnostic.message.ends_with('?') {
                    ""
                } else {
                    "."
                };
                diagnostic.message = format!("{}{end} {advice}", diagnostic.message);
            }
            diagnostic
        })
        .collect()
}

pub(crate) fn render_project_diagnostics(
    db: &ProjectDatabase,
    diagnostics: &[Diagnostic],
) -> String {
    // Sources and paths for every file in the database (workspace, stdlib):
    // a diagnostic in one file may carry related spans into another.
    let mut sources = HashMap::new();
    let mut file_paths = HashMap::new();
    let mut source_files = HashMap::new();
    for source_file in baml_db::baml_compiler2_hir::compiler2_all_files(db) {
        let file_id = source_file.file_id(db);
        sources.insert(file_id, source_file.text(db).to_string());
        file_paths.insert(file_id, db.file_location(source_file).to_path_buf());
        source_files.insert(file_id, source_file);
    }
    let diagnostics = &with_undeclared_packages(diagnostics, &sources, &file_paths)[..];
    let config = crate::output::diagnostic_render_config(
        diagnostics
            .iter()
            .filter_map(Diagnostic::primary_span)
            .filter_map(|span| file_paths.get(&span.file_id).map(PathBuf::as_path)),
    );
    // Colorized human output classifies the offending sources through the
    // same compiler classifier the editor uses; every other preset renders
    // plain, so the highlighting work is skipped entirely.
    let mut highlights = baml_db::baml_compiler_diagnostics::SourceHighlights::new();
    if config.color && config.format == render::DiagnosticFormat::Human {
        let file_ids = diagnostics
            .iter()
            .flat_map(|diagnostic| {
                diagnostic
                    .annotations
                    .iter()
                    .map(|annotation| annotation.span.file_id)
                    .chain(
                        diagnostic
                            .related_info
                            .iter()
                            .map(|related| related.span.file_id),
                    )
            })
            .collect::<HashSet<_>>();
        let highlighter = crate::paint::Highlighter::new(db);
        for file_id in file_ids {
            if let Some(source_file) = source_files.get(&file_id) {
                highlights.insert(file_id, highlighter.spans(*source_file));
            }
        }
    }
    let message_highlighter = crate::paint::MessageHighlighter::default();
    render::render_diagnostics_with_highlighters(
        diagnostics,
        &sources,
        &file_paths,
        &highlights,
        Some(&message_highlighter),
        &config,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_first_error_is_that_of_the_first_package() {
        // Later jobs fail sooner.
        let jobs: Vec<u64> = (0..8).collect();
        let checked = super::first_error_in_order(jobs, |job| {
            std::thread::sleep(std::time::Duration::from_millis(80 - job * 10));
            if job % 3 == 2 { Err(job) } else { Ok(()) }
        });
        assert_eq!(checked, Err(2));
        assert_eq!(
            super::first_error_in_order(vec![1, 2], |_| Ok::<(), u64>(())),
            Ok(())
        );
    }
}

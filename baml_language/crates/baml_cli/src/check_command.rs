use anyhow::Result;
use baml_db::{
    CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRoot, WorldHasErrors,
    baml_compiler_diagnostics::{Diagnostic, render},
};
use clap::Args;

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome},
    reporter::Reporter,
};

/// Check BAML source files for compiler errors.
///
/// Discovers the nearest BAML project from the search path, checks every
/// source file in that project, and prints compiler errors and warnings.
#[derive(Args, Debug)]
#[command(after_long_help = "\
Examples:
  Check the nearest project:
    baml check

  Check a specific project:
    baml check --project-dir ./my-project")]
pub struct CheckArgs {
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    /// Also verify native (Cranelift AOT) lowerability without writing any files
    /// or invoking Cargo.
    #[arg(long, help_heading = "Build options")]
    pub native: bool,
}

impl Command for CheckArgs {
    type Output = ();

    fn run(&self, cx: &CommandContext) -> Result<Outcome<()>> {
        let reporter = Reporter::new();
        let session = crate::project_session::ProjectSession::open(cx.project_dir.as_deref())?;
        if session.is_empty() {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                session.root().display()
            ));
            return Ok(Outcome::new((), ExitCode::Failure));
        }
        let file_count = session.file_count();
        let (db, package) = (&session.db, session.package);

        reporter.spin("Checking", format!("{file_count} file(s)"));
        let diagnostics = ProjectDiagnostics::collect(db);
        if !diagnostics.is_empty() {
            let rendered = render_project_diagnostics(db, &diagnostics);
            #[allow(clippy::print_stderr)]
            {
                eprintln!("{rendered}");
            }
        }

        // Every diagnostic is rendered above; the world's check is the verdict.
        let Ok(world) = CheckedWorld::check(&diagnostics, package) else {
            return Ok(Outcome::new((), ExitCode::Failure));
        };

        if self.native {
            reporter.spin("Checking", format!("{file_count} file(s) (native)"));
            let linked = match world.compile_linked_mir(crate::project_session::CLI_OPT_LEVEL) {
                Ok(linked) => linked,
                Err(err) => {
                    crate::reporter::print_error(format_args!("native check failed: {err}"));
                    return Ok(Outcome::new((), ExitCode::Failure));
                }
            };
            if let Err(err) = crate::native_build::check_native_readonly(db, package, &linked) {
                crate::reporter::print_error(format_args!("{err}"));
                return Ok(Outcome::new((), ExitCode::Failure));
            }
            reporter.finish("Finished", format!("checked {file_count} file(s) (native)"));
            return Ok(Outcome::ok(()));
        }

        reporter.finish("Finished", format!("checked {file_count} file(s)"));
        Ok(Outcome::ok(()))
    }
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

pub(crate) fn render_project_diagnostics(
    db: &ProjectDatabase,
    diagnostics: &[Diagnostic],
) -> String {
    // Sources and paths for every file in the database (workspace, stdlib):
    // a diagnostic in one file may carry related spans into another.
    let mut sources = std::collections::HashMap::new();
    let mut file_paths = std::collections::HashMap::new();
    let mut source_files = std::collections::HashMap::new();
    for source_file in baml_db::baml_compiler2_hir::compiler2_all_files(db) {
        let file_id = source_file.file_id(db);
        sources.insert(file_id, source_file.text(db).to_string());
        file_paths.insert(file_id, source_file.path(db));
        source_files.insert(file_id, source_file);
    }
    let config = crate::output::diagnostic_render_config();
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
            .collect::<std::collections::HashSet<_>>();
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

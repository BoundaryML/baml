//! The standard library is one set of declarations with two provenances: its
//! sources, and the interfaces compiled from them, which a running program
//! compiles against. A program means the same against either, so it gets the
//! same diagnostics.

use std::{collections::HashMap, path::Path};

use baml_base::SourceRootKind;
use baml_compiler_diagnostics::Severity;
use baml_db::{
    ProjectDatabase, SourceRootSpec,
    dynamic::{DynamicPackage, testing::request},
    stdlib_prefix::OptLevel,
    testing::{TestDbExt, check_user_files},
};
use rayon::iter::{IntoParallelIterator, ParallelIterator};

use crate::corpus::{baml_src_dir, collect_baml_files};

type Files = Vec<(String, String)>;

/// How a refused program's diagnostics differ between the two provenances.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Differs {
    /// Both report the error, in other words.
    Message,
    /// Only the sources report it.
    OnlyFromSources,
}

/// Refused programs whose diagnostics do differ, by project and code. None is
/// about finding an implementation: each is a check that only the declarations
/// in the sources get. An entry that no longer differs in its way fails the
/// test.
const KNOWN: [(&str, &str, Differs); 4] = [
    // An overlap with a served implementation names it in the message, there
    // being no source to point to.
    ("cleanup_interface_blanket_impl", "E0132", Differs::Message),
    ("panic_interface_blanket_impl", "E0132", Differs::Message),
    // The signature an exported method is shown with does not name `self`.
    ("cleanup_interface_signatures", "E0120", Differs::Message),
    ("unit_type", "E0120", Differs::Message),
];

/// Every `.baml` file under `dir`, by its path from there.
fn baml_files(dir: &Path) -> Files {
    let mut files = Vec::new();
    collect_baml_files(dir, dir, &mut files);
    files.sort();
    files
}

/// The diagnostics on the user's files, one line each, from a database that
/// has only the standard library. Secondary spans are left out:
/// one that points into the standard library has no file to point to when only
/// the interfaces are there.
fn diagnostics(mut db: ProjectDatabase, files: &Files) -> Vec<String> {
    db.add_source_root(SourceRootSpec::new(".", SourceRootKind::Workspace))
        .expect("the database has no workspace yet");
    let paths: HashMap<_, _> = files
        .iter()
        .map(|(path, text)| (db.file(path, text).file_id(&db), path))
        .collect();
    let mut lines: Vec<String> = check_user_files(&db)
        .iter()
        .filter_map(|diagnostic| {
            let at = match diagnostic.primary_span() {
                Some(span) => format!("{}:{:?}", paths.get(&span.file_id)?, span.range),
                None => String::new(),
            };
            let severity = match diagnostic.severity {
                Severity::Error => "error",
                _ => "other",
            };
            Some(format!(
                "{at} {severity} {}: {}",
                diagnostic.code(),
                diagnostic.message_with_primary_label()
            ))
        })
        .collect();
    lines.sort();
    lines
}

/// What the two provenances disagree on: `-` is said only against the sources
/// and `+` only against the interfaces.
fn disagreements(files: &Files) -> Vec<String> {
    let mut source = ProjectDatabase::new();
    source.ensure_stdlib_sources();
    let mut served = ProjectDatabase::new();
    served.ensure_precompiled_stdlib(&crate::stdlib_prefix::prefix().interfaces);
    let (source, served) =
        rayon::join(|| diagnostics(source, files), || diagnostics(served, files));
    let only = |sign: &str, these: &[String], those: &[String]| -> Vec<String> {
        these
            .iter()
            .filter(|line| !those.contains(line))
            .map(|line| format!("{sign} {line}"))
            .collect()
    };
    let mut out = only("-", &source, &served);
    out.extend(only("+", &served, &source));
    out
}

#[test]
fn a_spawn_modifier_of_the_stdlib_applies_in_a_running_program() {
    let source = "function run(t: baml.spawn.CancelToken) -> int {
    let f = spawn with t { 1 };
    await f
}";
    let package = DynamicPackage::load(&request("app", &[("main.baml", source)]))
        .and_then(|package| package.compile(OptLevel::One));
    if let Err(diagnostics) = package {
        panic!("{diagnostics:#?}");
    }
}

#[test]
fn an_overlap_with_a_stdlib_implementation_is_refused_in_a_running_program() {
    let source = "class Mine {}
implement<T> baml.panics.Panic for T {}";
    let package = DynamicPackage::load(&request("app", &[("main.baml", source)]))
        .and_then(|package| package.compile(OptLevel::One));
    let Err(diagnostics) = package else {
        panic!("the overlap is accepted");
    };
    assert!(
        diagnostics.iter().any(|it| it.code == "E0132"),
        "{diagnostics:#?}"
    );
}

#[test]
fn the_corpus_has_the_same_diagnostics_against_the_stdlib_interfaces() {
    let files = baml_files(&baml_src_dir());
    assert!(files.len() > 500, "found the corpus: {}", files.len());
    let differ = disagreements(&files);
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

#[test]
fn refused_programs_have_the_same_diagnostics_against_the_stdlib_interfaces() {
    let projects = Path::new(env!("CARGO_MANIFEST_DIR")).join("projects/diagnostic_errors");
    let projects: Vec<_> = std::fs::read_dir(projects)
        .expect("read the projects")
        .map(|entry| entry.expect("read a project").path())
        .collect();
    assert!(
        projects.len() > 100,
        "found the projects: {}",
        projects.len()
    );
    let differ: Vec<(String, String)> = projects
        .into_par_iter()
        .flat_map(|project| {
            let name = project.file_name().expect("a name").to_string_lossy();
            disagreements(&baml_files(&project))
                .into_iter()
                .map(|line| (name.clone().into_owned(), line))
                .collect::<Vec<_>>()
        })
        .collect();
    let is = |(project, line): &(String, String), (known, code, _): &(&str, &str, Differs)| {
        project == known && line.contains(&format!(" {code}: "))
    };
    for known in &KNOWN {
        let said = |sign: &str| {
            differ
                .iter()
                .any(|this| is(this, known) && this.1.starts_with(sign))
        };
        let (project, code, how) = known;
        assert!(
            said("- ") && said("+ ") == (*how == Differs::Message),
            "{project} {code} no longer differs as `KNOWN` says: {differ:#?}"
        );
    }
    let mut differ: Vec<String> = differ
        .iter()
        .filter(|this| !KNOWN.iter().any(|known| is(this, known)))
        .map(|(project, line)| format!("{project}: {line}"))
        .collect();
    differ.sort();
    assert!(
        differ.is_empty(),
        "{} differ:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

use std::{collections::HashMap, path::PathBuf};

use baml_compiler_diagnostics::{Diagnostic, DiagnosticPhase};
use baml_db::{FileId, ProjectDatabase, SourceFile, SourceRootKind};
use baml_syntax::nodes::FileTree;

pub use crate::engine::{TestDbExt, db_with_root};

pub fn sources_to_render(
    db: &ProjectDatabase,
    files: &[SourceFile],
) -> (HashMap<FileId, String>, HashMap<FileId, PathBuf>) {
    files
        .iter()
        .map(|&file| {
            let path = match file.source_root(db).kind(db) {
                SourceRootKind::Stdlib => db.file_location(file),
                SourceRootKind::Workspace
                | SourceRootKind::Dependency
                | SourceRootKind::Dynamic => file.path(db).as_path(),
            };
            let id = file.file_id(db);
            ((id, file.text(db).to_string()), (id, path.to_path_buf()))
        })
        .unzip()
}

pub fn assert_diagnostic_spans_exclude_trivia(
    project: &str,
    diagnostics: &[Diagnostic],
    sources: &HashMap<FileId, String>,
) {
    let phase_name = |phase: DiagnosticPhase| match phase {
        DiagnosticPhase::Parse => "parse",
        DiagnosticPhase::Hir => "hir",
        DiagnosticPhase::Validation => "validation",
        DiagnosticPhase::Type => "type",
    };

    let mut violations = Vec::new();
    for diag in diagnostics {
        for ann in &diag.annotations {
            let Some(src) = sources.get(&ann.span.file_id) else {
                continue;
            };
            let start: usize = u32::from(ann.span.range.start()) as usize;
            let end: usize = u32::from(ann.span.range.end()) as usize;
            if start >= end {
                continue;
            }
            let Some(covered) = src.get(start..end) else {
                continue;
            };
            let leading = covered.chars().next().is_some_and(char::is_whitespace);
            let trailing = covered.chars().next_back().is_some_and(char::is_whitespace);
            if leading || trailing {
                let edge = match (leading, trailing) {
                    (true, true) => "leading+trailing",
                    (true, false) => "leading",
                    (false, true) => "trailing",
                    (false, false) => unreachable!(),
                };
                violations.push(format!(
                    "  [{}] {} span has {} whitespace: {covered:?} (bytes {start}..{end})\n      {}",
                    phase_name(diag.phase),
                    diag.code(),
                    edge,
                    diag.message,
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "project '{project}': {} diagnostic span(s) include leading/trailing whitespace.\n\
         Diagnostic spans must tightly cover the construct: build them from node and token \
         ranges of the typed tree instead of raw offset arithmetic.\n{}",
        violations.len(),
        violations.join("\n"),
    );
}

pub fn assert_tree_is_lossless(tree: &FileTree, original: &str) {
    let reconstructed: String = tree
        .tokens()
        .iter()
        .map(|idx| tree.token_text(idx))
        .collect();
    assert_eq!(
        reconstructed, original,
        "Tree is not lossless: reconstruction doesn't match original"
    );
}

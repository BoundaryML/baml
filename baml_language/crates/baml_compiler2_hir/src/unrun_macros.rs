//! Macros that have no result.

use baml_base::{SourceFile, SourceRoot, SourceRootKind};
use baml_compiler2_ast::LoweringDiagnostic;

use crate::{file_semantic_index, package::visible_packages};

/// Whether a macro that was not run can be why a name is missing in `package`: one
/// of its own, or one of a package it can see. The reason is then an error in one
/// of these packages, and an unresolved name may only be a consequence of it.
#[salsa::tracked]
pub fn has_unrun_macros_in_reach(db: &dyn crate::Db, package: SourceRoot) -> bool {
    let files = || {
        visible_packages(db, package)
            .iter()
            .filter(|root| root.kind(db) != SourceRootKind::Stdlib)
            .flat_map(|root| root.files(db))
            .copied()
    };
    files().any(|file| has_unrun_macro(db, file)) && files().any(|file| has_reason(db, file))
}

/// Whether a macro of `file` has no result.
fn has_unrun_macro(db: &dyn crate::Db, file: SourceFile) -> bool {
    let text = file.text(db);
    let is_taken_away = file
        .expansion(db)
        .as_ref()
        .is_some_and(|expansion| expansion.has_unrun || !expansion.failures.is_empty());
    is_taken_away || (text.contains("#[") && has_reason(db, file))
}

/// Whether `file` has an error that keeps macros from being run.
fn has_reason(db: &dyn crate::Db, file: SourceFile) -> bool {
    let has_failure = file
        .expansion(db)
        .as_ref()
        .is_some_and(|expansion| !expansion.failures.is_empty());
    let is_unexpanded = || {
        let extra = &file_semantic_index(db, file).extra;
        extra.as_ref().is_some_and(|extra| {
            (extra.lowering_diagnostics.iter())
                .any(|error| matches!(error, LoweringDiagnostic::UnexpandedMacro { .. }))
        })
    };
    has_failure || !baml_parser::typed_parse_errors(db, file).is_empty() || is_unexpanded()
}

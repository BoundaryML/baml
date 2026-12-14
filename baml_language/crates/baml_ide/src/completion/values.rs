//! Expression position: the names and keywords that can start a value.
//!
//! The names come from [`baml_compiler2_hir::resolve::names_in_scope_at`],
//! the enumeration counterpart of the resolver — so what is offered is what
//! would resolve, shadowing included, and nothing here re-walks a scope
//! chain.

use baml_base::SourceFile;
use baml_compiler2_hir::resolve::{ScopeName, ScopeNameKind, names_in_scope_at};
use text_size::TextSize;

use super::completions::Completions;
use crate::symbols;

/// Keywords that can begin an expression or a statement inside a body.
///
/// The list is the language's, not a guess: each of these opens a form the
/// grammar accepts here. Declaration keywords (`class`, `function`, …) are
/// an item-position matter and are not offered inside a body.
const EXPRESSION_KEYWORDS: &[&str] = &[
    "let", "const", "if", "else", "match", "for", "while", "return", "throw", "catch", "spawn",
    "await", "defer", "break", "continue", "true", "false", "null",
];

pub(crate) fn complete(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    out: &mut Completions<'_>,
) {
    complete_names(db, file, offset, out, |_| true);

    for keyword in EXPRESSION_KEYWORDS {
        out.add_keyword(keyword);
    }

    // A builtin alias is a legal expression ROOT — `int.max_value()`,
    // `string.from(x)` — the value-side analogue of a package name: the
    // bare word is not a value, but a qualifier the next `.` resolves
    // through the type rung.
    for builtin in baml_type::BuiltinTypeName::all() {
        if matches!(
            builtin,
            baml_type::BuiltinTypeName::Primitive(_)
                | baml_type::BuiltinTypeName::Media(_)
                | baml_type::BuiltinTypeName::Json
        ) {
            out.add_builtin_type(builtin.alias());
        }
    }
}

pub(crate) fn complete_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    out: &mut Completions<'_>,
    mut keep: impl FnMut(&ScopeName<'db>) -> bool,
) {
    for entry in names_in_scope_at(db, file, offset) {
        if let ScopeNameKind::Item(def) = &entry.kind
            && !symbols::offered_in_completion(db, &entry.name, *def)
        {
            continue;
        }
        if keep(&entry) {
            out.add_scope_name(&entry);
        }
    }
}

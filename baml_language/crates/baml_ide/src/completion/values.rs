use baml_base::SourceFile;
use baml_compiler2_hir::resolve::{ScopeName, ScopeNameKind, names_in_scope_at};
use baml_words::SCOPE;
use text_size::TextSize;

use super::completions::Completions;
use crate::symbols;

const EXPRESSION_KEYWORDS: &[&str] = &[
    "let", "const", "if", "else", "match", "for", "while", "return", "throw", "catch", "spawn",
    "await", SCOPE, "defer", "break", "continue", "true", "false", "null",
];

pub(crate) fn complete(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    out: &mut Completions<'_>,
) {
    complete_names(db, names_in_scope_at(db, file, offset), out);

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

/// Offer each of `names` that completion does not hide.
pub(super) fn complete_names(
    db: &dyn baml_compiler2_hir::Db,
    names: Vec<ScopeName<'_>>,
    out: &mut Completions<'_>,
) {
    for entry in names {
        if let ScopeNameKind::Item(def) = &entry.kind
            && !symbols::offered_in_completion(db, &entry.name, *def)
        {
            continue;
        }
        out.add_scope_name(&entry);
    }
}

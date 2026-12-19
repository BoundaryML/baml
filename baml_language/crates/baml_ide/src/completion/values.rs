use baml_base::SourceFile;
use baml_compiler2_hir::resolve::{ScopeName, ScopeNameKind, names_in_scope_at};
use text_size::TextSize;

use super::completions::Completions;
use crate::symbols;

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

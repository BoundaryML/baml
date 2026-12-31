use baml_base::SourceFile;
use baml_compiler2_hir::resolve::type_names_in_scope_at;
use text_size::TextSize;

use super::completions::Completions;

pub(crate) fn complete(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    out: &mut Completions<'_>,
) {
    super::values::complete_names(db, type_names_in_scope_at(db, file, offset), out);

    for builtin in baml_type::BuiltinTypeName::all() {
        out.add_builtin_type(builtin.alias());
    }
}

//! What a `macro function` takes and returns.

use baml_base::{LangPackage, Name, SourceFile, Span};
use baml_compiler_diagnostics::{Diagnostic, DiagnosticId};
use baml_compiler2_ast::FunctionOrigin;
use baml_compiler2_hir::{
    Db,
    item_data::{file_functions, function_data, function_source_map},
    package::lang_roots,
};
use baml_compiler2_hir_ty::{json_attrs::flat_members, lower::function_signature};
use baml_type::{DeclName, Ty};

/// The macros of `file` that cannot be on any declaration, and those that do not
/// return declarations.
pub(crate) fn errors(db: &dyn Db, file: SourceFile) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let Some(root) = lang_roots(db).get(LangPackage::Baml) else {
        return out;
    };
    let item = DeclName::in_root(root, vec![Name::new("ast")], Name::new("Item"));
    for &function in file_functions(db, file) {
        let data = function_data(db, function);
        if data.metadata.origin != FunctionOrigin::Macro {
            continue;
        }
        let items = flat_members(db, &Ty::TypeAlias(item.clone()));
        let signature = function_signature(db, function);
        let spans = function_source_map(db, function);
        let mut error = |range, message: &str| {
            out.push(
                Diagnostic::error(DiagnosticId::MacroError, message)
                    .with_primary_span(Span::new(file.file_id(db), range)),
            );
        };

        // Another error says what is wrong with a type that is broken.
        let is_item = |ty: &Ty| baml_type::contains_error(ty) || items.contains(ty);
        match (signature.params.first(), data.params.first()) {
            (Some(param), Some(written)) => {
                if !flat_members(db, &param.ty).iter().any(is_item) {
                    error(
                        (written.type_ref).map_or(spans.name_span, |id| spans.type_refs.span(id)),
                        "the first parameter of a macro is the declaration that it is on, like \
                         `baml.ast.Function`",
                    );
                }
            }
            _ => error(
                spans.name_span,
                "a macro needs a parameter for the declaration that it is on, like \
                 `f: baml.ast.Function`",
            ),
        }

        let is_list_of_items = |ty: &Ty| match ty {
            Ty::List(element) => flat_members(db, element).iter().all(is_item),
            _ => baml_type::contains_error(ty),
        };
        if !flat_members(db, &signature.ret)
            .iter()
            .all(is_list_of_items)
        {
            error(
                (data.return_type).map_or(spans.name_span, |id| spans.type_refs.span(id)),
                "a macro returns a list of declarations, like `baml.ast.Item[]`",
            );
        }
    }
    out
}

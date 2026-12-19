use baml_base::SourceFile;
use baml_compiler2_hir::contributions::Definition;
use baml_compiler2_hir_ty::method_resolution::MemberDecl;

use crate::info;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MemberForm {
    Instance,
    Qualified,
}

pub(super) fn member(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    decl: &MemberDecl<'_>,
    form: MemberForm,
) -> (Option<String>, Option<String>) {
    use baml_compiler2_hir::loc::DeclRef;
    use baml_compiler2_hir_ty::extern_loc::{extern_class_row, extern_function_row};

    let style = match form {
        MemberForm::Instance => info::instance_completion_sig_style(),
        MemberForm::Qualified => info::method_sig_style(),
    };
    match decl {
        MemberDecl::Method(DeclRef::Source(function)) => {
            let data = baml_compiler2_hir::item_data::function_data(db, *function);
            let signature =
                info::resolved_function_sig_parts(db, *function, None).render(db, file, style);
            (Some(signature), data.docstring.clone())
        }
        MemberDecl::Method(DeclRef::External(function)) => {
            let signature =
                crate::render::FnSigParts::of_exported(extern_function_row(db, *function))
                    .render(db, file, style);
            (Some(signature), None)
        }
        MemberDecl::EnumVariant {
            enum_loc: DeclRef::Source(enum_loc),
            index,
        } => {
            let data = baml_compiler2_hir::item_data::enum_data(db, *enum_loc);
            (
                Some(data.name.as_str().to_string()),
                data.variants
                    .get(*index)
                    .and_then(|variant| variant.docstring.clone()),
            )
        }
        MemberDecl::EnumVariant {
            enum_loc: DeclRef::External(enum_loc),
            ..
        } => (Some(enum_loc.head(db).name().as_str().to_string()), None),
        MemberDecl::ClassField {
            class: DeclRef::Source(class),
            index,
        } => {
            let data = baml_compiler2_hir::item_data::class_data(db, *class);
            let ty = baml_compiler2_hir_ty::lower::resolve_class_fields(db, *class)
                .get(*index)
                .map(|(_, ty, _)| crate::render::display_ty_canonical_for_file(db, file, ty));
            (
                ty,
                data.fields
                    .get(*index)
                    .and_then(|field| field.docstring.clone()),
            )
        }
        MemberDecl::ClassField {
            class: DeclRef::External(class),
            index,
        } => {
            let field = extern_class_row(db, *class).body.fields().get(*index);
            (
                field.map(|(_, ty, _)| crate::render::display_ty_canonical_for_file(db, file, ty)),
                field.and_then(|(_, _, attrs)| attrs.docstring.clone()),
            )
        }
        MemberDecl::InterfaceField {
            interface: DeclRef::Source(interface),
            index,
        } => {
            let data = baml_compiler2_hir::item_data::interface_data(db, *interface);
            (
                None,
                data.fields
                    .get(*index)
                    .and_then(|field| field.docstring.clone()),
            )
        }
        MemberDecl::InterfaceField {
            interface: DeclRef::External(interface),
            index,
        } => (
            None,
            baml_compiler2_hir_ty::extern_loc::extern_interface_row(db, *interface)
                .fields
                .get(*index)
                .and_then(|(_, _, attrs)| attrs.docstring.clone()),
        ),
    }
}

pub(super) fn definition(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    def: &Definition<'_>,
) -> (Option<String>, Option<String>) {
    match def {
        Definition::Function(function) => {
            let data = baml_compiler2_hir::item_data::function_data(db, *function);
            let signature = info::resolved_function_sig_parts(db, *function, None).render(
                db,
                file,
                info::method_sig_style(),
            );
            (Some(signature), data.docstring.clone())
        }
        other => (Some(other.kind().as_str().to_string()), None),
    }
}

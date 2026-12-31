use baml_base::SourceFile;
use baml_compiler2_hir::{contributions::Definition, resolve::NamespaceMemberKind};
use baml_compiler2_hir_ty::method_resolution::MemberDecl;

use super::{
    completions::Completions,
    context::{DotTarget, PathKind},
    render::MemberForm,
};
use crate::symbols;

pub(crate) fn complete(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    target: &DotTarget<'_>,
    kind: PathKind,
    out: &mut Completions<'_>,
) {
    match target {
        DotTarget::Value { owner, receiver } => {
            if kind == PathKind::Type {
                return;
            }
            if let Some(elements) = crate::resolve::tuple_slots(db, receiver) {
                for (slot, ty) in elements.iter().enumerate() {
                    out.add_tuple_slot(slot, ty);
                }
            }
            for candidate in baml_compiler2_hir_ty::ide::members_for_receiver(db, *owner, receiver)
            {
                if candidate.is_static {
                    continue;
                }
                out.add_member(&candidate, MemberForm::Instance);
            }
        }
        DotTarget::Type(definition) => {
            let viewer = baml_compiler2_hir::file_package::file_package(db, file).root;
            for candidate in baml_compiler2_hir_ty::ide::members_for_type(db, viewer, *definition) {
                if kind == PathKind::Type
                    && !matches!(candidate.decl, MemberDecl::EnumVariant { .. })
                {
                    continue;
                }
                out.add_member(&candidate, MemberForm::Qualified);
            }
        }
        DotTarget::Namespace(members) => {
            for member in members {
                if let NamespaceMemberKind::Item(def) = &member.kind {
                    if !symbols::offered_in_completion(db, &member.name, *def) {
                        continue;
                    }
                    if kind == PathKind::Type && !is_type_definition(*def) {
                        continue;
                    }
                }
                out.add_namespace_member(member);
            }
        }
    }
}

fn is_type_definition(def: Definition<'_>) -> bool {
    use baml_compiler2_hir::contributions::DefinitionKind;
    matches!(
        def.kind(),
        DefinitionKind::Class
            | DefinitionKind::Enum
            | DefinitionKind::Interface
            | DefinitionKind::TypeAlias
    )
}

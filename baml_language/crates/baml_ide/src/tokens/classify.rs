use baml_base::SourceFile;
use baml_compiler2_hir::{
    contributions::{Definition, DefinitionKind},
    resolve::ResolvedName,
    semantic_index::DefinitionSite,
};
use baml_compiler2_hir_ty::infer::MemberResolution;

use super::{ModifierSet, SemanticTokenType};

pub(super) fn classify_primitive(name: &str) -> Option<(SemanticTokenType, ModifierSet)> {
    baml_type::BuiltinTypeName::from_alias(name)
        .map(|_| (SemanticTokenType::Type, ModifierSet::DEFAULT_LIBRARY))
}

pub(super) fn namespace_class(is_builtin: bool) -> (SemanticTokenType, ModifierSet) {
    let modifiers = if is_builtin {
        ModifierSet::DEFAULT_LIBRARY
    } else {
        ModifierSet::empty()
    };
    (SemanticTokenType::Namespace, modifiers)
}

/// The base token type for a definition kind.
///
/// Mirrors `baml_cli::paint::kind_style` so terminal `describe` highlighting and
/// LSP semantic tokens agree on the palette.
pub(super) fn token_type_for_kind(kind: DefinitionKind) -> SemanticTokenType {
    use DefinitionKind as K;
    use SemanticTokenType as T;
    match kind {
        K::Class => T::Class,
        K::Enum => T::Enum,
        K::Interface => T::Interface,
        K::TypeAlias | K::AssociatedType => T::Type,
        K::Function => T::Function,
        K::Method => T::Method,
        K::Field => T::Property,
        K::Variant => T::EnumMember,
        K::Parameter => T::Parameter,
        K::Global | K::Binding => T::Variable,
    }
}

/// Classify a name or path written in `file`, by what it resolved to. An item
/// of another package is flagged `defaultLibrary`, as [`namespace_class`]
/// flags its namespaces.
///
/// Returns `None` for unresolved names so the walker can fall back to a neutral
/// classification rather than guessing.
pub(super) fn classify_resolved(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    resolved: &ResolvedName<'_>,
) -> Option<(SemanticTokenType, ModifierSet)> {
    match resolved {
        ResolvedName::Local {
            definition_site, ..
        } => {
            let token_type = match definition_site {
                DefinitionSite::Parameter(_) | DefinitionSite::CatchBinding(_) => {
                    SemanticTokenType::Parameter
                }
                DefinitionSite::Statement(_) | DefinitionSite::PatternBinding(_) => {
                    SemanticTokenType::Variable
                }
            };
            Some((token_type, ModifierSet::empty()))
        }
        ResolvedName::Item(def) => {
            let modifiers = if def.file(db).source_root(db) != file.source_root(db) {
                ModifierSet::DEFAULT_LIBRARY
            } else if matches!(def, Definition::Global(_)) {
                ModifierSet::READONLY
            } else {
                ModifierSet::empty()
            };
            Some((token_type_for_definition(*def), modifiers))
        }
        ResolvedName::Unknown => None,
    }
}

pub(super) fn token_type_for_definition(def: Definition<'_>) -> SemanticTokenType {
    token_type_for_kind(def.kind())
}

pub(super) fn classify_member(res: &MemberResolution<'_>) -> (SemanticTokenType, ModifierSet) {
    use MemberResolution as M;
    use SemanticTokenType as T;
    let token_type = match res {
        M::Field { .. } | M::InterfaceVirtualField { .. } => T::Property,
        M::Variant { .. } => T::EnumMember,
        M::Free { .. } => T::Function,
        M::Method { .. } => T::Method,
    };
    (token_type, ModifierSet::empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_type_spellings_come_from_the_language_registry() {
        for name in [
            "int",
            "bigint",
            "float",
            "string",
            "bool",
            "null",
            "uint8array",
            "image",
            "audio",
            "video",
            "pdf",
            "json",
            "void",
            "never",
            "unknown",
        ] {
            assert_eq!(
                classify_primitive(name),
                Some((SemanticTokenType::Type, ModifierSet::DEFAULT_LIBRARY)),
                "{name}"
            );
        }
        for name in ["map", "bytes", "Map", "str", "String", ""] {
            assert_eq!(classify_primitive(name), None, "{name}");
        }
    }
}

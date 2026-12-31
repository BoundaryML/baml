//! Map a resolved entity to a semantic token type + modifiers.
//!
//! BAML's analog of rust-analyzer's `highlight_def`: classification is driven by
//! what a name *resolves to*, never by syntactic context — and the type system is
//! not consulted here, only resolution facts. A reference is classified the same
//! way as its definition; the caller adds `ModifierSet::DECLARATION` at
//! definition sites.

use baml_base::SourceFile;
use baml_compiler2_hir::{
    contributions::{Definition, DefinitionKind},
    resolve::ResolvedName,
    semantic_index::DefinitionSite,
};
use baml_compiler2_hir_ty::infer::MemberResolution;

use super::{ModifierSet, SemanticTokenType};

/// Classify a name iff it is a builtin type spelling (`string`, `int`, `json`,
/// ...): a `defaultLibrary` `Type`. Driven by [`baml_type::BuiltinTypeName`] —
/// the compiler's own registry of builtin type names — so the set can never
/// drift from the language. Used for both type-position names and
/// value-position path roots (`string.from(...)`), so a builtin is highlighted
/// identically wherever it appears.
pub(super) fn classify_primitive(name: &str) -> Option<(SemanticTokenType, ModifierSet)> {
    baml_type::BuiltinTypeName::from_alias(name)
        .map(|_| (SemanticTokenType::Type, ModifierSet::DEFAULT_LIBRARY))
}

/// A namespace classification, flagged `defaultLibrary` when it belongs to a
/// builtin / dependency package (`baml`, ...) rather than the file's own
/// package. Shared by value-position (path roots/tails) and type-position
/// (`type_run`) so a namespace is highlighted identically wherever it appears.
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
        K::Let | K::Binding => T::Variable,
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
                // Function parameters and catch bindings highlight as parameters.
                DefinitionSite::Parameter(_) | DefinitionSite::CatchBinding(_) => {
                    SemanticTokenType::Parameter
                }
                // `let` bindings and pattern bindings are both plain variables.
                DefinitionSite::Statement(_) | DefinitionSite::PatternBinding(_) => {
                    SemanticTokenType::Variable
                }
            };
            Some((token_type, ModifierSet::empty()))
        }
        ResolvedName::Item(def) => {
            let modifiers = if def.file(db).source_root(db) != file.source_root(db) {
                ModifierSet::DEFAULT_LIBRARY
            } else if matches!(def, Definition::Let(_)) {
                // A global variable (or client) is a binding that cannot be
                // reassigned: a `readonly` variable, like a constant.
                ModifierSet::READONLY
            } else {
                ModifierSet::empty()
            };
            Some((token_type_for_definition(*def), modifiers))
        }
        ResolvedName::Unknown => None,
    }
}

/// The base token type for a resolved top-level definition.
pub(super) fn token_type_for_definition(def: Definition<'_>) -> SemanticTokenType {
    token_type_for_kind(def.kind())
}

/// Classify a member access / path segment resolution: by dispatch MODE,
/// whichever lane the declaration lives in.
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
        // Every builtin spelling the language defines classifies as a
        // `defaultLibrary` type...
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
        // ...and nothing else does — names outside the registry stay neutral
        // instead of being guessed off a hand-maintained list.
        for name in ["map", "bytes", "Map", "str", "String", ""] {
            assert_eq!(classify_primitive(name), None, "{name}");
        }
    }
}

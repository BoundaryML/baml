//! Generator-independent normalization for [`CodegenTy`].

use std::fmt;

use crate::{CodegenTy, Freshness, Ty};

impl CodegenTy {
    /// Normalize a compiler type at the code-generation boundary.
    ///
    /// The codegen family deliberately preserves nominal aliases and generic
    /// type variables and SAP/streaming attributes. This pass canonicalizes
    /// structure recursively, including inside generic arguments, interfaces,
    /// functions, futures, lists, and maps.
    #[must_use]
    pub fn canonicalize(self) -> Self {
        match self {
            Self::Literal(literal, _) => Self::Literal(literal, Freshness::Regular),
            Self::Union(members) => canonical_union(members),
            mut other => {
                other.visit_children_mut(&mut |child| {
                    *child = std::mem::replace(child, Self::Never).canonicalize();
                });
                other
            }
        }
    }
}

impl<N: Clone> CodegenTy<N> {
    /// True if this is the unit type — the type with exactly one value, which
    /// source spells `null` or `void`. A generator keys on this where the host
    /// language has a dedicated "returns nothing" form (`void`, a lone `error`,
    /// `Runnable`): a unit result carries no information, so a function or
    /// callback returning it takes that form. A type that merely *admits* the
    /// unit value (`int?`) is not unit.
    pub fn is_unit(&self) -> bool {
        matches!(self, Self::Null)
    }
}

fn canonical_union(members: Box<[CodegenTy]>) -> CodegenTy {
    let mut canonical = Vec::new();
    for member in members {
        match member.canonicalize() {
            CodegenTy::Union(nested) => {
                for nested_member in nested {
                    push_canonical_member(&mut canonical, nested_member);
                }
            }
            member => push_canonical_member(&mut canonical, member),
        }
    }

    if let Some(null_index) = canonical
        .iter()
        .position(|member| matches!(member, CodegenTy::Null))
    {
        let null = canonical.remove(null_index);
        canonical.push(null);
    }

    match canonical.len() {
        0 => CodegenTy::Never,
        1 => canonical.pop().expect("singleton union has one member"),
        _ => CodegenTy::Union(canonical.into()),
    }
}

fn push_canonical_member(canonical: &mut Vec<CodegenTy>, member: CodegenTy) {
    if !canonical.contains(&member) {
        canonical.push(member);
    }
}

/// `ty` with each media leaf as what it names in the compiler's members,
/// none of which carry media: a kind as its `baml.media` class, and media of
/// any kind as the interface those classes implement.
fn without_media(ty: &CodegenTy) -> CodegenTy {
    match ty {
        CodegenTy::Media(kind) => match kind.concrete() {
            Some(kind) => CodegenTy::Class(
                crate::TypeName::of_lang_item(kind.wrapper_class()),
                Box::new([]),
            ),
            None => CodegenTy::Interface(
                crate::TypeName::from_dotted_path(crate::MediaKind::INTERFACE_NAME),
                Box::new([]),
                Box::new([]),
            ),
        },
        _ => ty.map_children(&mut without_media),
    }
}

/// `ty` read as another member. Every member writes the master's
/// discriminants and payloads, so a codegen type with no media leaf reads
/// back as the same type of any wider member.
fn reinterpret<T: borsh::BorshDeserialize>(ty: &CodegenTy) -> T {
    let bytes = borsh::to_vec(&without_media(ty)).expect("a type serializes");
    T::try_from_slice(&bytes).expect("a codegen type without media is a type of every wider member")
}

impl From<&CodegenTy> for Ty<crate::TypeName> {
    fn from(ty: &CodegenTy) -> Self {
        reinterpret(ty)
    }
}

impl From<CodegenTy> for Ty<crate::TypeName> {
    fn from(ty: CodegenTy) -> Self {
        reinterpret(&ty)
    }
}

impl From<&CodegenTy> for crate::RuntimeTy<crate::TypeName> {
    fn from(ty: &CodegenTy) -> Self {
        reinterpret(ty)
    }
}

impl fmt::Display for CodegenTy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Ty::<crate::TypeName>::from(self).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use crate::{CodegenFunctionParamTy, CodegenTy, FunctionParamMode, Name, TypeName};

    fn nullable_string_with_repeated_nulls() -> CodegenTy {
        CodegenTy::Union(Box::new([
            CodegenTy::Null,
            CodegenTy::Union(Box::new([CodegenTy::String, CodegenTy::Null])),
            CodegenTy::Null,
        ]))
    }

    #[test]
    fn canonicalization_is_recursive_in_every_container() {
        let ty = CodegenTy::Function {
            params: Box::new([CodegenFunctionParamTy::required(
                Some(Name::new("value")),
                CodegenTy::Class(
                    TypeName::local(Name::new("Box")),
                    Box::new([CodegenTy::List(Box::new(
                        nullable_string_with_repeated_nulls(),
                    ))]),
                ),
            )]),
            ret: Box::new(CodegenTy::Map {
                key: Box::new(CodegenTy::String),
                value: Box::new(nullable_string_with_repeated_nulls()),
            }),
            throws: Box::new(nullable_string_with_repeated_nulls()),
        };
        let nullable = CodegenTy::Union(Box::new([CodegenTy::String, CodegenTy::Null]));

        assert_eq!(
            ty.canonicalize(),
            CodegenTy::Function {
                params: Box::new([CodegenFunctionParamTy {
                    name: Some(Name::new("value")),
                    ty: CodegenTy::Class(
                        TypeName::local(Name::new("Box")),
                        Box::new([CodegenTy::List(Box::new(nullable.clone()))])
                    ),
                    mode: FunctionParamMode::Required,
                }]),
                ret: Box::new(CodegenTy::Map {
                    key: Box::new(CodegenTy::String),
                    value: Box::new(nullable.clone()),
                }),
                throws: Box::new(nullable),
            }
        );
    }

    #[test]
    fn aliases_remain_nominal_during_canonicalization() {
        let alias = TypeName::new(
            Name::new("vendor"),
            vec![Name::new("models")],
            Name::new("Text"),
        );
        assert_eq!(
            CodegenTy::TypeAlias(alias.clone()).canonicalize(),
            CodegenTy::TypeAlias(alias)
        );
    }
}

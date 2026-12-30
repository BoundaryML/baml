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
        canonical_ty(&self)
    }
}

/// Only a literal and a union have a canonical form of their own; every other
/// type is canonical when its children are.
fn canonical_ty(ty: &CodegenTy) -> CodegenTy {
    match ty {
        CodegenTy::Literal(literal, _) => CodegenTy::Literal(literal.clone(), Freshness::Regular),
        CodegenTy::Union(members) => canonical_union(members),
        _ => ty.map_children(&mut canonical_ty),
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

fn canonical_union(members: &[CodegenTy]) -> CodegenTy {
    let mut canonical = Vec::new();
    for member in members {
        match canonical_ty(member) {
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

impl CodegenTy {
    /// The runtime type a codegen type names: media as its `baml.media`
    /// class or interface, and an associated-type projection (`T.Item`) as
    /// `unknown`, as the codegen family gave it before it carried
    /// projections.
    #[must_use]
    pub fn to_runtime(&self) -> crate::RuntimeTy<crate::TypeName> {
        reinterpret(&self.projections_unknown())
    }

    /// This type with each associated-type projection as `unknown`, and
    /// canonical again (two projections in one union are one `unknown`):
    /// the type the codegen family gave before it carried projections. A
    /// type without a projection is returned as it is.
    #[must_use]
    pub fn projections_unknown(&self) -> CodegenTy {
        if has_projection(self) {
            without_projections(self).canonicalize()
        } else {
            self.clone()
        }
    }
}

fn has_projection(ty: &CodegenTy) -> bool {
    let mut found = matches!(ty, CodegenTy::AssociatedTypeProjection { .. });
    ty.visit_children(&mut |child| found = found || has_projection(child));
    found
}

/// `ty` with each associated-type projection as `unknown`.
fn without_projections(ty: &CodegenTy) -> CodegenTy {
    match ty {
        CodegenTy::AssociatedTypeProjection { .. } => CodegenTy::Unknown,
        _ => ty.map_children(&mut without_projections),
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

    /// `T.Item` with `T extends Source`.
    fn item_of_t() -> CodegenTy {
        CodegenTy::AssociatedTypeProjection {
            base: Box::new(CodegenTy::TypeVar(crate::ParamTy::new(0, Name::new("T")))),
            interface: Box::new(crate::CodegenInterface::new(
                TypeName::local(Name::new("Source")),
                Box::new([]),
                Box::new([]),
            )),
            member: Name::new("Item"),
        }
    }

    #[test]
    fn a_projection_is_one_union_member_and_a_list_item() {
        // `null | T.Item | (T.Item | null)`: one projection, `null` last.
        let union = CodegenTy::Union(Box::new([
            CodegenTy::Null,
            item_of_t(),
            CodegenTy::Union(Box::new([item_of_t(), CodegenTy::Null])),
        ]));
        let optional_item = CodegenTy::Union(Box::new([item_of_t(), CodegenTy::Null]));
        assert_eq!(union.clone().canonicalize(), optional_item);

        // `(T.Item | T.Item)[]` is `T.Item[]`; inside a list the union
        // canonicalizes too.
        let list = CodegenTy::List(Box::new(CodegenTy::Union(Box::new([
            item_of_t(),
            item_of_t(),
        ]))));
        assert_eq!(
            list.clone().canonicalize(),
            CodegenTy::List(Box::new(item_of_t()))
        );
        assert_eq!(
            CodegenTy::List(Box::new(union)).canonicalize(),
            CodegenTy::List(Box::new(optional_item))
        );
        // Canonical already: unchanged.
        assert_eq!(item_of_t().canonicalize(), item_of_t());
    }

    #[test]
    fn a_projection_is_unknown_at_run_time() {
        use crate::RuntimeTy;
        assert_eq!(item_of_t().to_runtime(), RuntimeTy::Unknown);
        assert_eq!(
            CodegenTy::List(Box::new(item_of_t())).to_runtime(),
            RuntimeTy::List(Box::new(RuntimeTy::Unknown))
        );
    }

    #[test]
    fn canonicalization_reaches_the_remaining_containers() {
        let head = || TypeName::local(Name::new("Head"));
        let containers = |child: CodegenTy| {
            let one = || Box::new([child.clone()]);
            let boxed = || Box::new(child.clone());
            [
                CodegenTy::Interface(
                    head(),
                    one(),
                    Box::new([(Name::new("Item"), child.clone())]),
                ),
                CodegenTy::Map {
                    key: boxed(),
                    value: boxed(),
                },
                CodegenTy::Tuple(Box::new([child.clone(), CodegenTy::Int])),
                CodegenTy::Future(boxed(), boxed()),
                // Pins out of name order: they stay as written.
                CodegenTy::AssociatedTypeProjection {
                    base: boxed(),
                    interface: Box::new(crate::CodegenInterface {
                        name: head(),
                        generics: one(),
                        associated_types: Box::new([
                            (Name::new("B"), child.clone()),
                            (Name::new("A"), CodegenTy::Int),
                        ]),
                    }),
                    member: Name::new("Out"),
                },
            ]
        };
        let nullable = CodegenTy::Union(Box::new([CodegenTy::String, CodegenTy::Null]));
        for (before, after) in containers(nullable_string_with_repeated_nulls())
            .into_iter()
            .zip(containers(nullable))
        {
            assert_eq!(before.canonicalize(), after);
        }
    }

    #[test]
    fn canonicalization_makes_literals_regular() {
        let one = |freshness| CodegenTy::Literal(crate::Literal::Int(1), freshness);
        let union = CodegenTy::Union(Box::new([
            one(crate::Freshness::Fresh),
            one(crate::Freshness::Regular),
        ]));
        assert_eq!(
            CodegenTy::List(Box::new(union)).canonicalize(),
            CodegenTy::List(Box::new(one(crate::Freshness::Regular)))
        );
        assert_eq!(
            CodegenTy::Union(Box::new([])).canonicalize(),
            CodegenTy::Never
        );
    }
}

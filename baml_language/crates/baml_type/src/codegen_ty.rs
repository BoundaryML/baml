//! Generator-independent normalization for [`CodegenTy`].

use std::fmt;

use crate::{CodegenFunctionParamTy, CodegenTy, Freshness, Ty};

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
            Self::Int => Self::Int,
            Self::Bigint => Self::Bigint,
            Self::Float => Self::Float,
            Self::String => Self::String,
            Self::Bool => Self::Bool,
            Self::Null => Self::Null,
            Self::Uint8Array => Self::Uint8Array,
            Self::Media(kind) => Self::Media(kind),
            Self::Literal(literal, _) => Self::Literal(literal, Freshness::Regular),
            Self::Class(name, args) => {
                Self::Class(name, args.into_iter().map(Self::canonicalize).collect())
            }
            Self::Interface(name, generics, associated_types) => Self::Interface(
                name,
                generics.into_iter().map(Self::canonicalize).collect(),
                associated_types
                    .into_iter()
                    .map(|(name, ty)| (name, ty.canonicalize()))
                    .collect(),
            ),
            Self::Enum(name) => Self::Enum(name),
            Self::EnumVariant(name, variant) => Self::EnumVariant(name, variant),
            Self::List(inner) => Self::List(Box::new(inner.canonicalize())),
            Self::Map { key, value } => Self::Map {
                key: Box::new(key.canonicalize()),
                value: Box::new(value.canonicalize()),
            },
            Self::Union(members) => canonical_union(members),
            Self::Tuple(elements) => {
                Self::Tuple(elements.into_iter().map(Self::canonicalize).collect())
            }
            Self::Function {
                params,
                ret,
                throws,
            } => Self::Function {
                params: params
                    .into_iter()
                    .map(|param| CodegenFunctionParamTy {
                        name: param.name,
                        ty: param.ty.canonicalize(),
                        mode: param.mode,
                        pass_mode: param.pass_mode,
                    })
                    .collect(),
                ret: Box::new(ret.canonicalize()),
                throws: Box::new(throws.canonicalize()),
            },
            Self::Future(value, error) => Self::Future(
                Box::new(value.canonicalize()),
                Box::new(error.canonicalize()),
            ),
            Self::Type => Self::Type,
            Self::Resource => Self::Resource,
            Self::PromptAst => Self::PromptAst,
            Self::TypeAlias(name) => Self::TypeAlias(name),
            Self::TypeVar(name) => Self::TypeVar(name),
            Self::AssociatedTypeProjection {
                base,
                mut interface,
                member,
            } => {
                interface.generics = interface
                    .generics
                    .into_vec()
                    .into_iter()
                    .map(Self::canonicalize)
                    .collect();
                interface.associated_types = interface
                    .associated_types
                    .into_vec()
                    .into_iter()
                    .map(|(name, ty)| (name, ty.canonicalize()))
                    .collect();
                Self::AssociatedTypeProjection {
                    base: Box::new(base.canonicalize()),
                    interface,
                    member,
                }
            }
            Self::Unknown => Self::Unknown,
            Self::Never => Self::Never,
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
                    pass_mode: baml_base::PassMode::Read,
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
}

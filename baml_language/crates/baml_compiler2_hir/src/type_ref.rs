use std::ops::Index;

use baml_base::{Literal, Name, Path};
use la_arena::{Arena, Idx};
use text_size::TextRange;

pub type TypeRefId = Idx<TypeRef>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TypeRef {
    pub kind: TypeRefKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeRefKind {
    Path {
        path: Path,
        generic_args: Box<[TypeRefId]>,
        associated_type_bindings: Box<[AssociatedTypeBindingRef]>,
    },
    AssociatedTypeProjection {
        base: TypeRefId,
        interface: Option<TypeRefId>,
        member: Name,
    },
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Never,
    Uint8Array,
    Optional {
        inner: TypeRefId,
    },
    List {
        inner: TypeRefId,
    },
    Map {
        key: TypeRefId,
        value: TypeRefId,
    },
    Union {
        variants: Box<[TypeRefId]>,
    },
    Tuple {
        elements: Box<[TypeRefId]>,
    },
    Literal {
        value: Literal,
    },
    Function {
        params: Box<[FunctionTypeParamRef]>,
        ret: TypeRefId,
        throws: Option<TypeRefId>,
    },
    Unknown,
    Type,
    Error,
    Missing,
    Infer,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FunctionTypeParamRef {
    pub name: Option<Name>,
    pub optional: bool,
    pub ty: TypeRefId,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssociatedTypeBindingRef {
    pub name: Name,
    pub ty: TypeRefId,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypeRefStore {
    types: Arena<TypeRef>,
}

impl TypeRefStore {
    pub fn get(&self, id: TypeRefId) -> &TypeRef {
        &self.types[id]
    }

    pub fn iter(&self) -> impl Iterator<Item = (TypeRefId, &TypeRef)> {
        self.types.iter()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.types.len()
    }

    pub fn display(&self, id: TypeRefId) -> TypeRefDisplay<'_> {
        TypeRefDisplay { store: self, id }
    }
}

pub struct TypeRefDisplay<'a> {
    store: &'a TypeRefStore,
    id: TypeRefId,
}

impl std::fmt::Display for TypeRefDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn needs_parens(store: &TypeRefStore, id: TypeRefId) -> bool {
            matches!(
                store[id].kind,
                TypeRefKind::Union { .. } | TypeRefKind::Function { .. }
            )
        }

        fn write_postfix_base(
            store: &TypeRefStore,
            id: TypeRefId,
            f: &mut std::fmt::Formatter<'_>,
        ) -> std::fmt::Result {
            if needs_parens(store, id) {
                write!(f, "({})", store.display(id))
            } else {
                write!(f, "{}", store.display(id))
            }
        }

        let store = self.store;
        match &store[self.id].kind {
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => {
                write!(f, "{path}")?;
                if !generic_args.is_empty() || !associated_type_bindings.is_empty() {
                    write!(f, "<")?;
                    let mut first = true;
                    for &arg in generic_args {
                        if !first {
                            write!(f, ", ")?;
                        }
                        first = false;
                        write!(f, "{}", store.display(arg))?;
                    }
                    for binding in associated_type_bindings {
                        if !first {
                            write!(f, ", ")?;
                        }
                        first = false;
                        write!(f, "{} = {}", binding.name, store.display(binding.ty))?;
                    }
                    write!(f, ">")?;
                }
                Ok(())
            }
            TypeRefKind::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => {
                if let Some(interface) = interface {
                    write!(
                        f,
                        "({} as {}).{member}",
                        store.display(*base),
                        store.display(*interface)
                    )
                } else {
                    write_postfix_base(store, *base, f)?;
                    write!(f, ".{member}")
                }
            }
            TypeRefKind::Int => write!(f, "int"),
            TypeRefKind::Bigint => write!(f, "bigint"),
            TypeRefKind::Float => write!(f, "float"),
            TypeRefKind::String => write!(f, "string"),
            TypeRefKind::Bool => write!(f, "bool"),
            TypeRefKind::Null => write!(f, "null"),
            TypeRefKind::Never => write!(f, "never"),
            TypeRefKind::Uint8Array => write!(f, "uint8array"),
            TypeRefKind::Optional { inner } => {
                write_postfix_base(store, *inner, f)?;
                write!(f, "?")
            }
            TypeRefKind::List { inner } => {
                write_postfix_base(store, *inner, f)?;
                write!(f, "[]")
            }
            TypeRefKind::Map { key, value } => {
                write!(f, "map<{}, {}>", store.display(*key), store.display(*value))
            }
            TypeRefKind::Union { variants } => {
                for (i, &v) in variants.iter().enumerate() {
                    if i > 0 {
                        write!(f, " | ")?;
                    }
                    if matches!(store[v].kind, TypeRefKind::Function { .. }) {
                        write!(f, "({})", store.display(v))?;
                    } else {
                        write!(f, "{}", store.display(v))?;
                    }
                }
                Ok(())
            }
            TypeRefKind::Tuple { elements } => {
                write!(f, "(")?;
                for (i, &e) in elements.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", store.display(e))?;
                }
                if elements.len() == 1 {
                    write!(f, ",")?;
                }
                write!(f, ")")
            }
            TypeRefKind::Literal { value } => write!(f, "{value}"),
            TypeRefKind::Function {
                params,
                ret,
                throws,
            } => {
                write!(f, "(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    if let Some(name) = &p.name {
                        let optional = if p.optional { "?" } else { "" };
                        write!(f, "{}{}: {}", name.as_str(), optional, store.display(p.ty))?;
                    } else {
                        write!(f, "{}", store.display(p.ty))?;
                    }
                }
                write!(f, ") -> ")?;
                if matches!(store[*ret].kind, TypeRefKind::Function { .. }) {
                    write!(f, "({})", store.display(*ret))?;
                } else {
                    write!(f, "{}", store.display(*ret))?;
                }
                if let Some(throws) = throws {
                    write!(f, " throws {}", store.display(*throws))?;
                }
                Ok(())
            }
            TypeRefKind::Unknown => write!(f, "unknown"),
            TypeRefKind::Type => write!(f, "reflect.Type"),
            TypeRefKind::Error => write!(f, "error"),
            TypeRefKind::Missing => write!(f, "?"),
            TypeRefKind::Infer => write!(f, "_"),
        }
    }
}

impl Index<TypeRefId> for TypeRefStore {
    type Output = TypeRef;
    fn index(&self, id: TypeRefId) -> &TypeRef {
        &self.types[id]
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypeRefSourceMap {
    spans: Arena<TextRange>,
}

impl TypeRefSourceMap {
    pub fn span(&self, id: TypeRefId) -> TextRange {
        self.spans[Idx::from_raw(id.into_raw())]
    }
}

#[derive(Debug, Default)]
pub struct TypeRefBuilder {
    store: TypeRefStore,
    source_map: TypeRefSourceMap,
}

impl TypeRefBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    fn alloc(&mut self, ty: TypeRef, span: TextRange) -> TypeRefId {
        let id = self.store.types.alloc(ty);
        let span_id = self.source_map.spans.alloc(span);
        debug_assert_eq!(
            id.into_raw(),
            span_id.into_raw(),
            "TypeRef and span arenas must stay in lockstep"
        );
        id
    }

    pub fn lower(&mut self, te: &baml_compiler2_ast::ast::TypeExpr) -> TypeRefId {
        use baml_compiler2_ast::ast::TypeExprKind;

        let kind = match &te.kind {
            TypeExprKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => TypeRefKind::Path {
                path: path.clone(),
                generic_args: generic_args.iter().map(|arg| self.lower(arg)).collect(),
                associated_type_bindings: associated_type_bindings
                    .iter()
                    .map(|binding| AssociatedTypeBindingRef {
                        name: binding.name.clone(),
                        ty: self.lower(&binding.ty),
                    })
                    .collect(),
            },
            TypeExprKind::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => TypeRefKind::AssociatedTypeProjection {
                base: self.lower(base),
                interface: interface.as_ref().map(|iface| self.lower(iface)),
                member: member.clone(),
            },
            TypeExprKind::Int => TypeRefKind::Int,
            TypeExprKind::Bigint => TypeRefKind::Bigint,
            TypeExprKind::Float => TypeRefKind::Float,
            TypeExprKind::String => TypeRefKind::String,
            TypeExprKind::Bool => TypeRefKind::Bool,
            TypeExprKind::Null => TypeRefKind::Null,
            TypeExprKind::Never => TypeRefKind::Never,
            TypeExprKind::Uint8Array => TypeRefKind::Uint8Array,
            TypeExprKind::Optional { inner, .. } => TypeRefKind::Optional {
                inner: self.lower(inner),
            },
            TypeExprKind::List { inner, .. } => TypeRefKind::List {
                inner: self.lower(inner),
            },
            TypeExprKind::Map { key, value, .. } => TypeRefKind::Map {
                key: self.lower(key),
                value: self.lower(value),
            },
            TypeExprKind::Union { variants, .. } => TypeRefKind::Union {
                variants: variants.iter().map(|v| self.lower(v)).collect(),
            },
            TypeExprKind::Tuple { elements } => TypeRefKind::Tuple {
                elements: elements.iter().map(|e| self.lower(e)).collect(),
            },
            TypeExprKind::Literal { value, .. } => TypeRefKind::Literal {
                value: value.clone(),
            },
            TypeExprKind::Function {
                params,
                ret,
                throws,
                ..
            } => TypeRefKind::Function {
                params: params
                    .iter()
                    .map(|p| FunctionTypeParamRef {
                        name: p.name.clone(),
                        optional: p.optional,
                        ty: self.lower(&p.ty),
                    })
                    .collect(),
                ret: self.lower(ret),
                throws: throws.as_ref().map(|t| self.lower(t)),
            },
            TypeExprKind::Unknown => TypeRefKind::Unknown,
            TypeExprKind::Type => TypeRefKind::Type,
            TypeExprKind::Error => TypeRefKind::Error,
            TypeExprKind::Missing => TypeRefKind::Missing,
            TypeExprKind::Infer => TypeRefKind::Infer,
        };

        self.alloc(TypeRef { kind }, te.span)
    }

    pub fn alloc_synthetic(&mut self, kind: TypeRefKind) -> TypeRefId {
        self.alloc(TypeRef { kind }, TextRange::default())
    }

    pub fn finish(self) -> (TypeRefStore, TypeRefSourceMap) {
        (self.store, self.source_map)
    }
}

#[cfg(test)]
mod tests {
    use baml_compiler2_ast::ast::{TypeExpr, TypeExprKind};
    use text_size::TextSize;

    use super::*;

    fn span(start: u32, end: u32) -> TextRange {
        TextRange::new(TextSize::from(start), TextSize::from(end))
    }

    fn map_of_string_to_int_list(shift: u32) -> TypeExpr {
        let s = |a: u32, b: u32| span(a + shift, b + shift);
        TypeExprKind::Map {
            key: Box::new(TypeExprKind::String.at(s(4, 10))),
            value: Box::new(
                TypeExprKind::List {
                    inner: Box::new(TypeExprKind::Int.at(s(12, 15))),
                }
                .at(s(12, 17)),
            ),
        }
        .at(s(0, 18))
    }

    fn lower(te: &TypeExpr) -> (TypeRefStore, TypeRefSourceMap, TypeRefId) {
        let mut builder = TypeRefBuilder::new();
        let root = builder.lower(te);
        let (store, source_map) = builder.finish();
        (store, source_map, root)
    }

    #[test]
    fn children_are_allocated_before_parents() {
        let (store, _, root) = lower(&map_of_string_to_int_list(0));

        assert_eq!(root, store.iter().last().expect("non-empty store").0);

        assert_eq!(store.len(), 4);
        let kinds: Vec<_> = store.iter().map(|(_, t)| t.kind.clone()).collect();
        assert!(matches!(kinds[0], TypeRefKind::String));
        assert!(matches!(kinds[1], TypeRefKind::Int));
        assert!(matches!(kinds[2], TypeRefKind::List { .. }));
        assert!(matches!(kinds[3], TypeRefKind::Map { .. }));
    }

    #[test]
    fn shifting_spans_does_not_change_the_store() {
        let (unshifted, map_a, root_a) = lower(&map_of_string_to_int_list(0));
        let (shifted, map_b, root_b) = lower(&map_of_string_to_int_list(100));

        assert_eq!(
            unshifted, shifted,
            "a whitespace-only edit must not change the semantic type refs"
        );

        assert_eq!(map_a.span(root_a), span(0, 18));
        assert_eq!(
            map_b.span(root_b),
            span(100, 118),
            "the source map must still track the new positions"
        );
    }

    #[test]
    fn structural_changes_do_change_the_store() {
        let (int_keyed, _, _) = lower(&map_of_string_to_int_list(0));
        let (bool_keyed, _, _) = lower(
            &TypeExprKind::Map {
                key: Box::new(TypeExprKind::Bool.at(span(4, 10))),
                value: Box::new(
                    TypeExprKind::List {
                        inner: Box::new(TypeExprKind::Int.at(span(12, 15))),
                    }
                    .at(span(12, 17)),
                ),
            }
            .at(span(0, 18)),
        );

        assert_ne!(int_keyed, bool_keyed);
    }

    #[test]
    fn display_is_byte_identical_to_ast() {
        use baml_compiler2_ast::ast::{AssociatedTypeBinding, FunctionTypeParam};

        let sp = span(0, 0);
        let prim = |k: TypeExprKind| k.at(sp);
        let path = |name: &str| {
            TypeExprKind::named(baml_base::Path::new(
                name.split('.').map(Name::new).collect(),
            ))
            .at(sp)
        };
        let func = |params, ret, throws| {
            TypeExprKind::Function {
                params,
                ret: Box::new(ret),
                throws,
            }
            .at(sp)
        };

        let cases: Vec<TypeExpr> = vec![
            prim(TypeExprKind::Int),
            prim(TypeExprKind::String),
            path("User"),
            path("baml.http.Request"),
            TypeExprKind::Path {
                path: baml_base::Path::new(vec![Name::new("Stream")]),
                generic_args: vec![prim(TypeExprKind::Int)],
                associated_type_bindings: vec![AssociatedTypeBinding {
                    name: Name::new("Item"),
                    ty: Box::new(prim(TypeExprKind::String)),
                }],
            }
            .at(sp),
            TypeExprKind::Optional {
                inner: Box::new(prim(TypeExprKind::Int)),
            }
            .at(sp),
            TypeExprKind::List {
                inner: Box::new(prim(TypeExprKind::Int)),
            }
            .at(sp),
            map_of_string_to_int_list(0),
            TypeExprKind::Union {
                variants: vec![prim(TypeExprKind::Int), prim(TypeExprKind::String)],
            }
            .at(sp),
            TypeExprKind::Union {
                variants: vec![
                    prim(TypeExprKind::Int),
                    func(vec![], prim(TypeExprKind::Null), None),
                ],
            }
            .at(sp),
            func(
                vec![
                    FunctionTypeParam {
                        name: Some(Name::new("a")),
                        optional: false,
                        ty: prim(TypeExprKind::Int),
                    },
                    FunctionTypeParam {
                        name: Some(Name::new("b")),
                        optional: true,
                        ty: prim(TypeExprKind::String),
                    },
                ],
                prim(TypeExprKind::Bool),
                Some(Box::new(path("MyError"))),
            ),
            func(vec![], func(vec![], prim(TypeExprKind::Null), None), None),
            TypeExprKind::AssociatedTypeProjection {
                base: Box::new(path("T")),
                interface: None,
                member: Name::new("Item"),
            }
            .at(sp),
            TypeExprKind::AssociatedTypeProjection {
                base: Box::new(path("T")),
                interface: Some(Box::new(path("Iterator"))),
                member: Name::new("Item"),
            }
            .at(sp),
        ];

        for te in &cases {
            let (store, _, root) = lower(te);
            assert_eq!(
                format!("{te}"),
                format!("{}", store.display(root)),
                "TypeRef Display must byte-match ast::TypeExpr Display",
            );
        }
    }
}

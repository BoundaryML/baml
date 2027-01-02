//! Span-free type references — the HIR's own type-expression representation.
//!
//! `ast::TypeExpr` carries a `TextRange` on every node, which its equality
//! ignores. Salsa cuts off on equality, so what the HIR stored that way would
//! keep its old spans after a whitespace-only edit. The HIR stores `TypeRef`
//! instead: the same tree in a per-owner arena, with the spans in a parallel
//! [`TypeRefSourceMap`] keyed by [`TypeRefId`].
//!
//! The arena is scoped to **one item**. A file-wide arena would renumber every
//! later item's ids whenever an item was added, which would defeat the per-item
//! early cutoff this representation exists to enable.

use std::{fmt, ops::Index};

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
        kind: baml_compiler2_ast::ClosureKind,
        params: Box<[FunctionTypeParamRef]>,
        ret: TypeRefId,
        lends: Option<baml_compiler2_ast::LendsClause>,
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
    pub ownership: baml_compiler2_ast::ParamOwnership,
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

    /// This store with the error type in place of each associated type that the
    /// path `id` binds under a name `rejected` accepts.
    pub fn with_binding_errors(
        &self,
        id: TypeRefId,
        rejected: impl Fn(&Name) -> bool,
    ) -> std::borrow::Cow<'_, TypeRefStore> {
        let mut store = std::borrow::Cow::Borrowed(self);
        if let TypeRefKind::Path {
            associated_type_bindings,
            ..
        } = &self[id].kind
        {
            for binding in associated_type_bindings {
                if rejected(&binding.name) {
                    store.to_mut().types[binding.ty].kind = TypeRefKind::Error;
                }
            }
        }
        store
    }

    /// A [`Display`](std::fmt::Display) view of `id`, rendering BAML source-like
    /// text, byte-identical to `ast::TypeExpr`'s `Display`: the mangled
    /// `Interface$for$Target` / `Target.method` names built from it are a
    /// contract between MIR, emit, and the runtime.
    pub fn display(&self, id: TypeRefId) -> TypeRefDisplay<'_> {
        TypeRefDisplay { store: self, id }
    }
}

/// One [`TypeRef`] node and the store its children live in. Built by
/// [`TypeRefStore::display`].
pub struct TypeRefDisplay<'a> {
    store: &'a TypeRefStore,
    id: TypeRefId,
}

/// Writes `items` with `separator` between them, each by `write_item`.
fn write_separated<T>(
    f: &mut fmt::Formatter<'_>,
    separator: &str,
    items: impl IntoIterator<Item = T>,
    write_item: impl Fn(&mut fmt::Formatter<'_>, T) -> fmt::Result,
) -> fmt::Result {
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            f.write_str(separator)?;
        }
        write_item(f, item)?;
    }
    Ok(())
}

impl fmt::Display for TypeRefDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let store = self.store;
        let show = |id: &TypeRefId| store.display(*id);
        // A function type inside another type is parenthesized; a union only as
        // the operand of a postfix `?`, `[]` or `.Item`.
        let write_nested = |f: &mut fmt::Formatter<'_>, id: &TypeRefId, is_operand: bool| {
            let parens = match store[*id].kind {
                TypeRefKind::Function { .. } => true,
                TypeRefKind::Union { .. } => is_operand,
                _ => false,
            };
            if parens {
                write!(f, "({})", show(id))
            } else {
                show(id).fmt(f)
            }
        };

        match &store[self.id].kind {
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => {
                write!(f, "{path}")?;
                if generic_args.is_empty() && associated_type_bindings.is_empty() {
                    return Ok(());
                }
                let args = generic_args.iter().map(|ty| (None, ty));
                let bindings = associated_type_bindings
                    .iter()
                    .map(|b| (Some(&b.name), &b.ty));
                f.write_str("<")?;
                write_separated(f, ", ", args.chain(bindings), |f, (name, ty)| {
                    if let Some(name) = name {
                        write!(f, "{name} = ")?;
                    }
                    show(ty).fmt(f)
                })?;
                f.write_str(">")
            }
            TypeRefKind::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => {
                if let Some(interface) = interface {
                    write!(f, "({} as {}).{member}", show(base), show(interface))
                } else {
                    write_nested(f, base, true)?;
                    write!(f, ".{member}")
                }
            }
            TypeRefKind::Int => f.write_str("int"),
            TypeRefKind::Bigint => f.write_str("bigint"),
            TypeRefKind::Float => f.write_str("float"),
            TypeRefKind::String => f.write_str("string"),
            TypeRefKind::Bool => f.write_str("bool"),
            TypeRefKind::Null => f.write_str("null"),
            TypeRefKind::Never => f.write_str("never"),
            TypeRefKind::Uint8Array => f.write_str("uint8array"),
            TypeRefKind::Optional { inner } => {
                write_nested(f, inner, true)?;
                f.write_str("?")
            }
            TypeRefKind::List { inner } => {
                write_nested(f, inner, true)?;
                f.write_str("[]")
            }
            TypeRefKind::Map { key, value } => write!(f, "map<{}, {}>", show(key), show(value)),
            TypeRefKind::Union { variants } => {
                write_separated(f, " | ", variants, |f, ty| write_nested(f, ty, false))
            }
            TypeRefKind::Tuple { elements } => {
                f.write_str("(")?;
                write_separated(f, ", ", elements, |f, ty| show(ty).fmt(f))?;
                f.write_str(if elements.len() == 1 { ",)" } else { ")" })
            }
            TypeRefKind::Literal { value } => write!(f, "{value}"),
            TypeRefKind::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => {
                if let Some(kw) = kind.keyword() {
                    write!(f, "{kw} ")?;
                }
                f.write_str("(")?;
                write_separated(f, ", ", params, |f, param| {
                    if let Some(kw) = param.ownership.keyword() {
                        write!(f, "{kw} ")?;
                    }
                    if let Some(name) = &param.name {
                        write!(f, "{name}{}: ", if param.optional { "?" } else { "" })?;
                    }
                    show(&param.ty).fmt(f)
                })?;
                f.write_str(") -> ")?;
                write_nested(f, ret, false)?;
                if let Some(lends) = lends {
                    write!(f, " {lends}")?;
                }
                if let Some(throws) = throws {
                    write!(f, " throws {}", show(throws))?;
                }
                Ok(())
            }
            TypeRefKind::Unknown => f.write_str("unknown"),
            TypeRefKind::Type => f.write_str("reflect.Type"),
            TypeRefKind::Error => f.write_str("error"),
            TypeRefKind::Missing => f.write_str("?"),
            TypeRefKind::Infer => f.write_str("_"),
        }
    }
}

impl Index<TypeRefId> for TypeRefStore {
    type Output = TypeRef;
    fn index(&self, id: TypeRefId) -> &TypeRef {
        &self.types[id]
    }
}

/// Spans for one item's [`TypeRefStore`], allocated in lockstep with it, so the
/// two arenas share indices. Deliberately kept out of `TypeRefStore` — see the
/// module docs.
///
/// Unlike the store, this *does* compare spans: it is meant to invalidate on a
/// whitespace edit, precisely so the store doesn't have to.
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
    pub(crate) store: TypeRefStore,
    pub(crate) source_map: TypeRefSourceMap,
}

impl TypeRefBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn alloc(&mut self, ty: TypeRef, span: TextRange) -> TypeRefId {
        let id = self.store.types.alloc(ty);
        let span_id = self.source_map.spans.alloc(span);
        debug_assert_eq!(
            id.into_raw(),
            span_id.into_raw(),
            "TypeRef and span arenas must stay in lockstep"
        );
        id
    }

    /// Lower a type expression and all of its children. Children are allocated
    /// before their parent (post-order), so ids are a pure function of tree
    /// shape — stable under whitespace edits.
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
                kind,
                params,
                ret,
                lends,
                throws,
            } => TypeRefKind::Function {
                kind: *kind,
                params: params
                    .iter()
                    .map(|p| FunctionTypeParamRef {
                        ownership: p.ownership,
                        name: p.name.clone(),
                        optional: p.optional,
                        ty: self.lower(&p.ty),
                    })
                    .collect(),
                ret: self.lower(ret),
                lends: lends.clone(),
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

        assert_eq!(root, store.types.iter().last().expect("non-empty store").0);

        assert_eq!(store.types.len(), 4);
        let kinds: Vec<_> = store.types.iter().map(|(_, t)| t.kind.clone()).collect();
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

    /// The contract [`TypeRefStore::display`] documents, over the paren- and
    /// recursion-sensitive shapes.
    #[test]
    fn display_is_byte_identical_to_ast() {
        use baml_compiler2_ast::ast::{
            AssociatedTypeBinding, ClosureKind, FunctionTypeParam, LendsClause, LendsPlace,
            ParamOwnership,
        };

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
                kind: ClosureKind::Shared,
                params,
                ret: Box::new(ret),
                lends: None,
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
                        ownership: ParamOwnership::Look,
                        name: Some(Name::new("a")),
                        optional: false,
                        ty: prim(TypeExprKind::Int),
                    },
                    FunctionTypeParam {
                        ownership: ParamOwnership::Look,
                        name: Some(Name::new("b")),
                        optional: true,
                        ty: prim(TypeExprKind::String),
                    },
                ],
                prim(TypeExprKind::Bool),
                Some(Box::new(path("MyError"))),
            ),
            TypeExprKind::Function {
                kind: ClosureKind::Mut,
                params: vec![
                    FunctionTypeParam {
                        ownership: ParamOwnership::Own,
                        name: Some(Name::new("x")),
                        optional: false,
                        ty: prim(TypeExprKind::Int),
                    },
                    FunctionTypeParam {
                        ownership: ParamOwnership::Mut,
                        name: None,
                        optional: false,
                        ty: prim(TypeExprKind::String),
                    },
                ],
                ret: Box::new(prim(TypeExprKind::Int)),
                lends: Some(LendsClause {
                    ret_mut: true,
                    places: vec![LendsPlace {
                        is_mut: true,
                        root: Name::new("x"),
                        fields: vec![Name::new("f")],
                    }],
                }),
                throws: Some(Box::new(prim(TypeExprKind::Never))),
            }
            .at(sp),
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

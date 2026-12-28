//! Concrete AST structs for BAML — full structural data in memory.
//!
//! Every node carries all its content as owned Rust data (names, type trees,
//! expression trees) with `TextRange` alongside for source mapping. A single
//! `lower_file` function converts the CST to `Vec<Item>`. This isolates all
//! CST `Option` handling in one layer so everything downstream gets clean
//! typed data and can be constructed directly in tests without parsing.

use std::collections::{BTreeMap, BTreeSet};

use baml_base::{Name, Path};
pub use baml_syntax::nodes::{DispatchMethods, EffectTag, EffectTags};
use la_arena::{Arena, Idx};
use text_size::TextRange;

// ── Attributes / Typed Tags ─────────────────────────────────────

/// Lowered argument expressions for all `@` / `@@` tags on a declaration
/// (a class and its fields, or an enum and its variants).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagExprs {
    pub exprs: ExprBody,
    pub source_map: AstSourceMap,
}

impl TagExprs {
    pub fn empty() -> Self {
        Self {
            exprs: ExprBody::default(),
            source_map: AstSourceMap::default(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.exprs.exprs.is_empty()
    }
}

/// A `@Path(...)` or `@@Path(...)` tag attachment lowered from the CST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagAttr {
    /// Dotted path segments as written (`baml.json.Rename`).
    pub path: Path,
    /// Span of the dotted path itself.
    pub path_span: TextRange,
    /// Call arguments (`positional` or `label = expr`), indexing into the
    /// owning declaration's [`TagExprs`].
    pub args: Vec<CallArg>,
    /// Label spans for named arguments (`(arg_expr_id, label_span)`).
    pub label_spans: Vec<(ExprId, TextRange)>,
    /// Full span of `@Path(...)` or `@@Path(...)`.
    pub span: TextRange,
}

impl TagAttr {
    /// Dotted path joined with `.`, e.g. `"baml.json.Rename"`.
    pub fn dotted_name(&self) -> std::string::String {
        self.path
            .iter()
            .map(Name::as_str)
            .collect::<Vec<_>>()
            .join(".")
    }
}

// ── Type Expressions ────────────────────────────────────────────

/// Full recursive type expression — all structural content in memory.
///
/// The HIR lowers it into `TypeRef`s (`baml_compiler2_hir::type_ref`); this lives
/// in the AST layer (before any name resolution). CST → `TypeExpr` conversion
/// happens once during `lower_file` and is never repeated.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeExprKind {
    /// Named type path: `User`, `baml.http.Request`, `Stream<T>`
    Path {
        path: Path,
        /// Generic type arguments (e.g., `<T>` in `Stream<T>`). Empty for non-generic paths.
        generic_args: Vec<TypeExpr>,
        /// Named associated type bindings in type positions, e.g. `Iterator<Item = int>`.
        associated_type_bindings: Vec<AssociatedTypeBinding>,
    },
    /// Associated type projection: `Base.Item` or `(Base as Interface).Item`.
    AssociatedTypeProjection {
        base: Box<TypeExpr>,
        interface: Option<Box<TypeExpr>>,
        member: Name,
    },
    /// Primitive types
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Never,
    /// `Uint8Array` (binary data) type
    Uint8Array,
    /// T?
    Optional {
        inner: Box<TypeExpr>,
    },
    /// T[]
    List {
        inner: Box<TypeExpr>,
    },
    /// map<K, V>
    Map {
        key: Box<TypeExpr>,
        value: Box<TypeExpr>,
    },
    /// A | B | C
    Union {
        variants: Vec<TypeExpr>,
    },
    Tuple {
        elements: Vec<TypeExpr>,
    },
    /// Literal types in unions: `"user"`, `200`, `3.14`, `true`.
    Literal {
        value: baml_base::Literal,
    },
    /// Function type: `(params) -> return throws E`. Function *values* are
    /// realized, so a function type carries no generic parameters of its own —
    /// it may only reference type variables from the enclosing context.
    Function {
        params: Vec<FunctionTypeParam>,
        ret: Box<TypeExpr>,
        throws: Option<Box<TypeExpr>>,
    },
    /// The `unknown` keyword type
    Unknown,
    /// The `type` meta-type keyword
    Type,
    /// Error recovery sentinel
    Error,
    /// No type was written at this slot (an omitted annotation), as distinct
    /// from the written `unknown` keyword above.
    Missing,
    /// The wildcard `_` — an inference hole. Valid only where the type at this
    /// slot can be inferred from context (a generic type argument whose binding
    /// is fixed by an initializer, or a `throws`-clause member). Lowered to
    /// an inference hole and filled during TIR checking.
    Infer,
}

/// A type expression node paired with its source span. Every node in the tree
/// is spanned (recursively, via the `Box<TypeExpr>`/`Vec<TypeExpr>` children of
/// [`TypeExprKind`]), so a diagnostic about any sub-type (e.g. an unresolved
/// member of a union/map) can point exactly at it.
///
/// Equality and hashing are **structural** — they ignore `span`. Two occurrences
/// of the same type compare equal regardless of source position; `span` is
/// diagnostic metadata, not part of type identity (this matches the pre-spanning
/// behavior and keeps Salsa early-cutoff / dedup position-insensitive).
#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub kind: TypeExprKind,
    pub span: TextRange,
}

impl PartialEq for TypeExpr {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
    }
}

impl Eq for TypeExpr {}

impl std::hash::Hash for TypeExpr {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.kind.hash(state);
    }
}

impl std::ops::Deref for TypeExpr {
    type Target = TypeExprKind;
    fn deref(&self) -> &TypeExprKind {
        &self.kind
    }
}

impl std::ops::DerefMut for TypeExpr {
    fn deref_mut(&mut self) -> &mut TypeExprKind {
        &mut self.kind
    }
}

impl TypeExprKind {
    /// Pair this node with its source span. `TypeExprKind::Int.at(span)`.
    pub fn at(self, span: TextRange) -> TypeExpr {
        TypeExpr { kind: self, span }
    }

    /// A path type with no type arguments.
    pub fn named(path: Path) -> Self {
        TypeExprKind::Path {
            path,
            generic_args: Vec::new(),
            associated_type_bindings: Vec::new(),
        }
    }
}

impl TypeExpr {
    /// Override this node's top-level span (its children keep their own spans).
    /// Used where an item carries a separate annotation span for the whole type.
    #[must_use]
    pub fn with_span(mut self, span: TextRange) -> Self {
        self.span = span;
        self
    }

    /// Every span in this type, in source order: its own and its children's.
    ///
    /// [`TypeExpr`]'s `PartialEq` deliberately ignores spans, so two types that
    /// differ only in position compare equal. A memoized value that carries
    /// spans needs them compared too, or Salsa keeps the older value and every
    /// span read out of it is stale — see `signature::SignatureTypeExpr`.
    #[must_use]
    pub fn spans(&self) -> Vec<TextRange> {
        let mut out = Vec::new();
        self.collect_spans(&mut out);
        out
    }

    fn collect_spans(&self, out: &mut Vec<TextRange>) {
        out.push(self.span);
        for child in self.kind.children() {
            child.collect_spans(out);
        }
    }
}

/// One body for [`TypeExprKind::children`] and [`TypeExprKind::children_mut`].
macro_rules! type_expr_children {
    ($(#[$doc:meta])* $name:ident $(, $mut:tt)?) => {
        $(#[$doc])*
        pub fn $name(&$($mut)? self) -> Vec<&$($mut)? TypeExpr> {
            let mut out = Vec::new();
            match self {
                TypeExprKind::Path {
                    generic_args,
                    associated_type_bindings,
                    ..
                } => {
                    out.extend(generic_args);
                    for binding in associated_type_bindings {
                        out.push(&$($mut)? *binding.ty);
                    }
                }
                TypeExprKind::AssociatedTypeProjection {
                    base, interface, ..
                } => {
                    out.push(&$($mut)? **base);
                    if let Some(interface) = interface {
                        out.push(&$($mut)? **interface);
                    }
                }
                TypeExprKind::Optional { inner } | TypeExprKind::List { inner } => {
                    out.push(&$($mut)? **inner);
                }
                TypeExprKind::Map { key, value } => {
                    out.push(&$($mut)? **key);
                    out.push(&$($mut)? **value);
                }
                TypeExprKind::Union { variants: children }
                | TypeExprKind::Tuple { elements: children } => out.extend(children),
                TypeExprKind::Function {
                    params,
                    ret,
                    throws,
                } => {
                    for param in params {
                        out.push(&$($mut)? param.ty);
                    }
                    out.push(&$($mut)? **ret);
                    if let Some(throws) = throws {
                        out.push(&$($mut)? **throws);
                    }
                }
                TypeExprKind::Int
                | TypeExprKind::Bigint
                | TypeExprKind::Float
                | TypeExprKind::String
                | TypeExprKind::Bool
                | TypeExprKind::Null
                | TypeExprKind::Uint8Array
                | TypeExprKind::Never
                | TypeExprKind::Literal { .. }
                | TypeExprKind::Unknown
                | TypeExprKind::Type
                | TypeExprKind::Error
                | TypeExprKind::Missing
                | TypeExprKind::Infer => {}
            }
            out
        }
    };
}

impl TypeExprKind {
    type_expr_children!(
        /// The direct child types, in source order.
        children
    );
    type_expr_children!(
        /// [`Self::children`], mutably.
        children_mut,
        mut
    );
}

impl std::fmt::Display for TypeExpr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.kind)
    }
}

impl std::fmt::Display for TypeExprKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn needs_parens(ty: &TypeExpr) -> bool {
            matches!(
                ty.kind,
                TypeExprKind::Union { .. } | TypeExprKind::Function { .. }
            )
        }

        fn write_postfix_base(f: &mut std::fmt::Formatter<'_>, ty: &TypeExpr) -> std::fmt::Result {
            if needs_parens(ty) {
                write!(f, "({ty})")
            } else {
                write!(f, "{ty}")
            }
        }

        match self {
            TypeExprKind::Path {
                path,
                generic_args,
                associated_type_bindings,
                ..
            } => {
                let dotted = path
                    .iter()
                    .map(smol_str::SmolStr::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                write!(f, "{dotted}")?;
                if !generic_args.is_empty() || !associated_type_bindings.is_empty() {
                    write!(f, "<")?;
                    let mut first = true;
                    for arg in generic_args {
                        if !first {
                            write!(f, ", ")?;
                        }
                        first = false;
                        write!(f, "{arg}")?;
                    }
                    for binding in associated_type_bindings {
                        if !first {
                            write!(f, ", ")?;
                        }
                        first = false;
                        write!(f, "{} = {}", binding.name, binding.ty)?;
                    }
                    write!(f, ">")?;
                }
                Ok(())
            }
            TypeExprKind::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => {
                if let Some(interface) = interface {
                    write!(f, "({base} as {interface}).{member}")
                } else {
                    write_postfix_base(f, base)?;
                    write!(f, ".{member}")
                }
            }
            TypeExprKind::Int => write!(f, "int"),
            TypeExprKind::Bigint => write!(f, "bigint"),
            TypeExprKind::Float => write!(f, "float"),
            TypeExprKind::String => write!(f, "string"),
            TypeExprKind::Bool => write!(f, "bool"),
            TypeExprKind::Null => write!(f, "null"),
            TypeExprKind::Never => write!(f, "never"),
            TypeExprKind::Uint8Array => write!(f, "uint8array"),
            TypeExprKind::Optional { inner, .. } => {
                write_postfix_base(f, inner)?;
                write!(f, "?")
            }
            TypeExprKind::List { inner, .. } => {
                write_postfix_base(f, inner)?;
                write!(f, "[]")
            }
            TypeExprKind::Map { key, value, .. } => write!(f, "map<{key}, {value}>"),
            TypeExprKind::Union { variants, .. } => {
                for (i, v) in variants.iter().enumerate() {
                    if i > 0 {
                        write!(f, " | ")?;
                    }
                    if matches!(v.kind, TypeExprKind::Function { .. }) {
                        write!(f, "({v})")?;
                    } else {
                        write!(f, "{v}")?;
                    }
                }
                Ok(())
            }
            TypeExprKind::Tuple { elements } => {
                write!(f, "(")?;
                for (i, e) in elements.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{e}")?;
                }
                if elements.len() == 1 {
                    write!(f, ",")?;
                }
                write!(f, ")")
            }
            TypeExprKind::Literal { value, .. } => write!(f, "{value}"),
            TypeExprKind::Function {
                params,
                ret,
                throws,
                ..
            } => {
                write!(f, "(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    if let Some(name) = &p.name {
                        let optional = if p.optional { "?" } else { "" };
                        write!(f, "{}{}: {}", name.as_str(), optional, p.ty)?;
                    } else {
                        write!(f, "{}", p.ty)?;
                    }
                }
                write!(f, ") -> ")?;
                if matches!(ret.kind, TypeExprKind::Function { .. }) {
                    write!(f, "({ret})")?;
                } else {
                    write!(f, "{ret}")?;
                }
                if let Some(throws) = throws {
                    write!(f, " throws {throws}")?;
                }
                Ok(())
            }
            TypeExprKind::Unknown => write!(f, "unknown"),
            TypeExprKind::Type => write!(f, "reflect.Type"),
            TypeExprKind::Error => write!(f, "error"),
            TypeExprKind::Missing => write!(f, "?"),
            TypeExprKind::Infer => write!(f, "_"),
        }
    }
}

/// A parameter in a function type expression.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FunctionTypeParam {
    pub name: Option<Name>,
    pub optional: bool,
    pub ty: TypeExpr,
}

/// Named associated type binding used inside type applications:
/// `Iterator<Item = int>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssociatedTypeBinding {
    pub name: Name,
    pub ty: Box<TypeExpr>,
}

/// A generic type parameter declaration, paired with the `&`-separated bounds
/// it was declared with (`<T>` → `bounds = []`; `<T extends A & B>` → `bounds =
/// [A, B]`).
///
/// The bound set is a **conjunction**: an argument for this parameter must
/// satisfy every entry. Holding the name and its bounds together makes a length
/// mismatch between the two unrepresentable.
///
/// Bounds are `TypeExpr`s so generic parents like `Container<int>` round-trip;
/// that each must denote an *interface* — never an interface-existential type,
/// see `TYPE_SYSTEM.md` "Generics on Functions" — is enforced where they are
/// lowered to constraints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParam {
    pub name: Name,
    pub bounds: Vec<TypeExpr>,
    pub name_span: TextRange,
}

// ── Expression Bodies ───────────────────────────────────────────
//
// Full expression/statement arena — modeled after the existing
// `ExprBody` in `body.rs`. All structural content is owned;
// spans are stored in a parallel `AstSourceMap`.

pub type ExprId = Idx<Expr>;
pub type StmtId = Idx<Stmt>;
pub type PatId = Idx<Pattern>;
pub type MatchArmId = Idx<MatchArm>;
pub type CatchArmId = Idx<CatchArm>;
pub type TypeAnnotId = Idx<TypeExpr>;

/// Full expression body — owned arena of expressions, statements,
/// and patterns. Modeled after `ExprBody` in `body.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprBody {
    pub exprs: Arena<Expr>,
    pub stmts: Arena<Stmt>,
    pub patterns: Arena<Pattern>,
    pub match_arms: Arena<MatchArm>,
    pub catch_arms: Arena<CatchArm>,
    /// Type annotations on let bindings etc.
    pub type_annotations: Arena<TypeExpr>,
    /// Every `${expr}` a tagged template hands its tag as a value, in source
    /// order. A tag takes its values as they are, so what holds of them is
    /// checked here rather than at a parameter; and an LLM function's
    /// `prompt:` is flattened in place with no [`Expr::Template`] of its own
    /// to find them through.
    pub tag_values: Vec<ExprId>,
    /// Root expression of the function body.
    pub root_expr: Option<ExprId>,
}

impl Default for ExprBody {
    fn default() -> Self {
        Self {
            exprs: Arena::new(),
            stmts: Arena::new(),
            patterns: Arena::new(),
            match_arms: Arena::new(),
            catch_arms: Arena::new(),
            type_annotations: Arena::new(),
            tag_values: Vec::new(),
            root_expr: None,
        }
    }
}

impl ExprBody {
    /// Render a short, human-readable representation of an expression.
    /// Used in diagnostic messages to show the user what they wrote.
    pub fn display_expr(&self, id: ExprId) -> String {
        self.display_expr_inner(id, 0)
    }

    fn display_expr_inner(&self, id: ExprId, depth: usize) -> String {
        if depth > 10 {
            return "...".to_string();
        }
        match &self.exprs[id] {
            Expr::Path(segments) => segments
                .iter()
                .map(smol_str::SmolStr::as_str)
                .collect::<Vec<_>>()
                .join("."),
            Expr::GenericApply { base, type_args } => {
                let base = self.display_expr_inner(*base, depth + 1);
                let tys: Vec<String> = type_args.iter().map(ToString::to_string).collect();
                format!("{base}<{}>", tys.join(", "))
            }
            Expr::MemberAccess { base, member } => {
                format!("{}.{member}", self.display_expr_inner(*base, depth + 1))
            }
            Expr::OptionalMemberAccess { base, member } => {
                format!("{}?.{member}", self.display_expr_inner(*base, depth + 1))
            }
            Expr::Upcast { base, target } => {
                format!(
                    "{}.upcast<{target}>()",
                    self.display_expr_inner(*base, depth + 1)
                )
            }
            Expr::QualifiedPath {
                qself,
                interface,
                member,
            } => format!("({qself} as {interface}).{member}"),
            Expr::Index { base, index } => {
                format!(
                    "{}[{}]",
                    self.display_expr_inner(*base, depth + 1),
                    self.display_expr_inner(*index, depth + 1)
                )
            }
            Expr::OptionalIndex { base, index } => {
                format!(
                    "{}?.[{}]",
                    self.display_expr_inner(*base, depth + 1),
                    self.display_expr_inner(*index, depth + 1)
                )
            }
            Expr::Call {
                callee,
                type_args,
                args,
            } => {
                let ty_args_str = if type_args.is_empty() {
                    String::new()
                } else {
                    let tys: Vec<_> = type_args.iter().map(ToString::to_string).collect();
                    format!("<{}>", tys.join(", "))
                };
                let args_str: Vec<_> = args
                    .iter()
                    .map(|a| {
                        let value = self.display_expr_inner(a.expr, depth + 1);
                        match &a.label {
                            Some(label) => format!("{label} = {value}"),
                            None => value,
                        }
                    })
                    .collect();
                format!(
                    "{}{}({})",
                    self.display_expr_inner(*callee, depth + 1),
                    ty_args_str,
                    args_str.join(", ")
                )
            }
            Expr::OptionalCall { callee, args } => {
                let args_str: Vec<_> = args
                    .iter()
                    .map(|a| {
                        let value = self.display_expr_inner(a.expr, depth + 1);
                        match &a.label {
                            Some(label) => format!("{label} = {value}"),
                            None => value,
                        }
                    })
                    .collect();
                format!(
                    "{}?.({})",
                    self.display_expr_inner(*callee, depth + 1),
                    args_str.join(", ")
                )
            }
            Expr::Binary { op, lhs, rhs } => {
                format!(
                    "{} {op} {}",
                    self.display_expr_inner(*lhs, depth + 1),
                    self.display_expr_inner(*rhs, depth + 1)
                )
            }
            Expr::OptionalChain { expr } => self.display_expr_inner(*expr, depth + 1),
            Expr::Block {
                tail_expr: Some(tail),
                ..
            } => self.display_expr_inner(*tail, depth + 1),
            Expr::Template { tag, .. } => match tag {
                TemplateTag::Default { .. } => "`…`".to_string(),
                TemplateTag::Custom { tag, .. } => {
                    format!("{}`…`", self.display_expr_inner(*tag, depth + 1))
                }
            },
            Expr::Tuple { elements } => {
                let elems: Vec<_> = elements
                    .iter()
                    .map(|e| self.display_expr_inner(*e, depth + 1))
                    .collect();
                match elems.as_slice() {
                    [only] => format!("({only},)"),
                    _ => format!("({})", elems.join(", ")),
                }
            }
            Expr::Literal(lit) => lit.to_string(),
            Expr::SiteToken(tok) => tok.as_str().to_string(),
            Expr::Null => "null".to_string(),
            _ => "...".to_string(),
        }
    }
}

#[cfg(test)]
mod display_expr_tests {
    use super::*;

    fn path(body: &mut ExprBody, name: &str) -> ExprId {
        body.exprs
            .alloc(Expr::Path(Path::new(vec![Name::new(name)])))
    }

    fn int(body: &mut ExprBody, value: i64) -> ExprId {
        body.exprs.alloc(Expr::Literal(Literal::Int(value)))
    }

    #[test]
    fn tuples_and_tuple_access_render_as_source() {
        let mut body = ExprBody::default();
        let a = path(&mut body, "a");
        let b = path(&mut body, "b");
        let pair = body.exprs.alloc(Expr::Tuple {
            elements: vec![a, b],
        });
        let single = body.exprs.alloc(Expr::Tuple { elements: vec![a] });
        assert_eq!(body.display_expr(pair), "(a, b)");
        assert_eq!(body.display_expr(single), "(a,)");

        let zero = int(&mut body, 0);
        let one = int(&mut body, 1);
        let first = body.exprs.alloc(Expr::Index {
            base: single,
            index: zero,
        });
        let nested = body.exprs.alloc(Expr::Index {
            base: first,
            index: one,
        });
        assert_eq!(body.display_expr(nested), "(a,)[0][1]");

        let t = path(&mut body, "t");
        let i = path(&mut body, "i");
        let sum = body.exprs.alloc(Expr::Binary {
            op: BinaryOp::Add,
            lhs: i,
            rhs: one,
        });
        let computed = body.exprs.alloc(Expr::Index {
            base: t,
            index: sum,
        });
        assert_eq!(body.display_expr(computed), "t[i + 1]");
        let optional = body.exprs.alloc(Expr::OptionalIndex { base: t, index: i });
        assert_eq!(body.display_expr(optional), "t?.[i]");
    }
}

/// Parallel span storage for an `ExprBody` — maps arena IDs to source ranges.
/// Separated so semantic queries (type checking) can ignore spans and get
/// Salsa early-cutoff on whitespace changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AstSourceMap {
    pub expr_spans: Arena<TextRange>,
    pub stmt_spans: Arena<TextRange>,
    pub pattern_spans: Arena<TextRange>,
    /// The NAME token of each `Pattern::Bind`, as distinct from
    /// [`Self::pattern_spans`], which covers the whole pattern (`x: T`, and
    /// for a `let` the keyword too). A rename replaces an identifier and
    /// nothing else, and go-to-definition should land on the name rather
    /// than highlight the binding, so the two spans cannot be the same
    /// entry. Absent for binds the compiler synthesizes, which have no name
    /// token to point at.
    pub bind_name_spans: BTreeMap<PatId, TextRange>,
    /// The NAME token of each body `let type T = …` binding, as distinct from its
    /// statement's span. Absent when the statement has no name token.
    pub type_binding_name_spans: BTreeMap<StmtId, TextRange>,
    pub match_arm_spans: Arena<TextRange>,
    pub type_annotation_spans: Arena<TextRange>,
    pub catch_arm_spans: Arena<TextRange>,
    /// For `MemberAccess` and `QualifiedPath` expressions, the span of just
    /// the member name (after the dot). Both name one member of one
    /// receiver, differing only in how the receiver is written, so both
    /// record it here — an editor asking "what name is at this offset"
    /// must not have to know which spelling produced it.
    pub member_access_member_spans: BTreeMap<ExprId, TextRange>,
    /// For multi-segment `Path` expressions, per-segment spans.
    /// `path_segment_spans[expr_id][i]` is the `TextRange` of `segments[i]`.
    pub path_segment_spans: BTreeMap<ExprId, Vec<TextRange>>,
    /// For labeled call arguments, the span of the label name keyed by
    /// `(call_expr_id, argument_expr_id)`.
    pub call_arg_label_spans: BTreeMap<(ExprId, ExprId), TextRange>,
    /// For object-constructor fields, the span of the field name keyed by
    /// `(object_expr_id, value_expr_id)`.
    pub object_field_name_spans: BTreeMap<(ExprId, ExprId), TextRange>,
    /// For lambda expressions, the spans of their parameter names in declaration order.
    pub lambda_parameter_spans: BTreeMap<ExprId, Vec<TextRange>>,
    /// Ids of compiler-synthesized nodes — desugarings that have no
    /// user-written source of their own (e.g. the `string.from(${…})` wrapper
    /// and the concat accumulator that backtick interpolation lowers to). Their
    /// spans still point at the originating source (the `${…}` template) so
    /// diagnostics land sensibly, but consumers like inlay hints use these sets
    /// to tell "the user wrote this" from "the compiler generated it" — a
    /// uniform replacement for fragile structural heuristics (e.g. comparing a
    /// call's span to its callee's). Populated at the `alloc_*` chokepoints
    /// during lowering, via a scoped "synthesizing" flag.
    pub synthetic_exprs: BTreeSet<ExprId>,
    pub synthetic_stmts: BTreeSet<StmtId>,
    pub synthetic_patterns: BTreeSet<PatId>,
}

impl AstSourceMap {
    pub fn new() -> Self {
        Self {
            expr_spans: Arena::new(),
            stmt_spans: Arena::new(),
            pattern_spans: Arena::new(),
            bind_name_spans: BTreeMap::new(),
            type_binding_name_spans: BTreeMap::new(),
            match_arm_spans: Arena::new(),
            type_annotation_spans: Arena::new(),
            catch_arm_spans: Arena::new(),
            member_access_member_spans: BTreeMap::new(),
            path_segment_spans: BTreeMap::new(),
            call_arg_label_spans: BTreeMap::new(),
            object_field_name_spans: BTreeMap::new(),
            lambda_parameter_spans: BTreeMap::new(),
            synthetic_exprs: BTreeSet::new(),
            synthetic_stmts: BTreeSet::new(),
            synthetic_patterns: BTreeSet::new(),
        }
    }

    /// Whether `id` names a compiler-synthesized expression (see `synthetic_exprs`).
    pub fn is_synthetic_expr(&self, id: ExprId) -> bool {
        self.synthetic_exprs.contains(&id)
    }

    /// Whether `id` names a compiler-synthesized statement (see `synthetic_stmts`).
    pub fn is_synthetic_stmt(&self, id: StmtId) -> bool {
        self.synthetic_stmts.contains(&id)
    }

    /// Look up a span in an arena that is index-parallel to the arena `id`
    /// indexes.
    ///
    /// Every `alloc_*` in lowering pushes the node and its span together, so the
    /// two arenas always have matching indices and this is a direct index rather
    /// than a search. An out-of-range id means `id` came from a *different*
    /// arena — a parameter-default id used against a body's map, say. That
    /// yields an empty range rather than a panic: this runs in the LSP, which is
    /// compiled to wasm, where a panic aborts the whole runtime.
    fn span_at<U>(spans: &Arena<TextRange>, id: Idx<U>) -> TextRange {
        let raw = id.into_raw();
        if (raw.into_u32() as usize) < spans.len() {
            spans[Idx::from_raw(raw)]
        } else {
            TextRange::default()
        }
    }

    /// Look up the source span of a statement by its `StmtId`.
    ///
    /// The `stmt_spans` arena is parallel to `ExprBody::stmts` — same indices,
    /// different element type. We convert via raw index.
    pub fn stmt_span(&self, id: StmtId) -> TextRange {
        Self::span_at(&self.stmt_spans, id)
    }

    /// Look up the source span of an expression by its `ExprId`.
    pub fn expr_span(&self, id: ExprId) -> TextRange {
        Self::span_at(&self.expr_spans, id)
    }

    /// The member-name span recorded for `id`, or `None` when this
    /// expression names no member.
    ///
    /// Prefer this over [`Self::member_access_member_span`] wherever the
    /// answer must be a NAME — a rename or a reference highlight. The
    /// fallback that accessor applies is the whole expression, which is
    /// never a name.
    pub fn member_name_span(&self, id: ExprId) -> Option<TextRange> {
        self.member_access_member_spans.get(&id).copied()
    }

    /// Look up the member-name span for a `MemberAccess` or `QualifiedPath`
    /// expression.
    /// Returns the full expression span as fallback if no member span was recorded.
    pub fn member_access_member_span(&self, id: ExprId) -> TextRange {
        self.member_name_span(id)
            .unwrap_or_else(|| self.expr_span(id))
    }

    /// Look up the per-segment spans for a multi-segment `Path` expression.
    /// `path_segment_span(id, i)` returns the `TextRange` of `segments[i]`.
    /// Returns the full expression span as fallback if no segment span was recorded.
    pub fn path_segment_span(&self, id: ExprId, segment_idx: usize) -> TextRange {
        self.path_segment_spans
            .get(&id)
            .and_then(|spans| spans.get(segment_idx).copied())
            .unwrap_or_else(|| self.expr_span(id))
    }

    /// Look up the field-name span for an object-constructor field.
    /// Returns the value-expression span as fallback.
    pub fn object_field_name_span(&self, object_id: ExprId, value_id: ExprId) -> TextRange {
        self.object_field_name_spans
            .get(&(object_id, value_id))
            .copied()
            .unwrap_or_else(|| self.expr_span(value_id))
    }

    /// Look up a lambda parameter-name span by declaration index.
    /// Returns the full lambda expression span as fallback.
    pub fn lambda_parameter_span(&self, id: ExprId, parameter_index: usize) -> TextRange {
        self.lambda_parameter_spans
            .get(&id)
            .and_then(|spans| spans.get(parameter_index).copied())
            .unwrap_or_else(|| self.expr_span(id))
    }

    /// Look up the source span of a pattern by its `PatId`.
    /// The name token of a `Pattern::Bind`, when it was written in source.
    pub fn bind_name_span(&self, id: PatId) -> Option<TextRange> {
        self.bind_name_spans.get(&id).copied()
    }

    /// The name token of a body `let type T = …` binding, when it was written.
    pub fn type_binding_name_span(&self, id: StmtId) -> Option<TextRange> {
        self.type_binding_name_spans.get(&id).copied()
    }

    pub fn pattern_span(&self, id: PatId) -> TextRange {
        Self::span_at(&self.pattern_spans, id)
    }

    /// Look up the source span of a match arm by its `MatchArmId`.
    pub fn match_arm_span(&self, id: MatchArmId) -> TextRange {
        Self::span_at(&self.match_arm_spans, id)
    }

    /// Look up the source span of a type annotation by its `TypeAnnotId`.
    pub fn type_annotation_span(&self, id: TypeAnnotId) -> TextRange {
        Self::span_at(&self.type_annotation_spans, id)
    }

    /// Look up the source span of a catch arm by its `CatchArmId`.
    pub fn catch_arm_span(&self, id: CatchArmId) -> TextRange {
        Self::span_at(&self.catch_arm_spans, id)
    }
}

impl Default for AstSourceMap {
    fn default() -> Self {
        Self::new()
    }
}

/// How a class property value was written in source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PropertySyntax {
    /// An explicit field such as `Config { name: value }`.
    Explicit,
    /// A shorthand property such as `Config { name }`.
    Shorthand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectExprField {
    pub name: Name,
    pub value: ExprId,
    pub syntax: PropertySyntax,
}

impl ObjectExprField {
    pub fn explicit(name: Name, value: ExprId) -> Self {
        Self {
            name,
            value,
            syntax: PropertySyntax::Explicit,
        }
    }

    pub fn shorthand(name: Name, value: ExprId) -> Self {
        Self {
            name,
            value,
            syntax: PropertySyntax::Shorthand,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapExprEntry {
    pub key: ExprId,
    pub value: ExprId,
}

impl MapExprEntry {
    pub fn explicit(key: ExprId, value: ExprId) -> Self {
        Self { key, value }
    }
}

/// One member of a map literal, in source order. The order is semantic: a
/// later member overrides an earlier one that has an equal key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapExprMember {
    /// `key: value`
    Entry(MapExprEntry),
    /// `...map`: every entry of the map, copied in at this position.
    Spread(ExprId),
}

impl MapExprMember {
    pub fn entry(key: ExprId, value: ExprId) -> Self {
        Self::Entry(MapExprEntry::explicit(key, value))
    }

    /// The member's subexpressions, in evaluation order.
    pub fn exprs(&self) -> impl Iterator<Item = ExprId> + use<> {
        let (first, second) = match self {
            Self::Entry(entry) => (entry.key, Some(entry.value)),
            Self::Spread(expr) => (*expr, None),
        };
        std::iter::once(first).chain(second)
    }
}

/// One element of a list literal, in source order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayExprElement {
    /// `value`
    Item(ExprId),
    /// `...list`: every element of the list, copied in at this position.
    Spread(ExprId),
}

impl ArrayExprElement {
    /// The element's expression: the value, or the spread's operand.
    pub fn expr(self) -> ExprId {
        match self {
            Self::Item(expr) | Self::Spread(expr) => expr,
        }
    }
}

/// Compile-time site token (`__FILE__`, `__LINE__`, `__COLUMN__`, `__FUNCTION__`, `__PACKAGE_NAME__`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SiteToken {
    File,
    Line,
    Column,
    Function,
    PackageName,
}

impl SiteToken {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "__FILE__",
            Self::Line => "__LINE__",
            Self::Column => "__COLUMN__",
            Self::Function => "__FUNCTION__",
            Self::PackageName => "__PACKAGE_NAME__",
        }
    }
}

/// Expressions — modeled after `Expr` in `body.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Literal(Literal),
    /// Compile-time source site token (`__FILE__`, `__LINE__`, `__COLUMN__`, `__FUNCTION__`, `__PACKAGE_NAME__`).
    SiteToken(SiteToken),
    /// Byte string literal: `b"hello"`, `b"\x00\xFF"`.
    /// Stores the fully-resolved bytes (escape sequences already processed).
    ByteStringLiteral(Vec<u8>),
    Null,
    /// Path expression: `x`, `user.name`, `Status.Active` — with who wrote
    /// it, which decides how its first segment is read.
    Path(Path),
    /// Generic instantiation as a value: `foo<int>` — a generic callable
    /// referenced with explicit type arguments but NOT called. The result is
    /// the specialized function value (`(int) -> int`). Distinct from
    /// `Call { type_args, .. }`, which applies type args *and* invokes.
    GenericApply {
        base: ExprId,
        /// Explicit type arguments, e.g. the `<int>` in `foo<int>`. Never empty
        /// (a bare path lowers to `Path`, not `GenericApply`).
        type_args: Vec<TypeExpr>,
    },
    If {
        condition: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    /// `if let PATTERN = SCRUTINEE { THEN } else { ELSE }` — refutable
    /// pattern match in condition position. Bindings introduced by `pattern`
    /// are in scope inside `then_branch` only (never in `else_branch` and
    /// never after the `if let`). Unlike `Stmt::Let`, the pattern is
    /// expected to be *refutable*; an irrefutable pattern earns a warning.
    IfLet {
        pattern: PatId,
        scrutinee: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    Match {
        scrutinee: ExprId,
        scrutinee_type: Option<TypeAnnotId>,
        arms: Vec<MatchArmId>,
    },
    /// `<expr> is <pattern>` — Rust `matches!`-style pattern test.
    ///
    /// Always evaluates to `bool`: `true` if the scrutinee matches the
    /// pattern, `false` otherwise. Unlike `Match`, a pattern that cannot
    /// match the scrutinee's static type is **not** a compile error here —
    /// it just always evaluates to `false`. Treat it as a one-arm
    /// pattern-test, not as an exhaustive match.
    Is {
        scrutinee: ExprId,
        pattern: PatId,
    },
    /// One protected expression and one handler. Chained catches nest these
    /// nodes, so a later handler also protects earlier handler bodies.
    Catch {
        base: ExprId,
        clause: CatchClause,
    },
    Throw {
        value: ExprId,
    },
    /// `return expr?` in expression position — a diverging expression of type
    /// `never`, mirroring [`Expr::Throw`]. Lets `return` be a `catch`/`match`
    /// arm value. The value is optional (`None` for a bare `return`), matching
    /// [`Stmt::Return`]. Control transfer is to the enclosing function's exit,
    /// not the surrounding `catch`.
    Return {
        value: Option<ExprId>,
    },
    /// BEP-034 `await expr` — prefix form. Suspends the current thread
    /// until `expr`'s future settles, then unwraps the value or re-throws
    /// the future's error.
    Await {
        future: ExprId,
    },
    Binary {
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    },
    Unary {
        op: UnaryOp,
        expr: ExprId,
    },
    Call {
        callee: ExprId,
        /// Explicit type arguments at the call site, e.g. `foo<int, string>(x)`.
        /// Empty vec when no `<...>` was written.
        type_args: Vec<TypeExpr>,
        args: Vec<CallArg>,
    },
    Object {
        /// The constructed type's name. Always present: the parser only emits an
        /// object literal when a type name precedes the brace
        /// (`looks_like_object_constructor`), so a name-less `{ .. }` is a map or
        /// block, never an object literal.
        type_name: Path,
        /// Explicit generic type args from syntax like `Foo<int> { ... }`.
        /// Empty when no `<...>` was written (e.g. bare `Foo { ... }`).
        type_args: Vec<TypeExpr>,
        fields: Vec<ObjectExprField>,
        spreads: Vec<SpreadField>,
    },
    /// `[a, ...b]`. A spread copies the elements of its operand into the
    /// new list; it never makes the new list an alias of the operand.
    Array {
        elements: Vec<ArrayExprElement>,
    },
    Tuple {
        elements: Vec<ExprId>,
    },
    /// `{ k: v, ...m }`. A spread copies the entries of its operand into the
    /// new map.
    Map {
        members: Vec<MapExprMember>,
    },
    Block {
        stmts: Vec<StmtId>,
        tail_expr: Option<ExprId>,
    },
    // These nodes are constructed purely in the HIR layer AFTER
    // name resolution as we can't know if it's a member access
    // until we know how to resolve the path
    MemberAccess {
        base: ExprId,
        member: Name,
    },
    /// Explicit static projection/upcast: `expr.upcast<T>()`.
    Upcast {
        base: ExprId,
        target: TypeExpr,
    },
    /// Fully-qualified item reference: `(Base as Interface).item`.
    ///
    /// The one spelling that pins BOTH halves of the `(Self type, interface,
    /// item)` triple. `Base.item` and `Interface.item` denote the same triple
    /// with one half left to inference and stay ordinary [`Expr::Path`]s —
    /// the three forms unify in resolution, not in syntax, exactly as
    /// rustc's `<T as Trait>::item` / `T::item` / `Trait::item` do.
    ///
    /// Neither half is an expression: `qself` is a type and `interface` names
    /// an interface, so there is no base [`ExprId`] to traverse.
    QualifiedPath {
        qself: TypeExpr,
        interface: TypeExpr,
        member: Name,
    },
    /// Optional member access: `obj?.member` — short-circuits to null if base is null.
    OptionalMemberAccess {
        base: ExprId,
        member: Name,
    },
    Index {
        base: ExprId,
        index: ExprId,
    },
    /// Lambda expression: anonymous function in expression position.
    /// Reuses `FunctionDef` with synthetic name `"<anonymous function>"`.
    /// The lambda's body gets its own `ExprBody` via `FunctionBodyDef::Expr`.
    Lambda(Box<LambdaDef>),
    /// Optional index: `obj?.[expr]` — short-circuits to null if base is null.
    OptionalIndex {
        base: ExprId,
        index: ExprId,
    },
    /// Optional call: `func?.(args)` — short-circuits to null if callee is null.
    OptionalCall {
        callee: ExprId,
        args: Vec<CallArg>,
    },
    /// Wraps an expression chain containing `?.` operators.
    /// Delimits the scope of null short-circuiting.
    /// If any `?.` inside encounters null, the entire `OptionalChain` evaluates to null.
    OptionalChain {
        expr: ExprId,
    },
    /// Backtick template literal site (BEP-049). Held as a first-class HIR
    /// node through TIR so type checking applies template-aware rules with
    /// errors pointing at the original `${…}` spans, and MIR owns the
    /// lowering. The `tag` discriminates the two BEP forms:
    ///
    /// - [`TemplateTag::Default`] — an untagged `` `…` `` literal (§11):
    ///   each `${expr}` is implicitly `.to_string()`-coerced (strict — a
    ///   nullable / non-stringable value is a compile error), and the whole
    ///   template evaluates to `string`. MIR lowers it to a concat chain.
    /// - [`TemplateTag::Custom`] — a tagged `` tag`…` `` literal (§10): the
    ///   tag's body parameter brings extra bindings into scope, values are
    ///   passed to the tag *verbatim* with their original types, and the
    ///   result is the tag fn's return type. MIR lowers it to
    ///   `tag(body = (...) -> TaggedString { TaggedString { parts, values } })`.
    Template {
        /// Which BEP form this is — see [`TemplateTag`].
        tag: TemplateTag,
        /// Structured template body. Mirrors `BacktickSegment` from the
        /// CST but each interp/condition/collection is already a lowered
        /// `ExprId`, and for-bindings are lowered `PatId`s. Lets TIR walk
        /// the tree without re-touching the CST. Interp payloads are the
        /// *raw* inner expressions (no `.to_string()` wrapping); coercion
        /// is MIR's job for the `Default` form.
        segments: Vec<TemplateSegment>,
    },
    Missing,
}

/// Which BEP-049 backtick form an [`Expr::Template`] is, plus the per-form
/// payload needed to realize it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateTag {
    /// Untagged `` `…` `` (BEP §11): implicit per-value `.to_string()`,
    /// result type `string`.
    ///
    /// `elaborated` is the desugared realization — a left-folded `+` concat
    /// of the segments (text literals, `${expr}.to_string()`, `${for}`
    /// accumulator blocks, `${if}` chains), built from the *same* lowered
    /// `ExprId`s the `segments` hold. TIR types this for codegen and HIR/MIR
    /// consume it directly; the structured `segments` exist only so TIR can
    /// emit per-`${…}` strict-stringify diagnostics (BEP §11) on the original
    /// spans rather than on the synthetic `.to_string()` calls.
    Default { elaborated: ExprId },
    /// Tagged `` tag`…` `` (BEP §10): `tag` is the tag expression — usually a
    /// bare identifier referring to a fn marked `//baml:tagged_string`. Stored
    /// as an `ExprId` so paths and future curry forms compose without grammar
    /// changes. Values pass to the tag verbatim with their original types.
    ///
    /// `body` is the desugared closure body the tag is invoked with — a block
    /// that flattens the segments into `baml.TaggedString { parts, values }`
    /// (text runs concatenated into `parts`, each `${expr}` pushed raw into
    /// `values`, with `${for}`/`${if}` driving runtime array growth). Built
    /// from the *same* lowered `ExprId`s the `segments` hold. TIR types it (so
    /// MIR has the `push`/aggregate resolutions) and MIR lowers it as the
    /// hand-rolled `body` closure — except when the template is purely static
    /// (text + interp, no `${for}`/`${if}`), where MIR keeps a fixed-array
    /// fast-path off `segments` instead.
    Custom { tag: ExprId, body: ExprId },
}

/// One segment of an [`Expr::Template`] body. Parallel to `BacktickSegment`
/// in the CST layer, but every sub-expression is already lowered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateSegment {
    /// Literal text between interpolations / block tags.
    Text(std::string::String),
    /// A `${expr}` interpolation. The wrapped `ExprId` is the lowered
    /// inner expression (already a block expression per BEP §4).
    Interp(ExprId),
    /// A `${…}` that produces no value (BEP §4): a block with no final
    /// expression, or one ending in an `if` with no `else`. It contributes
    /// nothing to the template, neither text nor a value for a tag, and runs
    /// for its effects in the template's own scope, so a `let` it makes is
    /// visible to the segments after it.
    Effect {
        /// The interpolation as written. It locates the segment in the
        /// source and is not itself evaluated.
        block: ExprId,
        /// What runs in its place: the block's statements, its final
        /// expression (if any) last and held to the unit type.
        stmts: Vec<StmtId>,
    },
    /// A `${for (let p in c)}...${endfor}` block (iterator form).
    For {
        binding: PatId,
        collection: ExprId,
        body: Vec<TemplateSegment>,
    },
    /// A C-style `${for (let i = 0; cond; step)}...${endfor}` block (BEP §4 —
    /// the host `for` headers are reused verbatim, so the template form accepts
    /// the C-style header too). `init` declares the loop variable (a
    /// `Stmt::Let`); `step` is the per-iteration update (an assignment stmt),
    /// absent only for `for (init; cond; )`. Elaborates to the same
    /// `{ init; while cond { body } after { step } }` shape the host C-style
    /// `for` lowers to (`lower_c_style_for`).
    CStyleFor {
        init: StmtId,
        cond: ExprId,
        step: Option<StmtId>,
        body: Vec<TemplateSegment>,
    },
    /// A `${if (c)}...${else if (c)}...${else}...${endif}` chain.
    If {
        branches: Vec<TemplateIfBranch>,
        else_body: Option<Vec<TemplateSegment>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateIfBranch {
    pub condition: ExprId,
    pub body: Vec<TemplateSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallArg {
    pub label: Option<Name>,
    pub expr: ExprId,
}

impl CallArg {
    pub fn positional(expr: ExprId) -> Self {
        Self { label: None, expr }
    }

    pub fn named(label: impl Into<Name>, expr: ExprId) -> Self {
        Self {
            label: Some(label.into()),
            expr,
        }
    }
}

/// Statements — modeled after `Stmt` in `body.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
    Expr(ExprId),
    /// `let type T [extends A & B] = operand [else { … }];` inside a body:
    /// bind a rigid, block-scoped type parameter `T` for the remainder of the
    /// enclosing block. Its runtime type is the `reflect.Type` (or
    /// `reflect.TypeView`) `operand` evaluates to, evaluated once when the
    /// statement runs. `T` is opaque to static checking apart from its
    /// `bounds`, which the statement checks at run time: a type that misses
    /// one runs `else_branch`, which must diverge and which a bounded
    /// statement must have.
    TypeBinding {
        name: Name,
        operand: ExprId,
        bounds: Vec<TypeExpr>,
        else_branch: Option<ExprId>,
    },
    Let {
        /// The binding pattern. A `: T` annotation lives inside the pattern
        /// as the bind's sub-pattern slot, not as a separate field on
        /// `Stmt::Let` — see [`Pattern::Bind`].
        pattern: PatId,
        initializer: Option<ExprId>,
        origin: LetOrigin,
        /// `let PATTERN = init else { … };` — refutable binding with a
        /// diverging else clause. `Some` activates let-else semantics:
        /// the pattern may be refutable, and the else expression is
        /// required to have type `Ty::Never`. Pattern bindings flow into
        /// the enclosing scope on a successful match.
        else_branch: Option<ExprId>,
    },
    While {
        condition: ExprId,
        body: ExprId,
        after: Option<StmtId>,
        origin: LoopOrigin,
    },
    /// `while let PATTERN = SCRUTINEE { BODY }` — loops as long as the
    /// refutable `pattern` matches `scrutinee`. Bindings introduced by
    /// `pattern` are in scope inside `body` only and are re-bound each
    /// iteration. Exits when the pattern fails to match. Like `Stmt::While`
    /// it produces no value (unit) and supports `break`/`continue`. Unlike
    /// `Stmt::Let`, the pattern is expected to be *refutable*; an irrefutable
    /// pattern earns a downstream warning. Has no `else` clause and (unlike
    /// `Stmt::While`) no `after`/`origin` — those exist only for desugared
    /// C-style `for` loops.
    WhileLet {
        pattern: PatId,
        scrutinee: ExprId,
        body: ExprId,
    },
    /// For-in loop: `for let <binding> in <collection> { <body> }`.
    ///
    /// Kept as a first-class node (not desugared to While) so that:
    /// - TIR can produce for-loop-specific diagnostics ("cannot iterate over X")
    /// - Codegen can emit native for-loops in target languages (TS/Python/Rust)
    /// - The user's intent is preserved through the pipeline
    ///
    /// Desugaring to index-based iteration happens at MIR lowering time.
    For {
        /// The loop variable binding pattern (e.g. `i` in `for let i in xs`).
        binding: PatId,
        /// The collection expression to iterate over.
        collection: ExprId,
        /// The loop body expression.
        body: ExprId,
    },
    Return(Option<ExprId>),
    Throw {
        value: ExprId,
    },
    Break,
    Continue,
    /// `defer { BODY }` (BEP-042). Schedules `body` (an [`Expr::Block`]) to run
    /// on every exit of the enclosing block — normal completion, `return`,
    /// `break`/`continue`, and error unwinding — in LIFO order. Block-scoped.
    /// The body reads the live enclosing scope at exit (it is NOT a closure
    /// capturing values at the `defer` site). `return`/`break`/`continue` that
    /// would escape the body are rejected in TIR; `throw` is allowed.
    Defer {
        body: ExprId,
    },
    Assign {
        target: ExprId,
        value: ExprId,
    },
    AssignOp {
        target: ExprId,
        op: AssignOp,
        value: ExprId,
    },
    Missing,
}

/// A pattern in the AST.
///
/// One flat enum. Atoms (`Wildcard`, `Bind`, `Class`, `Type`) describe a
/// single shape; the only combinator (`Or`) combines other patterns.
///
/// Lowering invariants:
/// - `_` always lowers to [`Pattern::Wildcard`] — never `Bind { name: "_" }`.
/// - 1-element `Or` is NOT allocated; it collapses to the inner pattern.
///   So if you see `Or(parts)`, `parts.len() >= 2`.
/// - The `: T` annotation in `let x: T` is carried as the bind's `subpat`
///   slot (see [`Pattern::Bind`]) and likewise as `Pattern::Array`'s
///   `ascription` field for `[…]: T`. A typed wildcard `let _: P` lowers
///   directly to `P` without introducing a binding. Bare `:` without `let`
///   is rejected on `_`, `Class { … }`, bare types, and Or-patterns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pattern {
    // ── Atoms (single-shape patterns) ────────────────────────────────────
    /// `_` — wildcard. Always irrefutable. Binds nothing. Cannot carry a
    /// type ascription.
    Wildcard,
    /// `let x`, `let x: T`, `let x: [a, b]`, `let x: let y: T` — name
    /// binding, optionally with a sub-pattern attached via `:`. The
    /// sub-pattern can be any pattern: a type ascription
    /// (`Pattern::Type`), another binding (`Pattern::Bind` — chains of
    /// aliases like `let x: let y`), a structural destructure
    /// (`Pattern::Array`, `Pattern::Class`), or anything else.
    /// Progressive widening like `let x: int: float` is naturally
    /// impossible because `Pattern::Type` doesn't itself have a sub-
    /// pattern slot.
    Bind {
        name: Name,
        subpat: Option<PatId>,
    },
    /// `pkg.Foo { a, b: <pat>, ... }` — class destructure. `class` is the
    /// dotted path as segments (single-element vec for unqualified names).
    /// Class destructures cannot carry `: T` ascriptions.
    Class {
        class: Vec<Name>,
        generic_args: Vec<TypeExpr>,
        associated_type_bindings: Vec<AssociatedTypeBinding>,
        fields: Vec<FieldPat>,
    },
    /// `[prefix..., ..rest?, suffix...]` or `[…]: T` — array destructure
    /// optionally with a type ascription. Each element is a normal
    /// pattern; `rest` binds the copied middle slice when present. The
    /// `: T` ascription is captured as a `TypeExpr` (not a sub-pattern),
    /// so deeper chains like `[…]: T1: T2` and exotic shapes like
    /// `[…]: let xs` are syntactically rejected at AST lowering.
    Array {
        prefix: Vec<PatId>,
        rest: Option<ArrayRestPat>,
        suffix: Vec<PatId>,
        ascription: Option<TypeExpr>,
    },
    Tuple(Vec<PatId>),
    /// Bare type expression in pattern position. Subsumes literal patterns
    /// (`42`, `"hi"`, `true`), `null`, enum variants (`Status.Active`),
    /// path types, generics, function types, etc. — anything in `TypeExpr`.
    /// Refutability is decided by TIR using the scrutinee type; `Type(int)`
    /// is irrefutable against scrutinee `int` but refutable against `int|str`.
    /// Cannot carry a `: T` ascription.
    Type(TypeExpr),

    // ── Combinators (combine other patterns) ─────────────────────────────
    /// `p1 | p2 | ...` — alternation. Length always `>= 2`. Every alternative
    /// must bind the same names (TIR enforces). Cannot carry a `: T`
    /// ascription.
    Or(Vec<PatId>),
}

/// Single field inside a class destructure pattern.
///
/// Shorthand `{ f }` lowers to `FieldPat { field: f, pat: <Bind { name: f }> }`,
/// so consumers never see the missing-pattern shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldPat {
    pub field: Name,
    pub field_span: text_size::TextRange,
    pub pat: PatId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayRestPat {
    pub pat: Option<PatId>,
}

impl Pattern {
    /// First name introduced by this pattern, if any. Convenience wrapper
    /// around [`Pattern::bound_names`] for callers that just need a single
    /// representative — e.g. inlay-hint anchors, debug names, "does this
    /// pattern introduce *some* binding?" checks.
    ///
    /// For patterns with multiple bindings (like `let x: let y = 1` or
    /// destructures), use [`Pattern::bound_names`] instead.
    pub fn binding_name<'a>(&'a self, patterns: &'a la_arena::Arena<Pattern>) -> Option<&'a Name> {
        self.bound_names(patterns).into_iter().next()
    }

    /// Collect every name this pattern introduces into scope, in declaration
    /// order. Walks down through chains, fields, and Or-branches recursively.
    ///
    /// Used by HIR to:
    ///   - register bindings into the surrounding scope, and
    ///   - check that every alternative of an `Or` introduces the same name
    ///     set (otherwise the body would see a name that's only sometimes in
    ///     scope).
    ///
    /// All links of a `Chain` can bind. `let x: let y: let z = 1` is a valid
    /// pattern (pairwise `never <: never`), so all three names land in scope.
    ///
    /// For an `Or` pattern, this returns the names of the *first* alternative.
    /// HIR's uniformity check compares sibling alternatives' name lists; pick
    /// any branch as the reference and diff the rest.
    pub fn bound_names<'a>(&'a self, patterns: &'a la_arena::Arena<Pattern>) -> Vec<&'a Name> {
        let mut out = Vec::new();
        self.collect_bound_names(patterns, &mut out);
        out
    }

    fn collect_bound_names<'a>(
        &'a self,
        patterns: &'a la_arena::Arena<Pattern>,
        out: &mut Vec<&'a Name>,
    ) {
        match self {
            Pattern::Wildcard | Pattern::Type(_) => {}
            Pattern::Bind { name, subpat } => {
                out.push(name);
                if let Some(sp) = subpat {
                    patterns[*sp].collect_bound_names(patterns, out);
                }
            }
            Pattern::Class { fields, .. } => {
                for f in fields {
                    patterns[f.pat].collect_bound_names(patterns, out);
                }
            }
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ascription: _,
            } => {
                for id in prefix {
                    patterns[*id].collect_bound_names(patterns, out);
                }
                if let Some(rest) = rest
                    && let Some(id) = rest.pat
                {
                    patterns[id].collect_bound_names(patterns, out);
                }
                for id in suffix {
                    patterns[*id].collect_bound_names(patterns, out);
                }
            }
            Pattern::Tuple(elements) => {
                for id in elements {
                    patterns[*id].collect_bound_names(patterns, out);
                }
            }
            // Pick any one alternative to report — the uniformity check is
            // the caller's job.
            Pattern::Or(parts) => {
                if let Some(first) = parts.first() {
                    patterns[*first].collect_bound_names(patterns, out);
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchArm {
    pub pattern: PatId,
    pub guard: Option<ExprId>,
    pub body: ExprId,
}

/// Every catch clause creates its own protected expression and handler. The
/// three keywords select the [`CatchClauseKind::requires_error_coverage`]
/// and [`CatchClauseKind::wildcard_traps_panics`] policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatchClauseKind {
    /// `catch`: handles the listed errors; the rest keep propagating.
    Catch,
    /// `catch_all`: must handle every error the protected expression can
    /// still throw.
    CatchAll,
    /// `catch_all_panics`: `catch_all`, plus its arms must handle panics,
    /// which its wildcard arms receive.
    CatchAllPanics,
}

impl CatchClauseKind {
    /// The clause keyword as written in source.
    pub fn keyword(self) -> &'static str {
        match self {
            CatchClauseKind::Catch => "catch",
            CatchClauseKind::CatchAll => "catch_all",
            CatchClauseKind::CatchAllPanics => "catch_all_panics",
        }
    }

    /// Whether the clause's arms must cover every error that reaches it
    /// (E0062 otherwise). The clause's own arm-body errors may still propagate.
    pub fn requires_error_coverage(self) -> bool {
        !matches!(self, CatchClauseKind::Catch)
    }

    /// Whether a wildcard arm (`_`, a bare `let x`) of this clause receives
    /// panics. Elsewhere a panic passes over wildcard arms and is only
    /// caught by an arm that names its type.
    pub fn wildcard_traps_panics(self) -> bool {
        matches!(self, CatchClauseKind::CatchAllPanics)
    }

    /// Whether the clause's arms must also cover every panic (E0062
    /// otherwise): the boundary promise of `catch_all_panics`.
    pub fn requires_panic_coverage(self) -> bool {
        matches!(self, CatchClauseKind::CatchAllPanics)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatchClause {
    pub kind: CatchClauseKind,
    pub binding: PatId,
    /// Optional second binding for the error context: `catch (e, ctx) { ... }`
    pub stack_trace_binding: Option<PatId>,
    pub arms: Vec<CatchArmId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatchArm {
    pub pattern: PatId,
    pub body: ExprId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpreadField {
    pub expr: ExprId,
    pub position: usize,
}

/// Re-export `baml_base::Literal` as the canonical literal type.
pub type Literal = baml_base::Literal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetOrigin {
    Source,
    /// The global lowering synthesizes for a file with tests
    /// (`$tests_<file>`): a `testing.TestFile` holding the file's registrar,
    /// listed by the package's `$tests`.
    TestFile,
    /// The global one file of a package with tests also declares (`$tests`):
    /// every file's `$tests_<file>`, in file order. It is how the testing
    /// package finds a package's tests.
    TestList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionOrigin {
    UserDefined,
    Companion,
    Internal,
    /// Synthesized by the auto-derive pass (e.g. `to_json` / `from_json`
    /// methods generated on every user class).
    AutoDerive,
    /// The per-file test registrar lowering synthesizes for a file with
    /// tests (`$init_test_<file>`): the function the file's
    /// `$tests_<file>` global holds.
    TestInitializer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FunctionMetadata {
    /// Retain call tracing controls without an automatic invocation span.
    pub trace_passthrough: bool,
    /// Source directive (as opposed to compiler-generated metadata), for validation.
    pub explicit_trace_passthrough: bool,
    pub origin: FunctionOrigin,
    /// Marks compiler/runtime implementation details that are outside BAML's
    /// user-facing language surface.
    ///
    /// Language-internal functions are omitted from `baml describe` and other
    /// language-surface visibility views. This is independent of any future
    /// user-declared `pub`/`priv` access-control semantics.
    pub is_language_internal: bool,
}

impl FunctionMetadata {
    pub const fn user_facing(origin: FunctionOrigin) -> Self {
        Self {
            origin,
            is_language_internal: false,
            trace_passthrough: false,
            explicit_trace_passthrough: false,
        }
    }

    pub const fn language_internal(origin: FunctionOrigin) -> Self {
        Self {
            origin,
            is_language_internal: true,
            trace_passthrough: false,
            explicit_trace_passthrough: false,
        }
    }
}

/// The source form a [`Stmt::While`] was written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopOrigin {
    While,
    /// A C-style `for (init; cond; step)`. `init` is the `let` statement the
    /// desugaring placed before the loop; its bindings are per-iteration
    /// (each iteration's closures see their own copy, as in JS and Go), which
    /// MIR lowering implements by re-celling them at the top of the step.
    For {
        init: StmtId,
    },
}

/// Binary operators — matches those supported in `body.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    /// Null coalescing: `a ?? b` — returns `a` if non-null, else `b`.
    NullCoalesce,
}

impl std::fmt::Display for BinaryOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
            BinaryOp::BitAnd => "&",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
            BinaryOp::NullCoalesce => "??",
        };
        write!(f, "{s}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Not,
    Neg,
}

impl std::fmt::Display for UnaryOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            UnaryOp::Not => "!",
            UnaryOp::Neg => "-",
        };
        write!(f, "{s}")
    }
}

/// Compound assignment operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

// ── Top-Level Items ─────────────────────────────────────────────

/// Top-level item — the output unit of CST → AST lowering.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Function(FunctionDef),
    Class(ClassDef),
    Enum(EnumDef),
    Interface(InterfaceDef),
    TypeAlias(TypeAliasDef),
    Let(LetDef),
    ImplementsFor(ImplementsForDef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclarativeMeta {
    /// LLM function metadata (client name, prompt template).
    /// Present only for functions declared with `{ client ...; prompt ... }` syntax.
    /// The body is desugared to a synthetic `Expr` that constructs an
    /// `ai.FunctionSpec` and runs it through `ai.Agent`, while this field
    /// preserves the original declaration metadata.
    Llm(LlmBodyDef),
}

/// A trace hook attached with `/// baml:$trace=path.to.hook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceHookDirective {
    pub path: Vec<Name>,
    pub span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDef {
    pub name: Name,
    /// Generic type parameters (e.g., `["T", "U"]`). Empty for non-generic functions.
    pub generic_params: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub defaults: FunctionDefaults,
    pub return_type: Option<TypeExpr>,
    pub throws: Option<TypeExpr>,
    pub body: Option<FunctionBodyDef>,
    pub declarative_meta: Option<DeclarativeMeta>,
    pub metadata: FunctionMetadata,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<std::string::String>,
    /// True when declared with `inline function` (BEP-105).
    pub is_inline: bool,
    /// True when this fn is preceded by a `//baml:tagged_string` marker
    /// comment. BEP-049 §10: such fns are callable as tagged template
    /// tags (a tag name immediately followed by a backtick literal), and
    /// their first parameter must be `body: (...) -> TaggedString`.
    pub is_tagged_template_tag: bool,
    /// When this fn is preceded by `//baml:trust_me_bro` or
    /// `//baml:trust_me_bro(suspend)`, its body is a single literal string
    /// containing inline MIR.
    pub trust_me_bro: Option<TrustMeBroKind>,
    /// The `//rust:` directives a rust function is declared with.
    pub directives: RustDirectives,
    /// The `//baml:effects` declaration of an IO `rust function` (BEP-91).
    pub effects: Option<EffectTags>,
    /// The `//baml:dispatches` declaration of an async GC `rust function`
    /// (BEP-91).
    pub dispatches: Option<DispatchMethods>,
    /// Optional crate name from `rust "<crate>" function ...`. `None` for bare
    /// `rust function` (default crate) and non-rust functions.
    pub rust_crate: Option<Name>,
    /// Source span of the `"<crate>"` string literal when written.
    pub rust_crate_span: Option<TextRange>,
    /// Declaration-only trace policy; resolved in the declaration scope.
    pub trace_hook: Option<TraceHookDirective>,
    pub span: TextRange,
    pub name_span: TextRange,
}

/// Kind of `//baml:trust_me_bro` inline-MIR directive attached to a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrustMeBroKind {
    /// `//baml:trust_me_bro` — synchronous inline MIR (must not call any suspending op).
    Sync,
    /// `//baml:trust_me_bro(suspend)` — inline MIR invoking a suspending op (forbidden in `$init`).
    Suspend,
}

pub use baml_base::{RustDirective, RustDirectives};

/// What produced a [`LambdaDef`], where that changes how TIR types it.
///
/// Replaces matching on a synthetic `name` string, which could not distinguish
/// the cases without agreeing on a magic constant at a distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LambdaKind {
    /// Written in source as `(x) -> { … }`, or synthesized to behave exactly
    /// like one — the wrappers `lower_cst` builds around `test` / `testset`
    /// bodies so they can be passed to a registration call.
    Anonymous,
    /// The body wrapper `lower_spawn_expr` synthesizes for `spawn { … }`.
    /// Its throws surface is left open rather than defaulting to `never`,
    /// because the spawned body's errors surface through the `Future`.
    Spawn,
}

/// An anonymous function *value*, written inside an expression body.
///
/// Distinct from [`FunctionDef`], which describes a declared item. A lambda has
/// no name, no generic parameters (the parser rejects them), no attributes, no
/// docstring and no declarative metadata, and its body is always an expression
/// body — never a `rust function` builtin. Carrying only those fields keeps
/// those states unrepresentable rather than filling them with synthetic values
/// that every reader then has to know to ignore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LambdaDef {
    pub kind: LambdaKind,
    pub params: Vec<Param>,
    /// The lambda's parameter-default expressions, in their own arena.
    pub defaults: FunctionDefaults,
    pub return_type: Option<TypeExpr>,
    pub throws: Option<TypeExpr>,
    /// The lambda's body, as an expression in the *enclosing* body's arena.
    ///
    /// A lambda does not own an arena: its body is lowered into the body that
    /// contains it, exactly as rust-analyzer's `Expr::Closure { body: ExprId }`
    /// does. `None` when the lambda has no `BLOCK_EXPR` child (a parse failure).
    pub body: Option<ExprId>,
    /// The lambda's *declaration* span, which is not always the span its
    /// enclosing body records for the `Expr::Lambda` node: the synthetic
    /// lambdas that `lower_cst` builds for top-level `test` / `testset`
    /// registration carry an empty range here while their expression node
    /// carries the test block's real range.
    pub span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDefaults {
    pub exprs: ExprBody,
    pub source_map: AstSourceMap,
}

impl FunctionDefaults {
    pub fn empty() -> Self {
        Self {
            exprs: ExprBody::default(),
            source_map: AstSourceMap::new(),
        }
    }

    pub fn expr(&self, id: DefaultExprId) -> &Expr {
        &self.exprs.exprs[id.expr()]
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionBodyDef {
    Expr(ExprBody, AstSourceMap),
    /// Body is `rust function` or IO `rust function` — Rust-bound implementation.
    Builtin(BuiltinKind),
}

pub use baml_type::BuiltinKind;

/// Source geometry of an LLM function's prompt literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmPromptSpans {
    /// The whole literal (backtick or quoted), delimiters included.
    pub literal: TextRange,
    /// Every `${…}` construct inside it — interpolations and
    /// `${for}`/`${if}`/`${end…}` block tags. Offsets outside these (and
    /// inside `literal`) are prompt prose.
    pub code: Vec<TextRange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmBodyDef {
    pub client: Option<Name>,
    /// Pre-lowered companion bodies keyed by target name. The single-path
    /// world stashes exactly one: `"spec"` — the `<Fn>@spec` body, built in
    /// `lower_cst` while the CST backtick is still in hand (the AST must stay
    /// CST-free for Salsa: a rowan node is `!Send`), and read back by
    /// `companions::llm_spec`. Absent when the prompt or client is unusable
    /// (a migration diagnostic was emitted instead).
    pub companion_bodies: Vec<(std::string::String, (ExprBody, AstSourceMap))>,
    /// The prompt literal's source geometry, recorded while the CST is in
    /// hand: hover/navigation classify prompt PROSE (addressed to the
    /// `ai.prompt` driver) versus `${…}` code without re-deriving the
    /// desugared spec body's aliased spans. `None` when the prompt was
    /// unusable.
    pub prompt_spans: Option<LlmPromptSpans>,
    /// The prompt template as written, before it is flattened into the
    /// `"spec"` companion body. Its `ExprId`s index that body. Empty when the
    /// spec body was not synthesized.
    pub prompt_segments: Vec<TemplateSegment>,
    /// True when the function's `tools` field can hold tools at runtime:
    /// any value other than an absent field or a literal empty list (`tools
    /// []`). A non-literal expression (`tools: shared()`) counts as `true`
    /// even if it evaluates empty — the compile-time signal is conservative.
    /// No `@stream` companion is synthesized when set (streaming does not run
    /// the tool loop); `ai.stream.from_spec`'s runtime empty-toolbox check covers
    /// the dynamic cases.
    pub has_tools: bool,
    pub span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: Name,
    pub type_expr: Option<TypeExpr>,
    pub default: Option<DefaultExprId>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DefaultExprId(ExprId);

impl DefaultExprId {
    pub fn new(expr: ExprId) -> Self {
        Self(expr)
    }

    pub fn expr(self) -> ExprId {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassDef {
    pub name: Name,
    /// Declared `rust class`: an instance's state is a Rust value that BAML
    /// code cannot inspect.
    pub is_rust: bool,
    /// Optional crate name from `rust "<crate>" class ...`. `None` for bare
    /// `rust class` (default crate) and plain classes.
    pub rust_crate: Option<Name>,
    /// Source span of the `"<crate>"` string literal when written.
    pub rust_crate_span: Option<TextRange>,
    /// Generic type parameters (e.g., `["T"]` for `Array<T>`). Empty for non-generic classes.
    pub generic_params: Vec<GenericParam>,
    pub fields: Vec<FieldDef>,
    pub methods: Vec<FunctionDef>,
    pub attributes: Vec<TagAttr>,
    pub tag_exprs: TagExprs,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<std::string::String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

/// Definition of an `interface` declaration (BEP-044).
///
/// Interfaces declare a contract over fields and methods. Types opt in to
/// the contract with an `implements` block ([`ImplementsForDef`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceDef {
    pub name: Name,
    /// Generic type parameters (e.g., `["T"]` for `Container<T>`). Empty for non-generic interfaces.
    pub generic_params: Vec<GenericParam>,
    /// Required interfaces from `requires I1, I2, ...`. Each is parsed as a
    /// `TypeExpr` so we can accept generic requirements like `Container<int>`.
    pub requires: Vec<TypeExpr>,
    /// Field signatures declared on the interface. Interface fields cannot
    /// have default values — see BEP-044 §"Interface Fields".
    pub fields: Vec<FieldDef>,
    /// Associated type declarations on the interface (BEP-057).
    pub associated_types: Vec<AssociatedTypeDef>,
    /// Required methods (no body). Implementing classes must provide a body.
    pub required_methods: Vec<MethodSigDef>,
    /// Default methods (with body). Implementing classes inherit unless they override.
    pub default_methods: Vec<FunctionDef>,
    /// True when this interface is preceded by `//baml:in_class_only`,
    /// forbidding out-of-body `implement` blocks.
    pub in_class_only: bool,
    pub attributes: Vec<TagAttr>,
    pub docstring: Option<std::string::String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

/// Method signature declared in an interface body without a body — i.e., a
/// required method. Mirrors [`FunctionDef`] minus the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodSigDef {
    pub name: Name,
    pub generic_params: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub return_type: Option<TypeExpr>,
    pub throws: Option<TypeExpr>,
    pub docstring: Option<std::string::String>,
    /// True when written as `inline function` (rejected on interface signatures).
    pub is_inline: bool,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceFieldLinkDef {
    pub interface_field: Name,
    pub class_field: Name,
    pub span: TextRange,
    pub interface_field_span: TextRange,
    pub class_field_span: TextRange,
}

/// Where an `implements` block was written. The in-body spelling is
/// shorthand for the out-of-body one (`TYPE_SYSTEM.md`, "Interface
/// Implementations"); the origin is kept for the rules that read it — an
/// interface with fields can only be implemented in-body — and must not
/// influence resolution, dispatch or coherence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImplOrigin {
    /// `class C<T> { implements I { … } }`: the block's generics are the
    /// class's and its for-target is `C<T>`.
    InBody,
    /// `implements<…> I for T { … }` at the top level.
    OutOfBody,
}

/// An `implements` block (BEP-044), in either spelling: `implements I for T
/// { ... }` at the top level, or `implements I { ... }` inside the body of
/// the class it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplementsForDef {
    /// Generic type parameters on the implements block, each with its set of
    /// `&`-separated interface bounds (`<T>` → `(T, [])`; `<T extends A & B>` →
    /// `(T, [A, B])`). Empty bound list = unbounded.
    pub generic_params: Vec<GenericParam>,
    /// The interface being implemented.
    pub interface_target: TypeExpr,
    /// The type the interface is being implemented for.
    pub for_target: TypeExpr,
    /// Explicit mappings from interface fields to class fields.
    pub field_links: Vec<InterfaceFieldLinkDef>,
    /// Associated type bindings, e.g. `type Item = int`.
    pub associated_type_bindings: Vec<AssociatedTypeBindingDef>,
    /// Method definitions inside the block.
    pub methods: Vec<FunctionDef>,
    pub origin: ImplOrigin,
    /// True when written as `default implements<T> I for T { ... }` (BEP-104).
    pub is_default: bool,
    pub span: TextRange,
    pub docstring: Option<String>,
}

impl ImplementsForDef {
    /// Whether this block implements for `class` itself; see
    /// [`impl_is_for_class`].
    pub fn is_for_class(&self, class: &ClassDef) -> bool {
        impl_is_for_class(
            self.origin,
            self.generic_params.is_empty(),
            &self.for_target,
            &class.name,
        )
    }
}

/// Whether an `implements` block with these parts implements for the class
/// named `class_name` itself: written in its body, or written out-of-body for
/// exactly that class (no generics on the block, the class named bare). Such a
/// block's generics are the class's and its for-type is the class applied to
/// them; everything else is a free implementation with a for-type of its own.
/// The ONE rule, read by the AST's consumers and by HIR's `class_impls`.
pub fn impl_is_for_class(
    origin: ImplOrigin,
    no_generics: bool,
    for_target: &TypeExpr,
    class_name: &Name,
) -> bool {
    let TypeExprKind::Path {
        path, generic_args, ..
    } = &for_target.kind
    else {
        return false;
    };
    match origin {
        ImplOrigin::InBody => path.last() == Some(class_name),
        ImplOrigin::OutOfBody => {
            no_generics
                && generic_args.is_empty()
                && matches!(path.segments(), [name] if name == class_name)
        }
    }
}

/// The type a class's in-body `implements` blocks are for: the class applied
/// to its own generic parameters (`C<T, U>`), spanning its name.
pub fn class_self_type(
    class_name: &Name,
    generic_params: &[GenericParam],
    span: TextRange,
) -> TypeExpr {
    TypeExprKind::Path {
        path: Path::bare(class_name.clone()),
        generic_args: generic_params
            .iter()
            .map(|param| TypeExprKind::named(Path::bare(param.name.clone())).at(param.name_span))
            .collect(),
        associated_type_bindings: Vec::new(),
    }
    .at(span)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeDef {
    pub name: Name,
    pub bound: Option<TypeExpr>,
    pub default: Option<TypeExpr>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociatedTypeBindingDef {
    pub name: Name,
    pub type_expr: Option<TypeExpr>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDef {
    pub name: Name,
    /// Always present. A field written without a type is reported by the parser and
    /// recovers as [`TypeExprKind::Error`] — "no type" is not a kind of type, so it is
    /// not representable here.
    pub type_expr: TypeExpr,
    pub attributes: Vec<TagAttr>,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<std::string::String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDef {
    pub name: Name,
    pub variants: Vec<VariantDef>,
    pub attributes: Vec<TagAttr>,
    pub tag_exprs: TagExprs,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<std::string::String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantDef {
    pub name: Name,
    pub attributes: Vec<TagAttr>,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<std::string::String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasDef {
    pub name: Name,
    pub generic_params: Vec<GenericParam>,
    pub type_expr: Option<TypeExpr>,
    pub span: TextRange,
    pub name_span: TextRange,
    pub docstring: Option<String>,
}

/// A global variable (`const NAME: T = expr;` at file scope). Its initializer
/// runs once during `$init`, and the binding is immutable afterwards.
/// Carries an optional `ExprBody` initializer that flows through TIR type-checking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetDef {
    pub name: Name,
    /// The written `: T`, when the declaration has one. The binding's type is
    /// this annotation, which the initializer is checked against; without one
    /// it is the initializer's own (widened) type.
    pub type_annotation: Option<TypeExpr>,
    pub initializer: Option<(ExprBody, AstSourceMap)>,
    pub origin: LetOrigin,
    /// Joined `///` doc-comment lines preceding this declaration.
    pub docstring: Option<String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

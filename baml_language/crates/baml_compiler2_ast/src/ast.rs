use std::collections::{BTreeMap, BTreeSet};

use baml_base::{Name, Path};
use la_arena::{Arena, Idx};
use text_size::TextRange;

/// How a binding statement or pattern introduces its variable(s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BindingOwnership {
    #[default]
    Let,
    Const,
    Own,
    Borrow,
    BorrowMut,
}

impl BindingOwnership {
    pub const fn is_borrow(self) -> bool {
        matches!(self, Self::Borrow | Self::BorrowMut)
    }

    pub const fn is_mut_borrow(self) -> bool {
        matches!(self, Self::BorrowMut)
    }
}

/// Parameter ownership modifier on a function, method, lambda, or function type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ParamOwnership {
    #[default]
    Look,
    Mut,
    Own,
    Last,
}

impl ParamOwnership {
    pub const fn keyword(self) -> Option<&'static str> {
        match self {
            Self::Look => None,
            Self::Mut => Some(baml_words::MUT),
            Self::Own => Some(baml_words::OWN),
            Self::Last => Some(baml_words::LAST),
        }
    }
}

/// Argument / element / field pass modifier at a call or literal construction site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PassMode {
    #[default]
    None,
    Own,
    Mut,
}

impl PassMode {
    pub const fn keyword(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Own => Some(baml_words::OWN),
            Self::Mut => Some(baml_words::MUT),
        }
    }
}

/// Closure / function-type call capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ClosureKind {
    #[default]
    Shared,
    Mut,
    Once,
}

impl ClosureKind {
    pub const fn keyword(self) -> Option<&'static str> {
        match self {
            Self::Shared => None,
            Self::Mut => Some(baml_words::MUT),
            Self::Once => Some(baml_words::ONCE),
        }
    }
}

/// Explicit capture mode in a lambda or spawn capture list (`|own x, mut y|`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CaptureMode {
    #[default]
    Look,
    Own,
    Mut,
}

/// One entry in an explicit capture list (`|mut warehouse.mugs, own box|`).
/// Span-free so `ExprBody` preserves Salsa whitespace invariance; spans live in
/// [`AstSourceMap::lambda_capture_spans`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CaptureItem {
    pub mode: CaptureMode,
    pub path: Vec<Name>,
}

/// One borrowed place named in a `lends { ... }` clause.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LendsPlace {
    pub is_mut: bool,
    pub root: Name,
    pub fields: Vec<Name>,
}

impl std::fmt::Display for LendsPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_mut {
            write!(f, "{} ", baml_words::MUT)?;
        }
        write!(f, "{}", self.root)?;
        for field in &self.fields {
            write!(f, ".{field}")?;
        }
        Ok(())
    }
}

/// A function signature's or function type's `lends [mut] { place, ... }` clause.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LendsClause {
    pub ret_mut: bool,
    pub places: Vec<LendsPlace>,
}

impl std::fmt::Display for LendsClause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ", baml_words::LENDS)?;
        if self.ret_mut {
            write!(f, "{} ", baml_words::MUT)?;
        }
        write!(f, "{{")?;
        for (i, place) in self.places.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{place}")?;
        }
        write!(f, "}}")
    }
}

/// Lowered argument expressions for all `@` tags on a declaration
/// (a class and its fields, an enum and its variants, or a function).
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagAttr {
    pub path: Path,
    pub path_span: TextRange,
    pub args: Vec<CallArg>,
    pub label_spans: Vec<(ExprId, TextRange)>,
    pub span: TextRange,
}

impl TagAttr {
    pub fn dotted_name(&self) -> std::string::String {
        self.path
            .iter()
            .map(Name::as_str)
            .collect::<Vec<_>>()
            .join(".")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeExprKind {
    Path {
        path: Path,
        generic_args: Vec<TypeExpr>,
        associated_type_bindings: Vec<AssociatedTypeBinding>,
    },
    AssociatedTypeProjection {
        base: Box<TypeExpr>,
        interface: Option<Box<TypeExpr>>,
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
        inner: Box<TypeExpr>,
    },
    List {
        inner: Box<TypeExpr>,
    },
    Map {
        key: Box<TypeExpr>,
        value: Box<TypeExpr>,
    },
    Union {
        variants: Vec<TypeExpr>,
    },
    Tuple {
        elements: Vec<TypeExpr>,
    },
    Literal {
        value: baml_base::Literal,
    },
    /// Function type: `[mut|once] (params) -> return [lends ...] [throws E]`. Function *values* are
    /// realized, so a function type carries no generic parameters of its own —
    /// it may only reference type variables from the enclosing context.
    Function {
        kind: ClosureKind,
        params: Vec<FunctionTypeParam>,
        ret: Box<TypeExpr>,
        lends: Option<LendsClause>,
        throws: Option<Box<TypeExpr>>,
    },
    Unknown,
    Type,
    Error,
    Missing,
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
    pub fn at(self, span: TextRange) -> TypeExpr {
        TypeExpr { kind: self, span }
    }

    pub fn named(path: Path) -> Self {
        TypeExprKind::Path {
            path,
            generic_args: Vec::new(),
            associated_type_bindings: Vec::new(),
        }
    }
}

impl TypeExpr {
    #[must_use]
    pub fn with_span(mut self, span: TextRange) -> Self {
        self.span = span;
        self
    }
}

impl TypeExprKind {
    pub fn children_mut(&mut self) -> Vec<&mut TypeExpr> {
        let mut out = Vec::new();
        match self {
            TypeExprKind::Path {
                generic_args,
                associated_type_bindings,
                ..
            } => {
                out.extend(generic_args);
                for binding in associated_type_bindings {
                    out.push(&mut *binding.ty);
                }
            }
            TypeExprKind::AssociatedTypeProjection {
                base, interface, ..
            } => {
                out.push(&mut **base);
                if let Some(interface) = interface {
                    out.push(&mut **interface);
                }
            }
            TypeExprKind::Optional { inner } | TypeExprKind::List { inner } => {
                out.push(&mut **inner);
            }
            TypeExprKind::Map { key, value } => {
                out.push(&mut **key);
                out.push(&mut **value);
            }
            TypeExprKind::Union { variants: children }
            | TypeExprKind::Tuple { elements: children } => out.extend(children),
            TypeExprKind::Function {
                params,
                ret,
                throws,
                ..
            } => {
                for param in params {
                    out.push(&mut param.ty);
                }
                out.push(&mut **ret);
                if let Some(throws) = throws {
                    out.push(&mut **throws);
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
                kind,
                params,
                ret,
                lends,
                throws,
            } => {
                if let Some(kw) = kind.keyword() {
                    write!(f, "{kw} ")?;
                }
                write!(f, "(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    if let Some(kw) = p.ownership.keyword() {
                        write!(f, "{kw} ")?;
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
                if let Some(lends) = lends {
                    write!(f, " {lends}")?;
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FunctionTypeParam {
    pub ownership: ParamOwnership,
    pub name: Option<Name>,
    pub optional: bool,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssociatedTypeBinding {
    pub name: Name,
    pub ty: Box<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParam {
    pub name: Name,
    pub bounds: Vec<TypeExpr>,
    pub name_span: TextRange,
}

pub type ExprId = Idx<Expr>;
pub type StmtId = Idx<Stmt>;
pub type PatId = Idx<Pattern>;
pub type MatchArmId = Idx<MatchArm>;
pub type CatchArmId = Idx<CatchArm>;
pub type TypeAnnotId = Idx<TypeExpr>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprBody {
    pub exprs: Arena<Expr>,
    pub stmts: Arena<Stmt>,
    pub patterns: Arena<Pattern>,
    pub match_arms: Arena<MatchArm>,
    pub catch_arms: Arena<CatchArm>,
    pub type_annotations: Arena<TypeExpr>,
    pub tag_values: Vec<ExprId>,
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
                        let value = match a.mode.keyword() {
                            Some(kw) => format!("{kw} {value}"),
                            None => value,
                        };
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
                        let value = match a.mode.keyword() {
                            Some(kw) => format!("{kw} {value}"),
                            None => value,
                        };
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
            Expr::Scope { body, .. } => self.display_expr_inner(*body, depth + 1),
            Expr::BindingLifetime { target } => format!(
                "{} {}",
                baml_words::BINDING_LIFETIME,
                self.display_expr_inner(*target, depth + 1)
            ),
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
    pub type_binding_name_spans: BTreeMap<StmtId, TextRange>,
    pub match_arm_spans: Arena<TextRange>,
    pub type_annotation_spans: Arena<TextRange>,
    pub catch_arm_spans: Arena<TextRange>,
    pub member_access_member_spans: BTreeMap<ExprId, TextRange>,
    pub path_segment_spans: BTreeMap<ExprId, Vec<TextRange>>,
    pub call_arg_label_spans: BTreeMap<(ExprId, ExprId), TextRange>,
    pub object_field_name_spans: BTreeMap<(ExprId, ExprId), TextRange>,
    pub lambda_parameter_spans: BTreeMap<ExprId, Vec<TextRange>>,
    pub lambda_capture_spans: BTreeMap<ExprId, Vec<TextRange>>,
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
            lambda_capture_spans: BTreeMap::new(),
            synthetic_exprs: BTreeSet::new(),
            synthetic_stmts: BTreeSet::new(),
            synthetic_patterns: BTreeSet::new(),
        }
    }

    pub fn is_synthetic_expr(&self, id: ExprId) -> bool {
        self.synthetic_exprs.contains(&id)
    }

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

    pub fn stmt_span(&self, id: StmtId) -> TextRange {
        Self::span_at(&self.stmt_spans, id)
    }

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

    pub fn member_access_member_span(&self, id: ExprId) -> TextRange {
        self.member_name_span(id)
            .unwrap_or_else(|| self.expr_span(id))
    }

    pub fn path_segment_span(&self, id: ExprId, segment_idx: usize) -> TextRange {
        self.path_segment_spans
            .get(&id)
            .and_then(|spans| spans.get(segment_idx).copied())
            .unwrap_or_else(|| self.expr_span(id))
    }

    pub fn object_field_name_span(&self, object_id: ExprId, value_id: ExprId) -> TextRange {
        self.object_field_name_spans
            .get(&(object_id, value_id))
            .copied()
            .unwrap_or_else(|| self.expr_span(value_id))
    }

    pub fn lambda_parameter_span(&self, id: ExprId, parameter_index: usize) -> TextRange {
        self.lambda_parameter_spans
            .get(&id)
            .and_then(|spans| spans.get(parameter_index).copied())
            .unwrap_or_else(|| self.expr_span(id))
    }

    pub fn lambda_capture_span(&self, id: ExprId, capture_index: usize) -> TextRange {
        self.lambda_capture_spans
            .get(&id)
            .and_then(|spans| spans.get(capture_index).copied())
            .unwrap_or_else(|| self.expr_span(id))
    }

    pub fn bind_name_span(&self, id: PatId) -> Option<TextRange> {
        self.bind_name_spans.get(&id).copied()
    }

    pub fn type_binding_name_span(&self, id: StmtId) -> Option<TextRange> {
        self.type_binding_name_spans.get(&id).copied()
    }

    pub fn pattern_span(&self, id: PatId) -> TextRange {
        Self::span_at(&self.pattern_spans, id)
    }

    pub fn match_arm_span(&self, id: MatchArmId) -> TextRange {
        Self::span_at(&self.match_arm_spans, id)
    }

    pub fn type_annotation_span(&self, id: TypeAnnotId) -> TextRange {
        Self::span_at(&self.type_annotation_spans, id)
    }

    pub fn catch_arm_span(&self, id: CatchArmId) -> TextRange {
        Self::span_at(&self.catch_arm_spans, id)
    }
}

impl Default for AstSourceMap {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PropertySyntax {
    Explicit,
    Shorthand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectExprField {
    pub name: Name,
    pub value: ExprId,
    pub syntax: PropertySyntax,
    pub mode: PassMode,
}

impl ObjectExprField {
    pub fn explicit(name: Name, value: ExprId) -> Self {
        Self {
            name,
            value,
            syntax: PropertySyntax::Explicit,
            mode: PassMode::None,
        }
    }

    pub fn shorthand(name: Name, value: ExprId) -> Self {
        Self {
            name,
            value,
            syntax: PropertySyntax::Shorthand,
            mode: PassMode::None,
        }
    }

    #[must_use]
    pub fn with_mode(mut self, mode: PassMode) -> Self {
        self.mode = mode;
        self
    }
}

/// One member of an object literal, in source order. The order is semantic:
/// members are evaluated in it, and a later one overrides what an earlier one
/// gave the same field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectExprMember {
    /// `name: value`, or the shorthand `name`
    Field(ObjectExprField),
    /// `...object`: every field of the object, copied in at this position.
    Spread(ExprId),
}

impl ObjectExprMember {
    /// The member's expression: the field's value, or the spread's operand.
    pub fn expr(&self) -> ExprId {
        match self {
            Self::Field(field) => field.value,
            Self::Spread(expr) => *expr,
        }
    }

    /// The field, unless the member is a spread.
    pub fn as_field(&self) -> Option<&ObjectExprField> {
        match self {
            Self::Field(field) => Some(field),
            Self::Spread(_) => None,
        }
    }

    /// The fields written among `members`.
    pub fn fields(members: &[Self]) -> impl Iterator<Item = &ObjectExprField> {
        members.iter().filter_map(Self::as_field)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapExprEntry {
    pub key: ExprId,
    pub value: ExprId,
    pub mode: PassMode,
}

impl MapExprEntry {
    pub fn explicit(key: ExprId, value: ExprId) -> Self {
        Self {
            key,
            value,
            mode: PassMode::None,
        }
    }

    pub fn with_mode(key: ExprId, value: ExprId, mode: PassMode) -> Self {
        Self { key, value, mode }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapExprMember {
    Entry(MapExprEntry),
    Spread(ExprId),
}

impl MapExprMember {
    pub fn entry(key: ExprId, value: ExprId) -> Self {
        Self::Entry(MapExprEntry::explicit(key, value))
    }

    pub fn entry_with_mode(key: ExprId, value: ExprId, mode: PassMode) -> Self {
        Self::Entry(MapExprEntry::with_mode(key, value, mode))
    }

    pub fn exprs(&self) -> impl Iterator<Item = ExprId> + use<> {
        let (first, second) = match self {
            Self::Entry(entry) => (entry.key, Some(entry.value)),
            Self::Spread(expr) => (*expr, None),
        };
        std::iter::once(first).chain(second)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayExprElement {
    Item { expr: ExprId, mode: PassMode },
    Spread(ExprId),
}

impl ArrayExprElement {
    pub fn item(expr: ExprId) -> Self {
        Self::Item {
            expr,
            mode: PassMode::None,
        }
    }

    pub fn item_with_mode(expr: ExprId, mode: PassMode) -> Self {
        Self::Item { expr, mode }
    }

    pub fn expr(self) -> ExprId {
        match self {
            Self::Item { expr, .. } | Self::Spread(expr) => expr,
        }
    }

    pub fn mode(self) -> PassMode {
        match self {
            Self::Item { mode, .. } => mode,
            Self::Spread(_) => PassMode::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SiteToken {
    File,
    /// The file that a `quote` is written in. In an `inline function`, that is not
    /// the file of the call.
    QuoteFile,
    Line,
    Column,
    Function,
    PackageName,
}

impl SiteToken {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "__FILE__",
            Self::QuoteFile => "<file of the quote>",
            Self::Line => "__LINE__",
            Self::Column => "__COLUMN__",
            Self::Function => "__FUNCTION__",
            Self::PackageName => "__PACKAGE_NAME__",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Literal(Literal),
    SiteToken(SiteToken),
    ByteStringLiteral(Vec<u8>),
    Null,
    Path(Path),
    GenericApply {
        base: ExprId,
        type_args: Vec<TypeExpr>,
    },
    If {
        condition: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    IfLet {
        ownership: BindingOwnership,
        pattern: PatId,
        scrutinee: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    Match {
        scrutinee_ownership: BindingOwnership,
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
    Return {
        value: Option<ExprId>,
    },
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
        type_args: Vec<TypeExpr>,
        args: Vec<CallArg>,
    },
    Object {
        type_name: Path,
        type_args: Vec<TypeExpr>,
        members: Vec<ObjectExprMember>,
    },
    Array {
        elements: Vec<ArrayExprElement>,
    },
    Tuple {
        elements: Vec<ExprId>,
    },
    Map {
        members: Vec<MapExprMember>,
    },
    Block {
        stmts: Vec<StmtId>,
        tail_expr: Option<ExprId>,
    },
    /// `scope { … }`: `body`, a block, and then the wait for its tasks.
    Scope {
        body: ExprId,
        /// The launch (the call `spawn` lowers to) of every `spawn` that
        /// belongs to this scope, in source order. One in a closure, a
        /// `spawn` body, a `defer`, a tagged template or a nested `scope` does
        /// not.
        spawns: Vec<ExprId>,
    },
    /// `global_spawn [|captures|] [name] [with ...] { body }`: a detached task
    /// that does not belong to any enclosing `scope`.
    GlobalSpawn {
        /// Synthesized `Expr::Lambda` (with `LambdaKind::GlobalSpawn` and
        /// `captures`) holding the task body.
        lambda: ExprId,
        name: Option<ExprId>,
        with: Vec<ExprId>,
    },
    /// `binding_lifetime <target>`: compile-time lifetime witness for a binding.
    BindingLifetime {
        target: ExprId,
    },
    // These nodes are constructed purely in the HIR layer AFTER
    // name resolution as we can't know if it's a member access
    // until we know how to resolve the path
    MemberAccess {
        base: ExprId,
        member: Name,
    },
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
    OptionalMemberAccess {
        base: ExprId,
        member: Name,
    },
    Index {
        base: ExprId,
        index: ExprId,
    },
    Lambda(Box<LambdaDef>),
    OptionalIndex {
        base: ExprId,
        index: ExprId,
    },
    OptionalCall {
        callee: ExprId,
        args: Vec<CallArg>,
    },
    OptionalChain {
        expr: ExprId,
    },
    Template {
        tag: TemplateTag,
        segments: Vec<TemplateSegment>,
    },
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateTag {
    Default { elaborated: ExprId },
    Custom { tag: ExprId, body: ExprId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateSegment {
    Text(std::string::String),
    Interp(ExprId),
    Effect {
        /// The interpolation as written. It locates the segment in the
        /// source and is not itself evaluated.
        block: ExprId,
        stmts: Vec<StmtId>,
    },
    For {
        ownership: BindingOwnership,
        binding: PatId,
        collection: ExprId,
        body: Vec<TemplateSegment>,
    },
    CStyleFor {
        init: StmtId,
        cond: ExprId,
        step: Option<StmtId>,
        body: Vec<TemplateSegment>,
    },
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
    pub mode: PassMode,
    pub expr: ExprId,
}

impl CallArg {
    pub fn positional(expr: ExprId) -> Self {
        Self {
            label: None,
            mode: PassMode::None,
            expr,
        }
    }

    pub fn named(label: impl Into<Name>, expr: ExprId) -> Self {
        Self {
            label: Some(label.into()),
            mode: PassMode::None,
            expr,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt {
    Expr(ExprId),
    TypeBinding {
        name: Name,
        operand: ExprId,
        bounds: Vec<TypeExpr>,
        else_branch: Option<ExprId>,
    },
    Let {
        ownership: BindingOwnership,
        pattern: PatId,
        initializer: Option<ExprId>,
        origin: LetOrigin,
        else_branch: Option<ExprId>,
    },
    Drop {
        target: ExprId,
    },
    Lend {
        value: ExprId,
    },
    While {
        condition: ExprId,
        body: ExprId,
        after: Option<StmtId>,
        origin: LoopOrigin,
    },
    WhileLet {
        ownership: BindingOwnership,
        pattern: PatId,
        scrutinee: ExprId,
        body: ExprId,
    },
    For {
        ownership: BindingOwnership,
        binding: PatId,
        collection: ExprId,
        body: ExprId,
    },
    Return(Option<ExprId>),
    Throw {
        value: ExprId,
    },
    Break,
    Continue,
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
    Wildcard {
        ownership: Option<BindingOwnership>,
        subpat: Option<PatId>,
    },
    Bind {
        name: Name,
        subpat: Option<PatId>,
        ownership: Option<BindingOwnership>,
        is_mut: bool,
    },
    Class {
        class: Vec<Name>,
        generic_args: Vec<TypeExpr>,
        associated_type_bindings: Vec<AssociatedTypeBinding>,
        fields: Vec<FieldPat>,
        ownership: Option<BindingOwnership>,
    },
    Array {
        prefix: Vec<PatId>,
        rest: Option<ArrayRestPat>,
        suffix: Vec<PatId>,
        ascription: Option<TypeExpr>,
        ownership: Option<BindingOwnership>,
    },
    Tuple {
        elements: Vec<PatId>,
        ownership: Option<BindingOwnership>,
    },
    Type(TypeExpr),

    Or(Vec<PatId>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldPat {
    pub is_mut: bool,
    pub field: Name,
    pub field_span: text_size::TextRange,
    pub pat: PatId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayRestPat {
    pub pat: Option<PatId>,
}

impl Pattern {
    pub const fn wildcard() -> Self {
        Self::Wildcard {
            ownership: None,
            subpat: None,
        }
    }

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
            Pattern::Type(_) => {}
            Pattern::Wildcard { subpat, .. } => {
                if let Some(sp) = subpat {
                    patterns[*sp].collect_bound_names(patterns, out);
                }
            }
            Pattern::Bind { name, subpat, .. } => {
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
                ..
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
            Pattern::Tuple { elements, .. } => {
                for id in elements {
                    patterns[*id].collect_bound_names(patterns, out);
                }
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatchClauseKind {
    Catch,
    CatchAll,
    CatchAllPanics,
}

impl CatchClauseKind {
    pub fn keyword(self) -> &'static str {
        match self {
            CatchClauseKind::Catch => "catch",
            CatchClauseKind::CatchAll => "catch_all",
            CatchClauseKind::CatchAllPanics => "catch_all_panics",
        }
    }

    pub fn requires_error_coverage(self) -> bool {
        !matches!(self, CatchClauseKind::Catch)
    }

    pub fn wildcard_traps_panics(self) -> bool {
        matches!(self, CatchClauseKind::CatchAllPanics)
    }

    pub fn requires_panic_coverage(self) -> bool {
        matches!(self, CatchClauseKind::CatchAllPanics)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatchClause {
    pub kind: CatchClauseKind,
    pub binding: PatId,
    pub stack_trace_binding: Option<PatId>,
    pub arms: Vec<CatchArmId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatchArm {
    pub pattern: PatId,
    pub body: ExprId,
}

pub type Literal = baml_base::Literal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetOrigin {
    Source,
    Global,
    TestFile,
    TestList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionOrigin {
    UserDefined,
    Internal,
    AutoDerive,
    /// A `macro function`, which only the compiler calls.
    Macro,
    TestInitializer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FunctionMetadata {
    pub trace_passthrough: bool,
    pub explicit_trace_passthrough: bool,
    pub origin: FunctionOrigin,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopOrigin {
    While,
    For { init: StmtId },
}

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

/// A trace hook attached with `/// baml:$trace=path.to.hook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceHookDirective {
    pub path: Vec<Name>,
    pub span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDef {
    pub name: Name,
    pub generic_params: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub defaults: FunctionDefaults,
    pub return_type: Option<TypeExpr>,
    pub lends: Option<LendsClause>,
    pub throws: Option<TypeExpr>,
    pub body: Option<FunctionBodyDef>,
    pub metadata: FunctionMetadata,
    pub docstring: Option<std::string::String>,
    pub is_inline: bool,
    pub is_tagged_template_tag: bool,
    pub trust_me_bro: Option<TrustMeBroKind>,
    pub directives: RustDirectives,
    pub rust_crate: Option<Name>,
    pub rust_crate_span: Option<TextRange>,
    pub trace_hook: Option<TraceHookDirective>,
    pub attributes: Vec<TagAttr>,
    pub tag_exprs: TagExprs,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrustMeBroKind {
    Sync,
    Suspend,
}

pub use baml_base::{RustDirective, RustDirectives};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LambdaKind {
    Anonymous,
    Spawn,
    GlobalSpawn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LambdaDef {
    pub kind: LambdaKind,
    pub params: Vec<Param>,
    pub defaults: FunctionDefaults,
    pub return_type: Option<TypeExpr>,
    pub throws: Option<TypeExpr>,
    /// Explicit capture items from `|mut x, own y|` on a lambda or spawn.
    pub captures: Vec<CaptureItem>,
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
    Builtin(BuiltinKind),
}

pub use baml_type::BuiltinKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub ownership: ParamOwnership,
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
    pub is_rust: bool,
    pub rust_crate: Option<Name>,
    pub rust_crate_span: Option<TextRange>,
    pub generic_params: Vec<GenericParam>,
    pub fields: Vec<FieldDef>,
    pub methods: Vec<FunctionDef>,
    pub attributes: Vec<TagAttr>,
    pub tag_exprs: TagExprs,
    pub docstring: Option<std::string::String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceDef {
    pub name: Name,
    pub generic_params: Vec<GenericParam>,
    pub requires: Vec<TypeExpr>,
    pub fields: Vec<FieldDef>,
    pub associated_types: Vec<AssociatedTypeDef>,
    /// The default methods, which implementing classes inherit unless they
    /// override, then the required ones, whose `body` is `None`: implementing
    /// classes must provide it.
    pub methods: Vec<FunctionDef>,
    pub in_class_only: bool,
    pub attributes: Vec<TagAttr>,
    pub docstring: Option<std::string::String>,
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
    InBody,
    OutOfBody,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplementsForDef {
    pub generic_params: Vec<GenericParam>,
    pub interface_target: TypeExpr,
    pub for_target: TypeExpr,
    pub field_links: Vec<InterfaceFieldLinkDef>,
    pub associated_type_bindings: Vec<AssociatedTypeBindingDef>,
    pub methods: Vec<FunctionDef>,
    pub origin: ImplOrigin,
    pub is_default: bool,
    pub span: TextRange,
    pub docstring: Option<String>,
}

impl ImplementsForDef {
    pub fn is_for_class(&self, class: &ClassDef) -> bool {
        impl_is_for_class(
            self.origin,
            self.generic_params.is_empty(),
            &self.for_target,
            &class.name,
        )
    }
}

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
    pub is_mut: bool,
    pub name: Name,
    pub type_expr: TypeExpr,
    pub attributes: Vec<TagAttr>,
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
    pub docstring: Option<std::string::String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantDef {
    pub name: Name,
    pub attributes: Vec<TagAttr>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetDef {
    pub name: Name,
    pub type_annotation: Option<TypeExpr>,
    pub initializer: Option<(ExprBody, AstSourceMap)>,
    pub origin: LetOrigin,
    pub docstring: Option<String>,
    pub span: TextRange,
    pub name_span: TextRange,
}

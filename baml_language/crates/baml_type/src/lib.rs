use std::fmt;

pub use baml_base::qualified_name;
pub use baml_base::{ConcreteMediaKind, Literal, MediaKind, Name, Span};
use borsh::{BorshDeserialize, BorshSerialize};

pub mod accepts_null;
pub mod call_layout;
mod codegen_ty;
pub mod compiler_aliases;
mod crossing;
#[cfg(feature = "salsa")]
pub mod decl_cycles;
mod declaration_name;
mod defs;
mod family;
mod head;
pub mod int;
pub mod interned;
pub mod json_inhabit;
pub mod json_tags;
mod names;
pub mod normalize;
mod param;
#[cfg(feature = "salsa")]
pub mod pattern_overlap;
mod primitive;
mod realized_ty;
pub mod refs;
mod runtime_ty;
pub mod simplify_sap;
mod structural_interface;
pub mod template;
#[cfg(all(test, feature = "salsa"))]
pub(crate) mod test_roots;
pub mod throw_facts;
pub mod type_kind;
pub mod typetag;
#[cfg(feature = "salsa")]
pub mod unify;
pub mod user_facing;
pub mod wire;
mod wire_head;
pub use call_layout::{CallLayout, LayoutMismatch};
pub use crossing::{BoundaryClass, ClassCrossing};
pub use declaration_name::DeclarationName;
pub use defs::*;
pub use family::*;
pub use head::{Head, TaggedTypeName};
pub use int::IntShiftError;
pub use names::*;
pub use param::*;
pub use primitive::*;
pub use refs::{Boxed, CloneRef, ReadRef, RefLike, SameRepr};
pub use runtime_ty::*;
pub use structural_interface::StructuralInterface;
pub use template::SubstituteError;
pub use wire_head::{WireHead, WireTy};

pub const MAX_BIGINT_BITS: u64 = 1 << 28;

#[allow(clippy::cast_possible_truncation)]
pub const MAX_BIGINT_DECIMAL_DIGITS: usize = (MAX_BIGINT_BITS / 3 + 2) as usize;

pub type TypeName = QualifiedTypeName<Package>;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum Freshness {
    Fresh,
    Regular,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum FunctionParamMode {
    Required,
    Optional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum BuiltinKind {
    Vm,
    Io,
    Intrinsic,
    Spawn,
}

impl BuiltinKind {
    pub const fn lowers_at_call_site(self) -> bool {
        match self {
            BuiltinKind::Vm | BuiltinKind::Io => false,
            BuiltinKind::Intrinsic | BuiltinKind::Spawn => true,
        }
    }
}

fn dedup_and_collapse<N: Clone + PartialEq>(types: Vec<Ty<N>>) -> Ty<N> {
    flat_union(
        types,
        |ty| match ty {
            Ty::Union(members) => Ok(members),
            ty => Err(ty),
        },
        Ty::Never,
        Ty::Union,
    )
}

pub fn flat_union<T: PartialEq>(
    members: impl IntoIterator<Item = T>,
    as_union: impl Fn(T) -> Result<Box<[T]>, T>,
    never: T,
    union: impl FnOnce(Box<[T]>) -> T,
) -> T {
    fn splice<T: PartialEq>(
        members: impl IntoIterator<Item = T>,
        as_union: &impl Fn(T) -> Result<Box<[T]>, T>,
        out: &mut Vec<T>,
    ) {
        for member in members {
            match as_union(member) {
                Ok(nested) => splice(nested, as_union, out),
                Err(member) => {
                    if !out.contains(&member) {
                        out.push(member);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    splice(members, &as_union, &mut out);
    match <[T; 1]>::try_from(out) {
        Ok([only]) => only,
        Err(out) if out.is_empty() => never,
        Err(out) => union(out.into()),
    }
}

pub fn contains_ty_where<N: Clone>(ty: &Ty<N>, pred: &dyn Fn(&Ty<N>) -> bool) -> bool {
    if pred(ty) {
        return true;
    }
    let mut found = false;
    ty.visit_children(&mut |child| found = found || contains_ty_where(child, pred));
    found
}

pub fn contains_error<N: Clone>(ty: &Ty<N>) -> bool {
    contains_ty_where(ty, &|t| matches!(t, Ty::Error))
}

impl<N: Clone + PartialEq> Ty<N> {
    pub fn never() -> Self {
        Ty::Never
    }

    pub fn error() -> Self {
        Ty::Error
    }

    pub fn is_valid_impl_subject(&self) -> bool {
        match self {
            Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Uint8Array
            | Ty::Class(..)
            | Ty::Enum(..)
            | Ty::List(..)
            | Ty::Map { .. }
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst
            | Ty::Never
            | Ty::TypeVar(..)
            | Ty::AssociatedTypeProjection { .. } => true,
            Ty::Tuple(..)
            | Ty::Literal(..)
            | Ty::EnumVariant(..)
            | Ty::Interface(..)
            | Ty::Union(..)
            | Ty::Future(..)
            | Ty::Function { .. }
            | Ty::TypeAlias(..)
            | Ty::GenericTypeAlias(..)
            | Ty::Unknown
            | Ty::Error => false,
        }
    }

    pub fn is_concrete(&self) -> bool {
        match self {
            Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Uint8Array
            | Ty::Class(..)
            | Ty::Enum(..)
            | Ty::List(..)
            | Ty::Map { .. }
            | Ty::Tuple(..)
            | Ty::Function { .. }
            | Ty::Future(..)
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst => true,
            Ty::Union(..)
            | Ty::Interface(..)
            | Ty::Unknown
            | Ty::Literal(..)
            | Ty::EnumVariant(..)
            | Ty::Never
            | Ty::TypeVar(..)
            | Ty::AssociatedTypeProjection { .. }
            | Ty::TypeAlias(..)
            | Ty::GenericTypeAlias(..)
            | Ty::Error => false,
        }
    }

    pub fn from_primitive(primitive: PrimitiveType) -> Self {
        match primitive {
            PrimitiveType::Int => Ty::Int,
            PrimitiveType::Bigint => Ty::Bigint,
            PrimitiveType::Float => Ty::Float,
            PrimitiveType::String => Ty::String,
            PrimitiveType::Bool => Ty::Bool,
            PrimitiveType::Null => Ty::Null,
            PrimitiveType::Uint8Array => Ty::Uint8Array,
        }
    }

    pub fn int() -> Self {
        Ty::Int
    }

    pub fn float() -> Self {
        Ty::Float
    }

    pub fn string() -> Self {
        Ty::String
    }

    pub fn bool() -> Self {
        Ty::Bool
    }

    pub fn null() -> Self {
        Ty::Null
    }

    pub fn uint8array() -> Self {
        Ty::Uint8Array
    }

    pub fn optional(inner: Ty<N>) -> Self {
        match inner {
            Ty::Union(members) => {
                if members.iter().any(Ty::is_null) {
                    Ty::Union(members)
                } else {
                    let mut members = members.into_vec();
                    members.push(Ty::null());
                    Ty::Union(members.into())
                }
            }
            n @ Ty::Null => n,
            other => Ty::Union(Box::new([other, Ty::null()])),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Ty::Null)
    }

    pub fn is_nullable_union(&self) -> bool {
        matches!(self, Ty::Union(members) if members.iter().any(Ty::is_null))
    }

    pub fn strip_null(&self) -> Ty<N> {
        match self {
            Ty::Union(members) => {
                let non_null: Box<[Ty<N>]> =
                    members.iter().filter(|m| !m.is_null()).cloned().collect();
                match non_null.len() {
                    0 => self.clone(),
                    1 => non_null.into_iter().next().expect("len checked"),
                    _ => Ty::Union(non_null),
                }
            }
            _ => self.clone(),
        }
    }

    #[must_use]
    pub fn widen_fresh(self) -> Ty<N> {
        match self {
            Ty::Literal(lit, Freshness::Fresh) => {
                Ty::from_primitive(PrimitiveType::from_literal(&lit))
            }
            Ty::Union(members) => {
                let widened: Vec<Ty<N>> = members.into_iter().map(Ty::widen_fresh).collect();
                dedup_and_collapse(widened)
            }
            Ty::List(inner) => Ty::List(Box::new((*inner).widen_fresh())),
            Ty::Map { key: k, value: v } => Ty::Map {
                key: Box::new((*k).widen_fresh()),
                value: Box::new((*v).widen_fresh()),
            },
            Ty::Class(name, type_args) => {
                let widened: Box<[Ty<N>]> = type_args.into_iter().map(Ty::widen_fresh).collect();
                Ty::Class(name, widened)
            }
            Ty::Tuple(elements) => Ty::Tuple(elements.into_iter().map(Ty::widen_fresh).collect()),
            other => other,
        }
    }

    pub fn list(inner: Ty<N>) -> Self {
        Ty::List(Box::new(inner))
    }

    pub fn union(members: impl IntoIterator<Item = Ty<N>>) -> Self {
        Ty::Union(members.into_iter().collect())
    }

    pub fn unknown() -> Self {
        Ty::Unknown
    }

    pub fn type_var(name: &str) -> Self {
        Ty::TypeVar(ParamTy::new(0, Name::new(name)))
    }

    pub fn as_interface(&self) -> Option<Interface<N>> {
        match self {
            Ty::Interface(name, generics, associated_types) => Some(Interface::new(
                name.clone(),
                generics.clone(),
                associated_types.clone(),
            )),
            _ => None,
        }
    }

    pub fn resource() -> Self {
        Ty::Resource
    }

    pub fn prompt_ast() -> Self {
        Ty::PromptAst
    }

    pub fn type_type() -> Self {
        Ty::Type
    }
}

impl<N: Clone> LoweringTy<N> {
    pub fn int() -> Self {
        LoweringTy::Int
    }

    pub fn float() -> Self {
        LoweringTy::Float
    }

    pub fn string() -> Self {
        LoweringTy::String
    }

    pub fn bool() -> Self {
        LoweringTy::Bool
    }

    pub fn null() -> Self {
        LoweringTy::Null
    }

    pub fn never() -> Self {
        LoweringTy::Never
    }

    pub fn error() -> Self {
        LoweringTy::Error
    }

    pub fn infer() -> Self {
        LoweringTy::Infer
    }

    pub fn list(inner: LoweringTy<N>) -> Self {
        LoweringTy::List(Box::new(inner))
    }

    pub fn union(members: impl IntoIterator<Item = LoweringTy<N>>) -> Self {
        LoweringTy::Union(members.into_iter().collect())
    }

    pub fn optional(inner: LoweringTy<N>) -> Self {
        match inner {
            LoweringTy::Union(members) => {
                if members.iter().any(LoweringTy::is_null) {
                    LoweringTy::Union(members)
                } else {
                    let mut members = members.into_vec();
                    members.push(LoweringTy::null());
                    LoweringTy::Union(members.into())
                }
            }
            n @ LoweringTy::Null => n,
            other => LoweringTy::Union(Box::new([other, LoweringTy::null()])),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, LoweringTy::Null)
    }

    pub fn any_node(&self, pred: &mut impl FnMut(&LoweringTy<N>) -> bool) -> bool {
        if pred(self) {
            return true;
        }
        match self {
            LoweringTy::List(inner) => inner.any_node(pred),
            LoweringTy::Map { key, value, .. } => key.any_node(pred) || value.any_node(pred),
            LoweringTy::Union(members) | LoweringTy::Tuple(members) => {
                members.iter().any(|member| member.any_node(pred))
            }
            LoweringTy::Class(_, args) | LoweringTy::GenericTypeAlias(_, args) => {
                args.iter().any(|arg| arg.any_node(pred))
            }
            LoweringTy::Interface(_, args, pins) => {
                args.iter().any(|arg| arg.any_node(pred))
                    || pins.iter().any(|(_, ty)| ty.any_node(pred))
            }
            LoweringTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter().any(|param| param.ty.any_node(pred))
                    || ret.any_node(pred)
                    || throws.any_node(pred)
            }
            LoweringTy::Future(value, error) => value.any_node(pred) || error.any_node(pred),
            LoweringTy::AssociatedTypeProjection {
                base, interface, ..
            } => {
                base.any_node(pred)
                    || interface.generics.iter().any(|arg| arg.any_node(pred))
                    || interface
                        .associated_types
                        .iter()
                        .any(|(_, ty)| ty.any_node(pred))
            }
            LoweringTy::Int
            | LoweringTy::Bigint
            | LoweringTy::Float
            | LoweringTy::String
            | LoweringTy::Bool
            | LoweringTy::Null
            | LoweringTy::Uint8Array
            | LoweringTy::Literal(..)
            | LoweringTy::Enum(..)
            | LoweringTy::EnumVariant(..)
            | LoweringTy::Type
            | LoweringTy::Resource
            | LoweringTy::PromptAst
            | LoweringTy::TypeAlias(..)
            | LoweringTy::TypeVar(..)
            | LoweringTy::Unknown
            | LoweringTy::Never
            | LoweringTy::Error
            | LoweringTy::Infer => false,
        }
    }

    pub fn contains_hole(&self) -> bool {
        self.any_node(&mut |node| matches!(node, LoweringTy::Infer))
    }

    pub fn contains_error(&self) -> bool {
        self.any_node(&mut |node| matches!(node, LoweringTy::Error))
    }
}

impl<N: Clone> LoweringTy<N> {
    fn needs_postfix_parens(&self) -> bool {
        matches!(self, LoweringTy::Union(..) | LoweringTy::Function { .. })
    }

    fn needs_function_result_parens(&self) -> bool {
        matches!(self, LoweringTy::Function { .. })
    }
}

impl<N: Clone + HeadDisplay> LoweringTy<N> {
    fn fmt_as_postfix_base(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.needs_postfix_parens() {
            write!(f, "({self})")
        } else {
            write!(f, "{self}")
        }
    }

    fn fmt_as_function_result(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.needs_function_result_parens() {
            write!(f, "({self})")
        } else {
            write!(f, "{self}")
        }
    }
}

pub fn render_tuple(elements: &[String]) -> String {
    if elements.len() == 1 {
        format!("({},)", elements[0])
    } else {
        format!("({})", elements.join(", "))
    }
}

pub trait HeadDisplay {
    fn head_display_name(&self) -> String;
}

impl HeadDisplay for TypeName {
    fn head_display_name(&self) -> String {
        self.display_name().to_string()
    }
}

impl HeadDisplay for crate::head::TaggedTypeName {
    fn head_display_name(&self) -> String {
        self.name().display_name().to_string()
    }
}

impl HeadDisplay for crate::DeclarationName {
    fn head_display_name(&self) -> String {
        self.display_name().to_string()
    }
}

pub trait TyRenderStrategy<N = DefaultCompilerHead> {
    fn qtn(&self, qtn: &N) -> String;

    fn type_var(&self, name: &Name) -> String;
}

impl Ty<TypeName> {
    pub fn class(name: &str) -> Self {
        Ty::Class(TypeName::local(name.into()), Box::new([]))
    }
}

impl Ty<TypeName> {
    pub fn render_user_facing(&self) -> String {
        self.render_with(&CanonicalTyRender { user_facing: true })
    }
}

impl<N: Clone> LoweringTy<N> {
    fn render_as_postfix_base(&self, s: &dyn TyRenderStrategy<N>) -> String {
        let inner = self.render_with(s);
        if self.needs_postfix_parens() {
            format!("({inner})")
        } else {
            inner
        }
    }

    fn render_as_function_result(&self, s: &dyn TyRenderStrategy<N>) -> String {
        let inner = self.render_with(s);
        if self.needs_function_result_parens() {
            format!("({inner})")
        } else {
            inner
        }
    }

    pub fn render_with(&self, s: &dyn TyRenderStrategy<N>) -> String {
        match self {
            LoweringTy::Class(qn, type_args) | LoweringTy::GenericTypeAlias(qn, type_args) => {
                let mut out = s.qtn(qn);
                if !type_args.is_empty() {
                    let args: Vec<_> = type_args.iter().map(|a| a.render_with(s)).collect();
                    out.push('<');
                    out.push_str(&args.join(", "));
                    out.push('>');
                }
                out
            }
            LoweringTy::Interface(qn, type_args, associated_bindings) => {
                let mut out = s.qtn(qn);
                if !type_args.is_empty() || !associated_bindings.is_empty() {
                    let mut args: Vec<_> = type_args.iter().map(|a| a.render_with(s)).collect();
                    args.extend(
                        associated_bindings
                            .iter()
                            .map(|(name, ty)| format!("{name} = {}", ty.render_with(s))),
                    );
                    out.push('<');
                    out.push_str(&args.join(", "));
                    out.push('>');
                }
                out
            }
            LoweringTy::Enum(qn) | LoweringTy::TypeAlias(qn) => s.qtn(qn),
            LoweringTy::EnumVariant(qn, v) => format!("{}.{v}", s.qtn(qn)),
            LoweringTy::Int => PrimitiveType::Int.to_string(),
            LoweringTy::Bigint => PrimitiveType::Bigint.to_string(),
            LoweringTy::Float => PrimitiveType::Float.to_string(),
            LoweringTy::String => PrimitiveType::String.to_string(),
            LoweringTy::Bool => PrimitiveType::Bool.to_string(),
            LoweringTy::Null => PrimitiveType::Null.to_string(),
            LoweringTy::Uint8Array => PrimitiveType::Uint8Array.to_string(),
            LoweringTy::List(inner) => format!("{}[]", inner.render_as_postfix_base(s)),
            LoweringTy::Map {
                key: k, value: v, ..
            } => format!("map<{}, {}>", k.render_with(s), v.render_with(s)),
            LoweringTy::Union(members) => {
                members
                    .iter()
                    .map(|m| {
                        let rendered = m.render_with(s);
                        if matches!(m, LoweringTy::Function { .. }) {
                            format!("({rendered})")
                        } else {
                            rendered
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" | ")
            }
            LoweringTy::Tuple(elements) => {
                let parts: Vec<_> = elements.iter().map(|e| e.render_with(s)).collect();
                render_tuple(&parts)
            }
            LoweringTy::Literal(lit, _freshness) => lit.to_string(),
            LoweringTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                let ps: Vec<String> = params
                    .iter()
                    .map(|param| {
                        let ty = param.ty.render_with(s);
                        match (&param.name, param.mode) {
                            (Some(name), FunctionParamMode::Optional) => format!("{name}?: {ty}"),
                            (Some(name), FunctionParamMode::Required) => format!("{name}: {ty}"),
                            (None, _) => ty,
                        }
                    })
                    .collect();
                format!(
                    "({}) -> {} throws {}",
                    ps.join(", "),
                    ret.render_as_function_result(s),
                    throws.render_with(s),
                )
            }
            LoweringTy::TypeVar(param) => s.type_var(param.name()),
            LoweringTy::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => {
                format!(
                    "({} as {}).{}",
                    base.render_with(s),
                    interface.to_ty().render_with(s),
                    member
                )
            }
            LoweringTy::Never => "never".to_string(),
            LoweringTy::Unknown => "unknown".to_string(),

            LoweringTy::Type => "reflect.Type".to_string(),
            LoweringTy::Resource => "ai.Resource".to_string(),
            LoweringTy::PromptAst => "ai.Prompt".to_string(),
            LoweringTy::Error => "!error".to_string(),
            LoweringTy::Infer => "_".to_string(),
            LoweringTy::Future(value, error) => {
                format!(
                    "baml.future.Future<{}, {}>",
                    value.render_with(s),
                    error.render_with(s)
                )
            }
        }
    }
}

impl<N: Clone> Ty<N> {
    pub fn render_with(&self, s: &dyn TyRenderStrategy<N>) -> String {
        self.as_lowering_ty().render_with(s)
    }
}

impl<N: Clone + HeadDisplay> fmt::Display for Ty<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_lowering_ty(), f)
    }
}

pub struct CanonicalTyRender {
    pub user_facing: bool,
}

impl TyRenderStrategy<TypeName> for CanonicalTyRender {
    fn qtn(&self, qtn: &TypeName) -> String {
        qtn.render_dotted(self.user_facing)
    }

    fn type_var(&self, name: &Name) -> String {
        if self.user_facing && is_synthetic_effect_param(name) {
            "callback".to_string()
        } else {
            name.to_string()
        }
    }
}

impl<N: Clone> Interface<N> {
    pub fn tys(&self) -> impl Iterator<Item = &Ty<N>> {
        self.generics
            .iter()
            .chain(self.associated_types.iter().map(|(_, ty)| ty))
    }

    pub fn map_tys(&self, mut f: impl FnMut(&Ty<N>) -> Ty<N>) -> Interface<N> {
        Interface::new(
            self.name.clone(),
            self.generics.iter().map(&mut f).collect(),
            self.associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), f(ty)))
                .collect(),
        )
    }
}

impl<N: Clone + HeadDisplay> fmt::Display for LoweringTy<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoweringTy::Int => write!(f, "int"),
            LoweringTy::Float => write!(f, "float"),
            LoweringTy::String => write!(f, "string"),
            LoweringTy::Bool => write!(f, "bool"),
            LoweringTy::Null => write!(f, "null"),
            LoweringTy::Uint8Array => write!(f, "uint8array"),
            LoweringTy::Literal(lit, _) => match lit {
                Literal::Int(i) => write!(f, "{i}"),
                Literal::Bigint(n) => write!(f, "{n}n"),
                Literal::Float(s) => write!(f, "{s}"),
                Literal::String(s) => write!(f, "{s:?}"),
                Literal::Bool(b) => write!(f, "{b}"),
            },
            LoweringTy::Bigint => write!(f, "bigint"),
            LoweringTy::Class(tn, args) | LoweringTy::GenericTypeAlias(tn, args) => {
                write!(f, "{}", tn.head_display_name())?;
                if !args.is_empty() {
                    write!(f, "<")?;
                    for (i, arg) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{arg}")?;
                    }
                    write!(f, ">")?;
                }
                Ok(())
            }
            LoweringTy::Interface(tn, args, associated_bindings) => {
                write!(f, "{}", tn.head_display_name())?;
                if !args.is_empty() || !associated_bindings.is_empty() {
                    write!(f, "<")?;
                    let mut first = true;
                    for arg in args {
                        if !first {
                            write!(f, ", ")?;
                        }
                        first = false;
                        write!(f, "{arg}")?;
                    }
                    for (name, ty) in associated_bindings {
                        if !first {
                            write!(f, ", ")?;
                        }
                        first = false;
                        write!(f, "{name} = {ty}")?;
                    }
                    write!(f, ">")?;
                }
                Ok(())
            }
            LoweringTy::Enum(tn) => write!(f, "{}", tn.head_display_name()),
            LoweringTy::EnumVariant(tn, variant) => {
                write!(f, "{}.{variant}", tn.head_display_name())
            }
            LoweringTy::TypeAlias(tn) => write!(f, "{}", tn.head_display_name()),
            LoweringTy::List(inner) => {
                inner.fmt_as_postfix_base(f)?;
                write!(f, "[]")
            }
            LoweringTy::Map { key, value, .. } => write!(f, "map<{key}, {value}>"),
            LoweringTy::Tuple(elements) => {
                let parts: Vec<_> = elements.iter().map(ToString::to_string).collect();
                write!(f, "{}", render_tuple(&parts))
            }
            LoweringTy::Union(types) => {
                let parts: Vec<std::string::String> = types
                    .iter()
                    .map(|ty| {
                        let rendered = ty.to_string();
                        if matches!(ty, LoweringTy::Function { .. }) {
                            format!("({rendered})")
                        } else {
                            rendered
                        }
                    })
                    .collect();
                write!(f, "{}", parts.join(" | "))
            }
            LoweringTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                let param_strs: Vec<std::string::String> =
                    params.iter().map(|p| p.ty.to_string()).collect();
                write!(f, "({}) -> ", param_strs.join(", "))?;
                ret.fmt_as_function_result(f)?;
                write!(f, " throws {throws}")
            }
            LoweringTy::Unknown => write!(f, "unknown"),
            LoweringTy::Future(value, error) => {
                write!(f, "baml.future.Future<{value}, {error}>")
            }
            LoweringTy::TypeVar(name) => write!(f, "{name}"),
            LoweringTy::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => write!(f, "({base} as {}).{member}", interface.to_ty()),
            LoweringTy::Never => write!(f, "never"),
            LoweringTy::Error => write!(f, "<error>"),
            LoweringTy::Infer => write!(f, "_"),

            LoweringTy::Type => write!(f, "reflect.Type"),
            LoweringTy::Resource => write!(f, "ai.Resource"),
            LoweringTy::PromptAst => write!(f, "ai.Prompt"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty_int() -> Ty<TypeName> {
        Ty::Int
    }
    fn ty_float() -> Ty<TypeName> {
        Ty::Float
    }
    fn ty_string() -> Ty<TypeName> {
        Ty::String
    }
    fn ty_bool() -> Ty<TypeName> {
        Ty::Bool
    }

    #[test]
    fn from_primitive_preserves_primitive_kind() {
        for primitive in [
            PrimitiveType::Int,
            PrimitiveType::Bigint,
            PrimitiveType::Float,
            PrimitiveType::String,
            PrimitiveType::Bool,
            PrimitiveType::Null,
            PrimitiveType::Uint8Array,
        ] {
            assert_eq!(
                Ty::<TypeName>::from_primitive(primitive).to_string(),
                primitive.alias()
            );
        }
    }

    #[test]
    fn is_valid_impl_subject_classifies_variants() {
        let qtn = |n: &str| QualifiedTypeName::local(Name::new(n));
        let boxed = |t: Ty<TypeName>| Box::new(t);

        let valid = [
            ty_int(),
            Ty::class("Foo"),
            Ty::Enum(qtn("Color")),
            Ty::list(ty_int()),
            Ty::Map {
                key: boxed(ty_string()),
                value: boxed(ty_int()),
            },
            Ty::Type,
            Ty::<TypeName>::resource(),
            Ty::<TypeName>::prompt_ast(),
            Ty::Never,
            Ty::type_var("T"),
            Ty::AssociatedTypeProjection {
                base: boxed(Ty::type_var("T")),
                interface: Box::new(Interface::new(qtn("Iterator"), Box::new([]), Box::new([]))),
                member: Name::new("Item"),
            },
        ];
        for ty in &valid {
            assert!(ty.is_valid_impl_subject(), "{ty:?} should be implementable");
        }

        let invalid = [
            Ty::<TypeName>::Literal(Literal::Int(1), Freshness::Regular),
            Ty::EnumVariant(qtn("Color"), Name::new("Red")),
            Ty::Interface(qtn("I"), Box::new([]), Box::new([])),
            Ty::union([ty_int(), ty_string()]),
            Ty::Future(boxed(ty_int()), boxed(Ty::<TypeName>::null())),
            Ty::Function {
                params: Box::new([]),
                ret: boxed(Ty::<TypeName>::null()),
                throws: boxed(Ty::<TypeName>::null()),
            },
            Ty::TypeAlias(qtn("A")),
            Ty::Unknown,
            Ty::<TypeName>::unknown(),
            Ty::Error,
        ];
        for ty in &invalid {
            assert!(
                !ty.is_valid_impl_subject(),
                "{ty:?} should not be implementable"
            );
        }
    }

    #[test]
    fn is_concrete_classifies_variants() {
        let qtn = |n: &str| QualifiedTypeName::local(Name::new(n));
        let boxed = |t: Ty<TypeName>| Box::new(t);

        let concrete = [
            ty_int(),
            Ty::Bigint,
            ty_float(),
            ty_string(),
            ty_bool(),
            Ty::<TypeName>::null(),
            Ty::class("Foo"),
            Ty::Enum(qtn("Color")),
            Ty::list(ty_int()),
            Ty::Map {
                key: boxed(ty_string()),
                value: boxed(ty_int()),
            },
            Ty::Tuple(Box::new([ty_int(), ty_string()])),
            Ty::Tuple(Box::new([
                Ty::union([ty_int(), ty_string()]),
                Ty::<TypeName>::Literal(Literal::Int(1), Freshness::Regular),
            ])),
            Ty::Function {
                params: Box::new([]),
                ret: boxed(Ty::<TypeName>::null()),
                throws: boxed(Ty::<TypeName>::null()),
            },
            Ty::Future(boxed(ty_int()), boxed(Ty::<TypeName>::null())),
            Ty::Type,
            Ty::<TypeName>::resource(),
            Ty::<TypeName>::prompt_ast(),
        ];
        for ty in &concrete {
            assert!(ty.is_concrete(), "{ty:?} should be concrete");
        }

        let not_concrete = [
            Ty::union([ty_int(), ty_string()]),
            Ty::Interface(qtn("I"), Box::new([]), Box::new([])),
            Ty::Unknown,
            Ty::<TypeName>::Literal(Literal::Int(1), Freshness::Regular),
            Ty::EnumVariant(qtn("Color"), Name::new("Red")),
            Ty::Never,
            Ty::type_var("T"),
            Ty::AssociatedTypeProjection {
                base: boxed(Ty::type_var("T")),
                interface: Box::new(Interface::new(qtn("Iterator"), Box::new([]), Box::new([]))),
                member: Name::new("Item"),
            },
            Ty::TypeAlias(qtn("A")),
            Ty::Error,
        ];
        for ty in &not_concrete {
            assert!(!ty.is_concrete(), "{ty:?} should not be concrete");
        }
    }

    #[test]
    fn test_display_opaque_types() {
        assert_eq!(Ty::<TypeName>::resource().to_string(), "ai.Resource");
        assert_eq!(Ty::<TypeName>::prompt_ast().to_string(), "ai.Prompt");
        assert_eq!(Ty::<TypeName>::type_type().to_string(), "reflect.Type");
    }

    #[test]
    fn test_opaque_constructors_build_concrete_variants() {
        assert!(matches!(Ty::<TypeName>::resource(), Ty::Resource));
        assert!(matches!(Ty::<TypeName>::prompt_ast(), Ty::PromptAst));
        assert!(matches!(Ty::<TypeName>::type_type(), Ty::Type));
        assert!(!matches!(Ty::<TypeName>::resource(), Ty::Type));
    }

    #[test]
    fn test_display_nullable_union_is_plain_union() {
        let ty = Ty::optional(Ty::union([ty_int(), ty_string()]));
        assert_eq!(ty.to_string(), "int | string | null");
    }

    #[test]
    fn test_display_list_union_parenthesized() {
        let ty = Ty::list(Ty::union([ty_int(), ty_string()]));
        assert_eq!(ty.to_string(), "(int | string)[]");
    }

    #[test]
    fn test_function_display_parenthesizes_nested_function_returns() {
        let ty = Ty::Function {
            params: Box::new([]),
            ret: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(None, ty_int())]),
                ret: Box::new(ty_string()),
                throws: Box::new(Ty::<TypeName>::Never {}),
            }),
            throws: Box::new(Ty::<TypeName>::Never {}),
        };

        assert_eq!(
            ty.to_string(),
            "() -> ((int) -> string throws never) throws never"
        );
    }

    #[test]
    fn test_function_display_parenthesizes_function_postfix_types() {
        let callback = Ty::Function {
            params: Box::new([FunctionParamTy::required(None, ty_int())]),
            ret: Box::new(ty_string()),
            throws: Box::new(Ty::<TypeName>::Never {}),
        };

        assert_eq!(
            Ty::optional(callback.clone()).to_string(),
            "((int) -> string throws never) | null"
        );
        assert_eq!(
            Ty::list(callback).to_string(),
            "((int) -> string throws never)[]"
        );
    }
}

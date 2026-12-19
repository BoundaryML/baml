use std::{cell::RefCell, collections::HashSet};

use rustc_hash::FxHashMap;

#[cfg(feature = "salsa")]
use crate::DeclName;
use crate::{
    DefaultCompilerHead, FunctionParamMode, FunctionParamTy, Head, Interface, Literal, Name,
    ParamTy, Ty, TypeName,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WellKnownHead {
    AnyFunction,
    AnyClass,
}

impl WellKnownHead {
    pub const ALL: [Self; 2] = [Self::AnyFunction, Self::AnyClass];

    pub const fn item(self) -> baml_base::LangItem {
        match self {
            Self::AnyFunction => baml_base::lang_item!(Reflect: AnyFunction),
            Self::AnyClass => baml_base::lang_item!(Reflect: AnyClass),
        }
    }
}

pub trait SpelledHead: Head {
    fn well_known(head: WellKnownHead) -> Self;
}

impl SpelledHead for TypeName {
    fn well_known(head: WellKnownHead) -> Self {
        TypeName::of_lang_item(head.item())
    }
}

#[cfg(feature = "salsa")]
#[deprecated = "every LangFacts site is a boundary awaiting a real fact context — supply one (compiler: the scope's Facts) instead of comparing fact-free"]
#[derive(Debug, Clone, Copy)]
pub struct LangFacts(pub baml_base::LangRoots);

#[cfg(feature = "salsa")]
#[expect(
    deprecated,
    reason = "naming `LangFacts` to define its own trait impl fires the lint; this is \
              the type's definition, not a consumer site to migrate off it"
)]
impl TypeContext<DeclName> for LangFacts {
    fn well_known(&self, head: WellKnownHead) -> Option<DeclName> {
        well_known_decl(self.0, head)
    }

    fn alias_def(&self, _name: &DeclName) -> Option<Ty> {
        None
    }

    fn implements_interface(&self, _concrete: &Ty, _interface: &Interface) -> bool {
        false
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface> {
        Vec::new()
    }

    fn interface_requires(&self, _sub: &Interface, _sup: &Interface) -> bool {
        false
    }

    fn enum_variants(&self, _name: &DeclName) -> Option<Vec<Name>> {
        None
    }

    fn associated_type_bound(&self, _interface: &Interface, _assoc: Name) -> Vec<Interface> {
        Vec::new()
    }

    fn project(
        &self,
        _base: &Ty,
        _interface: &Interface,
        _member: &Name,
        _fuel: u32,
    ) -> ProjectionStep {
        ProjectionStep::Opaque
    }
}

#[cfg(feature = "salsa")]
pub fn well_known_decl(lang: baml_base::LangRoots, head: WellKnownHead) -> Option<DeclName> {
    DeclName::of_lang_item(lang, head.item())
}

fn is_any_function<H: Head, C: TypeContext<H>>(head: &H, ctx: &C) -> bool {
    ctx.well_known(WellKnownHead::AnyFunction)
        .is_some_and(|any_function| *head == any_function)
}

fn is_any_class<H: Head, C: TypeContext<H>>(head: &H, ctx: &C) -> bool {
    ctx.well_known(WellKnownHead::AnyClass)
        .is_some_and(|any_class| *head == any_class)
}

pub(crate) const PROJECTION_REDUCTION_FUEL: u32 = 256;

pub enum ProjectionStep<H: Head = DefaultCompilerHead> {
    Reduced(Ty<H>),
    Opaque,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation<A> {
    Known(std::cmp::Ordering),
    Arbitrary(std::cmp::Ordering, A),
}

impl<A> Relation<A> {
    pub fn ordering(&self) -> std::cmp::Ordering {
        match self {
            Relation::Known(ordering) | Relation::Arbitrary(ordering, _) => *ordering,
        }
    }
}

pub trait HeadOrder<H: Head> {
    type Arbitrary;

    fn relation(&self, a: &H, b: &H) -> Relation<Self::Arbitrary>;
}

pub trait WrittenOrder<H: Head> {
    fn ordering(&self, a: &H, b: &H) -> std::cmp::Ordering;
}

impl<H: Head, O: HeadOrder<H> + ?Sized> WrittenOrder<H> for O {
    fn ordering(&self, a: &H, b: &H) -> std::cmp::Ordering {
        self.relation(a, b).ordering()
    }
}

pub trait PackageOrder<P> {
    type Arbitrary;

    fn relation(&self, a: &P, b: &P) -> Relation<Self::Arbitrary>;
}

impl<P, O: PackageOrder<P> + ?Sized> PackageOrder<P> for &O {
    type Arbitrary = O::Arbitrary;

    fn relation(&self, a: &P, b: &P) -> Relation<Self::Arbitrary> {
        (**self).relation(a, b)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ByPackage<O>(pub O);

impl<P, O> HeadOrder<crate::QualifiedTypeName<P>> for ByPackage<O>
where
    crate::QualifiedTypeName<P>: Head,
    O: PackageOrder<P>,
{
    type Arbitrary = O::Arbitrary;

    fn relation(
        &self,
        a: &crate::QualifiedTypeName<P>,
        b: &crate::QualifiedTypeName<P>,
    ) -> Relation<Self::Arbitrary> {
        match self.0.relation(a.key(), b.key()) {
            Relation::Known(std::cmp::Ordering::Equal) => Relation::Known(
                a.namespace()
                    .cmp(b.namespace())
                    .then_with(|| a.name().cmp(b.name())),
            ),
            relation @ (Relation::Known(_) | Relation::Arbitrary(..)) => relation,
        }
    }
}

pub trait TypeContext<H: Head = DefaultCompilerHead> {
    fn well_known(&self, head: WellKnownHead) -> Option<H>;

    fn alias_def(&self, name: &H) -> Option<Ty<H>>;

    fn generic_alias_template(&self, _name: &H) -> Option<(Vec<ParamTy>, Ty<H>)> {
        None
    }

    fn generic_alias_def(&self, name: &H, args: &[Ty<H>]) -> Option<Ty<H>> {
        let (params, body) = self.generic_alias_template(name)?;
        Some(crate::substitute_params(&body, &params, args))
    }

    fn implements_interface(&self, concrete: &Ty<H>, interface: &Interface<H>) -> bool;

    fn type_var_bound(&self, param: &ParamTy) -> Vec<Interface<H>>;

    fn interface_requires(&self, sub: &Interface<H>, sup: &Interface<H>) -> bool;

    fn enum_variants(&self, name: &H) -> Option<Vec<Name>>;

    fn associated_type_bound(&self, interface: &Interface<H>, assoc: Name) -> Vec<Interface<H>>;

    fn project(
        &self,
        base: &Ty<H>,
        interface: &Interface<H>,
        member: &Name,
        fuel: u32,
    ) -> ProjectionStep<H>;

    fn head_order(&self) -> Option<&dyn WrittenOrder<H>> {
        None
    }

    fn normalize(&self, ty: &Ty<H>) -> Ty<H>
    where
        Self: Sized,
    {
        NormalTy::canonical_render(ty, self)
    }

    fn equivalent(&self, a: &Ty<H>, b: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        if a == b {
            return true;
        }
        if heads_definitely_differ(a, b) {
            return false;
        }
        NormalTy::canonical(a, self) == NormalTy::canonical(b, self)
    }

    fn is_subtype(&self, sub: &Ty<H>, sup: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        if sub == sup {
            return true;
        }
        if !matches!((sub, sup), (Ty::Interface(..), Ty::Interface(..)))
            && heads_definitely_differ(sub, sup)
        {
            return false;
        }
        let sub = NormalTy::canonical(sub, self);
        let sup = NormalTy::canonical(sup, self);
        sub.is_subtype_of(&sup, self, &mut HashSet::new())
    }

    fn definitely_disjoint(&self, a: &Ty<H>, b: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        NormalTy::canonical(a, self).is_disjoint_from(&NormalTy::canonical(b, self))
    }

    fn definitely_equal(&self, a: &Ty<H>, b: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        let a = NormalTy::canonical(a, self);
        a.is_unoverridable_singleton() && a == NormalTy::canonical(b, self)
    }

    fn constant_equality(&self, a: &Ty<H>, b: &Ty<H>) -> Option<bool>
    where
        Self: Sized,
    {
        let a = NormalTy::canonical(a, self);
        let b = NormalTy::canonical(b, self);
        if a.is_disjoint_from(&b) {
            Some(false)
        } else if a.is_unoverridable_singleton() && a == b {
            Some(true)
        } else {
            None
        }
    }
}

#[deprecated = "every NoFacts site is a boundary awaiting a real fact context — supply one (compiler: GlobalTypeContext; runtime: the VM / an engine-side context) instead of comparing fact-free"]
pub struct NoFacts;

#[expect(
    deprecated,
    reason = "naming `NoFacts` to define its own trait impl fires the lint; this is \
              the type's definition, not a consumer site to migrate off it"
)]
impl<H: SpelledHead> TypeContext<H> for NoFacts {
    fn well_known(&self, head: WellKnownHead) -> Option<H> {
        Some(H::well_known(head))
    }

    fn alias_def(&self, _name: &H) -> Option<Ty<H>> {
        None
    }

    fn implements_interface(&self, _concrete: &Ty<H>, _interface: &Interface<H>) -> bool {
        false
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface<H>> {
        Vec::new()
    }

    fn interface_requires(&self, _sub: &Interface<H>, _sup: &Interface<H>) -> bool {
        false
    }

    fn enum_variants(&self, _name: &H) -> Option<Vec<Name>> {
        None
    }

    fn associated_type_bound(&self, _interface: &Interface<H>, _assoc: Name) -> Vec<Interface<H>> {
        Vec::new()
    }

    fn project(
        &self,
        _base: &Ty<H>,
        _interface: &Interface<H>,
        _member: &Name,
        _fuel: u32,
    ) -> ProjectionStep<H> {
        ProjectionStep::Opaque
    }
}

struct Unaliased<'a, C>(&'a C);

impl<H: Head, C: TypeContext<H>> TypeContext<H> for Unaliased<'_, C> {
    fn well_known(&self, head: WellKnownHead) -> Option<H> {
        self.0.well_known(head)
    }
    fn alias_def(&self, _name: &H) -> Option<Ty<H>> {
        None
    }
    fn implements_interface(&self, concrete: &Ty<H>, interface: &Interface<H>) -> bool {
        self.0.implements_interface(concrete, interface)
    }
    fn type_var_bound(&self, param: &ParamTy) -> Vec<Interface<H>> {
        self.0.type_var_bound(param)
    }
    fn interface_requires(&self, sub: &Interface<H>, sup: &Interface<H>) -> bool {
        self.0.interface_requires(sub, sup)
    }
    fn enum_variants(&self, name: &H) -> Option<Vec<Name>> {
        self.0.enum_variants(name)
    }
    fn associated_type_bound(&self, interface: &Interface<H>, assoc: Name) -> Vec<Interface<H>> {
        self.0.associated_type_bound(interface, assoc)
    }
    fn project(
        &self,
        base: &Ty<H>,
        interface: &Interface<H>,
        member: &Name,
        fuel: u32,
    ) -> ProjectionStep<H> {
        self.0.project(base, interface, member, fuel)
    }
    fn head_order(&self) -> Option<&dyn WrittenOrder<H>> {
        self.0.head_order()
    }
}

pub fn normalize<H: Head, C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> Ty<H> {
    ctx.normalize(ty)
}

pub fn in_written_order<H: Head, C: TypeContext<H>>(
    members: impl IntoIterator<Item = Ty<H>>,
    ctx: &C,
) -> Vec<Ty<H>> {
    let mut keyed: Vec<(NormalTy<H>, Ty<H>)> = members
        .into_iter()
        .map(|member| {
            let (normal, _) = NormalTy::canonical_bottom_up(&member, ctx, &mut HashSet::new());
            (normal, member)
        })
        .collect();
    let Some(order) = ctx.head_order() else {
        keyed.sort();
        return keyed.into_iter().map(|(_, member)| member).collect();
    };
    let mut heads: Vec<H> = Vec::new();
    for (_, member) in &keyed {
        member.visit_heads(&mut |head| heads.push(head.clone()));
    }
    heads.sort_by(|a, b| order.ordering(a, b));
    heads.dedup();
    let place = |head: &H| {
        heads
            .binary_search_by(|probe| order.ordering(probe, head))
            .unwrap_or_else(|_| unreachable!("every head of a member was gathered"))
    };
    let mut keyed: Vec<(NormalTy<H>, Ty<usize>, Ty<H>)> = keyed
        .into_iter()
        .map(|(normal, member)| (normal, member.map_heads(&mut |head| place(head)), member))
        .collect();
    keyed.sort_by(|(a, a_spelled, _), (b, b_spelled, _)| {
        a.cmp_written(b, order)
            .then_with(|| a_spelled.cmp(b_spelled))
    });
    keyed.into_iter().map(|(_, _, member)| member).collect()
}

pub fn equivalent<H: Head, C: TypeContext<H>>(a: &Ty<H>, b: &Ty<H>, ctx: &C) -> bool {
    ctx.equivalent(a, b)
}

pub fn is_subtype<H: Head, C: TypeContext<H>>(sub: &Ty<H>, sup: &Ty<H>, ctx: &C) -> bool {
    ctx.is_subtype(sub, sup)
}

pub fn is_string_key<H: Head, C: TypeContext<H>>(key: &Ty<H>, ctx: &C) -> bool {
    ctx.is_subtype(key, &Ty::string())
}

fn heads_definitely_differ<H: Head>(a: &Ty<H>, b: &Ty<H>) -> bool {
    match (a, b) {
        (Ty::Class(q1, ..), Ty::Class(q2, ..))
        | (Ty::Interface(q1, ..), Ty::Interface(q2, ..))
        | (Ty::Enum(q1, ..), Ty::Enum(q2, ..)) => q1 != q2,
        (Ty::EnumVariant(q1, v1, ..), Ty::EnumVariant(q2, v2, ..)) => q1 != q2 || v1 != v2,
        _ => categories_differ(Category::of_head(a), Category::of_head(b)),
    }
}

fn categories_differ(a: Option<Category>, b: Option<Category>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a != b)
}

pub fn definitely_disjoint<H: Head, C: TypeContext<H>>(a: &Ty<H>, b: &Ty<H>, ctx: &C) -> bool {
    ctx.definitely_disjoint(a, b)
}

pub fn definitely_equal<H: Head, C: TypeContext<H>>(a: &Ty<H>, b: &Ty<H>, ctx: &C) -> bool {
    ctx.definitely_equal(a, b)
}

impl<H: Head> NormalTy<H> {
    fn canonical<C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> NormalTy<H> {
        Self::canonical_with(ty, ctx, &mut HashSet::new())
    }

    fn canonical_with<C: TypeContext<H>>(
        ty: &Ty<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> NormalTy<H> {
        let (t, saw_mu) = Self::canonical_bottom_up(ty, ctx, assumptions);
        if saw_mu && t.contains_mu() {
            mu::canonicalize_mu(t, ctx)
        } else {
            t
        }
    }

    fn canonical_render<C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> Ty<H> {
        let (t, saw_mu) = Self::canonical_bottom_up(ty, ctx, &mut HashSet::new());
        if saw_mu && t.contains_mu() {
            mu::canonicalize_mu_with_render(t, ctx).1
        } else {
            t.in_written_order(ctx).into_ty()
        }
    }

    fn render_unaliased<C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> Ty<H> {
        let (t, saw_mu) = Self::canonical_bottom_up(ty, &Unaliased(ctx), &mut HashSet::new());
        debug_assert!(!saw_mu, "a type with no alias expanded has no binder");
        t.in_written_order(ctx).into_ty()
    }

    fn canonical_bottom_up<C: TypeContext<H>>(
        ty: &Ty<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> (NormalTy<H>, bool) {
        let named = NormalTy::from_ty(ty, ctx, &mut HashSet::new(), PROJECTION_REDUCTION_FUEL);
        let mut saw_mu = false;
        let resolved = named.resolve_binders(&mut Vec::new(), &mut saw_mu);
        (resolved.canonicalize(ctx, saw_mu, assumptions), saw_mu)
    }

    fn contains_mu(&self) -> bool {
        match self {
            NormalTy::Mu { .. } => true,
            NormalTy::RecVar(_) => false,
            NormalTy::List(inner) => inner.contains_mu(),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.contains_mu() || value.contains_mu()
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(NormalTy::contains_mu)
            }
            NormalTy::Class(_, args) | NormalTy::OpaqueGenericAlias(_, args) => {
                args.iter().any(NormalTy::contains_mu)
            }
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(NormalTy::contains_mu)
                    || bindings.iter().any(|(_, t)| t.contains_mu())
            }
            NormalTy::Function {
                params,
                ret,
                throws,
            } => {
                params.iter().any(|p| p.ty.contains_mu())
                    || ret.contains_mu()
                    || throws.contains_mu()
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.contains_mu() || interface.contains_mu(),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }
}

#[derive(PartialEq, Eq)]
enum Category {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
    Type,
    Resource,
    PromptAst,
    Class,
    List,
    Map,
    Tuple,
    Enum,
    Function,
    Future,
}

impl<H: Head> NormalTy<H> {
    fn head_category(&self) -> Option<Category> {
        Some(match self {
            NormalTy::Int | NormalTy::Literal(Literal::Int(_)) => Category::Int,
            NormalTy::Bigint | NormalTy::Literal(Literal::Bigint(_)) => Category::Bigint,
            NormalTy::Float | NormalTy::Literal(Literal::Float(_)) => Category::Float,
            NormalTy::String | NormalTy::Literal(Literal::String(_)) => Category::String,
            NormalTy::Bool | NormalTy::Literal(Literal::Bool(_)) => Category::Bool,
            NormalTy::Null => Category::Null,
            NormalTy::Uint8Array => Category::Uint8Array,
            NormalTy::Type => Category::Type,
            NormalTy::Resource => Category::Resource,
            NormalTy::PromptAst => Category::PromptAst,
            NormalTy::Class(..) => Category::Class,
            NormalTy::List(_) => Category::List,
            NormalTy::Map { .. } => Category::Map,
            NormalTy::Tuple(_) => Category::Tuple,
            NormalTy::Enum(_) | NormalTy::EnumVariant(..) => Category::Enum,
            NormalTy::Function { .. } => Category::Function,
            NormalTy::Future(..) => Category::Future,
            NormalTy::Mu { body, .. } => return body.head_category(),
            NormalTy::Interface(..)
            | NormalTy::Union(_)
            | NormalTy::AssociatedTypeProjection { .. }
            | NormalTy::RecVar(_)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::OpaqueGenericAlias(..)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => return None,
        })
    }

    fn is_ground(&self) -> bool {
        match self {
            NormalTy::Error
            | NormalTy::TypeVar(_)
            | NormalTy::AssociatedTypeProjection { .. }
            | NormalTy::OpaqueAlias(_)
            | NormalTy::OpaqueGenericAlias(..) => false,
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::Unknown
            | NormalTy::Never
            | NormalTy::RecVar(_) => true,
            NormalTy::List(inner) | NormalTy::Mu { body: inner, .. } => inner.is_ground(),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.is_ground() && value.is_ground()
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().all(NormalTy::is_ground)
            }
            NormalTy::Class(_, args) | NormalTy::Interface(_, args, _) => {
                args.iter().all(NormalTy::is_ground)
            }
            NormalTy::Function {
                params,
                ret,
                throws,
            } => {
                params.iter().all(|p| p.ty.is_ground()) && ret.is_ground() && throws.is_ground()
            }
        }
    }

    fn arg_forces_disjoint(&self, other: &NormalTy<H>) -> bool {
        self.is_ground()
            && other.is_ground()
            && self != other
            && !self.contains_mu()
            && !other.contains_mu()
    }

    fn is_disjoint_from(&self, other: &NormalTy<H>) -> bool {
        match (self, other) {
            (NormalTy::Mu { .. }, _) | (_, NormalTy::Mu { .. })
                if self.has_unguarded_mu() || other.has_unguarded_mu() =>
            {
                false
            }
            (NormalTy::Mu { .. }, _) => self.unfold().is_disjoint_from(other),
            (_, NormalTy::Mu { .. }) => self.is_disjoint_from(&other.unfold()),

            (NormalTy::Union(members), rhs) => members.iter().all(|m| m.is_disjoint_from(rhs)),
            (lhs, NormalTy::Union(members)) => members.iter().all(|m| lhs.is_disjoint_from(m)),

            (NormalTy::Class(c, xa), NormalTy::Class(d, xb)) => {
                c != d
                    || xa.len() != xb.len()
                    || xa.iter().zip(xb).any(|(x, y)| x.arg_forces_disjoint(y))
            }
            (NormalTy::List(a), NormalTy::List(b)) => a.arg_forces_disjoint(b),
            (NormalTy::Map { key: k1, value: v1 }, NormalTy::Map { key: k2, value: v2 }) => {
                k1.arg_forces_disjoint(k2) || v1.arg_forces_disjoint(v2)
            }
            (NormalTy::Future(v1, e1), NormalTy::Future(v2, e2)) => {
                v1.arg_forces_disjoint(v2) || e1.arg_forces_disjoint(e2)
            }

            (NormalTy::Tuple(xa), NormalTy::Tuple(xb)) => {
                xa.len() != xb.len() || xa.iter().zip(xb).any(|(x, y)| x.is_disjoint_from(y))
            }

            (NormalTy::Function { .. }, NormalTy::Function { .. }) => false,

            (NormalTy::Enum(e), NormalTy::Enum(f))
            | (NormalTy::EnumVariant(e, _), NormalTy::EnumVariant(f, _))
            | (NormalTy::EnumVariant(e, _), NormalTy::Enum(f))
            | (NormalTy::Enum(f), NormalTy::EnumVariant(e, _)) => e != f,

            (NormalTy::Literal(x), NormalTy::Literal(y)) => {
                !matches!(x, Literal::Float(_)) && !matches!(y, Literal::Float(_)) && x != y
            }
            (NormalTy::Literal(lit), rhs) | (rhs, NormalTy::Literal(lit)) => {
                match rhs.head_category() {
                    Some(cat) => cat != Category::of_literal(lit),
                    None => false,
                }
            }

            _ => match (self.head_category(), other.head_category()) {
                (Some(x), Some(y)) => x != y,
                _ => false,
            },
        }
    }

    fn is_unoverridable_singleton(&self) -> bool {
        matches!(
            self,
            NormalTy::Null
                | NormalTy::Literal(
                    Literal::Int(_) | Literal::Bigint(_) | Literal::String(_) | Literal::Bool(_)
                )
        )
    }
}

macro_rules! family_head_category {
    ($ty:expr, $($member:ident)::+ $(, $none:pat)*) => {
        Some(match $ty {
            $($member)::+::Int => Category::Int,
            $($member)::+::Bigint => Category::Bigint,
            $($member)::+::Float => Category::Float,
            $($member)::+::String => Category::String,
            $($member)::+::Bool => Category::Bool,
            $($member)::+::Literal(lit, _) => Category::of_literal(lit),
            $($member)::+::Null => Category::Null,
            $($member)::+::Uint8Array => Category::Uint8Array,
            $($member)::+::Type => Category::Type,
            $($member)::+::Resource => Category::Resource,
            $($member)::+::PromptAst => Category::PromptAst,
            $($member)::+::Class(..) => Category::Class,
            $($member)::+::List(_) => Category::List,
            $($member)::+::Map { .. } => Category::Map,
            $($member)::+::Enum(_) | $($member)::+::EnumVariant(..) => Category::Enum,
            $($member)::+::Function { .. } => Category::Function,
            $($member)::+::Future(..) => Category::Future,
            $($member)::+::Interface(..)
            | $($member)::+::Tuple(_)
            | $($member)::+::Union(_)
            | $($member)::+::TypeAlias(_)
            | $($member)::+::GenericTypeAlias(..)
            | $($member)::+::TypeVar(_)
            | $($member)::+::AssociatedTypeProjection { .. }
            | $($member)::+::Unknown
            | $($member)::+::Never
            | $($member)::+::Error
            $(| $none)* => return None,
        })
    };
}

impl Category {
    fn of_literal(lit: &Literal) -> Category {
        match lit {
            Literal::Int(_) => Category::Int,
            Literal::Bigint(_) => Category::Bigint,
            Literal::Float(_) => Category::Float,
            Literal::String(_) => Category::String,
            Literal::Bool(_) => Category::Bool,
        }
    }

    fn of_head<H: Head>(ty: &Ty<H>) -> Option<Category> {
        family_head_category!(ty, Ty)
    }

    fn of_interned_head(ty: &interned::InferTy) -> Option<Category> {
        family_head_category!(ty, interned::InferTy, interned::InferTy::InferVar { .. })
    }
}

trait MuPhase<H: Head> {
    type Binder: Clone + std::fmt::Debug + PartialEq + Eq + PartialOrd + Ord + std::hash::Hash;
    type Var: Clone + std::fmt::Debug + PartialEq + Eq + PartialOrd + Ord + std::hash::Hash;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Named {}

impl<H: Head> MuPhase<H> for Named {
    type Binder = H;
    type Var = H;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Canonical {}

impl<H: Head> MuPhase<H> for Canonical {
    type Binder = MuDisplay<H>;
    type Var = u32;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum NormalTy<H: Head = DefaultCompilerHead, P: MuPhase<H> = Canonical> {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
    Type,
    Resource,
    PromptAst,
    Literal(Literal),
    Class(H, Vec<NormalTy<H, P>>),
    Interface(H, Vec<NormalTy<H, P>>, Vec<(Name, NormalTy<H, P>)>),
    Enum(H),
    EnumVariant(H, Name),
    List(Box<NormalTy<H, P>>),
    Map {
        key: Box<NormalTy<H, P>>,
        value: Box<NormalTy<H, P>>,
    },
    Union(Vec<NormalTy<H, P>>),
    Tuple(Vec<NormalTy<H, P>>),
    Function {
        params: Vec<NormalParam<H, P>>,
        ret: Box<NormalTy<H, P>>,
        throws: Box<NormalTy<H, P>>,
    },
    Future(Box<NormalTy<H, P>>, Box<NormalTy<H, P>>),
    AssociatedTypeProjection {
        base: Box<NormalTy<H, P>>,
        interface: Box<NormalTy<H, P>>,
        member: Name,
    },
    Mu {
        binder: P::Binder,
        body: Box<NormalTy<H, P>>,
    },
    RecVar(P::Var),
    TypeVar(ParamTy),
    OpaqueAlias(H),
    OpaqueGenericAlias(H, Vec<NormalTy<H, P>>),
    Never,
    Unknown,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct NormalParam<H: Head, P: MuPhase<H> = Canonical> {
    name: Option<Name>,
    ty: NormalTy<H, P>,
    mode: FunctionParamMode,
}

#[derive(Debug, Clone)]
struct MuDisplay<H: Head> {
    name: Option<H>,
    rendered: Box<Ty<H>>,
}

impl<H: Head> PartialEq for MuDisplay<H> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<H: Head> Eq for MuDisplay<H> {}

impl<H: Head> PartialOrd for MuDisplay<H> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<H: Head> Ord for MuDisplay<H> {
    fn cmp(&self, _other: &Self) -> std::cmp::Ordering {
        std::cmp::Ordering::Equal
    }
}

impl<H: Head> std::hash::Hash for MuDisplay<H> {
    fn hash<S: std::hash::Hasher>(&self, _state: &mut S) {}
}

impl<H: Head> NormalTy<H, Named> {

    fn from_ty<C: TypeContext<H>>(
        ty: &Ty<H>,
        ctx: &C,
        expanding: &mut HashSet<H>,
        fuel: u32,
    ) -> NormalTy<H, Named> {
        match ty {
            Ty::Int => NormalTy::Int,
            Ty::Bigint => NormalTy::Bigint,
            Ty::Float => NormalTy::Float,
            Ty::String => NormalTy::String,
            Ty::Bool => NormalTy::Bool,
            Ty::Null => NormalTy::Null,
            Ty::Uint8Array => NormalTy::Uint8Array,
            Ty::Type => NormalTy::Type,
            Ty::Resource => NormalTy::Resource,
            Ty::PromptAst => NormalTy::PromptAst,
            Ty::Unknown => NormalTy::Unknown,
            Ty::Never => NormalTy::Never,
            Ty::Error => NormalTy::Error,
            Ty::Literal(lit, _freshness) => NormalTy::Literal(lit.clone()),
            Ty::Class(qn, args) => {
                NormalTy::Class(qn.clone(), Self::from_tys(args, ctx, expanding, fuel))
            }
            Ty::Interface(qn, args, bindings) => {
                let mut bindings: Vec<_> = bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), Self::from_ty(ty, ctx, expanding, fuel)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::Interface(
                    qn.clone(),
                    Self::from_tys(args, ctx, expanding, fuel),
                    bindings,
                )
            }
            Ty::Enum(qn) => NormalTy::Enum(qn.clone()),
            Ty::EnumVariant(qn, v) => NormalTy::EnumVariant(qn.clone(), v.clone()),
            Ty::List(inner) => NormalTy::List(Box::new(Self::from_ty(inner, ctx, expanding, fuel))),
            Ty::Map { key, value, .. } => NormalTy::Map {
                key: Box::new(Self::from_ty(key, ctx, expanding, fuel)),
                value: Box::new(Self::from_ty(value, ctx, expanding, fuel)),
            },
            Ty::Union(members) => NormalTy::Union(Self::from_tys(members, ctx, expanding, fuel)),
            Ty::Tuple(elements) => NormalTy::Tuple(Self::from_tys(elements, ctx, expanding, fuel)),
            Ty::Function {
                params,
                ret,
                throws,
                ..
            } => NormalTy::Function {
                params: params
                    .iter()
                    .map(|p| NormalParam {
                        name: p.name.clone(),
                        ty: Self::from_ty(&p.ty, ctx, expanding, fuel),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(Self::from_ty(ret, ctx, expanding, fuel)),
                throws: Box::new(Self::from_ty(throws, ctx, expanding, fuel)),
            },
            Ty::Future(value, error) => NormalTy::Future(
                Box::new(Self::from_ty(value, ctx, expanding, fuel)),
                Box::new(Self::from_ty(error, ctx, expanding, fuel)),
            ),
            Ty::TypeVar(name) => NormalTy::TypeVar(name.clone()),
            Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => {
                if fuel > 0
                    && let ProjectionStep::Reduced(reduced) =
                        ctx.project(base, interface, member, fuel)
                {
                    return Self::from_ty(&reduced, ctx, expanding, fuel - 1);
                }
                NormalTy::AssociatedTypeProjection {
                    base: Box::new(Self::from_ty(base, ctx, expanding, fuel)),
                    interface: Box::new(Self::from_ty(&interface.to_ty(), ctx, expanding, fuel)),
                    member: member.clone(),
                }
            }
            Ty::TypeAlias(qn) => {
                if expanding.contains(qn) {
                    return NormalTy::RecVar(qn.clone());
                }
                let Some(def) = ctx.alias_def(qn) else {
                    return NormalTy::OpaqueAlias(qn.clone());
                };
                expanding.insert(qn.clone());
                let body = Self::from_ty(&def, ctx, expanding, fuel);
                expanding.remove(qn);
                if body.mentions_rec_var(qn) {
                    NormalTy::Mu {
                        binder: qn.clone(),
                        body: Box::new(body),
                    }
                } else {
                    body
                }
            }
            Ty::GenericTypeAlias(qn, args) => {
                if fuel > 0
                    && let Some(def) = ctx.generic_alias_def(qn, args)
                {
                    return Self::from_ty(&def, ctx, expanding, fuel - 1);
                }
                NormalTy::OpaqueGenericAlias(qn.clone(), Self::from_tys(args, ctx, expanding, fuel))
            }
        }
    }

    fn from_tys<C: TypeContext<H>>(
        tys: &[Ty<H>],
        ctx: &C,
        expanding: &mut HashSet<H>,
        fuel: u32,
    ) -> Vec<NormalTy<H, Named>> {
        tys.iter()
            .map(|t| Self::from_ty(t, ctx, expanding, fuel))
            .collect()
    }

    fn mentions_rec_var(&self, var: &H) -> bool {
        match self {
            NormalTy::RecVar(v) => v == var,
            NormalTy::Mu { binder: v, body } => v != var && body.mentions_rec_var(var),
            NormalTy::Class(_, args) | NormalTy::OpaqueGenericAlias(_, args) => {
                args.iter().any(|a| a.mentions_rec_var(var))
            }
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(|a| a.mentions_rec_var(var))
                    || bindings.iter().any(|(_, t)| t.mentions_rec_var(var))
            }
            NormalTy::List(inner) => inner.mentions_rec_var(var),
            NormalTy::Map { key, value } => {
                key.mentions_rec_var(var) || value.mentions_rec_var(var)
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(|m| m.mentions_rec_var(var))
            }
            NormalTy::Function {
                params,
                ret,
                throws,
            } => {
                params.iter().any(|p| p.ty.mentions_rec_var(var))
                    || ret.mentions_rec_var(var)
                    || throws.mentions_rec_var(var)
            }
            NormalTy::Future(value, error) => {
                value.mentions_rec_var(var) || error.mentions_rec_var(var)
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.mentions_rec_var(var) || interface.mentions_rec_var(var),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }

    fn legacy_render(&self) -> Ty<H> {
        match self {
            NormalTy::Int => Ty::Int,
            NormalTy::Bigint => Ty::Bigint,
            NormalTy::Float => Ty::Float,
            NormalTy::String => Ty::String,
            NormalTy::Bool => Ty::Bool,
            NormalTy::Null => Ty::Null,
            NormalTy::Uint8Array => Ty::Uint8Array,
            NormalTy::Type => Ty::Type,
            NormalTy::Resource => Ty::Resource,
            NormalTy::PromptAst => Ty::PromptAst,
            NormalTy::Unknown => Ty::Unknown,
            NormalTy::Never => Ty::Never,
            NormalTy::Error => Ty::Error,
            NormalTy::Literal(lit) => Ty::Literal(lit.clone(), crate::Freshness::Regular),
            NormalTy::Class(qn, args) => Ty::Class(
                qn.clone(),
                args.iter().map(NormalTy::legacy_render).collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => Ty::Interface(
                qn.clone(),
                args.iter().map(NormalTy::legacy_render).collect(),
                bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), ty.legacy_render()))
                    .collect(),
            ),
            NormalTy::Enum(qn) => Ty::Enum(qn.clone()),
            NormalTy::EnumVariant(qn, v) => Ty::EnumVariant(qn.clone(), v.clone()),
            NormalTy::List(inner) => Ty::List(Box::new(inner.legacy_render())),
            NormalTy::Map { key, value } => Ty::Map {
                key: Box::new(key.legacy_render()),
                value: Box::new(value.legacy_render()),
            },
            NormalTy::Union(members) => {
                Ty::Union(members.iter().map(NormalTy::legacy_render).collect())
            }
            NormalTy::Tuple(elements) => {
                Ty::Tuple(elements.iter().map(NormalTy::legacy_render).collect())
            }
            NormalTy::Function {
                params,
                ret,
                throws,
            } => Ty::Function {
                params: params
                    .iter()
                    .map(|p| FunctionParamTy {
                        name: p.name.clone(),
                        ty: p.ty.legacy_render(),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(ret.legacy_render()),
                throws: Box::new(throws.legacy_render()),
            },
            NormalTy::Future(value, error) => Ty::Future(
                Box::new(value.legacy_render()),
                Box::new(error.legacy_render()),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => Ty::AssociatedTypeProjection {
                base: Box::new(base.legacy_render()),
                interface: Box::new(match &**interface {
                    NormalTy::Interface(name, generics, bindings) => Interface {
                        name: name.clone(),
                        generics: generics.iter().map(NormalTy::legacy_render).collect(),
                        associated_types: bindings
                            .iter()
                            .map(|(name, ty)| (name.clone(), ty.legacy_render()))
                            .collect(),
                    },
                    _ => unreachable!("projection qualifier is an interface"),
                }),
                member: member.clone(),
            },
            NormalTy::TypeVar(name) => Ty::TypeVar(name.clone()),
            NormalTy::Mu { body, .. } => body.legacy_render(),
            NormalTy::RecVar(qn) | NormalTy::OpaqueAlias(qn) => Ty::TypeAlias(qn.clone()),
            NormalTy::OpaqueGenericAlias(qn, args) => Ty::GenericTypeAlias(
                qn.clone(),
                args.iter().map(NormalTy::legacy_render).collect(),
            ),
        }
    }

    fn resolve_binders(self, stack: &mut Vec<H>, saw_mu: &mut bool) -> NormalTy<H> {
        match self {
            NormalTy::Mu { binder, body } => {
                debug_assert!(
                    body.mentions_rec_var(&binder),
                    "from_ty emitted a vacuous μ-binder"
                );
                *saw_mu = true;
                let display = MuDisplay {
                    name: Some(binder.clone()),
                    rendered: Box::new(body.legacy_render()),
                };
                stack.push(binder);
                let body = body.resolve_binders(stack, saw_mu);
                stack.pop();
                NormalTy::Mu {
                    binder: display,
                    body: Box::new(body),
                }
            }
            NormalTy::RecVar(qn) => {
                let index = stack
                    .iter()
                    .rev()
                    .position(|v| *v == qn)
                    .unwrap_or_else(|| {
                        unreachable!(
                            "from_ty emits a RecVar only while its alias is on the \
                             expanding path, so its binder is on the stack"
                        )
                    });
                NormalTy::RecVar(index as u32)
            }
            NormalTy::Class(qn, args) => NormalTy::Class(
                qn,
                args.into_iter()
                    .map(|a| a.resolve_binders(stack, saw_mu))
                    .collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => NormalTy::Interface(
                qn,
                args.into_iter()
                    .map(|a| a.resolve_binders(stack, saw_mu))
                    .collect(),
                bindings
                    .into_iter()
                    .map(|(n, t)| (n, t.resolve_binders(stack, saw_mu)))
                    .collect(),
            ),
            NormalTy::List(inner) => NormalTy::List(Box::new(inner.resolve_binders(stack, saw_mu))),
            NormalTy::Map { key, value } => NormalTy::Map {
                key: Box::new(key.resolve_binders(stack, saw_mu)),
                value: Box::new(value.resolve_binders(stack, saw_mu)),
            },
            NormalTy::Union(members) => NormalTy::Union(
                members
                    .into_iter()
                    .map(|m| m.resolve_binders(stack, saw_mu))
                    .collect(),
            ),
            NormalTy::Tuple(elements) => NormalTy::Tuple(
                elements
                    .into_iter()
                    .map(|e| e.resolve_binders(stack, saw_mu))
                    .collect(),
            ),
            NormalTy::Function {
                params,
                ret,
                throws,
            } => NormalTy::Function {
                params: params
                    .into_iter()
                    .map(|p| NormalParam {
                        name: p.name,
                        ty: p.ty.resolve_binders(stack, saw_mu),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(ret.resolve_binders(stack, saw_mu)),
                throws: Box::new(throws.resolve_binders(stack, saw_mu)),
            },
            NormalTy::Future(value, error) => NormalTy::Future(
                Box::new(value.resolve_binders(stack, saw_mu)),
                Box::new(error.resolve_binders(stack, saw_mu)),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: Box::new(base.resolve_binders(stack, saw_mu)),
                interface: Box::new(interface.resolve_binders(stack, saw_mu)),
                member,
            },
            NormalTy::Int => NormalTy::Int,
            NormalTy::Bigint => NormalTy::Bigint,
            NormalTy::Float => NormalTy::Float,
            NormalTy::String => NormalTy::String,
            NormalTy::Bool => NormalTy::Bool,
            NormalTy::Null => NormalTy::Null,
            NormalTy::Uint8Array => NormalTy::Uint8Array,
            NormalTy::Type => NormalTy::Type,
            NormalTy::Resource => NormalTy::Resource,
            NormalTy::PromptAst => NormalTy::PromptAst,
            NormalTy::Literal(lit) => NormalTy::Literal(lit),
            NormalTy::Enum(qn) => NormalTy::Enum(qn),
            NormalTy::EnumVariant(qn, v) => NormalTy::EnumVariant(qn, v),
            NormalTy::TypeVar(name) => NormalTy::TypeVar(name),
            NormalTy::OpaqueAlias(qn) => NormalTy::OpaqueAlias(qn),
            NormalTy::OpaqueGenericAlias(qn, args) => NormalTy::OpaqueGenericAlias(
                qn,
                args.into_iter()
                    .map(|a| a.resolve_binders(stack, saw_mu))
                    .collect(),
            ),
            NormalTy::Never => NormalTy::Never,
            NormalTy::Unknown => NormalTy::Unknown,
            NormalTy::Error => NormalTy::Error,
        }
    }
}

impl<H: Head> NormalTy<H> {

    fn canonicalize<C: TypeContext<H>>(
        self,
        ctx: &C,
        saw_mu: bool,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> NormalTy<H> {
        match self {
            NormalTy::Class(qn, args) => NormalTy::Class(
                qn,
                args.into_iter()
                    .map(|a| a.canonicalize(ctx, saw_mu, assumptions))
                    .collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => {
                let mut bindings: Vec<_> = bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.canonicalize(ctx, saw_mu, assumptions)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::Interface(
                    qn,
                    args.into_iter()
                        .map(|a| a.canonicalize(ctx, saw_mu, assumptions))
                        .collect(),
                    bindings,
                )
            }
            NormalTy::List(inner) => {
                NormalTy::List(Box::new(inner.canonicalize(ctx, saw_mu, assumptions)))
            }
            NormalTy::Map { key, value } => NormalTy::Map {
                key: Box::new(key.canonicalize(ctx, saw_mu, assumptions)),
                value: Box::new(value.canonicalize(ctx, saw_mu, assumptions)),
            },
            NormalTy::Future(value, error) => NormalTy::Future(
                Box::new(value.canonicalize(ctx, saw_mu, assumptions)),
                Box::new(error.canonicalize(ctx, saw_mu, assumptions)),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: Box::new(base.canonicalize(ctx, saw_mu, assumptions)),
                interface: Box::new(interface.canonicalize(ctx, saw_mu, assumptions)),
                member,
            },
            NormalTy::Function {
                params,
                ret,
                throws,
            } => {
                let mut required = Vec::new();
                let mut optional = Vec::new();
                for p in params {
                    let ty = p.ty.canonicalize(ctx, saw_mu, assumptions);
                    match p.mode {
                        FunctionParamMode::Required => required.push(NormalParam {
                            name: None,
                            ty,
                            mode: FunctionParamMode::Required,
                        }),
                        FunctionParamMode::Optional => optional.push(NormalParam {
                            name: p.name,
                            ty,
                            mode: FunctionParamMode::Optional,
                        }),
                    }
                }
                optional.sort();
                required.extend(optional);
                NormalTy::Function {
                    params: required,
                    ret: Box::new(ret.canonicalize(ctx, saw_mu, assumptions)),
                    throws: Box::new(throws.canonicalize(ctx, saw_mu, assumptions)),
                }
            }
            NormalTy::Mu { binder, body } => NormalTy::Mu {
                binder,
                body: Box::new(body.canonicalize(ctx, saw_mu, assumptions)),
            },
            NormalTy::Union(members) => {
                let members = members
                    .into_iter()
                    .map(|m| m.canonicalize(ctx, saw_mu, assumptions))
                    .collect();
                Self::canonicalize_union(members, ctx, saw_mu, assumptions)
            }
            NormalTy::Tuple(elements) => {
                let elements: Vec<_> = elements
                    .into_iter()
                    .map(|e| e.canonicalize(ctx, saw_mu, assumptions))
                    .collect();
                if elements.iter().any(|e| matches!(e, NormalTy::Never)) {
                    NormalTy::Never
                } else {
                    NormalTy::Tuple(elements)
                }
            }
            NormalTy::OpaqueGenericAlias(qn, args) => NormalTy::OpaqueGenericAlias(
                qn,
                args.into_iter()
                    .map(|a| a.canonicalize(ctx, saw_mu, assumptions))
                    .collect(),
            ),
            leaf @ (NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::RecVar(_)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error) => leaf,
        }
    }

    fn invariant_compatible<C: TypeContext<H>>(
        &self,
        other: &NormalTy<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        self.is_subtype_of(other, ctx, assumptions) && other.is_subtype_of(self, ctx, assumptions)
    }

    fn pin_is_tautological<C: TypeContext<H>>(
        var: &ParamTy,
        qn: &H,
        args: &[NormalTy<H>],
        pin: &(Name, NormalTy<H>),
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        let (member, value) = pin;
        let NormalTy::AssociatedTypeProjection {
            base,
            interface: iface,
            member: proj_member,
        } = value
        else {
            return false;
        };
        proj_member == member
            && matches!(&**base, NormalTy::TypeVar(base_var) if base_var == var)
            && matches!(&**iface, NormalTy::Interface(iface_qn, iface_args, _)
                if iface_qn == qn
                    && iface_args.len() == args.len()
                    && iface_args
                        .iter()
                        .zip(args)
                        .all(|(a, b)| a.invariant_compatible(b, ctx, assumptions)))
    }

    fn is_subtype_of<C: TypeContext<H>>(
        &self,
        sup: &NormalTy<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        if self == sup {
            return true;
        }
        if matches!(self, NormalTy::Never) {
            return true;
        }
        if matches!(sup, NormalTy::Unknown) {
            return true;
        }
        if matches!(self, NormalTy::Unknown) {
            return false;
        }
        if matches!(self, NormalTy::Error) || matches!(sup, NormalTy::Error) {
            return true;
        }

        let expanding = matches!(
            self,
            NormalTy::Mu { .. } | NormalTy::TypeVar(_) | NormalTy::AssociatedTypeProjection { .. }
        ) || matches!(sup, NormalTy::Mu { .. });
        if !expanding {
            return self.is_subtype_of_inner(sup, ctx, assumptions);
        }
        if assumptions.iter().any(|(a, b)| a == self && b == sup) {
            return true;
        }
        let pair = (self.clone(), sup.clone());
        assumptions.insert(pair.clone());
        let result = self.is_subtype_of_inner(sup, ctx, assumptions);
        assumptions.remove(&pair);
        result
    }

    fn is_subtype_of_inner<C: TypeContext<H>>(
        &self,
        sup: &NormalTy<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        match (self, sup) {
            (NormalTy::Mu { .. }, _) => self.unfold().is_subtype_of(sup, ctx, assumptions),
            (_, NormalTy::Mu { .. }) => self.is_subtype_of(&sup.unfold(), ctx, assumptions),

            (NormalTy::Union(members), _) => members
                .iter()
                .all(|m| m.is_subtype_of(sup, ctx, assumptions)),
            (_, NormalTy::Union(members)) => members
                .iter()
                .any(|m| self.is_subtype_of(m, ctx, assumptions)),

            (NormalTy::TypeVar(name), NormalTy::Interface(qn, args, pins))
                if pins.iter().any(|pin| {
                    Self::pin_is_tautological(name, qn, args, pin, ctx, assumptions)
                }) =>
            {
                let stripped = NormalTy::Interface(
                    qn.clone(),
                    args.clone(),
                    pins.iter()
                        .filter(|pin| {
                            !Self::pin_is_tautological(name, qn, args, pin, ctx, assumptions)
                        })
                        .cloned()
                        .collect(),
                );
                ctx.type_var_bound(name).iter().any(|bound| {
                    NormalTy::canonical_with(&bound.to_ty(), ctx, assumptions).is_subtype_of(
                        &stripped,
                        ctx,
                        assumptions,
                    )
                })
            }
            (NormalTy::TypeVar(name), _) => ctx.type_var_bound(name).iter().any(|bound| {
                NormalTy::canonical_with(&bound.to_ty(), ctx, assumptions).is_subtype_of(
                    sup,
                    ctx,
                    assumptions,
                )
            }),

            (
                NormalTy::AssociatedTypeProjection {
                    interface: iface,
                    member,
                    ..
                },
                _,
            ) => {
                (**iface).clone().into_interface().is_some_and(|i| {
                    ctx.associated_type_bound(&i, member.clone())
                        .iter()
                        .any(|bound| {
                            NormalTy::canonical_with(&bound.to_ty(), ctx, assumptions)
                                .is_subtype_of(sup, ctx, assumptions)
                        })
                })
            }

            (sub, NormalTy::Interface(qn, _, _))
                if is_any_class(qn, ctx) && !matches!(sub, NormalTy::Interface(..)) =>
            {
                matches!(sub, NormalTy::Class(..))
            }

            (NormalTy::Function { ret, throws, .. }, NormalTy::Interface(qn, _, bindings))
                if is_any_function(qn, ctx) =>
            {
                let pin = |name: &str| {
                    bindings
                        .iter()
                        .find_map(|(n, ty)| (n.as_str() == name).then_some(ty))
                };
                pin("Returns").is_none_or(|r| ret.is_subtype_of(r, ctx, assumptions))
                    && pin("Throws").is_none_or(|t| throws.is_subtype_of(t, ctx, assumptions))
            }

            (
                NormalTy::Interface(sub_qn, _, sub_bindings),
                NormalTy::Interface(sup_qn, _, sup_bindings),
            ) if is_any_function(sub_qn, ctx) && is_any_function(sup_qn, ctx) => {
                sup_bindings.iter().all(|(name, sup_pin)| {
                    match sub_bindings.iter().find(|(n, _)| n == name) {
                        Some((_, sub_pin)) => sub_pin.is_subtype_of(sup_pin, ctx, assumptions),
                        None => NormalTy::Unknown.is_subtype_of(sup_pin, ctx, assumptions),
                    }
                })
            }

            (sub, NormalTy::Interface(qn, args, bindings))
                if !matches!(sub, NormalTy::Interface(..)) =>
            {
                ctx.implements_interface(
                    &sub.clone().into_ty(),
                    &Self::interface_constraint(qn, args, bindings),
                )
            }
            (
                NormalTy::Interface(sub_qn, sub_args, sub_bindings),
                NormalTy::Interface(sup_qn, sup_args, sup_bindings),
            ) => ctx.interface_requires(
                &Self::interface_constraint(sub_qn, sub_args, sub_bindings),
                &Self::interface_constraint(sup_qn, sup_args, sup_bindings),
            ),

            (NormalTy::Class(q1, a1), NormalTy::Class(q2, a2))
                if q1 == q2 && a1.len() == a2.len() =>
            {
                a1.iter()
                    .zip(a2.iter())
                    .all(|(a, b)| a.invariant_compatible(b, ctx, assumptions))
            }
            (NormalTy::List(a), NormalTy::List(b)) => a.invariant_compatible(b, ctx, assumptions),
            (NormalTy::Map { key: k1, value: v1 }, NormalTy::Map { key: k2, value: v2 }) => {
                k1.invariant_compatible(k2, ctx, assumptions)
                    && v1.invariant_compatible(v2, ctx, assumptions)
            }

            (NormalTy::Tuple(a), NormalTy::Tuple(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| x.invariant_compatible(y, ctx, assumptions))
            }

            (NormalTy::Future(v1, e1), NormalTy::Future(v2, e2)) => {
                v1.invariant_compatible(v2, ctx, assumptions)
                    && e1.invariant_compatible(e2, ctx, assumptions)
            }
            (NormalTy::Literal(Literal::Int(_)), NormalTy::Int) => true,
            (NormalTy::Literal(Literal::Bigint(_)), NormalTy::Bigint) => true,
            (NormalTy::Literal(Literal::Float(_)), NormalTy::Float) => true,
            (NormalTy::Literal(Literal::String(_)), NormalTy::String) => true,
            (NormalTy::Literal(Literal::Bool(_)), NormalTy::Bool) => true,

            (NormalTy::EnumVariant(e, _), NormalTy::Enum(sup_e)) => e == sup_e,

            (
                NormalTy::Function {
                    params: p1,
                    ret: r1,
                    throws: t1,
                },
                NormalTy::Function {
                    params: p2,
                    ret: r2,
                    throws: t2,
                },
            ) => {
                r1.is_subtype_of(r2, ctx, assumptions)
                    && t1.is_subtype_of(t2, ctx, assumptions)
                    && NormalParam::list_subtype(p1, p2, ctx, assumptions)
            }

            _ => false,
        }
    }

    fn into_ty(self) -> Ty<H> {
        match self {
            NormalTy::Int => Ty::Int,
            NormalTy::Bigint => Ty::Bigint,
            NormalTy::Float => Ty::Float,
            NormalTy::String => Ty::String,
            NormalTy::Bool => Ty::Bool,
            NormalTy::Null => Ty::Null,
            NormalTy::Uint8Array => Ty::Uint8Array,
            NormalTy::Type => Ty::Type,
            NormalTy::Resource => Ty::Resource,
            NormalTy::PromptAst => Ty::PromptAst,
            NormalTy::Unknown => Ty::Unknown,
            NormalTy::Never => Ty::Never,
            NormalTy::Error => Ty::Error,
            NormalTy::Literal(lit) => Ty::Literal(lit, crate::Freshness::Regular),
            NormalTy::Class(qn, args) => Ty::Class(qn, Self::into_tys(args)),
            NormalTy::Interface(qn, args, bindings) => Ty::Interface(
                qn,
                Self::into_tys(args),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_ty()))
                    .collect(),
            ),
            NormalTy::Enum(qn) => Ty::Enum(qn),
            NormalTy::EnumVariant(qn, v) => Ty::EnumVariant(qn, v),
            NormalTy::List(inner) => Ty::List(Box::new(inner.into_ty())),
            NormalTy::Map { key, value } => Ty::Map {
                key: Box::new(key.into_ty()),
                value: Box::new(value.into_ty()),
            },
            NormalTy::Union(members) => Ty::Union(Self::into_tys(members)),
            NormalTy::Tuple(elements) => Ty::Tuple(Self::into_tys(elements)),
            NormalTy::Function {
                params,
                ret,
                throws,
            } => Ty::Function {
                params: params
                    .into_iter()
                    .map(|p| FunctionParamTy {
                        name: p.name,
                        ty: p.ty.into_ty(),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(ret.into_ty()),
                throws: Box::new(throws.into_ty()),
            },
            NormalTy::Future(value, error) => {
                Ty::Future(Box::new(value.into_ty()), Box::new(error.into_ty()))
            }
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => Ty::AssociatedTypeProjection {
                base: Box::new(base.into_ty()),
                interface: Box::new(
                    interface
                        .into_interface()
                        .unwrap_or_else(|| unreachable!("projection qualifier is an interface")),
                ),
                member,
            },
            NormalTy::TypeVar(name) => Ty::TypeVar(name),
            NormalTy::Mu { binder, .. } => *binder.rendered,
            NormalTy::RecVar(_) => unreachable!(
                "into_ty on a free RecVar; canonical forms at public boundaries \
                 are closed and render recursion via their binder's display"
            ),
            NormalTy::OpaqueAlias(qn) => Ty::TypeAlias(qn),
            NormalTy::OpaqueGenericAlias(qn, args) => {
                Ty::GenericTypeAlias(qn, args.into_iter().map(NormalTy::into_ty).collect())
            }
        }
    }
}

impl<H: Head> NormalTy<H> {
    fn in_written_order<C: TypeContext<H>>(self, ctx: &C) -> Self {
        match ctx.head_order() {
            Some(order) => self.order_unions(order),
            None => self,
        }
    }

    fn order_unions(self, order: &dyn WrittenOrder<H>) -> Self {
        let all = |tys: Vec<NormalTy<H>>| -> Vec<NormalTy<H>> {
            tys.into_iter().map(|ty| ty.order_unions(order)).collect()
        };
        let boxed = |ty: Box<NormalTy<H>>| Box::new(ty.order_unions(order));
        match self {
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::RecVar(_)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => self,
            NormalTy::Mu { .. } => self,
            NormalTy::Class(head, args) => NormalTy::Class(head, all(args)),
            NormalTy::OpaqueGenericAlias(head, args) => {
                NormalTy::OpaqueGenericAlias(head, all(args))
            }
            NormalTy::Interface(head, args, bindings) => NormalTy::Interface(
                head,
                all(args),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.order_unions(order)))
                    .collect(),
            ),
            NormalTy::List(inner) => NormalTy::List(boxed(inner)),
            NormalTy::Map { key, value } => NormalTy::Map {
                key: boxed(key),
                value: boxed(value),
            },
            NormalTy::Union(members) => {
                let mut members = all(members);
                members.sort_by(|a, b| a.cmp_written(b, order));
                NormalTy::Union(members)
            }
            NormalTy::Tuple(elements) => NormalTy::Tuple(all(elements)),
            NormalTy::Function {
                params,
                ret,
                throws,
            } => NormalTy::Function {
                params: params
                    .into_iter()
                    .map(|param| NormalParam {
                        name: param.name,
                        ty: param.ty.order_unions(order),
                        mode: param.mode,
                    })
                    .collect(),
                ret: boxed(ret),
                throws: boxed(throws),
            },
            NormalTy::Future(value, error) => NormalTy::Future(boxed(value), boxed(error)),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: boxed(base),
                interface: boxed(interface),
                member,
            },
        }
    }

    fn cmp_written(&self, other: &Self, order: &dyn WrittenOrder<H>) -> std::cmp::Ordering {
        let heads = |a: &H, b: &H| order.ordering(a, b);
        let each = |a: &[NormalTy<H>], b: &[NormalTy<H>]| Self::cmp_all_written(a, b, order);
        match (self, other) {
            (NormalTy::Class(a, a_args), NormalTy::Class(b, b_args))
            | (NormalTy::OpaqueGenericAlias(a, a_args), NormalTy::OpaqueGenericAlias(b, b_args)) => {
                heads(a, b).then_with(|| each(a_args, b_args))
            }
            (
                NormalTy::Interface(a, a_args, a_bindings),
                NormalTy::Interface(b, b_args, b_bindings),
            ) => heads(a, b)
                .then_with(|| each(a_args, b_args))
                .then_with(|| {
                    a_bindings
                        .iter()
                        .zip(b_bindings)
                        .map(|((a_name, a_ty), (b_name, b_ty))| {
                            a_name
                                .cmp(b_name)
                                .then_with(|| a_ty.cmp_written(b_ty, order))
                        })
                        .find(|ordering| ordering.is_ne())
                        .unwrap_or_else(|| a_bindings.len().cmp(&b_bindings.len()))
                }),
            (NormalTy::Enum(a), NormalTy::Enum(b))
            | (NormalTy::OpaqueAlias(a), NormalTy::OpaqueAlias(b)) => heads(a, b),
            (NormalTy::EnumVariant(a, a_variant), NormalTy::EnumVariant(b, b_variant)) => {
                heads(a, b).then_with(|| a_variant.cmp(b_variant))
            }
            (NormalTy::List(a), NormalTy::List(b)) => a.cmp_written(b, order),
            (
                NormalTy::Map {
                    key: a_key,
                    value: a_value,
                },
                NormalTy::Map {
                    key: b_key,
                    value: b_value,
                },
            ) => a_key
                .cmp_written(b_key, order)
                .then_with(|| a_value.cmp_written(b_value, order)),
            (NormalTy::Tuple(a), NormalTy::Tuple(b)) => each(a, b),
            (NormalTy::Union(a), NormalTy::Union(b)) => {
                let written = |members: &'_ [NormalTy<H>]| -> Vec<NormalTy<H>> {
                    let mut members = members.to_vec();
                    members.sort_by(|a, b| a.cmp_written(b, order));
                    members
                };
                each(&written(a), &written(b))
            }
            (
                NormalTy::Function {
                    params: a_params,
                    ret: a_ret,
                    throws: a_throws,
                },
                NormalTy::Function {
                    params: b_params,
                    ret: b_ret,
                    throws: b_throws,
                },
            ) => a_params
                .iter()
                .zip(b_params)
                .map(|(a, b)| {
                    a.name
                        .cmp(&b.name)
                        .then_with(|| a.ty.cmp_written(&b.ty, order))
                        .then_with(|| a.mode.cmp(&b.mode))
                })
                .find(|ordering| ordering.is_ne())
                .unwrap_or_else(|| a_params.len().cmp(&b_params.len()))
                .then_with(|| a_ret.cmp_written(b_ret, order))
                .then_with(|| a_throws.cmp_written(b_throws, order)),
            (NormalTy::Future(a_value, a_error), NormalTy::Future(b_value, b_error)) => a_value
                .cmp_written(b_value, order)
                .then_with(|| a_error.cmp_written(b_error, order)),
            (
                NormalTy::AssociatedTypeProjection {
                    base: a_base,
                    interface: a_interface,
                    member: a_member,
                },
                NormalTy::AssociatedTypeProjection {
                    base: b_base,
                    interface: b_interface,
                    member: b_member,
                },
            ) => a_base
                .cmp_written(b_base, order)
                .then_with(|| a_interface.cmp_written(b_interface, order))
                .then_with(|| a_member.cmp(b_member)),
            (NormalTy::Mu { body: a, .. }, NormalTy::Mu { body: b, .. }) => a.cmp_written(b, order),
            (
                NormalTy::Int
                | NormalTy::Bigint
                | NormalTy::Float
                | NormalTy::String
                | NormalTy::Bool
                | NormalTy::Null
                | NormalTy::Uint8Array
                | NormalTy::Type
                | NormalTy::Resource
                | NormalTy::PromptAst
                | NormalTy::Literal(_)
                | NormalTy::RecVar(_)
                | NormalTy::TypeVar(_)
                | NormalTy::Never
                | NormalTy::Unknown
                | NormalTy::Error
                | NormalTy::Class(..)
                | NormalTy::Interface(..)
                | NormalTy::Enum(_)
                | NormalTy::EnumVariant(..)
                | NormalTy::OpaqueAlias(_)
                | NormalTy::OpaqueGenericAlias(..)
                | NormalTy::List(_)
                | NormalTy::Map { .. }
                | NormalTy::Union(_)
                | NormalTy::Tuple(_)
                | NormalTy::Function { .. }
                | NormalTy::Future(..)
                | NormalTy::AssociatedTypeProjection { .. }
                | NormalTy::Mu { .. },
                _,
            ) => self.cmp(other),
        }
    }

    fn cmp_all_written(
        a: &[NormalTy<H>],
        b: &[NormalTy<H>],
        order: &dyn WrittenOrder<H>,
    ) -> std::cmp::Ordering {
        a.iter()
            .zip(b)
            .map(|(a, b)| a.cmp_written(b, order))
            .find(|ordering| ordering.is_ne())
            .unwrap_or_else(|| a.len().cmp(&b.len()))
    }
}

impl<H: Head> NormalTy<H> {
    fn into_tys(tys: Vec<NormalTy<H>>) -> Box<[Ty<H>]> {
        tys.into_iter().map(NormalTy::into_ty).collect()
    }

    fn interface_constraint(
        name: &H,
        generics: &[NormalTy<H>],
        bindings: &[(Name, NormalTy<H>)],
    ) -> Interface<H> {
        Interface {
            name: name.clone(),
            generics: generics.iter().cloned().map(NormalTy::into_ty).collect(),
            associated_types: bindings
                .iter()
                .map(|(name, ty)| (name.clone(), ty.clone().into_ty()))
                .collect(),
        }
    }

    fn into_interface(self) -> Option<Interface<H>> {
        match self {
            NormalTy::Interface(name, generics, bindings) => Some(Interface {
                name,
                generics: Self::into_tys(generics),
                associated_types: bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_ty()))
                    .collect(),
            }),
            NormalTy::Mu { binder, .. } => match *binder.rendered {
                Ty::Interface(name, generics, associated_types) => Some(Interface {
                    name,
                    generics,
                    associated_types,
                }),
                _ => None,
            },
            _ => None,
        }
    }

    fn is_sentinel(&self) -> bool {
        matches!(self, NormalTy::Error)
    }
}

impl<H: Head> NormalTy<H> {
    fn canonicalize_union<C: TypeContext<H>>(
        members: Vec<NormalTy<H>>,
        ctx: &C,
        saw_mu: bool,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> NormalTy<H> {
        let mut flat: Vec<NormalTy<H>> = Vec::new();
        for m in members {
            match m {
                NormalTy::Union(inner) => flat.extend(inner),
                NormalTy::Never => {}
                other => flat.push(other),
            }
        }

        if flat.iter().any(|m| matches!(m, NormalTy::Unknown)) {
            return NormalTy::Unknown;
        }

        flat.sort();
        flat.dedup();

        Self::collapse_complete_enums(&mut flat, ctx);
        Self::collapse_complete_bools(&mut flat);
        let mut flat = Self::absorb_subtypes(&flat, ctx, saw_mu, assumptions);

        flat.sort();
        flat.dedup();
        match flat.len() {
            0 => NormalTy::Never,
            1 => flat.pop().unwrap_or_else(|| unreachable!("len checked")),
            _ => NormalTy::Union(flat),
        }
    }

    fn collapse_complete_enums<C: TypeContext<H>>(members: &mut Vec<NormalTy<H>>, ctx: &C) {
        let mut enums: Vec<H> = members
            .iter()
            .filter_map(|m| match m {
                NormalTy::EnumVariant(e, _) => Some(e.clone()),
                _ => None,
            })
            .collect();
        enums.sort();
        enums.dedup();

        for e in enums {
            let Some(all) = ctx.enum_variants(&e) else {
                continue;
            };
            let present: HashSet<&Name> = members
                .iter()
                .filter_map(|m| match m {
                    NormalTy::EnumVariant(en, v) if *en == e => Some(v),
                    _ => None,
                })
                .collect();
            if all.len() >= 2 && all.iter().all(|v| present.contains(v)) {
                members.retain(|m| !matches!(m, NormalTy::EnumVariant(en, _) if *en == e));
                members.push(NormalTy::Enum(e));
            }
        }
    }

    fn has_unguarded_mu(&self) -> bool {
        fn spine_has_rec<H: Head>(t: &NormalTy<H>, depth: u32) -> bool {
            match t {
                NormalTy::RecVar(i) => *i == depth,
                NormalTy::Union(members) => members.iter().any(|m| spine_has_rec(m, depth)),
                NormalTy::Mu { body, .. } => spine_has_rec(body, depth + 1),
                _ => false,
            }
        }
        match self {
            NormalTy::Mu { body, .. } => spine_has_rec(body, 0) || body.has_unguarded_mu(),
            NormalTy::RecVar(_) => false,
            NormalTy::List(inner) => inner.has_unguarded_mu(),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.has_unguarded_mu() || value.has_unguarded_mu()
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(NormalTy::has_unguarded_mu)
            }
            NormalTy::Class(_, args) | NormalTy::OpaqueGenericAlias(_, args) => {
                args.iter().any(NormalTy::has_unguarded_mu)
            }
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(NormalTy::has_unguarded_mu)
                    || bindings.iter().any(|(_, t)| t.has_unguarded_mu())
            }
            NormalTy::Function {
                params,
                ret,
                throws,
            } => {
                params.iter().any(|p| p.ty.has_unguarded_mu())
                    || ret.has_unguarded_mu()
                    || throws.has_unguarded_mu()
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.has_unguarded_mu() || interface.has_unguarded_mu(),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }

    fn collapse_complete_bools(members: &mut Vec<NormalTy<H>>) {
        let has = |members: &[NormalTy<H>], b: bool| {
            members
                .iter()
                .any(|m| matches!(m, NormalTy::Literal(Literal::Bool(x)) if *x == b))
        };
        if has(members, true) && has(members, false) {
            members.retain(|m| !matches!(m, NormalTy::Literal(Literal::Bool(_))));
            members.push(NormalTy::Bool);
        }
    }

    fn absorb_subtypes<C: TypeContext<H>>(
        members: &[NormalTy<H>],
        ctx: &C,
        saw_mu: bool,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> Vec<NormalTy<H>> {
        let n = members.len();
        let open: Vec<bool> = if saw_mu {
            members
                .iter()
                .map(|m| m.has_free_rec_var(0) || m.has_unguarded_mu())
                .collect()
        } else {
            vec![false; n]
        };
        let mut keep = vec![true; n];
        for i in 0..n {
            if members[i].is_sentinel() || open[i] {
                continue;
            }
            for j in 0..n {
                if i == j || !keep[j] || members[j].is_sentinel() || open[j] {
                    continue;
                }
                if !members[i].is_subtype_of(&members[j], ctx, assumptions) {
                    continue;
                }
                let mutual = members[j].is_subtype_of(&members[i], ctx, assumptions);
                if !mutual || j < i {
                    keep[i] = false;
                    break;
                }
            }
        }
        (0..n)
            .filter(|&i| keep[i])
            .map(|i| members[i].clone())
            .collect()
    }
}

impl<H: Head> NormalTy<H> {
    fn unfold(&self) -> NormalTy<H> {
        let NormalTy::Mu { body, .. } = self else {
            unreachable!("unfold on a non-μ canonical form");
        };
        debug_assert!(
            self.is_closed(),
            "unfold on an open term violates the closed-term invariant"
        );
        body.replace_rec_var(0, self)
    }

    fn is_closed(&self) -> bool {
        !self.has_free_rec_var(0)
    }

    fn has_free_rec_var(&self, depth: u32) -> bool {
        match self {
            NormalTy::RecVar(i) => *i >= depth,
            NormalTy::Mu { body, .. } => body.has_free_rec_var(depth + 1),
            NormalTy::List(inner) => inner.has_free_rec_var(depth),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.has_free_rec_var(depth) || value.has_free_rec_var(depth)
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(|m| m.has_free_rec_var(depth))
            }
            NormalTy::Class(_, args) | NormalTy::OpaqueGenericAlias(_, args) => {
                args.iter().any(|a| a.has_free_rec_var(depth))
            }
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(|a| a.has_free_rec_var(depth))
                    || bindings.iter().any(|(_, t)| t.has_free_rec_var(depth))
            }
            NormalTy::Function {
                params,
                ret,
                throws,
            } => {
                params.iter().any(|p| p.ty.has_free_rec_var(depth))
                    || ret.has_free_rec_var(depth)
                    || throws.has_free_rec_var(depth)
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.has_free_rec_var(depth) || interface.has_free_rec_var(depth),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }

    fn replace_rec_var(&self, depth: u32, replacement: &NormalTy<H>) -> NormalTy<H> {
        match self {
            NormalTy::RecVar(i) if *i == depth => replacement.clone(),
            NormalTy::Mu { binder, body } => NormalTy::Mu {
                binder: binder.clone(),
                body: Box::new(body.replace_rec_var(depth + 1, replacement)),
            },
            NormalTy::Class(qn, args) => NormalTy::Class(
                qn.clone(),
                args.iter()
                    .map(|a| a.replace_rec_var(depth, replacement))
                    .collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => NormalTy::Interface(
                qn.clone(),
                args.iter()
                    .map(|a| a.replace_rec_var(depth, replacement))
                    .collect(),
                bindings
                    .iter()
                    .map(|(n, t)| (n.clone(), t.replace_rec_var(depth, replacement)))
                    .collect(),
            ),
            NormalTy::List(inner) => {
                NormalTy::List(Box::new(inner.replace_rec_var(depth, replacement)))
            }
            NormalTy::Map { key, value } => NormalTy::Map {
                key: Box::new(key.replace_rec_var(depth, replacement)),
                value: Box::new(value.replace_rec_var(depth, replacement)),
            },
            NormalTy::Union(members) => NormalTy::Union(
                members
                    .iter()
                    .map(|m| m.replace_rec_var(depth, replacement))
                    .collect(),
            ),
            NormalTy::Tuple(elements) => NormalTy::Tuple(
                elements
                    .iter()
                    .map(|e| e.replace_rec_var(depth, replacement))
                    .collect(),
            ),
            NormalTy::Function {
                params,
                ret,
                throws,
            } => NormalTy::Function {
                params: params
                    .iter()
                    .map(|p| NormalParam {
                        name: p.name.clone(),
                        ty: p.ty.replace_rec_var(depth, replacement),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(ret.replace_rec_var(depth, replacement)),
                throws: Box::new(throws.replace_rec_var(depth, replacement)),
            },
            NormalTy::Future(value, error) => NormalTy::Future(
                Box::new(value.replace_rec_var(depth, replacement)),
                Box::new(error.replace_rec_var(depth, replacement)),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: Box::new(base.replace_rec_var(depth, replacement)),
                interface: Box::new(interface.replace_rec_var(depth, replacement)),
                member: member.clone(),
            },
            NormalTy::OpaqueGenericAlias(qn, args) => NormalTy::OpaqueGenericAlias(
                qn.clone(),
                args.iter()
                    .map(|a| a.replace_rec_var(depth, replacement))
                    .collect(),
            ),
            NormalTy::RecVar(_)
            | NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => self.clone(),
        }
    }
}

impl<H: Head, P: MuPhase<H>> NormalParam<H, P> {
    fn is_required(&self) -> bool {
        matches!(self.mode, FunctionParamMode::Required)
    }
}

impl<H: Head> NormalParam<H> {
    fn list_subtype<C: TypeContext<H>>(
        sub: &[NormalParam<H>],
        sup: &[NormalParam<H>],
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        let sub_required: Vec<&NormalParam<H>> = sub.iter().filter(|p| p.is_required()).collect();
        let sup_required: Vec<&NormalParam<H>> = sup.iter().filter(|p| p.is_required()).collect();
        if sub_required.len() != sup_required.len() {
            return false;
        }
        for (sub, sup) in sub_required.iter().zip(sup_required.iter()) {
            if !sup.ty.is_subtype_of(&sub.ty, ctx, assumptions) {
                return false;
            }
        }
        for sup in sup.iter().filter(|p| !p.is_required()) {
            let Some(name) = &sup.name else {
                return false;
            };
            let Some(sub) = sub
                .iter()
                .find(|p| !p.is_required() && p.name.as_ref() == Some(name))
            else {
                return false;
            };
            if !sup.ty.is_subtype_of(&sub.ty, ctx, assumptions) {
                return false;
            }
        }
        true
    }
}

mod mu;

#[cfg(all(test, feature = "salsa"))]
mod tests;

use crate::interned;

#[derive(Default)]
pub struct InternedCanonicalCache {
    resolved: RefCell<FxHashMap<interned::ClosedTy, ResolvedTy>>,
}

#[derive(Default)]
struct ResolvedTy {
    canonical: Option<NormalTy>,
    normalized: Option<interned::ClosedTy>,
}

impl InternedCanonicalCache {
    fn get_canonical(&self, ty: &interned::ClosedTy) -> Option<NormalTy> {
        self.resolved.borrow().get(ty)?.canonical.clone()
    }

    fn set_canonical(&self, ty: &interned::ClosedTy, canonical: NormalTy) {
        self.resolved
            .borrow_mut()
            .entry(ty.clone())
            .or_default()
            .canonical = Some(canonical);
    }

    fn get_normalized(&self, ty: &interned::ClosedTy) -> Option<interned::ClosedTy> {
        self.resolved.borrow().get(ty)?.normalized.clone()
    }

    fn set_normalized(&self, ty: &interned::ClosedTy, normalized: interned::ClosedTy) {
        self.resolved
            .borrow_mut()
            .entry(ty.clone())
            .or_default()
            .normalized = Some(normalized);
    }

    pub fn normalize<C: TypeContext>(
        &self,
        ty: &interned::ClosedTy,
        ctx: &C,
    ) -> interned::ClosedTy {
        if let Some(normalized) = self.get_normalized(ty) {
            return normalized;
        }
        let normalized = normalize_interned(ty, ctx);
        self.set_normalized(ty, normalized.clone());
        normalized
    }

    fn canonical<C: TypeContext>(&self, ty: &interned::ClosedTy, ctx: &C) -> NormalTy {
        if let Some(canonical) = self.get_canonical(ty) {
            return canonical;
        }
        let canonical = NormalTy::canonical_interned(ty, ctx);
        self.set_canonical(ty, canonical.clone());
        canonical
    }

    pub fn equivalent<C: TypeContext>(
        &self,
        a: &interned::ClosedTy,
        b: &interned::ClosedTy,
        ctx: &C,
    ) -> bool {
        if a == b {
            return true;
        }
        if interned_heads_definitely_differ(a, b) {
            return false;
        }
        self.canonical(a, ctx) == self.canonical(b, ctx)
    }

    pub fn is_subtype<C: TypeContext>(
        &self,
        sub: &interned::ClosedTy,
        sup: &interned::ClosedTy,
        ctx: &C,
    ) -> bool {
        if sub == sup {
            return true;
        }
        if !matches!(
            (sub.kind(), sup.kind()),
            (
                interned::InferTy::Interface(..),
                interned::InferTy::Interface(..)
            )
        ) && interned_heads_definitely_differ(sub, sup)
        {
            return false;
        }
        self.canonical(sub, ctx)
            .is_subtype_of(&self.canonical(sup, ctx), ctx, &mut HashSet::new())
    }
}

impl NormalTy {
    fn canonical_bottom_up_interned<C: TypeContext>(
        ty: &interned::ClosedTy,
        ctx: &C,
    ) -> (NormalTy, bool) {
        let named = NormalTy::from_interned(
            ty.as_ty(),
            ctx,
            &mut HashSet::new(),
            PROJECTION_REDUCTION_FUEL,
        );
        let mut saw_mu = false;
        let resolved = named.resolve_binders(&mut Vec::new(), &mut saw_mu);
        (
            resolved.canonicalize(ctx, saw_mu, &mut HashSet::new()),
            saw_mu,
        )
    }

    fn canonical_interned<C: TypeContext>(ty: &interned::ClosedTy, ctx: &C) -> NormalTy {
        let (t, saw_mu) = Self::canonical_bottom_up_interned(ty, ctx);
        if saw_mu && t.contains_mu() {
            mu::canonicalize_mu(t, ctx)
        } else {
            t
        }
    }

    fn into_interned(self) -> interned::Ty {
        use interned::InferTy as K;
        interned::Ty::intern(match self {
            NormalTy::Int => K::Int,
            NormalTy::Bigint => K::Bigint,
            NormalTy::Float => K::Float,
            NormalTy::String => K::String,
            NormalTy::Bool => K::Bool,
            NormalTy::Null => K::Null,
            NormalTy::Uint8Array => K::Uint8Array,
            NormalTy::Type => K::Type,
            NormalTy::Resource => K::Resource,
            NormalTy::PromptAst => K::PromptAst,
            NormalTy::Unknown => K::Unknown,
            NormalTy::Never => K::Never,
            NormalTy::Error => K::Error,
            NormalTy::Literal(lit) => K::Literal(lit, crate::Freshness::Regular),
            NormalTy::Class(qn, args) => K::Class(qn, Self::into_interned_all(args)),
            NormalTy::Interface(qn, args, bindings) => K::Interface(
                qn,
                Self::into_interned_all(args),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_interned()))
                    .collect(),
            ),
            NormalTy::Enum(qn) => K::Enum(qn),
            NormalTy::EnumVariant(qn, v) => K::EnumVariant(qn, v),
            NormalTy::List(inner) => K::List(inner.into_interned()),
            NormalTy::Map { key, value } => K::Map {
                key: key.into_interned(),
                value: value.into_interned(),
            },
            NormalTy::Union(members) => K::Union(Self::into_interned_all(members)),
            NormalTy::Tuple(elements) => K::Tuple(Self::into_interned_all(elements)),
            NormalTy::Function {
                params,
                ret,
                throws,
            } => K::Function {
                params: params
                    .into_iter()
                    .map(|p| interned::InferFunctionParamTy {
                        name: p.name,
                        ty: p.ty.into_interned(),
                        mode: p.mode,
                    })
                    .collect(),
                ret: ret.into_interned(),
                throws: throws.into_interned(),
            },
            NormalTy::Future(value, error) => {
                K::Future(value.into_interned(), error.into_interned())
            }
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => K::AssociatedTypeProjection {
                base: base.into_interned(),
                interface: interface
                    .into_infer_interface()
                    .unwrap_or_else(|| unreachable!("projection qualifier is an interface")),
                member,
            },
            NormalTy::TypeVar(name) => K::TypeVar(name),
            NormalTy::Mu { binder, .. } => return interned::Ty::from_plain(&binder.rendered),
            NormalTy::RecVar(_) => unreachable!(
                "into_interned on a free RecVar; canonical forms at public boundaries \
                 are closed and render recursion via their binder's display"
            ),
            NormalTy::OpaqueAlias(qn) => K::TypeAlias(qn),
            NormalTy::OpaqueGenericAlias(qn, args) => {
                K::GenericTypeAlias(qn, args.into_iter().map(NormalTy::into_interned).collect())
            }
        })
    }

    fn into_interned_all(tys: Vec<NormalTy>) -> Box<[interned::Ty]> {
        tys.into_iter().map(NormalTy::into_interned).collect()
    }

    fn into_infer_interface(self) -> Option<interned::InferInterface> {
        match self {
            NormalTy::Interface(name, generics, bindings) => Some(interned::InferInterface::new(
                name,
                Self::into_interned_all(generics),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_interned()))
                    .collect(),
            )),
            NormalTy::Mu { binder, .. } => match *binder.rendered {
                Ty::Interface(name, generics, associated_types) => {
                    Some(interned::InferInterface::new(
                        name,
                        generics.iter().map(interned::Ty::from_plain).collect(),
                        associated_types
                            .iter()
                            .map(|(name, ty)| (name.clone(), interned::Ty::from_plain(ty)))
                            .collect(),
                    ))
                }
                _ => None,
            },
            _ => None,
        }
    }
}

impl NormalTy<DefaultCompilerHead, Named> {
    fn from_interned<C: TypeContext>(
        ty: &interned::Ty,
        ctx: &C,
        expanding: &mut HashSet<DefaultCompilerHead>,
        fuel: u32,
    ) -> NormalTy<DefaultCompilerHead, Named> {
        use interned::InferTy as K;
        match ty.kind() {
            K::Int => NormalTy::Int,
            K::Bigint => NormalTy::Bigint,
            K::Float => NormalTy::Float,
            K::String => NormalTy::String,
            K::Bool => NormalTy::Bool,
            K::Null => NormalTy::Null,
            K::Uint8Array => NormalTy::Uint8Array,
            K::Type => NormalTy::Type,
            K::Resource => NormalTy::Resource,
            K::PromptAst => NormalTy::PromptAst,
            K::Unknown => NormalTy::Unknown,
            K::Never => NormalTy::Never,
            K::Error => NormalTy::Error,
            K::InferVar { .. } => {
                unreachable!("ClosedTy invariant: no live inference variables")
            }
            K::Literal(lit, _freshness) => NormalTy::Literal(lit.clone()),
            K::Class(qn, args) => NormalTy::Class(
                qn.clone(),
                Self::from_interned_all(args, ctx, expanding, fuel),
            ),
            K::Interface(qn, args, bindings) => {
                let mut bindings: Vec<_> = bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), Self::from_interned(ty, ctx, expanding, fuel)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::Interface(
                    qn.clone(),
                    Self::from_interned_all(args, ctx, expanding, fuel),
                    bindings,
                )
            }
            K::Enum(qn) => NormalTy::Enum(qn.clone()),
            K::EnumVariant(qn, variant) => NormalTy::EnumVariant(qn.clone(), variant.clone()),
            K::List(inner) => {
                NormalTy::List(Box::new(Self::from_interned(inner, ctx, expanding, fuel)))
            }
            K::Map { key, value, .. } => NormalTy::Map {
                key: Box::new(Self::from_interned(key, ctx, expanding, fuel)),
                value: Box::new(Self::from_interned(value, ctx, expanding, fuel)),
            },
            K::Union(members) => {
                NormalTy::Union(Self::from_interned_all(members, ctx, expanding, fuel))
            }
            K::Tuple(elements) => {
                NormalTy::Tuple(Self::from_interned_all(elements, ctx, expanding, fuel))
            }
            K::Function {
                params,
                ret,
                throws,
                ..
            } => NormalTy::Function {
                params: params
                    .iter()
                    .map(|p| NormalParam {
                        name: p.name.clone(),
                        ty: Self::from_interned(&p.ty, ctx, expanding, fuel),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(Self::from_interned(ret, ctx, expanding, fuel)),
                throws: Box::new(Self::from_interned(throws, ctx, expanding, fuel)),
            },
            K::Future(value, error) => NormalTy::Future(
                Box::new(Self::from_interned(value, ctx, expanding, fuel)),
                Box::new(Self::from_interned(error, ctx, expanding, fuel)),
            ),
            K::TypeVar(param) => NormalTy::TypeVar(param.clone()),
            K::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => {
                let closed = |ty: &interned::Ty| {
                    interned::ClosedTy::try_from(ty)
                        .unwrap_or_else(|_| {
                            unreachable!(
                                "inference variable reached type normalization inside a projection"
                            )
                        })
                        .to_plain()
                };
                let plain_base = closed(base);
                let plain_interface = crate::Interface::new(
                    interface.name.clone(),
                    interface.generics.iter().map(&closed).collect(),
                    interface
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), closed(ty)))
                        .collect(),
                );
                if fuel > 0
                    && let ProjectionStep::Reduced(reduced) =
                        ctx.project(&plain_base, &plain_interface, member, fuel)
                {
                    return Self::from_ty(&reduced, ctx, expanding, fuel - 1);
                }
                let mut bindings: Vec<_> = interface
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), Self::from_interned(ty, ctx, expanding, fuel)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::AssociatedTypeProjection {
                    base: Box::new(Self::from_interned(base, ctx, expanding, fuel)),
                    interface: Box::new(NormalTy::Interface(
                        interface.name.clone(),
                        Self::from_interned_all(&interface.generics, ctx, expanding, fuel),
                        bindings,
                    )),
                    member: member.clone(),
                }
            }
            K::TypeAlias(qn) => {
                if expanding.contains(qn) {
                    return NormalTy::RecVar(qn.clone());
                }
                let Some(def) = ctx.alias_def(qn) else {
                    return NormalTy::OpaqueAlias(qn.clone());
                };
                expanding.insert(qn.clone());
                let body = Self::from_ty(&def, ctx, expanding, fuel);
                expanding.remove(qn);
                if body.mentions_rec_var(qn) {
                    NormalTy::Mu {
                        binder: qn.clone(),
                        body: Box::new(body),
                    }
                } else {
                    body
                }
            }
            K::GenericTypeAlias(qn, args) => {
                let plain_args: Vec<Ty> = args
                    .iter()
                    .map(|ty| {
                        interned::ClosedTy::try_from(ty)
                            .unwrap_or_else(|_| {
                                unreachable!(
                                    "inference variable reached type normalization inside a generic alias"
                                )
                            })
                            .to_plain()
                    })
                    .collect();
                if fuel > 0
                    && let Some(def) = ctx.generic_alias_def(qn, &plain_args)
                {
                    return Self::from_ty(&def, ctx, expanding, fuel - 1);
                }
                NormalTy::OpaqueGenericAlias(
                    qn.clone(),
                    Self::from_interned_all(args, ctx, expanding, fuel),
                )
            }
        }
    }

    fn from_interned_all<C: TypeContext>(
        tys: &[interned::Ty],
        ctx: &C,
        expanding: &mut HashSet<DefaultCompilerHead>,
        fuel: u32,
    ) -> Vec<NormalTy<DefaultCompilerHead, Named>> {
        tys.iter()
            .map(|ty| Self::from_interned(ty, ctx, expanding, fuel))
            .collect()
    }
}

pub fn is_subtype_interned<C: TypeContext>(
    sub: &interned::ClosedTy,
    sup: &interned::ClosedTy,
    ctx: &C,
) -> bool {
    if sub == sup {
        return true;
    }
    if !matches!(
        (sub.kind(), sup.kind()),
        (
            interned::InferTy::Interface(..),
            interned::InferTy::Interface(..)
        )
    ) && interned_heads_definitely_differ(sub, sup)
    {
        return false;
    }
    let sub = NormalTy::canonical_interned(sub, ctx);
    let sup = NormalTy::canonical_interned(sup, ctx);
    sub.is_subtype_of(&sup, ctx, &mut HashSet::new())
}

pub fn equivalent_interned<C: TypeContext>(
    a: &interned::ClosedTy,
    b: &interned::ClosedTy,
    ctx: &C,
) -> bool {
    if a == b {
        return true;
    }
    if interned_heads_definitely_differ(a, b) {
        return false;
    }
    NormalTy::canonical_interned(a, ctx) == NormalTy::canonical_interned(b, ctx)
}

fn interned_heads_definitely_differ(a: &interned::Ty, b: &interned::Ty) -> bool {
    use interned::InferTy as K;
    match (a.kind(), b.kind()) {
        (K::Class(q1, ..), K::Class(q2, ..))
        | (K::Interface(q1, ..), K::Interface(q2, ..))
        | (K::Enum(q1, ..), K::Enum(q2, ..)) => q1 != q2,
        (K::EnumVariant(q1, v1, ..), K::EnumVariant(q2, v2, ..)) => q1 != q2 || v1 != v2,
        (a, b) => categories_differ(Category::of_interned_head(a), Category::of_interned_head(b)),
    }
}

pub fn normalize_interned<C: TypeContext>(ty: &interned::ClosedTy, ctx: &C) -> interned::ClosedTy {
    let (t, saw_mu) = NormalTy::canonical_bottom_up_interned(ty, ctx);
    interned::ClosedTy::closed_by_construction(if saw_mu && t.contains_mu() {
        interned::Ty::from_plain(&mu::canonicalize_mu_with_render(t, ctx).1)
    } else {
        t.in_written_order(ctx).into_interned()
    })
}

pub fn canonical_union_interned<C: TypeContext>(
    members: &[interned::ClosedTy],
    ctx: &C,
) -> interned::ClosedTy {
    let named = NormalTy::Union(
        members
            .iter()
            .map(|member| {
                NormalTy::from_interned(
                    member.as_ty(),
                    ctx,
                    &mut HashSet::new(),
                    PROJECTION_REDUCTION_FUEL,
                )
            })
            .collect(),
    );
    let mut saw_mu = false;
    let resolved = named.resolve_binders(&mut Vec::new(), &mut saw_mu);
    let t = resolved.canonicalize(ctx, saw_mu, &mut HashSet::new());
    let t = if saw_mu && t.contains_mu() {
        mu::canonicalize_mu(t, ctx)
    } else {
        t
    };
    interned::ClosedTy::closed_by_construction(t.in_written_order(ctx).into_interned())
}

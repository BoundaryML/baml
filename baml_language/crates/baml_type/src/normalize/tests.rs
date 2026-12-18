//! Unit tests for the canonical type algebra, driven by a hand-built
//! [`TypeContext`] stub that records nominal facts directly.

use std::{cell::Cell, collections::HashMap};

use super::*;
use crate::{DeclName, Freshness, FunctionParamTy, Literal, Name, Ty};

// ── stub context ───────────────────────────────────────────────────────────

#[derive(Default)]
struct Ctx {
    aliases: HashMap<DeclName, Ty>,
    generic_aliases: HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    /// `(concrete nominal head, interface head)` membership facts.
    impls: Vec<(DeclName, DeclName)>,
    /// `(primitive name, interface head)` membership facts (e.g. `int: Compare`).
    prim_impls: Vec<(&'static str, DeclName)>,
    /// `(interface head, required interface head)` direct requirements.
    requires: Vec<(DeclName, DeclName)>,
    /// Conjunction (`T: A + B`) bounds per type variable.
    var_bounds: HashMap<ParamTy, Vec<Ty>>,
    enums: HashMap<DeclName, Vec<Name>>,
    /// Declared `extends` bounds per `(interface head, associated-type name)`.
    assoc_bounds: HashMap<(DeclName, Name), Vec<Ty>>,
    /// `(base, interface head, member) → reduced type` projection facts, for the
    /// `project` oracle. A `Vec` (not a map) because `Ty` is not `Hash`.
    projections: Vec<(Ty, DeclName, Name, Ty)>,
    /// How many times the algebra asked for an alias definition: a refutation
    /// that skips canonicalization never asks.
    alias_lookups: Cell<usize>,
    /// Write heads in the reverse of their own order ([`HeadOrder`]).
    writes_heads_reversed: bool,
}

/// The reverse of the heads' own order, and none of it known.
impl HeadOrder<DeclName> for Ctx {
    type Arbitrary = ();

    fn relation(&self, a: &DeclName, b: &DeclName) -> Relation<()> {
        Relation::Arbitrary(b.cmp(a), ())
    }
}

fn nominal_head(ty: &Ty) -> Option<DeclName> {
    match ty {
        Ty::Class(q, ..) | Ty::Interface(q, ..) | Ty::Enum(q) | Ty::EnumVariant(q, ..) => {
            Some(q.clone())
        }
        _ => None,
    }
}

fn primitive_name(ty: &Ty) -> Option<&'static str> {
    match ty {
        Ty::Int => Some("int"),
        Ty::Bigint => Some("bigint"),
        Ty::Float => Some("float"),
        Ty::String => Some("string"),
        Ty::Bool => Some("bool"),
        _ => None,
    }
}

impl TypeContext for Ctx {
    fn head_order(&self) -> Option<&dyn WrittenOrder<DeclName>> {
        self.writes_heads_reversed
            .then_some(self as &dyn WrittenOrder<DeclName>)
    }

    /// A name-based context represents a declaration by its own name, so this
    /// is the identity — no resolution step, and never `None`.
    fn well_known(&self, head: WellKnownHead) -> Option<DeclName> {
        well_known_decl(crate::test_roots::lang(), head)
    }

    fn alias_def(&self, name: &DeclName) -> Option<Ty> {
        self.alias_lookups.set(self.alias_lookups.get() + 1);
        self.aliases.get(name).cloned()
    }

    fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, Ty)> {
        self.generic_aliases.get(name).cloned()
    }

    fn implements_interface(&self, concrete: &Ty, interface: &Interface) -> bool {
        let iface = &interface.name;
        if let Some(c) = nominal_head(concrete) {
            return self.impls.iter().any(|(cc, ii)| *cc == c && ii == iface);
        }
        if let Some(p) = primitive_name(concrete) {
            return self
                .prim_impls
                .iter()
                .any(|(pp, ii)| *pp == p && ii == iface);
        }
        false
    }

    fn type_var_bound(&self, param: &ParamTy) -> Vec<Interface> {
        self.var_bounds
            .get(param)
            .into_iter()
            .flatten()
            .filter_map(Ty::as_interface)
            .collect()
    }

    fn interface_requires(&self, sub: &Interface, sup: &Interface) -> bool {
        let (a, b) = (&sub.name, &sup.name);
        a == b || self.requires.iter().any(|(x, y)| x == a && y == b)
    }

    fn enum_variants(&self, name: &DeclName) -> Option<Vec<Name>> {
        self.enums.get(name).cloned()
    }

    fn associated_type_bound(&self, interface: &Interface, assoc: Name) -> Vec<Interface> {
        self.assoc_bounds
            .get(&(interface.name.clone(), assoc))
            .into_iter()
            .flatten()
            .filter_map(Ty::as_interface)
            .collect()
    }

    fn project(
        &self,
        base: &Ty,
        interface: &Interface,
        member: &Name,
        _fuel: u32,
    ) -> ProjectionStep {
        self.projections
            .iter()
            .find(|(b, i, m, _)| b == base && i == &interface.name && m == member)
            .map_or(ProjectionStep::Opaque, |(_, _, _, reduced)| {
                ProjectionStep::Reduced(reduced.clone())
            })
    }
}

// ── constructors ─────────────────────────────────────────────────────────--

fn qtn(s: &str) -> DeclName {
    crate::test_roots::local(Name::new(s))
}
fn class(s: &str) -> Ty {
    Ty::Class(qtn(s), Box::new([]))
}
fn class1(s: &str, arg: Ty) -> Ty {
    Ty::Class(qtn(s), Box::new([arg]))
}
fn iface(s: &str) -> Ty {
    Ty::Interface(qtn(s), Box::new([]), Box::new([]))
}
fn enum_ty(s: &str) -> Ty {
    Ty::Enum(qtn(s))
}
fn variant(e: &str, v: &str) -> Ty {
    Ty::EnumVariant(qtn(e), Name::new(v))
}
fn lit_int(n: i64) -> Ty {
    Ty::Literal(Literal::Int(n), Freshness::Regular)
}
fn union(v: Vec<Ty>) -> Ty {
    Ty::Union(v.into())
}
fn list(t: Ty) -> Ty {
    Ty::List(Box::new(t))
}
fn alias(s: &str) -> Ty {
    Ty::TypeAlias(qtn(s))
}
fn param(index: u32, name: &str) -> ParamTy {
    ParamTy::new(index, Name::new(name))
}
fn typevar(index: u32, name: &str) -> Ty {
    Ty::TypeVar(param(index, name))
}
fn projection(base: Ty, iface_name: &str, member: &str) -> Ty {
    Ty::AssociatedTypeProjection {
        base: Box::new(base),
        interface: Box::new(Interface::new(qtn(iface_name), Box::new([]), Box::new([]))),
        member: Name::new(member),
    }
}

// ── projection reduction ─────────────────────────────────────────────────--

#[test]
fn projection_reduces_to_its_binding() {
    // `(C as Foo).Assoc` *is* the type the oracle reduces it to — a pure type-level
    // operator, so its canonical form is the reduced type.
    let ctx = Ctx {
        projections: vec![(class("C"), qtn("Foo"), Name::new("Assoc"), Ty::string())],
        ..Ctx::default()
    };
    assert!(equivalent(
        &projection(class("C"), "Foo", "Assoc"),
        &Ty::string(),
        &ctx,
    ));
}

// ── BEP-066 shared runtime-type algebra ──────────────────────────────────

#[test]
fn reflection_kind_classes_are_ordinary_classes_disjoint_from_the_carrier() {
    // The nine kind views are wrapper classes holding `_ty: reflect.Type` —
    // no subtyping edge relates them to the `type` carrier in either
    // direction, and as nominal classes they are head-disjoint from it.
    let ctx = Ctx::default();
    let carrier = Ty::Type;

    for kind in crate::type_kind::TypeKind::ALL {
        let view = Ty::Class(
            kind.class_decl(crate::test_roots::root("reflect")),
            Box::new([]),
        );
        assert!(
            !is_subtype(&view, &carrier, &ctx),
            "plain subtype entry admitted {kind:?} beneath the carrier"
        );
        assert!(
            !is_subtype_interned(
                &interned::ClosedTy::try_from(interned::Ty::from_plain(&view))
                    .expect("closed fixture"),
                &interned::ClosedTy::try_from(interned::Ty::from_plain(&carrier))
                    .expect("closed fixture"),
                &ctx,
            ),
            "interned subtype entry admitted {kind:?} beneath the carrier"
        );
        assert!(
            !is_subtype(&carrier, &view, &ctx),
            "the carrier is not a subtype of {kind:?}"
        );
        assert!(
            definitely_disjoint(&view, &carrier, &ctx),
            "a kind view is an ordinary class, head-disjoint from the carrier"
        );
    }
}

#[test]
fn cyclic_projection_reduction_terminates_and_stays_opaque() {
    // `(C as I).A → (C as J).B → (C as I).A → …`: fuel-bounded, so normalization
    // terminates (this test completing proves it) and the projection stays opaque —
    // never wrongly equated to a concrete type.
    let ctx = Ctx {
        projections: vec![
            (
                class("C"),
                qtn("I"),
                Name::new("A"),
                projection(class("C"), "J", "B"),
            ),
            (
                class("C"),
                qtn("J"),
                Name::new("B"),
                projection(class("C"), "I", "A"),
            ),
        ],
        ..Ctx::default()
    };
    assert!(!equivalent(
        &projection(class("C"), "I", "A"),
        &Ty::int(),
        &ctx,
    ));
}

// ── union algebra ────────────────────────────────────────────────────────--

#[test]
fn union_aci() {
    let ctx = Ctx::default();
    // Commutativity.
    assert!(equivalent(
        &union(vec![Ty::int(), Ty::string()]),
        &union(vec![Ty::string(), Ty::int()]),
        &ctx,
    ));
    // Idempotence.
    assert!(equivalent(
        &union(vec![Ty::int(), Ty::int()]),
        &Ty::int(),
        &ctx
    ));
    // Associativity / flattening.
    assert!(equivalent(
        &union(vec![Ty::int(), union(vec![Ty::string(), Ty::bool()])]),
        &union(vec![union(vec![Ty::int(), Ty::string()]), Ty::bool()]),
        &ctx,
    ));
}

#[test]
fn never_is_removed_unknown_absorbs() {
    let ctx = Ctx::default();
    assert!(equivalent(
        &union(vec![Ty::int(), Ty::Never]),
        &Ty::int(),
        &ctx,
    ));
    assert!(equivalent(
        &union(vec![Ty::int(), Ty::Unknown]),
        &Ty::Unknown,
        &ctx,
    ));
}

#[test]
fn literal_types_are_subtypes_of_their_base_only() {
    // A literal type is a member of its base primitive's value set — a free,
    // representation-preserving widening (TYPE_SYSTEM.md §BAML Subtyping Cases) —
    // and of any union/optional containing it. It does NOT cross representations:
    // `42 <: float` would be an int→float coercion, which is not a subtype
    // relation.
    let ctx = Ctx::default();
    assert!(is_subtype(&lit_int(42), &Ty::int(), &ctx));
    assert!(is_subtype(&lit_float("3.14"), &Ty::float(), &ctx));
    assert!(is_subtype(
        &Ty::Literal(Literal::String("hello".to_string()), Freshness::Regular),
        &Ty::string(),
        &ctx
    ));
    assert!(is_subtype(
        &Ty::Literal(Literal::Bool(true), Freshness::Regular),
        &Ty::bool(),
        &ctx
    ));
    assert!(!is_subtype(&lit_int(42), &Ty::float(), &ctx));
    // Union / optional membership.
    assert!(is_subtype(
        &lit_int(42),
        &union(vec![Ty::string(), Ty::int()]),
        &ctx
    ));
    assert!(is_subtype(&lit_int(42), &Ty::optional(Ty::int()), &ctx));
    assert!(is_subtype(&Ty::null(), &Ty::optional(Ty::string()), &ctx));
}

#[test]
fn numeric_types_do_not_widen_across_representations() {
    // Concrete types are atomic: `int` (i64) is not a subtype of `float` (f64 —
    // precision loss past 2^53) nor of `bigint` (heap representation); those
    // conversions are explicit or FFI-boundary coercions, never subtyping. The
    // same holds under an (invariant) container.
    let ctx = Ctx::default();
    assert!(!is_subtype(&Ty::int(), &Ty::float(), &ctx));
    assert!(!is_subtype(&Ty::int(), &bigint(), &ctx));
    assert!(!is_subtype(&Ty::list(Ty::int()), &Ty::list(bigint()), &ctx));
}

#[test]
fn literal_into_base_absorption() {
    let ctx = Ctx::default();
    // `int | 99 == int`.
    assert!(equivalent(
        &union(vec![lit_int(99), Ty::int()]),
        &Ty::int(),
        &ctx
    ));
    assert_eq!(
        normalize(&union(vec![lit_int(99), Ty::int()]), &ctx),
        Ty::int()
    );
    // A bare literal does not absorb into a different base.
    assert!(!equivalent(
        &union(vec![lit_int(99), Ty::string()]),
        &Ty::int(),
        &ctx
    ));
}

#[test]
fn optional_is_union_with_null() {
    let ctx = Ctx::default();
    let null = Ty::Null;
    assert!(equivalent(
        &Ty::optional(Ty::int()),
        &union(vec![Ty::int(), null]),
        &ctx,
    ));
}

// ── enums ──────────────────────────────────────────────────────────────────

#[test]
fn enum_completeness_collapse() {
    let mut ctx = Ctx::default();
    ctx.enums
        .insert(qtn("Side"), vec![Name::new("Left"), Name::new("Right")]);

    // All variants present → the enum.
    assert!(equivalent(
        &union(vec![variant("Side", "Left"), variant("Side", "Right")]),
        &enum_ty("Side"),
        &ctx,
    ));
    // An incomplete set does NOT collapse.
    assert!(!equivalent(
        &variant("Side", "Left"),
        &enum_ty("Side"),
        &ctx
    ));
    // A bare enum absorbs its own variants.
    assert!(equivalent(
        &union(vec![variant("Side", "Left"), enum_ty("Side")]),
        &enum_ty("Side"),
        &ctx,
    ));
}

#[test]
fn unknown_enum_does_not_collapse() {
    // No `enum_variants` fact registered → fail-safe: keep the variants.
    let ctx = Ctx::default();
    assert!(!equivalent(
        &union(vec![variant("Side", "Left"), variant("Side", "Right")]),
        &enum_ty("Side"),
        &ctx,
    ));
}

// ── interface absorption ─────────────────────────────────────────────────--

#[test]
fn concrete_implements_interface() {
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Dog"), qtn("Animal")));

    assert!(is_subtype(&class("Dog"), &iface("Animal"), &ctx));
    // `Dog | Animal == Animal`.
    assert!(equivalent(
        &union(vec![class("Dog"), iface("Animal")]),
        &iface("Animal"),
        &ctx,
    ));
    // A non-implementor is not absorbed.
    assert!(!is_subtype(&class("Rock"), &iface("Animal"), &ctx));
    assert!(!equivalent(
        &union(vec![class("Rock"), iface("Animal")]),
        &iface("Animal"),
        &ctx,
    ));
}

#[test]
fn interface_requires_absorption() {
    let mut ctx = Ctx::default();
    ctx.requires.push((qtn("Compare"), qtn("Equals")));

    assert!(is_subtype(&iface("Compare"), &iface("Equals"), &ctx));
    // `Compare | Equals == Equals`.
    assert!(equivalent(
        &union(vec![iface("Compare"), iface("Equals")]),
        &iface("Equals"),
        &ctx,
    ));
    assert!(!is_subtype(&iface("Equals"), &iface("Compare"), &ctx));
}

#[test]
fn type_var_bound_absorption() {
    let mut ctx = Ctx::default();
    ctx.var_bounds.insert(param(0, "T"), vec![iface("Animal")]);

    assert!(is_subtype(&typevar(0, "T"), &iface("Animal"), &ctx));
    // `T | Animal == Animal` when `T: Animal`.
    assert!(equivalent(
        &union(vec![typevar(0, "T"), iface("Animal")]),
        &iface("Animal"),
        &ctx,
    ));
    // A different type variable is not absorbed and not equivalent.
    assert!(!equivalent(&typevar(0, "T"), &typevar(1, "U"), &ctx));
}

#[test]
fn type_var_bounds_use_full_param_identity() {
    let mut ctx = Ctx::default();
    ctx.var_bounds.insert(param(1, "T"), vec![iface("Animal")]);

    assert!(!is_subtype(&typevar(0, "T"), &iface("Animal"), &ctx));
    assert!(is_subtype(&typevar(1, "T"), &iface("Animal"), &ctx));
}

#[test]
fn type_var_conjunction_bound() {
    // `T: Animal + Compare` (a Rust-style `+` conjunction), and `Compare`
    // transitively requires `Equals`.
    let mut ctx = Ctx::default();
    ctx.var_bounds
        .insert(param(0, "T"), vec![iface("Animal"), iface("Compare")]);
    ctx.requires.push((qtn("Compare"), qtn("Equals")));

    // Each conjunct is provable on its own…
    assert!(is_subtype(&typevar(0, "T"), &iface("Animal"), &ctx));
    assert!(is_subtype(&typevar(0, "T"), &iface("Compare"), &ctx));
    // …including transitively through a conjunct's `requires`.
    assert!(is_subtype(&typevar(0, "T"), &iface("Equals"), &ctx));
    // An interface that no conjunct provides is not a supertype.
    assert!(!is_subtype(&typevar(0, "T"), &iface("Serialize"), &ctx));

    // Union absorption follows the same per-conjunct rule.
    assert!(equivalent(
        &union(vec![typevar(0, "T"), iface("Equals")]),
        &iface("Equals"),
        &ctx,
    ));
    assert!(!equivalent(
        &union(vec![typevar(0, "T"), iface("Serialize")]),
        &iface("Serialize"),
        &ctx,
    ));
}

// ── invariant generics ───────────────────────────────────────────────────--

#[test]
fn generics_are_invariant_up_to_equivalence() {
    let ctx = Ctx::default();
    assert!(!equivalent(
        &class1("Box", Ty::int()),
        &class1("Box", Ty::string()),
        &ctx
    ));
    // Equivalent argument spellings make the containers equivalent.
    assert!(equivalent(
        &class1("Box", union(vec![lit_int(1), Ty::int()])),
        &class1("Box", Ty::int()),
        &ctx,
    ));
    assert!(!is_subtype(
        &class1("Box", Ty::int()),
        &class1("Box", Ty::string()),
        &ctx
    ));
}

// ── subtype basics ───────────────────────────────────────────────────────--

#[test]
fn subtype_basics() {
    let ctx = Ctx::default();
    let never = Ty::Never;
    let unknown = Ty::Unknown;

    assert!(is_subtype(&lit_int(1), &Ty::int(), &ctx));
    assert!(is_subtype(&variant("Side", "Left"), &enum_ty("Side"), &ctx));
    assert!(is_subtype(&never, &Ty::int(), &ctx));
    assert!(is_subtype(&Ty::int(), &unknown, &ctx));
    assert!(!is_subtype(&unknown, &Ty::int(), &ctx));

    // No numeric coercion across representations.
    assert!(!is_subtype(&Ty::int(), &Ty::Bigint, &ctx));

    // Union decomposition.
    assert!(is_subtype(
        &Ty::int(),
        &union(vec![Ty::int(), Ty::string()]),
        &ctx
    ));
    assert!(is_subtype(
        &union(vec![Ty::int(), Ty::string()]),
        &union(vec![Ty::string(), Ty::int(), Ty::bool()]),
        &ctx,
    ));
    assert!(!is_subtype(
        &union(vec![Ty::int(), Ty::string()]),
        &Ty::int(),
        &ctx
    ));
}

// ── subtyping: variance, holes, unions (flip de-risk) ─────────────────────--

#[test]
fn invariant_arg_distinguishes_top_from_recovery_sentinel() {
    // The exact divergence the subtyping migration relies on. Generics are
    // invariant (TYPE_SYSTEM.md §Variance), so the genuine top type `unknown`
    // (`Unknown`) is invariant-distinct: `Box<unknown>` is NOT `Box<int>`.
    // The error-recovery sentinel (`Error`) is different — it stays
    // bidirectionally compatible, so a recovered `Box<Error>` never cascades a
    // subtype error. Keeping the two apart is what lets error recovery use the
    // sentinel while `unknown` keeps its sound invariant identity.
    let ctx = Ctx::default();
    let top = Ty::Unknown;
    let sentinel = Ty::Error;

    assert!(!is_subtype(
        &class1("Box", top.clone()),
        &class1("Box", Ty::int()),
        &ctx
    ));
    assert!(!is_subtype(
        &class1("Box", Ty::int()),
        &class1("Box", top),
        &ctx
    ));

    assert!(is_subtype(
        &class1("Box", sentinel.clone()),
        &class1("Box", Ty::int()),
        &ctx
    ));
    assert!(is_subtype(
        &class1("Box", Ty::int()),
        &class1("Box", sentinel),
        &ctx
    ));
}

#[test]
fn function_subtyping_is_contravariant_in_params_covariant_in_return() {
    // TYPE_SYSTEM.md §Variance: `foo: (int | string) -> bool throws never` is a
    // subtype of `(int) -> bool | float throws never` — the parameter is
    // contravariant (`int <: int | string`) and the return covariant
    // (`bool <: bool | float`).
    let ctx = Ctx::default();
    let never = Ty::Never;
    let float = Ty::Float;
    let foo = Ty::Function {
        params: Box::new([FunctionParamTy::required(
            None,
            union(vec![Ty::int(), Ty::string()]),
        )]),
        ret: Box::new(Ty::bool()),
        throws: Box::new(never.clone()),
    };
    let expected = Ty::Function {
        params: Box::new([FunctionParamTy::required(None, Ty::int())]),
        ret: Box::new(union(vec![Ty::bool(), float])),
        throws: Box::new(never),
    };
    assert!(is_subtype(&foo, &expected, &ctx));
    // The reverse fails: `int | string` (foo's param) is not <: `int`, so the
    // contravariant direction rejects it.
    assert!(!is_subtype(&expected, &foo, &ctx));
}

#[test]
fn function_throws_is_covariant() {
    // Error type is covariant (TYPE_SYSTEM.md, Subtyping Rules → Variance): a
    // function that throws `never` is a subtype of one that throws `int`, but not
    // the reverse.
    let ctx = Ctx::default();
    let mk = |throws: Ty| Ty::Function {
        params: Box::new([]),
        ret: Box::new(Ty::string()),
        throws: Box::new(throws),
    };
    let never = Ty::Never;
    assert!(is_subtype(&mk(never.clone()), &mk(Ty::int()), &ctx));
    assert!(!is_subtype(&mk(Ty::int()), &mk(never), &ctx));
}

#[test]
fn function_required_param_names_are_insignificant() {
    // Required params are positional; their names are not part of the type
    // (TYPE_SYSTEM.md, Subtyping Rules), so two functions differing only in a
    // required param's name are equivalent (a named vs unnamed one too).
    let ctx = Ctx::default();
    let mk = |name: Option<&str>| Ty::Function {
        params: Box::new([FunctionParamTy::required(name.map(Name::new), Ty::int())]),
        ret: Box::new(Ty::string()),
        throws: Box::new(Ty::Never),
    };
    assert!(equivalent(&mk(Some("a")), &mk(Some("b")), &ctx));
    assert!(equivalent(&mk(Some("a")), &mk(None), &ctx));
}

#[test]
fn function_optional_params_follow_the_superset_rule() {
    // Optional params (BEP-033) are matched by name, and the *subtype* declares a
    // superset of them — a subset function type accepts more optional args
    // (TYPE_SYSTEM.md, Subtyping Rules). Their order is insignificant.
    let ctx = Ctx::default();
    let func = |params: Vec<FunctionParamTy>| Ty::Function {
        params: params.into(),
        ret: Box::new(Ty::string()),
        throws: Box::new(Ty::Never),
    };
    let req = FunctionParamTy::required(None, Ty::string());
    let opt_max = FunctionParamTy::optional(Some(Name::new("max")), Ty::int());
    let opt_filter = FunctionParamTy::optional(Some(Name::new("filter")), Ty::string());

    let two = func(vec![req.clone(), opt_max.clone(), opt_filter.clone()]);
    let one = func(vec![req.clone(), opt_filter.clone()]);

    // More optionals <: fewer optionals; the reverse fails (missing `max`).
    assert!(is_subtype(&two, &one, &ctx));
    assert!(!is_subtype(&one, &two, &ctx));

    // Optional order does not matter: reordered forms are mutual subtypes.
    let two_reordered = func(vec![req, opt_filter, opt_max]);
    assert!(is_subtype(&two, &two_reordered, &ctx));
    assert!(is_subtype(&two_reordered, &two, &ctx));
}

#[test]
fn function_optional_and_required_params_are_incomparable() {
    // A single-required-param function and a single-optional-param function are
    // unrelated: the required-arity check (equal counts) already fails both ways.
    let ctx = Ctx::default();
    let mk = |optional: bool| Ty::Function {
        params: Box::new([if optional {
            FunctionParamTy::optional(Some(Name::new("value")), Ty::int())
        } else {
            FunctionParamTy::required(Some(Name::new("value")), Ty::int())
        }]),
        ret: Box::new(Ty::string()),
        throws: Box::new(Ty::Never),
    };
    assert!(!is_subtype(&mk(true), &mk(false), &ctx));
    assert!(!is_subtype(&mk(false), &mk(true), &ctx));
}

#[test]
fn interface_membership_through_unions() {
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Dog"), qtn("Animal")));
    ctx.impls.push((qtn("Cat"), qtn("Animal")));

    // A concrete implementor is a subtype of an interface wrapped in a union.
    assert!(is_subtype(
        &class("Dog"),
        &union(vec![iface("Animal"), Ty::null()]),
        &ctx,
    ));
    // A union of implementors is a subtype of the interface (left-union rule).
    assert!(is_subtype(
        &union(vec![class("Dog"), class("Cat")]),
        &iface("Animal"),
        &ctx,
    ));
    // …but `null` is not a member of the bare interface.
    assert!(!is_subtype(
        &Ty::optional(class("Dog")),
        &iface("Animal"),
        &ctx
    ));
}

#[test]
fn type_var_is_reflexive_independent_of_its_bound() {
    // A type variable is a subtype of itself, of a union containing itself, and
    // of its own optional — by identity, no bound needed. (The legacy oracle
    // special-cased this before bound expansion; the canonical algebra gets it
    // from reflexivity + the right-union rule.)
    let ctx = Ctx::default();
    assert!(is_subtype(&typevar(0, "T"), &typevar(0, "T"), &ctx));
    assert!(is_subtype(
        &typevar(0, "T"),
        &union(vec![typevar(0, "T"), typevar(1, "U")]),
        &ctx,
    ));
    assert!(is_subtype(
        &typevar(0, "T"),
        &Ty::optional(typevar(0, "T")),
        &ctx
    ));
    // An unbounded `T` is not a subtype of an unrelated concrete type.
    assert!(!is_subtype(&typevar(0, "T"), &Ty::int(), &ctx));
}

#[test]
fn symbolic_associated_type_projection_subtypes_via_its_bound() {
    // `interface Iter { type Item extends Summarizable }`, with `Summarizable`
    // transitively requiring `Displayable`. A still-symbolic projection
    // `(T as Iter).Item` (the base is a type variable, so it can't be resolved
    // to a concrete type) is a subtype of its declared bound's supertypes — the
    // projection analogue of a type-var bound.
    let mut ctx = Ctx::default();
    ctx.assoc_bounds.insert(
        (qtn("Iter"), Name::new("Item")),
        vec![iface("Summarizable")],
    );
    ctx.requires.push((qtn("Summarizable"), qtn("Displayable")));

    let proj = |interface: Interface| Ty::AssociatedTypeProjection {
        base: Box::new(typevar(0, "T")),
        interface: Box::new(interface),
        member: Name::new("Item"),
    };
    let iter_proj = proj(
        iface("Iter")
            .as_interface()
            .expect("iface() builds an interface existential"),
    );

    assert!(is_subtype(&iter_proj, &iface("Summarizable"), &ctx));
    // …including transitively through the bound's `requires`.
    assert!(is_subtype(&iter_proj, &iface("Displayable"), &ctx));
    // Not a subtype of an interface the bound doesn't provide.
    assert!(!is_subtype(&iter_proj, &iface("Unrelated"), &ctx));
    // Reflexivity still holds (the projection is equal to itself).
    assert!(is_subtype(&iter_proj, &iter_proj, &ctx));
}

// ── aliases & recursion ──────────────────────────────────────────────────--

#[test]
fn non_recursive_alias_expands() {
    let mut ctx = Ctx::default();
    ctx.aliases.insert(qtn("MyInt"), Ty::int());
    assert!(equivalent(&Ty::TypeAlias(qtn("MyInt")), &Ty::int(), &ctx));
}

#[test]
fn unresolved_alias_is_opaque() {
    let ctx = Ctx::default();
    let a = Ty::TypeAlias(qtn("Missing"));
    // Equal only to itself; never equated to a concrete type (fail-safe).
    assert!(equivalent(&a, &a, &ctx));
    assert!(!equivalent(&a, &Ty::int(), &ctx));
}

#[test]
fn recursive_alias_terminates() {
    // `Tree = int | Box<Tree>` — normalization and subtyping must not diverge.
    let mut ctx = Ctx::default();
    let tree = qtn("Tree");
    ctx.aliases.insert(
        tree.clone(),
        union(vec![Ty::int(), class1("Box", Ty::TypeAlias(tree.clone()))]),
    );
    let alias = Ty::TypeAlias(tree.clone());

    assert!(equivalent(&alias, &alias, &ctx));
    assert!(is_subtype(&alias, &alias, &ctx));
    // The recursive alias is not equivalent to a flat unrelated type.
    assert!(!equivalent(&alias, &Ty::int(), &ctx));
}

// ── bool completeness ────────────────────────────────────────────────────--

#[test]
fn complete_bool_literals_collapse_to_bool() {
    // `(true | false) == bool` (TYPE_SYSTEM.md §Subtyping Cases) — the bool
    // analogue of enum completeness, context-free.
    let ctx = Ctx::default();
    let both = union(vec![lit_bool(true), lit_bool(false)]);
    assert!(equivalent(&both, &Ty::bool(), &ctx));
    assert!(is_subtype(&Ty::bool(), &both, &ctx));
    assert!(is_subtype(&both, &Ty::bool(), &ctx));
    assert!(equivalent(
        &union(vec![lit_bool(true), lit_bool(false), Ty::int()]),
        &union(vec![Ty::bool(), Ty::int()]),
        &ctx,
    ));
    // A single literal does not collapse (absorption into a present base still
    // applies).
    assert!(!equivalent(&lit_bool(true), &Ty::bool(), &ctx));
    assert!(equivalent(
        &union(vec![Ty::bool(), lit_bool(true)]),
        &Ty::bool(),
        &ctx
    ));
    // Through recursion: the collapse applies inside μ-bodies too.
    let mut ctx = Ctx::default();
    ctx.aliases.insert(
        qtn("A"),
        union(vec![lit_bool(true), lit_bool(false), list(alias("A"))]),
    );
    ctx.aliases
        .insert(qtn("B"), union(vec![Ty::bool(), list(alias("B"))]));
    assert!(equivalent(&alias("A"), &alias("B"), &ctx));
}

// ── equirecursive canonical forms ────────────────────────────────────────--

/// `type A = int | A[]` registered under the given name.
fn int_list_alias(ctx: &mut Ctx, name: &str) {
    ctx.aliases
        .insert(qtn(name), union(vec![Ty::int(), list(alias(name))]));
}

#[test]
fn alpha_equivalent_recursive_aliases() {
    // Recursive aliases are equirecursive: the alias name carries no identity,
    // so two aliases with the same definition denote the same type.
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    int_list_alias(&mut ctx, "B");
    assert!(equivalent(&alias("A"), &alias("B"), &ctx));
    assert!(is_subtype(&alias("A"), &alias("B"), &ctx));
    assert!(is_subtype(&alias("B"), &alias("A"), &ctx));

    ctx.aliases.insert(qtn("R"), class1("Box", alias("R")));
    ctx.aliases.insert(qtn("S"), class1("Box", alias("S")));
    assert!(equivalent(&alias("R"), &alias("S"), &ctx));
}

#[test]
fn recursive_alias_spelling_invariance() {
    // Every finite unfolding of a recursive alias spells the same regular tree.
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    let body = union(vec![Ty::int(), list(alias("A"))]);
    let twice = union(vec![Ty::int(), list(body.clone())]);
    assert!(equivalent(&alias("A"), &body, &ctx));
    assert!(equivalent(&alias("A"), &twice, &ctx));
    assert!(equivalent(&list(alias("A")), &list(body.clone()), &ctx));
    assert!(equivalent(
        &class1("Box", alias("A")),
        &class1("Box", body),
        &ctx
    ));
}

#[test]
fn mutually_recursive_aliases_are_equivalent() {
    // `type A = int | B[]` and `type B = int | A[]` unfold to one tree.
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![Ty::int(), list(alias("B"))]));
    ctx.aliases
        .insert(qtn("B"), union(vec![Ty::int(), list(alias("A"))]));
    assert!(equivalent(&alias("A"), &alias("B"), &ctx));
    assert!(equivalent(
        &alias("A"),
        &union(vec![Ty::int(), list(alias("A"))]),
        &ctx
    ));
}

#[test]
fn unguarded_members_are_vacuous() {
    // Productivity: an unguarded recursive union member admits only vacuous
    // circular derivations, so it contributes nothing — `type A = A | A[]` is
    // `type B = B[]`, and a fully unguarded `type C = C` is uninhabited.
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![alias("A"), list(alias("A"))]));
    ctx.aliases.insert(qtn("B"), list(alias("B")));
    ctx.aliases.insert(qtn("C"), alias("C"));
    assert!(equivalent(&alias("A"), &alias("B"), &ctx));
    assert!(equivalent(&alias("C"), &Ty::Never, &ctx));
    // The soundness regression: before ε-closure, the assumption-set probe
    // fired on `string ≤ A` through the unguarded member without crossing a
    // constructor, wrongly answering `true`.
    assert!(!is_subtype(&Ty::string(), &alias("A"), &ctx));
    assert!(!is_subtype(&class("Dog"), &alias("A"), &ctx));
    // The guarded content is still there.
    assert!(is_subtype(&list(alias("A")), &alias("A"), &ctx));
}

#[test]
fn normalize_is_idempotent_on_recursive_aliases() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    ctx.aliases
        .insert(qtn("M"), union(vec![Ty::int(), list(alias("B"))]));
    ctx.aliases
        .insert(qtn("B"), union(vec![Ty::int(), list(alias("M"))]));
    ctx.aliases.insert(qtn("R"), class1("Box", alias("R")));
    let corpus = [
        alias("A"),
        list(alias("A")),
        class1("Box", alias("A")),
        alias("M"),
        alias("R"),
        union(vec![Ty::string(), alias("A")]),
    ];
    for t in corpus {
        let once = ctx.normalize(&t);
        let twice = ctx.normalize(&once);
        assert_eq!(once, twice, "normalize must be idempotent for {t:?}");
        assert!(
            equivalent(&t, &once, &ctx),
            "normalize must preserve identity for {t:?}"
        );
    }
}

#[test]
fn normalize_folds_nested_recursion_and_unfolds_the_root() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    // Root-unfold-once: a recursive alias at the root exposes its head
    // constructor, with the recursive occurrence folded back to the name.
    assert_eq!(
        ctx.normalize(&alias("A")),
        union(vec![Ty::int(), list(alias("A"))])
    );
    // Nested recursion stays folded: `A[]` renders as `A[]`, not the unfolding.
    assert_eq!(ctx.normalize(&list(alias("A"))), list(alias("A")));
    assert_eq!(
        ctx.normalize(&class1("Box", alias("A"))),
        class1("Box", alias("A"))
    );
    // The inline spelling converges to the same rendering as the alias.
    assert_eq!(
        ctx.normalize(&union(vec![Ty::int(), list(alias("A"))])),
        union(vec![Ty::int(), list(alias("A"))])
    );
    // An unguarded member vanishes from the rendering too.
    ctx.aliases
        .insert(qtn("U"), union(vec![alias("U"), list(alias("U"))]));
    assert_eq!(ctx.normalize(&alias("U")), list(alias("U")));
}

#[test]
fn absorption_completes_across_recursion() {
    // `type A = I | Box<A>` with `Box implements I`: the recursive member is
    // absorbed into the interface, and the μ-binder disappears with it.
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Box"), qtn("I")));
    ctx.aliases
        .insert(qtn("A"), union(vec![iface("I"), class1("Box", alias("A"))]));
    assert!(equivalent(&alias("A"), &iface("I"), &ctx));
    assert_eq!(ctx.normalize(&alias("A")), iface("I"));
}

#[test]
fn recursive_disjointness_is_sound() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    ctx.aliases.insert(qtn("R"), class1("Box", alias("R")));
    // Two spellings of one recursive type are NOT disjoint invariant arguments
    // (unsound constant-folding of `==` before canonicalization was complete).
    let spelled = class1("Box", alias("A"));
    let unfolded = class1("Box", union(vec![Ty::int(), list(alias("A"))]));
    assert!(!ctx.definitely_disjoint(&spelled, &unfolded));
    assert_eq!(ctx.constant_equality(&spelled, &unfolded), None);
    // Genuinely different types keep their provable disjointness through μ.
    assert!(ctx.definitely_disjoint(&alias("R"), &class("Dog")));
    assert!(ctx.definitely_disjoint(&class1("Box", alias("R")), &class("Dog")));
}

// ── compare-style exact-type use (the motivating case) ───────────────────--

#[test]
fn catch_result_union_equals_base() {
    // `(... catch ...) < 0` widens to `int | 99` vs `int`; exact-type ordering
    // needs these to be equivalent so the comparison is accepted.
    let ctx = Ctx::default();
    assert!(equivalent(
        &union(vec![Ty::int(), lit_int(99)]),
        &Ty::int(),
        &ctx
    ));
}

// ── concrete-type disjointness (`==` always-false fold) ──────────────────--

fn bigint() -> Ty {
    Ty::Bigint
}

#[test]
fn disjoint_distinct_primitives() {
    let ctx = Ctx::default();
    // `5 == 5n`: an int literal and bigint never share a concrete type.
    assert!(definitely_disjoint(&lit_int(5), &bigint(), &ctx));
    assert!(definitely_disjoint(&Ty::int(), &bigint(), &ctx));
    assert!(definitely_disjoint(&Ty::int(), &Ty::string(), &ctx));
    assert!(definitely_disjoint(&lit_int(1), &Ty::string(), &ctx));
    // Distinct primitive literals are disjoint (unoverridable built-in equality).
    assert!(definitely_disjoint(&lit_int(1), &lit_int(2), &ctx));
    assert!(definitely_disjoint(&lit_str("a"), &lit_str("b"), &ctx));
    // Same family (incl. literal inside its base, equal literals) → not disjoint.
    assert!(!definitely_disjoint(&Ty::int(), &Ty::int(), &ctx));
    assert!(!definitely_disjoint(&lit_int(1), &Ty::int(), &ctx));
    assert!(!definitely_disjoint(&lit_int(1), &lit_int(1), &ctx));
    // Floats are excluded from literal disjointness (NaN / decimal aliasing),
    // but still disjoint across categories.
    assert!(!definitely_disjoint(
        &lit_float("1.5"),
        &lit_float("2.5"),
        &ctx
    ));
    assert!(definitely_disjoint(&lit_float("1.5"), &Ty::string(), &ctx));
}

#[test]
fn disjoint_invariant_generic_classes() {
    let ctx = Ctx::default();
    // Invariant: distinct instantiations are distinct runtime types.
    assert!(definitely_disjoint(
        &class1("Box", Ty::int()),
        &class1("Box", Ty::string()),
        &ctx
    ));
    assert!(!definitely_disjoint(
        &class1("Box", Ty::int()),
        &class1("Box", Ty::int()),
        &ctx
    ));
    // `unknown` is the determined top type, so `Box<unknown>` is a distinct
    // invariant instantiation from `Box<int>` → disjoint.
    let unknown = Ty::Unknown;
    assert!(definitely_disjoint(
        &class1("Box", unknown),
        &class1("Box", Ty::int()),
        &ctx
    ));
    // A not-yet-resolved generic argument could realize to match → not provable.
    assert!(!definitely_disjoint(
        &class1("Box", typevar(0, "T")),
        &class1("Box", Ty::int()),
        &ctx
    ));
}

fn map_ty(key: Ty, value: Ty) -> Ty {
    Ty::Map {
        key: Box::new(key),
        value: Box::new(value),
    }
}

#[test]
fn containers_are_invariant_even_when_the_element_is_a_genuine_subtype() {
    // The memory-corruption example (TYPE_SYSTEM.md §Variance): `Dog <: Animal`
    // does NOT make `list<Dog> <: list<Animal>`. Element subtyping would let a
    // caller holding the `list<Animal>` view store a non-`Dog` into a `list<Dog>`,
    // so the containers are invariant — related only when the elements are mutual
    // subtypes (equivalent). This is the exact rule value-checking now enforces by
    // routing through this relation instead of the legacy element-covariant one.
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Dog"), qtn("Animal")));
    assert!(is_subtype(&class("Dog"), &iface("Animal"), &ctx));

    assert!(!is_subtype(
        &Ty::list(class("Dog")),
        &Ty::list(iface("Animal")),
        &ctx,
    ));
    assert!(!is_subtype(
        &map_ty(Ty::string(), class("Dog")),
        &map_ty(Ty::string(), iface("Animal")),
        &ctx,
    ));
    // A generic class is invariant in its argument for the same reason.
    assert!(!is_subtype(
        &class1("Box", class("Dog")),
        &class1("Box", iface("Animal")),
        &ctx,
    ));
    // Reflexive same-instantiation still holds.
    assert!(is_subtype(
        &Ty::list(class("Dog")),
        &Ty::list(class("Dog")),
        &ctx,
    ));
}

#[test]
fn disjoint_containers_are_invariant() {
    let ctx = Ctx::default();
    // Different constructors / categories → disjoint.
    assert!(definitely_disjoint(&Ty::list(Ty::int()), &Ty::int(), &ctx));
    assert!(definitely_disjoint(
        &Ty::list(Ty::int()),
        &map_ty(Ty::string(), Ty::int()),
        &ctx
    ));
    assert!(definitely_disjoint(
        &Ty::list(Ty::int()),
        &class("Dog"),
        &ctx
    ));
    // Invariant: distinct element/value instantiations are disjoint (type args
    // are real instance data — there is no empty-container overlap).
    assert!(definitely_disjoint(
        &Ty::list(Ty::int()),
        &Ty::list(Ty::string()),
        &ctx
    ));
    assert!(definitely_disjoint(
        &map_ty(Ty::string(), Ty::int()),
        &map_ty(Ty::string(), Ty::bool()),
        &ctx
    ));
    // Same instantiation → not disjoint.
    assert!(!definitely_disjoint(
        &Ty::list(Ty::int()),
        &Ty::list(Ty::int()),
        &ctx
    ));
    // `unknown` element is determined → `list<unknown>` is disjoint from `list<int>`.
    let list_unknown = Ty::list(Ty::Unknown);
    assert!(definitely_disjoint(
        &list_unknown,
        &Ty::list(Ty::int()),
        &ctx
    ));
    // A not-yet-resolved generic element → not provably disjoint.
    assert!(!definitely_disjoint(
        &Ty::list(typevar(0, "T")),
        &Ty::list(Ty::int()),
        &ctx
    ));
}

#[test]
fn disjoint_distinct_classes_and_enums() {
    let ctx = Ctx::default();
    assert!(definitely_disjoint(&class("Dog"), &class("Cat"), &ctx));
    assert!(!definitely_disjoint(&class("Dog"), &class("Dog"), &ctx));
    assert!(definitely_disjoint(&class("Dog"), &Ty::int(), &ctx));
    assert!(definitely_disjoint(&enum_ty("Foo"), &enum_ty("Bar"), &ctx));
    assert!(!definitely_disjoint(&enum_ty("Foo"), &enum_ty("Foo"), &ctx));
}

#[test]
fn same_enum_variants_are_not_disjoint() {
    // `E.A` vs `E.B` share concrete enum `E`, so the result depends on `E`'s
    // equality (a custom `Equals` could make them equal) — decided at runtime,
    // never folded.
    let ctx = Ctx::default();
    assert!(!definitely_disjoint(
        &variant("Foo", "A"),
        &variant("Foo", "B"),
        &ctx
    ));
    assert!(!definitely_disjoint(
        &variant("Foo", "A"),
        &enum_ty("Foo"),
        &ctx
    ));
    // Variants of *different* enums are disjoint.
    assert!(definitely_disjoint(
        &variant("Foo", "A"),
        &variant("Bar", "X"),
        &ctx
    ));
}

#[test]
fn non_ground_types_are_never_disjoint() {
    let ctx = Ctx::default();
    let unknown = Ty::Unknown;
    assert!(!definitely_disjoint(&Ty::int(), &unknown, &ctx));
    assert!(!definitely_disjoint(&Ty::int(), &typevar(0, "T"), &ctx));
    assert!(!definitely_disjoint(&Ty::int(), &iface("Animal"), &ctx));
    // A concrete vs an interface it might implement: not provably disjoint.
    assert!(!definitely_disjoint(&class("Dog"), &iface("Animal"), &ctx));
}

#[test]
fn disjoint_unions_require_all_cross_pairs() {
    let ctx = Ctx::default();
    let int_or_string = union(vec![Ty::int(), Ty::string()]);
    assert!(definitely_disjoint(&int_or_string, &Ty::bool(), &ctx));
    assert!(!definitely_disjoint(&int_or_string, &Ty::int(), &ctx));
    assert!(definitely_disjoint(
        &int_or_string,
        &union(vec![Ty::bool(), bigint()]),
        &ctx
    ));
    assert!(!definitely_disjoint(
        &int_or_string,
        &union(vec![Ty::string(), Ty::bool()]),
        &ctx
    ));
}

#[test]
fn disjoint_null() {
    let ctx = Ctx::default();
    let null = Ty::Null;
    assert!(definitely_disjoint(&null, &Ty::int(), &ctx));
    assert!(!definitely_disjoint(&null, &null, &ctx));
}

// ── always-equal fold (`==` provably true) ───────────────────────────────--

fn lit_str(s: &str) -> Ty {
    Ty::Literal(Literal::String(s.to_string()), Freshness::Regular)
}
fn lit_bool(b: bool) -> Ty {
    Ty::Literal(Literal::Bool(b), Freshness::Regular)
}
fn lit_float(s: &str) -> Ty {
    Ty::Literal(Literal::Float(s.to_string()), Freshness::Regular)
}

#[test]
fn equal_same_primitive_literals_and_null() {
    let ctx = Ctx::default();
    let null = Ty::Null;
    assert!(definitely_equal(&lit_int(1), &lit_int(1), &ctx));
    assert!(definitely_equal(&lit_str("a"), &lit_str("a"), &ctx));
    assert!(definitely_equal(&lit_bool(true), &lit_bool(true), &ctx));
    assert!(definitely_equal(&null, &null, &ctx));
    // Different values of the same primitive are not always-equal.
    assert!(!definitely_equal(&lit_int(1), &lit_int(2), &ctx));
    assert!(!definitely_equal(&lit_bool(true), &lit_bool(false), &ctx));
}

#[test]
fn equal_requires_singleton_with_unoverridable_eq() {
    let ctx = Ctx::default();
    // Base primitives are not singletons — `int == int` is not always true.
    assert!(!definitely_equal(&Ty::int(), &Ty::int(), &ctx));
    // A literal vs its base is not always-equal (the base value may differ).
    assert!(!definitely_equal(&lit_int(1), &Ty::int(), &ctx));
    // Float literals are excluded (NaN-safety), even when identical.
    assert!(!definitely_equal(
        &lit_float("1.5"),
        &lit_float("1.5"),
        &ctx
    ));
    // Enum-variant singletons are excluded: a dynamic package could add an
    // `Equals` to the enum after compilation.
    assert!(!definitely_equal(
        &variant("Foo", "A"),
        &variant("Foo", "A"),
        &ctx
    ));
    // Class singletons (and distinct values generally) are not folded.
    assert!(!definitely_equal(&class("Dog"), &class("Dog"), &ctx));
}

// ── reflect.AnyClass ──────────────────────────────────────────────────────────

fn any_class() -> Ty {
    Ty::Interface(
        crate::test_roots::new(Name::new("reflect"), vec![], Name::new("AnyClass")),
        Box::new([]),
        Box::new([]),
    )
}

#[test]
fn any_class_membership_is_derived_for_classes_only() {
    let ctx = Ctx::default();
    let target = any_class();
    assert!(is_subtype(&class("Record"), &target, &ctx));
    assert!(!is_subtype(&Ty::int(), &target, &ctx));
    assert!(!is_subtype(&Ty::string(), &target, &ctx));
    assert!(!is_subtype(&Ty::List(Box::new(Ty::int())), &target, &ctx));
    assert!(!is_subtype(
        &Ty::Map {
            key: Box::new(Ty::string()),
            value: Box::new(Ty::int()),
        },
        &target,
        &ctx
    ));
}

#[test]
fn any_class_admits_every_reflection_kind_view() {
    // The kind views are ordinary classes with an ordinary field, so they
    // inhabit `AnyClass` like any other class — no carve-out.
    let ctx = Ctx::default();
    let target = any_class();
    for kind in crate::type_kind::TypeKind::ALL {
        let view = Ty::Class(
            kind.class_decl(crate::test_roots::root("reflect")),
            Box::new([]),
        );
        assert!(
            is_subtype(&view, &target, &ctx),
            "AnyClass rejected {kind:?}"
        );
    }
}

// ── BEP-062: reflect.AnyFunction ──────────────────────────────────────────────

/// `reflect.AnyFunction<...pins>` with the given associated-type pins. An empty
/// list models a pre-default-fill existential (lowering normally fills
/// `Returns`/`Throws` with `unknown`).
fn any_function(pins: Vec<(&str, Ty)>) -> Ty {
    Ty::Interface(
        crate::test_roots::new(Name::new("reflect"), vec![], Name::new("AnyFunction")),
        Box::new([]),
        pins.into_iter().map(|(n, t)| (Name::new(n), t)).collect(),
    )
}

fn simple_fn(ret: Ty, throws: Ty) -> Ty {
    Ty::Function {
        params: Box::new([FunctionParamTy::required(None, Ty::int())]),
        ret: Box::new(ret),
        throws: Box::new(throws),
    }
}

#[test]
fn every_function_implements_bare_any_function() {
    // BEP-062: conformance is compiler-derived with no impl in the context.
    // Both the default-filled existential (`Returns`/`Throws` pinned to
    // `unknown`) and a pin-free one accept any function shape.
    let ctx = Ctx::default();
    let never = Ty::Never;
    let filled = any_function(vec![("Returns", Ty::unknown()), ("Throws", Ty::unknown())]);
    assert!(is_subtype(
        &simple_fn(Ty::string(), never.clone()),
        &filled,
        &ctx
    ));
    assert!(is_subtype(
        &simple_fn(class("Doc"), class("HttpError")),
        &filled,
        &ctx
    ));
    assert!(is_subtype(
        &simple_fn(Ty::string(), never),
        &any_function(vec![]),
        &ctx
    ));
    // Non-function values do not conform through the derived rule; they fall
    // to the ordinary nominal fact, which this context does not claim.
    assert!(!is_subtype(&Ty::int(), &filled, &ctx));
    assert!(!is_subtype(&class("Doc"), &filled, &ctx));
}

#[test]
fn any_function_pins_check_the_functions_channels_covariantly() {
    let ctx = Ctx::default();
    let never = Ty::Never;
    let ret_pin = any_function(vec![
        ("Returns", union(vec![Ty::int(), Ty::string()])),
        ("Throws", Ty::unknown()),
    ]);
    // `int <: int | string` fits the `Returns` pin; `bool` does not.
    assert!(is_subtype(
        &simple_fn(Ty::int(), never.clone()),
        &ret_pin,
        &ctx
    ));
    assert!(!is_subtype(
        &simple_fn(Ty::bool(), never.clone()),
        &ret_pin,
        &ctx
    ));
    // A non-throwing function (`throws never`) fits every `Throws` pin; a
    // mismatched error class does not.
    let throws_pin = any_function(vec![
        ("Returns", Ty::unknown()),
        ("Throws", class("ToolError")),
    ]);
    assert!(is_subtype(&simple_fn(Ty::int(), never), &throws_pin, &ctx));
    assert!(is_subtype(
        &simple_fn(Ty::int(), class("ToolError")),
        &throws_pin,
        &ctx
    ));
    assert!(!is_subtype(
        &simple_fn(Ty::int(), class("IoError")),
        &throws_pin,
        &ctx
    ));
}

#[test]
fn any_function_existentials_are_covariant_in_their_pins() {
    // Unlike every other interface binding (invariant), `AnyFunction`'s pins
    // only describe outputs of the held function, so the existentials
    // themselves relate covariantly: `AnyFunction<Returns = int>` fits where
    // `AnyFunction<Returns = int | string>` is expected.
    let ctx = Ctx::default();
    let narrow = any_function(vec![("Returns", Ty::int()), ("Throws", Ty::Never)]);
    let wide = any_function(vec![
        ("Returns", union(vec![Ty::int(), Ty::string()])),
        ("Throws", class("ToolError")),
    ]);
    let bare = any_function(vec![("Returns", Ty::unknown()), ("Throws", Ty::unknown())]);
    assert!(is_subtype(&narrow, &wide, &ctx));
    assert!(is_subtype(&narrow, &bare, &ctx));
    assert!(is_subtype(&wide, &bare, &ctx));
    assert!(!is_subtype(&wide, &narrow, &ctx));
    assert!(!is_subtype(&bare, &narrow, &ctx));
    // The carve-out is AnyFunction-specific: an unrelated same-shape interface
    // still goes through the invariant `interface_requires` fact, which this
    // context does not claim.
    let other = Ty::Interface(
        qtn("Callable"),
        Box::new([]),
        Box::new([(Name::new("Returns"), Ty::int())]),
    );
    assert!(!is_subtype(&other, &any_function(vec![]), &ctx));
}

// ── head-category refutation ─────────────────────────────────────────────--

/// `type Json = null | bool | int | float | string | Json[] | map<string, Json>`
/// registered under the given name: the recursive alias whose canonical form
/// is expensive to build.
fn json_alias(ctx: &mut Ctx, name: &str) {
    ctx.aliases.insert(
        qtn(name),
        union(vec![
            Ty::null(),
            Ty::bool(),
            Ty::int(),
            Ty::float(),
            Ty::string(),
            list(alias(name)),
            map_ty(Ty::string(), alias(name)),
        ]),
    );
}

/// One type of every `Ty` variant, plus the facts that make the context-driven
/// rules fire: `Box` and `int` implement `Displayable`, `T: Displayable`,
/// `(Box as Displayable).Item` reduces to `int`, and `Json` is recursive.
fn kind_corpus() -> (Ctx, Vec<Ty>) {
    let mut ctx = Ctx::default();
    json_alias(&mut ctx, "Json");
    ctx.enums
        .insert(qtn("Side"), vec![Name::new("L"), Name::new("R")]);
    ctx.impls.push((qtn("Box"), qtn("Displayable")));
    ctx.prim_impls.push(("int", qtn("Displayable")));
    ctx.var_bounds
        .insert(param(0, "T"), vec![iface("Displayable")]);
    ctx.projections.push((
        class("Box"),
        qtn("Displayable"),
        Name::new("Item"),
        Ty::int(),
    ));
    let corpus = vec![
        Ty::int(),
        bigint(),
        Ty::float(),
        Ty::string(),
        Ty::bool(),
        Ty::null(),
        Ty::Uint8Array,
        Ty::Type,
        Ty::Resource,
        Ty::PromptAst,
        lit_int(1),
        lit_float("1.5"),
        lit_str("user"),
        lit_bool(true),
        class("Box"),
        class1("Gen", Ty::int()),
        enum_ty("Side"),
        variant("Side", "L"),
        list(Ty::int()),
        list(alias("Json")),
        map_ty(Ty::string(), alias("Json")),
        map_ty(Ty::string(), Ty::int()),
        Ty::Function {
            params: Box::new([FunctionParamTy::required(None, Ty::int())]),
            ret: Box::new(Ty::bool()),
            throws: Box::new(Ty::Never),
        },
        Ty::Future(Box::new(Ty::int()), Box::new(Ty::Never)),
        union(vec![Ty::int(), Ty::string()]),
        Ty::optional(Ty::string()),
        alias("Json"),
        iface("Displayable"),
        typevar(0, "T"),
        projection(class("Box"), "Displayable", "Item"),
        Ty::Unknown,
        Ty::Never,
        Ty::Error,
    ];
    (ctx, corpus)
}

/// The head-category refutation is only a shortcut: over every pair of
/// variants, `is_subtype` and `equivalent` give the verdict the canonical
/// relation gives.
#[test]
fn subtype_and_equivalence_agree_with_the_canonical_relation_for_every_kind_pair() {
    let (ctx, corpus) = kind_corpus();
    for sub in &corpus {
        for sup in &corpus {
            let canonical_sub = NormalTy::canonical(sub, &ctx);
            let canonical_sup = NormalTy::canonical(sup, &ctx);
            assert_eq!(
                ctx.is_subtype(sub, sup),
                canonical_sub.is_subtype_of(&canonical_sup, &ctx, &mut HashSet::new()),
                "subtype verdict diverged for {sub:?} <: {sup:?}"
            );
            assert_eq!(
                ctx.equivalent(sub, sup),
                canonical_sub == canonical_sup,
                "equivalence verdict diverged for {sub:?} == {sup:?}"
            );
        }
    }
}

/// Pairs whose top-level kinds no rule relates, the ones a runtime `match` on
/// a `json` value asks about for every node: none of them may canonicalize
/// (and so expand) the recursive alias.
fn cross_category_pairs() -> Vec<(Ty, Ty)> {
    let json_map = map_ty(Ty::string(), alias("Json"));
    let json_list = list(alias("Json"));
    vec![
        (lit_str("user"), json_map.clone()),
        (lit_str("user"), json_list.clone()),
        (json_list.clone(), json_map.clone()),
        (json_map.clone(), json_list.clone()),
        (Ty::int(), json_map.clone()),
        (lit_int(1), Ty::float()),
        (Ty::null(), json_list),
        (class("Box"), json_map.clone()),
        (enum_ty("Side"), json_map),
    ]
}

#[test]
fn cross_category_pairs_are_refuted_without_canonicalizing() {
    let mut ctx = Ctx::default();
    json_alias(&mut ctx, "Json");
    for (sub, sup) in cross_category_pairs() {
        assert!(!ctx.is_subtype(&sub, &sup), "{sub:?} <: {sup:?}");
        assert!(!ctx.equivalent(&sub, &sup), "{sub:?} == {sup:?}");
        assert_eq!(
            ctx.alias_lookups.get(),
            0,
            "{sub:?} vs {sup:?} canonicalized an alias"
        );
    }
}

/// Kinds a canonical form can rewrite, or that a context-driven rule relates
/// across kinds, are never refuted by their head alone.
#[test]
fn rewritable_and_context_driven_kinds_are_not_refuted() {
    let (ctx, _) = kind_corpus();
    let json_map = map_ty(Ty::string(), alias("Json"));
    assert!(ctx.is_subtype(&lit_str("user"), &alias("Json")));
    assert!(ctx.is_subtype(&json_map, &alias("Json")));
    assert!(ctx.is_subtype(&Ty::int(), &iface("Displayable")));
    assert!(ctx.is_subtype(&class("Box"), &iface("Displayable")));
    assert!(ctx.is_subtype(&typevar(0, "T"), &iface("Displayable")));
    assert!(ctx.is_subtype(&projection(class("Box"), "Displayable", "Item"), &Ty::int()));
    assert!(ctx.is_subtype(&Ty::Never, &json_map));
    assert!(ctx.is_subtype(&json_map, &Ty::Unknown));
    assert!(ctx.is_subtype(&Ty::Error, &json_map));
    assert!(ctx.is_subtype(&lit_str("user"), &Ty::optional(Ty::string())));
}

// ── interned entry (S4b) ───────────────────────────────────────────────────

mod interned_entry {
    use super::*;
    use crate::interned;

    fn it(ty: &Ty) -> interned::ClosedTy {
        interned::ClosedTy::try_from(interned::Ty::from_plain(ty))
            .expect("plain input carries no variables")
    }

    /// Every verdict must agree between the plain entry and the interned
    /// entry - `from_interned` is an ingestion path, not a second algebra.
    #[test]
    fn subtype_and_equivalence_verdicts_match_the_plain_entry() {
        let mut ctx = Ctx::default();
        ctx.enums
            .insert(qtn("Side"), vec![Name::new("L"), Name::new("R")]);
        ctx.aliases
            .insert(qtn("Loop"), Ty::List(Box::new(Ty::TypeAlias(qtn("Loop")))));

        let pairs = [
            (lit_int(1), Ty::int()),
            (Ty::int(), lit_int(1)),
            (Ty::int(), union(vec![Ty::int(), Ty::string()])),
            (union(vec![Ty::int(), Ty::string()]), Ty::int()),
            (
                Ty::List(Box::new(lit_int(1))),
                Ty::List(Box::new(Ty::int())),
            ),
            (Ty::Never, class("Box")),
            (class("Box"), Ty::Unknown),
            (variant("Side", "L"), enum_ty("Side")),
            (enum_ty("Side"), variant("Side", "L")),
            (
                union(vec![variant("Side", "L"), variant("Side", "R")]),
                enum_ty("Side"),
            ),
            (
                Ty::TypeAlias(qtn("Loop")),
                Ty::List(Box::new(Ty::TypeAlias(qtn("Loop")))),
            ),
            (
                class1("Box", Ty::int()),
                class1("Box", union(vec![Ty::int(), Ty::string()])),
            ),
        ];
        for (sub, sup) in &pairs {
            assert_eq!(
                is_subtype_interned(&it(sub), &it(sup), &ctx),
                ctx.is_subtype(sub, sup),
                "subtype verdict diverged for {sub:?} <: {sup:?}"
            );
            assert_eq!(
                equivalent_interned(&it(sub), &it(sup), &ctx),
                ctx.equivalent(sub, sup),
                "equivalence verdict diverged for {sub:?} == {sup:?}"
            );
        }
        // ACI equivalence through the interned entry.
        assert!(equivalent_interned(
            &it(&union(vec![Ty::int(), Ty::string()])),
            &it(&union(vec![Ty::string(), Ty::int()])),
            &ctx,
        ));
    }

    /// The interned entries give the canonical verdict for every kind pair too.
    #[test]
    fn interned_verdicts_agree_with_the_canonical_relation_for_every_kind_pair() {
        let (ctx, corpus) = kind_corpus();
        let corpus: Vec<_> = corpus.iter().map(it).collect();
        let cache = InternedCanonicalCache::default();
        for sub in &corpus {
            for sup in &corpus {
                let canonical_sub = NormalTy::canonical_interned(sub, &ctx);
                let canonical_sup = NormalTy::canonical_interned(sup, &ctx);
                let subtype =
                    canonical_sub.is_subtype_of(&canonical_sup, &ctx, &mut HashSet::new());
                let equivalent = canonical_sub == canonical_sup;
                assert_eq!(
                    is_subtype_interned(sub, sup, &ctx),
                    subtype,
                    "{sub:?} <: {sup:?}"
                );
                assert_eq!(
                    cache.is_subtype(sub, sup, &ctx),
                    subtype,
                    "{sub:?} <: {sup:?}"
                );
                assert_eq!(
                    equivalent_interned(sub, sup, &ctx),
                    equivalent,
                    "{sub:?} == {sup:?}"
                );
                assert_eq!(
                    cache.equivalent(sub, sup, &ctx),
                    equivalent,
                    "{sub:?} == {sup:?}"
                );
            }
        }
    }

    #[test]
    fn interned_cross_category_pairs_are_refuted_without_canonicalizing() {
        let mut ctx = Ctx::default();
        json_alias(&mut ctx, "Json");
        let cache = InternedCanonicalCache::default();
        for (sub, sup) in cross_category_pairs() {
            let (sub, sup) = (it(&sub), it(&sup));
            assert!(!is_subtype_interned(&sub, &sup, &ctx), "{sub:?} <: {sup:?}");
            assert!(!equivalent_interned(&sub, &sup, &ctx), "{sub:?} == {sup:?}");
            assert!(!cache.is_subtype(&sub, &sup, &ctx), "{sub:?} <: {sup:?}");
            assert!(!cache.equivalent(&sub, &sup, &ctx), "{sub:?} == {sup:?}");
            assert_eq!(
                ctx.alias_lookups.get(),
                0,
                "{sub:?} vs {sup:?} canonicalized an alias"
            );
        }
    }

    #[test]
    fn canonical_cache_matches_reject_free_canonical_relations() {
        let mut ctx = Ctx::default();
        ctx.enums
            .insert(qtn("Side"), vec![Name::new("L"), Name::new("R")]);
        ctx.requires.push((qtn("Readable"), qtn("Displayable")));
        int_list_alias(&mut ctx, "JsonA");
        int_list_alias(&mut ctx, "JsonB");

        let pairs = [
            (alias("JsonA"), alias("JsonB")),
            (alias("JsonA"), Ty::int()),
            (lit_int(1), Ty::int()),
            (Ty::int(), union(vec![Ty::int(), Ty::string()])),
            (
                union(vec![variant("Side", "L"), variant("Side", "R")]),
                enum_ty("Side"),
            ),
            (class("Left"), class("Right")),
            // Distinct interface heads cannot be rejected: the context makes
            // this pair a valid subtype through `requires`.
            (iface("Readable"), iface("Displayable")),
            (iface("Displayable"), iface("Readable")),
        ];
        let pairs = pairs.map(|(a, b)| (it(&a), it(&b)));
        let cache = InternedCanonicalCache::default();

        // Run twice: the first pass populates canonical forms and the second
        // proves that the warm path returns the same relation verdicts. The
        // oracle deliberately bypasses the interned-entry fast rejection.
        for _ in 0..2 {
            for (a, b) in &pairs {
                let canonical_a = NormalTy::canonical_interned(a, &ctx);
                let canonical_b = NormalTy::canonical_interned(b, &ctx);
                assert_eq!(
                    cache.equivalent(a, b, &ctx),
                    canonical_a == canonical_b,
                    "cached equivalence diverged for {a:?} == {b:?}"
                );
                assert_eq!(
                    cache.is_subtype(a, b, &ctx),
                    canonical_a.is_subtype_of(&canonical_b, &ctx, &mut HashSet::new()),
                    "cached subtyping diverged for {a:?} <: {b:?}"
                );
            }
        }
    }

    #[test]
    fn cached_normalization_expands_nested_aliases_and_reuses_the_result() {
        let mut ctx = Ctx::default();
        ctx.aliases
            .insert(qtn("MaybeInt"), union(vec![Ty::int(), Ty::null()]));
        ctx.aliases
            .insert(qtn("Nested"), union(vec![alias("MaybeInt"), Ty::null()]));
        json_alias(&mut ctx, "Json");
        let cache = InternedCanonicalCache::default();
        for input in [
            alias("Nested"),
            union(vec![alias("Nested"), Ty::null()]),
            alias("Json"),
        ] {
            let input = it(&input);
            let expected = normalize_interned(&input, &ctx);
            let actual = cache.normalize(&input, &ctx);
            assert_eq!(actual, expected);
            if input == it(&alias("Json")) {
                assert!(
                    matches!(actual.kind(), interned::InferTy::Union(_)),
                    "recursive root must unfold"
                );
            } else {
                assert_eq!(actual, it(&union(vec![Ty::int(), Ty::null()])));
            }
            let lookups = ctx.alias_lookups.get();
            assert_eq!(cache.normalize(&input, &ctx), actual);
            assert_eq!(
                ctx.alias_lookups.get(),
                lookups,
                "warm normalization re-expanded aliases"
            );
        }
    }

    #[test]
    fn resolved_cache_keeps_both_forms_lazy_in_either_access_order() {
        let mut ctx = Ctx::default();
        ctx.aliases.insert(qtn("MaybeInt"), Ty::optional(Ty::int()));
        json_alias(&mut ctx, "Json");
        for input in [it(&alias("MaybeInt")), it(&alias("Json"))] {
            let expected_canonical = NormalTy::canonical_interned(&input, &ctx);
            let expected_normalized = normalize_interned(&input, &ctx);
            for normalized_first in [false, true] {
                let cache = InternedCanonicalCache::default();
                if normalized_first {
                    assert_eq!(cache.normalize(&input, &ctx), expected_normalized);
                    assert!(cache.get_canonical(&input).is_none());
                } else {
                    assert_eq!(cache.canonical(&input, &ctx), expected_canonical);
                    assert!(cache.get_normalized(&input).is_none());
                }

                assert_eq!(cache.canonical(&input, &ctx), expected_canonical);
                assert_eq!(cache.normalize(&input, &ctx), expected_normalized);

                let lookups = ctx.alias_lookups.get();
                assert_eq!(cache.canonical(&input, &ctx), expected_canonical);
                assert_eq!(cache.normalize(&input, &ctx), expected_normalized);
                assert_eq!(
                    ctx.alias_lookups.get(),
                    lookups,
                    "warm reads recomputed a form"
                );
            }
        }
    }

    /// The plain entry gets the same spec rule (TYPE_SYSTEM.md:
    /// `(true | false) == bool`); the collapse lives in the shared algebra,
    /// not in an engine.
    #[test]
    fn complete_bool_literal_set_is_bool_in_the_plain_entry_too() {
        let ctx = Ctx::default();
        let lit_bool = |b: bool| Ty::Literal(Literal::Bool(b), Freshness::Regular);
        assert!(ctx.equivalent(&union(vec![lit_bool(true), lit_bool(false)]), &Ty::bool()));
        assert!(!ctx.equivalent(&lit_bool(true), &Ty::bool()));
    }

    #[test]
    fn canonical_union_joins_and_collapses() {
        let ctx = Ctx::default();
        let t = |b: bool| it(&Ty::Literal(Literal::Bool(b), Freshness::Regular));
        // The bool-join fixture's core: true | false collapses to bool.
        let joined = canonical_union_interned(&[t(true), t(false)], &ctx);
        assert!(joined == it(&Ty::bool()));
        // Absorption: 1 | int collapses to int.
        let absorbed = canonical_union_interned(&[it(&lit_int(1)), it(&Ty::int())], &ctx);
        assert!(absorbed == it(&Ty::int()));
        // Join identity: the empty union is never.
        let empty = canonical_union_interned(&[], &ctx);
        assert!(empty == it(&Ty::Never));
        // Reordered spellings canonicalize identically.
        let ab = canonical_union_interned(&[it(&Ty::int()), it(&Ty::string())], &ctx);
        let ba = canonical_union_interned(&[it(&Ty::string()), it(&Ty::int())], &ctx);
        assert!(ab == ba);
    }

    #[test]
    fn normalize_interned_produces_canonical_interned_types() {
        let ctx = Ctx::default();
        let messy = it(&union(vec![lit_int(1), Ty::int(), Ty::int()]));
        assert!(normalize_interned(&messy, &ctx) == it(&Ty::int()));
    }
}

#[test]
fn self_referential_bound_subtyping_terminates() {
    // B-1091 regression: `T extends Foo<T | int>` - the bound mentions its
    // own variable, so the TypeVar subtype arm re-canonicalizes the bound
    // while proving through it. Before `canonical_with` (assumption
    // threading), that re-entry restarted the co-inductive set and the
    // chain `canonical -> absorb_subtypes -> is_subtype(T, int) ->
    // canonical(bound) -> ...` recursed to a stack overflow. These three
    // calls TERMINATING is the test; the verdicts pin the co-inductive
    // semantics.
    let mut ctx = Ctx::default();
    let foo = crate::test_roots::local(Name::new("Foo"));
    let bound = Ty::Interface(
        foo,
        Box::new([Ty::union(vec![Ty::type_var("T"), Ty::int()])]),
        Box::new([]),
    );
    ctx.var_bounds
        .insert(ParamTy::new(0, Name::new("T")), vec![bound.clone()]);

    // Proves through the carried bound (reflexive at the bound itself).
    assert!(is_subtype(&Ty::type_var("T"), &bound, &ctx));
    // The bound does not place `T` inside `int`.
    assert!(!is_subtype(&Ty::type_var("T"), &Ty::int(), &ctx));
    // Canonicalizing the bound itself terminates.
    let _ = normalize(&bound, &ctx);
}

// ── review regressions: renderer totality, unguarded members, qualifiers ──--
//
// Reproducers from the pre-merge adversarial review: each hung, panicked, or
// over-equated before the corresponding fix.
#[test]
fn nested_union_member_recursion_renders_totally() {
    // type A = string | (A | int)[]
    let mut ctx = Ctx::default();
    ctx.aliases.insert(
        qtn("A"),
        union(vec![Ty::string(), list(union(vec![alias("A"), Ty::int()]))]),
    );
    let n = ctx.normalize(&alias("A"));
    assert!(equivalent(&alias("A"), &n, &ctx));
    assert_eq!(ctx.normalize(&n), n, "idempotent");
    assert!(!equivalent(&alias("A"), &Ty::int(), &ctx));
}

#[test]
fn unguarded_mu_member_is_not_vacuously_absorbing() {
    // type A = A | A[]  (== mu X. X[])
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![alias("A"), list(alias("A"))]));
    // string | A must NOT be equivalent to A.
    assert!(
        !equivalent(&union(vec![Ty::string(), alias("A")]), &alias("A"), &ctx),
        "string was unsoundly absorbed into the non-contractive mu"
    );
}

#[test]
fn projection_qualifier_on_cycle_terminates() {
    // type A = I<A> | (int as I<A>).M | J
    // The standalone `I<A>` member state and the projection's qualifier state
    // are bisimilar, so minimization merges them; materializing the interface
    // member then places the recursion cut at the qualifier position.
    let mut ctx = Ctx::default();
    let i_of_a = Ty::Interface(qtn("I"), Box::new([alias("A")]), Box::new([]));
    ctx.aliases.insert(
        qtn("A"),
        union(vec![
            i_of_a,
            Ty::AssociatedTypeProjection {
                base: Box::new(Ty::int()),
                interface: Box::new(Interface::new(
                    qtn("I"),
                    Box::new([alias("A")]),
                    Box::new([]),
                )),
                member: Name::new("M"),
            },
            iface("J"),
        ]),
    );
    let n = ctx.normalize(&alias("A"));
    assert!(equivalent(&alias("A"), &n, &ctx));
}

#[test]
fn map_value_union_recursion_renders_totally() {
    // type J = int | map<string, J | null>
    let mut ctx = Ctx::default();
    ctx.aliases.insert(
        qtn("J"),
        union(vec![
            Ty::int(),
            map_ty(Ty::string(), union(vec![alias("J"), Ty::null()])),
        ]),
    );
    let n = ctx.normalize(&alias("J"));
    assert!(equivalent(&alias("J"), &n, &ctx));
    assert_eq!(ctx.normalize(&n), n, "idempotent");
    assert!(!equivalent(&alias("J"), &Ty::int(), &ctx));
}

// ── review regressions: unguarded members, disjointness, rendering ───────--

#[test]
fn unguarded_mu_member_does_not_absorb_siblings() {
    // `type A = A | A[]` is non-contractive until ε-closure; before the fix the
    // bottom-up absorption's assumption probe proved `string <: A` vacuously
    // (a self-supporting derivation that never crosses a constructor) and
    // silently dropped the sibling.
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![alias("A"), list(alias("A"))]));
    let u = union(vec![Ty::string(), alias("A")]);
    assert!(is_subtype(&Ty::string(), &u, &ctx));
    assert!(!equivalent(&u, &alias("A"), &ctx));
    assert!(equivalent(
        &u,
        &union(vec![Ty::string(), list(alias("A"))]),
        &ctx
    ));
}

#[test]
fn overlapping_recursive_types_are_not_disjoint() {
    // `A[] ⊆ A` for `type A = int | A[]`: claiming disjointness would let `==`
    // constant-fold to `false` between operands that can hold the same value.
    // (The μ-unfold arms of `is_disjoint_from` produce non-canonical spellings,
    // so structural `!=` on invariant args must not fire across a μ.)
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    assert!(is_subtype(&list(alias("A")), &alias("A"), &ctx));
    assert!(!ctx.definitely_disjoint(&alias("A"), &list(alias("A"))));
    let d = union(vec![Ty::bool(), list(alias("A"))]);
    assert!(!ctx.definitely_disjoint(&alias("A"), &d));
    assert_eq!(ctx.constant_equality(&alias("A"), &d), None);
}

#[test]
fn unguarded_mu_disjointness_terminates_conservatively() {
    // The read-back bail keeps the pre-automaton spelling, whose μ spine can be
    // unguarded (`type A = A | A[]`); unfolding it re-injects the μ into its
    // own union spine forever, so the guard must answer first.
    let unguarded: NormalTy = NormalTy::Mu {
        binder: MuDisplay {
            name: None,
            rendered: Box::new(Ty::Never),
        },
        body: Box::new(NormalTy::Union(vec![
            NormalTy::RecVar(0),
            NormalTy::List(Box::new(NormalTy::RecVar(0))),
        ])),
    };
    assert!(!unguarded.is_disjoint_from(&NormalTy::String));
    assert!(!NormalTy::String.is_disjoint_from(&unguarded));
}

#[test]
fn union_nested_recursion_renders_via_subset_cover() {
    // `type A = int | (A | null)[]` — the recursion variable sits inside a
    // nested union under the list, so ε-closure splices the named union through
    // and the surviving cycle is nameless. The renderer must cut it with the
    // subset cover (`A | null`), not panic or loop.
    let mut ctx = Ctx::default();
    let null = || Ty::Null;
    ctx.aliases.insert(
        qtn("A"),
        union(vec![Ty::int(), list(union(vec![alias("A"), null()]))]),
    );
    let a = alias("A");
    assert!(equivalent(&a, &a, &ctx));
    let rendered = ctx.normalize(&a);
    assert!(equivalent(&a, &rendered, &ctx));
    assert_eq!(ctx.normalize(&rendered), rendered, "idempotent");
}

#[test]
fn single_variant_enum_union_is_idempotent() {
    // Collapsing a one-variant enum would split one value set into two
    // canonical spellings (the union spelling collapses, the bare variant
    // cannot); the collapse now requires at least two variants.
    let mut ctx = Ctx::default();
    ctx.enums.insert(qtn("E"), vec![Name::new("A")]);
    let v = variant("E", "A");
    let vv = union(vec![v.clone(), v.clone()]);
    assert!(equivalent(&vv, &v, &ctx));
    assert!(is_subtype(&vv, &v, &ctx));
    assert!(is_subtype(&v, &vv, &ctx));
    // The two-variant collapse is unaffected.
    ctx.enums
        .insert(qtn("F"), vec![Name::new("X"), Name::new("Y")]);
    assert!(equivalent(
        &union(vec![variant("F", "X"), variant("F", "Y")]),
        &enum_ty("F"),
        &ctx
    ));
}

// ── heads carrying a lifetime ──────────────────────────────────────────────

mod branded_head {
    use super::*;

    /// The shape of the runtime's head once it is branded by the heap epoch it
    /// was read in: an identity plus a lifetime, nothing `'static` about it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    struct Branded<'p>(u32, std::marker::PhantomData<&'p u8>);

    fn brand<'p>(_epoch: &'p u8, id: u32) -> Branded<'p> {
        Branded(id, std::marker::PhantomData)
    }

    /// One recursive alias, `Tree = int | Box<Tree>`, so canonicalization has
    /// to run the μ-automaton: the one place the algebra used to ask for a
    /// `'static` head.
    struct TreeCtx<'p> {
        tree: Branded<'p>,
        boxed: Branded<'p>,
    }

    impl<'p> TypeContext<Branded<'p>> for TreeCtx<'p> {
        fn well_known(&self, _head: WellKnownHead) -> Option<Branded<'p>> {
            None
        }

        fn alias_def(&self, name: &Branded<'p>) -> Option<Ty<Branded<'p>>> {
            (*name == self.tree).then(|| {
                Ty::Union(Box::new([
                    Ty::Int,
                    Ty::Class(self.boxed, Box::new([Ty::TypeAlias(self.tree)])),
                ]))
            })
        }

        fn implements_interface(
            &self,
            _concrete: &Ty<Branded<'p>>,
            _interface: &Interface<Branded<'p>>,
        ) -> bool {
            false
        }

        fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface<Branded<'p>>> {
            Vec::new()
        }

        fn interface_requires(
            &self,
            _sub: &Interface<Branded<'p>>,
            _sup: &Interface<Branded<'p>>,
        ) -> bool {
            false
        }

        fn enum_variants(&self, _name: &Branded<'p>) -> Option<Vec<Name>> {
            None
        }

        fn associated_type_bound(
            &self,
            _interface: &Interface<Branded<'p>>,
            _assoc: Name,
        ) -> Vec<Interface<Branded<'p>>> {
            Vec::new()
        }

        fn project(
            &self,
            _base: &Ty<Branded<'p>>,
            _interface: &Interface<Branded<'p>>,
            _member: &Name,
            _fuel: u32,
        ) -> ProjectionStep<Branded<'p>> {
            ProjectionStep::Opaque
        }
    }

    #[test]
    fn recursive_alias_canonicalizes_over_a_head_carrying_a_lifetime() {
        // A real, non-`'static` lifetime: every head borrows `epoch`.
        let epoch = 0u8;
        let ctx = TreeCtx {
            tree: brand(&epoch, 1),
            boxed: brand(&epoch, 2),
        };
        let alias = Ty::TypeAlias(ctx.tree);

        assert!(equivalent(&alias, &alias, &ctx));
        assert!(is_subtype(&Ty::Int, &alias, &ctx));
        assert!(!equivalent(&alias, &Ty::Int, &ctx));
        // The alias and its one-step unfolding denote the same type.
        let unfolded = Ty::Union(Box::new([
            Ty::Int,
            Ty::Class(ctx.boxed, Box::new([alias.clone()])),
        ]));
        assert!(equivalent(&alias, &unfolded, &ctx));
    }
}

#[test]
fn tuples_are_invariant_elementwise() {
    let ctx = Ctx::default();
    let tuple = |elements: Vec<Ty>| Ty::Tuple(elements.into());
    let narrow = tuple(vec![Ty::int(), Ty::string()]);
    let wide = tuple(vec![Ty::optional(Ty::int()), Ty::string()]);
    assert!(!is_subtype(&narrow, &wide, &ctx));
    assert!(!is_subtype(&wide, &narrow, &ctx));
    let literal = tuple(vec![lit_int(1), Ty::string()]);
    assert!(!is_subtype(&literal, &narrow, &ctx));
    let spelled = tuple(vec![union(vec![lit_int(5), Ty::int()]), Ty::string()]);
    assert!(equivalent(&spelled, &narrow, &ctx));
    assert!(is_subtype(&spelled, &narrow, &ctx));
    assert!(is_subtype(
        &narrow,
        &union(vec![narrow.clone(), Ty::int()]),
        &ctx
    ));
    assert!(!is_subtype(
        &narrow,
        &union(vec![wide.clone(), Ty::int()]),
        &ctx
    ));
}

#[test]
fn distinct_tuple_arms_do_not_absorb() {
    let ctx = Ctx::default();
    let tuple = |elements: Vec<Ty>| Ty::Tuple(elements.into());
    let narrow = tuple(vec![Ty::int()]);
    let wide = tuple(vec![Ty::optional(Ty::int())]);
    let both = union(vec![narrow.clone(), wide.clone()]);
    match normalize(&both, &ctx) {
        Ty::Union(members) => assert_eq!(members.len(), 2, "{members:?}"),
        other => panic!("`(int,) | (int?,)` collapsed to {other:?}"),
    }
    assert!(!equivalent(&both, &wide, &ctx));
    assert!(!equivalent(&both, &narrow, &ctx));
    let spelled = tuple(vec![union(vec![lit_int(5), Ty::int()])]);
    assert!(equivalent(
        &union(vec![narrow.clone(), spelled]),
        &narrow,
        &ctx
    ));
}

#[test]
fn products_of_unions_and_unions_of_products_are_unrelated() {
    let ctx = Ctx::default();
    let tuple = |elements: Vec<Ty>| Ty::Tuple(elements.into());
    let product = tuple(vec![union(vec![Ty::int(), Ty::string()]), Ty::bool()]);
    let distributed = union(vec![
        tuple(vec![Ty::int(), Ty::bool()]),
        tuple(vec![Ty::string(), Ty::bool()]),
    ]);
    assert!(!is_subtype(&product, &distributed, &ctx));
    assert!(!is_subtype(&distributed, &product, &ctx));
    assert!(!equivalent(&product, &distributed, &ctx));
    assert!(!is_subtype(
        &class1("Box", product.clone()),
        &class1("Box", distributed.clone()),
        &ctx
    ));
    let correlated = union(vec![
        tuple(vec![Ty::int(), Ty::string()]),
        tuple(vec![Ty::string(), Ty::int()]),
    ]);
    let joined = tuple(vec![
        union(vec![Ty::int(), Ty::string()]),
        union(vec![Ty::int(), Ty::string()]),
    ]);
    assert!(!is_subtype(&correlated, &joined, &ctx));
    assert!(!is_subtype(&joined, &correlated, &ctx));
    let nested = tuple(vec![
        tuple(vec![union(vec![Ty::int(), Ty::string()])]),
        Ty::bool(),
    ]);
    let nested_distributed = union(vec![
        tuple(vec![tuple(vec![Ty::int()]), Ty::bool()]),
        tuple(vec![tuple(vec![Ty::string()]), Ty::bool()]),
    ]);
    assert!(!is_subtype(&nested, &nested_distributed, &ctx));
    assert!(!is_subtype(&nested_distributed, &nested, &ctx));
    assert!(!is_subtype(&Ty::int(), &tuple(vec![Ty::int()]), &ctx));
}

#[test]
fn opaque_generic_alias_carrying_rec_var_normalizes_and_renders_without_panicking() {
    // `type Id<T> = T; type A = int | Id^257<A>[]` — the 257th nested `Id`
    // exhausts `PROJECTION_REDUCTION_FUEL` (256) and stays as
    // `NormalTy::OpaqueGenericAlias(Id, [RecVar(0)])`. Keeping its args as
    // graph children in `mu.rs` preserves the binder edge so read-back and
    // rendering fold `RecVar(0)` back to `A` instead of panicking in `into_ty`.
    let mut ctx = Ctx::default();
    let t = param(0, "T");
    ctx.generic_aliases
        .insert(qtn("Id"), (vec![t.clone()], Ty::TypeVar(t)));

    let mut deep_id = alias("A");
    for _ in 0..=PROJECTION_REDUCTION_FUEL {
        deep_id = Ty::GenericTypeAlias(qtn("Id"), Box::new([deep_id]));
    }
    ctx.aliases
        .insert(qtn("A"), union(vec![Ty::int(), list(deep_id)]));

    let a = alias("A");
    let rendered = ctx.normalize(&a);
    assert!(equivalent(&a, &a, &ctx));
    assert_eq!(
        rendered,
        union(vec![
            Ty::int(),
            list(Ty::GenericTypeAlias(qtn("Id"), Box::new([alias("A")]))),
        ])
    );

    // Also cover an unresolved (unknown) generic alias directly holding a
    // recursive alias: `type B = int | UnknownGeneric<B>[]`.
    ctx.aliases.insert(
        qtn("B"),
        union(vec![
            Ty::int(),
            list(Ty::GenericTypeAlias(
                qtn("UnknownGeneric"),
                Box::new([alias("B")]),
            )),
        ]),
    );
    let b = alias("B");
    let rendered_b = ctx.normalize(&b);
    assert!(equivalent(&b, &rendered_b, &ctx));
    assert_eq!(
        rendered_b,
        union(vec![
            Ty::int(),
            list(Ty::GenericTypeAlias(
                qtn("UnknownGeneric"),
                Box::new([alias("B")]),
            )),
        ])
    );
}

// ── the order a context writes heads in ─────────────────────────────────────

#[test]
fn a_context_s_head_order_is_the_order_normalize_writes_unions_in() {
    let own = Ctx::default();
    let reversed = Ctx {
        writes_heads_reversed: true,
        ..Ctx::default()
    };
    let written = union(vec![class("B"), Ty::String, class("A"), list(class("C"))]);

    // A member without a head keeps its place among the shapes; heads follow
    // the context.
    assert_eq!(
        own.normalize(&written),
        union(vec![Ty::String, class("A"), class("B"), list(class("C"))])
    );
    assert_eq!(
        reversed.normalize(&written),
        union(vec![Ty::String, class("B"), class("A"), list(class("C"))])
    );

    // Inside another type too, and a head's arguments are compared in it.
    let nested = list(union(vec![
        class1("Box", class("A")),
        class1("Box", class("B")),
    ]));
    assert_eq!(
        reversed.normalize(&nested),
        list(union(vec![
            class1("Box", class("B")),
            class1("Box", class("A")),
        ]))
    );

    // The order changes what is written and no judgment.
    assert!(reversed.equivalent(&written, &own.normalize(&written)));
    assert!(reversed.is_subtype(&class("A"), &written));
}

#[test]
fn an_unresolved_generic_alias_is_written_in_the_context_s_head_order() {
    let reversed = Ctx {
        writes_heads_reversed: true,
        ..Ctx::default()
    };
    let unknown = |name: &str, arg: Ty| Ty::GenericTypeAlias(qtn(name), Box::new([arg]));
    // By its head, then its arguments, and inside its arguments too.
    let a_or_b = || union(vec![class("A"), class("B")]);
    let b_or_a = || union(vec![class("B"), class("A")]);
    assert_eq!(
        reversed.normalize(&union(vec![
            unknown("F", class("A")),
            unknown("F", class("B")),
            unknown("G", a_or_b()),
        ])),
        union(vec![
            unknown("G", b_or_a()),
            unknown("F", class("B")),
            unknown("F", class("A")),
        ])
    );
}

#[test]
fn a_recursive_alias_is_rendered_in_the_context_s_head_order() {
    let aliases = || {
        let mut ctx = Ctx::default();
        ctx.aliases.insert(
            qtn("Tree"),
            union(vec![class("B"), class("A"), list(alias("Tree"))]),
        );
        ctx
    };
    let own = aliases();
    let reversed = Ctx {
        writes_heads_reversed: true,
        ..aliases()
    };
    assert_eq!(
        own.normalize(&alias("Tree")),
        union(vec![class("A"), class("B"), list(alias("Tree"))])
    );
    assert_eq!(
        reversed.normalize(&alias("Tree")),
        union(vec![class("B"), class("A"), list(alias("Tree"))])
    );
    assert!(reversed.equivalent(&alias("Tree"), &own.normalize(&alias("Tree"))));
}

/// Packages by the reverse of their roots' own order, every answer known:
/// the shape of an order that cannot say [`Relation::Arbitrary`].
struct PackagesReversed;

impl PackageOrder<baml_base::SourceRoot> for PackagesReversed {
    type Arbitrary = std::convert::Infallible;

    fn relation(
        &self,
        a: &baml_base::SourceRoot,
        b: &baml_base::SourceRoot,
    ) -> Relation<std::convert::Infallible> {
        Relation::Known(b.cmp(a))
    }
}

#[test]
fn a_package_order_orders_packages_and_names_order_one_package_s_heads() {
    let head = |package: &str, namespace: &[&str], name: &str| {
        crate::test_roots::new(
            Name::new(package),
            namespace.iter().copied().map(Name::new).collect(),
            Name::new(name),
        )
    };
    let order = ByPackage(PackagesReversed);
    let known = |a: &DeclName, b: &DeclName| match order.relation(a, b) {
        Relation::Known(ordering) => ordering,
        // `Infallible`: an order that never gives an arbitrary answer has
        // none to match.
        Relation::Arbitrary(_, never) => match never {},
    };

    // One package: namespace, then name, whatever the package order says.
    let (a, b) = (head("p", &[], "Apple"), head("p", &[], "Berry"));
    assert_eq!(known(&a, &b), std::cmp::Ordering::Less);
    let (outer, inner) = (head("p", &[], "Zed"), head("p", &["inner"], "Apple"));
    assert_eq!(known(&outer, &inner), std::cmp::Ordering::Less);
    assert_eq!(known(&a, &a), std::cmp::Ordering::Equal);

    // Two packages: the package order alone, names notwithstanding.
    let (p, q) = (head("p", &[], "Apple"), head("q", &[], "Apple"));
    assert_eq!(
        known(&p, &q),
        crate::test_roots::root("q").cmp(&crate::test_roots::root("p"))
    );
    assert_eq!(known(&p, &q), known(&q, &p).reverse());
}

// ── written order is independent of the heads' own order ───────────────────

/// A context that writes heads by an explicit rank, whatever the heads' own
/// order is: two of these with the same rank over differently spelled heads
/// have the same written order and different algebra orders.
struct Ranked {
    inner: Ctx,
    /// Heads in written order. Every head a test normalizes must be here.
    rank: Vec<DeclName>,
}

impl HeadOrder<DeclName> for Ranked {
    type Arbitrary = ();

    fn relation(&self, a: &DeclName, b: &DeclName) -> Relation<()> {
        let pos = |h: &DeclName| {
            self.rank
                .iter()
                .position(|r| r == h)
                .unwrap_or_else(|| panic!("unranked head {h:?}"))
        };
        Relation::Arbitrary(pos(a).cmp(&pos(b)), ())
    }
}

impl TypeContext for Ranked {
    fn head_order(&self) -> Option<&dyn WrittenOrder<DeclName>> {
        Some(self)
    }
    fn well_known(&self, head: WellKnownHead) -> Option<DeclName> {
        self.inner.well_known(head)
    }
    fn alias_def(&self, name: &DeclName) -> Option<Ty> {
        self.inner.alias_def(name)
    }
    fn implements_interface(&self, concrete: &Ty, interface: &Interface) -> bool {
        self.inner.implements_interface(concrete, interface)
    }
    fn type_var_bound(&self, param: &ParamTy) -> Vec<Interface> {
        self.inner.type_var_bound(param)
    }
    fn interface_requires(&self, sub: &Interface, sup: &Interface) -> bool {
        self.inner.interface_requires(sub, sup)
    }
    fn enum_variants(&self, name: &DeclName) -> Option<Vec<Name>> {
        self.inner.enum_variants(name)
    }
    fn associated_type_bound(&self, interface: &Interface, assoc: Name) -> Vec<Interface> {
        self.inner.associated_type_bound(interface, assoc)
    }
    fn project(
        &self,
        base: &Ty,
        interface: &Interface,
        member: &Name,
        fuel: u32,
    ) -> ProjectionStep {
        self.inner.project(base, interface, member, fuel)
    }
}

/// One spelling of a set of logical head names. The plain world spells each
/// as itself; the flipped world spells them so the heads' own order is the
/// reverse of the plain world's.
struct World {
    spelled: Vec<(&'static str, DeclName)>,
}

impl World {
    fn new(logical: &[&'static str], flipped: bool) -> Self {
        let mut sorted = logical.to_vec();
        sorted.sort_unstable();
        let spelled = sorted
            .iter()
            .enumerate()
            .map(|(i, &l)| {
                let name = if flipped {
                    qtn(&format!("w{:03}", 999 - i))
                } else {
                    qtn(l)
                };
                (l, name)
            })
            .collect();
        Self { spelled }
    }

    fn n(&self, logical: &str) -> DeclName {
        self.spelled
            .iter()
            .find(|(l, _)| *l == logical)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| panic!("unknown logical head {logical}"))
    }

    /// `ty` spelled with logical names.
    fn back(&self, ty: &Ty) -> Ty {
        ty.map_heads(&mut |h: &DeclName| {
            self.spelled
                .iter()
                .find(|(_, n)| n == h)
                .map_or_else(|| h.clone(), |(l, _)| qtn(l))
        })
    }
}

/// The normal form of `build`'s type, under a context that writes heads in
/// `written` (logical names), spelled back with logical names, in the plain
/// and the flipped world. `build` gets the world's speller and returns the
/// aliases and the type.
fn in_both_worlds(
    logical: &[&'static str],
    written: &[&'static str],
    build: impl Fn(&dyn Fn(&str) -> DeclName) -> (Vec<(DeclName, Ty)>, Ty),
) -> (Ty, Ty) {
    let run = |flipped: bool| {
        let world = World::new(logical, flipped);
        let n = |l: &str| world.n(l);
        let (aliases, ty) = build(&n);
        let mut inner = Ctx::default();
        inner.aliases.extend(aliases);
        let ctx = Ranked {
            inner,
            rank: written.iter().map(|l| world.n(l)).collect(),
        };
        world.back(&ctx.normalize(&ty))
    };
    (run(false), run(true))
}

fn c(n: &dyn Fn(&str) -> DeclName, s: &str) -> Ty {
    Ty::Class(n(s), Box::new([]))
}
fn c1(n: &dyn Fn(&str) -> DeclName, s: &str, arg: Ty) -> Ty {
    Ty::Class(n(s), Box::new([arg]))
}

#[test]
fn written_order_control_non_recursive_nested_unions_ignore_the_heads_own_order() {
    // Control: the non-recursive path (`order_unions`) is independent of the
    // heads' own order.
    let logical = ["A", "B", "Y", "Z", "Pair"];
    let written = ["Z", "Y", "B", "A", "Pair"];
    let (plain, flipped) = in_both_worlds(&logical, &written, |n| {
        (
            vec![],
            union(vec![
                c1(n, "Pair", union(vec![c(n, "A"), c(n, "Z")])),
                c1(n, "Pair", union(vec![c(n, "B"), c(n, "Y")])),
            ]),
        )
    });
    assert_eq!(plain, flipped);
}

#[test]
fn recursive_alias_with_nested_unions_ignores_the_heads_own_order() {
    // `type T = Pair<A | Z> | Pair<B | Y> | T[]`. The renderer sorts the
    // members of `T` by `cmp_written` over terms whose inner unions are still
    // in the heads' own order (mu.rs `convert`, the `rendered.sort_by`), and
    // `cmp_written` reads each union in written order whatever order it is
    // kept in.
    let logical = ["A", "B", "Y", "Z", "Pair", "T"];
    let written = ["Z", "Y", "B", "A", "Pair", "T"];
    let (plain, flipped) = in_both_worlds(&logical, &written, |n| {
        let body = union(vec![
            c1(n, "Pair", union(vec![c(n, "A"), c(n, "Z")])),
            c1(n, "Pair", union(vec![c(n, "B"), c(n, "Y")])),
            list(Ty::TypeAlias(n("T"))),
        ]);
        (vec![(n("T"), body)], Ty::TypeAlias(n("T")))
    });
    assert_eq!(plain, flipped);
}

#[test]
fn recursive_alias_agrees_with_the_non_recursive_order() {
    // The same two members, written by the non-recursive path and by the
    // μ renderer, come out in one order under one context.
    let mut ctx = Ctx {
        writes_heads_reversed: true,
        ..Ctx::default()
    };
    let pair_az = class1("Pair", union(vec![class("A"), class("Z")]));
    let pair_by = class1("Pair", union(vec![class("B"), class("Y")]));
    ctx.aliases.insert(
        qtn("T"),
        union(vec![pair_az.clone(), pair_by.clone(), list(alias("T"))]),
    );
    let pairs_of = |ty: Ty| -> Vec<Ty> {
        let Ty::Union(members) = ty else {
            panic!("expected a union, got {ty:?}")
        };
        members
            .iter()
            .filter(|m| matches!(m, Ty::Class(..)))
            .cloned()
            .collect()
    };
    let non_recursive = pairs_of(ctx.normalize(&union(vec![
        pair_az.clone(),
        pair_by.clone(),
        list(class("Other")),
    ])));
    let recursive = pairs_of(ctx.normalize(&alias("T")));
    assert_eq!(recursive, non_recursive);
}

#[test]
fn two_recursive_aliases_in_one_union_ignore_the_heads_own_order() {
    // `cmp_written` on two `Mu` members compares their bodies, which are
    // kept in the heads' own order and read in written order.
    let logical = ["A", "B", "Y", "Z", "T1", "T2"];
    let written = ["Z", "Y", "B", "A", "T1", "T2"];
    let (plain, flipped) = in_both_worlds(&logical, &written, |n| {
        let t1 = union(vec![c(n, "A"), c(n, "Z"), list(Ty::TypeAlias(n("T1")))]);
        let t2 = union(vec![c(n, "B"), c(n, "Y"), list(Ty::TypeAlias(n("T2")))]);
        (
            vec![(n("T1"), t1), (n("T2"), t2)],
            union(vec![Ty::TypeAlias(n("T1")), Ty::TypeAlias(n("T2"))]),
        )
    });
    assert_eq!(plain, flipped);
}

#[test]
fn two_recursive_aliases_under_a_list_ignore_the_heads_own_order() {
    // The same, one level down and without the root unfold.
    let logical = ["A", "B", "Y", "Z", "T1", "T2"];
    let written = ["Z", "Y", "B", "A", "T1", "T2"];
    let (plain, flipped) = in_both_worlds(&logical, &written, |n| {
        let t1 = union(vec![c(n, "A"), c(n, "Z"), list(Ty::TypeAlias(n("T1")))]);
        let t2 = union(vec![c(n, "B"), c(n, "Y"), list(Ty::TypeAlias(n("T2")))]);
        (
            vec![(n("T1"), t1), (n("T2"), t2)],
            list(union(vec![Ty::TypeAlias(n("T1")), Ty::TypeAlias(n("T2"))])),
        )
    });
    assert_eq!(plain, flipped);
}

/// `type A = <first> | <second> | true | (A | <inner>)[]` under a context
/// that writes `Z` before `Q`.
fn bail_probe(first: &str, second: &str, inner: Ty) -> Ty {
    let mut inner_ctx = Ctx::default();
    inner_ctx.aliases.insert(
        qtn("A"),
        union(vec![
            class(first),
            class(second),
            lit_bool(true),
            list(union(vec![alias("A"), inner])),
        ]),
    );
    let ctx = Ranked {
        inner: inner_ctx,
        rank: vec![qtn("Z"), qtn("Q"), qtn("A")],
    };
    ctx.normalize(&alias("A"))
}

fn first_class_member(ty: &Ty) -> Ty {
    let Ty::Union(members) = ty else {
        panic!("expected a union, got {ty:?}")
    };
    members
        .iter()
        .find(|m| matches!(m, Ty::Class(..)))
        .cloned()
        .unwrap_or_else(|| panic!("no class member in {ty:?}"))
}

#[test]
fn control_recursive_alias_without_a_bool_collapse_is_in_written_order() {
    // Control for the bail test below: with `null` in place of `false` the
    // inner union collapses nothing, the renderer does not bail, and the
    // output is in written order whatever the spelling.
    let spelled_qz = bail_probe("Q", "Z", Ty::Null);
    let spelled_zq = bail_probe("Z", "Q", Ty::Null);
    assert_eq!(spelled_qz, spelled_zq);
    assert_eq!(first_class_member(&spelled_qz), class("Z"));
}

#[test]
fn mu_bail_fallback_is_in_written_order() {
    // `type A = Q | Z | true | (A | false)[]`: the bool collapse turns the
    // unnamed inner union into `bool | A[]`, which `A`'s union no longer
    // covers, so the renderer bails (mu.rs `canonicalize_mu_with_render`)
    // and renders the pre-automaton term, normalized with its aliases left
    // as names.
    let spelled_qz = bail_probe("Q", "Z", lit_bool(false));
    let spelled_zq = bail_probe("Z", "Q", lit_bool(false));
    // The output does not follow the source spelling...
    assert_eq!(spelled_qz, spelled_zq);
    // ...and is in written order.
    assert_eq!(
        first_class_member(&spelled_qz),
        class("Z"),
        "{spelled_qz:?}"
    );
}

#[test]
fn in_written_order_ignores_the_heads_own_order_in_nested_unions() {
    // `in_written_order` sorts by `canonical_bottom_up` forms, whose nested
    // unions are kept in the heads' own order and read in written order.
    let logical = ["A", "B", "Y", "Z"];
    let written = ["Z", "Y", "B", "A"];
    let run = |flipped: bool| {
        let world = World::new(&logical, flipped);
        let n = |l: &str| world.n(l);
        let ctx = Ranked {
            inner: Ctx::default(),
            rank: written.iter().map(|l| world.n(l)).collect(),
        };
        let members = vec![
            list(union(vec![c(&n, "A"), c(&n, "Z")])),
            list(union(vec![c(&n, "B"), c(&n, "Y")])),
        ];
        in_written_order(members, &ctx)
            .iter()
            .map(|m| world.back(m))
            .collect::<Vec<_>>()
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn in_written_order_ignores_input_order_for_equal_canonical_forms() {
    // An alias and its target have one canonical form, so their spellings
    // decide, not which came first.
    let mut ctx = Ctx {
        writes_heads_reversed: true,
        ..Ctx::default()
    };
    ctx.aliases.insert(qtn("AliasOfA"), class("A"));
    let forward = in_written_order(vec![alias("AliasOfA"), class("A")], &ctx);
    let backward = in_written_order(vec![class("A"), alias("AliasOfA")], &ctx);
    assert_eq!(forward, backward);
}

#[test]
fn cmp_written_is_a_total_order_over_a_varied_sample() {
    let mut ctx = Ctx {
        writes_heads_reversed: true,
        ..Ctx::default()
    };
    int_list_alias(&mut ctx, "IntList");
    ctx.aliases.insert(
        qtn("TreeA"),
        union(vec![class("A"), class("Z"), list(alias("TreeA"))]),
    );
    ctx.aliases.insert(
        qtn("TreeB"),
        union(vec![class("B"), class("Y"), list(alias("TreeB"))]),
    );
    ctx.aliases.insert(
        qtn("Json"),
        union(vec![
            Ty::Null,
            Ty::int(),
            Ty::string(),
            list(alias("Json")),
            map_ty(Ty::string(), alias("Json")),
        ]),
    );
    let pkg = |p: &str, s: &str| {
        Ty::Class(
            crate::test_roots::new(Name::new(p), vec![], Name::new(s)),
            Box::new([]),
        )
    };
    let tuple = |elements: Vec<Ty>| Ty::Tuple(elements.into());
    let sample: Vec<Ty> = vec![
        Ty::int(),
        Ty::string(),
        Ty::bool(),
        Ty::Null,
        Ty::float(),
        lit_int(1),
        lit_int(2),
        lit_str("x"),
        lit_bool(true),
        class("A"),
        class("B"),
        class("Y"),
        class("Z"),
        pkg("p", "A"),
        pkg("q", "A"),
        pkg("q", "B"),
        enum_ty("E"),
        variant("E", "X"),
        iface("I"),
        class1("Box", class("A")),
        class1("Box", class("Z")),
        class1("Box", union(vec![class("A"), class("Z")])),
        class1("Box", union(vec![class("B"), class("Y")])),
        list(class("A")),
        list(class("B")),
        list(union(vec![class("A"), Ty::int()])),
        list(union(vec![class("A"), class("Z")])),
        list(union(vec![class("B"), class("Y")])),
        map_ty(Ty::string(), class("A")),
        map_ty(Ty::string(), class("B")),
        tuple(vec![class("A"), class("B")]),
        tuple(vec![class("B"), class("A")]),
        tuple(vec![class("A")]),
        union(vec![class("A"), class("B")]),
        union(vec![class("A"), class("Y")]),
        union(vec![class("Z"), Ty::int()]),
        simple_fn(class("A"), Ty::Never),
        simple_fn(class("B"), class("A")),
        alias("IntList"),
        alias("TreeA"),
        alias("TreeB"),
        alias("Json"),
        list(alias("TreeA")),
        list(alias("TreeB")),
        typevar(0, "T"),
        typevar(1, "U"),
    ];
    let order = ctx.head_order().expect("reversed context has an order");
    let forms: Vec<NormalTy> = sample
        .iter()
        .map(|ty| NormalTy::canonical(ty, &ctx))
        .collect();
    use std::cmp::Ordering;
    for (i, a) in forms.iter().enumerate() {
        for (j, b) in forms.iter().enumerate() {
            let ab = a.cmp_written(b, order);
            let ba = b.cmp_written(a, order);
            assert_eq!(ab, ba.reverse(), "antisymmetry: {i} vs {j}");
            assert_eq!(ab == Ordering::Equal, a == b, "equal iff equal: {i} vs {j}");
            for (k, c) in forms.iter().enumerate() {
                let bc = b.cmp_written(c, order);
                if ab != Ordering::Greater && bc != Ordering::Greater {
                    assert_ne!(
                        a.cmp_written(c, order),
                        Ordering::Greater,
                        "transitivity: {i} <= {j} <= {k}"
                    );
                }
            }
        }
    }
}

#[test]
fn wide_nominal_union_normalization_preserves_distinct_classes_and_absorbs_literals() {
    let ctx = Ctx::default();
    let mut members: Vec<Ty> = (0..80).map(|i| class(&format!("Node{i}"))).collect();
    // Duplicate some classes and add literals subsumed by `int` / `string`.
    members.push(class("Node0"));
    members.push(class("Node79"));
    members.push(lit_int(42));
    members.push(Ty::int());
    members.push(Ty::string());
    let u = union(members);
    let norm = ctx.normalize(&u);
    let Ty::Union(out) = &norm else {
        panic!("expected normalized union, got {norm:?}");
    };
    assert_eq!(out.len(), 82, "expected 80 distinct classes + int + string");
    assert!(ctx.is_subtype(&class("Node42"), &norm));
    assert!(ctx.is_subtype(&lit_int(99), &norm));
    assert!(!ctx.is_subtype(&Ty::bool(), &norm));
}

#[test]
fn fast_subtype_preserves_unknown_precedence_for_error_target() {
    let mut ctx = Ctx::default();
    ctx.aliases.insert(qtn("MyUnknown"), Ty::unknown());
    let err = Ty::error();
    let unknown_union = union(vec![Ty::unknown(), Ty::int()]);
    let unknown_alias = alias("MyUnknown");

    let check_all = |sub: &Ty, expected: bool, label: &str| {
        assert_eq!(ctx.is_subtype(sub, &err), expected, "plain: {label}");
        let sub_i = interned::ClosedTy::from_plain(sub);
        let err_i = interned::ClosedTy::from_plain(&err);
        assert_eq!(
            is_subtype_interned(&sub_i, &err_i, &ctx),
            expected,
            "interned: {label}"
        );
        let session = InternedCanonicalCache::default();
        assert_eq!(
            session.is_subtype(&sub_i, &err_i, &ctx),
            expected,
            "session: {label}"
        );
    };

    check_all(&Ty::unknown(), false, "unknown <: error");
    check_all(&unknown_union, false, "(unknown | int) <: error");
    check_all(&unknown_alias, false, "MyUnknown <: error");
    check_all(&Ty::int(), true, "int <: error");
    check_all(&Ty::error(), true, "error <: error");
}

use std::{cell::Cell, collections::HashMap};

use super::*;
use crate::{DeclName, Freshness, FunctionParamTy, Literal, Name, Ty};

#[derive(Default)]
struct Ctx {
    aliases: HashMap<DeclName, Ty>,
    /// `(concrete nominal head, interface head)` membership facts.
    impls: Vec<(DeclName, DeclName)>,
    prim_impls: Vec<(&'static str, DeclName)>,
    requires: Vec<(DeclName, DeclName)>,
    var_bounds: HashMap<ParamTy, Vec<Ty>>,
    enums: HashMap<DeclName, Vec<Name>>,
    assoc_bounds: HashMap<(DeclName, Name), Vec<Ty>>,
    projections: Vec<(Ty, DeclName, Name, Ty)>,
    alias_lookups: Cell<usize>,
    writes_heads_reversed: bool,
}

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

    fn well_known(&self, head: WellKnownHead) -> Option<DeclName> {
        well_known_decl(crate::test_roots::lang(), head)
    }

    fn alias_def(&self, name: &DeclName) -> Option<Ty> {
        self.alias_lookups.set(self.alias_lookups.get() + 1);
        self.aliases.get(name).cloned()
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

#[test]
fn projection_reduces_to_its_binding() {
    let ctx = Ctx {
        projections: vec![(class("C"), qtn("Foo"), Name::new("Assoc"), Ty::string())],
        ..Ctx::default()
    };
    assert!(ctx.equivalent(&projection(class("C"), "Foo", "Assoc"), &Ty::string()));
}

#[test]
fn reflection_kind_classes_are_ordinary_classes_disjoint_from_the_carrier() {
    let ctx = Ctx::default();
    let carrier = Ty::Type;

    for kind in crate::type_kind::TypeKind::ALL {
        let view = Ty::Class(
            kind.class_decl(crate::test_roots::root("reflect")),
            Box::new([]),
        );
        assert!(
            !ctx.is_subtype(&view, &carrier),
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
            !ctx.is_subtype(&carrier, &view),
            "the carrier is not a subtype of {kind:?}"
        );
        assert!(
            ctx.definitely_disjoint(&view, &carrier),
            "a kind view is an ordinary class, head-disjoint from the carrier"
        );
    }
}

#[test]
fn cyclic_projection_reduction_terminates_and_stays_opaque() {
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
    assert!(!ctx.equivalent(&projection(class("C"), "I", "A"), &Ty::int()));
}

#[test]
fn union_aci() {
    let ctx = Ctx::default();
    assert!(ctx.equivalent(
        &union(vec![Ty::int(), Ty::string()]),
        &union(vec![Ty::string(), Ty::int()])
    ));
    assert!(ctx.equivalent(&union(vec![Ty::int(), Ty::int()]), &Ty::int()));
    assert!(ctx.equivalent(
        &union(vec![Ty::int(), union(vec![Ty::string(), Ty::bool()])]),
        &union(vec![union(vec![Ty::int(), Ty::string()]), Ty::bool()])
    ));
}

#[test]
fn never_is_removed_unknown_absorbs() {
    let ctx = Ctx::default();
    assert!(ctx.equivalent(&union(vec![Ty::int(), Ty::Never]), &Ty::int()));
    assert!(ctx.equivalent(&union(vec![Ty::int(), Ty::Unknown]), &Ty::Unknown));
}

#[test]
fn literal_types_are_subtypes_of_their_base_only() {
    let ctx = Ctx::default();
    assert!(ctx.is_subtype(&lit_int(42), &Ty::int()));
    assert!(ctx.is_subtype(&lit_float("3.14"), &Ty::float()));
    assert!(ctx.is_subtype(
        &Ty::Literal(Literal::String("hello".to_string()), Freshness::Regular),
        &Ty::string()
    ));
    assert!(ctx.is_subtype(
        &Ty::Literal(Literal::Bool(true), Freshness::Regular),
        &Ty::bool()
    ));
    assert!(!ctx.is_subtype(&lit_int(42), &Ty::float()));
    assert!(ctx.is_subtype(&lit_int(42), &union(vec![Ty::string(), Ty::int()])));
    assert!(ctx.is_subtype(&lit_int(42), &Ty::optional(Ty::int())));
    assert!(ctx.is_subtype(&Ty::null(), &Ty::optional(Ty::string())));
}

#[test]
fn numeric_types_do_not_widen_across_representations() {
    let ctx = Ctx::default();
    assert!(!ctx.is_subtype(&Ty::int(), &Ty::float()));
    assert!(!ctx.is_subtype(&Ty::int(), &bigint()));
    assert!(!ctx.is_subtype(&Ty::list(Ty::int()), &Ty::list(bigint())));
}

#[test]
fn literal_into_base_absorption() {
    let ctx = Ctx::default();
    assert!(ctx.equivalent(&union(vec![lit_int(99), Ty::int()]), &Ty::int()));
    assert_eq!(
        ctx.normalize(&union(vec![lit_int(99), Ty::int()])),
        Ty::int()
    );
    assert!(!ctx.equivalent(&union(vec![lit_int(99), Ty::string()]), &Ty::int()));
}

#[test]
fn optional_is_union_with_null() {
    let ctx = Ctx::default();
    let null = Ty::Null;
    assert!(ctx.equivalent(&Ty::optional(Ty::int()), &union(vec![Ty::int(), null])));
}

#[test]
fn enum_completeness_collapse() {
    let mut ctx = Ctx::default();
    ctx.enums
        .insert(qtn("Side"), vec![Name::new("Left"), Name::new("Right")]);

    assert!(ctx.equivalent(
        &union(vec![variant("Side", "Left"), variant("Side", "Right")]),
        &enum_ty("Side")
    ));
    assert!(!ctx.equivalent(&variant("Side", "Left"), &enum_ty("Side")));
    assert!(ctx.equivalent(
        &union(vec![variant("Side", "Left"), enum_ty("Side")]),
        &enum_ty("Side")
    ));
}

#[test]
fn unknown_enum_does_not_collapse() {
    let ctx = Ctx::default();
    assert!(!ctx.equivalent(
        &union(vec![variant("Side", "Left"), variant("Side", "Right")]),
        &enum_ty("Side")
    ));
}

#[test]
fn concrete_implements_interface() {
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Dog"), qtn("Animal")));

    assert!(ctx.is_subtype(&class("Dog"), &iface("Animal")));
    assert!(ctx.equivalent(
        &union(vec![class("Dog"), iface("Animal")]),
        &iface("Animal")
    ));
    assert!(!ctx.is_subtype(&class("Rock"), &iface("Animal")));
    assert!(!ctx.equivalent(
        &union(vec![class("Rock"), iface("Animal")]),
        &iface("Animal")
    ));
}

#[test]
fn interface_requires_absorption() {
    let mut ctx = Ctx::default();
    ctx.requires.push((qtn("Compare"), qtn("Equals")));

    assert!(ctx.is_subtype(&iface("Compare"), &iface("Equals")));
    assert!(ctx.equivalent(
        &union(vec![iface("Compare"), iface("Equals")]),
        &iface("Equals")
    ));
    assert!(!ctx.is_subtype(&iface("Equals"), &iface("Compare")));
}

#[test]
fn type_var_bound_absorption() {
    let mut ctx = Ctx::default();
    ctx.var_bounds.insert(param(0, "T"), vec![iface("Animal")]);

    assert!(ctx.is_subtype(&typevar(0, "T"), &iface("Animal")));
    assert!(ctx.equivalent(
        &union(vec![typevar(0, "T"), iface("Animal")]),
        &iface("Animal")
    ));
    assert!(!ctx.equivalent(&typevar(0, "T"), &typevar(1, "U")));
}

#[test]
fn type_var_bounds_use_full_param_identity() {
    let mut ctx = Ctx::default();
    ctx.var_bounds.insert(param(1, "T"), vec![iface("Animal")]);

    assert!(!ctx.is_subtype(&typevar(0, "T"), &iface("Animal")));
    assert!(ctx.is_subtype(&typevar(1, "T"), &iface("Animal")));
}

#[test]
fn type_var_conjunction_bound() {
    let mut ctx = Ctx::default();
    ctx.var_bounds
        .insert(param(0, "T"), vec![iface("Animal"), iface("Compare")]);
    ctx.requires.push((qtn("Compare"), qtn("Equals")));

    assert!(ctx.is_subtype(&typevar(0, "T"), &iface("Animal")));
    assert!(ctx.is_subtype(&typevar(0, "T"), &iface("Compare")));
    assert!(ctx.is_subtype(&typevar(0, "T"), &iface("Equals")));
    assert!(!ctx.is_subtype(&typevar(0, "T"), &iface("Serialize")));

    assert!(ctx.equivalent(
        &union(vec![typevar(0, "T"), iface("Equals")]),
        &iface("Equals")
    ));
    assert!(!ctx.equivalent(
        &union(vec![typevar(0, "T"), iface("Serialize")]),
        &iface("Serialize")
    ));
}

#[test]
fn generics_are_invariant_up_to_equivalence() {
    let ctx = Ctx::default();
    assert!(!ctx.equivalent(&class1("Box", Ty::int()), &class1("Box", Ty::string())));
    assert!(ctx.equivalent(
        &class1("Box", union(vec![lit_int(1), Ty::int()])),
        &class1("Box", Ty::int())
    ));
    assert!(!ctx.is_subtype(&class1("Box", Ty::int()), &class1("Box", Ty::string())));
}

#[test]
fn subtype_basics() {
    let ctx = Ctx::default();
    let never = Ty::Never;
    let unknown = Ty::Unknown;

    assert!(ctx.is_subtype(&lit_int(1), &Ty::int()));
    assert!(ctx.is_subtype(&variant("Side", "Left"), &enum_ty("Side")));
    assert!(ctx.is_subtype(&never, &Ty::int()));
    assert!(ctx.is_subtype(&Ty::int(), &unknown));
    assert!(!ctx.is_subtype(&unknown, &Ty::int()));

    assert!(!ctx.is_subtype(&Ty::int(), &Ty::Bigint));

    assert!(ctx.is_subtype(&Ty::int(), &union(vec![Ty::int(), Ty::string()])));
    assert!(ctx.is_subtype(
        &union(vec![Ty::int(), Ty::string()]),
        &union(vec![Ty::string(), Ty::int(), Ty::bool()])
    ));
    assert!(!ctx.is_subtype(&union(vec![Ty::int(), Ty::string()]), &Ty::int()));
}

#[test]
fn invariant_arg_distinguishes_top_from_recovery_sentinel() {
    let ctx = Ctx::default();
    let top = Ty::Unknown;
    let sentinel = Ty::Error;

    assert!(!ctx.is_subtype(&class1("Box", top.clone()), &class1("Box", Ty::int())));
    assert!(!ctx.is_subtype(&class1("Box", Ty::int()), &class1("Box", top)));

    assert!(ctx.is_subtype(&class1("Box", sentinel.clone()), &class1("Box", Ty::int())));
    assert!(ctx.is_subtype(&class1("Box", Ty::int()), &class1("Box", sentinel)));
}

#[test]
fn function_subtyping_is_contravariant_in_params_covariant_in_return() {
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
    assert!(ctx.is_subtype(&foo, &expected));
    assert!(!ctx.is_subtype(&expected, &foo));
}

#[test]
fn function_throws_is_covariant() {
    let ctx = Ctx::default();
    let mk = |throws: Ty| Ty::Function {
        params: Box::new([]),
        ret: Box::new(Ty::string()),
        throws: Box::new(throws),
    };
    let never = Ty::Never;
    assert!(ctx.is_subtype(&mk(never.clone()), &mk(Ty::int())));
    assert!(!ctx.is_subtype(&mk(Ty::int()), &mk(never)));
}

#[test]
fn function_required_param_names_are_insignificant() {
    let ctx = Ctx::default();
    let mk = |name: Option<&str>| Ty::Function {
        params: Box::new([FunctionParamTy::required(name.map(Name::new), Ty::int())]),
        ret: Box::new(Ty::string()),
        throws: Box::new(Ty::Never),
    };
    assert!(ctx.equivalent(&mk(Some("a")), &mk(Some("b"))));
    assert!(ctx.equivalent(&mk(Some("a")), &mk(None)));
}

#[test]
fn function_optional_params_follow_the_superset_rule() {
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

    assert!(ctx.is_subtype(&two, &one));
    assert!(!ctx.is_subtype(&one, &two));

    let two_reordered = func(vec![req, opt_filter, opt_max]);
    assert!(ctx.is_subtype(&two, &two_reordered));
    assert!(ctx.is_subtype(&two_reordered, &two));
}

#[test]
fn function_optional_and_required_params_are_incomparable() {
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
    assert!(!ctx.is_subtype(&mk(true), &mk(false)));
    assert!(!ctx.is_subtype(&mk(false), &mk(true)));
}

#[test]
fn interface_membership_through_unions() {
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Dog"), qtn("Animal")));
    ctx.impls.push((qtn("Cat"), qtn("Animal")));

    assert!(ctx.is_subtype(&class("Dog"), &union(vec![iface("Animal"), Ty::null()])));
    assert!(ctx.is_subtype(&union(vec![class("Dog"), class("Cat")]), &iface("Animal")));
    assert!(!ctx.is_subtype(&Ty::optional(class("Dog")), &iface("Animal")));
}

#[test]
fn type_var_is_reflexive_independent_of_its_bound() {
    let ctx = Ctx::default();
    assert!(ctx.is_subtype(&typevar(0, "T"), &typevar(0, "T")));
    assert!(ctx.is_subtype(
        &typevar(0, "T"),
        &union(vec![typevar(0, "T"), typevar(1, "U")])
    ));
    assert!(ctx.is_subtype(&typevar(0, "T"), &Ty::optional(typevar(0, "T"))));
    assert!(!ctx.is_subtype(&typevar(0, "T"), &Ty::int()));
}

#[test]
fn symbolic_associated_type_projection_subtypes_via_its_bound() {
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

    assert!(ctx.is_subtype(&iter_proj, &iface("Summarizable")));
    assert!(ctx.is_subtype(&iter_proj, &iface("Displayable")));
    assert!(!ctx.is_subtype(&iter_proj, &iface("Unrelated")));
    assert!(ctx.is_subtype(&iter_proj, &iter_proj));
}

#[test]
fn non_recursive_alias_expands() {
    let mut ctx = Ctx::default();
    ctx.aliases.insert(qtn("MyInt"), Ty::int());
    assert!(ctx.equivalent(&Ty::TypeAlias(qtn("MyInt")), &Ty::int()));
}

#[test]
fn unresolved_alias_is_opaque() {
    let ctx = Ctx::default();
    let a = Ty::TypeAlias(qtn("Missing"));
    assert!(ctx.equivalent(&a, &a));
    assert!(!ctx.equivalent(&a, &Ty::int()));
}

#[test]
fn recursive_alias_terminates() {
    let mut ctx = Ctx::default();
    let tree = qtn("Tree");
    ctx.aliases.insert(
        tree.clone(),
        union(vec![Ty::int(), class1("Box", Ty::TypeAlias(tree.clone()))]),
    );
    let alias = Ty::TypeAlias(tree.clone());

    assert!(ctx.equivalent(&alias, &alias));
    assert!(ctx.is_subtype(&alias, &alias));
    assert!(!ctx.equivalent(&alias, &Ty::int()));
}

#[test]
fn complete_bool_literals_collapse_to_bool() {
    let ctx = Ctx::default();
    let both = union(vec![lit_bool(true), lit_bool(false)]);
    assert!(ctx.equivalent(&both, &Ty::bool()));
    assert!(ctx.is_subtype(&Ty::bool(), &both));
    assert!(ctx.is_subtype(&both, &Ty::bool()));
    assert!(ctx.equivalent(
        &union(vec![lit_bool(true), lit_bool(false), Ty::int()]),
        &union(vec![Ty::bool(), Ty::int()])
    ));
    assert!(!ctx.equivalent(&lit_bool(true), &Ty::bool()));
    assert!(ctx.equivalent(&union(vec![Ty::bool(), lit_bool(true)]), &Ty::bool()));
    let mut ctx = Ctx::default();
    ctx.aliases.insert(
        qtn("A"),
        union(vec![lit_bool(true), lit_bool(false), list(alias("A"))]),
    );
    ctx.aliases
        .insert(qtn("B"), union(vec![Ty::bool(), list(alias("B"))]));
    assert!(ctx.equivalent(&alias("A"), &alias("B")));
}

fn int_list_alias(ctx: &mut Ctx, name: &str) {
    ctx.aliases
        .insert(qtn(name), union(vec![Ty::int(), list(alias(name))]));
}

#[test]
fn alpha_equivalent_recursive_aliases() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    int_list_alias(&mut ctx, "B");
    assert!(ctx.equivalent(&alias("A"), &alias("B")));
    assert!(ctx.is_subtype(&alias("A"), &alias("B")));
    assert!(ctx.is_subtype(&alias("B"), &alias("A")));

    ctx.aliases.insert(qtn("R"), class1("Box", alias("R")));
    ctx.aliases.insert(qtn("S"), class1("Box", alias("S")));
    assert!(ctx.equivalent(&alias("R"), &alias("S")));
}

/// `normalize` spells `A` and `B` by their own names, so its output cannot
/// stand in for this.
#[test]
fn equivalent_types_hash_alike() {
    let hash = |ty: &Ty, ctx: &Ctx| {
        let mut hasher = std::hash::DefaultHasher::new();
        ctx.hash_canonical(ty, &mut hasher);
        std::hash::Hasher::finish(&hasher)
    };
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    int_list_alias(&mut ctx, "B");
    let (a, b) = (alias("A"), alias("B"));
    assert_ne!(ctx.normalize(&a), ctx.normalize(&b));
    let unfolded = Ty::Union(Box::new([Ty::Int, Ty::List(Box::new(a.clone()))]));
    for (x, y) in [
        (a.clone(), b),
        (a.clone(), unfolded),
        (
            Ty::Union(Box::new([Ty::Int, Ty::String])),
            Ty::Union(Box::new([Ty::String, Ty::Int])),
        ),
    ] {
        assert!(ctx.equivalent(&x, &y));
        assert_eq!(hash(&x, &ctx), hash(&y, &ctx), "{x:?} and {y:?}");
    }
    assert_ne!(hash(&a, &ctx), hash(&Ty::Int, &ctx));
}

#[test]
fn recursive_alias_spelling_invariance() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    let body = union(vec![Ty::int(), list(alias("A"))]);
    let twice = union(vec![Ty::int(), list(body.clone())]);
    assert!(ctx.equivalent(&alias("A"), &body));
    assert!(ctx.equivalent(&alias("A"), &twice));
    assert!(ctx.equivalent(&list(alias("A")), &list(body.clone())));
    assert!(ctx.equivalent(&class1("Box", alias("A")), &class1("Box", body)));
}

#[test]
fn mutually_recursive_aliases_are_equivalent() {
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![Ty::int(), list(alias("B"))]));
    ctx.aliases
        .insert(qtn("B"), union(vec![Ty::int(), list(alias("A"))]));
    assert!(ctx.equivalent(&alias("A"), &alias("B")));
    assert!(ctx.equivalent(&alias("A"), &union(vec![Ty::int(), list(alias("A"))])));
}

#[test]
fn unguarded_members_are_vacuous() {
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![alias("A"), list(alias("A"))]));
    ctx.aliases.insert(qtn("B"), list(alias("B")));
    ctx.aliases.insert(qtn("C"), alias("C"));
    assert!(ctx.equivalent(&alias("A"), &alias("B")));
    assert!(ctx.equivalent(&alias("C"), &Ty::Never));
    assert!(!ctx.is_subtype(&Ty::string(), &alias("A")));
    assert!(!ctx.is_subtype(&class("Dog"), &alias("A")));
    assert!(ctx.is_subtype(&list(alias("A")), &alias("A")));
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
            ctx.equivalent(&t, &once),
            "normalize must preserve identity for {t:?}"
        );
    }
}

#[test]
fn normalize_folds_nested_recursion_and_unfolds_the_root() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    assert_eq!(
        ctx.normalize(&alias("A")),
        union(vec![Ty::int(), list(alias("A"))])
    );
    assert_eq!(ctx.normalize(&list(alias("A"))), list(alias("A")));
    assert_eq!(
        ctx.normalize(&class1("Box", alias("A"))),
        class1("Box", alias("A"))
    );
    assert_eq!(
        ctx.normalize(&union(vec![Ty::int(), list(alias("A"))])),
        union(vec![Ty::int(), list(alias("A"))])
    );
    ctx.aliases
        .insert(qtn("U"), union(vec![alias("U"), list(alias("U"))]));
    assert_eq!(ctx.normalize(&alias("U")), list(alias("U")));
}

#[test]
fn absorption_completes_across_recursion() {
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Box"), qtn("I")));
    ctx.aliases
        .insert(qtn("A"), union(vec![iface("I"), class1("Box", alias("A"))]));
    assert!(ctx.equivalent(&alias("A"), &iface("I")));
    assert_eq!(ctx.normalize(&alias("A")), iface("I"));
}

#[test]
fn recursive_disjointness_is_sound() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    ctx.aliases.insert(qtn("R"), class1("Box", alias("R")));
    let spelled = class1("Box", alias("A"));
    let unfolded = class1("Box", union(vec![Ty::int(), list(alias("A"))]));
    assert!(!ctx.definitely_disjoint(&spelled, &unfolded));
    assert_eq!(ctx.constant_equality(&spelled, &unfolded), None);
    assert!(ctx.definitely_disjoint(&alias("R"), &class("Dog")));
    assert!(ctx.definitely_disjoint(&class1("Box", alias("R")), &class("Dog")));
}

#[test]
fn catch_result_union_equals_base() {
    let ctx = Ctx::default();
    assert!(ctx.equivalent(&union(vec![Ty::int(), lit_int(99)]), &Ty::int()));
}

fn bigint() -> Ty {
    Ty::Bigint
}

#[test]
fn disjoint_distinct_primitives() {
    let ctx = Ctx::default();
    assert!(ctx.definitely_disjoint(&lit_int(5), &bigint()));
    assert!(ctx.definitely_disjoint(&Ty::int(), &bigint()));
    assert!(ctx.definitely_disjoint(&Ty::int(), &Ty::string()));
    assert!(ctx.definitely_disjoint(&lit_int(1), &Ty::string()));
    assert!(ctx.definitely_disjoint(&lit_int(1), &lit_int(2)));
    assert!(ctx.definitely_disjoint(&lit_str("a"), &lit_str("b")));
    assert!(!ctx.definitely_disjoint(&Ty::int(), &Ty::int()));
    assert!(!ctx.definitely_disjoint(&lit_int(1), &Ty::int()));
    assert!(!ctx.definitely_disjoint(&lit_int(1), &lit_int(1)));
    assert!(!ctx.definitely_disjoint(&lit_float("1.5"), &lit_float("2.5")));
    assert!(ctx.definitely_disjoint(&lit_float("1.5"), &Ty::string()));
}

#[test]
fn disjoint_invariant_generic_classes() {
    let ctx = Ctx::default();
    assert!(ctx.definitely_disjoint(&class1("Box", Ty::int()), &class1("Box", Ty::string())));
    assert!(!ctx.definitely_disjoint(&class1("Box", Ty::int()), &class1("Box", Ty::int())));
    let unknown = Ty::Unknown;
    assert!(ctx.definitely_disjoint(&class1("Box", unknown), &class1("Box", Ty::int())));
    assert!(!ctx.definitely_disjoint(&class1("Box", typevar(0, "T")), &class1("Box", Ty::int())));
}

fn map_ty(key: Ty, value: Ty) -> Ty {
    Ty::Map {
        key: Box::new(key),
        value: Box::new(value),
    }
}

#[test]
fn containers_are_invariant_even_when_the_element_is_a_genuine_subtype() {
    let mut ctx = Ctx::default();
    ctx.impls.push((qtn("Dog"), qtn("Animal")));
    assert!(ctx.is_subtype(&class("Dog"), &iface("Animal")));

    assert!(!ctx.is_subtype(&Ty::list(class("Dog")), &Ty::list(iface("Animal"))));
    assert!(!ctx.is_subtype(
        &map_ty(Ty::string(), class("Dog")),
        &map_ty(Ty::string(), iface("Animal"))
    ));
    assert!(!ctx.is_subtype(
        &class1("Box", class("Dog")),
        &class1("Box", iface("Animal"))
    ));
    assert!(ctx.is_subtype(&Ty::list(class("Dog")), &Ty::list(class("Dog"))));
}

#[test]
fn disjoint_containers_are_invariant() {
    let ctx = Ctx::default();
    assert!(ctx.definitely_disjoint(&Ty::list(Ty::int()), &Ty::int()));
    assert!(ctx.definitely_disjoint(&Ty::list(Ty::int()), &map_ty(Ty::string(), Ty::int())));
    assert!(ctx.definitely_disjoint(&Ty::list(Ty::int()), &class("Dog")));
    assert!(ctx.definitely_disjoint(&Ty::list(Ty::int()), &Ty::list(Ty::string())));
    assert!(ctx.definitely_disjoint(
        &map_ty(Ty::string(), Ty::int()),
        &map_ty(Ty::string(), Ty::bool())
    ));
    assert!(!ctx.definitely_disjoint(&Ty::list(Ty::int()), &Ty::list(Ty::int())));
    let list_unknown = Ty::list(Ty::Unknown);
    assert!(ctx.definitely_disjoint(&list_unknown, &Ty::list(Ty::int())));
    assert!(!ctx.definitely_disjoint(&Ty::list(typevar(0, "T")), &Ty::list(Ty::int())));
}

#[test]
fn disjoint_distinct_classes_and_enums() {
    let ctx = Ctx::default();
    assert!(ctx.definitely_disjoint(&class("Dog"), &class("Cat")));
    assert!(!ctx.definitely_disjoint(&class("Dog"), &class("Dog")));
    assert!(ctx.definitely_disjoint(&class("Dog"), &Ty::int()));
    assert!(ctx.definitely_disjoint(&enum_ty("Foo"), &enum_ty("Bar")));
    assert!(!ctx.definitely_disjoint(&enum_ty("Foo"), &enum_ty("Foo")));
}

#[test]
fn same_enum_variants_are_not_disjoint() {
    let ctx = Ctx::default();
    assert!(!ctx.definitely_disjoint(&variant("Foo", "A"), &variant("Foo", "B")));
    assert!(!ctx.definitely_disjoint(&variant("Foo", "A"), &enum_ty("Foo")));
    assert!(ctx.definitely_disjoint(&variant("Foo", "A"), &variant("Bar", "X")));
}

#[test]
fn non_ground_types_are_never_disjoint() {
    let ctx = Ctx::default();
    let unknown = Ty::Unknown;
    assert!(!ctx.definitely_disjoint(&Ty::int(), &unknown));
    assert!(!ctx.definitely_disjoint(&Ty::int(), &typevar(0, "T")));
    assert!(!ctx.definitely_disjoint(&Ty::int(), &iface("Animal")));
    assert!(!ctx.definitely_disjoint(&class("Dog"), &iface("Animal")));
}

#[test]
fn disjoint_unions_require_all_cross_pairs() {
    let ctx = Ctx::default();
    let int_or_string = union(vec![Ty::int(), Ty::string()]);
    assert!(ctx.definitely_disjoint(&int_or_string, &Ty::bool()));
    assert!(!ctx.definitely_disjoint(&int_or_string, &Ty::int()));
    assert!(ctx.definitely_disjoint(&int_or_string, &union(vec![Ty::bool(), bigint()])));
    assert!(!ctx.definitely_disjoint(&int_or_string, &union(vec![Ty::string(), Ty::bool()])));
}

#[test]
fn disjoint_null() {
    let ctx = Ctx::default();
    let null = Ty::Null;
    assert!(ctx.definitely_disjoint(&null, &Ty::int()));
    assert!(!ctx.definitely_disjoint(&null, &null));
}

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
    assert!(ctx.definitely_equal(&lit_int(1), &lit_int(1)));
    assert!(ctx.definitely_equal(&lit_str("a"), &lit_str("a")));
    assert!(ctx.definitely_equal(&lit_bool(true), &lit_bool(true)));
    assert!(ctx.definitely_equal(&null, &null));
    assert!(!ctx.definitely_equal(&lit_int(1), &lit_int(2)));
    assert!(!ctx.definitely_equal(&lit_bool(true), &lit_bool(false)));
}

#[test]
fn equal_requires_singleton_with_unoverridable_eq() {
    let ctx = Ctx::default();
    assert!(!ctx.definitely_equal(&Ty::int(), &Ty::int()));
    assert!(!ctx.definitely_equal(&lit_int(1), &Ty::int()));
    assert!(!ctx.definitely_equal(&lit_float("1.5"), &lit_float("1.5")));
    assert!(!ctx.definitely_equal(&variant("Foo", "A"), &variant("Foo", "A")));
    assert!(!ctx.definitely_equal(&class("Dog"), &class("Dog")));
}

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
    assert!(ctx.is_subtype(&class("Record"), &target));
    assert!(!ctx.is_subtype(&Ty::int(), &target));
    assert!(!ctx.is_subtype(&Ty::string(), &target));
    assert!(!ctx.is_subtype(&Ty::List(Box::new(Ty::int())), &target));
    assert!(!ctx.is_subtype(
        &Ty::Map {
            key: Box::new(Ty::string()),
            value: Box::new(Ty::int()),
        },
        &target
    ));
}

#[test]
fn any_class_admits_every_reflection_kind_view() {
    let ctx = Ctx::default();
    let target = any_class();
    for kind in crate::type_kind::TypeKind::ALL {
        let view = Ty::Class(
            kind.class_decl(crate::test_roots::root("reflect")),
            Box::new([]),
        );
        assert!(ctx.is_subtype(&view, &target), "AnyClass rejected {kind:?}");
    }
}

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
    let ctx = Ctx::default();
    let never = Ty::Never;
    let filled = any_function(vec![("Returns", Ty::unknown()), ("Throws", Ty::unknown())]);
    assert!(ctx.is_subtype(&simple_fn(Ty::string(), never.clone()), &filled));
    assert!(ctx.is_subtype(&simple_fn(class("Doc"), class("HttpError")), &filled));
    assert!(ctx.is_subtype(&simple_fn(Ty::string(), never), &any_function(vec![])));
    assert!(!ctx.is_subtype(&Ty::int(), &filled));
    assert!(!ctx.is_subtype(&class("Doc"), &filled));
}

#[test]
fn any_function_pins_check_the_functions_channels_covariantly() {
    let ctx = Ctx::default();
    let never = Ty::Never;
    let ret_pin = any_function(vec![
        ("Returns", union(vec![Ty::int(), Ty::string()])),
        ("Throws", Ty::unknown()),
    ]);
    assert!(ctx.is_subtype(&simple_fn(Ty::int(), never.clone()), &ret_pin));
    assert!(!ctx.is_subtype(&simple_fn(Ty::bool(), never.clone()), &ret_pin));
    let throws_pin = any_function(vec![
        ("Returns", Ty::unknown()),
        ("Throws", class("ToolError")),
    ]);
    assert!(ctx.is_subtype(&simple_fn(Ty::int(), never), &throws_pin));
    assert!(ctx.is_subtype(&simple_fn(Ty::int(), class("ToolError")), &throws_pin));
    assert!(!ctx.is_subtype(&simple_fn(Ty::int(), class("IoError")), &throws_pin));
}

#[test]
fn any_function_existentials_are_covariant_in_their_pins() {
    let ctx = Ctx::default();
    let narrow = any_function(vec![("Returns", Ty::int()), ("Throws", Ty::Never)]);
    let wide = any_function(vec![
        ("Returns", union(vec![Ty::int(), Ty::string()])),
        ("Throws", class("ToolError")),
    ]);
    let bare = any_function(vec![("Returns", Ty::unknown()), ("Throws", Ty::unknown())]);
    assert!(ctx.is_subtype(&narrow, &wide));
    assert!(ctx.is_subtype(&narrow, &bare));
    assert!(ctx.is_subtype(&wide, &bare));
    assert!(!ctx.is_subtype(&wide, &narrow));
    assert!(!ctx.is_subtype(&bare, &narrow));
    let other = Ty::Interface(
        qtn("Callable"),
        Box::new([]),
        Box::new([(Name::new("Returns"), Ty::int())]),
    );
    assert!(!ctx.is_subtype(&other, &any_function(vec![])));
}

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

mod interned_entry {
    use super::*;
    use crate::interned;

    fn it(ty: &Ty) -> interned::ClosedTy {
        interned::ClosedTy::try_from(interned::Ty::from_plain(ty))
            .expect("plain input carries no variables")
    }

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
        assert!(equivalent_interned(
            &it(&union(vec![Ty::int(), Ty::string()])),
            &it(&union(vec![Ty::string(), Ty::int()])),
            &ctx,
        ));
    }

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
            (iface("Readable"), iface("Displayable")),
            (iface("Displayable"), iface("Readable")),
        ];
        let pairs = pairs.map(|(a, b)| (it(&a), it(&b)));
        let cache = InternedCanonicalCache::default();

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
        let joined = canonical_union_interned(&[t(true), t(false)], &ctx);
        assert!(joined == it(&Ty::bool()));
        let absorbed = canonical_union_interned(&[it(&lit_int(1)), it(&Ty::int())], &ctx);
        assert!(absorbed == it(&Ty::int()));
        let empty = canonical_union_interned(&[], &ctx);
        assert!(empty == it(&Ty::Never));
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
    let mut ctx = Ctx::default();
    let foo = crate::test_roots::local(Name::new("Foo"));
    let bound = Ty::Interface(
        foo,
        Box::new([Ty::union(vec![Ty::type_var("T"), Ty::int()])]),
        Box::new([]),
    );
    ctx.var_bounds
        .insert(ParamTy::new(0, Name::new("T")), vec![bound.clone()]);

    assert!(ctx.is_subtype(&Ty::type_var("T"), &bound));
    assert!(!ctx.is_subtype(&Ty::type_var("T"), &Ty::int()));
    let _ = ctx.normalize(&bound);
}

#[test]
fn nested_union_member_recursion_renders_totally() {
    let mut ctx = Ctx::default();
    ctx.aliases.insert(
        qtn("A"),
        union(vec![Ty::string(), list(union(vec![alias("A"), Ty::int()]))]),
    );
    let n = ctx.normalize(&alias("A"));
    assert!(ctx.equivalent(&alias("A"), &n));
    assert_eq!(ctx.normalize(&n), n, "idempotent");
    assert!(!ctx.equivalent(&alias("A"), &Ty::int()));
}

#[test]
fn unguarded_mu_member_is_not_vacuously_absorbing() {
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![alias("A"), list(alias("A"))]));
    assert!(
        !ctx.equivalent(&union(vec![Ty::string(), alias("A")]), &alias("A")),
        "string was unsoundly absorbed into the non-contractive mu"
    );
}

#[test]
fn projection_qualifier_on_cycle_terminates() {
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
    assert!(ctx.equivalent(&alias("A"), &n));
}

#[test]
fn map_value_union_recursion_renders_totally() {
    let mut ctx = Ctx::default();
    ctx.aliases.insert(
        qtn("J"),
        union(vec![
            Ty::int(),
            map_ty(Ty::string(), union(vec![alias("J"), Ty::null()])),
        ]),
    );
    let n = ctx.normalize(&alias("J"));
    assert!(ctx.equivalent(&alias("J"), &n));
    assert_eq!(ctx.normalize(&n), n, "idempotent");
    assert!(!ctx.equivalent(&alias("J"), &Ty::int()));
}

#[test]
fn unguarded_mu_member_does_not_absorb_siblings() {
    let mut ctx = Ctx::default();
    ctx.aliases
        .insert(qtn("A"), union(vec![alias("A"), list(alias("A"))]));
    let u = union(vec![Ty::string(), alias("A")]);
    assert!(ctx.is_subtype(&Ty::string(), &u));
    assert!(!ctx.equivalent(&u, &alias("A")));
    assert!(ctx.equivalent(&u, &union(vec![Ty::string(), list(alias("A"))])));
}

#[test]
fn overlapping_recursive_types_are_not_disjoint() {
    let mut ctx = Ctx::default();
    int_list_alias(&mut ctx, "A");
    assert!(ctx.is_subtype(&list(alias("A")), &alias("A")));
    assert!(!ctx.definitely_disjoint(&alias("A"), &list(alias("A"))));
    let d = union(vec![Ty::bool(), list(alias("A"))]);
    assert!(!ctx.definitely_disjoint(&alias("A"), &d));
    assert_eq!(ctx.constant_equality(&alias("A"), &d), None);
}

#[test]
fn unguarded_mu_disjointness_terminates_conservatively() {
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
    let mut ctx = Ctx::default();
    let null = || Ty::Null;
    ctx.aliases.insert(
        qtn("A"),
        union(vec![Ty::int(), list(union(vec![alias("A"), null()]))]),
    );
    let a = alias("A");
    assert!(ctx.equivalent(&a, &a));
    let rendered = ctx.normalize(&a);
    assert!(ctx.equivalent(&a, &rendered));
    assert_eq!(ctx.normalize(&rendered), rendered, "idempotent");
}

#[test]
fn single_variant_enum_union_is_idempotent() {
    let mut ctx = Ctx::default();
    ctx.enums.insert(qtn("E"), vec![Name::new("A")]);
    let v = variant("E", "A");
    let vv = union(vec![v.clone(), v.clone()]);
    assert!(ctx.equivalent(&vv, &v));
    assert!(ctx.is_subtype(&vv, &v));
    assert!(ctx.is_subtype(&v, &vv));
    assert!(ctx.equivalent(&v, &enum_ty("E")));
    ctx.enums
        .insert(qtn("F"), vec![Name::new("X"), Name::new("Y")]);
    assert!(ctx.equivalent(
        &union(vec![variant("F", "X"), variant("F", "Y")]),
        &enum_ty("F")
    ));
}

mod branded_head {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    struct Branded<'p>(u32, std::marker::PhantomData<&'p u8>);

    fn brand<'p>(_epoch: &'p u8, id: u32) -> Branded<'p> {
        Branded(id, std::marker::PhantomData)
    }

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
        let epoch = 0u8;
        let ctx = TreeCtx {
            tree: brand(&epoch, 1),
            boxed: brand(&epoch, 2),
        };
        let alias = Ty::TypeAlias(ctx.tree);

        assert!(ctx.equivalent(&alias, &alias));
        assert!(ctx.is_subtype(&Ty::Int, &alias));
        assert!(!ctx.equivalent(&alias, &Ty::Int));
        let unfolded = Ty::Union(Box::new([
            Ty::Int,
            Ty::Class(ctx.boxed, Box::new([alias.clone()])),
        ]));
        assert!(ctx.equivalent(&alias, &unfolded));
    }
}

#[test]
fn tuples_are_invariant_elementwise() {
    let ctx = Ctx::default();
    let tuple = |elements: Vec<Ty>| Ty::Tuple(elements.into());
    let narrow = tuple(vec![Ty::int(), Ty::string()]);
    let wide = tuple(vec![Ty::optional(Ty::int()), Ty::string()]);
    assert!(!ctx.is_subtype(&narrow, &wide));
    assert!(!ctx.is_subtype(&wide, &narrow));
    let literal = tuple(vec![lit_int(1), Ty::string()]);
    assert!(!ctx.is_subtype(&literal, &narrow));
    let spelled = tuple(vec![union(vec![lit_int(5), Ty::int()]), Ty::string()]);
    assert!(ctx.equivalent(&spelled, &narrow));
    assert!(ctx.is_subtype(&spelled, &narrow));
    assert!(ctx.is_subtype(&narrow, &union(vec![narrow.clone(), Ty::int()])));
    assert!(!ctx.is_subtype(&narrow, &union(vec![wide.clone(), Ty::int()])));
}

#[test]
fn distinct_tuple_arms_do_not_absorb() {
    let ctx = Ctx::default();
    let tuple = |elements: Vec<Ty>| Ty::Tuple(elements.into());
    let narrow = tuple(vec![Ty::int()]);
    let wide = tuple(vec![Ty::optional(Ty::int())]);
    let both = union(vec![narrow.clone(), wide.clone()]);
    match ctx.normalize(&both) {
        Ty::Union(members) => assert_eq!(members.len(), 2, "{members:?}"),
        other => panic!("`(int,) | (int?,)` collapsed to {other:?}"),
    }
    assert!(!ctx.equivalent(&both, &wide));
    assert!(!ctx.equivalent(&both, &narrow));
    let spelled = tuple(vec![union(vec![lit_int(5), Ty::int()])]);
    assert!(ctx.equivalent(&union(vec![narrow.clone(), spelled]), &narrow));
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
    assert!(!ctx.is_subtype(&product, &distributed));
    assert!(!ctx.is_subtype(&distributed, &product));
    assert!(!ctx.equivalent(&product, &distributed));
    assert!(!ctx.is_subtype(
        &class1("Box", product.clone()),
        &class1("Box", distributed.clone())
    ));
    let correlated = union(vec![
        tuple(vec![Ty::int(), Ty::string()]),
        tuple(vec![Ty::string(), Ty::int()]),
    ]);
    let joined = tuple(vec![
        union(vec![Ty::int(), Ty::string()]),
        union(vec![Ty::int(), Ty::string()]),
    ]);
    assert!(!ctx.is_subtype(&correlated, &joined));
    assert!(!ctx.is_subtype(&joined, &correlated));
    let nested = tuple(vec![
        tuple(vec![union(vec![Ty::int(), Ty::string()])]),
        Ty::bool(),
    ]);
    let nested_distributed = union(vec![
        tuple(vec![tuple(vec![Ty::int()]), Ty::bool()]),
        tuple(vec![tuple(vec![Ty::string()]), Ty::bool()]),
    ]);
    assert!(!ctx.is_subtype(&nested, &nested_distributed));
    assert!(!ctx.is_subtype(&nested_distributed, &nested));
    assert!(!ctx.is_subtype(&Ty::int(), &tuple(vec![Ty::int()])));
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

    assert_eq!(
        own.normalize(&written),
        union(vec![Ty::String, class("A"), class("B"), list(class("C"))])
    );
    assert_eq!(
        reversed.normalize(&written),
        union(vec![Ty::String, class("B"), class("A"), list(class("C"))])
    );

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

    assert!(reversed.equivalent(&written, &own.normalize(&written)));
    assert!(reversed.is_subtype(&class("A"), &written));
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
        Relation::Arbitrary(_, never) => match never {},
    };

    let (a, b) = (head("p", &[], "Apple"), head("p", &[], "Berry"));
    assert_eq!(known(&a, &b), std::cmp::Ordering::Less);
    let (outer, inner) = (head("p", &[], "Zed"), head("p", &["inner"], "Apple"));
    assert_eq!(known(&outer, &inner), std::cmp::Ordering::Less);
    assert_eq!(known(&a, &a), std::cmp::Ordering::Equal);

    let (p, q) = (head("p", &[], "Apple"), head("q", &[], "Apple"));
    assert_eq!(
        known(&p, &q),
        crate::test_roots::root("q").cmp(&crate::test_roots::root("p"))
    );
    assert_eq!(known(&p, &q), known(&q, &p).reverse());
}

struct Ranked {
    inner: Ctx,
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

    fn back(&self, ty: &Ty) -> Ty {
        ty.map_heads(&mut |h: &DeclName| {
            self.spelled
                .iter()
                .find(|(_, n)| n == h)
                .map_or_else(|| h.clone(), |(l, _)| qtn(l))
        })
    }
}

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
    let spelled_qz = bail_probe("Q", "Z", Ty::Null);
    let spelled_zq = bail_probe("Z", "Q", Ty::Null);
    assert_eq!(spelled_qz, spelled_zq);
    assert_eq!(first_class_member(&spelled_qz), class("Z"));
}

#[test]
fn mu_bail_fallback_is_in_written_order() {
    let spelled_qz = bail_probe("Q", "Z", lit_bool(false));
    let spelled_zq = bail_probe("Z", "Q", lit_bool(false));
    assert_eq!(spelled_qz, spelled_zq);
    assert_eq!(
        first_class_member(&spelled_qz),
        class("Z"),
        "{spelled_qz:?}"
    );
}

#[test]
fn in_written_order_ignores_the_heads_own_order_in_nested_unions() {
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

use baml_base::LangRoots;

use crate::{
    Interface, ParamTy, Ty,
    unify::{
        AliasEquivCtx, EnumVariants, MAX_UNIFY_DEPTH, Overlap, TypeBindings, chase_var,
        contains_bound_typevar, is_literal_subtype, nf, try_expand_alias_head, unify_into,
        var_under_union_with_aliases,
    },
};

pub type TypeVarBoundsMap = rustc_hash::FxHashMap<ParamTy, Vec<Interface>>;

pub type ImplementsOracle<'a> = &'a dyn Fn(&Ty, &Interface) -> bool;

pub struct PatternOverlapEnv<'a> {
    pub vars: &'a [ParamTy],
    pub bounds: &'a TypeVarBoundsMap,
    pub aliases: &'a dyn crate::unify::AliasMap,
    pub lang: LangRoots,
    pub enum_variants: EnumVariants<'a>,
    pub implements: ImplementsOracle<'a>,
}

impl PatternOverlapEnv<'_> {
    pub fn alias_ctx(&self) -> AliasEquivCtx<'_> {
        AliasEquivCtx {
            aliases: self.aliases,
            lang: self.lang,
            tuple_elements: crate::unify::TupleElements::StopAtDisjoint,
        }
    }
}

pub fn pattern_overlap(pat: &Ty, member: &Ty, env: &PatternOverlapEnv<'_>) -> Overlap {
    pattern_overlap_at(pat, member, env, 0)
}

fn pattern_overlap_at(pat: &Ty, member: &Ty, env: &PatternOverlapEnv<'_>, depth: usize) -> Overlap {
    if depth >= MAX_UNIFY_DEPTH {
        return Overlap::Unknown;
    }
    let aliases = env.alias_ctx();
    let pat_expanded = try_expand_alias_head(pat, &aliases);
    let member_expanded = try_expand_alias_head(member, &aliases);
    if matches!(pat_expanded, Some(Ty::Error)) || matches!(member_expanded, Some(Ty::Error)) {
        return Overlap::No;
    }
    let (Some(pat), Some(member)) = (pat_expanded, member_expanded) else {
        return Overlap::Unknown;
    };
    let pat = nf(&pat, env.enum_variants);
    let member = nf(&member, env.enum_variants);
    let (pats, members) = (union_members(&pat), union_members(&member));
    if let ([p], [m]) = (pats, members) {
        return pattern_pair_overlap(p, m, env);
    }
    let mut result = Overlap::No;
    for p in pats {
        for m in members {
            match pattern_overlap_at(p, m, env, depth + 1) {
                Overlap::Yes => return Overlap::Yes,
                Overlap::Unknown => result = Overlap::Unknown,
                Overlap::No => {}
            }
        }
    }
    result
}

fn union_members(ty: &Ty) -> &[Ty] {
    match ty {
        Ty::Union(members) => members,
        other => std::slice::from_ref(other),
    }
}

fn pattern_pair_overlap(pat: &Ty, member: &Ty, env: &PatternOverlapEnv<'_>) -> Overlap {
    debug_assert!(
        !matches!(pat, Ty::Union(..)) && !matches!(member, Ty::Union(..)),
        "pair sides are decomposed union members, never unions themselves"
    );
    if matches!(pat, Ty::Never) || matches!(member, Ty::Never) {
        return Overlap::No;
    }
    if matches!(pat, Ty::Unknown) || matches!(member, Ty::Unknown) {
        return Overlap::Yes;
    }
    let bare_rigid = |t: &Ty| matches!(t, Ty::TypeVar(n) if env.vars.contains(n));
    if (bare_rigid(pat) && matches!(member, Ty::Interface(..)))
        || (matches!(pat, Ty::Interface(..)) && bare_rigid(member))
    {
        return Overlap::Yes;
    }
    let mut bindings = TypeBindings::default();
    let mut result = unify_into(pat, member, env.vars, &env.alias_ctx(), &mut bindings);
    if result == Overlap::No {
        result = pattern_atom_meet(pat, member, env);
        bindings.clear();
    }
    if result != Overlap::No && pattern_bounds_refute(pat, member, &bindings, env) {
        return Overlap::No;
    }
    result
}

fn pattern_atom_meet(pat: &Ty, member: &Ty, env: &PatternOverlapEnv<'_>) -> Overlap {
    if is_literal_subtype(pat, member) || is_literal_subtype(member, pat) {
        return Overlap::Yes;
    }
    match (pat, member) {
        (Ty::Error, _) | (_, Ty::Error) => Overlap::No,
        (Ty::Unknown, _) | (_, Ty::Unknown) => Overlap::Yes,
        (Ty::AssociatedTypeProjection { .. }, _) | (_, Ty::AssociatedTypeProjection { .. }) => {
            Overlap::Yes
        }
        (Ty::Interface(..), Ty::Interface(..)) => Overlap::Yes,
        (iface @ Ty::Interface(..), other) | (other, iface @ Ty::Interface(..)) => {
            interface_membership_overlap(iface, other, env)
        }
        (Ty::Function { .. }, Ty::Function { .. }) => Overlap::Yes,
        (Ty::Union(..), _) | (_, Ty::Union(..)) => Overlap::Unknown,
        (
            Ty::Class(..)
            | Ty::List(..)
            | Ty::Map { .. }
            | Ty::Tuple(..)
            | Ty::Future(..)
            | Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Uint8Array
            | Ty::Literal(..)
            | Ty::Enum(..)
            | Ty::EnumVariant(..)
            | Ty::Function { .. }
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst
            | Ty::TypeAlias(..)
            | Ty::GenericTypeAlias(..)
            | Ty::TypeVar(..)
            | Ty::Never,
            _,
        ) => Overlap::No,
    }
}

fn interface_membership_overlap(iface: &Ty, other: &Ty, env: &PatternOverlapEnv<'_>) -> Overlap {
    let constraint = iface
        .as_interface()
        .unwrap_or_else(|| unreachable!("caller matched `Ty::Interface`"));
    let realized = |t: &Ty| crate::RealizedTy::try_from(t).is_ok();
    if matches!(other, Ty::Literal(..) | Ty::EnumVariant(..))
        || !realized(other)
        || !constraint.tys().all(realized)
    {
        return Overlap::Yes;
    }
    if (env.implements)(other, &constraint) {
        Overlap::Yes
    } else {
        Overlap::No
    }
}

fn pattern_bounds_refute(
    pat: &Ty,
    member: &Ty,
    bindings: &TypeBindings,
    env: &PatternOverlapEnv<'_>,
) -> bool {
    if bindings.is_empty() {
        return false;
    }
    let witnesses: TypeBindings = env
        .vars
        .iter()
        .map(|name| {
            (
                name.clone(),
                chase_var(&Ty::TypeVar(name.clone()), env.vars, bindings),
            )
        })
        .collect();
    let aliases = env.alias_ctx();
    for name in env.vars {
        let Some(bounds) = env.bounds.get(name) else {
            continue;
        };
        if bounds.is_empty() {
            continue;
        }
        if var_under_union_with_aliases(name, pat, &aliases)
            || var_under_union_with_aliases(name, member, &aliases)
        {
            continue;
        }
        let witness = &witnesses[name];
        if contains_bound_typevar(witness, env.vars) {
            continue;
        }
        if matches!(witness, Ty::Union(..) | Ty::Interface(..)) {
            return true;
        }
        if crate::RealizedTy::try_from(witness).is_err() {
            continue;
        }
        for bound in bounds {
            let bound = bound.map_tys(|t| crate::unify::substitute_ty(t, &witnesses));
            if bound.tys().all(|t| crate::RealizedTy::try_from(t).is_ok())
                && !(env.implements)(witness, &bound)
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use baml_base::{Literal, Name};

    use super::*;
    use crate::DeclName;

    fn param(name: &str) -> ParamTy {
        ParamTy::new(0, Name::new(name))
    }

    fn params(vars: &[&str]) -> Vec<ParamTy> {
        vars.iter().map(|name| param(name)).collect()
    }

    fn interface(name: &str, args: Vec<Ty>) -> Ty {
        Ty::Interface(
            crate::test_roots::local(Name::new(name)),
            args.into(),
            Box::new([]),
        )
    }

    fn int_literal(n: i64) -> Ty {
        Ty::Literal(Literal::Int(n), crate::Freshness::Regular)
    }

    fn bool_literal(b: bool) -> Ty {
        Ty::Literal(Literal::Bool(b), crate::Freshness::Regular)
    }

    fn enum_ty(name: &str) -> Ty {
        Ty::Enum(crate::test_roots::local(Name::new(name)))
    }

    fn enum_variant(enum_name: &str, variant: &str) -> Ty {
        Ty::EnumVariant(
            crate::test_roots::local(Name::new(enum_name)),
            Name::new(variant),
        )
    }

    fn never() -> Ty {
        Ty::Never
    }

    fn stub_enum_variants(qtn: &DeclName) -> Option<Vec<Name>> {
        (qtn.name().as_str() == "Cmp")
            .then(|| vec![Name::new("Less"), Name::new("Equal"), Name::new("More")])
    }

    fn class1(name: &str, arg: Ty) -> Ty {
        Ty::Class(crate::test_roots::local(Name::new(name)), Box::new([arg]))
    }

    fn class2(name: &str, a: Ty, b: Ty) -> Ty {
        Ty::Class(crate::test_roots::local(Name::new(name)), Box::new([a, b]))
    }

    fn type_alias(name: &str) -> Ty {
        Ty::TypeAlias(crate::test_roots::local(Name::new(name)))
    }

    fn constraint(name: &str) -> Interface {
        Interface::new(
            crate::test_roots::local(Name::new(name)),
            Box::new([]),
            Box::new([]),
        )
    }

    fn fn_returning(ret: Ty) -> Ty {
        Ty::Function {
            params: Box::new([]),
            ret: Box::new(ret),
            throws: Box::new(never()),
        }
    }

    fn projection(base: Ty, iface: &str, member: &str) -> Ty {
        Ty::AssociatedTypeProjection {
            base: Box::new(base),
            interface: Box::new(constraint(iface)),
            member: Name::new(member),
        }
    }

    fn pattern_overlap_with(
        pat: &Ty,
        member: &Ty,
        vars: &[ParamTy],
        bounds: &TypeVarBoundsMap,
        aliases: &std::collections::HashMap<DeclName, Ty>,
        implements: ImplementsOracle<'_>,
    ) -> Overlap {
        pattern_overlap(
            pat,
            member,
            &PatternOverlapEnv {
                lang: crate::test_roots::lang(),
                vars,
                bounds,
                aliases,
                enum_variants: &stub_enum_variants,
                implements,
            },
        )
    }

    fn pattern_overlap_plain(pat: &Ty, member: &Ty, vars: &[ParamTy]) -> Overlap {
        pattern_overlap_with(
            pat,
            member,
            vars,
            &TypeVarBoundsMap::default(),
            &std::collections::HashMap::default(),
            &|_, _| false,
        )
    }

    #[test]
    fn pattern_overlap_same_var_is_reflexively_yes() {
        let vars = params(&["T"]);
        let t = Ty::type_var("T");
        assert_eq!(pattern_overlap_plain(&t, &t, &vars), Overlap::Yes);
    }

    #[test]
    fn pattern_overlap_var_vs_concrete_is_possible_both_directions() {
        let vars = params(&["T"]);
        let t = Ty::type_var("T");
        assert_eq!(pattern_overlap_plain(&t, &Ty::int(), &vars), Overlap::Yes);
        assert_eq!(pattern_overlap_plain(&Ty::int(), &t, &vars), Overlap::Yes);
    }

    #[test]
    fn pattern_overlap_var_vs_ctor_carrying_var_is_possible() {
        let vars = params(&["T", "U"]);
        assert_eq!(
            pattern_overlap_plain(&Ty::type_var("T"), &class1("Box", Ty::type_var("U")), &vars),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_binding_consistency_across_positions() {
        let vars = params(&["T"]);
        let pat = class2("Pair", Ty::type_var("T"), Ty::type_var("T"));
        assert_eq!(
            pattern_overlap_plain(&pat, &class2("Pair", Ty::int(), Ty::string()), &vars),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_plain(&pat, &class2("Pair", Ty::int(), Ty::int()), &vars),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_vars_are_shared_by_name_across_sides() {
        let vars = params(&["T"]);
        let t = || Ty::type_var("T");
        assert_eq!(
            pattern_overlap_plain(
                &class2("Pair", t(), Ty::string()),
                &class2("Pair", t(), t()),
                &vars
            ),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_plain(
                &class2("Pair", Ty::int(), t()),
                &class2("Pair", t(), Ty::string()),
                &vars
            ),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_ground_mismatch_is_no() {
        let vars = params(&["T"]);
        assert_eq!(
            pattern_overlap_plain(&Ty::int(), &Ty::string(), &vars),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_plain(
                &class1("Box", Ty::int()),
                &class1("Box", Ty::string()),
                &vars
            ),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_literal_meets_base_at_top_level_only() {
        let vars = params(&["T"]);
        assert_eq!(
            pattern_overlap_plain(&int_literal(1), &Ty::int(), &vars),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_plain(&Ty::int(), &int_literal(1), &vars),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_plain(
                &class1("Box", int_literal(1)),
                &class1("Box", Ty::int()),
                &vars
            ),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_enum_variant_meets_its_enum_only() {
        let vars = params(&[]);
        assert_eq!(
            pattern_overlap_plain(&enum_variant("Color", "Red"), &enum_ty("Color"), &vars),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_plain(&enum_variant("Color", "Red"), &enum_ty("Other"), &vars),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_union_decomposes_by_intersection() {
        let vars = params(&["T"]);
        assert_eq!(
            pattern_overlap_plain(
                &Ty::union([Ty::type_var("T"), Ty::int()]),
                &Ty::string(),
                &vars
            ),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_plain(&Ty::union([Ty::int(), Ty::bool()]), &Ty::string(), &vars),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_plain(
                &Ty::string(),
                &Ty::union([Ty::type_var("T"), Ty::int()]),
                &vars
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_never_overlaps_nothing() {
        let vars = params(&["T"]);
        assert_eq!(
            pattern_overlap_plain(&never(), &Ty::type_var("T"), &vars),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_plain(&Ty::type_var("T"), &never(), &vars),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_plain(&never(), &never(), &vars),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_unknown_top_type_meets_everything() {
        let vars = params(&[]);
        let unknown = Ty::Unknown;
        assert_eq!(
            pattern_overlap_plain(&unknown, &Ty::int(), &vars),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_bounded_var_meets_unknown_member() {
        let vars = params(&["T"]);
        let unknown = Ty::Unknown;
        let mut bounds = TypeVarBoundsMap::default();
        bounds.insert(param("T"), vec![constraint("I")]);
        let aliases = std::collections::HashMap::default();
        assert_eq!(
            pattern_overlap_with(
                &Ty::type_var("T"),
                &unknown,
                &vars,
                &bounds,
                &aliases,
                &|_, _| false,
            ),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_with(
                &class1("Box", Ty::type_var("T")),
                &class1("Box", unknown),
                &vars,
                &bounds,
                &aliases,
                &|_, _| false,
            ),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_bounded_var_meets_existential_member() {
        let vars = params(&["T"]);
        let mut bounds = TypeVarBoundsMap::default();
        bounds.insert(param("T"), vec![constraint("I")]);
        let aliases = std::collections::HashMap::default();
        assert_eq!(
            pattern_overlap_with(
                &Ty::type_var("T"),
                &interface("J", vec![]),
                &vars,
                &bounds,
                &aliases,
                &|_, _| false,
            ),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_with(
                &interface("J", vec![]),
                &Ty::type_var("T"),
                &vars,
                &bounds,
                &aliases,
                &|_, _| false,
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_error_sentinel_overlaps_nothing() {
        let vars = params(&["T"]);
        let error = Ty::Error;
        assert_eq!(
            pattern_overlap_plain(&error, &Ty::type_var("T"), &vars),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_projection_is_conservatively_possible() {
        let vars = params(&["T"]);
        let proj = projection(Ty::type_var("T"), "Iter", "Item");
        assert_eq!(
            pattern_overlap_plain(&proj, &Ty::int(), &vars),
            Overlap::Yes
        );
        assert_eq!(pattern_overlap_plain(&proj, &proj, &vars), Overlap::Yes);
    }

    #[test]
    fn pattern_overlap_bound_refutes_pinned_witness() {
        let vars = params(&["T"]);
        let mut bounds = TypeVarBoundsMap::default();
        bounds.insert(param("T"), vec![constraint("I")]);
        let aliases = std::collections::HashMap::default();
        assert_eq!(
            pattern_overlap_with(
                &Ty::type_var("T"),
                &Ty::int(),
                &vars,
                &bounds,
                &aliases,
                &|_, _| false,
            ),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_with(
                &Ty::type_var("T"),
                &Ty::int(),
                &vars,
                &bounds,
                &aliases,
                &|_, _| true,
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_bound_on_unpinned_witness_is_assumed_satisfiable() {
        let vars = params(&["T", "U"]);
        let mut bounds = TypeVarBoundsMap::default();
        bounds.insert(param("T"), vec![constraint("I")]);
        assert_eq!(
            pattern_overlap_with(
                &Ty::type_var("T"),
                &class1("Box", Ty::type_var("U")),
                &vars,
                &bounds,
                &std::collections::HashMap::default(),
                &|_, _| false,
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_bounded_var_cannot_realize_to_union_or_existential() {
        let vars = params(&["T"]);
        let mut bounds = TypeVarBoundsMap::default();
        bounds.insert(param("T"), vec![constraint("I")]);
        let aliases = std::collections::HashMap::default();
        let always = |_: &Ty, _: &Interface| true;
        assert_eq!(
            pattern_overlap_with(
                &class1("Box", Ty::type_var("T")),
                &class1("Box", Ty::union([Ty::int(), Ty::string()])),
                &vars,
                &bounds,
                &aliases,
                &always,
            ),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_with(
                &class1("Box", Ty::type_var("T")),
                &class1("Box", interface("J", vec![])),
                &vars,
                &bounds,
                &aliases,
                &always,
            ),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_union_cover_binding_is_not_refuted() {
        let vars = params(&["T"]);
        let mut bounds = TypeVarBoundsMap::default();
        bounds.insert(param("T"), vec![constraint("I")]);
        assert_eq!(
            pattern_overlap_with(
                &class1("Box", Ty::union([Ty::list(Ty::type_var("T")), Ty::int()])),
                &class1("Box", Ty::union([Ty::list(Ty::string()), Ty::int()])),
                &vars,
                &bounds,
                &std::collections::HashMap::default(),
                &|_, _| false,
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_membership_refutes_only_fully_realized_pairs() {
        let vars = params(&["T"]);
        let bounds = TypeVarBoundsMap::default();
        let aliases = std::collections::HashMap::default();
        let iface = interface("I", vec![]);
        assert_eq!(
            pattern_overlap_with(
                &iface,
                &crate::test_roots::class("Foo"),
                &vars,
                &bounds,
                &aliases,
                &|_, _| false
            ),
            Overlap::No
        );
        assert_eq!(
            pattern_overlap_with(
                &iface,
                &crate::test_roots::class("Foo"),
                &vars,
                &bounds,
                &aliases,
                &|_, _| true
            ),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_with(
                &iface,
                &class1("Box", Ty::type_var("T")),
                &vars,
                &bounds,
                &aliases,
                &|_, _| false
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_existential_pairs_are_always_possible() {
        let vars = params(&[]);
        assert_eq!(
            pattern_overlap_plain(
                &interface("I", vec![Ty::int()]),
                &interface("I", vec![Ty::string()]),
                &vars
            ),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_plain(&interface("I", vec![]), &interface("J", vec![]), &vars),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_function_types_meet_conservatively_at_top_level() {
        let vars = params(&[]);
        assert_eq!(
            pattern_overlap_plain(&fn_returning(Ty::int()), &fn_returning(Ty::string()), &vars),
            Overlap::Yes
        );
        assert_eq!(
            pattern_overlap_plain(
                &class1("Box", fn_returning(Ty::int())),
                &class1("Box", fn_returning(Ty::string())),
                &vars
            ),
            Overlap::No
        );
    }

    #[test]
    fn pattern_overlap_alias_under_union_decomposes() {
        let vars = params(&[]);
        let mut aliases = std::collections::HashMap::default();
        aliases.insert(
            crate::test_roots::local(Name::new("A")),
            Ty::union([Ty::int(), Ty::string()]),
        );
        assert_eq!(
            pattern_overlap_with(
                &Ty::string(),
                &Ty::union([type_alias("A"), crate::test_roots::class("Foo")]),
                &vars,
                &TypeVarBoundsMap::default(),
                &aliases,
                &|_, _| false,
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn pattern_overlap_cyclic_alias_degrades_to_unknown() {
        let vars = params(&[]);
        let mut aliases = std::collections::HashMap::default();
        aliases.insert(
            crate::test_roots::local(Name::new("A")),
            Ty::union([Ty::int(), type_alias("B")]),
        );
        aliases.insert(
            crate::test_roots::local(Name::new("B")),
            Ty::union([Ty::bool(), type_alias("A")]),
        );
        assert_eq!(
            pattern_overlap_with(
                &Ty::string(),
                &type_alias("A"),
                &vars,
                &TypeVarBoundsMap::default(),
                &aliases,
                &|_, _| false,
            ),
            Overlap::Unknown
        );
    }

    #[test]
    fn pattern_overlap_normalizes_inputs_before_comparing() {
        let vars = params(&[]);
        assert_eq!(
            pattern_overlap_plain(
                &class1("Bar", Ty::union([bool_literal(true), bool_literal(false)])),
                &class1("Bar", Ty::bool()),
                &vars
            ),
            Overlap::Yes
        );
    }

    #[derive(Default)]
    struct TestGenericAliasMap {
        aliases: std::collections::HashMap<DeclName, Ty>,
        generic_aliases: std::collections::HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    }

    impl crate::unify::AliasMap for TestGenericAliasMap {
        fn get(&self, name: &DeclName) -> Option<&Ty> {
            self.aliases.get(name)
        }

        fn get_generic(&self, name: &DeclName) -> Option<(&[ParamTy], &Ty)> {
            self.generic_aliases
                .get(name)
                .map(|(params, body)| (params.as_slice(), body))
        }
    }

    #[test]
    fn pattern_overlap_union_hidden_in_generic_alias_is_not_refuted() {
        let vars = params(&["T"]);
        let t = param("T");
        let mut bounds = TypeVarBoundsMap::default();
        bounds.insert(t.clone(), vec![constraint("I")]);

        let u_name = crate::test_roots::local(Name::new("U"));
        let mut aliases = TestGenericAliasMap::default();
        aliases.generic_aliases.insert(
            u_name.clone(),
            (
                vec![t],
                Ty::union([class1("Box", Ty::type_var("T")), class1("Box", Ty::Unknown)]),
            ),
        );

        let pat = class1(
            "Wrap",
            Ty::GenericTypeAlias(u_name, Box::new([Ty::type_var("T")])),
        );
        let member = class1(
            "Wrap",
            Ty::union([class1("Box", Ty::int()), class1("Box", Ty::Unknown)]),
        );
        assert_eq!(
            pattern_overlap(
                &pat,
                &member,
                &PatternOverlapEnv {
                    lang: crate::test_roots::lang(),
                    vars: &vars,
                    bounds: &bounds,
                    aliases: &aliases,
                    enum_variants: &stub_enum_variants,
                    implements: &|_, _| false,
                },
            ),
            Overlap::Yes
        );
    }
}

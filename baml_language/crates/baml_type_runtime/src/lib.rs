#[cfg(test)]
use baml_type::Name;
use baml_type::{FunctionParamTy, Head, HeadDisplay, ParamTy, Ty, normalize::TypeContext};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Copy)]
struct InferOpts<'a> {
    allow_typevar_actuals: bool,
    rigid: Option<&'a ParamTy>,
}

impl InferOpts<'_> {
    const COMPILE_TIME: Self = InferOpts {
        allow_typevar_actuals: false,
        rigid: None,
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variance {
    Covariant,
    Contravariant,
    Invariant,
}

impl Variance {
    fn compose(self, inner: Variance) -> Variance {
        match (self, inner) {
            (Variance::Invariant, _) | (_, Variance::Invariant) => Variance::Invariant,
            (Variance::Covariant, v) => v,
            (Variance::Contravariant, Variance::Covariant) => Variance::Contravariant,
            (Variance::Contravariant, Variance::Contravariant) => Variance::Covariant,
        }
    }
}

#[derive(Clone, Debug)]
pub struct InferError {
    pub var: ParamTy,
    pub message: String,
}

pub struct InferenceConstraints<N: Head = baml_type::DeclName> {
    vars: FxHashMap<ParamTy, Vec<(Variance, Ty<N>)>>,
}

impl<N: Head> Default for InferenceConstraints<N> {
    fn default() -> Self {
        Self {
            vars: FxHashMap::default(),
        }
    }
}

impl<N: Head> InferenceConstraints<N> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, formal: &Ty<N>, actual: &Ty<N>, ctx: &impl TypeContext<N>) {
        collect(
            formal,
            actual,
            Variance::Covariant,
            &mut self.vars,
            InferOpts::COMPILE_TIME,
            ctx,
        );
    }

    fn record_with(
        &mut self,
        formal: &Ty<N>,
        actual: &Ty<N>,
        opts: InferOpts<'_>,
        ctx: &impl TypeContext<N>,
    ) {
        collect(
            formal,
            actual,
            Variance::Covariant,
            &mut self.vars,
            opts,
            ctx,
        );
    }

    fn solve_best_effort(&self) -> FxHashMap<ParamTy, Ty<N>> {
        let mut out = FxHashMap::default();
        for (name, occ) in &self.vars {
            let mut acc: Option<Ty<N>> = None;
            for (_, ty) in occ {
                acc = Some(match acc {
                    None => ty.clone(),
                    Some(prev) => union_ty(&prev, ty),
                });
            }
            if let Some(ty) = acc {
                out.insert(name.clone(), ty);
            }
        }
        out
    }

    pub fn solve(&self, ctx: &impl TypeContext<N>) -> Result<FxHashMap<ParamTy, Ty<N>>, InferError>
    where
        N: HeadDisplay,
    {
        let mut out = FxHashMap::default();
        for (name, occ) in &self.vars {
            if let Some(ty) = solve_var(name, occ, ctx)? {
                out.insert(name.clone(), ty);
            }
        }
        Ok(out)
    }
}

fn solve_var<N: Head + HeadDisplay>(
    param: &ParamTy,
    occ: &[(Variance, Ty<N>)],
    ctx: &impl TypeContext<N>,
) -> Result<Option<Ty<N>>, InferError> {
    let mut lowers: Vec<&Ty<N>> = Vec::new();
    let mut uppers: Vec<&Ty<N>> = Vec::new();
    let mut equals: Vec<&Ty<N>> = Vec::new();
    for (variance, ty) in occ {
        match variance {
            Variance::Covariant => lowers.push(ty),
            Variance::Contravariant => uppers.push(ty),
            Variance::Invariant => equals.push(ty),
        }
    }

    let fail = |msg: String| {
        Err(InferError {
            var: param.clone(),
            message: msg,
        })
    };

    let rigid: Option<Ty<N>> = match equals.split_first() {
        None => None,
        Some((first, rest)) => {
            for other in rest {
                if !ctx.equivalent(first, other) {
                    return fail(format!(
                        "`{param}` would have to be both `{first}` and `{other}` at the same \
                         time. Because `{param}` appears inside a list, map, tuple, or class type, \
                         it has to be exactly the same type in every argument."
                    ));
                }
            }
            Some((*first).clone())
        }
    };

    let lower = join_all(&lowers);
    let upper = meet_all(param, &uppers, ctx)?;

    match rigid {
        Some(eq) => {
            if let Some(l) = &lower
                && !ctx.is_subtype(l, &eq)
            {
                return fail(format!(
                    "`{param}` would have to be both `{eq}` and `{l}` at the same time: one \
                     argument fixes `{param}` to `{eq}` (where it appears inside a list, \
                     map, or class type), while another supplies a `{l}`."
                ));
            }
            for u in &uppers {
                if !ctx.is_subtype(&eq, u) {
                    return fail(format!(
                        "one argument fixes `{param}` to `{eq}` (where it appears inside a list, \
                         map, or class type), but a function argument only accepts `{u}` for \
                         `{param}`, and a `{eq}` is not a `{u}`."
                    ));
                }
            }
            Ok(Some(eq))
        }
        None => match (lower, upper) {
            (Some(l), Some(u)) => {
                if !ctx.is_subtype(&l, &u) {
                    return fail(format!(
                        "`{param}` can't satisfy every argument at once: one argument supplies a \
                         `{l}` for `{param}`, while a function argument only accepts `{u}` for \
                         `{param}`, and a `{l}` is not a `{u}`."
                    ));
                }
                Ok(Some(l))
            }
            (Some(l), None) => Ok(Some(l)),
            (None, Some(u)) => Ok(Some(u)),
            (None, None) => Ok(None),
        },
    }
}

fn join_all<N: Head>(tys: &[&Ty<N>]) -> Option<Ty<N>> {
    let mut acc: Option<Ty<N>> = None;
    for ty in tys {
        acc = Some(match acc {
            None => (*ty).clone(),
            Some(prev) => union_ty(&prev, ty),
        });
    }
    acc
}

fn meet_all<N: Head + HeadDisplay>(
    param: &ParamTy,
    tys: &[&Ty<N>],
    ctx: &impl TypeContext<N>,
) -> Result<Option<Ty<N>>, InferError> {
    let mut acc: Option<Ty<N>> = None;
    for ty in tys {
        acc = Some(match acc {
            None => (*ty).clone(),
            Some(prev) => meet_ty(&prev, ty, ctx),
        });
    }
    if let Some(m) = &acc
        && matches!(m, Ty::Never)
    {
        return Err(InferError {
            var: param.clone(),
            message: format!(
                "`{param}` can't satisfy every argument at once: two function arguments \
                 accept incompatible types for `{param}`, with no type in common."
            ),
        });
    }
    Ok(acc)
}

fn meet_ty<N: Head>(a: &Ty<N>, b: &Ty<N>, ctx: &impl TypeContext<N>) -> Ty<N> {
    if ctx.is_subtype(a, b) {
        a.clone()
    } else if ctx.is_subtype(b, a) {
        b.clone()
    } else {
        Ty::Never
    }
}

fn collect<N: Head>(
    formal: &Ty<N>,
    actual: &Ty<N>,
    variance: Variance,
    vars: &mut FxHashMap<ParamTy, Vec<(Variance, Ty<N>)>>,
    opts: InferOpts<'_>,
    ctx: &impl TypeContext<N>,
) {
    match (formal, actual) {
        (Ty::TypeVar(name), actual_ty) => {
            if opts.rigid == Some(name) {
                return;
            }
            if !opts.allow_typevar_actuals && matches!(actual_ty, Ty::TypeVar(_)) {
                return;
            }
            vars.entry(name.clone())
                .or_default()
                .push((variance, actual_ty.clone()));
        }
        (Ty::List(f), Ty::List(a)) => {
            collect(f, a, variance.compose(Variance::Invariant), vars, opts, ctx);
        }
        (
            Ty::Map {
                key: fk, value: fv, ..
            },
            Ty::Map {
                key: ak, value: av, ..
            },
        ) => {
            let inv = variance.compose(Variance::Invariant);
            collect(fk, ak, inv, vars, opts, ctx);
            collect(fv, av, inv, vars, opts, ctx);
        }
        (Ty::Union(f_members), _)
            if !f_members.iter().any(|m| matches!(m, Ty::TypeVar(_)))
                && nullable_non_null_part(formal).is_some() =>
        {
            let formal_inner = nullable_non_null_part(formal).expect("checked above");
            let actual_inner = nullable_non_null_part(actual).unwrap_or_else(|| actual.clone());
            collect(&formal_inner, &actual_inner, variance, vars, opts, ctx);
        }
        (Ty::Union(f_members), Ty::Union(a_members))
            if f_members.len() == a_members.len()
                && !f_members.iter().any(|m| matches!(m, Ty::TypeVar(_))) =>
        {
            for formal_member in f_members {
                let mut correspondents = a_members
                    .iter()
                    .filter(|a_member| heads_correspond(formal_member, a_member));
                if let (Some(actual_member), None) = (correspondents.next(), correspondents.next())
                {
                    collect(formal_member, actual_member, variance, vars, opts, ctx);
                }
            }
        }
        (Ty::Union(f_members), actual_ty)
            if !f_members.iter().any(|m| matches!(m, Ty::TypeVar(_)))
                && !matches!(actual_ty, Ty::Union(_)) =>
        {
            let mut correspondents = f_members
                .iter()
                .filter(|member| heads_correspond(member, actual_ty));
            if let (Some(member), None) = (correspondents.next(), correspondents.next()) {
                collect(member, actual_ty, variance, vars, opts, ctx);
            }
        }
        (Ty::Union(f_members), _) if f_members.iter().any(|m| matches!(m, Ty::TypeVar(_))) => {
            let tv_members: Vec<&Ty<N>> = f_members
                .iter()
                .filter(|m| matches!(m, Ty::TypeVar(_)))
                .collect();
            if let [tv] = tv_members.as_slice() {
                let concrete: Vec<&Ty<N>> = f_members
                    .iter()
                    .filter(|m| !matches!(m, Ty::TypeVar(_)))
                    .collect();
                let residual: Vec<Ty<N>> = union_atoms(actual)
                    .into_iter()
                    .filter(|atom| !concrete.iter().any(|c| covers(c, atom, ctx)))
                    .collect();
                if !residual.is_empty() {
                    let residual_ty = normalize_union_members(residual);
                    collect(tv, &residual_ty, variance, vars, opts, ctx);
                }
            }
        }
        (
            Ty::Function {
                params: fp,
                ret: fr,
                throws: fth,
                ..
            },
            Ty::Function {
                params: ap,
                ret: ar,
                throws: ath,
                ..
            },
        ) => {
            let param_variance = variance.compose(Variance::Contravariant);
            for (fp, ap) in fp.iter().zip(ap.iter()) {
                collect(&fp.ty, &ap.ty, param_variance, vars, opts, ctx);
            }
            collect(fr, ar, variance, vars, opts, ctx);
            collect(fth, ath, variance, vars, opts, ctx);
        }
        (Ty::Tuple(f_elems), Ty::Tuple(a_elems)) if f_elems.len() == a_elems.len() => {
            let inv = variance.compose(Variance::Invariant);
            for (ft, at) in f_elems.iter().zip(a_elems.iter()) {
                collect(ft, at, inv, vars, opts, ctx);
            }
        }
        (Ty::Class(fn_name, f_args), Ty::Class(an_name, a_args)) if fn_name == an_name => {
            let inv = variance.compose(Variance::Invariant);
            for (ft, at) in f_args.iter().zip(a_args.iter()) {
                collect(ft, at, inv, vars, opts, ctx);
            }
        }
        (Ty::Future(f_value, f_error), Ty::Future(a_value, a_error)) => {
            let inv = variance.compose(Variance::Invariant);
            collect(f_value, a_value, inv, vars, opts, ctx);
            collect(f_error, a_error, inv, vars, opts, ctx);
        }
        (Ty::Future(_, _), Ty::Union(members)) => {
            for member in members {
                collect(formal, member, variance, vars, opts, ctx);
            }
        }
        (Ty::Interface(fn_name, f_args, f_assoc), Ty::Interface(an_name, a_args, a_assoc))
            if fn_name == an_name =>
        {
            let inv = variance.compose(Variance::Invariant);
            for (ft, at) in f_args.iter().zip(a_args.iter()) {
                collect(ft, at, inv, vars, opts, ctx);
            }
            for (formal_name, formal_ty) in f_assoc {
                if let Some((_, actual_ty)) = a_assoc
                    .iter()
                    .find(|(actual_name, _)| actual_name == formal_name)
                {
                    collect(formal_ty, actual_ty, inv, vars, opts, ctx);
                }
            }
        }
        _ => {}
    }
}

pub fn absorbed_type_vars<N: Head>(
    formal: &Ty<N>,
    actual: &Ty<N>,
    ctx: &impl TypeContext<N>,
    out: &mut FxHashSet<ParamTy>,
) {
    match (formal, actual) {
        (Ty::Function { .. }, _) => {}
        (Ty::Union(members), _) => {
            let fixed_admits = members
                .iter()
                .filter(|member| !contains_typevar(member))
                .any(|member| covers(member, actual, ctx));
            if fixed_admits {
                for member in members {
                    type_vars_into(member, out);
                }
                return;
            }
            for member in members
                .iter()
                .filter(|member| !matches!(member, Ty::TypeVar(_)))
                .filter(|member| heads_correspond(member, actual))
            {
                absorbed_type_vars(member, actual, ctx, out);
            }
        }
        (Ty::List(f), Ty::List(a)) => absorbed_type_vars(f, a, ctx, out),
        (
            Ty::Map {
                key: fk, value: fv, ..
            },
            Ty::Map {
                key: ak, value: av, ..
            },
        ) => {
            absorbed_type_vars(fk, ak, ctx, out);
            absorbed_type_vars(fv, av, ctx, out);
        }
        (Ty::Class(fn_name, f_args), Ty::Class(an_name, a_args)) if fn_name == an_name => {
            for (f, a) in f_args.iter().zip(a_args.iter()) {
                absorbed_type_vars(f, a, ctx, out);
            }
        }
        (Ty::Future(f_value, f_error), Ty::Future(a_value, a_error)) => {
            absorbed_type_vars(f_value, a_value, ctx, out);
            absorbed_type_vars(f_error, a_error, ctx, out);
        }
        (Ty::Interface(fn_name, f_args, f_assoc), Ty::Interface(an_name, a_args, a_assoc))
            if fn_name == an_name =>
        {
            for (f, a) in f_args.iter().zip(a_args.iter()) {
                absorbed_type_vars(f, a, ctx, out);
            }
            for (formal_name, formal_ty) in f_assoc {
                if let Some((_, actual_ty)) = a_assoc
                    .iter()
                    .find(|(actual_name, _)| actual_name == formal_name)
                {
                    absorbed_type_vars(formal_ty, actual_ty, ctx, out);
                }
            }
        }
        _ => {}
    }
}

fn type_vars_into<N: Head>(ty: &Ty<N>, out: &mut FxHashSet<ParamTy>) {
    if let Ty::TypeVar(name) = ty {
        out.insert(name.clone());
    }
    ty.visit_children(&mut |child| type_vars_into(child, out));
}

fn nullable_non_null_part<N: Head>(ty: &Ty<N>) -> Option<Ty<N>> {
    let Ty::Union(members) = ty else {
        return None;
    };
    if !members.iter().any(Ty::is_null) {
        return None;
    }
    let non_null: Vec<Ty<N>> = members
        .iter()
        .filter(|member| !member.is_null())
        .cloned()
        .collect();
    match non_null.as_slice() {
        [] => None,
        [single] => Some(single.clone()),
        _ => Some(Ty::Union(non_null.into())),
    }
}

fn heads_correspond<N: Head>(formal: &Ty<N>, actual: &Ty<N>) -> bool {
    match (formal, actual) {
        (Ty::Class(f, ..), Ty::Class(a, ..)) | (Ty::Interface(f, ..), Ty::Interface(a, ..)) => {
            f == a
        }
        (Ty::List(..), Ty::List(..))
        | (Ty::Map { .. }, Ty::Map { .. })
        | (Ty::Function { .. }, Ty::Function { .. })
        | (Ty::Future(..), Ty::Future(..)) => true,
        (Ty::Tuple(f), Ty::Tuple(a)) => f.len() == a.len(),
        _ => false,
    }
}

fn union_atoms<N: Head>(actual: &Ty<N>) -> Box<[Ty<N>]> {
    match actual {
        Ty::Union(members) => members.clone(),
        other => Box::new([other.clone()]),
    }
}

fn covers<N: Head>(concrete: &Ty<N>, atom: &Ty<N>, ctx: &impl TypeContext<N>) -> bool {
    ctx.is_subtype(atom, concrete)
}

fn merge_best_effort<N: Head>(
    bindings: &mut FxHashMap<ParamTy, Ty<N>>,
    cons: &InferenceConstraints<N>,
) {
    for (name, ty) in cons.solve_best_effort() {
        bindings
            .entry(name)
            .and_modify(|existing| *existing = union_ty(existing, &ty))
            .or_insert(ty);
    }
}

pub fn infer_bindings<N: Head>(
    formal: &Ty<N>,
    actual: &Ty<N>,
    bindings: &mut FxHashMap<ParamTy, Ty<N>>,
    ctx: &impl TypeContext<N>,
) {
    let mut cons = InferenceConstraints::new();
    cons.record_with(formal, actual, InferOpts::COMPILE_TIME, ctx);
    merge_best_effort(bindings, &cons);
}

pub fn infer_value_bindings<N: Head>(
    formal: &Ty<N>,
    actual: &Ty<N>,
    bindings: &mut FxHashMap<ParamTy, Ty<N>>,
    ctx: &impl TypeContext<N>,
) {
    let mut cons = InferenceConstraints::new();
    cons.record(formal, actual, ctx);
    merge_best_effort(bindings, &cons);
}

pub fn union_ty<N: Head>(a: &Ty<N>, b: &Ty<N>) -> Ty<N> {
    normalize_union_members([a.clone(), b.clone()])
}

pub use baml_type::{
    contains_ty_where,
    unify::{bind_type_vars, normalize_union_members, substitute_ty},
};

pub fn contains_typevar<N: Head>(ty: &Ty<N>) -> bool {
    contains_ty_where(ty, &|t| matches!(t, Ty::TypeVar(_)))
}

pub fn contains_typevar_where<N: Head>(ty: &Ty<N>, pred: &dyn Fn(&ParamTy) -> bool) -> bool {
    contains_ty_where(ty, &|t| matches!(t, Ty::TypeVar(param) if pred(param)))
}

pub fn erase_typevars_matching<N: Head>(
    ty: &Ty<N>,
    should_erase: &impl Fn(&ParamTy) -> bool,
) -> Ty<N> {
    if !contains_typevar(ty) {
        return ty.clone();
    }

    match ty {
        Ty::TypeVar(name) if should_erase(name) => Ty::Unknown,
        Ty::Class(qtn, args) => Ty::Class(
            qtn.clone(),
            args.iter()
                .map(|arg| erase_typevars_matching(arg, should_erase))
                .collect(),
        ),
        Ty::GenericTypeAlias(qtn, args) => Ty::GenericTypeAlias(
            qtn.clone(),
            args.iter()
                .map(|arg| erase_typevars_matching(arg, should_erase))
                .collect(),
        ),
        Ty::Interface(qtn, args, associated_bindings) => Ty::Interface(
            qtn.clone(),
            args.iter()
                .map(|arg| erase_typevars_matching(arg, should_erase))
                .collect(),
            associated_bindings
                .iter()
                .map(|(name, ty)| (name.clone(), erase_typevars_matching(ty, should_erase)))
                .collect(),
        ),
        Ty::List(inner) => Ty::List(Box::new(erase_typevars_matching(inner, should_erase))),
        Ty::Map { key, value } => Ty::Map {
            key: Box::new(erase_typevars_matching(key, should_erase)),
            value: Box::new(erase_typevars_matching(value, should_erase)),
        },
        Ty::Union(members) => Ty::Union(
            members
                .iter()
                .map(|member| erase_typevars_matching(member, should_erase))
                .collect(),
        ),
        Ty::Tuple(elements) => Ty::Tuple(
            elements
                .iter()
                .map(|element| erase_typevars_matching(element, should_erase))
                .collect(),
        ),
        Ty::Future(value, error) => Ty::Future(
            Box::new(erase_typevars_matching(value, should_erase)),
            Box::new(erase_typevars_matching(error, should_erase)),
        ),
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(erase_typevars_matching(base, should_erase)),
            interface: Box::new(interface.map_tys(|t| erase_typevars_matching(t, should_erase))),
            member: member.clone(),
        },
        Ty::Function {
            params,
            ret,
            throws,
        } => Ty::Function {
            params: params
                .iter()
                .map(|param| FunctionParamTy {
                    name: param.name.clone(),
                    ty: erase_typevars_matching(&param.ty, should_erase),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(erase_typevars_matching(ret, should_erase)),
            throws: Box::new(erase_typevars_matching(throws, should_erase)),
        },
        _ => ty.clone(),
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        deprecated,
        reason = "these tests exercise the fact-free lattice at the wire head"
    )]
    use baml_type::{Ty, normalize::NoFacts};

    use super::*;

    fn param(name: &str) -> ParamTy {
        let index = match name {
            "T" => 0,
            "U" => 1,
            "E" => 2,
            _ => 0,
        };
        ParamTy::new(index, Name::new(name))
    }

    fn tv(name: &str) -> Ty<TypeName> {
        Ty::TypeVar(param(name))
    }

    fn int() -> Ty<TypeName> {
        Ty::Int
    }

    fn string() -> Ty<TypeName> {
        Ty::String
    }

    fn null() -> Ty<TypeName> {
        Ty::Null
    }

    #[test]
    fn tuple_slots_are_invariant_positions() {
        let tuple = |a, b| Ty::Tuple(Box::new([a, b]));
        let mut cons = InferenceConstraints::new();
        cons.record(&tuple(tv("T"), tv("T")), &tuple(int(), string()), &NoFacts);
        assert!(cons.solve(&NoFacts).is_err());
        let mut same = InferenceConstraints::new();
        same.record(&tuple(tv("T"), tv("T")), &tuple(int(), int()), &NoFacts);
        assert_eq!(
            same.solve(&NoFacts).expect("one binding").get(&param("T")),
            Some(&int())
        );
    }

    #[test]
    fn binds_bare_typevar() {
        let mut b = FxHashMap::default();
        infer_bindings(&tv("T"), &int(), &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&int()));
    }

    #[test]
    fn union_with_concrete_sibling_routes_actual_to_typevar() {
        let formal = Ty::Union(Box::new([tv("T"), string(), null()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &int(), &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&int()));
    }

    #[test]
    fn union_concrete_sibling_absorbs_actual_leaves_typevar_unbound() {
        let formal = Ty::Union(Box::new([tv("T"), string(), null()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &string(), &mut b, &NoFacts);
        assert!(!b.contains_key(&param("T")));
    }

    #[test]
    fn union_null_actual_is_absorbed_by_the_null_sibling() {
        let formal = Ty::Union(Box::new([tv("T"), string(), null()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &null(), &mut b, &NoFacts);
        assert!(!b.contains_key(&param("T")));
    }

    #[test]
    fn optional_typevar_null_actual_binds_nothing() {
        let formal = Ty::Union(Box::new([tv("T"), null()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &null(), &mut b, &NoFacts);
        assert!(!b.contains_key(&param("T")));
    }

    #[test]
    fn optional_typevar_nullable_actual_binds_the_inner_type() {
        let formal = Ty::Union(Box::new([tv("T"), null()]));
        let actual = Ty::Union(Box::new([int(), null()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &actual, &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&int()));
    }

    #[test]
    fn multi_typevar_union_is_ambiguous_binds_nothing() {
        let formal = Ty::Union(Box::new([tv("T"), tv("U"), string()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &int(), &mut b, &NoFacts);
        assert!(!b.contains_key(&param("T")));
        assert!(!b.contains_key(&param("U")));
    }

    fn boolt() -> Ty<TypeName> {
        Ty::Bool
    }

    #[test]
    fn equal_len_union_actual_routes_residual_to_typevar() {
        let formal = Ty::Union(Box::new([tv("T"), int()]));
        let actual = Ty::Union(Box::new([int(), string()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &actual, &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&string()));
    }

    #[test]
    fn nullable_union_actual_routes_residual_to_typevar() {
        let formal = Ty::Union(Box::new([tv("T"), int(), null()]));
        let actual = Ty::Union(Box::new([int(), string()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &actual, &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&string()));
    }

    #[test]
    fn multi_typevar_equal_len_union_actual_binds_nothing() {
        let formal = Ty::Union(Box::new([tv("T"), tv("U"), int()]));
        let actual = Ty::Union(Box::new([int(), string(), boolt()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &actual, &mut b, &NoFacts);
        assert!(!b.contains_key(&param("T")));
        assert!(!b.contains_key(&param("U")));
    }

    #[test]
    fn equal_len_union_nested_typevar_binds_by_head() {
        let list_tv = Ty::List(Box::new(tv("T")));
        let list_int = Ty::List(Box::new(int()));
        let formal = Ty::Union(Box::new([list_tv, int()]));
        let actual = Ty::Union(Box::new([list_int, int()]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &actual, &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&int()));
    }

    fn opt_of(arg: Ty<TypeName>) -> Ty<TypeName> {
        Ty::Class(
            baml_type::TypeName::local(Name::new("Opt")),
            Box::new([arg]),
        )
    }

    fn non() -> Ty<TypeName> {
        Ty::Class(baml_type::TypeName::local(Name::new("Non")), Box::new([]))
    }

    #[test]
    fn union_members_pair_by_head_not_position() {
        let formal = Ty::Union(Box::new([opt_of(tv("T")), non()]));
        let reordered = Ty::Union(Box::new([non(), opt_of(int())]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &reordered, &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&int()));

        let declared = Ty::Union(Box::new([opt_of(int()), non()]));
        let mut b2 = FxHashMap::default();
        infer_bindings(&formal, &declared, &mut b2, &NoFacts);
        assert_eq!(b2.get(&param("T")), Some(&int()));
    }

    #[test]
    fn union_member_with_ambiguous_head_correspondent_binds_nothing() {
        let formal = Ty::Union(Box::new([opt_of(tv("T")), non()]));
        let actual = Ty::Union(Box::new([opt_of(int()), opt_of(string())]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &actual, &mut b, &NoFacts);
        assert!(!b.contains_key(&param("T")));
    }

    #[test]
    fn float_sibling_does_not_absorb_int_actual() {
        let float = Ty::Float;
        let formal = Ty::Union(Box::new([tv("T"), float]));
        let mut b = FxHashMap::default();
        infer_bindings(&formal, &int(), &mut b, &NoFacts);
        assert_eq!(b.get(&param("T")), Some(&int()));
    }

    use baml_type::{FunctionParamTy, TypeName};

    fn list(t: Ty<TypeName>) -> Ty<TypeName> {
        Ty::List(Box::new(t))
    }

    fn map_str(value: Ty<TypeName>) -> Ty<TypeName> {
        Ty::Map {
            key: Box::new(string()),
            value: Box::new(value),
        }
    }

    fn boxed(t: Ty<TypeName>) -> Ty<TypeName> {
        Ty::Class(TypeName::local(Name::new("GenericBox")), Box::new([t]))
    }

    fn pair_cls(first: Ty<TypeName>, second: Ty<TypeName>) -> Ty<TypeName> {
        Ty::Class(
            TypeName::local(Name::new("GenericPair")),
            Box::new([first, second]),
        )
    }

    fn float() -> Ty<TypeName> {
        Ty::Float
    }

    fn func0(ret: Ty<TypeName>) -> Ty<TypeName> {
        Ty::Function {
            params: Box::new([]),
            ret: Box::new(ret),
            throws: Box::new(null()),
        }
    }

    fn func1(param: Ty<TypeName>, ret: Ty<TypeName>) -> Ty<TypeName> {
        Ty::Function {
            params: Box::new([FunctionParamTy::required(None, param)]),
            ret: Box::new(ret),
            throws: Box::new(null()),
        }
    }

    fn solve_call(
        args: &[(Ty<TypeName>, Ty<TypeName>)],
    ) -> Result<FxHashMap<ParamTy, Ty<TypeName>>, InferError> {
        let mut cons = InferenceConstraints::<TypeName>::new();
        for (formal, actual) in args {
            cons.record(formal, actual, &NoFacts);
        }
        cons.solve(&NoFacts)
    }

    fn get<'a>(b: &'a FxHashMap<ParamTy, Ty<TypeName>>, name: &str) -> Option<&'a Ty<TypeName>> {
        b.get(&param(name))
    }

    fn assert_union_members(ty: &Ty<TypeName>, expected: &[Ty<TypeName>]) {
        let Ty::Union(members) = ty else {
            panic!("expected a union, got {ty}");
        };
        assert_eq!(members.len(), expected.len(), "union {ty} arity");
        for want in expected {
            assert!(members.contains(want), "union {ty} missing {want}");
        }
    }

    #[test]
    fn j1_pipe_covariant_vs_contravariant_rejects() {
        let res = solve_call(&[
            (func0(tv("T")), func0(int())),
            (func1(tv("T"), boolt()), func1(string(), boolt())),
        ]);
        assert!(res.is_err(), "pipe must reject, got {res:?}");
    }

    #[test]
    fn j2_invoke_two_contravariant_meet_to_never_rejects() {
        let res = solve_call(&[
            (func1(tv("T"), boolt()), func1(int(), boolt())),
            (func1(tv("T"), boolt()), func1(string(), boolt())),
        ]);
        assert!(res.is_err(), "invoke must reject, got {res:?}");
    }

    #[test]
    fn j3_doubly_contravariant_flips_back_to_covariant() {
        let formal = func1(func1(tv("T"), boolt()), boolt());
        let res = solve_call(&[
            (formal.clone(), func1(func1(int(), boolt()), boolt())),
            (formal, func1(func1(string(), boolt()), boolt())),
        ])
        .expect("doubly-contravariant T is covariant ⇒ join, not reject");
        assert_union_members(get(&res, "T").expect("T bound"), &[int(), string()]);
    }

    #[test]
    fn j4_pair_invariant_list_conflict_rejects() {
        let res = solve_call(&[
            (list(tv("T")), list(int())),
            (list(tv("T")), list(string())),
        ]);
        assert!(
            res.is_err(),
            "pair(int[], string[]) must reject, got {res:?}"
        );
    }

    #[test]
    fn j5_merge_invariant_map_value_conflict_rejects() {
        let res = solve_call(&[
            (map_str(tv("T")), map_str(int())),
            (map_str(tv("T")), map_str(string())),
        ]);
        assert!(res.is_err(), "merge must reject, got {res:?}");
    }

    #[test]
    fn j6_combine_invariant_class_arg_conflict_rejects() {
        let res = solve_call(&[
            (boxed(tv("T")), boxed(int())),
            (boxed(tv("T")), boxed(string())),
        ]);
        assert!(res.is_err(), "combine must reject, got {res:?}");
    }

    #[test]
    fn j7_glue_invariant_vs_covariant_conflict_rejects() {
        let res = solve_call(&[(tv("T"), int()), (list(tv("T")), list(string()))]);
        assert!(res.is_err(), "glue(int, string[]) must reject, got {res:?}");
    }

    #[test]
    fn j8_apply_each_contravariant_and_invariant_conflict_rejects() {
        let res = solve_call(&[
            (func1(tv("T"), tv("R")), func1(int(), boolt())),
            (list(tv("T")), list(string())),
        ]);
        assert!(res.is_err(), "apply_each must reject, got {res:?}");
    }

    #[test]
    fn j9_pair_invariant_agree_binds() {
        let res = solve_call(&[(list(tv("T")), list(int())), (list(tv("T")), list(int()))])
            .expect("agreeing invariant occurrences must bind");
        assert_eq!(get(&res, "T"), Some(&int()));
    }

    #[test]
    fn j10_choose_union_outside_container_joins() {
        let res = solve_call(&[(tv("T"), list(int())), (tv("T"), list(string()))])
            .expect("covariant occurrences must join");
        assert_union_members(
            get(&res, "T").expect("T bound"),
            &[list(int()), list(string())],
        );
    }

    #[test]
    fn j11_glue_invariant_and_covariant_agree_binds() {
        let res = solve_call(&[(tv("T"), int()), (list(tv("T")), list(int()))])
            .expect("agreeing mixed-variance occurrences must bind");
        assert_eq!(get(&res, "T"), Some(&int()));
    }

    #[test]
    fn g3_single_invariant_occurrence_binds() {
        let res = solve_call(&[(list(tv("T")), list(int()))]).expect("single occurrence binds");
        assert_eq!(get(&res, "T"), Some(&int()));
    }

    #[test]
    fn g5_plain_covariant_join_unchanged() {
        let res =
            solve_call(&[(tv("T"), int()), (tv("T"), string())]).expect("plain covariant join");
        assert_union_members(get(&res, "T").expect("T bound"), &[int(), string()]);
    }

    #[test]
    fn b2_second_of_recovers_typevar_from_class_arg() {
        let res = solve_call(&[(pair_cls(int(), tv("T")), pair_cls(int(), string()))])
            .expect("class-arg recovery must succeed");
        assert_eq!(get(&res, "T"), Some(&string()));
    }

    #[test]
    fn b5_nested_class_extracts_four_vars() {
        let formal = pair_cls(pair_cls(tv("A"), tv("B")), pair_cls(tv("C"), tv("D")));
        let actual = pair_cls(pair_cls(int(), string()), pair_cls(boolt(), float()));
        let res = solve_call(&[(formal, actual)]).expect("nested extraction must succeed");
        assert_eq!(get(&res, "A"), Some(&int()));
        assert_eq!(get(&res, "B"), Some(&string()));
        assert_eq!(get(&res, "C"), Some(&boolt()));
        assert_eq!(get(&res, "D"), Some(&float()));
    }

    #[test]
    fn d2_divergent_class_instances_join() {
        let res = solve_call(&[(tv("T"), boxed(int())), (tv("T"), boxed(string()))])
            .expect("covariant class join must succeed");
        assert_union_members(
            get(&res, "T").expect("T bound"),
            &[boxed(int()), boxed(string())],
        );
    }

    #[test]
    fn checked_solver_agrees_with_best_effort_on_basic_inference() {
        let res = solve_call(&[
            (tv("A"), int()),
            (list(tv("B")), list(string())),
            (map_str(tv("C")), map_str(boolt())),
        ])
        .expect("structural inference must succeed");
        assert_eq!(get(&res, "A"), Some(&int()));
        assert_eq!(get(&res, "B"), Some(&string()));
        assert_eq!(get(&res, "C"), Some(&boolt()));
    }
}

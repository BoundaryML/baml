use std::collections::HashMap;

use baml_base::{LangRoots, Literal, Name};
use rustc_hash::FxHashMap;

use crate::{
    DeclName, FunctionParamTy, Head, ParamTy, Ty,
    normalize::{TypeContext as _, WellKnownHead, well_known_decl},
};

pub struct AliasEquivCtx<'a> {
    pub aliases: &'a dyn AliasMap,
    pub lang: LangRoots,
    pub tuple_elements: TupleElements,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TupleElements {
    StopAtDisjoint,
    All,
}

pub trait AliasMap {
    fn get(&self, name: &DeclName) -> Option<&Ty>;

    fn get_generic(&self, _name: &DeclName) -> Option<(&[ParamTy], &Ty)> {
        None
    }

    fn contains_key(&self, name: &DeclName) -> bool {
        self.get(name).is_some()
    }
}

impl<S: std::hash::BuildHasher> AliasMap for HashMap<DeclName, Ty, S> {
    fn get(&self, name: &DeclName) -> Option<&Ty> {
        HashMap::get(self, name)
    }
}

impl crate::normalize::TypeContext for AliasEquivCtx<'_> {
    fn well_known(&self, head: WellKnownHead) -> Option<DeclName> {
        well_known_decl(self.lang, head)
    }

    fn alias_def(&self, name: &DeclName) -> Option<Ty> {
        self.aliases.get(name).cloned()
    }

    fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, Ty)> {
        let (params, body) = self.aliases.get_generic(name)?;
        Some((params.to_vec(), body.clone()))
    }

    fn implements_interface(&self, _concrete: &Ty, _interface: &crate::Interface) -> bool {
        false
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<crate::Interface> {
        Vec::new()
    }

    fn interface_requires(&self, _sub: &crate::Interface, _sup: &crate::Interface) -> bool {
        false
    }

    fn enum_variants(&self, _name: &DeclName) -> Option<Vec<Name>> {
        None
    }

    fn associated_type_bound(
        &self,
        _interface: &crate::Interface,
        _assoc: Name,
    ) -> Vec<crate::Interface> {
        Vec::new()
    }

    fn project(
        &self,
        _base: &Ty,
        _interface: &crate::Interface,
        _member: &Name,
        _fuel: u32,
    ) -> crate::normalize::ProjectionStep {
        crate::normalize::ProjectionStep::Opaque
    }
}

pub type TypeBindings = FxHashMap<ParamTy, Ty>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlap {
    Yes,
    No,
    Unknown,
}

impl Overlap {
    fn and(self, other: Overlap) -> Overlap {
        match (self, other) {
            (Overlap::No, _) | (_, Overlap::No) => Overlap::No,
            (Overlap::Unknown, _) | (_, Overlap::Unknown) => Overlap::Unknown,
            (Overlap::Yes, Overlap::Yes) => Overlap::Yes,
        }
    }
}

const MAX_OVERLAP_SEARCH_STEPS: usize = 4096;

pub const MAX_UNIFY_DEPTH: usize = 256;

pub fn contains_bound_typevar(ty: &Ty, generic_params: &[ParamTy]) -> bool {
    match ty {
        Ty::TypeVar(name) => generic_params.contains(name),
        Ty::Class(_, args) | Ty::GenericTypeAlias(_, args) | Ty::Union(args) | Ty::Tuple(args) => {
            args.iter()
                .any(|arg| contains_bound_typevar(arg, generic_params))
        }
        Ty::Interface(_, args, associated_bindings) => {
            args.iter()
                .any(|arg| contains_bound_typevar(arg, generic_params))
                || associated_bindings
                    .iter()
                    .any(|(_, ty)| contains_bound_typevar(ty, generic_params))
        }
        Ty::List(inner) => contains_bound_typevar(inner, generic_params),
        Ty::Map {
            key: k, value: v, ..
        }
        | Ty::Future(k, v) => {
            contains_bound_typevar(k, generic_params) || contains_bound_typevar(v, generic_params)
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .any(|FunctionParamTy { ty, .. }| contains_bound_typevar(ty, generic_params))
                || contains_bound_typevar(ret, generic_params)
                || contains_bound_typevar(throws, generic_params)
        }
        _ => false,
    }
}

pub fn all_typevars_within(ty: &Ty, vars: &[ParamTy]) -> bool {
    match ty {
        Ty::TypeVar(name) => vars.contains(name),
        Ty::Class(_, args) | Ty::GenericTypeAlias(_, args) | Ty::Union(args) | Ty::Tuple(args) => {
            args.iter().all(|arg| all_typevars_within(arg, vars))
        }
        Ty::Interface(_, args, associated_bindings) => {
            args.iter().all(|arg| all_typevars_within(arg, vars))
                && associated_bindings
                    .iter()
                    .all(|(_, ty)| all_typevars_within(ty, vars))
        }
        Ty::List(inner) => all_typevars_within(inner, vars),
        Ty::Map {
            key: k, value: v, ..
        }
        | Ty::Future(k, v) => all_typevars_within(k, vars) && all_typevars_within(v, vars),
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .all(|FunctionParamTy { ty, .. }| all_typevars_within(ty, vars))
                && all_typevars_within(ret, vars)
                && all_typevars_within(throws, vars)
        }
        Ty::AssociatedTypeProjection {
            base, interface, ..
        } => {
            all_typevars_within(base, vars)
                && interface
                    .generics
                    .iter()
                    .all(|arg| all_typevars_within(arg, vars))
                && interface
                    .associated_types
                    .iter()
                    .all(|(_, ty)| all_typevars_within(ty, vars))
        }
        _ => true,
    }
}

pub fn var_under_union(param: &ParamTy, ty: &Ty) -> bool {
    fn occurs(param: &ParamTy, ty: &Ty, in_union: bool) -> bool {
        match ty {
            Ty::TypeVar(candidate) => in_union && candidate == param,
            Ty::Union(members) => members.iter().any(|m| occurs(param, m, true)),
            Ty::Class(_, args) | Ty::GenericTypeAlias(_, args) | Ty::Tuple(args) => {
                args.iter().any(|a| occurs(param, a, in_union))
            }
            Ty::Interface(_, args, assoc) => {
                args.iter().any(|a| occurs(param, a, in_union))
                    || assoc.iter().any(|(_, t)| occurs(param, t, in_union))
            }
            Ty::List(inner) => occurs(param, inner, in_union),
            Ty::Map {
                key: k, value: v, ..
            }
            | Ty::Future(k, v) => occurs(param, k, in_union) || occurs(param, v, in_union),
            Ty::AssociatedTypeProjection {
                base, interface, ..
            } => {
                occurs(param, base, in_union)
                    || interface.tys().any(|ty| occurs(param, ty, in_union))
            }
            Ty::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params
                    .iter()
                    .any(|FunctionParamTy { ty, .. }| occurs(param, ty, in_union))
                    || occurs(param, ret, in_union)
                    || occurs(param, throws, in_union)
            }
            Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Uint8Array
            | Ty::Literal(..)
            | Ty::Enum(..)
            | Ty::EnumVariant(..)
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst
            | Ty::TypeAlias(..)
            | Ty::Unknown
            | Ty::Never
            | Ty::Error => false,
        }
    }
    occurs(param, ty, false)
}

const MAX_VAR_UNDER_UNION_GENERIC_EXPANSIONS: usize = 256;

pub fn var_under_union_with_aliases(param: &ParamTy, ty: &Ty, aliases: &AliasEquivCtx<'_>) -> bool {
    fn occurs(
        param: &ParamTy,
        ty: &Ty,
        in_union: bool,
        aliases: &AliasEquivCtx<'_>,
        visiting: &mut Vec<(DeclName, bool)>,
        generic_fuel: &mut usize,
    ) -> bool {
        match ty {
            Ty::TypeVar(candidate) => in_union && candidate == param,
            Ty::Union(members) => members
                .iter()
                .any(|m| occurs(param, m, true, aliases, visiting, generic_fuel)),
            Ty::TypeAlias(qn) => {
                let key = (qn.clone(), in_union);
                if visiting.contains(&key) {
                    return false;
                }
                let Some(body) = aliases.aliases.get(qn) else {
                    return false;
                };
                visiting.push(key);
                let found = occurs(param, body, in_union, aliases, visiting, generic_fuel);
                visiting.pop();
                found
            }
            Ty::GenericTypeAlias(qn, args) if aliases.aliases.get_generic(qn).is_some() => {
                if *generic_fuel == 0 {
                    return args
                        .iter()
                        .any(|a| occurs(param, a, true, aliases, visiting, generic_fuel));
                }
                if let Some(expanded) = aliases.generic_alias_def(qn, args) {
                    *generic_fuel -= 1;
                    return occurs(param, &expanded, in_union, aliases, visiting, generic_fuel);
                }
                args.iter()
                    .any(|a| occurs(param, a, in_union, aliases, visiting, generic_fuel))
            }
            other => {
                let mut found = false;
                other.visit_children(&mut |child| {
                    if !found {
                        found = occurs(param, child, in_union, aliases, visiting, generic_fuel);
                    }
                });
                found
            }
        }
    }
    let mut visiting = Vec::new();
    let mut generic_fuel = MAX_VAR_UNDER_UNION_GENERIC_EXPANSIONS;
    occurs(param, ty, false, aliases, &mut visiting, &mut generic_fuel)
}

pub type EnumVariants<'a> = &'a dyn Fn(&DeclName) -> Option<Vec<Name>>;

pub fn nf(ty: &Ty, enum_variants: EnumVariants) -> Ty {
    match ty {
        Ty::Union(members) => normalize_union(
            members.iter().map(|m| nf(m, enum_variants)).collect(),
            enum_variants,
        ),
        Ty::List(inner) => Ty::List(Box::new(nf(inner, enum_variants))),
        Ty::Tuple(elements) => Ty::Tuple(elements.iter().map(|e| nf(e, enum_variants)).collect()),
        Ty::Map { key, value } => Ty::Map {
            key: Box::new(nf(key, enum_variants)),
            value: Box::new(nf(value, enum_variants)),
        },
        Ty::Future(value, error) => Ty::Future(
            Box::new(nf(value, enum_variants)),
            Box::new(nf(error, enum_variants)),
        ),
        Ty::Class(name, args) => Ty::Class(
            name.clone(),
            args.iter().map(|a| nf(a, enum_variants)).collect(),
        ),
        Ty::GenericTypeAlias(name, args) => Ty::GenericTypeAlias(
            name.clone(),
            args.iter().map(|a| nf(a, enum_variants)).collect(),
        ),
        Ty::Interface(name, args, bindings) => Ty::Interface(
            name.clone(),
            args.iter().map(|a| nf(a, enum_variants)).collect(),
            bindings
                .iter()
                .map(|(n, t)| (n.clone(), nf(t, enum_variants)))
                .collect(),
        ),
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(nf(base, enum_variants)),
            interface: Box::new(interface.map_tys(|t| nf(t, enum_variants))),
            member: member.clone(),
        },
        Ty::Function {
            params,
            ret,
            throws,
        } => Ty::Function {
            params: params
                .iter()
                .map(|p| FunctionParamTy {
                    name: p.name.clone(),
                    ty: nf(&p.ty, enum_variants),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(nf(ret, enum_variants)),
            throws: Box::new(nf(throws, enum_variants)),
        },
        _ => ty.clone(),
    }
}

fn normalize_union(members: Vec<Ty>, enum_variants: EnumVariants) -> Ty {
    let mut flat: Vec<Ty> = Vec::new();
    for member in members {
        match member {
            Ty::Never => {}
            Ty::Unknown => return Ty::Unknown,
            Ty::Union(inner) => {
                for inner_member in inner {
                    match inner_member {
                        Ty::Never => {}
                        Ty::Unknown => return Ty::Unknown,
                        other if !flat.contains(&other) => flat.push(other),
                        _ => {}
                    }
                }
            }
            other if !flat.contains(&other) => flat.push(other),
            _ => {}
        }
    }

    flat = (0..flat.len())
        .filter(|&i| !(0..flat.len()).any(|j| i != j && is_literal_subtype(&flat[i], &flat[j])))
        .map(|i| flat[i].clone())
        .collect();

    fold_finite_bases(&mut flat, enum_variants);

    flat.sort();

    match flat.len() {
        0 => Ty::Never,
        1 => flat
            .pop()
            .unwrap_or_else(|| unreachable!("a length-1 vec has an element")),
        _ => Ty::Union(flat.into()),
    }
}

fn fold_finite_bases(flat: &mut Vec<Ty>, enum_variants: EnumVariants) {
    let has_bool_literal = |value: bool| {
        flat.iter()
            .any(|m| matches!(m, Ty::Literal(Literal::Bool(v), _) if *v == value))
    };
    if has_bool_literal(true) && has_bool_literal(false) {
        flat.retain(|m| !matches!(m, Ty::Literal(Literal::Bool(_), _)));
        flat.push(Ty::Bool);
    }

    let mut enums: Vec<DeclName> = Vec::new();
    for member in flat.iter() {
        if let Ty::EnumVariant(enum_name, _) = member
            && !enums.contains(enum_name)
        {
            enums.push(enum_name.clone());
        }
    }
    for enum_name in enums {
        let Some(all_variants) = enum_variants(&enum_name) else {
            continue;
        };
        if all_variants.is_empty() {
            continue;
        }
        let present: std::collections::HashSet<&Name> = flat
            .iter()
            .filter_map(|m| match m {
                Ty::EnumVariant(en, v) if *en == enum_name => Some(v),
                _ => None,
            })
            .collect();
        if all_variants.iter().all(|v| present.contains(v)) {
            flat.retain(|m| !matches!(m, Ty::EnumVariant(en, _) if *en == enum_name));
            flat.push(Ty::Enum(enum_name.clone()));
        }
    }
}

const MAX_ALIAS_HEAD_EXPANSIONS: usize = 64;

fn expand_alias_head_bounded(ty: &Ty, env: &AliasEquivCtx<'_>) -> (Ty, bool) {
    let mut current = ty.clone();
    for _ in 0..MAX_ALIAS_HEAD_EXPANSIONS {
        match &current {
            Ty::TypeAlias(qtn) => match env.aliases.get(qtn) {
                Some(next) => current = next.clone(),
                None => return (current, false),
            },
            Ty::GenericTypeAlias(qtn, args) => match env.generic_alias_def(qtn, args) {
                Some(next) => current = next,
                None => return (current, false),
            },
            _ => return (current, false),
        }
    }
    let exhausted = match &current {
        Ty::TypeAlias(qtn) => env.aliases.get(qtn).is_some(),
        Ty::GenericTypeAlias(qtn, _) => env.aliases.get_generic(qtn).is_some(),
        _ => false,
    };
    (current, exhausted)
}

pub fn expand_alias_head(ty: &Ty, env: &AliasEquivCtx<'_>) -> Ty {
    expand_alias_head_bounded(ty, env).0
}

pub fn try_expand_alias_head(ty: &Ty, env: &AliasEquivCtx<'_>) -> Option<Ty> {
    let (expanded, exhausted) = expand_alias_head_bounded(ty, env);
    (!exhausted).then_some(expanded)
}

pub fn unify_into(
    x: &Ty,
    y: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
) -> Overlap {
    unify_into_at(x, y, vars, env, bindings, 0)
}

fn unify_into_at(
    x: &Ty,
    y: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    depth: usize,
) -> Overlap {
    if depth >= MAX_UNIFY_DEPTH {
        return Overlap::Unknown;
    }
    let x = chase_var(x, vars, bindings);
    let y = chase_var(y, vars, bindings);
    let x_expanded = try_expand_alias_head(&x, env);
    let y_expanded = try_expand_alias_head(&y, env);

    if matches!(x_expanded, Some(Ty::Error)) || matches!(y_expanded, Some(Ty::Error)) {
        return Overlap::No;
    }

    let (Some(x), Some(y)) = (x_expanded, y_expanded) else {
        return Overlap::Unknown;
    };

    if let Ty::TypeVar(n) = &x
        && vars.contains(n)
    {
        return bind_unify_var(n, &y, vars, env, bindings, depth + 1);
    }
    if let Ty::TypeVar(n) = &y
        && vars.contains(n)
    {
        return bind_unify_var(n, &x, vars, env, bindings, depth + 1);
    }

    if env.equivalent(&x, &y) {
        return Overlap::Yes;
    }

    match (&x, &y) {
        (Ty::Class(xq, xa), Ty::Class(yq, ya)) if xq == yq && xa.len() == ya.len() => {
            unify_all(xa, ya, vars, env, bindings, depth + 1)
        }
        (Ty::Interface(xq, xa, xb), Ty::Interface(yq, ya, yb))
            if xq == yq && xa.len() == ya.len() =>
        {
            unify_all(xa, ya, vars, env, bindings, depth + 1).and(unify_associated_bindings(
                xb,
                yb,
                vars,
                env,
                bindings,
                depth + 1,
            ))
        }
        (Ty::List(xi), Ty::List(yi)) => unify_into_at(xi, yi, vars, env, bindings, depth + 1),
        (Ty::Tuple(xs), Ty::Tuple(ys)) if xs.len() == ys.len() => match env.tuple_elements {
            TupleElements::StopAtDisjoint => unify_all(xs, ys, vars, env, bindings, depth + 1),
            TupleElements::All => xs
                .iter()
                .zip(ys.iter())
                .fold(Overlap::Yes, |result, (x, y)| {
                    result.and(unify_into_at(x, y, vars, env, bindings, depth + 1))
                }),
        },
        (
            Ty::Map {
                key: xk, value: xv, ..
            },
            Ty::Map {
                key: yk, value: yv, ..
            },
        ) => unify_into_at(xk, yk, vars, env, bindings, depth + 1).and(unify_into_at(
            xv,
            yv,
            vars,
            env,
            bindings,
            depth + 1,
        )),
        (Ty::Future(xv, xe), Ty::Future(yv, ye)) => unify_into_at(
            xv,
            yv,
            vars,
            env,
            bindings,
            depth + 1,
        )
        .and(unify_into_at(xe, ye, vars, env, bindings, depth + 1)),
        (
            Ty::Function {
                params: xp,
                ret: xr,
                throws: xt,
                ..
            },
            Ty::Function {
                params: yp,
                ret: yr,
                throws: yt,
                ..
            },
        ) if xp.len() == yp.len() && xp.iter().zip(yp.iter()).all(|(p, q)| p.mode == q.mode) => {
            let mut result = Overlap::Yes;
            for (p, q) in xp.iter().zip(yp.iter()) {
                result = result.and(unify_into_at(&p.ty, &q.ty, vars, env, bindings, depth + 1));
            }
            result
                .and(unify_into_at(xr, yr, vars, env, bindings, depth + 1))
                .and(unify_into_at(xt, yt, vars, env, bindings, depth + 1))
        }
        (Ty::Union(xm), Ty::Union(ym)) => {
            unify_union_members_at(xm, ym, vars, env, bindings, depth + 1)
        }
        (Ty::Union(xm), _) => {
            unify_union_members_at(xm, std::slice::from_ref(&y), vars, env, bindings, depth + 1)
        }
        (_, Ty::Union(ym)) => {
            unify_union_members_at(std::slice::from_ref(&x), ym, vars, env, bindings, depth + 1)
        }
        (Ty::AssociatedTypeProjection { .. }, _) | (_, Ty::AssociatedTypeProjection { .. }) => {
            Overlap::Yes
        }
        (
            Ty::Class(..)
            | Ty::Interface(..)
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
            | Ty::Unknown
            | Ty::Never
            | Ty::Error,
            _,
        ) => Overlap::No,
    }
}

fn unify_all(
    xs: &[Ty],
    ys: &[Ty],
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    depth: usize,
) -> Overlap {
    debug_assert_eq!(xs.len(), ys.len());
    let mut result = Overlap::Yes;
    for (x, y) in xs.iter().zip(ys.iter()) {
        match unify_into_at(x, y, vars, env, bindings, depth) {
            Overlap::No => return Overlap::No,
            Overlap::Unknown => result = Overlap::Unknown,
            Overlap::Yes => {}
        }
    }
    result
}

fn unify_associated_bindings(
    xb: &[(Name, Ty)],
    yb: &[(Name, Ty)],
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    depth: usize,
) -> Overlap {
    let mut result = Overlap::Yes;
    for (name, xty) in xb {
        if let Some((_, yty)) = yb.iter().find(|(n, _)| n == name) {
            match unify_into_at(xty, yty, vars, env, bindings, depth) {
                Overlap::No => return Overlap::No,
                Overlap::Unknown => result = Overlap::Unknown,
                Overlap::Yes => {}
            }
        }
    }
    result
}

fn unify_union_members_at(
    xs: &[Ty],
    ys: &[Ty],
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    depth: usize,
) -> Overlap {
    if let Some(result) = try_union_set_equality(xs, ys, vars, env) {
        return result;
    }
    if let Some(result) = try_union_mutual_absorption(xs, ys, vars) {
        return result;
    }

    let rigids = |members: &[Ty]| -> Vec<Ty> {
        members
            .iter()
            .filter(|m| !is_bare_var(m, vars))
            .cloned()
            .collect()
    };
    let xn = rigids(xs);
    let yn = rigids(ys);
    let x_has_bare = xs.iter().any(|m| is_bare_var(m, vars));
    let y_has_bare = ys.iter().any(|m| is_bare_var(m, vars));

    let mut obligations: Vec<(Ty, Vec<Ty>)> = Vec::new();
    if x_has_bare {
        for m in &xn {
            obligations.push((m.clone(), yn.clone()));
        }
    } else if y_has_bare {
        for m in &yn {
            obligations.push((m.clone(), xn.clone()));
        }
    } else {
        for m in &xn {
            obligations.push((m.clone(), yn.clone()));
        }
        for m in &yn {
            obligations.push((m.clone(), xn.clone()));
        }
    }

    let mut budget = MAX_OVERLAP_SEARCH_STEPS;
    cover_search(&obligations, vars, env, bindings, &mut budget, depth)
}

pub fn normalize_union_members<N: Head>(members: impl IntoIterator<Item = Ty<N>>) -> Ty<N> {
    let mut normalized = Vec::new();
    for member in members {
        match member {
            Ty::Never => {}
            Ty::Union(inner) => {
                for inner_member in inner {
                    if !matches!(inner_member, Ty::Never) && !normalized.contains(&inner_member) {
                        normalized.push(inner_member);
                    }
                }
            }
            other if !normalized.contains(&other) => normalized.push(other),
            _ => {}
        }
    }

    match normalized.len() {
        0 => Ty::Never,
        1 => normalized.pop().expect("length checked"),
        _ => Ty::Union(normalized.into()),
    }
}

pub fn bind_type_vars<N: Head>(
    generic_params: &[ParamTy],
    concrete_args: &[Ty<N>],
) -> FxHashMap<ParamTy, Ty<N>> {
    let mut bindings = FxHashMap::default();
    for (param, arg) in generic_params.iter().zip(concrete_args.iter()) {
        bindings.insert(param.clone(), arg.clone());
    }
    bindings
}

pub fn substitute_ty<N: Head>(ty: &Ty<N>, bindings: &FxHashMap<ParamTy, Ty<N>>) -> Ty<N> {
    if bindings.is_empty() {
        return ty.clone();
    }
    rewrite_ty(ty, &mut |node| match node {
        Ty::TypeVar(name) => bindings.get(name).cloned(),
        _ => None,
    })
}

pub fn rewrite_ty<N: Head>(ty: &Ty<N>, rewrite: &mut dyn FnMut(&Ty<N>) -> Option<Ty<N>>) -> Ty<N> {
    if let Some(replacement) = rewrite(ty) {
        return replacement;
    }
    match ty {
        Ty::List(inner) => Ty::List(Box::new(rewrite_ty(inner, rewrite))),
        Ty::Map { key: k, value: v } => Ty::Map {
            key: Box::new(rewrite_ty(k, rewrite)),
            value: Box::new(rewrite_ty(v, rewrite)),
        },
        Ty::Future(value, error) => Ty::Future(
            Box::new(rewrite_ty(value, rewrite)),
            Box::new(rewrite_ty(error, rewrite)),
        ),
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(rewrite_ty(base, rewrite)),
            interface: Box::new(interface.map_tys(|t| rewrite_ty(t, rewrite))),
            member: member.clone(),
        },
        Ty::Union(members) => {
            normalize_union_members(members.iter().map(|m| rewrite_ty(m, rewrite)))
        }
        Ty::Tuple(elements) => Ty::Tuple(elements.iter().map(|e| rewrite_ty(e, rewrite)).collect()),
        Ty::Function {
            params,
            ret,
            throws,
        } => {
            Ty::Function {
                params: params
                    .iter()
                    .map(|param| FunctionParamTy {
                        name: param.name.clone(),
                        ty: rewrite_ty(&param.ty, rewrite),
                        mode: param.mode,
                    })
                    .collect(),
                ret: Box::new(rewrite_ty(ret, rewrite)),
                throws: Box::new(rewrite_ty(throws, rewrite)),
            }
        }
        Ty::Class(name, type_args) => {
            let rebuilt_args: Box<[Ty<N>]> =
                type_args.iter().map(|t| rewrite_ty(t, rewrite)).collect();
            Ty::Class(name.clone(), rebuilt_args)
        }
        Ty::GenericTypeAlias(name, type_args) => {
            let rebuilt_args: Box<[Ty<N>]> =
                type_args.iter().map(|t| rewrite_ty(t, rewrite)).collect();
            Ty::GenericTypeAlias(name.clone(), rebuilt_args)
        }
        Ty::Interface(name, type_args, associated_bindings) => {
            let rebuilt_args: Box<[Ty<N>]> =
                type_args.iter().map(|t| rewrite_ty(t, rewrite)).collect();
            let rebuilt_bindings = associated_bindings
                .iter()
                .map(|(name, ty)| (name.clone(), rewrite_ty(ty, rewrite)))
                .collect();
            Ty::Interface(name.clone(), rebuilt_args, rebuilt_bindings)
        }
        _ => ty.clone(),
    }
}

#[cfg(test)]
fn unify_union_members(
    xs: &[Ty],
    ys: &[Ty],
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
) -> Overlap {
    unify_union_members_at(xs, ys, vars, env, bindings, 0)
}

fn try_union_set_equality(
    xs: &[Ty],
    ys: &[Ty],
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
) -> Option<Overlap> {
    let has_var = |members: &[Ty]| members.iter().any(|m| contains_bound_typevar(m, vars));
    if has_var(xs) || has_var(ys) {
        return None;
    }
    Some(if unions_set_equal(xs, ys, env) {
        Overlap::Yes
    } else {
        Overlap::No
    })
}

fn try_union_mutual_absorption(xs: &[Ty], ys: &[Ty], vars: &[ParamTy]) -> Option<Overlap> {
    let has_bare = |members: &[Ty]| members.iter().any(|m| is_bare_var(m, vars));
    (has_bare(xs) && has_bare(ys)).then_some(Overlap::Yes)
}

fn is_bare_var(m: &Ty, vars: &[ParamTy]) -> bool {
    matches!(m, Ty::TypeVar(n) if vars.contains(n))
}

fn unions_set_equal(xs: &[Ty], ys: &[Ty], env: &AliasEquivCtx<'_>) -> bool {
    xs.len() == ys.len() && xs.iter().all(|x| ys.iter().any(|y| env.equivalent(x, y)))
}

fn cover_at(
    member: &Ty,
    candidate: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    depth: usize,
) -> Overlap {
    match unify_into_at(member, candidate, vars, env, bindings, depth) {
        Overlap::No
            if is_literal_subtype(member, candidate)
                || needs_conservative_membership(member, candidate) =>
        {
            Overlap::Yes
        }
        decided => decided,
    }
}

#[cfg(test)]
fn cover(
    member: &Ty,
    candidate: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
) -> Overlap {
    cover_at(member, candidate, vars, env, bindings, 0)
}

pub fn is_literal_subtype(member: &Ty, candidate: &Ty) -> bool {
    match (member, candidate) {
        (Ty::Literal(Literal::Int(_), _), Ty::Int)
        | (Ty::Literal(Literal::Bigint(_), _), Ty::Bigint)
        | (Ty::Literal(Literal::Float(_), _), Ty::Float)
        | (Ty::Literal(Literal::String(_), _), Ty::String)
        | (Ty::Literal(Literal::Bool(_), _), Ty::Bool) => true,
        (Ty::EnumVariant(variant_enum, _), Ty::Enum(base_enum)) => variant_enum == base_enum,
        _ => false,
    }
}

fn needs_conservative_membership(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Interface(qa, ..), Ty::Interface(qb, ..)) => qa != qb,
        (Ty::Interface(..), _) | (_, Ty::Interface(..)) => true,
        _ => false,
    }
}

fn cover_search(
    obligations: &[(Ty, Vec<Ty>)],
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    budget: &mut usize,
    depth: usize,
) -> Overlap {
    if obligations.is_empty() {
        return Overlap::Yes;
    }

    let mut chosen: Option<(usize, Vec<usize>)> = None;
    for (oi, (member, candidates)) in obligations.iter().enumerate() {
        let mut viable: Vec<usize> = Vec::new();
        for (ci, candidate) in candidates.iter().enumerate() {
            if *budget == 0 {
                return Overlap::Unknown;
            }
            *budget -= 1;
            let mut trial = bindings.clone();
            if cover_at(member, candidate, vars, env, &mut trial, depth) != Overlap::No {
                viable.push(ci);
            }
        }
        if viable.is_empty() {
            return Overlap::No;
        }
        let improves = match &chosen {
            None => true,
            Some((_, best)) => viable.len() < best.len(),
        };
        if improves {
            let forced = viable.len() == 1;
            chosen = Some((oi, viable));
            if forced {
                break;
            }
        }
    }

    let (oi, viable) =
        chosen.unwrap_or_else(|| unreachable!("non-empty obligations always yield a choice"));
    let (member, candidates) = &obligations[oi];
    let rest: Vec<(Ty, Vec<Ty>)> = obligations
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != oi)
        .map(|(_, o)| o.clone())
        .collect();

    let mut result = Overlap::No;
    for ci in viable {
        let mut trial = bindings.clone();
        let here = cover_at(member, &candidates[ci], vars, env, &mut trial, depth);
        match here.and(cover_search(&rest, vars, env, &mut trial, budget, depth)) {
            Overlap::Yes => {
                *bindings = trial;
                return Overlap::Yes;
            }
            Overlap::Unknown => result = Overlap::Unknown,
            Overlap::No => {}
        }
    }
    result
}

pub fn chase_var(ty: &Ty, vars: &[ParamTy], bindings: &TypeBindings) -> Ty {
    let mut current = ty.clone();
    while let Ty::TypeVar(name) = &current {
        if vars.contains(name)
            && let Some(bound) = bindings.get(name)
        {
            current = bound.clone();
        } else {
            break;
        }
    }
    current
}

const MAX_BIND_ALIAS_DEPTH: usize = MAX_ALIAS_HEAD_EXPANSIONS;

const MAX_BIND_ALIAS_EXPANSIONS: usize = MAX_OVERLAP_SEARCH_STEPS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Occurs {
    No,
    Yes,
    Unknown,
}

impl Occurs {
    fn or(self, other: Occurs) -> Occurs {
        match (self, other) {
            (Occurs::Yes, _) | (_, Occurs::Yes) => Occurs::Yes,
            (Occurs::Unknown, _) | (_, Occurs::Unknown) => Occurs::Unknown,
            (Occurs::No, Occurs::No) => Occurs::No,
        }
    }
}

fn bind_unify_var(
    n: &ParamTy,
    t: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    depth: usize,
) -> Overlap {
    if let Ty::TypeVar(tn) = t
        && tn == n
    {
        return Overlap::Yes;
    }
    if let Some(existing) = bindings.get(n).cloned() {
        return unify_into_at(&existing, t, vars, env, bindings, depth);
    }
    let normalized = normalize_for_binding(t, vars, env, bindings);
    if matches!(normalized, Ty::Error) {
        return Overlap::No;
    }
    if let Ty::TypeVar(tn) = &normalized
        && tn == n
    {
        return Overlap::Yes;
    }
    match occurs_in(n, &normalized, vars, env, bindings) {
        Occurs::Yes => Overlap::No,
        Occurs::Unknown => Overlap::Unknown,
        Occurs::No => {
            bindings.insert(n.clone(), normalized);
            Overlap::Yes
        }
    }
}

struct BindNormalizer<'a> {
    vars: &'a [ParamTy],
    env: &'a AliasEquivCtx<'a>,
    bindings: &'a TypeBindings,
    visiting_aliases: Vec<DeclName>,
    chasing_vars: Vec<ParamTy>,
    total_budget: usize,
}

impl BindNormalizer<'_> {
    fn normalize(&mut self, ty: &Ty, remaining_depth: usize) -> Ty {
        match ty {
            Ty::TypeVar(param) if self.vars.contains(param) => {
                match chase_var(ty, self.vars, self.bindings) {
                    chased @ Ty::TypeVar(_) => chased,
                    other
                        if !self.chasing_vars.contains(param)
                            && remaining_depth > 0
                            && self.total_budget > 0 =>
                    {
                        self.total_budget -= 1;
                        self.chasing_vars.push(param.clone());
                        let normalized = self.normalize(&other, remaining_depth - 1);
                        self.chasing_vars.pop();
                        normalized
                    }
                    _ => ty.clone(),
                }
            }
            Ty::TypeAlias(qn) => {
                if self.visiting_aliases.contains(qn) {
                    return ty.clone();
                }
                let Some(body) = self.env.aliases.get(qn) else {
                    return ty.clone();
                };
                self.visiting_aliases.push(qn.clone());
                let expanded = self.normalize(body, remaining_depth);
                self.visiting_aliases.pop();
                if crate::contains_ty_where(
                    &expanded,
                    &|t| matches!(t, Ty::TypeAlias(name) if name == qn),
                ) {
                    ty.clone()
                } else {
                    expanded
                }
            }
            Ty::GenericTypeAlias(qn, args)
                if self.env.aliases.get_generic(qn).is_some()
                    && remaining_depth > 0
                    && self.total_budget > 0 =>
            {
                if let Some(expanded) = self.env.generic_alias_def(qn, args) {
                    self.total_budget -= 1;
                    return self.normalize(&expanded, remaining_depth - 1);
                }
                ty.map_children(&mut |child| self.normalize(child, remaining_depth))
            }
            Ty::Union(members) => normalize_union(
                members
                    .iter()
                    .map(|m| self.normalize(m, remaining_depth))
                    .collect(),
                &|_| None,
            ),
            other => other.map_children(&mut |child| self.normalize(child, remaining_depth)),
        }
    }
}

fn normalize_for_binding(
    ty: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &TypeBindings,
) -> Ty {
    BindNormalizer {
        vars,
        env,
        bindings,
        visiting_aliases: Vec::new(),
        chasing_vars: Vec::new(),
        total_budget: MAX_BIND_ALIAS_EXPANSIONS,
    }
    .normalize(ty, MAX_BIND_ALIAS_DEPTH)
}

fn occurs_in(
    n: &ParamTy,
    t: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &TypeBindings,
) -> Occurs {
    fn walk(
        n: &ParamTy,
        t: &Ty,
        vars: &[ParamTy],
        env: &AliasEquivCtx<'_>,
        bindings: &TypeBindings,
        visited_vars: &mut Vec<ParamTy>,
    ) -> Occurs {
        match t {
            Ty::TypeVar(m) if m == n => Occurs::Yes,
            Ty::TypeVar(m) if vars.contains(m) => {
                let Some(bound) = bindings.get(m) else {
                    return Occurs::No;
                };
                if visited_vars.contains(m) {
                    return Occurs::Unknown;
                }
                visited_vars.push(m.clone());
                let res = walk(n, bound, vars, env, bindings, visited_vars);
                visited_vars.pop();
                if res == Occurs::No {
                    Occurs::No
                } else {
                    Occurs::Unknown
                }
            }
            Ty::GenericTypeAlias(qn, args) if env.aliases.get_generic(qn).is_some() => {
                let args_occurs = args.iter().fold(Occurs::No, |acc, a| {
                    acc.or(walk(n, a, vars, env, bindings, visited_vars))
                });
                if args_occurs == Occurs::No {
                    Occurs::No
                } else {
                    Occurs::Unknown
                }
            }
            Ty::Union(members) => {
                let combined = members.iter().fold(Occurs::No, |acc, m| {
                    acc.or(walk(n, m, vars, env, bindings, visited_vars))
                });
                let has_unexpanded = members.iter().any(|m| match m {
                    Ty::GenericTypeAlias(qn, _) => env.aliases.get_generic(qn).is_some(),
                    Ty::TypeVar(p) => vars.contains(p) && bindings.contains_key(p),
                    _ => false,
                });
                if has_unexpanded && combined == Occurs::Yes {
                    Occurs::Unknown
                } else {
                    combined
                }
            }
            other => {
                let mut acc = Occurs::No;
                other.visit_children(&mut |child| {
                    if acc != Occurs::Yes {
                        acc = acc.or(walk(n, child, vars, env, bindings, visited_vars));
                    }
                });
                acc
            }
        }
    }
    walk(n, t, vars, env, bindings, &mut Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(name: &str) -> ParamTy {
        ParamTy::new(0, Name::new(name))
    }

    fn interface(name: &str, args: Vec<Ty>) -> Ty {
        Ty::Interface(
            crate::test_roots::local(Name::new(name)),
            args.into(),
            Box::new([]),
        )
    }

    fn interface_with_assoc(name: &str, assoc: Vec<(&str, Ty)>) -> Ty {
        Ty::Interface(
            crate::test_roots::local(Name::new(name)),
            Box::new([]),
            assoc
                .into_iter()
                .map(|(name, ty)| (Name::new(name), ty))
                .collect(),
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

    #[test]
    fn contains_bound_typevar_checks_interface_associated_bindings() {
        let ty = Ty::Interface(
            crate::test_roots::local(Name::new("Source")),
            Box::new([]),
            Box::new([(Name::new("Item"), Ty::List(Box::new(Ty::type_var("T"))))]),
        );

        assert!(contains_bound_typevar(&ty, &[param("T")]));
        assert!(!contains_bound_typevar(&ty, &[param("U")]));
    }

    #[test]
    fn union_overlap_both_bare_vars_is_yes() {
        let vars = vec![param("T"), param("V")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![Ty::int(), Ty::type_var("T")];
        let ys = vec![Ty::string(), Ty::type_var("V")];
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_overlap_variable_absorbs_extra_members_is_yes() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![Ty::int(), Ty::type_var("T")];
        let ys = vec![Ty::int(), Ty::string(), crate::test_roots::class("Foo")];
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_overlap_unmatchable_rigid_member_is_no() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![Ty::int(), Ty::type_var("T")];
        let ys = vec![Ty::string(), crate::test_roots::class("Foo")];
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::No
        );
    }

    #[test]
    fn union_overlap_shared_rigid_members_extracted_is_yes() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![
            crate::test_roots::class("A1"),
            crate::test_roots::class("A2"),
            Ty::type_var("T"),
        ];
        let ys: Vec<Ty> = (1..=9)
            .map(|i| crate::test_roots::class(&format!("A{i}")))
            .collect();
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_overlap_linear_large_residual_is_yes() {
        let vars = vec![param("T"), param("U"), param("V")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![
            Ty::list(Ty::type_var("T")),
            Ty::list(Ty::type_var("U")),
            Ty::type_var("V"),
        ];
        let ys: Vec<Ty> = (1..=9)
            .map(|i| Ty::list(crate::test_roots::class(&format!("A{i}"))))
            .collect();
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_overlap_collapsing_members_is_yes() {
        let vars = vec![param("T"), param("U"), param("W")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![
            Ty::list(Ty::type_var("T")),
            Ty::list(Ty::type_var("U")),
            Ty::list(Ty::type_var("W")),
        ];
        let ys = vec![
            Ty::list(crate::test_roots::class("A1")),
            Ty::list(crate::test_roots::class("A2")),
        ];
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_overlap_oversized_search_is_unknown() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let pair = |a: Ty, b: Ty| crate::test_roots::class_with_args("Pair", vec![a, b]);
        let a1 = || crate::test_roots::class("A1");
        let a2 = || crate::test_roots::class("A2");
        let xs = vec![pair(Ty::type_var("T"), a1()), pair(Ty::type_var("T"), a2())];
        let mut ys: Vec<Ty> = Vec::new();
        for i in 0..2050 {
            ys.push(pair(crate::test_roots::class(&format!("L{i}")), a1()));
            ys.push(pair(crate::test_roots::class(&format!("R{i}")), a2()));
        }
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Unknown
        );
    }

    #[test]
    fn union_overlap_literal_covered_by_base_is_yes() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![int_literal(1), Ty::type_var("T")];
        let ys = vec![Ty::int(), Ty::string()];
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_overlap_base_not_covered_by_literal_is_no() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let xs = vec![Ty::int(), Ty::type_var("T")];
        let ys = vec![int_literal(1), Ty::string()];
        assert_eq!(
            unify_union_members(
                &xs,
                &ys,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::No
        );
    }

    #[test]
    fn interface_distinct_associated_binding_is_disjoint() {
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let a = interface_with_assoc("I", vec![("Item", Ty::int())]);
        let b = interface_with_assoc("I", vec![("Item", Ty::string())]);
        assert_eq!(
            unify_into(
                &a,
                &b,
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::No
        );
    }

    #[test]
    fn interface_associated_binding_unifies_variable() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let a = interface_with_assoc("I", vec![("Item", Ty::int())]);
        let b = interface_with_assoc("I", vec![("Item", Ty::type_var("T"))]);
        assert_eq!(
            unify_into(
                &a,
                &b,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
        assert_eq!(bindings.get(&param("T")), Some(&Ty::int()));
    }

    #[test]
    fn tuple_elements_all_keeps_bindings_after_a_disjoint_element() {
        let ai = crate::test_roots::local(Name::new("AI"));
        let mut aliases = std::collections::HashMap::new();
        aliases.insert(
            ai.clone(),
            interface("I", vec![Ty::Tuple(Box::new([Ty::int(), Ty::string()]))]),
        );
        let member = interface(
            "I",
            vec![Ty::Tuple(Box::new([Ty::string(), Ty::type_var("T")]))],
        );
        let vars = vec![param("T")];
        for (tuple_elements, expected) in [
            (TupleElements::StopAtDisjoint, None),
            (TupleElements::All, Some(Ty::string())),
        ] {
            let env = AliasEquivCtx {
                tuple_elements,
                ..crate::test_roots::alias_ctx(&aliases)
            };
            let mut bindings = TypeBindings::default();
            assert_eq!(
                cover(
                    &member,
                    &Ty::TypeAlias(ai.clone()),
                    &vars,
                    &env,
                    &mut bindings
                ),
                Overlap::Yes
            );
            assert_eq!(
                bindings.get(&param("T")),
                expected.as_ref(),
                "{tuple_elements:?}"
            );
        }
    }

    #[test]
    fn distinct_recursive_alias_subjects_overlap() {
        let r = crate::test_roots::local(Name::new("R"));
        let s = crate::test_roots::local(Name::new("S"));
        let mut aliases = std::collections::HashMap::default();
        aliases.insert(
            r.clone(),
            crate::test_roots::class_with_args("Box", vec![Ty::TypeAlias(r.clone())]),
        );
        aliases.insert(
            s.clone(),
            crate::test_roots::class_with_args("Box", vec![Ty::TypeAlias(s.clone())]),
        );
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &Ty::TypeAlias(r),
                &Ty::TypeAlias(s),
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings,
            ),
            Overlap::Yes,
        );
    }

    #[test]
    fn complete_bool_literal_union_subject_overlaps_bool() {
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &Ty::bool(),
                &Ty::Union(Box::new([bool_literal(true), bool_literal(false)])),
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings,
            ),
            Overlap::Yes,
        );
    }

    #[test]
    fn distinct_recursive_alias_subjects_are_disjoint() {
        let r = crate::test_roots::local(Name::new("R"));
        let s = crate::test_roots::local(Name::new("S"));
        let mut aliases = std::collections::HashMap::default();
        aliases.insert(
            r.clone(),
            crate::test_roots::class_with_args("Box", vec![Ty::TypeAlias(r.clone())]),
        );
        aliases.insert(
            s.clone(),
            crate::test_roots::class_with_args(
                "Box",
                vec![crate::test_roots::class_with_args(
                    "Pair",
                    vec![Ty::TypeAlias(s.clone()), Ty::int()],
                )],
            ),
        );
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &Ty::TypeAlias(r),
                &Ty::TypeAlias(s),
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings,
            ),
            Overlap::No,
        );
    }

    #[test]
    fn cover_distinct_interface_binding_is_not_conservative() {
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let a = interface_with_assoc("I", vec![("Item", Ty::int())]);
        let b = interface_with_assoc("I", vec![("Item", Ty::string())]);
        assert_eq!(
            cover(
                &a,
                &b,
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::No
        );
    }

    #[test]
    fn cover_class_vs_interface_is_conservative_yes() {
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let a = crate::test_roots::class("A");
        let b = interface("I", vec![]);
        assert_eq!(
            cover(
                &a,
                &b,
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn nf_drops_never_and_collapses() {
        assert_eq!(
            nf(&Ty::union(vec![Ty::int(), never()]), &stub_enum_variants),
            Ty::int()
        );
    }

    #[test]
    fn nf_subsumes_literal_by_base() {
        assert_eq!(
            nf(
                &Ty::union(vec![int_literal(1), Ty::int()]),
                &stub_enum_variants
            ),
            Ty::int()
        );
    }

    #[test]
    fn alias_body_normalization_makes_alias_equal_to_its_folded_form() {
        let tf = crate::test_roots::local(Name::new("TF"));
        let mut aliases = std::collections::HashMap::new();
        aliases.insert(
            tf.clone(),
            Ty::union(vec![bool_literal(true), bool_literal(false)]),
        );
        for body in aliases.values_mut() {
            *body = nf(body, &stub_enum_variants);
        }
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &Ty::TypeAlias(tf),
                &Ty::bool(),
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings,
            ),
            Overlap::Yes,
        );
    }

    #[test]
    fn var_bearing_function_arg_unifies_not_disjoint() {
        fn func(param: Ty) -> Ty {
            Ty::Function {
                params: Box::new([crate::FunctionParamTy::required(None, param)]),
                ret: Box::new(Ty::int()),
                throws: Box::new(never()),
            }
        }
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &func(Ty::type_var("T")),
                &func(Ty::int()),
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings,
            ),
            Overlap::Yes,
        );
    }

    #[test]
    fn projection_conservatively_overlaps_not_disjoint() {
        let proj = Ty::AssociatedTypeProjection {
            base: Box::new(Ty::type_var("T")),
            interface: Box::new(
                interface("Iter", vec![])
                    .as_interface()
                    .expect("interface() builds an existential"),
            ),
            member: Name::new("Item"),
        };
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &proj,
                &Ty::int(),
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes,
        );
    }

    #[test]
    fn nf_folds_complete_bool() {
        assert_eq!(
            nf(
                &Ty::union(vec![bool_literal(true), bool_literal(false)]),
                &stub_enum_variants
            ),
            Ty::bool()
        );
    }

    #[test]
    fn nf_folds_complete_enum() {
        let all = Ty::union(vec![
            enum_variant("Cmp", "Less"),
            enum_variant("Cmp", "Equal"),
            enum_variant("Cmp", "More"),
        ]);
        assert_eq!(nf(&all, &stub_enum_variants), enum_ty("Cmp"));
    }

    #[test]
    fn nf_keeps_partial_enum() {
        let partial = Ty::union(vec![
            enum_variant("Cmp", "Less"),
            enum_variant("Cmp", "Equal"),
        ]);
        let canonical = Ty::union(vec![
            enum_variant("Cmp", "Equal"),
            enum_variant("Cmp", "Less"),
        ]);
        assert_eq!(nf(&partial, &stub_enum_variants), canonical);
    }

    #[test]
    fn nf_absorbs_unknown() {
        assert_eq!(
            nf(
                &Ty::union(vec![Ty::int(), Ty::unknown()]),
                &stub_enum_variants
            ),
            Ty::unknown()
        );
    }

    #[test]
    fn nf_recurses_into_arguments() {
        let wrapped =
            crate::test_roots::class_with_args("Wrap", vec![Ty::union(vec![Ty::int(), never()])]);
        assert_eq!(
            nf(&wrapped, &stub_enum_variants),
            crate::test_roots::class_with_args("Wrap", vec![Ty::int()])
        );
    }

    #[test]
    fn union_with_var_conservatively_overlaps_enum() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let u = Ty::union(vec![enum_variant("Cmp", "Less"), Ty::type_var("T")]);
        assert_eq!(
            unify_into(
                &u,
                &enum_ty("Cmp"),
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn ground_partial_enum_union_is_disjoint_from_enum() {
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let u = Ty::union(vec![
            enum_variant("Cmp", "Less"),
            enum_variant("Cmp", "Equal"),
        ]);
        assert_eq!(
            unify_into(
                &u,
                &enum_ty("Cmp"),
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::No
        );
    }

    #[test]
    fn union_with_var_vs_single_class_overlaps_via_collapse() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let c = || crate::test_roots::class("C");
        let u = Ty::union(vec![c(), Ty::type_var("T")]);
        assert_eq!(
            unify_into(
                &u,
                &c(),
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_with_literal_and_var_vs_base_overlaps_via_collapse() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let u = Ty::union(vec![int_literal(1), Ty::type_var("T")]);
        assert_eq!(
            unify_into(
                &u,
                &Ty::int(),
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn union_with_var_vs_unrelated_single_is_disjoint() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let u = Ty::union(vec![crate::test_roots::class("D"), Ty::type_var("T")]);
        let c = crate::test_roots::class("C");
        assert_eq!(
            unify_into(
                &u,
                &c,
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::No
        );
    }

    #[test]
    fn variable_binds_to_unknown() {
        let vars = vec![param("T")];
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &Ty::type_var("T"),
                &Ty::unknown(),
                &vars,
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::Yes
        );
    }

    #[test]
    fn unknown_is_disjoint_from_distinct_concrete() {
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        assert_eq!(
            unify_into(
                &Ty::unknown(),
                &Ty::int(),
                &[],
                &crate::test_roots::alias_ctx(&aliases),
                &mut bindings
            ),
            Overlap::No
        );
    }

    fn pigeonhole_overlap(holes: usize, pigeons: usize) -> Overlap {
        let vars: Vec<ParamTy> = (0..holes)
            .map(|i| ParamTy::new(0, Name::new(format!("T{i}"))))
            .collect();
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let pair = |a: Ty, b: Ty| crate::test_roots::class_with_args("Pair", vec![a, b]);
        let xs: Vec<Ty> = (0..holes)
            .map(|i| {
                let t = Ty::type_var(&format!("T{i}"));
                pair(t.clone(), t)
            })
            .collect();
        let ys: Vec<Ty> = (0..pigeons)
            .map(|i| {
                let a = crate::test_roots::class(&format!("A{i}"));
                pair(a.clone(), a)
            })
            .collect();
        unify_union_members(
            &xs,
            &ys,
            &vars,
            &crate::test_roots::alias_ctx(&aliases),
            &mut bindings,
        )
    }

    #[test]
    fn union_overlap_small_pigeonhole_is_decided() {
        assert_eq!(pigeonhole_overlap(4, 5), Overlap::No);
    }

    #[test]
    fn union_overlap_pigeonhole_is_unknown() {
        assert_eq!(pigeonhole_overlap(5, 6), Overlap::Unknown);
    }

    fn three_sat_overlap(num_vars: usize, clauses: &[[(usize, bool); 3]]) -> Overlap {
        let aliases = std::collections::HashMap::default();
        let mut bindings = TypeBindings::default();
        let v = |i: usize| Ty::type_var(&format!("V{i}"));
        let val = |b: bool| crate::test_roots::class(if b { "Pos" } else { "Neg" });
        let mut xs: Vec<Ty> = Vec::new();
        let mut ys: Vec<Ty> = Vec::new();
        for (j, clause) in clauses.iter().enumerate() {
            let tag = crate::test_roots::class(&format!("C{j}"));
            xs.push(crate::test_roots::class_with_args(
                "Cl",
                vec![tag.clone(), v(clause[0].0), v(clause[1].0), v(clause[2].0)],
            ));
            for sp in [true, false] {
                for sq in [true, false] {
                    for sr in [true, false] {
                        let satisfied =
                            (sp == clause[0].1) || (sq == clause[1].1) || (sr == clause[2].1);
                        if satisfied {
                            ys.push(crate::test_roots::class_with_args(
                                "Cl",
                                vec![tag.clone(), val(sp), val(sq), val(sr)],
                            ));
                        }
                    }
                }
            }
        }
        xs.push(Ty::type_var("ABSORB"));
        let mut vars: Vec<ParamTy> = (0..num_vars)
            .map(|i| ParamTy::new(0, Name::new(format!("V{i}"))))
            .collect();
        vars.push(param("ABSORB"));
        unify_union_members(
            &xs,
            &ys,
            &vars,
            &crate::test_roots::alias_ctx(&aliases),
            &mut bindings,
        )
    }

    fn unsat_exclusion_clauses(n: usize) -> Vec<[(usize, bool); 3]> {
        assert!(n >= 3);
        let mut clauses = Vec::new();
        for mask in 0..(1usize << n) {
            let lit = |i: usize| (i, (mask >> i) & 1 == 0);
            clauses.push([lit(0), lit(1), lit(2)]);
        }
        clauses
    }

    #[test]
    fn union_overlap_three_sat_satisfiable_is_yes() {
        assert_eq!(
            three_sat_overlap(3, &[[(0, true), (1, true), (2, true)]]),
            Overlap::Yes,
        );
    }

    #[test]
    fn union_overlap_three_sat_unsatisfiable_is_no() {
        let clauses = unsat_exclusion_clauses(3);
        assert_eq!(three_sat_overlap(3, &clauses), Overlap::No);
    }

    #[derive(Default)]
    struct TestGenericAliasMap {
        aliases: HashMap<DeclName, Ty>,
        generic_aliases: HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    }

    impl TestGenericAliasMap {
        fn add_g1(&mut self, name: &str, p: &ParamTy, body: Ty) {
            self.generic_aliases.insert(
                crate::test_roots::local(Name::new(name)),
                (vec![p.clone()], body),
            );
        }

        fn ctx(&self) -> AliasEquivCtx<'_> {
            AliasEquivCtx {
                aliases: self,
                lang: crate::test_roots::lang(),
                tuple_elements: TupleElements::StopAtDisjoint,
            }
        }
    }

    impl AliasMap for TestGenericAliasMap {
        fn get(&self, name: &DeclName) -> Option<&Ty> {
            self.aliases.get(name)
        }

        fn get_generic(&self, name: &DeclName) -> Option<(&[ParamTy], &Ty)> {
            self.generic_aliases
                .get(name)
                .map(|(params, body)| (params.as_slice(), body))
        }
    }

    fn g1(name: &str, arg: Ty) -> Ty {
        Ty::GenericTypeAlias(crate::test_roots::local(Name::new(name)), Box::new([arg]))
    }

    #[test]
    fn var_under_union_with_aliases_inspects_generic_alias_body() {
        let t = param("T");
        let tv = Ty::TypeVar(t.clone());
        let box_of = |arg| crate::test_roots::class_with_args("Box", vec![arg]);
        let mut map = TestGenericAliasMap::default();
        map.add_g1(
            "U",
            &t,
            Ty::union(vec![box_of(tv.clone()), box_of(Ty::Unknown)]),
        );
        map.add_g1("Wrap", &t, box_of(tv.clone()));
        let ctx = map.ctx();

        let (u_t, w_t) = (g1("U", tv.clone()), g1("Wrap", tv));
        assert!(var_under_union_with_aliases(&t, &u_t, &ctx));
        let siblings = Ty::Tuple(Box::new([g1("U", Ty::int()), u_t]));
        assert!(var_under_union_with_aliases(&t, &siblings, &ctx));
        assert!(!var_under_union_with_aliases(&t, &w_t, &ctx));
        assert!(var_under_union_with_aliases(
            &t,
            &Ty::union(vec![w_t, Ty::int()]),
            &ctx
        ));
    }

    #[test]
    fn generic_alias_head_expansion_exhaustion_returns_unknown() {
        let t = param("T");
        let vars = [t.clone()];
        let mut map = TestGenericAliasMap::default();
        map.add_g1("Id", &t, Ty::TypeVar(t.clone()));
        let ctx = map.ctx();
        let nest = |n| (0..n).fold(Ty::TypeVar(t.clone()), |acc, _| g1("Id", acc));

        let mut b = TypeBindings::default();
        let deep = nest(MAX_ALIAS_HEAD_EXPANSIONS + 1);
        assert_eq!(
            unify_into(&deep, &Ty::int(), &vars, &ctx, &mut b),
            Overlap::Unknown
        );
        assert_eq!(
            cover(&deep, &Ty::int(), &vars, &ctx, &mut b),
            Overlap::Unknown
        );
        let ok = nest(MAX_ALIAS_HEAD_EXPANSIONS);
        assert_eq!(
            unify_into(&ok, &Ty::int(), &vars, &ctx, &mut b),
            Overlap::Yes
        );
        assert_eq!(b.get(&t), Some(&Ty::int()));
    }

    #[test]
    fn occurs_check_normalizes_nested_generic_aliases_before_rejecting() {
        let (x, t, u) = (param("X"), param("T"), param("U"));
        let (xv, uv) = (Ty::TypeVar(x.clone()), Ty::TypeVar(u.clone()));
        let mut map = TestGenericAliasMap::default();
        map.add_g1("A", &x, Ty::union(vec![xv.clone(), Ty::Unknown]));
        map.add_g1("Id", &x, xv.clone());
        map.add_g1("Const", &x, Ty::Int);
        map.add_g1("Loop", &x, g1("Loop", xv.clone()));
        let boom = g1("Boom", xv);
        map.add_g1("Boom", &x, Ty::Tuple(Box::new([boom.clone(), boom])));
        let ctx = map.ctx();

        let vars = [t.clone(), u.clone()];
        let pair = |a, b| crate::test_roots::class_with_args("Pair", vec![a, b]);
        let lhs = pair(Ty::TypeVar(t.clone()), Ty::TypeVar(t));
        let run = |elem: Ty| {
            let mut b = TypeBindings::default();
            let rhs = pair(uv.clone(), Ty::list(elem));
            (unify_into(&lhs, &rhs, &vars, &ctx, &mut b), b)
        };

        let (res, b) = run(g1("A", uv.clone()));
        assert_eq!(
            (res, b.get(&u)),
            (Overlap::Yes, Some(&Ty::list(Ty::unknown())))
        );
        let (res, b) = run(g1("Const", uv.clone()));
        assert_eq!((res, b.get(&u)), (Overlap::Yes, Some(&Ty::list(Ty::int()))));
        assert_eq!(run(g1("Id", uv.clone())).0, Overlap::No);
        let deep = (0..MAX_BIND_ALIAS_DEPTH).fold(g1("A", uv.clone()), |acc, _| g1("Id", acc));
        assert_eq!(run(deep).0, Overlap::Unknown);
        assert_eq!(run(g1("Loop", uv.clone())).0, Overlap::Unknown);
        let mut b = TypeBindings::default();
        let boom_list = Ty::list(g1("Boom", uv));
        assert_eq!(
            bind_unify_var(&u, &boom_list, &vars, &ctx, &mut b, 0),
            Overlap::Unknown
        );
    }
}

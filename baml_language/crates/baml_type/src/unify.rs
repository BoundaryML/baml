//! Shared equality-unification core over [`Ty`] — the tri-state [`Overlap`] engine.
//!
//! Answers "is there a substitution of the given unification variables under which
//! these two types are the *same* type?", with unions compared as ACI sets
//! (associative/commutative/idempotent) via a bounded covering search. Two consumers
//! build different top-level questions on it:
//!
//! - interface coherence (the type provider's `impls_conflict`): do two impl
//!   subjects share a common instance?
//! - pattern reachability ([`crate::pattern_overlap`]): can a `match`/`is` pattern's
//!   value set intersect a scrutinee member's under some realization of the
//!   in-scope rigid type variables?
//!
//! Also home to the supporting normalization the engine assumes — `nf` (the union
//! canonical form) and the pre-normalized package alias map
//! (`normalized_alias_map`) — and the shared [`TypeBindings`] substitution map.

use std::collections::HashMap;

use baml_base::{LangRoots, Literal, Name};
use rustc_hash::FxHashMap;

use crate::{
    DeclName, FunctionParamTy, FunctionShape, Head, ParamTy, Ty,
    normalize::{TypeContext as _, WellKnownHead, well_known_decl},
};

/// A [`TypeContext`](crate::normalize::TypeContext) for structural type
/// **equivalence** that expands env but
/// leaves every *nominal* fact opaque: no enum-completeness collapse, no interface
/// membership or `requires`, no type-variable bounds, no associated-type bounds,
/// and no projection reduction.
///
/// This is the context for coherence unification and MIR dispatch matching — every
/// site that asks "do these two already-lowered impl-head / dispatch shapes denote
/// the same type?". It is deliberately fact-poor for two reasons:
///
/// 1. **Termination.** Resolving a projection or an interface membership here would
///    re-enter impl resolution (`project`/`implements_interface` →
///    `resolve_impl` → the matcher → here) with no bound — the matcher is
///    itself a link in that chain. Union-member absorption inside
///    [`crate::normalize`]'s canonicalizer reaches `implements_interface`, so a
///    context that answered it would loop, not merely mis-answer.
/// 2. **Sufficiency.** Invariant equality needs none of it. An unreduced projection
///    or an unabsorbed `C | dyn I` is a faithful *opaque leaf* for equality — two
///    such spellings are equal iff structurally equal, which is exactly the
///    conservative answer these sites want (fewer coincidental equalities ⇒
///    fail-closed coherence, fewer over-eager dispatch matches).
///
/// Alias expansion *is* supplied, because two spellings that differ only by an alias
/// (`type BI = Box<int>` vs `Box<int>`) genuinely denote the same type. Recursive
/// env are handled by the canonicalizer's own μ-folding (an alias re-encountered
/// mid-expansion becomes a recursion variable), so no precomputed recursive-alias set
/// is needed here.
///
/// The result is *canonical structural* equivalence: it applies the set-theoretic
/// simplifications that hold regardless of nominal facts (`never` removal,
/// `1 | int == int`, `unknown` absorption, invariant container recursion) while
/// treating enums, interfaces, type variables, and projections as opaque leaves.
pub struct AliasEquivCtx<'a> {
    pub aliases: &'a dyn AliasMap,
    pub lang: LangRoots,
    pub tuple_elements: TupleElements,
}

/// How [`unify_into`] unifies the elements of two same-arity tuples. The
/// verdict is the same either way; only the bindings left behind by a `No`
/// differ, and `cover`'s conservative `Yes` for an interface member opposite
/// an alias of that interface keeps them for the rest of the covering search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TupleElements {
    StopAtDisjoint,
    All,
}

pub trait AliasMap {
    fn get(&self, name: &DeclName) -> Option<&Ty>;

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
        // Opaque: reducing here would re-enter impl resolution unboundedly (see the
        // type-level doc). An unreduced projection is a faithful leaf for equality.
        crate::normalize::ProjectionStep::Opaque
    }
}

pub type TypeBindings = FxHashMap<ParamTy, Ty>;

/// Three-valued result of an overlap decision. Overlap is undecidable in general
/// (it's ACI-unification — NP-hard — once unions with variables are involved), so
/// the checker can report "couldn't tell" rather than guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlap {
    Yes,
    No,
    /// Could not be decided within the search bounds (a too-large or
    /// variable-bearing union). Callers treat it as a possible overlap (the sound
    /// direction) but report it distinctly.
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

/// Recursion-depth cap for `unify_into` and the covering search it drives. Two
/// *distinct* recursive type env as impl subjects (`type R = Box<R>` /
/// `type S = Box<S>`, or a recursive union arg like `type U = int | Box<U>`)
/// expand head-first forever — `Box<R>` vs `Box<S>` is never `is_same_normalized_type`
/// (the Mu binders carry the distinct alias names), so the structural arm keeps
/// descending. Unlike a cycle that *repeats* a goal, this *grows* without repeating, so
/// a visited-set can't catch it; a fixed depth backstop (rustc's `recursion_limit`
/// approach, also used by the runtime resolver's `MAX_OBLIGATION_DEPTH`) does. Realistic
/// type nesting is shallow (single digits), so only pathological recursive env reach
/// this — at which point unification fails closed to `Overlap::Unknown` (→ "too complex
/// to prove disjoint; simplify"), which is sound: the pair is rejected rather than
/// crashing, and such env genuinely *do* overlap anyway.
pub const MAX_UNIFY_DEPTH: usize = 256;

/// Whether `ty` contains a type variable drawn from `generic_params`, anywhere in its
/// structure (constructor args, union members, interface args and associated
/// bindings, function components).
///
/// NOTE: the total wildcard predates the per-item-arm convention; in particular an
/// `AssociatedTypeProjection` falls through it and is treated as variable-free even
/// when its base mentions a param — callers that need realized inputs guard with
/// `RealizedTy::try_from` as well.
pub fn contains_bound_typevar(ty: &Ty, generic_params: &[ParamTy]) -> bool {
    match ty {
        Ty::TypeVar(name) => generic_params.contains(name),
        Ty::Class(_, args) | Ty::Union(args) | Ty::Tuple(args) => args
            .iter()
            .any(|arg| contains_bound_typevar(arg, generic_params)),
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

/// The caller obligation from `PatternOverlapEnv::vars` as a checkable
/// predicate: every `TypeVar` occurring in `ty` - associated-type projection
/// bases and interface pins included - is one of `vars`. A verdict of `No`
/// from the overlap oracle is only trustworthy when both inputs satisfy this
/// (an out-of-scope variable is an opaque atom the oracle cannot see).
pub fn all_typevars_within(ty: &Ty, vars: &[ParamTy]) -> bool {
    match ty {
        Ty::TypeVar(name) => vars.contains(name),
        Ty::Class(_, args) | Ty::Union(args) | Ty::Tuple(args) => {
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

/// Whether `name` occurs anywhere *inside a union* within `ty`. A bounded param that
/// does is bound by `cover_search` to one of several possible witnesses, so its
/// `chase_var` representative is non-principal — see the bound-refutation passes in
/// `interfaces::coherence` and `pattern_overlap`.
pub fn var_under_union(param: &ParamTy, ty: &Ty) -> bool {
    fn occurs(param: &ParamTy, ty: &Ty, in_union: bool) -> bool {
        match ty {
            Ty::TypeVar(candidate) => in_union && candidate == param,
            Ty::Union(members) => members.iter().any(|m| occurs(param, m, true)),
            Ty::Class(_, args) | Ty::Tuple(args) => args.iter().any(|a| occurs(param, a, in_union)),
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

pub type EnumVariants<'a> = &'a dyn Fn(&DeclName) -> Option<Vec<Name>>;

/// Normalize a type toward the union canonical form the covering solver assumes
/// (the db-aware part of CNF), recursing into every argument. For unions this flattens
/// nested unions, drops `never`, absorbs `unknown`, deduplicates, drops members subsumed
/// by a co-member (`1 | int → int`, `Color.Red | Color → Color`), and folds a *complete*
/// finite base back to its base (`true | false → bool`; all of an enum's variants → the
/// enum, via `enum_variants`). A var-bearing union opposite a finite base — which cannot
/// be folded away — is handled conservatively in `unify_into`. The variant of a
/// one-variant enum is that enum.
pub fn nf(ty: &Ty, enum_variants: EnumVariants) -> Ty {
    match ty {
        Ty::Union(members) => normalize_union(
            members.iter().map(|m| nf(m, enum_variants)).collect(),
            enum_variants,
        ),
        // Not left to `map_children`: `map_tys` also puts the pins in name order.
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(nf(base, enum_variants)),
            interface: Box::new(interface.map_tys(|t| nf(t, enum_variants))),
            member: member.clone(),
        },
        Ty::EnumVariant(name, _)
            if enum_variants(name).is_some_and(|variants| variants.len() == 1) =>
        {
            Ty::Enum(name.clone())
        }
        _ => ty.map_children(&mut |child| nf(child, enum_variants)),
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

    // Canonical member order: overlap decisions are order-insensitive (they go through
    // `is_same_normalized_type` / set-covering), but a deterministic order keeps `nf`'s
    // output stable across runs, avoiding spurious Salsa-cache churn.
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

/// Resolve a chain of top-level type aliases to the underlying type via `env`.
/// A chain that returns to an alias it has read names no type (a separate
/// diagnostic), and stops there. Only the *head* is resolved — aliases nested
/// under a constructor are handled by `is_same_normalized_type`. Mirrors
/// `expand_type_alias` in the diagnostics layer so the coherence valid-subject
/// gate sees through the same env the E0138 concreteness gate does.
pub fn expand_alias_head(ty: &Ty, env: &AliasEquivCtx<'_>) -> Ty {
    let mut current = ty;
    let mut seen: Vec<&DeclName> = Vec::new();
    while let Ty::TypeAlias(qtn) = current
        && !seen.contains(&qtn)
        && let Some(next) = env.aliases.get(qtn)
    {
        seen.push(qtn);
        current = next;
    }
    current.clone()
}

/// Symmetric first-order **equality** unification: is there a substitution of the
/// unification variables `vars` (the caller's bindable set — coherence's two
/// renamed-disjoint impl param lists, or pattern overlap's shared rigid scope; either
/// side may bind) that makes `x` and `y` the *same* type? Returns the tri-state
/// `Overlap`, committing the binding on `Yes`. This is the structural engine of the
/// overlap checks — invariant constructor args (and coherence's for-types) must be
/// *equal* for two subjects to share a common instance.
///
/// Equality, not subtyping: `int` and `Literal(1)` are distinct types here (`No`), as
/// are `K<int>` and `K<1>`. The `literal <: base` / `variant <: enum` subtyping lives in
/// `cover` (the covering oracle, its only consumer). Variants with no structural arm
/// fall through to `No`: anything equal already unified above via the normalizer, so the
/// rest are disjoint — conservative, losing precision only for var-bearing
/// function-typed args (never impl subjects today), treated as disjoint.
/// Public entry: unify two types starting at depth 0. Delegates to the recursive
/// worker `unify_into_at`; this wrapper keeps the (many) call sites and tests
/// depth-agnostic.
pub fn unify_into(
    x: &Ty,
    y: &Ty,
    vars: &[ParamTy],
    env: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
) -> Overlap {
    unify_into_at(x, y, vars, env, bindings, 0)
}

/// Recursive unification worker. `depth` accumulates across the whole mutually-recursive
/// cycle (structural args *and* the covering search), so a non-terminating recursive-alias
/// expansion is caught by the [`MAX_UNIFY_DEPTH`] backstop rather than overflowing the
/// stack.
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
    let x = expand_alias_head(&x, env);
    let y = expand_alias_head(&y, env);

    // The error sentinels never unify: an unresolved for-type or arg (`Unknown`)
    // or a type that already errored (`Error`) carries its own diagnostic, so
    // treating it as a common instance would stack a spurious overlap — and
    // `Error` is "compatible with anything" downstream, which would *admit* a
    // bogus overlap (the dangerous direction). The *inhabited* top type `unknown`
    // (`Unknown`) is deliberately not bailed here: it binds an opposing
    // variable (below), and is otherwise a distinct atomic type compared by
    // equality — `Box<unknown>` is disjoint from `Box<int>`, exactly how the
    // runtime resolver matches it.
    if matches!(x, Ty::Error) || matches!(y, Ty::Error) {
        return Overlap::No;
    }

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
            // Generic args *and* associated bindings are part of an interface-existential
            // type's identity: `I<Item=int>` and `I<Item=string>` are distinct (disjoint)
            // types, because coherence gives each concrete type a single `impl I`, hence
            // one `Item`. (Distinct from the *impl's own* interface, where the bindings
            // are outputs and dropped by `renamed_subject`.)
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
                call: xc,
                params: xp,
                ret: xr,
                lends: xl,
                throws: xt,
            },
            Ty::Function {
                call: yc,
                params: yp,
                ret: yr,
                lends: yl,
                throws: yt,
            },
        ) if FunctionShape::new(*xc, xp.iter().map(FunctionParamTy::shape), xl.as_deref())
            .same(&FunctionShape::new(
                *yc,
                yp.iter().map(FunctionParamTy::shape),
                yl.as_deref(),
            )) =>
        {
            let mut result = Overlap::Yes;
            for (p, q) in xp.iter().zip(yp.iter()) {
                result = result.and(unify_into_at(&p.ty, &q.ty, vars, env, bindings, depth + 1));
            }
            result
                .and(unify_into_at(xr, yr, vars, env, bindings, depth + 1))
                .and(unify_into_at(xt, yt, vars, env, bindings, depth + 1))
        }
        // Unions compare by covering on their member sets (ACI), so a non-union
        // operand is treated as the singleton union `{S}` and routed through the same
        // covering. That decides a variable- or literal-bearing union opposite a single
        // type precisely: `1 | T` vs `int` overlaps at `T = int` (`1 <: int` collapses),
        // `true | T` vs `bool` at `T = false`, and `C | T` vs `C` at `T = C`
        // (idempotency), while `D | T` vs `C` (with `C ≠ D`) stays disjoint. Routing
        // *every* union here — not only `Union` vs `Union` — is what stops a var-bearing
        // union opposite a single type from being wrongly judged disjoint by the
        // wildcard arm below. (The finite-base residual `true | T` / `Cmp.Less | T` is
        // covered precisely via `cover`'s `literal <: base` / `variant <: enum` oracle.)
        (Ty::Union(xm), Ty::Union(ym)) => {
            unify_union_members_at(xm, ym, vars, env, bindings, depth + 1)
        }
        (Ty::Union(xm), _) => {
            unify_union_members_at(xm, std::slice::from_ref(&y), vars, env, bindings, depth + 1)
        }
        (_, Ty::Union(ym)) => {
            unify_union_members_at(std::slice::from_ref(&x), ym, vars, env, bindings, depth + 1)
        }
        // An associated-type projection could stand for any concrete type, so under the
        // possible-worlds view there IS an instantiation where it coincides with the
        // opposing type — i.e. the impls *could* overlap. Answer `Yes` (conservatively
        // reject as overlapping), NOT `Unknown` (which is reserved for search-budget
        // exhaustion and renders a different "too complex — simplify" diagnostic). Today
        // projections in impl headers are `CyclicHeader`-rejected before reaching here,
        // so this is defense-in-depth against a future path that admits them.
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

/// Unify two interface-existentials' associated bindings (`Item=…`) — a conjunction
/// over names common to both. A name on only one side does not constrain (conservative:
/// well-formed existentials specify the same associated types, so this is exact in
/// practice; a missing name only ever loosens toward `Yes`, never a wrong `No`).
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

    // Build the covering obligations. A side with a bare variable absorbs the *other*
    // side's leftovers, so only its own rigids must be covered (one direction). With no
    // bare variable anywhere, equality requires *mutual* covering (both directions),
    // solved jointly so the substitution chosen for one direction is consistent with
    // the other (a greedy two-pass would be unsound).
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
        Ty::Union(members) => {
            normalize_union_members(members.iter().map(|m| rewrite_ty(m, rewrite)))
        }
        // Not left to `map_children`: `map_tys` also puts the pins in name order.
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(rewrite_ty(base, rewrite)),
            interface: Box::new(interface.map_tys(|t| rewrite_ty(t, rewrite))),
            member: member.clone(),
        },
        // Function values are realized: a function type carries no generics of
        // its own, only free typevars from the enclosing context, so there is
        // nothing to shadow and the rewrite recurses into it like the rest.
        _ => ty.map_children(&mut |child| rewrite_ty(child, rewrite)),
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

/// Whether this pair's subtyping cannot be decided without the impl registry, so the
/// covering oracle must fall back to a conservative `Yes`: a concrete type vs an
/// interface (needs `C implements I`) or two *different* interfaces (needs `I requires J`).
/// Two interfaces of the *same* name are decided precisely by
/// `unify_into` (generic args + associated bindings), so they are **not** conservative.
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

/// Bind unification variable `n` to (already-chased) `t`, unifying with any
/// existing binding and rejecting cyclic bindings (the occurs check).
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
    if !occurs_in(n, t, vars, bindings) {
        bindings.insert(n.clone(), t.clone());
        return Overlap::Yes;
    }
    // A type is its value set, so `n` may occur in how `t` is written but not
    // in what it denotes: with `W` bound to `unknown`, `(n | W)[]` is
    // `unknown[]`.
    let denoted = crate::normalize::normalize(&substitute_chased(t, vars, bindings), env);
    if let Ty::TypeVar(tn) = &denoted
        && tn == n
    {
        return Overlap::Yes;
    }
    if occurs_in(n, &denoted, vars, bindings) {
        return Overlap::No;
    }
    bindings.insert(n.clone(), denoted);
    Overlap::Yes
}

/// `t` with every bound unification variable in it replaced by what it is bound
/// to. Ends because no binding reaches its own variable (the occurs check).
fn substitute_chased(t: &Ty, vars: &[ParamTy], bindings: &TypeBindings) -> Ty {
    rewrite_ty(t, &mut |node| match node {
        Ty::TypeVar(_) => {
            let chased = chase_var(node, vars, bindings);
            (chased != *node).then(|| substitute_chased(&chased, vars, bindings))
        }
        _ => None,
    })
}

/// Occurs check: does unification variable `n` appear anywhere in `t` (chasing
/// bound vars)? A positive answer means binding `n := t` would build an
/// infinite type, so the two subjects have no finite common instance.
fn occurs_in(n: &ParamTy, t: &Ty, vars: &[ParamTy], bindings: &TypeBindings) -> bool {
    let t = chase_var(t, vars, bindings);
    match &t {
        Ty::TypeVar(m) => m == n,
        Ty::Class(_, args) | Ty::Union(args) | Ty::Tuple(args) => {
            args.iter().any(|a| occurs_in(n, a, vars, bindings))
        }
        Ty::Interface(_, args, assoc) => {
            args.iter().any(|a| occurs_in(n, a, vars, bindings))
                || assoc.iter().any(|(_, ty)| occurs_in(n, ty, vars, bindings))
        }
        Ty::List(inner) => occurs_in(n, inner, vars, bindings),
        Ty::Map {
            key: k, value: v, ..
        }
        | Ty::Future(k, v) => occurs_in(n, k, vars, bindings) || occurs_in(n, v, vars, bindings),
        Ty::AssociatedTypeProjection {
            base, interface, ..
        } => {
            occurs_in(n, base, vars, bindings)
                || interface.tys().any(|t| occurs_in(n, t, vars, bindings))
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .any(|FunctionParamTy { ty, .. }| occurs_in(n, ty, vars, bindings))
                || occurs_in(n, ret, vars, bindings)
                || occurs_in(n, throws, vars, bindings)
        }
        // Leaf types hold no nested type, so a variable cannot occur in them. Listed
        // explicitly (no total wildcard) so a new `Ty` variant must be classified here.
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
                call: crate::CallKind::Shared,
                params: Box::new([crate::FunctionParamTy::required(None, param)]),
                ret: Box::new(Ty::int()),
                lends: None,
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

    /// `child` in every position of a `Ty`.
    fn everywhere(child: &Ty, pins: [&str; 2]) -> Ty {
        let head = || crate::test_roots::local(Name::new("Head"));
        crate::test_roots::in_every_position!(
            Ty,
            FunctionParamTy,
            Interface,
            head(),
            pins,
            child.clone()
        )
    }

    // In both tests below, rebuilding puts a projection's pins in name order.

    #[test]
    fn nf_reaches_every_position() {
        let redundant = Ty::Union(Box::new([Ty::Int, int_literal(1), Ty::Never]));
        assert_eq!(
            nf(&everywhere(&redundant, ["B", "A"]), &stub_enum_variants),
            everywhere(&Ty::Int, ["A", "B"])
        );
    }

    #[test]
    fn substitution_reaches_every_position_and_normalizes_unions() {
        // `T | never | (int | 1)` at `T = int` is `int | 1`: flat and without
        // repeats, but only `nf` drops a literal beside its base.
        let int_or_one = Ty::Union(Box::new([Ty::Int, int_literal(1)]));
        let union = Ty::Union(Box::new([
            Ty::TypeVar(param("T")),
            Ty::Never,
            int_or_one.clone(),
        ]));
        let bindings = std::iter::once((param("T"), Ty::Int)).collect();
        assert_eq!(
            substitute_ty(&everywhere(&union, ["B", "A"]), &bindings),
            everywhere(&int_or_one, ["A", "B"])
        );
    }

    #[test]
    fn a_rewrite_answer_is_not_rewritten_again() {
        // `T = T[]`: the answer holds `T`, and is taken as it is.
        let t: Ty = Ty::TypeVar(param("T"));
        let bindings = std::iter::once((param("T"), Ty::list(t.clone()))).collect();
        assert_eq!(
            substitute_ty(&Ty::list(t.clone()), &bindings),
            Ty::list(Ty::list(t))
        );
    }
}

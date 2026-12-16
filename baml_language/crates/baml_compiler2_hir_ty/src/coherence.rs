//! Interface coherence (I7): no two `implements` blocks of the same interface
//! may overlap ([`package_coherence_diagnostics`] for source impls,
//! [`source_mounted_impl_conflict`] for a source impl against a mounted
//! dependency's export row).
//!
//! Overlap between two impl subjects is decided by the shared
//! equality-unification engine ([`baml_type::unify`]): both impls' generic
//! params are renamed to disjoint unification variables (rustc's overlap
//! check instantiates both impls with fresh inference vars the same way),
//! the for-types and interface args must unify position-wise, and a bound a
//! pinned param provably violates makes the pair disjoint (checked at
//! realized witnesses only - a wrong negative would admit an overlapping
//! pair).

use std::cell::OnceCell;

use baml_base::{Name, Span};
pub use baml_type::unify::Overlap;
use baml_type::{
    DeclName, FunctionParamTy, ParamTy, RealizedTy, Ty,
    interned::{ClosedInterface, InferInterface},
    normalize::TypeContext as _,
    unify::{
        AliasEquivCtx, EnumVariants, TupleElements, TypeBindings, contains_bound_typevar, nf,
        rewrite_ty, substitute_ty, unify_into, var_under_union,
    },
};

use crate::{
    impls::{ImplFacts, package_impl_locs},
    interfaces::{
        ImplData, enum_variant_names, impl_data, impl_data_source_map, interface_loc_qtn,
        normalized_alias_map,
    },
};

/// Map an overlap result to a reportable violation: `None` = disjoint (no
/// diagnostic); `Some(indeterminate)` = report it, where `indeterminate` is
/// `true` for the conservative "couldn't prove disjoint" case.
fn overlap_violation(overlap: Overlap) -> Option<bool> {
    match overlap {
        Overlap::No => None,
        Overlap::Yes => Some(false),
        Overlap::Unknown => Some(true),
    }
}

/// A coherence violation: two implementations of the same interface that overlap,
/// or that could not be proven disjoint. With no specialization, either is a hard
/// error; `indeterminate` lets the caller word the diagnostic correctly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoherenceViolation {
    /// The offending impl. Always owned by the package being checked, so the
    /// diagnostic lands on a file the user can edit.
    pub primary: Span,
    /// The impl it overlaps with. May live in a dependency package.
    pub secondary: Span,
    /// `true` when overlap could be neither proven nor disproven (conservatively
    /// rejected) rather than a definite overlap.
    pub indeterminate: bool,
}

/// Per-package interface coherence check.
///
/// Reports overlapping implementations of the same interface across the whole
/// package *and its dependency closure* — the BAML analog of rustc's per-crate
/// coherence plus knowability. Only pairs with at least one impl owned by
/// `pkg_id` are reported; dependency-internal conflicts are attributed to the
/// dependency when *its* coherence is checked, so nothing is double-reported.
#[salsa::tracked(returns(ref))]
pub fn package_coherence_diagnostics(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<CoherenceViolation> {
    let mut own = package_impls_with_spans(db, pkg_id);
    // Every reported pair contains an implementation owned by this package.
    // With none, dependency preparation and alias normalization cannot affect
    // the result. Reading `own` still tracks later additions of local impls.
    if own.is_empty() {
        return Vec::new();
    }
    // Sort by source position so the overlap attribution tracks a stable textual order
    // rather than query iteration order, and stays stable when an unrelated item is
    // added. Key on `(file_id, start, end)`: a package spans multiple files, and keying
    // on the start offset alone makes two impls at the same offset in *different* files
    // tie and fall back to a nondeterministic order.
    own.sort_by_key(|p| {
        (
            p.span.file_id.as_u32(),
            u32::from(p.span.range.start()),
            u32::from(p.span.range.end()),
        )
    });
    let deps = baml_compiler2_hir::package::package_dependency_closure(db, pkg_id);

    // Partition own and dependency impls by implemented interface: impls of
    // distinct interfaces can never overlap, so bucketing avoids O(O^2 + O*D)
    // cross-interface scans and skips `normalized_alias_map` completely when
    // every own impl has a unique interface with no dependency partner.
    let mut own_by_iface: rustc_hash::FxHashMap<DeclName, Vec<&PreparedImpl<'_>>> =
        rustc_hash::FxHashMap::default();
    let mut iface_order: Vec<DeclName> = Vec::new();
    for own_impl in &own {
        let Some(ref qtn) = own_impl.interface else {
            continue;
        };
        own_by_iface
            .entry(qtn.clone())
            .or_insert_with(|| {
                iface_order.push(qtn.clone());
                Vec::new()
            })
            .push(own_impl);
    }

    let dep_impls: Vec<PreparedImpl<'_>> = deps
        .iter()
        .flat_map(|dep| package_impls_with_spans(db, *dep))
        .filter(|dep| {
            dep.interface
                .as_ref()
                .is_some_and(|q| own_by_iface.contains_key(q))
        })
        .collect();

    let mut dep_by_iface: rustc_hash::FxHashMap<&DeclName, Vec<&PreparedImpl<'_>>> =
        rustc_hash::FxHashMap::default();
    for dep in &dep_impls {
        if let Some(ref qtn) = dep.interface {
            dep_by_iface.entry(qtn).or_default().push(dep);
        }
    }

    let has_any_pair = iface_order.iter().any(|qtn| {
        own_by_iface[qtn].len() >= 2 || dep_by_iface.get(qtn).is_some_and(|d| !d.is_empty())
    });
    if !has_any_pair {
        return Vec::new();
    }

    // Type aliases (own package plus dependency exports), pre-normalized so
    // alias-referencing for-types and interface args are compared by the same
    // union laws as their spelled-out forms.
    let aliases = normalized_alias_map(db, pkg_id);

    let mut violations = Vec::new();
    for qtn in &iface_order {
        let own_group = &own_by_iface[qtn];
        let dep_group = dep_by_iface.get(qtn).map_or(&[][..], Vec::as_slice);
        // BEP-104: `default implements` never overlaps with explicit `implements`
        // (Rule 2: explicit completely replaces default), and at most one
        // `default implements` may exist for an interface (uniqueness).
        let (default_own, explicit_own): (Vec<_>, Vec<_>) = own_group
            .iter()
            .copied()
            .partition(|p| baml_compiler2_hir::item_data::impl_block_data(db, p.loc).is_default);
        let explicit_dep: Vec<_> = dep_group
            .iter()
            .copied()
            .filter(|p| !baml_compiler2_hir::item_data::impl_block_data(db, p.loc).is_default)
            .collect();
        if let Some(first_default) = default_own.first() {
            for duplicate in &default_own[1..] {
                violations.push(CoherenceViolation {
                    primary: duplicate.span,
                    secondary: first_default.span,
                    indeterminate: false,
                });
            }
        }
        for (i, own_impl) in explicit_own.iter().enumerate() {
            // own × own — each unordered pair once; the later impl carries the error.
            for other in &explicit_own[i + 1..] {
                if let Some(indeterminate) =
                    overlap_violation(impls_conflict(db, pkg_id, own_impl, other, aliases))
                {
                    violations.push(CoherenceViolation {
                        primary: other.span,
                        secondary: own_impl.span,
                        indeterminate,
                    });
                }
            }
            // own × dependency — the owning package's impl carries the error.
            for dep in &explicit_dep {
                if let Some(indeterminate) =
                    overlap_violation(impls_conflict(db, pkg_id, own_impl, dep, aliases))
                {
                    violations.push(CoherenceViolation {
                        primary: own_impl.span,
                        secondary: dep.span,
                        indeterminate,
                    });
                }
            }
        }
    }
    violations
}

/// The impls of `pkg` the overlap check compares, each prepared once, drawn from
/// the canonical `impl_data` substrate.
fn package_impls_with_spans(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<PreparedImpl<'_>> {
    package_impl_locs(db, pkg_id)
        .iter()
        .filter_map(|&loc| {
            let data = impl_data(db, loc).as_ref().ok()?;
            let span = impl_data_source_map(db, loc).impl_span;
            Some(PreparedImpl {
                data,
                span,
                interface: interface_loc_qtn(db, data.interface),
                loc,
                valid_subject: OnceCell::new(),
            })
        })
        .collect()
}

/// An impl prepared for the pairwise overlap loops: the pair-invariant facts —
/// the resolved interface and the subject-validity gate — are computed (or
/// lazily memoized) once per impl instead of recomputed for every pair the
/// impl participates in.
struct PreparedImpl<'db> {
    data: &'db ImplData<'db>,
    span: Span,
    /// The implemented interface, or `None` when it did not resolve (such an
    /// impl conflicts with nothing).
    interface: Option<DeclName>,
    /// The block itself, so the subject gate can read the header's one
    /// validity decision instead of re-deriving it.
    loc: baml_compiler2_hir::loc::ImplLoc<'db>,
    /// Memoized [`Self::valid_subject`]. Lazy because it is only ever
    /// consulted for impls that meet a same-interface partner.
    valid_subject: OnceCell<bool>,
}

impl<'db> PreparedImpl<'db> {
    /// Whether this impl's for-target is a valid implementor, judged on its
    /// normalized spelling.
    ///
    /// An impl whose for-target is not a valid implementor (rejected by the E0138
    /// concreteness gate — union, interface, literal, enum variant, or an error
    /// type) must not contribute a coherence overlap, or it would stack a spurious
    /// E0132 on top of that rejection. The gate MUST judge the same spelling
    /// E0138 judges — the fully *normalized* for-type under the same fact
    /// context — or the two gates disagree and an overlap escapes both: E0138
    /// accepts `implements I for true | false` (it normalizes to the valid
    /// subject `bool`) and `implements I for E.A | E.B` (a complete variant set
    /// normalizes to `E`), so coherence rejecting those spellings on their raw
    /// union heads would wave the pair `impl for bool` + `impl for true | false`
    /// through with no E0132 — and at runtime both fully-realized patterns match
    /// every `bool` receiver: ambiguous dispatch with no diagnostic. (Aliases and
    /// collapses *under* a constructor are resolved later by
    /// `is_same_normalized_type`; only the head matters here.)
    fn valid_subject(&self, db: &'db dyn baml_compiler2_hir::Db) -> bool {
        *self.valid_subject.get_or_init(|| {
            // Read the header's ONE validity decision rather than re-deriving
            // it. Re-deriving is what let this gate and E0138 disagree about
            // the same block: whichever spelling each judged, an impl could
            // be invalid to one and valid to the other, so an overlap either
            // escaped both or got stacked on top of a rejection.
            matches!(
                crate::impls::impl_facts(db, self.loc),
                crate::impls::ImplHeaderResolution::Resolved(_)
            )
        })
    }
}

/// True iff two impls of the *same* interface conflict (overlap with no
/// specialization to rescue them). Distinct interfaces never conflict.
fn impls_conflict<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    a: &PreparedImpl<'db>,
    b: &PreparedImpl<'db>,
    aliases: &std::collections::HashMap<DeclName, Ty>,
) -> Overlap {
    let (Some(a_qtn), Some(b_qtn)) = (&a.interface, &b.interface) else {
        return Overlap::No;
    };
    if a_qtn != b_qtn {
        return Overlap::No;
    }
    // The E0138-mirror gate — see [`PreparedImpl::valid_subject`] for why it
    // must judge the normalized spelling under each impl's own bounds.
    if !a.valid_subject(db) || !b.valid_subject(db) {
        return Overlap::No;
    }
    // NOTE: same-class in-body duplicates are NOT excluded here. Their exclusion
    // (deferring to a separate duplicate-block check) keyed that check on a Display
    // string, which disagreed with coherence's canonicalized equality on reordered /
    // dedupable unions (`Conv<int | string>` vs `Conv<string | int>` in one class) —
    // letting such duplicates escape both checks. Reporting them here as an overlap
    // (E0132) is correct: a duplicate is a degenerate overlap, matching Rust's
    // conflicting-implementations error for exact duplicates.
    let alias_ctx = AliasEquivCtx {
        aliases,
        lang: baml_compiler2_hir::package::lang_roots(db),
        tuple_elements: TupleElements::StopAtDisjoint,
    };
    impls_overlap(
        &a.data.subject(),
        &b.data.subject(),
        &alias_ctx,
        &|qtn: &DeclName| enum_variant_names(db, qtn),
        |witness, bound, param_witnesses| {
            let bound = bound.map_tys(|t| substitute_ty(t, param_witnesses));
            if !bound.tys().all(|t| RealizedTy::try_from(t).is_ok()) {
                return Overlap::Yes;
            }
            // BEP-104: an interface with an unconditional `default implements`
            // (source or mounted `.bmeta`) is satisfied by every concrete type,
            // matching impl selection (`has_unconditional_default`).
            if crate::impls::has_unconditional_default(
                db,
                &baml_type::interned::InferInterface::from_constraint(&bound),
            ) {
                return Overlap::Yes;
            }
            match crate::interfaces::lookup_implements_block(db, pkg_id, witness, &bound, aliases) {
                crate::interfaces::ImplLookup::Found(_) => Overlap::Yes,
                crate::interfaces::ImplLookup::NotFound => Overlap::No,
                crate::interfaces::ImplLookup::Exhausted => Overlap::Unknown,
            }
        },
    )
}

/// One side of an overlap check: an impl's generic params with their
/// bounds, and its subject (for-type plus interface args).
struct ImplSubject<'a, B> {
    generic_params: &'a [(ParamTy, Vec<B>)],
    for_ty: &'a Ty,
    args: &'a [Ty],
}

impl ImplData<'_> {
    fn subject(&self) -> ImplSubject<'_, baml_type::Interface> {
        ImplSubject {
            generic_params: &self.generic_params,
            for_ty: &self.for_ty_pattern,
            args: &self.interface_args,
        }
    }
}

/// Compare a source-owned impl with a span-less mounted export row. This is
/// the declaration-diagnostic twin of the mounted candidate registry: the
/// overlap engine receives the same normalized facts, but the caller keeps
/// the mounted side structural because there is no legitimate `ImplLoc` to
/// mint. Distinct interfaces never conflict.
pub fn source_mounted_impl_conflict(
    db: &dyn baml_compiler2_hir::Db,
    source_package: baml_base::SourceRoot,
    source: &ImplFacts<'_>,
    mounted: &crate::package_interface::ExportedImpl,
) -> Overlap {
    let mounted = crate::impls::exported_impl_facts(mounted);
    if source.interface.name != mounted.interface.name {
        return Overlap::No;
    }
    let (a_for, a_iface) = (
        source.for_ty_pattern.to_plain(),
        source.interface.to_plain(),
    );
    let (b_for, b_iface) = (
        mounted.for_ty_pattern.to_plain(),
        mounted.interface.to_plain(),
    );
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    impls_overlap(
        &ImplSubject {
            generic_params: &source.generic_params,
            for_ty: &a_for,
            args: &a_iface.generics,
        },
        &ImplSubject {
            generic_params: &mounted.generic_params,
            for_ty: &b_for,
            args: &b_iface.generics,
        },
        &AliasEquivCtx {
            aliases: normalized_alias_map(db, source_package),
            lang: baml_compiler2_hir::package::lang_roots(db),
            tuple_elements: TupleElements::All,
        },
        &|qtn: &DeclName| facts.enum_variants(qtn),
        |witness, bound: &ClosedInterface, param_witnesses| {
            let bound = bound
                .to_plain()
                .map_tys(|t| substitute_plain(t, param_witnesses));
            if !bound.tys().all(|t| RealizedTy::try_from(t).is_ok()) {
                return Overlap::Yes;
            }
            match crate::impls::resolve_impl_checked(
                db,
                &crate::impls::interned_ty(witness),
                &InferInterface::from_constraint(&bound),
            ) {
                crate::impls::ImplResolution::Resolved(_) => Overlap::Yes,
                crate::impls::ImplResolution::NotFound => Overlap::No,
                crate::impls::ImplResolution::Exhausted => Overlap::Unknown,
            }
        },
    )
}

/// Conservative symmetric overlap test over two impls of the same interface.
///
/// Two impls overlap iff their *subjects* — the for-type plus the interface
/// type-args — have a **common instance**, decided by first-order unification
/// with *both* impls' generic params as fresh unification variables (so
/// complementary pairs like `Pair<T, int>` vs `Pair<string, U>` are found).
/// Associated bindings are interface *outputs*, so only the args participate.
/// A pair is disjoint when either side carries a bound that `bound_violated`
/// proves false at the common instance (overriding even `Unknown`).
///
/// CONTRACT with `bex_vm_types::ImplCoherenceKey`: that key must carry every
/// input this admissibility check discriminates on — today the subject
/// (for-type + interface args) and the per-param constraint set — so that it
/// stays injective over the impls this check ADMITS. Extending this check
/// with a new discriminant (negative bounds, specialization priority, …)
/// obligates extending the key in the same change; the decompose link-key
/// uniqueness hard-error is the backstop that fires if the two ever drift.
fn impls_overlap<B>(
    a: &ImplSubject<'_, B>,
    b: &ImplSubject<'_, B>,
    aliases: &AliasEquivCtx<'_>,
    enum_variants: EnumVariants,
    check_bound: impl Fn(&Ty, &B, &TypeBindings) -> Overlap,
) -> Overlap {
    let (a_for, a_args) = renamed_subject(a, 'a', enum_variants);
    let (b_for, b_args) = renamed_subject(b, 'b', enum_variants);
    if a_args.len() != b_args.len() {
        return Overlap::No;
    }
    let mut vars: Vec<ParamTy> =
        Vec::with_capacity(a.generic_params.len() + b.generic_params.len());
    vars.extend((0..a.generic_params.len()).map(|i| renamed_var('a', i)));
    vars.extend((0..b.generic_params.len()).map(|i| renamed_var('b', i)));

    let mut bindings = TypeBindings::default();
    // Unify the for-type and each interface arg. A provably-disjoint part
    // short-circuits the whole pair to disjoint; an undecidable part downgrades a
    // would-be overlap to `Unknown`.
    let mut result = unify_into(&a_for, &b_for, &vars, aliases, &mut bindings);
    if result == Overlap::No {
        return Overlap::No;
    }
    for (x, y) in a_args.iter().zip(b_args.iter()) {
        match unify_into(x, y, &vars, aliases, &mut bindings) {
            Overlap::No => return Overlap::No,
            Overlap::Unknown => result = Overlap::Unknown,
            Overlap::Yes => {}
        }
    }

    // The subjects share a common instance; the impls are still disjoint if either
    // carries a bound the common instance provably violates, and indeterminate if
    // bound checking ran out of depth without refuting any bound.
    let a_subject: Vec<&Ty> = std::iter::once(&a_for).chain(a_args.iter()).collect();
    let b_subject: Vec<&Ty> = std::iter::once(&b_for).chain(b_args.iter()).collect();
    let cover: Vec<&Ty> = a_subject.iter().chain(&b_subject).copied().collect();
    for outcome in [
        bounds_hold_at_common_instance(a, 'a', &vars, &bindings, &a_subject, &cover, &check_bound),
        bounds_hold_at_common_instance(b, 'b', &vars, &bindings, &b_subject, &cover, &check_bound),
    ] {
        match outcome {
            Overlap::No => return Overlap::No,
            Overlap::Unknown => result = Overlap::Unknown,
            Overlap::Yes => {}
        }
    }
    result
}

/// The largest witness, in nodes, that a bound is checked at.
const MAX_WITNESS_NODES: usize = 1 << 12;

/// The type `ty` is at the common instance: every unification variable in it
/// replaced by its binding, at any depth (with `T` bound to `int` and `U` to
/// `T[]`, `U` is `int[]`). A variable with no binding stays.
///
/// `None` when that is not one type to check a bound at: a variable on the way
/// sits under a union in `cover`, where the unifier took one of several
/// solutions, or the type has more than `budget` nodes (bindings that double
/// each other pass the occurs check and write out exponentially).
fn witness(
    ty: &Ty,
    vars: &[ParamTy],
    bindings: &TypeBindings,
    cover: &[&Ty],
    budget: &mut usize,
) -> Option<Ty> {
    let mut one_type = true;
    let resolved = rewrite_ty(ty, &mut |node| {
        if !one_type {
            return Some(node.clone());
        }
        let Some(left) = budget.checked_sub(1) else {
            one_type = false;
            return Some(node.clone());
        };
        *budget = left;
        let Ty::TypeVar(var) = node else {
            return None;
        };
        if !vars.contains(var) {
            return None;
        }
        if cover.iter().any(|subject| var_under_union(var, subject)) {
            one_type = false;
            return Some(node.clone());
        }
        let bound = bindings.get(var)?;
        let resolved = witness(bound, vars, bindings, cover, budget);
        one_type = resolved.is_some();
        Some(resolved.unwrap_or_else(|| node.clone()))
    });
    one_type.then_some(resolved)
}

/// Whether every bound of `side` could hold at the common instance the unifier
/// produced. `Overlap::No` only on a PROVABLE violation: the binding must be
/// principal (not a union-cover witness) and the witness fully realized; then
/// `check_bound` judges each instantiated bound (`No` = violated, `Unknown` =
/// exhausted, `Yes` = satisfied). An unpinned witness is undecidable in an open
/// world and assumed satisfiable.
fn bounds_hold_at_common_instance<B>(
    side: &ImplSubject<'_, B>,
    prefix: char,
    vars: &[ParamTy],
    bindings: &TypeBindings,
    subject: &[&Ty],
    // Both sides' subjects: a variable of either may be what a binding of
    // this side goes through.
    cover: &[&Ty],
    check_bound: &impl Fn(&Ty, &B, &TypeBindings) -> Overlap,
) -> Overlap {
    // Each of this impl's params, resolved to the ground type it takes at the
    // common instance (following the unifier's bindings at any depth: a
    // binding may mention a variable that was bound before or after it).
    let param_witnesses: TypeBindings = side
        .generic_params
        .iter()
        .enumerate()
        .map(|(j, (param, _))| {
            let var = Ty::TypeVar(renamed_var(prefix, j));
            let mut budget = MAX_WITNESS_NODES;
            // One that is not a single type stays a variable, which is read
            // below as not pinned.
            let witness = witness(&var, vars, bindings, cover, &mut budget).unwrap_or(var);
            (param.clone(), witness)
        })
        .collect();

    let mut outcome = Overlap::Yes;
    for (i, (param, bounds)) in side.generic_params.iter().enumerate() {
        if bounds.is_empty() {
            continue;
        }
        let var_i = renamed_var(prefix, i);
        // Non-principal (union-cover) binding ⇒ the witness is arbitrary; don't disprove.
        if subject.iter().any(|t| var_under_union(&var_i, t)) {
            continue;
        }
        let witness = &param_witnesses[param];
        // An unpinned witness (still a coherence var, or otherwise not fully realized)
        // is undecidable in an open world.
        if contains_bound_typevar(witness, vars) || RealizedTy::try_from(witness).is_err() {
            continue;
        }
        for bound in bounds {
            match check_bound(witness, bound, &param_witnesses) {
                Overlap::No => return Overlap::No,
                Overlap::Unknown => outcome = Overlap::Unknown,
                Overlap::Yes => {}
            }
        }
    }
    outcome
}

/// Fresh unification parameter for the `idx`-th generic param of the impl on
/// side `prefix`.
fn renamed_var(prefix: char, idx: usize) -> ParamTy {
    ParamTy::new(
        u32::try_from(idx).expect("coherence variable index fits in u32"),
        Name::new(format!("__coherence_{prefix}_{idx}")),
    )
}

/// The impl's subject — for-type and interface args — normalized (CNF) with its generic
/// params renamed to side-`prefix` unification variables. Associated bindings are
/// dropped (interface outputs, not part of overlap).
fn renamed_subject<B>(
    side: &ImplSubject<'_, B>,
    prefix: char,
    enum_variants: EnumVariants,
) -> (Ty, Vec<Ty>) {
    let rename: TypeBindings = side
        .generic_params
        .iter()
        .enumerate()
        .map(|(i, (param, _bounds))| (param.clone(), Ty::TypeVar(renamed_var(prefix, i))))
        .collect();
    let for_ty = nf(&substitute_ty(side.for_ty, &rename), enum_variants);
    let args = side
        .args
        .iter()
        .map(|arg| nf(&substitute_ty(arg, &rename), enum_variants))
        .collect();
    (for_ty, args)
}

/// Substitute `bindings` into a plain type by param identity.
fn substitute_plain(ty: &Ty, bindings: &TypeBindings) -> Ty {
    match ty {
        Ty::TypeVar(param) => bindings.get(param).cloned().unwrap_or_else(|| ty.clone()),
        Ty::Union(members) => Ty::Union(
            members
                .iter()
                .map(|m| substitute_plain(m, bindings))
                .collect(),
        ),
        Ty::Tuple(elements) => Ty::Tuple(
            elements
                .iter()
                .map(|e| substitute_plain(e, bindings))
                .collect(),
        ),
        Ty::Class(name, args) => Ty::Class(
            name.clone(),
            args.iter().map(|a| substitute_plain(a, bindings)).collect(),
        ),
        Ty::Interface(name, args, assoc) => Ty::Interface(
            name.clone(),
            args.iter().map(|a| substitute_plain(a, bindings)).collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.clone(), substitute_plain(t, bindings)))
                .collect(),
        ),
        Ty::List(inner) => Ty::List(Box::new(substitute_plain(inner, bindings))),
        Ty::Map { key, value } => Ty::Map {
            key: Box::new(substitute_plain(key, bindings)),
            value: Box::new(substitute_plain(value, bindings)),
        },
        Ty::Future(value, error) => Ty::Future(
            Box::new(substitute_plain(value, bindings)),
            Box::new(substitute_plain(error, bindings)),
        ),
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(substitute_plain(base, bindings)),
            interface: Box::new(interface.map_tys(|t| substitute_plain(t, bindings))),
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
                    ty: substitute_plain(&p.ty, bindings),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(substitute_plain(ret, bindings)),
            throws: Box::new(substitute_plain(throws, bindings)),
        },
        _ => ty.clone(),
    }
}

//! Interface coherence: no two `implements` blocks of the same interface
//! may overlap ([`package_coherence_diagnostics`]), whether a dependency's
//! impls are declared in source or served by its compiled interface.
//!
//! Overlap between two impl subjects is decided by the shared
//! equality-unification engine ([`baml_type::unify`]): both impls' generic
//! params are renamed to disjoint unification variables (rustc's overlap
//! check instantiates both impls with fresh inference vars the same way),
//! the for-types and interface args must unify position-wise, and a bound a
//! pinned param provably violates makes the pair disjoint (checked at
//! realized witnesses only - a wrong negative would admit an overlapping
//! pair).

use baml_base::{Name, Span};
use baml_compiler2_hir::loc::DeclRef;
pub use baml_type::unify::Overlap;
use baml_type::{
    DeclName, ParamTy, RealizedTy, Ty,
    interned::InferInterface,
    normalize::TypeContext as _,
    unify::{
        AliasEquivCtx, EnumVariants, TupleElements, TypeBindings, nf, rewrite_ty, substitute_ty,
        unify_into, var_under_union,
    },
};

use crate::{
    extern_loc::ImplRef,
    impls::{Exhausted, ImplHeader, impl_facts, package_impl_candidates, source_impl_locs},
    interfaces::{impl_span, normalized_alias_map},
};

/// A coherence violation: two implementations of the same interface that overlap,
/// or that could not be proven disjoint. With no specialization, either is a hard
/// error; `indeterminate` lets the caller word the diagnostic correctly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoherenceViolation {
    /// The offending impl. Always owned by the package being checked, so the
    /// diagnostic lands on a file the user can edit.
    pub primary: Span,
    /// The impl it overlaps with. May live in a dependency package.
    pub secondary: ConflictingImpl,
    /// `true` when overlap could be neither proven nor disproven (conservatively
    /// rejected) rather than a definite overlap.
    pub indeterminate: bool,
}

/// The other side of a [`CoherenceViolation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictingImpl {
    /// A source block, by the span coherence attributes to it.
    Source(Span),
    /// A served impl, which has no span to point at: its header instead.
    External {
        interface: baml_type::Interface,
        for_ty: Ty,
    },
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
    // cross-interface scans.
    let mut own_by_iface: rustc_hash::FxHashMap<DeclName, Vec<&PreparedImpl<'_>>> =
        rustc_hash::FxHashMap::default();
    let mut iface_order: Vec<DeclName> = Vec::new();
    for own_impl in &own {
        let qtn = &own_impl.header.interface.name;
        own_by_iface
            .entry(qtn.clone())
            .or_insert_with(|| {
                iface_order.push(qtn.clone());
                Vec::new()
            })
            .push(own_impl);
    }

    let mut violations = Vec::new();
    for qtn in &iface_order {
        let own_group = &own_by_iface[qtn];
        // BEP-104: `default implements` never overlaps with explicit
        // `implements` (Rule 2: explicit completely replaces default), and is
        // no candidate.
        let dep_group: Vec<(ImplRef<'_>, &ImplHeader)> = deps
            .iter()
            .flat_map(|&dep| package_impl_candidates(db, dep, Some(qtn), None))
            .filter(|(_, header)| header.interface.name == *qtn)
            .collect();
        // At most one `default implements` may exist for an interface.
        let (default_own, explicit_own): (Vec<_>, Vec<_>) =
            own_group.iter().copied().partition(|own| own.is_default);
        if let Some(first_default) = default_own.first() {
            for duplicate in &default_own[1..] {
                violations.push(CoherenceViolation {
                    primary: duplicate.span,
                    secondary: ConflictingImpl::Source(first_default.span),
                    indeterminate: false,
                });
            }
        }
        for (i, own_impl) in explicit_own.iter().enumerate() {
            // Each unordered pair of own impls once, the later one carrying
            // the error; against a dependency's impl this package's carries it.
            let own_pairs = explicit_own[i + 1..].iter().map(|other| {
                let partner = ConflictingImpl::Source(own_impl.span);
                (other.header, other.span, partner)
            });
            let dep_pairs = dep_group
                .iter()
                .map(|&(block, header)| (header, own_impl.span, conflicting(db, block, header)));
            for (other, primary, secondary) in own_pairs.chain(dep_pairs) {
                let indeterminate = match impls_overlap(db, pkg_id, own_impl.header, other) {
                    Overlap::No => continue,
                    Overlap::Yes => false,
                    Overlap::Unknown => true,
                };
                violations.push(CoherenceViolation {
                    primary,
                    secondary,
                    indeterminate,
                });
            }
        }
    }
    violations
}

/// The impls of `pkg` the overlap check compares. A block whose header was
/// rejected (E0138, E0135, an unresolved interface) selects nothing, so it
/// overlaps nothing: [`ImplHeaderResolution::resolved`] is the one gate.
///
/// [`ImplHeaderResolution::resolved`]: crate::impls::ImplHeaderResolution::resolved
fn package_impls_with_spans(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<PreparedImpl<'_>> {
    source_impl_locs(db, pkg_id)
        .iter()
        .filter_map(|&loc| {
            Some(PreparedImpl {
                header: impl_facts(db, loc).resolved()?,
                span: impl_span(db, loc),
                is_default: baml_compiler2_hir::item_data::impl_block_data(db, loc).is_default,
            })
        })
        .collect()
}

struct PreparedImpl<'db> {
    header: &'db ImplHeader,
    span: Span,
    is_default: bool,
}

fn conflicting(
    db: &dyn baml_compiler2_hir::Db,
    block: ImplRef<'_>,
    header: &ImplHeader,
) -> ConflictingImpl {
    match block {
        DeclRef::Source(block) => ConflictingImpl::Source(impl_span(db, block)),
        DeclRef::External(_) => ConflictingImpl::External {
            interface: header.interface.to_plain(),
            for_ty: header.for_ty_pattern.to_plain(),
        },
    }
}

/// Conservative symmetric overlap test over two impls of the same interface.
///
/// Two impls overlap iff their *subjects* — the for-type plus the interface
/// type-args — have a **common instance**, decided by first-order unification
/// with *both* impls' generic params as fresh unification variables (so
/// complementary pairs like `Pair<T, int>` vs `Pair<string, U>` are found).
/// Associated bindings are interface *outputs*, so only the args participate.
/// A pair is disjoint when either side carries a bound that
/// is provably false at the common instance (overriding even `Unknown`).
///
/// CONTRACT with `bex_vm_types::ImplCoherenceKey`: that key must carry every
/// input this admissibility check discriminates on — today the subject
/// (for-type + interface args) and the per-param constraint set — so that it
/// stays injective over the impls this check ADMITS. Extending this check
/// with a new discriminant (negative bounds, specialization priority, …)
/// obligates extending the key in the same change; the decompose link-key
/// uniqueness hard-error is the backstop that fires if the two ever drift.
fn impls_overlap(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
    a: &ImplHeader,
    b: &ImplHeader,
) -> Overlap {
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    // `package`'s aliases and those its dependencies export, normalized so
    // that a subject naming one is compared by the same union laws as its
    // spelled-out form.
    let aliases = &AliasEquivCtx {
        aliases: normalized_alias_map(db, package),
        lang: baml_compiler2_hir::package::lang_roots(db),
        tuple_elements: TupleElements::All,
    };
    let enum_variants = &|qtn: &DeclName| facts.enum_variants(qtn);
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
        bounds_hold_at_common_instance(a, 'a', &vars, &bindings, &a_subject, &cover, &facts),
        bounds_hold_at_common_instance(b, 'b', &vars, &bindings, &b_subject, &cover, &facts),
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
/// each instantiated bound is judged (`Unknown` = the check ran out of budget). An unpinned witness is undecidable in an open
/// world and assumed satisfiable.
fn bounds_hold_at_common_instance(
    side: &ImplHeader,
    prefix: char,
    vars: &[ParamTy],
    bindings: &TypeBindings,
    subject: &[&Ty],
    // Both sides' subjects: a variable of either may be what a binding of
    // this side goes through.
    cover: &[&Ty],
    facts: &crate::facts::Facts<'_>,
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
        if RealizedTy::try_from(witness).is_err() {
            continue;
        }
        for bound in bounds {
            let bound = bound
                .to_plain()
                .map_tys(|ty| substitute_ty(ty, &param_witnesses));
            if !bound.tys().all(|ty| RealizedTy::try_from(ty).is_ok()) {
                continue;
            }
            match crate::impls::meets_bound(
                facts,
                &crate::impls::interned_ty(witness),
                &InferInterface::from_constraint(&bound),
            ) {
                Ok(false) => return Overlap::No,
                Err(Exhausted) => outcome = Overlap::Unknown,
                Ok(true) => {}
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
fn renamed_subject(side: &ImplHeader, prefix: char, enum_variants: EnumVariants) -> (Ty, Vec<Ty>) {
    let rename: TypeBindings = side
        .generic_params
        .iter()
        .enumerate()
        .map(|(i, (param, _bounds))| (param.clone(), Ty::TypeVar(renamed_var(prefix, i))))
        .collect();
    let for_ty = nf(
        &substitute_ty(&side.for_ty_pattern.to_plain(), &rename),
        enum_variants,
    );
    let args = side
        .interface
        .to_plain()
        .generics
        .iter()
        .map(|arg| nf(&substitute_ty(arg, &rename), enum_variants))
        .collect();
    (for_ty, args)
}

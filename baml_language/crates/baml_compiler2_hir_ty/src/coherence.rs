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

use baml_base::{Name, Span};
pub use baml_type::unify::Overlap;
use baml_type::{
    DeclName, ParamTy, RealizedTy, Ty,
    interned::{ClosedInterface, InferInterface},
    normalize::TypeContext as _,
    unify::{
        AliasEquivCtx, EnumVariants, TupleElements, TypeBindings, chase_var,
        contains_bound_typevar, nf, substitute_ty, unify_into, var_under_union_with_aliases,
    },
};

use crate::{
    impls::{BoundCheck, ImplFacts, ImplHeader, impl_facts, package_impl_locs},
    interfaces::{impl_data_source_map, normalized_alias_map},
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
        let qtn = &own_impl.header.interface.name;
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
        .filter(|dep| own_by_iface.contains_key(&dep.header.interface.name))
        .collect();

    let mut dep_by_iface: rustc_hash::FxHashMap<&DeclName, Vec<&PreparedImpl<'_>>> =
        rustc_hash::FxHashMap::default();
    for dep in &dep_impls {
        dep_by_iface
            .entry(&dep.header.interface.name)
            .or_default()
            .push(dep);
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
        let (default_own, explicit_own): (Vec<_>, Vec<_>) =
            own_group.iter().copied().partition(|own| own.is_default);
        let explicit_dep: Vec<_> = dep_group
            .iter()
            .copied()
            .filter(|dep| !dep.is_default)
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
                    overlap_violation(impls_conflict(db, own_impl.header, other.header, aliases))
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
                    overlap_violation(impls_conflict(db, own_impl.header, dep.header, aliases))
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

/// The impls of `pkg` the overlap check compares. A block whose header was
/// rejected (E0138, E0135, an unresolved interface) selects nothing, so it
/// overlaps nothing: [`ImplHeaderResolution::resolved`] is the one gate.
///
/// [`ImplHeaderResolution::resolved`]: crate::impls::ImplHeaderResolution::resolved
fn package_impls_with_spans(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<PreparedImpl<'_>> {
    package_impl_locs(db, pkg_id)
        .iter()
        .filter_map(|&loc| {
            Some(PreparedImpl {
                header: &impl_facts(db, loc).resolved()?.header,
                span: impl_data_source_map(db, loc).impl_span,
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

/// Whether a source impl conflicts with an impl of a mounted package, which
/// has no span to report.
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
    let aliases = normalized_alias_map(db, source_package);
    impls_conflict(db, &source.header, &mounted, aliases)
}

/// Whether two impls of one interface conflict (overlap with no
/// specialization to rescue them). Duplicate blocks are the degenerate
/// overlap and are reported as one.
fn impls_conflict(
    db: &dyn baml_compiler2_hir::Db,
    a: &ImplHeader,
    b: &ImplHeader,
    aliases: &crate::interfaces::NormalizedAliasMap,
) -> Overlap {
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    impls_overlap(
        &ImplSubject::of(a),
        &ImplSubject::of(b),
        &AliasEquivCtx {
            aliases,
            lang: baml_compiler2_hir::package::lang_roots(db),
            tuple_elements: TupleElements::All,
        },
        &|qtn: &DeclName| facts.enum_variants(qtn),
        |witness, bound, param_witnesses| {
            let bound = bound
                .to_plain()
                .map_tys(|ty| substitute_ty(ty, param_witnesses));
            if !bound.tys().all(|ty| RealizedTy::try_from(ty).is_ok()) {
                return Overlap::Yes;
            }
            match crate::impls::concrete_meets_bound(
                db,
                &facts,
                &crate::impls::interned_ty(witness),
                &InferInterface::from_constraint(&bound),
            ) {
                BoundCheck::Holds => Overlap::Yes,
                BoundCheck::Failed => Overlap::No,
                BoundCheck::Exhausted => Overlap::Unknown,
            }
        },
    )
}

/// One side of an overlap check: an impl's generic params with their
/// bounds, and its subject (for-type plus interface args).
struct ImplSubject<'a> {
    generic_params: &'a [(ParamTy, Vec<ClosedInterface>)],
    for_ty: Ty,
    args: Box<[Ty]>,
}

impl<'a> ImplSubject<'a> {
    fn of(header: &'a ImplHeader) -> ImplSubject<'a> {
        ImplSubject {
            generic_params: &header.generic_params,
            for_ty: header.for_ty_pattern.to_plain(),
            args: header.interface.to_plain().generics,
        }
    }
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
fn impls_overlap(
    a: &ImplSubject<'_>,
    b: &ImplSubject<'_>,
    aliases: &AliasEquivCtx<'_>,
    enum_variants: EnumVariants,
    check_bound: impl Fn(&Ty, &ClosedInterface, &TypeBindings) -> Overlap,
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
    // bound checking hit alias/depth exhaustion without refuting any bound.
    let a_subject: Vec<&Ty> = std::iter::once(&a_for).chain(a_args.iter()).collect();
    let b_subject: Vec<&Ty> = std::iter::once(&b_for).chain(b_args.iter()).collect();
    for outcome in [
        bounds_hold_at_common_instance(a, 'a', &vars, &bindings, &a_subject, aliases, &check_bound),
        bounds_hold_at_common_instance(b, 'b', &vars, &bindings, &b_subject, aliases, &check_bound),
    ] {
        match outcome {
            Overlap::No => return Overlap::No,
            Overlap::Unknown => result = Overlap::Unknown,
            Overlap::Yes => {}
        }
    }
    result
}

/// Whether every bound of `side` could hold at the common instance the unifier
/// produced. `Overlap::No` only on a PROVABLE violation: the binding must be
/// principal (not a union-cover witness) and the witness fully realized; then
/// `check_bound` judges each instantiated bound (`No` = violated, `Unknown` =
/// exhausted, `Yes` = satisfied). An unpinned witness is undecidable in an open
/// world and assumed satisfiable.
fn bounds_hold_at_common_instance(
    side: &ImplSubject<'_>,
    prefix: char,
    vars: &[ParamTy],
    bindings: &TypeBindings,
    subject: &[&Ty],
    aliases: &AliasEquivCtx<'_>,
    check_bound: &impl Fn(&Ty, &ClosedInterface, &TypeBindings) -> Overlap,
) -> Overlap {
    // Each of this impl's params, resolved to the ground type it takes at the
    // common instance (following the unifier's binding chains).
    let param_witnesses: TypeBindings = side
        .generic_params
        .iter()
        .enumerate()
        .map(|(j, (param, _))| {
            (
                param.clone(),
                chase_var(&Ty::TypeVar(renamed_var(prefix, j)), vars, bindings),
            )
        })
        .collect();

    let mut outcome = Overlap::Yes;
    for (i, (param, bounds)) in side.generic_params.iter().enumerate() {
        if bounds.is_empty() {
            continue;
        }
        let var_i = renamed_var(prefix, i);
        // Non-principal (union-cover) binding ⇒ the witness is arbitrary; don't disprove.
        if subject
            .iter()
            .any(|t| var_under_union_with_aliases(&var_i, t, aliases))
        {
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
fn renamed_subject(
    side: &ImplSubject<'_>,
    prefix: char,
    enum_variants: EnumVariants,
) -> (Ty, Vec<Ty>) {
    let rename: TypeBindings = side
        .generic_params
        .iter()
        .enumerate()
        .map(|(i, (param, _bounds))| (param.clone(), Ty::TypeVar(renamed_var(prefix, i))))
        .collect();
    let for_ty = nf(&substitute_ty(&side.for_ty, &rename), enum_variants);
    let args = side
        .args
        .iter()
        .map(|arg| nf(&substitute_ty(arg, &rename), enum_variants))
        .collect();
    (for_ty, args)
}

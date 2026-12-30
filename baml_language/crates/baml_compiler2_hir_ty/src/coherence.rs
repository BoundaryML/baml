//! Interface coherence (I7): no two `implements` blocks of the same interface
//! may overlap ([`package_coherence_diagnostics`]), wherever either is declared:
//! a source block, or an exported row of a package served from its interface.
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
use baml_compiler2_hir::{item_data::impl_block_data, loc::DeclRef, package::lang_roots};
use baml_type::{
    DeclName, ParamTy, RealizedTy, Ty,
    interned::{ClosedInterface, InferInterface},
    unify::{
        AliasEquivCtx, EnumVariants, Overlap, TypeBindings, contains_bound_typevar, nf, rewrite_ty,
        substitute_ty, unify_into, var_under_union,
    },
};

use crate::{
    impls::{
        ImplForHead, ImplHeader, ImplResolution, has_unconditional_default, impl_facts,
        interned_ty, package_impl_candidates_for_interface_and_head, resolve_impl_checked,
        source_impl_locs,
    },
    interfaces::{enum_variant_names, impl_data_source_map, normalized_alias_map},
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
    /// An exported row, which has no span to point at: its header instead.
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
    // Every reported pair contains an implementation owned by this package.
    // With none, dependency impls and alias normalization cannot affect the
    // result. Reading `source_impl_locs` still tracks later additions.
    let mut own: Vec<(Span, bool, PreparedImpl<'_>)> = source_impl_locs(db, pkg_id)
        .iter()
        .filter_map(|&loc| {
            // A header rejected on its own (E0138, E0135) selects nothing, so
            // it cannot overlap: reporting one would stack a spurious E0132 on
            // that rejection. This is the header's ONE validity decision, the
            // same one selection reads.
            let header = &impl_facts(db, loc).resolved()?.header;
            Some((
                impl_data_source_map(db, loc).impl_span,
                impl_block_data(db, loc).is_default,
                PreparedImpl::new(header),
            ))
        })
        .collect();
    // Sort by source position so the overlap attribution tracks a stable textual order
    // rather than query iteration order, and stays stable when an unrelated item is
    // added. Key on `(file_id, start, end)`: a package spans multiple files, and keying
    // on the start offset alone makes two impls at the same offset in *different* files
    // tie and fall back to a nondeterministic order.
    own.sort_by_key(|(span, ..)| {
        (
            span.file_id.as_u32(),
            u32::from(span.range.start()),
            u32::from(span.range.end()),
        )
    });

    // Partition by implemented interface: impls of distinct interfaces can
    // never overlap, so only the dependency impls of these interfaces are read.
    let mut own_by_iface: rustc_hash::FxHashMap<&DeclName, Vec<&(Span, bool, PreparedImpl<'_>)>> =
        rustc_hash::FxHashMap::default();
    let mut iface_order: Vec<&DeclName> = Vec::new();
    for own_impl in &own {
        let interface = &own_impl.2.header.interface.name;
        own_by_iface
            .entry(interface)
            .or_insert_with(|| {
                iface_order.push(interface);
                Vec::new()
            })
            .push(own_impl);
    }
    let deps = baml_compiler2_hir::package::package_dependency_closure(db, pkg_id);

    let mut violations = Vec::new();
    for interface in iface_order {
        // BEP-104: `default implements` never overlaps with explicit `implements`
        // (Rule 2: explicit completely replaces default), and at most one
        // `default implements` may exist for an interface (uniqueness).
        let (default_own, explicit_own): (Vec<_>, Vec<_>) = own_by_iface[interface]
            .iter()
            .copied()
            .partition(|(_, is_default, _)| *is_default);
        if let Some((first_default, ..)) = default_own.first() {
            for (duplicate, ..) in &default_own[1..] {
                violations.push(CoherenceViolation {
                    primary: *duplicate,
                    secondary: ConflictingImpl::Source(*first_default),
                    indeterminate: false,
                });
            }
        }
        if explicit_own.is_empty() {
            continue;
        }
        // The impl index holds explicit impls only.
        let dep_group: Vec<(ConflictingBlock<'_>, PreparedImpl<'_>)> = deps
            .iter()
            .flat_map(|&dep| {
                package_impl_candidates_for_interface_and_head(db, dep, interface, None)
            })
            // The index also yields the blocks whose interface it could not name.
            .filter(|dep| dep.interface.name == *interface)
            .map(|dep| {
                let block = match dep.block() {
                    DeclRef::Source(loc) => ConflictingBlock::Source(loc),
                    DeclRef::External(_) => ConflictingBlock::External,
                };
                (block, PreparedImpl::new(dep.header()))
            })
            .collect();
        for (i, (own_span, _, own_impl)) in explicit_own.iter().enumerate() {
            // own × own — each unordered pair once; the later impl carries the error.
            for (other_span, _, other) in &explicit_own[i + 1..] {
                if let Some(indeterminate) =
                    overlap_violation(impls_conflict(db, pkg_id, own_impl, other))
                {
                    violations.push(CoherenceViolation {
                        primary: *other_span,
                        secondary: ConflictingImpl::Source(*own_span),
                        indeterminate,
                    });
                }
            }
            // own × dependency — the owning package's impl carries the error.
            for (block, dep) in &dep_group {
                if let Some(indeterminate) =
                    overlap_violation(impls_conflict(db, pkg_id, own_impl, dep))
                {
                    violations.push(CoherenceViolation {
                        primary: *own_span,
                        secondary: match block {
                            ConflictingBlock::Source(loc) => {
                                ConflictingImpl::Source(impl_data_source_map(db, *loc).impl_span)
                            }
                            ConflictingBlock::External => ConflictingImpl::External {
                                interface: dep.header.interface.to_plain(),
                                for_ty: dep.subject().for_ty.clone(),
                            },
                        },
                        indeterminate,
                    });
                }
            }
        }
    }
    violations
}

/// Where a dependency's impl is declared, kept until a violation needs it: a
/// span is read only for a pair that conflicts, so a dependency edit that only
/// moves its impls does not re-run the check.
enum ConflictingBlock<'db> {
    Source(baml_compiler2_hir::loc::ImplLoc<'db>),
    External,
}

/// An impl prepared for the pairwise overlap loops: what the unifier needs is
/// computed once per impl, and only for one that meets a partner it could
/// overlap.
struct PreparedImpl<'db> {
    header: &'db ImplHeader,
    /// The for-target's fixed constructor, if it has one.
    head: Option<ImplForHead>,
    subject: OnceCell<ImplSubject>,
}

impl<'db> PreparedImpl<'db> {
    fn new(header: &'db ImplHeader) -> Self {
        Self {
            header,
            head: ImplForHead::of(&header.for_ty_pattern),
            subject: OnceCell::new(),
        }
    }

    fn subject(&self) -> &ImplSubject {
        self.subject.get_or_init(|| ImplSubject {
            for_ty: self.header.for_ty_pattern.to_plain(),
            args: self.header.interface.to_plain().generics,
        })
    }
}

/// An impl's subject: its for-type plus the interface args.
struct ImplSubject {
    for_ty: Ty,
    args: Box<[Ty]>,
}

/// Whether two impls of the *same* interface conflict (overlap with no
/// specialization to rescue them).
///
/// Same-class in-body duplicates are included: a duplicate is a degenerate
/// overlap, matching Rust's conflicting-implementations error for exact
/// duplicates.
fn impls_conflict(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    a: &PreparedImpl<'_>,
    b: &PreparedImpl<'_>,
) -> Overlap {
    // Two different fixed constructors never unify.
    if let (Some(a), Some(b)) = (&a.head, &b.head)
        && a != b
    {
        return Overlap::No;
    }
    impls_overlap(
        a,
        b,
        &AliasEquivCtx {
            aliases: normalized_alias_map(db, pkg_id),
            lang: lang_roots(db),
        },
        &|qtn: &DeclName| enum_variant_names(db, qtn),
        &|witness, bound, param_witnesses| {
            let bound = bound
                .to_plain()
                .map_tys(|ty| substitute_ty(ty, param_witnesses));
            if !bound.tys().all(|ty| RealizedTy::try_from(ty).is_ok()) {
                return Overlap::Yes;
            }
            let bound = InferInterface::from_constraint(&bound);
            // Asked first, as selection does: resolution finds explicit impls only.
            if has_unconditional_default(db, &bound) {
                return Overlap::Yes;
            }
            match resolve_impl_checked(db, &interned_ty(witness), &bound) {
                ImplResolution::Resolved(_) => Overlap::Yes,
                ImplResolution::NotFound => Overlap::No,
                ImplResolution::Exhausted => Overlap::Unknown,
            }
        },
    )
}

/// Judges one bound at a realized witness, given what every param of its impl
/// takes at the common instance.
type CheckBound<'a> = &'a dyn Fn(&Ty, &ClosedInterface, &TypeBindings) -> Overlap;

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
    a: &PreparedImpl<'_>,
    b: &PreparedImpl<'_>,
    aliases: &AliasEquivCtx<'_>,
    enum_variants: EnumVariants,
    check_bound: CheckBound<'_>,
) -> Overlap {
    let (a_for, a_args) = renamed_subject(a, 'a', enum_variants);
    let (b_for, b_args) = renamed_subject(b, 'b', enum_variants);
    if a_args.len() != b_args.len() {
        return Overlap::No;
    }
    let (a_params, b_params) = (&a.header.generic_params, &b.header.generic_params);
    let mut vars: Vec<ParamTy> = Vec::with_capacity(a_params.len() + b_params.len());
    vars.extend((0..a_params.len()).map(|i| renamed_var('a', i)));
    vars.extend((0..b_params.len()).map(|i| renamed_var('b', i)));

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
        bounds_hold_at_common_instance(a, 'a', &vars, &bindings, &a_subject, &cover, check_bound),
        bounds_hold_at_common_instance(b, 'b', &vars, &bindings, &b_subject, &cover, check_bound),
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
fn bounds_hold_at_common_instance(
    side: &PreparedImpl<'_>,
    prefix: char,
    vars: &[ParamTy],
    bindings: &TypeBindings,
    subject: &[&Ty],
    // Both sides' subjects: a variable of either may be what a binding of
    // this side goes through.
    cover: &[&Ty],
    check_bound: CheckBound<'_>,
) -> Overlap {
    // Each of this impl's params, resolved to the ground type it takes at the
    // common instance (following the unifier's bindings at any depth: a
    // binding may mention a variable that was bound before or after it).
    let param_witnesses: TypeBindings = side
        .header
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
    for (i, (param, bounds)) in side.header.generic_params.iter().enumerate() {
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
fn renamed_subject(
    side: &PreparedImpl<'_>,
    prefix: char,
    enum_variants: EnumVariants,
) -> (Ty, Vec<Ty>) {
    let rename: TypeBindings = side
        .header
        .generic_params
        .iter()
        .enumerate()
        .map(|(i, (param, _bounds))| (param.clone(), Ty::TypeVar(renamed_var(prefix, i))))
        .collect();
    let subject = side.subject();
    let for_ty = nf(&substitute_ty(&subject.for_ty, &rename), enum_variants);
    let args = subject
        .args
        .iter()
        .map(|arg| nf(&substitute_ty(arg, &rename), enum_variants))
        .collect();
    (for_ty, args)
}

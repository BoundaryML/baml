//! The impl registry (I1): `(interface, concrete type) -> the unique
//! implements block`, re-authored from TIR's `impl_rules.rs` in this
//! crate's interned vocabulary (reference, never a dependency).
//!
//! Design invariants carried over deliberately:
//! - Every impl - in-body or out-of-body - normalizes to the same FREE
//!   shape at fact-extraction time: an in-body `implements I {}` inside
//!   `class C<T>` resolves exactly as `implement<T> I for C<T>`. The
//!   syntactic origin never drives resolution.
//! - Interfaces are BOUNDS, not inheritance: the interface head must
//!   match exactly; an impl of a sub-interface never satisfies a
//!   requested super-interface (`requires` is consulted separately, by
//!   the `interface_requires` fact).
//! - Coherence guarantees at most one impl per realized pair, so
//!   resolution returns an `Option`, never a candidate set.
//! - Blanket bounds re-enter the resolver with a depth budget
//!   (`BLANKET_IMPL_BOUND_DEPTH`); a bound still carrying variables
//!   after substitution is vacuously satisfied (its discharge is the
//!   call site's obligation - I4 records it properly).
//! - Matching uses a deliberately FACT-POOR equality (`AliasOnlyFacts`,
//!   TIR's `AliasEquivCtx`): aliases and enum variants only, no
//!   implements/projection/bounds facts. Termination depends on it - the
//!   matcher is a link in the `implements_interface -> resolver ->
//!   matcher` chain, and a fact-rich equality would close the loop.
//! - Inputs are gated on realizedness with a `None`/`false` return (TIR
//!   debug-asserts instead; this engine runs with live inference vars,
//!   so the gate is a contract, not an assertion).
//!
//! Deliberately NOT replicated from TIR (survey-recorded defects): the
//! single-bound conjunction asymmetry (bounds are `Vec` end to end
//! here). Method frames are computed at `lookup_impl_member` from the
//! match's bindings, where an unbound impl param is unreachable, never a
//! stand-in type.

use baml_compiler2_hir::{
    loc::{DeclRef, ImplLoc},
    package::lang_roots,
};
use baml_type::{
    DeclName, Name, ParamTy,
    interned::{
        ClosedInterface, ClosedTy, InferInterface, InferTy, InterfaceVocabulary, Ty, TyVocabulary,
    },
    normalize::{TypeContext, equivalent_interned},
};
use rustc_hash::FxHashMap;

use crate::{
    extern_loc::{
        ExternImplLoc, exported_impl_identity, extern_impl_block, extern_impl_facts,
        extern_impl_method,
    },
    interfaces::{MAX_ALIAS_STEPS, PatternMatch},
};

/// Recursion budget for verifying blanket bounds: a bounded blanket can
/// itself be satisfied by another blanket, so bound-checking re-enters
/// the resolver.
pub(crate) const BLANKET_IMPL_BOUND_DEPTH: u32 = 16;

/// The plain-to-interned conversion at the `TypeContext` boundary.
pub fn interned_ty(ty: &baml_type::Ty) -> Ty {
    Ty::from_plain(ty)
}

/// [`interned_ty`], declining input the oracles cannot soundly judge: a
/// type carrying an `Error` sentinel anywhere. `Error`'s always-compatible
/// algebra is justified only by an already-reported failure, so an
/// impl/projection verdict over such a subject would launder that recovery
/// into over-approval. An oracle asked about such a type answers
/// "undecidable" (`None`; the callers' Opaque/Poisoned/no-views
/// dispositions), never a laundered verdict.
pub fn try_interned_ty(ty: &baml_type::Ty) -> Option<Ty> {
    (!ty.as_lowering_ty().contains_error()).then(|| Ty::from_plain(ty))
}

/// Whether a lowered for-target is a valid implementor — the E0138 rule, and
/// THE one place it is decided.
///
/// Alias heads expand (an alias is a spelling device, so `type B = Box` names
/// the same implementor `Box` does), but nothing else does. That gap is the
/// whole point: NORMALIZING would additionally collapse unions, making
/// `true | false` the valid subject `bool` here while the raw head stayed a
/// union elsewhere — the two gates would then disagree about the same block,
/// which is exactly how a local `implement I for true | false` and a
/// dependency's `implement I for bool` escaped coherence entirely.
///
/// Expansion reads alias definitions only, so this cannot re-enter the impl
/// resolver that asks for it.
fn subject_head_is_implementor(db: &dyn baml_compiler2_hir::Db, ty: &baml_type::Ty) -> bool {
    subject_head_is_implementor_with(
        ty,
        |name| crate::facts::uncached_alias_def(db, name),
        |name| crate::facts::uncached_generic_alias_template(db, name),
    )
}

/// Lazy closure-based head resolution for [`subject_head_is_implementor`].
///
/// Pushes `(arg_ty, parent_frame)` thunks per generic alias step so non-var
/// heads finish in O(1) without expanding doubling chains like
/// `Ai<T> = A(i-1)<(T, T)>`.
fn subject_head_is_implementor_with(
    ty: &baml_type::Ty,
    mut alias_def: impl FnMut(&DeclName) -> Option<baml_type::Ty>,
    mut generic_alias_template: impl FnMut(&DeclName) -> Option<(Vec<ParamTy>, baml_type::Ty)>,
) -> bool {
    let mut frames: Vec<FxHashMap<ParamTy, (baml_type::Ty, usize)>> = vec![FxHashMap::default()];
    let mut head = ty.clone();
    let mut frame = 0usize;
    let mut alias_steps = 0usize;

    // Bounded: a cyclic alias is rejected at its declaration (E0068).
    loop {
        match head {
            baml_type::Ty::TypeAlias(ref name) if alias_steps < 64 => {
                let Some(expanded) = alias_def(name) else {
                    break;
                };
                alias_steps += 1;
                frame = 0; // non-generic alias body is closed over no alias params
                head = expanded;
            }
            baml_type::Ty::GenericTypeAlias(ref name, ref args) if alias_steps < 64 => {
                let Some((params, body)) = generic_alias_template(name) else {
                    break;
                };
                alias_steps += 1;
                let parent = frame;
                frame = frames.len();
                frames.push(
                    params
                        .into_iter()
                        .zip(args.iter().cloned())
                        .map(|(param, arg)| (param, (arg, parent)))
                        .collect(),
                );
                head = body;
            }
            baml_type::Ty::TypeVar(ref param) => {
                let Some((bound_ty, bound_frame)) = frames[frame].get(param).cloned() else {
                    break;
                };
                head = bound_ty;
                frame = bound_frame;
            }
            _ => break,
        }
    }
    head.is_valid_impl_subject()
}

/// One impl's resolution-relevant facts, normalized to the free shape.
///
/// Declaration-side data in the CLOSED interned vocabulary
/// ([`ClosedTy`] / [`ClosedInterface`]): lowering
/// rejects holes and never sees inference, so these values provably carry
/// no inference variables — and saying so in the type serves both sides.
/// The MATCHER, which is the hot consumer and speaks interned, reads them
/// free through `Deref`; the cold plain consumers (coherence, export, IDE)
/// convert with a TOTAL `to_plain()`, so no boundary re-derives the
/// closedness with an `unreachable!`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImplFacts<'db> {
    pub header: ImplHeader,
    pub methods: Vec<baml_compiler2_hir::loc::FunctionLoc<'db>>,
}

impl std::ops::Deref for ImplFacts<'_> {
    type Target = ImplHeader;

    fn deref(&self) -> &ImplHeader {
        &self.header
    }
}

/// Implement retention safety for query results that own their data and
/// carry the database lifetime only through Salsa identities.
macro_rules! owned_salsa_value {
    ($ty:ident) => {
        // SAFETY: This type owns its data. Its database lifetime only appears
        // in Salsa identities; it contains no references into query storage.
        #[allow(unsafe_code)]
        unsafe impl salsa::SalsaValue for $ty<'_> {}
    };
}

owned_salsa_value!(ImplFacts);

/// One impl block's header resolution — THE single decision point for
/// header validity. The resolution substrate reads it through
/// [`Self::resolved`]; the E0135 diagnostic renders [`Self::Poisoned`]'s
/// very list — so the two can never drift.
#[derive(Debug, Clone, PartialEq)]
pub enum ImplHeaderResolution<'db> {
    /// The header does not resolve to an interface (S17's diagnostic).
    Unresolved,
    /// The header resolves, but declares generic params that neither the
    /// for-target nor the interface arguments determine — listed in frame
    /// order. The facts are deliberately NOT constructed: a poisoned impl
    /// is unresolvable everywhere by construction, since no consumer has
    /// anything to match on. Associated-type pins are OUTPUTS of a match,
    /// never inputs, so they do not determine a param (Rust's E0207 rule).
    /// An in-class block can never poison — its frame is the class's, and
    /// `class_self_ty` applies every param.
    Poisoned {
        unconstrained: Vec<Name>,
    },
    /// The header resolves, but its written for-target is not an implementor
    /// (E0138): a union — `T?` included — a literal, a function type, or a
    /// path naming an alias or an interface. Decided on the LOWERED
    /// subject's alias-expanded head (`subject_head_is_implementor`); no
    /// fact context is consulted, so this query cannot re-enter the
    /// resolver.
    ///
    /// The facts are deliberately NOT constructed, for the same reason
    /// [`Self::Poisoned`] withholds them: a subject no value inhabits must be
    /// invisible to every consumer. That is what keeps coherence honest — it
    /// sees no impl here at all, rather than re-deriving concreteness on a
    /// different spelling and disagreeing with E0138 (the two gates
    /// disagreeing is exactly how a mounted `implement I for bool` and a
    /// local `implement I for true | false` both escaped E0132).
    NotImplementor {
        /// The written subject, as lowered — the diagnostic's payload.
        target: baml_type::Ty,
        /// The header's facts, with `for_ty_pattern` REPLACED by the Error
        /// sentinel. Kept so the IDE can still describe the block (its
        /// interface, methods, bindings); withheld from selection through
        /// [`Self::resolved`], which is what keeps an uninhabitable subject
        /// out of dispatch and coherence.
        facts: ImplFacts<'db>,
    },
    /// Lowering the header asks for the header itself: an associated type
    /// bound to a projection that selects this very impl, or an impl that
    /// selects it in turn.
    Cyclic,
    Resolved(ImplFacts<'db>),
}

impl<'db> ImplHeaderResolution<'db> {
    /// The facts, when the header resolved cleanly — the SELECTION surface.
    /// A header that carries its own rejection answers `None`, so no
    /// resolver, dispatch path, or coherence check can see it.
    pub fn resolved(&self) -> Option<&ImplFacts<'db>> {
        match self {
            Self::Resolved(facts) => Some(facts),
            Self::Unresolved
            | Self::Poisoned { .. }
            | Self::NotImplementor { .. }
            | Self::Cyclic => None,
        }
    }

    /// The facts for DESCRIBING the block (IDE hover, `describe`, export
    /// listings), which want a rejected impl's shape even though nothing may
    /// select it. A rejected subject reads as the Error sentinel, so a
    /// consumer that does inspect the type sees a diagnosed value rather
    /// than a subject no value inhabits.
    pub fn for_display(&self) -> Option<&ImplFacts<'db>> {
        match self {
            Self::Resolved(facts) | Self::NotImplementor { facts, .. } => Some(facts),
            Self::Unresolved | Self::Poisoned { .. } | Self::Cyclic => None,
        }
    }
}

owned_salsa_value!(ImplHeaderResolution);

fn impl_facts_cycle_result<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _block: ImplLoc<'db>,
) -> ImplHeaderResolution<'db> {
    ImplHeaderResolution::Cyclic
}

/// The resolution-relevant facts of one impl block, behind the header's
/// validity decision ([`ImplHeaderResolution`]).
#[salsa::tracked(returns(ref), cycle_result = impl_facts_cycle_result)]
pub fn impl_facts<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> ImplHeaderResolution<'db> {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let file = block.file(db);

    // Set when the written for-target is not an implementor (E0138); the
    // header still lowers, so the facts stay available to the IDE.
    let mut not_implementor: Option<baml_type::Ty> = None;
    // The generic frame and for-target. Both spellings arrive in one shape
    // (an in-body block carries its class's generics and the class as its
    // for-target), so this is the one path.
    let frame = crate::lower::impl_frame(db, block);
    let bounds_map = crate::lower::impl_generic_bounds(db, block);
    let param_bounds: Vec<Vec<baml_type::Interface>> = frame
        .iter()
        .map(|param| bounds_map.get(param).cloned().unwrap_or_default())
        .collect();
    let ctx = crate::lower::lower_ctx_for_file(db, file)
        .with_frame(frame.clone())
        .with_bounds(bounds_map.clone());
    let for_ty_plain =
        crate::lower::reject_holes(&ctx.lower_type_ref(&data.type_refs, data.for_target));
    // E0138, decided on the LOWERED form — never the normalized one.
    // Lowering is exactly the right amount of resolution: it applies the
    // builtin bridges (so `Future<T>` and `E.A` are seen for what they
    // denote) and leaves alias heads in place — the gate expands those itself
    // (`subject_head_is_implementor`) — while leaving unions uncollapsed (so
    // `true | false` stays a union rather than becoming the valid subject
    // `bool`). It is the collapse that made this gate and coherence disagree.
    //
    // The subject is REPLACED by the Error sentinel rather than withheld: the
    // rest of the header still lowers, so the IDE keeps a fact set to
    // describe, while every selection path sees a diagnosed sentinel instead
    // of a subject no value inhabits.
    let for_ty_pattern = if subject_head_is_implementor(db, &for_ty_plain) {
        ClosedTy::from_plain(&for_ty_plain)
    } else {
        not_implementor = Some(for_ty_plain);
        ClosedTy::from_plain(&baml_type::Ty::error())
    };
    let params = frame;
    // An impl names its interface by path. A path headed by an item of this
    // namespace (`baml.ToString` beside a `class baml`) is a projection off
    // that item, which names no interface — and determining what it does
    // name asks the impls for that item, this one included: a cycle. The
    // header resolves to nothing; the diagnostics lane reports the path.
    if let baml_compiler2_hir::type_ref::TypeRefKind::Path { path, .. } =
        &data.type_refs.get(data.interface_target).kind
        && let [first, _, ..] = path.segments()
        && let baml_compiler2_hir::package::PathHead::Plain =
            ctx.type_path_head(path.origin(), path.segments())
        && ctx.lexical_generic(first).is_none()
        && baml_compiler2_hir::namespace::namespace_declares(
            db,
            file.source_root(db),
            ctx.namespace_context(),
            first,
        )
    {
        return ImplHeaderResolution::Unresolved;
    }
    let Some(interface) = crate::lower::reject_holes(&ctx.lower_type_ref_at(
        &data.type_refs,
        data.interface_target,
        crate::lower::TypePosition::ConstraintHead,
    ))
    .as_interface() else {
        return ImplHeaderResolution::Unresolved;
    };
    let interface = ClosedInterface::from_constraint(&interface);
    // A declared generic param that neither the for-target nor the
    // implemented interface's arguments determine leaves a frame slot no
    // match can ever bind: the header is POISONED (see
    // [`ImplHeaderResolution::Poisoned`]) and the impl resolves nowhere.
    // E0135 renders this very list (`validate_impl_signatures`).
    let unconstrained: Vec<Name> = if not_implementor.is_some() {
        // The subject is the Error sentinel now, so it mentions no param —
        // reporting every param as unconstrained would be an artifact of
        // this fill, not of the source.
        Vec::new()
    } else {
        params
            .iter()
            .filter(|param| {
                !crate::infer::ty_mentions_param(&for_ty_pattern, param)
                    && !interface
                        .generics
                        .iter()
                        .any(|arg| crate::infer::ty_mentions_param(arg, param))
            })
            .map(|param| param.name().clone())
            .collect()
    };
    if !unconstrained.is_empty() {
        return ImplHeaderResolution::Poisoned { unconstrained };
    }
    // A served interface's row states every member and default, so its pins are
    // completed here. For a source interface completing them would lower the
    // interface's declaration from inside selection, which can ask for this
    // very header: only the written bindings are read, and a reader fills the
    // rest from the declaration ([`resolved_pin`]).
    let served_interface =
        crate::extern_loc::mounted_interface_loc(db, &interface.name).map(DeclRef::External);
    let associated_types = if let Some(interface_ref) = served_interface {
        let package = baml_compiler2_hir::file_package::file_package(db, file);
        crate::interfaces::lower_associated_bindings(
            &crate::interfaces::LowerScope {
                db,
                package_items: baml_compiler2_hir::package::package_items(db, package.root),
                ns_context: &package.namespace_path,
                generic_params: &params,
                bounds: &bounds_map,
                self_ty: None,
            },
            interface_ref,
            &interface.to_plain().generics,
            &for_ty_pattern.to_plain(),
            &data.type_refs,
            &data.associated_type_bindings,
            // `impl_data` reports them.
            &mut Vec::new(),
        )
        .into_iter()
        .map(|(name, ty)| (name, ClosedTy::from_plain(&ty)))
        .collect()
    } else {
        data.associated_type_bindings
            .iter()
            .filter_map(|binding| {
                binding.type_ref.map(|type_ref| {
                    (
                        binding.name.clone(),
                        ClosedTy::from_plain(&crate::lower::reject_holes(
                            &ctx.lower_type_ref(&data.type_refs, type_ref),
                        )),
                    )
                })
            })
            .collect()
    };

    let facts = ImplFacts {
        header: ImplHeader {
            interface,
            for_ty_pattern,
            generic_params: params
                .into_iter()
                .zip(param_bounds.iter().map(|bounds| {
                    bounds
                        .iter()
                        .map(ClosedInterface::from_constraint)
                        .collect::<Vec<_>>()
                }))
                .collect(),
            associated_types,
        },
        methods: data.methods.clone(),
    };
    match not_implementor {
        Some(target) => ImplHeaderResolution::NotImplementor { target, facts },
        None => ImplHeaderResolution::Resolved(facts),
    }
}

/// Every impl block written in a package's own SOURCE files, in source order.
///
/// Empty for a package served from its interface (a runtime mount, the
/// precompiled stdlib): its impls are exported rows with no source block. So
/// this only answers questions about a package's own source; which impls EXIST
/// is [`package_impl_index`]'s question.
#[salsa::tracked(returns(ref))]
pub fn source_impl_locs(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> Vec<ImplLoc<'_>> {
    let mut out = Vec::new();
    // Scan only the package's own files, so edits to another root's file
    // set never invalidate this query.
    for file in package.files(db) {
        out.extend(
            baml_compiler2_hir::item_data::file_impls(db, *file)
                .iter()
                .copied(),
        );
    }
    out
}

/// Every source impl block whose HEAD names `interface`, across all packages
/// contributing files — the definition-site inverse of [`impls_for_type`]'s
/// per-receiver scan, for `describe`/IDE surfaces ("who implements this?").
///
/// Matching is nominal on the head's qualified name (implements is nominal):
/// every generic instantiation of `Foo` names `Foo`, so instantiations are not
/// distinguished here. Only the packages `viewer` can see are searched
/// ([`baml_compiler2_hir::package::visible_packages`]), in that deterministic order, blocks in source
/// order within each. Mounted and precompiled packages ship no source
/// blocks, so their impls are not listed.
#[salsa::tracked(returns(ref))]
pub fn impls_naming_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<ImplLoc<'db>> {
    let name = &baml_compiler2_hir::item_data::interface_data(db, interface).name;
    let target = crate::lower::qualify_def(
        db,
        baml_compiler2_hir::contributions::Definition::Interface(interface),
        name,
    );
    let mut out = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, viewer) {
        for &block in source_impl_locs(db, package) {
            let Some(facts) = impl_facts(db, block).resolved() else {
                continue;
            };
            if facts.interface.name == target {
                out.push(block);
            }
        }
    }
    out
}

/// The fact-poor equality context (TIR's `AliasEquivCtx`): aliases and
/// enum variants only. Everything else answers the conservative default,
/// which is both sufficient (matching is invariant equality) and the
/// termination argument (a fact-rich context would let the matcher
/// re-enter the resolver that called it).
pub(crate) struct AliasOnlyFacts<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    memoized: Option<crate::facts::Facts<'db>>,
}

impl<'db> AliasOnlyFacts<'db> {
    /// A one-shot alias/enum context. Use [`Self::memoized`] when the same
    /// context spans a candidate scan and will see repeated type heads.
    pub(crate) fn new(db: &'db dyn baml_compiler2_hir::Db) -> AliasOnlyFacts<'db> {
        AliasOnlyFacts { db, memoized: None }
    }

    /// A scan-local alias/enum context. A memo must not outlive one query
    /// execution - it would serve rows from a stale revision and suppress the
    /// dependency reads a later execution needs.
    fn memoized(db: &'db dyn baml_compiler2_hir::Db) -> AliasOnlyFacts<'db> {
        AliasOnlyFacts {
            db,
            memoized: Some(crate::facts::Facts::judging(
                db,
                rustc_hash::FxHashMap::default(),
            )),
        }
    }
}

impl TypeContext for AliasOnlyFacts<'_> {
    fn well_known(&self, head: baml_type::normalize::WellKnownHead) -> Option<DeclName> {
        baml_type::normalize::well_known_decl(
            baml_compiler2_hir::package::lang_roots(self.db),
            head,
        )
    }
    fn alias_def(&self, name: &DeclName) -> Option<baml_type::Ty> {
        self.memoized.as_ref().map_or_else(
            || crate::facts::uncached_alias_def(self.db, name),
            |facts| facts.alias_def(name),
        )
    }
    fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, baml_type::Ty)> {
        self.memoized.as_ref().map_or_else(
            || crate::facts::uncached_generic_alias_template(self.db, name),
            |facts| facts.generic_alias_template(name),
        )
    }
    fn enum_variants(&self, name: &DeclName) -> Option<Vec<Name>> {
        self.memoized.as_ref().map_or_else(
            || crate::facts::uncached_enum_variants(self.db, name),
            |facts| facts.enum_variants(name),
        )
    }
    fn implements_interface(&self, _: &baml_type::Ty, _: &baml_type::Interface) -> bool {
        false
    }
    fn type_var_bound(&self, _: &ParamTy) -> Vec<baml_type::Interface> {
        Vec::new()
    }
    fn interface_requires(&self, _: &baml_type::Interface, _: &baml_type::Interface) -> bool {
        false
    }
    fn associated_type_bound(
        &self,
        _: &baml_type::Interface,
        _: Name,
    ) -> Vec<baml_type::Interface> {
        Vec::new()
    }
    fn project(
        &self,
        _: &baml_type::Ty,
        _: &baml_type::Interface,
        _: &Name,
        _: u32,
    ) -> baml_type::normalize::ProjectionStep {
        baml_type::normalize::ProjectionStep::Opaque
    }
}

/// A concrete receiver: a value whose runtime type pins a single static
/// impl. A bare blanket `implement<T> I for T` applies ONLY to these.
pub(crate) fn is_concrete_receiver(ty: &Ty) -> bool {
    matches!(
        ty.kind(),
        InferTy::Class(..)
            | InferTy::Enum(..)
            | InferTy::Int
            | InferTy::Bigint
            | InferTy::Float
            | InferTy::String
            | InferTy::Bool
            | InferTy::Null
            | InferTy::Uint8Array
            | InferTy::List(..)
            | InferTy::Map { .. }
            | InferTy::Future(..)
            | InferTy::Type
            | InferTy::Resource
            | InferTy::PromptAst
    )
}

/// Resolution-relevant impl facts in a location-free shape shared by source
/// blocks ([`ImplFacts`]) and mounted export rows. Closed for the same
/// reason as [`ImplFacts`].
#[derive(Debug, Clone, PartialEq)]
pub struct ImplHeader {
    pub interface: baml_type::interned::ClosedInterface,
    pub for_ty_pattern: baml_type::interned::ClosedTy,
    /// The impl's own generic params with their CONJUNCTIVE bounds (each
    /// bound an interface reference).
    pub generic_params: Vec<(ParamTy, Vec<baml_type::interned::ClosedInterface>)>,
    pub associated_types: Vec<(Name, baml_type::interned::ClosedTy)>,
}

/// A resolved impl's identity WITH its facts, split once by where it is
/// declared: the two lanes carry different fact payloads, so the block and
/// the facts that describe it travel together and cannot disagree.
#[derive(Clone, PartialEq)]
pub enum ResolvedImplFacts<'db> {
    /// A source block and its lowered facts.
    Source {
        block: ImplLoc<'db>,
        facts: &'db ImplFacts<'db>,
    },
    /// An exported impl row of a package served from its interface — a
    /// runtime mount and the precompiled stdlib alike: its identity is the
    /// block, and its provided methods mint through it. Its facts are
    /// re-hydrated through the tracked [`extern_impl_facts`] and borrowed —
    /// the memoized candidate entry stays fact-free, as for Source.
    External {
        block: ExternImplLoc<'db>,
        facts: &'db ImplHeader,
    },
}

impl<'db> ResolvedImplFacts<'db> {
    /// The header these facts carry, wherever the block is declared.
    pub fn header(&self) -> &'db ImplHeader {
        match self {
            Self::Source { facts, .. } => &facts.header,
            Self::External { facts, .. } => facts,
        }
    }

    /// The block these facts describe, wherever it is declared.
    pub fn block(&self) -> crate::extern_loc::ImplRef<'db> {
        match self {
            Self::Source { block, .. } => baml_compiler2_hir::loc::DeclRef::Source(*block),
            Self::External { block, .. } => baml_compiler2_hir::loc::DeclRef::External(*block),
        }
    }

    /// Look up a method explicitly provided by this impl block (source or mounted).
    pub fn provided_method(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        name: &Name,
    ) -> Option<crate::extern_loc::FunctionRef<'db>> {
        match self {
            Self::Source { facts, .. } => facts
                .methods
                .iter()
                .copied()
                .find(|&method| {
                    baml_compiler2_hir::item_data::function_data(db, method).name == *name
                })
                .map(baml_compiler2_hir::loc::DeclRef::Source),
            Self::External { block, .. } => {
                extern_impl_method(db, *block, name).map(baml_compiler2_hir::loc::DeclRef::External)
            }
        }
    }
}

impl std::ops::Deref for ResolvedImplFacts<'_> {
    type Target = ImplHeader;

    fn deref(&self) -> &ImplHeader {
        self.header()
    }
}

/// One resolved impl plus the generic instantiation the match pinned.
#[derive(Clone, PartialEq)]
pub struct ResolvedImpl<'db> {
    pub facts: ResolvedImplFacts<'db>,
    pub bindings: FxHashMap<ParamTy, Ty>,
}

/// A memoized candidate: the impl's identity and the match's bindings.
/// Deliberately fact-free: source facts are Salsa-derived and must be
/// re-hydrated by `impls_for_type` so the caller records their live query
/// dependency rather than retaining a stale borrowed result here; an
/// exported row's facts re-hydrate through the tracked
/// [`extern_impl_facts`].
#[derive(Clone, PartialEq)]
struct CachedResolvedImpl<'db> {
    block: crate::extern_loc::ImplRef<'db>,
    bindings: FxHashMap<ParamTy, Ty>,
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CachedResolvedImpl<'_> {}

impl ResolvedImpl<'_> {
    /// The interface this impl provides, realized through the match's
    /// bindings. Associated members carry only what the HEADER wrote -
    /// block-level `type X = ...` bindings and defaults resolve
    /// per-member (`resolved_pin`); [`Self::implemented_view`] is the
    /// complete spelling.
    pub fn implemented(&self) -> InferInterface {
        self.facts
            .interface
            .as_reference()
            .substitute_bindings(&self.bindings)
    }

    /// The COMPLETE realized view of the implemented interface for
    /// subject `self_ty`: every associated member the interface declares,
    /// resolved through the same ladder projection uses (header pin,
    /// block-level binding, realized default) - the spelling runtime
    /// dispatch keys on.
    pub fn implemented_view(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        self_ty: &Ty,
    ) -> InferInterface {
        let header = self.implemented();
        let declared: Vec<baml_type::Name> = {
            match crate::facts::definition_of(db, &header.name) {
                Some(baml_compiler2_hir::contributions::Definition::Interface(loc)) => {
                    baml_compiler2_hir::item_data::interface_data(db, loc)
                        .associated_types
                        .iter()
                        .map(|assoc| assoc.name.clone())
                        .collect()
                }
                _ => match crate::package_interface::mounted_type_row(db, &header.name) {
                    Some(crate::package_interface::ExportedType::Interface {
                        associated_types,
                        ..
                    }) => associated_types
                        .iter()
                        .map(|assoc| assoc.name.clone())
                        .collect(),
                    _ => return header,
                },
            }
        };
        let associated_types = declared
            .into_iter()
            .filter_map(|member| resolved_pin(db, self, self_ty, &member).map(|pin| (member, pin)))
            .collect();
        InferInterface::new(header.name.clone(), header.generics, associated_types)
    }
}

impl<'db> ResolvedImpl<'db> {
    /// What this impl PROVIDES for method `name` — the function that runs
    /// when the impl matches. `None` means the block leaves the method to
    /// the interface's default body (Rust-trait semantics: an impl provides
    /// a method or adopts the default; there is no override relation).
    pub fn provided_method(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        name: &Name,
    ) -> Option<crate::extern_loc::FunctionRef<'db>> {
        self.facts.provided_method(db, name)
    }

    /// The block this impl is, wherever it is declared.
    pub fn block(&self) -> crate::extern_loc::ImplRef<'db> {
        self.facts.block()
    }

    /// The impl's generic params realized through the match, in
    /// declaration order: the owner frame of any method the impl provides.
    pub fn realized_frame(&self) -> Vec<Ty> {
        self.facts
            .generic_params
            .iter()
            .map(|(param, _)| {
                self.bindings.get(param).cloned().unwrap_or_else(|| {
                    unreachable!("matched impl left generic `{}` unbound", param.name())
                })
            })
            .collect()
    }

    /// The function that runs for method `name` on `self_ty` through this
    /// impl, with the instantiation of that function's owner frame: the
    /// method the impl provides, at [`Self::realized_frame`]; otherwise the
    /// interface's default body, at `[Self = self_ty, interface
    /// generics..]`. Source and served impls and interfaces alike. `None`
    /// when the interface has no body for the method.
    pub fn method_with_frame(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        self_ty: &Ty,
        name: &Name,
    ) -> Option<(crate::extern_loc::FunctionRef<'db>, Vec<Ty>)> {
        if let Some(provided) = self.provided_method(db, name) {
            return Some((provided, self.realized_frame()));
        }
        let implemented = self.implemented();
        let default = interface_default_body(db, &implemented.name, name)?;
        let mut frame = Vec::with_capacity(1 + implemented.generics.len());
        frame.push(self_ty.clone());
        frame.extend(implemented.generics.iter().cloned());
        Some((default, frame))
    }
}

/// The default body interface `interface` gives its method `name`, wherever
/// the interface is declared; `None` for a required method or one it does
/// not declare.
pub fn interface_default_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    name: &Name,
) -> Option<crate::extern_loc::FunctionRef<'db>> {
    let Some(baml_compiler2_hir::contributions::Definition::Interface(source)) =
        crate::facts::definition_of(db, interface)
    else {
        return crate::extern_loc::extern_interface_default(db, interface, name)
            .map(baml_compiler2_hir::loc::DeclRef::External);
    };
    baml_compiler2_hir::item_data::interface_data(db, source)
        .methods
        .iter()
        .copied()
        .find(|&method| {
            baml_compiler2_hir::item_data::function_data(db, method).name == *name
                && baml_compiler2_hir::item_data::function_has_body(db, method)
        })
        .map(baml_compiler2_hir::loc::DeclRef::Source)
}

/// The realized value of associated `member` under a resolved impl: the
/// impl's own binding substituted through the match, else the interface's
/// default realized at the receiver - rustc's `leaf_def` walk (the
/// default fills only when the impl omits the binding).
pub(crate) fn resolved_pin(
    db: &dyn baml_compiler2_hir::Db,
    resolved: &ResolvedImpl<'_>,
    self_ty: &Ty,
    member: &Name,
) -> Option<Ty> {
    if let Some((_, declared)) = resolved
        .facts
        .associated_types
        .iter()
        .find(|(name, _)| name == member)
    {
        return Some(declared.as_ty().substitute_bindings(&resolved.bindings));
    }
    realized_assoc_default(db, &resolved.implemented(), self_ty, member)
}

/// The interface's declared DEFAULT for `member`, realized at a use site:
/// `Self` = `self_ty` and the interface's generic parameters via the shared
/// positional instantiation `[Self, args..]` (associated types are not
/// slots; a Self-referencing default like `type Items
/// = Self.Item[]` becomes a projection on `self_ty` that the canonical
/// walk re-reduces, fuel-bounded). This implements the spec's
/// fill-at-reference rule ("associated types with defaults may be omitted
/// and will use said defaults") - deliberately BROADER than rustc, where
/// a rigid projection never reduces to a trait-definition default; in
/// BAML the written reference itself fixes omitted defaulted members.
pub(crate) fn realized_assoc_default(
    db: &dyn baml_compiler2_hir::Db,
    target: &InferInterface,
    self_ty: &Ty,
    member: &Name,
) -> Option<Ty> {
    if let Some(crate::package_interface::ExportedType::Interface {
        generic_params,
        associated_types,
        ..
    }) = crate::package_interface::mounted_type_row(db, &target.name)
    {
        let default = associated_types
            .iter()
            .find(|assoc| &assoc.name == member)?
            .default
            .as_ref()?;
        let instantiation = crate::method_resolution::interface_instantiation(
            self_ty,
            target,
            generic_params.len(),
        )?;
        return Some(crate::lower::substitute_params(
            &Ty::from_plain(default),
            &instantiation,
        ));
    }
    let (interface, data) = assoc_realization_env(db, target)?;
    let lowered = crate::lower::interface_assoc_default(db, interface, member.clone())
        .0
        .as_ref()?;
    let instantiation = crate::method_resolution::interface_instantiation(
        self_ty,
        target,
        data.generic_params.len(),
    )?;
    // Declaration-side lowering is plain now; the engine's substitution
    // ingests it (plain→interned, the total direction).
    Some(crate::lower::substitute_params(
        &interned_ty(lowered),
        &instantiation,
    ))
}

/// The declared BOUND of `member` (`type member extends J`), realized at
/// the reference - rustc's `explicit_item_bounds` instantiated: what a
/// still-symbolic projection is provable against.
/// Equivalence over matcher values: both sides close (the entry gates
/// reject open goals; patterns/pins are declaration-side), so an open
/// operand slipping through matches NOTHING — fail closed, never a
/// laundered verdict.
pub(crate) fn eq_admitted(a: &Ty, b: &Ty, eq: &impl TypeContext) -> bool {
    let (Ok(a), Ok(b)) = (
        baml_type::interned::ClosedTy::try_from(a),
        baml_type::interned::ClosedTy::try_from(b),
    ) else {
        return false;
    };
    equivalent_interned(&a, &b, eq)
}

/// [`realized_assoc_bound`]'s PLAIN entry, for the declaration-side
/// consumers (lowering's projection probe, the facts oracle): plain inputs
/// intern on the way in (the total ingestion direction), and the realized
/// bound exits through the [`ClosedTy`](baml_type::interned::ClosedTy)
/// boundary — closed inputs substituted into declaration-side (var-free)
/// bounds realize to a closed bound, so the closure cannot fail.
pub(crate) fn realized_assoc_bound_plain(
    db: &dyn baml_compiler2_hir::Db,
    target: &baml_type::Interface,
    self_ty: &baml_type::Ty,
    member: &Name,
) -> Option<baml_type::Ty> {
    let target = InferInterface::from_constraint(target);
    let self_ty = Ty::from_plain(self_ty);
    let bound = realized_assoc_bound(db, &target, &self_ty, member)?;
    Some(
        baml_type::interned::ClosedTy::try_from(&bound)
            .unwrap_or_else(|_| unreachable!("closed inputs realize to a closed bound"))
            .to_plain(),
    )
}

pub(crate) fn realized_assoc_bound(
    db: &dyn baml_compiler2_hir::Db,
    target: &InferInterface,
    self_ty: &Ty,
    member: &Name,
) -> Option<Ty> {
    if let Some(crate::package_interface::ExportedType::Interface {
        generic_params,
        associated_types,
        ..
    }) = crate::package_interface::mounted_type_row(db, &target.name)
    {
        let bound = associated_types
            .iter()
            .find(|assoc| &assoc.name == member)?
            .bound
            .as_ref()?;
        let instantiation = crate::method_resolution::interface_instantiation(
            self_ty,
            target,
            generic_params.len(),
        )?;
        let bound_ty = Ty::intern(InferTy::Interface(
            bound.name.clone(),
            bound.generics.iter().map(Ty::from_plain).collect(),
            bound
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                .collect(),
        ));
        return Some(crate::lower::substitute_params(&bound_ty, &instantiation));
    }
    let (interface, data) = assoc_realization_env(db, target)?;
    let lowered = crate::lower::interface_assoc_bound(db, interface, member.clone())
        .0
        .as_ref()?;
    let instantiation = crate::method_resolution::interface_instantiation(
        self_ty,
        target,
        data.generic_params.len(),
    )?;
    // Declaration-side lowering is plain now; the engine's substitution
    // ingests it (plain→interned, the total direction).
    Some(crate::lower::substitute_params(
        &interned_ty(lowered),
        &instantiation,
    ))
}

/// The interface definition and its data for a realization. Arity is NOT
/// judged here: every caller proceeds into
/// [`crate::method_resolution::interface_instantiation`], which owns the
/// single arity gate (and its construction-bug assert).
fn assoc_realization_env<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    target: &InferInterface,
) -> Option<(
    baml_compiler2_hir::loc::InterfaceLoc<'db>,
    &'db baml_compiler2_hir::item_data::InterfaceData<'db>,
)> {
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    let Some(baml_compiler2_hir::contributions::Definition::Interface(interface)) =
        facts.definition_of(&target.name)
    else {
        return None;
    };
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    Some((interface, data))
}

/// Every impl an admissible `concrete` type matches, across every package
/// in the compilation (enumeration has no interface side to derive
/// search roots from, and coherence guarantees the set is
/// overlap-free; per-package visibility gating is I7/S17's). The
/// candidate source for concrete-receiver interface members - the
/// rust-analyzer trait-impl candidate tier of method resolution.
/// Candidates whose implemented interface still carries impl variables
/// after the for-target match (`implement<O> Add<O> for int` - `O` is
/// not determined by the receiver) are SKIPPED: surfacing them needs
/// call-site variable introduction (the probe machinery), and leaking
/// raw impl params into a body's inference would collide with its
/// frame. Fail-safe, not fail-wrong.
/// The dispatch views every impl block contributes for a PLAIN receiver —
/// the downstream (MIR) entry: the receiver interns on the way in, each
/// resolved impl's implemented view realizes engine-side, and the views
/// exit through the closed boundary (declaration-realized values over a
/// closed receiver are closed; rigid type variables are not inference
/// variables).
///
/// `structural` selects the structural roots worth proving: deciding `Hash`
/// walks the receiver's whole type graph, so a caller after one interface or
/// member should reject roots that cannot lead to it.
pub fn impl_views_for_type(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    concrete: &baml_type::Ty,
    include_default: impl Fn(&DeclName) -> bool,
) -> Vec<baml_type::Interface> {
    // Enumeration takes the plain goal directly; the interned form is only
    // needed as the subject `implemented_view` realizes against (and its
    // `None` is the Error-carrying rejection, which enumeration shares).
    let Some(interned) = try_interned_ty(concrete) else {
        return Vec::new();
    };
    let mut views: Vec<_> = impls_for_type(db, viewer, concrete)
        .into_iter()
        .map(|resolved| {
            let view = resolved.implemented_view(db, &interned);
            baml_type::Interface::try_from(&view)
                .unwrap_or_else(|_| unreachable!("realized view of a closed receiver is closed"))
        })
        .collect();
    let facts = crate::facts::Facts::new(db, viewer);
    for interface in visible_default_interface_candidates(db, viewer) {
        if !include_default(&interface.name)
            || !default_root_applies(db, &facts, &interned, &interface)
        {
            continue;
        }
        let view = baml_type::Interface::try_from(&interface).expect("default interface is closed");
        if !views.contains(&view) {
            views.push(view);
        }
    }
    views
}

/// The `requires`-closure budget of a consumer that needs every ancestor: no
/// limit. A walk ends by itself, because it never follows a clause back to an
/// interface on its own path. A smaller budget silently sees fewer ancestors
/// of a source interface than of a served one, whose row lists its closure
/// flattened.
pub const REQUIRES_CLOSURE_FUEL: u32 = u32::MAX;

/// [`direct_requires_closure`]'s PLAIN entry, same boundary discipline as
/// [`impl_views_for_type`].
pub fn direct_requires_closure_plain(
    db: &dyn baml_compiler2_hir::Db,
    root: &baml_type::Interface,
    self_ty: &baml_type::Ty,
    fuel: u32,
) -> Vec<baml_type::Interface> {
    let root = InferInterface::from_constraint(root);
    let self_ty = interned_ty(self_ty);
    direct_requires_closure(db, &root, &self_ty, fuel)
        .into_iter()
        .map(|reference| {
            baml_type::Interface::try_from(&reference)
                .unwrap_or_else(|_| unreachable!("requires closure of closed inputs is closed"))
        })
        .collect()
}

/// Takes the goal PLAIN: enumeration is keyed and memoized on the plain
/// form, so that is what this actually operates on. Engine callers holding
/// an interned goal close it themselves ([`ClosedTy`]),
/// which is the point - an open goal has no impls, and the disposition for
/// one belongs to the caller that knows why its type is still open. Callers
/// already holding a plain type (the MIR/IDE surfaces) pay nothing.
///
/// RIGID vars (skolems) are legal in goals, as in `resolve_impl`:
/// `self: RbeBox<T>` inside the impl's own body matches the impl with the
/// placeholder as an opaque constant. Bounds the match places on rigid
/// bindings are the CALLER's to discharge against its param env
/// (`lookup_impl_member` does).
pub fn impls_for_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    concrete: &baml_type::Ty,
) -> Vec<ResolvedImpl<'db>> {
    // A literal-typed value implements what its base primitive does -
    // the same rule `resolve_impl` applies to a single goal, applied to
    // enumeration. Without it a literal RECEIVER (`(3.0).cmp(x)`) sees
    // no impls at all while an identically-valued `float`-typed one sees
    // them, so the same call would resolve differently by spelling.
    // Widening also binds `Self` to the primitive, which is what makes
    // an `other: Self` parameter accept any value of that type rather
    // than only the receiver's own literal.
    //
    // Widen BEFORE the memo key is built, so both spellings share one
    // cache entry instead of the literal interning a second, empty one.
    // An enum variant likewise implements what its enum does.
    if let baml_type::Ty::Literal(literal, _) = concrete {
        let widened =
            baml_type::Ty::from_primitive(baml_type::PrimitiveType::from_literal(literal));
        return impls_for_type(db, viewer, &widened);
    }
    if let baml_type::Ty::EnumVariant(name, _) = concrete {
        return impls_for_type(db, viewer, &baml_type::Ty::Enum(name.clone()));
    }
    let key = ImplTypeKey::new(db, viewer, concrete.clone());
    let implementations: Vec<_> = impls_for_type_cached(db, key)
        .iter()
        .map(|cached| ResolvedImpl {
            facts: matched_impl_facts(db, cached.block),
            bindings: cached.bindings.clone(),
        })
        .filter(|resolved| {
            // `AnyClass` is an explicit narrowing surface, not another
            // concrete-member provider. Keep its blanket witness out of the
            // concrete receiver lookup tier so established fields and methods
            // named `get`, `name`, `type`, and so on retain their resolution.
            // Explicit `reflect.AnyClass` receivers dispatch through
            // `resolve_impl`, where the witness remains available.
            //
            // Read off the declared header: realization substitutes into the
            // arguments and never touches the name.
            provides_concrete_members(lang_roots(db), &resolved.facts.interface.name)
        })
        .collect();
    implementations
}

/// Whether an implemented interface contributes members to an unqualified
/// concrete-receiver lookup. `AnyClass` is reachable only after explicit
/// narrowing, so its blanket default methods must stay out of both the ground
/// registry and the inference-variable method probe.
pub(crate) fn provides_concrete_members(lang: baml_base::LangRoots, interface: &DeclName) -> bool {
    !interface.is_lang_root_type(lang, baml_base::LangPackage::Reflect, "AnyClass")
}

/// Whether `member` of `interface` is `baml.Concrete`'s static `type()`.
/// Every concrete type implements `Concrete`, so the member is reached only
/// through a type qualifier (`int.type()`): value receivers never see it, and
/// `x.type` keeps naming a field or method of `x`'s own. On a type qualifier
/// it yields to any other interface that declares `type`.
pub fn is_concrete_type_member(
    lang: baml_base::LangRoots,
    interface: &DeclName,
    member: &baml_type::Name,
) -> bool {
    member.as_str() == "type"
        && interface.is_lang_root_type(lang, baml_base::LangPackage::Baml, "Concrete")
}

/// Drops `baml.Concrete` from the interfaces declaring `member` when the
/// member is its `type` and another interface declares it too
/// ([`is_concrete_type_member`]).
pub(crate) fn demote_concrete_type_member<T>(
    lang: baml_base::LangRoots,
    member: &baml_type::Name,
    declarers: &mut Vec<T>,
    interface: impl Fn(&T) -> &DeclName,
) {
    let concrete = |declarer: &T| is_concrete_type_member(lang, interface(declarer), member);
    if declarers.iter().any(|declarer| !concrete(declarer)) {
        declarers.retain(|declarer| !concrete(declarer));
    }
}

/// Compiler-derived interfaces may deliberately narrow a blanket stdlib impl.
/// Keep impl enumeration and direct goal resolution on the same membership
/// surface as normalization; otherwise their default methods leak onto values
/// the derived interface excludes (for example, `map.get` resolving to
/// `AnyClass.get`).
fn derived_impl_allows(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &DeclName,
) -> bool {
    if !interface.is_lang_root_type(lang_roots(db), baml_base::LangPackage::Reflect, "AnyClass") {
        return true;
    }
    let Ok(concrete_closed) = baml_type::interned::ClosedTy::try_from(concrete) else {
        // Fail closed: an open value proves no membership.
        return false;
    };
    let normalized =
        baml_type::normalize::normalize_interned(&concrete_closed, &AliasOnlyFacts::new(db));
    matches!(normalized.kind(), InferTy::Class(..))
}

// PLAIN key, matching `impls_for_type`'s plain operand. Salsa DOES collect
// interned values (LRU, after a minimum staleness in revisions), but only
// at `Durability::LOW` — a key interned while reading only higher-durability
// inputs is never reused, so an interned handle here could outlive every
// other reference to its pool entry.
#[salsa::interned]
struct ImplTypeKey<'db> {
    /// The asking package: candidates come from what it can see.
    #[returns(clone)]
    viewer: baml_base::SourceRoot,
    #[returns(ref)]
    concrete: baml_type::Ty,
}

/// A recursive obligation can re-enter candidate assembly through
/// `bounds_hold`; inductive impl cycles contribute no candidates.
fn impls_for_type_cycle_result<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _type_key: ImplTypeKey<'db>,
) -> Vec<CachedResolvedImpl<'db>> {
    Vec::new()
}

/// Memoized ground candidate assembly. Concrete primitive/container types recur
/// throughout one project (especially through operator and interface lookup),
/// while their impl set is a pure Salsa-dependent function of the type, the
/// asking package, and package inputs. Cache that scan once instead of
/// re-walking every visible impl block for every expression that mentions the
/// same receiver type.
#[salsa::tracked(returns(ref), cycle_result = impls_for_type_cycle_result)]
fn impls_for_type_cached<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    type_key: ImplTypeKey<'db>,
) -> Vec<CachedResolvedImpl<'db>> {
    // The matcher's working vocabulary is interned: the plain key and each
    // candidate's plain pattern enter it here (total ingestion).
    let concrete = interned_ty(type_key.concrete(db));
    // Judged on the interned form (an O(1) flag) and memoized with the rest
    // of the scan: an error-carrying goal proves nothing.
    if concrete.has_error() {
        return Vec::new();
    }
    let eq = AliasOnlyFacts::memoized(db);
    let concrete = expand_alias_head(&concrete, &eq);
    let concrete_head = ImplForHead::of(&concrete);
    let mut out = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, type_key.viewer(db)) {
        // `package_impl_index` visits every source & mounted impl in `package`,
        // preserving full Salsa invalidation dependencies while narrowing the
        // candidate scan to matching concrete heads + wildcard/blanket impls.
        for facts in package_impl_candidates_for_head(db, package, concrete_head.as_ref()) {
            let pattern = expand_alias_head(&facts.for_ty_pattern, &eq);
            let pattern_has_typevar = pattern.has_typevar();
            if !pattern_has_typevar && !eq_admitted(&pattern, &concrete, &eq) {
                continue;
            }
            let params: Vec<ParamTy> = facts
                .generic_params
                .iter()
                .map(|(param, _)| param.clone())
                .collect();
            // Bare-blanket guard, as in `match_impl_head`.
            if let InferTy::TypeVar(param) = pattern.kind()
                && params.contains(param)
                && !is_concrete_receiver(&concrete)
            {
                continue;
            }
            let mut bindings = FxHashMap::default();
            if pattern_has_typevar
                && match_pattern(&pattern, &concrete, &params, &mut bindings, &eq)
                    != PatternMatch::Matched
            {
                continue;
            }
            if bounds_hold(
                db,
                &facts,
                &bindings,
                BLANKET_IMPL_BOUND_DEPTH,
                &mut Vec::new(),
            ) != BoundCheck::Holds
            {
                continue;
            }
            // The skip the doc comment describes: an implemented
            // interface still mentioning UNBOUND impl params is
            // undetermined by the receiver. Checked on the PATTERN side
            // (pre-substitution), so receiver-supplied rigid vars -
            // which are the body's own frame, legal in its inference -
            // never trip it even when their `ParamTy` identity shadows
            // an impl param's.
            let undetermined = |ty: &Ty| !pattern_fully_bound(ty, &params, &bindings);
            if facts.interface.generics.iter().any(&undetermined)
                || facts
                    .interface
                    .associated_types
                    .iter()
                    .any(|(_, ty)| undetermined(ty))
                || params.iter().any(|param| !bindings.contains_key(param))
            {
                continue;
            }
            // Every accepted candidate binds its FULL declared frame:
            // `impl_facts` poisons a phantom-param header at resolution
            // (E0135's impls never produce facts), and the guard above
            // skipped candidates whose params only the interface goal could
            // bind. Pinned because `ResolvedImpl::realized_frame` realizes the frame
            // with `unreachable!` on an absent binding.
            debug_assert!(
                params.iter().all(|param| bindings.contains_key(param)),
                "accepted impl candidate left a declared generic unbound"
            );
            out.push(CachedResolvedImpl {
                block: facts.block(),
                bindings,
            });
        }
    }
    out
}

/// Coarse concrete head of an impl `for`-target or receiver type, used to index
/// impl blocks per package without losing any candidate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ImplForHead {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
    Type,
    Resource,
    PromptAst,
    Class(DeclName),
    Enum(DeclName),
    List,
    Map,
    Tuple,
    Function,
    Future,
}

impl ImplForHead {
    /// Returns `Some(head)` only when `ty` has a fixed concrete top-level
    /// constructor that can never unify with a different concrete head.
    /// Aliases, type variables, unions, interfaces, literals, enum variants,
    /// and projections return `None` so they stay in the conservative wildcard
    /// bucket / fallback path.
    pub(crate) fn of(ty: &Ty) -> Option<Self> {
        Some(match ty.kind() {
            InferTy::Int => Self::Int,
            InferTy::Bigint => Self::Bigint,
            InferTy::Float => Self::Float,
            InferTy::String => Self::String,
            InferTy::Bool => Self::Bool,
            InferTy::Null => Self::Null,
            InferTy::Uint8Array => Self::Uint8Array,
            InferTy::Type => Self::Type,
            InferTy::Resource => Self::Resource,
            InferTy::PromptAst => Self::PromptAst,
            InferTy::Class(name, _) => Self::Class(name.clone()),
            InferTy::Enum(name) => Self::Enum(name.clone()),
            InferTy::List(_) => Self::List,
            InferTy::Map { .. } => Self::Map,
            InferTy::Tuple(_) => Self::Tuple,
            InferTy::Function { .. } => Self::Function,
            InferTy::Future(..) => Self::Future,
            _ => return None,
        })
    }
}

/// Per-package Salsa-tracked impl index partitioned by implemented interface
/// and concrete `for`-target head, preserving exact declaration order via
/// sorted index lists into `all`.
///
/// Built strictly from HIR data (`impl_block_data` + `lower_ctx_for_file`) for
/// source blocks — NEVER calling `impl_facts` — so indexing cannot form a
/// Salsa cycle when lowering one impl block's associated-type projections
/// triggers impl lookup in the same package. Any source block whose interface
/// or `for`-target cannot be resolved purely from HIR (type aliases, blanket
/// type parameters, builtin carrier classes, projections, unresolved paths) is
/// placed in the conservative fallback buckets (`unindexed_interfaces` /
/// `wildcards` / `by_interface_wildcards`), preserving exact completeness.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageImplIndex<'db> {
    all: Vec<crate::extern_loc::ImplRef<'db>>,
    by_interface: FxHashMap<DeclName, Vec<usize>>,
    unindexed_interfaces: Vec<usize>,
    by_head: FxHashMap<ImplForHead, Vec<usize>>,
    wildcards: Vec<usize>,
    by_interface_and_head: FxHashMap<(DeclName, ImplForHead), Vec<usize>>,
    by_interface_wildcards: FxHashMap<DeclName, Vec<usize>>,
}

// SAFETY: `PackageImplIndex` owns its collections; `'db` appears only inside
// Salsa IDs (`ImplRef<'db>`), never borrowed query references.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for PackageImplIndex<'_> {}

/// Pure-HIR index classification for a source impl block. Never queries
/// `impl_facts`, `impl_generic_bounds`, `type_alias_value`, or any lowering
/// query that could re-enter impl lookup.
fn source_impl_index_key<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> (Option<DeclName>, Option<ImplForHead>) {
    use baml_compiler2_hir::{contributions::Definition, package::PathHead, type_ref::TypeRefKind};

    use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let file = block.file(db);
    let ctx = crate::lower::lower_ctx_for_file(db, file);
    let has_generic = |seg: &Name| data.generics.iter().any(|param| &param.name == seg);
    let lang = lang_roots(db);

    let iface = match &data.type_refs.get(data.interface_target).kind {
        TypeRefKind::Path { path, .. } => {
            let segments = path.segments();
            if segments.is_empty() {
                None
            } else {
                let head = ctx.type_path_head(path.origin(), segments);
                if !matches!(head, PathHead::Lang(_)) && has_generic(&segments[0]) {
                    None
                } else {
                    match ctx.resolve_type(head, segments) {
                        Some(ResolvedTypeDefinition::Source(Definition::Interface(loc))) => {
                            Some(crate::lower::interface_qualified_name(db, loc))
                        }
                        Some(ResolvedTypeDefinition::Exported(exported)) => match *exported {
                            ExportedType::Interface { qtn, .. } => Some(qtn),
                            _ => None,
                        },
                        _ => None,
                    }
                }
            }
        }
        _ => None,
    };

    let for_head = match &data.type_refs.get(data.for_target).kind {
        TypeRefKind::Int => Some(ImplForHead::Int),
        TypeRefKind::Bigint => Some(ImplForHead::Bigint),
        TypeRefKind::Float => Some(ImplForHead::Float),
        TypeRefKind::String => Some(ImplForHead::String),
        TypeRefKind::Bool => Some(ImplForHead::Bool),
        TypeRefKind::Null => Some(ImplForHead::Null),
        TypeRefKind::Uint8Array => Some(ImplForHead::Uint8Array),
        TypeRefKind::Type => Some(ImplForHead::Type),
        TypeRefKind::List { .. } => Some(ImplForHead::List),
        TypeRefKind::Map { .. } => Some(ImplForHead::Map),
        TypeRefKind::Tuple { .. } => Some(ImplForHead::Tuple),
        TypeRefKind::Function { .. } => Some(ImplForHead::Function),
        TypeRefKind::Path { path, .. } => {
            let segments = path.segments();
            if let Some(short) = segments.last() {
                let head = ctx.type_path_head(path.origin(), segments);
                if !matches!(head, PathHead::Lang(_))
                    && (has_generic(&segments[0]) || segments[0].as_str() == "Self")
                {
                    None
                } else {
                    match ctx.resolve_type(head, segments) {
                        Some(ResolvedTypeDefinition::Source(def @ Definition::Class(_))) => {
                            let qtn = crate::lower::qualify_def(db, def, short);
                            if baml_type::compiler_aliases::by_definition(lang, &qtn).is_some() {
                                None
                            } else {
                                Some(ImplForHead::Class(qtn))
                            }
                        }
                        Some(ResolvedTypeDefinition::Source(def @ Definition::Enum(_))) => {
                            Some(ImplForHead::Enum(crate::lower::qualify_def(db, def, short)))
                        }
                        Some(ResolvedTypeDefinition::Exported(exported)) => match *exported {
                            ExportedType::Class { qtn, .. } => {
                                if baml_type::compiler_aliases::by_definition(lang, &qtn).is_some()
                                {
                                    None
                                } else {
                                    Some(ImplForHead::Class(qtn))
                                }
                            }
                            ExportedType::Enum { qtn, .. } => Some(ImplForHead::Enum(qtn)),
                            _ => None,
                        },
                        _ => None,
                    }
                }
            } else {
                None
            }
        }
        _ => None,
    };

    (iface, for_head)
}

#[salsa::tracked(returns(ref))]
fn package_impl_index<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> PackageImplIndex<'db> {
    let mut all = Vec::new();
    let mut by_interface: FxHashMap<DeclName, Vec<usize>> = FxHashMap::default();
    let mut unindexed_interfaces = Vec::new();
    let mut by_head: FxHashMap<ImplForHead, Vec<usize>> = FxHashMap::default();
    let mut wildcards = Vec::new();
    let mut by_interface_and_head: FxHashMap<(DeclName, ImplForHead), Vec<usize>> =
        FxHashMap::default();
    let mut by_interface_wildcards: FxHashMap<DeclName, Vec<usize>> = FxHashMap::default();

    let mut insert = |block: crate::extern_loc::ImplRef<'db>,
                      iface: Option<DeclName>,
                      head: Option<ImplForHead>| {
        let idx = all.len();
        all.push(block);
        match (&iface, &head) {
            (Some(iface), Some(head)) => {
                by_interface.entry(iface.clone()).or_default().push(idx);
                by_head.entry(head.clone()).or_default().push(idx);
                by_interface_and_head
                    .entry((iface.clone(), head.clone()))
                    .or_default()
                    .push(idx);
            }
            (Some(iface), None) => {
                by_interface.entry(iface.clone()).or_default().push(idx);
                wildcards.push(idx);
                by_interface_wildcards
                    .entry(iface.clone())
                    .or_default()
                    .push(idx);
            }
            (None, Some(head)) => {
                unindexed_interfaces.push(idx);
                by_head.entry(head.clone()).or_default().push(idx);
            }
            (None, None) => {
                unindexed_interfaces.push(idx);
                wildcards.push(idx);
            }
        }
    };

    for &block in source_impl_locs(db, package) {
        if baml_compiler2_hir::item_data::impl_block_data(db, block).is_default {
            continue;
        }
        let (iface, head) = source_impl_index_key(db, block);
        insert(baml_compiler2_hir::loc::DeclRef::Source(block), iface, head);
    }

    // ONE external lane: a runtime mount and the precompiled stdlib differ
    // in trust DATA on their rows, never in how their impls are reached.
    if let Some(interface) = crate::package_interface::mounted_interface(db, package) {
        for row in &interface.impls {
            let block = extern_impl_block(db, package, exported_impl_identity(row))
                .unwrap_or_else(|| unreachable!("an exported impl row mints its block"));
            let facts = extern_impl_facts(db, block);
            let iface = Some(facts.interface.name.clone());
            let head = ImplForHead::of(&facts.for_ty_pattern);
            insert(
                baml_compiler2_hir::loc::DeclRef::External(block),
                iface,
                head,
            );
        }
    }

    PackageImplIndex {
        all,
        by_interface,
        unindexed_interfaces,
        by_head,
        wildcards,
        by_interface_and_head,
        by_interface_wildcards,
    }
}

/// Re-hydrates an indexed [`ImplRef`] into [`ResolvedImplFacts`] lazily,
/// skipping source impls whose headers failed validation (unresolved, poisoned,
/// or non-implementor) and recording live Salsa dependencies on matched impls.
fn rehydrate_indexed_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: crate::extern_loc::ImplRef<'db>,
) -> Option<ResolvedImplFacts<'db>> {
    match block {
        baml_compiler2_hir::loc::DeclRef::Source(block) => {
            let facts = impl_facts(db, block).resolved()?;
            Some(ResolvedImplFacts::Source { block, facts })
        }
        baml_compiler2_hir::loc::DeclRef::External(block) => Some(ResolvedImplFacts::External {
            block,
            facts: extern_impl_facts(db, block),
        }),
    }
}

/// Merges three strictly-sorted mutually-disjoint `usize` slices in ascending
/// order, preserving exact package declaration order when combining indexed
/// buckets with wildcard / fallback buckets.
fn merge_sorted_three<'a>(
    a: &'a [usize],
    b: &'a [usize],
    c: &'a [usize],
) -> impl Iterator<Item = usize> + 'a {
    let mut ia = 0;
    let mut ib = 0;
    let mut ic = 0;
    std::iter::from_fn(move || {
        let va = a.get(ia).copied();
        let vb = b.get(ib).copied();
        let vc = c.get(ic).copied();
        let min = [va, vb, vc].into_iter().flatten().min()?;
        if va == Some(min) {
            ia += 1;
        } else if vb == Some(min) {
            ib += 1;
        } else {
            ic += 1;
        }
        Some(min)
    })
}

fn package_impl_candidates_for_head<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
    head: Option<&ImplForHead>,
) -> impl Iterator<Item = ResolvedImplFacts<'db>> + 'db {
    let index = package_impl_index(db, package);
    let (exact, wild, all_len) = match head {
        Some(head) => (
            index.by_head.get(head).map_or(&[][..], Vec::as_slice),
            index.wildcards.as_slice(),
            None,
        ),
        None => (&[][..], &[][..], Some(index.all.len())),
    };
    let mut i_all = 0;
    let mut ia = 0;
    let mut ib = 0;
    std::iter::from_fn(move || {
        if let Some(len) = all_len {
            if i_all < len {
                let i = i_all;
                i_all += 1;
                Some(i)
            } else {
                None
            }
        } else {
            match (exact.get(ia), wild.get(ib)) {
                (Some(&x), Some(&y)) if x <= y => {
                    ia += 1;
                    Some(x)
                }
                (Some(_), Some(&y)) => {
                    ib += 1;
                    Some(y)
                }
                (Some(&x), None) => {
                    ia += 1;
                    Some(x)
                }
                (None, Some(&y)) => {
                    ib += 1;
                    Some(y)
                }
                (None, None) => None,
            }
        }
    })
    .filter_map(move |i| rehydrate_indexed_impl(db, index.all[i]))
}

/// `package`'s explicit impls that may implement `interface` for a target of
/// shape `head` (`None`: any), source blocks and exported rows alike. Also
/// yields the source blocks whose interface the index could not name without
/// lowering them: compare the header's.
pub(crate) fn package_impl_candidates_for_interface_and_head<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
    interface: &DeclName,
    head: Option<&ImplForHead>,
) -> impl Iterator<Item = ResolvedImplFacts<'db>> + 'db {
    let index = package_impl_index(db, package);
    let (a, b, c) = match head {
        Some(head) => (
            index
                .by_interface_and_head
                .get(&(interface.clone(), head.clone()))
                .map_or(&[][..], Vec::as_slice),
            index
                .by_interface_wildcards
                .get(interface)
                .map_or(&[][..], Vec::as_slice),
            index.unindexed_interfaces.as_slice(),
        ),
        None => (
            index
                .by_interface
                .get(interface)
                .map_or(&[][..], Vec::as_slice),
            index.unindexed_interfaces.as_slice(),
            &[][..],
        ),
    };
    merge_sorted_three(a, b, c).filter_map(move |i| rehydrate_indexed_impl(db, index.all[i]))
}

pub(crate) fn exported_impl_facts(row: &crate::package_interface::ExportedImpl) -> ImplHeader {
    let generic_params = row
        .generic_params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            let bounds = row
                .param_bounds
                .get(index)
                .into_iter()
                .flatten()
                .map(ClosedInterface::from_constraint)
                .collect();
            (param.clone(), bounds)
        })
        .collect();
    ImplHeader {
        interface: ClosedInterface::from_constraint(&row.interface),
        for_ty_pattern: ClosedTy::from_plain(&row.for_ty_pattern),
        generic_params,
        associated_types: row
            .associated_types
            .iter()
            .map(|(name, ty)| (name.clone(), ClosedTy::from_plain(ty)))
            .collect(),
    }
}

/// Every impl block implementing `interface_name`, drawn from the
/// packages the goal's qualified names point into plus the interface's
/// own package - SELECTION's candidate set (rustc's candidate assembly
/// for a goal that may still carry inference variables). The orphan
/// rule makes these roots complete, exactly as in `search_roots`. Source
/// blocks and the exported rows of a package served from its interface
/// alike: both come from [`package_impl_index`], as on the ground path.
pub(crate) fn impl_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    goal: &Ty,
    interface_name: &DeclName,
) -> Vec<&'db ImplHeader> {
    let lang = lang_roots(db);
    let mut roots: Vec<baml_base::SourceRoot> = vec![interface_name.root()];
    collect_packages(lang, goal, &mut roots);
    roots.sort();
    roots.dedup();
    roots
        .into_iter()
        .flat_map(|package| {
            package_impl_candidates_for_interface_and_head(db, package, interface_name, None)
        })
        .map(|facts| facts.header())
        // The index also yields the blocks whose interface it could not name.
        .filter(|header| header.interface.name == *interface_name)
        .collect()
}

/// Every impl block `viewer` can see, for the method PROBE's candidate
/// assembly: the receiver's interface is unknown there, so no name
/// filter applies - every visible package, the same walk the ground
/// registry (`impls_for_type`) does, over source blocks and exported rows
/// alike.
pub(crate) fn all_impl_headers(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
) -> Vec<&ImplHeader> {
    let mut out = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, viewer) {
        for &block in &package_impl_index(db, package).all {
            if let Some(facts) = rehydrate_indexed_impl(db, block) {
                out.push(facts.header());
            }
        }
    }
    out
}

/// Whether `name` is the stdlib's `baml.json.json`, never a user alias with
/// the same spelling.
pub(crate) fn is_json_alias(db: &dyn baml_compiler2_hir::Db, name: &DeclName) -> bool {
    lang_roots(db).is(baml_base::LangPackage::Baml, name.root())
        && name.namespace().iter().map(Name::as_str).eq(["json"])
        && name.name().as_str() == "json"
}

/// Whether `name` is `baml.ops.Compare` (the single conditionally tuple-derived
/// ordering interface; all 4 unconditional stdlib defaults — `ToString`,
/// `ToJson`, `FromJson`, `Equals` — are regular `default implements<T>` blocks
/// in `baml_std`).
pub fn is_compare_interface(db: &dyn baml_compiler2_hir::Db, name: &DeclName) -> bool {
    lang_roots(db).is(baml_base::LangPackage::Baml, name.root())
        && name.namespace().iter().map(Name::as_str).eq(["ops"])
        && name.name().as_str() == "Compare"
}

/// Reference to an interface's universal `default implements<T> I for T` block
/// (BEP-104), either in a source package or a mounted/exported package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefaultImplRef<'db> {
    Source(ImplLoc<'db>),
    External(DeclName),
}

// SAFETY: `DefaultImplRef` owns its data; `'db` appears only inside Salsa IDs (`ImplLoc`).
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for DefaultImplRef<'_> {}

impl<'db> DefaultImplRef<'db> {
    /// The function body implementing `method` in this `default implements`
    /// block, or `None` if this block inherits the interface's default body.
    pub fn provided_method(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        method: &Name,
    ) -> Option<crate::extern_loc::FunctionRef<'db>> {
        match self {
            Self::Source(block) => {
                let data = baml_compiler2_hir::item_data::impl_block_data(db, *block);
                data.methods
                    .iter()
                    .copied()
                    .find(|&f| baml_compiler2_hir::item_data::function_data(db, f).name == *method)
                    .map(baml_compiler2_hir::loc::DeclRef::Source)
            }
            Self::External(interface) => {
                crate::extern_loc::extern_default_impl_method(db, interface, method)
                    .map(baml_compiler2_hir::loc::DeclRef::External)
            }
        }
    }

    /// The function body to call for `method`: the `default implements`
    /// block's own provided body, else the interface's default method body.
    /// Frame is always `[Self]`.
    pub fn method_body(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        iface_tn: &DeclName,
        method: &Name,
    ) -> Option<crate::extern_loc::FunctionRef<'db>> {
        self.provided_method(db, method)
            .or_else(|| interface_default_body(db, iface_tn, method))
    }
}

/// Validates whether a source `default implements` block satisfies BEP-104's
/// header rules (owner-only, non-generic interface, single unconstrained `<T>`,
/// target `for T`, no abstract associated types). Returns `Some(iface_qtn)` iff valid.
pub(crate) fn valid_default_impl_interface(
    db: &dyn baml_compiler2_hir::Db,
    block: ImplLoc<'_>,
) -> Option<DeclName> {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    if !data.is_default || data.origin != baml_compiler2_ast::ImplOrigin::OutOfBody {
        return None;
    }
    let facts = impl_facts(db, block).resolved()?;
    let iface_qtn = facts.interface.name.clone();
    // Rule 1: Owner-only (orphan rule).
    if iface_qtn.root() != block.file(db).source_root(db) {
        return None;
    }
    // Rule 3: Non-generic interface, single unconstrained `<T>`, target `for T`.
    if !facts.interface.generics.is_empty() || !facts.interface.associated_types.is_empty() {
        return None;
    }
    if facts.generic_params.len() != 1 || !facts.generic_params[0].1.is_empty() {
        return None;
    }
    let param = &facts.generic_params[0].0;
    if !matches!(facts.for_ty_pattern.kind(), InferTy::TypeVar(p) if p == param) {
        return None;
    }
    // Rule 5: No associated types, no fields, and not `in_class_only` on `I` in v1.
    if let Some(baml_compiler2_hir::contributions::Definition::Interface(iface_loc)) =
        crate::facts::definition_of(db, &iface_qtn)
    {
        let iface_data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
        if !iface_data.associated_types.is_empty()
            || !iface_data.fields.is_empty()
            || iface_data.in_class_only
        {
            return None;
        }
    }
    Some(iface_qtn)
}

/// Per-package Salsa-tracked table of valid `default implements<T> I for T`
/// declarations owned by that package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageDefaultImpls<'db>(pub Vec<(DeclName, DefaultImplRef<'db>)>);

owned_salsa_value!(PackageDefaultImpls);

/// All valid `default implements<T> I for T` blocks owned by `package`, in
/// deterministic order (keep-first if duplicate; coherence diagnoses duplicates).
#[salsa::tracked(returns(ref))]
pub fn package_default_impls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> PackageDefaultImpls<'db> {
    let mut out: Vec<(DeclName, DefaultImplRef<'db>)> = Vec::new();
    if baml_compiler2_hir::package::is_served_from_interface(db, package) {
        if let Some(interface) = crate::package_interface::mounted_interface(db, package) {
            for ns_types in interface.types.values() {
                for exported in ns_types.values() {
                    if let crate::package_interface::ExportedType::Interface {
                        qtn,
                        default_impl: Some(_),
                        ..
                    } = exported
                        && !out.iter().any(|(seen, _)| seen == qtn)
                    {
                        out.push((qtn.clone(), DefaultImplRef::External(qtn.clone())));
                    }
                }
            }
        }
        return PackageDefaultImpls(out);
    }
    for &block in source_impl_locs(db, package) {
        let Some(iface_qtn) = valid_default_impl_interface(db, block) else {
            continue;
        };
        if !out.iter().any(|(seen, _)| *seen == iface_qtn) {
            out.push((iface_qtn, DefaultImplRef::Source(block)));
        }
    }
    PackageDefaultImpls(out)
}

/// The universal `default implements<T> I for T` for `interface`, if its owning
/// package defines one (BEP-104). O(1) lookup restricted to `interface.root()`.
pub fn interface_default_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
) -> Option<DefaultImplRef<'db>> {
    package_default_impls(db, interface.root())
        .0
        .iter()
        .find(|(qtn, _)| qtn == interface)
        .map(|(_, r)| r.clone())
}

/// Packages whose `default implements` are directly visible to `viewer`
/// (BEP-104 Rule 4): `viewer` itself, its direct `[dependencies]`, and `baml`.
/// Never transitive dependencies or sibling packages.
pub(crate) fn direct_default_impl_packages(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
) -> Vec<baml_base::SourceRoot> {
    let mut pkgs = vec![viewer];
    for dep in viewer.dependencies(db) {
        if !pkgs.contains(&dep.root) {
            pkgs.push(dep.root);
        }
    }
    if let Some(baml_root) = lang_roots(db).get(baml_base::LangPackage::Baml)
        && !pkgs.contains(&baml_root)
    {
        pkgs.push(baml_root);
    }
    pkgs
}

/// All unconditional `default implements` interfaces directly visible to `viewer`
/// (BEP-104 Rule 4), uniformly discovering `baml` (`ToString`, `ToJson`,
/// `FromJson`, `Equals`), `viewer`, and `viewer`'s direct `[dependencies]` with
/// zero special cases.
pub fn direct_default_impl_roots(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
) -> Vec<InferInterface> {
    let mut roots = Vec::new();
    for pkg in direct_default_impl_packages(db, viewer) {
        for (qtn, _) in &package_default_impls(db, pkg).0 {
            let iface = InferInterface::new(qtn.clone(), Box::new([]), Box::new([]));
            if !roots.contains(&iface) {
                roots.push(iface);
            }
        }
    }
    roots
}

/// Every default-impl interface root directly visible to `viewer`, plus the
/// conditional tuple `Compare` root.
pub(crate) fn visible_default_interface_candidates(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
) -> Vec<InferInterface> {
    let mut roots = direct_default_impl_roots(db, viewer);
    if let Some(compare) = compare_interface_root(db)
        && !roots.contains(&compare)
    {
        roots.push(compare);
    }
    roots
}

/// Whether `receiver` implements a root from [`visible_default_interface_candidates`].
pub(crate) fn default_root_applies(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    receiver: &Ty,
    interface: &InferInterface,
) -> bool {
    if is_compare_interface(db, &interface.name) {
        derived_tuple_compare(db, facts, receiver, interface) == Some(true)
    } else {
        true
    }
}

/// All default-impl interface roots applicable to `receiver` and directly
/// visible to `viewer`.
pub(crate) fn applicable_default_interface_roots(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'_>,
    receiver: &Ty,
) -> Vec<InferInterface> {
    visible_default_interface_candidates(db, viewer)
        .into_iter()
        .filter(|interface| default_root_applies(db, facts, receiver, interface))
        .collect()
}

/// Whether every admissible type unconditionally implements `interface` via
/// a `default implements<T> I for T` block (BEP-104).
pub fn has_unconditional_default(
    db: &dyn baml_compiler2_hir::Db,
    interface: &InferInterface,
) -> bool {
    interface.generics.is_empty()
        && interface.associated_types.is_empty()
        && interface_default_impl(db, &interface.name).is_some()
}

pub(crate) fn compare_interface_root(db: &dyn baml_compiler2_hir::Db) -> Option<InferInterface> {
    let root = lang_roots(db).get(baml_base::LangPackage::Baml)?;
    Some(InferInterface::new(
        DeclName::in_root(root, vec![Name::new("ops")], Name::new("Compare")),
        Box::new([]),
        Box::new([]),
    ))
}

/// The interface implemented by an explicit impl block (source or mounted).
pub(crate) fn impl_ref_interface(
    db: &dyn baml_compiler2_hir::Db,
    block: crate::extern_loc::ImplRef<'_>,
) -> Option<InferInterface> {
    match block {
        baml_compiler2_hir::loc::DeclRef::Source(loc) => impl_facts(db, loc)
            .resolved()
            .map(|f| f.interface.as_reference().clone()),
        baml_compiler2_hir::loc::DeclRef::External(ext) => {
            Some(extern_impl_facts(db, ext).interface.as_reference().clone())
        }
    }
}

pub(crate) fn tuple_compare_verdict(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    ty: &Ty,
    interface: &InferInterface,
) -> Option<bool> {
    if !interface.generics.is_empty() || !interface.associated_types.is_empty() {
        return None;
    }
    if !is_compare_interface(db, &interface.name) {
        return None;
    }
    derived_tuple_compare(db, facts, ty, interface)
}

pub(crate) fn derived_tuple_compare(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    ty: &Ty,
    compare: &InferInterface,
) -> Option<bool> {
    fn slot(
        db: &dyn baml_compiler2_hir::Db,
        facts: &crate::facts::Facts<'_>,
        ty: &Ty,
        compare: &InferInterface,
        depth: u32,
    ) -> bool {
        use baml_type::normalize::TypeContext as _;
        if ty.has_infer() || ty.has_error() {
            return false;
        }
        let eq = AliasOnlyFacts::new(db);
        let ty = expand_alias_head(ty, &eq);
        let proves = |bound: &baml_type::Interface| {
            let bound = InferInterface::from_constraint(bound);
            head_matches(&bound, compare, &eq)
                || interface_requires(db, &bound, compare, &ty, REQUIRES_CLOSURE_FUEL)
        };
        match ty.kind() {
            InferTy::Tuple(slots) => {
                depth > 0
                    && slots
                        .iter()
                        .all(|inner| slot(db, facts, inner, compare, depth - 1))
            }
            InferTy::TypeVar(param) => facts.type_var_bound(param).iter().any(proves),
            InferTy::AssociatedTypeProjection {
                interface, member, ..
            } => baml_type::Interface::try_from(interface).is_ok_and(|interface| {
                facts
                    .associated_type_bound(&interface, member.clone())
                    .iter()
                    .any(proves)
            }),
            _ => resolve_impl(db, &ty, compare).is_some(),
        }
    }
    if ty.has_infer() || ty.has_error() {
        return None;
    }
    if !is_compare_interface(db, &compare.name) {
        return None;
    }
    let ty = expand_alias_head(ty, &AliasOnlyFacts::new(db));
    matches!(ty.kind(), InferTy::Tuple(_))
        .then(|| slot(db, facts, &ty, compare, BLANKET_IMPL_BOUND_DEPTH))
}

/// Whether `concrete` implements `interface`. Searches the root packages
/// derivable from qualified names on both sides, including orphan-legal
/// placements like `implement dep.I for LocalEnum`.
pub fn implements_interface(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> bool {
    resolve_implementation(db, concrete, interface).is_some()
}

/// An implementation witness: an explicit `implements` block, an interface's
/// `default implements<T> I for T` (BEP-104), or conditional tuple `Compare`.
pub enum ResolvedImplementation<'db> {
    Explicit(ResolvedImpl<'db>),
    DefaultImpl(DefaultImplRef<'db>),
    DerivedTupleCompare,
}

/// Select explicit implementations before `default implements` or conditional
/// tuple `Compare`. A symbolic witness proves membership, not that runtime
/// overrides can be bypassed.
pub fn resolve_implementation<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> Option<ResolvedImplementation<'db>> {
    match resolve_impl_checked(db, concrete, interface) {
        ImplResolution::Resolved(implementation) => {
            return Some(ResolvedImplementation::Explicit(implementation));
        }
        ImplResolution::Exhausted => return None,
        ImplResolution::NotFound => {}
    }
    if concrete.has_infer()
        || concrete.has_error()
        || !interface.generics.is_empty()
        || !interface.associated_types.is_empty()
    {
        return None;
    }
    if let Some(default_impl) = interface_default_impl(db, &interface.name) {
        return Some(ResolvedImplementation::DefaultImpl(default_impl));
    }
    if is_compare_interface(db, &interface.name)
        && tuple_compare_verdict(
            db,
            &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
            concrete,
            interface,
        ) == Some(true)
    {
        return Some(ResolvedImplementation::DerivedTupleCompare);
    }
    None
}

/// Three-valued impl resolution outcome distinguishing a proved absence of any
/// matching impl from alias-expansion exhaustion (cycle or depth limit).
#[derive(Clone, PartialEq)]
pub(crate) enum ImplResolution<'db> {
    Resolved(ResolvedImpl<'db>),
    NotFound,
    Exhausted,
}

/// Three-valued [`resolve_impl`] distinguishing proved non-existence from
/// alias-expansion exhaustion.
pub(crate) fn resolve_impl_checked<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> ImplResolution<'db> {
    // RIGID vars (skolems) are legal in goals: rustc proves
    // `Arr<T>: Iter<T>` inside a generic body by matching impls with
    // the placeholder as an opaque constant, and `match_pattern` binds
    // only impl-frame params - a rigid var unifies with itself or an
    // impl var, never with ground structure. Only unresolved inference
    // vars and error sentinels stay out.
    let admissible = |ty: &Ty| !ty.has_infer() && !ty.has_error();
    if !admissible(concrete)
        || !interface.generics.iter().all(admissible)
        || !interface
            .associated_types
            .iter()
            .all(|(_, ty)| admissible(ty))
    {
        return ImplResolution::NotFound;
    }
    let Some(concrete) =
        expand_alias_head_checked(concrete, &AliasOnlyFacts::new(db), &mut { MAX_ALIAS_STEPS })
    else {
        return ImplResolution::Exhausted;
    };
    // A literal-typed value implements what its base primitive does
    // (the receiver-class rule applied to impl goals): `1` proves
    // `GrptChild<int>` through `implements GrptChild<int> for int`. An enum
    // variant implements what its enum does.
    if let Some(widened) = concrete.literal_base() {
        return resolve_impl_checked(db, &widened, interface);
    }
    resolve_within_depth(
        db,
        &concrete,
        interface,
        BLANKET_IMPL_BOUND_DEPTH,
        &mut Vec::new(),
    )
}

/// The unique explicit impl by which realized `concrete` implements realized
/// `interface`, with bindings.
pub fn resolve_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> Option<ResolvedImpl<'db>> {
    match resolve_impl_checked(db, concrete, interface) {
        ImplResolution::Resolved(resolved) => Some(resolved),
        ImplResolution::NotFound | ImplResolution::Exhausted => None,
    }
}

const MAX_ALIAS_EXPAND_DEPTH: usize = 64;

/// Unfold alias heads at the current structural position, returning `None` on
/// cycle or step-budget exhaustion.
///
/// Tracks instantiated alias types in `head_active` for this head chain only
/// (fresh at every structural descent), catching exact cycles immediately while
/// allowing finite nested applications of the same alias (`Id<Id<T>>`), while
/// `steps` bounds total expansions across the whole match (stopping growing and
/// guarded cycles like `Bad<T> = Bad<T[]>` and `Loop<T> = Loop<T>[]`).
fn expand_alias_head_checked(ty: &Ty, aliases: &impl TypeContext, steps: &mut usize) -> Option<Ty> {
    let mut head = ty.clone();
    let mut head_active: Vec<Ty> = Vec::new();
    loop {
        match head.kind() {
            InferTy::TypeAlias(name) => {
                let Some(expanded) = aliases.alias_def(name) else {
                    break;
                };
                if head_active.contains(&head) || *steps == 0 {
                    return None;
                }
                *steps -= 1;
                let next = Ty::from_plain(&expanded);
                head_active.push(std::mem::replace(&mut head, next));
            }
            InferTy::GenericTypeAlias(name, args) => {
                let Some((params, body)) = aliases.generic_alias_template(name) else {
                    break;
                };
                if params.len() != args.len() {
                    break;
                }
                if head_active.contains(&head) || *steps == 0 {
                    return None;
                }
                *steps -= 1;
                let bindings: FxHashMap<ParamTy, Ty> =
                    params.into_iter().zip(args.iter().cloned()).collect();
                let next = Ty::from_plain(&body).substitute_bindings(&bindings);
                head_active.push(std::mem::replace(&mut head, next));
            }
            _ => break,
        }
    }
    Some(head)
}

/// `ty` with its alias head unfolded to the type it denotes. An alias is a
/// spelling device, so an impl goal is decided for what the alias names;
/// the nested ones unfold where a pattern needs them (`match_pattern`
/// itself, and [`unfold_aliases_against`] ahead of selection's unifier).
pub(crate) fn expand_alias_head(ty: &Ty, aliases: &impl TypeContext) -> Ty {
    let mut steps = MAX_ALIAS_STEPS;
    expand_alias_head_checked(ty, aliases, &mut steps).unwrap_or_else(|| ty.clone())
}

/// `target` with an alias unfolded wherever `pattern` has structure at the
/// same position, so selection's header unification, which knows no
/// aliases, meets the type the alias denotes (the ground road's
/// `match_pattern` unfolds as it descends). A position under a pattern
/// variable keeps its spelling: the variable binds it as written, and a
/// goal over the binding unfolds for itself.
///
/// Unfolding never changes what a type denotes, so a position unfolded
/// needlessly costs nothing; one left folded fails a match that holds. The
/// walk terminates because each step either consumes alias-expansion budget
/// or descends strictly into a child of the finite AST.
pub(crate) fn unfold_aliases_against(pattern: &Ty, target: &Ty, aliases: &impl TypeContext) -> Ty {
    fn go(pattern: &Ty, target: &Ty, aliases: &impl TypeContext, steps: &mut usize) -> Ty {
        let Some(pattern) = expand_alias_head_checked(pattern, aliases, steps) else {
            return target.clone();
        };
        if matches!(
            pattern.kind(),
            InferTy::TypeVar(..) | InferTy::InferVar { .. }
        ) {
            return target.clone();
        }
        let Some(target) = expand_alias_head_checked(target, aliases, steps) else {
            return target.clone();
        };
        let mut pattern_children = Vec::new();
        baml_type::interned::for_each_child(pattern.kind(), |child| {
            pattern_children.push(child.clone());
        });
        let mut target_arity = 0;
        baml_type::interned::for_each_child(target.kind(), |_| target_arity += 1);
        if pattern_children.is_empty()
            || target_arity != pattern_children.len()
            || std::mem::discriminant(pattern.kind()) != std::mem::discriminant(target.kind())
        {
            return target;
        }
        let mut pattern_children = pattern_children.iter();
        Ty::intern(target.kind().map_children(|child| {
            let pattern = pattern_children
                .next()
                .unwrap_or_else(|| unreachable!("the target was counted to the pattern's arity"));
            go(pattern, child, aliases, steps)
        }))
    }
    go(pattern, target, aliases, &mut { MAX_ALIAS_STEPS })
}

fn is_realized(ty: &Ty) -> bool {
    !ty.has_infer() && !ty.has_typevar() && !ty.has_error()
}

fn resolve_within_depth<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
    depth: u32,
    in_progress: &mut Vec<(Ty, InferInterface)>,
) -> ImplResolution<'db> {
    // CYCLE DETECTION (rustc's obligation-stack shape): a goal already
    // being resolved on this path has no finite proof - inductive
    // failure, immediately. The depth budget stays as the backstop for
    // GROWING chains (`Wrap<Wrap<...>>` bounds that never repeat a
    // goal), exactly the split rustc makes between cycle detection and
    // `recursion_limit`.
    let eq = AliasOnlyFacts::memoized(db);
    // A bound discharged below binds an impl variable to whatever the
    // subject spelled there, an alias included.
    let Some(concrete) = expand_alias_head_checked(concrete, &eq, &mut { MAX_ALIAS_STEPS }) else {
        return ImplResolution::Exhausted;
    };
    if in_progress
        .iter()
        .any(|(ty, target)| ty == &concrete && target == interface)
    {
        return ImplResolution::NotFound;
    }
    // Every selection path, including nested blanket-bound discharge, must
    // apply compiler-derived membership before consulting the blanket rule.
    if !derived_impl_allows(db, &concrete, &interface.name) {
        return ImplResolution::NotFound;
    }
    in_progress.push((concrete.clone(), interface.clone()));
    let mut resolved = None;
    let mut saw_exhausted = false;
    let concrete_head = ImplForHead::of(&concrete);
    'search: for package in search_roots(db, &concrete, interface) {
        for facts in package_impl_candidates_for_interface_and_head(
            db,
            package,
            &interface.name,
            concrete_head.as_ref(),
        ) {
            let bindings = match match_impl_head(db, &facts, &concrete, interface, &eq) {
                HeadMatch::Matched(bindings) => bindings,
                HeadMatch::Mismatch => continue,
                HeadMatch::Exhausted => {
                    saw_exhausted = true;
                    continue;
                }
            };
            match bounds_hold(db, &facts, &bindings, depth, in_progress) {
                BoundCheck::Holds => {
                    resolved = Some(ResolvedImpl { facts, bindings });
                    break 'search;
                }
                BoundCheck::Failed => continue,
                BoundCheck::Exhausted => {
                    saw_exhausted = true;
                    continue;
                }
            }
        }
    }
    in_progress.pop();
    match resolved {
        Some(resolved) => ImplResolution::Resolved(resolved),
        None if saw_exhausted => ImplResolution::Exhausted,
        None => ImplResolution::NotFound,
    }
}

/// Every package a qualified name on either side points into - the
/// orphan rule guarantees the impl lives in one of them.
fn search_roots(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> Vec<baml_base::SourceRoot> {
    let lang = lang_roots(db);
    let mut roots: Vec<baml_base::SourceRoot> = vec![interface.name.root()];
    collect_packages(lang, concrete, &mut roots);
    for arg in &interface.generics {
        collect_packages(lang, arg, &mut roots);
    }
    roots.sort();
    roots.dedup();
    roots
}

fn collect_packages(lang: baml_base::LangRoots, ty: &Ty, out: &mut Vec<baml_base::SourceRoot>) {
    match ty.kind() {
        InferTy::Class(qtn, ..)
        | InferTy::Interface(qtn, ..)
        | InferTy::Enum(qtn)
        | InferTy::EnumVariant(qtn, ..)
        | InferTy::FreshEnumVariant(qtn, ..)
        | InferTy::TypeAlias(qtn)
        | InferTy::GenericTypeAlias(qtn, ..) => out.push(qtn.root()),
        _ => {}
    }
    // Primitives and structural types live in the stdlib package.
    if matches!(
        ty.kind(),
        InferTy::Int
            | InferTy::Bigint
            | InferTy::Float
            | InferTy::String
            | InferTy::Bool
            | InferTy::Null
            | InferTy::Uint8Array
            | InferTy::List(..)
            | InferTy::Map { .. }
            | InferTy::Future(..)
            | InferTy::Literal(..)
    ) {
        if let Some(baml) = lang.get(baml_base::LangPackage::Baml) {
            out.push(baml);
        }
    }
    let mut children = Vec::new();
    baml_type::interned::for_each_child(ty.kind(), |child| children.push(child.clone()));
    for child in children {
        collect_packages(lang, &child, out);
    }
}

/// Outcome of matching one impl header against a concrete receiver and interface.
enum HeadMatch {
    Matched(FxHashMap<ParamTy, Ty>),
    Mismatch,
    Exhausted,
}

/// Structural head match: exact interface, joint unification of the
/// for-target and every interface arg against ONE shared binding set,
/// then the associated-pin gate. Declared bounds are NOT checked here.
fn match_impl_head(
    db: &dyn baml_compiler2_hir::Db,
    facts: &ResolvedImplFacts<'_>,
    concrete: &Ty,
    interface: &InferInterface,
    eq: &AliasOnlyFacts<'_>,
) -> HeadMatch {
    if facts.interface.name != interface.name
        || facts.interface.generics.len() != interface.generics.len()
    {
        return HeadMatch::Mismatch;
    }
    let Some(pattern) =
        expand_alias_head_checked(&facts.for_ty_pattern, eq, &mut { MAX_ALIAS_STEPS })
    else {
        return HeadMatch::Exhausted;
    };
    // Bare-blanket guard: `implement<T> I for T` applies only to
    // concrete receivers - never existentials, unions, or vars.
    if let InferTy::TypeVar(param) = pattern.kind()
        && facts.generic_params.iter().any(|(p, _)| p == param)
        && !is_concrete_receiver(concrete)
    {
        return HeadMatch::Mismatch;
    }
    let bindings = match match_impl_subject(db, facts, &pattern, concrete, &interface.generics, eq)
    {
        HeadMatch::Matched(bindings) => bindings,
        unmatched => return unmatched,
    };
    // An impl generic that was dropped during alias expansion (e.g. a phantom
    // generic alias param) leaves a frame slot undetermined and cannot match.
    if facts
        .generic_params
        .iter()
        .any(|(param, _)| !bindings.contains_key(param))
    {
        return HeadMatch::Mismatch;
    }
    // Every pin the REQUEST carries must equal what this impl realizes
    // for that member: the impl's binding substituted through the match,
    // else the interface DEFAULT realized at this impl (rustc's
    // `leaf_def`). A member the interface neither binds nor defaults
    // fails closed - the request pins something this impl cannot supply.
    for (name, requested) in &interface.associated_types {
        let supplied = match facts
            .associated_types
            .iter()
            .find(|(declared_name, _)| declared_name == name)
        {
            Some((_, declared)) => Some(declared.as_ty().substitute_bindings(&bindings)),
            None => {
                let implemented = facts
                    .interface
                    .as_reference()
                    .substitute_bindings(&bindings);
                realized_assoc_default(db, &implemented, concrete, name)
            }
        };
        match supplied {
            Some(supplied) => {
                // Normalize-then-compare (the confirmation road's
                // discipline): the impl's binding may be a projection
                // over the now-bound params (`type Output = T.Item`)
                // that only meets `Output = string` by VALUE.
                let supplied = reduce_ground_projections(db, &supplied, 8);
                let requested = reduce_ground_projections(db, requested, 8);
                if !eq_admitted(&supplied, &requested, eq) {
                    return HeadMatch::Mismatch;
                }
            }
            _ => return HeadMatch::Mismatch,
        }
    }
    HeadMatch::Matched(bindings)
}

/// Unify an impl's for-target (its head already expanded, as `pattern`) and
/// interface args against ONE binding set. `args` past the impl's own arity
/// are ignored; the caller decides whether arity matters.
fn match_impl_subject(
    db: &dyn baml_compiler2_hir::Db,
    facts: &ResolvedImplFacts<'_>,
    pattern: &Ty,
    concrete: &Ty,
    args: &[Ty],
    eq: &AliasOnlyFacts<'_>,
) -> HeadMatch {
    let params: Vec<ParamTy> = facts
        .generic_params
        .iter()
        .map(|(param, _)| param.clone())
        .collect();
    let mut bindings = FxHashMap::default();
    match match_pattern(pattern, concrete, &params, &mut bindings, eq) {
        PatternMatch::Matched => {}
        PatternMatch::Mismatch => return HeadMatch::Mismatch,
        PatternMatch::Exhausted => return HeadMatch::Exhausted,
    }
    for (pattern, target) in facts.interface.generics.iter().zip(args) {
        let pattern = reduce_ground_projections(db, pattern, 8);
        let target = reduce_ground_projections(db, target, 8);
        match match_pattern(&pattern, &target, &params, &mut bindings, eq) {
            PatternMatch::Matched => {}
            PatternMatch::Mismatch => return HeadMatch::Mismatch,
            PatternMatch::Exhausted => return HeadMatch::Exhausted,
        }
    }
    HeadMatch::Matched(bindings)
}

/// The first declared bound of a matched impl that `facts`' parameter
/// environment refutes, as `(bound, actual)`.
///
/// Unlike [`bounds_hold`], a bound on a rigid type variable is judged here:
/// this caller IS the one that owes the proof. A bound that still names a type
/// variable in its own arguments is not decided.
fn refuted_bound(
    header: &ImplHeader,
    bindings: &FxHashMap<ParamTy, Ty>,
    facts: &crate::facts::Facts<'_>,
) -> Option<(baml_type::Ty, baml_type::Ty)> {
    header.generic_params.iter().find_map(|(param, bounds)| {
        let actual = ClosedTy::try_from(bindings.get(param)?).ok()?.to_plain();
        bounds.iter().find_map(|bound| {
            let bound = bound.as_reference().substitute_bindings(bindings);
            let bound = baml_type::Interface::try_from(&bound).ok()?;
            if bound.tys().any(baml_type_runtime::contains_typevar) {
                return None;
            }
            let bound = bound.to_ty();
            (!baml_type::normalize::is_subtype(&actual, &bound, facts))
                .then(|| (bound, actual.clone()))
        })
    })
}

/// Whether EVERY instantiation of `concrete` implements `interface`, where the
/// type variables of both are the ones `facts`' parameter environment bounds.
///
/// [`implements_interface`] leaves a bound on a rigid type variable to its
/// caller; this is the entry for a caller with nobody to pass it on to, so
/// `implement<T extends Marker> Show for Box<T>` does not make `Box<T>` a
/// `Show` for an unbounded `T`.
pub(crate) fn implements_interface_in_env(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    concrete: &baml_type::Ty,
    interface: &baml_type::Interface,
) -> bool {
    let goal = InferInterface::from_constraint(interface);
    // Memberships with no impl block to find; the normalizer proves them under
    // the caller's environment.
    if interface
        .name
        .is_lang_root_type(lang_roots(db), baml_base::LangPackage::Reflect, "AnyClass")
        || is_compare_interface(db, &interface.name)
        || has_unconditional_default(db, &goal)
    {
        return baml_type::normalize::is_subtype(concrete, &interface.to_ty(), facts);
    }
    let Some(subject) = try_interned_ty(concrete) else {
        return false;
    };
    if baml_type::RealizedTy::try_from(concrete).is_ok()
        && interface
            .tys()
            .all(|ty| baml_type::RealizedTy::try_from(ty).is_ok())
    {
        return implements_interface(db, &subject, &goal);
    }
    let eq = AliasOnlyFacts::memoized(db);
    let Some(subject) = expand_alias_head_checked(&subject, &eq, &mut { MAX_ALIAS_STEPS }) else {
        return false;
    };
    let head = ImplForHead::of(&subject);
    search_roots(db, &subject, &goal)
        .into_iter()
        .any(|package| {
            package_impl_candidates_for_interface_and_head(
                db,
                package,
                &interface.name,
                head.as_ref(),
            )
            .any(|candidate| {
                match match_impl_head(db, &candidate, &subject, &goal, &eq) {
                    HeadMatch::Matched(bindings) => {
                        refuted_bound(&candidate, &bindings, facts).is_none()
                    }
                    HeadMatch::Mismatch | HeadMatch::Exhausted => false,
                }
            })
        })
}

/// When `concrete` ALMOST implements `requested` — an impl's subject matches
/// but one of its bounds fails — that bound. Diagnostic wording only.
///
/// Looser than selection on purpose: the pins and the bare-blanket guard are
/// not consulted, since a near miss is what is being explained.
pub(crate) fn first_failing_impl_bound(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'_>,
    concrete: &Ty,
    requested: &InferInterface,
) -> Option<baml_type::Ty> {
    let eq = AliasOnlyFacts::memoized(db);
    baml_compiler2_hir::package::visible_packages(db, viewer)
        .iter()
        .flat_map(|&package| {
            package_impl_candidates_for_interface_and_head(db, package, &requested.name, None)
        })
        // The index also yields the blocks whose interface it could not name.
        .filter(|candidate| candidate.interface.name == requested.name)
        .find_map(|candidate| {
            let args = if candidate.interface.generics.len() == requested.generics.len() {
                &requested.generics[..]
            } else {
                &[]
            };
            let HeadMatch::Matched(bindings) = match_impl_subject(
                db,
                &candidate,
                &candidate.for_ty_pattern,
                concrete,
                args,
                &eq,
            ) else {
                return None;
            };
            refuted_bound(&candidate, &bindings, facts).map(|(bound, _actual)| bound)
        })
}

/// The one-directional pattern matcher (TIR's `match_ty_patterns`,
/// re-authored interned): impl params bind, ground positions compare via
/// the fact-poor equality, structural heads decompose. Includes the two
/// widenings real stdlib impls rely on: a literal target matches its
/// base-primitive pattern, and an enum-variant target matches its enum's
/// pattern.
/// Fuel-bounded projection reduction over GROUND types for the registry
/// matcher - rustc's associated-type normalization during winnowing,
/// recursion-limited: a requested pin `Output = string` must meet an
/// impl's `type Output = T.Item` by VALUE once the match binds `T`, and
/// the alias-only equivalence cannot project. Var-carrying input returns
/// unchanged (the oracle's plain conversion erases inference vars).
/// [`reduce_ground_projections`]'s PLAIN entry for the export layer:
/// plain (closed) input interns on the way in, and the reduced ground
/// result exits through the closed boundary.
pub(crate) fn reduce_ground_projections_plain(
    db: &dyn baml_compiler2_hir::Db,
    ty: &baml_type::Ty,
    fuel: u32,
) -> baml_type::Ty {
    baml_type::interned::ClosedTy::try_from(&reduce_ground_projections(db, &interned_ty(ty), fuel))
        .unwrap_or_else(|_| unreachable!("ground reduction of a closed type is closed"))
        .to_plain()
}

pub(crate) fn reduce_ground_projections(db: &dyn baml_compiler2_hir::Db, ty: &Ty, fuel: u32) -> Ty {
    if ty.has_infer() {
        return ty.clone();
    }
    reduce_closed_projections(
        &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
        ty,
        fuel,
    )
}

fn ty_contains_alias(ty: &Ty) -> bool {
    if matches!(
        ty.kind(),
        InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
    ) {
        return true;
    }
    let mut found = false;
    baml_type::interned::for_each_child(ty.kind(), |child| {
        if !found && ty_contains_alias(child) {
            found = true;
        }
    });
    found
}

/// Whether `body` (for alias `root`) contains or transitively reaches an
/// [`baml_type::Ty::AssociatedTypeProjection`] without substituting arguments.
fn alias_body_may_contain_projection(
    facts: &crate::facts::Facts<'_>,
    root: &DeclName,
    body: &baml_type::Ty,
) -> bool {
    fn walk(
        facts: &crate::facts::Facts<'_>,
        ty: &baml_type::Ty,
        visited: &mut Vec<DeclName>,
    ) -> bool {
        match ty {
            baml_type::Ty::AssociatedTypeProjection { .. } => true,
            baml_type::Ty::TypeAlias(name) => {
                !visited.contains(name) && {
                    visited.push(name.clone());
                    facts
                        .alias_def(name)
                        .is_some_and(|b| walk(facts, &b, visited))
                }
            }
            baml_type::Ty::GenericTypeAlias(name, args) => {
                args.iter().any(|a| walk(facts, a, visited))
                    || (!visited.contains(name) && {
                        visited.push(name.clone());
                        facts
                            .generic_alias_template(name)
                            .is_some_and(|(_, b)| walk(facts, &b, visited))
                    })
            }
            baml_type::Ty::List(inner) => walk(facts, inner, visited),
            baml_type::Ty::Map { key, value } | baml_type::Ty::Future(key, value) => {
                walk(facts, key, visited) || walk(facts, value, visited)
            }
            baml_type::Ty::Class(_, xs) | baml_type::Ty::Union(xs) | baml_type::Ty::Tuple(xs) => {
                xs.iter().any(|x| walk(facts, x, visited))
            }
            baml_type::Ty::Interface(_, xs, assoc) => {
                xs.iter().any(|x| walk(facts, x, visited))
                    || assoc.iter().any(|(_, t)| walk(facts, t, visited))
            }
            baml_type::Ty::Function {
                params,
                ret,
                throws,
            } => {
                params.iter().any(|p| walk(facts, &p.ty, visited))
                    || walk(facts, ret, visited)
                    || walk(facts, throws, visited)
            }
            _ => false,
        }
    }
    walk(facts, body, &mut vec![root.clone()])
}

/// [`reduce_ground_projections`] against the caller's facts, node by node:
/// each projection with no inference variable of its own reduces, whatever
/// the rest of the type carries — including projections revealed by expanding
/// a `TypeAlias` or `GenericTypeAlias` whose template mentions a projection.
/// An alias expansion is committed only when reducing it actually simplifies a
/// projection, so non-projection aliases and unreduced/var-carrying aliases
/// stay in their written spelling.
pub(crate) fn reduce_closed_projections(facts: &crate::facts::Facts<'_>, ty: &Ty, fuel: u32) -> Ty {
    reduce_closed_projections_inner(facts, ty, fuel, MAX_ALIAS_EXPAND_DEPTH, &mut Vec::new()).0
}

fn reduce_closed_projections_inner(
    facts: &crate::facts::Facts<'_>,
    ty: &Ty,
    fuel: u32,
    alias_budget: usize,
    active_aliases: &mut Vec<DeclName>,
) -> (Ty, bool) {
    if fuel == 0 || (!ty.has_projection() && !ty_contains_alias(ty)) {
        return (ty.clone(), false);
    }
    let mut children_changed = false;
    let mapped = ty.kind().map_children(|child| {
        let (reduced, changed) =
            reduce_closed_projections_inner(facts, child, fuel, alias_budget, active_aliases);
        children_changed |= changed;
        reduced
    });
    let rebuilt = if children_changed {
        Ty::intern(mapped)
    } else {
        ty.clone()
    };
    let expanded_alias = match rebuilt.kind() {
        InferTy::TypeAlias(name) if alias_budget > 0 && !active_aliases.contains(name) => facts
            .alias_def(name)
            .filter(|body| alias_body_may_contain_projection(facts, name, body))
            .map(|body| (name, Ty::from_plain(&body))),
        InferTy::GenericTypeAlias(name, args)
            if alias_budget > 0 && !active_aliases.contains(name) =>
        {
            facts
                .generic_alias_template(name)
                .filter(|(params, body)| {
                    params.len() == args.len()
                        && alias_body_may_contain_projection(facts, name, body)
                })
                .map(|(params, body)| {
                    let bindings: FxHashMap<ParamTy, Ty> =
                        params.into_iter().zip(args.iter().cloned()).collect();
                    (name, Ty::from_plain(&body).substitute_bindings(&bindings))
                })
        }
        _ => None,
    };
    if let Some((name, expanded)) = expanded_alias {
        active_aliases.push(name.clone());
        let (reduced, expanded_changed) = reduce_closed_projections_inner(
            facts,
            &expanded,
            fuel,
            alias_budget - 1,
            active_aliases,
        );
        active_aliases.pop();
        return if expanded_changed {
            (reduced, true)
        } else {
            (rebuilt, children_changed)
        };
    }
    if !rebuilt.has_infer()
        && let InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } = rebuilt.kind()
    {
        let closed = |ty: &Ty| -> baml_type::Ty {
            baml_type::interned::ClosedTy::try_from(ty)
                .unwrap_or_else(|_| unreachable!("gated ground: no inference variables"))
                .to_plain()
        };
        let plain_base = closed(base);
        let plain_interface = baml_type::Interface::new(
            interface.name.clone(),
            interface.generics.iter().map(&closed).collect(),
            interface
                .associated_types
                .iter()
                .map(|(name, pin)| (name.clone(), closed(pin)))
                .collect(),
        );
        if let baml_type::normalize::ProjectionStep::Reduced(step) =
            baml_type::normalize::TypeContext::project(
                facts,
                &plain_base,
                &plain_interface,
                member,
                fuel,
            )
        {
            // A fresh active-alias stack after a projection step allows a
            // projection that reduces to another application of the same
            // generic alias (`ItemOf<NextSource>`) to keep reducing; `fuel - 1`
            // bounds the chain.
            let (further, _) = reduce_closed_projections_inner(
                facts,
                &Ty::from_plain(&step),
                fuel - 1,
                alias_budget,
                &mut Vec::new(),
            );
            return (further, true);
        }
    }
    (rebuilt, children_changed)
}

fn match_pattern(
    pattern: &Ty,
    target: &Ty,
    params: &[ParamTy],
    bindings: &mut FxHashMap<ParamTy, Ty>,
    eq: &impl TypeContext,
) -> PatternMatch {
    match_pattern_at(pattern, target, params, bindings, eq, &mut {
        MAX_ALIAS_STEPS
    })
}

fn match_pattern_at(
    pattern: &Ty,
    target: &Ty,
    params: &[ParamTy],
    bindings: &mut FxHashMap<ParamTy, Ty>,
    eq: &impl TypeContext,
    steps: &mut usize,
) -> PatternMatch {
    let Some(pattern) = expand_alias_head_checked(pattern, eq, steps) else {
        return PatternMatch::Exhausted;
    };
    let pattern = &pattern;
    if let InferTy::TypeVar(param) = pattern.kind()
        && params.contains(param)
    {
        return match bindings.get(param) {
            Some(bound) if eq_admitted(bound, target, eq) => PatternMatch::Matched,
            Some(_) => PatternMatch::Mismatch,
            None => {
                bindings.insert(param.clone(), target.clone());
                PatternMatch::Matched
            }
        };
    }
    if !pattern.has_typevar() {
        if eq_admitted(pattern, target, eq) {
            return PatternMatch::Matched;
        }
        if !ty_contains_alias(pattern) && !ty_contains_alias(target) {
            return PatternMatch::Mismatch;
        }
    }
    // Substitute-and-compare escape: a pattern whose vars are all bound
    // already can be compared semantically (union normalization no
    // structural descent sees).
    if pattern_fully_bound(pattern, params, bindings) {
        let substituted = pattern.substitute_bindings(bindings);
        if eq_admitted(&substituted, target, eq) {
            return PatternMatch::Matched;
        }
    }
    // The pattern has structure here, so unfold the target's alias head.
    let Some(target) = expand_alias_head_checked(target, eq, steps) else {
        return PatternMatch::Exhausted;
    };
    let target = &target;

    macro_rules! rec {
        ($p:expr, $t:expr) => {
            match_pattern_at($p, $t, params, bindings, eq, steps)
        };
    }
    macro_rules! try_match {
        ($p:expr, $t:expr) => {
            match rec!($p, $t) {
                PatternMatch::Matched => {}
                other => return other,
            }
        };
    }

    match (pattern.kind(), target.kind()) {
        (InferTy::Class(a, a_args), InferTy::Class(b, b_args))
            if a == b && a_args.len() == b_args.len() =>
        {
            for (p, t) in a_args.iter().zip(b_args.iter()) {
                try_match!(p, t);
            }
            PatternMatch::Matched
        }
        (InferTy::Interface(a, a_args, a_pins), InferTy::Interface(b, b_args, b_pins))
            if a == b && a_args.len() == b_args.len() =>
        {
            for (p, t) in a_args.iter().zip(b_args.iter()) {
                try_match!(p, t);
            }
            // Every concrete target pin must find a pattern counterpart.
            for (name, target_pin) in b_pins {
                let mut matched = false;
                let mut saw_exhausted = false;
                for (pattern_name, pattern_pin) in a_pins {
                    if pattern_name != name {
                        continue;
                    }
                    match rec!(pattern_pin, target_pin) {
                        PatternMatch::Matched => {
                            matched = true;
                            break;
                        }
                        PatternMatch::Mismatch => {}
                        PatternMatch::Exhausted => saw_exhausted = true,
                    }
                }
                if !matched {
                    return if saw_exhausted {
                        PatternMatch::Exhausted
                    } else {
                        PatternMatch::Mismatch
                    };
                }
            }
            PatternMatch::Matched
        }
        (InferTy::List(p), InferTy::List(t)) => rec!(p, t),
        (InferTy::Tuple(p), InferTy::Tuple(t)) if p.len() == t.len() => {
            for (p, t) in p.iter().zip(t.iter()) {
                try_match!(p, t);
            }
            PatternMatch::Matched
        }
        (
            InferTy::Map {
                key: pk, value: pv, ..
            },
            InferTy::Map {
                key: tk, value: tv, ..
            },
        ) => {
            try_match!(pk, tk);
            rec!(pv, tv)
        }
        (InferTy::Future(pv, pe), InferTy::Future(tv, te)) => {
            try_match!(pv, tv);
            rec!(pe, te)
        }
        (InferTy::Union(p_members), InferTy::Union(t_members)) => {
            match_union_members(p_members, t_members, params, bindings, eq, steps)
        }
        (
            InferTy::Function {
                params: pp,
                ret: pr,
                throws: pt,
                ..
            },
            InferTy::Function {
                params: tp,
                ret: tr,
                throws: tt,
                ..
            },
        ) if pp.len() == tp.len() && pp.iter().zip(tp.iter()).all(|(p, t)| p.mode == t.mode) => {
            for (p, t) in pp.iter().zip(tp.iter()) {
                try_match!(&p.ty, &t.ty);
            }
            try_match!(pr, tr);
            rec!(pt, tt)
        }
        // Widenings: a literal target matches its base primitive; an
        // enum-variant target matches its enum.
        _ if target.literal_base().is_some_and(|base| base == *pattern) => PatternMatch::Matched,
        _ => PatternMatch::Mismatch,
    }
}

/// Order-insensitive union cover: every pattern member must claim a
/// distinct target member (backtracking search; unions are small).
fn match_union_members(
    pattern_members: &[Ty],
    target_members: &[Ty],
    params: &[ParamTy],
    bindings: &mut FxHashMap<ParamTy, Ty>,
    eq: &impl TypeContext,
    steps: &mut usize,
) -> PatternMatch {
    fn search(
        patterns: &[Ty],
        targets: &[Ty],
        used: &mut [bool],
        params: &[ParamTy],
        bindings: &mut FxHashMap<ParamTy, Ty>,
        eq: &impl TypeContext,
        steps: &mut usize,
    ) -> PatternMatch {
        let Some(pattern) = patterns.first() else {
            return PatternMatch::Matched;
        };
        let mut saw_exhausted = false;
        for (index, target) in targets.iter().enumerate() {
            if used[index] {
                continue;
            }
            let saved = bindings.clone();
            match match_pattern_at(pattern, target, params, bindings, eq, steps) {
                PatternMatch::Matched => {
                    used[index] = true;
                    match search(&patterns[1..], targets, used, params, bindings, eq, steps) {
                        PatternMatch::Matched => return PatternMatch::Matched,
                        PatternMatch::Mismatch => {}
                        PatternMatch::Exhausted => saw_exhausted = true,
                    }
                    used[index] = false;
                }
                PatternMatch::Mismatch => {}
                PatternMatch::Exhausted => saw_exhausted = true,
            }
            *bindings = saved;
        }
        if saw_exhausted {
            PatternMatch::Exhausted
        } else {
            PatternMatch::Mismatch
        }
    }
    if pattern_members.len() != target_members.len() {
        return PatternMatch::Mismatch;
    }
    let mut used = vec![false; target_members.len()];
    search(
        pattern_members,
        target_members,
        &mut used,
        params,
        bindings,
        eq,
        steps,
    )
}

fn pattern_fully_bound(
    pattern: &Ty,
    params: &[ParamTy],
    bindings: &FxHashMap<ParamTy, Ty>,
) -> bool {
    fn walk(ty: &Ty, params: &[ParamTy], bindings: &FxHashMap<ParamTy, Ty>, out: &mut bool) {
        if let InferTy::TypeVar(param) = ty.kind()
            && params.contains(param)
            && !bindings.contains_key(param)
        {
            *out = false;
        }
        let mut children = Vec::new();
        baml_type::interned::for_each_child(ty.kind(), |child| children.push(child.clone()));
        for child in children {
            walk(&child, params, bindings, out);
        }
    }
    let mut all_bound = true;
    walk(pattern, params, bindings, &mut all_bound);
    all_bound
}

/// The facts of a MATCHED block, wherever it is declared — the block a
/// resolution names. Total: a source block reaches a resolution only
/// through [`impls_for_type`], which admits headers that resolved; an
/// exported row's facts re-hydrate through the tracked
/// [`extern_impl_facts`].
pub fn matched_impl_facts<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: crate::extern_loc::ImplRef<'db>,
) -> ResolvedImplFacts<'db> {
    match block {
        baml_compiler2_hir::loc::DeclRef::Source(block) => ResolvedImplFacts::Source {
            block,
            facts: impl_facts(db, block)
                .resolved()
                .unwrap_or_else(|| unreachable!("a matched impl's header resolved")),
        },
        baml_compiler2_hir::loc::DeclRef::External(block) => ResolvedImplFacts::External {
            block,
            facts: extern_impl_facts(db, block),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundCheck {
    Holds,
    Failed,
    Exhausted,
}

/// Verifies a matched impl's declared bounds at the realized bindings.
/// Unbound or still-symbolic bounds are vacuous (the caller's
/// obligation); realized ones recurse with the budget.
fn bounds_hold(
    db: &dyn baml_compiler2_hir::Db,
    facts: &ResolvedImplFacts<'_>,
    bindings: &FxHashMap<ParamTy, Ty>,
    depth: u32,
    in_progress: &mut Vec<(Ty, InferInterface)>,
) -> BoundCheck {
    let mut saw_exhausted = false;
    for (param, bounds) in &facts.generic_params {
        let Some(actual) = bindings.get(param) else {
            continue;
        };
        for bound in bounds {
            let bound = bound.as_reference().substitute_bindings(bindings);
            if !is_realized(actual) || !bound.generics.iter().all(is_realized) {
                continue;
            }
            if let Some(eligible) = derived_tuple_compare(
                db,
                &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
                actual,
                &bound,
            ) {
                if !eligible {
                    return BoundCheck::Failed;
                }
                continue;
            }
            if !has_unconditional_default(db, &bound) {
                if depth == 0 {
                    saw_exhausted = true;
                    continue;
                }
                match resolve_within_depth(db, actual, &bound, depth - 1, in_progress) {
                    ImplResolution::Resolved(_) => {}
                    ImplResolution::NotFound => return BoundCheck::Failed,
                    ImplResolution::Exhausted => {
                        saw_exhausted = true;
                    }
                }
            }
        }
    }
    if saw_exhausted {
        BoundCheck::Exhausted
    } else {
        BoundCheck::Holds
    }
}

/// The root PLUS its transitive `requires` closure - the candidate
/// head set every consumer walks. The closure itself excludes the
/// root (the language's requires-cycle-by-name rule), so each caller
/// re-prepended it; spelled once here.
pub(crate) fn requires_heads(
    db: &dyn baml_compiler2_hir::Db,
    root: &InferInterface,
    self_ty: &Ty,
    fuel: u32,
) -> Vec<InferInterface> {
    let mut heads = vec![root.clone()];
    heads.extend(direct_requires_closure(db, root, self_ty, fuel));
    heads
}

/// Whether a carried or closure HEAD answers for `want`: same
/// interface, same arity, args equivalent under the fact-poor alias
/// oracle. Pins are outputs, not part of the relation
/// (`interface_requires`' rule) - callers with pin obligations layer
/// them separately. The ONE head-match relation; the drift between
/// `==`, `equivalent_interned`, and unification per site is what this
/// replaces (unification stays only in obligation CONFIRMATION, which
/// commits variables).
pub(crate) fn head_matches(
    have: &InferInterface,
    want: &InferInterface,
    eq: &AliasOnlyFacts<'_>,
) -> bool {
    have.name == want.name
        && have.generics.len() == want.generics.len()
        && have
            .generics
            .iter()
            .zip(&want.generics)
            .all(|(a, b)| eq_admitted(a, b, eq))
}

/// Whether `have` SATISFIES `want`: the shared head relation, plus the
/// associated-type pins `want` demands.
///
/// The pin layer is what makes this a satisfaction relation rather than a
/// head lookup. `have` may pin MORE than `want` asks (pinning is a
/// promise, and a stronger promise still discharges a weaker one), but a
/// pin `want` names must be present on `have` AND equal to it — so a bare
/// `have` does NOT satisfy a pinned requirement, and a differently-pinned
/// one does not either.
///
/// Distinct from [`head_matches`], which stays deliberately pin-blind: a
/// projection candidate is FOUND by its head and then has its pin READ off
/// (facts.rs), so demanding the pin there would be circular. Every relation
/// that instead ASKS "does this reference discharge that requirement" wants
/// this one.
pub(crate) fn head_satisfies(
    db: &dyn baml_compiler2_hir::Db,
    have: &InferInterface,
    want: &InferInterface,
    eq: &AliasOnlyFacts<'_>,
) -> bool {
    have.name == want.name
        && have.generics.len() == want.generics.len()
        && have.generics.iter().zip(&want.generics).all(|(a, b)| {
            let a = reduce_ground_projections(db, a, 8);
            let b = reduce_ground_projections(db, b, 8);
            eq_admitted(&a, &b, eq)
        })
        && want.associated_types.iter().all(|(name, want_pin)| {
            have.associated_types.iter().any(|(have_name, have_pin)| {
                if have_name != name {
                    return false;
                }
                // Normalize-then-compare, the same discipline `match_impl_head`
                // applies to impl bindings: a REALIZED requires-pin is often a
                // projection over the subject rather than a ground type - the
                // stdlib's `interface Iterator requires Iterable<Item =
                // Self.Item>` realizes to `Item = (subject as Iterator).Item`,
                // which meets a wanted `Item = int` by VALUE and never by
                // spelling. Comparing syntactically rejects every Self-pinned
                // `requires` edge in the stdlib.
                let have_pin = reduce_ground_projections(db, have_pin, 8);
                let want_pin = reduce_ground_projections(db, want_pin, 8);
                eq_admitted(&have_pin, &want_pin, eq)
            })
        })
}

/// The realized DIRECT-plus-transitive `requires` closure of an
/// interface reference (excluding itself), visiting at most `fuel`
/// interfaces ([`REQUIRES_CLOSURE_FUEL`] for all of them). `self_ty` is
/// the SUBJECT the closure is elaborated for (the rigid var, the
/// existential, the concrete receiver) - rustc's elaboration
/// instantiates super-predicates with the subject's `Self`, which is
/// what realizes a `Self`-mentioning target (`requires Iterable<Item =
/// Self.Item>` becomes `Iterable<Item = (subject as I).Item>`, and the
/// projection reduces through the oracle wherever the facts determine
/// it). One subject threads the whole closure: whoever implements the
/// root implements every required interface (the requires contract).
pub fn direct_requires_closure(
    db: &dyn baml_compiler2_hir::Db,
    root: &InferInterface,
    self_ty: &Ty,
    fuel: u32,
) -> Vec<InferInterface> {
    let mut out = Vec::new();
    // Each interface with the heads on the path to it: a clause leading back
    // to one of those is a cycle (reported where it is declared), and its
    // arguments could otherwise grow for ever.
    let mut queue = vec![(root.clone(), vec![root.name.clone()])];
    let mut budget = fuel;
    while let Some((current, path)) = queue.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        for required in direct_requires(db, &current, self_ty) {
            if !path.contains(&required.name) && !out.contains(&required) {
                out.push(required.clone());
                let mut path = path.clone();
                path.push(required.name.clone());
                queue.push((required, path));
            }
        }
    }
    out
}

/// The realized direct `requires` targets of `of`, for subject
/// `self_ty`: lowered in the full interface frame (so `Self` and
/// sibling associated names resolve), realized by the shared positional
/// instantiation.
fn direct_requires(
    db: &dyn baml_compiler2_hir::Db,
    of: &InferInterface,
    self_ty: &Ty,
) -> Vec<InferInterface> {
    if let Some(crate::package_interface::ExportedType::Interface {
        generic_params,
        requires,
        ..
    }) = crate::package_interface::mounted_type_row(db, &of.name)
    {
        let Some(instantiation) =
            crate::method_resolution::interface_instantiation(self_ty, of, generic_params.len())
        else {
            return Vec::new();
        };
        return requires
            .iter()
            .map(InferInterface::from_constraint)
            .map(|required| {
                required.map_types(|ty| crate::lower::substitute_params(ty, &instantiation))
            })
            .collect();
    }
    let Some((interface, data)) = assoc_realization_env(db, of) else {
        return Vec::new();
    };
    let Some(instantiation) =
        crate::method_resolution::interface_instantiation(self_ty, of, data.generic_params.len())
    else {
        return Vec::new();
    };
    declared_requires(db, interface)
        .iter()
        .map(|required| {
            InferInterface::from_constraint(required)
                .map_types(|ty| crate::lower::substitute_params(ty, &instantiation))
        })
        .collect()
}

/// How often [`declared_requires`] may be refined before it is taken as it
/// stands. One pass per level of a member found through a sibling target
/// settles any well-founded clause; only a pin written in terms of itself
/// (`requires Base<Item = Self.Item[]>`) keeps growing.
const DECLARED_REQUIRES_ROUNDS: u32 = 8;

fn declared_requires_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<baml_type::Interface> {
    Vec::new()
}

fn declared_requires_cycle_fn<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    cycle: &salsa::Cycle<'_>,
    last: &[baml_type::Interface],
    value: Vec<baml_type::Interface>,
    _interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<baml_type::Interface> {
    if cycle.iteration() < DECLARED_REQUIRES_ROUNDS {
        value
    } else {
        last.to_vec()
    }
}

/// The direct `requires` targets a source interface declares, over its own
/// frame. One target may name a member a sibling target declares (`requires
/// Base, Other<Self.Item>`), and finding that member reads this very list, so
/// it is computed as a fixpoint.
#[salsa::tracked(
    returns(ref),
    cycle_initial = declared_requires_cycle_initial,
    cycle_fn = declared_requires_cycle_fn
)]
fn declared_requires<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<baml_type::Interface> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let ctx = crate::lower::lower_ctx_for_file(db, interface.file(db))
        .with_frame(crate::lower::interface_frame(db, interface))
        .with_bounds(crate::lower::interface_scope_bounds(db, interface));
    data.requires
        .iter()
        .filter_map(|&required| {
            crate::lower::reject_holes(&ctx.lower_type_ref_at(
                &data.type_refs,
                required,
                crate::lower::TypePosition::ConstraintHead,
            ))
            .as_interface()
        })
        .collect()
}

/// The interfaces an implementor of `root` owes an implementation of, for
/// subject `self_ty`: `root`'s `requires` targets, minus the ones another
/// target already requires (whose own impl owes them).
///
/// A served row lists its transitive closure without marking the declared
/// clauses, so dropping the implied entries is what gives both kinds of
/// interface the same answer.
pub(crate) fn owed_requires(
    db: &dyn baml_compiler2_hir::Db,
    root: &baml_type::Interface,
    self_ty: &baml_type::Ty,
) -> Vec<baml_type::Interface> {
    let self_ty = interned_ty(self_ty);
    let mut required: Vec<InferInterface> = Vec::new();
    for target in direct_requires(db, &InferInterface::from_constraint(root), &self_ty) {
        if !required.contains(&target) {
            required.push(target);
        }
    }
    required
        .iter()
        .filter(|target| {
            !required.iter().any(|other| {
                other != *target
                    && interface_requires(db, other, target, &self_ty, REQUIRES_CLOSURE_FUEL)
                    // Mutually-requiring targets (E0118) imply each other: keep both.
                    && !interface_requires(db, target, other, &self_ty, REQUIRES_CLOSURE_FUEL)
            })
        })
        .map(|target| {
            baml_type::Interface::try_from(target)
                .unwrap_or_else(|_| unreachable!("requires targets of closed inputs are closed"))
        })
        .collect()
}

/// The transitive `requires` closure: whether interface `sub` (with its
/// realized args) requires `sup`, for subject `self_ty` (heads compare
/// by name + args; pins are outputs, not part of the relation), looking at
/// most `fuel` clauses deep ([`REQUIRES_CLOSURE_FUEL`] for all of them).
pub fn interface_requires(
    db: &dyn baml_compiler2_hir::Db,
    sub: &InferInterface,
    sup: &InferInterface,
    self_ty: &Ty,
    fuel: u32,
) -> bool {
    let eq = AliasOnlyFacts::new(db);
    // Level by level, each interface once: a served row lists its whole
    // closure, so following every path would revisit the deep ones endlessly.
    let mut seen = vec![sub.clone()];
    let mut level = vec![(sub.clone(), vec![sub.name.clone()])];
    for _ in 0..fuel {
        let mut next = Vec::new();
        for (current, path) in &level {
            for required in direct_requires(db, current, self_ty) {
                // SATISFIES, not merely matches: a required reference
                // discharges `sup` only if it also carries every pin `sup`
                // demands. Comparing heads alone let `Child requires
                // Parent<Item = string>` pass for `Parent<Item = int>`, and an
                // unpinned `requires Parent` pass for any pin at all.
                if head_satisfies(db, &required, sup, &eq) {
                    return true;
                }
                // A clause leading back to a head on its own path is a cycle,
                // as in `direct_requires_closure`.
                if !path.contains(&required.name) && !seen.contains(&required) {
                    seen.push(required.clone());
                    let mut path = path.clone();
                    path.push(required.name.clone());
                    next.push((required, path));
                }
            }
        }
        if next.is_empty() {
            return false;
        }
        level = next;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestAliasCtx {
        aliases: FxHashMap<DeclName, baml_type::Ty>,
        generic_aliases: FxHashMap<DeclName, (Vec<ParamTy>, baml_type::Ty)>,
    }

    impl TestAliasCtx {
        fn empty() -> Self {
            Self {
                aliases: FxHashMap::default(),
                generic_aliases: FxHashMap::default(),
            }
        }
    }

    impl TypeContext for TestAliasCtx {
        fn well_known(&self, head: baml_type::normalize::WellKnownHead) -> Option<DeclName> {
            baml_type::normalize::well_known_decl(crate::test_heads::lang(), head)
        }

        fn alias_def(&self, name: &DeclName) -> Option<baml_type::Ty> {
            self.aliases.get(name).cloned()
        }

        fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, baml_type::Ty)> {
            self.generic_aliases.get(name).cloned()
        }

        fn enum_variants(&self, _name: &DeclName) -> Option<Vec<Name>> {
            None
        }

        fn implements_interface(
            &self,
            _concrete: &baml_type::Ty,
            _interface: &baml_type::Interface,
        ) -> bool {
            false
        }

        fn type_var_bound(&self, _param: &ParamTy) -> Vec<baml_type::Interface> {
            Vec::new()
        }

        fn interface_requires(
            &self,
            _sub: &baml_type::Interface,
            _sup: &baml_type::Interface,
        ) -> bool {
            false
        }

        fn associated_type_bound(
            &self,
            _interface: &baml_type::Interface,
            _member: Name,
        ) -> Vec<baml_type::Interface> {
            Vec::new()
        }

        fn project(
            &self,
            _base: &baml_type::Ty,
            _interface: &baml_type::Interface,
            _member: &Name,
            _fuel: u32,
        ) -> baml_type::normalize::ProjectionStep {
            baml_type::normalize::ProjectionStep::Opaque
        }
    }

    fn wrap_lists(mut ty: Ty, layers: usize) -> Ty {
        for _ in 0..layers {
            ty = Ty::list(ty);
        }
        ty
    }

    fn packages_named_by(ty: &baml_type::Ty) -> Vec<baml_base::SourceRoot> {
        let mut out = Vec::new();
        collect_packages(crate::test_heads::lang(), &interned_ty(ty), &mut out);
        out
    }

    fn foreign(package: &str, name: &str) -> DeclName {
        crate::test_heads::new(Name::new(package), Vec::new(), Name::new(name))
    }

    #[test]
    fn collect_packages_covers_head_and_nested_covered_args() {
        let out = packages_named_by(&baml_type::Ty::Class(
            foreign("user", "Box"),
            Box::new([baml_type::Ty::Enum(foreign("dep", "Meters"))]),
        ));
        assert!(
            out.contains(&crate::test_heads::root("user")),
            "for-type head package, got {out:?}"
        );
        assert!(
            out.contains(&crate::test_heads::root("dep")),
            "nested covered-arg package, got {out:?}"
        );
    }

    #[test]
    fn collect_packages_covers_interface_head_args_and_pins() {
        let iface = baml_type::Interface::new(
            foreign("ifacepkg", "Conv"),
            Box::new([baml_type::Ty::Class(
                foreign("argpkg", "Meters"),
                Box::new([]),
            )]),
            Box::new([(
                Name::new("Out"),
                baml_type::Ty::Enum(foreign("pinpkg", "Unit")),
            )]),
        );
        let out = packages_named_by(&iface.to_ty());
        for pkg in ["ifacepkg", "argpkg", "pinpkg"] {
            assert!(
                out.contains(&crate::test_heads::root(pkg)),
                "missing {pkg}, got {out:?}"
            );
        }
    }

    #[test]
    fn match_pattern_handles_deep_finite_structural_nesting() {
        let ctx = TestAliasCtx::empty();
        let t_param = ParamTy::new(0, Name::new("T"));
        let pattern = wrap_lists(Ty::intern(InferTy::TypeVar(t_param.clone())), 70);
        let target = wrap_lists(Ty::int(), 70);
        let mut bindings = FxHashMap::default();

        assert_eq!(
            match_pattern(
                &pattern,
                &target,
                std::slice::from_ref(&t_param),
                &mut bindings,
                &ctx
            ),
            PatternMatch::Matched,
            "70 nested List wrappers should match T cleanly"
        );
        assert_eq!(bindings.get(&t_param), Some(&Ty::int()));
    }

    #[test]
    fn match_pattern_handles_65_nested_wrap_aliases() {
        let mut ctx = TestAliasCtx::empty();
        let t = ParamTy::new(0, Name::new("T"));
        let (wrap, box_ty) = (
            crate::test_heads::local(Name::new("Wrap")),
            crate::test_heads::local(Name::new("Box")),
        );
        ctx.generic_aliases.insert(
            wrap.clone(),
            (
                vec![t.clone()],
                baml_type::Ty::List(Box::new(baml_type::Ty::TypeVar(t.clone()))),
            ),
        );

        let mut nested = Ty::intern(InferTy::TypeVar(t.clone()));
        for _ in 0..65 {
            nested = Ty::intern(InferTy::GenericTypeAlias(wrap.clone(), Box::new([nested])));
        }
        let pattern = Ty::intern(InferTy::Class(box_ty.clone(), Box::new([nested])));
        let target = Ty::intern(InferTy::Class(
            box_ty.clone(),
            Box::new([wrap_lists(Ty::int(), 65)]),
        ));
        let mut bindings = FxHashMap::default();
        assert_eq!(
            match_pattern(
                &pattern,
                &target,
                std::slice::from_ref(&t),
                &mut bindings,
                &ctx
            ),
            PatternMatch::Matched
        );
        assert_eq!(bindings.get(&t), Some(&Ty::int()));

        let shorter = Ty::intern(InferTy::Class(
            box_ty,
            Box::new([wrap_lists(Ty::int(), 64)]),
        ));
        assert_eq!(
            match_pattern(
                &pattern,
                &shorter,
                std::slice::from_ref(&t),
                &mut FxHashMap::default(),
                &ctx
            ),
            PatternMatch::Mismatch
        );
    }

    #[test]
    fn match_pattern_terminates_on_cyclic_generic_alias() {
        let mut ctx = TestAliasCtx::empty();
        let t = ParamTy::new(0, Name::new("T"));
        let (loop_n, bad_n) = (
            crate::test_heads::local(Name::new("Loop")),
            crate::test_heads::local(Name::new("Bad")),
        );
        ctx.generic_aliases.insert(
            loop_n.clone(),
            (
                vec![t.clone()],
                baml_type::Ty::List(Box::new(baml_type::Ty::GenericTypeAlias(
                    loop_n.clone(),
                    Box::new([baml_type::Ty::TypeVar(t.clone())]),
                ))),
            ),
        );
        ctx.generic_aliases.insert(
            bad_n.clone(),
            (
                vec![t.clone()],
                baml_type::Ty::GenericTypeAlias(
                    bad_n.clone(),
                    Box::new([baml_type::Ty::List(Box::new(baml_type::Ty::TypeVar(
                        t.clone(),
                    )))]),
                ),
            ),
        );
        let t_var = Ty::intern(InferTy::TypeVar(t.clone()));
        let pattern = Ty::intern(InferTy::GenericTypeAlias(
            loop_n.clone(),
            Box::new([t_var.clone()]),
        ));
        let target = Ty::intern(InferTy::GenericTypeAlias(loop_n, Box::new([Ty::int()])));
        assert_eq!(
            match_pattern(
                &pattern,
                &target,
                std::slice::from_ref(&t),
                &mut FxHashMap::default(),
                &ctx
            ),
            PatternMatch::Exhausted
        );

        let bad_pattern = Ty::intern(InferTy::GenericTypeAlias(bad_n, Box::new([t_var])));
        assert_eq!(
            match_pattern(
                &bad_pattern,
                &Ty::int(),
                &[t],
                &mut FxHashMap::default(),
                &ctx
            ),
            PatternMatch::Exhausted
        );
    }

    #[test]
    fn subject_head_is_implementor_handles_exponential_doubling_alias_chain() {
        let t = ParamTy::new(0, Name::new("T"));
        let mut aliases: FxHashMap<DeclName, (Vec<ParamTy>, baml_type::Ty)> = FxHashMap::default();
        let local = |s: &str| crate::test_heads::local(Name::new(s));
        aliases.insert(
            local("A0"),
            (
                vec![t.clone()],
                baml_type::Ty::Class(local("Box"), Box::new([baml_type::Ty::TypeVar(t.clone())])),
            ),
        );
        for i in 1..=24 {
            let doubled = baml_type::Ty::Tuple(Box::new([
                baml_type::Ty::TypeVar(t.clone()),
                baml_type::Ty::TypeVar(t.clone()),
            ]));
            aliases.insert(
                local(&format!("A{i}")),
                (
                    vec![t.clone()],
                    baml_type::Ty::GenericTypeAlias(
                        local(&format!("A{}", i - 1)),
                        Box::new([doubled]),
                    ),
                ),
            );
        }
        let id = local("Id");
        aliases.insert(id.clone(), (vec![t.clone()], baml_type::Ty::TypeVar(t)));
        let check = |ty: &baml_type::Ty| {
            subject_head_is_implementor_with(ty, |_| None, |n| aliases.get(n).cloned())
        };

        assert!(check(&baml_type::Ty::GenericTypeAlias(
            local("A24"),
            Box::new([baml_type::Ty::Int]),
        )));
        assert!(check(&baml_type::Ty::GenericTypeAlias(
            id.clone(),
            Box::new([baml_type::Ty::GenericTypeAlias(
                id.clone(),
                Box::new([baml_type::Ty::Int]),
            )]),
        )));
        assert!(!check(&baml_type::Ty::GenericTypeAlias(
            id,
            Box::new([baml_type::Ty::Union(Box::new([
                baml_type::Ty::Int,
                baml_type::Ty::String,
            ]))]),
        )));
    }

    #[test]
    fn projection_inside_generic_alias_matches_impl_and_requires_head() {
        let (db, root) = crate::test_heads::make_test_db(
            r#"
interface Source { type Item }
class IntSource {}
implement Source for IntSource { type Item = int }
type ItemOf<S extends Source> = S.Item
interface Writer<T> {}
class MyWriter {}
implement Writer<int> for MyWriter {}
class AliasWriter {}
implement Writer<ItemOf<IntSource>> for AliasWriter {}
interface SubWriter requires Writer<ItemOf<IntSource>> {}
interface ConcreteSubWriter requires Writer<int> {}
"#,
        );
        let qtn = |n: &str| DeclName::in_root(root, Vec::new(), Name::new(n));
        let cls = |n: &str| Ty::intern(InferTy::Class(qtn(n), Box::new([])));
        let item_of = Ty::intern(InferTy::GenericTypeAlias(
            qtn("ItemOf"),
            Box::new([cls("IntSource")]),
        ));
        let (my_writer, alias_writer) = (cls("MyWriter"), cls("AliasWriter"));
        let w_alias = InferInterface::new(qtn("Writer"), Box::new([item_of]), Box::new([]));
        let w_int = InferInterface::new(qtn("Writer"), Box::new([Ty::int()]), Box::new([]));
        let iface0 = |n: &str| InferInterface::new(qtn(n), Box::new([]), Box::new([]));

        assert!(resolve_impl(&db, &my_writer, &w_alias).is_some());
        assert!(resolve_impl(&db, &alias_writer, &w_int).is_some());
        assert!(interface_requires(
            &db,
            &iface0("SubWriter"),
            &w_int,
            &my_writer,
            8
        ));
        assert!(interface_requires(
            &db,
            &iface0("ConcreteSubWriter"),
            &w_alias,
            &my_writer,
            8
        ));
    }

    #[test]
    fn doubling_alias_chain_does_not_oom_in_impl_header_or_expand_generic_aliases() {
        use std::fmt::Write as _;

        let mut source =
            String::from("class Box<T> { value: T }\ninterface Marker {}\ntype A0<T> = Box<T>\n");
        for i in 1..=24 {
            let _ = writeln!(source, "type A{i}<T> = A{}<(T, T)>", i - 1);
        }
        source.push_str("implement Marker for A24<int> {}\n");

        let (db, root) = crate::test_heads::make_test_db(&source);
        let impls = source_impl_locs(&db, root);
        assert_eq!(impls.len(), 1);
        assert!(impl_facts(&db, impls[0]).resolved().is_some());

        let a24_int = baml_type::Ty::GenericTypeAlias(
            DeclName::in_root(root, Vec::new(), Name::new("A24")),
            Box::new([baml_type::Ty::Int]),
        );
        let _ = crate::facts::expand_generic_aliases(&db, &a24_int);
    }

    #[test]
    fn nested_same_alias_head_resolves_impl_and_coherence_without_false_exhaustion() {
        let (db, root) = crate::test_heads::make_test_db(
            r#"
type Id<T> = T
type ApplyTwice<T> = Id<Id<T>>
class Foo {}
interface I {}
interface Ready {}
interface Marker {}
implement I for Id<Id<int>> {}
implement Ready for ApplyTwice<Foo> {}
implement<T extends Ready> Marker for T {}
implement Marker for int {}
"#,
        );
        let qtn = |n: &str| DeclName::in_root(root, Vec::new(), Name::new(n));
        let iface_i = InferInterface::new(qtn("I"), Box::new([]), Box::new([]));
        assert!(resolve_impl(&db, &Ty::int(), &iface_i).is_some());

        assert!(matches!(
            resolve_impl_checked(&db, &Ty::int(), &iface_i),
            ImplResolution::Resolved(_)
        ));
        assert!(
            crate::coherence::package_coherence_diagnostics(&db, root).is_empty(),
            "ApplyTwice<Foo> vs int must not produce a false indeterminate coherence overlap"
        );
    }

    /// The matcher over plain types, several pairs sharing one binding set.
    mod plain_patterns {
        use baml_type::{Ty, unify::contains_bound_typevar};

        use super::{super::*, TestAliasCtx};

        type PlainBindings = FxHashMap<ParamTy, Ty>;

        fn match_ty_patterns_checked(
            pairs: &[(&Ty, &Ty)],
            params: &[ParamTy],
            aliases: &TestAliasCtx,
        ) -> Result<PlainBindings, PatternMatch> {
            let mut bindings = FxHashMap::default();
            for (pattern, target) in pairs {
                let (pattern, target) = (interned_ty(pattern), interned_ty(target));
                match match_pattern(&pattern, &target, params, &mut bindings, aliases) {
                    PatternMatch::Matched => {}
                    unmatched => return Err(unmatched),
                }
            }
            Ok(bindings
                .into_iter()
                .map(|(param, ty)| (param, ClosedTy::try_from(&ty).unwrap().to_plain()))
                .collect())
        }

        fn match_ty_patterns(
            pairs: &[(&Ty, &Ty)],
            params: &[ParamTy],
            aliases: &TestAliasCtx,
        ) -> Option<PlainBindings> {
            match_ty_patterns_checked(pairs, params, aliases).ok()
        }

        fn qtn(namespace: &[&str], name: &str) -> DeclName {
            crate::test_heads::new(
                Name::new("user"),
                namespace.iter().map(|part| Name::new(*part)).collect(),
                Name::new(name),
            )
        }

        fn class(namespace: &[&str], name: &str, args: Vec<Ty>) -> Ty {
            Ty::Class(qtn(namespace, name), args.into())
        }

        fn interface(name: &str, args: Vec<Ty>) -> Ty {
            Ty::Interface(qtn(&[], name), args.into(), Box::new([]))
        }

        fn int() -> Ty {
            Ty::Int
        }

        fn string() -> Ty {
            Ty::String
        }

        fn type_var(name: &str) -> Ty {
            Ty::TypeVar(param(name))
        }

        fn param(name: &str) -> ParamTy {
            ParamTy::new(0, Name::new(name))
        }

        #[test]
        fn match_ty_pattern_rejects_repeated_type_var_conflict() {
            let pattern = class(&[], "Pair", vec![type_var("T"), type_var("T")]);
            let good = class(&[], "Pair", vec![int(), int()]);
            let bad = class(&[], "Pair", vec![int(), string()]);
            let params = vec![param("T")];

            assert!(
                match_ty_patterns(&[(&pattern, &good)], &params, &TestAliasCtx::empty()).is_some()
            );
            assert!(
                match_ty_patterns(&[(&pattern, &bad)], &params, &TestAliasCtx::empty()).is_none()
            );
        }

        #[test]
        fn an_enum_variant_implements_what_its_enum_does() {
            let (db, root) = crate::test_heads::make_test_db(
                r#"
enum Side { Left Right }
enum Coin { Heads Tails }
interface Marker {}
implement Marker for Side {}
"#,
            );
            let name = |name: &str| DeclName::in_root(root, Vec::new(), Name::new(name));
            let marker = InferInterface::from_constraint(&baml_type::Interface::new(
                name("Marker"),
                Box::new([]),
                Box::new([]),
            ));
            let resolves = |ty: Ty| resolve_impl(&db, &interned_ty(&ty), &marker).is_some();

            assert!(resolves(Ty::Enum(name("Side"))));
            assert!(
                resolves(Ty::EnumVariant(name("Side"), Name::new("Left"))),
                "`Side.Left` should match a `for Side` pattern",
            );
            assert!(
                !resolves(Ty::EnumVariant(name("Coin"), Name::new("Heads"))),
                "a variant of a *different* enum must not match",
            );
        }

        #[test]
        fn match_ty_pattern_handles_nested_interface_args() {
            let pattern = interface("Container", vec![Ty::List(Box::new(type_var("T")))]);
            let actual = interface("Container", vec![Ty::List(Box::new(int()))]);
            let params = vec![param("T")];

            let bindings =
                match_ty_patterns(&[(&pattern, &actual)], &params, &TestAliasCtx::empty())
                    .expect("nested list arg should bind T");
            assert_eq!(bindings.get(&param("T")), Some(&int()));
        }

        #[test]
        fn contains_bound_typevar_checks_interface_associated_bindings() {
            let ty = Ty::Interface(
                qtn(&[], "Source"),
                Box::new([]),
                Box::new([(Name::new("Item"), Ty::List(Box::new(type_var("T"))))]),
            );

            assert!(contains_bound_typevar(&ty, &[param("T")]));
            assert!(!contains_bound_typevar(&ty, &[param("U")]));
        }

        #[test]
        fn match_ty_pattern_uses_full_qualified_type_names() {
            let pattern = class(&["alpha"], "Thing", vec![]);
            let same_short_name = class(&["beta"], "Thing", vec![]);

            assert!(
                match_ty_patterns(&[(&pattern, &same_short_name)], &[], &TestAliasCtx::empty())
                    .is_none(),
                "same short name in different namespaces must not match"
            );
        }

        #[test]
        fn match_ty_pattern_unions_are_order_insensitive_with_bindings() {
            let pattern = Ty::Union(Box::new([type_var("T"), string()]));
            let actual = Ty::Union(Box::new([string(), int()]));
            let params = vec![param("T")];

            let bindings =
                match_ty_patterns(&[(&pattern, &actual)], &params, &TestAliasCtx::empty())
                    .expect("union members should be matched by type, not position");
            assert_eq!(bindings.get(&param("T")), Some(&int()));
        }

        #[test]
        fn match_ty_pattern_expands_nested_generic_alias_in_pattern_and_concrete() {
            let mut aliases = TestAliasCtx::empty();
            let id_qtn = qtn(&[], "Id");
            let wrap_qtn = qtn(&[], "Wrap");
            let int_list_qtn = qtn(&[], "IntList");
            aliases
                .generic_aliases
                .insert(id_qtn.clone(), (vec![param("T")], type_var("T")));
            aliases.generic_aliases.insert(
                wrap_qtn.clone(),
                (vec![param("T")], Ty::List(Box::new(type_var("T")))),
            );
            aliases
                .aliases
                .insert(int_list_qtn.clone(), Ty::List(Box::new(int())));

            let pattern = class(
                &[],
                "Box",
                vec![Ty::GenericTypeAlias(
                    id_qtn.clone(),
                    Box::new([type_var("T")]),
                )],
            );
            let actual = class(&[], "Box", vec![int()]);
            let params = vec![param("T")];
            let bindings = match_ty_patterns(&[(&pattern, &actual)], &params, &aliases)
                .expect("nested generic alias in pattern should expand and bind T");
            assert_eq!(bindings.get(&param("T")), Some(&int()));

            let double_id_pattern = class(
                &[],
                "Box",
                vec![Ty::GenericTypeAlias(
                    id_qtn.clone(),
                    Box::new([Ty::GenericTypeAlias(id_qtn, Box::new([type_var("T")]))]),
                )],
            );
            let Ok(double_bindings) =
                match_ty_patterns_checked(&[(&double_id_pattern, &actual)], &params, &aliases)
            else {
                panic!("Box<Id<Id<T>>> should match Box<int> without tripping head cycle guard");
            };
            assert_eq!(double_bindings.get(&param("T")), Some(&int()));

            let wrap_pattern = class(
                &[],
                "Box",
                vec![Ty::GenericTypeAlias(wrap_qtn, Box::new([type_var("T")]))],
            );
            let alias_actual = class(&[], "Box", vec![Ty::TypeAlias(int_list_qtn)]);
            let wrap_bindings =
                match_ty_patterns(&[(&wrap_pattern, &alias_actual)], &params, &aliases).expect(
                    "nested generic alias in pattern should match nested alias in concrete",
                );
            assert_eq!(wrap_bindings.get(&param("T")), Some(&int()));
        }

        #[test]
        fn match_ty_pattern_handles_65_nested_wrap_aliases() {
            let mut aliases = TestAliasCtx::empty();
            let wrap_qtn = qtn(&[], "Wrap");
            aliases.generic_aliases.insert(
                wrap_qtn.clone(),
                (vec![param("T")], Ty::List(Box::new(type_var("T")))),
            );
            let nest = |mut ty: Ty, n: usize, f: fn(Ty) -> Ty| {
                for _ in 0..n {
                    ty = f(ty);
                }
                ty
            };
            let mut nested_wrap = type_var("T");
            for _ in 0..65 {
                nested_wrap = Ty::GenericTypeAlias(wrap_qtn.clone(), Box::new([nested_wrap]));
            }
            let pattern = class(&[], "Box", vec![nested_wrap]);
            let actual = class(&[], "Box", vec![nest(int(), 65, |t| Ty::List(Box::new(t)))]);
            let shorter = class(&[], "Box", vec![nest(int(), 64, |t| Ty::List(Box::new(t)))]);
            let ctx = aliases;
            let params = [param("T")];

            let Ok(bindings) = match_ty_patterns_checked(&[(&pattern, &actual)], &params, &ctx)
            else {
                panic!("expected Box<Wrap^65<T>> to match 65 list layers");
            };
            assert_eq!(bindings.get(&param("T")), Some(&int()));
            assert_eq!(
                match_ty_patterns_checked(&[(&pattern, &shorter)], &params, &ctx),
                Err(PatternMatch::Mismatch)
            );
        }

        #[test]
        fn match_ty_pattern_terminates_on_cyclic_generic_alias() {
            let mut aliases = TestAliasCtx::empty();
            let (loop_qtn, bad_qtn) = (qtn(&[], "Loop"), qtn(&[], "Bad"));
            aliases.generic_aliases.insert(
                loop_qtn.clone(),
                (
                    vec![param("T")],
                    Ty::List(Box::new(Ty::GenericTypeAlias(
                        loop_qtn.clone(),
                        Box::new([type_var("T")]),
                    ))),
                ),
            );
            aliases.generic_aliases.insert(
                bad_qtn.clone(),
                (
                    vec![param("T")],
                    Ty::GenericTypeAlias(
                        bad_qtn.clone(),
                        Box::new([Ty::List(Box::new(type_var("T")))]),
                    ),
                ),
            );
            let ctx = aliases;
            let params = [param("T")];
            let pattern = Ty::GenericTypeAlias(loop_qtn.clone(), Box::new([type_var("T")]));
            let actual = Ty::GenericTypeAlias(loop_qtn, Box::new([int()]));
            assert_eq!(
                match_ty_patterns_checked(&[(&pattern, &actual)], &params, &ctx),
                Err(PatternMatch::Exhausted)
            );
            assert!(match_ty_patterns(&[(&pattern, &actual)], &params, &ctx).is_none());

            let bad_pattern = Ty::GenericTypeAlias(bad_qtn, Box::new([type_var("T")]));
            assert_eq!(
                match_ty_patterns_checked(&[(&bad_pattern, &int())], &params, &ctx),
                Err(PatternMatch::Exhausted)
            );
        }
    }
}

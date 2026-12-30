//! Declaration lowering: type syntax -> interned [`Ty`], with name
//! resolution - the rust-analyzer `TyLoweringContext` analog (S4).
//!
//! ONE syntax surface: everything lowers through span-free `TypeRef`s -
//! signatures, fields, and aliases from HIR's per-item stores, body
//! annotations from HIR's per-body stores (`body_type_refs`). This crate
//! never sees `ast::TypeExpr`. Name
//! resolution mirrors TIR's `resolve_type_in` algorithm exactly - namespace-
//! relative first, then `root.`-absolute, then package-prefixed - against
//! HIR's canonical `package_items`.
//!
//! Semantics mirrored from TIR's `lower_type_expr` (reference, not a
//! dependency): aliases stay NOMINAL at lowering (expansion is lazy and
//! cycle-guarded, done by consumers through the fact oracle); `T?` is sugar
//! for `T | null`; enum variants read as literal types via the
//! path-resolution fallback; generic arity is enforced by truncate/pad-with-
//! `Error`; `baml.future.Future<V, E>` lowers to the dedicated `Future`
//! kind. Every failure lowers to the `Error` sentinel and records its
//! diagnostic in the context's sink; a sink-less lowering re-reads only
//! what a checked world already reported on.

use baml_base::LangRoots;
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::MethodOwner,
    loc::{ClassLoc, FunctionLoc, InterfaceLoc, TypeAliasLoc},
    package::{PathHead, is_served_from_interface},
    type_ref::{TypeRefId, TypeRefKind, TypeRefStore},
};
use baml_type::{
    DeclName, Freshness, LoweringFunctionParamTy, LoweringInterface, LoweringTy, Name, ParamTy,
    compiler_aliases::{self, AliasTarget},
    interned::{ClosedTy, InferFunctionParamTy, InferTy, SpelledTy, Ty, TyVocabulary},
};
use rustc_hash::FxHashMap;

#[derive(Debug, Clone)]
pub(crate) enum ResolvedTypeDefinition<'db> {
    Source(Definition<'db>),
    Exported(Box<crate::package_interface::ExportedType>),
}

/// Everything needed to lower type syntax appearing in one file, for one
/// generic frame.
/// One unresolved written type (E0002), anchored at its `TypeRefId`.
///
/// The caller resolves the id through the source map paired with the store
/// passed to the one-shot lowering operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringDiag {
    pub type_ref: TypeRefId,
    pub kind: LoweringDiagKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoweringDiagKind {
    /// The written path resolved nowhere (E0002).
    Unresolved {
        name: Name,
        /// "Did you mean" candidates, each a fully qualified `root...` path.
        suggestions: Box<[Name]>,
    },
    /// A map key type without a `baml.Hash` implementation.
    InvalidMapKey { key: baml_type::Ty },
    /// A type error already in the shared vocabulary (projection
    /// determination, existential completeness), carried through the
    /// sink verbatim.
    Projection(Box<crate::diagnostics::TirTypeError>),
    /// Written type-argument count disagrees with the declaration
    /// (E0001's type-arity spelling).
    WrongArgCount {
        name: Name,
        expected: usize,
        got: usize,
    },
    /// A written function TYPE without a `throws` clause in a position
    /// elaboration could not legalize (E0151).
    FnTypeMissingThrows,
    /// An inference hole (`_`) in a position with nothing to infer it from.
    /// Lowering fills the error sentinel; the surface layer renders `reason`
    /// as that position's own user-facing diagnostic.
    HoleNotAllowed { reason: NoInferReason },
}

/// Why a position forbids an inference hole - the payload of
/// [`LoweringDiagKind::HoleNotAllowed`] and of [`HolePolicy::Forbidden`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoInferReason {
    /// An interface method's signature. It is a dispatch contract, so no
    /// part of it may be inferred: the only body to infer from is a default
    /// that binds no implementor (`TYPE_SYSTEM.md` Functions rule 1).
    InterfaceSignature,
    /// An `extends` bound of a `let type T extends I = …` binding: the
    /// statement checks it at run time, from the written type alone.
    TypeBinding,
    /// The subject of an associated-type projection (`(Box<_> as I).Item`):
    /// which interface declares the member is decided from the subject, so
    /// the subject cannot be left for inference.
    ProjectionBase,
}

/// Whether the types a [`LowerCtx`] lowers may contain an inference hole.
///
/// Admissibility is a property of the POSITION, so the context settles it
/// once - at the hole, where the span is - instead of every consumer
/// re-deciding it afterwards and silently ([`reject_holes`]). This is
/// rust-analyzer's `TyLoweringContext::infer_vars`: a context with no
/// inference table to draw the hole from diagnoses it and lowers it to the
/// error sentinel, rather than emitting a hole node that each caller must
/// remember to refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HolePolicy {
    /// The position has something to infer the hole from - a `let`
    /// annotation, or a `throws` clause backed by a body.
    #[default]
    Allowed,
    /// The position has nothing to infer from.
    Forbidden(NoInferReason),
}

/// Where a type reference stands - TIR's `TypePosition`. An existential
/// (value) position denotes one complete interface instantiation: omitted
/// defaulted associated types fill eagerly, and a member with neither a
/// written pin nor a default is diagnosed (Rust's E0191-analog). The head
/// of a constraint - a generic bound, an `implements`/`requires` target,
/// a projection qualifier - pins only what it writes. (TIR's third
/// variant, `ConstructorHead`, has no counterpart here: `hir_ty`'s
/// construction road types heads through `infer_object`, not this path.)
/// How many "did you mean" candidates an unresolved path reports: a
/// message, not a listing of the package.
const MAX_SUGGESTIONS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypePosition {
    Existential,
    ConstraintHead,
    /// The outer function contract supplied to the exact
    /// `reflect.Package.get_function<F>` or `find_function<F>` method. It is
    /// otherwise an existential; only an omitted OUTER `throws` differs,
    /// becoming the runtime wildcard instead of E0151 + `never` recovery.
    ExtractionContract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InnerPosition {
    Existential,
    ConstraintHead,
    /// Top-level RHS of a `type` alias declaration: behaves like
    /// [`Self::ConstraintHead`] for a direct interface head (no existential
    /// completeness required at declaration), while keeping a bare alias head
    /// (`bindings.is_empty()`) nominal so `type_alias_value` stays O(1) per
    /// alias instead of recursively unfolding predecessor chains.
    AliasRhs,
}

impl From<TypePosition> for InnerPosition {
    fn from(position: TypePosition) -> Self {
        match position {
            TypePosition::Existential | TypePosition::ExtractionContract => {
                InnerPosition::Existential
            }
            TypePosition::ConstraintHead => InnerPosition::ConstraintHead,
        }
    }
}

pub struct LowerCtx<'db> {
    /// A short-lived sink used only by the one-shot diagnostic lowering APIs.
    /// Persistent lowering contexts never retain diagnostics across stores.
    diags: Option<std::cell::RefCell<Vec<LoweringDiag>>>,
    /// The innermost `TypeRefId` currently lowering - the anchor an
    /// unresolved path reports at.
    current_ref: std::cell::Cell<Option<TypeRefId>>,
    db: &'db dyn baml_compiler2_hir::Db,
    package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns_context: Vec<Name>,
    /// The flattened generic frame, innermost params last (lookup searches
    /// in reverse so inner frames shadow outer ones).
    generic_params: Vec<ParamTy>,
    /// The concrete `Self` an enclosing impl provides (r-a's
    /// `Resolver::impl_def` self type): set for class-owned and
    /// free-impl method signatures/bodies, `None` for interface owners
    /// (there `Self` is the frame's universal slot 0, found by the
    /// param fallback first).
    self_ty: Option<LoweringTy>,
    /// The impl's written interface target when this scope is an
    /// implements-block (or free-impl) method: the qualifier `Self.Member`
    /// projects through (rustc resolves `Self::Assoc` in an impl via the
    /// impl's trait ref the same way).
    self_impl_target: Option<baml_type::Interface>,
    /// The frame's declared interface bounds (I2's param env): each
    /// param's CONJUNCTION. Projections (`T.Output`) determine their
    /// interface through these.
    bounds: FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    /// Whether `_` may appear in the types this context lowers. See
    /// [`HolePolicy`].
    holes: HolePolicy,
    /// Whether existential bounded generic interface aliases carrying both `_`
    /// holes and explicit associated-type bindings (`A<_, Item = string>`) are
    /// kept as transient `LoweringTy::Interface(alias_qtn, args, bindings)`
    /// nodes for body-annotation inference to instantiate holes once, defer
    /// `A`'s bound check, and then unfold/validate `I`'s pins.
    preserve_pinned_hole_aliases: bool,
}

/// A lowering context for type syntax written in `file`, with an empty
/// generic frame.
pub fn lower_ctx_for_file(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
) -> LowerCtx<'_> {
    let info = baml_compiler2_hir::file_package::file_package(db, file);
    let package_items = baml_compiler2_hir::package::package_items(db, info.root);
    LowerCtx {
        diags: None,
        current_ref: std::cell::Cell::new(None),
        db,
        package_items,
        ns_context: info.namespace_path,
        generic_params: Vec::new(),
        self_ty: None,
        self_impl_target: None,
        bounds: FxHashMap::default(),
        holes: HolePolicy::Allowed,
        preserve_pinned_hole_aliases: false,
    }
}

/// A lowering context over an explicit package view - the same pair the
/// file form derives from a `SourceFile`. MIR's declaration-site road
/// (its callers hold `PackageItems` + a namespace path, not always a
/// file).
pub fn lower_ctx_for_package<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns_context: Vec<Name>,
) -> LowerCtx<'db> {
    LowerCtx {
        diags: None,
        current_ref: std::cell::Cell::new(None),
        db,
        package_items,
        ns_context,
        generic_params: Vec::new(),
        self_ty: None,
        self_impl_target: None,
        bounds: FxHashMap::default(),
        holes: HolePolicy::Allowed,
        preserve_pinned_hole_aliases: false,
    }
}

impl<'db> LowerCtx<'db> {
    /// The namespace path this context resolves relative names in.
    pub fn namespace_context(&self) -> &[Name] {
        &self.ns_context
    }

    /// Record a written-vs-declared type-argument count disagreement
    /// (`enforce_arity` silently pads/truncates; the sink names it).
    fn record_arity(&self, name: &Name, got: usize, expected: usize) {
        if got == expected {
            return;
        }
        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            diags.borrow_mut().push(LoweringDiag {
                type_ref,
                kind: LoweringDiagKind::WrongArgCount {
                    name: name.clone(),
                    expected,
                    got,
                },
            });
        }
    }

    /// Record a hole this context's [`HolePolicy`] forbids. Anchored at the
    /// hole's own `TypeRefId`, so the report lands on the `_` the user wrote.
    fn record_no_infer(&self, reason: NoInferReason) {
        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            diags.borrow_mut().push(LoweringDiag {
                type_ref,
                kind: LoweringDiagKind::HoleNotAllowed { reason },
            });
        }
    }

    fn take_diagnostics(&self) -> Vec<LoweringDiag> {
        self.diags
            .as_ref()
            .map(|cell| std::mem::take(&mut *cell.borrow_mut()))
            .unwrap_or_default()
    }

    #[must_use]
    /// The in-scope rigid params (function + owner generics, `Self` in
    /// interface-owned bodies) - the overlap oracle's `vars` input.
    pub fn generic_params(&self) -> &[ParamTy] {
        &self.generic_params
    }

    #[must_use]
    pub fn with_frame(mut self, frame: Vec<ParamTy>) -> LowerCtx<'db> {
        self.generic_params = frame;
        self
    }
    /// See `LowerCtx::self_ty`.
    #[must_use]
    pub fn with_impl_target(mut self, target: Option<baml_type::Interface>) -> Self {
        self.self_impl_target = target;
        self
    }

    #[must_use]
    pub fn with_self_ty(mut self, self_ty: Option<baml_type::Ty>) -> Self {
        // Owner `Self` types are declaration-side (hole-free) plain types;
        // the widening into the lowering vocabulary is the zero-cost upcast.
        self.self_ty = self_ty.map(Into::into);
        self
    }

    #[must_use]
    pub fn with_bounds(
        mut self,
        bounds: FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    ) -> LowerCtx<'db> {
        self.bounds = bounds;
        self
    }

    /// Bound one more rigid parameter: a body's `let type T extends I = …`
    /// binding, which enters the env where its statement runs.
    pub(crate) fn add_bounds(&mut self, param: ParamTy, bounds: Vec<baml_type::Interface>) {
        self.bounds.insert(param, bounds);
    }

    /// Forbid inference holes in everything this context lowers. See
    /// [`HolePolicy`].
    #[must_use]
    pub fn with_holes_forbidden(mut self, reason: NoInferReason) -> LowerCtx<'db> {
        self.holes = HolePolicy::Forbidden(reason);
        self
    }

    // -- Span-free surface (signatures, fields, aliases) ----------------------

    pub fn lower_type_ref(&self, store: &TypeRefStore, id: TypeRefId) -> LoweringTy {
        self.lower_type_ref_at(store, id, TypePosition::Existential)
    }

    /// Lower one type-reference tree and return only the diagnostics produced
    /// by that tree. The sink cannot outlive this call, so arena-local ids can
    /// never leak into diagnostics from a later store.
    pub fn lower_type_ref_with_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        self.lower_type_ref_at_with_diagnostics(store, id, TypePosition::Existential)
    }

    /// [`Self::lower_type_ref_with_diagnostics`] at an explicit position.
    pub fn lower_type_ref_at_with_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        self.lower_type_ref_with_overlay_and_diagnostics(store, id, position, &[], self.holes)
    }

    /// [`Self::lower_type_ref`] at an explicit [`TypePosition`]. The
    /// position applies to the reference's HEAD only; nested references
    /// (generic args, union members, binding values) are existential.
    pub fn lower_type_ref_at(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> LoweringTy {
        self.lower_type_ref_with_inner_position(
            store,
            id,
            position == TypePosition::ExtractionContract,
            InnerPosition::from(position),
        )
    }

    fn lower_alias_rhs(&self, store: &TypeRefStore, id: TypeRefId) -> LoweringTy {
        self.lower_type_ref_with_inner_position(store, id, false, InnerPosition::AliasRhs)
    }

    fn lower_alias_rhs_with_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        let mut fork = self.fork_with_overlay_and_diagnostics(&[]);
        fork.holes = self.holes;
        let ty = fork.lower_alias_rhs(store, id);
        (ty, fork.take_diagnostics())
    }

    fn lower_type_ref_with_inner_position(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        extraction_contract: bool,
        position: InnerPosition,
    ) -> LoweringTy {
        let saved = self.current_ref.replace(Some(id));
        let ty = self.lower_type_ref_inner(store, id, extraction_contract, position);
        self.current_ref.set(saved);
        ty
    }

    /// Lower a type ref through the overlay and report its diagnostics. The
    /// returned diagnostics are scoped to `store` and this call only.
    pub fn lower_type_ref_with_overlay_and_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
        overlay: &[ParamTy],
        holes: HolePolicy,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        let mut fork = self.fork_with_overlay_and_diagnostics(overlay);
        fork.holes = holes;
        let ty = fork.lower_type_ref_at(store, id, position);
        (ty, fork.take_diagnostics())
    }

    /// Lower a body-position annotation through the overlay, also preserving
    /// bounded generic interface aliases that carry both `_` holes and written
    /// associated-type pins (`A<_, Item = string>`) so inference can keep the
    /// alias head for deferred bound checking before completing the interface.
    pub(crate) fn lower_body_annotation_type_ref(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        overlay: &[ParamTy],
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        let mut fork = self.fork_with_overlay_and_diagnostics(overlay);
        fork.holes = HolePolicy::Allowed;
        fork.preserve_pinned_hole_aliases = true;
        let ty = fork.lower_type_ref_at(store, id, TypePosition::Existential);
        (ty, fork.take_diagnostics())
    }

    /// [`Self::lower_type_path`] through the same body-local overlay.
    pub fn lower_type_path_with_overlay(
        &self,
        head: PathHead,
        segments: &[Name],
        overlay: &[ParamTy],
    ) -> LoweringTy {
        if overlay.is_empty() {
            return self.lower_type_path(head, segments);
        }
        let fork = self.fork_with_overlay(overlay);
        let ty = fork.lower_type_path(head, segments);
        self.merge_fork_diagnostics(&fork);
        ty
    }

    fn fork_with_overlay(&self, overlay: &[ParamTy]) -> LowerCtx<'db> {
        let mut generic_params = self.generic_params.clone();
        generic_params.extend_from_slice(overlay);
        LowerCtx {
            diags: self
                .diags
                .as_ref()
                .map(|_| std::cell::RefCell::new(Vec::new())),
            current_ref: std::cell::Cell::new(None),
            db: self.db,
            package_items: self.package_items,
            ns_context: self.ns_context.clone(),
            generic_params,
            self_ty: self.self_ty.clone(),
            self_impl_target: self.self_impl_target.clone(),
            bounds: self.bounds.clone(),
            holes: self.holes,
            preserve_pinned_hole_aliases: self.preserve_pinned_hole_aliases,
        }
    }

    fn fork_with_overlay_and_diagnostics(&self, overlay: &[ParamTy]) -> LowerCtx<'db> {
        let mut fork = self.fork_with_overlay(overlay);
        fork.diags = Some(std::cell::RefCell::new(Vec::new()));
        fork
    }

    fn merge_fork_diagnostics(&self, fork: &LowerCtx<'db>) {
        if let Some(diags) = &self.diags {
            diags.borrow_mut().extend(fork.take_diagnostics());
        }
    }

    fn lower_type_ref_inner(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        extraction_contract: bool,
        position: InnerPosition,
    ) -> LoweringTy {
        match &store[id].kind {
            TypeRefKind::Int => LoweringTy::int(),
            TypeRefKind::Bigint => LoweringTy::Bigint,
            TypeRefKind::Float => LoweringTy::float(),
            TypeRefKind::String => LoweringTy::string(),
            TypeRefKind::Bool => LoweringTy::bool(),
            TypeRefKind::Null(_) => LoweringTy::null(),
            TypeRefKind::Never => LoweringTy::never(),
            TypeRefKind::Uint8Array => LoweringTy::Uint8Array,
            TypeRefKind::Unknown => LoweringTy::Unknown,
            TypeRefKind::Type => LoweringTy::Type,
            TypeRefKind::Optional { inner } => {
                LoweringTy::optional(self.lower_type_ref(store, *inner))
            }
            TypeRefKind::List { inner } => LoweringTy::list(self.lower_type_ref(store, *inner)),
            TypeRefKind::Map { key, value } => LoweringTy::Map {
                key: Box::new(self.lower_type_ref(store, *key)),
                value: Box::new(self.lower_type_ref(store, *value)),
            },
            TypeRefKind::Union { variants } => LoweringTy::union(
                variants
                    .iter()
                    .map(|variant| self.lower_type_ref(store, *variant)),
            ),
            TypeRefKind::Tuple { elements } => LoweringTy::Tuple(
                elements
                    .iter()
                    .map(|element| self.lower_type_ref(store, *element))
                    .collect(),
            ),
            TypeRefKind::Literal { value } => {
                LoweringTy::Literal(value.clone(), Freshness::Regular)
            }
            TypeRefKind::Function {
                params,
                ret,
                throws,
            } => LoweringTy::Function {
                params: params
                    .iter()
                    .map(|param| LoweringFunctionParamTy {
                        name: param.name.clone(),
                        ty: self.lower_type_ref(store, param.ty),
                        mode: if param.optional {
                            baml_type::FunctionParamMode::Optional
                        } else {
                            baml_type::FunctionParamMode::Required
                        },
                    })
                    .collect(),
                ret: Box::new(self.lower_type_ref(store, *ret)),
                // Elaboration rewrites every legal omitted throws into a
                // synthetic effect param; a survivor here is the ILLEGAL
                // position - it recovers as `never` (mirroring TIR) and
                // the sink names it (E0151).
                throws: throws
                    .map(|throws| self.lower_type_ref(store, throws))
                    .unwrap_or_else(|| {
                        if extraction_contract {
                            return LoweringTy::Unknown;
                        }
                        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get())
                        {
                            diags.borrow_mut().push(LoweringDiag {
                                type_ref,
                                kind: LoweringDiagKind::FnTypeMissingThrows,
                            });
                        }
                        LoweringTy::never()
                    })
                    .into(),
            },
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => {
                let args: Vec<LoweringTy> = generic_args
                    .iter()
                    .map(|arg| self.lower_type_ref(store, *arg))
                    .collect();
                let bindings: Vec<(Name, LoweringTy)> = associated_type_bindings
                    .iter()
                    .map(|binding| (binding.name.clone(), self.lower_type_ref(store, binding.ty)))
                    .collect();
                let head = self.type_path_head(path.origin(), path);
                self.lower_path(head, path, args, bindings, position)
            }
            // A projection node: `T.Output` / `(T as I).Output`. The
            // qualifying interface is the written one, or determined from
            // the base's bound conjunction (the unique bound declaring the
            // member). Reduction stays with the fact oracle (I5); lowering
            // just builds the node - the pure-lowering discipline.
            TypeRefKind::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => {
                let base_ty = self.lower_type_ref(store, *base);
                // The `Self`-rooted fast path keeps the impl-target
                // qualifier road (an implements-block method's
                // `Self.Member` projects through the block's WRITTEN
                // interface target).
                if interface.is_none()
                    && let Some(head) = self.projection_interface_for(&base_ty, member)
                {
                    return LoweringTy::AssociatedTypeProjection {
                        base: Box::new(base_ty),
                        interface: Box::new(head),
                        member: member.clone(),
                    };
                }
                // The qualifier names the interface to project *through* -
                // a constraint shape, not an existential value: written
                // pins participate in validating the projection, unwritten
                // members are neither demanded nor default-filled.
                let explicit = interface.map(|interface| {
                    self.lower_type_ref_at(store, interface, TypePosition::ConstraintHead)
                });
                // Determination needs closed shapes: a hole in the base or the
                // qualifier cannot name an interface. Narrow, and route the
                // failure through the projection's own unresolved diagnostic
                // rather than a panic (the pre-split code materialized the
                // hole and died in the plain algebra).
                let base_plain = baml_type::Ty::try_from(&base_ty);
                let explicit_plain = explicit.as_ref().map(baml_type::Ty::try_from).transpose();
                match (base_plain, explicit_plain) {
                    (Ok(base), Ok(explicit)) => {
                        let lowered = crate::interfaces::lower_projection(
                            self.db,
                            self.package_items.root,
                            &self.plain_bounds_env(),
                            base,
                            explicit,
                            member.clone(),
                        );
                        self.record_type_errors(lowered.diagnostics);
                        lowered.ty.as_lowering_ty().clone()
                    }
                    _ => {
                        self.record_no_infer(NoInferReason::ProjectionBase);
                        LoweringTy::error()
                    }
                }
            }
            // `_` lowers to the hole node WHERE THE POSITION CAN FILL IT
            // (inference instantiates a fresh table variable; a partial
            // `throws` clause opens to its body's effect). Where it cannot,
            // the context says so and the hole becomes the error sentinel
            // right here, with its own span - rust-analyzer's
            // `TyLoweringContext::next_ty_var`, which pushes
            // `InferVarsNotAllowed` and yields `error` rather than handing a
            // hole to a consumer that must remember to refuse it.
            TypeRefKind::Infer => match self.holes {
                HolePolicy::Allowed => LoweringTy::infer(),
                HolePolicy::Forbidden(reason) => {
                    self.record_no_infer(reason);
                    LoweringTy::error()
                }
            },
            // `Missing` is an omitted annotation and `Error` an unparsable
            // one: the parse reported both.
            TypeRefKind::Error | TypeRefKind::Missing => LoweringTy::error(),
        }
    }

    /// Resolve a projection's PREFIX as a written type path, with the
    /// sink muted (an unresolvable prefix is not a diagnostic here - the
    /// caller falls through to the ordinary unresolved-path report).
    /// `None` for prefixes that do not name a type, and for enum heads
    /// (an enum's dotted member is a variant, already given first
    /// refusal). Lowered through the full path cascade - so a prefix
    /// that is itself a projection (`IntHolder.Item` of
    /// `IntHolder.Item.Inner`) resolves recursively - at `ConstraintHead`:
    /// an interface-named prefix reaches the caller's projection-base
    /// rejection intact instead of tripping the existential completeness
    /// check first.
    fn probe_projection_prefix(&self, head: PathHead, prefix: &[Name]) -> Option<LoweringTy> {
        let resolved = self.resolve_type(head, prefix);
        if matches!(
            resolved,
            Some(ResolvedTypeDefinition::Source(Definition::Enum(_)))
        ) || matches!(
            resolved,
            Some(ResolvedTypeDefinition::Exported(ref exported))
                if matches!(exported.as_ref(), crate::package_interface::ExportedType::Enum { .. })
        ) {
            return None;
        }
        let saved = self.diags.as_ref().map(|d| d.borrow().len());
        let ty = self.lower_path(
            head,
            prefix,
            Vec::new(),
            Vec::new(),
            InnerPosition::ConstraintHead,
        );
        let clean = match (&self.diags, saved) {
            (Some(diags), Some(saved)) => {
                let mut diags = diags.borrow_mut();
                let clean = diags.len() == saved;
                diags.truncate(saved);
                clean
            }
            _ => true,
        };
        (clean && !ty.contains_error()).then_some(ty)
    }

    /// The frame's bound env as the constraint map the projection
    /// determination judges through — the bounds' own (plain) vocabulary.
    fn plain_bounds_env(&self) -> rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>> {
        self.bounds.clone()
    }

    /// Record projection-determination diagnostics through the sink at the
    /// current ref.
    fn record_type_errors(&self, errors: Vec<crate::diagnostics::TirTypeError>) {
        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            for error in errors {
                diags.borrow_mut().push(LoweringDiag {
                    type_ref,
                    kind: LoweringDiagKind::Projection(Box::new(error)),
                });
            }
        }
    }

    /// The interface a bare projection (`T.Output`) resolves through: for
    /// a type-var base, the UNIQUE bound in its conjunction whose
    /// interface declares `member` (none, or several, is `Error` with its
    /// diagnostic); for an interface-existential base, itself.
    fn projection_interface_for(
        &self,
        base: &LoweringTy,
        member: &Name,
    ) -> Option<LoweringInterface> {
        let declares = |name: &DeclName| {
            crate::interfaces::interface_declares_member(
                self.db,
                name,
                member,
                crate::interfaces::MemberNamespace::Type,
            )
        };
        // The bound conjunctions and the impl target are declaration-side
        // (hole-free) plain constraints; the chosen one widens into the
        // lowering vocabulary at the return.
        let materialize = |target: &baml_type::Interface| {
            LoweringInterface::new(
                target.name.clone(),
                target.generics.iter().map(Into::into).collect(),
                target
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), ty.into()))
                    .collect(),
            )
        };
        match base {
            LoweringTy::TypeVar(param) => {
                let candidates: Vec<&baml_type::Interface> = self
                    .bounds
                    .get(param)
                    .map(|bounds| {
                        bounds
                            .iter()
                            .filter(|bound| declares(&bound.name))
                            .collect()
                    })
                    .unwrap_or_default();
                match candidates.as_slice() {
                    [only] => Some(materialize(only)),
                    _ => None,
                }
            }
            LoweringTy::Interface(name, args, pins) => declares(name)
                .then(|| LoweringInterface::new(name.clone(), args.clone(), pins.clone())),
            // A chained step (`T.Item.Sub`): the previous member's
            // declared bound (`type Item extends J`), realized at its
            // qualifier, is what declares the next member. Realization is
            // an interned-oracle question, so the closed parts narrow at
            // the seam; a hole anywhere in the chain simply fails to
            // determine (the ordinary fall-through).
            LoweringTy::AssociatedTypeProjection {
                base: prev_base,
                interface,
                member: prev_member,
                ..
            } => {
                let target = baml_type::Interface::try_from(interface.as_ref().clone()).ok()?;
                let prev_base = baml_type::Ty::try_from(prev_base.as_ref()).ok()?;
                let bound = crate::impls::realized_assoc_bound_plain(
                    self.db,
                    &target,
                    &prev_base,
                    prev_member,
                )?;
                match &bound {
                    baml_type::Ty::Interface(name, args, pins) => declares(name).then(|| {
                        materialize(&baml_type::Interface::new(
                            name.clone(),
                            args.clone(),
                            pins.clone(),
                        ))
                    }),
                    _ => None,
                }
            }
            // A concrete impl subject: `Self.Member` in an implements
            // block projects through the impl's WRITTEN interface target
            // when that target declares the member; the registry's
            // resolved pin reduces it from there.
            _ if Some(base) == self.self_ty.as_ref() => self
                .self_impl_target
                .as_ref()
                .filter(|target| declares(&target.name))
                .map(materialize),
            _ => None,
        }
    }

    // -- Path resolution -------------------------------------------------------

    /// Lowers a resolved (or fallback-resolved) type path. Mirrors TIR's
    /// `lower_path` dispatch and its failure fallbacks: in-scope type var,
    /// then enum-variant reading, then `Error`. `head` is HIR's reading of
    /// the first segment ([`PathHead`]); a lexical type name (a generic
    /// parameter, `Self`) shadows it, as a binding shadows it in a body.
    fn lower_path(
        &self,
        head: PathHead,
        segments: &[Name],
        args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        let short = segments.last().expect("type paths are never empty");

        // Lexical generic names (including a body-local overlay appended to
        // the frame) shadow nominal type definitions, as in Rust: a path
        // rooted in such a name is a projection off the type variable,
        // whatever follows — never a package or namespace path with the same
        // spelling, and never a generic instantiation (a projection takes no
        // arguments; written ones are an arity error). Associated types are
        // NOT in the frame and have no bare spelling: a reference must be
        // written `Self.X` (the projection road below), so a bare
        // associated-type name falls through to ordinary resolution and
        // diagnoses unresolved. Nothing shadows a package the compiler named
        // by identity.
        let generic_head = match head {
            PathHead::Lang(_) => None,
            PathHead::Package(_) | PathHead::Plain => self
                .generic_params
                .iter()
                .rev()
                .find(|param| param.name() == &segments[0]),
        };
        if segments.len() == 1
            && let Some(param) = generic_head
        {
            return LoweringTy::TypeVar(param.clone());
        }
        if segments.len() > 1
            && let Some(param) = generic_head
        {
            if !args.is_empty() || !bindings.is_empty() {
                self.record_arity(short, args.len() + bindings.len(), 0);
            }
            let mut ty = LoweringTy::TypeVar(param.clone());
            for member in &segments[1..] {
                if let Some(interface) = self.projection_interface_for(&ty, member) {
                    ty = LoweringTy::AssociatedTypeProjection {
                        base: Box::new(ty),
                        interface: Box::new(interface),
                        member: member.clone(),
                    };
                    continue;
                }
                // A chained projection over a hole-carrying prefix cannot
                // determine (same contract as the inner projection arm).
                let Ok(ty_plain) = baml_type::Ty::try_from(&ty) else {
                    self.record_no_infer(NoInferReason::ProjectionBase);
                    return LoweringTy::error();
                };
                let lowered = crate::interfaces::lower_projection(
                    self.db,
                    self.package_items.root,
                    &self.plain_bounds_env(),
                    ty_plain,
                    None,
                    member.clone(),
                );
                self.record_type_errors(lowered.diagnostics);
                ty = lowered.ty.as_lowering_ty().clone();
                if matches!(ty, LoweringTy::Error) {
                    return ty;
                }
            }
            return ty;
        }

        if let Some(def) = self.resolve_type(head, segments) {
            return match def {
                ResolvedTypeDefinition::Source(def) => {
                    self.lower_definition(def, short, args, bindings, position)
                }
                ResolvedTypeDefinition::Exported(exported) => {
                    self.lower_exported_type(*exported, short, args, bindings, position)
                }
            };
        }

        // Fallback 1: bare `Self` under a concrete impl owner (r-a's
        // resolver-provided self type). A lexical generic name was read
        // above, before any item; interface frames never reach here -
        // their `Self` is a param.
        if segments.len() == 1
            && segments[0].as_str() == "Self"
            && let Some(self_ty) = &self.self_ty
        {
            return self_ty.clone();
        }

        // Fallback 2: `Enum.Variant` read as a literal type.
        if segments.len() >= 2
            && args.is_empty()
            && bindings.is_empty()
            && let Some(enum_def) = self.resolve_type(head, &segments[..segments.len() - 1])
        {
            let enum_qtn = match enum_def {
                ResolvedTypeDefinition::Source(Definition::Enum(enum_loc)) => {
                    let enum_data = baml_compiler2_hir::item_data::enum_data(self.db, enum_loc);
                    enum_data
                        .variants
                        .iter()
                        .any(|variant| &variant.name == short)
                        .then(|| {
                            self.qualify(Definition::Enum(enum_loc), &segments[segments.len() - 2])
                        })
                }
                ResolvedTypeDefinition::Exported(exported) => match *exported {
                    crate::package_interface::ExportedType::Enum { qtn, variants, .. } => variants
                        .iter()
                        .any(|variant| variant == short)
                        .then_some(qtn),
                    _ => None,
                },
                ResolvedTypeDefinition::Source(_) => None,
            };
            if let Some(qtn) = enum_qtn {
                return LoweringTy::EnumVariant(qtn, short.clone());
            }
        }

        // Fallback 3: an associated projection written as a dotted path
        // (`T.Item`, `Self.Item`, chained `T.Item.Sub`): the head names
        // an in-scope generic param (`Self` is an interface frame's slot
        // 0), and each further segment projects through the interface its
        // base determines (the unique declaring bound; a chained step
        // resolves through the previous member's declared bound).
        let projection_head = || {
            if let Some(param) = self
                .generic_params
                .iter()
                .rev()
                .find(|param| param.name() == &segments[0])
            {
                return Some(LoweringTy::TypeVar(param.clone()));
            }
            // `Self.Member` under a concrete impl owner: the head is the
            // subject itself; `projection_interface_for`'s concrete-Self
            // arm supplies the impl target as qualifier.
            if segments[0].as_str() == "Self" {
                return self.self_ty.clone();
            }
            None
        };
        if segments.len() > 1 && args.is_empty() && bindings.is_empty() {
            if let Some(head) = projection_head() {
                let mut ty = head;
                for member in &segments[1..] {
                    // The impl-target qualifier road first (`Self.Member`
                    // inside an implements block), then the full
                    // determination (bound conjunctions, requires
                    // closures, chained declared bounds).
                    if let Some(interface) = self.projection_interface_for(&ty, member) {
                        ty = LoweringTy::AssociatedTypeProjection {
                            base: Box::new(ty),
                            interface: Box::new(interface),
                            member: member.clone(),
                        };
                        continue;
                    }
                    let Ok(ty_plain) = baml_type::Ty::try_from(&ty) else {
                        self.record_no_infer(NoInferReason::ProjectionBase);
                        return LoweringTy::error();
                    };
                    let lowered = crate::interfaces::lower_projection(
                        self.db,
                        self.package_items.root,
                        &self.plain_bounds_env(),
                        ty_plain,
                        None,
                        member.clone(),
                    );
                    self.record_type_errors(lowered.diagnostics);
                    ty = lowered.ty.as_lowering_ty().clone();
                    if matches!(ty, LoweringTy::Error) {
                        return ty;
                    }
                }
                return ty;
            }
            // Type-headed prefix (`ArrayIterator.Element`, and the
            // rejected interface-as-base `Iterator.Element` - Rust's
            // E0223): the prefix resolves as an ordinary type path after
            // enum variants had first refusal. Probed with the sink
            // muted so an unresolvable prefix falls through to the
            // ordinary unresolved-path report below.
            if let Some(prefix_ty) =
                self.probe_projection_prefix(head, &segments[..segments.len() - 1])
            {
                let member = segments.last().expect("checked len > 1");
                // A hole-carrying prefix cannot host a member projection;
                // degrade to `Error` inside the prefix (the ordinary
                // determination failure diagnostics still apply).
                let head_plain = reject_holes(&prefix_ty);
                if let Some(iface_qtn) = crate::interfaces::interface_base_without_member_pin(
                    self.db,
                    &head_plain,
                    member,
                ) {
                    self.record_type_errors(vec![
                        crate::diagnostics::TirTypeError::InterfaceProjectionBase {
                            interface: iface_qtn,
                            member: member.clone(),
                        },
                    ]);
                    return LoweringTy::error();
                }
                let lowered = crate::interfaces::lower_projection(
                    self.db,
                    self.package_items.root,
                    &self.plain_bounds_env(),
                    head_plain,
                    None,
                    member.clone(),
                );
                self.record_type_errors(lowered.diagnostics);
                return lowered.ty.as_lowering_ty().clone();
            }
        }

        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            diags.borrow_mut().push(LoweringDiag {
                type_ref,
                kind: LoweringDiagKind::Unresolved {
                    name: Name::new(
                        segments
                            .iter()
                            .map(Name::as_str)
                            .collect::<Vec<_>>()
                            .join("."),
                    ),
                    suggestions: self.type_suggestions(segments),
                },
            });
        }
        if let Some(package) = self.package_shadowed_by_item(head, segments) {
            self.record_type_errors(vec![crate::diagnostics::TirTypeError::ItemShadowsPackage {
                name: package,
            }]);
        }
        LoweringTy::error()
    }

    /// "Did you mean" candidates for an unresolved type path: every
    /// namespace of this package that declares the item and whose path ends
    /// with the namespaces written, spelled as its fully qualified `root...`
    /// path. For a bare name that is every namespace declaring it; for
    /// `sub.Item` it is the `root.….sub.Item` the path would have to be
    /// written as.
    pub(crate) fn type_suggestions(&self, segments: &[Name]) -> Box<[Name]> {
        self.qualified_suggestions(segments, |items, item| items.types.contains_key(item))
    }

    /// [`Self::type_suggestions`] for an unresolved QUALIFIED value path
    /// (`sub.make`): the `root.….sub.make` it would have to be written as.
    /// A path whose item no namespace declares may name a member of a type
    /// instead (`sub.Kind.A`, `sub.Cls.make`): then the longest prefix that
    /// is a type path is suggested, with the members written after it. A
    /// bare name gets none — a misspelled local is the likelier mistake, and
    /// listing every namespace that declares the name would bury it.
    pub(crate) fn value_suggestions(&self, segments: &[Name]) -> Box<[Name]> {
        if segments.len() < 2 {
            return Box::new([]);
        }
        let direct =
            self.qualified_suggestions(segments, |items, item| items.values.contains_key(item));
        if !direct.is_empty() {
            return direct;
        }
        (2..segments.len())
            .rev()
            .map(|split| segments.split_at(split))
            .find_map(|(type_path, members)| {
                let types = self.type_suggestions(type_path);
                (!types.is_empty()).then(|| {
                    types
                        .iter()
                        .map(|ty| {
                            Name::new(
                                std::iter::once(ty.as_str())
                                    .chain(members.iter().map(Name::as_str))
                                    .collect::<Vec<_>>()
                                    .join("."),
                            )
                        })
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// The fully qualified `root.…` path of every namespace of this package
    /// that `declares` the path's item and whose own path ends with the
    /// namespaces written — the first [`MAX_SUGGESTIONS`] of them. The
    /// namespace the path would have named had it been read relative to the
    /// writer's (the reading this language does not have) comes first; the
    /// rest are sorted.
    fn qualified_suggestions(
        &self,
        segments: &[Name],
        declares: impl Fn(&baml_compiler2_hir::namespace::NamespaceItems<'db>, &Name) -> bool,
    ) -> Box<[Name]> {
        let Some((item, written_ns)) = segments.split_last() else {
            return Box::new([]);
        };
        let relative: Vec<&Name> = self.ns_context.iter().chain(written_ns).collect();
        let mut candidates: Vec<(bool, &[Name])> = self
            .package_items
            .namespaces
            .iter()
            .filter(|(ns_path, ns_items)| ns_path.ends_with(written_ns) && declares(ns_items, item))
            .map(|(ns_path, _)| {
                (
                    !ns_path.iter().eq(relative.iter().copied()),
                    ns_path.as_slice(),
                )
            })
            .collect();
        candidates.sort();
        candidates.truncate(MAX_SUGGESTIONS);
        candidates
            .into_iter()
            .map(|(_, ns_path)| {
                Name::new(
                    std::iter::once("root")
                        .chain(ns_path.iter().map(Name::as_str))
                        .chain(std::iter::once(item.as_str()))
                        .collect::<Vec<_>>()
                        .join("."),
                )
            })
            .collect()
    }

    fn lower_definition(
        &self,
        def: Definition<'db>,
        short: &Name,
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        match def {
            Definition::Class(class_loc) => {
                let data = baml_compiler2_hir::item_data::class_data(self.db, class_loc);
                self.record_arity(short, args.len(), data.generic_params.len());
                enforce_arity(&mut args, data.generic_params.len());
                let qtn = self.qualify(def, short);
                class_lowering_ty(baml_compiler2_hir::package::lang_roots(self.db), qtn, args)
            }
            Definition::Interface(interface_loc) => {
                let data = baml_compiler2_hir::item_data::interface_data(self.db, interface_loc);
                self.record_arity(short, args.len(), data.generic_params.len());
                enforce_arity(&mut args, data.generic_params.len());
                let qtn = self.qualify(def, short);
                let declared: Vec<Name> = data
                    .associated_types
                    .iter()
                    .map(|assoc| assoc.name.clone())
                    .collect();
                let bindings =
                    self.lower_interface_pins(&qtn, &args, &declared, bindings, position, || {
                        let iface_params = interface_declared_params(self.db, interface_loc);
                        let self_param = interface_frame(self.db, interface_loc)
                            .into_iter()
                            .next()
                            .expect("interface frame starts with Self");
                        let assocs = data
                            .associated_types
                            .iter()
                            .map(|assoc| {
                                let default = crate::interfaces::interface_associated_type_default(
                                    self.db,
                                    interface_loc,
                                    assoc.name.clone(),
                                )
                                .map(|(d, _)| d);
                                (assoc.name.clone(), default)
                            })
                            .collect();
                        (self_param, iface_params, assocs)
                    });
                LoweringTy::Interface(qtn, args.into(), bindings.into())
            }
            Definition::Enum(_) => LoweringTy::Enum(self.qualify(def, short)),
            // Aliases stay nominal at lowering (unfolding interface aliases so
            // `implements`, `extends`, and `Iter<Item = int>` forward cleanly).
            Definition::TypeAlias(alias_loc) => {
                let qtn = self.qualify(def, short);
                let params = type_alias_generic_frame(self.db, alias_loc);
                self.lower_type_alias_use(qtn, short, &params, args, bindings, position)
            }
            // Value-namespace definitions are not types.
            Definition::Function(_) | Definition::Let(_) => LoweringTy::error(),
        }
    }

    fn lower_exported_type(
        &self,
        exported: crate::package_interface::ExportedType,
        short: &Name,
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        use crate::package_interface::ExportedType;
        match exported {
            ExportedType::Class {
                qtn,
                generic_params,
                ..
            } => {
                self.record_arity(short, args.len(), generic_params.len());
                enforce_arity(&mut args, generic_params.len());
                // Through `class_lowering_ty`, exactly like the source-backed
                // lane: the builtin bridgings (B-1080 carriers,
                // `baml.future.Future`) are a property of the SPELLING, so a
                // mounted `baml` must lower it identically to a source-visible
                // one.
                class_lowering_ty(baml_compiler2_hir::package::lang_roots(self.db), qtn, args)
            }
            ExportedType::Enum { qtn, .. } => {
                self.record_arity(short, args.len(), 0);
                self.reject_non_interface_bindings(bindings);
                LoweringTy::Enum(qtn)
            }
            ExportedType::TypeAlias {
                qtn,
                generic_params,
                ..
            } => self.lower_type_alias_use(qtn, short, &generic_params, args, bindings, position),
            ExportedType::Interface {
                qtn,
                self_param,
                generic_params,
                associated_types,
                ..
            } => {
                self.record_arity(short, args.len(), generic_params.len());
                enforce_arity(&mut args, generic_params.len());
                let declared: Vec<Name> = associated_types
                    .iter()
                    .map(|assoc| assoc.name.clone())
                    .collect();
                let checked =
                    self.lower_interface_pins(&qtn, &args, &declared, bindings, position, || {
                        let assocs = associated_types
                            .iter()
                            .map(|assoc| (assoc.name.clone(), assoc.default.clone()))
                            .collect();
                        (self_param.clone(), generic_params.clone(), assocs)
                    });
                LoweringTy::Interface(qtn, args.into_boxed_slice(), checked.into_boxed_slice())
            }
        }
    }

    /// Validates written associated-type pins and, in existential position,
    /// fills defaulted members and diagnoses missing required ones.
    /// `load_existential_meta` is only called when existential completion runs.
    fn lower_interface_pins(
        &self,
        qtn: &DeclName,
        args: &[LoweringTy],
        declared: &[Name],
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
        load_existential_meta: impl FnOnce() -> (
            ParamTy,
            Vec<ParamTy>,
            Vec<(Name, Option<baml_type::Ty>)>,
        ),
    ) -> Vec<(Name, LoweringTy)> {
        let mut errors = Vec::new();
        let mut pins = validate_interface_pins(qtn, declared, bindings, &mut errors);
        if self.diags.is_some() && position != InnerPosition::ConstraintHead && !pins.is_empty() {
            let plain_args: Vec<baml_type::Ty> = args.iter().map(reject_holes).collect();
            let plain_pins: Vec<(Name, baml_type::Ty)> = pins
                .iter()
                .filter(|(_, ty)| !ty.contains_hole() && !ty.contains_error())
                .map(|(name, ty)| (name.clone(), reject_holes(ty)))
                .collect();
            if !plain_pins.is_empty() {
                let lowered =
                    baml_type::Ty::Interface(qtn.clone(), plain_args.into(), plain_pins.into());
                errors.extend(bound_binding_violations(self.db, &lowered));
            }
        }
        if position == InnerPosition::Existential && !declared.is_empty() {
            let defer_for_holes = self.preserve_pinned_hole_aliases
                && (args.iter().any(LoweringTy::contains_hole)
                    || pins.iter().any(|(_, ty)| ty.contains_hole()))
                && declared
                    .iter()
                    .any(|name| !pins.iter().any(|(n, _)| n == name));
            if defer_for_holes {
                pins.sort_by(|(a, _), (b, _)| a.cmp(b));
            } else {
                let (self_param, generic_params, assocs) = load_existential_meta();
                let plain_args: Vec<baml_type::Ty> = args.iter().map(reject_holes).collect();
                complete_existential_pins(
                    qtn,
                    &assocs,
                    &mut pins,
                    LoweringTy::error,
                    |default, so_far| {
                        let self_ty = baml_type::Ty::Interface(
                            qtn.clone(),
                            plain_args.clone().into(),
                            so_far
                                .iter()
                                .map(|(name, ty)| (name.clone(), reject_holes(ty)))
                                .collect(),
                        );
                        crate::interfaces::realize_associated_default(
                            default,
                            &generic_params,
                            &plain_args,
                            &self_param,
                            &self_ty,
                        )
                        .into()
                    },
                    &mut errors,
                );
            }
        } else {
            pins.sort_by(|(a, _), (b, _)| a.cmp(b));
        }
        self.record_type_errors(errors);
        pins
    }

    fn lower_type_alias_use(
        &self,
        qtn: DeclName,
        short: &Name,
        alias_params: &[ParamTy],
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        self.record_arity(short, args.len(), alias_params.len());
        enforce_arity(&mut args, alias_params.len());

        // Inside a type alias's own top-level RHS (`type A<T> = B<T>`), keep a
        // bare alias head nominal when there are no explicit associated-type
        // bindings to attach. This keeps `type_alias_value` O(1) per alias
        // instead of recursively unfolding predecessor chains.
        if position == InnerPosition::AliasRhs && bindings.is_empty() {
            return if alias_params.is_empty() {
                LoweringTy::TypeAlias(qtn)
            } else {
                LoweringTy::GenericTypeAlias(qtn, args.into())
            };
        }

        // When an existential generic alias carries `_` holes (e.g.
        // `let x: A<_> = v` or `let x: A<_, Item = string> = v` where
        // `type A<T extends Marker> = I<T>` or `type A<T> = I<T>` with
        // defaulted `type Item = T`), keep the alias head intact in body
        // annotations (and whenever `A` has generic bounds) so inference mints
        // one `InferVar` per hole before unfolding, completing defaulted
        // associated-type pins, and enforcing `A`'s declared bounds. When
        // explicit associated-type bindings are present in a body annotation,
        // carry them on a transient `LoweringTy::Interface(alias_qtn, args,
        // bindings)` node that body-annotation completion unfolds and validates
        // immediately after hole instantiation.
        let preserve_hole_alias = position == InnerPosition::Existential
            && !alias_params.is_empty()
            && args.iter().any(LoweringTy::contains_hole)
            && (alias_has_generic_bounds(self.db, &qtn) || self.preserve_pinned_hole_aliases);
        let preserve_unpinned_hole_alias = preserve_hole_alias && bindings.is_empty();
        let preserve_pinned_hole_alias =
            preserve_hole_alias && !bindings.is_empty() && self.preserve_pinned_hole_aliases;

        let bare_existential = position == InnerPosition::Existential
            && alias_params.is_empty()
            && bindings.is_empty();

        if !preserve_unpinned_hole_alias
            && let Some((iface_qtn, iface_args, mut existing_pins)) =
                unfold_alias_to_interface(self.db, &qtn, &args)
            && (!bare_existential || interface_has_associated_types(self.db, &iface_qtn))
        {
            if preserve_pinned_hole_alias {
                return LoweringTy::Interface(qtn, args.into(), bindings.into());
            }
            // An interface alias unfolds here (so `implements`, `extends`,
            // `Iter<Item = int>`, and bare existential aliases to interfaces
            // with associated types see the target interface). Check the
            // alias's own declared bounds before its head vanishes.
            if self.diags.is_some()
                && !alias_params.is_empty()
                && !args.iter().any(LoweringTy::contains_hole)
            {
                let alias_ty = LoweringTy::GenericTypeAlias(qtn.clone(), args.clone().into());
                let errors = crate::interfaces::type_generic_bound_errors(
                    self.db,
                    &self.plain_bounds_env(),
                    &alias_ty,
                );
                self.record_type_errors(errors);
            }
            existing_pins.extend(bindings);
            if let Some(Definition::Interface(iface_loc)) =
                crate::facts::definition_of(self.db, &iface_qtn)
            {
                return self.lower_definition(
                    Definition::Interface(iface_loc),
                    iface_qtn.name(),
                    iface_args,
                    existing_pins,
                    position,
                );
            }
            if let Some(exported) = crate::package_interface::mounted_type_row(self.db, &iface_qtn)
                && matches!(
                    exported,
                    crate::package_interface::ExportedType::Interface { .. }
                )
            {
                return self.lower_exported_type(
                    exported.clone(),
                    iface_qtn.name(),
                    iface_args,
                    existing_pins,
                    position,
                );
            }
            existing_pins.sort_by(|(a, _), (b, _)| a.cmp(b));
            return LoweringTy::Interface(iface_qtn, iface_args.into(), existing_pins.into());
        }

        if !bindings.is_empty() {
            self.reject_non_interface_bindings(bindings);
        }
        if alias_params.is_empty() {
            LoweringTy::TypeAlias(qtn)
        } else {
            LoweringTy::GenericTypeAlias(qtn, args.into())
        }
    }

    fn reject_non_interface_bindings(&self, bindings: Vec<(Name, LoweringTy)>) {
        for (name, _) in bindings {
            self.record_type_errors(vec![crate::diagnostics::TirTypeError::UnresolvedType {
                name,
                suggestions: Box::new([]),
            }]);
        }
    }

    /// HIR's reading of a WRITTEN type path's first segment
    /// ([`baml_compiler2_hir::package::path_head`]), for the paths that have
    /// no recorded head: pattern classes, paths the checker spells itself.
    pub fn path_head(&self, segments: &[Name]) -> PathHead {
        baml_compiler2_hir::package::path_head(
            self.db,
            self.package_items.root,
            &self.ns_context,
            segments,
        )
    }

    /// The lexical generic parameter named `name`, innermost frame first:
    /// the names that shadow every item in a type position.
    pub(crate) fn lexical_generic(&self, name: &Name) -> Option<&ParamTy> {
        self.generic_params
            .iter()
            .rev()
            .find(|param| param.name() == name)
    }

    /// The package `segments` would have started at, had an item of this
    /// namespace not claimed its head: `Some` exactly when `head` is plain
    /// for that reason. The item is what the path reads; the package is
    /// unreachable by that name from here (`TYPE_SYSTEM.md` § Declarations,
    /// Packages, and Names) — what a diagnostic about the path should say.
    pub(crate) fn package_shadowed_by_item(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<Name> {
        match (head, segments) {
            (PathHead::Plain, [first, _, ..])
                if baml_compiler2_hir::namespace::namespace_declares(
                    self.db,
                    self.package_items.root,
                    &self.ns_context,
                    first,
                ) && baml_compiler2_hir::package::path_package(
                    self.db,
                    self.package_items.root,
                    first,
                )
                .is_some() =>
            {
                Some(first.clone())
            }
            _ => None,
        }
    }

    /// HIR's reading of a type path's first segment as `origin` says it was
    /// written ([`baml_compiler2_hir::package::path_head_for`]): annotations
    /// and constructor heads carry their origin with them.
    pub fn type_path_head(&self, origin: baml_base::PathOrigin, segments: &[Name]) -> PathHead {
        baml_compiler2_hir::package::path_head_for(
            self.db,
            self.package_items.root,
            &self.ns_context,
            origin,
            segments,
        )
    }

    /// The items of a source-served package this context can read: its own
    /// (the context's table) or another's.
    fn source_items(
        &self,
        package: baml_base::SourceRoot,
    ) -> &'db baml_compiler2_hir::package::PackageItems<'db> {
        if package == self.package_items.root {
            self.package_items
        } else {
            baml_compiler2_hir::package::package_items(self.db, package)
        }
    }

    /// The type `segments` names, read from `head`, when the WHOLE path is
    /// the item's own path. There are two ways to name an item, and no third:
    /// (1) its bare name, from the namespace that declares it;
    /// (2) its fully qualified path — `root.<namespaces>.<Item>` in this
    /// package, `<edge>.<namespaces>.<Item>` in one it reaches — which is
    /// what a [`PathHead::Package`] head reads.
    ///
    /// `Cart.empty` starts at a local item and continues with a member of
    /// it, so it is not an item path and is not answered here: the caller
    /// resolves the item (`Cart`, a one-segment prefix under the same head)
    /// and reads the rest as members. A plain head is never read as a
    /// NAMESPACE relative to the current one: `sub.Item` does not reach a
    /// child namespace `sub`.
    ///
    /// A package and an own item spelled alike (`#4543`, pinned by
    /// `reflect_shadowing`): the item claims the head
    /// ([`baml_compiler2_hir::package::path_head`]), so the path arrives
    /// `Plain` and the caller reads its one-segment prefix as the bare name. A `Lang`
    /// head — a package the compiler named by identity — has no such
    /// fallback: nothing in scope is read for it.
    pub(crate) fn resolve_type(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<ResolvedTypeDefinition<'db>> {
        if let PathHead::Package(package) | PathHead::Lang(package) = head
            && let Some((item, namespace)) = segments[1..].split_last()
        {
            // A served dependency answers from its interface ONLY: it has
            // no files (`definition_of`).
            if is_served_from_interface(self.db, package) {
                if let Some(exported) =
                    crate::package_interface::exported_type_row(self.db, package, namespace, item)
                {
                    return Some(ResolvedTypeDefinition::Exported(Box::new(exported.clone())));
                }
            } else if let Some(def) = self.source_items(package).lookup_type(namespace, item) {
                return Some(ResolvedTypeDefinition::Source(def));
            }
        }

        if let PathHead::Package(_) | PathHead::Plain = head
            && let [item] = segments
            && let Some(def) = self.package_items.lookup_type(&self.ns_context, item)
        {
            return Some(ResolvedTypeDefinition::Source(def));
        }

        None
    }

    /// Value-namespace resolution, mirroring `resolve_type`'s
    /// algorithm over `lookup_value` (functions, clients, lets): a bare name
    /// in the current namespace, or a fully qualified path read from `head`.
    /// TIR's value-path ladder, mirrored, with ONE answer per lane: a
    /// source-served package's definition, or a served package's exported
    /// function or top-level binding by its identity. A served dependency
    /// answers from its interface ONLY — it has no files (`definition_of`).
    pub fn resolve_value(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<crate::package_interface::ResolvedValue<'db>> {
        use crate::package_interface::ResolvedValue;
        if let PathHead::Package(package) | PathHead::Lang(package) = head
            && let Some((item, namespace)) = segments[1..].split_last()
        {
            let cross_package = package != self.package_items.root;
            if is_served_from_interface(self.db, package) {
                if let Some(function) =
                    crate::extern_loc::mounted_function_named(self.db, package, namespace, item)
                    && (!cross_package
                        || !crate::extern_loc::extern_function_row(self.db, function)
                            .is_language_internal)
                {
                    return Some(ResolvedValue::External(function));
                }
                if let Some(binding) =
                    crate::extern_loc::mounted_let_named(self.db, package, namespace, item)
                {
                    return Some(ResolvedValue::ExternalLet(binding));
                }
            } else if let Some(def) = self.source_items(package).lookup_value(namespace, item)
                && (!cross_package || !def.is_language_internal(self.db))
            {
                return Some(ResolvedValue::Source(def));
            }
        }
        if let PathHead::Package(_) | PathHead::Plain = head
            && let [item] = segments
            && let Some(def) = self.package_items.lookup_value(&self.ns_context, item)
        {
            return Some(ResolvedValue::Source(def));
        }
        None
    }

    /// Type-namespace resolution, exposed for constructor and member typing.
    pub fn resolve_type_definition(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<Definition<'db>> {
        match self.resolve_type(head, segments) {
            Some(ResolvedTypeDefinition::Source(def)) => Some(def),
            _ => None,
        }
    }

    pub fn resolve_exported_type_definition(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<Box<crate::package_interface::ExportedType>> {
        match self.resolve_type(head, segments) {
            Some(ResolvedTypeDefinition::Exported(exported)) => Some(exported),
            _ => None,
        }
    }

    /// A dotted TYPE path in value position (the `Type` prefix of
    /// `Type.from_json`), resolved exactly as a written annotation path -
    /// classes, enums, aliases, and in-scope generic params - with no
    /// written args or bindings.
    pub fn lower_type_path(&self, head: PathHead, segments: &[Name]) -> LoweringTy {
        self.lower_path(
            head,
            segments,
            Vec::new(),
            Vec::new(),
            InnerPosition::Existential,
        )
    }

    /// `LowerCtx::qualify`, exposed for constructor typing.
    pub fn qualify_definition(&self, def: Definition<'db>, short: &Name) -> DeclName {
        self.qualify(def, short)
    }

    /// TIR's `qualify_def`: the qualified name comes from the DEFINITION's
    /// file, while the short name is what the user wrote.
    fn qualify(&self, def: Definition<'db>, short: &Name) -> DeclName {
        let info = baml_compiler2_hir::file_package::file_package(self.db, def.file(self.db));
        DeclName::in_root(info.root, info.namespace_path, short.clone())
    }
}

/// Substitutes generic parameters by FRAME INDEX: `TypeVar(p)` becomes
/// `args[p.index()]` (absent slots stay symbolic). The instantiation fold
/// for call sites and constructors; flag-short-circuited.
pub fn substitute_params(ty: &baml_type::interned::Ty, args: &[baml_type::interned::Ty]) -> Ty {
    use baml_type::interned::TypeFlags;
    if !ty.flags().contains(TypeFlags::HAS_TYPEVAR) {
        return ty.clone();
    }
    if let InferTy::TypeVar(param) = ty.kind()
        && let Some(replacement) = args.get(param.index() as usize)
    {
        return replacement.clone();
    }
    Ty::intern(
        ty.kind()
            .map_children(|child| substitute_params(child, args)),
    )
}

/// [`substitute_params`] for one arm of a union `Self`. `args` binds `Self`
/// (slot 0) to the union and `arm_args` binds it to the arm. A bare `Self`
/// is the union, but an associated-type projection is taken over the arm:
/// the value's own impl binds it, and the arms of one union can bind it
/// differently.
pub(crate) fn substitute_params_through_arm(
    ty: &baml_type::interned::Ty,
    args: &[baml_type::interned::Ty],
    arm_args: &[baml_type::interned::Ty],
) -> Ty {
    use baml_type::interned::TypeFlags;
    if !ty.flags().contains(TypeFlags::HAS_TYPEVAR) {
        return ty.clone();
    }
    match ty.kind() {
        InferTy::AssociatedTypeProjection { .. } => substitute_params(ty, arm_args),
        InferTy::TypeVar(param) if args.get(param.index() as usize).is_some() => {
            args[param.index() as usize].clone()
        }
        kind => Ty::intern(
            kind.map_children(|child| substitute_params_through_arm(child, args, arm_args)),
        ),
    }
}

/// Generic-arity recovery: extras truncated, missing padded with
/// `Error`. The arity report is `record_arity`'s, made before this runs;
/// a sink-less re-lowering (MIR, emit) only sees signatures the checked
/// world already reported on.
fn enforce_arity(args: &mut Vec<LoweringTy>, expected: usize) {
    args.truncate(expected);
    while args.len() < expected {
        args.push(LoweringTy::error());
    }
}

// -- Generic frames -----------------------------------------------------------

/// The flattened generic frame for a function: owner generics first (class
/// generics; interfaces prepend `Self` — associated types are not frame
/// slots), then the function's own generics, then its synthetic effect
/// params. Indices are absolute frame positions.
pub fn function_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class_loc)) => {
            let data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            extend_frame(&mut frame, data.generic_params.iter().map(|g| &g.name));
        }
        Some(MethodOwner::Interface(interface_loc)) => {
            // Associated types are NOT frame slots: an associated type is
            // uniquely determined by the `(Self, interface, name)` triple and
            // has no bare spelling — a reference is written `Self.X`, lowers
            // as a projection over the `Self` slot, and reduces through the
            // resolver at use, instead of riding as copyable — and driftable —
            // frame state.
            let data = baml_compiler2_hir::item_data::interface_data(db, interface_loc);
            extend_frame(&mut frame, &[Name::new("Self")]);
            extend_frame(&mut frame, data.generic_params.iter().map(|g| &g.name));
        }
        // Impl blocks (in-class and free alike): the block's root frame is
        // the owner prefix — the class's generics for an in-class block, the
        // block's own declared generics for a free one (`impl_frame`).
        Some(MethodOwner::Impl(impl_loc)) => {
            frame = impl_frame(db, impl_loc);
        }
        None => {}
    }
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    extend_frame(&mut frame, &data.user_generic_params);
    extend_frame(&mut frame, &data.synthetic_effect_params);
    frame
}

/// (B-1080) the builtin class spellings denote their structural types:
/// `baml.Array<T>` / `baml.Map<K, V>` lower to `List`/`Map`, so every
/// algebra arm relates them for free instead of TIR's one-directional
/// argument-path patch, and the scalar and media carriers (`class baml.Int`,
/// `class baml.media.Image`) denote `int` / `image` — a value of the carrier
/// class IS the primitive at runtime (S11's receiver-class correspondence,
/// applied in reverse), so the class spelling, `class_self_ty` inside the
/// class's own methods and implements blocks included, must be the structural
/// type or an in-class impl's for-target would be a nominal type no value
/// ever inhabits.
///
/// The ONE bridge decision is the compiler alias registry
/// ([`baml_type::compiler_aliases`]), keyed on the installed language root
/// and the full definition path so a user-defined `class Array<T>` stays
/// nominal. Shared by the two vocabulary-specific constructors below
/// ([`class_lowering_ty`], [`class_ty`]) so the name/arity predicate cannot
/// drift between the lowering chain and the interned inference world.
fn builtin_structural(lang: LangRoots, qtn: &DeclName, arity: usize) -> Option<AliasTarget> {
    compiler_aliases::by_definition(lang, qtn)?.class_carrier(arity)
}

/// The type a class reference denotes in the lowering vocabulary, builtin
/// bridges (`builtin_structural`) applied. The single constructor for class
/// types in the lowering chain, shared by annotation lowering and
/// `class_self_ty`.
pub fn class_lowering_ty(lang: LangRoots, qtn: DeclName, mut args: Vec<LoweringTy>) -> LoweringTy {
    match builtin_structural(lang, &qtn, args.len()) {
        Some(AliasTarget::Future) => {
            let error_ty = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            let value_ty = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            LoweringTy::Future(Box::new(value_ty), Box::new(error_ty))
        }
        Some(AliasTarget::List) => {
            let element = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            LoweringTy::List(Box::new(element))
        }
        Some(AliasTarget::Map) => {
            let value = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            let key = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            LoweringTy::Map {
                key: Box::new(key),
                value: Box::new(value),
            }
        }
        Some(AliasTarget::Primitive(primitive)) => {
            LoweringTy::from(&baml_type::Ty::from_primitive(primitive))
        }
        Some(AliasTarget::Type) => LoweringTy::Type,
        // Json expands through the alias resolver; intrinsics have no class;
        // media classes and `baml.Set` stay nominal classes.
        Some(
            AliasTarget::Media(_)
            | AliasTarget::Set
            | AliasTarget::Json
            | AliasTarget::Void
            | AliasTarget::Never
            | AliasTarget::Unknown,
        )
        | None => LoweringTy::Class(qtn, args.into()),
    }
}

/// [`class_lowering_ty`]'s interned-vocabulary twin, for types minted inside
/// inference (instantiated class heads, pattern heads): same bridge decision,
/// handle children.
pub fn class_ty(lang: LangRoots, qtn: DeclName, args: Vec<Ty>) -> Ty {
    if let Some(ty) =
        compiler_aliases::by_definition(lang, &qtn).and_then(|alias| alias.lower_class(&args))
    {
        return ty;
    }
    Ty::intern(InferTy::Class(qtn, args.into()))
}

/// The qualified name a class definition contributes, from its file's
/// package - the definition-side counterpart of `LowerCtx::qualify`.
pub fn class_qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> DeclName {
    let package = baml_compiler2_hir::file_package::file_package(db, class.file(db));
    DeclName::in_root(
        package.root,
        package.namespace_path,
        baml_compiler2_hir::item_data::class_data(db, class)
            .name
            .clone(),
    )
}

/// The type of `self` inside `class`: the class applied to its own generic
/// params as `TypeVar`s, through the same builtin bridging as written
/// annotations - so `self` in `baml.Array<T>` is `T[]`, and substituting
/// the receiver's args yields e.g. `int[]` with no per-class special case.
pub fn class_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> baml_type::Ty {
    let args: Vec<LoweringTy> = class_generic_frame(db, class)
        .into_iter()
        .map(LoweringTy::TypeVar)
        .collect();
    // Hole-free by construction, so the reject fold is a pure narrowing.
    reject_holes(&class_lowering_ty(
        baml_compiler2_hir::package::lang_roots(db),
        class_qualified_name(db, class),
        args,
    ))
}

/// The type an enum declaration denotes: its nominal type (enums take no
/// generic params) - the counterpart of [`class_self_ty`].
pub fn enum_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: baml_compiler2_hir::loc::EnumLoc<'db>,
) -> baml_type::Ty {
    let data = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
    baml_type::Ty::Enum(qualify_def(db, Definition::Enum(enum_loc), &data.name))
}

/// The concrete type a declaration denotes at its own generic params - the
/// self type an `implements` block for it is matched against, and so the
/// key of its impl surface (describe, hover, completion): [`class_self_ty`]
/// for a class (a builtin carrier bridges to its builtin, so `baml.String`
/// answers `string`), [`enum_self_ty`] for an enum. `None` for a
/// declaration that is no concrete type: an interface is an existential, an
/// alias a spelling of another type, the rest are values.
pub fn declaration_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    definition: Definition<'db>,
) -> Option<baml_type::Ty> {
    match definition {
        Definition::Class(class) => Some(class_self_ty(db, class)),
        Definition::Enum(enum_loc) => Some(enum_self_ty(db, enum_loc)),
        Definition::Interface(_)
        | Definition::TypeAlias(_)
        | Definition::Function(_)
        | Definition::Let(_) => None,
    }
}

/// A generic frame from bare interface param names (no `Self` slot -
/// the registry's `requires` lowering; the full interface frame with
/// `Self` at index 0 stays `function_generic_frame`'s).
pub fn interface_generic_frame_params(names: &[Name]) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    extend_frame(&mut frame, names);
    frame
}

/// The full interface frame: `[Self, params..]` - the positional discipline
/// every interface-scoped type (member signatures, fields, associated-type
/// bounds and defaults) lowers in, instantiated by
/// `interface_instantiation`'s vector of the same shape.
///
/// Associated types are NOT frame slots: each is uniquely determined by the
/// `(Self, interface, name)` triple and has no bare spelling. A reference is
/// written `Self.X`, lowers as a projection over the `Self` slot, and
/// reduces at use - a pinned reference substitutes its pin, a concrete
/// `Self` reduces through its impl, and a symbolic `Self` stays a rigid
/// projection.
pub fn interface_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<ParamTy> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let mut names = vec![Name::new("Self")];
    names.extend(data.generic_params.iter().map(|g| g.name.clone()));
    interface_generic_frame_params(&names)
}

/// The interface's OWN declared params - `interface_frame`'s tail, without
/// the `Self` slot (associated types are not slots).
pub fn interface_declared_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<ParamTy> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    interface_frame(db, interface)[1..=data.generic_params.len()].to_vec()
}

/// The root generic frame for an impl block: its declared generics (an
/// in-body block carries its class's).
pub fn impl_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Vec<ParamTy> {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let mut frame = Vec::new();
    ParamTy::extend_frame(
        &mut frame,
        &data
            .generics
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>(),
    );
    frame
}

/// The type an impl block is FOR — what `Self` denotes inside it: the lowered
/// for-target (an in-body block's is its class applied to the class's
/// generics). Together with [`impl_frame`] and [`impl_generic_bounds`] this
/// is the UNIFORM impl surface downstream consumers (emit's rule baking,
/// MIR's display names) see.
pub fn impl_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> baml_type::Ty {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    reject_holes(
        &lower_ctx_for_file(db, block.file(db))
            .with_frame(impl_frame(db, block))
            .with_bounds(impl_generic_bounds(db, block))
            .lower_type_ref(&data.type_refs, data.for_target),
    )
}

/// Lower one generic parameter list's declared bounds to fixed point, seeded
/// with any enclosing scope's bounds (`seed`).
///
/// - Pass 0 (silent) lowers every bound at `TypePosition::ConstraintHead`
///   against `seed`, entering each parameter's outer interface heads into `env`
///   regardless of parameter order.
/// - Passes 1..K (bounded by `params.len() + 2`) re-lower bounds against the
///   accumulated `env` until nothing changes, resolving forward references
///   (`W extends Writer<S.Action, S.State>, S extends Session`) and multi-hop
///   chains (`D.Session.Action`).
/// - If any parameter's bounds are still changing at the iteration limit
///   (cyclic growth like `A extends Has<B.Out>, B extends Has<A.Out>`), those
///   unstable entries are dropped so the diagnostic pass reports them cleanly.
pub(crate) fn lower_generic_bounds_fixpoint(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
    frame: &[ParamTy],
    params: &[ParamTy],
    declared: &[baml_compiler2_hir::item_data::GenericParamData],
    store: &TypeRefStore,
    seed: FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    if params.is_empty() || declared.iter().all(|param| param.bounds.is_empty()) {
        return seed;
    }
    let max_iters = params.len() + 2;
    let mut env = seed.clone();
    for iter in 0..max_iters {
        let ctx = lower_ctx_for_file(db, file)
            .with_frame(frame.to_vec())
            .with_bounds(env.clone());
        let mut next_env = seed.clone();
        let mut any_incomplete = false;
        for (param, param_data) in params.iter().zip(declared.iter()) {
            let mut bounds = Vec::with_capacity(param_data.bounds.len());
            for &type_ref in &param_data.bounds {
                let lowered = reject_holes(&ctx.lower_type_ref_at(
                    store,
                    type_ref,
                    TypePosition::ConstraintHead,
                ));
                if baml_type::contains_error(&lowered) {
                    any_incomplete = true;
                }
                if let Some(iface) = lowered.as_interface() {
                    bounds.push(iface);
                } else {
                    any_incomplete = true;
                }
            }
            if !bounds.is_empty() {
                next_env.insert(param.clone(), bounds);
            }
        }
        if next_env == env || (iter == 0 && !any_incomplete) {
            return next_env;
        }
        if iter + 1 == max_iters {
            // Bounds still changing after the bound on chain length: drop any
            // unstable entries (cyclic generic-bound growth) so callers and
            // the diagnostic pass see a finite, deterministic env.
            for param in params {
                if next_env.get(param) != env.get(param) {
                    next_env.remove(param);
                }
            }
            return next_env;
        }
        env = next_env;
    }
    env
}

/// An impl block's declared generic bounds (`implements<T extends I> ... for
/// T`), conjunctive per param — the impl-scope param env.
pub fn impl_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let frame = impl_frame(db, block);
    lower_generic_bounds_fixpoint(
        db,
        block.file(db),
        &frame,
        &frame,
        &data.generics,
        &data.type_refs,
        FxHashMap::default(),
    )
}

/// The qualified name of a definition as its own file's package and
/// namespace spell it - the one shared constructor for turning an item
/// resolution back into the type vocabulary's name.
pub fn qualify_def<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    def: baml_compiler2_hir::contributions::Definition<'db>,
    name: &Name,
) -> baml_type::DeclName {
    let info = baml_compiler2_hir::file_package::file_package(db, def.file(db));
    DeclName::in_root(info.root, info.namespace_path, name.clone())
}

/// The root generic frame for a type alias (`type Foo<T extends B> = ...`).
pub fn type_alias_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    extend_frame(
        &mut frame,
        baml_compiler2_hir::item_data::type_alias_data(db, alias)
            .generic_params
            .iter()
            .map(|g| &g.name),
    );
    frame
}

/// The declared interface bounds for a type alias's generic frame.
pub fn type_alias_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    let head = qualify_def(db, Definition::TypeAlias(alias), &data.name);
    if is_active_alias_lowering(&head) {
        return FxHashMap::default();
    }
    with_active_alias_lowering(&head, || {
        let frame = type_alias_generic_frame(db, alias);
        type_alias_generic_bounds_inner(db, alias, &frame)
    })
}

fn type_alias_generic_bounds_inner<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
    frame: &[ParamTy],
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    lower_generic_bounds_fixpoint(
        db,
        alias.file(db),
        frame,
        frame,
        &data.generic_params,
        &data.type_refs,
        FxHashMap::default(),
    )
}

/// The root generic frame for a class.
pub fn class_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    extend_frame(
        &mut frame,
        baml_compiler2_hir::item_data::class_data(db, class)
            .generic_params
            .iter()
            .map(|g| &g.name),
    );
    frame
}

fn extend_frame<'a>(frame: &mut Vec<ParamTy>, names: impl IntoIterator<Item = &'a Name>) {
    for name in names {
        let index = u32::try_from(frame.len()).expect("generic frame index overflow");
        frame.push(ParamTy::new(index, name.clone()));
    }
}

// -- Item queries -------------------------------------------------------------

/// A function's elaborated signature, lowered.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignature {
    pub generic_params: Vec<ParamTy>,
    pub params: Vec<SignatureParam>,
    pub ret: baml_type::Ty,
    /// The effective error type - total, whatever its provenance: the
    /// written clause when closed; the body-inferred effect when the clause
    /// is open (omitted `throws` means `throws _`, spec Functions rule 3);
    /// the error sentinel when the position poisons holes (an interface's
    /// dispatch contract). Nothing past inference cares which - consumers
    /// want the type, and the paired diagnostics carry the why.
    pub throws: baml_type::Ty,
}

/// [`function_signature_with_diagnostics`]' full result: the signature and
/// the diagnostics the same run recorded - rust-analyzer's
/// `TyLoweringResult { value, diagnostics }`. The check layer renders the
/// recorded decision instead of re-deriving a second predicate that can
/// drift from it; semantic consumers project through
/// [`function_signature`] and never see the diagnostics side.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignatureResult {
    pub signature: FunctionSignature,
    pub diagnostics: Box<[SignatureDiag]>,
}

/// A diagnostic recorded while lowering a signature. Anchors are arena ids
/// into the ELABORATED signature store (or absent when nothing was
/// written); the check layer resolves spans through the elaborated source
/// map - spans never enter salsa results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureDiag {
    /// An interface method wrote no `throws` clause. Omitted `throws`
    /// means `throws _` (spec Functions rule 3), and a dispatch contract
    /// poisons holes - but with nothing written there is no arena anchor;
    /// renders at the declaration's name.
    MissingThrows,
    /// An inference hole in an interface method's `throws` clause,
    /// anchored at the `_` itself: `throws T | _` defers part of the
    /// contract to a default body no implementor is bound by.
    ThrowsHole { type_ref: TypeRefId },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SignatureParam {
    pub name: Name,
    pub ty: baml_type::Ty,
    pub has_default: bool,
}

/// `ty`, which `id` lowered to, with the spellings `id` was written with
/// ([`baml_type::interned::Spelling`]).
///
/// A walk of the two trees side by side. A written node whose lowered form has
/// another shape (an expanded alias, a reduced projection) has nothing to
/// attach a spelling to and keeps its canonical one. The result is always the
/// same type as `ty`.
pub fn respell(store: &TypeRefStore, id: TypeRefId, ty: &Ty) -> Ty {
    let spelled = respell_node(store, id, ty);
    debug_assert!(spelled == *ty, "a spelling never changes the type");
    spelled
}

fn respell_node(store: &TypeRefStore, id: TypeRefId, ty: &Ty) -> Ty {
    use baml_type::interned::Spelling;

    let all = |ids: &[TypeRefId], tys: &[Ty]| -> Box<[Ty]> {
        ids.iter()
            .zip(tys)
            .map(|(id, ty)| respell_node(store, *id, ty))
            .collect()
    };
    let kind = match (&store[id].kind, ty.kind()) {
        (TypeRefKind::Null(spelling), InferTy::Null) => return Ty::null_spelled(*spelling),
        (TypeRefKind::Optional { inner }, InferTy::Union(members)) => {
            // `T?` appends `null` to `T`'s members, unless `T` had one.
            let Some((null, rest)) = members.split_last() else {
                return ty.clone();
            };
            if !matches!(null.kind(), InferTy::Null) {
                return ty.clone();
            }
            let mut members: Vec<Ty> = match rest {
                [only] => vec![respell_node(store, *inner, only)],
                several => {
                    let inner = respell_node(store, *inner, &Ty::union(several.iter().cloned()));
                    match inner.kind() {
                        InferTy::Union(members) => members.to_vec(),
                        _ => return ty.clone(),
                    }
                }
            };
            members.push(null.clone());
            return Ty::union(members).spelled(Spelling::Optional);
        }
        (TypeRefKind::List { inner }, InferTy::List(element)) => {
            InferTy::List(respell_node(store, *inner, element))
        }
        (TypeRefKind::Map { key, value }, InferTy::Map { key: k, value: v }) => InferTy::Map {
            key: respell_node(store, *key, k),
            value: respell_node(store, *value, v),
        },
        (TypeRefKind::Union { variants }, InferTy::Union(members))
            if variants.len() == members.len() =>
        {
            InferTy::Union(all(variants, members))
        }
        (TypeRefKind::Tuple { elements }, InferTy::Tuple(tys)) if elements.len() == tys.len() => {
            InferTy::Tuple(all(elements, tys))
        }
        (
            TypeRefKind::Function {
                params,
                ret,
                throws,
            },
            InferTy::Function {
                params: param_tys,
                ret: ret_ty,
                throws: throws_ty,
            },
        ) if params.len() == param_tys.len() => InferTy::Function {
            params: params
                .iter()
                .zip(param_tys)
                .map(|(written, param)| InferFunctionParamTy {
                    name: param.name.clone(),
                    ty: respell_node(store, written.ty, &param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: respell_node(store, *ret, ret_ty),
            throws: throws.map_or_else(
                || throws_ty.clone(),
                |throws| respell_node(store, throws, throws_ty),
            ),
        },
        (TypeRefKind::Path { generic_args, .. }, InferTy::Class(name, args))
            if generic_args.len() == args.len() =>
        {
            InferTy::Class(name.clone(), all(generic_args, args))
        }
        (TypeRefKind::Path { generic_args, .. }, InferTy::GenericTypeAlias(name, args))
            if generic_args.len() == args.len() =>
        {
            InferTy::GenericTypeAlias(name.clone(), all(generic_args, args))
        }
        (TypeRefKind::Path { generic_args, .. }, InferTy::Interface(name, args, pins))
            if generic_args.len() == args.len() =>
        {
            InferTy::Interface(name.clone(), all(generic_args, args), pins.clone())
        }
        (TypeRefKind::Path { generic_args, .. }, InferTy::Future(value, error)) => {
            match &**generic_args {
                [v, e] => InferTy::Future(
                    respell_node(store, *v, value),
                    respell_node(store, *e, error),
                ),
                _ => return ty.clone(),
            }
        }
        _ => return ty.clone(),
    };
    let respelled = Ty::intern(kind);
    // An alias of the same shape as its reference (`type Pair<A> = Box<int>`)
    // pairs with arguments it did not come from.
    if respelled == *ty {
        respelled
    } else {
        ty.clone()
    }
}

/// How a function's own signature spells its types, where that differs from the
/// canonical spelling; `None` elsewhere, and for the receiver, which is not a
/// written type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureSpelling {
    params: Vec<Option<SpelledTy>>,
    ret: Option<SpelledTy>,
}

impl SignatureSpelling {
    /// Parameter `index`'s type as written; `ty`, its semantic type, otherwise.
    pub fn param(&self, index: usize, ty: &baml_type::Ty) -> Ty {
        Self::or_canonical(self.params.get(index).and_then(Option::as_ref), ty)
    }

    /// The return type as written; `ty`, the semantic type, otherwise.
    pub fn ret(&self, ty: &baml_type::Ty) -> Ty {
        Self::or_canonical(self.ret.as_ref(), ty)
    }

    fn or_canonical(spelled: Option<&SpelledTy>, ty: &baml_type::Ty) -> Ty {
        let canonical = Ty::from_plain(ty);
        match spelled {
            Some(spelled) if *spelled.as_ty() == canonical => spelled.as_ty().clone(),
            _ => canonical,
        }
    }
}

/// [`SignatureSpelling`] for `function`. A query of its own because
/// [`function_signature`] is semantic: an edit from `void` to `()` leaves that
/// one equal, so nothing downstream of it alone would see the new spelling.
#[salsa::tracked(returns(ref))]
pub fn signature_spelling<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> SignatureSpelling {
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let ctx = std::cell::OnceCell::new();
    let spelled = |id: TypeRefId| {
        if !data.type_refs.has_alternate_spelling(id) {
            return None;
        }
        let ctx = ctx.get_or_init(|| signature_lower_ctx(db, function));
        let ty = Ty::from_plain(&reject_holes(&ctx.lower_type_ref(&data.type_refs, id)));
        ClosedTy::try_from(respell(&data.type_refs, id, &ty))
            .ok()
            .map(SpelledTy::from)
    };
    SignatureSpelling {
        params: data
            .params
            .iter()
            .map(|param| spelled(param.type_ref))
            .collect(),
        ret: data.return_type.and_then(spelled),
    }
}

/// Ruling 4: `_` never infers in declaration signatures. Lowering emits the
/// hole node uniformly; this is the signature-side policy fold that rejects
/// survivors, producing the FINALIZED type (the inference side instead
/// instantiates holes as fresh vars). Every hole becomes the `Error`
/// sentinel — its rejection diagnostic is the position's own (E0147),
/// not this fold's — with the closed spine around it preserved.
pub fn reject_holes(ty: &LoweringTy) -> baml_type::Ty {
    baml_type::Ty::try_from(ty).unwrap_or_else(|_| fill_holes_as_errors(ty))
}

/// The slow path of [`reject_holes`], reached only for genuinely
/// hole-carrying trees (the fast path is the family's generated narrowing):
/// rebuild with every `Infer` replaced by `Error`. A hand-written walk until
/// the `ty_family!` macro grows per-member child rebuilds.
fn fill_holes_as_errors(ty: &LoweringTy) -> baml_type::Ty {
    let fill_all = |tys: &[LoweringTy]| -> Box<[baml_type::Ty]> {
        tys.iter().map(fill_holes_as_errors).collect()
    };
    match ty {
        LoweringTy::Infer => baml_type::Ty::Error,
        LoweringTy::List(inner) => baml_type::Ty::List(Box::new(fill_holes_as_errors(inner))),
        LoweringTy::Map { key, value } => baml_type::Ty::Map {
            key: Box::new(fill_holes_as_errors(key)),
            value: Box::new(fill_holes_as_errors(value)),
        },
        LoweringTy::Union(members) => baml_type::Ty::Union(fill_all(members)),
        LoweringTy::Tuple(elements) => baml_type::Ty::Tuple(fill_all(elements)),
        LoweringTy::Class(name, args) => baml_type::Ty::Class(name.clone(), fill_all(args)),
        LoweringTy::GenericTypeAlias(name, args) => {
            baml_type::Ty::GenericTypeAlias(name.clone(), fill_all(args))
        }
        LoweringTy::Interface(name, args, assoc) => baml_type::Ty::Interface(
            name.clone(),
            fill_all(args),
            assoc
                .iter()
                .map(|(name, ty)| (name.clone(), fill_holes_as_errors(ty)))
                .collect(),
        ),
        LoweringTy::Function {
            params,
            ret,
            throws,
        } => baml_type::Ty::Function {
            params: params
                .iter()
                .map(|param| baml_type::FunctionParamTy {
                    name: param.name.clone(),
                    ty: fill_holes_as_errors(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(fill_holes_as_errors(ret)),
            throws: Box::new(fill_holes_as_errors(throws)),
        },
        LoweringTy::Future(value, error) => baml_type::Ty::Future(
            Box::new(fill_holes_as_errors(value)),
            Box::new(fill_holes_as_errors(error)),
        ),
        LoweringTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => baml_type::Ty::AssociatedTypeProjection {
            base: Box::new(fill_holes_as_errors(base)),
            interface: Box::new(baml_type::Interface::new(
                interface.name.clone(),
                fill_all(&interface.generics),
                interface
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), fill_holes_as_errors(ty)))
                    .collect(),
            )),
            member: member.clone(),
        },
        // Hole-free leaves: the generated narrowing is total on them.
        other => baml_type::Ty::try_from(other)
            .unwrap_or_else(|_| unreachable!("every hole-carrying shape is matched above")),
    }
}

/// The declared interface bounds for a CLASS's own generic frame - the
/// class arm of [`function_generic_bounds`], for declaration sites that
/// lower class-scoped types with no method in hand.
pub fn class_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let frame = class_generic_frame(db, class);
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    lower_generic_bounds_fixpoint(
        db,
        class.file(db),
        &frame,
        &frame,
        &data.generic_params,
        &data.type_refs,
        FxHashMap::default(),
    )
}

/// The declared interface bounds for a function's full generic frame
/// (class prefix + own params; effect params unbounded), keyed by the
/// same `ParamTy` identities `function_generic_frame` assigns.
pub fn function_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let frame = function_generic_frame(db, function);
    let mut seed = FxHashMap::default();
    let owner_len = match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => {
            let class_data = baml_compiler2_hir::item_data::class_data(db, class);
            seed.extend(class_generic_bounds(db, class));
            class_data.generic_params.len()
        }
        Some(MethodOwner::Interface(interface)) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface);
            seed.extend(interface_scope_bounds(db, interface));
            data.generic_params.len() + 1
        }
        Some(MethodOwner::Impl(impl_loc)) => {
            let impl_data = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
            seed.extend(impl_generic_bounds(db, impl_loc));
            impl_data.generics.len()
        }
        None => 0,
    };
    let data = baml_compiler2_hir::item_data::function_data(db, function);
    let own_params = frame.get(owner_len..).unwrap_or(&[]);
    lower_generic_bounds_fixpoint(
        db,
        function.file(db),
        &frame,
        own_params,
        &data.generic_params,
        &data.type_refs,
        seed,
    )
}

/// The interface scope's param env, keyed by `interface_frame`
/// identities: `Self` (slot 0) bounded by the interface itself at its own
/// params, plus each generic param's declared bound. Associated types are
/// not slots and contribute no env entries — a `Self.Member` projection
/// reduces through the resolver, and the member's declared `extends` bound
/// is consulted there (`assoc_bound_roots` / `realized_assoc_bound`). The
/// single env every interface-scoped lowering shares - member signatures
/// via `function_generic_bounds`, required-method and field lowering, and
/// associated-type bounds/defaults - so `Self.Member` projections resolve
/// their qualifying interface identically everywhere.
pub fn interface_scope_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let frame = interface_frame(db, interface);
    let mut seed = FxHashMap::default();
    if let Some(self_param) = frame.first() {
        let args: Vec<baml_type::Ty> = frame
            .iter()
            .skip(1)
            .take(data.generic_params.len())
            .map(|param| baml_type::Ty::TypeVar(param.clone()))
            .collect();
        // `Self`'s self-bound carries no pins: a `Self.Member` projection
        // stays symbolic inside the interface and reduces through the
        // resolver at use.
        seed.insert(
            self_param.clone(),
            vec![baml_type::Interface::new(
                interface_qualified_name(db, interface),
                args.into_boxed_slice(),
                Box::new([]),
            )],
        );
    }
    let declared_params = frame.get(1..).unwrap_or(&[]);
    lower_generic_bounds_fixpoint(
        db,
        interface.file(db),
        &frame,
        declared_params,
        &data.generic_params,
        &data.type_refs,
        seed,
    )
}

/// The qualified name an interface definition contributes.
pub fn interface_qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> DeclName {
    let package = baml_compiler2_hir::file_package::file_package(db, interface.file(db));
    DeclName::in_root(
        package.root,
        package.namespace_path,
        baml_compiler2_hir::item_data::interface_data(db, interface)
            .name
            .clone(),
    )
}

/// Whether `function`'s signature is an interface's dispatch contract - the
/// positions where inference holes are forbidden and the `throws` contract
/// must be taken from the signature alone, never from a (default) body.
/// Generated language-internal declarations are exempt.
///
/// The ONE predicate shared by [`function_signature`] (which rejects open
/// contracts) and `callable_throws` (which defers to the signature instead
/// of inferring): if the two tested different conditions, a method matching
/// only one would either re-enter the fixpoint or lose its body's effect.
pub(crate) fn signature_is_interface_contract<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> bool {
    matches!(
        baml_compiler2_hir::item_data::method_owner(db, function),
        Some(MethodOwner::Interface(_))
    ) && !baml_compiler2_hir::item_data::function_data(db, function)
        .metadata
        .is_language_internal
}

fn function_signature_cycle_initial<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    function: FunctionLoc<'db>,
) -> FunctionSignatureResult {
    // The fixpoint seed for the signature/throws/inference cycle (an
    // omitted or partial throws clause reads `callable_throws`, which
    // runs `infer_body`, which reads the signature). Only the throws type
    // depends on the body, so only it is seeded - at the throw set's
    // bottom, `never` - and the first iteration infers the body against
    // the real parameters and return type.
    lower_function_signature(db, function, ThrowsSource::Seed)
}

/// Where a signature's throws type comes from: the written clause and,
/// for an open one, the body fixpoint - or the fixpoint's seed.
#[derive(Clone, Copy)]
enum ThrowsSource {
    Lowered,
    Seed,
}

/// The concrete `Self` a method's OWNER provides - the class's self
/// type, or a free impl's for-target (lowered in `frame`, whose prefix
/// is the impl's params). `None` for interface owners and free
/// functions: an interface method's `Self` is its frame's universal
/// slot, never a concrete type.
pub fn owner_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Option<baml_type::Ty> {
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => Some(class_self_ty(db, class)),
        Some(MethodOwner::Impl(impl_loc)) => Some(impl_self_ty(db, impl_loc)),
        _ => None,
    }
}

/// The realized interface target of an implements-block (or free-impl)
/// method: the written reference plus its written `type Member = ...`
/// bindings as pins - the qualifier `Self.Member` projects through in
/// this scope. `None` for plain methods and interface-owned bodies
/// (there `Self` is the frame's slot 0 and bounds qualify).
pub fn owner_impl_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    frame: &[baml_type::ParamTy],
) -> Option<baml_type::Interface> {
    // A mounted interface has no source declaration loc, so its impl's
    // associated bindings are canonicalized by the loc-free fact extractor.
    // Read that sequential result here as well: method signatures and bodies
    // project `Self.Member` through this target, and independently re-lowering
    // `type Items = Self.Item[]` would forget the earlier `Item` pin.
    if let Some(MethodOwner::Impl(impl_loc)) =
        baml_compiler2_hir::item_data::method_owner(db, function)
        && let Some(facts) = crate::impls::impl_facts(db, impl_loc).for_display()
    {
        let interface = facts.interface.to_plain();
        if crate::package_interface::mounted_type_row(db, &interface.name).is_some() {
            let mut pins = interface.associated_types.to_vec();
            for (name, ty) in &facts.associated_types {
                let ty = ty.to_plain();
                if let Some((_, existing)) = pins.iter_mut().find(|(existing, _)| existing == name)
                {
                    *existing = ty;
                } else {
                    pins.push((name.clone(), ty));
                }
            }
            return Some(baml_type::Interface::new(
                interface.name,
                interface.generics,
                pins.into(),
            ));
        }
    }

    let target = baml_compiler2_hir::item_data::method_interface_target(db, function).as_ref()?;
    // The impl's bounds ride along: a written `type Member = T.Item`
    // binding must find `Item`'s declaring interface through `T`'s bound.
    let ctx = lower_ctx_for_file(db, function.file(db))
        .with_frame(frame.to_vec())
        .with_bounds(function_generic_bounds(db, function));
    let interface = reject_holes(&ctx.lower_type_ref_at(
        &target.type_refs,
        target.target,
        TypePosition::ConstraintHead,
    ))
    .as_interface()?;
    let mut pins = target
        .associated_type_bindings
        .iter()
        .filter_map(|binding| {
            binding.type_ref.map(|type_ref| {
                (
                    binding.name.clone(),
                    reject_holes(&ctx.lower_type_ref(&target.type_refs, type_ref)),
                )
            })
        })
        .collect::<Vec<_>>();
    for (name, ty) in &interface.associated_types {
        if !pins.iter().any(|(have, _)| have == name) {
            pins.push((name.clone(), ty.clone()));
        }
    }
    Some(baml_type::Interface::new(
        interface.name.clone(),
        interface.generics,
        pins.into_boxed_slice(),
    ))
}

/// TRACKED (S2/S3): the signature firewall - a body edit that leaves the
/// signature unchanged cuts off every caller's re-inference.
/// The check layer's SIGNATURE diagnostic walk: re-lower every written
/// signature type reference with the sink enabled and hand back each
/// unresolved path with its resolved span (the item source map's
/// type-ref spans). Untracked and pure - spans never enter salsa
/// results (r-a's ide-layer discipline).
/// A recorded lowering diagnostic as the shared error vocabulary.
pub fn lowering_diag_error(kind: &LoweringDiagKind) -> crate::diagnostics::TirTypeError {
    use crate::diagnostics::TirTypeError;
    match kind {
        LoweringDiagKind::Unresolved { name, suggestions } => TirTypeError::UnresolvedType {
            name: name.clone(),
            suggestions: suggestions.clone(),
        },
        LoweringDiagKind::WrongArgCount {
            name,
            expected,
            got,
        } => TirTypeError::WrongNumberOfTypeArgs {
            type_name: name.clone(),
            expected: *expected,
            got: *got,
        },
        LoweringDiagKind::InvalidMapKey { key } => {
            TirTypeError::InvalidMapKeyType { key: key.clone() }
        }
        LoweringDiagKind::Projection(error) => (**error).clone(),
        LoweringDiagKind::FnTypeMissingThrows => TirTypeError::FunctionTypeMissingThrows,
        // The position's own report is the specific one (an interface
        // signature's is E0170, raised once per method by
        // `interface_lowering_diagnostics`); this is the generic spelling for
        // any other consumer that drains the sink.
        LoweringDiagKind::HoleNotAllowed {
            reason: NoInferReason::InterfaceSignature | NoInferReason::TypeBinding,
        } => TirTypeError::CannotInferType,
        LoweringDiagKind::HoleNotAllowed {
            reason: NoInferReason::ProjectionBase,
        } => TirTypeError::WildcardInProjectionSubject,
    }
}

fn extend_lowering_diagnostics(
    out: &mut Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)>,
    source_map: &baml_compiler2_hir::type_ref::TypeRefSourceMap,
    diagnostics: Vec<LoweringDiag>,
) {
    out.extend(diagnostics.into_iter().map(|diag| {
        (
            source_map.span(diag.type_ref),
            lowering_diag_error(&diag.kind),
        )
    }));
}

/// Whether a declared throws clause is an open contract: it names `unknown`
/// directly, through a union member, or through a type alias. Open contracts
/// still participate in coverage: an escaping `unknown` must justify the open
/// bound, while uncovered concrete members remain ordinary E0097 warnings.
pub(crate) fn is_open_throws_contract(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> bool {
    const MAX_DEPTH: usize = 64;

    fn visit(facts: &crate::facts::Facts<'_>, ty: &Ty, active: &mut Vec<Ty>, depth: usize) -> bool {
        if depth >= MAX_DEPTH {
            return false;
        }
        match ty.kind() {
            InferTy::Unknown => true,
            InferTy::Union(members) => members
                .iter()
                .any(|member| visit(facts, member, active, depth + 1)),
            InferTy::TypeAlias(name) => {
                if active.contains(ty) {
                    return false;
                }
                let Some(target) = baml_type::normalize::TypeContext::alias_def(facts, name) else {
                    return false;
                };
                active.push(ty.clone());
                let res = visit(facts, &Ty::from_plain(&target), active, depth + 1);
                active.pop();
                res
            }
            InferTy::GenericTypeAlias(name, args) => {
                if active.contains(ty) {
                    return false;
                }
                let Some((params, body)) =
                    baml_type::normalize::TypeContext::generic_alias_template(facts, name)
                else {
                    return false;
                };
                let bindings: FxHashMap<ParamTy, Ty> =
                    params.into_iter().zip(args.iter().cloned()).collect();
                let expanded = Ty::from_plain(&body).substitute_bindings(&bindings);
                active.push(ty.clone());
                let res = visit(facts, &expanded, active, depth + 1);
                active.pop();
                res
            }
            _ => false,
        }
    }

    visit(
        &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
        ty,
        &mut Vec::new(),
        0,
    )
}

pub fn signature_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    use crate::diagnostics::TirTypeError;
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let frame = function_generic_frame(db, function);
    let bounds = function_generic_bounds(db, function);
    let concrete_self = owner_self_ty(db, function);
    let impl_target = owner_impl_target(db, function, &frame);
    let ctx = lower_ctx_for_file(db, function.file(db))
        .with_frame(frame)
        .with_bounds(bounds)
        .with_self_ty(concrete_self)
        .with_impl_target(impl_target);
    // Params/ret/throws lowered from the ELABORATED store: their ids index
    // the elaborated source map, not the written one (the two stores number
    // independently - a raw-map lookup here is an out-of-bounds panic on any
    // function whose elaboration allocates extra refs).
    let elaborated_map =
        baml_compiler2_hir::item_data::elaborated_function_source_map(db, function);
    // The signature's written positions, each lowered for the sink AND
    // judged for generic-argument well-formedness (rustc's wfcheck:
    // `Box<int>` under `class Box<T extends Named>` reports here).
    let scope_env = function_generic_bounds(db, function);
    let mut out: Vec<(text_size::TextRange, TirTypeError)> = Vec::new();
    let mut lower_and_judge = |type_ref: baml_compiler2_hir::type_ref::TypeRefId| {
        let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, type_ref);
        extend_lowering_diagnostics(&mut out, &elaborated_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((elaborated_map.type_refs.span(type_ref), error));
        }
    };
    let mut receiver_errors = Vec::new();
    for (index, param) in data.params.iter().enumerate() {
        // The unannotated-`self` slot lowers as `Missing` by elaboration;
        // it is not a written reference.
        if param.name.as_str() == "self"
            && matches!(data.type_refs[param.type_ref].kind, TypeRefKind::Missing)
        {
            // Only a method has a receiver type for the slot to take.
            if baml_compiler2_hir::item_data::method_owner(db, function).is_none() {
                // Elaboration keeps the written parameters one for one.
                let written = baml_compiler2_hir::item_data::function_source_map(db, function);
                receiver_errors.push((
                    written.param_spans[index],
                    TirTypeError::SelfParamOutsideMethod,
                ));
            }
            continue;
        }
        lower_and_judge(param.type_ref);
    }
    if let Some(ret) = data.return_type {
        lower_and_judge(ret);
    }
    out.extend(receiver_errors);
    if let Some(throws) = data.throws {
        let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, throws);
        extend_lowering_diagnostics(&mut out, &elaborated_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((elaborated_map.type_refs.span(throws), error));
        }
        // Panics are orthogonal to `throws` contracts. Regular body-bearing
        // functions trigger E0097 via `judge_throws_contract_coverage`;
        // bodyless declarations (interface required methods, `rust function`,
        // `builtin function`) and interface default methods (whose `throws`
        // contract governs overriding implementors) reject panic types in
        // `throws` explicitly here.
        if matches!(
            baml_compiler2_hir::body::function_body(db, function).as_ref(),
            baml_compiler2_hir::body::FunctionBody::Missing
                | baml_compiler2_hir::body::FunctionBody::Builtin(_)
        ) || matches!(
            baml_compiler2_hir::item_data::method_owner(db, function),
            Some(baml_compiler2_hir::item_data::MethodOwner::Interface(_))
        ) || baml_compiler2_hir::item_data::function_data(db, function)
            .trust_me_bro
            .is_some()
        {
            let plain_throws = reject_holes(&lowered);
            let panic_members = crate::layout::collect_panic_members(db, &scope_env, &plain_throws);
            if !panic_members.members.is_empty() || panic_members.truncated {
                let vp = crate::render::Viewpoint::for_file(db, function.file(db));
                let mut extra_types: Vec<String> = panic_members
                    .members
                    .iter()
                    .map(|ty| crate::render::Spell::spell(ty, &vp))
                    .collect();
                extra_types.sort();
                extra_types.dedup();
                if panic_members.truncated {
                    extra_types.push("... (additional panic types may be omitted)".to_string());
                }
                out.push((
                    elaborated_map.type_refs.span(throws),
                    TirTypeError::ExtraneousThrowsDeclaration { extra_types },
                ));
            }
        }
    }
    // A bound must name an interface DIRECTLY (E0145): an alias denotes
    // a type, never the interface itself. `function_generic_bounds`
    // silently skips such bounds; the diagnostic walk names them. Bounds
    // lower from the WRITTEN store, so this walk's spans (and its sink
    // records, taken separately below) use the written source map.
    let source_map = baml_compiler2_hir::item_data::function_source_map(db, function);
    let func_data = baml_compiler2_hir::item_data::function_data(db, function);
    for bound in func_data
        .generic_params
        .iter()
        .flat_map(|g| g.bounds.iter())
    {
        judge_constraint_head(
            db,
            &ctx,
            &func_data.type_refs,
            &source_map.type_refs,
            *bound,
            &mut out,
        );
    }
    for error in method_generic_shadowing(db, function, &func_data.generic_params) {
        out.push((source_map.name_span, error));
    }
    out
}

/// A method's own generic parameter may not reuse the name of a generic
/// parameter of its owner - the enclosing class, interface, or `implements`
/// block. Shadowing would make one spelling name two frame slots, so it is
/// rejected (as rustc's E0403 does) rather than resolved. An associated type
/// is not a frame slot and has no bare spelling (it is always `Self.X`), so
/// an own generic sharing its name shadows nothing.
fn method_generic_shadowing<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    own: &[baml_compiler2_hir::item_data::GenericParamData],
) -> Vec<crate::diagnostics::TirTypeError> {
    use crate::diagnostics::{ShadowedParamOwner, TirTypeError};
    let Some(owner) = baml_compiler2_hir::item_data::method_owner(db, function) else {
        return Vec::new();
    };
    let shadowed = |names: &[&Name], param: &Name| names.contains(&param);
    match owner {
        MethodOwner::Class(class_loc) => {
            let data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            let names: Vec<&Name> = data.generic_params.iter().map(|g| &g.name).collect();
            own.iter()
                .filter(|param| shadowed(&names, &param.name))
                .map(|param| TirTypeError::TypeParamShadowed {
                    param_name: param.name.clone(),
                    type_name: data.name.clone(),
                    owner: ShadowedParamOwner::Class,
                })
                .collect()
        }
        MethodOwner::Interface(interface_loc) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface_loc);
            let names: Vec<&Name> = data.generic_params.iter().map(|g| &g.name).collect();
            own.iter()
                .filter(|param| shadowed(&names, &param.name))
                .map(|param| TirTypeError::TypeParamShadowed {
                    param_name: param.name.clone(),
                    type_name: data.name.clone(),
                    owner: ShadowedParamOwner::Interface,
                })
                .collect()
        }
        MethodOwner::Impl(impl_loc) => {
            // An in-class `implements` block's frame IS the class's, so the
            // shadowed parameter is the class's own and is named as such;
            // a free block's frame is the block's.
            let in_class = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc);
            let frame = impl_frame(db, impl_loc);
            let names: Vec<&Name> = frame.iter().map(ParamTy::name).collect();
            own.iter()
                .filter(|param| shadowed(&names, &param.name))
                .map(|param| match in_class {
                    Some(class) => TirTypeError::TypeParamShadowed {
                        param_name: param.name.clone(),
                        type_name: baml_compiler2_hir::item_data::class_data(db, class)
                            .name
                            .clone(),
                        owner: ShadowedParamOwner::Class,
                    },
                    None => TirTypeError::TypeParamShadowedImplParam {
                        param_name: param.name.clone(),
                    },
                })
                .collect()
        }
    }
}

/// Every explicit associated binding on a generic bound (`P extends
/// Parser<Output = V>`, or inherited through an interface alias like
/// `type Pinned<T> = Iter<Item = T>; X extends Pinned<V>`) must implement that
/// member's own declared bound (`type Output extends Named`) - the same
/// implements relation the impl-side binding check enforces. Because
/// `ConstraintHead` lowering never fills associated-type defaults, every entry
/// in `pins` is an explicit pin; a value still carrying a type variable
/// resolves at instantiation and fails open.
pub(crate) fn bound_binding_violations(
    db: &dyn baml_compiler2_hir::Db,
    lowered: &baml_type::Ty,
) -> Vec<crate::diagnostics::TirTypeError> {
    let baml_type::Ty::Interface(qtn, generics, pins) = lowered else {
        return Vec::new();
    };
    if pins.is_empty() {
        return Vec::new();
    }
    let head = baml_type::Interface::new(qtn.clone(), generics.clone(), pins.clone());
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    let mut out = Vec::new();
    for (name, value) in pins {
        if baml_type_runtime::contains_typevar(value) || baml_type::contains_error(value) {
            continue;
        }
        let normalized = baml_type::normalize::normalize(value, &facts);
        for declared in
            baml_type::normalize::TypeContext::associated_type_bound(&facts, &head, name.clone())
        {
            if declared.generics.iter().any(baml_type::contains_error)
                || declared
                    .associated_types
                    .iter()
                    .any(|(_, ty)| baml_type::contains_error(ty))
            {
                continue;
            }
            if !crate::interfaces::normalized_arg_implements_bound(&facts, &normalized, &declared) {
                out.push(
                    crate::diagnostics::TirTypeError::AssociatedTypeBindingViolatesBound {
                        interface: qtn.clone(),
                        name: name.clone(),
                        binding: value.clone(),
                        bound: declared,
                    },
                );
            }
        }
    }
    out
}

/// The check layer's CLASS-declaration diagnostic walk: generic-param
/// bounds re-lowered with the sink under the class frame (unresolved,
/// arity, non-interface and builtin-not-a-bound rules).
/// Judge one constraint head (`T extends B`, `type A extends B`): lower it
/// with the sink so unresolved names and wrong type-argument counts are
/// reported, then apply the shape rules a bound must satisfy.
///
/// Every bound position in the language routes here — class and interface
/// generic parameters, and associated-type bounds — so a rule added for one
/// cannot silently miss the others. Each had drifted: interface generic
/// parameters had no diagnostic walk at all, and associated-type bounds
/// lowered through a sink-less context. Both left an unresolved bound as a
/// silent `Ty::Error`, which is fail-open where the bound should have been
/// enforced (a typo'd bound constrains nothing) and an `unreachable!` in
/// emit once it reaches runtime lowering.
fn judge_constraint_head(
    db: &dyn baml_compiler2_hir::Db,
    ctx: &LowerCtx<'_>,
    store: &TypeRefStore,
    source_map: &baml_compiler2_hir::type_ref::TypeRefSourceMap,
    bound: TypeRefId,
    out: &mut Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)>,
) {
    use crate::diagnostics::TirTypeError;
    let (lowered, diagnostics) =
        ctx.lower_type_ref_at_with_diagnostics(store, bound, TypePosition::ConstraintHead);
    extend_lowering_diagnostics(out, source_map, diagnostics);
    match &lowered {
        LoweringTy::Interface(qtn, ..)
            if qtn.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(db),
                baml_base::LangPackage::Reflect,
                "AnyFunction",
            ) =>
        {
            out.push((
                source_map.span(bound),
                TirTypeError::BuiltinInterfaceNotABound {
                    interface: qtn.clone(),
                },
            ));
        }
        LoweringTy::Interface(..) => {
            for error in bound_binding_violations(db, &reject_holes(&lowered)) {
                out.push((source_map.span(bound), error));
            }
        }
        // The lowering above already reported why the head is an error;
        // a shape complaint on top would name the same mistake twice.
        _ if lowered.contains_error() => {}
        _ => {
            out.push((
                source_map.span(bound),
                TirTypeError::GenericBoundNotInterface {
                    bound: reject_holes(&lowered),
                },
            ));
        }
    }
}

pub fn class_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    let source_map = baml_compiler2_hir::item_data::class_source_map(db, class);
    let frame = class_generic_frame(db, class);
    let ctx = lower_ctx_for_file(db, class.file(db))
        .with_frame(frame)
        .with_bounds(class_generic_bounds(db, class));
    let mut out = Vec::new();
    // Field annotations: every written field type re-lowers with the sink
    // (unresolved names, wrong arg counts)
    // and is judged for generic-argument well-formedness.
    let scope_env = class_generic_bounds(db, class);
    for field in &data.fields {
        let (lowered, diagnostics) =
            ctx.lower_type_ref_with_diagnostics(&data.type_refs, field.type_ref);
        extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((source_map.type_refs.span(field.type_ref), error));
        }
    }
    for bound in data.generic_params.iter().flat_map(|g| g.bounds.iter()) {
        judge_constraint_head(
            db,
            &ctx,
            &data.type_refs,
            &source_map.type_refs,
            *bound,
            &mut out,
        );
    }
    out
}

fn file_root(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
) -> baml_base::SourceRoot {
    baml_compiler2_hir::file_package::file_package(db, file).root
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeclCycles {
    pub invalid_aliases: Vec<DeclName>,
    pub class_cycles: Vec<Vec<DeclName>>,
}

#[salsa::tracked(returns(ref))]
pub fn package_decl_cycles(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> DeclCycles {
    let mut aliases = std::collections::HashMap::new();
    let mut alias_cycle_inputs = std::collections::HashMap::new();
    let mut generic_alias_templates = std::collections::HashMap::new();
    let mut class_fields = std::collections::HashMap::new();
    for ns in baml_compiler2_hir::package::package_items(db, root)
        .namespaces
        .values()
    {
        for (name, def) in &ns.types {
            match def {
                Definition::TypeAlias(loc) => {
                    let head = qualify_def(db, *def, name);
                    let rhs = type_alias_value(db, *loc);
                    if !baml_compiler2_hir::item_data::type_alias_data(db, *loc)
                        .generic_params
                        .is_empty()
                    {
                        generic_alias_templates.insert(
                            head.clone(),
                            (type_alias_generic_frame(db, *loc), rhs.clone()),
                        );
                        let bounds = type_alias_generic_bounds(db, *loc);
                        if bounds.is_empty() {
                            alias_cycle_inputs.insert(head.clone(), rhs.clone());
                        } else {
                            let mut parts = vec![rhs.clone()];
                            for ifaces in bounds.values() {
                                for iface in ifaces {
                                    parts.push(baml_type::Ty::Interface(
                                        iface.name.clone(),
                                        iface.generics.clone(),
                                        iface.associated_types.clone(),
                                    ));
                                }
                            }
                            alias_cycle_inputs
                                .insert(head.clone(), baml_type::Ty::Tuple(parts.into()));
                        }
                    } else {
                        alias_cycle_inputs.insert(head.clone(), rhs.clone());
                    }
                    aliases.insert(head, rhs);
                }
                Definition::Class(loc) => {
                    let fields = resolve_class_fields(db, *loc).clone();
                    class_fields.insert(qualify_def(db, *def, name), fields);
                }
                _ => {}
            }
        }
    }
    // Pull in transitively referenced external/mounted alias definitions so
    // local aliases and classes cycling through a dependency's alias (e.g.
    // `type Bad = app.Id<Bad>`, `class Node { next: app.Id<Node> }`) unfold
    // during cycle detection.
    let mut worklist: Vec<DeclName> = Vec::new();
    let collect_alias_refs = |ty: &baml_type::Ty, worklist: &mut Vec<DeclName>| {
        let _ = ty.as_lowering_ty().any_node(&mut |node| {
            match node {
                LoweringTy::TypeAlias(qn) | LoweringTy::GenericTypeAlias(qn, _) => {
                    worklist.push(qn.clone());
                }
                _ => {}
            }
            false
        });
    };
    for ty in aliases.values().chain(alias_cycle_inputs.values()) {
        collect_alias_refs(ty, &mut worklist);
    }
    for fields in class_fields.values() {
        for (_, ty) in fields {
            collect_alias_refs(ty, &mut worklist);
        }
    }
    let mut visited: rustc_hash::FxHashSet<DeclName> = aliases.keys().cloned().collect();
    while let Some(qn) = worklist.pop() {
        if !visited.insert(qn.clone()) {
            continue;
        }
        let external =
            if let Some(Definition::TypeAlias(loc)) = crate::facts::definition_of(db, &qn) {
                Some((type_alias_generic_frame(db, loc), type_alias_value(db, loc)))
            } else if let Some(crate::package_interface::ExportedType::TypeAlias {
                generic_params,
                resolved,
                ..
            }) = crate::package_interface::mounted_type_row(db, &qn)
            {
                Some((generic_params.clone(), resolved.clone()))
            } else {
                None
            };
        let Some((params, resolved)) = external else {
            continue;
        };
        collect_alias_refs(&resolved, &mut worklist);
        if params.is_empty() {
            alias_cycle_inputs.insert(qn.clone(), resolved.clone());
        } else {
            generic_alias_templates.insert(qn.clone(), (params, resolved.clone()));
        }
        aliases.insert(qn, resolved);
    }
    let mut invalid_aliases: Vec<DeclName> =
        baml_type::decl_cycles::find_invalid_alias_cycles_with_generic_templates(
            &alias_cycle_inputs,
            &generic_alias_templates,
        )
        .into_iter()
        .filter(|n| n.root() == root)
        .collect();
    invalid_aliases.sort();
    let class_cycles = baml_type::decl_cycles::find_invalid_class_cycles_with_generics(
        &class_fields,
        &aliases,
        &generic_alias_templates,
    )
    .into_iter()
    .map(|cycle| cycle.members)
    .collect();
    DeclCycles {
        invalid_aliases,
        class_cycles,
    }
}

/// The check layer's INTERFACE-declaration diagnostic walk: requires
/// targets re-lowered with the sink under the interface's own frame
/// (unresolved paths, wrong type-arg counts, non-interface targets).
pub fn interface_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    use crate::diagnostics::TirTypeError;
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let frame = interface_frame(db, interface);
    let ctx = lower_ctx_for_file(db, interface.file(db))
        .with_frame(frame)
        .with_bounds(interface_scope_bounds(db, interface));
    let source_map = baml_compiler2_hir::item_data::interface_source_map(db, interface);
    let mut out = Vec::new();
    // Field and required-method annotations judge for generic-argument
    // well-formedness in the interface's own scope.
    let scope_env = interface_scope_bounds(db, interface);
    let judge = |type_ref: baml_compiler2_hir::type_ref::TypeRefId,
                 out: &mut Vec<(text_size::TextRange, TirTypeError)>| {
        let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, type_ref);
        extend_lowering_diagnostics(out, &source_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((source_map.type_refs.span(type_ref), error));
        }
    };
    for field in &data.fields {
        judge(field.type_ref, &mut out);
    }
    // Required-method signatures judge through their RESOLVED forms (the
    // one declaration-site lowering, method-own generics in scope) - a
    // re-lowering here would miss the method's own frame and false-fire
    // E0002 on its type parameters.
    {
        let resolved = crate::interfaces::resolve_interface_required_methods(db, interface);
        let scope_env = interface_scope_bounds(db, interface);
        for (index, method) in resolved.iter().enumerate() {
            let mut env = scope_env.clone();
            for (param, bounds) in &method.generic_params {
                env.insert(param.clone(), bounds.clone());
            }
            let span = source_map
                .required_method_spans
                .get(index)
                .map(|sig_map| sig_map.name_span)
                .unwrap_or(source_map.name_span);
            for error in crate::interfaces::type_generic_bound_errors(
                db,
                &env,
                method.function_ty.as_lowering_ty(),
            ) {
                out.push((span, error));
            }
        }
    }
    // The interface's own generic parameters carry the same bound rules a
    // class's do.
    for bound in data.generic_params.iter().flat_map(|g| g.bounds.iter()) {
        judge_constraint_head(
            db,
            &ctx,
            &data.type_refs,
            &source_map.type_refs,
            *bound,
            &mut out,
        );
    }
    // Associated-type bounds (`type X extends B`): the same bound rules
    // generic params carry.
    for assoc in &data.associated_types {
        let Some(bound) = assoc.bound else { continue };
        judge_constraint_head(
            db,
            &ctx,
            &data.type_refs,
            &source_map.type_refs,
            bound,
            &mut out,
        );
    }
    // An associated type's DEFAULT is a written type reference like any
    // other. `interface_associated_type_default` lowers it and hands back
    // its diagnostics precisely so this walk — the declaration checker —
    // surfaces them once; every other caller consumes the type and drops
    // them by design. Defaults with no declared bound are drained here too:
    // the bound-satisfaction pass below only visits bounded ones, so
    // skipping them here left an unresolved default silently poisoning the
    // interface until it reached runtime lowering.
    for assoc in &data.associated_types {
        let Some(default_ref) = assoc.default else {
            continue;
        };
        let Some((_, diagnostics)) =
            crate::interfaces::interface_associated_type_default(db, interface, assoc.name.clone())
        else {
            continue;
        };
        for error in diagnostics {
            out.push((source_map.type_refs.span(default_ref), error));
        }
    }
    // An associated type's default must implement its declared bound
    // (`type Item extends J = V` requires `V` to implement `J`) - the
    // decl-side analogue of the impl-side binding check, via the same
    // shared bound-satisfaction helper, judged in the interface's own
    // param env (a default naming a bounded declared param satisfies the
    // bound through that param's carried conjunction). A self-referential
    // default keeps `Self` symbolic and fails open through the
    // projection's carried bound.
    {
        let facts = crate::facts::Facts::with_bounds(
            db,
            interface.file(db).source_root(db),
            interface_scope_bounds(db, interface),
        );
        let own_params: Vec<baml_type::Ty> = interface_declared_params(db, interface)
            .iter()
            .map(|param| baml_type::Ty::TypeVar(param.clone()))
            .collect();
        let head = baml_type::Interface::new(
            interface_qualified_name(db, interface),
            own_params.into(),
            Box::new([]),
        );
        for assoc in &data.associated_types {
            let (Some(default_ref), Some(_)) = (assoc.default, assoc.bound) else {
                continue;
            };
            let Some((default_ty, _diags)) = crate::interfaces::interface_associated_type_default(
                db,
                interface,
                assoc.name.clone(),
            ) else {
                continue;
            };
            let normalized = baml_type::normalize::normalize(&default_ty, &facts);
            for declared in baml_type::normalize::TypeContext::associated_type_bound(
                &facts,
                &head,
                assoc.name.clone(),
            ) {
                if !crate::interfaces::normalized_arg_implements_bound(
                    &facts,
                    &normalized,
                    &declared,
                ) {
                    out.push((
                        source_map.type_refs.span(default_ref),
                        TirTypeError::AssociatedTypeDefaultViolatesBound {
                            interface: interface_qualified_name(db, interface),
                            name: assoc.name.clone(),
                            default: default_ty.clone(),
                            bound: declared,
                        },
                    ));
                }
            }
        }
    }
    // Every interface method - required or default - must declare its
    // `throws` clause explicitly AND COMPLETELY: the signature is a dispatch
    // contract, so no part of it is ever inferred (`TYPE_SYSTEM.md` rule 1).
    // A PARTIAL clause (`throws T | _`) declares one but defers the rest to
    // the default body, which binds no implementor - so it is open for this
    // purpose, exactly as an omitted clause is. E0170.
    //
    // This RENDERS the diagnostics the signature run recorded when it
    // filled the error sentinel; it does not re-derive them. The
    // two-predicate version is what let a partial clause slip through, the
    // check testing `throws.is_none()` while the signature tested "absent
    // or partial".
    for &method in &data.methods {
        for diag in &function_signature_with_diagnostics(db, method).diagnostics {
            let span = match diag {
                SignatureDiag::MissingThrows => {
                    baml_compiler2_hir::item_data::function_source_map(db, method).name_span
                }
                // Anchored at the `_` itself, in the elaborated store the
                // signature run lowered from.
                SignatureDiag::ThrowsHole { type_ref } => {
                    baml_compiler2_hir::item_data::elaborated_function_source_map(db, method)
                        .type_refs
                        .span(*type_ref)
                }
            };
            out.push((
                span,
                TirTypeError::InterfaceMethodMissingThrows {
                    interface: interface_qualified_name(db, interface),
                    method: baml_compiler2_hir::item_data::function_data(db, method)
                        .name
                        .clone(),
                },
            ));
        }
    }
    // Associated-type BOUNDS re-lower with the sink so unresolved names and
    // arity mistakes in `type A extends …` surface here (the constraint-head
    // position keeps written pins only — a bound never demands the target's
    // associated types be specified).
    for assoc in &data.associated_types {
        if let Some(bound) = assoc.bound {
            let _ = ctx.lower_type_ref_at(&data.type_refs, bound, TypePosition::ConstraintHead);
        }
    }
    // A transitive `requires` graph cycling back to this interface (E0118),
    // reported with the full witnessing name chain.
    if let Some(chain) = crate::interfaces::interface_requires_cycle(db, interface) {
        out.push((
            source_map.name_span,
            TirTypeError::InterfaceRequiresCycle { chain },
        ));
    }
    for &target in &data.requires {
        let (lowered, diagnostics) = ctx.lower_type_ref_at_with_diagnostics(
            &data.type_refs,
            target,
            TypePosition::ConstraintHead,
        );
        extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
        if !lowered.contains_error() && !matches!(lowered, LoweringTy::Interface(..)) {
            out.push((
                source_map.type_refs.span(target),
                TirTypeError::InterfaceRequiresNonInterface {
                    interface: interface_qualified_name(db, interface),
                    target: reject_holes(&lowered),
                },
            ));
        }
    }
    out
}

/// A class's fields resolved to plain types (the IDE surface's shape:
/// hover, completions, schema derivation). Field-annotation DIAGNOSTICS
/// ride `class_lowering_diagnostics`; this query is the typed view.
#[salsa::tracked(returns(ref))]
pub fn resolve_class_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(Name, baml_type::Ty)> {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    let ctx = lower_ctx_for_file(db, class.file(db))
        .with_frame(class_generic_frame(db, class))
        .with_bounds(class_generic_bounds(db, class));
    data.fields
        .iter()
        .map(|field| {
            (
                field.name.clone(),
                reject_holes(&ctx.lower_type_ref(&data.type_refs, field.type_ref)),
            )
        })
        .collect()
}

/// The declared type of a top-level `let`: its written `: T`, or `None` for
/// an unannotated binding, whose type is its initializer's.
///
/// Lowered in the file's namespace with an empty generic frame — a global is
/// not generic — so every reader (the initializer's own check, each use site,
/// the package interface) agrees on one type without inferring the
/// initializer. That independence is what lets an annotated global break a
/// cycle through its own initializer. Holes were refused at AST lowering.
#[salsa::tracked(returns(ref))]
pub fn let_declared_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> Option<baml_type::Ty> {
    let data = baml_compiler2_hir::item_data::let_data(db, binding);
    let annotation = data.annotation?;
    let ctx = lower_ctx_for_file(db, binding.file(db));
    Some(reject_holes(
        &ctx.lower_type_ref(&data.type_refs, annotation),
    ))
}

/// The check layer's walk over a global's annotation: the written type
/// re-lowered with the sink (unresolved names, wrong arg counts) and judged
/// for generic-argument well-formedness, exactly as a type alias's body is.
pub fn let_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let data = baml_compiler2_hir::item_data::let_data(db, binding);
    let Some(annotation) = data.annotation else {
        return Vec::new();
    };
    let ctx = lower_ctx_for_file(db, binding.file(db));
    let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, annotation);
    let source_map = baml_compiler2_hir::item_data::let_source_map(db, binding);
    let mut out = Vec::new();
    extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
    for error in crate::interfaces::type_generic_bound_errors(db, &FxHashMap::default(), &lowered) {
        out.push((source_map.type_refs.span(annotation), error));
    }
    out
}

/// The check layer's TYPE-ALIAS diagnostic walk: generic bounds, duplicate /
/// unused generic params, RHS lowering diagnostics, RHS generic-argument
/// well-formedness, and alias cycle detection (E0068).
pub fn type_alias_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: baml_compiler2_hir::loc::TypeAliasLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    let source_map = baml_compiler2_hir::item_data::type_alias_source_map(db, alias);
    let frame = type_alias_generic_frame(db, alias);
    let scope_env = type_alias_generic_bounds(db, alias);
    let ctx = lower_ctx_for_file(db, alias.file(db))
        .with_frame(frame.clone())
        .with_bounds(scope_env.clone());
    let mut out = Vec::new();
    // Duplicate generic parameter names.
    for (idx, param) in data.generic_params.iter().enumerate() {
        if data.generic_params[..idx]
            .iter()
            .any(|prev| prev.name == param.name)
        {
            out.push((
                source_map.name_span,
                crate::diagnostics::TirTypeError::DuplicateGenericParam {
                    name: param.name.clone(),
                },
            ));
        }
    }
    let head = qualify_def(db, Definition::TypeAlias(alias), &data.name);
    // Generic parameter bounds. Guard against self-referential alias unfolding
    // (`type A<T extends I<A<T>>> = I<T>`) while checking bounds.
    with_active_alias_lowering(&head, || {
        for bound in data.generic_params.iter().flat_map(|g| g.bounds.iter()) {
            judge_constraint_head(
                db,
                &ctx,
                &data.type_refs,
                &source_map.type_refs,
                *bound,
                &mut out,
            );
        }
    });
    if let Some(value) = data.value {
        // Guard against self-referential alias unfolding during declaration
        // lowering (`type Loop = Loop`, `type Bad<T> = Bad<T>`).
        let (lowered, diagnostics) = with_active_alias_lowering(&head, || {
            ctx.lower_alias_rhs_with_diagnostics(&data.type_refs, value)
        });
        extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
        // The RHS judges for generic-argument well-formedness under the alias's
        // own param env.
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((source_map.type_refs.span(value), error));
        }
        // Every declared type parameter must appear in the RHS (a phantom
        // parameter would silently vanish on substitution).
        if !frame.is_empty() && !lowered.contains_error() {
            for param in &frame {
                let used = lowered
                    .any_node(&mut |node| matches!(node, LoweringTy::TypeVar(p) if p == param));
                if !used {
                    out.push((
                        source_map.name_span,
                        crate::diagnostics::TirTypeError::UnusedTypeAliasGenericParam {
                            alias: data.name.clone(),
                            param: param.name().clone(),
                        },
                    ));
                }
            }
        }
    }
    if package_decl_cycles(db, file_root(db, alias.file(db)))
        .invalid_aliases
        .binary_search(&head)
        .is_ok()
    {
        out.push((
            source_map.name_span,
            crate::diagnostics::TirTypeError::AliasCycle {
                name: data.name.clone(),
            },
        ));
    }
    out
}

/// The semantic projection of [`function_signature_with_diagnostics`] -
/// what every consumer of the TYPES calls (r-a's `field_types_query`
/// projecting `field_types_with_diagnostics`).
pub fn function_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> &'db FunctionSignature {
    &function_signature_with_diagnostics(db, function).signature
}

#[salsa::tracked(returns(ref), cycle_initial = function_signature_cycle_initial)]
pub fn function_signature_with_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FunctionSignatureResult {
    lower_function_signature(db, function, ThrowsSource::Lowered)
}

/// A function's written `throws` clause, read in its signature's
/// environment.
#[derive(Debug, Clone, PartialEq)]
pub enum DeclaredThrows {
    /// No clause: `throws _`, the body's inferred effect alone.
    Omitted,
    /// A clause with a `_` member (spec Functions rule 3): the members it
    /// names, and beside them the body's inferred remainder.
    Partial { named: baml_type::Ty },
    /// A clause with no `_` member: exactly what it names.
    Closed(baml_type::Ty),
}

/// The written `throws` clause, lowered once in the signature's environment
/// (frame, bounds, `Self`, impl target): the one reading the signature, the
/// effect query, and the body's own throw-site check share. It reads no
/// body, so it stands outside their fixpoint. An interface contract's clause
/// is the signature's own, lowered under the contract's hole policy.
#[salsa::tracked(returns(ref))]
pub fn declared_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> DeclaredThrows {
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let Some(throws) = data.throws else {
        return DeclaredThrows::Omitted;
    };
    let lowered = signature_lower_ctx(db, function).lower_type_ref(&data.type_refs, throws);
    let (named, open) = throws_clause_parts(&lowered);
    if open {
        DeclaredThrows::Partial { named }
    } else {
        DeclaredThrows::Closed(reject_holes(&lowered))
    }
}

/// The context a function's signature lowers in: its frame and bounds, the
/// owner's concrete `Self` (r-a's resolver-provided self type) and impl
/// target. Interface owners provide no `Self` - theirs is the frame's
/// universal slot 0, resolved as a param.
fn signature_lower_ctx<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> LowerCtx<'db> {
    let frame = function_generic_frame(db, function);
    let impl_target = owner_impl_target(db, function, &frame);
    lower_ctx_for_file(db, function.file(db))
        .with_frame(frame)
        .with_bounds(function_generic_bounds(db, function))
        .with_self_ty(owner_self_ty(db, function))
        .with_impl_target(impl_target)
}

fn lower_function_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    throws_source: ThrowsSource,
) -> FunctionSignatureResult {
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let frame = function_generic_frame(db, function);
    // The owner's concrete `Self` serves BOTH jobs at once: written `Self`
    // in any signature position resolves through the ctx, and an
    // unannotated `self` receiver (elaboration leaves its slot `Missing`)
    // takes it directly.
    let concrete_self = owner_self_ty(db, function);
    let owner = baml_compiler2_hir::item_data::method_owner(db, function);
    // An interface method's signature is a dispatch contract, so NO part of
    // it may be inferred - there is no body to infer from that binds any
    // implementor. The context enforces that at each hole; generated
    // declarations are exempt, as they are from the diagnostic.
    let interface_owner = signature_is_interface_contract(db, function);
    let ctx = signature_lower_ctx(db, function);
    let ctx = if interface_owner {
        ctx.with_holes_forbidden(NoInferReason::InterfaceSignature)
    } else {
        ctx
    };
    let self_ty = |param: &baml_compiler2_hir::item_data::ElaboratedParamData| {
        if param.name.as_str() != "self"
            || !matches!(data.type_refs[param.type_ref].kind, TypeRefKind::Missing)
        {
            return None;
        }
        match owner {
            Some(MethodOwner::Interface(_)) => Some(baml_type::Ty::TypeVar(
                frame
                    .first()
                    .cloned()
                    .expect("interface frame starts with Self"),
            )),
            _ => concrete_self.clone(),
        }
    };
    let params = data
        .params
        .iter()
        .map(|param| SignatureParam {
            name: param.name.clone(),
            ty: self_ty(param).unwrap_or_else(|| {
                reject_holes(&ctx.lower_type_ref(&data.type_refs, param.type_ref))
            }),
            has_default: param.has_default,
        })
        .collect();
    let ret = data
        .return_type
        .map(|ret| reject_holes(&ctx.lower_type_ref(&data.type_refs, ret)))
        .unwrap_or_else(baml_type::Ty::error);
    // Omitted `throws` means `throws _` (spec Functions rule 3): every
    // signature HAS a throws type, and the position decides how a hole
    // fills. In an interface's dispatch contract nothing may be inferred,
    // so holes poison (the ctx policy above) and an unwritten clause is a
    // missing contract - which is also what keeps an interface signature
    // out of the `callable_throws` fixpoint, whose seed cannot represent
    // its generic frame. Everywhere else an open clause (`_` member,
    // or wholly omitted = one bare hole) fills from the body's inferred
    // effect; a closed clause is taken verbatim.
    let mut diagnostics = Vec::new();
    let body_throws = |db: &'db dyn baml_compiler2_hir::Db| match throws_source {
        ThrowsSource::Lowered => crate::callable::callable_throws(db, function).0,
        ThrowsSource::Seed => baml_type::Ty::never(),
    };
    let throws = match (data.throws, interface_owner) {
        (Some(throws), true) => {
            let (lowered, diags) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, throws);
            diagnostics.extend(diags.iter().filter_map(|diag| match diag.kind {
                LoweringDiagKind::HoleNotAllowed { .. } => Some(SignatureDiag::ThrowsHole {
                    type_ref: diag.type_ref,
                }),
                _ => None,
            }));
            reject_holes(&lowered)
        }
        (None, true) => {
            diagnostics.push(SignatureDiag::MissingThrows);
            baml_type::Ty::error()
        }
        // A closed clause is taken verbatim; a partial or omitted one
        // (`throws _`) fills from the body's inferred effect - what
        // `callable_throws` computes through the body run, a fixpoint over
        // mutual recursion.
        (_, false) => match declared_throws(db, function) {
            DeclaredThrows::Closed(declared) => declared.clone(),
            DeclaredThrows::Partial { .. } | DeclaredThrows::Omitted => body_throws(db),
        },
    };
    FunctionSignatureResult {
        signature: FunctionSignature {
            generic_params: frame,
            params,
            ret,
            throws,
        },
        diagnostics: diagnostics.into_boxed_slice(),
    }
}

/// A class's field types: [`resolve_class_fields`] without the attributes.
/// One lowering - in the class's frame AND its bounds, so a field typed by
/// a projection on a class parameter (`v T.Out` under `T extends HasOut`)
/// resolves its declaring interface here exactly as it does for emit.
pub fn class_field_types<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(Name, baml_type::Ty)> {
    resolve_class_fields(db, class).clone()
}

#[salsa::tracked(returns(ref))]
fn type_alias_value_tracked<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    type_alias_value_uncached(db, alias)
}

/// A type alias's right-hand side, lowered in its own generic frame and bounds.
///
/// The top-level head lowers at `InnerPosition::AliasRhs` so an interface
/// alias (`type Iter = dep.Iterator`) keeps its written pins without demanding
/// existential completeness at the declaration and a bare alias chain
/// (`type A1<T> = A0<T>`) stays nominal in O(1); nested positions still lower
/// at [`TypePosition::Existential`].
pub fn type_alias_value<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    // Only read/populate the Salsa memo when no alias is actively lowering on
    // this thread, so the tracked query is a pure function of `(db, alias)` and
    // can never cache a cycle-truncated result.
    if ACTIVE_ALIAS_LOWERING.with(|active| active.borrow().is_empty()) {
        return type_alias_value_tracked(db, alias).clone();
    }
    type_alias_value_uncached(db, alias)
}

fn type_alias_value_uncached<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    let head = qualify_def(db, Definition::TypeAlias(alias), &data.name);
    if is_active_alias_lowering(&head) {
        return baml_type::Ty::error();
    }
    with_active_alias_lowering(&head, || {
        let frame = type_alias_generic_frame(db, alias);
        let bounds = type_alias_generic_bounds_inner(db, alias, &frame);
        let ctx = lower_ctx_for_file(db, alias.file(db))
            .with_frame(frame)
            .with_bounds(bounds);
        data.value
            .map(|value| reject_holes(&ctx.lower_alias_rhs(&data.type_refs, value)))
            .unwrap_or_else(baml_type::Ty::error)
    })
}

std::thread_local! {
    static ACTIVE_ALIAS_LOWERING: std::cell::RefCell<Vec<DeclName>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn with_active_alias_lowering<R>(head: &DeclName, f: impl FnOnce() -> R) -> R {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTIVE_ALIAS_LOWERING.with(|active| {
                active.borrow_mut().pop();
            });
        }
    }
    ACTIVE_ALIAS_LOWERING.with(|active| {
        active.borrow_mut().push(head.clone());
    });
    let _guard = Guard;
    f()
}

fn is_active_alias_lowering(head: &DeclName) -> bool {
    ACTIVE_ALIAS_LOWERING.with(|active| active.borrow().contains(head))
}

pub(crate) struct InterfaceAssocMeta {
    pub self_param: ParamTy,
    pub generic_params: Vec<ParamTy>,
    pub associated_types: Vec<(Name, Option<baml_type::Ty>)>,
}

pub(crate) fn is_type_alias_qtn(db: &dyn baml_compiler2_hir::Db, qtn: &DeclName) -> bool {
    matches!(
        crate::facts::definition_of(db, qtn),
        Some(Definition::TypeAlias(_))
    ) || matches!(
        crate::package_interface::mounted_type_row(db, qtn),
        Some(crate::package_interface::ExportedType::TypeAlias { .. })
    )
}

pub(crate) fn interface_assoc_meta(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<InterfaceAssocMeta> {
    if let Some(Definition::Interface(iface_loc)) = crate::facts::definition_of(db, qtn) {
        let data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
        let generic_params = interface_declared_params(db, iface_loc);
        let self_param = interface_frame(db, iface_loc)
            .into_iter()
            .next()
            .expect("interface frame starts with Self");
        let associated_types = data
            .associated_types
            .iter()
            .map(|assoc| {
                let default = crate::interfaces::interface_associated_type_default(
                    db,
                    iface_loc,
                    assoc.name.clone(),
                )
                .map(|(d, _)| d);
                (assoc.name.clone(), default)
            })
            .collect();
        return Some(InterfaceAssocMeta {
            self_param,
            generic_params,
            associated_types,
        });
    }
    let crate::package_interface::ExportedType::Interface {
        self_param,
        generic_params,
        associated_types,
        ..
    } = crate::package_interface::mounted_type_row(db, qtn)?
    else {
        return None;
    };
    Some(InterfaceAssocMeta {
        self_param: self_param.clone(),
        generic_params: generic_params.clone(),
        associated_types: associated_types
            .iter()
            .map(|assoc| (assoc.name.clone(), assoc.default.clone()))
            .collect(),
    })
}

pub(crate) fn validate_interface_pins<T>(
    interface: &DeclName,
    declared: &[Name],
    raw_pins: Vec<(Name, T)>,
    errors: &mut Vec<crate::diagnostics::TirTypeError>,
) -> Vec<(Name, T)> {
    let mut checked: Vec<(Name, T)> = Vec::with_capacity(raw_pins.len());
    for (name, value) in raw_pins {
        if !declared.contains(&name) {
            errors.push(crate::diagnostics::TirTypeError::UnresolvedType {
                name,
                suggestions: declared.to_vec().into_boxed_slice(),
            });
            continue;
        }
        if checked.iter().any(|(seen, _)| seen == &name) {
            errors.push(
                crate::diagnostics::TirTypeError::DuplicateAssociatedTypeBinding {
                    interface: interface.clone(),
                    name,
                },
            );
            continue;
        }
        checked.push((name, value));
    }
    checked
}

pub(crate) fn complete_existential_pins<T>(
    interface: &DeclName,
    assocs: &[(Name, Option<baml_type::Ty>)],
    pins: &mut Vec<(Name, T)>,
    error_ty: impl Fn() -> T,
    realize_default: impl Fn(&baml_type::Ty, &[(Name, T)]) -> T,
    errors: &mut Vec<crate::diagnostics::TirTypeError>,
) {
    let mut missing = Vec::new();
    for (assoc_name, default) in assocs {
        if pins.iter().any(|(n, _)| n == assoc_name) {
            continue;
        }
        if let Some(default) = default {
            let realized = realize_default(default, pins);
            pins.push((assoc_name.clone(), realized));
        } else {
            missing.push(assoc_name.clone());
        }
    }
    if !missing.is_empty() {
        for name in &missing {
            pins.push((name.clone(), error_ty()));
        }
        errors.push(
            crate::diagnostics::TirTypeError::MissingAssociatedTypeBindings {
                interface: interface.clone(),
                missing,
            },
        );
    }
    pins.sort_by(|(a, _), (b, _)| a.cmp(b));
}

fn interface_has_associated_types(db: &dyn baml_compiler2_hir::Db, qtn: &DeclName) -> bool {
    if let Some(Definition::Interface(iface_loc)) = crate::facts::definition_of(db, qtn) {
        return !baml_compiler2_hir::item_data::interface_data(db, iface_loc)
            .associated_types
            .is_empty();
    }
    matches!(
        crate::package_interface::mounted_type_row(db, qtn),
        Some(crate::package_interface::ExportedType::Interface {
            associated_types,
            ..
        }) if !associated_types.is_empty()
    )
}

fn alias_has_generic_bounds(db: &dyn baml_compiler2_hir::Db, qtn: &DeclName) -> bool {
    if let Some(Definition::TypeAlias(alias)) = crate::facts::definition_of(db, qtn) {
        return baml_compiler2_hir::item_data::type_alias_data(db, alias)
            .generic_params
            .iter()
            .any(|param| !param.bounds.is_empty());
    }
    matches!(
        crate::package_interface::mounted_type_row(db, qtn),
        Some(crate::package_interface::ExportedType::TypeAlias {
            generic_param_bounds,
            ..
        }) if generic_param_bounds.iter().any(|bounds| !bounds.is_empty())
    )
}

/// Whether `head` could possibly denote an interface at its top level — a fast
/// multi-hop syntactic pre-filter over HIR/exported alias heads so non-interface
/// alias chains (`Json`, `Message<T>`, `A20<T> -> ... -> A0<T> = T[]`,
/// `Bad<T> = T | Bad<T[]>`) never enter `type_alias_value` during lowering.
fn alias_head_may_be_interface(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    let mut cur = head.clone();
    let mut seen: Vec<DeclName> = Vec::new();
    for _ in 0..64 {
        if is_active_alias_lowering(&cur) || seen.contains(&cur) {
            return false;
        }
        seen.push(cur.clone());
        if let Some(Definition::TypeAlias(alias)) = crate::facts::definition_of(db, &cur) {
            let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
            let Some(value) = data.value else {
                return false;
            };
            let TypeRefKind::Path { path, .. } = &data.type_refs[value].kind else {
                return false;
            };
            let ctx = lower_ctx_for_file(db, alias.file(db));
            let path_head = ctx.type_path_head(path.origin(), path);
            if !matches!(path_head, PathHead::Lang(_))
                && path.len() == 1
                && data
                    .generic_params
                    .iter()
                    .any(|param| param.name == path[0])
            {
                return true;
            }
            match ctx.resolve_type(path_head, path) {
                Some(ResolvedTypeDefinition::Source(Definition::Interface(_))) => return true,
                Some(ResolvedTypeDefinition::Source(Definition::TypeAlias(next))) => {
                    let next_data = baml_compiler2_hir::item_data::type_alias_data(db, next);
                    cur = qualify_def(db, Definition::TypeAlias(next), &next_data.name);
                }
                Some(ResolvedTypeDefinition::Exported(exported)) => match *exported {
                    crate::package_interface::ExportedType::Interface { .. } => return true,
                    crate::package_interface::ExportedType::TypeAlias { qtn, .. } => cur = qtn,
                    _ => return false,
                },
                _ => return false,
            }
        } else if let Some(crate::package_interface::ExportedType::TypeAlias { resolved, .. }) =
            crate::package_interface::mounted_type_row(db, &cur)
        {
            match resolved {
                baml_type::Ty::Interface(..) | baml_type::Ty::TypeVar(_) => return true,
                baml_type::Ty::TypeAlias(next) | baml_type::Ty::GenericTypeAlias(next, _) => {
                    cur = next.clone();
                }
                _ => return false,
            }
        } else {
            return false;
        }
    }
    false
}

type UnfoldedInterfaceHead = (DeclName, Vec<LoweringTy>, Vec<(Name, LoweringTy)>);

/// If `qtn<args..>` unfolds (through a chain of aliases) to an interface head,
/// returns `(interface_qtn, interface_args, interface_pins)` with `args`
/// substituted (preserving `_` holes). Cycle-guarded and linear in chain depth.
fn unfold_alias_to_interface(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
    args: &[LoweringTy],
) -> Option<UnfoldedInterfaceHead> {
    if !alias_head_may_be_interface(db, qtn) {
        return None;
    }
    let mut cur_qtn = qtn.clone();
    let mut cur_args: Vec<LoweringTy> = args.to_vec();
    let mut seen: Vec<(DeclName, Vec<LoweringTy>)> = Vec::new();
    for _ in 0..64 {
        if is_active_alias_lowering(&cur_qtn)
            || seen.iter().any(|(q, a)| q == &cur_qtn && a == &cur_args)
        {
            return None;
        }
        seen.push((cur_qtn.clone(), cur_args.clone()));
        let (params, body) = crate::facts::uncached_generic_alias_template(db, &cur_qtn)?;
        let from_type_var = matches!(body, baml_type::Ty::TypeVar(_));
        let expanded = substitute_plain_ty_with_lowering(&body, &params, &cur_args);
        let (next_qtn, next_args) = match expanded {
            LoweringTy::Interface(iface_qtn, iface_args, iface_pins) => {
                return Some((iface_qtn, iface_args.into_vec(), iface_pins.into_vec()));
            }
            LoweringTy::TypeAlias(next) => (next, Vec::new()),
            LoweringTy::GenericTypeAlias(next, next_args) => (next, next_args.into_vec()),
            _ => return None,
        };
        if from_type_var && !alias_head_may_be_interface(db, &next_qtn) {
            return None;
        }
        cur_qtn = next_qtn;
        cur_args = next_args;
    }
    None
}

fn substitute_plain_ty_with_lowering(
    ty: &baml_type::Ty,
    params: &[ParamTy],
    args: &[LoweringTy],
) -> LoweringTy {
    fn walk(ty: &baml_type::Ty, params: &[ParamTy], args: &[LoweringTy]) -> LoweringTy {
        let map_all = |tys: &[baml_type::Ty]| -> Box<[LoweringTy]> {
            tys.iter().map(|t| walk(t, params, args)).collect()
        };
        let map_pins = |pins: &[(Name, baml_type::Ty)]| -> Box<[(Name, LoweringTy)]> {
            pins.iter()
                .map(|(n, t)| (n.clone(), walk(t, params, args)))
                .collect()
        };
        match ty {
            baml_type::Ty::TypeVar(param) => params
                .iter()
                .position(|p| p == param)
                .and_then(|idx| args.get(idx))
                .cloned()
                .unwrap_or_else(|| LoweringTy::TypeVar(param.clone())),
            baml_type::Ty::Class(qtn, inner) => LoweringTy::Class(qtn.clone(), map_all(inner)),
            baml_type::Ty::GenericTypeAlias(qtn, inner) => {
                LoweringTy::GenericTypeAlias(qtn.clone(), map_all(inner))
            }
            baml_type::Ty::Interface(qtn, inner, pins) => {
                LoweringTy::Interface(qtn.clone(), map_all(inner), map_pins(pins))
            }
            baml_type::Ty::List(inner) => LoweringTy::List(Box::new(walk(inner, params, args))),
            baml_type::Ty::Map { key, value } => LoweringTy::Map {
                key: Box::new(walk(key, params, args)),
                value: Box::new(walk(value, params, args)),
            },
            baml_type::Ty::Union(members) => LoweringTy::Union(map_all(members)),
            baml_type::Ty::Tuple(elements) => LoweringTy::Tuple(map_all(elements)),
            baml_type::Ty::Function {
                params: fparams,
                ret,
                throws,
            } => LoweringTy::Function {
                params: fparams
                    .iter()
                    .map(|p| baml_type::LoweringFunctionParamTy {
                        name: p.name.clone(),
                        ty: walk(&p.ty, params, args),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(walk(ret, params, args)),
                throws: Box::new(walk(throws, params, args)),
            },
            baml_type::Ty::Future(v, e) => LoweringTy::Future(
                Box::new(walk(v, params, args)),
                Box::new(walk(e, params, args)),
            ),
            baml_type::Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => LoweringTy::AssociatedTypeProjection {
                base: Box::new(walk(base, params, args)),
                interface: Box::new(LoweringInterface::new(
                    interface.name.clone(),
                    map_all(&interface.generics),
                    map_pins(&interface.associated_types),
                )),
                member: member.clone(),
            },
            other => other.as_lowering_ty().clone(),
        }
    }
    if params.is_empty() {
        return ty.as_lowering_ty().clone();
    }
    walk(ty, params, args)
}

/// One associated type's bound or default, lowered once in the interface
/// frame. Wrapped for the manual `salsa::SalsaValue` impl (the
/// `CallableThrows` precedent).
#[derive(Debug, Clone, PartialEq)]
pub struct AssocTypeLowering(pub Option<baml_type::Ty>);

/// The DEFAULT of associated type `member` on `interface` (`type member =
/// ...`), lowered ONCE in the interface frame with `Self` symbolic (frame
/// slot 0) - rustc's discipline for default associated types (the trait
/// definition lowers them with `Self` as an ordinary param); realization
/// at a site is positional substitution via `interface_instantiation`.
/// `None` when `member` is undeclared or has no default.
#[salsa::tracked(returns(ref))]
// A salsa query key must be owned; the by-value `Name` is the contract.
#[allow(clippy::needless_pass_by_value)]
pub fn interface_assoc_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
    member: Name,
) -> AssocTypeLowering {
    AssocTypeLowering(lower_assoc_type_ref(
        db,
        interface,
        &member,
        TypePosition::Existential,
        |assoc| assoc.default,
    ))
}

/// The declared BOUND of associated type `member` on `interface` (`type
/// member extends J`), lowered once in the interface frame - rustc's
/// `explicit_item_bounds`: what a still-rigid projection is provable
/// against. `None` when `member` is undeclared or unbounded.
#[salsa::tracked(returns(ref))]
// A salsa query key must be owned; the by-value `Name` is the contract.
#[allow(clippy::needless_pass_by_value)]
pub fn interface_assoc_bound<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
    member: Name,
) -> AssocTypeLowering {
    AssocTypeLowering(lower_assoc_type_ref(
        db,
        interface,
        &member,
        TypePosition::ConstraintHead,
        |assoc| assoc.bound,
    ))
}

fn lower_assoc_type_ref<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
    member: &Name,
    position: TypePosition,
    select: impl Fn(&baml_compiler2_hir::item_data::AssociatedTypeData) -> Option<TypeRefId>,
) -> Option<baml_type::Ty> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let assoc = data
        .associated_types
        .iter()
        .find(|assoc| assoc.name == *member)?;
    let type_ref = select(assoc)?;
    let ctx = lower_ctx_for_file(db, interface.file(db))
        .with_frame(interface_frame(db, interface))
        .with_bounds(interface_scope_bounds(db, interface));
    Some(reject_holes(&ctx.lower_type_ref_at(
        &data.type_refs,
        type_ref,
        position,
    )))
}

/// Splits a lowered `throws` clause into its named members and whether it
/// carries an open slot (`_`): spec Functions rule 3, `throws T | _`
/// declares the named types AND opens the remainder to inference. The
/// hole is only meaningful as a top-level member; nested holes stay
/// ruling-4 rejections through `reject_holes` on the named part.
fn throws_clause_parts(ty: &LoweringTy) -> (baml_type::Ty, bool) {
    let members: Vec<&LoweringTy> = match ty {
        LoweringTy::Union(members) => members.iter().collect(),
        _ => vec![ty],
    };
    let mut named = Vec::new();
    let mut open = false;
    for member in members {
        if matches!(member, LoweringTy::Infer) {
            open = true;
        } else {
            named.push(reject_holes(member));
        }
    }
    let named = match named.len() {
        0 => baml_type::Ty::Never,
        1 => named.pop().expect("checked len"),
        _ => baml_type::Ty::Union(named.into()),
    };
    (named, open)
}

#[cfg(test)]
pub(crate) fn test_find_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    fn_name: &str,
) -> FunctionLoc<'db> {
    baml_compiler2_hir::package::package_items(db, root)
        .namespaces
        .values()
        .flat_map(|ns| ns.values.iter())
        .find_map(|(name, def)| match def {
            Definition::Function(f) if name.as_str() == fn_name => Some(*f),
            _ => None,
        })
        .unwrap_or_else(|| panic!("function `{fn_name}` not found"))
}

#[cfg(test)]
mod compiler_alias_tests {
    use super::*;
    use crate::test_heads;

    #[test]
    fn compiler_aliases_do_not_create_nominal_media_classes() {
        let lang = test_heads::lang();
        for primitive in baml_type::PrimitiveType::ALL {
            let alias = compiler_aliases::by_target(AliasTarget::Primitive(primitive));
            let name = alias.definition.unwrap().decl_name(lang).unwrap();
            let expected = baml_type::Ty::from_primitive(primitive);
            assert_eq!(
                class_ty(lang, name.clone(), vec![]),
                Ty::from_plain(&expected)
            );
            assert_eq!(
                class_lowering_ty(lang, name, vec![]),
                LoweringTy::from(&expected)
            );
        }
    }

    #[test]
    fn compiler_aliases_preserve_user_defined_names() {
        let lang = test_heads::lang();
        for path in [
            "user.String",
            "user.Image",
            "user.Array",
            "baml.other.Image",
        ] {
            let wire = baml_type::TypeName::from_dotted_path(path);
            let name = test_heads::new(
                wire.package().clone(),
                wire.namespace().clone(),
                wire.name().clone(),
            );
            assert!(
                matches!(class_ty(lang, name.clone(), vec![]).kind(), InferTy::Class(actual, _) if actual == &name)
            );
            assert!(
                matches!(class_lowering_ty(lang, name.clone(), vec![]), LoweringTy::Class(actual, _) if actual == name)
            );
        }
    }

    #[test]
    fn compiler_aliases_stay_nominal_without_the_language_root() {
        // A carrier spelled in a package that is not the installed `baml`
        // root is an ordinary class: identity is the root, not the name.
        let name = compiler_aliases::by_target(AliasTarget::Media(baml_type::MediaKind::Image))
            .definition
            .unwrap()
            .decl_name(test_heads::lang())
            .unwrap();
        assert!(matches!(
            class_ty(LangRoots::default(), name.clone(), vec![]).kind(),
            InferTy::Class(actual, _) if actual == &name
        ));
    }

    /// Inference mints a class type only through [`class_ty`], so a builtin's
    /// carrier class (`baml.Float`) always becomes the builtin (`float`). A
    /// textual check, so it sees the two spellings a construction takes, an
    /// interned class head and a match arm producing one; a match arm that
    /// rebuilds a class it was given keeps that class's head and is listed.
    #[test]
    fn class_types_are_minted_only_through_class_ty() {
        // (file, constructions), sorted: the ingestion of a lowered class
        // whose head `class_lowering_ty` has decided, and `class_ty` itself.
        const ALLOWED: &[(&str, usize)] = &[("infer.rs", 1), ("lower.rs", 1)];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut pending = vec![src.clone()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("test_heads.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                // Test modules sit at the end of a file and build fixtures.
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
                let count = ["intern(InferTy::Class(", "=>InferTy::Class("]
                    .iter()
                    .map(|spelling| code.matches(spelling).count())
                    .sum::<usize>();
                if count > 0 {
                    let file = path.strip_prefix(&src).unwrap().display().to_string();
                    found.push((file, count));
                }
            }
        }
        found.sort();
        let allowed: Vec<(String, usize)> = ALLOWED
            .iter()
            .map(|(file, count)| ((*file).to_string(), *count))
            .collect();
        assert_eq!(
            found, allowed,
            "a class type is minted outside `class_ty`; build it with `class_ty` so the \
             compiler alias table decides whether it is a builtin"
        );
    }

    #[test]
    fn unfold_alias_to_interface_visits_nested_same_alias_with_different_args() {
        let source = "\
interface Marker {}
type Id<T> = T
type ApplyTwice<T> = Id<Id<T>>
function f<X extends ApplyTwice<Marker>>(x: X) -> X { x }
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let func = test_find_function(&db, root, "f");
        let diags = signature_lowering_diagnostics(&db, func);
        assert!(diags.is_empty(), "expected clean unfolding, got {diags:?}");
        let bounds = function_generic_bounds(&db, func);
        let x_bounds: Vec<&baml_type::Interface> = bounds.values().flatten().collect();
        assert_eq!(x_bounds.len(), 1);
        assert_eq!(x_bounds[0].name.name().as_str(), "Marker");
    }

    #[test]
    fn package_decl_cycles_rejects_identity_alias_cycle() {
        let (db, root) = crate::test_heads::make_test_db("type Id<T> = T\ntype Bad = Id<Bad>\n");
        let cycles = package_decl_cycles(&db, root);
        assert!(
            cycles
                .invalid_aliases
                .iter()
                .any(|n| n.name().as_str() == "Bad"),
            "expected `Bad = Id<Bad>` to be flagged as cyclic, got {cycles:?}"
        );
    }

    #[test]
    fn signature_associated_type_pins_check_member_bounds() {
        let source = "\
interface Marker {}
interface Iter { type Item extends Marker }
type P<T> = Iter<Item = T>
class Good {}
implement Marker for Good {}
function direct_bad(x: Iter<Item = int>) -> int { 1 }
function alias_bad(x: P<int>) -> int { 1 }
function alias_ok(x: P<Good>) -> int { 1 }
function generic_ok<T>(x: P<T>) -> int { 1 }
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let has_pin_bound_err = |fn_name: &str| {
            let func = test_find_function(&db, root, fn_name);
            let diags = signature_lowering_diagnostics(&db, func);
            (
                diags.iter().any(|(_, e)| {
                    matches!(
                        e,
                        crate::diagnostics::TirTypeError::AssociatedTypeBindingViolatesBound { .. }
                    )
                }),
                diags,
            )
        };

        let (found, diags) = has_pin_bound_err("direct_bad");
        assert!(
            found,
            "direct_bad: expected AssociatedTypeBindingViolatesBound, got {diags:?}"
        );
        let (found, diags) = has_pin_bound_err("alias_bad");
        assert!(
            found,
            "alias_bad: expected AssociatedTypeBindingViolatesBound, got {diags:?}"
        );
        let (_, ok_diags) = has_pin_bound_err("alias_ok");
        assert!(
            ok_diags.is_empty(),
            "alias_ok: expected no errors, got {ok_diags:?}"
        );
        let (_, gen_diags) = has_pin_bound_err("generic_ok");
        assert!(
            gen_diags.is_empty(),
            "generic_ok: expected no errors, got {gen_diags:?}"
        );
    }

    #[test]
    fn package_decl_cycles_resolves_mounted_alias_templates() {
        use salsa::Setter as _;

        #[salsa::db]
        #[derive(Clone)]
        struct MountedTestDb {
            storage: salsa::Storage<Self>,
            roots: Option<baml_base::SourceRootTable>,
        }
        #[salsa::db]
        impl salsa::Database for MountedTestDb {}
        #[salsa::db]
        impl baml_compiler2_hir::Db for MountedTestDb {
            fn source_roots(&self) -> baml_base::SourceRootTable {
                self.roots.expect("roots set")
            }
        }

        // Build and export the `app` package interface.
        let app_bytes = {
            let mut export_db = MountedTestDb {
                storage: salsa::Storage::default(),
                roots: None,
            };
            let app_root = baml_base::SourceRoot::new(
                &export_db,
                baml_base::SourceRootKind::Workspace,
                Some(Name::new("app")),
                Vec::new(),
                None,
                Vec::new(),
            );
            let app_file = baml_base::SourceFile::new(
                &export_db,
                "type Id<T> = T\ntype Wrap<T> = T[]\n".to_string(),
                baml_base::SourcePath::new("lib.baml").unwrap(),
                baml_base::FileId::new(0),
                app_root,
            );
            app_root.set_files(&mut export_db).to(vec![app_file]);
            export_db.roots = Some(baml_base::SourceRootTable::new(&export_db, vec![app_root]));
            crate::package_interface::export_interface(&export_db, app_root)
                .encode_artifact()
                .expect("encode app interface")
        };

        // Mount `app` as a source-less dependency of `user`.
        let mut db = MountedTestDb {
            storage: salsa::Storage::default(),
            roots: None,
        };
        let mounted_app = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Dependency,
            Some(Name::new("app")),
            Vec::new(),
            Some(app_bytes),
            Vec::new(),
        );
        let user_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("app"),
                root: mounted_app,
            }],
        );
        let user_file = baml_base::SourceFile::new(
            &db,
            "\
type Bad = app.Id<Bad>
class Node { next: app.Id<Node> }
type Ok = app.Wrap<Ok>
"
            .to_string(),
            baml_base::SourcePath::new("main.baml").unwrap(),
            baml_base::FileId::new(1),
            user_root,
        );
        user_root.set_files(&mut db).to(vec![user_file]);
        db.roots = Some(baml_base::SourceRootTable::new(
            &db,
            vec![mounted_app, user_root],
        ));

        let cycles = package_decl_cycles(&db, user_root);
        assert!(
            cycles
                .invalid_aliases
                .iter()
                .any(|n| n.name().as_str() == "Bad"),
            "expected `Bad = app.Id<Bad>` to be flagged as cyclic, got {cycles:?}"
        );
        assert!(
            !cycles
                .invalid_aliases
                .iter()
                .any(|n| n.name().as_str() == "Ok"),
            "expected `Ok = app.Wrap<Ok>` to remain valid, got {cycles:?}"
        );
        assert!(
            cycles
                .class_cycles
                .iter()
                .any(|members| members.iter().any(|n| n.name().as_str() == "Node")),
            "expected `class Node {{ next: app.Id<Node> }}` to be flagged as cyclic, got {cycles:?}"
        );
    }
}

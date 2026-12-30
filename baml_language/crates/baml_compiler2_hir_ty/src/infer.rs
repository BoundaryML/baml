//! Body type inference: `infer_body` walks one body owner's expression tree
//! with an `InferenceContext` over an [`unify::InferenceTable`].
//!
//! S9 state: bidirectional checking. `infer_expr` synthesizes with an
//! `Expectation` flowing down (informing shape: container elements,
//! if-branch pass-through, lambda signature deduction); `check_expr`
//! additionally emits a `Sub` constraint, discharged eagerly per the settled
//! design - invariant heads decay to `Eq`, ground pairs ask the canonical
//! oracle, var-headed pairs deposit bounds, the irreducible residue defers
//! to finish. Control-flow merge points join through `union_of` - the
//! canonical union when members are var-free, syntactic until resolution
//! otherwise (never fabricated at variables - ruling 1);
//! `Diverges` tracks never-propagation. Value paths resolve through one
//! entry (`resolve_value_path`); lambdas deduce unwritten signature slots
//! from the expected function type and their bodies type in the owner's
//! table under the lambda's scope. Constructs the engine does not handle
//! yet still record the `Error` sentinel and upgrade slice by slice.

mod annotation;
mod call;
mod const_fold;
mod expect;
mod expr;
pub(crate) mod flow;
mod frames;
mod instantiate;
mod lambda;
mod member;
mod object;
pub(crate) mod obligations;
mod operators;
pub(crate) mod pat;
mod path;
mod pending;
mod reachability;
mod relate;
mod result;
mod solve;
mod stmt;
mod throws;
pub mod trace_hooks;
pub(crate) mod truthy;
pub mod unify;
mod writeback;

use std::{cell::RefCell, sync::Arc};

use baml_compiler2_ast::{
    ArrayExprElement, Expr, ExprBody, ExprId, MapExprMember, ObjectExprField, PatId, Pattern,
    PropertySyntax, Stmt, StmtId, traverse::BodyNode,
};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    body_type_refs::{BodyTypeRefId, BodyTypeRefs},
    contributions::Definition,
    loc::DeclRef,
    package::PathHead,
    scope::FileScopeId,
    semantic_index::{
        BindingId, BindingKind, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex,
        PathResolution,
    },
};
/// Re-exported for the sibling modules that ask whether a parameter is a
/// block-scoped binding; the bit itself is defined with `ParamTy`.
pub(crate) use baml_type::SCOPED_PARAM_BIT;
use baml_type::{
    Freshness, Literal, Name,
    interned::{ClosedTy, InferInterface, InferTy, Ty, TyVocabulary as _},
    normalize::canonical_union_interned,
};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

pub(crate) use self::result::WorkingResult;
pub use self::result::{
    Adjust, Adjustment, CallPlan, CallTypeArgPlan, InferenceResult, MemberResolution, MethodCallee,
    ParamBinding, PathBase, Receiver, RecordedSite, ResolvedPath, ResolvedPathSegment,
    ScopedTypeBinding, WrittenSegment,
};
use self::{
    const_fold::{const_fold_binary, negate_literal},
    flow::{CondFacts, ShortCircuit, TestPosition},
    frames::{FrameKind, ReturnFrame, Returned},
    pending::PendingDiag,
};
use crate::{
    callable::{
        callable_display_name, callable_generic_frame, callable_owner_type, callable_signature,
        callable_takes_self, callable_throws_of, callable_user_generic_params,
        instantiate_callable_signature,
    },
    diagnostics::{
        ImplicitUnitForm, LoopHeaderSlot, ScopedTypeEscapeKind, SpreadContainer, UnitContext,
    },
    extern_loc::{
        ClassRef, EnumRef, FunctionRef, ImplRef, InterfaceRef, extern_class_method,
        extern_class_row, extern_function_row, extern_interface_method, mounted_class_loc,
    },
    facts::Facts,
    infer::unify::InferenceTable,
    lower::{
        LowerCtx, function_generic_frame, function_signature, lower_ctx_for_file, substitute_params,
    },
    package_interface::ResolvedValue,
    render::Spell,
};

/// Negate a numeric literal into the negative literal TYPE (ruling 2:
/// `-1` is a type, TS parity). Freshness carries through. `None` skips
/// the fold for non-numeric literals. Int negation wraps as the VM's does:
/// `-int.min_value()` is `int.min_value()`.
/// Where a type-qualified reference's OWN generic args come from -
/// r-a's `substs_from_path` split: the call site's turbofish channel,
/// or fresh variables for a value-position reference.
#[derive(Clone, Copy)]
enum OwnArgs {
    Call(ExprId),
    /// A call whose first `usize` explicit type arguments were already
    /// consumed by a generic class-alias qualifier (e.g. `Box<int>.new(1)`).
    CallSkip(ExprId, usize),
    Fresh,
}

impl OwnArgs {
    fn call_id(self) -> Option<ExprId> {
        match self {
            OwnArgs::Call(call) | OwnArgs::CallSkip(call, _) => Some(call),
            OwnArgs::Fresh => None,
        }
    }

    fn call_with_skip(self) -> Option<(ExprId, usize)> {
        match self {
            OwnArgs::Call(call) => Some((call, 0)),
            OwnArgs::CallSkip(call, skip) => Some((call, skip)),
            OwnArgs::Fresh => None,
        }
    }
}

/// A hole-carrying body annotation whose generic-argument well-formedness check
/// is deferred until the fulfillment fixpoint has solved its holes.
struct DeferredAnnotationWf {
    type_ref: BodyTypeRefId,
    ty: Ty,
    extra_alias_checks: Vec<Ty>,
    scoped_bounds: Vec<(baml_type::ParamTy, Vec<baml_type::Interface>)>,
}

/// Cached body-annotation lowering plus any intrinsic annotation diagnostics
/// captured during a silent pattern probe so the committed walk still reports
/// them exactly once.
struct CachedAnnotation<'db> {
    ty: Ty,
    diags: Vec<PendingDiag<'db>>,
    diags_emitted: bool,
}

/// The generic parameters, bounds, and body of a resolved type alias.
struct ResolvedTypeAliasInfo {
    params: Vec<baml_type::ParamTy>,
    bounds: FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
    body: baml_type::Ty,
}

/// The written/alias-carried halves of a qualified item reference's qualifier:
/// an optional written `Self` type (present in `(Base as I).item` and impl
/// statics, absent in `Alias.item`), plus any pinned interface generic
/// arguments and associated-type bindings.
struct WrittenQualifier {
    qself: Option<Ty>,
    generics: Vec<Ty>,
    associated_types: Vec<(baml_type::Name, Ty)>,
}

/// A union of members that may still contain inference variables: canonical
/// when every member is closed, structural until then.
pub(crate) fn union_of_tys(facts: &crate::facts::Facts<'_>, members: &[Ty]) -> Ty {
    let closed: Result<Vec<_>, _> = members
        .iter()
        .map(baml_type::interned::ClosedTy::try_from)
        .collect();
    match closed {
        Ok(closed) => canonical_union_interned(&closed, facts).into_ty(),
        Err(baml_type::interned::OpenTy) => syntactic_union(members),
    }
}

/// The STRUCTURAL third of union canonicalization, safe on
/// var-carrying members: flatten nested unions, drop `never`, dedup
/// identical members, collapse the empty union to `never` and the
/// singleton to its member. rustc keeps aggregate constructors
/// invariant-preserving the same way (a `dyn` existential-predicate
/// list is sorted and deduped BY CONSTRUCTION), and TS's
/// `getUnionType` flattens/dedups structurally before any semantic
/// work. The SEMANTIC pieces - absorption, literal-into-base - stay
/// with the oracle-consulting canonical path, which requires var-free
/// input. Without the collapse, `Union([?0])` leaks into unification,
/// whose union arm is positional - it could never unify with the
/// solved member.
fn syntactic_union(members: &[Ty]) -> Ty {
    fn push(flat: &mut Vec<Ty>, ty: &Ty) {
        match ty.kind() {
            InferTy::Union(inner) => {
                for member in inner {
                    push(flat, member);
                }
            }
            InferTy::Never => {}
            _ => {
                if !flat.contains(ty) {
                    flat.push(ty.clone());
                }
            }
        }
    }
    let mut flat: Vec<Ty> = Vec::new();
    for member in members {
        push(&mut flat, member);
    }
    match flat.len() {
        0 => Ty::never(),
        1 => flat.pop().expect("length checked"),
        _ => Ty::union(flat),
    }
}

/// Reduction budget for the finalize-time projection pass: bounds a
/// reduction CHAIN (`(A as I).X` -> `(B as J).Y` -> ...), the same
/// discipline as the canonical walk's fuel. Any real chain is far
/// shorter; a cyclic binding is a declaration-level error caught
/// elsewhere.
pub(crate) const PROJECTION_FINALIZE_FUEL: u32 = 32;

/// Depth budget for the role-marker walk over an interpolated type; a
/// recursive alias (`baml.json.json`) would otherwise never bottom out.
const ROLE_MARKER_FUEL: u8 = 16;

/// Inference side tables for one body owner, keyed by arena ids, mirroring
/// rust-analyzer's `InferenceResult`. Generic over the type vocabulary: the
/// public artifact (the default `T = baml_type::Ty`) is PLAIN-NATIVE —
/// `finish` disposes of every inference variable and materializes through
/// the one seam (`materialize_ty`), so no interned handle escapes
/// inference. The engine itself records in the working instantiation
/// ([`WorkingResult`], `T =` interned `Ty`), its native vocabulary.
/// Which BEP-049 SS10 rule a tagged-template tag broke.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TaggedTagIssue {
    NotAFunction,
    NotMarked,
    BadBodyParam,
}

/// What the lowering→inference ingestion does with a written `_` hole.
#[derive(Debug, Clone, Copy, PartialEq)]
enum IngestHoles {
    /// An annotation-position hole: legal, anchored for unsolved reporting.
    Anchored(HoleAnchor),
    /// An expression-position hole: unconditionally diagnosed (E0147),
    /// instantiated only for recovery.
    ExprPosition(ExprId),
}

/// Where a written `_` hole sits: a body-position type annotation's ref.
#[derive(Debug, Clone, Copy, PartialEq)]
enum HoleAnchor {
    TypeRef(BodyTypeRefId),
}

/// Where an inference variable came from and the user-facing type that
/// contains it. Writeback uses this to report unsolved variables before
/// replacing them with the error sentinel.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InferVarOrigin {
    TypeMustBeKnown {
        location: crate::diagnostics::DiagnosticLocation,
        containing_type: Ty,
    },
    LambdaParameter {
        lambda: ExprId,
        parameter_index: usize,
        name: baml_type::Name,
    },
    /// A generic parameter's instantiation slot at a use site that wrote
    /// no argument for it - a call, a construction, a member value. Left
    /// unsolved, it is E0002 (cannot infer type parameter) at the site.
    /// The parameter is its frame identity: two parameters spelled alike
    /// (an owner's and a method's) are two slots. An `effect` slot is a
    /// generic that occurs only in `throws` positions, which defaults to
    /// `never` instead of reporting; a class holding a value slot never
    /// defaults, whatever else it holds.
    TypeParameter {
        site: ExprId,
        param: baml_type::ParamTy,
        effect: bool,
    },
}

/// The accumulators the walk writes through, which a probe marks and
/// truncates as one value: each grows at its end, so a mark is a length
/// and the rollback a truncation (an entry may be amended in place before
/// finish; none is removed from the middle).
///
/// A probe relates types to learn whether they COULD relate and must leave
/// no trace of the attempt. The table's snapshot covers the union-find and
/// the bound ledger; these cover what the relation writes through on the
/// way - `sub` reports scoped escapes and registers obligations, resolution
/// defers pairs it cannot decide yet, checking stashes provisional
/// re-checks, and every road queues diagnostics. [`Journals::mark`] and
/// [`Journals::truncate_to`] destructure the whole struct, so a new journal
/// cannot be added without deciding its rollback.
#[derive(Default)]
struct Journals<'db> {
    /// The irreducible `Sub` residue: pairs that were neither ground nor
    /// var-headed nor decomposable when emitted; re-examined at finish once
    /// resolution has run.
    deferred_subs: Vec<(Ty, Ty, Option<ExprId>)>,
    /// The obligation worklist: registered during the walk, discharged at
    /// finish interleaved with bound resolution.
    obligations: Vec<obligations::Pending>,
    /// Pending diagnostics: anchored on arena ids, interned payloads;
    /// finalized into `InferenceResult::diagnostics` (plain types) at
    /// finish - r-a's `InferenceDiagnostic` discipline.
    pending_diags: Vec<PendingDiag<'db>>,
    /// Escapes refused with no anchor to report at (a relation reached from
    /// a pattern walk or a bound replay): each waits for the block that
    /// binds its parameter to close and is reported at that block's tail.
    anchorless_escapes: Vec<(baml_type::ParamTy, Ty)>,
    /// Ground values that checked against then-open expectations by
    /// depositing bounds; re-judged once the vars solve.
    provisional_checks: Vec<(ExprId, Ty, Ty)>,
    /// User-source origins for ordinary inference variables that require a
    /// concrete solution, in registration order: the order makes diagnostic
    /// selection stable when several source variables unify into one
    /// unresolved class.
    infer_var_origins:
        indexmap::IndexMap<baml_type::interned::InferVar, InferVarOrigin, FxBuildHasher>,
}

/// The length of every journal when a probe opened.
#[derive(Clone, Copy)]
struct JournalMark {
    deferred_subs: usize,
    obligations: usize,
    pending_diags: usize,
    anchorless_escapes: usize,
    provisional_checks: usize,
    infer_var_origins: usize,
}

impl Journals<'_> {
    fn mark(&self) -> JournalMark {
        let Journals {
            deferred_subs,
            obligations,
            pending_diags,
            anchorless_escapes,
            provisional_checks,
            infer_var_origins,
        } = self;
        JournalMark {
            deferred_subs: deferred_subs.len(),
            obligations: obligations.len(),
            pending_diags: pending_diags.len(),
            anchorless_escapes: anchorless_escapes.len(),
            provisional_checks: provisional_checks.len(),
            infer_var_origins: infer_var_origins.len(),
        }
    }

    /// Discards everything appended since `mark`.
    fn truncate_to(&mut self, mark: JournalMark) {
        let JournalMark {
            deferred_subs,
            obligations,
            pending_diags,
            anchorless_escapes,
            provisional_checks,
            infer_var_origins,
        } = mark;
        self.deferred_subs.truncate(deferred_subs);
        self.obligations.truncate(obligations);
        self.pending_diags.truncate(pending_diags);
        self.anchorless_escapes.truncate(anchorless_escapes);
        self.provisional_checks.truncate(provisional_checks);
        self.infer_var_origins.truncate(infer_var_origins);
    }
}

/// Where a speculative probe started; see [`Journals`].
///
/// `type_mismatches` is a keyed, first-writer-wins map rather than a
/// journal, so it cannot be truncated; nothing on a probe road writes it
/// (its only writer is the checking road, which a probe does not take) and
/// the rollback asserts as much.
struct ProbeCheckpoint {
    table: unify::Snapshot,
    journals: JournalMark,
    type_mismatches: usize,
}

/// What a channel's contributions are judged against: the `throws` clause
/// of the callable that owns the channel - written on the owner or a lambda,
/// taken from the expected function type for a lambda without one - or
/// nothing, for a channel that only collects (a `catch` base, a tagged
/// template's flatten block).
#[derive(Debug, Clone, Default)]
enum ThrowsClause {
    /// No closed clause: the effect is inferred from the contributions.
    #[default]
    Inferred,
    /// `throws T | _` (spec Functions rule 3): `named` joins the inferred
    /// remainder on the surface, and the contract check is suspended.
    Open { named: Ty },
    /// `throws T`: the contract every contribution is checked against, and
    /// the surface verbatim.
    Closed(Ty),
}

impl ThrowsClause {
    /// The clause as a contract, when it is one.
    fn closed(&self) -> Option<&Ty> {
        match self {
            ThrowsClause::Closed(declared) => Some(declared),
            ThrowsClause::Inferred | ThrowsClause::Open { .. } => None,
        }
    }
}

/// The effects one callable (or one `catch` base) accumulates: `throw`
/// sites and callee throws contribute into the innermost open channel.
#[derive(Debug, Clone, Default)]
struct ThrowsChannel {
    clause: ThrowsClause,
    contributions: Vec<(ExprId, Ty)>,
}

#[derive(Debug, Clone)]
struct ThrowsContract {
    declared: Ty,
    contributions: Vec<(ExprId, Ty)>,
    at: ExprId,
}

/// A kind of report the walk holds quiet while inside a construct that
/// will judge it later, or that makes it noise.
#[derive(Debug, Clone, Copy)]
enum Suppress {
    /// A member lookup that is a PROBE (TIR's `suppress_member_lookup_errors`
    /// discipline): a failed lookup reports only when no fallback tier
    /// remains - probes stay silent, the committed frame reports.
    MemberProbe,
    /// An optional-call callee inferred as an ordinary expression. Its
    /// arguments still provide specialization evidence after the callee
    /// has been typed, so a generic value diagnostic must remain
    /// conditional until the whole call has been checked.
    OptionalCallee,
    /// An or-pattern alternative, where the dead-pattern overlap check
    /// probes SILENTLY: one alt that can't match is fine (rustc's rule);
    /// only the whole `|` chain failing to overlap reports, from the chain's
    /// own frame.
    OrPattern,
    /// A silent `is` test: a disjoint runtime type test is legal and
    /// answers `false`, so the dead-pattern checks are quiet under it too -
    /// except the tuple type test, which reports for a plain test, silent
    /// or not, and is quiet only inside an alternative or a rejected rest.
    SilentTest,
    /// The subtree of an already-REJECTED rest sub-pattern. The subtree
    /// still lowers (bindings must record, no unresolved-name cascades)
    /// but further rest-shape reports and dead-pattern mismatches inside
    /// it are noise after the one rejection at the outermost structural
    /// link.
    RestReject,
}

/// An `OptionalChain` while its links are typed.
#[derive(Default)]
struct ChainFrame {
    /// Whether some `?.` link's base was nullable: the boundary unions
    /// `null` back into the chain's result.
    nullable: bool,
    /// The state after the first `?.` link's base ran, which is where the
    /// rest of the chain is skipped from when that base is null; set by the
    /// link, rejoined at the boundary ([`InferenceContext::rejoin_skipped`]).
    skip: Option<flow::SkipPoint>,
}

/// How many constructs of each [`Suppress`] kind enclose the current point.
#[derive(Debug, Default)]
struct Suppressions {
    member_probe: u32,
    optional_callee: u32,
    or_pattern: u32,
    silent_test: u32,
    rest_reject: u32,
}

impl Suppressions {
    fn depth(&self, what: Suppress) -> u32 {
        match what {
            Suppress::MemberProbe => self.member_probe,
            Suppress::OptionalCallee => self.optional_callee,
            Suppress::OrPattern => self.or_pattern,
            Suppress::SilentTest => self.silent_test,
            Suppress::RestReject => self.rest_reject,
        }
    }

    fn depth_mut(&mut self, what: Suppress) -> &mut u32 {
        match what {
            Suppress::MemberProbe => &mut self.member_probe,
            Suppress::OptionalCallee => &mut self.optional_callee,
            Suppress::OrPattern => &mut self.or_pattern,
            Suppress::SilentTest => &mut self.silent_test,
            Suppress::RestReject => &mut self.rest_reject,
        }
    }
}

/// Why a written constructor head yields no class to construct.
enum ConstructorMiss {
    /// The head resolves to nothing, or to an item that is neither a class
    /// nor an alias: reported as an unresolved constructor type.
    Unresolved,
    /// The head is a type parameter or a scoped `type` binding: it shadows
    /// every item and denotes no class to construct.
    TypeParameter,
    /// The head is an alias of a type no object literal can construct:
    /// already reported precisely.
    Reported,
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for InferenceResult<'_> {}

fn infer_function_body_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    // The fixpoint seed for the signature/throws cycle
    // (`infer_body -> function_signature -> callable_throws ->
    // infer_body`): an empty result whose effect is `never`, consistent
    // with `callable_throws`' own seed.
    InferenceResult::default()
}

type LetOwnerKey = (baml_base::SourceFile, u32);

thread_local! {
    static IN_FLIGHT_LET_OWNERS: RefCell<std::collections::HashSet<LetOwnerKey>> =
        RefCell::new(std::collections::HashSet::new());
}

fn let_owner_key(
    db: &dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'_>,
) -> LetOwnerKey {
    (let_binding.file(db), let_binding.id(db).as_u32())
}

fn let_owner_is_in_flight(
    db: &dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'_>,
) -> bool {
    let key = let_owner_key(db, let_binding);
    IN_FLIGHT_LET_OWNERS.with(|owners| owners.borrow().contains(&key))
}

struct InFlightLetOwner {
    key: LetOwnerKey,
    inserted: bool,
}

impl InFlightLetOwner {
    fn enter(
        db: &dyn baml_compiler2_hir::Db,
        let_binding: baml_compiler2_hir::loc::LetLoc<'_>,
    ) -> Self {
        let key = let_owner_key(db, let_binding);
        let inserted = IN_FLIGHT_LET_OWNERS.with(|owners| owners.borrow_mut().insert(key));
        Self { key, inserted }
    }
}

impl Drop for InFlightLetOwner {
    fn drop(&mut self) {
        if self.inserted {
            IN_FLIGHT_LET_OWNERS.with(|owners| {
                owners.borrow_mut().remove(&self.key);
            });
        }
    }
}

fn infer_let_body_cycle_initial<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    use crate::diagnostics::{DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError};

    let mut result = InferenceResult::default();
    let body = baml_compiler2_hir::body::let_body(db, let_binding);
    if let baml_compiler2_hir::body::LetBody::Expr(body) = body.as_ref()
        && let Some(root) = body.root_expr
    {
        result.type_of_expr.insert(root, baml_type::Ty::error());
        result.diagnostics.push(TirDiagnostic {
            error: TirTypeError::CannotInferType,
            severity: DiagnosticSeverity::Error,
            primary: DiagnosticLocation::Expr(root),
            related: Vec::new(),
        });
    }
    result
}

/// TRACKED (S2/S3): the crate's central query, per function. Inputs are
/// span-free by construction - the HIR body, the item type refs, the
/// body type refs, and the semantic index's structural joins (the
/// lambda-scope map replaced the last span dependence) - and the
/// `PartialEq` comparison gives downstream consumers early cutoff on
/// unchanged results.
#[salsa::tracked(returns(ref), cycle_initial = infer_function_body_cycle_initial)]
fn infer_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::Function(function))
}

/// TRACKED (S2/S3): top-level `let` bodies. Mutually recursive lets are an
/// error, so the query has an error-typed cycle seed while the explicit
/// in-flight set normally diagnoses before Salsa must recover.
#[salsa::tracked(returns(ref), cycle_initial = infer_let_body_cycle_initial)]
fn infer_let_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    let _in_flight = InFlightLetOwner::enter(db, let_binding);
    infer_body_impl(db, BodyOwnerId::Let(let_binding))
}

/// TRACKED: a function's parameter-default arena as its own inference
/// root (r-a's `DefWithBodyId::VariantId` shape - small expression
/// contexts are ordinary body owners). No cycle seed: nothing on the
/// signature road consults default inference.
#[salsa::tracked(returns(ref))]
fn infer_parameter_defaults<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::ParameterDefaults(function))
}

/// TRACKED: a class's typed-tag argument expressions as its own inference root.
#[salsa::tracked(returns(ref))]
fn infer_class_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> InferenceResult<'db> {
    if crate::tags::checked_class_tags(db, class)
        .arg_checks
        .is_empty()
    {
        return InferenceResult::empty(baml_type::Ty::Never);
    }
    infer_body_impl(db, BodyOwnerId::ClassTags(class))
}

/// TRACKED: an enum's typed-tag argument expressions as its own inference root.
#[salsa::tracked(returns(ref))]
fn infer_enum_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: baml_compiler2_hir::loc::EnumLoc<'db>,
) -> InferenceResult<'db> {
    if crate::tags::checked_enum_tags(db, enm)
        .arg_checks
        .is_empty()
    {
        return InferenceResult::empty(baml_type::Ty::Never);
    }
    infer_body_impl(db, BodyOwnerId::EnumTags(enm))
}

/// The bounds the owner declared — the param env a body owner's inference
/// runs in (each rigid type variable's declared bound conjunction), in the
/// declaration side's own plain vocabulary (the lowering ctx and the fact
/// oracle take it directly).
pub(crate) fn owner_declared_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>> {
    match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            crate::lower::function_generic_bounds(db, function)
        }
        BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => {
            FxHashMap::default()
        }
    }
}

/// Infers types for one body owner (function or top-level let), keyed by
/// the S1 `BodyOwnerId` (rust-analyzer's `DefWithBodyId` shape). Lambdas
/// are typed inside their owner's run; parameter defaults get their own
/// inference root later. A plain dispatcher over the per-loc tracked
/// queries (HIR's `body`/`body_scope` shape - `BodyOwnerId` is an
/// ordinary enum, not a salsa struct).
pub fn infer_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db InferenceResult<'db> {
    match owner {
        BodyOwnerId::Function(function) => infer_function_body(db, function),
        BodyOwnerId::Let(let_binding) => infer_let_body(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => infer_parameter_defaults(db, function),
        BodyOwnerId::ClassTags(class) => infer_class_tags(db, class),
        BodyOwnerId::EnumTags(enm) => infer_enum_tags(db, enm),
    }
}

/// A body's inference result in the run-time type vocabulary: what code
/// generation lowers from.
pub type CheckedInferenceResult<'db> =
    InferenceResult<'db, baml_type::RuntimeTy<baml_type::DeclName>>;

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedInferenceResult<'_> {}

/// Why a body has no [`CheckedInferenceResult`]: it did not check clean.
#[derive(Debug, Clone, PartialEq)]
pub enum UncheckedBody {
    /// The body has an error diagnostic.
    ErrorDiagnostic,
    /// A recorded type carries the error sentinel, the trace of a report.
    ErrorSentinel {
        site: RecordedSite,
        ty: baml_type::Ty,
    },
}

// SAFETY: This type owns its data and names no database lifetime.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for UncheckedBody {}

impl std::fmt::Display for UncheckedBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UncheckedBody::ErrorDiagnostic => {
                f.write_str("code generation reached a body with an error diagnostic")
            }
            UncheckedBody::ErrorSentinel { site, ty } => write!(
                f,
                "the error sentinel survived to code generation at {site:?}: {ty:?}"
            ),
        }
    }
}

/// [`infer_body`]'s result for a body that checked clean, with every type
/// it records in the run-time vocabulary. A body with an error diagnostic,
/// or one that records the error sentinel, has none: code generation runs
/// only for a world that checked clean, so reaching it with such a body is
/// an internal inconsistency the caller reports.
pub fn checked_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> Result<&'db CheckedInferenceResult<'db>, &'db UncheckedBody> {
    match owner {
        BodyOwnerId::Function(function) => checked_function_body(db, function),
        BodyOwnerId::Let(let_binding) => checked_let_body(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => checked_parameter_defaults(db, function),
        BodyOwnerId::ClassTags(class) => checked_class_tags_body(db, class),
        BodyOwnerId::EnumTags(enm) => checked_enum_tags_body(db, enm),
    }
    .as_ref()
}

#[salsa::tracked(returns(ref))]
fn checked_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_function_body(db, function))
}

#[salsa::tracked(returns(ref))]
fn checked_let_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_let_body(db, let_binding))
}

#[salsa::tracked(returns(ref))]
fn checked_parameter_defaults<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_parameter_defaults(db, function))
}

#[salsa::tracked(returns(ref))]
fn checked_class_tags_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_class_tags(db, class))
}

#[salsa::tracked(returns(ref))]
fn checked_enum_tags_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: baml_compiler2_hir::loc::EnumLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_enum_tags(db, enm))
}

fn checked_body_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    result: &InferenceResult<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    if result
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == crate::diagnostics::DiagnosticSeverity::Error)
    {
        return Err(UncheckedBody::ErrorDiagnostic);
    }
    // The run-time vocabulary is the plain one without the error sentinel,
    // so the narrowing refuses exactly the types `first_error_site` finds.
    if let Some((site, ty)) = result.first_error_site() {
        return Err(UncheckedBody::ErrorSentinel {
            site,
            ty: ty.clone(),
        });
    }
    Ok(result
        .clone()
        .try_map_types(|ty| {
            let expanded = crate::facts::expand_generic_aliases(db, &ty);
            baml_type::RuntimeTy::try_from(expanded)
        })
        .unwrap_or_else(|_| unreachable!("no recorded type carries the error sentinel")))
}

fn infer_body_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> InferenceResult<'db> {
    let body = baml_compiler2_hir::body::body(db, owner);
    // The owner's generic frame makes `T` in body annotations resolve; the
    // signature gives parameter references their types and the body its
    // return expectation.
    let (frame, param_tys, return_ty, declared) = match owner {
        BodyOwnerId::Function(function) => {
            let signature = function_signature(db, function);
            let return_ty = crate::impls::interned_ty(&signature.ret);
            (
                function_generic_frame(db, function),
                signature
                    .params
                    .iter()
                    .map(|param| crate::impls::interned_ty(&param.ty))
                    .collect(),
                Some(return_ty),
                // The owner checks its throw sites against the WRITTEN
                // clause (a partial clause opens the contract), never the
                // caller-facing surface, which for a partial clause is
                // derived FROM those sites.
                Some(crate::lower::declared_throws(db, function)),
            )
        }
        // Defaults type in the FUNCTION's environment (its frame makes
        // `T` in a default resolve; its parameter types are each
        // default's expectation) with no return expectation and no
        // declared throws clause of their own.
        BodyOwnerId::ParameterDefaults(function) => {
            let signature = function_signature(db, function);
            (
                function_generic_frame(db, function),
                signature
                    .params
                    .iter()
                    .map(|param| crate::impls::interned_ty(&param.ty))
                    .collect(),
                None,
                None,
            )
        }
        // A global's initializer checks against its annotation the way a
        // function body checks against its declared return type.
        BodyOwnerId::Let(binding) => (
            Vec::new(),
            Vec::new(),
            crate::lower::let_declared_type(db, binding)
                .as_ref()
                .map(crate::impls::interned_ty),
            None,
        ),
        BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => {
            (Vec::new(), Vec::new(), None, None)
        }
    };
    let concrete_self = match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            // BODY-position `Self` is a PLAIN-class-method error (the
            // ratified rule: signatures resolve it, bodies do not);
            // implements-block bodies (`Self` substitutes to the subject,
            // and they are Impl-owned — in-class and out-of-body alike)
            // and interface default bodies (frame slot 0) keep theirs.
            match baml_compiler2_hir::item_data::method_owner(db, function) {
                Some(baml_compiler2_hir::item_data::MethodOwner::Class(_)) => {
                    debug_assert!(
                        baml_compiler2_hir::item_data::method_interface_target(db, function)
                            .is_none(),
                        "interface targets are recorded on impl-block methods, which are \
                         Impl-owned",
                    );
                    None
                }
                _ => crate::lower::owner_self_ty(db, function),
            }
        }
        BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => None,
    };
    let impl_target = match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            crate::lower::owner_impl_target(db, function, &frame)
        }
        BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => None,
    };
    let lower = lower_ctx_for_file(db, owner.file(db))
        .with_frame(frame)
        .with_bounds(owner_declared_bounds(db, owner))
        .with_self_ty(concrete_self)
        .with_impl_target(impl_target);
    let clause = match declared {
        Some(crate::lower::DeclaredThrows::Closed(declared)) => {
            ThrowsClause::Closed(Ty::from_plain(declared))
        }
        Some(crate::lower::DeclaredThrows::Partial { named }) => ThrowsClause::Open {
            named: Ty::from_plain(named),
        },
        Some(crate::lower::DeclaredThrows::Omitted) | None => ThrowsClause::Inferred,
    };
    let mut ctx = InferenceContext::new(db, owner, lower, param_tys, return_ty, clause);
    if let BodyOwnerId::ParameterDefaults(function) = owner {
        // The defaults arena has no single root: each parameter's default
        // checks against that parameter's declared type (its expectation
        // at the call boundary, the rule MIR's callee-entry prologue
        // relies on).
        let defaults = baml_compiler2_hir::signature::function_parameter_defaults(db, function);
        if let Some(arena) = body.expr_body() {
            ctx.register_property_shorthands(arena);
            for (index, default) in defaults.params.iter().enumerate() {
                let Some(default) = default else { continue };
                match ctx.param_tys.get(index).cloned() {
                    Some(param_ty) if !param_ty.has_error() => {
                        ctx.check_expr(arena, default.expr.expr(), &param_ty);
                    }
                    _ => {
                        ctx.infer_expr(arena, default.expr.expr(), &Expectation::None);
                    }
                }
            }
            ctx.check_tag_values(arena);
            ctx.backfill_untyped_patterns(arena);
        }
    } else if matches!(owner, BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_)) {
        // The tag arena has no single root: each matched tag argument checks
        // against its `build_tag` parameter's declared type and must satisfy
        // the compile-time constant expression gate.
        let arg_checks: &[(ExprId, Option<baml_type::Ty>)] = match owner {
            BodyOwnerId::ClassTags(class) => &crate::tags::checked_class_tags(db, class).arg_checks,
            BodyOwnerId::EnumTags(enm) => &crate::tags::checked_enum_tags(db, enm).arg_checks,
            _ => unreachable!(),
        };
        if let Some(arena) = body.expr_body() {
            ctx.register_property_shorthands(arena);
            for (expr_id, expected) in arg_checks {
                match expected {
                    Some(ty) => {
                        let expected_ty = crate::impls::interned_ty(ty);
                        if expected_ty.has_error() {
                            ctx.infer_expr(arena, *expr_id, &Expectation::None);
                        } else {
                            ctx.check_expr(arena, *expr_id, &expected_ty);
                        }
                    }
                    None => {
                        ctx.infer_expr(arena, *expr_id, &Expectation::None);
                    }
                }
                if !crate::tags::is_const_tag_expr(db, arena, *expr_id, &ctx.result, |ty| {
                    ty.has_error()
                }) {
                    ctx.report(PendingDiag::TagArgNotConstant { expr: *expr_id });
                }
            }
            ctx.check_tag_values(arena);
            ctx.backfill_untyped_patterns(arena);
        }
    } else if let BodyOwnerId::Function(function) = owner
        && baml_compiler2_hir::item_data::function_data(db, function)
            .trust_me_bro
            .is_some()
    {
        let invalid_anchor = body.expr_body().and_then(|expr_body| {
            let valid = expr_body.root_expr.is_some_and(|root| {
                matches!(
                    &expr_body.exprs[root],
                    Expr::Block {
                        stmts,
                        tail_expr: Some(tail),
                        ..
                    } if stmts.is_empty()
                        && match &expr_body.exprs[*tail] {
                            Expr::Literal(Literal::String(_)) => true,
                            Expr::Template {
                                tag: baml_compiler2_ast::TemplateTag::Default { .. },
                                segments,
                            } => segments
                                .iter()
                                .all(|seg| matches!(seg, baml_compiler2_ast::TemplateSegment::Text(_))),
                            _ => false,
                        }
                )
            });
            (!valid).then(|| {
                expr_body.root_expr.map_or_else(
                    || {
                        crate::diagnostics::DiagnosticLocation::Span(
                            baml_compiler2_hir::item_data::function_source_map(db, function).span,
                        )
                    },
                    crate::diagnostics::DiagnosticLocation::Expr,
                )
            })
        });
        let mut result = ctx.finish(None);
        if let Some(anchor) = invalid_anchor {
            result.diagnostics.push(crate::diagnostics::TirDiagnostic {
                error: crate::diagnostics::TirTypeError::InvalidTrustMeBroBody {
                    message: "`//baml:trust_me_bro` function body must be a single string or plain backtick literal containing inline MIR".to_string(),
                },
                severity: crate::diagnostics::DiagnosticSeverity::Error,
                primary: anchor,
                related: Vec::new(),
            });
        }
        return result;
    } else if let Some(expr_body) = body.expr_body() {
        ctx.infer_expr_body(expr_body);
    }
    ctx.finish(body.expr_body())
}

/// Which bounded-var classes a finish-fixpoint round may commit: the
/// eager tier solves fully-ground classes only; the ground-subset tier
/// is the quiescence-only fallback (see `finish`). Demand points
/// (`structurally_resolve`) bypass the tiers - a structure demand
/// commits from whatever has accumulated, rustc's semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SolveTier {
    Ground,
    GroundSubset,
}

/// An implicit unit (a block with no final expression, an `if` with no
/// `else`, a bare `return;`) and where it reports.
#[derive(Debug, Clone, PartialEq)]
struct UnitSite {
    at: crate::diagnostics::DiagnosticLocation,
    form: UnitSiteForm,
}

/// An [`ImplicitUnitForm`] as inference meets it, before the type expected
/// of it is known.
#[derive(Debug, Clone, Copy, PartialEq)]
enum UnitSiteForm {
    BlockWithoutTail {
        /// The block's last statement, when it is an expression: the value
        /// its `;` discards may be the one the author meant the block to
        /// have.
        last_value: Option<(StmtId, ExprId)>,
    },
    IfWithoutElse,
    BareReturn,
}

/// What its context makes of an implicit unit. See
/// [`InferenceContext::unit_verdict`].
enum UnitVerdict {
    /// The context is the unit type itself, or is already diagnosed.
    Admitted,
    /// Nothing is expected of it: what its value joins decides
    /// ([`InferenceContext::join_units`]).
    Unjudged,
    /// The context may still solve to the unit type: judged at finish.
    Pending(Ty),
    /// The context rules the unit type out.
    Refused(Ty),
}

/// What an implicit unit must agree with, judged at finish on the solved
/// types.
#[derive(Debug, Clone, PartialEq)]
enum UnitDemand {
    /// Its value flows into this type, which must be the unit type itself.
    Expected(Ty),
    /// Its value joins these others, which must hold nothing but `null`.
    Joined(Ty),
}

/// Whether execution can proceed past the current point. `Maybe & Maybe`
/// branch-combines to `Maybe`; a `return`/`throw` sets `Always`, and a block
/// whose statements always diverge types as `never`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Diverges {
    Maybe,
    Always,
}

impl Diverges {
    /// Sequential combination: diverged stays diverged.
    fn or(self, other: Diverges) -> Diverges {
        if self == Diverges::Always || other == Diverges::Always {
            Diverges::Always
        } else {
            Diverges::Maybe
        }
    }

    /// Branch combination: all branches must diverge.
    fn and(self, other: Diverges) -> Diverges {
        if self == Diverges::Always && other == Diverges::Always {
            Diverges::Always
        } else {
            Diverges::Maybe
        }
    }
}

/// Contextual type information flowing DOWN the walk - the "check" half of
/// bidirectional inference. Not a bare `Option<Ty>`: the methods encode when
/// context may CONSTRAIN (emit `Sub`) versus merely INFORM (shape container
/// literals, branch pass-through).
#[derive(Debug, Clone)]
enum Expectation {
    None,
    HasType(Ty),
    /// The value is not observed: a statement expression, a loop or
    /// `defer` body. It constrains nothing,
    /// and nothing typed by a block-scoped `let type T = …` binding can leave
    /// a block through it.
    Discarded,
    /// The context is an error-recovery sentinel, already diagnosed: the
    /// value is checked against nothing and reports nothing of its own,
    /// so a single mistake in a signature does not cascade into the body.
    Erroneous,
}

impl Expectation {
    /// The `Error` sentinel is never propagated as context. Top-level only
    /// (rust-analyzer's `Expectation::has_type` discipline): a nested
    /// sentinel - e.g. the `throws Error` placeholder inside a function
    /// type until S12 - must not discard the useful structure around it.
    fn has_type(ty: Ty) -> Expectation {
        if matches!(ty.kind(), InferTy::Error) {
            Expectation::Erroneous
        } else {
            Expectation::HasType(ty)
        }
    }

    fn only_has_type(&self) -> Option<&Ty> {
        match self {
            Expectation::HasType(ty) => Some(ty),
            Expectation::None | Expectation::Discarded | Expectation::Erroneous => None,
        }
    }

    /// For if/match arms: drop the expectation when it resolves to a bare
    /// unsolved variable, so the first arm cannot over-constrain the rest -
    /// the arms JOIN at the merge point instead.
    fn adjust_for_branches(&self, table: &mut InferenceTable) -> Expectation {
        match self {
            Expectation::HasType(ty) => {
                let resolved = table.shallow_resolve(ty);
                if matches!(resolved.kind(), InferTy::InferVar { .. }) {
                    Expectation::None
                } else {
                    Expectation::HasType(resolved)
                }
            }
            Expectation::None => Expectation::None,
            Expectation::Discarded => Expectation::Discarded,
            Expectation::Erroneous => Expectation::Erroneous,
        }
    }
}

/// One inference run over one body owner: the table, the accumulating
/// result, and the bidirectional expression walk.
struct InferenceContext<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    facts: Facts<'db>,
    index: &'db FileSemanticIndex<'db>,
    /// The owner body's scope: the key half mapping this body's `ExprId`s
    /// into the semantic index's per-file tables, and the guard that keeps
    /// parameter lookups from crossing into lambda scopes.
    owner_scope: Option<FileScopeId>,
    /// Parameter types for each lambda scope this run has walked, deduced by
    /// `infer_lambda`; the lambda-scope analog of `param_tys`.
    lambda_params: FxHashMap<FileScopeId, Vec<Ty>>,
    /// The flow-narrowing overlay: a binding's refined type where a fact
    /// about it is in force, consulted before `type_of_pat`. Grown eagerly
    /// along the structured walk; see [`flow`].
    flow: flow::Flow,
    /// Lowering for body-position type annotations, carrying the owner's
    /// generic frame.
    lower: LowerCtx<'db>,
    /// Active lexical runtime type names, innermost last. The declaration
    /// lowering context remains immutable; body-owned type lowering forks it
    /// with these rigid parameters.
    scoped_type_bindings: Vec<ScopedTypeBinding>,
    /// The body this run infers. The full identity, not just its function,
    /// lets a top-level let's malformed self-reference fail closed
    /// instead of recursively asking Salsa for the inference result being
    /// built, and tells a defaults arena from its function's body.
    owner: BodyOwnerId<'db>,
    /// The owner's parameter types, from its lowered signature, indexed by
    /// declaration position.
    param_tys: Vec<Ty>,
    /// Every type annotation written in this body, pre-lowered to span-free
    /// `TypeRef`s (the rust-analyzer bodies-own-their-type-refs shape).
    type_refs: Arc<BodyTypeRefs>,
    /// The control frames the walk is inside, innermost last; the bottom
    /// frame is the body owner's. See [`frames::ControlFrame`].
    frames: nunny::Vec<frames::ControlFrame>,
    /// The effect-channel stack: contributions from `throw` sites and
    /// callee throws accumulate into the top. The bottom entry is the
    /// owner's channel, carrying its declared clause; lambdas and `catch`
    /// bases push their own.
    throws_channels: Vec<ThrowsChannel>,
    /// Explicit, closed contracts whose coverage is checked after inference.
    throws_contracts: Vec<ThrowsContract>,
    /// Calls (keyed by call and by callee expression) whose `unknown` effect
    /// enters through a function-typed parameter that writes `throws
    /// unknown`: the parameter an E0096 at that expression names.
    unknown_throws_params: FxHashMap<ExprId, crate::diagnostics::UnknownThrowsParam>,
    /// Callee expressions of direct calls to the owner's own parameter
    /// whose written clause is `throws unknown`, keyed by the CALLEE only:
    /// the contribution recorded there is that call's effect alone. A
    /// `catch` re-records its merged remainder at the call or base
    /// expression, never here, so a merged fact is never attributed.
    own_unknown_param_callees: FxHashMap<ExprId, Name>,
    /// Every `_` hole instantiated as a fresh table variable, with the
    /// site it was written at. A hole whose class is still unsolved at
    /// finalize reports E0147 `CannotInferType` there (rustc's E0282
    /// discipline) instead of leaking a bare `Infer` into lowering.
    hole_vars: Vec<(baml_type::interned::InferVar, HoleAnchor)>,
    diagnosed_infer_vars: rustc_hash::FxHashSet<baml_type::interned::InferVar>,
    /// One lowering per written body annotation (rust-analyzer's
    /// discipline): the let rule, the pattern walk, and the backfill all
    /// read the SAME lowered type - and so the same instantiated hole
    /// vars - for one `BodyTypeRefId`. Without this, a `_` hole instantiates
    /// once per consumer and only the demand-connected copy solves.
    annotation_cache: FxHashMap<BodyTypeRefId, CachedAnnotation<'db>>,
    /// Nesting depth of silent pattern probes (e.g. catch-arm claim probing)
    /// that truncate `journals.pending_diags` after running. Annotations first
    /// lowered inside a silent probe stash their intrinsic diagnostics in
    /// `annotation_cache` and flush them on the committed walk.
    silent_probe_depth: u32,
    /// Hole-carrying body annotations whose generic-argument bounds could not
    /// be judged at lowering time: re-checked at `finish` once inference solves
    /// their holes, with the lexical `let type` bounds active at the site.
    deferred_annotation_wf: Vec<DeferredAnnotationWf>,
    /// Per-body memoization of ground canonical forms. Inference-bearing types
    /// bypass it because their meaning changes as the table solves variables.
    canonical_cache: baml_type::normalize::InternedCanonicalCache,
    /// The reports held quiet at the current point; see [`Suppress`].
    suppressions: Suppressions,
    table: InferenceTable,
    /// The accumulators a probe rolls back; see [`Journals`].
    journals: Journals<'db>,
    /// The expression whose CHECK is currently relating types - r-a's
    /// `ObligationCause`: obligations born inside a structural `sub`
    /// recursion anchor their eventual diagnostic here.
    obligation_anchor: Option<ExprId>,
    /// One frame per enclosing `OptionalChain` (chains nest through
    /// arguments), owned by the chain BOUNDARY - TS short-circuit
    /// semantics, where intermediate links see the non-null type.
    chains: Vec<ChainFrame>,
    /// Shorthand value expressions and the exact property name they require.
    /// Populated from the structural AST before inference so the ordinary path
    /// resolver can select the specialized unresolved-name diagnostic.
    property_shorthand_values: FxHashMap<ExprId, baml_type::Name>,
    /// Per open block, the bindings its `defer`s armed so far assign. The
    /// block's normal exit and every `break`/`continue` edge through it run
    /// those defers, so the facts about those bindings end there.
    block_defer_writes: Vec<FxHashSet<BindingId>>,
    /// What the walk decided about loops without an exit and jumps without
    /// a loop, for the reachability pass.
    loop_verdicts: flow::LoopVerdicts,
    /// The body's root expression, kept for finish-time anchors (the
    /// extraneous-throws warning has no arena node of its own).
    body_root: Option<ExprId>,
    /// Conditions and `!` operands whose type still carried an inference
    /// variable at check time; decided at finish on the final type.
    pending_truthy_conditions: Vec<crate::infer::truthy::PendingCondition>,
    /// Expressions checked where only the unit type is admitted, with the
    /// expression that produces their value and why the position is unit.
    /// A mismatch recorded at one of them is a value that would be dropped
    /// silently: it reports at the producer, naming the remedy, instead of
    /// as a bare mismatch on the whole expression.
    unit_positions: FxHashMap<ExprId, (ExprId, UnitContext)>,
    /// Operands of a `...spread` in a list or map literal whose element (or
    /// key and value) types were checked against the literal's expectation.
    /// A mismatch recorded at one of them compares those contributed types,
    /// not the operand's own type, and reports as such.
    spread_sites: FxHashMap<ExprId, SpreadContainer>,
    /// Implicit units that met no expectation, keyed by the expression whose
    /// value they are: a block carries its tail's, and a join of nothing but
    /// unit values carries its branches'. [`Self::join_units`] reports one
    /// that joins any other value.
    unjudged_units: FxHashMap<ExprId, Vec<UnitSite>>,
    /// The file whose body this context infers: the viewer every visibility
    /// question is asked from, and the home of package-scoped lookups (the
    /// overlap oracle's alias map enumerates its package plus the
    /// dependency closure).
    owner_file: baml_base::SourceFile,
    /// The enclosing scope's PLAIN bound env for the written-type
    /// well-formedness judgment on body annotations, built lazily like
    /// the overlap aliases.
    wf_scope_env:
        std::cell::OnceCell<rustc_hash::FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>>,
    /// The pattern-reachability oracle's pre-folded alias map, built once
    /// per inference on first use (TIR's `normalized_overlap_aliases`).
    overlap_aliases:
        std::cell::OnceCell<std::collections::HashMap<baml_type::DeclName, baml_type::Ty>>,
    /// A binding's runtime operand can be reached by more than one inference
    /// road (for example the claim and body passes over a catch arm). Its
    /// expression effects and diagnostics must still be inferred once.
    validated_runtime_operands: rustc_hash::FxHashSet<ExprId>,
    result: WorkingResult<'db>,
}

impl<'db> InferenceContext<'db> {
    /// A context for `owner`'s body, typed in `lower`'s environment with
    /// its signature's parameter types, return expectation and `throws`
    /// clause.
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        owner: BodyOwnerId<'db>,
        lower: LowerCtx<'db>,
        param_tys: Vec<Ty>,
        return_ty: Option<Ty>,
        clause: ThrowsClause,
    ) -> InferenceContext<'db> {
        let owner_file = owner.file(db);
        let owner_scope =
            baml_compiler2_hir::body::body_scope(db, owner).map(|scope| scope.file_scope_id(db));
        InferenceContext {
            db,
            facts: Facts::with_bounds(
                db,
                owner.file(db).source_root(db),
                owner_declared_bounds(db, owner),
            ),
            index: baml_compiler2_hir::file_semantic_index(db, owner_file),
            owner_scope,
            lambda_params: FxHashMap::default(),
            flow: FxHashMap::default(),
            lower,
            scoped_type_bindings: Vec::new(),
            owner,
            param_tys,
            type_refs: baml_compiler2_hir::body_type_refs::body_type_refs(db, owner),
            frames: nunny::Vec::of(frames::ControlFrame::owner(return_ty, owner_scope)),
            throws_channels: vec![ThrowsChannel {
                clause,
                contributions: Vec::new(),
            }],
            throws_contracts: Vec::new(),
            unknown_throws_params: FxHashMap::default(),
            own_unknown_param_callees: FxHashMap::default(),
            hole_vars: Vec::new(),
            diagnosed_infer_vars: rustc_hash::FxHashSet::default(),
            annotation_cache: FxHashMap::default(),
            silent_probe_depth: 0,
            deferred_annotation_wf: Vec::new(),
            canonical_cache: baml_type::normalize::InternedCanonicalCache::default(),
            suppressions: Suppressions::default(),
            table: InferenceTable::new(),
            journals: Journals::default(),
            obligation_anchor: None,
            chains: Vec::new(),
            property_shorthand_values: FxHashMap::default(),
            block_defer_writes: Vec::new(),
            loop_verdicts: flow::LoopVerdicts::default(),
            body_root: None,
            pending_truthy_conditions: Vec::new(),
            unit_positions: FxHashMap::default(),
            spread_sites: FxHashMap::default(),
            unjudged_units: FxHashMap::default(),
            owner_file,
            overlap_aliases: std::cell::OnceCell::new(),
            wf_scope_env: std::cell::OnceCell::new(),
            validated_runtime_operands: rustc_hash::FxHashSet::default(),
            result: WorkingResult::default(),
        }
    }

    /// The semantic-index key for an expression under the CURRENT scope:
    /// `ParameterDefault` when this run infers a default arena and the
    /// walk sits at the owner scope (the builder's `walk_parameter_defaults`
    /// keys those expressions so), `Body` everywhere else (lambda bodies
    /// included - their frame names their scope).
    fn metadata_key(&self, expr: ExprId) -> Option<ExprMetadataKey> {
        let scope = self.current_scope()?;
        let metadata_scope = if Some(scope) == self.owner_scope {
            match self.owner {
                BodyOwnerId::ParameterDefaults(_) => ExprMetadataScope::ParameterDefault(scope),
                BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => {
                    ExprMetadataScope::TagArg(scope)
                }
                BodyOwnerId::Function(_) | BodyOwnerId::Let(_) => ExprMetadataScope::Body(scope),
            }
        } else {
            ExprMetadataScope::Body(scope)
        };
        Some(ExprMetadataKey::new(metadata_scope, expr))
    }

    /// Opens a speculative probe: relate freely, then discard the whole
    /// attempt with [`InferenceContext::rollback_probe`]. See
    /// [`ProbeCheckpoint`].
    fn probe(&mut self) -> ProbeCheckpoint {
        ProbeCheckpoint {
            table: self.table.snapshot(),
            journals: self.journals.mark(),
            type_mismatches: self.result.type_mismatches.len(),
        }
    }

    /// Discards everything a probe did, in the order the state depends on:
    /// the accumulators first (they name variables), then the table, whose
    /// rollback frees those variables' keys for reuse.
    fn rollback_probe(&mut self, probe: ProbeCheckpoint) {
        self.journals.truncate_to(probe.journals);
        debug_assert_eq!(
            self.result.type_mismatches.len(),
            probe.type_mismatches,
            "a probe must not record a type mismatch: the attempt is discarded, \
             and the map is keyed rather than journalled, so the entry would outlive it"
        );
        self.table.rollback_to(probe.table);
    }

    /// The function whose body this run infers, when the owner is one (a
    /// defaults arena types in its function's environment too) - the
    /// resolver for owner-scoped receivers (`default` inside an
    /// `implements` block, like `self`).
    fn owner_function(&self) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        match self.owner {
            BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
                Some(function)
            }
            BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => None,
        }
    }

    /// The global's name when this run checks a source global variable's
    /// initializer: the owner whose top-level `return` is refused.
    fn global_initializer(&self) -> Option<baml_type::Name> {
        let BodyOwnerId::Let(binding) = self.owner else {
            return None;
        };
        let data = baml_compiler2_hir::item_data::let_data(self.db, binding);
        (data.origin == baml_compiler2_ast::LetOrigin::Source).then(|| data.name.clone())
    }

    /// Whether reports of `what`'s kind stay quiet at the current point.
    fn suppressed(&self, what: Suppress) -> bool {
        self.suppressions.depth(what) > 0
    }

    /// Runs `f` with reports of `what`'s kind held quiet; nesting counts.
    fn with_suppressed<R>(&mut self, what: Suppress, f: impl FnOnce(&mut Self) -> R) -> R {
        *self.suppressions.depth_mut(what) += 1;
        let out = f(self);
        *self.suppressions.depth_mut(what) -= 1;
        out
    }

    /// Queues a diagnostic; it is finalized at finish.
    fn report(&mut self, diag: PendingDiag<'db>) {
        self.journals.pending_diags.push(diag);
    }
}

/// Replaces every unsolved inference var with a RIGID placeholder (a
/// `TypeVar` named after the var, same var -> same placeholder) for the
/// quiescence judgment: rigid vars are opaque to the subtype oracle, so
/// the substituted pair fails only when NO solution could satisfy it.
fn skolemize_infer(ty: &Ty) -> Ty {
    if !ty.has_infer() {
        return ty.clone();
    }
    if let InferTy::InferVar { var } = ty.kind() {
        return Ty::intern(InferTy::TypeVar(baml_type::ParamTy::new(
            // Counted DOWN from the top of the declared space, below
            // `SCOPED_PARAM_BIT`: a skolem is neither a declared frame
            // position nor a block-scoped binding, and letting it carry
            // the scoped bit would make `ParamTy::is_scoped` - and so the
            // escape checks and the relaxation - answer for a placeholder
            // no block ever bound.
            (SCOPED_PARAM_BIT - 1) - var.index(),
            baml_type::Name::new(format!("?{}", var.index())),
        )));
    }
    Ty::intern(ty.kind().map_children(skolemize_infer))
}

/// Every unsolved inference var occurring in `ty`, for structural
/// resolution's projection-base forcing.
fn collect_infer_vars(ty: &Ty, out: &mut Vec<baml_type::interned::InferVar>) {
    if !ty.has_infer() {
        return;
    }
    if let InferTy::InferVar { var, .. } = ty.kind() {
        out.push(*var);
    }
    baml_type::interned::for_each_child(ty.kind(), |child| collect_infer_vars(child, out));
}

/// Whether `source` and `target` share a head CONSTRUCTOR - the gate
/// for recursing into a union target's single structured constituent
/// (only pairs plain unification could relate member-wise).
fn same_head_constructor(source: &Ty, target: &Ty) -> bool {
    match (source.kind(), target.kind()) {
        (InferTy::List(..), InferTy::List(..))
        | (InferTy::Map { .. }, InferTy::Map { .. })
        | (InferTy::Future(..), InferTy::Future(..)) => true,
        (InferTy::Class(a, a_args), InferTy::Class(b, b_args)) => {
            a == b && a_args.len() == b_args.len()
        }
        (InferTy::Tuple(a), InferTy::Tuple(b)) => a.len() == b.len(),
        (InferTy::Interface(a, a_args, _), InferTy::Interface(b, b_args, _)) => {
            a == b && a_args.len() == b_args.len()
        }
        (
            InferTy::Function {
                params: a_params, ..
            },
            InferTy::Function {
                params: b_params, ..
            },
        ) => a_params.len() == b_params.len(),
        _ => false,
    }
}

/// The parameter pairs `(expected, actual)` a function subtyping judgement
/// relates contravariantly, when the two lists fit the spec's shape: the
/// same number of required parameters, paired positionally, and every
/// optional parameter of the expected type present by name in the actual,
/// which may carry further optionals of its own (a function with more
/// optionals is a subtype). `None` when the lists do not fit.
fn function_param_pairs(
    actual: &[baml_type::interned::InferFunctionParamTy],
    expected: &[baml_type::interned::InferFunctionParamTy],
) -> Option<Vec<(Ty, Ty)>> {
    use baml_type::FunctionParamMode;
    let required = |params: &[baml_type::interned::InferFunctionParamTy]| {
        params
            .iter()
            .filter(|param| param.mode == FunctionParamMode::Required)
            .map(|param| param.ty.clone())
            .collect::<Vec<Ty>>()
    };
    let (actual_required, expected_required) = (required(actual), required(expected));
    if actual_required.len() != expected_required.len() {
        return None;
    }
    let mut pairs: Vec<(Ty, Ty)> = expected_required.into_iter().zip(actual_required).collect();
    for expected_param in expected
        .iter()
        .filter(|param| param.mode == FunctionParamMode::Optional)
    {
        // An optional parameter is matched by its name, so an unnamed one
        // matches nothing (the canonical relation's rule, `normalize`).
        expected_param.name.as_ref()?;
        let actual_param = actual.iter().find(|param| {
            param.mode == FunctionParamMode::Optional && param.name == expected_param.name
        })?;
        pairs.push((expected_param.ty.clone(), actual_param.ty.clone()));
    }
    Some(pairs)
}

/// The callable's OWN generic parameters that are effects: unbounded, and
/// occurring only as a member of a `throws` type, the signature's own or a
/// function-typed parameter's (`guard<E>(cb: ((Event) -> void throws E)?)`,
/// `raise<E>() -> int throws E`). Every elaborated callback effect is one by
/// construction; a written parameter in the same positions is the same
/// parameter spelled out. A body checked against `throws E` for every `E`
/// can construct no value of `E`, so unconstrained such a slot is `never` -
/// sound, and what the elided spelling already gives. A BOUNDED parameter is
/// not one: its body may dispatch on the type (`E.make()`), which `never`
/// cannot answer, so with no evidence it is reported as uninferable.
fn effect_only_params(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
    frame: &crate::callable::CallableFrame<'_>,
) -> Vec<baml_type::ParamTy> {
    if frame.own_start == frame.params.len() {
        return Vec::new();
    }
    let signature = callable_signature(db, callable);
    let throws = crate::impls::interned_ty(callable_throws_of(db, callable));
    let params: Vec<Ty> = signature
        .params
        .iter()
        .map(|param| crate::impls::interned_ty(&param.ty))
        .collect();
    let ret = crate::impls::interned_ty(&signature.return_type);
    frame
        .params
        .iter()
        .zip(frame.bounds.iter())
        .skip(frame.own_start)
        .filter(|(param, bounds)| {
            if !bounds.is_empty() {
                return false;
            }
            let as_value = params
                .iter()
                .chain(std::iter::once(&ret))
                .any(|ty| mentions_param_as_value(ty, param))
                || throws_mentions_param_as_value(&throws, param);
            let mentioned = params
                .iter()
                .chain([&ret, &throws])
                .any(|ty| ty_mentions_param(ty, param));
            mentioned && !as_value
        })
        .map(|(param, _)| param.clone())
        .collect()
}

/// Whether `param` occurs in `ty` other than as a member of a function
/// type's `throws` - a VALUE occurrence.
fn mentions_param_as_value(ty: &Ty, param: &baml_type::ParamTy) -> bool {
    match ty.kind() {
        InferTy::TypeVar(p) => p == param,
        InferTy::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .any(|function_param| mentions_param_as_value(&function_param.ty, param))
                || mentions_param_as_value(ret, param)
                || throws_mentions_param_as_value(throws, param)
        }
        _ => {
            let mut found = false;
            baml_type::interned::for_each_child(ty.kind(), |child| {
                found = found || mentions_param_as_value(child, param);
            });
            found
        }
    }
}

/// [`mentions_param_as_value`] for a `throws` type: the parameter as a
/// whole member (`throws E`, `throws E | Boom`) is an effect occurrence;
/// anywhere deeper (`throws Box<E>`) it is a value.
fn throws_mentions_param_as_value(throws: &Ty, param: &baml_type::ParamTy) -> bool {
    match throws.kind() {
        InferTy::TypeVar(p) if p == param => false,
        InferTy::Union(members) => members
            .iter()
            .any(|member| throws_mentions_param_as_value(member, param)),
        _ => mentions_param_as_value(throws, param),
    }
}

/// Whether `param` occurs anywhere inside `ty` (the phantom-param test
/// for constructor inference slots, and for `impl_facts`' poisoned-header
/// gate).
pub(crate) fn ty_mentions_param(ty: &Ty, param: &baml_type::ParamTy) -> bool {
    fn walk(ty: &Ty, param: &baml_type::ParamTy, found: &mut bool) {
        if *found {
            return;
        }
        if matches!(ty.kind(), InferTy::TypeVar(p) if p == param) {
            *found = true;
            return;
        }
        baml_type::interned::for_each_child(ty.kind(), |child| {
            walk(child, param, found);
        });
    }
    let mut found = false;
    walk(ty, param, &mut found);
    found
}

/// The user-written portion of a function's flattened generic frame. Owner
/// parameters precede it and compiler-created callback-effect parameters
/// follow it, so neither group should make a function value require explicit
/// specialization.
fn function_user_generic_params<'a, 'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
    signature: &'a crate::lower::FunctionSignature,
) -> &'a [baml_type::ParamTy] {
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let end = signature
        .generic_params
        .len()
        .checked_sub(data.synthetic_effect_params.len())
        .expect("synthetic effect parameters are a suffix of the generic frame");
    let start = end
        .checked_sub(data.user_generic_params.len())
        .expect("user parameters precede synthetic effects in the generic frame");
    &signature.generic_params[start..end]
}

fn signature_mentions_param(
    signature: &crate::callable::FunctionSignatureTy,
    throws: &baml_type::Ty,
    param: &baml_type::ParamTy,
) -> bool {
    signature.params.iter().any(|function_param| {
        ty_mentions_param(&crate::impls::interned_ty(&function_param.ty), param)
    }) || ty_mentions_param(&crate::impls::interned_ty(&signature.return_type), param)
        || ty_mentions_param(&crate::impls::interned_ty(throws), param)
}

fn external_target_path(
    vp: &crate::render::Viewpoint<'_>,
    target: &crate::callable::ExternalCallTarget,
) -> baml_type::Name {
    let path = match target {
        crate::callable::ExternalCallTarget::Free { function } => function.spell(vp),
        crate::callable::ExternalCallTarget::Method { class, name } => {
            format!("{}.{}", class.spell(vp), name)
        }
        crate::callable::ExternalCallTarget::Interface { interface, method } => {
            format!("{}.{}", interface.spell(vp), method)
        }
    };
    baml_type::Name::new(path)
}

/// The one type a `throws` clause must name to cover `facts`, in the order
/// given, or `None` when nothing is thrown.
///
/// A message quotes this SINGLE type rather than joining the members'
/// renderings, because a joined union does not read back as the type it was
/// built from: a bare function type in a non-first member has its arrow
/// swallowed by the member before it, so `string | () -> unknown throws never`
/// parses as `string | unknown`. Rendering one union lets the renderer
/// parenthesize what needs it - which matters most where the message asks the
/// author to WRITE what it prints.
fn throws_clause_union(facts: impl IntoIterator<Item = baml_type::Ty>) -> Option<baml_type::Ty> {
    let mut members: Vec<baml_type::Ty> = Vec::new();
    for fact in facts {
        if !members.contains(&fact) {
            members.push(fact);
        }
    }
    match members.len() {
        0 => None,
        1 => members.pop(),
        _ => Some(baml_type::Ty::Union(members.into())),
    }
}

/// Whether a finalized (plain) type names a block-scoped parameter.
fn mentions_scoped_param(ty: &baml_type::Ty) -> bool {
    baml_type::contains_ty_where(
        ty,
        &|candidate| matches!(candidate, baml_type::Ty::TypeVar(param) if param.index() & SCOPED_PARAM_BIT != 0),
    )
}

/// The direction a position relates to the value it describes, for
/// [`nearest_scoped_relaxation`]: a `throws` clause (like a return) is a
/// supertype of what is thrown; a function type's parameters flip it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelaxationVariance {
    Covariant,
    Contravariant,
}

impl RelaxationVariance {
    fn flip(self) -> RelaxationVariance {
        match self {
            RelaxationVariance::Covariant => RelaxationVariance::Contravariant,
            RelaxationVariance::Contravariant => RelaxationVariance::Covariant,
        }
    }

    /// The type a bare block-scoped parameter relaxes to in this direction.
    fn bound(self) -> baml_type::Ty {
        match self {
            RelaxationVariance::Covariant => baml_type::Ty::unknown(),
            RelaxationVariance::Contravariant => baml_type::Ty::never(),
        }
    }
}

/// The nearest type free of block-scoped parameters that still relates to
/// `ty` in `variance`'s direction - a supertype when covariant, a subtype
/// when contravariant - following the subtyping rules: a bare parameter
/// becomes the direction's bound (`unknown`, or `never` under a function
/// parameter); a union relaxes its members and simplifies (`T | int` →
/// `unknown`; under a parameter, `(T | int) -> void` → `(int) -> void`); a
/// function flips the direction for its parameters and keeps it for the
/// return and throws (`() -> T throws T` → `() -> unknown throws unknown`);
/// mention inside collapses it whole (`T[]` → `unknown`).
///
/// This is what a clause outside the block may say about a value typed by
/// the binding; it is never applied for the author - they write it.
fn nearest_scoped_relaxation(ty: &baml_type::Ty, variance: RelaxationVariance) -> baml_type::Ty {
    use baml_type::Ty as Plain;
    if !mentions_scoped_param(ty) {
        return ty.clone();
    }
    match ty {
        Plain::TypeVar(..) => variance.bound(),
        Plain::Union(members) => {
            let mut flat: Vec<Plain> = Vec::with_capacity(members.len());
            let mut push = |member: Plain| {
                if !flat.contains(&member) {
                    flat.push(member);
                }
            };
            for member in members {
                let relaxed = nearest_scoped_relaxation(member, variance);
                match relaxed {
                    // The top type absorbs the union; the bottom type
                    // vanishes from it.
                    Plain::Unknown => return relaxed,
                    Plain::Never => {}
                    Plain::Union(inner) => inner.iter().cloned().for_each(&mut push),
                    _ => push(relaxed),
                }
            }
            match flat.len() {
                0 => Plain::never(),
                1 => flat.pop().unwrap_or_else(|| unreachable!("length checked")),
                _ => Plain::Union(flat.into()),
            }
        }
        Plain::Function {
            params,
            ret,
            throws,
        } => Plain::Function {
            params: params
                .iter()
                .map(|param| baml_type::FunctionParamTy {
                    name: param.name.clone(),
                    ty: nearest_scoped_relaxation(&param.ty, variance.flip()),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(nearest_scoped_relaxation(ret, variance)),
            throws: Box::new(nearest_scoped_relaxation(throws, variance)),
        },
        Plain::Tuple(..)
        | Plain::Class(..)
        | Plain::GenericTypeAlias(..)
        | Plain::Interface(..)
        | Plain::List(..)
        | Plain::Map { .. }
        | Plain::Future(..)
        | Plain::AssociatedTypeProjection { .. } => variance.bound(),
        // Leaves cannot mention a parameter; the guard above returns them.
        Plain::Int
        | Plain::Bigint
        | Plain::Float
        | Plain::String
        | Plain::Bool
        | Plain::Null
        | Plain::Uint8Array
        | Plain::Literal(..)
        | Plain::Enum(..)
        | Plain::EnumVariant(..)
        | Plain::Type
        | Plain::Resource
        | Plain::PromptAst
        | Plain::TypeAlias(..)
        | Plain::Unknown
        | Plain::Never
        | Plain::Error => ty.clone(),
    }
}

/// Every block-scoped parameter (`let type T = …`, marked by
/// [`SCOPED_PARAM_BIT`]) that `ty` mentions, in walk order.
fn scoped_params_in(ty: &Ty, visit: &mut impl FnMut(&baml_type::ParamTy)) {
    if !ty.has_typevar() {
        return;
    }
    if let InferTy::TypeVar(param) = ty.kind()
        && param.is_scoped()
    {
        visit(param);
    }
    baml_type::interned::for_each_child(ty.kind(), |child| scoped_params_in(child, visit));
}

/// [`substitute_params`] over every type an interface constraint carries.
fn substitute_interface_params(interface: &InferInterface, args: &[Ty]) -> InferInterface {
    InferInterface::new(
        interface.name.clone(),
        interface
            .generics
            .iter()
            .map(|ty| substitute_params(ty, args))
            .collect(),
        interface
            .associated_types
            .iter()
            .map(|(name, ty)| (name.clone(), substitute_params(ty, args)))
            .collect(),
    )
}

/// An instance-accessed METHOD as a value is receiver-BOUND: the access
/// consumes the `self` slot (`greeter.handle` is `(req) -> Response` -
/// the runtime hands out a bound closure). Static/UFCS spellings
/// (`Type.method`) keep the full signature; there the receiver arrives
/// as the written first argument. Non-methods pass through untouched.
fn bind_receiver(fn_ty: Ty) -> Ty {
    let InferTy::Function {
        params,
        ret,
        throws,
    } = fn_ty.kind()
    else {
        return fn_ty;
    };
    let binds = params.first().is_some_and(|param| {
        param
            .name
            .as_ref()
            .is_some_and(|name| name.as_str() == "self")
    });
    if !binds {
        return fn_ty;
    }
    Ty::intern(InferTy::Function {
        params: params[1..].to_vec().into_boxed_slice(),
        ret: ret.clone(),
        throws: throws.clone(),
    })
}

impl<'db> InferenceContext<'db> {
    /// Inference finalize's exit through the
    /// [`baml_type::interned::ClosedTy`] boundary, TOTAL: a finalized
    /// (closed) value materializes directly; a value that arrives still
    /// open is finalized on the spot, so the conversion IS the finalize
    /// boundary and no field enumeration elsewhere has to be exhaustive
    /// for soundness. `finish`'s writeback pass remains the semantic
    /// enumeration - a value it missed arriving open here is drift,
    /// asserted in debug. Boundaries that can legitimately meet an OPEN
    /// type mid-inference must not use this (finalizing there would erase
    /// a variable that could still solve): they construct `ClosedTy`
    /// themselves and pick a disposition on `Err` (defer, suppress, or
    /// rename-for-rendering).
    fn materialize_ty(&mut self, ty: &Ty) -> baml_type::Ty {
        match ClosedTy::try_from(ty) {
            Ok(closed) => closed.to_plain(),
            Err(_) => {
                debug_assert!(
                    false,
                    "a type reached the plain boundary without passing finalize"
                );
                self.plain_finalized(ty)
            }
        }
    }

    /// [`materialize_ty`](Self::materialize_ty)'s satellite twin, for
    /// interface constraints - total field-by-field through the same edge.
    fn materialize_interface(&mut self, iface: &InferInterface) -> baml_type::Interface {
        baml_type::Interface::new(
            iface.name.clone(),
            iface
                .generics
                .iter()
                .map(|ty| self.materialize_ty(ty))
                .collect(),
            iface
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), self.materialize_ty(ty)))
                .collect(),
        )
    }

    /// Materialize the finalized working result into the public plain
    /// artifact - the LAST step of `finish`. Every type converts through the
    /// total boundary edge ([`materialize_ty`](Self::materialize_ty)), so no
    /// interned handle escapes inference.
    fn materialize_result(&mut self, working: WorkingResult<'db>) -> InferenceResult<'db> {
        match working
            .try_map_types(|ty| Ok::<_, std::convert::Infallible>(self.materialize_ty(&ty)))
        {
            Ok(plain) => plain,
            Err(never) => match never {},
        }
    }
}

/// The callable's value type at its own symbolic frame (each slot its
/// rigid parameter), optionally with the user-facing params set to `int` as
/// a concrete example — the shape the "not specialized" diagnostic shows.
fn generic_function_value_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
    user_params: &[baml_type::ParamTy],
    receiver_is_bound: bool,
    concrete_example: bool,
) -> Ty {
    let mut instantiation: Vec<Ty> = callable_generic_frame(db, callable)
        .params
        .iter()
        .map(|param| Ty::intern(InferTy::TypeVar(param.clone())))
        .collect();
    if concrete_example {
        for param in user_params {
            if let Some(slot) = instantiation.get_mut(param.index() as usize) {
                *slot = Ty::int();
            }
        }
    }
    let ty = instantiate_callable_signature(db, callable, &instantiation);
    if receiver_is_bound {
        bind_receiver(ty)
    } else {
        ty
    }
}

fn generic_function_value_shape<'db>(
    vp: &crate::render::Viewpoint<'_>,
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
    user_params: &[baml_type::ParamTy],
    receiver_is_bound: bool,
    concrete_example: bool,
) -> Option<String> {
    let ty = generic_function_value_ty(
        db,
        callable,
        user_params,
        receiver_is_bound,
        concrete_example,
    );
    vp.source_text(&rendered_plain(&ty)).ok()
}

/// Whether an implicit unit's expected type may still solve to the unit
/// type. Only a variable or what can reduce through one can: any other
/// constructor has already ruled it out, whatever variables it holds.
fn may_become_unit(ty: &Ty) -> bool {
    if !ty.has_infer() {
        return false;
    }
    match ty.kind() {
        InferTy::InferVar { .. }
        | InferTy::Union(..)
        | InferTy::AssociatedTypeProjection { .. } => true,
        InferTy::Int
        | InferTy::Bigint
        | InferTy::Float
        | InferTy::String
        | InferTy::Bool
        | InferTy::Null
        | InferTy::Uint8Array
        | InferTy::Literal(..)
        | InferTy::Class(..)
        | InferTy::Interface(..)
        | InferTy::Enum(..)
        | InferTy::EnumVariant(..)
        | InferTy::FreshEnumVariant(..)
        | InferTy::List(..)
        | InferTy::Tuple(..)
        | InferTy::Map { .. }
        | InferTy::Function { .. }
        | InferTy::Future(..)
        | InferTy::Type
        | InferTy::Resource
        | InferTy::PromptAst
        | InferTy::TypeAlias(..)
        | InferTy::GenericTypeAlias(..)
        | InferTy::TypeVar(..)
        | InferTy::Unknown
        | InferTy::Never
        | InferTy::Error => false,
    }
}

/// The expression that produces `expr`'s value: a block's final expression,
/// through nested blocks. A diagnostic about that value points here rather
/// than at the whole block.
fn value_tail(body: &ExprBody, mut expr: ExprId) -> ExprId {
    while let Expr::Block {
        tail_expr: Some(tail),
        ..
    } = &body.exprs[expr]
    {
        expr = *tail;
    }
    expr
}

fn initializer_binding_name(body: &ExprBody, initializer: ExprId) -> Option<baml_type::Name> {
    body.stmts.iter().find_map(|(_, stmt)| {
        let Stmt::Let {
            pattern,
            initializer: Some(candidate),
            ..
        } = stmt
        else {
            return None;
        };
        if *candidate != initializer {
            return None;
        }
        match &body.patterns[*pattern] {
            Pattern::Bind { name, .. } => Some(name.clone()),
            _ => None,
        }
    })
}

/// Turn a finalized, partially inferred type into a concrete diagnostic
/// example without discarding the slots inference did solve. `int` is only a
/// placeholder for still-unknown, unbounded slots; bounded generics never use
/// this example path.
fn diagnostic_example_ty(ty: &Ty) -> Ty {
    match ty.kind() {
        InferTy::Error | InferTy::InferVar { .. } => Ty::int(),
        kind => Ty::intern(kind.map_children(diagnostic_example_ty)),
    }
}

/// Whether `resolution` targets `baml.Cleanup.cleanup` (either virtually
/// through `baml.Cleanup` or concretely through an `implements baml.Cleanup`
/// block, in-package or imported via `.bmeta`). Inherent `cleanup` methods and
/// unrelated interfaces named `cleanup` return `false`.
fn is_cleanup_method_resolution<'db, T>(
    db: &'db dyn baml_compiler2_hir::Db,
    resolution: &MemberResolution<'db, T>,
) -> bool {
    match resolution {
        MemberResolution::Method {
            callee: MethodCallee::Virtual {
                interface, method, ..
            },
            ..
        } => {
            method.as_str() == baml_base::CLEANUP_METHOD
                && crate::layout::interface_is_cleanup(db, *interface)
        }
        MemberResolution::Method {
            callee: MethodCallee::Concrete {
                impl_block, func, ..
            },
            ..
        } => {
            crate::callable::callable_display_name(db, *func).as_str() == baml_base::CLEANUP_METHOD
                && crate::layout::impl_is_cleanup(db, *impl_block)
        }
        _ => false,
    }
}

/// Finalize every type a recorded member resolution carries. Both writeback
/// sites (the expression table and each path-ladder segment) go through this,
/// so a resolution variant that gains a type-carrying field is finalized in
/// one place rather than two that can drift.
fn finalize_member_resolution(
    ctx: &mut InferenceContext<'_>,
    resolution: &mut MemberResolution<'_, Ty>,
) {
    match resolution {
        MemberResolution::InterfaceVirtualField { view, .. }
        | MemberResolution::Method {
            callee: MethodCallee::Virtual { view, .. },
            ..
        } => {
            *view = ctx.finalize_ty(view).into_ty();
        }
        MemberResolution::Method {
            callee: MethodCallee::Concrete {
                frame_type_args, ..
            },
            ..
        } => {
            for ty in frame_type_args.iter_mut() {
                *ty = ctx.finalize_ty(ty).into_ty();
            }
        }
        MemberResolution::Method {
            callee: MethodCallee::Inherent(_),
            ..
        }
        | MemberResolution::Field { .. }
        | MemberResolution::Variant { .. }
        | MemberResolution::Free { .. } => {}
    }
}

/// Replaces every `Infer` node (unsolved variable or hole) with the Error
/// sentinel, in place - the finalize half of rulings 2/3.
///
/// Precondition: every class this replaces has been reported. `finish`
/// judges the registered origins (a written `_`, a container slot, a lambda
/// parameter, a type parameter's instantiation slot) and then the writeback
/// backstop over every recorded type, so a class still open here is either
/// diagnosed or tainted by an error that was. The `Error` written here
/// therefore keeps its meaning - "a hard error was reported, do not
/// cascade" - and a diagnostics-free program never carries one past this
/// point (the runtime lowering boundary refuses it loudly).
fn erase_infer(ty: &Ty) -> ClosedTy {
    fn erase(ty: &Ty) -> Ty {
        if !ty.has_infer() {
            return ty.clone();
        }
        if matches!(ty.kind(), InferTy::InferVar { .. }) {
            return Ty::error();
        }
        Ty::intern(ty.kind().map_children(erase))
    }
    // The function's own postcondition, checked in O(1): every variable
    // was just replaced.
    ClosedTy::try_from(erase(ty))
        .unwrap_or_else(|_| unreachable!("erase_infer replaced every inference node"))
}

/// The rename edge for `&self` helpers, which cannot reach the table to
/// finalize: a closed value materializes, and a live variable falls back to
/// [`infer_to_diagnostic_unknown`].
///
/// NOT the way to put an undetermined type in a MESSAGE - use
/// [`InferenceContext::plain_finalized`], whose erasure spells one. `unknown`
/// is a real BAML type (the top type, which a user can write and which every
/// value inhabits), so a message naming it claims inference SUCCEEDED and
/// landed there. The remaining callers are either provably closed at the call
/// (the caller tests `has_infer` first, or substitutes concrete types before
/// rendering, as the specialization examples do) or need the written surface
/// preserved rather than finalized (the open-throws coverage input).
fn rendered_plain(ty: &Ty) -> baml_type::Ty {
    ClosedTy::try_from(ty)
        .unwrap_or_else(|_| {
            ClosedTy::try_from(infer_to_diagnostic_unknown(ty)).unwrap_or_else(|_| {
                unreachable!("infer_to_diagnostic_unknown closes every variable")
            })
        })
        .to_plain()
}

/// Replaces every unresolved inference node with the user-denotable top type
/// while preserving the surrounding shape. For the paths in
/// [`rendered_plain`]'s doc that need a SPELLABLE type out of an open one -
/// not for reporting that inference failed, which this would state as the
/// successful answer `unknown`.
fn infer_to_diagnostic_unknown(ty: &Ty) -> Ty {
    if !ty.has_infer() {
        return ty.clone();
    }
    if matches!(ty.kind(), InferTy::InferVar { .. }) {
        return Ty::intern(InferTy::Unknown);
    }
    Ty::intern(ty.kind().map_children(infer_to_diagnostic_unknown))
}

/// A fresh literal widens to its base at binding sites (the spec's
/// TypeScript-style widening); everything else passes through. Top-level
/// only - container-element widening arrives with the join machinery.
fn widen_fresh_literal(ty: &Ty) -> Ty {
    if ty.is_fresh_literal() {
        ty.widen_literal()
    } else {
        ty.clone()
    }
}

/// The purpose of a call-site bound on frame param `param`, whose own
/// params start at `own_start`. The callee's OWN params are the user's type
/// arguments and must be concrete. The frame PREFIX is the receiver's:
/// `Self` binds whatever the call dispatches on (an existential or a union
/// dispatches by its run-time member), and class/interface args were judged
/// at the receiver's own annotation, so it is a coercion of the receiver.
fn call_bound_purpose(param: &baml_type::ParamTy, own_start: usize) -> obligations::GoalPurpose {
    if (param.index() as usize) >= own_start {
        obligations::GoalPurpose::Bound
    } else {
        obligations::GoalPurpose::Coercion
    }
}

/// A path as it is written.
fn dotted(segments: &[Name]) -> Name {
    let segments: Vec<&str> = segments.iter().map(Name::as_str).collect();
    Name::new(segments.join("."))
}

/// An operand's union alternatives for operator dispatch, literals widened
/// to their bases regardless of freshness (dispatch is by base type; every
/// alternative must support the operator).
pub fn operand_members(lang: baml_base::LangRoots, ty: &Ty) -> Vec<Ty> {
    fn widen(lang: baml_base::LangRoots, ty: &Ty) -> Ty {
        match ty.kind() {
            InferTy::Literal(..) => ty.widen_literal(),
            // A builtin primitive-companion class receiver (`self` inside
            // `class Float`) IS its primitive for dispatch - the single
            // collapse rule (`baml_type::DeclName::builtin_primitive`).
            InferTy::Class(qtn, args) if args.is_empty() => {
                use baml_type::PrimitiveType;
                match qtn.builtin_primitive(lang) {
                    Some(PrimitiveType::Int) => Ty::intern(InferTy::Int),
                    Some(PrimitiveType::Bigint) => Ty::intern(InferTy::Bigint),
                    Some(PrimitiveType::Float) => Ty::intern(InferTy::Float),
                    Some(PrimitiveType::String) => Ty::intern(InferTy::String),
                    Some(PrimitiveType::Bool) => Ty::intern(InferTy::Bool),
                    _ => ty.clone(),
                }
            }
            _ => ty.clone(),
        }
    }
    match ty.kind() {
        InferTy::Union(members) => members.iter().map(|member| widen(lang, member)).collect(),
        _ => vec![widen(lang, ty)],
    }
}

/// Converts a (possibly still open) interned type back into a `LoweringTy`
/// for deferred annotation well-formedness checks: closed subtrees take the
/// total `ClosedTy` path, and any still-unsolved `InferVar` becomes
/// `LoweringTy::Infer` so bound checking skips unsolved holes without
/// cascading.
fn ty_to_lowering_ty(ty: &Ty) -> baml_type::LoweringTy {
    if let Ok(closed) = ClosedTy::try_from(ty) {
        return closed.to_plain().as_lowering_ty().clone();
    }
    let convert_all = |tys: &[Ty]| -> Box<[baml_type::LoweringTy]> {
        tys.iter().map(ty_to_lowering_ty).collect()
    };
    let convert_pins = |pins: &[(Name, Ty)]| -> Box<[(Name, baml_type::LoweringTy)]> {
        pins.iter()
            .map(|(n, ty)| (n.clone(), ty_to_lowering_ty(ty)))
            .collect()
    };
    match ty.kind() {
        InferTy::InferVar { .. } => baml_type::LoweringTy::Infer,
        InferTy::List(inner) => baml_type::LoweringTy::List(Box::new(ty_to_lowering_ty(inner))),
        InferTy::Map { key, value } => baml_type::LoweringTy::Map {
            key: Box::new(ty_to_lowering_ty(key)),
            value: Box::new(ty_to_lowering_ty(value)),
        },
        InferTy::Union(members) => baml_type::LoweringTy::Union(convert_all(members)),
        InferTy::Tuple(elements) => baml_type::LoweringTy::Tuple(convert_all(elements)),
        InferTy::Class(name, args) => baml_type::LoweringTy::Class(name.clone(), convert_all(args)),
        InferTy::GenericTypeAlias(name, args) => {
            baml_type::LoweringTy::GenericTypeAlias(name.clone(), convert_all(args))
        }
        InferTy::Interface(name, args, pins) => {
            baml_type::LoweringTy::Interface(name.clone(), convert_all(args), convert_pins(pins))
        }
        InferTy::Function {
            params,
            ret,
            throws,
        } => baml_type::LoweringTy::Function {
            params: params
                .iter()
                .map(|param| baml_type::LoweringFunctionParamTy {
                    name: param.name.clone(),
                    ty: ty_to_lowering_ty(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(ty_to_lowering_ty(ret)),
            throws: Box::new(ty_to_lowering_ty(throws)),
        },
        InferTy::Future(value, error) => baml_type::LoweringTy::Future(
            Box::new(ty_to_lowering_ty(value)),
            Box::new(ty_to_lowering_ty(error)),
        ),
        InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => baml_type::LoweringTy::AssociatedTypeProjection {
            base: Box::new(ty_to_lowering_ty(base)),
            interface: Box::new(baml_type::LoweringInterface::new(
                interface.name.clone(),
                convert_all(&interface.generics),
                convert_pins(&interface.associated_types),
            )),
            member: member.clone(),
        },
        _ => unreachable!("closed leaves take the ClosedTy fast path"),
    }
}

#[cfg(test)]
mod syntactic_union_tests {
    use super::*;

    fn union(members: &[Ty]) -> Ty {
        Ty::union(members.iter().cloned())
    }

    #[test]
    fn singleton_collapses_to_member() {
        assert_eq!(syntactic_union(&[Ty::int()]), Ty::int());
    }

    #[test]
    fn empty_collapses_to_never() {
        assert_eq!(syntactic_union(&[]), Ty::never());
    }

    #[test]
    fn never_members_drop() {
        assert_eq!(syntactic_union(&[Ty::never(), Ty::int()]), Ty::int());
    }

    #[test]
    fn nested_unions_flatten_and_dedup() {
        let nested = union(&[Ty::int(), Ty::string()]);
        let flat = syntactic_union(&[nested, Ty::int()]);
        assert_eq!(flat, union(&[Ty::int(), Ty::string()]));
    }
}

#[cfg(test)]
mod generic_alias_regression_tests {
    use super::*;

    fn infer_function_errors(source: &str, fn_name: &str) -> Vec<crate::diagnostics::TirTypeError> {
        let (db, root) = crate::test_heads::make_test_db(source);
        let func = crate::lower::test_find_function(&db, root, fn_name);
        infer_body(&db, BodyOwnerId::Function(func))
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect()
    }

    #[test]
    fn nested_same_generic_alias_in_contextual_typing_does_not_hide_arm() {
        let source = "\
type Opt<T> = T | null
function f<U>(xs: Opt<Opt<string[]>> | U[], x: U) -> U { x }
function caller() -> int { f([\"x\"], 1) }
";
        let errors = infer_function_errors(source, "caller");
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
    }

    #[test]
    fn pinned_hole_generic_alias_retains_alias_bounds() {
        let preamble = "\
interface Marker {}
interface I<T> { type Item }
type A<T extends Marker> = I<T>
";
        let has_marker_mismatch = |errors: &[crate::diagnostics::TirTypeError]| {
            errors.iter().any(|e| {
                matches!(
                    e,
                    crate::diagnostics::TirTypeError::TypeMismatch {
                        expected: baml_type::Ty::Interface(iface, ..),
                        got: baml_type::Ty::Int,
                    } if iface.name().as_str() == "Marker"
                )
            })
        };

        let top_bad = format!(
            "{preamble}function check_fn(v: I<int, Item = string>) -> int {{ let x: A<_, Item = string> = v\n 1 }}"
        );
        let errors = infer_function_errors(&top_bad, "check_fn");
        assert!(has_marker_mismatch(&errors), "top-level: got {errors:?}");

        let nested_bad = format!(
            "{preamble}class Box<T> {{ value: T }}\nfunction check_fn(v: Box<I<int, Item = string>>) -> int {{ let x: Box<A<_, Item = string>> = v\n 1 }}"
        );
        let nested_errors = infer_function_errors(&nested_bad, "check_fn");
        assert!(
            has_marker_mismatch(&nested_errors),
            "nested: got {nested_errors:?}"
        );

        let ok = format!(
            "{preamble}class Good {{}}\nimplement Marker for Good {{}}\nfunction check_fn(v: I<Good, Item = string>) -> int {{ let x: A<_, Item = string> = v\n 1 }}"
        );
        let ok_errors = infer_function_errors(&ok, "check_fn");
        assert!(ok_errors.is_empty(), "valid case: got {ok_errors:?}");
    }

    #[test]
    fn catch_arm_hole_alias_keeps_missing_associated_type_binding_diagnostic() {
        let source = "\
interface Marker {}
interface I<T> { type Item }
type A<T extends Marker> = I<T>
function fail() -> int throws string { throw \"boom\" }
function check_fn() -> int {
    fail() catch (e) {
        _: A<_> => 1
        _ => 2
    }
}
";
        let errors = infer_function_errors(source, "check_fn");
        assert!(
            errors.iter().any(|e| matches!(
                e,
                crate::diagnostics::TirTypeError::MissingAssociatedTypeBindings { .. }
            )),
            "expected `MissingAssociatedTypeBindings` on catch arm `_: A<_>`, got {errors:?}"
        );
    }

    #[test]
    fn nested_identity_generic_alias_admits_implicit_unit_hole() {
        let source = "\
type Id<T> = T
function check_fn() -> int {
    let x: Id<Id<_>> = { let y = 1; };
    1
}
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let func = crate::lower::test_find_function(&db, root, "check_fn");
        let inferred = infer_body(&db, BodyOwnerId::Function(func));
        let errors: Vec<_> = inferred
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect();
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        for ty in inferred.type_of_pat.values() {
            assert!(
                !baml_type::contains_error(ty),
                "expected no error in pat type, got {ty:?}"
            );
        }
    }

    #[test]
    fn generic_alias_to_primitive_resolves_companion_static_method() {
        use salsa::Setter as _;

        #[salsa::db]
        #[derive(Clone)]
        struct MultiRootDb {
            storage: salsa::Storage<Self>,
            roots: Option<baml_base::SourceRootTable>,
            lang: Option<baml_compiler2_hir::inputs::LangRootsInput>,
        }
        #[salsa::db]
        impl salsa::Database for MultiRootDb {}
        #[salsa::db]
        impl baml_compiler2_hir::Db for MultiRootDb {
            fn source_roots(&self) -> baml_base::SourceRootTable {
                self.roots.expect("roots set")
            }
            fn lang_roots_input(&self) -> Option<baml_compiler2_hir::inputs::LangRootsInput> {
                self.lang
            }
        }

        let mut db = MultiRootDb {
            storage: salsa::Storage::default(),
            roots: None,
            lang: None,
        };
        let baml_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Stdlib,
            Some(Name::new("baml")),
            Vec::new(),
            None,
            Vec::new(),
        );
        let baml_file = baml_base::SourceFile::new(
            &db,
            "class Float { function nan() -> float { 0.0 } }\n".to_string(),
            baml_base::SourcePath::new("float.baml").unwrap(),
            baml_base::FileId::new(0),
            baml_root,
        );
        baml_root.set_files(&mut db).to(vec![baml_file]);

        let user_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("baml"),
                root: baml_root,
            }],
        );
        let user_file = baml_base::SourceFile::new(
            &db,
            "\
type Id<T> = T
function direct_fn() -> float { float.nan() }
function check_fn() -> float { Id<float>.nan() }
"
            .to_string(),
            baml_base::SourcePath::new("main.baml").unwrap(),
            baml_base::FileId::new(1),
            user_root,
        );
        user_root.set_files(&mut db).to(vec![user_file]);
        db.roots = Some(baml_base::SourceRootTable::new(
            &db,
            vec![baml_root, user_root],
        ));
        let lang_roots =
            baml_base::LangRoots::default().with(baml_base::LangPackage::Baml, baml_root);
        db.lang = Some(baml_compiler2_hir::inputs::LangRootsInput::new(
            &db, lang_roots,
        ));

        let direct = crate::lower::test_find_function(&db, user_root, "direct_fn");
        let direct_errors: Vec<_> = infer_body(&db, BodyOwnerId::Function(direct))
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect();
        assert!(
            direct_errors.is_empty(),
            "direct `float.nan()` failed: {direct_errors:?}"
        );

        let func = crate::lower::test_find_function(&db, user_root, "check_fn");
        let errors: Vec<_> = infer_body(&db, BodyOwnerId::Function(func))
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect();
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
    }

    #[test]
    fn explicit_call_type_args_check_generic_alias_bounds() {
        let source = "\
interface Comparable {}
class NotComparable {}
class Good {}
implement Comparable for Good {}
type ComparableList<T extends Comparable> = T[]
class TypeHolder {
    function of<T>() -> int { 1 }
}
function take_type<T>() -> int { 1 }
function bad_free() -> int { take_type<ComparableList<NotComparable>>() }
function bad_static() -> int { TypeHolder.of<ComparableList<NotComparable>>() }
function ok_free() -> int { take_type<ComparableList<Good>>() }
";
        let has_comparable_mismatch = |errors: &[crate::diagnostics::TirTypeError]| {
            errors.iter().any(|e| {
                matches!(
                    e,
                    crate::diagnostics::TirTypeError::TypeMismatch {
                        expected: baml_type::Ty::Interface(iface, ..),
                        got: baml_type::Ty::Class(cls, ..),
                    } if iface.name().as_str() == "Comparable"
                        && cls.name().as_str() == "NotComparable"
                )
            })
        };

        let free_errors = infer_function_errors(source, "bad_free");
        assert!(
            has_comparable_mismatch(&free_errors),
            "bad_free: expected Comparable bound violation, got {free_errors:?}"
        );
        let static_errors = infer_function_errors(source, "bad_static");
        assert!(
            has_comparable_mismatch(&static_errors),
            "bad_static: expected Comparable bound violation, got {static_errors:?}"
        );
        let ok_errors = infer_function_errors(source, "ok_free");
        assert!(
            ok_errors.is_empty(),
            "ok_free: expected no errors, got {ok_errors:?}"
        );
    }

    #[test]
    fn hole_carrying_interface_and_alias_preserve_default_associated_type_holes() {
        let preamble = "\
interface I<T> { type Item = T }
type A<T> = I<T>
";
        let ok_src = format!(
            "{preamble}\
function ok_fn(v: I<int, Item = int>) -> int {{
    let x: A<_> = v
    let y: I<_> = v
    1
}}
"
        );
        let (db, root) = crate::test_heads::make_test_db(&ok_src);
        let func = crate::lower::test_find_function(&db, root, "ok_fn");
        let inferred = infer_body(&db, BodyOwnerId::Function(func));
        assert!(
            inferred.diagnostics.is_empty(),
            "ok_fn: expected no errors, got {:?}",
            inferred.diagnostics
        );
        for ty in inferred.type_of_pat.values() {
            assert!(
                !baml_type::contains_error(ty),
                "ok_fn: binding type should not contain Error: {ty:?}"
            );
        }

        let bad_alias = format!(
            "{preamble}\
function check_fn(v: I<int, Item = string>) -> int {{
    let x: A<_> = v
    1
}}
"
        );
        let alias_errors = infer_function_errors(&bad_alias, "check_fn");
        assert!(
            alias_errors
                .iter()
                .any(|e| matches!(e, crate::diagnostics::TirTypeError::TypeMismatch { .. })),
            "bad_alias: expected TypeMismatch when Item disagrees with T, got {alias_errors:?}"
        );

        let bad_direct = format!(
            "{preamble}\
function check_fn(v: I<int, Item = string>) -> int {{
    let y: I<_> = v
    1
}}
"
        );
        let direct_errors = infer_function_errors(&bad_direct, "check_fn");
        assert!(
            direct_errors
                .iter()
                .any(|e| matches!(e, crate::diagnostics::TirTypeError::TypeMismatch { .. })),
            "bad_direct: expected TypeMismatch when Item disagrees with T, got {direct_errors:?}"
        );
    }
}

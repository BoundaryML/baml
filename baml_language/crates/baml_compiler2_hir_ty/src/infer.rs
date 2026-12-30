//! Body type inference: `infer_body` walks one body owner's expression tree
//! with an `InferenceContext` over an [`unify::InferenceTable`].
//!
//! Checking is bidirectional. `infer_expr` synthesizes a type with an
//! `Expectation` flowing down (it informs shape: container elements, branch
//! pass-through, lambda signatures); `check_expr` also emits a `Sub`
//! constraint, discharged eagerly: invariant heads decay to `Eq`, ground
//! pairs ask the canonical oracle, variable-headed pairs deposit bounds, and
//! what is left waits for finish. Control-flow merge points join through
//! `union_of`: the canonical union once its members are variable-free, a
//! syntactic one until then. `Diverges` tracks `never`. A lambda deduces its
//! unwritten signature slots from the expected function type, and its body
//! types in the owner's table under the lambda's scope.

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
    unify::collect_infer_vars,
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

/// Where a type-qualified reference's own generic arguments come from: the
/// call site's written type arguments, or fresh variables for a reference in
/// value position.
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
        self.call_with_skip().map(|(call, _)| call)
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

/// The structural part of union canonicalization, safe on members that carry
/// variables: nested unions flatten, `never` and repeats drop, no members is
/// `never`, and one member stands for itself. The semantic part (absorption,
/// a literal into its base) needs variable-free members and stays with the
/// canonical path.
///
/// A one-member union must collapse: unification relates unions member by
/// member, so `Union([?0])` could never unify with the type `?0` solves to.
fn syntactic_union(members: &[Ty]) -> Ty {
    baml_type::flat_union(
        members.iter().cloned(),
        |ty| match ty.kind() {
            InferTy::Union(nested) => Ok(nested.clone()),
            InferTy::Never => Ok(Box::default()),
            _ => Err(ty),
        },
        Ty::never(),
        |members| Ty::intern(InferTy::Union(members)),
    )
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

/// Which rule a tagged template's tag broke.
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
    Anchored(BodyTypeRefId),
    /// An expression-position hole: unconditionally diagnosed (E0147),
    /// instantiated only for recovery.
    ExprPosition(ExprId),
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
    /// finish.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Suppress {
    /// A member lookup that is a probe: a failed lookup reports only when no
    /// fallback is left to try.
    MemberProbe,
    /// An optional-call callee inferred as an ordinary expression. Its
    /// arguments still provide specialization evidence after the callee
    /// has been typed, so a generic value diagnostic must remain
    /// conditional until the whole call has been checked.
    OptionalCallee,
    /// An or-pattern alternative: one that cannot match is fine; only the
    /// whole `|` chain failing to overlap reports, from the chain itself.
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

/// A function body's inference: the crate's central query. Its inputs carry
/// no spans, so an edit that only moves the body leaves the result unchanged
/// and its readers do not rerun.
#[salsa::tracked(returns(ref), cycle_initial = infer_function_body_cycle_initial)]
fn infer_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::Function(function))
}

/// A top-level `let`'s inference. Mutually recursive lets are an error, so
/// the cycle seed is error-typed; the in-flight set normally stops the
/// recursion before Salsa has to recover.
#[salsa::tracked(returns(ref), cycle_initial = infer_let_body_cycle_initial)]
fn infer_let_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    let _in_flight = InFlightLetOwner::enter(db, let_binding);
    infer_body_impl(db, BodyOwnerId::Let(let_binding))
}

/// A function's parameter defaults, inferred as a body of their own. No
/// cycle seed: no signature is computed from its defaults' inference.
#[salsa::tracked(returns(ref))]
fn infer_parameter_defaults<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::ParameterDefaults(function))
}

/// A class's typed-tag arguments, inferred as a body of their own.
#[salsa::tracked(returns(ref))]
fn infer_class_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> InferenceResult<'db> {
    let checked = crate::tags::checked_class_tags(db, class);
    infer_tags(db, BodyOwnerId::ClassTags(class), &checked.arg_checks)
}

/// An enum's typed-tag arguments, inferred as a body of their own.
#[salsa::tracked(returns(ref))]
fn infer_enum_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: baml_compiler2_hir::loc::EnumLoc<'db>,
) -> InferenceResult<'db> {
    let checked = crate::tags::checked_enum_tags(db, enm);
    infer_tags(db, BodyOwnerId::EnumTags(enm), &checked.arg_checks)
}

/// Most declarations have no tag argument to check, and need no inference run.
fn infer_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    arg_checks: &[(ExprId, Option<baml_type::Ty>)],
) -> InferenceResult<'db> {
    if arg_checks.is_empty() {
        return InferenceResult::empty(baml_type::Ty::Never);
    }
    infer_body_impl(db, owner)
}

/// The function whose environment `owner` types in: itself, or the one its
/// parameter defaults belong to.
fn environment_function(
    owner: BodyOwnerId<'_>,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'_>> {
    match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            Some(function)
        }
        BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => None,
    }
}

/// The declared interface bounds of each type parameter in scope in
/// `owner`'s body.
pub(crate) fn owner_declared_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>> {
    environment_function(owner)
        .map(|function| crate::lower::function_generic_bounds(db, function))
        .unwrap_or_default()
}

/// The inferred types of one body. Lambdas are typed inside their owner's
/// run.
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
    let expr_body = body.expr_body();
    let mut lower = lower_ctx_for_file(db, owner.file(db));
    let mut param_tys = Vec::new();
    // A function's body and its parameter defaults share one environment.
    if let Some(function) = environment_function(owner) {
        param_tys = function_signature(db, function)
            .params
            .iter()
            .map(|param| crate::impls::interned_ty(&param.ty))
            .collect();
        let frame = function_generic_frame(db, function);
        let impl_target = crate::lower::owner_impl_target(db, function, &frame);
        lower = lower
            .with_frame(frame)
            .with_bounds(owner_declared_bounds(db, owner))
            .with_self_ty(body_self_ty(db, function))
            .with_impl_target(impl_target);
    }
    let (return_ty, clause) = match owner {
        BodyOwnerId::Function(function) => (
            Some(crate::impls::interned_ty(
                &function_signature(db, function).ret,
            )),
            // The owner checks its throw sites against the WRITTEN clause (a
            // partial clause opens the contract), never the caller-facing
            // surface, which for a partial clause is derived FROM those sites.
            match crate::lower::declared_throws(db, function) {
                crate::lower::DeclaredThrows::Closed(declared) => {
                    ThrowsClause::Closed(Ty::from_plain(declared))
                }
                crate::lower::DeclaredThrows::Partial { named } => ThrowsClause::Open {
                    named: Ty::from_plain(named),
                },
                crate::lower::DeclaredThrows::Omitted => ThrowsClause::Inferred,
            },
        ),
        // A global's initializer checks against its annotation the way a
        // function body checks against its declared return type.
        BodyOwnerId::Let(binding) => (
            crate::lower::let_declared_type(db, binding)
                .as_ref()
                .map(crate::impls::interned_ty),
            ThrowsClause::Inferred,
        ),
        BodyOwnerId::ParameterDefaults(_)
        | BodyOwnerId::ClassTags(_)
        | BodyOwnerId::EnumTags(_) => (None, ThrowsClause::Inferred),
    };
    let mut ctx = InferenceContext::new(db, owner, lower, param_tys, return_ty, clause);
    let roots: Vec<(ExprId, Option<Ty>)> = match owner {
        BodyOwnerId::Function(function)
            if baml_compiler2_hir::item_data::function_data(db, function)
                .trust_me_bro
                .is_some() =>
        {
            let mut result = ctx.finish(None);
            result
                .diagnostics
                .extend(expr_body.and_then(|body| invalid_trust_me_bro_body(db, function, body)));
            return result;
        }
        BodyOwnerId::Function(_) | BodyOwnerId::Let(_) => {
            if let Some(expr_body) = expr_body {
                ctx.infer_expr_body(expr_body);
            }
            return ctx.finish(expr_body);
        }
        // A default checks against its parameter's declared type, which the
        // callee's entry code relies on.
        BodyOwnerId::ParameterDefaults(function) => {
            baml_compiler2_hir::signature::function_parameter_defaults(db, function)
                .params
                .iter()
                .enumerate()
                .filter_map(|(index, default)| {
                    let default = default.as_ref()?;
                    Some((default.expr.expr(), ctx.param_tys.get(index).cloned()))
                })
                .collect()
        }
        BodyOwnerId::ClassTags(class) => {
            tag_roots(&crate::tags::checked_class_tags(db, class).arg_checks)
        }
        BodyOwnerId::EnumTags(enm) => {
            tag_roots(&crate::tags::checked_enum_tags(db, enm).arg_checks)
        }
    };
    if let Some(arena) = expr_body {
        ctx.infer_arena_roots(arena, roots);
    }
    ctx.finish(expr_body)
}

/// Each matched tag argument, with its `build_tag` parameter's declared type.
fn tag_roots(arg_checks: &[(ExprId, Option<baml_type::Ty>)]) -> Vec<(ExprId, Option<Ty>)> {
    arg_checks
        .iter()
        .map(|(arg, expected)| (*arg, expected.as_ref().map(crate::impls::interned_ty)))
        .collect()
}

/// What a written `Self` means in `function`'s body, when it is a concrete
/// type. A plain class method has none: its signature may write `Self`, its
/// body may not. In an `implements` block `Self` is the implementing type;
/// in an interface's default body it is the frame's own parameter.
fn body_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Option<baml_type::Ty> {
    use baml_compiler2_hir::item_data::{MethodOwner, method_interface_target, method_owner};
    if let Some(MethodOwner::Class(_)) = method_owner(db, function) {
        debug_assert!(
            method_interface_target(db, function).is_none(),
            "interface targets are recorded on impl-block methods, which are Impl-owned",
        );
        return None;
    }
    crate::lower::owner_self_ty(db, function)
}

/// The report on a `//baml:trust_me_bro` function whose body is anything but
/// one string holding inline MIR.
fn invalid_trust_me_bro_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
    body: &ExprBody,
) -> Option<crate::diagnostics::TirDiagnostic<'db>> {
    use baml_compiler2_ast::{TemplateSegment, TemplateTag};

    use crate::diagnostics::{DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError};

    let is_plain_text = |expr: ExprId| match &body.exprs[expr] {
        Expr::Literal(Literal::String(_)) => true,
        Expr::Template {
            tag: TemplateTag::Default { .. },
            segments,
        } => segments
            .iter()
            .all(|segment| matches!(segment, TemplateSegment::Text(_))),
        _ => false,
    };
    if let Some(root) = body.root_expr
        && let Expr::Block {
            stmts,
            tail_expr: Some(tail),
            ..
        } = &body.exprs[root]
        && stmts.is_empty()
        && is_plain_text(*tail)
    {
        return None;
    }
    Some(TirDiagnostic {
        error: TirTypeError::InvalidTrustMeBroBody {
            message: "`//baml:trust_me_bro` function body must be a single string or plain backtick literal containing inline MIR".to_string(),
        },
        severity: DiagnosticSeverity::Error,
        primary: body.root_expr.map_or_else(
            || {
                DiagnosticLocation::Span(
                    baml_compiler2_hir::item_data::function_source_map(db, function).span,
                )
            },
            DiagnosticLocation::Expr,
        ),
        related: Vec::new(),
    })
}

/// Which bounded-var classes a finish-fixpoint round may commit: the
/// eager tier solves fully-ground classes only; the ground-subset tier
/// is the quiescence-only fallback (see `finish`). Demand points
/// (`structurally_resolve`) bypass the tiers - a structure demand
/// commits from whatever has accumulated.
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
    /// The context is not the unit type. It has ruled it out when `refused`,
    /// and may still solve to it otherwise: judged at finish.
    Unmet { expected: Ty, refused: bool },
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

/// Whether execution can proceed past the current point: a `return` or
/// `throw` sets `Always`, and a block whose statements always diverge types
/// as `never`. Ordered, `Maybe` first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Diverges {
    Maybe,
    Always,
}

impl Diverges {
    /// Sequential combination: diverged stays diverged.
    fn or(self, other: Diverges) -> Diverges {
        self.max(other)
    }

    /// Branch combination: all branches must diverge.
    fn and(self, other: Diverges) -> Diverges {
        self.min(other)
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
    /// The value is not observed: a statement expression, a loop or `defer`
    /// body. It constrains nothing, and nothing typed by a block-scoped
    /// `let type T = …` binding can leave a block through it.
    Discarded,
    /// The context is an error-recovery sentinel, already diagnosed: the
    /// value is checked against nothing and reports nothing of its own,
    /// so a single mistake in a signature does not cascade into the body.
    Erroneous,
}

impl Expectation {
    /// The context a written type gives, which may be missing, or hold an
    /// error that is already diagnosed.
    fn of(expected: Option<&Ty>) -> Expectation {
        match expected {
            None => Expectation::None,
            Some(expected) if expected.has_error() => Expectation::Erroneous,
            Some(expected) => Expectation::HasType(expected.clone()),
        }
    }

    /// The `Error` sentinel is never propagated as context. Top-level only: a
    /// nested sentinel must not discard the useful structure around it.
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
        let Expectation::HasType(ty) = self else {
            return self.clone();
        };
        let resolved = table.shallow_resolve(ty);
        if matches!(resolved.kind(), InferTy::InferVar { .. }) {
            Expectation::None
        } else {
            Expectation::HasType(resolved)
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
    /// The body this run infers. A global that reads itself is recognized by
    /// it, instead of asking Salsa for the result being built.
    owner: BodyOwnerId<'db>,
    /// The owner's parameter types, from its lowered signature, indexed by
    /// declaration position.
    param_tys: Vec<Ty>,
    /// Every type annotation written in this body, pre-lowered to span-free
    /// `TypeRef`s.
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
    /// finalize reports E0147 `CannotInferType` there.
    hole_vars: Vec<(baml_type::interned::InferVar, BodyTypeRefId)>,
    diagnosed_infer_vars: FxHashSet<baml_type::interned::InferVar>,
    /// One lowering per written body annotation: the let rule, the pattern
    /// walk, and the backfill must read the same instantiated hole variables
    /// for one `BodyTypeRefId`, or only one consumer's copy is solved.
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
    /// The constructs around the current point that hold reports quiet,
    /// innermost last; see [`Suppress`].
    suppressions: Vec<Suppress>,
    table: InferenceTable,
    /// The accumulators a probe rolls back; see [`Journals`].
    journals: Journals<'db>,
    /// The expression whose check is currently relating types: obligations
    /// born inside a structural `sub` recursion report here.
    obligation_anchor: Option<ExprId>,
    /// One frame per enclosing `OptionalChain` (chains nest through
    /// arguments), owned by the chain boundary: the links inside it see the
    /// non-null type.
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
    wf_scope_env: std::cell::OnceCell<FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>>,
    /// The pattern-reachability oracle's pre-folded alias map, built once
    /// per inference on first use.
    overlap_aliases:
        std::cell::OnceCell<std::collections::HashMap<baml_type::DeclName, baml_type::Ty>>,
    /// A binding's runtime operand can be reached by more than one inference
    /// road (for example the claim and body passes over a catch arm). Its
    /// expression effects and diagnostics must still be inferred once.
    validated_runtime_operands: FxHashSet<ExprId>,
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
                owner_file.source_root(db),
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
            diagnosed_infer_vars: FxHashSet::default(),
            annotation_cache: FxHashMap::default(),
            silent_probe_depth: 0,
            deferred_annotation_wf: Vec::new(),
            canonical_cache: baml_type::normalize::InternedCanonicalCache::default(),
            suppressions: Vec::new(),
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
            validated_runtime_operands: FxHashSet::default(),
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

    /// The function whose environment this run types in, which resolves
    /// owner-scoped receivers (`self`, and `default` inside an `implements`
    /// block).
    fn owner_function(&self) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        environment_function(self.owner)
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
        self.suppressions.contains(&what)
    }

    /// Runs `f` with reports of `what`'s kind held quiet; nesting counts.
    fn with_suppressed<R>(&mut self, what: Suppress, f: impl FnOnce(&mut Self) -> R) -> R {
        self.suppressions.push(what);
        let out = f(self);
        self.suppressions.pop();
        out
    }

    /// Types a body without a single root: a function's parameter defaults, or
    /// a declaration's tag arguments. Each root checks against its expected
    /// type, and is inferred freely when that type is missing or erroneous.
    fn infer_arena_roots(&mut self, arena: &ExprBody, roots: Vec<(ExprId, Option<Ty>)>) {
        let roots_are_tag_args = matches!(
            self.owner,
            BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_)
        );
        self.register_property_shorthands(arena);
        for (root, expected) in roots {
            let expected = expected.filter(|ty| !ty.has_error());
            self.check_against(arena, root, expected.as_ref());
            if roots_are_tag_args
                && !crate::tags::is_const_tag_expr(self.db, arena, root, &self.result, |ty| {
                    ty.has_error()
                })
            {
                self.report(PendingDiag::TagArgNotConstant { expr: root });
            }
        }
        self.check_tag_values(arena);
        self.backfill_untyped_patterns(arena);
    }

    /// Queues a diagnostic; it is finalized at finish.
    fn report(&mut self, diag: PendingDiag<'db>) {
        self.journals.pending_diags.push(diag);
    }
}

/// `ty` with every inference variable replaced by what `fill` gives for it.
fn replace_infer_vars(ty: &Ty, fill: &impl Fn(baml_type::interned::InferVar) -> Ty) -> Ty {
    match ty.kind() {
        InferTy::InferVar { var } => fill(*var),
        _ if !ty.has_infer() => ty.clone(),
        kind => Ty::intern(kind.map_children(|child| replace_infer_vars(child, fill))),
    }
}

/// `ty` with every inference variable replaced by the closed type `fill`.
fn close_with(ty: &Ty, fill: &Ty) -> ClosedTy {
    ClosedTy::try_from(replace_infer_vars(ty, &|_| fill.clone()))
        .unwrap_or_else(|_| unreachable!("every inference variable was replaced by a closed type"))
}

/// Replaces every unsolved inference variable with a rigid placeholder (a
/// type parameter named after the variable) for the judgment at quiescence:
/// a rigid parameter is opaque to the subtype oracle, so the pair fails only
/// when no solution could satisfy it.
fn skolemize_infer(ty: &Ty) -> Ty {
    replace_infer_vars(ty, &|var| {
        Ty::intern(InferTy::TypeVar(baml_type::ParamTy::new(
            // Counted DOWN from the top of the declared space, below
            // `SCOPED_PARAM_BIT`: a skolem is neither a declared frame
            // position nor a block-scoped binding, and with the scoped bit
            // the escape checks and the relaxation would answer for a
            // placeholder no block ever bound.
            (SCOPED_PARAM_BIT - 1) - var.index(),
            baml_type::Name::new(format!("?{}", var.index())),
        )))
    })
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
) -> Vec<baml_type::ParamTy> {
    let frame = callable_generic_frame(db, callable);
    let signature = callable_signature(db, callable);
    let throws = crate::impls::interned_ty(callable_throws_of(db, callable));
    let values: Vec<Ty> = signature
        .params
        .iter()
        .map(|param| &param.ty)
        .chain([&signature.return_type])
        .map(crate::impls::interned_ty)
        .collect();
    frame
        .params
        .iter()
        .zip(frame.bounds.iter())
        .skip(frame.own_start)
        .filter(|(param, bounds)| {
            bounds.is_empty()
                && values
                    .iter()
                    .chain([&throws])
                    .any(|ty| ty_mentions_param(ty, param))
                && !values.iter().any(|ty| mentions_param_as_value(ty, param))
                && !throws_mentions_param_as_value(&throws, param)
        })
        .map(|(param, _)| param.clone())
        .collect()
}

/// Whether `test` holds for a direct child of `ty`.
fn any_child(ty: &Ty, mut test: impl FnMut(&Ty) -> bool) -> bool {
    let mut found = false;
    baml_type::interned::for_each_child(ty.kind(), |child| found = found || test(child));
    found
}

/// Whether `param` occurs in `ty` other than as a member of a function
/// type's `throws` - a VALUE occurrence.
fn mentions_param_as_value(ty: &Ty, param: &baml_type::ParamTy) -> bool {
    if !ty.has_typevar() {
        return false;
    }
    match ty.kind() {
        InferTy::TypeVar(p) => p == param,
        InferTy::Function {
            params,
            ret,
            throws,
        } => {
            params
                .iter()
                .any(|function_param| mentions_param_as_value(&function_param.ty, param))
                || mentions_param_as_value(ret, param)
                || throws_mentions_param_as_value(throws, param)
        }
        _ => any_child(ty, |child| mentions_param_as_value(child, param)),
    }
}

/// [`mentions_param_as_value`] for a `throws` type: the parameter as a
/// whole member (`throws E`, `throws E | Boom`) is an effect occurrence;
/// anywhere deeper (`throws Box<E>`) it is a value.
fn throws_mentions_param_as_value(throws: &Ty, param: &baml_type::ParamTy) -> bool {
    match throws.kind() {
        InferTy::TypeVar(_) => false,
        InferTy::Union(members) => members
            .iter()
            .any(|member| throws_mentions_param_as_value(member, param)),
        _ => mentions_param_as_value(throws, param),
    }
}

/// Whether `param` occurs anywhere inside `ty`.
pub(crate) fn ty_mentions_param(ty: &Ty, param: &baml_type::ParamTy) -> bool {
    ty.has_typevar()
        && (matches!(ty.kind(), InferTy::TypeVar(p) if p == param)
            || any_child(ty, |child| ty_mentions_param(child, param)))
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
    signature
        .params
        .iter()
        .map(|function_param| &function_param.ty)
        .chain([&signature.return_type, throws])
        .any(|ty| {
            baml_type::contains_ty_where(
                ty,
                &|part| matches!(part, baml_type::Ty::TypeVar(p) if p == param),
            )
        })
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

/// The union of finalized (plain) members, flat and without repeats.
fn plain_union(members: impl IntoIterator<Item = baml_type::Ty>) -> baml_type::Ty {
    baml_type::flat_union(
        members,
        |ty| match ty {
            baml_type::Ty::Union(nested) => Ok(nested),
            other => Err(other),
        },
        baml_type::Ty::Never,
        baml_type::Ty::Union,
    )
}

/// The one type a `throws` clause must name to cover `facts`, in the order
/// given, or `None` when nothing is thrown.
///
/// A message quotes this SINGLE type rather than joining the members'
/// renderings, because a joined union does not read back as the type it was
/// built from: `string | () -> unknown throws never` parses as
/// `string | unknown`. Rendering one union lets the renderer parenthesize what
/// needs it.
fn throws_clause_union(facts: impl IntoIterator<Item = baml_type::Ty>) -> Option<baml_type::Ty> {
    let facts: Vec<baml_type::Ty> = facts.into_iter().collect();
    (!facts.is_empty()).then(|| plain_union(facts))
}

/// Whether a finalized (plain) type names a block-scoped parameter.
fn mentions_scoped_param(ty: &baml_type::Ty) -> bool {
    baml_type::contains_ty_where(
        ty,
        &|candidate| matches!(candidate, baml_type::Ty::TypeVar(param) if param.is_scoped()),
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
/// any other constructor with a mention inside collapses whole (`T[]` →
/// `unknown`).
///
/// This is what a clause outside the block may say about a value typed by
/// the binding; it is never applied for the author - they write it.
fn nearest_scoped_relaxation(ty: &baml_type::Ty, variance: RelaxationVariance) -> baml_type::Ty {
    use baml_type::Ty as Plain;
    if !mentions_scoped_param(ty) {
        return ty.clone();
    }
    match ty {
        Plain::Union(members) => {
            let relaxed: Vec<Plain> = members
                .iter()
                .map(|member| nearest_scoped_relaxation(member, variance))
                .collect();
            // The top type absorbs the union; the bottom type vanishes from it.
            if relaxed.contains(&Plain::Unknown) {
                return Plain::Unknown;
            }
            plain_union(
                relaxed
                    .into_iter()
                    .filter(|member| !matches!(member, Plain::Never)),
            )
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
        _ => variance.bound(),
    }
}

/// The first block-scoped parameter (`let type T = …`) `ty` mentions, in walk
/// order, that is `wanted`.
fn first_scoped_param(
    ty: &Ty,
    wanted: &impl Fn(&baml_type::ParamTy) -> bool,
) -> Option<baml_type::ParamTy> {
    if !ty.has_typevar() {
        return None;
    }
    if let InferTy::TypeVar(param) = ty.kind() {
        return (param.is_scoped() && wanted(param)).then(|| param.clone());
    }
    let mut found = None;
    baml_type::interned::for_each_child(ty.kind(), |child| {
        if found.is_none() {
            found = first_scoped_param(child, wanted);
        }
    });
    found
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
    /// The plain form of a type finalize has already closed. Every recorded
    /// type should have been: one that arrives open is asserted against, and
    /// finalized here so the conversion stays total. A type that may still be
    /// open mid-inference must not come through here, where finalizing would
    /// erase a variable that could still be solved.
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

    /// [`Self::materialize_ty`] for an interface constraint.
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

    /// The finalized working result as the public plain one, the last step of
    /// `finish`: no interned handle escapes inference.
    fn materialize_result(&mut self, working: WorkingResult<'db>) -> InferenceResult<'db> {
        let Ok(plain) =
            working.try_map_types(|ty| Ok::<_, std::convert::Infallible>(self.materialize_ty(&ty)));
        plain
    }
}

/// The callable's value type at its own symbolic frame (each slot its rigid
/// parameter): the shape the "not specialized" diagnostic shows.
fn generic_function_value_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
    receiver_is_bound: bool,
) -> Ty {
    let instantiation: Vec<Ty> = callable_generic_frame(db, callable)
        .params
        .iter()
        .map(|param| Ty::intern(InferTy::TypeVar(param.clone())))
        .collect();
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
    receiver_is_bound: bool,
) -> Option<String> {
    let ty = generic_function_value_ty(db, callable, receiver_is_bound);
    vp.source_text(&rendered_plain(&ty)).ok()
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

/// A finalized type as a concrete example for a message: `int` stands in for
/// each slot inference left undetermined, which finalize erased to the error
/// sentinel. Only for unbounded slots, which `int` always fits.
fn diagnostic_example_ty(ty: &Ty) -> Ty {
    match ty.kind() {
        InferTy::Error => Ty::int(),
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

/// Replaces every unsolved variable with the `Error` sentinel.
///
/// Precondition: every class this replaces has been reported. `finish`
/// judges the registered origins (a written `_`, a container slot, a lambda
/// parameter, a type parameter's instantiation slot) and then every recorded
/// type, so a class still open here is either diagnosed or tainted by an
/// error that was. `Error` therefore keeps its meaning - "a hard error was
/// reported, do not cascade" - and a program without diagnostics never
/// carries one past this point.
fn erase_infer(ty: &Ty) -> ClosedTy {
    close_with(ty, &Ty::error())
}

/// The plain form of a type that is closed or whose written surface must be
/// kept rather than finalized (the coverage input of an open `throws`). A
/// live variable reads as `unknown`.
///
/// Not the way to put an undetermined type in a MESSAGE - use
/// [`InferenceContext::plain_finalized`]. `unknown` is a real type, so a
/// message naming it claims that inference succeeded and landed there.
fn rendered_plain(ty: &Ty) -> baml_type::Ty {
    close_with(ty, &Ty::intern(InferTy::Unknown)).to_plain()
}

/// A fresh literal widens to its base at binding sites; everything else
/// passes through. Top-level only: a container's elements widen where they
/// join.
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
            // The companion class of a primitive (`self` inside `class Float`)
            // is its primitive for dispatch.
            InferTy::Class(name, args) if args.is_empty() => {
                use baml_type::PrimitiveType;
                match name.builtin_primitive(lang) {
                    Some(
                        primitive @ (PrimitiveType::Int
                        | PrimitiveType::Bigint
                        | PrimitiveType::Float
                        | PrimitiveType::String
                        | PrimitiveType::Bool),
                    ) => Ty::from_plain(&baml_type::Ty::from_primitive(primitive)),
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

/// A type that may still hold unsolved variables, for the bound check on
/// deferred annotations, each variable a `LoweringTy::Infer`. Not the error
/// sentinel: the check skips an argument that holds a hole (`Box<_[]>`) but
/// would judge one that holds an error.
fn ty_to_lowering_ty(ty: &Ty) -> baml_type::LoweringTy {
    use baml_type::LoweringTy;
    if let Ok(closed) = ClosedTy::try_from(ty) {
        return closed.to_plain().as_lowering_ty().clone();
    }
    let convert_all =
        |tys: &[Ty]| -> Box<[LoweringTy]> { tys.iter().map(ty_to_lowering_ty).collect() };
    let convert = |ty: &Ty| Box::new(ty_to_lowering_ty(ty));
    match ty.kind() {
        // The check does not look inside a projection, so an open one is a
        // hole like any other.
        InferTy::InferVar { .. } | InferTy::AssociatedTypeProjection { .. } => LoweringTy::Infer,
        InferTy::List(inner) => LoweringTy::List(convert(inner)),
        InferTy::Map { key, value } => LoweringTy::Map {
            key: convert(key),
            value: convert(value),
        },
        InferTy::Union(members) => LoweringTy::Union(convert_all(members)),
        InferTy::Tuple(elements) => LoweringTy::Tuple(convert_all(elements)),
        InferTy::Class(name, args) => LoweringTy::Class(name.clone(), convert_all(args)),
        InferTy::GenericTypeAlias(name, args) => {
            LoweringTy::GenericTypeAlias(name.clone(), convert_all(args))
        }
        InferTy::Interface(name, args, pins) => LoweringTy::Interface(
            name.clone(),
            convert_all(args),
            pins.iter()
                .map(|(pin, ty)| (pin.clone(), ty_to_lowering_ty(ty)))
                .collect(),
        ),
        InferTy::Function {
            params,
            ret,
            throws,
        } => LoweringTy::Function {
            params: params
                .iter()
                .map(|param| baml_type::LoweringFunctionParamTy {
                    name: param.name.clone(),
                    ty: ty_to_lowering_ty(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: convert(ret),
            throws: convert(throws),
        },
        InferTy::Future(value, error) => LoweringTy::Future(convert(value), convert(error)),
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

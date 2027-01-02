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

use std::sync::Arc;

use baml_compiler2_ast::{
    ArrayExprElement, Expr, ExprBody, ExprId, MapExprMember, ObjectExprMember, PatId, Pattern,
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
pub(crate) use baml_type::SCOPED_PARAM_BIT;
use baml_type::{
    Freshness, Literal, Name,
    interned::{ClosedTy, InferInterface, InferTy, Ty, TyVocabulary as _},
    normalize::canonical_union_interned,
};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

pub(crate) use self::result::WorkingResult;
pub use self::result::{
    CallPlan, CallTypeArgPlan, InferenceResult, MemberResolution, MethodCallee, ParamBinding,
    PathBase, Receiver, RecordedSite, ResolvedPath, ResolvedPathSegment, ScopedTypeBinding,
    WrittenSegment,
};
use self::{
    const_fold::{const_fold_binary, negate_literal},
    flow::{CondFacts, TestPosition},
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
        ImplicitUnitForm, LoopHeaderSlot, ScopedTypeEscapeKind, SpreadContainer, TirDiagnostic,
        TirTypeError, UnitContext,
    },
    extern_loc::{
        ClassRef, EnumRef, FunctionRef, ImplRef, InterfaceRef, extern_class_row,
        extern_function_row, mounted_class_loc,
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
    /// A call, whose first `usize` explicit type arguments a generic
    /// class-alias qualifier has consumed (e.g. `Box<int>.new(1)`).
    Call(ExprId, usize),
    Fresh,
}

impl OwnArgs {
    /// The same source once its qualifier has consumed the call's first
    /// `consumed` written type arguments.
    fn with_consumed(self, consumed: usize) -> OwnArgs {
        match self {
            OwnArgs::Call(call, _) => OwnArgs::Call(call, consumed),
            OwnArgs::Fresh => OwnArgs::Fresh,
        }
    }

    fn call_with_skip(self) -> Option<(ExprId, usize)> {
        match self {
            OwnArgs::Call(call, skip) => Some((call, skip)),
            OwnArgs::Fresh => None,
        }
    }
}

struct DeferredAnnotationWf {
    type_ref: BodyTypeRefId,
    ty: Ty,
    /// What lowering the annotation reported, so the deferred check does not
    /// report it again (`crate::lower::unreported_bound_errors`).
    reported: Vec<crate::lower::LoweringDiag>,
}

/// Cached body-annotation lowering plus any intrinsic annotation diagnostics
/// captured during a silent pattern probe so the committed walk still reports
/// them exactly once.
struct CachedAnnotation<'db> {
    ty: Ty,
    /// Not reported yet.
    diags: Vec<PendingDiag<'db>>,
}

struct ResolvedTypeAliasInfo {
    params: Vec<baml_type::ParamTy>,
    bounds: FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
    body: baml_type::Ty,
}

/// The written/alias-carried halves of a qualified item reference's qualifier:
/// an optional written `Self` type (present in `(Base as I).item` and impl
/// statics, absent in `Alias.item`), plus any pinned interface generic
/// arguments and associated-type bindings. Empty for a bare `Interface.item`.
#[derive(Default)]
struct WrittenQualifier {
    qself: Option<Ty>,
    generics: Vec<Ty>,
    associated_types: Vec<(baml_type::Name, Ty)>,
}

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

/// Depth budget for the role-marker walk over an interpolated type; a
/// recursive alias (`baml.json.json`) would otherwise never bottom out.
const ROLE_MARKER_FUEL: u8 = 16;

#[derive(Debug, Clone, Copy, PartialEq)]
enum IngestHoles {
    Anchored(BodyTypeRefId),
    ExprPosition(ExprId),
}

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
    deferred_subs: Vec<(Ty, Ty, Option<ExprId>)>,
    obligations: Vec<obligations::Pending>,
    /// Pending diagnostics: anchored on arena ids, interned payloads;
    /// finalized into `InferenceResult::diagnostics` (plain types) at
    /// finish.
    pending_diags: Vec<PendingDiag<'db>>,
    /// Escapes refused with no anchor to report at (a relation reached from
    /// a pattern walk or a bound replay): each waits for the block that
    /// binds its parameter to close and is reported at that block's tail.
    anchorless_escapes: Vec<(baml_type::ParamTy, Ty)>,
    provisional_checks: Vec<(ExprId, Ty, Ty)>,
    /// User-source origins for ordinary inference variables that require a
    /// concrete solution, in registration order: the order makes diagnostic
    /// selection stable when several source variables unify into one
    /// unresolved class.
    infer_var_origins:
        indexmap::IndexMap<baml_type::interned::InferVar, InferVarOrigin, FxBuildHasher>,
}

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

#[derive(Debug, Clone, Default)]
enum ThrowsClause {
    #[default]
    Inferred,
    Open {
        named: Ty,
    },
    Closed(Ty),
}

impl ThrowsClause {
    fn closed(&self) -> Option<&Ty> {
        match self {
            ThrowsClause::Closed(declared) => Some(declared),
            ThrowsClause::Inferred | ThrowsClause::Open { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ThrowsChannel {
    clause: ThrowsClause,
    contributions: Vec<(ExprId, Ty)>,
}

#[derive(Debug, Clone)]
struct ThrowsContract {
    declared: Ty,
    /// The members of the clause written as uses of an alias with parameters.
    aliases: crate::lower::ThrowsAliases,
    contributions: Vec<(ExprId, Ty)>,
    at: ExprId,
}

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

#[derive(Default)]
struct ChainFrame {
    nullable: bool,
    /// The state after the first `?.` link's base ran, which is where the
    /// rest of the chain is skipped from when that base is null; set by the
    /// link, rejoined at the boundary ([`InferenceContext::rejoin_skipped`]).
    skip: Option<flow::SkipPoint>,
}

enum ConstructorMiss {
    Unresolved,
    TypeParameter,
    Reported,
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for InferenceResult<'_> {}

fn infer_callable_cycle_initial<'db>(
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

fn infer_let_body_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    InferenceResult::default()
}

fn infer_callable_settle<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    cycle: &salsa::Cycle<'_>,
    last: &InferenceResult<'db>,
    mut result: InferenceResult<'db>,
    _function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    result.throws = crate::callable::settle_throws(cycle, &last.throws, result.throws);
    result
}

/// A function body's inference: the crate's central query. Its inputs carry
/// no spans, so an edit that only moves the body leaves the result unchanged
/// and its readers do not rerun.
#[salsa::tracked(
    returns(ref),
    cycle_initial = infer_callable_cycle_initial,
    cycle_fn = infer_callable_settle
)]
fn infer_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::Function(function))
}

/// A top-level `let`'s inference. A read of a global whose type depends on
/// itself has no type ([`crate::globals::global_value_type`]), so a cycle
/// settles whatever it starts from.
#[salsa::tracked(returns(ref), cycle_initial = infer_let_body_cycle_initial)]
fn infer_let_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::Let(let_binding))
}

/// A function's parameter defaults, inferred as a body of their own. What
/// they throw is part of what the function throws.
#[salsa::tracked(
    returns(ref),
    cycle_initial = infer_callable_cycle_initial,
    cycle_fn = infer_callable_settle
)]
fn infer_parameter_defaults<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::ParameterDefaults(function))
}

/// A declaration's typed-tag arguments, inferred as a body of their own.
///
/// The unit argument makes salsa intern the key: a tracked function of one
/// argument needs a salsa struct, which `BodyOwnerId` is not.
#[salsa::tracked(returns(ref))]
fn infer_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    _unit: (),
) -> InferenceResult<'db> {
    // Most declarations have no tag argument to check, and need no inference
    // run.
    if tag_arg_checks(db, owner).is_empty() {
        return InferenceResult::empty(baml_type::Ty::Never);
    }
    infer_body_impl(db, owner)
}

/// Each matched tag argument of `owner`, with its `build_tag` parameter's
/// declared type. An owner that is not a declaration's tags has none.
fn tag_arg_checks<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db [(ExprId, baml_type::Ty)] {
    match owner {
        BodyOwnerId::ClassTags(class) => &crate::tags::checked_class_tags(db, class).arg_checks,
        BodyOwnerId::EnumTags(enm) => &crate::tags::checked_enum_tags(db, enm).arg_checks,
        BodyOwnerId::FunctionTags(function) => {
            &crate::tags::checked_function_tags(db, function).arg_checks
        }
        BodyOwnerId::Function(_) | BodyOwnerId::Let(_) | BodyOwnerId::ParameterDefaults(_) => &[],
    }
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
        BodyOwnerId::Let(_)
        | BodyOwnerId::ClassTags(_)
        | BodyOwnerId::EnumTags(_)
        | BodyOwnerId::FunctionTags(_) => None,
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
        BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) | BodyOwnerId::FunctionTags(_) => {
            infer_tags(db, owner, ())
        }
    }
}

pub type CheckedInferenceResult<'db> =
    InferenceResult<'db, baml_type::RuntimeTy<baml_type::DeclName>>;

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedInferenceResult<'_> {}

#[derive(Debug, Clone, PartialEq)]
pub enum UncheckedBody {
    ErrorDiagnostic,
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

pub fn checked_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> Result<&'db CheckedInferenceResult<'db>, &'db UncheckedBody> {
    checked_owner_body(db, owner, ()).as_ref()
}

/// The unit argument is for the reason [`infer_tags`] has one.
#[salsa::tracked(returns(ref))]
fn checked_owner_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    _unit: (),
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    let result = infer_body(db, owner);
    if result
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == crate::diagnostics::DiagnosticSeverity::Error)
    {
        return Err(UncheckedBody::ErrorDiagnostic);
    }
    if let Some((site, ty)) = result.first_error_site() {
        return Err(UncheckedBody::ErrorSentinel {
            site,
            ty: ty.clone(),
        });
    }
    Ok(result
        .clone()
        .try_map_types(baml_type::RuntimeTy::try_from)
        .unwrap_or_else(|_| unreachable!("no recorded type carries the error sentinel")))
}

fn infer_body_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> InferenceResult<'db> {
    let expr_body = baml_compiler2_hir::body::body(db, owner);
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
        lower = lower
            .with_frame(frame)
            .with_bounds(owner_declared_bounds(db, owner))
            .with_self_ty(body_self_ty(db, function))
            .with_impl_target(crate::lower::owner_impl_target(db, function));
    }
    let (return_ty, clause) = match owner {
        BodyOwnerId::Function(function) => (
            Some(crate::impls::interned_ty(
                &function_signature(db, function).ret,
            )),
            // The owner checks its throw sites against the WRITTEN clause (a
            // partial clause opens the contract), never the caller-facing
            // surface, which for a partial clause is derived FROM those sites.
            owner_throws_clause(db, function),
        ),
        BodyOwnerId::Let(binding) => (
            crate::lower::let_declared_type(db, binding)
                .as_ref()
                .map(crate::impls::interned_ty),
            ThrowsClause::Inferred,
        ),
        BodyOwnerId::ParameterDefaults(function) => (None, owner_throws_clause(db, function)),
        BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) | BodyOwnerId::FunctionTags(_) => {
            (None, ThrowsClause::Inferred)
        }
    };
    let mut ctx = InferenceContext::new(db, owner, lower, param_tys, return_ty, clause);
    // A parameter default runs in the callee, so what it throws the function
    // throws. Its own run has already judged it against the clause.
    if let BodyOwnerId::Function(function) = owner
        && let Some(root) = expr_body.and_then(|body| body.root_expr)
        && baml_compiler2_hir::signature::function_parameter_defaults(db, function)
            .params
            .iter()
            .any(Option::is_some)
    {
        let throws = Ty::from_plain(&infer_parameter_defaults(db, function).throws);
        ctx.throws_channels[0].contributions.push((root, throws));
    }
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
                    Some((default.expr(), ctx.param_tys.get(index).cloned()))
                })
                .collect()
        }
        BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) | BodyOwnerId::FunctionTags(_) => {
            tag_arg_checks(db, owner)
                .iter()
                .map(|(arg, expected)| (*arg, Some(crate::impls::interned_ty(expected))))
                .collect()
        }
    };
    if let Some(arena) = expr_body {
        ctx.infer_arena_roots(arena, roots);
    }
    ctx.finish(expr_body)
}

/// The clause that what `function`'s body and parameter defaults throw is
/// checked against.
fn owner_throws_clause<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> ThrowsClause {
    match crate::lower::declared_throws(db, function) {
        crate::lower::DeclaredThrows::Closed(declared) => {
            ThrowsClause::Closed(Ty::from_plain(declared))
        }
        crate::lower::DeclaredThrows::Partial { named } => ThrowsClause::Open {
            named: Ty::from_plain(named),
        },
        crate::lower::DeclaredThrows::Omitted => ThrowsClause::Inferred,
    }
}

/// What a written `Self` means in `function`'s body, when it is a concrete
/// type. A plain class method has none: its signature may write `Self`, its
/// body may not. In an `implements` block `Self` is the implementing type;
/// in an interface's default body it is the frame's own parameter.
fn body_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Option<baml_type::Ty> {
    use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
    if let Some(MethodOwner::Class(_)) = method_owner(db, function) {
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

    use crate::diagnostics::DiagnosticLocation;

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
    let at = body.root_expr.map_or_else(
        || {
            DiagnosticLocation::Span(
                baml_compiler2_hir::item_data::function_source_map(db, function).span,
            )
        },
        DiagnosticLocation::Expr,
    );
    Some(TirDiagnostic::error(
        at,
        TirTypeError::InvalidTrustMeBroBody {
            message: "`//baml:trust_me_bro` function body must be a single string or plain backtick literal containing inline MIR".to_string(),
        },
    ))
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

#[derive(Debug, Clone, PartialEq)]
struct UnitSite {
    at: crate::diagnostics::DiagnosticLocation,
    form: UnitSiteForm,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum UnitSiteForm {
    BlockWithoutTail {
        last_value: Option<(StmtId, ExprId)>,
    },
    IfWithoutElse,
    BareReturn,
}

enum UnitVerdict {
    Admitted,
    Unjudged,
    /// The context is not the unit type. It has ruled it out when `refused`,
    /// and may still solve to it otherwise: judged at finish.
    Unmet {
        expected: Ty,
        refused: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum UnitDemand {
    Expected(Ty),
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
    fn or(self, other: Diverges) -> Diverges {
        self.max(other)
    }

    fn and(self, other: Diverges) -> Diverges {
        self.min(other)
    }
}

#[derive(Debug, Clone)]
enum Expectation {
    None,
    HasType(Ty),
    /// The value is not observed: a statement expression, a loop or `defer`
    /// body. It constrains nothing, and nothing typed by a block-scoped
    /// `let type T = …` binding can leave a block through it.
    Discarded,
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

struct InferenceContext<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    facts: Facts<'db>,
    index: &'db FileSemanticIndex<'db>,
    owner_scope: Option<FileScopeId>,
    lambda_params: FxHashMap<FileScopeId, Vec<Ty>>,
    flow: flow::Flow,
    lower: LowerCtx<'db>,
    scoped_type_bindings: Vec<ScopedTypeBinding>,
    /// The body this run infers. A global that reads itself is recognized by
    /// it, instead of asking Salsa for the result being built.
    owner: BodyOwnerId<'db>,
    param_tys: Vec<Ty>,
    /// Every type annotation written in this body, pre-lowered to span-free
    /// `TypeRef`s.
    type_refs: Arc<BodyTypeRefs>,
    frames: nunny::Vec<frames::ControlFrame>,
    throws_channels: Vec<ThrowsChannel>,
    throws_contracts: Vec<ThrowsContract>,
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
    /// their holes.
    deferred_annotation_wf: Vec<DeferredAnnotationWf>,
    /// Per-body memoization of ground canonical forms. Inference-bearing types
    /// bypass it because their meaning changes as the table solves variables.
    canonical_cache: baml_type::normalize::InternedCanonicalCache,
    /// The union nodes [`Self::canonicalize_unions`] has rebuilt in this
    /// body, whose facts never change.
    canonical_unions: std::cell::RefCell<FxHashMap<ClosedTy, ClosedTy>>,
    /// The verdicts [`Self::cached_subtype`] has reached in this body.
    subtype_verdicts: std::cell::RefCell<FxHashMap<(ClosedTy, ClosedTy), bool>>,
    /// The constructs around the current point that hold reports quiet,
    /// innermost last; see [`Suppress`].
    suppressions: Vec<Suppress>,
    table: InferenceTable,
    journals: Journals<'db>,
    /// The expression whose check is currently relating types: obligations
    /// born inside a structural `sub` recursion report here.
    obligation_anchor: Option<ExprId>,
    /// One frame per enclosing `OptionalChain` (chains nest through
    /// arguments), owned by the chain boundary: the links inside it see the
    /// non-null type.
    chains: Vec<ChainFrame>,
    property_shorthand_values: FxHashMap<ExprId, baml_type::Name>,
    block_defer_writes: Vec<FxHashSet<BindingId>>,
    /// Per open `scope`, its block and the spawns that belong to it.
    open_scopes: Vec<(ExprId, Vec<ExprId>)>,
    loop_verdicts: flow::LoopVerdicts,
    body_root: Option<ExprId>,
    pending_truthy_conditions: Vec<crate::infer::truthy::PendingCondition>,
    unit_positions: FxHashMap<ExprId, (ExprId, UnitContext)>,
    spread_sites: FxHashMap<ExprId, SpreadContainer>,
    unjudged_units: FxHashMap<ExprId, Vec<UnitSite>>,
    owner_file: baml_base::SourceFile,
    result: WorkingResult<'db>,
}

impl<'db> InferenceContext<'db> {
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
        let owner_lends = match owner {
            BodyOwnerId::Function(func) => baml_compiler2_hir::item_data::function_data(db, func)
                .lends
                .as_ref()
                .map(crate::lower::lower_lends_clause),
            _ => None,
        };
        InferenceContext {
            db,
            facts: lower.facts(),
            index: baml_compiler2_hir::file_semantic_index(db, owner_file),
            owner_scope,
            lambda_params: FxHashMap::default(),
            flow: FxHashMap::default(),
            lower,
            scoped_type_bindings: Vec::new(),
            owner,
            param_tys,
            type_refs: baml_compiler2_hir::body_type_refs::body_type_refs(db, owner),
            frames: nunny::Vec::of(frames::ControlFrame::owner(
                return_ty,
                owner_lends,
                owner_scope,
            )),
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
            canonical_unions: std::cell::RefCell::default(),
            subtype_verdicts: std::cell::RefCell::default(),
            suppressions: Vec::new(),
            table: InferenceTable::new(),
            journals: Journals::default(),
            obligation_anchor: None,
            chains: Vec::new(),
            property_shorthand_values: FxHashMap::default(),
            block_defer_writes: Vec::new(),
            open_scopes: Vec::new(),
            loop_verdicts: flow::LoopVerdicts::default(),
            body_root: None,
            pending_truthy_conditions: Vec::new(),
            unit_positions: FxHashMap::default(),
            spread_sites: FxHashMap::default(),
            unjudged_units: FxHashMap::default(),
            owner_file,
            result: WorkingResult::default(),
        }
    }

    fn metadata_key(&self, expr: ExprId) -> Option<ExprMetadataKey> {
        let scope = self.current_scope()?;
        let metadata_scope = if Some(scope) == self.owner_scope {
            match self.owner {
                BodyOwnerId::ParameterDefaults(_) => ExprMetadataScope::ParameterDefault(scope),
                BodyOwnerId::ClassTags(_)
                | BodyOwnerId::EnumTags(_)
                | BodyOwnerId::FunctionTags(_) => ExprMetadataScope::TagArg(scope),
                BodyOwnerId::Function(_) | BodyOwnerId::Let(_) => ExprMetadataScope::Body(scope),
            }
        } else {
            ExprMetadataScope::Body(scope)
        };
        Some(ExprMetadataKey::new(metadata_scope, expr))
    }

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

    fn global_initializer(&self) -> Option<baml_type::Name> {
        let BodyOwnerId::Let(binding) = self.owner else {
            return None;
        };
        let data = baml_compiler2_hir::item_data::let_data(self.db, binding);
        (data.origin == baml_compiler2_ast::LetOrigin::Source).then(|| data.name.clone())
    }

    fn suppressed(&self, what: Suppress) -> bool {
        self.suppressions.contains(&what)
    }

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
        let roots_are_tag_args = self.owner.is_tags();
        self.register_property_shorthands(arena);
        for (root, expected) in roots {
            let expected = expected.filter(|ty| !ty.has_error());
            // A default runs only when its argument is omitted: what it does
            // to the flow is not known to have happened in the next.
            let skip = self.skip_point();
            self.check_against(arena, root, expected.as_ref());
            // No binding is narrowed where the first root starts, so there is
            // no refinement a write in this one could end.
            self.rejoin_skipped(skip, &FxHashSet::default());
            if roots_are_tag_args
                && !crate::tags::is_const_tag_expr(self.db, arena, root, &self.result, |ty| {
                    ty.has_error()
                })
            {
                self.report_error(root, TirTypeError::TagArgNotConstant);
            }
        }
        self.check_tag_values(arena);
        self.backfill_untyped_patterns(arena);
    }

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

/// Every unsolved inference var occurring in `ty`.
fn collect_infer_vars(ty: &Ty, out: &mut Vec<baml_type::interned::InferVar>) {
    if !ty.has_infer() {
        return;
    }
    if let InferTy::InferVar { var, .. } = ty.kind() {
        out.push(*var);
    }
    baml_type::interned::for_each_child(ty.kind(), |child| collect_infer_vars(child, out));
}

fn function_param_pairs(
    actual: &[baml_type::interned::InferFunctionParamTy],
    expected: &[baml_type::interned::InferFunctionParamTy],
) -> Option<Vec<(Ty, Ty, baml_type::ParamOwnership)>> {
    use baml_type::FunctionParamMode;
    let actual_required: Vec<_> = actual
        .iter()
        .filter(|param| param.mode == FunctionParamMode::Required)
        .collect();
    let expected_required: Vec<_> = expected
        .iter()
        .filter(|param| param.mode == FunctionParamMode::Required)
        .collect();
    if actual_required.len() != expected_required.len() {
        return None;
    }
    let mut pairs: Vec<(Ty, Ty, baml_type::ParamOwnership)> =
        Vec::with_capacity(expected_required.len());
    for (expected_param, actual_param) in expected_required.into_iter().zip(actual_required) {
        if actual_param.ownership != expected_param.ownership {
            return None;
        }
        pairs.push((
            expected_param.ty.clone(),
            actual_param.ty.clone(),
            expected_param.ownership,
        ));
    }
    for expected_param in expected
        .iter()
        .filter(|param| param.mode == FunctionParamMode::Optional)
    {
        expected_param.name.as_ref()?;
        let actual_param = actual.iter().find(|param| {
            param.mode == FunctionParamMode::Optional && param.name == expected_param.name
        })?;
        if actual_param.ownership != expected_param.ownership {
            return None;
        }
        pairs.push((
            expected_param.ty.clone(),
            actual_param.ty.clone(),
            expected_param.ownership,
        ));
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
            ..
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

fn mentions_scoped_param(ty: &baml_type::Ty) -> bool {
    baml_type::contains_ty_where(
        ty,
        &|candidate| matches!(candidate, baml_type::Ty::TypeVar(param) if param.is_scoped()),
    )
}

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
            kind,
            params,
            ret,
            lends,
            throws,
        } => {
            // `mut` parameters and `lends mut` returns are invariant, so a
            // scoped parameter in either position cannot be relaxed with
            // covariant/contravariant substitution — collapse the whole
            // function type to the direction's bound.
            let invariant_mention = params.iter().any(|param| {
                param.ownership == baml_type::ParamOwnership::Mut
                    && mentions_scoped_param(&param.ty)
            }) || (lends.as_ref().is_some_and(|l| l.ret_mut)
                && mentions_scoped_param(ret));
            if invariant_mention {
                return variance.bound();
            }
            Plain::Function {
                kind: *kind,
                params: params
                    .iter()
                    .map(|param| baml_type::FunctionParamTy {
                        name: param.name.clone(),
                        ty: nearest_scoped_relaxation(&param.ty, variance.flip()),
                        mode: param.mode,
                        ownership: param.ownership,
                    })
                    .collect(),
                ret: Box::new(nearest_scoped_relaxation(ret, variance)),
                lends: lends.clone(),
                throws: Box::new(nearest_scoped_relaxation(throws, variance)),
            }
        }
        _ => variance.bound(),
    }
}

/// The closest type a `throws` clause outside the block of a `let type T = …`
/// may name for a thrown `ty` that mentions `T`. It is never applied for the
/// author - they write it.
pub fn scoped_type_relaxation(ty: &baml_type::Ty) -> baml_type::Ty {
    nearest_scoped_relaxation(ty, RelaxationVariance::Covariant)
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

fn bind_receiver(fn_ty: Ty) -> Ty {
    let InferTy::Function {
        kind,
        params,
        ret,
        lends,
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
        kind: *kind,
        params: params[1..].to_vec().into_boxed_slice(),
        ret: ret.clone(),
        lends: lends.clone(),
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
    vp.source_text(&rendered_plain(&ty))
}

fn value_tail(body: &ExprBody, mut expr: ExprId) -> ExprId {
    while let Expr::Block {
        tail_expr: Some(tail),
        ..
    }
    | Expr::Scope { body: tail, .. } = &body.exprs[expr]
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

fn dotted(segments: &[Name]) -> Name {
    let segments: Vec<&str> = segments.iter().map(Name::as_str).collect();
    Name::new(segments.join("."))
}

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
    fn catch_arm_hole_interface_keeps_missing_associated_type_binding_diagnostic() {
        let source = "\
interface I<T> { type Item }
function fail() -> int throws string { throw \"boom\" }
function check_fn() -> int {
    fail() catch (e) {
        _: I<_> => 1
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
    fn hole_carrying_interface_preserves_default_associated_type_holes() {
        let preamble = "\
interface I<T> { type Item = T }
";
        let ok_src = format!(
            "{preamble}\
function ok_fn(v: I<int, Item = int>) -> int {{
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

#[cfg(test)]
mod ownership_frontend_tests {
    use super::*;
    use crate::diagnostics::TirTypeError;

    #[salsa::db]
    #[derive(Clone)]
    struct OwnershipTestDb {
        storage: salsa::Storage<Self>,
        roots: Option<baml_base::SourceRootTable>,
        lang: Option<baml_compiler2_hir::inputs::LangRootsInput>,
    }

    #[salsa::db]
    impl salsa::Database for OwnershipTestDb {}

    #[salsa::db]
    impl baml_compiler2_hir::Db for OwnershipTestDb {
        fn source_roots(&self) -> baml_base::SourceRootTable {
            self.roots.expect("roots set")
        }

        fn lang_roots_input(&self) -> Option<baml_compiler2_hir::inputs::LangRootsInput> {
            self.lang
        }
    }

    fn make_ownership_db(source: &str) -> (OwnershipTestDb, baml_base::SourceRoot) {
        use salsa::Setter as _;

        let mut db = OwnershipTestDb {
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
        let baml_core = baml_base::SourceFile::new(
            &db,
            "\
interface Drop {
    function drop(last self) -> void throws never;
}
interface Clone {
    function clone(self) -> Self throws never;
}
implement Clone for int {
    function clone(self) -> Self throws never { self }
}
implement Clone for string {
    function clone(self) -> Self throws never { self }
}
implement Clone for bool {
    function clone(self) -> Self throws never { self }
}
implement<T extends Clone> Clone for T[] {
    function clone(self) -> Self throws never { self }
}
"
            .to_string(),
            baml_base::SourcePath::new("core.baml").unwrap(),
            baml_base::FileId::new(0),
            baml_root,
        );
        let baml_future = baml_base::SourceFile::new(
            &db,
            "class Future<T, E> {}\n".to_string(),
            baml_base::SourcePath::new("future/future.baml").unwrap(),
            baml_base::FileId::new(1),
            baml_root,
        );
        let baml_spawn = baml_base::SourceFile::new(
            &db,
            "\
class Plan<T, E> {}
interface Modifier<T, E> {
    type Output = T;
    type Error = E;
    type ApplyError = never;
    function apply(self, own plan: Plan<T, E>) -> Plan<Self.Output, Self.Error>
        throws Self.ApplyError;
}
class Root {
    function new() -> Root throws never {
        Root {}
    }
}
implement<T, E> Modifier<T, E> for Root {
    function apply(self, own plan: Plan<T, E>) -> Plan<T, E> throws never {
        own plan
    }
}
class CancelToken {
    function new() -> CancelToken throws never {
        CancelToken {}
    }
}
implement<T, E> Modifier<T, E> for CancelToken {
    function apply(self, own plan: Plan<T, E>) -> Plan<T, E> throws never {
        own plan
    }
}
"
            .to_string(),
            baml_base::SourcePath::new("spawn/spawn.baml").unwrap(),
            baml_base::FileId::new(4),
            baml_root,
        );
        baml_root
            .set_files(&mut db)
            .to(vec![baml_core, baml_future, baml_spawn]);

        let reflect_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Stdlib,
            Some(Name::new("reflect")),
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("baml"),
                root: baml_root,
            }],
        );
        let reflect_file = baml_base::SourceFile::new(
            &db,
            "\
enum BindingLevel {
    Value,
    Local,
}
class BindingLifetime {
    level: BindingLevel,
    depends_on: string[],
    reason: string?,
}
interface AnyFunction {
    type Returns = unknown;
    type Throws = unknown;
}
interface SharedFunction {
    type Returns = unknown;
    type Throws = unknown;
}
interface MutFunction {
    type Returns = unknown;
    type Throws = unknown;
}
interface OnceFunction {
    type Returns = unknown;
    type Throws = unknown;
}
class InvalidArgumentError {
    message: string,
}
"
            .to_string(),
            baml_base::SourcePath::new("reflect.baml").unwrap(),
            baml_base::FileId::new(2),
            reflect_root,
        );
        reflect_root.set_files(&mut db).to(vec![reflect_file]);

        let user_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            vec![
                baml_base::Dependency {
                    name: Name::new("baml"),
                    root: baml_root,
                },
                baml_base::Dependency {
                    name: Name::new("reflect"),
                    root: reflect_root,
                },
            ],
        );
        let user_file = baml_base::SourceFile::new(
            &db,
            source.to_string(),
            baml_base::SourcePath::new("main.baml").unwrap(),
            baml_base::FileId::new(3),
            user_root,
        );
        user_root.set_files(&mut db).to(vec![user_file]);

        db.roots = Some(baml_base::SourceRootTable::new(
            &db,
            vec![baml_root, reflect_root, user_root],
        ));
        let lang_roots = baml_base::LangRoots::default()
            .with(baml_base::LangPackage::Baml, baml_root)
            .with(baml_base::LangPackage::Reflect, reflect_root);
        db.lang = Some(baml_compiler2_hir::inputs::LangRootsInput::new(
            &db, lang_roots,
        ));
        (db, user_root)
    }

    fn all_function_errors(
        db: &OwnershipTestDb,
        root: baml_base::SourceRoot,
        fn_name: &str,
    ) -> Vec<TirTypeError> {
        let func = crate::lower::test_find_function(db, root, fn_name);
        let mut errors: Vec<TirTypeError> = crate::lower::signature_lowering_diagnostics(db, func)
            .iter()
            .map(|(_, err)| err.clone())
            .collect();
        errors.extend(
            infer_body(db, BodyOwnerId::Function(func))
                .diagnostics
                .iter()
                .map(|d| d.error.clone()),
        );
        errors
    }

    fn all_impl_errors(db: &OwnershipTestDb, root: baml_base::SourceRoot) -> Vec<TirTypeError> {
        let mut errors = Vec::new();
        for &file in root.files(db) {
            for &imp in baml_compiler2_hir::item_data::file_impls(db, file) {
                let structural = match crate::interfaces::impl_data(db, imp).as_ref() {
                    Ok(data) => &data.diagnostics,
                    Err(diagnostics) => diagnostics,
                };
                let signatures = crate::interfaces::validate_impl_signatures(db, imp);
                for (err, _) in structural.iter().chain(signatures) {
                    errors.push(err.clone());
                }
            }
        }
        errors
    }

    #[test]
    fn auto_derive_clone_valid_and_clone_call_resolves() {
        let source = "\
class Address {
    city: string,
    implements baml.Clone {}
}
class Home {
    addr: Address,
    rooms: int,
    implements baml.Clone {}
}
function dup(h: Home) -> Home {
    own copy: Home = h.clone();
    copy
}
function match_clone(v: Home | int) -> Home | int {
    match (v) {
        borrow c: baml.Clone => {
            own kept = c.clone();
            v
        }
    }
}
";
        let (db, root) = make_ownership_db(source);
        let impl_errs = all_impl_errors(&db, root);
        assert!(
            impl_errs.is_empty(),
            "expected no impl errors, got {impl_errs:?}"
        );
        let dup_errs = all_function_errors(&db, root, "dup");
        assert!(
            dup_errs.is_empty(),
            "expected no errors in dup, got {dup_errs:?}"
        );
        let match_errs = all_function_errors(&db, root, "match_clone");
        assert!(
            match_errs.is_empty(),
            "expected no errors in match_clone, got {match_errs:?}"
        );
    }

    #[test]
    fn auto_derive_clone_rejected_on_drop_class_and_non_clone_field() {
        let source = "\
class RawHandle {
    id: int,
}
class HasDrop {
    id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
    implements baml.Clone {}
}
class HasNonCloneField {
    handle: RawHandle,
    implements baml.Clone {}
}
";
        let (db, root) = make_ownership_db(source);
        let impl_errs = all_impl_errors(&db, root);
        let auto_clone_count = impl_errs
            .iter()
            .filter(|e| matches!(e, TirTypeError::InvalidAutoClone { .. }))
            .count();
        assert_eq!(
            auto_clone_count, 2,
            "expected 2 InvalidAutoClone diagnostics (HasDrop and HasNonCloneField), got {impl_errs:?}"
        );
    }

    #[test]
    fn enum_and_tuple_clone_valid_and_non_clone_tuple_rejected() {
        let source = "\
enum Color {
    Red,
    Green,
    Blue,
}
class Box1 {
    c: Color,
    implements baml.Clone {}
}
class Box2 {
    pair: (int, string),
    mut nested: (int[], Color),
    implements baml.Clone {}
}
class Ticket {
    id: int,
}
class BadBox {
    bad: (Ticket, int),
    implements baml.Clone {}
}
function clone_generic<T extends baml.Clone>(x: T) -> T throws never {
    x.clone()
}
function valid_clones(c: Color, pair: (int, string), nested: (int[], Color)) -> (Color, (int, string), (int[], Color)) throws never {
    own c1: Color = c.clone();
    own c2: Color = Color.Red.clone();
    own c3: Color = clone_generic(c);
    own c4: Color = clone_generic(Color.Green);
    own p1: (int, string) = pair.clone();
    own p2: (int, string) = (1, \"hi\").clone();
    own p3: (int, string) = clone_generic(pair);
    own n1: (int[], Color) = nested.clone();
    own n2: (int[], Color) = ([1, 2], Color.Blue).clone();
    own n3: (int[], Color) = clone_generic(nested);
    own b1: Box1 = (Box1 { c: c1 }).clone();
    own b2: Box2 = (Box2 { pair: p1, nested: n1 }).clone();
    (b1.c, b2.pair, b2.nested)
}
function bad_tuple_generic(t: Ticket) -> (Ticket, int) throws never {
    clone_generic((t, 1))
}
function bad_tuple_method(p: (Ticket, int)) -> (Ticket, int) throws never {
    p.clone()
}
function bad_unbounded_tuple<T>(p: (T, Color)) -> (T, Color) throws never {
    p.clone()
}
";
        let (db, root) = make_ownership_db(source);
        let impl_errs = all_impl_errors(&db, root);
        let auto_clone_errs: Vec<_> = impl_errs
            .iter()
            .filter(|e| matches!(e, TirTypeError::InvalidAutoClone { .. }))
            .collect();
        assert_eq!(
            auto_clone_errs.len(),
            1,
            "expected exactly 1 InvalidAutoClone diagnostic (for BadBox only, not Box1/Box2), got {impl_errs:?}"
        );
        let valid_errs = all_function_errors(&db, root, "valid_clones");
        assert!(
            valid_errs.is_empty(),
            "expected no errors in valid_clones, got {valid_errs:?}"
        );
        let bad_gen_errs = all_function_errors(&db, root, "bad_tuple_generic");
        assert!(
            !bad_gen_errs.is_empty(),
            "expected error for clone_generic((Ticket, int))"
        );
        let bad_method_errs = all_function_errors(&db, root, "bad_tuple_method");
        assert!(
            !bad_method_errs.is_empty(),
            "expected error for (Ticket, int).clone()"
        );
        let bad_unbounded_errs = all_function_errors(&db, root, "bad_unbounded_tuple");
        assert!(
            !bad_unbounded_errs.is_empty(),
            "expected error for (T, Color).clone() when T has no Clone bound"
        );
    }

    #[test]
    fn drop_with_last_self_and_explicit_drop_call_vs_invalid_last() {
        let source = "\
class Log {
    id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}
function close_log(own log: Log) -> void throws never {
    log.drop();
}
function bad_last_param(last x: int) -> void throws never {}
function bad_last_fn_type(f: (last int) -> void) -> void throws never {}
function bad_last_lambda() -> void throws never {
    own f = (last x: int) -> { x };
}
";
        let (db, root) = make_ownership_db(source);
        let impl_errs = all_impl_errors(&db, root);
        assert!(
            impl_errs.is_empty(),
            "expected valid Drop impl, got {impl_errs:?}"
        );

        let close_errs = all_function_errors(&db, root, "close_log");
        assert!(
            close_errs.is_empty(),
            "expected explicit `log.drop()` to be allowed, got {close_errs:?}"
        );

        for name in ["bad_last_param", "bad_last_fn_type", "bad_last_lambda"] {
            let errs = all_function_errors(&db, root, name);
            assert!(
                errs.iter()
                    .any(|e| matches!(e, TirTypeError::InvalidLastModifier)),
                "expected InvalidLastModifier in `{name}`, got {errs:?}"
            );
        }
    }

    #[test]
    fn binding_lifetime_types_to_reflect_binding_lifetime() {
        let source = "\
function inspect(x: string) -> reflect.BindingLifetime throws never {
    binding_lifetime x
}
";
        let (db, root) = make_ownership_db(source);
        let errs = all_function_errors(&db, root, "inspect");
        assert!(errs.is_empty(), "expected no errors, got {errs:?}");
    }

    #[test]
    fn any_function_call_rejected_vs_kinded_function_interfaces_and_exhaustive_match() {
        let source = "\
function call_any(f: reflect.AnyFunction) -> unknown {
    f()
}
function call_shared(f: reflect.SharedFunction<Returns = int, Throws = never>) -> int throws reflect.InvalidArgumentError {
    f()
}
function call_mut(mut f: reflect.MutFunction<Returns = string, Throws = never>) -> string throws reflect.InvalidArgumentError {
    f()
}
function call_once(own f: reflect.OnceFunction<Returns = bool, Throws = never>) -> bool throws reflect.InvalidArgumentError {
    f()
}
function classify(f: reflect.AnyFunction) -> int throws never {
    match (f) {
        reflect.SharedFunction => 1
        reflect.MutFunction => 2
        reflect.OnceFunction => 3
    }
}
function classify_bound(f: reflect.AnyFunction) -> int throws never {
    match (f) {
        borrow _s: reflect.SharedFunction => 1
        borrow mut _m: reflect.MutFunction => 2
        own _o: reflect.OnceFunction => 3
    }
}
";
        let (db, root) = make_ownership_db(source);

        let any_errs = all_function_errors(&db, root, "call_any");
        assert!(
            any_errs
                .iter()
                .any(|e| matches!(e, TirTypeError::CallAnyFunctionDirectly)),
            "expected CallAnyFunctionDirectly, got {any_errs:?}"
        );

        for name in [
            "call_shared",
            "call_mut",
            "call_once",
            "classify",
            "classify_bound",
        ] {
            let errs = all_function_errors(&db, root, name);
            assert!(
                errs.is_empty(),
                "expected no errors in `{name}`, got {errs:?}"
            );
        }
    }

    #[test]
    fn global_spawn_types_to_void() {
        let source = "\
function launch(flag: bool) -> void throws never {
    own _: null = global_spawn {
        if (flag) { throw \"err\"; }
        42
    };
}
function bad_await_global_spawn() -> int throws never {
    await global_spawn { 42 }
}
";
        let (db, root) = make_ownership_db(source);
        let errs = all_function_errors(&db, root, "launch");
        assert!(
            errs.is_empty(),
            "expected no errors in launch (void return, throws isolated), got {errs:?}"
        );
        let await_errs = all_function_errors(&db, root, "bad_await_global_spawn");
        assert!(
            !await_errs.is_empty(),
            "expected type error awaiting fire-and-forget global_spawn"
        );
    }

    #[test]
    fn match_own_in_closure_infers_once_kind() {
        let source = "\
function takes_once(f: once () -> int) -> int throws never {
    f()
}
function takes_shared(f: () -> int) -> int throws never {
    f()
}
function test_match_own() -> int throws never {
    own xs = [1, 2];
    own ys = [3, 4];
    own a = takes_once(() -> |own xs| {
        match (own xs) {
            _ => 1
        }
    });
    own _ = takes_shared(() -> |own ys| {
        match (own ys) {
            _ => 2
        }
    });
    a
}
";
        let (db, root) = make_ownership_db(source);
        let errs = all_function_errors(&db, root, "test_match_own");
        assert!(
            errs.len() == 1,
            "expected exactly 1 error (Once closure passed to Shared parameter), got {errs:?}"
        );
    }

    #[test]
    fn lend_typing_and_without_lends_clause() {
        let source = "\
class Boxed {
    x: int,
}
function read_field(b: Boxed) -> int | string lends { b } throws never {
    lend b.x;
}
function mut_field(mut b: Boxed) -> int lends mut { mut b } throws never {
    lend b.x;
}
function bad_mut_widen(mut b: Boxed) -> int | string lends mut { mut b } throws never {
    lend b.x;
}
function bad_lend_no_clause(b: Boxed) -> int throws never {
    lend b.x;
}
";
        let (db, root) = make_ownership_db(source);

        for ok_name in ["read_field", "mut_field"] {
            let errs = all_function_errors(&db, root, ok_name);
            assert!(
                errs.is_empty(),
                "expected no errors in `{ok_name}`, got {errs:?}"
            );
        }

        let widen_errs = all_function_errors(&db, root, "bad_mut_widen");
        assert!(
            widen_errs
                .iter()
                .any(|e| matches!(e, TirTypeError::MutBorrowTypeMismatch { .. })),
            "expected MutBorrowTypeMismatch in bad_mut_widen, got {widen_errs:?}"
        );

        let no_clause_errs = all_function_errors(&db, root, "bad_lend_no_clause");
        assert!(
            no_clause_errs
                .iter()
                .any(|e| matches!(e, TirTypeError::LendWithoutLendsClause)),
            "expected LendWithoutLendsClause in bad_lend_no_clause, got {no_clause_errs:?}"
        );
    }

    #[test]
    fn lambda_closure_kind_and_mut_param_invariance_vs_rvalue_adaptation() {
        let source = "\
class Bag {
    count: int,
}
function read_bag(b: Bag) -> int throws never { b.count }
function consume_bag(own b: Bag) -> void throws never {}
function take_shared(f: () -> int throws never) -> int throws never { f() }
function take_mut(mut f: mut () -> void throws never) -> void throws never { f() }
function take_once(own f: once () -> void throws never) -> void throws never { f() }
function push_union(mut xs: (int | string)[]) -> void throws never {}

function check_kinds(own b1: Bag, own b2: Bag) -> int throws never {
    own shared_fn = () -> |own b1| { read_bag(b1) };
    let r = take_shared(shared_fn);

    own n = 0;
    own mut_fn = () -> |mut n| { n = 1; };
    take_mut(mut mut_fn);

    take_mut(() -> {});

    own once_fn = () -> |own b2| { consume_bag(own b2); };
    take_once(own once_fn);

    r
}

function bad_once_as_shared(own b: Bag) -> void throws never {
    own once_fn = () -> |own b| { consume_bag(own b); };
    let f: () -> void throws never = once_fn;
}

function bad_mut_place_widen(mut nums: int[]) -> void throws never {
    push_union(mut nums);
}

function bad_mut_place_closure_widen() -> void throws never {
    own show = () -> {};
    take_mut(mut show);
}
";
        let (db, root) = make_ownership_db(source);

        let ok_errs = all_function_errors(&db, root, "check_kinds");
        assert!(
            ok_errs.is_empty(),
            "expected no errors in check_kinds, got {ok_errs:?}"
        );

        let once_errs = all_function_errors(&db, root, "bad_once_as_shared");
        assert!(
            !once_errs.is_empty(),
            "expected type mismatch passing Once closure as Shared, got none"
        );

        let widen_errs = all_function_errors(&db, root, "bad_mut_place_widen");
        assert!(
            widen_errs
                .iter()
                .any(|e| matches!(e, TirTypeError::MutBorrowTypeMismatch { .. })),
            "expected MutBorrowTypeMismatch passing `mut int[]` to `mut (int | string)[]`, got {widen_errs:?}"
        );

        let closure_widen_errs = all_function_errors(&db, root, "bad_mut_place_closure_widen");
        assert!(
            closure_widen_errs
                .iter()
                .any(|e| matches!(e, TirTypeError::MutBorrowTypeMismatch { .. })),
            "expected MutBorrowTypeMismatch passing `mut show` (Shared) to `mut () -> void` (Mut), got {closure_widen_errs:?}"
        );
    }

    #[test]
    fn non_escaping_once_callback_mut_param_inference_and_throws_polymorphism() {
        let source = "\
class ErrA {}
class ErrB {}
class Item {
    id: int,
}
class Cart {
    mut count: int,
    mut last_id: int,
}
class FakeMutex<T> {
    mut inner: T,
    function with<R, E>(mut self, f: once (mut T) -> R throws E) -> R throws E {
        f(mut self.inner)
    }
}
function consume_item(own item: Item) -> int throws never {
    item.id
}
function combine(a: int, b: int, c: int) -> int throws never {
    a
}

function unannotated_mut_param(mut sold: FakeMutex<int>) -> int throws never {
    sold.with((count) -> {
        count = 1;
        count
    })
}

function explicit_mut_param(mut sold: FakeMutex<int>) -> int throws never {
    sold.with((mut count) -> {
        count = 1;
        count
    })
}

function shared_mut_once_lambdas_to_bare_once(
    mut sold: FakeMutex<int>,
    mut cart_m: FakeMutex<Cart>,
    own item: Item,
) -> int throws never {
    // Shared lambda
    own a = sold.with((count) -> { count });
    // Mut lambda (captures `mut total`)
    own total = 0;
    own b = sold.with((count) -> |mut total| {
        count = 1;
        total = count;
        total
    });
    // Inline borrowing Once lambda (captures `own item` and `mut moved`)
    own moved = false;
    own c = cart_m.with((mut cart) -> |own item, mut moved| {
        cart.last_id = consume_item(own item);
        cart.count = 1;
        moved = true;
        cart.count
    });
    combine(a, b, c)
}

function throws_concrete(mut sold: FakeMutex<int>, flag: bool) -> int throws ErrA {
    sold.with((count) -> {
        if (flag) { throw ErrA {}; }
        count = 1;
        count
    })
}

function throws_union(mut sold: FakeMutex<int>, mode: int) -> int throws ErrA | ErrB {
    sold.with((count) -> {
        if (mode == 1) { throw ErrA {}; }
        if (mode == 2) { throw ErrB {}; }
        count
    })
}

function throws_generic<E>(
    mut sold: FakeMutex<int>,
    cb: once (mut int) -> int throws E,
) -> int throws E {
    sold.with(cb)
}

function bad_explicit_own_param(mut sold: FakeMutex<int>) -> int throws never {
    sold.with((own count) -> { count })
}

function bad_explicit_typed_look_param(mut sold: FakeMutex<int>) -> int throws never {
    sold.with((count: int) -> { count })
}
";
        let (db, root) = make_ownership_db(source);

        for ok_fn in [
            "unannotated_mut_param",
            "explicit_mut_param",
            "shared_mut_once_lambdas_to_bare_once",
            "throws_concrete",
            "throws_union",
            "throws_generic",
        ] {
            let errs = all_function_errors(&db, root, ok_fn);
            assert!(
                errs.is_empty(),
                "expected no errors in `{ok_fn}`, got {errs:?}"
            );
        }

        // Verify `InferenceResult::type_of_expr` stores `ParamOwnership::Mut` on the
        // unannotated lambda's `Ty::Function` so borrowck can read it directly.
        let func = crate::lower::test_find_function(&db, root, "unannotated_mut_param");
        let inf = infer_body(&db, BodyOwnerId::Function(func));
        let lambda_fn_ty = inf
            .type_of_expr
            .values()
            .find(|ty| matches!(ty, baml_type::Ty::Function { params, .. } if params.len() == 1 && params[0].name.as_deref() == Some("count")))
            .expect("lambda Ty::Function recorded in type_of_expr");
        match lambda_fn_ty {
            baml_type::Ty::Function { params, .. } => {
                assert_eq!(
                    params[0].ownership,
                    baml_type::ParamOwnership::Mut,
                    "unannotated lambda parameter should inherit ParamOwnership::Mut"
                );
            }
            other => panic!("expected Ty::Function, got {other:?}"),
        }

        for bad_fn in ["bad_explicit_own_param", "bad_explicit_typed_look_param"] {
            let errs = all_function_errors(&db, root, bad_fn);
            assert!(
                !errs.is_empty(),
                "expected type error in `{bad_fn}`, got none"
            );
        }
    }

    #[test]
    fn mounted_package_preserves_field_is_mut_and_auto_derive_clone() {
        use salsa::Setter as _;

        let lib_source = "\
interface Named {
    id: int,
    mut label: string,
}
class Entry {
    id: int,
    mut count: int,
    implements baml.Clone {}
}
";
        let (export_db, export_root) = make_ownership_db(lib_source);

        // Source-lane check via `layout::resolve_any_class_fields` & `resolve_any_interface_fields`.
        let entry_head = baml_type::DeclName::in_root(export_root, Vec::new(), Name::new("Entry"));
        let source_fields = crate::layout::resolve_any_class_fields(&export_db, &entry_head)
            .expect("source Entry fields");
        assert_eq!(
            source_fields,
            vec![
                (Name::new("id"), false, baml_type::Ty::Int),
                (Name::new("count"), true, baml_type::Ty::Int),
            ]
        );
        let named_head = baml_type::DeclName::in_root(export_root, Vec::new(), Name::new("Named"));
        let source_iface_fields =
            crate::layout::resolve_any_interface_fields(&export_db, &named_head)
                .expect("source Named fields");
        assert_eq!(
            source_iface_fields,
            vec![
                (Name::new("id"), false, baml_type::Ty::Int),
                (Name::new("label"), true, baml_type::Ty::String),
            ]
        );

        // Export to BcuMeta wire bytes.
        let lib_bytes = crate::package_interface::export_interface(&export_db, export_root)
            .encode_artifact()
            .expect("encode lib interface");

        // Mount into a fresh database with the same `baml` stdlib and verify
        // `import_interface` succeeds (no MissingImplMethod for auto-derived Clone!)
        // and external-lane `resolve_any_class_fields` / `resolve_any_interface_fields`
        // preserve `is_mut`.
        let (mut db, user_root) = make_ownership_db("function dummy() -> int { 0 }\n");
        let baml_root = baml_compiler2_hir::package::lang_roots(&db)
            .get(baml_base::LangPackage::Baml)
            .expect("baml root");
        let mounted_lib = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Dependency,
            Some(Name::new("lib")),
            Vec::new(),
            Some(lib_bytes),
            vec![baml_base::Dependency {
                name: Name::new("baml"),
                root: baml_root,
            }],
        );
        let mut all_roots = db.roots.unwrap().roots(&db).clone();
        all_roots.push(mounted_lib);
        db.roots = Some(baml_base::SourceRootTable::new(&db, all_roots));
        let mut user_deps = user_root.dependencies(&db).clone();
        user_deps.push(baml_base::Dependency {
            name: Name::new("lib"),
            root: mounted_lib,
        });
        user_root.set_dependencies(&mut db).to(user_deps);

        // Trigger full import + conformance validation of the mounted package.
        let iface = crate::package_interface::package_interface(&db, mounted_lib);
        assert_eq!(iface.impls.len(), 1, "expected 1 exported Clone impl");
        assert_eq!(
            iface.impls[0].methods.len(),
            1,
            "auto-derived Clone impl must export synthesized `clone` method"
        );
        assert_eq!(
            iface.impls[0].methods[0].name.as_str(),
            baml_words::CLONE_METHOD
        );
        assert_eq!(
            iface.impls[0].methods[0].origin,
            baml_bcu::mir::FunctionOrigin::AutoDerive
        );

        let mounted_entry =
            baml_type::DeclName::in_root(mounted_lib, Vec::new(), Name::new("Entry"));
        let mounted_fields = crate::layout::resolve_any_class_fields(&db, &mounted_entry)
            .expect("mounted Entry fields");
        assert_eq!(
            mounted_fields,
            vec![
                (Name::new("id"), false, baml_type::Ty::Int),
                (Name::new("count"), true, baml_type::Ty::Int),
            ]
        );
        let mounted_named =
            baml_type::DeclName::in_root(mounted_lib, Vec::new(), Name::new("Named"));
        let mounted_iface_fields = crate::layout::resolve_any_interface_fields(&db, &mounted_named)
            .expect("mounted Named fields");
        assert_eq!(
            mounted_iface_fields,
            vec![
                (Name::new("id"), false, baml_type::Ty::Int),
                (Name::new("label"), true, baml_type::Ty::String),
            ]
        );
    }

    #[test]
    fn frontend_ownership_bug_fixes() {
        let source = "\
class Bag { count: int }
class Holder { inner: Bag }
class Sinker {
    function take(self, label: string, own b: Bag) -> int throws never { b.count }
}
class DropBag {
    count: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}
class Wrapper<T> { value: T }
implement<T extends baml.Clone> baml.Clone for Wrapper<T> {}

function mutate_union(mut v: int | string) -> void throws never { v = \"s\"; }
function mutate_int(mut n: int) -> void throws never { n = 1; }
function take_shared(f: () -> Holder throws never) -> Holder throws never { f() }

function implicit_once_capture(own once_fn: once () -> void throws never) -> () -> void throws never {
    () -> { once_fn() }
}
function object_shared_field_stays_shared(own b: Bag) -> Holder throws never {
    own f = () -> |own b| { Holder { inner: b } };
    take_shared(f)
}
function method_named_own_arg_is_once(s: Sinker, own b: Bag) -> () -> int throws never {
    () -> |own b| { s.take(b = b, label = \"x\") }
}
function drop_method_is_once(own d: DropBag) -> () -> void throws never {
    () -> |own d| { d.drop() }
}
function mut_arg_invalidates_narrowing(mut x: int | string) -> int throws never {
    if (x is int) {
        mutate_union(mut x);
        return x + 1;
    }
    0
}
function mut_arg_checks_declared_storage_type(mut x: int | string) -> void throws never {
    if (x is int) {
        mutate_int(mut x);
    }
}
";
        let (db, root) = make_ownership_db(source);

        // Auto-derived `implement<T extends baml.Clone> baml.Clone for Wrapper<T> {}` has no errors.
        let file = root.files(&db)[0];
        let impl_errs: Vec<_> = baml_compiler2_hir::item_data::file_impls(&db, file)
            .iter()
            .flat_map(|&imp| match crate::interfaces::impl_data(&db, imp) {
                Ok(data) => data
                    .diagnostics
                    .iter()
                    .map(|(e, _)| e.clone())
                    .collect::<Vec<_>>(),
                Err(errs) => errs.iter().map(|(e, _)| e.clone()).collect::<Vec<_>>(),
            })
            .collect();
        assert!(
            impl_errs.is_empty(),
            "expected no impl errors, got {impl_errs:?}"
        );

        // Shared field borrow in object literal stays Shared (accepted by `take_shared`).
        let shared_errs = all_function_errors(&db, root, "object_shared_field_stays_shared");
        assert!(
            shared_errs.is_empty(),
            "expected no errors, got {shared_errs:?}"
        );

        // Implicitly captured `once` callable, named `own` method arg, and `.drop()` all infer `Once`
        // (and thus fail when returned as a `Shared` `() -> ...`).
        for fn_name in [
            "implicit_once_capture",
            "method_named_own_arg_is_once",
            "drop_method_is_once",
        ] {
            let errs = all_function_errors(&db, root, fn_name);
            assert!(
                !errs.is_empty(),
                "expected Once->Shared mismatch in `{fn_name}`"
            );
        }

        // Passing `mut x` invalidates `x is int`, so `x + 1` fails after `mutate_union(mut x)`.
        let inv_errs = all_function_errors(&db, root, "mut_arg_invalidates_narrowing");
        assert!(
            !inv_errs.is_empty(),
            "expected stale narrowing error after `mutate_union(mut x)`"
        );

        // Passing `mut x` checks declared `int | string` (not narrowed `int`) against `mut int`.
        let storage_errs = all_function_errors(&db, root, "mut_arg_checks_declared_storage_type");
        assert!(
            storage_errs.iter().any(|e| matches!(
                e,
                TirTypeError::MutBorrowTypeMismatch {
                    site: crate::diagnostics::MutBorrowSite::Param,
                    ..
                }
            )),
            "expected MutBorrowTypeMismatch, got {storage_errs:?}"
        );

        // `scoped_type_relaxation` collapses invariant `mut` param and `lends mut` return to `unknown`.
        let scoped = baml_type::ParamTy::new(SCOPED_PARAM_BIT | 1, Name::new("T"));
        let mut_param_fn = baml_type::Ty::Function {
            kind: baml_type::ClosureKind::Shared,
            params: Box::new([baml_type::FunctionParamTy {
                name: None,
                ty: baml_type::Ty::TypeVar(scoped.clone()),
                mode: baml_type::FunctionParamMode::Required,
                ownership: baml_type::ParamOwnership::Mut,
            }]),
            ret: Box::new(baml_type::Ty::Null),
            lends: None,
            throws: Box::new(baml_type::Ty::Never),
        };
        assert_eq!(
            scoped_type_relaxation(&mut_param_fn),
            baml_type::Ty::Unknown
        );

        let lends_mut_fn = baml_type::Ty::Function {
            kind: baml_type::ClosureKind::Shared,
            params: Box::new([]),
            ret: Box::new(baml_type::Ty::TypeVar(scoped)),
            lends: Some(baml_type::LendsClauseTy {
                ret_mut: true,
                places: Box::new([]),
            }),
            throws: Box::new(baml_type::Ty::Never),
        };
        assert_eq!(
            scoped_type_relaxation(&lends_mut_fn),
            baml_type::Ty::Unknown
        );

        // `MutBorrowTypeMismatch { site: Lend, .. }` renders `lends mut`, not `mut parameter`.
        let vp = crate::render::Viewpoint::for_file(&db, file);
        let lend_msg = TirTypeError::MutBorrowTypeMismatch {
            expected: baml_type::Ty::Int,
            got: baml_type::Ty::String,
            site: crate::diagnostics::MutBorrowSite::Lend,
        }
        .render(&vp);
        assert!(
            lend_msg.contains("lends mut") && !lend_msg.contains("parameter"),
            "unexpected lends mut message: {lend_msg}"
        );

        let binding_msg = TirTypeError::MutBorrowTypeMismatch {
            expected: baml_type::Ty::Int,
            got: baml_type::Ty::String,
            site: crate::diagnostics::MutBorrowSite::Binding,
        }
        .render(&vp);
        assert!(
            binding_msg.contains("borrow mut") && !binding_msg.contains("parameter"),
            "unexpected borrow mut message: {binding_msg}"
        );
    }

    #[test]
    fn borrow_mut_local_and_pattern_invariance() {
        let source = "\
class Boxed {
    mut x: int,
}
function get_mut_x(mut b: Boxed) -> int lends mut { mut b } throws never {
    lend b.x;
}

// --- Invalid: widening local `borrow mut` bindings ---
function bad_widen_union() -> void throws never {
    own x: int = 1;
    borrow mut y: int | string = x;
}
function bad_widen_closure() -> void throws never {
    own show: (int) -> void throws never = (n: int) -> {};
    borrow mut step: mut (int) -> void throws never = show;
}
function bad_widen_lends_mut(mut b: Boxed) -> void throws never {
    borrow mut y: int | string = get_mut_x(mut b);
}
function bad_borrow_mut_narrowed_local(mut x: int | string) -> void throws never {
    if (x is int) {
        borrow mut y: int = x;
    }
}
function bad_if_borrow_mut_widen() -> void throws never {
    own x: int = 1;
    if (borrow mut y: int | string = x) {
        y = \"hi\";
    }
}
function bad_while_borrow_mut_widen() -> void throws never {
    own x: int = 1;
    while borrow mut y: int | string = x {
        y = \"hi\";
        break;
    }
}
function bad_let_else_borrow_mut_widen() -> void throws never {
    own x: int = 1;
    borrow mut y: int | string = x else { return; };
    y = \"hi\";
}
function bad_match_borrow_mut_widen() -> void throws never {
    own x: int = 1;
    match (borrow mut x) {
        borrow mut y: int | string => { y = \"hi\"; }
    }
}
function bad_for_borrow_mut_widen(mut xs: int[]) -> void throws never {
    for (borrow mut y: int | string in xs) {
        y = \"hi\";
    }
}

// --- Valid: immutable borrow/own widening, exact borrow mut, fresh rvalues, refutable narrowing ---
function ok_cases() -> void throws never {
    own a: int = 1;
    borrow b: int | string = a;
    own c: int | string = a;

    own u: int | string = 1;
    borrow mut u_ref: int | string = u;
    u_ref = \"ok\";

    own xs: int[] = [];
    borrow mut ys: int[] = xs;

    borrow mut fresh_arr: int[] = [];
    borrow mut fresh_lit: int | string = 1;
    borrow mut fresh_fn: mut (int) -> void throws never = (n) -> {};

    if (borrow mut narrowed: int = u) {
        narrowed = 2;
    }
}
";
        let (db, root) = make_ownership_db(source);

        for bad_name in [
            "bad_widen_union",
            "bad_widen_closure",
            "bad_widen_lends_mut",
            "bad_borrow_mut_narrowed_local",
            "bad_if_borrow_mut_widen",
            "bad_while_borrow_mut_widen",
            "bad_let_else_borrow_mut_widen",
            "bad_match_borrow_mut_widen",
            "bad_for_borrow_mut_widen",
        ] {
            let errs = all_function_errors(&db, root, bad_name);
            assert!(
                errs.iter().any(|e| matches!(
                    e,
                    TirTypeError::MutBorrowTypeMismatch {
                        site: crate::diagnostics::MutBorrowSite::Binding,
                        ..
                    }
                )),
                "expected MutBorrowTypeMismatch(Binding) in `{bad_name}`, got {errs:?}"
            );
        }

        let ok_errs = all_function_errors(&db, root, "ok_cases");
        assert!(
            ok_errs.is_empty(),
            "expected no errors in ok_cases, got {ok_errs:?}"
        );
    }

    #[test]
    fn direct_dynamic_function_call_records_invalid_argument_error() {
        let source = "\
function bad_unpinned_shared(f: reflect.SharedFunction) -> void throws never {
    f();
}
function bad_pinned_shared(f: reflect.SharedFunction<Returns = int, Throws = never>) -> int throws never {
    f()
}
function bad_pinned_mut(mut f: reflect.MutFunction<Returns = string, Throws = never>) -> string throws never {
    f()
}
function bad_pinned_once(own f: reflect.OnceFunction<Returns = bool, Throws = never>) -> bool throws never {
    f()
}
function ok_declares_iae(f: reflect.SharedFunction<Returns = int, Throws = never>) -> int throws reflect.InvalidArgumentError {
    f()
}
function ok_catches_iae(f: reflect.SharedFunction<Returns = int, Throws = never>) -> int throws never {
    f() catch (e) {
        reflect.InvalidArgumentError => 0
    }
}
";
        let (db, root) = make_ownership_db(source);

        for bad_name in [
            "bad_unpinned_shared",
            "bad_pinned_shared",
            "bad_pinned_mut",
            "bad_pinned_once",
        ] {
            let errs = all_function_errors(&db, root, bad_name);
            assert!(
                errs.iter()
                    .any(|e| matches!(e, TirTypeError::ThrowsContractViolation { .. })),
                "expected ThrowsContractViolation in `{bad_name}`, got {errs:?}"
            );
        }

        for ok_name in ["ok_declares_iae", "ok_catches_iae"] {
            let errs = all_function_errors(&db, root, ok_name);
            assert!(
                errs.is_empty(),
                "expected no errors in `{ok_name}`, got {errs:?}"
            );
        }
    }

    #[test]
    fn global_spawn_with_modifiers_checked_against_modifier_interface() {
        let source = "\
class ApplyErr {}
class FailingModifier {}
implement<T, E> baml.spawn.Modifier<T, E> for FailingModifier {
    type Output = T;
    type Error = E;
    type ApplyError = ApplyErr;
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws ApplyErr {
        throw ApplyErr {};
    }
}

function bad_int_modifier() -> void throws never {
    global_spawn with 123 {
        42
    };
}
function bad_unhandled_apply_error() -> void throws never {
    global_spawn with FailingModifier {} {
        42
    };
}
function ok_root_and_token_modifiers() -> void throws never {
    own token = baml.spawn.CancelToken.new();
    global_spawn with baml.spawn.Root.new(), token {
        42
    };
}
function ok_handled_apply_error() -> void throws ApplyErr {
    global_spawn with FailingModifier {} {
        42
    };
}
";
        let (db, root) = make_ownership_db(source);

        let bad_int = all_function_errors(&db, root, "bad_int_modifier");
        assert!(
            !bad_int.is_empty(),
            "expected type error for `global_spawn with 123`, got none"
        );

        let bad_apply = all_function_errors(&db, root, "bad_unhandled_apply_error");
        assert!(
            bad_apply
                .iter()
                .any(|e| matches!(e, TirTypeError::ThrowsContractViolation { .. })),
            "expected ThrowsContractViolation for unhandled modifier ApplyError, got {bad_apply:?}"
        );

        for ok_name in ["ok_root_and_token_modifiers", "ok_handled_apply_error"] {
            let errs = all_function_errors(&db, root, ok_name);
            assert!(
                errs.is_empty(),
                "expected no errors in `{ok_name}`, got {errs:?}"
            );
        }
    }

    #[test]
    fn language_internal_visibility_blocks_user_code_and_allows_stdlib() {
        use salsa::Setter as _;

        #[salsa::db]
        #[derive(Clone, Default)]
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
            "\
//baml:internal
function _internal_free() -> int { 1 }

function public_free() -> int { _internal_free() }

interface SecretIface {
    //baml:internal
    function _internal_iface(self) -> int { 2 }
    function public_iface(self) -> int { 3 }
}

class Boxed {
    value int

    //baml:internal
    function _internal_method(self) -> int { self.value }

    //baml:internal
    function _internal_static() -> int { 4 }

    function public_method(self) -> int {
        let a = self._internal_method();
        let b = Boxed._internal_static();
        a
    }

    implements SecretIface {}
}

function stdlib_same_pkg_calls() -> int {
    let b = Boxed { value: 10 };
    let a = _internal_free();
    let c = b._internal_method();
    let d = Boxed._internal_method(b);
    let e = Boxed._internal_static();
    let f = b._internal_iface();
    let g = SecretIface._internal_iface(b);
    let h = (Boxed as SecretIface)._internal_iface(b);
    h
}
"
            .to_string(),
            baml_base::SourcePath::new("baml.baml").unwrap(),
            baml_base::FileId::new(0),
            baml_root,
        );
        baml_root.set_files(&mut db).to(vec![baml_file]);

        let ai_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Stdlib,
            Some(Name::new("ai")),
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("baml"),
                root: baml_root,
            }],
        );
        let ai_file = baml_base::SourceFile::new(
            &db,
            "\
function stdlib_cross_pkg_calls() -> int {
    let b = baml.Boxed { value: 20 };
    let a = baml._internal_free();
    let c = b._internal_method();
    let d = baml.Boxed._internal_method(b);
    let e = baml.Boxed._internal_static();
    let f = b._internal_iface();
    let g = baml.SecretIface._internal_iface(b);
    let h = (baml.Boxed as baml.SecretIface)._internal_iface(b);
    h
}
"
            .to_string(),
            baml_base::SourcePath::new("ai.baml").unwrap(),
            baml_base::FileId::new(1),
            ai_root,
        );
        ai_root.set_files(&mut db).to(vec![ai_file]);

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
function user_public_ok() -> int {
    let b = baml.Boxed { value: 5 };
    let a = baml.public_free();
    let c = b.public_method();
    b.public_iface()
}
function user_calls_internal_free() -> int {
    baml._internal_free()
}
function user_calls_internal_instance_method() -> int {
    let b = baml.Boxed { value: 5 };
    b._internal_method()
}
function user_calls_internal_class_ufcs() -> int {
    let b = baml.Boxed { value: 5 };
    baml.Boxed._internal_method(b)
}
function user_calls_internal_class_static() -> int {
    baml.Boxed._internal_static()
}
function user_calls_internal_iface_instance() -> int {
    let b = baml.Boxed { value: 5 };
    b._internal_iface()
}
function user_calls_internal_iface_static() -> int {
    let b = baml.Boxed { value: 5 };
    baml.SecretIface._internal_iface(b)
}
function user_calls_internal_iface_qualified() -> int {
    let b = baml.Boxed { value: 5 };
    (baml.Boxed as baml.SecretIface)._internal_iface(b)
}
"
            .to_string(),
            baml_base::SourcePath::new("main.baml").unwrap(),
            baml_base::FileId::new(2),
            user_root,
        );
        user_root.set_files(&mut db).to(vec![user_file]);
        db.roots = Some(baml_base::SourceRootTable::new(
            &db,
            vec![baml_root, ai_root, user_root],
        ));
        let lang_roots = baml_base::LangRoots::default()
            .with(baml_base::LangPackage::Baml, baml_root)
            .with(baml_base::LangPackage::Ai, ai_root);
        db.lang = Some(baml_compiler2_hir::inputs::LangRootsInput::new(
            &db, lang_roots,
        ));

        let check_ok = |root, name| {
            let func = crate::lower::test_find_function(&db, root, name);
            let errors: Vec<_> = infer_body(&db, BodyOwnerId::Function(func))
                .diagnostics
                .iter()
                .map(|d| d.error.clone())
                .collect();
            assert!(
                errors.is_empty(),
                "`{name}` should succeed, got: {errors:?}"
            );
        };
        check_ok(baml_root, "stdlib_same_pkg_calls");
        check_ok(ai_root, "stdlib_cross_pkg_calls");
        check_ok(user_root, "user_public_ok");

        for blocked in [
            "user_calls_internal_free",
            "user_calls_internal_instance_method",
            "user_calls_internal_class_ufcs",
            "user_calls_internal_class_static",
            "user_calls_internal_iface_instance",
            "user_calls_internal_iface_static",
            "user_calls_internal_iface_qualified",
        ] {
            let func = crate::lower::test_find_function(&db, user_root, blocked);
            let errors: Vec<_> = infer_body(&db, BodyOwnerId::Function(func))
                .diagnostics
                .iter()
                .map(|d| d.error.clone())
                .collect();
            assert!(
                !errors.is_empty(),
                "`{blocked}` must be rejected because target is `//baml:internal`, got no errors"
            );
        }
    }
}

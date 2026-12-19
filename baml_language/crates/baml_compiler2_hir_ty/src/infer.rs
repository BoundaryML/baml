pub(crate) mod flow;
mod frames;
pub(crate) mod obligations;
pub(crate) mod pat;
mod reachability;
pub mod trace_hooks;
pub(crate) mod truthy;
pub mod unify;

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
pub(crate) use baml_type::SCOPED_PARAM_BIT;
use baml_type::{
    Freshness, Literal, Name,
    interned::{ClosedTy, InferInterface, InferTy, Ty, TyVocabulary as _},
    normalize::canonical_union_interned,
};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use self::{
    flow::{CondFacts, ShortCircuit, TestPosition},
    frames::{FrameKind, ReturnFrame, Returned},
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
        mounted_enum_loc,
    },
    facts::Facts,
    infer::unify::InferenceTable,
    lower::{
        LowerCtx, function_generic_frame, function_signature, lower_ctx_for_file, substitute_params,
    },
    package_interface::ResolvedValue,
    render::Spell,
};

#[derive(Clone, Copy)]
enum OwnArgs {
    Call(ExprId),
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

struct DeferredAnnotationWf {
    type_ref: BodyTypeRefId,
    ty: Ty,
    extra_alias_checks: Vec<Ty>,
    scoped_bounds: Vec<(baml_type::ParamTy, Vec<baml_type::Interface>)>,
}

struct CachedAnnotation<'db> {
    ty: Ty,
    diags: Vec<PendingDiag<'db>>,
    diags_emitted: bool,
}

struct ResolvedTypeAliasInfo {
    params: Vec<baml_type::ParamTy>,
    bounds: FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
    body: baml_type::Ty,
}

struct WrittenQualifier {
    qself: Option<Ty>,
    generics: Vec<Ty>,
    associated_types: Vec<(baml_type::Name, Ty)>,
}

fn negate_literal(lit: &Literal, freshness: Freshness) -> Option<Ty> {
    let negated = match lit {
        Literal::Int(n) => Literal::Int(n.wrapping_neg()),
        Literal::Bigint(n) => Literal::Bigint(-n.clone()),
        Literal::Float(text) => Literal::Float(match text.strip_prefix('-') {
            Some(rest) => rest.to_owned(),
            None => format!("-{text}"),
        }),
        Literal::String(_) | Literal::Bool(_) => return None,
    };
    Some(Ty::intern(InferTy::Literal(negated, freshness)))
}

fn const_fold_binary(op: baml_compiler2_ast::BinaryOp, lhs: &Ty, rhs: &Ty) -> Option<Ty> {
    use baml_compiler2_ast::BinaryOp;
    let (InferTy::Literal(a, a_fresh), InferTy::Literal(b, b_fresh)) = (lhs.kind(), rhs.kind())
    else {
        return None;
    };
    let freshness = match (a_fresh, b_fresh) {
        (Freshness::Regular, Freshness::Regular) => Freshness::Regular,
        _ => Freshness::Fresh,
    };
    let lit = |value: Literal| Ty::intern(InferTy::Literal(value, freshness));
    let boolean = |value: bool| Some(lit(Literal::Bool(value)));
    let int = |value: i64| Some(lit(Literal::Int(value)));
    match (a, b) {
        (Literal::Int(a), Literal::Int(b)) => {
            let (a, b) = (*a, *b);
            match op {
                BinaryOp::Add => int(a.wrapping_add(b)),
                BinaryOp::Sub => int(a.wrapping_sub(b)),
                BinaryOp::Mul => int(a.wrapping_mul(b)),
                BinaryOp::Div if b != 0 => int(a.wrapping_div(b)),
                BinaryOp::Mod if b != 0 => int(a.wrapping_rem(b)),
                BinaryOp::BitAnd => Some(lit(Literal::Int(a & b))),
                BinaryOp::BitOr => Some(lit(Literal::Int(a | b))),
                BinaryOp::BitXor => Some(lit(Literal::Int(a ^ b))),
                BinaryOp::Shl => int(baml_type::int::shl(a, b).ok()?),
                BinaryOp::Shr => int(baml_type::int::shr(a, b).ok()?),
                BinaryOp::Eq => boolean(a == b),
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Bigint(a), Literal::Bigint(b)) => {
            use num_bigint::{BigInt, Sign};
            let capped = |value: BigInt| {
                (value.bits() <= baml_type::MAX_BIGINT_BITS).then(|| lit(Literal::Bigint(value)))
            };
            match op {
                BinaryOp::Add => capped(a + b),
                BinaryOp::Sub => capped(a - b),
                BinaryOp::Mul => {
                    if a.bits().saturating_add(b.bits()) > baml_type::MAX_BIGINT_BITS {
                        return None;
                    }
                    capped(a * b)
                }
                BinaryOp::Div if b.sign() != Sign::NoSign => capped(a / b),
                BinaryOp::Mod if b.sign() != Sign::NoSign => capped(a % b),
                BinaryOp::BitAnd => capped(a & b),
                BinaryOp::BitOr => capped(a | b),
                BinaryOp::BitXor => capped(a ^ b),
                BinaryOp::Shl if b.sign() != Sign::Minus => {
                    let shift = usize::try_from(b).ok()?;
                    if a.bits().saturating_add(u64::try_from(shift).ok()?)
                        > baml_type::MAX_BIGINT_BITS
                    {
                        return None;
                    }
                    capped(a << shift)
                }
                BinaryOp::Shr if b.sign() != Sign::Minus => match usize::try_from(b) {
                    Ok(shift) => capped(a >> shift),
                    Err(_) => capped(if a.sign() == Sign::Minus {
                        BigInt::from(-1)
                    } else {
                        BigInt::ZERO
                    }),
                },
                BinaryOp::Eq => boolean(a == b),
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Float(a_text), Literal::Float(b_text)) => {
            let a: f64 = a_text.parse().ok()?;
            let b: f64 = b_text.parse().ok()?;
            let float = |value: f64| Some(lit(Literal::Float(format_float(value)?)));
            match op {
                BinaryOp::Add => float(a + b),
                BinaryOp::Sub => float(a - b),
                BinaryOp::Mul => float(a * b),
                BinaryOp::Div if b != 0.0 => float(a / b),
                BinaryOp::Mod if b != 0.0 => float(a % b),
                #[allow(clippy::float_cmp)]
                BinaryOp::Eq => boolean(a == b),
                #[allow(clippy::float_cmp)]
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Bool(a), Literal::Bool(b)) => match op {
            BinaryOp::And => boolean(*a && *b),
            BinaryOp::Or => boolean(*a || *b),
            BinaryOp::Eq => boolean(a == b),
            BinaryOp::Ne => boolean(a != b),
            _ => None,
        },
        (Literal::String(a), Literal::String(b)) => match op {
            BinaryOp::Add => Some(lit(Literal::String(format!("{a}{b}")))),
            BinaryOp::Eq => boolean(a == b),
            BinaryOp::Ne => boolean(a != b),
            BinaryOp::Lt => boolean(a < b),
            BinaryOp::Le => boolean(a <= b),
            BinaryOp::Gt => boolean(a > b),
            BinaryOp::Ge => boolean(a >= b),
            _ => None,
        },
        _ => None,
    }
}

fn format_float(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let text = format!("{value}");
    if text.contains('.') {
        Some(text)
    } else {
        Some(format!("{text}.0"))
    }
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

pub(crate) const PROJECTION_FINALIZE_FUEL: u32 = 32;

const ROLE_MARKER_FUEL: u8 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberResolution<'db, T = baml_type::Ty> {
    Field {
        class: ClassRef<'db>,
        field: baml_type::Name,
    },
    Variant {
        enum_loc: EnumRef<'db>,
        variant: baml_type::Name,
    },
    Free { func: FunctionRef<'db> },
    Method {
        callee: MethodCallee<'db, T>,
        receiver: Receiver,
    },
    InterfaceVirtualField {
        interface: InterfaceRef<'db>,
        view: T,
        field_index: u32,
        field: baml_type::Name,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MethodCallee<'db, T = baml_type::Ty> {
    Inherent(FunctionRef<'db>),
    Virtual {
        interface: InterfaceRef<'db>,
        view: T,
        method: baml_type::Name,
    },
    Concrete {
        impl_block: ImplRef<'db>,
        func: FunctionRef<'db>,
        frame_type_args: Vec<T>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receiver {
    Bound,
    Unbound,
}

impl<'db, T> MethodCallee<'db, T> {
    pub fn callable(&self, db: &'db dyn baml_compiler2_hir::Db) -> Option<FunctionRef<'db>> {
        match self {
            MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => Some(*func),
            MethodCallee::Virtual {
                interface, method, ..
            } => match interface {
                DeclRef::Source(interface) => {
                    baml_compiler2_hir::item_data::interface_data(db, *interface)
                        .methods
                        .iter()
                        .copied()
                        .find(|&func| {
                            baml_compiler2_hir::item_data::function_data(db, func).name == *method
                        })
                        .map(DeclRef::Source)
                }
                DeclRef::External(interface) => {
                    extern_interface_method(db, interface.head(db), method).map(DeclRef::External)
                }
            },
        }
    }
}

impl<'db, T> MemberResolution<'db, T> {
    pub fn callable(&self, db: &'db dyn baml_compiler2_hir::Db) -> Option<FunctionRef<'db>> {
        match self {
            MemberResolution::Free { func } => Some(*func),
            MemberResolution::Method { callee, .. } => callee.callable(db),
            MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::InterfaceVirtualField { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPath<'db, T = baml_type::Ty> {
    pub segments: Vec<ResolvedPathSegment<'db, T>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalRoot<'db> {
    pub binding: crate::extern_loc::GlobalRef<'db>,
    pub segments: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPathSegment<'db, T = baml_type::Ty> {
    pub ty: T,
    pub resolution: Option<MemberResolution<'db, T>>,
}

impl<'db, T> ResolvedPath<'db, T> {
    fn resolved_members(&self) -> Option<&[ResolvedPathSegment<'db, T>]> {
        let members = self.segments.get(1..)?;
        members
            .iter()
            .all(|segment| segment.resolution.is_some())
            .then_some(members)
    }

    pub fn member_resolution(&self, member_index: usize) -> Option<&MemberResolution<'db, T>> {
        self.resolved_members()?
            .get(member_index)?
            .resolution
            .as_ref()
    }

    pub fn final_member_resolution(&self) -> Option<&MemberResolution<'db, T>> {
        self.resolved_members()?.last()?.resolution.as_ref()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Adjustment<T = baml_type::Ty> {
    pub kind: Adjust,
    pub target: T,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adjust {
    Truthy,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallPlan<T = baml_type::Ty> {
    pub bindings: Vec<ParamBinding>,
    pub argument_layout: baml_type::CallLayout,
    pub type_args: Vec<T>,
    pub own_offset: usize,
    pub explicit: bool,
    pub slots: Vec<CallTypeArgPlan<T>>,
}

impl<T> Default for CallPlan<T> {
    fn default() -> Self {
        CallPlan {
            bindings: Vec::new(),
            argument_layout: baml_type::CallLayout::default(),
            type_args: Vec::new(),
            own_offset: 0,
            explicit: false,
            slots: Vec::new(),
        }
    }
}

impl<T> CallPlan<T> {
    pub fn provided_args(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.bindings.iter().filter_map(|binding| match binding {
            ParamBinding::Provided { arg, .. } => Some(*arg),
            ParamBinding::OmittedDefault { .. } => None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallTypeArgPlan<T = baml_type::Ty> {
    pub ty: T,
    pub emission_ty: T,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedTypeBinding {
    pub name: baml_type::Name,
    pub parameter: baml_type::ParamTy,
    pub operand: ExprId,
    pub bounds: Vec<baml_type::Interface>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamBinding {
    Provided {
        param_index: usize,
        arg: ExprId,
    },
    OmittedDefault {
        param_index: usize,
        param_name: baml_type::Name,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TaggedTagIssue {
    NotAFunction,
    NotMarked,
    BadBodyParam,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum IngestHoles {
    Anchored(HoleAnchor),
    ExprPosition(ExprId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum HoleAnchor {
    TypeRef(BodyTypeRefId),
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
    TypeParameter {
        site: ExprId,
        param: baml_type::ParamTy,
        effect: bool,
    },
}

#[derive(Default)]
struct Journals<'db> {
    deferred_subs: Vec<(Ty, Ty, Option<ExprId>)>,
    obligations: Vec<obligations::Pending>,
    pending_diags: Vec<PendingDiag<'db>>,
    anchorless_escapes: Vec<(baml_type::ParamTy, Ty)>,
    provisional_checks: Vec<(ExprId, Ty, Ty)>,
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

struct ProbeCheckpoint {
    table: unify::Snapshot,
    journals: JournalMark,
    type_mismatches: usize,
}

#[derive(Debug, Clone, Default)]
enum ThrowsClause {
    #[default]
    Inferred,
    Open { named: Ty },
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
    contributions: Vec<(ExprId, Ty)>,
    at: ExprId,
}

#[derive(Debug, Clone, Copy)]
enum Suppress {
    MemberProbe,
    OptionalCallee,
    OrPattern,
    SilentTest,
    RestReject,
}

#[derive(Default)]
struct ChainFrame {
    nullable: bool,
    skip: Option<flow::SkipPoint>,
}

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

enum ConstructorMiss {
    Unresolved,
    TypeParameter,
    Reported,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
enum PendingDiag<'db> {
    NonExhaustiveMatch {
        expr: ExprId,
        scrutinee: Ty,
        missing: Vec<String>,
    },
    NonExhaustiveCatchAll {
        expr: ExprId,
        keyword: &'static str,
        caught: baml_type::Ty,
        missing: Vec<String>,
    },
    UnreachableArm {
        expr: ExprId,
        warning: bool,
    },
    UnresolvedName {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    ReturnOutsideFunctionBody {
        at: crate::diagnostics::DiagnosticLocation,
        context: crate::diagnostics::ReturnContext,
    },
    AssignmentToGlobal {
        target: ExprId,
        name: baml_type::Name,
    },
    UnresolvedMember {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
    },
    ReceiverTypeMustBeKnown {
        expr: ExprId,
        member: baml_type::Name,
    },
    AnnotWf {
        type_ref: BodyTypeRefId,
        error: crate::diagnostics::TirTypeError,
    },
    TaggedTagInvalid {
        at: ExprId,
        name: baml_type::Name,
        func: Option<baml_compiler2_hir::loc::FunctionLoc<'db>>,
        kind: TaggedTagIssue,
    },
    ExprPositionHole {
        expr: ExprId,
    },
    AmbiguousMember {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        sources: Vec<baml_type::interned::InferInterface>,
        is_field: bool,
    },
    FieldRequiresProjection {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        interface: baml_type::interned::InferInterface,
    },
    SelfRestrictedMember {
        expr: ExprId,
        interface: baml_type::interned::InferInterface,
        member: baml_type::Name,
        position: crate::diagnostics::SelfCallPosition,
    },
    SelflessInstanceMember {
        expr: ExprId,
        interface_name: Option<baml_type::Name>,
        member: baml_type::Name,
    },
    ItemProjectionSelfSlot {
        expr: ExprId,
        var: Ty,
        interface: baml_type::interned::InferInterface,
        member: baml_type::Name,
        dispatch: crate::callable::SelfDispatch,
        value_position: bool,
    },
    UnionNoCommonInterface {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
    },
    UnionAssociatedTypeConflict {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        is_method: bool,
        types: Vec<Ty>,
    },
    BoundedArgNotConcrete {
        expr: ExprId,
        arg: Ty,
        bound: baml_type::interned::InferInterface,
        required_for: Vec<obligations::RequiredFor>,
    },
    InterfaceFieldInConstruction {
        object: ExprId,
        name: baml_type::Name,
        class_field: baml_type::Name,
    },
    QualifierNotInterface {
        expr: ExprId,
        target: Ty,
    },
    DoesNotImplement {
        expr: ExprId,
        value: Ty,
        interface: Ty,
        required_for: Vec<obligations::RequiredFor>,
    },
    AmbiguousImplementation {
        expr: ExprId,
        value: Ty,
        interface: Ty,
        required_for: Vec<obligations::RequiredFor>,
    },
    WrongTypeArgArity {
        expr: ExprId,
        callee: baml_type::Name,
        expected: usize,
        got: usize,
    },
    GenericFunctionValueNotSpecialized {
        expr: ExprId,
        name: baml_type::Name,
        reference: String,
        inference_evidence: Vec<Ty>,
        specialization_args: Option<Vec<Ty>>,
        unconditional: bool,
        had_expected_type: bool,
        generic_params: Vec<baml_type::Name>,
        binding_name: Option<baml_type::Name>,
        function_shape: Option<String>,
        annotation_ty: Option<Ty>,
        specialization_example_is_safe: bool,
        specialization_syntax_available: bool,
    },
    ComputedGenericArgumentRequiresLetType {
        expr: ExprId,
        name: baml_type::Name,
    },
    BoundedLetTypeRequiresElse {
        stmt: StmtId,
        name: baml_type::Name,
    },
    LetTypePendingOperand {
        expr: ExprId,
    },
    InvalidRegexPattern {
        expr: ExprId,
        kind: sys_regex::ErrorKind,
        message: String,
        offset: Option<usize>,
    },
    MountedPackageCallUnsupported {
        expr: ExprId,
        path: baml_type::Name,
    },
    InvalidAssignmentTarget {
        expr: ExprId,
        path: baml_type::Name,
    },
    ScopedTypeEscapesBlock {
        at: ExprId,
        name: baml_type::Name,
        value: Ty,
        kind: crate::diagnostics::ScopedTypeEscapeKind,
    },
    CannotConstructReflectionKind {
        expr: ExprId,
        class_name: baml_type::DeclName,
    },
    CannotConstructBuiltinCompanion {
        expr: ExprId,
        class_name: baml_type::DeclName,
        companion: baml_type::type_kind::BuiltinCompanion,
    },
    CannotConstructOpaqueClass {
        expr: ExprId,
        class_name: baml_type::DeclName,
    },
    NotCallable {
        expr: ExprId,
        ty: Ty,
    },
    InvalidSpreadOperand {
        expr: ExprId,
        ty: Ty,
        container: SpreadContainer,
    },
    ArgCountMismatch {
        expr: ExprId,
        expected: usize,
        got: usize,
    },
    UnknownNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    TraceUnsupportedCall {
        expr: ExprId,
    },
    RefutableLet {
        pat: PatId,
        context: crate::diagnostics::IrrefutableContextKind,
    },
    LetElseMustDiverge {
        expr: ExprId,
        got: Ty,
    },
    MissingNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    PositionalDefaultedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    UnresolvedCtor {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    ItemShadowsPackage {
        expr: ExprId,
        name: baml_type::Name,
    },
    ConstructedTypeParameter {
        expr: ExprId,
        name: baml_type::Name,
    },
    AliasNotConstructible {
        expr: ExprId,
        name: baml_type::Name,
        denotes: baml_type::Ty,
    },
    AliasTakesNoTypeArgs {
        expr: ExprId,
        name: baml_type::Name,
        got: usize,
    },
    PositionalAfterNamed {
        expr: ExprId,
    },
    TupleElementAssign {
        expr: ExprId,
    },
    FunctionFieldNeedsParens {
        expr: ExprId,
    },
    ExplicitCleanupCall {
        expr: ExprId,
    },
    TupleIndexOutOfRange {
        expr: ExprId,
        index: i64,
        tuple: Ty,
        variant: Option<Ty>,
    },
    DuplicateNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    ScrutineeTypeMustBeKnown {
        expr: ExprId,
        full_type: baml_type::Ty,
    },
    ListPatternNeverMatches {
        pat: PatId,
        scrutinee: Ty,
    },
    UninferredPatternAssociatedType {
        pat: PatId,
        name: baml_type::Name,
    },
    UninferredPatternTypeParam {
        pat: PatId,
        name: baml_type::Name,
    },
    ExtraneousThrows {
        at: ExprId,
        extra_types: Vec<String>,
    },
    ImpreciseUnknownThrows {
        at: ExprId,
        inferred: Option<baml_type::Ty>,
        needs_declaration: bool,
    },
    DeferEscape {
        at: crate::diagnostics::DiagnosticLocation,
        keyword: &'static str,
    },
    LoopControlOutsideLoop {
        stmt: StmtId,
        keyword: &'static str,
        barrier: crate::diagnostics::LoopControlBarrier,
    },
    LoopControlInLoopHeader {
        stmt: StmtId,
        keyword: &'static str,
        slot: crate::diagnostics::LoopHeaderSlot,
    },
    ImplicitUnit {
        site: UnitSite,
        demand: UnitDemand,
    },
    UnresolvedShorthand {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Vec<baml_type::Name>,
    },
    ComparisonAlwaysDisjoint {
        at: ExprId,
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    OrderingDifferentTypes {
        at: ExprId,
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    OrderingRequiresCompare {
        at: ExprId,
        op: baml_compiler2_ast::BinaryOp,
        ty: Ty,
    },
    UnknownObjectField {
        object: ExprId,
        value: ExprId,
        class_name: baml_type::DeclName,
        declared: Vec<baml_type::Name>,
        name: baml_type::Name,
        shorthand: bool,
    },
    MissingRequiredObjectFields {
        object: ExprId,
        class_name: baml_type::DeclName,
        field_names: Vec<baml_type::Name>,
    },

    ThrowsViolation {
        at: ExprId,
        declared: Ty,
        extra: Ty,
    },
    PatternScrutMismatch {
        pat: PatId,
        expected: Ty,
        found: Ty,
    },
    TupleTypeTestNeverMatches {
        pat: PatId,
        scrutinee: Ty,
        tested: Ty,
    },
    OperatorNotApplicable {
        expr: ExprId,
        interface: &'static str,
        lhs: Ty,
        rhs: Option<Ty>,
    },
    BodyAnnot {
        type_ref: BodyTypeRefId,
        kind: crate::lower::LoweringDiagKind,
    },
    InterpolatedMaybeNull {
        expr: ExprId,
        ty: Ty,
    },
    InterpolatedRoleMarker {
        expr: ExprId,
        ty: Ty,
    },
    BareOutputFormatReference {
        expr: ExprId,
    },
    ConditionAlwaysConst {
        expr: ExprId,
        ty: Ty,
        always_true: bool,
    },
    GenericDestructureNoArgs {
        pat: PatId,
        class_name: baml_type::Name,
    },
    RestNotBinding {
        pat: PatId,
    },
    UnresolvedPatternName {
        pat: PatId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    UnknownPatternField {
        pat: PatId,
        class_name: baml_type::DeclName,
        field_name: baml_type::Name,
        declared: Vec<baml_type::Name>,
    },
    UnnecessaryOptionalChain {
        expr: ExprId,
        expr_text: String,
        base_text: String,
    },
    OrBindingConflict {
        pat: PatId,
        name: baml_type::Name,
        first: Ty,
        other: Ty,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct InferenceResult<'db, T = baml_type::Ty> {
    pub type_of_expr: FxHashMap<ExprId, T>,
    pub type_of_pat: FxHashMap<PatId, T>,
    pub throws: T,
    pub type_mismatches: FxHashMap<ExprId, (T, T)>,
    pub non_exhaustive_matches: rustc_hash::FxHashSet<ExprId>,
    pub diagnostics: Vec<crate::diagnostics::TirDiagnostic<'db>>,
    pub member_resolutions: FxHashMap<ExprId, MemberResolution<'db, T>>,
    pub path_resolutions: FxHashMap<ExprId, ResolvedPath<'db, T>>,
    pub global_roots: FxHashMap<ExprId, GlobalRoot<'db>>,
    pub call_plans: FxHashMap<ExprId, CallPlan<T>>,
    pub type_bindings: FxHashMap<StmtId, ScopedTypeBinding>,
    pub expr_adjustments: FxHashMap<ExprId, Box<[Adjustment<T>]>>,
    pub present_types: FxHashMap<ExprId, T>,
    pub unknown_throws_param: Option<Name>,
}

pub(crate) type WorkingResult<'db> = InferenceResult<'db, Ty>;

impl<T> InferenceResult<'_, T> {
    fn empty(throws: T) -> Self {
        InferenceResult {
            type_of_expr: FxHashMap::default(),
            type_of_pat: FxHashMap::default(),
            throws,
            type_mismatches: FxHashMap::default(),
            non_exhaustive_matches: rustc_hash::FxHashSet::default(),
            diagnostics: Vec::new(),
            member_resolutions: FxHashMap::default(),
            path_resolutions: FxHashMap::default(),
            global_roots: FxHashMap::default(),
            call_plans: FxHashMap::default(),
            type_bindings: FxHashMap::default(),
            expr_adjustments: FxHashMap::default(),
            present_types: FxHashMap::default(),
            unknown_throws_param: None,
        }
    }
}

impl<'db, T> MemberResolution<'db, T> {
    fn try_map_types<U, E>(
        self,
        convert: &mut impl FnMut(T) -> Result<U, E>,
    ) -> Result<MemberResolution<'db, U>, E> {
        Ok(match self {
            MemberResolution::Field { class, field } => MemberResolution::Field { class, field },
            MemberResolution::Variant { enum_loc, variant } => {
                MemberResolution::Variant { enum_loc, variant }
            }
            MemberResolution::Free { func } => MemberResolution::Free { func },
            MemberResolution::Method { callee, receiver } => MemberResolution::Method {
                callee: match callee {
                    MethodCallee::Inherent(func) => MethodCallee::Inherent(func),
                    MethodCallee::Virtual {
                        interface,
                        view,
                        method,
                    } => MethodCallee::Virtual {
                        interface,
                        view: convert(view)?,
                        method,
                    },
                    MethodCallee::Concrete {
                        impl_block,
                        func,
                        frame_type_args,
                    } => MethodCallee::Concrete {
                        impl_block,
                        func,
                        frame_type_args: frame_type_args
                            .into_iter()
                            .map(&mut *convert)
                            .collect::<Result<_, E>>()?,
                    },
                },
                receiver,
            },
            MemberResolution::InterfaceVirtualField {
                interface,
                view,
                field_index,
                field,
            } => MemberResolution::InterfaceVirtualField {
                interface,
                view: convert(view)?,
                field_index,
                field,
            },
        })
    }
}

impl<T> CallPlan<T> {
    fn try_map_types<U, E>(
        self,
        convert: &mut impl FnMut(T) -> Result<U, E>,
    ) -> Result<CallPlan<U>, E> {
        let CallPlan {
            bindings,
            argument_layout,
            type_args,
            own_offset,
            explicit,
            slots,
        } = self;
        Ok(CallPlan {
            bindings,
            argument_layout,
            type_args: type_args
                .into_iter()
                .map(&mut *convert)
                .collect::<Result<_, E>>()?,
            own_offset,
            explicit,
            slots: slots
                .into_iter()
                .map(|CallTypeArgPlan { ty, emission_ty }| {
                    Ok(CallTypeArgPlan {
                        ty: convert(ty)?,
                        emission_ty: convert(emission_ty)?,
                    })
                })
                .collect::<Result<_, E>>()?,
        })
    }
}

impl<'db, T> InferenceResult<'db, T> {
    pub fn try_map_types<U, E>(
        self,
        mut convert: impl FnMut(T) -> Result<U, E>,
    ) -> Result<InferenceResult<'db, U>, E> {
        fn table<K: std::hash::Hash + Eq, T, U, E>(
            table: FxHashMap<K, T>,
            convert: &mut impl FnMut(T) -> Result<U, E>,
        ) -> Result<FxHashMap<K, U>, E> {
            table
                .into_iter()
                .map(|(key, ty)| Ok((key, convert(ty)?)))
                .collect()
        }
        let InferenceResult {
            type_of_expr,
            type_of_pat,
            throws,
            type_mismatches,
            non_exhaustive_matches,
            diagnostics,
            member_resolutions,
            path_resolutions,
            global_roots,
            call_plans,
            type_bindings,
            expr_adjustments,
            present_types,
            unknown_throws_param,
        } = self;
        Ok(InferenceResult {
            type_of_expr: table(type_of_expr, &mut convert)?,
            type_of_pat: table(type_of_pat, &mut convert)?,
            throws: convert(throws)?,
            type_mismatches: type_mismatches
                .into_iter()
                .map(|(expr, (expected, actual))| {
                    Ok((expr, (convert(expected)?, convert(actual)?)))
                })
                .collect::<Result<_, E>>()?,
            non_exhaustive_matches,
            diagnostics,
            member_resolutions: member_resolutions
                .into_iter()
                .map(|(expr, resolution)| Ok((expr, resolution.try_map_types(&mut convert)?)))
                .collect::<Result<_, E>>()?,
            path_resolutions: path_resolutions
                .into_iter()
                .map(|(expr, path)| {
                    let segments = path
                        .segments
                        .into_iter()
                        .map(|segment| {
                            Ok(ResolvedPathSegment {
                                ty: convert(segment.ty)?,
                                resolution: segment
                                    .resolution
                                    .map(|resolution| resolution.try_map_types(&mut convert))
                                    .transpose()?,
                            })
                        })
                        .collect::<Result<_, E>>()?;
                    Ok((expr, ResolvedPath { segments }))
                })
                .collect::<Result<_, E>>()?,
            global_roots,
            call_plans: call_plans
                .into_iter()
                .map(|(expr, plan)| Ok((expr, plan.try_map_types(&mut convert)?)))
                .collect::<Result<_, E>>()?,
            type_bindings,
            expr_adjustments: expr_adjustments
                .into_iter()
                .map(|(expr, adjustments)| {
                    let adjustments = Vec::from(adjustments)
                        .into_iter()
                        .map(|adjustment| {
                            Ok(Adjustment {
                                kind: adjustment.kind,
                                target: convert(adjustment.target)?,
                            })
                        })
                        .collect::<Result<_, E>>()?;
                    Ok((expr, adjustments))
                })
                .collect::<Result<_, E>>()?,
            present_types: table(present_types, &mut convert)?,
            unknown_throws_param,
        })
    }

    pub fn callee_resolution(&self, callee: ExprId) -> Option<&MemberResolution<'db, T>> {
        self.member_resolutions.get(&callee).or_else(|| {
            self.path_resolutions
                .get(&callee)
                .and_then(|path| path.segments.last())
                .and_then(|segment| segment.resolution.as_ref())
        })
    }

    pub fn path_root_qualifiers(&self, expr: ExprId) -> usize {
        self.global_roots
            .get(&expr)
            .map_or(0, |root| root.segments.saturating_sub(1))
    }

    pub fn path_segment_at_written(
        &self,
        expr: ExprId,
        written: usize,
    ) -> Option<&ResolvedPathSegment<'db, T>> {
        self.path_resolutions
            .get(&expr)?
            .segments
            .get(written.checked_sub(self.path_root_qualifiers(expr))?)
    }

    pub fn is_truthy_condition(&self, expr: ExprId) -> bool {
        self.expr_adjustments.get(&expr).is_some_and(|adjustments| {
            adjustments
                .iter()
                .any(|adjustment| matches!(adjustment.kind, Adjust::Truthy))
        })
    }

    pub fn is_exhaustive_match(&self, expr: ExprId) -> bool {
        !self.non_exhaustive_matches.contains(&expr)
    }

    pub fn recorded_types(&self) -> Vec<(RecordedSite, &T)> {
        fn sorted<K: Ord + Copy, V>(table: &FxHashMap<K, V>) -> Vec<(K, &V)> {
            let mut entries: Vec<(K, &V)> =
                table.iter().map(|(key, value)| (*key, value)).collect();
            entries.sort_by_key(|(key, _)| *key);
            entries
        }
        fn resolution_types<'a, T>(resolution: &'a MemberResolution<'_, T>, out: &mut Vec<&'a T>) {
            match resolution {
                MemberResolution::InterfaceVirtualField { view, .. }
                | MemberResolution::Method {
                    callee: MethodCallee::Virtual { view, .. },
                    ..
                } => out.push(view),
                MemberResolution::Method {
                    callee:
                        MethodCallee::Concrete {
                            frame_type_args, ..
                        },
                    ..
                } => out.extend(frame_type_args.iter()),
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(_),
                    ..
                }
                | MemberResolution::Field { .. }
                | MemberResolution::Variant { .. }
                | MemberResolution::Free { .. } => {}
            }
        }
        let mut recorded: Vec<(RecordedSite, &T)> = Vec::new();
        for (expr, ty) in sorted(&self.type_of_expr) {
            recorded.push((RecordedSite::Expr(expr), ty));
        }
        for (pat, ty) in sorted(&self.type_of_pat) {
            recorded.push((RecordedSite::Pat(pat), ty));
        }
        for (expr, resolution) in sorted(&self.member_resolutions) {
            let mut tys = Vec::new();
            resolution_types(resolution, &mut tys);
            recorded.extend(
                tys.into_iter()
                    .map(|ty| (RecordedSite::MemberResolution(expr), ty)),
            );
        }
        for (expr, path) in sorted(&self.path_resolutions) {
            for segment in &path.segments {
                recorded.push((RecordedSite::PathSegment(expr), &segment.ty));
                if let Some(resolution) = &segment.resolution {
                    let mut tys = Vec::new();
                    resolution_types(resolution, &mut tys);
                    recorded.extend(
                        tys.into_iter()
                            .map(|ty| (RecordedSite::PathSegment(expr), ty)),
                    );
                }
            }
        }
        for (expr, plan) in sorted(&self.call_plans) {
            recorded.extend(
                plan.type_args
                    .iter()
                    .map(|ty| (RecordedSite::CallPlan(expr), ty)),
            );
            for CallTypeArgPlan { ty, emission_ty } in &plan.slots {
                recorded.push((RecordedSite::CallPlan(expr), ty));
                recorded.push((RecordedSite::CallPlan(expr), emission_ty));
            }
        }
        for (expr, adjustments) in sorted(&self.expr_adjustments) {
            recorded.extend(
                adjustments
                    .iter()
                    .map(|adjustment| (RecordedSite::Adjustment(expr), &adjustment.target)),
            );
        }
        recorded.push((RecordedSite::Throws, &self.throws));
        recorded
    }
}

impl InferenceResult<'_, baml_type::Ty> {
    pub fn first_error_site(&self) -> Option<(RecordedSite, &baml_type::Ty)> {
        self.recorded_types()
            .into_iter()
            .find(|(_, ty)| baml_type::contains_error(ty))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedSite {
    Expr(ExprId),
    Pat(PatId),
    MemberResolution(ExprId),
    PathSegment(ExprId),
    CallPlan(ExprId),
    Adjustment(ExprId),
    Throws,
}

impl RecordedSite {
    pub fn location(self) -> Option<crate::diagnostics::DiagnosticLocation> {
        use crate::diagnostics::DiagnosticLocation;
        match self {
            Self::Expr(expr)
            | Self::MemberResolution(expr)
            | Self::PathSegment(expr)
            | Self::CallPlan(expr)
            | Self::Adjustment(expr) => Some(DiagnosticLocation::Expr(expr)),
            Self::Pat(pat) => Some(DiagnosticLocation::Pat(pat)),
            Self::Throws => None,
        }
    }
}

impl Default for InferenceResult<'_> {
    fn default() -> Self {
        InferenceResult::empty(baml_type::Ty::never())
    }
}

impl Default for WorkingResult<'_> {
    fn default() -> Self {
        InferenceResult::empty(Ty::never())
    }
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for InferenceResult<'_> {}

fn infer_function_body_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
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

#[salsa::tracked(returns(ref), cycle_initial = infer_function_body_cycle_initial)]
fn infer_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::Function(function))
}

#[salsa::tracked(returns(ref), cycle_initial = infer_let_body_cycle_initial)]
fn infer_let_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    let _in_flight = InFlightLetOwner::enter(db, let_binding);
    infer_body_impl(db, BodyOwnerId::Let(let_binding))
}

#[salsa::tracked(returns(ref))]
fn infer_parameter_defaults<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::ParameterDefaults(function))
}

pub(crate) fn owner_declared_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>> {
    match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            crate::lower::function_generic_bounds(db, function)
        }
        BodyOwnerId::Let(_) => FxHashMap::default(),
    }
}

pub fn infer_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db InferenceResult<'db> {
    match owner {
        BodyOwnerId::Function(function) => infer_function_body(db, function),
        BodyOwnerId::Let(let_binding) => infer_let_body(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => infer_parameter_defaults(db, function),
    }
}

pub type CheckedInferenceResult<'db> =
    InferenceResult<'db, baml_type::RuntimeTy<baml_type::DeclName>>;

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
    match owner {
        BodyOwnerId::Function(function) => checked_function_body(db, function),
        BodyOwnerId::Let(let_binding) => checked_let_body(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => checked_parameter_defaults(db, function),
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
                Some(crate::lower::declared_throws(db, function)),
            )
        }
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
        BodyOwnerId::Let(binding) => (
            Vec::new(),
            Vec::new(),
            crate::lower::let_declared_type(db, binding)
                .as_ref()
                .map(crate::impls::interned_ty),
            None,
        ),
    };
    let concrete_self = match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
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
        BodyOwnerId::Let(_) => None,
    };
    let impl_target = match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            crate::lower::owner_impl_target(db, function, &frame)
        }
        BodyOwnerId::Let(_) => None,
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

#[derive(Debug, Clone, Copy)]
enum IfSide {
    Then,
    Else,
}

enum UnitVerdict {
    Admitted,
    Unjudged,
    Pending(Ty),
    Refused(Ty),
}

#[derive(Debug, Clone, PartialEq)]
enum UnitDemand {
    Expected(Ty),
    Joined(Ty),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Diverges {
    Maybe,
    Always,
}

impl Diverges {
    fn or(self, other: Diverges) -> Diverges {
        if self == Diverges::Always || other == Diverges::Always {
            Diverges::Always
        } else {
            Diverges::Maybe
        }
    }

    fn and(self, other: Diverges) -> Diverges {
        if self == Diverges::Always && other == Diverges::Always {
            Diverges::Always
        } else {
            Diverges::Maybe
        }
    }
}

#[derive(Debug, Clone)]
enum Expectation {
    None,
    HasType(Ty),
    Discarded,
    Erroneous,
}

impl Expectation {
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

struct InferenceContext<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    facts: Facts<'db>,
    index: &'db FileSemanticIndex<'db>,
    owner_scope: Option<FileScopeId>,
    lambda_params: FxHashMap<FileScopeId, Vec<Ty>>,
    flow: flow::Flow,
    lower: LowerCtx<'db>,
    scoped_type_bindings: Vec<ScopedTypeBinding>,
    owner: BodyOwnerId<'db>,
    param_tys: Vec<Ty>,
    type_refs: Arc<BodyTypeRefs>,
    frames: nunny::Vec<frames::ControlFrame>,
    throws_channels: Vec<ThrowsChannel>,
    throws_contracts: Vec<ThrowsContract>,
    unknown_throws_params: FxHashMap<ExprId, crate::diagnostics::UnknownThrowsParam>,
    own_unknown_param_callees: FxHashMap<ExprId, Name>,
    hole_vars: Vec<(baml_type::interned::InferVar, HoleAnchor)>,
    diagnosed_infer_vars: rustc_hash::FxHashSet<baml_type::interned::InferVar>,
    annotation_cache: FxHashMap<BodyTypeRefId, CachedAnnotation<'db>>,
    silent_probe_depth: u32,
    deferred_annotation_wf: Vec<DeferredAnnotationWf>,
    canonical_cache: baml_type::normalize::InternedCanonicalCache,
    suppressions: Suppressions,
    table: InferenceTable,
    journals: Journals<'db>,
    obligation_anchor: Option<ExprId>,
    chains: Vec<ChainFrame>,
    property_shorthand_values: FxHashMap<ExprId, baml_type::Name>,
    block_defer_writes: Vec<FxHashSet<BindingId>>,
    loop_verdicts: flow::LoopVerdicts,
    body_root: Option<ExprId>,
    pending_truthy_conditions: Vec<crate::infer::truthy::PendingCondition>,
    unit_positions: FxHashMap<ExprId, (ExprId, UnitContext)>,
    spread_sites: FxHashMap<ExprId, SpreadContainer>,
    unjudged_units: FxHashMap<ExprId, Vec<UnitSite>>,
    owner_file: baml_base::SourceFile,
    wf_scope_env:
        std::cell::OnceCell<rustc_hash::FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>>,
    overlap_aliases:
        std::cell::OnceCell<std::collections::HashMap<baml_type::DeclName, baml_type::Ty>>,
    validated_runtime_operands: rustc_hash::FxHashSet<ExprId>,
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

    fn metadata_key(&self, expr: ExprId) -> Option<ExprMetadataKey> {
        let scope = self.current_scope()?;
        let defaults_owner = matches!(self.owner, BodyOwnerId::ParameterDefaults(_));
        let metadata_scope = if defaults_owner && Some(scope) == self.owner_scope {
            ExprMetadataScope::ParameterDefault(scope)
        } else {
            ExprMetadataScope::Body(scope)
        };
        Some(ExprMetadataKey::new(metadata_scope, expr))
    }

    fn infer_expr_body(&mut self, body: &ExprBody) {
        self.register_property_shorthands(body);
        self.body_root = body.root_expr;
        if let Some(root) = body.root_expr {
            let return_ty = self.return_frame().expected.clone();
            match return_ty {
                Some(return_ty) if !return_ty.has_error() => {
                    self.check_expr(body, root, &return_ty);
                }
                Some(_) => {
                    self.infer_expr(body, root, &Expectation::Erroneous);
                }
                None => {
                    self.infer_expr(body, root, &Expectation::None);
                }
            }
        }
        self.check_tag_values(body);
        self.backfill_untyped_patterns(body);
    }

    fn backfill_untyped_patterns(&mut self, body: &ExprBody) {
        let unfilled: Vec<PatId> = body
            .patterns
            .iter()
            .map(|(pat_id, _)| pat_id)
            .filter(|pat_id| !self.result.type_of_pat.contains_key(pat_id))
            .collect();
        for pat_id in unfilled {
            let ty = self
                .pattern_ascription_ty(body, pat_id)
                .unwrap_or_else(Ty::error);
            self.result.type_of_pat.insert(pat_id, ty);
        }
    }

    fn register_property_shorthands(&mut self, body: &ExprBody) {
        for (_, expr) in body.exprs.iter() {
            if let Expr::Object { fields, .. } = expr {
                for field in fields {
                    if field.syntax == PropertySyntax::Shorthand {
                        self.property_shorthand_values
                            .insert(field.value, field.name.clone());
                    }
                }
            }
        }
    }

    fn check_expr(&mut self, body: &ExprBody, expr: ExprId, expected: &Ty) -> Ty {
        self.check_expr_fits(body, expr, expected).0
    }

    fn check_expr_fits(&mut self, body: &ExprBody, expr: ExprId, expected: &Ty) -> (Ty, bool) {
        let ty = self.infer_expr_with_hint(body, expr, Some(expected));
        let tail = value_tail(body, expr);
        if tail != expr {
            self.unit_positions.insert(expr, (tail, UnitContext::Block));
        }
        let fits = self.check_fits(expr, &ty, expected);
        (ty, fits)
    }

    fn infer_branch(&mut self, body: &ExprBody, branch: ExprId, expected: &Expectation) -> Ty {
        match expected.only_has_type() {
            Some(expected_ty) => {
                let (actual, fits) = self.check_expr_fits(body, branch, expected_ty);
                if fits { actual } else { expected_ty.clone() }
            }
            None => self.infer_expr(body, branch, expected),
        }
    }

    fn check_inferred(&mut self, expr: ExprId, ty: Ty, expected: &Ty) -> Ty {
        self.check_fits(expr, &ty, expected);
        ty
    }

    fn check_fits(&mut self, expr: ExprId, ty: &Ty, expected: &Ty) -> bool {
        let saved_anchor = self.obligation_anchor.replace(expr);
        let fits = self.sub(ty, expected);
        self.obligation_anchor = saved_anchor;
        if !fits {
            self.result
                .type_mismatches
                .insert(expr, (expected.clone(), ty.clone()));
        } else {
            if (expected.has_infer() || ty.has_infer()) && !ty.has_error() {
                self.journals
                    .provisional_checks
                    .push((expr, expected.clone(), ty.clone()));
            }
        }
        fits
    }

    fn infer_expr_with_hint(&mut self, body: &ExprBody, expr: ExprId, expected: Option<&Ty>) -> Ty {
        let expectation = expected
            .cloned()
            .map_or(Expectation::None, Expectation::has_type);
        self.infer_expr(body, expr, &expectation)
    }

    fn infer_throw(&mut self, body: &ExprBody, value: ExprId) {
        let expected = self
            .throws_channels
            .last()
            .and_then(|channel| channel.clause.closed().cloned());
        let thrown = self.infer_expr_with_hint(body, value, expected.as_ref());
        self.record_throw(value, &thrown);
    }

    fn infer_return(
        &mut self,
        body: &ExprBody,
        value: Option<ExprId>,
        at: crate::diagnostics::DiagnosticLocation,
    ) {
        match self.return_escape() {
            Some(frames::ReturnEscape::Defer) => {
                self.report(PendingDiag::DeferEscape {
                    at: at.clone(),
                    keyword: "return",
                });
            }
            Some(frames::ReturnEscape::Outside(context)) => {
                self.report(PendingDiag::ReturnOutsideFunctionBody {
                    at: at.clone(),
                    context,
                });
            }
            None => {}
        }
        let frame = self.return_frame();
        let (expected, floor) = (frame.expected.clone(), frame.scoped_bindings_floor);
        let returned = match value {
            Some(value) => {
                let context = expected.as_ref().filter(|expected| !expected.has_error());
                let expectation = match (&expected, context) {
                    (_, Some(context)) => Expectation::has_type(context.clone()),
                    (Some(_), None) => Expectation::Erroneous,
                    (None, None) => Expectation::None,
                };
                let ty = self.infer_expr(body, value, &expectation);
                let units = self.take_units(value);
                let ty = match self.frame_scoped_param(&ty, floor) {
                    Some(_) if expected.as_ref().is_some_and(Ty::has_error) => ty,
                    Some(escaped) => {
                        let context = context
                            .map(|context| self.table.resolve_completely(context))
                            .filter(|context| self.frame_scoped_param(context, floor).is_none());
                        self.publish_scoped_value(value, &escaped, &ty, context)
                    }
                    None => match context {
                        Some(context) => self.check_inferred(value, ty, context),
                        None => ty,
                    },
                };
                Returned { ty, units }
            }
            None => {
                let site = UnitSite {
                    at,
                    form: UnitSiteForm::BareReturn,
                };
                let verdict = self.unit_verdict(expected.as_ref());
                let (ty, unjudged) = self.settle_unit(site, verdict);
                if let Some(expected) = &expected
                    && !ty.has_error()
                {
                    self.sub(&ty, expected);
                }
                Returned {
                    ty,
                    units: unjudged.into_iter().collect(),
                }
            }
        };
        self.return_frame_mut().candidates.push(returned);
    }

    fn unit_verdict(&mut self, expected: Option<&Ty>) -> UnitVerdict {
        let Some(expected) = expected else {
            return UnitVerdict::Unjudged;
        };
        let expected = self.table.resolve_completely(expected);
        let expanded = if matches!(
            expected.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
        ) {
            self.expand_alias_ty(&expected)
        } else {
            expected.clone()
        };
        if matches!(expanded.kind(), InferTy::Error) {
            return UnitVerdict::Admitted;
        }
        if may_become_unit(&expanded) {
            UnitVerdict::Pending(expected)
        } else if self.cached_equivalent(&expected, &Ty::null()) {
            UnitVerdict::Admitted
        } else {
            UnitVerdict::Refused(expected)
        }
    }

    fn settle_unit(&mut self, site: UnitSite, verdict: UnitVerdict) -> (Ty, Option<UnitSite>) {
        match verdict {
            UnitVerdict::Admitted => (Ty::null(), None),
            UnitVerdict::Unjudged => (Ty::null(), Some(site)),
            UnitVerdict::Pending(expected) => {
                self.report(PendingDiag::ImplicitUnit {
                    site,
                    demand: UnitDemand::Expected(expected),
                });
                (Ty::null(), None)
            }
            UnitVerdict::Refused(expected) => {
                self.report(PendingDiag::ImplicitUnit {
                    site,
                    demand: UnitDemand::Expected(expected),
                });
                (Ty::error(), None)
            }
        }
    }

    fn implicit_unit(&mut self, expr: ExprId, form: UnitSiteForm, verdict: UnitVerdict) -> Ty {
        let site = UnitSite {
            at: crate::diagnostics::DiagnosticLocation::Expr(expr),
            form,
        };
        let (ty, unjudged) = self.settle_unit(site, verdict);
        if let Some(site) = unjudged {
            self.unjudged_units.insert(expr, vec![site]);
        }
        ty
    }

    fn take_units(&mut self, expr: ExprId) -> Vec<UnitSite> {
        self.unjudged_units.remove(&expr).unwrap_or_default()
    }

    fn join_units(
        &mut self,
        parts: Vec<(Ty, Vec<UnitSite>)>,
        expected: &Expectation,
    ) -> Vec<UnitSite> {
        let mut others = Vec::new();
        let mut sites = Vec::new();
        for (ty, units) in parts {
            if units.is_empty() {
                others.push(ty);
            } else {
                sites.extend(units);
            }
        }
        if sites.is_empty() {
            return sites;
        }
        let expected = match expected {
            Expectation::None => None,
            Expectation::HasType(expected) => Some(expected.clone()),
            Expectation::Discarded | Expectation::Erroneous => return Vec::new(),
        };
        let others = self.join(&others);
        let others = self.widen_fresh(&others);
        let resolved = self.table.resolve_completely(&others);
        let all_unit = !resolved.has_infer() && self.cached_subtype(&resolved, &Ty::null());
        if !all_unit {
            for site in &sites {
                self.report(PendingDiag::ImplicitUnit {
                    site: site.clone(),
                    demand: UnitDemand::Joined(others.clone()),
                });
            }
        }
        match expected {
            Some(expected) => {
                for site in sites {
                    self.report(PendingDiag::ImplicitUnit {
                        site,
                        demand: UnitDemand::Expected(expected.clone()),
                    });
                }
                Vec::new()
            }
            None if all_unit => sites,
            None => Vec::new(),
        }
    }

    fn is_unit_ty(&mut self, ty: &Ty) -> bool {
        let ty = self.table.resolve_completely(ty);
        !ty.has_infer() && !ty.has_error() && self.cached_equivalent(&ty, &Ty::null())
    }

    fn infer_if_branches(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        expected: &Expectation,
        enter: impl Fn(&mut Self, IfSide),
    ) -> Ty {
        let condition_diverges = self.diverges();
        let branch_expectation = expected.adjust_for_branches(&mut self.table);
        let base_flow = self.flow.clone();

        enter(self, IfSide::Then);
        self.set_diverges(Diverges::Maybe);
        let then_ty = match else_branch {
            Some(_) => self.infer_branch(body, then_branch, &branch_expectation),
            None => self.infer_lone_if(body, expr, then_branch, expected),
        };
        let then_diverges = self.diverges();
        let then_flow = std::mem::replace(&mut self.flow, base_flow.clone());
        let then_flow = (then_diverges == Diverges::Maybe).then_some(then_flow);

        enter(self, IfSide::Else);
        let Some(else_branch) = else_branch else {
            let else_flow = std::mem::replace(&mut self.flow, base_flow);
            self.set_diverges(condition_diverges);
            self.flow = self.merge_flows(else_flow, then_flow);
            return then_ty;
        };
        self.set_diverges(Diverges::Maybe);
        let else_ty = self.infer_branch(body, else_branch, &branch_expectation);
        let else_diverges = self.diverges();
        let else_flow = std::mem::replace(&mut self.flow, base_flow.clone());
        let else_flow = (else_diverges == Diverges::Maybe).then_some(else_flow);
        self.set_diverges(condition_diverges.or(then_diverges.and(else_diverges)));
        self.flow = self
            .merge_reaching(then_flow.into_iter().chain(else_flow).collect())
            .unwrap_or(base_flow);
        let parts = vec![
            (then_ty.clone(), self.take_units(then_branch)),
            (else_ty.clone(), self.take_units(else_branch)),
        ];
        let units = self.join_units(parts, expected);
        if !units.is_empty() {
            self.unjudged_units.insert(expr, units);
        }
        self.join(&[then_ty, else_ty])
    }

    fn infer_lone_if(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        branch: ExprId,
        expected: &Expectation,
    ) -> Ty {
        let verdict = match expected {
            Expectation::None | Expectation::HasType(_) => {
                self.unit_verdict(expected.only_has_type())
            }
            Expectation::Discarded | Expectation::Erroneous => {
                let branch_ty = self.infer_expr(body, branch, expected);
                return self.join(&[branch_ty, Ty::null()]);
            }
        };
        if let UnitVerdict::Refused(_) = verdict {
            self.infer_expr(body, branch, &Expectation::Erroneous);
            return self.implicit_unit(expr, UnitSiteForm::IfWithoutElse, verdict);
        }
        let unit = Ty::null();
        let ty = self.infer_expr(body, branch, &Expectation::HasType(unit.clone()));
        let context = match verdict {
            UnitVerdict::Admitted => UnitContext::IfWithoutElse,
            UnitVerdict::Unjudged | UnitVerdict::Pending(_) | UnitVerdict::Refused(_) => {
                UnitContext::UsedIfWithoutElse
            }
        };
        self.unit_positions
            .insert(branch, (value_tail(body, branch), context));
        if !self.check_fits(branch, &ty, &unit) {
            return Ty::error();
        }
        self.implicit_unit(expr, UnitSiteForm::IfWithoutElse, verdict)
    }

    fn probe(&mut self) -> ProbeCheckpoint {
        ProbeCheckpoint {
            table: self.table.snapshot(),
            journals: self.journals.mark(),
            type_mismatches: self.result.type_mismatches.len(),
        }
    }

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

    fn owner_function(&self) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        match self.owner {
            BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
                Some(function)
            }
            BodyOwnerId::Let(_) => None,
        }
    }

    fn global_initializer(&self) -> Option<baml_type::Name> {
        let BodyOwnerId::Let(binding) = self.owner else {
            return None;
        };
        let data = baml_compiler2_hir::item_data::let_data(self.db, binding);
        (data.origin == baml_compiler2_ast::LetOrigin::Source).then(|| data.name.clone())
    }

    fn suppressed(&self, what: Suppress) -> bool {
        self.suppressions.depth(what) > 0
    }

    fn with_suppressed<R>(&mut self, what: Suppress, f: impl FnOnce(&mut Self) -> R) -> R {
        *self.suppressions.depth_mut(what) += 1;
        let out = f(self);
        *self.suppressions.depth_mut(what) -= 1;
        out
    }

    fn report(&mut self, diag: PendingDiag<'db>) {
        self.journals.pending_diags.push(diag);
    }

    fn infer_expr(&mut self, body: &ExprBody, expr: ExprId, expected: &Expectation) -> Ty {
        let ty = match &body.exprs[expr] {
            Expr::Literal(lit) => Ty::intern(InferTy::Literal(lit.clone(), Freshness::Fresh)),
            Expr::Null => Ty::null(),
            Expr::ByteStringLiteral(_) => Ty::intern(InferTy::Uint8Array),
            Expr::Path(segments) => self.resolve_value_path(body, expr, segments, expected),
            Expr::Index { base, index } => {
                self.infer_index(body, expr, *base, *index, false, false)
            }
            Expr::Await { future } => self.infer_await(body, expr, *future),
            Expr::OptionalIndex { base, index } => {
                self.infer_index(body, expr, *base, *index, true, false)
            }
            Expr::Block { stmts, tail_expr } => {
                let type_scope = self.scoped_type_bindings.len();
                let entry_diverges = self.diverges();
                self.block_defer_writes.push(FxHashSet::default());
                let mut deferred_diverges = false;
                for stmt in stmts {
                    if let Stmt::Defer { body: deferred } = body.stmts[*stmt] {
                        let writes = self.assigned_bindings(body, deferred);
                        self.block_defer_writes
                            .last_mut()
                            .unwrap_or_else(|| unreachable!("pushed above"))
                            .extend(writes);
                    }
                    self.infer_stmt(body, *stmt);
                    if let Stmt::Defer { body: deferred } = body.stmts[*stmt] {
                        deferred_diverges |= self
                            .result
                            .type_of_expr
                            .get(&deferred)
                            .is_some_and(|ty| matches!(ty.kind(), InferTy::Never));
                    }
                }
                let ty = match tail_expr {
                    Some(tail) => {
                        let ty = self.infer_expr(body, *tail, expected);
                        let units = self.take_units(*tail);
                        if !units.is_empty() {
                            self.unjudged_units.insert(expr, units);
                        }
                        ty
                    }
                    None if deferred_diverges
                        || (self.diverges() == Diverges::Always
                            && entry_diverges == Diverges::Maybe) =>
                    {
                        Ty::never()
                    }
                    None => {
                        let last_value = stmts.last().and_then(|&last| match body.stmts[last] {
                            Stmt::Expr(value) => Some((last, value)),
                            _ => None,
                        });
                        let verdict = self.unit_verdict(expected.only_has_type());
                        self.implicit_unit(
                            expr,
                            UnitSiteForm::BlockWithoutTail { last_value },
                            verdict,
                        )
                    }
                };
                let deferred_writes = self
                    .block_defer_writes
                    .pop()
                    .unwrap_or_else(|| unreachable!("pushed above"));
                for binding in deferred_writes {
                    self.flow.remove(&binding);
                }
                let ty = if deferred_diverges {
                    self.set_diverges(Diverges::Always);
                    self.unjudged_units.remove(&expr);
                    Ty::never()
                } else {
                    ty
                };
                self.finish_scoped_type_bindings(body, type_scope, expr, *tail_expr, ty, expected)
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let (_, facts) = self.check_condition(body, *condition);
                self.infer_if_branches(
                    body,
                    expr,
                    *then_branch,
                    *else_branch,
                    expected,
                    |this, side| {
                        this.apply_facts(match side {
                            IfSide::Then => &facts.when_true,
                            IfSide::Else => &facts.when_false,
                        });
                    },
                )
            }
            Expr::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                let scrut_ty = self.infer_expr(body, *scrutinee, &Expectation::None);
                let scrut = self.scrutinee_demand(&scrut_ty);
                let outcome = self.lower_pattern(body, *pattern, &scrut);
                let binding = self.narrowable_binding(body, *scrutinee);
                self.infer_if_branches(
                    body,
                    expr,
                    *then_branch,
                    *else_branch,
                    expected,
                    |this, side| {
                        let Some(binding) = binding else {
                            return;
                        };
                        match side {
                            IfSide::Then => {
                                this.flow.insert(binding, outcome.matched_ty.clone());
                            }
                            IfSide::Else if outcome.consumes_matched => {
                                let residual = this.subtract_narrow(&scrut, &outcome.matched_ty);
                                this.flow.insert(binding, residual);
                            }
                            IfSide::Else => {}
                        }
                    },
                )
            }
            Expr::QualifiedPath { member, .. } => {
                let member = member.clone();
                self.qualified_path_value(expr, &member, OwnArgs::Fresh, Some(expr))
            }
            Expr::Upcast { base, .. } => {
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                let target =
                    if let Some(target_ref) = self.type_refs.upcast_targets.get(&expr).copied() {
                        let (lowered, diagnostics) = self.lower_body_type_ref_at(
                            target_ref,
                            crate::lower::TypePosition::Existential,
                            crate::lower::HolePolicy::Allowed,
                        );
                        self.queue_body_lowering_diagnostics(diagnostics);
                        self.check_body_type_ref_wf(target_ref, &lowered);
                        self.reject_expr_position_holes(&lowered, expr)
                    } else {
                        Ty::error()
                    };
                let target = self.expand_alias_ty(&target);
                if target.has_error() {
                    Ty::error()
                } else if !matches!(target.kind(), InferTy::Interface(..)) {
                    self.report(PendingDiag::QualifierNotInterface {
                        expr,
                        target: target.clone(),
                    });
                    Ty::error()
                } else {
                    let saved_anchor = self.obligation_anchor.replace(expr);
                    let fits = self.sub(&base_ty, &target);
                    self.obligation_anchor = saved_anchor;
                    if !fits {
                        self.report(PendingDiag::DoesNotImplement {
                            expr,
                            value: base_ty,
                            interface: target.clone(),
                            required_for: Vec::new(),
                        });
                    }
                    target
                }
            }
            Expr::GenericApply { base, .. } => {
                let (fn_ty, bound) = self.infer_callee(body, expr, *base);
                if bound { bind_receiver(fn_ty) } else { fn_ty }
            }
            Expr::Template { tag, segments } => match tag {
                baml_compiler2_ast::TemplateTag::Default { elaborated } => {
                    let segments = segments.clone();
                    let result = self.infer_expr(body, *elaborated, &Expectation::None);
                    self.check_template_interps_strict(&segments);
                    result
                }
                baml_compiler2_ast::TemplateTag::Custom { tag, body: flatten } => {
                    let tag_ty = self.infer_expr(body, *tag, &Expectation::None);
                    let resolved = self.table.resolve_completely(&tag_ty);
                    let tag_name = match &body.exprs[*tag] {
                        Expr::Path(segments) => segments.last().cloned(),
                        _ => None,
                    }
                    .unwrap_or_else(|| baml_type::Name::new("<tag>"));
                    let (result, template_params) = match resolved.kind() {
                        InferTy::Function { params, ret, .. } => {
                            let func = match self.result.member_resolutions.get(tag) {
                                Some(MemberResolution::Free {
                                    func: DeclRef::Source(func),
                                }) => Some(*func),
                                _ => None,
                            };
                            let is_tagged = func.is_some_and(|func| {
                                baml_compiler2_hir::item_data::function_data(self.db, func)
                                    .is_tagged_template_tag
                            });
                            let body_param_ok = params.first().is_some_and(|param| {
                                param.name.as_ref().is_some_and(|n| n.as_str() == "body")
                                    && matches!(
                                        param.ty.kind(),
                                        InferTy::Function { ret: body_ret, .. }
                                            if matches!(
                                                body_ret.kind(),
                                                InferTy::Class(qtn, _)
                                                    if qtn.is_lang_root_type(self.lang(), baml_base::LangPackage::Baml, "TaggedString")
                                            )
                                    )
                            });
                            if !is_tagged {
                                self.report(PendingDiag::TaggedTagInvalid {
                                    at: *tag,
                                    name: tag_name,
                                    func,
                                    kind: TaggedTagIssue::NotMarked,
                                });
                                (Ty::error(), FxHashMap::default())
                            } else if !body_param_ok {
                                self.report(PendingDiag::TaggedTagInvalid {
                                    at: *tag,
                                    name: tag_name,
                                    func,
                                    kind: TaggedTagIssue::BadBodyParam,
                                });
                                (Ty::error(), FxHashMap::default())
                            } else {
                                let mut template_params = FxHashMap::default();
                                if let Some(first) = params.first()
                                    && let InferTy::Function {
                                        params: body_params,
                                        ..
                                    } = first.ty.kind()
                                {
                                    for param in body_params {
                                        if let Some(name) = &param.name {
                                            template_params.insert(name.clone(), param.ty.clone());
                                        }
                                    }
                                }
                                (ret.clone(), template_params)
                            }
                        }
                        _ if resolved.has_error() => (Ty::error(), FxHashMap::default()),
                        _ => {
                            self.report(PendingDiag::TaggedTagInvalid {
                                at: *tag,
                                name: tag_name,
                                func: None,
                                kind: TaggedTagIssue::NotAFunction,
                            });
                            (Ty::error(), FxHashMap::default())
                        }
                    };
                    self.enter_frame(FrameKind::Template {
                        params: template_params,
                    });
                    self.throws_channels.push(ThrowsChannel::default());
                    self.infer_expr(body, *flatten, &Expectation::None);
                    self.throws_channels.pop();
                    self.leave_frame();
                    result
                }
            },
            Expr::Array { elements } => {
                let expected_element = self.expected_list_element(expected);
                match expected_element {
                    Some(element_ty) => {
                        for element in elements {
                            match *element {
                                ArrayExprElement::Item(item) => {
                                    self.check_expr(body, item, &element_ty);
                                }
                                ArrayExprElement::Spread(operand) => {
                                    if let Some(source) = self.infer_list_spread(body, operand) {
                                        self.check_spread_part(
                                            operand,
                                            &source,
                                            &element_ty,
                                            SpreadContainer::List,
                                        );
                                    }
                                }
                            }
                        }
                        Ty::list(element_ty)
                    }
                    None if elements.is_empty() => {
                        self.untyped_empty_container_ty(expr, Ty::list)
                    }
                    None => {
                        let joined: Vec<Ty> = elements
                            .iter()
                            .map(|element| {
                                let ty = match *element {
                                    ArrayExprElement::Item(item) => {
                                        self.infer_expr(body, item, &Expectation::None)
                                    }
                                    ArrayExprElement::Spread(operand) => self
                                        .infer_list_spread(body, operand)
                                        .unwrap_or_else(Ty::error),
                                };
                                self.widen_fresh(&ty)
                            })
                            .collect();
                        let parts = elements
                            .iter()
                            .zip(&joined)
                            .map(|(element, ty)| {
                                let units = match *element {
                                    ArrayExprElement::Item(item) => self.take_units(item),
                                    ArrayExprElement::Spread(_) => Vec::new(),
                                };
                                (ty.clone(), units)
                            })
                            .collect();
                        self.join_units(parts, &Expectation::None);
                        let (ground, open): (Vec<Ty>, Vec<Ty>) = joined
                            .iter()
                            .cloned()
                            .partition(|ty| !self.table.resolve_completely(ty).has_infer());
                        if !ground.is_empty() && !open.is_empty() {
                            let evidence = self.join(&ground);
                            for ty in &open {
                                self.sub(ty, &evidence);
                            }
                        }
                        Ty::list(self.union_of(&joined))
                    }
                }
            }
            Expr::Tuple { elements } => {
                match self.expected_tuple_elements(expected, elements.len()) {
                    Some(slots) => {
                        for (element, slot) in elements.iter().zip(&slots) {
                            self.check_expr(body, *element, slot);
                        }
                        Ty::tuple(slots)
                    }
                    None => {
                        let element_tys: Vec<Ty> = elements
                            .iter()
                            .map(|element| {
                                let ty = self.infer_expr(body, *element, &Expectation::None);
                                self.widen_fresh(&ty)
                            })
                            .collect();
                        Ty::tuple(element_tys)
                    }
                }
            }
            Expr::Map { members } => {
                let expected_entry = self.expected_map_entry(expected);
                if let Some((key_ty, value_ty)) = expected_entry {
                    for member in members {
                        match member {
                            MapExprMember::Entry(entry) => {
                                self.check_expr(body, entry.key, &key_ty);
                                self.check_expr(body, entry.value, &value_ty);
                            }
                            MapExprMember::Spread(operand) => {
                                if let Some((key, value)) = self.infer_map_spread(body, *operand) {
                                    if self.check_spread_part(
                                        *operand,
                                        &key,
                                        &key_ty,
                                        SpreadContainer::Map,
                                    ) {
                                        self.check_spread_part(
                                            *operand,
                                            &value,
                                            &value_ty,
                                            SpreadContainer::Map,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    Ty::intern(InferTy::Map {
                        key: key_ty,
                        value: value_ty,
                    })
                } else if members.is_empty() {
                    let key = self.table.new_var_ty_of(unify::VarPolicy::MapKeySlot);
                    self.untyped_empty_container_ty(expr, |value| {
                        Ty::intern(InferTy::Map { key, value })
                    })
                } else {
                    let (keys, values): (Vec<Ty>, Vec<Ty>) = members
                        .iter()
                        .map(|member| {
                            let (key_ty, value_ty) = match member {
                                MapExprMember::Entry(entry) => (
                                    self.infer_expr(body, entry.key, &Expectation::None),
                                    self.infer_expr(body, entry.value, &Expectation::None),
                                ),
                                MapExprMember::Spread(operand) => self
                                    .infer_map_spread(body, *operand)
                                    .unwrap_or_else(|| (Ty::error(), Ty::error())),
                            };
                            (self.widen_fresh(&key_ty), self.widen_fresh(&value_ty))
                        })
                        .unzip();
                    let key_parts = members
                        .iter()
                        .zip(&keys)
                        .map(|(member, ty)| {
                            let units = match member {
                                MapExprMember::Entry(entry) => self.take_units(entry.key),
                                MapExprMember::Spread(_) => Vec::new(),
                            };
                            (ty.clone(), units)
                        })
                        .collect();
                    self.join_units(key_parts, &Expectation::None);
                    let value_parts = members
                        .iter()
                        .zip(&values)
                        .map(|(member, ty)| {
                            let units = match member {
                                MapExprMember::Entry(entry) => self.take_units(entry.value),
                                MapExprMember::Spread(_) => Vec::new(),
                            };
                            (ty.clone(), units)
                        })
                        .collect();
                    self.join_units(value_parts, &Expectation::None);
                    Ty::intern(InferTy::Map {
                        key: self.union_of(&keys),
                        value: self.union_of(&values),
                    })
                }
            }
            Expr::Return { value } => {
                self.infer_return(
                    body,
                    *value,
                    crate::diagnostics::DiagnosticLocation::Expr(expr),
                );
                self.set_diverges(Diverges::Always);
                Ty::never()
            }
            Expr::Throw { value } => {
                self.infer_throw(body, *value);
                self.set_diverges(Diverges::Always);
                Ty::never()
            }
            Expr::Binary { op, lhs, rhs } => {
                self.infer_binary(body, expr, expected, *op, *lhs, *rhs)
            }
            Expr::Unary { op, expr: operand } => self.infer_unary(body, *op, *operand),
            Expr::Call { callee, args, .. } => self.infer_call(body, expr, *callee, args),
            Expr::Object {
                type_name,
                fields,
                spreads,
                ..
            } => self.infer_object(body, expr, expected, type_name, fields, spreads),
            Expr::MemberAccess { base, member } => {
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                self.field_access(expr, &base_ty, member)
            }
            Expr::OptionalChain { expr: inner } => {
                self.chains.push(ChainFrame::default());
                let ty = self.infer_expr(body, *inner, &Expectation::None);
                let ChainFrame { nullable, skip } = self
                    .chains
                    .pop()
                    .unwrap_or_else(|| unreachable!("pushed above"));
                let skip = skip.unwrap_or_else(|| {
                    unreachable!("an `OptionalChain` wraps at least one `?.` link")
                });
                let reassigned = self.assigned_bindings(body, *inner);
                self.rejoin_skipped(skip, &reassigned);
                if nullable {
                    self.union_of(&[ty, Ty::null()])
                } else {
                    ty
                }
            }
            Expr::OptionalMemberAccess { base, member } => {
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                self.check_needless_chain(body, expr, *base, &base_ty);
                let nonnull = self.peel_chain_null(expr, &base_ty);
                self.field_access(expr, &nonnull, member)
            }
            Expr::OptionalCall { callee, args } => {
                let callee_ty = self.with_suppressed(Suppress::OptionalCallee, |this| {
                    this.infer_expr(body, *callee, &Expectation::None)
                });
                self.report_mounted_reserved_call(expr, *callee);
                self.check_needless_chain(body, expr, *callee, &callee_ty);
                let nonnull = self.peel_chain_null(expr, &callee_ty);
                let args = args.clone();
                self.check_call_args(body, expr, *callee, &nonnull, false, &args)
            }
            Expr::Lambda(def) => self.infer_lambda(body, expr, def, expected),
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let arms = arms.clone();
                self.infer_match(body, expr, *scrutinee, &arms, expected)
            }
            Expr::Is { scrutinee, pattern } => {
                self.infer_is(body, *scrutinee, *pattern, TestPosition::Value)
                    .0
            }
            Expr::Catch { base, clause } => {
                let clause = clause.clone();
                self.infer_catch(body, expr, *base, &clause, expected)
            }
            Expr::Missing => {
                let mut children = Vec::new();
                body.expr_children(expr, &mut children);
                for node in children {
                    match node {
                        BodyNode::Expr(child) => {
                            self.infer_expr(body, child, &Expectation::None);
                        }
                        BodyNode::Stmt(child) => self.infer_stmt(body, child),
                    }
                }
                Ty::error()
            }
        };
        let resolved = self.table.resolve_completely(&ty);
        let is_never = matches!(resolved.kind(), InferTy::Never)
            || (matches!(
                resolved.kind(),
                InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..)
            ) && {
                let expanded = self.expand_alias_ty(&resolved);
                matches!(expanded.kind(), InferTy::Never)
                    || (!expanded.has_error()
                        && matches!(expanded.kind(), InferTy::Union(..))
                        && ClosedTy::try_from(&expanded).is_ok_and(|closed| {
                            matches!(
                                self.canonical_cache
                                    .normalize(&closed, &self.facts)
                                    .as_ty()
                                    .kind(),
                                InferTy::Never
                            )
                        }))
            });
        if is_never {
            self.set_diverges(Diverges::Always);
        }
        self.report_unspecialized_generic_method_value(body, expr, expected, &ty);
        self.result.type_of_expr.insert(expr, ty.clone());
        ty
    }

    fn infer_stmt(&mut self, body: &ExprBody, stmt: StmtId) {
        match &body.stmts[stmt] {
            Stmt::Expr(expr) => {
                self.infer_expr(body, *expr, &Expectation::Discarded);
            }
            Stmt::TypeBinding {
                name,
                operand,
                bounds,
                else_branch,
            } => {
                if !bounds.is_empty() && else_branch.is_none() {
                    self.report(PendingDiag::BoundedLetTypeRequiresElse {
                        stmt,
                        name: name.clone(),
                    });
                }
                self.bind_scoped_type(body, stmt, name.clone(), *operand, *else_branch);
            }
            Stmt::Let {
                pattern,
                initializer,
                else_branch,
                ..
            } => {
                self.infer_let(body, *pattern, *initializer, *else_branch);
            }
            Stmt::Return(value) => {
                self.infer_return(
                    body,
                    *value,
                    crate::diagnostics::DiagnosticLocation::Stmt(stmt),
                );
                self.set_diverges(Diverges::Always);
            }
            Stmt::Throw { value } => {
                self.infer_throw(body, *value);
                self.set_diverges(Diverges::Always);
            }
            Stmt::Break | Stmt::Continue => {
                let edge = if matches!(body.stmts[stmt], Stmt::Break) {
                    flow::LoopEdge::Break
                } else {
                    flow::LoopEdge::Continue
                };
                let rejected = match self.loop_control_escape() {
                    Some(frames::LoopControlEscape::Defer) => Some(PendingDiag::DeferEscape {
                        at: crate::diagnostics::DiagnosticLocation::Stmt(stmt),
                        keyword: edge.keyword(),
                    }),
                    Some(frames::LoopControlEscape::OutsideLoop(barrier)) => {
                        Some(PendingDiag::LoopControlOutsideLoop {
                            stmt,
                            keyword: edge.keyword(),
                            barrier,
                        })
                    }
                    None => self
                        .loop_header()
                        .map(|slot| PendingDiag::LoopControlInLoopHeader {
                            stmt,
                            keyword: edge.keyword(),
                            slot,
                        }),
                };
                match rejected {
                    Some(diag) => {
                        self.report(diag);
                        self.loop_verdicts.rejected_jumps.insert(stmt);
                        self.mark_rejected_jump();
                    }
                    None => self.record_loop_edge(edge),
                }
                self.set_diverges(Diverges::Always);
            }
            Stmt::Defer { body: defer_body } => {
                let saved_flow = std::mem::take(&mut self.flow);
                self.enter_frame(FrameKind::Defer);
                self.infer_expr(body, *defer_body, &Expectation::Discarded);
                self.leave_frame();
                self.flow = saved_flow;
            }
            Stmt::Assign { target, value } => {
                self.infer_assign(body, *target, *value, None);
            }
            Stmt::AssignOp { target, op, value } => {
                self.infer_assign(body, *target, *value, Some(*op));
            }
            Stmt::While {
                condition,
                body: loop_body,
                after,
                ..
            } => {
                let writes = self.assigned_bindings_in(
                    body,
                    [BodyNode::Expr(*condition), BodyNode::Expr(*loop_body)]
                        .into_iter()
                        .chain(after.map(BodyNode::Stmt)),
                );
                for binding in writes {
                    self.flow.remove(&binding);
                }
                self.enter_loop();
                self.set_loop_header(Some(LoopHeaderSlot::WhileCondition));
                let (_, facts) = self.check_condition(body, *condition);
                self.set_loop_header(None);
                let header_completes = self.diverges() == Diverges::Maybe;
                let header_flow = self.flow.clone();
                self.apply_facts(&facts.when_true);
                self.infer_expr(body, *loop_body, &Expectation::Discarded);
                if let Some(after) = after {
                    let mut reaching = self.take_continues();
                    if self.diverges() == Diverges::Maybe {
                        reaching.push(self.flow.clone());
                    }
                    match self.merge_reaching(reaching) {
                        Some(flow) => {
                            self.flow = flow;
                            self.set_diverges(Diverges::Maybe);
                        }
                        None => self.set_diverges(Diverges::Always),
                    }
                    self.set_loop_header(Some(LoopHeaderSlot::ForUpdate));
                    self.infer_stmt(body, *after);
                    self.set_loop_header(None);
                }
                let frame = self.leave_loop();
                let mut exits = frame.breaks;
                if header_completes && !self.condition_is_statically_true(body, *condition) {
                    let mut false_edge = header_flow.clone();
                    false_edge.extend(facts.when_false);
                    exits.push(false_edge);
                }
                match self.merge_reaching(exits) {
                    Some(flow) => {
                        self.flow = flow;
                        self.set_diverges(Diverges::Maybe);
                    }
                    None if frame.has_rejected_jump => {
                        self.flow = header_flow;
                        self.set_diverges(Diverges::Maybe);
                    }
                    None => {
                        self.loop_verdicts.diverging_loops.insert(stmt);
                        self.flow = header_flow;
                        self.set_diverges(Diverges::Always);
                    }
                }
            }
            Stmt::WhileLet {
                pattern,
                scrutinee,
                body: loop_body,
            } => {
                let writes = self.assigned_bindings_in(
                    body,
                    [BodyNode::Expr(*scrutinee), BodyNode::Expr(*loop_body)],
                );
                for binding in writes {
                    self.flow.remove(&binding);
                }
                self.enter_loop();
                self.set_loop_header(Some(LoopHeaderSlot::WhileLetScrutinee));
                let scrut_ty = self.infer_expr(body, *scrutinee, &Expectation::None);
                self.set_loop_header(None);
                let scrut = self.scrutinee_demand(&scrut_ty);
                let outcome = self.lower_pattern(body, *pattern, &scrut);
                let header_completes = self.diverges() == Diverges::Maybe;
                let header_flow = self.flow.clone();
                let mut miss_edge = header_flow.clone();
                if let Some(binding) = self.narrowable_binding(body, *scrutinee) {
                    if outcome.consumes_matched {
                        let residual = self.subtract_narrow(&scrut, &outcome.matched_ty);
                        miss_edge.insert(binding, residual);
                    }
                    self.flow.insert(binding, outcome.matched_ty);
                }
                self.infer_expr(body, *loop_body, &Expectation::Discarded);
                let frame = self.leave_loop();
                let mut exits = frame.breaks;
                if header_completes {
                    exits.push(miss_edge);
                }
                match self.merge_reaching(exits) {
                    Some(flow) => {
                        self.flow = flow;
                        self.set_diverges(Diverges::Maybe);
                    }
                    None if frame.has_rejected_jump => {
                        self.flow = header_flow;
                        self.set_diverges(Diverges::Maybe);
                    }
                    None => {
                        self.loop_verdicts.diverging_loops.insert(stmt);
                        self.flow = header_flow;
                        self.set_diverges(Diverges::Always);
                    }
                }
            }
            Stmt::For {
                binding,
                collection,
                body: loop_body,
            } => {
                let collection_ty = self.infer_expr(body, *collection, &Expectation::None);
                let resolved = self.table.resolve_completely(&collection_ty);
                let collection_ty = self.matrix_scrut(&resolved);
                let element = match collection_ty.kind() {
                    InferTy::List(element) => element.clone(),
                    InferTy::Never => Ty::never(),
                    _ => self.iteration_item(&collection_ty, *collection),
                };
                let outcome = self.lower_pattern(body, *binding, &element);
                if !outcome.covers_type
                    && !outcome.matched_ty.has_error()
                    && !element.has_error()
                    && !element.has_infer()
                {
                    self.report(PendingDiag::RefutableLet {
                        pat: *binding,
                        context: crate::diagnostics::IrrefutableContextKind::ForLet,
                    });
                }
                let saved = self.diverges();
                let entry_edge = (self.diverges() == Diverges::Maybe).then(|| self.flow.clone());
                for havoced in self.assigned_bindings(body, *loop_body) {
                    self.flow.remove(&havoced);
                }
                self.enter_loop();
                self.infer_expr(body, *loop_body, &Expectation::Discarded);
                let body_end = (self.diverges() == Diverges::Maybe).then(|| self.flow.clone());
                let frame = self.leave_loop();
                let exits = entry_edge
                    .into_iter()
                    .chain(body_end)
                    .chain(frame.continues)
                    .chain(frame.breaks)
                    .collect();
                match self.merge_reaching(exits) {
                    Some(flow) => {
                        self.flow = flow;
                        self.set_diverges(saved);
                    }
                    None => self.set_diverges(Diverges::Always),
                }
            }
            _ => {
                let mut children = Vec::new();
                body.stmt_children(stmt, &mut children);
                for node in children {
                    match node {
                        BodyNode::Expr(child) => {
                            self.infer_expr(body, child, &Expectation::None);
                        }
                        BodyNode::Stmt(child) => self.infer_stmt(body, child),
                    }
                }
            }
        }
    }

    fn condition_is_statically_true(&mut self, body: &ExprBody, condition: ExprId) -> bool {
        reachability::static_condition(
            body,
            &mut |expr| {
                self.result
                    .type_of_expr
                    .get(&expr)
                    .map(|ty| self.table.resolve_completely(ty))
            },
            condition,
        ) == Some(true)
    }

    fn bind_scoped_type(
        &mut self,
        body: &ExprBody,
        stmt: StmtId,
        name: baml_type::Name,
        operand: ExprId,
        else_branch: Option<ExprId>,
    ) {
        self.validate_runtime_type_operand(body, operand);
        let bounds = self.scoped_type_bounds(stmt);
        self.finish_let_else(body, else_branch);
        let index = stmt.into_raw().into_u32();
        debug_assert_eq!(
            index & SCOPED_PARAM_BIT,
            0,
            "a body's statement arena stays below the scoped-parameter bit"
        );
        let binding = ScopedTypeBinding {
            name: name.clone(),
            parameter: baml_type::ParamTy::new(SCOPED_PARAM_BIT | index, name),
            operand,
            bounds,
        };
        if !binding.bounds.is_empty() {
            self.facts
                .add_bounds(binding.parameter.clone(), binding.bounds.clone());
            self.lower
                .add_bounds(binding.parameter.clone(), binding.bounds.clone());
        }
        self.result.type_bindings.insert(stmt, binding.clone());
        self.table.bind_scoped_param(&binding.parameter);
        self.scoped_type_bindings.push(binding);
    }

    fn scoped_type_bounds(&mut self, stmt: StmtId) -> Vec<baml_type::Interface> {
        let Some(type_refs) = self.type_refs.stmt_type_binding_bounds.get(&stmt).cloned() else {
            return Vec::new();
        };
        let mut bounds = Vec::with_capacity(type_refs.len());
        for type_ref in type_refs.iter().copied() {
            let (lowered, diagnostics) = self.lower_body_type_ref_at(
                type_ref,
                crate::lower::TypePosition::ConstraintHead,
                crate::lower::HolePolicy::Forbidden(crate::lower::NoInferReason::TypeBinding),
            );
            self.queue_body_lowering_diagnostics(diagnostics);
            let diagnosed = lowered.contains_error();
            let lowered = crate::lower::reject_holes(&lowered);
            match lowered.as_interface() {
                Some(bound)
                    if bound.name.is_lang_root_type(
                        self.lang(),
                        baml_base::LangPackage::Reflect,
                        "AnyFunction",
                    ) =>
                {
                    self.report(PendingDiag::AnnotWf {
                        type_ref,
                        error: crate::diagnostics::TirTypeError::BuiltinInterfaceNotABound {
                            interface: bound.name,
                        },
                    });
                }
                Some(bound) => bounds.push(bound),
                None if diagnosed => {}
                None => self.report(PendingDiag::AnnotWf {
                    type_ref,
                    error: crate::diagnostics::TirTypeError::GenericBoundNotInterface {
                        bound: lowered,
                    },
                }),
            }
        }
        bounds
    }

    fn finish_scoped_type_bindings(
        &mut self,
        body: &ExprBody,
        checkpoint: usize,
        block: ExprId,
        tail: Option<ExprId>,
        block_ty: Ty,
        expected: &Expectation,
    ) -> Ty {
        if self.scoped_type_bindings.len() == checkpoint {
            return block_ty;
        }
        let outer_universe = u32::try_from(checkpoint)
            .unwrap_or_else(|_| unreachable!("a body's open scoped bindings fit in u32"));
        let at = tail.unwrap_or(block);
        let closing: Vec<baml_type::ParamTy> = self.scoped_type_bindings[checkpoint..]
            .iter()
            .map(|binding| binding.parameter.clone())
            .collect();
        self.generalize_closing_scope(outer_universe, &closing, at);
        for (param, value) in std::mem::take(&mut self.journals.anchorless_escapes) {
            if closing.contains(&param) {
                self.report_scoped_type_escape(at, &param, &value, ScopedTypeEscapeKind::Inferred);
            } else {
                self.journals.anchorless_escapes.push((param, value));
            }
        }
        self.scoped_type_bindings.truncate(checkpoint);
        self.table.close_scopes_to(outer_universe);
        let narrowed: Vec<(BindingId, Ty)> = self
            .flow
            .iter()
            .filter(|(_, ty)| ty.has_typevar() || ty.has_infer())
            .map(|(binding, ty)| (*binding, ty.clone()))
            .collect();
        for (binding, ty) in narrowed {
            if self.escaping_scoped_param(&ty).is_some() {
                self.flow.remove(&binding);
            }
        }
        let Some(escaped) = self.escaping_scoped_param(&block_ty) else {
            return block_ty;
        };
        match expected {
            Expectation::Discarded => Ty::intern(InferTy::Unknown),
            Expectation::HasType(context) => {
                let context = self.table.resolve_completely(context);
                if let Some(tail) = tail
                    && self.is_unit_ty(&context)
                {
                    self.unit_positions
                        .insert(tail, (value_tail(body, tail), UnitContext::Block));
                    self.check_fits(tail, &block_ty, &context);
                    return Ty::error();
                }
                let context = self
                    .escaping_scoped_param(&context)
                    .is_none()
                    .then_some(context);
                self.publish_scoped_value(at, &escaped, &block_ty, context)
            }
            Expectation::None => self.publish_scoped_value(at, &escaped, &block_ty, None),
            Expectation::Erroneous => Ty::error(),
        }
    }

    fn publish_scoped_value(
        &mut self,
        at: ExprId,
        escaped: &baml_type::ParamTy,
        value: &Ty,
        context: Option<Ty>,
    ) -> Ty {
        if let Some(context) = context
            && !context.has_infer()
        {
            let saved_anchor = self.obligation_anchor.replace(at);
            let fits = self.sub(value, &context);
            self.obligation_anchor = saved_anchor;
            if fits {
                return context;
            }
        }
        self.report_scoped_type_escape(at, escaped, value, ScopedTypeEscapeKind::Value)
    }

    fn frame_scoped_param(&mut self, ty: &Ty, floor: usize) -> Option<baml_type::ParamTy> {
        debug_assert!(floor <= self.scoped_type_bindings.len());
        let ty = self.table.resolve_completely(ty);
        let mut escaped = None;
        scoped_params_in(&ty, &mut |param| {
            if escaped.is_none()
                && self.scoped_type_bindings[floor..]
                    .iter()
                    .any(|binding| &binding.parameter == param)
            {
                escaped = Some(param.clone());
            }
        });
        escaped
    }

    fn generalize_closing_scope(
        &mut self,
        outer_universe: u32,
        closing: &[baml_type::ParamTy],
        at: ExprId,
    ) {
        loop {
            let mut progressed = false;
            for var in self.table.unsolved_vars_deeper_than(outer_universe) {
                let bounds = self.table.var_bounds(var);
                let decides_a_closing_param = bounds
                    .lowers
                    .iter()
                    .chain(bounds.uppers.iter())
                    .any(|bound| self.closing_param_in(&bound.ty, closing).is_some());
                if decides_a_closing_param && self.try_solve_bounded_var(var, &bounds) {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        for var in self.table.unsolved_vars_deeper_than(outer_universe) {
            self.table.demote_to(var, outer_universe);
        }
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            let escaped = bounds
                .lowers
                .iter()
                .chain(bounds.uppers.iter())
                .find_map(|bound| {
                    self.table
                        .escaping_scoped_param(var, &bound.ty)
                        .map(|param| (param, bound.clone()))
                });
            let Some((param, bound)) = escaped else {
                continue;
            };
            let value = self.table.resolve_completely(&bound.ty);
            self.report_scoped_type_escape(
                bound.anchor.unwrap_or(at),
                &param,
                &value,
                ScopedTypeEscapeKind::Inferred,
            );
            self.refuse_with_error_fill(var);
        }
    }

    fn closing_param_in(
        &mut self,
        ty: &Ty,
        closing: &[baml_type::ParamTy],
    ) -> Option<baml_type::ParamTy> {
        let ty = self.table.resolve_completely(ty);
        let mut found = None;
        scoped_params_in(&ty, &mut |param| {
            if found.is_none() && closing.contains(param) {
                found = Some(param.clone());
            }
        });
        found
    }

    fn escaping_scoped_param(&mut self, ty: &Ty) -> Option<baml_type::ParamTy> {
        let ty = self.table.resolve_completely(ty);
        let mut escaped = None;
        scoped_params_in(&ty, &mut |param| {
            if escaped.is_none()
                && !self
                    .scoped_type_bindings
                    .iter()
                    .any(|binding| &binding.parameter == param)
            {
                escaped = Some(param.clone());
            }
        });
        escaped
    }

    fn refuse_with_error_fill(&mut self, var: baml_type::interned::InferVar) {
        self.table.solve(var, Ty::error());
    }

    fn report_scoped_type_escape(
        &mut self,
        at: ExprId,
        param: &baml_type::ParamTy,
        value: &Ty,
        kind: ScopedTypeEscapeKind,
    ) -> Ty {
        self.report(PendingDiag::ScopedTypeEscapesBlock {
            at,
            name: param.name().clone(),
            value: value.clone(),
            kind,
        });
        Ty::error()
    }

    fn drop_escaping_effects(
        &mut self,
        channel: Vec<(ExprId, Ty)>,
        declared: Option<&Ty>,
    ) -> Vec<(ExprId, Ty)> {
        let mut kept = Vec::with_capacity(channel.len());
        for (at, contribution) in channel {
            let Some(param) = self.escaping_scoped_param(&contribution) else {
                kept.push((at, contribution));
                continue;
            };
            if let Some(declared) = declared
                && self.declared_name_publishes(&contribution, declared)
            {
                continue;
            }
            self.report_scoped_type_escape(
                at,
                &param,
                &contribution,
                ScopedTypeEscapeKind::Thrown { relaxation: None },
            );
            let members = match self.table.resolve_completely(&contribution).kind() {
                InferTy::Union(members) => members.to_vec(),
                _ => continue,
            };
            let publishable: Vec<Ty> = members
                .into_iter()
                .filter(|member| self.escaping_scoped_param(member).is_none())
                .collect();
            if !publishable.is_empty() {
                let publishable = self.union_of(&publishable);
                kept.push((at, publishable));
            }
        }
        kept
    }

    fn declared_name_publishes(&mut self, contribution: &Ty, declared: &Ty) -> bool {
        let contribution = self.table.resolve_completely(contribution);
        if contribution.has_infer() {
            return false;
        }
        let declared = self.table.resolve_completely(declared);
        let named = match declared.kind() {
            InferTy::Union(members) => {
                let named: Vec<Ty> = members
                    .iter()
                    .filter(|member| !member.has_infer())
                    .cloned()
                    .collect();
                if named.is_empty() {
                    return false;
                }
                self.union_of(&named)
            }
            _ => declared,
        };
        !named.has_infer() && !named.has_error() && self.cached_subtype(&contribution, &named)
    }

    fn scoped_type_params(&self) -> Vec<baml_type::ParamTy> {
        self.scoped_type_bindings
            .iter()
            .map(|binding| binding.parameter.clone())
            .collect()
    }

    fn scoped_type_param_heads(&self, head: PathHead, segments: &[baml_type::Name]) -> bool {
        match head {
            PathHead::Lang(_) => false,
            PathHead::Package(_) | PathHead::Plain => segments.first().is_some_and(|name| {
                self.scoped_type_param(name).is_some() || self.lower.lexical_generic(name).is_some()
            }),
        }
    }

    fn scoped_type_param(&self, name: &baml_type::Name) -> Option<&baml_type::ParamTy> {
        self.scoped_type_bindings
            .iter()
            .rev()
            .find(|binding| &binding.name == name)
            .map(|binding| &binding.parameter)
    }

    fn lower_scoped_type_ref_at(
        &mut self,
        store: &baml_compiler2_hir::type_ref::TypeRefStore,
        type_ref: baml_compiler2_hir::type_ref::TypeRefId,
        position: crate::lower::TypePosition,
        holes: crate::lower::HolePolicy,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        self.lower.lower_type_ref_with_overlay_and_diagnostics(
            store,
            type_ref,
            position,
            &self.scoped_type_params(),
            holes,
        )
    }

    fn queue_body_lowering_diagnostics(&mut self, diagnostics: Vec<crate::lower::LoweringDiag>) {
        self.journals
            .pending_diags
            .extend(
                diagnostics
                    .into_iter()
                    .map(|diagnostic| PendingDiag::BodyAnnot {
                        type_ref: self.type_refs.diagnostic_id(diagnostic.type_ref),
                        kind: diagnostic.kind,
                    }),
            );
    }

    fn lower_body_type_ref_at(
        &mut self,
        type_ref: BodyTypeRefId,
        position: crate::lower::TypePosition,
        holes: crate::lower::HolePolicy,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        let type_refs = Arc::clone(&self.type_refs);
        self.lower_scoped_type_ref_at(
            &type_refs.store,
            type_refs.raw_id(type_ref),
            position,
            holes,
        )
    }

    fn lower_body_annotation_type_ref(
        &mut self,
        type_ref: BodyTypeRefId,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        let type_refs = Arc::clone(&self.type_refs);
        self.lower.lower_body_annotation_type_ref(
            &type_refs.store,
            type_refs.raw_id(type_ref),
            &self.scoped_type_params(),
        )
    }

    fn lower_scoped_type_path(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> baml_type::LoweringTy {
        self.lower
            .lower_type_path_with_overlay(head, segments, &self.scoped_type_params())
    }

    fn infer_let(
        &mut self,
        body: &ExprBody,
        pattern: PatId,
        initializer: Option<ExprId>,
        else_branch: Option<ExprId>,
    ) {
        if else_branch.is_some() {
            self.infer_let_destructure(body, pattern, initializer, true);
            return self.finish_let_else(body, else_branch);
        }
        match &body.patterns[pattern] {
            Pattern::Bind { subpat, .. } => {
                let subpat = *subpat;
                let annotation = subpat.and_then(|sub| self.pattern_ascription_ty(body, sub));
                let settled = match annotation {
                    Some(annotation_ty) => {
                        if let Some(init) = initializer {
                            self.check_expr(body, init, &annotation_ty);
                        }
                        annotation_ty
                    }
                    None => match initializer {
                        Some(init) => {
                            let init_ty = self.infer_expr(body, init, &Expectation::None);
                            self.widen_fresh(&init_ty)
                        }
                        None => Ty::error(),
                    },
                };
                self.lower_pattern(body, pattern, &settled);
                self.finish_let_else(body, else_branch);
            }
            _ => {
                self.infer_let_destructure(body, pattern, initializer, else_branch.is_some());
                self.finish_let_else(body, else_branch);
            }
        }
    }

    fn infer_assign(
        &mut self,
        body: &ExprBody,
        target: ExprId,
        value: ExprId,
        op: Option<baml_compiler2_ast::AssignOp>,
    ) {
        let mut place = target;
        if let Expr::OptionalChain { expr } = body.exprs[place] {
            place = expr;
        }
        if let Expr::MemberAccess { member, .. } | Expr::OptionalMemberAccess { member, .. } =
            &body.exprs[place]
        {
            if member.as_str().parse::<u32>().is_ok() {
                self.infer_expr(body, target, &Expectation::None);
                self.infer_expr(body, value, &Expectation::None);
                self.report(PendingDiag::TupleElementAssign { expr: target });
                return;
            }
        }
        if let Expr::Index { base, index } = &body.exprs[target] {
            let (base, index) = (*base, *index);
            let element = self.infer_index(body, target, base, index, false, true);
            self.result.type_of_expr.insert(target, element.clone());
            match op {
                None => {
                    if !element.has_error() {
                        self.check_expr(body, value, &element);
                    } else {
                        self.infer_expr(body, value, &Expectation::None);
                    }
                }
                Some(op) => {
                    let rhs = self.infer_expr(body, value, &Expectation::None);
                    let result = self.compound_op_result(value, op, &element, &rhs);
                    if !element.has_error() && !self.sub(&result, &element) {
                        self.result.type_mismatches.insert(value, (element, result));
                    }
                }
            }
            return;
        }
        let binding = self.narrowable_binding(body, target);
        let declared = binding.map(|binding| self.binding_declared_ty(binding));
        let place_ty = (binding.is_none() && op.is_none())
            .then(|| self.infer_expr(body, target, &Expectation::None));
        let assigned = match op {
            None => match (&declared, &place_ty) {
                (Some(declared), _) if !declared.has_error() => {
                    self.check_expr(body, value, declared)
                }
                (_, Some(place)) if !place.has_error() => self.check_expr(body, value, place),
                (Some(_), _) | (_, Some(_)) => {
                    self.infer_expr(body, value, &Expectation::Erroneous)
                }
                (None, None) => self.infer_expr(body, value, &Expectation::None),
            },
            Some(op) => {

                let lhs = binding
                    .map(|binding| self.binding_flow_ty(binding))
                    .unwrap_or_else(|| self.infer_expr(body, target, &Expectation::None));
                let lhs = if matches!(body.exprs[target], Expr::OptionalChain { .. }) {
                    let resolved = self.structurally_resolve(&lhs);
                    let present = self.remove_null(&resolved);
                    self.result.present_types.insert(target, present.clone());
                    present
                } else {
                    if binding.is_some() {
                        self.result.present_types.insert(target, lhs.clone());
                    }
                    lhs
                };
                let rhs = self.infer_expr(body, value, &Expectation::None);
                let result = self.compound_op_result(value, op, &lhs, &rhs);
                if let Some(declared) = &declared
                    && !declared.has_error()
                    && !self.sub(&result, declared)
                {
                    self.result
                        .type_mismatches
                        .insert(value, (declared.clone(), result.clone()));
                }
                result
            }
        };
        if binding.is_none()
            && let Expr::Path(segments) = &body.exprs[target]
            && let Some(root) = self.result.global_roots.get(&target).copied()
            && root.segments == segments.len()
        {
            let name = match root.binding {
                DeclRef::Source(binding) => {
                    baml_compiler2_hir::item_data::let_data(self.db, binding)
                        .name
                        .clone()
                }
                DeclRef::External(binding) => binding.head(self.db).name().clone(),
            };
            self.report(PendingDiag::AssignmentToGlobal { target, name });
        }
        if let Some(declared) = &declared {
            self.result.type_of_expr.insert(target, declared.clone());
        }
        self.check_path_assignment_target(body, target);
        if let Some(binding) = binding {
            let narrowed = self.table.resolve_completely(&assigned);
            let fits = match &declared {
                Some(declared) if !declared.has_error() => {
                    self.provable_subtype(&narrowed, declared)
                }
                _ => false,
            };
            if fits {
                self.flow.insert(binding, narrowed);
            } else {
                self.flow.remove(&binding);
            }
        }
    }

    fn check_path_assignment_target(&mut self, body: &ExprBody, target: ExprId) {
        let Expr::Path(segments) = &body.exprs[target] else {
            return;
        };
        if self.result.global_roots.contains_key(&target) {
            return;
        }
        let resolves_to_local = self
            .metadata_key(target)
            .and_then(|key| self.index.path_resolution(key))
            .is_some_and(|resolution| {
                matches!(
                    resolution,
                    baml_compiler2_hir::semantic_index::PathResolution::Local(_)
                )
            });
        if resolves_to_local
            || self
                .result
                .type_of_expr
                .get(&target)
                .is_none_or(Ty::has_error)
        {
            return;
        }
        let path = baml_type::Name::new(
            segments
                .iter()
                .map(baml_type::Name::as_str)
                .collect::<Vec<_>>()
                .join("."),
        );
        self.report(PendingDiag::InvalidAssignmentTarget { expr: target, path });
    }

    fn pattern_ascription_ty(&mut self, body: &ExprBody, sub: PatId) -> Option<Ty> {
        match &body.patterns[sub] {
            Pattern::Type(_) => {
                let type_ref = self.type_refs.pattern_types.get(&sub).copied()?;
                Some(self.lower_body_annotation(type_ref))
            }
            Pattern::Or(alternatives) => {
                let alternatives = alternatives.clone();
                let mut members = Vec::new();
                for alt in alternatives {
                    if !matches!(body.patterns[alt], Pattern::Type(_)) {
                        return None;
                    }
                    let type_ref = self.type_refs.pattern_types.get(&alt).copied()?;
                    members.push(self.lower_body_annotation(type_ref));
                }
                Some(Ty::union(members))
            }
            _ => None,
        }
    }

    fn finish_let_else(&mut self, body: &ExprBody, else_branch: Option<ExprId>) {
        if let Some(else_expr) = else_branch {
            let saved_flow = self.flow.clone();
            let saved = self.diverges();
            self.set_diverges(Diverges::Maybe);
            let got = self.infer_expr(body, else_expr, &Expectation::None);
            let branch_diverges = self.diverges();
            self.set_diverges(saved);
            self.flow = saved_flow;
            let resolved = self.table.resolve_completely(&got);
            if branch_diverges != Diverges::Always
                && !resolved.has_error()
                && !matches!(resolved.kind(), InferTy::Never)
            {
                self.report(PendingDiag::LetElseMustDiverge {
                    expr: else_expr,
                    got,
                });
            }
        }
    }

    fn sub(&mut self, actual: &Ty, expected: &Ty) -> bool {
        let mut actual = self.table.shallow_resolve(actual);
        let mut expected = self.table.shallow_resolve(expected);
        if matches!(actual.kind(), InferTy::Function { .. })
            && matches!(
                expected.kind(),
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
            )
        {
            expected = self.expand_alias_ty(&expected);
        }
        if matches!(
            actual.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
        ) && matches!(expected.kind(), InferTy::Function { .. })
        {
            actual = self.expand_alias_ty(&actual);
        }
        if !matches!(actual.kind(), InferTy::InferVar { .. })
            && !matches!(expected.kind(), InferTy::InferVar { .. })
            && (actual.has_infer() || expected.has_infer())
        {
            if matches!(actual.kind(), InferTy::GenericTypeAlias(..)) {
                actual = self.expand_alias_ty(&actual);
            }
            if matches!(expected.kind(), InferTy::GenericTypeAlias(..)) {
                expected = self.expand_alias_ty(&expected);
            }
        }
        if actual.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&actual)
        {
            actual = self
                .reduce_projections(&closed, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        if expected.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&expected)
        {
            expected = self
                .reduce_projections(&closed, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        if actual == expected {
            return true;
        }
        if actual.has_error() {
            self.table.taint_vars_in(&expected);
            return true;
        }
        if expected.has_error() {
            self.table.taint_vars_in(&actual);
            return true;
        }
        if actual.has_union() {
            actual = self.deduped_unions(&actual);
        }
        if expected.has_union() {
            expected = self.deduped_unions(&expected);
        }
        if actual == expected {
            return true;
        }
        if matches!(expected.kind(), InferTy::Unknown)
            && !matches!(actual.kind(), InferTy::InferVar { .. })
        {
            self.commit_establishments_to_unknown(&actual);
            return true;
        }
        match (actual.kind(), expected.kind()) {
            (InferTy::InferVar { var, .. }, _) => {
                if self.reject_scoped_escape_into_var(*var, &expected) {
                    return false;
                }
                let anchor = self.obligation_anchor;
                self.table.add_upper_bound(*var, expected.clone(), anchor);
                if let InferTy::InferVar { var: other, .. } = expected.kind() {
                    if self.reject_scoped_escape_into_var(*other, &actual) {
                        return false;
                    }
                    self.table.add_lower_bound(*other, actual.clone(), anchor);
                }
                true
            }
            (_, InferTy::InferVar { var, .. }) => {
                if self.reject_scoped_escape_into_var(*var, &actual) {
                    return false;
                }
                let anchor = self.obligation_anchor;
                self.table.add_lower_bound(*var, actual.clone(), anchor);
                true
            }
            (InferTy::Union(members), _) if actual.has_infer() => {
                let members: Vec<Ty> = members.to_vec();
                let mut ok = true;
                for member in members {
                    ok &= self.sub(&member, &expected);
                }
                ok
            }
            (_, InferTy::Union(members)) if actual.has_infer() && !expected.has_infer() => {
                let targets: Vec<Ty> = members
                    .iter()
                    .map(|member| self.expand_alias_ty(member))
                    .filter(|member| same_head_constructor(&actual, member))
                    .collect();
                if let [target] = targets.as_slice() {
                    let target = target.clone();
                    return self.sub(&actual, &target);
                }
                self.journals
                    .deferred_subs
                    .push((actual, expected, self.obligation_anchor));
                true
            }
            (_, InferTy::Union(members)) if expected.has_infer() => {
                let members: Vec<Ty> = members.to_vec();
                let actual_members: Vec<Ty> = match actual.kind() {
                    InferTy::Union(actual_members) => actual_members.to_vec(),
                    _ => vec![actual.clone()],
                };
                let (naked, targets): (Vec<Ty>, Vec<Ty>) = members
                    .into_iter()
                    .partition(|member| matches!(member.kind(), InferTy::InferVar { .. }));
                let closed_targets: Vec<Ty> = if naked.is_empty() {
                    targets
                        .iter()
                        .filter(|target| !target.has_infer())
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
                let has_alias = |ty: &Ty| {
                    matches!(
                        ty.kind(),
                        InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..)
                    )
                };
                let expanded_targets: Vec<Ty> = if !naked.is_empty()
                    && (targets.iter().any(has_alias) || actual_members.iter().any(has_alias))
                {
                    targets
                        .iter()
                        .map(|target| self.expand_alias_ty(target))
                        .collect()
                } else {
                    Vec::new()
                };
                let mut closed_union: Option<Ty> = None;
                let remainder: Vec<Ty> = actual_members
                    .into_iter()
                    .filter(|member| {
                        if targets.contains(member) {
                            return false;
                        }
                        if !expanded_targets.is_empty() {
                            let expanded_member = self.expand_alias_ty(member);
                            if expanded_targets.contains(&expanded_member) {
                                return false;
                            }
                        }
                        if !naked.is_empty() || member.has_infer() {
                            return true;
                        }
                        if closed_targets
                            .iter()
                            .any(|target| self.cached_subtype(member, target))
                        {
                            return false;
                        }
                        if closed_targets.len() > 1 {
                            let union = closed_union
                                .get_or_insert_with(|| union_of_tys(&self.facts, &closed_targets));
                            if self.cached_subtype(member, union) {
                                return false;
                            }
                        }
                        true
                    })
                    .collect();
                if remainder.is_empty() {
                    return true;
                }
                if let [naked_var] = naked.as_slice() {
                    let naked_var = naked_var.clone();
                    let source = self.join(&remainder);
                    return self.sub(&source, &naked_var);
                }
                if naked.is_empty()
                    && let [source] = remainder.as_slice()
                {
                    let expanded_source = if matches!(source.kind(), InferTy::GenericTypeAlias(..))
                    {
                        self.expand_alias_ty(source)
                    } else {
                        source.clone()
                    };
                    let matching: Vec<Ty> = targets
                        .iter()
                        .filter(|target| {
                            if !target.has_infer() {
                                return false;
                            }
                            let expanded_target =
                                if matches!(target.kind(), InferTy::GenericTypeAlias(..)) {
                                    self.expand_alias_ty(target)
                                } else {
                                    (*target).clone()
                                };
                            same_head_constructor(&expanded_source, &expanded_target)
                        })
                        .cloned()
                        .collect();
                    if let [target] = matching.as_slice() {
                        let source = source.clone();
                        let target = target.clone();
                        return self.sub(&source, &target);
                    }
                }
                self.journals
                    .deferred_subs
                    .push((actual, expected, self.obligation_anchor));
                true
            }
            (InferTy::Class(a_name, a_args), InferTy::Class(b_name, b_args))
                if a_name == b_name && a_args.len() == b_args.len() =>
            {
                let pairs: Vec<(Ty, Ty)> =
                    a_args.iter().cloned().zip(b_args.iter().cloned()).collect();
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                ok
            }
            (InferTy::List(a), InferTy::List(b)) => {
                let (a, b) = (a.clone(), b.clone());
                self.eq_piece(&a, &b)
            }
            (
                InferTy::Map {
                    key: ak, value: av, ..
                },
                InferTy::Map {
                    key: bk, value: bv, ..
                },
            ) => {
                let (ak, av, bk, bv) = (ak.clone(), av.clone(), bk.clone(), bv.clone());
                let key_ok = self.eq_piece(&ak, &bk);
                let value_ok = self.eq_piece(&av, &bv);
                key_ok && value_ok
            }
            (InferTy::Future(av, ae), InferTy::Future(bv, be)) => {
                let (av, ae, bv, be) = (av.clone(), ae.clone(), bv.clone(), be.clone());
                let value_ok = self.eq_piece(&av, &bv);
                let error_ok = self.eq_piece(&ae, &be);
                value_ok && error_ok
            }
            (InferTy::Tuple(a_elems), InferTy::Tuple(b_elems))
                if a_elems.len() == b_elems.len() =>
            {
                let pairs: Vec<(Ty, Ty)> = a_elems
                    .iter()
                    .cloned()
                    .zip(b_elems.iter().cloned())
                    .collect();
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                ok
            }
            (
                InferTy::Function {
                    params: a_params,
                    ret: a_ret,
                    throws: a_throws,
                    ..
                },
                InferTy::Function {
                    params: b_params,
                    ret: b_ret,
                    throws: b_throws,
                    ..
                },
            ) => {
                let Some(param_pairs) = function_param_pairs(a_params, b_params) else {
                    return self.sub_residue(&actual, &expected);
                };
                let rets = (a_ret.clone(), b_ret.clone());
                let throws = (a_throws.clone(), b_throws.clone());
                let mut ok = true;
                for (b, a) in param_pairs {
                    ok &= self.sub(&b, &a);
                }
                ok &= self.sub(&rets.0, &rets.1);
                ok &= self.sub(&throws.0, &throws.1);
                ok
            }
            (
                InferTy::Function {
                    ret: actual_ret,
                    throws: actual_throws,
                    ..
                },
                InferTy::Interface(name, _, expected_pins),
            ) if name.is_lang_root_type(
                self.lang(),
                baml_base::LangPackage::Reflect,
                "AnyFunction",
            ) =>
            {
                let mut ok = true;
                for (pin, expected_pin) in expected_pins {
                    let Some(actual_pin) = (match pin.as_str() {
                        "Returns" => Some(actual_ret),
                        "Throws" => Some(actual_throws),
                        _ => None,
                    }) else {
                        continue;
                    };
                    ok &= self.sub(actual_pin, expected_pin);
                }
                ok
            }
            _ => self.sub_residue(&actual, &expected),
        }
    }

    fn sub_residue(&mut self, actual: &Ty, expected: &Ty) -> bool {
        let actual = self.table.resolve_completely(actual);
        let expected = self.table.resolve_completely(expected);
        if !actual.has_infer() && !expected.has_infer() {
            self.cached_subtype(&actual, &expected)
        } else {
            if let (
                InferTy::Interface(a_name, a_args, a_pins),
                InferTy::Interface(b_name, b_args, b_pins),
            ) = (actual.kind(), expected.kind())
                && a_name == b_name
                && a_args.len() == b_args.len()
                && (a_name.is_lang_root_type(
                    self.lang(),
                    baml_base::LangPackage::Reflect,
                    "AnyFunction",
                ) || b_pins
                    .iter()
                    .all(|(pin, _)| a_pins.iter().any(|(a_pin, _)| a_pin == pin)))
            {
                let arg_pairs: Vec<(Ty, Ty)> =
                    a_args.iter().cloned().zip(b_args.iter().cloned()).collect();
                let pin_pairs: Vec<(Ty, Ty)> = b_pins
                    .iter()
                    .map(
                        |(pin, b_ty)| match a_pins.iter().find(|(a_pin, _)| a_pin == pin) {
                            Some((_, a_ty)) => (a_ty.clone(), b_ty.clone()),
                            None => (Ty::intern(InferTy::Unknown), b_ty.clone()),
                        },
                    )
                    .collect();
                let mut ok = true;
                for (a, b) in arg_pairs.into_iter().chain(pin_pairs) {
                    ok &= self.eq_piece(&a, &b);
                }
                return ok;
            }
            if let InferTy::Interface(name, args, pins) = expected.kind()
                && !matches!(actual.kind(), InferTy::InferVar { .. })
                && let Some(anchor) = self.obligation_anchor
            {
                let interface = baml_type::interned::InferInterface::new(
                    name.clone(),
                    args.clone(),
                    pins.clone(),
                );
                let goals: Vec<Ty> = match actual.kind() {
                    InferTy::Union(members) => members.to_vec(),
                    _ => vec![actual],
                };
                for goal in goals {
                    self.register_obligation(obligations::Obligation::implements(
                        goal,
                        interface.clone(),
                        anchor,
                        obligations::GoalPurpose::Coercion,
                    ));
                }
                return true;
            }
            self.journals
                .deferred_subs
                .push((actual, expected, self.obligation_anchor));
            true
        }
    }

    fn commit_establishments_to_unknown(&mut self, ty: &Ty) {
        if !ty.has_infer() {
            return;
        }
        let resolved = self.table.shallow_resolve(ty);
        if let InferTy::InferVar { var, .. } = resolved.kind() {
            if self
                .table
                .unsolved_policy(*var)
                .is_some_and(unify::VarPolicy::absorbs_unknown)
            {
                self.table.solve(*var, Ty::intern(InferTy::Unknown));
            }
            return;
        }
        let mut children = Vec::new();
        baml_type::interned::for_each_child(resolved.kind(), |child| children.push(child.clone()));
        for child in children {
            self.commit_establishments_to_unknown(&child);
        }
    }

    fn eq_piece(&mut self, a: &Ty, b: &Ty) -> bool {
        let mut a = self.table.resolve_completely(a);
        let mut b = self.table.resolve_completely(b);
        if !a.has_infer() && !b.has_infer() {
            return self.cached_equivalent(&a, &b);
        }
        let bare_var = |ty: &Ty| matches!(ty.kind(), InferTy::InferVar { .. });
        if !bare_var(&a) && !bare_var(&b) {
            a = self.expand_generic_aliases_deep(&a, 16);
            b = self.expand_generic_aliases_deep(&b, 16);
        }
        if a.has_projection() || b.has_projection() {
            self.journals
                .deferred_subs
                .push((a.clone(), b.clone(), self.obligation_anchor));
            self.journals
                .deferred_subs
                .push((b, a, self.obligation_anchor));
            return true;
        }
        let union_members = |ty: &Ty| match ty.kind() {
            InferTy::Union(members) => Some(members.to_vec()),
            _ => None,
        };
        let bare_var = |ty: &Ty| matches!(ty.kind(), InferTy::InferVar { .. });
        let one_sided = match (union_members(&a), union_members(&b)) {
            (Some(members), None) if !bare_var(&b) => Some((members, b.clone())),
            (None, Some(members)) if !bare_var(&a) => Some((members, a.clone())),
            _ => None,
        };
        if let Some((members, other)) = one_sided {
            for member in members {
                let _ = self.sub(&member, &other);
            }
            self.journals
                .deferred_subs
                .push((a.clone(), b.clone(), self.obligation_anchor));
            self.journals
                .deferred_subs
                .push((b, a, self.obligation_anchor));
            return true;
        }
        match self.table.unify(&a, &b) {
            Ok(()) => true,
            Err(unify::UnifyError {
                left,
                right,
                escaped: Some(param),
            }) => {
                if let Some(at) = self.obligation_anchor {
                    self.report_scoped_type_escape(at, &param, &right, ScopedTypeEscapeKind::Value);
                }
                if let InferTy::InferVar { var, .. } = left.kind() {
                    self.refuse_with_error_fill(*var);
                }
                false
            }
            Err(unify::UnifyError { escaped: None, .. }) => false,
        }
    }

    fn reject_scoped_escape_into_var(
        &mut self,
        var: baml_type::interned::InferVar,
        ty: &Ty,
    ) -> bool {
        let Some(param) = self.table.escaping_scoped_param(var, ty) else {
            return false;
        };
        match self.obligation_anchor {
            Some(at) => {
                self.report_scoped_type_escape(at, &param, ty, ScopedTypeEscapeKind::Inferred);
            }
            None => self.journals.anchorless_escapes.push((param, ty.clone())),
        }
        self.refuse_with_error_fill(var);
        true
    }

    fn cached_equivalent(&self, a: &Ty, b: &Ty) -> bool {
        use baml_type::interned::ClosedTy;
        match (ClosedTy::try_from(a), ClosedTy::try_from(b)) {
            (Ok(a), Ok(b)) => self.canonical_cache.equivalent(&a, &b, &self.facts),
            _ => a == b,
        }
    }

    fn cached_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        use baml_type::interned::ClosedTy;
        match (ClosedTy::try_from(sub), ClosedTy::try_from(sup)) {
            (Ok(sub), Ok(sup)) => self.canonical_cache.is_subtype(&sub, &sup, &self.facts),
            _ => sub == sup,
        }
    }

    fn provable_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        if sub == sup {
            return true;
        }
        if sub.has_error() || sup.has_error() {
            return false;
        }
        let (Ok(sub), Ok(sup)) = (
            baml_type::interned::ClosedTy::try_from(sub),
            baml_type::interned::ClosedTy::try_from(sup),
        ) else {
            return false;
        };
        self.canonical_cache.is_subtype(&sub, &sup, &self.facts)
    }

    fn union_of(&mut self, members: &[Ty]) -> Ty {
        union_of_tys(&self.facts, members)
    }

    fn join(&mut self, members: &[Ty]) -> Ty {
        let mut fresh: Vec<Literal> = Vec::new();
        let mut regular: Vec<Literal> = Vec::new();
        let mut collect = |ty: &Ty| {
            if let InferTy::Literal(lit, freshness) = ty.kind() {
                match freshness {
                    Freshness::Fresh => fresh.push(lit.clone()),
                    Freshness::Regular => regular.push(lit.clone()),
                }
            }
        };
        for member in members {
            match member.kind() {
                InferTy::Union(inner) => inner.iter().for_each(&mut collect),
                _ => collect(member),
            }
        }
        let joined = self.union_of(members);
        if fresh.is_empty() {
            return joined;
        }
        let remark = |ty: &Ty| -> Ty {
            match ty.kind() {
                InferTy::Literal(lit, Freshness::Regular)
                    if fresh.contains(lit) && !regular.contains(lit) =>
                {
                    Ty::intern(InferTy::Literal(lit.clone(), Freshness::Fresh))
                }
                _ => ty.clone(),
            }
        };
        match joined.kind() {
            InferTy::Union(joined_members) => {
                Ty::intern(InferTy::Union(joined_members.iter().map(remark).collect()))
            }
            _ => remark(&joined),
        }
    }

    fn join_return_candidates(&mut self, candidates: &[Ty]) -> Ty {
        let mut candidates = candidates
            .iter()
            .filter(|candidate| !matches!(candidate.kind(), InferTy::Never));
        let Some(first) = candidates.next() else {
            return Ty::never();
        };
        let rest: Vec<_> = candidates.collect();
        if rest.iter().all(|candidate| *candidate == first) {
            return first.clone();
        }
        let mut members = Vec::with_capacity(rest.len() + 1);
        members.push(first.clone());
        members.extend(rest.into_iter().cloned());
        self.join(&members)
    }

    fn widen_fresh(&mut self, ty: &Ty) -> Ty {
        match ty.kind() {
            InferTy::Literal(_, Freshness::Fresh) => widen_fresh_literal(ty),
            InferTy::Union(members)
                if members.iter().any(|member| {
                    matches!(member.kind(), InferTy::Literal(_, Freshness::Fresh))
                }) =>
            {
                let widened: Vec<Ty> = members.iter().map(widen_fresh_literal).collect();
                self.union_of(&widened)
            }
            _ => ty.clone(),
        }
    }

    fn infer_binary(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
        op: baml_compiler2_ast::BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Ty {
        use baml_compiler2_ast::BinaryOp;
        match op {
            BinaryOp::And => {
                self.infer_short_circuit(body, ShortCircuit::And, lhs, rhs, TestPosition::Value)
                    .0
            }
            BinaryOp::Or => {
                self.infer_short_circuit(body, ShortCircuit::Or, lhs, rhs, TestPosition::Value)
                    .0
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                if !lhs_ty.has_error()
                    && !rhs_ty.has_error()
                    && let (Ok(lhs_closed), Ok(rhs_closed)) =
                        (ClosedTy::try_from(&lhs_ty), ClosedTy::try_from(&rhs_ty))
                    && let Some(equal) = baml_type::normalize::TypeContext::constant_equality(
                        &self.facts,
                        &lhs_closed.to_plain(),
                        &rhs_closed.to_plain(),
                    )
                {
                    if !equal {
                        self.report(PendingDiag::ComparisonAlwaysDisjoint {
                            at: expr,
                            op,
                            lhs: lhs_ty,
                            rhs: rhs_ty,
                        });
                    }
                    let value = if matches!(op, BinaryOp::Eq) {
                        equal
                    } else {
                        !equal
                    };
                    return Ty::intern(InferTy::Literal(Literal::Bool(value), Freshness::Fresh));
                }
                Ty::bool()
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if !lhs_ty.has_infer()
                    && !rhs_ty.has_infer()
                    && !lhs_ty.has_error()
                    && !rhs_ty.has_error()
                {
                    let widen = |this: &mut Self, ty: &Ty| -> baml_type::Ty {
                        use baml_base::Literal as Lit;
                        let expanded = this.expand_alias_ty(ty);
                        let plain = this.materialize_ty(&expanded);
                        match plain {
                            baml_type::Ty::Literal(Lit::Int(_), _) => baml_type::Ty::Int,
                            baml_type::Ty::Literal(Lit::Bigint(_), _) => baml_type::Ty::Bigint,
                            baml_type::Ty::Literal(Lit::Float(_), _) => baml_type::Ty::Float,
                            baml_type::Ty::Literal(Lit::String(_), _) => baml_type::Ty::String,
                            baml_type::Ty::Literal(Lit::Bool(_), _) => baml_type::Ty::Bool,
                            baml_type::Ty::EnumVariant(name, _) => baml_type::Ty::Enum(name),
                            other => other,
                        }
                    };
                    let lhs_base = widen(self, &lhs_ty);
                    let rhs_base = widen(self, &rhs_ty);
                    if !baml_type::normalize::equivalent(&lhs_base, &rhs_base, &self.facts) {
                        self.report(PendingDiag::OrderingDifferentTypes {
                            at: expr,
                            op,
                            lhs: lhs_ty.clone(),
                            rhs: rhs_ty.clone(),
                        });
                    } else {
                        let compare_existential = self
                            .lang_decl(baml_base::LangPackage::Baml, &["ops"], "Compare")
                            .map(|compare| {
                                baml_type::Ty::Interface(compare, Box::new([]), Box::new([]))
                            });
                        let comparable =
                            !matches!(
                                lhs_base,
                                baml_type::Ty::Union(..) | baml_type::Ty::Interface(..)
                            ) && compare_existential.is_some_and(|compare_existential| {
                                baml_type::normalize::is_subtype(
                                    &lhs_base,
                                    &compare_existential,
                                    &self.facts,
                                )
                            });
                        if !comparable {
                            self.report(PendingDiag::OrderingRequiresCompare {
                                at: expr,
                                op,
                                ty: Ty::from_plain(&lhs_base),
                            });
                        }
                    }
                }
                const_fold_binary(op, &lhs_ty, &rhs_ty).unwrap_or_else(Ty::bool)
            }
            BinaryOp::NullCoalesce => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let inner = self.remove_null(&lhs_ty);
                self.result.present_types.insert(expr, inner.clone());
                let rhs_expectation = match expected.adjust_for_branches(&mut self.table) {
                    enclosing @ Expectation::HasType(_)
                        if self.expectation_shapes(body, rhs, &enclosing) =>
                    {
                        enclosing
                    }
                    _ => Expectation::has_type(inner.clone()),
                };
                let skip = self.skip_point();
                let rhs_ty = self.infer_expr(body, rhs, &rhs_expectation);
                let reassigned = self.assigned_bindings(body, rhs);
                self.rejoin_skipped(skip, &reassigned);
                self.null_coalesce(inner, &rhs_ty)
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                let dispatch = crate::ops::binary_operator(op)
                    .unwrap_or_else(|| unreachable!("outer match arm covers dispatching ops"));
                self.operator_or_obligation(expr, dispatch.interface, &lhs_ty, Some(&rhs_ty))
            }
            BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::Shl
            | BinaryOp::Shr => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                let dispatch = crate::ops::binary_operator(op)
                    .unwrap_or_else(|| unreachable!("outer match arm covers dispatching ops"));
                self.operator_or_obligation(expr, dispatch.interface, &lhs_ty, Some(&rhs_ty))
            }
        }
    }

    fn infer_await(&mut self, body: &ExprBody, expr: ExprId, future: ExprId) -> Ty {
        let fut = self.infer_expr(body, future, &Expectation::None);
        let resolved = self.structurally_resolve(&fut);
        let resolved = if resolved.has_infer() {
            self.force_occurring_vars(&resolved)
        } else {
            resolved
        };
        match resolved.kind() {
            InferTy::Future(value, error) => {
                let (value, error) = (value.clone(), error.clone());
                self.record_throw(expr, &error);
                value
            }
            InferTy::Union(members)
                if !members.is_empty()
                    && members
                        .iter()
                        .all(|member| matches!(member.kind(), InferTy::Future(..))) =>
            {
                let mut values = Vec::new();
                for member in members {
                    if let InferTy::Future(value, error) = member.kind() {
                        values.push(value.clone());
                        let error = error.clone();
                        self.record_throw(expr, &error);
                    }
                }
                self.union_of(&values)
            }
            InferTy::Never => resolved,
            InferTy::InferVar { .. } => {
                let value = self.table.new_var_ty();
                let error = self.table.new_var_ty_of(unify::VarPolicy::Effect);
                let demanded = Ty::intern(InferTy::Future(value.clone(), error.clone()));
                let _ = self.table.unify(&resolved, &demanded);
                self.record_throw(expr, &error);
                value
            }
            _ if resolved.has_error() => resolved,
            _ => {
                let unknown = || Ty::intern(InferTy::Unknown);
                let expected = Ty::intern(InferTy::Future(unknown(), unknown()));
                self.result
                    .type_mismatches
                    .insert(expr, (expected, resolved));
                Ty::error()
            }
        }
    }

    fn compound_op_result(
        &mut self,
        at: ExprId,
        op: baml_compiler2_ast::AssignOp,
        lhs: &Ty,
        rhs: &Ty,
    ) -> Ty {
        let dispatch = crate::ops::assign_operator(op);
        self.operator_or_obligation(at, dispatch.interface, lhs, Some(rhs))
    }

    fn infer_index(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        optional: bool,
        _write: bool,
    ) -> Ty {
        let base_ty = self.infer_expr(body, base, &Expectation::None);
        let subject = if optional {
            self.peel_chain_null(expr, &base_ty)
        } else {
            base_ty
        };
        let resolved_subject = self.structurally_resolve(&subject);
        let key_expectation = |this: &mut Self, key: Ty| {
            if optional {
                this.union_of(&[key, Ty::null()])
            } else {
                key
            }
        };
        let element = match resolved_subject.kind() {
            InferTy::List(element) => {
                let element = element.clone();
                let expectation = key_expectation(self, Ty::int());
                self.check_expr(body, index, &expectation);
                element
            }
            InferTy::Map { key, value, .. } => {
                let key = key.clone();
                let value = value.clone();
                let expectation = key_expectation(self, key);
                self.check_expr(body, index, &expectation);
                value
            }
            InferTy::Uint8Array => {
                let expectation = key_expectation(self, Ty::int());
                self.check_expr(body, index, &expectation);
                Ty::int()
            }
            _ => {
                let index_ty = self.infer_expr(body, index, &Expectation::None);
                self.operator_or_obligation(expr, "Index", &resolved_subject, Some(&index_ty))
            }
        };
        if optional {
            let index_ty = self
                .result
                .type_of_expr
                .get(&index)
                .cloned()
                .map(|ty| self.structurally_resolve(&ty));
            let index_nullable = index_ty
                .map(|ty| self.remove_null(&ty) != ty)
                .unwrap_or(false);
            if index_nullable {
                self.chains
                    .last_mut()
                    .unwrap_or_else(|| unreachable!("a `?.[]` link is inside an `OptionalChain`"))
                    .nullable = true;
            }
        }
        element
    }

    fn infer_not(
        &mut self,
        body: &ExprBody,
        operand: ExprId,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        let (ty, facts) = self.check_truthy_operand(body, operand, false, position);
        let facts = facts.swapped();
        let resolved = self.table.resolve_completely(&ty);
        if let InferTy::Literal(_, freshness) = resolved.kind() {
            let negated = match crate::infer::truthy::truthiness(&resolved) {
                crate::infer::truthy::Truthiness::AlwaysTruthy => false,
                crate::infer::truthy::Truthiness::AlwaysFalsy => true,
                crate::infer::truthy::Truthiness::Runtime => return (Ty::bool(), facts),
            };
            let folded = Ty::intern(InferTy::Literal(Literal::Bool(negated), *freshness));
            return (folded, facts);
        }
        (Ty::bool(), facts)
    }

    fn infer_unary(
        &mut self,
        body: &ExprBody,
        op: baml_compiler2_ast::UnaryOp,
        operand: ExprId,
    ) -> Ty {
        match op {
            baml_compiler2_ast::UnaryOp::Not => {
                self.infer_not(body, operand, TestPosition::Value).0
            }
            baml_compiler2_ast::UnaryOp::Neg => {
                let ty = self.infer_expr(body, operand, &Expectation::None);
                let dispatched = self.operator_or_obligation(operand, "Negate", &ty, None);
                let resolved = self.table.resolve_completely(&ty);
                if let InferTy::Literal(lit, freshness) = resolved.kind()
                    && !dispatched.has_error()
                    && let Some(folded) = negate_literal(lit, *freshness)
                {
                    return folded;
                }
                dispatched
            }
        }
    }

    fn operator_or_obligation(
        &mut self,
        at: ExprId,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) -> Ty {
        let lhs_resolved = self.table.resolve_completely(lhs);
        let rhs_resolved = rhs.map(|ty| self.table.resolve_completely(ty));
        if lhs_resolved.has_infer() || rhs_resolved.as_ref().is_some_and(Ty::has_infer) {
            let out = self.table.new_var_ty();
            self.register_obligation(obligations::Obligation::Operator {
                interface,
                lhs: lhs_resolved,
                rhs: rhs_resolved,
                out: out.clone(),
                at,
            });
            return out;
        }
        let result = self.dispatch_operator(interface, &lhs_resolved, rhs_resolved.as_ref());
        if result.has_error() {
            self.report_operator_failure(at, interface, &lhs_resolved, rhs_resolved.as_ref());
        }
        result
    }

    pub(super) fn report_operator_failure(
        &mut self,
        at: ExprId,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) {
        let dirty = |ty: &Ty| matches!(ty.kind(), InferTy::Error) || ty.has_infer();
        if dirty(lhs) || rhs.is_some_and(dirty) {
            return;
        }
        self.report(PendingDiag::OperatorNotApplicable {
            expr: at,
            interface,
            lhs: lhs.clone(),
            rhs: rhs.cloned(),
        });
    }

    pub(super) fn dispatch_operator(&mut self, interface: &str, lhs: &Ty, rhs: Option<&Ty>) -> Ty {
        let lhs_resolved = self.structurally_resolve(lhs);
        let lhs = &lhs_resolved;
        let rhs_resolved = rhs.map(|rhs_ty| self.structurally_resolve(rhs_ty));
        let rhs = rhs_resolved.as_ref();
        let lhs = self.table.resolve_completely(lhs);
        let rhs = rhs.map(|ty| self.table.resolve_completely(ty));
        if matches!(lhs.kind(), InferTy::Never)
            || rhs
                .as_ref()
                .is_some_and(|ty| matches!(ty.kind(), InferTy::Never))
        {
            return Ty::never();
        }
        let undispatchable =
            |ty: &Ty| ty.has_error() || ty.has_infer() || matches!(ty.kind(), InferTy::Unknown);
        if undispatchable(&lhs) || rhs.as_ref().is_some_and(undispatchable) {
            return Ty::error();
        }
        let mut outputs = Vec::new();
        for lhs_member in operand_members(self.lang(), &lhs) {
            match &rhs {
                Some(rhs) => {
                    for rhs_member in operand_members(self.lang(), rhs) {
                        match self.member_operator_output(interface, &lhs_member, Some(&rhs_member))
                        {
                            Some(output) => outputs.push(output),
                            None => return Ty::error(),
                        }
                    }
                }
                None => match self.member_operator_output(interface, &lhs_member, None) {
                    Some(output) => outputs.push(output),
                    None => return Ty::error(),
                },
            }
        }
        self.union_of(&outputs)
    }

    fn member_operator_output(
        &mut self,
        interface: &str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) -> Option<Ty> {
        if let InferTy::TypeVar(param) = lhs.kind() {
            let bounds = baml_type::normalize::TypeContext::type_var_bound(&self.facts, param);
            let bound = bounds.iter().find(|bound| {
                self.lang()
                    .is(baml_base::LangPackage::Baml, bound.name.root())
                    && bound.name.namespace().len() == 1
                    && bound.name.namespace()[0].as_str() == "ops"
                    && bound.name.name().as_str() == interface
                    && match rhs {
                        Some(rhs) => {
                            bound.generics.len() == 1 && Ty::from_plain(&bound.generics[0]) == *rhs
                        }
                        None => bound.generics.is_empty(),
                    }
            })?;
            if let Some((_, pinned)) = bound
                .associated_types
                .iter()
                .find(|(name, _)| name.as_str() == "Output")
            {
                return Some(Ty::from_plain(pinned));
            }
            if !bound
                .generics
                .iter()
                .any(baml_type_runtime::contains_typevar)
            {
                return None;
            }
            return Some(Ty::intern(InferTy::AssociatedTypeProjection {
                base: lhs.clone(),
                interface: baml_type::interned::InferInterface::new(
                    bound.name.clone(),
                    bound.generics.iter().map(Ty::from_plain).collect(),
                    bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                        .collect(),
                ),
                member: baml_type::Name::new("Output"),
            }));
        }
        if let InferTy::Interface(qtn, args, pins) = lhs.kind() {
            let root =
                baml_type::interned::InferInterface::new(qtn.clone(), args.clone(), pins.clone());
            let mut heads = vec![root.clone()];
            heads.extend(crate::impls::direct_requires_closure(
                self.db, &root, lhs, 8,
            ));
            let head = heads.into_iter().find(|head| {
                self.lang()
                    .is(baml_base::LangPackage::Baml, head.name.root())
                    && head.name.namespace().len() == 1
                    && head.name.namespace()[0].as_str() == "ops"
                    && head.name.name().as_str() == interface
                    && match rhs {
                        Some(rhs) => head.generics.len() == 1 && head.generics[0] == *rhs,
                        None => head.generics.is_empty(),
                    }
            })?;
            let (_, pinned) = head
                .associated_types
                .iter()
                .find(|(name, _)| name.as_str() == "Output")?;
            return Some(pinned.clone());
        }
        crate::ops::operator_output(self.db, interface, lhs, rhs)
    }

    fn peel_chain_null(&mut self, link: ExprId, ty: &Ty) -> Ty {
        let resolved = self.structurally_resolve(ty);
        let nonnull = self.remove_null(&resolved);
        let chain = self
            .chains
            .len()
            .checked_sub(1)
            .unwrap_or_else(|| unreachable!("a `?.` link is inside an `OptionalChain`"));
        if nonnull != resolved {
            self.chains[chain].nullable = true;
        }
        if self.chains[chain].skip.is_none() {
            let skip = self.skip_point();
            self.chains[chain].skip = Some(skip);
        }
        self.result.present_types.insert(link, nonnull.clone());
        nonnull
    }

    fn remove_null(&mut self, ty: &Ty) -> Ty {
        let resolved = self.structurally_resolve(ty);
        match resolved.kind() {
            InferTy::Null => Ty::never(),
            InferTy::Union(members) => {
                let non_null: Vec<Ty> = members
                    .iter()
                    .filter(|member| !matches!(member.kind(), InferTy::Null))
                    .cloned()
                    .collect();
                syntactic_union(&non_null)
            }
            _ => resolved,
        }
    }

    fn null_coalesce(&mut self, inner: Ty, rhs: &Ty) -> Ty {
        let rhs = self.table.resolve_completely(rhs);
        let ground =
            |ty: &Ty| !ty.has_infer() && !ty.has_error() && !matches!(ty.kind(), InferTy::Never);
        if ground(&inner) && ground(&rhs) {
            if self.cached_subtype(&rhs, &inner) {
                return inner;
            }
            if self.cached_subtype(&inner, &rhs) {
                return rhs;
            }
        }
        self.join(&[inner, rhs])
    }

    fn infer_call(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        args: &[baml_compiler2_ast::CallArg],
    ) -> Ty {
        let (callee_fn_ty, bound_receiver) = self.infer_callee(body, call, callee);
        self.report_mounted_reserved_call(call, callee);
        self.seed_implicit_llm_schema(body, call, callee, args);
        let ret = self.check_call_args(body, call, callee, &callee_fn_ty, bound_receiver, args);
        self.report_constant_regex_pattern(body, call, callee);
        ret
    }

    fn is_regex_new(&mut self, callee: ExprId) -> bool {
        let resolution = self.result.callee_resolution(callee).cloned();
        match resolution {
            Some(MemberResolution::Free {
                func: DeclRef::Source(func),
            }) => {
                matches!(
                    self.lang_value(baml_base::LangPackage::Baml, &["regex"], "new"),
                    Some(ResolvedValue::Source(Definition::Function(target)))
                        if target == func
                )
            }
            Some(MemberResolution::Free {
                func: DeclRef::External(external),
            }) => matches!(
                external.slot(self.db),
                crate::callable::ExternalCallTarget::Free { function }
                    if self.lang().is(baml_base::LangPackage::Baml, function.root())
                        && function.namespace().len() == 1
                        && function.namespace()[0].as_str() == "regex"
                        && function.name().as_str() == "new"
            ),
            _ => false,
        }
    }

    fn report_constant_regex_pattern(&mut self, body: &ExprBody, call: ExprId, callee: ExprId) {
        let Some(plan) = self.result.call_plans.get(&call) else {
            return;
        };
        let provided = |index| {
            plan.bindings.iter().find_map(|binding| match binding {
                ParamBinding::Provided { param_index, arg } if *param_index == index => Some(*arg),
                _ => None,
            })
        };
        let (Some(expr), backtracking_arg) = (provided(0), provided(1)) else {
            return;
        };
        let Expr::Literal(Literal::String(pattern)) = &body.exprs[expr] else {
            return;
        };
        if !self.is_regex_new(callee) {
            return;
        }

        let backtracking = backtracking_arg.map_or(Some(false), |arg| match &body.exprs[arg] {
            Expr::Literal(Literal::Bool(value)) => Some(*value),
            _ => None,
        });
        let error = match backtracking {
            Some(backtracking) => sys_regex::Program::compile(pattern, backtracking).err(),
            None => sys_regex::Program::compile(pattern, false)
                .err()
                .and_then(|_| sys_regex::Program::compile(pattern, true).err()),
        };
        let Some(error) = error else {
            return;
        };
        let offset = error
            .span
            .map(|(start, _)| sys_regex::char_offsets(pattern, &[start])[0]);
        self.report(PendingDiag::InvalidRegexPattern {
            expr,
            kind: error.kind,
            message: error.message,
            offset,
        });
    }

    fn report_mounted_reserved_call(&mut self, call: ExprId, callee: ExprId) {
        let Some(DeclRef::External(function)) = self
            .result
            .member_resolutions
            .get(&callee)
            .and_then(|resolution| resolution.callable(self.db))
        else {
            return;
        };
        let row = extern_function_row(self.db, function);
        let trusted_callsite_lowering = row
            .builtin_kind
            .is_some_and(baml_compiler2_ast::BuiltinKind::lowers_at_call_site)
            && baml_compiler2_hir::package::is_precompiled_stdlib(
                self.db,
                function.package(self.db),
            );
        if row.linkability == crate::callable::ExternalLinkability::ReservedBuiltin
            && !trusted_callsite_lowering
        {
            self.report(PendingDiag::MountedPackageCallUnsupported {
                expr: call,
                path: external_target_path(&self.viewpoint(), &function.slot(self.db)),
            });
        }
    }

    fn validate_runtime_type_operand(&mut self, body: &ExprBody, operand: ExprId) {
        if !self.validated_runtime_operands.insert(operand) {
            return;
        }
        let got = self.infer_expr(body, operand, &Expectation::None);
        if got.has_error() {
            return;
        }
        let pending_type = matches!(got.kind(), InferTy::Class(name, _)
            if self
                .lang_decl(baml_base::LangPackage::Reflect, &["class"], "PendingType")
                .is_some_and(|pending| pending == *name));
        if pending_type {
            self.report(PendingDiag::LetTypePendingOperand { expr: operand });
            return;
        }
        let expected = Ty::intern(InferTy::Union(Box::new([
            Ty::intern(InferTy::Type),
            self.lang_interface_ty(baml_base::LangPackage::Reflect, &[], "TypeView"),
        ])));
        self.check_inferred(operand, got, &expected);
    }

    fn seed_implicit_llm_schema(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        args: &[baml_compiler2_ast::CallArg],
    ) {
        let callee_name = match &body.exprs[callee] {
            Expr::Path(segments) => segments.last(),
            Expr::MemberAccess { member, .. } | Expr::OptionalMemberAccess { member, .. } => {
                Some(member)
            }
            _ => None,
        };
        if !callee_name.is_some_and(|name| {
            matches!(
                name.as_str(),
                "render_prompt" | "build_request" | "build_request_stream"
            )
        }) {
            return;
        }
        if self.type_refs.expr_type_args.contains_key(&call) {
            return;
        }
        let Some(MemberResolution::Free {
            func: DeclRef::Source(func),
        }) = self.result.member_resolutions.get(&callee).cloned()
        else {
            return;
        };
        let package = baml_compiler2_hir::file_package::file_package(self.db, func.file(self.db));
        let data = baml_compiler2_hir::item_data::function_data(self.db, func);
        if !self.lang().is(baml_base::LangPackage::Baml, package.root)
            || !package
                .namespace_path
                .iter()
                .map(baml_type::Name::as_str)
                .eq(["llm"])
            || !matches!(
                data.name.as_str(),
                "render_prompt" | "build_request" | "build_request_stream"
            )
        {
            return;
        }
        let signature = function_signature(self.db, func);
        let writable: Vec<_> = signature
            .generic_params
            .iter()
            .filter(|param| !baml_type::is_synthetic_effect_param(param.name()))
            .collect();
        let [schema_param] = writable.as_slice() else {
            return;
        };
        let Some(function_name_arg) = args
            .iter()
            .find(|arg| {
                arg.label
                    .as_ref()
                    .is_some_and(|label| label.as_str() == "function_name")
            })
            .or_else(|| args.get(1))
        else {
            return;
        };
        let Expr::Literal(Literal::String(function_name)) = &body.exprs[function_name_arg.expr]
        else {
            return;
        };
        let path: Vec<baml_type::Name> =
            function_name.split('.').map(baml_type::Name::new).collect();
        let Some(ResolvedValue::Source(baml_compiler2_hir::contributions::Definition::Function(
            target,
        ))) = self.lower.resolve_value(self.lower.path_head(&path), &path)
        else {
            return;
        };
        if baml_compiler2_hir::item_data::function_llm_meta(self.db, target).is_none()
            || !baml_compiler2_hir::item_data::function_data(self.db, target)
                .generic_params
                .is_empty()
        {
            return;
        }
        let target_ret = function_signature(self.db, target).ret.clone();
        if target_ret.as_lowering_ty().contains_error()
            || matches!(target_ret, baml_type::Ty::Unknown)
        {
            return;
        }
        let Some(schema_arg) = self
            .result
            .call_plans
            .get(&call)
            .and_then(|plan| plan.type_args.get(schema_param.index() as usize))
            .cloned()
        else {
            return;
        };
        let _ = self
            .table
            .unify(&schema_arg, &crate::impls::interned_ty(&target_ret));
    }

    fn check_call_args(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        callee_fn_ty: &Ty,
        bound_receiver: bool,
        args: &[baml_compiler2_ast::CallArg],
    ) -> Ty {
        let mut seen_trace = false;
        let mut ordinary_args = Vec::with_capacity(args.len());
        for arg in args {
            if arg
                .label
                .as_ref()
                .is_some_and(|label| label.as_str() == "$trace")
            {
                if seen_trace {
                    self.report(PendingDiag::DuplicateNamedArg {
                        expr: arg.expr,
                        name: Name::new("$trace"),
                    });
                }
                seen_trace = true;
                let expected =
                    self.lang()
                        .get(baml_base::LangPackage::Trace)
                        .map_or_else(Ty::error, |root| {
                            syntactic_union(&["Options", "ReservedSpan"].map(|name| {
                                crate::lower::class_ty(
                                    self.lang(),
                                    baml_type::DeclName::in_root(root, vec![], Name::new(name)),
                                    Vec::new(),
                                )
                            }))
                        });
                self.check_expr(body, arg.expr, &expected);
            } else {
                if seen_trace && arg.label.is_none() {
                    self.report(PendingDiag::PositionalAfterNamed { expr: arg.expr });
                }
                ordinary_args.push(arg.clone());
            }
        }
        if seen_trace {
            let callable = self
                .result
                .callee_resolution(callee)
                .and_then(|resolution| resolution.callable(self.db));
            let unsupported = match callable {
                Some(DeclRef::Source(function)) => matches!(
                    baml_compiler2_hir::body::function_body(self.db, function).as_ref(),
                    baml_compiler2_hir::body::FunctionBody::Builtin(_)
                ),
                Some(DeclRef::External(function)) => extern_function_row(self.db, function)
                    .builtin_kind
                    .is_some(),
                None => false,
            };
            if unsupported {
                self.report(PendingDiag::TraceUnsupportedCall { expr: call });
            }
        }
        let args = ordinary_args.as_slice();
        let callee_fn_ty = &self.structurally_resolve(callee_fn_ty);
        let InferTy::Function {
            params,
            ret,
            throws,
            ..
        } = callee_fn_ty.kind()
        else {
            let concrete_uncallable_union = || match callee_fn_ty.kind() {
                InferTy::Union(members) => {
                    let clean: Vec<Ty> = members
                        .iter()
                        .filter(|member| !member.has_error())
                        .cloned()
                        .collect();
                    (!clean.is_empty()
                        && clean.iter().all(|member| {
                            !member.has_infer()
                                && !matches!(
                                    member.kind(),
                                    InferTy::Function { .. } | InferTy::Unknown
                                )
                        }))
                    .then(|| syntactic_union(&clean))
                }
                _ => None,
            };
            if !callee_fn_ty.has_error() && !callee_fn_ty.has_infer() {
                self.report(PendingDiag::NotCallable {
                    expr: callee,
                    ty: callee_fn_ty.clone(),
                });
            } else if let Some(clean) = concrete_uncallable_union() {
                self.report(PendingDiag::NotCallable {
                    expr: callee,
                    ty: clean,
                });
            }
            for arg in args {
                self.infer_expr(body, arg.expr, &Expectation::None);
            }
            return Ty::error();
        };
        let callee_throws = throws.clone();
        if matches!(callee_throws.kind(), InferTy::Unknown)
            && let Some(param) = self.unknown_throws_param_of_callee(callee)
        {
            if param.callee.is_none() {
                self.own_unknown_param_callees
                    .insert(callee, param.param.clone());
            }
            self.unknown_throws_params.insert(callee, param.clone());
            self.unknown_throws_params.insert(call, param);
        }
        self.record_throw(callee, &callee_throws);
        let params: Vec<baml_type::interned::InferFunctionParamTy> = params
            .iter()
            .skip(usize::from(bound_receiver))
            .cloned()
            .collect();
        let ret = ret.clone();
        let matched: Vec<Option<usize>> = args
            .iter()
            .enumerate()
            .map(|(index, arg)| match &arg.label {
                Some(label) => params
                    .iter()
                    .position(|param| param.name.as_ref() == Some(label))
                    .or_else(|| params.get(index).map(|_| index)),
                None => params.get(index).map(|_| index),
            })
            .collect();
        let label_fallback: Vec<bool> = args
            .iter()
            .map(|arg| {
                arg.label.as_ref().is_some_and(|label| {
                    !params
                        .iter()
                        .any(|param| param.name.as_ref() == Some(label))
                })
            })
            .collect();
        let is_lambda_arg =
            |arg: &baml_compiler2_ast::CallArg| matches!(body.exprs[arg.expr], Expr::Lambda(_));
        for pass in 0..2 {
            for (index, arg) in args.iter().enumerate() {
                if (pass == 0) == is_lambda_arg(arg) {
                    continue;
                }
                match matched[index] {
                    Some(param_index) => {
                        self.check_expr(body, arg.expr, &params[param_index].ty);
                    }
                    None => {
                        self.infer_expr(body, arg.expr, &Expectation::None);
                    }
                }
            }
        }
        let mut slots: Vec<Option<ExprId>> = vec![None; params.len()];
        for (index, arg) in args.iter().enumerate() {
            if let Some(param_index) = matched[index]
                && slots[param_index].is_none()
                && !label_fallback[index]
            {
                slots[param_index] = Some(arg.expr);
            }
        }
        {
            let provided = args.len();
            let required = params
                .iter()
                .filter(|param| param.mode == baml_type::FunctionParamMode::Required)
                .count();
            let reports_before = self.journals.pending_diags.len();
            if provided > params.len() {
                self.report(PendingDiag::ArgCountMismatch {
                    expr: call,
                    expected: params.len(),
                    got: provided,
                });
            } else {
                let saw_named = args.iter().any(|arg| arg.label.as_ref().is_some());
                let unfilled: Vec<usize> = (0..params.len())
                    .filter(|&param_index| {
                        params[param_index].mode == baml_type::FunctionParamMode::Required
                            && slots[param_index].is_none()
                    })
                    .collect();
                if !unfilled.is_empty() {
                    if saw_named {
                        for param_index in unfilled {
                            if let Some(name) = params[param_index].name.clone() {
                                self.report(PendingDiag::MissingNamedArg { expr: call, name });
                            } else {
                                self.report(PendingDiag::ArgCountMismatch {
                                    expr: call,
                                    expected: required,
                                    got: provided,
                                });
                                break;
                            }
                        }
                    } else {
                        self.report(PendingDiag::ArgCountMismatch {
                            expr: call,
                            expected: required,
                            got: provided,
                        });
                    }
                }
            }
            if self.journals.pending_diags.len() > reports_before {
                for param in &params {
                    self.table.taint_vars_in(&param.ty);
                }
            }
            let mut seen_named = false;
            let mut seen_labels: Vec<&baml_type::Name> = Vec::new();
            for (index, arg) in args.iter().enumerate() {
                match &arg.label {
                    Some(label) => {
                        let duplicates_binding = !label_fallback[index]
                            && matched[index].is_some_and(|param_index| {
                                slots[param_index].is_some_and(|first| first != arg.expr)
                            });
                        if seen_labels.contains(&label) || duplicates_binding {
                            self.report(PendingDiag::DuplicateNamedArg {
                                expr: arg.expr,
                                name: label.clone(),
                            });
                        }
                        seen_labels.push(label);
                        seen_named = true;
                    }
                    None if seen_named => {
                        self.report(PendingDiag::PositionalAfterNamed { expr: arg.expr });
                    }
                    None => {
                        if let Some(param_index) = matched[index]
                            && params[param_index].mode == baml_type::FunctionParamMode::Optional
                            && let Some(name) = params[param_index].name.clone()
                        {
                            self.report(PendingDiag::PositionalDefaultedArg {
                                expr: arg.expr,
                                name,
                            });
                        }
                    }
                }
            }
            for arg in args {
                if let Some(label) = &arg.label
                    && !params
                        .iter()
                        .any(|param| param.name.as_ref() == Some(label))
                {
                    self.report(PendingDiag::UnknownNamedArg {
                        expr: call,
                        name: label.clone(),
                    });
                }
            }
        }
        let bindings: Vec<ParamBinding> = slots
            .iter()
            .enumerate()
            .filter_map(|(param_index, slot)| match slot {
                Some(arg) => Some(ParamBinding::Provided {
                    param_index,
                    arg: *arg,
                }),
                None => match &params[param_index] {
                    param if param.mode == baml_type::FunctionParamMode::Optional => param
                        .name
                        .clone()
                        .map(|param_name| ParamBinding::OmittedDefault {
                            param_index,
                            param_name,
                        }),
                    _ => None,
                },
            })
            .collect();
        let plan = self.result.call_plans.entry(call).or_default();
        plan.argument_layout =
            baml_type::CallLayout::from_modes(params.iter().map(|p| (p.name.clone(), p.mode)));
        plan.bindings = bindings;
        ret
    }

    fn infer_callee(&mut self, body: &ExprBody, call: ExprId, callee: ExprId) -> (Ty, bool) {
        if let Expr::QualifiedPath { member, .. } = &body.exprs[callee] {
            let member = member.clone();
            let fn_ty =
                self.qualified_path_value(callee, &member, OwnArgs::Call(call), Some(callee));
            self.result.type_of_expr.insert(callee, fn_ty.clone());
            return (fn_ty, false);
        }
        if let Expr::Path(segments) = &body.exprs[callee]
            && segments.len() >= 2
            && (!self.path_resolves_locally(callee)
                || self.qualified_path_root_is_top_level_let(segments))
        {
            let segments = segments.clone();
            let head = self.item_head(callee, &segments);
            let (prefix, member) = segments.split_at(segments.len() - 1);
            if let Some(fn_ty) = self.interface_static_value(
                head,
                prefix,
                &member[0],
                OwnArgs::Call(call),
                call,
                Some(callee),
            ) {
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                return (fn_ty, false);
            }
        }
        if let Expr::Path(segments) = &body.exprs[callee]
            && let [root, member] = segments.segments()
            && root.as_str() == "default"
            && !self.path_resolves_locally(callee)
        {
            let member = member.clone();
            if let Some(interface_member) = self.default_member(&member) {
                let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                self.result.type_of_expr.insert(callee, ty.clone());
                return (ty, bound);
            }
        }
        if let Expr::Path(segments) = &body.exprs[callee]
            && (!self.path_resolves_locally(callee)
                || self.qualified_path_root_is_top_level_let(segments))
            && let head = self.item_head(callee, segments)
            && !self.template_param_heads(head, segments)
        {
            let head = if self.scoped_type_param_heads(head, segments) {
                PathHead::Plain
            } else {
                head
            };
            if let Some(ResolvedValue::Source(
                baml_compiler2_hir::contributions::Definition::Function(function),
            )) = self.lower.resolve_value(head, segments)
            {
                let signature = function_signature(self.db, function);
                let callee_name = baml_compiler2_hir::item_data::function_data(self.db, function)
                    .name
                    .clone();
                let instantiation = self.instantiation_args_at(
                    call,
                    &signature.generic_params,
                    Some(&callee_name),
                    crate::lower::TypePosition::Existential,
                );
                let instantiation = self.write_call_type_args(call, &instantiation, 0);
                self.register_callable_instantiation(
                    DeclRef::Source(function),
                    &instantiation,
                    call,
                );
                let fn_ty = instantiate_callable_signature(
                    self.db,
                    DeclRef::Source(function),
                    &instantiation,
                );
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                self.write_member_resolution(
                    callee,
                    MemberResolution::Free {
                        func: DeclRef::Source(function),
                    },
                );
                return (fn_ty, false);
            }
            if let Some(ResolvedValue::External(function)) =
                self.lower.resolve_value(head, segments)
            {
                let callable = DeclRef::External(function);
                let row = extern_function_row(self.db, function);
                let instantiation = self.instantiation_args_at(
                    call,
                    &row.generic_params,
                    Some(&row.name),
                    crate::lower::TypePosition::Existential,
                );
                let instantiation = self.write_call_type_args(call, &instantiation, 0);
                self.register_callable_instantiation(callable, &instantiation, call);
                let fn_ty = instantiate_callable_signature(self.db, callable, &instantiation);
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                self.write_member_resolution(callee, MemberResolution::Free { func: callable });
                return (fn_ty, false);
            }
            if segments.len() >= 2 {
                let (prefix, member) = segments.split_at(segments.len() - 1);
                if let Some(fn_ty) = self.class_static_value(
                    head,
                    prefix,
                    &member[0],
                    OwnArgs::Call(call),
                    call,
                    Some(callee),
                ) {
                    self.result.type_of_expr.insert(callee, fn_ty.clone());
                    return (fn_ty, false);
                }
            }
        }
        match &body.exprs[callee] {
            Expr::MemberAccess { base, member } => {
                let member = member.clone();
                if let Expr::Path(segments) = &body.exprs[*base]
                    && !self.path_resolves_locally(*base)
                {
                    let base_expr = *base;
                    let segments = segments.clone();
                    let head = self.item_head(base_expr, &segments);
                    if let Some(fn_ty) = self.type_qualified_member_callee(
                        call, base_expr, head, &segments, &member, callee,
                    ) {
                        self.result.type_of_expr.insert(callee, fn_ty.clone());
                        return (fn_ty, false);
                    }
                }

                let receiver = self.infer_expr(body, *base, &Expectation::None);
                let (ty, bound, resolution) = self.member_callee(call, callee, &receiver, &member);
                self.result.type_of_expr.insert(callee, ty.clone());
                if let Some(resolution) = resolution {
                    self.write_member_resolution(callee, resolution);
                }
                return (ty, bound);
            }
            Expr::OptionalMemberAccess { base, member } => {
                let member = member.clone();

                let receiver = self.infer_expr(body, *base, &Expectation::None);
                let nonnull = self.peel_chain_null(callee, &receiver);
                let (ty, bound, resolution) = self.member_callee(call, callee, &nonnull, &member);
                self.result.type_of_expr.insert(callee, ty.clone());
                if let Some(resolution) = resolution {
                    self.write_member_resolution(callee, resolution);
                }
                return (ty, bound);
            }
            Expr::Path(segments)
                if segments.len() >= 2
                    && (self.path_resolves_locally(callee)
                        || self
                            .template_param_heads(self.item_head(callee, segments), segments)) =>
            {
                let segments = segments.clone();
                let root = if self.path_resolves_locally(callee) {
                    self.infer_path(callee)
                } else {
                    segments
                        .first()
                        .and_then(|root| self.template_param_ty(root))
                        .unwrap_or_else(Ty::error)
                };
                let (receiver, mut steps) =
                    self.walk_path_members(callee, root, &segments[1..segments.len() - 1]);
                let member = segments.last().expect("checked len");
                let (ty, bound, resolution) = self.member_callee(call, callee, &receiver, member);
                self.result.type_of_expr.insert(callee, ty.clone());
                steps.push(ResolvedPathSegment {
                    ty: ty.clone(),
                    resolution,
                });
                self.write_resolved_path(callee, steps);
                return (ty, bound);
            }
            Expr::Path(segments) if segments.len() >= 2 => {
                let segments = segments.clone();
                let (receiver_segments, member) = segments.split_at(segments.len() - 1);
                let head = self.item_head(callee, &segments);
                if let Some((binding, root_len)) = self.global_root(head, receiver_segments) {
                    self.result.global_roots.insert(
                        callee,
                        GlobalRoot {
                            binding,
                            segments: root_len,
                        },
                    );
                    let root = self.global_value_ty(binding).unwrap_or_else(Ty::error);
                    let (receiver, mut steps) =
                        self.walk_path_members(callee, root, &receiver_segments[root_len..]);
                    let (ty, bound, resolution) =
                        self.member_callee(call, callee, &receiver, &member[0]);
                    self.result.type_of_expr.insert(callee, ty.clone());
                    steps.push(ResolvedPathSegment {
                        ty: ty.clone(),
                        resolution,
                    });
                    self.write_resolved_path(callee, steps);
                    return (ty, bound);
                }
            }
            _ => {}
        }
        (self.infer_expr(body, callee, &Expectation::None), false)
    }

    fn member_callee(
        &mut self,
        call: ExprId,
        member_expr: ExprId,
        receiver: &Ty,
        member: &baml_type::Name,
    ) -> (Ty, bool, Option<MemberResolution<'db, Ty>>) {
        let resolved = self.structurally_resolve(receiver);
        let candidate =
            crate::method_resolution::lookup_method(self.db, &self.facts, &resolved, member);
        if member.as_str().parse::<u32>().is_ok() {
            self.report(PendingDiag::FunctionFieldNeedsParens { expr: member_expr });
            return (Ty::error(), false, None);
        }
        if let InferTy::Union(union_members) = resolved.kind() {
            let union_members = union_members.to_vec();
            match crate::method_resolution::lookup_union_member(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                &union_members,
                member,
            ) {
                crate::method_resolution::UnionMemberLookup::Found(interface_member) => {
                    if self.reject_selfless_instance_member(&interface_member, member, member_expr)
                    {
                        return (Ty::error(), false, None);
                    }
                    let resolution = self.declarer_resolution(
                        &interface_member.declarer,
                        member,
                        Receiver::Bound,
                    );
                    let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                    return (ty, bound, resolution);
                }
                crate::method_resolution::UnionMemberLookup::AssociatedTypeConflict {
                    is_method,
                    types,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::UnionAssociatedTypeConflict {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            is_method,
                            types,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::Ambiguous { sources, is_field } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::AmbiguousMember {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            sources,
                            is_field,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::SelfRestricted {
                    interface,
                    position,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::SelfRestrictedMember {
                            expr: member_expr,
                            interface,
                            member: member.clone(),
                            position,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::NoCommonInterface => {}
            }
        }
        if candidate.is_some()
            && let Some((sources, is_field)) = crate::method_resolution::concrete_member_ambiguity(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                member,
            )
        {
            if !self.suppressed(Suppress::MemberProbe) {
                self.report(PendingDiag::AmbiguousMember {
                    expr: member_expr,
                    base: resolved.clone(),
                    member: member.clone(),
                    sources,
                    is_field,
                });
            }
            return (Ty::error(), false, None);
        }
        let Some(candidate) = candidate else {
            match crate::method_resolution::lookup_interface_member(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                member,
            ) {
                crate::method_resolution::InterfaceMemberLookup::Found(interface_member) => {
                    if self.reject_selfless_instance_member(&interface_member, member, member_expr)
                    {
                        return (Ty::error(), false, None);
                    }
                    let resolution = self.declarer_resolution(
                        &interface_member.declarer,
                        member,
                        Receiver::Bound,
                    );
                    let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                    return (ty, bound, resolution);
                }
                crate::method_resolution::InterfaceMemberLookup::Ambiguous {
                    sources,
                    is_field,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::AmbiguousMember {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            sources,
                            is_field,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::FieldRequiresProjection {
                    interface,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::FieldRequiresProjection {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            interface,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::SelfRestricted {
                    interface,
                    position,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::SelfRestrictedMember {
                            expr: member_expr,
                            interface,
                            member: member.clone(),
                            position,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::NotFound => {}
            }
            if resolved.has_infer()
                && let Some(interface_member) = self.probe_impl_member(&resolved, member, call)
            {
                if !self.suppressed(Suppress::MemberProbe)
                    && self
                        .declarer_resolution(&interface_member.declarer, member, Receiver::Bound)
                        .is_some_and(|res| is_cleanup_method_resolution(self.db, &res))
                {
                    self.report(PendingDiag::ExplicitCleanupCall { expr: member_expr });
                }
                let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                return (ty, bound, None);
            }
            let (field, field_resolution) = self.with_suppressed(Suppress::MemberProbe, |this| {
                this.field_access_resolved(call, &resolved, member)
            });
            if matches!(
                field_resolution,
                Some(
                    MemberResolution::Field { .. } | MemberResolution::InterfaceVirtualField { .. }
                )
            ) {
                self.report(PendingDiag::FunctionFieldNeedsParens { expr: member_expr });
                return (Ty::error(), false, None);
            }
            if field.has_error() && !self.suppressed(Suppress::MemberProbe) && !resolved.has_error()
            {
                if resolved.has_infer() {
                    self.table.taint_vars_in(&resolved);
                    self.report(PendingDiag::ReceiverTypeMustBeKnown {
                        expr: member_expr,
                        member: member.clone(),
                    });
                } else if matches!(resolved.kind(), InferTy::Union(..)) {
                    self.report(PendingDiag::UnionNoCommonInterface {
                        expr: call,
                        base: resolved.clone(),
                        member: member.clone(),
                    });
                } else {
                    self.report(PendingDiag::UnresolvedMember {
                        expr: call,
                        base: resolved.clone(),
                        member: member.clone(),
                    });
                }
            }
            return (field, false, field_resolution);
        };
        let crate::method_resolution::MethodCandidate { method, class_args } = candidate;
        if self.reject_selfless_inherent_method(method, member, member_expr) {
            return (Ty::error(), false, None);
        }
        let own_params = callable_signature(self.db, method).generic_params.clone();
        let method_name = callable_display_name(self.db, method).clone();
        let class_count = class_args.len();
        let mut instantiation = class_args;
        let position = if self.is_reflect_package_function_lookup(method) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        instantiation.extend(self.instantiation_args_at(
            call,
            &own_params,
            Some(&method_name),
            position,
        ));
        let instantiation = self.write_call_type_args(call, &instantiation, class_count);
        self.register_callable_instantiation(method, &instantiation, call);
        let fn_ty = instantiate_callable_signature(self.db, method, &instantiation);
        let bound = callable_takes_self(self.db, method);
        let resolution = MemberResolution::Method {
            callee: MethodCallee::Inherent(method),
            receiver: if bound {
                Receiver::Bound
            } else {
                Receiver::Unbound
            },
        };
        (fn_ty, bound, Some(resolution))
    }

    fn default_receiver_target(&mut self) -> Option<(InferInterface, Ty)> {
        let function = self.owner_function()?;
        let target =
            baml_compiler2_hir::item_data::method_interface_target(self.db, function).as_ref()?;
        let target_ty = self.lower.lower_type_ref_at(
            &target.type_refs,
            target.target,
            crate::lower::TypePosition::ConstraintHead,
        );
        let target_interned = crate::impls::interned_ty(&crate::lower::reject_holes(&target_ty));
        let InferTy::Interface(name, args, pins) = target_interned.kind() else {
            return None;
        };
        let self_ty = match baml_compiler2_hir::item_data::method_owner(self.db, function) {
            Some(baml_compiler2_hir::item_data::MethodOwner::Impl(impl_loc)) => {
                crate::impls::interned_ty(&crate::lower::impl_self_ty(self.db, impl_loc))
            }
            _ => return None,
        };
        Some((
            InferInterface::new(name.clone(), args.clone(), pins.clone()),
            self_ty,
        ))
    }

    fn default_member(
        &mut self,
        member: &baml_type::Name,
    ) -> Option<crate::method_resolution::InterfaceMember<'db>> {
        let (target, self_ty) = self.default_receiver_target()?;
        let Some(baml_compiler2_hir::contributions::Definition::Interface(interface)) =
            self.facts.definition_of(&target.name)
        else {
            return None;
        };
        let data = baml_compiler2_hir::item_data::interface_data(self.db, interface);
        let provided = data.fields.iter().any(|field| field.name == *member)
            || data.methods.iter().any(|&method| {
                baml_compiler2_hir::item_data::function_has_body(self.db, method)
                    && baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            });
        if !provided {
            return None;
        }
        crate::method_resolution::member_on_interface(
            self.db,
            &self.facts,
            &target,
            &self_ty,
            member,
            false,
        )
    }

    fn interface_member_callee(
        &mut self,
        interface_member: crate::method_resolution::InterfaceMember<'db>,
        call: ExprId,
        bind_self: bool,
    ) -> (Ty, bool) {
        if !interface_member.is_method {
            self.report(PendingDiag::FunctionFieldNeedsParens { expr: call });
            return (Ty::error(), false);
        }
        let bound = interface_member.is_method
            && bind_self
            && self.interface_member_takes_self(&interface_member);
        if let Some(crate::method_resolution::PendingOwnGenerics {
            callable,
            prefix,
            arms,
        }) = interface_member.pending_own
        {
            let own_params = callable_signature(self.db, callable).generic_params.clone();
            let method_name = callable_display_name(self.db, callable).clone();
            let own_offset = prefix.len();
            let mut instantiation = prefix;
            instantiation.extend(self.instantiation_args_at(
                call,
                &own_params,
                Some(&method_name),
                crate::lower::TypePosition::Existential,
            ));
            let instantiation = self.write_call_type_args(call, &instantiation, own_offset);
            self.register_callable_instantiation(callable, &instantiation, call);
            return (
                crate::method_resolution::instantiate_member_signature(
                    self.db,
                    &self.facts,
                    callable,
                    &instantiation,
                    arms.as_deref(),
                ),
                bound,
            );
        }
        if let crate::method_resolution::MemberDeclarer::ImplMethod {
            frame_type_args, ..
        } = &interface_member.declarer
        {
            let frame_type_args = frame_type_args.clone();
            self.write_call_type_args(call, &frame_type_args, frame_type_args.len());
        } else if matches!(
            &interface_member.declarer,
            crate::method_resolution::MemberDeclarer::VirtualMethod {
                method: DeclRef::External(_),
                ..
            }
        ) {
            self.result.call_plans.entry(call).or_default();
        }
        (interface_member.ty, bound)
    }

    fn report_unspecialized_generic_method_value(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
        inferred: &Ty,
    ) {
        if matches!(body.exprs[expr], Expr::GenericApply { .. }) {
            return;
        }
        let Some(resolution) = self.result.member_resolutions.get(&expr).cloned() else {
            return;
        };
        let reference = body.display_expr(expr);
        let had_context =
            expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
        let callable = match &resolution {
            MemberResolution::Method { callee, receiver } => callee
                .callable(self.db)
                .map(|func| (func, *receiver == Receiver::Bound)),
            MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::Free { .. }
            | MemberResolution::InterfaceVirtualField { .. } => None,
        };
        let Some((method, receiver_is_bound)) = callable else {
            return;
        };
        let user_params = callable_user_generic_params(self.db, method);
        if user_params.is_empty() {
            return;
        }
        let generic_params = user_params
            .iter()
            .map(|(param, _)| param.name().clone())
            .collect();
        let specialization_example_is_safe =
            user_params.iter().all(|(_, bounds)| bounds.is_empty());
        let user_param_tys: Vec<baml_type::ParamTy> =
            user_params.into_iter().map(|(param, _)| param).collect();
        let signature = callable_signature(self.db, method);
        let throws = callable_throws_of(self.db, method);
        let has_phantom_param = user_param_tys
            .iter()
            .any(|param| !signature_mentions_param(signature, throws, param));
        let specialization_syntax_available = matches!(body.exprs[expr], Expr::Path(_));
        let mut inference_evidence = vec![inferred.clone()];
        if let Some(plan) = self.result.call_plans.get(&expr) {
            inference_evidence.extend(
                user_param_tys
                    .iter()
                    .filter_map(|param| plan.type_args.get(param.index() as usize).cloned()),
            );
        }
        self.report(PendingDiag::GenericFunctionValueNotSpecialized {
            expr,
            name: callable_display_name(self.db, method).clone(),
            reference,
            inference_evidence,
            specialization_args: None,
            unconditional: !had_context || has_phantom_param,
            had_expected_type: had_context,
            generic_params,
            binding_name: initializer_binding_name(body, expr),
            function_shape: (!has_phantom_param)
                .then(|| {
                    generic_function_value_shape(
                        &self.viewpoint(),
                        self.db,
                        method,
                        &user_param_tys,
                        receiver_is_bound,
                        false,
                    )
                })
                .flatten(),
            annotation_ty: (specialization_example_is_safe && !has_phantom_param)
                .then(|| inferred.clone()),
            specialization_example_is_safe,
            specialization_syntax_available,
        });
    }

    fn resolve_value_path(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        segments: &[baml_type::Name],
        expected: &Expectation,
    ) -> Ty {
        let head = self.item_head(expr, segments);
        let lexical_head = self.scoped_type_param_heads(head, segments);
        let head = if lexical_head { PathHead::Plain } else { head };
        let top_level_let_qualified_item = self.qualified_path_root_is_top_level_let(segments)
            && matches!(
                self.lower.resolve_value(head, segments),
                Some(ResolvedValue::Source(Definition::Function(_)) | ResolvedValue::External(_))
            );
        if self.path_resolves_locally(expr) && !top_level_let_qualified_item {
            let root_ty = self.infer_path(expr);
            let (ty, steps) = self.walk_path_members(expr, root_ty, &segments[1..]);
            self.write_resolved_path(expr, steps);
            return ty;
        }
        if self.template_param_heads(head, segments)
            && let Some(root_ty) = segments
                .first()
                .and_then(|root| self.template_param_ty(root))
        {
            let (ty, steps) = self.walk_path_members(expr, root_ty, &segments[1..]);
            self.write_resolved_path(expr, steps);
            return ty;
        }
        if let Some(ResolvedValue::Source(
            baml_compiler2_hir::contributions::Definition::Function(function),
        )) = self.lower.resolve_value(head, segments)
        {
            let had_context =
                expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
            let signature = function_signature(self.db, function);
            let instantiation: Vec<Ty> = signature
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let data = baml_compiler2_hir::item_data::function_data(self.db, function);
            if data.generic_params.is_empty() {
            } else {
                let user_params = function_user_generic_params(self.db, function, signature);
                let generic_params = user_params
                    .iter()
                    .map(|param| param.name().clone())
                    .collect();
                let specialization_example_is_safe = data
                    .generic_params
                    .iter()
                    .all(|param| param.bounds.is_empty());
                let has_phantom_param = user_params.iter().any(|param| {
                    !signature_mentions_param(
                        callable_signature(self.db, DeclRef::Source(function)),
                        &signature.throws,
                        param,
                    )
                });
                let inference_evidence = user_params
                    .iter()
                    .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                    .collect();
                self.report(PendingDiag::GenericFunctionValueNotSpecialized {
                    expr,
                    name: data.name.clone(),
                    reference: segments
                        .iter()
                        .map(baml_type::Name::as_str)
                        .collect::<Vec<_>>()
                        .join("."),
                    inference_evidence,
                    specialization_args: Some(
                        user_params
                            .iter()
                            .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                            .collect(),
                    ),
                    unconditional: !had_context,
                    had_expected_type: had_context,
                    generic_params,
                    binding_name: initializer_binding_name(body, expr),
                    function_shape: (!has_phantom_param)
                        .then(|| {
                            generic_function_value_shape(
                                &self.viewpoint(),
                                self.db,
                                DeclRef::Source(function),
                                user_params,
                                false,
                                false,
                            )
                        })
                        .flatten(),
                    annotation_ty: (specialization_example_is_safe && !has_phantom_param).then(
                        || {
                            instantiate_callable_signature(
                                self.db,
                                DeclRef::Source(function),
                                &instantiation,
                            )
                        },
                    ),
                    specialization_example_is_safe,
                    specialization_syntax_available: true,
                });
            }
            if !data.generic_params.is_empty() {
                self.write_call_type_args(expr, &instantiation, 0);
                self.register_callable_instantiation(
                    DeclRef::Source(function),
                    &instantiation,
                    expr,
                );
            }
            self.write_member_resolution(
                expr,
                MemberResolution::Free {
                    func: DeclRef::Source(function),
                },
            );
            return instantiate_callable_signature(
                self.db,
                DeclRef::Source(function),
                &instantiation,
            );
        }
        if let Some(ResolvedValue::External(function)) = self.lower.resolve_value(head, segments) {
            let had_context =
                expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
            let callable = DeclRef::External(function);
            let row = extern_function_row(self.db, function);
            let instantiation: Vec<Ty> = row
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let user = callable_user_generic_params(self.db, callable);
            if !user.is_empty() {
                let user_params: Vec<_> = user.iter().map(|(param, _)| param.clone()).collect();
                let generic_params = user_params
                    .iter()
                    .map(|param| param.name().clone())
                    .collect();
                let specialization_example_is_safe =
                    user.iter().all(|(_, bounds)| bounds.is_empty());
                let shape_ty =
                    generic_function_value_ty(self.db, callable, &user_params, false, false);
                let has_phantom_param = user_params
                    .iter()
                    .any(|param| !ty_mentions_param(&shape_ty, param));
                let inference_evidence = user_params
                    .iter()
                    .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                    .collect();
                self.report(PendingDiag::GenericFunctionValueNotSpecialized {
                    expr,
                    name: row.name.clone(),
                    reference: segments
                        .iter()
                        .map(baml_type::Name::as_str)
                        .collect::<Vec<_>>()
                        .join("."),
                    inference_evidence,
                    specialization_args: Some(
                        user_params
                            .iter()
                            .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                            .collect(),
                    ),
                    unconditional: !had_context,
                    had_expected_type: had_context,
                    generic_params,
                    binding_name: initializer_binding_name(body, expr),
                    function_shape: (!has_phantom_param)
                        .then(|| {
                            self.viewpoint()
                                .source_text(&rendered_plain(&shape_ty))
                                .ok()
                        })
                        .flatten(),
                    annotation_ty: (specialization_example_is_safe && !has_phantom_param)
                        .then(|| instantiate_callable_signature(self.db, callable, &instantiation)),
                    specialization_example_is_safe,
                    specialization_syntax_available: true,
                });
            }
            if !user.is_empty() {
                self.write_call_type_args(expr, &instantiation, 0);
                self.register_callable_instantiation(callable, &instantiation, expr);
            }
            self.write_member_resolution(expr, MemberResolution::Free { func: callable });
            return instantiate_callable_signature(self.db, callable, &instantiation);
        }
        if segments.len() >= 2 {
            let (prefix, member) = segments.split_at(segments.len() - 1);
            if let Some(fn_ty) = self
                .interface_static_value(head, prefix, &member[0], OwnArgs::Fresh, expr, Some(expr))
                .or_else(|| {
                    self.class_static_value(
                        head,
                        prefix,
                        &member[0],
                        OwnArgs::Fresh,
                        expr,
                        Some(expr),
                    )
                })
            {
                return fn_ty;
            }
        }
        if let [root, member] = segments
            && root.as_str() == "default"
            && let Some(interface_member) = self.default_member(&member.clone())
        {
            return self.interface_member_value(interface_member, expr);
        }
        if let Some(ty) = self.enum_variant_value(head, segments, Some(expr)) {
            return ty;
        }
        if lexical_head
            && let [root, member, ..] = segments
            && let Some(param) = self
                .scoped_type_param(root)
                .or_else(|| self.lower.lexical_generic(root))
                .cloned()
        {
            self.report(PendingDiag::UnresolvedMember {
                expr,
                base: Ty::from_plain(&baml_type::Ty::TypeVar(param)),
                member: member.clone(),
            });
            return Ty::error();
        }
        if let Some((binding, root_len)) = self.global_root(head, segments) {
            self.result.global_roots.insert(
                expr,
                GlobalRoot {
                    binding,
                    segments: root_len,
                },
            );
            let Some(root_ty) = self.global_value_ty(binding) else {
                return Ty::error();
            };
            let (ty, steps) = self.walk_path_members(expr, root_ty, &segments[root_len..]);
            self.write_resolved_path(expr, steps);
            return ty;
        }
        if self.lower.resolve_value(head, segments).is_none() {
            let failed = (1..segments.len()).rev().find_map(|cut| {
                let prefix = &segments[..cut];
                (self.lower.resolve_type_definition(head, prefix).is_some()
                    || self
                        .lower
                        .resolve_exported_type_definition(head, prefix)
                        .is_some()
                    || self.lower.resolve_value(head, prefix).is_some())
                .then(|| segments[cut].clone())
            });
            let suggestions = match &failed {
                Some(_) => Box::default(),
                None => self.lower.value_suggestions(segments),
            };
            let name = failed.unwrap_or_else(|| {
                baml_type::Name::new(
                    segments
                        .iter()
                        .map(smol_str::SmolStr::as_str)
                        .collect::<Vec<_>>()
                        .join("."),
                )
            });
            if let Some(package) = self.lower.package_shadowed_by_item(head, segments) {
                self.report(PendingDiag::ItemShadowsPackage {
                    expr,
                    name: package,
                });
            }
            if let Some(shorthand_name) = self.property_shorthand_values.get(&expr).cloned() {
                let locals = self.local_binding_names_at(expr);
                let suggestions =
                    crate::diagnostics::similar_name_suggestions(&shorthand_name, locals.iter());
                self.report(PendingDiag::UnresolvedShorthand {
                    expr,
                    name: shorthand_name,
                    suggestions,
                });
            } else {
                self.report(PendingDiag::UnresolvedName {
                    expr,
                    name,
                    suggestions,
                });
            }
        }
        Ty::error()
    }

    fn own_instantiation_with_bounds(
        &mut self,
        own: OwnArgs,
        params: &[baml_type::ParamTy],
        callee: &baml_type::Name,
        anchor: ExprId,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        match own {
            OwnArgs::Call(call) => {
                self.instantiation_args_at_offset(call, 0, params, Some(callee), position)
            }
            OwnArgs::CallSkip(call, skip) => {
                self.instantiation_args_at_offset(call, skip, params, Some(callee), position)
            }
            OwnArgs::Fresh => params
                .iter()
                .map(|param| self.fresh_required_arg(param, anchor))
                .collect(),
        }
    }

    fn item_projection_value(
        &mut self,
        interface: InterfaceRef<'db>,
        written: Option<&WrittenQualifier>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let qself = written.and_then(|written| written.qself.as_ref());
        let (method, frame, pinned, iface_qtn): (
            FunctionRef<'db>,
            std::borrow::Cow<'db, [baml_type::ParamTy]>,
            usize,
            baml_type::DeclName,
        ) = match interface {
            DeclRef::Source(interface) => {
                let method = self.interface_method_loc(interface, member)?;
                (
                    DeclRef::Source(method),
                    std::borrow::Cow::Borrowed(
                        function_signature(self.db, method)
                            .generic_params
                            .as_slice(),
                    ),
                    baml_compiler2_hir::item_data::interface_data(self.db, interface)
                        .generic_params
                        .len(),
                    crate::interfaces::interface_loc_qtn(self.db, interface).unwrap_or_else(|| {
                        unreachable!("a resolved interface item has a source QTN")
                    }),
                )
            }
            DeclRef::External(interface) => {
                let method = extern_interface_method(self.db, interface.head(self.db), member)?;
                (
                    DeclRef::External(method),
                    callable_generic_frame(self.db, DeclRef::External(method)).params,
                    crate::extern_loc::extern_interface_row(self.db, interface)
                        .generic_params
                        .len(),
                    interface.head(self.db).clone(),
                )
            }
        };
        let Some((self_param, after_self)) = frame.split_first() else {
            unreachable!("an interface method's generic frame always opens with `Self`")
        };
        debug_assert_eq!(
            self_param.name().as_str(),
            "Self",
            "interface method frame must open with the `Self` slot"
        );

        debug_assert!(
            pinned <= after_self.len(),
            "interface method frame is shorter than the interface it was built from"
        );
        let (frame_params, own_params) = after_self.split_at(pinned.min(after_self.len()));

        let mut instantiation = Vec::with_capacity(frame.len());
        let self_slot = match qself {
            Some(written) => written.clone(),
            None => self.fresh_required_arg(self_param, anchor),
        };
        let dispatch = crate::callable::callable_self_dispatch(self.db, method);
        let iface_ref = InferInterface::new(
            iface_qtn.clone(),
            written.map_or_else(Box::default, |written| {
                written.generics.iter().cloned().collect()
            }),
            Box::new([]),
        );
        self.report(PendingDiag::ItemProjectionSelfSlot {
            expr: anchor,
            var: self_slot.clone(),
            interface: iface_ref,
            member: member.clone(),
            dispatch,
            value_position: matches!(own, OwnArgs::Fresh),
        });
        instantiation.push(self_slot);
        for (index, param) in frame_params.iter().enumerate() {
            let realized_arg = written.and_then(|written| written.generics.get(index).cloned());
            instantiation.push(match realized_arg {
                Some(arg) => arg,
                None => self.fresh_required_arg(param, anchor),
            });
        }
        let view = InferInterface::new(iface_qtn.clone(), instantiation[1..].into(), Box::new([]))
            .existential();
        let own_args = self.own_instantiation_with_bounds(
            own,
            own_params,
            member,
            anchor,
            crate::lower::TypePosition::Existential,
        );
        instantiation.extend(own_args);
        if let Some((call, skip)) = own.call_with_skip() {
            instantiation = self.write_call_type_args_with_skip(call, &instantiation, 0, skip);
        } else {
            let plan = self.result.call_plans.entry(anchor).or_default();
            plan.type_args.clone_from(&instantiation);
            plan.own_offset = 0;
        }
        let self_pins = written
            .filter(|written| !written.associated_types.is_empty())
            .map(|written| (&iface_qtn, written.associated_types.as_slice()));
        self.register_callable_instantiation_with_self_pins(
            method,
            &instantiation,
            anchor,
            self_pins,
        );
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Virtual {
                        interface,
                        view,
                        method: member.clone(),
                    },
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            method,
            &instantiation,
        ))
    }

    fn qualified_path_value(
        &mut self,
        expr: ExprId,
        member: &baml_type::Name,
        own: OwnArgs,
        record_at: Option<ExprId>,
    ) -> Ty {
        let Some(anchors) = self.type_refs.qualified_path_anchors.get(&expr).copied() else {
            return Ty::error();
        };
        let member = member.clone();

        let lower = |this: &mut Self, type_ref, position| {
            let (ty, diagnostics) =
                this.lower_body_type_ref_at(type_ref, position, crate::lower::HolePolicy::Allowed);
            this.queue_body_lowering_diagnostics(diagnostics);
            this.check_body_type_ref_wf(type_ref, &ty);
            this.reject_expr_position_holes(&ty, expr)
        };
        let qself = lower(self, anchors.qself, crate::lower::TypePosition::Existential);
        let interface = lower(
            self,
            anchors.interface,
            crate::lower::TypePosition::ConstraintHead,
        );
        if qself.has_error() || interface.has_error() {
            return Ty::error();
        }
        let interface = self.expand_alias_ty(&interface);
        let Some(qualifier) = InferInterface::of_ty(&interface) else {
            self.report(PendingDiag::QualifierNotInterface {
                expr,
                target: interface,
            });
            return Ty::error();
        };
        let qself = self.structurally_resolve(&qself);
        if qself.has_infer() || interface.has_infer() {
            debug_assert!(
                self.journals.pending_diags.iter().any(
                    |diag| matches!(diag, PendingDiag::ExprPositionHole { expr: at } if *at == expr)
                ),
                "an inference variable in a written qualifier must come from a reported hole"
            );
            return Ty::error();
        }

        let qself_plain = self.materialize_ty(&qself);
        let interface_plain = self.materialize_ty(&interface);
        let (determination, diagnostics) = crate::interfaces::determine_member_interface_with_facts(
            self.db,
            self.viewer(),
            &self.facts,
            &qself_plain,
            Some(interface_plain),
            &member,
            crate::interfaces::MemberNamespace::Value,
        );
        for error in diagnostics {
            self.report(PendingDiag::AnnotWf {
                type_ref: anchors.interface,
                error,
            });
        }
        let unresolved_member = |this: &mut Self| {
            if !this.suppressed(Suppress::MemberProbe) {
                this.report(PendingDiag::UnresolvedMember {
                    expr,
                    base: interface.clone(),
                    member: member.clone(),
                });
            }
            Ty::error()
        };
        let realized = match determination {
            crate::interfaces::Determination::Determined(realized) => realized,
            crate::interfaces::Determination::SubjectDoesNotImplementQualifier { .. } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::DoesNotImplement {
                        expr,
                        value: qself,
                        interface,
                        required_for: Vec::new(),
                    });
                }
                return Ty::error();
            }
            crate::interfaces::Determination::Undeclared { .. }
            | crate::interfaces::Determination::Ambiguous(_)
            | crate::interfaces::Determination::InvalidBase => return unresolved_member(self),
            crate::interfaces::Determination::Poisoned => return Ty::error(),
        };

        let Some(interface) = self.interface_ref_for(&qualifier.name) else {
            return unresolved_member(self);
        };
        self.item_projection_value(
            interface,
            Some(&WrittenQualifier {
                qself: Some(qself),
                generics: realized.generics.iter().map(Ty::from_plain).collect(),
                associated_types: Vec::new(),
            }),
            &member,
            own,
            expr,
            record_at,
        )
        .unwrap_or_else(|| unresolved_member(self))
    }

    fn interface_ref_for(&self, qtn: &baml_type::DeclName) -> Option<InterfaceRef<'db>> {
        match self.facts.definition_of(qtn) {
            Some(baml_compiler2_hir::contributions::Definition::Interface(loc)) => {
                Some(DeclRef::Source(loc))
            }
            Some(_) => None,
            None => crate::extern_loc::mounted_interface_loc(self.db, qtn).map(DeclRef::External),
        }
    }

    fn interface_method_loc(
        &self,
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
        member: &baml_type::Name,
    ) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        baml_compiler2_hir::item_data::interface_data(self.db, interface)
            .methods
            .iter()
            .copied()
            .find(|&method| {
                baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            })
    }

    fn interface_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let (interface, pinned, consumed) =
            self.interface_static_method(head, prefix, member, own, anchor)?;
        let own = match (own, consumed) {
            (OwnArgs::Call(call), skip) if skip > 0 => OwnArgs::CallSkip(call, skip),
            (own, _) => own,
        };
        self.item_projection_value(interface, pinned.as_ref(), member, own, anchor, record_at)
    }

    fn class_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let Some((class, pinned, consumed)) = self.static_class_for(head, prefix, own, anchor)
        else {
            let written = self.lower_scoped_type_path(head, prefix);
            if written.contains_error() {
                return None;
            }
            let target = crate::impls::interned_ty(&crate::lower::reject_holes(&written));
            return self.impl_static_value(target, member, own, anchor, record_at);
        };
        let own = match (own, consumed) {
            (OwnArgs::Call(call), skip) if skip > 0 => OwnArgs::CallSkip(call, skip),
            (own, _) => own,
        };
        let inherent = match class {
            DeclRef::Source(class) => self.source_class_static_value(
                class,
                pinned.clone(),
                member,
                own,
                anchor,
                record_at,
            ),
            DeclRef::External(class) => self.extern_class_static_value(
                class,
                pinned.clone(),
                member,
                own,
                anchor,
                record_at,
            ),
        };
        if inherent.is_some() {
            return inherent;
        }
        self.class_impl_static_value(class, pinned, member, own, anchor, record_at)
    }

    fn extern_class_static_value(
        &mut self,
        class: crate::extern_loc::ExternClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let method = extern_class_method(self.db, class.head(self.db), member)?;
        let callable = DeclRef::External(method);
        let row = extern_function_row(self.db, method);
        let frame = callable_generic_frame(self.db, callable).params;
        let position = if self.is_reflect_package_function_lookup(callable) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        let (instantiation, own_offset) = match (own, pinned) {
            (OwnArgs::Call(call), Some(owner_args)) => {
                let own_args = self.instantiation_args_at_offset(
                    call,
                    0,
                    &row.generic_params,
                    Some(member),
                    position,
                );
                let own_offset = owner_args.len();
                let mut instantiation = owner_args;
                instantiation.extend(own_args);
                (instantiation, own_offset)
            }
            (OwnArgs::CallSkip(call, skip), Some(owner_args)) => {
                let own_args = self.instantiation_args_at_offset(
                    call,
                    skip,
                    &row.generic_params,
                    Some(member),
                    position,
                );
                let own_offset = owner_args.len();
                let mut instantiation = owner_args;
                instantiation.extend(own_args);
                (instantiation, own_offset)
            }
            (OwnArgs::Call(call), None) => {
                let instantiation =
                    self.instantiation_args_at(call, &frame, Some(member), position);
                (instantiation, 0)
            }
            (OwnArgs::CallSkip(call, skip), None) => {
                let instantiation =
                    self.instantiation_args_at_offset(call, skip, &frame, Some(member), position);
                (instantiation, 0)
            }
            (OwnArgs::Fresh, Some(mut owner_args)) => {
                owner_args.extend(
                    row.generic_params
                        .iter()
                        .map(|param| self.fresh_required_arg(param, anchor)),
                );
                let offset = owner_args.len() - row.generic_params.len();
                (owner_args, offset)
            }
            (OwnArgs::Fresh, None) => (
                frame
                    .iter()
                    .map(|param| self.fresh_required_arg(param, anchor))
                    .collect(),
                0,
            ),
        };
        let instantiation = if let Some((call, skip)) = own.call_with_skip() {
            let instantiation =
                self.write_call_type_args_with_skip(call, &instantiation, own_offset, skip);
            self.register_callable_instantiation(callable, &instantiation, anchor);
            instantiation
        } else {
            if !instantiation.is_empty() {
                self.write_call_type_args(anchor, &instantiation, 0);
            }
            instantiation
        };
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(callable),
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            callable,
            &instantiation,
        ))
    }

    fn class_impl_static_value(
        &mut self,
        class: ClassRef<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let frame = self.class_ref_generic_frame(class);
        let (args, channel_consumed) = match pinned {
            Some(args) => (args, false),
            None if frame.is_empty() => (Vec::new(), false),
            None => {
                let OwnArgs::Call(call) = own else {
                    return None;
                };
                let written = self.type_refs.expr_type_args.get(&call)?.clone();
                if written.len() != frame.len() {
                    return None;
                }
                let args: Vec<Ty> = written
                    .iter()
                    .map(|type_ref| {
                        let (lowered, diagnostics) = self.lower_body_type_ref_at(
                            *type_ref,
                            crate::lower::TypePosition::Existential,
                            crate::lower::HolePolicy::Allowed,
                        );
                        self.queue_body_lowering_diagnostics(diagnostics);
                        self.check_body_type_ref_wf(*type_ref, &lowered);
                        self.reject_expr_position_holes(&lowered, anchor)
                    })
                    .collect();
                (args, true)
            }
        };
        let qself = crate::lower::class_ty(self.lang(), self.class_ref_name(class), args);
        let own = if channel_consumed {
            OwnArgs::Fresh
        } else {
            own
        };
        self.impl_static_value(qself, member, own, anchor, record_at)
    }

    fn impl_static_value(
        &mut self,
        qself: Ty,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        if qself.has_infer() || qself.has_error() {
            return None;
        }
        let (determination, _) = crate::interfaces::determine_member_interface_with_facts(
            self.db,
            self.viewer(),
            &self.facts,
            &rendered_plain(&qself),
            None,
            member,
            crate::interfaces::MemberNamespace::Value,
        );
        let realized = match determination {
            crate::interfaces::Determination::Determined(realized) => realized,
            crate::interfaces::Determination::Ambiguous(candidates) => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: anchor,
                        base: qself,
                        member: member.clone(),
                        sources: candidates
                            .iter()
                            .map(|iface| {
                                InferInterface::new(
                                    iface.name.clone(),
                                    iface.generics.iter().map(Ty::from_plain).collect(),
                                    iface
                                        .associated_types
                                        .iter()
                                        .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                                        .collect(),
                                )
                            })
                            .collect(),
                        is_field: false,
                    });
                }
                return Some(Ty::error());
            }
            crate::interfaces::Determination::Undeclared { .. }
            | crate::interfaces::Determination::SubjectDoesNotImplementQualifier { .. }
            | crate::interfaces::Determination::InvalidBase
            | crate::interfaces::Determination::Poisoned => return None,
        };
        let interface = self.interface_ref_for(&realized.name)?;
        self.item_projection_value(
            interface,
            Some(&WrittenQualifier {
                qself: Some(qself),
                generics: realized.generics.iter().map(Ty::from_plain).collect(),
                associated_types: Vec::new(),
            }),
            member,
            own,
            anchor,
            record_at,
        )
    }

    fn source_class_static_value(
        &mut self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let method = baml_compiler2_hir::item_data::class_data(self.db, class)
            .methods
            .iter()
            .copied()
            .find(|&method| {
                baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            })?;
        let signature = function_signature(self.db, method);
        let frame = crate::lower::class_generic_frame(self.db, class);
        let position = if self.is_reflect_package_function_lookup(DeclRef::Source(method)) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        let (instantiation, own_offset) = match pinned {
            Some(owner_args) => {
                let own_params = &signature.generic_params[frame.len()..];
                let mut instantiation = owner_args;
                instantiation.extend(
                    self.own_instantiation_with_bounds(own, own_params, member, anchor, position),
                );
                (instantiation, frame.len())
            }
            None => (
                self.own_instantiation_with_bounds(
                    own,
                    &signature.generic_params,
                    member,
                    anchor,
                    position,
                ),
                0,
            ),
        };
        if let Some((call, skip)) = own.call_with_skip() {
            let instantiation =
                self.write_call_type_args_with_skip(call, &instantiation, own_offset, skip);
            self.register_callable_instantiation(DeclRef::Source(method), &instantiation, anchor);
            if let Some(record_at) = record_at {
                self.write_member_resolution(
                    record_at,
                    MemberResolution::Method {
                        callee: MethodCallee::Inherent(DeclRef::Source(method)),
                        receiver: Receiver::Unbound,
                    },
                );
            }
            return Some(instantiate_callable_signature(
                self.db,
                DeclRef::Source(method),
                &instantiation,
            ));
        }
        self.register_callable_instantiation(DeclRef::Source(method), &instantiation, anchor);
        if !instantiation.is_empty() {
            self.write_call_type_args(anchor, &instantiation, 0);
        }
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(DeclRef::Source(method)),
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            DeclRef::Source(method),
            &instantiation,
        ))
    }

    fn enum_variant_value(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        if segments.len() < 2 {
            return None;
        }
        let lowered = self.lower_scoped_type_path(head, segments);
        let baml_type::LoweringTy::EnumVariant(qtn, variant) = &lowered else {
            return None;
        };
        let ty = crate::impls::interned_ty(&crate::lower::reject_holes(&lowered));
        if let Some(record_at) = record_at
            && let Some(baml_compiler2_hir::contributions::Definition::Enum(enum_loc)) =
                self.facts.definition_of(qtn)
        {
            self.write_member_resolution(
                record_at,
                MemberResolution::Variant {
                    enum_loc: DeclRef::Source(enum_loc),
                    variant: variant.clone(),
                },
            );
        } else if let Some(record_at) = record_at
            && let Some(enum_loc) = mounted_enum_loc(self.db, qtn)
        {
            self.write_member_resolution(
                record_at,
                MemberResolution::Variant {
                    enum_loc: DeclRef::External(enum_loc),
                    variant: variant.clone(),
                },
            );
        }
        Some(ty)
    }

    fn type_qualified_member_callee(
        &mut self,
        call: ExprId,
        _base_expr: ExprId,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        record_at: ExprId,
    ) -> Option<Ty> {
        let own = OwnArgs::Call(call);
        self.interface_static_value(head, prefix, member, own, call, Some(record_at))
            .or_else(|| self.class_static_value(head, prefix, member, own, call, Some(record_at)))
            .or_else(|| {
                let mut full = prefix.to_vec();
                full.push(member.clone());
                self.enum_variant_value(head, &full, Some(record_at))
            })
    }

    fn static_class_for(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
    ) -> Option<(ClassRef<'db>, Option<Vec<Ty>>, usize)> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix);
        let alias_info = match resolved {
            Some(ResolvedTypeDefinition::Source(Definition::Class(class))) => {
                return Some((DeclRef::Source(class), None, 0));
            }
            Some(ResolvedTypeDefinition::Exported(ref exported))
                if matches!(exported.as_ref(), ExportedType::Class { .. }) =>
            {
                let ExportedType::Class { qtn, .. } = exported.as_ref() else {
                    unreachable!()
                };
                if let Some(class) = mounted_class_loc(self.db, qtn) {
                    return Some((DeclRef::External(class), None, 0));
                }
                None
            }
            Some(ref def) => self
                .resolved_type_alias_info(def)
                .filter(|info| !info.params.is_empty()),
            None => None,
        };
        if let Some(alias_info) = alias_info {
            let (_, target, consumed) = self.instantiate_qualifier_generic_alias(
                alias_info,
                prefix,
                own,
                anchor,
                |this, probed| {
                    this.class_ref_for_ty(probed)
                        .map(|(class_ref, _)| class_ref)
                },
            )?;
            let (class_ref, pinned) = self.class_ref_for_ty(&target)?;
            return Some((class_ref, Some(pinned), consumed));
        }
        let ty = self.static_qualifier_ty(head, prefix)?;
        let (class_ref, args) = self.class_ref_for_ty(&ty)?;
        Some((class_ref, Some(args), 0))
    }

    fn class_ref_for_ty(&self, ty: &Ty) -> Option<(ClassRef<'db>, Vec<Ty>)> {
        if let Some((class, args)) = crate::method_resolution::receiver_class(&self.facts, ty, 8) {
            return Some((DeclRef::Source(class), args));
        }
        let (qtn, args) = crate::method_resolution::external_class_for_type(&self.facts, ty, 8)?;
        let class = mounted_class_loc(self.db, &qtn)?;
        Some((DeclRef::External(class), args))
    }

    fn class_ref_generic_frame(&self, class: ClassRef<'db>) -> Vec<baml_type::ParamTy> {
        match class {
            DeclRef::Source(class) => crate::lower::class_generic_frame(self.db, class),
            DeclRef::External(class) => extern_class_row(self.db, class).generic_params.to_vec(),
        }
    }

    fn class_ref_name(&self, class: ClassRef<'db>) -> baml_type::DeclName {
        match class {
            DeclRef::Source(class) => crate::lower::class_qualified_name(self.db, class),
            DeclRef::External(class) => class.head(self.db).clone(),
        }
    }

    fn static_qualifier_ty(&self, head: PathHead, prefix: &[baml_type::Name]) -> Option<Ty> {
        let builtin = match prefix {
            [single] => {
                baml_type::compiler_aliases::by_spelling(single.as_str()).and_then(|alias| {
                    match alias.construction {
                        baml_type::compiler_aliases::Construction::Class => {
                            let name = alias.definition?.decl_name(self.lang())?;
                            Some(crate::lower::class_ty(self.lang(), name, Vec::new()))
                        }
                        _ => alias.lower_class(&[]),
                    }
                })
            }
            _ => None,
        };
        let ty = builtin.unwrap_or_else(|| {
            crate::impls::interned_ty(&crate::lower::reject_holes(
                &self.lower_scoped_type_path(head, prefix),
            ))
        });
        if ty.has_error() {
            return None;
        }
        Some(ty)
    }

    fn resolved_type_alias_info(
        &self,
        def: &crate::lower::ResolvedTypeDefinition<'db>,
    ) -> Option<ResolvedTypeAliasInfo> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        match def {
            ResolvedTypeDefinition::Source(Definition::TypeAlias(alias)) => {
                Some(ResolvedTypeAliasInfo {
                    params: crate::lower::type_alias_generic_frame(self.db, *alias),
                    bounds: crate::lower::type_alias_generic_bounds(self.db, *alias),
                    body: crate::lower::type_alias_value(self.db, *alias),
                })
            }
            ResolvedTypeDefinition::Exported(exported) => match exported.as_ref() {
                ExportedType::TypeAlias {
                    generic_params,
                    generic_param_bounds,
                    resolved,
                    ..
                } => {
                    let bounds = generic_params
                        .iter()
                        .cloned()
                        .zip(generic_param_bounds.iter().cloned())
                        .collect();
                    Some(ResolvedTypeAliasInfo {
                        params: generic_params.clone(),
                        bounds,
                        body: resolved.clone(),
                    })
                }
                _ => None,
            },
            ResolvedTypeDefinition::Source(_) => None,
        }
    }

    fn instantiate_qualifier_generic_alias<T>(
        &mut self,
        alias: ResolvedTypeAliasInfo,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
        accept: impl FnOnce(&Self, &Ty) -> Option<T>,
    ) -> Option<(T, Ty, usize)> {
        let written = own
            .call_id()
            .and_then(|call| self.type_refs.expr_type_args.get(&call).cloned())
            .unwrap_or_default();
        let lowered_written: Vec<_> = written
            .iter()
            .take(alias.params.len())
            .map(|&type_ref| {
                self.lower_body_type_ref_at(
                    type_ref,
                    crate::lower::TypePosition::Existential,
                    crate::lower::HolePolicy::Allowed,
                )
            })
            .collect();
        let probe_bindings: FxHashMap<baml_type::ParamTy, Ty> = alias
            .params
            .iter()
            .enumerate()
            .map(|(idx, param)| {
                let arg = if let Some((lowered, _)) = lowered_written.get(idx) {
                    crate::impls::interned_ty(&crate::lower::reject_holes(lowered))
                } else if !written.is_empty() {
                    Ty::error()
                } else {
                    Ty::intern(InferTy::TypeVar(param.clone()))
                };
                (param.clone(), arg)
            })
            .collect();
        let interned_body = crate::impls::interned_ty(&alias.body);
        let probed = self.expand_alias_ty(&interned_body.substitute_bindings(&probe_bindings));
        let accepted = accept(self, &probed)?;

        let consumed = written.len().min(alias.params.len());
        if !written.is_empty() && written.len() < alias.params.len() {
            let callee = prefix
                .last()
                .cloned()
                .unwrap_or_else(|| baml_type::Name::new(""));
            self.report(PendingDiag::WrongTypeArgArity {
                expr: anchor,
                callee,
                expected: alias.params.len(),
                got: written.len(),
            });
        }
        let mut alias_args = Vec::with_capacity(alias.params.len());
        let mut lowered_iter = written.iter().copied().zip(lowered_written);
        for param in &alias.params {
            if let Some((type_ref, (lowered, diagnostics))) = lowered_iter.next() {
                self.queue_body_lowering_diagnostics(diagnostics);
                self.check_body_type_ref_wf(type_ref, &lowered);
                alias_args.push(self.reject_expr_position_holes(&lowered, anchor));
            } else if !written.is_empty() {
                alias_args.push(Ty::error());
            } else {
                alias_args.push(self.fresh_required_arg(param, anchor));
            }
        }
        self.register_param_bounds(&alias.bounds, &alias_args, anchor);
        let bindings: FxHashMap<baml_type::ParamTy, Ty> =
            alias.params.into_iter().zip(alias_args).collect();
        let target = self.expand_alias_ty(&interned_body.substitute_bindings(&bindings));
        Some((accepted, target, consumed))
    }

    fn interface_has_method(&self, interface: InterfaceRef<'db>, member: &baml_type::Name) -> bool {
        match interface {
            DeclRef::Source(interface) => self.interface_method_loc(interface, member).is_some(),
            DeclRef::External(interface) => {
                extern_interface_method(self.db, interface.head(self.db), member).is_some()
            }
        }
    }

    fn interface_static_method(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
    ) -> Option<(InterfaceRef<'db>, Option<WrittenQualifier>, usize)> {
        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix)?;
        match resolved {
            ResolvedTypeDefinition::Source(Definition::Interface(interface)) => {
                let interface = DeclRef::Source(interface);
                self.interface_has_method(interface, member)
                    .then_some((interface, None, 0))
            }
            ResolvedTypeDefinition::Exported(ref exported)
                if matches!(exported.as_ref(), ExportedType::Interface { .. }) =>
            {
                let ExportedType::Interface { qtn, .. } = exported.as_ref() else {
                    unreachable!()
                };
                let interface =
                    DeclRef::External(crate::extern_loc::mounted_interface_loc(self.db, qtn)?);
                self.interface_has_method(interface, member)
                    .then_some((interface, None, 0))
            }
            other => {
                let alias_info = self.resolved_type_alias_info(&other)?;
                let (interface, target, consumed) = if alias_info.params.is_empty() {
                    let target = self.expand_alias_ty(&crate::impls::interned_ty(&alias_info.body));
                    let InferTy::Interface(qtn, ..) = target.kind() else {
                        return None;
                    };
                    let interface = self.interface_ref_for(qtn)?;
                    if !self.interface_has_method(interface, member) {
                        return None;
                    }
                    (interface, target, 0)
                } else {
                    self.instantiate_qualifier_generic_alias(
                        alias_info,
                        prefix,
                        own,
                        anchor,
                        |this, probed| {
                            let InferTy::Interface(qtn, ..) = probed.kind() else {
                                return None;
                            };
                            let interface = this.interface_ref_for(qtn)?;
                            this.interface_has_method(interface, member)
                                .then_some(interface)
                        },
                    )?
                };
                let InferTy::Interface(_, generics, associated_types) = target.kind() else {
                    return None;
                };
                let qualifier = WrittenQualifier {
                    qself: None,
                    generics: generics.to_vec(),
                    associated_types: associated_types.to_vec(),
                };
                Some((interface, Some(qualifier), consumed))
            }
        }
    }

    fn infer_lambda(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        def: &baml_compiler2_ast::LambdaDef,
        expected: &Expectation,
    ) -> Ty {
        let signature = self.type_refs.lambda_signatures.get(&expr).cloned();
        let expected_fn = expected
            .only_has_type()
            .cloned()
            .map(|ty| self.structurally_resolve(&ty))
            .and_then(|ty| self.callback_root_fn(&ty))
            .and_then(|ty| match ty.kind() {
                InferTy::Function {
                    params,
                    ret,
                    throws,
                    ..
                } => Some((params.clone(), ret.clone(), throws.clone())),
                _ => None,
            });

        let expected_arity = expected_fn.as_ref().and_then(|(expected_params, _, _)| {
            (expected_params.len() != def.params.len()).then_some(expected_params.len())
        });
        if let Some(expected) = expected_arity {
            self.report(PendingDiag::ArgCountMismatch {
                expr,
                expected,
                got: def.params.len(),
            });
        }

        let param_tys: Vec<Ty> = def
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let annotated = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten());
                match annotated {
                    Some(type_ref) => self.lower_body_annotation(type_ref),
                    None => match expected_fn
                        .as_ref()
                        .and_then(|(params, _, _)| params.get(index))
                    {
                        Some(expected) => expected.ty.clone(),
                        None if expected_fn.is_some() => Ty::error(),
                        None => self.untyped_lambda_parameter_ty(expr, index, param.name.clone()),
                    },
                }
            })
            .collect();

        let annotated_ret = signature
            .as_ref()
            .and_then(|sig| sig.return_type)
            .map(|type_ref| self.lower_body_annotation(type_ref));
        if let Some((exp_params, exp_ret, _)) = &expected_fn {
            for (index, ty) in param_tys.iter().enumerate() {
                let written = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten())
                    .is_some();
                if !written || ty.has_error() {
                    continue;
                }
                let Some(expected_param) = exp_params.get(index) else {
                    continue;
                };
                let expected = self.structurally_resolve(&expected_param.ty);
                if expected.has_infer() {
                    let _ = self.table.unify(ty, &expected);
                }
            }
            if let Some(ret) = &annotated_ret
                && !ret.has_error()
            {
                let expected = self.structurally_resolve(exp_ret);
                if expected.has_infer() {
                    let _ = self.table.unify(ret, &expected);
                }
            }
        }
        let ret_expectation =
            annotated_ret.or_else(|| expected_fn.as_ref().map(|(_, ret, _)| ret.clone()));

        let written_throws = signature
            .as_ref()
            .and_then(|sig| sig.throws)
            .map(|type_ref| self.lower_body_annotation(type_ref));
        let coverage_clause = written_throws.clone().filter(|ty| !ty.has_infer());

        let lambda_scope = self
            .metadata_key(expr)
            .and_then(|key| self.index.lambda_scope(key));
        if let Some(scope) = lambda_scope {
            self.lambda_params.insert(scope, param_tys.clone());
        }

        let contextual_throws = if written_throws.is_none() {
            expected_fn
                .as_ref()
                .map(|(_, _, throws)| self.structurally_resolve(throws))
                .filter(|throws| {
                    !throws.has_infer()
                        && !throws.has_error()
                        && !throws.has_typevar()
                        && !matches!(throws.kind(), InferTy::Unknown)
                })
        } else {
            None
        };
        let written_throws = written_throws.or(contextual_throws);
        self.throws_channels.push(ThrowsChannel {
            clause: written_throws
                .clone()
                .filter(|ty| !ty.has_infer())
                .map_or(ThrowsClause::Inferred, ThrowsClause::Closed),
            contributions: Vec::new(),
        });
        let ret_ty = match def.body {
            Some(lambda_body) => {
                self.enter_frame(FrameKind::Callable {
                    returns: ReturnFrame {
                        expected: ret_expectation.clone(),
                        candidates: Vec::new(),
                        scoped_bindings_floor: self.scoped_type_bindings.len(),
                    },
                    scope: lambda_scope,
                });
                let body_ty = match &ret_expectation {
                    Some(ret) if !ret.has_error() => self.check_expr(body, lambda_body, ret),
                    Some(_) => self.infer_expr(body, lambda_body, &Expectation::Erroneous),
                    None => self.infer_expr(body, lambda_body, &Expectation::None),
                };
                let FrameKind::Callable { returns, .. } = &mut self.control_frame_mut().kind else {
                    unreachable!("the lambda's frame is the innermost until `leave_frame`")
                };
                let mut return_frame = std::mem::take(returns);
                return_frame.candidates.push(Returned {
                    ty: body_ty,
                    units: self.take_units(lambda_body),
                });
                let candidates: Vec<Ty> = return_frame
                    .candidates
                    .iter()
                    .map(|returned| returned.ty.clone())
                    .collect();
                let joined = self.join_return_candidates(&candidates);
                if ret_expectation.is_none() {
                    let parts = return_frame
                        .candidates
                        .into_iter()
                        .map(|returned| (returned.ty, returned.units))
                        .collect();
                    self.join_units(parts, &Expectation::None);
                }
                let inferred_ret = self.widen_fresh(&joined);
                let ret_ty = match ret_expectation {
                    Some(ret) if !ret.has_error() => {
                        if ret.has_infer() {
                            self.sub(&inferred_ret, &ret);
                        }
                        ret
                    }
                    _ => inferred_ret,
                };
                self.leave_frame();
                ret_ty
            }
            None => ret_expectation.unwrap_or_else(Ty::error),
        };
        let channel = self
            .throws_channels
            .pop()
            .expect("pushed above")
            .contributions;
        if let Some(declared) = &written_throws {
            for (at, contribution) in &channel {
                self.check_throws_contribution(*at, contribution, declared);
            }
        }
        let throws_ty = match written_throws {
            Some(declared) => {
                if let Some(coverage_clause) = coverage_clause {
                    self.throws_contracts.push(ThrowsContract {
                        declared: coverage_clause,
                        contributions: channel,
                        at: def.body.unwrap_or(expr),
                    });
                }
                declared
            }
            None => {
                let channel = self.drop_escaping_effects(channel, None);
                if channel.is_empty() {
                    Ty::never()
                } else {
                    let tys: Vec<Ty> = channel
                        .iter()
                        .map(|(_, ty)| self.table.resolve_completely(ty))
                        .collect();
                    self.union_of(&tys)
                }
            }
        };

        let params: Box<[baml_type::interned::InferFunctionParamTy]> = def
            .params
            .iter()
            .zip(&param_tys)
            .map(|(param, ty)| baml_type::interned::InferFunctionParamTy {
                name: Some(param.name.clone()),
                ty: ty.clone(),
                mode: if param.default.is_some() {
                    baml_type::FunctionParamMode::Optional
                } else {
                    baml_type::FunctionParamMode::Required
                },
            })
            .collect();
        let ty = Ty::intern(InferTy::Function {
            params,
            ret: ret_ty,
            throws: throws_ty,
        });
        if expected_arity.is_some() {
            Ty::error()
        } else {
            ty
        }
    }

    fn register_callable_instantiation(
        &mut self,
        callable: FunctionRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        self.register_callable_instantiation_with_self_pins(callable, instantiation, at, None);
    }

    fn register_callable_instantiation_with_self_pins(
        &mut self,
        callable: FunctionRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
        self_pins: Option<(&baml_type::DeclName, &[(baml_type::Name, Ty)])>,
    ) {
        for param in effect_only_params(self.db, callable) {
            if let Some(arg) = instantiation.get(param.index() as usize)
                && let InferTy::InferVar { var, .. } = arg.kind()
            {
                self.table.promote_to_effect(*var);
                if let Some(InferVarOrigin::TypeParameter { effect, .. }) =
                    self.journals.infer_var_origins.get_mut(var)
                {
                    *effect = true;
                }
            }
        }
        let frame = callable_generic_frame(self.db, callable);
        for (param, param_bounds) in frame.params.iter().zip(frame.bounds.iter()) {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in param_bounds {
                let bound = InferInterface::from_constraint(bound);
                let mut interface = substitute_interface_params(&bound, instantiation);
                if param.index() == 0
                    && let Some((iface_name, pins)) = self_pins
                    && !pins.is_empty()
                    && interface.name == *iface_name
                    && interface.associated_types.is_empty()
                {
                    interface = InferInterface::new(
                        interface.name.clone(),
                        interface.generics.clone(),
                        pins.iter().cloned().collect(),
                    );
                }
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    at,
                    call_bound_purpose(param, frame.own_start),
                ));
            }
        }
    }

    fn register_class_bounds(
        &mut self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        let bounds = crate::lower::class_generic_bounds(self.db, class);
        self.register_param_bounds(&bounds, instantiation, at);
    }

    fn register_param_bounds(
        &mut self,
        bounds: &FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        for (param, param_bounds) in bounds {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in param_bounds {
                let bound = InferInterface::from_constraint(bound);
                let interface = substitute_interface_params(&bound, instantiation);
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    at,
                    obligations::GoalPurpose::Bound,
                ));
            }
        }
    }

    fn instantiation_args(
        &mut self,
        site: ExprId,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
    ) -> Vec<Ty> {
        self.instantiation_args_at(
            site,
            generic_params,
            callee,
            crate::lower::TypePosition::Existential,
        )
    }

    fn instantiation_args_at(
        &mut self,
        site: ExprId,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        self.instantiation_args_at_offset(site, 0, generic_params, callee, position)
    }

    fn instantiation_args_at_offset(
        &mut self,
        site: ExprId,
        skip: usize,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        let written: Vec<_> = self
            .type_refs
            .expr_type_args
            .get(&site)
            .map(|args| args.get(skip..).unwrap_or(&[]).to_vec())
            .unwrap_or_default();
        let mut arity_reported = false;
        if let Some(callee) = callee
            && !written.is_empty()
        {
            let expected = generic_params
                .iter()
                .filter(|param| !baml_type::is_synthetic_effect_param(param.name()))
                .count();
            if written.len() != expected {
                self.report(PendingDiag::WrongTypeArgArity {
                    expr: site,
                    callee: callee.clone(),
                    expected,
                    got: written.len(),
                });
                arity_reported = true;
            }
        }
        let mut written = written.iter();
        let mut slots = Vec::new();
        let mut instantiation = Vec::with_capacity(generic_params.len());
        for param in generic_params {
            if baml_type::is_synthetic_effect_param(param.name()) {
                instantiation.push(self.fresh_generic_arg(param));
                continue;
            }
            let Some(type_ref) = written.next() else {
                instantiation.push(if arity_reported {
                    Ty::error()
                } else {
                    self.fresh_required_arg(param, site)
                });
                continue;
            };
            let computed = self.computed_generic_argument_name(*type_ref, site);
            let (lowered, diagnostics) =
                self.lower_body_type_ref_at(*type_ref, position, crate::lower::HolePolicy::Allowed);
            if let Some(name) = computed {
                self.specialize_computed_generic_diagnostic(diagnostics, *type_ref, site, &name);
            } else {
                self.queue_body_lowering_diagnostics(diagnostics);
            }
            self.check_body_type_ref_wf(*type_ref, &lowered);
            let ty = self.reject_expr_position_holes(&lowered, site);
            slots.push(CallTypeArgPlan {
                ty: ty.clone(),
                emission_ty: ty.clone(),
            });
            instantiation.push(ty);
        }
        if !slots.is_empty() {
            self.result.call_plans.entry(site).or_default().slots = slots;
        }
        instantiation
    }

    fn is_reflect_package_function_lookup(&self, function: FunctionRef<'db>) -> bool {
        let Some(qtn) = callable_owner_type(self.db, function) else {
            return false;
        };
        self.lang().is(baml_base::LangPackage::Reflect, qtn.root())
            && qtn.namespace().is_empty()
            && qtn.name().as_str() == "Package"
            && matches!(
                callable_display_name(self.db, function).as_str(),
                "get_function" | "find_function"
            )
    }

    fn computed_generic_argument_name(
        &self,
        type_ref: BodyTypeRefId,
        site: ExprId,
    ) -> Option<baml_type::Name> {
        use baml_compiler2_hir::type_ref::TypeRefKind;
        let written = &self.type_refs.store[self.type_refs.raw_id(type_ref)];
        let TypeRefKind::Path {
            path,
            generic_args,
            associated_type_bindings,
            ..
        } = &written.kind
        else {
            return None;
        };
        if path.len() != 1 || !generic_args.is_empty() || !associated_type_bindings.is_empty() {
            return None;
        }
        let name = &path[0];
        let is_value = self.local_binding_names_at(site).contains(name)
            || self.lower.resolve_value(PathHead::Plain, path).is_some();
        let is_type = self
            .lower
            .resolve_type_definition(PathHead::Plain, path)
            .is_some()
            || self.scoped_type_param(name).is_some()
            || self
                .lower
                .generic_params()
                .iter()
                .any(|param| param.name() == name);
        (is_value && !is_type).then(|| name.clone())
    }

    fn specialize_computed_generic_diagnostic(
        &mut self,
        diagnostics: Vec<crate::lower::LoweringDiag>,
        type_ref: BodyTypeRefId,
        site: ExprId,
        name: &baml_type::Name,
    ) {
        let mut replaced = false;
        for lowering in diagnostics {
            if lowering.type_ref == self.type_refs.raw_id(type_ref)
                && matches!(
                    &lowering.kind,
                    crate::lower::LoweringDiagKind::Unresolved { name: unresolved, .. }
                        if unresolved == name
                )
            {
                replaced = true;
            } else {
                self.report(PendingDiag::BodyAnnot {
                    type_ref: self.type_refs.diagnostic_id(lowering.type_ref),
                    kind: lowering.kind,
                });
            }
        }
        if replaced {
            self.report(PendingDiag::ComputedGenericArgumentRequiresLetType {
                expr: site,
                name: name.clone(),
            });
        }
    }

    fn fresh_generic_arg(&mut self, param: &baml_type::ParamTy) -> Ty {
        if baml_type::is_synthetic_effect_param(param.name()) {
            self.table.new_var_ty_of(unify::VarPolicy::Effect)
        } else {
            self.table.new_var_ty()
        }
    }

    fn fresh_required_arg(&mut self, param: &baml_type::ParamTy, site: ExprId) -> Ty {
        let ty = self.fresh_generic_arg(param);
        if baml_type::is_synthetic_effect_param(param.name()) {
            return ty;
        }
        let InferTy::InferVar { var, .. } = ty.kind() else {
            unreachable!("a fresh generic argument is an inference variable");
        };
        let var = *var;
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::TypeParameter {
                site,
                param: param.clone(),
                effect: false,
            },
        );
        ty
    }

    fn report_missing_required_object_fields(
        &mut self,
        object: ExprId,
        class_name: &baml_type::DeclName,
        field_types: &[(baml_type::Name, baml_type::Ty)],
        instantiation: &[Ty],
        fields: &[ObjectExprField],
        has_spread: bool,
    ) {
        if has_spread {
            return;
        }

        let mut missing = Vec::new();
        for (name, field_ty) in field_types {
            if fields.iter().any(|field| field.name == *name) {
                continue;
            }
            let field_ty = substitute_params(&crate::impls::interned_ty(field_ty), instantiation);
            let resolved = self.structurally_resolve(&field_ty);
            let admits_null = baml_type::accepts_null::accepts_null(&resolved, &|name| {
                baml_type::normalize::TypeContext::alias_def(&self.facts, name)
            });
            if !resolved.has_error() && !admits_null {
                missing.push(name.clone());
            }
        }
        if !missing.is_empty() {
            self.report(PendingDiag::MissingRequiredObjectFields {
                object,
                class_name: class_name.clone(),
                field_names: missing,
            });
        }
    }

    fn infer_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation,
        type_name: &baml_base::Path,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let (class, pinned) = match self.constructor_head(object, type_name) {
            Ok(head) => head,
            Err(miss) => {
                let segments: Vec<baml_type::Name> = type_name
                    .segments()
                    .iter()
                    .map(|segment| baml_type::Name::new(segment.as_str()))
                    .collect();
                let name = || {
                    baml_type::Name::new(
                        segments
                            .iter()
                            .map(smol_str::SmolStr::as_str)
                            .collect::<Vec<_>>()
                            .join("."),
                    )
                };
                match miss {
                    ConstructorMiss::Unresolved if !segments.is_empty() => {
                        self.report(PendingDiag::UnresolvedCtor {
                            expr: object,
                            name: name(),
                            suggestions: self.lower.type_suggestions(&segments),
                        });
                    }
                    ConstructorMiss::TypeParameter => {
                        self.report(PendingDiag::ConstructedTypeParameter {
                            expr: object,
                            name: name(),
                        });
                    }
                    ConstructorMiss::Unresolved | ConstructorMiss::Reported => {}
                }
                for field in fields {
                    self.infer_expr(body, field.value, &Expectation::None);
                }
                for spread in spreads {
                    self.infer_expr(body, spread.expr, &Expectation::None);
                }
                return Ty::error();
            }
        };
        match class {
            DeclRef::Source(class) => self.infer_source_object(
                body, object, expected, type_name, class, pinned, fields, spreads,
            ),
            DeclRef::External(class) => {
                self.infer_exported_object(body, object, expected, class, pinned, fields, spreads)
            }
        }
    }

    fn constructor_head(
        &mut self,
        object: ExprId,
        type_name: &baml_base::Path,
    ) -> Result<(ClassRef<'db>, Option<Vec<Ty>>), ConstructorMiss> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        let head = self
            .lower
            .type_path_head(type_name.origin(), type_name.segments());
        if self.scoped_type_param_heads(head, type_name.segments()) {
            return Err(ConstructorMiss::TypeParameter);
        }
        let db = self.db;
        let resolved = self
            .lower
            .resolve_type(head, type_name.segments())
            .ok_or(ConstructorMiss::Unresolved)?;
        if let ResolvedTypeDefinition::Source(Definition::Class(class)) = resolved {
            return Ok((DeclRef::Source(class), None));
        }
        if let ResolvedTypeDefinition::Exported(ref exported) = resolved
            && let ExportedType::Class { qtn, .. } = exported.as_ref()
        {
            return mounted_class_loc(db, qtn)
                .map(|class| (DeclRef::External(class), None))
                .ok_or(ConstructorMiss::Unresolved);
        }
        let ResolvedTypeAliasInfo {
            params: alias_params,
            bounds: alias_bounds,
            body: alias_value,
        } = self
            .resolved_type_alias_info(&resolved)
            .ok_or(ConstructorMiss::Unresolved)?;
        let short = baml_type::Name::new(type_name.leaf().as_str());
        let alias_args = if alias_params.is_empty() {
            let written = self
                .type_refs
                .expr_type_args
                .get(&object)
                .map_or(0, |args| args.len());
            if written > 0 {
                self.report(PendingDiag::AliasTakesNoTypeArgs {
                    expr: object,
                    name: short.clone(),
                    got: written,
                });
            }
            Vec::new()
        } else {
            let args = self.instantiation_args(object, &alias_params, Some(&short));
            self.register_param_bounds(&alias_bounds, &args, object);
            args
        };
        let bindings: FxHashMap<baml_type::ParamTy, Ty> = alias_params
            .into_iter()
            .zip(alias_args.iter().cloned())
            .collect();
        let interned_body = crate::impls::interned_ty(&alias_value);
        let substituted = if bindings.is_empty() {
            interned_body
        } else {
            interned_body.substitute_bindings(&bindings)
        };
        let Some((head, pinned)) = self.class_denoted_by(&substituted) else {
            for arg in &alias_args {
                self.table.taint_vars_in(arg);
            }
            let denotes = ClosedTy::try_from(&substituted)
                .map(|closed| closed.to_plain())
                .unwrap_or(alias_value);
            self.report(PendingDiag::AliasNotConstructible {
                expr: object,
                name: short,
                denotes,
            });
            return Err(ConstructorMiss::Reported);
        };
        let pinned = Some(pinned);
        match crate::facts::definition_of(db, &head) {
            Some(Definition::Class(class)) => Ok((DeclRef::Source(class), pinned)),
            Some(_) => Err(ConstructorMiss::Unresolved),
            None => mounted_class_loc(db, &head)
                .map(|class| (DeclRef::External(class), pinned))
                .ok_or(ConstructorMiss::Unresolved),
        }
    }

    fn class_denoted_by(&self, ty: &Ty) -> Option<(baml_type::DeclName, Vec<Ty>)> {
        let expanded = self.expand_alias_ty(ty);
        match expanded.kind() {
            InferTy::Class(head, args) => Some((head.clone(), args.to_vec())),
            _ => None,
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn infer_source_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation,
        type_name: &baml_base::Path,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let db = self.db;
        let class_name = crate::lower::class_qualified_name(db, class);
        if baml_type::type_kind::is_type_kind_class_decl(self.lang(), &class_name) {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructReflectionKind {
                expr: object,
                class_name,
            });
            return Ty::error();
        }
        if let Some(companion) =
            baml_type::type_kind::builtin_companion_of_decl(self.lang(), &class_name)
        {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructBuiltinCompanion {
                expr: object,
                class_name,
                companion,
            });
            return Ty::error();
        }
        let class_data = baml_compiler2_hir::item_data::class_data(db, class);
        if class_data.rust_type.is_some() {
            return self.refuse_opaque_construction(body, object, class_name, fields, spreads);
        }
        let field_types = crate::lower::class_field_types(db, class);
        let generic_count = class_data.generic_params.len();
        let generic_names: Vec<baml_type::ParamTy> = crate::lower::class_generic_frame(db, class);
        let through_alias = pinned.is_some();
        let mut instantiation = match pinned {
            Some(pinned) => pinned,
            None => self.instantiation_args(object, &generic_names, None),
        };
        instantiation.truncate(generic_count);
        while instantiation.len() < generic_count {
            instantiation.push(self.table.new_var_ty());
        }
        self.register_class_bounds(class, &instantiation, object);
        let object_head = if through_alias {
            class_name.clone()
        } else {
            let short = type_name.leaf();
            self.lower.qualify_definition(
                baml_compiler2_hir::contributions::Definition::Class(class),
                short,
            )
        };
        let hints = self.constructor_arg_hints(expected, &object_head, &instantiation);
        for field in fields {
            let name = &field.name;
            let value = field.value;
            match field_types.iter().find(|(field, _)| field == name) {
                Some((_, field_ty)) => {
                    let field_ty = crate::impls::interned_ty(field_ty);
                    self.check_object_field(
                        body,
                        value,
                        &field_ty,
                        &instantiation,
                        hints.as_deref(),
                    );
                }
                None => {
                    if let Some(class_field) = self.constructor_interface_field_link(class, name) {
                        self.report(PendingDiag::InterfaceFieldInConstruction {
                            object,
                            name: name.clone(),
                            class_field: class_field.clone(),
                        });
                        match field_types.iter().find(|(field, _)| *field == class_field) {
                            Some((_, field_ty)) => {
                                let field_ty = crate::impls::interned_ty(field_ty);
                                self.check_object_field(
                                    body,
                                    value,
                                    &field_ty,
                                    &instantiation,
                                    hints.as_deref(),
                                );
                            }
                            None => {
                                self.infer_expr(body, value, &Expectation::None);
                            }
                        }
                        continue;
                    }
                    self.infer_expr(body, value, &Expectation::None);
                    let shorthand = field.syntax == PropertySyntax::Shorthand;
                    let class_name = crate::lower::qualify_def(
                        db,
                        baml_compiler2_hir::contributions::Definition::Class(class),
                        &baml_compiler2_hir::item_data::class_data(db, class).name,
                    );
                    self.report(PendingDiag::UnknownObjectField {
                        object,
                        value,
                        class_name,
                        declared: field_types.iter().map(|(field, _)| field.clone()).collect(),
                        name: name.clone(),
                        shorthand,
                    });
                }
            }
        }
        self.report_missing_required_object_fields(
            object,
            &class_name,
            &field_types,
            &instantiation,
            fields,
            !spreads.is_empty(),
        );
        let object_ty = crate::lower::class_ty(self.lang(), object_head, instantiation);
        for spread in spreads {
            self.check_expr(body, spread.expr, &object_ty);
        }
        object_ty
    }

    fn refuse_opaque_construction(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        class_name: baml_type::DeclName,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        for member in fields {
            self.infer_expr(body, member.value, &Expectation::None);
        }
        for spread in spreads {
            self.infer_expr(body, spread.expr, &Expectation::None);
        }
        self.report(PendingDiag::CannotConstructOpaqueClass {
            expr: object,
            class_name,
        });
        Ty::error()
    }

    #[expect(clippy::too_many_arguments)]
    fn infer_exported_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation,
        class: crate::extern_loc::ExternClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let db = self.db;
        let row = crate::extern_loc::extern_class_row(db, class);
        let class_name = class.head(db).clone();
        let generic_params = row.generic_params;
        let generic_param_bounds = row.generic_param_bounds;
        if baml_type::type_kind::is_type_kind_class_decl(self.lang(), &class_name) {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructReflectionKind {
                expr: object,
                class_name,
            });
            return Ty::error();
        }
        if let Some(companion) =
            baml_type::type_kind::builtin_companion_of_decl(self.lang(), &class_name)
        {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructBuiltinCompanion {
                expr: object,
                class_name,
                companion,
            });
            return Ty::error();
        }
        let exported_fields = match row.body {
            crate::extern_loc::ClassRowBody::RustType(_) => {
                return self.refuse_opaque_construction(body, object, class_name, fields, spreads);
            }
            crate::extern_loc::ClassRowBody::Fields(fields) => fields,
        };
        let mut instantiation = match pinned {
            Some(pinned) => pinned,
            None => self.instantiation_args(object, generic_params, None),
        };
        instantiation.truncate(generic_params.len());
        while instantiation.len() < generic_params.len() {
            instantiation.push(self.table.new_var_ty());
        }
        for (index, param) in generic_params.iter().enumerate() {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in generic_param_bounds.get(index).into_iter().flatten() {
                let bound = InferInterface::from_constraint(bound);
                let interface = InferInterface::new(
                    bound.name.clone(),
                    bound
                        .generics
                        .iter()
                        .map(|ty| substitute_params(ty, &instantiation))
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                    bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), substitute_params(ty, &instantiation)))
                        .collect(),
                );
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    object,
                    obligations::GoalPurpose::Bound,
                ));
            }
        }
        let field_types: Vec<(baml_type::Name, Ty)> = exported_fields
            .iter()
            .map(|(name, ty, _)| (name.clone(), Ty::from_plain(ty)))
            .collect();
        let hints = self.constructor_arg_hints(expected, &class_name, &instantiation);
        for field in fields {
            let name = &field.name;
            let value = field.value;
            if let Some((_, field_ty)) = field_types.iter().find(|(field, _)| field == name) {
                self.check_object_field(body, value, field_ty, &instantiation, hints.as_deref());
            } else {
                self.infer_expr(body, value, &Expectation::None);
                let shorthand = field.syntax == PropertySyntax::Shorthand;
                self.report(PendingDiag::UnknownObjectField {
                    object,
                    value,
                    class_name: class_name.clone(),
                    declared: field_types.iter().map(|(field, _)| field.clone()).collect(),
                    name: name.clone(),
                    shorthand,
                });
            }
        }
        let plain_field_types: Vec<(baml_type::Name, baml_type::Ty)> = exported_fields
            .iter()
            .map(|(name, ty, _)| (name.clone(), ty.clone()))
            .collect();
        self.report_missing_required_object_fields(
            object,
            &class_name,
            &plain_field_types,
            &instantiation,
            fields,
            !spreads.is_empty(),
        );
        let object_ty = crate::lower::class_ty(self.lang(), class_name, instantiation);
        for spread in spreads {
            self.check_expr(body, spread.expr, &object_ty);
        }
        object_ty
    }

    fn field_access(&mut self, at: ExprId, base_ty: &Ty, member: &baml_type::Name) -> Ty {
        let (ty, resolution) = self.field_access_resolved(at, base_ty, member);
        if let Some(resolution) = resolution {
            self.write_member_resolution(at, resolution);
        }
        ty
    }

    fn report_bare_output_format_reference(&mut self, expr: ExprId, function: FunctionRef<'db>) {
        let Some(class) = callable_owner_type(self.db, function) else {
            return;
        };
        let is_output_format = callable_display_name(self.db, function).as_str() == "output_format"
            && self.lang().is(baml_base::LangPackage::Ai, class.root())
            && match class.name().as_str() {
                "Context" => class.namespace().is_empty(),
                "SpecCtx" => class
                    .namespace()
                    .iter()
                    .map(baml_type::Name::as_str)
                    .eq(["internal"]),
                _ => false,
            };
        if is_output_format {
            self.report(PendingDiag::BareOutputFormatReference { expr });
        }
    }

    fn class_field_access(
        &mut self,
        receiver: &Ty,
        member: &baml_type::Name,
    ) -> Option<(Ty, Option<MemberResolution<'db, Ty>>)> {
        let InferTy::Class(qtn, args) = receiver.kind() else {
            return None;
        };
        if let Some(baml_compiler2_hir::contributions::Definition::Class(class)) =
            self.facts.definition_of(qtn)
            && let Some((_, field_ty)) = crate::lower::class_field_types(self.db, class)
                .iter()
                .find(|(field, _)| field == member)
        {
            return Some((
                substitute_params(&crate::impls::interned_ty(field_ty), args),
                Some(MemberResolution::Field {
                    class: DeclRef::Source(class),
                    field: member.clone(),
                }),
            ));
        }
        if let Some(class) = mounted_class_loc(self.db, qtn)
            && let Some((_, field_ty, _)) = extern_class_row(self.db, class)
                .body
                .fields()
                .iter()
                .find(|(field, ..)| field == member)
        {
            return Some((
                substitute_params(&Ty::from_plain(field_ty), args),
                Some(MemberResolution::Field {
                    class: DeclRef::External(class),
                    field: member.clone(),
                }),
            ));
        }
        None
    }

    fn field_access_resolved(
        &mut self,
        at: ExprId,
        base_ty: &Ty,
        member: &baml_type::Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        let resolved = self.structurally_resolve(base_ty);
        if let Ok(slot) = member.as_str().parse::<usize>() {
            if let InferTy::Tuple(elements) = resolved.kind() {
                if let Some(element) = elements.get(slot) {
                    return (element.clone(), None);
                }
                self.report(PendingDiag::TupleIndexOutOfRange {
                    expr: at,
                    index: i64::try_from(slot).unwrap_or(i64::MAX),
                    tuple: resolved,
                    variant: None,
                });
                return (Ty::error(), None);
            }
        }
        if let Some(field) = self.class_field_access(&resolved, member) {
            return field;
        }
        if let InferTy::Union(members) = resolved.kind() {
            let members = members.to_vec();
            return self.union_member_access(at, &resolved, &members, member);
        }
        if let Some(candidate) =
            crate::method_resolution::lookup_method(self.db, &self.facts, &resolved, member)
        {
            if let Some((sources, is_field)) = crate::method_resolution::concrete_member_ambiguity(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                member,
            ) {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                    });
                }
                return (Ty::error(), None);
            }
            let crate::method_resolution::MethodCandidate { method, class_args } = candidate;
            if self.reject_selfless_inherent_method(method, member, at) {
                return (Ty::error(), None);
            }
            if !self.suppressed(Suppress::MemberProbe) {
                self.report_bare_output_format_reference(at, method);
            }
            let class_count = class_args.len();
            let mut instantiation = class_args;
            let own: Vec<Ty> = callable_signature(self.db, method)
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let has_own = !own.is_empty();
            instantiation.extend(own);
            self.register_callable_instantiation(method, &instantiation, at);
            if has_own && !self.suppressed(Suppress::MemberProbe) {
                self.write_call_type_args(at, &instantiation, class_count);
            }
            return (
                bind_receiver(instantiate_callable_signature(
                    self.db,
                    method,
                    &instantiation,
                )),
                Some(MemberResolution::Method {
                    callee: MethodCallee::Inherent(method),
                    receiver: Receiver::Bound,
                }),
            );
        }
        match crate::method_resolution::lookup_interface_member(
            self.db,
            self.viewer(),
            &self.facts,
            &resolved,
            member,
        ) {
            crate::method_resolution::InterfaceMemberLookup::Found(interface_member) => {
                if self.reject_selfless_instance_member(&interface_member, member, at) {
                    return (Ty::error(), None);
                }
                let resolution =
                    self.declarer_resolution(&interface_member.declarer, member, Receiver::Bound);
                return (
                    self.interface_member_value(interface_member, at),
                    resolution,
                );
            }
            crate::method_resolution::InterfaceMemberLookup::Ambiguous { sources, is_field } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                    });
                }
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::FieldRequiresProjection {
                interface,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::FieldRequiresProjection {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        interface,
                    });
                }
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::SelfRestricted {
                interface,
                position,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::SelfRestrictedMember {
                        expr: at,
                        interface,
                        member: member.clone(),
                        position,
                    });
                }
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::NotFound => {}
        }
        if !self.suppressed(Suppress::MemberProbe) && !resolved.has_error() {
            self.table.taint_vars_in(&resolved);
            self.report(if resolved.has_infer() {
                PendingDiag::ReceiverTypeMustBeKnown {
                    expr: at,
                    member: member.clone(),
                }
            } else {
                PendingDiag::UnresolvedMember {
                    expr: at,
                    base: resolved.clone(),
                    member: member.clone(),
                }
            });
        }
        (Ty::error(), None)
    }

    fn union_member_access(
        &mut self,
        at: ExprId,
        union_ty: &Ty,
        members: &[Ty],
        member: &baml_type::Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        match crate::method_resolution::lookup_union_member(
            self.db,
            self.viewer(),
            &self.facts,
            union_ty,
            members,
            member,
        ) {
            crate::method_resolution::UnionMemberLookup::Found(interface_member) => {
                if self.reject_selfless_instance_member(&interface_member, member, at) {
                    return (Ty::error(), None);
                }
                let resolution =
                    self.declarer_resolution(&interface_member.declarer, member, Receiver::Bound);
                (
                    self.interface_member_value(interface_member, at),
                    resolution,
                )
            }
            crate::method_resolution::UnionMemberLookup::AssociatedTypeConflict {
                is_method,
                types,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::UnionAssociatedTypeConflict {
                        expr: at,
                        base: union_ty.clone(),
                        member: member.clone(),
                        is_method,
                        types,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::Ambiguous { sources, is_field } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: union_ty.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::SelfRestricted {
                interface,
                position,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::SelfRestrictedMember {
                        expr: at,
                        interface,
                        member: member.clone(),
                        position,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::NoCommonInterface => {
                if !self.suppressed(Suppress::MemberProbe) && !union_ty.has_error() {
                    self.table.taint_vars_in(union_ty);
                    self.report(if union_ty.has_infer() {
                        PendingDiag::ReceiverTypeMustBeKnown {
                            expr: at,
                            member: member.clone(),
                        }
                    } else {
                        PendingDiag::UnionNoCommonInterface {
                            expr: at,
                            base: union_ty.clone(),
                            member: member.clone(),
                        }
                    });
                }
                (Ty::error(), None)
            }
        }
    }

    #[expect(clippy::unused_self)]
    fn declarer_resolution(
        &self,
        declarer: &crate::method_resolution::MemberDeclarer<'db>,
        member: &baml_type::Name,
        receiver: Receiver,
    ) -> Option<MemberResolution<'db, Ty>> {
        use crate::method_resolution::MemberDeclarer;
        match declarer {
            MemberDeclarer::VirtualField {
                interface,
                realized,
                field_index,
            } => Some(MemberResolution::InterfaceVirtualField {
                interface: *interface,
                view: realized.existential(),
                field_index: *field_index,
                field: member.clone(),
            }),
            MemberDeclarer::VirtualMethod {
                interface,
                realized,
                ..
            } => Some(MemberResolution::Method {
                callee: MethodCallee::Virtual {
                    interface: *interface,
                    view: realized.existential(),
                    method: member.clone(),
                },
                receiver,
            }),
            MemberDeclarer::ImplMethod {
                block,
                func,
                frame_type_args,
            } => Some(MemberResolution::Method {
                callee: MethodCallee::Concrete {
                    impl_block: *block,
                    func: *func,
                    frame_type_args: frame_type_args.clone(),
                },
                receiver,
            }),
            MemberDeclarer::ImplField { .. } => None,
        }
    }

    fn constructor_interface_field_link(
        &self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        name: &baml_type::Name,
    ) -> Option<baml_type::Name> {
        let db = self.db;
        let pkg = baml_compiler2_hir::file_package::file_package(db, class.file(db));
        let pkg_items = baml_compiler2_hir::package::package_items(db, pkg.root);
        let self_ty = crate::lower::class_self_ty(db, class);
        for resolved in crate::impls::impls_for_type(db, pkg.root, &self_ty) {
            let crate::impls::ResolvedImplFacts::Source {
                block: impl_loc, ..
            } = resolved.facts
            else {
                continue;
            };
            let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
            let Some(interface) = crate::interfaces::resolve_ref_to_interface(
                db,
                &block.type_refs,
                block.interface_target,
                pkg_items,
                &pkg.namespace_path,
            ) else {
                continue;
            };
            let declares = baml_compiler2_hir::item_data::interface_data(db, interface)
                .fields
                .iter()
                .any(|field| field.name == *name);
            if !declares {
                continue;
            }
            let link = block
                .field_links
                .iter()
                .find(|link| link.interface_field == *name)
                .map(|link| link.class_field.clone())
                .unwrap_or_else(|| name.clone());
            return Some(link);
        }
        None
    }

    fn lang(&self) -> baml_base::LangRoots {
        baml_compiler2_hir::package::lang_roots(self.db)
    }

    fn lang_decl(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Option<baml_type::DeclName> {
        let root = self.lang().get(package)?;
        Some(baml_type::DeclName::in_root(
            root,
            namespace
                .iter()
                .copied()
                .map(baml_type::Name::new)
                .collect(),
            baml_type::Name::new(name),
        ))
    }

    fn lang_value(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Option<ResolvedValue<'db>> {
        let root = self.lang().get(package)?;
        let segments: Vec<baml_type::Name> = std::iter::once(package.manifest_name())
            .chain(namespace.iter().copied())
            .chain(std::iter::once(name))
            .map(baml_type::Name::new)
            .collect();
        self.lower.resolve_value(PathHead::Lang(root), &segments)
    }

    fn lang_interface_ty(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Ty {
        match self.lang_decl(package, namespace, name) {
            Some(decl) => Ty::intern(InferTy::Interface(decl, Box::new([]), Box::new([]))),
            None => Ty::error(),
        }
    }

    fn viewpoint(&self) -> crate::render::Viewpoint<'db> {
        crate::render::Viewpoint::for_file(self.db, self.owner_file)
    }

    fn viewer(&self) -> baml_base::SourceRoot {
        baml_compiler2_hir::file_package::file_package(self.db, self.owner_file).root
    }

    fn qualified_interface_display(&self, iface: &baml_type::interned::InferInterface) -> String {
        let qtn = &iface.name;
        let vp = self.viewpoint();
        let base = match vp.source_path(qtn) {
            Ok(path) => path,
            Err(_) => qtn.spell(&vp),
        };
        if iface.generics.is_empty() {
            base
        } else {
            let args = iface
                .generics
                .iter()
                .map(|arg| rendered_plain(arg).spell(&self.viewpoint()))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{base}<{args}>")
        }
    }

    fn interface_member_takes_self(
        &self,
        member: &crate::method_resolution::InterfaceMember<'db>,
    ) -> bool {
        use crate::method_resolution::MemberDeclarer;
        match &member.declarer {
            MemberDeclarer::VirtualMethod { method, .. }
            | MemberDeclarer::ImplMethod { func: method, .. } => {
                callable_takes_self(self.db, *method)
            }
            MemberDeclarer::VirtualField { .. } | MemberDeclarer::ImplField { .. } => true,
        }
    }

    fn reject_selfless_inherent_method(
        &mut self,
        method: FunctionRef<'db>,
        member_name: &baml_type::Name,
        at: ExprId,
    ) -> bool {
        if callable_takes_self(self.db, method) {
            return false;
        }
        if !self.suppressed(Suppress::MemberProbe) {
            let interface_name = match method {
                DeclRef::Source(method) => self.declaring_interface_of_method(method),
                DeclRef::External(_) => None,
            };
            self.report(PendingDiag::SelflessInstanceMember {
                expr: at,
                interface_name,
                member: member_name.clone(),
            });
        }
        true
    }

    fn member_declaring_interface(
        &self,
        declarer: &crate::method_resolution::MemberDeclarer<'db>,
    ) -> Option<baml_type::Name> {
        use crate::method_resolution::MemberDeclarer;

        match declarer {
            MemberDeclarer::VirtualMethod { interface, .. } => Some(match interface {
                DeclRef::Source(interface) => self.interface_short_name(*interface),
                DeclRef::External(interface) => interface.head(self.db).name().clone(),
            }),
            MemberDeclarer::ImplMethod { func, .. } => match func {
                DeclRef::Source(func) => self.declaring_interface_of_method(*func),
                DeclRef::External(func) => match func.slot(self.db) {
                    crate::callable::ExternalCallTarget::Interface { interface, .. } => {
                        Some(interface.name().clone())
                    }
                    crate::callable::ExternalCallTarget::Free { .. }
                    | crate::callable::ExternalCallTarget::Method { .. } => None,
                },
            },
            MemberDeclarer::VirtualField { .. } | MemberDeclarer::ImplField { .. } => None,
        }
    }

    fn interface_short_name(
        &self,
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    ) -> baml_type::Name {
        baml_compiler2_hir::item_data::interface_data(self.db, interface)
            .name
            .clone()
    }

    fn declaring_interface_of_method(
        &self,
        func: baml_compiler2_hir::loc::FunctionLoc<'db>,
    ) -> Option<baml_type::Name> {
        if let Some(baml_compiler2_hir::item_data::MethodOwner::Interface(interface)) =
            baml_compiler2_hir::item_data::method_owner(self.db, func)
        {
            return Some(self.interface_short_name(interface));
        }
        let target =
            baml_compiler2_hir::item_data::method_interface_target(self.db, func).as_ref()?;
        let target_ty = self.lower.lower_type_ref_at(
            &target.type_refs,
            target.target,
            crate::lower::TypePosition::ConstraintHead,
        );
        match &target_ty {
            baml_type::LoweringTy::Interface(name, ..) => Some(name.name().clone()),
            _ => None,
        }
    }

    fn reject_selfless_instance_member(
        &mut self,
        member: &crate::method_resolution::InterfaceMember<'db>,
        member_name: &baml_type::Name,
        at: ExprId,
    ) -> bool {
        if !member.is_method || self.interface_member_takes_self(member) {
            return false;
        }
        if !self.suppressed(Suppress::MemberProbe) {
            let interface_name = self.member_declaring_interface(&member.declarer);
            self.report(PendingDiag::SelflessInstanceMember {
                expr: at,
                interface_name,
                member: member_name.clone(),
            });
        }
        true
    }

    fn interface_member_value(
        &mut self,
        interface_member: crate::method_resolution::InterfaceMember<'db>,
        at: ExprId,
    ) -> Ty {
        if let Some(crate::method_resolution::PendingOwnGenerics {
            callable,
            prefix,
            arms,
        }) = interface_member.pending_own
        {
            let own: Vec<Ty> = callable_signature(self.db, callable)
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let owner_count = prefix.len();
            let has_own = !own.is_empty();
            let mut instantiation = prefix;
            instantiation.extend(own);
            self.register_callable_instantiation(callable, &instantiation, at);
            if has_own && !self.suppressed(Suppress::MemberProbe) {
                self.write_call_type_args(at, &instantiation, owner_count);
            }
            return bind_receiver(crate::method_resolution::instantiate_member_signature(
                self.db,
                &self.facts,
                callable,
                &instantiation,
                arms.as_deref(),
            ));
        }
        if interface_member.is_method && self.interface_member_takes_self(&interface_member) {
            return bind_receiver(interface_member.ty);
        }
        interface_member.ty
    }

    fn expectation_shape(&mut self, expected: &Expectation) -> Option<Ty> {
        let ty = expected.only_has_type()?.clone();
        Some(self.structurally_resolve(&ty))
    }

    fn expand_alias_ty(&self, ty: &Ty) -> Ty {
        crate::impls::expand_alias_head(ty, &self.facts)
    }

    fn expand_generic_aliases_deep(&self, ty: &Ty, fuel: u8) -> Ty {
        if fuel == 0 {
            return ty.clone();
        }
        if matches!(ty.kind(), InferTy::GenericTypeAlias(..)) {
            let expanded = self.expand_alias_ty(ty);
            if expanded == *ty {
                return expanded;
            }
            return self.expand_generic_aliases_deep(&expanded, fuel - 1);
        }
        ty.map_children(|child| self.expand_generic_aliases_deep(child, fuel))
    }

    fn callback_root_fn(&mut self, ty: &Ty) -> Option<Ty> {
        fn collect(
            this: &mut InferenceContext<'_>,
            ty: &Ty,
            callback: &mut Option<Ty>,
            fuel: u8,
        ) -> bool {
            if fuel == 0 {
                return false;
            }
            let expanded = this.expand_alias_ty(ty);
            match expanded.kind() {
                InferTy::Function { .. } => {
                    if callback.is_some() {
                        return false;
                    }
                    *callback = Some(expanded);
                    true
                }
                InferTy::Union(members) => {
                    let members = members.to_vec();
                    members
                        .iter()
                        .all(|member| collect(this, member, callback, fuel.saturating_sub(1)))
                }
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) => false,
                _ => true,
            }
        }

        let mut callback = None;
        collect(self, ty, &mut callback, 16)
            .then_some(callback)
            .flatten()
    }

    fn expected_list_element(&mut self, expected: &Expectation) -> Option<Ty> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::List(element) => Some(element.clone()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    fn expected_tuple_elements(&mut self, expected: &Expectation, arity: usize) -> Option<Vec<Ty>> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Tuple(elements) if elements.len() == arity => Some(elements.to_vec()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    fn expected_map_entry(&mut self, expected: &Expectation) -> Option<(Ty, Ty)> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Map { key, value, .. } => Some((key.clone(), value.clone())),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    fn spread_operand_shape(&mut self, body: &ExprBody, operand: ExprId) -> (Ty, Ty) {
        let ty = self.infer_expr(body, operand, &Expectation::None);
        self.take_units(operand);
        let shape = self.structurally_resolve(&ty);
        (ty, shape)
    }

    fn infer_list_spread(&mut self, body: &ExprBody, operand: ExprId) -> Option<Ty> {
        let (ty, shape) = self.spread_operand_shape(body, operand);
        match shape.kind() {
            InferTy::List(element) => Some(element.clone()),
            InferTy::Never => Some(Ty::never()),
            _ => {
                self.reject_spread_operand(operand, ty, &shape, SpreadContainer::List);
                None
            }
        }
    }

    fn infer_map_spread(&mut self, body: &ExprBody, operand: ExprId) -> Option<(Ty, Ty)> {
        let (ty, shape) = self.spread_operand_shape(body, operand);
        match shape.kind() {
            InferTy::Map { key, value, .. } => Some((key.clone(), value.clone())),
            InferTy::Never => Some((Ty::never(), Ty::never())),
            _ => {
                self.reject_spread_operand(operand, ty, &shape, SpreadContainer::Map);
                None
            }
        }
    }

    fn reject_spread_operand(
        &mut self,
        operand: ExprId,
        ty: Ty,
        shape: &Ty,
        container: SpreadContainer,
    ) {
        if ty.has_error() || shape.has_error() {
            return;
        }
        self.report(PendingDiag::InvalidSpreadOperand {
            expr: operand,
            ty,
            container,
        });
    }

    fn check_spread_part(
        &mut self,
        operand: ExprId,
        part: &Ty,
        expected: &Ty,
        container: SpreadContainer,
    ) -> bool {
        self.spread_sites.insert(operand, container);
        self.check_fits(operand, part, expected)
    }

    fn expectation_shapes(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
    ) -> bool {
        match &body.exprs[expr] {
            Expr::Array { .. } => self.expected_list_element(expected).is_some(),
            Expr::Map { .. } => self.expected_map_entry(expected).is_some(),
            Expr::Tuple { elements } => self
                .expected_tuple_elements(expected, elements.len())
                .is_some(),
            Expr::Lambda(_) => expected
                .only_has_type()
                .cloned()
                .map(|ty| self.structurally_resolve(&ty))
                .and_then(|ty| self.callback_root_fn(&ty))
                .is_some(),
            _ => true,
        }
    }

    fn expected_class_args(
        &mut self,
        expected: &Expectation,
        head: &baml_type::DeclName,
    ) -> Option<Vec<Ty>> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Class(name, args) if name == head => Some(args.to_vec()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    fn constructor_arg_hints(
        &mut self,
        expected: &Expectation,
        head: &baml_type::DeclName,
        instantiation: &[Ty],
    ) -> Option<Vec<Ty>> {
        let open: Vec<bool> = instantiation
            .iter()
            .map(|arg| self.table.resolve_completely(arg).has_infer())
            .collect();
        if !open.contains(&true) {
            return None;
        }
        let expected_args = self.expected_class_args(expected, head)?;
        (expected_args.len() == instantiation.len()).then(|| {
            instantiation
                .iter()
                .zip(expected_args)
                .zip(open)
                .map(|((arg, hint), open)| if open { hint } else { arg.clone() })
                .collect()
        })
    }

    fn check_object_field(
        &mut self,
        body: &ExprBody,
        value: ExprId,
        field_ty: &Ty,
        instantiation: &[Ty],
        hints: Option<&[Ty]>,
    ) {
        let declared = substitute_params(field_ty, instantiation);
        match hints {
            Some(hints) => {
                let hint = substitute_params(field_ty, hints);
                let ty = self.infer_expr_with_hint(body, value, Some(&hint));
                self.check_inferred(value, ty, &declared);
            }
            None => {
                self.check_expr(body, value, &declared);
            }
        }
    }

    fn unique_expected_arm<T>(
        &self,
        ty: &Ty,
        pick: impl Fn(&Ty) -> Option<T>,
        same: impl Fn(&T, &T) -> bool,
    ) -> Option<T> {
        const MAX_ALIAS_EXPAND_DEPTH: usize = 64;

        fn search<T>(
            this: &InferenceContext<'_>,
            ty: &Ty,
            pick: &impl Fn(&Ty) -> Option<T>,
            same: &impl Fn(&T, &T) -> bool,
            expanded: &mut Vec<Ty>,
            found: &mut Option<T>,
        ) -> bool {
            match ty.kind() {
                InferTy::TypeAlias(name) => {
                    if expanded.len() >= MAX_ALIAS_EXPAND_DEPTH || expanded.contains(ty) {
                        return true;
                    }
                    expanded.push(ty.clone());
                    let ok = match baml_type::normalize::TypeContext::alias_def(&this.facts, name) {
                        Some(expansion) => search(
                            this,
                            &Ty::from_plain(&expansion),
                            pick,
                            same,
                            expanded,
                            found,
                        ),
                        None => true,
                    };
                    expanded.pop();
                    ok
                }
                InferTy::GenericTypeAlias(name, args) => {
                    if expanded.len() >= MAX_ALIAS_EXPAND_DEPTH || expanded.contains(ty) {
                        return true;
                    }
                    expanded.push(ty.clone());
                    let ok = match baml_type::normalize::TypeContext::generic_alias_template(
                        &this.facts,
                        name,
                    ) {
                        Some((params, body)) => {
                            let bindings: FxHashMap<baml_type::ParamTy, Ty> =
                                params.into_iter().zip(args.iter().cloned()).collect();
                            let expansion = Ty::from_plain(&body).substitute_bindings(&bindings);
                            search(this, &expansion, pick, same, expanded, found)
                        }
                        None => true,
                    };
                    expanded.pop();
                    ok
                }
                InferTy::Union(members) => {
                    let members = members.to_vec();
                    members
                        .iter()
                        .all(|member| search(this, member, pick, same, expanded, found))
                }
                _ => match pick(ty) {
                    Some(arm) if found.as_ref().is_some_and(|prior| !same(prior, &arm)) => false,
                    Some(arm) => {
                        *found = Some(arm);
                        true
                    }
                    None => true,
                },
            }
        }

        let mut found = None;
        search(self, ty, &pick, &same, &mut Vec::new(), &mut found)
            .then_some(found)
            .flatten()
    }

    fn template_param_root(&self, name: &baml_type::Name) -> bool {
        self.template_param_ty(name).is_some()
    }

    fn global_root(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(crate::extern_loc::GlobalRef<'db>, usize)> {
        let lengths = match head {
            PathHead::Plain => 1..=1,
            PathHead::Package(_) | PathHead::Lang(_) => 2..=segments.len(),
        };
        lengths.into_iter().find_map(|len| {
            match self.lower.resolve_value(head, &segments[..len])? {
                ResolvedValue::Source(Definition::Let(binding)) => {
                    Some((DeclRef::Source(binding), len))
                }
                ResolvedValue::ExternalLet(binding) => Some((DeclRef::External(binding), len)),
                ResolvedValue::Source(_) | ResolvedValue::External(_) => None,
            }
        })
    }

    fn global_value_ty(&mut self, binding: crate::extern_loc::GlobalRef<'db>) -> Option<Ty> {
        let binding = match binding {
            DeclRef::Source(binding) => binding,
            DeclRef::External(binding) => {
                return Some(Ty::from_plain(
                    &crate::extern_loc::extern_let_row(self.db, binding).ty,
                ));
            }
        };
        if let Some(declared) = crate::lower::let_declared_type(self.db, binding) {
            return Some(Ty::from_plain(declared));
        }
        if self.owner == BodyOwnerId::Let(binding) || let_owner_is_in_flight(self.db, binding) {
            return None;
        }
        crate::globals::global_value_type(self.db, binding).map(|ty| Ty::from_plain(&ty))
    }

    fn template_param_heads(&self, head: PathHead, segments: &[baml_type::Name]) -> bool {
        match head {
            PathHead::Lang(_) => false,
            PathHead::Package(_) | PathHead::Plain => segments
                .first()
                .is_some_and(|root| self.template_param_root(root)),
        }
    }

    fn qualified_path_root_is_top_level_let(&self, segments: &[baml_type::Name]) -> bool {
        segments.len() > 1
            && segments.first().is_some_and(|root| {
                matches!(
                    self.lower
                        .resolve_value(PathHead::Plain, std::slice::from_ref(root)),
                    Some(ResolvedValue::Source(Definition::Let(_)))
                )
            })
    }

    fn path_resolves_locally(&self, expr: ExprId) -> bool {
        matches!(self.path_resolution(expr), Some(PathResolution::Local(_)))
    }

    fn path_resolution(&self, expr: ExprId) -> Option<PathResolution> {
        self.metadata_key(expr)
            .and_then(|key| self.index.path_resolution(key))
    }

    fn item_head(&self, expr: ExprId, segments: &[baml_type::Name]) -> PathHead {
        match self.path_resolution(expr) {
            Some(PathResolution::Item(head)) => head,
            Some(PathResolution::Local(_)) | None => self.lower.path_head(segments),
        }
    }

    fn binding_for_pattern(&self, pattern: baml_compiler2_ast::PatId) -> Option<BindingId> {
        let owner = self.owner_scope?;
        let descendants = self
            .index
            .scopes
            .get(owner.index() as usize)?
            .descendants
            .clone();
        let subtree = std::iter::once(owner).chain(
            (descendants.start.index()..descendants.end.index())
                .map(baml_compiler2_hir::scope::FileScopeId::new),
        );
        for scope_id in subtree {
            let bindings = self.index.scope_bindings.get(scope_id.index() as usize)?;
            for (index, binding) in bindings.bindings.iter().enumerate() {
                if binding.bind_pattern == pattern {
                    return Some(BindingId::local(scope_id, index));
                }
            }
        }
        None
    }

    fn infer_path(&mut self, expr: ExprId) -> Ty {
        let Some(key) = self.metadata_key(expr) else {
            return Ty::error();
        };
        match self.index.path_resolution(key) {
            Some(PathResolution::Local(binding_id)) => match binding_id.kind {
                BindingKind::Local(_) => {
                    if let Some(narrowed) = self.flow.get(&binding_id) {
                        return narrowed.clone();
                    }
                    self.index
                        .local_binding(binding_id)
                        .and_then(|binding| self.result.type_of_pat.get(&binding.bind_pattern))
                        .cloned()
                        .unwrap_or_else(Ty::error)
                }
                BindingKind::Parameter(param_index) => {
                    if let Some(narrowed) = self.flow.get(&binding_id) {
                        return narrowed.clone();
                    }
                    let params = if Some(binding_id.scope) == self.owner_scope {
                        Some(&self.param_tys)
                    } else {
                        self.lambda_params.get(&binding_id.scope)
                    };
                    params
                        .and_then(|params| params.get(param_index))
                        .cloned()
                        .unwrap_or_else(|| {
                            debug_assert!(
                                false,
                                "a parameter the index resolved has a lowered type \
                                 ({binding_id:?}, index {param_index})"
                            );
                            Ty::error()
                        })
                }
            },
            Some(PathResolution::Item(_)) | None => {
                debug_assert!(
                    false,
                    "infer_path is only reached for a locally resolving path"
                );
                Ty::error()
            }
        }
    }

    fn lower_body_annotation(&mut self, type_ref: BodyTypeRefId) -> Ty {
        if let Some(cached) = self.annotation_cache.get_mut(&type_ref) {
            if self.silent_probe_depth == 0 && !cached.diags_emitted {
                cached.diags_emitted = true;
                self.journals
                    .pending_diags
                    .extend(std::mem::take(&mut cached.diags));
            }
            return cached.ty.clone();
        }
        let diags_start = self.journals.pending_diags.len();
        let (lowered, diagnostics) = self.lower_body_annotation_type_ref(type_ref);
        self.queue_body_lowering_diagnostics(diagnostics);
        let mut instantiated = self.instantiate_holes(&lowered, HoleAnchor::TypeRef(type_ref));
        if lowered.contains_hole() {
            let scoped_bounds = self
                .scoped_type_bindings
                .iter()
                .filter(|binding| !binding.bounds.is_empty())
                .map(|binding| (binding.parameter.clone(), binding.bounds.clone()))
                .collect();
            let mut extra_alias_checks = Vec::new();
            instantiated = self.complete_preserved_hole_interface_aliases(
                &instantiated,
                type_ref,
                &mut extra_alias_checks,
            );
            self.deferred_annotation_wf.push(DeferredAnnotationWf {
                type_ref,
                ty: instantiated.clone(),
                extra_alias_checks,
                scoped_bounds,
            });
        } else {
            self.check_body_type_ref_wf(type_ref, &lowered);
        }
        let in_probe = self.silent_probe_depth > 0;
        let cached = CachedAnnotation {
            ty: instantiated.clone(),
            diags: if in_probe {
                self.journals.pending_diags.split_off(diags_start)
            } else {
                Vec::new()
            },
            diags_emitted: !in_probe,
        };
        self.annotation_cache.insert(type_ref, cached);
        instantiated
    }

    fn check_body_type_ref_wf(&mut self, type_ref: BodyTypeRefId, lowered: &baml_type::LoweringTy) {
        let owner_env = self.owner_wf_scope_env();
        let mut scoped_bounds = self
            .scoped_type_bindings
            .iter()
            .filter(|binding| !binding.bounds.is_empty())
            .peekable();
        let env = if scoped_bounds.peek().is_none() {
            std::borrow::Cow::Borrowed(owner_env)
        } else {
            let mut env = owner_env.clone();
            env.extend(
                scoped_bounds.map(|binding| (binding.parameter.clone(), binding.bounds.clone())),
            );
            std::borrow::Cow::Owned(env)
        };
        for error in crate::interfaces::type_generic_bound_errors(self.db, &env, lowered) {
            self.report(PendingDiag::AnnotWf { type_ref, error });
        }
    }

    fn owner_wf_scope_env(&self) -> &FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>> {
        self.wf_scope_env
            .get_or_init(|| match self.owner_function() {
                Some(function) => crate::lower::function_generic_bounds(self.db, function)
                    .into_iter()
                    .collect(),
                None => FxHashMap::default(),
            })
    }

    fn complete_preserved_hole_interface_aliases(
        &mut self,
        ty: &Ty,
        type_ref: baml_compiler2_hir::body_type_refs::BodyTypeRefId,
        extra_alias_checks: &mut Vec<Ty>,
    ) -> Ty {
        let (alias_qtn, alias_args, written_pins) = match ty.kind() {
            InferTy::GenericTypeAlias(qtn, args) => (qtn.clone(), args.clone(), None),
            InferTy::Interface(qtn, args, pins)
                if crate::lower::is_type_alias_qtn(self.db, qtn) =>
            {
                (qtn.clone(), args.clone(), Some(pins.clone()))
            }
            InferTy::Interface(iface_qtn, iface_args, existing_pins) => {
                let iface_qtn = iface_qtn.clone();
                let iface_args: Vec<Ty> = iface_args
                    .iter()
                    .map(|a| {
                        self.complete_preserved_hole_interface_aliases(
                            a,
                            type_ref,
                            extra_alias_checks,
                        )
                    })
                    .collect();
                let pins: Vec<(Name, Ty)> = existing_pins
                    .iter()
                    .map(|(n, t)| {
                        (
                            n.clone(),
                            self.complete_preserved_hole_interface_aliases(
                                t,
                                type_ref,
                                extra_alias_checks,
                            ),
                        )
                    })
                    .collect();
                return self
                    .complete_interface_existential_pins(
                        iface_qtn.clone(),
                        iface_args.clone(),
                        pins.clone(),
                        false,
                        type_ref,
                    )
                    .unwrap_or_else(|| {
                        Ty::intern(InferTy::Interface(
                            iface_qtn,
                            iface_args.into(),
                            pins.into(),
                        ))
                    });
            }
            _ => {
                return ty.map_children(|child| {
                    self.complete_preserved_hole_interface_aliases(
                        child,
                        type_ref,
                        extra_alias_checks,
                    )
                });
            }
        };
        let completed_args: Vec<Ty> = alias_args
            .iter()
            .map(|a| {
                self.complete_preserved_hole_interface_aliases(a, type_ref, extra_alias_checks)
            })
            .collect();
        let has_written_pins = written_pins.is_some();
        let completed_written: Vec<(Name, Ty)> = written_pins
            .map(|pins| {
                pins.iter()
                    .map(|(n, t)| {
                        (
                            n.clone(),
                            self.complete_preserved_hole_interface_aliases(
                                t,
                                type_ref,
                                extra_alias_checks,
                            ),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let alias_ty = Ty::intern(InferTy::GenericTypeAlias(alias_qtn, completed_args.into()));
        if has_written_pins {
            extra_alias_checks.push(alias_ty.clone());
        }
        let expanded = self.expand_alias_ty(&alias_ty);
        if let InferTy::Interface(iface_qtn, iface_args, existing_pins) = expanded.kind() {
            let iface_qtn = iface_qtn.clone();
            let iface_args: Vec<Ty> = iface_args
                .iter()
                .map(|a| {
                    self.complete_preserved_hole_interface_aliases(a, type_ref, extra_alias_checks)
                })
                .collect();
            let mut pins: Vec<(Name, Ty)> = existing_pins
                .iter()
                .map(|(n, t)| {
                    (
                        n.clone(),
                        self.complete_preserved_hole_interface_aliases(
                            t,
                            type_ref,
                            extra_alias_checks,
                        ),
                    )
                })
                .collect();
            pins.extend(completed_written);
            if let Some(completed) = self.complete_interface_existential_pins(
                iface_qtn.clone(),
                iface_args.clone(),
                pins.clone(),
                has_written_pins,
                type_ref,
            ) {
                if !has_written_pins {
                    extra_alias_checks.push(alias_ty);
                }
                return completed;
            }
            if has_written_pins {
                pins.sort_by(|(a, _), (b, _)| a.cmp(b));
                return Ty::intern(InferTy::Interface(
                    iface_qtn,
                    iface_args.into(),
                    pins.into(),
                ));
            }
        } else if has_written_pins {
            return expanded;
        }
        alias_ty
    }

    fn complete_interface_existential_pins(
        &mut self,
        iface_qtn: baml_type::DeclName,
        iface_args: Vec<Ty>,
        raw_pins: Vec<(Name, Ty)>,
        validate_written_pins: bool,
        type_ref: baml_compiler2_hir::body_type_refs::BodyTypeRefId,
    ) -> Option<Ty> {
        let meta = crate::lower::interface_assoc_meta(self.db, &iface_qtn)?;
        if !validate_written_pins && meta.associated_types.is_empty() {
            return None;
        }
        let mut errors = Vec::new();
        let mut pins = if validate_written_pins {
            let declared: Vec<Name> = meta
                .associated_types
                .iter()
                .map(|(n, _)| n.clone())
                .collect();
            let validated =
                crate::lower::validate_interface_pins(&iface_qtn, &declared, raw_pins, &mut errors);
            if !validated.is_empty() {
                let plain_args: Vec<baml_type::Ty> = iface_args
                    .iter()
                    .map(|arg| {
                        ClosedTy::try_from(arg).map_or(baml_type::Ty::Error, |c| c.to_plain())
                    })
                    .collect();
                let plain_pins: Vec<(Name, baml_type::Ty)> = validated
                    .iter()
                    .filter_map(|(name, ty)| {
                        ClosedTy::try_from(ty)
                            .ok()
                            .map(|c| (name.clone(), c.to_plain()))
                    })
                    .collect();
                if !plain_pins.is_empty() {
                    let lowered = baml_type::Ty::Interface(
                        iface_qtn.clone(),
                        plain_args.into(),
                        plain_pins.into(),
                    );
                    errors.extend(crate::lower::bound_binding_violations(self.db, &lowered));
                }
            }
            validated
        } else {
            raw_pins
        };
        crate::lower::complete_existential_pins(
            &iface_qtn,
            &meta.associated_types,
            &mut pins,
            Ty::error,
            |default, so_far| {
                let self_ty = Ty::intern(InferTy::Interface(
                    iface_qtn.clone(),
                    iface_args.clone().into(),
                    so_far.to_vec().into(),
                ));
                let mut bindings: FxHashMap<baml_type::ParamTy, Ty> = meta
                    .generic_params
                    .iter()
                    .cloned()
                    .zip(iface_args.iter().cloned())
                    .collect();
                bindings.insert(meta.self_param.clone(), self_ty);
                Ty::from_plain(default).substitute_bindings(&bindings)
            },
            &mut errors,
        );
        for error in errors {
            self.report(PendingDiag::AnnotWf { type_ref, error });
        }
        Some(Ty::intern(InferTy::Interface(
            iface_qtn,
            iface_args.into(),
            pins.into(),
        )))
    }

    fn check_deferred_annotation_wf(&mut self) {
        let deferred = std::mem::take(&mut self.deferred_annotation_wf);
        if deferred.is_empty() {
            return;
        }
        let owner_env = self.owner_wf_scope_env().clone();
        for DeferredAnnotationWf {
            type_ref,
            ty,
            extra_alias_checks,
            scoped_bounds,
        } in deferred
        {
            let env = if scoped_bounds.is_empty() {
                std::borrow::Cow::Borrowed(&owner_env)
            } else {
                let mut env = owner_env.clone();
                env.extend(scoped_bounds);
                std::borrow::Cow::Owned(env)
            };
            let mut reported = Vec::new();
            for (idx, check_ty) in std::iter::once(ty).chain(extra_alias_checks).enumerate() {
                let lowering_ty = ty_to_lowering_ty(&self.table.resolve_completely(&check_ty));
                for error in
                    crate::interfaces::type_generic_bound_errors(self.db, &env, &lowering_ty)
                {
                    if idx == 0 || !reported.contains(&error) {
                        reported.push(error.clone());
                        self.report(PendingDiag::AnnotWf { type_ref, error });
                    }
                }
            }
        }
    }

    fn instantiate_holes(&mut self, ty: &baml_type::LoweringTy, at: HoleAnchor) -> Ty {
        self.ingest_lowered(ty, IngestHoles::Anchored(at))
    }

    fn ingest_lowered(&mut self, ty: &baml_type::LoweringTy, policy: IngestHoles) -> Ty {
        if let baml_type::LoweringTy::Infer = ty {
            return match policy {
                IngestHoles::Anchored(at) => {
                    let var_ty = self.table.new_var_ty();
                    if let InferTy::InferVar { var, .. } = var_ty.kind() {
                        self.hole_vars.push((*var, at));
                    }
                    var_ty
                }
                IngestHoles::ExprPosition(expr) => {
                    self.report(PendingDiag::ExprPositionHole { expr });
                    let var_ty = self.table.new_var_ty();
                    self.table.taint_vars_in(&var_ty);
                    var_ty
                }
            };
        }
        match baml_type::Ty::try_from(ty) {
            Ok(closed) => Ty::from_plain(&closed),
            Err(_) => self.ingest_lowered_slow(ty, policy),
        }
    }

    fn ingest_lowered_slow(&mut self, ty: &baml_type::LoweringTy, policy: IngestHoles) -> Ty {
        use baml_type::LoweringTy as LoweringTyShape;
        let kind = match ty {
            LoweringTyShape::List(inner) => InferTy::List(self.ingest_lowered(inner, policy)),
            LoweringTyShape::Map { key, value } => InferTy::Map {
                key: self.ingest_lowered(key, policy),
                value: self.ingest_lowered(value, policy),
            },
            LoweringTyShape::Union(members) => InferTy::Union(
                members
                    .iter()
                    .map(|member| self.ingest_lowered(member, policy))
                    .collect(),
            ),
            LoweringTyShape::Tuple(elements) => InferTy::Tuple(
                elements
                    .iter()
                    .map(|element| self.ingest_lowered(element, policy))
                    .collect(),
            ),
            LoweringTyShape::Class(name, args) => InferTy::Class(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
            ),
            LoweringTyShape::GenericTypeAlias(name, args) => InferTy::GenericTypeAlias(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
            ),
            LoweringTyShape::Interface(name, args, pins) => InferTy::Interface(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
                pins.iter()
                    .map(|(name, ty)| (name.clone(), self.ingest_lowered(ty, policy)))
                    .collect(),
            ),
            LoweringTyShape::Function {
                params,
                ret,
                throws,
            } => InferTy::Function {
                params: params
                    .iter()
                    .map(|param| baml_type::interned::InferFunctionParamTy {
                        name: param.name.clone(),
                        ty: self.ingest_lowered(&param.ty, policy),
                        mode: param.mode,
                    })
                    .collect(),
                ret: self.ingest_lowered(ret, policy),
                throws: self.ingest_lowered(throws, policy),
            },
            LoweringTyShape::Future(value, error) => InferTy::Future(
                self.ingest_lowered(value, policy),
                self.ingest_lowered(error, policy),
            ),
            LoweringTyShape::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => InferTy::AssociatedTypeProjection {
                base: self.ingest_lowered(base, policy),
                interface: baml_type::interned::InferInterface::new(
                    interface.name.clone(),
                    interface
                        .generics
                        .iter()
                        .map(|arg| self.ingest_lowered(arg, policy))
                        .collect(),
                    interface
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), self.ingest_lowered(ty, policy)))
                        .collect(),
                ),
                member: member.clone(),
            },
            _ => unreachable!("closed leaves take the ingest fast path"),
        };
        Ty::intern(kind)
    }

    fn reject_expr_position_holes(&mut self, ty: &baml_type::LoweringTy, at: ExprId) -> Ty {
        self.ingest_lowered(ty, IngestHoles::ExprPosition(at))
    }

    fn infer_catch(
        &mut self,
        body: &ExprBody,
        catch_expr: ExprId,
        base: ExprId,
        clause: &baml_compiler2_ast::CatchClause,
        expected: &Expectation,
    ) -> Ty {
        let mut entry_flow = self.flow.clone();
        let mut writes = self.assigned_bindings(body, base);
        for &arm in &clause.arms {
            writes.extend(self.assigned_bindings(body, body.catch_arms[arm].body));
        }
        for binding in writes {
            entry_flow.remove(&binding);
        }
        let branch_expectation = expected.adjust_for_branches(&mut self.table);
        self.throws_channels.push(ThrowsChannel::default());
        let entry_diverges = self.diverges();
        let base_ty = self.infer_branch(body, base, &branch_expectation);
        let base_diverges = self.diverges();
        let channel = self
            .throws_channels
            .pop()
            .expect("pushed above")
            .contributions;
        let channel = self.drop_escaping_effects(channel, None);
        if let Some(marker) = self.unknown_throws_params.get(&base).cloned() {
            let mut sole = true;
            for (at, contribution) in &channel {
                if *at == base || self.unknown_throws_params.get(at) == Some(&marker) {
                    continue;
                }
                let finalized = self.finalize_incoming_effect(contribution);
                let resolved = self.table.resolve_completely(&finalized);
                if self.effect_may_be_unknown(&resolved) {
                    sole = false;
                    break;
                }
            }
            if !sole {
                self.unknown_throws_params.remove(&base);
            }
        }
        self.flow = entry_flow;
        let mut facts: Vec<Ty> = Vec::new();
        for (_, contribution) in &channel {
            let finalized = self.finalize_incoming_effect(contribution);
            if matches!(finalized.kind(), InferTy::Never) {
                continue;
            }
            let resolved = self.table.resolve_completely(&finalized);
            let canonical = self.matrix_scrut(&resolved);
            match canonical.kind() {
                InferTy::Union(members) => {
                    for member in members {
                        if !facts.contains(member) {
                            facts.push(member.clone());
                        }
                    }
                }
                _ => {
                    if !facts.contains(&canonical) {
                        facts.push(canonical);
                    }
                }
            }
        }

        let had_facts = !facts.is_empty();
        let mut arm_tys = vec![base_ty];
        let mut all_arms_diverge = Diverges::Always;
        let clause_facts = facts.clone();
        let mut traps_every_panic = false;
        let clause_binding_ty = if facts.is_empty() {
            Ty::never()
        } else {
            self.union_of(&facts)
        };
        self.result
            .type_of_pat
            .insert(clause.binding, clause_binding_ty);
        if let Some(context) = clause.stack_trace_binding {
            let context_ty = match self
                .lang_decl(baml_base::LangPackage::Baml, &["errors"], "Context")
                .filter(|context| {
                    matches!(
                        self.facts.definition_of(context),
                        Some(baml_compiler2_hir::contributions::Definition::Class(_))
                    ) || mounted_class_loc(self.db, context).is_some()
                }) {
                Some(context) => crate::lower::class_ty(self.lang(), context, Vec::new()),
                None => Ty::error(),
            };
            self.result.type_of_pat.insert(context, context_ty);
        }
        for &arm_id in &clause.arms {
            let arm = &body.catch_arms[arm_id];
            let pending_before = self.journals.pending_diags.len();
            self.silent_probe_depth += 1;
            let probe = self.lower_pattern(body, arm.pattern, &Ty::intern(InferTy::Unknown));
            self.silent_probe_depth -= 1;
            self.journals.pending_diags.truncate(pending_before);
            let walked = probe.matched_ty.has_error().then(|| {
                let world = if facts.is_empty() {
                    Ty::never()
                } else {
                    self.union_of(&facts)
                };
                self.lower_pattern(body, arm.pattern, &world)
            });
            let decided = walked.as_ref().unwrap_or(&probe);
            let claim = decided.matched_ty.clone();
            let claim_is_total = decided.consumes_matched;
            let takes_everything = pat::takes_every_value(body, arm.pattern);
            let mut may: Vec<Ty> = Vec::new();
            let mut definite: Vec<Ty> = Vec::new();
            for fact in &facts {
                if self.provable_subtype(fact, &claim) {
                    may.push(fact.clone());
                    if claim_is_total {
                        definite.push(fact.clone());
                    }
                } else if self.provable_subtype(&claim, fact) {
                    may.push(fact.clone());
                }
            }
            let wildcard_traps_panics = takes_everything && clause.kind.wildcard_traps_panics();
            if wildcard_traps_panics {
                if traps_every_panic {
                    if may.is_empty() && had_facts {
                        self.report(PendingDiag::UnreachableArm {
                            expr: arm.body,
                            warning: true,
                        });
                    }
                } else {
                    if let Some(panic_iface) = self.panic_interface_ty() {
                        may.push(panic_iface);
                    }
                    traps_every_panic = true;
                }
            } else if let Some(panic) = self.panic_subset(&claim) {
                if claim_is_total
                    && self
                        .panic_interface_ty()
                        .is_some_and(|all_panics| self.provable_subtype(&all_panics, &panic))
                {
                    traps_every_panic = true;
                }
                may.push(panic);
            } else if had_facts && may.is_empty() && !claim.has_error() {
                self.report(PendingDiag::UnreachableArm {
                    expr: arm.body,
                    warning: true,
                });
            }
            let outcome = match walked {
                Some(outcome) => outcome,
                None => {
                    let arm_scrut = if may.is_empty() {
                        if takes_everything {
                            Ty::never()
                        } else {
                            claim.clone()
                        }
                    } else {
                        self.union_of(&may)
                    };
                    self.lower_pattern(body, arm.pattern, &arm_scrut)
                }
            };
            let entry_flow = self.flow.clone();
            if let Some(binding) = self.binding_for_pattern(clause.binding) {
                self.flow.insert(binding, outcome.matched_ty);
            }
            self.set_diverges(Diverges::Maybe);
            let arm_ty = self.infer_branch(body, arm.body, &branch_expectation);
            all_arms_diverge = all_arms_diverge.and(self.diverges());
            self.flow = entry_flow;
            arm_tys.push(arm_ty);
            facts.retain(|fact| !definite.contains(fact));
        }
        self.set_diverges(entry_diverges.or(base_diverges.and(all_arms_diverge)));
        if clause.kind.requires_error_coverage() {
            self.judge_catch_coverage(
                catch_expr,
                clause.kind,
                &clause_facts,
                &facts,
                traps_every_panic,
            );
            facts.clear();
        }
        for fact in &facts {
            self.record_throw(base, fact);
        }
        let parts = std::iter::once(base)
            .chain(clause.arms.iter().map(|&arm| body.catch_arms[arm].body))
            .zip(&arm_tys)
            .map(|(value, ty)| (ty.clone(), self.take_units(value)))
            .collect();
        let units = self.join_units(parts, expected);
        if !units.is_empty() {
            self.unjudged_units.insert(catch_expr, units);
        }
        self.join(&arm_tys)
    }

    fn judge_catch_coverage(
        &mut self,
        at: ExprId,
        kind: baml_compiler2_ast::CatchClauseKind,
        received: &[Ty],
        unhandled: &[Ty],
        traps_every_panic: bool,
    ) {
        if unhandled.iter().any(Ty::has_error) {
            return;
        }
        let mut widened = |facts: &[Ty]| -> Vec<baml_type::Ty> {
            facts
                .iter()
                .flat_map(|fact| {
                    crate::throw_facts::flatten_declared_ty_to_facts(&self.plain_finalized(fact))
                })
                .collect()
        };
        let caught = throws_clause_union(widened(received)).unwrap_or(baml_type::Ty::Never);
        let mut missing: Vec<String> = widened(unhandled)
            .iter()
            .map(|leaf| leaf.spell(&self.viewpoint()))
            .collect();
        if kind.requires_panic_coverage()
            && !traps_every_panic
            && let Some(panic_iface) = self.panic_interface_ty()
        {
            missing.push(self.plain_finalized(&panic_iface).spell(&self.viewpoint()));
        }
        if missing.is_empty() {
            return;
        }
        missing.sort();
        missing.dedup();
        self.report(PendingDiag::NonExhaustiveCatchAll {
            expr: at,
            keyword: kind.keyword(),
            caught,
            missing,
        });
    }

    fn panic_interface_ty(&self) -> Option<Ty> {
        let head = crate::layout::panic_interface_head(self.db)?;
        Some(Ty::intern(InferTy::Interface(
            head,
            Box::new([]),
            Box::new([]),
        )))
    }

    fn is_panic_leaf(&self, ty: &Ty) -> bool {
        match ty.kind() {
            InferTy::Class(qtn, _) => crate::layout::class_head_is_panic(self.db, qtn),
            InferTy::Interface(qtn, _, _) => crate::layout::interface_head_is_panic(self.db, qtn),
            InferTy::TypeVar(param) => self.facts.bounds().get(param).is_some_and(|bounds| {
                bounds
                    .iter()
                    .any(|bound| crate::layout::interface_head_is_panic(self.db, &bound.name))
            }),
            _ => false,
        }
    }

    fn panic_subset(&mut self, claim: &Ty) -> Option<Ty> {
        let expanded = self.expand_alias_ty(claim);
        if self.is_panic_leaf(&expanded) {
            return Some(expanded);
        }
        match expanded.kind() {
            InferTy::Union(members) => {
                let members = members.to_vec();
                let panics: Vec<Ty> = members
                    .iter()
                    .filter_map(|member| self.panic_subset(member))
                    .collect();
                if panics.is_empty() {
                    None
                } else {
                    Some(self.union_of(&panics))
                }
            }
            _ => None,
        }
    }

    fn non_panic_subset(&mut self, ty: &Ty) -> Option<Ty> {
        let expanded = self.expand_alias_ty(ty);
        if self.is_panic_leaf(&expanded) {
            return None;
        }
        match expanded.kind() {
            InferTy::Union(members) => {
                let members = members.to_vec();
                let rest: Vec<Ty> = members
                    .iter()
                    .filter_map(|member| self.non_panic_subset(member))
                    .collect();
                if rest.is_empty() {
                    None
                } else {
                    Some(self.union_of(&rest))
                }
            }
            _ => Some(expanded),
        }
    }

    fn finalize_incoming_effect(&mut self, ty: &Ty) -> Ty {
        let mut resolved = self.force_occurring_vars(ty);
        while resolved.has_infer() && self.force_classes_naming(&resolved) {
            resolved = self.force_occurring_vars(&resolved);
        }
        if !resolved.has_infer() {
            return resolved;
        }
        let InferTy::Union(members) = resolved.kind() else {
            return Ty::never();
        };
        let known: Vec<Ty> = members
            .iter()
            .filter(|member| !member.has_infer())
            .cloned()
            .collect();
        if known.is_empty() {
            Ty::never()
        } else {
            self.union_of(&known)
        }
    }

    fn force_classes_naming(&mut self, ty: &Ty) -> bool {
        let mut named = Vec::new();
        collect_infer_vars(ty, &mut named);
        let mut progressed = false;
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            if named.contains(&var) {
                continue;
            }
            let names_one = bounds.lowers.iter().chain(&bounds.uppers).any(|bound| {
                let mut in_bound = Vec::new();
                collect_infer_vars(&self.table.resolve_completely(&bound.ty), &mut in_bound);
                in_bound.iter().any(|var| named.contains(var))
            });
            if names_one && self.try_solve_bounded_var(var, &bounds) {
                progressed = true;
            }
        }
        let replayed = self.replay_solved_class_bounds();
        let drained = self.drain_deferred_subs();
        progressed || replayed || drained
    }

    fn check_needless_chain(&mut self, body: &ExprBody, expr: ExprId, base: ExprId, base_ty: &Ty) {
        let resolved = self.table.resolve_completely(base_ty);
        if resolved.has_error() || resolved.has_infer() {
            return;
        }
        let resolved = self.structurally_resolve(&resolved);
        let nullable = match resolved.kind() {
            InferTy::Null | InferTy::Unknown => true,
            InferTy::Union(members) => members
                .iter()
                .any(|member| matches!(member.kind(), InferTy::Null)),
            _ => false,
        };
        let base_is_chain = matches!(
            body.exprs[base],
            Expr::OptionalMemberAccess { .. } | Expr::OptionalCall { .. }
        );
        if !nullable && !base_is_chain {
            self.report(PendingDiag::UnnecessaryOptionalChain {
                expr,
                expr_text: body.display_expr(expr),
                base_text: body.display_expr(base),
            });
        }
    }

    fn check_tag_values(&mut self, body: &ExprBody) {
        for &value in &body.tag_values {
            let Some(ty) = self.result.type_of_expr.get(&value).cloned() else {
                continue;
            };
            let resolved = self.table.resolve_completely(&ty);
            if resolved.has_error() || resolved.has_infer() {
                continue;
            }
            if self.cached_equivalent(&resolved, &Ty::null()) {
                self.report(PendingDiag::InterpolatedMaybeNull {
                    expr: value,
                    ty: resolved,
                });
            }
        }
    }

    fn check_template_interps_strict(&mut self, segments: &[baml_compiler2_ast::TemplateSegment]) {
        use baml_compiler2_ast::TemplateSegment;
        for segment in segments {
            match segment {
                TemplateSegment::Interp(expr) => {
                    let Some(ty) = self.result.type_of_expr.get(expr).cloned() else {
                        continue;
                    };
                    let resolved = self.table.resolve_completely(&ty);
                    if resolved.has_error() || resolved.has_infer() {
                        continue;
                    }
                    let nullable = match resolved.kind() {
                        InferTy::Null => true,
                        InferTy::Union(members) => members
                            .iter()
                            .any(|member| matches!(member.kind(), InferTy::Null)),
                        _ => false,
                    };
                    if nullable {
                        self.report(PendingDiag::InterpolatedMaybeNull {
                            expr: *expr,
                            ty: resolved,
                        });
                    } else if self.holds_role_marker(&resolved, ROLE_MARKER_FUEL) {
                        self.report(PendingDiag::InterpolatedRoleMarker {
                            expr: *expr,
                            ty: resolved,
                        });
                    }
                }
                TemplateSegment::For { body, .. } | TemplateSegment::CStyleFor { body, .. } => {
                    self.check_template_interps_strict(body);
                }
                TemplateSegment::If {
                    branches,
                    else_body,
                } => {
                    for branch in branches {
                        self.check_template_interps_strict(&branch.body);
                    }
                    if let Some(else_body) = else_body {
                        self.check_template_interps_strict(else_body);
                    }
                }
                TemplateSegment::Text(_) | TemplateSegment::Effect { .. } => {}
            }
        }
    }

    fn holds_role_marker(&self, ty: &Ty, fuel: u8) -> bool {
        if fuel == 0 {
            return false;
        }
        let expanded = self.expand_alias_ty(ty);
        match expanded.kind() {
            InferTy::Class(name, _) => {
                name.is_lang_root_type(self.lang(), baml_base::LangPackage::Ai, "Role")
            }
            InferTy::Union(members) => members
                .iter()
                .any(|member| self.holds_role_marker(member, fuel - 1)),
            InferTy::List(element) => self.holds_role_marker(element, fuel - 1),
            InferTy::Map { value, .. } => self.holds_role_marker(value, fuel - 1),
            _ => false,
        }
    }

    fn alias_member_facts(&self, ty: &baml_type::Ty) -> std::collections::BTreeSet<baml_type::Ty> {
        fn visit(
            facts: &Facts<'_>,
            ty: &baml_type::Ty,
            seen: &mut FxHashSet<baml_type::Ty>,
            out: &mut std::collections::BTreeSet<baml_type::Ty>,
        ) {
            for leaf in crate::throw_facts::flatten_declared_ty_to_facts(ty) {
                match &leaf {
                    baml_type::Ty::TypeAlias(name) => {
                        if seen.insert(leaf.clone())
                            && let Some(target) =
                                baml_type::normalize::TypeContext::alias_def(facts, name)
                        {
                            visit(facts, &target, seen, out);
                        }
                    }
                    baml_type::Ty::GenericTypeAlias(name, args) => {
                        if seen.insert(leaf.clone())
                            && let Some(target) =
                                baml_type::normalize::TypeContext::generic_alias_def(
                                    facts, name, args,
                                )
                        {
                            visit(facts, &target, seen, out);
                        }
                    }
                    _ => {
                        out.insert(leaf);
                    }
                }
            }
        }

        let mut out = std::collections::BTreeSet::new();
        visit(&self.facts, ty, &mut FxHashSet::default(), &mut out);
        out
    }

    fn judge_throws_contract_coverage(&mut self, contract: ThrowsContract) {
        let ThrowsContract {
            declared,
            contributions,
            at: root,
        } = contract;
        if declared.has_error() {
            return;
        }
        let is_open_contract = crate::lower::is_open_throws_contract(self.db, &declared);
        let declared_for_coverage = if is_open_contract {
            rendered_plain(&declared)
        } else {
            self.plain_finalized(&declared)
        };
        let written_aliases: Vec<baml_type::Ty> =
            crate::package_interface::flatten_ty_to_facts(&rendered_plain(&declared))
                .into_iter()
                .filter(|fact| {
                    matches!(
                        fact,
                        baml_type::Ty::TypeAlias(..) | baml_type::Ty::GenericTypeAlias(..)
                    )
                })
                .collect();
        let alias_members: std::collections::BTreeSet<baml_type::Ty> = written_aliases
            .iter()
            .flat_map(|alias| self.alias_member_facts(alias))
            .collect();
        let declared_facts: std::collections::BTreeSet<baml_type::Ty> = written_aliases
            .iter()
            .cloned()
            .chain(
                crate::package_interface::flatten_ty_to_facts(&declared_for_coverage)
                    .into_iter()
                    .filter(|fact| {
                        crate::throw_facts::flatten_declared_ty_to_facts(fact)
                            .iter()
                            .any(|leaf| {
                                !alias_members.contains(leaf)
                                    && !alias_members.iter().any(|member| {
                                        baml_type::normalize::equivalent(leaf, member, &self.facts)
                                    })
                            })
                    }),
            )
            .collect();
        let effective: std::collections::BTreeSet<baml_type::Ty> = contributions
            .iter()
            .flat_map(|(_, ty)| {
                crate::throw_facts::flatten_declared_ty_to_facts(&self.plain_finalized(ty))
            })
            .collect();
        let relaxed: std::collections::BTreeSet<baml_type::Ty> = effective
            .iter()
            .filter(|fact| mentions_scoped_param(fact))
            .flat_map(|fact| {
                crate::throw_facts::flatten_declared_ty_to_facts(&nearest_scoped_relaxation(
                    fact,
                    RelaxationVariance::Covariant,
                ))
            })
            .collect();
        if is_open_contract {
            let throws_unknown = effective
                .iter()
                .any(|ty| crate::lower::is_open_throws_contract(self.db, &Ty::from_plain(ty)))
                || relaxed
                    .iter()
                    .any(|ty| matches!(ty, baml_type::Ty::Unknown));
            if !throws_unknown {
                let inferred = throws_clause_union(
                    effective
                        .iter()
                        .filter(|fact| !mentions_scoped_param(fact))
                        .chain(relaxed.iter())
                        .cloned(),
                );
                self.report(PendingDiag::ImpreciseUnknownThrows {
                    at: root,
                    inferred,
                    needs_declaration: !relaxed.is_empty(),
                });
                return;
            }
        }
        let effective_members: std::collections::BTreeSet<baml_type::Ty> = effective
            .iter()
            .flat_map(|fact| self.alias_member_facts(fact))
            .collect();
        let leaf_covered = |leaf: &baml_type::Ty| {
            effective.contains(leaf)
                || effective_members.contains(leaf)
                || relaxed.contains(leaf)
                || effective
                    .iter()
                    .any(|eff| baml_type::normalize::equivalent(eff, leaf, &self.facts))
                || matches!(leaf, baml_type::Ty::Interface(..))
                    && effective
                        .iter()
                        .any(|eff| baml_type::normalize::is_subtype(eff, leaf, &self.facts))
        };
        let mut extra_types: Vec<String> = declared_facts
            .iter()
            .filter(|decl| {
                let covered = if matches!(
                    decl,
                    baml_type::Ty::TypeAlias(..) | baml_type::Ty::GenericTypeAlias(..)
                ) {
                    self.alias_member_facts(decl).iter().any(&leaf_covered)
                } else {
                    crate::throw_facts::flatten_declared_ty_to_facts(decl)
                        .iter()
                        .all(&leaf_covered)
                };
                !covered
            })
            .filter(|ty| {
                !is_open_contract
                    || !crate::lower::is_open_throws_contract(self.db, &Ty::from_plain(ty))
            })
            .map(|ty| ty.spell(&self.viewpoint()))
            .collect();
        extra_types.sort();
        if !extra_types.is_empty() {
            self.report(PendingDiag::ExtraneousThrows {
                at: root,
                extra_types,
            });
        }
    }

    fn check_throws_contribution(&mut self, at: ExprId, contribution: &Ty, declared: &Ty) {
        if self.escaping_scoped_param(contribution).is_some()
            && self.declared_name_publishes(contribution, declared)
        {
            return;
        }
        if !declared.has_error() && (contribution.has_infer() || !self.sub(contribution, declared))
        {
            self.report(PendingDiag::ThrowsViolation {
                at,
                declared: declared.clone(),
                extra: contribution.clone(),
            });
        }
    }

    fn unknown_throws_help(
        &self,
        declared: &baml_type::Ty,
        at: ExprId,
    ) -> crate::diagnostics::UnknownThrowsHelp {
        let unknown_error =
            self.lang_decl(baml_base::LangPackage::Baml, &["errors"], "UnknownError");
        let is_unknown_error = |ty: &baml_type::Ty| {
            matches!(ty, baml_type::Ty::Class(name, args)
                if args.is_empty() && Some(name) == unknown_error.as_ref())
        };
        let members: Vec<baml_type::Ty> = match declared {
            baml_type::Ty::Never => Vec::new(),
            baml_type::Ty::Union(members) => members.to_vec(),
            other => vec![other.clone()],
        };
        crate::diagnostics::UnknownThrowsHelp {
            declares_unknown_error: members.iter().any(is_unknown_error),
            known: throws_clause_union(
                members
                    .into_iter()
                    .filter(|member| !is_unknown_error(member)),
            )
            .unwrap_or(baml_type::Ty::Never),
            param: self.unknown_throws_params.get(&at).cloned(),
        }
    }

    fn unknown_throws_param_of_callee(
        &self,
        callee: ExprId,
    ) -> Option<crate::diagnostics::UnknownThrowsParam> {
        fn writes_unknown_throws(ty: &baml_type::Ty) -> bool {
            match ty {
                baml_type::Ty::Function { throws, .. } => {
                    matches!(**throws, baml_type::Ty::Unknown)
                }
                baml_type::Ty::Union(members) => members.iter().any(writes_unknown_throws),
                _ => false,
            }
        }
        if let Some(PathResolution::Local(binding)) = self.path_resolution(callee)
            && let BindingKind::Parameter(index) = binding.kind
            && Some(binding.scope) == self.owner_scope
            && let Some(function) = self.owner_function()
            && let Some(param_ty) = self.param_tys.get(index)
            && let InferTy::Function { throws, .. } = param_ty.kind()
            && matches!(throws.kind(), InferTy::Unknown)
        {
            let data = baml_compiler2_hir::item_data::function_data(self.db, function);
            return Some(crate::diagnostics::UnknownThrowsParam {
                param: data.params.get(index)?.name.clone(),
                callee: None,
            });
        }
        let DeclRef::Source(function) = self.result.callee_resolution(callee)?.callable(self.db)?
        else {
            return None;
        };
        let traced = infer_function_body(self.db, function)
            .unknown_throws_param
            .as_ref()?;
        let param = callable_signature(self.db, DeclRef::Source(function))
            .params
            .iter()
            .find(|param| {
                param.name.as_ref() == Some(traced) && writes_unknown_throws(&param.ty)
            })?;
        Some(crate::diagnostics::UnknownThrowsParam {
            param: param.name.clone()?,
            callee: Some(
                baml_compiler2_hir::item_data::function_data(self.db, function)
                    .name
                    .clone(),
            ),
        })
    }

    fn effect_may_be_unknown(&self, ty: &Ty) -> bool {
        fn walk(this: &InferenceContext<'_>, ty: &Ty, fuel: u8) -> bool {
            match ty.kind() {
                InferTy::Unknown => true,
                InferTy::Union(members) => members.iter().any(|member| walk(this, member, fuel)),
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) => {
                    fuel == 0 || walk(this, &this.expand_alias_ty(ty), fuel - 1)
                }
                _ => false,
            }
        }
        walk(self, ty, 8)
    }

    fn sole_unknown_throws_param(
        &self,
        contributions: &[(ExprId, Ty)],
        resolved: &[Ty],
    ) -> Option<Name> {
        let mut found: Option<Name> = None;
        for ((at, _), ty) in contributions.iter().zip(resolved) {
            if !self.effect_may_be_unknown(ty) {
                continue;
            }
            let param = self.own_unknown_param_callees.get(at)?;
            match &found {
                Some(name) if name != param => return None,
                _ => found = Some(param.clone()),
            }
        }
        found
    }

    fn record_throw(&mut self, at: ExprId, ty: &Ty) {
        if matches!(ty.kind(), InferTy::Never) || ty.has_error() {
            return;
        }
        let ty = if self.panic_subset(ty).is_some() {
            match self.non_panic_subset(ty) {
                Some(rest) => rest,
                None => return,
            }
        } else {
            ty.clone()
        };
        let contribution = ty;
        let owner_contract = match self.throws_channels.as_slice() {
            [owner] => owner.clause.closed().cloned(),
            _ => None,
        };
        if let Some(declared) = owner_contract {
            self.check_throws_contribution(at, &contribution, &declared);
        }
        self.throws_channels
            .last_mut()
            .expect("channel stack never empty")
            .contributions
            .push((at, contribution));
    }

    fn write_member_resolution(&mut self, expr: ExprId, resolution: MemberResolution<'db, Ty>) {
        self.result.member_resolutions.insert(expr, resolution);
    }

    fn write_call_type_args(
        &mut self,
        call: ExprId,
        type_args: &[Ty],
        own_offset: usize,
    ) -> Vec<Ty> {
        self.write_call_type_args_with_skip(call, type_args, own_offset, 0)
    }

    fn write_call_type_args_with_skip(
        &mut self,
        call: ExprId,
        type_args: &[Ty],
        own_offset: usize,
        skip: usize,
    ) -> Vec<Ty> {
        let explicit = self
            .type_refs
            .expr_type_args
            .get(&call)
            .is_some_and(|args| args.len() > skip);
        let type_args = type_args.to_vec();
        let plan = self.result.call_plans.entry(call).or_default();
        plan.type_args.clone_from(&type_args);
        plan.own_offset = own_offset;
        plan.explicit = explicit;
        type_args
    }

    fn walk_path_members(
        &mut self,
        expr: ExprId,
        root_ty: Ty,
        members: &[baml_type::Name],
    ) -> (Ty, Vec<ResolvedPathSegment<'db, Ty>>) {
        let mut steps = vec![ResolvedPathSegment {
            ty: root_ty.clone(),
            resolution: None,
        }];
        let mut ty = root_ty;
        for member in members {
            let (next, resolution) = self.field_access_resolved(expr, &ty, member);
            steps.push(ResolvedPathSegment {
                ty: next.clone(),
                resolution,
            });
            ty = next;
        }
        (ty, steps)
    }

    fn write_resolved_path(&mut self, expr: ExprId, steps: Vec<ResolvedPathSegment<'db, Ty>>) {
        if steps.len() < 2 {
            return;
        }
        if let Some(last) = steps.last().and_then(|step| step.resolution.clone()) {
            self.write_member_resolution(expr, last);
        }
        self.result
            .path_resolutions
            .insert(expr, ResolvedPath { segments: steps });
    }

    fn untyped_empty_container_ty(
        &mut self,
        expr: ExprId,
        make_container: impl FnOnce(Ty) -> Ty,
    ) -> Ty {
        let slot = self.table.new_var_ty_of(unify::VarPolicy::ContainerSlot);
        let InferTy::InferVar { var, .. } = slot.kind() else {
            unreachable!("a fresh establishment variable must be an inference type");
        };
        let var = *var;
        let containing_type = make_container(slot);
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::TypeMustBeKnown {
                location: crate::diagnostics::DiagnosticLocation::Expr(expr),
                containing_type: containing_type.clone(),
            },
        );
        containing_type
    }

    fn untyped_lambda_parameter_ty(
        &mut self,
        lambda: ExprId,
        parameter_index: usize,
        name: baml_type::Name,
    ) -> Ty {
        let ty = self.table.new_var_ty_of(unify::VarPolicy::LambdaParam);
        let InferTy::InferVar { var, .. } = ty.kind() else {
            unreachable!("a fresh lambda parameter variable must be an inference type");
        };
        let var = *var;
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::LambdaParameter {
                lambda,
                parameter_index,
                name,
            },
        );
        ty
    }

    fn take_unresolved_infer_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let origins: Vec<(baml_type::interned::InferVar, InferVarOrigin)> =
            std::mem::take(&mut self.journals.infer_var_origins)
                .into_iter()
                .collect();
        let mut diagnostics = Vec::new();
        for (var, origin) in &origins {
            let InferVarOrigin::LambdaParameter {
                lambda,
                parameter_index,
                name,
            } = origin
            else {
                continue;
            };
            let Some(root) = self.unsolved_undiagnosed_root(*var) else {
                continue;
            };
            self.diagnosed_infer_vars.insert(root);
            diagnostics.push((
                crate::diagnostics::DiagnosticLocation::LambdaParameter(*lambda, *parameter_index),
                crate::diagnostics::TirTypeError::CannotInferLambdaParamType {
                    param_name: name.clone(),
                },
            ));
        }
        for (var, origin) in &origins {
            let InferVarOrigin::TypeMustBeKnown {
                location,
                containing_type,
            } = origin
            else {
                continue;
            };
            let Some(root) = self.unsolved_undiagnosed_root(*var) else {
                continue;
            };
            let full_type = self.table.resolve_completely(containing_type);
            if full_type.has_error() {
                continue;
            }
            self.diagnosed_infer_vars.insert(root);
            diagnostics.push((
                location.clone(),
                crate::diagnostics::TirTypeError::TypeMustBeKnown {
                    full_type: self.plain_finalized(&full_type),
                },
            ));
        }
        let mut by_site: Vec<(
            ExprId,
            baml_type::ParamTy,
            Option<Vec<baml_type::interned::InferVar>>,
        )> = Vec::new();
        for (var, origin) in &origins {
            let InferVarOrigin::TypeParameter { site, param, .. } = origin else {
                continue;
            };
            let root = self.unsolved_undiagnosed_root(*var);
            match by_site
                .iter_mut()
                .find(|(seen_site, seen_param, _)| seen_site == site && seen_param == param)
            {
                Some((_, _, roots)) => match (roots.as_mut(), root) {
                    (Some(roots), Some(root)) => roots.push(root),
                    (_, None) => *roots = None,
                    (None, Some(_)) => {}
                },
                None => by_site.push((*site, param.clone(), root.map(|root| vec![root]))),
            }
        }
        for (site, param, roots) in by_site {
            let name = param.name().clone();
            let Some(roots) = roots else {
                continue;
            };
            let conflict = roots
                .first()
                .and_then(|root| self.conflicting_lower_bounds(*root));
            if roots
                .iter()
                .all(|root| self.diagnosed_infer_vars.contains(root))
            {
                continue;
            }
            self.diagnosed_infer_vars.extend(roots);
            let error = match conflict {
                Some((first, second)) => {
                    crate::diagnostics::TirTypeError::ConflictingTypeArguments {
                        name,
                        first: self.plain_finalized(&first),
                        second: self.plain_finalized(&second),
                    }
                }
                None => crate::diagnostics::TirTypeError::CannotInferTypeParameter { name },
            };
            diagnostics.push((crate::diagnostics::DiagnosticLocation::Expr(site), error));
        }
        diagnostics
    }

    fn taint_classes_owned_by_mismatches(&mut self) {
        let direct: Vec<(Ty, Ty)> = self.result.type_mismatches.values().cloned().collect();
        let provisional: Vec<(Ty, Ty)> = self
            .journals
            .provisional_checks
            .iter()
            .map(|(_, expected, actual)| (expected.clone(), actual.clone()))
            .collect();
        for (expected, actual) in direct {
            let finalized_expected = self.finalize_ty(&expected).into_ty();
            let finalized_actual = self.finalize_ty(&actual).into_ty();
            if !self.direct_mismatch_holds(&finalized_expected, &finalized_actual) {
                continue;
            }
            self.table.taint_vars_in(&expected);
            self.table.taint_vars_in(&actual);
        }
        for (expected, actual) in provisional {
            let finalized_expected = self.finalize_ty(&expected).into_ty();
            let finalized_actual = self.finalize_ty(&actual).into_ty();
            if finalized_expected.has_error()
                || finalized_actual.has_error()
                || self.cached_subtype(&finalized_actual, &finalized_expected)
            {
                continue;
            }
            self.table.taint_vars_in(&expected);
            self.table.taint_vars_in(&actual);
        }
    }

    fn direct_mismatch_holds(&self, expected: &Ty, actual: &Ty) -> bool {
        !matches!(expected.kind(), InferTy::Error)
            && !matches!(actual.kind(), InferTy::Error)
            && !self.cached_subtype(actual, expected)
    }

    fn taint_classes_owned_by_value_reports(&mut self) {
        let evidence: Vec<Ty> = self
            .journals
            .pending_diags
            .iter()
            .filter_map(|pending| match pending {
                PendingDiag::GenericFunctionValueNotSpecialized {
                    inference_evidence, ..
                } => Some(inference_evidence.iter().cloned()),
                _ => None,
            })
            .flatten()
            .collect();
        for ty in evidence {
            self.table.taint_vars_in(&ty);
        }
    }

    fn solve_conflicting_classes_from_their_demand(&mut self) -> bool {
        let mut classes = self.table.unsolved_bounded_vars();
        classes.sort_by_key(|(var, _)| var.index());
        let mut progressed = false;
        for (var, bounds) in classes {
            if self.solve_conflicting_class_from_its_demand(var, &bounds) {
                progressed = true;
            }
        }
        progressed
    }

    fn effect_default_keep_open(&mut self) -> Vec<baml_type::interned::InferVar> {
        let value_slots: Vec<baml_type::interned::InferVar> = self
            .journals
            .infer_var_origins
            .iter()
            .filter_map(|(var, origin)| match origin {
                InferVarOrigin::TypeParameter { effect: false, .. } => Some(*var),
                InferVarOrigin::TypeParameter { effect: true, .. }
                | InferVarOrigin::TypeMustBeKnown { .. }
                | InferVarOrigin::LambdaParameter { .. } => None,
            })
            .collect();
        let mut roots = Vec::new();
        for var in value_slots {
            if let Some(root) = self.table.unsolved_root_var(var)
                && !roots.contains(&root)
            {
                roots.push(root);
            }
        }
        roots
    }

    fn solve_conflicting_class_from_its_demand(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
    ) -> bool {
        if self.table.is_solved(var)
            || self.table.unsolved_policy(var) != Some(unify::VarPolicy::Value)
        {
            return false;
        }
        let ground = |this: &mut Self, bounds: &[unify::Bound]| -> Option<Vec<Ty>> {
            bounds
                .iter()
                .map(|bound| this.table.resolve_completely(&bound.ty))
                .map(|ty| (!ty.has_infer() && !ty.has_error()).then_some(ty))
                .collect()
        };
        let Some(lowers) = ground(self, &bounds.lowers) else {
            return false;
        };
        let Some(uppers) = ground(self, &bounds.uppers) else {
            return false;
        };
        let uppers: Vec<Ty> = uppers
            .into_iter()
            .filter(|upper| !matches!(upper.kind(), InferTy::Unknown))
            .collect();
        if lowers.len() < 2 || uppers.is_empty() || self.lowers_join(&lowers, &[]).is_some() {
            return false;
        }
        let Some(minimum) = uppers
            .iter()
            .find(|candidate| {
                uppers
                    .iter()
                    .all(|upper| self.cached_subtype(candidate, upper))
            })
            .cloned()
        else {
            return false;
        };
        if !lowers
            .iter()
            .all(|lower| self.cached_subtype(lower, &minimum))
        {
            return false;
        }
        self.table.solve(var, minimum);
        true
    }

    fn conflicting_lower_bounds(
        &mut self,
        root: baml_type::interned::InferVar,
    ) -> Option<(Ty, Ty)> {
        let bounds = self.table.var_bounds(root);
        let mut lowers: Vec<Ty> = Vec::new();
        for bound in &bounds.lowers {
            let ty = self.table.resolve_completely(&bound.ty);
            if ty.has_infer() || ty.has_error() {
                continue;
            }
            let ty = self.widen_fresh(&ty);
            if !lowers.contains(&ty) {
                lowers.push(ty);
            }
        }
        if lowers.len() < 2 || self.lowers_join(&lowers, &[]).is_some() {
            return None;
        }
        Some((lowers[0].clone(), lowers[1].clone()))
    }

    fn take_unsolved_hole_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let mut by_anchor: Vec<(HoleAnchor, bool)> = Vec::new();
        for (var, at) in std::mem::take(&mut self.hole_vars) {
            let resolved = self.table.resolve_completely(&Ty::infer_var(var));
            let open_roots = self.table.open_roots_in(&resolved);
            let solved = open_roots.is_empty();
            self.diagnosed_infer_vars.extend(open_roots);
            match by_anchor.iter_mut().find(|(seen, _)| *seen == at) {
                Some((_, any_solved)) => *any_solved |= solved,
                None => by_anchor.push((at, solved)),
            }
        }
        by_anchor
            .into_iter()
            .filter(|&(_, any_solved)| !any_solved)
            .map(|(at, _)| {
                let location = match at {
                    HoleAnchor::TypeRef(type_ref) => {
                        crate::diagnostics::DiagnosticLocation::BodyTypeRef(type_ref)
                    }
                };
                (location, crate::diagnostics::TirTypeError::CannotInferType)
            })
            .collect()
    }

    fn take_writeback_backstop_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let sites: Vec<(crate::diagnostics::DiagnosticLocation, Ty)> = self
            .result
            .recorded_types()
            .into_iter()
            .filter(|(_, ty)| ty.has_infer())
            .filter_map(|(site, ty)| {
                debug_assert!(
                    site.location().is_some(),
                    "only a site with a location carries an open class here: {site:?}"
                );
                Some((site.location()?, ty.clone()))
            })
            .collect();
        let mut diagnostics = Vec::new();
        for (location, ty) in sites {
            let resolved = self.table.resolve_completely(&ty);
            let mut owed = false;
            for root in self.table.open_roots_in(&resolved) {
                if let Some(root) = self.unsolved_undiagnosed_root(root) {
                    self.diagnosed_infer_vars.insert(root);
                    owed = true;
                }
            }
            if owed {
                diagnostics.push((
                    location,
                    crate::diagnostics::TirTypeError::TypeMustBeKnown {
                        full_type: self.plain_finalized(&resolved),
                    },
                ));
            }
        }
        diagnostics
    }

    fn open_classes_owned(&mut self, ty: &Ty) -> bool {
        let roots = self.table.open_roots_in(ty);
        !roots.is_empty() && roots.iter().all(|&root| self.table.is_tainted(root))
    }

    fn unsolved_undiagnosed_root(
        &mut self,
        var: baml_type::interned::InferVar,
    ) -> Option<baml_type::interned::InferVar> {
        let root = self.table.unsolved_root_var(var)?;
        if self.table.is_tainted(root) || self.diagnosed_infer_vars.contains(&root) {
            return None;
        }
        Some(root)
    }

    fn finish(mut self, body: Option<&ExprBody>) -> InferenceResult<'db> {
        loop {
            let solved = self.resolve_bounded_vars(SolveTier::Ground);
            let replayed = self.replay_solved_class_bounds();
            let obligations = self.discharge_obligations_once();
            let subs = self.drain_deferred_subs();
            if solved || replayed || obligations || subs {
                continue;
            }
            if self.resolve_bounded_vars(SolveTier::GroundSubset) {
                continue;
            }
            let mut defaulted = false;
            if let Some(body) = body {
                for (expr, node) in body.exprs.iter() {
                    if !matches!(node, Expr::Map { members } if members.is_empty()) {
                        continue;
                    }
                    let Some(ty) = self.result.type_of_expr.get(&expr) else {
                        continue;
                    };
                    let ty = self.table.resolve_completely(ty);
                    let InferTy::Map { key, .. } = ty.kind() else {
                        continue;
                    };
                    let InferTy::InferVar { var, .. } = key.kind() else {
                        continue;
                    };
                    let bounds = self.table.var_bounds(*var);
                    if bounds.lowers.is_empty() && bounds.uppers.is_empty() {
                        defaulted |= self.table.unify(key, &Ty::string()).is_ok();
                    }
                }
            }
            if defaulted {
                continue;
            }
            if self.solve_conflicting_classes_from_their_demand() {
                continue;
            }
            let keep_open = self.effect_default_keep_open();
            if self.table.default_unsolved_effects_to_never(&keep_open) {
                continue;
            }
            break;
        }
        self.report_contradictory_bounds();
        for (actual, expected, anchor) in std::mem::take(&mut self.journals.deferred_subs) {
            let Some(anchor) = anchor else { continue };
            let actual = self.table.resolve_completely(&actual);
            let expected = self.table.resolve_completely(&expected);
            if actual.has_projection()
                || expected.has_projection()
                || actual.has_error()
                || expected.has_error()
            {
                continue;
            }
            let judged_actual = skolemize_infer(&actual);
            let judged_expected = skolemize_infer(&expected);
            if !self.cached_subtype(&judged_actual, &judged_expected) {
                self.result
                    .type_mismatches
                    .entry(anchor)
                    .or_insert((expected, actual));
            }
        }
        self.settle_stalled_obligations();
        self.check_deferred_annotation_wf();
        if let Some(root) = self.body_root {
            for (param, value) in std::mem::take(&mut self.journals.anchorless_escapes) {
                self.report_scoped_type_escape(
                    root,
                    &param,
                    &value,
                    ScopedTypeEscapeKind::Inferred,
                );
            }
        }
        debug_assert!(
            self.journals.anchorless_escapes.is_empty(),
            "every refused escape is reported: at its block's tail when the \
             binding closes, and at the body root for one refused after that"
        );
        self.taint_classes_owned_by_mismatches();
        self.taint_classes_owned_by_value_reports();
        let mut unresolved_infer_diagnostics = self.take_unsolved_hole_diagnostics();
        unresolved_infer_diagnostics.extend(self.take_unresolved_infer_diagnostics());
        unresolved_infer_diagnostics.extend(self.take_writeback_backstop_diagnostics());
        let owner_clause = self.throws_channels[0].clause.clone();
        let throws = match owner_clause {
            ThrowsClause::Closed(declared) => declared,
            ThrowsClause::Inferred | ThrowsClause::Open { .. } => {
                let declared = match owner_clause {
                    ThrowsClause::Open { named } => Some(named),
                    ThrowsClause::Inferred | ThrowsClause::Closed(_) => None,
                };
                let contributions = self.throws_channels[0].contributions.clone();
                let contributions = self.drop_escaping_effects(contributions, declared.as_ref());
                let mut resolved: Vec<Ty> = contributions
                    .iter()
                    .map(|(_, ty)| self.finalize_ty(ty).into_ty())
                    .collect();
                self.result.unknown_throws_param =
                    self.sole_unknown_throws_param(&contributions, &resolved);
                if let Some(named) = declared {
                    resolved.push(named);
                }
                if resolved.is_empty() {
                    Ty::never()
                } else {
                    self.union_of(&resolved)
                }
            }
        };
        let is_interface_default_method = self.owner_function().is_some_and(|function| {
            matches!(
                baml_compiler2_hir::item_data::method_owner(self.db, function),
                Some(baml_compiler2_hir::item_data::MethodOwner::Interface(_))
            )
        });
        if !is_interface_default_method
            && let ThrowsClause::Closed(declared) = self.throws_channels[0].clause.clone()
            && let Some(root) = self.body_root
        {
            self.throws_contracts.push(ThrowsContract {
                declared,
                contributions: std::mem::take(&mut self.throws_channels[0].contributions),
                at: root,
            });
        }
        for contract in std::mem::take(&mut self.throws_contracts) {
            self.judge_throws_contract_coverage(contract);
        }
        let mut result = std::mem::take(&mut self.result);
        result.throws = throws;
        for ty in result
            .type_of_expr
            .values_mut()
            .chain(result.type_of_pat.values_mut())
            .chain(result.present_types.values_mut())
        {
            *ty = self.finalize_ty(ty).into_ty();
        }
        self.decide_deferred_conditions(&mut result);
        for (expr, expected, actual) in std::mem::take(&mut self.journals.provisional_checks) {
            let expected = self.finalize_ty(&expected).into_ty();
            let actual = self.finalize_ty(&actual).into_ty();
            if expected.has_error() || actual.has_error() || self.cached_subtype(&actual, &expected)
            {
                continue;
            }
            result
                .type_mismatches
                .entry(expr)
                .or_insert((expected, actual));
        }
        for (expected, actual) in result.type_mismatches.values_mut() {
            *expected = self.finalize_ty(expected).into_ty();
            *actual = self.finalize_ty(actual).into_ty();
        }
        {
            use crate::diagnostics::{
                DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError,
            };
            let mut diags: Vec<TirDiagnostic<'db>> = Vec::new();
            for (location, error) in unresolved_infer_diagnostics {
                diags.push(TirDiagnostic {
                    error,
                    severity: DiagnosticSeverity::Error,
                    primary: location,
                    related: Vec::new(),
                });
            }
            let not_implemented_at: rustc_hash::FxHashSet<(ExprId, baml_type::DeclName)> = self
                .journals
                .pending_diags
                .iter()
                .filter_map(|pending| match pending {
                    PendingDiag::DoesNotImplement {
                        expr, interface, ..
                    } => match interface.kind() {
                        InferTy::Interface(name, ..) => Some((*expr, name.clone())),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            for (&expr, (expected, actual)) in &result.type_mismatches {
                if !self.direct_mismatch_holds(expected, actual) {
                    continue;
                }
                if let InferTy::Interface(name, ..) = expected.kind()
                    && not_implemented_at.contains(&(expr, name.clone()))
                {
                    continue;
                }
                if let Some(&(tail, context)) = self.unit_positions.get(&expr)
                    && self.cached_equivalent(expected, &Ty::null())
                {
                    diags.push(TirDiagnostic {
                        error: TirTypeError::UnitExpected {
                            context,
                            found: self.materialize_ty(actual),
                        },
                        severity: crate::diagnostics::DiagnosticSeverity::Error,
                        primary: DiagnosticLocation::Expr(tail),
                        related: Vec::new(),
                    });
                    continue;
                }
                if let Some(&container) = self.spread_sites.get(&expr) {
                    diags.push(TirDiagnostic {
                        error: TirTypeError::SpreadTypeMismatch {
                            container,
                            expected: self.materialize_ty(expected),
                            got: self.materialize_ty(actual),
                        },
                        severity: crate::diagnostics::DiagnosticSeverity::Error,
                        primary: DiagnosticLocation::Expr(expr),
                        related: Vec::new(),
                    });
                    continue;
                }
                let error = match expected.kind() {
                    InferTy::Interface(qtn, _, _)
                        if self.lang().is(baml_base::LangPackage::Baml, qtn.root())
                            && qtn.namespace().len() == 1
                            && qtn.namespace()[0].as_str() == "iter"
                            && qtn.name().as_str() == "Iterable" =>
                    {
                        TirTypeError::NotIterable {
                            ty: self.materialize_ty(actual),
                        }
                    }
                    InferTy::Interface(..) => {
                        match self.first_failing_blanket_bound(actual, expected) {
                            Some(bound) => TirTypeError::BlanketBoundNotSatisfied {
                                value_type: self.materialize_ty(actual),
                                bound,
                            },
                            None => TirTypeError::TypeMismatch {
                                expected: self.materialize_ty(expected),
                                got: self.materialize_ty(actual),
                            },
                        }
                    }
                    _ => TirTypeError::TypeMismatch {
                        expected: self.materialize_ty(expected),
                        got: self.materialize_ty(actual),
                    },
                };
                diags.push(TirDiagnostic {
                    error,
                    severity: DiagnosticSeverity::Error,
                    primary: DiagnosticLocation::Expr(expr),
                    related: Vec::new(),
                });
            }
            let mut reported_units: Vec<DiagnosticLocation> = Vec::new();
            for pending in std::mem::take(&mut self.journals.pending_diags) {
                let mut unreachable_is_warning = false;
                let mut related = Vec::new();
                let (error, expr) = match pending {
                    PendingDiag::NonExhaustiveMatch {
                        expr,
                        scrutinee,
                        missing,
                    } => (
                        TirTypeError::NonExhaustiveMatch {
                            scrutinee_type: self.plain_finalized(&scrutinee),
                            missing_cases: missing,
                        },
                        expr,
                    ),
                    PendingDiag::NonExhaustiveCatchAll {
                        expr,
                        keyword,
                        caught,
                        missing,
                    } => (
                        TirTypeError::NonExhaustiveCatchAll {
                            keyword,
                            caught_type: caught,
                            missing_cases: missing,
                        },
                        expr,
                    ),
                    PendingDiag::UnreachableArm { expr, warning } => {
                        unreachable_is_warning = warning;
                        (TirTypeError::UnreachableArm, expr)
                    }
                    PendingDiag::MissingNamedArg { expr, name } => {
                        (TirTypeError::MissingRequiredArgument { name }, expr)
                    }
                    PendingDiag::PositionalDefaultedArg { expr, name } => (
                        TirTypeError::DefaultedParamPassedPositionally { name },
                        expr,
                    ),
                    PendingDiag::UnresolvedCtor {
                        expr,
                        name,
                        suggestions,
                    } => (
                        crate::diagnostics::removed_reflect_spelling(&name)
                            .unwrap_or(TirTypeError::UnresolvedType { name, suggestions }),
                        expr,
                    ),
                    PendingDiag::ConstructedTypeParameter { expr, name } => {
                        (TirTypeError::ConstructedTypeParameter { name }, expr)
                    }
                    PendingDiag::AliasNotConstructible {
                        expr,
                        name,
                        denotes,
                    } => (TirTypeError::CannotConstructAlias { name, denotes }, expr),
                    PendingDiag::AliasTakesNoTypeArgs { expr, name, got } => (
                        TirTypeError::WrongNumberOfTypeArgs {
                            type_name: name,
                            expected: 0,
                            got,
                        },
                        expr,
                    ),
                    PendingDiag::FunctionFieldNeedsParens { expr } => {
                        (TirTypeError::FunctionFieldNeedsParens, expr)
                    }
                    PendingDiag::ExplicitCleanupCall { expr } => {
                        (TirTypeError::ExplicitCleanupCall, expr)
                    }
                    PendingDiag::TupleElementAssign { expr } => {
                        (TirTypeError::TupleElementNotAssignable, expr)
                    }
                    PendingDiag::TupleIndexOutOfRange {
                        expr,
                        index,
                        tuple,
                        variant,
                    } => (
                        TirTypeError::TupleIndexOutOfRange {
                            index,
                            tuple: self.plain_finalized(&tuple),
                            variant: variant.map(|variant| self.plain_finalized(&variant)),
                        },
                        expr,
                    ),
                    PendingDiag::PositionalAfterNamed { expr } => {
                        (TirTypeError::PositionalArgumentAfterNamed, expr)
                    }
                    PendingDiag::DuplicateNamedArg { expr, name } => {
                        (TirTypeError::DuplicateNamedArgument { name }, expr)
                    }
                    PendingDiag::UnresolvedName {
                        expr,
                        name,
                        suggestions,
                    } => (
                        crate::diagnostics::removed_reflect_spelling(&name)
                            .unwrap_or(TirTypeError::UnresolvedName { name, suggestions }),
                        expr,
                    ),
                    PendingDiag::ItemShadowsPackage { expr, name } => {
                        (TirTypeError::ItemShadowsPackage { name }, expr)
                    }
                    PendingDiag::UnresolvedMember { expr, base, member } => (
                        TirTypeError::UnresolvedMember {
                            base_type: self.plain_finalized(&base),
                            member,
                        },
                        expr,
                    ),
                    PendingDiag::ReceiverTypeMustBeKnown { expr, member } => {
                        (TirTypeError::ReceiverTypeMustBeKnown { member }, expr)
                    }
                    PendingDiag::AnnotWf { type_ref, error } => {
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::BodyTypeRef(type_ref),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::TaggedTagInvalid {
                        at,
                        name,
                        func,
                        kind,
                    } => {
                        let (error, note) = match kind {
                            TaggedTagIssue::NotAFunction => {
                                (TirTypeError::TaggedTagNotAFunction { name }, None)
                            }
                            TaggedTagIssue::NotMarked => (
                                TirTypeError::TaggedTagNotMarked { name },
                                Some(
                                    "add a `//baml:tagged_string` marker comment above this function",
                                ),
                            ),
                            TaggedTagIssue::BadBodyParam => (
                                TirTypeError::TaggedTagBadBodyParam { name },
                                Some(
                                    "the first parameter must be `body: (...) -> baml.TaggedString`",
                                ),
                            ),
                        };
                        let related = match (func, note) {
                            (Some(func), Some(note)) => vec![crate::diagnostics::RelatedNote::new(
                                crate::diagnostics::RelatedLocation::Item(
                                    baml_compiler2_hir::contributions::Definition::Function(func),
                                ),
                                note,
                            )],
                            _ => Vec::new(),
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related,
                        });
                        continue;
                    }
                    PendingDiag::ExprPositionHole { expr } => (TirTypeError::CannotInferType, expr),
                    PendingDiag::AmbiguousMember {
                        expr,
                        base,
                        member,
                        sources,
                        is_field,
                    } => {
                        let receiver = baml_type::Name::new(
                            self.plain_finalized(&base).spell(&self.viewpoint()),
                        );
                        let sources: Vec<String> = sources
                            .iter()
                            .map(|iface| self.qualified_interface_display(iface))
                            .collect();
                        let err = if is_field {
                            TirTypeError::AmbiguousInterfaceField {
                                class_name: receiver,
                                field_name: member,
                                sources: sources.iter().map(baml_type::Name::new).collect(),
                            }
                        } else {
                            TirTypeError::AmbiguousInterfaceMethod {
                                class_name: receiver,
                                method_name: member,
                                sources,
                            }
                        };
                        (err, expr)
                    }
                    PendingDiag::FieldRequiresProjection {
                        expr,
                        base,
                        member,
                        interface,
                    } => (
                        TirTypeError::InterfaceFieldRequiresProjection {
                            class_name: baml_type::Name::new(
                                self.plain_finalized(&base).spell(&self.viewpoint()),
                            ),
                            field_name: member,
                            interface_name: baml_type::Name::new(
                                self.qualified_interface_display(&interface),
                            ),
                        },
                        expr,
                    ),
                    PendingDiag::SelfRestrictedMember {
                        expr,
                        interface,
                        member,
                        position,
                    } => (
                        TirTypeError::InvalidSelfCallThroughInterface {
                            interface_name: baml_type::Name::new(
                                self.qualified_interface_display(&interface),
                            ),
                            method_name: member,
                            position,
                        },
                        expr,
                    ),
                    PendingDiag::UnionNoCommonInterface { expr, base, member } => (
                        TirTypeError::UnionMemberNoCommonInterface {
                            union: self.plain_finalized(&base),
                            member,
                        },
                        expr,
                    ),
                    PendingDiag::UnionAssociatedTypeConflict {
                        expr,
                        base,
                        member,
                        is_method,
                        types,
                    } => (
                        TirTypeError::UnionMemberAssociatedTypeConflict {
                            union: self.plain_finalized(&base),
                            member,
                            is_method,
                            types: types.iter().map(|ty| self.plain_finalized(ty)).collect(),
                        },
                        expr,
                    ),
                    PendingDiag::BoundedArgNotConcrete {
                        expr,
                        arg,
                        bound,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        (
                            TirTypeError::BoundedTypeArgNotConcrete {
                                arg: self.plain_finalized(&arg),
                                bound: Box::new([self.materialize_interface(&bound)]),
                            },
                            expr,
                        )
                    }
                    PendingDiag::InterfaceFieldInConstruction {
                        object,
                        name,
                        class_field,
                    } => (
                        TirTypeError::InterfaceFieldRequiresQualifiedConstruction {
                            field_name: name,
                            qualified_name: class_field,
                        },
                        object,
                    ),
                    PendingDiag::QualifierNotInterface { expr, target } => (
                        TirTypeError::InvalidInterfaceUpcastTarget {
                            target: self.plain_finalized(&target),
                        },
                        expr,
                    ),
                    PendingDiag::DoesNotImplement {
                        expr,
                        value,
                        interface,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        let interface = self.with_unsolved_pins_elided(&interface);
                        let value = self.finalize_ty(&value);
                        let interface = self.finalize_ty(&interface);
                        let iterable =
                            self.lang_decl(baml_base::LangPackage::Baml, &["iter"], "Iterable");
                        let error = if let InferTy::Interface(name, ..) = interface.kind()
                            && iterable.as_ref() == Some(name)
                        {
                            TirTypeError::NotIterable {
                                ty: value.to_plain(),
                            }
                        } else {
                            match self.first_failing_blanket_bound(value.as_ty(), interface.as_ty())
                            {
                                Some(bound) => TirTypeError::BlanketBoundNotSatisfied {
                                    value_type: value.to_plain(),
                                    bound,
                                },
                                None => TirTypeError::TypeDoesNotImplementInterface {
                                    value_type: value.to_plain(),
                                    interface: interface.to_plain(),
                                },
                            }
                        };
                        (error, expr)
                    }
                    PendingDiag::AmbiguousImplementation {
                        expr,
                        value,
                        interface,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        let interface = self.with_unsolved_pins_elided(&interface);
                        (
                            TirTypeError::AmbiguousImplementation {
                                value_type: self.plain_finalized(&value),
                                interface: self.plain_finalized(&interface),
                            },
                            expr,
                        )
                    }
                    PendingDiag::WrongTypeArgArity {
                        expr,
                        callee,
                        expected,
                        got,
                    } => (
                        TirTypeError::WrongTypeArgArity {
                            callee_name: callee,
                            expected,
                            got,
                        },
                        expr,
                    ),
                    PendingDiag::GenericFunctionValueNotSpecialized {
                        expr,
                        name,
                        reference,
                        inference_evidence,
                        specialization_args,
                        unconditional,
                        had_expected_type,
                        generic_params,
                        binding_name,
                        function_shape,
                        annotation_ty,
                        specialization_example_is_safe,
                        specialization_syntax_available,
                    } => {
                        let has_unresolved_user_arg = inference_evidence
                            .iter()
                            .any(|arg| self.finalize_ty(arg).has_error());
                        if !unconditional && !has_unresolved_user_arg {
                            continue;
                        }
                        let specialization_example =
                            if specialization_example_is_safe && specialization_syntax_available {
                                let mut args = Vec::with_capacity(generic_params.len());
                                if let Some(specialization_args) = specialization_args {
                                    for arg in &specialization_args {
                                        let finalized = self.finalize_ty(arg);
                                        args.push(
                                            rendered_plain(&diagnostic_example_ty(&finalized))
                                                .spell(&self.viewpoint()),
                                        );
                                    }
                                } else {
                                    args.resize(generic_params.len(), "int".to_string());
                                }
                                Some(args.join(", "))
                            } else {
                                None
                            };
                        let annotation_example = annotation_ty.and_then(|ty| {
                            let finalized = self.finalize_ty(&ty);
                            self.viewpoint()
                                .source_text(&rendered_plain(&diagnostic_example_ty(&finalized)))
                                .ok()
                        });
                        (
                            TirTypeError::GenericFunctionValueNotSpecialized {
                                name,
                                reference,
                                had_expected_type,
                                generic_params,
                                binding_name,
                                function_shape,
                                annotation_example,
                                specialization_example,
                                specialization_syntax_available,
                            },
                            expr,
                        )
                    }
                    PendingDiag::ComputedGenericArgumentRequiresLetType { expr, name } => (
                        TirTypeError::ComputedGenericArgumentRequiresLetType { name },
                        expr,
                    ),
                    PendingDiag::LetTypePendingOperand { expr } => {
                        (TirTypeError::LetTypePendingOperand, expr)
                    }
                    PendingDiag::MountedPackageCallUnsupported { expr, path } => {
                        (TirTypeError::MountedPackageCallUnsupported { path }, expr)
                    }
                    PendingDiag::InvalidAssignmentTarget { expr, path } => {
                        (TirTypeError::InvalidAssignmentTarget { path }, expr)
                    }
                    PendingDiag::InvalidRegexPattern {
                        expr,
                        kind,
                        message,
                        offset,
                    } => (
                        TirTypeError::InvalidRegexPattern {
                            kind,
                            message,
                            offset,
                        },
                        expr,
                    ),
                    PendingDiag::ScopedTypeEscapesBlock {
                        at,
                        name,
                        value,
                        kind,
                    } => {
                        let value = self.plain_finalized(&value);
                        let kind = match kind {
                            ScopedTypeEscapeKind::Thrown { .. } => ScopedTypeEscapeKind::Thrown {
                                relaxation: Some(nearest_scoped_relaxation(
                                    &value,
                                    RelaxationVariance::Covariant,
                                )),
                            },
                            other => other,
                        };
                        (
                            TirTypeError::ScopedTypeEscapesBlock { name, value, kind },
                            at,
                        )
                    }
                    PendingDiag::CannotConstructReflectionKind { expr, class_name } => (
                        TirTypeError::CannotConstructReflectionKind { class_name },
                        expr,
                    ),
                    PendingDiag::CannotConstructOpaqueClass { expr, class_name } => (
                        TirTypeError::CannotConstructOpaqueClass { class_name },
                        expr,
                    ),
                    PendingDiag::CannotConstructBuiltinCompanion {
                        expr,
                        class_name,
                        companion,
                    } => (
                        TirTypeError::CannotConstructBuiltinCompanion {
                            class_name,
                            companion,
                        },
                        expr,
                    ),
                    PendingDiag::NotCallable { expr, ty } => (
                        TirTypeError::NotCallable {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::InvalidSpreadOperand {
                        expr,
                        ty,
                        container,
                    } => {
                        let ty = self.plain_finalized(&ty);
                        if baml_type::contains_error(&ty) {
                            continue;
                        }
                        (TirTypeError::InvalidSpreadOperand { ty, container }, expr)
                    }
                    PendingDiag::ArgCountMismatch {
                        expr,
                        expected,
                        got,
                    } => (TirTypeError::ArgumentCountMismatch { expected, got }, expr),
                    PendingDiag::UnknownNamedArg { expr, name } => {
                        (TirTypeError::UnknownNamedArgument { name }, expr)
                    }
                    PendingDiag::TraceUnsupportedCall { expr } => {
                        (TirTypeError::TraceUnsupportedCall, expr)
                    }
                    PendingDiag::OperatorNotApplicable {
                        expr,
                        interface,
                        lhs,
                        rhs,
                    } => {
                        use baml_compiler2_ast::{BinaryOp, UnaryOp};
                        let lhs = self.plain_finalized(&lhs);
                        let rhs = rhs.map(|ty| self.plain_finalized(&ty));
                        let error = match (interface, rhs) {
                            ("Index", _) => TirTypeError::NotIndexable { ty: lhs },
                            ("Negate", _) => TirTypeError::InvalidUnaryOp {
                                op: UnaryOp::Neg,
                                operand: lhs,
                            },
                            (_, Some(rhs)) => {
                                let op = match interface {
                                    "Add" => BinaryOp::Add,
                                    "Subtract" => BinaryOp::Sub,
                                    "Multiply" => BinaryOp::Mul,
                                    "Divide" => BinaryOp::Div,
                                    "Remainder" => BinaryOp::Mod,
                                    "BitAnd" => BinaryOp::BitAnd,
                                    "BitOr" => BinaryOp::BitOr,
                                    "BitXor" => BinaryOp::BitXor,
                                    "ShiftLeft" => BinaryOp::Shl,
                                    "ShiftRight" => BinaryOp::Shr,
                                    _ => BinaryOp::Add,
                                };
                                TirTypeError::InvalidBinaryOp { op, lhs, rhs }
                            }
                            (_, None) => TirTypeError::InvalidUnaryOp {
                                op: UnaryOp::Neg,
                                operand: lhs,
                            },
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::InterpolatedMaybeNull { expr, ty } => (
                        TirTypeError::InterpolatedValueMaybeNull {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::InterpolatedRoleMarker { expr, ty } => (
                        TirTypeError::RoleMarkerInUntaggedTemplate {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::BareOutputFormatReference { expr } => {
                        (TirTypeError::OutputFormatNotCalled, expr)
                    }
                    PendingDiag::ConditionAlwaysConst {
                        expr,
                        ty,
                        always_true,
                    } => {
                        let ty = self.plain_finalized(&ty);
                        if let (Some(body), baml_type::Ty::Function { params, .. }) = (body, &ty) {
                            diags.push(Self::uncalled_function_diagnostic(
                                body,
                                expr,
                                params.iter().all(baml_type::FunctionParamTy::is_optional),
                            ));
                            continue;
                        }
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ConditionAlwaysConstant {
                                ty: Some(ty),
                                always_true,
                            },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnnecessaryOptionalChain {
                        expr,
                        expr_text,
                        base_text,
                    } => (
                        TirTypeError::UnnecessaryOptionalChaining {
                            expr: expr_text,
                            base: base_text,
                        },
                        expr,
                    ),

                    PendingDiag::UnknownPatternField {
                        pat,
                        class_name,
                        field_name,
                        declared,
                    } => {
                        let suggestions = crate::diagnostics::similar_name_suggestions(
                            &field_name,
                            declared.iter(),
                        );
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnknownClassPatternField {
                                class_name,
                                field_name,
                                suggestions,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::SelflessInstanceMember {
                        expr,
                        interface_name,
                        member,
                    } => (
                        TirTypeError::SelflessInstanceMember {
                            interface_name,
                            method_name: member,
                        },
                        expr,
                    ),
                    PendingDiag::ItemProjectionSelfSlot {
                        expr,
                        var,
                        interface,
                        member,
                        dispatch,
                        value_position,
                    } => {
                        let slot = self.finalize_ty(&var);
                        if matches!(slot.kind(), InferTy::Never | InferTy::Literal(..)) {
                            diags.push(TirDiagnostic {
                                error: TirTypeError::SelflessMethodNeedsConcreteSelf {
                                    interface_name: baml_type::Name::new(
                                        self.qualified_interface_display(&interface),
                                    ),
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                severity: crate::diagnostics::DiagnosticSeverity::Error,
                                primary: DiagnosticLocation::Expr(expr),
                                related: Vec::new(),
                            });
                            continue;
                        }
                        if !matches!(slot.kind(), InferTy::Interface(..) | InferTy::Union(..)) {
                            continue;
                        }
                        let interface_name =
                            baml_type::Name::new(self.qualified_interface_display(&interface));
                        match dispatch {
                            crate::callable::SelfDispatch::Breaks(position) => (
                                TirTypeError::InvalidSelfCallThroughInterface {
                                    interface_name,
                                    method_name: member,
                                    position,
                                },
                                expr,
                            ),
                            crate::callable::SelfDispatch::NoSelfParam => (
                                TirTypeError::SelflessMethodNeedsConcreteSelf {
                                    interface_name,
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                expr,
                            ),
                            crate::callable::SelfDispatch::OnParam(_) if value_position => (
                                TirTypeError::ErasedSelfMethodValue {
                                    interface_name,
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                expr,
                            ),
                            crate::callable::SelfDispatch::OnParam(_) => continue,
                        }
                    }
                    PendingDiag::ScrutineeTypeMustBeKnown { expr, full_type } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TypeMustBeKnown { full_type },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ListPatternNeverMatches { pat, scrutinee } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ListPatternNeverMatches {
                                scrutinee: self.plain_finalized(&scrutinee),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UninferredPatternTypeParam { pat, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::CannotInferTypeParameter { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UninferredPatternAssociatedType { pat, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::CannotInferAssociatedType { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ExtraneousThrows { at, extra_types } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ExtraneousThrowsDeclaration { extra_types },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ImpreciseUnknownThrows {
                        at,
                        inferred,
                        needs_declaration,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ImpreciseUnknownThrows {
                                inferred,
                                needs_declaration,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ReturnOutsideFunctionBody { at, context } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ReturnOutsideFunctionBody { context },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: at,
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::AssignmentToGlobal { target, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::AssignmentToGlobal { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(target),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::BoundedLetTypeRequiresElse { stmt, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::BoundedLetTypeRequiresElse { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::DeferEscape { at, keyword } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::DeferControlFlowEscape { keyword },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: at,
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::LoopControlOutsideLoop {
                        stmt,
                        keyword,
                        barrier,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::LoopControlOutsideLoop { keyword, barrier },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::LoopControlInLoopHeader {
                        stmt,
                        keyword,
                        slot,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::LoopControlInLoopHeader { keyword, slot },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ImplicitUnit { site, demand } => {
                        if reported_units.contains(&site.at) {
                            continue;
                        }
                        let (context, admitted) = match demand {
                            UnitDemand::Expected(expected) => {
                                let unsolved = self.table.resolve_completely(&expected).has_infer();
                                let expected = self.finalize_ty(&expected);
                                let admitted = !unsolved
                                    && (matches!(expected.kind(), InferTy::Error)
                                        || self.cached_equivalent(&expected, &Ty::null()));
                                (expected, admitted)
                            }
                            UnitDemand::Joined(others) => {
                                let others = self.finalize_ty(&others);
                                let admitted = self.cached_subtype(&others, &Ty::null());
                                (others, admitted)
                            }
                        };
                        if admitted {
                            continue;
                        }
                        reported_units.push(site.at.clone());
                        let whole = !context.has_error();
                        let (form, primary) = match site.form {
                            UnitSiteForm::BlockWithoutTail { last_value } => {
                                let discarded = last_value.filter(|(_, value)| {
                                    whole
                                        && result.type_of_expr.get(value).cloned().is_some_and(
                                            |ty| {
                                                let ty = self.finalize_ty(&ty);
                                                !ty.has_error()
                                                    && !matches!(ty.kind(), InferTy::Never)
                                                    && !self.cached_subtype(&ty, &Ty::null())
                                                    && self.cached_subtype(&ty, &context)
                                            },
                                        )
                                });
                                (
                                    ImplicitUnitForm::BlockWithoutTail {
                                        discards_value: discarded.is_some(),
                                    },
                                    discarded.map_or(site.at, |(stmt, _)| {
                                        DiagnosticLocation::Stmt(stmt)
                                    }),
                                )
                            }
                            UnitSiteForm::IfWithoutElse => {
                                (ImplicitUnitForm::IfWithoutElse, site.at)
                            }
                            UnitSiteForm::BareReturn => (ImplicitUnitForm::BareReturn, site.at),
                        };
                        let admits_unit = whole && self.cached_subtype(&Ty::null(), &context);
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ImplicitUnit {
                                form,
                                expected: context.to_plain(),
                                admits_unit,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary,
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnresolvedShorthand {
                        expr,
                        name,
                        suggestions,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnresolvedPropertyShorthand { name, suggestions },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ComparisonAlwaysDisjoint { at, op, lhs, rhs } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ComparisonAlwaysDisjoint {
                                op,
                                lhs: self.plain_finalized(&lhs),
                                rhs: self.plain_finalized(&rhs),
                            },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::OrderingDifferentTypes { at, op, lhs, rhs } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrderingDifferentTypes {
                                op,
                                lhs: self.plain_finalized(&lhs),
                                rhs: self.plain_finalized(&rhs),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::OrderingRequiresCompare { at, op, ty } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrderingRequiresCompare {
                                op,
                                ty: self.plain_finalized(&ty),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnknownObjectField {
                        object,
                        value,
                        class_name,
                        declared,
                        name,
                        shorthand,
                    } => {
                        let suggestions =
                            crate::diagnostics::similar_name_suggestions(&name, declared.iter());
                        let error = if shorthand {
                            TirTypeError::UnknownClassPropertyShorthand {
                                class_name,
                                name,
                                suggestions,
                            }
                        } else {
                            TirTypeError::UnknownClassField {
                                class_name,
                                field_name: name,
                                suggestions,
                            }
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::ObjectFieldName(object, value),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::MissingRequiredObjectFields {
                        object,
                        class_name,
                        field_names,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::MissingRequiredClassFields {
                                class_name,
                                field_names,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(object),
                            related: Vec::new(),
                        });
                        continue;
                    }

                    PendingDiag::ThrowsViolation {
                        at,
                        declared,
                        extra,
                    } => {
                        let declared = self.finalize_ty(&declared);
                        let extra = self.finalize_ty(&extra);
                        if declared.has_error()
                            || extra.has_error()
                            || self.cached_subtype(&extra, &declared)
                        {
                            continue;
                        }
                        if let InferTy::TypeVar(param) = extra.kind()
                            && baml_type::is_synthetic_effect_param(param.name())
                            && let Some(callback) = self.callback_param_for_effect(param)
                        {
                            diags.push(TirDiagnostic {
                                error: TirTypeError::CallbackThrowsContractViolation {
                                    callback_name: callback,
                                    declared: declared.to_plain(),
                                    concrete_throws: None,
                                },
                                severity: crate::diagnostics::DiagnosticSeverity::Error,
                                primary: DiagnosticLocation::Expr(at),
                                related: Vec::new(),
                            });
                            continue;
                        }
                        let Some(extra_union) = throws_clause_union(
                            crate::throw_facts::flatten_declared_ty_to_facts(&extra.to_plain()),
                        ) else {
                            continue;
                        };
                        let declared_plain = declared.to_plain();
                        let unknown_help = match &extra_union {
                            baml_type::Ty::Unknown => true,
                            baml_type::Ty::Union(members) => members
                                .iter()
                                .any(|member| matches!(member, baml_type::Ty::Unknown)),
                            _ => false,
                        }
                        .then(|| self.unknown_throws_help(&declared_plain, at));
                        result
                            .type_mismatches
                            .entry(at)
                            .or_insert((declared.into_ty(), extra.clone().into_ty()));
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ThrowsContractViolation {
                                declared: declared_plain,
                                extra: extra_union,
                                unknown_help,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::PatternScrutMismatch {
                        pat,
                        expected,
                        found,
                    } => {
                        let expected = self.plain_finalized(&expected);
                        let got = self.plain_finalized(&found);
                        if expected == got {
                            continue;
                        }
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TypeMismatch { expected, got },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::TupleTypeTestNeverMatches {
                        pat,
                        scrutinee,
                        tested,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TupleTypeTestNeverMatches {
                                scrutinee: self.plain_finalized(&scrutinee),
                                tested: self.plain_finalized(&tested),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnresolvedPatternName {
                        pat,
                        name,
                        suggestions,
                    } => {
                        diags.push(TirDiagnostic {
                            error: crate::diagnostics::removed_reflect_spelling(&name)
                                .unwrap_or(TirTypeError::UnresolvedType { name, suggestions }),
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::RestNotBinding { pat } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::RestSubPatternNotBinding,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::OrBindingConflict {
                        pat,
                        name,
                        first,
                        other,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrPatternBindingTypeMismatch {
                                name,
                                first_type: self.plain_finalized(&first),
                                other_type: self.plain_finalized(&other),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::GenericDestructureNoArgs { pat, class_name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::GenericClassDestructureRequiresTypeArgs {
                                class_name,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::BodyAnnot { type_ref, kind } => {
                        diags.push(TirDiagnostic {
                            error: crate::lower::lowering_diag_error(&kind),
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::BodyTypeRef(type_ref),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::RefutableLet { pat, context } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::RefutablePatternInLet { context },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::LetElseMustDiverge { expr, got } => (
                        TirTypeError::LetElseMustDiverge {
                            got: self.plain_finalized(&got),
                        },
                        expr,
                    ),
                };
                let severity =
                    if matches!(error, TirTypeError::UnreachableArm) && unreachable_is_warning {
                        DiagnosticSeverity::Warning
                    } else {
                        DiagnosticSeverity::Error
                    };
                let primary = if matches!(error, TirTypeError::TupleIndexOutOfRange { .. }) {
                    DiagnosticLocation::ExprMember(expr)
                } else {
                    DiagnosticLocation::Expr(expr)
                };
                diags.push(TirDiagnostic {
                    error,
                    severity,
                    primary,
                    related,
                });
            }
            if let Some(body) = body {
                reachability::add_diagnostics(body, &result, &self.loop_verdicts, &mut diags);
            }
            let mut explicit_cleanup_exprs: rustc_hash::FxHashSet<ExprId> =
                rustc_hash::FxHashSet::default();
            for (&expr, resolution) in &result.member_resolutions {
                if is_cleanup_method_resolution(self.db, resolution) {
                    explicit_cleanup_exprs.insert(expr);
                }
            }
            for (&expr, path) in &result.path_resolutions {
                if path.segments.iter().any(|segment| {
                    segment
                        .resolution
                        .as_ref()
                        .is_some_and(|res| is_cleanup_method_resolution(self.db, res))
                }) {
                    explicit_cleanup_exprs.insert(expr);
                }
            }
            for expr in explicit_cleanup_exprs {
                diags.push(TirDiagnostic {
                    error: TirTypeError::ExplicitCleanupCall,
                    severity: DiagnosticSeverity::Error,
                    primary: DiagnosticLocation::Expr(expr),
                    related: Vec::new(),
                });
            }
            diags.sort_by_key(|d| match d.primary {
                DiagnosticLocation::Expr(id)
                | DiagnosticLocation::ExprMember(id)
                | DiagnosticLocation::ExprSegment(id, _)
                | DiagnosticLocation::LambdaParameter(id, _)
                | DiagnosticLocation::ObjectFieldName(_, id) => (0u8, u32::from(id.into_raw())),
                DiagnosticLocation::Stmt(id) => (1, u32::from(id.into_raw())),
                DiagnosticLocation::TypeAnnot(id) => (2, u32::from(id.into_raw())),
                DiagnosticLocation::Pat(id) => (4, u32::from(id.into_raw())),
                DiagnosticLocation::BodyTypeRef(id) => {
                    (5, u32::from(self.type_refs.raw_id(id).into_raw()))
                }
                DiagnosticLocation::Span(range) => (3, u32::from(range.start())),
            });
            diags.dedup();
            result.diagnostics = diags;
        }
        for resolution in result.member_resolutions.values_mut() {
            finalize_member_resolution(&mut self, resolution);
        }
        for path in result.path_resolutions.values_mut() {
            for segment in &mut path.segments {
                segment.ty = self.finalize_ty(&segment.ty).into_ty();
                if let Some(resolution) = &mut segment.resolution {
                    finalize_member_resolution(&mut self, resolution);
                }
            }
        }
        for plan in result.call_plans.values_mut() {
            for ty in &mut plan.type_args {
                *ty = self.finalize_ty(ty).into_ty();
            }
            for CallTypeArgPlan { ty, emission_ty } in &mut plan.slots {
                *ty = self.finalize_ty(ty).into_ty();
                *emission_ty = self.finalize_emission_ty(emission_ty).into_ty();
            }
        }
        for adjustments in result.expr_adjustments.values_mut() {
            for adjustment in adjustments.iter_mut() {
                adjustment.target = self.finalize_ty(&adjustment.target).into_ty();
            }
        }
        self.materialize_result(result)
    }

    fn required_for_notes(
        &mut self,
        at: ExprId,
        required_for: &[obligations::RequiredFor],
    ) -> Vec<crate::diagnostics::RelatedNote<'db>> {
        let vp = self.viewpoint();
        let mut notes: Vec<crate::diagnostics::RelatedNote<'db>> = Vec::new();
        for goal in required_for.iter().rev() {
            let interface = self.with_unsolved_pins_elided(&goal.interface.existential());
            let message = format!(
                "required for `{}` to implement `{}`",
                self.plain_finalized(&goal.subject).render_with(&vp),
                self.plain_finalized(&interface).render_with(&vp),
            );
            if notes.iter().all(|note| note.message != message) {
                notes.push(crate::diagnostics::RelatedNote::new(
                    crate::diagnostics::RelatedLocation::Expr(at),
                    message,
                ));
            }
        }
        notes
    }

    fn with_unsolved_pins_elided(&mut self, interface: &Ty) -> Ty {
        let resolved = self.table.resolve_completely(interface);
        let InferTy::Interface(name, args, pins) = resolved.kind() else {
            return resolved;
        };
        let pins: Box<[_]> = pins
            .iter()
            .filter(|(_, pin)| !pin.has_infer() && !pin.has_error())
            .cloned()
            .collect();
        Ty::intern(InferTy::Interface(name.clone(), args.clone(), pins))
    }

    fn plain_finalized(&mut self, ty: &Ty) -> baml_type::Ty {
        self.finalize_ty(ty).to_plain()
    }

    fn finalize_ty(&mut self, ty: &Ty) -> ClosedTy {
        let resolved = self.table.resolve_completely(ty);
        let erased = erase_infer(&resolved);
        if erased.has_error() {
            return self.canonicalize_unions(&erased);
        }
        let reduced = self.reduce_projections(&erased, PROJECTION_FINALIZE_FUEL);
        self.canonicalize_unions(&reduced)
    }

    fn finalize_emission_ty(&mut self, ty: &Ty) -> ClosedTy {
        let resolved = self.table.resolve_completely(ty);
        let erased = erase_infer(&resolved);
        self.reduce_projections(&erased, PROJECTION_FINALIZE_FUEL)
    }

    fn deduped_unions(&mut self, ty: &Ty) -> Ty {
        let mut memo = FxHashMap::default();
        self.deduped_unions_memo(ty, &mut memo)
    }

    fn deduped_unions_memo(&mut self, ty: &Ty, memo: &mut FxHashMap<Ty, Ty>) -> Ty {
        if let Some(cached) = memo.get(ty) {
            return cached.clone();
        }
        let resolved = self.table.resolve_completely(ty);
        let deduped = if resolved.has_union() {
            let rebuilt = Ty::intern(
                resolved
                    .kind()
                    .map_children(|child| self.deduped_unions_memo(child, memo)),
            );
            match rebuilt.kind() {
                InferTy::Union(members) => syntactic_union(members),
                _ => rebuilt,
            }
        } else {
            resolved
        };
        memo.insert(ty.clone(), deduped.clone());
        deduped
    }

    fn reduce_projections(&self, ty: &ClosedTy, fuel: u32) -> ClosedTy {
        if fuel == 0 || !ty.has_projection() {
            return ty.clone();
        }
        let rebuilt = ty.map_children(|child| self.reduce_projections(child, fuel));
        if let InferTy::AssociatedTypeProjection { .. } = rebuilt.kind()
            && let baml_type::Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } = rebuilt.to_plain()
            && let baml_type::normalize::ProjectionStep::Reduced(step) =
                baml_type::normalize::TypeContext::project(
                    &self.facts,
                    &base,
                    &interface,
                    &member,
                    fuel,
                )
        {
            return self.reduce_projections(&ClosedTy::from_plain(&step), fuel - 1);
        }
        rebuilt
    }

    fn iteration_item(&mut self, collection: &Ty, at: ExprId) -> Ty {
        let Some(iterable_decl) =
            self.lang_decl(baml_base::LangPackage::Baml, &["iter"], "Iterable")
        else {
            return Ty::error();
        };
        let iterable =
            baml_type::interned::InferInterface::new(iterable_decl, Box::new([]), Box::new([]));
        self.register_obligation(obligations::Obligation::implements(
            collection.clone(),
            iterable.clone(),
            at,
            obligations::GoalPurpose::Coercion,
        ));
        let existential = iterable.existential();
        let error = Ty::intern(InferTy::AssociatedTypeProjection {
            base: collection.clone(),
            interface: iterable.clone(),
            member: baml_type::Name::new("Error"),
        });
        let projection = Ty::intern(InferTy::AssociatedTypeProjection {
            base: collection.clone(),
            interface: iterable.clone(),
            member: baml_type::Name::new("Item"),
        });
        let reduced = self.structurally_resolve(&projection);
        if reduced.has_projection() && !reduced.has_infer() {
            let collection = self.table.resolve_completely(collection);
            if let Ok(collection) = ClosedTy::try_from(&collection) {
                let canonical = self.canonicalize_unions(&collection);
                if !self.cached_subtype(&canonical, &existential) {
                    return Ty::error();
                }
            }
        }
        let members = self.iterated_members(collection);
        if members.len() > 1 {
            for member in members {
                let error = Ty::intern(InferTy::AssociatedTypeProjection {
                    base: member,
                    interface: iterable.clone(),
                    member: baml_type::Name::new("Error"),
                });
                let error = self.structurally_resolve(&error);
                self.record_throw(at, &error);
            }
        } else {
            let error = self.structurally_resolve(&error);
            self.record_throw(at, &error);
        }
        reduced
    }

    fn iterated_members(&mut self, collection: &Ty) -> Vec<Ty> {
        let resolved = self.table.resolve_completely(collection);
        let expanded = self.expand_alias_ty(&resolved);
        match expanded.kind() {
            InferTy::Union(members) => members
                .iter()
                .flat_map(|member| self.iterated_members(member))
                .collect(),
            _ => vec![resolved],
        }
    }

    fn canonicalize_unions(&self, ty: &ClosedTy) -> ClosedTy {
        match ty.kind() {
            InferTy::Union(..) => {
                let mut members: Vec<ClosedTy> = Vec::new();
                ty.for_each_child(|member| members.push(self.canonicalize_unions(member)));
                if members.iter().any(|member| member.has_error()) {
                    let raw: Vec<Ty> = members
                        .iter()
                        .map(|member| member.as_ty().clone())
                        .collect();
                    return ClosedTy::try_from(syntactic_union(&raw)).unwrap_or_else(|_| {
                        unreachable!("a syntactic union of closed members is closed")
                    });
                }
                let joined = canonical_union_interned(&members, &self.facts);
                match joined.kind() {
                    InferTy::Union(members) => {
                        let (mut ordered, nulls): (Vec<Ty>, Vec<Ty>) = members
                            .iter()
                            .cloned()
                            .partition(|member| !matches!(member.kind(), InferTy::Null));
                        ordered.extend(nulls);
                        ClosedTy::try_from(Ty::intern(InferTy::Union(ordered.into())))
                            .unwrap_or_else(|_| {
                                unreachable!(
                                    "reordering a closed union's members preserves closedness"
                                )
                            })
                    }
                    _ => joined,
                }
            }
            _ => ty.map_children(|child| self.canonicalize_unions(child)),
        }
    }

    fn resolve_bounded_vars(&mut self, tier: SolveTier) -> bool {
        let mut any = false;
        loop {
            let mut progressed = false;
            for (var, bounds) in self.table.unsolved_bounded_vars() {
                if self.try_solve_bounded_var_tiered(var, &bounds, tier) {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
            any = true;
        }
        any
    }

    fn try_solve_bounded_var_tiered(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
        tier: SolveTier,
    ) -> bool {
        if tier == SolveTier::Ground {
            let fully_ground = bounds
                .lowers
                .iter()
                .chain(bounds.uppers.iter())
                .all(|bound| !self.table.resolve_completely(&bound.ty).has_infer());
            if !fully_ground {
                return false;
            }
        }
        self.try_solve_bounded_var(var, bounds)
    }

    fn try_solve_bounded_var(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
    ) -> bool {
        if self.table.is_solved(var) {
            return false;
        }
        let (lower_bounds, deferred_lowers): (Vec<unify::Bound>, Vec<unify::Bound>) = bounds
            .lowers
            .iter()
            .map(|bound| unify::Bound {
                ty: self.table.resolve_completely(&bound.ty),
                anchor: bound.anchor,
            })
            .partition(|bound| !bound.ty.has_infer());
        let (upper_bounds, deferred_uppers): (Vec<unify::Bound>, Vec<unify::Bound>) = bounds
            .uppers
            .iter()
            .map(|bound| unify::Bound {
                ty: self.table.resolve_completely(&bound.ty),
                anchor: bound.anchor,
            })
            .filter(|bound| !matches!(bound.ty.kind(), InferTy::Unknown))
            .partition(|bound| !bound.ty.has_infer());
        let lowers: Vec<Ty> = lower_bounds.iter().map(|bound| bound.ty.clone()).collect();
        let uppers: Vec<Ty> = upper_bounds.iter().map(|bound| bound.ty.clone()).collect();
        if lowers.is_empty() && uppers.is_empty() {
            if deferred_uppers.is_empty()
                && let Some((first, rest)) = deferred_lowers.split_first()
                && rest.iter().all(|lower| lower.ty == first.ty)
            {
                let alias = first.ty.clone();
                if self.table.unify(&Ty::infer_var(var), &alias).is_ok() {
                    return true;
                }
            }
            return false;
        }
        let var_ty = Ty::infer_var(var);
        for deferred in deferred_lowers {
            self.journals
                .deferred_subs
                .push((deferred.ty, var_ty.clone(), deferred.anchor));
        }
        for deferred in deferred_uppers {
            self.journals
                .deferred_subs
                .push((var_ty.clone(), deferred.ty, deferred.anchor));
        }
        let solution = if lowers.is_empty() {
            let minimum = uppers.iter().find(|candidate| {
                uppers
                    .iter()
                    .all(|upper| self.cached_subtype(candidate, upper))
            });
            match minimum {
                Some(minimum) => minimum.clone(),
                None => return false,
            }
        } else {
            match self.lowers_join(&lowers, &uppers) {
                Some(maximum)
                    if uppers
                        .iter()
                        .all(|upper| self.cached_subtype(&maximum, upper)) =>
                {
                    maximum
                }
                _ => {
                    if self
                        .table
                        .unsolved_policy(var)
                        .is_some_and(unify::VarPolicy::first_demand_commits)
                    {
                        lowers
                            .first()
                            .map(|lower| self.widen_fresh(lower))
                            .unwrap_or_else(Ty::error)
                    } else {
                        return false;
                    }
                }
            }
        };
        if let Some(param) = self.table.escaping_scoped_param(var, &solution) {
            let offending = lower_bounds
                .iter()
                .chain(upper_bounds.iter())
                .find(|bound| self.table.escaping_scoped_param(var, &bound.ty).is_some())
                .cloned();
            match offending {
                Some(unify::Bound {
                    ty,
                    anchor: Some(at),
                }) => {
                    self.report_scoped_type_escape(at, &param, &ty, ScopedTypeEscapeKind::Inferred);
                }
                Some(unify::Bound { ty, anchor: None }) => {
                    self.journals.anchorless_escapes.push((param, ty));
                }
                None => self.journals.anchorless_escapes.push((param, solution)),
            }
            self.refuse_with_error_fill(var);
            return true;
        }
        self.table.solve(var, solution);
        true
    }

    fn report_contradictory_bounds(&mut self) {
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            if self.table.unsolved_policy(var) != Some(unify::VarPolicy::Value) {
                continue;
            }
            let ground = |table: &mut unify::InferenceTable, bounds: &[unify::Bound]| {
                bounds
                    .iter()
                    .map(|bound| unify::Bound {
                        ty: table.resolve_completely(&bound.ty),
                        anchor: bound.anchor,
                    })
                    .filter(|bound| !bound.ty.has_infer())
                    .collect::<Vec<_>>()
            };
            let lower_bounds = ground(&mut self.table, &bounds.lowers);
            let upper_bounds: Vec<unify::Bound> = ground(&mut self.table, &bounds.uppers)
                .into_iter()
                .filter(|bound| !matches!(bound.ty.kind(), InferTy::Unknown))
                .collect();
            if lower_bounds.is_empty()
                || upper_bounds.is_empty()
                || lower_bounds
                    .iter()
                    .chain(&upper_bounds)
                    .any(|bound| bound.ty.has_error())
            {
                continue;
            }
            let lowers: Vec<Ty> = lower_bounds.iter().map(|bound| bound.ty.clone()).collect();
            let uppers: Vec<Ty> = upper_bounds.iter().map(|bound| bound.ty.clone()).collect();
            let Some(join) = self.lowers_join(&lowers, &uppers) else {
                continue;
            };
            let Some(violated) = upper_bounds
                .iter()
                .find(|upper| !self.cached_subtype(&join, &upper.ty))
            else {
                continue;
            };
            let Some(anchor) = violated
                .anchor
                .or_else(|| lower_bounds.iter().find_map(|bound| bound.anchor))
                .or(self.body_root)
            else {
                continue;
            };
            self.diagnosed_infer_vars.insert(var);
            self.result
                .type_mismatches
                .entry(anchor)
                .or_insert((violated.ty.clone(), join));
        }
    }

    fn lowers_join(&mut self, lowers: &[Ty], uppers: &[Ty]) -> Option<Ty> {
        debug_assert!(!lowers.is_empty(), "a join needs a lower bound");
        let widened: Vec<Ty> = lowers.iter().map(|ty| self.widen_fresh(ty)).collect();
        let widening: Vec<bool> = lowers
            .iter()
            .zip(&widened)
            .map(|(lower, wide)| lower != wide)
            .collect();
        let maximum_of = |candidates: &[Ty]| -> Option<Ty> {
            let subsumes_all = |candidate: &&Ty| {
                candidates
                    .iter()
                    .all(|lower| self.cached_subtype(lower, candidate))
            };
            candidates
                .iter()
                .enumerate()
                .filter(|(index, _)| !widening[*index])
                .map(|(_, candidate)| candidate)
                .find(subsumes_all)
                .or_else(|| candidates.iter().find(subsumes_all))
                .cloned()
        };
        if widening.iter().all(|&flag| flag) {
            maximum_of(&widened)
                .filter(|max| uppers.iter().all(|upper| self.cached_subtype(max, upper)))
                .or_else(|| maximum_of(lowers))
        } else {
            maximum_of(lowers).or_else(|| maximum_of(&widened))
        }
    }

    fn structurally_resolve(&mut self, ty: &Ty) -> Ty {
        let mut resolved =
            self.resolve_structure_operand(ty, &mut rustc_hash::FxHashSet::default());
        if resolved.has_infer() && resolved.has_projection() {
            resolved = self.force_occurring_vars(&resolved);
        }
        if resolved.has_union() {
            resolved = self.deduped_unions(&resolved);
            if resolved.has_infer() {
                resolved = self.force_occurring_vars(&resolved);
                resolved = self.deduped_unions(&resolved);
            }
        }
        if resolved.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&resolved)
        {
            let canonical = self.canonicalize_unions(&closed);
            resolved = self
                .reduce_projections(&canonical, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        if matches!(
            resolved.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) | InferTy::Union(..)
        ) {
            if !resolved.has_error()
                && let Ok(closed) = ClosedTy::try_from(&resolved)
            {
                let normalized = self
                    .canonical_cache
                    .normalize(&closed, &self.facts)
                    .into_ty();
                let restore_arm = |ty: &Ty| {
                    self.unique_expected_arm(
                        &resolved,
                        |arm| self.cached_equivalent(arm, ty).then(|| arm.clone()),
                        |a, b| match (a.kind(), b.kind()) {
                            (InferTy::Literal(..), InferTy::Literal(..)) => a == b,
                            (
                                InferTy::Function { params: a, .. },
                                InferTy::Function { params: b, .. },
                            ) => a.iter().map(|p| &p.name).eq(b.iter().map(|p| &p.name)),
                            _ => true,
                        },
                    )
                    .unwrap_or_else(|| ty.clone())
                };
                let normalized = match normalized.kind() {
                    InferTy::Union(members) => {
                        syntactic_union(&members.iter().map(restore_arm).collect::<Vec<_>>())
                    }
                    _ => restore_arm(&normalized),
                };
                return normalized;
            }
            return self.expand_alias_ty(&resolved);
        }
        resolved
    }

    fn force_occurring_vars(&mut self, ty: &Ty) -> Ty {
        let mut resolved = self.table.resolve_completely(ty);
        loop {
            let mut vars = Vec::new();
            collect_infer_vars(&resolved, &mut vars);
            vars.sort_by_key(|var| var.index());
            vars.dedup();
            let mut progressed = false;
            for var in vars {
                let bounds = self.table.var_bounds(var);
                if self.try_solve_bounded_var(var, &bounds) {
                    progressed = true;
                }
            }
            if !progressed && !self.discharge_obligations_once() {
                break;
            }
            resolved = self.table.resolve_completely(&resolved);
            if !resolved.has_infer() {
                break;
            }
        }
        resolved
    }

    fn callback_param_for_effect(
        &mut self,
        effect: &baml_type::ParamTy,
    ) -> Option<baml_type::Name> {
        let function = self.owner_function()?;
        let data = baml_compiler2_hir::item_data::function_data(self.db, function);
        let param_tys = self.param_tys.clone();
        for (index, param_ty) in param_tys.iter().enumerate() {
            let resolved = self.table.resolve_completely(param_ty);
            let Some(callback) = self.callback_root_fn(&resolved) else {
                continue;
            };
            let InferTy::Function { throws, .. } = callback.kind() else {
                unreachable!("callback_root_fn returns a function type")
            };
            if matches!(throws.kind(), InferTy::TypeVar(p) if p == effect) {
                return data.params.get(index).map(|param| param.name.clone());
            }
        }
        None
    }

    fn local_binding_names_at(&self, expr: ExprId) -> Vec<baml_type::Name> {
        let mut names = Vec::new();
        let Some(scope) = self
            .metadata_key(expr)
            .and_then(|key| self.index.expression_scope(key))
        else {
            return names;
        };
        for ancestor in self.index.ancestor_scopes(scope) {
            let bindings = &self.index.scope_bindings[ancestor.index() as usize];
            names.extend(bindings.bindings.iter().map(|b| b.name.clone()));
            names.extend(
                bindings
                    .params
                    .iter()
                    .map(|(name, _)| baml_type::Name::new(name.as_str())),
            );
        }
        names
    }

    fn first_failing_blanket_bound(&self, actual: &Ty, expected: &Ty) -> Option<baml_type::Ty> {
        if actual.has_infer() || expected.has_infer() {
            return None;
        }
        let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
        let pkg = info.root;
        let aliases = self.overlap_alias_map();
        crate::interfaces::first_failing_impl_bound(
            self.db,
            pkg,
            &rendered_plain(actual),
            &rendered_plain(expected),
            aliases,
            |a, b| baml_type::normalize::is_subtype(a, b, &self.facts),
        )
        .map(|(_param, bound, _actual_arg)| bound)
    }

    fn pattern_overlap_verdict(
        &self,
        pat: &baml_type::Ty,
        member: &baml_type::Ty,
    ) -> baml_type::unify::Overlap {
        use baml_type::normalize::TypeContext as _;
        let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
        let aliases = crate::interfaces::normalized_alias_map(self.db, info.root);
        let enum_variants = |qtn: &baml_type::DeclName| self.facts.enum_variants(qtn);
        let implements = |ty: &baml_type::Ty, iface: &baml_type::Interface| {
            self.facts.implements_interface(ty, iface)
        };
        baml_type::pattern_overlap::pattern_overlap(
            pat,
            member,
            &baml_type::pattern_overlap::PatternOverlapEnv {
                vars: self.lower.generic_params(),
                bounds: self.facts.bounds(),
                aliases,
                lang: self.lang(),
                enum_variants: &enum_variants,
                implements: &implements,
            },
        )
    }

    fn overlap_alias_map(&self) -> &std::collections::HashMap<baml_type::DeclName, baml_type::Ty> {
        self.overlap_aliases.get_or_init(|| {
            use baml_compiler2_hir::contributions::Definition;
            use baml_type::normalize::TypeContext as _;
            let mut aliases = std::collections::HashMap::new();
            let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
            let pkg = info.root;
            let mut packages = vec![pkg];
            packages.extend(baml_compiler2_hir::package::package_dependency_closure(
                self.db, pkg,
            ));
            for pkg_id in packages {
                let items = baml_compiler2_hir::package::package_items(self.db, pkg_id);
                for ns in items.namespaces.values() {
                    for (name, def) in &ns.types {
                        let Definition::TypeAlias(loc) = def else {
                            continue;
                        };
                        let def_info = baml_compiler2_hir::file_package::file_package(
                            self.db,
                            loc.file(self.db),
                        );
                        let qtn = baml_type::DeclName::in_root(
                            def_info.root,
                            def_info.namespace_path,
                            name.clone(),
                        );
                        aliases
                            .entry(qtn)
                            .or_insert_with(|| crate::lower::type_alias_value(self.db, *loc));
                    }
                }
            }
            let enum_variants = |qtn: &baml_type::DeclName| self.facts.enum_variants(qtn);
            for body in aliases.values_mut() {
                *body = baml_type::unify::nf(body, &enum_variants);
            }
            aliases
        })
    }

    fn replay_solved_class_bounds(&mut self) -> bool {
        let solved = self.table.take_solved_class_bounds();
        let mut progressed = false;
        for (solution, bounds) in solved {
            for lower in bounds.lowers {
                let saved_anchor = std::mem::replace(&mut self.obligation_anchor, lower.anchor);
                let _ = self.sub(&lower.ty, &solution);
                self.obligation_anchor = saved_anchor;
                progressed = true;
            }
            for upper in bounds.uppers {
                let saved_anchor = std::mem::replace(&mut self.obligation_anchor, upper.anchor);
                let _ = self.sub(&solution, &upper.ty);
                self.obligation_anchor = saved_anchor;
                progressed = true;
            }
        }
        progressed
    }

    fn drain_deferred_subs(&mut self) -> bool {
        let deferred = std::mem::take(&mut self.journals.deferred_subs);
        let mut progressed = false;
        for (actual, expected, anchor) in deferred {
            let actual = self.deduped_unions(&actual);
            let expected = self.deduped_unions(&expected);
            if actual.has_infer() && expected.has_infer() {
                self.journals.deferred_subs.push((actual, expected, anchor));
                continue;
            }
            if !actual.has_infer() && !expected.has_infer() {
                if !self.cached_subtype(&actual, &expected)
                    && let Some(anchor) = anchor
                {
                    self.result
                        .type_mismatches
                        .entry(anchor)
                        .or_insert((expected, actual));
                }
                continue;
            }
            let saved_anchor = std::mem::replace(&mut self.obligation_anchor, anchor);
            let before = self.journals.deferred_subs.len();
            let _ = self.sub(&actual, &expected);
            self.obligation_anchor = saved_anchor;
            let re_deferred = self.journals.deferred_subs[before..]
                .iter()
                .any(|(a, e, _)| *a == actual && *e == expected);
            if !re_deferred {
                progressed = true;
            }
        }
        progressed
    }
}

fn skolemize_infer(ty: &Ty) -> Ty {
    if !ty.has_infer() {
        return ty.clone();
    }
    if let InferTy::InferVar { var } = ty.kind() {
        return Ty::intern(InferTy::TypeVar(baml_type::ParamTy::new(
            (SCOPED_PARAM_BIT - 1) - var.index(),
            baml_type::Name::new(format!("?{}", var.index())),
        )));
    }
    Ty::intern(ty.kind().map_children(skolemize_infer))
}

fn collect_infer_vars(ty: &Ty, out: &mut Vec<baml_type::interned::InferVar>) {
    if !ty.has_infer() {
        return;
    }
    if let InferTy::InferVar { var, .. } = ty.kind() {
        out.push(*var);
    }
    baml_type::interned::for_each_child(ty.kind(), |child| collect_infer_vars(child, out));
}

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
        expected_param.name.as_ref()?;
        let actual_param = actual.iter().find(|param| {
            param.mode == FunctionParamMode::Optional && param.name == expected_param.name
        })?;
        pairs.push((expected_param.ty.clone(), actual_param.ty.clone()));
    }
    Some(pairs)
}

fn effect_only_params(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> Vec<baml_type::ParamTy> {
    let frame = callable_generic_frame(db, callable);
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

fn throws_mentions_param_as_value(throws: &Ty, param: &baml_type::ParamTy) -> bool {
    match throws.kind() {
        InferTy::TypeVar(p) if p == param => false,
        InferTy::Union(members) => members
            .iter()
            .any(|member| throws_mentions_param_as_value(member, param)),
        _ => mentions_param_as_value(throws, param),
    }
}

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

fn mentions_scoped_param(ty: &baml_type::Ty) -> bool {
    baml_type::contains_ty_where(
        ty,
        &|candidate| matches!(candidate, baml_type::Ty::TypeVar(param) if param.index() & SCOPED_PARAM_BIT != 0),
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

    fn materialize_result(&mut self, working: WorkingResult<'db>) -> InferenceResult<'db> {
        match working
            .try_map_types(|ty| Ok::<_, std::convert::Infallible>(self.materialize_ty(&ty)))
        {
            Ok(plain) => plain,
            Err(never) => match never {},
        }
    }
}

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

fn diagnostic_example_ty(ty: &Ty) -> Ty {
    match ty.kind() {
        InferTy::Error | InferTy::InferVar { .. } => Ty::int(),
        kind => Ty::intern(kind.map_children(diagnostic_example_ty)),
    }
}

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
    ClosedTy::try_from(erase(ty))
        .unwrap_or_else(|_| unreachable!("erase_infer replaced every inference node"))
}

fn rendered_plain(ty: &Ty) -> baml_type::Ty {
    ClosedTy::try_from(ty)
        .unwrap_or_else(|_| {
            ClosedTy::try_from(infer_to_diagnostic_unknown(ty)).unwrap_or_else(|_| {
                unreachable!("infer_to_diagnostic_unknown closes every variable")
            })
        })
        .to_plain()
}

fn infer_to_diagnostic_unknown(ty: &Ty) -> Ty {
    if !ty.has_infer() {
        return ty.clone();
    }
    if matches!(ty.kind(), InferTy::InferVar { .. }) {
        return Ty::intern(InferTy::Unknown);
    }
    Ty::intern(ty.kind().map_children(infer_to_diagnostic_unknown))
}

fn widen_fresh_literal(ty: &Ty) -> Ty {
    match ty.kind() {
        InferTy::Literal(literal, Freshness::Fresh) => Ty::intern(literal_base(literal)),
        _ => ty.clone(),
    }
}

fn call_bound_purpose(param: &baml_type::ParamTy, own_start: usize) -> obligations::GoalPurpose {
    if (param.index() as usize) >= own_start {
        obligations::GoalPurpose::Bound
    } else {
        obligations::GoalPurpose::Coercion
    }
}

pub(crate) fn literal_base(literal: &Literal) -> InferTy {
    match literal {
        Literal::Int(_) => InferTy::Int,
        Literal::Bigint(_) => InferTy::Bigint,
        Literal::Float(_) => InferTy::Float,
        Literal::String(_) => InferTy::String,
        Literal::Bool(_) => InferTy::Bool,
    }
}

pub fn operand_members(lang: baml_base::LangRoots, ty: &Ty) -> Vec<Ty> {
    fn widen(lang: baml_base::LangRoots, ty: &Ty) -> Ty {
        match ty.kind() {
            InferTy::Literal(literal, _) => Ty::intern(literal_base(literal)),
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
            "{preamble}class Box<T> {{ value T }}\nfunction check_fn(v: Box<I<int, Item = string>>) -> int {{ let x: Box<A<_, Item = string>> = v\n 1 }}"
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

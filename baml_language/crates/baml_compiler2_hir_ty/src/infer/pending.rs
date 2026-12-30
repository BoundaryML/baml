//! Diagnostics recorded during inference and rendered at `finish`.

use super::*;

/// A queued report. One that waits on inference mirrors a [`TirTypeError`]
/// with interned types, which may hold variables until `finish` finalizes
/// them; any other is [`PendingDiag::Final`]. Short-lived and vec-collected,
/// so variant size disparity is immaterial.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PendingDiag<'db> {
    /// A report whose payload was final when it was queued.
    Final(TirDiagnostic<'db>),
    NonExhaustiveMatch {
        expr: ExprId,
        scrutinee: Ty,
        missing: Vec<String>,
    },
    UnresolvedMember {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
    },
    /// BEP-044 method disambiguation: `member` on `base` is declared by
    /// two or more realized-distinct interfaces (rustc's E0034 shape) -
    /// resolving would silently pick one, so the access must qualify
    /// with `upcast<I>()`.
    AmbiguousMember {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        sources: Vec<baml_type::interned::InferInterface>,
        is_field: bool,
        includes_inherent: bool,
    },
    /// An interface FIELD reached on a concrete receiver: reachable only
    /// through an explicit `obj.upcast<I>().field` projection.
    FieldRequiresProjection {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        interface: baml_type::interned::InferInterface,
    },
    /// A method declared with `Self` outside the receiver position,
    /// called through an existential/union receiver (Rust's `dyn`
    /// object-safety split).
    SelfRestrictedMember {
        expr: ExprId,
        interface: baml_type::interned::InferInterface,
        member: baml_type::Name,
        position: crate::diagnostics::SelfCallPosition,
    },
    /// An item projection's `Self` slot, judged once inference resolves it:
    /// erased (existential/union) `Self` is admitted only where the method
    /// can dispatch on it — its one required `Self`-typed parameter, whose
    /// argument the VM reads `Self` from. Pushed for EVERY item projection;
    /// a concrete or typevar slot passes silently.
    ItemProjectionSelfSlot {
        expr: ExprId,
        var: Ty,
        interface: baml_type::interned::InferInterface,
        member: baml_type::Name,
        dispatch: crate::callable::SelfDispatch,
        /// Whether the reference is a VALUE (uncalled). A receiver method
        /// with an erased `Self` dispatches fine when CALLED (the receiver
        /// value carries the concrete type), but a reified value has no
        /// resolution moment — there is no thunk carrier yet, so it is
        /// rejected.
        value_position: bool,
    },
    /// A member on a union receiver with no interface shared by every
    /// arm declaring it.
    UnionNoCommonInterface {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
    },
    /// A member on a union receiver whose type needs one answer where the
    /// arms bind an associated type differently.
    UnionAssociatedTypeConflict {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        is_method: bool,
        types: Vec<Ty>,
    },
    /// An abstract type (union or interface existential) instantiating an
    /// interface-bounded generic parameter - no single runtime type to
    /// dispatch on (E0001).
    BoundedArgNotConcrete {
        expr: ExprId,
        arg: Ty,
        bound: baml_type::interned::InferInterface,
        required_for: Vec<obligations::RequiredFor>,
    },
    /// A written interface qualifier that is not an interface at all:
    /// `.upcast<T>()`, or `(Base as T).item`.
    QualifierNotInterface {
        expr: ExprId,
        target: Ty,
    },
    /// `value` does not implement `interface` (an existential): a written
    /// qualifier the subject does not implement (`x.upcast<I>()`, `(Base as
    /// I).item`), or a failed `Implements` goal - the nominal verdict,
    /// never re-judged by subtyping.
    DoesNotImplement {
        expr: ExprId,
        value: Ty,
        interface: Ty,
        required_for: Vec<obligations::RequiredFor>,
    },
    /// An `Implements` goal on a known subject still pending at
    /// quiescence: more than one impl or bound could prove it, and nothing
    /// left to solve picks one.
    AmbiguousImplementation {
        expr: ExprId,
        value: Ty,
        interface: Ty,
        required_for: Vec<obligations::RequiredFor>,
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
    /// A value typed by a block-scoped `let type T = …` binding would be
    /// observable outside its block: the block's value (anchored at the
    /// tail), or a thrown type an inferred clause would publish (anchored
    /// at the throw). `value` is the escaping type, `name` the binding's.
    ScopedTypeEscapesBlock {
        at: ExprId,
        name: baml_type::Name,
        value: Ty,
        kind: crate::diagnostics::ScopedTypeEscapeKind,
    },
    NotCallable {
        expr: ExprId,
        ty: Ty,
    },
    /// The operand of a `...spread` in a list or map literal is statically
    /// no list (no map).
    InvalidSpreadOperand {
        expr: ExprId,
        ty: Ty,
        container: SpreadContainer,
    },
    LetElseMustDiverge {
        expr: ExprId,
        got: Ty,
    },
    TupleIndexOutOfRange {
        expr: ExprId,
        index: i64,
        tuple: Ty,
        variant: Option<Ty>,
    },
    /// A list pattern against a scrutinee none of whose values is a list.
    ListPatternNeverMatches {
        pat: PatId,
        scrutinee: Ty,
    },
    /// An implicit unit met a context that is not (or not yet known to be)
    /// the unit type; judged at finish on the finalized context. See
    /// [`InferenceContext::unit_verdict`].
    ImplicitUnit {
        site: UnitSite,
        demand: UnitDemand,
    },
    /// The comparison rules: a provably-disjoint `==`/`!=`
    /// pair warns (the comparison is a constant), and the ordering
    /// operators demand SAME-typed, `baml.ops.Compare`-implementing
    /// operands.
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
    /// A throw site (or a callee's propagated effect) whose contribution
    /// escapes the CLOSED declared clause, rendered as the dedicated E-code
    /// rather than a generic mismatch.
    ThrowsViolation {
        at: ExprId,
        declared: Ty,
        extra: Ty,
    },
    /// A `match`/`is` type pattern PROVABLY dead against its scrutinee - no
    /// realization of the in-scope rigid type variables gives them a common
    /// value (the overlap oracle's `No`). Reported like any concrete
    /// pattern/scrutinee mismatch.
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
    InterpolatedMaybeNull {
        expr: ExprId,
        ty: Ty,
    },
    InterpolatedRoleMarker {
        expr: ExprId,
        ty: Ty,
    },
    /// B-1563 truthiness: a NON-literal condition whose static type
    /// decides the branch (`if (some_fn)`, `if (instance)`) - a likely
    /// bug, warned like TS 5.6's 2872/2873.
    ConditionAlwaysConst {
        expr: ExprId,
        ty: Ty,
        always_true: bool,
    },
    OrBindingConflict {
        pat: PatId,
        name: baml_type::Name,
        first: Ty,
        other: Ty,
    },
}

impl<'db> InferenceContext<'db> {
    /// Queues an error whose payload is already final.
    pub(super) fn report_error(
        &mut self,
        at: impl Into<crate::diagnostics::DiagnosticLocation>,
        error: TirTypeError,
    ) {
        self.report(PendingDiag::Final(TirDiagnostic::error(at, error)));
    }
}

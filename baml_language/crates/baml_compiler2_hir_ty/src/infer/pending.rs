//! Diagnostics recorded during inference and rendered at `finish`.

use super::*;

/// S17 pending diagnostic (engine-internal): arena-anchored, payload
/// types interned (still var-carrying until finish); finalized into the
/// shared vocabulary with PLAIN types at writeback. Short-lived and
/// vec-collected, so variant size disparity is immaterial.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PendingDiag<'db> {
    NonExhaustiveMatch {
        expr: ExprId,
        scrutinee: Ty,
        missing: Vec<String>,
    },
    /// A `catch_all` / `catch_all_panics` clause leaving `missing` unhandled
    /// out of the (widened) errors it `caught`.
    NonExhaustiveCatchAll {
        expr: ExprId,
        keyword: &'static str,
        caught: baml_type::Ty,
        missing: Vec<String>,
    },
    UnreachableArm {
        expr: ExprId,
        /// Catch-road unreachability is advisory (a warning); a match
        /// matrix's unreachable arm is an error (canary's split).
        warning: bool,
    },
    UnresolvedName {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    /// A `return` in an expression that is not a function body
    /// ([`frames::ReturnEscape::Outside`]).
    ReturnOutsideFunctionBody {
        at: crate::diagnostics::DiagnosticLocation,
        context: crate::diagnostics::ReturnContext,
    },
    /// An assignment whose target is a top-level binding.
    AssignmentToGlobal {
        target: ExprId,
        name: baml_type::Name,
    },
    UnresolvedMember {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
    },
    /// Member lookup ran while the base was still an inference variable.
    ReceiverTypeMustBeKnown {
        expr: ExprId,
        member: baml_type::Name,
    },
    /// A body annotation failing the written-type well-formedness
    /// judgment (generic-argument bounds).
    AnnotWf {
        type_ref: BodyTypeRefId,
        error: crate::diagnostics::TirTypeError,
    },
    /// A tagged-template tag failing BEP-049 SS10's contract.
    TaggedTagInvalid {
        at: ExprId,
        name: baml_type::Name,
        func: Option<baml_compiler2_hir::loc::FunctionLoc<'db>>,
        kind: TaggedTagIssue,
    },
    /// E0147: a written `_` in an expression-position type argument.
    ExprPositionHole {
        expr: ExprId,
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
    /// A `self`-less interface method reached through a VALUE receiver.
    SelflessInstanceMember {
        expr: ExprId,
        interface_name: Option<baml_type::Name>,
        member: baml_type::Name,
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
    /// A constructor entry naming an implemented interface's FIELD; the
    /// backing class field is the constructor's key.
    InterfaceFieldInConstruction {
        object: ExprId,
        name: baml_type::Name,
        class_field: baml_type::Name,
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
    /// Explicit turbofish count disagrees with the callee's declared
    /// (writable) generic params.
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
    /// A `let type T extends … = …` statement without an `else` block: its
    /// bounds are checked when it runs, so a miss needs somewhere to go.
    BoundedLetTypeRequiresElse {
        stmt: StmtId,
        name: baml_type::Name,
    },
    /// A `let type` operand that is a class builder's pending type.
    LetTypePendingOperand {
        expr: ExprId,
    },
    /// A constant pattern argument that does not compile.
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
    CannotConstructReflectionKind {
        expr: ExprId,
        class_name: baml_type::DeclName,
    },
    CannotConstructBuiltinCompanion {
        expr: ExprId,
        class_name: baml_type::DeclName,
        companion: baml_type::type_kind::BuiltinCompanion,
    },
    /// A class literal for a `rust class`.
    CannotConstructOpaqueClass {
        expr: ExprId,
        class_name: baml_type::DeclName,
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
    /// A NAMED call leaving a required parameter unfilled - reported by
    /// name, not count.
    MissingNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A positional argument landing on a DEFAULTED (by-name-only)
    /// parameter.
    PositionalDefaultedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A constructor head naming no class (with near-matches).
    UnresolvedCtor {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    /// A path that failed to resolve started at an item of this namespace
    /// spelled like a package: the hint that the package is out of reach.
    ItemShadowsPackage {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A constructor head that is a type parameter or a scoped `type`
    /// binding.
    ConstructedTypeParameter {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A constructor head that is an alias of a type no object literal can
    /// construct.
    AliasNotConstructible {
        expr: ExprId,
        name: baml_type::Name,
        denotes: baml_type::Ty,
    },
    /// Type arguments written on an alias, which takes none: the class's
    /// come from the alias's definition.
    AliasTakesNoTypeArgs {
        expr: ExprId,
        name: baml_type::Name,
        got: usize,
    },
    /// A positional argument after a named one.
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
    /// The same argument name supplied twice.
    DuplicateNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A `match` whose scrutinee type was still open when the arms were
    /// judged: usefulness needs the type at that point, so the match is
    /// refused there whatever the variable later solves to (rustc's
    /// structural resolution at the scrutinee).
    ScrutineeTypeMustBeKnown {
        expr: ExprId,
        /// The scrutinee's type as it was at the match.
        full_type: baml_type::Ty,
    },
    /// A list pattern against a scrutinee none of whose values is a list.
    ListPatternNeverMatches {
        pat: PatId,
        scrutinee: Ty,
    },
    /// An interface pattern whose instantiation leaves the associated type
    /// `name` unpinned: nothing determines it.
    UninferredPatternAssociatedType {
        pat: PatId,
        name: baml_type::Name,
    },
    /// An interface pattern that wrote no type arguments and could adopt
    /// none from the scrutinee: nothing determines the interface's `name`.
    UninferredPatternTypeParam {
        pat: PatId,
        name: baml_type::Name,
    },
    /// E0097: declared throws members the body can never throw.
    ExtraneousThrows {
        at: ExprId,
        extra_types: Vec<String>,
    },
    /// E0097: an `unknown`-containing contract without an escaping `unknown`.
    ImpreciseUnknownThrows {
        at: ExprId,
        /// What the function actually throws, as ONE type; `None` when it
        /// throws nothing.
        inferred: Option<baml_type::Ty>,
        /// Some inferred member is a scoped thrown type's relaxation: the
        /// clause is required (removing it is E0172), only its spelling is
        /// wrong.
        needs_declaration: bool,
    },
    /// Control flow that would escape a `defer` body (BEP-042): `return`
    /// always; `break`/`continue` unless a loop opened INSIDE the defer.
    DeferEscape {
        at: crate::diagnostics::DiagnosticLocation,
        keyword: &'static str,
    },
    /// A `break`/`continue` with no loop open in its frame; `barrier` is
    /// why ([`crate::diagnostics::LoopControlBarrier`]).
    LoopControlOutsideLoop {
        stmt: StmtId,
        keyword: &'static str,
        barrier: crate::diagnostics::LoopControlBarrier,
    },
    /// A `break`/`continue` written in a header slot of the loop it binds
    /// to; a loop is left from its body.
    LoopControlInLoopHeader {
        stmt: StmtId,
        keyword: &'static str,
        slot: crate::diagnostics::LoopHeaderSlot,
    },
    /// An implicit unit met a context that is not (or not yet known to be)
    /// the unit type; judged at finish on the finalized context. See
    /// [`InferenceContext::unit_verdict`].
    ImplicitUnit {
        site: UnitSite,
        demand: UnitDemand,
    },
    /// An untyped-object property shorthand naming no in-scope value -
    /// the specialized spelling of unresolved-name, with near-matches.
    UnresolvedShorthand {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Vec<baml_type::Name>,
    },
    /// The comparison rules (TIR's family): a provably-disjoint `==`/`!=`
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
    /// An object-literal entry naming no declared field of the constructed
    /// class - the plain spelling and the property-shorthand spelling get
    /// their own messages (TIR's pair). Shorthand is detected structurally
    /// (the value is a bare path spelling the field name), keeping
    /// inference span-free.
    UnknownObjectField {
        object: ExprId,
        value: ExprId,
        class_name: baml_type::DeclName,
        declared: Vec<baml_type::Name>,
        name: baml_type::Name,
        shorthand: bool,
    },
    /// A constructor without a spread omitted fields whose resolved types do
    /// not admit `null`.
    MissingRequiredObjectFields {
        object: ExprId,
        class_name: baml_type::DeclName,
        field_names: Vec<baml_type::Name>,
    },

    /// A throw site (or a callee's propagated effect) whose contribution
    /// escapes the CLOSED declared clause: TIR's throws-contract family,
    /// rendered as the dedicated E-code rather than a generic mismatch.
    ThrowsViolation {
        at: ExprId,
        declared: Ty,
        extra: Ty,
    },
    /// A `match`/`is` type pattern PROVABLY dead against its scrutinee - no
    /// realization of the in-scope rigid type variables gives them a common
    /// value (the overlap oracle's `No`). Reported like any concrete
    /// pattern/scrutinee mismatch (TIR's policy and message).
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
    /// B-1563 truthiness: a NON-literal condition whose static type
    /// decides the branch (`if (some_fn)`, `if (instance)`) - a likely
    /// bug, warned like TS 5.6's 2872/2873.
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
    TagArgNotConstant {
        expr: ExprId,
    },
}

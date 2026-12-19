use std::fmt::{self, Write as _};

use baml_base::{FileId, Name, SourceFile};
use baml_compiler2_ast::{AstSourceMap, ExprId, StmtId, TypeAnnotId};
use baml_compiler2_hir::{
    contributions::Definition,
    loc::{ClassLoc, FunctionLoc},
};
use baml_type::{DeclName, Ty};
use text_size::TextRange;

use crate::render::{Spell, Viewpoint};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopedTypeEscapeKind {
    Value,
    Thrown {
        relaxation: Option<Ty>,
    },
    Inferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplicitUnitForm {
    BlockWithoutTail {
        discards_value: bool,
    },
    IfWithoutElse,
    BareReturn,
}

impl ImplicitUnitForm {
    pub fn around_expected(self, admits_unit: bool) -> (&'static str, &'static str) {
        match (self, admits_unit) {
            (
                Self::BlockWithoutTail {
                    discards_value: true,
                },
                true | false,
            ) => (
                "expected ",
                ", but this value is discarded; remove the `;` to use it",
            ),
            (
                Self::BlockWithoutTail {
                    discards_value: false,
                },
                true,
            ) => (
                "expected ",
                ", but this block ends without a value; write `null` as its final expression to produce it",
            ),
            (
                Self::BlockWithoutTail {
                    discards_value: false,
                },
                false,
            ) => ("expected ", ", but this block ends without a value"),
            (Self::IfWithoutElse, true | false) => (
                "expected ",
                ", but an `if` without `else` evaluates to `null`; add an `else` branch",
            ),
            (Self::BareReturn, true) => (
                "expected a value of type ",
                ", but a bare `return` returns `null` only where the return type is `null` itself; write `return null`",
            ),
            (Self::BareReturn, false) => (
                "expected a value of type ",
                ", but a bare `return` returns `null`",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpreadContainer {
    List,
    Map,
}

impl SpreadContainer {
    pub fn noun(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Map => "map",
        }
    }

    pub fn contribution(self) -> &'static str {
        match self {
            Self::List => "element",
            Self::Map => "key and value",
        }
    }

    pub fn advice<N: Clone>(self, operand: &baml_type::Ty<N>) -> &'static str {
        use baml_type::Ty as T;
        match (self, operand) {
            (Self::List, T::List(_)) | (Self::Map, T::Map { .. }) => {
                "; its type was not known yet at the spread: annotate the operand's type"
            }
            (Self::List, T::Union(members)) if members.iter().any(|m| matches!(m, T::Null)) => {
                "; the value may be `null`, and `null` is not spread as an empty list: \
                 handle it first (`value ?? []`, or a test that narrows it)"
            }
            (Self::Map, T::Union(members)) if members.iter().any(|m| matches!(m, T::Null)) => {
                "; the value may be `null`, and `null` is not spread as an empty map: \
                 handle it first (`value ?? {}`, or a test that narrows it)"
            }
            (_, T::Union(_) | T::TypeAlias(_) | T::Unknown | T::Interface(..)) => {
                "; narrow the value first (`match`, or an `is` test on a local)"
            }
            (_, T::TypeVar(_) | T::AssociatedTypeProjection { .. }) => {
                "; a type parameter is never known to be one"
            }
            (Self::Map, T::Class(..)) => {
                "; a class instance is spread only into a constructor of its own class \
                 (`Class { ...value }`)"
            }
            _ => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitContext {
    Block,
    IfWithoutElse,
    UsedIfWithoutElse,
}

impl UnitContext {
    pub fn around_found(self) -> (&'static str, &'static str) {
        match self {
            Self::Block => (
                "expected `null`, found ",
                "; end this with `;` to discard the value",
            ),
            Self::IfWithoutElse => (
                "an `if` without `else` evaluates to `null`, so its branch cannot produce ",
                "; add an `else` branch, or end this with `;` to discard the value",
            ),
            Self::UsedIfWithoutElse => (
                "an `if` without `else` evaluates to `null`, so its branch cannot produce ",
                "; add an `else` branch",
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnContext {
    GlobalInitializer { name: Name },
    ParameterDefault,
    TemplateInterpolation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopHeaderSlot {
    WhileCondition,
    WhileLetScrutinee,
    ForUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopControlBarrier {
    NoLoop,
    Lambda,
    Template,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrrefutableContextKind {
    Let,
    ForLet,
}

impl IrrefutableContextKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Let => "let",
            Self::ForLet => "for-let",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssocContainer {
    Interface(DeclName),
    Class(DeclName),
    Enum(DeclName),
    TypeVar(Name),
    Ty(Ty),
}

impl Spell for AssocContainer {
    fn spell(&self, vp: &Viewpoint<'_>) -> String {
        match self {
            Self::Interface(qtn) => format!("interface `{}`", qtn.spell(vp)),
            Self::Class(qtn) => format!("class `{}`", qtn.spell(vp)),
            Self::Enum(qtn) => format!("enum `{}`", qtn.spell(vp)),
            Self::TypeVar(name) => format!("type variable `{name}` (no interface bound)"),
            Self::Ty(ty) => format!("type `{}`", ty.spell(vp)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfCallPosition {
    Parameter,
    OptionalParameter,
    NestedInReturn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowedParamOwner {
    Class,
    Interface,
}

impl fmt::Display for ShadowedParamOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShadowedParamOwner::Class => write!(f, "class"),
            ShadowedParamOwner::Interface => write!(f, "interface"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownThrowsParam {
    pub param: Name,
    pub callee: Option<Name>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownThrowsHelp {
    pub known: Ty,
    pub declares_unknown_error: bool,
    pub param: Option<UnknownThrowsParam>,
}

pub fn unknown_throws_violation_help(
    declared: &Ty,
    help: &UnknownThrowsHelp,
    spell: &dyn Fn(&Ty) -> String,
) -> String {
    let mut text = String::new();
    match &help.param {
        Some(UnknownThrowsParam {
            param,
            callee: Some(callee),
        }) => {
            let _ = write!(
                text,
                "\nhelp: parameter `{param}` of `{callee}` is declared `throws unknown`, which hides what the function passed to it throws. Declare the specific error type it must throw instead, or remove `throws unknown` so a call to `{callee}` throws what its argument throws"
            );
        }
        Some(UnknownThrowsParam {
            param,
            callee: None,
        }) => {
            let _ = write!(
                text,
                "\nhelp: parameter `{param}` is declared `throws unknown`, which hides what the function passed to it throws. Declare the specific error type it must throw instead, or remove `throws unknown` so BAML infers what `{param}` throws at each call"
            );
        }
        None => text.push_str(
            "\nhelp: declare a specific error type where `unknown` comes from: a function type or interface method written `throws unknown` should name the error type its implementations must throw",
        ),
    }
    let known = spell(&help.known);
    let _ = write!(
        text,
        "\nhelp: if the `unknown` comes from code you don't control, convert it where it enters: `catch_all (e) {{ _ => throw baml.errors.UnknownError.from<{known}>(e) }}`"
    );
    if help.declares_unknown_error {
        text.push_str("; the clause already lists `baml.errors.UnknownError`");
    } else if matches!(help.known, Ty::Never) {
        text.push_str(", then declare `throws baml.errors.UnknownError`");
    } else {
        let _ = write!(
            text,
            ", then declare `throws {known} | baml.errors.UnknownError`"
        );
    }
    if matches!(declared, Ty::Never) {
        text.push_str(
            ". Removing the `throws` clause also compiles, but passes `unknown` on to callers",
        );
    } else {
        let _ = write!(
            text,
            ". Removing the clause, or writing `throws {} | _`, also compiles, but passes `unknown` on to callers",
            spell(declared)
        );
    }
    text
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TirTypeError {
    InvalidTraceHook {
        message: String,
    },
    InvalidTrustMeBroBody {
        message: String,
    },
    TypeMismatch {
        expected: Ty,
        got: Ty,
    },
    ListPatternNeverMatches {
        scrutinee: Ty,
    },
    UnresolvedMember {
        base_type: Ty,
        member: Name,
    },
    UnionMemberNoCommonInterface {
        union: Ty,
        member: Name,
    },
    UnionMemberAssociatedTypeConflict {
        union: Ty,
        member: Name,
        is_method: bool,
        types: Vec<Ty>,
    },
    ItemShadowsPackage {
        name: Name,
    },
    UnresolvedName {
        name: Name,
        suggestions: Box<[Name]>,
    },
    ComputedGenericArgumentRequiresLetType {
        name: Name,
    },
    BoundedLetTypeRequiresElse {
        name: Name,
    },
    LetTypePendingOperand,
    MountedPackageCallUnsupported {
        path: Name,
    },
    InvalidAssignmentTarget {
        path: Name,
    },
    InvalidRegexPattern {
        kind: sys_regex::ErrorKind,
        message: String,
        offset: Option<usize>,
    },
    UnresolvedPropertyShorthand {
        name: Name,
        suggestions: Vec<Name>,
    },
    UnknownClassPropertyShorthand {
        class_name: DeclName,
        name: Name,
        suggestions: Vec<Name>,
    },
    UnknownClassField {
        class_name: DeclName,
        field_name: Name,
        suggestions: Vec<Name>,
    },
    MissingRequiredClassFields {
        class_name: DeclName,
        field_names: Vec<Name>,
    },
    CannotConstructReflectionKind {
        class_name: baml_type::DeclName,
    },
    CannotConstructBuiltinCompanion {
        class_name: baml_type::DeclName,
        companion: baml_type::type_kind::BuiltinCompanion,
    },
    CannotConstructOpaqueClass {
        class_name: baml_type::DeclName,
    },
    CannotConstructAlias {
        name: Name,
        denotes: baml_type::Ty,
    },
    ConstructedTypeParameter {
        name: Name,
    },
    DeadCode {
        unreachable_count: usize,
    },
    UnitExpected {
        context: UnitContext,
        found: Ty,
    },
    NotCallable {
        ty: Ty,
    },
    NotIterable {
        ty: Ty,
    },
    ExplicitCleanupCall,
    InvalidSpreadOperand {
        ty: Ty,
        container: SpreadContainer,
    },
    SpreadTypeMismatch {
        container: SpreadContainer,
        expected: Ty,
        got: Ty,
    },
    NotIndexable {
        ty: Ty,
    },
    UnknownClassPatternField {
        class_name: DeclName,
        field_name: Name,
        suggestions: Vec<Name>,
    },
    InvalidMapKeyType {
        key: Ty,
    },
    InvalidBinaryOp {
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    OrderingDifferentTypes {
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    OrderingRequiresCompare {
        op: baml_compiler2_ast::BinaryOp,
        ty: Ty,
    },
    ComparisonAlwaysDisjoint {
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    InvalidUnaryOp {
        op: baml_compiler2_ast::UnaryOp,
        operand: Ty,
    },
    UnresolvedType {
        name: Name,
        suggestions: Box<[Name]>,
    },
    RemovedReflectSpelling {
        written: Name,
        replacement: Name,
        mentions_type_keyword: bool,
    },
    NonInterfaceProjectionQualifier,
    CannotInferType,
    WildcardInProjectionSubject,
    TypeMustBeKnown {
        full_type: Ty,
    },
    ReceiverTypeMustBeKnown {
        member: Name,
    },
    UnknownAssociatedType {
        member: Name,
        container: AssocContainer,
    },
    AmbiguousAssociatedTypeProjection {
        member: Name,
        candidates: Vec<DeclName>,
    },
    ArgumentCountMismatch {
        expected: usize,
        got: usize,
    },
    PositionalArgumentAfterNamed,
    TupleElementNotAssignable,
    FunctionFieldNeedsParens,
    TupleIndexOutOfRange {
        index: i64,
        tuple: Ty,
        variant: Option<Ty>,
    },
    TupleTypeTestNeverMatches {
        scrutinee: Ty,
        tested: Ty,
    },
    DuplicateNamedArgument {
        name: Name,
    },
    UnknownNamedArgument {
        name: Name,
    },
    TraceUnsupportedCall,
    DefaultedParamPassedPositionally {
        name: Name,
    },
    MissingRequiredArgument {
        name: Name,
    },
    RequiredParamAfterDefault {
        name: Name,
    },
    SelfParamDefault,
    SelfParamOutsideMethod,
    DefaultParamForwardReference {
        param: Name,
        referenced: Name,
    },
    ImplicitUnit {
        form: ImplicitUnitForm,
        expected: Ty,
        admits_unit: bool,
    },
    AliasCycle {
        name: Name,
    },
    ClassCycle {
        name: Name,
        cycle_path: String,
    },
    NonExhaustiveMatch {
        scrutinee_type: Ty,
        missing_cases: Vec<String>,
    },
    NonExhaustiveCatchAll {
        keyword: &'static str,
        caught_type: Ty,
        missing_cases: Vec<String>,
    },
    UnreachableArm,
    OrPatternBindingTypeMismatch {
        name: Name,
        first_type: Ty,
        other_type: Ty,
    },
    GenericClassDestructureRequiresTypeArgs {
        class_name: Name,
    },
    RestSubPatternNotBinding,
    RefutablePatternInLet {
        context: IrrefutableContextKind,
    },
    IrrefutablePatternInIfLet,
    LetElseMustDiverge {
        got: Ty,
    },
    IrrefutablePatternInLetElse,
    IrrefutablePatternInWhileLet,
    DeferControlFlowEscape {
        keyword: &'static str,
    },
    LoopControlOutsideLoop {
        keyword: &'static str,
        barrier: LoopControlBarrier,
    },
    LoopControlInLoopHeader {
        keyword: &'static str,
        slot: LoopHeaderSlot,
    },
    InvalidCatchBindingType {
        type_name: String,
    },
    ThrowsContractViolation {
        declared: Ty,
        extra: Ty,
        unknown_help: Option<UnknownThrowsHelp>,
    },
    CallbackThrowsContractViolation {
        callback_name: Name,
        declared: Ty,
        concrete_throws: Option<Ty>,
    },
    ExtraneousThrowsDeclaration {
        extra_types: Vec<String>,
    },
    ImpreciseUnknownThrows {
        inferred: Option<Ty>,
        needs_declaration: bool,
    },
    CannotInferTypeParameter {
        name: Name,
    },
    CannotInferAssociatedType {
        name: Name,
    },
    ConflictingTypeArguments {
        name: Name,
        first: Ty,
        second: Ty,
    },
    TypeParamShadowed {
        param_name: Name,
        type_name: Name,
        owner: ShadowedParamOwner,
    },
    TypeParamShadowedImplParam {
        param_name: Name,
    },
    DuplicateGenericParam {
        name: Name,
    },
    UnusedTypeAliasGenericParam {
        alias: Name,
        param: Name,
    },
    DuplicateAssociatedType {
        name: Name,
    },
    AssociatedTypeConflictsWithGenericParam {
        name: Name,
    },
    WrongNumberOfTypeArgs {
        type_name: Name,
        expected: usize,
        got: usize,
    },
    WrongTypeArgArity {
        callee_name: Name,
        expected: usize,
        got: usize,
    },
    ScopedTypeEscapesBlock {
        name: Name,
        value: Ty,
        kind: ScopedTypeEscapeKind,
    },
    TypeIsNotGeneric {
        type_name: Name,
        kind: &'static str,
    },
    GenericFunctionValueNotSpecialized {
        name: Name,
        reference: String,
        had_expected_type: bool,
        generic_params: Vec<Name>,
        binding_name: Option<Name>,
        function_shape: Option<String>,
        annotation_example: Option<String>,
        specialization_example: Option<String>,
        specialization_syntax_available: bool,
    },
    CannotInferLambdaParamType {
        param_name: Name,
    },
    UnnecessaryOptionalChaining {
        expr: String,
        base: String,
    },
    UnnecessaryNullCoalesce {
        lhs: String,
        expr: String,
    },
    SuggestNullCoalesce {
        lhs: String,
        rhs: String,
    },
    NullCoalesceWithNull {
        lhs: String,
    },
    NullableMemberAccess {
        base: String,
        member: String,
        expr: String,
    },
    TaggedTagNotAFunction {
        name: Name,
    },
    TaggedTagNotMarked {
        name: Name,
    },
    TaggedTagBadBodyParam {
        name: Name,
    },
    InterpolatedValueMaybeNull {
        ty: Ty,
    },
    OutputFormatNotCalled,
    RoleMarkerInUntaggedTemplate {
        ty: Ty,
    },
    ConditionAlwaysConstant {
        ty: Option<Ty>,
        always_true: bool,
    },
    UncalledFunctionInCondition {
        name: String,
        suggestion: Option<String>,
    },

    AmbiguousInterfaceMethod {
        class_name: Name,
        method_name: Name,
        sources: Vec<String>,
    },

    AmbiguousInterfaceField {
        class_name: Name,
        field_name: Name,
        sources: Vec<Name>,
    },

    InterfaceFieldRequiresProjection {
        class_name: Name,
        field_name: Name,
        interface_name: Name,
    },

    InterfaceFieldRequiresQualifiedConstruction {
        field_name: Name,
        qualified_name: Name,
    },

    InvalidInterfaceUpcastTarget {
        target: Ty,
    },

    InterfaceMemberRequiresReceiver {
        interface_name: Name,
        member_name: Name,
    },

    InvalidSelfCallThroughInterface {
        interface_name: Name,
        method_name: Name,
        position: SelfCallPosition,
    },

    SelflessMethodNeedsConcreteSelf {
        interface_name: Name,
        method_name: Name,
        self_ty: baml_type::Ty,
    },

    SelflessInstanceMember {
        interface_name: Option<Name>,
        method_name: Name,
    },

    ErasedSelfMethodValue {
        interface_name: Name,
        method_name: Name,
        self_ty: baml_type::Ty,
    },

    DefaultOnRequiredMethod {
        interface_name: Name,
        method_name: Name,
    },
    BareDefaultKeyword,
    TypeDoesNotImplementInterface {
        value_type: Ty,
        interface: Ty,
    },
    BlanketBoundNotSatisfied {
        value_type: Ty,
        bound: Ty,
    },
    AmbiguousImplementation {
        value_type: Ty,
        interface: Ty,
    },
    GenericBoundNotInterface {
        bound: Ty,
    },
    BuiltinInterfaceNotImplementable {
        interface: DeclName,
    },
    BuiltinInterfaceNotABound {
        interface: DeclName,
    },
    BoundedTypeArgNotConcrete {
        arg: Ty,
        bound: Box<[baml_type::Interface]>,
    },
    MissingAssociatedTypeBindings {
        interface: DeclName,
        missing: Vec<Name>,
    },
    InterfaceProjectionBase {
        interface: DeclName,
        member: Name,
    },
    AmbiguousInterfacePatternBindings {
        interface: DeclName,
        candidates: Vec<Ty>,
    },
    MissingInterfaceMethod {
        interface: DeclName,
        method: Name,
    },
    OutOfBodyImplementsInClassOnlyInterface {
        interface: DeclName,
        in_class_only: bool,
    },
    RustClassImplementsCleanup {
        class_name: Name,
    },
    UnknownInterfaceMember {
        interface: DeclName,
        member: Name,
    },
    MissingInterfaceField {
        interface: DeclName,
        field: Name,
    },
    InterfaceFieldTypeMismatch {
        interface: DeclName,
        field: Name,
        expected: Ty,
        got: Ty,
    },
    InterfaceMethodSignatureMismatch {
        interface: DeclName,
        method: Name,
        expected: Ty,
        got: Ty,
    },
    InterfaceMethodAddsGenericBound {
        interface: DeclName,
        method: Name,
        param: Name,
        bound: baml_type::Interface,
    },
    MissingRequiredInterface {
        interface: DeclName,
        required: baml_type::Interface,
    },
    ImplTargetNotInterface {
        name: Name,
    },
    ImplTargetNotConcrete {
        target: Ty,
    },
    UnconstrainedImplTypeParam {
        name: Name,
    },
    ImplViolatesOrphanRule {
        interface: DeclName,
        uncovered_param: Option<Name>,
    },
    UnknownInterfaceFieldLink {
        interface: DeclName,
        field: Name,
    },
    UnknownClassFieldInInterfaceLink {
        class: Name,
        interface: DeclName,
        field: Name,
    },
    DuplicateInterfaceFieldLink {
        interface: DeclName,
        field: Name,
    },
    UnknownAssociatedTypeBinding {
        interface: DeclName,
        name: Name,
    },
    DuplicateAssociatedTypeBinding {
        interface: DeclName,
        name: Name,
    },
    MissingImplAssociatedTypeBinding {
        interface: DeclName,
        name: Name,
    },
    AssociatedTypeBindingsOnImplementsTarget {
        interface: DeclName,
    },
    AssociatedTypeBindingViolatesBound {
        interface: DeclName,
        name: Name,
        binding: Ty,
        bound: baml_type::Interface,
    },
    SelfInInterfaceField {
        interface: DeclName,
        field: Name,
    },
    SelfInAssociatedTypeDefault {
        interface: DeclName,
        associated_type: Name,
    },
    InterfaceRequiresNonInterface {
        interface: DeclName,
        target: Ty,
    },
    InterfaceRequiresCycle {
        chain: Vec<Name>,
    },
    AssociatedTypeDefaultViolatesBound {
        interface: DeclName,
        name: Name,
        default: Ty,
        bound: baml_type::Interface,
    },
    CyclicImplHeader,
    InterfaceMethodMissingThrows {
        interface: DeclName,
        method: Name,
    },
    FunctionTypeMissingThrows,
    InitIoNotAllowed {
        declaration: Name,
        sysop: Name,
        via: Option<Name>,
    },
    InitSuspendNotAllowed {
        declaration: Name,
        operation: &'static str,
        via: Option<Name>,
    },
    InitThrowNotHandled {
        declaration: Name,
        thrown: Ty,
    },
    LlmOutputMemberDropped {
        function: Name,
        member: Ty,
        no_values: bool,
        kept: Option<Ty>,
    },
    LlmOutputFieldAlwaysNull {
        field: Name,
    },
    JsonAttributesWithOverride {
        name: Name,
        interface: String,
    },
    JsonRestFieldType {
        attribute: &'static str,
        field: Name,
    },
    JsonRestRenamed {
        attribute: &'static str,
        field: Name,
    },
    JsonAttributeSkipped {
        field: Name,
    },
    JsonRestRepeated {
        class: Name,
    },
    JsonFallbackFieldNotLiteral {
        class: Name,
        field: Name,
    },
    JsonFallbackNoTag {
        class: Name,
    },
    JsonFallbackUntaggedMember {
        fallback: Name,
        member: Ty,
    },
    JsonFallbackOverlap {
        first: Ty,
        second: Ty,
    },
    AssignmentToGlobal {
        name: Name,
    },
    ReturnOutsideFunctionBody {
        context: ReturnContext,
    },
    GlobalInitializationCycle {
        chain: Vec<Name>,
    },
}

#[allow(clippy::too_many_arguments)]
fn write_generic_function_value_diagnostic(
    f: &mut String,
    name: &Name,
    reference: &str,
    had_expected_type: bool,
    generic_params: &[Name],
    binding_name: Option<&Name>,
    function_shape: Option<&str>,
    annotation_example: Option<&str>,
    specialization_example: Option<&str>,
    specialization_syntax_available: bool,
) -> fmt::Result {
    if had_expected_type {
        write!(
            f,
            "cannot determine every type argument for generic function `{name}` from the expected function type. "
        )?;
    } else if let Some(binding) = binding_name {
        write!(
            f,
            "generic function `{name}` needs concrete type arguments before it can be stored in `{binding}`. "
        )?;
    } else {
        write!(
            f,
            "generic function `{name}` needs concrete type arguments before it can be used as a value. "
        )?;
    }

    let param_names = generic_params
        .iter()
        .map(Name::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(example_args) = specialization_example {
        write!(
            f,
            "Specialize it explicitly, for example `{reference}<{example_args}>`. "
        )?;
    } else if !specialization_syntax_available {
        write!(
            f,
            "This reference form cannot take type arguments as a stored value; choose concrete types for {param_names} with a function type annotation instead. "
        )?;
    } else {
        write!(
            f,
            "Specialize it explicitly by choosing concrete types for {param_names}; each type must satisfy its declared bounds. "
        )?;
    }

    match (binding_name, annotation_example, function_shape) {
        (Some(binding), Some(example), _) => write!(
            f,
            "Or write the concrete function type after the binding name: `let {binding}: {example} = {reference}`. "
        )?,
        (Some(binding), None, Some(shape)) => write!(
            f,
            "Or write the concrete function type after the binding name, using `{shape}` as the shape and replacing {param_names} with the types you want: `let {binding}: ... = {reference}`. "
        )?,
        (None, Some(example), _) => write!(
            f,
            "Bind it first with a concrete function type: `let function_value: {example} = {reference}`. "
        )?,
        (_, _, Some(shape)) => write!(
            f,
            "A concrete annotation can use `{shape}` as its shape; replace {param_names} with the types you want. "
        )?,
        _ => {}
    }

    write!(
        f,
        "Calling `{reference}(...)` directly works only when that call's arguments or expected result determine every type argument"
    )
}

impl TirTypeError {
    pub fn render(&self, vp: &Viewpoint<'_>) -> String {
        use std::fmt::Write as _;

        let mut out = String::new();
        let f = &mut out;
        let written: fmt::Result = (|| -> fmt::Result {
            match self {
                TirTypeError::InvalidTraceHook { message }
                | TirTypeError::InvalidTrustMeBroBody { message } => f.write_str(message),
                TirTypeError::TypeMismatch { expected, got } => {
                    write!(
                        f,
                        "type mismatch: expected {}, got {}",
                        expected.spell(vp),
                        got.spell(vp)
                    )
                }
                TirTypeError::ListPatternNeverMatches { scrutinee } => {
                    write!(
                        f,
                        "a list pattern never matches a value of type `{}`",
                        scrutinee.spell(vp)
                    )
                }
                TirTypeError::UnresolvedMember { base_type, member } => {
                    if matches!(base_type, Ty::Unknown) {
                        write!(f, "cannot access field `{member}` on `unknown`")
                    } else if matches!(base_type, Ty::Tuple(_)) {
                        write!(
                            f,
                            "tuple `{}` has no named member `{member}`; tuple slots are numbered, such as `.0`",
                            base_type.spell(vp)
                        )
                    } else {
                        write!(f, "type `{}` has no member `{member}`", base_type.spell(vp))
                    }
                }
                TirTypeError::UnionMemberNoCommonInterface { union, member } => {
                    if member.as_str().parse::<usize>().is_ok()
                        && let Ty::Union(members) = union
                        && members.iter().any(|member| matches!(member, Ty::Tuple(_)))
                    {
                        if members.len() == 2 && members.iter().any(Ty::is_null) {
                            return write!(
                                f,
                                "cannot read slot `{member}` on optional tuple `{}`; use `?.{member}` or narrow away `null` first",
                                union.spell(vp)
                            );
                        }
                        return write!(
                            f,
                            "cannot read slot `{member}` through tuple union `{}`; narrow to one tuple type first",
                            union.spell(vp)
                        );
                    }
                    write!(
                        f,
                        "type `{}` has no member `{member}`: its members implement no common \
                     interface that declares `{member}`",
                        union.spell(vp)
                    )
                }
                TirTypeError::UnionMemberAssociatedTypeConflict {
                    union,
                    member,
                    is_method,
                    types,
                } => {
                    let position = if *is_method {
                        "a parameter's type"
                    } else {
                        "its type"
                    };
                    let types = types
                        .iter()
                        .map(|ty| format!("`{}`", ty.spell(vp)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    write!(
                        f,
                        "member `{member}` cannot be used on `{}`: {position} depends on an \
                     associated type its members bind differently ({types}); narrow the \
                     union first",
                        union.spell(vp)
                    )
                }
                TirTypeError::ItemShadowsPackage { name } => write!(
                    f,
                    "`{name}` is an item of this namespace, which shadows the package `{name}`: \
                     the package cannot be reached by that name from here"
                ),
                TirTypeError::UnresolvedName { name, suggestions } => {
                    write!(f, "unresolved name: {name}")?;
                    match &**suggestions {
                        [] => Ok(()),
                        [only] => write!(f, ". Did you mean `{only}`?"),
                        many => {
                            let joined = many
                                .iter()
                                .map(Name::as_str)
                                .collect::<Vec<_>>()
                                .join("`, `");
                            write!(f, ". Did you mean one of these: `{joined}`?")
                        }
                    }
                }
                TirTypeError::ComputedGenericArgumentRequiresLetType { name } => {
                    let diagnostic =
                    baml_compiler_diagnostics::runtime_type::computed_generic_argument_requires_let_type(
                        name.as_str(),
                    );
                    f.write_str(diagnostic.message.as_str())
                }
                TirTypeError::BoundedLetTypeRequiresElse { name } => {
                    let diagnostic =
                        baml_compiler_diagnostics::runtime_type::bounded_let_type_requires_else(
                            name.as_str(),
                        );
                    f.write_str(diagnostic.message.as_str())
                }
                TirTypeError::LetTypePendingOperand => {
                    let diagnostic =
                        baml_compiler_diagnostics::runtime_type::let_type_pending_operand();
                    f.write_str(diagnostic.message.as_str())
                }
                TirTypeError::UnresolvedPropertyShorthand { name, suggestions } => {
                    if suggestions.is_empty() {
                        write!(
                            f,
                            "property shorthand `{name}` requires an in-scope value named `{name}`"
                        )
                    } else if suggestions.len() == 1 {
                        write!(
                            f,
                            "property shorthand `{name}` requires an in-scope value named `{name}`. \
                         Did you mean `{name}: {}`?",
                            suggestions[0]
                        )
                    } else {
                        let joined = suggestions
                            .iter()
                            .map(|suggestion| format!("{name}: {suggestion}"))
                            .collect::<Vec<_>>()
                            .join("`, `");
                        write!(
                            f,
                            "property shorthand `{name}` requires an in-scope value named `{name}`. \
                         Did you mean one of these: `{joined}`?"
                        )
                    }
                }
                TirTypeError::UnknownClassPropertyShorthand {
                    class_name,
                    name,
                    suggestions,
                } => {
                    if suggestions.is_empty() {
                        write!(
                            f,
                            "property shorthand `{name}` requires class `{}` to have a field named \
                         `{name}`",
                            class_name.spell(vp)
                        )
                    } else if suggestions.len() == 1 {
                        write!(
                            f,
                            "class `{}` has no field `{name}` for property shorthand. Did you mean \
                         `{}: {name}`?",
                            class_name.spell(vp),
                            suggestions[0]
                        )
                    } else {
                        let joined = suggestions
                            .iter()
                            .map(|field| format!("{field}: {name}"))
                            .collect::<Vec<_>>()
                            .join("`, `");
                        write!(
                            f,
                            "class `{}` has no field `{name}` for property shorthand. Did you mean \
                         one of these: `{joined}`?",
                            class_name.spell(vp)
                        )
                    }
                }
                TirTypeError::CannotConstructReflectionKind { class_name } => {
                    let diagnostic =
                        baml_compiler_diagnostics::runtime_type::cannot_construct_reflection_kind(
                            &class_name.spell(vp),
                        );
                    f.write_str(diagnostic.message.as_str())
                }
                TirTypeError::CannotConstructBuiltinCompanion {
                    class_name,
                    companion,
                } => {
                    let diagnostic =
                        baml_compiler_diagnostics::runtime_type::cannot_construct_builtin_companion(
                            &class_name.spell(vp),
                            companion.builtin,
                            companion.origin,
                            companion.carries_methods,
                        );
                    f.write_str(diagnostic.message.as_str())
                }
                TirTypeError::CannotConstructOpaqueClass { class_name } => write!(
                    f,
                    "class `{}` cannot be built with a class literal: it is a `rust class`, \
                     whose state only its own functions create",
                    class_name.spell(vp)
                ),
                TirTypeError::CannotConstructAlias { name, denotes } => write!(
                    f,
                    "cannot construct `{name}`: it is an alias of `{}`, not a class",
                    denotes.spell(vp)
                ),
                TirTypeError::ConstructedTypeParameter { name } => write!(
                    f,
                    "cannot construct `{name}`: it is a type parameter here, not a class"
                ),
                TirTypeError::InvalidAssignmentTarget { path } => write!(
                    f,
                    "invalid assignment target; `{path}` is not a variable, so it cannot be \
                     assigned to"
                ),
                TirTypeError::MountedPackageCallUnsupported { path } => {
                    let diagnostic =
                        baml_compiler_diagnostics::runtime_type::mounted_package_call_unsupported(
                            path.as_str(),
                        );
                    f.write_str(diagnostic.message.as_str())
                }
                TirTypeError::InvalidRegexPattern {
                    kind,
                    message,
                    offset,
                } => {
                    let headline = match kind {
                        sys_regex::ErrorKind::Syntax => "invalid regex pattern",
                        sys_regex::ErrorKind::Unsupported => "unsupported regex construct",
                        sys_regex::ErrorKind::TooLarge => "regex pattern is too large",
                    };
                    match offset {
                        Some(offset) => {
                            write!(f, "{headline} at character {offset}: {message}")
                        }
                        None => write!(f, "{headline}: {message}"),
                    }
                }
                TirTypeError::DeadCode {
                    unreachable_count, ..
                } => {
                    write!(
                        f,
                        "unreachable code: {unreachable_count} statement(s) after diverging statement"
                    )
                }
                TirTypeError::UnitExpected { context, found } => {
                    let (before, after) = context.around_found();
                    write!(f, "{before}`{}`{after}", found.spell(vp))
                }
                TirTypeError::NotCallable { ty } => {
                    write!(
                        f,
                        "`{}` is not a function — it cannot be called",
                        ty.spell(vp)
                    )
                }
                TirTypeError::NotIterable { ty } => {
                    write!(f, "cannot iterate over type `{}`", ty.spell(vp))
                }
                TirTypeError::ExplicitCleanupCall => {
                    write!(
                        f,
                        "cannot explicitly call or reference `baml.Cleanup.cleanup`; cleanup finalizers are invoked automatically by the garbage collector"
                    )
                }
                TirTypeError::InvalidSpreadOperand { ty, container } => {
                    let noun = container.noun();
                    write!(
                        f,
                        "cannot spread a value of type `{}` into a {noun}: the operand of `...` must be a {noun}{}",
                        ty.spell(vp),
                        container.advice(ty)
                    )
                }
                TirTypeError::SpreadTypeMismatch {
                    container,
                    expected,
                    got,
                } => {
                    let noun = container.noun();
                    write!(
                        f,
                        "expected `{}`, found `{}`: every {} of the spread {noun} must fit the {noun} being built",
                        expected.spell(vp),
                        got.spell(vp),
                        container.contribution(),
                    )
                }
                TirTypeError::NotIndexable { ty } => {
                    write!(f, "type `{}` is not indexable", ty.spell(vp))?;
                    if matches!(ty, Ty::Tuple(_)) {
                        write!(
                            f,
                            "; tuples use fixed dot slots such as `.0`; use `reflect.Tuple.get_element` for a runtime-selected slot"
                        )?;
                    }
                    Ok(())
                }
                TirTypeError::UnknownClassField {
                    class_name,
                    field_name,
                    suggestions,
                }
                | TirTypeError::UnknownClassPatternField {
                    class_name,
                    field_name,
                    suggestions,
                } => {
                    if suggestions.is_empty() {
                        write!(
                            f,
                            "class `{}` has no field `{field_name}`",
                            class_name.spell(vp)
                        )
                    } else if suggestions.len() == 1 {
                        write!(
                            f,
                            "class `{}` has no field `{field_name}`. Did you mean `{}`?",
                            class_name.spell(vp),
                            suggestions[0]
                        )
                    } else {
                        let joined = suggestions
                            .iter()
                            .map(std::string::ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("`, `");
                        write!(
                            f,
                            "class `{}` has no field `{field_name}`. Did you mean one of these: \
                         `{joined}`?",
                            class_name.spell(vp)
                        )
                    }
                }
                TirTypeError::MissingRequiredClassFields {
                    class_name,
                    field_names,
                } => {
                    let fields = field_names
                        .iter()
                        .map(|field| format!("`{field}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    write!(
                        f,
                        "class `{}` is missing required {}: {fields}",
                        class_name.spell(vp),
                        if field_names.len() == 1 {
                            "field"
                        } else {
                            "fields"
                        }
                    )
                }
                TirTypeError::InvalidMapKeyType { key } => {
                    write!(
                        f,
                        "map keys must implement `baml.Hash`; got `{}`",
                        key.spell(vp)
                    )
                }
                TirTypeError::InvalidBinaryOp { op, lhs, rhs } => {
                    write!(
                        f,
                        "operator `{op}` cannot be applied to `{}` and `{}`",
                        lhs.spell(vp),
                        rhs.spell(vp)
                    )
                }
                TirTypeError::OrderingDifferentTypes { op, lhs, rhs } => {
                    write!(
                        f,
                        "cannot order `{}` and `{}` with `{op}`: ordering requires both operands \
                     to have the same type",
                        lhs.spell(vp),
                        rhs.spell(vp)
                    )
                }
                TirTypeError::OrderingRequiresCompare { op, ty } => {
                    write!(
                        f,
                        "`{}` does not implement `Compare`, so it cannot be ordered with `{op}`",
                        ty.spell(vp)
                    )
                }
                TirTypeError::ComparisonAlwaysDisjoint { op, lhs, rhs } => {
                    let always = if matches!(op, baml_compiler2_ast::BinaryOp::Ne) {
                        "true"
                    } else {
                        "false"
                    };
                    write!(
                        f,
                        "`{}` and `{}` share no value, so this comparison is always {always}",
                        lhs.spell(vp),
                        rhs.spell(vp)
                    )
                }
                TirTypeError::InvalidUnaryOp { op, operand } => {
                    write!(
                        f,
                        "operator `{op}` cannot be applied to `{}`",
                        operand.spell(vp)
                    )
                }
                TirTypeError::NonInterfaceProjectionQualifier => {
                    write!(
                        f,
                        "qualified associated type projection must use an interface"
                    )
                }
                TirTypeError::WildcardInProjectionSubject => write!(
                    f,
                    "`_` is not allowed in the subject of an associated-type projection: \
                     the subject decides which interface declares the member, so write it out"
                ),
                TirTypeError::CannotInferType => {
                    write!(f, "type inference failed; write the type explicitly")
                }
                TirTypeError::ReceiverTypeMustBeKnown { member } => {
                    write!(
                        f,
                        "type annotations needed: the type of this value must be known \
                         before accessing `{member}`"
                    )
                }
                TirTypeError::TypeMustBeKnown { full_type } => {
                    write!(
                        f,
                        "type annotations needed\nfull type: `{}`",
                        full_type.spell(vp)
                    )
                }
                TirTypeError::UnknownAssociatedType { member, container } => {
                    write!(
                        f,
                        "unknown associated type `{member}` for {}",
                        container.spell(vp)
                    )
                }
                TirTypeError::AmbiguousAssociatedTypeProjection { member, candidates } => {
                    let names = candidates
                        .iter()
                        .map(|c| format!("`{}`", c.spell(vp)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    write!(
                        f,
                        "ambiguous associated type `{member}`: declared by multiple interfaces \
                     ({names}); qualify the projection with `(... as Interface).{member}`"
                    )
                }
                TirTypeError::RemovedReflectSpelling {
                    written,
                    replacement,
                    mentions_type_keyword,
                } => {
                    if *mentions_type_keyword {
                        if written.as_str() == "type" {
                            write!(f, "`type` no longer names a runtime type value — ")?;
                        } else {
                            write!(f, "`{written}` no longer exists — ")?;
                        }
                        write!(
                            f,
                            "write `{replacement}` instead. The `type` keyword itself is unchanged: \
                         it still names aliases (`type UserId = string`) and scoped type \
                         bindings (`let type T = t;`)"
                        )
                    } else {
                        write!(
                            f,
                            "`{written}` no longer exists — reflection is its own package now, so \
                         write `{replacement}` instead"
                        )
                    }
                }
                TirTypeError::UnresolvedType { name, suggestions } => {
                    if suggestions.is_empty() {
                        write!(f, "unresolved type: {name}")
                    } else if suggestions.len() == 1 {
                        write!(
                            f,
                            "unresolved type: {name}. Did you mean `{}`?",
                            suggestions[0]
                        )
                    } else {
                        let joined = suggestions
                            .iter()
                            .map(Name::as_str)
                            .collect::<Vec<_>>()
                            .join("`, `");
                        write!(
                            f,
                            "unresolved type: {name}. Did you mean one of these: `{joined}`?"
                        )
                    }
                }
                TirTypeError::ArgumentCountMismatch { expected, got } => {
                    write!(f, "expected {expected} argument(s), got {got}")
                }
                TirTypeError::FunctionFieldNeedsParens => write!(
                    f,
                    "calling a function-valued member requires parentheses: use `(obj.f)(...)` or `(t.0)(...)`"
                ),
                TirTypeError::TupleElementNotAssignable => {
                    write!(
                        f,
                        "cannot assign to a tuple field: tuples are immutable; build a new tuple instead"
                    )
                }
                TirTypeError::TupleIndexOutOfRange {
                    index,
                    tuple,
                    variant,
                } => {
                    write!(f, "tuple slot {index} is out of range for ")?;
                    match variant {
                        Some(variant) => write!(
                            f,
                            "`{}`, a variant of `{}`: every tuple variant must have the slot",
                            variant.spell(vp),
                            tuple.spell(vp)
                        ),
                        None => write!(f, "`{}`", tuple.spell(vp)),
                    }?;
                    if let Ty::Tuple(slots) = tuple {
                        write!(f, " (arity {})", slots.len())?;
                    }
                    if *index < 0 {
                        write!(f, "; tuple indices start at 0")?;
                    }
                    Ok(())
                }
                TirTypeError::TupleTypeTestNeverMatches { scrutinee, tested } => {
                    write!(
                        f,
                        "this pattern tests whether the tuple's type is `{}`, which can never \
                         match a `{}`; to compare values use `==`, or add a binding or `_` to \
                         destructure the tuple",
                        tested.spell(vp),
                        scrutinee.spell(vp)
                    )
                }
                TirTypeError::PositionalArgumentAfterNamed => {
                    write!(
                        f,
                        "positional arguments cannot appear after named arguments"
                    )
                }
                TirTypeError::DuplicateNamedArgument { name } => {
                    write!(f, "duplicate named argument `{name}`")
                }
                TirTypeError::UnknownNamedArgument { name } => {
                    write!(f, "unknown named argument `{name}`")
                }
                TirTypeError::TraceUnsupportedCall => {
                    write!(
                        f,
                        "`$trace` is not supported on native, host, or compiler-intrinsic calls"
                    )
                }
                TirTypeError::DefaultedParamPassedPositionally { name } => {
                    write!(f, "defaulted parameter `{name}` must be passed by name")
                }
                TirTypeError::MissingRequiredArgument { name } => {
                    write!(f, "missing required argument `{name}`")
                }
                TirTypeError::RequiredParamAfterDefault { name } => {
                    write!(
                        f,
                        "required parameter `{name}` cannot appear after a defaulted parameter"
                    )
                }
                TirTypeError::SelfParamDefault => {
                    write!(f, "`self` cannot have a default value")
                }
                TirTypeError::SelfParamOutsideMethod => {
                    write!(
                        f,
                        "`self` is the receiver of a method; this function is not declared in a \
                         class, interface or `implements` block"
                    )
                }
                TirTypeError::DefaultParamForwardReference { param, referenced } => {
                    write!(
                        f,
                        "default for parameter `{param}` cannot reference later parameter `{referenced}`"
                    )
                }
                TirTypeError::ImplicitUnit {
                    form,
                    expected,
                    admits_unit,
                } => {
                    let (before, after) = form.around_expected(*admits_unit);
                    write!(f, "{before}`{}`{after}", expected.spell(vp))
                }
                TirTypeError::AliasCycle { name } => {
                    write!(f, "recursive type alias cycle: {name}")
                }
                TirTypeError::ClassCycle { cycle_path, .. } => {
                    write!(f, "class cycle: {cycle_path}")
                }
                TirTypeError::NonExhaustiveMatch {
                    scrutinee_type,
                    missing_cases,
                } => {
                    write!(
                        f,
                        "non-exhaustive match on `{}`; missing: {}",
                        scrutinee_type.spell(vp),
                        missing_cases.join(", ")
                    )
                }
                TirTypeError::NonExhaustiveCatchAll {
                    keyword,
                    caught_type,
                    missing_cases,
                } => {
                    write!(
                        f,
                        "non-exhaustive {keyword} on `{}`; missing: {}",
                        caught_type.spell(vp),
                        missing_cases.join(", ")
                    )
                }
                TirTypeError::UnreachableArm => write!(f, "unreachable arm"),
                TirTypeError::OrPatternBindingTypeMismatch {
                    name,
                    first_type,
                    other_type,
                } => write!(
                    f,
                    "Or-pattern alternatives bind `{}` with conflicting types: `{}` vs `{}`",
                    name,
                    first_type.spell(vp),
                    other_type.spell(vp)
                ),
                TirTypeError::GenericClassDestructureRequiresTypeArgs { class_name } => write!(
                    f,
                    "generic class destructure `{class_name} {{ ... }}` must specify type arguments"
                ),
                TirTypeError::RestSubPatternNotBinding => write!(
                    f,
                    "rest pattern `..` can only carry a binding; write `..let name` or `..let name: T[]`"
                ),
                TirTypeError::RefutablePatternInLet { context } => write!(
                    f,
                    "refutable pattern in {} binding; refutable patterns belong in `match`",
                    context.as_str()
                ),
                TirTypeError::IrrefutablePatternInIfLet => write!(
                    f,
                    "irrefutable `if let` pattern; the `else` branch is unreachable — use a plain `let` binding instead"
                ),
                TirTypeError::LetElseMustDiverge { got } => write!(
                    f,
                    "`let … else` requires a diverging else block (`return`, `throw`, `break`, or `continue`); got `{}`",
                    got.spell(vp)
                ),
                TirTypeError::IrrefutablePatternInLetElse => write!(
                    f,
                    "irrefutable `let … else` pattern; the `else` branch is unreachable — use a plain `let` binding instead"
                ),
                TirTypeError::IrrefutablePatternInWhileLet => write!(
                    f,
                    "irrefutable `while let` pattern; the loop never exits by pattern failure — use a plain `while`/`loop` instead"
                ),
                TirTypeError::DeferControlFlowEscape { keyword } => write!(
                    f,
                    "`{keyword}` cannot leave a `defer` body; only `throw` may propagate out of a defer"
                ),
                TirTypeError::LoopControlOutsideLoop { keyword, barrier } => match barrier {
                    LoopControlBarrier::NoLoop => write!(f, "`{keyword}` outside of a loop"),
                    LoopControlBarrier::Lambda => write!(
                        f,
                        "`{keyword}` cannot leave a loop from inside a lambda body"
                    ),
                    LoopControlBarrier::Template => write!(
                        f,
                        "`{keyword}` cannot leave a loop from inside a template interpolation"
                    ),
                },
                TirTypeError::LoopControlInLoopHeader { keyword, slot } => {
                    let slot = match slot {
                        LoopHeaderSlot::WhileCondition => "a `while` condition",
                        LoopHeaderSlot::WhileLetScrutinee => "a `while let` scrutinee",
                        LoopHeaderSlot::ForUpdate => "a `for` loop's update expression",
                    };
                    write!(
                        f,
                        "`{keyword}` cannot appear in {slot}; a loop is left from its body - move the `{keyword}` there"
                    )
                }
                TirTypeError::InvalidCatchBindingType { type_name } => write!(
                    f,
                    "invalid catch binding type `{type_name}`; use a concrete type instead"
                ),
                TirTypeError::ThrowsContractViolation {
                    declared,
                    extra,
                    unknown_help,
                } => {
                    write!(
                        f,
                        "declared throws is `{}`, but this function may also throw `{}`",
                        declared.spell(vp),
                        extra.spell(vp)
                    )?;
                    match unknown_help {
                        Some(help) => f.write_str(&unknown_throws_violation_help(
                            declared,
                            help,
                            &|ty: &Ty| ty.spell(vp),
                        )),
                        None => Ok(()),
                    }
                }
                TirTypeError::CallbackThrowsContractViolation {
                    callback_name,
                    declared,
                    concrete_throws,
                } => {
                    write!(
                        f,
                        "this body may throw through callback `{callback_name}`, but declared throws is `{}`. ",
                        declared.spell(vp)
                    )?;
                    if let Some(concrete_throws) = concrete_throws {
                        write!(
                            f,
                            "Add `throws {}` to the callback, catch the call, or make the callback non-throwing.",
                            concrete_throws.spell(vp)
                        )
                    } else {
                        write!(
                            f,
                            "The callback type does not say what it can throw. If `{callback_name}` is an infallible host callback, annotate it with `throws never`; otherwise catch the call or let the enclosing function declare/propagate the callback's throws."
                        )
                    }
                }
                TirTypeError::ExtraneousThrowsDeclaration { extra_types } => {
                    write!(
                        f,
                        "extraneous throws declaration: {}",
                        extra_types.join(", ")
                    )
                }
                TirTypeError::ImpreciseUnknownThrows {
                    inferred,
                    needs_declaration,
                } => match inferred {
                    None => write!(
                        f,
                        "`throws unknown` is unnecessary: BAML infers thrown types automatically, and this function does not throw. Remove the declaration; write an explicit `throws` type only to bound what may escape"
                    ),
                    Some(inferred) => {
                        let inferred = inferred.spell(vp);
                        if *needs_declaration {
                            write!(
                                f,
                                "`throws unknown` is imprecise: this function throws `{inferred}`; write `throws {inferred}`"
                            )
                        } else {
                            write!(
                                f,
                                "`throws unknown` is imprecise: this function only throws `{inferred}`. BAML infers thrown types automatically, so remove the declaration; write `throws {inferred}` only to explicitly bound what may escape"
                            )
                        }
                    }
                },
                TirTypeError::CannotInferTypeParameter { name } => {
                    write!(f, "cannot infer type parameter `{name}`")
                }
                TirTypeError::CannotInferAssociatedType { name } => {
                    write!(
                        f,
                        "cannot infer associated type `{name}`; write it on the pattern's interface"
                    )
                }
                TirTypeError::ConflictingTypeArguments {
                    name,
                    first,
                    second,
                } => {
                    write!(
                        f,
                        "cannot infer type parameter `{name}`: its arguments give it the conflicting types `{}` and `{}`; write the type argument or annotate the expected type",
                        first.spell(vp),
                        second.spell(vp)
                    )
                }
                TirTypeError::WrongNumberOfTypeArgs {
                    type_name,
                    expected,
                    got,
                } => {
                    write!(
                        f,
                        "type `{type_name}` expects {expected} type argument(s), got {got}"
                    )
                }
                TirTypeError::WrongTypeArgArity {
                    callee_name,
                    expected,
                    got,
                } => {
                    write!(
                        f,
                        "function `{callee_name}` expects {expected} type argument(s), got {got}"
                    )
                }
                TirTypeError::ScopedTypeEscapesBlock { name, .. } => {
                    let diagnostic =
                        baml_compiler_diagnostics::runtime_type::scoped_type_escapes_block(
                            name.as_str(),
                        );
                    f.write_str(diagnostic.message.as_str())
                }
                TirTypeError::TypeIsNotGeneric { type_name, kind } => {
                    write!(
                        f,
                        "{kind} `{type_name}` is not generic and cannot take type arguments"
                    )
                }
                TirTypeError::GenericFunctionValueNotSpecialized {
                    name,
                    reference,
                    had_expected_type: true,
                    generic_params,
                    binding_name,
                    function_shape,
                    annotation_example,
                    specialization_example,
                    specialization_syntax_available,
                } => write_generic_function_value_diagnostic(
                    f,
                    name,
                    reference,
                    true,
                    generic_params,
                    binding_name.as_ref(),
                    function_shape.as_deref(),
                    annotation_example.as_deref(),
                    specialization_example.as_deref(),
                    *specialization_syntax_available,
                ),
                TirTypeError::GenericFunctionValueNotSpecialized {
                    name,
                    reference,
                    had_expected_type: false,
                    generic_params,
                    binding_name,
                    function_shape,
                    annotation_example,
                    specialization_example,
                    specialization_syntax_available,
                } => write_generic_function_value_diagnostic(
                    f,
                    name,
                    reference,
                    false,
                    generic_params,
                    binding_name.as_ref(),
                    function_shape.as_deref(),
                    annotation_example.as_deref(),
                    specialization_example.as_deref(),
                    *specialization_syntax_available,
                ),
                TirTypeError::TypeParamShadowed {
                    param_name,
                    type_name,
                    owner,
                } => {
                    write!(
                        f,
                        "type parameter `{param_name}` on method shadows the same parameter on {owner} `{type_name}`. \
                    Please use a different name for the type parameter."
                    )
                }
                TirTypeError::TypeParamShadowedImplParam { param_name } => {
                    write!(
                        f,
                        "type parameter `{param_name}` on method shadows the same parameter on the enclosing `implements` block. \
                    Please use a different name for the type parameter."
                    )
                }
                TirTypeError::DuplicateGenericParam { name } => {
                    write!(
                        f,
                        "generic type parameter `{name}` is declared more than once"
                    )
                }
                TirTypeError::UnusedTypeAliasGenericParam { alias, param } => {
                    write!(
                        f,
                        "unused generic type parameter `{param}` on type alias `{alias}`"
                    )
                }
                TirTypeError::DuplicateAssociatedType { name } => {
                    write!(
                        f,
                        "associated type `{name}` is declared more than once on this interface"
                    )
                }
                TirTypeError::AssociatedTypeConflictsWithGenericParam { name } => {
                    write!(
                        f,
                        "associated type `{name}` conflicts with the interface's generic parameter of the same name. \
                    Please use a different name for one of them."
                    )
                }
                TirTypeError::CannotInferLambdaParamType { param_name } => {
                    write!(
                        f,
                        "cannot infer type of lambda parameter `{param_name}` — add a type annotation or provide context"
                    )
                }
                TirTypeError::UnnecessaryOptionalChaining { expr, base } => {
                    let suffix = &expr[base.len()..];
                    let dotted = if let Some(rest) = suffix.strip_prefix("?.(") {
                        format!("{base}({rest}")
                    } else if let Some(rest) = suffix.strip_prefix("?.[") {
                        format!("{base}[{rest}")
                    } else if let Some(rest) = suffix.strip_prefix("?.") {
                        format!("{base}.{rest}")
                    } else {
                        expr.replacen("?.", ".", 1)
                    };
                    write!(
                        f,
                        "did you mean `{dotted}`? `{expr}` is unnecessary, because `{base}` cannot be null"
                    )
                }
                TirTypeError::UnnecessaryNullCoalesce { lhs, expr } => {
                    write!(
                        f,
                        "did you mean `{lhs}`? `{expr}` is unnecessary, because `{lhs}` cannot be null"
                    )
                }
                TirTypeError::SuggestNullCoalesce { lhs, rhs } => {
                    write!(
                        f,
                        "did you mean `{lhs} ?? {rhs}`? BAML uses `??` instead of `||` for null coalescing"
                    )
                }
                TirTypeError::NullCoalesceWithNull { lhs } => {
                    write!(
                        f,
                        "did you mean `{lhs}`? `... ?? null` is unnecessary because `{lhs}` is already nullable"
                    )
                }
                TirTypeError::NullableMemberAccess { base, member, expr } => {
                    let suggested = if member.starts_with('.') {
                        format!("{base}?{member}")
                    } else {
                        format!("{base}?.{member}")
                    };
                    write!(
                        f,
                        "did you mean `{suggested}`? `{expr}` does not handle the case when `{base}` is null"
                    )
                }
                TirTypeError::TaggedTagNotAFunction { name } => write!(
                    f,
                    "`{name}` is not a function — a tagged-template tag must be a function marked `//baml:tagged_string`"
                ),
                TirTypeError::TaggedTagNotMarked { name } => write!(
                    f,
                    "`{name}` is not a tagged-string function — only functions marked `//baml:tagged_string` can be used as a tagged-template tag"
                ),
                TirTypeError::TaggedTagBadBodyParam { name } => write!(
                    f,
                    "the first parameter of tagged-string function `{name}` must be `body: (...) -> baml.TaggedString`"
                ),
                TirTypeError::InterpolatedValueMaybeNull { ty: Ty::Null } => write!(
                    f,
                    "cannot interpolate a value of type `null`; to run the expression without rendering it, end it with `;`"
                ),
                TirTypeError::InterpolatedValueMaybeNull { ty } => write!(
                    f,
                    "cannot interpolate a value of type `{}` — it may be null; coalesce with `?? \"…\"` or unwrap it first",
                    ty.spell(vp)
                ),
                TirTypeError::OutputFormatNotCalled => {
                    write!(f, "`output_format` must be called; use `output_format()`")
                }
                TirTypeError::UncalledFunctionInCondition { name, .. } => {
                    write!(f, "function `{name}` is always truthy")
                }
                TirTypeError::ConditionAlwaysConstant { ty, always_true } => {
                    let (always, never) = if *always_true {
                        ("truthy", "falsy")
                    } else {
                        ("falsy", "truthy")
                    };
                    write!(f, "this condition is always {always}")?;
                    if let Some(ty) = ty {
                        write!(
                            f,
                            ": a value of type `{}` can never be {never}",
                            ty.spell(vp)
                        )?;
                    }
                    Ok(())
                }
                TirTypeError::RoleMarkerInUntaggedTemplate { ty } => write!(
                    f,
                    "cannot interpolate `{}` into an untagged string; a role marker only starts a message when interpolated directly into a `prompt` template\nhelp: interpolate it in the `prompt` template itself (use `${{for}}` there to repeat turns), or use `.name` for the role's text",
                    ty.spell(vp)
                ),
                TirTypeError::AmbiguousInterfaceMethod {
                    class_name,
                    method_name,
                    sources,
                } => {
                    let iface_list = sources
                        .iter()
                        .map(|n| format!("`{n}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let hint = sources
                        .iter()
                        .map(|n| format!("obj.upcast<{n}>().{method_name}()"))
                        .collect::<Vec<_>>()
                        .join(" or ");
                    write!(
                        f,
                        "method `{method_name}` on class `{class_name}` is declared by \
                     multiple interfaces: {iface_list}; unqualified calls will be \
                    ambiguous — use {hint}"
                    )
                }
                TirTypeError::AmbiguousInterfaceField {
                    class_name,
                    field_name,
                    sources,
                } => {
                    let iface_list = sources
                        .iter()
                        .map(|n| format!("`{n}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let hint = sources
                        .iter()
                        .map(|n| format!("obj.upcast<{n}>().{field_name}"))
                        .collect::<Vec<_>>()
                        .join(" or ");
                    write!(
                        f,
                        "field `{field_name}` on class `{class_name}` is ambiguous because it is declared by multiple interfaces: {iface_list}; use {hint}"
                    )
                }
                TirTypeError::InterfaceFieldRequiresProjection {
                    class_name,
                    field_name,
                    interface_name,
                } => write!(
                    f,
                    "field `{field_name}` is an interface field on `{interface_name}`, not a concrete field on class `{class_name}`; use obj.upcast<{interface_name}>().{field_name}"
                ),
                TirTypeError::InterfaceFieldRequiresQualifiedConstruction {
                    field_name,
                    qualified_name,
                } => write!(
                    f,
                    "interface-qualified field `{field_name}` cannot be used in a class constructor; use class field `{qualified_name}`"
                ),
                TirTypeError::InvalidInterfaceUpcastTarget { target } => {
                    write!(
                        f,
                        "`.upcast<T>()` target must be an interface, got `{}`",
                        target.spell(vp)
                    )
                }
                TirTypeError::InterfaceMemberRequiresReceiver {
                    interface_name,
                    member_name,
                } => write!(
                    f,
                    "interface member `{member_name}` on `{interface_name}` must be accessed through a value; use value.upcast<{interface_name}>().{member_name}"
                ),
                TirTypeError::SelflessInstanceMember {
                    interface_name,
                    method_name,
                } => match interface_name {
                    Some(interface_name) => write!(
                        f,
                        "method `{method_name}` on interface `{interface_name}` has no `self` \
                     receiver, so it cannot be called on a value — qualify the type instead: \
                     `(SomeImplementor as {interface_name}).{method_name}(...)`"
                    ),
                    None => write!(
                        f,
                        "method `{method_name}` has no `self` receiver, so it cannot be called on \
                     a value — qualify the type instead: `TypeName.{method_name}(...)`"
                    ),
                },
                TirTypeError::ErasedSelfMethodValue {
                    interface_name,
                    method_name,
                    self_ty,
                } => write!(
                    f,
                    "cannot take `{interface_name}.{method_name}` as a function value with `Self` = \
                 `{}`: the implementation is only known from a receiver at each call — \
                 call the method directly, or name a concrete implementor \
                 (`(SomeImplementor as {interface_name}).{method_name}`)",
                    self_ty.spell(vp)
                ),
                TirTypeError::SelflessMethodNeedsConcreteSelf {
                    interface_name,
                    method_name,
                    self_ty,
                } => write!(
                    f,
                    "method `{method_name}` on interface `{interface_name}` has no `Self`-typed \
                 parameter to dispatch on, so `Self` must be a concrete implementor type — \
                 `{}` does not name one; write `(SomeImplementor as \
                 {interface_name}).{method_name}`",
                    self_ty.spell(vp)
                ),
                TirTypeError::InvalidSelfCallThroughInterface {
                    interface_name,
                    method_name,
                    position,
                } => {
                    let position = match position {
                        SelfCallPosition::Parameter => {
                            "more than one parameter, or nested in a parameter"
                        }
                        SelfCallPosition::OptionalParameter => {
                            "a parameter with a default, which a call may omit"
                        }
                        SelfCallPosition::NestedInReturn => {
                            "its return/throws type, nested in a container (e.g. `Self[]`)"
                        }
                    };
                    write!(
                        f,
                        "method `{method_name}` on interface `{interface_name}` uses `Self` in \
                     {position}, so it requires a concrete `Self`, not an erased one (an \
                     interface-existential or union)"
                    )
                }
                TirTypeError::DefaultOnRequiredMethod {
                    interface_name,
                    method_name,
                } => write!(
                    f,
                    "`default.{method_name}()` is invalid: method `{method_name}` on interface \
                 `{interface_name}` has no default body"
                ),
                TirTypeError::BareDefaultKeyword => write!(
                    f,
                    "`default` may only be used to call an interface default method, as \
                 `default.method(...)`"
                ),
                TirTypeError::TypeDoesNotImplementInterface {
                    value_type,
                    interface,
                } => write!(
                    f,
                    "type `{}` does not implement interface `{}`",
                    value_type.spell(vp),
                    interface.spell(vp)
                ),
                TirTypeError::BlanketBoundNotSatisfied { value_type, bound } => write!(
                    f,
                    "type `{}` does not satisfy the bound `{}` required by the blanket \
                 `implements` rule",
                    value_type.spell(vp),
                    bound.spell(vp)
                ),
                TirTypeError::AmbiguousImplementation {
                    value_type,
                    interface,
                } => write!(
                    f,
                    "type annotations needed: more than one implementation could make type \
                 `{}` implement `{}`",
                    value_type.spell(vp),
                    interface.spell(vp)
                ),
                TirTypeError::GenericBoundNotInterface { bound } => write!(
                    f,
                    "generic bound `{}` is not an interface; bounds must be interfaces",
                    bound.spell(vp)
                ),
                TirTypeError::BuiltinInterfaceNotImplementable { interface } => write!(
                    f,
                    "`{}` is a compiler builtin and cannot be implemented by hand; \
                 every function type implements it automatically",
                    interface.spell(vp)
                ),
                TirTypeError::BuiltinInterfaceNotABound { interface } => write!(
                    f,
                    "`{}` cannot be used as a generic bound; use it as a value type \
                 instead (e.g. `f: {}`)",
                    interface.spell(vp),
                    interface.spell(vp)
                ),
                TirTypeError::BoundedTypeArgNotConcrete { arg, bound } => {
                    let bound = bound
                        .iter()
                        .map(|iface| iface.to_ty().spell(vp))
                        .collect::<Vec<_>>()
                        .join(" & ");
                    write!(
                        f,
                        "type argument `{}` is not concrete; a type parameter bounded by `{bound}` \
                     requires a concrete type that implements it (a union, an interface, \
                     `unknown` or `never` has no single runtime type to dispatch on, and a \
                     literal type is a subset of its concrete type, not one)",
                        arg.spell(vp)
                    )
                }
                TirTypeError::MissingAssociatedTypeBindings { interface, missing } => {
                    let missing = missing
                        .iter()
                        .map(|name| format!("`{name}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    write!(
                        f,
                        "interface-existential type `{}` must specify its associated type(s) {missing} \
                     (only associated types with a default may be omitted; an interface *bound* \
                     `<T extends {}>` does not require them)",
                        interface.spell(vp),
                        interface.spell(vp),
                    )
                }
                TirTypeError::InterfaceProjectionBase { interface, member } => {
                    write!(
                        f,
                        "cannot project `{member}` directly off interface `{0}`: a projection's \
                     base is an implementor type, a bounded type variable, or `Self` — to name \
                     the interface explicitly, write a qualified projection \
                     (`(Base as {0}).{member}`)",
                        interface.spell(vp),
                    )
                }
                TirTypeError::AmbiguousInterfacePatternBindings {
                    interface,
                    candidates,
                } => {
                    let candidates = candidates
                        .iter()
                        .map(|ty| format!("`{}`", ty.spell(vp)))
                        .collect::<Vec<_>>()
                        .join(" and ");
                    write!(
                        f,
                        "cannot infer the associated type bindings for the bare interface pattern \
                     `{interface} {{ … }}`: the scrutinee admits {candidates}; write the bindings \
                     explicitly (`{interface}<…> {{ … }}`)",
                        interface = interface.spell(vp),
                    )
                }
                TirTypeError::MissingInterfaceMethod { interface, method } => {
                    write!(
                        f,
                        "missing implementation of method `{method}` required by interface `{}`",
                        interface.spell(vp)
                    )
                }
                TirTypeError::OutOfBodyImplementsInClassOnlyInterface {
                    interface,
                    in_class_only,
                } => {
                    if *in_class_only {
                        write!(
                            f,
                            "interface `{}` is marked `//baml:in_class_only` and can only be \
                             implemented in a class body, not out-of-body",
                            interface.spell(vp)
                        )
                    } else {
                        write!(
                            f,
                            "interface `{}` declares fields and can only be implemented in the \
                             class body, not out-of-body",
                            interface.spell(vp)
                        )
                    }
                }
                TirTypeError::RustClassImplementsCleanup { class_name } => write!(
                    f,
                    "rust class `{class_name}` cannot implement `baml.Cleanup`; use Rust `Drop` \
                     for GC teardown and a regular `close(self)` method for `defer`, or wrap it \
                     in an ordinary `class` for an async finalizer",
                ),
                TirTypeError::UnknownInterfaceMember { interface, member } => {
                    write!(
                        f,
                        "`{member}` is not a method of interface `{}`",
                        interface.spell(vp)
                    )
                }
                TirTypeError::MissingInterfaceField { interface, field } => {
                    write!(
                        f,
                        "missing field `{field}` required by interface `{}` (add a class field named \
                     `{field}` or link one with `{field} as <class_field>`)",
                        interface.spell(vp)
                    )
                }
                TirTypeError::InterfaceFieldTypeMismatch {
                    interface,
                    field,
                    expected,
                    got,
                } => {
                    write!(
                        f,
                        "field `{field}` has type {}, but interface `{}` declares it as {}",
                        got.spell(vp),
                        interface.spell(vp),
                        expected.spell(vp)
                    )
                }
                TirTypeError::InterfaceMethodSignatureMismatch {
                    interface,
                    method,
                    expected,
                    got,
                } => {
                    write!(
                        f,
                        "method `{method}` has signature {}, which does not conform to interface `{}`'s \
                     declared {}",
                        got.spell(vp),
                        interface.spell(vp),
                        expected.spell(vp)
                    )
                }
                TirTypeError::InterfaceMethodAddsGenericBound {
                    interface,
                    method,
                    param,
                    bound,
                } => {
                    write!(
                        f,
                        "method `{method}` requires `{param}: {}`, but interface `{}`'s `{method}` \
                     declares no such bound — an implementation may not add requirements the \
                     interface does not",
                        bound.to_ty().spell(vp),
                        interface.spell(vp)
                    )
                }
                TirTypeError::MissingRequiredInterface {
                    interface,
                    required,
                } => {
                    write!(
                        f,
                        "implementing `{}` also requires implementing `{}`",
                        interface.spell(vp),
                        required.to_ty().spell(vp)
                    )
                }
                TirTypeError::ImplTargetNotInterface { name } => {
                    write!(f, "`{name}` is not an interface and cannot be implemented")
                }
                TirTypeError::ImplTargetNotConcrete { target } => {
                    write!(
                        f,
                        "cannot implement an interface for {} — the target must be a single concrete \
                     type",
                        target.spell(vp)
                    )
                }
                TirTypeError::UnconstrainedImplTypeParam { name } => {
                    write!(
                        f,
                        "generic parameter `{name}` is not constrained by the `for` type or interface \
                     arguments, so it can never be inferred"
                    )
                }
                TirTypeError::ImplViolatesOrphanRule {
                    interface,
                    uncovered_param,
                } => match uncovered_param {
                    Some(param) => write!(
                        f,
                        "orphan rule: implementing the foreign interface `{}` requires a local type \
                     before the uncovered parameter `{param}`",
                        interface.spell(vp)
                    ),
                    None => write!(
                        f,
                        "orphan rule: a foreign interface `{}` can only be implemented for a local type",
                        interface.spell(vp)
                    ),
                },
                TirTypeError::UnknownInterfaceFieldLink { interface, field } => {
                    write!(
                        f,
                        "interface `{}` has no field `{field}` to link",
                        interface.spell(vp)
                    )
                }
                TirTypeError::UnknownClassFieldInInterfaceLink {
                    class,
                    interface,
                    field,
                } => {
                    write!(
                        f,
                        "class `{class}` has no field `{field}` to link for interface `{}`",
                        interface.spell(vp)
                    )
                }
                TirTypeError::DuplicateInterfaceFieldLink { interface, field } => {
                    write!(
                        f,
                        "field `{field}` of interface `{}` is linked more than once",
                        interface.spell(vp)
                    )
                }
                TirTypeError::UnknownAssociatedTypeBinding { interface, name } => {
                    write!(
                        f,
                        "unknown associated type `{name}` for interface `{}`",
                        interface.spell(vp)
                    )
                }
                TirTypeError::DuplicateAssociatedTypeBinding { interface, name } => {
                    write!(
                        f,
                        "associated type `{name}` of interface `{}` is bound more than once",
                        interface.spell(vp)
                    )
                }
                TirTypeError::MissingImplAssociatedTypeBinding { interface, name } => {
                    write!(
                        f,
                        "missing associated type binding `{name}` for interface `{}` (add `type {name} = \
                     …` to the implements block)",
                        interface.spell(vp)
                    )
                }
                TirTypeError::AssociatedTypeBindingsOnImplementsTarget { interface } => {
                    write!(
                        f,
                        "associated type bindings are not allowed on an `implements` target for `{}`; \
                     bind them inside the block with `type Name = …`",
                        interface.spell(vp)
                    )
                }
                TirTypeError::AssociatedTypeBindingViolatesBound {
                    interface,
                    name,
                    binding,
                    bound,
                } => {
                    write!(
                        f,
                        "associated type binding `{name}` = `{}` does not implement bound `{}` declared \
                     by interface `{}`",
                        binding.spell(vp),
                        bound.to_ty().spell(vp),
                        interface.spell(vp)
                    )
                }
                TirTypeError::SelfInInterfaceField { interface, field } => {
                    write!(
                        f,
                        "`Self` is not allowed in the type of interface field `{field}` on `{}`; name \
                     the interface itself for recursion",
                        interface.spell(vp)
                    )
                }
                TirTypeError::SelfInAssociatedTypeDefault {
                    interface,
                    associated_type,
                } => {
                    write!(
                        f,
                        "`Self` is not allowed in the default for associated type `{associated_type}` \
                     on `{}`: `Self` names each implementor, so it has no meaning where `{0}` is \
                     used as an interface-existential type and the implementor is hidden. Drop the \
                     default and let each `implements` block bind `{associated_type}` (uses as a \
                     bound are unaffected; uses as an interface-existential type then write \
                     `{0}<…, {associated_type} = …>`). A `Self.Assoc` projection is allowed",
                        interface.spell(vp)
                    )
                }
                TirTypeError::InterfaceRequiresNonInterface { interface, target } => {
                    write!(
                        f,
                        "interface `{}` cannot require `{}`, which is not an interface",
                        interface.spell(vp),
                        target.spell(vp)
                    )
                }
                TirTypeError::InterfaceRequiresCycle { chain } => {
                    let rendered = chain
                        .iter()
                        .map(Name::as_str)
                        .collect::<Vec<_>>()
                        .join(" → ");
                    write!(f, "interface `requires` cycle: {rendered}")
                }
                TirTypeError::AssociatedTypeDefaultViolatesBound {
                    interface,
                    name,
                    default,
                    bound,
                } => {
                    write!(
                        f,
                        "associated type default `{name}` = `{}` does not implement bound `{}` declared \
                     by interface `{}`",
                        default.spell(vp),
                        bound.to_ty().spell(vp),
                        interface.spell(vp)
                    )
                }
                TirTypeError::CyclicImplHeader => write!(
                    f,
                    "a concrete associated-type projection in an impl header is illegal here (it \
                 resolves through this impl); name the resolved type directly"
                ),
                TirTypeError::InterfaceMethodMissingThrows { interface, method } => {
                    write!(
                        f,
                        "interface method `{method}` on `{}` must declare an explicit `throws` clause",
                        interface.spell(vp)
                    )
                }
                TirTypeError::FunctionTypeMissingThrows => {
                    write!(
                        f,
                        "function type must declare an explicit `throws` clause; add `throws never` \
                     if calling it cannot throw"
                    )
                }
                TirTypeError::InitIoNotAllowed {
                    declaration,
                    sysop,
                    via,
                } => {
                    let reach = match via {
                        Some(via) => {
                            format!("reaches `{sysop}`, which performs io, through `{via}`")
                        }
                        None => format!("calls `{sysop}`, which performs io"),
                    };
                    write!(
                        f,
                        "global `{declaration}` {reach} — top-level declarations are evaluated at \
                     startup (`$init`), where io is unavailable; resolve at request time \
                     instead — e.g. `env.X`, a late-bound reference read only when the \
                     request is made"
                    )
                }
                TirTypeError::InitSuspendNotAllowed {
                    declaration,
                    operation,
                    via,
                } => {
                    let reach = match via {
                        Some(via) => format!("reaches `{operation}` through `{via}`"),
                        None => format!("uses `{operation}`"),
                    };
                    write!(
                        f,
                        "global `{declaration}` {reach} — top-level declarations are evaluated \
                     once at startup (`$init`), before anything can be scheduled or waited \
                     on; compute the value synchronously, or move the concurrent work into \
                     the function that needs it"
                    )
                }
                TirTypeError::LlmOutputMemberDropped {
                    function,
                    member,
                    no_values,
                    kept,
                } => {
                    let why = if *no_values {
                        "has no values"
                    } else {
                        "has no JSON form"
                    };
                    write!(
                        f,
                        "`{}` {why}, so the model can never return it",
                        member.spell(vp)
                    )?;
                    match kept {
                        Some(kept) => {
                            write!(f, ". `{function}` can only return `{}`", kept.spell(vp))
                        }
                        None => write!(f, ", and every call to `{function}` fails"),
                    }
                }
                TirTypeError::LlmOutputFieldAlwaysNull { field } => write!(
                    f,
                    "the model can never fill `{field}`, so it is always null. Mark it @skip if \
                     that is intended"
                ),
                TirTypeError::JsonAttributesWithOverride { name, interface } => write!(
                    f,
                    "`{name}` implements `{interface}`, so its `@json` attributes would be \
                     ignored. Remove the attributes or the override"
                ),
                TirTypeError::JsonAttributeSkipped { field } => write!(
                    f,
                    "`@skip` leaves `{field}` out of JSON, which its `@json` role needs"
                ),
                TirTypeError::JsonFallbackNoTag { class } => write!(
                    f,
                    "`{class}` has a `@json.fallback` field, so it needs a literal field to \
                     name the union's tag, such as `type: \"UNKNOWN\"`"
                ),
                TirTypeError::JsonFallbackOverlap { first, second } => write!(
                    f,
                    "no literal field tells `{}` from `{}`, so this union can't pick between \
                     them. Give one of them a literal the other doesn't have",
                    first.spell(vp),
                    second.spell(vp)
                ),
                TirTypeError::JsonRestFieldType { attribute, field } => write!(
                    f,
                    "`{attribute}` needs a `map<string, json>` field, and `{field}` is not one"
                ),
                TirTypeError::JsonRestRenamed { attribute, field } => write!(
                    f,
                    "`{field}` holds keys of the object through `{attribute}`, so it has no key \
                     for `@json.rename` to set"
                ),
                TirTypeError::JsonRestRepeated { class } => write!(
                    f,
                    "`{class}` can have only one `@json.flatten` or `@json.fallback` field"
                ),
                TirTypeError::JsonFallbackFieldNotLiteral { class, field } => write!(
                    f,
                    "`{class}` has a `@json.fallback` field, so its other fields must be \
                     literals, and `{field}` is not one"
                ),
                TirTypeError::JsonFallbackUntaggedMember { fallback, member } => write!(
                    f,
                    "`{fallback}` is this union's `@json.fallback` member, but `{}` has no \
                     literal field for its tag, so the union can't tell when an object is one. \
                     Add a literal field such as `type: \"name\"`, or remove `@json.fallback`",
                    member.spell(vp)
                ),
                TirTypeError::InitThrowNotHandled {
                    declaration,
                    thrown,
                } => {
                    write!(
                        f,
                        "global `{declaration}` can throw `{}` while it is initialized — globals \
                     are evaluated once, at startup, and an uncaught throw there stops the \
                     program from starting; if that is not intended, handle it in the \
                     initializer with `catch`",
                        thrown.spell(vp)
                    )
                }
                TirTypeError::AssignmentToGlobal { name } => {
                    write!(
                        f,
                        "cannot assign to global variable `{name}` — top-level bindings are set once, at \
                     startup, and shared by every call, so they cannot be reassigned; \
                     declare a local (`let x = {name};`) to work with a copy of the binding, \
                     or change what it holds through its fields or elements"
                    )
                }
                TirTypeError::ReturnOutsideFunctionBody { context } => match context {
                    ReturnContext::GlobalInitializer { name } => write!(
                        f,
                        "`return` is not allowed in the initializer of global `{name}` — an \
                         initializer is an expression, not a function body; its value is its \
                         last expression (move early exits into a helper function)"
                    ),
                    ReturnContext::ParameterDefault => write!(
                        f,
                        "`return` is not allowed in a parameter default — a default is an \
                         expression evaluated when the argument is omitted, not part of the \
                         function body; its value is its last expression"
                    ),
                    ReturnContext::TemplateInterpolation => write!(
                        f,
                        "`return` is not allowed in a template interpolation — the \
                         interpolation runs when the template is rendered, not as part of the \
                         enclosing function; its value is its last expression"
                    ),
                },
                TirTypeError::GlobalInitializationCycle { chain } => {
                    let first = chain.first().map(Name::as_str).unwrap_or_default();
                    let path = chain
                        .iter()
                        .map(|name| format!("`{name}`"))
                        .collect::<Vec<_>>()
                        .join(" → ");
                    write!(
                        f,
                        "initialization cycle: global `{first}` needs its own value to be \
                     initialized ({path}) — globals are initialized once, at startup, in \
                     dependency order, and no order can satisfy a cycle"
                    )
                }
            }
        })();
        written.unwrap_or_else(|never| unreachable!("writing to a String cannot fail: {never}"));
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelatedLocation<'db> {
    Expr(ExprId),
    ExprSegment(ExprId, usize),
    Stmt(StmtId),
    Param(FunctionLoc<'db>, usize),
    ClassField(ClassLoc<'db>, Name),
    Item(Definition<'db>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedNote<'db> {
    pub location: RelatedLocation<'db>,
    pub message: String,
}

impl<'db> RelatedNote<'db> {
    pub fn new(location: RelatedLocation<'db>, message: impl Into<String>) -> Self {
        Self {
            location,
            message: message.into(),
        }
    }
}

pub fn removed_reflect_spelling(name: &Name) -> Option<TirTypeError> {
    let written = name.as_str();
    let (replacement, mentions_type_keyword) = if written == "type" {
        ("reflect.Type".to_string(), true)
    } else if let Some(rest) = written.strip_prefix("type.") {
        (format!("reflect.Type.{rest}"), true)
    } else if written == "baml.reflect" {
        ("reflect".to_string(), false)
    } else {
        let rest = written.strip_prefix("baml.reflect.")?;
        (format!("reflect.{rest}"), false)
    };
    Some(TirTypeError::RemovedReflectSpelling {
        written: name.clone(),
        replacement: Name::new(replacement),
        mentions_type_keyword,
    })
}

pub fn similar_name_suggestions<'a>(
    unknown_name: &Name,
    candidates: impl IntoIterator<Item = &'a Name>,
) -> Vec<Name> {
    let needle = unknown_name.as_str().to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(f64, Name)> = candidates
        .into_iter()
        .map(|candidate| {
            let candidate_lower = candidate.as_str().to_ascii_lowercase();
            let mut score = strsim::jaro_winkler(&needle, &candidate_lower);
            if candidate_lower.starts_with(&needle) || needle.starts_with(&candidate_lower) {
                score += 0.15;
            }
            if candidate_lower.contains(&needle) || needle.contains(&candidate_lower) {
                score += 0.10;
            }
            (score.min(1.0), candidate.clone())
        })
        .filter(|(score, _)| *score >= 0.80)
        .collect();
    scored.sort_by(|(sa, na), (sb, nb)| {
        sb.partial_cmp(sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| na.as_str().cmp(nb.as_str()))
    });
    scored.into_iter().map(|(_, name)| name).take(3).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticLocation {
    Expr(ExprId),
    ExprMember(ExprId),
    ExprSegment(ExprId, usize),
    LambdaParameter(ExprId, usize),
    Stmt(StmtId),
    TypeAnnot(TypeAnnotId),
    Pat(baml_compiler2_ast::PatId),
    BodyTypeRef(baml_compiler2_hir::body_type_refs::BodyTypeRefId),
    ObjectFieldName(ExprId, ExprId),
    Span(TextRange),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TirDiagnostic<'db> {
    pub error: TirTypeError,
    pub severity: DiagnosticSeverity,
    pub primary: DiagnosticLocation,
    pub related: Vec<RelatedNote<'db>>,
}

impl<'db> TirDiagnostic<'db> {
    pub fn render(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        scope_file: SourceFile,
        source_map: Option<&AstSourceMap>,
    ) -> RenderedTirDiagnostic {
        self.render_with_body_type_refs(db, scope_file, source_map, None)
    }

    pub fn render_with_body_type_refs(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        scope_file: SourceFile,
        source_map: Option<&AstSourceMap>,
        type_ref_spans: Option<&baml_compiler2_hir::body_type_refs::BodyTypeRefSourceMap>,
    ) -> RenderedTirDiagnostic {
        let primary_range = match &self.primary {
            DiagnosticLocation::Expr(id) => {
                source_map.map(|sm| sm.expr_span(*id)).unwrap_or_default()
            }
            DiagnosticLocation::ObjectFieldName(object, value) => source_map
                .map(|sm| sm.object_field_name_span(*object, *value))
                .unwrap_or_default(),
            DiagnosticLocation::ExprMember(id) => source_map
                .map(|sm| sm.member_access_member_span(*id))
                .unwrap_or_default(),
            DiagnosticLocation::ExprSegment(id, seg_idx) => source_map
                .map(|sm| sm.path_segment_span(*id, *seg_idx))
                .unwrap_or_default(),
            DiagnosticLocation::LambdaParameter(id, parameter_index) => source_map
                .map(|sm| sm.lambda_parameter_span(*id, *parameter_index))
                .unwrap_or_default(),
            DiagnosticLocation::Stmt(id) => {
                source_map.map(|sm| sm.stmt_span(*id)).unwrap_or_default()
            }
            DiagnosticLocation::TypeAnnot(id) => source_map
                .map(|sm| sm.type_annotation_span(*id))
                .unwrap_or_default(),
            DiagnosticLocation::Pat(id) => source_map
                .map(|sm| sm.pattern_span(*id))
                .unwrap_or_default(),
            DiagnosticLocation::BodyTypeRef(id) => type_ref_spans
                .map(|spans| spans.span(*id))
                .unwrap_or_default(),
            DiagnosticLocation::Span(range) => *range,
        };

        let related: Vec<RenderedRelatedInformation> = self
            .related
            .iter()
            .filter_map(|note| {
                resolve_related_location(db, scope_file, source_map, &note.location).map(
                    |(file_id, range)| RenderedRelatedInformation {
                        file_id,
                        range,
                        message: note.message.clone(),
                    },
                )
            })
            .collect();

        RenderedTirDiagnostic {
            error: self.error.clone(),
            message: self.error.render(&Viewpoint::for_file(db, scope_file)),
            range: primary_range,
            severity: self.severity,
            related,
        }
    }
}

fn resolve_related_location<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    scope_file: SourceFile,
    source_map: Option<&AstSourceMap>,
    location: &RelatedLocation<'db>,
) -> Option<(FileId, TextRange)> {
    match location {
        RelatedLocation::Expr(id) => {
            source_map.map(|sm| (scope_file.file_id(db), sm.expr_span(*id)))
        }
        RelatedLocation::ExprSegment(id, seg_idx) => {
            source_map.map(|sm| (scope_file.file_id(db), sm.path_segment_span(*id, *seg_idx)))
        }
        RelatedLocation::Stmt(id) => {
            source_map.map(|sm| (scope_file.file_id(db), sm.stmt_span(*id)))
        }
        RelatedLocation::Param(func_loc, idx) => {
            let signature_source_map =
                baml_compiler2_hir::signature::function_signature_source_map(db, *func_loc);
            signature_source_map
                .param_spans
                .get(*idx)
                .copied()
                .map(|range| (func_loc.file(db).file_id(db), range))
        }
        RelatedLocation::ClassField(class_loc, field_name) => {
            let class_data = baml_compiler2_hir::item_data::class_data(db, *class_loc);
            let field_index = class_data
                .fields
                .iter()
                .position(|field| &field.name == field_name)?;
            let range = baml_compiler2_hir::item_data::class_source_map(db, *class_loc)
                .field_name_spans
                .get(field_index)
                .copied()?;
            Some((class_loc.file(db).file_id(db), range))
        }
        RelatedLocation::Item(Definition::Function(function)) => Some((
            function.file(db).file_id(db),
            baml_compiler2_hir::item_data::function_source_map(db, *function).name_span,
        )),
        RelatedLocation::Item(def) => {
            let file = def.file(db);
            let contributions = baml_compiler2_hir::file_symbol_contributions(db, file);
            contributions
                .types
                .iter()
                .chain(contributions.values.iter())
                .find_map(|(_, contribution)| {
                    (contribution.definition == *def)
                        .then_some((file.file_id(db), contribution.name_span))
                })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTirDiagnostic {
    pub error: TirTypeError,
    pub message: String,
    pub range: TextRange,
    pub severity: DiagnosticSeverity,
    pub related: Vec<RenderedRelatedInformation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedRelatedInformation {
    pub file_id: FileId,
    pub range: TextRange,
    pub message: String,
}

impl fmt::Display for RenderedTirDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let start = u32::from(self.range.start());
        let end = u32::from(self.range.end());
        write!(f, "{start}..{end}: {}", self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TypeCheckDiagnostics<'db> {
    pub diagnostics: Vec<TirDiagnostic<'db>>,
}

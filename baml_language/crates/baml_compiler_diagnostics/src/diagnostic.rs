use std::borrow::Cow;

use baml_base::{FileId, Span};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::message::{DiagnosticMessageHighlight, DiagnosticText};

/// The compiler phase that produced a diagnostic.
///
/// This enables grouping diagnostics by phase for display purposes
/// (e.g., in `baml_tests` snapshots).
///
/// The Borsh derives serialize the variant as a declaration-order
/// discriminant; reordering variants changes the wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, BorshSerialize, BorshDeserialize)]
pub enum DiagnosticPhase {
    #[default]
    Parse,
    Hir,
    Validation,
    Type,
}

/// Unique identifier for a diagnostic category.
///
/// The Borsh derives serialize the variant as a declaration-order
/// discriminant; reordering variants changes the wire format. A new variant is
/// therefore appended at the end, whichever group below it belongs with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum DiagnosticId {
    UnexpectedEof,
    UnexpectedToken,
    InvalidSyntax,

    TypeMismatch,
    UnknownType,
    UnknownVariable,
    InvalidOperator,
    ArgumentCountMismatch,
    NotCallable,
    NoSuchField,
    NotIndexable,
    InvalidMapKeyType,

    DuplicateName,

    DuplicateField,
    DuplicateVariant,
    DuplicateMethod,
    DuplicateBinding,
    RefutablePatternInLet,
    IrrefutablePatternInIfLet,
    LetElseMustDiverge,
    IrrefutablePatternInLetElse,
    IrrefutablePatternInWhileLet,
    DuplicateAttribute,
    UnknownAttribute,
    InvalidAttributeContext,
    /// Retired (E0017): a `generator { … }` block in a `.baml` file. Nothing
    /// produces it since the block is no longer parsed; the variant stays so
    /// later variants keep their cached discriminants.
    GeneratorBlockUnsupported,
    MissingGeneratorProperty,
    InvalidGeneratorPropertyValue,
    ReservedFieldName,
    FieldNameMatchesTypeName,

    NonExhaustiveMatch,
    UnreachableArm,
    NonExhaustiveCatch,
    UnreachableCatchArm,
    UnknownEnumVariant,

    UnreachableCode,

    MissingSemicolon,
    MissingConditionParens,
    UnmatchedDelimiter,

    MissingReturnExpression,

    InvalidConstraintSyntax,

    InvalidAttributeArg,
    UnexpectedAttributeArg,

    UnsupportedFloatLiteral,

    // Integer literal out of `int` range (E0150). No longer emitted: every
    // `int` literal that parses is in range. The code stays reserved.
    IntegerLiteralOutOfRange,

    InvalidMapArity,

    UnknownTestProperty,
    MissingTestProperty,
    TestFieldAttribute,
    UnknownFunctionInTest,

    ReservedStreamPrefix,

    AliasCycle,
    ClassCycle,

    InvalidCatchBindingType,

    ThrowsContractViolation,
    ThrowsContractExtraneous,

    LoweringError,

    /// Retired (E0098): removed language features. Nothing produces it since
    /// removed syntax gets ordinary errors; the variant stays so later variants
    /// keep their cached discriminants.
    RemovedFeature,

    NamespaceNameCollision,

    MissingName,
    UnparseableType,
    MissingConfigBlock,
    MissingConfigKey,
    MalformedAttribute,

    InvalidStringEscape,

    // E0110 is retired and not to be reused: it reported `void` outside a
    // return position, and `void` is a type like any other (BEP-079).
    WildcardTypeNotAllowed,

    UnknownInterface,
    MissingInterfaceMethod,
    DuplicateImplementsBlock,
    UnknownInterfaceMember,
    InterfaceFieldTypeMismatch,
    ConflictingInterfaceFieldTypes,
    InterfaceExtendsCycle,
    NotAnInterface,
    InterfaceMethodSignatureMismatch,
    /// Retired (E0153): an IO rust function in an `implements` block that
    /// declared its own generic parameters. Nothing produces it since a rust
    /// function may not appear in an `implements` block; the variant stays so
    /// later variants keep their cached discriminants.
    GenericSysOpMethodInInterfaceImpl,
    AmbiguousInterfaceMethod,
    InterfaceExtendsFieldConflict,
    DefaultOnRequiredMethod,
    BareDefaultKeyword,
    UnconstrainedImplTypeParam,
    SelfInInterfaceField,
    /// Bare `Self` used in an associated type's DEFAULT. `Self` is universal, so it
    /// cannot be resolved where the interface is used as an interface-existential
    /// type (the implementor is hidden).
    SelfInAssociatedTypeDefault,
    /// An `implements … for <target>` whose `for` target is not a single concrete
    /// type — a union, optional, interface ("dyn"), or `unknown`. Interfaces can
    /// only be implemented for a concrete type (or a concrete type constructor
    /// such as `T[]` / `map<K, V>`, or a blanket type parameter).
    ImplTargetNotConcrete,
    DeferControlFlowEscape,

    /// An out-of-body `implement<P..> I<args..> for T` violates the orphan rule
    /// (BEP-044, Rust's RFC 2451 "covered" rule): the interface is foreign and no
    /// type local to this package appears in `[T, args..]` before any uncovered
    /// type parameter.
    ImplViolatesOrphanRule,
    MissingInterfaceField,
    MissingRequiredInterface,
    OutOfBodyImplementsInClassOnlyInterface,
    InterfaceFieldDeclaredInImplementsBlock,
    UnknownInterfaceFieldLink,
    UnknownClassFieldInInterfaceLink,
    DuplicateInterfaceFieldLink,
    AmbiguousInterfaceField,
    OverlappingImplements,
    InterfaceRequiresNonInterface,
    GenericBoundNotInterface,
    ToStringMustImplementInterface,
    ToJsonMustImplementInterface,
    FromJsonMustImplementInterface,
    /// Retired (E0144): a class declared a `cleanup` method whose signature
    /// was not the magic-finalizer shape `cleanup(self) -> void`. Nothing
    /// produces it since `baml.Drop` replaced the magic method; the variant
    /// stays so later variants keep their cached discriminants.
    CleanupMagicMethodSignature,

    /// `baml.Array.filled(n, value)` was called with a mutable literal (`[]`,
    /// `{}`, or a class-instance literal). Every slot aliases the *same* object
    /// reference, so mutating one slot mutates all of them (Linear B-548). This
    /// is a lint (warning), not a type error.
    ArrayFilledAliasing,

    /// A function type in a position where its error type cannot be inferred
    /// (type alias, class field, `let` annotation, nested or return position)
    /// omits its `throws` clause (`TYPE_SYSTEM.md` rule 5). Only an immediate
    /// callback parameter of a function declaration may omit it (rule 4).
    FunctionTypeMissingThrows,

    /// Two or more fields of a class serialize to the same JSON key — either two
    /// fields share an `@alias`, or one field's name equals another field's
    /// `@alias`. Such a schema is unsatisfiable: an aliased field's real name is
    /// never matched, so `ctx.output_format()` renders duplicate keys and a
    /// required shadowed field can never be parsed (Linear B-615).
    DuplicateFieldAlias,

    InvalidNumericLiteral,

    BuiltinInterfaceNotImplementable,
    BuiltinInterfaceNotABound,

    /// A call whose callee resolves into a MOUNTED (source-less) dependency
    /// package. References type from the mounted interface; callables without
    /// a loc-free bytecode link contract report this diagnostic.
    MountedPackageCallUnsupported,

    /// The dotted projection shorthand (`Base.Member`) was written with the
    /// interface itself as the base (`Iterator.Element`). A projection's base
    /// is an implementor type, a bounded type variable, or `Self` — naming
    /// the interface explicitly takes a qualified projection
    /// (`(Base as Iterator).Element`). Rust's E0223 analog.
    InterfaceProjectionBase,

    EmptyEnumAtRender,
    InterfaceMethodMissingThrows,

    RuntimeEmptyUnion,

    OpenInterfaceAtRender,

    ConflictingTypeDefinitionAtRender,
    /// Retired (E0163): a top-level declaration (`$init`) could reach a
    /// yielding io sysop. Nothing produces it since the BEP-091 effect system
    /// was removed; the variant stays so later variants keep their cached
    /// discriminants.
    InitIoNotAllowed,

    NonDataTypeAtRender,
    UnspecializedReflectedGeneric,
    CannotConstructBuiltinCompanion,
    ConditionAlwaysConstant,
    /// Retired (E0168): `unreflect(value)` written anywhere other than as the
    /// whole right-hand side of a body-level `type T = …;` binding. Nothing
    /// produces it since `let type T = value;` replaced both spellings; the variant stays so later variants keep their
    /// cached discriminants.
    RuntimeTypeMustBeNamed,
    ReflectSpecializationFailed,
    TypeMustBeKnown,
    InvalidBuiltinTypeArguments,
    ScopedTypeEscapesBlock,
    RootIsReserved,
    CannotConstructOpaqueClass,
    /// Reserved (E0178): a value path into a package served from its
    /// compiled interface that names a declaration the interface does not
    /// carry. Not produced today — the interface cannot yet tell such a
    /// declaration from a misspelling, so the path reports as an unresolved
    /// name, as in source. Returns once the interface carries the names of
    /// its unexported declarations. (Landed as E0173, which
    /// `CannotConstructOpaqueClass` now uses, then held E0175, which
    /// `AmbiguousUnion` now uses: a reserved code nothing produces is the one
    /// safe to move.)
    ServedInterfaceExportsFunctionsOnly,
    InvalidRegexPattern,
    RustClassHasFields,
    AmbiguousUnion,
    /// Retired (E0177): a builtin the compiler lowers where it is called was
    /// referenced as a value. Nothing produces it since such builtins became
    /// ordinary functions; the variant stays so later variants keep their
    /// cached discriminants.
    CallSiteBuiltinValue,
    /// An assignment (`=`, `+=`, ...) targeted a top-level binding: a global
    /// variable or a client. Globals are set once, by
    /// `$init`, and every request shares them, so the binding itself is
    /// immutable; what it holds can still be changed through its fields or
    /// elements.
    AssignmentToGlobal,
    ReturnOutsideFunctionBody,
    GlobalInitializationCycle,
    /// Retired (E0182): a top-level initializer could reach `spawn` or
    /// `await`. Nothing produces it since the BEP-091 effect system was
    /// removed; the variant stays so later variants keep their cached
    /// discriminants.
    InitSuspendNotAllowed,
    /// A global variable's initializer can throw, and nothing catches it
    /// (a warning). An uncaught throw in `$init` stops the engine from being
    /// created at all.
    InitThrowNotHandled,
    /// Retired (E0184): a member of an AI function's return type could never
    /// be a model's JSON answer. AI functions were removed. The variant stays
    /// so later variants keep their cached discriminants.
    LlmOutputMemberDropped,
    /// Retired (E0185): an optional field of an AI function's output class
    /// could never be filled by a model's JSON answer. AI functions were
    /// removed. The variant stays so later variants keep their cached
    /// discriminants.
    LlmOutputFieldAlwaysNull,
    InvalidJsonAttribute,
    LoopControlOutsideLoop,
    LoopControlInLoopHeader,
    /// The operand of a `...spread` in a list literal is statically no list,
    /// or in a map literal no map (E0190). A nullable container, a union with
    /// any other member and `unknown` are all rejected: nothing is spread
    /// dynamically.
    InvalidSpreadOperand,
    RustFunctionDefault,
    RustNameReserved,
    InvalidRustCrateName,
    RustMethodCrateMismatch,
    RustClassImplementsDrop,
    InvalidFolderName,
    InvalidDefaultImpl,
    InherentMethodCollidesWithDefaultImpl,
    InvalidInlineTarget,
    RecursiveInlineFunction,
    CallSiteInlineFunctionValue,
    /// A macro that could not run, or whose result cannot be used (E0203).
    MacroError,
    /// Replacing a use of a type alias by the alias's body would build a type
    /// past the size limit (E0204).
    TypeAliasUseTooLarge,
    /// An associated type is bound to a type that never resolves, because it
    /// leads back to itself or takes too many steps (E0205).
    UnresolvableAssociatedTypeBinding,

    // Ownership and borrow-checking diagnostics (E0206+).
    // Appended at the end to preserve Borsh discriminants.
    UseAfterMove,
    UseAfterDrop,
    AssignToMovedBinding,
    MoveOfBorrowedValue,
    MoveOfPartialValue,
    MoveOfLastSelf,
    MutateThroughSharedBorrow,
    MutateFrozenField,
    ReadOfMutablyBorrowedValue,
    WriteOfBorrowedValue,
    DropOfBorrowedValue,
    MissingOwnershipMark,
    InvalidOwnershipMark,
    ViewMutFromShared,
    MutableListWithBorrow,
    OwnValueContainsBorrow,
    DropClassWithBorrow,
    DestructureDropClass,
    BorrowNamedArrayRest,
    ReturnBorrowWithoutLend,
    LendWithoutLendsClause,
    LendNotInClause,
    LendMutFromShared,
    BorrowEscapesScope,
    BorrowOfTemporary,
    DeferNeedsBinding,
    DeferInLendConflict,
    CaptureNeedsMutMark,
    ClosureKindMismatch,
    MutBorrowTypeMismatch,
    CallAnyFunctionDirectly,
    SpawnOutsideScope,
    SpawnBorrowsScopeLocal,
    GlobalSpawnBorrows,
    MutateOrMoveGlobal,
    InvalidAutoClone,
    InvalidLastModifier,
    LegacyLetInOwnershipMode,
}

impl DiagnosticId {
    pub fn code(&self) -> &'static str {
        match self {
            DiagnosticId::UnexpectedEof => "E0009",
            DiagnosticId::UnexpectedToken => "E0010",
            DiagnosticId::InvalidSyntax => "E0010",

            DiagnosticId::TypeMismatch => "E0001",
            DiagnosticId::UnknownType => "E0002",
            DiagnosticId::UnknownVariable => "E0003",
            DiagnosticId::InvalidOperator => "E0004",
            DiagnosticId::ArgumentCountMismatch => "E0005",
            DiagnosticId::NotCallable => "E0006",
            DiagnosticId::NoSuchField => "E0007",
            DiagnosticId::NotIndexable => "E0008",
            DiagnosticId::InvalidMapKeyType => "E0067",

            DiagnosticId::DuplicateName => "E0011",

            DiagnosticId::DuplicateField => "E0012",
            DiagnosticId::DuplicateVariant => "E0013",
            DiagnosticId::DuplicateMethod => "E0093",
            DiagnosticId::DuplicateBinding => "E0094",
            DiagnosticId::RefutablePatternInLet => "E0111",
            DiagnosticId::IrrefutablePatternInIfLet => "E0112",
            DiagnosticId::LetElseMustDiverge => "E0113",
            DiagnosticId::IrrefutablePatternInLetElse => "E0114",
            DiagnosticId::IrrefutablePatternInWhileLet => "E0137",
            DiagnosticId::DuplicateAttribute => "E0014",
            DiagnosticId::UnknownAttribute => "E0015",
            DiagnosticId::InvalidAttributeContext => "E0016",
            DiagnosticId::GeneratorBlockUnsupported => "E0017",
            DiagnosticId::MissingGeneratorProperty => "E0018",
            DiagnosticId::InvalidGeneratorPropertyValue => "E0019",
            DiagnosticId::ReservedFieldName => "E0020",
            DiagnosticId::FieldNameMatchesTypeName => "E0021",

            DiagnosticId::NonExhaustiveMatch => "E0062",
            DiagnosticId::UnreachableArm => "E0063",
            DiagnosticId::NonExhaustiveCatch => "E0094",
            DiagnosticId::UnreachableCatchArm => "E0095",
            DiagnosticId::UnknownEnumVariant => "E0064",

            DiagnosticId::UnreachableCode => "E0146",

            DiagnosticId::MissingSemicolon => "E0028",
            DiagnosticId::MissingConditionParens => "E0030",
            DiagnosticId::UnmatchedDelimiter => "E0031",

            DiagnosticId::MissingReturnExpression => "E0029",

            DiagnosticId::InvalidConstraintSyntax => "E0032",

            DiagnosticId::InvalidAttributeArg => "E0037",
            DiagnosticId::UnexpectedAttributeArg => "E0038",

            DiagnosticId::UnsupportedFloatLiteral => "E0033",
            DiagnosticId::IntegerLiteralOutOfRange => "E0150",

            DiagnosticId::InvalidMapArity => "E0039",

            DiagnosticId::UnknownTestProperty => "E0034",
            DiagnosticId::MissingTestProperty => "E0035",
            DiagnosticId::TestFieldAttribute => "E0036",
            DiagnosticId::UnknownFunctionInTest => "E0088",

            DiagnosticId::AliasCycle => "E0068",
            DiagnosticId::ClassCycle => "E0069",

            DiagnosticId::ReservedStreamPrefix => "E0100",

            DiagnosticId::InvalidCatchBindingType => "E0093",

            DiagnosticId::ThrowsContractViolation => "E0096",
            DiagnosticId::ThrowsContractExtraneous => "E0097",

            DiagnosticId::LoweringError => "E0089",

            DiagnosticId::RemovedFeature => "E0098",

            DiagnosticId::NamespaceNameCollision => "E0099",

            DiagnosticId::MissingName => "E0107",
            DiagnosticId::UnparseableType => "E0108",
            DiagnosticId::MissingConfigBlock => "E0103",
            DiagnosticId::MissingConfigKey => "E0104",
            DiagnosticId::MalformedAttribute => "E0105",

            DiagnosticId::InvalidStringEscape => "E0109",

            DiagnosticId::WildcardTypeNotAllowed => "E0147",

            DiagnosticId::UnknownInterface => "E0112",
            DiagnosticId::MissingInterfaceMethod => "E0113",
            DiagnosticId::DuplicateImplementsBlock => "E0114",
            DiagnosticId::UnknownInterfaceMember => "E0115",
            DiagnosticId::InterfaceFieldTypeMismatch => "E0116",
            DiagnosticId::ConflictingInterfaceFieldTypes => "E0117",
            DiagnosticId::InterfaceExtendsCycle => "E0118",
            DiagnosticId::NotAnInterface => "E0119",
            DiagnosticId::InterfaceMethodSignatureMismatch => "E0120",
            DiagnosticId::AmbiguousInterfaceMethod => "E0121",
            DiagnosticId::InterfaceExtendsFieldConflict => "E0122",
            DiagnosticId::DefaultOnRequiredMethod => "E0123",
            DiagnosticId::MissingInterfaceField => "E0124",
            DiagnosticId::MissingRequiredInterface => "E0125",
            DiagnosticId::OutOfBodyImplementsInClassOnlyInterface => "E0126",
            DiagnosticId::InterfaceFieldDeclaredInImplementsBlock => "E0127",
            DiagnosticId::UnknownInterfaceFieldLink => "E0128",
            DiagnosticId::UnknownClassFieldInInterfaceLink => "E0129",
            DiagnosticId::DuplicateInterfaceFieldLink => "E0130",
            DiagnosticId::AmbiguousInterfaceField => "E0131",
            DiagnosticId::OverlappingImplements => "E0132",
            DiagnosticId::InterfaceRequiresNonInterface => "E0133",
            DiagnosticId::BareDefaultKeyword => "E0134",
            DiagnosticId::UnconstrainedImplTypeParam => "E0135",
            DiagnosticId::SelfInInterfaceField => "E0136",
            // E0137 is taken by `IrrefutablePatternInWhileLet`; use the next free code.
            DiagnosticId::ImplTargetNotConcrete => "E0138",
            DiagnosticId::ImplViolatesOrphanRule => "E0139",
            DiagnosticId::ToStringMustImplementInterface => "E0140",
            DiagnosticId::SelfInAssociatedTypeDefault => "E0157",
            DiagnosticId::DeferControlFlowEscape => "E0141",
            DiagnosticId::ToJsonMustImplementInterface => "E0142",
            DiagnosticId::FromJsonMustImplementInterface => "E0143",
            DiagnosticId::CleanupMagicMethodSignature => "E0144",
            DiagnosticId::RuntimeEmptyUnion => "E0160",
            DiagnosticId::OpenInterfaceAtRender => "E0161",
            DiagnosticId::ConflictingTypeDefinitionAtRender => "E0162",
            DiagnosticId::InitIoNotAllowed => "E0163",
            DiagnosticId::NonDataTypeAtRender => "E0164",
            DiagnosticId::ConditionAlwaysConstant => "E0167",
            DiagnosticId::GenericBoundNotInterface => "E0145",
            DiagnosticId::GenericSysOpMethodInInterfaceImpl => "E0153",

            DiagnosticId::ArrayFilledAliasing => "E0148",

            DiagnosticId::DuplicateFieldAlias => "E0149",

            DiagnosticId::FunctionTypeMissingThrows => "E0151",

            DiagnosticId::InvalidNumericLiteral => "E0152",
            // E0153 is also the retired `GenericSysOpMethodInInterfaceImpl`'s
            // code; nothing reports that one any more.
            DiagnosticId::BuiltinInterfaceNotImplementable => "E0153",
            DiagnosticId::BuiltinInterfaceNotABound => "E0154",
            DiagnosticId::InterfaceProjectionBase => "E0156",
            DiagnosticId::MountedPackageCallUnsupported => "E0158",
            DiagnosticId::EmptyEnumAtRender => "E0159",
            // E0164 is owned by the non-data output-format diagnostic in #4470.
            DiagnosticId::UnspecializedReflectedGeneric => "E0165",
            DiagnosticId::CannotConstructBuiltinCompanion => "E0166",
            // E0167 is owned by the always-constant-condition lint in #4498.
            DiagnosticId::RuntimeTypeMustBeNamed => "E0168",
            DiagnosticId::ReflectSpecializationFailed => "E0169",
            DiagnosticId::InterfaceMethodMissingThrows => "E0170",
            DiagnosticId::InvalidRegexPattern => "E0174",
            DiagnosticId::AmbiguousUnion => "E0175",
            DiagnosticId::TypeMustBeKnown => "E0155",
            DiagnosticId::InvalidBuiltinTypeArguments => "E0171",
            DiagnosticId::ScopedTypeEscapesBlock => "E0172",
            DiagnosticId::CannotConstructOpaqueClass => "E0173",
            DiagnosticId::RootIsReserved => "E0176",
            DiagnosticId::ServedInterfaceExportsFunctionsOnly => "E0178",
            DiagnosticId::CallSiteBuiltinValue => "E0177",
            DiagnosticId::AssignmentToGlobal => "E0179",
            DiagnosticId::ReturnOutsideFunctionBody => "E0180",
            DiagnosticId::GlobalInitializationCycle => "E0181",
            DiagnosticId::InitSuspendNotAllowed => "E0182",
            DiagnosticId::InitThrowNotHandled => "E0183",
            DiagnosticId::LlmOutputMemberDropped => "E0184",
            DiagnosticId::LlmOutputFieldAlwaysNull => "E0185",
            DiagnosticId::InvalidJsonAttribute => "E0186",
            DiagnosticId::LoopControlOutsideLoop => "E0187",
            DiagnosticId::LoopControlInLoopHeader => "E0188",
            DiagnosticId::RustClassHasFields => "E0189",
            DiagnosticId::InvalidSpreadOperand => "E0190",
            DiagnosticId::RustFunctionDefault => "E0191",
            DiagnosticId::RustNameReserved => "E0192",
            DiagnosticId::InvalidRustCrateName => "E0193",
            DiagnosticId::RustMethodCrateMismatch => "E0194",
            DiagnosticId::RustClassImplementsDrop => "E0196",
            DiagnosticId::InvalidFolderName => "E0197",
            DiagnosticId::InvalidDefaultImpl => "E0198",
            DiagnosticId::InherentMethodCollidesWithDefaultImpl => "E0199",
            DiagnosticId::InvalidInlineTarget => "E0200",
            DiagnosticId::RecursiveInlineFunction => "E0201",
            DiagnosticId::CallSiteInlineFunctionValue => "E0202",
            DiagnosticId::MacroError => "E0203",
            DiagnosticId::TypeAliasUseTooLarge => "E0204",
            DiagnosticId::UnresolvableAssociatedTypeBinding => "E0205",
            DiagnosticId::UseAfterMove => "E0206",
            DiagnosticId::UseAfterDrop => "E0207",
            DiagnosticId::AssignToMovedBinding => "E0208",
            DiagnosticId::MoveOfBorrowedValue => "E0209",
            DiagnosticId::MoveOfPartialValue => "E0210",
            DiagnosticId::MoveOfLastSelf => "E0211",
            DiagnosticId::MutateThroughSharedBorrow => "E0212",
            DiagnosticId::MutateFrozenField => "E0213",
            DiagnosticId::ReadOfMutablyBorrowedValue => "E0214",
            DiagnosticId::WriteOfBorrowedValue => "E0215",
            DiagnosticId::DropOfBorrowedValue => "E0216",
            DiagnosticId::MissingOwnershipMark => "E0217",
            DiagnosticId::InvalidOwnershipMark => "E0218",
            DiagnosticId::ViewMutFromShared => "E0219",
            DiagnosticId::MutableListWithBorrow => "E0220",
            DiagnosticId::OwnValueContainsBorrow => "E0221",
            DiagnosticId::DropClassWithBorrow => "E0222",
            DiagnosticId::DestructureDropClass => "E0223",
            DiagnosticId::BorrowNamedArrayRest => "E0224",
            DiagnosticId::ReturnBorrowWithoutLend => "E0225",
            DiagnosticId::LendWithoutLendsClause => "E0226",
            DiagnosticId::LendNotInClause => "E0227",
            DiagnosticId::LendMutFromShared => "E0228",
            DiagnosticId::BorrowEscapesScope => "E0230",
            DiagnosticId::BorrowOfTemporary => "E0231",
            DiagnosticId::DeferNeedsBinding => "E0232",
            DiagnosticId::DeferInLendConflict => "E0233",
            DiagnosticId::CaptureNeedsMutMark => "E0234",
            DiagnosticId::ClosureKindMismatch => "E0235",
            DiagnosticId::MutBorrowTypeMismatch => "E0236",
            DiagnosticId::CallAnyFunctionDirectly => "E0237",
            DiagnosticId::SpawnOutsideScope => "E0238",
            DiagnosticId::SpawnBorrowsScopeLocal => "E0239",
            DiagnosticId::GlobalSpawnBorrows => "E0240",
            DiagnosticId::MutateOrMoveGlobal => "E0241",
            DiagnosticId::InvalidAutoClone => "E0242",
            DiagnosticId::InvalidLastModifier => "E0243",
            DiagnosticId::LegacyLetInOwnershipMode => "E0244",
        }
    }
}

/// Severity level of a diagnostic.
///
/// The Borsh derives serialize the variant as a declaration-order
/// discriminant; reordering variants changes the wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    pub span: Span,
    pub message: Option<String>,
    pub message_highlights: Vec<DiagnosticMessageHighlight>,
    pub is_primary: bool,
}

impl Annotation {
    pub fn primary(span: Span, message: impl Into<DiagnosticText>) -> Self {
        let (message, message_highlights) = message.into().into_parts();
        Self {
            span,
            message: Some(message),
            message_highlights,
            is_primary: true,
        }
    }

    pub fn primary_span(span: Span) -> Self {
        Self {
            span,
            message: None,
            message_highlights: Vec::new(),
            is_primary: true,
        }
    }

    pub fn secondary(span: Span, message: impl Into<DiagnosticText>) -> Self {
        let (message, message_highlights) = message.into().into_parts();
        Self {
            span,
            message: Some(message),
            message_highlights,
            is_primary: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedInfo {
    pub span: Span,
    pub message: String,
    pub message_highlights: Vec<DiagnosticMessageHighlight>,
    pub file_path: Option<String>,
}

impl RelatedInfo {
    pub fn new(span: Span, message: impl Into<DiagnosticText>) -> Self {
        let (message, message_highlights) = message.into().into_parts();
        Self {
            span,
            message,
            message_highlights,
            file_path: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub id: DiagnosticId,
    pub severity: Severity,
    pub message: String,
    pub message_highlights: Vec<DiagnosticMessageHighlight>,
    pub annotations: Vec<Annotation>,
    pub related_info: Vec<RelatedInfo>,
    pub phase: DiagnosticPhase,
}

impl Diagnostic {
    pub fn new(id: DiagnosticId, severity: Severity, message: impl Into<DiagnosticText>) -> Self {
        let (message, message_highlights) = message.into().into_parts();
        Self {
            id,
            severity,
            message,
            message_highlights,
            annotations: Vec::new(),
            related_info: Vec::new(),
            phase: DiagnosticPhase::default(),
        }
    }

    pub fn error(id: DiagnosticId, message: impl Into<DiagnosticText>) -> Self {
        Self::new(id, Severity::Error, message)
    }

    pub fn warning(id: DiagnosticId, message: impl Into<DiagnosticText>) -> Self {
        Self::new(id, Severity::Warning, message)
    }

    #[must_use]
    pub fn with_phase(mut self, phase: DiagnosticPhase) -> Self {
        self.phase = phase;
        self
    }

    #[must_use]
    pub fn with_primary(mut self, span: Span, message: impl Into<DiagnosticText>) -> Self {
        self.annotations.push(Annotation::primary(span, message));
        self
    }

    #[must_use]
    pub fn with_primary_span(mut self, span: Span) -> Self {
        self.annotations.push(Annotation::primary_span(span));
        self
    }

    #[must_use]
    pub fn with_secondary(mut self, span: Span, message: impl Into<DiagnosticText>) -> Self {
        self.annotations.push(Annotation::secondary(span, message));
        self
    }

    #[must_use]
    pub fn with_related(mut self, span: Span, message: impl Into<DiagnosticText>) -> Self {
        self.related_info.push(RelatedInfo::new(span, message));
        self
    }

    pub fn code(&self) -> &'static str {
        self.id.code()
    }

    pub fn primary_span(&self) -> Option<Span> {
        self.annotations
            .iter()
            .find(|a| a.is_primary)
            .map(|a| a.span)
    }

    pub fn message_with_primary_label(&self) -> Cow<'_, str> {
        self.annotations
            .iter()
            .find(|annotation| annotation.is_primary)
            .and_then(|annotation| annotation.message.as_deref())
            .filter(|message| *message != self.message)
            .map_or_else(
                || Cow::Borrowed(self.message.as_str()),
                |message| Cow::Owned(format!("{}: {message}", self.message)),
            )
    }

    pub fn file_id(&self) -> Option<FileId> {
        self.primary_span().map(|s| s.file_id)
    }
}

pub trait ToDiagnostic {
    fn to_diagnostic(&self) -> Diagnostic;
}

#[cfg(test)]
mod tests {
    use text_size::TextRange;

    use super::*;

    fn test_span() -> Span {
        Span {
            file_id: FileId::new(0),
            range: TextRange::new(0.into(), 10.into()),
        }
    }

    #[test]
    fn test_diagnostic_builder() {
        let diag = Diagnostic::error(DiagnosticId::TypeMismatch, "Expected int, found string")
            .with_primary_span(test_span());

        assert_eq!(diag.severity, Severity::Error);
        assert_eq!(diag.code(), "E0001");
        assert_eq!(diag.message, "Expected int, found string");
        assert_eq!(diag.annotations.len(), 1);
        assert!(diag.annotations[0].is_primary);
    }

    #[test]
    fn test_diagnostic_with_related() {
        let first_span = test_span();
        let second_span = Span {
            file_id: FileId::new(1),
            range: TextRange::new(20.into(), 30.into()),
        };

        let diag = Diagnostic::error(DiagnosticId::DuplicateName, "Duplicate class 'Foo'")
            .with_primary_span(second_span)
            .with_related(first_span, "First defined here");

        assert_eq!(diag.related_info.len(), 1);
        assert_eq!(diag.related_info[0].message, "First defined here");
    }

    #[test]
    fn message_with_primary_label_preserves_span_detail() {
        let diag = Diagnostic::error(DiagnosticId::TypeMismatch, "mismatched types")
            .with_primary(test_span(), "expected `int`, found `string`");

        assert_eq!(
            diag.message_with_primary_label(),
            "mismatched types: expected `int`, found `string`"
        );
    }

    #[test]
    fn test_all_error_codes() {
        let ids = vec![
            DiagnosticId::TypeMismatch,
            DiagnosticId::UnknownType,
            DiagnosticId::UnknownVariable,
            DiagnosticId::InvalidOperator,
            DiagnosticId::ArgumentCountMismatch,
            DiagnosticId::NotCallable,
            DiagnosticId::NoSuchField,
            DiagnosticId::NotIndexable,
            DiagnosticId::UnexpectedEof,
            DiagnosticId::UnexpectedToken,
            DiagnosticId::DuplicateName,
            DiagnosticId::LoweringError,
            DiagnosticId::RemovedFeature,
            DiagnosticId::NamespaceNameCollision,
        ];

        for id in ids {
            let code = id.code();
            assert!(code.starts_with('E'), "Code should start with E: {code}");
        }
    }

    #[test]
    fn borsh_discriminants_are_stable() {
        // Borsh serializes these fieldless enums as a declaration-order
        // discriminant (single byte). A snapshot of representative variants
        // guards against a silent reorder.
        assert_eq!(
            borsh::to_vec(&DiagnosticId::UnexpectedEof).unwrap(),
            vec![0]
        );
        assert_eq!(borsh::to_vec(&DiagnosticId::TypeMismatch).unwrap(), vec![3]);
        // A late variant, so an insertion anywhere before it is caught too:
        // new variants are appended.
        assert_eq!(
            borsh::to_vec(&DiagnosticId::ScopedTypeEscapesBlock).unwrap(),
            vec![123]
        );
        // After the retired E0184 and E0185.
        assert_eq!(
            borsh::to_vec(&DiagnosticId::InvalidJsonAttribute).unwrap(),
            vec![138]
        );
        assert_eq!(borsh::to_vec(&Severity::Error).unwrap(), vec![0]);
        assert_eq!(borsh::to_vec(&Severity::Warning).unwrap(), vec![1]);
        assert_eq!(borsh::to_vec(&DiagnosticPhase::Parse).unwrap(), vec![0]);
        assert_eq!(borsh::to_vec(&DiagnosticPhase::Type).unwrap(), vec![3]);

        for id in [
            DiagnosticId::TypeMismatch,
            DiagnosticId::DuplicateFieldAlias,
            DiagnosticId::OverlappingImplements,
        ] {
            let bytes = borsh::to_vec(&id).unwrap();
            assert_eq!(borsh::from_slice::<DiagnosticId>(&bytes).unwrap(), id);
        }
    }

    /// Every variant, recovered from the declaration-order discriminant the
    /// Borsh derive assigns. Deserializing `[i]` for ascending `i` enumerates
    /// the enum without a hand-maintained list to fall out of date.
    fn all_diagnostic_ids() -> Vec<DiagnosticId> {
        (0..=u8::MAX)
            .map_while(|byte| borsh::from_slice::<DiagnosticId>(&[byte]).ok())
            .collect()
    }

    #[test]
    fn a_code_is_shared_only_where_this_test_says_so() {
        // Two ids may map to one code only when they are the same error to a
        // reader. Everything else here is a pre-existing collision between
        // unrelated errors: two authors reached for the next free number at
        // the same time, and nothing failed. Adding a row is a decision, not
        // a formality - a new id takes a fresh code.
        const SHARED: &[(&str, &[&str])] = &[
            ("E0010", &["UnexpectedToken", "InvalidSyntax"]),
            ("E0093", &["DuplicateMethod", "InvalidCatchBindingType"]),
            ("E0094", &["DuplicateBinding", "NonExhaustiveCatch"]),
            ("E0112", &["IrrefutablePatternInIfLet", "UnknownInterface"]),
            ("E0113", &["LetElseMustDiverge", "MissingInterfaceMethod"]),
            (
                "E0114",
                &["IrrefutablePatternInLetElse", "DuplicateImplementsBlock"],
            ),
            (
                "E0153",
                &[
                    "GenericSysOpMethodInInterfaceImpl",
                    "BuiltinInterfaceNotImplementable",
                ],
            ),
        ];

        let mut by_code: std::collections::BTreeMap<&str, Vec<String>> =
            std::collections::BTreeMap::new();
        for id in all_diagnostic_ids() {
            by_code
                .entry(id.code())
                .or_default()
                .push(format!("{id:?}"));
        }
        let shared: Vec<(&str, Vec<String>)> = by_code
            .into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .collect();
        let expected: Vec<(&str, Vec<String>)> = SHARED
            .iter()
            .map(|(code, ids)| (*code, ids.iter().map(ToString::to_string).collect()))
            .collect();
        assert_eq!(
            shared, expected,
            "a diagnostic code is shared by ids this test does not list; give the new id its own code"
        );
    }
}

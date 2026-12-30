//! The body type-diagnostic vocabulary: error kinds, their messages, and
//! arena-ID-anchored diagnostics with their span resolution.
//!
//! Diagnostics are Salsa-stable (no `TextRange`): locations are stored as
//! arena IDs and map to source ranges when a diagnostic is rendered.

use std::fmt;

use baml_base::{FileId, Name, SourceFile};
use baml_compiler_diagnostics::runtime_type;
use baml_compiler2_ast::{AstSourceMap, ExprId, PatId, StmtId};
use baml_compiler2_hir::{
    body_type_refs::{BodyTypeRefId, BodyTypeRefSourceMap},
    contributions::Definition,
    loc::{ClassLoc, FunctionLoc},
};
use baml_type::{DeclName, Ty};
use text_size::TextRange;

use crate::render::{Spell, Viewpoint};

/// How a value typed by a block-scoped `let type T = …` binding would leave its
/// block (E0172); the two roads have different remedies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopedTypeEscapeKind {
    /// The block's value: it leaves only through a type that does not
    /// mention `T`, such as `unknown`.
    Value,
    /// A thrown type an inferred `throws` clause or an enclosing `catch`
    /// would publish: catch it inside the block, or name its relaxation in
    /// a declared clause.
    Thrown {
        /// The closest type free of the binding that a declared clause may
        /// name for the thrown type - what the remedy should actually say.
        /// Computed when the diagnostic is materialized, where the thrown
        /// type is final; `None` on a report that has not reached there.
        relaxation: Option<Ty>,
    },
    /// A type still being inferred would become the escaping type: an outer
    /// binding's element type, or a block value whose inference variable
    /// the block leaves undecided. The remedy is an annotation on the
    /// binding the value flows into.
    Inferred,
}

/// A form that evaluates to the unit value without the author writing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplicitUnitForm {
    /// A block with no final expression.
    BlockWithoutTail {
        /// Its last statement is an expression of the expected type,
        /// discarded by its `;`.
        discards_value: bool,
    },
    /// An `if` / `if let` with no `else`.
    IfWithoutElse,
    /// `return;`.
    BareReturn,
}

impl ImplicitUnitForm {
    /// The message, as the text before and after the expected type.
    /// `admits_unit`: the expected type admits `null`, which then has to be
    /// written.
    pub fn around_expected(self, admits_unit: bool) -> (&'static str, &'static str) {
        match (self, admits_unit) {
            // The value at hand is the likelier intent than a `null`.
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
            // Whatever the context admits, both branches have to produce it.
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

/// The literal a `...spread` is written in. Its operand must statically be
/// the same kind of container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpreadContainer {
    /// `[a, ...list]`
    List,
    /// `{ k: v, ...map }`
    Map,
}

impl SpreadContainer {
    /// `list` or `map`.
    pub fn noun(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Map => "map",
        }
    }

    /// What the operand's own type contributes to the literal, in the
    /// singular.
    pub fn contribution(self) -> &'static str {
        match self {
            Self::List => "element",
            Self::Map => "key and value",
        }
    }

    /// What to do about an operand of type `operand` that is no container
    /// of this kind, as text that continues the message. Empty when the
    /// type itself says enough.
    pub fn advice<N: Clone>(self, operand: &baml_type::Ty<N>) -> &'static str {
        use baml_type::Ty as T;
        match (self, operand) {
            // The type was still an inference variable where the spread was
            // checked, and only resolved from a later use.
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

/// Where a value was produced although only the unit type is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitContext {
    /// The final expression of a block the unit type is expected of — the
    /// body of a unit-returning function, most often.
    Block,
    /// The branch of an `if` / `if let` with no `else`, where the unit type
    /// is expected of the `if`.
    IfWithoutElse,
    /// The branch of an `if` / `if let` with no `else` whose value is used:
    /// bound to a name, say. Discarding the branch's value would leave the
    /// author with a `null` they did not ask for.
    UsedIfWithoutElse,
}

impl UnitContext {
    /// The message, as the text before and after the type that was found.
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

/// An expression context a `return` was written in: not a function body,
/// so there is nothing for it to return from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnContext {
    /// The initializer of the named source global.
    GlobalInitializer { name: Name },
    /// A parameter default, evaluated when the argument is omitted.
    ParameterDefault,
    /// A tag argument expression.
    TagArgument,
    /// A tagged template's interpolation, which runs when the template is
    /// rendered.
    TemplateInterpolation,
}

/// A slot of a loop's header: evaluated by the loop itself, so a
/// `break`/`continue` written there has no place (the body is where a loop
/// is left from).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopHeaderSlot {
    WhileCondition,
    WhileLetScrutinee,
    /// A C-style `for` loop's update expression, which also runs where a
    /// `continue` lands.
    ForUpdate,
}

/// Why a `break`/`continue` has no loop to take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopControlBarrier {
    /// No loop encloses the statement anywhere in the body.
    NoLoop,
    /// The statement is in a lambda body; the loop around the lambda cannot
    /// be left from inside it.
    Lambda,
    /// The statement is in a template interpolation, which runs as a
    /// closure when the template is rendered; the loop around the template
    /// cannot be left from inside it.
    Template,
}

/// The syntactic context an irrefutable-pattern rule fires in.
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

// ── Error kinds ──────────────────────────────────────────────────────────────

/// The subject an associated-type projection failed to resolve `member` on —
/// the "container" named by [`TirTypeError::UnknownAssociatedType`].
///
/// A projection is nominal: `member` must be declared by an interface reachable
/// from the subject. Each variant is a subject kind with its own reason the
/// member can be unknown — an interface that doesn't declare it, a concrete
/// type none of whose impls provide it, or a type variable / projected type
/// with no interface bound to search (an unbounded subject cannot be proven to
/// implement any interface, so no interface can declare the member).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssocContainer {
    /// An interface subject (an existential base, a type variable's bound, or
    /// an explicit `(base as I)` qualifier) that does not declare the member.
    Interface(DeclName),
    /// A concrete class none of whose impls' interfaces declare the member.
    Class(DeclName),
    /// A concrete enum none of whose impls' interfaces declare the member.
    Enum(DeclName),
    /// A type variable with no interface bound in scope.
    TypeVar(Name),
    /// Any other subject type (a primitive, list, map, or a projected type with
    /// no declared bound), rendered user-facing.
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

/// Where a disallowed `Self` appears in a method called through an
/// interface-existential receiver — see [`TirTypeError::InvalidSelfCallThroughInterface`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfCallPosition {
    /// `Self` in more than one parameter (the `self` receiver counts), or
    /// nested inside a parameter's type.
    Parameter,
    /// The one `Self`-typed parameter has a default: a call may omit it, so
    /// there is no argument to read `Self` from.
    OptionalParameter,
    /// `Self` nested inside an invariant constructor in the return or throws type
    /// (e.g. `-> Self[]`, `-> Box<Self>`); a bare top-level `-> Self` is allowed.
    NestedInReturn,
}

/// The kind of enclosing declaration whose type-level parameter a method's
/// generic shadows — names the declaration accurately in the
/// [`TirTypeError::TypeParamShadowed`] message ("class `X`" / "interface `X`").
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

/// A function-typed parameter that writes `throws unknown`, named by an E0096
/// whose uncovered type is `unknown`. An omitted clause on such a parameter
/// is inferred per call, so the written clause is what erases the caller's
/// error type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownThrowsParam {
    pub param: Name,
    /// The called function that declares the parameter; `None` when it is a
    /// parameter of the function the diagnostic is in.
    pub callee: Option<Name>,
}

/// What an E0096 whose uncovered type is `unknown` needs to spell its help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownThrowsHelp {
    /// The declared clause without `baml.errors.UnknownError`: the `T` of
    /// the `UnknownError.from<T>` the help suggests. `never` when the clause
    /// declares nothing else.
    pub known: Ty,
    /// The clause already lists `baml.errors.UnknownError`, which is the
    /// state right after following the help at one call and not yet at
    /// another.
    pub declares_unknown_error: bool,
    /// The function-typed parameter the `unknown` enters through, if any.
    pub param: Option<UnknownThrowsParam>,
}

/// The help lines of an E0096 whose uncovered type is `unknown`, each
/// starting with a newline. `spell` is the renderer's own type speller, so
/// this crate's `Display` and `baml_db`'s file-aware message share the
/// wording.
pub fn unknown_throws_violation_help(
    declared: &Ty,
    help: &UnknownThrowsHelp,
    spell: &dyn Fn(&Ty) -> String,
) -> String {
    // Lead with a specific error type at the source of `unknown`; the
    // `UnknownError` conversion is the fallback for code the user does not
    // control.
    let fix_at_source = match &help.param {
        Some(UnknownThrowsParam { param, callee }) => {
            let (of_callee, effect) = match callee {
                Some(callee) => (
                    format!(" of `{callee}`"),
                    format!("a call to `{callee}` throws what its argument throws"),
                ),
                None => (
                    String::new(),
                    format!("BAML infers what `{param}` throws at each call"),
                ),
            };
            format!(
                "parameter `{param}`{of_callee} is declared `throws unknown`, which hides what \
                 the function passed to it throws. Declare the specific error type it must throw \
                 instead, or remove `throws unknown` so {effect}"
            )
        }
        None => "declare a specific error type where `unknown` comes from: a function type or \
                 interface method written `throws unknown` should name the error type its \
                 implementations must throw"
            .to_string(),
    };
    let known = spell(&help.known);
    let clause_fix = if help.declares_unknown_error {
        "; the clause already lists `baml.errors.UnknownError`".to_string()
    } else if matches!(help.known, Ty::Never) {
        ", then declare `throws baml.errors.UnknownError`".to_string()
    } else {
        format!(", then declare `throws {known} | baml.errors.UnknownError`")
    };
    let removal = if matches!(declared, Ty::Never) {
        "Removing the `throws` clause".to_string()
    } else {
        format!(
            "Removing the clause, or writing `throws {} | _`,",
            spell(declared)
        )
    };
    format!(
        "\nhelp: {fix_at_source}\
         \nhelp: if the `unknown` comes from code you don't control, convert it where it enters: \
         `catch_all (e) {{ _ => throw baml.errors.UnknownError.from<{known}>(e) }}`{clause_fix}. \
         {removal} also compiles, but passes `unknown` on to callers"
    )
}

/// What went wrong — no location info, just the semantic error.
///
/// `TirTypeError` is intentionally span-free for Salsa cacheability.
/// Each error is paired with a primary `ExprId` in `TirDiagnostic`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TirTypeError {
    /// A declaration trace hook is invalid.
    InvalidTraceHook {
        message: String,
    },
    /// A `//baml:trust_me_bro` function body is not a single string literal.
    InvalidTrustMeBroBody {
        message: String,
    },
    /// Type mismatch: expected vs actual.
    TypeMismatch {
        expected: Ty,
        got: Ty,
    },
    /// A list pattern against a scrutinee none of whose values is a list:
    /// the pattern can never match.
    ListPatternNeverMatches {
        scrutinee: Ty,
    },
    /// Member not found on a known type.
    ///
    /// Reported when the base type IS resolved (known class/enum) but the
    /// member doesn't exist. Error messages are tailored by base type:
    /// - Class: "Class `X` has no member `y`"
    /// - Enum: "Enum `X` has no variant `y`"
    UnresolvedMember {
        base_type: Ty,
        member: Name,
    },
    /// A member (method or field) accessed on a union type is not reachable because
    /// the union's arms implement no *common* interface that declares it. Each arm may
    /// declare it independently (via distinct interfaces), but those are different
    /// members — the union has no single agreed-upon one.
    UnionMemberNoCommonInterface {
        union: Ty,
        member: Name,
    },
    /// A member reached through a union needs ONE type at a position where
    /// its arms bind an associated type differently. A method parameter takes
    /// one argument whichever arm the receiver holds, and a field is both
    /// read and written, so neither can be typed per arm the way a return
    /// type is. `types` are the arms' types for the offending position.
    UnionMemberAssociatedTypeConflict {
        union: Ty,
        member: Name,
        is_method: bool,
        types: Vec<Ty>,
    },
    /// A path that resolved to nothing started at an item of this namespace
    /// spelled like a package: the package is out of reach by that name.
    ItemShadowsPackage {
        name: Name,
    },
    /// Name could not be resolved at all.
    UnresolvedName {
        name: Name,
        /// "Did you mean" candidates, each a fully qualified `root.…` path.
        suggestions: Box<[Name]>,
    },
    /// A value name was written bare in a generic slot. A runtime type is
    /// lifted into a type position only by a `let type T = value;` binding;
    /// the slot then names `T`.
    ComputedGenericArgumentRequiresLetType {
        name: Name,
    },
    /// A `let type T extends … = …` statement has no `else` block. Its bounds
    /// are checked when it runs, so it must say what a miss does.
    BoundedLetTypeRequiresElse {
        name: Name,
    },
    /// A `let type` operand is a class builder's pending type, which is not a
    /// type until the builder is built.
    LetTypePendingOperand,
    /// A mounted callable whose implementation is compiler-owned and has no
    /// location-free link ABI was invoked from a source-less consumer.
    MountedPackageCallUnsupported {
        path: Name,
    },
    /// An assignment target spelled as a path whose root is not a local
    /// binding - a function, an enum variant, a class - so there is no
    /// storage to write through (`mk = mk`, `Shape.Circle = Shape.Circle`).
    InvalidAssignmentTarget {
        path: Name,
    },
    /// A constant pattern argument to `baml.regex.new` does not compile.
    /// Checked here so a typo in a literal pattern is a source error rather
    /// than a throw the program has to reach to discover.
    InvalidRegexPattern {
        /// The same classification `baml.regex.Error.kind` carries at runtime.
        kind: sys_regex::ErrorKind,
        /// The engine's own one-line diagnostic.
        message: String,
        /// Codepoint offset into the pattern where the problem starts, when
        /// the engine reports one. The pattern is a decoded string literal, so
        /// this indexes the pattern, not the source line.
        offset: Option<usize>,
    },
    /// A shorthand property (`{ name }`) could not resolve its implicit value.
    /// Suggestions are in-scope values with similar names; the diagnostic
    /// renders them as explicit `name: suggestion` mappings.
    UnresolvedPropertyShorthand {
        name: Name,
        suggestions: Vec<Name>,
    },
    /// A class constructor shorthand property resolves as a value but its name
    /// is not an exact class-field match.
    UnknownClassPropertyShorthand {
        class_name: DeclName,
        name: Name,
        suggestions: Vec<Name>,
    },
    /// A class constructor explicitly names a field the class does not declare.
    UnknownClassField {
        class_name: DeclName,
        field_name: Name,
        suggestions: Vec<Name>,
    },
    /// A class constructor omitted fields whose resolved types do not admit
    /// `null`. A field whose type admits `null` (`T?`, `unknown`,
    /// `baml.json.json`) may be omitted because the object representation
    /// initializes absent slots to `null`.
    MissingRequiredClassFields {
        class_name: DeclName,
        field_names: Vec<Name>,
    },
    /// Sealed reflection-kind values are VM views and cannot be constructed
    /// with an object literal.
    CannotConstructReflectionKind {
        class_name: baml_type::DeclName,
    },
    /// Builtin companion carriers (`baml.Int`, `baml.Map`, …) hold no fields
    /// and cannot be constructed with an object literal.
    CannotConstructBuiltinCompanion {
        class_name: baml_type::DeclName,
        companion: baml_type::type_kind::BuiltinCompanion,
    },
    /// A class literal for a `rust class`. Only the class's own
    /// native functions create its state.
    CannotConstructOpaqueClass {
        class_name: baml_type::DeclName,
    },
    /// A constructor head that is an alias of a type no object literal can
    /// construct (anything but a class).
    CannotConstructAlias {
        name: Name,
        denotes: baml_type::Ty,
    },
    /// A constructor head that is a type parameter or a scoped `type`
    /// binding: it shadows every item and names no class.
    ConstructedTypeParameter {
        name: Name,
    },
    /// Unreachable code after a diverging statement (return/break/continue).
    DeadCode {
        unreachable_count: usize,
    },
    /// A value was produced where only the unit type is admitted: the final
    /// expression of a block expected to be unit, the branch of an `if` with
    /// no `else`. The value would be dropped silently, so the author
    /// discards it with `;`.
    UnitExpected {
        context: UnitContext,
        found: Ty,
    },
    /// Expression is not callable (e.g. `42(1)` or `Foo(1)` where Foo is a class).
    NotCallable {
        ty: Ty,
    },
    /// Expression is not iterable (e.g. `for let i in 42 { ... }` where 42 is an int).
    NotIterable {
        ty: Ty,
    },
    /// Explicit call or method reference to `baml.Cleanup.cleanup` (E0195).
    /// Cleanup finalizers are run automatically by the garbage collector and
    /// cannot be invoked or taken as function values by user code.
    ExplicitCleanupCall,
    /// The operand of a `...spread` in a list literal is statically no list,
    /// or in a map literal no map (`[...maybe_list]` with `maybe_list: int[]?`).
    /// `ty` is the operand's type.
    InvalidSpreadOperand {
        ty: Ty,
        container: SpreadContainer,
    },
    /// A spread operand is the right kind of container, but what it holds
    /// does not fit the literal's expected type: `got` is the operand's
    /// element type (for a map, its key or value type) and `expected` the
    /// slot it was checked against.
    SpreadTypeMismatch {
        container: SpreadContainer,
        expected: Ty,
        got: Ty,
    },
    /// Expression is not indexable (e.g. `true[0]`).
    NotIndexable {
        ty: Ty,
    },
    /// A class destructuring pattern names a field the class does not declare.
    UnknownClassPatternField {
        class_name: DeclName,
        field_name: Name,
        suggestions: Vec<Name>,
    },
    /// A `map` type expression whose key type is not `string` (e.g. `map<int, V>`).
    /// Map keys are strings at runtime, so the key type must denote `string` or a
    /// subset of it.
    InvalidMapKeyType {
        key: Ty,
    },
    /// Invalid operand types for a binary operator (e.g. `true + false`).
    InvalidBinaryOp {
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    /// Ordering (`<` `<=` `>` `>=`) between two different types. Ordering is exact-type:
    /// both operands must have the same type (subtyping is not enough — only `==` spans
    /// types), so this fires even when one operand is a subtype of the other.
    OrderingDifferentTypes {
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    /// Ordering (`<` `<=` `>` `>=`) on a common type that does not implement
    /// `baml.ops.Compare`, so no ordering is defined for it.
    OrderingRequiresCompare {
        op: baml_compiler2_ast::BinaryOp,
        ty: Ty,
    },
    /// An equality (`==` / `!=`) whose operand types are provably disjoint — no
    /// value of one can ever equal a value of the other — so the result is a
    /// constant (`==` always `false`, `!=` always `true`). A warning, not an
    /// error: the comparison is valid, just pointless.
    ComparisonAlwaysDisjoint {
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    /// Invalid operand type for a unary operator (e.g. `-"hello"`).
    InvalidUnaryOp {
        op: baml_compiler2_ast::UnaryOp,
        operand: Ty,
    },
    /// A type name in a type annotation could not be resolved.
    UnresolvedType {
        name: Name,
        /// "Did you mean" candidates, each a fully qualified `root.…` path.
        suggestions: Box<[Name]>,
    },
    /// An associated-type projection's explicit `as X` qualifier resolved to a
    /// non-interface type (a class, alias, etc.). The qualifier must name an
    /// interface; without one the projection cannot be resolved, so it must not
    /// silently fall back to an unqualified projection.
    NonInterfaceProjectionQualifier,
    /// A type-inference placeholder `_` (a `TypeExprKind::Infer` wildcard) could not have its
    /// type inferred — inference for `_` is unavailable, so the type must be written explicitly.
    /// Lowered to `Ty::Error` so it never reaches the canonical normalizer, which treats
    /// the inference hole as `unreachable!`.
    CannotInferType,
    /// A `_` in the subject of an associated-type projection
    /// (`(Box<_> as I).Item`): the subject decides which interface declares
    /// the member, so it cannot be left for inference.
    WildcardInProjectionSubject,
    /// An ordinary inference variable remained unresolved at writeback.
    TypeMustBeKnown {
        full_type: Ty,
    },
    /// A member was accessed on a value whose type was still being inferred.
    /// Member lookup needs the receiver's structure at that point; resolving
    /// the variable later cannot retroactively choose the member.
    ReceiverTypeMustBeKnown {
        member: Name,
    },
    /// An associated-type projection references `member`, but the subject it
    /// projects through does not declare (or cannot declare) it as an
    /// associated type.
    ///
    /// Interfaces do not inherit associated types through `requires` (it is a
    /// bound, not inheritance), so a member declared on a *required* interface
    /// must be projected through that interface directly: `(Foo as Iterator).Item`,
    /// not `(Foo as RequiresIterator).Item`.
    UnknownAssociatedType {
        member: Name,
        container: AssocContainer,
    },
    /// An unqualified associated-type projection `Base.member` matches more than
    /// one interface that declares `member`; it must be disambiguated with an
    /// explicit `(Base as Interface).member` qualifier.
    AmbiguousAssociatedTypeProjection {
        member: Name,
        candidates: Vec<DeclName>,
    },
    /// Wrong number of arguments in a function call.
    ArgumentCountMismatch {
        expected: usize,
        got: usize,
    },
    /// A positional argument appeared after a named argument in the same call.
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
    /// A named argument was supplied more than once.
    DuplicateNamedArgument {
        name: Name,
    },
    /// A call supplied a named argument that is not present in the callable type.
    UnknownNamedArgument {
        name: Name,
    },
    /// Native and compiler-only calls do not expose a traceable invocation.
    TraceUnsupportedCall,
    /// A defaulted parameter was supplied positionally instead of by name.
    DefaultedParamPassedPositionally {
        name: Name,
    },
    /// A required parameter was omitted.
    MissingRequiredArgument {
        name: Name,
    },
    /// A required parameter appeared after a defaulted parameter in a declaration.
    RequiredParamAfterDefault {
        name: Name,
    },
    /// The special `self` receiver cannot declare a default.
    SelfParamDefault,
    /// A `self` parameter on a function that no class, interface or
    /// `implements` block owns: there is no receiver type for it to take.
    SelfParamOutsideMethod,
    /// A default expression referenced a later parameter from the same signature.
    DefaultParamForwardReference {
        param: Name,
        referenced: Name,
    },
    /// An implicit unit — a block with no final expression, an `if` with no
    /// `else`, a bare `return;` — stands where a type other than the unit
    /// type is expected. `null <: int?` does not admit it: the value the
    /// author left out must be written.
    ImplicitUnit {
        form: ImplicitUnitForm,
        expected: Ty,
        /// `expected` admits `null`.
        admits_unit: bool,
    },
    /// Type alias participates in an invalid (unguarded) cycle.
    ///
    /// Examples: `type A = A`, `type A = B; type B = A`.
    /// Valid recursion through containers (`type JSON = string | JSON[]`) does NOT
    /// trigger this — only cycles with no base case.
    AliasCycle {
        name: Name,
    },
    /// `match` is missing arms for one or more values.
    NonExhaustiveMatch {
        scrutinee_type: Ty,
        missing_cases: Vec<String>,
    },
    /// A `catch_all` / `catch_all_panics` clause is missing arms for one or
    /// more caught throw types (or, for `catch_all_panics`, panics).
    NonExhaustiveCatchAll {
        /// The clause keyword: `catch_all` or `catch_all_panics`.
        keyword: &'static str,
        caught_type: Ty,
        missing_cases: Vec<String>,
    },
    /// A `match`/`catch` arm can never execute because previous arms are exhaustive.
    UnreachableArm,
    /// Or-pattern alternatives bind the same name with conflicting narrow
    /// types. HIR already ensures the *names* line up across branches; this
    /// is the type-level counterpart.
    OrPatternBindingTypeMismatch {
        name: Name,
        first_type: Ty,
        other_type: Ty,
    },
    /// A generic class destructure with fields must write its type arguments
    /// directly on the class pattern, e.g. `Box<int> { value }`.
    GenericClassDestructureRequiresTypeArgs {
        class_name: Name,
    },
    /// A rest pattern (`..`) carries a sub-pattern that is not binding-shaped.
    /// Allowed: `..let r`, `.._`, bind chains, and a terminal `: T` ascription
    /// link. Rejected: bare type patterns, structural destructures, and
    /// or-patterns — see `lower_array_pat` for why each is blocked and what
    /// expanding the set would take.
    RestSubPatternNotBinding,
    /// A `let` statement or `for-let` binding uses a pattern that can fail
    /// for values of the type flowing into it.
    RefutablePatternInLet {
        context: IrrefutableContextKind,
    },
    /// `let … else { … }` whose else block does not have type `Ty::Never`.
    /// The else branch must diverge — return, throw, break, continue, or
    /// loop forever — so that fall-through past the binding cannot occur.
    LetElseMustDiverge {
        got: Ty,
    },
    /// `return`/`break`/`continue` inside a `defer` body that would escape the
    /// defer (BEP-042). Only `throw` may leave a defer. `keyword` is the
    /// offending control-flow keyword.
    DeferControlFlowEscape {
        keyword: &'static str,
    },
    /// `break`/`continue` that no loop can take: `barrier` is what stands
    /// between the statement and any loop.
    LoopControlOutsideLoop {
        keyword: &'static str,
        barrier: LoopControlBarrier,
    },
    /// A `break`/`continue` written in a loop's header rather than its body.
    LoopControlInLoopHeader {
        keyword: &'static str,
        slot: LoopHeaderSlot,
    },
    /// Inferred escaping throws are not covered by the declared throws contract.
    ThrowsContractViolation {
        declared: Ty,
        /// What the body may throw beyond the clause, as ONE type so the
        /// renderer parenthesizes what needs it.
        extra: Ty,
        /// `Some` exactly when `extra` is or includes `unknown`: what the
        /// message's help lines are spelled from.
        unknown_help: Option<UnknownThrowsHelp>,
    },
    /// Inferred escaping throws are explainable through a single callback path.
    CallbackThrowsContractViolation {
        callback_name: Name,
        declared: Ty,
        concrete_throws: Option<Ty>,
    },
    /// Declared throws contains extra types that never escape.
    ExtraneousThrowsDeclaration {
        extra_types: Vec<String>,
    },
    /// An `unknown`-containing throws contract without an escaping value typed
    /// `unknown`.
    ImpreciseUnknownThrows {
        /// What the function actually throws, as ONE type so the renderer
        /// parenthesizes what needs it - this message asks the author to
        /// write what it prints. `None` when it throws nothing.
        inferred: Option<Ty>,
        /// The clause must stay (a member is a scoped thrown type's
        /// relaxation); only its spelling is wrong.
        needs_declaration: bool,
    },
    /// A type parameter could not be inferred at a call site.
    CannotInferTypeParameter {
        name: Name,
    },
    /// An interface pattern's instantiation leaves the associated type
    /// `name` unpinned, and nothing else determines it.
    CannotInferAssociatedType {
        name: Name,
    },
    /// A type parameter's arguments give it types with no common candidate
    /// (`pick(1, "s")` for `pick<T>(a: T, b: T)`), and nothing else - an
    /// expected type - decides between them. Two of the conflicting types
    /// are named.
    ConflictingTypeArguments {
        name: Name,
        first: Ty,
        second: Ty,
    },
    /// A method's generic type parameter shadows a generic parameter of the
    /// enclosing class or interface.
    TypeParamShadowed {
        param_name: Name,
        type_name: Name,
        owner: ShadowedParamOwner,
    },
    /// A method's generic type parameter shadows a generic parameter declared on
    /// the enclosing `implements` block.
    TypeParamShadowedImplParam {
        param_name: Name,
    },
    /// A generic type parameter declared more than once in the same parameter list.
    DuplicateGenericParam {
        name: Name,
    },
    /// A generic type parameter on a type alias never appears in its RHS.
    UnusedTypeAliasGenericParam {
        alias: Name,
        param: Name,
    },
    /// Wrong number of type arguments for a generic class or interface.
    WrongNumberOfTypeArgs {
        type_name: Name,
        expected: usize,
        got: usize,
    },
    /// Wrong number of explicit type arguments at a function call site.
    ///
    /// E.g. `f<int>(x)` when `f` declares zero type params, or
    /// `f<int, string>(x)` when `f<T>` declares only one.
    WrongTypeArgArity {
        callee_name: Name,
        expected: usize,
        got: usize,
    },
    /// A value typed by a body-scoped `let type T = …` binding would be
    /// observable outside the block that binds `T` (E0172): the block's
    /// value, or a thrown type an inferred `throws` clause would publish.
    /// `value` is the escaping type as it mentions `T`.
    ScopedTypeEscapesBlock {
        name: Name,
        value: Ty,
        kind: ScopedTypeEscapeKind,
    },
    /// A generic function was referenced as a value without specialization
    /// (`let f = identity` where `identity<T>`). A generic function is a type
    /// constructor — it must be specialized (`identity<int>`) or have its type
    /// arguments inferable from context before it becomes a usable value.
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
    /// A lambda parameter has no type annotation and no expected type context
    /// to infer the type from.
    CannotInferLambdaParamType {
        param_name: Name,
    },
    /// `?.` used on a non-nullable type (e.g. `a?.b` where `a` is not nullable).
    UnnecessaryOptionalChaining {
        /// The full expression text (e.g. `a?.b`)
        expr: String,
        /// The base expression text (e.g. `a`)
        base: String,
    },
    /// BEP-049 §10: a backtick template was attached to a tag that resolves to
    /// something that isn't a function (so it can't be a tagged-string tag).
    TaggedTagNotAFunction {
        name: Name,
    },
    /// BEP-049 §10: the tag resolves to a function, but it lacks the
    /// `//baml:tagged_string` marker that makes it usable as a tagged-template tag.
    TaggedTagNotMarked {
        name: Name,
    },
    /// BEP-049 §10: a `//baml:tagged_string` tag's first parameter is not a
    /// well-formed `body: (...) -> baml.TaggedString` (missing / wrong name /
    /// not a lambda / lambda return type isn't `baml.TaggedString`).
    TaggedTagBadBodyParam {
        name: Name,
    },
    /// BEP-049 §11: an untagged `${expr}` interpolates a nullable value. The
    /// implicit `.to_string()` can't run on a possibly-null value; the user
    /// must coalesce (`${x ?? "…"}`) or unwrap first.
    InterpolatedValueMaybeNull {
        ty: Ty,
    },
    /// The output-format method was referenced without being called.
    OutputFormatNotCalled,
    /// An untagged `${expr}` interpolates a value whose type holds an
    /// `ai.Role`. Only a `prompt` template turns a role marker into a message
    /// boundary; an untagged string would render it as text.
    RoleMarkerInUntaggedTemplate {
        ty: Ty,
    },
    /// A condition whose truthiness is statically known. The type is included
    /// when it alone proves the result (rather than boolean composition).
    ConditionAlwaysConstant {
        ty: Option<Ty>,
        always_true: bool,
    },
    /// A function value tested without being called.
    UncalledFunctionInCondition {
        name: String,
        suggestion: Option<String>,
    },

    /// BEP-044 §"Method Disambiguation": an unqualified call resolves to
    /// a method declared by two or more interfaces — the receiver carries
    /// no information to pick one. `sources` lists every contributing
    /// interface as a namespace-qualified display string (e.g. `zoo.Animal`)
    /// so colliding same-simple-name interfaces from different namespaces are
    /// distinguishable and the suggested `upcast<…>()` fix actually compiles.
    AmbiguousInterfaceMethod {
        class_name: Name,
        method_name: Name,
        sources: Vec<String>,
        /// True when the receiver's own inherent method is one of the
        /// conflicting providers (requiring UFCS `Type.method(obj)` to pick it).
        includes_inherent: bool,
    },

    /// BEP-044 interface fields live in per-interface namespaces. A bare
    /// field access is ambiguous when multiple implemented interfaces provide
    /// the same field name and the class does not shadow it with an own field.
    AmbiguousInterfaceField {
        class_name: Name,
        field_name: Name,
        sources: Vec<Name>,
    },

    /// A concrete-typed receiver tried to access an interface field name that
    /// is only available after projecting to the interface view.
    InterfaceFieldRequiresProjection {
        class_name: Name,
        field_name: Name,
        interface_name: Name,
    },

    /// Interface-qualified field keys such as `Animal.name` are not class
    /// constructor fields. Interface fields are satisfied by class-owned fields
    /// or explicit `field as class_field` links.
    InterfaceFieldRequiresQualifiedConstruction {
        field_name: Name,
        qualified_name: Name,
    },

    /// `.upcast<T>()` is an interface projection/upcast; the target must be an
    /// interface type.
    InvalidInterfaceUpcastTarget {
        target: Ty,
    },

    /// An erased `Self` (an interface-existential or union) cannot call a
    /// method that breaks the one-`Self` rule: `Self` in more than one
    /// parameter or nested in a parameter (the concrete implementor is
    /// unknown for those arguments), or `Self` nested inside an invariant
    /// constructor in the return/throws type (`-> Self[]`, `-> Box<Self>` —
    /// the impl returns a concretely-tagged container that is NOT a subtype
    /// of the existential-tagged one; containers are invariant). A bare
    /// top-level `-> Self` is fine (it collapses covariantly). The `self`
    /// receiver is one `Self`-typed parameter like any other. Rust `dyn
    /// Trait` parity.
    InvalidSelfCallThroughInterface {
        interface_name: Name,
        method_name: Name,
        position: SelfCallPosition,
    },

    /// An interface method with NO `Self`-typed parameter referenced with an
    /// erased `Self` (an interface-existential or union). There is no value
    /// to derive a concrete implementor from — dispatch is keyed on the
    /// `Self` TYPE — and an erased type names no single impl.
    SelflessMethodNeedsConcreteSelf {
        interface_name: Name,
        method_name: Name,
        self_ty: baml_type::Ty,
    },

    /// A `self`-less interface method reached through a VALUE receiver
    /// (`f.make(5)`, `f.upcast<I>().make()`): an associated function, not an
    /// instance member — the receiver spellings pass the receiver as `self`,
    /// which the callee has no slot for. Rust's E0599 split.
    SelflessInstanceMember {
        /// The declaring interface, when statically known.
        interface_name: Option<Name>,
        method_name: Name,
    },

    /// A receiver method reified as a VALUE with an erased `Self` (an
    /// interface-existential or union). A direct call dispatches off the
    /// receiver argument, but an uncalled value has no resolution moment.
    ErasedSelfMethodValue {
        interface_name: Name,
        method_name: Name,
        self_ty: baml_type::Ty,
    },

    /// BEP-044: `value.upcast<I>()` where the concrete `value`'s type does not
    /// implement interface `I`. A clearer form of the generic type-mismatch.
    TypeDoesNotImplementInterface {
        value_type: Ty,
        /// The full interface type (with any generic args), so the diagnostic
        /// names `Cargo<int>` rather than the bare `Cargo`.
        interface: Ty,
    },
    /// BEP-044: a value almost satisfies an interface via a blanket impl, but a
    /// generic bound (`T extends Bound`) is not met. Names the failed bound.
    BlanketBoundNotSatisfied {
        value_type: Ty,
        bound: Ty,
    },
    /// More than one implementation could prove that `value_type` implements
    /// `interface`, and nothing in the program picks one (rustc's E0283).
    AmbiguousImplementation {
        value_type: Ty,
        /// The interface as far as inference determined it.
        interface: Ty,
    },
    /// BEP-044: a generic parameter's bound (`<T extends X>`) resolved to a
    /// concrete non-interface type. Generic bounds must be interfaces.
    GenericBoundNotInterface {
        bound: Ty,
    },
    /// BEP-062: an `implements` block targets a compiler-builtin interface
    /// (`reflect.AnyFunction`), whose conformance is derived by the compiler and
    /// cannot be written by hand.
    BuiltinInterfaceNotImplementable {
        interface: DeclName,
    },
    /// BEP-062: a generic parameter's bound names a compiler-builtin interface
    /// (`reflect.AnyFunction`) that is only legal as a value type (an
    /// existential), never as a bound.
    BuiltinInterfaceNotABound {
        interface: DeclName,
    },
    /// [`TYPE_SYSTEM.md` § Generics on Functions](TYPE_SYSTEM.md#generics-on-functions):
    /// an interface-bounded type parameter
    /// (`<T extends I>`) was given a non-concrete type argument (a union,
    /// interface-existential, literal, `unknown`, …). Only a concrete type has a
    /// single run-time representation, so virtual dispatch on the parameter is
    /// well-defined; a `T = A | B` would let `a.method(b)` dispatch on two
    /// different concrete types at once. Names the argument and the interface bound
    /// (a conjunction of interfaces — a non-interface bound is a separate
    /// `GenericBoundNotInterface` error, never this one).
    BoundedTypeArgNotConcrete {
        arg: Ty,
        bound: Box<[baml_type::Interface]>,
    },
    /// [`TYPE_SYSTEM.md` § Generics on Functions](TYPE_SYSTEM.md#generics-on-functions):
    /// an interface used as an **existential type** (a value's type — a parameter,
    /// return, field, or annotation) must specify every associated type, like Rust's
    /// `dyn Iterator<Item = …>` (E0191). Only associated types with a declared default
    /// may be omitted. An unpinned existential (`Iterator` instead of
    /// `Iterator<Item = int>`) is otherwise ill-formed: `Iterator` and
    /// `Iterator<Item = int>` would be mutually-incomparable types and membership would
    /// be vacuous. (Interface *bounds* — `<T extends Iterator>` — do NOT require this;
    /// they are not existentials.) Names the interface and the unpinned associated types.
    MissingAssociatedTypeBindings {
        interface: DeclName,
        missing: Vec<Name>,
    },
    /// The dotted projection shorthand (`Base.Member`) was written with the
    /// interface itself as the base (`Iterator.Element`). The base of a
    /// projection is an *implementor* — a concrete type
    /// (`ArrayIterator.Element`), a bounded type variable (`T.Element`), or
    /// `Self` inside a body — never the interface: an associated type is
    /// defined per `(interface, implementor, member)` triple, so the
    /// interface alone does not determine it (Rust's E0223). Naming the
    /// interface explicitly takes a qualified projection
    /// (`(Base as Iterator).Element`).
    InterfaceProjectionBase {
        interface: DeclName,
        member: Name,
    },
    /// An `implements` block does not provide a body for a method the interface
    /// declares as required (no default). Impl conformance (E0113).
    MissingInterfaceMethod {
        interface: DeclName,
        method: Name,
    },
    /// An interface that declares fields or is marked `//baml:in_class_only` is
    /// implemented out-of-body (`implement I for T`). Such interfaces can only be
    /// implemented inside a class body (E0126).
    OutOfBodyImplementsInClassOnlyInterface {
        interface: DeclName,
        /// True when the interface carries `//baml:in_class_only` (as opposed to
        /// only declaring fields).
        in_class_only: bool,
    },
    /// A `rust class` directly declares `implements baml.Cleanup` (E0196).
    RustClassImplementsCleanup {
        class_name: Name,
    },
    /// An `implements` block provides a method the interface neither requires nor
    /// declares as a default — so it overrides nothing. Impl conformance (E0115).
    UnknownInterfaceMember {
        interface: DeclName,
        member: Name,
    },
    /// An interface field is not satisfied by any class field — neither a same-named
    /// field nor an explicit `field as class_field` link. Impl conformance (E0124).
    MissingInterfaceField {
        interface: DeclName,
        field: Name,
    },
    /// The class field satisfying an interface field has an incompatible type — field types
    /// are invariant, so they must be equivalent. Impl conformance (E0116).
    InterfaceFieldTypeMismatch {
        interface: DeclName,
        field: Name,
        /// The interface's declared field type (realized at the impl's interface args).
        expected: Ty,
        /// The satisfying class field's type.
        got: Ty,
    },
    /// An override's signature is not a subtype of the interface's declared signature —
    /// args/kwargs are contravariant, return/throws covariant. Impl conformance (E0120).
    InterfaceMethodSignatureMismatch {
        interface: DeclName,
        method: Name,
        /// The interface's declared signature (realized at the impl's interface args).
        expected: Ty,
        /// The override's signature.
        got: Ty,
    },
    /// An override declares a generic bound on one of its type parameters that the interface
    /// method does not require — the implementation has stricter requirements than the
    /// interface (Rust's E0276), so a caller satisfying the interface could be rejected.
    InterfaceMethodAddsGenericBound {
        interface: DeclName,
        method: Name,
        param: Name,
        bound: baml_type::Interface,
    },
    /// The impl's target type does not implement an interface the implemented interface
    /// `requires` — implementing `I` requires also implementing each of `I`'s parents.
    /// `required` is the *realized* obligation (generic args and associated pins included),
    /// so a type that implements the parent at a different binding reads as what's missing
    /// (`Parent<Item = int>`, not a bare `Parent` it does implement). Impl conformance (E0125).
    MissingRequiredInterface {
        interface: DeclName,
        required: baml_type::Interface,
    },
    /// An `implements` head names a type that is not an interface (a class, enum, or alias).
    /// Impl header (E0119).
    ImplTargetNotInterface {
        name: Name,
    },
    /// An out-of-body impl's `for` target is not a single concrete impl subject — a union,
    /// optional, interface (`dyn`), literal, `unknown`, function, `Future`, … Impl header (E0138).
    ImplTargetNotConcrete {
        target: Ty,
    },
    /// An impl declares a generic parameter that its `for` type and interface arguments do not
    /// determine, so it can never be inferred at a use site. Impl header (E0135).
    UnconstrainedImplTypeParam {
        name: Name,
    },
    /// An out-of-body impl of a *foreign* interface is not anchored on a local type — the
    /// RFC-2451 covered rule (BEP-044). Impl header (E0139).
    ImplViolatesOrphanRule {
        interface: DeclName,
        /// The uncovered type parameter appearing before any local type, if that is the
        /// failure; `None` when no local type appears anywhere in the impl's inputs.
        uncovered_param: Option<Name>,
    },
    /// BEP-104: `default implements` declared outside the interface's owning package (E0139).
    DefaultImplOrphan {
        interface: DeclName,
    },
    /// BEP-104: `default implements` has an invalid header (must be single unconstrained `<T>`,
    /// target `for T`, non-generic interface) (E0198).
    InvalidDefaultImplTarget {
        interface: DeclName,
        reason: String,
    },
    /// BEP-104: `default implements` for an interface with an abstract associated type (E0198).
    DefaultImplAbstractAssociatedType {
        interface: DeclName,
        name: Name,
    },
    /// BEP-104: bare inherent method on a class collides with a directly visible
    /// `default implements` interface method (E0199).
    InherentMethodCollidesWithDefaultImpl {
        class_name: Name,
        method_name: Name,
        interface: DeclName,
    },
    /// BEP-105: `inline` on an unsupported function declaration (E0200).
    InvalidInlineTarget {
        name: Name,
        reason: String,
    },
    /// BEP-105: direct or mutual recursion cycle among `inline function`s (E0201).
    RecursiveInlineFunction {
        cycle: Vec<Name>,
    },
    /// BEP-105: bare value capture of a call-site-sensitive `inline function` (E0202).
    CallSiteInlineFunctionValue {
        name: String,
        closure_hint: String,
    },
    /// The left side of a `field as class_field` link does not name a field of the
    /// implemented interface. Field-link well-formedness (E0128).
    UnknownInterfaceFieldLink {
        interface: DeclName,
        field: Name,
    },
    /// The right side of a `field as class_field` link does not name a field of the
    /// class. Field-link well-formedness (E0129).
    UnknownClassFieldInInterfaceLink {
        class: Name,
        interface: DeclName,
        field: Name,
    },
    /// The same interface field is linked by more than one `field as class_field` link in
    /// one `implements` block. Field-link well-formedness (E0130).
    DuplicateInterfaceFieldLink {
        interface: DeclName,
        field: Name,
    },
    /// A `type Name = …` binding in an `implements` block names an associated type the
    /// interface does not declare. Assoc-binding hygiene.
    UnknownAssociatedTypeBinding {
        interface: DeclName,
        name: Name,
    },
    /// An `implements` block binds the same associated type more than once. Assoc-binding
    /// hygiene.
    DuplicateAssociatedTypeBinding {
        interface: DeclName,
        name: Name,
    },
    /// An `implements` block does not bind an associated type the interface declares with no
    /// default, so it is left undetermined. Assoc-binding hygiene. (Distinct from
    /// [`Self::MissingAssociatedTypeBindings`], which is the existential *value*-position rule.)
    MissingImplAssociatedTypeBinding {
        interface: DeclName,
        name: Name,
    },
    /// Associated type bindings were written on an `implements` *target* (`implements
    /// I<Item = …>`) instead of inside the block (`type Item = …`). Assoc-binding hygiene.
    AssociatedTypeBindingsOnImplementsTarget {
        interface: DeclName,
    },
    /// An `implements` block binds an associated type to a type that does not implement the
    /// interface's declared bound for it (`type Item extends J`) — a bound is an *implements*
    /// relation, like a generic bound. Assoc-binding hygiene.
    AssociatedTypeBindingViolatesBound {
        interface: DeclName,
        name: Name,
        /// The bound type the binding fails to implement.
        binding: Ty,
        bound: baml_type::Interface,
    },
    /// An interface's `requires` clause names a type that is not an interface (a class, enum,
    /// alias, or any structural type — the clause parses a full type expression). Only
    /// interfaces can be required, exactly as only interfaces can be generic bounds (see
    /// [`Self::GenericBoundNotInterface`]). Interface-declaration well-formedness (E0133).
    InterfaceRequiresNonInterface {
        interface: DeclName,
        target: Ty,
    },
    /// An interface's transitive `requires` graph cycles back to itself. Interface-declaration well-formedness (E0118).
    /// `chain` is the witnessing name path `[root, …, root]`.
    InterfaceRequiresCycle {
        chain: Vec<Name>,
    },
    /// An interface associated type's default does not implement its declared bound (`type Item
    /// extends J = V` where `V` does not implement `J`). Interface-declaration well-formedness.
    AssociatedTypeDefaultViolatesBound {
        interface: DeclName,
        name: Name,
        /// The default type that fails to implement the bound.
        default: Ty,
        bound: baml_type::Interface,
    },
    /// An impl header contains a concrete associated-type projection (`implement I for C.Item`, or
    /// an interface argument `I<X = C.Item>`) whose resolution enumerates this very impl set, so it
    /// cycles. The `impl_data` cycle fallback can't carry a diagnostic, so it is re-detected and
    /// reported here. Impl header.
    CyclicImplHeader,
    /// An interface method (required or default) omits its `throws` clause. Interface signatures
    /// must declare it explicitly — it is never inferred (`TYPE_SYSTEM.md` rule 1). Interface-declaration well-formedness.
    InterfaceMethodMissingThrows {
        interface: DeclName,
        method: Name,
    },
    /// A function type omits its `throws` clause in a position where the error type cannot be
    /// inferred — a type alias, class field, `let` annotation, nested or return position
    /// (`TYPE_SYSTEM.md` rule 5). Only an immediate callback parameter of a function declaration
    /// may omit it; there the compiler opens it to a synthetic effect parameter (rule 4). Lambda
    /// parameters have no generic binder to open an effect parameter on, so they must declare it
    /// explicitly.
    FunctionTypeMissingThrows,
    /// A top-level declaration's initializer can throw `thrown`, and nothing
    /// in it catches the throw. An uncaught throw in `$init` stops the engine
    /// from being created, so it must be handled where the value is made.
    InitThrowNotHandled {
        declaration: Name,
        thrown: Ty,
    },
    /// `@json` attributes on a class that provides `baml.ToJson` or
    /// `baml.FromJson`, which they would not reach.
    JsonAttributesWithOverride {
        name: Name,
        interface: String,
    },
    /// `@Path` does not resolve to any type in scope.
    UnknownTag {
        path: String,
    },
    /// `@Path` resolved to a non-class declaration.
    TagNotAClass {
        path: String,
    },
    /// `@Path` resolved to a generic class, which cannot be used as a tag.
    TagGenericClassNotAllowed {
        tag: DeclName,
    },
    /// Tag class does not implement the required position interface (`reflect.*Tag`).
    TagWrongPosition {
        tag: DeclName,
        required: &'static str,
        implemented: Vec<&'static str>,
    },
    /// Same tag class attached twice to one declaration or member.
    DuplicateTag {
        tag: DeclName,
        member: Option<Name>,
    },
    /// Tag argument expression is not a compile-time constant.
    TagArgNotConstant,
    /// `@json.flatten` or `@json.fallback` on a field that is not
    /// `map<string, json>`.
    JsonRestFieldType {
        attribute: &'static str,
        field: Name,
    },
    /// `@json.rename` on a `@json.flatten` or `@json.fallback` field, which has
    /// no key of its own.
    JsonRestRenamed {
        attribute: &'static str,
        field: Name,
    },
    /// `@skip` on a field JSON has to read: a `@json.flatten` or
    /// `@json.fallback` field, or a fallback class's tag.
    JsonAttributeSkipped {
        field: Name,
    },
    /// A class with a second `@json.flatten` or `@json.fallback` field.
    JsonRestRepeated {
        class: Name,
    },
    /// A `@json.fallback` class with a field that is not a literal.
    JsonFallbackFieldNotLiteral {
        class: Name,
        field: Name,
    },
    /// A `@json.fallback` class with no literal field to name its tag.
    JsonFallbackNoTag {
        class: Name,
    },
    /// A union with a `@json.fallback` member and a member the tag can't
    /// reach, so the fallback would take its objects or it would take every
    /// object.
    JsonFallbackUntaggedMember {
        fallback: Name,
        member: Ty,
    },
    /// A union with a `@json.fallback` member and two members no literal
    /// field tells apart.
    JsonFallbackOverlap {
        first: Ty,
        second: Ty,
    },
    /// An assignment targets a top-level binding. `$init` sets every global
    /// once and requests then share it, so the binding is immutable; only
    /// what it holds may change.
    AssignmentToGlobal {
        name: Name,
    },
    /// A `return` written in an expression that is not a function body.
    ReturnOutsideFunctionBody {
        context: ReturnContext,
    },
    /// Global variables whose initializers need each other's values: no
    /// order exists in which `$init` could evaluate them. `chain` is the
    /// cycle as written, starting and ending at the reported global, with
    /// every function it passes through (`a → helper → b → a`).
    GlobalInitializationCycle {
        chain: Vec<Name>,
    },
}

impl TirTypeError {
    /// The message, with every type spelled from `vp`.
    pub fn render(&self, vp: &Viewpoint<'_>) -> String {
        // Types, declared names and interfaces all spell the same way.
        let t = |item: &dyn Spell| item.spell(vp);
        match self {
            Self::InvalidTraceHook { message } | Self::InvalidTrustMeBroBody { message } => {
                message.clone()
            }
            Self::TypeMismatch { expected, got } => {
                format!("type mismatch: expected {}, got {}", t(expected), t(got))
            }
            Self::ListPatternNeverMatches { scrutinee } => {
                format!(
                    "a list pattern never matches a value of type `{}`",
                    t(scrutinee)
                )
            }
            Self::UnresolvedMember { base_type, member } => match base_type {
                Ty::Unknown => format!("cannot access field `{member}` on `unknown`"),
                Ty::Tuple(_) => format!(
                    "tuple `{}` has no named member `{member}`; tuple slots are numbered, such as \
                     `.0`",
                    t(base_type)
                ),
                _ => format!("type `{}` has no member `{member}`", t(base_type)),
            },
            Self::UnionMemberNoCommonInterface { union, member } => {
                if member.as_str().parse::<usize>().is_ok()
                    && let Ty::Union(members) = union
                    && members.iter().any(|member| matches!(member, Ty::Tuple(_)))
                {
                    if members.len() == 2 && members.iter().any(Ty::is_null) {
                        format!(
                            "cannot read slot `{member}` on optional tuple `{}`; use `?.{member}` \
                             or narrow away `null` first",
                            t(union)
                        )
                    } else {
                        format!(
                            "cannot read slot `{member}` through tuple union `{}`; narrow to one \
                             tuple type first",
                            t(union)
                        )
                    }
                } else {
                    format!(
                        "type `{}` has no member `{member}`: its members implement no common \
                         interface that declares `{member}`",
                        t(union)
                    )
                }
            }
            Self::UnionMemberAssociatedTypeConflict {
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
                format!(
                    "member `{member}` cannot be used on `{}`: {position} depends on an \
                     associated type its members bind differently ({}); narrow the union first",
                    t(union),
                    quoted(types.iter().map(|ty| t(ty)))
                )
            }
            Self::ItemShadowsPackage { name } => format!(
                "`{name}` is an item of this namespace, which shadows the package `{name}`: \
                 the package cannot be reached by that name from here"
            ),
            Self::UnresolvedName { name, suggestions } => {
                format!(
                    "unresolved name: {name}{}",
                    did_you_mean(suggestions.iter())
                )
            }
            Self::ComputedGenericArgumentRequiresLetType { name } => {
                runtime_type::computed_generic_argument_requires_let_type(name.as_str()).message
            }
            Self::BoundedLetTypeRequiresElse { name } => {
                runtime_type::bounded_let_type_requires_else(name.as_str()).message
            }
            Self::LetTypePendingOperand => runtime_type::let_type_pending_operand().message,
            Self::UnresolvedPropertyShorthand { name, suggestions } => format!(
                "property shorthand `{name}` requires an in-scope value named `{name}`{}",
                did_you_mean(
                    suggestions
                        .iter()
                        .map(|suggestion| format!("{name}: {suggestion}"))
                )
            ),
            Self::UnknownClassPropertyShorthand {
                class_name,
                name,
                suggestions,
            } => {
                if suggestions.is_empty() {
                    format!(
                        "property shorthand `{name}` requires class `{}` to have a field named \
                         `{name}`",
                        t(class_name)
                    )
                } else {
                    format!(
                        "class `{}` has no field `{name}` for property shorthand{}",
                        t(class_name),
                        did_you_mean(suggestions.iter().map(|field| format!("{field}: {name}")))
                    )
                }
            }
            Self::CannotConstructReflectionKind { class_name } => {
                runtime_type::cannot_construct_reflection_kind(&t(class_name)).message
            }
            Self::CannotConstructBuiltinCompanion {
                class_name,
                companion,
            } => {
                runtime_type::cannot_construct_builtin_companion(
                    &t(class_name),
                    companion.builtin,
                    companion.origin,
                    companion.carries_methods,
                )
                .message
            }
            Self::CannotConstructOpaqueClass { class_name } => format!(
                "class `{}` cannot be built with a class literal: it is a `rust class`, \
                 whose state only its own functions create",
                t(class_name)
            ),
            Self::CannotConstructAlias { name, denotes } => format!(
                "cannot construct `{name}`: it is an alias of `{}`, not a class",
                t(denotes)
            ),
            Self::ConstructedTypeParameter { name } => {
                format!("cannot construct `{name}`: it is a type parameter here, not a class")
            }
            Self::InvalidAssignmentTarget { path } => format!(
                "invalid assignment target; `{path}` is not a variable, so it cannot be \
                 assigned to"
            ),
            Self::MountedPackageCallUnsupported { path } => {
                runtime_type::mounted_package_call_unsupported(path.as_str()).message
            }
            Self::InvalidRegexPattern {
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
                    Some(offset) => format!("{headline} at character {offset}: {message}"),
                    None => format!("{headline}: {message}"),
                }
            }
            Self::DeadCode { unreachable_count } => format!(
                "unreachable code: {unreachable_count} statement(s) after diverging statement"
            ),
            Self::UnitExpected { context, found } => {
                let (before, after) = context.around_found();
                format!("{before}`{}`{after}", t(found))
            }
            Self::NotCallable { ty } => {
                format!("`{}` is not a function — it cannot be called", t(ty))
            }
            Self::NotIterable { ty } => format!("cannot iterate over type `{}`", t(ty)),
            Self::ExplicitCleanupCall => {
                "cannot explicitly call or reference `baml.Cleanup.cleanup`; cleanup finalizers \
                 are invoked automatically by the garbage collector"
                    .to_string()
            }
            Self::InvalidSpreadOperand { ty, container } => {
                let noun = container.noun();
                format!(
                    "cannot spread a value of type `{}` into a {noun}: the operand of `...` must \
                     be a {noun}{}",
                    t(ty),
                    container.advice(ty)
                )
            }
            Self::SpreadTypeMismatch {
                container,
                expected,
                got,
            } => {
                let noun = container.noun();
                format!(
                    "expected `{}`, found `{}`: every {} of the spread {noun} must fit the \
                     {noun} being built",
                    t(expected),
                    t(got),
                    container.contribution()
                )
            }
            Self::NotIndexable { ty } => {
                let advice = if matches!(ty, Ty::Tuple(_)) {
                    "; tuples use fixed dot slots such as `.0`; use `reflect.Tuple.get_element` \
                     for a runtime-selected slot"
                } else {
                    ""
                };
                format!("type `{}` is not indexable{advice}", t(ty))
            }
            Self::UnknownClassField {
                class_name,
                field_name,
                suggestions,
            }
            | Self::UnknownClassPatternField {
                class_name,
                field_name,
                suggestions,
            } => format!(
                "class `{}` has no field `{field_name}`{}",
                t(class_name),
                did_you_mean(suggestions)
            ),
            Self::MissingRequiredClassFields {
                class_name,
                field_names,
            } => {
                let noun = if field_names.len() == 1 {
                    "field"
                } else {
                    "fields"
                };
                format!(
                    "class `{}` is missing required {noun}: {}",
                    t(class_name),
                    quoted(field_names)
                )
            }
            Self::InvalidMapKeyType { key } => {
                format!("map keys must implement `baml.Hash`; got `{}`", t(key))
            }
            Self::InvalidBinaryOp { op, lhs, rhs } => format!(
                "operator `{op}` cannot be applied to `{}` and `{}`",
                t(lhs),
                t(rhs)
            ),
            Self::OrderingDifferentTypes { op, lhs, rhs } => format!(
                "cannot order `{}` and `{}` with `{op}`: ordering requires both operands \
                 to have the same type",
                t(lhs),
                t(rhs)
            ),
            Self::OrderingRequiresCompare { op, ty } => format!(
                "`{}` does not implement `Compare`, so it cannot be ordered with `{op}`",
                t(ty)
            ),
            Self::ComparisonAlwaysDisjoint { op, lhs, rhs } => {
                let always = matches!(op, baml_compiler2_ast::BinaryOp::Ne);
                format!(
                    "`{}` and `{}` share no value, so this comparison is always {always}",
                    t(lhs),
                    t(rhs)
                )
            }
            Self::InvalidUnaryOp { op, operand } => {
                format!("operator `{op}` cannot be applied to `{}`", t(operand))
            }
            Self::NonInterfaceProjectionQualifier => {
                "qualified associated type projection must use an interface".to_string()
            }
            Self::WildcardInProjectionSubject => {
                "`_` is not allowed in the subject of an associated-type projection: \
                 the subject decides which interface declares the member, so write it out"
                    .to_string()
            }
            Self::CannotInferType => "type inference failed; write the type explicitly".to_string(),
            Self::ReceiverTypeMustBeKnown { member } => format!(
                "type annotations needed: the type of this value must be known \
                 before accessing `{member}`"
            ),
            Self::TypeMustBeKnown { full_type } => {
                format!("type annotations needed\nfull type: `{}`", t(full_type))
            }
            Self::UnknownAssociatedType { member, container } => {
                format!("unknown associated type `{member}` for {}", t(container))
            }
            Self::AmbiguousAssociatedTypeProjection { member, candidates } => format!(
                "ambiguous associated type `{member}`: declared by multiple interfaces \
                 ({}); qualify the projection with `(... as Interface).{member}`",
                quoted(candidates.iter().map(|candidate| t(candidate)))
            ),
            Self::UnresolvedType { name, suggestions } => {
                format!(
                    "unresolved type: {name}{}",
                    did_you_mean(suggestions.iter())
                )
            }
            Self::ArgumentCountMismatch { expected, got } => {
                format!("expected {expected} argument(s), got {got}")
            }
            Self::FunctionFieldNeedsParens => {
                "calling a function-valued member requires parentheses: \
                 use `(obj.f)(...)` or `(t.0)(...)`"
                    .to_string()
            }
            Self::TupleElementNotAssignable => {
                "cannot assign to a tuple field: tuples are immutable; build a new tuple instead"
                    .to_string()
            }
            Self::TupleIndexOutOfRange {
                index,
                tuple,
                variant,
            } => {
                let place = match variant {
                    Some(variant) => format!(
                        "`{}`, a variant of `{}`: every tuple variant must have the slot",
                        t(variant),
                        t(tuple)
                    ),
                    None => format!("`{}`", t(tuple)),
                };
                let arity = match tuple {
                    Ty::Tuple(slots) => format!(" (arity {})", slots.len()),
                    _ => String::new(),
                };
                let hint = if *index < 0 {
                    "; tuple indices start at 0"
                } else {
                    ""
                };
                format!("tuple slot {index} is out of range for {place}{arity}{hint}")
            }
            Self::TupleTypeTestNeverMatches { scrutinee, tested } => format!(
                "this pattern tests whether the tuple's type is `{}`, which can never \
                 match a `{}`; to compare values use `==`, or add a binding or `_` to \
                 destructure the tuple",
                t(tested),
                t(scrutinee)
            ),
            Self::PositionalArgumentAfterNamed => {
                "positional arguments cannot appear after named arguments".to_string()
            }
            Self::DuplicateNamedArgument { name } => format!("duplicate named argument `{name}`"),
            Self::UnknownNamedArgument { name } => format!("unknown named argument `{name}`"),
            Self::TraceUnsupportedCall => {
                "`$trace` is not supported on native, host, or compiler-intrinsic calls".to_string()
            }
            Self::DefaultedParamPassedPositionally { name } => {
                format!("defaulted parameter `{name}` must be passed by name")
            }
            Self::MissingRequiredArgument { name } => format!("missing required argument `{name}`"),
            Self::RequiredParamAfterDefault { name } => {
                format!("required parameter `{name}` cannot appear after a defaulted parameter")
            }
            Self::SelfParamDefault => "`self` cannot have a default value".to_string(),
            Self::SelfParamOutsideMethod => {
                "`self` is the receiver of a method; this function is not declared in a \
                 class, interface or `implements` block"
                    .to_string()
            }
            Self::DefaultParamForwardReference { param, referenced } => format!(
                "default for parameter `{param}` cannot reference later parameter `{referenced}`"
            ),
            Self::ImplicitUnit {
                form,
                expected,
                admits_unit,
            } => {
                let (before, after) = form.around_expected(*admits_unit);
                format!("{before}`{}`{after}", t(expected))
            }
            Self::AliasCycle { name } => format!("recursive type alias cycle: {name}"),
            Self::NonExhaustiveMatch {
                scrutinee_type,
                missing_cases,
            } => format!(
                "non-exhaustive match on `{}`; missing: {}",
                t(scrutinee_type),
                missing_cases.join(", ")
            ),
            Self::NonExhaustiveCatchAll {
                keyword,
                caught_type,
                missing_cases,
            } => format!(
                "non-exhaustive {keyword} on `{}`; missing: {}",
                t(caught_type),
                missing_cases.join(", ")
            ),
            Self::UnreachableArm => "unreachable arm".to_string(),
            Self::OrPatternBindingTypeMismatch {
                name,
                first_type,
                other_type,
            } => format!(
                "Or-pattern alternatives bind `{name}` with conflicting types: `{}` vs `{}`",
                t(first_type),
                t(other_type)
            ),
            Self::GenericClassDestructureRequiresTypeArgs { class_name } => format!(
                "generic class destructure `{class_name} {{ ... }}` must specify type arguments"
            ),
            Self::RestSubPatternNotBinding => "rest pattern `..` can only carry a binding; \
                 write `..let name` or `..let name: T[]`"
                .to_string(),
            Self::RefutablePatternInLet { context } => format!(
                "refutable pattern in {} binding; refutable patterns belong in `match`",
                context.as_str()
            ),
            Self::LetElseMustDiverge { got } => format!(
                "`let … else` requires a diverging else block \
                 (`return`, `throw`, `break`, or `continue`); got `{}`",
                t(got)
            ),
            Self::DeferControlFlowEscape { keyword } => format!(
                "`{keyword}` cannot leave a `defer` body; \
                 only `throw` may propagate out of a defer"
            ),
            Self::LoopControlOutsideLoop { keyword, barrier } => {
                let problem = match barrier {
                    LoopControlBarrier::NoLoop => "outside of a loop",
                    LoopControlBarrier::Lambda => "cannot leave a loop from inside a lambda body",
                    LoopControlBarrier::Template => {
                        "cannot leave a loop from inside a template interpolation"
                    }
                };
                format!("`{keyword}` {problem}")
            }
            Self::LoopControlInLoopHeader { keyword, slot } => {
                let slot = match slot {
                    LoopHeaderSlot::WhileCondition => "a `while` condition",
                    LoopHeaderSlot::WhileLetScrutinee => "a `while let` scrutinee",
                    LoopHeaderSlot::ForUpdate => "a `for` loop's update expression",
                };
                format!(
                    "`{keyword}` cannot appear in {slot}; \
                     a loop is left from its body - move the `{keyword}` there"
                )
            }
            Self::ThrowsContractViolation {
                declared,
                extra,
                unknown_help,
            } => {
                let help = match unknown_help {
                    Some(help) => unknown_throws_violation_help(declared, help, &|ty| t(ty)),
                    None => String::new(),
                };
                format!(
                    "declared throws is `{}`, but this function may also throw `{}`{help}",
                    t(declared),
                    t(extra)
                )
            }
            Self::CallbackThrowsContractViolation {
                callback_name,
                declared,
                concrete_throws,
            } => {
                let remedy = match concrete_throws {
                    Some(throws) => format!(
                        "Add `throws {}` to the callback, catch the call, \
                         or make the callback non-throwing.",
                        t(throws)
                    ),
                    None => format!(
                        "The callback type does not say what it can throw. \
                         If `{callback_name}` is an infallible host callback, \
                         annotate it with `throws never`; otherwise catch the call \
                         or let the enclosing function declare/propagate the callback's throws."
                    ),
                };
                format!(
                    "this body may throw through callback `{callback_name}`, \
                     but declared throws is `{}`. {remedy}",
                    t(declared)
                )
            }
            Self::ExtraneousThrowsDeclaration { extra_types } => {
                format!("extraneous throws declaration: {}", extra_types.join(", "))
            }
            Self::ImpreciseUnknownThrows {
                inferred,
                needs_declaration,
            } => match inferred.as_ref().map(|inferred| t(inferred)) {
                None => "`throws unknown` is unnecessary: BAML infers thrown types automatically, \
                         and this function does not throw. Remove the declaration; \
                         write an explicit `throws` type only to bound what may escape"
                    .to_string(),
                Some(inferred) if *needs_declaration => format!(
                    "`throws unknown` is imprecise: this function throws `{inferred}`; \
                     write `throws {inferred}`"
                ),
                Some(inferred) => format!(
                    "`throws unknown` is imprecise: this function only throws `{inferred}`. \
                     BAML infers thrown types automatically, so remove the declaration; \
                     write `throws {inferred}` only to explicitly bound what may escape"
                ),
            },
            Self::CannotInferTypeParameter { name } => {
                format!("cannot infer type parameter `{name}`")
            }
            Self::CannotInferAssociatedType { name } => format!(
                "cannot infer associated type `{name}`; write it on the pattern's interface"
            ),
            Self::ConflictingTypeArguments {
                name,
                first,
                second,
            } => format!(
                "cannot infer type parameter `{name}`: its arguments give it the conflicting \
                 types `{}` and `{}`; write the type argument or annotate the expected type",
                t(first),
                t(second)
            ),
            Self::WrongNumberOfTypeArgs {
                type_name,
                expected,
                got,
            } => format!("type `{type_name}` expects {expected} type argument(s), got {got}"),
            Self::WrongTypeArgArity {
                callee_name,
                expected,
                got,
            } => format!("function `{callee_name}` expects {expected} type argument(s), got {got}"),
            Self::ScopedTypeEscapesBlock { name, .. } => {
                runtime_type::scoped_type_escapes_block(name.as_str()).message
            }
            Self::GenericFunctionValueNotSpecialized {
                name,
                reference,
                had_expected_type,
                generic_params,
                binding_name,
                function_shape,
                annotation_example,
                specialization_example,
                specialization_syntax_available,
            } => {
                let params = join_names(generic_params, ", ");
                let problem = match binding_name {
                    _ if *had_expected_type => format!(
                        "cannot determine every type argument for generic function `{name}` \
                         from the expected function type."
                    ),
                    Some(binding) => format!(
                        "generic function `{name}` needs concrete type arguments \
                         before it can be stored in `{binding}`."
                    ),
                    None => format!(
                        "generic function `{name}` needs concrete type arguments \
                         before it can be used as a value."
                    ),
                };
                let specialize = match specialization_example {
                    Some(args) => {
                        format!("Specialize it explicitly, for example `{reference}<{args}>`.")
                    }
                    None if *specialization_syntax_available => format!(
                        "Specialize it explicitly by choosing concrete types for {params}; \
                         each type must satisfy its declared bounds."
                    ),
                    None => format!(
                        "This reference form cannot take type arguments as a stored value; \
                         choose concrete types for {params} with a function type annotation \
                         instead."
                    ),
                };
                // Ends in a space, since there may be nothing to say here.
                let annotate = match (binding_name, annotation_example, function_shape) {
                    (Some(binding), Some(example), _) => format!(
                        "Or write the concrete function type after the binding name: \
                         `let {binding}: {example} = {reference}`. "
                    ),
                    (Some(binding), None, Some(shape)) => format!(
                        "Or write the concrete function type after the binding name, \
                         using `{shape}` as the shape and replacing {params} with the types \
                         you want: `let {binding}: ... = {reference}`. "
                    ),
                    (None, Some(example), _) => format!(
                        "Bind it first with a concrete function type: \
                         `let function_value: {example} = {reference}`. "
                    ),
                    (None, None, Some(shape)) => format!(
                        "A concrete annotation can use `{shape}` as its shape; \
                         replace {params} with the types you want. "
                    ),
                    (_, None, None) => String::new(),
                };
                format!(
                    "{problem} {specialize} {annotate}Calling `{reference}(...)` directly works \
                     only when that call's arguments or expected result determine every type \
                     argument"
                )
            }
            Self::TypeParamShadowed {
                param_name,
                type_name,
                owner,
            } => format!(
                "type parameter `{param_name}` on method shadows the same parameter on {owner} \
                 `{type_name}`. Please use a different name for the type parameter."
            ),
            Self::TypeParamShadowedImplParam { param_name } => format!(
                "type parameter `{param_name}` on method shadows the same parameter on the \
                 enclosing `implements` block. Please use a different name for the type parameter."
            ),
            Self::DuplicateGenericParam { name } => {
                format!("generic type parameter `{name}` is declared more than once")
            }
            Self::UnusedTypeAliasGenericParam { alias, param } => {
                format!("unused generic type parameter `{param}` on type alias `{alias}`")
            }
            Self::CannotInferLambdaParamType { param_name } => format!(
                "cannot infer type of lambda parameter `{param_name}` — add a type annotation or \
                 provide context"
            ),
            Self::UnnecessaryOptionalChaining { expr, base } => {
                // The link is what follows `base`: an earlier `?.` in the text belongs to a
                // nested expression, as in `foo(bar?.baz)?.qux`. A deep expression is shown
                // elided, at a different place in each text, and then there is no rewrite to show.
                let link = expr
                    .strip_prefix(base.as_str())
                    .and_then(|link| link.strip_prefix("?."));
                let suggestion = match link {
                    Some(link) if link.starts_with(['(', '[']) => {
                        format!("did you mean `{base}{link}`? ")
                    }
                    Some(link) => format!("did you mean `{base}.{link}`? "),
                    None => String::new(),
                };
                format!("{suggestion}`{expr}` is unnecessary, because `{base}` cannot be null")
            }
            Self::TaggedTagNotAFunction { name } => format!(
                "`{name}` is not a function — a tagged-template tag must be a function marked \
                 `//baml:tagged_string`"
            ),
            Self::TaggedTagNotMarked { name } => format!(
                "`{name}` is not a tagged-string function — only functions marked \
                 `//baml:tagged_string` can be used as a tagged-template tag"
            ),
            Self::TaggedTagBadBodyParam { name } => format!(
                "the first parameter of tagged-string function `{name}` must be \
                 `body: (...) -> baml.TaggedString`"
            ),
            // A value that is only ever `null` has nothing to coalesce:
            // it is a unit expression, written for its effect.
            Self::InterpolatedValueMaybeNull { ty: Ty::Null } => {
                "cannot interpolate a value of type `null`; to run the expression without \
                 rendering it, end it with `;`"
                    .to_string()
            }
            Self::InterpolatedValueMaybeNull { ty } => format!(
                "cannot interpolate a value of type `{}` — it may be null; coalesce with \
                 `?? \"…\"` or unwrap it first",
                t(ty)
            ),
            Self::OutputFormatNotCalled => {
                "`output_format` must be called; use `output_format()`".to_string()
            }
            Self::UncalledFunctionInCondition { name, .. } => {
                format!("function `{name}` is always truthy")
            }
            Self::ConditionAlwaysConstant { ty, always_true } => {
                let (always, never) = if *always_true {
                    ("truthy", "falsy")
                } else {
                    ("falsy", "truthy")
                };
                let reason = match ty {
                    Some(ty) => format!(": a value of type `{}` can never be {never}", t(ty)),
                    None => String::new(),
                };
                format!("this condition is always {always}{reason}")
            }
            Self::RoleMarkerInUntaggedTemplate { ty } => format!(
                "cannot interpolate `{}` into an untagged string; a role marker only starts a \
                 message when interpolated directly into a `prompt` template\n\
                 help: interpolate it in the `prompt` template itself (use `${{for}}` there to \
                 repeat turns), or use `.name` for the role's text",
                t(ty)
            ),
            Self::AmbiguousInterfaceMethod {
                class_name,
                method_name,
                sources,
                includes_inherent,
            } => {
                let interfaces = quoted(sources);
                let problem = if *includes_inherent {
                    format!(
                        "`{class_name}` is ambiguous between inherent method \
                         `{class_name}.{method_name}` and interface(s) {interfaces}"
                    )
                } else {
                    format!(
                        "class `{class_name}` is declared by multiple interfaces: {interfaces}; \
                         unqualified calls will be ambiguous"
                    )
                };
                let hint = includes_inherent
                    .then(|| format!("{class_name}.{method_name}(obj)"))
                    .into_iter()
                    .chain(
                        sources
                            .iter()
                            .map(|source| format!("obj.upcast<{source}>().{method_name}()")),
                    )
                    .collect::<Vec<_>>()
                    .join(" or ");
                format!("method `{method_name}` on {problem} — use {hint}")
            }
            Self::AmbiguousInterfaceField {
                class_name,
                field_name,
                sources,
            } => {
                let interfaces = quoted(sources);
                let hint = sources
                    .iter()
                    .map(|source| format!("obj.upcast<{source}>().{field_name}"))
                    .collect::<Vec<_>>()
                    .join(" or ");
                format!(
                    "field `{field_name}` on class `{class_name}` is ambiguous because it is \
                     declared by multiple interfaces: {interfaces}; use {hint}"
                )
            }
            Self::InterfaceFieldRequiresProjection {
                class_name,
                field_name,
                interface_name,
            } => format!(
                "field `{field_name}` is an interface field on `{interface_name}`, not a concrete \
                 field on class `{class_name}`; use obj.upcast<{interface_name}>().{field_name}"
            ),
            Self::InterfaceFieldRequiresQualifiedConstruction {
                field_name,
                qualified_name,
            } => format!(
                "interface-qualified field `{field_name}` cannot be used in a class constructor; \
                 use class field `{qualified_name}`"
            ),
            Self::InvalidInterfaceUpcastTarget { target } => format!(
                "`.upcast<T>()` target must be an interface, got `{}`",
                t(target)
            ),
            Self::SelflessInstanceMember {
                interface_name,
                method_name,
            } => {
                let (owner, qualifier) = match interface_name {
                    Some(interface) => (
                        format!(" on interface `{interface}`"),
                        format!("(SomeImplementor as {interface})"),
                    ),
                    // No interface: a class-INHERENT static, whose spelling is the
                    // owning type, not a qualifier.
                    None => (String::new(), "TypeName".to_string()),
                };
                format!(
                    "method `{method_name}`{owner} has no `self` receiver, so it cannot be called \
                     on a value — qualify the type instead: `{qualifier}.{method_name}(...)`"
                )
            }
            Self::ErasedSelfMethodValue {
                interface_name,
                method_name,
                self_ty,
            } => format!(
                "cannot take `{interface_name}.{method_name}` as a function value with `Self` = \
                 `{}`: the implementation is only known from a receiver at each call — \
                 call the method directly, or name a concrete implementor \
                 (`(SomeImplementor as {interface_name}).{method_name}`)",
                t(self_ty)
            ),
            Self::SelflessMethodNeedsConcreteSelf {
                interface_name,
                method_name,
                self_ty,
            } => format!(
                "method `{method_name}` on interface `{interface_name}` has no `Self`-typed \
                 parameter to dispatch on, so `Self` must be a concrete implementor type — \
                 `{}` does not name one; write `(SomeImplementor as \
                 {interface_name}).{method_name}`",
                t(self_ty)
            ),
            Self::InvalidSelfCallThroughInterface {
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
                format!(
                    "method `{method_name}` on interface `{interface_name}` uses `Self` in \
                     {position}, so it requires a concrete `Self`, not an erased one (an \
                     interface-existential or union)"
                )
            }
            Self::TypeDoesNotImplementInterface {
                value_type,
                interface,
            } => format!(
                "type `{}` does not implement interface `{}`",
                t(value_type),
                t(interface)
            ),
            Self::BlanketBoundNotSatisfied { value_type, bound } => format!(
                "type `{}` does not satisfy the bound `{}` required by the blanket \
                 `implements` rule",
                t(value_type),
                t(bound)
            ),
            Self::AmbiguousImplementation {
                value_type,
                interface,
            } => format!(
                "type annotations needed: more than one implementation could make type \
                 `{}` implement `{}`",
                t(value_type),
                t(interface)
            ),
            Self::GenericBoundNotInterface { bound } => format!(
                "generic bound `{}` is not an interface; bounds must be interfaces",
                t(bound)
            ),
            Self::BuiltinInterfaceNotImplementable { interface } => format!(
                "`{}` is a compiler builtin and cannot be implemented by hand; \
                 every function type implements it automatically",
                t(interface)
            ),
            Self::BuiltinInterfaceNotABound { interface } => format!(
                "`{0}` cannot be used as a generic bound; use it as a value type \
                 instead (e.g. `f: {0}`)",
                t(interface)
            ),
            Self::BoundedTypeArgNotConcrete { arg, bound } => {
                let bound = bound
                    .iter()
                    .map(|interface| t(interface))
                    .collect::<Vec<_>>()
                    .join(" & ");
                format!(
                    "type argument `{}` is not concrete; a type parameter bounded by `{bound}` \
                     requires a concrete type that implements it (a union, an interface, \
                     `unknown` or `never` has no single runtime type to dispatch on, and a \
                     literal type is a subset of its concrete type, not one)",
                    t(arg)
                )
            }
            Self::MissingAssociatedTypeBindings { interface, missing } => format!(
                "interface-existential type `{0}` must specify its associated type(s) {1} \
                 (only associated types with a default may be omitted; an interface *bound* \
                 `<T extends {0}>` does not require them)",
                t(interface),
                quoted(missing)
            ),
            Self::InterfaceProjectionBase { interface, member } => format!(
                "cannot project `{member}` directly off interface `{0}`: a projection's \
                 base is an implementor type, a bounded type variable, or `Self` — to name \
                 the interface explicitly, write a qualified projection \
                 (`(Base as {0}).{member}`)",
                t(interface)
            ),
            Self::MissingInterfaceMethod { interface, method } => format!(
                "missing implementation of method `{method}` required by interface `{}`",
                t(interface)
            ),
            Self::OutOfBodyImplementsInClassOnlyInterface {
                interface,
                in_class_only,
            } => {
                let restriction = if *in_class_only {
                    "is marked `//baml:in_class_only` and can only be implemented in a"
                } else {
                    "declares fields and can only be implemented in the"
                };
                format!(
                    "interface `{}` {restriction} class body, not out-of-body",
                    t(interface)
                )
            }
            Self::RustClassImplementsCleanup { class_name } => format!(
                "rust class `{class_name}` cannot implement `baml.Cleanup`; use Rust `Drop` \
                 for GC teardown and a regular `close(self)` method for `defer`, or wrap it \
                 in an ordinary `class` for an async finalizer"
            ),
            Self::UnknownInterfaceMember { interface, member } => {
                format!("`{member}` is not a method of interface `{}`", t(interface))
            }
            Self::MissingInterfaceField { interface, field } => format!(
                "missing field `{field}` required by interface `{}` (add a class field named \
                 `{field}` or link one with `{field} as <class_field>`)",
                t(interface)
            ),
            Self::InterfaceFieldTypeMismatch {
                interface,
                field,
                expected,
                got,
            } => format!(
                "field `{field}` has type {}, but interface `{}` declares it as {}",
                t(got),
                t(interface),
                t(expected)
            ),
            Self::InterfaceMethodSignatureMismatch {
                interface,
                method,
                expected,
                got,
            } => format!(
                "method `{method}` has signature {}, which does not conform to interface `{}`'s \
                 declared {}",
                t(got),
                t(interface),
                t(expected)
            ),
            Self::InterfaceMethodAddsGenericBound {
                interface,
                method,
                param,
                bound,
            } => format!(
                "method `{method}` requires `{param}: {}`, but interface `{}`'s `{method}` \
                 declares no such bound — an implementation may not add requirements the \
                 interface does not",
                t(bound),
                t(interface)
            ),
            Self::MissingRequiredInterface {
                interface,
                required,
            } => format!(
                "implementing `{}` also requires implementing `{}`",
                t(interface),
                t(required)
            ),
            Self::ImplTargetNotInterface { name } => {
                format!("`{name}` is not an interface and cannot be implemented")
            }
            Self::ImplTargetNotConcrete { target } => format!(
                "cannot implement an interface for {} — the target must be a single concrete type",
                t(target)
            ),
            Self::UnconstrainedImplTypeParam { name } => format!(
                "generic parameter `{name}` is not constrained by the `for` type or interface \
                 arguments, so it can never be inferred"
            ),
            Self::ImplViolatesOrphanRule {
                interface,
                uncovered_param,
            } => match uncovered_param {
                Some(param) => format!(
                    "orphan rule: implementing the foreign interface `{}` requires a local type \
                     before the uncovered parameter `{param}`",
                    t(interface)
                ),
                None => format!(
                    "orphan rule: a foreign interface `{}` can only be implemented for a local \
                     type",
                    t(interface)
                ),
            },
            Self::DefaultImplOrphan { interface } => {
                let interface = t(interface);
                format!(
                    "orphan rule: `default implements` for `{interface}` may only be declared in \
                     the package that defines `{interface}`"
                )
            }
            Self::InvalidDefaultImplTarget { interface, reason } => {
                format!(
                    "invalid `default implements` for `{}`: {reason}",
                    t(interface)
                )
            }
            Self::DefaultImplAbstractAssociatedType { interface, name } => format!(
                "`default implements` is not supported for `{}` because it declares associated \
                 type `{name}`",
                t(interface)
            ),
            Self::InherentMethodCollidesWithDefaultImpl {
                class_name,
                method_name,
                interface,
            } => {
                let interface = t(interface);
                format!(
                    "`{method_name}` cannot be declared as a direct method on `{class_name}` \
                     because `{interface}` provides a `default implements`; write `implements \
                     {interface} {{ ... }}` instead"
                )
            }
            Self::InvalidInlineTarget { name, reason } => {
                format!("`inline function` `{name}` is not allowed: {reason}")
            }
            Self::RecursiveInlineFunction { cycle } => format!(
                "`inline function` cannot be recursive: {}",
                join_names(cycle, " -> ")
            ),
            Self::CallSiteInlineFunctionValue { name, closure_hint } => format!(
                "`inline function` `{name}` depends on its call site (`__FILE__`, `__LINE__`, \
                 `__COLUMN__`, `__FUNCTION__`, `__PACKAGE_NAME__`, or \
                 `reflect.Package.current()`) and cannot be used as a bare function value; wrap \
                 it in a closure to make the captured call site explicit: `{closure_hint}`"
            ),
            Self::UnknownInterfaceFieldLink { interface, field } => {
                format!(
                    "interface `{}` has no field `{field}` to link",
                    t(interface)
                )
            }
            Self::UnknownClassFieldInInterfaceLink {
                class,
                interface,
                field,
            } => format!(
                "class `{class}` has no field `{field}` to link for interface `{}`",
                t(interface)
            ),
            Self::DuplicateInterfaceFieldLink { interface, field } => format!(
                "field `{field}` of interface `{}` is linked more than once",
                t(interface)
            ),
            Self::UnknownAssociatedTypeBinding { interface, name } => format!(
                "unknown associated type `{name}` for interface `{}`",
                t(interface)
            ),
            Self::DuplicateAssociatedTypeBinding { interface, name } => format!(
                "associated type `{name}` of interface `{}` is bound more than once",
                t(interface)
            ),
            Self::MissingImplAssociatedTypeBinding { interface, name } => format!(
                "missing associated type binding `{name}` for interface `{}` (add `type {name} = \
                 …` to the implements block)",
                t(interface)
            ),
            Self::AssociatedTypeBindingsOnImplementsTarget { interface } => format!(
                "associated type bindings are not allowed on an `implements` target for `{}`; \
                 bind them inside the block with `type Name = …`",
                t(interface)
            ),
            Self::AssociatedTypeBindingViolatesBound {
                interface,
                name,
                binding,
                bound,
            } => format!(
                "associated type binding `{name}` = `{}` does not implement bound `{}` declared \
                 by interface `{}`",
                t(binding),
                t(bound),
                t(interface)
            ),
            Self::InterfaceRequiresNonInterface { interface, target } => format!(
                "interface `{}` cannot require `{}`, which is not an interface",
                t(interface),
                t(target)
            ),
            Self::InterfaceRequiresCycle { chain } => {
                format!("interface `requires` cycle: {}", join_names(chain, " → "))
            }
            Self::AssociatedTypeDefaultViolatesBound {
                interface,
                name,
                default,
                bound,
            } => format!(
                "associated type default `{name}` = `{}` does not implement bound `{}` declared \
                 by interface `{}`",
                t(default),
                t(bound),
                t(interface)
            ),
            Self::CyclicImplHeader => "a concrete associated-type projection in an impl header is \
                                       illegal here (it resolves through this impl); name the \
                                       resolved type directly"
                .to_string(),
            Self::InterfaceMethodMissingThrows { interface, method } => format!(
                "interface method `{method}` on `{}` must declare an explicit `throws` clause",
                t(interface)
            ),
            Self::FunctionTypeMissingThrows => "function type must declare an explicit `throws` \
                                                clause; add `throws never` if calling it cannot \
                                                throw"
                .to_string(),
            Self::JsonAttributesWithOverride { name, interface } => format!(
                "`{name}` implements `{interface}`, so its `@baml.json` tags would be ignored. \
                 Remove the tags or the override"
            ),
            Self::UnknownTag { path } => format!("unknown tag `{path}`"),
            Self::TagNotAClass { path } => {
                format!("`{path}` is not a class and cannot be used as a tag")
            }
            Self::TagGenericClassNotAllowed { tag } => {
                format!("generic class `{}` cannot be used as a tag", t(tag))
            }
            Self::TagWrongPosition {
                tag,
                required,
                implemented,
            } => {
                let tag = t(tag);
                if implemented.is_empty() {
                    format!("`{tag}` does not implement `{required}`")
                } else {
                    format!(
                        "`{tag}` implements {}, not `{required}`",
                        quoted(implemented)
                    )
                }
            }
            Self::DuplicateTag { tag, member } => match member {
                Some(member) => format!("duplicate tag `{}` on `{member}`", t(tag)),
                None => format!("duplicate tag `{}`", t(tag)),
            },
            Self::TagArgNotConstant => "tag arguments must be compile-time constants".to_string(),
            Self::JsonAttributeSkipped { field } => format!(
                "`@sap.Skip` leaves `{field}` out of JSON, which its `@baml.json` role needs"
            ),
            Self::JsonFallbackNoTag { class } => format!(
                "`{class}` has a `@baml.json.Fallback` field, so it needs a literal field to name \
                 the union's tag, such as `type: \"UNKNOWN\"`"
            ),
            Self::JsonFallbackOverlap { first, second } => format!(
                "no literal field tells `{}` from `{}`, so this union can't pick between them. \
                 Give one of them a literal the other doesn't have",
                t(first),
                t(second)
            ),
            Self::JsonRestFieldType { attribute, field } => {
                format!("`{attribute}` needs a `map<string, json>` field, and `{field}` is not one")
            }
            Self::JsonRestRenamed { attribute, field } => format!(
                "`{field}` holds keys of the object through `{attribute}`, so it has no key for \
                 `@baml.json.Rename` to set"
            ),
            Self::JsonRestRepeated { class } => format!(
                "`{class}` can have only one `@baml.json.Flatten` or `@baml.json.Fallback` field"
            ),
            Self::JsonFallbackFieldNotLiteral { class, field } => format!(
                "`{class}` has a `@baml.json.Fallback` field, so its other fields must be \
                 literals, and `{field}` is not one"
            ),
            Self::JsonFallbackUntaggedMember { fallback, member } => format!(
                "`{fallback}` is this union's `@baml.json.Fallback` member, but `{}` has no \
                 literal field for its tag, so the union can't tell when an object is one. Add a \
                 literal field such as `type: \"name\"`, or remove `@baml.json.Fallback`",
                t(member)
            ),
            Self::InitThrowNotHandled {
                declaration,
                thrown,
            } => format!(
                "global `{declaration}` can throw `{}` while it is initialized — globals are \
                 evaluated once, at startup, and an uncaught throw there stops the program from \
                 starting; if that is not intended, handle it in the initializer with `catch`",
                t(thrown)
            ),
            Self::AssignmentToGlobal { name } => format!(
                "cannot assign to global variable `{name}` — top-level bindings are set once, at \
                 startup, and shared by every call, so they cannot be reassigned; declare a local \
                 (`let x = {name};`) to work with a copy of the binding, or change what it holds \
                 through its fields or elements"
            ),
            Self::ReturnOutsideFunctionBody { context } => {
                let place_and_reason = match context {
                    ReturnContext::GlobalInitializer { name } => &format!(
                        "the initializer of global `{name}` — an initializer is an expression, \
                         not a function body; its value is its last expression (move early exits \
                         into a helper function)"
                    ),
                    ReturnContext::ParameterDefault => {
                        "a parameter default — a default is an expression evaluated when the \
                         argument is omitted, not part of the function body; its value is its \
                         last expression"
                    }
                    ReturnContext::TagArgument => {
                        "a tag argument — tag arguments must be compile-time constant expressions"
                    }
                    ReturnContext::TemplateInterpolation => {
                        "a template interpolation — the interpolation runs when the template is \
                         rendered, not as part of the enclosing function; its value is its last \
                         expression"
                    }
                };
                format!("`return` is not allowed in {place_and_reason}")
            }
            Self::GlobalInitializationCycle { chain } => {
                let first = chain.first().map(Name::as_str).unwrap_or_default();
                let path = chain
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(" → ");
                format!(
                    "initialization cycle: global `{first}` needs its own value to be initialized \
                     ({path}) — globals are initialized once, at startup, in dependency order, \
                     and no order can satisfy a cycle"
                )
            }
        }
    }
}

/// "`a`, `b`"
fn quoted<T: fmt::Display>(items: impl IntoIterator<Item = T>) -> String {
    items
        .into_iter()
        .map(|item| format!("`{item}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The sentence offering `suggestions`, or nothing without any.
fn did_you_mean<T: fmt::Display>(suggestions: impl IntoIterator<Item = T>) -> String {
    let suggestions: Vec<T> = suggestions.into_iter().collect();
    match suggestions.len() {
        0 => String::new(),
        1 => format!(". Did you mean {}?", quoted(suggestions)),
        _ => format!(". Did you mean one of these: {}?", quoted(suggestions)),
    }
}

fn join_names(names: &[Name], separator: &str) -> String {
    names
        .iter()
        .map(Name::as_str)
        .collect::<Vec<_>>()
        .join(separator)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
}

// ── Multi-span diagnostic structure ─────────────────────────────────────────

/// A location that may be in the current scope, another scope, or another file.
///
/// All variants use Salsa-stable IDs — no `TextRange`s. The LSP layer maps
/// each variant to `(File, TextRange)` via the appropriate source map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelatedLocation<'db> {
    /// Expression in the same scope's `ExprBody`.
    Expr(ExprId),
    /// A specific segment of a multi-segment `Path` expression.
    ExprSegment(ExprId, usize),
    /// Statement in the same scope's `ExprBody`.
    Stmt(StmtId),
    /// A function parameter (possibly in another file).
    Param(FunctionLoc<'db>, usize),
    /// A class field definition.
    ClassField(ClassLoc<'db>, Name),
    /// Any top-level item definition (class, enum, function, etc.).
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

/// "Did you mean" candidates for an unknown member/field name: fuzzy-scored
/// against the declared names, the best three.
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

/// Where a diagnostic is reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticLocation {
    Expr(ExprId),
    /// The member-name portion of a `MemberAccess` expression (after the dot).
    ExprMember(ExprId),
    /// A lambda parameter name, keyed by its lambda expression and declaration index.
    LambdaParameter(ExprId, usize),
    Stmt(StmtId),
    /// A pattern's span.
    Pat(PatId),
    /// A written body type reference, resolved through the owning body's
    /// source map at render time. Declaration type-reference ids have a
    /// distinct type and cannot inhabit this location.
    BodyTypeRef(BodyTypeRefId),
    /// The field-NAME portion of an object-literal entry:
    /// `(object_expr, field_value_expr)` resolves through
    /// `object_field_name_span` at render time.
    ObjectFieldName(ExprId, ExprId),
    Span(TextRange),
}

impl From<ExprId> for DiagnosticLocation {
    fn from(id: ExprId) -> Self {
        Self::Expr(id)
    }
}

impl From<StmtId> for DiagnosticLocation {
    fn from(id: StmtId) -> Self {
        Self::Stmt(id)
    }
}

impl From<PatId> for DiagnosticLocation {
    fn from(id: PatId) -> Self {
        Self::Pat(id)
    }
}

impl From<BodyTypeRefId> for DiagnosticLocation {
    fn from(id: BodyTypeRefId) -> Self {
        Self::BodyTypeRef(id)
    }
}

/// A single type-check diagnostic with primary location and optional related spans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TirDiagnostic<'db> {
    /// What went wrong.
    pub error: TirTypeError,
    /// Severity level.
    pub severity: DiagnosticSeverity,
    /// Primary location — where the error was detected.
    pub primary: DiagnosticLocation,
    /// Related locations — secondary spans with explanatory messages.
    pub related: Vec<RelatedNote<'db>>,
}

impl<'db> TirDiagnostic<'db> {
    pub fn error(at: impl Into<DiagnosticLocation>, error: TirTypeError) -> Self {
        Self {
            error,
            severity: DiagnosticSeverity::Error,
            primary: at.into(),
            related: Vec::new(),
        }
    }

    pub fn warning(at: impl Into<DiagnosticLocation>, error: TirTypeError) -> Self {
        Self {
            severity: DiagnosticSeverity::Warning,
            ..Self::error(at, error)
        }
    }

    #[must_use]
    pub fn with_related(mut self, note: RelatedNote<'db>) -> Self {
        self.related.push(note);
        self
    }

    /// Resolve this diagnostic's arena IDs to source ranges and produce a
    /// rendered diagnostic with a human-readable message and `TextRange`.
    ///
    /// `source_map` is the `AstSourceMap` for the function body that owns
    /// the expressions/statements referenced by `self.primary`.
    pub fn render(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        scope_file: SourceFile,
        source_map: Option<&AstSourceMap>,
    ) -> RenderedTirDiagnostic {
        self.render_with_body_type_refs(db, scope_file, source_map, None)
    }

    /// [`Self::render`] with the body's type-ref span map, for the
    /// annotation-anchored diagnostics (`DiagnosticLocation::BodyTypeRef`).
    pub fn render_with_body_type_refs(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        scope_file: SourceFile,
        source_map: Option<&AstSourceMap>,
        type_ref_spans: Option<&BodyTypeRefSourceMap>,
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
            DiagnosticLocation::LambdaParameter(id, parameter_index) => source_map
                .map(|sm| sm.lambda_parameter_span(*id, *parameter_index))
                .unwrap_or_default(),
            DiagnosticLocation::Stmt(id) => {
                source_map.map(|sm| sm.stmt_span(*id)).unwrap_or_default()
            }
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

/// A fully rendered diagnostic — ready for display / LSP.
///
/// Contains the human-readable message and the resolved source `TextRange`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTirDiagnostic {
    /// Original typed error for downstream ID mapping.
    pub error: TirTypeError,
    /// Human-readable error message (e.g. "type mismatch: expected int, got string").
    pub message: String,
    /// Source range within the file (resolved from `ExprId`/`StmtId`).
    pub range: TextRange,
    /// Severity level for rendering.
    pub severity: DiagnosticSeverity,
    /// Resolved related spans/messages for LSP consumers.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_heads;

    #[test]
    fn needless_optional_link_on_an_elided_expression_offers_no_rewrite() {
        let render = |expr: &str, base: &str| {
            TirTypeError::UnnecessaryOptionalChaining {
                expr: expr.to_string(),
                base: base.to_string(),
            }
            .render(&test_heads::viewpoint())
        };
        assert_eq!(
            render("f(a?.b)?.c", "f(a?.b)"),
            "did you mean `f(a?.b).c`? `f(a?.b)?.c` is unnecessary, because `f(a?.b)` cannot be null"
        );
        // `ExprBody::display_expr` elides below a fixed depth, which cuts
        // `expr` one level sooner than `base`.
        assert_eq!(
            render("....next()?.value", "...(..., ...).next()"),
            "`....next()?.value` is unnecessary, because `...(..., ...).next()` cannot be null"
        );
    }
}

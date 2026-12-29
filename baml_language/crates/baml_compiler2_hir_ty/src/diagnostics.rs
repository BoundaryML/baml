//! The body type-diagnostic vocabulary: error kinds, arena-ID-anchored
//! diagnostics, and their span resolution - rust-analyzer's
//! `InferenceDiagnostic` discipline (the vocabulary lives with the
//! inference crate; renderers downstream consume it).
//!
//! Relocated verbatim from `baml_compiler2_tir::infer_context` during
//! S17: every payload is engine-neutral (shared plain `Ty`, `Name`,
//! AST ids), so both engines emit the same shapes and the whole message
//! stack downstream is shared. TIR re-exports these under its old paths
//! until its deletion.
//!
//! Diagnostics are Salsa-stable (no `TextRange`) - locations are stored
//! as arena IDs. The LSP layer maps them to source ranges at display
//! time.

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
    let mut text = String::new();
    // Lead with a specific error type at the source of `unknown`; the
    // `UnknownError` conversion is the fallback for code the user does not
    // control.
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
    /// A spelling that reflection used before it became its own package:
    /// `baml.reflect.X`, `type.of<T>()`, or a bare `type` annotation. These
    /// resolve nowhere now, so say what replaces them instead of reporting an
    /// ordinary unknown name.
    RemovedReflectSpelling {
        /// What the source wrote.
        written: Name,
        /// What it should say now.
        replacement: Name,
        /// Set when the message should add that the `type` keyword itself is
        /// still around — only the `type.` value prefix and the bare `type`
        /// annotation went away.
        mentions_type_keyword: bool,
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
    /// Class participates in an unconstructable required-field cycle.
    ///
    /// Examples: `class A { b B }; class B { a A }`.
    /// Cycles through optional, list, or map fields are valid since those can
    /// be null/empty, breaking the construction dependency.
    ClassCycle {
        name: Name,
        cycle_path: String,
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
    /// An `if let` pattern that covers every value of the scrutinee — the
    /// `else` branch is unreachable. Suggests using a plain `let` instead.
    IrrefutablePatternInIfLet,
    /// `let … else { … }` whose else block does not have type `Ty::Never`.
    /// The else branch must diverge — return, throw, break, continue, or
    /// loop forever — so that fall-through past the binding cannot occur.
    LetElseMustDiverge {
        got: Ty,
    },
    /// A `let … else` pattern that covers every value of the initializer
    /// type — the else branch is unreachable. Suggest using a plain `let`.
    IrrefutablePatternInLetElse,
    /// A `while let` pattern that covers every value of the scrutinee — the
    /// loop never exits via pattern failure (an unconditional infinite loop).
    /// Suggest a plain `while`/`loop` instead.
    IrrefutablePatternInWhileLet,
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
    /// Catch binding cannot be typed as `any` or `unknown`.
    InvalidCatchBindingType {
        type_name: String,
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
    /// An associated type declared more than once on the same interface.
    DuplicateAssociatedType {
        name: Name,
    },
    /// An associated type sharing its name with one of the interface's own
    /// generic parameters.
    AssociatedTypeConflictsWithGenericParam {
        name: Name,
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
    /// Type arguments were supplied for a type that is not generic
    /// (enums and type aliases cannot take type parameters).
    TypeIsNotGeneric {
        type_name: Name,
        kind: &'static str,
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
    /// `??` used where the left operand is non-nullable.
    UnnecessaryNullCoalesce {
        /// LHS expression text
        lhs: String,
        /// Full expression text (e.g. `a ?? b`)
        expr: String,
    },
    /// `||` used where `??` was likely intended (nullable LHS).
    SuggestNullCoalesce {
        /// LHS expression text
        lhs: String,
        /// RHS expression text
        rhs: String,
    },
    /// `?? null` is a no-op.
    NullCoalesceWithNull {
        /// LHS expression text
        lhs: String,
    },
    /// Member access (`.field` or `[index]`) on a nullable type without `?.`.
    /// Occurs when parentheses break an optional chain: `(a?.b).c`.
    NullableMemberAccess {
        /// The base expression text (e.g. `a`)
        base: String,
        /// The member being accessed (e.g. `.name`)
        member: String,
        /// The full expression text (e.g. `a.name`)
        expr: String,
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

    /// Interface members are instance/view members, not static members on the
    /// interface type. Call through an interface-typed value or `.upcast<I>()`.
    InterfaceMemberRequiresReceiver {
        interface_name: Name,
        member_name: Name,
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

    /// BEP-044 §"default keyword scoping rules": `default.method()` on a
    /// required method (no default body) is a compile error.
    DefaultOnRequiredMethod {
        interface_name: Name,
        method_name: Name,
    },
    /// BEP-044: bare `default` (not `default.method(...)`) used as a value.
    /// `default` is only meaningful in call position.
    BareDefaultKeyword,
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
    /// A *bare* interface destructure pattern (`Source { value }`, no written generic
    /// args or associated bindings) adopts its associated-type bindings from the
    /// scrutinee — so the scrutinee must determine them uniquely. A scrutinee admitting
    /// two distinct realizations of the pattern's interface
    /// (`Source<Item = int> | Source<Item = string>`) is ambiguous: the pattern must
    /// write the bindings explicitly. (A *type* pattern never infers — it is an
    /// ordinary type and pins everything, per [`Self::MissingAssociatedTypeBindings`].)
    AmbiguousInterfacePatternBindings {
        interface: DeclName,
        candidates: Vec<Ty>,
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
    /// `Self` appears in an interface *field* type. `Self` is only meaningful in method
    /// signatures; a recursive field must name the interface itself. Interface-declaration well-formedness (E0136).
    SelfInInterfaceField {
        interface: DeclName,
        field: Name,
    },
    /// Bare `Self` appears in an associated type's *default*. `Self` is universal — it
    /// denotes each implementor, not the existential — so at an interface-existential
    /// type (`I<…>`, where the implementor is hidden) such a default has nothing to
    /// resolve against. Defaulting it to the existential itself would pin the member to
    /// a type no impl ever binds, making the existential uninhabited. A `Self.Assoc`
    /// projection is fine: the existential's own pins already fix it.
    /// Interface-declaration well-formedness (E0157).
    SelfInAssociatedTypeDefault {
        interface: DeclName,
        associated_type: Name,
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
    /// A global initializer reaches an io sysop. Global initializers are evaluated by the
    /// synthesized `$init` chainer when the engine is created, on a path that
    /// cannot suspend — so the io does not fail with a catchable BAML error,
    /// it kills engine construction with an opaque `InitFailed`. Detected by
    /// [`crate::init_io`] (E0158).
    InitIoNotAllowed {
        /// The declaration's name.
        declaration: Name,
        /// Fully-qualified name of the io sysop reached (`baml.env.get`).
        sysop: Name,
        /// The first call hop from the initializer toward `sysop`. `None` when
        /// the initializer calls the sysop directly.
        via: Option<Name>,
    },
    /// A top-level declaration's initializer reaches `spawn` or `await`.
    /// `$init` runs on a path with no scheduler to launch a task onto or
    /// suspend into, so either kills engine construction the way io does.
    /// Detected by [`crate::init_io`].
    InitSuspendNotAllowed {
        /// The declaration's name.
        declaration: Name,
        /// The suspending operation: `"spawn"` or `"await"`.
        operation: &'static str,
        /// The first call hop from the initializer toward the operation.
        /// `None` when the initializer performs it directly.
        via: Option<Name>,
    },
    /// A top-level declaration's initializer can throw `thrown`, and nothing
    /// in it catches the throw. An uncaught throw in `$init` stops the engine
    /// from being created, so it must be handled where the value is made.
    InitThrowNotHandled {
        declaration: Name,
        thrown: Ty,
    },
    /// A member of an LLM function's return type that a model's JSON answer
    /// can never be (a warning): one with no JSON form, such as `uint8array`,
    /// or with no values. The runtime drops it from the output schema.
    LlmOutputMemberDropped {
        function: Name,
        member: Ty,
        /// The member has no values at all, rather than no JSON form.
        no_values: bool,
        /// What the function can return instead, or `None` when it can
        /// return nothing.
        kept: Option<Ty>,
    },
    /// An optional field, in a class an LLM function returns, that a model's
    /// JSON answer can never fill (a warning): its type has no JSON form
    /// besides `null`, so the field is always `null`.
    LlmOutputFieldAlwaysNull {
        field: Name,
    },
    /// `@json` attributes on a class that provides `baml.ToJson` or
    /// `baml.FromJson`, which they would not reach.
    JsonAttributesWithOverride {
        name: Name,
        interface: String,
    },
    /// `@Path` / `@@Path` does not resolve to any type in scope.
    UnknownTag {
        path: String,
    },
    /// `@Path` / `@@Path` resolved to a non-class declaration.
    TagNotAClass {
        path: String,
    },
    /// `@Path` / `@@Path` resolved to a generic class, which cannot be used as a tag.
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
    /// Tag class's `build_tag` performs IO effects.
    TagBuildNotPure {
        tag: DeclName,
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
    /// The message, with every type spelled from `vp`.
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
                    // e.g. "did you mean `a.b`? `a?.b` is unnecessary, because `a` cannot be null"
                    // Build the rewrite from the base/suffix boundary so we strip the
                    // diagnosed `?.`, not the first one in the string (which may be
                    // inside a nested sub-expression like `foo(bar?.baz)?.qux`).
                    let suffix = &expr[base.len()..];
                    let dotted = if let Some(rest) = suffix.strip_prefix("?.(") {
                        format!("{base}({rest}")
                    } else if let Some(rest) = suffix.strip_prefix("?.[") {
                        format!("{base}[{rest}")
                    } else if let Some(rest) = suffix.strip_prefix("?.") {
                        format!("{base}.{rest}")
                    } else {
                        // Fallback: should not happen, but be safe
                        expr.replacen("?.", ".", 1)
                    };
                    write!(
                        f,
                        "did you mean `{dotted}`? `{expr}` is unnecessary, because `{base}` cannot be null"
                    )
                }
                TirTypeError::UnnecessaryNullCoalesce { lhs, expr } => {
                    // e.g. "did you mean `a`? `a ?? b` is unnecessary, because `a` cannot be null"
                    write!(
                        f,
                        "did you mean `{lhs}`? `{expr}` is unnecessary, because `{lhs}` cannot be null"
                    )
                }
                TirTypeError::SuggestNullCoalesce { lhs, rhs } => {
                    // e.g. "did you mean `a ?? b`? BAML uses `??` instead of `||` for null coalescing"
                    write!(
                        f,
                        "did you mean `{lhs} ?? {rhs}`? BAML uses `??` instead of `||` for null coalescing"
                    )
                }
                TirTypeError::NullCoalesceWithNull { lhs } => {
                    // e.g. "did you mean `a`? `... ?? null` is unnecessary because `a` is already nullable"
                    write!(
                        f,
                        "did you mean `{lhs}`? `... ?? null` is unnecessary because `{lhs}` is already nullable"
                    )
                }
                TirTypeError::NullableMemberAccess { base, member, expr } => {
                    // member is ".name" or "[...]" — construct suggestion by inserting ?
                    // e.g. base="a", member=".name" → "a?.name"
                    // e.g. base="a", member="[...]" → "a?.[...]"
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
                // A value that is only ever `null` has nothing to coalesce:
                // it is a unit expression, written for its effect.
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
                    includes_inherent,
                } => {
                    let iface_list = sources
                        .iter()
                        .map(|n| format!("`{n}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    if *includes_inherent {
                        let mut hints = vec![format!("{class_name}.{method_name}(obj)")];
                        hints.extend(
                            sources
                                .iter()
                                .map(|n| format!("obj.upcast<{n}>().{method_name}()")),
                        );
                        let hint = hints.join(" or ");
                        write!(
                            f,
                            "method `{method_name}` on `{class_name}` is ambiguous between inherent \
                             method `{class_name}.{method_name}` and interface(s) {iface_list} — use {hint}"
                        )
                    } else {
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
                    // No interface: a class-INHERENT static, whose spelling is the
                    // owning type, not a qualifier.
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
                TirTypeError::DefaultImplOrphan { interface } => write!(
                    f,
                    "orphan rule: `default implements` for `{}` may only be declared in the package that defines `{}`",
                    interface.spell(vp),
                    interface.spell(vp),
                ),
                TirTypeError::InvalidDefaultImplTarget { interface, reason } => write!(
                    f,
                    "invalid `default implements` for `{}`: {reason}",
                    interface.spell(vp),
                ),
                TirTypeError::DefaultImplAbstractAssociatedType { interface, name } => write!(
                    f,
                    "`default implements` is not supported for `{}` because it declares associated type `{name}`",
                    interface.spell(vp),
                ),
                TirTypeError::InherentMethodCollidesWithDefaultImpl {
                    class_name,
                    method_name,
                    interface,
                } => {
                    let iface = interface.spell(vp);
                    write!(
                        f,
                        "`{method_name}` cannot be declared as a direct method on `{class_name}` because `{iface}` provides a `default implements`; write `implements {iface} {{ ... }}` instead"
                    )
                }
                TirTypeError::InvalidInlineTarget { name, reason } => {
                    write!(f, "`inline function` `{name}` is not allowed: {reason}")
                }
                TirTypeError::RecursiveInlineFunction { cycle } => {
                    let chain: Vec<&str> = cycle.iter().map(Name::as_str).collect();
                    write!(
                        f,
                        "`inline function` cannot be recursive: {}",
                        chain.join(" -> ")
                    )
                }
                TirTypeError::CallSiteInlineFunctionValue { name, closure_hint } => write!(
                    f,
                    "`inline function` `{name}` depends on its call site (`__FILE__`, `__LINE__`, `__COLUMN__`, `__FUNCTION__`, `__PACKAGE_NAME__`, or `reflect.Package.current()`) and cannot be used as a bare function value; wrap it in a closure to make the captured call site explicit: `{closure_hint}`"
                ),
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
                    "the model can never fill `{field}`, so it is always null. Mark it `@sap.Skip` if \
                     that is intended"
                ),
                TirTypeError::JsonAttributesWithOverride { name, interface } => write!(
                    f,
                    "`{name}` implements `{interface}`, so its `@baml.json` tags would be \
                     ignored. Remove the tags or the override"
                ),
                TirTypeError::UnknownTag { path } => {
                    write!(f, "unknown tag `{path}`")
                }
                TirTypeError::TagNotAClass { path } => {
                    write!(f, "`{path}` is not a class and cannot be used as a tag")
                }
                TirTypeError::TagGenericClassNotAllowed { tag } => {
                    write!(
                        f,
                        "generic class `{}` cannot be used as a tag",
                        tag.spell(vp)
                    )
                }
                TirTypeError::TagWrongPosition {
                    tag,
                    required,
                    implemented,
                } => {
                    if implemented.is_empty() {
                        write!(f, "`{}` does not implement `{required}`", tag.spell(vp))
                    } else {
                        let list = implemented
                            .iter()
                            .map(|name| format!("`{name}`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        write!(f, "`{}` implements {list}, not `{required}`", tag.spell(vp))
                    }
                }
                TirTypeError::DuplicateTag { tag, member } => match member {
                    Some(member) => {
                        write!(f, "duplicate tag `{}` on `{member}`", tag.spell(vp))
                    }
                    None => write!(f, "duplicate tag `{}`", tag.spell(vp)),
                },
                TirTypeError::TagBuildNotPure { tag } => {
                    write!(
                        f,
                        "`{}.build_tag` must be pure (no IO effects)",
                        tag.spell(vp)
                    )
                }
                TirTypeError::TagArgNotConstant => {
                    write!(f, "tag arguments must be compile-time constants")
                }
                TirTypeError::JsonAttributeSkipped { field } => write!(
                    f,
                    "`@sap.Skip` leaves `{field}` out of JSON, which its `@baml.json` role needs"
                ),
                TirTypeError::JsonFallbackNoTag { class } => write!(
                    f,
                    "`{class}` has a `@baml.json.Fallback` field, so it needs a literal field to \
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
                     for `@baml.json.Rename` to set"
                ),
                TirTypeError::JsonRestRepeated { class } => write!(
                    f,
                    "`{class}` can have only one `@baml.json.Flatten` or `@baml.json.Fallback` field"
                ),
                TirTypeError::JsonFallbackFieldNotLiteral { class, field } => write!(
                    f,
                    "`{class}` has a `@baml.json.Fallback` field, so its other fields must be \
                     literals, and `{field}` is not one"
                ),
                TirTypeError::JsonFallbackUntaggedMember { fallback, member } => write!(
                    f,
                    "`{fallback}` is this union's `@baml.json.Fallback` member, but `{}` has no \
                     literal field for its tag, so the union can't tell when an object is one. \
                     Add a literal field such as `type: \"name\"`, or remove `@baml.json.Fallback`",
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
                    ReturnContext::TagArgument => write!(
                        f,
                        "`return` is not allowed in a tag argument — tag arguments must be \
                         compile-time constant expressions"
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

/// Diagnostic severity used by compiler2 TIR diagnostics.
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

/// Recognize a path that reflection used to answer to and no longer does.
///
/// `reflect` used to sit inside the `baml` stdlib, and runtime type values
/// used to hang off a bare `type` prefix. Both moved: reflection is a root
/// package, and the type-value API is `reflect.Type`. Every old spelling now
/// resolves nowhere, which would otherwise read as an ordinary typo. Returns
/// the error that names the replacement, or `None` for a genuinely unknown
/// name.
///
/// Only failed lookups reach this: a local, parameter, or field actually named
/// `type` still resolves normally and never gets here.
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

/// Primary location for a diagnostic — either an expression, a statement,
/// or a raw source span (for type annotations that lack an `ExprId`).
/// "Did you mean" candidates for an unknown member/field name: fuzzy-scored
/// against the declared names (TIR's `similar_name_suggestions`, verbatim).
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
    /// The member-name portion of a `MemberAccess` expression (after the dot).
    ExprMember(ExprId),
    /// A specific segment of a multi-segment `Path` expression.
    /// `ExprSegment(path_id, segment_idx)` resolves to `path_segment_span(path_id, segment_idx)`.
    ExprSegment(ExprId, usize),
    /// A lambda parameter name, keyed by its lambda expression and declaration index.
    LambdaParameter(ExprId, usize),
    Stmt(StmtId),
    TypeAnnot(TypeAnnotId),
    /// A pattern's span (`hir_ty`'s emissions stay arena-anchored; TIR
    /// resolved pattern spans eagerly through its held source map).
    Pat(baml_compiler2_ast::PatId),
    /// A written body type reference, resolved through the owning body's
    /// source map at render time. Declaration type-reference ids have a
    /// distinct type and cannot inhabit this location.
    BodyTypeRef(baml_compiler2_hir::body_type_refs::BodyTypeRefId),
    /// The field-NAME portion of an object-literal entry:
    /// `(object_expr, field_value_expr)` resolves through
    /// `object_field_name_span` at render time.
    ObjectFieldName(ExprId, ExprId),
    Span(TextRange),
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

/// Accumulated diagnostics for a single scope inference run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TypeCheckDiagnostics<'db> {
    pub diagnostics: Vec<TirDiagnostic<'db>>,
}

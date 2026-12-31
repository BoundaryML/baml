use baml_base::{FileId, Name, Span};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase, Severity};
use baml_words::{BORROW, GLOBAL, LENDS, OWN, SCOPE};
use text_size::TextRange;

pub const DESTRUCTURING_DOCS_URL: &str = "https://developer.boundaryml.com/baml/book/patterns";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestBlockKind {
    Test,
    Testset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoweringDiagnostic {
    InvalidBuiltinTypeArguments {
        name: String,
        expected: usize,
        got: usize,
        associated_bindings: usize,
        span: TextRange,
    },
    UnparseableType {
        context: String,
        span: TextRange,
    },
    UnsupportedParameterDefault {
        context: String,
        span: TextRange,
    },

    BodyOnBodilessFunction {
        keyword: &'static str,
        span: TextRange,
    },
    BodilessFunctionInBlock {
        keyword: &'static str,
        block: &'static str,
        span: TextRange,
    },
    RustDirectiveWithoutRustFunction {
        directive: String,
        span: TextRange,
    },
    LendsFromNoParameter {
        name: Name,
        span: TextRange,
    },
    /// `borrow [a, ..rest]`: the rest would be a list that nobody owns.
    BorrowOfListPart {
        name: Name,
        span: TextRange,
    },
    OpenThrowsOnBodilessFunction {
        keyword: &'static str,
        span: TextRange,
    },

    EmptyInterpolation {
        span: TextRange,
    },

    WildcardTypeNotAllowed {
        context: String,
        span: TextRange,
    },

    InvalidGlobal {
        reason: &'static str,
        span: TextRange,
    },

    /// A `#[macro]` that was not run before the file was compiled.
    UnexpandedMacro {
        span: TextRange,
    },

    /// A class or type alias named `quote`, where `quote { … }` can be the code of a macro.
    TypeNamedQuote {
        span: TextRange,
    },

    /// A class or type alias named `scope`, where `scope { … }` can be the block that waits for tasks.
    TypeNamedScope {
        span: TextRange,
    },

    /// `macro function` in a class.
    MacroMethod {
        span: TextRange,
    },

    /// A `test`/`testset` block in a body that is no testset's.
    TestOutsideTestset {
        kind: TestBlockKind,
        span: TextRange,
    },

    InvalidAssignmentTarget {
        span: TextRange,
        destructure: bool,
    },

    MissingObjectConstructor {
        span: TextRange,
    },
    InterfaceFieldDeclaredInImplementsBlock {
        interface_name: String,
        field_name: String,
        span: TextRange,
    },

    TypeArgsOnNonPathBase {
        span: TextRange,
    },
    InvalidNumericLiteral {
        error: baml_base::num_lit::IntLitError,
        span: TextRange,
    },
}

impl LoweringDiagnostic {
    pub fn to_diagnostic(&self, file_id: FileId) -> Diagnostic {
        let (id, severity, message, range, label) = match self {
            LoweringDiagnostic::InvalidBuiltinTypeArguments {
                name,
                expected,
                got,
                associated_bindings,
                span,
            } => (
                DiagnosticId::InvalidBuiltinTypeArguments,
                Severity::Error,
                if *associated_bindings == 0 {
                    format!("type `{name}` expects {expected} type argument(s), got {got}")
                } else {
                    format!("builtin type `{name}` does not accept associated-type bindings")
                },
                *span,
                "invalid builtin type arguments",
            ),
            LoweringDiagnostic::UnparseableType { context, span } => (
                DiagnosticId::UnparseableType,
                Severity::Error,
                format!("could not parse type expression for {context}"),
                *span,
                "unparseable type",
            ),
            LoweringDiagnostic::UnsupportedParameterDefault { context, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("parameter defaults are not supported in {context}"),
                *span,
                "default value is not allowed here",
            ),
            LoweringDiagnostic::BodyOnBodilessFunction { keyword, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("a `{keyword} function` has no body: it is implemented outside BAML"),
                *span,
                "remove this body",
            ),
            LoweringDiagnostic::BodilessFunctionInBlock {
                keyword,
                block,
                span,
            } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("a `{keyword} function` cannot be declared in {block}"),
                *span,
                "give the method a body that calls a rust function declared outside the block",
            ),
            LoweringDiagnostic::RustDirectiveWithoutRustFunction { directive, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("`{directive}` applies only to a `rust function`"),
                *span,
                "this function is not a `rust function`",
            ),
            LoweringDiagnostic::BorrowOfListPart { name, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!(
                    "a `{BORROW}` can't name part of a list; write `..` without `{name}`, or \
                     take the list apart with `{OWN}`"
                ),
                *span,
                "only the whole list or single elements can be borrowed",
            ),
            LoweringDiagnostic::LendsFromNoParameter { name, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("`{LENDS}` lists `{name}`, which is not a parameter here"),
                *span,
                "list the parameters that the result borrows from, or fields in them",
            ),
            LoweringDiagnostic::OpenThrowsOnBodilessFunction { keyword, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!(
                    "a `{keyword} function` must declare every error it throws: it has no body \
                     to infer `_` from"
                ),
                *span,
                "name the errors, or write `throws never`",
            ),
            LoweringDiagnostic::EmptyInterpolation { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Warning,
                "empty interpolation ${} has no expression".to_string(),
                *span,
                "expected an expression inside ${…}",
            ),
            LoweringDiagnostic::WildcardTypeNotAllowed { context, span } => (
                DiagnosticId::WildcardTypeNotAllowed,
                Severity::Error,
                format!(
                    "the `_` wildcard type can only be inferred in an `{OWN}` binding or a `throws` clause, not in {context}"
                ),
                *span,
                "`_` cannot be inferred here",
            ),
            LoweringDiagnostic::InvalidGlobal { reason, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!(
                    "invalid `{GLOBAL}`: {reason}; write `{GLOBAL} NAME = value;` or \
                     `{GLOBAL} NAME: Type = value;`"
                ),
                *span,
                "a global variable binds one name",
            ),
            LoweringDiagnostic::UnexpandedMacro { span } => (
                DiagnosticId::MacroError,
                Severity::Error,
                "`#[...]` was not run: this command does not run macros".to_string(),
                *span,
                "this macro was not run",
            ),
            LoweringDiagnostic::TypeNamedScope { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Warning,
                format!(
                    "`{SCOPE} {{}}` and `{SCOPE} {{ name }}` wait for tasks, and do not construct a \
                     type named `{SCOPE}`"
                ),
                *span,
                "rename it, or construct it with its path, which starts with `root.`",
            ),
            LoweringDiagnostic::TypeNamedQuote { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Warning,
                "`quote {}` and `quote { name }` are code for a macro, and do not construct a \
                 type named `quote`"
                    .to_string(),
                *span,
                "rename it, or construct it with its path: `root.quote { ... }`",
            ),
            LoweringDiagnostic::MacroMethod { span } => (
                DiagnosticId::MacroError,
                Severity::Error,
                "a macro cannot be a method".to_string(),
                *span,
                "write the macro outside the class",
            ),
            LoweringDiagnostic::TestOutsideTestset { kind, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "invalid syntax".to_string(),
                *span,
                match kind {
                    TestBlockKind::Test => {
                        "test blocks are only allowed at the top level or inside a testset"
                    }
                    TestBlockKind::Testset => {
                        "testset blocks are only allowed at the top level or inside a testset"
                    }
                },
            ),
            LoweringDiagnostic::InvalidAssignmentTarget { span, destructure } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                if *destructure {
                    format!(
                        "invalid assignment target; the left side of `=` is an expression, \
                         not a pattern. To destructure, use an `{OWN}` pattern: see \
                         {DESTRUCTURING_DOCS_URL}"
                    )
                } else {
                    "invalid assignment target; only a variable, a field, or an index can be \
                     assigned to"
                        .to_string()
                },
                *span,
                "cannot assign to this expression",
            ),
            LoweringDiagnostic::MissingObjectConstructor { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "object construction requires a class or type name".to_string(),
                *span,
                "expected a constructor name before `{`",
            ),
            LoweringDiagnostic::InterfaceFieldDeclaredInImplementsBlock {
                interface_name,
                field_name,
                span,
            } => (
                DiagnosticId::InterfaceFieldDeclaredInImplementsBlock,
                Severity::Error,
                format!(
                    "field `{field_name}` cannot be declared inside `implements {interface_name}`"
                ),
                *span,
                "add a class field, or link it with `field as class_field`",
            ),
            LoweringDiagnostic::TypeArgsOnNonPathBase { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "type arguments can only be applied to a function reference".to_string(),
                *span,
                "specialize a generic function directly, e.g. `foo<int>`",
            ),
            LoweringDiagnostic::InvalidNumericLiteral { error, span } => {
                use baml_base::num_lit::IntLitError;
                (
                    DiagnosticId::InvalidNumericLiteral,
                    Severity::Error,
                    error.message(),
                    *span,
                    match error {
                        IntLitError::UppercaseBasePrefix { .. } => {
                            "base prefixes (`0x`, `0o`, `0b`) are lowercase"
                        }
                        IntLitError::NoDigits => "expected at least one digit",
                        IntLitError::InvalidDigits { .. } => "invalid digit",
                        IntLitError::TooLarge => {
                            "does not fit in `int`; use a `bigint` literal (`n` suffix) for arbitrary precision"
                        }
                    },
                )
            }
        };

        Diagnostic::new(id, severity, message)
            .with_primary(Span { file_id, range }, label)
            .with_phase(DiagnosticPhase::Hir)
    }
}

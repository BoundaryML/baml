use baml_base::{FileId, Span};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase, Severity};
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
    SpecTargetNotFunctionName { span: TextRange },
    UnparseableType {
        context: String,
        span: TextRange,
    },
    UnsupportedParameterDefault { context: String, span: TextRange },

    ReservedLlmParam {
        function_name: String,
        param_name: String,
        reserved_for: &'static str,
        span: TextRange,
    },
    GeneratorBlockInBaml {
        name: Option<String>,
        span: TextRange,
    },
    InstanceofRemoved { span: TextRange },

    BodyOnBodilessFunction {
        keyword: &'static str,
        span: TextRange,
    },
    BodilessFunctionInBlock {
        keyword: &'static str,
        block: &'static str,
        span: TextRange,
    },
    RustDirectiveWithoutRustFunction { directive: String, span: TextRange },
    OpenThrowsOnBodilessFunction {
        keyword: &'static str,
        span: TextRange,
    },

    EmptyInterpolation { span: TextRange },

    WildcardTypeNotAllowed { context: String, span: TextRange },

    InvalidTopLevelLet {
        reason: &'static str,
        span: TextRange,
    },

    IoBuiltinWithoutEffects { span: TextRange },

    MayYieldWithoutDispatches { span: TextRange, may_yield: bool },

    DuplicateDirective {
        directive: &'static str,
        span: TextRange,
    },

    TopLevelLetType { span: TextRange },

    TestOutsideTestset {
        kind: TestBlockKind,
        span: TextRange,
    },

    ConstBindingIntroducer { span: TextRange },

    LetInConstDestructure {
        span: TextRange,
        const_span: TextRange,
    },

    TopLevelLetIntroducer { span: TextRange },

    ReservedConstBindingName { span: TextRange },
    InvalidAssignmentTarget { span: TextRange, destructure: bool },

    MissingObjectConstructor { span: TextRange },
    InterfaceFieldDeclaredInImplementsBlock {
        interface_name: String,
        field_name: String,
        span: TextRange,
    },

    TypeArgsOnNonPathBase { span: TextRange },
    RetryPolicyRemoved { name: String, span: TextRange },

    LlmJinjaPromptRemoved { span: TextRange },

    QuotedPromptInterpolation { span: TextRange },

    TemplateStringRemoved { span: TextRange },

    InvalidLlmClient {
        function_name: String,
        reason: String,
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
            LoweringDiagnostic::SpecTargetNotFunctionName { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "`@spec` applies to a function name: write `Function@spec(...)` without type arguments or parentheses around the name".to_string(),
                *span,
                "not a function name",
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
            LoweringDiagnostic::ReservedLlmParam {
                function_name,
                param_name,
                reserved_for,
                span,
            } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!(
                    "LLM function `{function_name}` cannot declare a parameter named `{param_name}`; `{param_name}` is reserved for {reserved_for}"
                ),
                *span,
                "reserved LLM parameter name",
            ),
            LoweringDiagnostic::GeneratorBlockInBaml { name, span } => {
                let what = match name {
                    Some(n) => format!("`generator {n}`"),
                    None => "this `generator` block".to_string(),
                };
                return Diagnostic::new(
                    DiagnosticId::GeneratorBlockUnsupported,
                    Severity::Warning,
                    format!(
                        "{what} is ignored: code generators are configured in `baml.toml` now. \
                         Move it to a `[generator.<name>]` section in `baml.toml`."
                    ),
                )
                .with_primary(
                    Span {
                        file_id,
                        range: *span,
                    },
                    "move this to baml.toml",
                )
                .with_phase(DiagnosticPhase::Hir);
            }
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
            LoweringDiagnostic::InstanceofRemoved { span } => (
                DiagnosticId::RemovedFeature,
                Severity::Error,
                "`instanceof` is no longer supported. Use a `match` expression for type checking instead.".to_string(),
                *span,
                "use `match` instead",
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
                    "the `_` wildcard type can only be inferred in a `let` binding or a `throws` clause, not in {context}"
                ),
                *span,
                "`_` cannot be inferred here",
            ),
            LoweringDiagnostic::InvalidTopLevelLet { reason, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("invalid top-level `const`: {reason}"),
                *span,
                "a global variable binds one name: `const NAME = value;` or `const NAME: Type = value;`",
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
            LoweringDiagnostic::DuplicateDirective { directive, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("`//baml:{directive}` is declared more than once"),
                *span,
                "list everything in one directive",
            ),
            LoweringDiagnostic::IoBuiltinWithoutEffects { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "a `$rust_io_function` must declare its effects".to_string(),
                *span,
                "add `//baml:effects <Tag>...` (or `//baml:effects none`) above the function",
            ),
            LoweringDiagnostic::MayYieldWithoutDispatches { span, may_yield } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                if *may_yield {
                    "a `//baml:may_yield` native must declare what it dispatches to".to_string()
                } else {
                    "only a `//baml:may_yield` native can dispatch to BAML code".to_string()
                },
                *span,
                if *may_yield {
                    "add `//baml:dispatches <method>...` (or `//baml:dispatches none`) above the function"
                } else {
                    "remove `//baml:dispatches`, or mark the function `//baml:may_yield`"
                },
            ),
            LoweringDiagnostic::TopLevelLetType { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "`let type` binds a type for the rest of a block, so it is only allowed inside a body"
                    .to_string(),
                *span,
                "move this binding into a function body",
            ),
            LoweringDiagnostic::ConstBindingIntroducer { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Warning,
                "`const` is currently treated like `let`; BAML does not enforce immutability yet. Use `let` for current BAML semantics.".to_string(),
                *span,
                "`const` behaves like `let` for now",
            ),
            LoweringDiagnostic::LetInConstDestructure { span, .. } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "a destructure started with `const` binds only with `const`".to_string(),
                *span,
                "write `const` here, or start the destructure with `let` to mix introducers",
            ),
            LoweringDiagnostic::TopLevelLetIntroducer { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "global variables are declared with `const`: `const NAME = value;`".to_string(),
                *span,
                "write `const` here; `let` is only allowed inside a body",
            ),
            LoweringDiagnostic::ReservedConstBindingName { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "`const` is reserved and cannot be used as a binding name".to_string(),
                *span,
                "`const` is reserved here",
            ),
            LoweringDiagnostic::InvalidAssignmentTarget { span, destructure } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                if *destructure {
                    format!(
                        "invalid assignment target; the left side of `=` is an expression, \
                         not a pattern. To destructure, use a `let` pattern: see \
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
            LoweringDiagnostic::RetryPolicyRemoved { name, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!(
                    "`retry_policy` blocks are removed; wrap the client instead: \
                     `const Reliable = ai.clients.Retry.new(<inner>, max_attempts = ...);` \
                     (`{name}` has no effect)"
                ),
                *span,
                "retry composes at the client boundary now",
            ),
            LoweringDiagnostic::LlmJinjaPromptRemoved { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "Jinja `#\"...\"#` prompts are no longer supported. Use a backtick prompt with `${...}` interpolation instead."
                    .to_string(),
                *span,
                "use a backtick prompt instead",
            ),
            LoweringDiagnostic::QuotedPromptInterpolation { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Warning,
                r#"`${...}` in a quoted prompt is sent to the model as literal text — `"..."` strings do not interpolate. Use a backtick prompt to interpolate, or write `\${...}` in a backtick prompt to keep the literal `${`."#
                    .to_string(),
                *span,
                "literal text here, not an interpolation",
            ),
            LoweringDiagnostic::TemplateStringRemoved { span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                "`template_string` declarations are no longer supported. Use a function returning a backtick string instead."
                    .to_string(),
                *span,
                "use a function returning a backtick string instead",
            ),
            LoweringDiagnostic::InvalidLlmClient {
                function_name,
                reason,
                span,
            } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!("LLM function `{function_name}` has an unusable `client`: {reason}"),
                *span,
                "use a \"provider/model\" string or an expression evaluating to ai.Client",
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

        let diagnostic =
            Diagnostic::new(id, severity, message).with_primary(Span { file_id, range }, label);
        let diagnostic = match self {
            Self::LetInConstDestructure { const_span, .. } => diagnostic.with_secondary(
                Span {
                    file_id,
                    range: *const_span,
                },
                "the destructure starts with `const` here",
            ),
            _ => diagnostic,
        };
        diagnostic.with_phase(DiagnosticPhase::Hir)
    }
}

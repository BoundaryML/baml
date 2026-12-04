//! Diagnostics emitted during CST → AST lowering.
//!
//! Uses `TextRange` (file-relative) — `FileId` is added at the conversion
//! boundary in `check_file()`.

use baml_base::{FileId, Span};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase, Severity};
use text_size::TextRange;

/// The book chapter on patterns and destructuring, linked from
/// [`LoweringDiagnostic::InvalidAssignmentTarget`].
pub const DESTRUCTURING_DOCS_URL: &str = "https://developer.boundaryml.com/baml/book/patterns";

/// Which keyword a test block was written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestBlockKind {
    Test,
    Testset,
}

/// Diagnostic emitted during CST → AST lowering.
///
/// These are structural problems ("missing name token", "unparseable type")
/// rather than semantic ones ("duplicate definition", "type mismatch").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoweringDiagnostic {
    /// Builtin aliases have a fixed arity and no associated bindings. Report
    /// these before AST lowering erases their written type arguments.
    InvalidBuiltinTypeArguments {
        name: String,
        expected: usize,
        got: usize,
        associated_bindings: usize,
        span: TextRange,
    },
    /// `expr@spec(…)` whose `expr` is not a bare function name (`f<T>@spec`,
    /// `(f)@spec`): a companion is named, not computed.
    SpecTargetNotFunctionName { span: TextRange },
    /// A type expression could not be parsed — lowered to `TypeExpr::Unknown`.
    UnparseableType {
        context: String, // "field `Foo.bar`", "return type", "parameter `x`"
        span: TextRange,
    },
    /// A parameter default was parsed in a context that does not support defaults.
    UnsupportedParameterDefault { context: String, span: TextRange },

    /// A user-authored LLM function parameter collides with a binding owned by
    /// the compiler's LLM lowering.
    ReservedLlmParam {
        function_name: String,
        param_name: String,
        reserved_for: &'static str,
        span: TextRange,
    },
    /// A `generator { … }` block was found in `.baml`. Code generators are
    /// now configured in `baml.toml` under `[generator.<name>]`; the block is
    /// ignored. Carries the optional generator name for the message.
    GeneratorBlockInBaml {
        name: Option<String>,
        span: TextRange,
    },
    /// The client's `provider` value is not a recognized provider name.    /// A client is missing required provider-specific options.    /// A `"..."`, backtick, or `b"..."` literal contains an unknown or    /// The `instanceof` operator was used; it has been removed. Use `match` instead.
    InstanceofRemoved { span: TextRange },

    /// A `${}` interpolation with no expression inside.
    EmptyInterpolation { span: TextRange },

    /// The `_` wildcard type was used in a position where it cannot be inferred
    /// (a signature, field, or alias type, as opposed to a `let` binding
    /// annotation or a `throws`-clause member).
    WildcardTypeNotAllowed { context: String, span: TextRange },

    /// A `:` type ascription was applied to a pattern that doesn't accept
    /// one. Only `let x: T` and `[…]: T` are supported. Things like
    /// `_: T`, `int: T`, `Class { … }: T`, `(a | b): T`, and progressive
    /// chains (`let x: T1: T2`) are all rejected.
    InvalidPatternAscription {
        reason: &'static str,
        span: TextRange,
    },

    /// A file-scope binding that does not bind exactly one name: a
    /// destructure, a wildcard, an alias chain, or a `const … else`. A global
    /// variable is one named binding (optionally annotated with `: T`);
    /// `reason` says which rule the declaration broke.
    InvalidTopLevelLet {
        reason: &'static str,
        span: TextRange,
    },

    /// A `$rust_io_function` without a `//baml:effects` declaration
    /// (BEP-91): every IO builtin states what it does outside the engine.
    IoBuiltinWithoutEffects { span: TextRange },

    /// A `//baml:may_yield` native without a `//baml:dispatches` declaration,
    /// or a declaration on a native that cannot call back (BEP-91).
    MayYieldWithoutDispatches { span: TextRange, may_yield: bool },

    /// A declaration with more than one `//baml:<directive>` of a kind that
    /// takes a payload (`effects`, `dispatches`): only one is read.
    DuplicateDirective {
        directive: &'static str,
        span: TextRange,
    },

    /// A `let type` binding at file scope. It binds a runtime type for the
    /// rest of a block, and a file has no block for it to bind in.
    TopLevelLetType { span: TextRange },

    /// A `test`/`testset` block in a body that is no testset's.
    TestOutsideTestset {
        kind: TestBlockKind,
        span: TextRange,
    },

    /// `const` currently parses as a non-immutable alias for `let`.
    ConstBindingIntroducer { span: TextRange },

    LetInConstDestructure {
        span: TextRange,
        const_span: TextRange,
    },

    /// `let` introducing a global variable. A global is declared with `const`;
    /// `let` declares a reassignable binding, which only a body has.
    TopLevelLetIntroducer { span: TextRange },

    /// `const` is reserved as future language surface and cannot be used as a
    /// binding name.
    ReservedConstBindingName { span: TextRange },
    /// The left-hand side of an assignment (`=`, `+=`, …) is not a place:
    /// e.g. `[x, y] = [1, 2]` or `P { a: a } = mk()`. BAML destructures with
    /// `let` patterns (`let P { a, b } = v;`, `let P { a: let other_a, b } =
    /// v;`); the left-hand side of an assignment is an expression, so these
    /// are a class or array *literal*, not a pattern. Without this diagnostic
    /// the store went into a temporary and the statement silently did
    /// nothing. `destructure` is set for a plain `=` into a class or array
    /// literal, which reads as a destructure; the message then links to
    /// [`DESTRUCTURING_DOCS_URL`].
    InvalidAssignmentTarget { span: TextRange, destructure: bool },

    /// Parser recovery produced an object-literal node without a constructor
    /// identifier. The AST cannot represent a constructor-less object, so the
    /// expression lowers to `Missing` and this diagnostic preserves the error.
    MissingObjectConstructor { span: TextRange },
    /// Field declarations inside `implements` blocks are the obsolete
    /// qualified-field model. Interface fields are satisfied by class fields
    /// or explicit `field as class_field` links.
    InterfaceFieldDeclaredInImplementsBlock {
        interface_name: String,
        field_name: String,
        span: TextRange,
    },

    /// Type arguments (`<...>`) were applied to an expression that is not a
    /// plain function reference (e.g. `(foo)<int>`). Only a path reference to a
    /// generic function may be specialized into a value (`foo<int>`).
    TypeArgsOnNonPathBase { span: TextRange },
    /// A legacy `client<llm> Name { ... }` config block. Removed: clients are
    /// plain values now — `client Name = <expr>;`.
    ///
    /// `provider` is the block's own `provider` value when it had one, so the
    /// suggested replacement names the class that actually speaks to that
    /// provider; see this module's private `client_replacement_expr`.
    ClientBlockRemoved {
        name: String,
        provider: Option<String>,
        span: TextRange,
    },

    /// A legacy `retry_policy` block. Removed: retry composes at the client
    /// boundary via `ai.Retry.new(inner, ...)`.
    RetryPolicyRemoved { name: String, span: TextRange },

    /// A legacy Jinja `#"..."#` prompt on an LLM function. Removed: prompts
    /// are backtick templates.
    LlmJinjaPromptRemoved { span: TextRange },

    /// A `${` in a quoted LLM prompt. Regular strings do not interpolate, so
    /// the marker reaches the model as literal text — almost always a prompt
    /// ported from a form where it did interpolate.
    QuotedPromptInterpolation { span: TextRange },

    /// A legacy `template_string` declaration. Removed: use a function
    /// returning a backtick string.
    TemplateStringRemoved { span: TextRange },

    /// The LLM function's `client` value cannot be used: unknown provider
    /// prefix, a string without a `provider/model` shape, or the removed
    /// unquoted shorthand.
    InvalidLlmClient {
        function_name: String,
        reason: String,
        span: TextRange,
    },
    /// A numeric literal token failed validation (`baml_base::num_lit`):
    /// uppercase base prefix, no digits after the prefix, a digit invalid
    /// for the base, or an integer magnitude exceeding `i64::MAX`. For
    /// `InvalidDigits` one diagnostic is pushed per offending digit, with
    /// `span` covering just that digit.
    InvalidNumericLiteral {
        error: baml_base::num_lit::IntLitError,
        span: TextRange,
    },
}

/// The client expression a removed `client<llm>` block should become, given the
/// block's own `provider` value.
///
/// The suggestion is the whole point of the diagnostic, so it has to name the
/// class that speaks the provider's protocol: telling the author of an
/// `anthropic` block to write `openai.ResponsesClient` is migration guidance
/// that changes behavior. The mapping is the legacy `provider` name -> the
/// native client, and it is deliberately the same set the `"provider/model"`
/// shorthand resolves (`SHORTHAND_PROVIDERS` in `lower_cst.rs`).
///
/// An unrecognized or absent provider keeps the generic `OpenAI` suggestion:
/// there is nothing better to say, and it is still a valid client expression.
///
/// KNOWN GAP: the composite providers only get a shape, not their configured
/// `strategy` list — the diagnostic does not carry the block's option values.
fn client_replacement_expr(provider: Option<&str>) -> &'static str {
    match provider.map(str::trim).map(|p| p.trim_matches('"')) {
        Some("anthropic") => "anthropic.Client.new(model = \"...\")",
        Some("google-ai" | "google" | "gemini") => "google.GeminiClient.new(model = \"...\")",
        Some("vertex-ai" | "vertex") => "google.VertexClient.new(model = \"...\")",
        Some("aws-bedrock" | "bedrock") => "aws.BedrockClient.new(model = \"...\")",
        Some("azure-openai" | "azure") => {
            "openai.AzureClient.new(model = \"...\", base_url = \"...\")"
        }
        Some("ollama") => "openai.OllamaClient.new(model = \"...\")",
        Some("openrouter") => "openai.OpenRouterClient.new(model = \"...\")",
        Some("openai-generic") => "openai.GenericClient.new(model = \"...\", base_url = \"...\")",
        Some("openai-chat") => "openai.ChatClient.new(model = \"...\")",
        Some("fallback") => "ai.Fallback.new(members = [FirstClient, SecondClient])",
        Some("round-robin") => "ai.RoundRobin.new(members = [FirstClient, SecondClient])",
        _ => "openai.ResponsesClient.new(model = \"...\")",
    }
}

impl LoweringDiagnostic {
    /// Convert to the shared `Diagnostic` type for rendering.
    ///
    /// `file_id` is the file this diagnostic was produced in — needed to
    /// construct `Span` values from the stored `TextRange`s.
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
            LoweringDiagnostic::InstanceofRemoved { span } => (
                DiagnosticId::RemovedFeature,
                Severity::Error,
                "`instanceof` is no longer supported. Use a `match` expression for type checking instead.".to_string(),
                *span,
                "use `match` instead",
            ),
            LoweringDiagnostic::EmptyInterpolation { span } => (
                DiagnosticId::InvalidSyntax,
                // Advisory, not fatal: an empty `${}` renders to the empty
                // string (a valid, if pointless, template). Pre-canary the HIR
                // pipeline let this through; canary made severity authoritative,
                // so keep it a warning to preserve the render-empty behavior
                // (see bex_engine backtick_case_c_empty_interp_renders_empty).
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
            LoweringDiagnostic::InvalidPatternAscription { reason, span } => (
                DiagnosticId::TypeMismatch,
                Severity::Error,
                format!("invalid pattern type ascription: {reason}"),
                *span,
                "type ascription not allowed here",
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
            LoweringDiagnostic::ClientBlockRemoved {
                name,
                provider,
                span,
            } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!(
                    "`client<llm>` config blocks are removed; declare a client value instead: \
                     `client {name} = {replacement};` \
                     (compose reliability with ai.Retry / ai.Fallback / ai.RoundRobin)",
                    replacement = client_replacement_expr(provider.as_deref()),
                ),
                *span,
                "replace with `client Name = <expr>;`",
            ),
            LoweringDiagnostic::RetryPolicyRemoved { name, span } => (
                DiagnosticId::InvalidSyntax,
                Severity::Error,
                format!(
                    "`retry_policy` blocks are removed; wrap the client instead: \
                     `client Reliable = ai.Retry.new(<inner>, max_attempts = ...);` \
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
                // Advisory: the prompt is well-formed and renders, it just
                // renders the marker verbatim. Erroring would reject prompts
                // that legitimately want a literal `${`.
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

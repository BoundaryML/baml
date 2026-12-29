//! Opt-in golden coverage. Adding a corpus file never opts it into IR or
//! formatter snapshots. Keep examples small and state the regression each
//! phase protects; the complete corpus is still checked, emitted and formatted.

pub(super) struct Example {
    pub path: &'static str,
    /// MIR: source-level names. Bytecode: fully qualified emitted names.
    /// HIR/formatter select the whole source file, so this is empty.
    pub functions: &'static [&'static str],
    pub reason: &'static str,
}

pub(super) const HIR: &[Example] = &[
    Example {
        path: "fixtures/namespaces_nested/main.baml",
        functions: &[],
        reason: "Cross-namespace name resolution and item expansion.",
    },
    Example {
        path: "fixtures/llm_spec_mode/main.baml",
        functions: &[],
        reason: "LLM spec and tool companion desugaring.",
    },
    Example {
        path: "fixtures/testset_dynamic/main.baml",
        functions: &[],
        reason: "Dynamic testset registry expansion.",
    },
    Example {
        path: "fixtures/optional_function_parameters/main.baml",
        functions: &[],
        reason: "Default-argument parameter lowering.",
    },
    Example {
        path: "fixtures/method_explicit_type_args/method_explicit_type_args.baml",
        functions: &[],
        reason: "Explicit generic method arguments.",
    },
    Example {
        path: "fixtures/numeric_literal_method_call/numeric_literal_method_call.baml",
        functions: &[],
        reason: "Numeric literal receivers remain values, not malformed member bases.",
    },
];

pub(super) const MIR: &[Example] = &[
    Example {
        path: "fixtures/short_circuit_locals/short_circuit_locals.baml",
        functions: &[
            "chained_and",
            "coalesced_lengths_compared_apart",
            "conditional_short_circuit_in_loop",
            "mixed_join",
        ],
        reason: "Short-circuit joins and loop-carried locals.",
    },
    Example {
        path: "fixtures/lambda_basic/lambda_basic.baml",
        functions: &["test_capture", "test_nested"],
        reason: "Captured values and nested lambda lowering.",
    },
    Example {
        path: "fixtures/catch_throw/catch_throw.baml",
        functions: &["SingleCatchWildcard", "CatchWithFallback"],
        reason: "Catch handlers and chained error dispatch.",
    },
    Example {
        path: "fixtures/json_to_from_string_generic_forwarding/json_to_from_string_generic_forwarding.baml",
        functions: &["fetch_as"],
        reason: "Forwarded runtime type argument remains TypeArgRef(0).",
    },
    Example {
        path: "fixtures/json_to_from_string_concrete/json_to_from_string_concrete.baml",
        functions: &["serialize_user", "deserialize_user"],
        reason: "Concrete type load for decoding, no type argument for encoding.",
    },
    Example {
        path: "fixtures/patterns_new/patterns_new.baml",
        functions: &[
            "or_with_repeated_typed_binding",
            "chain_narrow_then_wildcard",
        ],
        reason: "Or-pattern bindings and narrowed match fallthrough.",
    },
    Example {
        path: "fixtures/parser_statements/while_loop.baml",
        functions: &["simple_while_loop"],
        reason: "Loop backedge and mutable local lowering.",
    },
    Example {
        path: "fixtures/llm_quoted_prompt/main.baml",
        functions: &["QuotedPrompt", "BacktickPrompt"],
        reason: "Both prompt syntaxes emit real executable bodies.",
    },
];

pub(super) const FORMATTER: &[Example] = &[
    Example {
        path: "fixtures/top_level_header_comment/repro.baml",
        functions: &[],
        reason: "A leading `//#` line comment stays above its function.",
    },
    Example {
        path: "fixtures/parser_expressions/precedence.baml",
        functions: &[],
        reason: "Expression precedence and parentheses.",
    },
    Example {
        path: "fixtures/parser_statements/if_statements.baml",
        functions: &[],
        reason: "Conditional block layout.",
    },
    Example {
        path: "fixtures/parser_statements/for_loops.baml",
        functions: &[],
        reason: "Loop formatting.",
    },
    Example {
        path: "fixtures/backtick_dedent/main.baml",
        functions: &[],
        reason: "Multiline prompt dedenting.",
    },
    Example {
        path: "fixtures/backtick_strings/main.baml",
        functions: &[],
        reason: "Backtick interpolation and escapes.",
    },
    Example {
        path: "fixtures/comment_in_type/comment_in_type.baml",
        functions: &[],
        reason: "Comments inside types.",
    },
    Example {
        path: "fixtures/type_annotation/type_positions.baml",
        functions: &[],
        reason: "Type annotations in declaration positions.",
    },
    Example {
        path: "fixtures/lambda_fat_arrow/lambda_fat_arrow.baml",
        functions: &[],
        reason: "Lambda syntax normalization.",
    },
    Example {
        path: "fixtures/patterns_new/patterns_new.baml",
        functions: &[],
        reason: "Match patterns and guards.",
    },
    Example {
        path: "fixtures/testset_nested/main.baml",
        functions: &[],
        reason: "Nested test syntax.",
    },
    Example {
        path: "fixtures/method_explicit_type_args/method_explicit_type_args.baml",
        functions: &[],
        reason: "Generic method arguments.",
    },
];

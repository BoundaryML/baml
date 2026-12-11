//! `baml_compiler2_ast` — Concrete AST structs and CST → AST lowering.
//!
//! This crate isolates all CST messiness in one boundary layer. After
//! `lower_file` returns, the CST is never needed again — all structural
//! content is owned by the returned `Vec<Item>`.
//!
//! No Salsa dependency. Everything downstream works with owned data and
//! can be constructed directly in tests without parsing.

pub mod ast;
pub(crate) mod companions;
pub(crate) mod lower_cst;
pub(crate) mod lower_expr_body;
pub mod lower_tree;
pub(crate) mod lower_type_expr;
pub mod lowering_diagnostic;
pub mod traverse;

pub use ast::*;
/// Decode common escape sequences in a quoted string literal body.
///
/// Re-exported from [`baml_base::escape::unescape_string_literal`] so existing
/// callers don't need to change their import path.
pub use baml_base::escape::unescape_string_literal;
pub use companions::is_injected_llm_param;
pub use lower_cst::{
    SHORTHAND_PROVIDERS, init_test_key_from_path, is_init_test_function, synthesize_test_list_let,
    test_file_global_name, test_site_key,
};
pub use lower_expr_body::EnvVarRef;
pub use lowering_diagnostic::LoweringDiagnostic;
// Re-exported so callers of `TypeExprKind::at(span)` can name the span type
// without depending on `text_size` directly.
pub use text_size::TextRange;
pub use traverse::BodyNode;

/// The BEP-044 `default` receiver keyword. Inside an `implements` block,
/// `default.method(...)` invokes the interface's *default* method body,
/// deliberately bypassing the class's override. It is a **contextual** keyword:
/// the lexer produces an ordinary identifier, and TIR/MIR recognize it by name
/// at the root of a path — so a local named `default` shadows it. This constant
/// is the single source of truth for that spelling; prefer the
/// `is_default_receiver_root` helpers over comparing the literal string.
pub const DEFAULT_RECEIVER_KEYWORD: &str = "default";

/// Parse a quoted string attribute value into its runtime string.
///
/// The input is the raw, still-quoted token text as it appears in
/// [`RawAttributeArg::value`]. Returns `None` if the value is not a recognized
/// string literal. This is the single source of truth for turning an
/// `@alias`/`@description` argument into the value used both by the emitter
/// (for the runtime alias) and by HIR validation (for effective-key collision
/// detection), so the two agree on quote/escape/raw-string normalization.
pub fn parse_string_attr_value(raw: &str) -> Option<String> {
    // Double-quoted string: "text"
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        return Some(unescape_string_literal(&raw[1..raw.len() - 1]));
    }
    // Single-quoted string: 'text'
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Some(unescape_string_literal(&raw[1..raw.len() - 1]));
    }

    None
}

/// Push diagnostics for a failed numeric literal. `InvalidDigits` gets one
/// diagnostic per offending digit with a one-character span (rustc-style);
/// every other error spans the whole token.
fn push_num_lit_error(
    error: baml_base::num_lit::IntLitError,
    token_range: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) {
    use baml_base::num_lit::IntLitError;
    if let IntLitError::InvalidDigits { positions, .. } = &error {
        for (offset, ch) in positions {
            let offset = u32::try_from(*offset).expect("literal token exceeds u32 length");
            let start = token_range.start() + text_size::TextSize::from(offset);
            let span = text_size::TextRange::new(start, start + text_size::TextSize::of(*ch));
            diags.push(LoweringDiagnostic::InvalidNumericLiteral {
                error: error.clone(),
                span,
            });
        }
    } else {
        diags.push(LoweringDiagnostic::InvalidNumericLiteral {
            error,
            span: token_range,
        });
    }
}

/// Lower the raw text of an `INTEGER_LITERAL` token (`42`, `1_000`, `0xFF`,
/// `0o755`, `0b1010`) into its value, emitting diagnostics for invalid
/// literals and returning `0` as the placeholder (compilation already
/// failed). Signs are handled by callers.
pub fn lower_int_literal(
    text: &str,
    token_range: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) -> i64 {
    match baml_base::num_lit::parse_int_literal(text) {
        Ok(v) => v,
        Err(e) => {
            push_num_lit_error(e, token_range, diags);
            0
        }
    }
}

/// [`lower_int_literal`] for a literal written directly under a unary minus:
/// its negative value, which reaches `i64::MIN`.
pub fn lower_negated_int_literal(
    text: &str,
    token_range: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) -> i64 {
    match baml_base::num_lit::parse_negated_int_literal(text) {
        Ok(v) => v,
        Err(e) => {
            push_num_lit_error(e, token_range, diags);
            0
        }
    }
}

/// Lower the raw text of a `BIGINT_LITERAL` token (digits plus trailing
/// lowercase `n` suffix, e.g. `42n` or `0xFFn`) into a
/// [`num_bigint::BigInt`], emitting diagnostics for invalid literals and
/// returning `0` as the placeholder. The lexer guarantees the suffix is
/// present, so its absence panics with `unreachable!`.
pub fn lower_bigint_literal(
    text: &str,
    token_range: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) -> num_bigint::BigInt {
    let digits = text
        .strip_suffix('n')
        .unwrap_or_else(|| unreachable!("BIGINT_LITERAL missing 'n' suffix: {text:?}"));
    match baml_base::num_lit::parse_bigint_literal_with_max_bits(digits, baml_type::MAX_BIGINT_BITS)
    {
        Ok(v) => v,
        Err(e) => {
            push_num_lit_error(e, token_range, diags);
            num_bigint::BigInt::from(0)
        }
    }
}

// `unescape_string_literal` lives in `baml_base::escape` and is re-exported
// above. The pre-merge canary copy was dropped here in favor of the shared
// implementation introduced by BEP-049 M1.
#[cfg(test)]
mod tests {
    use baml_syntax::nodes::FileTree;

    use crate::{
        ast::{BuiltinKind, Expr, FunctionBodyDef, Item, Stmt, TypeExpr, TypeExprKind},
        lower_tree::lower_file,
        unescape_string_literal,
    };

    #[test]
    fn unescape_string_literal_decodes_supported_escapes() {
        assert_eq!(unescape_string_literal(r"line\nbreak"), "line\nbreak");
        assert_eq!(unescape_string_literal(r"tab\there"), "tab\there");
        assert_eq!(unescape_string_literal(r"cr\rhere"), "cr\rhere");
        assert_eq!(unescape_string_literal(r"nul\0here"), "nul\0here");
        assert_eq!(unescape_string_literal(r"back\\slash"), "back\\slash");
        assert_eq!(unescape_string_literal(r#"a\"b"#), "a\"b");
    }

    #[test]
    fn unescape_string_literal_decodes_code_point_escapes() {
        assert_eq!(unescape_string_literal(r"\x41"), "A");
        assert_eq!(unescape_string_literal(r"\u0041\u{42}"), "AB");
    }

    #[test]
    fn unescape_string_literal_preserves_unknown_sequences() {
        assert_eq!(unescape_string_literal(r"\d+"), "\\d+");
    }

    #[test]
    fn unescape_string_literal_preserves_trailing_backslash() {
        assert_eq!(unescape_string_literal("trailing\\"), "trailing\\");
    }

    #[test]
    fn unescape_string_literal_handles_empty_and_plain_text() {
        assert_eq!(unescape_string_literal(""), "");
        assert_eq!(unescape_string_literal("plain text"), "plain text");
    }

    /// Build a `TypeExpr` value for use in `assert_eq!` comparisons.
    /// All spans are zeroed:
    ///
    /// ```ignore
    /// type_expr!(Path("Foo"))
    /// type_expr!(Union((Path("A")), (List(String))))
    /// ```
    macro_rules! type_expr {
        // ── Leaves ──
        (Int) => { TypeExprKind::Int.at(text_size::TextRange::default()) };
        (Bigint) => { TypeExprKind::Bigint.at(text_size::TextRange::default()) };
        (Float) => { TypeExprKind::Float.at(text_size::TextRange::default()) };
        (String) => { TypeExprKind::String.at(text_size::TextRange::default()) };
        (Bool) => { TypeExprKind::Bool.at(text_size::TextRange::default()) };
        (Null) => { TypeExprKind::Null.at(text_size::TextRange::default()) };
        (Never) => { TypeExprKind::Never.at(text_size::TextRange::default()) };

        // ── Path ──
        (Path($name:expr)) => {
            TypeExprKind::Path {
                path: baml_base::Path::bare(baml_base::Name::new($name)),
                generic_args: vec![],
                associated_type_bindings: vec![],
            }
            .at(text_size::TextRange::default())
        };

        // ── Containers ──
        (Optional($($inner:tt)+)) => {
            TypeExprKind::Optional {
                inner: Box::new(type_expr!($($inner)+)),
            }
            .at(text_size::TextRange::default())
        };
        (List($($inner:tt)+)) => {
            TypeExprKind::List {
                inner: Box::new(type_expr!($($inner)+)),
            }
            .at(text_size::TextRange::default())
        };

        // ── Union: each variant is wrapped in parens ──
        (Union($(($($variant:tt)+)),+ $(,)?)) => {
            TypeExprKind::Union {
                variants: vec![$(type_expr!(($($variant)+))),+],
            }
            .at(text_size::TextRange::default())
        };

        // ── Paren passthrough: ((Int)) → type_expr!(Int) ──
        (($($inner:tt)+)) => {
            type_expr!($($inner)+)
        };
    }

    /// Strip all `TextRange` spans from a `TypeExpr` tree (recursively),
    /// replacing them with `TextRange::default()`. This allows `assert_eq!`
    /// comparison against hand-built expected values.
    fn strip_spans(expr: &TypeExpr) -> TypeExpr {
        let __stripped = match &expr.kind {
            TypeExprKind::Int => TypeExprKind::Int,
            TypeExprKind::Bigint => TypeExprKind::Bigint,
            TypeExprKind::Float => TypeExprKind::Float,
            TypeExprKind::String => TypeExprKind::String,
            TypeExprKind::Bool => TypeExprKind::Bool,
            TypeExprKind::Null => TypeExprKind::Null,
            TypeExprKind::Uint8Array => TypeExprKind::Uint8Array,
            TypeExprKind::Never => TypeExprKind::Never,
            TypeExprKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => TypeExprKind::Path {
                path: path.clone(),
                generic_args: generic_args.iter().map(strip_spans).collect(),
                associated_type_bindings: associated_type_bindings
                    .iter()
                    .map(|binding| crate::ast::AssociatedTypeBinding {
                        name: binding.name.clone(),
                        ty: Box::new(strip_spans(&binding.ty)),
                    })
                    .collect(),
            },
            TypeExprKind::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => TypeExprKind::AssociatedTypeProjection {
                base: Box::new(strip_spans(base)),
                interface: interface
                    .as_ref()
                    .map(|interface| Box::new(strip_spans(interface))),
                member: member.clone(),
            },
            TypeExprKind::Optional { inner } => TypeExprKind::Optional {
                inner: Box::new(strip_spans(inner)),
            },
            TypeExprKind::List { inner } => TypeExprKind::List {
                inner: Box::new(strip_spans(inner)),
            },
            TypeExprKind::Map { key, value } => TypeExprKind::Map {
                key: Box::new(strip_spans(key)),
                value: Box::new(strip_spans(value)),
            },
            TypeExprKind::Union { variants } => TypeExprKind::Union {
                variants: variants.iter().map(strip_spans).collect(),
            },
            TypeExprKind::Tuple { elements } => TypeExprKind::Tuple {
                elements: elements.iter().map(strip_spans).collect(),
            },
            TypeExprKind::Literal { value } => TypeExprKind::Literal {
                value: value.clone(),
            },
            TypeExprKind::Function {
                params,
                ret,
                throws,
            } => TypeExprKind::Function {
                params: params
                    .iter()
                    .map(|p| crate::ast::FunctionTypeParam {
                        name: p.name.clone(),
                        optional: p.optional,
                        ty: strip_spans(&p.ty),
                    })
                    .collect(),
                ret: Box::new(strip_spans(ret)),
                throws: throws.as_ref().map(|throws| Box::new(strip_spans(throws))),
            },
            TypeExprKind::Unknown => TypeExprKind::Unknown,
            TypeExprKind::Type => TypeExprKind::Type,
            TypeExprKind::Error => TypeExprKind::Error,
            TypeExprKind::Missing => TypeExprKind::Missing,
            TypeExprKind::Infer => TypeExprKind::Infer,
        };
        __stripped.at(text_size::TextRange::default())
    }

    /// Parse BAML source text that must parse cleanly.
    fn parse(source: &str) -> FileTree {
        let parsed = baml_parser::parse(source);
        assert!(
            parsed.errors.is_empty(),
            "expected no parse errors, got: {:#?}",
            parsed.errors
        );
        parsed.tree
    }

    /// Parse BAML source, errors and all, for the recovery tests.
    fn parse_lenient(source: &str) -> FileTree {
        baml_parser::parse(source).tree
    }

    /// Parse BAML source and lower to AST items.
    pub(super) fn parse_and_lower(source: &str) -> Vec<Item> {
        let tree = parse(source);
        let (items, diags, _env_var_refs) = lower_file(&tree, None, None);
        assert!(diags.is_empty(), "expected no diagnostics, got: {diags:#?}");
        items
    }

    pub(super) fn parse_and_lower_with_diagnostics(
        source: &str,
    ) -> (Vec<Item>, Vec<crate::LoweringDiagnostic>) {
        let tree = parse(source);
        let (items, diags, _env_var_refs) = lower_file(&tree, None, None);
        (items, diags)
    }

    fn parse_and_lower_stdlib_with_diagnostics(
        source: &str,
    ) -> (Vec<Item>, Vec<crate::LoweringDiagnostic>) {
        let tree = parse(source);
        let (items, diags, _env_var_refs) =
            crate::lower_tree::lower_file_with_stdlib(&tree, None, None, true);
        (items, diags)
    }

    /// Lower source written in a removed spelling: the parser's E0098 reports
    /// are the only parse errors allowed, and lowering must add nothing.
    fn lower_removed_syntax(source: &str) -> Vec<Item> {
        let parsed = baml_parser::parse(source);
        assert!(
            !parsed.errors.is_empty()
                && parsed
                    .errors
                    .iter()
                    .all(|error| matches!(error, baml_parser::ParseError::RemovedFeature { .. })),
            "expected only removed-feature parse errors, got: {:#?}",
            parsed.errors
        );
        let (items, diags, _env_var_refs) = lower_file(&parsed.tree, None, None);
        assert!(
            diags.is_empty(),
            "unexpected lowering diagnostics: {diags:#?}"
        );
        items
    }

    /// Generic parameters rendered back to source form (`T extends A & B`), so
    /// one assertion covers both the names and the full conjunction of bounds.
    fn rendered_generic_params(params: &[crate::ast::GenericParam]) -> Vec<String> {
        params
            .iter()
            .map(|param| {
                if param.bounds.is_empty() {
                    return param.name.as_str().to_string();
                }
                let bounds: Vec<String> = param.bounds.iter().map(ToString::to_string).collect();
                format!("{} extends {}", param.name.as_str(), bounds.join(" & "))
            })
            .collect()
    }

    fn first_function(items: Vec<Item>) -> crate::ast::FunctionDef {
        items
            .into_iter()
            .find_map(|item| {
                if let Item::Function(f) = item {
                    Some(f)
                } else {
                    None
                }
            })
            .expect("expected a FunctionDef")
    }

    fn only_type_binding(body: &crate::ast::ExprBody) -> &Stmt {
        let mut bindings = body
            .stmts
            .iter()
            .filter(|(_, stmt)| matches!(stmt, Stmt::TypeBinding { .. }));
        let (_, stmt) = bindings.next().expect("expected a type binding");
        assert!(bindings.next().is_none(), "expected one type binding");
        stmt
    }

    #[test]
    fn let_type_lowers_its_operand_bounds_and_else_block() {
        let function = first_function(parse_and_lower(
            "function main(t: reflect.Type) -> int { let type T extends A & B = t else { return 0 }; 1 }",
        ));
        let Some(crate::ast::FunctionBodyDef::Expr(body, _)) = function.body else {
            panic!("expected expression body")
        };
        let Stmt::TypeBinding {
            name,
            operand,
            bounds,
            else_branch,
        } = only_type_binding(&body)
        else {
            unreachable!()
        };
        assert_eq!(name.as_str(), "T");
        assert!(
            matches!(&body.exprs[*operand], Expr::Path(path) if path.len() == 1 && path[0].as_str() == "t"),
            "operand lowered as {:?}",
            body.exprs[*operand]
        );
        let bounds: Vec<_> = bounds
            .iter()
            .map(|bound| match &bound.kind {
                TypeExprKind::Path { path, .. } => path.to_string(),
                other => panic!("unexpected bound {other:?}"),
            })
            .collect();
        assert_eq!(bounds, ["A", "B"]);
        assert!(matches!(
            else_branch.map(|id| &body.exprs[id]),
            Some(Expr::Block { .. })
        ));
    }

    #[test]
    fn removed_type_statement_binds_nothing() {
        // The parser reports the removed statement (E0098) and lowering
        // leaves it a `Stmt::Missing`: `T` is not bound, so its later uses
        // cascade — the accepted price of not keeping removed syntax alive.
        for source in [
            "function main(t: reflect.Type) -> reflect.Type { type T = unreflect(t); return reflect.Type.of<T>() }",
            "function main() -> int { type T = int[]; 0 }",
        ] {
            let items = lower_removed_syntax(source);
            let Some(crate::ast::FunctionBodyDef::Expr(body, _)) = first_function(items).body
            else {
                panic!("expected expression body")
            };
            assert!(
                !body
                    .stmts
                    .iter()
                    .any(|(_, stmt)| matches!(stmt, Stmt::TypeBinding { .. })),
                "a removed `type` statement binds nothing: {source}"
            );
            assert!(
                body.stmts
                    .iter()
                    .any(|(_, stmt)| matches!(stmt, Stmt::Missing)),
                "the removed statement lowers to `Stmt::Missing`: {source}"
            );
        }
    }

    #[test]
    fn removed_unreflect_lowers_to_the_error_type_without_a_second_diagnostic() {
        // The parser reports every `unreflect` (E0098); lowering only turns
        // each position into the error sentinel.
        let source = "function main(t: reflect.Type, v: int) -> int {\n  \
             let a = identity<unreflect(t)>(v)\n  \
             let b: unreflect(t)? = null\n  \
             let c = v is unreflect(t)\n  \
             0\n\
             }";
        lower_removed_syntax(source);
    }

    #[test]
    fn llm_function_user_client_param_is_reserved() {
        let source = r##"
function Extract(client: string, text: string) -> string {
  client: "openai/gpt-4o"
  prompt: `${text} ${ctx.output_format()}`
}
"##;

        let (items, diags) = parse_and_lower_with_diagnostics(source);
        assert!(
            diags.iter().any(|diag| matches!(
                diag,
                crate::LoweringDiagnostic::ReservedLlmParam {
                    function_name,
                    param_name,
                    ..
                } if function_name == "Extract" && param_name == "client"
            )),
            "expected reserved LLM client param diagnostic, got: {diags:#?}"
        );

        let function = items
            .into_iter()
            .find_map(|item| match item {
                Item::Function(function) if function.name.as_str() == "Extract" => Some(function),
                _ => None,
            })
            .expect("expected Extract function");
        let param_names: Vec<&str> = function.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(param_names, vec!["text", "client", "on_event"]);
        for injected in [&function.params[1], &function.params[2]] {
            let default_id = injected
                .default
                .unwrap_or_else(|| panic!("expected {} default", injected.name.as_str()));
            let default_expr = &function.defaults.exprs.exprs[default_id.expr()];
            assert!(
                matches!(default_expr, Expr::Null),
                "the injected {} override defaults to null, got {default_expr:#?}",
                injected.name.as_str()
            );
        }
    }

    #[test]
    fn ast_function_def_has_generic_params() {
        let source = r#"
rust function deep_copy<T>(value: T) -> T
"#;
        let function = first_function(parse_and_lower(source));

        assert_eq!(function.generic_params.len(), 1);
        assert_eq!(function.generic_params[0].name.as_str(), "T");
    }

    #[test]
    fn ast_preserves_parameter_defaults_and_call_labels() {
        let source = r#"
function Search(query: string, max_results: int = 10) -> int {
  Search(query = "cats", max_results = 5)
}
"#;
        let function = first_function(parse_and_lower(source));

        assert!(function.params[0].default.is_none());
        let default_id = function.params[1]
            .default
            .expect("expected default expression id");
        assert!(matches!(
            function.defaults.expr(default_id),
            Expr::Literal(_)
        ));

        let Some(FunctionBodyDef::Expr(body, _source_map)) = &function.body else {
            panic!("expected expression body");
        };
        let call_id = body.root_expr.expect("expected body root expression");
        let Expr::Block {
            tail_expr: Some(tail),
            ..
        } = &body.exprs[call_id]
        else {
            panic!("expected block root");
        };
        let Expr::Call { args, .. } = &body.exprs[*tail] else {
            panic!("expected call tail expression");
        };

        assert_eq!(
            args[0].label.as_ref().map(smol_str::SmolStr::as_str),
            Some("query")
        );
        assert_eq!(
            args[1].label.as_ref().map(smol_str::SmolStr::as_str),
            Some("max_results")
        );
    }

    #[test]
    fn ast_tagged_template_body_marked_synthetic() {
        // The desugared closure body of a tagged template is compiler-generated,
        // so every node it allocates is recorded in the source map's synthetic
        // sets — while the user-written tag expr and `${…}` interp expressions
        // (reused from `segments`) stay non-synthetic. This is what lets inlay
        // hints skip the `__tt_*` accumulators / `.push(...)` calls robustly,
        // independent of their (incidental) empty spans / type annotations.
        use crate::ast::{TemplateSegment, TemplateTag};
        let source = r#"
function Demo(items: string[]) -> string {
  sql`a ${1} ${for (let x in items)}${x},${endfor}`
}
"#;
        let function = first_function(parse_and_lower(source));
        let Some(FunctionBodyDef::Expr(body, source_map)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("expected body root expression");
        let Expr::Block {
            tail_expr: Some(tail),
            ..
        } = &body.exprs[root]
        else {
            panic!("expected block root");
        };
        let Expr::Template {
            tag: TemplateTag::Custom { tag, body: tbody },
            segments,
        } = &body.exprs[*tail]
        else {
            panic!("expected Custom Template tail");
        };

        // The elaborated closure body block and all of its statements are synthetic.
        assert!(
            source_map.is_synthetic_expr(*tbody),
            "tagged-template body block should be marked synthetic"
        );
        let Expr::Block { stmts, .. } = &body.exprs[*tbody] else {
            panic!("tagged body should be a block");
        };
        assert!(
            !stmts.is_empty() && stmts.iter().all(|s| source_map.is_synthetic_stmt(*s)),
            "every statement in the tagged-template body should be marked synthetic"
        );

        // The tag expr and the user's `${…}` interp expression stay non-synthetic.
        assert!(
            !source_map.is_synthetic_expr(*tag),
            "user-written tag expr must not be marked synthetic"
        );
        let interp = segments
            .iter()
            .find_map(|s| match s {
                TemplateSegment::Interp(e) => Some(*e),
                _ => None,
            })
            .expect("expected a top-level ${…} interp segment");
        assert!(
            !source_map.is_synthetic_expr(interp),
            "user ${{…}} interpolation expression must stay non-synthetic"
        );
    }

    #[test]
    fn ast_tagged_template_lowers_to_template_expr() {
        // BEP-049 §10. `tag`...`` lowers to a first-class `Expr::Template`
        // with `TemplateTag::Custom`, PRESERVING segment structure (text /
        // interp / for / if). The tag itself lowers as an ordinary expression
        // (here the bare path `sql`).
        use crate::ast::{TemplateIfBranch, TemplateSegment, TemplateTag};
        let source = r#"
function Demo(items: string[]) -> string {
  sql`a ${1} ${for (let x in items)}${x},${endfor}${if (true)}w${else}e${endif}`
}
"#;
        let function = first_function(parse_and_lower(source));
        let Some(FunctionBodyDef::Expr(body, _source_map)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("expected body root expression");
        let Expr::Block {
            tail_expr: Some(tail),
            ..
        } = &body.exprs[root]
        else {
            panic!("expected block root, got {:?}", body.exprs[root]);
        };
        let Expr::Template { tag, segments } = &body.exprs[*tail] else {
            panic!("expected Template tail, got {:?}", body.exprs[*tail]);
        };

        // A tagged template carries `TemplateTag::Custom`, whose tag expr
        // lowers to the bare path `sql` (TIR validates it resolves to a
        // `//baml:tagged_string` fn; lowering only handles it structurally).
        let TemplateTag::Custom { tag, .. } = tag else {
            panic!("expected Custom tag, got {tag:?}");
        };
        assert!(
            matches!(&body.exprs[*tag], Expr::Path(p) if p.len() == 1 && p[0].as_str() == "sql"),
            "tag should lower to Path([sql]), got {:?}",
            body.exprs[*tag]
        );

        // Top-level segments include a leading Text, an Interp, a For block
        // and an If chain (whitespace Text segments interleave them).
        assert!(
            matches!(segments.first(), Some(TemplateSegment::Text(_))),
            "first segment should be literal text, got {:?}",
            segments.first()
        );
        assert!(
            segments
                .iter()
                .any(|s| matches!(s, TemplateSegment::Interp(_))),
            "expected a top-level Interp segment"
        );

        let TemplateSegment::For { body: for_body, .. } = segments
            .iter()
            .find(|s| matches!(s, TemplateSegment::For { .. }))
            .expect("expected a For segment")
        else {
            unreachable!()
        };
        assert!(
            for_body
                .iter()
                .any(|s| matches!(s, TemplateSegment::Interp(_))),
            "for body should contain the ${{x}} interpolation, got {for_body:?}"
        );

        let TemplateSegment::If {
            branches,
            else_body,
        } = segments
            .iter()
            .find(|s| matches!(s, TemplateSegment::If { .. }))
            .expect("expected an If segment")
        else {
            unreachable!()
        };
        assert_eq!(branches.len(), 1, "expected a single if-branch");
        let TemplateIfBranch {
            body: then_body, ..
        } = &branches[0];
        assert!(
            then_body
                .iter()
                .any(|s| matches!(s, TemplateSegment::Text(_))),
            "then-branch should contain text"
        );
        assert!(else_body.is_some(), "if should carry an else body");
    }

    #[test]
    fn ast_does_not_treat_upcast_target_as_method_type_args() {
        let source = r#"
function main(m: MultiFormat) -> string {
  return m.upcast<Converter<int>>().convert()
}
"#;
        let function = first_function(parse_and_lower(source));
        let Some(FunctionBodyDef::Expr(body, _source_map)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("expected body root expression");
        let Expr::Block { stmts, .. } = &body.exprs[root] else {
            panic!("expected block root expression");
        };
        let return_expr = match &body.stmts[stmts[0]] {
            Stmt::Return(Some(expr_id)) => *expr_id,
            other => panic!("expected return statement, got {other:?}"),
        };
        let Expr::Call {
            callee, type_args, ..
        } = &body.exprs[return_expr]
        else {
            panic!("expected return expression to be a call");
        };
        assert!(
            type_args.is_empty(),
            ".upcast<Interface>() target must not be lowered as method type args"
        );

        let Expr::MemberAccess { base, member } = &body.exprs[*callee] else {
            panic!("expected call callee to be member access");
        };
        assert_eq!(member.as_str(), "convert");
        let Expr::Upcast { target, .. } = &body.exprs[*base] else {
            panic!("expected member receiver to be an upcast expression");
        };
        assert_eq!(
            target.to_string(),
            "Converter<int>",
            "upcast target itself should still be preserved"
        );
    }

    #[test]
    fn ast_preserves_out_of_body_implements_for_external_class_target() {
        let source = r#"
interface ToJson {
  function to_json(self) -> string
}

implements ToJson for Dog {
  function to_json(self) -> string {
    return "dog"
  }
}
"#;
        let items = parse_and_lower(source);
        let imp = items
            .iter()
            .find_map(|item| match item {
                Item::ImplementsFor(imp) => Some(imp),
                _ => None,
            })
            .expect("external class target should remain an ImplementsFor item");

        assert_eq!(imp.interface_target.to_string(), "ToJson");
        assert_eq!(imp.for_target.to_string(), "Dog");
    }

    #[test]
    fn ast_does_not_merge_qualified_out_of_body_implements_into_local_class() {
        let source = r#"
interface ToJson {
  function to_json(self) -> string
}

class Dog {
  name string
}

implements ToJson for other.Dog {
  function to_json(self) -> string {
    return "dog"
  }
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .iter()
            .find_map(|item| match item {
                Item::Class(class) if class.name.as_str() == "Dog" => Some(class),
                _ => None,
            })
            .expect("expected local Dog class");

        let imp = items
            .iter()
            .find_map(|item| match item {
                Item::ImplementsFor(imp) => Some(imp),
                _ => None,
            })
            .expect("qualified target should remain an ImplementsFor item");
        assert_eq!(imp.for_target.to_string(), "other.Dog");
        assert!(
            !imp.is_for_class(class),
            "qualified target other.Dog is not an implementation for local Dog"
        );
    }

    #[test]
    fn ast_does_not_merge_generic_out_of_body_implements_into_local_class() {
        let source = r#"
interface ToJson {
  function to_json(self) -> string
}

class Dog<T> {
  value T
}

implements ToJson for Dog<int> {
  function to_json(self) -> string {
    return "dog"
  }
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .iter()
            .find_map(|item| match item {
                Item::Class(class) if class.name.as_str() == "Dog" => Some(class),
                _ => None,
            })
            .expect("expected local Dog class");

        let imp = items
            .iter()
            .find_map(|item| match item {
                Item::ImplementsFor(imp) => Some(imp),
                _ => None,
            })
            .expect("generic target should remain an ImplementsFor item");
        assert_eq!(imp.for_target.to_string(), "Dog<int>");
        assert!(
            !imp.is_for_class(class),
            "generic target Dog<int> is not an implementation for generic class Dog<T>"
        );
    }

    #[test]
    fn ast_preserves_interface_generic_param_bounds() {
        let source = r#"
interface Named {
  name string
}

interface Box<T extends Named, E> {
  value T
}
"#;
        let items = parse_and_lower(source);
        let interface = items
            .iter()
            .find_map(|item| match item {
                Item::Interface(interface) if interface.name.as_str() == "Box" => Some(interface),
                _ => None,
            })
            .expect("expected Box interface");

        assert_eq!(
            rendered_generic_params(&interface.generic_params),
            vec!["T extends Named", "E"]
        );
    }

    /// `T extends A & B` is a conjunction — every bound must survive lowering.
    #[test]
    fn ast_preserves_every_bound_in_a_generic_param_intersection() {
        let source = r#"
interface Named {
  name string
}

interface Sized {
  size int
}

interface Box<T extends Named & Sized, E> {
  value T
}

function pack<U extends Named & Sized>(value: U) -> U {
  value
}
"#;
        let items = parse_and_lower(source);
        let interface = items
            .iter()
            .find_map(|item| match item {
                Item::Interface(interface) if interface.name.as_str() == "Box" => Some(interface),
                _ => None,
            })
            .expect("expected Box interface");
        assert_eq!(
            rendered_generic_params(&interface.generic_params),
            vec!["T extends Named & Sized", "E"]
        );

        let function = items
            .iter()
            .find_map(|item| match item {
                Item::Function(function) if function.name.as_str() == "pack" => Some(function),
                _ => None,
            })
            .expect("expected pack function");
        assert_eq!(
            rendered_generic_params(&function.generic_params),
            vec!["U extends Named & Sized"]
        );
    }

    #[test]
    fn ast_preserves_required_interface_method_generic_param_bounds() {
        let source = r#"
interface Named {
  name string
}

interface Mapper {
  function map<T extends Named, E>(self, value: T, extra: E) -> T
}
"#;
        let items = parse_and_lower(source);
        let interface = items
            .iter()
            .find_map(|item| match item {
                Item::Interface(interface) if interface.name.as_str() == "Mapper" => {
                    Some(interface)
                }
                _ => None,
            })
            .expect("expected Mapper interface");
        let method = interface
            .required_methods
            .first()
            .expect("expected required method");

        assert_eq!(
            rendered_generic_params(&method.generic_params),
            vec!["T extends Named", "E"]
        );
    }

    #[test]
    fn ast_default_indices_survive_recovered_parameter() {
        let source = r#"
function Broken(: int = 1, value: int = 2) -> int {
  value
}
"#;
        let (items, _diags, _env_var_refs) = lower_file(&parse_lenient(source), None, None);
        let function = first_function(items);

        assert_eq!(function.params.len(), 1);
        assert_eq!(function.params[0].name.as_str(), "value");
        let default_id = function.params[0]
            .default
            .expect("expected valid param default to survive recovery");
        assert!(matches!(
            function.defaults.expr(default_id),
            Expr::Literal(_)
        ));
    }

    /// `upcast` is a keyword only in the interface view, so `env.upcast`
    /// still reads an environment variable of that name: it is recorded as
    /// one, as `env.OTHER` is, and is not a path into `env`.
    #[test]
    fn env_access_reads_a_variable_named_upcast() {
        let source = "function f() -> string? { env.upcast ?? env.OTHER }";
        let (_items, diags, env_var_refs) = lower_file(&parse(source), None, None);
        assert!(diags.is_empty(), "expected no diagnostics, got: {diags:#?}");
        let names: Vec<&str> = env_var_refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["upcast", "OTHER"]);
    }

    #[test]
    fn constructorless_recovered_object_lowers_to_missing() {
        let source = r#"
function Broken() -> int {
  (1)<int> { x: 2 }
}
"#;
        let (items, diags, _env_var_refs) = lower_file(&parse_lenient(source), None, None);
        let function = first_function(items);
        let Some(crate::ast::FunctionBodyDef::Expr(body, _)) = function.body else {
            panic!("expected expression body")
        };

        assert!(
            body.exprs
                .iter()
                .any(|(_, expr)| matches!(expr, Expr::Missing)),
            "constructor-less recovery must lower to Expr::Missing"
        );
        assert!(
            diags.iter().any(|diag| matches!(
                diag,
                crate::LoweringDiagnostic::MissingObjectConstructor { .. }
            )),
            "the recovery must remain visible as a lowering diagnostic"
        );
    }

    #[test]
    fn removed_hash_string_does_not_lower_to_a_string_literal() {
        let source = r##"
function legacy() -> string {
  #"value"#
}
"##;
        let parsed = baml_parser::parse(source);
        assert!(
            !parsed.errors.is_empty(),
            "removed hash strings must fail parsing"
        );
        let (items, _diags, _env_var_refs) = lower_file(&parsed.tree, None, None);
        let function = first_function(items);
        let Some(FunctionBodyDef::Expr(body, _)) = function.body else {
            panic!("expected expression body")
        };

        assert!(
            body.exprs
                .iter()
                .any(|(_, expr)| matches!(expr, Expr::Missing)),
            "removed hash strings must lower only to Expr::Missing"
        );
        assert!(
            !body.exprs.iter().any(
                |(_, expr)| matches!(expr, Expr::Literal(crate::ast::Literal::String(value)) if value == "value")
            ),
            "removed hash strings must never become semantic string literals"
        );
    }

    #[test]
    fn ast_default_indices_skip_missing_name_slots() {
        let source = r#"
function Broken(: int, b: string = "x") -> string {
  b
}
"#;
        let parsed = baml_parser::parse(source);
        assert!(
            !parsed.errors.is_empty(),
            "the parser reports the recovered missing name"
        );
        let (items, _diags, _env_var_refs) = lower_file(&parsed.tree, None, None);
        let function = first_function(items);

        assert_eq!(
            function.params.len(),
            1,
            "lower_params_with_defaults should filter out the missing-name slot"
        );
        assert_eq!(function.params[0].name.as_str(), "b");
        assert_eq!(
            function.defaults.exprs.exprs.len(),
            1,
            "lower_expr_body::lower_default_expr_nodes should only lower b's default"
        );

        let default_id = function.params[0]
            .default
            .expect("expected b's default to use the lowered params index");
        assert_eq!(
            function.defaults.expr(default_id),
            &Expr::Literal(crate::ast::Literal::String("x".to_string()))
        );
    }

    #[test]
    fn a_block_attribute_in_a_class_body_is_the_class_s() {
        // A `@@` attribute is written inside the body of the declaration it
        // describes, wherever among the members it sits; a method takes none.
        let source = r#"
class Response {
  @@internal.uses(engine_ctx)
  //baml:effects Net
  //rust:async
  rust function text(self) -> string throws baml.errors.Io
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .into_iter()
            .find_map(|item| match item {
                Item::Class(class) => Some(class),
                _ => None,
            })
            .expect("expected ClassDef");
        assert_eq!(class.attributes.len(), 1);
        assert_eq!(class.attributes[0].name.as_str(), "internal.uses");
        assert_eq!(class.attributes[0].args.len(), 1);
        assert_eq!(class.attributes[0].args[0].value, "engine_ctx");
        let method = class.methods.first().expect("expected method");
        assert!(method.attributes.is_empty());
        let throws = method.throws.as_ref().expect("expected throws contract");
        assert_eq!(
            throws.kind,
            TypeExprKind::Path {
                path: baml_base::Path::new(vec![
                    baml_base::Name::new("baml"),
                    baml_base::Name::new("errors"),
                    baml_base::Name::new("Io"),
                ]),
                generic_args: vec![],
                associated_type_bindings: vec![],
            }
        );
    }

    #[test]
    fn ast_lowers_keyword_named_class_field() {
        let source = r#"
class InterfaceTwo {
  interface string
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .into_iter()
            .find_map(|item| match item {
                Item::Class(class) => Some(class),
                _ => None,
            })
            .expect("expected ClassDef");

        let field = class.fields.first().expect("expected field");
        assert_eq!(field.name.as_str(), "interface");
        assert_eq!(field.type_expr.to_string(), "string");
    }

    #[test]
    fn ast_lowers_keyword_named_class_method_and_member_call() {
        let source = r#"
class TypeValue {
  function implements(self) -> string {
    "ok"
  }
}

function Foo(t: TypeValue) -> string {
  t.implements()
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .iter()
            .find_map(|item| match item {
                Item::Class(class) => Some(class),
                _ => None,
            })
            .expect("expected ClassDef");
        assert!(
            !class.methods.is_empty(),
            "expected keyword-named method, got class {class:#?}"
        );
        assert_eq!(class.methods[0].name.as_str(), "implements");

        let function = items
            .into_iter()
            .find_map(|item| match item {
                Item::Function(function) => Some(function),
                _ => None,
            })
            .expect("expected FunctionDef");
        let Some(FunctionBodyDef::Expr(body, _source_map)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("expected body root expression");
        let Expr::Block { tail_expr, .. } = &body.exprs[root] else {
            panic!("expected block root expression");
        };
        let tail_expr = tail_expr.expect("expected tail expression");
        let Expr::Call { callee, .. } = &body.exprs[tail_expr] else {
            panic!("expected call expression");
        };
        let Expr::MemberAccess { member, .. } = &body.exprs[*callee] else {
            panic!("expected member access callee");
        };
        assert_eq!(member.as_str(), "implements");
    }

    #[test]
    fn ast_lowers_required_interface_method_throws() {
        let source = r#"
interface Response {
  function text(self) -> string throws baml.errors.Io
}
"#;
        let items = parse_and_lower(source);
        let interface = items
            .into_iter()
            .find_map(|item| match item {
                Item::Interface(interface) => Some(interface),
                _ => None,
            })
            .expect("expected InterfaceDef");
        let method = interface
            .required_methods
            .first()
            .expect("expected required method");

        let throws = method.throws.as_ref().expect("expected throws contract");
        assert_eq!(
            throws.kind,
            TypeExprKind::Path {
                path: baml_base::Path::new(vec![
                    baml_base::Name::new("baml"),
                    baml_base::Name::new("errors"),
                    baml_base::Name::new("Io"),
                ]),
                generic_args: vec![],
                associated_type_bindings: vec![],
            }
        );
    }

    // ── 4.1/4.2: Parser produces GENERIC_PARAM_LIST / GENERIC_PARAM CST nodes ──

    // ── 4.3: AST ClassDef.generic_params is populated from CST ───────────────

    #[test]
    fn ast_class_def_has_one_generic_param() {
        let source = r#"
class Array<T> {
  rust function at(self, index: int) -> T
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .into_iter()
            .find_map(|item| {
                if let Item::Class(c) = item {
                    Some(c)
                } else {
                    None
                }
            })
            .expect("expected a ClassDef");

        assert_eq!(class.generic_params.len(), 1);
        assert_eq!(class.generic_params[0].name.as_str(), "T");
    }

    #[test]
    fn ast_class_def_has_two_generic_params() {
        let source = r#"
class Map<K, V> {
  rust function has(self, key: K) -> bool
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .into_iter()
            .find_map(|item| {
                if let Item::Class(c) = item {
                    Some(c)
                } else {
                    None
                }
            })
            .expect("expected a ClassDef");

        assert_eq!(class.generic_params.len(), 2);
        assert_eq!(class.generic_params[0].name.as_str(), "K");
        assert_eq!(class.generic_params[1].name.as_str(), "V");
    }

    #[test]
    fn ast_class_def_has_empty_generic_params_for_non_generic_class() {
        let source = r#"
class User {
  name string
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .into_iter()
            .find_map(|item| {
                if let Item::Class(c) = item {
                    Some(c)
                } else {
                    None
                }
            })
            .expect("expected a ClassDef");

        assert!(class.generic_params.is_empty());
    }

    // ── 4.4: FunctionBodyDef::Builtin is produced for a rust function ────────

    #[test]
    fn function_body_rust_function_produces_builtin_vm() {
        let source = r#"
class Array<T> {
  rust function at(self, index: int) -> T
}
"#;
        let items = parse_and_lower(source);
        let class = items
            .into_iter()
            .find_map(|item| {
                if let Item::Class(c) = item {
                    Some(c)
                } else {
                    None
                }
            })
            .expect("expected a ClassDef");

        let method = class.methods.first().expect("expected a method");
        match &method.body {
            Some(FunctionBodyDef::Builtin(BuiltinKind::Vm)) => {}
            other => panic!("expected FunctionBodyDef::Builtin(Vm), got {other:?}"),
        }
    }

    #[test]
    fn rust_io_function_effects_are_declared_or_rejected() {
        use crate::ast::{EffectTag, EffectTags};
        let source = r#"
//baml:effects FsRead Net
//rust:async
rust function tagged() -> string

//baml:effects none
//rust:async
rust function pure() -> string

//rust:async
rust function untagged() -> string
"#;
        let read_net = EffectTags::NONE
            .with(EffectTag::FsRead)
            .with(EffectTag::Net);

        // Stdlib files require explicit `//baml:effects` on `//rust:async` functions.
        let (stdlib_items, stdlib_diags) = parse_and_lower_stdlib_with_diagnostics(source);
        let stdlib_effects: Vec<_> = stdlib_items
            .iter()
            .filter_map(|item| match item {
                Item::Function(f) => Some((f.name.as_str().to_string(), f.effects)),
                _ => None,
            })
            .collect();
        assert_eq!(
            stdlib_effects,
            [
                ("tagged".to_string(), Some(read_net)),
                ("pure".to_string(), Some(EffectTags::NONE)),
                ("untagged".to_string(), None),
            ]
        );
        assert!(
            matches!(
                stdlib_diags.as_slice(),
                [crate::LoweringDiagnostic::IoBuiltinWithoutEffects { .. }]
            ),
            "{stdlib_diags:#?}"
        );

        // Non-stdlib files default omitted `//baml:effects` on `BuiltinKind::Io` to `EffectTags::IO`.
        let (user_items, user_diags) = parse_and_lower_with_diagnostics(source);
        let user_effects: Vec<_> = user_items
            .iter()
            .filter_map(|item| match item {
                Item::Function(f) => Some((f.name.as_str().to_string(), f.effects)),
                _ => None,
            })
            .collect();
        assert_eq!(
            user_effects,
            [
                ("tagged".to_string(), Some(read_net)),
                ("pure".to_string(), Some(EffectTags::NONE)),
                ("untagged".to_string(), Some(EffectTags::IO)),
            ]
        );
        assert!(user_diags.is_empty(), "{user_diags:#?}");
    }

    #[test]
    fn a_repeated_payload_directive_is_an_error() {
        let (_, diags) = parse_and_lower_with_diagnostics(
            r#"
//baml:effects FsRead
//baml:effects Net
//rust:async
rust function twice(path: string) -> string
"#,
        );
        assert!(
            diags.iter().any(|d| matches!(
                d,
                crate::LoweringDiagnostic::DuplicateDirective {
                    directive: "effects",
                    ..
                }
            )),
            "{diags:#?}"
        );
    }

    #[test]
    fn a_native_that_can_call_back_declares_what_it_dispatches() {
        let source = r#"
//rust:gc
//rust:async
//baml:dispatches hash eq
rust function declared(x: int) -> int

//rust:gc
//rust:async
rust function undeclared(x: int) -> int

//baml:dispatches to_string
rust function cannot_call_back(x: int) -> string
"#;

        // Stdlib files require explicit `//baml:dispatches` on `//rust:gc` + `//rust:async`.
        let (items, diags) = parse_and_lower_stdlib_with_diagnostics(source);
        let declared = items
            .iter()
            .find_map(|item| match item {
                Item::Function(f) if f.name.as_str() == "declared" => Some(f),
                _ => None,
            })
            .expect("declared");
        let methods: Vec<&str> = declared.dispatches.expect("declared").iter().collect();
        assert_eq!(methods, ["eq", "hash"]);
        let flagged: Vec<bool> = diags
            .iter()
            .filter_map(|d| match d {
                crate::LoweringDiagnostic::MayYieldWithoutDispatches { may_yield, .. } => {
                    Some(*may_yield)
                }
                _ => None,
            })
            .collect();
        assert_eq!(flagged, [true, false], "{diags:#?}");

        // Non-stdlib files default omitted `//baml:dispatches` on `//rust:gc` + `//rust:async`
        // to all `DispatchMethods::NAMES`, while still rejecting `//baml:dispatches` on
        // functions that cannot yield.
        let (user_items, user_diags) = parse_and_lower_with_diagnostics(source);
        let undeclared = user_items
            .iter()
            .find_map(|item| match item {
                Item::Function(f) if f.name.as_str() == "undeclared" => Some(f),
                _ => None,
            })
            .expect("undeclared");
        let all_methods: Vec<&str> = undeclared.dispatches.expect("defaulted").iter().collect();
        assert_eq!(all_methods, crate::ast::DispatchMethods::NAMES);
        let user_flagged: Vec<bool> = user_diags
            .iter()
            .filter_map(|d| match d {
                crate::LoweringDiagnostic::MayYieldWithoutDispatches { may_yield, .. } => {
                    Some(*may_yield)
                }
                _ => None,
            })
            .collect();
        assert_eq!(user_flagged, [false], "{user_diags:#?}");

        assert_eq!(crate::ast::DispatchMethods::parse("hash hash"), None);
        assert_eq!(crate::ast::DispatchMethods::parse("frobnicate"), None);
        assert_eq!(
            crate::ast::DispatchMethods::parse("none"),
            Some(crate::ast::DispatchMethods::NONE)
        );
    }

    #[test]
    fn effect_directives_parse_known_tags_once() {
        use crate::ast::{EffectTag, EffectTags};
        assert_eq!(EffectTags::parse("none"), Some(EffectTags::NONE));
        assert_eq!(
            EffectTags::parse(" Clock  Random "),
            Some(
                EffectTags::NONE
                    .with(EffectTag::Clock)
                    .with(EffectTag::Random)
            )
        );
        assert_eq!(EffectTags::parse(""), None);
        assert_eq!(EffectTags::parse("Clock Clock"), None);
        assert_eq!(EffectTags::parse("Disk"), None);
        assert!(!EffectTags::IO.has(EffectTag::Suspend));
        assert!(EffectTags::IO.has(EffectTag::Console));
    }

    #[test]
    fn function_body_rust_io_function_produces_builtin_io() {
        let source = r#"
//baml:effects Env
//rust:async
rust function get(key: string) -> string?
"#;
        let items = parse_and_lower(source);
        let func = items
            .into_iter()
            .find_map(|item| {
                if let Item::Function(f) = item {
                    Some(f)
                } else {
                    None
                }
            })
            .expect("expected a FunctionDef");

        match &func.body {
            Some(FunctionBodyDef::Builtin(BuiltinKind::Io)) => {}
            other => panic!("expected FunctionBodyDef::Builtin(Io), got {other:?}"),
        }
    }

    fn only_function(items: Vec<Item>) -> crate::ast::FunctionDef {
        items
            .into_iter()
            .find_map(|item| match item {
                Item::Function(f) => Some(f),
                _ => None,
            })
            .expect("expected a FunctionDef")
    }

    #[test]
    fn builtin_function_produces_builtin_intrinsic() {
        let func = only_function(parse_and_lower(
            "builtin function char_count(s: string) -> int\n",
        ));
        assert_eq!(
            func.body,
            Some(FunctionBodyDef::Builtin(BuiltinKind::Intrinsic))
        );
    }

    #[test]
    fn rust_function_in_class_and_at_top_level_keeps_rust_directives() {
        let source = r#"
//rust:gc
//rust:async
//baml:dispatches none
rust function f(a: int) -> int throws never

class C {
  //baml:effects none
  //rust:async
  rust function g(self) -> int
}
"#;
        let items = parse_and_lower(source);
        let f = items
            .iter()
            .find_map(|item| match item {
                Item::Function(f) => Some(f),
                _ => None,
            })
            .expect("expected f");
        assert_eq!(f.body, Some(FunctionBodyDef::Builtin(BuiltinKind::Vm)));
        assert!(f.directives.has(crate::ast::RustDirective::Gc));
        assert!(f.directives.has(crate::ast::RustDirective::Async));
        let class = items
            .iter()
            .find_map(|item| match item {
                Item::Class(c) => Some(c),
                _ => None,
            })
            .expect("expected C");
        let g = class.methods.first().expect("expected g");
        assert_eq!(g.body, Some(FunctionBodyDef::Builtin(BuiltinKind::Io)));
        assert!(g.directives.has(crate::ast::RustDirective::Async));
        assert!(!g.directives.has(crate::ast::RustDirective::Gc));
    }

    #[test]
    fn rust_crate_syntax_lowers_crate_name_and_directives() {
        let source = r#"
//baml:effects none
//rust:async
rust "http" function get(url: string) -> string

rust function bare() -> int

rust "http" class Response {
  //rust:gc
  rust function status(self) -> int
  rust "other" function helper() -> int
}

rust class BareClass {}
"#;
        let (items, diags) = parse_and_lower_with_diagnostics(source);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:#?}");

        let funcs: Vec<&crate::ast::FunctionDef> = items
            .iter()
            .filter_map(|item| match item {
                Item::Function(f) => Some(f),
                _ => None,
            })
            .collect();
        assert_eq!(funcs.len(), 2);
        assert_eq!(funcs[0].name.as_str(), "get");
        assert_eq!(funcs[0].rust_crate.as_deref(), Some("http"));
        assert!(funcs[0].rust_crate_span.is_some());
        assert!(funcs[0].directives.has(crate::ast::RustDirective::Async));
        assert_eq!(funcs[1].name.as_str(), "bare");
        assert_eq!(funcs[1].rust_crate, None);
        assert_eq!(funcs[1].rust_crate_span, None);

        let classes: Vec<&crate::ast::ClassDef> = items
            .iter()
            .filter_map(|item| match item {
                Item::Class(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(classes.len(), 2);
        assert_eq!(classes[0].name.as_str(), "Response");
        assert!(classes[0].is_rust);
        assert_eq!(classes[0].rust_crate.as_deref(), Some("http"));
        assert!(classes[0].rust_crate_span.is_some());
        assert_eq!(classes[0].methods.len(), 2);
        assert_eq!(classes[0].methods[0].rust_crate, None);
        assert!(
            classes[0].methods[0]
                .directives
                .has(crate::ast::RustDirective::Gc)
        );
        assert_eq!(classes[0].methods[1].rust_crate.as_deref(), Some("other"));
        assert_eq!(classes[1].name.as_str(), "BareClass");
        assert!(classes[1].is_rust);
        assert_eq!(classes[1].rust_crate, None);
    }

    #[test]
    fn bodiless_function_with_body_is_reported() {
        let (_, diags) = parse_and_lower_with_diagnostics(
            "rust function f() -> int {\n  1\n}\nbuiltin function g() -> int {\n  1\n}\n",
        );
        let keywords: Vec<&str> = diags
            .iter()
            .filter_map(|diag| match diag {
                crate::LoweringDiagnostic::BodyOnBodilessFunction { keyword, .. } => Some(*keyword),
                _ => None,
            })
            .collect();
        assert_eq!(keywords, ["rust", "builtin"], "{diags:#?}");
    }

    #[test]
    fn rust_directive_on_function_with_body_is_reported() {
        let (_, diags) = parse_and_lower_with_diagnostics(
            "//rust:async\nfunction f() -> int {\n  1\n}\n//rust:gc\nbuiltin function g() -> int\n",
        );
        let directives: Vec<&str> = diags
            .iter()
            .filter_map(|diag| match diag {
                crate::LoweringDiagnostic::RustDirectiveWithoutRustFunction {
                    directive, ..
                } => Some(directive.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(directives, ["//rust:async", "//rust:gc"], "{diags:#?}");
    }

    #[test]
    fn bodiless_function_in_block_is_reported() {
        let (_, diags) = parse_and_lower_with_diagnostics(
            "interface I {\n  rust function f(self) -> int\n}\nclass C {\n  implements I {\n    rust function f(self) -> int\n  }\n}\n",
        );
        let blocks: Vec<&str> = diags
            .iter()
            .filter_map(|diag| match diag {
                crate::LoweringDiagnostic::BodilessFunctionInBlock { block, .. } => Some(*block),
                _ => None,
            })
            .collect();
        assert_eq!(blocks.len(), 2, "{diags:#?}");
    }

    #[test]
    fn open_throws_on_bodiless_function_is_reported() {
        let (_, diags) = parse_and_lower_with_diagnostics(
            "rust function f() -> int throws _\nbuiltin function g() -> int throws _\n",
        );
        let keywords: Vec<&str> = diags
            .iter()
            .filter_map(|diag| match diag {
                crate::LoweringDiagnostic::OpenThrowsOnBodilessFunction { keyword, .. } => {
                    Some(*keyword)
                }
                _ => None,
            })
            .collect();
        assert_eq!(keywords, ["rust", "builtin"], "{diags:#?}");
    }

    #[test]
    fn old_rust_function_marker_is_an_ordinary_path() {
        let func = only_function(parse_and_lower(
            "function f() -> int {\n  $rust_function\n}\n",
        ));
        assert!(
            matches!(func.body, Some(FunctionBodyDef::Expr(..))),
            "{:?}",
            func.body
        );
    }

    #[test]
    fn rust_is_still_a_name() {
        let func = only_function(parse_and_lower(
            "function rust(rust: int) -> int {\n  rust\n}\n",
        ));
        assert_eq!(func.name.as_str(), "rust");
    }

    #[test]
    fn regular_expr_body_is_not_builtin() {
        let source = r#"
function add(a: int, b: int) -> int {
  a + b
}
"#;
        let items = parse_and_lower(source);
        let func = items
            .into_iter()
            .find_map(|item| {
                if let Item::Function(f) = item {
                    Some(f)
                } else {
                    None
                }
            })
            .expect("expected a FunctionDef");

        match &func.body {
            Some(FunctionBodyDef::Expr(_, _)) => {}
            other => panic!("expected FunctionBodyDef::Expr, got {other:?}"),
        }
    }

    // ── Roundtrip: parse representative stub content without panics ───────────

    #[test]
    fn roundtrip_no_panic_on_array_stub() {
        // Use explicit return types to avoid parser errors on void functions.
        // The stub content uses -> void for methods with no return value.
        let source = r#"
class Array<T> {
  rust function length(self) -> int

  rust function at(self, index: int) -> T

  rust function push(self, item: T) -> int

  rust function concat(self, other: T[]) -> T[]
}
"#;
        let items = parse_and_lower(source);
        assert_eq!(items.len(), 1);
        if let Item::Class(c) = &items[0] {
            assert_eq!(c.name.as_str(), "Array");
            assert_eq!(c.generic_params.len(), 1);
            assert_eq!(c.generic_params[0].name.as_str(), "T");
            // 4 user-defined stubs + 2 auto-derived (`to_json`, `from_json`).
            let stub_methods: Vec<_> = c
                .methods
                .iter()
                .filter(|m| m.metadata.origin != crate::ast::FunctionOrigin::AutoDerive)
                .collect();
            assert_eq!(stub_methods.len(), 4);
            for method in &stub_methods {
                assert!(
                    matches!(
                        &method.body,
                        Some(FunctionBodyDef::Builtin(BuiltinKind::Vm))
                    ),
                    "method {} should be Builtin(Vm)",
                    method.name
                );
            }
        } else {
            panic!("expected Item::Class");
        }
    }

    #[test]
    fn roundtrip_no_panic_on_map_stub() {
        let source = r#"
class Map<K, V> {
  rust function length(self) -> int

  rust function has(self, key: K) -> bool

  rust function keys(self) -> K[]

  rust function values(self) -> V[]
}
"#;
        let items = parse_and_lower(source);
        assert_eq!(items.len(), 1);
        if let Item::Class(c) = &items[0] {
            assert_eq!(c.name.as_str(), "Map");
            assert_eq!(c.generic_params.len(), 2);
        } else {
            panic!("expected Item::Class");
        }
    }

    #[test]
    fn function_throws_clause_lowers_to_never_type() {
        let source = r#"
function f() -> int throws never {
  return 1
}
"#;
        let func = first_function(parse_and_lower(source));
        let throws = func
            .throws
            .expect("expected throws clause to be lowered into FunctionDef.throws");
        assert!(
            matches!(throws.kind, TypeExprKind::Never),
            "expected throws type to lower as TypeExprKind::Never, got {:?}",
            throws.kind
        );
    }

    #[test]
    fn throw_statement_and_expression_are_lowered() {
        let source = r#"
function f() -> int {
  throw "boom"
}

function g() -> int {
  return throw 1
}
"#;
        let items = parse_and_lower(source);
        let mut funcs = items.into_iter().filter_map(|item| {
            if let Item::Function(f) = item {
                Some(f)
            } else {
                None
            }
        });

        let f = funcs.next().expect("expected first function");
        if let Some(FunctionBodyDef::Expr(body, _)) = &f.body {
            let root = body.root_expr.expect("expected root expr");
            let Expr::Block { stmts, .. } = &body.exprs[root] else {
                panic!("expected block root expression");
            };
            let first_stmt = &body.stmts[stmts[0]];
            assert!(
                matches!(first_stmt, Stmt::Throw { .. }),
                "expected first statement to be Stmt::Throw, got {first_stmt:?}"
            );
        } else {
            panic!("expected expression body for f");
        }

        let g = funcs.next().expect("expected second function");
        if let Some(FunctionBodyDef::Expr(body, _)) = &g.body {
            let root = body.root_expr.expect("expected root expr");
            let Expr::Block { stmts, .. } = &body.exprs[root] else {
                panic!("expected block root expression");
            };
            let first_stmt = &body.stmts[stmts[0]];
            let Stmt::Return(Some(ret_expr)) = first_stmt else {
                panic!("expected `return throw ...` statement");
            };
            assert!(
                matches!(&body.exprs[*ret_expr], Expr::Throw { .. }),
                "expected return expression to be Expr::Throw, got {:?}",
                body.exprs[*ret_expr]
            );
        } else {
            panic!("expected expression body for g");
        }
    }

    #[test]
    fn throw_call_catch_binds_catch_to_payload_expression() {
        let source = r#"
function make_err() -> int {
  return 1
}

function f() -> int {
  return throw make_err() catch (e) {
    _ => 0
  }
}
"#;
        let items = parse_and_lower(source);
        let f = items
            .into_iter()
            .filter_map(|item| {
                if let Item::Function(func) = item {
                    Some(func)
                } else {
                    None
                }
            })
            .find(|func| func.name.as_str() == "f")
            .expect("expected function f");

        if let Some(FunctionBodyDef::Expr(body, sm)) = &f.body {
            let root = body.root_expr.expect("expected root expr");
            let Expr::Block { stmts, .. } = &body.exprs[root] else {
                panic!("expected block root expression");
            };
            let ret_expr = match &body.stmts[stmts[0]] {
                Stmt::Return(Some(expr_id)) => *expr_id,
                other => panic!("expected return statement, got {other:?}"),
            };

            let (catch_base, catch_clause) = match &body.exprs[ret_expr] {
                Expr::Catch { base, clause } => (*base, clause),
                other => panic!("expected return expression to be Expr::Catch, got {other:?}"),
            };

            let thrown_value = match &body.exprs[catch_base] {
                Expr::Throw { value } => *value,
                other => panic!("expected catch base to be Expr::Throw, got {other:?}"),
            };
            assert!(
                matches!(&body.exprs[thrown_value], Expr::Call { .. }),
                "expected throw payload to be call expression"
            );

            let first_arm = catch_clause.arms[0];
            let arm_span = sm.catch_arm_span(first_arm);
            assert!(
                !arm_span.is_empty(),
                "expected non-empty catch arm span in source map"
            );
        } else {
            panic!("expected expression body for f");
        }
    }

    // ── Postfix type expression tests ────────────────────────────────────────

    fn first_type_alias(items: Vec<Item>) -> crate::ast::TypeAliasDef {
        items
            .into_iter()
            .find_map(|item| {
                if let Item::TypeAlias(ta) = item {
                    Some(ta)
                } else {
                    None
                }
            })
            .expect("expected a TypeAliasDef")
    }

    #[test]
    fn type_expr_simple_optional() {
        let ta = first_type_alias(parse_and_lower("type T = int?\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(Optional(Int))
        );
    }

    #[test]
    fn type_expr_simple_array() {
        let ta = first_type_alias(parse_and_lower("type T = int[]\n"));
        assert_eq!(strip_spans(&ta.type_expr.unwrap()), type_expr!(List(Int)));
    }

    #[test]
    fn type_expr_array_optional() {
        // int[]? = Optional(List(Int))
        let ta = first_type_alias(parse_and_lower("type T = int[]?\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(Optional(List(Int)))
        );
    }

    #[test]
    fn type_expr_optional_in_array() {
        // string?[] = List(Optional(String))
        let ta = first_type_alias(parse_and_lower("type T = string?[]\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(List(Optional(String)))
        );
    }

    #[test]
    fn type_expr_optional_array_optional() {
        // string?[]? = Optional(List(Optional(String)))
        let ta = first_type_alias(parse_and_lower("type T = string?[]?\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(Optional(List(Optional(String))))
        );
    }

    #[test]
    fn type_expr_nested_int_array() {
        // int[][] = List(List(Int))
        let ta = first_type_alias(parse_and_lower("type T = int[][]\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(List(List(Int)))
        );
    }

    #[test]
    fn type_expr_triple_nested_array() {
        // int[][][] = List(List(List(Int)))
        let ta = first_type_alias(parse_and_lower("type T = int[][][]\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(List(List(List(Int))))
        );
    }

    #[test]
    fn function_type_throws_preserves_omission_vs_explicit_never() {
        let omitted = first_type_alias(parse_and_lower(
            "type Omitted = (cb: (value: int) -> string) -> void\n",
        ));
        let explicit = first_type_alias(parse_and_lower(
            "type Explicit = (cb: (value: int) -> string throws never) -> void\n",
        ));

        let omitted_outer = omitted.type_expr.expect("expected type alias body");
        let TypeExprKind::Function { params, .. } = &omitted_outer.kind else {
            panic!("expected outer function type for omitted case");
        };
        let TypeExprKind::Function { throws, .. } = &params[0].ty.kind else {
            panic!("expected inner function type for omitted case");
        };
        assert!(
            throws.is_none(),
            "expected omitted nested throws to stay None in raw AST, got {throws:?}"
        );

        let explicit_outer = explicit.type_expr.expect("expected type alias body");
        let TypeExprKind::Function { params, .. } = &explicit_outer.kind else {
            panic!("expected outer function type for explicit case");
        };
        let TypeExprKind::Function { throws, .. } = &params[0].ty.kind else {
            panic!("expected inner function type for explicit case");
        };
        assert!(
            matches!(
                throws.as_deref().map(|t| &t.kind),
                Some(TypeExprKind::Never)
            ),
            "expected explicit nested throws never to be preserved, got {throws:?}"
        );
    }

    #[test]
    fn type_expr_paren_union_array() {
        // (int | string)[] = List(Union(Int, String))
        let ta = first_type_alias(parse_and_lower("type T = (int | string)[]\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(List(Union((Int), (String))))
        );
    }

    #[test]
    fn type_expr_nested_union_array() {
        // (int | bool)[][] = List(List(Union(Int, Bool)))
        let ta = first_type_alias(parse_and_lower("type T = (int | bool)[][]\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(List(List(Union((Int), (Bool)))))
        );
    }

    #[test]
    fn type_expr_nested_union_array_opt() {
        // (int | bool)[][]? = Optional(List(List(Union(Int, Bool))))
        let ta = first_type_alias(parse_and_lower("type T = (int | bool)[][]?\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(Optional(List(List(Union((Int), (Bool))))))
        );
    }

    #[test]
    fn type_expr_opt_union_in_array() {
        // (int | bool)?[] = List(Optional(Union(Int, Bool)))
        let ta = first_type_alias(parse_and_lower("type T = (int | bool)?[]\n"));
        assert_eq!(
            strip_spans(&ta.type_expr.unwrap()),
            type_expr!(List(Optional(Union((Int), (Bool)))))
        );
    }

    #[test]
    fn retry_policy_block_lowers_to_a_removal_diagnostic() {
        // `retry_policy` blocks are removed; retry composes at the client
        // boundary (ai.Retry).
        let source = r#"
retry_policy MyRetry {
  max_retries 3
}
"#;
        let (items, diags) = parse_and_lower_with_diagnostics(source);
        assert!(items.is_empty(), "retry_policy lowers to no items");
        assert!(
            diags.iter().any(|diag| matches!(
                diag,
                crate::LoweringDiagnostic::RetryPolicyRemoved { name, .. } if name == "MyRetry"
            )),
            "expected RetryPolicyRemoved, got: {diags:#?}"
        );
    }

    /// The source text each `InvalidStringEscape` diagnostic points at.
    fn escape_diagnostic_spans(source: &str) -> Vec<&str> {
        baml_parser::parse(source)
            .errors
            .iter()
            .map(|error| match error {
                baml_parser::ParseError::InvalidStringEscape { range, .. } => &source[*range],
                other => panic!("unexpected parse error: {other:#?}"),
            })
            .collect()
    }

    #[test]
    fn invalid_escapes_are_reported_once_per_sequence_in_every_literal_kind() {
        let source = r#"
type Choice = "\q" | "ok"

function main() -> string {
  let a = "\d+\x41\xE9";
  let b = b"\xFF\u{E9}é";
  let c = `\v ${"\e"} \uD83D\uDE00 \U0001F600`;
  let d = r"\d \v";
  a
}
"#;
        assert_eq!(
            escape_diagnostic_spans(source),
            vec![
                r"\q",
                r"\d",
                r"\xE9",
                r"\u{E9}",
                "é",
                r"\v",
                r"\e",
                r"\U0001F600",
            ]
        );
    }

    #[test]
    fn raw_string_hint_only_where_raw_strings_parse() {
        let source = r#"
class C {
  a string @description("\d")
}

type T = "\d" | "ok"

function main() -> string {
  "\d"
}
"#;
        let hints: Vec<bool> = baml_parser::parse(source)
            .errors
            .iter()
            .map(|error| match error {
                baml_parser::ParseError::InvalidStringEscape { issue, .. } => {
                    issue.to_string().contains("raw string")
                }
                other => panic!("unexpected parse error: {other:#?}"),
            })
            .collect();
        assert_eq!(hints, vec![false, false, true]);
    }

    #[test]
    fn raw_string_literals_keep_backslashes() {
        let source = r#"
function main() -> string {
  r"\d+\"\u{41}"
}
"#;

        let function = first_function(parse_and_lower(source));
        let Some(FunctionBodyDef::Expr(body, _)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("expected root expr");
        let Expr::Block { tail_expr, .. } = &body.exprs[root] else {
            panic!("expected block root expression");
        };
        let tail = tail_expr.expect("expected tail expression");

        assert_eq!(
            &body.exprs[tail],
            &Expr::Literal(crate::ast::Literal::String(r#"\d+\"\u{41}"#.to_string()))
        );
    }

    #[test]
    fn byte_string_literals_decode_any_hex_byte() {
        let source = r#"
function main() -> uint8array {
  b"\xFF\'\/"
}
"#;

        let function = first_function(parse_and_lower(source));
        let Some(FunctionBodyDef::Expr(body, _)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("expected root expr");
        let Expr::Block { tail_expr, .. } = &body.exprs[root] else {
            panic!("expected block root expression");
        };
        let tail = tail_expr.expect("expected tail expression");

        assert_eq!(
            &body.exprs[tail],
            &Expr::ByteStringLiteral(vec![0xFF, b'\'', b'/'])
        );
    }

    #[test]
    fn quoted_string_literals_decode_escape_sequences() {
        let source = r#"
function main() -> string {
  "\n"
}
"#;

        let function = first_function(parse_and_lower(source));
        let Some(FunctionBodyDef::Expr(body, _)) = &function.body else {
            panic!("expected expression body");
        };

        let root = body.root_expr.expect("expected root expr");
        let Expr::Block { tail_expr, .. } = &body.exprs[root] else {
            panic!("expected block root expression");
        };
        let tail = tail_expr.expect("expected tail expression");

        assert_eq!(
            &body.exprs[tail],
            &Expr::Literal(crate::ast::Literal::String("\n".to_string()))
        );
    }

    // ── Field attribute tests ────────────────────────────────────────────────

    /// Names of the attributes lowered onto each field, in field order.
    fn field_attribute_names(fields: &[crate::ast::FieldDef]) -> Vec<Vec<&str>> {
        fields
            .iter()
            .map(|field| {
                field
                    .attributes
                    .iter()
                    .map(|attr| attr.name.as_str())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn class_field_attributes_lower_onto_the_field() {
        let source = r#"
class Foo {
  a Fizz @alias("bar") @stream.done
  b A | B @custom("read-back")
  c string?
    @description("next line")
  d string
}
"#;
        let class = parse_and_lower(source)
            .into_iter()
            .find_map(|item| match item {
                Item::Class(class) => Some(class),
                _ => None,
            })
            .expect("expected ClassDef");

        assert_eq!(
            field_attribute_names(&class.fields),
            [
                vec!["alias", "stream.done"],
                vec!["custom"],
                vec!["description"],
                vec![]
            ]
        );
        let types: Vec<_> = class
            .fields
            .iter()
            .map(|field| strip_spans(&field.type_expr))
            .collect();
        assert_eq!(
            types,
            [
                type_expr!(Path("Fizz")),
                type_expr!(Union((Path("A")), (Path("B")))),
                type_expr!(Optional(String)),
                type_expr!(String),
            ]
        );
    }

    #[test]
    fn interface_field_attributes_lower_onto_the_field() {
        let source = r#"
interface Named {
  name string @alias("label")
}
"#;
        let interface = parse_and_lower(source)
            .into_iter()
            .find_map(|item| match item {
                Item::Interface(interface) => Some(interface),
                _ => None,
            })
            .expect("expected InterfaceDef");

        assert_eq!(field_attribute_names(&interface.fields), [vec!["alias"]]);
        assert_eq!(
            strip_spans(&interface.fields[0].type_expr),
            type_expr!(String)
        );
    }

    #[test]
    fn trace_hook_is_attached_but_not_documentation() {
        let function = first_function(parse_and_lower(
            r#"
/// Useful documentation.
/// baml:$trace=trace.hidden
function helper() -> int { 1 }
"#,
        ));
        assert_eq!(function.docstring.as_deref(), Some("Useful documentation."));
        assert_eq!(
            function.trace_hook.unwrap().path,
            [
                baml_base::Name::new("trace"),
                baml_base::Name::new("hidden")
            ]
        );
    }

    // ─── BEP-049: backtick string literal lowering ────────────────────────────

    fn extract_first_string_literal(items: Vec<Item>) -> String {
        let function = first_function(items);
        let Some(FunctionBodyDef::Expr(body, _sm)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("expected root expr");
        // Body is wrapped in a Block; find the tail or first statement string.
        let candidate = match &body.exprs[root] {
            Expr::Block {
                tail_expr: Some(tail),
                ..
            } => *tail,
            Expr::Block { stmts, .. } => match &body.stmts[stmts[0]] {
                Stmt::Expr(expr_id) => *expr_id,
                Stmt::Let {
                    initializer: Some(init),
                    ..
                } => *init,
                other => panic!("unexpected stmt: {other:?}"),
            },
            _ => root,
        };
        // An untagged backtick lowers to `Expr::Template`; its desugared
        // realization (a string literal, for pure-text templates) lives in
        // `TemplateTag::Default { elaborated }`.
        let candidate = match &body.exprs[candidate] {
            Expr::Template {
                tag: crate::ast::TemplateTag::Default { elaborated },
                ..
            } => *elaborated,
            _ => candidate,
        };
        match &body.exprs[candidate] {
            Expr::Literal(baml_base::Literal::String(s)) => s.clone(),
            other => panic!("expected string literal, got {other:?}"),
        }
    }

    #[test]
    fn backtick_one_liner_lowers_to_string_literal() {
        let source = "
function Demo() -> string {
    `hello world`
}
";
        let items = parse_and_lower(source);
        assert_eq!(extract_first_string_literal(items), "hello world");
    }

    #[test]
    fn backtick_decodes_standard_escapes() {
        let source = r#"
function Demo() -> string {
    `line\nbreak`
}
"#;
        let items = parse_and_lower(source);
        assert_eq!(extract_first_string_literal(items), "line\nbreak");
    }

    #[test]
    fn backtick_single_line_keeps_escaped_newline() {
        let source = r#"
function Demo() -> string {
    `hostname\n`
}
"#;
        let items = parse_and_lower(source);
        assert_eq!(extract_first_string_literal(items), "hostname\n");
    }

    #[test]
    fn backtick_escapes_backtick_and_dollar() {
        let source = r#"
function Demo() -> string {
    `a\`b\${name}c`
}
"#;
        let items = parse_and_lower(source);
        assert_eq!(extract_first_string_literal(items), "a`b${name}c");
    }

    #[test]
    fn backtick_multiline_dedents() {
        let source = "
function Demo() -> string {
    `
        line one
        line two
    `
}
";
        let items = parse_and_lower(source);
        assert_eq!(extract_first_string_literal(items), "line one\nline two");
    }

    #[test]
    fn backtick_single_line_preserves_boundary_whitespace() {
        let source = r#"
function Demo() -> string {
    `  padded content  `
}
"#;
        let items = parse_and_lower(source);
        assert_eq!(extract_first_string_literal(items), "  padded content  ");
    }

    #[test]
    fn backtick_multiline_trims_boundary_layout() {
        let source = [
            "function Demo() -> string {",
            "    `",
            "",
            "        line one",
            "         ",
            "        line two",
            "",
            "    `",
            "}",
        ]
        .join("\n");
        let items = parse_and_lower(&source);
        assert_eq!(extract_first_string_literal(items), "line one\n\nline two");
    }

    #[test]
    fn backtick_multi_tick_ladder_preserves_inner_ticks() {
        let source = "
function Demo() -> string {
    ``inline `code` here``
}
";
        let items = parse_and_lower(source);
        assert_eq!(extract_first_string_literal(items), "inline `code` here");
    }

    #[test]
    fn backtick_interpolation_lowers_to_concat_chain() {
        // BEP §11: `Hello, ${name}!` is an untagged `Expr::Template` whose
        // `Default { elaborated }` realization is the left-folded Binary Add
        // chain ("Hello, " + name.to_string()) + "!" over the segments.
        let source = "
function Demo(name: string) -> string {
    `Hello, ${name}!`
}
";
        let items = parse_and_lower(source);
        let function = first_function(items);
        let Some(FunctionBodyDef::Expr(body, _)) = &function.body else {
            panic!("expected expression body");
        };
        let root = body.root_expr.expect("root");
        let Expr::Block {
            tail_expr: Some(tail),
            ..
        } = &body.exprs[root]
        else {
            panic!("expected Block at root, got {:?}", body.exprs[root]);
        };
        let Expr::Template {
            tag: crate::ast::TemplateTag::Default { elaborated },
            ..
        } = &body.exprs[*tail]
        else {
            panic!(
                "expected untagged Template at tail, got {:?}",
                body.exprs[*tail]
            );
        };
        let Expr::Binary { op, lhs, rhs } = &body.exprs[*elaborated] else {
            panic!(
                "expected Binary at elaborated root, got {:?}",
                body.exprs[*elaborated]
            );
        };
        assert!(matches!(op, crate::ast::BinaryOp::Add));
        assert!(matches!(
            &body.exprs[*rhs],
            Expr::Literal(baml_base::Literal::String(s)) if s == "!"
        ));
        let Expr::Binary {
            op: op2, lhs: lhs2, ..
        } = &body.exprs[*lhs]
        else {
            panic!("expected nested Binary on lhs");
        };
        assert!(matches!(op2, crate::ast::BinaryOp::Add));
        assert!(matches!(
            &body.exprs[*lhs2],
            Expr::Literal(baml_base::Literal::String(s)) if s == "Hello, "
        ));
    }

    #[test]
    fn class_property_syntax_is_structural_ast_data() {
        let items = parse_and_lower(
            r#"
class Config { name string }
function build(name: string) -> unknown {
  let shorthand_object = Config { name };
  let explicit_object = Config { name: name };
  [shorthand_object, explicit_object]
}
"#,
        );
        let function = first_function(items);
        let Some(FunctionBodyDef::Expr(body, _)) = &function.body else {
            panic!("expected expression body");
        };

        let object_syntax: Vec<_> = body
            .exprs
            .iter()
            .filter_map(|(_, expr)| match expr {
                Expr::Object { fields, .. } => fields.first().map(|field| field.syntax),
                _ => None,
            })
            .collect();

        assert_eq!(
            object_syntax,
            vec![
                crate::ast::PropertySyntax::Shorthand,
                crate::ast::PropertySyntax::Explicit,
            ]
        );
    }

    #[test]
    fn map_keys_lower_as_ordinary_expressions() {
        let function = first_function(parse_and_lower(
            r#"
function build(name: string) -> unknown {
  { name: 0, "name": 1, KeyKind.Foo: 2, name + "!": 3, f(): 4, keys[0]: 5 }
}
"#,
        ));
        let Some(FunctionBodyDef::Expr(body, _)) = &function.body else {
            panic!("expected expression body");
        };
        let entries: Vec<_> = body
            .exprs
            .iter()
            .find_map(|(_, expr)| match expr {
                Expr::Map { members } => Some(members),
                _ => None,
            })
            .expect("map")
            .iter()
            .map(|member| match member {
                crate::ast::MapExprMember::Entry(entry) => entry,
                crate::ast::MapExprMember::Spread(_) => panic!("no spread was written"),
            })
            .collect();
        assert_eq!(entries.len(), 6);
        assert!(
            matches!(&body.exprs[entries[0].key], Expr::Path(path) if path.segments() == [baml_base::Name::new("name")])
        );
        assert!(
            matches!(&body.exprs[entries[1].key], Expr::Literal(baml_base::Literal::String(value)) if value == "name")
        );
        assert!(
            matches!(&body.exprs[entries[2].key], Expr::Path(path) if path.segments() == [baml_base::Name::new("KeyKind"), baml_base::Name::new("Foo")])
        );
        assert!(matches!(&body.exprs[entries[3].key], Expr::Binary { .. }));
        assert!(matches!(&body.exprs[entries[4].key], Expr::Call { .. }));
        assert!(matches!(&body.exprs[entries[5].key], Expr::Index { .. }));
    }

    /// A spread keeps its source position among the plain elements: the
    /// order is what the literal means.
    #[test]
    fn list_and_map_spreads_lower_in_source_order() {
        use crate::ast::{ArrayExprElement, MapExprMember};

        let function = first_function(parse_and_lower(
            r#"
function build(xs: int[], m: map<string, int>) -> unknown {
  let list = [...xs, 1, ...xs, 2,];
  { ...m, "k": 1, ...m }
}
"#,
        ));
        let Some(FunctionBodyDef::Expr(body, _)) = &function.body else {
            panic!("expected expression body");
        };
        let elements = body
            .exprs
            .iter()
            .find_map(|(_, expr)| match expr {
                Expr::Array { elements } => Some(elements),
                _ => None,
            })
            .expect("list");
        assert!(matches!(
            elements.as_slice(),
            [
                ArrayExprElement::Spread(_),
                ArrayExprElement::Item(_),
                ArrayExprElement::Spread(_),
                ArrayExprElement::Item(_),
            ]
        ));
        let members = body
            .exprs
            .iter()
            .find_map(|(_, expr)| match expr {
                Expr::Map { members } => Some(members),
                _ => None,
            })
            .expect("map");
        assert!(matches!(
            members.as_slice(),
            [
                MapExprMember::Spread(_),
                MapExprMember::Entry(_),
                MapExprMember::Spread(_),
            ]
        ));
        for member in members {
            if let MapExprMember::Spread(operand) = member {
                assert!(matches!(&body.exprs[*operand], Expr::Path(_)));
            }
        }
    }
}

#[cfg(test)]
mod traverse_coverage_tests {
    use crate::{
        ast::{Expr, FunctionBodyDef, Item},
        traverse::BodyNode,
    };

    /// Every expression and statement a lambda-free body allocates must be
    /// reachable from its root. A child this walker forgets would be silently
    /// dropped by every analysis built on it — an unwalked `throw` simply
    /// vanishes from the function's effect set.
    #[test]
    fn every_allocated_node_is_reachable_from_the_root() {
        let sources = [
            r#"function f(a: int, b: int) -> int throws string {
  let m = { "k": a + b }
  let arr = [a, b, m["k"]]
  for (let x in arr) { if (x > 0) { throw "pos" } }
  let i = 0
  while (i < 3) { i = i + 1 }
  match (a) { 1 => { throw "one" }, _ if b > 0 => { b }, _ => { 0 } }
}"#,
            r#"function g(o: int?, cb: () -> int) -> int throws never {
  defer { let z = 1 }
  let v = o?.to_string()
  let c = cb() catch (e) { _ => 0 }
  return c
}"#,
            r#"function h(xs: int[]) -> int throws never {
  if let [first, ..rest] = xs { return first }
  return 0
}"#,
            // A spread operand is a child of its literal like any element.
            r#"function s(xs: int[], m: map<string, int>) -> int throws string {
  let list = [0, ...xs, ...[throw "list"]]
  let merged = { "a": 1, ...m, ...{ "b": xs.length() } }
  return list.length() + merged.length()
}"#,
            // Backtick templates carry their expressions twice — once in
            // `segments`, once in the desugared tag payload — from the same
            // `ExprId`s. Both must be walked, and neither may be walked twice.
            r#"function t(a: string, n: int) -> string throws never {
  let plain = `hi ${a} there`
  let looped = `${for (let i in [1, 2])}x${a}${endfor}`
  let branched = `${if (n > 0)}pos${else}neg${endif}`
  return plain + looped + branched
}"#,
            // A `let type` binding hides ordinary expression nodes (its
            // operand and `else` block) inside a statement. Canonical
            // traversal must still see each exactly once.
            r#"function runtime_edges(t: reflect.Type, value: int) -> int throws never {
  let type T extends I = t else { return 0 }
  let called = identity<T>(value)
  let tested = value is T
  match (value) {
    T => called,
    _ => if (tested) { value } else { 0 }
  }
}"#,
        ];
        for source in sources {
            for item in super::tests::parse_and_lower(source) {
                let Item::Function(f) = item else { continue };
                let Some(FunctionBodyDef::Expr(body, _)) = &f.body else {
                    continue;
                };
                // Skip bodies containing lambdas: their nodes live in a nested
                // arena, so arena membership and reachability legitimately differ.
                if body.exprs.iter().any(|(_, e)| matches!(e, Expr::Lambda(_))) {
                    continue;
                }
                let Some(root) = body.root_expr else { continue };
                let reached: std::collections::HashSet<BodyNode> =
                    body.reachable_excluding_lambdas(root).into_iter().collect();

                let missed_exprs: Vec<_> = body
                    .exprs
                    .iter()
                    .map(|(id, _)| id)
                    .filter(|id| !reached.contains(&BodyNode::Expr(*id)))
                    .collect();
                let missed_stmts: Vec<_> = body
                    .stmts
                    .iter()
                    .map(|(id, _)| id)
                    .filter(|id| !reached.contains(&BodyNode::Stmt(*id)))
                    .collect();

                // The arena is a DAG (templates share ids between their two
                // representations), so the walk must also not repeat itself:
                // callers that push per visit would report duplicates.
                let walked = body.reachable_excluding_lambdas(root);
                assert_eq!(
                    walked.len(),
                    reached.len(),
                    "`{}` visited {} nodes for {} unique — the walk must de-duplicate",
                    f.name,
                    walked.len(),
                    reached.len(),
                );

                assert!(
                    missed_exprs.is_empty() && missed_stmts.is_empty(),
                    "unreachable nodes in `{}`:\n  exprs: {:?}\n  stmts: {:?}\nsource:\n{source}",
                    f.name,
                    missed_exprs
                        .iter()
                        .map(|id| (*id, &body.exprs[*id]))
                        .collect::<Vec<_>>(),
                    missed_stmts
                        .iter()
                        .map(|id| (*id, &body.stmts[*id]))
                        .collect::<Vec<_>>(),
                );
            }
        }
    }

    #[test]
    fn nb132_c_style_for_empty_condition_lowers_to_bool_true() {
        use crate::{Literal, LoopOrigin, Stmt};
        let source = r#"
function main() -> int {
    let n = 0;
    for (let i = 0; ; i += 1) {
        n += 1;
        if (i == 2) { break; }
    }
    n
}
"#;
        let items = super::tests::parse_and_lower(source);
        let Item::Function(f) = &items[0] else {
            panic!("expected function item");
        };
        let Some(FunctionBodyDef::Expr(body, _)) = &f.body else {
            panic!("expected expr body");
        };
        let while_cond = body
            .stmts
            .iter()
            .find_map(|(_, stmt)| match stmt {
                Stmt::While {
                    condition,
                    origin: LoopOrigin::For { .. },
                    ..
                } => Some(*condition),
                _ => None,
            })
            .expect("expected desugared C-style for loop Stmt::While");
        assert!(
            matches!(body.exprs[while_cond], Expr::Literal(Literal::Bool(true))),
            "expected empty C-style for condition to lower to Literal::Bool(true), got {:?}",
            body.exprs[while_cond]
        );
    }
}

#[cfg(test)]
mod testset_nesting_tests {
    use crate::ast::{Expr, FunctionBodyDef, Item, Stmt};

    /// Count the compiler's test and testset registration calls in a body.
    ///
    /// Lambda bodies share this arena, so the flat scan already covers the
    /// registration lambdas the test/testset wrappers introduce.
    fn count_registrations(body: &crate::ast::ExprBody) -> usize {
        let mut n = 0;
        for (_, expr) in body.exprs.iter() {
            if let Expr::Call { callee, .. } = expr {
                if let Expr::MemberAccess { member, .. } = &body.exprs[*callee]
                    && matches!(member.as_str(), "_register_test" | "_register_test_set")
                {
                    n += 1;
                }
                if let Expr::Path(segments) = &body.exprs[*callee]
                    && segments.last().is_some_and(|s| {
                        matches!(s.as_str(), "register_test_at" | "register_test_set_at")
                    })
                {
                    n += 1;
                }
            }
        }
        n
    }

    fn count_missing_stmts(body: &crate::ast::ExprBody) -> usize {
        body.stmts
            .iter()
            .filter(|(_, s)| matches!(s, Stmt::Missing))
            .count()
    }

    /// A `test` nested inside a `testset` registers; a `test` nested inside a
    /// `test` does not.
    ///
    /// The distinction is carried entirely by `LoweringContext::testset_collector_var`:
    /// a testset body sets it, a test body clears it. Both intents are currently
    /// expressed by *which constructor* builds the body's context, so anything
    /// that changes how those bodies are lowered has to reproduce both — set and
    /// clear. Getting only the "set" half right makes `test` silently nest.
    #[test]
    fn a_test_inside_a_test_does_not_register() {
        let (items, diags) = super::tests::parse_and_lower_with_diagnostics(
            r#"testset "Outer" {
  test "Middle" {
    test "Inner" {
      assert.is_true(true)
    }
  }
}"#,
        );
        // `Inner` sits in a test body, which is no testset's: reported, not
        // dropped silently.
        assert!(
            diags.iter().any(|diag| matches!(
                diag,
                crate::LoweringDiagnostic::TestOutsideTestset {
                    kind: crate::lowering_diagnostic::TestBlockKind::Test,
                    ..
                }
            )),
            "{diags:#?}"
        );

        let init = items
            .iter()
            .find_map(|item| match item {
                Item::Function(f) if crate::is_init_test_function(&f.name) => Some(f),
                _ => None,
            })
            .expect("expected a synthesized $init_test function");
        let Some(FunctionBodyDef::Expr(body, _)) = &init.body else {
            panic!("expected an expression body for $init_test");
        };

        // Outer testset + Middle test = 2. `Inner` sits in a test body, where
        // the collector is cleared, so it lowers to `Stmt::Missing` instead.
        assert_eq!(
            count_registrations(body),
            2,
            "expected exactly the testset and the test it contains to register"
        );
        assert!(
            count_missing_stmts(body) >= 1,
            "expected the doubly-nested `test` to lower to `Stmt::Missing`"
        );
    }
}

#[cfg(test)]
mod lambda_arena_tests {
    use crate::ast::{Expr, FunctionBodyDef, Item, Stmt};

    /// A lambda's body is allocated in the enclosing function's arena, and is
    /// *not* reachable from that function's root.
    ///
    /// This is why effect analyses cannot scan the arena flatly: a `throw`
    /// written inside a lambda is a sibling of the function's own statements,
    /// indistinguishable from one the function wrote itself.
    #[test]
    fn a_lambdas_throw_is_in_the_enclosing_arena_but_not_reachable_from_its_root() {
        let items = super::tests::parse_and_lower(
            r#"function defines(value: int) -> int throws never {
  let risky = (n: int) -> int {
    throw "boom"
  }
  return value
}"#,
        );
        let Some(Item::Function(f)) = items.into_iter().next() else {
            panic!("expected a function item");
        };
        let Some(FunctionBodyDef::Expr(body, _)) = &f.body else {
            panic!("expected an expression body");
        };

        let throw_stmts: Vec<_> = body
            .stmts
            .iter()
            .filter(|(_, s)| matches!(s, Stmt::Throw { .. }))
            .map(|(id, _)| id)
            .collect();
        assert_eq!(
            throw_stmts.len(),
            1,
            "the lambda's `throw` must live in the enclosing function's arena"
        );

        let root = body.root_expr.expect("root");
        let reached = body.reachable_excluding_lambdas(root);
        assert!(
            !reached.contains(&crate::traverse::BodyNode::Stmt(throw_stmts[0])),
            "a structural walk that stops at lambdas must not reach the lambda's `throw`"
        );

        // And the lambda really does own it.
        let lambda_root = body
            .exprs
            .iter()
            .find_map(|(_, e)| match e {
                Expr::Lambda(l) => l.body,
                _ => None,
            })
            .expect("lambda body");
        assert!(
            body.reachable_excluding_lambdas(lambda_root)
                .contains(&crate::traverse::BodyNode::Stmt(throw_stmts[0])),
            "walking from the lambda's own root must reach its `throw`"
        );
    }
}

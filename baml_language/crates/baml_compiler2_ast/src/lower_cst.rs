use baml_base::{Name, Path, compiler_path};
use text_size::TextRange;

use crate::{
    LoweringDiagnostic,
    ast::{
        CallArg, Expr, ExprId, FunctionBodyDef, FunctionDef, FunctionDefaults, LambdaDef,
        LambdaKind, Param, TypeExprKind,
    },
    lower_expr_body,
};

pub(crate) fn check_missing_type(
    type_expr: &crate::ast::TypeExpr,
    context: String,
    span: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) {
    if matches!(type_expr.kind, crate::ast::TypeExprKind::Missing) {
        diags.push(LoweringDiagnostic::UnparseableType { context, span });
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ClassMethodContext<'a> {
    pub(crate) name: &'a Name,
    pub(crate) generic_params: &'a [crate::ast::GenericParam],
}

pub(crate) fn append_spec_client_param(
    params: &mut Vec<Param>,
    defaults: &mut FunctionDefaults,
    span: text_size::TextRange,
) {
    let null_default = {
        let id = defaults.exprs.exprs.alloc(Expr::Null);
        defaults.source_map.expr_spans.alloc(span);
        id
    };
    let client_ty = TypeExprKind::named(baml_base::compiler_path!(ai.Client)).at(span);
    params.push(Param {
        name: Name::new("client"),
        type_expr: Some(
            TypeExprKind::Optional {
                inner: Box::new(client_ty),
            }
            .at(span),
        ),
        default: Some(crate::ast::DefaultExprId::new(null_default)),
        span,
        name_span: span,
    });
}

pub(crate) fn append_spec_on_event_param(
    params: &mut Vec<Param>,
    defaults: &mut FunctionDefaults,
    span: text_size::TextRange,
) {
    let null_default = {
        let id = defaults.exprs.exprs.alloc(Expr::Null);
        defaults.source_map.expr_spans.alloc(span);
        id
    };
    let event_ty = TypeExprKind::named(baml_base::compiler_path!(ai.events.Event)).at(span);
    let listener_ty = TypeExprKind::Function {
        params: vec![crate::ast::FunctionTypeParam {
            name: None,
            optional: false,
            ty: event_ty,
        }],
        ret: Box::new(TypeExprKind::Null.at(span)),
        throws: None,
    }
    .at(span);
    params.push(Param {
        name: Name::new("on_event"),
        type_expr: Some(
            TypeExprKind::Optional {
                inner: Box::new(listener_ty),
            }
            .at(span),
        ),
        default: Some(crate::ast::DefaultExprId::new(null_default)),
        span,
        name_span: span,
    });
}

pub(crate) fn reject_reserved_llm_params(
    params: &mut Vec<Param>,
    function_name: &str,
    diags: &mut Vec<LoweringDiagnostic>,
) {
    const RESERVED: &[(&str, &str)] = &[
        ("client", "the compiler-injected LLM client override"),
        (
            "on_event",
            "the compiler-injected LLM event listener override",
        ),
        ("ctx", "the compiler-provided prompt context"),
    ];

    params.retain(|param| {
        let Some((param_name, reserved_for)) = RESERVED
            .iter()
            .find(|(name, _)| *name == param.name.as_str())
        else {
            return true;
        };
        diags.push(LoweringDiagnostic::ReservedLlmParam {
            function_name: function_name.to_string(),
            param_name: (*param_name).to_string(),
            reserved_for,
            span: param.name_span,
        });
        false
    });
}

pub const SHORTHAND_PROVIDERS: &[(&str, Path)] = &[
    ("openai", compiler_path!(openai.ResponsesClient.new)),
    ("openai-chat", compiler_path!(openai.ChatClient.new)),
    (
        "openai-decisions",
        compiler_path!(openai.DecisionsClient.new),
    ),
    ("openai-images", compiler_path!(openai.ImageClient.new)),
    ("ollama", compiler_path!(openai.OllamaClient.new)),
    ("openrouter", compiler_path!(openai.OpenRouterClient.new)),
    ("anthropic", compiler_path!(anthropic.Client.new)),
    ("typesafeai", compiler_path!(typesafeai.Client.new)),
    ("google", compiler_path!(google.GeminiClient.new)),
    ("vertex", compiler_path!(google.VertexClient.new)),
    ("bedrock", compiler_path!(aws.BedrockClient.new)),
    (
        "ai-gateway-images",
        compiler_path!(vercel.AiGatewayImageClient.new),
    ),
    (
        "claude-code",
        compiler_path!(claude_code.ClaudeCodeClient.new),
    ),
    ("codex", compiler_path!(codex.CodexClient.new)),
];

const AZURE_SHORTHAND_REMOVED: &str = "there is no \"azure/<model>\" shorthand: an Azure \
     request goes to a deployment, which a model name does not identify; build \
     openai.AzureClient.new(model = ..., deployment_id = ..., resource_name = ...)";

pub(crate) fn spec_client_provider(client: &str) -> Option<&'static Path> {
    let (prefix, _model) = client.split_once('/')?;
    SHORTHAND_PROVIDERS
        .iter()
        .find(|(known, _)| *known == prefix)
        .map(|(_, constructor)| constructor)
}

pub(crate) fn warn_quoted_prompt_interpolation(
    text: &str,
    range: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) {
    for (offset, _) in text.match_indices("${") {
        let offset = u32::try_from(offset).expect("prompt literal exceeds u32 length");
        let start = range.start() + text_size::TextSize::from(offset);
        diags.push(LoweringDiagnostic::QuotedPromptInterpolation {
            span: text_size::TextRange::new(start, start + text_size::TextSize::of("${")),
        });
    }
}

pub(crate) fn classify_client_string(
    function_name: &str,
    text: &str,
    span: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) -> Option<lower_expr_body::LlmClient> {
    let Some((prefix, model)) = text.split_once('/') else {
        diags.push(LoweringDiagnostic::InvalidLlmClient {
            function_name: function_name.to_string(),
            reason: format!("\"{text}\" is not a \"provider/model\" string (no `/`)"),
            span,
        });
        return None;
    };
    let Some(constructor) = spec_client_provider(text) else {
        if prefix == "azure" {
            diags.push(LoweringDiagnostic::InvalidLlmClient {
                function_name: function_name.to_string(),
                reason: AZURE_SHORTHAND_REMOVED.to_string(),
                span,
            });
            return None;
        }
        diags.push(LoweringDiagnostic::InvalidLlmClient {
            function_name: function_name.to_string(),
            reason: format!(
                "no builtin provider for prefix \"{prefix}\"; construct a client \
                 value instead (OpenAI-compatible endpoints: \
                 openai.GenericClient.new(base_url = ..., model = \"{model}\"))"
            ),
            span,
        });
        return None;
    };
    Some(lower_expr_body::LlmClient::Provider {
        constructor,
        model: model.to_string(),
    })
}

pub(crate) fn reject_unquoted_client_shorthand(
    function_name: &str,
    text: &str,
    span: text_size::TextRange,
    diags: &mut Vec<LoweringDiagnostic>,
) -> bool {
    if text.contains('/') && !text.contains(char::is_whitespace) {
        diags.push(LoweringDiagnostic::InvalidLlmClient {
            function_name: function_name.to_string(),
            reason: format!("quote the model string: client: \"{text}\""),
            span,
        });
        return true;
    }
    false
}

pub fn init_test_key_from_path(path: &std::path::Path) -> String {
    let stem = path.with_extension("").to_string_lossy().replace('\\', "/");
    let mut key: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let looks_hashed = key.len() > 9 && {
        let (head, tail) = key.split_at(key.len() - 8);
        head.ends_with('_') && tail.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    if key != stem || looks_hashed || path.extension().is_some_and(|ext| ext != "baml") {
        let full = path.to_string_lossy().replace('\\', "/");
        let hash = full.bytes().fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        key = format!("{key}_{hash:08x}");
    }
    key
}

pub(crate) fn test_owner_from_path(path: Option<&std::path::Path>) -> String {
    path.map(baml_base::namespace::namespace_path)
        .unwrap_or_default()
        .iter()
        .fold("root".to_string(), |owner, name| format!("{owner}.{name}"))
}

pub fn test_site_key(file_key: Option<&str>, index: usize) -> String {
    format!("{}#{index}", file_key.unwrap_or(""))
}

pub fn is_init_test_function(name: &str) -> bool {
    name.starts_with("$init_test")
}

pub(crate) fn synthesize_init_test_function<R: TestRegistration>(
    registrations: &[R],
    file_path: Option<&std::path::Path>,
    explicit_test_owner: Option<&str>,
    diags: &mut Vec<LoweringDiagnostic>,
    env_var_refs: &mut Vec<crate::EnvVarRef>,
) -> FunctionDef {
    let file_key = file_path.map(init_test_key_from_path);
    let fn_name = match &file_key {
        Some(key) => format!("$init_test_{key}"),
        None => "$init_test".to_string(),
    };
    let span = text_size::TextRange::default();

    let mut ctx = lower_expr_body::LoweringContext::new();
    let test_owner = explicit_test_owner
        .map(str::to_owned)
        .unwrap_or_else(|| test_owner_from_path(file_path));

    let mut stmt_ids: Vec<crate::ast::StmtId> = Vec::with_capacity(registrations.len());
    for (index, reg) in registrations.iter().enumerate() {
        let site = test_site_key(file_key.as_deref(), index);
        let stmt_expr = synthesize_register_call(reg, &test_owner, &site, &mut ctx);
        stmt_ids.push(ctx.alloc_stmt(crate::ast::Stmt::Expr(stmt_expr), span));
    }

    let null_expr = ctx.alloc_expr(Expr::Null, span);
    let block_expr = ctx.alloc_expr(
        Expr::Block {
            stmts: stmt_ids,
            tail_expr: Some(null_expr),
        },
        span,
    );

    let (body, source_map, finish_diags, finish_env_refs) = ctx.finish(Some(block_expr));
    diags.extend(finish_diags);
    env_var_refs.extend(finish_env_refs);

    let registry_param = Param {
        name: Name::new(" __registry"),
        type_expr: Some(
            crate::ast::TypeExprKind::named(baml_base::compiler_path!(testing.TestCollector))
                .at(span),
        ),
        default: None,
        span,
        name_span: span,
    };

    FunctionDef {
        name: Name::new(&fn_name),
        generic_params: vec![],
        params: vec![registry_param],
        defaults: FunctionDefaults::empty(),
        return_type: Some(crate::ast::TypeExprKind::Null.at(span)),
        throws: None,
        body: Some(FunctionBodyDef::Expr(body, source_map)),
        declarative_meta: None,
        metadata: crate::ast::FunctionMetadata::language_internal(
            crate::ast::FunctionOrigin::TestInitializer,
        ),
        docstring: None,
        header_title: None,
        is_tagged_template_tag: false,
        trust_me_bro: None,
        directives: crate::ast::RustDirectives::NONE,
        effects: None,
        dispatches: None,
        rust_crate: None,
        rust_crate_span: None,
        trace_hook: None,
        span,
        name_span: span,
    }
}

pub fn test_file_global_name(path: &std::path::Path) -> String {
    format!("$tests_{}", init_test_key_from_path(path))
}

pub fn synthesize_test_list_let(files: &[Path]) -> crate::ast::LetDef {
    let span = text_size::TextRange::default();
    let mut ctx = lower_expr_body::LoweringContext::new();
    let elements = files
        .iter()
        .map(|file| {
            crate::ast::ArrayExprElement::Item(ctx.alloc_expr(Expr::Path(file.clone()), span))
        })
        .collect();
    let list = ctx.alloc_expr(Expr::Array { elements }, span);
    let (body, source_map, _, _) = ctx.finish(Some(list));
    crate::ast::LetDef {
        name: Name::new("$tests"),
        type_annotation: Some(
            crate::ast::TypeExprKind::List {
                inner: Box::new(
                    crate::ast::TypeExprKind::named(compiler_path!(reflect._TestSource)).at(span),
                ),
            }
            .at(span),
        ),
        initializer: Some((body, source_map)),
        origin: crate::ast::LetOrigin::TestList,
        docstring: None,
        span,
        name_span: span,
    }
}

pub(crate) fn synthesize_test_file_let(
    registrar: &FunctionDef,
    file_path: Option<&std::path::Path>,
    diags: &mut Vec<LoweringDiagnostic>,
    env_var_refs: &mut Vec<crate::EnvVarRef>,
) -> crate::ast::LetDef {
    let span = text_size::TextRange::default();
    let mut ctx = lower_expr_body::LoweringContext::new();
    let constructor = ctx.alloc_expr(Expr::Path(compiler_path!(testing.TestFile.new)), span);
    let registrar_ref = ctx.alloc_expr(Expr::Path(Path::bare(registrar.name.clone())), span);
    let file = ctx.alloc_expr(
        Expr::Call {
            callee: constructor,
            type_args: vec![],
            args: vec![CallArg::positional(registrar_ref)],
        },
        span,
    );
    let (body, source_map, finish_diags, finish_env_refs) = ctx.finish(Some(file));
    diags.extend(finish_diags);
    env_var_refs.extend(finish_env_refs);
    crate::ast::LetDef {
        name: Name::new(match file_path {
            Some(path) => test_file_global_name(path),
            None => "$tests_".to_string(),
        }),
        type_annotation: None,
        initializer: Some((body, source_map)),
        origin: crate::ast::LetOrigin::TestFile,
        docstring: None,
        span,
        name_span: span,
    }
}

pub(crate) trait TestRegistration {
    fn is_set(&self) -> bool;
    fn body_span(&self) -> TextRange;
    fn lower_name(&self, ctx: &mut lower_expr_body::LoweringContext) -> ExprId;
    fn lower_body(&self, ctx: &mut lower_expr_body::LoweringContext, span: TextRange) -> ExprId;
    fn lower_runner(&self, ctx: &mut lower_expr_body::LoweringContext, span: TextRange) -> ExprId;
}

fn synthesize_register_call<R: TestRegistration>(
    reg: &R,
    test_owner: &str,
    site: &str,
    ctx: &mut lower_expr_body::LoweringContext,
) -> ExprId {
    let span = text_size::TextRange::default();
    let collector_param = || Param {
        name: Name::new("testset"),
        type_expr: Some(
            crate::ast::TypeExprKind::named(baml_base::compiler_path!(testing.TestCollector))
                .at(span),
        ),
        default: None,
        span,
        name_span: span,
    };
    let lambda_body = reg.lower_body(ctx, span);
    let (params, register) = if reg.is_set() {
        (vec![collector_param()], "register_test_set_at")
    } else {
        (vec![], "register_test_at")
    };
    let lambda_def = LambdaDef {
        kind: LambdaKind::Anonymous,
        params,
        defaults: FunctionDefaults::empty(),
        return_type: Some(crate::ast::TypeExprKind::Null.at(span)),
        throws: None,
        body: Some(lambda_body),
        span,
    };

    let method_call_target = ctx.alloc_expr(
        Expr::Path(baml_base::Path::new(vec![
            Name::new(" __registry"),
            Name::new(register),
        ])),
        span,
    );

    let name_arg = reg.lower_name(ctx);
    let owner_arg = ctx.alloc_expr(
        Expr::Literal(crate::ast::Literal::String(test_owner.to_string())),
        span,
    );
    let lambda_arg = ctx.alloc_expr(Expr::Lambda(Box::new(lambda_def)), reg.body_span());
    let runner_arg = reg.lower_runner(ctx, span);
    let site_arg = ctx.alloc_expr(
        Expr::Literal(crate::ast::Literal::String(site.to_string())),
        span,
    );

    ctx.alloc_expr(
        Expr::Call {
            callee: method_call_target,
            type_args: vec![],
            args: vec![
                CallArg::positional(owner_arg),
                CallArg::positional(name_arg),
                CallArg::positional(lambda_arg),
                CallArg::positional(runner_arg),
                CallArg::positional(site_arg),
            ],
        },
        span,
    )
}

#[cfg(test)]
mod test_owner_tests {
    use std::path::Path;

    use super::{init_test_key_from_path, test_owner_from_path};

    #[test]
    fn init_test_keys_differ_for_paths_that_sanitize_alike() {
        let keys: Vec<String> = ["a_b.baml", "a/b.baml", "a-b.baml", "a.b.baml"]
            .into_iter()
            .map(|p| init_test_key_from_path(Path::new(p)))
            .collect();
        assert_eq!(keys[0], "a_b");
        let hashed = &keys[2];
        assert_ne!(
            init_test_key_from_path(Path::new(&format!("{hashed}.baml"))),
            *hashed
        );
        for (i, a) in keys.iter().enumerate() {
            assert!(a.starts_with("a_b"), "{a}");
            for b in &keys[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn path_owner_is_the_namespace_of_the_file() {
        for (path, owner) in [
            ("tests.baml", "root"),
            ("orders/v2/tests.baml", "root.orders.v2"),
            ("orders/_fixtures/tests.baml", "root.orders"),
        ] {
            assert_eq!(test_owner_from_path(Some(Path::new(path))), owner);
        }
    }
}

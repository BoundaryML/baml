use baml_base::{CLONE_INTERFACE, Hold, Name, Path, compiler_path};
use baml_words::CLONE_METHOD;
use text_size::TextRange;

use crate::{
    LoweringDiagnostic,
    ast::{
        CallArg, Expr, ExprId, FieldDef, FunctionBodyDef, FunctionDef, FunctionDefaults,
        FunctionMetadata, FunctionOrigin, ImplementsForDef, LambdaDef, LambdaKind, ObjectExprField,
        ObjectExprMember, Param, RustDirectives, TagExprs, TypeExprKind,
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

/// The builtin `"provider/model"` shorthand: each prefix and the provider
/// class it constructs (`<pkg>.<class>.new(model = ...)`).
///
/// Azure is deliberately absent: an Azure request goes to a deployment, which
/// a model name does not identify, so `openai.AzureClient` must be built with
/// its `deployment_id` or `base_url`.
///
/// The ONE provider table: an `ai.clients.resolve(selector)` call is completed
/// with a lambda synthesized from it. The stdlib never names a provider
/// package — every provider implements `ai.Client`, so `ai` sits below them in
/// the package graph.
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
    // A clean key that already ends like a hashed one is hashed too, so no
    // clean key equals a hashed one.
    let looks_hashed = key.len() > 9 && {
        let (head, tail) = key.split_at(key.len() - 8);
        head.ends_with('_') && tail.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    if key != stem || looks_hashed || path.extension().is_some_and(|ext| ext != "baml") {
        // FNV-1a: stable across builds and platforms, unlike `DefaultHasher`.
        let full = path.to_string_lossy().replace('\\', "/");
        let hash = full.bytes().fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
        key = format!("{key}_{hash:08x}");
    }
    key
}

/// Public owner of tests declared in `path`. User package names are deliberately
/// not embedded in test ids: `root` is stable across package renames, while
/// the file's namespace is spelled as in code (`root.orders.v2`).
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

/// The function is named `"$init_test_<sanitized_path>"` to avoid collisions
/// when multiple files contain tests. The suffix is derived from the file path
/// rather than its `FileId`: a `FileId` is a load-order index that shifts
/// whenever an earlier file is added (e.g. a new stdlib file), which would
/// churn every snapshot referencing the name. The path is stable across
/// compilations. When no path is available, uses plain `"$init_test"`.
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

    // The single parameter: `__registry: testing.TestCollector`, spelled
    // with a leading space so no test body can name it.
    let registry_param = Param {
        hold: baml_base::Hold::Look,
        is_last: false,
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
        lends: None,
        throws: None,
        body: Some(FunctionBodyDef::Expr(body, source_map)),
        metadata: crate::ast::FunctionMetadata::language_internal(
            crate::ast::FunctionOrigin::TestInitializer,
        ),
        docstring: None,
        is_inline: false,
        is_tagged_template_tag: false,
        trust_me_bro: None,
        directives: crate::ast::RustDirectives::NONE,
        rust_crate: None,
        rust_crate_span: None,
        trace_hook: None,
        attributes: Vec::new(),
        tag_exprs: crate::ast::TagExprs::empty(),
        span,
        name_span: span,
    }
}

pub fn test_file_global_name(path: &std::path::Path) -> String {
    format!("$tests_{}", init_test_key_from_path(path))
}

/// The global that lists a package's test files, declared by one of them:
///
/// ```baml
/// const $tests: reflect._TestSource[] = [root.a.$tests_a_main, root.b.$tests_b_main];
/// ```
///
/// `files` are the `$tests_<file>` globals as paths from the package root, in
/// the order the package lists its test files. The initializer reads those
/// globals and runs nothing else. The testing package reads this one global
/// to find a package's tests. Its element type is the interface `reflect`
/// declares because arrays are matched by their exact element type at run
/// time, and `reflect.Package.tests` cannot name `testing.TestFile`.
pub fn synthesize_test_list_global(files: &[Path]) -> crate::ast::GlobalDef {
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
    crate::ast::GlobalDef {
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
        origin: crate::ast::GlobalOrigin::TestList,
        docstring: None,
        span,
        name_span: span,
    }
}

/// Writes what `implements baml.Clone {}` leaves out: a `clone` that clones
/// every field.
///
/// ```text
/// function clone(self) -> Self throws never {
///     Pair<A, B> { a: self.a.clone(), b: self.b.clone() }
/// }
/// ```
///
/// The block then asks of each type parameter what it asks of a field, so
/// `Pair<A, B>` can be cloned when `A` and `B` can.
pub(crate) fn write_empty_clone(
    block: &mut ImplementsForDef,
    class_name: &Name,
    fields: &[FieldDef],
) {
    let is_clone = matches!(
        &block.interface_target.kind,
        TypeExprKind::Path { path, .. } if CLONE_INTERFACE.is_written_as(path)
    );
    if !is_clone
        || !block.methods.is_empty()
        || !block.field_links.is_empty()
        || !block.associated_type_bindings.is_empty()
    {
        return;
    }
    let span = block.interface_target.span;
    let self_name = Name::new_static("self");
    let mut ctx = lower_expr_body::LoweringContext::new();
    ctx.synthesizing = true;
    let members = fields
        .iter()
        .map(|field| {
            let object = ctx.alloc_expr(Expr::Path(Path::bare(self_name.clone())), span);
            let value = ctx.alloc_expr(
                Expr::MemberAccess {
                    base: object,
                    member: field.name.clone(),
                },
                span,
            );
            let callee = ctx.alloc_expr(
                Expr::MemberAccess {
                    base: value,
                    member: Name::new_static(CLONE_METHOD),
                },
                span,
            );
            let clone = ctx.alloc_expr(
                Expr::Call {
                    callee,
                    type_args: Vec::new(),
                    args: Vec::new(),
                },
                span,
            );
            ObjectExprMember::Field(ObjectExprField::explicit(field.name.clone(), clone))
        })
        .collect();
    let object = ctx.alloc_expr(
        Expr::Object {
            type_name: Path::bare(class_name.clone()),
            type_args: block
                .generic_params
                .iter()
                .map(|param| TypeExprKind::named(Path::bare(param.name.clone())).at(span))
                .collect(),
            members,
        },
        span,
    );
    let body = ctx.alloc_expr(
        Expr::Block {
            stmts: Vec::new(),
            tail_expr: Some(object),
        },
        span,
    );
    let (body, source_map, _, _) = ctx.finish(Some(body));
    for param in &mut block.generic_params {
        param.bounds.push(block.interface_target.clone());
    }
    block.methods.push(FunctionDef {
        name: Name::new_static(CLONE_METHOD),
        generic_params: Vec::new(),
        params: vec![Param {
            hold: Hold::Look,
            is_last: false,
            name: self_name,
            type_expr: None,
            default: None,
            span,
            name_span: span,
        }],
        defaults: FunctionDefaults::empty(),
        return_type: Some(TypeExprKind::named(Path::bare(Name::new_static("Self"))).at(span)),
        lends: None,
        throws: Some(TypeExprKind::Never.at(span)),
        body: Some(FunctionBodyDef::Expr(body, source_map)),
        metadata: FunctionMetadata::user_facing(FunctionOrigin::AutoDerive),
        docstring: None,
        is_inline: false,
        is_tagged_template_tag: false,
        trust_me_bro: None,
        directives: RustDirectives::NONE,
        rust_crate: None,
        rust_crate_span: None,
        trace_hook: None,
        attributes: Vec::new(),
        tag_exprs: TagExprs::empty(),
        span,
        name_span: span,
    });
}

pub(crate) fn synthesize_test_file_global(
    registrar: &FunctionDef,
    file_path: Option<&std::path::Path>,
    diags: &mut Vec<LoweringDiagnostic>,
    env_var_refs: &mut Vec<crate::EnvVarRef>,
) -> crate::ast::GlobalDef {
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
    crate::ast::GlobalDef {
        name: Name::new(match file_path {
            Some(path) => test_file_global_name(path),
            None => "$tests_".to_string(),
        }),
        // Written, so that typing `$tests` does not infer every test body.
        type_annotation: Some(
            crate::ast::TypeExprKind::named(compiler_path!(testing.TestFile)).at(span),
        ),
        initializer: Some((body, source_map)),
        origin: crate::ast::GlobalOrigin::TestFile,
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
        hold: baml_base::Hold::Look,
        is_last: false,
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
        captures: Vec::new(),
        defaults: FunctionDefaults::empty(),
        return_type: Some(crate::ast::TypeExprKind::Null.at(span)),
        lends: None,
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
    // The lambda carries the body's real source range so HIR scope lookup
    // resolves names inside the body correctly. The body's statements carry
    // real source offsets, so a synthetic span (disjoint from those offsets)
    // would make `scope_at_offset` miss the lambda scope, and every
    // `own`-bound local would fail to resolve (reading the local would fall
    // back to a null placeholder). The range is unique per test block, so
    // distinct lambda scopes stay distinguishable.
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

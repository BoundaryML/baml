use baml_base::Name;
use la_arena::Arena;
use text_size::TextRange;

use crate::{
    LoweringDiagnostic,
    ast::{
        ArrayExprElement, AstSourceMap, BinaryOp, CallArg, CatchArm, CatchArmId, CatchClause,
        CatchClauseKind, Expr, ExprBody, ExprId, FunctionDefaults, LambdaDef, LambdaKind,
        LetOrigin, Literal, LoopOrigin, MapExprMember, MatchArm, MatchArmId, ObjectExprField,
        Param, PatId, Pattern, Stmt, StmtId, TemplateIfBranch, TemplateSegment, TypeAnnotId,
        TypeExpr, TypeExprKind,
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVarRef {
    pub name: String,
    pub range: TextRange,
}

pub(crate) fn ascription_type_expr(
    patterns: &la_arena::Arena<Pattern>,
    sub: PatId,
) -> Option<TypeExpr> {
    match &patterns[sub] {
        Pattern::Type(type_expr) => Some(type_expr.clone()),
        Pattern::Or(alternatives) => {
            let variants = alternatives
                .iter()
                .map(|&alternative| match &patterns[alternative] {
                    Pattern::Type(type_expr) => Some(type_expr.clone()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            let span = variants
                .iter()
                .map(|variant| variant.span)
                .reduce(TextRange::cover)?;
            Some(TypeExpr {
                kind: crate::ast::TypeExprKind::Union { variants },
                span,
            })
        }
        _ => None,
    }
}

pub(crate) trait LlmSpecSource {
    fn prompt_span(&self) -> TextRange;
    fn prompt_segments(&self, ctx: &mut LoweringContext) -> Vec<TemplateSegment>;
    fn tools(
        &self,
        ctx: &mut LoweringContext,
        span: TextRange,
        wrap_bare_ref: &mut dyn FnMut(&mut LoweringContext, ExprId) -> ExprId,
    ) -> Option<ExprId>;
    fn client_expr(&self, ctx: &mut LoweringContext, span: TextRange) -> ExprId;
}

pub(crate) enum LlmClient {
    Provider {
        constructor: &'static baml_base::Path,
        model: String,
    },
    Expr,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn synthesize_llm_spec_body(
    function_name: &str,
    param_names: &[Name],
    generic_param_names: &[Name],
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
    client: &LlmClient,
    out_type: Option<crate::ast::TypeExpr>,
    source: &dyn LlmSpecSource,
    span: TextRange,
) -> (
    ExprBody,
    AstSourceMap,
    Vec<TemplateSegment>,
    Vec<LoweringDiagnostic>,
    Vec<EnvVarRef>,
) {
    use crate::ast::{CallArg, Literal};

    let mut ctx = LoweringContext::new();

    let name_lit = ctx.alloc_expr(
        Expr::Literal(Literal::String(function_name.to_string())),
        span,
    );

    let binds_receiver = owner_class_name.is_some()
        && param_names
            .first()
            .is_some_and(|name| name.as_str() == "self");
    let target_name = Name::new(function_name);
    let target = if binds_receiver {
        let receiver = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(Name::new("self"))), span);
        ctx.alloc_expr(
            Expr::MemberAccess {
                base: receiver,
                member: target_name,
            },
            span,
        )
    } else if let Some(owner) = owner_class_name {
        ctx.alloc_expr(
            Expr::Path(baml_base::Path::compiler_item(vec![
                owner.clone(),
                target_name,
            ])),
            span,
        )
    } else {
        ctx.alloc_expr(
            Expr::Path(baml_base::Path::compiler_item(vec![target_name])),
            span,
        )
    };
    let target_args = companion_type_args(
        generic_param_names,
        owner_generic_param_names,
        owner_class_name.is_some() && !binds_receiver,
        span,
    );
    let target = if target_args.is_empty() {
        target
    } else {
        ctx.alloc_expr(
            Expr::GenericApply {
                base: target,
                type_args: target_args,
            },
            span,
        )
    };

    let members: Vec<MapExprMember> = param_names
        .iter()
        .map(|name| {
            let key = ctx.alloc_expr(
                Expr::Literal(Literal::String(name.as_str().to_string())),
                span,
            );
            let value = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(name.clone())), span);
            MapExprMember::entry(key, value)
        })
        .collect();
    let args_map = ctx.alloc_expr(Expr::Map { members }, span);

    let of_param_name = Name::new(" __spec_output_format");
    let prompt_lambda_span = source.prompt_span();
    let prompt_start = TextRange::empty(prompt_lambda_span.start());
    let of_ref = ctx.alloc_expr(
        Expr::Path(baml_base::Path::bare(of_param_name.clone())),
        prompt_start,
    );
    let spec_ctx_obj = ctx.alloc_expr(
        Expr::Object {
            type_name: baml_base::compiler_path!(ai.internal.SpecCtx),
            type_args: vec![],
            fields: vec![ObjectExprField::explicit(
                Name::new("_output_format"),
                of_ref,
            )],
            spreads: vec![],
        },
        prompt_start,
    );
    let ctx_pat = ctx.alloc_pattern(
        Pattern::Bind {
            name: Name::new("ctx"),
            subpat: None,
        },
        prompt_start,
    );
    let let_ctx = ctx.alloc_stmt(
        Stmt::Let {
            pattern: ctx_pat,
            initializer: Some(spec_ctx_obj),
            origin: LetOrigin::Source,
            else_branch: None,
        },
        prompt_start,
    );
    let segments = source.prompt_segments(&mut ctx);
    let prompt_local_callees: Vec<(ExprId, ExprId, baml_base::Path)> = ctx
        .exprs
        .iter()
        .filter_map(|(call, expr)| {
            let Expr::Call { callee, .. } = expr else {
                return None;
            };
            let Expr::Path(path) = &ctx.exprs[*callee] else {
                return None;
            };
            let [name] = path.segments() else {
                return None;
            };
            let target = match name.as_str() {
                "role" => baml_base::compiler_path!(ai.internal.make_role),
                "cache" => baml_base::compiler_path!(ai.internal.make_cache),
                _ => return None,
            };
            Some((call, *callee, target))
        })
        .collect();
    for (call, callee, target) in prompt_local_callees {
        let is_cache = target.leaf().as_str() == "make_cache";
        ctx.exprs[callee] = Expr::Path(target);
        if is_cache
            && let Expr::Call { args, .. } = &mut ctx.exprs[call]
            && let [only] = args.as_mut_slice()
            && only.label.is_none()
        {
            only.label = Some(Name::new("args"));
        }
    }

    let prev_synth = std::mem::replace(&mut ctx.synthesizing, true);
    let tagged_expr = ctx.elaborate_tagged_body(&segments, prompt_lambda_span);
    ctx.synthesizing = prev_synth;

    let tagged_name = Name::new(" __spec_tagged_prompt");
    let tagged_pat = ctx.alloc_pattern(
        Pattern::Bind {
            name: tagged_name.clone(),
            subpat: None,
        },
        prompt_start,
    );
    let let_tagged = ctx.alloc_stmt(
        Stmt::Let {
            pattern: tagged_pat,
            initializer: Some(tagged_expr),
            origin: LetOrigin::Source,
            else_branch: None,
        },
        prompt_start,
    );
    let parts_base = ctx.alloc_expr(
        Expr::Path(baml_base::Path::bare(tagged_name.clone())),
        prompt_start,
    );
    let parts = ctx.alloc_expr(
        Expr::MemberAccess {
            base: parts_base,
            member: Name::new("parts"),
        },
        prompt_start,
    );
    let values_base = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(tagged_name)), prompt_start);
    let values = ctx.alloc_expr(
        Expr::MemberAccess {
            base: values_base,
            member: Name::new("values"),
        },
        prompt_start,
    );
    let assemble_callee = ctx.alloc_expr(
        Expr::Path(baml_base::compiler_path!(ai.internal.assemble_llm_prompt)),
        prompt_start,
    );
    let prompt_ast = ctx.alloc_expr(
        Expr::Call {
            callee: assemble_callee,
            type_args: vec![],
            args: vec![CallArg::positional(parts), CallArg::positional(values)],
        },
        prompt_start,
    );
    let block_body = ctx.alloc_expr(
        Expr::Block {
            stmts: vec![let_ctx, let_tagged],
            tail_expr: Some(prompt_ast),
        },
        prompt_lambda_span,
    );
    let err_name = Name::new(" __prompt_render_err");
    let err_binding = ctx.alloc_pattern(
        Pattern::Bind {
            name: err_name.clone(),
            subpat: None,
        },
        prompt_start,
    );
    let wildcard = ctx.alloc_pattern(Pattern::Wildcard, prompt_start);
    let message = ctx.alloc_expr(
        Expr::Literal(Literal::String(
            "prompt template rendering threw".to_string(),
        )),
        prompt_start,
    );
    let cause = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(err_name)), prompt_start);
    let render_error = ctx.alloc_expr(
        Expr::Object {
            type_name: baml_base::compiler_path!(ai.errors.PromptRenderError),
            type_args: vec![],
            fields: vec![
                ObjectExprField::explicit(Name::new("message"), message),
                ObjectExprField::explicit(Name::new("cause"), cause),
            ],
            spreads: vec![],
        },
        prompt_start,
    );
    let throw_wrapped = ctx.alloc_expr(
        Expr::Throw {
            value: render_error,
        },
        prompt_start,
    );
    let wrap_arm = ctx.alloc_catch_arm(
        CatchArm {
            pattern: wildcard,
            body: throw_wrapped,
        },
        prompt_start,
    );
    let lambda_body = ctx.alloc_expr(
        Expr::Catch {
            base: block_body,
            clause: CatchClause {
                kind: CatchClauseKind::CatchAll,
                binding: err_binding,
                stack_trace_binding: None,
                arms: vec![wrap_arm],
            },
        },
        prompt_lambda_span,
    );
    let of_param = Param {
        name: of_param_name,
        type_expr: Some(TypeExprKind::named(baml_base::compiler_path!(ai.OutputFormat)).at(span)),
        default: None,
        span,
        name_span: span,
    };
    let prompt_lambda = ctx.alloc_expr(
        Expr::Lambda(Box::new(LambdaDef {
            kind: LambdaKind::Anonymous,
            params: vec![of_param],
            defaults: FunctionDefaults::empty(),
            return_type: None,
            throws: None,
            body: Some(lambda_body),
            span: prompt_lambda_span,
        })),
        prompt_lambda_span,
    );
    let mut wrap_bare_ref = |ctx: &mut LoweringContext, id: ExprId| {
        let tool_callee =
            ctx.alloc_expr(Expr::Path(baml_base::compiler_path!(ai.tools.tool)), span);
        ctx.alloc_expr(
            Expr::Call {
                callee: tool_callee,
                type_args: vec![],
                args: vec![CallArg::positional(id)],
            },
            span,
        )
    };
    let tool_list = source
        .tools(&mut ctx, span, &mut wrap_bare_ref)
        .unwrap_or_else(|| ctx.alloc_expr(Expr::Array { elements: vec![] }, span));
    let toolbox_callee = ctx.alloc_expr(
        Expr::Path(baml_base::compiler_path!(ai.tools.Toolbox.new)),
        span,
    );
    let toolbox = ctx.alloc_expr(
        Expr::Call {
            callee: toolbox_callee,
            type_args: vec![],
            args: vec![CallArg::positional(tool_list)],
        },
        span,
    );

    let default_client = match client {
        LlmClient::Provider { constructor, model } => {
            let model_lit = ctx.alloc_expr(Expr::Literal(Literal::String(model.clone())), span);
            let ctor_callee = ctx.alloc_expr(Expr::Path((*constructor).clone()), span);
            ctx.alloc_expr(
                Expr::Call {
                    callee: ctor_callee,
                    type_args: vec![],
                    args: vec![CallArg::named("model", model_lit)],
                },
                span,
            )
        }
        LlmClient::Expr => {
            let inner = source.client_expr(&mut ctx, span);
            let resolve_callee = ctx.alloc_expr(
                Expr::Path(baml_base::compiler_path!(ai.clients.resolve)),
                span,
            );
            let args = ctx.complete_client_resolve_call(
                resolve_callee,
                vec![CallArg::positional(inner)],
                span,
            );
            ctx.alloc_expr(
                Expr::Call {
                    callee: resolve_callee,
                    type_args: vec![],
                    args,
                },
                span,
            )
        }
    };

    let type_args = out_type.map(|t| vec![t]).unwrap_or_default();
    let spec_obj = ctx.alloc_expr(
        Expr::Object {
            type_name: baml_base::compiler_path!(ai.FunctionSpec),
            type_args,
            fields: vec![
                ObjectExprField::explicit(Name::new("spec_name"), name_lit),
                ObjectExprField::explicit(Name::new("target_function"), target),
                ObjectExprField::explicit(Name::new("args"), args_map),
                ObjectExprField::explicit(Name::new("prompt_template"), prompt_lambda),
                ObjectExprField::explicit(Name::new("toolbox"), toolbox),
                ObjectExprField::explicit(Name::new("default_client"), default_client),
            ],
            spreads: vec![],
        },
        span,
    );

    let (body, source_map, diagnostics, env_var_refs) = ctx.finish(Some(spec_obj));
    (body, source_map, segments, diagnostics, env_var_refs)
}

fn synthesize_shorthand_prefixes(ctx: &mut LoweringContext, span: TextRange) -> ExprId {
    let elements = crate::lower_cst::SHORTHAND_PROVIDERS
        .iter()
        .map(|(prefix, _)| {
            ctx.alloc_expr(Expr::Literal(Literal::String((*prefix).to_string())), span)
        })
        .map(ArrayExprElement::Item)
        .collect();
    ctx.alloc_expr(Expr::Array { elements }, span)
}

fn synthesize_shorthand_providers(ctx: &mut LoweringContext, span: TextRange) -> ExprId {
    let prefix_name = Name::new("prefix");
    let model_name = Name::new("model");
    let string_ty = || (TypeExprKind::String).at(span);
    let param = |name: &Name| Param {
        name: name.clone(),
        type_expr: Some(string_ty()),
        default: None,
        span,
        name_span: span,
    };

    let scrutinee = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(prefix_name.clone())), span);
    let mut arms = Vec::with_capacity(crate::lower_cst::SHORTHAND_PROVIDERS.len() + 1);
    for (prefix, constructor) in crate::lower_cst::SHORTHAND_PROVIDERS {
        let pattern = ctx.alloc_pattern(
            Pattern::Type(
                (TypeExprKind::Literal {
                    value: baml_base::Literal::String((*prefix).to_string()),
                })
                .at(span),
            ),
            span,
        );
        let ctor_callee = ctx.alloc_expr(Expr::Path(constructor.clone()), span);
        let model = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(model_name.clone())), span);
        let body = ctx.alloc_expr(
            Expr::Call {
                callee: ctor_callee,
                type_args: vec![],
                args: vec![CallArg::named("model", model)],
            },
            span,
        );
        arms.push(ctx.alloc_match_arm(
            MatchArm {
                pattern,
                guard: None,
                body,
            },
            span,
        ));
    }
    let wildcard = ctx.alloc_pattern(Pattern::Wildcard, span);
    let null = ctx.alloc_expr(Expr::Null, span);
    arms.push(ctx.alloc_match_arm(
        MatchArm {
            pattern: wildcard,
            guard: None,
            body: null,
        },
        span,
    ));
    let body = ctx.alloc_expr(
        Expr::Match {
            scrutinee,
            scrutinee_type: None,
            arms,
        },
        span,
    );

    let client_ty = TypeExprKind::named(baml_base::compiler_path!(ai.Client)).at(span);
    let return_type = (TypeExprKind::Optional {
        inner: Box::new(client_ty),
    })
    .at(span);
    let lambda_span = TextRange::empty(span.end());
    ctx.alloc_expr(
        Expr::Lambda(Box::new(LambdaDef {
            kind: LambdaKind::Anonymous,
            params: vec![param(&prefix_name), param(&model_name)],
            defaults: FunctionDefaults::empty(),
            return_type: Some(return_type),
            throws: None,
            body: Some(body),
            span: lambda_span,
        })),
        lambda_span,
    )
}

pub(crate) fn synthesize_spec_render_prompt_body(
    function_name: &str,
    params: &[Param],
    generic_param_names: &[Name],
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
    span: TextRange,
) -> (ExprBody, AstSourceMap) {
    let mut ctx = LoweringContext::new();
    let (spec_callee, binds_receiver) =
        companion_callee(&mut ctx, function_name, params, owner_class_name, span);
    let spec_args = companion_param_call_args(
        &mut ctx,
        if binds_receiver { &params[1..] } else { params },
        span,
    );
    let spec_call = ctx.alloc_expr(
        Expr::Call {
            callee: spec_callee,
            type_args: companion_type_args(
                generic_param_names,
                owner_generic_param_names,
                owner_class_name.is_some() && !binds_receiver,
                span,
            ),
            args: spec_args,
        },
        span,
    );
    let prompt_callee = ctx.alloc_expr(
        Expr::MemberAccess {
            base: spec_call,
            member: Name::new("prompt"),
        },
        span,
    );
    let render_call = ctx.alloc_expr(
        Expr::Call {
            callee: prompt_callee,
            type_args: vec![],
            args: vec![],
        },
        span,
    );

    let (body, source_map, _diags, _env_refs) = ctx.finish(Some(render_call));
    (body, source_map)
}

pub(crate) fn synthesize_spec_build_request_body(
    function_name: &str,
    params: &[Param],
    generic_param_names: &[Name],
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
    span: TextRange,
) -> (ExprBody, AstSourceMap) {
    use crate::ast::CallArg;

    let mut ctx = LoweringContext::new();
    let (spec_callee, binds_receiver) =
        companion_callee(&mut ctx, function_name, params, owner_class_name, span);
    let spec_args = companion_param_call_args(
        &mut ctx,
        if binds_receiver { &params[1..] } else { params },
        span,
    );
    let spec_call = ctx.alloc_expr(
        Expr::Call {
            callee: spec_callee,
            type_args: companion_type_args(
                generic_param_names,
                owner_generic_param_names,
                owner_class_name.is_some() && !binds_receiver,
                span,
            ),
            args: spec_args,
        },
        span,
    );
    let build_callee = ctx.alloc_expr(
        Expr::MemberAccess {
            base: spec_call,
            member: Name::new("build_request"),
        },
        span,
    );
    let client_ref = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(Name::new("client"))), span);
    let call = ctx.alloc_expr(
        Expr::Call {
            callee: build_callee,
            type_args: vec![],
            args: vec![CallArg::named("client", client_ref)],
        },
        span,
    );
    let (body, source_map, _diags, _env_refs) = ctx.finish(Some(call));
    (body, source_map)
}

pub(crate) fn synthesize_spec_parse_body(
    out_type: Option<crate::ast::TypeExpr>,
    span: TextRange,
) -> (ExprBody, AstSourceMap) {
    use crate::ast::CallArg;

    let mut ctx = LoweringContext::new();
    let json_ref = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(Name::new("json"))), span);
    let callee = ctx.alloc_expr(Expr::Path(baml_base::compiler_path!(baml.sap.parse)), span);
    let call = ctx.alloc_expr(
        Expr::Call {
            callee,
            type_args: out_type.map(|t| vec![t]).unwrap_or_default(),
            args: vec![CallArg::positional(json_ref)],
        },
        span,
    );
    let (body, source_map, _diags, _env_refs) = ctx.finish(Some(call));
    (body, source_map)
}

pub(crate) fn synthesize_spec_agent_run_body(
    function_name: &str,
    params: &[Param],
    generic_param_names: &[Name],
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
    span: TextRange,
) -> (ExprBody, AstSourceMap) {
    let mut ctx = LoweringContext::new();
    let (spec_callee, binds_receiver) =
        companion_callee(&mut ctx, function_name, params, owner_class_name, span);
    let spec_args = companion_param_call_args(
        &mut ctx,
        if binds_receiver { &params[1..] } else { params },
        span,
    );
    let spec_call = ctx.alloc_expr(
        Expr::Call {
            callee: spec_callee,
            type_args: companion_type_args(
                generic_param_names,
                owner_generic_param_names,
                owner_class_name.is_some() && !binds_receiver,
                span,
            ),
            args: spec_args,
        },
        span,
    );

    let agent_path = ctx.alloc_expr(Expr::Path(baml_base::compiler_path!(ai.Agent)), span);
    let new_callee = ctx.alloc_expr(
        Expr::MemberAccess {
            base: agent_path,
            member: Name::new("new"),
        },
        span,
    );
    let client_ref = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(Name::new("client"))), span);
    let on_event_ref = ctx.alloc_expr(
        Expr::Path(baml_base::Path::bare(Name::new("on_event"))),
        span,
    );
    let new_call = ctx.alloc_expr(
        Expr::Call {
            callee: new_callee,
            type_args: vec![],
            args: vec![
                CallArg::named("client", client_ref),
                CallArg::named("on_event", on_event_ref),
            ],
        },
        span,
    );

    let run_callee = ctx.alloc_expr(
        Expr::MemberAccess {
            base: new_call,
            member: Name::new("run"),
        },
        span,
    );
    let trace_callee = ctx.alloc_expr(
        Expr::Path(baml_base::compiler_path!(trace._passthrough)),
        span,
    );
    let trace = ctx.alloc_expr(
        Expr::Call {
            callee: trace_callee,
            type_args: vec![],
            args: vec![],
        },
        span,
    );
    let run_call = ctx.alloc_expr(
        Expr::Call {
            callee: run_callee,
            type_args: vec![],
            args: vec![
                CallArg::positional(spec_call),
                CallArg::named("$trace", trace),
            ],
        },
        span,
    );
    let value = ctx.alloc_expr(
        Expr::MemberAccess {
            base: run_call,
            member: Name::new("value"),
        },
        span,
    );

    let (body, source_map, _diags, _env_refs) = ctx.finish(Some(value));
    (body, source_map)
}

pub(crate) fn synthesize_spec_stream_body(
    function_name: &str,
    params: &[Param],
    generic_param_names: &[Name],
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
    type_args: Vec<crate::ast::TypeExpr>,
    span: TextRange,
) -> (ExprBody, AstSourceMap) {
    let mut ctx = LoweringContext::new();
    let (spec_callee, binds_receiver) =
        companion_callee(&mut ctx, function_name, params, owner_class_name, span);
    let spec_args = companion_param_call_args(
        &mut ctx,
        if binds_receiver { &params[1..] } else { params },
        span,
    );
    let spec_call = ctx.alloc_expr(
        Expr::Call {
            callee: spec_callee,
            type_args: companion_type_args(
                generic_param_names,
                owner_generic_param_names,
                owner_class_name.is_some() && !binds_receiver,
                span,
            ),
            args: spec_args,
        },
        span,
    );

    let stream_spec_callee = ctx.alloc_expr(
        Expr::Path(baml_base::compiler_path!(ai.stream.from_spec)),
        span,
    );
    let client_ref = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(Name::new("client"))), span);
    let on_event_ref = ctx.alloc_expr(
        Expr::Path(baml_base::Path::bare(Name::new("on_event"))),
        span,
    );
    let trace_callee = ctx.alloc_expr(
        Expr::Path(baml_base::compiler_path!(trace._passthrough)),
        span,
    );
    let trace = ctx.alloc_expr(
        Expr::Call {
            callee: trace_callee,
            type_args: vec![],
            args: vec![],
        },
        span,
    );
    let call = ctx.alloc_expr(
        Expr::Call {
            callee: stream_spec_callee,
            type_args,
            args: vec![
                CallArg::positional(spec_call),
                CallArg::named("client", client_ref),
                CallArg::named("on_event", on_event_ref),
                CallArg::named("$trace", trace),
            ],
        },
        span,
    );

    let (body, source_map, _diags, _env_refs) = ctx.finish(Some(call));
    (body, source_map)
}

fn companion_type_args(
    function_names: &[Name],
    owner_names: &[Name],
    include_owner: bool,
    span: TextRange,
) -> Vec<TypeExpr> {
    owner_names
        .iter()
        .filter(|_| include_owner)
        .chain(function_names)
        .map(|name| TypeExprKind::named(baml_base::Path::bare(name.clone())).at(span))
        .collect()
}

fn companion_callee(
    ctx: &mut LoweringContext,
    function_name: &str,
    params: &[Param],
    owner_class_name: Option<&Name>,
    span: TextRange,
) -> (ExprId, bool) {
    let companion_name = Name::new(format!("{function_name}@spec"));
    let binds_receiver = owner_class_name.is_some()
        && params
            .first()
            .is_some_and(|param| param.name.as_str() == "self");
    let callee = if binds_receiver {
        let receiver = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(Name::new("self"))), span);
        ctx.alloc_expr(
            Expr::MemberAccess {
                base: receiver,
                member: companion_name,
            },
            span,
        )
    } else if let Some(owner) = owner_class_name {
        ctx.alloc_expr(
            Expr::Path(baml_base::Path::compiler_item(vec![
                owner.clone(),
                companion_name,
            ])),
            span,
        )
    } else {
        ctx.alloc_expr(Expr::Path(baml_base::Path::bare(companion_name)), span)
    };
    (callee, binds_receiver)
}

fn companion_param_call_args(
    ctx: &mut LoweringContext,
    params: &[Param],
    span: TextRange,
) -> Vec<CallArg> {
    params
        .iter()
        .map(|param| {
            let value = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(param.name.clone())), span);
            if param.default.is_some() {
                CallArg::named(param.name.clone(), value)
            } else {
                CallArg::positional(value)
            }
        })
        .collect()
}

pub(crate) struct LoweringContext {
    pub(crate) exprs: Arena<Expr>,
    pub(crate) stmts: Arena<Stmt>,
    pub(crate) patterns: Arena<Pattern>,
    pub(crate) match_arms: Arena<MatchArm>,
    pub(crate) catch_arms: Arena<CatchArm>,
    pub(crate) type_annotations: Arena<TypeExpr>,
    pub(crate) source_map: AstSourceMap,
    pub(crate) testset_collector_var: Option<Name>,
    pub(crate) diags: Vec<LoweringDiagnostic>,
    pub(crate) env_var_refs: Vec<EnvVarRef>,
    pub(crate) needs_chain_wrap: std::collections::HashSet<ExprId>,
    pub(crate) synthesizing: bool,
    pub(crate) file_scope_introducer: Option<TextRange>,
    pub(crate) tag_values: Vec<ExprId>,
}

enum InterpPart {
    Value(ExprId),
    Stmts(Vec<StmtId>),
}

impl LoweringContext {
    pub(crate) fn new() -> Self {
        Self {
            exprs: Arena::new(),
            stmts: Arena::new(),
            patterns: Arena::new(),
            match_arms: Arena::new(),
            catch_arms: Arena::new(),
            type_annotations: Arena::new(),
            source_map: AstSourceMap::new(),
            testset_collector_var: None,
            diags: Vec::new(),
            env_var_refs: Vec::new(),
            needs_chain_wrap: std::collections::HashSet::new(),
            synthesizing: false,
            file_scope_introducer: None,
            tag_values: Vec::new(),
        }
    }

    pub(crate) fn warn_const_introducer(&mut self, span: TextRange) {
        self.diags
            .push(LoweringDiagnostic::ConstBindingIntroducer { span });
    }

    pub(crate) fn alloc_expr(&mut self, expr: Expr, range: TextRange) -> ExprId {
        let lambda_parameter_spans = match &expr {
            Expr::Lambda(lambda) => Some(
                lambda
                    .params
                    .iter()
                    .map(|param| param.name_span)
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        };
        let id = self.exprs.alloc(expr);
        self.source_map.expr_spans.alloc(range);
        if let Some(spans) = lambda_parameter_spans {
            self.source_map.lambda_parameter_spans.insert(id, spans);
        }
        if self.synthesizing {
            self.source_map.synthetic_exprs.insert(id);
        }
        id
    }

    pub(crate) fn alloc_stmt(&mut self, stmt: Stmt, range: TextRange) -> StmtId {
        let id = self.stmts.alloc(stmt);
        self.source_map.stmt_spans.alloc(range);
        if self.synthesizing {
            self.source_map.synthetic_stmts.insert(id);
        }
        id
    }

    pub(crate) fn alloc_pattern(&mut self, pattern: Pattern, range: TextRange) -> PatId {
        let id = self.patterns.alloc(pattern);
        self.source_map.pattern_spans.alloc(range);
        if self.synthesizing {
            self.source_map.synthetic_patterns.insert(id);
        }
        id
    }

    pub(crate) fn alloc_match_arm(&mut self, arm: MatchArm, range: TextRange) -> MatchArmId {
        let id = self.match_arms.alloc(arm);
        self.source_map.match_arm_spans.alloc(range);
        id
    }

    pub(crate) fn alloc_catch_arm(&mut self, arm: CatchArm, range: TextRange) -> CatchArmId {
        let id = self.catch_arms.alloc(arm);
        self.source_map.catch_arm_spans.alloc(range);
        id
    }

    pub(crate) fn alloc_type_annot(&mut self, ty: TypeExpr, range: TextRange) -> TypeAnnotId {
        let id = self.type_annotations.alloc(ty);
        self.source_map.type_annotation_spans.alloc(range);
        id
    }

    pub(crate) fn finish(
        self,
        root_expr: Option<ExprId>,
    ) -> (
        ExprBody,
        AstSourceMap,
        Vec<LoweringDiagnostic>,
        Vec<EnvVarRef>,
    ) {
        let body = ExprBody {
            exprs: self.exprs,
            stmts: self.stmts,
            patterns: self.patterns,
            match_arms: self.match_arms,
            catch_arms: self.catch_arms,
            type_annotations: self.type_annotations,
            tag_values: self.tag_values,
            root_expr,
        };
        (body, self.source_map, self.diags, self.env_var_refs)
    }

    pub(crate) fn is_assignable_place(&self, expr: ExprId) -> bool {
        match &self.exprs[expr] {
            Expr::Path(_)
            | Expr::MemberAccess { .. }
            | Expr::Index { .. }
            | Expr::OptionalMemberAccess { .. }
            | Expr::OptionalIndex { .. }
            | Expr::Missing => true,
            Expr::OptionalChain { expr } => self.is_assignable_place(*expr),
            _ => false,
        }
    }

    pub(crate) fn complete_client_resolve_call(
        &mut self,
        callee: ExprId,
        mut args: Vec<CallArg>,
        span: TextRange,
    ) -> Vec<CallArg> {
        let is_resolve = matches!(
            &self.exprs[callee],
            Expr::Path(segments)
                if segments.len() == 3
                    && segments[0].as_str() == "ai"
                    && segments[1].as_str() == "clients"
                    && segments[2].as_str() == "resolve"
        );
        if is_resolve && args.len() == 1 {
            let providers = synthesize_shorthand_providers(self, span);
            args.push(CallArg::positional(providers));
            let prefixes = synthesize_shorthand_prefixes(self, span);
            args.push(CallArg::positional(prefixes));
        }
        args
    }

    pub(crate) fn finalize_call_args(
        lowered_args: Vec<(CallArg, Option<TextRange>)>,
    ) -> (Vec<CallArg>, Vec<(ExprId, TextRange)>) {
        let mut args = Vec::with_capacity(lowered_args.len());
        let mut label_spans = Vec::with_capacity(lowered_args.len());

        for (arg, label_span) in lowered_args {
            if let Some(label_span) = label_span {
                label_spans.push((arg.expr, label_span));
            }
            args.push(arg);
        }

        (args, label_spans)
    }

    pub(crate) fn record_call_arg_label_spans(
        &mut self,
        call_id: ExprId,
        label_spans: Vec<(ExprId, TextRange)>,
    ) {
        for (arg_expr, label_span) in label_spans {
            self.source_map
                .call_arg_label_spans
                .insert((call_id, arg_expr), label_span);
        }
    }

    pub(crate) fn elaborate_default_segments(
        &mut self,
        segments: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        if segments.is_empty() {
            return self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        }
        let mut parts: Vec<InterpPart> = Vec::with_capacity(segments.len());
        let mut any_stmts = false;
        for seg in segments {
            let part = match seg {
                TemplateSegment::Text(s) => InterpPart::Value(
                    self.alloc_expr(Expr::Literal(Literal::String(s.clone())), span),
                ),
                TemplateSegment::Interp(e) => {
                    InterpPart::Value(self.elaborate_default_interp(*e, span))
                }
                TemplateSegment::Effect { stmts, .. } => InterpPart::Stmts(stmts.clone()),
                TemplateSegment::For {
                    binding,
                    collection,
                    body,
                } => {
                    InterpPart::Value(self.elaborate_default_for(*binding, *collection, body, span))
                }
                TemplateSegment::CStyleFor {
                    init,
                    cond,
                    step,
                    body,
                } => InterpPart::Value(
                    self.elaborate_default_cstyle_for(*init, *cond, *step, body, span),
                ),
                TemplateSegment::If {
                    branches,
                    else_body,
                } => InterpPart::Value(self.elaborate_default_if(
                    branches,
                    else_body.as_deref(),
                    span,
                )),
            };
            if matches!(part, InterpPart::Stmts(_)) {
                any_stmts = true;
            }
            parts.push(part);
        }

        if !any_stmts {
            let mut iter = parts.into_iter().map(|p| match p {
                InterpPart::Value(v) => v,
                InterpPart::Stmts(_) => unreachable!("no Stmts parts when !any_stmts"),
            });
            let first = iter.next().expect("non-empty by guard above");
            return iter.fold(first, |acc, next| {
                self.alloc_expr(
                    Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: acc,
                        rhs: next,
                    },
                    span,
                )
            });
        }

        let after_span = TextRange::empty(span.end());
        let acc_name = Name::new(" __m3_concat");
        let acc_pat = self.alloc_pattern(
            Pattern::Bind {
                name: acc_name.clone(),
                subpat: None,
            },
            span,
        );
        let empty_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        let acc_let = self.alloc_stmt(
            Stmt::Let {
                pattern: acc_pat,
                initializer: Some(empty_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        );
        let mut block_stmts: Vec<StmtId> = vec![acc_let];
        for part in parts {
            match part {
                InterpPart::Value(value) => {
                    let acc_lhs = self.alloc_expr(
                        Expr::Path(baml_base::Path::bare(acc_name.clone())),
                        after_span,
                    );
                    let acc_rhs = self.alloc_expr(
                        Expr::Path(baml_base::Path::bare(acc_name.clone())),
                        after_span,
                    );
                    let concat = self.alloc_expr(
                        Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: acc_rhs,
                            rhs: value,
                        },
                        after_span,
                    );
                    let assign = self.alloc_stmt(
                        Stmt::Assign {
                            target: acc_lhs,
                            value: concat,
                        },
                        after_span,
                    );
                    block_stmts.push(assign);
                }
                InterpPart::Stmts(stmts) => block_stmts.extend(stmts),
            }
        }
        let acc_tail = self.alloc_expr(Expr::Path(baml_base::Path::bare(acc_name)), after_span);
        self.alloc_expr(
            Expr::Block {
                stmts: block_stmts,
                tail_expr: Some(acc_tail),
            },
            span,
        )
    }

    fn elaborate_default_interp(&mut self, inner: ExprId, span: TextRange) -> ExprId {
        let callee = self.alloc_expr(
            Expr::Path(baml_base::compiler_path!(baml.String.from)),
            span,
        );
        self.alloc_expr(
            Expr::Call {
                callee,
                type_args: Vec::new(),
                args: vec![CallArg::positional(inner)],
            },
            span,
        )
    }

    fn unit_interp(&self, inner: ExprId) -> Option<(&[StmtId], Option<ExprId>)> {
        match &self.exprs[inner] {
            Expr::Block { stmts, tail_expr } if tail_expr.is_none_or(|t| self.is_unit_tail(t)) => {
                Some((stmts, *tail_expr))
            }
            _ => None,
        }
    }

    pub(crate) fn unit_interp_stmts(
        &mut self,
        inner: ExprId,
        span: TextRange,
    ) -> Option<Vec<StmtId>> {
        let (stmts, tail) = self.unit_interp(inner)?;
        let mut stmts = stmts.to_vec();
        if let Some(t) = tail {
            let prev_synth = std::mem::replace(&mut self.synthesizing, true);
            stmts.push(self.unit_let(t, span));
            self.synthesizing = prev_synth;
        }
        Some(stmts)
    }

    fn unit_let(&mut self, value: ExprId, span: TextRange) -> StmtId {
        let null = self.alloc_pattern(Pattern::Type(TypeExprKind::Null.at(span)), span);
        let pattern = self.alloc_pattern(
            Pattern::Bind {
                name: Name::new(" __unit"),
                subpat: Some(null),
            },
            span,
        );
        self.alloc_stmt(
            Stmt::Let {
                pattern,
                initializer: Some(value),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        )
    }

    fn is_unit_tail(&self, expr: ExprId) -> bool {
        match &self.exprs[expr] {
            Expr::If { else_branch, .. } | Expr::IfLet { else_branch, .. } => else_branch
                .is_none_or(|else_branch| {
                    matches!(
                        self.exprs[else_branch],
                        Expr::If { .. } | Expr::IfLet { .. }
                    ) && self.is_unit_tail(else_branch)
                }),
            Expr::Block { tail_expr, .. } => {
                tail_expr.map(|t| self.is_unit_tail(t)).unwrap_or(true)
            }
            _ => false,
        }
    }

    fn elaborate_default_for(
        &mut self,
        binding: PatId,
        collection: ExprId,
        body: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        let body_string = self.elaborate_default_segments(body, span);

        let after_span = TextRange::empty(span.end());
        let acc_name = Name::new(" __m3_for");
        let acc_pat = self.alloc_pattern(
            Pattern::Bind {
                name: acc_name.clone(),
                subpat: None,
            },
            span,
        );
        let empty_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        let let_stmt = self.alloc_stmt(
            Stmt::Let {
                pattern: acc_pat,
                initializer: Some(empty_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        );

        let acc_path_lhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let acc_path_rhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let concat = self.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: acc_path_rhs,
                rhs: body_string,
            },
            after_span,
        );
        let assign_stmt = self.alloc_stmt(
            Stmt::Assign {
                target: acc_path_lhs,
                value: concat,
            },
            after_span,
        );
        let loop_body = self.alloc_expr(
            Expr::Block {
                stmts: vec![assign_stmt],
                tail_expr: None,
            },
            after_span,
        );
        let for_stmt = self.alloc_stmt(
            Stmt::For {
                binding,
                collection,
                body: loop_body,
            },
            after_span,
        );
        let acc_tail = self.alloc_expr(Expr::Path(baml_base::Path::bare(acc_name)), after_span);
        self.alloc_expr(
            Expr::Block {
                stmts: vec![let_stmt, for_stmt],
                tail_expr: Some(acc_tail),
            },
            span,
        )
    }

    fn elaborate_default_cstyle_for(
        &mut self,
        init: StmtId,
        cond: ExprId,
        step: Option<StmtId>,
        body: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        let body_string = self.elaborate_default_segments(body, span);

        let after_span = TextRange::empty(span.end());
        let acc_name = Name::new(" __m3_for");
        let acc_pat = self.alloc_pattern(
            Pattern::Bind {
                name: acc_name.clone(),
                subpat: None,
            },
            span,
        );
        let empty_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        let acc_let = self.alloc_stmt(
            Stmt::Let {
                pattern: acc_pat,
                initializer: Some(empty_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        );

        let acc_path_lhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let acc_path_rhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let concat = self.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: acc_path_rhs,
                rhs: body_string,
            },
            after_span,
        );
        let assign_stmt = self.alloc_stmt(
            Stmt::Assign {
                target: acc_path_lhs,
                value: concat,
            },
            after_span,
        );
        let loop_body = self.alloc_expr(
            Expr::Block {
                stmts: vec![assign_stmt],
                tail_expr: None,
            },
            after_span,
        );
        let while_stmt = self.alloc_stmt(
            Stmt::While {
                condition: cond,
                body: loop_body,
                after: step,
                origin: LoopOrigin::For { init },
            },
            after_span,
        );
        let acc_tail = self.alloc_expr(Expr::Path(baml_base::Path::bare(acc_name)), after_span);
        self.alloc_expr(
            Expr::Block {
                stmts: vec![acc_let, init, while_stmt],
                tail_expr: Some(acc_tail),
            },
            span,
        )
    }

    fn elaborate_default_if(
        &mut self,
        branches: &[TemplateIfBranch],
        else_body: Option<&[TemplateSegment]>,
        span: TextRange,
    ) -> ExprId {
        let mut current_else = match else_body {
            Some(b) => self.elaborate_default_segments(b, span),
            None => self.alloc_expr(Expr::Literal(Literal::String(String::new())), span),
        };
        for branch in branches.iter().rev() {
            let then_branch = self.elaborate_default_segments(&branch.body, span);
            current_else = self.alloc_expr(
                Expr::If {
                    condition: branch.condition,
                    then_branch,
                    else_branch: Some(current_else),
                },
                span,
            );
        }
        current_else
    }

    pub(crate) fn elaborate_tagged_body(
        &mut self,
        segments: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        let parts = Name::new(" __tt_parts");
        let values = Name::new(" __tt_values");
        let cur = Name::new(" __tt_cur");

        let mut stmts: Vec<StmtId> = Vec::new();
        stmts.push(self.tt_let_typed_empty_list(&parts, TypeExprKind::String.at(span), span));
        stmts.push(self.tt_let_typed_empty_list(&values, TypeExprKind::Unknown.at(span), span));
        let at = TextRange::empty(span.start());
        let cur_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), at);
        let cur_pat = self.alloc_pattern(
            Pattern::Bind {
                name: cur.clone(),
                subpat: None,
            },
            at,
        );
        stmts.push(self.alloc_stmt(
            Stmt::Let {
                pattern: cur_pat,
                initializer: Some(cur_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            at,
        ));

        self.elaborate_tagged_walk(segments, &parts, &values, &cur, &mut stmts, span);

        let cur_ref = self.tt_path(&cur, span);
        stmts.push(self.tt_push_stmt(&parts, cur_ref, span));

        let parts_ref = self.tt_path(&parts, span);
        let values_ref = self.tt_path(&values, span);
        let tail = self.alloc_expr(
            Expr::Object {
                type_name: baml_base::compiler_path!(baml.TaggedString),
                type_args: Vec::new(),
                fields: vec![
                    ObjectExprField::explicit(Name::new("parts"), parts_ref),
                    ObjectExprField::explicit(Name::new("values"), values_ref),
                ],
                spreads: Vec::new(),
            },
            span,
        );

        self.alloc_expr(
            Expr::Block {
                stmts,
                tail_expr: Some(tail),
            },
            span,
        )
    }

    fn elaborate_tagged_walk(
        &mut self,
        segments: &[TemplateSegment],
        parts: &Name,
        values: &Name,
        cur: &Name,
        stmts: &mut Vec<StmtId>,
        span: TextRange,
    ) {
        for seg in segments {
            match seg {
                TemplateSegment::Text(s) => {
                    let lhs = self.tt_path(cur, span);
                    let rhs = self.alloc_expr(Expr::Literal(Literal::String(s.clone())), span);
                    let concat = self.alloc_expr(
                        Expr::Binary {
                            op: BinaryOp::Add,
                            lhs,
                            rhs,
                        },
                        span,
                    );
                    stmts.push(self.tt_assign(cur, concat, span));
                }
                TemplateSegment::Interp(e) => {
                    let cur_ref = self.tt_path(cur, span);
                    stmts.push(self.tt_push_stmt(parts, cur_ref, span));
                    let empty =
                        self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
                    stmts.push(self.tt_assign(cur, empty, span));
                    stmts.push(self.tt_push_stmt(values, *e, span));
                    self.tag_values.push(*e);
                }
                TemplateSegment::Effect { stmts: effect, .. } => {
                    stmts.extend(effect.iter().copied());
                }
                TemplateSegment::For {
                    binding,
                    collection,
                    body,
                } => {
                    let mut inner: Vec<StmtId> = Vec::new();
                    self.elaborate_tagged_walk(body, parts, values, cur, &mut inner, span);
                    let loop_body = self.alloc_expr(
                        Expr::Block {
                            stmts: inner,
                            tail_expr: None,
                        },
                        span,
                    );
                    stmts.push(self.alloc_stmt(
                        Stmt::For {
                            binding: *binding,
                            collection: *collection,
                            body: loop_body,
                        },
                        span,
                    ));
                }
                TemplateSegment::CStyleFor {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    let mut inner: Vec<StmtId> = Vec::new();
                    self.elaborate_tagged_walk(body, parts, values, cur, &mut inner, span);
                    let loop_body = self.alloc_expr(
                        Expr::Block {
                            stmts: inner,
                            tail_expr: None,
                        },
                        span,
                    );
                    let while_stmt = self.alloc_stmt(
                        Stmt::While {
                            condition: *cond,
                            body: loop_body,
                            after: *step,
                            origin: LoopOrigin::For { init: *init },
                        },
                        span,
                    );
                    let block = self.alloc_expr(
                        Expr::Block {
                            stmts: vec![*init, while_stmt],
                            tail_expr: None,
                        },
                        span,
                    );
                    stmts.push(self.alloc_stmt(Stmt::Expr(block), span));
                }
                TemplateSegment::If {
                    branches,
                    else_body,
                } => {
                    let mut current_else: Option<ExprId> = else_body.as_deref().map(|eb| {
                        let mut s: Vec<StmtId> = Vec::new();
                        self.elaborate_tagged_walk(eb, parts, values, cur, &mut s, span);
                        self.alloc_expr(
                            Expr::Block {
                                stmts: s,
                                tail_expr: None,
                            },
                            span,
                        )
                    });
                    for branch in branches.iter().rev() {
                        let mut s: Vec<StmtId> = Vec::new();
                        self.elaborate_tagged_walk(&branch.body, parts, values, cur, &mut s, span);
                        let then_branch = self.alloc_expr(
                            Expr::Block {
                                stmts: s,
                                tail_expr: None,
                            },
                            span,
                        );
                        let if_expr = self.alloc_expr(
                            Expr::If {
                                condition: branch.condition,
                                then_branch,
                                else_branch: current_else,
                            },
                            span,
                        );
                        current_else = Some(if_expr);
                    }
                    if let Some(if_expr) = current_else {
                        stmts.push(self.alloc_stmt(Stmt::Expr(if_expr), span));
                    }
                }
            }
        }
    }

    fn tt_let_typed_empty_list(&mut self, name: &Name, elem: TypeExpr, span: TextRange) -> StmtId {
        let at = TextRange::empty(span.start());
        let list_ty = TypeExprKind::List {
            inner: Box::new(elem),
        }
        .at(span);
        let type_pat = self.alloc_pattern(Pattern::Type(list_ty), at);
        let pat = self.alloc_pattern(
            Pattern::Bind {
                name: name.clone(),
                subpat: Some(type_pat),
            },
            at,
        );
        let empty = self.alloc_expr(
            Expr::Array {
                elements: Vec::new(),
            },
            at,
        );
        self.alloc_stmt(
            Stmt::Let {
                pattern: pat,
                initializer: Some(empty),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            at,
        )
    }

    fn tt_path(&mut self, name: &Name, span: TextRange) -> ExprId {
        let at = TextRange::empty(span.start());
        self.alloc_expr(Expr::Path(baml_base::Path::bare(name.clone())), at)
    }

    fn tt_assign(&mut self, name: &Name, value: ExprId, span: TextRange) -> StmtId {
        let at = TextRange::empty(span.start());
        let target = self.alloc_expr(Expr::Path(baml_base::Path::bare(name.clone())), at);
        self.alloc_stmt(Stmt::Assign { target, value }, at)
    }

    fn tt_push_stmt(&mut self, name: &Name, arg: ExprId, span: TextRange) -> StmtId {
        let at = TextRange::empty(span.start());
        let recv = self.alloc_expr(Expr::Path(baml_base::Path::bare(name.clone())), at);
        let callee = self.alloc_expr(
            Expr::MemberAccess {
                base: recv,
                member: Name::new("push"),
            },
            at,
        );
        let call = self.alloc_expr(
            Expr::Call {
                callee,
                type_args: Vec::new(),
                args: vec![CallArg::positional(arg)],
            },
            at,
        );
        self.alloc_stmt(Stmt::Expr(call), at)
    }
}

pub(crate) fn strip_string_delimiters(text: &str) -> String {
    let text = text.trim();

    if text.starts_with('"') && text.ends_with('"') && text.len() >= 2 {
        crate::unescape_string_literal(&text[1..text.len() - 1])
    } else {
        text.to_string()
    }
}

pub(crate) fn strip_raw_string_delimiters(text: &str) -> Option<&str> {
    text.trim().strip_prefix("r\"")?.strip_suffix('"')
}

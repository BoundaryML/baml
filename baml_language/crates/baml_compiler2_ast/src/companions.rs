use baml_base::Name;

use crate::{
    DeclarativeMeta,
    ast::{FunctionBodyDef, FunctionDef, Param, TypeExprKind},
    lower_expr_body,
};

pub(crate) fn expand_companions(
    func: &FunctionDef,
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
) -> Vec<FunctionDef> {
    [
        llm_spec(func),
        llm_render_prompt(func, owner_class_name, owner_generic_param_names),
        llm_build_request(func, owner_class_name, owner_generic_param_names),
        llm_parse(func),
        llm_stream(func, owner_class_name, owner_generic_param_names),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn spec_llm_meta(parent: &FunctionDef) -> Option<&crate::ast::LlmBodyDef> {
    match &parent.declarative_meta {
        Some(DeclarativeMeta::Llm(llm))
            if llm.companion_bodies.iter().any(|(t, _)| t == "spec") =>
        {
            Some(llm)
        }
        _ => None,
    }
}

pub fn is_injected_llm_param(name: &str) -> bool {
    name == "client" || name == "on_event"
}

fn own_params(parent: &FunctionDef) -> Vec<Param> {
    parent
        .params
        .iter()
        .filter(|p| !is_injected_llm_param(&p.name))
        .cloned()
        .collect()
}

fn companion_def(
    parent: &FunctionDef,
    name: Name,
    params: Vec<Param>,
    return_type: Option<crate::ast::TypeExpr>,
    body: (crate::ast::ExprBody, crate::ast::AstSourceMap),
) -> FunctionDef {
    let trace_passthrough = name.as_str().ends_with("@spec") || name.as_str().ends_with("@stream");
    FunctionDef {
        name,
        generic_params: parent.generic_params.clone(),
        params,
        defaults: parent.defaults.clone(),
        return_type,
        throws: None,
        body: Some(FunctionBodyDef::Expr(body.0, body.1)),
        declarative_meta: None,
        metadata: crate::ast::FunctionMetadata {
            trace_passthrough,
            ..crate::ast::FunctionMetadata::user_facing(crate::ast::FunctionOrigin::Companion)
        },
        docstring: parent.docstring.clone(),
        header_title: None,
        is_tagged_template_tag: parent.is_tagged_template_tag,
        trust_me_bro: None,
        directives: crate::ast::RustDirectives::NONE,
        effects: None,
        dispatches: None,
        rust_crate: None,
        rust_crate_span: None,
        trace_hook: None,
        span: parent.span,
        name_span: parent.name_span,
    }
}

fn llm_spec(parent: &FunctionDef) -> Option<FunctionDef> {
    let llm = spec_llm_meta(parent)?;
    let (body, source_map) = llm
        .companion_bodies
        .iter()
        .find(|(t, _)| t == "spec")
        .map(|(_, b)| b.clone())?;
    let out = parent.return_type.clone()?;

    let return_type = (TypeExprKind::Path {
        path: baml_base::compiler_path!(ai.FunctionSpec),
        generic_args: vec![out],
        associated_type_bindings: vec![],
    })
    .at(parent.span);

    Some(companion_def(
        parent,
        Name::new(format!("{}@spec", parent.name)),
        own_params(parent),
        Some(return_type),
        (body, source_map),
    ))
}

fn llm_render_prompt(
    parent: &FunctionDef,
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
) -> Option<FunctionDef> {
    spec_llm_meta(parent)?;
    parent.return_type.as_ref()?;
    let params = own_params(parent);
    let generic_param_names: Vec<Name> = parent
        .generic_params
        .iter()
        .map(|p| p.name.clone())
        .collect();
    let body = lower_expr_body::synthesize_spec_render_prompt_body(
        parent.name.as_str(),
        &params,
        &generic_param_names,
        owner_class_name,
        owner_generic_param_names,
        parent.span,
    );
    let return_type = TypeExprKind::named(baml_base::compiler_path!(ai.Prompt)).at(parent.span);
    Some(companion_def(
        parent,
        Name::new(format!("{}@render_prompt", parent.name)),
        params,
        Some(return_type),
        body,
    ))
}

fn llm_build_request(
    parent: &FunctionDef,
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
) -> Option<FunctionDef> {
    spec_llm_meta(parent)?;
    let params: Vec<Param> = parent
        .params
        .iter()
        .filter(|p| p.name.as_str() != "on_event")
        .cloned()
        .collect();
    let body = lower_expr_body::synthesize_spec_build_request_body(
        parent.name.as_str(),
        &own_params(parent),
        &parent
            .generic_params
            .iter()
            .map(|p| p.name.clone())
            .collect::<Vec<_>>(),
        owner_class_name,
        owner_generic_param_names,
        parent.span,
    );
    Some(companion_def(
        parent,
        Name::new(format!("{}@build_request", parent.name)),
        params,
        Some(TypeExprKind::named(baml_base::compiler_path!(baml.http.Request)).at(parent.span)),
        body,
    ))
}

fn llm_parse(parent: &FunctionDef) -> Option<FunctionDef> {
    spec_llm_meta(parent)?;
    let return_type = parent.return_type.clone()?;
    let json_param = Param {
        name: Name::new("json"),
        type_expr: Some((TypeExprKind::String).at(parent.span)),
        default: None,
        span: parent.span,
        name_span: parent.name_span,
    };
    let body = lower_expr_body::synthesize_spec_parse_body(Some(return_type.clone()), parent.span);
    Some(companion_def(
        parent,
        Name::new(format!("{}@parse", parent.name)),
        vec![json_param],
        Some(return_type),
        body,
    ))
}

fn llm_stream(
    parent: &FunctionDef,
    owner_class_name: Option<&Name>,
    owner_generic_param_names: &[Name],
) -> Option<FunctionDef> {
    let llm = spec_llm_meta(parent)?;
    if llm.has_tools {
        return None;
    }
    let out = parent.return_type.clone()?;
    let span = parent.span;
    let type_args = vec![out];
    let return_type = (TypeExprKind::Path {
        path: baml_base::compiler_path!(ai.stream.Stream),
        generic_args: type_args.clone(),
        associated_type_bindings: vec![],
    })
    .at(span);

    let params = parent
        .params
        .iter()
        .cloned()
        .map(|mut param| {
            if param.name.as_str() == "client" {
                let streaming_client =
                    TypeExprKind::named(baml_base::compiler_path!(ai.stream.StreamingClient))
                        .at(span);
                param.type_expr = Some(
                    (TypeExprKind::Optional {
                        inner: Box::new(streaming_client),
                    })
                    .at(span),
                );
            }
            param
        })
        .collect();

    let body = lower_expr_body::synthesize_spec_stream_body(
        parent.name.as_str(),
        &own_params(parent),
        &parent
            .generic_params
            .iter()
            .map(|p| p.name.clone())
            .collect::<Vec<_>>(),
        owner_class_name,
        owner_generic_param_names,
        type_args,
        span,
    );
    let mut stream = companion_def(
        parent,
        Name::new(format!("{}@stream", parent.name)),
        params,
        Some(return_type),
        body,
    );
    stream.declarative_meta = Some(DeclarativeMeta::Llm(crate::ast::LlmBodyDef {
        client: llm.client.clone(),
        companion_bodies: vec![],
        prompt_spans: None,
        prompt_segments: vec![],
        has_tools: llm.has_tools,
        span: llm.span,
    }));
    Some(stream)
}

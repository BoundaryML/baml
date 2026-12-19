use baml_base::Name;
use baml_compiler2_ast as ast;
use text_size::TextRange;

use crate::{
    item_data::common::{
        AssociatedTypeBindingData, AssociatedTypeBindingSourceMap, FunctionParamData,
        GenericParamData, lower_generic_params,
    },
    loc::FunctionLoc,
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionData {
    pub name: Name,
    pub generic_params: Vec<GenericParamData>,
    pub type_refs: TypeRefStore,
    pub params: Vec<FunctionParamData>,
    pub return_type: Option<TypeRefId>,
    pub throws: Option<TypeRefId>,
    pub metadata: ast::FunctionMetadata,
    pub docstring: Option<String>,
    pub header_title: Option<String>,
    pub is_tagged_template_tag: bool,
    pub effects: Option<ast::EffectTags>,
    pub directives: ast::RustDirectives,
    pub dispatches: Option<ast::DispatchMethods>,
    pub trust_me_bro: Option<ast::TrustMeBroKind>,
    pub rust_crate: Option<Name>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSourceMap {
    pub span: TextRange,
    pub name_span: TextRange,
    pub type_refs: TypeRefSourceMap,
    pub param_spans: Vec<TextRange>,
}

#[salsa::tracked(returns(clone))]
pub fn enclosing_type_generic_param_count<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> usize {
    crate::file_item_tree(db, function.file(db))
        .enclosing_type_generic_params(function.id(db))
        .len()
}

firewall_queries!("one function signature": FunctionLoc => function_data -> FunctionData, function_source_map -> FunctionSourceMap);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionLlmMeta {
    pub client_name: Option<Name>,
}

#[salsa::tracked(returns(ref))]
pub fn function_llm_meta<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<FunctionLlmMeta> {
    let item_tree = crate::file_item_tree(db, function.file(db));
    item_tree[function.id(db)]
        .declarative_meta
        .as_ref()
        .map(|ast::DeclarativeMeta::Llm(llm)| FunctionLlmMeta {
            client_name: llm.client.clone(),
        })
}

#[salsa::tracked(returns(ref))]
pub fn llm_prompt_spans<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<ast::LlmPromptSpans> {
    let item_tree = crate::file_item_tree(db, function.file(db));
    item_tree[function.id(db)]
        .declarative_meta
        .as_ref()
        .and_then(|ast::DeclarativeMeta::Llm(llm)| llm.prompt_spans.clone())
}

#[salsa::tracked(returns(ref))]
pub fn llm_prompt_segments<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<Vec<ast::TemplateSegment>> {
    let item_tree = crate::file_item_tree(db, function.file(db));
    item_tree[function.id(db)]
        .declarative_meta
        .as_ref()
        .and_then(|ast::DeclarativeMeta::Llm(llm)| {
            llm.companion_bodies
                .iter()
                .any(|(target, _)| target == "spec")
                .then(|| llm.prompt_segments.clone())
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElaboratedFunctionData {
    pub name: Name,
    pub user_generic_params: Vec<Name>,
    pub synthetic_effect_params: Vec<Name>,
    pub type_refs: TypeRefStore,
    pub params: Vec<ElaboratedParamData>,
    pub return_type: Option<TypeRefId>,
    pub throws: Option<TypeRefId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElaboratedParamData {
    pub name: Name,
    pub type_ref: TypeRefId,
    pub has_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElaboratedFunctionSourceMap {
    pub type_refs: TypeRefSourceMap,
}

#[salsa::tracked(returns(ref))]
pub fn elaborated_function_data<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> ElaboratedFunctionData {
    lower_elaborated(db, function).0
}

#[salsa::tracked(returns(ref))]
pub fn elaborated_function_source_map<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> ElaboratedFunctionSourceMap {
    lower_elaborated(db, function).1
}

fn lower_elaborated<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> (ElaboratedFunctionData, ElaboratedFunctionSourceMap) {
    let sig = crate::signature::elaborated_function_signature(db, function);

    let mut type_refs = TypeRefBuilder::new();
    let params = sig
        .params
        .iter()
        .map(|param| ElaboratedParamData {
            name: param.name.clone(),
            type_ref: type_refs.lower(&param.ty),
            has_default: param.has_default,
        })
        .collect();
    let return_type = sig.return_type.as_ref().map(|te| type_refs.lower(te));
    let throws = sig.throws.as_ref().map(|te| type_refs.lower(te));
    let (store, spans) = type_refs.finish();

    (
        ElaboratedFunctionData {
            name: sig.name.clone(),
            user_generic_params: sig.user_generic_params.clone(),
            synthetic_effect_params: sig.synthetic_effect_params.clone(),
            type_refs: store,
            params,
            return_type,
            throws,
        },
        ElaboratedFunctionSourceMap { type_refs: spans },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum MethodOwner<'db> {
    Class(crate::loc::ClassLoc<'db>),
    Interface(crate::loc::InterfaceLoc<'db>),
    Impl(crate::loc::ImplLoc<'db>),
}

#[salsa::tracked(returns(clone))]
pub fn method_owner<'db>(
    db: &'db dyn crate::Db,
    method: FunctionLoc<'db>,
) -> Option<MethodOwner<'db>> {
    use crate::item_tree;

    let file = method.file(db);
    let owner = *crate::file_item_tree(db, file)
        .method_owners
        .get(&method.id(db))?;

    Some(match owner {
        item_tree::MethodOwner::Class(id) => {
            MethodOwner::Class(crate::loc::ClassLoc::new(db, file, id))
        }
        item_tree::MethodOwner::Interface(id) => {
            MethodOwner::Interface(crate::loc::InterfaceLoc::new(db, file, id))
        }
        item_tree::MethodOwner::Impl(id) => {
            MethodOwner::Impl(crate::loc::ImplLoc::new(db, file, id))
        }
    })
}

#[salsa::tracked(returns(clone))]
pub fn function_has_body<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    let item_tree = crate::file_item_tree(db, function.file(db));
    item_tree[function.id(db)].body.is_some()
}

#[salsa::tracked(returns(clone))]
pub fn is_required_interface_method<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> bool {
    !function_has_body(db, function)
        && matches!(method_owner(db, function), Some(MethodOwner::Interface(_)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodInterfaceTarget {
    pub type_refs: TypeRefStore,
    pub target: TypeRefId,
    pub associated_type_bindings: Vec<AssociatedTypeBindingData>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodInterfaceTargetSourceMap {
    pub type_refs: TypeRefSourceMap,
    pub associated_type_bindings: Vec<AssociatedTypeBindingSourceMap>,
}

#[salsa::tracked(returns(ref))]
pub fn method_interface_target<'db>(
    db: &'db dyn crate::Db,
    method: FunctionLoc<'db>,
) -> Option<MethodInterfaceTarget> {
    lower_interface_target(db, method).map(|(data, _)| data)
}

#[salsa::tracked(returns(ref))]
pub fn method_interface_target_source_map<'db>(
    db: &'db dyn crate::Db,
    method: FunctionLoc<'db>,
) -> Option<MethodInterfaceTargetSourceMap> {
    lower_interface_target(db, method).map(|(_, source_map)| source_map)
}

fn lower_interface_target<'db>(
    db: &'db dyn crate::Db,
    method: FunctionLoc<'db>,
) -> Option<(MethodInterfaceTarget, MethodInterfaceTargetSourceMap)> {
    let item_tree = crate::file_item_tree(db, method.file(db));
    let target_expr = item_tree.method_to_iface_target.get(&method.id(db))?;
    let bindings = item_tree
        .method_to_iface_associated_type_bindings
        .get(&method.id(db))
        .map(Vec::as_slice)
        .unwrap_or_default();

    let mut type_refs = TypeRefBuilder::new();
    let target = type_refs.lower(target_expr);
    let associated_type_bindings = bindings
        .iter()
        .map(|binding| AssociatedTypeBindingData {
            name: binding.name.clone(),
            type_ref: binding.type_expr.as_ref().map(|te| type_refs.lower(te)),
        })
        .collect();
    let (store, spans) = type_refs.finish();

    Some((
        MethodInterfaceTarget {
            type_refs: store,
            target,
            associated_type_bindings,
        },
        MethodInterfaceTargetSourceMap {
            type_refs: spans,
            associated_type_bindings: bindings
                .iter()
                .map(|binding| AssociatedTypeBindingSourceMap {
                    span: binding.span,
                    name_span: binding.name_span,
                })
                .collect(),
        },
    ))
}

fn lower<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> (FunctionData, FunctionSourceMap) {
    let file = function.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let item_source_map = crate::file_item_tree_source_map(db, file);
    let data = &item_tree[function.id(db)];

    let mut type_refs = TypeRefBuilder::new();

    let generic_params = lower_generic_params(&data.generic_params, &mut type_refs);

    let params: Vec<FunctionParamData> = data
        .params
        .iter()
        .map(|param| FunctionParamData {
            name: param.name.clone(),
            type_ref: param.type_expr.as_ref().map(|te| type_refs.lower(te)),
            has_default: param.default.is_some(),
        })
        .collect();

    let return_type = data.return_type.as_ref().map(|te| type_refs.lower(te));
    let throws = data.throws.as_ref().map(|te| type_refs.lower(te));

    let (store, spans) = type_refs.finish();

    let is_rust_fn = matches!(
        data.body,
        Some(ast::FunctionBodyDef::Builtin(
            ast::BuiltinKind::Vm | ast::BuiltinKind::Io
        ))
    );
    let rust_crate = if is_rust_fn {
        data.rust_crate.clone().or_else(|| {
            if let Some(crate::item_tree::MethodOwner::Class(class_id)) =
                item_tree.method_owners.get(&function.id(db))
            {
                item_tree[*class_id].rust_crate.clone()
            } else {
                None
            }
        })
    } else {
        None
    };

    (
        FunctionData {
            name: data.name.clone(),
            generic_params,
            type_refs: store,
            params,
            return_type,
            throws,
            metadata: data.metadata,
            docstring: data.docstring.clone(),
            header_title: data.header_title.clone(),
            is_tagged_template_tag: data.is_tagged_template_tag,
            effects: data.effects,
            directives: data.directives,
            dispatches: data.dispatches,
            trust_me_bro: data.trust_me_bro,
            rust_crate,
        },
        FunctionSourceMap {
            span: data.span,
            name_span: item_source_map
                .function_name_spans
                .get(&function.id(db))
                .copied()
                .unwrap_or_default(),
            type_refs: spans,
            param_spans: data.params.iter().map(|param| param.span).collect(),
        },
    )
}

#[salsa::tracked(returns(ref))]
pub fn function_trace_hook<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<Vec<Name>> {
    crate::file_item_tree(db, function.file(db))[function.id(db)]
        .trace_hook
        .as_ref()
        .map(|hook| hook.path.clone())
}

#[salsa::tracked]
pub fn function_trace_hook_span<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<TextRange> {
    crate::file_item_tree(db, function.file(db))[function.id(db)]
        .trace_hook
        .as_ref()
        .map(|hook| hook.span)
}

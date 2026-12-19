use std::sync::Arc;

use baml_base::Name;
use baml_compiler2_ast::{FunctionBodyDef, FunctionDefaults, TypeExpr, TypeExprKind};
use rustc_hash::FxHashSet;
use text_size::TextRange;

use crate::{item_tree::DefaultExprRef, loc::FunctionLoc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSignature {
    pub name: baml_base::Name,
    pub params: Vec<SignatureParam>,
    pub return_type: Option<SignatureTypeExpr>,
    pub throws: Option<SignatureTypeExpr>,
}

#[derive(Debug, Clone, Eq)]
pub struct SignatureTypeExpr(TypeExpr);

impl SignatureTypeExpr {
    #[must_use]
    pub fn new(ty: TypeExpr) -> Self {
        Self(ty)
    }

    #[must_use]
    pub fn into_type_expr(self) -> TypeExpr {
        self.0
    }
}

impl PartialEq for SignatureTypeExpr {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.0.spans() == other.0.spans()
    }
}

impl std::ops::Deref for SignatureTypeExpr {
    type Target = TypeExpr;

    fn deref(&self) -> &TypeExpr {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureParam {
    pub name: Name,
    pub ty: SignatureTypeExpr,
    pub has_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionParameterDefaults {
    pub params: Vec<Option<DefaultExprRef>>,
    pub defaults: FunctionDefaults,
}

impl FunctionParameterDefaults {
    pub fn param_default(&self, index: usize) -> Option<&DefaultExprRef> {
        self.params.get(index).and_then(Option::as_ref)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElaboratedFunctionSignature {
    pub name: Name,
    pub user_generic_params: Vec<Name>,
    pub synthetic_effect_params: Vec<Name>,
    pub params: Vec<SignatureParam>,
    pub return_type: Option<SignatureTypeExpr>,
    pub throws: Option<SignatureTypeExpr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureSourceMap {
    pub param_spans: Vec<TextRange>,
    pub param_name_spans: Vec<TextRange>,
    pub param_type_spans: Vec<Option<TextRange>>,
    pub return_type_span: Option<TextRange>,
    pub throws_type_span: Option<TextRange>,
}

fn signature_param(p: &crate::item_tree::FunctionParam) -> SignatureParam {
    let type_expr = p
        .type_expr
        .clone()
        .unwrap_or_else(|| TypeExprKind::Missing.at(TextRange::default()));
    SignatureParam {
        name: p.name.clone(),
        ty: SignatureTypeExpr::new(type_expr),
        has_default: p.default.is_some(),
    }
}

fn function_signature_with_source_map<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> (Arc<FunctionSignature>, SignatureSourceMap) {
    let file = function.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let func_data = &item_tree[function.id(db)];

    let params: Vec<_> = func_data.params.iter().map(signature_param).collect();

    let sig = Arc::new(FunctionSignature {
        name: func_data.name.clone(),
        params,
        return_type: func_data.return_type.clone().map(SignatureTypeExpr::new),
        throws: func_data.throws.clone().map(SignatureTypeExpr::new),
    });

    let source_map = SignatureSourceMap {
        param_spans: func_data.params.iter().map(|p| p.span).collect(),
        param_name_spans: func_data.params.iter().map(|p| p.name_span).collect(),
        param_type_spans: func_data
            .params
            .iter()
            .map(|p| p.type_expr.as_ref().map(|te| te.span))
            .collect(),
        return_type_span: func_data.return_type.as_ref().map(|te| te.span),
        throws_type_span: func_data.throws.as_ref().map(|te| te.span),
    };

    (sig, source_map)
}

fn fresh_effect_param_name(used_names: &mut FxHashSet<Name>) -> Name {
    let mut index = 0usize;
    loop {
        let candidate = Name::new(format!("__effect_param_{index}"));
        if used_names.insert(candidate.clone()) {
            return candidate;
        }
        index += 1;
    }
}

fn elaborate_callback_param_root(
    ty: TypeExpr,
    omitted_throws: &mut dyn FnMut() -> TypeExprKind,
) -> TypeExpr {
    match ty.kind {
        TypeExprKind::Function {
            params,
            ret,
            throws: None,
        } => TypeExprKind::Function {
            params,
            ret,
            throws: Some(Box::new(omitted_throws().at(TextRange::default()))),
        }
        .at(TextRange::default()),
        TypeExprKind::Optional { inner } => {
            let inner = elaborate_callback_param_root(*inner, omitted_throws);
            TypeExprKind::Optional {
                inner: Box::new(inner),
            }
            .at(ty.span)
        }
        TypeExprKind::Union { variants }
            if variants
                .iter()
                .filter(|variant| !matches!(variant.kind, TypeExprKind::Null))
                .count()
                == 1 =>
        {
            let variants = variants
                .into_iter()
                .map(|variant| match variant.kind {
                    TypeExprKind::Null => variant,
                    _ => elaborate_callback_param_root(variant, omitted_throws),
                })
                .collect();
            TypeExprKind::Union { variants }.at(ty.span)
        }
        other => other.at(ty.span),
    }
}

#[salsa::tracked(returns(clone))]
pub fn function_signature<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Arc<FunctionSignature> {
    let (signature, _) = function_signature_with_source_map(db, function);
    signature
}

#[salsa::tracked(returns(clone))]
pub fn function_signature_source_map<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> SignatureSourceMap {
    let (_, source_map) = function_signature_with_source_map(db, function);
    source_map
}

#[salsa::tracked(returns(clone))]
pub fn function_parameter_defaults<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Arc<FunctionParameterDefaults> {
    let file = function.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let func_data = &item_tree[function.id(db)];

    Arc::new(FunctionParameterDefaults {
        params: func_data
            .params
            .iter()
            .map(|param| param.default.clone())
            .collect(),
        defaults: func_data.defaults.clone(),
    })
}

#[salsa::tracked(returns(clone))]
pub fn elaborated_function_signature<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Arc<ElaboratedFunctionSignature> {
    let file = function.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let func_data = &item_tree[function.id(db)];

    let user_generic_params: Vec<Name> = func_data
        .generic_params
        .iter()
        .map(|param| param.name.clone())
        .collect();
    let mut used_names: FxHashSet<Name> = user_generic_params.iter().cloned().collect();
    used_names.extend(
        item_tree
            .enclosing_type_generic_params(function.id(db))
            .iter()
            .map(|param| param.name.clone()),
    );

    let mut synthetic_effect_params = Vec::new();
    let is_native = matches!(func_data.body, Some(FunctionBodyDef::Builtin(_)));
    let mut omitted_throws = || {
        if is_native {
            return TypeExprKind::Never;
        }
        let effect_param = fresh_effect_param_name(&mut used_names);
        synthetic_effect_params.push(effect_param.clone());
        TypeExprKind::named(baml_base::Path::bare(effect_param))
    };
    let params = func_data
        .params
        .iter()
        .map(|p| {
            let param = signature_param(p);
            SignatureParam {
                ty: SignatureTypeExpr::new(elaborate_callback_param_root(
                    param.ty.into_type_expr(),
                    &mut omitted_throws,
                )),
                ..param
            }
        })
        .collect();

    Arc::new(ElaboratedFunctionSignature {
        name: func_data.name.clone(),
        user_generic_params,
        synthetic_effect_params,
        params,
        return_type: func_data.return_type.clone().map(SignatureTypeExpr::new),
        throws: func_data.throws.clone().map(SignatureTypeExpr::new),
    })
}

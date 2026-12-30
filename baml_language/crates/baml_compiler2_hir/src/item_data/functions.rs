use baml_base::{Name, SourceFile};
use baml_compiler2_ast as ast;
use rustc_hash::FxHashSet;
use text_size::TextRange;

use crate::{
    item_data::{
        ScopeOwner,
        common::{
            AssociatedTypeBindingData, FunctionParamData, GenericParamData, lower_generic_params,
            lower_params, lower_type_bindings,
        },
    },
    loc::{ClassLoc, FunctionLoc, ImplLoc, InterfaceLoc},
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

/// Raw `@` tags written on a function, plus their lowered argument
/// expressions. Kept separate from [`FunctionData`] so tag spans and argument
/// expressions stay out of the span-free signature firewall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionTags {
    pub tags: Vec<ast::ast::TagAttr>,
    pub exprs: ast::ast::TagExprs,
}

/// Raw `@` tags and argument expressions for one function.
#[salsa::tracked(returns(ref))]
pub fn function_tags<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> FunctionTags {
    let data = function.def(db);
    FunctionTags {
        tags: data.attributes.clone(),
        exprs: data.tag_exprs.clone(),
    }
}

/// The functions of `file` (methods included) written with at least one `@`
/// tag, in source order: few functions have one, so what checks or lowers
/// tags starts here rather than asking every function.
#[salsa::tracked(returns(ref))]
pub fn file_tagged_functions(db: &dyn crate::Db, file: SourceFile) -> Vec<FunctionLoc<'_>> {
    crate::item_data::file_functions(db, file)
        .iter()
        .copied()
        .filter(|function| !function.def(db).attributes.is_empty())
        .collect()
}

/// Span-free semantic data for a function's *signature*.
///
/// The body is deliberately absent: it has its own query (`body::function_body`)
/// so that editing a body cannot invalidate anything that only depends on the
/// signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionData {
    pub name: Name,
    /// Generic type parameters, each with its conjunction of bounds.
    pub generic_params: Vec<GenericParamData>,
    /// Every type reference in this function's signature — bounds, parameter
    /// types, return type, throws. Scoped to the item, so edits to sibling items
    /// cannot renumber these ids.
    pub type_refs: TypeRefStore,
    pub params: Vec<FunctionParamData>,
    pub return_type: Option<TypeRefId>,
    pub throws: Option<TypeRefId>,
    pub metadata: ast::FunctionMetadata,
    pub docstring: Option<String>,
    /// True when declared with `inline function` (BEP-105).
    pub is_inline: bool,
    /// Set when the fn def had a `//baml:tagged_string` marker.
    pub is_tagged_template_tag: bool,
    /// The `//rust:` directives a rust function is declared with:
    /// `//rust:allow_object_writes` + `//rust:async` marks one that can call back into BAML code.
    pub directives: ast::RustDirectives,
    /// Set when the fn def had a `//baml:trust_me_bro` or `//baml:trust_me_bro(suspend)` directive.
    pub trust_me_bro: Option<ast::TrustMeBroKind>,
    /// Effective rust crate name for a `rust function`: the function's own
    /// `rust "<crate>"`, or inherited from an enclosing `rust "<crate>" class`
    /// when omitted. `None` for bare `rust function` (default crate) and
    /// non-rust functions.
    pub rust_crate: Option<Name>,
}

/// Spans for a `Function`, parallel to [`FunctionData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSourceMap {
    /// Full source span of the declaration.
    pub span: TextRange,
    /// Span of just the function's name.
    pub name_span: TextRange,
    /// Spans for every node in [`FunctionData::type_refs`].
    pub type_refs: TypeRefSourceMap,
    /// One span per parameter, parallel to [`FunctionData::params`]: the whole
    /// `name: Type`, which is what a diagnostic underlines.
    pub param_spans: Vec<TextRange>,
    /// One span per parameter's name token, which is what a rename replaces and
    /// go-to-definition lands on.
    pub param_name_spans: Vec<TextRange>,
}

/// Generic parameters of the type enclosing `function`: a class method's
/// class's, a default method's interface's. Empty for a free function, and for
/// an `implements` method: the block's generics are its own, not an enclosing
/// type's.
fn enclosing_type_generic_params<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> &'db [ast::GenericParam] {
    match method_owner(db, function) {
        Some(MethodOwner::Class(class)) => &class.def(db).generic_params,
        Some(MethodOwner::Interface(interface)) => &interface.def(db).generic_params,
        Some(MethodOwner::Impl(_)) | None => &[],
    }
}

/// How many generic parameters the function's enclosing type contributes.
///
/// Zero for a free function, and for a method whose generics live on an
/// out-of-body `implements` block. A method on a generic class reports the
/// class's, which callers thread as type-arg operands alongside the function's
/// own — see the IO-builtin arity in `baml_compiler2_mir`.
#[salsa::tracked(returns(clone))]
pub fn enclosing_type_generic_param_count<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> usize {
    enclosing_type_generic_params(db, function).len()
}

firewall_queries!("one function signature": FunctionLoc => function_data -> FunctionData, function_source_map -> FunctionSourceMap);

/// Type refs are allocated in a fixed order (bounds, params, return, throws) so
/// that ids are a pure function of the signature's shape.
fn lower<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> (FunctionData, FunctionSourceMap) {
    let data = function.def(db);

    let mut type_refs = TypeRefBuilder::new();
    let generic_params = lower_generic_params(&data.generic_params, &mut type_refs);
    let params = lower_params(&data.params, &mut type_refs);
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
        data.rust_crate
            .as_ref()
            .or_else(|| match method_owner(db, function) {
                Some(MethodOwner::Class(class)) => class.def(db).rust_crate.as_ref(),
                _ => None,
            })
            .cloned()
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
            is_inline: data.is_inline,
            is_tagged_template_tag: data.is_tagged_template_tag,
            directives: data.directives,
            trust_me_bro: data.trust_me_bro,
            rust_crate,
        },
        FunctionSourceMap {
            span: data.span,
            name_span: data.name_span,
            type_refs: spans,
            param_spans: data.params.iter().map(|param| param.span).collect(),
            param_name_spans: data.params.iter().map(|param| param.name_span).collect(),
        },
    )
}

/// Span-free semantic data for a function's *elaborated* signature: the
/// canonical callable view type checking consumes.
///
/// It keeps the user-written throws contract optional: an omitted one is
/// inferred from the body (`TYPE_SYSTEM.md` rule 3). A callback parameter root
/// — the parameter type itself, or the function type reached through
/// optionality (`T?` / `T | null`) — with omitted throws is opened to a fresh
/// synthetic effect parameter (rule 4). Every other function type must declare
/// its `throws` (rule 5): an omitted clause is left as written here, and type
/// lowering rejects it (`FunctionTypeMissingThrows`, E0151).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElaboratedFunctionData {
    pub name: Name,
    pub user_generic_params: Vec<Name>,
    /// Fresh `__effect_param_N` names minted for callback params with omitted
    /// throws, in parameter order.
    pub synthetic_effect_params: Vec<Name>,
    /// The arena for the *elaborated* types below — distinct from
    /// [`FunctionData::type_refs`], which holds the raw signature.
    pub type_refs: TypeRefStore,
    pub params: Vec<ElaboratedParamData>,
    pub return_type: Option<TypeRefId>,
    pub throws: Option<TypeRefId>,
}

/// A parameter of an *elaborated* signature. Its `type_ref` is total:
/// elaboration writes `Missing` for an omitted annotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElaboratedParamData {
    pub name: Name,
    pub type_ref: TypeRefId,
    pub has_default: bool,
}

/// Spans for an [`ElaboratedFunctionData`]. Synthetic nodes (effect params,
/// filled `never`s) carry empty ranges — anchor to the owning item instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElaboratedFunctionSourceMap {
    pub type_refs: TypeRefSourceMap,
}

/// Elaborated signature for one function. Span-free — see the module docs.
#[salsa::tracked(returns(ref))]
pub fn elaborated_function_data<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> ElaboratedFunctionData {
    lower_elaborated(db, function).0
}

/// Spans for one elaborated signature. Kept separate from
/// [`elaborated_function_data`] so that a whitespace-only edit invalidates this
/// but not the semantic data.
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
    let data = function.def(db);
    let names =
        |params: &[ast::GenericParam]| params.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    let user_generic_params = names(&data.generic_params);
    let mut used_names: FxHashSet<Name> = user_generic_params.iter().cloned().collect();
    used_names.extend(names(enclosing_type_generic_params(db, function)));

    let mut synthetic_effect_params = Vec::new();
    // The compiler cannot see whether Rust code calls the callback and what it
    // does with an error, so there it stands for `throws never`.
    let is_native = matches!(data.body, Some(ast::FunctionBodyDef::Builtin(_)));
    let mut omitted_throws = || {
        if is_native {
            return ast::TypeExprKind::Never;
        }
        let effect_param = fresh_effect_param_name(&mut used_names);
        synthetic_effect_params.push(effect_param.clone());
        ast::TypeExprKind::named(baml_base::Path::bare(effect_param))
    };

    let mut type_refs = TypeRefBuilder::new();
    let params = data
        .params
        .iter()
        .map(|param| {
            let ty = param
                .type_expr
                .clone()
                .unwrap_or_else(|| ast::TypeExprKind::Missing.at(TextRange::default()));
            ElaboratedParamData {
                name: param.name.clone(),
                type_ref: type_refs.lower(&elaborate_callback_param_root(ty, &mut omitted_throws)),
                has_default: param.default.is_some(),
            }
        })
        .collect();
    let return_type = data.return_type.as_ref().map(|te| type_refs.lower(te));
    let throws = data.throws.as_ref().map(|te| type_refs.lower(te));
    let (store, spans) = type_refs.finish();

    (
        ElaboratedFunctionData {
            name: data.name.clone(),
            user_generic_params,
            synthetic_effect_params,
            type_refs: store,
            params,
            return_type,
            throws,
        },
        ElaboratedFunctionSourceMap { type_refs: spans },
    )
}

fn fresh_effect_param_name(used_names: &mut FxHashSet<Name>) -> Name {
    let mut index = 0;
    loop {
        let candidate = Name::new(format!("__effect_param_{index}"));
        if used_names.insert(candidate.clone()) {
            return candidate;
        }
        index += 1;
    }
}

/// Give one parameter's callback root the error type that `omitted_throws`
/// makes, if it has no `throws`. In a BAML function that is a synthetic effect
/// param.
///
/// The callback root is the parameter type itself, or the function type
/// reached from it through optionality only — `((v: int) -> int)?`, and the
/// longhand `((v: int) -> int) | null` that denotes the same type. An
/// optional callback is still a *callback slot* the caller fills at the call
/// site, so it participates in the same per-call-site effect inference as the
/// immediate form (rule 4); passing `null` simply leaves the effect variable
/// unconstrained, which defaults to `never`.
///
/// Every other nesting (list element, map value, class field, alias body, a
/// returned function type, a callback's own parameter, a union with a
/// non-null arm) is deliberately NOT opened — those are stored/structural
/// positions with no single call site to instantiate against, and an omitted
/// `throws` there stays an E0151.
fn elaborate_callback_param_root(
    ty: ast::TypeExpr,
    omitted_throws: &mut dyn FnMut() -> ast::TypeExprKind,
) -> ast::TypeExpr {
    match ty.kind {
        ast::TypeExprKind::Function {
            params,
            ret,
            throws: None,
        } => ast::TypeExprKind::Function {
            params,
            ret,
            throws: Some(Box::new(omitted_throws().at(TextRange::default()))),
        }
        .at(ty.span),
        ast::TypeExprKind::Optional { inner } => {
            let inner = elaborate_callback_param_root(*inner, omitted_throws);
            ast::TypeExprKind::Optional {
                inner: Box::new(inner),
            }
            .at(ty.span)
        }
        // `T | null` is the same type as `T?`, so it opens the same way. A
        // union carrying any other arm is not an optional callback and is
        // left alone.
        ast::TypeExprKind::Union { variants }
            if variants
                .iter()
                .filter(|variant| !matches!(variant.kind, ast::TypeExprKind::Null))
                .count()
                == 1 =>
        {
            let variants = variants
                .into_iter()
                .map(|variant| match variant.kind {
                    ast::TypeExprKind::Null => variant,
                    _ => elaborate_callback_param_root(variant, omitted_throws),
                })
                .collect();
            ast::TypeExprKind::Union { variants }.at(ty.span)
        }
        other => other.at(ty.span),
    }
}

/// The item a method belongs to. An in-body `implements I { … }` method is
/// owned by its impl block, not its class: the in-class spelling is pure
/// syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum MethodOwner<'db> {
    Class(ClassLoc<'db>),
    Interface(InterfaceLoc<'db>),
    Impl(ImplLoc<'db>),
}

/// The item `method` belongs to, or `None` for a top-level function.
#[salsa::tracked(returns(clone))]
pub fn method_owner<'db>(
    db: &'db dyn crate::Db,
    method: FunctionLoc<'db>,
) -> Option<MethodOwner<'db>> {
    match ScopeOwner::from(method).entry(db).owner? {
        ScopeOwner::Class(class) => Some(MethodOwner::Class(class)),
        ScopeOwner::Interface(interface) => Some(MethodOwner::Interface(interface)),
        ScopeOwner::Impl(block) => Some(MethodOwner::Impl(block)),
        _ => None,
    }
}

/// Whether `function` has a body - the ONLY distinction between a
/// default and a required interface method; resolution
/// and signatures never consult it, body lowering and the `default.`
/// delegation gate do.
#[salsa::tracked(returns(clone))]
pub fn function_has_body<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    function.def(db).body.is_some()
}

/// A REQUIRED interface method: a bodyless function item owned by an
/// interface. Signature/resolution consumers treat it like any other
/// method; BODY-LOWERING consumers (MIR, emit) skip it -
/// there is nothing to compile.
#[salsa::tracked(returns(clone))]
pub fn is_required_interface_method<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> bool {
    !function_has_body(db, function)
        && matches!(method_owner(db, function), Some(MethodOwner::Interface(_)))
}

/// The interface target a method was declared under, when it sits inside an
/// `implements I { … }` block — plus the associated-type bindings from that
/// block's header. `None` for class-level methods and for interface default
/// methods.
///
/// The target stays an unresolved `TypeRef`, resolved to an `InterfaceLoc`
/// lazily, so HIR construction stays independent of name resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodInterfaceTarget {
    pub type_refs: TypeRefStore,
    pub target: TypeRefId,
    pub associated_type_bindings: Vec<AssociatedTypeBindingData>,
}

/// See [`MethodInterfaceTarget`]. Span-free.
#[salsa::tracked(returns(ref))]
pub fn method_interface_target<'db>(
    db: &'db dyn crate::Db,
    method: FunctionLoc<'db>,
) -> Option<MethodInterfaceTarget> {
    let Some(MethodOwner::Impl(block)) = method_owner(db, method) else {
        return None;
    };
    let block = block.def(db);
    let mut type_refs = TypeRefBuilder::new();
    let target = type_refs.lower(&block.interface_target);
    let associated_type_bindings =
        lower_type_bindings(&block.associated_type_bindings, &mut type_refs);
    Some(MethodInterfaceTarget {
        type_refs: type_refs.finish().0,
        target,
        associated_type_bindings,
    })
}

/// Span-free declaration hook reference. Editing its position doesn't change
/// its meaning; the directive's source span is queried separately.
#[salsa::tracked(returns(ref))]
pub fn function_trace_hook<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<Vec<Name>> {
    let hook = function.def(db).trace_hook.as_ref()?;
    Some(hook.path.clone())
}

#[salsa::tracked]
pub fn function_trace_hook_span<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
) -> Option<TextRange> {
    let hook = function.def(db).trace_hook.as_ref()?;
    Some(hook.span)
}

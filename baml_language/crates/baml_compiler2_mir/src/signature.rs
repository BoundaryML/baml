use std::collections::HashMap;

use baml_base::Name;
use baml_compiler2_ast::TypeExpr;
use baml_compiler2_hir::{
    item_data::{GenericParamData, class_data, function_data, interface_data},
    loc::FunctionLoc,
};
use baml_type::ParamTy;

use crate::{BcuLookup, ModuleInterner, RuntimeLowering, RuntimeSignature};

pub fn function_layout<'db>(
    db: &'db dyn crate::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
) -> baml_type::CallLayout {
    baml_type::CallLayout::from_modes(
        baml_compiler2_hir_ty::callable::callable_signature(db, func)
            .params
            .iter()
            .map(|param| (param.name.clone(), param.mode)),
    )
}

pub(crate) fn may_call_directly<'db>(
    db: &'db dyn crate::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
    has_trace: bool,
) -> bool {
    !(has_trace && crate::is_io_function(db, func))
}

pub(crate) fn direct_call_operands<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &crate::Operand,
    type_args: Vec<crate::Operand>,
    values: Vec<crate::Operand>,
) -> (Vec<crate::Operand>, usize) {
    let io = matches!(
        callee,
        crate::Operand::Constant(crate::Constant::Function(func_id))
            if lookup
                .resolve_function_ref(*func_id)
                .is_some_and(|function| crate::is_io_function(lookup.db(), function))
    );
    if io {
        let mut operands = values;
        operands.extend(type_args);
        (operands, 0)
    } else {
        let ntypeargs = type_args.len();
        let mut operands = type_args;
        operands.extend(values);
        (operands, ntypeargs)
    }
}

pub(crate) fn interface_method<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    iface: &crate::TyTemplateInterface,
    method: &str,
) -> Option<baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>> {
    use baml_compiler2_hir::loc::DeclRef;
    let db = lookup.db();
    let head = lookup.resolve_type_def(iface.name)?;
    match baml_compiler2_hir_ty::layout::interface_ref_of(db, &head)? {
        DeclRef::Source(interface) => interface_data(db, interface)
            .methods
            .iter()
            .copied()
            .find(|&function| function_data(db, function).name.as_str() == method)
            .map(DeclRef::Source),
        DeclRef::External(_) => baml_compiler2_hir_ty::extern_loc::extern_interface_method(
            db,
            &head,
            &Name::new(method),
        )
        .map(DeclRef::External),
    }
}

pub(crate) fn build_runtime_signature<'db>(
    db: &'db dyn crate::Db,
    func_loc: FunctionLoc<'db>,
    interner: &mut ModuleInterner<'db>,
) -> RuntimeSignature {
    let cache = RuntimeLowering::of(db, func_loc.file(db).source_root(db));
    let parameter_defaults =
        baml_compiler2_hir::signature::function_parameter_defaults(db, func_loc);
    compute_function_metadata(db, func_loc, &parameter_defaults, &cache, interner)
}

fn compute_throws_type<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    cache: &RuntimeLowering<'_>,
    frame_params: &[baml_type::ParamTy],
    interner: &mut ModuleInterner<'db>,
) -> crate::TyTemplate {
    let facts = baml_compiler2_hir_ty::package_interface::runtime_throw_facts(db, func_loc);
    if facts.is_empty() {
        return crate::TyTemplate::Never;
    }

    let written_facts = baml_compiler2_hir_ty::facts::Facts::new(db, BcuLookup::root(interner));
    let facts = baml_type::normalize::in_written_order(facts, &written_facts);
    let converted: Vec<crate::TyTemplate> = facts
        .iter()
        .map(|tir_ty| {
            let decl_tmpl = crate::tir2_to_template(tir_ty, cache, frame_params);
            interner.intern_template(&decl_tmpl)
        })
        .collect();

    if converted.len() == 1 {
        converted.into_iter().next().unwrap()
    } else {
        crate::TyTemplate::Union(converted.into())
    }
}

fn type_expr_for_name(name: Name) -> TypeExpr {
    baml_compiler2_ast::TypeExprKind::Path {
        path: baml_base::Path::bare(name),
        generic_args: Vec::new(),
        associated_type_bindings: Vec::new(),
    }
    .at(baml_compiler2_ast::TextRange::default())
}

fn type_expr_for_name_with_generic_args(
    name: Name,
    generic_params: &[GenericParamData],
) -> TypeExpr {
    baml_compiler2_ast::TypeExprKind::Path {
        path: baml_base::Path::bare(name),
        generic_args: generic_params
            .iter()
            .map(|param| type_expr_for_name(param.name.clone()))
            .collect(),
        associated_type_bindings: Vec::new(),
    }
    .at(baml_compiler2_ast::TextRange::default())
}

fn compute_function_metadata<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    parameter_defaults: &baml_compiler2_hir::signature::FunctionParameterDefaults,
    cache: &RuntimeLowering<'_>,
    interner: &mut ModuleInterner<'db>,
) -> crate::RuntimeSignature {
    use baml_compiler2_hir::{
        item_data::{MethodOwner, method_owner},
        type_ref::{TypeRefId, TypeRefStore},
    };
    use baml_compiler2_hir_ty::diagnostics::TirTypeError;
    use baml_type::{Ty, unify::substitute_ty};

    type BoundRef<'a> = Vec<(&'a TypeRefStore, TypeRefId)>;

    fn split_declared<'a>(
        params: &'a [GenericParamData],
        store: &'a TypeRefStore,
    ) -> (Vec<Name>, Vec<BoundRef<'a>>) {
        params
            .iter()
            .map(|param| {
                (
                    param.name.clone(),
                    param.bounds.iter().map(|&id| (store, id)).collect(),
                )
            })
            .unzip()
    }

    let vp = baml_compiler2_hir_ty::render::Viewpoint::user_facing(
        db,
        func_loc.file(db).source_root(db),
    );

    let file = func_loc.file(db);
    let func = function_data(db, func_loc);
    let func_store = &func.type_refs;

    let param_names: Vec<String> = func.params.iter().map(|p| p.name.to_string()).collect();
    let param_has_default: Vec<bool> = parameter_defaults
        .params
        .iter()
        .map(Option::is_some)
        .collect();

    let owner = method_owner(db, func_loc);
    let enclosing_interface_loc = match owner {
        Some(MethodOwner::Interface(iface_loc)) => Some(iface_loc),
        _ => None,
    };
    let enclosing_interface = enclosing_interface_loc.map(|loc| interface_data(db, loc));

    let (scoped_generic_param_names, scoped_generic_bound_refs): (Vec<Name>, Vec<BoundRef>) = {
        let (mut names, mut bounds) = match owner {
            Some(MethodOwner::Impl(impl_loc)) => {
                let (params, store) =
                    baml_compiler2_hir::item_data::impl_declared_generics(db, impl_loc);
                split_declared(params, store)
            }
            Some(MethodOwner::Interface(_)) => {
                let iface = enclosing_interface.expect("interface owner resolved above");
                split_declared(&iface.generic_params, &iface.type_refs)
            }
            Some(MethodOwner::Class(class_loc)) => {
                let class = class_data(db, class_loc);
                split_declared(&class.generic_params, &class.type_refs)
            }
            None => (Vec::new(), Vec::new()),
        };
        let (own_names, own_bounds) = split_declared(&func.generic_params, func_store);
        names.extend(own_names);
        bounds.extend(own_bounds);
        (names, bounds)
    };
    let enclosing_generics = baml_compiler2_hir_ty::lower::function_generic_frame(db, func_loc);

    let scope_bounds = baml_compiler2_hir_ty::lower::function_generic_bounds(db, func_loc);

    let self_param = enclosing_generics
        .iter()
        .find(|param| param.as_str() == "Self")
        .cloned();
    let self_var = || {
        Ty::TypeVar(
            self_param
                .clone()
                .expect("interface method environment contains Self"),
        )
    };
    let interface_signature_bindings: rustc_hash::FxHashMap<ParamTy, Ty> = match enclosing_interface
    {
        Some(_) => {
            let mut bindings: rustc_hash::FxHashMap<ParamTy, Ty> = enclosing_generics
                .iter()
                .map(|p| (p.clone(), Ty::TypeVar(p.clone())))
                .collect();
            bindings.insert(
                self_param
                    .clone()
                    .expect("interface method environment contains Self"),
                self_var(),
            );
            bindings
        }
        None => rustc_hash::FxHashMap::default(),
    };
    let interface_binding_params = enclosing_generics.clone();

    let receiver_ty: Option<Ty> = if enclosing_interface.is_some() {
        None
    } else {
        baml_compiler2_hir_ty::lower::owner_self_ty(db, func_loc)
    };

    let scoped_ctx = || {
        let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file)
            .with_bounds(scope_bounds.clone());
        if enclosing_interface.is_some() {
            ctx.with_frame(interface_binding_params.clone())
        } else {
            ctx.with_frame(enclosing_generics.clone())
                .with_self_ty(receiver_ty.clone())
                .with_impl_target(baml_compiler2_hir_ty::lower::owner_impl_target(
                    db,
                    func_loc,
                    &enclosing_generics,
                ))
        }
    };
    let lower_scoped =
        |store: &TypeRefStore, id: TypeRefId, _diags: &mut Vec<TirTypeError>| -> Ty {
            let lowered =
                baml_compiler2_hir_ty::lower::reject_holes(&scoped_ctx().lower_type_ref(store, id));
            let realized = if enclosing_interface.is_some() {
                substitute_ty(&lowered, &interface_signature_bindings)
            } else {
                lowered
            };
            baml_compiler2_hir_ty::package_interface::reduce_ground_projections(db, &realized, 8)
        };

    let generic_param_bounds: HashMap<Name, Vec<Ty>> = scoped_generic_param_names
        .iter()
        .enumerate()
        .filter_map(|(idx, name)| {
            let refs = scoped_generic_bound_refs.get(idx)?;
            let frame = if enclosing_interface.is_some() {
                &interface_binding_params
            } else {
                &enclosing_generics
            };
            let bound_tys: Vec<Ty> = refs
                .iter()
                .filter_map(|&(store, id)| {
                    let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file)
                        .with_bounds(scope_bounds.clone())
                        .with_frame(frame.clone());
                    let (lowered, diagnostics) = ctx.lower_type_ref_at_with_diagnostics(
                        store,
                        id,
                        baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
                    );
                    let lowered = baml_compiler2_hir_ty::lower::reject_holes(&lowered);
                    let clean = diagnostics.is_empty();
                    let bound_ty = if enclosing_interface.is_some() {
                        substitute_ty(&lowered, &interface_signature_bindings)
                    } else {
                        lowered
                    };
                    clean.then_some(bound_ty)
                })
                .collect();
            (!bound_tys.is_empty()).then(|| (name.clone(), bound_tys))
        })
        .collect();

    let resolve_display_tir = |store: &TypeRefStore, id: TypeRefId| -> Ty {
        let mut diags = Vec::new();
        lower_scoped(store, id, &mut diags)
    };

    let display_type_params: Vec<String> = scoped_generic_param_names
        .iter()
        .map(|name| match generic_param_bounds.get(name) {
            Some(bounds) => {
                let rendered = bounds
                    .iter()
                    .map(|ty| ty.render_with(&vp))
                    .collect::<Vec<_>>()
                    .join(" & ");
                format!("{} extends {rendered}", name.as_str())
            }
            None => name.to_string(),
        })
        .collect();

    let self_param_ty = || -> Option<Ty> {
        match enclosing_interface {
            Some(iface) => {
                let te =
                    type_expr_for_name_with_generic_args(iface.name.clone(), &iface.generic_params);
                let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
                let id = builder.lower(&te);
                let (store, _spans) = builder.finish();
                let lowered = baml_compiler2_hir_ty::lower::reject_holes(
                    &baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file)
                        .with_bounds(scope_bounds.clone())
                        .with_frame(interface_binding_params.clone())
                        .lower_type_ref_at(
                            &store,
                            id,
                            baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
                        ),
                );
                Some(substitute_ty(&lowered, &interface_signature_bindings))
            }
            None => receiver_ty.clone(),
        }
    };

    let frame_params = baml_compiler2_hir_ty::lower::function_generic_frame(db, func_loc);
    let to_template = |tir_ty: &Ty, interner: &mut ModuleInterner<'db>| {
        let tir_ty =
            &baml_compiler2_hir_ty::package_interface::reduce_ground_projections(db, tir_ty, 8);
        let decl_tmpl = crate::tir2_to_template(tir_ty, cache, &frame_params);
        interner.intern_template(&decl_tmpl)
    };
    let runtime_generic_param_bounds = frame_params
        .iter()
        .map(|param| {
            scope_bounds
                .get(param)
                .into_iter()
                .flatten()
                .map(|bound| {
                    let interface = interner.intern_type_def(&bound.name);
                    let args = bound
                        .generics
                        .iter()
                        .map(|t| to_template(t, interner))
                        .collect();
                    let assoc = bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), to_template(ty, interner)))
                        .collect();
                    crate::RuntimeInterfaceBound {
                        interface,
                        args,
                        assoc,
                    }
                })
                .collect()
        })
        .collect();
    let null_template = || crate::TyTemplate::Null;

    let elaborated = baml_compiler2_hir::item_data::elaborated_function_data(db, func_loc);
    debug_assert_eq!(elaborated.params.len(), func.params.len());
    let mut param_types = Vec::with_capacity(func.params.len());
    let mut display_param_types = Vec::with_capacity(func.params.len());
    for (param, elaborated_param) in func.params.iter().zip(&elaborated.params) {
        if let Some(id) = param.type_ref {
            display_param_types.push(resolve_display_tir(func_store, id).render_with(&vp));
            let elaborated_ty =
                resolve_display_tir(&elaborated.type_refs, elaborated_param.type_ref);
            param_types.push(to_template(&elaborated_ty, interner));
        } else if let Some(tir_ty) = (param.name.as_str() == "self")
            .then(self_param_ty)
            .flatten()
        {
            display_param_types.push(tir_ty.render_with(&vp));
            param_types.push(to_template(&tir_ty, interner));
        } else {
            display_param_types.push("null".to_string());
            param_types.push(null_template());
        }
    }

    let (return_type, display_return_type) = if let Some(id) = func.return_type {
        let tir_ty = resolve_display_tir(func_store, id);
        (to_template(&tir_ty, interner), tir_ty.render_with(&vp))
    } else {
        (null_template(), "null".to_string())
    };

    let throws_type = compute_throws_type(db, func_loc, cache, &frame_params, interner);

    crate::RuntimeSignature {
        param_names,
        param_types,
        param_has_default,
        return_type,
        throws_type,
        docstring: func.docstring.clone(),
        display_type_params,
        type_param_names: crate::lower::frame_type_param_names(&frame_params),
        generic_param_bounds: runtime_generic_param_bounds,
        display_param_types,
        display_return_type,
    }
}

use baml_base::Name;
use baml_compiler2_hir::{
    item_data::{function_data, interface_data},
    loc::FunctionLoc,
};
use baml_type::ParamTy;

use crate::{BcuLookup, ModuleInterner, RuntimeLowering, RuntimeSignature};

pub fn function_layout<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
) -> baml_type::CallLayout {
    baml_type::CallLayout::from_modes(
        baml_compiler2_hir_ty::callable::callable_signature(db, func)
            .params
            .iter()
            .map(|param| (param.name.clone(), param.mode)),
    )
}

/// Whether a call of `func` may name it directly. A traced call of an I/O
/// function stays a call through a value, which applies its trace attachment
/// the way the run time does for a function value; the operation's own call
/// carries none. Lowering and the optimizer's value-call rewrite both ask.
pub(crate) fn may_call_directly<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
    has_trace: bool,
) -> bool {
    !(has_trace && crate::is_io_function(db, func))
}

/// The operands of a direct call of `callee` with `type_args`: ahead of
/// `values`, as the call's leading type arguments, or, for an I/O function
/// written in Rust, after them, where its operation reads them. With the
/// call's leading type-argument count. A trace attachment, if any, comes
/// last in `values`; an I/O call carries none.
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
                .is_some_and(|function| crate::is_io_function(lookup.hir_db(), function))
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

pub(crate) fn direct_call_operands_pre(
    interner: &ModuleInterner<'_>,
    callee: &baml_compiler2_borrowck::PreOperand,
    type_args: Vec<baml_compiler2_borrowck::PreOperand>,
    values: Vec<baml_compiler2_borrowck::PreOperand>,
) -> (Vec<baml_compiler2_borrowck::PreOperand>, usize) {
    let io = matches!(
        callee,
        baml_compiler2_borrowck::PreOperand::Constant(crate::Constant::Function(func_id))
            if interner
                .resolve_function_ref(*func_id)
                .is_some_and(|function| crate::is_io_function(interner.hir_db(), function))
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
    let db = lookup.hir_db();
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

/// Build a declared function's run-time signature ([`RuntimeSignature`]): the
/// signature the checker reads ([`function_signature`]), in the form a
/// function object carries, with every `TypeDefId` interned into `interner`.
///
/// [`function_signature`]: baml_compiler2_hir_ty::lower::function_signature
pub(crate) fn build_runtime_signature<'db>(
    db: &'db dyn crate::Db,
    func_loc: FunctionLoc<'db>,
    interner: &mut ModuleInterner<'db>,
) -> RuntimeSignature {
    use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
    use baml_compiler2_hir_ty::{lower, package_interface::reduce_ground_projections};
    use baml_type::Ty;

    // The display fields face a host reading the package as a whole (`baml
    // run --list`), so they are spelled from the package's root namespace —
    // never from the declaring file's, which would mix two viewpoints in one
    // signature. The package is the function's own: a unit cannot know who
    // roots the program.
    let vp = baml_compiler2_hir_ty::render::Viewpoint::user_facing(
        db,
        func_loc.file(db).source_root(db),
    );
    let cache = &RuntimeLowering::of(db, func_loc.file(db).source_root(db));
    let func = function_data(db, func_loc);
    let signature = lower::function_signature(db, func_loc);
    let bounds = lower::function_generic_bounds(db, func_loc);

    // The signature is templated over this function's own callee frame, so a
    // *value* of it reconstructs precisely by substituting the realized args it
    // carries. This is the same layout the body's `TypeArgRef`s and the frames
    // callers seed use.
    let frame = &signature.generic_params;
    let to_template = |ty: &Ty, interner: &mut ModuleInterner<'db>| {
        let template = crate::tir2_to_template(ty, cache, frame);
        interner.intern_template(&template)
    };

    // The frame is an interface's `Self`, the parameters the source writes,
    // and one effect parameter for each callback whose `throws` it omits.
    let interface_self = matches!(method_owner(db, func_loc), Some(MethodOwner::Interface(_)))
        .then(|| {
            frame
                .first()
                .expect("an interface method's frame starts with `Self`")
        });
    let (written, effects) = frame.split_at(frame.len() - func.synthetic_effect_params.len());
    let display_type_params = written[usize::from(interface_self.is_some())..]
        .iter()
        .map(|param| {
            let bounds: Vec<String> = bounds
                .get(param)
                .into_iter()
                .flatten()
                .map(|bound| bound.to_ty().render_with(&vp))
                .collect();
            if bounds.is_empty() {
                param.name().to_string()
            } else {
                format!("{} extends {}", param.name(), bounds.join(" & "))
            }
        })
        .collect();

    // An omitted callback `throws` reads as `never` in a listing. At run time
    // its parameter is open, which a template erases to `unknown`: a contract
    // the host boundary does not enforce.
    let no_effects: rustc_hash::FxHashMap<ParamTy, Ty> = effects
        .iter()
        .map(|effect| (effect.clone(), Ty::Never))
        .collect();
    let display = |ty: &Ty| baml_type::unify::substitute_ty(ty, &no_effects).render_with(&vp);

    let generic_param_bounds = frame
        .iter()
        .map(|param| {
            bounds
                .get(param)
                .into_iter()
                .flatten()
                .map(|bound| crate::RuntimeInterfaceBound {
                    interface: interner.intern_type_def(&bound.name),
                    args: bound
                        .generics
                        .iter()
                        .map(|ty| to_template(&reduce_ground_projections(db, ty), interner))
                        .collect(),
                    assoc: bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| {
                            let ty = reduce_ground_projections(db, ty);
                            (name.clone(), to_template(&ty, interner))
                        })
                        .collect(),
                })
                .collect()
        })
        .collect();

    let mut param_types = Vec::with_capacity(signature.params.len());
    let mut display_param_types = Vec::with_capacity(signature.params.len());
    for (param, written) in signature.params.iter().zip(&func.params) {
        // An interface's bare `self` reads as the interface, which bounds
        // `Self`: any implementor.
        let ty = match interface_self {
            Some(self_param) if written.type_ref.is_none() && param.name.as_str() == "self" => {
                let [interface] = &bounds[self_param][..] else {
                    unreachable!("an interface's `Self` is bounded by that interface alone")
                };
                interface.to_ty()
            }
            _ => reduce_ground_projections(db, &param.ty),
        };
        param_types.push(to_template(&ty, interner));
        display_param_types.push(display(&ty));
    }
    let return_type = reduce_ground_projections(db, &signature.ret);

    RuntimeSignature {
        param_names: signature
            .params
            .iter()
            .map(|param| param.name.to_string())
            .collect(),
        param_types,
        param_has_default: signature
            .params
            .iter()
            .map(|param| param.has_default)
            .collect(),
        param_ownership: signature
            .params
            .iter()
            .map(|param| param.ownership)
            .collect(),
        closure_kind: baml_type::ClosureKind::Shared,
        has_lends: signature.lends.is_some(),
        return_type: to_template(&return_type, interner),
        throws_type: compute_throws_type(db, func_loc, cache, frame, interner),
        docstring: func.docstring.clone(),
        display_type_params,
        type_param_names: crate::lower::frame_type_param_names(frame),
        generic_param_bounds,
        display_param_types,
        display_return_type: display(&return_type),
    }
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

    // A set has no order to write. The order its members iterate in is the
    // session's, so they are written in the package's own.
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

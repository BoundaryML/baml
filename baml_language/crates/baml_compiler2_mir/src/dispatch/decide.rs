use baml_base::Name;
use baml_compiler2_hir::loc::FunctionLoc;
use baml_compiler2_hir_ty::extern_loc::FunctionRef;
use baml_type::{DeclName, ParamTy, Ty};

use crate::{
    BcuLookup, CellId, Constant, DeclRuntimeTy, Declared, MirFunctionBody, Operand, Place,
    RuntimeLowering, TyTemplate, TyTemplateInterface,
};

pub(crate) enum Decision<'db> {
    Stays,
    Direct(Resolved<'db>),
    Split(Vec<Arm<'db>>),
}

pub(crate) struct Resolved<'db> {
    pub(crate) func: FunctionRef<'db>,
    pub(crate) frame: Vec<Ty<DeclName>>,
}

pub(crate) struct Arm<'db> {
    pub(crate) member: Ty<DeclName>,
    pub(crate) decision: Decision<'db>,
}

pub(crate) fn decide<'db>(
    db: &'db dyn crate::Db,
    params: &[ParamTy],
    receiver: &Ty<DeclName>,
    iface_tn: &DeclName,
    iface_args: &[Ty<DeclName>],
    method: &Name,
) -> Decision<'db> {
    let mut members = Vec::new();
    collect_members(receiver, &mut members);
    if let [member] = members.as_slice() {
        return decide_member(db, params, member, iface_tn, iface_args, method);
    }
    if members.contains(&Ty::Unknown) {
        return Decision::Stays;
    }
    let mut arms = Vec::new();
    let mut open = Vec::new();
    for member in members {
        match decide_member(db, params, &member, iface_tn, iface_args, method) {
            Decision::Stays => open.push(member),
            decision => arms.push(Arm { member, decision }),
        }
    }
    if arms.is_empty() {
        return Decision::Stays;
    }
    match open.len() {
        0 => {}
        1 => arms.push(Arm {
            member: open.remove(0),
            decision: Decision::Stays,
        }),
        _ => arms.push(Arm {
            member: Ty::Union(open.into()),
            decision: Decision::Stays,
        }),
    }
    Decision::Split(arms)
}

fn collect_members(ty: &Ty<DeclName>, members: &mut Vec<Ty<DeclName>>) {
    let member = match ty {
        Ty::Union(parts) => {
            for part in parts {
                collect_members(part, members);
            }
            return;
        }
        Ty::Literal(literal, _) => {
            Ty::from_primitive(baml_type::PrimitiveType::from_literal(literal))
        }
        Ty::EnumVariant(head, _) => Ty::Enum(head.clone()),
        other => other.clone(),
    };
    if !members.contains(&member) {
        members.push(member);
    }
}

fn decide_member<'db>(
    db: &'db dyn crate::Db,
    params: &[ParamTy],
    member: &Ty<DeclName>,
    iface_tn: &DeclName,
    iface_args: &[Ty<DeclName>],
    method: &Name,
) -> Decision<'db> {
    if !exact(params, member) {
        return Decision::Stays;
    }
    let generic = has_type_variable(member) || iface_args.iter().any(has_type_variable);
    match resolve_interface_method(db, member, iface_tn, iface_args, method) {
        Some(Selection {
            resolved,
            unbounded_explicit,
            ..
        }) if !generic || unbounded_explicit => Decision::Direct(resolved),
        Some(_) => Decision::Stays,
        None if generic => Decision::Stays,
        None => panic!(
            "internal compiler error: `{member:?}` has exactly one run-time type, but no \
             implementation of `{iface_tn:?}.{method}` is selected for it"
        ),
    }
}

fn has_type_variable(ty: &Ty<DeclName>) -> bool {
    baml_type::contains_ty_where(ty, &|ty| matches!(ty, Ty::TypeVar(_)))
}

fn exact(params: &[ParamTy], member: &Ty<DeclName>) -> bool {
    let exact = match member {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Class(..)
        | Ty::Enum(_)
        | Ty::List(_)
        | Ty::Map { .. } => true,
        Ty::Interface(..)
        | Ty::TypeVar(_)
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Unknown
        | Ty::Function { .. }
        | Ty::Tuple(_)
        | Ty::Future(..)
        | Ty::TypeAlias(_)
        | Ty::Never => false,
        other => panic!("internal compiler error: a dispatch on a value declared `{other:?}`"),
    };
    exact
        && !baml_type::contains_ty_where(
            member,
            &|ty| matches!(ty, Ty::TypeVar(param) if !params.contains(param)),
        )
}

pub(crate) fn structural_default<'db>(
    db: &'db dyn crate::Db,
    ty: &Ty<DeclName>,
    iface_tn: &DeclName,
    method: &Name,
) -> Option<Resolved<'db>> {
    if has_type_variable(ty) {
        return None;
    }
    let selection = resolve_interface_method(db, ty, iface_tn, &[], method)?;
    selection.structural.then_some(selection.resolved)
}

fn resolve_interface_method<'db>(
    db: &'db dyn crate::Db,
    self_ty: &Ty<DeclName>,
    iface_tn: &DeclName,
    iface_args: &[Ty<DeclName>],
    method: &Name,
) -> Option<Selection<'db>> {
    use baml_compiler2_hir_ty::impls::{
        ResolvedImplementation, interface_default_body, resolve_implementation,
    };
    use baml_type::interned::{ClosedTy, InferInterface, Ty as Interned};
    let plain = |ty: &Interned| ClosedTy::try_from(ty).ok().map(|ty| ty.to_plain());
    let receiver = Interned::from_plain(self_ty);
    let interface = InferInterface::new(
        iface_tn.clone(),
        iface_args.iter().map(Interned::from_plain).collect(),
        Box::new([]),
    );
    match resolve_implementation(db, &receiver, &interface)? {
        ResolvedImplementation::Explicit(resolved) => {
            let unbounded_explicit = resolved
                .facts
                .generic_params
                .iter()
                .filter(|(_, bounds)| !bounds.is_empty())
                .all(|(param, _)| {
                    resolved
                        .bindings
                        .get(param)
                        .and_then(plain)
                        .is_some_and(|binding| !has_type_variable(&binding))
                });
            let (func, frame) = resolved.method_with_frame(db, &receiver, method)?;
            let frame = frame.iter().map(plain).collect::<Option<_>>()?;
            Some(Selection {
                resolved: Resolved { func, frame },
                unbounded_explicit,
                structural: false,
            })
        }
        ResolvedImplementation::StructuralDefault(kind) => {
            let resolved = if let Some(native_fn) = kind.native_function_for(method.as_str()) {
                let func = baml_compiler2_hir_ty::callable::lang_function(
                    db,
                    baml_base::LangPackage::Baml,
                    &[],
                    native_fn,
                )?;
                let frame = if kind.native_type_arg_count() == 0 {
                    Vec::new()
                } else {
                    vec![self_ty.clone()]
                };
                Resolved { func, frame }
            } else {
                Resolved {
                    func: interface_default_body(db, iface_tn, method)?,
                    frame: vec![self_ty.clone()],
                }
            };
            Some(Selection {
                resolved,
                unbounded_explicit: false,
                structural: true,
            })
        }
    }
}

struct Selection<'db> {
    resolved: Resolved<'db>,
    unbounded_explicit: bool,
    structural: bool,
}

pub(crate) fn decide_dispatch<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    body: &MirFunctionBody,
    receiver: &Operand,
    iface: &TyTemplateInterface,
    method: &str,
) -> Option<(DeclRuntimeTy, Decision<'db>)> {
    let ty = operand_ty(lookup, body.declared(), receiver)?;
    let decision = decide_through(lookup, params, &Ty::from(ty.clone()), iface, method);
    Some((ty, decision))
}

pub(crate) fn decide_type_keyed<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    self_ty: &TyTemplate,
    iface: &TyTemplateInterface,
    method: &str,
) -> Decision<'db> {
    match frame_ty(lookup, self_ty, params) {
        Some(self_ty) => match decide_through(lookup, params, &self_ty, iface, method) {
            Decision::Split(_) => Decision::Stays,
            decision @ (Decision::Stays | Decision::Direct(_)) => decision,
        },
        None => Decision::Stays,
    }
}

pub(crate) fn decide_found_class<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    class: &TyTemplate,
    iface: &TyTemplateInterface,
    method: &str,
) -> Decision<'db> {
    let implemented = || {
        let class = frame_ty(lookup, class, params)?;
        let iface_name = lookup.resolve_type_def(iface.name)?;
        let iface_args = iface
            .generics
            .iter()
            .map(|arg| frame_ty(lookup, arg, params))
            .collect::<Option<Vec<_>>>()?;
        resolve_interface_method(
            lookup.db(),
            &class,
            &iface_name,
            &iface_args,
            &Name::new(method),
        )
    };
    if implemented().is_none() {
        return Decision::Stays;
    }
    decide_type_keyed(lookup, params, class, iface, method)
}

fn decide_through<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    receiver: &Ty<DeclName>,
    iface: &TyTemplateInterface,
    method: &str,
) -> Decision<'db> {
    let Some(iface_tn) = lookup.resolve_type_def(iface.name) else {
        return Decision::Stays;
    };
    let Some(iface_args) = iface
        .generics
        .iter()
        .map(|arg| frame_ty(lookup, arg, params))
        .collect::<Option<Vec<_>>>()
    else {
        return Decision::Stays;
    };
    decide(
        lookup.db(),
        params,
        receiver,
        &iface_tn,
        &iface_args,
        &Name::new(method),
    )
}

fn frame_ty<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    template: &TyTemplate,
    params: &[ParamTy],
) -> Option<Ty<DeclName>> {
    let mut beyond = false;
    template.for_each_type_arg_ref(&mut |slot| beyond |= slot as usize >= params.len());
    if beyond {
        return None;
    }
    let resolved = lookup.resolve_template(template);
    let slots: Vec<DeclRuntimeTy> = params.iter().cloned().map(DeclRuntimeTy::TypeVar).collect();
    Some(Ty::from(resolved.substitute_symbolic(&slots)))
}

pub(crate) fn operand_ty<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    declared: Declared<'_>,
    operand: &Operand,
) -> Option<DeclRuntimeTy> {
    let db = lookup.db();
    match operand {
        Operand::Copy(place) | Operand::Move(place) => place_ty(lookup, declared, place),
        Operand::Constant(constant) => match constant {
            Constant::Int(_) => Some(DeclRuntimeTy::Int),
            Constant::Bigint(_) => Some(DeclRuntimeTy::Bigint),
            Constant::Float(_) => Some(DeclRuntimeTy::Float),
            Constant::String(_) => Some(DeclRuntimeTy::String),
            Constant::Bool(_) => Some(DeclRuntimeTy::Bool),
            Constant::Null => Some(DeclRuntimeTy::Null),
            Constant::EnumVariant { enum_ref, .. } => {
                Some(DeclRuntimeTy::Enum(lookup.resolve_type_def(*enum_ref)?))
            }
            Constant::GlobalItem(global_id) => {
                let global = lookup.resolve_global(*global_id)?;
                let (ty, package) = match global {
                    baml_compiler2_hir::loc::DeclRef::Source(binding) => (
                        baml_compiler2_hir_ty::globals::global_value_type(db, binding)?,
                        binding.file(db).source_root(db),
                    ),
                    baml_compiler2_hir::loc::DeclRef::External(binding) => (
                        baml_compiler2_hir_ty::extern_loc::extern_let_row(db, binding)
                            .ty
                            .clone(),
                        binding.head(db).root(),
                    ),
                };
                Some(RuntimeLowering::of(db, package).convert(&ty))
            }
            Constant::OmittedArg
            | Constant::Function(_)
            | Constant::GenericFunction { .. }
            | Constant::GlobalInitializer(_) => None,
        },
    }
}

pub(crate) fn place_ty<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    declared: Declared<'_>,
    place: &Place,
) -> Option<DeclRuntimeTy> {
    use baml_compiler2_hir_ty::layout;
    let db = lookup.db();
    match place {
        Place::Local(local) | Place::Deref(CellId::Local(local)) => {
            Some(lookup.resolve_runtime_ty(&declared.locals[local.0].ty))
        }
        Place::Deref(CellId::Capture(capture)) => declared
            .captures
            .get(*capture)?
            .as_ref()
            .map(|ty| lookup.resolve_runtime_ty(ty)),
        Place::Capture(_) => None,
        Place::Index { base, .. } => {
            let element = |container: &DeclRuntimeTy| match container {
                DeclRuntimeTy::List(element) => Some((**element).clone()),
                DeclRuntimeTy::Map { value, .. } => Some((**value).clone()),
                DeclRuntimeTy::Uint8Array => Some(DeclRuntimeTy::Int),
                _ => None,
            };
            match place_ty(lookup, declared, base)? {
                DeclRuntimeTy::Union(containers) => {
                    let elements: Option<Vec<_>> = containers.iter().map(element).collect();
                    let facts = baml_compiler2_hir_ty::facts::Facts::new(db, lookup.root());
                    Some(crate::ir::union_of(&facts, elements?))
                }
                container => element(&container),
            }
        }
        Place::Field { base, field } => match place_ty(lookup, declared, base)?.strip_null() {
            DeclRuntimeTy::Tuple(elements) => elements.get(*field).cloned(),
            DeclRuntimeTy::Class(head, args) => {
                let class = layout::class_ref_of(db, &head)?;
                let (_, declared) = layout::class_fields(db, class).into_iter().nth(*field)?;
                let generics = layout::class_generic_params(db, class);
                let through_parameter = baml_type::contains_ty_where(
                    &declared,
                    &|ty| matches!(ty, Ty::TypeVar(param) if generics.contains(param)),
                );
                let aliases = &crate::resolved_aliases_for_package(db, head.root()).0;
                if !through_parameter {
                    return baml_type::lower_to_runtime(&declared, aliases).ok();
                }
                if args.len() != generics.len() {
                    return None;
                }
                let bindings = baml_type::unify::bind_type_vars(
                    &generics,
                    &args.iter().map(Ty::from).collect::<Vec<_>>(),
                );
                baml_type::lower_to_runtime(
                    &baml_type::unify::substitute_ty(&declared, &bindings),
                    aliases,
                )
                .ok()
            }
            _ => None,
        },
    }
}

pub(crate) fn frame_params(db: &dyn crate::Db, root: Option<FunctionLoc<'_>>) -> Vec<ParamTy> {
    root.map_or_else(Vec::new, |root| {
        baml_type::RuntimeGenericLayout::new(&baml_compiler2_hir_ty::lower::function_generic_frame(
            db, root,
        ))
        .params()
        .to_vec()
    })
}

use std::borrow::Cow;

use baml_base::Name;
pub use baml_bcu::{ExternalCallTarget, ExternalLinkability};
use baml_compiler2_hir::loc::{DeclRef, FunctionLoc};
use baml_type::{DeclName, ParamTy};

use crate::extern_loc::{
    ExternFunctionLoc, ExternRowAddr, FunctionRef, extern_function_row, extern_owner_generics,
    extern_signature_ty,
};

#[derive(Debug, Clone, PartialEq)]
pub struct CallableThrows(pub baml_type::Ty);

fn callable_throws_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: FunctionLoc<'db>,
) -> CallableThrows {
    CallableThrows(baml_type::Ty::Never)
}

#[salsa::tracked(returns(clone), cycle_initial = callable_throws_cycle_initial)]
pub fn callable_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> CallableThrows {
    if let Some(seeds) = db.seeded_callable_throws() {
        let by_file = seeds.by_file(db);
        if !by_file.is_empty() {
            let file = function.file(db);
            if let Some(ty) = by_file
                .get(&file)
                .and_then(|by_id| by_id.get(&function.id(db).as_u32()))
            {
                let root = baml_compiler2_hir::file_package::file_package(db, file).root;
                if let Ok(ty) = ty.try_map_heads::<_, (), _>(&mut |name| {
                    baml_compiler2_hir::package::resolve_located(db, root, name).ok_or(())
                }) {
                    return CallableThrows(ty);
                }
            }
        }
    }
    if crate::lower::signature_is_interface_contract(db, function) {
        return CallableThrows(
            crate::lower::function_signature(db, function)
                .throws
                .clone(),
        );
    }
    if let crate::lower::DeclaredThrows::Closed(declared) =
        crate::lower::declared_throws(db, function)
    {
        return CallableThrows(declared.clone());
    }
    let result = crate::infer::infer_body(
        db,
        baml_compiler2_hir::body::BodyOwnerId::Function(function),
    );
    CallableThrows(result.throws.clone())
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignatureTy {
    pub params: Vec<baml_type::FunctionParamTy>,
    pub return_type: baml_type::Ty,
    pub generic_params: Vec<baml_type::ParamTy>,
    pub builtin_kind: Option<baml_compiler2_ast::BuiltinKind>,
}

fn enclosing_param_count<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> usize {
    use baml_compiler2_hir::item_data::MethodOwner;
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => crate::lower::class_generic_frame(db, class).len(),
        Some(MethodOwner::Interface(iface)) => crate::lower::interface_frame(db, iface).len(),
        Some(MethodOwner::Impl(imp)) => crate::lower::impl_frame(db, imp).len(),
        None => 0,
    }
}

fn function_signature_ty_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: FunctionLoc<'db>,
) -> FunctionSignatureTy {
    FunctionSignatureTy {
        params: Vec::new(),
        return_type: baml_type::Ty::error(),
        generic_params: Vec::new(),
        builtin_kind: None,
    }
}

#[salsa::tracked(returns(ref), cycle_initial = function_signature_ty_cycle_initial)]
pub fn function_signature_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FunctionSignatureTy {
    let sig = crate::lower::function_signature(db, function);
    let enclosing = enclosing_param_count(db, function);
    let params = sig
        .params
        .iter()
        .map(|param| baml_type::FunctionParamTy {
            name: Some(param.name.clone()),
            ty: param.ty.clone(),
            mode: if param.has_default {
                baml_type::FunctionParamMode::Optional
            } else {
                baml_type::FunctionParamMode::Required
            },
        })
        .collect();
    let builtin_kind = match baml_compiler2_hir::body::function_body(db, function).as_ref() {
        baml_compiler2_hir::body::FunctionBody::Builtin(kind) => Some(*kind),
        baml_compiler2_hir::body::FunctionBody::Expr(_)
        | baml_compiler2_hir::body::FunctionBody::Missing => None,
    };
    let return_type = sig.ret.clone();
    FunctionSignatureTy {
        params,
        return_type,
        generic_params: sig.generic_params[enclosing.min(sig.generic_params.len())..].to_vec(),
        builtin_kind,
    }
}

pub fn callable_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> &'db FunctionSignatureTy {
    match callable {
        DeclRef::Source(function) => function_signature_ty(db, function),
        DeclRef::External(function) => extern_signature_ty(db, function),
    }
}

pub fn callable_throws_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> &'db baml_type::Ty {
    match callable {
        DeclRef::Source(function) => &crate::lower::function_signature(db, function).throws,
        DeclRef::External(function) => &extern_function_row(db, function).callable_throws,
    }
}

pub fn callable_takes_self(db: &dyn baml_compiler2_hir::Db, callable: FunctionRef<'_>) -> bool {
    callable_signature(db, callable)
        .params
        .first()
        .and_then(|param| param.name.as_ref())
        .is_some_and(|name| name.as_str() == "self")
}

pub fn lang_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::LangPackage,
    namespace: &[&str],
    name: &str,
) -> Option<FunctionRef<'db>> {
    use baml_compiler2_hir::contributions::Definition;

    let root = baml_compiler2_hir::package::lang_roots(db).get(package)?;
    let namespace: Vec<Name> = namespace.iter().copied().map(Name::new).collect();
    let name = Name::new(name);
    if baml_compiler2_hir::package::is_served_from_interface(db, root) {
        return crate::extern_loc::extern_function_named(db, root, &namespace, &name)
            .map(DeclRef::External);
    }
    match baml_compiler2_hir::package::package_items(db, root).lookup_value(&namespace, &name)? {
        Definition::Function(function) => Some(DeclRef::Source(function)),
        Definition::Class(_)
        | Definition::Enum(_)
        | Definition::Interface(_)
        | Definition::TypeAlias(_)
        | Definition::Let(_) => None,
    }
}

pub fn lang_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::LangPackage,
    class: &str,
    method: &str,
) -> Option<FunctionRef<'db>> {
    let root = baml_compiler2_hir::package::lang_roots(db).get(package)?;
    let method = Name::new(method);
    if baml_compiler2_hir::package::is_served_from_interface(db, root) {
        let head = baml_type::DeclName::in_root(root, Vec::new(), Name::new(class));
        return crate::extern_loc::extern_class_method(db, &head, &method).map(DeclRef::External);
    }
    let baml_compiler2_hir::contributions::Definition::Class(class) =
        baml_compiler2_hir::package::package_items(db, root).lookup_type(&[], &Name::new(class))?
    else {
        return None;
    };
    baml_compiler2_hir::item_data::class_data(db, class)
        .methods
        .iter()
        .copied()
        .find(|&candidate| {
            baml_compiler2_hir::item_data::function_data(db, candidate).name == method
        })
        .map(DeclRef::Source)
}

pub fn callable_display_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> &'db Name {
    match callable {
        DeclRef::Source(function) => {
            &baml_compiler2_hir::item_data::function_data(db, function).name
        }
        DeclRef::External(function) => &extern_function_row(db, function).name,
    }
}

pub fn callable_user_generic_params(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> Vec<(ParamTy, Vec<baml_type::Interface>)> {
    let own: Vec<(ParamTy, Vec<baml_type::Interface>)> = match callable {
        DeclRef::Source(function) => {
            let bounds = crate::lower::function_generic_bounds(db, function);
            function_signature_ty(db, function)
                .generic_params
                .iter()
                .map(|param| {
                    (
                        param.clone(),
                        bounds.get(param).cloned().unwrap_or_default(),
                    )
                })
                .collect()
        }
        DeclRef::External(function) => {
            let row = extern_function_row(db, function);
            row.generic_params
                .iter()
                .cloned()
                .zip(row.generic_param_bounds.iter().cloned())
                .collect()
        }
    };
    own.into_iter()
        .filter(|(param, _)| !baml_type::is_synthetic_effect_param(param.name()))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallableFrame<'db> {
    pub params: Cow<'db, [ParamTy]>,
    pub bounds: Cow<'db, [Vec<baml_type::Interface>]>,
    pub own_start: usize,
}

pub fn callable_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> CallableFrame<'db> {
    match callable {
        DeclRef::Source(function) => {
            let params = crate::lower::function_generic_frame(db, function);
            let bounds = crate::package_interface::plain_bounds(
                &params,
                &crate::lower::function_generic_bounds(db, function),
            );
            let own = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
            let own = own.user_generic_params.len() + own.synthetic_effect_params.len();
            debug_assert!(own <= params.len());
            CallableFrame {
                own_start: params.len() - own,
                params: Cow::Owned(params),
                bounds: Cow::Owned(bounds),
            }
        }
        DeclRef::External(function) => {
            let (owner_params, owner_bounds) = extern_owner_generics(db, function);
            let row = extern_function_row(db, function);
            CallableFrame {
                own_start: owner_params.len(),
                params: concat_frame(owner_params, &row.generic_params),
                bounds: concat_frame(owner_bounds, &row.generic_param_bounds),
            }
        }
    }
}

fn concat_frame<'db, T: Clone>(owner: Cow<'db, [T]>, own: &'db [T]) -> Cow<'db, [T]> {
    match (owner.is_empty(), own.is_empty()) {
        (_, true) => owner,
        (true, false) => Cow::Borrowed(own),
        (false, false) => {
            let mut frame = owner.into_owned();
            frame.extend(own.iter().cloned());
            Cow::Owned(frame)
        }
    }
}

pub fn instantiate_callable_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
    instantiation: &[baml_type::interned::Ty],
) -> baml_type::interned::Ty {
    use baml_type::interned::{InferFunctionParamTy, InferTy, Ty};
    let signature = callable_signature(db, callable);
    let substitute =
        |ty: &baml_type::Ty| crate::lower::substitute_params(&Ty::from_plain(ty), instantiation);
    let params: Box<[InferFunctionParamTy]> = signature
        .params
        .iter()
        .map(|param| InferFunctionParamTy {
            name: param.name.clone(),
            ty: substitute(&param.ty),
            mode: param.mode,
        })
        .collect();
    Ty::intern(InferTy::Function {
        params,
        ret: substitute(&signature.return_type),
        throws: substitute(callable_throws_of(db, callable)),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfDispatch {
    OnParam(usize),
    NoSelfParam,
    Breaks(crate::diagnostics::SelfCallPosition),
}

pub fn callable_self_dispatch(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> SelfDispatch {
    use crate::diagnostics::SelfCallPosition;
    let signature = callable_signature(db, callable);
    let self_occurs = |ty: &baml_type::Ty, top_ok: bool| {
        crate::method_resolution::self_occurs(&baml_type::interned::Ty::from_plain(ty), top_ok)
    };
    let bare_self = |ty: &baml_type::Ty| {
        matches!(
            baml_type::interned::Ty::from_plain(ty).kind(),
            baml_type::interned::InferTy::TypeVar(param)
                if param.index() == 0 && param.as_str() == "Self"
        )
    };
    let mut dispatch_params = signature
        .params
        .iter()
        .enumerate()
        .filter(|(_, param)| bare_self(&param.ty))
        .map(|(index, _)| index);
    let first = dispatch_params.next();
    let second = dispatch_params.next();
    let other_param_mentions_self = signature
        .params
        .iter()
        .enumerate()
        .any(|(index, param)| Some(index) != first && self_occurs(&param.ty, false));
    if second.is_some() || other_param_mentions_self {
        return SelfDispatch::Breaks(SelfCallPosition::Parameter);
    }
    if let Some(index) = first
        && matches!(
            signature.params[index].mode,
            baml_type::FunctionParamMode::Optional
        )
    {
        return SelfDispatch::Breaks(SelfCallPosition::OptionalParameter);
    }
    if self_occurs(&signature.return_type, true)
        || self_occurs(callable_throws_of(db, callable), true)
    {
        return SelfDispatch::Breaks(SelfCallPosition::NestedInReturn);
    }
    first.map_or(SelfDispatch::NoSelfParam, SelfDispatch::OnParam)
}

pub fn callable_breaks_one_self(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> bool {
    matches!(
        callable_self_dispatch(db, callable),
        SelfDispatch::Breaks(_)
    )
}

pub fn callable_owner_type(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> Option<DeclName> {
    use baml_compiler2_hir::item_data::MethodOwner;
    match callable {
        DeclRef::Source(function) => {
            match baml_compiler2_hir::item_data::method_owner(db, function)? {
                MethodOwner::Class(class) => Some(crate::lower::class_qualified_name(db, class)),
                MethodOwner::Interface(interface) => {
                    Some(crate::lower::interface_qualified_name(db, interface))
                }
                MethodOwner::Impl(block) => Some(
                    crate::impls::impl_facts(db, block)
                        .resolved()?
                        .interface
                        .name
                        .clone(),
                ),
            }
        }
        DeclRef::External(function) => match function.addr(db) {
            ExternRowAddr::Declared(ExternalCallTarget::Free { .. }) => None,
            ExternRowAddr::Declared(ExternalCallTarget::Method { class, .. }) => {
                Some(class.clone())
            }
            ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, .. }) => {
                Some(interface.clone())
            }
            ExternRowAddr::ImplProvided { identity, .. } => Some(identity.interface.clone()),
        },
    }
}

impl<'db> From<ExternFunctionLoc<'db>> for FunctionRef<'db> {
    fn from(function: ExternFunctionLoc<'db>) -> Self {
        DeclRef::External(function)
    }
}

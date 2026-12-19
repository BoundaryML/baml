mod impl_rules;

use baml_base::{Literal, Name};
use baml_compiler2_hir::contributions::Definition;
use baml_type::{
    DeclName, ParamTy, Ty,
    normalize::TypeContext as _,
    pattern_overlap::TypeVarBoundsMap,
    unify::{AliasEquivCtx, TypeBindings, contains_bound_typevar},
};
pub use impl_rules::*;
use rustc_hash::FxHashSet;

pub use crate::coherence::{CoherenceViolation, package_coherence_diagnostics};
use crate::{diagnostics::TirTypeError, lower::qualify_def};

pub type AssociatedBindings = Vec<(Name, Ty)>;
pub type InterfaceClosureEntry<'db> = (
    baml_compiler2_hir::loc::InterfaceLoc<'db>,
    Vec<Ty>,
    AssociatedBindings,
);
type InterfaceClosureQueueEntry<'db> = (
    baml_compiler2_hir::loc::InterfaceLoc<'db>,
    Vec<Ty>,
    AssociatedBindings,
    FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>>,
);

pub(crate) struct LowerScope<'a, 'db> {
    pub db: &'db dyn baml_compiler2_hir::Db,
    pub package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    pub ns_context: &'a [Name],
    pub generic_params: &'a [ParamTy],
    pub bounds: &'a TypeVarBoundsMap,
    pub self_ty: Option<Ty>,
}

fn scope_ctx<'db>(scope: &LowerScope<'_, 'db>) -> crate::lower::LowerCtx<'db> {
    crate::lower::lower_ctx_for_package(scope.db, scope.package_items, scope.ns_context.to_vec())
        .with_frame(scope.generic_params.to_vec())
        .with_bounds(scope.bounds.clone())
        .with_self_ty(scope.self_ty.clone())
}

pub(crate) fn lower_ref_in(
    scope: &LowerScope<'_, '_>,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    diags: &mut Vec<TirTypeError>,
) -> Ty {
    lower_ref_in_at(
        scope,
        store,
        id,
        crate::lower::TypePosition::Existential,
        diags,
    )
}

pub(crate) fn lower_ref_in_at(
    scope: &LowerScope<'_, '_>,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    position: crate::lower::TypePosition,
    diags: &mut Vec<TirTypeError>,
) -> Ty {
    let ctx = scope_ctx(scope);
    let (lowered, lowering_diagnostics) =
        ctx.lower_type_ref_at_with_diagnostics(store, id, position);
    diags.extend(
        lowering_diagnostics
            .into_iter()
            .map(|diag| crate::lower::lowering_diag_error(&diag.kind)),
    );
    crate::lower::reject_holes(&lowered)
}

pub(crate) fn lower_expr_in_at(
    scope: &LowerScope<'_, '_>,
    expr: &baml_compiler2_ast::TypeExpr,
    position: crate::lower::TypePosition,
    diags: &mut Vec<TirTypeError>,
) -> Ty {
    let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
    let id = builder.lower(expr);
    let (store, _spans) = builder.finish();
    lower_ref_in_at(scope, &store, id, position, diags)
}

pub(crate) fn interface_self_param(
    db: &dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
) -> ParamTy {
    crate::lower::interface_frame(db, iface_loc)
        .first()
        .cloned()
        .expect("interface frame starts with Self")
}

pub(crate) fn collapse_self_assoc_projections(
    ty: &Ty,
    self_tys: &[&Ty],
    iface: Option<&DeclName>,
    iface_args: &[Ty],
    pins: &[(Name, Ty)],
) -> Ty {
    let Some(iface) = iface else {
        return ty.clone();
    };
    if pins.is_empty() {
        return ty.clone();
    }
    baml_type::unify::rewrite_ty(ty, &mut |node| {
        if let Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } = node
            && &interface.name == iface
            && interface.generics.len() == iface_args.len()
            && interface.generics.iter().eq(iface_args)
            && self_tys.iter().any(|s| *s == base.as_ref())
            && let Some((_, pin)) = pins.iter().find(|(name, _)| name == member)
        {
            Some(pin.clone())
        } else {
            None
        }
    })
}

fn identity_bindings(generic_params: &[ParamTy]) -> TypeBindings {
    generic_params
        .iter()
        .map(|param| (param.clone(), Ty::TypeVar(param.clone())))
        .collect()
}

pub(crate) fn append_params(parent: &[ParamTy], names: &[Name]) -> Vec<ParamTy> {
    let mut params = parent.to_vec();
    ParamTy::extend_frame(&mut params, names);
    params
}

pub fn interface_declared_param_bounds(
    db: &dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
) -> TypeVarBoundsMap {
    let data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let frame = crate::lower::interface_frame(db, iface_loc);
    let declared = crate::lower::interface_declared_params(db, iface_loc);
    let ctx = crate::lower::lower_ctx_for_file(db, iface_loc.file(db))
        .with_frame(frame)
        .with_bounds(crate::lower::interface_scope_bounds(db, iface_loc));
    let mut bounds = TypeVarBoundsMap::default();
    for (param, declared) in declared.iter().zip(data.generic_params.iter()) {
        let constraints: Vec<_> = declared
            .bounds
            .iter()
            .filter_map(|&id| {
                crate::lower::reject_holes(&ctx.lower_type_ref_at(
                    &data.type_refs,
                    id,
                    crate::lower::TypePosition::ConstraintHead,
                ))
                .as_interface()
            })
            .collect();
        if !constraints.is_empty() {
            bounds.insert(param.clone(), constraints);
        }
    }
    bounds
}

#[salsa::tracked(returns(ref))]
pub fn package_resolved_aliases(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> std::collections::HashMap<DeclName, Ty> {
    let mut aliases = std::collections::HashMap::new();
    let mut packages = vec![pkg_id];
    packages.extend(baml_compiler2_hir::package::package_dependency_closure(
        db, pkg_id,
    ));
    for pkg in packages {
        package_declared_aliases(db, pkg, &mut aliases);
    }
    aliases
}

pub(crate) fn package_declared_aliases(
    db: &dyn baml_compiler2_hir::Db,
    pkg: baml_base::SourceRoot,
    out: &mut std::collections::HashMap<DeclName, Ty>,
) {
    for alias in crate::layout::package_aliases(db, pkg) {
        if crate::layout::alias_generic_params(db, alias).is_empty() {
            out.entry(crate::layout::alias_head(db, alias))
                .or_insert_with(|| crate::layout::alias_value(db, alias));
        }
    }
}

#[salsa::tracked(returns(ref))]
pub fn package_resolved_generic_aliases(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> std::collections::HashMap<DeclName, (Vec<ParamTy>, Ty)> {
    let mut aliases = std::collections::HashMap::new();
    let mut packages = vec![pkg_id];
    packages.extend(baml_compiler2_hir::package::package_dependency_closure(
        db, pkg_id,
    ));
    for pkg in packages {
        for alias in crate::layout::package_aliases(db, pkg) {
            let params = crate::layout::alias_generic_params(db, alias);
            if !params.is_empty() {
                aliases
                    .entry(crate::layout::alias_head(db, alias))
                    .or_insert_with(|| (params, crate::layout::alias_value(db, alias)));
            }
        }
    }
    aliases
}

#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedAliasMap {
    pub aliases: std::collections::HashMap<DeclName, Ty>,
    pub generic_aliases: std::collections::HashMap<DeclName, (Vec<ParamTy>, Ty)>,
}

impl baml_type::unify::AliasMap for NormalizedAliasMap {
    fn get(&self, name: &DeclName) -> Option<&Ty> {
        self.aliases.get(name)
    }

    fn get_generic(&self, name: &DeclName) -> Option<(&[ParamTy], &Ty)> {
        self.generic_aliases
            .get(name)
            .map(|(params, body)| (params.as_slice(), body))
    }
}

pub fn enum_variant_names(
    db: &dyn baml_compiler2_hir::Db,
    enum_qtn: &DeclName,
) -> Option<Vec<Name>> {
    crate::facts::uncached_enum_variants(db, enum_qtn)
}

#[salsa::tracked(returns(ref))]
pub fn normalized_alias_map(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> NormalizedAliasMap {
    let mut aliases = package_resolved_aliases(db, pkg_id).clone();
    let mut generic_aliases = package_resolved_generic_aliases(db, pkg_id).clone();
    let enum_variants = |qtn: &DeclName| enum_variant_names(db, qtn);
    for body in aliases.values_mut() {
        *body = baml_type::unify::nf(body, &enum_variants);
    }
    for (_, body) in generic_aliases.values_mut() {
        *body = baml_type::unify::nf(body, &enum_variants);
    }
    NormalizedAliasMap {
        aliases,
        generic_aliases,
    }
}

struct InterfaceTypeAssocLowering<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    iface: &'a baml_compiler2_hir::item_data::InterfaceData<'db>,
    interface_args: &'a [Ty],
    explicit_associated_bindings: &'a [baml_compiler2_hir::type_ref::AssociatedTypeBindingRef],
    binding_type_refs: &'a baml_compiler2_hir::type_ref::TypeRefStore,
    binding_pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    binding_namespace_path: &'a [Name],
    outer_bindings: &'a TypeBindings,
    self_bound: Option<baml_type::Interface>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterfaceImplOrigin {
    InBodyClass { class_qtn: DeclName },
    OutOfBody,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInterface<'db> {
    pub loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    pub qtn: DeclName,
}

pub fn normalized_arg_implements_bound(
    ctx: &impl baml_type::normalize::TypeContext,
    arg: &Ty,
    bound: &baml_type::Interface,
) -> bool {
    let carried_bounds = match arg {
        Ty::Error => return true,
        Ty::TypeVar(name) => ctx.type_var_bound(name),
        Ty::AssociatedTypeProjection {
            interface, member, ..
        } => ctx.associated_type_bound(interface, member.clone()),
        _ => return ctx.implements_interface(arg, bound),
    };
    carried_bounds.iter().any(|have| {
        carried_bound_satisfies(ctx, have, bound) || ctx.interface_requires(have, bound)
    }) || ctx.implements_interface(arg, bound)
}

pub(crate) fn carried_bound_satisfies(
    ctx: &impl baml_type::normalize::TypeContext,
    have: &baml_type::Interface,
    bound: &baml_type::Interface,
) -> bool {
    have.name == bound.name
        && have.generics.len() == bound.generics.len()
        && have
            .generics
            .iter()
            .zip(&bound.generics)
            .all(|(h, b)| ctx.equivalent(h, b))
        && bound.associated_types.iter().all(|(bound_name, bound_ty)| {
            have.associated_types.iter().any(|(have_name, have_ty)| {
                have_name == bound_name && ctx.equivalent(have_ty, bound_ty)
            })
        })
}

#[allow(clippy::too_many_arguments)]
fn lower_interface_associated_bindings<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    iface: &baml_compiler2_hir::item_data::InterfaceData<'db>,
    interface_args: &[Ty],
    self_ty: &Ty,
    binding_type_refs: &baml_compiler2_hir::type_ref::TypeRefStore,
    block_associated_bindings: &[baml_compiler2_hir::item_data::AssociatedTypeBindingData],
    binding_pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    binding_namespace_path: &[Name],
    generic_params: &[ParamTy],
    caller_bounds: &TypeVarBoundsMap,
    diagnostics: &mut Vec<TirTypeError>,
) -> Vec<(Name, Ty)> {
    let frame = crate::lower::interface_frame(db, iface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    let iface_params = crate::lower::interface_declared_params(db, iface_loc);
    let iface_qtn = interface_loc_qtn(db, iface_loc);
    let mut value_scope = generic_params.to_vec();
    value_scope.push(self_param.clone());
    let mut value_bindings: TypeBindings = identity_bindings(generic_params);
    value_bindings.insert(self_param.clone(), self_ty.clone());
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();
    let default_bindings = baml_type::unify::bind_type_vars(&iface_params, interface_args);
    let self_var = Ty::TypeVar(self_param.clone());

    iface
        .associated_types
        .iter()
        .filter_map(|assoc| {
            let ty = if let Some(binding) = block_associated_bindings
                .iter()
                .find(|binding| binding.name == assoc.name)
                && let Some(type_ref) = binding.type_ref
            {
                let mut bounds = caller_bounds.clone();
                if let Some(qtn) = &iface_qtn {
                    bounds.insert(
                        self_param.clone(),
                        vec![baml_type::Interface::new(
                            qtn.clone(),
                            interface_args.into(),
                            resolved_pins.clone().into(),
                        )],
                    );
                }
                baml_type::unify::substitute_ty(
                    &lower_ref_in(
                        &LowerScope {
                            db,
                            package_items: binding_pkg_items,
                            ns_context: binding_namespace_path,
                            generic_params: &value_scope,
                            bounds: &bounds,
                            self_ty: Some(Ty::TypeVar(self_param.clone())),
                        },
                        binding_type_refs,
                        type_ref,
                        diagnostics,
                    ),
                    &value_bindings,
                )
            } else {
                let (default, _diags) =
                    interface_associated_type_default(db, iface_loc, assoc.name.clone())?;
                let realized = realize_associated_default(
                    &default,
                    &iface_params,
                    interface_args,
                    &self_param,
                    self_ty,
                );
                baml_type::unify::substitute_ty(&realized, &default_bindings)
            };
            let ty = collapse_self_assoc_projections(
                &ty,
                &[&self_var, self_ty],
                iface_qtn.as_ref(),
                interface_args,
                &resolved_pins,
            );
            resolved_pins.push((assoc.name.clone(), ty.clone()));
            Some((assoc.name.clone(), ty))
        })
        .collect()
}

pub(crate) fn complete_interface_associated_bindings_from_tys<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    iface: &baml_compiler2_hir::item_data::InterfaceData<'db>,
    interface_args: &[Ty],
    associated_bindings: &[(Name, Ty)],
    fill_defaults: bool,
) -> Vec<(Name, Ty)> {
    let frame = crate::lower::interface_frame(db, iface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    let iface_params = crate::lower::interface_declared_params(db, iface_loc);
    let iface_qtn = interface_loc_qtn(db, iface_loc);
    let bindings = baml_type::unify::bind_type_vars(&iface_params, interface_args);
    let self_var = Ty::TypeVar(self_param.clone());
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();

    iface
        .associated_types
        .iter()
        .filter_map(|assoc| {
            if let Some((_, ty)) = associated_bindings
                .iter()
                .find(|(name, _)| name == &assoc.name)
            {
                let ty = baml_type::unify::substitute_ty(ty, &bindings);
                let ty = collapse_self_assoc_projections(
                    &ty,
                    &[&self_var],
                    iface_qtn.as_ref(),
                    interface_args,
                    &resolved_pins,
                );
                resolved_pins.push((assoc.name.clone(), ty.clone()));
                return Some((assoc.name.clone(), ty));
            }
            if !fill_defaults {
                return None;
            }
            let (default, _diags) =
                interface_associated_type_default(db, iface_loc, assoc.name.clone())?;
            let self_ty = Ty::Interface(
                iface_qtn.clone()?,
                interface_args.into(),
                resolved_pins.clone().into(),
            );
            let realized = realize_associated_default(
                &default,
                &iface_params,
                interface_args,
                &self_param,
                &self_ty,
            );
            let ty = baml_type::unify::substitute_ty(&realized, &bindings);
            let ty = collapse_self_assoc_projections(
                &ty,
                &[&self_var, &self_ty],
                iface_qtn.as_ref(),
                interface_args,
                &resolved_pins,
            );
            resolved_pins.push((assoc.name.clone(), ty.clone()));
            Some((assoc.name.clone(), ty))
        })
        .collect()
}

struct InterfaceDeclScope<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns: Vec<Name>,
    generics: Vec<ParamTy>,
    bounds: TypeVarBoundsMap,
    self_param: ParamTy,
}

impl<'db> InterfaceDeclScope<'db> {
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    ) -> Self {
        let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
        let pkg_info = baml_compiler2_hir::file_package::file_package(db, iface_loc.file(db));
        let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);

        let generics = {
            let frame = crate::lower::interface_frame(db, iface_loc);
            let declared_len = crate::lower::interface_declared_params(db, iface_loc).len();
            frame[..=declared_len].to_vec()
        };
        let self_param = generics
            .first()
            .cloned()
            .expect("interface frame starts with Self");
        let self_constraint = baml_type::Interface::new(
            qualify_def(db, Definition::Interface(iface_loc), &iface.name),
            generics[1..]
                .iter()
                .map(|p| Ty::TypeVar(p.clone()))
                .collect(),
            Box::new([]),
        );
        let mut bounds = interface_declared_param_bounds(db, iface_loc);
        bounds.insert(self_param.clone(), vec![self_constraint]);

        Self {
            db,
            pkg_items,
            ns: pkg_info.namespace_path,
            generics,
            bounds,
            self_param,
        }
    }

    fn ctx(&self) -> LowerScope<'_, 'db> {
        self.ctx_with(&self.generics, &self.bounds)
    }

    fn ctx_with<'a>(
        &'a self,
        generics: &'a [ParamTy],
        bounds: &'a TypeVarBoundsMap,
    ) -> LowerScope<'a, 'db> {
        LowerScope {
            db: self.db,
            package_items: self.pkg_items,
            ns_context: &self.ns,
            generic_params: generics,
            bounds,
            self_ty: Some(Ty::TypeVar(self.self_param.clone())),
        }
    }
}

#[allow(clippy::needless_pass_by_value)]
#[salsa::tracked(returns(clone))]
pub fn interface_associated_type_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    name: Name,
) -> Option<(Ty, Vec<TirTypeError>)> {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let assoc = iface.associated_types.iter().find(|a| a.name == name)?;
    let default = assoc.default?;

    let scope = InterfaceDeclScope::new(db, iface_loc);
    let mut diagnostics = Vec::new();
    let lowered = lower_ref_in(&scope.ctx(), &iface.type_refs, default, &mut diagnostics);
    Some((lowered, diagnostics))
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedInterfaceFields {
    pub fields: Vec<(Name, Ty)>,
    pub diagnostics: Vec<(TirTypeError, text_size::TextRange)>,
}

#[salsa::tracked(returns(ref))]
pub fn resolve_interface_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> ResolvedInterfaceFields {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let iface_spans = baml_compiler2_hir::item_data::interface_source_map(db, iface_loc);
    let scope = InterfaceDeclScope::new(db, iface_loc);

    let mut fields = Vec::new();
    let mut diagnostics = Vec::new();
    for field in &iface.fields {
        let mut field_diags = Vec::new();
        let ty = lower_ref_in(
            &scope.ctx(),
            &iface.type_refs,
            field.type_ref,
            &mut field_diags,
        );
        let span = iface_spans.type_refs.span(field.type_ref);
        diagnostics.extend(field_diags.into_iter().map(|d| (d, span)));
        fields.push((field.name.clone(), ty));
    }

    ResolvedInterfaceFields {
        fields,
        diagnostics,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedInterfaceMethod {
    pub name: Name,
    pub function_ty: Ty,
    pub generic_params: Vec<(ParamTy, Vec<baml_type::Interface>)>,
    pub diagnostics: Vec<TirTypeError>,
}

#[salsa::tracked(returns(ref))]
pub fn resolve_interface_required_methods<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<ResolvedInterfaceMethod> {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let scope = InterfaceDeclScope::new(db, iface_loc);

    iface
        .required_methods
        .iter()
        .map(|sig| {
            let mut diagnostics = Vec::new();
            let spec = InterfaceMethodSpec::from_required(iface, sig);

            let method_generics = append_params(&scope.generics, &spec.generic_param_names());
            let own_params = &method_generics[scope.generics.len()..];
            let bounds = crate::lower::lower_generic_bounds_fixpoint(
                db,
                iface_loc.file(db),
                &method_generics,
                own_params,
                spec.generic_bounds(),
                spec.bound_store(),
                scope.bounds.clone(),
            );
            let mut generic_params = Vec::new();
            for (param, data) in own_params.iter().zip(spec.generic_bounds()) {
                let ifaces = lower_generic_param_interface_bounds(
                    db,
                    spec.bound_store(),
                    &data.bounds,
                    scope.pkg_items,
                    &scope.ns,
                    &method_generics,
                    &bounds,
                    &mut diagnostics,
                );
                generic_params.push((param.clone(), ifaces));
            }

            let function_ty =
                spec.to_function_ty(&scope.ctx_with(&method_generics, &bounds), &mut diagnostics);

            ResolvedInterfaceMethod {
                name: sig.name.clone(),
                function_ty,
                generic_params,
                diagnostics,
            }
        })
        .collect()
}

pub fn realize_associated_default(
    default: &Ty,
    generic_params: &[ParamTy],
    interface_args: &[Ty],
    self_param: &ParamTy,
    self_ty: &Ty,
) -> Ty {
    let mut bindings = baml_type::unify::bind_type_vars(generic_params, interface_args);
    bindings.insert(self_param.clone(), self_ty.clone());
    baml_type::unify::substitute_ty(default, &bindings)
}

fn lower_interface_type_associated_bindings(
    ctx: &InterfaceTypeAssocLowering<'_, '_>,
    diagnostics: &mut Vec<TirTypeError>,
) -> Vec<(Name, Ty)> {
    let frame = crate::lower::interface_frame(ctx.db, ctx.iface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    let iface_params = crate::lower::interface_declared_params(ctx.db, ctx.iface_loc);
    let mut bindings = baml_type::unify::bind_type_vars(&iface_params, ctx.interface_args);
    for (param, ty) in ctx.outer_bindings {
        bindings.entry(param.clone()).or_insert_with(|| ty.clone());
    }
    let iface_bounds = interface_declared_param_bounds(ctx.db, ctx.iface_loc);
    let iface_qtn = interface_loc_qtn(ctx.db, ctx.iface_loc);
    let self_var = Ty::TypeVar(self_param.clone());
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();

    ctx.iface
        .associated_types
        .iter()
        .filter_map(|assoc| {
            if let Some(binding) = ctx
                .explicit_associated_bindings
                .iter()
                .find(|binding| binding.name == assoc.name)
            {
                let ty = if let Some(self_bound) = &ctx.self_bound {
                    let mut bounds = iface_bounds.clone();
                    bounds.insert(self_param.clone(), vec![self_bound.clone()]);
                    let mut generic_params: Vec<ParamTy> = bindings.keys().cloned().collect();
                    if !generic_params.contains(&self_param) {
                        generic_params.push(self_param.clone());
                    }
                    let scope = LowerScope {
                        db: ctx.db,
                        package_items: ctx.binding_pkg_items,
                        ns_context: ctx.binding_namespace_path,
                        generic_params: &generic_params,
                        bounds: &bounds,
                        self_ty: Some(Ty::TypeVar(self_param.clone())),
                    };
                    baml_type::unify::substitute_ty(
                        &lower_ref_in(&scope, ctx.binding_type_refs, binding.ty, diagnostics),
                        &bindings,
                    )
                } else {
                    let generic_params: Vec<_> = bindings.keys().cloned().collect();
                    baml_type::unify::substitute_ty(
                        &lower_ref_in(
                            &LowerScope {
                                db: ctx.db,
                                package_items: ctx.binding_pkg_items,
                                ns_context: ctx.binding_namespace_path,
                                generic_params: &generic_params,
                                bounds: &iface_bounds,
                                self_ty: None,
                            },
                            ctx.binding_type_refs,
                            binding.ty,
                            diagnostics,
                        ),
                        &bindings,
                    )
                };
                let ty = collapse_self_assoc_projections(
                    &ty,
                    &[&self_var],
                    iface_qtn.as_ref(),
                    ctx.interface_args,
                    &resolved_pins,
                );
                resolved_pins.push((assoc.name.clone(), ty.clone()));
                return Some((assoc.name.clone(), ty));
            }
            let (default, _diags) =
                interface_associated_type_default(ctx.db, ctx.iface_loc, assoc.name.clone())?;
            let self_ty = Ty::Interface(
                iface_qtn.clone()?,
                ctx.interface_args.into(),
                resolved_pins.clone().into(),
            );
            let realized = realize_associated_default(
                &default,
                &iface_params,
                ctx.interface_args,
                &self_param,
                &self_ty,
            );
            let ty = baml_type::unify::substitute_ty(&realized, &bindings);
            let ty = collapse_self_assoc_projections(
                &ty,
                &[&self_var, &self_ty],
                iface_qtn.as_ref(),
                ctx.interface_args,
                &resolved_pins,
            );
            resolved_pins.push((assoc.name.clone(), ty.clone()));
            Some((assoc.name.clone(), ty))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternMatch {
    Matched,
    Mismatch,
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternMatchResult {
    Matched(TypeBindings),
    Mismatch,
    Exhausted,
}

pub(crate) const MAX_ALIAS_STEPS: usize = 512;

pub(super) fn expand_alias_head_for_match<'a>(
    ty: &'a Ty,
    aliases: &AliasEquivCtx<'_>,
    steps: &mut usize,
) -> Option<std::borrow::Cow<'a, Ty>> {
    if !matches!(ty, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..)) {
        return Some(std::borrow::Cow::Borrowed(ty));
    }
    let mut current = ty.clone();
    let mut head_active: Vec<Ty> = Vec::new();
    loop {
        match &current {
            Ty::TypeAlias(qtn) => {
                let Some(next) = aliases.aliases.get(qtn) else {
                    break;
                };
                if head_active.contains(&current) || *steps == 0 {
                    return None;
                }
                *steps -= 1;
                let next = next.clone();
                head_active.push(std::mem::replace(&mut current, next));
            }
            Ty::GenericTypeAlias(qtn, args) => {
                let Some((params, body)) = aliases.aliases.get_generic(qtn) else {
                    break;
                };
                if params.len() != args.len() {
                    break;
                }
                if head_active.contains(&current) || *steps == 0 {
                    return None;
                }
                let expanded = crate::facts::bounded_substitute_ty(
                    params,
                    body,
                    args,
                    crate::facts::MAX_PLAIN_TY_NODES,
                )?;
                *steps -= 1;
                head_active.push(std::mem::replace(&mut current, expanded));
            }
            _ => break,
        }
    }
    Some(std::borrow::Cow::Owned(current))
}

pub fn match_ty_patterns_checked(
    pairs: &[(&Ty, &Ty)],
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
) -> PatternMatchResult {
    let mut bindings = TypeBindings::default();
    let mut steps = MAX_ALIAS_STEPS;
    for (pattern, concrete) in pairs {
        match match_ty_pattern_into(
            pattern,
            concrete,
            generic_params,
            aliases,
            &mut bindings,
            &mut steps,
        ) {
            PatternMatch::Matched => {}
            PatternMatch::Mismatch => return PatternMatchResult::Mismatch,
            PatternMatch::Exhausted => return PatternMatchResult::Exhausted,
        }
    }
    PatternMatchResult::Matched(bindings)
}

pub fn match_ty_patterns(
    pairs: &[(&Ty, &Ty)],
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
) -> Option<TypeBindings> {
    match match_ty_patterns_checked(pairs, generic_params, aliases) {
        PatternMatchResult::Matched(bindings) => Some(bindings),
        PatternMatchResult::Mismatch | PatternMatchResult::Exhausted => None,
    }
}

fn match_ty_pattern_into(
    pattern: &Ty,
    concrete: &Ty,
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    steps: &mut usize,
) -> PatternMatch {
    let Some(pattern) = expand_alias_head_for_match(pattern, aliases, steps) else {
        return PatternMatch::Exhausted;
    };
    let pattern = pattern.as_ref();

    if let Ty::TypeVar(name) = pattern
        && generic_params.contains(name)
    {
        return bind_type_var(name, concrete, bindings, aliases);
    }

    if !contains_bound_typevar(pattern, generic_params) && aliases.equivalent(pattern, concrete) {
        return PatternMatch::Matched;
    }

    if contains_bound_typevar(pattern, generic_params) {
        let unbound =
            |param: &ParamTy| generic_params.contains(param) && !bindings.contains_key(param);
        if !baml_type_runtime::contains_typevar_where(pattern, &unbound) {
            let substituted = baml_type::unify::substitute_ty(pattern, bindings);
            if aliases.equivalent(&substituted, concrete) {
                return PatternMatch::Matched;
            }
        }
    }

    let Some(concrete) = expand_alias_head_for_match(concrete, aliases, steps) else {
        return PatternMatch::Exhausted;
    };
    let concrete = concrete.as_ref();

    macro_rules! rec {
        ($p:expr, $c:expr) => {
            match_ty_pattern_into($p, $c, generic_params, aliases, bindings, steps)
        };
    }
    macro_rules! try_match {
        ($p:expr, $c:expr) => {
            match rec!($p, $c) {
                PatternMatch::Matched => {}
                other => return other,
            }
        };
    }

    match (pattern, concrete) {
        (Ty::Class(p_qtn, p_args), Ty::Class(c_qtn, c_args))
            if p_qtn == c_qtn && p_args.len() == c_args.len() =>
        {
            for (p, c) in p_args.iter().zip(c_args.iter()) {
                try_match!(p, c);
            }
            PatternMatch::Matched
        }
        (Ty::Interface(p_qtn, p_args, p_assoc), Ty::Interface(c_qtn, c_args, c_assoc))
            if p_qtn == c_qtn && p_args.len() == c_args.len() =>
        {
            for (p, c) in p_args.iter().zip(c_args.iter()) {
                try_match!(p, c);
            }
            for (name, concrete_ty) in c_assoc {
                let Some((_, pattern_ty)) = p_assoc.iter().find(|(p_name, _)| p_name == name)
                else {
                    return PatternMatch::Mismatch;
                };
                try_match!(pattern_ty, concrete_ty);
            }
            PatternMatch::Matched
        }
        (Ty::List(p), Ty::List(c)) => rec!(p, c),
        (Ty::Tuple(p), Ty::Tuple(c)) if p.len() == c.len() => {
            for (p, c) in p.iter().zip(c.iter()) {
                try_match!(p, c);
            }
            PatternMatch::Matched
        }
        (
            Ty::Map {
                key: pk, value: pv, ..
            },
            Ty::Map {
                key: ck, value: cv, ..
            },
        ) => {
            try_match!(pk, ck);
            rec!(pv, cv)
        }
        (Ty::Future(pv, pe), Ty::Future(cv, ce)) => {
            try_match!(pv, cv);
            rec!(pe, ce)
        }
        (Ty::Union(p_members), Ty::Union(c_members)) if p_members.len() == c_members.len() => {
            match_union_members(
                p_members,
                c_members,
                generic_params,
                aliases,
                bindings,
                steps,
            )
        }
        (Ty::Int, Ty::Literal(Literal::Int(_), _))
        | (Ty::Bigint, Ty::Literal(Literal::Bigint(_), _))
        | (Ty::Float, Ty::Literal(Literal::Float(_), _))
        | (Ty::String, Ty::Literal(Literal::String(_), _))
        | (Ty::Bool, Ty::Literal(Literal::Bool(_), _)) => PatternMatch::Matched,
        (Ty::Enum(p_qtn), Ty::EnumVariant(c_qtn, _)) if p_qtn == c_qtn => PatternMatch::Matched,
        (
            Ty::Function {
                params: p_params,
                ret: p_ret,
                throws: p_throws,
                ..
            },
            Ty::Function {
                params: c_params,
                ret: c_ret,
                throws: c_throws,
                ..
            },
        ) if p_params.len() == c_params.len()
            && p_params
                .iter()
                .zip(c_params.iter())
                .all(|(p, c)| p.mode == c.mode) =>
        {
            for (p, c) in p_params.iter().zip(c_params.iter()) {
                try_match!(&p.ty, &c.ty);
            }
            try_match!(p_ret, c_ret);
            rec!(p_throws, c_throws)
        }
        _ if aliases.equivalent(pattern, concrete) => PatternMatch::Matched,
        _ => PatternMatch::Mismatch,
    }
}

fn match_union_members(
    pattern_members: &[Ty],
    concrete_members: &[Ty],
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    steps: &mut usize,
) -> PatternMatch {
    let Some((pattern_head, pattern_tail)) = pattern_members.split_first() else {
        return if concrete_members.is_empty() {
            PatternMatch::Matched
        } else {
            PatternMatch::Mismatch
        };
    };

    let mut saw_exhausted = false;
    for idx in 0..concrete_members.len() {
        let mut trial_bindings = bindings.clone();
        match match_ty_pattern_into(
            pattern_head,
            &concrete_members[idx],
            generic_params,
            aliases,
            &mut trial_bindings,
            steps,
        ) {
            PatternMatch::Matched => {}
            PatternMatch::Mismatch => continue,
            PatternMatch::Exhausted => {
                saw_exhausted = true;
                continue;
            }
        }

        let remaining: Vec<_> = concrete_members
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != idx)
            .map(|(_, m)| m.clone())
            .collect();
        match match_union_members(
            pattern_tail,
            &remaining,
            generic_params,
            aliases,
            &mut trial_bindings,
            steps,
        ) {
            PatternMatch::Matched => {
                *bindings = trial_bindings;
                return PatternMatch::Matched;
            }
            PatternMatch::Mismatch => {}
            PatternMatch::Exhausted => saw_exhausted = true,
        }
    }

    if saw_exhausted {
        PatternMatch::Exhausted
    } else {
        PatternMatch::Mismatch
    }
}

fn bind_type_var(
    param: &ParamTy,
    concrete: &Ty,
    bindings: &mut TypeBindings,
    aliases: &AliasEquivCtx<'_>,
) -> PatternMatch {
    match bindings.get(param) {
        Some(existing) if aliases.equivalent(existing, concrete) => PatternMatch::Matched,
        Some(_) => PatternMatch::Mismatch,
        None => {
            bindings.insert(param.clone(), concrete.clone());
            PatternMatch::Matched
        }
    }
}

pub fn resolve_path_to_interface_identity<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    target: &baml_compiler2_ast::TypeExpr,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<ResolvedInterface<'db>> {
    let mut diagnostics = Vec::new();
    let ty = lower_expr_in_at(
        &LowerScope {
            db,
            package_items: pkg_items,
            ns_context: current_ns,
            generic_params: &[],
            bounds: &TypeVarBoundsMap::default(),
            self_ty: None,
        },
        target,
        crate::lower::TypePosition::ConstraintHead,
        &mut diagnostics,
    );
    resolved_interface_from_ty(db, ty)
}

pub fn resolve_ref_to_interface_identity<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<ResolvedInterface<'db>> {
    let qtn = resolve_ref_to_interface_name(db, store, target, pkg_items, current_ns)?;
    resolved_interface_from_ty(db, Ty::Interface(qtn, Box::new([]), Box::new([])))
}

pub fn resolve_ref_to_interface_name(
    db: &dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
    current_ns: &[Name],
) -> Option<DeclName> {
    let mut diagnostics = Vec::new();
    let ty = lower_ref_in_at(
        &LowerScope {
            db,
            package_items: pkg_items,
            ns_context: current_ns,
            generic_params: &[],
            bounds: &TypeVarBoundsMap::default(),
            self_ty: None,
        },
        store,
        target,
        crate::lower::TypePosition::ConstraintHead,
        &mut diagnostics,
    );
    match ty {
        Ty::Interface(qtn, ..) => Some(qtn),
        _ => None,
    }
}

fn resolved_interface_from_ty(
    db: &dyn baml_compiler2_hir::Db,
    ty: Ty,
) -> Option<ResolvedInterface<'_>> {
    let Ty::Interface(qtn, _, _) = ty else {
        return None;
    };
    let pkg_id = qtn.root();
    let resolved_pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);
    let Definition::Interface(loc) = resolved_pkg_items.lookup_type(qtn.namespace(), qtn.name())?
    else {
        return None;
    };
    Some(ResolvedInterface { loc, qtn })
}

pub fn resolve_ref_to_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    resolve_ref_to_interface_identity(db, store, target, pkg_items, current_ns)
        .map(|resolved| resolved.loc)
}

pub fn interface_requires_cycle<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Option<Vec<Name>> {
    let iface_name = |loc: baml_compiler2_hir::loc::InterfaceLoc<'db>| -> Name {
        baml_compiler2_hir::item_data::interface_data(db, loc)
            .name
            .clone()
    };
    let required_locs =
        |loc: baml_compiler2_hir::loc::InterfaceLoc<'db>| -> Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
            let iface = baml_compiler2_hir::item_data::interface_data(db, loc);
            let pkg = baml_compiler2_hir::file_package::file_package(db, loc.file(db));
            let pkg_items = baml_compiler2_hir::package::package_items(db, pkg.root);
            iface
                .requires
                .iter()
                .filter_map(|&p| {
                    resolve_ref_to_interface(db, &iface.type_refs, p, pkg_items, &pkg.namespace_path)
                })
                .collect()
        };
    let root_name = iface_name(root);
    let mut frontier: Vec<(baml_compiler2_hir::loc::InterfaceLoc<'db>, Vec<Name>)> =
        required_locs(root)
            .into_iter()
            .map(|p| (p, vec![root_name.clone(), iface_name(p)]))
            .collect();
    let mut visited: FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>> = FxHashSet::default();
    while let Some((loc, chain)) = frontier.pop() {
        if loc == root {
            return Some(chain);
        }
        if !visited.insert(loc) {
            continue;
        }
        for p in required_locs(loc) {
            let mut next = chain.clone();
            next.push(iface_name(p));
            frontier.push((p, next));
        }
    }
    None
}

pub fn interface_closure_locs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root_iface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    let mut out: Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> = Vec::new();
    let mut seen: FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>> = FxHashSet::default();
    let mut queue: std::collections::VecDeque<baml_compiler2_hir::loc::InterfaceLoc<'db>> =
        std::collections::VecDeque::new();
    queue.push_back(root_iface);
    while let Some(loc) = queue.pop_front() {
        if !seen.insert(loc) {
            continue;
        }
        out.push(loc);
        let iface = baml_compiler2_hir::item_data::interface_data(db, loc);
        let pkg_info = baml_compiler2_hir::file_package::file_package(db, loc.file(db));
        let parent_pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);
        for &parent in &iface.requires {
            if let Some(parent_loc) = resolve_ref_to_interface(
                db,
                &iface.type_refs,
                parent,
                parent_pkg_items,
                &pkg_info.namespace_path,
            ) {
                queue.push_back(parent_loc);
            }
        }
    }
    out
}

pub fn interfaces_declaring_associated_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    roots: impl IntoIterator<Item = baml_compiler2_hir::loc::InterfaceLoc<'db>>,
    member: &Name,
) -> Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    let mut out = Vec::new();
    let mut seen: FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>> = FxHashSet::default();
    for root in roots {
        for loc in interface_closure_locs(db, root) {
            if !seen.insert(loc) {
                continue;
            }
            if baml_compiler2_hir::item_data::interface_data(db, loc)
                .associated_types
                .iter()
                .any(|assoc| assoc.name == *member)
            {
                out.push(loc);
            }
        }
    }
    out
}

pub fn interface_closure_locs_with_args_and_assoc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root_iface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    root_args: &[Ty],
    root_associated_bindings: &[(Name, Ty)],
    fill_associated_defaults: bool,
) -> Vec<InterfaceClosureEntry<'db>> {
    let mut out: Vec<InterfaceClosureEntry<'db>> = Vec::new();
    let mut seen: FxHashSet<InterfaceClosureEntry<'db>> = FxHashSet::default();
    let mut queue: std::collections::VecDeque<InterfaceClosureQueueEntry<'db>> =
        std::collections::VecDeque::new();
    queue.push_back((
        root_iface,
        root_args.to_vec(),
        root_associated_bindings.to_vec(),
        FxHashSet::default(),
    ));

    while let Some((loc, args, associated_bindings, ancestors)) = queue.pop_front() {
        if ancestors.contains(&loc) {
            continue;
        }
        let iface = baml_compiler2_hir::item_data::interface_data(db, loc);
        let pkg_info = baml_compiler2_hir::file_package::file_package(db, loc.file(db));
        let parent_pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);
        let mut diags = Vec::new();
        let associated_bindings = complete_interface_associated_bindings_from_tys(
            db,
            loc,
            iface,
            &args,
            &associated_bindings,
            fill_associated_defaults,
        );
        if !seen.insert((loc, args.clone(), associated_bindings.clone())) {
            continue;
        }
        out.push((loc, args.clone(), associated_bindings.clone()));
        let mut child_ancestors = ancestors.clone();
        child_ancestors.insert(loc);

        let iface_params = crate::lower::interface_declared_params(db, loc);
        let bindings = baml_type::unify::bind_type_vars(&iface_params, &args);

        let self_bound = interface_loc_qtn(db, loc).map(|qtn| {
            baml_type::Interface::new(qtn, args.clone().into(), associated_bindings.clone().into())
        });
        let iface_bounds = interface_declared_param_bounds(db, loc);

        for &parent in &iface.requires {
            let Some(parent_loc) = resolve_ref_to_interface(
                db,
                &iface.type_refs,
                parent,
                parent_pkg_items,
                &pkg_info.namespace_path,
            ) else {
                continue;
            };
            let parent_args = match &iface.type_refs[parent].kind {
                baml_compiler2_hir::type_ref::TypeRefKind::Path { generic_args, .. } => {
                    let mut arg_diags = Vec::new();
                    generic_args
                        .iter()
                        .map(|&arg| {
                            let generic_params: Vec<_> = bindings.keys().cloned().collect();
                            baml_type::unify::substitute_ty(
                                &lower_ref_in(
                                    &LowerScope {
                                        db,
                                        package_items: parent_pkg_items,
                                        ns_context: &pkg_info.namespace_path,
                                        generic_params: &generic_params,
                                        bounds: &iface_bounds,
                                        self_ty: None,
                                    },
                                    &iface.type_refs,
                                    arg,
                                    &mut arg_diags,
                                ),
                                &bindings,
                            )
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
            let parent_iface = baml_compiler2_hir::item_data::interface_data(db, parent_loc);
            let (parent_explicit_assoc, parent_binding_ns): (
                &[baml_compiler2_hir::type_ref::AssociatedTypeBindingRef],
                &[Name],
            ) = match &iface.type_refs[parent].kind {
                baml_compiler2_hir::type_ref::TypeRefKind::Path {
                    associated_type_bindings,
                    ..
                } => (associated_type_bindings, &pkg_info.namespace_path),
                _ => (&[][..], &pkg_info.namespace_path),
            };
            let parent_assoc = lower_interface_type_associated_bindings(
                &InterfaceTypeAssocLowering {
                    db,
                    iface_loc: parent_loc,
                    iface: parent_iface,
                    interface_args: &parent_args,
                    explicit_associated_bindings: parent_explicit_assoc,
                    binding_type_refs: &iface.type_refs,
                    binding_pkg_items: parent_pkg_items,
                    binding_namespace_path: parent_binding_ns,
                    outer_bindings: &bindings,
                    self_bound: self_bound.clone(),
                },
                &mut diags,
            );
            queue.push_back((
                parent_loc,
                parent_args,
                parent_assoc,
                child_ancestors.clone(),
            ));
        }
    }

    out
}

pub fn type_generic_bound_errors(
    db: &dyn baml_compiler2_hir::Db,
    scope_bounds: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    ty: &baml_type::LoweringTy,
) -> Vec<TirTypeError> {
    let facts = crate::facts::Facts::judging(db, scope_bounds.clone());
    let mut errors = Vec::new();
    let mut seen_aliases = FxHashSet::default();
    collect_type_generic_bound_errors(db, &facts, ty, &mut seen_aliases, &mut errors);
    errors
}

fn collect_type_generic_bound_errors<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'db>,
    ty: &baml_type::LoweringTy,
    seen_aliases: &mut FxHashSet<DeclName>,
    errors: &mut Vec<TirTypeError>,
) {
    use baml_type::normalize::TypeContext as _;
    match ty {
        baml_type::LoweringTy::Class(qtn, args) => {
            for arg in args {
                collect_type_generic_bound_errors(db, facts, arg, seen_aliases, errors);
            }
            if let Some(Definition::Class(class)) = facts.definition_of(qtn) {
                let params = crate::lower::class_generic_frame(db, class);
                let declared = crate::lower::class_generic_bounds(db, class);
                check_head_args(db, facts, &params, &declared, args, errors);
            } else if let Some(class) = crate::extern_loc::mounted_class_loc(db, qtn) {
                let row = crate::extern_loc::extern_class_row(db, class);
                let declared = row_param_bounds(row.generic_params, row.generic_param_bounds);
                check_head_args(db, facts, row.generic_params, &declared, args, errors);
            }
        }
        baml_type::LoweringTy::Interface(qtn, args, pins) => {
            for arg in args {
                collect_type_generic_bound_errors(db, facts, arg, seen_aliases, errors);
            }
            for (_, pin) in pins {
                collect_type_generic_bound_errors(db, facts, pin, seen_aliases, errors);
            }
            if let Some(Definition::Interface(iface)) = facts.definition_of(qtn) {
                let params = crate::lower::interface_declared_params(db, iface);
                let declared = interface_declared_param_bounds(db, iface);
                check_head_args(db, facts, &params, &declared, args, errors);
            } else if let Some(iface) = crate::extern_loc::mounted_interface_loc(db, qtn) {
                let row = crate::extern_loc::extern_interface_row(db, iface);
                let declared = row_param_bounds(row.generic_params, row.param_bounds);
                check_head_args(db, facts, row.generic_params, &declared, args, errors);
            }
        }
        baml_type::LoweringTy::List(inner) => {
            collect_type_generic_bound_errors(db, facts, inner, seen_aliases, errors);
        }
        baml_type::LoweringTy::Map { key, value, .. } => {
            collect_type_generic_bound_errors(db, facts, key, seen_aliases, errors);
            collect_type_generic_bound_errors(db, facts, value, seen_aliases, errors);
        }
        baml_type::LoweringTy::Union(members) | baml_type::LoweringTy::Tuple(members) => {
            for member in members {
                collect_type_generic_bound_errors(db, facts, member, seen_aliases, errors);
            }
        }
        baml_type::LoweringTy::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for param in params {
                collect_type_generic_bound_errors(db, facts, &param.ty, seen_aliases, errors);
            }
            collect_type_generic_bound_errors(db, facts, ret, seen_aliases, errors);
            collect_type_generic_bound_errors(db, facts, throws, seen_aliases, errors);
        }
        baml_type::LoweringTy::Future(value, error) => {
            collect_type_generic_bound_errors(db, facts, value, seen_aliases, errors);
            collect_type_generic_bound_errors(db, facts, error, seen_aliases, errors);
        }
        baml_type::LoweringTy::TypeAlias(qtn) => {
            if !seen_aliases.insert(qtn.clone()) {
                return;
            }
            if let Some(expanded) = facts.alias_def(qtn) {
                collect_type_generic_bound_errors(
                    db,
                    facts,
                    expanded.as_lowering_ty(),
                    seen_aliases,
                    errors,
                );
            }
            seen_aliases.remove(qtn);
        }
        baml_type::LoweringTy::GenericTypeAlias(qtn, args) => {
            for arg in args {
                collect_type_generic_bound_errors(db, facts, arg, seen_aliases, errors);
            }
            if let Some(Definition::TypeAlias(alias)) = facts.definition_of(qtn) {
                let params = crate::lower::type_alias_generic_frame(db, alias);
                let declared = crate::lower::type_alias_generic_bounds(db, alias);
                check_head_args(db, facts, &params, &declared, args, errors);
            } else if let Some(crate::package_interface::ExportedType::TypeAlias {
                generic_params,
                generic_param_bounds,
                ..
            }) = crate::package_interface::mounted_type_row(db, qtn)
            {
                let declared = row_param_bounds(generic_params, generic_param_bounds);
                check_head_args(db, facts, generic_params, &declared, args, errors);
            }
        }
        _ => {}
    }
}

fn row_param_bounds(
    params: &[ParamTy],
    bounds: &[Vec<baml_type::Interface>],
) -> rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    params.iter().cloned().zip(bounds.iter().cloned()).collect()
}

fn check_head_args(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    params: &[ParamTy],
    declared: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    args: &[baml_type::LoweringTy],
    errors: &mut Vec<TirTypeError>,
) {
    use baml_type::normalize::TypeContext as _;
    if params.is_empty() || args.is_empty() {
        return;
    }
    let closed: Vec<Option<Ty>> = args.iter().map(|arg| Ty::try_from(arg).ok()).collect();
    let (closed_params, closed_args): (Vec<ParamTy>, Vec<Ty>) = params
        .iter()
        .zip(&closed)
        .filter_map(|(param, arg)| Some((param.clone(), arg.clone()?)))
        .unzip();
    let bindings = baml_type::unify::bind_type_vars(&closed_params, &closed_args);
    for (index, param) in params.iter().enumerate() {
        let Some(actual) = closed.get(index).and_then(Option::as_ref) else {
            continue;
        };
        for bound in declared.get(param).into_iter().flatten() {
            let bound_ty = baml_type::unify::substitute_ty(&bound.to_ty(), &bindings);
            let bound_ty = facts.normalize(&bound_ty);
            let Some(bound) = bound_ty.as_interface() else {
                continue;
            };
            let arg = facts.normalize(actual);
            let admissible = crate::impls::is_structural_interface(
                db,
                &baml_type::interned::InferInterface::from_constraint(&bound),
            ) || (crate::impls::structural_interface(db, &bound.name)
                .is_some_and(baml_type::StructuralInterface::is_conditional)
                && normalized_arg_implements_bound(facts, &arg, &bound))
                || arg.is_concrete()
                || matches!(
                    arg,
                    Ty::TypeVar(..) | Ty::AssociatedTypeProjection { .. } | Ty::Error
                );
            if !admissible {
                errors.push(TirTypeError::BoundedTypeArgNotConcrete {
                    arg: actual.clone(),
                    bound: Box::new([bound]),
                });
            } else if !normalized_arg_implements_bound(facts, &arg, &bound) {
                errors.push(TirTypeError::TypeMismatch {
                    expected: bound.to_ty(),
                    got: actual.clone(),
                });
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberNamespace {
    Type,
    Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueMemberKind {
    Field,
    Method,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceMemberKind {
    AssociatedType,
    Value(ValueMemberKind),
}

pub struct ProjectionLowering {
    pub ty: Ty,
    pub diagnostics: Vec<TirTypeError>,
}

pub enum Determination {
    Determined(baml_type::Interface),
    Undeclared {
        container: crate::diagnostics::AssocContainer,
    },
    Ambiguous(Vec<baml_type::Interface>),
    SubjectDoesNotImplementQualifier {
        subject: Ty,
        qualifier: baml_type::Interface,
    },
    InvalidBase,
    Poisoned,
}

fn projection_poisoned(ty: &Ty) -> bool {
    matches!(ty, Ty::Error)
}

pub fn determine_member_interface(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    scope_bounds: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    base: &Ty,
    explicit_interface: Option<Ty>,
    member: &Name,
    ns: MemberNamespace,
) -> (Determination, Vec<TirTypeError>) {
    let facts = crate::facts::Facts::with_bounds(db, viewer, scope_bounds.clone());
    determine_member_interface_with_facts(db, viewer, &facts, base, explicit_interface, member, ns)
}

pub fn determine_member_interface_with_facts(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'_>,
    base: &Ty,
    explicit_interface: Option<Ty>,
    member: &Name,
    ns: MemberNamespace,
) -> (Determination, Vec<TirTypeError>) {
    let explicit = match explicit_interface {
        None => None,
        Some(iface_ty) => {
            let iface_ty = facts.unfold_alias(iface_ty, 64);
            match iface_ty.as_interface() {
                Some(interface) => Some(interface),
                None if projection_poisoned(&iface_ty) => {
                    return (Determination::Poisoned, Vec::new());
                }
                None => {
                    return (
                        Determination::Poisoned,
                        vec![TirTypeError::NonInterfaceProjectionQualifier],
                    );
                }
            }
        }
    };
    (
        determine_interface(db, viewer, facts, base, explicit, member, ns),
        Vec::new(),
    )
}

pub fn lower_projection(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    scope_bounds: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    base: Ty,
    explicit_interface: Option<Ty>,
    member: Name,
) -> ProjectionLowering {
    let (determination, mut diagnostics) = determine_member_interface(
        db,
        viewer,
        scope_bounds,
        &base,
        explicit_interface,
        &member,
        MemberNamespace::Type,
    );
    let ty = match determination {
        Determination::Determined(interface) => {
            if let Some((_, pinned)) = interface
                .associated_types
                .iter()
                .find(|(name, _)| *name == member)
            {
                pinned.clone()
            } else {
                Ty::AssociatedTypeProjection {
                    base: Box::new(base),
                    interface: Box::new(interface),
                    member,
                }
            }
        }
        Determination::Undeclared { container } => {
            diagnostics.push(TirTypeError::UnknownAssociatedType { member, container });
            Ty::Error
        }
        Determination::Ambiguous(candidates) => {
            diagnostics.push(TirTypeError::AmbiguousAssociatedTypeProjection {
                member,
                candidates: candidates.into_iter().map(|iface| iface.name).collect(),
            });
            Ty::Error
        }
        Determination::SubjectDoesNotImplementQualifier { subject, qualifier } => {
            diagnostics.push(TirTypeError::TypeDoesNotImplementInterface {
                value_type: subject,
                interface: qualifier.to_ty(),
            });
            Ty::Error
        }
        Determination::InvalidBase => {
            diagnostics.push(TirTypeError::UnknownAssociatedType {
                member,
                container: crate::diagnostics::AssocContainer::Ty(base),
            });
            Ty::Error
        }
        Determination::Poisoned => Ty::Error,
    };
    ProjectionLowering { ty, diagnostics }
}

fn determine_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'db>,
    base: &Ty,
    explicit: Option<baml_type::Interface>,
    member: &Name,
    ns: MemberNamespace,
) -> Determination {
    use crate::diagnostics::AssocContainer;
    if let Some(qualifier) = &explicit
        && !interface_declares_member(db, &qualifier.name, member, ns)
    {
        return Determination::Undeclared {
            container: AssocContainer::Interface(qualifier.name.clone()),
        };
    }
    let base = facts.unfold_alias(base.clone(), 64);
    match &base {
        Ty::Interface(qtn, args, assoc) => {
            let root = baml_type::Interface::new(qtn.clone(), args.clone(), assoc.clone());
            let undeclared = AssocContainer::Interface(root.name.clone());
            let mut roots = vec![root];
            append_structural_roots(db, &mut roots);
            resolve_via_roots(
                db, viewer, facts, roots, explicit, member, undeclared, &base, true, ns,
            )
        }
        Ty::TypeVar(param) => {
            use baml_type::normalize::TypeContext as _;
            let mut bounds = facts.type_var_bound(param);
            let undeclared = bounds.first().map_or_else(
                || AssocContainer::TypeVar(param.name().clone()),
                |bound| AssocContainer::Interface(bound.name.clone()),
            );
            append_structural_roots(db, &mut bounds);
            if bounds.is_empty() {
                match explicit {
                    Some(qualifier) => Determination::SubjectDoesNotImplementQualifier {
                        subject: base.clone(),
                        qualifier,
                    },
                    None => Determination::Undeclared {
                        container: AssocContainer::TypeVar(param.name().clone()),
                    },
                }
            } else {
                resolve_via_roots(
                    db, viewer, facts, bounds, explicit, member, undeclared, &base, false, ns,
                )
            }
        }
        Ty::Class(..)
        | Ty::Enum(..)
        | Ty::TypeAlias(..)
        | Ty::GenericTypeAlias(..)
        | Ty::List(..)
        | Ty::Map { .. }
        | Ty::Tuple(..)
        | Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Literal(..)
        | Ty::Unknown
        | Ty::Union(..)
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::EnumVariant(..) => match explicit {
            None => determine_concrete(db, viewer, facts, &base, member, ns),
            Some(qualifier) => match concrete_realized_interface(db, &base, &qualifier) {
                Some(realized) => Determination::Determined(realized),
                None => Determination::SubjectDoesNotImplementQualifier {
                    subject: base.clone(),
                    qualifier,
                },
            },
        },
        Ty::AssociatedTypeProjection {
            base: inner_base,
            interface: inner_interface,
            member: inner_member,
            ..
        } => {
            let root = crate::impls::realized_assoc_bound_plain(
                db,
                inner_interface,
                inner_base,
                inner_member,
            )
            .and_then(|bound| bound.as_interface());
            let container = root.as_ref().map_or_else(
                || AssocContainer::Ty(base.clone()),
                |root| AssocContainer::Interface(root.name.clone()),
            );
            let mut roots = root.into_iter().collect();
            append_structural_roots(db, &mut roots);
            resolve_via_roots(
                db, viewer, facts, roots, explicit, member, container, &base, false, ns,
            )
        }
        Ty::Error => Determination::Poisoned,
        Ty::Never => match explicit {
            Some(qualifier) => Determination::SubjectDoesNotImplementQualifier {
                subject: base.clone(),
                qualifier,
            },
            None => Determination::InvalidBase,
        },
    }
}

fn append_structural_roots(db: &dyn baml_compiler2_hir::Db, roots: &mut Vec<baml_type::Interface>) {
    for interface in crate::impls::structural_interface_roots(db) {
        let interface = baml_type::Interface::try_from(&interface)
            .expect("structural interface roots are closed");
        if !roots.contains(&interface) {
            roots.push(interface);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_via_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'db>,
    roots: Vec<baml_type::Interface>,
    explicit: Option<baml_type::Interface>,
    member: &Name,
    undeclared: crate::diagnostics::AssocContainer,
    subject: &Ty,
    fill_defaults: bool,
    ns: MemberNamespace,
) -> Determination {
    match explicit {
        None => {
            let result = resolve_through_roots(db, roots, member, undeclared, fill_defaults, ns);
            if let Determination::Ambiguous(mut candidates) = result {
                crate::impls::demote_concrete_type_member(
                    facts.lang(),
                    member,
                    &mut candidates,
                    |iface| &iface.name,
                );
                crate::method_resolution::prefer_explicit_members(
                    db,
                    viewer,
                    facts,
                    &baml_type::interned::Ty::from_plain(subject),
                    &mut candidates,
                    baml_type::interned::InferInterface::from_constraint,
                );
                if candidates.len() == 1 {
                    Determination::Determined(candidates.remove(0))
                } else {
                    Determination::Ambiguous(candidates)
                }
            } else {
                result
            }
        }
        Some(qualifier) => {
            match realize_qualifier_through_roots(db, facts, &roots, &qualifier, fill_defaults) {
                Some(realized) => Determination::Determined(realized),
                None => Determination::SubjectDoesNotImplementQualifier {
                    subject: subject.clone(),
                    qualifier,
                },
            }
        }
    }
}

fn realize_qualifier_through_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'db>,
    roots: &[baml_type::Interface],
    qualifier: &baml_type::Interface,
    fill_defaults: bool,
) -> Option<baml_type::Interface> {
    for root in roots {
        if matches!(
            crate::package_interface::mounted_type_row(db, &root.name),
            Some(crate::package_interface::ExportedType::Interface { .. })
        ) {
            let subject = root.to_ty();
            for candidate in
                std::iter::once(root.clone()).chain(crate::impls::direct_requires_closure_plain(
                    db,
                    root,
                    &subject,
                    crate::impls::REQUIRES_CLOSURE_FUEL,
                ))
            {
                if candidate.name != qualifier.name {
                    continue;
                }
                let candidate =
                    complete_qualifier_candidate_associated_bindings(db, &candidate, fill_defaults);
                if written_qualifier_proven_by(facts, qualifier, &candidate) {
                    return Some(baml_type::Interface {
                        name: candidate.name,
                        generics: qualifier.generics.clone(),
                        associated_types: candidate.associated_types,
                    });
                }
            }
            continue;
        }
        let Some(root_loc) = projection_interface_loc(db, &root.name) else {
            continue;
        };
        for entry in interface_closure_locs_with_args_and_assoc(
            db,
            root_loc,
            &root.generics,
            &root.associated_types,
            fill_defaults,
        ) {
            let (loc, args, assoc) = entry;
            if let Some(qtn) = interface_loc_qtn(db, loc)
                && qtn == qualifier.name
            {
                let candidate = baml_type::Interface::new(qtn, args.into(), assoc.into());
                if written_qualifier_proven_by(facts, qualifier, &candidate) {
                    return Some(baml_type::Interface {
                        name: candidate.name,
                        generics: qualifier.generics.clone(),
                        associated_types: candidate.associated_types,
                    });
                }
            }
        }
    }
    None
}

fn complete_qualifier_candidate_associated_bindings(
    db: &dyn baml_compiler2_hir::Db,
    candidate: &baml_type::Interface,
    fill_defaults: bool,
) -> baml_type::Interface {
    if !fill_defaults {
        return candidate.clone();
    }
    let Some(crate::package_interface::ExportedType::Interface {
        self_param,
        generic_params,
        associated_types,
        ..
    }) = crate::package_interface::mounted_type_row(db, &candidate.name)
    else {
        let Some(loc) = projection_interface_loc(db, &candidate.name) else {
            return candidate.clone();
        };
        let data = baml_compiler2_hir::item_data::interface_data(db, loc);
        return baml_type::Interface {
            name: candidate.name.clone(),
            generics: candidate.generics.clone(),
            associated_types: complete_interface_associated_bindings_from_tys(
                db,
                loc,
                data,
                &candidate.generics,
                &candidate.associated_types,
                true,
            )
            .into(),
        };
    };

    let generic_bindings = baml_type::unify::bind_type_vars(generic_params, &candidate.generics);
    let self_var = Ty::TypeVar(self_param.clone());
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();

    for associated_type in associated_types {
        let self_ty = Ty::Interface(
            candidate.name.clone(),
            candidate.generics.clone(),
            resolved_pins.clone().into(),
        );
        let ty = if let Some((_, written)) = candidate
            .associated_types
            .iter()
            .find(|(name, _)| name == &associated_type.name)
        {
            baml_type::unify::substitute_ty(written, &generic_bindings)
        } else if let Some(default) = &associated_type.default {
            realize_associated_default(
                default,
                generic_params,
                &candidate.generics,
                self_param,
                &self_ty,
            )
        } else {
            continue;
        };
        let ty = collapse_self_assoc_projections(
            &ty,
            &[&self_var, &self_ty],
            Some(&candidate.name),
            &candidate.generics,
            &resolved_pins,
        );
        resolved_pins.push((associated_type.name.clone(), ty));
    }

    baml_type::Interface {
        name: candidate.name.clone(),
        generics: candidate.generics.clone(),
        associated_types: resolved_pins.into(),
    }
}

fn written_qualifier_proven_by(
    facts: &crate::facts::Facts<'_>,
    written: &baml_type::Interface,
    candidate: &baml_type::Interface,
) -> bool {
    let equivalent = |a: &Ty, b: &Ty| baml_type::normalize::equivalent(a, b, facts);
    if written.generics.len() != candidate.generics.len() {
        return false;
    }
    if !written
        .generics
        .iter()
        .zip(&candidate.generics)
        .all(|(written, real)| equivalent(written, real))
    {
        return false;
    }
    written.associated_types.iter().all(|(name, written_ty)| {
        candidate
            .associated_types
            .iter()
            .any(|(real_name, real_ty)| real_name == name && equivalent(written_ty, real_ty))
    })
}

fn resolve_through_roots(
    db: &dyn baml_compiler2_hir::Db,
    roots: Vec<baml_type::Interface>,
    member: &Name,
    undeclared: crate::diagnostics::AssocContainer,
    fill_defaults: bool,
    ns: MemberNamespace,
) -> Determination {
    let mut declarers: Vec<baml_type::Interface> = Vec::new();
    let push = |declarers: &mut Vec<baml_type::Interface>, interface: baml_type::Interface| {
        if !declarers.contains(&interface) {
            declarers.push(interface);
        }
    };
    for root in roots {
        if interface_declares_member(db, &root.name, member, ns) {
            push(&mut declarers, root);
            continue;
        }
        let subject = root.to_ty();
        if crate::package_interface::mounted_type_row(db, &root.name).is_some() {
            for inherited in crate::impls::direct_requires_closure_plain(
                db,
                &root,
                &subject,
                crate::impls::REQUIRES_CLOSURE_FUEL,
            ) {
                if interface_declares_member(db, &inherited.name, member, ns) {
                    push(&mut declarers, inherited);
                }
            }
            continue;
        }
        let Some(root_loc) = projection_interface_loc(db, &root.name) else {
            continue;
        };
        for (loc, args, assoc) in interface_closure_locs_with_args_and_assoc(
            db,
            root_loc,
            &root.generics,
            &root.associated_types,
            fill_defaults,
        ) {
            if !interface_declares_member_at(db, loc, member, ns) {
                continue;
            }
            let Some(qtn) = interface_loc_qtn(db, loc) else {
                continue;
            };
            push(
                &mut declarers,
                baml_type::Interface::new(qtn, args.into(), assoc.into()),
            );
        }
    }
    match declarers.len() {
        0 => Determination::Undeclared {
            container: undeclared,
        },
        1 => Determination::Determined(declarers.pop().expect("length checked")),
        _ => Determination::Ambiguous(declarers),
    }
}

fn determine_concrete<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'db>,
    base: &Ty,
    member: &Name,
    ns: MemberNamespace,
) -> Determination {
    use crate::diagnostics::AssocContainer;
    let Some(interned) = crate::impls::try_interned_ty(base) else {
        return Determination::Poisoned;
    };
    let mut declarers: Vec<baml_type::Interface> = Vec::new();
    for interface in crate::impls::impl_views_for_type(db, viewer, base, |name| {
        interface_declares_member(db, name, member, ns)
    }) {
        if interface_declares_member(db, &interface.name, member, ns)
            && !declarers.contains(&interface)
        {
            declarers.push(interface);
        }
    }
    if declarers.len() > 1 {
        let heads: Vec<baml_type::interned::InferInterface> = declarers
            .iter()
            .map(|iface| {
                baml_type::interned::InferInterface::new(
                    iface.name.clone(),
                    iface
                        .generics
                        .iter()
                        .map(baml_type::interned::Ty::from_plain)
                        .collect(),
                    Box::new([]),
                )
            })
            .collect();
        let keep: Vec<bool> = heads
            .iter()
            .map(|head| {
                !heads.iter().any(|other| {
                    other.name != head.name
                        && crate::impls::interface_requires(db, other, head, &interned, 8)
                })
            })
            .collect();
        declarers = declarers
            .into_iter()
            .zip(keep)
            .filter_map(|(declarer, keep)| keep.then_some(declarer))
            .collect();
    }
    crate::impls::demote_concrete_type_member(facts.lang(), member, &mut declarers, |iface| {
        &iface.name
    });
    crate::method_resolution::prefer_explicit_members(
        db,
        viewer,
        facts,
        &interned,
        &mut declarers,
        baml_type::interned::InferInterface::from_constraint,
    );
    match declarers.len() {
        0 => Determination::Undeclared {
            container: match base {
                Ty::Class(qtn, ..) => AssocContainer::Class(qtn.clone()),
                Ty::Enum(qtn, ..) => AssocContainer::Enum(qtn.clone()),
                _ => AssocContainer::Ty(base.clone()),
            },
        },
        1 => Determination::Determined(declarers.pop().expect("length checked")),
        _ => Determination::Ambiguous(declarers),
    }
}

fn concrete_realized_interface(
    db: &dyn baml_compiler2_hir::Db,
    base: &Ty,
    qualifier: &baml_type::Interface,
) -> Option<baml_type::Interface> {
    let interned = crate::impls::try_interned_ty(base)?;
    let goal = baml_type::interned::InferInterface::from_constraint(qualifier);
    let resolved = match crate::impls::resolve_implementation(db, &interned, &goal)? {
        crate::impls::ResolvedImplementation::Explicit(resolved) => resolved,
        crate::impls::ResolvedImplementation::StructuralDefault(_) => {
            return Some(qualifier.clone());
        }
    };
    let view = resolved.implemented_view(db, &interned);
    let view = baml_type::Interface::try_from(&view)
        .unwrap_or_else(|_| unreachable!("realized view of a closed base is closed"));
    Some(baml_type::Interface {
        name: view.name,
        generics: qualifier.generics.clone(),
        associated_types: view.associated_types,
    })
}

pub fn interface_declares_member(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
    member: &Name,
    ns: MemberNamespace,
) -> bool {
    if let Some(row @ crate::package_interface::ExportedType::Interface { .. }) =
        crate::package_interface::mounted_type_row(db, qtn)
    {
        return mounted_declares_member(row, member, ns);
    }
    projection_interface_loc(db, qtn)
        .is_some_and(|loc| interface_declares_member_at(db, loc, member, ns))
}

fn interface_declares_member_at(
    db: &dyn baml_compiler2_hir::Db,
    loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
    member: &Name,
    ns: MemberNamespace,
) -> bool {
    let data = baml_compiler2_hir::item_data::interface_data(db, loc);
    match ns {
        MemberNamespace::Type => data
            .associated_types
            .iter()
            .any(|assoc| &assoc.name == member),
        MemberNamespace::Value => source_declared_value_kind(db, data, member).is_some(),
    }
}

fn source_declared_value_kind(
    db: &dyn baml_compiler2_hir::Db,
    data: &baml_compiler2_hir::item_data::InterfaceData<'_>,
    name: &Name,
) -> Option<ValueMemberKind> {
    if data.fields.iter().any(|field| field.name == *name) {
        return Some(ValueMemberKind::Field);
    }
    data.methods
        .iter()
        .any(|&method| baml_compiler2_hir::item_data::function_data(db, method).name == *name)
        .then_some(ValueMemberKind::Method)
}

fn mounted_declares_member(
    row: &crate::package_interface::ExportedType,
    member: &Name,
    ns: MemberNamespace,
) -> bool {
    mounted_declared_kind(row, member, ns).is_some()
}

fn mounted_declared_kind(
    row: &crate::package_interface::ExportedType,
    member: &Name,
    ns: MemberNamespace,
) -> Option<InterfaceMemberKind> {
    let crate::package_interface::ExportedType::Interface {
        associated_types,
        fields,
        required_methods,
        default_methods,
        ..
    } = row
    else {
        return None;
    };
    match ns {
        MemberNamespace::Type => associated_types
            .iter()
            .any(|assoc| assoc.name == *member)
            .then_some(InterfaceMemberKind::AssociatedType),
        MemberNamespace::Value => {
            if fields.iter().any(|(field, ..)| field == member) {
                return Some(InterfaceMemberKind::Value(ValueMemberKind::Field));
            }
            required_methods
                .iter()
                .chain(default_methods)
                .any(|method| method.name == *member)
                .then_some(InterfaceMemberKind::Value(ValueMemberKind::Method))
        }
    }
}

pub fn interface_declared_kind(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
    name: &Name,
    ns: MemberNamespace,
) -> Option<InterfaceMemberKind> {
    if let Some(row @ crate::package_interface::ExportedType::Interface { .. }) =
        crate::package_interface::mounted_type_row(db, qtn)
    {
        return mounted_declared_kind(row, name, ns);
    }
    let loc = projection_interface_loc(db, qtn)?;
    let data = baml_compiler2_hir::item_data::interface_data(db, loc);
    match ns {
        MemberNamespace::Type => data
            .associated_types
            .iter()
            .any(|assoc| &assoc.name == name)
            .then_some(InterfaceMemberKind::AssociatedType),
        MemberNamespace::Value => {
            source_declared_value_kind(db, data, name).map(InterfaceMemberKind::Value)
        }
    }
}

fn projection_interface_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    match crate::facts::definition_of(db, qtn)? {
        Definition::Interface(loc) => Some(loc),
        _ => None,
    }
}

pub fn interface_base_without_member_pin(
    db: &dyn baml_compiler2_hir::Db,
    base_ty: &Ty,
    member: &Name,
) -> Option<DeclName> {
    use baml_type::normalize::TypeContext as _;
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    let mut seen: FxHashSet<DeclName> = FxHashSet::default();
    let mut current = base_ty.clone();
    loop {
        match current {
            Ty::Interface(qtn, _, pins) => {
                return (!pins.iter().any(|(name, _)| name == member)).then_some(qtn);
            }
            Ty::TypeAlias(qtn) => {
                if !seen.insert(qtn.clone()) {
                    return None;
                }
                current = facts.alias_def(&qtn)?;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn qtn(namespace: &[&str], name: &str) -> DeclName {
        crate::test_heads::new(
            Name::new("user"),
            namespace.iter().map(|part| Name::new(*part)).collect(),
            Name::new(name),
        )
    }

    fn class(namespace: &[&str], name: &str, args: Vec<Ty>) -> Ty {
        Ty::Class(qtn(namespace, name), args.into())
    }

    fn interface(name: &str, args: Vec<Ty>) -> Ty {
        Ty::Interface(qtn(&[], name), args.into(), Box::new([]))
    }

    fn int() -> Ty {
        Ty::Int
    }

    fn string() -> Ty {
        Ty::String
    }

    fn type_var(name: &str) -> Ty {
        Ty::TypeVar(param(name))
    }

    fn param(name: &str) -> ParamTy {
        ParamTy::new(0, Name::new(name))
    }

    #[test]
    fn match_ty_pattern_rejects_repeated_type_var_conflict() {
        let pattern = class(&[], "Pair", vec![type_var("T"), type_var("T")]);
        let good = class(&[], "Pair", vec![int(), int()]);
        let bad = class(&[], "Pair", vec![int(), string()]);
        let params = vec![param("T")];

        assert!(
            match_ty_patterns(
                &[(&pattern, &good)],
                &params,
                &crate::test_heads::no_aliases()
            )
            .is_some()
        );
        assert!(
            match_ty_patterns(
                &[(&pattern, &bad)],
                &params,
                &crate::test_heads::no_aliases()
            )
            .is_none()
        );
    }

    #[test]
    fn match_ty_pattern_matches_enum_variant_against_enum() {
        let side = Ty::Enum(qtn(&[], "Side"));
        let side_left = Ty::EnumVariant(qtn(&[], "Side"), Name::new("Left"));
        let other = Ty::EnumVariant(qtn(&[], "Coin"), Name::new("Heads"));
        let aliases: std::collections::HashMap<DeclName, Ty> = std::collections::HashMap::default();

        assert!(
            match_ty_patterns(
                &[(&side, &side_left)],
                &[],
                &crate::test_heads::alias_ctx(&aliases)
            )
            .is_some(),
            "`Side.Left` should match a `for Side` pattern",
        );
        assert!(
            match_ty_patterns(
                &[(&side, &other)],
                &[],
                &crate::test_heads::alias_ctx(&aliases)
            )
            .is_none(),
            "a variant of a *different* enum must not match",
        );
    }

    #[test]
    fn match_ty_pattern_handles_nested_interface_args() {
        let pattern = interface("Container", vec![Ty::List(Box::new(type_var("T")))]);
        let actual = interface("Container", vec![Ty::List(Box::new(int()))]);
        let params = vec![param("T")];

        let bindings = match_ty_patterns(
            &[(&pattern, &actual)],
            &params,
            &crate::test_heads::no_aliases(),
        )
        .expect("nested list arg should bind T");
        assert_eq!(bindings.get(&param("T")), Some(&int()));
    }

    #[test]
    fn contains_bound_typevar_checks_interface_associated_bindings() {
        let ty = Ty::Interface(
            qtn(&[], "Source"),
            Box::new([]),
            Box::new([(Name::new("Item"), Ty::List(Box::new(type_var("T"))))]),
        );

        assert!(contains_bound_typevar(&ty, &[param("T")]));
        assert!(!contains_bound_typevar(&ty, &[param("U")]));
    }

    #[test]
    fn match_ty_pattern_uses_full_qualified_type_names() {
        let pattern = class(&["alpha"], "Thing", vec![]);
        let same_short_name = class(&["beta"], "Thing", vec![]);

        assert!(
            match_ty_patterns(
                &[(&pattern, &same_short_name)],
                &[],
                &crate::test_heads::no_aliases()
            )
            .is_none(),
            "same short name in different namespaces must not match"
        );
    }

    #[test]
    fn match_ty_pattern_unions_are_order_insensitive_with_bindings() {
        let pattern = Ty::Union(Box::new([type_var("T"), string()]));
        let actual = Ty::Union(Box::new([string(), int()]));
        let params = vec![param("T")];

        let bindings = match_ty_patterns(
            &[(&pattern, &actual)],
            &params,
            &crate::test_heads::no_aliases(),
        )
        .expect("union members should be matched by type, not position");
        assert_eq!(bindings.get(&param("T")), Some(&int()));
    }

    #[derive(Default)]
    struct TestAliasMap {
        aliases: std::collections::HashMap<DeclName, Ty>,
        generic: std::collections::HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    }

    impl baml_type::unify::AliasMap for TestAliasMap {
        fn get(&self, name: &DeclName) -> Option<&Ty> {
            self.aliases.get(name)
        }

        fn get_generic(&self, name: &DeclName) -> Option<(&[ParamTy], &Ty)> {
            self.generic
                .get(name)
                .map(|(params, body)| (params.as_slice(), body))
        }
    }

    #[test]
    fn match_ty_pattern_expands_nested_generic_alias_in_pattern_and_concrete() {
        let mut aliases = TestAliasMap::default();
        let id_qtn = qtn(&[], "Id");
        let wrap_qtn = qtn(&[], "Wrap");
        let int_list_qtn = qtn(&[], "IntList");
        aliases
            .generic
            .insert(id_qtn.clone(), (vec![param("T")], type_var("T")));
        aliases.generic.insert(
            wrap_qtn.clone(),
            (vec![param("T")], Ty::List(Box::new(type_var("T")))),
        );
        aliases
            .aliases
            .insert(int_list_qtn.clone(), Ty::List(Box::new(int())));

        let pattern = class(
            &[],
            "Box",
            vec![Ty::GenericTypeAlias(
                id_qtn.clone(),
                Box::new([type_var("T")]),
            )],
        );
        let actual = class(&[], "Box", vec![int()]);
        let params = vec![param("T")];
        let bindings = match_ty_patterns(
            &[(&pattern, &actual)],
            &params,
            &crate::test_heads::alias_ctx(&aliases),
        )
        .expect("nested generic alias in pattern should expand and bind T");
        assert_eq!(bindings.get(&param("T")), Some(&int()));

        let double_id_pattern = class(
            &[],
            "Box",
            vec![Ty::GenericTypeAlias(
                id_qtn.clone(),
                Box::new([Ty::GenericTypeAlias(id_qtn, Box::new([type_var("T")]))]),
            )],
        );
        let PatternMatchResult::Matched(double_bindings) = match_ty_patterns_checked(
            &[(&double_id_pattern, &actual)],
            &params,
            &crate::test_heads::alias_ctx(&aliases),
        ) else {
            panic!("Box<Id<Id<T>>> should match Box<int> without tripping head cycle guard");
        };
        assert_eq!(double_bindings.get(&param("T")), Some(&int()));

        let wrap_pattern = class(
            &[],
            "Box",
            vec![Ty::GenericTypeAlias(wrap_qtn, Box::new([type_var("T")]))],
        );
        let alias_actual = class(&[], "Box", vec![Ty::TypeAlias(int_list_qtn)]);
        let wrap_bindings = match_ty_patterns(
            &[(&wrap_pattern, &alias_actual)],
            &params,
            &crate::test_heads::alias_ctx(&aliases),
        )
        .expect("nested generic alias in pattern should match nested alias in concrete");
        assert_eq!(wrap_bindings.get(&param("T")), Some(&int()));
    }

    #[test]
    fn match_ty_pattern_handles_65_nested_wrap_aliases() {
        let mut aliases = TestAliasMap::default();
        let wrap_qtn = qtn(&[], "Wrap");
        aliases.generic.insert(
            wrap_qtn.clone(),
            (vec![param("T")], Ty::List(Box::new(type_var("T")))),
        );
        let nest = |mut ty: Ty, n: usize, f: fn(Ty) -> Ty| {
            for _ in 0..n {
                ty = f(ty);
            }
            ty
        };
        let mut nested_wrap = type_var("T");
        for _ in 0..65 {
            nested_wrap = Ty::GenericTypeAlias(wrap_qtn.clone(), Box::new([nested_wrap]));
        }
        let pattern = class(&[], "Box", vec![nested_wrap]);
        let actual = class(&[], "Box", vec![nest(int(), 65, |t| Ty::List(Box::new(t)))]);
        let shorter = class(&[], "Box", vec![nest(int(), 64, |t| Ty::List(Box::new(t)))]);
        let ctx = crate::test_heads::alias_ctx(&aliases);
        let params = [param("T")];

        let PatternMatchResult::Matched(bindings) =
            match_ty_patterns_checked(&[(&pattern, &actual)], &params, &ctx)
        else {
            panic!("expected Box<Wrap^65<T>> to match 65 list layers");
        };
        assert_eq!(bindings.get(&param("T")), Some(&int()));
        assert_eq!(
            match_ty_patterns_checked(&[(&pattern, &shorter)], &params, &ctx),
            PatternMatchResult::Mismatch
        );
    }

    #[test]
    fn match_ty_pattern_terminates_on_cyclic_generic_alias() {
        let mut aliases = TestAliasMap::default();
        let (loop_qtn, bad_qtn) = (qtn(&[], "Loop"), qtn(&[], "Bad"));
        aliases.generic.insert(
            loop_qtn.clone(),
            (
                vec![param("T")],
                Ty::List(Box::new(Ty::GenericTypeAlias(
                    loop_qtn.clone(),
                    Box::new([type_var("T")]),
                ))),
            ),
        );
        aliases.generic.insert(
            bad_qtn.clone(),
            (
                vec![param("T")],
                Ty::GenericTypeAlias(
                    bad_qtn.clone(),
                    Box::new([Ty::List(Box::new(type_var("T")))]),
                ),
            ),
        );
        let ctx = crate::test_heads::alias_ctx(&aliases);
        let params = [param("T")];
        let pattern = Ty::GenericTypeAlias(loop_qtn.clone(), Box::new([type_var("T")]));
        let actual = Ty::GenericTypeAlias(loop_qtn, Box::new([int()]));
        assert_eq!(
            match_ty_patterns_checked(&[(&pattern, &actual)], &params, &ctx),
            PatternMatchResult::Exhausted
        );
        assert!(match_ty_patterns(&[(&pattern, &actual)], &params, &ctx).is_none());

        let bad_pattern = Ty::GenericTypeAlias(bad_qtn, Box::new([type_var("T")]));
        assert_eq!(
            match_ty_patterns_checked(&[(&bad_pattern, &int())], &params, &ctx),
            PatternMatchResult::Exhausted
        );
    }
}

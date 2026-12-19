use baml_compiler2_hir::{loc::ImplLoc, package::lang_roots};
use baml_type::{
    DeclName, Name, ParamTy,
    interned::{
        ClosedInterface, ClosedTy, InferInterface, InferTy, InterfaceVocabulary, Ty, TyVocabulary,
    },
    normalize::{TypeContext, equivalent_interned},
};
use rustc_hash::FxHashMap;

use crate::{
    extern_loc::{
        ExternImplLoc, exported_impl_identity, extern_impl_block, extern_impl_facts,
        extern_impl_method,
    },
    interfaces::{MAX_ALIAS_STEPS, PatternMatch},
};

pub(crate) const BLANKET_IMPL_BOUND_DEPTH: u32 = 16;

pub fn interned_ty(ty: &baml_type::Ty) -> Ty {
    Ty::from_plain(ty)
}

pub fn try_interned_ty(ty: &baml_type::Ty) -> Option<Ty> {
    (!ty.as_lowering_ty().contains_error()).then(|| Ty::from_plain(ty))
}

fn subject_head_is_implementor(db: &dyn baml_compiler2_hir::Db, ty: &baml_type::Ty) -> bool {
    subject_head_is_implementor_with(
        ty,
        |name| crate::facts::uncached_alias_def(db, name),
        |name| crate::facts::uncached_generic_alias_template(db, name),
    )
}

fn subject_head_is_implementor_with(
    ty: &baml_type::Ty,
    mut alias_def: impl FnMut(&DeclName) -> Option<baml_type::Ty>,
    mut generic_alias_template: impl FnMut(&DeclName) -> Option<(Vec<ParamTy>, baml_type::Ty)>,
) -> bool {
    let mut frames: Vec<FxHashMap<ParamTy, (baml_type::Ty, usize)>> = vec![FxHashMap::default()];
    let mut head = ty.clone();
    let mut frame = 0usize;
    let mut alias_steps = 0usize;

    loop {
        match head {
            baml_type::Ty::TypeAlias(ref name) if alias_steps < 64 => {
                let Some(expanded) = alias_def(name) else {
                    break;
                };
                alias_steps += 1;
                frame = 0;
                head = expanded;
            }
            baml_type::Ty::GenericTypeAlias(ref name, ref args) if alias_steps < 64 => {
                let Some((params, body)) = generic_alias_template(name) else {
                    break;
                };
                alias_steps += 1;
                let parent = frame;
                frame = frames.len();
                frames.push(
                    params
                        .into_iter()
                        .zip(args.iter().cloned())
                        .map(|(param, arg)| (param, (arg, parent)))
                        .collect(),
                );
                head = body;
            }
            baml_type::Ty::TypeVar(ref param) => {
                let Some((bound_ty, bound_frame)) = frames[frame].get(param).cloned() else {
                    break;
                };
                head = bound_ty;
                frame = bound_frame;
            }
            _ => break,
        }
    }
    head.is_valid_impl_subject()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImplFacts<'db> {
    pub header: ImplHeader,
    pub methods: Vec<baml_compiler2_hir::loc::FunctionLoc<'db>>,
}

impl std::ops::Deref for ImplFacts<'_> {
    type Target = ImplHeader;

    fn deref(&self) -> &ImplHeader {
        &self.header
    }
}

macro_rules! owned_salsa_value {
    ($ty:ident) => {
        #[allow(unsafe_code)]
        unsafe impl salsa::SalsaValue for $ty<'_> {}
    };
}

owned_salsa_value!(ImplFacts);

#[derive(Debug, Clone, PartialEq)]
pub enum ImplHeaderResolution<'db> {
    Unresolved,
    Poisoned {
        unconstrained: Vec<Name>,
    },
    NotImplementor {
        target: baml_type::Ty,
        facts: ImplFacts<'db>,
    },
    Resolved(ImplFacts<'db>),
}

impl<'db> ImplHeaderResolution<'db> {
    pub fn resolved(&self) -> Option<&ImplFacts<'db>> {
        match self {
            Self::Resolved(facts) => Some(facts),
            Self::Unresolved | Self::Poisoned { .. } | Self::NotImplementor { .. } => None,
        }
    }

    pub fn for_display(&self) -> Option<&ImplFacts<'db>> {
        match self {
            Self::Resolved(facts) | Self::NotImplementor { facts, .. } => Some(facts),
            Self::Unresolved | Self::Poisoned { .. } => None,
        }
    }
}

owned_salsa_value!(ImplHeaderResolution);

#[salsa::tracked(returns(ref))]
pub fn impl_facts<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> ImplHeaderResolution<'db> {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let file = block.file(db);

    let mut not_implementor: Option<baml_type::Ty> = None;
    let frame = crate::lower::impl_frame(db, block);
    let bounds_map = crate::lower::impl_generic_bounds(db, block);
    let param_bounds: Vec<Vec<baml_type::Interface>> = frame
        .iter()
        .map(|param| bounds_map.get(param).cloned().unwrap_or_default())
        .collect();
    let ctx = crate::lower::lower_ctx_for_file(db, file)
        .with_frame(frame.clone())
        .with_bounds(bounds_map.clone());
    let for_ty_plain =
        crate::lower::reject_holes(&ctx.lower_type_ref(&data.type_refs, data.for_target));
    let for_ty_pattern = if subject_head_is_implementor(db, &for_ty_plain) {
        ClosedTy::from_plain(&for_ty_plain)
    } else {
        not_implementor = Some(for_ty_plain);
        ClosedTy::from_plain(&baml_type::Ty::error())
    };
    let params = frame;
    if let baml_compiler2_hir::type_ref::TypeRefKind::Path { path, .. } =
        &data.type_refs.get(data.interface_target).kind
        && let [first, _, ..] = path.segments()
        && let baml_compiler2_hir::package::PathHead::Plain =
            ctx.type_path_head(path.origin(), path.segments())
        && ctx.lexical_generic(first).is_none()
        && baml_compiler2_hir::namespace::namespace_declares(
            db,
            file.source_root(db),
            ctx.namespace_context(),
            first,
        )
    {
        return ImplHeaderResolution::Unresolved;
    }
    let Some(interface) = crate::lower::reject_holes(&ctx.lower_type_ref_at(
        &data.type_refs,
        data.interface_target,
        crate::lower::TypePosition::ConstraintHead,
    ))
    .as_interface() else {
        return ImplHeaderResolution::Unresolved;
    };
    let interface = ClosedInterface::from_constraint(&interface);
    let unconstrained: Vec<Name> = if not_implementor.is_some() {
        Vec::new()
    } else {
        params
            .iter()
            .filter(|param| {
                !crate::infer::ty_mentions_param(&for_ty_pattern, param)
                    && !interface
                        .generics
                        .iter()
                        .any(|arg| crate::infer::ty_mentions_param(arg, param))
            })
            .map(|param| param.name().clone())
            .collect()
    };
    if !unconstrained.is_empty() {
        return ImplHeaderResolution::Poisoned { unconstrained };
    }
    let associated_types = if let Some(crate::package_interface::ExportedType::Interface {
        self_param,
        generic_params: interface_params,
        associated_types: declared_associated_types,
        ..
    }) = crate::package_interface::mounted_type_row(db, &interface.name)
    {
        let interface = interface.to_plain();
        let for_ty = for_ty_pattern.to_plain();
        let self_var = baml_type::Ty::TypeVar(self_param.clone());
        let mut value_scope = params.clone();
        value_scope.push(self_param.clone());
        let mut value_bindings: baml_type::unify::TypeBindings = params
            .iter()
            .map(|param| (param.clone(), baml_type::Ty::TypeVar(param.clone())))
            .collect();
        value_bindings.insert(self_param.clone(), for_ty.clone());
        let mut resolved_pins: Vec<(Name, baml_type::Ty)> = Vec::new();

        for associated_type in declared_associated_types {
            let ty = if let Some(binding) = data
                .associated_type_bindings
                .iter()
                .find(|binding| binding.name == associated_type.name)
                && let Some(type_ref) = binding.type_ref
            {
                let mut bounds = bounds_map.clone();
                bounds.insert(
                    self_param.clone(),
                    vec![baml_type::Interface::new(
                        interface.name.clone(),
                        interface.generics.clone(),
                        resolved_pins.clone().into(),
                    )],
                );
                let lowered = crate::lower::reject_holes(
                    &crate::lower::lower_ctx_for_file(db, file)
                        .with_frame(value_scope.clone())
                        .with_bounds(bounds)
                        .with_self_ty(Some(self_var.clone()))
                        .lower_type_ref(&data.type_refs, type_ref),
                );
                baml_type::unify::substitute_ty(&lowered, &value_bindings)
            } else if let Some(default) = &associated_type.default {
                crate::interfaces::realize_associated_default(
                    default,
                    interface_params,
                    &interface.generics,
                    self_param,
                    &for_ty,
                )
            } else {
                continue;
            };
            let ty = crate::interfaces::collapse_self_assoc_projections(
                &ty,
                &[&self_var, &for_ty],
                Some(&interface.name),
                &interface.generics,
                &resolved_pins,
            );
            resolved_pins.push((associated_type.name.clone(), ty));
        }

        resolved_pins
            .into_iter()
            .map(|(name, ty)| (name, ClosedTy::from_plain(&ty)))
            .collect()
    } else {
        data.associated_type_bindings
            .iter()
            .filter_map(|binding| {
                binding.type_ref.map(|type_ref| {
                    (
                        binding.name.clone(),
                        ClosedTy::from_plain(&crate::lower::reject_holes(
                            &ctx.lower_type_ref(&data.type_refs, type_ref),
                        )),
                    )
                })
            })
            .collect()
    };

    let facts = ImplFacts {
        header: ImplHeader {
            interface,
            for_ty_pattern,
            generic_params: params
                .into_iter()
                .zip(param_bounds.iter().map(|bounds| {
                    bounds
                        .iter()
                        .map(ClosedInterface::from_constraint)
                        .collect::<Vec<_>>()
                }))
                .collect(),
            associated_types,
        },
        methods: data.methods.clone(),
    };
    match not_implementor {
        Some(target) => ImplHeaderResolution::NotImplementor { target, facts },
        None => ImplHeaderResolution::Resolved(facts),
    }
}

#[salsa::tracked(returns(ref))]
pub fn package_impl_locs(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> Vec<ImplLoc<'_>> {
    let mut out = Vec::new();
    for file in package.files(db) {
        out.extend(
            baml_compiler2_hir::item_data::file_impls(db, *file)
                .iter()
                .copied(),
        );
    }
    out
}

#[salsa::tracked(returns(ref))]
pub fn impls_naming_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<ImplLoc<'db>> {
    let name = &baml_compiler2_hir::item_data::interface_data(db, interface).name;
    let target = crate::lower::qualify_def(
        db,
        baml_compiler2_hir::contributions::Definition::Interface(interface),
        name,
    );
    let mut out = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, viewer) {
        for &block in package_impl_locs(db, package) {
            let Some(facts) = impl_facts(db, block).resolved() else {
                continue;
            };
            if facts.interface.name == target {
                out.push(block);
            }
        }
    }
    out
}

pub(crate) struct AliasOnlyFacts<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    memoized: Option<crate::facts::Facts<'db>>,
}

impl<'db> AliasOnlyFacts<'db> {
    pub(crate) fn new(db: &'db dyn baml_compiler2_hir::Db) -> AliasOnlyFacts<'db> {
        AliasOnlyFacts { db, memoized: None }
    }

    fn memoized(db: &'db dyn baml_compiler2_hir::Db) -> AliasOnlyFacts<'db> {
        AliasOnlyFacts {
            db,
            memoized: Some(crate::facts::Facts::judging(
                db,
                rustc_hash::FxHashMap::default(),
            )),
        }
    }
}

impl TypeContext for AliasOnlyFacts<'_> {
    fn well_known(&self, head: baml_type::normalize::WellKnownHead) -> Option<DeclName> {
        baml_type::normalize::well_known_decl(
            baml_compiler2_hir::package::lang_roots(self.db),
            head,
        )
    }
    fn alias_def(&self, name: &DeclName) -> Option<baml_type::Ty> {
        self.memoized.as_ref().map_or_else(
            || crate::facts::uncached_alias_def(self.db, name),
            |facts| facts.alias_def(name),
        )
    }
    fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, baml_type::Ty)> {
        self.memoized.as_ref().map_or_else(
            || crate::facts::uncached_generic_alias_template(self.db, name),
            |facts| facts.generic_alias_template(name),
        )
    }
    fn enum_variants(&self, name: &DeclName) -> Option<Vec<Name>> {
        self.memoized.as_ref().map_or_else(
            || crate::facts::uncached_enum_variants(self.db, name),
            |facts| facts.enum_variants(name),
        )
    }
    fn implements_interface(&self, _: &baml_type::Ty, _: &baml_type::Interface) -> bool {
        false
    }
    fn type_var_bound(&self, _: &ParamTy) -> Vec<baml_type::Interface> {
        Vec::new()
    }
    fn interface_requires(&self, _: &baml_type::Interface, _: &baml_type::Interface) -> bool {
        false
    }
    fn associated_type_bound(
        &self,
        _: &baml_type::Interface,
        _: Name,
    ) -> Vec<baml_type::Interface> {
        Vec::new()
    }
    fn project(
        &self,
        _: &baml_type::Ty,
        _: &baml_type::Interface,
        _: &Name,
        _: u32,
    ) -> baml_type::normalize::ProjectionStep {
        baml_type::normalize::ProjectionStep::Opaque
    }
}

pub(crate) fn is_concrete_receiver(ty: &Ty) -> bool {
    matches!(
        ty.kind(),
        InferTy::Class(..)
            | InferTy::Enum(..)
            | InferTy::Int
            | InferTy::Bigint
            | InferTy::Float
            | InferTy::String
            | InferTy::Bool
            | InferTy::Null
            | InferTy::Uint8Array
            | InferTy::List(..)
            | InferTy::Map { .. }
            | InferTy::Future(..)
            | InferTy::Type
            | InferTy::Resource
            | InferTy::PromptAst
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImplHeader {
    pub interface: baml_type::interned::ClosedInterface,
    pub for_ty_pattern: baml_type::interned::ClosedTy,
    pub generic_params: Vec<(ParamTy, Vec<baml_type::interned::ClosedInterface>)>,
    pub associated_types: Vec<(Name, baml_type::interned::ClosedTy)>,
}

#[derive(Clone, PartialEq)]
pub enum ResolvedImplFacts<'db> {
    Source {
        block: ImplLoc<'db>,
        facts: &'db ImplFacts<'db>,
    },
    External {
        block: ExternImplLoc<'db>,
        facts: &'db ImplHeader,
    },
}

impl<'db> ResolvedImplFacts<'db> {
    pub fn block(&self) -> crate::extern_loc::ImplRef<'db> {
        match self {
            Self::Source { block, .. } => baml_compiler2_hir::loc::DeclRef::Source(*block),
            Self::External { block, .. } => baml_compiler2_hir::loc::DeclRef::External(*block),
        }
    }
}

impl std::ops::Deref for ResolvedImplFacts<'_> {
    type Target = ImplHeader;

    fn deref(&self) -> &ImplHeader {
        match self {
            Self::Source { facts, .. } => facts,
            Self::External { facts, .. } => facts,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct ResolvedImpl<'db> {
    pub facts: ResolvedImplFacts<'db>,
    pub bindings: FxHashMap<ParamTy, Ty>,
}

#[derive(Clone, PartialEq)]
struct CachedResolvedImpl<'db> {
    block: crate::extern_loc::ImplRef<'db>,
    bindings: FxHashMap<ParamTy, Ty>,
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CachedResolvedImpl<'_> {}

impl ResolvedImpl<'_> {
    pub fn implemented(&self) -> InferInterface {
        self.facts
            .interface
            .as_reference()
            .substitute_bindings(&self.bindings)
    }

    pub fn implemented_view(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        self_ty: &Ty,
    ) -> InferInterface {
        let header = self.implemented();
        let declared: Vec<baml_type::Name> = {
            match crate::facts::definition_of(db, &header.name) {
                Some(baml_compiler2_hir::contributions::Definition::Interface(loc)) => {
                    baml_compiler2_hir::item_data::interface_data(db, loc)
                        .associated_types
                        .iter()
                        .map(|assoc| assoc.name.clone())
                        .collect()
                }
                _ => match crate::package_interface::mounted_type_row(db, &header.name) {
                    Some(crate::package_interface::ExportedType::Interface {
                        associated_types,
                        ..
                    }) => associated_types
                        .iter()
                        .map(|assoc| assoc.name.clone())
                        .collect(),
                    _ => return header,
                },
            }
        };
        let associated_types = declared
            .into_iter()
            .filter_map(|member| resolved_pin(db, self, self_ty, &member).map(|pin| (member, pin)))
            .collect();
        InferInterface::new(header.name.clone(), header.generics, associated_types)
    }
}

impl<'db> ResolvedImpl<'db> {
    pub fn provided_method(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        name: &Name,
    ) -> Option<crate::extern_loc::FunctionRef<'db>> {
        match &self.facts {
            ResolvedImplFacts::Source { facts, .. } => facts
                .methods
                .iter()
                .copied()
                .find(|&method| {
                    baml_compiler2_hir::item_data::function_data(db, method).name == *name
                })
                .map(baml_compiler2_hir::loc::DeclRef::Source),
            ResolvedImplFacts::External { block, .. } => {
                extern_impl_method(db, *block, name).map(baml_compiler2_hir::loc::DeclRef::External)
            }
        }
    }

    pub fn block(&self) -> crate::extern_loc::ImplRef<'db> {
        self.facts.block()
    }

    pub fn realized_frame(&self) -> Vec<Ty> {
        self.facts
            .generic_params
            .iter()
            .map(|(param, _)| {
                self.bindings.get(param).cloned().unwrap_or_else(|| {
                    unreachable!("matched impl left generic `{}` unbound", param.name())
                })
            })
            .collect()
    }

    pub fn method_with_frame(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        self_ty: &Ty,
        name: &Name,
    ) -> Option<(crate::extern_loc::FunctionRef<'db>, Vec<Ty>)> {
        if let Some(provided) = self.provided_method(db, name) {
            return Some((provided, self.realized_frame()));
        }
        let implemented = self.implemented();
        let default = interface_default_body(db, &implemented.name, name)?;
        let mut frame = Vec::with_capacity(1 + implemented.generics.len());
        frame.push(self_ty.clone());
        frame.extend(implemented.generics.iter().cloned());
        Some((default, frame))
    }
}

pub fn interface_default_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    name: &Name,
) -> Option<crate::extern_loc::FunctionRef<'db>> {
    let Some(baml_compiler2_hir::contributions::Definition::Interface(source)) =
        crate::facts::definition_of(db, interface)
    else {
        return crate::extern_loc::extern_interface_default(db, interface, name)
            .map(baml_compiler2_hir::loc::DeclRef::External);
    };
    baml_compiler2_hir::item_data::interface_data(db, source)
        .methods
        .iter()
        .copied()
        .find(|&method| {
            baml_compiler2_hir::item_data::function_data(db, method).name == *name
                && baml_compiler2_hir::item_data::function_has_body(db, method)
        })
        .map(baml_compiler2_hir::loc::DeclRef::Source)
}

pub(crate) fn resolved_pin(
    db: &dyn baml_compiler2_hir::Db,
    resolved: &ResolvedImpl<'_>,
    self_ty: &Ty,
    member: &Name,
) -> Option<Ty> {
    if let Some((_, declared)) = resolved
        .facts
        .associated_types
        .iter()
        .find(|(name, _)| name == member)
    {
        return Some(declared.as_ty().substitute_bindings(&resolved.bindings));
    }
    realized_assoc_default(db, &resolved.implemented(), self_ty, member)
}

pub(crate) fn realized_assoc_default(
    db: &dyn baml_compiler2_hir::Db,
    target: &InferInterface,
    self_ty: &Ty,
    member: &Name,
) -> Option<Ty> {
    if let Some(crate::package_interface::ExportedType::Interface {
        generic_params,
        associated_types,
        ..
    }) = crate::package_interface::mounted_type_row(db, &target.name)
    {
        let default = associated_types
            .iter()
            .find(|assoc| &assoc.name == member)?
            .default
            .as_ref()?;
        let instantiation = crate::method_resolution::interface_instantiation(
            self_ty,
            target,
            generic_params.len(),
        )?;
        return Some(crate::lower::substitute_params(
            &Ty::from_plain(default),
            &instantiation,
        ));
    }
    let (interface, data) = assoc_realization_env(db, target)?;
    let lowered = crate::lower::interface_assoc_default(db, interface, member.clone())
        .0
        .as_ref()?;
    let instantiation = crate::method_resolution::interface_instantiation(
        self_ty,
        target,
        data.generic_params.len(),
    )?;
    Some(crate::lower::substitute_params(
        &interned_ty(lowered),
        &instantiation,
    ))
}

pub(crate) fn eq_admitted(a: &Ty, b: &Ty, eq: &impl TypeContext) -> bool {
    let (Ok(a), Ok(b)) = (
        baml_type::interned::ClosedTy::try_from(a),
        baml_type::interned::ClosedTy::try_from(b),
    ) else {
        return false;
    };
    equivalent_interned(&a, &b, eq)
}

pub(crate) fn realized_assoc_bound_plain(
    db: &dyn baml_compiler2_hir::Db,
    target: &baml_type::Interface,
    self_ty: &baml_type::Ty,
    member: &Name,
) -> Option<baml_type::Ty> {
    let target = InferInterface::from_constraint(target);
    let self_ty = Ty::from_plain(self_ty);
    let bound = realized_assoc_bound(db, &target, &self_ty, member)?;
    Some(
        baml_type::interned::ClosedTy::try_from(&bound)
            .unwrap_or_else(|_| unreachable!("closed inputs realize to a closed bound"))
            .to_plain(),
    )
}

pub(crate) fn realized_assoc_bound(
    db: &dyn baml_compiler2_hir::Db,
    target: &InferInterface,
    self_ty: &Ty,
    member: &Name,
) -> Option<Ty> {
    if let Some(crate::package_interface::ExportedType::Interface {
        generic_params,
        associated_types,
        ..
    }) = crate::package_interface::mounted_type_row(db, &target.name)
    {
        let bound = associated_types
            .iter()
            .find(|assoc| &assoc.name == member)?
            .bound
            .as_ref()?;
        let instantiation = crate::method_resolution::interface_instantiation(
            self_ty,
            target,
            generic_params.len(),
        )?;
        let bound_ty = Ty::intern(InferTy::Interface(
            bound.name.clone(),
            bound.generics.iter().map(Ty::from_plain).collect(),
            bound
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                .collect(),
        ));
        return Some(crate::lower::substitute_params(&bound_ty, &instantiation));
    }
    let (interface, data) = assoc_realization_env(db, target)?;
    let lowered = crate::lower::interface_assoc_bound(db, interface, member.clone())
        .0
        .as_ref()?;
    let instantiation = crate::method_resolution::interface_instantiation(
        self_ty,
        target,
        data.generic_params.len(),
    )?;
    Some(crate::lower::substitute_params(
        &interned_ty(lowered),
        &instantiation,
    ))
}

fn assoc_realization_env<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    target: &InferInterface,
) -> Option<(
    baml_compiler2_hir::loc::InterfaceLoc<'db>,
    &'db baml_compiler2_hir::item_data::InterfaceData<'db>,
)> {
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    let Some(baml_compiler2_hir::contributions::Definition::Interface(interface)) =
        facts.definition_of(&target.name)
    else {
        return None;
    };
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    Some((interface, data))
}

pub fn impl_views_for_type(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    concrete: &baml_type::Ty,
    structural: impl Fn(&DeclName) -> bool,
) -> Vec<baml_type::Interface> {
    let Some(interned) = try_interned_ty(concrete) else {
        return Vec::new();
    };
    let mut views: Vec<_> = impls_for_type(db, viewer, concrete)
        .into_iter()
        .map(|resolved| {
            let view = resolved.implemented_view(db, &interned);
            baml_type::Interface::try_from(&view)
                .unwrap_or_else(|_| unreachable!("realized view of a closed receiver is closed"))
        })
        .collect();
    let facts = crate::facts::Facts::new(db, viewer);
    for interface in structural_interface_candidates(db) {
        if !structural(&interface.name)
            || !structural_root_applies(db, &facts, &interned, &interface)
        {
            continue;
        }
        let view =
            baml_type::Interface::try_from(&interface).expect("structural interface is closed");
        if !views.contains(&view) {
            views.push(view);
        }
    }
    views
}

pub const REQUIRES_CLOSURE_FUEL: u32 = 64;

pub fn direct_requires_closure_plain(
    db: &dyn baml_compiler2_hir::Db,
    root: &baml_type::Interface,
    self_ty: &baml_type::Ty,
    fuel: u32,
) -> Vec<baml_type::Interface> {
    let root = InferInterface::from_constraint(root);
    let self_ty = interned_ty(self_ty);
    direct_requires_closure(db, &root, &self_ty, fuel)
        .into_iter()
        .map(|reference| {
            baml_type::Interface::try_from(&reference)
                .unwrap_or_else(|_| unreachable!("requires closure of closed inputs is closed"))
        })
        .collect()
}

pub fn impls_for_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    concrete: &baml_type::Ty,
) -> Vec<ResolvedImpl<'db>> {
    if let baml_type::Ty::Literal(literal, _) = concrete {
        let widened =
            baml_type::Ty::from_primitive(baml_type::PrimitiveType::from_literal(literal));
        return impls_for_type(db, viewer, &widened);
    }
    let key = ImplTypeKey::new(db, viewer, concrete.clone());
    let implementations: Vec<_> = impls_for_type_cached(db, key)
        .iter()
        .map(|cached| ResolvedImpl {
            facts: matched_impl_facts(db, cached.block),
            bindings: cached.bindings.clone(),
        })
        .filter(|resolved| {
            provides_concrete_members(lang_roots(db), &resolved.facts.interface.name)
        })
        .collect();
    implementations
}

pub(crate) fn provides_concrete_members(lang: baml_base::LangRoots, interface: &DeclName) -> bool {
    !interface.is_lang_root_type(lang, baml_base::LangPackage::Reflect, "AnyClass")
}

pub fn is_concrete_type_member(
    lang: baml_base::LangRoots,
    interface: &DeclName,
    member: &baml_type::Name,
) -> bool {
    member.as_str() == "type"
        && interface.is_lang_root_type(lang, baml_base::LangPackage::Baml, "Concrete")
}

pub(crate) fn demote_concrete_type_member<T>(
    lang: baml_base::LangRoots,
    member: &baml_type::Name,
    declarers: &mut Vec<T>,
    interface: impl Fn(&T) -> &DeclName,
) {
    let concrete = |declarer: &T| is_concrete_type_member(lang, interface(declarer), member);
    if declarers.iter().any(|declarer| !concrete(declarer)) {
        declarers.retain(|declarer| !concrete(declarer));
    }
}

fn derived_impl_allows(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &DeclName,
) -> bool {
    if !interface.is_lang_root_type(lang_roots(db), baml_base::LangPackage::Reflect, "AnyClass") {
        return true;
    }
    let Ok(concrete_closed) = baml_type::interned::ClosedTy::try_from(concrete) else {
        return false;
    };
    let normalized =
        baml_type::normalize::normalize_interned(&concrete_closed, &AliasOnlyFacts::new(db));
    matches!(normalized.kind(), InferTy::Class(..))
}

#[salsa::interned]
struct ImplTypeKey<'db> {
    #[returns(clone)]
    viewer: baml_base::SourceRoot,
    #[returns(ref)]
    concrete: baml_type::Ty,
}

fn impls_for_type_cycle_result<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _type_key: ImplTypeKey<'db>,
) -> Vec<CachedResolvedImpl<'db>> {
    Vec::new()
}

#[salsa::tracked(returns(ref), cycle_result = impls_for_type_cycle_result)]
fn impls_for_type_cached<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    type_key: ImplTypeKey<'db>,
) -> Vec<CachedResolvedImpl<'db>> {
    let concrete = interned_ty(type_key.concrete(db));
    if concrete.has_error() {
        return Vec::new();
    }
    let eq = AliasOnlyFacts::memoized(db);
    let concrete = expand_alias_head(&concrete, &eq);
    let mut out = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, type_key.viewer(db)) {
        for facts in package_impl_candidates(db, package) {
            let pattern = expand_alias_head(&facts.for_ty_pattern, &eq);
            let pattern_has_typevar = pattern.has_typevar();
            if !pattern_has_typevar && !eq_admitted(&pattern, &concrete, &eq) {
                continue;
            }
            let params: Vec<ParamTy> = facts
                .generic_params
                .iter()
                .map(|(param, _)| param.clone())
                .collect();
            if let InferTy::TypeVar(param) = pattern.kind()
                && params.contains(param)
                && !is_concrete_receiver(&concrete)
            {
                continue;
            }
            let mut bindings = FxHashMap::default();
            if pattern_has_typevar
                && match_pattern(&pattern, &concrete, &params, &mut bindings, &eq)
                    != PatternMatch::Matched
            {
                continue;
            }
            if bounds_hold(
                db,
                &facts,
                &bindings,
                BLANKET_IMPL_BOUND_DEPTH,
                &mut Vec::new(),
            ) != BoundCheck::Holds
            {
                continue;
            }
            let undetermined = |ty: &Ty| !pattern_fully_bound(ty, &params, &bindings);
            if facts.interface.generics.iter().any(&undetermined)
                || facts
                    .interface
                    .associated_types
                    .iter()
                    .any(|(_, ty)| undetermined(ty))
                || params.iter().any(|param| !bindings.contains_key(param))
            {
                continue;
            }
            debug_assert!(
                params.iter().all(|param| bindings.contains_key(param)),
                "accepted impl candidate left a declared generic unbound"
            );
            out.push(CachedResolvedImpl {
                block: facts.block(),
                bindings,
            });
        }
    }
    out
}

fn package_impl_candidates(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> impl Iterator<Item = ResolvedImplFacts<'_>> + '_ {
    let source = package_impl_locs(db, package)
        .iter()
        .filter_map(move |&block| {
            let facts = impl_facts(db, block).resolved()?;
            Some(ResolvedImplFacts::Source { block, facts })
        });
    let external = crate::package_interface::mounted_interface(db, package)
        .into_iter()
        .flat_map(move |interface| {
            interface.impls.iter().map(move |row| {
                let block = extern_impl_block(db, package, exported_impl_identity(row))
                    .unwrap_or_else(|| unreachable!("an exported impl row mints its block"));
                ResolvedImplFacts::External {
                    block,
                    facts: extern_impl_facts(db, block),
                }
            })
        });
    source.chain(external)
}

pub(crate) fn exported_impl_facts(row: &crate::package_interface::ExportedImpl) -> ImplHeader {
    let generic_params = row
        .generic_params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            let bounds = row
                .param_bounds
                .get(index)
                .into_iter()
                .flatten()
                .map(ClosedInterface::from_constraint)
                .collect();
            (param.clone(), bounds)
        })
        .collect();
    ImplHeader {
        interface: ClosedInterface::from_constraint(&row.interface),
        for_ty_pattern: ClosedTy::from_plain(&row.for_ty_pattern),
        generic_params,
        associated_types: row
            .associated_types
            .iter()
            .map(|(name, ty)| (name.clone(), ClosedTy::from_plain(ty)))
            .collect(),
    }
}

pub(crate) fn impl_candidates<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    goal: &Ty,
    interface_name: &DeclName,
) -> Vec<&'db ImplFacts<'db>> {
    let lang = lang_roots(db);
    let mut roots: Vec<baml_base::SourceRoot> = vec![interface_name.root()];
    collect_packages(lang, goal, &mut roots);
    roots.sort();
    roots.dedup();
    let mut out = Vec::new();
    for package in roots {
        for &block in package_impl_locs(db, package) {
            if let Some(facts) = impl_facts(db, block).resolved()
                && facts.interface.name == *interface_name
            {
                out.push(facts);
            }
        }
    }
    out
}

pub(crate) fn all_impl_facts(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
) -> Vec<&ImplFacts<'_>> {
    let mut out = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, viewer) {
        for &block in package_impl_locs(db, package) {
            if let Some(facts) = impl_facts(db, block).resolved() {
                out.push(facts);
            }
        }
    }
    out
}

const STRUCTURAL_INTERFACES: &[(&[&str], &str, baml_type::StructuralInterface)] = &[
    (&[], "ToString", baml_type::StructuralInterface::ToString),
    (&[], "ToJson", baml_type::StructuralInterface::ToJson),
    (&[], "FromJson", baml_type::StructuralInterface::FromJson),
    (&["ops"], "Equals", baml_type::StructuralInterface::Equals),
    (&["ops"], "Compare", baml_type::StructuralInterface::Compare),
];

pub(crate) fn is_json_alias(db: &dyn baml_compiler2_hir::Db, name: &DeclName) -> bool {
    lang_roots(db).is(baml_base::LangPackage::Baml, name.root())
        && name.namespace().iter().map(Name::as_str).eq(["json"])
        && name.name().as_str() == "json"
}

pub fn structural_interface(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<baml_type::StructuralInterface> {
    if !lang_roots(db).is(baml_base::LangPackage::Baml, name.root()) {
        return None;
    }
    STRUCTURAL_INTERFACES
        .iter()
        .find_map(|(namespace, item, kind)| {
            (name
                .namespace()
                .iter()
                .map(Name::as_str)
                .eq(namespace.iter().copied())
                && name.name().as_str() == *item)
                .then_some(*kind)
        })
}

pub(crate) fn structural_interface_roots(db: &dyn baml_compiler2_hir::Db) -> Vec<InferInterface> {
    let Some(root) = lang_roots(db).get(baml_base::LangPackage::Baml) else {
        return Vec::new();
    };
    STRUCTURAL_INTERFACES
        .iter()
        .filter(|(_, _, kind)| !kind.is_conditional())
        .map(|(namespace, item, _)| {
            InferInterface::new(
                DeclName::in_root(
                    root,
                    namespace.iter().map(Name::new).collect(),
                    Name::new(item),
                ),
                Box::new([]),
                Box::new([]),
            )
        })
        .collect()
}

pub(crate) fn is_structural_interface(
    db: &dyn baml_compiler2_hir::Db,
    interface: &InferInterface,
) -> bool {
    interface.generics.is_empty()
        && interface.associated_types.is_empty()
        && structural_interface(db, &interface.name).is_some_and(|kind| !kind.is_conditional())
}

pub(crate) fn applicable_structural_interface_roots(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    receiver: &Ty,
) -> Vec<InferInterface> {
    structural_interface_candidates(db)
        .into_iter()
        .filter(|interface| structural_root_applies(db, facts, receiver, interface))
        .collect()
}

pub(crate) fn structural_interface_candidates(
    db: &dyn baml_compiler2_hir::Db,
) -> Vec<InferInterface> {
    let mut roots = structural_interface_roots(db);
    roots.extend(compare_interface_root(db));
    roots
}

pub(crate) fn structural_root_applies(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    receiver: &Ty,
    interface: &InferInterface,
) -> bool {
    match structural_interface(db, &interface.name) {
        Some(baml_type::StructuralInterface::Compare) => {
            derived_tuple_compare(db, facts, receiver, interface) == Some(true)
        }
        _ => true,
    }
}

pub(crate) fn compare_interface_root(db: &dyn baml_compiler2_hir::Db) -> Option<InferInterface> {
    let root = lang_roots(db).get(baml_base::LangPackage::Baml)?;
    Some(InferInterface::new(
        DeclName::in_root(root, vec![Name::new("ops")], Name::new("Compare")),
        Box::new([]),
        Box::new([]),
    ))
}

pub(crate) fn conditional_structural_verdict(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    ty: &Ty,
    interface: &InferInterface,
) -> Option<bool> {
    if !interface.generics.is_empty() || !interface.associated_types.is_empty() {
        return None;
    }
    match structural_interface(db, &interface.name)? {
        baml_type::StructuralInterface::Compare => derived_tuple_compare(db, facts, ty, interface),
        _ => None,
    }
}

pub(crate) fn derived_tuple_compare(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    ty: &Ty,
    compare: &InferInterface,
) -> Option<bool> {
    fn slot(
        db: &dyn baml_compiler2_hir::Db,
        facts: &crate::facts::Facts<'_>,
        ty: &Ty,
        compare: &InferInterface,
        depth: u32,
    ) -> bool {
        use baml_type::normalize::TypeContext as _;
        if ty.has_infer() || ty.has_error() {
            return false;
        }
        let eq = AliasOnlyFacts::new(db);
        let ty = expand_alias_head(ty, &eq);
        let proves = |bound: &baml_type::Interface| {
            let bound = InferInterface::from_constraint(bound);
            head_matches(&bound, compare, &eq)
                || interface_requires(db, &bound, compare, &ty, REQUIRES_CLOSURE_FUEL)
        };
        match ty.kind() {
            InferTy::Tuple(slots) => {
                depth > 0
                    && slots
                        .iter()
                        .all(|inner| slot(db, facts, inner, compare, depth - 1))
            }
            InferTy::TypeVar(param) => facts.type_var_bound(param).iter().any(proves),
            InferTy::AssociatedTypeProjection {
                interface, member, ..
            } => baml_type::Interface::try_from(interface).is_ok_and(|interface| {
                facts
                    .associated_type_bound(&interface, member.clone())
                    .iter()
                    .any(proves)
            }),
            _ => resolve_impl(db, &ty, compare).is_some(),
        }
    }
    if ty.has_infer() || ty.has_error() {
        return None;
    }
    if structural_interface(db, &compare.name) != Some(baml_type::StructuralInterface::Compare) {
        return None;
    }
    let ty = expand_alias_head(ty, &AliasOnlyFacts::new(db));
    matches!(ty.kind(), InferTy::Tuple(_))
        .then(|| slot(db, facts, &ty, compare, BLANKET_IMPL_BOUND_DEPTH))
}

pub fn implements_interface(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> bool {
    resolve_implementation(db, concrete, interface).is_some()
}

pub enum ResolvedImplementation<'db> {
    Explicit(ResolvedImpl<'db>),
    StructuralDefault(baml_type::StructuralInterface),
}

pub fn resolve_implementation<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> Option<ResolvedImplementation<'db>> {
    if let Some(implementation) = resolve_impl(db, concrete, interface) {
        return Some(ResolvedImplementation::Explicit(implementation));
    }
    if concrete.has_infer()
        || concrete.has_error()
        || !interface.generics.is_empty()
        || !interface.associated_types.is_empty()
    {
        return None;
    }
    let kind = structural_interface(db, &interface.name)?;
    if kind.is_conditional()
        && conditional_structural_verdict(
            db,
            &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
            concrete,
            interface,
        ) != Some(true)
    {
        return None;
    }
    Some(ResolvedImplementation::StructuralDefault(kind))
}

#[derive(Clone, PartialEq)]
pub(crate) enum ImplResolution<'db> {
    Resolved(ResolvedImpl<'db>),
    NotFound,
    Exhausted,
}

pub(crate) fn resolve_impl_checked<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> ImplResolution<'db> {
    let admissible = |ty: &Ty| !ty.has_infer() && !ty.has_error();
    if !admissible(concrete)
        || !interface.generics.iter().all(admissible)
        || !interface
            .associated_types
            .iter()
            .all(|(_, ty)| admissible(ty))
    {
        return ImplResolution::NotFound;
    }
    let Some(concrete) =
        expand_alias_head_checked(concrete, &AliasOnlyFacts::new(db), &mut { MAX_ALIAS_STEPS })
    else {
        return ImplResolution::Exhausted;
    };
    if let InferTy::Literal(literal, _) = concrete.kind() {
        let widened = Ty::intern(crate::infer::literal_base(literal));
        return resolve_impl_checked(db, &widened, interface);
    }
    resolve_within_depth(
        db,
        &concrete,
        interface,
        BLANKET_IMPL_BOUND_DEPTH,
        &mut Vec::new(),
    )
}

pub fn resolve_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> Option<ResolvedImpl<'db>> {
    match resolve_impl_checked(db, concrete, interface) {
        ImplResolution::Resolved(resolved) => Some(resolved),
        ImplResolution::NotFound | ImplResolution::Exhausted => None,
    }
}

const MAX_ALIAS_EXPAND_DEPTH: usize = 64;

fn expand_alias_head_checked(ty: &Ty, aliases: &impl TypeContext, steps: &mut usize) -> Option<Ty> {
    let mut head = ty.clone();
    let mut head_active: Vec<Ty> = Vec::new();
    loop {
        match head.kind() {
            InferTy::TypeAlias(name) => {
                let Some(expanded) = aliases.alias_def(name) else {
                    break;
                };
                if head_active.contains(&head) || *steps == 0 {
                    return None;
                }
                *steps -= 1;
                let next = Ty::from_plain(&expanded);
                head_active.push(std::mem::replace(&mut head, next));
            }
            InferTy::GenericTypeAlias(name, args) => {
                let Some((params, body)) = aliases.generic_alias_template(name) else {
                    break;
                };
                if params.len() != args.len() {
                    break;
                }
                if head_active.contains(&head) || *steps == 0 {
                    return None;
                }
                *steps -= 1;
                let bindings: FxHashMap<ParamTy, Ty> =
                    params.into_iter().zip(args.iter().cloned()).collect();
                let next = Ty::from_plain(&body).substitute_bindings(&bindings);
                head_active.push(std::mem::replace(&mut head, next));
            }
            _ => break,
        }
    }
    Some(head)
}

pub(crate) fn expand_alias_head(ty: &Ty, aliases: &impl TypeContext) -> Ty {
    let mut steps = MAX_ALIAS_STEPS;
    expand_alias_head_checked(ty, aliases, &mut steps).unwrap_or_else(|| ty.clone())
}

pub(crate) fn unfold_aliases_against(pattern: &Ty, target: &Ty, aliases: &impl TypeContext) -> Ty {
    fn go(pattern: &Ty, target: &Ty, aliases: &impl TypeContext, steps: &mut usize) -> Ty {
        let Some(pattern) = expand_alias_head_checked(pattern, aliases, steps) else {
            return target.clone();
        };
        if matches!(
            pattern.kind(),
            InferTy::TypeVar(..) | InferTy::InferVar { .. }
        ) {
            return target.clone();
        }
        let Some(target) = expand_alias_head_checked(target, aliases, steps) else {
            return target.clone();
        };
        let mut pattern_children = Vec::new();
        baml_type::interned::for_each_child(pattern.kind(), |child| {
            pattern_children.push(child.clone());
        });
        let mut target_arity = 0;
        baml_type::interned::for_each_child(target.kind(), |_| target_arity += 1);
        if pattern_children.is_empty()
            || target_arity != pattern_children.len()
            || std::mem::discriminant(pattern.kind()) != std::mem::discriminant(target.kind())
        {
            return target;
        }
        let mut pattern_children = pattern_children.iter();
        Ty::intern(target.kind().map_children(|child| {
            let pattern = pattern_children
                .next()
                .unwrap_or_else(|| unreachable!("the target was counted to the pattern's arity"));
            go(pattern, child, aliases, steps)
        }))
    }
    go(pattern, target, aliases, &mut { MAX_ALIAS_STEPS })
}

fn is_realized(ty: &Ty) -> bool {
    !ty.has_infer() && !ty.has_typevar() && !ty.has_error()
}

fn resolve_within_depth<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
    depth: u32,
    in_progress: &mut Vec<(Ty, InferInterface)>,
) -> ImplResolution<'db> {
    let eq = AliasOnlyFacts::memoized(db);
    let Some(concrete) = expand_alias_head_checked(concrete, &eq, &mut { MAX_ALIAS_STEPS }) else {
        return ImplResolution::Exhausted;
    };
    if in_progress
        .iter()
        .any(|(ty, target)| ty == &concrete && target == interface)
    {
        return ImplResolution::NotFound;
    }
    if !derived_impl_allows(db, &concrete, &interface.name) {
        return ImplResolution::NotFound;
    }
    in_progress.push((concrete.clone(), interface.clone()));
    let mut resolved = None;
    let mut saw_exhausted = false;
    'search: for package in search_roots(db, &concrete, interface) {
        for facts in package_impl_candidates(db, package) {
            let bindings = match match_impl_head(db, &facts, &concrete, interface, &eq) {
                HeadMatch::Matched(bindings) => bindings,
                HeadMatch::Mismatch => continue,
                HeadMatch::Exhausted => {
                    saw_exhausted = true;
                    continue;
                }
            };
            match bounds_hold(db, &facts, &bindings, depth, in_progress) {
                BoundCheck::Holds => {
                    resolved = Some(ResolvedImpl { facts, bindings });
                    break 'search;
                }
                BoundCheck::Failed => continue,
                BoundCheck::Exhausted => {
                    saw_exhausted = true;
                    continue;
                }
            }
        }
    }
    in_progress.pop();
    match resolved {
        Some(resolved) => ImplResolution::Resolved(resolved),
        None if saw_exhausted => ImplResolution::Exhausted,
        None => ImplResolution::NotFound,
    }
}

fn search_roots(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &InferInterface,
) -> Vec<baml_base::SourceRoot> {
    let lang = lang_roots(db);
    let mut roots: Vec<baml_base::SourceRoot> = vec![interface.name.root()];
    collect_packages(lang, concrete, &mut roots);
    for arg in &interface.generics {
        collect_packages(lang, arg, &mut roots);
    }
    roots.sort();
    roots.dedup();
    roots
}

fn collect_packages(lang: baml_base::LangRoots, ty: &Ty, out: &mut Vec<baml_base::SourceRoot>) {
    match ty.kind() {
        InferTy::Class(qtn, ..)
        | InferTy::Interface(qtn, ..)
        | InferTy::Enum(qtn)
        | InferTy::EnumVariant(qtn, ..)
        | InferTy::TypeAlias(qtn)
        | InferTy::GenericTypeAlias(qtn, ..) => out.push(qtn.root()),
        _ => {}
    }
    if matches!(
        ty.kind(),
        InferTy::Int
            | InferTy::Bigint
            | InferTy::Float
            | InferTy::String
            | InferTy::Bool
            | InferTy::Null
            | InferTy::Uint8Array
            | InferTy::List(..)
            | InferTy::Map { .. }
            | InferTy::Future(..)
            | InferTy::Literal(..)
    ) {
        if let Some(baml) = lang.get(baml_base::LangPackage::Baml) {
            out.push(baml);
        }
    }
    let mut children = Vec::new();
    baml_type::interned::for_each_child(ty.kind(), |child| children.push(child.clone()));
    for child in children {
        collect_packages(lang, &child, out);
    }
}

enum HeadMatch {
    Matched(FxHashMap<ParamTy, Ty>),
    Mismatch,
    Exhausted,
}

fn match_impl_head(
    db: &dyn baml_compiler2_hir::Db,
    facts: &ResolvedImplFacts<'_>,
    concrete: &Ty,
    interface: &InferInterface,
    eq: &AliasOnlyFacts<'_>,
) -> HeadMatch {
    if facts.interface.name != interface.name
        || facts.interface.generics.len() != interface.generics.len()
    {
        return HeadMatch::Mismatch;
    }
    let Some(pattern) =
        expand_alias_head_checked(&facts.for_ty_pattern, eq, &mut { MAX_ALIAS_STEPS })
    else {
        return HeadMatch::Exhausted;
    };
    if let InferTy::TypeVar(param) = pattern.kind()
        && facts.generic_params.iter().any(|(p, _)| p == param)
        && !is_concrete_receiver(concrete)
    {
        return HeadMatch::Mismatch;
    }
    let params: Vec<ParamTy> = facts
        .generic_params
        .iter()
        .map(|(param, _)| param.clone())
        .collect();
    let mut bindings = FxHashMap::default();
    match match_pattern(&pattern, concrete, &params, &mut bindings, eq) {
        PatternMatch::Matched => {}
        PatternMatch::Mismatch => return HeadMatch::Mismatch,
        PatternMatch::Exhausted => return HeadMatch::Exhausted,
    }
    for (pattern, target) in facts.interface.generics.iter().zip(&interface.generics) {
        let pattern = reduce_ground_projections(db, pattern, 8);
        let target = reduce_ground_projections(db, target, 8);
        match match_pattern(&pattern, &target, &params, &mut bindings, eq) {
            PatternMatch::Matched => {}
            PatternMatch::Mismatch => return HeadMatch::Mismatch,
            PatternMatch::Exhausted => return HeadMatch::Exhausted,
        }
    }
    if params.iter().any(|param| !bindings.contains_key(param)) {
        return HeadMatch::Mismatch;
    }
    for (name, requested) in &interface.associated_types {
        let supplied = match facts
            .associated_types
            .iter()
            .find(|(declared_name, _)| declared_name == name)
        {
            Some((_, declared)) => Some(declared.as_ty().substitute_bindings(&bindings)),
            None => {
                let implemented = facts
                    .interface
                    .as_reference()
                    .substitute_bindings(&bindings);
                realized_assoc_default(db, &implemented, concrete, name)
            }
        };
        match supplied {
            Some(supplied) => {
                let supplied = reduce_ground_projections(db, &supplied, 8);
                let requested = reduce_ground_projections(db, requested, 8);
                if !eq_admitted(&supplied, &requested, eq) {
                    return HeadMatch::Mismatch;
                }
            }
            _ => return HeadMatch::Mismatch,
        }
    }
    HeadMatch::Matched(bindings)
}

pub(crate) fn reduce_ground_projections_plain(
    db: &dyn baml_compiler2_hir::Db,
    ty: &baml_type::Ty,
    fuel: u32,
) -> baml_type::Ty {
    baml_type::interned::ClosedTy::try_from(&reduce_ground_projections(db, &interned_ty(ty), fuel))
        .unwrap_or_else(|_| unreachable!("ground reduction of a closed type is closed"))
        .to_plain()
}

pub(crate) fn reduce_ground_projections(db: &dyn baml_compiler2_hir::Db, ty: &Ty, fuel: u32) -> Ty {
    if ty.has_infer() {
        return ty.clone();
    }
    reduce_closed_projections(
        &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
        ty,
        fuel,
    )
}

fn ty_contains_alias(ty: &Ty) -> bool {
    if matches!(
        ty.kind(),
        InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
    ) {
        return true;
    }
    let mut found = false;
    baml_type::interned::for_each_child(ty.kind(), |child| {
        if !found && ty_contains_alias(child) {
            found = true;
        }
    });
    found
}

fn alias_body_may_contain_projection(
    facts: &crate::facts::Facts<'_>,
    root: &DeclName,
    body: &baml_type::Ty,
) -> bool {
    fn walk(
        facts: &crate::facts::Facts<'_>,
        ty: &baml_type::Ty,
        visited: &mut Vec<DeclName>,
    ) -> bool {
        match ty {
            baml_type::Ty::AssociatedTypeProjection { .. } => true,
            baml_type::Ty::TypeAlias(name) => {
                !visited.contains(name) && {
                    visited.push(name.clone());
                    facts
                        .alias_def(name)
                        .is_some_and(|b| walk(facts, &b, visited))
                }
            }
            baml_type::Ty::GenericTypeAlias(name, args) => {
                args.iter().any(|a| walk(facts, a, visited))
                    || (!visited.contains(name) && {
                        visited.push(name.clone());
                        facts
                            .generic_alias_template(name)
                            .is_some_and(|(_, b)| walk(facts, &b, visited))
                    })
            }
            baml_type::Ty::List(inner) => walk(facts, inner, visited),
            baml_type::Ty::Map { key, value } | baml_type::Ty::Future(key, value) => {
                walk(facts, key, visited) || walk(facts, value, visited)
            }
            baml_type::Ty::Class(_, xs) | baml_type::Ty::Union(xs) | baml_type::Ty::Tuple(xs) => {
                xs.iter().any(|x| walk(facts, x, visited))
            }
            baml_type::Ty::Interface(_, xs, assoc) => {
                xs.iter().any(|x| walk(facts, x, visited))
                    || assoc.iter().any(|(_, t)| walk(facts, t, visited))
            }
            baml_type::Ty::Function {
                params,
                ret,
                throws,
            } => {
                params.iter().any(|p| walk(facts, &p.ty, visited))
                    || walk(facts, ret, visited)
                    || walk(facts, throws, visited)
            }
            _ => false,
        }
    }
    walk(facts, body, &mut vec![root.clone()])
}

pub(crate) fn reduce_closed_projections(facts: &crate::facts::Facts<'_>, ty: &Ty, fuel: u32) -> Ty {
    reduce_closed_projections_inner(facts, ty, fuel, MAX_ALIAS_EXPAND_DEPTH, &mut Vec::new()).0
}

fn reduce_closed_projections_inner(
    facts: &crate::facts::Facts<'_>,
    ty: &Ty,
    fuel: u32,
    alias_budget: usize,
    active_aliases: &mut Vec<DeclName>,
) -> (Ty, bool) {
    if fuel == 0 || (!ty.has_projection() && !ty_contains_alias(ty)) {
        return (ty.clone(), false);
    }
    let mut children_changed = false;
    let mapped = ty.kind().map_children(|child| {
        let (reduced, changed) =
            reduce_closed_projections_inner(facts, child, fuel, alias_budget, active_aliases);
        children_changed |= changed;
        reduced
    });
    let rebuilt = if children_changed {
        Ty::intern(mapped)
    } else {
        ty.clone()
    };
    let expanded_alias = match rebuilt.kind() {
        InferTy::TypeAlias(name) if alias_budget > 0 && !active_aliases.contains(name) => facts
            .alias_def(name)
            .filter(|body| alias_body_may_contain_projection(facts, name, body))
            .map(|body| (name, Ty::from_plain(&body))),
        InferTy::GenericTypeAlias(name, args)
            if alias_budget > 0 && !active_aliases.contains(name) =>
        {
            facts
                .generic_alias_template(name)
                .filter(|(params, body)| {
                    params.len() == args.len()
                        && alias_body_may_contain_projection(facts, name, body)
                })
                .map(|(params, body)| {
                    let bindings: FxHashMap<ParamTy, Ty> =
                        params.into_iter().zip(args.iter().cloned()).collect();
                    (name, Ty::from_plain(&body).substitute_bindings(&bindings))
                })
        }
        _ => None,
    };
    if let Some((name, expanded)) = expanded_alias {
        active_aliases.push(name.clone());
        let (reduced, expanded_changed) = reduce_closed_projections_inner(
            facts,
            &expanded,
            fuel,
            alias_budget - 1,
            active_aliases,
        );
        active_aliases.pop();
        return if expanded_changed {
            (reduced, true)
        } else {
            (rebuilt, children_changed)
        };
    }
    if !rebuilt.has_infer()
        && let InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } = rebuilt.kind()
    {
        let closed = |ty: &Ty| -> baml_type::Ty {
            baml_type::interned::ClosedTy::try_from(ty)
                .unwrap_or_else(|_| unreachable!("gated ground: no inference variables"))
                .to_plain()
        };
        let plain_base = closed(base);
        let plain_interface = baml_type::Interface::new(
            interface.name.clone(),
            interface.generics.iter().map(&closed).collect(),
            interface
                .associated_types
                .iter()
                .map(|(name, pin)| (name.clone(), closed(pin)))
                .collect(),
        );
        if let baml_type::normalize::ProjectionStep::Reduced(step) =
            baml_type::normalize::TypeContext::project(
                facts,
                &plain_base,
                &plain_interface,
                member,
                fuel,
            )
        {
            let (further, _) = reduce_closed_projections_inner(
                facts,
                &Ty::from_plain(&step),
                fuel - 1,
                alias_budget,
                &mut Vec::new(),
            );
            return (further, true);
        }
    }
    (rebuilt, children_changed)
}

fn match_pattern(
    pattern: &Ty,
    target: &Ty,
    params: &[ParamTy],
    bindings: &mut FxHashMap<ParamTy, Ty>,
    eq: &impl TypeContext,
) -> PatternMatch {
    match_pattern_at(pattern, target, params, bindings, eq, &mut {
        MAX_ALIAS_STEPS
    })
}

fn match_pattern_at(
    pattern: &Ty,
    target: &Ty,
    params: &[ParamTy],
    bindings: &mut FxHashMap<ParamTy, Ty>,
    eq: &impl TypeContext,
    steps: &mut usize,
) -> PatternMatch {
    let Some(pattern) = expand_alias_head_checked(pattern, eq, steps) else {
        return PatternMatch::Exhausted;
    };
    let pattern = &pattern;
    if let InferTy::TypeVar(param) = pattern.kind()
        && params.contains(param)
    {
        return match bindings.get(param) {
            Some(bound) if eq_admitted(bound, target, eq) => PatternMatch::Matched,
            Some(_) => PatternMatch::Mismatch,
            None => {
                bindings.insert(param.clone(), target.clone());
                PatternMatch::Matched
            }
        };
    }
    if !pattern.has_typevar() {
        if eq_admitted(pattern, target, eq) {
            return PatternMatch::Matched;
        }
        if !ty_contains_alias(pattern) && !ty_contains_alias(target) {
            return PatternMatch::Mismatch;
        }
    }
    if pattern_fully_bound(pattern, params, bindings) {
        let substituted = pattern.substitute_bindings(bindings);
        if eq_admitted(&substituted, target, eq) {
            return PatternMatch::Matched;
        }
    }
    let Some(target) = expand_alias_head_checked(target, eq, steps) else {
        return PatternMatch::Exhausted;
    };
    let target = &target;

    macro_rules! rec {
        ($p:expr, $t:expr) => {
            match_pattern_at($p, $t, params, bindings, eq, steps)
        };
    }
    macro_rules! try_match {
        ($p:expr, $t:expr) => {
            match rec!($p, $t) {
                PatternMatch::Matched => {}
                other => return other,
            }
        };
    }

    match (pattern.kind(), target.kind()) {
        (InferTy::Class(a, a_args), InferTy::Class(b, b_args))
            if a == b && a_args.len() == b_args.len() =>
        {
            for (p, t) in a_args.iter().zip(b_args.iter()) {
                try_match!(p, t);
            }
            PatternMatch::Matched
        }
        (InferTy::Interface(a, a_args, a_pins), InferTy::Interface(b, b_args, b_pins))
            if a == b && a_args.len() == b_args.len() =>
        {
            for (p, t) in a_args.iter().zip(b_args.iter()) {
                try_match!(p, t);
            }
            for (name, target_pin) in b_pins {
                let mut matched = false;
                let mut saw_exhausted = false;
                for (pattern_name, pattern_pin) in a_pins {
                    if pattern_name != name {
                        continue;
                    }
                    match rec!(pattern_pin, target_pin) {
                        PatternMatch::Matched => {
                            matched = true;
                            break;
                        }
                        PatternMatch::Mismatch => {}
                        PatternMatch::Exhausted => saw_exhausted = true,
                    }
                }
                if !matched {
                    return if saw_exhausted {
                        PatternMatch::Exhausted
                    } else {
                        PatternMatch::Mismatch
                    };
                }
            }
            PatternMatch::Matched
        }
        (InferTy::List(p), InferTy::List(t)) => rec!(p, t),
        (InferTy::Tuple(p), InferTy::Tuple(t)) if p.len() == t.len() => {
            for (p, t) in p.iter().zip(t.iter()) {
                try_match!(p, t);
            }
            PatternMatch::Matched
        }
        (
            InferTy::Map {
                key: pk, value: pv, ..
            },
            InferTy::Map {
                key: tk, value: tv, ..
            },
        ) => {
            try_match!(pk, tk);
            rec!(pv, tv)
        }
        (InferTy::Future(pv, pe), InferTy::Future(tv, te)) => {
            try_match!(pv, tv);
            rec!(pe, te)
        }
        (InferTy::Union(p_members), InferTy::Union(t_members)) => {
            match_union_members(p_members, t_members, params, bindings, eq, steps)
        }
        (
            InferTy::Function {
                params: pp,
                ret: pr,
                throws: pt,
                ..
            },
            InferTy::Function {
                params: tp,
                ret: tr,
                throws: tt,
                ..
            },
        ) if pp.len() == tp.len() && pp.iter().zip(tp.iter()).all(|(p, t)| p.mode == t.mode) => {
            for (p, t) in pp.iter().zip(tp.iter()) {
                try_match!(&p.ty, &t.ty);
            }
            try_match!(pr, tr);
            rec!(pt, tt)
        }
        (InferTy::Int, InferTy::Literal(baml_type::Literal::Int(_), ..))
        | (InferTy::Bigint, InferTy::Literal(baml_type::Literal::Bigint(_), ..))
        | (InferTy::Float, InferTy::Literal(baml_type::Literal::Float(_), ..))
        | (InferTy::String, InferTy::Literal(baml_type::Literal::String(_), ..))
        | (InferTy::Bool, InferTy::Literal(baml_type::Literal::Bool(_), ..)) => {
            PatternMatch::Matched
        }
        (InferTy::Enum(p), InferTy::EnumVariant(t, ..)) if p == t => PatternMatch::Matched,
        _ => PatternMatch::Mismatch,
    }
}

fn match_union_members(
    pattern_members: &[Ty],
    target_members: &[Ty],
    params: &[ParamTy],
    bindings: &mut FxHashMap<ParamTy, Ty>,
    eq: &impl TypeContext,
    steps: &mut usize,
) -> PatternMatch {
    fn search(
        patterns: &[Ty],
        targets: &[Ty],
        used: &mut [bool],
        params: &[ParamTy],
        bindings: &mut FxHashMap<ParamTy, Ty>,
        eq: &impl TypeContext,
        steps: &mut usize,
    ) -> PatternMatch {
        let Some(pattern) = patterns.first() else {
            return PatternMatch::Matched;
        };
        let mut saw_exhausted = false;
        for (index, target) in targets.iter().enumerate() {
            if used[index] {
                continue;
            }
            let saved = bindings.clone();
            match match_pattern_at(pattern, target, params, bindings, eq, steps) {
                PatternMatch::Matched => {
                    used[index] = true;
                    match search(&patterns[1..], targets, used, params, bindings, eq, steps) {
                        PatternMatch::Matched => return PatternMatch::Matched,
                        PatternMatch::Mismatch => {}
                        PatternMatch::Exhausted => saw_exhausted = true,
                    }
                    used[index] = false;
                }
                PatternMatch::Mismatch => {}
                PatternMatch::Exhausted => saw_exhausted = true,
            }
            *bindings = saved;
        }
        if saw_exhausted {
            PatternMatch::Exhausted
        } else {
            PatternMatch::Mismatch
        }
    }
    if pattern_members.len() != target_members.len() {
        return PatternMatch::Mismatch;
    }
    let mut used = vec![false; target_members.len()];
    search(
        pattern_members,
        target_members,
        &mut used,
        params,
        bindings,
        eq,
        steps,
    )
}

fn pattern_fully_bound(
    pattern: &Ty,
    params: &[ParamTy],
    bindings: &FxHashMap<ParamTy, Ty>,
) -> bool {
    fn walk(ty: &Ty, params: &[ParamTy], bindings: &FxHashMap<ParamTy, Ty>, out: &mut bool) {
        if let InferTy::TypeVar(param) = ty.kind()
            && params.contains(param)
            && !bindings.contains_key(param)
        {
            *out = false;
        }
        let mut children = Vec::new();
        baml_type::interned::for_each_child(ty.kind(), |child| children.push(child.clone()));
        for child in children {
            walk(&child, params, bindings, out);
        }
    }
    let mut all_bound = true;
    walk(pattern, params, bindings, &mut all_bound);
    all_bound
}

pub fn matched_impl_facts<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: crate::extern_loc::ImplRef<'db>,
) -> ResolvedImplFacts<'db> {
    match block {
        baml_compiler2_hir::loc::DeclRef::Source(block) => ResolvedImplFacts::Source {
            block,
            facts: impl_facts(db, block)
                .resolved()
                .unwrap_or_else(|| unreachable!("a matched impl's header resolved")),
        },
        baml_compiler2_hir::loc::DeclRef::External(block) => ResolvedImplFacts::External {
            block,
            facts: extern_impl_facts(db, block),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundCheck {
    Holds,
    Failed,
    Exhausted,
}

fn bounds_hold(
    db: &dyn baml_compiler2_hir::Db,
    facts: &ResolvedImplFacts<'_>,
    bindings: &FxHashMap<ParamTy, Ty>,
    depth: u32,
    in_progress: &mut Vec<(Ty, InferInterface)>,
) -> BoundCheck {
    let mut saw_exhausted = false;
    for (param, bounds) in &facts.generic_params {
        let Some(actual) = bindings.get(param) else {
            continue;
        };
        for bound in bounds {
            let bound = bound.as_reference().substitute_bindings(bindings);
            if !is_realized(actual) || !bound.generics.iter().all(is_realized) {
                continue;
            }
            if let Some(eligible) = derived_tuple_compare(
                db,
                &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
                actual,
                &bound,
            ) {
                if !eligible {
                    return BoundCheck::Failed;
                }
                continue;
            }
            if !is_structural_interface(db, &bound) {
                if depth == 0 {
                    saw_exhausted = true;
                    continue;
                }
                match resolve_within_depth(db, actual, &bound, depth - 1, in_progress) {
                    ImplResolution::Resolved(_) => {}
                    ImplResolution::NotFound => return BoundCheck::Failed,
                    ImplResolution::Exhausted => {
                        saw_exhausted = true;
                    }
                }
            }
        }
    }
    if saw_exhausted {
        BoundCheck::Exhausted
    } else {
        BoundCheck::Holds
    }
}

pub(crate) fn requires_heads(
    db: &dyn baml_compiler2_hir::Db,
    root: &InferInterface,
    self_ty: &Ty,
    fuel: u32,
) -> Vec<InferInterface> {
    let mut heads = vec![root.clone()];
    heads.extend(direct_requires_closure(db, root, self_ty, fuel));
    heads
}

pub(crate) fn head_matches(
    have: &InferInterface,
    want: &InferInterface,
    eq: &AliasOnlyFacts<'_>,
) -> bool {
    have.name == want.name
        && have.generics.len() == want.generics.len()
        && have
            .generics
            .iter()
            .zip(&want.generics)
            .all(|(a, b)| eq_admitted(a, b, eq))
}

pub(crate) fn head_satisfies(
    db: &dyn baml_compiler2_hir::Db,
    have: &InferInterface,
    want: &InferInterface,
    eq: &AliasOnlyFacts<'_>,
) -> bool {
    have.name == want.name
        && have.generics.len() == want.generics.len()
        && have.generics.iter().zip(&want.generics).all(|(a, b)| {
            let a = reduce_ground_projections(db, a, 8);
            let b = reduce_ground_projections(db, b, 8);
            eq_admitted(&a, &b, eq)
        })
        && want.associated_types.iter().all(|(name, want_pin)| {
            have.associated_types.iter().any(|(have_name, have_pin)| {
                if have_name != name {
                    return false;
                }
                let have_pin = reduce_ground_projections(db, have_pin, 8);
                let want_pin = reduce_ground_projections(db, want_pin, 8);
                eq_admitted(&have_pin, &want_pin, eq)
            })
        })
}

pub fn direct_requires_closure(
    db: &dyn baml_compiler2_hir::Db,
    root: &InferInterface,
    self_ty: &Ty,
    fuel: u32,
) -> Vec<InferInterface> {
    let mut out = Vec::new();
    let mut queue = vec![root.clone()];
    let mut budget = fuel;
    while let Some(current) = queue.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        for required in direct_requires(db, &current, self_ty) {
            if required.name != root.name && !out.contains(&required) {
                out.push(required.clone());
                queue.push(required);
            }
        }
    }
    out
}

fn direct_requires(
    db: &dyn baml_compiler2_hir::Db,
    of: &InferInterface,
    self_ty: &Ty,
) -> Vec<InferInterface> {
    if let Some(crate::package_interface::ExportedType::Interface {
        generic_params,
        requires,
        ..
    }) = crate::package_interface::mounted_type_row(db, &of.name)
    {
        let Some(instantiation) =
            crate::method_resolution::interface_instantiation(self_ty, of, generic_params.len())
        else {
            return Vec::new();
        };
        return requires
            .iter()
            .map(InferInterface::from_constraint)
            .map(|required| {
                required.map_types(|ty| crate::lower::substitute_params(ty, &instantiation))
            })
            .collect();
    }
    let Some((interface, data)) = assoc_realization_env(db, of) else {
        return Vec::new();
    };
    let ctx = crate::lower::lower_ctx_for_file(db, interface.file(db))
        .with_frame(crate::lower::interface_frame(db, interface))
        .with_bounds(crate::lower::interface_scope_bounds(db, interface));
    let Some(instantiation) =
        crate::method_resolution::interface_instantiation(self_ty, of, data.generic_params.len())
    else {
        return Vec::new();
    };
    data.requires
        .iter()
        .filter_map(|&required| {
            let target = InferInterface::of_ty(&interned_ty(&crate::lower::reject_holes(
                &ctx.lower_type_ref_at(
                    &data.type_refs,
                    required,
                    crate::lower::TypePosition::ConstraintHead,
                ),
            )))?;
            Some(target.map_types(|ty| crate::lower::substitute_params(ty, &instantiation)))
        })
        .collect()
}

pub fn interface_requires(
    db: &dyn baml_compiler2_hir::Db,
    sub: &InferInterface,
    sup: &InferInterface,
    self_ty: &Ty,
    fuel: u32,
) -> bool {
    interface_requires_inner(db, sub, sup, self_ty, fuel, &mut Vec::new())
}

fn interface_requires_inner(
    db: &dyn baml_compiler2_hir::Db,
    sub: &InferInterface,
    sup: &InferInterface,
    self_ty: &Ty,
    fuel: u32,
    visited: &mut Vec<InferInterface>,
) -> bool {
    if fuel == 0 {
        return false;
    }
    if visited.contains(sub) {
        return false;
    }
    visited.push(sub.clone());
    let eq = AliasOnlyFacts::new(db);
    let mut holds = false;
    for required in direct_requires(db, sub, self_ty) {
        if head_satisfies(db, &required, sup, &eq) {
            holds = true;
            break;
        }
        if interface_requires_inner(db, &required, sup, self_ty, fuel - 1, visited) {
            holds = true;
            break;
        }
    }
    visited.pop();
    holds
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestAliasCtx {
        aliases: FxHashMap<DeclName, baml_type::Ty>,
        generic_aliases: FxHashMap<DeclName, (Vec<ParamTy>, baml_type::Ty)>,
    }

    impl TestAliasCtx {
        fn empty() -> Self {
            Self {
                aliases: FxHashMap::default(),
                generic_aliases: FxHashMap::default(),
            }
        }
    }

    impl TypeContext for TestAliasCtx {
        fn well_known(&self, head: baml_type::normalize::WellKnownHead) -> Option<DeclName> {
            baml_type::normalize::well_known_decl(crate::test_heads::lang(), head)
        }

        fn alias_def(&self, name: &DeclName) -> Option<baml_type::Ty> {
            self.aliases.get(name).cloned()
        }

        fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, baml_type::Ty)> {
            self.generic_aliases.get(name).cloned()
        }

        fn enum_variants(&self, _name: &DeclName) -> Option<Vec<Name>> {
            None
        }

        fn implements_interface(
            &self,
            _concrete: &baml_type::Ty,
            _interface: &baml_type::Interface,
        ) -> bool {
            false
        }

        fn type_var_bound(&self, _param: &ParamTy) -> Vec<baml_type::Interface> {
            Vec::new()
        }

        fn interface_requires(
            &self,
            _sub: &baml_type::Interface,
            _sup: &baml_type::Interface,
        ) -> bool {
            false
        }

        fn associated_type_bound(
            &self,
            _interface: &baml_type::Interface,
            _member: Name,
        ) -> Vec<baml_type::Interface> {
            Vec::new()
        }

        fn project(
            &self,
            _base: &baml_type::Ty,
            _interface: &baml_type::Interface,
            _member: &Name,
            _fuel: u32,
        ) -> baml_type::normalize::ProjectionStep {
            baml_type::normalize::ProjectionStep::Opaque
        }
    }

    fn wrap_lists(mut ty: Ty, layers: usize) -> Ty {
        for _ in 0..layers {
            ty = Ty::list(ty);
        }
        ty
    }

    #[test]
    fn match_pattern_handles_deep_finite_structural_nesting() {
        let ctx = TestAliasCtx::empty();
        let t_param = ParamTy::new(0, Name::new("T"));
        let pattern = wrap_lists(Ty::intern(InferTy::TypeVar(t_param.clone())), 70);
        let target = wrap_lists(Ty::int(), 70);
        let mut bindings = FxHashMap::default();

        assert_eq!(
            match_pattern(
                &pattern,
                &target,
                std::slice::from_ref(&t_param),
                &mut bindings,
                &ctx
            ),
            PatternMatch::Matched,
            "70 nested List wrappers should match T cleanly"
        );
        assert_eq!(bindings.get(&t_param), Some(&Ty::int()));
    }

    #[test]
    fn match_pattern_handles_65_nested_wrap_aliases() {
        let mut ctx = TestAliasCtx::empty();
        let t = ParamTy::new(0, Name::new("T"));
        let (wrap, box_ty) = (
            crate::test_heads::local(Name::new("Wrap")),
            crate::test_heads::local(Name::new("Box")),
        );
        ctx.generic_aliases.insert(
            wrap.clone(),
            (
                vec![t.clone()],
                baml_type::Ty::List(Box::new(baml_type::Ty::TypeVar(t.clone()))),
            ),
        );

        let mut nested = Ty::intern(InferTy::TypeVar(t.clone()));
        for _ in 0..65 {
            nested = Ty::intern(InferTy::GenericTypeAlias(wrap.clone(), Box::new([nested])));
        }
        let pattern = Ty::intern(InferTy::Class(box_ty.clone(), Box::new([nested])));
        let target = Ty::intern(InferTy::Class(
            box_ty.clone(),
            Box::new([wrap_lists(Ty::int(), 65)]),
        ));
        let mut bindings = FxHashMap::default();
        assert_eq!(
            match_pattern(
                &pattern,
                &target,
                std::slice::from_ref(&t),
                &mut bindings,
                &ctx
            ),
            PatternMatch::Matched
        );
        assert_eq!(bindings.get(&t), Some(&Ty::int()));

        let shorter = Ty::intern(InferTy::Class(
            box_ty,
            Box::new([wrap_lists(Ty::int(), 64)]),
        ));
        assert_eq!(
            match_pattern(
                &pattern,
                &shorter,
                std::slice::from_ref(&t),
                &mut FxHashMap::default(),
                &ctx
            ),
            PatternMatch::Mismatch
        );
    }

    #[test]
    fn match_pattern_terminates_on_cyclic_generic_alias() {
        let mut ctx = TestAliasCtx::empty();
        let t = ParamTy::new(0, Name::new("T"));
        let (loop_n, bad_n) = (
            crate::test_heads::local(Name::new("Loop")),
            crate::test_heads::local(Name::new("Bad")),
        );
        ctx.generic_aliases.insert(
            loop_n.clone(),
            (
                vec![t.clone()],
                baml_type::Ty::List(Box::new(baml_type::Ty::GenericTypeAlias(
                    loop_n.clone(),
                    Box::new([baml_type::Ty::TypeVar(t.clone())]),
                ))),
            ),
        );
        ctx.generic_aliases.insert(
            bad_n.clone(),
            (
                vec![t.clone()],
                baml_type::Ty::GenericTypeAlias(
                    bad_n.clone(),
                    Box::new([baml_type::Ty::List(Box::new(baml_type::Ty::TypeVar(
                        t.clone(),
                    )))]),
                ),
            ),
        );
        let t_var = Ty::intern(InferTy::TypeVar(t.clone()));
        let pattern = Ty::intern(InferTy::GenericTypeAlias(
            loop_n.clone(),
            Box::new([t_var.clone()]),
        ));
        let target = Ty::intern(InferTy::GenericTypeAlias(loop_n, Box::new([Ty::int()])));
        assert_eq!(
            match_pattern(
                &pattern,
                &target,
                std::slice::from_ref(&t),
                &mut FxHashMap::default(),
                &ctx
            ),
            PatternMatch::Exhausted
        );

        let bad_pattern = Ty::intern(InferTy::GenericTypeAlias(bad_n, Box::new([t_var])));
        assert_eq!(
            match_pattern(
                &bad_pattern,
                &Ty::int(),
                &[t],
                &mut FxHashMap::default(),
                &ctx
            ),
            PatternMatch::Exhausted
        );
    }

    #[test]
    fn subject_head_is_implementor_handles_exponential_doubling_alias_chain() {
        let t = ParamTy::new(0, Name::new("T"));
        let mut aliases: FxHashMap<DeclName, (Vec<ParamTy>, baml_type::Ty)> = FxHashMap::default();
        let local = |s: &str| crate::test_heads::local(Name::new(s));
        aliases.insert(
            local("A0"),
            (
                vec![t.clone()],
                baml_type::Ty::Class(local("Box"), Box::new([baml_type::Ty::TypeVar(t.clone())])),
            ),
        );
        for i in 1..=24 {
            let doubled = baml_type::Ty::Tuple(Box::new([
                baml_type::Ty::TypeVar(t.clone()),
                baml_type::Ty::TypeVar(t.clone()),
            ]));
            aliases.insert(
                local(&format!("A{i}")),
                (
                    vec![t.clone()],
                    baml_type::Ty::GenericTypeAlias(
                        local(&format!("A{}", i - 1)),
                        Box::new([doubled]),
                    ),
                ),
            );
        }
        let id = local("Id");
        aliases.insert(id.clone(), (vec![t.clone()], baml_type::Ty::TypeVar(t)));
        let check = |ty: &baml_type::Ty| {
            subject_head_is_implementor_with(ty, |_| None, |n| aliases.get(n).cloned())
        };

        assert!(check(&baml_type::Ty::GenericTypeAlias(
            local("A24"),
            Box::new([baml_type::Ty::Int]),
        )));
        assert!(check(&baml_type::Ty::GenericTypeAlias(
            id.clone(),
            Box::new([baml_type::Ty::GenericTypeAlias(
                id.clone(),
                Box::new([baml_type::Ty::Int]),
            )]),
        )));
        assert!(!check(&baml_type::Ty::GenericTypeAlias(
            id,
            Box::new([baml_type::Ty::Union(Box::new([
                baml_type::Ty::Int,
                baml_type::Ty::String,
            ]))]),
        )));
    }

    #[test]
    fn projection_inside_generic_alias_matches_impl_and_requires_head() {
        let (db, root) = crate::test_heads::make_test_db(
            r#"
interface Source { type Item }
class IntSource {}
implement Source for IntSource { type Item = int }
type ItemOf<S extends Source> = S.Item
interface Writer<T> {}
class MyWriter {}
implement Writer<int> for MyWriter {}
class AliasWriter {}
implement Writer<ItemOf<IntSource>> for AliasWriter {}
interface SubWriter requires Writer<ItemOf<IntSource>> {}
interface ConcreteSubWriter requires Writer<int> {}
"#,
        );
        let qtn = |n: &str| DeclName::in_root(root, Vec::new(), Name::new(n));
        let cls = |n: &str| Ty::intern(InferTy::Class(qtn(n), Box::new([])));
        let item_of = Ty::intern(InferTy::GenericTypeAlias(
            qtn("ItemOf"),
            Box::new([cls("IntSource")]),
        ));
        let (my_writer, alias_writer) = (cls("MyWriter"), cls("AliasWriter"));
        let w_alias = InferInterface::new(qtn("Writer"), Box::new([item_of]), Box::new([]));
        let w_int = InferInterface::new(qtn("Writer"), Box::new([Ty::int()]), Box::new([]));
        let iface0 = |n: &str| InferInterface::new(qtn(n), Box::new([]), Box::new([]));

        assert!(resolve_impl(&db, &my_writer, &w_alias).is_some());
        assert!(resolve_impl(&db, &alias_writer, &w_int).is_some());
        assert!(interface_requires(
            &db,
            &iface0("SubWriter"),
            &w_int,
            &my_writer,
            8
        ));
        assert!(interface_requires(
            &db,
            &iface0("ConcreteSubWriter"),
            &w_alias,
            &my_writer,
            8
        ));
    }

    #[test]
    fn doubling_alias_chain_does_not_oom_in_impl_header_or_expand_generic_aliases() {
        use std::fmt::Write as _;

        let mut source =
            String::from("class Box<T> { value T }\ninterface Marker {}\ntype A0<T> = Box<T>\n");
        for i in 1..=24 {
            let _ = writeln!(source, "type A{i}<T> = A{}<(T, T)>", i - 1);
        }
        source.push_str("implement Marker for A24<int> {}\n");

        let (db, root) = crate::test_heads::make_test_db(&source);
        let impls = package_impl_locs(&db, root);
        assert_eq!(impls.len(), 1);
        assert!(impl_facts(&db, impls[0]).resolved().is_some());

        let a24_int = baml_type::Ty::GenericTypeAlias(
            DeclName::in_root(root, Vec::new(), Name::new("A24")),
            Box::new([baml_type::Ty::Int]),
        );
        let _ = crate::facts::expand_generic_aliases(&db, &a24_int);
    }

    #[test]
    fn nested_same_alias_head_resolves_impl_and_coherence_without_false_exhaustion() {
        let (db, root) = crate::test_heads::make_test_db(
            r#"
type Id<T> = T
type ApplyTwice<T> = Id<Id<T>>
class Foo {}
interface I {}
interface Ready {}
interface Marker {}
implement I for Id<Id<int>> {}
implement Ready for ApplyTwice<Foo> {}
implement<T extends Ready> Marker for T {}
implement Marker for int {}
"#,
        );
        let qtn = |n: &str| DeclName::in_root(root, Vec::new(), Name::new(n));
        let iface_i = InferInterface::new(qtn("I"), Box::new([]), Box::new([]));
        assert!(resolve_impl(&db, &Ty::int(), &iface_i).is_some());

        let aliases = crate::interfaces::normalized_alias_map(&db, root);
        let plain_i = baml_type::Interface::new(qtn("I"), Box::new([]), Box::new([]));
        assert!(matches!(
            crate::interfaces::lookup_implements_block(
                &db,
                root,
                &baml_type::Ty::Int,
                &plain_i,
                aliases
            ),
            crate::interfaces::ImplLookup::Found(_)
        ));
        assert!(
            crate::coherence::package_coherence_diagnostics(&db, root).is_empty(),
            "ApplyTwice<Foo> vs int must not produce a false indeterminate coherence overlap"
        );
    }
}

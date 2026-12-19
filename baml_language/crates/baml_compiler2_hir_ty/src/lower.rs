use baml_base::LangRoots;
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::MethodOwner,
    loc::{ClassLoc, FunctionLoc, InterfaceLoc, TypeAliasLoc},
    package::{PathHead, is_served_from_interface},
    type_ref::{TypeRefId, TypeRefKind, TypeRefStore},
};
use baml_type::{
    DeclName, Freshness, LoweringFunctionParamTy, LoweringInterface, LoweringTy, Name, ParamTy,
    compiler_aliases::{self, AliasTarget},
    interned::{InferTy, Ty, TyVocabulary},
};
use rustc_hash::FxHashMap;

#[derive(Debug, Clone)]
pub(crate) enum ResolvedTypeDefinition<'db> {
    Source(Definition<'db>),
    Exported(Box<crate::package_interface::ExportedType>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringDiag {
    pub type_ref: TypeRefId,
    pub kind: LoweringDiagKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoweringDiagKind {
    Unresolved {
        name: Name,
        suggestions: Box<[Name]>,
    },
    InvalidMapKey { key: baml_type::Ty },
    Projection(Box<crate::diagnostics::TirTypeError>),
    WrongArgCount {
        name: Name,
        expected: usize,
        got: usize,
    },
    FnTypeMissingThrows,
    HoleNotAllowed { reason: NoInferReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoInferReason {
    InterfaceSignature,
    TypeBinding,
    ProjectionBase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HolePolicy {
    #[default]
    Allowed,
    Forbidden(NoInferReason),
}

const MAX_SUGGESTIONS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypePosition {
    Existential,
    ConstraintHead,
    ExtractionContract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InnerPosition {
    Existential,
    ConstraintHead,
    AliasRhs,
}

impl From<TypePosition> for InnerPosition {
    fn from(position: TypePosition) -> Self {
        match position {
            TypePosition::Existential | TypePosition::ExtractionContract => {
                InnerPosition::Existential
            }
            TypePosition::ConstraintHead => InnerPosition::ConstraintHead,
        }
    }
}

pub struct LowerCtx<'db> {
    diags: Option<std::cell::RefCell<Vec<LoweringDiag>>>,
    current_ref: std::cell::Cell<Option<TypeRefId>>,
    db: &'db dyn baml_compiler2_hir::Db,
    package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns_context: Vec<Name>,
    generic_params: Vec<ParamTy>,
    self_ty: Option<LoweringTy>,
    self_impl_target: Option<baml_type::Interface>,
    bounds: FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    holes: HolePolicy,
    preserve_pinned_hole_aliases: bool,
}

pub fn lower_ctx_for_file(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
) -> LowerCtx<'_> {
    let info = baml_compiler2_hir::file_package::file_package(db, file);
    let package_items = baml_compiler2_hir::package::package_items(db, info.root);
    LowerCtx {
        diags: None,
        current_ref: std::cell::Cell::new(None),
        db,
        package_items,
        ns_context: info.namespace_path,
        generic_params: Vec::new(),
        self_ty: None,
        self_impl_target: None,
        bounds: FxHashMap::default(),
        holes: HolePolicy::Allowed,
        preserve_pinned_hole_aliases: false,
    }
}

pub fn lower_ctx_for_package<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns_context: Vec<Name>,
) -> LowerCtx<'db> {
    LowerCtx {
        diags: None,
        current_ref: std::cell::Cell::new(None),
        db,
        package_items,
        ns_context,
        generic_params: Vec::new(),
        self_ty: None,
        self_impl_target: None,
        bounds: FxHashMap::default(),
        holes: HolePolicy::Allowed,
        preserve_pinned_hole_aliases: false,
    }
}

impl<'db> LowerCtx<'db> {
    pub fn namespace_context(&self) -> &[Name] {
        &self.ns_context
    }

    fn record_arity(&self, name: &Name, got: usize, expected: usize) {
        if got == expected {
            return;
        }
        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            diags.borrow_mut().push(LoweringDiag {
                type_ref,
                kind: LoweringDiagKind::WrongArgCount {
                    name: name.clone(),
                    expected,
                    got,
                },
            });
        }
    }

    fn record_no_infer(&self, reason: NoInferReason) {
        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            diags.borrow_mut().push(LoweringDiag {
                type_ref,
                kind: LoweringDiagKind::HoleNotAllowed { reason },
            });
        }
    }

    fn take_diagnostics(&self) -> Vec<LoweringDiag> {
        self.diags
            .as_ref()
            .map(|cell| std::mem::take(&mut *cell.borrow_mut()))
            .unwrap_or_default()
    }

    #[must_use]
    pub fn generic_params(&self) -> &[ParamTy] {
        &self.generic_params
    }

    #[must_use]
    pub fn with_frame(mut self, frame: Vec<ParamTy>) -> LowerCtx<'db> {
        self.generic_params = frame;
        self
    }
    #[must_use]
    pub fn with_impl_target(mut self, target: Option<baml_type::Interface>) -> Self {
        self.self_impl_target = target;
        self
    }

    #[must_use]
    pub fn with_self_ty(mut self, self_ty: Option<baml_type::Ty>) -> Self {
        self.self_ty = self_ty.map(Into::into);
        self
    }

    #[must_use]
    pub fn with_bounds(
        mut self,
        bounds: FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    ) -> LowerCtx<'db> {
        self.bounds = bounds;
        self
    }

    pub(crate) fn add_bounds(&mut self, param: ParamTy, bounds: Vec<baml_type::Interface>) {
        self.bounds.insert(param, bounds);
    }

    #[must_use]
    pub fn with_holes_forbidden(mut self, reason: NoInferReason) -> LowerCtx<'db> {
        self.holes = HolePolicy::Forbidden(reason);
        self
    }

    pub fn lower_type_ref(&self, store: &TypeRefStore, id: TypeRefId) -> LoweringTy {
        self.lower_type_ref_at(store, id, TypePosition::Existential)
    }

    pub fn lower_type_ref_with_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        self.lower_type_ref_at_with_diagnostics(store, id, TypePosition::Existential)
    }

    pub fn lower_type_ref_at_with_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        self.lower_type_ref_with_overlay_and_diagnostics(store, id, position, &[], self.holes)
    }

    pub fn lower_type_ref_at(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> LoweringTy {
        self.lower_type_ref_with_inner_position(
            store,
            id,
            position == TypePosition::ExtractionContract,
            InnerPosition::from(position),
        )
    }

    fn lower_alias_rhs(&self, store: &TypeRefStore, id: TypeRefId) -> LoweringTy {
        self.lower_type_ref_with_inner_position(store, id, false, InnerPosition::AliasRhs)
    }

    fn lower_alias_rhs_with_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        let mut fork = self.fork_with_overlay_and_diagnostics(&[]);
        fork.holes = self.holes;
        let ty = fork.lower_alias_rhs(store, id);
        (ty, fork.take_diagnostics())
    }

    fn lower_type_ref_with_inner_position(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        extraction_contract: bool,
        position: InnerPosition,
    ) -> LoweringTy {
        let saved = self.current_ref.replace(Some(id));
        let ty = self.lower_type_ref_inner(store, id, extraction_contract, position);
        self.current_ref.set(saved);
        ty
    }

    pub fn lower_type_ref_with_overlay_and_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
        overlay: &[ParamTy],
        holes: HolePolicy,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        let mut fork = self.fork_with_overlay_and_diagnostics(overlay);
        fork.holes = holes;
        let ty = fork.lower_type_ref_at(store, id, position);
        (ty, fork.take_diagnostics())
    }

    pub(crate) fn lower_body_annotation_type_ref(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        overlay: &[ParamTy],
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        let mut fork = self.fork_with_overlay_and_diagnostics(overlay);
        fork.holes = HolePolicy::Allowed;
        fork.preserve_pinned_hole_aliases = true;
        let ty = fork.lower_type_ref_at(store, id, TypePosition::Existential);
        (ty, fork.take_diagnostics())
    }

    pub fn lower_type_path_with_overlay(
        &self,
        head: PathHead,
        segments: &[Name],
        overlay: &[ParamTy],
    ) -> LoweringTy {
        if overlay.is_empty() {
            return self.lower_type_path(head, segments);
        }
        let fork = self.fork_with_overlay(overlay);
        let ty = fork.lower_type_path(head, segments);
        self.merge_fork_diagnostics(&fork);
        ty
    }

    fn fork_with_overlay(&self, overlay: &[ParamTy]) -> LowerCtx<'db> {
        let mut generic_params = self.generic_params.clone();
        generic_params.extend_from_slice(overlay);
        LowerCtx {
            diags: self
                .diags
                .as_ref()
                .map(|_| std::cell::RefCell::new(Vec::new())),
            current_ref: std::cell::Cell::new(None),
            db: self.db,
            package_items: self.package_items,
            ns_context: self.ns_context.clone(),
            generic_params,
            self_ty: self.self_ty.clone(),
            self_impl_target: self.self_impl_target.clone(),
            bounds: self.bounds.clone(),
            holes: self.holes,
            preserve_pinned_hole_aliases: self.preserve_pinned_hole_aliases,
        }
    }

    fn fork_with_overlay_and_diagnostics(&self, overlay: &[ParamTy]) -> LowerCtx<'db> {
        let mut fork = self.fork_with_overlay(overlay);
        fork.diags = Some(std::cell::RefCell::new(Vec::new()));
        fork
    }

    fn merge_fork_diagnostics(&self, fork: &LowerCtx<'db>) {
        if let Some(diags) = &self.diags {
            diags.borrow_mut().extend(fork.take_diagnostics());
        }
    }

    fn lower_type_ref_inner(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        extraction_contract: bool,
        position: InnerPosition,
    ) -> LoweringTy {
        match &store[id].kind {
            TypeRefKind::Int => LoweringTy::int(),
            TypeRefKind::Bigint => LoweringTy::Bigint,
            TypeRefKind::Float => LoweringTy::float(),
            TypeRefKind::String => LoweringTy::string(),
            TypeRefKind::Bool => LoweringTy::bool(),
            TypeRefKind::Null => LoweringTy::null(),
            TypeRefKind::Never => LoweringTy::never(),
            TypeRefKind::Uint8Array => LoweringTy::Uint8Array,
            TypeRefKind::Unknown => LoweringTy::Unknown,
            TypeRefKind::Type => LoweringTy::Type,
            TypeRefKind::Optional { inner } => {
                LoweringTy::optional(self.lower_type_ref(store, *inner))
            }
            TypeRefKind::List { inner } => LoweringTy::list(self.lower_type_ref(store, *inner)),
            TypeRefKind::Map { key, value } => LoweringTy::Map {
                key: Box::new(self.lower_type_ref(store, *key)),
                value: Box::new(self.lower_type_ref(store, *value)),
            },
            TypeRefKind::Union { variants } => LoweringTy::union(
                variants
                    .iter()
                    .map(|variant| self.lower_type_ref(store, *variant)),
            ),
            TypeRefKind::Tuple { elements } => LoweringTy::Tuple(
                elements
                    .iter()
                    .map(|element| self.lower_type_ref(store, *element))
                    .collect(),
            ),
            TypeRefKind::Literal { value } => {
                LoweringTy::Literal(value.clone(), Freshness::Regular)
            }
            TypeRefKind::Function {
                params,
                ret,
                throws,
            } => LoweringTy::Function {
                params: params
                    .iter()
                    .map(|param| LoweringFunctionParamTy {
                        name: param.name.clone(),
                        ty: self.lower_type_ref(store, param.ty),
                        mode: if param.optional {
                            baml_type::FunctionParamMode::Optional
                        } else {
                            baml_type::FunctionParamMode::Required
                        },
                    })
                    .collect(),
                ret: Box::new(self.lower_type_ref(store, *ret)),
                throws: throws
                    .map(|throws| self.lower_type_ref(store, throws))
                    .unwrap_or_else(|| {
                        if extraction_contract {
                            return LoweringTy::Unknown;
                        }
                        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get())
                        {
                            diags.borrow_mut().push(LoweringDiag {
                                type_ref,
                                kind: LoweringDiagKind::FnTypeMissingThrows,
                            });
                        }
                        LoweringTy::never()
                    })
                    .into(),
            },
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => {
                let args: Vec<LoweringTy> = generic_args
                    .iter()
                    .map(|arg| self.lower_type_ref(store, *arg))
                    .collect();
                let bindings: Vec<(Name, LoweringTy)> = associated_type_bindings
                    .iter()
                    .map(|binding| (binding.name.clone(), self.lower_type_ref(store, binding.ty)))
                    .collect();
                let head = self.type_path_head(path.origin(), path);
                self.lower_path(head, path, args, bindings, position)
            }
            TypeRefKind::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => {
                let base_ty = self.lower_type_ref(store, *base);
                if interface.is_none()
                    && let Some(head) = self.projection_interface_for(&base_ty, member)
                {
                    return LoweringTy::AssociatedTypeProjection {
                        base: Box::new(base_ty),
                        interface: Box::new(head),
                        member: member.clone(),
                    };
                }
                let explicit = interface.map(|interface| {
                    self.lower_type_ref_at(store, interface, TypePosition::ConstraintHead)
                });
                let base_plain = baml_type::Ty::try_from(&base_ty);
                let explicit_plain = explicit.as_ref().map(baml_type::Ty::try_from).transpose();
                match (base_plain, explicit_plain) {
                    (Ok(base), Ok(explicit)) => {
                        let lowered = crate::interfaces::lower_projection(
                            self.db,
                            self.package_items.root,
                            &self.plain_bounds_env(),
                            base,
                            explicit,
                            member.clone(),
                        );
                        self.record_type_errors(lowered.diagnostics);
                        lowered.ty.as_lowering_ty().clone()
                    }
                    _ => {
                        self.record_no_infer(NoInferReason::ProjectionBase);
                        LoweringTy::error()
                    }
                }
            }
            TypeRefKind::Infer => match self.holes {
                HolePolicy::Allowed => LoweringTy::infer(),
                HolePolicy::Forbidden(reason) => {
                    self.record_no_infer(reason);
                    LoweringTy::error()
                }
            },
            TypeRefKind::Error | TypeRefKind::Missing => LoweringTy::error(),
        }
    }

    fn probe_projection_prefix(&self, head: PathHead, prefix: &[Name]) -> Option<LoweringTy> {
        let resolved = self.resolve_type(head, prefix);
        if matches!(
            resolved,
            Some(ResolvedTypeDefinition::Source(Definition::Enum(_)))
        ) || matches!(
            resolved,
            Some(ResolvedTypeDefinition::Exported(ref exported))
                if matches!(exported.as_ref(), crate::package_interface::ExportedType::Enum { .. })
        ) {
            return None;
        }
        let saved = self.diags.as_ref().map(|d| d.borrow().len());
        let ty = self.lower_path(
            head,
            prefix,
            Vec::new(),
            Vec::new(),
            InnerPosition::ConstraintHead,
        );
        let clean = match (&self.diags, saved) {
            (Some(diags), Some(saved)) => {
                let mut diags = diags.borrow_mut();
                let clean = diags.len() == saved;
                diags.truncate(saved);
                clean
            }
            _ => true,
        };
        (clean && !ty.contains_error()).then_some(ty)
    }

    fn plain_bounds_env(&self) -> rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>> {
        self.bounds.clone()
    }

    fn record_type_errors(&self, errors: Vec<crate::diagnostics::TirTypeError>) {
        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            for error in errors {
                diags.borrow_mut().push(LoweringDiag {
                    type_ref,
                    kind: LoweringDiagKind::Projection(Box::new(error)),
                });
            }
        }
    }

    fn projection_interface_for(
        &self,
        base: &LoweringTy,
        member: &Name,
    ) -> Option<LoweringInterface> {
        let declares = |name: &DeclName| {
            crate::interfaces::interface_declares_member(
                self.db,
                name,
                member,
                crate::interfaces::MemberNamespace::Type,
            )
        };
        let materialize = |target: &baml_type::Interface| {
            LoweringInterface::new(
                target.name.clone(),
                target.generics.iter().map(Into::into).collect(),
                target
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), ty.into()))
                    .collect(),
            )
        };
        match base {
            LoweringTy::TypeVar(param) => {
                let candidates: Vec<&baml_type::Interface> = self
                    .bounds
                    .get(param)
                    .map(|bounds| {
                        bounds
                            .iter()
                            .filter(|bound| declares(&bound.name))
                            .collect()
                    })
                    .unwrap_or_default();
                match candidates.as_slice() {
                    [only] => Some(materialize(only)),
                    _ => None,
                }
            }
            LoweringTy::Interface(name, args, pins) => declares(name)
                .then(|| LoweringInterface::new(name.clone(), args.clone(), pins.clone())),
            LoweringTy::AssociatedTypeProjection {
                base: prev_base,
                interface,
                member: prev_member,
                ..
            } => {
                let target = baml_type::Interface::try_from(interface.as_ref().clone()).ok()?;
                let prev_base = baml_type::Ty::try_from(prev_base.as_ref()).ok()?;
                let bound = crate::impls::realized_assoc_bound_plain(
                    self.db,
                    &target,
                    &prev_base,
                    prev_member,
                )?;
                match &bound {
                    baml_type::Ty::Interface(name, args, pins) => declares(name).then(|| {
                        materialize(&baml_type::Interface::new(
                            name.clone(),
                            args.clone(),
                            pins.clone(),
                        ))
                    }),
                    _ => None,
                }
            }
            _ if Some(base) == self.self_ty.as_ref() => self
                .self_impl_target
                .as_ref()
                .filter(|target| declares(&target.name))
                .map(materialize),
            _ => None,
        }
    }

    fn lower_path(
        &self,
        head: PathHead,
        segments: &[Name],
        args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        let short = segments.last().expect("type paths are never empty");

        let generic_head = match head {
            PathHead::Lang(_) => None,
            PathHead::Package(_) | PathHead::Plain => self
                .generic_params
                .iter()
                .rev()
                .find(|param| param.name() == &segments[0]),
        };
        if segments.len() == 1
            && let Some(param) = generic_head
        {
            return LoweringTy::TypeVar(param.clone());
        }
        if segments.len() > 1
            && let Some(param) = generic_head
        {
            if !args.is_empty() || !bindings.is_empty() {
                self.record_arity(short, args.len() + bindings.len(), 0);
            }
            let mut ty = LoweringTy::TypeVar(param.clone());
            for member in &segments[1..] {
                if let Some(interface) = self.projection_interface_for(&ty, member) {
                    ty = LoweringTy::AssociatedTypeProjection {
                        base: Box::new(ty),
                        interface: Box::new(interface),
                        member: member.clone(),
                    };
                    continue;
                }
                let Ok(ty_plain) = baml_type::Ty::try_from(&ty) else {
                    self.record_no_infer(NoInferReason::ProjectionBase);
                    return LoweringTy::error();
                };
                let lowered = crate::interfaces::lower_projection(
                    self.db,
                    self.package_items.root,
                    &self.plain_bounds_env(),
                    ty_plain,
                    None,
                    member.clone(),
                );
                self.record_type_errors(lowered.diagnostics);
                ty = lowered.ty.as_lowering_ty().clone();
                if matches!(ty, LoweringTy::Error) {
                    return ty;
                }
            }
            return ty;
        }

        if let Some(def) = self.resolve_type(head, segments) {
            return match def {
                ResolvedTypeDefinition::Source(def) => {
                    self.lower_definition(def, short, args, bindings, position)
                }
                ResolvedTypeDefinition::Exported(exported) => {
                    self.lower_exported_type(*exported, short, args, bindings, position)
                }
            };
        }

        if segments.len() == 1
            && segments[0].as_str() == "Self"
            && let Some(self_ty) = &self.self_ty
        {
            return self_ty.clone();
        }

        if segments.len() >= 2
            && args.is_empty()
            && bindings.is_empty()
            && let Some(enum_def) = self.resolve_type(head, &segments[..segments.len() - 1])
        {
            let enum_qtn = match enum_def {
                ResolvedTypeDefinition::Source(Definition::Enum(enum_loc)) => {
                    let enum_data = baml_compiler2_hir::item_data::enum_data(self.db, enum_loc);
                    enum_data
                        .variants
                        .iter()
                        .any(|variant| &variant.name == short)
                        .then(|| {
                            self.qualify(Definition::Enum(enum_loc), &segments[segments.len() - 2])
                        })
                }
                ResolvedTypeDefinition::Exported(exported) => match *exported {
                    crate::package_interface::ExportedType::Enum { qtn, variants } => variants
                        .iter()
                        .any(|variant| variant == short)
                        .then_some(qtn),
                    _ => None,
                },
                ResolvedTypeDefinition::Source(_) => None,
            };
            if let Some(qtn) = enum_qtn {
                return LoweringTy::EnumVariant(qtn, short.clone());
            }
        }

        let projection_head = || {
            if let Some(param) = self
                .generic_params
                .iter()
                .rev()
                .find(|param| param.name() == &segments[0])
            {
                return Some(LoweringTy::TypeVar(param.clone()));
            }
            if segments[0].as_str() == "Self" {
                return self.self_ty.clone();
            }
            None
        };
        if segments.len() > 1 && args.is_empty() && bindings.is_empty() {
            if let Some(head) = projection_head() {
                let mut ty = head;
                for member in &segments[1..] {
                    if let Some(interface) = self.projection_interface_for(&ty, member) {
                        ty = LoweringTy::AssociatedTypeProjection {
                            base: Box::new(ty),
                            interface: Box::new(interface),
                            member: member.clone(),
                        };
                        continue;
                    }
                    let Ok(ty_plain) = baml_type::Ty::try_from(&ty) else {
                        self.record_no_infer(NoInferReason::ProjectionBase);
                        return LoweringTy::error();
                    };
                    let lowered = crate::interfaces::lower_projection(
                        self.db,
                        self.package_items.root,
                        &self.plain_bounds_env(),
                        ty_plain,
                        None,
                        member.clone(),
                    );
                    self.record_type_errors(lowered.diagnostics);
                    ty = lowered.ty.as_lowering_ty().clone();
                    if matches!(ty, LoweringTy::Error) {
                        return ty;
                    }
                }
                return ty;
            }
            if let Some(prefix_ty) =
                self.probe_projection_prefix(head, &segments[..segments.len() - 1])
            {
                let member = segments.last().expect("checked len > 1");
                let head_plain = reject_holes(&prefix_ty);
                if let Some(iface_qtn) = crate::interfaces::interface_base_without_member_pin(
                    self.db,
                    &head_plain,
                    member,
                ) {
                    self.record_type_errors(vec![
                        crate::diagnostics::TirTypeError::InterfaceProjectionBase {
                            interface: iface_qtn,
                            member: member.clone(),
                        },
                    ]);
                    return LoweringTy::error();
                }
                let lowered = crate::interfaces::lower_projection(
                    self.db,
                    self.package_items.root,
                    &self.plain_bounds_env(),
                    head_plain,
                    None,
                    member.clone(),
                );
                self.record_type_errors(lowered.diagnostics);
                return lowered.ty.as_lowering_ty().clone();
            }
        }

        if let (Some(diags), Some(type_ref)) = (&self.diags, self.current_ref.get()) {
            diags.borrow_mut().push(LoweringDiag {
                type_ref,
                kind: LoweringDiagKind::Unresolved {
                    name: Name::new(
                        segments
                            .iter()
                            .map(Name::as_str)
                            .collect::<Vec<_>>()
                            .join("."),
                    ),
                    suggestions: self.type_suggestions(segments),
                },
            });
        }
        if let Some(package) = self.package_shadowed_by_item(head, segments) {
            self.record_type_errors(vec![crate::diagnostics::TirTypeError::ItemShadowsPackage {
                name: package,
            }]);
        }
        LoweringTy::error()
    }

    pub(crate) fn type_suggestions(&self, segments: &[Name]) -> Box<[Name]> {
        self.qualified_suggestions(segments, |items, item| items.types.contains_key(item))
    }

    pub(crate) fn value_suggestions(&self, segments: &[Name]) -> Box<[Name]> {
        if segments.len() < 2 {
            return Box::new([]);
        }
        let direct =
            self.qualified_suggestions(segments, |items, item| items.values.contains_key(item));
        if !direct.is_empty() {
            return direct;
        }
        (2..segments.len())
            .rev()
            .map(|split| segments.split_at(split))
            .find_map(|(type_path, members)| {
                let types = self.type_suggestions(type_path);
                (!types.is_empty()).then(|| {
                    types
                        .iter()
                        .map(|ty| {
                            Name::new(
                                std::iter::once(ty.as_str())
                                    .chain(members.iter().map(Name::as_str))
                                    .collect::<Vec<_>>()
                                    .join("."),
                            )
                        })
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    fn qualified_suggestions(
        &self,
        segments: &[Name],
        declares: impl Fn(&baml_compiler2_hir::namespace::NamespaceItems<'db>, &Name) -> bool,
    ) -> Box<[Name]> {
        let Some((item, written_ns)) = segments.split_last() else {
            return Box::new([]);
        };
        let relative: Vec<&Name> = self.ns_context.iter().chain(written_ns).collect();
        let mut candidates: Vec<(bool, &[Name])> = self
            .package_items
            .namespaces
            .iter()
            .filter(|(ns_path, ns_items)| ns_path.ends_with(written_ns) && declares(ns_items, item))
            .map(|(ns_path, _)| {
                (
                    !ns_path.iter().eq(relative.iter().copied()),
                    ns_path.as_slice(),
                )
            })
            .collect();
        candidates.sort();
        candidates.truncate(MAX_SUGGESTIONS);
        candidates
            .into_iter()
            .map(|(_, ns_path)| {
                Name::new(
                    std::iter::once("root")
                        .chain(ns_path.iter().map(Name::as_str))
                        .chain(std::iter::once(item.as_str()))
                        .collect::<Vec<_>>()
                        .join("."),
                )
            })
            .collect()
    }

    fn lower_definition(
        &self,
        def: Definition<'db>,
        short: &Name,
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        match def {
            Definition::Class(class_loc) => {
                let data = baml_compiler2_hir::item_data::class_data(self.db, class_loc);
                self.record_arity(short, args.len(), data.generic_params.len());
                enforce_arity(&mut args, data.generic_params.len());
                let qtn = self.qualify(def, short);
                class_lowering_ty(baml_compiler2_hir::package::lang_roots(self.db), qtn, args)
            }
            Definition::Interface(interface_loc) => {
                let data = baml_compiler2_hir::item_data::interface_data(self.db, interface_loc);
                self.record_arity(short, args.len(), data.generic_params.len());
                enforce_arity(&mut args, data.generic_params.len());
                let qtn = self.qualify(def, short);
                let declared: Vec<Name> = data
                    .associated_types
                    .iter()
                    .map(|assoc| assoc.name.clone())
                    .collect();
                let bindings =
                    self.lower_interface_pins(&qtn, &args, &declared, bindings, position, || {
                        let iface_params = interface_declared_params(self.db, interface_loc);
                        let self_param = interface_frame(self.db, interface_loc)
                            .into_iter()
                            .next()
                            .expect("interface frame starts with Self");
                        let assocs = data
                            .associated_types
                            .iter()
                            .map(|assoc| {
                                let default = crate::interfaces::interface_associated_type_default(
                                    self.db,
                                    interface_loc,
                                    assoc.name.clone(),
                                )
                                .map(|(d, _)| d);
                                (assoc.name.clone(), default)
                            })
                            .collect();
                        (self_param, iface_params, assocs)
                    });
                LoweringTy::Interface(qtn, args.into(), bindings.into())
            }
            Definition::Enum(_) => LoweringTy::Enum(self.qualify(def, short)),
            Definition::TypeAlias(alias_loc) => {
                let qtn = self.qualify(def, short);
                let params = type_alias_generic_frame(self.db, alias_loc);
                self.lower_type_alias_use(qtn, short, &params, args, bindings, position)
            }
            Definition::Function(_) | Definition::Let(_) => LoweringTy::error(),
        }
    }

    fn lower_exported_type(
        &self,
        exported: crate::package_interface::ExportedType,
        short: &Name,
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        use crate::package_interface::ExportedType;
        match exported {
            ExportedType::Class {
                qtn,
                generic_params,
                ..
            } => {
                self.record_arity(short, args.len(), generic_params.len());
                enforce_arity(&mut args, generic_params.len());
                class_lowering_ty(baml_compiler2_hir::package::lang_roots(self.db), qtn, args)
            }
            ExportedType::Enum { qtn, .. } => {
                self.record_arity(short, args.len(), 0);
                self.reject_non_interface_bindings(bindings);
                LoweringTy::Enum(qtn)
            }
            ExportedType::TypeAlias {
                qtn,
                generic_params,
                ..
            } => self.lower_type_alias_use(qtn, short, &generic_params, args, bindings, position),
            ExportedType::Interface {
                qtn,
                self_param,
                generic_params,
                associated_types,
                ..
            } => {
                self.record_arity(short, args.len(), generic_params.len());
                enforce_arity(&mut args, generic_params.len());
                let declared: Vec<Name> = associated_types
                    .iter()
                    .map(|assoc| assoc.name.clone())
                    .collect();
                let checked =
                    self.lower_interface_pins(&qtn, &args, &declared, bindings, position, || {
                        let assocs = associated_types
                            .iter()
                            .map(|assoc| (assoc.name.clone(), assoc.default.clone()))
                            .collect();
                        (self_param.clone(), generic_params.clone(), assocs)
                    });
                LoweringTy::Interface(qtn, args.into_boxed_slice(), checked.into_boxed_slice())
            }
        }
    }

    fn lower_interface_pins(
        &self,
        qtn: &DeclName,
        args: &[LoweringTy],
        declared: &[Name],
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
        load_existential_meta: impl FnOnce() -> (
            ParamTy,
            Vec<ParamTy>,
            Vec<(Name, Option<baml_type::Ty>)>,
        ),
    ) -> Vec<(Name, LoweringTy)> {
        let mut errors = Vec::new();
        let mut pins = validate_interface_pins(qtn, declared, bindings, &mut errors);
        if self.diags.is_some() && position != InnerPosition::ConstraintHead && !pins.is_empty() {
            let plain_args: Vec<baml_type::Ty> = args.iter().map(reject_holes).collect();
            let plain_pins: Vec<(Name, baml_type::Ty)> = pins
                .iter()
                .filter(|(_, ty)| !ty.contains_hole() && !ty.contains_error())
                .map(|(name, ty)| (name.clone(), reject_holes(ty)))
                .collect();
            if !plain_pins.is_empty() {
                let lowered =
                    baml_type::Ty::Interface(qtn.clone(), plain_args.into(), plain_pins.into());
                errors.extend(bound_binding_violations(self.db, &lowered));
            }
        }
        if position == InnerPosition::Existential && !declared.is_empty() {
            let defer_for_holes = self.preserve_pinned_hole_aliases
                && (args.iter().any(LoweringTy::contains_hole)
                    || pins.iter().any(|(_, ty)| ty.contains_hole()))
                && declared
                    .iter()
                    .any(|name| !pins.iter().any(|(n, _)| n == name));
            if defer_for_holes {
                pins.sort_by(|(a, _), (b, _)| a.cmp(b));
            } else {
                let (self_param, generic_params, assocs) = load_existential_meta();
                let plain_args: Vec<baml_type::Ty> = args.iter().map(reject_holes).collect();
                complete_existential_pins(
                    qtn,
                    &assocs,
                    &mut pins,
                    LoweringTy::error,
                    |default, so_far| {
                        let self_ty = baml_type::Ty::Interface(
                            qtn.clone(),
                            plain_args.clone().into(),
                            so_far
                                .iter()
                                .map(|(name, ty)| (name.clone(), reject_holes(ty)))
                                .collect(),
                        );
                        crate::interfaces::realize_associated_default(
                            default,
                            &generic_params,
                            &plain_args,
                            &self_param,
                            &self_ty,
                        )
                        .into()
                    },
                    &mut errors,
                );
            }
        } else {
            pins.sort_by(|(a, _), (b, _)| a.cmp(b));
        }
        self.record_type_errors(errors);
        pins
    }

    fn lower_type_alias_use(
        &self,
        qtn: DeclName,
        short: &Name,
        alias_params: &[ParamTy],
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: InnerPosition,
    ) -> LoweringTy {
        self.record_arity(short, args.len(), alias_params.len());
        enforce_arity(&mut args, alias_params.len());

        if position == InnerPosition::AliasRhs && bindings.is_empty() {
            return if alias_params.is_empty() {
                LoweringTy::TypeAlias(qtn)
            } else {
                LoweringTy::GenericTypeAlias(qtn, args.into())
            };
        }

        let preserve_hole_alias = position == InnerPosition::Existential
            && !alias_params.is_empty()
            && args.iter().any(LoweringTy::contains_hole)
            && (alias_has_generic_bounds(self.db, &qtn) || self.preserve_pinned_hole_aliases);
        let preserve_unpinned_hole_alias = preserve_hole_alias && bindings.is_empty();
        let preserve_pinned_hole_alias =
            preserve_hole_alias && !bindings.is_empty() && self.preserve_pinned_hole_aliases;

        let bare_existential = position == InnerPosition::Existential
            && alias_params.is_empty()
            && bindings.is_empty();

        if !preserve_unpinned_hole_alias
            && let Some((iface_qtn, iface_args, mut existing_pins)) =
                unfold_alias_to_interface(self.db, &qtn, &args)
            && (!bare_existential || interface_has_associated_types(self.db, &iface_qtn))
        {
            if preserve_pinned_hole_alias {
                return LoweringTy::Interface(qtn, args.into(), bindings.into());
            }
            if self.diags.is_some()
                && !alias_params.is_empty()
                && !args.iter().any(LoweringTy::contains_hole)
            {
                let alias_ty = LoweringTy::GenericTypeAlias(qtn.clone(), args.clone().into());
                let errors = crate::interfaces::type_generic_bound_errors(
                    self.db,
                    &self.plain_bounds_env(),
                    &alias_ty,
                );
                self.record_type_errors(errors);
            }
            existing_pins.extend(bindings);
            if let Some(Definition::Interface(iface_loc)) =
                crate::facts::definition_of(self.db, &iface_qtn)
            {
                return self.lower_definition(
                    Definition::Interface(iface_loc),
                    iface_qtn.name(),
                    iface_args,
                    existing_pins,
                    position,
                );
            }
            if let Some(exported) = crate::package_interface::mounted_type_row(self.db, &iface_qtn)
                && matches!(
                    exported,
                    crate::package_interface::ExportedType::Interface { .. }
                )
            {
                return self.lower_exported_type(
                    exported.clone(),
                    iface_qtn.name(),
                    iface_args,
                    existing_pins,
                    position,
                );
            }
            existing_pins.sort_by(|(a, _), (b, _)| a.cmp(b));
            return LoweringTy::Interface(iface_qtn, iface_args.into(), existing_pins.into());
        }

        if !bindings.is_empty() {
            self.reject_non_interface_bindings(bindings);
        }
        if alias_params.is_empty() {
            LoweringTy::TypeAlias(qtn)
        } else {
            LoweringTy::GenericTypeAlias(qtn, args.into())
        }
    }

    fn reject_non_interface_bindings(&self, bindings: Vec<(Name, LoweringTy)>) {
        for (name, _) in bindings {
            self.record_type_errors(vec![crate::diagnostics::TirTypeError::UnresolvedType {
                name,
                suggestions: Box::new([]),
            }]);
        }
    }

    pub fn path_head(&self, segments: &[Name]) -> PathHead {
        baml_compiler2_hir::package::path_head(
            self.db,
            self.package_items.root,
            &self.ns_context,
            segments,
        )
    }

    pub(crate) fn lexical_generic(&self, name: &Name) -> Option<&ParamTy> {
        self.generic_params
            .iter()
            .rev()
            .find(|param| param.name() == name)
    }

    pub(crate) fn package_shadowed_by_item(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<Name> {
        match (head, segments) {
            (PathHead::Plain, [first, _, ..])
                if baml_compiler2_hir::namespace::namespace_declares(
                    self.db,
                    self.package_items.root,
                    &self.ns_context,
                    first,
                ) && baml_compiler2_hir::package::path_package(
                    self.db,
                    self.package_items.root,
                    first,
                )
                .is_some() =>
            {
                Some(first.clone())
            }
            _ => None,
        }
    }

    pub fn type_path_head(&self, origin: baml_base::PathOrigin, segments: &[Name]) -> PathHead {
        baml_compiler2_hir::package::path_head_for(
            self.db,
            self.package_items.root,
            &self.ns_context,
            origin,
            segments,
        )
    }

    fn source_items(
        &self,
        package: baml_base::SourceRoot,
    ) -> &'db baml_compiler2_hir::package::PackageItems<'db> {
        if package == self.package_items.root {
            self.package_items
        } else {
            baml_compiler2_hir::package::package_items(self.db, package)
        }
    }

    pub(crate) fn resolve_type(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<ResolvedTypeDefinition<'db>> {
        if let PathHead::Package(package) | PathHead::Lang(package) = head
            && let Some((item, namespace)) = segments[1..].split_last()
        {
            if is_served_from_interface(self.db, package) {
                if let Some(exported) =
                    crate::package_interface::exported_type_row(self.db, package, namespace, item)
                {
                    return Some(ResolvedTypeDefinition::Exported(Box::new(exported.clone())));
                }
            } else if let Some(def) = self.source_items(package).lookup_type(namespace, item) {
                return Some(ResolvedTypeDefinition::Source(def));
            }
        }

        if let PathHead::Package(_) | PathHead::Plain = head
            && let [item] = segments
            && let Some(def) = self.package_items.lookup_type(&self.ns_context, item)
        {
            return Some(ResolvedTypeDefinition::Source(def));
        }

        None
    }

    pub fn resolve_value(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<crate::package_interface::ResolvedValue<'db>> {
        use crate::package_interface::ResolvedValue;
        if let PathHead::Package(package) | PathHead::Lang(package) = head
            && let Some((item, namespace)) = segments[1..].split_last()
        {
            if is_served_from_interface(self.db, package) {
                if let Some(function) =
                    crate::extern_loc::mounted_function_named(self.db, package, namespace, item)
                {
                    return Some(ResolvedValue::External(function));
                }
                if let Some(binding) =
                    crate::extern_loc::mounted_let_named(self.db, package, namespace, item)
                {
                    return Some(ResolvedValue::ExternalLet(binding));
                }
            } else if let Some(def) = self.source_items(package).lookup_value(namespace, item) {
                return Some(ResolvedValue::Source(def));
            }
        }
        if let PathHead::Package(_) | PathHead::Plain = head
            && let [item] = segments
            && let Some(def) = self.package_items.lookup_value(&self.ns_context, item)
        {
            return Some(ResolvedValue::Source(def));
        }
        None
    }

    pub fn resolve_type_definition(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<Definition<'db>> {
        match self.resolve_type(head, segments) {
            Some(ResolvedTypeDefinition::Source(def)) => Some(def),
            _ => None,
        }
    }

    pub fn resolve_exported_type_definition(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<Box<crate::package_interface::ExportedType>> {
        match self.resolve_type(head, segments) {
            Some(ResolvedTypeDefinition::Exported(exported)) => Some(exported),
            _ => None,
        }
    }

    pub fn lower_type_path(&self, head: PathHead, segments: &[Name]) -> LoweringTy {
        self.lower_path(
            head,
            segments,
            Vec::new(),
            Vec::new(),
            InnerPosition::Existential,
        )
    }

    pub fn qualify_definition(&self, def: Definition<'db>, short: &Name) -> DeclName {
        self.qualify(def, short)
    }

    fn qualify(&self, def: Definition<'db>, short: &Name) -> DeclName {
        let info = baml_compiler2_hir::file_package::file_package(self.db, def.file(self.db));
        DeclName::in_root(info.root, info.namespace_path, short.clone())
    }
}

pub fn substitute_params(ty: &baml_type::interned::Ty, args: &[baml_type::interned::Ty]) -> Ty {
    use baml_type::interned::TypeFlags;
    if !ty.flags().contains(TypeFlags::HAS_TYPEVAR) {
        return ty.clone();
    }
    if let InferTy::TypeVar(param) = ty.kind()
        && let Some(replacement) = args.get(param.index() as usize)
    {
        return replacement.clone();
    }
    Ty::intern(
        ty.kind()
            .map_children(|child| substitute_params(child, args)),
    )
}

pub(crate) fn substitute_params_through_arm(
    ty: &baml_type::interned::Ty,
    args: &[baml_type::interned::Ty],
    arm_args: &[baml_type::interned::Ty],
) -> Ty {
    use baml_type::interned::TypeFlags;
    if !ty.flags().contains(TypeFlags::HAS_TYPEVAR) {
        return ty.clone();
    }
    match ty.kind() {
        InferTy::AssociatedTypeProjection { .. } => substitute_params(ty, arm_args),
        InferTy::TypeVar(param) if args.get(param.index() as usize).is_some() => {
            args[param.index() as usize].clone()
        }
        kind => Ty::intern(
            kind.map_children(|child| substitute_params_through_arm(child, args, arm_args)),
        ),
    }
}

fn enforce_arity(args: &mut Vec<LoweringTy>, expected: usize) {
    args.truncate(expected);
    while args.len() < expected {
        args.push(LoweringTy::error());
    }
}

pub fn function_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class_loc)) => {
            let data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            extend_frame(&mut frame, data.generic_params.iter().map(|g| &g.name));
        }
        Some(MethodOwner::Interface(interface_loc)) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface_loc);
            extend_frame(&mut frame, &[Name::new("Self")]);
            extend_frame(&mut frame, data.generic_params.iter().map(|g| &g.name));
        }
        Some(MethodOwner::Impl(impl_loc)) => {
            frame = impl_frame(db, impl_loc);
        }
        None => {}
    }
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    extend_frame(&mut frame, &data.user_generic_params);
    extend_frame(&mut frame, &data.synthetic_effect_params);
    frame
}

fn builtin_structural(lang: LangRoots, qtn: &DeclName, arity: usize) -> Option<AliasTarget> {
    compiler_aliases::by_definition(lang, qtn)?.class_carrier(arity)
}

pub fn class_lowering_ty(lang: LangRoots, qtn: DeclName, mut args: Vec<LoweringTy>) -> LoweringTy {
    match builtin_structural(lang, &qtn, args.len()) {
        Some(AliasTarget::Future) => {
            let error_ty = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            let value_ty = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            LoweringTy::Future(Box::new(value_ty), Box::new(error_ty))
        }
        Some(AliasTarget::List) => {
            let element = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            LoweringTy::List(Box::new(element))
        }
        Some(AliasTarget::Map) => {
            let value = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            let key = args.pop().unwrap_or_else(|| unreachable!("checked arity"));
            LoweringTy::Map {
                key: Box::new(key),
                value: Box::new(value),
            }
        }
        Some(AliasTarget::Primitive(primitive)) => {
            LoweringTy::from(&baml_type::Ty::from_primitive(primitive))
        }
        Some(AliasTarget::Type) => LoweringTy::Type,
        Some(
            AliasTarget::Media(_)
            | AliasTarget::Json
            | AliasTarget::Void
            | AliasTarget::Never
            | AliasTarget::Unknown,
        )
        | None => LoweringTy::Class(qtn, args.into()),
    }
}

pub fn class_ty(lang: LangRoots, qtn: DeclName, args: Vec<Ty>) -> Ty {
    if let Some(ty) =
        compiler_aliases::by_definition(lang, &qtn).and_then(|alias| alias.lower_class(&args))
    {
        return ty;
    }
    Ty::intern(InferTy::Class(qtn, args.into()))
}

pub fn class_qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> DeclName {
    let package = baml_compiler2_hir::file_package::file_package(db, class.file(db));
    DeclName::in_root(
        package.root,
        package.namespace_path,
        baml_compiler2_hir::item_data::class_data(db, class)
            .name
            .clone(),
    )
}

pub fn class_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> baml_type::Ty {
    let args: Vec<LoweringTy> = class_generic_frame(db, class)
        .into_iter()
        .map(LoweringTy::TypeVar)
        .collect();
    reject_holes(&class_lowering_ty(
        baml_compiler2_hir::package::lang_roots(db),
        class_qualified_name(db, class),
        args,
    ))
}

pub fn enum_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: baml_compiler2_hir::loc::EnumLoc<'db>,
) -> baml_type::Ty {
    let data = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
    baml_type::Ty::Enum(qualify_def(db, Definition::Enum(enum_loc), &data.name))
}

pub fn declaration_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    definition: Definition<'db>,
) -> Option<baml_type::Ty> {
    match definition {
        Definition::Class(class) => Some(class_self_ty(db, class)),
        Definition::Enum(enum_loc) => Some(enum_self_ty(db, enum_loc)),
        Definition::Interface(_)
        | Definition::TypeAlias(_)
        | Definition::Function(_)
        | Definition::Let(_) => None,
    }
}

pub fn interface_generic_frame_params(names: &[Name]) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    extend_frame(&mut frame, names);
    frame
}

pub fn interface_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<ParamTy> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let mut names = vec![Name::new("Self")];
    names.extend(data.generic_params.iter().map(|g| g.name.clone()));
    interface_generic_frame_params(&names)
}

pub fn interface_declared_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<ParamTy> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    interface_frame(db, interface)[1..=data.generic_params.len()].to_vec()
}

pub fn impl_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Vec<ParamTy> {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let mut frame = Vec::new();
    ParamTy::extend_frame(
        &mut frame,
        &data
            .generics
            .iter()
            .map(|param| param.name.clone())
            .collect::<Vec<_>>(),
    );
    frame
}

pub fn impl_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> baml_type::Ty {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    reject_holes(
        &lower_ctx_for_file(db, block.file(db))
            .with_frame(impl_frame(db, block))
            .with_bounds(impl_generic_bounds(db, block))
            .lower_type_ref(&data.type_refs, data.for_target),
    )
}

pub(crate) fn lower_generic_bounds_fixpoint(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
    frame: &[ParamTy],
    params: &[ParamTy],
    declared: &[baml_compiler2_hir::item_data::GenericParamData],
    store: &TypeRefStore,
    seed: FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    if params.is_empty() || declared.iter().all(|param| param.bounds.is_empty()) {
        return seed;
    }
    let max_iters = params.len() + 2;
    let mut env = seed.clone();
    for iter in 0..max_iters {
        let ctx = lower_ctx_for_file(db, file)
            .with_frame(frame.to_vec())
            .with_bounds(env.clone());
        let mut next_env = seed.clone();
        let mut any_incomplete = false;
        for (param, param_data) in params.iter().zip(declared.iter()) {
            let mut bounds = Vec::with_capacity(param_data.bounds.len());
            for &type_ref in &param_data.bounds {
                let lowered = reject_holes(&ctx.lower_type_ref_at(
                    store,
                    type_ref,
                    TypePosition::ConstraintHead,
                ));
                if baml_type::contains_error(&lowered) {
                    any_incomplete = true;
                }
                if let Some(iface) = lowered.as_interface() {
                    bounds.push(iface);
                } else {
                    any_incomplete = true;
                }
            }
            if !bounds.is_empty() {
                next_env.insert(param.clone(), bounds);
            }
        }
        if next_env == env || (iter == 0 && !any_incomplete) {
            return next_env;
        }
        if iter + 1 == max_iters {
            for param in params {
                if next_env.get(param) != env.get(param) {
                    next_env.remove(param);
                }
            }
            return next_env;
        }
        env = next_env;
    }
    env
}

pub fn impl_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let frame = impl_frame(db, block);
    lower_generic_bounds_fixpoint(
        db,
        block.file(db),
        &frame,
        &frame,
        &data.generics,
        &data.type_refs,
        FxHashMap::default(),
    )
}

pub fn qualify_def<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    def: baml_compiler2_hir::contributions::Definition<'db>,
    name: &Name,
) -> baml_type::DeclName {
    let info = baml_compiler2_hir::file_package::file_package(db, def.file(db));
    DeclName::in_root(info.root, info.namespace_path, name.clone())
}

pub fn type_alias_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    extend_frame(
        &mut frame,
        baml_compiler2_hir::item_data::type_alias_data(db, alias)
            .generic_params
            .iter()
            .map(|g| &g.name),
    );
    frame
}

pub fn type_alias_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    let head = qualify_def(db, Definition::TypeAlias(alias), &data.name);
    if is_active_alias_lowering(&head) {
        return FxHashMap::default();
    }
    with_active_alias_lowering(&head, || {
        let frame = type_alias_generic_frame(db, alias);
        type_alias_generic_bounds_inner(db, alias, &frame)
    })
}

fn type_alias_generic_bounds_inner<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
    frame: &[ParamTy],
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    lower_generic_bounds_fixpoint(
        db,
        alias.file(db),
        frame,
        frame,
        &data.generic_params,
        &data.type_refs,
        FxHashMap::default(),
    )
}

pub fn class_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    extend_frame(
        &mut frame,
        baml_compiler2_hir::item_data::class_data(db, class)
            .generic_params
            .iter()
            .map(|g| &g.name),
    );
    frame
}

fn extend_frame<'a>(frame: &mut Vec<ParamTy>, names: impl IntoIterator<Item = &'a Name>) {
    for name in names {
        let index = u32::try_from(frame.len()).expect("generic frame index overflow");
        frame.push(ParamTy::new(index, name.clone()));
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignature {
    pub generic_params: Vec<ParamTy>,
    pub params: Vec<SignatureParam>,
    pub ret: baml_type::Ty,
    pub throws: baml_type::Ty,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignatureResult {
    pub signature: FunctionSignature,
    pub diagnostics: Box<[SignatureDiag]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureDiag {
    MissingThrows,
    ThrowsHole { type_ref: TypeRefId },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SignatureParam {
    pub name: Name,
    pub ty: baml_type::Ty,
    pub has_default: bool,
}

pub fn reject_holes(ty: &LoweringTy) -> baml_type::Ty {
    baml_type::Ty::try_from(ty).unwrap_or_else(|_| fill_holes_as_errors(ty))
}

fn fill_holes_as_errors(ty: &LoweringTy) -> baml_type::Ty {
    let fill_all = |tys: &[LoweringTy]| -> Box<[baml_type::Ty]> {
        tys.iter().map(fill_holes_as_errors).collect()
    };
    match ty {
        LoweringTy::Infer => baml_type::Ty::Error,
        LoweringTy::List(inner) => baml_type::Ty::List(Box::new(fill_holes_as_errors(inner))),
        LoweringTy::Map { key, value } => baml_type::Ty::Map {
            key: Box::new(fill_holes_as_errors(key)),
            value: Box::new(fill_holes_as_errors(value)),
        },
        LoweringTy::Union(members) => baml_type::Ty::Union(fill_all(members)),
        LoweringTy::Tuple(elements) => baml_type::Ty::Tuple(fill_all(elements)),
        LoweringTy::Class(name, args) => baml_type::Ty::Class(name.clone(), fill_all(args)),
        LoweringTy::GenericTypeAlias(name, args) => {
            baml_type::Ty::GenericTypeAlias(name.clone(), fill_all(args))
        }
        LoweringTy::Interface(name, args, assoc) => baml_type::Ty::Interface(
            name.clone(),
            fill_all(args),
            assoc
                .iter()
                .map(|(name, ty)| (name.clone(), fill_holes_as_errors(ty)))
                .collect(),
        ),
        LoweringTy::Function {
            params,
            ret,
            throws,
        } => baml_type::Ty::Function {
            params: params
                .iter()
                .map(|param| baml_type::FunctionParamTy {
                    name: param.name.clone(),
                    ty: fill_holes_as_errors(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(fill_holes_as_errors(ret)),
            throws: Box::new(fill_holes_as_errors(throws)),
        },
        LoweringTy::Future(value, error) => baml_type::Ty::Future(
            Box::new(fill_holes_as_errors(value)),
            Box::new(fill_holes_as_errors(error)),
        ),
        LoweringTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => baml_type::Ty::AssociatedTypeProjection {
            base: Box::new(fill_holes_as_errors(base)),
            interface: Box::new(baml_type::Interface::new(
                interface.name.clone(),
                fill_all(&interface.generics),
                interface
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), fill_holes_as_errors(ty)))
                    .collect(),
            )),
            member: member.clone(),
        },
        other => baml_type::Ty::try_from(other)
            .unwrap_or_else(|_| unreachable!("every hole-carrying shape is matched above")),
    }
}

pub fn class_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let frame = class_generic_frame(db, class);
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    lower_generic_bounds_fixpoint(
        db,
        class.file(db),
        &frame,
        &frame,
        &data.generic_params,
        &data.type_refs,
        FxHashMap::default(),
    )
}

pub fn function_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let frame = function_generic_frame(db, function);
    let mut seed = FxHashMap::default();
    let owner_len = match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => {
            let class_data = baml_compiler2_hir::item_data::class_data(db, class);
            seed.extend(class_generic_bounds(db, class));
            class_data.generic_params.len()
        }
        Some(MethodOwner::Interface(interface)) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface);
            seed.extend(interface_scope_bounds(db, interface));
            data.generic_params.len() + 1
        }
        Some(MethodOwner::Impl(impl_loc)) => {
            let impl_data = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
            seed.extend(impl_generic_bounds(db, impl_loc));
            impl_data.generics.len()
        }
        None => 0,
    };
    let data = baml_compiler2_hir::item_data::function_data(db, function);
    let own_params = frame.get(owner_len..).unwrap_or(&[]);
    lower_generic_bounds_fixpoint(
        db,
        function.file(db),
        &frame,
        own_params,
        &data.generic_params,
        &data.type_refs,
        seed,
    )
}

pub fn interface_scope_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let frame = interface_frame(db, interface);
    let mut seed = FxHashMap::default();
    if let Some(self_param) = frame.first() {
        let args: Vec<baml_type::Ty> = frame
            .iter()
            .skip(1)
            .take(data.generic_params.len())
            .map(|param| baml_type::Ty::TypeVar(param.clone()))
            .collect();
        seed.insert(
            self_param.clone(),
            vec![baml_type::Interface::new(
                interface_qualified_name(db, interface),
                args.into_boxed_slice(),
                Box::new([]),
            )],
        );
    }
    let declared_params = frame.get(1..).unwrap_or(&[]);
    lower_generic_bounds_fixpoint(
        db,
        interface.file(db),
        &frame,
        declared_params,
        &data.generic_params,
        &data.type_refs,
        seed,
    )
}

pub fn interface_qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> DeclName {
    let package = baml_compiler2_hir::file_package::file_package(db, interface.file(db));
    DeclName::in_root(
        package.root,
        package.namespace_path,
        baml_compiler2_hir::item_data::interface_data(db, interface)
            .name
            .clone(),
    )
}

pub(crate) fn signature_is_interface_contract<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> bool {
    matches!(
        baml_compiler2_hir::item_data::method_owner(db, function),
        Some(MethodOwner::Interface(_))
    ) && !baml_compiler2_hir::item_data::function_data(db, function)
        .metadata
        .is_language_internal
}

fn function_signature_cycle_initial<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    function: FunctionLoc<'db>,
) -> FunctionSignatureResult {
    lower_function_signature(db, function, ThrowsSource::Seed)
}

#[derive(Clone, Copy)]
enum ThrowsSource {
    Lowered,
    Seed,
}

pub fn owner_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Option<baml_type::Ty> {
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => Some(class_self_ty(db, class)),
        Some(MethodOwner::Impl(impl_loc)) => Some(impl_self_ty(db, impl_loc)),
        _ => None,
    }
}

pub fn owner_impl_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    frame: &[baml_type::ParamTy],
) -> Option<baml_type::Interface> {
    if let Some(MethodOwner::Impl(impl_loc)) =
        baml_compiler2_hir::item_data::method_owner(db, function)
        && let Some(facts) = crate::impls::impl_facts(db, impl_loc).for_display()
    {
        let interface = facts.interface.to_plain();
        if crate::package_interface::mounted_type_row(db, &interface.name).is_some() {
            let mut pins = interface.associated_types.to_vec();
            for (name, ty) in &facts.associated_types {
                let ty = ty.to_plain();
                if let Some((_, existing)) = pins.iter_mut().find(|(existing, _)| existing == name)
                {
                    *existing = ty;
                } else {
                    pins.push((name.clone(), ty));
                }
            }
            return Some(baml_type::Interface::new(
                interface.name,
                interface.generics,
                pins.into(),
            ));
        }
    }

    let target = baml_compiler2_hir::item_data::method_interface_target(db, function).as_ref()?;
    let ctx = lower_ctx_for_file(db, function.file(db))
        .with_frame(frame.to_vec())
        .with_bounds(function_generic_bounds(db, function));
    let interface = reject_holes(&ctx.lower_type_ref_at(
        &target.type_refs,
        target.target,
        TypePosition::ConstraintHead,
    ))
    .as_interface()?;
    let mut pins = target
        .associated_type_bindings
        .iter()
        .filter_map(|binding| {
            binding.type_ref.map(|type_ref| {
                (
                    binding.name.clone(),
                    reject_holes(&ctx.lower_type_ref(&target.type_refs, type_ref)),
                )
            })
        })
        .collect::<Vec<_>>();
    for (name, ty) in &interface.associated_types {
        if !pins.iter().any(|(have, _)| have == name) {
            pins.push((name.clone(), ty.clone()));
        }
    }
    Some(baml_type::Interface::new(
        interface.name.clone(),
        interface.generics,
        pins.into_boxed_slice(),
    ))
}

pub fn lowering_diag_error(kind: &LoweringDiagKind) -> crate::diagnostics::TirTypeError {
    use crate::diagnostics::TirTypeError;
    match kind {
        LoweringDiagKind::Unresolved { name, suggestions } => {
            crate::diagnostics::removed_reflect_spelling(name).unwrap_or(
                TirTypeError::UnresolvedType {
                    name: name.clone(),
                    suggestions: suggestions.clone(),
                },
            )
        }
        LoweringDiagKind::WrongArgCount {
            name,
            expected,
            got,
        } => TirTypeError::WrongNumberOfTypeArgs {
            type_name: name.clone(),
            expected: *expected,
            got: *got,
        },
        LoweringDiagKind::InvalidMapKey { key } => {
            TirTypeError::InvalidMapKeyType { key: key.clone() }
        }
        LoweringDiagKind::Projection(error) => (**error).clone(),
        LoweringDiagKind::FnTypeMissingThrows => TirTypeError::FunctionTypeMissingThrows,
        LoweringDiagKind::HoleNotAllowed {
            reason: NoInferReason::InterfaceSignature | NoInferReason::TypeBinding,
        } => TirTypeError::CannotInferType,
        LoweringDiagKind::HoleNotAllowed {
            reason: NoInferReason::ProjectionBase,
        } => TirTypeError::WildcardInProjectionSubject,
    }
}

fn extend_lowering_diagnostics(
    out: &mut Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)>,
    source_map: &baml_compiler2_hir::type_ref::TypeRefSourceMap,
    diagnostics: Vec<LoweringDiag>,
) {
    out.extend(diagnostics.into_iter().map(|diag| {
        (
            source_map.span(diag.type_ref),
            lowering_diag_error(&diag.kind),
        )
    }));
}

pub(crate) fn is_open_throws_contract(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> bool {
    const MAX_DEPTH: usize = 64;

    fn visit(facts: &crate::facts::Facts<'_>, ty: &Ty, active: &mut Vec<Ty>, depth: usize) -> bool {
        if depth >= MAX_DEPTH {
            return false;
        }
        match ty.kind() {
            InferTy::Unknown => true,
            InferTy::Union(members) => members
                .iter()
                .any(|member| visit(facts, member, active, depth + 1)),
            InferTy::TypeAlias(name) => {
                if active.contains(ty) {
                    return false;
                }
                let Some(target) = baml_type::normalize::TypeContext::alias_def(facts, name) else {
                    return false;
                };
                active.push(ty.clone());
                let res = visit(facts, &Ty::from_plain(&target), active, depth + 1);
                active.pop();
                res
            }
            InferTy::GenericTypeAlias(name, args) => {
                if active.contains(ty) {
                    return false;
                }
                let Some((params, body)) =
                    baml_type::normalize::TypeContext::generic_alias_template(facts, name)
                else {
                    return false;
                };
                let bindings: FxHashMap<ParamTy, Ty> =
                    params.into_iter().zip(args.iter().cloned()).collect();
                let expanded = Ty::from_plain(&body).substitute_bindings(&bindings);
                active.push(ty.clone());
                let res = visit(facts, &expanded, active, depth + 1);
                active.pop();
                res
            }
            _ => false,
        }
    }

    visit(
        &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
        ty,
        &mut Vec::new(),
        0,
    )
}

pub fn signature_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    use crate::diagnostics::TirTypeError;
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let frame = function_generic_frame(db, function);
    let bounds = function_generic_bounds(db, function);
    let concrete_self = owner_self_ty(db, function);
    let impl_target = owner_impl_target(db, function, &frame);
    let ctx = lower_ctx_for_file(db, function.file(db))
        .with_frame(frame)
        .with_bounds(bounds)
        .with_self_ty(concrete_self)
        .with_impl_target(impl_target);
    let elaborated_map =
        baml_compiler2_hir::item_data::elaborated_function_source_map(db, function);
    let scope_env = function_generic_bounds(db, function);
    let mut out: Vec<(text_size::TextRange, TirTypeError)> = Vec::new();
    let mut lower_and_judge = |type_ref: baml_compiler2_hir::type_ref::TypeRefId| {
        let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, type_ref);
        extend_lowering_diagnostics(&mut out, &elaborated_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((elaborated_map.type_refs.span(type_ref), error));
        }
    };
    let mut receiver_errors = Vec::new();
    for (index, param) in data.params.iter().enumerate() {
        if param.name.as_str() == "self"
            && matches!(data.type_refs[param.type_ref].kind, TypeRefKind::Missing)
        {
            if baml_compiler2_hir::item_data::method_owner(db, function).is_none() {
                let written = baml_compiler2_hir::item_data::function_source_map(db, function);
                receiver_errors.push((
                    written.param_spans[index],
                    TirTypeError::SelfParamOutsideMethod,
                ));
            }
            continue;
        }
        lower_and_judge(param.type_ref);
    }
    if let Some(ret) = data.return_type {
        lower_and_judge(ret);
    }
    out.extend(receiver_errors);
    if let Some(throws) = data.throws {
        let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, throws);
        extend_lowering_diagnostics(&mut out, &elaborated_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((elaborated_map.type_refs.span(throws), error));
        }
        if matches!(
            baml_compiler2_hir::body::function_body(db, function).as_ref(),
            baml_compiler2_hir::body::FunctionBody::Missing
                | baml_compiler2_hir::body::FunctionBody::Builtin(_)
        ) || matches!(
            baml_compiler2_hir::item_data::method_owner(db, function),
            Some(baml_compiler2_hir::item_data::MethodOwner::Interface(_))
        ) || baml_compiler2_hir::item_data::function_data(db, function)
            .trust_me_bro
            .is_some()
        {
            let plain_throws = reject_holes(&lowered);
            let panic_members = crate::layout::collect_panic_members(db, &scope_env, &plain_throws);
            if !panic_members.is_empty() {
                let vp = crate::render::Viewpoint::for_file(db, function.file(db));
                let mut extra_types: Vec<String> = panic_members
                    .iter()
                    .map(|ty| crate::render::Spell::spell(ty, &vp))
                    .collect();
                extra_types.sort();
                extra_types.dedup();
                out.push((
                    elaborated_map.type_refs.span(throws),
                    TirTypeError::ExtraneousThrowsDeclaration { extra_types },
                ));
            }
        }
    }
    let source_map = baml_compiler2_hir::item_data::function_source_map(db, function);
    let func_data = baml_compiler2_hir::item_data::function_data(db, function);
    for bound in func_data
        .generic_params
        .iter()
        .flat_map(|g| g.bounds.iter())
    {
        judge_constraint_head(
            db,
            &ctx,
            &func_data.type_refs,
            &source_map.type_refs,
            *bound,
            &mut out,
        );
    }
    for error in method_generic_shadowing(db, function, &func_data.generic_params) {
        out.push((source_map.name_span, error));
    }
    out
}

fn method_generic_shadowing<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    own: &[baml_compiler2_hir::item_data::GenericParamData],
) -> Vec<crate::diagnostics::TirTypeError> {
    use crate::diagnostics::{ShadowedParamOwner, TirTypeError};
    let Some(owner) = baml_compiler2_hir::item_data::method_owner(db, function) else {
        return Vec::new();
    };
    let shadowed = |names: &[&Name], param: &Name| names.contains(&param);
    match owner {
        MethodOwner::Class(class_loc) => {
            let data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            let names: Vec<&Name> = data.generic_params.iter().map(|g| &g.name).collect();
            own.iter()
                .filter(|param| shadowed(&names, &param.name))
                .map(|param| TirTypeError::TypeParamShadowed {
                    param_name: param.name.clone(),
                    type_name: data.name.clone(),
                    owner: ShadowedParamOwner::Class,
                })
                .collect()
        }
        MethodOwner::Interface(interface_loc) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface_loc);
            let names: Vec<&Name> = data.generic_params.iter().map(|g| &g.name).collect();
            own.iter()
                .filter(|param| shadowed(&names, &param.name))
                .map(|param| TirTypeError::TypeParamShadowed {
                    param_name: param.name.clone(),
                    type_name: data.name.clone(),
                    owner: ShadowedParamOwner::Interface,
                })
                .collect()
        }
        MethodOwner::Impl(impl_loc) => {
            let in_class = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc);
            let frame = impl_frame(db, impl_loc);
            let names: Vec<&Name> = frame.iter().map(ParamTy::name).collect();
            own.iter()
                .filter(|param| shadowed(&names, &param.name))
                .map(|param| match in_class {
                    Some(class) => TirTypeError::TypeParamShadowed {
                        param_name: param.name.clone(),
                        type_name: baml_compiler2_hir::item_data::class_data(db, class)
                            .name
                            .clone(),
                        owner: ShadowedParamOwner::Class,
                    },
                    None => TirTypeError::TypeParamShadowedImplParam {
                        param_name: param.name.clone(),
                    },
                })
                .collect()
        }
    }
}

pub(crate) fn bound_binding_violations(
    db: &dyn baml_compiler2_hir::Db,
    lowered: &baml_type::Ty,
) -> Vec<crate::diagnostics::TirTypeError> {
    let baml_type::Ty::Interface(qtn, generics, pins) = lowered else {
        return Vec::new();
    };
    if pins.is_empty() {
        return Vec::new();
    }
    let head = baml_type::Interface::new(qtn.clone(), generics.clone(), pins.clone());
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    let mut out = Vec::new();
    for (name, value) in pins {
        if baml_type_runtime::contains_typevar(value) || baml_type::contains_error(value) {
            continue;
        }
        let normalized = baml_type::normalize::normalize(value, &facts);
        for declared in
            baml_type::normalize::TypeContext::associated_type_bound(&facts, &head, name.clone())
        {
            if declared.generics.iter().any(baml_type::contains_error)
                || declared
                    .associated_types
                    .iter()
                    .any(|(_, ty)| baml_type::contains_error(ty))
            {
                continue;
            }
            if !crate::interfaces::normalized_arg_implements_bound(&facts, &normalized, &declared) {
                out.push(
                    crate::diagnostics::TirTypeError::AssociatedTypeBindingViolatesBound {
                        interface: qtn.clone(),
                        name: name.clone(),
                        binding: value.clone(),
                        bound: declared,
                    },
                );
            }
        }
    }
    out
}

fn judge_constraint_head(
    db: &dyn baml_compiler2_hir::Db,
    ctx: &LowerCtx<'_>,
    store: &TypeRefStore,
    source_map: &baml_compiler2_hir::type_ref::TypeRefSourceMap,
    bound: TypeRefId,
    out: &mut Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)>,
) {
    use crate::diagnostics::TirTypeError;
    let (lowered, diagnostics) =
        ctx.lower_type_ref_at_with_diagnostics(store, bound, TypePosition::ConstraintHead);
    extend_lowering_diagnostics(out, source_map, diagnostics);
    match &lowered {
        LoweringTy::Interface(qtn, ..)
            if qtn.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(db),
                baml_base::LangPackage::Reflect,
                "AnyFunction",
            ) =>
        {
            out.push((
                source_map.span(bound),
                TirTypeError::BuiltinInterfaceNotABound {
                    interface: qtn.clone(),
                },
            ));
        }
        LoweringTy::Interface(..) => {
            for error in bound_binding_violations(db, &reject_holes(&lowered)) {
                out.push((source_map.span(bound), error));
            }
        }
        _ if lowered.contains_error() => {}
        _ => {
            out.push((
                source_map.span(bound),
                TirTypeError::GenericBoundNotInterface {
                    bound: reject_holes(&lowered),
                },
            ));
        }
    }
}

pub fn class_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    let source_map = baml_compiler2_hir::item_data::class_source_map(db, class);
    let frame = class_generic_frame(db, class);
    let ctx = lower_ctx_for_file(db, class.file(db))
        .with_frame(frame)
        .with_bounds(class_generic_bounds(db, class));
    let mut out = Vec::new();
    let scope_env = class_generic_bounds(db, class);
    for field in &data.fields {
        let (lowered, diagnostics) =
            ctx.lower_type_ref_with_diagnostics(&data.type_refs, field.type_ref);
        extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((source_map.type_refs.span(field.type_ref), error));
        }
    }
    for bound in data.generic_params.iter().flat_map(|g| g.bounds.iter()) {
        judge_constraint_head(
            db,
            &ctx,
            &data.type_refs,
            &source_map.type_refs,
            *bound,
            &mut out,
        );
    }
    out
}

fn file_root(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
) -> baml_base::SourceRoot {
    baml_compiler2_hir::file_package::file_package(db, file).root
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeclCycles {
    pub invalid_aliases: Vec<DeclName>,
    pub class_cycles: Vec<Vec<DeclName>>,
}

#[salsa::tracked(returns(ref))]
pub fn package_decl_cycles(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> DeclCycles {
    let mut aliases = std::collections::HashMap::new();
    let mut alias_cycle_inputs = std::collections::HashMap::new();
    let mut generic_alias_templates = std::collections::HashMap::new();
    let mut class_fields = std::collections::HashMap::new();
    for ns in baml_compiler2_hir::package::package_items(db, root)
        .namespaces
        .values()
    {
        for (name, def) in &ns.types {
            match def {
                Definition::TypeAlias(loc) => {
                    let head = qualify_def(db, *def, name);
                    let rhs = type_alias_value(db, *loc);
                    if !baml_compiler2_hir::item_data::type_alias_data(db, *loc)
                        .generic_params
                        .is_empty()
                    {
                        generic_alias_templates.insert(
                            head.clone(),
                            (type_alias_generic_frame(db, *loc), rhs.clone()),
                        );
                        let bounds = type_alias_generic_bounds(db, *loc);
                        if bounds.is_empty() {
                            alias_cycle_inputs.insert(head.clone(), rhs.clone());
                        } else {
                            let mut parts = vec![rhs.clone()];
                            for ifaces in bounds.values() {
                                for iface in ifaces {
                                    parts.push(baml_type::Ty::Interface(
                                        iface.name.clone(),
                                        iface.generics.clone(),
                                        iface.associated_types.clone(),
                                    ));
                                }
                            }
                            alias_cycle_inputs
                                .insert(head.clone(), baml_type::Ty::Tuple(parts.into()));
                        }
                    } else {
                        alias_cycle_inputs.insert(head.clone(), rhs.clone());
                    }
                    aliases.insert(head, rhs);
                }
                Definition::Class(loc) => {
                    let fields = resolve_class_fields(db, *loc)
                        .iter()
                        .map(|(n, ty, _)| (n.clone(), ty.clone()))
                        .collect::<Vec<_>>();
                    class_fields.insert(qualify_def(db, *def, name), fields);
                }
                _ => {}
            }
        }
    }
    let mut worklist: Vec<DeclName> = Vec::new();
    let collect_alias_refs = |ty: &baml_type::Ty, worklist: &mut Vec<DeclName>| {
        let _ = ty.as_lowering_ty().any_node(&mut |node| {
            match node {
                LoweringTy::TypeAlias(qn) | LoweringTy::GenericTypeAlias(qn, _) => {
                    worklist.push(qn.clone());
                }
                _ => {}
            }
            false
        });
    };
    for ty in aliases.values().chain(alias_cycle_inputs.values()) {
        collect_alias_refs(ty, &mut worklist);
    }
    for fields in class_fields.values() {
        for (_, ty) in fields {
            collect_alias_refs(ty, &mut worklist);
        }
    }
    let mut visited: rustc_hash::FxHashSet<DeclName> = aliases.keys().cloned().collect();
    while let Some(qn) = worklist.pop() {
        if !visited.insert(qn.clone()) {
            continue;
        }
        let external =
            if let Some(Definition::TypeAlias(loc)) = crate::facts::definition_of(db, &qn) {
                Some((type_alias_generic_frame(db, loc), type_alias_value(db, loc)))
            } else if let Some(crate::package_interface::ExportedType::TypeAlias {
                generic_params,
                resolved,
                ..
            }) = crate::package_interface::mounted_type_row(db, &qn)
            {
                Some((generic_params.clone(), resolved.clone()))
            } else {
                None
            };
        let Some((params, resolved)) = external else {
            continue;
        };
        collect_alias_refs(&resolved, &mut worklist);
        if params.is_empty() {
            alias_cycle_inputs.insert(qn.clone(), resolved.clone());
        } else {
            generic_alias_templates.insert(qn.clone(), (params, resolved.clone()));
        }
        aliases.insert(qn, resolved);
    }
    let mut invalid_aliases: Vec<DeclName> =
        baml_type::decl_cycles::find_invalid_alias_cycles_with_generic_templates(
            &alias_cycle_inputs,
            &generic_alias_templates,
        )
        .into_iter()
        .filter(|n| n.root() == root)
        .collect();
    invalid_aliases.sort();
    let class_cycles = baml_type::decl_cycles::find_invalid_class_cycles_with_generics(
        &class_fields,
        &aliases,
        &generic_alias_templates,
    )
    .into_iter()
    .map(|cycle| cycle.members)
    .collect();
    DeclCycles {
        invalid_aliases,
        class_cycles,
    }
}

pub fn interface_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    use crate::diagnostics::TirTypeError;
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let frame = interface_frame(db, interface);
    let ctx = lower_ctx_for_file(db, interface.file(db))
        .with_frame(frame)
        .with_bounds(interface_scope_bounds(db, interface));
    let source_map = baml_compiler2_hir::item_data::interface_source_map(db, interface);
    let mut out = Vec::new();
    let scope_env = interface_scope_bounds(db, interface);
    let judge = |type_ref: baml_compiler2_hir::type_ref::TypeRefId,
                 out: &mut Vec<(text_size::TextRange, TirTypeError)>| {
        let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, type_ref);
        extend_lowering_diagnostics(out, &source_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((source_map.type_refs.span(type_ref), error));
        }
    };
    for field in &data.fields {
        judge(field.type_ref, &mut out);
    }
    {
        let resolved = crate::interfaces::resolve_interface_required_methods(db, interface);
        let scope_env = interface_scope_bounds(db, interface);
        for (index, method) in resolved.iter().enumerate() {
            let mut env = scope_env.clone();
            for (param, bounds) in &method.generic_params {
                env.insert(param.clone(), bounds.clone());
            }
            let span = source_map
                .required_method_spans
                .get(index)
                .map(|sig_map| sig_map.name_span)
                .unwrap_or(source_map.name_span);
            for error in crate::interfaces::type_generic_bound_errors(
                db,
                &env,
                method.function_ty.as_lowering_ty(),
            ) {
                out.push((span, error));
            }
        }
    }
    for bound in data.generic_params.iter().flat_map(|g| g.bounds.iter()) {
        judge_constraint_head(
            db,
            &ctx,
            &data.type_refs,
            &source_map.type_refs,
            *bound,
            &mut out,
        );
    }
    for assoc in &data.associated_types {
        let Some(bound) = assoc.bound else { continue };
        judge_constraint_head(
            db,
            &ctx,
            &data.type_refs,
            &source_map.type_refs,
            bound,
            &mut out,
        );
    }
    for assoc in &data.associated_types {
        let Some(default_ref) = assoc.default else {
            continue;
        };
        let Some((_, diagnostics)) =
            crate::interfaces::interface_associated_type_default(db, interface, assoc.name.clone())
        else {
            continue;
        };
        for error in diagnostics {
            out.push((source_map.type_refs.span(default_ref), error));
        }
    }
    {
        let facts = crate::facts::Facts::with_bounds(
            db,
            interface.file(db).source_root(db),
            interface_scope_bounds(db, interface),
        );
        let own_params: Vec<baml_type::Ty> = interface_declared_params(db, interface)
            .iter()
            .map(|param| baml_type::Ty::TypeVar(param.clone()))
            .collect();
        let head = baml_type::Interface::new(
            interface_qualified_name(db, interface),
            own_params.into(),
            Box::new([]),
        );
        for assoc in &data.associated_types {
            let (Some(default_ref), Some(_)) = (assoc.default, assoc.bound) else {
                continue;
            };
            let Some((default_ty, _diags)) = crate::interfaces::interface_associated_type_default(
                db,
                interface,
                assoc.name.clone(),
            ) else {
                continue;
            };
            let normalized = baml_type::normalize::normalize(&default_ty, &facts);
            for declared in baml_type::normalize::TypeContext::associated_type_bound(
                &facts,
                &head,
                assoc.name.clone(),
            ) {
                if !crate::interfaces::normalized_arg_implements_bound(
                    &facts,
                    &normalized,
                    &declared,
                ) {
                    out.push((
                        source_map.type_refs.span(default_ref),
                        TirTypeError::AssociatedTypeDefaultViolatesBound {
                            interface: interface_qualified_name(db, interface),
                            name: assoc.name.clone(),
                            default: default_ty.clone(),
                            bound: declared,
                        },
                    ));
                }
            }
        }
    }
    for &method in &data.methods {
        for diag in &function_signature_with_diagnostics(db, method).diagnostics {
            let span = match diag {
                SignatureDiag::MissingThrows => {
                    baml_compiler2_hir::item_data::function_source_map(db, method).name_span
                }
                SignatureDiag::ThrowsHole { type_ref } => {
                    baml_compiler2_hir::item_data::elaborated_function_source_map(db, method)
                        .type_refs
                        .span(*type_ref)
                }
            };
            out.push((
                span,
                TirTypeError::InterfaceMethodMissingThrows {
                    interface: interface_qualified_name(db, interface),
                    method: baml_compiler2_hir::item_data::function_data(db, method)
                        .name
                        .clone(),
                },
            ));
        }
    }
    for assoc in &data.associated_types {
        if let Some(bound) = assoc.bound {
            let _ = ctx.lower_type_ref_at(&data.type_refs, bound, TypePosition::ConstraintHead);
        }
    }
    if let Some(chain) = crate::interfaces::interface_requires_cycle(db, interface) {
        out.push((
            source_map.name_span,
            TirTypeError::InterfaceRequiresCycle { chain },
        ));
    }
    for &target in &data.requires {
        let (lowered, diagnostics) = ctx.lower_type_ref_at_with_diagnostics(
            &data.type_refs,
            target,
            TypePosition::ConstraintHead,
        );
        extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
        if !lowered.contains_error() && !matches!(lowered, LoweringTy::Interface(..)) {
            out.push((
                source_map.type_refs.span(target),
                TirTypeError::InterfaceRequiresNonInterface {
                    interface: interface_qualified_name(db, interface),
                    target: reject_holes(&lowered),
                },
            ));
        }
    }
    out
}

#[salsa::tracked(returns(ref))]
pub fn resolve_class_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(
    Name,
    baml_type::Ty,
    baml_compiler2_hir::item_tree::ClassFieldAttrs,
)> {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    let ctx = lower_ctx_for_file(db, class.file(db))
        .with_frame(class_generic_frame(db, class))
        .with_bounds(class_generic_bounds(db, class));
    data.fields
        .iter()
        .map(|field| {
            (
                field.name.clone(),
                reject_holes(&ctx.lower_type_ref(&data.type_refs, field.type_ref)),
                field.attrs.clone(),
            )
        })
        .collect()
}

#[salsa::tracked(returns(ref))]
pub fn let_declared_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> Option<baml_type::Ty> {
    let data = baml_compiler2_hir::item_data::let_data(db, binding);
    let annotation = data.annotation?;
    let ctx = lower_ctx_for_file(db, binding.file(db));
    Some(reject_holes(
        &ctx.lower_type_ref(&data.type_refs, annotation),
    ))
}

pub fn let_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let data = baml_compiler2_hir::item_data::let_data(db, binding);
    let Some(annotation) = data.annotation else {
        return Vec::new();
    };
    let ctx = lower_ctx_for_file(db, binding.file(db));
    let (lowered, diagnostics) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, annotation);
    let source_map = baml_compiler2_hir::item_data::let_source_map(db, binding);
    let mut out = Vec::new();
    extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
    for error in crate::interfaces::type_generic_bound_errors(db, &FxHashMap::default(), &lowered) {
        out.push((source_map.type_refs.span(annotation), error));
    }
    out
}

pub fn type_alias_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: baml_compiler2_hir::loc::TypeAliasLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    let source_map = baml_compiler2_hir::item_data::type_alias_source_map(db, alias);
    let frame = type_alias_generic_frame(db, alias);
    let scope_env = type_alias_generic_bounds(db, alias);
    let ctx = lower_ctx_for_file(db, alias.file(db))
        .with_frame(frame.clone())
        .with_bounds(scope_env.clone());
    let mut out = Vec::new();
    for (idx, param) in data.generic_params.iter().enumerate() {
        if data.generic_params[..idx]
            .iter()
            .any(|prev| prev.name == param.name)
        {
            out.push((
                source_map.name_span,
                crate::diagnostics::TirTypeError::DuplicateGenericParam {
                    name: param.name.clone(),
                },
            ));
        }
    }
    let head = qualify_def(db, Definition::TypeAlias(alias), &data.name);
    with_active_alias_lowering(&head, || {
        for bound in data.generic_params.iter().flat_map(|g| g.bounds.iter()) {
            judge_constraint_head(
                db,
                &ctx,
                &data.type_refs,
                &source_map.type_refs,
                *bound,
                &mut out,
            );
        }
    });
    if let Some(value) = data.value {
        let (lowered, diagnostics) = with_active_alias_lowering(&head, || {
            ctx.lower_alias_rhs_with_diagnostics(&data.type_refs, value)
        });
        extend_lowering_diagnostics(&mut out, &source_map.type_refs, diagnostics);
        for error in crate::interfaces::type_generic_bound_errors(db, &scope_env, &lowered) {
            out.push((source_map.type_refs.span(value), error));
        }
        if !frame.is_empty() && !lowered.contains_error() {
            for param in &frame {
                let used = lowered
                    .any_node(&mut |node| matches!(node, LoweringTy::TypeVar(p) if p == param));
                if !used {
                    out.push((
                        source_map.name_span,
                        crate::diagnostics::TirTypeError::UnusedTypeAliasGenericParam {
                            alias: data.name.clone(),
                            param: param.name().clone(),
                        },
                    ));
                }
            }
        }
    }
    if package_decl_cycles(db, file_root(db, alias.file(db)))
        .invalid_aliases
        .binary_search(&head)
        .is_ok()
    {
        out.push((
            source_map.name_span,
            crate::diagnostics::TirTypeError::AliasCycle {
                name: data.name.clone(),
            },
        ));
    }
    out
}

pub fn function_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> &'db FunctionSignature {
    &function_signature_with_diagnostics(db, function).signature
}

#[salsa::tracked(returns(ref), cycle_initial = function_signature_cycle_initial)]
pub fn function_signature_with_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FunctionSignatureResult {
    lower_function_signature(db, function, ThrowsSource::Lowered)
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeclaredThrows {
    Omitted,
    Partial { named: baml_type::Ty },
    Closed(baml_type::Ty),
}

#[salsa::tracked(returns(ref))]
pub fn declared_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> DeclaredThrows {
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let Some(throws) = data.throws else {
        return DeclaredThrows::Omitted;
    };
    let lowered = signature_lower_ctx(db, function).lower_type_ref(&data.type_refs, throws);
    let (named, open) = throws_clause_parts(&lowered);
    if open {
        DeclaredThrows::Partial { named }
    } else {
        DeclaredThrows::Closed(reject_holes(&lowered))
    }
}

fn signature_lower_ctx<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> LowerCtx<'db> {
    let frame = function_generic_frame(db, function);
    let impl_target = owner_impl_target(db, function, &frame);
    lower_ctx_for_file(db, function.file(db))
        .with_frame(frame)
        .with_bounds(function_generic_bounds(db, function))
        .with_self_ty(owner_self_ty(db, function))
        .with_impl_target(impl_target)
}

fn lower_function_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    throws_source: ThrowsSource,
) -> FunctionSignatureResult {
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let frame = function_generic_frame(db, function);
    let concrete_self = owner_self_ty(db, function);
    let owner = baml_compiler2_hir::item_data::method_owner(db, function);
    let interface_owner = signature_is_interface_contract(db, function);
    let ctx = signature_lower_ctx(db, function);
    let ctx = if interface_owner {
        ctx.with_holes_forbidden(NoInferReason::InterfaceSignature)
    } else {
        ctx
    };
    let self_ty = |param: &baml_compiler2_hir::item_data::ElaboratedParamData| {
        if param.name.as_str() != "self"
            || !matches!(data.type_refs[param.type_ref].kind, TypeRefKind::Missing)
        {
            return None;
        }
        match owner {
            Some(MethodOwner::Interface(_)) => Some(baml_type::Ty::TypeVar(
                frame
                    .first()
                    .cloned()
                    .expect("interface frame starts with Self"),
            )),
            _ => concrete_self.clone(),
        }
    };
    let params = data
        .params
        .iter()
        .map(|param| SignatureParam {
            name: param.name.clone(),
            ty: self_ty(param).unwrap_or_else(|| {
                reject_holes(&ctx.lower_type_ref(&data.type_refs, param.type_ref))
            }),
            has_default: param.has_default,
        })
        .collect();
    let ret = data
        .return_type
        .map(|ret| reject_holes(&ctx.lower_type_ref(&data.type_refs, ret)))
        .unwrap_or_else(baml_type::Ty::error);
    let mut diagnostics = Vec::new();
    let body_throws = |db: &'db dyn baml_compiler2_hir::Db| match throws_source {
        ThrowsSource::Lowered => crate::callable::callable_throws(db, function).0,
        ThrowsSource::Seed => baml_type::Ty::never(),
    };
    let throws = match (data.throws, interface_owner) {
        (Some(throws), true) => {
            let (lowered, diags) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, throws);
            diagnostics.extend(diags.iter().filter_map(|diag| match diag.kind {
                LoweringDiagKind::HoleNotAllowed { .. } => Some(SignatureDiag::ThrowsHole {
                    type_ref: diag.type_ref,
                }),
                _ => None,
            }));
            reject_holes(&lowered)
        }
        (None, true) => {
            diagnostics.push(SignatureDiag::MissingThrows);
            baml_type::Ty::error()
        }
        (_, false) => match declared_throws(db, function) {
            DeclaredThrows::Closed(declared) => declared.clone(),
            DeclaredThrows::Partial { .. } | DeclaredThrows::Omitted => body_throws(db),
        },
    };
    FunctionSignatureResult {
        signature: FunctionSignature {
            generic_params: frame,
            params,
            ret,
            throws,
        },
        diagnostics: diagnostics.into_boxed_slice(),
    }
}

pub fn class_field_types<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(Name, baml_type::Ty)> {
    resolve_class_fields(db, class)
        .iter()
        .map(|(name, ty, _)| (name.clone(), ty.clone()))
        .collect()
}

#[salsa::tracked(returns(ref))]
fn type_alias_value_tracked<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    type_alias_value_uncached(db, alias)
}

pub fn type_alias_value<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    if ACTIVE_ALIAS_LOWERING.with(|active| active.borrow().is_empty()) {
        return type_alias_value_tracked(db, alias).clone();
    }
    type_alias_value_uncached(db, alias)
}

fn type_alias_value_uncached<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
    let head = qualify_def(db, Definition::TypeAlias(alias), &data.name);
    if is_active_alias_lowering(&head) {
        return baml_type::Ty::error();
    }
    with_active_alias_lowering(&head, || {
        let frame = type_alias_generic_frame(db, alias);
        let bounds = type_alias_generic_bounds_inner(db, alias, &frame);
        let ctx = lower_ctx_for_file(db, alias.file(db))
            .with_frame(frame)
            .with_bounds(bounds);
        data.value
            .map(|value| reject_holes(&ctx.lower_alias_rhs(&data.type_refs, value)))
            .unwrap_or_else(baml_type::Ty::error)
    })
}

std::thread_local! {
    static ACTIVE_ALIAS_LOWERING: std::cell::RefCell<Vec<DeclName>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn with_active_alias_lowering<R>(head: &DeclName, f: impl FnOnce() -> R) -> R {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTIVE_ALIAS_LOWERING.with(|active| {
                active.borrow_mut().pop();
            });
        }
    }
    ACTIVE_ALIAS_LOWERING.with(|active| {
        active.borrow_mut().push(head.clone());
    });
    let _guard = Guard;
    f()
}

fn is_active_alias_lowering(head: &DeclName) -> bool {
    ACTIVE_ALIAS_LOWERING.with(|active| active.borrow().contains(head))
}

pub(crate) struct InterfaceAssocMeta {
    pub self_param: ParamTy,
    pub generic_params: Vec<ParamTy>,
    pub associated_types: Vec<(Name, Option<baml_type::Ty>)>,
}

pub(crate) fn is_type_alias_qtn(db: &dyn baml_compiler2_hir::Db, qtn: &DeclName) -> bool {
    matches!(
        crate::facts::definition_of(db, qtn),
        Some(Definition::TypeAlias(_))
    ) || matches!(
        crate::package_interface::mounted_type_row(db, qtn),
        Some(crate::package_interface::ExportedType::TypeAlias { .. })
    )
}

pub(crate) fn interface_assoc_meta(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<InterfaceAssocMeta> {
    if let Some(Definition::Interface(iface_loc)) = crate::facts::definition_of(db, qtn) {
        let data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
        let generic_params = interface_declared_params(db, iface_loc);
        let self_param = interface_frame(db, iface_loc)
            .into_iter()
            .next()
            .expect("interface frame starts with Self");
        let associated_types = data
            .associated_types
            .iter()
            .map(|assoc| {
                let default = crate::interfaces::interface_associated_type_default(
                    db,
                    iface_loc,
                    assoc.name.clone(),
                )
                .map(|(d, _)| d);
                (assoc.name.clone(), default)
            })
            .collect();
        return Some(InterfaceAssocMeta {
            self_param,
            generic_params,
            associated_types,
        });
    }
    let crate::package_interface::ExportedType::Interface {
        self_param,
        generic_params,
        associated_types,
        ..
    } = crate::package_interface::mounted_type_row(db, qtn)?
    else {
        return None;
    };
    Some(InterfaceAssocMeta {
        self_param: self_param.clone(),
        generic_params: generic_params.clone(),
        associated_types: associated_types
            .iter()
            .map(|assoc| (assoc.name.clone(), assoc.default.clone()))
            .collect(),
    })
}

pub(crate) fn validate_interface_pins<T>(
    interface: &DeclName,
    declared: &[Name],
    raw_pins: Vec<(Name, T)>,
    errors: &mut Vec<crate::diagnostics::TirTypeError>,
) -> Vec<(Name, T)> {
    let mut checked: Vec<(Name, T)> = Vec::with_capacity(raw_pins.len());
    for (name, value) in raw_pins {
        if !declared.contains(&name) {
            errors.push(crate::diagnostics::TirTypeError::UnresolvedType {
                name,
                suggestions: declared.to_vec().into_boxed_slice(),
            });
            continue;
        }
        if checked.iter().any(|(seen, _)| seen == &name) {
            errors.push(
                crate::diagnostics::TirTypeError::DuplicateAssociatedTypeBinding {
                    interface: interface.clone(),
                    name,
                },
            );
            continue;
        }
        checked.push((name, value));
    }
    checked
}

pub(crate) fn complete_existential_pins<T>(
    interface: &DeclName,
    assocs: &[(Name, Option<baml_type::Ty>)],
    pins: &mut Vec<(Name, T)>,
    error_ty: impl Fn() -> T,
    realize_default: impl Fn(&baml_type::Ty, &[(Name, T)]) -> T,
    errors: &mut Vec<crate::diagnostics::TirTypeError>,
) {
    let mut missing = Vec::new();
    for (assoc_name, default) in assocs {
        if pins.iter().any(|(n, _)| n == assoc_name) {
            continue;
        }
        if let Some(default) = default {
            let realized = realize_default(default, pins);
            pins.push((assoc_name.clone(), realized));
        } else {
            missing.push(assoc_name.clone());
        }
    }
    if !missing.is_empty() {
        for name in &missing {
            pins.push((name.clone(), error_ty()));
        }
        errors.push(
            crate::diagnostics::TirTypeError::MissingAssociatedTypeBindings {
                interface: interface.clone(),
                missing,
            },
        );
    }
    pins.sort_by(|(a, _), (b, _)| a.cmp(b));
}

fn interface_has_associated_types(db: &dyn baml_compiler2_hir::Db, qtn: &DeclName) -> bool {
    if let Some(Definition::Interface(iface_loc)) = crate::facts::definition_of(db, qtn) {
        return !baml_compiler2_hir::item_data::interface_data(db, iface_loc)
            .associated_types
            .is_empty();
    }
    matches!(
        crate::package_interface::mounted_type_row(db, qtn),
        Some(crate::package_interface::ExportedType::Interface {
            associated_types,
            ..
        }) if !associated_types.is_empty()
    )
}

fn alias_has_generic_bounds(db: &dyn baml_compiler2_hir::Db, qtn: &DeclName) -> bool {
    if let Some(Definition::TypeAlias(alias)) = crate::facts::definition_of(db, qtn) {
        return baml_compiler2_hir::item_data::type_alias_data(db, alias)
            .generic_params
            .iter()
            .any(|param| !param.bounds.is_empty());
    }
    matches!(
        crate::package_interface::mounted_type_row(db, qtn),
        Some(crate::package_interface::ExportedType::TypeAlias {
            generic_param_bounds,
            ..
        }) if generic_param_bounds.iter().any(|bounds| !bounds.is_empty())
    )
}

fn alias_head_may_be_interface(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    let mut cur = head.clone();
    let mut seen: Vec<DeclName> = Vec::new();
    for _ in 0..64 {
        if is_active_alias_lowering(&cur) || seen.contains(&cur) {
            return false;
        }
        seen.push(cur.clone());
        if let Some(Definition::TypeAlias(alias)) = crate::facts::definition_of(db, &cur) {
            let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
            let Some(value) = data.value else {
                return false;
            };
            let TypeRefKind::Path { path, .. } = &data.type_refs[value].kind else {
                return false;
            };
            let ctx = lower_ctx_for_file(db, alias.file(db));
            let path_head = ctx.type_path_head(path.origin(), path);
            if !matches!(path_head, PathHead::Lang(_))
                && path.len() == 1
                && data
                    .generic_params
                    .iter()
                    .any(|param| param.name == path[0])
            {
                return true;
            }
            match ctx.resolve_type(path_head, path) {
                Some(ResolvedTypeDefinition::Source(Definition::Interface(_))) => return true,
                Some(ResolvedTypeDefinition::Source(Definition::TypeAlias(next))) => {
                    let next_data = baml_compiler2_hir::item_data::type_alias_data(db, next);
                    cur = qualify_def(db, Definition::TypeAlias(next), &next_data.name);
                }
                Some(ResolvedTypeDefinition::Exported(exported)) => match *exported {
                    crate::package_interface::ExportedType::Interface { .. } => return true,
                    crate::package_interface::ExportedType::TypeAlias { qtn, .. } => cur = qtn,
                    _ => return false,
                },
                _ => return false,
            }
        } else if let Some(crate::package_interface::ExportedType::TypeAlias { resolved, .. }) =
            crate::package_interface::mounted_type_row(db, &cur)
        {
            match resolved {
                baml_type::Ty::Interface(..) | baml_type::Ty::TypeVar(_) => return true,
                baml_type::Ty::TypeAlias(next) | baml_type::Ty::GenericTypeAlias(next, _) => {
                    cur = next.clone();
                }
                _ => return false,
            }
        } else {
            return false;
        }
    }
    false
}

type UnfoldedInterfaceHead = (DeclName, Vec<LoweringTy>, Vec<(Name, LoweringTy)>);

fn unfold_alias_to_interface(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
    args: &[LoweringTy],
) -> Option<UnfoldedInterfaceHead> {
    if !alias_head_may_be_interface(db, qtn) {
        return None;
    }
    let mut cur_qtn = qtn.clone();
    let mut cur_args: Vec<LoweringTy> = args.to_vec();
    let mut seen: Vec<(DeclName, Vec<LoweringTy>)> = Vec::new();
    for _ in 0..64 {
        if is_active_alias_lowering(&cur_qtn)
            || seen.iter().any(|(q, a)| q == &cur_qtn && a == &cur_args)
        {
            return None;
        }
        seen.push((cur_qtn.clone(), cur_args.clone()));
        let (params, body) = crate::facts::uncached_generic_alias_template(db, &cur_qtn)?;
        let from_type_var = matches!(body, baml_type::Ty::TypeVar(_));
        let expanded = substitute_plain_ty_with_lowering(&body, &params, &cur_args);
        let (next_qtn, next_args) = match expanded {
            LoweringTy::Interface(iface_qtn, iface_args, iface_pins) => {
                return Some((iface_qtn, iface_args.into_vec(), iface_pins.into_vec()));
            }
            LoweringTy::TypeAlias(next) => (next, Vec::new()),
            LoweringTy::GenericTypeAlias(next, next_args) => (next, next_args.into_vec()),
            _ => return None,
        };
        if from_type_var && !alias_head_may_be_interface(db, &next_qtn) {
            return None;
        }
        cur_qtn = next_qtn;
        cur_args = next_args;
    }
    None
}

fn substitute_plain_ty_with_lowering(
    ty: &baml_type::Ty,
    params: &[ParamTy],
    args: &[LoweringTy],
) -> LoweringTy {
    fn walk(ty: &baml_type::Ty, params: &[ParamTy], args: &[LoweringTy]) -> LoweringTy {
        let map_all = |tys: &[baml_type::Ty]| -> Box<[LoweringTy]> {
            tys.iter().map(|t| walk(t, params, args)).collect()
        };
        let map_pins = |pins: &[(Name, baml_type::Ty)]| -> Box<[(Name, LoweringTy)]> {
            pins.iter()
                .map(|(n, t)| (n.clone(), walk(t, params, args)))
                .collect()
        };
        match ty {
            baml_type::Ty::TypeVar(param) => params
                .iter()
                .position(|p| p == param)
                .and_then(|idx| args.get(idx))
                .cloned()
                .unwrap_or_else(|| LoweringTy::TypeVar(param.clone())),
            baml_type::Ty::Class(qtn, inner) => LoweringTy::Class(qtn.clone(), map_all(inner)),
            baml_type::Ty::GenericTypeAlias(qtn, inner) => {
                LoweringTy::GenericTypeAlias(qtn.clone(), map_all(inner))
            }
            baml_type::Ty::Interface(qtn, inner, pins) => {
                LoweringTy::Interface(qtn.clone(), map_all(inner), map_pins(pins))
            }
            baml_type::Ty::List(inner) => LoweringTy::List(Box::new(walk(inner, params, args))),
            baml_type::Ty::Map { key, value } => LoweringTy::Map {
                key: Box::new(walk(key, params, args)),
                value: Box::new(walk(value, params, args)),
            },
            baml_type::Ty::Union(members) => LoweringTy::Union(map_all(members)),
            baml_type::Ty::Tuple(elements) => LoweringTy::Tuple(map_all(elements)),
            baml_type::Ty::Function {
                params: fparams,
                ret,
                throws,
            } => LoweringTy::Function {
                params: fparams
                    .iter()
                    .map(|p| baml_type::LoweringFunctionParamTy {
                        name: p.name.clone(),
                        ty: walk(&p.ty, params, args),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(walk(ret, params, args)),
                throws: Box::new(walk(throws, params, args)),
            },
            baml_type::Ty::Future(v, e) => LoweringTy::Future(
                Box::new(walk(v, params, args)),
                Box::new(walk(e, params, args)),
            ),
            baml_type::Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => LoweringTy::AssociatedTypeProjection {
                base: Box::new(walk(base, params, args)),
                interface: Box::new(LoweringInterface::new(
                    interface.name.clone(),
                    map_all(&interface.generics),
                    map_pins(&interface.associated_types),
                )),
                member: member.clone(),
            },
            other => other.as_lowering_ty().clone(),
        }
    }
    if params.is_empty() {
        return ty.as_lowering_ty().clone();
    }
    walk(ty, params, args)
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssocTypeLowering(pub Option<baml_type::Ty>);

#[salsa::tracked(returns(ref))]
#[allow(clippy::needless_pass_by_value)]
pub fn interface_assoc_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
    member: Name,
) -> AssocTypeLowering {
    AssocTypeLowering(lower_assoc_type_ref(
        db,
        interface,
        &member,
        TypePosition::Existential,
        |assoc| assoc.default,
    ))
}

#[salsa::tracked(returns(ref))]
#[allow(clippy::needless_pass_by_value)]
pub fn interface_assoc_bound<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
    member: Name,
) -> AssocTypeLowering {
    AssocTypeLowering(lower_assoc_type_ref(
        db,
        interface,
        &member,
        TypePosition::ConstraintHead,
        |assoc| assoc.bound,
    ))
}

fn lower_assoc_type_ref<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
    member: &Name,
    position: TypePosition,
    select: impl Fn(&baml_compiler2_hir::item_data::AssociatedTypeData) -> Option<TypeRefId>,
) -> Option<baml_type::Ty> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let assoc = data
        .associated_types
        .iter()
        .find(|assoc| assoc.name == *member)?;
    let type_ref = select(assoc)?;
    let ctx = lower_ctx_for_file(db, interface.file(db))
        .with_frame(interface_frame(db, interface))
        .with_bounds(interface_scope_bounds(db, interface));
    Some(reject_holes(&ctx.lower_type_ref_at(
        &data.type_refs,
        type_ref,
        position,
    )))
}

fn throws_clause_parts(ty: &LoweringTy) -> (baml_type::Ty, bool) {
    let members: Vec<&LoweringTy> = match ty {
        LoweringTy::Union(members) => members.iter().collect(),
        _ => vec![ty],
    };
    let mut named = Vec::new();
    let mut open = false;
    for member in members {
        if matches!(member, LoweringTy::Infer) {
            open = true;
        } else {
            named.push(reject_holes(member));
        }
    }
    let named = match named.len() {
        0 => baml_type::Ty::Never,
        1 => named.pop().expect("checked len"),
        _ => baml_type::Ty::Union(named.into()),
    };
    (named, open)
}

#[cfg(test)]
pub(crate) fn test_find_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    fn_name: &str,
) -> FunctionLoc<'db> {
    baml_compiler2_hir::package::package_items(db, root)
        .namespaces
        .values()
        .flat_map(|ns| ns.values.iter())
        .find_map(|(name, def)| match def {
            Definition::Function(f) if name.as_str() == fn_name => Some(*f),
            _ => None,
        })
        .unwrap_or_else(|| panic!("function `{fn_name}` not found"))
}

#[cfg(test)]
mod compiler_alias_tests {
    use super::*;
    use crate::test_heads;

    #[test]
    fn compiler_aliases_do_not_create_nominal_media_classes() {
        let lang = test_heads::lang();
        for primitive in baml_type::PrimitiveType::ALL {
            let alias = compiler_aliases::by_target(AliasTarget::Primitive(primitive));
            let name = alias.definition.unwrap().decl_name(lang).unwrap();
            let expected = baml_type::Ty::from_primitive(primitive);
            assert_eq!(
                class_ty(lang, name.clone(), vec![]),
                Ty::from_plain(&expected)
            );
            assert_eq!(
                class_lowering_ty(lang, name, vec![]),
                LoweringTy::from(&expected)
            );
        }
    }

    #[test]
    fn compiler_aliases_preserve_user_defined_names() {
        let lang = test_heads::lang();
        for path in [
            "user.String",
            "user.Image",
            "user.Array",
            "baml.other.Image",
        ] {
            let wire = baml_type::TypeName::from_dotted_path(path);
            let name = test_heads::new(
                wire.package().clone(),
                wire.namespace().clone(),
                wire.name().clone(),
            );
            assert!(
                matches!(class_ty(lang, name.clone(), vec![]).kind(), InferTy::Class(actual, _) if actual == &name)
            );
            assert!(
                matches!(class_lowering_ty(lang, name.clone(), vec![]), LoweringTy::Class(actual, _) if actual == name)
            );
        }
    }

    #[test]
    fn compiler_aliases_stay_nominal_without_the_language_root() {
        let name = compiler_aliases::by_target(AliasTarget::Media(baml_type::MediaKind::Image))
            .definition
            .unwrap()
            .decl_name(test_heads::lang())
            .unwrap();
        assert!(matches!(
            class_ty(LangRoots::default(), name.clone(), vec![]).kind(),
            InferTy::Class(actual, _) if actual == &name
        ));
    }

    #[test]
    fn class_types_are_minted_only_through_class_ty() {
        const ALLOWED: &[(&str, usize)] = &[("infer.rs", 1), ("lower.rs", 1)];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut pending = vec![src.clone()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("test_heads.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
                let count = ["intern(InferTy::Class(", "=>InferTy::Class("]
                    .iter()
                    .map(|spelling| code.matches(spelling).count())
                    .sum::<usize>();
                if count > 0 {
                    let file = path.strip_prefix(&src).unwrap().display().to_string();
                    found.push((file, count));
                }
            }
        }
        found.sort();
        let allowed: Vec<(String, usize)> = ALLOWED
            .iter()
            .map(|(file, count)| ((*file).to_string(), *count))
            .collect();
        assert_eq!(
            found, allowed,
            "a class type is minted outside `class_ty`; build it with `class_ty` so the \
             compiler alias table decides whether it is a builtin"
        );
    }

    #[test]
    fn unfold_alias_to_interface_visits_nested_same_alias_with_different_args() {
        let source = "\
interface Marker {}
type Id<T> = T
type ApplyTwice<T> = Id<Id<T>>
function f<X extends ApplyTwice<Marker>>(x: X) -> X { x }
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let func = test_find_function(&db, root, "f");
        let diags = signature_lowering_diagnostics(&db, func);
        assert!(diags.is_empty(), "expected clean unfolding, got {diags:?}");
        let bounds = function_generic_bounds(&db, func);
        let x_bounds: Vec<&baml_type::Interface> = bounds.values().flatten().collect();
        assert_eq!(x_bounds.len(), 1);
        assert_eq!(x_bounds[0].name.name().as_str(), "Marker");
    }

    #[test]
    fn package_decl_cycles_rejects_identity_alias_cycle() {
        let (db, root) = crate::test_heads::make_test_db("type Id<T> = T\ntype Bad = Id<Bad>\n");
        let cycles = package_decl_cycles(&db, root);
        assert!(
            cycles
                .invalid_aliases
                .iter()
                .any(|n| n.name().as_str() == "Bad"),
            "expected `Bad = Id<Bad>` to be flagged as cyclic, got {cycles:?}"
        );
    }

    #[test]
    fn signature_associated_type_pins_check_member_bounds() {
        let source = "\
interface Marker {}
interface Iter { type Item extends Marker }
type P<T> = Iter<Item = T>
class Good {}
implement Marker for Good {}
function direct_bad(x: Iter<Item = int>) -> int { 1 }
function alias_bad(x: P<int>) -> int { 1 }
function alias_ok(x: P<Good>) -> int { 1 }
function generic_ok<T>(x: P<T>) -> int { 1 }
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let has_pin_bound_err = |fn_name: &str| {
            let func = test_find_function(&db, root, fn_name);
            let diags = signature_lowering_diagnostics(&db, func);
            (
                diags.iter().any(|(_, e)| {
                    matches!(
                        e,
                        crate::diagnostics::TirTypeError::AssociatedTypeBindingViolatesBound { .. }
                    )
                }),
                diags,
            )
        };

        let (found, diags) = has_pin_bound_err("direct_bad");
        assert!(
            found,
            "direct_bad: expected AssociatedTypeBindingViolatesBound, got {diags:?}"
        );
        let (found, diags) = has_pin_bound_err("alias_bad");
        assert!(
            found,
            "alias_bad: expected AssociatedTypeBindingViolatesBound, got {diags:?}"
        );
        let (_, ok_diags) = has_pin_bound_err("alias_ok");
        assert!(
            ok_diags.is_empty(),
            "alias_ok: expected no errors, got {ok_diags:?}"
        );
        let (_, gen_diags) = has_pin_bound_err("generic_ok");
        assert!(
            gen_diags.is_empty(),
            "generic_ok: expected no errors, got {gen_diags:?}"
        );
    }

    #[test]
    fn package_decl_cycles_resolves_mounted_alias_templates() {
        use salsa::Setter as _;

        #[salsa::db]
        #[derive(Clone)]
        struct MountedTestDb {
            storage: salsa::Storage<Self>,
            roots: Option<baml_base::SourceRootTable>,
        }
        #[salsa::db]
        impl salsa::Database for MountedTestDb {}
        #[salsa::db]
        impl baml_compiler2_hir::Db for MountedTestDb {
            fn source_roots(&self) -> baml_base::SourceRootTable {
                self.roots.expect("roots set")
            }
        }

        let app_bytes = {
            let mut export_db = MountedTestDb {
                storage: salsa::Storage::default(),
                roots: None,
            };
            let app_root = baml_base::SourceRoot::new(
                &export_db,
                baml_base::SourceRootKind::Workspace,
                Some(Name::new("app")),
                Vec::new(),
                None,
                Vec::new(),
            );
            let app_file = baml_base::SourceFile::new(
                &export_db,
                "type Id<T> = T\ntype Wrap<T> = T[]\n".to_string(),
                baml_base::SourcePath::new("lib.baml").unwrap(),
                baml_base::FileId::new(0),
                app_root,
            );
            app_root.set_files(&mut export_db).to(vec![app_file]);
            export_db.roots = Some(baml_base::SourceRootTable::new(&export_db, vec![app_root]));
            crate::package_interface::export_interface(&export_db, app_root)
                .encode_artifact()
                .expect("encode app interface")
        };

        let mut db = MountedTestDb {
            storage: salsa::Storage::default(),
            roots: None,
        };
        let mounted_app = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Dependency,
            Some(Name::new("app")),
            Vec::new(),
            Some(app_bytes),
            Vec::new(),
        );
        let user_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("app"),
                root: mounted_app,
            }],
        );
        let user_file = baml_base::SourceFile::new(
            &db,
            "\
type Bad = app.Id<Bad>
class Node { next app.Id<Node> }
type Ok = app.Wrap<Ok>
"
            .to_string(),
            baml_base::SourcePath::new("main.baml").unwrap(),
            baml_base::FileId::new(1),
            user_root,
        );
        user_root.set_files(&mut db).to(vec![user_file]);
        db.roots = Some(baml_base::SourceRootTable::new(
            &db,
            vec![mounted_app, user_root],
        ));

        let cycles = package_decl_cycles(&db, user_root);
        assert!(
            cycles
                .invalid_aliases
                .iter()
                .any(|n| n.name().as_str() == "Bad"),
            "expected `Bad = app.Id<Bad>` to be flagged as cyclic, got {cycles:?}"
        );
        assert!(
            !cycles
                .invalid_aliases
                .iter()
                .any(|n| n.name().as_str() == "Ok"),
            "expected `Ok = app.Wrap<Ok>` to remain valid, got {cycles:?}"
        );
        assert!(
            cycles
                .class_cycles
                .iter()
                .any(|members| members.iter().any(|n| n.name().as_str() == "Node")),
            "expected `class Node {{ next app.Id<Node> }}` to be flagged as cyclic, got {cycles:?}"
        );
    }
}

use std::collections::{HashMap, HashSet};

use baml_base::Name;
use baml_compiler2_hir::loc::DeclRef;
use baml_compiler2_hir_ty::{
    callable::{
        SelfDispatch, callable_display_name, callable_generic_frame, callable_owner_type,
        callable_self_dispatch, callable_takes_self, lang_class_method, lang_function,
    },
    extern_loc::{
        ClassRef, EnumRef, ExternFunctionLoc, FunctionRef, InterfaceRef, extern_function_row,
        extern_interface_method,
    },
    layout,
    package_interface::ExportedFunction,
    render::Viewpoint,
};
use baml_type::{
    DeclName, ParamTy, PrimitiveType, ResolvedAliases, RuntimeGenericLayout, TypeName,
};

use crate::{
    BcuLookup, CellId, FuncId, InlineCallee, ModuleInterner,
    builder::MirBuilder,
    inference_provider::{MethodCallee, Receiver},
    ir::{
        AggregateKind, BasicBlock, BinOp, BlockId, Constant, IndexKind, IntrinsicOp, Landing,
        Local, LocalDecl, LogLevel, MirFunction, MirFunctionBody, MirFunctionKind,
        MirInternalError, Operand, OperandKind, Place, Rvalue, Statement, StatementKind, SwitchKey,
        SyntheticKind, Terminator, TypeTest,
    },
    optimize::{self, contract},
};

type RuntimeTy = baml_type::RuntimeTy<DeclName>;
type TyTemplate = baml_type::TyTemplate<DeclName>;
type TyTemplateInterface = baml_type::TyTemplateInterface<DeclName>;
type RealizedTy = baml_type::RealizedTy<DeclName>;

type Lowered<T> = Result<T, MirInternalError>;

enum SwitchKind {
    Integer,
    EnumDiscriminant(DeclName),
    TypeTag,
}

#[derive(Clone, Copy)]
enum SwitchOtherwise {
    Match { is_exhaustive: bool },
    Catch {
        error_local: Local,
        context_local: Local,
        wildcard_skips_panics: bool,
        bindings: CatchBindings,
    },
}

#[derive(Clone, Copy)]
struct CatchBindings {
    error: Option<AstPatId>,
    stack_trace: Option<AstPatId>,
}

struct LoopContext {
    break_target: BlockId,
    continue_target: BlockId,
    defer_depth: usize,
}

#[derive(Clone, Copy)]
struct ArmedDefer {
    body: AstExprId,
    unwind: Option<BlockId>,
}

use baml_type::{FunctionParamTy as Tir2FunctionParamTy, Ty as Tir2Ty, normalize::TypeContext};

#[salsa::tracked(returns(ref))]
pub fn resolved_aliases_for_package(
    db: &dyn crate::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageAliases {
    PackageAliases(ResolvedAliases::from_aliases_with_generics(
        baml_compiler2_hir_ty::interfaces::package_resolved_aliases(db, pkg_id).clone(),
        baml_compiler2_hir_ty::interfaces::package_resolved_generic_aliases(db, pkg_id).clone(),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageAliases(pub ResolvedAliases);

impl std::ops::Deref for PackageAliases {
    type Target = ResolvedAliases;

    fn deref(&self) -> &ResolvedAliases {
        &self.0
    }
}

fn lower_ty_with_bindings<'db>(
    db: &'db dyn crate::Db,
    expr: &baml_compiler2_ast::TypeExpr,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
    bindings: &FxHashMap<ParamTy, Tir2Ty>,
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> Tir2Ty {
    let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
    let id = builder.lower(expr);
    let (store, _spans) = builder.finish();
    lower_ref_with_bindings(db, &store, id, pkg_items, namespace_path, bindings, bounds)
}

fn lower_ref_with_bindings<'db>(
    db: &'db dyn crate::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
    bindings: &FxHashMap<ParamTy, Tir2Ty>,
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> Tir2Ty {
    let generic_params: Vec<ParamTy> = bindings.keys().cloned().collect();
    let ctx =
        baml_compiler2_hir_ty::lower::lower_ctx_for_package(db, pkg_items, namespace_path.to_vec())
            .with_frame(generic_params)
            .with_bounds(bounds.clone());
    let lowered = baml_compiler2_hir_ty::lower::reject_holes(&ctx.lower_type_ref(store, id));
    baml_type_runtime::substitute_ty(&lowered, bindings)
}

#[allow(clippy::too_many_arguments)]
fn lower_ref_in_scope<'db>(
    db: &'db dyn crate::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
    generic_params: &[ParamTy],
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    self_ty: Option<Tir2Ty>,
) -> Tir2Ty {
    lower_ref_in_scope_at(
        db,
        store,
        id,
        pkg_items,
        namespace_path,
        generic_params,
        bounds,
        self_ty,
        baml_compiler2_hir_ty::lower::TypePosition::Existential,
    )
}

#[allow(clippy::too_many_arguments)]
fn lower_ref_in_scope_at<'db>(
    db: &'db dyn crate::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
    generic_params: &[ParamTy],
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    self_ty: Option<Tir2Ty>,
    position: baml_compiler2_hir_ty::lower::TypePosition,
) -> Tir2Ty {
    let ctx =
        baml_compiler2_hir_ty::lower::lower_ctx_for_package(db, pkg_items, namespace_path.to_vec())
            .with_frame(generic_params.to_vec())
            .with_bounds(bounds.clone())
            .with_self_ty(self_ty);
    baml_compiler2_hir_ty::lower::reject_holes(&ctx.lower_type_ref_at(store, id, position))
}

#[allow(clippy::too_many_arguments)]
fn lower_expr_in_scope<'db>(
    db: &'db dyn crate::Db,
    expr: &baml_compiler2_ast::TypeExpr,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
    generic_params: &[ParamTy],
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    self_ty: Option<Tir2Ty>,
) -> Tir2Ty {
    let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
    let id = builder.lower(expr);
    let (store, _spans) = builder.finish();
    lower_ref_in_scope(
        db,
        &store,
        id,
        pkg_items,
        namespace_path,
        generic_params,
        bounds,
        self_ty,
    )
}

fn widen_literal_bases(ty: &Tir2Ty) -> Tir2Ty {
    match ty {
        Tir2Ty::Literal(lit, _) => {
            Tir2Ty::from_primitive(baml_type::PrimitiveType::from_literal(lit))
        }
        Tir2Ty::Union(members) => Tir2Ty::Union(members.iter().map(widen_literal_bases).collect()),
        Tir2Ty::List(inner) => Tir2Ty::List(Box::new(widen_literal_bases(inner))),
        _ => ty.clone(),
    }
}

pub(crate) fn type_test_of(
    interner: &mut ModuleInterner<'_>,
    template: TyTemplate,
) -> Option<TypeTest> {
    let db = interner.db();
    Some(match template {
        TyTemplate::Class(head, args) => {
            let class = layout::class_ref_of(db, &head)?;
            let class_id = interner.intern_class(class);
            let bcu_args = args
                .iter()
                .map(|arg| interner.intern_template(arg))
                .collect();
            TypeTest::Class {
                class: class_id,
                args: bcu_args,
            }
        }
        TyTemplate::Enum(head) => {
            let enm = layout::enum_ref_of(db, &head)?;
            TypeTest::Enum(interner.intern_enum(enm))
        }
        template => TypeTest::Template(interner.intern_template(&template)),
    })
}

pub(crate) fn arm_test_template(
    ty: &Tir2Ty,
    runtime: &RuntimeLowering<'_>,
    generic_params: &[ParamTy],
) -> Option<TyTemplate> {
    if baml_type_runtime::contains_typevar(ty) {
        tir2_to_pattern_template(ty, runtime, generic_params)
    } else {
        ty_to_pattern_template_from_resolved_ty(&runtime.convert(ty))
    }
}

pub(crate) fn resolved_function_value<'db>(
    interner: &mut ModuleInterner<'db>,
    func: FunctionRef<'db>,
    templates: Vec<crate::TyTemplate>,
) -> Rvalue {
    let func_id = interner.intern_func(func);
    if templates.is_empty() {
        return Rvalue::Use(Operand::Constant(Constant::Function(func_id)));
    }
    if templates.iter().all(crate::TyTemplate::is_fully_concrete) {
        let type_args = templates
            .iter()
            .map(|template| {
                crate::RealizedTy::try_from(template)
                    .unwrap_or_else(|error| unreachable!("checked fully concrete: {error}"))
            })
            .collect();
        Rvalue::Use(Operand::Constant(Constant::GenericFunction {
            func: func_id,
            type_args,
        }))
    } else {
        Rvalue::MakeGenericFunction {
            func: func_id,
            type_arg_templates: templates,
        }
    }
}

pub(crate) fn bound_method<'db>(
    interner: &mut ModuleInterner<'db>,
    func: FunctionRef<'db>,
    receiver: Operand,
    receiver_ty: Option<&RuntimeTy>,
    mut to_template: impl FnMut(&mut ModuleInterner<'db>, &Tir2Ty) -> crate::TyTemplate,
    templates: Vec<crate::TyTemplate>,
) -> Rvalue {
    let carried = receiver_ty.map(|ty| match ty {
        RuntimeTy::Class(_, args) => args.to_vec(),
        RuntimeTy::List(element) => vec![(**element).clone()],
        RuntimeTy::Map { key, value } => vec![(**key).clone(), (**value).clone()],
        RuntimeTy::Future(value, error) => vec![(**value).clone(), (**error).clone()],
        _ => Vec::new(),
    });
    let carried = carried.map(|carried: Vec<RuntimeTy>| {
        carried
            .into_iter()
            .map(|ty| to_template(interner, &Tir2Ty::from(ty)))
            .collect::<Vec<_>>()
    });
    let frame = if carried.as_ref() == Some(&templates) {
        crate::BoundFrame::Receiver
    } else {
        crate::BoundFrame::Explicit(templates)
    };
    let func_id = interner.intern_func(func);
    Rvalue::MakeBoundMethod {
        func: func_id,
        receiver,
        frame,
    }
}

fn has_closed_implementations(ty: &Tir2Ty) -> bool {
    match ty {
        Tir2Ty::List(inner) => has_closed_implementations(inner),
        Tir2Ty::Map { key, value } => {
            has_closed_implementations(key) && has_closed_implementations(value)
        }
        Tir2Ty::Int
        | Tir2Ty::Bigint
        | Tir2Ty::Float
        | Tir2Ty::Bool
        | Tir2Ty::String
        | Tir2Ty::Null
        | Tir2Ty::Uint8Array
        | Tir2Ty::Type
        | Tir2Ty::Literal(..) => true,
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrimitiveRendering {
    Itself,
    Formatted,
}

fn primitive_rendering(ty: &Tir2Ty) -> Option<PrimitiveRendering> {
    use baml_base::Literal;
    match ty {
        Tir2Ty::String | Tir2Ty::Literal(Literal::String(_), _) => Some(PrimitiveRendering::Itself),
        Tir2Ty::Int
        | Tir2Ty::Float
        | Tir2Ty::Bool
        | Tir2Ty::Null
        | Tir2Ty::Literal(Literal::Int(_) | Literal::Float(_) | Literal::Bool(_), _) => {
            Some(PrimitiveRendering::Formatted)
        }
        Tir2Ty::Union(members) => {
            let (first, rest) = members.split_first()?;
            let rendering = primitive_rendering(first)?;
            rest.iter()
                .all(|member| primitive_rendering(member) == Some(rendering))
                .then_some(rendering)
        }
        _ => None,
    }
}

fn resolve_ref_to_interface_loc<'db>(
    db: &'db dyn crate::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
) -> Option<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    let lowered = lower_ref_in_scope_at(
        db,
        store,
        target,
        pkg_items,
        namespace_path,
        &[],
        &FxHashMap::default(),
        None,
        baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
    );
    let Tir2Ty::Interface(qtn, ..) = lowered else {
        return None;
    };
    match baml_compiler2_hir_ty::facts::Facts::judging(db, FxHashMap::default()).definition_of(&qtn)
    {
        Some(baml_compiler2_hir::contributions::Definition::Interface(loc)) => Some(loc),
        _ => None,
    }
}

fn qualify_def(
    db: &dyn crate::Db,
    def: baml_compiler2_hir::contributions::Definition<'_>,
    name: &Name,
) -> DeclName {
    baml_compiler2_hir_ty::lower::qualify_def(db, def, name)
}

fn plain_interface_ty(bound: &baml_type::Interface) -> Tir2Ty {
    bound.to_ty()
}

fn tir_contains_projection(ty: &Tir2Ty, resolved: &RuntimeLowering<'_>) -> bool {
    match ty {
        Tir2Ty::AssociatedTypeProjection { .. } => true,
        Tir2Ty::GenericTypeAlias(qtn, type_args) => {
            if let Some(expanded) = resolved.aliases.expand_generic_alias(qtn, type_args) {
                tir_contains_projection(&expanded, resolved)
            } else {
                type_args
                    .iter()
                    .any(|t| tir_contains_projection(t, resolved))
            }
        }
        Tir2Ty::List(inner) => tir_contains_projection(inner, resolved),
        Tir2Ty::Map {
            key: k, value: v, ..
        } => tir_contains_projection(k, resolved) || tir_contains_projection(v, resolved),
        Tir2Ty::Union(members) | Tir2Ty::Tuple(members) => {
            members.iter().any(|t| tir_contains_projection(t, resolved))
        }
        Tir2Ty::Class(_, type_args) => type_args
            .iter()
            .any(|t| tir_contains_projection(t, resolved)),
        Tir2Ty::Interface(_, type_args, associated_bindings) => {
            type_args
                .iter()
                .any(|t| tir_contains_projection(t, resolved))
                || associated_bindings
                    .iter()
                    .any(|(_, ty)| tir_contains_projection(ty, resolved))
        }
        Tir2Ty::Future(value, error) => {
            tir_contains_projection(value, resolved) || tir_contains_projection(error, resolved)
        }
        Tir2Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .any(|param| tir_contains_projection(&param.ty, resolved))
                || tir_contains_projection(ret, resolved)
                || tir_contains_projection(throws, resolved)
        }
        _ => false,
    }
}

fn tir_contains_symbolic(ty: &Tir2Ty, resolved: &RuntimeLowering<'_>) -> bool {
    baml_type_runtime::contains_typevar(ty) || tir_contains_projection(ty, resolved)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TemplateMode {
    Value,
    Pattern,
}

fn lower_tir_template(
    ty: &Tir2Ty,
    resolved: &RuntimeLowering<'_>,
    generic_layout: &RuntimeGenericLayout,
    mode: TemplateMode,
) -> Option<TyTemplate> {
    match ty {
        Tir2Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } => {
            Some(TyTemplate::AssociatedTypeProjection {
                base: Box::new(lower_tir_template(base, resolved, generic_layout, mode)?),
                interface: Box::new(TyTemplateInterface {
                    name: interface.name.clone(),
                    generics: interface
                        .generics
                        .iter()
                        .map(|ty| lower_tir_template(ty, resolved, generic_layout, mode))
                        .collect::<Option<Vec<_>>>()?
                        .into(),
                    associated_types: interface
                        .associated_types
                        .iter()
                        .map(|(name, ty)| {
                            Some((
                                name.clone(),
                                lower_tir_template(ty, resolved, generic_layout, mode)?,
                            ))
                        })
                        .collect::<Option<Vec<_>>>()?
                        .into(),
                }),
                member: member.clone(),
            })
        }
        Tir2Ty::TypeVar(param) => {
            if let Some(index) = generic_layout.slot(param) {
                Some(TyTemplate::TypeArgRef(index))
            } else if mode == TemplateMode::Value {
                unreachable!("type variable not found in type args: {param}")
            } else {
                None
            }
        }
        Tir2Ty::List(inner) => Some(TyTemplate::list(lower_tir_template(
            inner,
            resolved,
            generic_layout,
            mode,
        )?)),
        Tir2Ty::Map {
            key: k, value: v, ..
        } => Some(TyTemplate::map(
            lower_tir_template(k, resolved, generic_layout, mode)?,
            lower_tir_template(v, resolved, generic_layout, mode)?,
        )),
        Tir2Ty::Union(parts) => Some(TyTemplate::union(
            parts
                .iter()
                .map(|ty| lower_tir_template(ty, resolved, generic_layout, mode))
                .collect::<Option<Vec<_>>>()?,
        )),
        Tir2Ty::Tuple(parts) => Some(TyTemplate::Tuple(
            parts
                .iter()
                .map(|ty| lower_tir_template(ty, resolved, generic_layout, mode))
                .collect::<Option<Vec<_>>>()?
                .into(),
        )),
        Tir2Ty::GenericTypeAlias(qtn, args) => {
            if let Some(expanded) = resolved.aliases.expand_generic_alias(qtn, args) {
                lower_tir_template(&expanded, resolved, generic_layout, mode)
            } else {
                Some(realized_leaf_template(&resolved.convert(ty)))
            }
        }
        Tir2Ty::Class(qtn, type_args) => {
            if mode == TemplateMode::Pattern
                || type_args.iter().any(|t| tir_contains_symbolic(t, resolved))
            {
                Some(TyTemplate::class(
                    qtn.clone(),
                    type_args
                        .iter()
                        .map(|ty| lower_tir_template(ty, resolved, generic_layout, mode))
                        .collect::<Option<Vec<_>>>()?
                        .into(),
                ))
            } else {
                let resolved_args: Vec<RuntimeTy> =
                    type_args.iter().map(|ty| resolved.convert(ty)).collect();
                Some(realized_leaf_template(&RuntimeTy::Class(
                    qtn.clone(),
                    resolved_args.into(),
                )))
            }
        }
        Tir2Ty::Interface(qtn, type_args, associated_bindings) => {
            if mode == TemplateMode::Pattern
                || type_args.iter().any(|t| tir_contains_symbolic(t, resolved))
                || associated_bindings
                    .iter()
                    .any(|(_, ty)| tir_contains_symbolic(ty, resolved))
            {
                Some(TyTemplate::interface(
                    qtn.clone(),
                    type_args
                        .iter()
                        .map(|ty| lower_tir_template(ty, resolved, generic_layout, mode))
                        .collect::<Option<Vec<_>>>()?
                        .into(),
                    associated_bindings
                        .iter()
                        .map(|(name, ty)| {
                            Some((
                                name.clone(),
                                lower_tir_template(ty, resolved, generic_layout, mode)?,
                            ))
                        })
                        .collect::<Option<Vec<_>>>()?
                        .into(),
                ))
            } else {
                let resolved_args: Vec<RuntimeTy> =
                    type_args.iter().map(|ty| resolved.convert(ty)).collect();
                let resolved_bindings = associated_bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), resolved.convert(ty)))
                    .collect();
                Some(realized_leaf_template(&RuntimeTy::Interface(
                    qtn.clone(),
                    resolved_args.into(),
                    resolved_bindings,
                )))
            }
        }
        Tir2Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            let mode = TemplateMode::Value;
            Some(TyTemplate::Function {
                params: params
                    .iter()
                    .map(|param| {
                        Some(baml_type::TyTemplateFunctionParamTy {
                            name: param.name.clone(),
                            ty: lower_tir_template(&param.ty, resolved, generic_layout, mode)?,
                            mode: param.mode,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?
                    .into(),
                ret: Box::new(lower_tir_template(ret, resolved, generic_layout, mode)?),
                throws: Box::new(lower_tir_template(throws, resolved, generic_layout, mode)?),
            })
        }
        Tir2Ty::Future(value, error) => Some(TyTemplate::Future(
            Box::new(lower_tir_template(
                value,
                resolved,
                generic_layout,
                TemplateMode::Value,
            )?),
            Box::new(lower_tir_template(
                error,
                resolved,
                generic_layout,
                TemplateMode::Value,
            )?),
        )),
        other => Some(realized_leaf_template(&resolved.convert(other))),
    }
}

#[derive(Clone, Copy)]
pub struct RuntimeLowering<'a> {
    pub aliases: &'a ResolvedAliases,
    pub db: &'a dyn crate::Db,
}

impl<'a> RuntimeLowering<'a> {
    pub fn of(db: &'a dyn crate::Db, root: baml_base::SourceRoot) -> Self {
        Self {
            aliases: &resolved_aliases_for_package(db, root).0,
            db,
        }
    }

    pub fn convert(&self, ty: &Tir2Ty) -> RuntimeTy {
        self.aliases.convert(ty)
    }

    pub fn wire(&self, decl: &DeclName) -> TypeName {
        Viewpoint::canonical(self.db).wire_head(decl)
    }
}

fn is_slotless_effect_param(param: &ParamTy) -> bool {
    !param.is_scoped() && baml_type::is_synthetic_effect_param(param.name())
}

pub fn tir2_to_template(
    ty: &Tir2Ty,
    resolved: &RuntimeLowering<'_>,
    generic_params: &[ParamTy],
) -> TyTemplate {
    let ty = baml_type_runtime::erase_typevars_matching(ty, &is_slotless_effect_param);
    let generic_layout = RuntimeGenericLayout::new(generic_params);
    lower_tir_template(&ty, resolved, &generic_layout, TemplateMode::Value)
        .unwrap_or_else(|| unreachable!("value template lowering is infallible"))
}

pub(crate) fn tir2_interface_to_template(
    name: &DeclName,
    args: &[Tir2Ty],
    assoc: &[(Name, Tir2Ty)],
    resolved: &RuntimeLowering<'_>,
    generic_params: &[ParamTy],
) -> TyTemplateInterface {
    TyTemplateInterface {
        name: name.clone(),
        generics: args
            .iter()
            .map(|a| tir2_to_template(a, resolved, generic_params))
            .collect(),
        associated_types: assoc
            .iter()
            .map(|(n, t)| (n.clone(), tir2_to_template(t, resolved, generic_params)))
            .collect(),
    }
}

fn realized_leaf_template(ty: &RuntimeTy) -> TyTemplate {
    TyTemplate::from(
        RealizedTy::try_from(ty.clone())
            .unwrap_or_else(|e| unreachable!("realized-leaf template must be realized: {e}")),
    )
}

fn runtime_ty_is_int_only(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int => true,
        RuntimeTy::Literal(baml_type::Literal::Int(_), _) => true,
        RuntimeTy::Union(members) => members.iter().all(runtime_ty_is_int_only),
        _ => false,
    }
}

fn runtime_ty_is_enum_only(ty: &RuntimeTy, enum_name: &DeclName) -> bool {
    match ty {
        RuntimeTy::Enum(name) | RuntimeTy::EnumVariant(name, _) => name == enum_name,
        RuntimeTy::Union(members) => members
            .iter()
            .all(|member| runtime_ty_is_enum_only(member, enum_name)),
        _ => false,
    }
}

fn tir2_to_pattern_template(
    ty: &Tir2Ty,
    resolved: &RuntimeLowering<'_>,
    generic_params: &[ParamTy],
) -> Option<TyTemplate> {
    let generic_layout = RuntimeGenericLayout::new(generic_params);
    lower_tir_template(ty, resolved, &generic_layout, TemplateMode::Pattern)
}

pub(crate) fn ty_to_pattern_template_from_resolved_ty(ty: &RuntimeTy) -> Option<TyTemplate> {
    match ty {
        RuntimeTy::TypeVar(..) | RuntimeTy::AssociatedTypeProjection { .. } => None,
        RuntimeTy::List(inner) => Some(TyTemplate::list(ty_to_pattern_template_from_resolved_ty(
            inner,
        )?)),
        RuntimeTy::Map { key, value, .. } => Some(TyTemplate::map(
            ty_to_pattern_template_from_resolved_ty(key)?,
            ty_to_pattern_template_from_resolved_ty(value)?,
        )),
        RuntimeTy::Union(members) => Some(TyTemplate::union(
            members
                .iter()
                .map(ty_to_pattern_template_from_resolved_ty)
                .collect::<Option<Vec<_>>>()?,
        )),
        RuntimeTy::Tuple(elements) => Some(TyTemplate::Tuple(
            elements
                .iter()
                .map(ty_to_pattern_template_from_resolved_ty)
                .collect::<Option<Vec<_>>>()?
                .into(),
        )),
        RuntimeTy::Class(tn, args) if !args.is_empty() => Some(TyTemplate::class(
            tn.clone(),
            args.iter()
                .map(ty_to_pattern_template_from_resolved_ty)
                .collect::<Option<Vec<_>>>()?
                .into(),
        )),
        RuntimeTy::Interface(tn, args, assoc) => Some(TyTemplate::interface(
            tn.clone(),
            args.iter()
                .map(ty_to_pattern_template_from_resolved_ty)
                .collect::<Option<Vec<_>>>()?
                .into(),
            assoc
                .iter()
                .map(|(name, ty)| {
                    Some((name.clone(), ty_to_pattern_template_from_resolved_ty(ty)?))
                })
                .collect::<Option<Vec<_>>>()?
                .into(),
        )),
        RuntimeTy::Function {
            params,
            ret,
            throws,
            ..
        } => Some(TyTemplate::Function {
            params: params
                .iter()
                .map(|p| {
                    Some(baml_type::TyTemplateFunctionParamTy {
                        name: p.name.clone(),
                        ty: ty_to_pattern_template_from_resolved_ty(&p.ty)?,
                        mode: p.mode,
                    })
                })
                .collect::<Option<Vec<_>>>()?
                .into(),
            ret: Box::new(ty_to_pattern_template_from_resolved_ty(ret)?),
            throws: Box::new(ty_to_pattern_template_from_resolved_ty(throws)?),
        }),
        RuntimeTy::Future(value, error) => Some(TyTemplate::Future(
            Box::new(ty_to_pattern_template_from_resolved_ty(value)?),
            Box::new(ty_to_pattern_template_from_resolved_ty(error)?),
        )),
        other => Some(realized_leaf_template(other)),
    }
}

struct MatchScrutinee {
    locals: Vec<Local>,
    ty: RuntimeTy,
}

impl MatchScrutinee {
    fn new(local: Local, ty: RuntimeTy) -> Self {
        Self {
            locals: vec![local],
            ty,
        }
    }

    fn ty_held_by(&self, local: Local) -> Option<&RuntimeTy> {
        self.locals.contains(&local).then_some(&self.ty)
    }

    fn record_copy(&mut self, source: Local, copy: Local) {
        if self.locals.contains(&source) {
            self.locals.push(copy);
        }
    }
}

fn member_is_opaque_for_tag_proof(m: &RuntimeTy) -> bool {
    match m {
        RuntimeTy::TypeAlias(..)
        | RuntimeTy::TypeVar(..)
        | RuntimeTy::Unknown
        | RuntimeTy::AssociatedTypeProjection { .. }
        | RuntimeTy::Interface(..) => true,
        RuntimeTy::Union(members) => members.iter().any(member_is_opaque_for_tag_proof),
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Uint8Array
        | RuntimeTy::Class(..)
        | RuntimeTy::Enum(..)
        | RuntimeTy::EnumVariant(..)
        | RuntimeTy::Literal(..)
        | RuntimeTy::Function { .. }
        | RuntimeTy::Future(..)
        | RuntimeTy::List(..)
        | RuntimeTy::Map { .. }
        | RuntimeTy::Tuple(..)
        | RuntimeTy::Type
        | RuntimeTy::Resource
        | RuntimeTy::PromptAst
        | RuntimeTy::Never => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagConflatedShape {
    List,
    Map,
    Future,
}

fn tag_conflated_shape(ty: &RuntimeTy) -> Option<TagConflatedShape> {
    match ty {
        RuntimeTy::List(..) => Some(TagConflatedShape::List),
        RuntimeTy::Map { .. } => Some(TagConflatedShape::Map),
        RuntimeTy::Future(..) => Some(TagConflatedShape::Future),
        _ => None,
    }
}

fn parametric_arm_tag_sufficient(arm: &RuntimeTy, scrutinee: &RuntimeTy) -> bool {
    use baml_compiler2_hir_ty::exhaustiveness::ty_ctor_identity;
    let Some(arm_shape) = tag_conflated_shape(arm) else {
        return false;
    };
    let arm_id = ty_ctor_identity(arm.as_ty());
    let members = scrutinee.union_members();
    members.iter().all(|m| match tag_conflated_shape(m) {
        Some(shape) if shape == arm_shape => ty_ctor_identity(m.as_ty()) == arm_id,
        Some(_) => true,
        None => !member_is_opaque_for_tag_proof(m),
    })
}

fn switch_member_tag_sufficient(member: &RuntimeTy, scrutinee: Option<&RuntimeTy>) -> bool {
    use baml_compiler2_hir_ty::exhaustiveness::ty_ctor_identity;
    match member {
        RuntimeTy::List(..) | RuntimeTy::Map { .. } | RuntimeTy::Future(..) => {
            scrutinee.is_some_and(|scrutinee| parametric_arm_tag_sufficient(member, scrutinee))
        }
        RuntimeTy::Enum(name) => {
            let Some(scrutinee) = scrutinee else {
                return false;
            };
            let flat = scrutinee.union_members();
            flat.iter().all(|m| match enum_type_name(m) {
                Some(m_name) => m_name == name,
                None => !member_is_opaque_for_tag_proof(m),
            })
        }
        RuntimeTy::EnumVariant(..) => false,
        RuntimeTy::Tuple(..) => false,
        RuntimeTy::Class(name, args) => {
            if args.is_empty() {
                return true;
            }
            let Some(scrutinee) = scrutinee else {
                return false;
            };
            let member_id = ty_ctor_identity(member.as_ty());
            let flat = scrutinee.union_members();
            flat.iter().all(|m| match m {
                RuntimeTy::Class(m_name, _) if m_name == name => {
                    ty_ctor_identity(m.as_ty()) == member_id
                }
                RuntimeTy::Class(..) => true,
                _ => !member_is_opaque_for_tag_proof(m),
            })
        }
        _ => true,
    }
}

fn enum_type_name(ty: &RuntimeTy) -> Option<&DeclName> {
    match ty {
        RuntimeTy::Enum(name) | RuntimeTy::EnumVariant(name, _) => Some(name),
        _ => None,
    }
}

use baml_compiler2_hir::{contributions::Definition, file_package::file_package};

pub fn definition_display_name<'db>(db: &'db dyn crate::Db, def: Definition<'db>) -> String {
    use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
    let pkg_info = file_package(db, def.file(db));
    let namespace: &[Name] = match def {
        Definition::Function(func)
            if matches!(method_owner(db, func), Some(MethodOwner::Impl(_))) =>
        {
            &[]
        }
        _ => &pkg_info.namespace_path,
    };
    dotted_name(
        &Viewpoint::canonical(db).display_label(pkg_info.root),
        namespace,
        &[&definition_short_name(db, def)],
    )
}

pub fn global_display_name<'db>(
    db: &'db dyn crate::Db,
    global: baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>,
) -> String {
    match global {
        DeclRef::Source(binding) => definition_display_name(db, Definition::Let(binding)),
        DeclRef::External(binding) => head_display_name(db, binding.head(db)),
    }
}

pub(crate) fn definition_short_name<'db>(db: &'db dyn crate::Db, def: Definition<'db>) -> String {
    use baml_compiler2_hir::item_data::{
        MethodOwner, class_data, enum_data, function_data, interface_data, let_data, method_owner,
        type_alias_data,
    };

    let name: &Name = match def {
        Definition::Function(loc) => &function_data(db, loc).name,
        Definition::Class(loc) => &class_data(db, loc).name,
        Definition::Enum(loc) => &enum_data(db, loc).name,
        Definition::Interface(loc) => &interface_data(db, loc).name,
        Definition::TypeAlias(loc) => &type_alias_data(db, loc).name,
        Definition::Let(loc) => &let_data(db, loc).name,
    };

    let Definition::Function(func_loc) = def else {
        return name.as_str().to_string();
    };
    match method_owner(db, func_loc) {
        Some(MethodOwner::Class(class_loc)) => {
            format!(
                "{}.{}",
                class_data(db, class_loc).name.as_str(),
                name.as_str()
            )
        }
        Some(MethodOwner::Interface(iface_loc)) => {
            format!(
                "{}.{}",
                interface_data(db, iface_loc).name.as_str(),
                name.as_str()
            )
        }
        Some(MethodOwner::Impl(impl_loc)) => {
            format!("{}.{}", impl_display_segment(db, impl_loc), name.as_str())
        }
        None => name.as_str().to_string(),
    }
}

fn dotted_name(package: &Name, namespace: &[Name], tail: &[&str]) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(1 + namespace.len() + tail.len());
    parts.push(package.as_str());
    parts.extend(namespace.iter().map(Name::as_str));
    parts.extend(tail.iter().copied());
    parts.join(".")
}

fn impl_display_segment<'db>(
    db: &'db dyn crate::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> String {
    use baml_compiler2_hir::item_data::impl_block_data;
    let block = impl_block_data(db, impl_loc);
    let impl_params = baml_compiler2_hir_ty::lower::impl_frame(db, impl_loc);
    let impl_bounds = baml_compiler2_hir_ty::lower::impl_generic_bounds(db, impl_loc);
    let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, impl_loc.file(db))
        .with_frame(impl_params.clone())
        .with_bounds(impl_bounds);
    let iface_ty = ctx.lower_type_ref_at(
        &block.type_refs,
        block.interface_target,
        baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
    );
    let iface_ty = baml_compiler2_hir_ty::lower::reject_holes(&iface_ty);
    let iface_ty = match &iface_ty {
        baml_type::Ty::Interface(qtn, args, _pins) => {
            baml_type::Ty::Interface(qtn.clone(), args.clone(), Box::default())
        }
        _ => iface_ty,
    };
    let target_ty = baml_compiler2_hir_ty::lower::impl_self_ty(db, impl_loc);
    impl_segment(
        db,
        file_package(db, impl_loc.file(db)).root,
        &target_ty,
        &iface_ty,
        &impl_params,
    )
}

fn impl_segment(
    db: &dyn crate::Db,
    body_root: baml_base::SourceRoot,
    target: &baml_type::Ty,
    iface: &baml_type::Ty,
    frame: &[baml_type::ParamTy],
) -> String {
    let spelling = BodyPackageSpelling { db, body_root };
    format!(
        "<({} as {})>",
        render_with_frame_indices(target, frame, &spelling),
        render_with_frame_indices(iface, frame, &spelling),
    )
}

struct BodyPackageSpelling<'db> {
    db: &'db dyn crate::Db,
    body_root: baml_base::SourceRoot,
}

impl baml_type::TyRenderStrategy<baml_type::DeclName> for BodyPackageSpelling<'_> {
    fn qtn(&self, qtn: &baml_type::DeclName) -> String {
        let package = if qtn.root() == self.body_root {
            Viewpoint::canonical(self.db)
                .display_package(self.body_root)
                .into_owned()
        } else {
            baml_compiler2_hir::package::edge_spelling(self.db, self.body_root, qtn.root())
                .to_string()
        };
        std::iter::once(package)
            .chain(qtn.namespace().iter().map(ToString::to_string))
            .chain(std::iter::once(qtn.name().to_string()))
            .collect::<Vec<_>>()
            .join(".")
    }

    fn type_var(&self, name: &Name) -> String {
        name.to_string()
    }
}

pub fn interface_body_link_bounds_suffix<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Option<String> {
    use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
    let Some(MethodOwner::Impl(impl_loc)) = method_owner(db, func_loc) else {
        return None;
    };
    let impl_params = baml_compiler2_hir_ty::lower::impl_frame(db, impl_loc);
    let impl_bounds = baml_compiler2_hir_ty::lower::impl_generic_bounds(db, impl_loc);
    let spelling = BodyPackageSpelling {
        db,
        body_root: file_package(db, impl_loc.file(db)).root,
    };
    let mut parts: Vec<String> = Vec::new();
    for (index, param) in impl_params.iter().enumerate() {
        let Some(bounds) = impl_bounds.get(param) else {
            continue;
        };
        if bounds.is_empty() {
            continue;
        }
        let mut rendered: Vec<String> = bounds
            .iter()
            .map(|bound| render_with_frame_indices(&bound.to_ty(), &impl_params, &spelling))
            .collect();
        rendered.sort_unstable();
        parts.push(format!("#{index}: {}", rendered.join(" + ")));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(" where {}", parts.join(", ")))
}

fn render_with_frame_indices(
    ty: &baml_type::Ty,
    frame: &[baml_type::ParamTy],
    spelling: &impl baml_type::TyRenderStrategy<baml_type::DeclName>,
) -> String {
    use baml_type::interned::ClosedTy;
    fn rewrite(ty: &ClosedTy, frame: &[baml_type::ParamTy]) -> ClosedTy {
        if let baml_type::interned::InferTy::TypeVar(param) = ty.kind()
            && let Some(position) = frame.iter().position(|candidate| candidate == param)
        {
            return ClosedTy::from_plain(&baml_type::Ty::TypeVar(baml_type::ParamTy::new(
                u32::try_from(position).expect("impl generic arity fits u32"),
                baml_type::Name::new(format!("#{position}")),
            )));
        }
        ty.map_children(|child| rewrite(child, frame))
    }
    rewrite(&ClosedTy::from_plain(ty), frame)
        .to_plain()
        .render_with(spelling)
}

pub fn native_key_for<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> String {
    use baml_compiler2_hir::item_data::{
        MethodOwner, class_data, function_data, impl_block_data, impl_enclosing_class,
        interface_data, method_owner,
    };
    let pkg_info = file_package(db, func_loc.file(db));
    let package = Name::new(
        lang_roots(db)
            .package_of(pkg_info.root)
            .unwrap_or_else(|| {
                unreachable!("a native function is declared by the standard library")
            })
            .manifest_name(),
    );
    let package = &package;
    let name = function_data(db, func_loc).name.clone();
    let item = match method_owner(db, func_loc) {
        Some(MethodOwner::Class(_)) => {
            return definition_display_name(db, Definition::Function(func_loc));
        }
        Some(MethodOwner::Interface(iface_loc)) => interface_data(db, iface_loc).name.clone(),
        Some(MethodOwner::Impl(impl_loc)) => {
            let block = impl_block_data(db, impl_loc);
            let for_display = match impl_enclosing_class(db, impl_loc) {
                Some(class) if block.origin == baml_compiler2_ast::ImplOrigin::InBody => {
                    class_data(db, class).name.to_string()
                }
                _ => baml_base::native_key_spelling(
                    package.as_str(),
                    &block.type_refs.display(block.for_target).to_string(),
                ),
            };
            let iface_display = baml_base::native_key_spelling(
                package.as_str(),
                &block.type_refs.display(block.interface_target).to_string(),
            );
            Name::new(format!("{iface_display}$for${for_display}"))
        }
        None => {
            return dotted_name(package, &pkg_info.namespace_path, &[name.as_str()]);
        }
    };
    dotted_name(
        package,
        &pkg_info.namespace_path,
        &[item.as_str(), name.as_str()],
    )
}

pub fn function_is_interface_body<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> bool {
    use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
    match method_owner(db, func_loc) {
        Some(MethodOwner::Interface(_) | MethodOwner::Impl(_)) => true,
        Some(MethodOwner::Class(_)) | None => false,
    }
}

pub fn is_io_function<'db>(db: &'db dyn crate::Db, func: FunctionRef<'db>) -> bool {
    let DeclRef::Source(func_loc) = func else {
        return false;
    };
    matches!(
        baml_compiler2_hir::body::function_body(db, func_loc).as_ref(),
        FunctionBody::Builtin(baml_compiler2_ast::BuiltinKind::Io)
    )
}

pub fn function_display_name<'db>(db: &'db dyn crate::Db, func: FunctionRef<'db>) -> String {
    use baml_compiler2_hir_ty::{callable::ExternalCallTarget, extern_loc::ExternRowAddr};
    match func {
        DeclRef::Source(func_loc) => definition_display_name(db, Definition::Function(func_loc)),
        DeclRef::External(callee) => {
            let viewpoint = Viewpoint::canonical(db);
            match callee.addr(db) {
                ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => dotted_name(
                    &viewpoint.display_label(function.root()),
                    function.namespace(),
                    &[function.name().as_str()],
                ),
                ExternRowAddr::Declared(ExternalCallTarget::Method { class, name }) => dotted_name(
                    &viewpoint.display_label(class.root()),
                    class.namespace(),
                    &[class.name().as_str(), name.as_str()],
                ),
                ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, method }) => {
                    dotted_name(
                        &viewpoint.display_label(interface.root()),
                        interface.namespace(),
                        &[interface.name().as_str(), method.as_str()],
                    )
                }
                ExternRowAddr::ImplProvided {
                    package,
                    identity,
                    method,
                } => {
                    let interface = baml_type::Ty::Interface(
                        identity.interface.clone(),
                        identity
                            .interface_args
                            .iter()
                            .map(baml_type::interned::ClosedTy::to_plain)
                            .collect(),
                        Box::default(),
                    );
                    let segment = impl_segment(
                        db,
                        *package,
                        &identity.for_ty_pattern.to_plain(),
                        &interface,
                        &identity.frame(),
                    );
                    dotted_name(
                        &viewpoint.display_label(*package),
                        &[],
                        &[&segment, method.as_str()],
                    )
                }
            }
        }
    }
}

fn head_display_name(db: &dyn crate::Db, head: &DeclName) -> String {
    dotted_name(
        &Viewpoint::canonical(db).display_label(head.root()),
        head.namespace(),
        &[head.name().as_str()],
    )
}

pub fn class_display_name<'db>(db: &'db dyn crate::Db, class: ClassRef<'db>) -> String {
    match class {
        DeclRef::Source(class_loc) => definition_display_name(db, Definition::Class(class_loc)),
        DeclRef::External(class_loc) => head_display_name(db, class_loc.head(db)),
    }
}

pub fn enum_display_name<'db>(db: &'db dyn crate::Db, enum_ref: EnumRef<'db>) -> String {
    match enum_ref {
        DeclRef::Source(enum_loc) => definition_display_name(db, Definition::Enum(enum_loc)),
        DeclRef::External(enum_loc) => head_display_name(db, enum_loc.head(db)),
    }
}

fn resolution_func_loc<'db>(
    res: &crate::inference_provider::MemberResolution<'db>,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
    use crate::inference_provider::MemberResolution;
    match res {
        MemberResolution::Free { func }
        | MemberResolution::Method {
            callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
            ..
        } => match func {
            DeclRef::Source(func_loc) => Some(*func_loc),
            DeclRef::External(_) => None,
        },
        MemberResolution::Method {
            callee: MethodCallee::Virtual { .. },
            ..
        }
        | MemberResolution::Field { .. }
        | MemberResolution::Variant { .. }
        | MemberResolution::InterfaceVirtualField { .. } => None,
    }
}

fn resolution_external_function<'db>(
    db: &'db dyn crate::Db,
    res: &crate::inference_provider::MemberResolution<'db>,
) -> Option<ExternFunctionLoc<'db>> {
    match res.callable(db)? {
        DeclRef::Source(_) => None,
        DeclRef::External(function) => Some(function),
    }
}

use baml_compiler2_ast::{
    ArrayExprElement as AstArrayElement, AssignOp as AstAssignOp, AstSourceMap,
    BinaryOp as AstBinaryOp, Expr as AstExpr, ExprBody as AstExprBody, ExprId as AstExprId,
    Literal as AstLiteral, LoopOrigin, MapExprMember as AstMapMember, PatId as AstPatId,
    Pattern as AstPattern, Stmt as AstStmt, StmtId as AstStmtId, TypeExpr as AstTypeExpr,
    TypeExprKind as AstTypeExprKind, UnaryOp as AstUnaryOp,
};
use baml_compiler2_hir::{
    body::{FunctionBody, LetBody, let_body, let_body_source_map},
    file_semantic_index,
    loc::{FunctionLoc, LetLoc},
    package::{is_precompiled_stdlib, lang_roots, package_items},
    resolve::{ResolvedName, resolve_name_at_in_scope},
    scope::{FileScopeId, ScopeKind},
    semantic_index::{
        BindingId, DefinitionSite, ExprMetadataKey, ExprMetadataScope as MetadataScope,
        PathResolution,
    },
};
use baml_compiler2_hir_ty::layout::InterfaceMember as DeclaredMember;
use rustc_hash::{FxHashMap, FxHashSet};

type InterfaceTypeView = (DeclName, Box<[Tir2Ty]>, Box<[(Name, Tir2Ty)]>);

#[derive(Clone, Debug)]
enum InterfaceMember {
    Method {
        declaring: InterfaceTypeView,
    },
    Field {
        declaring: InterfaceTypeView,
        index: u32,
    },
    Undeclared,
}

struct InterfaceMethodShape {
    takes_self: bool,
    dispatch_param: Option<usize>,
    interface_generics: usize,
    own_start: usize,
    frame_len: usize,
}

struct VirtualFieldTarget {
    receiver: Local,
    field: Name,
    iface: TyTemplateInterface,
    field_index: u32,
}

struct FieldSlot {
    index: usize,
    ty: RuntimeTy,
    generic: bool,
}

fn lower_ref_interface_target_args<'db>(
    db: &'db dyn crate::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
    generic_params: &[ParamTy],
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> Vec<Tir2Ty> {
    match &store[target].kind {
        baml_compiler2_hir::type_ref::TypeRefKind::Path { generic_args, .. } => generic_args
            .iter()
            .map(|&arg| {
                lower_ref_in_scope(
                    db,
                    store,
                    arg,
                    pkg_items,
                    namespace_path,
                    generic_params,
                    bounds,
                    None,
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
struct PackageLoweringData {
    resolved_aliases: ResolvedAliases,
    interface_method_names: FxHashSet<Name>,
}

#[salsa::tracked(returns(ref))]
fn package_lowering_data(db: &dyn crate::Db, pkg_id: baml_base::SourceRoot) -> PackageLoweringData {
    use baml_compiler2_hir::package::package_dependency_closure;

    let resolved_aliases = resolved_aliases_for_package(db, pkg_id).0.clone();

    let mut interface_method_names = FxHashSet::default();
    let mut all_pkgs = vec![pkg_id];
    all_pkgs.extend(package_dependency_closure(db, pkg_id).iter().copied());
    for pkg in all_pkgs {
        for interface in layout::package_interfaces(db, pkg) {
            interface_method_names.extend(layout::interface_method_names(db, interface));
        }
    }

    PackageLoweringData {
        resolved_aliases,
        interface_method_names,
    }
}

type PatMetadataKey = (MetadataScope, AstPatId);

#[derive(Default)]
struct SyntheticOrdinals {
    lambda: u32,
    tagged: u32,
}

impl SyntheticOrdinals {
    fn next(&mut self, kind: SyntheticKind) -> u32 {
        let counter = match kind {
            SyntheticKind::Lambda => &mut self.lambda,
            SyntheticKind::Tagged => &mut self.tagged,
        };
        let ordinal = *counter;
        *counter += 1;
        ordinal
    }
}

struct ParentBody {
    builder: MirBuilder,
    binding_locals: HashMap<BindingId, Local>,
    catch_rethrow_locals: Vec<(Local, Local)>,
    exit_block: BlockId,
    loop_context: Option<LoopContext>,
    defer_stack: Option<Vec<ArmedDefer>>,
    current_scope: FileScopeId,
    metadata_scope: MetadataScope,
    pending_lambdas: Vec<MirFunction>,
    capture_indices: Option<HashMap<BindingId, usize>>,
    transitive_captures_needed: Vec<BindingId>,
}

struct ClosureBody {
    callee: InlineCallee,
    scope: FileScopeId,
    captures: Vec<(Name, BindingId)>,
    arity: usize,
    parent: ParentBody,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PatternBindMode {
    Declare,
    Assign,
}

pub(crate) fn frame_type_param_names(frame: &[ParamTy]) -> Vec<String> {
    RuntimeGenericLayout::new(frame)
        .params()
        .iter()
        .map(|param| param.name().to_string())
        .collect()
}

struct LoweringContext<'a, 'db> {
    db: &'db dyn crate::Db,
    interner: &'a mut ModuleInterner<'db>,
    builder: MirBuilder,
    binding_locals: HashMap<BindingId, Local>,
    binding_types: HashMap<BindingId, RuntimeTy>,
    self_binding: Option<BindingId>,
    loop_context: Option<LoopContext>,
    catch_rethrow_locals: Vec<(Local, Local)>,
    exit_block: BlockId,

    tables: crate::inference_provider::InferenceTables<'db>,
    facts: baml_compiler2_hir_ty::facts::Facts<'db>,

    lambda_param_tir_types: FxHashMap<Name, Tir2Ty>,

    match_scrutinee: Option<MatchScrutinee>,

    tested_pattern_values: HashMap<PatMetadataKey, Local>,
    evaluated: HashMap<ExprMetadataKey, Local>,
    atomic_pattern_test: bool,
    testing_caught_error: bool,

    current_scope: FileScopeId,
    current_metadata_scope: MetadataScope,
    inference: &'db crate::inference_provider::InferenceResult<'db>,

    body: AstExprBody,
    source_map: Option<AstSourceMap>,
    file: baml_base::SourceFile,
    func_loc: Option<FunctionLoc<'db>>,
    let_loc: Option<LetLoc<'db>>,
    source_param_scope: Option<FileScopeId>,
    scope_func_name: Option<Name>,

    resolved_aliases: &'db ResolvedAliases,

    interface_method_names: &'db FxHashSet<Name>,

    defer_stack: Vec<ArmedDefer>,

    synthetic_ordinals: SyntheticOrdinals,

    pending_lambdas: Vec<MirFunction>,

    scoped_type_binding_params: Vec<ParamTy>,

    capture_indices: Option<HashMap<BindingId, usize>>,

    transitive_captures_needed: Vec<BindingId>,

    tagged_body_param_bindings: HashMap<Name, BindingId>,

    chain_null_exits: Vec<BlockId>,

    opt: crate::OptLevel,
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn intern_ty(&mut self, ty: &RuntimeTy) -> crate::RuntimeTy {
        self.interner.intern_runtime_ty(ty)
    }

    fn intern_template(&mut self, tmpl: &TyTemplate) -> crate::TyTemplate {
        self.interner.intern_template(tmpl)
    }

    fn intern_iface_template(&mut self, iface: &TyTemplateInterface) -> crate::TyTemplateInterface {
        self.interner.intern_template_interface(iface)
    }

    fn local_decl_ty(&self, local: Local) -> RuntimeTy {
        self.interner
            .resolve_runtime_ty(&self.builder.local_ty(local))
    }

    #[expect(clippy::needless_pass_by_value)]
    fn temp(&mut self, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.temp(bcu_ty)
    }

    #[expect(clippy::needless_pass_by_value)]
    fn checked_temp(&mut self, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.checked_temp(bcu_ty)
    }

    #[expect(clippy::needless_pass_by_value)]
    fn declare_local(&mut self, name: Option<Name>, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.declare_local(name, bcu_ty)
    }

    #[expect(clippy::needless_pass_by_value)]
    fn declare_captured_local(&mut self, name: Option<Name>, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.declare_captured_local(name, bcu_ty)
    }

    #[expect(clippy::needless_pass_by_value)]
    fn declare_maybe_omitted(&mut self, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.declare_maybe_omitted(bcu_ty)
    }

    fn runtime(&self) -> RuntimeLowering<'db> {
        RuntimeLowering {
            aliases: self.resolved_aliases,
            db: self.db,
        }
    }

    fn lang(&self) -> baml_base::LangRoots {
        lang_roots(self.db)
    }

    fn lang_function(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> FunctionRef<'db> {
        lang_function(self.db, package, namespace, name).unwrap_or_else(|| {
            let path = namespace
                .iter()
                .copied()
                .chain(std::iter::once(name))
                .collect::<Vec<_>>()
                .join(".");
            panic!(
                "internal compiler error: the `{}` package declares no `{path}`",
                package.manifest_name(),
            )
        })
    }

    fn lang_class_method(
        &self,
        package: baml_base::LangPackage,
        class: &str,
        method: &str,
    ) -> FunctionRef<'db> {
        lang_class_method(self.db, package, class, method).unwrap_or_else(|| {
            panic!(
                "internal compiler error: the `{}` package declares no `{class}.{method}`",
                package.manifest_name(),
            )
        })
    }

    fn is_lang_method(
        &self,
        func: FunctionRef<'db>,
        package: baml_base::LangPackage,
        owner: &str,
        name: &str,
    ) -> bool {
        self.callee_owner_is_lang(func, package, owner)
            && callable_display_name(self.db, func).as_str() == name
    }

    fn callee_owner_is_lang(
        &self,
        func: FunctionRef<'db>,
        package: baml_base::LangPackage,
        owner: &str,
    ) -> bool {
        callable_owner_type(self.db, func)
            .is_some_and(|head| head.is_lang_root_type(self.lang(), package, owner))
    }

    fn enum_ref_of(&self, qtn: &DeclName) -> Lowered<EnumRef<'db>> {
        layout::enum_ref_of(self.db, qtn).ok_or_else(|| {
            self.internal_error_here(&format!(
                "TIR admitted the enum `{}`, which no declaration in this compilation names",
                qtn.name()
            ))
        })
    }

    fn enum_variant_index(&self, enum_ref: EnumRef<'db>, variant: &Name) -> Lowered<u32> {
        layout::enum_variant_index(self.db, enum_ref, variant).ok_or_else(|| {
            self.internal_error_here(&format!(
                "TIR admitted the variant `{variant}` of `{}`, which the enum does not declare",
                enum_display_name(self.db, enum_ref)
            ))
        })
    }

    #[expect(clippy::needless_pass_by_value)]
    fn class_aggregate(
        &mut self,
        class: ClassRef<'db>,
        type_arg_templates: Vec<TyTemplate>,
    ) -> AggregateKind {
        let finalizable =
            crate::escape::may_finalize(self.db, self.file.source_root(self.db), &class);
        let class_id = self.interner.intern_class(class);
        let bcu_templates = type_arg_templates
            .iter()
            .map(|t| self.interner.intern_template(t))
            .collect();
        AggregateKind::Class {
            finalizable,
            class: class_id,
            type_arg_templates: bcu_templates,
        }
    }

    fn lang_class(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> ClassRef<'db> {
        layout::lang_class(self.db, package, namespace, name).unwrap_or_else(|| {
            let path = namespace
                .iter()
                .copied()
                .chain(std::iter::once(name))
                .collect::<Vec<_>>()
                .join(".");
            panic!("internal error: the `{package:?}` language package declares no class `{path}`")
        })
    }

    fn class_ref_of(&self, head: &DeclName) -> Lowered<ClassRef<'db>> {
        layout::class_ref_of(self.db, head).ok_or_else(|| {
            self.internal_error_here(&format!(
                "TIR admitted the class `{}`, which no declaration in this compilation names",
                head.name()
            ))
        })
    }

    fn type_test(&mut self, template: TyTemplate) -> Lowered<TypeTest> {
        type_test_of(self.interner, template).ok_or_else(|| {
            self.internal_error_here(
                "TIR admitted a type test whose head no declaration in this compilation names",
            )
        })
    }

    fn class_field_slot(
        &self,
        class: ClassRef<'db>,
        field: &Name,
        class_type_args: &[RuntimeTy],
    ) -> Option<FieldSlot> {
        let index = layout::class_field_index(self.db, class, field)?;
        let declared = layout::class_field_ty(self.db, class, field)
            .unwrap_or_else(|| unreachable!("the field just indexed is declared"));
        let class_generic_params = layout::class_generic_params(self.db, class);
        let template = tir2_to_template(&declared, &self.runtime(), &class_generic_params);
        Some(FieldSlot {
            index: usize::try_from(index).expect("u32 fits usize"),
            ty: template.substitute_symbolic(class_type_args),
            generic: !template.is_fully_concrete(),
        })
    }

    fn project_field_slot(
        &mut self,
        base: Place,
        slot: &FieldSlot,
        ty: Option<RuntimeTy>,
    ) -> (Place, RuntimeTy) {
        let place = Place::Field {
            base: Box::new(base),
            field: slot.index,
        };
        let ty = ty
            .filter(|ty| !matches!(ty, RuntimeTy::Unknown))
            .unwrap_or_else(|| slot.ty.clone());
        if !slot.generic && ty == slot.ty {
            return (place, ty);
        }
        let temp = Place::local(self.checked_temp(ty.clone()));
        self.assign_place(temp.clone(), place);
        (temp, ty)
    }

    fn display_viewpoint(&self) -> baml_compiler2_hir_ty::render::Viewpoint<'db> {
        baml_compiler2_hir_ty::render::Viewpoint::user_facing(
            self.db,
            self.file.source_root(self.db),
        )
    }

    fn baml_decl(&self, namespace: &str, name: &str) -> DeclName {
        let baml = self
            .lang()
            .get(baml_base::LangPackage::Baml)
            .unwrap_or_else(|| {
                panic!(
                    "internal error: lowering names `baml.{namespace}.{name}`, but the `baml` \
                     language package is not installed"
                )
            });
        DeclName::in_root(baml, vec![Name::new(namespace)], Name::new(name))
    }

    fn baml_iter_done_ty(&self) -> RuntimeTy {
        RuntimeTy::Class(self.baml_decl("iter", "Done"), Box::new([]))
    }

    fn error_context_ty(&self) -> RuntimeTy {
        RuntimeTy::Class(self.baml_decl("errors", "Context"), Box::new([]))
    }

    fn spelled(&self, ty: &RuntimeTy) -> baml_type::RuntimeTy {
        let runtime = self.runtime();
        ty.map_heads(&mut |decl| runtime.wire(decl))
    }

    fn associated_binding_ty(bindings: &[(Name, Tir2Ty)], name: &str) -> Option<Tir2Ty> {
        bindings
            .iter()
            .find(|(binding_name, _)| binding_name.as_str() == name)
            .map(|(_, ty)| ty.clone())
    }

    fn substitute_class_params_in_interface_view(
        view: InterfaceTypeView,
        class_params: &[ParamTy],
        class_args: &[Tir2Ty],
    ) -> InterfaceTypeView {
        if class_params.is_empty() {
            return view;
        }
        let mut bindings = FxHashMap::default();
        for (param, arg) in class_params.iter().zip(class_args.iter()) {
            bindings.insert(param.clone(), arg.clone());
        }
        for param in class_params {
            bindings
                .entry(param.clone())
                .or_insert_with(|| Tir2Ty::TypeVar(param.clone()));
        }

        let (tn, args, assoc) = view;
        let args = args
            .into_iter()
            .map(|ty| baml_type_runtime::substitute_ty(&ty, &bindings))
            .collect();
        let assoc = assoc
            .into_iter()
            .map(|(name, ty)| (name, baml_type_runtime::substitute_ty(&ty, &bindings)))
            .collect();
        (tn, args, assoc)
    }

    fn interface_view_for_class_tir_ty(
        &self,
        class_qtn: &DeclName,
        class_args: &[Tir2Ty],
        target_tn: &DeclName,
    ) -> Option<InterfaceTypeView> {
        let DeclRef::Source(class_loc) = layout::class_ref_of(self.db, class_qtn)? else {
            return None;
        };
        let class_params = baml_compiler2_hir_ty::lower::class_generic_frame(self.db, class_loc);

        for &impl_loc in baml_compiler2_hir::item_data::class_impls(self.db, class_loc) {
            let impl_block = baml_compiler2_hir::item_data::impl_block_data(self.db, impl_loc);
            let view = self.resolve_implements_target_view(
                &impl_block.type_refs,
                impl_block.interface_target,
                &impl_block.associated_type_bindings,
                class_loc,
            )?;
            let views = self.interface_closure_type_name_views(&view.0, &view.1, &view.2)?;
            for candidate in views {
                if candidate.0 == *target_tn {
                    return Some(Self::substitute_class_params_in_interface_view(
                        candidate,
                        &class_params,
                        class_args,
                    ));
                }
            }
        }
        None
    }

    fn realized_interface_view_for(
        &self,
        actual_ty: &Tir2Ty,
        target_tn: &DeclName,
    ) -> Option<InterfaceTypeView> {
        if let Tir2Ty::Interface(qtn, args, assoc) = actual_ty {
            return self
                .interface_closure_type_name_views(&qtn.clone(), args, assoc)?
                .into_iter()
                .find(|(tn, _, _)| tn == target_tn);
        }
        for (name, generics, associated) in self.l1_impl_views_for_recv(actual_ty, target_tn) {
            let Some(views) = self.interface_closure_type_name_views(&name, &generics, &associated)
            else {
                continue;
            };
            if let Some(view) = views.into_iter().find(|(tn, _, _)| tn == target_tn) {
                return Some(view);
            }
        }
        None
    }

    fn interface_view_for_tir_ty(
        &self,
        ty: &Tir2Ty,
        target_tn: &DeclName,
    ) -> Option<InterfaceTypeView> {
        match ty {
            Tir2Ty::Interface(qtn, args, assoc) => {
                let iface_tn = qtn.clone();
                self.interface_closure_type_name_views(&iface_tn, args, assoc)?
                    .into_iter()
                    .find(|(tn, _, _)| tn == target_tn)
            }
            Tir2Ty::Class(qtn, args) => self
                .interface_view_for_class_tir_ty(qtn, args, target_tn)
                .or_else(|| self.realized_interface_view_for(ty, target_tn)),
            Tir2Ty::TypeAlias(qtn) if !self.resolved_aliases.recursive.contains(qtn) => self
                .resolved_aliases
                .aliases
                .get(qtn)
                .and_then(|target| self.interface_view_for_tir_ty(target, target_tn))
                .or_else(|| self.realized_interface_view_for(ty, target_tn)),
            Tir2Ty::GenericTypeAlias(qtn, args) => self
                .resolved_aliases
                .generic_aliases
                .get(qtn)
                .and_then(|(params, body)| {
                    let bindings = baml_type::unify::bind_type_vars(params, args);
                    let target = baml_type::unify::substitute_ty(body, &bindings);
                    self.interface_view_for_tir_ty(&target, target_tn)
                })
                .or_else(|| self.realized_interface_view_for(ty, target_tn)),
            Tir2Ty::TypeVar(name) => self
                .facts
                .bounds()
                .get(name)
                .into_iter()
                .flatten()
                .find_map(|bound| self.interface_view_for_tir_ty(&bound.to_ty(), target_tn)),
            Tir2Ty::AssociatedTypeProjection { .. } => {
                let resolved = self.resolve_ty_projections(ty);
                if &resolved != ty {
                    return self.interface_view_for_tir_ty(&resolved, target_tn);
                }
                self.resolve_projection_bounds(ty)
                    .iter()
                    .find_map(|bound| self.interface_view_for_tir_ty(bound, target_tn))
            }
            _ => self.realized_interface_view_for(ty, target_tn),
        }
    }

    fn iterable_view_for_tir_ty(&self, ty: &Tir2Ty) -> Option<InterfaceTypeView> {
        self.interface_view_for_tir_ty(ty, &self.baml_decl("iter", "Iterable"))
    }

    fn lower_iterable_for_loop(
        &mut self,
        stmt_id: AstStmtId,
        binding: AstPatId,
        collection: AstExprId,
        body: AstExprId,
        iterable_view: InterfaceTypeView,
    ) -> Lowered<()> {
        let coll_ty = self.expr_ty(collection)?;
        let coll_local = self.checked_temp(coll_ty);
        self.lower_expr(collection, Place::local(coll_local))?;

        let (iterable_tn, iterable_args, iterable_assoc) = iterable_view;
        let item_tir_ty = match Self::associated_binding_ty(&iterable_assoc, "Item") {
            Some(item) => item,
            None => Tir2Ty::AssociatedTypeProjection {
                base: Box::new(self.tir_expr_type(collection)?.clone()),
                interface: Box::new(baml_type::Interface::new(
                    iterable_tn.clone(),
                    iterable_args.clone(),
                    iterable_assoc.clone(),
                )),
                member: Name::new("Item"),
            },
        };
        let elem_ty = self.convert_tir_ty_for_runtime(&item_tir_ty);

        let iterator_tn = self.baml_decl("iter", "Iterator");
        let iter_method = Name::new("iter");
        let iterator_assoc: Vec<(Name, Tir2Ty)> = ["Error", "Item"]
            .into_iter()
            .map(|member| {
                let ty = match Self::associated_binding_ty(&iterable_assoc, member) {
                    Some(ty) => ty,
                    None => Tir2Ty::AssociatedTypeProjection {
                        base: Box::new(self.tir_expr_type(collection)?.clone()),
                        interface: Box::new(baml_type::Interface::new(
                            iterable_tn.clone(),
                            iterable_args.clone(),
                            iterable_assoc.clone(),
                        )),
                        member: Name::new(member),
                    },
                };
                Ok((Name::new(member), ty))
            })
            .collect::<Lowered<_>>()?;
        let iter_ty = self.convert_tir_ty_for_runtime(&Tir2Ty::Interface(
            iterator_tn.clone(),
            Box::new([]),
            iterator_assoc.into_boxed_slice(),
        ));
        let iter_local = self.temp(iter_ty);
        self.emit_virtual_call(
            coll_local,
            &iterable_tn,
            &iterable_args,
            &iterable_assoc,
            &iter_method,
            body,
            &[],
            &Place::local(iter_local),
        )?;

        let bb_header = self.builder.create_block();
        let bb_body = self.builder.create_block();
        let bb_exit = self.builder.create_block();

        let prev_loop = self.loop_context.take();
        self.loop_context = Some(LoopContext {
            break_target: bb_exit,
            continue_target: bb_header,
            defer_depth: self.defer_stack.len(),
        });

        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_header);
        }

        self.builder.set_current_block(bb_header);
        let next_method = Name::new("next");
        let next_local = self.checked_temp(crate::ir::union_of(
            self.hir_facts(),
            [elem_ty.clone(), self.baml_iter_done_ty()],
        ));
        self.emit_virtual_call(
            iter_local,
            &iterator_tn,
            &[],
            &iterable_assoc,
            &next_method,
            body,
            &[],
            &Place::local(next_local),
        )?;
        self.emit_is_type_branch(next_local, self.baml_iter_done_ty(), bb_exit, bb_body)?;

        self.builder.set_current_block(bb_body);
        let Place::Local(elem_local) = self.value_at(Place::local(next_local), elem_ty) else {
            unreachable!("a local's value at a type is a local");
        };
        self.bind_pattern(elem_local, binding, DefinitionSite::Statement(stmt_id))?;

        let body_temp = self.checked_temp(self.expr_ty(body)?);
        self.lower_expr(body, Place::local(body_temp))?;

        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_header);
        }

        self.loop_context = prev_loop;
        self.builder.set_current_block(bb_exit);
        Ok(())
    }

    fn lower_dead_for_loop(
        &mut self,
        stmt_id: AstStmtId,
        binding: AstPatId,
        collection: AstExprId,
        body: AstExprId,
    ) -> Lowered<()> {
        let coll_ty = self.expr_ty(collection)?;
        let coll_local = self.temp(coll_ty);
        self.lower_expr(collection, Place::local(coll_local))?;
        if !self.builder.is_current_terminated() {
            self.builder.unreachable();
        }

        let bb_body = self.builder.create_block();
        let bb_exit = self.builder.create_block();
        let prev_loop = self.loop_context.take();
        self.loop_context = Some(LoopContext {
            break_target: bb_exit,
            continue_target: bb_body,
            defer_depth: self.defer_stack.len(),
        });

        self.builder.set_current_block(bb_body);
        self.declare_dead_pattern_bindings(binding, binding, DefinitionSite::Statement(stmt_id))?;
        let body_ty = self.expr_ty(body)?;
        let body_temp = self.temp(body_ty);
        self.lower_expr(body, Place::local(body_temp))?;
        if !self.builder.is_current_terminated() {
            self.builder.unreachable();
        }

        self.loop_context = prev_loop;
        self.builder.set_current_block(bb_exit);
        Ok(())
    }

    fn declare_dead_pattern_bindings(
        &mut self,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind { name, subpat } => {
                let ty = self.pat_ty(pat_id)?;
                self.declare_binding(root, site, &name, ty)?;
                if let Some(subpat) = subpat {
                    self.declare_dead_pattern_bindings(subpat, root, site)?;
                }
            }
            AstPattern::Class { fields, .. } => {
                for field in fields {
                    self.declare_dead_pattern_bindings(field.pat, root, site)?;
                }
            }
            AstPattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => {
                let rest = rest.and_then(|rest| rest.pat);
                for element in prefix.into_iter().chain(rest).chain(suffix) {
                    self.declare_dead_pattern_bindings(element, root, site)?;
                }
            }
            AstPattern::Tuple(elements) | AstPattern::Or(elements) => {
                for element in elements {
                    self.declare_dead_pattern_bindings(element, root, site)?;
                }
            }
            AstPattern::Wildcard | AstPattern::Type(_) => {}
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    fn new(
        db: &'db dyn crate::Db,
        interner: &'a mut ModuleInterner<'db>,
        func_id: FuncId,
        func_loc: FunctionLoc<'db>,
        tables: crate::inference_provider::InferenceTables<'db>,
        expr_body: AstExprBody,
        source_map: Option<AstSourceMap>,
        opt: crate::OptLevel,
    ) -> Self {
        let file = func_loc.file(db);

        let func_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
        let func_scope_id = baml_compiler2_hir::item_data::function_scope(db, func_loc)
            .expect("every item-tree function has a recorded scope")
            .file_scope_id(db);

        let inference = tables.body();
        let expr_body = with_bare_global_paths(expr_body, inference);

        let pkg_info = file_package(db, file);
        let pkg_id = pkg_info.root;
        let generic_param_bounds: FxHashMap<ParamTy, Vec<baml_type::Interface>> =
            baml_compiler2_hir_ty::lower::function_generic_bounds(db, func_loc)
                .into_iter()
                .map(|(param, conjunction)| {
                    (
                        param,
                        conjunction
                            .iter()
                            .filter_map(|bound| plain_interface_ty(bound).as_interface())
                            .collect(),
                    )
                })
                .collect();

        let pkg_data = package_lowering_data(db, pkg_id);

        let sig = baml_compiler2_hir::signature::function_signature(db, func_loc);
        let arity = sig.params.len();

        LoweringContext {
            db,
            interner,
            builder: MirBuilder::new(InlineCallee::Func(func_id), arity),
            binding_locals: HashMap::new(),
            binding_types: HashMap::new(),
            self_binding: None,
            loop_context: None,
            catch_rethrow_locals: Vec::new(),
            exit_block: BlockId(0),
            tables,
            facts: baml_compiler2_hir_ty::facts::Facts::with_bounds(
                db,
                pkg_id,
                generic_param_bounds,
            ),
            lambda_param_tir_types: FxHashMap::default(),
            match_scrutinee: None,
            tested_pattern_values: HashMap::new(),
            evaluated: HashMap::new(),
            atomic_pattern_test: false,
            testing_caught_error: false,
            current_scope: func_scope_id,
            current_metadata_scope: MetadataScope::Body(func_scope_id),
            inference,
            body: expr_body,
            source_map,
            file,
            func_loc: Some(func_loc),
            let_loc: None,
            source_param_scope: Some(func_scope_id),
            scope_func_name: Some(func_data.name.clone()),
            pending_lambdas: Vec::new(),
            scoped_type_binding_params: Vec::new(),
            capture_indices: None,
            transitive_captures_needed: Vec::new(),
            tagged_body_param_bindings: HashMap::new(),
            resolved_aliases: &pkg_data.resolved_aliases,
            interface_method_names: &pkg_data.interface_method_names,
            defer_stack: Vec::new(),
            synthetic_ordinals: SyntheticOrdinals::default(),
            chain_null_exits: Vec::new(),
            opt,
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn new_for_let(
        db: &'db dyn crate::Db,
        interner: &'a mut ModuleInterner<'db>,
        func_id: FuncId,
        let_loc: LetLoc<'db>,
        tables: crate::inference_provider::InferenceTables<'db>,
        expr_body: AstExprBody,
        source_map: Option<AstSourceMap>,
        opt: crate::OptLevel,
    ) -> Self {
        let file = let_loc.file(db);

        let let_name = baml_compiler2_hir::item_data::let_data(db, let_loc)
            .name
            .clone();
        let let_scope_id = baml_compiler2_hir::item_data::let_scope(db, let_loc)
            .expect("every item-tree let has a recorded scope")
            .file_scope_id(db);

        let inference = tables.body();
        let expr_body = with_bare_global_paths(expr_body, inference);

        let pkg_id = file_package(db, file).root;
        let pkg_data = package_lowering_data(db, pkg_id);

        LoweringContext {
            db,
            interner,
            builder: MirBuilder::new(InlineCallee::Func(func_id), 0),
            binding_locals: HashMap::new(),
            binding_types: HashMap::new(),
            self_binding: None,
            loop_context: None,
            catch_rethrow_locals: Vec::new(),
            exit_block: BlockId(0),
            tables,
            facts: baml_compiler2_hir_ty::facts::Facts::new(db, pkg_id),
            lambda_param_tir_types: FxHashMap::default(),
            match_scrutinee: None,
            tested_pattern_values: HashMap::new(),
            evaluated: HashMap::new(),
            atomic_pattern_test: false,
            testing_caught_error: false,
            current_scope: let_scope_id,
            current_metadata_scope: MetadataScope::Body(let_scope_id),
            inference,
            body: expr_body,
            source_map,
            file,
            func_loc: None,
            let_loc: Some(let_loc),
            source_param_scope: None,
            scope_func_name: Some(let_name),
            resolved_aliases: &pkg_data.resolved_aliases,
            interface_method_names: &pkg_data.interface_method_names,
            defer_stack: Vec::new(),
            synthetic_ordinals: SyntheticOrdinals::default(),
            pending_lambdas: Vec::new(),
            scoped_type_binding_params: Vec::new(),
            capture_indices: None,
            transitive_captures_needed: Vec::new(),
            tagged_body_param_bindings: HashMap::new(),
            chain_null_exits: Vec::new(),
            opt,
        }
    }

    fn scope_is_descendant_or_self(
        index: &baml_compiler2_hir::semantic_index::FileSemanticIndex<'_>,
        scope_id: FileScopeId,
        ancestor_id: FileScopeId,
    ) -> bool {
        let mut current = Some(scope_id);
        while let Some(id) = current {
            if id == ancestor_id {
                return true;
            }
            current = index.scopes[id.index() as usize].parent;
        }
        false
    }

    fn binding_id_for_pattern_site_name(
        &self,
        pattern: AstPatId,
        site: DefinitionSite,
        name: &Name,
    ) -> Option<BindingId> {
        let index = file_semantic_index(self.db, self.file);
        let pattern_span = self
            .source_map
            .as_ref()
            .map(|source_map| source_map.pattern_span(pattern));

        for (scope_idx, bindings) in index.scope_bindings.iter().enumerate() {
            let scope_id = FileScopeId::new(u32::try_from(scope_idx).expect("scope id overflow"));
            if !Self::scope_is_descendant_or_self(index, scope_id, self.current_scope) {
                continue;
            }
            for (binding_idx, binding) in bindings.bindings.iter().enumerate() {
                let pattern_matches_name_range = pattern_span.is_none_or(|span| {
                    span == binding.name_range
                        || (span.start() <= binding.name_range.start()
                            && binding.name_range.end() <= span.end())
                });
                if binding.site == site
                    && binding.pattern == pattern
                    && binding.name == *name
                    && pattern_matches_name_range
                {
                    return Some(BindingId::local(scope_id, binding_idx));
                }
            }
        }
        None
    }

    fn binding_is_captured(&self, binding: BindingId) -> bool {
        let index = file_semantic_index(self.db, self.file);
        index
            .scope_bindings
            .get(binding.scope.index() as usize)
            .is_some_and(|scope| scope.captured_bindings.contains(&binding))
    }

    fn value_place(&self, local: Local) -> Place {
        if self.builder.local_decl(local).is_captured {
            Place::Deref(CellId::Local(local))
        } else {
            Place::Local(local)
        }
    }

    fn self_local(&self) -> Option<Local> {
        self.binding_locals.get(&self.self_binding?).copied()
    }

    fn pattern_binding_is_captured(
        &self,
        pattern: AstPatId,
        site: DefinitionSite,
        name: &Name,
    ) -> bool {
        self.binding_id_for_pattern_site_name(pattern, site, name)
            .is_some_and(|binding_id| self.binding_is_captured(binding_id))
    }

    fn binding_id_for_statement_name(
        &self,
        stmt_id: AstStmtId,
        pattern: AstPatId,
        name: &Name,
    ) -> Option<BindingId> {
        self.binding_id_for_pattern_site_name(pattern, DefinitionSite::Statement(stmt_id), name)
    }

    fn captured_locals_of_statement(&self, stmt: AstStmtId) -> Vec<Local> {
        let AstStmt::Let { pattern, .. } = self.body.stmts[stmt] else {
            return Vec::new();
        };
        self.body.patterns[pattern]
            .bound_names(&self.body.patterns)
            .into_iter()
            .filter_map(|name| self.binding_id_for_statement_name(stmt, pattern, name))
            .filter_map(|binding_id| self.binding_locals.get(&binding_id).copied())
            .filter(|&local| self.builder.local_decl(local).is_captured)
            .collect()
    }

    fn recell_per_iteration(&mut self, locals: &[Local]) {
        for &local in locals {
            self.builder.recell_with_current_value(local);
        }
    }

    fn declare_binding(
        &mut self,
        pattern: AstPatId,
        site: DefinitionSite,
        name: &Name,
        ty: RuntimeTy,
    ) -> Lowered<Local> {
        let binding_id = self
            .binding_id_for_pattern_site_name(pattern, site, name)
            .ok_or_else(|| {
                self.internal_error_here(&format!(
                    "no HIR binding for `{name}` at {site:?} within scope {:?}",
                    self.current_scope
                ))
            })?;
        let local = if self.binding_is_captured(binding_id) {
            self.declare_captured_local(Some(name.clone()), ty)
        } else {
            self.declare_local(Some(name.clone()), ty)
        };
        self.record_binding(binding_id, local);
        Ok(local)
    }

    fn declare_parameter(&mut self, param_idx: usize, name: &Name, ty: RuntimeTy) -> Local {
        let binding_id = BindingId::parameter(self.current_scope, param_idx);
        let local = if self.binding_is_captured(binding_id) {
            self.declare_captured_local(Some(name.clone()), ty)
        } else {
            self.declare_local(Some(name.clone()), ty)
        };
        self.record_binding(binding_id, local);
        local
    }

    fn bind_existing_local(
        &mut self,
        pattern: AstPatId,
        site: DefinitionSite,
        name: &Name,
        local: Local,
    ) -> Lowered<()> {
        let binding_id = self
            .binding_id_for_pattern_site_name(pattern, site, name)
            .ok_or_else(|| {
                self.internal_error_here(&format!(
                    "no HIR binding for `{name}` at {site:?} within scope {:?}",
                    self.current_scope
                ))
            })?;
        if self.binding_is_captured(binding_id) {
            return Err(self.internal_error_here(&format!(
                "`{name}` is captured; it needs its own local from `declare_binding`"
            )));
        }
        self.record_binding(binding_id, local);
        Ok(())
    }

    fn path_resolution(&self, expr_id: AstExprId) -> Option<PathResolution> {
        let index = file_semantic_index(self.db, self.file);
        index.path_resolution(self.expr_metadata_key(expr_id))
    }

    fn hir_binding_id_for_path(&self, expr_id: AstExprId) -> Option<BindingId> {
        match self.path_resolution(expr_id)? {
            PathResolution::Local(binding_id) => Some(binding_id),
            PathResolution::Item(_) => None,
        }
    }

    fn binding_id_for_path(&self, expr_id: AstExprId, name: &Name) -> Option<BindingId> {
        if self.tir_global_root(expr_id).is_some() {
            return None;
        }
        let hir_binding = self.hir_binding_id_for_path(expr_id);
        let Some(&tagged_binding) = self.tagged_body_param_bindings.get(name) else {
            return hir_binding;
        };
        let Some(hir_binding) = hir_binding else {
            return Some(tagged_binding);
        };

        let index = file_semantic_index(self.db, self.file);
        if index
            .ancestor_scopes(hir_binding.scope)
            .contains(&tagged_binding.scope)
        {
            Some(hir_binding)
        } else {
            Some(tagged_binding)
        }
    }

    fn local_for_path(&self, expr_id: AstExprId, name: &Name) -> Option<Local> {
        let binding_id = self.binding_id_for_path(expr_id, name)?;
        self.binding_locals.get(&binding_id).copied()
    }

    fn root_at_read_type(&mut self, expr_id: AstExprId, root: Place) -> Place {
        let (Place::Local(local) | Place::Deref(CellId::Local(local))) = root else {
            return root;
        };
        let Some(read_ty) = self.path_root_ty(expr_id) else {
            return root;
        };
        if matches!(read_ty, RuntimeTy::Unknown) || read_ty == self.local_decl_ty(local) {
            return root;
        }
        self.value_at(root, read_ty)
    }

    fn place_for_path(&mut self, expr_id: AstExprId, name: &Name) -> Option<Place> {
        let binding_id = self.binding_id_for_path(expr_id, name)?;
        if let Some(&local) = self.binding_locals.get(&binding_id) {
            return Some(self.value_place(local));
        }
        if let Some(capture) = self
            .capture_indices
            .as_ref()
            .and_then(|captures| captures.get(&binding_id).copied())
        {
            return Some(Place::Deref(CellId::Capture(capture)));
        }
        if self.tagged_body_param_bindings.get(name) == Some(&binding_id) {
            let capture = self.ensure_transitive_capture(binding_id);
            return Some(Place::Deref(CellId::Capture(capture)));
        }
        None
    }

    fn record_binding(&mut self, binding: BindingId, local: Local) {
        self.binding_locals.insert(binding, local);
        self.binding_types
            .insert(binding, self.local_decl_ty(local));
    }

    fn declare_capture(&mut self, index: usize, binding: BindingId) {
        let ty = self
            .binding_types
            .get(&binding)
            .map(|ty| self.interner.intern_runtime_ty(ty));
        self.builder.declare_capture(index, ty);
    }

    fn ensure_transitive_capture(&mut self, binding_id: BindingId) -> usize {
        if let Some(idx) = self
            .capture_indices
            .as_ref()
            .and_then(|m| m.get(&binding_id).copied())
        {
            return idx;
        }
        let idx = {
            let ci = self.capture_indices.get_or_insert_with(HashMap::new);
            let idx = ci.len();
            ci.insert(binding_id, idx);
            idx
        };
        self.declare_capture(idx, binding_id);
        self.transitive_captures_needed.push(binding_id);
        idx
    }

    fn replay_defers_to_depth(&mut self, defer_depth: usize) -> Lowered<()> {
        let defers: Vec<ArmedDefer> = self.defer_stack[defer_depth..].to_vec();
        if defers.is_empty() {
            return Ok(());
        }
        let exit_unwind = self.builder.unwind();
        for armed in defers.into_iter().rev() {
            if self.builder.is_current_terminated() {
                break;
            }
            self.builder.transition_unwind(armed.unwind);
            self.lower_shielded_defer_body(armed.body)?;
        }
        self.builder.transition_unwind(exit_unwind);
        Ok(())
    }

    fn lower_shielded_defer_body(&mut self, body: AstExprId) -> Lowered<()> {
        self.shielded(|this| {
            let ty = this.expr_ty(body)?;
            let tmp = this.checked_temp(ty);
            this.lower_expr(body, Place::local(tmp))
        })
    }

    fn shielded<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let shield = self.builder.enter_shield();
        let result = f(self);
        self.builder.leave_shield(shield);
        result
    }

    fn verify_bindings_recorded(
        &self,
        root_scope: FileScopeId,
        unlowered_block: Option<AstExprId>,
    ) {
        let index = file_semantic_index(self.db, self.file);
        let root = &index.scopes[root_scope.index() as usize];
        let scope_kind = |id: FileScopeId| &index.scopes[id.index() as usize].kind;
        let parent = |id: &FileScopeId| index.scopes[id.index() as usize].parent;
        let unlowered_stmts: &[AstStmtId] = match unlowered_block.map(|e| &self.body.exprs[e]) {
            Some(AstExpr::Block { stmts, .. }) => stmts,
            Some(_) => unreachable!("a desugared template body is a block"),
            None => &[],
        };

        for raw_idx in root_scope.index()..root.descendants.end.index() {
            let scope_id = FileScopeId::new(raw_idx);
            let inside_nested_lambda = std::iter::successors(Some(scope_id), parent)
                .take_while(|id| *id != root_scope)
                .any(|id| matches!(scope_kind(id), ScopeKind::Lambda));
            if inside_nested_lambda {
                continue;
            }
            let Some(scope) = index.scope_bindings.get(raw_idx as usize) else {
                continue;
            };
            for (binding_idx, binding) in scope.bindings.iter().enumerate() {
                if let DefinitionSite::Statement(stmt) = binding.site
                    && unlowered_stmts.contains(&stmt)
                {
                    continue;
                }
                assert!(
                    self.binding_locals
                        .contains_key(&BindingId::local(scope_id, binding_idx)),
                    "lowering {} gave no local to `{}` (registered by {:?} in scope {scope_id:?})",
                    self.interner
                        .inline_callee_short_name(self.builder.callee()),
                    binding.name,
                    binding.site,
                );
            }
            if scope_id == root_scope {
                for (name, param_idx) in &scope.params {
                    assert!(
                        self.binding_locals
                            .contains_key(&BindingId::parameter(scope_id, *param_idx)),
                        "lowering {} gave no local to parameter `{name}`",
                        self.interner
                            .inline_callee_short_name(self.builder.callee()),
                    );
                }
            }
        }
    }

    fn expr_metadata_key(&self, expr_id: AstExprId) -> ExprMetadataKey {
        ExprMetadataKey::new(self.current_metadata_scope, expr_id)
    }

    fn pat_metadata_key(&self, pat_id: AstPatId) -> PatMetadataKey {
        (self.current_metadata_scope, pat_id)
    }

    fn tir_expr_type(&self, expr: AstExprId) -> Lowered<&'db Tir2Ty> {
        self.inference
            .type_of_expr
            .get(&expr)
            .map(RuntimeTy::as_ty)
            .ok_or_else(|| self.internal_error("no type recorded for expression", expr))
    }

    fn tir_pat_type(&self, pat: AstPatId) -> Lowered<&'db Tir2Ty> {
        self.inference
            .type_of_pat
            .get(&pat)
            .map(RuntimeTy::as_ty)
            .ok_or_else(|| MirInternalError {
                message: "no type recorded for pattern".to_string(),
                span: self.span_for_pat(pat).or_else(|| {
                    self.builder
                        .current_source_span
                        .and_then(|s| self.interner.resolve_span(s))
                }),
            })
    }

    fn tir_resolution(
        &self,
        expr: AstExprId,
    ) -> Option<&'db crate::inference_provider::MemberResolution<'db>> {
        self.inference.member_resolutions.get(&expr)
    }

    fn virtual_field_view_of(
        resolution: &crate::inference_provider::MemberResolution<'_>,
    ) -> Option<(InterfaceTypeView, u32)> {
        use crate::inference_provider::MemberResolution;
        let MemberResolution::InterfaceVirtualField {
            view, field_index, ..
        } = resolution
        else {
            return None;
        };
        let Tir2Ty::Interface(tn, args, assoc) = view.as_ty() else {
            return None;
        };
        Some(((tn.clone(), args.clone(), assoc.clone()), *field_index))
    }

    fn virtual_method_view_of(
        resolution: &crate::inference_provider::MemberResolution<'_>,
    ) -> Option<InterfaceTypeView> {
        use crate::inference_provider::MemberResolution;
        let MemberResolution::Method {
            callee: MethodCallee::Virtual { view, .. },
            receiver: Receiver::Bound,
        } = resolution
        else {
            return None;
        };
        let Tir2Ty::Interface(tn, args, assoc) = view.as_ty() else {
            return None;
        };
        Some((tn.clone(), args.clone(), assoc.clone()))
    }

    fn tir_virtual_field_view(&self, expr: AstExprId) -> Option<(InterfaceTypeView, u32)> {
        Self::virtual_field_view_of(self.tir_resolution(expr)?)
    }

    fn tir_path_segment_virtual_field_view(
        &self,
        expr: AstExprId,
        seg_idx: usize,
    ) -> Option<(InterfaceTypeView, u32)> {
        let member_index = seg_idx.checked_sub(1)?;
        Self::virtual_field_view_of(self.tir_path_member_resolution(expr, member_index)?)
    }

    fn tir_is_exhaustive_match(&self, expr: AstExprId) -> bool {
        self.inference.is_exhaustive_match(expr)
    }

    fn tir_path(
        &self,
        expr: AstExprId,
    ) -> Option<&'db crate::inference_provider::ResolvedPath<'db>> {
        self.inference.path_resolutions.get(&expr)
    }

    fn tir_path_root_type(&self, expr: AstExprId) -> Option<&'db Tir2Ty> {
        self.tir_path(expr)?
            .segments
            .first()
            .map(|segment| segment.ty.as_ty())
    }

    fn tir_global_root(
        &self,
        expr: AstExprId,
    ) -> Option<crate::inference_provider::GlobalRoot<'db>> {
        self.inference.global_roots.get(&expr).copied()
    }

    fn tir_path_segment_type(&self, expr: AstExprId, seg_idx: usize) -> Option<&'db Tir2Ty> {
        self.tir_path(expr)?
            .segments
            .get(seg_idx)
            .map(|segment| segment.ty.as_ty())
    }

    fn tir_path_member_resolution(
        &self,
        expr: AstExprId,
        member_index: usize,
    ) -> Option<&'db crate::inference_provider::MemberResolution<'db>> {
        self.tir_path(expr)?.member_resolution(member_index)
    }

    fn tir_path_final_resolution(
        &self,
        expr: AstExprId,
    ) -> Option<&'db crate::inference_provider::MemberResolution<'db>> {
        self.tir_path(expr)?.final_member_resolution()
    }

    fn tir_call_plan(&self, expr: AstExprId) -> Option<&'db crate::inference_provider::CallPlan> {
        self.inference.call_plans.get(&expr)
    }

    fn tir_type_binding(
        &self,
        stmt: AstStmtId,
    ) -> Option<&'db crate::inference_provider::ScopedTypeBinding> {
        self.inference.type_bindings.get(&stmt)
    }

    fn tir_truthy_condition(&self, expr: AstExprId) -> bool {
        self.inference.is_truthy_condition(expr)
    }

    fn convert_tir_ty_for_runtime(&self, ty: &Tir2Ty) -> RuntimeTy {
        let erased = Self::runtime_ready_ty(ty.clone());
        self.runtime()
            .convert(&self.resolve_ty_projections(&erased))
    }

    fn runtime_ready_ty(ty: Tir2Ty) -> Tir2Ty {
        match ty {
            Tir2Ty::TypeVar(param) if is_slotless_effect_param(&param) => Tir2Ty::Unknown,
            Tir2Ty::Literal(lit, _freshness) => Tir2Ty::Literal(lit, baml_type::Freshness::Regular),
            Tir2Ty::Class(name, args) => {
                Tir2Ty::Class(name, args.into_iter().map(Self::runtime_ready_ty).collect())
            }
            Tir2Ty::Interface(name, args, bindings) => Tir2Ty::Interface(
                name,
                args.into_iter().map(Self::runtime_ready_ty).collect(),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, Self::runtime_ready_ty(ty)))
                    .collect(),
            ),
            Tir2Ty::List(inner) => Tir2Ty::List(Box::new(Self::runtime_ready_ty(*inner))),
            Tir2Ty::Map { key, value } => Tir2Ty::Map {
                key: Box::new(Self::runtime_ready_ty(*key)),
                value: Box::new(Self::runtime_ready_ty(*value)),
            },
            Tir2Ty::Union(types) => {
                Tir2Ty::Union(types.into_iter().map(Self::runtime_ready_ty).collect())
            }
            Tir2Ty::Tuple(types) => {
                Tir2Ty::Tuple(types.into_iter().map(Self::runtime_ready_ty).collect())
            }
            Tir2Ty::Function {
                params,
                ret,
                throws,
            } => Tir2Ty::Function {
                params: params
                    .into_iter()
                    .map(|param| Tir2FunctionParamTy {
                        name: param.name,
                        ty: Self::runtime_ready_ty(param.ty),
                        mode: param.mode,
                    })
                    .collect(),
                ret: Box::new(Self::runtime_ready_ty(*ret)),
                throws: Box::new(Self::runtime_ready_ty(*throws)),
            },
            Tir2Ty::Future(value, error) => Tir2Ty::Future(
                Box::new(Self::runtime_ready_ty(*value)),
                Box::new(Self::runtime_ready_ty(*error)),
            ),
            Tir2Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => Tir2Ty::AssociatedTypeProjection {
                base: Box::new(Self::runtime_ready_ty(*base)),
                interface: Box::new(interface.map_tys(|ty| Self::runtime_ready_ty(ty.clone()))),
                member,
            },
            other => other,
        }
    }

    fn interface_dispatch_target_for_member(
        &self,
        ty: &Tir2Ty,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        match ty {
            Tir2Ty::TypeAlias(qtn) if !self.resolved_aliases.recursive.contains(qtn) => self
                .resolved_aliases
                .aliases
                .get(qtn)
                .and_then(|target| self.interface_dispatch_target_for_member(target, member)),
            Tir2Ty::GenericTypeAlias(qtn, args) => self
                .resolved_aliases
                .generic_aliases
                .get(qtn)
                .and_then(|(params, body)| {
                    let bindings = baml_type::unify::bind_type_vars(params, args);
                    let target = baml_type::unify::substitute_ty(body, &bindings);
                    self.interface_dispatch_target_for_member(&target, member)
                }),
            Tir2Ty::Interface(..)
            | Tir2Ty::TypeVar(..)
            | Tir2Ty::AssociatedTypeProjection { .. } => self.canonical_dispatch_view(ty, member),
            _ => None,
        }
    }

    fn canonical_dispatch_view(&self, ty: &Tir2Ty, member: &Name) -> Option<InterfaceTypeView> {
        use baml_compiler2_hir_ty::interfaces::{
            Determination, MemberNamespace, determine_member_interface,
        };
        let (determination, _) = determine_member_interface(
            self.db,
            baml_compiler2_hir::file_package::file_package(self.db, self.file).root,
            &self.enclosing_generic_param_bounds(),
            ty,
            None,
            member,
            MemberNamespace::Value,
        );
        match determination {
            Determination::Determined(view) => {
                Some((view.name, view.generics, view.associated_types))
            }
            _ => None,
        }
    }

    fn interface_dispatch_target_for_expr_member(
        &self,
        expr_id: AstExprId,
        member: &Name,
    ) -> Lowered<Option<InterfaceTypeView>> {
        let ty = self.tir_expr_type(expr_id)?;
        Ok(self
            .source_param_interface_view_for_expr(expr_id, member)
            .or_else(|| self.interface_dispatch_target_for_member(ty, member))
            .or_else(|| {
                self.self_typevar_for_expr(expr_id)
                    .and_then(|ty| self.interface_dispatch_target_for_member(&ty, member))
            })
            .or_else(|| self.written_qualifier_interface_view(expr_id, member)))
    }

    fn allows_interface_method_dispatch(&self, access: AstExprId) -> bool {
        use crate::inference_provider::MemberResolution;

        let concrete = |resolution: Option<&MemberResolution<'db>>| {
            matches!(
                resolution,
                Some(MemberResolution::Method {
                    callee: MethodCallee::Concrete { .. },
                    ..
                })
            )
        };
        !concrete(self.tir_path_final_resolution(access))
            && matches!(
                self.tir_resolution(access),
                None | Some(MemberResolution::Method {
                    callee: MethodCallee::Virtual { .. },
                    ..
                })
            )
    }

    fn dispatch_target_for_member_access(
        &self,
        access: AstExprId,
        base: AstExprId,
        member: &Name,
    ) -> Lowered<Option<InterfaceTypeView>> {
        if !self.allows_interface_method_dispatch(access) {
            return Ok(None);
        }
        if let Some(view) = self
            .tir_resolution(access)
            .and_then(Self::virtual_method_view_of)
        {
            return Ok(Some(view));
        }
        let base_ty = self.tir_expr_type(base)?;
        let narrowed = matches!(
            &self.body.exprs[access],
            AstExpr::OptionalMemberAccess { .. }
        )
        .then(|| base_ty.strip_null());

        let view = narrowed.as_ref().and_then(|ty| {
            self.interface_dispatch_target_for_member(ty, member)
                .or_else(|| self.dispatch_target_for_concrete(ty, member))
        });
        Ok(match view {
            Some(view) => Some(view),
            None => self
                .interface_dispatch_target_for_expr_member(base, member)?
                .or_else(|| self.dispatch_target_for_concrete(base_ty, member)),
        })
    }

    fn source_param_interface_view_for_expr(
        &self,
        expr_id: AstExprId,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        let AstExpr::Path(segments) = &self.body.exprs[expr_id] else {
            return None;
        };
        if segments.len() != 1 {
            return None;
        }
        self.source_param_interface_view_for_name_at(expr_id, &segments[0], member)
    }

    fn source_param_interface_view_for_name_at(
        &self,
        expr_id: AstExprId,
        name: &Name,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        let binding_id = self.binding_id_for_path(expr_id, name)?;
        self.source_param_interface_view_for_binding(name, binding_id, member)
    }

    fn source_param_interface_view_for_binding(
        &self,
        name: &Name,
        binding_id: BindingId,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        let ty = self.source_param_tir_ty_for_binding(name, binding_id)?;
        self.interface_dispatch_target_for_member(&ty, member)
    }

    fn source_param_tir_ty_for_binding(
        &self,
        name: &Name,
        binding_id: BindingId,
    ) -> Option<Tir2Ty> {
        let func_loc = self.func_loc?;
        let param_scope = self.source_param_scope?;
        let sig = baml_compiler2_hir::signature::function_signature(self.db, func_loc);
        let (param_idx, param) = sig
            .params
            .iter()
            .enumerate()
            .find(|(_, param)| param.name == *name)?;
        if binding_id != BindingId::parameter(param_scope, param_idx) {
            return None;
        }

        let pkg_info = file_package(self.db, self.file);
        let pkg_id = pkg_info.root;
        let pkg_items = package_items(self.db, pkg_id);
        let generic_params = self.enclosing_generic_params();
        let bindings: FxHashMap<ParamTy, Tir2Ty> = generic_params
            .iter()
            .map(|param| (param.clone(), Tir2Ty::TypeVar(param.clone())))
            .collect();
        let bounds = self.enclosing_generic_param_bounds();
        Some(lower_ty_with_bindings(
            self.db,
            &param.ty,
            pkg_items,
            &pkg_info.namespace_path,
            &bindings,
            &bounds,
        ))
    }

    fn self_typevar_for_expr(&self, expr_id: AstExprId) -> Option<Tir2Ty> {
        let AstExpr::Path(segments) = &self.body.exprs[expr_id] else {
            return None;
        };
        if segments.len() == 1
            && segments[0].as_str() == "self"
            && let Some(self_param) = self
                .enclosing_generic_params()
                .into_iter()
                .find(|param| param.as_str() == "Self")
            && self.facts.bounds().contains_key(&self_param)
        {
            Some(Tir2Ty::TypeVar(self_param))
        } else {
            None
        }
    }

    fn try_lower_interface_item_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<bool> {
        use crate::inference_provider::MemberResolution;
        let Some(MemberResolution::Method {
            callee: item,
            receiver: Receiver::Unbound,
        }) = self.tir_resolution(callee).cloned()
        else {
            return Ok(false);
        };
        match item {
            MethodCallee::Virtual {
                interface, method, ..
            } => {
                let Some(shape) = self.interface_method_shape(interface, &method) else {
                    return Err(self.internal_error(
                        &format!(
                            "a call resolved to the interface method \
                             `{method}`, which its interface does not declare"
                        ),
                        expr_id,
                    ));
                };
                if let Some(self_arg) = shape.dispatch_param {
                    let Some(plan) = self.tir_call_plan(expr_id).cloned() else {
                        return Err(self.internal_error(
                            &format!(
                                "a call resolved to the interface \
                                 method `{method}` has no call plan"
                            ),
                            expr_id,
                        ));
                    };
                    if plan.type_args.len() != shape.frame_len {
                        return Err(self.internal_error(
                            &format!(
                                "the call plan of the interface method \
                                 `{method}` instantiates {} frame slot(s), but its frame `[Self] \
                                 ++ interface generics ++ own generics` has {}",
                                plan.type_args.len(),
                                shape.frame_len,
                            ),
                            expr_id,
                        ));
                    }
                    let iface_args = plain_tys(&plan.type_args[1..=shape.interface_generics]);
                    let iface_tn = self.interface_type_name(interface);
                    return self.emit_item_call_dispatched(
                        expr_id,
                        args,
                        dest,
                        &iface_tn,
                        &iface_args,
                        &method,
                        self_arg,
                    );
                }
                let Some(rvalue) = self.virtual_function_rvalue(expr_id, interface, &method) else {
                    return Err(self.internal_error(
                        &format!(
                            "a call resolved to the interface method \
                             `{method}` has no resolvable frame"
                        ),
                        expr_id,
                    ));
                };
                self.emit_item_call_type_keyed(expr_id, callee, args, dest, rvalue)?;
                Ok(true)
            }
            MethodCallee::Concrete {
                func,
                frame_type_args,
                ..
            } => {
                let mut type_args = self.emit_frame_type_arg_ops(&plain_tys(&frame_type_args));
                type_args.extend(self.lower_call_type_args(expr_id, None));
                self.emit_resolved_call(expr_id, func, type_args, args, dest)?;
                Ok(true)
            }
            MethodCallee::Inherent(_) => Ok(false),
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_item_call_dispatched(
        &mut self,
        expr_id: AstExprId,
        args: &[AstExprId],
        dest: &Place,
        iface_tn: &DeclName,
        iface_args: &[Tir2Ty],
        method: &Name,
        self_arg: usize,
    ) -> Lowered<bool> {
        let arg_operands = self.lower_call_arg_operands(expr_id, args)?;
        if self_arg >= arg_operands.len() {
            return Err(self.internal_error(
                &format!(
                    "interface item call dispatches on argument {self_arg} but lowered only {} \
                     argument(s)",
                    arg_operands.len()
                ),
                expr_id,
            ));
        }
        self.emit_virtual_call_with_value_operands(
            self_arg,
            arg_operands,
            iface_tn,
            iface_args,
            &[],
            method,
            expr_id,
            dest,
        )
    }

    fn emit_item_call_type_keyed(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: &Place,
        rvalue: Rvalue,
    ) -> Lowered<()> {
        let direct = match &rvalue {
            Rvalue::Use(Operand::Constant(Constant::GenericFunction { func, type_args })) => {
                Some((*func, type_args.clone()))
            }
            Rvalue::Use(Operand::Constant(Constant::Function(func))) => Some((*func, Vec::new())),
            _ => None,
        };
        if let Some((func_id, type_args)) = direct
            && let Some(func) = self.interner.resolve_function_ref(func_id)
        {
            let type_args = type_args
                .into_iter()
                .map(|ty| {
                    let local = self.temp(RuntimeTy::Type);
                    self.builder.assign(
                        Place::local(local),
                        Rvalue::LoadType {
                            template: crate::TyTemplate::from(ty),
                            scoped_ty: None,
                        },
                    );
                    Operand::Copy(Place::local(local))
                })
                .collect();
            return self.emit_resolved_call(expr_id, func, type_args, args, dest);
        }
        let arg_operands = self.lower_call_arg_operands(expr_id, args)?;
        let callable = self.checked_temp(self.expr_ty(callee)?);
        self.builder.assign(Place::local(callable), rvalue);
        self.emit_resolved_indirect_call(
            Operand::Copy(Place::local(callable)),
            arg_operands,
            expr_id,
            dest,
        )?;
        Ok(())
    }

    fn lower_type_keyed_item_reference(
        &mut self,
        expr_id: AstExprId,
        callee: &MethodCallee<'db>,
        dest: Place,
    ) -> Lowered<()> {
        let rvalue = match callee {
            MethodCallee::Virtual {
                interface, method, ..
            } => {
                let (interface, method) = (*interface, method.clone());
                self.virtual_function_rvalue(expr_id, interface, &method)
            }
            MethodCallee::Concrete {
                func,
                frame_type_args,
                ..
            } => {
                let templates: Vec<crate::TyTemplate> = self
                    .resolved_frame_templates(expr_id, *func, &plain_tys(frame_type_args))?
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect();
                Some(resolved_function_value(self.interner, *func, templates))
            }
            MethodCallee::Inherent(_) => {
                unreachable!("an inherent method is not an interface item")
            }
        };
        let rvalue = rvalue.ok_or_else(|| {
            self.internal_error(
                "interface method reference has no resolvable frame",
                expr_id,
            )
        })?;
        self.builder.assign(dest, rvalue);
        Ok(())
    }

    fn interface_type_name(&self, interface: InterfaceRef<'db>) -> DeclName {
        match interface {
            DeclRef::Source(iface_loc) => qualify_def(
                self.db,
                Definition::Interface(iface_loc),
                &baml_compiler2_hir::item_data::interface_data(self.db, iface_loc).name,
            ),
            DeclRef::External(interface) => interface.head(self.db).clone(),
        }
    }

    fn interface_ref_of_type_name(&self, name: &DeclName) -> Option<InterfaceRef<'db>> {
        layout::interface_ref_of(self.db, name)
    }

    fn callee_takes_self(&self, callee: &MethodCallee<'db>) -> Lowered<bool> {
        match callee {
            MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => {
                Ok(callable_takes_self(self.db, *func))
            }
            MethodCallee::Virtual {
                interface, method, ..
            } => self
                .virtual_slot_takes_self(*interface, method)
                .ok_or_else(|| {
                    self.internal_error_here(&format!(
                        "a call resolved to the virtual slot `{method}`, which its interface \
                         does not declare"
                    ))
                }),
        }
    }

    fn resolution_is_method_call(
        &self,
        resolution: &crate::inference_provider::MemberResolution<'db>,
    ) -> bool {
        use crate::inference_provider::MemberResolution;
        match resolution {
            MemberResolution::Method { callee, .. } => match callee {
                MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => match func {
                    DeclRef::Source(_) => true,
                    DeclRef::External(function) => {
                        callable_takes_self(self.db, DeclRef::External(*function))
                    }
                },
                MethodCallee::Virtual {
                    interface, method, ..
                } => match interface {
                    DeclRef::Source(_) => true,
                    DeclRef::External(interface) => {
                        self.virtual_slot_takes_self(DeclRef::External(*interface), method)
                            == Some(true)
                    }
                },
            },
            MemberResolution::Free { .. }
            | MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::InterfaceVirtualField { .. } => false,
        }
    }

    fn virtual_slot_takes_self(&self, interface: InterfaceRef<'db>, method: &Name) -> Option<bool> {
        self.interface_method_shape(interface, method)
            .map(|shape| shape.takes_self)
    }

    fn interface_item_slots(
        &self,
        expr_id: AstExprId,
        shape: &InterfaceMethodShape,
    ) -> Option<(Vec<Tir2Ty>, Vec<TyTemplate>)> {
        let plan = self.tir_call_plan(expr_id).cloned()?;
        if plan.type_args.len() != shape.frame_len {
            return None;
        }
        let prefix = plain_tys(&plan.type_args[..shape.own_start]);
        let generic_params = self.enclosing_generic_params();
        let own = if plan.slots.is_empty() {
            plan.type_args[shape.own_start..]
                .iter()
                .map(|ty| self.ty_to_template(ty.as_ty(), &generic_params))
                .collect()
        } else {
            plan.slots
                .iter()
                .map(|slot| self.ty_to_template(slot.emission_ty.as_ty(), &generic_params))
                .collect()
        };
        Some((prefix, own))
    }

    fn virtual_function_rvalue(
        &mut self,
        expr_id: AstExprId,
        interface: InterfaceRef<'db>,
        method: &Name,
    ) -> Option<Rvalue> {
        let shape = self.interface_method_shape(interface, method)?;
        let iface_tn = self.interface_type_name(interface);
        let (prefix, own) = self.interface_item_slots(expr_id, &shape)?;
        let generic_params = self.enclosing_generic_params();
        if let crate::dispatch::Decision::Direct(resolved) = crate::dispatch::decide(
            self.db,
            &generic_params,
            &Tir2Ty::from(self.runtime().convert(&prefix[0])),
            &iface_tn,
            &prefix[1..=shape.interface_generics],
            method,
        ) {
            let decl_templates: Vec<TyTemplate> = resolved
                .frame
                .iter()
                .map(|ty| self.ty_to_template(ty, &generic_params))
                .chain(own)
                .collect();
            let templates: Vec<crate::TyTemplate> = decl_templates
                .iter()
                .map(|t| self.intern_template(t))
                .collect();
            return Some(resolved_function_value(
                self.interner,
                resolved.func,
                templates,
            ));
        }
        let own_ops = own
            .into_iter()
            .map(|template| {
                let bcu_tmpl = self.intern_template(&template);
                let temp = self.temp(RuntimeTy::type_type());
                self.builder.assign(
                    Place::local(temp),
                    Rvalue::LoadType {
                        template: bcu_tmpl,
                        scoped_ty: None,
                    },
                );
                Operand::Copy(Place::local(temp))
            })
            .collect();
        let to_template = |this: &Self, ty: &Tir2Ty| this.ty_to_template(ty, &generic_params);
        let iface_template = TyTemplateInterface {
            name: iface_tn,
            generics: prefix[1..=shape.interface_generics]
                .iter()
                .map(|ty| to_template(self, ty))
                .collect(),
            associated_types: Box::new([]),
        };
        let self_ty = to_template(self, &prefix[0]);
        let bcu_self_ty = self.intern_template(&self_ty);
        let bcu_iface = self.intern_iface_template(&iface_template);
        Some(Rvalue::MakeVirtualFunction {
            self_ty: bcu_self_ty,
            iface: bcu_iface,
            method: method.to_string(),
            type_args: own_ops,
        })
    }

    fn call_argument_layout(
        &self,
        expr_id: AstExprId,
        value_count: usize,
    ) -> Lowered<Option<baml_type::CallLayout>> {
        let value_count = value_count - usize::from(self.call_trace_arg(expr_id).is_some());
        let Some(plan) = self.tir_call_plan(expr_id) else {
            return Ok(None);
        };
        let mut layout = plan.argument_layout.clone();
        match value_count.checked_sub(layout.len()) {
            Some(0) => {}
            Some(1) => layout.0.insert(0, None),
            _ => {
                return Err(self.internal_error(
                    &format!(
                        "lowered a call whose {value_count} operand(s) do not match its {} \
                         checked parameter slot(s)",
                        layout.len(),
                    ),
                    expr_id,
                ));
            }
        }
        Ok(Some(layout))
    }

    fn emit_resolved_indirect_call(
        &mut self,
        callee_op: Operand,
        arg_operands: Vec<Operand>,
        expr_id: AstExprId,
        dest: &Place,
    ) -> Lowered<()> {
        let argument_layout = self.call_argument_layout(expr_id, arg_operands.len())?;
        let target = self.builder.create_block();
        let (call_dest, projection) =
            self.call_result_place(dest.clone(), |this| this.expr_ty(expr_id))?;
        self.emit_call(
            callee_op,
            arg_operands,
            0,
            argument_layout,
            self.call_trace_arg(expr_id).is_some(),
            call_dest.clone(),
            target,
        )?;
        self.builder.set_current_block(target);
        self.store_call_result(call_dest, projection);
        Ok(())
    }

    fn written_qualifier_interface_view(
        &self,
        expr_id: AstExprId,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        let (AstExpr::Upcast { target, .. }
        | AstExpr::QualifiedPath {
            interface: target, ..
        }) = &self.body.exprs[expr_id]
        else {
            return None;
        };
        let pkg_info = baml_compiler2_hir::file_package::file_package(self.db, self.file);
        let pkg_items = baml_compiler2_hir::package::package_items(self.db, pkg_info.root);
        let generic_params = self.enclosing_generic_params();
        let generic_param_bounds = self.enclosing_generic_param_bounds();
        let target_ty = lower_expr_in_scope(
            self.db,
            target,
            pkg_items,
            &pkg_info.namespace_path,
            &generic_params,
            &generic_param_bounds,
            None,
        );
        self.interface_dispatch_target_for_member(&target_ty, member)
    }

    fn class_dispatch_target_for_tir_ty(&self, ty: &Tir2Ty) -> Option<(DeclName, Vec<RuntimeTy>)> {
        match ty {
            Tir2Ty::Class(qtn, type_args) => Some((
                qtn.clone(),
                type_args
                    .iter()
                    .map(|arg| self.convert_tir_ty_for_runtime(arg))
                    .collect(),
            )),
            Tir2Ty::AssociatedTypeProjection { .. } => {
                let resolved = self.resolve_ty_projections(ty);
                if &resolved != ty {
                    return self.class_dispatch_target_for_tir_ty(&resolved);
                }
                None
            }
            Tir2Ty::TypeVar(..) => None,
            _ => None,
        }
    }

    fn l1_impl_views_for_recv(
        &self,
        recv: &Tir2Ty,
        target_tn: &DeclName,
    ) -> Vec<InterfaceTypeView> {
        let recv = widen_literal_bases(recv);
        baml_compiler2_hir_ty::impls::impl_views_for_type(
            self.db,
            baml_compiler2_hir::file_package::file_package(self.db, self.file).root,
            &recv,
            |name| {
                self.interface_closure_type_name_views(name, &[], &[])
                    .is_some_and(|views| views.iter().any(|(tn, _, _)| tn == target_tn))
            },
        )
        .into_iter()
        .map(|view| {
            (
                view.name.clone(),
                view.generics
                    .iter()
                    .map(|ty| self.resolve_ty_projections(ty))
                    .collect(),
                view.associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), self.resolve_ty_projections(ty)))
                    .collect(),
            )
        })
        .collect()
    }

    fn dispatch_target_for_concrete(
        &self,
        recv_ty: &Tir2Ty,
        method: &Name,
    ) -> Option<InterfaceTypeView> {
        let recv_ty = &widen_literal_bases(recv_ty);
        if let Tir2Ty::Tuple(_) = recv_ty {
            let compare = self.baml_decl("ops", "Compare");
            return self
                .interface_ref_of_type_name(&compare)
                .and_then(|interface| self.interface_method_shape(interface, method))
                .map(|_| (compare, Box::default(), Box::default()));
        }
        if !matches!(
            recv_ty,
            Tir2Ty::Class(..)
                | Tir2Ty::Enum(..)
                | Tir2Ty::EnumVariant(..)
                | Tir2Ty::TypeAlias(..)
                | Tir2Ty::GenericTypeAlias(..)
                | Tir2Ty::Unknown
                | Tir2Ty::Function { .. }
                | Tir2Ty::Int
                | Tir2Ty::Bigint
                | Tir2Ty::Float
                | Tir2Ty::String
                | Tir2Ty::Bool
                | Tir2Ty::Null
                | Tir2Ty::Uint8Array
                | Tir2Ty::Type
                | Tir2Ty::List(..)
                | Tir2Ty::Map { .. }
                | Tir2Ty::Future(..)
                | Tir2Ty::Resource
                | Tir2Ty::PromptAst
        ) {
            return None;
        }
        if !self.interface_method_names.contains(method) {
            return None;
        }
        self.canonical_dispatch_view(recv_ty, method)
    }

    fn mir_interface_declares_method(&self, iface_qtn: &DeclName, method: &Name) -> bool {
        let Some(root) = layout::interface_ref_of(self.db, iface_qtn) else {
            return false;
        };
        layout::interface_requires_closure(self.db, root)
            .into_iter()
            .any(|interface| {
                layout::interface_member(self.db, interface, method) == Some(DeclaredMember::Method)
            })
    }

    fn is_interface_type_name(&self, tn: &DeclName) -> bool {
        self.interface_ref_of_type_name(tn).is_some()
    }

    fn interface_declares(&self, iface_tn: &DeclName, member: &Name) -> Option<DeclaredMember> {
        self.decl_interface_declares(iface_tn, member)
    }

    fn decl_interface_declares(
        &self,
        iface_decl: &DeclName,
        member: &Name,
    ) -> Option<DeclaredMember> {
        let interface = layout::interface_ref_of(self.db, iface_decl)?;
        layout::interface_member(self.db, interface, member)
    }

    fn resolve_interface_member(&self, view: &InterfaceTypeView, member: &Name) -> InterfaceMember {
        let found = |declaring: InterfaceTypeView, declared| match declared {
            DeclaredMember::Method => InterfaceMember::Method { declaring },
            DeclaredMember::Field { index } => InterfaceMember::Field { declaring, index },
        };
        if let Some(declared) = self.interface_declares(&view.0, member) {
            return found(view.clone(), declared);
        }
        self.interface_closure_type_name_views(&view.0, &view.1, &view.2)
            .and_then(|views| {
                views.into_iter().find_map(|v| {
                    let declared = self.interface_declares(&v.0, member)?;
                    Some(found(v, declared))
                })
            })
            .unwrap_or(InterfaceMember::Undeclared)
    }

    fn dispatch_view_for_call(
        &self,
        view: &InterfaceTypeView,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        match self.resolve_interface_member(view, member) {
            InterfaceMember::Method { declaring } => Some(declaring),
            InterfaceMember::Field { .. } | InterfaceMember::Undeclared => None,
        }
    }

    fn interface_view_declaring_method(
        &self,
        view: &InterfaceTypeView,
        method: &Name,
    ) -> InterfaceTypeView {
        match self.resolve_interface_member(view, method) {
            InterfaceMember::Method { declaring } => declaring,
            InterfaceMember::Field { .. } | InterfaceMember::Undeclared => view.clone(),
        }
    }

    fn expr_ty(&self, expr_id: AstExprId) -> Lowered<RuntimeTy> {
        self.tir_expr_type(expr_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    fn class_type_arg_templates(&self, expr_id: AstExprId) -> Lowered<Vec<TyTemplate>> {
        let generic_params = self.enclosing_generic_params();
        Ok(match self.tir_expr_type(expr_id)? {
            Tir2Ty::Class(_, type_args) => type_args
                .iter()
                .map(|t| self.ty_to_template(t, &generic_params))
                .collect(),
            _ => vec![],
        })
    }

    fn array_element_template(&self, expr_id: AstExprId) -> Lowered<TyTemplate> {
        let generic_params = self.enclosing_generic_params();
        match self.tir_expr_type(expr_id)? {
            Tir2Ty::List(elem) => Ok(self.ty_to_template(elem, &generic_params)),
            _ => Err(self.internal_error("the checker typed an array literal as no list", expr_id)),
        }
    }

    fn tuple_element_templates(
        &self,
        expr_id: AstExprId,
        arity: usize,
    ) -> Lowered<Vec<TyTemplate>> {
        let generic_params = self.enclosing_generic_params();
        match self.tir_expr_type(expr_id)? {
            Tir2Ty::Tuple(slots) if slots.len() == arity => Ok(slots
                .iter()
                .map(|slot| self.ty_to_template(slot, &generic_params))
                .collect()),
            _ => Err(self.internal_error(
                "the checker typed a tuple literal as no tuple of its arity",
                expr_id,
            )),
        }
    }

    fn map_kv_templates(&self, expr_id: AstExprId) -> Lowered<(TyTemplate, TyTemplate)> {
        let generic_params = self.enclosing_generic_params();
        match self.tir_expr_type(expr_id)? {
            Tir2Ty::Map { key, value, .. } => Ok((
                self.ty_to_template(key, &generic_params),
                self.ty_to_template(value, &generic_params),
            )),
            _ => Err(self.internal_error("the checker typed a map literal as no map", expr_id)),
        }
    }

    fn object_class_type_arg_templates(&mut self, expr_id: AstExprId) -> Lowered<Vec<TyTemplate>> {
        if let Some(plan) = self.tir_call_plan(expr_id).cloned()
            && !plan.slots.is_empty()
        {
            let generic_params = self.enclosing_generic_params();
            return Ok(plan
                .slots
                .iter()
                .map(|slot| self.ty_to_template(slot.emission_ty.as_ty(), &generic_params))
                .collect());
        }
        self.class_type_arg_templates(expr_id)
    }

    fn pat_ty(&self, pat_id: AstPatId) -> Lowered<RuntimeTy> {
        self.tir_pat_type(pat_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    fn path_root_ty(&self, expr_id: AstExprId) -> Option<RuntimeTy> {
        self.tir_path_root_type(expr_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    fn top_level_let_at(
        &self,
        expr_id: AstExprId,
    ) -> Option<baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>> {
        self.tir_global_root(expr_id).map(|root| root.binding)
    }

    fn path_root_is_top_level_let(&self, expr_id: AstExprId) -> bool {
        self.top_level_let_at(expr_id).is_some()
    }

    fn load_top_level_let_root(&mut self, expr_id: AstExprId) -> Lowered<Option<Local>> {
        let Some(global) = self.top_level_let_at(expr_id) else {
            return Ok(None);
        };
        let root_ty = self
            .path_root_ty(expr_id)
            .or_else(|| {
                let segments = self.tir_global_root(expr_id)?.segments;
                self.path_segment_ty(expr_id, segments.checked_sub(1)?)
            })
            .ok_or_else(|| {
                self.internal_error("the checker recorded no type for a global's path", expr_id)
            })?;
        let root_local = self.checked_temp(root_ty.clone());
        let global_id = self.interner.intern_global(global);
        self.assign_constant(Place::local(root_local), Constant::GlobalItem(global_id));
        let materialized = self.checked_temp(root_ty);
        self.assign_operand(
            Place::local(materialized),
            Operand::Copy(Place::local(root_local)),
        );
        Ok(Some(materialized))
    }

    #[allow(dead_code)]
    fn path_segment_ty(&self, expr_id: AstExprId, seg_idx: usize) -> Option<RuntimeTy> {
        self.tir_path_segment_type(expr_id, seg_idx)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    fn span_for_expr(&self, expr_id: AstExprId) -> Option<baml_base::Span> {
        let sm = self.source_map.as_ref()?;
        let range = sm.expr_span(expr_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }

    fn span_for_pat(&self, pat_id: AstPatId) -> Option<baml_base::Span> {
        let sm = self.source_map.as_ref()?;
        let range = sm.pattern_span(pat_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }

    fn span_for_stmt(&self, stmt_id: AstStmtId) -> Option<baml_base::Span> {
        let sm = self.source_map.as_ref()?;
        let range = sm.stmt_span(stmt_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn lower_function_body(&mut self) -> Lowered<MirFunction> {
        let func_loc = self
            .func_loc
            .expect("lower_function_body called on non-function LoweringContext");
        let signature = baml_compiler2_hir_ty::lower::function_signature(self.db, func_loc);

        let ret_ty = self.convert_tir_ty_for_runtime(&signature.ret);
        let ret = self.declare_local(Some(Name::new("_0")), ret_ty);

        let func_data = baml_compiler2_hir::item_data::function_data(self.db, func_loc);
        let func_span = baml_compiler2_hir::item_data::function_source_map(self.db, func_loc).span;
        if let Some(bcu_span) = self
            .interner
            .intern_span(baml_base::Span::new(self.file.file_id(self.db), func_span))
        {
            self.builder.set_span(bcu_span);
        }

        let parameter_defaults =
            baml_compiler2_hir::signature::function_parameter_defaults(self.db, func_loc);

        let mut takes_never = false;
        for (param_idx, param) in signature.params.iter().enumerate() {
            let param_ty = self.convert_tir_ty_for_runtime(&param.ty);
            takes_never |= matches!(param_ty, RuntimeTy::Never);
            if parameter_defaults.param_default(param_idx).is_some() {
                let local = self.declare_maybe_omitted(param_ty);
                self.binding_locals
                    .insert(BindingId::parameter(self.current_scope, param_idx), local);
            } else {
                self.declare_parameter(param_idx, &param.name, param_ty);
            }
            if param.name.as_str() == "self" {
                self.self_binding = Some(BindingId::parameter(self.current_scope, param_idx));
            }
        }

        if let Some(tmb_kind) = func_data.trust_me_bro {
            let mir_text = extract_trust_me_bro_text(&self.body).ok_or_else(|| {
                MirInternalError {
                    message: format!(
                        "`//baml:trust_me_bro` function `{}` body must be a single string or plain backtick literal",
                        func_data.name
                    ),
                    span: Some(baml_base::Span::new(self.file.file_id(self.db), func_span)),
                }
            })?;
            let type_param_names = frame_type_param_names(&self.enclosing_generic_params());
            let preseeded_locals = self.builder.take_locals();
            let parsed_body =
                crate::parse::parse_mir_body_text(&mir_text, preseeded_locals, &type_param_names)
                    .and_then(|body| {
                        crate::parse::validate_trust_me_bro_kind(&body, tmb_kind)?;
                        Ok(body)
                    })
                    .map_err(|err| MirInternalError {
                        message: format!(
                            "invalid `//baml:trust_me_bro` MIR in `{}`: {err}",
                            func_data.name
                        ),
                        span: Some(baml_base::Span::new(self.file.file_id(self.db), func_span)),
                    })?;
            let callee = self.builder.callee().clone();
            let mut mir = self.take_builder().build_from_body(
                crate::function_layout(self.db, DeclRef::Source(func_loc)),
                parsed_body,
            );
            optimize::optimize_function(self.interner, &callee, &mut mir, self.opt);
            return Ok(mir);
        }

        self.open_body();
        if takes_never {
            self.never_entered();
        }

        self.lower_default_parameter_prologue(func_data, &parameter_defaults)?;
        self.lower_trace_hook_prologue(func_loc)?;
        self.lower_cleanup_guard_prologue(func_loc, ret);

        let root_expr = self.body.root_expr;
        if let Some(root) = root_expr {
            self.lower_expr(root, Place::local(ret))?;
        } else {
            self.assign_constant(Place::local(ret), Constant::Null);
        }

        self.close_body(self.current_scope, None);
        let callee = self.builder.callee().clone();
        let mut mir = self
            .take_builder()
            .build(crate::function_layout(self.db, DeclRef::Source(func_loc)));
        optimize::optimize_function(self.interner, &callee, &mut mir, self.opt);

        mir.lambdas = std::mem::take(&mut self.pending_lambdas);

        Ok(mir)
    }

    fn open_body(&mut self) {
        let entry = self.builder.create_block();
        self.exit_block = self.builder.create_block();
        self.builder.set_current_block(entry);
    }

    fn close_body(&mut self, scope: FileScopeId, skipped: Option<AstExprId>) {
        if !self.builder.is_current_terminated() {
            self.builder.goto(self.exit_block);
        }
        self.builder.set_current_block(self.exit_block);
        self.builder.return_();
        if cfg!(debug_assertions) {
            self.verify_bindings_recorded(scope, skipped);
        }
    }

    fn take_builder(&mut self) -> MirBuilder {
        let empty = MirBuilder::new(self.builder.callee().clone(), 0);
        std::mem::replace(&mut self.builder, empty)
    }

    fn never_entered(&mut self) {
        self.builder.unreachable();
        self.enter_dead_block();
    }

    fn enter_dead_block(&mut self) {
        let dead = self.builder.create_block();
        self.builder.set_current_block(dead);
    }

    fn lower_cleanup_guard_prologue(&mut self, function: FunctionLoc<'db>, ret: Local) {
        if !baml_compiler2_hir_ty::layout::is_cleanup_finalizer(self.db, function) {
            return;
        }
        let Some(self_local) = self.self_local() else {
            return;
        };
        let Some(begin_fn) =
            lang_function(self.db, baml_base::LangPackage::Baml, &[], "_cleanup_begin")
        else {
            return;
        };
        let begin_id = self.interner.intern_func(begin_fn);
        let first_call = self.temp(RuntimeTy::Bool);
        let check_block = self.builder.create_block();
        let body_block = self.builder.create_block();
        let bail_block = self.builder.create_block();
        self.builder.call(
            Operand::Constant(Constant::Function(begin_id)),
            vec![Operand::Copy(self.value_place(self_local))],
            Place::local(first_call),
            check_block,
        );
        self.builder.set_current_block(check_block);
        self.builder
            .branch(Operand::copy_local(first_call), body_block, bail_block);
        self.builder.set_current_block(bail_block);
        self.assign_constant(Place::local(ret), Constant::Null);
        self.builder.goto(self.exit_block);
        self.builder.set_current_block(body_block);
    }

    fn lower_trace_hook_prologue(&mut self, function: FunctionLoc<'db>) -> Lowered<()> {
        use baml_compiler2_hir_ty::infer::trace_hooks::{HookArgument, declaration_plan};
        let Some(plan) = declaration_plan(self.db, function) else {
            return Ok(());
        };
        if plan
            .arguments
            .iter()
            .all(|argument| *argument == HookArgument::Default)
            && let Some(mode) = self.builtin_trace_hook(plan.function)
        {
            self.builder.push_statement(
                StatementKind::Intrinsic {
                    op: IntrinsicOp::BuiltinTraceHook(mode),
                    args: Vec::new(),
                },
                None,
            );
            return Ok(());
        }
        let with_settings = plan.arguments.contains(&HookArgument::Settings);
        let settings_ty = if with_settings {
            let trace = self
                .lang()
                .get(baml_base::LangPackage::Trace)
                .ok_or_else(|| {
                    self.internal_error_here(
                        "a trace hook takes `trace.Settings`, but the `trace` language package is \
                         not installed",
                    )
                })?;
            RuntimeTy::Class(
                DeclName::in_root(trace, Vec::new(), Name::new("Settings")),
                Box::new([]),
            )
        } else {
            RuntimeTy::Bool
        };
        let settings = self.temp(crate::ir::union_of(
            self.hir_facts(),
            [settings_ty, RuntimeTy::Null],
        ));
        self.builder.assign(
            Place::local(settings),
            Rvalue::TraceHookSettings { with_settings },
        );
        let disabled = self.temp(RuntimeTy::Bool);
        self.assign_null_test(Place::local(disabled), Operand::copy_local(settings), false);
        let invoke = self.builder.create_block();
        let finish = self.builder.create_block();
        let body = self.builder.create_block();
        self.builder
            .branch(Operand::copy_local(disabled), body, invoke);
        self.builder.set_current_block(invoke);
        let mut args = Vec::new();
        for ty in &plan.type_args {
            let ty = self.ty_to_template(ty, &self.enclosing_generic_params());
            let bcu_ty = self.intern_template(&ty);
            let local = self.temp(RuntimeTy::type_type());
            self.builder.assign(
                Place::local(local),
                Rvalue::LoadType {
                    template: bcu_ty,
                    scoped_ty: None,
                },
            );
            args.push(Operand::copy_local(local));
        }
        for arg in &plan.arguments {
            args.push(match arg {
                HookArgument::Default => Operand::Constant(Constant::OmittedArg),
                HookArgument::Settings => Operand::copy_local(settings),
                HookArgument::Target(index) => {
                    let local =
                        self.binding_locals[&BindingId::parameter(self.current_scope, *index)];
                    Operand::Copy(self.value_place(local))
                }
            });
        }
        let result_ty = self.convert_tir_ty_for_runtime(&plan.return_ty);
        let result = self.temp(result_ty);
        let plan_func_id = self.interner.intern_func(plan.function);
        self.builder.call_with_type_args(
            Operand::Constant(Constant::Function(plan_func_id)),
            args,
            plan.type_args.len(),
            false,
            Place::local(result),
            finish,
        );
        self.builder.set_current_block(finish);
        self.builder.push_statement(
            StatementKind::Intrinsic {
                op: IntrinsicOp::ApplyTraceHook,
                args: vec![Operand::copy_local(result)],
            },
            None,
        );
        self.builder.goto(body);
        self.builder.set_current_block(body);
        Ok(())
    }

    fn builtin_trace_hook(
        &self,
        function: FunctionRef<'db>,
    ) -> Option<crate::ir::BuiltinTraceHook> {
        use crate::ir::BuiltinTraceHook;
        let (root, namespace_is_empty, name) = match function {
            DeclRef::Source(function) => {
                if baml_compiler2_hir::item_data::method_owner(self.db, function).is_some() {
                    return None;
                }
                let package = file_package(self.db, function.file(self.db));
                (
                    package.root,
                    package.namespace_path.is_empty(),
                    baml_compiler2_hir::item_data::function_data(self.db, function)
                        .name
                        .clone(),
                )
            }
            DeclRef::External(function) => {
                if !is_precompiled_stdlib(self.db, function.package(self.db)) {
                    return None;
                }
                let baml_compiler2_hir_ty::callable::ExternalCallTarget::Free { function } =
                    function.slot(self.db)
                else {
                    return None;
                };
                (
                    function.root(),
                    function.namespace().is_empty(),
                    function.name().clone(),
                )
            }
        };
        if !self.lang().is(baml_base::LangPackage::Trace, root) || !namespace_is_empty {
            return None;
        }
        match name.as_str() {
            "hidden" => Some(BuiltinTraceHook::Hidden),
            "timing" => Some(BuiltinTraceHook::Timing),
            "span" => Some(BuiltinTraceHook::Span),
            "empty_span" => Some(BuiltinTraceHook::EmptySpan),
            _ => None,
        }
    }

    fn lower_default_parameter_prologue(
        &mut self,
        func_data: &baml_compiler2_hir::item_data::FunctionData,
        parameter_defaults: &baml_compiler2_hir::signature::FunctionParameterDefaults,
    ) -> Lowered<()> {
        for (index, param) in func_data.params.iter().enumerate() {
            let Some(default_ref) = parameter_defaults.param_default(index) else {
                continue;
            };

            let binding = BindingId::parameter(self.current_scope, index);
            let Some(&param_local) = self.binding_locals.get(&binding) else {
                unreachable!("every parameter is declared before the prologue")
            };
            let ty = self.local_decl_ty(param_local);
            let value = if self.binding_is_captured(binding) {
                self.declare_captured_local(Some(param.name.clone()), ty)
            } else {
                self.declare_local(Some(param.name.clone()), ty)
            };
            self.record_binding(binding, value);

            let test_local = self.temp(RuntimeTy::Bool);
            self.builder.assign(
                Place::local(test_local),
                Rvalue::IsOmitted(Place::local(param_local)),
            );

            let default_block = self.builder.create_block();
            let passed_block = self.builder.create_block();
            let next_block = self.builder.create_block();
            self.builder.branch(
                Operand::Copy(Place::local(test_local)),
                default_block,
                passed_block,
            );

            self.builder.set_current_block(default_block);
            let value_place = self.value_place(value);
            self.lower_default_expr(
                default_ref.expr.expr(),
                &parameter_defaults.defaults,
                value_place.clone(),
            )?;
            if !self.builder.is_current_terminated() {
                self.builder.goto(next_block);
            }

            self.builder.set_current_block(passed_block);
            self.builder
                .assign(value_place, Rvalue::Take(Place::local(param_local)));
            self.builder.goto(next_block);

            self.builder.set_current_block(next_block);
        }
        Ok(())
    }

    fn lower_default_expr(
        &mut self,
        expr_id: AstExprId,
        defaults: &baml_compiler2_ast::FunctionDefaults,
        dest: Place,
    ) -> Lowered<()> {
        let inference = self.tables.parameter_defaults().ok_or_else(|| {
            self.internal_error_here("a parameter default in an owner with no parameters")
        })?;
        let saved_body = std::mem::replace(
            &mut self.body,
            with_bare_global_paths(defaults.exprs.clone(), inference),
        );
        let saved_source_map = self.source_map.replace(defaults.source_map.clone());
        let saved_metadata_scope = self.current_metadata_scope;
        self.current_metadata_scope = MetadataScope::ParameterDefault(self.current_scope);
        let saved_inference = std::mem::replace(&mut self.inference, inference);
        self.lower_expr(expr_id, dest)?;
        self.inference = saved_inference;
        self.current_metadata_scope = saved_metadata_scope;
        self.source_map = saved_source_map;
        self.body = saved_body;
        Ok(())
    }

    fn lower_let_body_inner(&mut self) -> Lowered<MirFunctionBody> {
        let value_ty = self
            .let_loc
            .and_then(|binding| global_runtime_type(self.db, binding));
        let ret_ty = match (value_ty, self.body.root_expr) {
            (Some(value), _) => value,
            (None, Some(root)) => {
                return Err(
                    self.internal_error("the checker recorded no type for this global", root)
                );
            }
            (None, None) => RuntimeTy::Null,
        };
        let ret = self.declare_local(Some(Name::new("_0")), ret_ty);

        self.open_body();
        if let Some(root) = self.body.root_expr {
            self.lower_expr(root, Place::local(ret))?;
        } else {
            self.assign_constant(Place::local(ret), Constant::Null);
        }
        self.close_body(self.current_scope, None);
        let mut body = self.take_builder().build_body();
        optimize::optimize_function_body(self.interner, &mut body, self.opt, self.file);
        Ok(body)
    }

    fn lower_lambda(
        &mut self,
        func_def: &baml_compiler2_ast::LambdaDef,
        expr_id: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let lambda_callee = InlineCallee::Synthetic {
            parent: Box::new(self.builder.callee().clone()),
            kind: SyntheticKind::Lambda,
            ordinal: self.synthetic_ordinals.next(SyntheticKind::Lambda),
        };
        let lambda_definition_span = self.span_for_expr(expr_id);
        let lambda_scope_id = self.closure_scope(expr_id).unwrap_or(self.current_scope);

        let Some(lambda_root) = func_def.body else {
            return Err(self.internal_error("lambda without body", expr_id));
        };

        let closure =
            self.enter_closure(lambda_callee, lambda_scope_id, func_def.params.len(), true);
        if let Some(span) = lambda_definition_span
            && let Some(bcu_span) = self.interner.intern_span(span)
        {
            self.builder.set_span(bcu_span);
        }

        let saved_lambda_param_tir_types = self.lambda_param_tir_types.clone();
        let sig_frame_params = self.enclosing_generic_params();
        let sig_template = |this: &Self, tir_ty: &Tir2Ty| {
            tir2_to_template(tir_ty, &this.runtime(), &sig_frame_params)
        };
        let (param_types, return_type, throws_type) = match self.tir_expr_type(expr_id)?.clone() {
            Tir2Ty::Function {
                params,
                ret,
                throws,
                ..
            } => (params, *ret, *throws),
            _ => {
                return Err(
                    self.internal_error("TIR recorded no function type for this lambda", expr_id)
                );
            }
        };
        if param_types.len() != func_def.params.len() {
            return Err(self.internal_error(
                &format!(
                    "TIR typed this lambda with {} parameter(s), but it declares {}",
                    param_types.len(),
                    func_def.params.len()
                ),
                expr_id,
            ));
        }
        let sig_return_type = sig_template(self, &return_type);
        let sig_display_return_type = return_type.render_with(&self.display_viewpoint());
        let ret_local_ty = self.convert_tir_ty_for_runtime(&return_type);

        let ret = self.declare_local(Some(Name::new("_0")), ret_local_ty);

        let mut sig_param_types = Vec::with_capacity(func_def.params.len());
        let mut sig_display_param_types = Vec::with_capacity(func_def.params.len());
        let mut takes_never = false;
        for (param_idx, param) in func_def.params.iter().enumerate() {
            let tir_ty = &param_types[param_idx].ty;
            self.lambda_param_tir_types
                .insert(param.name.clone(), tir_ty.clone());
            let param_ty = self.convert_tir_ty_for_runtime(tir_ty);
            sig_param_types.push(sig_template(self, tir_ty));
            sig_display_param_types.push(tir_ty.render_with(&self.display_viewpoint()));
            takes_never |= matches!(param_ty, RuntimeTy::Never);
            self.declare_parameter(param_idx, &param.name, param_ty);
        }
        let sig_throws_type = sig_template(self, &throws_type);

        self.open_body();
        if takes_never {
            self.never_entered();
        }
        self.lower_expr(lambda_root, Place::local(ret))?;

        let closure = self.exit_closure(closure, expr_id, None, |this, lambda_mir| {
            let param_types = sig_param_types
                .iter()
                .map(|t| this.interner.intern_template(t))
                .collect();
            let return_type = this.interner.intern_template(&sig_return_type);
            let throws_type = this.interner.intern_template(&sig_throws_type);
            lambda_mir.signature = Some(crate::ir::RuntimeSignature {
                docstring: None,
                display_type_params: Vec::new(),
                type_param_names: frame_type_param_names(&sig_frame_params),
                generic_param_bounds: Vec::new(),
                display_param_types: sig_display_param_types,
                display_return_type: sig_display_return_type,
                param_names: func_def.params.iter().map(|p| p.name.to_string()).collect(),
                param_has_default: func_def
                    .params
                    .iter()
                    .map(|p| p.default.is_some())
                    .collect(),
                param_types,
                return_type,
                throws_type,
            });
        });
        self.lambda_param_tir_types = saved_lambda_param_tir_types;
        self.builder.assign(dest, closure?);
        Ok(())
    }

    fn closure_scope(&self, expr_id: AstExprId) -> Option<FileScopeId> {
        let Some(sm) = &self.source_map else {
            return Some(self.current_scope);
        };
        let span = sm.expr_span(expr_id);
        let index = file_semantic_index(self.db, self.file);
        index
            .lambda_scope_for_within(self.current_scope, span)
            .or_else(|| index.lambda_scope_for(span))
    }

    fn enter_closure(
        &mut self,
        callee: InlineCallee,
        scope: FileScopeId,
        arity: usize,
        own_defers: bool,
    ) -> ClosureBody {
        let captures: Vec<(Name, BindingId)> = file_semantic_index(self.db, self.file)
            .scope_bindings
            .get(scope.index() as usize)
            .map(|sb| sb.captures.clone())
            .unwrap_or_default();
        let capture_indices = captures
            .iter()
            .enumerate()
            .map(|(i, (_, binding_id))| (*binding_id, i))
            .collect();
        let parent = ParentBody {
            builder: std::mem::replace(&mut self.builder, MirBuilder::new(callee.clone(), arity)),
            binding_locals: std::mem::take(&mut self.binding_locals),
            catch_rethrow_locals: std::mem::take(&mut self.catch_rethrow_locals),
            exit_block: self.exit_block,
            loop_context: self.loop_context.take(),
            defer_stack: own_defers.then(|| std::mem::take(&mut self.defer_stack)),
            current_scope: std::mem::replace(&mut self.current_scope, scope),
            metadata_scope: std::mem::replace(
                &mut self.current_metadata_scope,
                MetadataScope::Body(scope),
            ),
            pending_lambdas: std::mem::take(&mut self.pending_lambdas),
            capture_indices: self.capture_indices.replace(capture_indices),
            transitive_captures_needed: std::mem::take(&mut self.transitive_captures_needed),
        };
        for (index, (_, binding)) in captures.iter().enumerate() {
            self.declare_capture(index, *binding);
        }
        ClosureBody {
            callee,
            scope,
            captures,
            arity,
            parent,
        }
    }

    fn exit_closure(
        &mut self,
        closure: ClosureBody,
        expr_id: AstExprId,
        skipped: Option<AstExprId>,
        finish: impl FnOnce(&mut Self, &mut MirFunction),
    ) -> Lowered<Rvalue> {
        let ClosureBody {
            callee,
            scope,
            captures,
            arity,
            parent,
        } = closure;
        self.close_body(scope, skipped);
        let nested_lambdas = std::mem::take(&mut self.pending_lambdas);
        let mut lambda_mir = self
            .take_builder()
            .build(baml_type::CallLayout::positional(arity));
        lambda_mir.scoped_type_params = self.scoped_type_params();
        optimize::optimize_function(self.interner, &callee, &mut lambda_mir, self.opt);
        lambda_mir.lambdas = nested_lambdas;
        finish(self, &mut lambda_mir);

        let newly_needed_transitive = std::mem::take(&mut self.transitive_captures_needed);

        self.builder = parent.builder;
        self.binding_locals = parent.binding_locals;
        self.catch_rethrow_locals = parent.catch_rethrow_locals;
        self.exit_block = parent.exit_block;
        self.loop_context = parent.loop_context;
        if let Some(defer_stack) = parent.defer_stack {
            self.defer_stack = defer_stack;
        }
        self.current_scope = parent.current_scope;
        self.current_metadata_scope = parent.metadata_scope;
        self.capture_indices = parent.capture_indices;
        self.pending_lambdas = parent.pending_lambdas;
        self.transitive_captures_needed = parent.transitive_captures_needed;

        let mut extended_captures = captures;
        for binding_id in newly_needed_transitive {
            if !extended_captures
                .iter()
                .any(|(_, existing)| *existing == binding_id)
            {
                extended_captures.push((Name::new("_capture"), binding_id));
            }
        }

        let mut capture_operands: Vec<Operand> = Vec::with_capacity(extended_captures.len());
        for (_, binding_id) in &extended_captures {
            if let Some(&local) = self.binding_locals.get(binding_id) {
                if !self.builder.local_decl(local).is_captured {
                    return Err(self.internal_error(
                        &format!("closure captures {local}, which was not declared captured"),
                        expr_id,
                    ));
                }
                capture_operands.push(Operand::Copy(Place::Local(local)));
            } else if let Some(cap_idx) = self
                .capture_indices
                .as_ref()
                .and_then(|m| m.get(binding_id))
                .copied()
            {
                capture_operands.push(Operand::Copy(Place::Capture(cap_idx)));
            } else {
                let new_idx = self.ensure_transitive_capture(*binding_id);
                capture_operands.push(Operand::Copy(Place::Capture(new_idx)));
            }
        }

        let lambda_idx = self.pending_lambdas.len();
        self.pending_lambdas.push(lambda_mir);

        let type_arg_templates = self
            .enclosing_runtime_type_arg_templates()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        Ok(Rvalue::MakeClosure {
            lambda_idx,
            captures: capture_operands,
            type_arg_templates,
        })
    }
}

impl<'db> LoweringContext<'_, 'db> {
    fn external_callee(&self, callee: AstExprId) -> Option<ExternFunctionLoc<'db>> {
        match &self.body.exprs[callee] {
            AstExpr::Path(segments) if segments.len() >= 2 => self
                .tir_path_final_resolution(callee)
                .and_then(|res| resolution_external_function(self.db, res))
                .or_else(|| {
                    self.tir_resolution(callee)
                        .and_then(|res| resolution_external_function(self.db, res))
                }),
            AstExpr::MemberAccess { .. } => self
                .tir_resolution(callee)
                .and_then(|res| resolution_external_function(self.db, res)),
            _ => None,
        }
    }

    fn trusted_external_callee(
        &self,
        callee: AstExprId,
    ) -> Option<(ExternFunctionLoc<'db>, &'db ExportedFunction)> {
        let function = self.external_callee(callee)?;
        if !is_precompiled_stdlib(self.db, function.package(self.db)) {
            return None;
        }
        Some((function, extern_function_row(self.db, function)))
    }

    fn lower_tagged_template(
        &mut self,
        expr_id: AstExprId,
        tag: AstExprId,
        body: AstExprId,
        segments: &[baml_compiler2_ast::TemplateSegment],
        dest: Place,
    ) -> Lowered<()> {
        let tag_span_start = self
            .source_map
            .as_ref()
            .map(|sm| sm.expr_span(tag).start())
            .unwrap_or_default();
        let tag_func_loc = self
            .tir_resolution(tag)
            .and_then(|r| resolution_func_loc(r))
            .or_else(|| {
                let tag_name = match &self.body.exprs[tag] {
                    AstExpr::Path(segs) => segs.last().cloned(),
                    _ => None,
                };
                match tag_name.as_ref().map(|n| {
                    resolve_name_at_in_scope(
                        self.db,
                        self.file,
                        tag_span_start,
                        n,
                        self.scope_func_name.as_ref(),
                    )
                }) {
                    Some(
                        ResolvedName::Item(Definition::Function(fl))
                        | ResolvedName::Builtin(Definition::Function(fl)),
                    ) => Some(fl),
                    _ => None,
                }
            });
        let Some(tag_func_loc) = tag_func_loc else {
            return Err(
                self.internal_error("tagged-template tag did not resolve to a function", expr_id)
            );
        };
        let tag_callee = DeclRef::Source(tag_func_loc);

        let tag_sig = baml_compiler2_hir::signature::function_signature(self.db, tag_func_loc);
        let tag_pkg_info = file_package(self.db, tag_func_loc.file(self.db));
        let tag_pkg_items = package_items(self.db, tag_pkg_info.root);
        let mut body_params: Vec<(Name, RuntimeTy)> = Vec::new();
        let closure_ty = match tag_sig.params.first().map(|p| &*p.ty) {
            Some(
                body_te @ baml_compiler2_ast::TypeExpr {
                    kind: baml_compiler2_ast::TypeExprKind::Function { params, .. },
                    ..
                },
            ) => {
                for (i, p) in params.iter().enumerate() {
                    let name = p
                        .name
                        .clone()
                        .unwrap_or_else(|| Name::new(format!("__arg{i}")));
                    let tir_ty = lower_expr_in_scope(
                        self.db,
                        &p.ty,
                        tag_pkg_items,
                        &tag_pkg_info.namespace_path,
                        &[],
                        &FxHashMap::default(),
                        None,
                    );
                    body_params.push((name, self.runtime().convert(&tir_ty)));
                }
                let tir_ty = lower_expr_in_scope(
                    self.db,
                    body_te,
                    tag_pkg_items,
                    &tag_pkg_info.namespace_path,
                    &[],
                    &FxHashMap::default(),
                    None,
                );
                self.runtime().convert(&tir_ty)
            }
            _ => RuntimeTy::Null,
        };

        let static_layout = Self::collect_static_tagged_segments(segments);

        let closure_op =
            self.build_tagged_body_closure(expr_id, body, &body_params, closure_ty, static_layout)?;

        let frame = callable_generic_frame(self.db, tag_callee).params;
        let body_throws =
            match baml_compiler2_hir_ty::callable::callable_signature(self.db, tag_callee)
                .params
                .first()
                .map(|param| &param.ty)
            {
                Some(Tir2Ty::Function { throws, .. }) => Some((**throws).clone()),
                _ => None,
            };
        let closure_throws =
            match crate::dispatch::operand_ty(self.interner, self.builder.declared(), &closure_op)
                .map(Tir2Ty::from)
            {
                Some(Tir2Ty::Function { throws, .. }) => *throws,
                _ => Tir2Ty::Never,
            };
        let mut frame_tys = Vec::with_capacity(frame.len());
        for param in frame.iter() {
            if body_throws.as_ref() != Some(&Tir2Ty::TypeVar(param.clone())) {
                return Err(self.internal_error(
                    "a tagged-template tag with a type parameter the template does not determine",
                    expr_id,
                ));
            }
            frame_tys.push(closure_throws.clone());
        }
        let mut args = self.emit_frame_type_arg_ops(&frame_tys);
        let ntypeargs = args.len();
        args.push(closure_op);
        let tag_callee_id = self.interner.intern_func(tag_callee);
        let callee = Operand::Constant(Constant::Function(tag_callee_id));
        let target = self.builder.create_block();
        let (call_dest, projection) = self.call_result_place(dest, |this| this.expr_ty(expr_id))?;
        self.builder
            .call_with_type_args(callee, args, ntypeargs, false, call_dest.clone(), target);
        self.builder.set_current_block(target);
        self.store_call_result(call_dest, projection);
        Ok(())
    }

    fn collect_static_tagged_segments(
        segments: &[baml_compiler2_ast::TemplateSegment],
    ) -> Option<(Vec<String>, Vec<AstExprId>)> {
        use baml_compiler2_ast::TemplateSegment;
        let mut parts: Vec<String> = Vec::new();
        let mut values: Vec<AstExprId> = Vec::new();
        let mut cur = String::new();
        for seg in segments {
            match seg {
                TemplateSegment::Text(s) => cur.push_str(s),
                TemplateSegment::Interp(e) => {
                    parts.push(std::mem::take(&mut cur));
                    values.push(*e);
                }
                TemplateSegment::Effect { .. }
                | TemplateSegment::For { .. }
                | TemplateSegment::CStyleFor { .. }
                | TemplateSegment::If { .. } => return None,
            }
        }
        parts.push(cur);
        Some((parts, values))
    }

    #[allow(clippy::cast_possible_truncation)]
    fn build_tagged_body_closure(
        &mut self,
        expr_id: AstExprId,
        body: AstExprId,
        body_params: &[(Name, RuntimeTy)],
        closure_ty: RuntimeTy,
        static_layout: Option<(Vec<String>, Vec<AstExprId>)>,
    ) -> Lowered<Operand> {
        let lambda_callee = InlineCallee::Synthetic {
            parent: Box::new(self.builder.callee().clone()),
            kind: SyntheticKind::Tagged,
            ordinal: self.synthetic_ordinals.next(SyntheticKind::Tagged),
        };

        let lambda_scope_id = self.closure_scope(expr_id).ok_or_else(|| {
            let span = self
                .source_map
                .as_ref()
                .map(|sm| sm.expr_span(expr_id))
                .unwrap_or_default();
            self.internal_error(
                &format!("no HIR lambda scope for the tagged template at {span:?}"),
                expr_id,
            )
        })?;

        let closure = self.enter_closure(lambda_callee, lambda_scope_id, body_params.len(), false);
        let saved_metadata_scope = closure.parent.metadata_scope;
        let saved_tagged_body_params = std::mem::take(&mut self.tagged_body_param_bindings);
        self.tagged_body_param_bindings = body_params
            .iter()
            .enumerate()
            .map(|(idx, (n, _))| (n.clone(), BindingId::parameter(self.current_scope, idx)))
            .collect();

        let tagged_string = RuntimeTy::Class(
            layout::class_head(
                self.db,
                self.lang_class(baml_base::LangPackage::Baml, &[], "TaggedString"),
            ),
            Box::new([]),
        );
        let ret = self.declare_local(Some(Name::new("_0")), tagged_string);

        for (param_idx, (name, ty)) in body_params.iter().enumerate() {
            let local = self.declare_captured_local(Some(name.clone()), ty.clone());
            self.record_binding(BindingId::parameter(self.current_scope, param_idx), local);
        }

        self.open_body();

        let skipped_desugar = static_layout.is_some().then_some(body);
        match static_layout {
            Some((parts, value_exprs)) => {
                let parts_ops: Vec<Operand> = parts
                    .into_iter()
                    .map(|s| Operand::Constant(Constant::String(s)))
                    .collect();
                let parts_local = self.declare_local(
                    Some(Name::new("__tt_parts")),
                    RuntimeTy::List(Box::new(RuntimeTy::String)),
                );
                self.builder.assign(
                    Place::local(parts_local),
                    Rvalue::Array(
                        crate::TyTemplate::from(crate::RealizedTy::string()),
                        parts_ops,
                    ),
                );

                let prev_metadata_scope = self.current_metadata_scope;
                self.current_metadata_scope = saved_metadata_scope;
                let value_ops: Vec<Operand> = value_exprs
                    .iter()
                    .map(|&e| self.lower_to_operand(e))
                    .collect::<Lowered<Vec<_>>>()?;
                self.current_metadata_scope = prev_metadata_scope;
                let values_local = self.declare_local(
                    Some(Name::new("__tt_values")),
                    RuntimeTy::List(Box::new(RuntimeTy::Unknown)),
                );
                self.builder.assign(
                    Place::local(values_local),
                    Rvalue::Array(
                        crate::TyTemplate::from(crate::RealizedTy::unknown()),
                        value_ops,
                    ),
                );

                let agg_kind = self.class_aggregate(
                    self.lang_class(baml_base::LangPackage::Baml, &[], "TaggedString"),
                    vec![],
                );
                self.builder.assign(
                    Place::local(ret),
                    Rvalue::Aggregate {
                        kind: agg_kind,
                        fields: vec![
                            Operand::Copy(Place::local(parts_local)),
                            Operand::Copy(Place::local(values_local)),
                        ],
                    },
                );
            }
            None => {
                let prev_metadata_scope = self.current_metadata_scope;
                self.current_metadata_scope = saved_metadata_scope;
                self.lower_expr(body, Place::local(ret))?;
                self.current_metadata_scope = prev_metadata_scope;
            }
        }

        let make_closure = self.exit_closure(closure, expr_id, skipped_desugar, |_, _| {});
        self.tagged_body_param_bindings = saved_tagged_body_params;
        let make_closure = make_closure?;
        let closure_local = self.checked_temp(closure_ty);
        self.builder
            .assign(Place::local(closure_local), make_closure);
        Ok(Operand::Copy(Place::Local(closure_local)))
    }
}

impl LoweringContext<'_, '_> {
    fn lower_scoped_block(
        &mut self,
        expr_id: AstExprId,
        stmts: &[AstStmtId],
        tail_expr: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        let type_binding_scope_start = self.scoped_type_binding_params.len();
        let defer_depth = self.defer_stack.len();
        let incoming_unwind = self.builder.unwind();

        let mut defer_pads: Vec<(BlockId, ArmedDefer)> = Vec::new();
        let mut shared_error: Option<Local> = None;
        let mut shared_ctx: Option<Local> = None;

        for &stmt_id in stmts {
            let defer_body = match &self.body.stmts[stmt_id] {
                AstStmt::Defer { body } => Some(*body),
                _ => None,
            };
            match defer_body {
                Some(body) => {
                    let error_local = *shared_error
                        .get_or_insert_with(|| self.declare_local(None, RuntimeTy::Unknown));
                    let context_ty = self.error_context_ty();
                    let ctx_local =
                        *shared_ctx.get_or_insert_with(|| self.declare_local(None, context_ty));
                    let pad = self.builder.create_handler_block(Landing {
                        error_local,
                        context_local: ctx_local,
                    });
                    let armed = ArmedDefer {
                        body,
                        unwind: self.builder.unwind(),
                    };
                    self.builder.transition_unwind(Some(pad));
                    self.defer_stack.push(armed);
                    defer_pads.push((pad, armed));
                }
                None => {
                    self.lower_stmt(stmt_id)?;
                    if self.builder.is_current_terminated() {
                        break;
                    }
                }
            }
        }

        let mut defers_replayed = false;
        if !self.builder.is_current_terminated() {
            match tail_expr {
                Some(tail) => self.lower_expr(tail, dest)?,
                None if matches!(self.expr_ty(expr_id)?, RuntimeTy::Never) => {
                    self.replay_defers_to_depth(defer_depth)?;
                    if !self.builder.is_current_terminated() {
                        self.builder.unreachable();
                    }
                    self.enter_dead_block();
                    defers_replayed = true;
                }
                None => self.assign_constant(dest, Constant::Null),
            }
        }

        if !defers_replayed && !self.builder.is_current_terminated() {
            self.replay_defers_to_depth(defer_depth)?;
        }

        self.builder.transition_unwind(incoming_unwind);

        for &(pad, armed) in defer_pads.iter().rev() {
            let out_of_line = self.builder.begin_out_of_line(pad, armed.unwind, Some(pad));
            self.lower_shielded_defer_body(armed.body)?;
            if !self.builder.is_current_terminated() {
                let error = shared_error.expect("a defer pad implies a shared error local exists");
                let context =
                    shared_ctx.expect("a defer pad implies a shared context local exists");
                debug_assert_eq!(
                    self.builder.unwind(),
                    armed.unwind,
                    "a pad's cascade unwinds to the handler its defer was armed under"
                );
                self.builder
                    .rethrow(Operand::Copy(Place::Local(error)), context);
            }
            self.builder.end_out_of_line(out_of_line);
        }

        self.defer_stack.truncate(defer_depth);
        self.scoped_type_binding_params
            .truncate(type_binding_scope_start);
        Ok(())
    }

    fn lower_expr(&mut self, expr_id: AstExprId, dest: Place) -> Lowered<()> {
        if let Some(&value) = self.evaluated.get(&self.expr_metadata_key(expr_id)) {
            self.assign_operand(dest, Operand::Copy(Place::local(value)));
            return Ok(());
        }
        let to = match (&dest, &self.body.exprs[expr_id]) {
            (
                Place::Index {
                    kind: IndexKind::Map,
                    ..
                },
                _,
            )
            | (_, AstExpr::Literal(_) | AstExpr::Null) => None,
            _ => crate::dispatch::place_ty(self.interner, self.builder.declared(), &dest),
        };
        let from = to.as_ref().map(|_| self.expr_ty(expr_id)).transpose()?;
        if let (Some(to), Some(from)) = (to, from) {
            let same_kind = contract::operand_kind(&from)
                .is_some_and(|kind| contract::operand_kind(&to) == Some(kind))
                || contract::enum_of(&from)
                    .is_some_and(|name| contract::enum_of(&to) == Some(name));
            if !matches!(from, RuntimeTy::Never)
                && !same_kind
                && !self.hir_facts().equivalent(from.as_ty(), to.as_ty())
            {
                let temp = self.checked_temp(from.clone());
                self.lower_expr_exact(expr_id, Place::local(temp))?;
                if !self.builder.is_current_terminated() {
                    self.assign_value(dest, Operand::Copy(Place::local(temp)), &from);
                }
                return Ok(());
            }
        }
        self.lower_expr_exact(expr_id, dest)
    }

    fn retype(&self, operand: Operand, from: &RuntimeTy, to: &RuntimeTy) -> Rvalue {
        contract::type_change(self.interner, self.hir_facts(), operand, from, to)
    }

    fn assign_value(&mut self, dest: Place, operand: Operand, from: &RuntimeTy) {
        let operand = match operand {
            Operand::Constant(constant) => return self.assign_constant(dest, constant),
            operand => operand,
        };
        let value = match crate::dispatch::place_ty(self.interner, self.builder.declared(), &dest) {
            Some(to) => self.retype(operand, from, &to),
            None => Rvalue::Use(operand),
        };
        self.builder.assign(dest, value);
    }

    fn assign_constant(&mut self, dest: Place, constant: Constant) {
        let operand = Operand::Constant(constant);
        let value = match crate::dispatch::place_ty(self.interner, self.builder.declared(), &dest) {
            Some(to) => self.retype(operand, &RuntimeTy::Unknown, &to),
            None => Rvalue::Use(operand),
        };
        self.builder.assign(dest, value);
    }

    fn value_at(&mut self, source: Place, ty: RuntimeTy) -> Place {
        if matches!(ty, RuntimeTy::Never)
            && crate::dispatch::place_ty(self.interner, self.builder.declared(), &source)
                .is_some_and(|declared| !matches!(declared, RuntimeTy::Never))
        {
            self.never_entered();
            return source;
        }
        match crate::dispatch::place_ty(self.interner, self.builder.declared(), &source) {
            Some(declared) if !self.hir_facts().equivalent(declared.as_ty(), ty.as_ty()) => {
                if let Some(meet) = contract::meet(self.hir_facts(), &declared, &ty) {
                    let narrowed = self.value_at(source, meet);
                    return self.value_at(narrowed, ty);
                }
                let local = self.checked_temp(ty.clone());
                let value = self.retype(Operand::Copy(source), &declared, &ty);
                self.builder.assign(Place::local(local), value);
                Place::local(local)
            }
            _ => source,
        }
    }

    fn assign_place(&mut self, dest: Place, source: Place) {
        let value = match (
            crate::dispatch::place_ty(self.interner, self.builder.declared(), &dest),
            crate::dispatch::place_ty(self.interner, self.builder.declared(), &source),
        ) {
            (Some(to), Some(from)) => {
                if let Some(meet) = contract::meet(self.hir_facts(), &from, &to) {
                    let narrowed = self.value_at(source, meet);
                    return self.assign_place(dest, narrowed);
                }
                self.retype(Operand::Copy(source), &from, &to)
            }
            _ => Rvalue::Use(Operand::Copy(source)),
        };
        self.builder.assign(dest, value);
    }

    fn assign_operand(&mut self, dest: Place, operand: Operand) {
        match operand {
            Operand::Constant(constant) => self.assign_constant(dest, constant),
            Operand::Copy(source) | Operand::Move(source) => self.assign_place(dest, source),
        }
    }

    fn read_into(&mut self, expr_id: AstExprId, place: Place, dest: Place) -> Lowered<()> {
        let read_ty = self.expr_ty(expr_id)?;
        self.read_at(place, &read_ty, dest);
        Ok(())
    }

    fn read_at(&mut self, place: Place, read_ty: &RuntimeTy, dest: Place) {
        if matches!(read_ty, RuntimeTy::Unknown) {
            let declared =
                crate::dispatch::place_ty(self.interner, self.builder.declared(), &place)
                    .unwrap_or(RuntimeTy::Unknown);
            self.assign_value(dest, Operand::Copy(place), &declared);
            return;
        }
        if matches!(read_ty, RuntimeTy::Never) {
            let declared =
                crate::dispatch::place_ty(self.interner, self.builder.declared(), &place)
                    .unwrap_or(RuntimeTy::Unknown);
            if !matches!(declared, RuntimeTy::Never) {
                let compatible = match crate::dispatch::place_ty(
                    self.interner,
                    self.builder.declared(),
                    &dest,
                ) {
                    None => true,
                    Some(to) => {
                        use baml_type::normalize::TypeContext;
                        let facts = self.hir_facts();
                        let (from_ty, to_ty) = (Tir2Ty::from(&declared), Tir2Ty::from(&to));
                        facts.is_subtype(&from_ty, &to_ty) || facts.is_subtype(&to_ty, &from_ty)
                    }
                };
                if compatible {
                    self.assign_value(dest, Operand::Copy(place), &declared);
                    return;
                }
            }
            self.never_entered();
            return;
        }
        let value = self.value_at(place, read_ty.clone());
        self.assign_value(dest, Operand::Copy(value), read_ty);
    }

    fn emit_null_test(&mut self, local: Local, on_null: BlockId, on_present: BlockId) {
        let test_local = self.temp(RuntimeTy::Bool);
        self.assign_null_test(
            Place::local(test_local),
            Operand::Copy(Place::Local(local)),
            false,
        );
        self.builder
            .branch(Operand::Copy(Place::Local(test_local)), on_null, on_present);
    }

    fn present_ty(&self, expr_id: AstExprId) -> Lowered<RuntimeTy> {
        self.inference
            .present_types
            .get(&expr_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty.as_ty()))
            .ok_or_else(|| {
                self.internal_error("no type recorded for the value past a null test", expr_id)
            })
    }

    fn lower_expr_exact(&mut self, expr_id: AstExprId, dest: Place) -> Lowered<()> {
        if let Place::Index {
            base,
            index,
            kind: IndexKind::Map,
        } = dest
        {
            let value = self.lower_to_operand(expr_id)?;
            self.emit_map_call(
                Operand::Copy(*base),
                Operand::Copy(Place::local(index)),
                IndexAccess::Store(value),
            )?;
            return Ok(());
        }
        let prev_span = self.builder.current_source_span;
        if let Some(span) = self.span_for_expr(expr_id)
            && let Some(bcu_span) = self.interner.intern_span(span)
        {
            self.builder.current_source_span = Some(bcu_span);
        }

        let expr = self.body.exprs[expr_id].clone();
        match expr {
            AstExpr::Literal(lit) => {
                let constant = contract::literal_constant(&lit);
                self.assign_constant(dest, constant);
            }

            AstExpr::ByteStringLiteral(bytes) => {
                self.builder.assign(dest, Rvalue::Uint8Array(bytes));
            }

            AstExpr::Null => {
                self.assign_constant(dest, Constant::Null);
            }

            AstExpr::Path(segments) => {
                self.lower_path_expr(expr_id, &segments, dest)?;
            }

            AstExpr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.lower_if(expr_id, condition, then_branch, else_branch, dest)?;
            }

            AstExpr::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.lower_if_let(expr_id, pattern, scrutinee, then_branch, else_branch, dest)?;
            }

            AstExpr::Binary {
                op: AstBinaryOp::NullCoalesce,
                lhs,
                rhs,
            } => self.lower_null_coalesce(expr_id, lhs, rhs, dest)?,

            AstExpr::Binary { .. } | AstExpr::Unary { .. } => {
                self.lower_operator(expr_id, &expr, dest)?;
            }

            AstExpr::Call { callee, args, .. } => {
                let arg_exprs: Vec<_> = args.iter().map(|arg| arg.expr).collect();
                if matches!(self.expr_ty(expr_id)?, RuntimeTy::Never) {
                    let result = self.temp(RuntimeTy::Never);
                    self.lower_call(expr_id, callee, &arg_exprs, Place::local(result))?;
                    self.never_entered();
                } else {
                    self.lower_call(expr_id, callee, &arg_exprs, dest)?;
                }
            }

            AstExpr::Array { elements } => {
                let leading = elements
                    .iter()
                    .take_while(|element| matches!(element, AstArrayElement::Item(_)))
                    .count();
                let operands: Vec<Operand> = elements[..leading]
                    .iter()
                    .map(|element| self.lower_to_operand(element.expr()))
                    .collect::<Lowered<Vec<_>>>()?;
                let element_ty = self.array_element_template(expr_id)?;
                let bcu_element_ty = self.intern_template(&element_ty);
                if leading == elements.len() {
                    self.builder
                        .assign(dest, Rvalue::Array(bcu_element_ty, operands));
                } else {
                    self.lower_array_spread_tail(
                        expr_id,
                        bcu_element_ty,
                        operands,
                        &elements[leading..],
                        dest,
                    )?;
                }
            }

            AstExpr::Tuple { elements } => {
                let fields: Vec<Operand> = elements
                    .iter()
                    .map(|&e| self.lower_to_operand(e))
                    .collect::<Lowered<Vec<_>>>()?;
                let element_templates = self
                    .tuple_element_templates(expr_id, fields.len())?
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect();
                self.builder.assign(
                    dest,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Tuple { element_templates },
                        fields,
                    },
                );
            }

            AstExpr::Map { members } => {
                let (key_ty, value_ty) = self.map_kv_templates(expr_id)?;
                let bcu_key_ty = self.intern_template(&key_ty);
                let bcu_value_ty = self.intern_template(&value_ty);
                let map_ty = self.expr_ty(expr_id)?;
                let map = Place::local(self.checked_temp(map_ty));
                self.builder.assign(
                    map.clone(),
                    Rvalue::Map(bcu_key_ty, bcu_value_ty, Vec::new()),
                );
                for member in members {
                    match member {
                        AstMapMember::Entry(entry) => {
                            let key = self.lower_to_operand(entry.key)?;
                            let value = self.lower_to_operand(entry.value)?;
                            self.emit_map_call(
                                Operand::Copy(map.clone()),
                                key,
                                IndexAccess::Store(value),
                            )?;
                        }
                        AstMapMember::Spread(operand) => {
                            let operand_ty = self.expr_ty(operand)?;
                            let source = self.temp(operand_ty);
                            self.lower_expr(operand, Place::local(source))?;
                            self.emit_map_spread(&map, source)?;
                        }
                    }
                }
                self.assign_operand(dest, Operand::Copy(map));
            }

            AstExpr::Object {
                fields, spreads, ..
            } => {
                self.lower_object(expr_id, &fields, &spreads, dest)?;
            }

            AstExpr::MemberAccess { base, member } => {
                self.lower_member_access_with_base(expr_id, base, &member, dest, None)?;
            }

            AstExpr::Upcast { base, .. } => {
                self.lower_expr(base, dest)?;
            }

            AstExpr::QualifiedPath { .. } => {
                use crate::inference_provider::MemberResolution;

                if let Some(MemberResolution::Method {
                    callee: callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                    ..
                }) = self.tir_resolution(expr_id).cloned()
                {
                    self.lower_type_keyed_item_reference(expr_id, &callee, dest)?;
                } else {
                    return Err(self.internal_error(
                        "qualified item reference has no resolvable frame",
                        expr_id,
                    ));
                }
            }

            AstExpr::GenericApply { base, .. } => {
                self.lower_generic_apply(expr_id, base, dest)?;
            }

            AstExpr::OptionalMemberAccess { base, member } => {
                self.lower_optional_member_access(expr_id, base, &member, dest)?;
            }

            AstExpr::OptionalIndex { base, index } => {
                self.lower_optional_index(expr_id, base, index, dest)?;
            }

            AstExpr::OptionalCall { callee, args } => {
                let arg_exprs: Vec<_> = args.iter().map(|arg| arg.expr).collect();
                self.lower_optional_call(expr_id, callee, &arg_exprs, dest)?;
            }

            AstExpr::Index { base, index } => {
                self.lower_index(base, index, dest)?;
            }

            AstExpr::Block { stmts, tail_expr } => {
                self.lower_scoped_block(expr_id, &stmts, tail_expr, dest)?;
            }

            AstExpr::Match {
                scrutinee, arms, ..
            } => {
                let arms_owned = arms;
                self.lower_match(expr_id, scrutinee, &arms_owned, dest)?;
            }

            AstExpr::Is { scrutinee, pattern } => {
                let scrutinee_local = self.scrutinee_local(scrutinee)?;

                let bb_true = self.builder.create_block();
                let bb_false = self.builder.create_block();
                let bb_join = self.builder.create_block();

                self.lower_pattern_test(scrutinee_local, pattern, bb_true, bb_false)?;

                self.builder.set_current_block(bb_true);
                self.assign_constant(dest.clone(), Constant::Bool(true));
                self.builder.goto(bb_join);

                self.builder.set_current_block(bb_false);
                self.assign_constant(dest, Constant::Bool(false));
                self.builder.goto(bb_join);

                self.builder.set_current_block(bb_join);
            }

            AstExpr::Catch { base, clause } => {
                self.lower_catch(expr_id, base, &clause, &dest)?;
            }

            AstExpr::Throw { value } => {
                let val_op = self.lower_throw_operand(value)?;
                self.emit_throw(val_op);
                self.enter_dead_block();
            }

            AstExpr::Return { value } => {
                let ret = Local(0);
                match value {
                    Some(e) => self.lower_expr(e, Place::local(ret))?,
                    None => self.assign_constant(Place::local(ret), Constant::Null),
                }
                self.replay_defers_to_depth(0)?;
                self.builder.goto(self.exit_block);
                self.enter_dead_block();
            }

            AstExpr::Lambda(func_def) => {
                self.lower_lambda(&func_def, expr_id, dest)?;
            }

            AstExpr::OptionalChain { expr } => {
                self.lower_optional_chain(expr_id, expr, dest)?;
            }

            AstExpr::Missing => {
                return Err(self.internal_error("parse error", expr_id));
            }

            AstExpr::Template { tag, segments } => match tag {
                baml_compiler2_ast::TemplateTag::Custom { tag, body } => {
                    self.lower_tagged_template(expr_id, tag, body, &segments, dest)?;
                }
                baml_compiler2_ast::TemplateTag::Default { elaborated } => {
                    self.lower_expr(elaborated, dest)?;
                }
            },

            AstExpr::Await { future } => {
                self.lower_await(expr_id, future, dest)?;
            }
        }

        self.builder.current_source_span = prev_span;
        Ok(())
    }

    fn emit_throw(&mut self, value: Operand) {
        match self.caught_error_context(&value) {
            Some(context) => self.builder.rethrow(value, context),
            None => self.builder.throw(value),
        }
    }

    fn caught_error_context(&self, operand: &Operand) -> Option<Local> {
        let local = match operand {
            Operand::Copy(place) | Operand::Move(place) => match place {
                Place::Local(local) => *local,
                Place::Deref(cell) => cell.local()?,
                Place::Capture(_) | Place::Field { .. } | Place::Index { .. } => return None,
            },
            Operand::Constant(_) => return None,
        };
        self.catch_rethrow_locals
            .iter()
            .find(|(caught, _)| *caught == local)
            .map(|&(_, context)| context)
    }

    fn lower_await(&mut self, expr_id: AstExprId, future: AstExprId, dest: Place) -> Lowered<()> {
        let future_ty = self.expr_ty(future)?;
        let future_local = self.checked_temp(future_ty);
        let future_place = Place::Local(future_local);
        self.lower_expr(future, future_place.clone())?;

        let (await_dest, projection) =
            self.call_result_place(dest, |this| this.expr_ty(expr_id))?;
        let resume = self.builder.create_block();
        self.builder
            .await_(future_place, await_dest.clone(), resume);
        self.builder.set_current_block(resume);
        self.store_call_result(await_dest, projection);
        Ok(())
    }
}

impl<'db> LoweringContext<'_, 'db> {
    fn default_delegation(
        &mut self,
        expr_id: AstExprId,
        member: &Name,
    ) -> Lowered<Option<(FunctionLoc<'db>, Vec<Tir2Ty>)>> {
        let Some(target) = self.implements_block_iface_target() else {
            return Ok(None);
        };
        if !matches!(
            target.type_refs[target.target].kind,
            baml_compiler2_hir::type_ref::TypeRefKind::Path { .. }
        ) {
            return Ok(None);
        }
        let current_pkg = baml_compiler2_hir::file_package::file_package(self.db, self.file);
        let pkg_items = package_items(self.db, current_pkg.root);
        let Some(iface_loc) = resolve_ref_to_interface_loc(
            self.db,
            &target.type_refs,
            target.target,
            pkg_items,
            &current_pkg.namespace_path,
        ) else {
            return Ok(None);
        };
        let Some(default_loc) = baml_compiler2_hir::item_data::interface_data(self.db, iface_loc)
            .methods
            .iter()
            .copied()
            .find(|&loc| {
                baml_compiler2_hir::item_data::function_data(self.db, loc).name == *member
                    && baml_compiler2_hir::item_data::function_has_body(self.db, loc)
            })
        else {
            return Ok(None);
        };
        let generic_params = self.enclosing_generic_params();
        let generic_param_bounds = self.enclosing_generic_param_bounds();
        let self_subject = self.implements_subject_tir_ty().ok_or_else(|| {
            self.internal_error(
                "`default.<member>` outside an implements-block method",
                expr_id,
            )
        })?;
        let iface_args = match lower_ref_in_scope_at(
            self.db,
            &target.type_refs,
            target.target,
            pkg_items,
            &current_pkg.namespace_path,
            &generic_params,
            &generic_param_bounds,
            None,
            baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
        ) {
            Tir2Ty::Interface(_, args, _) => args.into_vec(),
            _ => {
                return Err(self.internal_error(
                    "an implements block's target lowered to no interface",
                    expr_id,
                ));
            }
        };
        let mut frame = Vec::with_capacity(1 + iface_args.len());
        frame.push(self_subject);
        frame.extend(iface_args);
        Ok(Some((default_loc, frame)))
    }

    fn is_default_receiver_root(&self, expr_id: AstExprId, segments: &[Name]) -> bool {
        segments
            .first()
            .is_some_and(|s| s.as_str() == baml_compiler2_ast::DEFAULT_RECEIVER_KEYWORD)
            && self.binding_id_for_path(expr_id, &segments[0]).is_none()
    }
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn lower_resolved_path_value(
        &mut self,
        expr_id: AstExprId,
        segments: &[Name],
        resolution: &crate::inference_provider::MemberResolution<'db>,
        ladder: bool,
        dest: &Place,
    ) -> Lowered<bool> {
        use crate::inference_provider::MemberResolution;
        match resolution {
            MemberResolution::Method {
                callee: callee @ (MethodCallee::Inherent(_) | MethodCallee::Concrete { .. }),
                receiver: Receiver::Bound,
            } => {
                let takes_self = ladder.then(|| self.callee_takes_self(callee)).transpose()?;
                if resolution.callable(self.db).is_none() {
                    return Ok(false);
                }
                if takes_self == Some(false) {
                    return Err(self.internal_error(
                        "static method reached through a value receiver",
                        expr_id,
                    ));
                }
                let receiver_op =
                    self.path_receiver_operand(expr_id, &segments[..segments.len() - 1])?;
                self.assign_bound_method_value(expr_id, dest.clone(), callee, receiver_op)?;
                Ok(true)
            }
            MemberResolution::Method {
                callee: callee @ MethodCallee::Virtual { .. },
                receiver: Receiver::Bound,
            } => {
                if ladder && !self.callee_takes_self(callee)? {
                    return Err(self.internal_error(
                        "static method reached through a value receiver",
                        expr_id,
                    ));
                }
                Ok(false)
            }
            MemberResolution::Method {
                callee: callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                receiver: Receiver::Unbound,
            } => {
                self.lower_type_keyed_item_reference(expr_id, callee, dest.clone())?;
                Ok(true)
            }
            MemberResolution::Method {
                callee: MethodCallee::Inherent(_),
                receiver: Receiver::Unbound,
            }
            | MemberResolution::Free { .. } => {
                let Some(item) = resolution.callable(self.db) else {
                    return Ok(false);
                };
                let value = self.function_item_value(expr_id, item)?;
                self.builder.assign(dest.clone(), value);
                Ok(true)
            }
            MemberResolution::Field { .. } => {
                self.lower_multi_segment_path_as_field_chain(expr_id, segments, dest.clone())?;
                Ok(true)
            }
            MemberResolution::Variant { .. } | MemberResolution::InterfaceVirtualField { .. } => {
                Ok(false)
            }
        }
    }

    fn lower_path_expr(
        &mut self,
        expr_id: AstExprId,
        segments: &[Name],
        dest: Place,
    ) -> Lowered<()> {
        if segments.len() > 1 {
            if let Some(resolution) = self.tir_path_final_resolution(expr_id).cloned()
                && self.lower_resolved_path_value(expr_id, segments, &resolution, true, &dest)?
            {
                return Ok(());
            }
            if let Some(resolution) = self.tir_resolution(expr_id).cloned()
                && self.lower_resolved_path_value(expr_id, segments, &resolution, false, &dest)?
            {
                return Ok(());
            }
            if segments.len() >= 2
                && self.allows_interface_method_dispatch(expr_id)
                && let Some(recv_root) = self.path_receiver_root(expr_id, &segments[0])?
            {
                let method_name = segments.last().unwrap().clone();
                let recv_seg_idx = if segments.len() == 2 {
                    0
                } else {
                    segments.len() - 2
                };
                let recv_tir_ty = self.tir_path_segment_type(expr_id, recv_seg_idx).cloned();
                if let Some(view) = self
                    .tir_path_final_resolution(expr_id)
                    .and_then(Self::virtual_method_view_of)
                    .or_else(|| {
                        recv_tir_ty.as_ref().and_then(|ty| {
                            self.interface_dispatch_target_for_member(ty, &method_name)
                        })
                    })
                    .or_else(|| {
                        recv_tir_ty
                            .as_ref()
                            .and_then(|ty| self.dispatch_target_for_concrete(ty, &method_name))
                    })
                    && self.mir_interface_declares_method(&view.0, &method_name)
                {
                    let receiver_segments = &segments[..segments.len() - 1];
                    let recv_local =
                        self.lower_path_receiver_to_local(expr_id, receiver_segments, recv_root)?;
                    self.emit_virtual_bound_method(expr_id, recv_local, &view, &method_name, dest)?;
                    return Ok(());
                }
            }
            if segments.len() == 2
                && self.is_default_receiver_root(expr_id, segments)
                && let Some((default_loc, frame_tys)) =
                    self.default_delegation(expr_id, &segments[1])?
            {
                let Some(self_local) = self.self_local() else {
                    return Err(self.internal_error(
                        "`default.<method>` as a value outside a method with `self`",
                        expr_id,
                    ));
                };
                let generic_params = self.enclosing_generic_params();
                let mut type_arg_templates: Vec<TyTemplate> = frame_tys
                    .iter()
                    .map(|ty| self.ty_to_template(ty, &generic_params))
                    .collect();
                type_arg_templates.extend(
                    self.inferred_value_type_arg_templates(expr_id, DeclRef::Source(default_loc))?
                        .unwrap_or_default(),
                );
                let bcu_templates = type_arg_templates
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect();
                let default_func_id = self.interner.intern_func(DeclRef::Source(default_loc));
                self.builder.assign(
                    dest,
                    Rvalue::MakeBoundMethod {
                        func: default_func_id,
                        receiver: Operand::Copy(self.value_place(self_local)),
                        frame: crate::BoundFrame::Explicit(bcu_templates),
                    },
                );
                return Ok(());
            }
            if self
                .binding_id_for_path(expr_id, &segments[0])
                .is_some()
                || self.is_default_receiver_root(expr_id, segments)
            {
                self.lower_multi_segment_path_as_field_chain(expr_id, segments, dest)?;
                return Ok(());
            }
            if let Some(variant) = self.enum_variant_constant(expr_id)? {
                self.assign_constant(dest, variant);
                return Ok(());
            }
            self.assign_constant(dest, Constant::Null);
            return Ok(());
        }

        let name = &segments[0];

        if let Some(place) = self.place_for_path(expr_id, name) {
            return self.read_into(expr_id, place, dest);
        }
        if self.binding_id_for_path(expr_id, name).is_some() {
            return Err(self.internal_error(&format!("unresolved local: {name}"), expr_id));
        }
        if let Some(root) = self.tir_global_root(expr_id) {
            let global_id = self.interner.intern_global(root.binding);
            self.assign_constant(dest, Constant::GlobalItem(global_id));
            return Ok(());
        }

        let span_start = self
            .source_map
            .as_ref()
            .map(|sm| sm.expr_span(expr_id).start())
            .unwrap_or_default();

        let resolved = resolve_name_at_in_scope(
            self.db,
            self.file,
            span_start,
            name,
            self.scope_func_name.as_ref(),
        );
        match resolved {
            ResolvedName::Item(def) => {
                self.lower_item_ref(expr_id, def, dest)?;
            }
            ResolvedName::Builtin(def) => {
                self.lower_item_ref(expr_id, def, dest)?;
            }
            ResolvedName::Local { .. } | ResolvedName::Unknown => {
                self.tir_expr_type(expr_id)?;
                self.assign_constant(dest, Constant::Null);
            }
        }
        Ok(())
    }

    fn path_receiver_ty(&self, path: AstExprId, receiver_segments: &[Name]) -> Lowered<RuntimeTy> {
        debug_assert!(receiver_segments.len() > 1);
        self.tir_path_segment_type(path, receiver_segments.len() - 1)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
            .ok_or_else(|| {
                self.internal_error("no type recorded for the receiver of a method", path)
            })
    }

    fn path_chain_root(
        &mut self,
        expr_id: AstExprId,
        segments: &[Name],
    ) -> Lowered<Option<(Place, RuntimeTy)>> {
        if let Some(place) = self
            .place_for_path(expr_id, &segments[0])
            .map(|root| self.root_at_read_type(expr_id, root))
        {
            let ty = match place {
                Place::Local(root_local) | Place::Deref(CellId::Local(root_local)) => {
                    self.local_decl_ty(root_local)
                }
                Place::Deref(CellId::Capture(_)) => {
                    self.path_root_ty(expr_id).ok_or_else(|| {
                        self.internal_error(
                            "the checker recorded no type for a captured path root",
                            expr_id,
                        )
                    })?
                }
                Place::Capture(_) | Place::Field { .. } | Place::Index { .. } => {
                    unreachable!("path roots are locals or the values in cells")
                }
            };
            Ok(Some((place, ty)))
        } else if let Some(root_local) = self.load_top_level_let_root(expr_id)? {
            let ty = self.local_decl_ty(root_local);
            Ok(Some((Place::Local(root_local), ty)))
        } else if self.is_default_receiver_root(expr_id, segments)
            && let Some(self_local) = self.self_local()
        {
            let place = self.value_place(self_local);
            let ty = self
                .path_root_ty(expr_id)
                .unwrap_or_else(|| self.local_decl_ty(self_local));
            Ok(Some((place, ty)))
        } else {
            Ok(None)
        }
    }

    fn lower_multi_segment_path_as_field_chain(
        &mut self,
        expr_id: AstExprId,
        segments: &[Name],
        dest: Place,
    ) -> Lowered<()> {
        let Some((mut current_place, mut current_ty)) = self.path_chain_root(expr_id, segments)?
        else {
            self.assign_constant(dest, Constant::Null);
            return Ok(());
        };

        let mut skip_next_segment = false;
        for (offset, seg) in segments[1..].iter().enumerate() {
            if skip_next_segment {
                skip_next_segment = false;
                continue;
            }
            let seg_idx = offset + 1;
            let is_last = seg_idx + 1 == segments.len();
            let interface_prefix =
                self.interface_receiver_for_path_prefix(expr_id, seg_idx - 1, seg);
            if let Some((tn, class_type_args)) =
                self.class_receiver_for_path_prefix(expr_id, seg_idx - 1, &current_ty)
            {
                let class = self.class_ref_of(&tn)?;
                if let Some(slot) = self.class_field_slot(class, seg, &class_type_args) {
                    if is_last {
                        current_place = Place::Field {
                            base: Box::new(current_place),
                            field: slot.index,
                        };
                        current_ty = slot.ty;
                    } else {
                        let read_ty = self.path_segment_ty(expr_id, seg_idx);
                        (current_place, current_ty) =
                            self.project_field_slot(current_place, &slot, read_ty);
                    }
                    continue;
                }
                if !is_last {
                    let qualified = Name::new(format!("{}.{}", seg, segments[seg_idx + 1]));
                    if let Some(slot) = self.class_field_slot(class, &qualified, &class_type_args) {
                        current_place = Place::Field {
                            base: Box::new(current_place),
                            field: slot.index,
                        };
                        current_ty = slot.ty;
                        skip_next_segment = true;
                        continue;
                    }
                }
            }

            let target_ty = self.path_segment_ty(expr_id, seg_idx).ok_or_else(|| {
                self.internal_error("the checker recorded no type for a path segment", expr_id)
            })?;
            let target_place = if is_last {
                dest.clone()
            } else {
                Place::local(self.checked_temp(target_ty.clone()))
            };
            let base_local =
                self.operand_to_local(Operand::Copy(current_place.clone()), current_ty.clone());
            if let Some((iface_tn, iface_type_args, iface_assoc)) = interface_prefix
                && self.try_lower_interface_field_access(
                    base_local,
                    &iface_tn,
                    &iface_type_args,
                    &iface_assoc,
                    seg,
                    &target_place,
                )
            {
                if is_last {
                    return Ok(());
                }
                current_place = target_place;
                current_ty = target_ty;
                continue;
            }
            if let RuntimeTy::Interface(tn, _, _) = &current_ty {
                return Err(self.internal_error(
                    &format!(
                        "MIR failed to resolve field access \
                         .{seg} against interface '{}': TIR recorded no virtual-field \
                         view for it",
                        tn.name(),
                    ),
                    expr_id,
                ));
            }
            let key_local = self.temp(RuntimeTy::String);
            self.assign_constant(Place::local(key_local), Constant::String(seg.to_string()));
            self.emit_map_call(
                Operand::Copy(current_place),
                Operand::Copy(Place::local(key_local)),
                IndexAccess::Read(target_place.clone()),
            )?;
            if is_last {
                return Ok(());
            }
            current_place = target_place;
            current_ty = target_ty;
        }

        let read_ty = match segments.len() {
            1 => self.path_root_ty(expr_id),
            len => self.path_segment_ty(expr_id, len - 1),
        };
        match read_ty {
            Some(read_ty) => self.read_at(current_place, &read_ty, dest),
            None => self.assign_operand(dest, Operand::Copy(current_place)),
        }
        Ok(())
    }

    fn enum_variant_constant(&mut self, expr_id: AstExprId) -> Lowered<Option<Constant>> {
        let Tir2Ty::EnumVariant(qtn, variant) = self.tir_expr_type(expr_id)? else {
            return Ok(None);
        };
        let enum_ref = self.enum_ref_of(qtn)?;
        let index = self.enum_variant_index(enum_ref, variant)?;
        Ok(Some(Constant::EnumVariant {
            enum_ref: self.interner.intern_enum(enum_ref),
            index,
        }))
    }

    fn lower_item_ref(
        &mut self,
        expr_id: AstExprId,
        def: Definition<'db>,
        dest: Place,
    ) -> Lowered<()> {
        if let Some(variant) = self.enum_variant_constant(expr_id)? {
            self.assign_constant(dest, variant);
            return Ok(());
        }
        let constant = match def {
            Definition::Function(func) => {
                let value = self.function_item_value(expr_id, DeclRef::Source(func))?;
                self.builder.assign(dest, value);
                return Ok(());
            }
            Definition::Let(binding) => {
                let global_id = self.interner.intern_global(DeclRef::Source(binding));
                Constant::GlobalItem(global_id)
            }
            Definition::Class(_)
            | Definition::Enum(_)
            | Definition::Interface(_)
            | Definition::TypeAlias(_) => {
                return Err(
                    self.internal_error("a type declaration referenced as a value", expr_id)
                );
            }
        };
        self.assign_constant(dest, constant);
        Ok(())
    }
}

impl LoweringContext<'_, '_> {
    fn convert_binop(op: AstBinaryOp) -> Option<BinOp> {
        match op {
            AstBinaryOp::Add => Some(BinOp::Add),
            AstBinaryOp::Sub => Some(BinOp::Sub),
            AstBinaryOp::Mul => Some(BinOp::Mul),
            AstBinaryOp::Div => Some(BinOp::Div),
            AstBinaryOp::Mod => Some(BinOp::Mod),
            AstBinaryOp::Eq => Some(BinOp::Eq),
            AstBinaryOp::Ne => Some(BinOp::Ne),
            AstBinaryOp::Lt => Some(BinOp::Lt),
            AstBinaryOp::Le => Some(BinOp::Le),
            AstBinaryOp::Gt => Some(BinOp::Gt),
            AstBinaryOp::Ge => Some(BinOp::Ge),
            AstBinaryOp::BitAnd => Some(BinOp::BitAnd),
            AstBinaryOp::BitOr => Some(BinOp::BitOr),
            AstBinaryOp::BitXor => Some(BinOp::BitXor),
            AstBinaryOp::Shl => Some(BinOp::Shl),
            AstBinaryOp::Shr => Some(BinOp::Shr),
            AstBinaryOp::And | AstBinaryOp::Or => None,
            AstBinaryOp::NullCoalesce => None,
        }
    }

    fn lower_operator(&mut self, expr_id: AstExprId, expr: &AstExpr, dest: Place) -> Lowered<()> {
        let result_ty = self.expr_ty(expr_id)?;
        let computed = match &result_ty {
            RuntimeTy::Literal(value, _) => Some(contract::literal_constant(value)),
            _ => None,
        };
        let applied = match contract::operand_kind(&result_ty) {
            Some(kind) if computed.is_some() => Place::local(self.builder.temp(kind.ty())),
            _ => dest.clone(),
        };
        match *expr {
            AstExpr::Binary { op, lhs, rhs } => {
                self.lower_binary(expr_id, op, lhs, rhs, applied)?;
            }
            AstExpr::Unary { op, expr } => self.lower_unary(expr_id, op, expr, applied)?,
            _ => return Err(self.internal_error("not an operator", expr_id)),
        }
        if let Some(constant) = computed
            && !self.builder.is_current_terminated()
        {
            self.assign_constant(dest, constant);
        }
        Ok(())
    }

    fn lower_binary(
        &mut self,
        expr_id: AstExprId,
        op: AstBinaryOp,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        match op {
            AstBinaryOp::And => {
                return self.lower_short_circuit(expr_id, lhs, rhs, dest, true);
            }
            AstBinaryOp::Or => {
                return self.lower_short_circuit(expr_id, lhs, rhs, dest, false);
            }
            _ => {}
        }

        if matches!(op, AstBinaryOp::Add)
            && let Some(parts) = self.string_concat_parts(expr_id)?
        {
            let operands = parts
                .into_iter()
                .map(|part| self.lower_to_operand(part))
                .collect::<Lowered<Vec<_>>>()?;
            self.assign_typed(dest, Rvalue::ConcatStrings(operands), &RuntimeTy::String);
            return Ok(());
        }

        let Some(mir_op) = Self::convert_binop(op) else {
            return Err(self.internal_error("unsupported binary op", expr_id));
        };
        let lhs_ty = self.expr_ty(lhs)?;
        let rhs_ty = self.expr_ty(rhs)?;

        if matches!(mir_op, BinOp::Eq | BinOp::Ne)
            && (matches!(lhs_ty, RuntimeTy::Null) || matches!(rhs_ty, RuntimeTy::Null))
        {
            let left = self.lower_to_operand(lhs)?;
            let right = self.lower_to_operand(rhs)?;
            let tested = if matches!(lhs_ty, RuntimeTy::Null) {
                right
            } else {
                left
            };
            self.assign_null_test(dest, tested, matches!(mir_op, BinOp::Ne));
            return Ok(());
        }

        if let Some(kind) = Self::typed_operator(mir_op, &lhs_ty, &rhs_ty) {
            let left = self.lower_to_operand(lhs)?;
            let right = self.lower_to_operand(rhs)?;
            self.assign_typed_operator(dest, mir_op, kind, [(left, &lhs_ty), (right, &rhs_ty)]);
            return Ok(());
        }

        if matches!(mir_op, BinOp::Eq | BinOp::Ne) {
            return self.lower_equality_via_driver(op, lhs, rhs, dest);
        }
        if let Some(method) = Self::ordering_method(op) {
            return self.lower_ordering_via_virtual_call(method, lhs, rhs, dest);
        }
        let lhs_op = self.lower_to_operand(lhs)?;
        let rhs_op = self.lower_to_operand(rhs)?;
        let result_ty = self.expr_ty(expr_id)?;
        self.lower_binary_via_interface(
            expr_id, mir_op, lhs_op, rhs_op, rhs, &rhs_ty, &result_ty, dest,
        )
    }

    fn typed_operator(op: BinOp, left: &RuntimeTy, right: &RuntimeTy) -> Option<OperandKind> {
        use OperandKind::{Bigint, Float, Int};
        let (left, right) = (
            contract::operand_kind(left)?,
            contract::operand_kind(right)?,
        );
        let kind = match (left, right) {
            _ if left == right => left,
            _ if op.is_comparison() => return None,
            (Int, Float) | (Float, Int) => Float,
            (Int, Bigint) | (Bigint, Int) => Bigint,
            _ => return None,
        };
        op.typed_name(kind).map(|_| kind)
    }

    fn assign_typed_operator(
        &mut self,
        dest: Place,
        op: BinOp,
        kind: OperandKind,
        operands: [(Operand, &RuntimeTy); 2],
    ) {
        let [left, right] = operands.map(|(operand, ty)| match contract::operand_kind(ty) {
            Some(from) if from != kind => {
                let converted = self.builder.temp(kind.ty());
                self.builder.assign(
                    Place::local(converted),
                    Rvalue::Convert {
                        from,
                        to: kind,
                        operand,
                    },
                );
                Operand::Copy(Place::local(converted))
            }
            _ => operand,
        });
        let res_ty = self.interner.resolve_runtime_ty(&op.result_ty(kind));
        self.assign_typed(
            dest,
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            },
            &res_ty,
        );
    }

    fn holds_as_is(&self, dest: &Place, ty: &RuntimeTy) -> bool {
        crate::dispatch::place_ty(self.interner, self.builder.declared(), dest)
            .is_none_or(|declared| self.hir_facts().equivalent(declared.as_ty(), ty.as_ty()))
    }

    fn assign_typed(&mut self, dest: Place, value: Rvalue, ty: &RuntimeTy) {
        if self.holds_as_is(&dest, ty) {
            self.builder.assign(dest, value);
        } else {
            let temp = self.temp(ty.clone());
            self.builder.assign(Place::local(temp), value);
            self.assign_value(dest, Operand::Copy(Place::local(temp)), ty);
        }
    }

    fn assign_null_test(&mut self, dest: Place, tested: Operand, negate: bool) {
        let test = Rvalue::IsType {
            operand: tested,
            test: TypeTest::Template(crate::TyTemplate::Null),
        };
        let value = if negate {
            let is_null = self.temp(RuntimeTy::Bool);
            self.builder.assign(Place::local(is_null), test);
            Rvalue::UnaryOp {
                op: crate::UnaryOp::Not,
                operand: Operand::Copy(Place::local(is_null)),
            }
        } else {
            test
        };
        self.assign_typed(dest, value, &RuntimeTy::Bool);
    }

    fn binary_op_interface(op: BinOp) -> Option<(&'static str, &'static str, i64)> {
        Some(match op {
            BinOp::Add => ("Add", "add", 0),
            BinOp::Sub => ("Subtract", "sub", 1),
            BinOp::Mul => ("Multiply", "mul", 2),
            BinOp::Div => ("Divide", "div", 3),
            BinOp::Mod => ("Remainder", "rem", 4),
            BinOp::BitAnd => ("BitAnd", "bit_and", 5),
            BinOp::BitOr => ("BitOr", "bit_or", 6),
            BinOp::BitXor => ("BitXor", "bit_xor", 7),
            BinOp::Shl => ("ShiftLeft", "shl", 8),
            BinOp::Shr => ("ShiftRight", "shr", 9),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => return None,
        })
    }

    fn is_statically_dispatchable_rhs_member(ty: &Tir2Ty, generic_params: &[ParamTy]) -> bool {
        let concrete_head = matches!(
            ty,
            Tir2Ty::Int
                | Tir2Ty::Bigint
                | Tir2Ty::Float
                | Tir2Ty::String
                | Tir2Ty::Bool
                | Tir2Ty::Null
                | Tir2Ty::Uint8Array
                | Tir2Ty::Type
                | Tir2Ty::Resource
                | Tir2Ty::PromptAst
                | Tir2Ty::Class(..)
                | Tir2Ty::Enum(_)
                | Tir2Ty::List(_)
                | Tir2Ty::Map { .. }
                | Tir2Ty::Tuple(_)
                | Tir2Ty::TypeVar(_)
        );
        if !concrete_head {
            return false;
        }
        !baml_type::contains_ty_where(ty, &|sub| match sub {
            Tir2Ty::TypeVar(param) => !generic_params.contains(param),
            Tir2Ty::AssociatedTypeProjection { .. } | Tir2Ty::Error => true,
            _ => false,
        })
    }

    fn collect_rhs_dispatch_members(
        &self,
        rhs_expr: AstExprId,
        generic_params: &[ParamTy],
    ) -> Lowered<(Vec<Tir2Ty>, bool)> {
        let raw_ty = self.tir_expr_type(rhs_expr)?;
        let normalized = self.resolve_ty_projections(raw_ty);
        let mut members = Vec::new();
        let mut has_open = false;
        let mut seen_aliases = Vec::new();
        self.collect_rhs_dispatch_members_rec(
            &normalized,
            generic_params,
            &mut seen_aliases,
            &mut members,
            &mut has_open,
        );
        Ok((members, has_open))
    }

    fn collect_rhs_dispatch_members_rec(
        &self,
        ty: &Tir2Ty,
        generic_params: &[ParamTy],
        seen_aliases: &mut Vec<DeclName>,
        members: &mut Vec<Tir2Ty>,
        has_open: &mut bool,
    ) {
        match ty {
            Tir2Ty::Union(parts) => {
                if parts.is_empty() {
                    *has_open = true;
                    return;
                }
                for part in parts {
                    self.collect_rhs_dispatch_members_rec(
                        part,
                        generic_params,
                        seen_aliases,
                        members,
                        has_open,
                    );
                }
            }
            Tir2Ty::TypeAlias(name) => {
                if seen_aliases.contains(name) {
                    *has_open = true;
                    return;
                }
                let Some(target) = self.resolved_aliases.aliases.get(name) else {
                    *has_open = true;
                    return;
                };
                seen_aliases.push(name.clone());
                let unfolded = self.resolve_ty_projections(target);
                self.collect_rhs_dispatch_members_rec(
                    &unfolded,
                    generic_params,
                    seen_aliases,
                    members,
                    has_open,
                );
                seen_aliases.pop();
            }
            Tir2Ty::GenericTypeAlias(name, args) => {
                if seen_aliases.contains(name) {
                    *has_open = true;
                    return;
                }
                let Some((params, body)) = self.resolved_aliases.generic_aliases.get(name) else {
                    *has_open = true;
                    return;
                };
                seen_aliases.push(name.clone());
                let bindings = baml_type::unify::bind_type_vars(params, args);
                let target = baml_type::unify::substitute_ty(body, &bindings);
                let unfolded = self.resolve_ty_projections(&target);
                self.collect_rhs_dispatch_members_rec(
                    &unfolded,
                    generic_params,
                    seen_aliases,
                    members,
                    has_open,
                );
                seen_aliases.pop();
            }
            other => {
                let widened = match other {
                    Tir2Ty::Literal(lit, _) => {
                        Tir2Ty::from_primitive(baml_type::PrimitiveType::from_literal(lit))
                    }
                    Tir2Ty::EnumVariant(head, _) => Tir2Ty::Enum(head.clone()),
                    Tir2Ty::Class(head, args) if args.is_empty() => {
                        match head.builtin_primitive(self.lang()) {
                            Some(prim) => Tir2Ty::from_primitive(prim),
                            None => other.clone(),
                        }
                    }
                    _ => other.clone(),
                };
                if Self::is_statically_dispatchable_rhs_member(&widened, generic_params) {
                    if !members.contains(&widened) {
                        members.push(widened);
                    }
                } else {
                    *has_open = true;
                }
            }
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn lower_binary_via_interface(
        &mut self,
        at: AstExprId,
        mir_op: BinOp,
        lhs_op: Operand,
        rhs_op: Operand,
        rhs_expr: AstExprId,
        rhs_ty: &RuntimeTy,
        result_ty: &RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        let Some((iface_name, method_name, op_tag)) = Self::binary_op_interface(mir_op) else {
            return Err(self.internal_error("unsupported binary op", at));
        };
        let generic_params = self.enclosing_generic_params();
        let (members, has_open) = self.collect_rhs_dispatch_members(rhs_expr, &generic_params)?;

        if !has_open && let [member] = members.as_slice() {
            let iface = tir2_interface_to_template(
                &self.baml_decl("ops", iface_name),
                std::slice::from_ref(member),
                &[],
                &self.runtime(),
                &generic_params,
            );
            self.emit_operator_call_into(
                iface,
                method_name,
                vec![lhs_op, rhs_op],
                result_ty,
                dest,
            )?;
            return Ok(());
        }

        if members.is_empty() {
            self.lower_via_ops_driver(
                "__dispatch_binary",
                vec![Operand::Constant(Constant::Int(op_tag)), lhs_op, rhs_op],
                result_ty,
                dest,
            );
            return Ok(());
        }

        let rhs_local = self.operand_to_local(rhs_op, rhs_ty.clone());
        let call_dest = self.call_destination(&dest, result_ty);
        let bb_join = self.builder.create_block();
        let iface_decl = self.baml_decl("ops", iface_name);

        for (i, member) in members.iter().enumerate() {
            let is_last_closed = !has_open && i + 1 == members.len();
            let bb_next = if is_last_closed {
                None
            } else {
                let bb_arm = self.builder.create_block();
                let bb_next = self.builder.create_block();
                let template = tir2_to_template(member, &self.runtime(), &generic_params);
                let test = self.type_test(template)?;
                let cond = self.temp(RuntimeTy::Bool);
                self.builder.assign(
                    Place::local(cond),
                    Rvalue::IsType {
                        operand: Operand::Copy(Place::local(rhs_local)),
                        test,
                    },
                );
                self.builder
                    .branch(Operand::Copy(Place::local(cond)), bb_arm, bb_next);
                self.builder.set_current_block(bb_arm);
                Some(bb_next)
            };

            let member_runtime_ty = self.runtime().convert(member);
            let narrowed_rhs =
                Operand::Copy(self.value_at(Place::local(rhs_local), member_runtime_ty));
            let iface = tir2_interface_to_template(
                &iface_decl,
                std::slice::from_ref(member),
                &[],
                &self.runtime(),
                &generic_params,
            );
            self.emit_operator_call(
                iface,
                method_name,
                vec![lhs_op.clone(), narrowed_rhs],
                result_ty.clone(),
                call_dest.clone(),
            )?;
            if !self.builder.is_current_terminated() {
                self.builder.goto(bb_join);
            }

            if let Some(bb_next) = bb_next {
                self.builder.set_current_block(bb_next);
            }
        }

        if has_open {
            self.lower_via_ops_driver(
                "__dispatch_binary",
                vec![
                    Operand::Constant(Constant::Int(op_tag)),
                    lhs_op,
                    Operand::Copy(Place::local(rhs_local)),
                ],
                result_ty,
                call_dest.clone(),
            );
            if !self.builder.is_current_terminated() {
                self.builder.goto(bb_join);
            }
        }

        self.builder.set_current_block(bb_join);
        if call_dest != dest {
            self.assign_value(dest, Operand::Copy(call_dest), result_ty);
        }
        Ok(())
    }

    fn lower_equality_via_driver(
        &mut self,
        op: AstBinaryOp,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let lhs_ty = self.tir_expr_type(lhs)?;
        let rhs_ty = self.tir_expr_type(rhs)?;
        let resolved = Some(lhs_ty)
            .filter(|lhs_ty| *lhs_ty == rhs_ty && has_closed_implementations(lhs_ty))
            .and_then(|ty| {
                crate::dispatch::structural_default(
                    self.db,
                    &Tir2Ty::from(self.runtime().convert(ty)),
                    &self.baml_decl("ops", "Equals"),
                    &Name::new("eq"),
                )
            });
        let lhs_op = self.lower_to_operand(lhs)?;
        let rhs_op = self.lower_to_operand(rhs)?;
        let bool_ty = RuntimeTy::Bool;
        let result = if matches!(op, AstBinaryOp::Eq) {
            self.call_destination(&dest, &bool_ty)
        } else {
            Place::local(self.checked_temp(bool_ty.clone()))
        };
        if let Some(resolved) = resolved {
            let mut args = self.emit_frame_type_arg_ops(&resolved.frame);
            args.extend([lhs_op, rhs_op]);
            self.emit_direct_call(
                resolved.func,
                args,
                resolved.frame.len(),
                None,
                false,
                bool_ty.clone(),
                result.clone(),
            )?;
        } else {
            self.lower_via_ops_driver(
                "equals_equals",
                vec![lhs_op, rhs_op],
                &bool_ty,
                result.clone(),
            );
        }
        if matches!(op, AstBinaryOp::Ne) {
            let value = Rvalue::UnaryOp {
                op: crate::UnaryOp::Not,
                operand: Operand::Copy(result),
            };
            self.assign_typed(dest, value, &bool_ty);
        } else if result != dest {
            self.assign_value(dest, Operand::Copy(result), &bool_ty);
        }
        Ok(())
    }

    fn lower_via_ops_driver(
        &mut self,
        driver: &str,
        args: Vec<Operand>,
        result_ty: &RuntimeTy,
        dest: Place,
    ) {
        let driver_fn = self.lang_function(baml_base::LangPackage::Baml, &["ops"], driver);
        let driver_id = self.interner.intern_func(driver_fn);
        let callee = Operand::Constant(Constant::Function(driver_id));
        let call_dest = self.call_destination(&dest, result_ty);
        let resume = self.builder.create_block();
        self.builder.call(callee, args, call_dest.clone(), resume);
        self.builder.set_current_block(resume);
        if call_dest != dest {
            self.assign_value(dest, Operand::Copy(call_dest), result_ty);
        }
    }

    fn call_destination(&mut self, dest: &Place, ty: &RuntimeTy) -> Place {
        if matches!(dest, Place::Local(_)) && self.holds_as_is(dest, ty) {
            dest.clone()
        } else {
            Place::local(self.checked_temp(ty.clone()))
        }
    }

    fn string_concat_parts(&self, expr_id: AstExprId) -> Lowered<Option<Vec<AstExprId>>> {
        let mut parts = Vec::new();
        let mut node = expr_id;
        loop {
            match self.body.exprs[node] {
                AstExpr::Binary {
                    op: AstBinaryOp::Add,
                    lhs,
                    rhs,
                } if self.is_string_add(node, lhs, rhs, node == expr_id)? => {
                    parts.push(rhs);
                    node = lhs;
                }
                _ => {
                    parts.push(node);
                    break;
                }
            }
        }
        if parts.len() < 3 {
            return Ok(None);
        }
        parts.reverse();
        Ok(Some(parts))
    }

    fn is_string_add(
        &self,
        expr_id: AstExprId,
        lhs: AstExprId,
        rhs: AstExprId,
        is_root: bool,
    ) -> Lowered<bool> {
        if !is_root && matches!(self.expr_ty(expr_id)?, RuntimeTy::Literal(..)) {
            return Ok(false);
        }
        Ok(Self::is_string_ty(self.lang(), &self.expr_ty(lhs)?)
            && Self::is_string_ty(self.lang(), &self.expr_ty(rhs)?))
    }

    fn is_string_ty(lang: baml_base::LangRoots, ty: &RuntimeTy) -> bool {
        match ty {
            RuntimeTy::String | RuntimeTy::Literal(baml_base::Literal::String(_), _) => true,
            RuntimeTy::Class(name, args) if args.is_empty() => {
                name.builtin_primitive(lang) == Some(PrimitiveType::String)
            }
            RuntimeTy::Union(members) => {
                !members.is_empty()
                    && members
                        .iter()
                        .all(|member| Self::is_string_ty(lang, member))
            }
            _ => false,
        }
    }

    fn ordering_method(op: AstBinaryOp) -> Option<&'static str> {
        match op {
            AstBinaryOp::Lt => Some("lt"),
            AstBinaryOp::Le => Some("le"),
            AstBinaryOp::Gt => Some("gt"),
            AstBinaryOp::Ge => Some("ge"),
            _ => None,
        }
    }

    fn lower_ordering_via_virtual_call(
        &mut self,
        method: &str,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let lhs_op = self.lower_to_operand(lhs)?;
        let rhs_op = self.lower_to_operand(rhs)?;
        let iface = tir2_interface_to_template(
            &self.baml_decl("ops", "Compare"),
            &[],
            &[],
            &self.runtime(),
            &[],
        );
        let bool_ty = RuntimeTy::Bool;
        self.emit_operator_call_into(iface, method, vec![lhs_op, rhs_op], &bool_ty, dest)?;
        Ok(())
    }

    fn lower_negate_via_virtual_call(
        &mut self,
        expr_id: AstExprId,
        operand: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let operand_op = self.lower_to_operand(operand)?;
        let iface = tir2_interface_to_template(
            &self.baml_decl("ops", "Negate"),
            &[],
            &[],
            &self.runtime(),
            &[],
        );
        let result_ty = self.expr_ty(expr_id)?;
        self.emit_operator_call_into(iface, "neg", vec![operand_op], &result_ty, dest)?;
        Ok(())
    }

    fn lower_short_circuit(
        &mut self,
        _expr_id: AstExprId,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
        is_and: bool,
    ) -> Lowered<()> {
        let result = Place::Local(self.temp(RuntimeTy::Bool));
        let lhs_op = self.lower_condition_operand(lhs)?;
        let bb_rhs = self.builder.create_block();
        let bb_decided = self.builder.create_block();
        let bb_join = self.builder.create_block();
        if is_and {
            self.builder.branch(lhs_op, bb_rhs, bb_decided);
        } else {
            self.builder.branch(lhs_op, bb_decided, bb_rhs);
        }

        self.builder.set_current_block(bb_rhs);
        let rhs_op = self.lower_condition_operand(rhs)?;
        self.assign_operand(result.clone(), rhs_op);
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_decided);
        self.assign_constant(result.clone(), Constant::Bool(!is_and));
        self.builder.goto(bb_join);

        self.builder.set_current_block(bb_join);
        self.assign_value(dest, Operand::Copy(result), &RuntimeTy::Bool);
        Ok(())
    }

    fn lower_null_coalesce(
        &mut self,
        expr_id: AstExprId,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let result_ty = self.expr_ty(expr_id)?;
        let result = Place::local(self.checked_temp(result_ty.clone()));
        let lhs_ty = self.expr_ty(lhs)?;
        let lhs_op = self.lower_to_operand(lhs)?;
        let lhs_local = self.operand_to_local(lhs_op, lhs_ty);
        let present_ty = self.present_ty(expr_id)?;
        let bb_null = self.builder.create_block();
        let bb_present = self.builder.create_block();
        let bb_join = self.builder.create_block();
        self.emit_null_test(lhs_local, bb_null, bb_present);

        self.builder.set_current_block(bb_present);
        if matches!(present_ty, RuntimeTy::Never) {
            self.builder.unreachable();
        } else {
            let present = self.value_at(Place::local(lhs_local), present_ty.clone());
            self.assign_value(result.clone(), Operand::Copy(present), &present_ty);
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_null);
        self.lower_expr(rhs, result.clone())?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_join);
        self.assign_value(dest, Operand::Copy(result), &result_ty);
        Ok(())
    }

    fn lower_optional_chain(
        &mut self,
        _expr_id: AstExprId,
        inner: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let bb_null = self.builder.create_block();
        let bb_join = self.builder.create_block();

        self.chain_null_exits.push(bb_null);

        self.lower_expr(inner, dest.clone())?;

        self.chain_null_exits.pop();

        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_null);
        self.assign_constant(dest, Constant::Null);
        self.builder.goto(bb_join);

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    fn lower_assign_optional_chain(
        &mut self,
        inner_target: AstExprId,
        value: AstExprId,
    ) -> Lowered<()> {
        let bb_null = self.builder.create_block();
        let bb_join = self.builder.create_block();

        self.chain_null_exits.push(bb_null);

        let place = self.lower_lvalue(inner_target)?;

        self.lower_expr(value, place)?;

        self.chain_null_exits.pop();

        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_null);
        self.builder.goto(bb_join);

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    fn lower_assign_op_optional_chain(
        &mut self,
        inner_target: AstExprId,
        op: AstAssignOp,
        value: AstExprId,
    ) -> Lowered<()> {
        let bb_null = self.builder.create_block();
        let bb_join = self.builder.create_block();

        self.chain_null_exits.push(bb_null);

        let place = self.lower_lvalue(inner_target)?;
        self.emit_assign_op(place, inner_target, op, value)?;

        self.chain_null_exits.pop();

        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_null);
        self.builder.goto(bb_join);

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    fn emit_assign_op(
        &mut self,
        place: Place,
        target: AstExprId,
        op: AstAssignOp,
        value: AstExprId,
    ) -> Lowered<()> {
        if let Place::Index {
            base,
            index,
            kind: IndexKind::Map,
        } = place
        {
            let current = Place::local(self.checked_temp(self.expr_ty(target)?));
            let receiver = Operand::Copy(*base);
            let key = Operand::Copy(Place::local(index));
            self.emit_map_call(
                receiver.clone(),
                key.clone(),
                IndexAccess::Read(current.clone()),
            )?;
            self.emit_assign_op(current.clone(), target, op, value)?;
            self.emit_map_call(receiver, key, IndexAccess::Store(Operand::Copy(current)))?;
            return Ok(());
        }
        let mir_op = Self::convert_assign_op(op);
        let present_ty = match &self.body.exprs[target] {
            AstExpr::Path(_) => self
                .inference
                .present_types
                .get(&target)
                .map(|ty| self.convert_tir_ty_for_runtime(ty.as_ty())),
            _ => None,
        };
        let target_ty = match present_ty {
            Some(ty) => ty,
            None => self.expr_ty(target)?,
        };
        let present = self.value_at(place.clone(), target_ty.clone());
        let current = Place::local(self.checked_temp(target_ty.clone()));
        self.assign_operand(current.clone(), Operand::Copy(present));
        let current = Operand::Copy(current);
        let value_ty = self.expr_ty(value)?;
        let rhs = self.lower_to_operand(value)?;
        match Self::typed_operator(mir_op, &target_ty, &value_ty) {
            Some(kind) => {
                self.assign_typed_operator(
                    place,
                    mir_op,
                    kind,
                    [(current, &target_ty), (rhs, &value_ty)],
                );
                Ok(())
            }
            None => self.lower_binary_via_interface(
                target, mir_op, current, rhs, value, &value_ty, &target_ty, place,
            ),
        }
    }

    fn lower_optional_member_access(
        &mut self,
        expr_id: AstExprId,
        base: AstExprId,
        field: &Name,
        dest: Place,
    ) -> Lowered<()> {
        let base_op = self.lower_to_operand(base)?;
        let base_ty = self.expr_ty(base)?;
        let base_local = self.operand_to_local(base_op, base_ty);
        let present_ty = self.present_ty(expr_id)?;
        self.lower_null_guarded(base_local, present_ty, dest, |this, present, dest, _| {
            this.lower_member_access_with_base(
                expr_id,
                base,
                field,
                dest,
                Some(&Operand::Copy(present)),
            )
        })
    }

    fn lower_null_guarded(
        &mut self,
        base_local: Local,
        present_ty: RuntimeTy,
        dest: Place,
        access: impl FnOnce(&mut Self, Place, Place, BlockId) -> Lowered<()>,
    ) -> Lowered<()> {
        let bb_access = self.builder.create_block();
        let (bb_null, bb_join) = match self.chain_null_exits.last() {
            Some(&bb_null) => (bb_null, None),
            None => {
                let bb_null = self.builder.create_block();
                (bb_null, Some(self.builder.create_block()))
            }
        };
        self.emit_null_test(base_local, bb_null, bb_access);
        self.builder.set_current_block(bb_access);
        let present = self.value_at(Place::local(base_local), present_ty);
        access(self, present, dest.clone(), bb_null)?;
        if let Some(bb_join) = bb_join {
            if !self.builder.is_current_terminated() {
                self.builder.goto(bb_join);
            }
            self.builder.set_current_block(bb_null);
            self.assign_constant(dest, Constant::Null);
            self.builder.goto(bb_join);
            self.builder.set_current_block(bb_join);
        }
        Ok(())
    }

    fn lower_optional_index(
        &mut self,
        expr_id: AstExprId,
        base: AstExprId,
        index: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let base_ty = self.expr_ty(base)?;
        let base_op = self.lower_to_operand(base)?;
        let base_local = self.operand_to_local(base_op, base_ty);
        let present_ty = self.present_ty(expr_id)?;
        self.lower_null_guarded(
            base_local,
            present_ty.clone(),
            dest,
            |this, present, dest, bb_null| {
                this.lower_optional_index_access(present, &present_ty, index, dest, bb_null)
            },
        )
    }

    fn lower_optional_index_access(
        &mut self,
        base: Place,
        base_ty: &RuntimeTy,
        index: AstExprId,
        dest: Place,
        bb_null: BlockId,
    ) -> Lowered<()> {
        let base_op = Operand::Copy(base);
        let index_ty = self.expr_ty(index)?;
        let index_op = self.lower_index_operand(index)?;
        if index_ty != index_ty.strip_null() {
            let test_local = self.temp(RuntimeTy::Bool);
            self.assign_null_test(Place::local(test_local), index_op.clone(), false);
            let bb_real = self.builder.create_block();
            self.builder
                .branch(Operand::Copy(Place::Local(test_local)), bb_null, bb_real);
            self.builder.set_current_block(bb_real);
        }
        self.emit_index_access(base_op, base_ty, index_op, index_ty, dest)?;
        Ok(())
    }

    fn lower_optional_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        use baml_type::normalize::TypeContext;
        let callee_ty = Tir2Ty::from(&self.expr_ty(callee)?);
        if !self.hir_facts().is_subtype(&Tir2Ty::null(), &callee_ty) {
            return self.lower_call(expr_id, callee, args, dest);
        }
        self.lower_unless_null(callee, dest, |this, dest| {
            let callee_expr = this.body.exprs[callee].clone();
            this.lower_call_with_callee(expr_id, callee, &callee_expr, args, dest)
        })
    }

    fn lower_unary(
        &mut self,
        expr_id: AstExprId,
        op: AstUnaryOp,
        expr: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        match op {
            AstUnaryOp::Not => {
                let operand = self.lower_condition_operand(expr)?;
                let value = Rvalue::UnaryOp {
                    op: crate::UnaryOp::Not,
                    operand,
                };
                self.assign_typed(dest, value, &RuntimeTy::Bool);
            }
            AstUnaryOp::Neg => match contract::operand_kind(&self.expr_ty(expr)?) {
                Some(kind @ (OperandKind::Int | OperandKind::Float | OperandKind::Bigint)) => {
                    let operand = self.lower_to_operand(expr)?;
                    let value = Rvalue::UnaryOp {
                        op: crate::UnaryOp::Neg(kind),
                        operand,
                    };
                    let kind_ty = self.interner.resolve_runtime_ty(&kind.ty());
                    self.assign_typed(dest, value, &kind_ty);
                }
                _ => self.lower_negate_via_virtual_call(expr_id, expr, dest)?,
            },
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum CallSiteBuiltinThunk {
    Log(LogLevel),
    CurrentPackage,
    Spawn,
}

enum LoweredCallee<'db> {
    Direct(FunctionRef<'db>),
    Value(Operand),
}

impl<'db> LoweringContext<'_, 'db> {
    fn call_trace_arg(&self, expr_id: AstExprId) -> Option<AstExprId> {
        match &self.body.exprs[expr_id] {
            AstExpr::Call { args, .. } | AstExpr::OptionalCall { args, .. } => args
                .iter()
                .find(|arg| {
                    arg.label
                        .as_ref()
                        .is_some_and(|label| label.as_str() == "$trace")
                })
                .map(|arg| arg.expr),
            _ => None,
        }
    }

    fn lower_call_arg_operands(
        &mut self,
        expr_id: AstExprId,
        args: &[AstExprId],
    ) -> Lowered<Vec<Operand>> {
        let Some(plan) = self.tir_call_plan(expr_id).cloned() else {
            return args
                .iter()
                .map(|&a| self.lower_to_operand(a))
                .collect::<Lowered<Vec<_>>>();
        };

        let provided_args: Vec<_> = plan.provided_args().collect();
        let trace_arg = self.call_trace_arg(expr_id);
        let mut lowered_args: FxHashMap<AstExprId, Operand> = FxHashMap::default();
        for &arg in args {
            if provided_args.contains(&arg) || trace_arg == Some(arg) {
                lowered_args.insert(arg, self.lower_to_operand(arg)?);
            }
        }

        let mut operands = plan
            .bindings
            .into_iter()
            .map(|binding| match binding {
                crate::inference_provider::ParamBinding::Provided { arg, .. } => {
                    lowered_args.remove(&arg).ok_or_else(|| {
                        self.internal_error(
                            "the call plan binds an argument the call expression does not have",
                            expr_id,
                        )
                    })
                }
                crate::inference_provider::ParamBinding::OmittedDefault { .. } => {
                    Ok(Operand::Constant(Constant::OmittedArg))
                }
            })
            .collect::<Lowered<Vec<_>>>()?;
        if let Some(trace_arg) = trace_arg {
            operands.push(
                lowered_args.remove(&trace_arg).ok_or_else(|| {
                    self.internal_error("trace attachment was not lowered", expr_id)
                })?,
            );
        }
        Ok(operands)
    }

    fn lower_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        if let AstExpr::OptionalMemberAccess { base, member } = self.body.exprs[callee].clone() {
            let member_call = AstExpr::MemberAccess { base, member };
            self.lower_optional_method_call(expr_id, callee, base, &member_call, args, dest)?;
            return Ok(());
        }
        let callee_expr = self.body.exprs[callee].clone();
        self.lower_call_with_callee(expr_id, callee, &callee_expr, args, dest)?;
        Ok(())
    }

    fn lower_optional_method_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        base: AstExprId,
        member_call: &AstExpr,
        args: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        self.lower_unless_null(base, dest, |this, dest| {
            this.lower_call_with_callee(expr_id, callee, member_call, args, dest)
        })
    }

    fn lower_unless_null(
        &mut self,
        tested: AstExprId,
        dest: Place,
        present: impl FnOnce(&mut Self, Place) -> Lowered<()>,
    ) -> Lowered<()> {
        let value = self.lower_to_operand(tested)?;
        let value_ty = self.expr_ty(tested)?;
        let value = self.operand_to_local(value, value_ty);
        let bb_present = self.builder.create_block();
        let shared_exit = self.chain_null_exits.last().copied();
        let bb_null = shared_exit.unwrap_or_else(|| self.builder.create_block());
        self.emit_null_test(value, bb_null, bb_present);

        self.builder.set_current_block(bb_present);
        let key = self.expr_metadata_key(tested);
        let outer = self.evaluated.insert(key, value);
        let lowered = present(self, dest.clone());
        match outer {
            Some(outer) => self.evaluated.insert(key, outer),
            None => self.evaluated.remove(&key),
        };
        lowered?;

        if shared_exit.is_none() {
            let bb_join = self.builder.create_block();
            if !self.builder.is_current_terminated() {
                self.builder.goto(bb_join);
            }
            self.builder.set_current_block(bb_null);
            self.assign_constant(dest, Constant::Null);
            self.builder.goto(bb_join);
            self.builder.set_current_block(bb_join);
        }
        Ok(())
    }

    fn lower_normalized_callee_operand(
        &mut self,
        call: AstExprId,
        callee: AstExprId,
        callee_expr: &AstExpr,
    ) -> Lowered<LoweredCallee<'db>> {
        if let AstExpr::MemberAccess { base, member } = callee_expr
            && matches!(
                &self.body.exprs[callee],
                AstExpr::OptionalMemberAccess { .. }
            )
        {
            let ty = self.expr_ty(callee)?;
            let tmp = self.checked_temp(ty);
            let member = member.clone();
            self.lower_member_access_with_base(callee, *base, &member, Place::local(tmp), None)?;
            return Ok(LoweredCallee::Value(Operand::Copy(Place::local(tmp))));
        }
        self.lower_callee_operand(call, callee)
    }

    fn lower_callee_operand(
        &mut self,
        call: AstExprId,
        callee: AstExprId,
    ) -> Lowered<LoweredCallee<'db>> {
        use crate::inference_provider::MemberResolution;
        let named = match self.inference.callee_resolution(callee) {
            Some(
                MemberResolution::Free { func }
                | MemberResolution::Method {
                    callee: MethodCallee::Inherent(func),
                    receiver: Receiver::Unbound,
                },
            ) => Some(*func),
            _ => None,
        };
        if let Some(func) = named
            && crate::signature::may_call_directly(
                self.db,
                func,
                self.call_trace_arg(call).is_some(),
            )
        {
            return Ok(LoweredCallee::Direct(func));
        }
        Ok(LoweredCallee::Value(self.lower_to_operand(callee)?))
    }

    fn callable_or(
        &mut self,
        resolution: Option<&crate::inference_provider::MemberResolution<'db>>,
        operand: impl FnOnce(&mut Self) -> Lowered<LoweredCallee<'db>>,
    ) -> Lowered<LoweredCallee<'db>> {
        match resolution.and_then(|r| r.callable(self.db)) {
            Some(item) => Ok(LoweredCallee::Direct(item)),
            None => operand(self),
        }
    }

    fn lower_call_with_callee(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        callee_expr: &AstExpr,
        args: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        use crate::inference_provider::MemberResolution;

        if self.try_lower_interface_item_call(expr_id, callee, args, &dest)? {
            return Ok(());
        }
        if let AstExpr::MemberAccess { base, member } = callee_expr
            && self.allows_interface_method_dispatch(callee)
        {
            let member_name = member.clone();
            let base_id = *base;
            if self.try_lower_interface_dispatch(
                expr_id,
                callee,
                base_id,
                &member_name,
                args,
                &dest,
            )? {
                return Ok(());
            }
        }
        if let AstExpr::Path(segments) = callee_expr
            && segments.len() == 2
            && self.is_default_receiver_root(callee, segments)
            && let Some((default_loc, frame_tys)) =
                self.default_delegation(expr_id, &segments[1])?
        {
            let default_id = self.interner.intern_func(DeclRef::Source(default_loc));
            let callee_op = Operand::Constant(Constant::Function(default_id));
            let Some(self_local) = self.self_local() else {
                return Err(self.internal_error(
                    "`default.<method>(..)` outside a method with `self`",
                    expr_id,
                ));
            };
            let mut all_args = self.emit_frame_type_arg_ops(&frame_tys);
            all_args.extend(self.lower_call_type_args(expr_id, None));
            let ntypeargs = all_args.len();
            all_args.push(Operand::Copy(self.value_place(self_local)));
            all_args.extend(self.lower_call_arg_operands(expr_id, args)?);
            let argument_layout = self.call_argument_layout(expr_id, all_args.len() - ntypeargs)?;
            let target = self.builder.create_block();
            self.emit_call(
                callee_op,
                all_args,
                ntypeargs,
                argument_layout,
                self.call_trace_arg(expr_id).is_some(),
                dest,
                target,
            )?;
            self.builder.set_current_block(target);
            return Ok(());
        }
        if let AstExpr::Path(segments) = callee_expr {
            if segments.len() >= 2
                && self.allows_interface_method_dispatch(callee)
                && let Some(recv_root) = self.path_receiver_root(callee, &segments[0])?
            {
                let method_name = segments.last().unwrap().clone();
                let prefix_idx = segments.len() - 2;
                let recv_seg_idx = if segments.len() == 2 { 0 } else { prefix_idx };
                let recv_tir_ty = self
                    .tir_path_segment_type(callee, recv_seg_idx)
                    .cloned()
                    .or_else(|| {
                        if segments.len() == 2
                            && segments[0].as_str() == "self"
                            && let Some(self_param) = self
                                .enclosing_generic_params()
                                .into_iter()
                                .find(|param| param.as_str() == "Self")
                            && self.facts.bounds().contains_key(&self_param)
                        {
                            Some(Tir2Ty::TypeVar(self_param))
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        if segments.len() == 2 {
                            self.lambda_param_tir_types.get(&segments[0]).cloned()
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        if segments.len() == 2 {
                            self.binding_id_for_path(callee, &segments[0])
                                .and_then(|bid| {
                                    self.source_param_tir_ty_for_binding(&segments[0], bid)
                                })
                        } else {
                            None
                        }
                    });
                let iface_dispatch_opt: Option<InterfaceTypeView> = if let Some(view) = self
                    .tir_path_final_resolution(callee)
                    .and_then(Self::virtual_method_view_of)
                {
                    Some(view)
                } else if segments.len() == 2 {
                    self.source_param_interface_view_for_name_at(callee, &segments[0], &method_name)
                        .or_else(|| {
                            recv_tir_ty.as_ref().and_then(|ty| {
                                self.interface_dispatch_target_for_member(ty, &method_name)
                            })
                        })
                } else {
                    recv_tir_ty
                        .as_ref()
                        .and_then(|ty| self.interface_dispatch_target_for_member(ty, &method_name))
                }
                .or_else(|| {
                    recv_tir_ty
                        .as_ref()
                        .and_then(|ty| self.dispatch_target_for_concrete(ty, &method_name))
                });
                if let Some(view) = iface_dispatch_opt
                    && self
                        .interface_ref_of_type_name(&view.0)
                        .and_then(|interface| self.interface_method_shape(interface, &method_name))
                        .is_none_or(|shape| shape.takes_self)
                    && let Some((decl_tn, decl_args, decl_assoc)) =
                        self.dispatch_view_for_call(&view, &method_name)
                {
                    let prefix_is_qualifier = segments.len() >= 3
                        && segments[prefix_idx].as_str() == view.0.name().as_str();
                    let receiver_segments_end = if prefix_is_qualifier {
                        prefix_idx
                    } else {
                        segments.len() - 1
                    };
                    let receiver_segments = &segments[..receiver_segments_end];
                    let recv_local =
                        self.lower_path_receiver_to_local(callee, receiver_segments, recv_root)?;
                    if self.emit_virtual_call(
                        recv_local,
                        &decl_tn,
                        &decl_args,
                        &decl_assoc,
                        &method_name,
                        expr_id,
                        args,
                        &dest,
                    )? {
                        return Ok(());
                    }
                }
            }
        }

        if let Some(op) = self.check_intrinsic(callee) {
            let arg_operands = self.lower_call_arg_operands(expr_id, args)?;
            let target = self.builder.create_block();
            let args = arg_operands
                .into_iter()
                .map(|operand| match (op, operand) {
                    (IntrinsicOp::Log(_), Operand::Constant(Constant::OmittedArg)) => {
                        Operand::Constant(Constant::Null)
                    }
                    (_, operand) => operand,
                })
                .collect();
            self.builder
                .push_statement(StatementKind::Intrinsic { op, args }, None);
            self.assign_constant(dest, Constant::Null);
            self.builder.goto(target);
            self.builder.set_current_block(target);
            return Ok(());
        }
        if self.check_spawn(callee) {
            let arg_operands = self.lower_call_arg_operands(expr_id, args)?;
            let target = self.builder.create_block();
            let plan_operand = arg_operands
                .into_iter()
                .next()
                .expect("__spawn takes exactly one (plan) argument");
            let (call_dest, projection) =
                self.call_result_place(dest, |this| this.expr_ty(expr_id))?;
            self.builder.spawn(plan_operand, call_dest.clone(), target);
            self.builder.set_current_block(target);
            self.store_call_result_in_new_block(call_dest, projection);
            return Ok(());
        }

        let (callee_val, receiver_op): (LoweredCallee<'db>, Option<Operand>) =
            if let AstExpr::MemberAccess { base, .. } = callee_expr {
                let normalized = |this: &mut Self| {
                    this.lower_normalized_callee_operand(expr_id, callee, callee_expr)
                };
                if self.tir_resolution(callee).is_some_and(|r| {
                    matches!(
                        r,
                        MemberResolution::Method { .. } | MemberResolution::Free { .. }
                    )
                }) {
                    let base_is_value = match &self.body.exprs[*base] {
                        AstExpr::Path(segments) if !segments.is_empty() => {
                            self.binding_id_for_path(*base, &segments[0]).is_some()
                                || self.path_root_is_top_level_let(*base)
                        }
                        _ => true,
                    };
                    let method_takes_self = self
                        .tir_resolution(callee)
                        .is_some_and(|r| self.resolution_takes_self(r, true));
                    let receiver_op = if base_is_value && method_takes_self {
                        let receiver_op = self.lower_to_operand(*base)?;
                        Some(self.null_free_receiver(callee, *base, receiver_op)?)
                    } else {
                        None
                    };
                    let resolution = self.tir_resolution(callee).cloned();
                    (
                        self.callable_or(resolution.as_ref(), normalized)?,
                        receiver_op,
                    )
                } else {
                    if self.tir_resolution(callee).is_none() {
                        return Err(self.internal_error(
                            "MIR found a method call TIR recorded no member resolution for",
                            callee,
                        ));
                    }
                    (normalized(self)?, None)
                }
            } else if let AstExpr::Path(segments) = callee_expr
                && segments.len() >= 2
                && let Some((resolution, ladder)) = self
                    .tir_path_final_resolution(callee)
                    .filter(|r| self.resolution_is_method_call(r))
                    .map(|r| (r.clone(), true))
                    .or_else(|| {
                        self.tir_resolution(callee)
                            .filter(|r| self.resolution_is_method_call(r))
                            .map(|r| (r.clone(), false))
                    })
            {
                let callee_op = self.callable_or(Some(&resolution), |this| {
                    this.lower_callee_operand(expr_id, callee)
                })?;
                let receiver_op = if !ladder {
                    self.path_receiver_root(callee, &segments[0])?
                        .map(Operand::Copy)
                } else if self.resolution_takes_self(&resolution, false) {
                    Some(self.path_receiver_operand(callee, &segments[..segments.len() - 1])?)
                } else {
                    None
                };
                (callee_op, receiver_op)
            } else {
                (self.lower_callee_operand(expr_id, callee)?, None)
            };
        let mut arg_operands: Vec<Operand> = receiver_op.into_iter().collect();
        arg_operands.extend(self.lower_call_arg_operands(expr_id, args)?);

        let target = self.builder.create_block();

        if self.is_current_package_intrinsic(callee, &callee_val) {
            self.builder.assign(dest, Rvalue::CurrentPackage);
            self.builder.goto(target);
            self.builder.set_current_block(target);
            return Ok(());
        }

        if let LoweredCallee::Direct(func) = &callee_val {
            if ["Array", "Map", "Uint8Array"].iter().any(|owner| {
                self.is_lang_method(*func, baml_base::LangPackage::Baml, owner, "length")
            }) {
                if let Some(receiver_operand) = arg_operands.first() {
                    let place = match receiver_operand {
                        Operand::Copy(p) | Operand::Move(p) => p.clone(),
                        Operand::Constant(_) => {
                            return Err(self.internal_error(
                                "a container's `length` has a constant receiver",
                                expr_id,
                            ));
                        }
                    };
                    self.builder.assign(dest, Rvalue::Len(place));
                    self.builder.goto(target);
                    self.builder.set_current_block(target);
                    return Ok(());
                }
            }
        }

        if let LoweredCallee::Direct(func) = &callee_val
            && let [arg] = args
            && arg_operands.len() == 1
            && self.is_lang_method(*func, baml_base::LangPackage::Baml, "String", "from")
            && let Some(rendering) = primitive_rendering(self.tir_expr_type(*arg)?)
        {
            match rendering {
                PrimitiveRendering::Itself => {
                    let value = arg_operands.into_iter().next().expect("one argument");
                    self.assign_operand(dest, value);
                    self.builder.goto(target);
                    self.builder.set_current_block(target);
                }
                PrimitiveRendering::Formatted => {
                    self.call_primitive_formatter(arg_operands, dest, target);
                }
            }
            return Ok(());
        }

        let callee_operand = match callee_val {
            LoweredCallee::Direct(func) => {
                let func_id = self.interner.intern_func(func);
                Operand::Constant(Constant::Function(func_id))
            }
            LoweredCallee::Value(op) => op,
        };

        let io_type_arg_count = self
            .io_callee(callee)
            .map(|fl| self.io_trailing_type_arg_count(fl));
        let is_io_call = io_type_arg_count.is_some();
        let call_type_arg_operands = self.lower_call_type_args(expr_id, io_type_arg_count);

        let owner_prefix_tys = self.call_plan_owner_prefix(expr_id, callee, &callee_operand)?;
        let receiver_class_type_arg_operands: Vec<Operand> = if !owner_prefix_tys.is_empty() {
            let generic_params = self.enclosing_generic_params();
            owner_prefix_tys
                .iter()
                .map(|ty_arg| self.load_type_value(ty_arg, &generic_params))
                .collect()
        } else {
            vec![]
        };

        let type_arg_operands: Vec<Operand> = if !receiver_class_type_arg_operands.is_empty() {
            let mut combined = receiver_class_type_arg_operands;
            combined.extend(call_type_arg_operands);
            combined
        } else {
            call_type_arg_operands
        };

        let argument_layout = self.call_argument_layout(expr_id, arg_operands.len())?;
        let (call_operands, call_ntypeargs) = crate::signature::direct_call_operands(
            self.interner,
            &callee_operand,
            type_arg_operands,
            arg_operands,
        );

        let (call_dest, projection) = self.call_result_place(dest, |this| this.expr_ty(expr_id))?;
        if is_io_call && matches!(callee_operand, Operand::Constant(Constant::Function(_))) {
            self.builder.call_with_type_args(
                callee_operand,
                call_operands,
                call_ntypeargs,
                false,
                call_dest.clone(),
                target,
            );
        } else {
            self.emit_call(
                callee_operand,
                call_operands,
                call_ntypeargs,
                argument_layout,
                self.call_trace_arg(expr_id).is_some(),
                call_dest.clone(),
                target,
            )?;
        }
        self.builder.set_current_block(target);
        self.store_call_result_in_new_block(call_dest, projection);
        Ok(())
    }

    fn path_callee_func_loc(&self, callee: AstExprId) -> Option<FunctionLoc<'db>> {
        let AstExpr::Path(segments) = &self.body.exprs[callee] else {
            return None;
        };
        if segments.len() == 1 {
            let span_start = self
                .source_map
                .as_ref()
                .map(|sm| sm.expr_span(callee).start())
                .unwrap_or_default();
            let resolved = resolve_name_at_in_scope(
                self.db,
                self.file,
                span_start,
                &segments[0],
                self.scope_func_name.as_ref(),
            );
            match resolved {
                ResolvedName::Builtin(Definition::Function(fl)) => Some(fl),
                ResolvedName::Item(Definition::Function(fl)) => Some(fl),
                _ => None,
            }
        } else {
            self.tir_path_final_resolution(callee)
                .and_then(|res| resolution_func_loc(res))
                .or_else(|| {
                    self.tir_resolution(callee)
                        .and_then(|res| resolution_func_loc(res))
                })
        }
    }

    fn member_callee_func_loc(&self, callee: AstExprId) -> Option<FunctionLoc<'db>> {
        self.tir_resolution(callee)
            .and_then(|res| resolution_func_loc(res))
    }

    fn io_callee(&self, callee: AstExprId) -> Option<FunctionLoc<'db>> {
        match &self.body.exprs[callee] {
            AstExpr::Path(_) => self.path_callee_func_loc(callee),
            AstExpr::MemberAccess { .. } | AstExpr::OptionalMemberAccess { .. } => {
                self.member_callee_func_loc(callee)
            }
            _ => None,
        }
        .filter(|&fl| is_io_function(self.db, DeclRef::Source(fl)))
    }

    fn check_spawn(&self, callee: AstExprId) -> bool {
        matches!(
            self.callee_builtin_kind(callee),
            Some(baml_compiler2_ast::BuiltinKind::Spawn)
        )
    }

    fn callee_builtin_kind(&self, callee: AstExprId) -> Option<baml_compiler2_ast::BuiltinKind> {
        if let Some((_, row)) = self.trusted_external_callee(callee) {
            return row.builtin_kind;
        }
        let func_loc = match &self.body.exprs[callee] {
            AstExpr::Path(_) => self.path_callee_func_loc(callee),
            AstExpr::MemberAccess { .. } => self.member_callee_func_loc(callee),
            _ => None,
        }?;
        match baml_compiler2_hir::body::function_body(self.db, func_loc).as_ref() {
            FunctionBody::Builtin(kind) => Some(*kind),
            _ => None,
        }
    }

    fn io_trailing_type_arg_count(
        &self,
        func_loc: baml_compiler2_hir::loc::FunctionLoc<'_>,
    ) -> usize {
        let func = baml_compiler2_hir::item_data::function_data(self.db, func_loc);
        let declared_type_value_params = func
            .params
            .iter()
            .filter(|param| {
                matches!(
                    param.type_ref.map(|id| &func.type_refs[id].kind),
                    Some(baml_compiler2_hir::type_ref::TypeRefKind::Type)
                )
            })
            .count();
        func.generic_params
            .len()
            .saturating_sub(declared_type_value_params)
    }

    fn check_intrinsic(&self, callee: AstExprId) -> Option<IntrinsicOp> {
        use baml_compiler2_ast::BuiltinKind;

        let log_intrinsic = |name: &str| match name {
            "info" => Some(IntrinsicOp::Log(LogLevel::Info)),
            "debug" => Some(IntrinsicOp::Log(LogLevel::Debug)),
            "warn" => Some(IntrinsicOp::Log(LogLevel::Warn)),
            "error" => Some(IntrinsicOp::Log(LogLevel::Error)),
            _ => None,
        };
        if let Some((external, row)) = self.trusted_external_callee(callee)
            && let baml_compiler2_hir_ty::callable::ExternalCallTarget::Free { function } =
                external.slot(self.db)
            && row.builtin_kind == Some(BuiltinKind::Intrinsic)
            && self.lang().is(baml_base::LangPackage::Log, function.root())
            && function.namespace().is_empty()
        {
            return log_intrinsic(function.name().as_str());
        }

        let fl = self.path_callee_func_loc(callee)?;
        let body = baml_compiler2_hir::body::function_body(self.db, fl);
        if !matches!(body.as_ref(), FunctionBody::Builtin(BuiltinKind::Intrinsic)) {
            return None;
        }
        let pkg = file_package(self.db, fl.file(self.db));
        if !self.lang().is(baml_base::LangPackage::Log, pkg.root) || !pkg.namespace_path.is_empty()
        {
            return None;
        }
        log_intrinsic(
            baml_compiler2_hir::item_data::function_data(self.db, fl)
                .name
                .as_str(),
        )
    }
}

impl<'db> LoweringContext<'_, 'db> {
    fn is_current_package_intrinsic(
        &self,
        callee: AstExprId,
        callee_val: &LoweredCallee<'db>,
    ) -> bool {
        use baml_compiler2_ast::BuiltinKind;

        if self
            .trusted_external_callee(callee)
            .is_some_and(|(external, row)| {
                row.builtin_kind == Some(BuiltinKind::Intrinsic)
                    && matches!(
                        external.slot(self.db),
                        baml_compiler2_hir_ty::callable::ExternalCallTarget::Method { class, name }
                            if class.is_lang_root_type(
                                baml_compiler2_hir::package::lang_roots(self.db),
                                baml_base::LangPackage::Reflect,
                                "Package",
                            ) && name.as_str() == "current"
                    )
            })
        {
            return true;
        }
        matches!(
            callee_val,
            LoweredCallee::Direct(func)
                if self.is_lang_method(*func, baml_base::LangPackage::Reflect, "Package", "current")
        )
    }

    fn ty_to_template(&self, ty: &Tir2Ty, generic_params: &[ParamTy]) -> TyTemplate {
        tir2_to_template(ty, &self.runtime(), generic_params)
    }

    fn enclosing_generic_params(&self) -> Vec<ParamTy> {
        let mut params = self
            .func_loc
            .map(|fl| baml_compiler2_hir_ty::lower::function_generic_frame(self.db, fl))
            .unwrap_or_default();
        params.extend(self.scoped_type_binding_params.iter().cloned());
        params
    }

    fn scoped_type_params(&self) -> Vec<u32> {
        self.scoped_type_binding_params
            .iter()
            .map(ParamTy::index)
            .collect()
    }

    fn enclosing_runtime_type_arg_templates(&self) -> Vec<TyTemplate> {
        RuntimeGenericLayout::new(&self.enclosing_generic_params())
            .slots()
            .map(TyTemplate::TypeArgRef)
            .collect()
    }

    fn enclosing_generic_param_bounds(&self) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
        let Some(fl) = self.func_loc else {
            return FxHashMap::default();
        };
        let mut bounds = baml_compiler2_hir_ty::lower::function_generic_bounds(self.db, fl);
        bounds.extend(
            self.facts
                .bounds()
                .iter()
                .filter(|(param, _)| param.is_scoped())
                .map(|(param, conjunction)| (param.clone(), conjunction.clone())),
        );
        bounds
    }

    fn emit_frame_type_arg_ops(&mut self, tys: &[Tir2Ty]) -> Vec<Operand> {
        if tys.is_empty() {
            return Vec::new();
        }

        let generic_params = self.enclosing_generic_params();
        tys.iter()
            .map(|ty| self.load_type_value(ty, &generic_params))
            .collect()
    }

    fn emit_scoped_type_binding(
        &mut self,
        binding: &crate::inference_provider::ScopedTypeBinding,
        else_branch: Option<AstExprId>,
    ) -> Lowered<()> {
        let value = self.lower_to_operand(binding.operand)?;
        let value = self.type_operand_as_type(binding.operand, value)?;
        let generic_params = self.enclosing_generic_params();
        let slot = RuntimeGenericLayout::new(&generic_params)
            .slot(&binding.parameter)
            .unwrap_or_else(|| unreachable!("a scoped type parameter has a frame slot"));
        self.builder.push_statement(
            StatementKind::Intrinsic {
                op: IntrinsicOp::BindType {
                    slot,
                    param: binding.parameter.index(),
                },
                args: vec![value],
            },
            self.builder.current_source_span,
        );
        if binding.bounds.is_empty() {
            return Ok(());
        }
        let Some(else_expr) = else_branch else {
            return Err(self.internal_error(
                "a bounded `let type` reached lowering without the `else` block TIR requires",
                binding.operand,
            ));
        };
        let bound_type =
            self.load_type_value(&Tir2Ty::TypeVar(binding.parameter.clone()), &generic_params);
        let miss = self.builder.create_block();
        for bound in &binding.bounds {
            let bound = tir2_interface_to_template(
                &bound.name,
                &bound.generics,
                &bound.associated_types,
                &self.runtime(),
                &generic_params,
            );
            let bcu_bound = self.intern_iface_template(&bound);
            let satisfied = self.temp(RuntimeTy::Bool);
            self.builder.assign(
                Place::local(satisfied),
                Rvalue::SatisfiesBound {
                    ty: bound_type.clone(),
                    bound: bcu_bound,
                },
            );
            let next = self.builder.create_block();
            self.builder
                .branch(Operand::Copy(Place::local(satisfied)), next, miss);
            self.builder.set_current_block(next);
        }
        let bound = self.builder.current_block();
        self.builder.set_current_block(miss);
        let else_ty = self.expr_ty(else_expr)?;
        let else_dest = self.checked_temp(else_ty);
        self.lower_expr(else_expr, Place::local(else_dest))?;
        if !self.builder.is_current_terminated() {
            self.builder.unreachable();
        }
        self.builder.set_current_block(bound);
        Ok(())
    }

    fn type_operand_needs_as_type(ty: &Tir2Ty) -> bool {
        let is_type = |member: &Tir2Ty| matches!(member, Tir2Ty::Type | Tir2Ty::Never);
        match ty {
            Tir2Ty::Union(members) => !members.iter().all(is_type),
            other => !is_type(other),
        }
    }

    fn type_operand_as_type(&mut self, operand: AstExprId, value: Operand) -> Lowered<Operand> {
        if !Self::type_operand_needs_as_type(self.tir_expr_type(operand)?) {
            return Ok(value);
        }
        let type_view =
            DeclName::of_lang_item(self.lang(), baml_base::lang_item!(Reflect: TypeView))
                .ok_or_else(|| {
                    self.internal_error(
                        "`let type` takes a `reflect.TypeView`, but the `reflect` language \
                         package is not installed",
                        operand,
                    )
                })?;
        let iface = tir2_interface_to_template(&type_view, &[], &[], &self.runtime(), &[]);
        let converted = self.temp(RuntimeTy::type_type());
        self.emit_operator_call(
            iface,
            "as_type",
            vec![value],
            RuntimeTy::type_type(),
            Place::local(converted),
        )?;
        Ok(Operand::Copy(Place::local(converted)))
    }

    fn load_type_value(&mut self, ty: &Tir2Ty, generic_params: &[ParamTy]) -> Operand {
        let template = self.ty_to_template(ty, generic_params);
        let scoped_ty = (!template.is_fully_concrete()
            && generic_params.iter().any(ParamTy::is_scoped))
        .then(|| {
            let layout = RuntimeGenericLayout::new(generic_params);
            let frame: Vec<_> = layout
                .params()
                .iter()
                .cloned()
                .map(RuntimeTy::TypeVar)
                .collect();
            let sym = template.substitute_symbolic(&frame);
            Box::new(self.intern_ty(&sym))
        });
        let bcu_template = self.intern_template(&template);
        let temp = self.temp(RuntimeTy::type_type());
        self.builder.assign(
            Place::local(temp),
            Rvalue::LoadType {
                template: bcu_template,
                scoped_ty,
            },
        );
        Operand::Copy(Place::local(temp))
    }

    fn call_plan_owner_prefix(
        &self,
        call: AstExprId,
        callee: AstExprId,
        callee_operand: &Operand,
    ) -> Lowered<Vec<Tir2Ty>> {
        use crate::inference_provider::MemberResolution;
        if matches!(
            self.tir_resolution(callee),
            Some(MemberResolution::Method {
                callee: MethodCallee::Virtual { .. },
                ..
            })
        ) {
            return Ok(Vec::new());
        }
        let plan = self.tir_call_plan(call);
        if let Operand::Constant(Constant::Function(func_id)) = callee_operand
            && let Some(func) = self.interner.resolve_function_ref(*func_id)
        {
            let frame_len = callable_generic_frame(self.db, func).params.len();
            let plan_len = plan.map_or(0, |plan| plan.type_args.len());
            if plan_len != frame_len {
                return Err(self.internal_error(
                    &format!(
                        "the call plan of `{}` instantiates {plan_len} frame slot(s), but its \
                         frame has {frame_len}",
                        callable_display_name(self.db, func),
                    ),
                    call,
                ));
            }
        }
        Ok(plan.map_or_else(Vec::new, |plan| {
            plain_tys(&plan.type_args[..plan.own_offset])
        }))
    }

    fn lower_call_type_args(
        &mut self,
        call_expr_id: AstExprId,
        max_count: Option<usize>,
    ) -> Vec<Operand> {
        if max_count == Some(0) {
            return Vec::new();
        }
        let Some(plan) = self.tir_call_plan(call_expr_id).cloned() else {
            return Vec::new();
        };

        if !plan.slots.is_empty() {
            let limit = max_count.unwrap_or(usize::MAX);
            let effects = plan
                .type_args
                .get(plan.own_offset + plan.slots.len()..)
                .unwrap_or_default();
            let types: Vec<Tir2Ty> = plan
                .slots
                .iter()
                .map(|slot| slot.emission_ty.as_ty().clone())
                .chain(effects.iter().map(|ty| ty.as_ty().clone().widen_fresh()))
                .take(limit)
                .collect();
            return self.emit_frame_type_arg_ops(&types);
        }

        if plan.explicit {
            return Vec::new();
        }

        let mut inferred_type_args: Vec<_> = plan.type_args[plan.own_offset..]
            .iter()
            .map(|ty| ty.as_ty().clone().widen_fresh())
            .collect();
        if let Some(max_count) = max_count {
            inferred_type_args.truncate(max_count);
        }
        self.emit_frame_type_arg_ops(&inferred_type_args)
    }

    fn lower_generic_apply(
        &mut self,
        expr_id: AstExprId,
        base: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        if let Some(callee) = self.unbound_interface_item_callee(base) {
            self.lower_type_keyed_item_reference(expr_id, &callee, dest)?;
            return Ok(());
        }
        let Some(item) = self.try_resolve_generic_apply_base(base) else {
            let value = self.lower_to_operand(base)?;
            let type_arg_templates = self
                .planned_generic_apply_type_arg_templates(expr_id)
                .iter()
                .map(|t| self.intern_template(t))
                .collect();
            self.builder.assign(
                dest,
                Rvalue::MakeGenericFunctionFromValue {
                    value,
                    type_arg_templates,
                },
            );
            return Ok(());
        };
        if let Some(thunk) = self.synthesize_call_site_builtin_thunk(expr_id, item)? {
            self.builder.assign(dest, thunk);
            return Ok(());
        }
        let templates = self
            .planned_generic_apply_type_arg_templates(expr_id)
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        let value = resolved_function_value(self.interner, item, templates);
        self.builder.assign(dest, value);
        Ok(())
    }

    fn inferred_value_type_arg_templates(
        &mut self,
        expr_id: AstExprId,
        callee: FunctionRef<'db>,
    ) -> Lowered<Option<Vec<TyTemplate>>> {
        let Some(plan) = self.tir_call_plan(expr_id).cloned() else {
            return Ok(None);
        };
        if !plan.slots.is_empty() || plan.explicit {
            return Ok(None);
        }
        let own = &plan.type_args[plan.own_offset..];
        if own.is_empty() {
            return Ok(None);
        }
        let frame = baml_compiler2_hir_ty::callable::callable_generic_frame(self.db, callee).params;
        let Some(own_start) = frame.len().checked_sub(own.len()) else {
            return Err(self.internal_error(
                "a function value's recorded instantiation is wider than its callee's frame",
                expr_id,
            ));
        };
        let generic_params = self.enclosing_generic_params();
        let templates: Vec<TyTemplate> = own
            .iter()
            .zip(&frame[own_start..])
            .filter(|(_, param)| !is_slotless_effect_param(param))
            .map(|(ty, _)| self.ty_to_template(&ty.as_ty().clone().widen_fresh(), &generic_params))
            .collect();
        Ok((!templates.is_empty()).then_some(templates))
    }

    fn function_item_value(
        &mut self,
        expr_id: AstExprId,
        item: FunctionRef<'db>,
    ) -> Lowered<Rvalue> {
        if let Some(thunk) = self.synthesize_call_site_builtin_thunk(expr_id, item)? {
            return Ok(thunk);
        }
        let templates = self
            .inferred_value_type_arg_templates(expr_id, item)?
            .unwrap_or_default()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        Ok(resolved_function_value(self.interner, item, templates))
    }

    fn call_site_builtin_thunk_kind(&self, item: FunctionRef<'db>) -> Option<CallSiteBuiltinThunk> {
        use baml_base::LangPackage;
        use baml_compiler2_ast::BuiltinKind;
        use baml_compiler2_hir::body::FunctionBody;

        let roots = baml_compiler2_hir::package::lang_roots(self.db);
        match item {
            DeclRef::Source(func_loc) => {
                let body = baml_compiler2_hir::body::function_body(self.db, func_loc);
                match body.as_ref() {
                    FunctionBody::Builtin(BuiltinKind::Spawn) => Some(CallSiteBuiltinThunk::Spawn),
                    FunctionBody::Builtin(BuiltinKind::Intrinsic) => {
                        if self.is_lang_method(item, LangPackage::Reflect, "Package", "current") {
                            return Some(CallSiteBuiltinThunk::CurrentPackage);
                        }
                        if roots.package_of(func_loc.file(self.db).source_root(self.db))
                            == Some(LangPackage::Log)
                        {
                            let level = match baml_compiler2_hir::item_data::function_data(
                                self.db, func_loc,
                            )
                            .name
                            .as_str()
                            {
                                "info" => LogLevel::Info,
                                "debug" => LogLevel::Debug,
                                "warn" => LogLevel::Warn,
                                "error" => LogLevel::Error,
                                _ => return None,
                            };
                            return Some(CallSiteBuiltinThunk::Log(level));
                        }
                        None
                    }
                    _ => None,
                }
            }
            DeclRef::External(ext_fn) => {
                let pkg = ext_fn.package(self.db);
                if !baml_compiler2_hir::package::is_precompiled_stdlib(self.db, pkg) {
                    return None;
                }
                let row = baml_compiler2_hir_ty::extern_loc::extern_function_row(self.db, ext_fn);
                match row.builtin_kind {
                    Some(BuiltinKind::Spawn) => Some(CallSiteBuiltinThunk::Spawn),
                    Some(BuiltinKind::Intrinsic) => match ext_fn.slot(self.db) {
                        baml_compiler2_hir_ty::callable::ExternalCallTarget::Method {
                            class,
                            name,
                        } if class.is_lang_root_type(roots, LangPackage::Reflect, "Package")
                            && name.as_str() == "current" =>
                        {
                            Some(CallSiteBuiltinThunk::CurrentPackage)
                        }
                        baml_compiler2_hir_ty::callable::ExternalCallTarget::Free { .. }
                            if roots.package_of(pkg) == Some(LangPackage::Log) =>
                        {
                            let level = match row.name.as_str() {
                                "info" => LogLevel::Info,
                                "debug" => LogLevel::Debug,
                                "warn" => LogLevel::Warn,
                                "error" => LogLevel::Error,
                                _ => return None,
                            };
                            Some(CallSiteBuiltinThunk::Log(level))
                        }
                        _ => None,
                    },
                    _ => None,
                }
            }
        }
    }

    fn synthesize_call_site_builtin_thunk(
        &mut self,
        expr_id: AstExprId,
        item: FunctionRef<'db>,
    ) -> Lowered<Option<Rvalue>> {
        let Some(kind) = self.call_site_builtin_thunk_kind(item) else {
            return Ok(None);
        };

        let ordinal = self.synthetic_ordinals.next(SyntheticKind::Lambda);
        let lambda_callee = InlineCallee::Synthetic {
            parent: Box::new(self.builder.callee().clone()),
            kind: SyntheticKind::Lambda,
            ordinal,
        };
        let span = self
            .span_for_expr(expr_id)
            .and_then(|s| self.interner.intern_span(s));
        let generic_params = self.enclosing_generic_params();
        let thunk_builder = |arity| {
            let mut b = MirBuilder::new(lambda_callee.clone(), arity);
            if let Some(s) = span {
                b.set_span(s);
            }
            b
        };

        let (
            mut lambda_mir,
            sig_param_names,
            sig_param_has_default,
            sig_param_types,
            sig_return_type,
            sig_display_param_types,
            sig_display_return_type,
        ) = match kind {
            CallSiteBuiltinThunk::Log(level) => {
                let mut b = thunk_builder(2);
                let opt_string =
                    baml_bcu::mir::RuntimeTy::optional(baml_bcu::mir::RuntimeTy::String);
                let ret = b.declare_local(None, baml_bcu::mir::RuntimeTy::Null);
                let p_data =
                    b.declare_local(Some(Name::new("data")), baml_bcu::mir::RuntimeTy::Unknown);
                let p_event = b.declare_maybe_omitted(opt_string.clone());
                let is_omitted = b.temp(baml_bcu::mir::RuntimeTy::Bool);
                let event_val = b.temp(opt_string);

                let bb_entry = b.create_block();
                let bb_default = b.create_block();
                let bb_passed = b.create_block();
                let bb_log = b.create_block();

                b.set_current_block(bb_entry);
                b.assign(
                    Place::local(is_omitted),
                    Rvalue::IsOmitted(Place::local(p_event)),
                );
                b.branch(
                    Operand::Copy(Place::local(is_omitted)),
                    bb_default,
                    bb_passed,
                );

                b.set_current_block(bb_default);
                b.assign(
                    Place::local(event_val),
                    Rvalue::Widen(Operand::Constant(Constant::Null)),
                );
                b.goto(bb_log);

                b.set_current_block(bb_passed);
                b.assign(Place::local(event_val), Rvalue::Take(Place::local(p_event)));
                b.goto(bb_log);

                b.set_current_block(bb_log);
                b.push_statement(
                    StatementKind::Intrinsic {
                        op: IntrinsicOp::Log(level),
                        args: vec![
                            Operand::Copy(Place::local(p_data)),
                            Operand::Copy(Place::local(event_val)),
                        ],
                    },
                    span,
                );
                b.assign(
                    Place::local(ret),
                    Rvalue::Use(Operand::Constant(Constant::Null)),
                );
                b.return_();

                let mir = b.build(baml_type::CallLayout(vec![
                    None,
                    Some(Name::new("event_name")),
                ]));
                (
                    mir,
                    vec!["data".to_string(), "event_name".to_string()],
                    vec![false, true],
                    vec![
                        baml_bcu::mir::TyTemplate::Unknown,
                        baml_bcu::mir::TyTemplate::Union(Box::new([
                            baml_bcu::mir::TyTemplate::String,
                            baml_bcu::mir::TyTemplate::Null,
                        ])),
                    ],
                    baml_bcu::mir::TyTemplate::Null,
                    vec!["unknown".to_string(), "string?".to_string()],
                    "void".to_string(),
                )
            }
            CallSiteBuiltinThunk::CurrentPackage => {
                let Tir2Ty::Function { ret, .. } = self.tir_expr_type(expr_id)? else {
                    return Err(self.internal_error(
                        "the checker typed a builtin function item as no function",
                        expr_id,
                    ));
                };
                let (ret_tir, ret_rt) =
                    (ret.as_ref().clone(), self.convert_tir_ty_for_runtime(ret));
                let ret_bcu = self.interner.intern_runtime_ty(&ret_rt);
                let ret_tmpl_decl = self.ty_to_template(&ret_tir, &generic_params);
                let ret_tmpl = self.interner.intern_template(&ret_tmpl_decl);
                let ret_display = ret_tir.render_with(&self.display_viewpoint());

                let mut b = thunk_builder(0);
                let ret = b.declare_local(None, ret_bcu);
                let bb_entry = b.create_block();
                b.set_current_block(bb_entry);
                b.assign(Place::local(ret), Rvalue::CurrentPackage);
                b.return_();

                let mir = b.build(baml_type::CallLayout::positional(0));
                (
                    mir,
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    ret_tmpl,
                    Vec::new(),
                    ret_display,
                )
            }
            CallSiteBuiltinThunk::Spawn => {
                let Tir2Ty::Function { params, ret, .. } = self.tir_expr_type(expr_id)? else {
                    return Err(self.internal_error(
                        "the checker typed a builtin function item as no function",
                        expr_id,
                    ));
                };
                let [plan_param] = &params[..] else {
                    return Err(self.internal_error(
                        "the checker typed `spawn` with other than one parameter",
                        expr_id,
                    ));
                };
                let plan_tir = plan_param.ty.clone();
                let plan_rt = self.convert_tir_ty_for_runtime(&plan_tir);
                let (ret_tir, ret_rt) =
                    (ret.as_ref().clone(), self.convert_tir_ty_for_runtime(ret));
                let plan_bcu = self.interner.intern_runtime_ty(&plan_rt);
                let ret_bcu = self.interner.intern_runtime_ty(&ret_rt);
                let plan_tmpl_decl = self.ty_to_template(&plan_tir, &generic_params);
                let plan_tmpl = self.interner.intern_template(&plan_tmpl_decl);
                let ret_tmpl_decl = self.ty_to_template(&ret_tir, &generic_params);
                let ret_tmpl = self.interner.intern_template(&ret_tmpl_decl);
                let plan_display = plan_tir.render_with(&self.display_viewpoint());
                let ret_display = ret_tir.render_with(&self.display_viewpoint());

                let mut b = thunk_builder(1);
                let ret = b.declare_local(None, ret_bcu);
                let p_plan = b.declare_local(Some(Name::new("plan")), plan_bcu);

                let bb_entry = b.create_block();
                let bb_done = b.create_block();
                b.set_current_block(bb_entry);
                b.spawn(
                    Operand::Copy(Place::local(p_plan)),
                    Place::local(ret),
                    bb_done,
                );
                b.set_current_block(bb_done);
                b.return_();

                let mir = b.build(baml_type::CallLayout::positional(1));
                (
                    mir,
                    vec!["plan".to_string()],
                    vec![false],
                    vec![plan_tmpl],
                    ret_tmpl,
                    vec![plan_display],
                    ret_display,
                )
            }
        };

        lambda_mir.scoped_type_params = self.scoped_type_params();
        optimize::optimize_function(self.interner, &lambda_callee, &mut lambda_mir, self.opt);
        lambda_mir.signature = Some(crate::ir::RuntimeSignature {
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: frame_type_param_names(&generic_params),
            generic_param_bounds: Vec::new(),
            display_param_types: sig_display_param_types,
            display_return_type: sig_display_return_type,
            param_names: sig_param_names,
            param_has_default: sig_param_has_default,
            param_types: sig_param_types,
            return_type: sig_return_type,
            throws_type: baml_bcu::mir::TyTemplate::Never,
        });

        let lambda_idx = self.pending_lambdas.len();
        self.pending_lambdas.push(lambda_mir);

        let type_arg_templates = self
            .enclosing_runtime_type_arg_templates()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();

        Ok(Some(Rvalue::MakeClosure {
            lambda_idx,
            captures: Vec::new(),
            type_arg_templates,
        }))
    }

    fn assign_bound_method_value(
        &mut self,
        expr_id: AstExprId,
        dest: Place,
        callee: &MethodCallee<'db>,
        receiver: Operand,
    ) -> Lowered<()> {
        match callee {
            MethodCallee::Inherent(func) => {
                let func_id = self.interner.intern_func(*func);
                let bound = Rvalue::MakeBoundMethod {
                    func: func_id,
                    receiver,
                    frame: crate::BoundFrame::Receiver,
                };
                self.assign_specialized_bound_value(expr_id, dest, *func, bound)
            }
            MethodCallee::Concrete {
                func,
                frame_type_args,
                ..
            } => self.assign_resolved_bound_method(
                expr_id,
                dest,
                *func,
                &plain_tys(frame_type_args),
                receiver,
            ),
            MethodCallee::Virtual { .. } => Err(self.internal_error(
                "a virtual interface slot bound as a resolved method",
                expr_id,
            )),
        }
    }

    fn resolved_frame_templates(
        &mut self,
        expr_id: AstExprId,
        func: FunctionRef<'db>,
        frame: &[Tir2Ty],
    ) -> Lowered<Vec<TyTemplate>> {
        let generic_params = self.enclosing_generic_params();
        let own = self
            .inferred_value_type_arg_templates(expr_id, func)?
            .unwrap_or_default();
        Ok(frame
            .iter()
            .map(|ty| self.ty_to_template(ty, &generic_params))
            .chain(own)
            .collect())
    }

    fn emit_resolved_call(
        &mut self,
        expr_id: AstExprId,
        func: FunctionRef<'db>,
        type_args: Vec<Operand>,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<()> {
        let ntypeargs = type_args.len();
        let mut operands = type_args;
        operands.extend(self.lower_call_arg_operands(expr_id, args)?);
        let layout = self.call_argument_layout(expr_id, operands.len() - ntypeargs)?;
        self.emit_direct_call(
            func,
            operands,
            ntypeargs,
            layout,
            self.call_trace_arg(expr_id).is_some(),
            self.expr_ty(expr_id)?,
            dest.clone(),
        )
    }

    fn assign_resolved_bound_method(
        &mut self,
        expr_id: AstExprId,
        dest: Place,
        func: FunctionRef<'db>,
        frame: &[Tir2Ty],
        receiver: Operand,
    ) -> Lowered<()> {
        let templates: Vec<crate::TyTemplate> = self
            .resolved_frame_templates(expr_id, func, frame)?
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        let receiver_ty =
            crate::dispatch::operand_ty(self.interner, self.builder.declared(), &receiver);
        let generic_params = self.enclosing_generic_params();
        let runtime = self.runtime();
        let value = bound_method(
            self.interner,
            func,
            receiver,
            receiver_ty.as_ref(),
            |interner, ty| {
                let decl = tir2_to_template(ty, &runtime, &generic_params);
                interner.intern_template(&decl)
            },
            templates,
        );
        self.builder.assign(dest, value);
        Ok(())
    }

    fn assign_specialized_bound_value(
        &mut self,
        expr_id: AstExprId,
        dest: Place,
        callee: FunctionRef<'db>,
        bound: Rvalue,
    ) -> Lowered<()> {
        let Some(type_arg_templates) = self.inferred_value_type_arg_templates(expr_id, callee)?
        else {
            self.builder.assign(dest, bound);
            return Ok(());
        };
        let bcu_templates = type_arg_templates
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        let bound_ty = self.expr_ty(expr_id)?;
        let bound_local = self.checked_temp(bound_ty);
        self.builder.assign(Place::local(bound_local), bound);
        self.builder.assign(
            dest,
            Rvalue::MakeGenericFunctionFromValue {
                value: Operand::Copy(Place::local(bound_local)),
                type_arg_templates: bcu_templates,
            },
        );
        Ok(())
    }

    fn unbound_interface_item_callee(&self, base: AstExprId) -> Option<MethodCallee<'db>> {
        use crate::inference_provider::MemberResolution;
        let resolution = self
            .tir_path_final_resolution(base)
            .or_else(|| self.tir_resolution(base))?;
        match resolution {
            MemberResolution::Method {
                callee: callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                receiver: Receiver::Unbound,
            } => Some(callee.clone()),
            MemberResolution::Method { .. }
            | MemberResolution::Free { .. }
            | MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::InterfaceVirtualField { .. } => None,
        }
    }

    fn try_resolve_generic_apply_base(&self, base: AstExprId) -> Option<FunctionRef<'db>> {
        use crate::inference_provider::MemberResolution;
        let is_fn = |r: &MemberResolution<'_>| {
            matches!(
                r,
                MemberResolution::Free { .. }
                    | MemberResolution::Method {
                        callee: MethodCallee::Inherent(_),
                        receiver: Receiver::Unbound,
                    }
            )
        };
        if let Some(item) = self
            .tir_path_final_resolution(base)
            .filter(|r| is_fn(r))
            .and_then(|r| r.callable(self.db))
        {
            return Some(item);
        }
        if let Some(item) = self
            .tir_resolution(base)
            .filter(|r| is_fn(r))
            .and_then(|r| r.callable(self.db))
        {
            return Some(item);
        }
        if let AstExpr::Path(segments) = &self.body.exprs[base]
            && segments.len() == 1
        {
            let span_start = self
                .source_map
                .as_ref()
                .map(|sm| sm.expr_span(base).start())
                .unwrap_or_default();
            match resolve_name_at_in_scope(
                self.db,
                self.file,
                span_start,
                &segments[0],
                self.scope_func_name.as_ref(),
            ) {
                ResolvedName::Item(Definition::Function(func))
                | ResolvedName::Builtin(Definition::Function(func)) => {
                    return Some(DeclRef::Source(func));
                }
                _ => {}
            }
        }
        None
    }

    fn planned_generic_apply_type_arg_templates(&mut self, expr_id: AstExprId) -> Vec<TyTemplate> {
        let plan = self.tir_call_plan(expr_id).cloned().unwrap_or_else(|| {
            unreachable!("TIR records a call plan for a generic apply's written type arguments")
        });
        let generic_params = self.enclosing_generic_params();
        plan.slots
            .iter()
            .map(|slot| self.ty_to_template(slot.emission_ty.as_ty(), &generic_params))
            .collect()
    }
}

impl<'db> LoweringContext<'_, 'db> {
    fn lower_to_operand(&mut self, expr_id: AstExprId) -> Lowered<Operand> {
        let mut ty = self.expr_ty(expr_id)?;
        if matches!(ty, RuntimeTy::Never)
            && let Some(name) = match &self.body.exprs[expr_id] {
                AstExpr::Path(path) => match path.segments() {
                    [name] => Some(name.clone()),
                    _ => None,
                },
                _ => None,
            }
            && let Some(place) = self.place_for_path(expr_id, &name)
            && let Some(local_ty) =
                crate::dispatch::place_ty(self.interner, self.builder.declared(), &place)
            && !matches!(local_ty, RuntimeTy::Never)
        {
            ty = local_ty;
        }
        if let AstExpr::Unary {
            op: AstUnaryOp::Neg,
            expr,
        } = &self.body.exprs[expr_id]
            && matches!(self.body.exprs[*expr], AstExpr::Literal(_))
            && let RuntimeTy::Literal(value, _) = &ty
        {
            ty = self.convert_tir_ty_for_runtime(&Tir2Ty::from_primitive(
                PrimitiveType::from_literal(value),
            ));
        }
        let temp = self.checked_temp(ty);
        self.lower_expr(expr_id, Place::local(temp))?;
        Ok(Operand::Copy(Place::Local(temp)))
    }

    fn lower_index_operand(&mut self, index: AstExprId) -> Lowered<Operand> {
        if let AstExpr::Literal(_) = &self.body.exprs[index]
            && let RuntimeTy::Literal(value, _) = self.expr_ty(index)?
        {
            let primitive = Tir2Ty::from_primitive(PrimitiveType::from_literal(&value));
            let prim_ty = self.convert_tir_ty_for_runtime(&primitive);
            let temp = self.temp(prim_ty);
            self.lower_expr(index, Place::local(temp))?;
            return Ok(Operand::Copy(Place::Local(temp)));
        }
        self.lower_to_operand(index)
    }

    fn lower_throw_operand(&mut self, expr_id: AstExprId) -> Lowered<Operand> {
        if let AstExpr::Path(segments) = &self.body.exprs[expr_id]
            && let [name] = segments.segments()
            && let Some(local) = self.local_for_path(expr_id, name)
        {
            return Ok(Operand::Copy(self.value_place(local)));
        }
        self.lower_to_operand(expr_id)
    }

    fn internal_error(&self, message: &str, expr_id: AstExprId) -> MirInternalError {
        MirInternalError {
            message: message.to_string(),
            span: self.span_for_expr(expr_id).or_else(|| {
                self.builder
                    .current_source_span
                    .and_then(|s| self.interner.resolve_span(s))
            }),
        }
    }

    fn internal_error_here(&self, message: &str) -> MirInternalError {
        MirInternalError {
            message: message.to_string(),
            span: self
                .builder
                .current_source_span
                .and_then(|s| self.interner.resolve_span(s)),
        }
    }

    fn lower_condition_operand(&mut self, condition: AstExprId) -> Lowered<Operand> {
        let op = self.lower_to_operand(condition)?;
        let is_bool = matches!(
            self.expr_ty(condition)?,
            RuntimeTy::Bool | RuntimeTy::Literal(baml_type::Literal::Bool(_), ..)
        );
        if is_bool && !self.tir_truthy_condition(condition) {
            return Ok(op);
        }
        let coerced = self.temp(RuntimeTy::Bool);
        self.builder.assign(
            Place::local(coerced),
            Rvalue::UnaryOp {
                op: crate::UnaryOp::Truthy,
                operand: op,
            },
        );
        Ok(Operand::Copy(Place::Local(coerced)))
    }

    fn lower_condition(
        &mut self,
        condition: AstExprId,
        on_true: BlockId,
        on_false: BlockId,
    ) -> Lowered<()> {
        match self.body.exprs[condition].clone() {
            AstExpr::Binary {
                op: AstBinaryOp::And,
                lhs,
                rhs,
            } => {
                let next = self.builder.create_block();
                self.lower_condition(lhs, next, on_false)?;
                self.builder.set_current_block(next);
                self.lower_condition(rhs, on_true, on_false)?;
            }
            AstExpr::Binary {
                op: AstBinaryOp::Or,
                lhs,
                rhs,
            } => {
                let next = self.builder.create_block();
                self.lower_condition(lhs, on_true, next)?;
                self.builder.set_current_block(next);
                self.lower_condition(rhs, on_true, on_false)?;
            }
            AstExpr::Unary {
                op: AstUnaryOp::Not,
                expr,
            } => {
                self.lower_condition(expr, on_false, on_true)?;
            }
            _ => {
                let operand = self.lower_condition_operand(condition)?;
                self.builder.branch(operand, on_true, on_false);
            }
        }
        Ok(())
    }

    fn lower_if(
        &mut self,
        _expr_id: AstExprId,
        condition: AstExprId,
        then_branch: AstExprId,
        else_branch: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        self.lower_if_arms(
            |this, bb_then, bb_else| this.lower_condition(condition, bb_then, bb_else),
            |_| Ok(()),
            then_branch,
            else_branch,
            dest,
        )
    }

    fn lower_if_arms(
        &mut self,
        test: impl FnOnce(&mut Self, BlockId, BlockId) -> Lowered<()>,
        bind: impl FnOnce(&mut Self) -> Lowered<()>,
        then_branch: AstExprId,
        else_branch: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        let bb_then = self.builder.create_block();
        let bb_else = self.builder.create_block();
        let bb_join = self.builder.create_block();

        test(self, bb_then, bb_else)?;

        self.builder.set_current_block(bb_then);
        bind(self)?;
        self.lower_expr(then_branch, dest.clone())?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_else);
        if let Some(else_expr) = else_branch {
            self.lower_expr(else_expr, dest)?;
        } else {
            self.assign_constant(dest, Constant::Null);
        }
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    fn lower_if_let(
        &mut self,
        _expr_id: AstExprId,
        pattern: AstPatId,
        scrutinee: AstExprId,
        then_branch: AstExprId,
        else_branch: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        let scrutinee_local = self.scrutinee_local(scrutinee)?;
        self.lower_if_arms(
            |this, bb_then, bb_else| {
                this.lower_pattern_test(scrutinee_local, pattern, bb_then, bb_else)
            },
            |this| {
                this.bind_pattern(
                    scrutinee_local,
                    pattern,
                    DefinitionSite::PatternBinding(pattern),
                )
            },
            then_branch,
            else_branch,
            dest,
        )
    }

    fn lower_object(
        &mut self,
        expr_id: AstExprId,
        fields: &[baml_compiler2_ast::ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
        dest: Place,
    ) -> Lowered<()> {
        let type_arg_templates = self.object_class_type_arg_templates(expr_id)?;
        let ty = self.expr_ty(expr_id)?;
        let RuntimeTy::Class(head, _) = &ty else {
            return Err(self.internal_error_here(&format!(
                "object literal typed `{}`, which is not a class",
                self.spelled(&ty)
            )));
        };
        let class = self.class_ref_of(head)?;
        let slot_of = |this: &Self, class: ClassRef<'db>, field: &Name| -> Lowered<usize> {
            layout::class_field_index(this.db, class, field)
                .map(|index| usize::try_from(index).expect("u32 fits usize"))
                .ok_or_else(|| {
                    this.internal_error_here(&format!(
                        "object literal names field `{field}`, which `{}` does not declare",
                        class_display_name(this.db, class)
                    ))
                })
        };

        if spreads.is_empty() {
            let mut field_operands: Vec<Operand> = (0..layout::class_field_count(self.db, class))
                .map(|_| Operand::Constant(Constant::Null))
                .collect();
            for field in fields {
                let idx = slot_of(self, class, &field.name)?;
                field_operands[idx] = self.lower_to_operand(field.value)?;
            }
            let kind = self.class_aggregate(class, type_arg_templates);
            self.builder.assign(
                dest,
                Rvalue::Aggregate {
                    kind,
                    fields: field_operands,
                },
            );
        } else {

            enum Entry {
                Spread(Local),
                Named(Name, Operand),
            }

            let field_count = layout::class_field_count(self.db, class);

            let spread_locals: Vec<(usize, Local)> = spreads
                .iter()
                .map(|s| {
                    let op = self.lower_to_operand(s.expr)?;
                    let ty = self.expr_ty(s.expr)?;
                    Ok((s.position, self.operand_to_local(op, ty)))
                })
                .collect::<Lowered<Vec<_>>>()?;

            let spread_positions: HashSet<usize> = spreads.iter().map(|s| s.position).collect();
            let explicit_with_pos: Vec<(usize, Name, Operand)> = {
                let mut pos = 0usize;
                fields
                    .iter()
                    .map(|field| {
                        while spread_positions.contains(&pos) {
                            pos += 1;
                        }
                        let cur = pos;
                        pos += 1;
                        Ok((cur, field.name.clone(), self.lower_to_operand(field.value)?))
                    })
                    .collect::<Lowered<Vec<_>>>()?
            };

            let mut entries: Vec<(usize, Entry)> = Vec::new();
            for (pos, local) in &spread_locals {
                entries.push((*pos, Entry::Spread(*local)));
            }
            for (pos, name, op) in explicit_with_pos {
                entries.push((pos, Entry::Named(name, op)));
            }
            entries.sort_by_key(|(pos, _)| *pos);

            let mut result: Vec<Operand> = (0..field_count)
                .map(|_| Operand::Constant(Constant::Null))
                .collect();

            for (_, entry) in &entries {
                match entry {
                    Entry::Spread(local) => {
                        for (idx, slot) in result.iter_mut().enumerate().take(field_count) {
                            *slot = Operand::Copy(Place::Field {
                                base: Box::new(Place::Local(*local)),
                                field: idx,
                            });
                        }
                    }
                    Entry::Named(name, op) => {
                        let idx = slot_of(self, class, name)?;
                        result[idx] = op.clone();
                    }
                }
            }

            let kind = self.class_aggregate(class, type_arg_templates);
            self.builder.assign(
                dest,
                Rvalue::Aggregate {
                    kind,
                    fields: result,
                },
            );
        }
        Ok(())
    }

    fn cached_or_lowered(&mut self, base: AstExprId, cached: Option<&Operand>) -> Lowered<Operand> {
        match cached {
            Some(base) => Ok(base.clone()),
            None => self.lower_to_operand(base),
        }
    }

    fn lower_member_access_with_base(
        &mut self,
        expr_id: AstExprId,
        base: AstExprId,
        field: &Name,
        dest: Place,
        cached_base: Option<&Operand>,
    ) -> Lowered<()> {
        if let Ok(slot) = field.as_str().parse::<usize>() {
            let base_ty = self.receiver_ty(expr_id, base)?;
            let base = self.cached_or_lowered(base, cached_base)?;
            let tuple = self
                .unfold_index_receiver(&base_ty, &mut Vec::new())
                .strip_null();
            let base_local = self.operand_to_local(base, base_ty);
            let tuple = self.value_at(Place::local(base_local), tuple);
            self.assign_operand(
                dest,
                Operand::Copy(Place::Field {
                    base: Box::new(tuple),
                    field: slot,
                }),
            );
            return Ok(());
        }
        if let Some(resolution) = self.tir_resolution(expr_id).cloned() {
            use crate::inference_provider::MemberResolution;
            match &resolution {
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(_),
                    receiver: Receiver::Unbound,
                }
                | MemberResolution::Free { .. } => {
                    let item = resolution.callable(self.db);
                    if let Some(item) = item {
                        let value = self.function_item_value(expr_id, item)?;
                        self.builder.assign(dest, value);
                        return Ok(());
                    }
                }
                MemberResolution::Method { callee, receiver } => {
                    if !self.callee_takes_self(callee)? {
                        return Err(self.internal_error(
                            "static method reached through a value receiver",
                            expr_id,
                        ));
                    }
                    if matches!(receiver, Receiver::Bound)
                        && matches!(
                            callee,
                            MethodCallee::Inherent(_) | MethodCallee::Concrete { .. }
                        )
                        && resolution.callable(self.db).is_some()
                    {
                        let receiver_op = self.cached_or_lowered(base, cached_base)?;
                        self.assign_bound_method_value(expr_id, dest, callee, receiver_op)?;
                        return Ok(());
                    }
                }
                MemberResolution::Field { .. }
                | MemberResolution::Variant { .. }
                | MemberResolution::InterfaceVirtualField { .. } => {
                }
            }
        }

        if let Some(view) = self.dispatch_target_for_member_access(expr_id, base, field)?
            && self.mir_interface_declares_method(&view.0, field)
        {
            let recv_op = self.cached_or_lowered(base, cached_base)?;
            let recv_local = self.checked_temp(self.receiver_ty(expr_id, base)?);
            self.assign_operand(Place::local(recv_local), recv_op);
            self.emit_virtual_bound_method(expr_id, recv_local, &view, field, dest)?;
            return Ok(());
        }

        if let Some(variant) = self.enum_variant_constant(expr_id)? {
            self.assign_constant(dest, variant);
            return Ok(());
        }

        let base_ty = self.receiver_ty(expr_id, base)?;
        let base_op = self.cached_or_lowered(base, cached_base)?;
        let field_str = field.to_string();
        let class_ty = base_ty.clone();

        let field_idx = match &class_ty {
            RuntimeTy::Class(tn, _) => {
                layout::class_field_index(self.db, self.class_ref_of(tn)?, field)
                    .map(|index| usize::try_from(index).expect("u32 fits usize"))
            }
            _ => None,
        };

        let base_local = self.operand_to_local(base_op, base_ty);

        if let Some(idx) = field_idx {
            self.assign_operand(
                dest,
                Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(base_local)),
                    field: idx,
                }),
            );
        } else {
            let handled_interface_field = if let Some(((tn, args, assoc), _index)) =
                self.tir_virtual_field_view(expr_id)
            {
                self.try_lower_interface_field_access(base_local, &tn, &args, &assoc, field, &dest)
            } else {
                self.interface_receiver_for_field_access(base, field)?
                    .is_some_and(|(iface_tn, iface_type_args, iface_assoc)| {
                        self.try_lower_interface_field_access(
                            base_local,
                            &iface_tn,
                            &iface_type_args,
                            &iface_assoc,
                            field,
                            &dest,
                        )
                    })
            };
            if handled_interface_field {
                return Ok(());
            }
            if let RuntimeTy::Class(tn, _) = &class_ty {
                return Err(self.internal_error(
                    &format!(
                        "MIR failed to resolve field access .{field_str} against class \
                         definition '{}': the class declares no such field",
                        tn.name()
                    ),
                    expr_id,
                ));
            }
            if let RuntimeTy::Interface(tn, _, _) = &class_ty {
                return Err(self.internal_error(
                    &format!(
                        "MIR failed to resolve field access \
                         .{field_str} against interface '{}': TIR recorded no \
                         virtual-field view for it",
                        tn.name(),
                    ),
                    expr_id,
                ));
            }
            return Err(self.internal_error(
                &format!(
                    "MIR failed to resolve member access .{field_str} on `{class_ty:?}`: \
                     TIR recorded no resolution for it"
                ),
                expr_id,
            ));
        }
        Ok(())
    }

    fn interface_receiver_for_field_access(
        &self,
        base: AstExprId,
        field: &Name,
    ) -> Lowered<Option<InterfaceTypeView>> {
        self.interface_dispatch_target_for_expr_member(base, field)
    }

    fn interface_receiver_for_path_prefix(
        &self,
        expr_id: AstExprId,
        prefix_idx: usize,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        if let Some((view, _)) = self.tir_path_segment_virtual_field_view(expr_id, prefix_idx + 1) {
            return Some(view);
        }
        if let Some(target) = self
            .tir_path_segment_type(expr_id, prefix_idx)
            .and_then(|ty| self.interface_dispatch_target_for_member(ty, member))
        {
            return Some(target);
        }
        if prefix_idx == 0 {
            return self
                .tir_path_root_type(expr_id)
                .and_then(|ty| self.interface_dispatch_target_for_member(ty, member));
        }
        None
    }

    fn class_receiver_for_path_prefix(
        &self,
        expr_id: AstExprId,
        prefix_idx: usize,
        current_ty: &RuntimeTy,
    ) -> Option<(DeclName, Vec<RuntimeTy>)> {
        let tir_prefix_ty = if prefix_idx == 0 {
            self.tir_path_root_type(expr_id)
        } else {
            self.tir_path_segment_type(expr_id, prefix_idx)
        };
        if let Some(target) = tir_prefix_ty.and_then(|ty| self.class_dispatch_target_for_tir_ty(ty))
        {
            return Some(target);
        }
        if let RuntimeTy::Class(tn, type_args) = current_ty {
            return Some((tn.clone(), type_args.to_vec()));
        }

        if let Some(Tir2Ty::GenericTypeAlias(alias, args)) = tir_prefix_ty {
            let unfolded =
                self.resolve_ty_projections(&Tir2Ty::GenericTypeAlias(alias.clone(), args.clone()));
            if let Some(target) = self.class_dispatch_target_for_tir_ty(&unfolded) {
                return Some(target);
            }
        }
        let tir_alias = match tir_prefix_ty {
            Some(Tir2Ty::TypeAlias(alias)) => Some(alias),
            _ => None,
        };
        let current_alias = match current_ty {
            RuntimeTy::TypeAlias(alias) => Some(alias),
            _ => None,
        };
        tir_alias
            .into_iter()
            .chain(current_alias)
            .find_map(|alias| self.class_dispatch_target_behind_alias(alias))
    }

    fn class_dispatch_target_behind_alias(
        &self,
        alias: &DeclName,
    ) -> Option<(DeclName, Vec<RuntimeTy>)> {
        let unfolded = self.resolve_ty_projections(&Tir2Ty::TypeAlias(alias.clone()));
        self.class_dispatch_target_for_tir_ty(&unfolded)
    }

    fn lower_index(&mut self, base: AstExprId, index: AstExprId, dest: Place) -> Lowered<()> {
        let base_ty = self.expr_ty(base)?;
        let base_op = self.lower_to_operand(base)?;
        let index_ty = self.expr_ty(index)?;
        let index_op = self.lower_index_operand(index)?;
        self.emit_index_access(base_op, &base_ty, index_op, index_ty, dest)?;
        Ok(())
    }

    fn emit_index_access(
        &mut self,
        base_op: Operand,
        base_ty: &RuntimeTy,
        index_op: Operand,
        index_ty: RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        let base_local = self.operand_to_local(base_op, base_ty.clone());
        let index_local = self.operand_to_local(index_op, index_ty);

        let kind = self.index_kind_of(base_ty);
        if kind == IndexKind::Map {
            return self.emit_map_call(
                Operand::Copy(Place::local(base_local)),
                Operand::Copy(Place::local(index_local)),
                IndexAccess::Read(dest),
            );
        }

        self.assign_operand(
            dest,
            Operand::Copy(Place::Index {
                base: Box::new(Place::Local(base_local)),
                index: index_local,
                kind,
            }),
        );
        Ok(())
    }

    fn index_kind_of(&self, base_ty: &RuntimeTy) -> IndexKind {
        index_kind_for(
            &self
                .unfold_index_receiver(base_ty, &mut Vec::new())
                .strip_null(),
        )
    }

    fn unfold_index_receiver(&self, ty: &RuntimeTy, seen: &mut Vec<DeclName>) -> RuntimeTy {
        match ty {
            RuntimeTy::TypeAlias(name) if !seen.contains(name) => {
                let Some(target) = self.resolved_aliases.aliases.get(name) else {
                    return ty.clone();
                };
                seen.push(name.clone());
                let unfolded = self.unfold_index_receiver(&self.runtime().convert(target), seen);
                seen.pop();
                unfolded
            }
            RuntimeTy::Union(members) => {
                let mut flat = Vec::with_capacity(members.len());
                for member in members {
                    match self.unfold_index_receiver(member, seen) {
                        RuntimeTy::Union(inner) => flat.extend(inner.into_vec()),
                        other => flat.push(other),
                    }
                }
                RuntimeTy::Union(flat.into())
            }
            _ => ty.clone(),
        }
    }

    fn emit_map_call(
        &mut self,
        receiver: Operand,
        key: Operand,
        access: IndexAccess,
    ) -> Lowered<()> {
        let Some(declared) =
            crate::dispatch::operand_ty(self.interner, self.builder.declared(), &receiver)
        else {
            return Err(
                self.internal_error_here("an index whose receiver's type no declaration states")
            );
        };
        let receiver_ty = self
            .unfold_index_receiver(&declared, &mut Vec::new())
            .strip_null();
        self.emit_index_on(receiver, &receiver_ty, key, access)
    }

    fn emit_index_on(
        &mut self,
        receiver: Operand,
        receiver_ty: &RuntimeTy,
        key: Operand,
        access: IndexAccess,
    ) -> Lowered<()> {
        match receiver_ty {
            RuntimeTy::Map { key: k, value: v } => {
                let mut args = self.emit_frame_type_arg_ops(&[
                    Tir2Ty::from((**k).clone()),
                    Tir2Ty::from((**v).clone()),
                ]);
                args.extend([receiver, key]);
                self.emit_map_method_call(access, (**v).clone(), args);
                Ok(())
            }
            RuntimeTy::List(_) | RuntimeTy::Uint8Array => {
                let base = self.operand_to_local(receiver, receiver_ty.clone());
                let index = self.operand_to_local(key, RuntimeTy::Int);
                let element = Place::Index {
                    base: Box::new(Place::Local(base)),
                    index,
                    kind: IndexKind::Array,
                };
                match access {
                    IndexAccess::Store(value) => self.assign_operand(element, value),
                    IndexAccess::Read(dest) => self.assign_operand(dest, Operand::Copy(element)),
                }
                Ok(())
            }
            RuntimeTy::Union(members) => {
                let receiver = self.operand_to_local(receiver, receiver_ty.clone());
                let join = self.builder.create_block();
                let last = members.len().saturating_sub(1);
                for (position, member) in members.iter().enumerate() {
                    let arm = self.builder.create_block();
                    let next = (position < last).then(|| self.builder.create_block());
                    match next {
                        Some(next) => self.emit_type_pattern_test(
                            receiver,
                            &Tir2Ty::from(member.clone()),
                            arm,
                            next,
                        )?,
                        None => self.builder.goto(arm),
                    }
                    self.builder.set_current_block(arm);
                    let narrowed = self.temp(member.clone());
                    self.assign_operand(
                        Place::local(narrowed),
                        Operand::Copy(Place::Local(receiver)),
                    );
                    self.emit_index_on(
                        Operand::Copy(Place::Local(narrowed)),
                        member,
                        key.clone(),
                        access.clone(),
                    )?;
                    if !self.builder.is_current_terminated() {
                        self.builder.goto(join);
                    }
                    if let Some(next) = next {
                        self.builder.set_current_block(next);
                    }
                }
                self.builder.set_current_block(join);
                Ok(())
            }
            _ => {
                let widened = |ty: Option<RuntimeTy>| match ty.map(Tir2Ty::from) {
                    Some(Tir2Ty::Literal(literal, _)) => {
                        Tir2Ty::from_primitive(baml_type::PrimitiveType::from_literal(&literal))
                    }
                    Some(other) => other,
                    None => Tir2Ty::Unknown,
                };
                match access {
                    IndexAccess::Store(value) => {
                        let key_ty = widened(crate::dispatch::operand_ty(
                            self.interner,
                            self.builder.declared(),
                            &key,
                        ));
                        let value_ty = widened(crate::dispatch::operand_ty(
                            self.interner,
                            self.builder.declared(),
                            &value,
                        ));
                        let value_runtime_ty = self.runtime().convert(&value_ty);
                        let mut args = self.emit_frame_type_arg_ops(&[key_ty, value_ty]);
                        args.extend([receiver, key]);
                        self.emit_map_method_call(
                            IndexAccess::Store(value),
                            value_runtime_ty,
                            args,
                        );
                    }
                    IndexAccess::Read(dest) => {
                        let declared_key = crate::dispatch::operand_ty(
                            self.interner,
                            self.builder.declared(),
                            &key,
                        )
                        .unwrap_or(RuntimeTy::Unknown);
                        if matches!(receiver_ty, RuntimeTy::Never)
                            || matches!(declared_key, RuntimeTy::Never)
                        {
                            self.never_entered();
                            return Ok(());
                        }
                        let flat_key = Tir2Ty::from(
                            self.unfold_index_receiver(&declared_key, &mut Vec::new()),
                        );
                        let mut instantiations: Vec<Tir2Ty> = Vec::new();
                        for member in baml_compiler2_hir_ty::infer::operand_members(
                            self.lang(),
                            &baml_type::interned::ClosedTy::from_plain(&flat_key),
                        ) {
                            let member = baml_type::interned::ClosedTy::try_from(member)
                                .expect("widening a closed type's members keeps them closed")
                                .to_plain();
                            if !instantiations.contains(&member) {
                                instantiations.push(member);
                            }
                        }
                        match instantiations.as_slice() {
                            [] => {
                                return Err(self.internal_error_here("an index key with no type"));
                            }
                            [only] => {
                                self.emit_index_dispatch(receiver, key, only.clone(), dest)?;
                                return Ok(());
                            }
                            _ => {}
                        }
                        let key = self.operand_to_local(key, declared_key.clone());
                        let join = self.builder.create_block();
                        for idx in instantiations {
                            let arm = self.builder.create_block();
                            let next = self.builder.create_block();
                            let snapshot = self.temp(declared_key.clone());
                            self.assign_operand(
                                Place::local(snapshot),
                                Operand::Copy(Place::Local(key)),
                            );
                            let saved = self.atomic_pattern_test;
                            self.atomic_pattern_test = true;
                            let tested = self.emit_type_pattern_test(snapshot, &idx, arm, next);
                            self.atomic_pattern_test = saved;
                            tested?;
                            self.builder.set_current_block(arm);
                            let narrowed = self.temp(self.runtime().convert(&idx));
                            self.assign_operand(
                                Place::local(narrowed),
                                Operand::Copy(Place::Local(snapshot)),
                            );
                            self.emit_index_dispatch(
                                receiver.clone(),
                                Operand::Copy(Place::Local(narrowed)),
                                idx,
                                dest.clone(),
                            )?;
                            if !self.builder.is_current_terminated() {
                                self.builder.goto(join);
                            }
                            self.builder.set_current_block(next);
                        }
                        self.builder.unreachable();
                        self.builder.set_current_block(join);
                    }
                }
                Ok(())
            }
        }
    }

    fn emit_index_dispatch(
        &mut self,
        receiver: Operand,
        key: Operand,
        idx: Tir2Ty,
        dest: Place,
    ) -> Lowered<()> {
        let generic_params = self.enclosing_generic_params();
        let iface = tir2_interface_to_template(
            &self.baml_decl("ops", "Index"),
            &[idx],
            &[],
            &self.runtime(),
            &generic_params,
        );
        let result_ty = crate::dispatch::place_ty(self.interner, self.builder.declared(), &dest)
            .unwrap_or(RuntimeTy::Unknown);
        self.emit_virtual_call_with_operands(
            iface,
            "index",
            vec![receiver, key],
            0,
            0,
            None,
            false,
            result_ty,
            dest,
        )
    }

    fn emit_map_method_call(
        &mut self,
        access: IndexAccess,
        value_ty: RuntimeTy,
        mut args: Vec<Operand>,
    ) {
        let (method, call_dest, copy_to) = match access {
            IndexAccess::Read(dest @ Place::Local(_)) => ("index", dest, None),
            IndexAccess::Read(dest) => (
                "index",
                Place::local(self.checked_temp(value_ty)),
                Some(dest),
            ),
            IndexAccess::Store(value) => {
                args.push(value);
                let result_ty = crate::ir::union_of(self.hir_facts(), [value_ty, RuntimeTy::Null]);
                ("set", Place::local(self.checked_temp(result_ty)), None)
            }
        };
        let map_fn = self.lang_class_method(baml_base::LangPackage::Baml, "Map", method);
        let map_fn_id = self.interner.intern_func(map_fn);
        let callee = Operand::Constant(Constant::Function(map_fn_id));
        let resume = self.builder.create_block();
        self.builder
            .call_with_type_args(callee, args, 2, false, call_dest.clone(), resume);
        self.builder.set_current_block(resume);
        if let Some(dest) = copy_to {
            self.assign_operand(dest, Operand::Copy(call_dest));
        }
    }

    fn emit_array_call(
        &mut self,
        method: &str,
        list: Local,
        args: Vec<Operand>,
        dest: Local,
    ) -> Lowered<()> {
        let list_ty = self
            .unfold_index_receiver(&self.local_decl_ty(list), &mut Vec::new())
            .strip_null();
        let RuntimeTy::List(element) = list_ty else {
            return Err(self.internal_error_here("a list operation whose receiver is not a list"));
        };
        let mut all = self.emit_frame_type_arg_ops(&[Tir2Ty::from(*element)]);
        all.push(Operand::Copy(Place::local(list)));
        all.extend(args);
        let func_ref = self.lang_class_method(baml_base::LangPackage::Baml, "Array", method);
        let func_id = self.interner.intern_func(func_ref);
        let callee = Operand::Constant(Constant::Function(func_id));
        let resume = self.builder.create_block();
        self.builder
            .call_with_type_args(callee, all, 1, false, Place::local(dest), resume);
        self.builder.set_current_block(resume);
        Ok(())
    }

    fn lower_array_spread_tail(
        &mut self,
        expr_id: AstExprId,
        element_ty: crate::TyTemplate,
        leading: Vec<Operand>,
        rest: &[AstArrayElement],
        dest: Place,
    ) -> Lowered<()> {
        let list_ty = self.expr_ty(expr_id)?;
        let list = self.temp(list_ty);
        self.builder
            .assign(Place::local(list), Rvalue::Array(element_ty, leading));
        for element in rest {
            match *element {
                AstArrayElement::Item(item) => {
                    let value = self.lower_to_operand(item)?;
                    let length = self.temp(RuntimeTy::Int);
                    self.emit_array_call("push", list, vec![value], length)?;
                }
                AstArrayElement::Spread(operand) => {
                    let operand_ty = self.expr_ty(operand)?;
                    let source = self.temp(operand_ty);
                    self.lower_expr(operand, Place::local(source))?;
                    let end = self.array_len_local(list);
                    let none = self.const_int_local(0);
                    let ignored = self.temp(RuntimeTy::Null);
                    self.emit_array_call(
                        "splice",
                        list,
                        vec![
                            Operand::Copy(Place::local(end)),
                            Operand::Copy(Place::local(none)),
                            Operand::Copy(Place::local(source)),
                        ],
                        ignored,
                    )?;
                }
            }
        }
        self.builder
            .assign(dest, Rvalue::Use(Operand::Copy(Place::local(list))));
        Ok(())
    }

    fn emit_map_spread(&mut self, map: &Place, source: Local) -> Lowered<()> {
        let source_ty = self
            .unfold_index_receiver(&self.local_decl_ty(source), &mut Vec::new())
            .strip_null();
        let (key, value) = match source_ty {
            RuntimeTy::Map { key, value } => (key, value),
            RuntimeTy::Never => return Ok(()),
            _ => {
                return Err(self.internal_error_here("a map spread whose operand is not a map"));
            }
        };
        let lists = [&key, &value].map(|ty| RuntimeTy::List(ty.clone()));
        let entries = self.checked_temp(RuntimeTy::Tuple(lists.clone().into()));
        let mut args = self.emit_frame_type_arg_ops(&[
            Tir2Ty::from((*key).clone()),
            Tir2Ty::from((*value).clone()),
        ]);
        args.push(Operand::Copy(Place::local(source)));
        let func_ref = self.lang_class_method(baml_base::LangPackage::Baml, "Map", "_entries");
        let func_id = self.interner.intern_func(func_ref);
        let callee = Operand::Constant(Constant::Function(func_id));
        let resume = self.builder.create_block();
        self.builder
            .call_with_type_args(callee, args, 2, false, Place::local(entries), resume);
        self.builder.set_current_block(resume);
        let [keys, values] = lists.map(|ty| self.checked_temp(ty));
        for (slot, list) in [keys, values].into_iter().enumerate() {
            self.builder.assign(
                Place::local(list),
                Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::local(entries)),
                    field: slot,
                })),
            );
        }
        let length = self.array_len_local(keys);
        let index = self.const_int_local(0);
        let one = self.const_int_local(1);

        let header = self.builder.create_block();
        let body = self.builder.create_block();
        let exit = self.builder.create_block();
        if !self.builder.is_current_terminated() {
            self.builder.goto(header);
        }

        self.builder.set_current_block(header);
        let more = self.temp(RuntimeTy::Bool);
        self.builder.assign(
            Place::local(more),
            Rvalue::BinaryOp {
                op: BinOp::Lt,
                kind: crate::OperandKind::Int,
                left: Operand::Copy(Place::local(index)),
                right: Operand::Copy(Place::local(length)),
            },
        );
        self.builder
            .branch(Operand::Copy(Place::local(more)), body, exit);

        self.builder.set_current_block(body);
        let [key, value] = [(keys, *key), (values, *value)].map(|(list, ty)| {
            let element = self.checked_temp(ty);
            self.builder.assign(
                Place::local(element),
                Rvalue::Use(Operand::Copy(Place::Index {
                    base: Box::new(Place::Local(list)),
                    index,
                    kind: IndexKind::Array,
                })),
            );
            element
        });
        self.emit_map_call(
            Operand::Copy(map.clone()),
            Operand::Copy(Place::local(key)),
            IndexAccess::Store(Operand::Copy(Place::local(value))),
        )?;
        self.builder.assign(
            Place::local(index),
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: crate::OperandKind::Int,
                left: Operand::Copy(Place::local(index)),
                right: Operand::Copy(Place::local(one)),
            },
        );
        self.builder.goto(header);

        self.builder.set_current_block(exit);
        Ok(())
    }

    fn try_resolve_to_local(&self, expr_id: AstExprId) -> Option<Local> {
        let expr = &self.body.exprs[expr_id];
        if let AstExpr::Path(segments) = expr {
            if segments.len() == 1 {
                if let Some(local) = self.local_for_path(expr_id, &segments[0])
                    && !self.builder.local_decl(local).is_captured
                {
                    return Some(local);
                }
            }
        }
        None
    }

    fn scrutinee_local(&mut self, scrutinee: AstExprId) -> Lowered<Local> {
        if let Some(local) = self.try_resolve_to_local(scrutinee) {
            return Ok(local);
        }
        let value = self.lower_to_operand(scrutinee)?;
        let ty = self.expr_ty(scrutinee)?;
        Ok(self.operand_to_local(value, ty))
    }

    fn copied_out(&mut self, place: Place, ty: RuntimeTy) -> Local {
        let local = self.checked_temp(ty);
        self.assign_operand(Place::local(local), Operand::Copy(place));
        local
    }

    fn call_primitive_formatter(&mut self, args: Vec<Operand>, dest: Place, target: BlockId) {
        let formatter =
            self.lang_function(baml_base::LangPackage::Baml, &[], "_to_string_primitive");
        let formatter = Operand::Constant(Constant::Function(self.interner.intern_func(formatter)));
        let (call_dest, projection) = match dest {
            Place::Local(_) => (dest, None),
            projection => (Place::local(self.temp(RuntimeTy::String)), Some(projection)),
        };
        self.builder
            .call(formatter, args, call_dest.clone(), target);
        self.builder.set_current_block(target);
        self.store_call_result(call_dest, projection);
    }

    fn call_result_place(
        &mut self,
        dest: Place,
        ty: impl FnOnce(&mut Self) -> Lowered<RuntimeTy>,
    ) -> Lowered<(Place, Option<Place>)> {
        match dest {
            Place::Local(_) => Ok((dest, None)),
            projection => {
                let ty = ty(self)?;
                Ok((Place::local(self.checked_temp(ty)), Some(projection)))
            }
        }
    }

    fn store_call_result(&mut self, call_dest: Place, projection: Option<Place>) {
        if let Some(projection) = projection {
            self.assign_operand(projection, Operand::Copy(call_dest));
        }
    }

    fn store_call_result_in_new_block(&mut self, call_dest: Place, projection: Option<Place>) {
        if let Some(projection) = projection {
            let after = self.builder.create_block();
            self.assign_operand(projection, Operand::Copy(call_dest));
            self.builder.goto(after);
            self.builder.set_current_block(after);
        }
    }

    fn operand_to_local(&mut self, op: Operand, ty: RuntimeTy) -> Local {
        match op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => l,
            _ => {
                let temp = self.checked_temp(ty);
                self.assign_operand(Place::local(temp), op);
                temp
            }
        }
    }

    fn try_lower_interface_dispatch(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        base: AstExprId,
        method: &Name,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<bool> {
        let Some(view) = self.dispatch_target_for_member_access(callee, base, method)? else {
            return Ok(false);
        };
        if self
            .interface_ref_of_type_name(&view.0)
            .and_then(|interface| self.interface_method_shape(interface, method))
            .is_some_and(|shape| !shape.takes_self)
        {
            return Ok(false);
        }
        let Some((decl_tn, decl_args, decl_assoc)) = self.dispatch_view_for_call(&view, method)
        else {
            return Ok(false);
        };
        let receiver_op = self.lower_to_operand(base)?;
        let receiver_op = self.null_free_receiver(callee, base, receiver_op)?;
        let receiver_ty = self.expr_ty(base)?;
        let recv_local = self.operand_to_local(receiver_op, receiver_ty);
        self.emit_virtual_call(
            recv_local,
            &decl_tn,
            &decl_args,
            &decl_assoc,
            method,
            expr_id,
            args,
            dest,
        )
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_direct_call(
        &mut self,
        func: FunctionRef<'db>,
        args: Vec<Operand>,
        ntypeargs: usize,
        layout: Option<baml_type::CallLayout>,
        has_trace: bool,
        result_ty: RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        let (call_dest, projection) = self.call_result_place(dest, |_| Ok(result_ty))?;
        let resume = self.builder.create_block();
        let func_id = self.interner.intern_func(func);
        self.emit_call(
            Operand::Constant(Constant::Function(func_id)),
            args,
            ntypeargs,
            layout,
            has_trace,
            call_dest.clone(),
            resume,
        )?;
        self.builder.set_current_block(resume);
        self.store_call_result(call_dest, projection);
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_call(
        &mut self,
        callee: Operand,
        args: Vec<Operand>,
        ntypeargs: usize,
        layout: Option<baml_type::CallLayout>,
        has_trace: bool,
        call_dest: Place,
        target: BlockId,
    ) -> Lowered<()> {
        let function = match &callee {
            Operand::Constant(Constant::Function(func_id)) => {
                self.interner.resolve_function_ref(*func_id)
            }
            _ => None,
        };
        if let Some(func) = function {
            let mut operands = args;
            if layout.is_some() {
                let values = operands.split_off(ntypeargs);
                operands.extend(crate::dispatch::arguments_for_callee(
                    self.db,
                    func,
                    &values,
                    layout.as_ref(),
                    has_trace,
                ));
            }
            self.builder
                .call_with_type_args(callee, operands, ntypeargs, has_trace, call_dest, target);
            return Ok(());
        }
        let Some(layout) = layout.filter(|_| ntypeargs == 0) else {
            return Err(self.internal_error_here(
                "MIR lowered a call through a value that TIR recorded no call plan for, or that \
                 passes type arguments",
            ));
        };
        self.builder
            .call_value(callee, args, layout, has_trace, call_dest, target);
        Ok(())
    }

    fn receiver_ty(&self, access: AstExprId, base: AstExprId) -> Lowered<RuntimeTy> {
        match &self.body.exprs[access] {
            AstExpr::OptionalMemberAccess { .. } => self.present_ty(access),
            _ => self.expr_ty(base),
        }
    }

    fn null_free_receiver(
        &mut self,
        access: AstExprId,
        base: AstExprId,
        operand: Operand,
    ) -> Lowered<Operand> {
        if !matches!(
            &self.body.exprs[access],
            AstExpr::OptionalMemberAccess { .. }
        ) {
            return Ok(operand);
        }
        let present_ty = self.receiver_ty(access, base)?;
        Ok(match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                Operand::Copy(self.value_at(place, present_ty))
            }
            constant @ Operand::Constant(_) => constant,
        })
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_virtual_call(
        &mut self,
        recv_local: Local,
        iface_tn: &DeclName,
        iface_type_args: &[Tir2Ty],
        iface_assoc: &[(Name, Tir2Ty)],
        method: &Name,
        expr_id: AstExprId,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<bool> {
        let mut value_ops = vec![Operand::Copy(Place::Local(recv_local))];
        value_ops.extend(self.lower_call_arg_operands(expr_id, args)?);
        self.emit_virtual_call_with_value_operands(
            0,
            value_ops,
            iface_tn,
            iface_type_args,
            iface_assoc,
            method,
            expr_id,
            dest,
        )
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_virtual_call_with_value_operands(
        &mut self,
        self_arg: usize,
        value_ops: Vec<Operand>,
        iface_tn: &DeclName,
        iface_type_args: &[Tir2Ty],
        iface_assoc: &[(Name, Tir2Ty)],
        method: &Name,
        expr_id: AstExprId,
        dest: &Place,
    ) -> Lowered<bool> {
        if iface_type_args.is_empty()
            && iface_assoc.is_empty()
            && value_ops.len() == 1
            && method.as_str() == baml_type::StructuralInterface::ToString.primary_method()
            && baml_compiler2_hir_ty::impls::structural_interface(self.db, iface_tn)
                == Some(baml_type::StructuralInterface::ToString)
            && let Some(Operand::Copy(Place::Local(receiver))) = value_ops.get(self_arg)
            && let Some(rendering) =
                primitive_rendering(&Tir2Ty::from(self.local_decl_ty(*receiver)))
        {
            match rendering {
                PrimitiveRendering::Itself => {
                    let [value] = <[_; 1]>::try_from(value_ops).expect("one receiver");
                    self.assign_operand(dest.clone(), value);
                }
                PrimitiveRendering::Formatted => {
                    let target = self.builder.create_block();
                    self.call_primitive_formatter(value_ops, dest.clone(), target);
                }
            }
            return Ok(true);
        }
        let interface = self.interface_ref_of_type_name(iface_tn).ok_or_else(|| {
            self.internal_error(
                &format!(
                    "virtual call through `{}`, which names no interface",
                    iface_tn.name()
                ),
                expr_id,
            )
        })?;
        let shape = layout::interface_requires_closure(self.db, interface)
            .into_iter()
            .find_map(|declaring| self.interface_method_shape(declaring, method))
            .ok_or_else(|| {
                self.internal_error(
                    &format!(
                        "virtual call of `{method}` through `{}`, whose declaration and \
                         `requires` closure declare no such method",
                        iface_tn.name()
                    ),
                    expr_id,
                )
            })?;
        let method_arg_count = shape.frame_len - shape.own_start;
        let type_arg_ops = self.lower_call_type_args(expr_id, None);
        let method_type_arg_ops = if method_arg_count == 0 {
            Vec::new()
        } else {
            let skip = type_arg_ops.len().saturating_sub(method_arg_count);
            type_arg_ops[skip..].to_vec()
        };
        let ntypeargs = method_type_arg_ops.len();
        let mut all_args = Vec::with_capacity(ntypeargs + value_ops.len());
        all_args.extend(method_type_arg_ops);
        all_args.extend(value_ops);
        let generic_params = self.enclosing_generic_params();
        let iface_template = tir2_interface_to_template(
            iface_tn,
            iface_type_args,
            iface_assoc,
            &self.runtime(),
            &generic_params,
        );
        let result_ty = self.expr_ty(expr_id)?;
        let argument_layout = self.call_argument_layout(expr_id, all_args.len() - ntypeargs)?;
        self.emit_virtual_call_with_operands(
            iface_template,
            method.as_str(),
            all_args,
            ntypeargs,
            self_arg,
            argument_layout,
            self.call_trace_arg(expr_id).is_some(),
            result_ty,
            dest.clone(),
        )?;
        Ok(true)
    }

    fn emit_operator_call(
        &mut self,
        iface: TyTemplateInterface,
        method: &str,
        args: Vec<Operand>,
        result_ty: RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        self.emit_virtual_call_with_operands(
            iface, method, args, 0, 0, None, false, result_ty, dest,
        )
    }

    fn emit_operator_call_into(
        &mut self,
        iface: TyTemplateInterface,
        method: &str,
        args: Vec<Operand>,
        result_ty: &RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        let call_dest = self.call_destination(&dest, result_ty);
        self.emit_operator_call(iface, method, args, result_ty.clone(), call_dest.clone())?;
        if call_dest != dest && !self.builder.is_current_terminated() {
            self.assign_value(dest, Operand::Copy(call_dest), result_ty);
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, clippy::needless_pass_by_value)]
    fn emit_virtual_call_with_operands(
        &mut self,
        iface: TyTemplateInterface,
        method: &str,
        args: Vec<Operand>,
        ntypeargs: usize,
        self_arg: usize,
        argument_layout: Option<baml_type::CallLayout>,
        has_trace: bool,
        result_ty: RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        let bcu_iface = self.intern_iface_template(&iface);
        let layout = match argument_layout {
            Some(layout) => layout,
            None => crate::signature::interface_method(self.interner, &bcu_iface, method)
                .map(|function| crate::function_layout(self.db, function))
                .ok_or_else(|| {
                    self.internal_error_here(&format!(
                        "a call of `{method}` on an interface that does not declare it"
                    ))
                })?,
        };
        let resume = self.builder.create_block();
        let (call_dest, projection) = self.call_result_place(dest, |_| Ok(result_ty))?;
        self.builder.virtual_call(
            bcu_iface,
            method.to_string(),
            args,
            ntypeargs,
            self_arg,
            (layout, has_trace),
            call_dest.clone(),
            resume,
        );
        self.builder.set_current_block(resume);
        self.store_call_result(call_dest, projection);
        Ok(())
    }

    fn emit_virtual_bound_method(
        &mut self,
        expr_id: AstExprId,
        recv_local: Local,
        view: &InterfaceTypeView,
        method: &Name,
        dest: Place,
    ) -> Lowered<()> {
        let (decl_tn, decl_args, decl_assoc) = self.interface_view_declaring_method(view, method);
        let generic_params = self.enclosing_generic_params();
        let iface_template = tir2_interface_to_template(
            &decl_tn,
            &decl_args,
            &decl_assoc,
            &self.runtime(),
            &generic_params,
        );
        let bcu_iface = self.intern_iface_template(&iface_template);
        let bound = Rvalue::MakeVirtualBoundMethod {
            iface: bcu_iface,
            method: method.to_string(),
            receiver: Operand::Copy(Place::Local(recv_local)),
            type_args: Vec::new(),
        };
        let callee = self
            .tir_path_final_resolution(expr_id)
            .or_else(|| self.tir_resolution(expr_id))
            .and_then(|resolution| resolution.callable(self.db));
        match callee {
            Some(callee) => self.assign_specialized_bound_value(expr_id, dest, callee, bound),
            None => {
                if self.tir_call_plan(expr_id).is_some() {
                    return Err(self.internal_error(
                        "an inferred interface-method value names no callable",
                        expr_id,
                    ));
                }
                self.builder.assign(dest, bound);
                Ok(())
            }
        }
    }

    fn path_receiver_root(&mut self, expr_id: AstExprId, name: &Name) -> Lowered<Option<Place>> {
        Ok(match self.place_for_path(expr_id, name) {
            Some(place) => Some(self.root_at_read_type(expr_id, place)),
            None => self.load_top_level_let_root(expr_id)?.map(Place::local),
        })
    }

    fn path_receiver_operand(
        &mut self,
        expr_id: AstExprId,
        receiver_segments: &[Name],
    ) -> Lowered<Operand> {
        if receiver_segments.len() == 1 {
            return Ok(self
                .path_receiver_root(expr_id, &receiver_segments[0])?
                .map_or_else(|| Operand::Constant(Constant::Null), Operand::Copy));
        }
        let recv_ty = self.path_receiver_ty(expr_id, receiver_segments)?;
        let recv_local = self.checked_temp(recv_ty);
        self.lower_multi_segment_path_as_field_chain(
            expr_id,
            receiver_segments,
            Place::local(recv_local),
        )?;
        Ok(Operand::copy_local(recv_local))
    }

    fn resolution_takes_self(
        &self,
        resolution: &crate::inference_provider::MemberResolution<'db>,
        free_by_callable: bool,
    ) -> bool {
        use crate::inference_provider::MemberResolution;
        match resolution {
            MemberResolution::Free { func } => {
                free_by_callable && callable_takes_self(self.db, *func)
            }
            MemberResolution::Method {
                callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                ..
            } => callable_takes_self(self.db, *func),
            MemberResolution::Method {
                callee:
                    MethodCallee::Virtual {
                        interface, method, ..
                    },
                ..
            } => match interface {
                DeclRef::Source(_) => true,
                DeclRef::External(interface) => {
                    self.virtual_slot_takes_self(DeclRef::External(*interface), method)
                        == Some(true)
                }
            },
            MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::InterfaceVirtualField { .. } => false,
        }
    }

    fn lower_path_receiver_to_local(
        &mut self,
        callee: AstExprId,
        receiver_segments: &[Name],
        recv_root: Place,
    ) -> Lowered<Local> {
        let recv_ty_idx = receiver_segments.len() - 1;
        let recv_ty = self
            .tir_path_segment_type(callee, recv_ty_idx)
            .cloned()
            .map(|t| self.convert_tir_ty_for_runtime(&t))
            .ok_or_else(|| {
                self.internal_error("the checker recorded no type for a method receiver", callee)
            })?;
        if receiver_segments.len() == 1 {
            return Ok(self.operand_to_local(Operand::Copy(recv_root), recv_ty));
        }
        let local = self.checked_temp(recv_ty);
        self.lower_multi_segment_path_as_field_chain(
            callee,
            receiver_segments,
            Place::local(local),
        )?;
        Ok(local)
    }

    fn interface_method_shape(
        &self,
        interface: InterfaceRef<'db>,
        method: &Name,
    ) -> Option<InterfaceMethodShape> {
        match interface {
            DeclRef::Source(iface_loc) => {
                use baml_compiler2_hir::item_data::{function_data, interface_data};
                let data = interface_data(self.db, iface_loc);
                let fn_loc = data
                    .methods
                    .iter()
                    .copied()
                    .find(|&fn_loc| function_data(self.db, fn_loc).name == *method)?;
                let signature = baml_compiler2_hir::signature::function_signature(self.db, fn_loc);
                let interface_generics = data.generic_params.len();
                let own_start = 1 + interface_generics;
                let frame_len = own_start + function_data(self.db, fn_loc).generic_params.len();
                Some(InterfaceMethodShape {
                    takes_self: signature
                        .params
                        .first()
                        .is_some_and(|param| param.name.as_str() == "self"),
                    dispatch_param: match callable_self_dispatch(self.db, DeclRef::Source(fn_loc)) {
                        SelfDispatch::OnParam(index) => Some(index),
                        SelfDispatch::NoSelfParam | SelfDispatch::Breaks(_) => None,
                    },
                    interface_generics,
                    own_start,
                    frame_len,
                })
            }
            DeclRef::External(interface) => {
                let row =
                    baml_compiler2_hir_ty::extern_loc::extern_interface_row(self.db, interface);
                let method = extern_interface_method(self.db, interface.head(self.db), method)?;
                let interface_generics = row.generic_params.len();
                let own_start = 1 + interface_generics;
                let frame_len = own_start
                    + baml_compiler2_hir_ty::extern_loc::extern_function_row(self.db, method)
                        .generic_params
                        .len();
                Some(InterfaceMethodShape {
                    takes_self: callable_takes_self(self.db, DeclRef::External(method)),
                    dispatch_param: match callable_self_dispatch(self.db, DeclRef::External(method))
                    {
                        SelfDispatch::OnParam(index) => Some(index),
                        SelfDispatch::NoSelfParam | SelfDispatch::Breaks(_) => None,
                    },
                    interface_generics,
                    own_start,
                    frame_len,
                })
            }
        }
    }

    fn try_lower_interface_field_access(
        &mut self,
        recv_local: Local,
        iface_tn: &DeclName,
        iface_type_args: &[Tir2Ty],
        iface_assoc: &[(Name, Tir2Ty)],
        field: &Name,
        dest: &Place,
    ) -> bool {
        let view = (iface_tn.clone(), iface_type_args.into(), iface_assoc.into());
        let Some((iface, field_index)) = self.virtual_field_wire_target(&view, field) else {
            return false;
        };
        self.emit_virtual_field_access(recv_local, iface, field_index, field, dest);
        true
    }

    fn virtual_field_wire_target(
        &mut self,
        view: &InterfaceTypeView,
        field: &Name,
    ) -> Option<(TyTemplateInterface, u32)> {
        let InterfaceMember::Field {
            declaring: (decl_tn, decl_args, decl_assoc),
            index: field_index,
        } = self.resolve_interface_member(view, field)
        else {
            return None;
        };
        let generic_params = self.enclosing_generic_params();
        Some((
            tir2_interface_to_template(
                &decl_tn,
                &decl_args,
                &decl_assoc,
                &self.runtime(),
                &generic_params,
            ),
            field_index,
        ))
    }

    #[expect(clippy::needless_pass_by_value)]
    fn emit_virtual_field_access(
        &mut self,
        recv_local: Local,
        iface: TyTemplateInterface,
        field_index: u32,
        field: &Name,
        dest: &Place,
    ) {
        let bcu_iface = self.intern_iface_template(&iface);
        self.builder.assign(
            dest.clone(),
            Rvalue::VirtualFieldAccess {
                iface: bcu_iface,
                receiver: Operand::Copy(Place::Local(recv_local)),
                field_index,
                field: field.clone(),
            },
        );
    }

    fn virtual_field_assign_view(
        &mut self,
        target: AstExprId,
        base: AstExprId,
        field: &Name,
    ) -> Lowered<Option<InterfaceTypeView>> {
        if let Some((view, _index)) = self.tir_virtual_field_view(target) {
            return Ok(Some(view));
        }
        self.interface_receiver_for_field_access(base, field)
    }

    fn virtual_field_assign_target(
        &mut self,
        target: AstExprId,
    ) -> Lowered<Option<VirtualFieldTarget>> {
        match &self.body.exprs[target] {
            AstExpr::MemberAccess { base, member } => {
                let (base, field) = (*base, member.clone());
                let Some(view) = self.virtual_field_assign_view(target, base, &field)? else {
                    return Ok(None);
                };
                let Some((iface, field_index)) = self.virtual_field_wire_target(&view, &field)
                else {
                    return Ok(None);
                };
                let recv_op = self.lower_to_operand(base)?;
                let receiver = self.operand_to_local(recv_op, self.expr_ty(base)?);
                Ok(Some(VirtualFieldTarget {
                    receiver,
                    field,
                    iface,
                    field_index,
                }))
            }
            AstExpr::Path(segments) if segments.len() >= 2 => {
                let segments = segments.clone();
                let field = segments.last().expect("checked non-empty").clone();
                let prefix_idx = segments.len() - 2;
                let Some(view) =
                    self.interface_receiver_for_path_prefix(target, prefix_idx, &field)
                else {
                    return Ok(None);
                };
                let Some((iface, field_index)) = self.virtual_field_wire_target(&view, &field)
                else {
                    return Ok(None);
                };
                let Some(root) = self.path_receiver_root(target, &segments[0])? else {
                    return Ok(None);
                };
                let receiver = self.lower_path_receiver_to_local(
                    target,
                    &segments[..segments.len() - 1],
                    root,
                )?;
                let ty = self.local_decl_ty(receiver);
                let receiver = self.copied_out(Place::local(receiver), ty);
                Ok(Some(VirtualFieldTarget {
                    receiver,
                    field,
                    iface,
                    field_index,
                }))
            }
            _ => Ok(None),
        }
    }

    fn try_lower_virtual_field_assign(
        &mut self,
        target: AstExprId,
        value: AstExprId,
    ) -> Lowered<bool> {
        let Some(field_target) = self.virtual_field_assign_target(target)? else {
            return Ok(false);
        };
        let value_op = self.lower_to_operand(value)?;
        self.emit_interface_field_store(&field_target, value_op);
        Ok(true)
    }

    fn try_lower_virtual_field_assign_op(
        &mut self,
        target: AstExprId,
        op: AstAssignOp,
        value: AstExprId,
    ) -> Lowered<bool> {
        let Some(field_target) = self.virtual_field_assign_target(target)? else {
            return Ok(false);
        };
        let current = self.checked_temp(self.expr_ty(target)?);
        self.emit_virtual_field_access(
            field_target.receiver,
            field_target.iface.clone(),
            field_target.field_index,
            &field_target.field,
            &Place::local(current),
        );
        self.emit_assign_op(Place::local(current), target, op, value)?;
        self.emit_interface_field_store(&field_target, Operand::Copy(Place::Local(current)));
        Ok(true)
    }

    fn emit_interface_field_store(&mut self, target: &VirtualFieldTarget, value: Operand) {
        let bcu_iface = self.intern_iface_template(&target.iface);
        self.builder.virtual_field_store(
            bcu_iface,
            Operand::Copy(Place::Local(target.receiver)),
            target.field_index,
            target.field.clone(),
            value,
        );
    }

    fn resolve_ty_projections(&self, ty: &Tir2Ty) -> Tir2Ty {
        baml_type::normalize::normalize(ty, self.hir_facts())
    }

    fn hir_facts(&self) -> &baml_compiler2_hir_ty::facts::Facts<'db> {
        &self.facts
    }

    fn resolve_projection_bounds(&self, ty: &Tir2Ty) -> Vec<Tir2Ty> {
        use baml_type::normalize::TypeContext;
        let Tir2Ty::AssociatedTypeProjection {
            interface: iface,
            member,
            ..
        } = ty
        else {
            return Vec::new();
        };
        self.hir_facts()
            .associated_type_bound(iface, member.clone())
            .iter()
            .map(baml_type::Interface::to_ty)
            .collect()
    }

    fn interface_closure_type_name_views(
        &self,
        iface_tn: &DeclName,
        iface_type_args: &[Tir2Ty],
        iface_assoc: &[(Name, Tir2Ty)],
    ) -> Option<Vec<InterfaceTypeView>> {
        if !self.is_interface_type_name(iface_tn) {
            return None;
        }
        let iface_decl = iface_tn.clone();
        let root = baml_type::Interface::new(
            iface_decl,
            iface_type_args.to_vec().into_boxed_slice(),
            iface_assoc.to_vec().into_boxed_slice(),
        );
        let subject = root.to_ty();
        let mut views: Vec<InterfaceTypeView> =
            vec![(iface_tn.clone(), iface_type_args.into(), iface_assoc.into())];
        views.extend(
            baml_compiler2_hir_ty::impls::direct_requires_closure_plain(
                self.db,
                &root,
                &subject,
                baml_compiler2_hir_ty::impls::REQUIRES_CLOSURE_FUEL,
            )
            .into_iter()
            .map(|reference| {
                (
                    reference.name.clone(),
                    reference
                        .generics
                        .iter()
                        .map(|ty| self.resolve_ty_projections(ty))
                        .collect(),
                    reference
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), self.resolve_ty_projections(ty)))
                        .collect(),
                )
            }),
        );
        Some(views)
    }

    fn resolve_implements_target_view(
        &self,
        target_store: &baml_compiler2_hir::type_ref::TypeRefStore,
        target: baml_compiler2_hir::type_ref::TypeRefId,
        associated_type_bindings: &[baml_compiler2_hir::item_data::AssociatedTypeBindingData],
        class_loc: baml_compiler2_hir::loc::ClassLoc<'db>,
    ) -> Option<InterfaceTypeView> {
        let class_file = class_loc.file(self.db);
        let class_pkg = baml_compiler2_hir::file_package::file_package(self.db, class_file);
        let class_pkg_items = package_items(self.db, class_pkg.root);
        let target_loc = resolve_ref_to_interface_loc(
            self.db,
            target_store,
            target,
            class_pkg_items,
            &class_pkg.namespace_path,
        )?;
        let target_data = baml_compiler2_hir::item_data::interface_data(self.db, target_loc);
        let class_generic_params =
            baml_compiler2_hir_ty::lower::class_generic_frame(self.db, class_loc);
        let target_generic_params =
            baml_compiler2_hir_ty::lower::interface_declared_params(self.db, target_loc);
        let target_qtn = qualify_def(
            self.db,
            Definition::Interface(target_loc),
            &target_data.name,
        );
        let target_args = lower_ref_interface_target_args(
            self.db,
            target_store,
            target,
            class_pkg_items,
            &class_pkg.namespace_path,
            &class_generic_params,
            &baml_compiler2_hir_ty::lower::class_generic_bounds(self.db, class_loc),
        );
        let target_iface_pkg =
            baml_compiler2_hir::file_package::file_package(self.db, target_loc.file(self.db));
        let mut bindings = baml_type_runtime::bind_type_vars(&target_generic_params, &target_args);
        for param in &class_generic_params {
            bindings
                .entry(param.clone())
                .or_insert_with(|| Tir2Ty::TypeVar(param.clone()));
        }
        let associated_bindings = target_data
            .associated_types
            .iter()
            .filter_map(|assoc| {
                if let Some(binding) = associated_type_bindings
                    .iter()
                    .find(|binding| binding.name == assoc.name)
                    && let Some(type_ref) = binding.type_ref
                {
                    let ty = lower_ref_with_bindings(
                        self.db,
                        target_store,
                        type_ref,
                        class_pkg_items,
                        &class_pkg.namespace_path,
                        &bindings,
                        &baml_compiler2_hir_ty::lower::class_generic_bounds(self.db, class_loc),
                    );
                    return Some((assoc.name.clone(), ty));
                }
                assoc.default.map(|default| {
                    let ty = lower_ref_with_bindings(
                        self.db,
                        &target_data.type_refs,
                        default,
                        class_pkg_items,
                        &target_iface_pkg.namespace_path,
                        &bindings,
                        &baml_compiler2_hir_ty::lower::class_generic_bounds(self.db, class_loc),
                    );
                    (assoc.name.clone(), ty)
                })
            })
            .collect();
        Some((target_qtn, target_args.into(), associated_bindings))
    }

    fn implements_block_iface_target(
        &self,
    ) -> Option<&'db baml_compiler2_hir::item_data::MethodInterfaceTarget> {
        let func_loc = self.func_loc?;
        baml_compiler2_hir::item_data::method_interface_target(self.db, func_loc).as_ref()
    }

    fn implements_subject_tir_ty(&self) -> Option<Tir2Ty> {
        use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
        let fl = self.func_loc?;
        match method_owner(self.db, fl)? {
            MethodOwner::Impl(impl_loc) => Some(baml_compiler2_hir_ty::lower::impl_self_ty(
                self.db, impl_loc,
            )),
            MethodOwner::Class(_) | MethodOwner::Interface(_) => None,
        }
    }
}

impl LoweringContext<'_, '_> {
    fn lower_stmt(&mut self, stmt_id: AstStmtId) -> Lowered<()> {
        let prev_span = self.builder.current_source_span;
        if let Some(span) = self.span_for_stmt(stmt_id)
            && let Some(bcu_span) = self.interner.intern_span(span)
        {
            self.builder.current_source_span = Some(bcu_span);
        }

        let stmt = self.body.stmts[stmt_id].clone();
        match stmt {
            AstStmt::Expr(expr_id) => {
                let ty = self.expr_ty(expr_id)?;
                let temp = self.checked_temp(ty);
                self.lower_expr(expr_id, Place::local(temp))?;
            }

            AstStmt::TypeBinding {
                name, else_branch, ..
            } => {
                let binding = self.tir_type_binding(stmt_id).cloned().ok_or_else(|| {
                    self.internal_error_here(&format!(
                        "TIR recorded no binding plan for the scoped type `{name}`"
                    ))
                })?;
                if binding.name != *name {
                    return Err(self.internal_error_here(&format!(
                        "TIR's binding plan names `{}` where the statement binds `{name}`",
                        binding.name
                    )));
                }
                self.scoped_type_binding_params
                    .push(binding.parameter.clone());
                if !binding.bounds.is_empty() {
                    self.facts
                        .add_bounds(binding.parameter.clone(), binding.bounds.clone());
                }
                self.emit_scoped_type_binding(&binding, else_branch)?;
            }

            AstStmt::Let {
                pattern,
                initializer,
                else_branch: Some(else_expr),
                ..
            } => {
                let scrutinee_ty = match initializer {
                    Some(init) => self.expr_ty(init)?,
                    None => self.pat_ty(pattern)?,
                };
                let scrutinee = self.checked_temp(scrutinee_ty);
                if let Some(init) = initializer {
                    self.lower_expr(init, Place::local(scrutinee))?;
                } else {
                    self.assign_constant(Place::local(scrutinee), Constant::Null);
                }

                let bb_match = self.builder.create_block();
                let bb_fail = self.builder.create_block();
                self.lower_pattern_test(scrutinee, pattern, bb_match, bb_fail)?;

                self.builder.set_current_block(bb_fail);
                let else_ty = self.expr_ty(else_expr)?;
                let else_dest = self.checked_temp(else_ty);
                self.lower_expr(else_expr, Place::local(else_dest))?;
                if !self.builder.is_current_terminated() {
                    self.builder.unreachable();
                }

                self.builder.set_current_block(bb_match);
                self.bind_pattern(scrutinee, pattern, DefinitionSite::Statement(stmt_id))?;
            }

            AstStmt::Let {
                pattern,
                initializer,
                ..
            } if self.pattern_contains_structural(pattern) => {
                let local_ty = self.pat_ty(pattern)?;
                let scrutinee = self.checked_temp(local_ty);

                if let Some(init) = initializer {
                    self.lower_expr(init, Place::local(scrutinee))?;
                } else {
                    self.assign_constant(Place::local(scrutinee), Constant::Null);
                }

                self.bind_pattern(scrutinee, pattern, DefinitionSite::Statement(stmt_id))?;
            }

            AstStmt::Let {
                pattern,
                initializer,
                ..
            } => {
                let pat = self.body.patterns[pattern].clone();
                let names: Vec<Name> = pat
                    .bound_names(&self.body.patterns)
                    .into_iter()
                    .cloned()
                    .collect();
                let first_name = names.first().cloned();

                let local_ty = self.pat_ty(pattern)?;
                let site = DefinitionSite::Statement(stmt_id);
                let local = match &first_name {
                    Some(name) => self.declare_binding(pattern, site, name, local_ty.clone())?,
                    None => {
                        let ty = match initializer {
                            Some(init) => self.expr_ty(init)?,
                            None => local_ty.clone(),
                        };
                        self.checked_temp(ty)
                    }
                };

                let value = self.value_place(local);
                if let Some(init) = initializer {
                    self.lower_expr(init, value)?;
                } else {
                    self.assign_constant(value, Constant::Null);
                }

                for extra in names.iter().skip(1) {
                    let alias = self.declare_binding(pattern, site, extra, local_ty.clone())?;
                    let (alias_value, value) = (self.value_place(alias), self.value_place(local));
                    self.assign_operand(alias_value, Operand::Copy(value));
                }
            }

            AstStmt::While {
                condition,
                body,
                after,
                origin,
            } => {
                let bb_cond = self.builder.create_block();
                let bb_body = self.builder.create_block();
                let bb_after = if after.is_some() {
                    self.builder.create_block()
                } else {
                    bb_cond
                };
                let bb_exit = self.builder.create_block();

                let per_iteration_cells = match origin {
                    LoopOrigin::For { init } => self.captured_locals_of_statement(init),
                    LoopOrigin::While => Vec::new(),
                };

                let prev_loop = self.loop_context.take();
                self.loop_context = Some(LoopContext {
                    break_target: bb_exit,
                    continue_target: bb_after,
                    defer_depth: self.defer_stack.len(),
                });

                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_cond);
                }

                self.builder.set_current_block(bb_cond);
                if after.is_none() {
                    self.recell_per_iteration(&per_iteration_cells);
                }
                self.lower_condition(condition, bb_body, bb_exit)?;

                self.builder.set_current_block(bb_body);
                let body_ty = self.expr_ty(body)?;
                let body_temp = self.checked_temp(body_ty);
                self.lower_expr(body, Place::local(body_temp))?;

                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_after);
                }

                if let Some(after_stmt) = after {
                    self.builder.set_current_block(bb_after);
                    self.recell_per_iteration(&per_iteration_cells);
                    self.lower_stmt(after_stmt)?;
                }

                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_cond);
                }

                self.loop_context = prev_loop;
                self.builder.set_current_block(bb_exit);
            }

            AstStmt::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                let bb_header = self.builder.create_block();
                let bb_body = self.builder.create_block();
                let bb_exit = self.builder.create_block();

                let prev_loop = self.loop_context.take();
                self.loop_context = Some(LoopContext {
                    break_target: bb_exit,
                    continue_target: bb_header,
                    defer_depth: self.defer_stack.len(),
                });

                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_header);
                }

                self.builder.set_current_block(bb_header);
                let scrutinee_local = self.scrutinee_local(scrutinee)?;
                self.lower_pattern_test(scrutinee_local, pattern, bb_body, bb_exit)?;

                self.builder.set_current_block(bb_body);
                self.bind_pattern(scrutinee_local, pattern, DefinitionSite::Statement(stmt_id))?;
                let body_temp = self.checked_temp(self.expr_ty(body)?);
                self.lower_expr(body, Place::local(body_temp))?;
                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_header);
                }

                self.loop_context = prev_loop;
                self.builder.set_current_block(bb_exit);
            }

            AstStmt::For {
                binding,
                collection,
                body,
            } => {
                let coll_tir_ty = self.tir_expr_type(collection)?;
                if matches!(coll_tir_ty, Tir2Ty::Never) {
                    return self.lower_dead_for_loop(stmt_id, binding, collection, body);
                }
                let iterable_view = self.iterable_view_for_tir_ty(coll_tir_ty);

                if let Some(iterable_view) = iterable_view {
                    self.lower_iterable_for_loop(
                        stmt_id,
                        binding,
                        collection,
                        body,
                        iterable_view,
                    )?;
                } else {
                    return Err(
                        self.internal_error("for loop collection is not iterable", collection)
                    );
                }
            }

            AstStmt::Return(expr) => {
                let ret = Local(0);
                match expr {
                    Some(e) => self.lower_expr(e, Place::local(ret))?,
                    None => self.assign_constant(Place::local(ret), Constant::Null),
                }
                self.replay_defers_to_depth(0)?;
                self.builder.goto(self.exit_block);
                self.enter_dead_block();
            }

            AstStmt::Throw { value } => {
                let val_op = self.lower_throw_operand(value)?;
                self.emit_throw(val_op);
                self.enter_dead_block();
            }

            AstStmt::Break | AstStmt::Continue => {
                if let Some(ref loop_ctx) = self.loop_context {
                    let target = if matches!(stmt, AstStmt::Break) {
                        loop_ctx.break_target
                    } else {
                        loop_ctx.continue_target
                    };
                    let defer_depth = loop_ctx.defer_depth;
                    self.replay_defers_to_depth(defer_depth)?;
                    self.builder.goto(target);
                }
                self.enter_dead_block();
            }

            AstStmt::Defer { .. } => {
                unreachable!(
                    "a `defer` statement is armed by `lower_scoped_block`, not lowered here"
                )
            }

            AstStmt::Assign { target, value } => {
                let target_expr = &self.body.exprs[target];
                if let AstExpr::OptionalChain { expr: inner } = target_expr {
                    let inner = *inner;
                    self.lower_assign_optional_chain(inner, value)?;
                } else if self.try_lower_virtual_field_assign(target, value)? {
                } else {
                    let place = self.lower_lvalue(target)?;
                    self.lower_expr(value, place)?;
                }
            }

            AstStmt::AssignOp { target, op, value } => {
                let target_expr = &self.body.exprs[target];
                if let AstExpr::OptionalChain { expr: inner } = target_expr {
                    let inner = *inner;
                    self.lower_assign_op_optional_chain(inner, op, value)?;
                } else if self.try_lower_virtual_field_assign_op(target, op, value)? {
                } else {
                    let place = self.lower_lvalue(target)?;
                    self.emit_assign_op(place, target, op, value)?;
                }
            }

            AstStmt::Missing => {
                let panic_fn = self.lang_function(baml_base::LangPackage::Baml, &["sys"], "panic");
                let panic_id = self.interner.intern_func(panic_fn);
                let callee = Operand::Constant(Constant::Function(panic_id));
                let msg = Operand::Constant(Constant::String("missing statement".to_string()));
                let temp = self.temp(RuntimeTy::Never);
                let unreachable_block = self.builder.create_block();
                self.builder
                    .call(callee, vec![msg], Place::local(temp), unreachable_block);
                self.builder.set_current_block(unreachable_block);
                self.never_entered();
            }

            AstStmt::HeaderComment { .. } => {}
        }

        self.builder.current_source_span = prev_span;
        Ok(())
    }

    fn convert_assign_op(op: AstAssignOp) -> BinOp {
        match op {
            AstAssignOp::Add => BinOp::Add,
            AstAssignOp::Sub => BinOp::Sub,
            AstAssignOp::Mul => BinOp::Mul,
            AstAssignOp::Div => BinOp::Div,
            AstAssignOp::Mod => BinOp::Mod,
            AstAssignOp::BitAnd => BinOp::BitAnd,
            AstAssignOp::BitOr => BinOp::BitOr,
            AstAssignOp::BitXor => BinOp::BitXor,
            AstAssignOp::Shl => BinOp::Shl,
            AstAssignOp::Shr => BinOp::Shr,
        }
    }

    fn lvalue_present_base(
        &mut self,
        expr_id: AstExprId,
        base_id: AstExprId,
        outside_chain: &str,
    ) -> Lowered<(Place, RuntimeTy)> {
        let base_op = self.lower_to_operand(base_id)?;
        let base_ty = self.expr_ty(base_id)?;
        let base_local = self.operand_to_local(base_op, base_ty);
        let present_ty = self.present_ty(expr_id)?;
        let bb_continue = self.builder.create_block();
        let bb_null = *self
            .chain_null_exits
            .last()
            .ok_or_else(|| self.internal_error(outside_chain, expr_id))?;
        self.emit_null_test(base_local, bb_null, bb_continue);
        self.builder.set_current_block(bb_continue);
        let base_place = self.value_at(Place::local(base_local), present_ty.clone());
        Ok((base_place, present_ty))
    }

    fn lower_lvalue(&mut self, expr_id: AstExprId) -> Lowered<Place> {
        let expr = self.body.exprs[expr_id].clone();
        match &expr {
            AstExpr::Path(segments) if segments.len() == 1 => {
                self.place_for_path(expr_id, &segments[0]).ok_or_else(|| {
                    self.internal_error(
                        &format!(
                            "MIR failed to resolve assignment \
                             target `{}` (TIR should have rejected this program)",
                            segments[0]
                        ),
                        expr_id,
                    )
                })
            }
            AstExpr::Path(segments) if segments.len() >= 2 => {
                let Some((mut current_place, mut current_ty)) =
                    self.path_chain_root(expr_id, segments)?
                else {
                    return Err(self.internal_error(
                        &format!(
                            "MIR failed to resolve the root `{}` of an assignment target \
                                 (TIR should have rejected this program)",
                            segments[0]
                        ),
                        expr_id,
                    ));
                };

                for (offset, seg) in segments[1..].iter().enumerate() {
                    let seg_idx = offset + 1;
                    let is_last = seg_idx + 1 == segments.len();
                    if let Some((tn, class_type_args)) =
                        self.class_receiver_for_path_prefix(expr_id, seg_idx - 1, &current_ty)
                    {
                        let class = self.class_ref_of(&tn)?;
                        if let Some(slot) = self.class_field_slot(class, seg, &class_type_args) {
                            if is_last {
                                let receiver = self.copied_out(current_place, current_ty);
                                current_place = Place::Field {
                                    base: Box::new(Place::local(receiver)),
                                    field: slot.index,
                                };
                                current_ty = slot.ty;
                            } else {
                                let read_ty = self.path_segment_ty(expr_id, seg_idx);
                                (current_place, current_ty) =
                                    self.project_field_slot(current_place, &slot, read_ty);
                            }
                            continue;
                        }
                        return Err(self.internal_error(
                            &format!(
                                "MIR failed to resolve assignment target .{seg} against class \
                                 definition '{}': the class declares no such field",
                                tn.name()
                            ),
                            expr_id,
                        ));
                    }
                    if !is_last
                        && let Some((iface_tn, iface_type_args, iface_assoc)) =
                            self.interface_receiver_for_path_prefix(expr_id, seg_idx - 1, seg)
                    {
                        let target_ty =
                            self.path_segment_ty(expr_id, seg_idx).ok_or_else(|| {
                                self.internal_error(
                                    "the checker recorded no type for a path segment",
                                    expr_id,
                                )
                            })?;
                        let target_place = Place::local(self.checked_temp(target_ty.clone()));
                        let base_local = self.operand_to_local(
                            Operand::Copy(current_place.clone()),
                            current_ty.clone(),
                        );
                        if self.try_lower_interface_field_access(
                            base_local,
                            &iface_tn,
                            &iface_type_args,
                            &iface_assoc,
                            seg,
                            &target_place,
                        ) {
                            current_place = target_place;
                            current_ty = target_ty;
                            continue;
                        }
                    }
                    return Err(self.internal_error(
                        &format!(
                            "MIR failed to resolve assignment target .{seg} on \
                             `{current_ty:?}`: TIR recorded no resolution for it"
                        ),
                        expr_id,
                    ));
                }
                Ok(current_place)
            }
            AstExpr::MemberAccess { base, member } => {
                let base_id = *base;
                let member_name = member.clone();
                let base_ty = self.expr_ty(base_id)?;
                let base_op = self.lower_to_operand(base_id)?;
                let base_place = Place::local(self.operand_to_local(base_op, base_ty.clone()));
                if let RuntimeTy::Class(ref tn, _) = base_ty {
                    if let Some(idx) =
                        layout::class_field_index(self.db, self.class_ref_of(tn)?, &member_name)
                    {
                        return Ok(Place::Field {
                            base: Box::new(base_place),
                            field: usize::try_from(idx).expect("u32 fits usize"),
                        });
                    }
                    return Err(self.internal_error(
                        &format!(
                            "MIR failed to resolve member access .{member_name} against class \
                             definition '{}': the class declares no such field",
                            tn.name()
                        ),
                        base_id,
                    ));
                }
                Err(self.internal_error(
                    &format!(
                        "MIR failed to resolve member assignment target .{member_name} on \
                         `{base_ty:?}`: TIR recorded no resolution for it"
                    ),
                    base_id,
                ))
            }
            AstExpr::Index { base, index } => {
                let base_id = *base;
                let index_id = *index;
                let base_ty = self.expr_ty(base_id)?;
                let base_op = self.lower_to_operand(base_id)?;
                let base_place = Place::local(self.operand_to_local(base_op, base_ty.clone()));
                let index_op = self.lower_index_operand(index_id)?;
                let index_ty = self.expr_ty(index_id)?;
                let index_local = self.operand_to_local(index_op, index_ty);
                Ok(Place::Index {
                    base: Box::new(base_place),
                    index: index_local,
                    kind: self.index_kind_of(&base_ty),
                })
            }
            AstExpr::OptionalMemberAccess { base, member } => {
                let base_id = *base;
                let member_name = member.clone();

                let (base_place, present_ty) = self.lvalue_present_base(
                    expr_id,
                    base_id,
                    "an optional member access in assignment position outside an optional \
                     chain",
                )?;
                if let RuntimeTy::Class(tn, _) = &present_ty {
                    if let Some(idx) =
                        layout::class_field_index(self.db, self.class_ref_of(tn)?, &member_name)
                    {
                        return Ok(Place::Field {
                            base: Box::new(base_place),
                            field: usize::try_from(idx).expect("u32 fits usize"),
                        });
                    }
                    return Err(self.internal_error(
                        &format!(
                            "MIR failed to resolve optional member access .{member_name} against \
                             class definition '{}': the class declares no such field",
                            tn.name()
                        ),
                        base_id,
                    ));
                }
                let key_local = self.temp(RuntimeTy::String);
                self.assign_constant(
                    Place::local(key_local),
                    Constant::String(member_name.to_string()),
                );
                Ok(Place::Index {
                    base: Box::new(base_place),
                    index: key_local,
                    kind: IndexKind::Map,
                })
            }
            AstExpr::OptionalIndex { base, index } => {
                let base_id = *base;
                let index_id = *index;

                let (present, present_ty) = self.lvalue_present_base(
                    expr_id,
                    base_id,
                    "an optional index in assignment position outside an optional chain",
                )?;
                let index_op = self.lower_index_operand(index_id)?;
                let index_ty = self.expr_ty(index_id)?;
                let index_local = self.operand_to_local(index_op, index_ty);
                Ok(Place::Index {
                    base: Box::new(present),
                    index: index_local,
                    kind: self.index_kind_of(&present_ty),
                })
            }
            _ => {
                let ty = self.expr_ty(expr_id)?;
                let temp = self.checked_temp(ty);
                self.lower_expr(expr_id, Place::Local(temp))?;
                Ok(Place::Local(temp))
            }
        }
    }
}

impl LoweringContext<'_, '_> {
    fn lower_match(
        &mut self,
        expr_id: AstExprId,
        scrutinee: AstExprId,
        arm_ids: &[baml_compiler2_ast::MatchArmId],
        dest: Place,
    ) -> Lowered<()> {
        let is_exhaustive = self.tir_is_exhaustive_match(expr_id);

        let mut scrutinee_local = self.scrutinee_local(scrutinee)?;
        if arm_ids
            .iter()
            .any(|arm| self.body.match_arms[*arm].guard.is_some())
        {
            let value = self.checked_temp(self.local_decl_ty(scrutinee_local));
            self.assign_operand(
                Place::local(value),
                Operand::Copy(Place::local(scrutinee_local)),
            );
            scrutinee_local = value;
        }

        let bb_join = self.builder.create_block();

        let arms: Vec<baml_compiler2_ast::MatchArm> = arm_ids
            .iter()
            .map(|&id| self.body.match_arms[id].clone())
            .collect();

        let switch_arms: Vec<(AstPatId, AstExprId, Option<AstExprId>)> = arms
            .iter()
            .map(|arm| (arm.pattern, arm.body, arm.guard))
            .collect();

        let scrutinee_ty = self.expr_ty(scrutinee)?;
        let saved_scrutinee = self
            .match_scrutinee
            .replace(MatchScrutinee::new(scrutinee_local, scrutinee_ty));

        let switched = self.try_lower_as_switch(
            scrutinee_local,
            &switch_arms,
            dest.clone(),
            bb_join,
            SwitchOtherwise::Match { is_exhaustive },
        )?;
        if !switched {
            let mut backstop_last_arm = false;
            if let Some((_, covered)) = arms.split_last() {
                for arm in covered {
                    if self.pattern_test_can_reject_covered_values(arm.pattern)?
                        || self.tests_a_part(arm.pattern)
                    {
                        backstop_last_arm = true;
                        break;
                    }
                }
            }
            self.lower_match_chain(
                scrutinee_local,
                &arms,
                dest,
                bb_join,
                is_exhaustive,
                backstop_last_arm,
            )?;
        }

        self.match_scrutinee = saved_scrutinee;
        self.builder.set_current_block(bb_join);
        Ok(())
    }

    fn try_lower_as_switch(
        &mut self,
        scrutinee: Local,
        arms: &[(AstPatId, AstExprId, Option<AstExprId>)],
        dest: Place,
        join: BlockId,
        otherwise: SwitchOtherwise,
    ) -> Lowered<bool> {
        use std::collections::HashSet;

        if arms.is_empty() {
            return Ok(false);
        }

        let is_exhaustive = matches!(
            &otherwise,
            SwitchOtherwise::Match {
                is_exhaustive: true
            }
        );

        let scrutinee_static_ty: Option<RuntimeTy> = self
            .match_scrutinee
            .as_ref()
            .and_then(|match_scrutinee| match_scrutinee.ty_held_by(scrutinee))
            .cloned();

        let mut switch_kind: Option<SwitchKind> = None;
        let mut int_arms: Vec<(SwitchKey, usize)> = Vec::new();
        let mut otherwise_idx: Option<usize> = None;
        let mut seen_values: HashSet<SwitchKey> = HashSet::new();

        for (i, &(pattern, _body, guard)) in arms.iter().enumerate() {
            if guard.is_some() {
                return Ok(false);
            }
            if self.pattern_narrow_type(pattern).is_some() {
                return Ok(false);
            }

            let pat = self.body.patterns[pattern].clone();
            let classify_atom = |this: &mut Self,
                                 atom_id: AstPatId,
                                 atom: &AstPattern,
                                 switch_kind: &mut Option<SwitchKind>,
                                 int_arms: &mut Vec<(SwitchKey, usize)>,
                                 seen_values: &mut HashSet<SwitchKey>|
             -> Lowered<bool> {
                match atom {
                    AstPattern::Type(AstTypeExpr {
                        kind:
                            AstTypeExprKind::Literal {
                                value: AstLiteral::Int(val),
                                ..
                            },
                        ..
                    }) => {
                        match switch_kind.as_ref() {
                            None => *switch_kind = Some(SwitchKind::Integer),
                            Some(SwitchKind::Integer) => {}
                            Some(_) => return Ok(false),
                        }
                        let key = SwitchKey::Int(*val);
                        if seen_values.insert(key) {
                            int_arms.push((key, i));
                        }
                        Ok(true)
                    }
                    AstPattern::Type(AstTypeExpr {
                        kind: AstTypeExprKind::Path { .. },
                        ..
                    }) if matches!(this.tir_pat_type(atom_id)?, Tir2Ty::EnumVariant(_, _)) => {
                        let Tir2Ty::EnumVariant(qtn, variant) = this.tir_pat_type(atom_id)? else {
                            unreachable!("guarded by matches! above");
                        };
                        let enum_name = qtn.clone();
                        let variant = variant.clone();
                        match switch_kind.as_ref() {
                            None => {
                                *switch_kind = Some(SwitchKind::EnumDiscriminant(enum_name));
                            }
                            Some(SwitchKind::EnumDiscriminant(n)) if *n == enum_name => {}
                            _ => return Ok(false),
                        }
                        let idx = layout::enum_ref_of(this.db, qtn).and_then(|enum_ref| {
                            layout::enum_variant_index(this.db, enum_ref, &variant)
                        });
                        let Some(idx) = idx else { return Ok(false) };
                        let key = SwitchKey::Int(i64::from(idx));
                        if seen_values.insert(key) {
                            int_arms.push((key, i));
                        }
                        Ok(true)
                    }
                    AstPattern::Type(_) | AstPattern::Bind { .. } => {
                        match switch_kind.as_ref() {
                            None => *switch_kind = Some(SwitchKind::TypeTag),
                            Some(SwitchKind::TypeTag) => {}
                            Some(_) => return Ok(false),
                        }
                        match this
                            .classify_pattern_type_tag(atom_id, scrutinee_static_ty.as_ref())?
                        {
                            Some(keys) => {
                                for key in keys {
                                    if seen_values.insert(key) {
                                        int_arms.push((key, i));
                                    }
                                }
                            }
                            None => return Ok(false),
                        }
                        Ok(true)
                    }
                    _ => Ok(false),
                }
            };

            match &pat {
                AstPattern::Or(sub_pats) => {
                    for sub_pat_id in sub_pats {
                        let sub_pat = self.body.patterns[*sub_pat_id].clone();
                        if !classify_atom(
                            self,
                            *sub_pat_id,
                            &sub_pat,
                            &mut switch_kind,
                            &mut int_arms,
                            &mut seen_values,
                        )? {
                            return Ok(false);
                        }
                    }
                }
                AstPattern::Wildcard | AstPattern::Bind { .. } => {
                    if i != arms.len() - 1 {
                        return Ok(false);
                    }
                    otherwise_idx = Some(i);
                }
                _ => {
                    if !classify_atom(
                        self,
                        pattern,
                        &pat,
                        &mut switch_kind,
                        &mut int_arms,
                        &mut seen_values,
                    )? {
                        return Ok(false);
                    }
                }
            }
        }

        if int_arms.is_empty() {
            return Ok(false);
        }

        if let Some(SwitchKind::EnumDiscriminant(enum_name)) = &switch_kind
            && !runtime_ty_is_enum_only(&self.local_decl_ty(scrutinee), enum_name)
        {
            return Ok(false);
        }

        if matches!(switch_kind, Some(SwitchKind::TypeTag)) && int_arms.len() < 4 {
            return Ok(false);
        }

        let is_match = matches!(&otherwise, SwitchOtherwise::Match { .. });
        let is_switch_exhaustive = otherwise_idx.is_none()
            && (is_exhaustive || (is_match && matches!(switch_kind, Some(SwitchKind::TypeTag))));

        let bb_entry = self.builder.current_block();

        let read: Option<fn(Place) -> Rvalue> = match &switch_kind {
            Some(SwitchKind::EnumDiscriminant(_)) => Some(Rvalue::Discriminant),
            Some(SwitchKind::TypeTag) => Some(Rvalue::TypeTag),
            _ => None,
        };
        let switch_operand = match read {
            Some(read) => {
                let key = self.temp(RuntimeTy::Int);
                self.builder
                    .assign(Place::local(key), read(Place::local(scrutinee)));
                Operand::copy_local(key)
            }
            None => Operand::Copy(Place::Local(scrutinee)),
        };
        let lower_arm = |this: &mut Self, arm_idx: usize, dest: Place| {
            let (pattern, body, _) = arms[arm_idx];
            this.lower_taken_arm(otherwise, scrutinee, pattern, body, dest, join)
        };

        let bb_otherwise = self.builder.create_block();
        let mut switch_arms: Vec<(SwitchKey, BlockId)> = Vec::new();
        let mut arm_blocks: std::collections::HashMap<usize, BlockId> =
            std::collections::HashMap::new();

        for &(val, arm_idx) in &int_arms {
            if let Some(&existing_bb) = arm_blocks.get(&arm_idx) {
                switch_arms.push((val, existing_bb));
            } else {
                let bb_body = self.builder.create_block();
                switch_arms.push((val, bb_body));
                arm_blocks.insert(arm_idx, bb_body);

                self.builder.set_current_block(bb_body);
                lower_arm(self, arm_idx, dest.clone())?;
            }
        }

        let arm_names: Vec<(SwitchKey, String)> = match &switch_kind {
            Some(SwitchKind::EnumDiscriminant(enum_name)) => {
                let variants = layout::enum_ref_of(self.db, enum_name)
                    .map(|enum_ref| layout::enum_variants(self.db, enum_ref))
                    .unwrap_or_default();
                int_arms
                    .iter()
                    .filter_map(|(key, _)| {
                        let SwitchKey::Int(val) = key else {
                            return None;
                        };
                        let index = usize::try_from(*val).ok()?;
                        let vname = variants.get(index)?;
                        Some((*key, format!("{}.{vname}", enum_name.name())))
                    })
                    .collect()
            }
            _ => int_arms
                .iter()
                .map(|(key, _)| {
                    let name = match key {
                        SwitchKey::Int(tag) if matches!(switch_kind, Some(SwitchKind::TypeTag)) => {
                            format_type_tag_name(*tag)
                        }
                        SwitchKey::Int(val) => val.to_string(),
                        SwitchKey::Class(class) => {
                            self.interner.resolve_type_def(*class).map_or_else(
                                || format!("type#{}", class.raw()),
                                |d| d.name().to_string(),
                            )
                        }
                    };
                    (*key, name)
                })
                .collect(),
        };

        self.builder.set_current_block(bb_otherwise);
        if let Some(idx) = otherwise_idx {
            if let SwitchOtherwise::Catch {
                error_local,
                context_local,
                wildcard_skips_panics: true,
                ..
            } = otherwise
            {
                let bb_panic = self.builder.create_block();
                self.emit_catch_wildcard_entry(error_local, true, bb_panic);
                let bb_wildcard_body = self.builder.current_block();
                self.builder.set_current_block(bb_panic);
                self.builder
                    .rethrow(Operand::Copy(Place::Local(error_local)), context_local);
                self.builder.set_current_block(bb_wildcard_body);
            }
            lower_arm(self, idx, dest)?;
        } else {
            match &otherwise {
                SwitchOtherwise::Match { .. } if is_switch_exhaustive => {
                    self.builder.unreachable();
                }
                SwitchOtherwise::Match { .. } => self.builder.goto(join),
                SwitchOtherwise::Catch {
                    error_local,
                    context_local,
                    ..
                } => {
                    self.builder
                        .rethrow(Operand::Copy(Place::Local(*error_local)), *context_local);
                }
            }
        }

        self.builder.set_current_block(bb_entry);
        if matches!(switch_kind, Some(SwitchKind::Integer))
            && !runtime_ty_is_int_only(&self.local_decl_ty(scrutinee))
        {
            let bb_switch = self.builder.create_block();
            self.emit_is_type_tag_branch(
                scrutinee,
                baml_type::typetag::INT,
                bb_switch,
                bb_otherwise,
            );
            self.builder.set_current_block(bb_switch);
        }
        self.builder.switch(
            switch_operand,
            switch_arms,
            bb_otherwise,
            is_switch_exhaustive,
            arm_names,
        );

        Ok(true)
    }

    fn lower_arm_body(
        &mut self,
        scrutinee: Local,
        pattern: AstPatId,
        arm: &baml_compiler2_ast::MatchArm,
        bb_next: BlockId,
        dest: &Place,
        join: BlockId,
    ) -> Lowered<()> {
        self.bind_pattern_inner(
            scrutinee,
            pattern,
            arm.pattern,
            DefinitionSite::PatternBinding(arm.pattern),
        )?;
        if let Some(guard) = arm.guard {
            let bb_guarded = self.builder.create_block();
            self.lower_condition(guard, bb_guarded, bb_next)?;
            self.builder.set_current_block(bb_guarded);
        }
        self.lower_expr(arm.body, dest.clone())?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(join);
        }
        Ok(())
    }

    fn lower_match_chain(
        &mut self,
        scrutinee: Local,
        arms: &[baml_compiler2_ast::MatchArm],
        dest: Place,
        join: BlockId,
        exhaustive: bool,
        backstop_last_arm: bool,
    ) -> Lowered<()> {
        if arms.is_empty() {
            if exhaustive {
                self.throw_no_arm_matched();
            } else {
                self.builder.goto(join);
            }
            return Ok(());
        }

        let arm = &arms[0];
        let rest = &arms[1..];

        if exhaustive
            && rest.is_empty()
            && arm.guard.is_none()
            && !matches!(self.body.patterns[arm.pattern], AstPattern::Or(_))
        {
            let last_is_refutable = !matches!(
                self.body.patterns[arm.pattern],
                AstPattern::Wildcard | AstPattern::Bind { subpat: None, .. }
            );
            if (backstop_last_arm || self.tests_a_part(arm.pattern)) && last_is_refutable {
                let bb_body = self.builder.create_block();
                let bb_unmatched = self.builder.create_block();
                self.lower_pattern_test(scrutinee, arm.pattern, bb_body, bb_unmatched)?;
                self.builder.set_current_block(bb_unmatched);
                self.throw_no_arm_matched();
                self.builder.set_current_block(bb_body);
            }
            self.bind_pattern(
                scrutinee,
                arm.pattern,
                DefinitionSite::PatternBinding(arm.pattern),
            )?;
            self.lower_expr(arm.body, dest)?;
            if !self.builder.is_current_terminated() {
                self.builder.goto(join);
            }
            return Ok(());
        }

        if let AstPattern::Or(parts) = self.body.patterns[arm.pattern].clone() {
            let bb_next = self.builder.create_block();
            for (idx, part) in parts.iter().copied().enumerate() {
                let bb_body = self.builder.create_block();
                let bb_alt_next = if idx + 1 == parts.len() {
                    bb_next
                } else {
                    self.builder.create_block()
                };

                self.lower_pattern_test(scrutinee, part, bb_body, bb_alt_next)?;

                self.builder.set_current_block(bb_body);
                self.lower_arm_body(scrutinee, part, arm, bb_next, &dest, join)?;

                if idx + 1 < parts.len() {
                    self.builder.set_current_block(bb_alt_next);
                }
            }

            self.builder.set_current_block(bb_next);
            self.lower_match_chain(scrutinee, rest, dest, join, exhaustive, backstop_last_arm)?;
            return Ok(());
        }

        let bb_body = self.builder.create_block();
        let bb_next = self.builder.create_block();

        self.lower_pattern_test(scrutinee, arm.pattern, bb_body, bb_next)?;

        self.builder.set_current_block(bb_body);
        self.lower_arm_body(scrutinee, arm.pattern, arm, bb_next, &dest, join)?;

        self.builder.set_current_block(bb_next);
        self.lower_match_chain(scrutinee, rest, dest, join, exhaustive, backstop_last_arm)?;
        Ok(())
    }

    fn throw_no_arm_matched(&mut self) {
        let class = self.lang_class(baml_base::LangPackage::Baml, &["panics"], "Unreachable");
        let ty = RuntimeTy::Class(layout::class_head(self.db, class), Box::new([]));
        let panic = Place::local(self.temp(ty));
        let kind = self.class_aggregate(class, Vec::new());
        let message = "no arm of the match took its value".to_string();
        self.builder.assign(
            panic.clone(),
            Rvalue::Aggregate {
                kind,
                fields: vec![Operand::Constant(Constant::String(message))],
            },
        );
        self.builder.throw(Operand::Copy(panic));
    }

    fn tests_a_part(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Bind { subpat, .. } => subpat.is_some_and(|sub| self.tests_a_part(sub)),
            AstPattern::Or(parts) => parts.iter().any(|part| self.tests_a_part(*part)),
            AstPattern::Tuple(parts) => parts
                .iter()
                .any(|part| !self.is_irrefutable_catch_all(*part)),
            AstPattern::Class { fields, .. } => fields
                .iter()
                .any(|field| !self.is_irrefutable_catch_all(field.pat)),
            AstPattern::Array { .. } => true,
            AstPattern::Type(_) | AstPattern::Wildcard => false,
        }
    }

    fn pattern_test_can_reject_covered_values(&self, pat_id: AstPatId) -> Lowered<bool> {
        match &self.body.patterns[pat_id] {
            AstPattern::Or(parts) | AstPattern::Tuple(parts) => {
                for part in parts {
                    if self.pattern_test_can_reject_covered_values(*part)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            AstPattern::Bind {
                subpat: Some(sp), ..
            } => self.pattern_test_can_reject_covered_values(*sp),
            AstPattern::Wildcard | AstPattern::Bind { subpat: None, .. } => Ok(false),
            AstPattern::Type(_) | AstPattern::Class { .. } | AstPattern::Array { .. } => Ok(
                baml_type_runtime::contains_typevar(self.tir_pat_type(pat_id)?),
            ),
        }
    }

    fn emit_is_type_branch(
        &mut self,
        scrutinee: Local,
        ty: RuntimeTy,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        if let RuntimeTy::Interface(tn, args, assoc) = &ty
            && args.is_empty()
            && assoc.is_empty()
            && tn.is_panic_interface(self.lang())
        {
            self.emit_is_type_tag_branch(scrutinee, baml_type::typetag::PANIC, success, failure);
            return Ok(());
        }
        if self.declared_proves(scrutinee, &ty) {
            self.builder.goto(success);
            return Ok(());
        }
        let declared = self.local_decl_ty(scrutinee);
        let ty = match &ty {
            RuntimeTy::Interface(..) => {
                contract::meet(self.hir_facts(), &declared, &ty).unwrap_or(ty)
            }
            _ => ty,
        };
        if let RuntimeTy::Union(members) = ty {
            let mut remaining = members.into_iter().peekable();
            while let Some(member) = remaining.next() {
                if remaining.peek().is_none() {
                    self.emit_is_type_branch(scrutinee, member, success, failure)?;
                } else {
                    let next_check = self.builder.create_block();
                    self.emit_is_type_branch(scrutinee, member, success, next_check)?;
                    self.builder.set_current_block(next_check);
                }
            }
            Ok(())
        } else {
            if self
                .match_scrutinee
                .as_ref()
                .and_then(|match_scrutinee| match_scrutinee.ty_held_by(scrutinee))
                .is_some_and(|scrutinee_ty| parametric_arm_tag_sufficient(&ty, scrutinee_ty))
            {
                let tag = match &ty {
                    RuntimeTy::List(..) => baml_type::typetag::LIST,
                    RuntimeTy::Map { .. } => baml_type::typetag::MAP,
                    RuntimeTy::Future(..) => baml_type::typetag::FUTURE,
                    other => {
                        unreachable!("tag-sufficient non-parametric arm: {}", self.spelled(other))
                    }
                };
                self.emit_is_type_tag_branch(scrutinee, tag, success, failure);
                return Ok(());
            }
            let guard = ty_to_pattern_template_from_resolved_ty(&ty);
            self.emit_pattern_template_test(scrutinee, guard, success, failure)
        }
    }

    fn emit_is_type_tag_branch(
        &mut self,
        scrutinee: Local,
        tag: i64,
        success: BlockId,
        failure: BlockId,
    ) {
        let test = Rvalue::IsTypeTag {
            operand: Operand::Copy(Place::Local(scrutinee)),
            tag,
        };
        let test_local = self.temp(RuntimeTy::Bool);
        self.builder.assign(Place::local(test_local), test);
        self.builder
            .branch(Operand::Copy(Place::Local(test_local)), success, failure);
    }

    fn emit_tuple_shape_branch(
        &mut self,
        scrutinee: Local,
        arity: usize,
        success: BlockId,
        failure: BlockId,
    ) {
        let is_tuple = self.builder.create_block();
        self.emit_is_type_tag_branch(scrutinee, baml_type::typetag::TUPLE, is_tuple, failure);
        self.builder.set_current_block(is_tuple);
        self.lower_array_pattern_length_test(scrutinee, false, arity, success, failure);
    }

    fn emit_pattern_template_test(
        &mut self,
        scrutinee: Local,
        template: Option<TyTemplate>,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        match template {
            Some(ty_template) => {
                self.emit_is_type_template_branch(scrutinee, ty_template, success, failure)
            }
            None => {
                self.builder.goto(failure);
                Ok(())
            }
        }
    }

    fn emit_is_type_template_branch(
        &mut self,
        scrutinee: Local,
        ty_template: TyTemplate,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        let test = self.type_test(ty_template)?;
        if self.atomic_pattern_test {
            self.builder.narrow_bind(
                Operand::Copy(Place::Local(scrutinee)),
                test,
                scrutinee,
                success,
                failure,
            );
        } else {
            let test = Rvalue::IsType {
                operand: Operand::Copy(Place::Local(scrutinee)),
                test,
            };
            let test_local = self.temp(RuntimeTy::Bool);
            self.builder.assign(Place::local(test_local), test);
            self.builder
                .branch(Operand::Copy(Place::Local(test_local)), success, failure);
        }
        Ok(())
    }

    fn type_tag_for_ty(&mut self, ty: &RuntimeTy) -> Option<SwitchKey> {
        let kind = |tag: i64| Some(SwitchKey::Int(tag));
        match ty {
            RuntimeTy::Int => kind(baml_type::typetag::INT),
            RuntimeTy::Bigint => kind(baml_type::typetag::BIGINT),
            RuntimeTy::String => kind(baml_type::typetag::STRING),
            RuntimeTy::Bool => kind(baml_type::typetag::BOOL),
            RuntimeTy::Null => kind(baml_type::typetag::NULL),
            RuntimeTy::Float => kind(baml_type::typetag::FLOAT),
            RuntimeTy::Uint8Array => kind(baml_type::typetag::UINT8ARRAY),
            RuntimeTy::Enum(..) | RuntimeTy::EnumVariant(..) => kind(baml_type::typetag::ENUM),
            RuntimeTy::List(..) => kind(baml_type::typetag::LIST),
            RuntimeTy::Map { .. } => kind(baml_type::typetag::MAP),
            RuntimeTy::Function { .. } => kind(baml_type::typetag::FUNCTION),
            RuntimeTy::Future(..) => kind(baml_type::typetag::FUTURE),
            RuntimeTy::Type => kind(baml_type::typetag::TYPE),
            RuntimeTy::Class(tn, _) => layout::class_ref_of(self.db, tn)
                .map(|class| SwitchKey::Class(self.interner.intern_class(class))),
            RuntimeTy::Tuple(..) => None,
            _ => None,
        }
    }

    fn pattern_contains_structural(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Class { .. } | AstPattern::Array { .. } | AstPattern::Tuple(_) => true,
            AstPattern::Or(parts) => parts.iter().any(|p| self.pattern_contains_structural(*p)),
            AstPattern::Bind {
                subpat: Some(sub), ..
            } => self.pattern_contains_structural(*sub),
            AstPattern::Wildcard | AstPattern::Bind { .. } | AstPattern::Type(_) => false,
        }
    }

    fn class_pattern_fields(&self, pat_id: AstPatId) -> Vec<baml_compiler2_ast::FieldPat> {
        match &self.body.patterns[pat_id] {
            AstPattern::Class { fields, .. } => fields.clone(),
            _ => Vec::new(),
        }
    }

    fn class_pattern_type_name(&self, pat_id: AstPatId) -> Lowered<Option<DeclName>> {
        Ok(match self.pat_ty(pat_id)? {
            RuntimeTy::Class(tn, _) => Some(tn),
            _ => None,
        })
    }

    fn class_pattern_field_ty(&self, pat_id: AstPatId, field: &Name) -> Lowered<Option<RuntimeTy>> {
        let Tir2Ty::Class(qtn, type_args) = self.tir_pat_type(pat_id)? else {
            return Ok(None);
        };
        Ok(layout::class_ref_of(self.db, qtn).and_then(|class| {
            let declared = layout::class_field_ty(self.db, class, field)?;
            let bindings = baml_type_runtime::bind_type_vars(
                &layout::class_generic_params(self.db, class),
                type_args,
            );
            Some(
                self.runtime()
                    .convert(&baml_type_runtime::substitute_ty(&declared, &bindings)),
            )
        }))
    }

    fn project_class_pattern_field(
        &mut self,
        scrutinee: Local,
        class_pat_id: AstPatId,
        field_pat_id: AstPatId,
        field: &Name,
    ) -> Lowered<Local> {
        if matches!(self.tir_pat_type(class_pat_id)?, Tir2Ty::Interface(..)) {
            return self.project_interface_pattern_field(
                scrutinee,
                class_pat_id,
                field_pat_id,
                field,
            );
        }
        let class_tn = self.class_pattern_type_name(class_pat_id)?.ok_or_else(|| {
            self.internal_error_here("a class pattern's type is neither a class nor an interface")
        })?;
        let class = self.class_ref_of(&class_tn)?;
        let field_idx = layout::class_field_index(self.db, class, field).ok_or_else(|| {
            self.internal_error_here(&format!(
                "TIR admitted the pattern field `{field}`, which the class `{}` does not declare",
                class_tn.name()
            ))
        })?;
        let field_idx = usize::try_from(field_idx).expect("u32 fits usize");
        let field_ty = match self.class_pattern_field_ty(class_pat_id, field)? {
            Some(field_ty) => field_ty,
            None => self.pat_ty(field_pat_id)?,
        };
        let matched_ty =
            Some(self.pat_ty(class_pat_id)?).filter(|ty| *ty != self.local_decl_ty(scrutinee));
        let object = match matched_ty {
            Some(ty) => self.value_at(Place::Local(scrutinee), ty),
            None => Place::Local(scrutinee),
        };
        let field_local = self.checked_temp(field_ty);
        self.assign_operand(
            Place::local(field_local),
            Operand::Copy(Place::Field {
                base: Box::new(object),
                field: field_idx,
            }),
        );
        Ok(field_local)
    }

    fn interface_field_runtime_ty(
        &self,
        view: &InterfaceTypeView,
        field: &Name,
    ) -> Option<RuntimeTy> {
        let InterfaceMember::Field {
            declaring: (name, args, _),
            index,
        } = self.resolve_interface_member(view, field)
        else {
            return None;
        };
        let interface = self.interface_ref_of_type_name(&name)?;
        let declared =
            layout::interface_field_ty(self.db, interface, usize::try_from(index).ok()?)?;
        let frame = layout::interface_assoc_decls(self.db, interface);
        let by_implementor = baml_type::contains_ty_where(&declared, &|ty| match ty {
            Tir2Ty::TypeVar(param) => *param == frame.self_param,
            Tir2Ty::AssociatedTypeProjection { .. } => true,
            _ => false,
        });
        if by_implementor || args.len() != frame.params.len() {
            return None;
        }
        let bindings = baml_type_runtime::bind_type_vars(&frame.params, &args);
        Some(
            self.runtime()
                .convert(&baml_type_runtime::substitute_ty(&declared, &bindings)),
        )
    }

    fn project_interface_pattern_field(
        &mut self,
        scrutinee: Local,
        class_pat_id: AstPatId,
        field_pat_id: AstPatId,
        field: &Name,
    ) -> Lowered<Local> {
        let unresolved = |this: &Self| {
            this.internal_error_here(&format!(
                "TIR admitted the interface pattern field `{field}`, which no field view serves"
            ))
        };
        let tir_ty = self.tir_pat_type(class_pat_id)?.clone();
        let Some((iface_tn, iface_args, iface_assoc)) =
            self.interface_dispatch_target_for_member(&tir_ty, field)
        else {
            return Err(unresolved(self));
        };
        let view = (iface_tn.clone(), iface_args.clone(), iface_assoc.clone());
        let held = self.interface_field_runtime_ty(&view, field);
        let field_ty = self.pattern_element_ty(held, field_pat_id)?;
        let field_local = self.checked_temp(field_ty);
        if self.try_lower_interface_field_access(
            scrutinee,
            &iface_tn,
            &iface_args,
            &iface_assoc,
            field,
            &Place::local(field_local),
        ) {
            Ok(field_local)
        } else {
            Err(unresolved(self))
        }
    }

    fn const_int_local(&mut self, value: i64) -> Local {
        let local = self.temp(RuntimeTy::Int);
        self.assign_constant(Place::local(local), Constant::Int(value));
        local
    }

    fn const_usize_int_local(&mut self, value: usize) -> Local {
        self.const_int_local(i64::try_from(value).expect("array pattern length/index overflow"))
    }

    fn array_len_local(&mut self, scrutinee: Local) -> Local {
        let len_local = self.temp(RuntimeTy::Int);
        self.builder.assign(
            Place::local(len_local),
            Rvalue::Len(Place::local(scrutinee)),
        );
        len_local
    }

    fn lower_array_pattern_length_test(
        &mut self,
        scrutinee: Local,
        has_rest: bool,
        fixed_len: usize,
        success: BlockId,
        failure: BlockId,
    ) {
        let len_local = self.array_len_local(scrutinee);
        let expected = self.const_usize_int_local(fixed_len);
        let test_local = self.temp(RuntimeTy::Bool);
        self.builder.assign(
            Place::local(test_local),
            Rvalue::BinaryOp {
                op: if has_rest { BinOp::Ge } else { BinOp::Eq },
                kind: OperandKind::Int,
                left: Operand::Copy(Place::local(len_local)),
                right: Operand::Copy(Place::local(expected)),
            },
        );
        self.builder
            .branch(Operand::Copy(Place::local(test_local)), success, failure);
    }

    fn project_array_pattern_element_from_start(
        &mut self,
        scrutinee: Local,
        elem_pat: AstPatId,
        index: usize,
    ) -> Lowered<Local> {
        let index_local = self.const_usize_int_local(index);
        self.project_array_pattern_element(scrutinee, elem_pat, index_local)
    }

    fn project_array_pattern_element_from_end(
        &mut self,
        scrutinee: Local,
        elem_pat: AstPatId,
        index_from_end: usize,
    ) -> Lowered<Local> {
        let len_local = self.array_len_local(scrutinee);
        let offset = self.const_usize_int_local(index_from_end);
        let index_local = self.temp(RuntimeTy::Int);
        self.builder.assign(
            Place::local(index_local),
            Rvalue::BinaryOp {
                op: BinOp::Sub,
                kind: OperandKind::Int,
                left: Operand::Copy(Place::local(len_local)),
                right: Operand::Copy(Place::local(offset)),
            },
        );
        self.project_array_pattern_element(scrutinee, elem_pat, index_local)
    }

    fn parts_of_members<T>(
        &self,
        ty: &RuntimeTy,
        part: impl Fn(&RuntimeTy) -> Option<T>,
    ) -> Option<Vec<T>> {
        let unfolded = self.unfold_index_receiver(ty, &mut Vec::new());
        let members = match &unfolded {
            RuntimeTy::Union(members) => members.as_ref(),
            single => std::slice::from_ref(single),
        };
        let opaque = |member: &RuntimeTy| {
            matches!(
                member,
                RuntimeTy::Unknown
                    | RuntimeTy::Interface(..)
                    | RuntimeTy::TypeVar(_)
                    | RuntimeTy::AssociatedTypeProjection { .. }
                    | RuntimeTy::TypeAlias(_)
            )
        };
        (!members.iter().any(opaque)).then(|| members.iter().filter_map(part).collect())
    }

    fn union_of_parts(&self, mut types: Vec<RuntimeTy>) -> Option<RuntimeTy> {
        match types.len() {
            0 | 1 => types.pop(),
            _ => Some(crate::ir::union_of(self.hir_facts(), types)),
        }
    }

    fn list_element(&self, ty: &RuntimeTy) -> Option<RuntimeTy> {
        let elements = self.parts_of_members(ty, |member| match member {
            RuntimeTy::List(element) => Some((**element).clone()),
            _ => None,
        })?;
        self.union_of_parts(elements)
    }

    fn project_array_pattern_element(
        &mut self,
        scrutinee: Local,
        elem_pat: AstPatId,
        index_local: Local,
    ) -> Lowered<Local> {
        let held = self.list_element(&self.local_decl_ty(scrutinee));
        let elem_ty = self.pattern_element_ty(held, elem_pat)?;
        let elem_local = self.checked_temp(elem_ty);
        self.assign_operand(
            Place::local(elem_local),
            Operand::Copy(Place::Index {
                base: Box::new(Place::Local(scrutinee)),
                index: index_local,
                kind: IndexKind::Array,
            }),
        );
        Ok(elem_local)
    }

    fn project_array_pattern_rest(
        &mut self,
        scrutinee: Local,
        rest_pat: AstPatId,
        prefix_len: usize,
        suffix_len: usize,
    ) -> Lowered<Local> {
        let rest_ty = self.pat_ty(rest_pat)?;
        let rest_local = self.checked_temp(rest_ty);
        let start = self.const_usize_int_local(prefix_len);
        let end = if suffix_len == 0 {
            self.array_len_local(scrutinee)
        } else {
            let len_local = self.array_len_local(scrutinee);
            let suffix = self.const_usize_int_local(suffix_len);
            let end = self.temp(RuntimeTy::Int);
            self.builder.assign(
                Place::local(end),
                Rvalue::BinaryOp {
                    op: BinOp::Sub,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::local(len_local)),
                    right: Operand::Copy(Place::local(suffix)),
                },
            );
            end
        };
        if let RuntimeTy::List(_) = self
            .unfold_index_receiver(&self.local_decl_ty(scrutinee), &mut Vec::new())
            .strip_null()
        {
            let bounds = [start, end].map(|bound| Operand::Copy(Place::local(bound)));
            self.emit_array_call("slice", scrutinee, bounds.to_vec(), rest_local)?;
        } else {
            self.copy_elements(scrutinee, start, end, rest_local)?;
        }
        Ok(rest_local)
    }

    fn copy_elements(&mut self, from: Local, start: Local, end: Local, into: Local) -> Lowered<()> {
        let into_ty = self.local_decl_ty(into);
        let RuntimeTy::List(element_ty) = &into_ty else {
            return Err(self.internal_error_here("the rest of a list pattern is not a list"));
        };
        let element_ty = Tir2Ty::from(&**element_ty);
        let template = self.ty_to_template(&element_ty, &self.enclosing_generic_params());
        let template = self.intern_template(&template);
        self.builder
            .assign(Place::local(into), Rvalue::Array(template, Vec::new()));
        let [test, body, done] = [(); 3].map(|()| self.builder.create_block());
        self.builder.goto(test);

        self.builder.set_current_block(test);
        let more = self.temp(RuntimeTy::Bool);
        self.builder.assign(
            Place::local(more),
            Rvalue::BinaryOp {
                op: BinOp::Lt,
                kind: OperandKind::Int,
                left: Operand::Copy(Place::local(start)),
                right: Operand::Copy(Place::local(end)),
            },
        );
        self.builder
            .branch(Operand::Copy(Place::local(more)), body, done);

        self.builder.set_current_block(body);
        let held = self.list_element(&self.local_decl_ty(from));
        let element = self.checked_temp(held.unwrap_or(RuntimeTy::Unknown));
        self.assign_operand(
            Place::local(element),
            Operand::Copy(Place::Index {
                base: Box::new(Place::Local(from)),
                index: start,
                kind: IndexKind::Array,
            }),
        );
        let length = self.temp(RuntimeTy::Int);
        self.emit_array_call(
            "push",
            into,
            vec![Operand::Copy(Place::local(element))],
            length,
        )?;
        let one = self.const_int_local(1);
        self.builder.assign(
            Place::local(start),
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::Int,
                left: Operand::Copy(Place::local(start)),
                right: Operand::Copy(Place::local(one)),
            },
        );
        self.builder.goto(test);
        self.builder.set_current_block(done);
        Ok(())
    }

    fn emit_type_pattern_test(
        &mut self,
        scrutinee: Local,
        pat_tir_ty: &Tir2Ty,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        if baml_type_runtime::contains_typevar(pat_tir_ty) {
            let generic_params = self.enclosing_generic_params();
            let guard = arm_test_template(pat_tir_ty, &self.runtime(), &generic_params);
            return self.emit_pattern_template_test(scrutinee, guard, success, failure);
        }
        let annotation_ty = self.runtime().convert(pat_tir_ty);
        self.emit_is_type_branch(scrutinee, annotation_ty, success, failure)
    }

    fn lower_pattern_test(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        let saved = std::mem::replace(&mut self.testing_caught_error, false);
        let tested =
            self.lower_pattern_test_with_catch_policy(scrutinee, pat_id, success, failure, false);
        self.testing_caught_error = saved;
        tested
    }

    fn one_test_binding(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
    ) -> Lowered<Option<(RuntimeTy, TyTemplate)>> {
        use baml_type::normalize::TypeContext;
        if !matches!(self.body.patterns[pat_id], AstPattern::Type(_)) {
            return Ok(None);
        }
        let tested = self.tir_pat_type(pat_id)?.clone();
        let ty = self.runtime().convert(&tested);
        let declared = self.local_decl_ty(scrutinee);
        let by_tag = self
            .match_scrutinee
            .as_ref()
            .and_then(|matched| matched.ty_held_by(scrutinee))
            .is_some_and(|held| parametric_arm_tag_sufficient(&ty, held))
            || matches!(&ty, RuntimeTy::Interface(name, ..) if name.is_panic_interface(self.lang()));
        if by_tag
            || matches!(
                ty,
                RuntimeTy::Union(_) | RuntimeTy::Null | RuntimeTy::Never | RuntimeTy::Unknown
            )
            || self.declared_proves(scrutinee, &ty)
            || !self
                .hir_facts()
                .is_subtype(&Tir2Ty::from(&ty), &Tir2Ty::from(&declared))
        {
            return Ok(None);
        }
        let template = if baml_type_runtime::contains_typevar(&tested) {
            arm_test_template(&tested, &self.runtime(), &self.enclosing_generic_params())
        } else {
            ty_to_pattern_template_from_resolved_ty(&ty)
        };
        Ok(template.map(|template| (ty, template)))
    }

    fn declared_proves(&self, scrutinee: Local, ty: &RuntimeTy) -> bool {
        use baml_type::normalize::TypeContext;
        let declared = self.local_decl_ty(scrutinee);
        if self.testing_caught_error || matches!(declared, RuntimeTy::Never) {
            return false;
        }
        let (declared, ty) = (Tir2Ty::from(&declared), Tir2Ty::from(ty));
        !baml_type::contains_error(&declared)
            && !baml_type::contains_error(&ty)
            && self.hir_facts().is_subtype(&declared, &ty)
    }

    fn lower_part_test(
        &mut self,
        part: Local,
        pat_id: AstPatId,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        self.tested_pattern_values
            .insert(self.pat_metadata_key(pat_id), part);
        self.lower_pattern_test(part, pat_id, success, failure)
    }

    fn tested_part(
        &mut self,
        pat_id: AstPatId,
        read: impl FnOnce(&mut Self) -> Lowered<Local>,
    ) -> Lowered<Local> {
        match self
            .tested_pattern_values
            .get(&self.pat_metadata_key(pat_id))
        {
            Some(part) => Ok(*part),
            None => read(self),
        }
    }

    fn lower_pattern_test_with_catch_policy(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        success: BlockId,
        failure: BlockId,
        wildcard_skips_panics: bool,
    ) -> Lowered<()> {
        let scrutinee = if self.atomic_pattern_test {
            let snapshot = self.checked_temp(self.local_decl_ty(scrutinee));
            self.assign_operand(
                Place::local(snapshot),
                Operand::Copy(Place::Local(scrutinee)),
            );
            if let Some(match_scrutinee) = self.match_scrutinee.as_mut() {
                match_scrutinee.record_copy(scrutinee, snapshot);
            }
            self.tested_pattern_values
                .insert(self.pat_metadata_key(pat_id), snapshot);
            snapshot
        } else {
            scrutinee
        };
        let pat = self.body.patterns[pat_id].clone();

        if let AstPattern::Bind {
            subpat: Some(sp), ..
        } = &pat
        {
            if let Some((ty, template)) = self.one_test_binding(scrutinee, *sp)? {
                let test = self.type_test(template)?;
                let bound = self.checked_temp(ty);
                self.tested_pattern_values
                    .insert(self.pat_metadata_key(*sp), bound);
                self.builder.narrow_bind(
                    Operand::Copy(Place::Local(scrutinee)),
                    test,
                    bound,
                    success,
                    failure,
                );
                return Ok(());
            }
            let saved = self.atomic_pattern_test;
            self.atomic_pattern_test = true;
            self.lower_pattern_test_with_catch_policy(
                scrutinee,
                *sp,
                success,
                failure,
                wildcard_skips_panics,
            )?;
            self.atomic_pattern_test = saved;
            return Ok(());
        }
        if let AstPattern::Array {
            ascription: Some(_),
            ..
        } = &pat
        {
            let after_ascription = self.builder.create_block();
            let tir_ty = self.tir_pat_type(pat_id)?.clone();
            self.emit_type_pattern_test(scrutinee, &tir_ty, after_ascription, failure)?;
            self.builder.set_current_block(after_ascription);
        }

        match &pat {
            AstPattern::Wildcard | AstPattern::Bind { .. } => {
                self.emit_catch_wildcard_entry(scrutinee, wildcard_skips_panics, failure);
                self.builder.goto(success);
            }
            AstPattern::Type(ty_expr) => match &ty_expr.kind {
                AstTypeExprKind::Literal { value: lit, .. } => {
                    self.emit_is_type_branch(
                        scrutinee,
                        RuntimeTy::Literal(lit.clone(), baml_type::Freshness::Regular),
                        success,
                        failure,
                    )?;
                }
                AstTypeExprKind::Null => self.emit_null_test(scrutinee, success, failure),
                AstTypeExprKind::Path { .. }
                    if matches!(self.tir_pat_type(pat_id)?, Tir2Ty::EnumVariant(_, _)) =>
                {
                    let variant = self.pat_ty(pat_id)?;
                    self.emit_is_type_branch(scrutinee, variant, success, failure)?;
                }
                _ => {
                    let pat_tir_ty = self.tir_pat_type(pat_id)?.clone();
                    self.emit_type_pattern_test(scrutinee, &pat_tir_ty, success, failure)?;
                }
            },
            AstPattern::Or(sub_pats) => {
                if sub_pats.is_empty() {
                    self.builder.goto(failure);
                    return Ok(());
                }
                let n = sub_pats.len();
                for (i, &sub_pat) in sub_pats.iter().enumerate() {
                    let next = if i + 1 < n {
                        self.builder.create_block()
                    } else {
                        failure
                    };
                    self.lower_pattern_test_with_catch_policy(
                        scrutinee,
                        sub_pat,
                        success,
                        next,
                        wildcard_skips_panics,
                    )?;
                    if i + 1 < n {
                        self.builder.set_current_block(next);
                    }
                }
            }
            AstPattern::Class { .. } => {
                let class_success = if self.class_pattern_fields(pat_id).is_empty() {
                    success
                } else {
                    self.builder.create_block()
                };

                let tir_ty = self.tir_pat_type(pat_id)?.clone();
                self.emit_type_pattern_test(scrutinee, &tir_ty, class_success, failure)?;

                if class_success != success {
                    self.builder.set_current_block(class_success);
                    let fields = self.class_pattern_fields(pat_id);
                    for (idx, field) in fields.iter().enumerate() {
                        let next = if idx + 1 == fields.len() {
                            success
                        } else {
                            self.builder.create_block()
                        };
                        let field_local = self.project_class_pattern_field(
                            scrutinee,
                            pat_id,
                            field.pat,
                            &field.field,
                        )?;
                        self.lower_part_test(field_local, field.pat, next, failure)?;
                        if idx + 1 < fields.len() {
                            self.builder.set_current_block(next);
                        }
                    }
                }
            }
            AstPattern::Tuple(elements) => {
                let arity = elements.len();
                let statically_tuple = matches!(
                    self.local_decl_ty(scrutinee),
                    RuntimeTy::Tuple(slots) if slots.len() == arity
                );
                let refutable: Vec<(usize, AstPatId)> = elements
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|(_, sub)| !self.is_irrefutable_catch_all(*sub))
                    .collect();
                let shape_success = if refutable.is_empty() {
                    success
                } else {
                    self.builder.create_block()
                };
                if statically_tuple {
                    self.builder.goto(shape_success);
                } else {
                    self.emit_tuple_shape_branch(scrutinee, arity, shape_success, failure);
                }
                if !refutable.is_empty() {
                    self.builder.set_current_block(shape_success);
                    let last = refutable.len() - 1;
                    for (n, (idx, sub)) in refutable.into_iter().enumerate() {
                        let next = if n == last {
                            success
                        } else {
                            self.builder.create_block()
                        };
                        let elem_local =
                            self.project_tuple_pattern_element(scrutinee, sub, idx, arity)?;
                        self.lower_part_test(elem_local, sub, next, failure)?;
                        if n < last {
                            self.builder.set_current_block(next);
                        }
                    }
                }
            }
            AstPattern::Array {
                prefix,
                rest,
                suffix,
                ascription: _,
            } => {
                let array_success = self.builder.create_block();

                let claimed = self.tir_pat_type(pat_id)?;
                let claimed_lists = is_union_of_list_types(claimed).then(|| claimed.clone());
                if let Some(claimed) = &claimed_lists {
                    self.emit_type_pattern_test(scrutinee, claimed, array_success, failure)?;
                } else {
                    self.emit_is_type_tag_branch(
                        scrutinee,
                        baml_type::typetag::LIST,
                        array_success,
                        failure,
                    );
                }

                self.builder.set_current_block(array_success);
                let scrutinee = match &claimed_lists {
                    Some(claimed) => {
                        let claimed = self.runtime().convert(claimed);
                        let Place::Local(list) = self.value_at(Place::local(scrutinee), claimed)
                        else {
                            unreachable!("a local in is a local out")
                        };
                        self.tested_pattern_values
                            .insert(self.pat_metadata_key(pat_id), list);
                        list
                    }
                    None => scrutinee,
                };
                let rest_test_pat = rest
                    .as_ref()
                    .and_then(|r| r.pat)
                    .filter(|p| !self.is_irrefutable_catch_all(*p));
                let has_rest_test = rest_test_pat.is_some();
                let element_count = prefix.len() + suffix.len();
                let has_nested_tests = element_count > 0 || has_rest_test;
                let after_len = if has_nested_tests {
                    self.builder.create_block()
                } else {
                    success
                };
                if rest.is_some() && element_count == 0 {
                    self.builder.goto(after_len);
                } else {
                    self.lower_array_pattern_length_test(
                        scrutinee,
                        rest.is_some(),
                        element_count,
                        after_len,
                        failure,
                    );
                }
                if !has_nested_tests {
                    return Ok(());
                }

                self.builder.set_current_block(after_len);
                let rest_entry = has_rest_test.then(|| self.builder.create_block());
                let element_success = rest_entry.unwrap_or(success);
                if element_count == 0 {
                    self.builder.goto(element_success);
                }

                for (idx, elem_pat) in prefix.iter().copied().enumerate() {
                    let next = if idx + 1 == element_count {
                        element_success
                    } else {
                        self.builder.create_block()
                    };
                    let elem_local =
                        self.project_array_pattern_element_from_start(scrutinee, elem_pat, idx)?;
                    self.lower_part_test(elem_local, elem_pat, next, failure)?;
                    if idx + 1 < element_count {
                        self.builder.set_current_block(next);
                    }
                }

                for (suffix_idx, elem_pat) in suffix.iter().copied().enumerate() {
                    let absolute_idx_from_end = suffix.len() - suffix_idx;
                    let elem_idx = prefix.len() + suffix_idx;
                    let next = if elem_idx + 1 == element_count {
                        element_success
                    } else {
                        self.builder.create_block()
                    };
                    let elem_local = self.project_array_pattern_element_from_end(
                        scrutinee,
                        elem_pat,
                        absolute_idx_from_end,
                    )?;
                    self.lower_part_test(elem_local, elem_pat, next, failure)?;
                    if elem_idx + 1 < element_count {
                        self.builder.set_current_block(next);
                    }
                }

                if let Some(rest_pat) = rest_test_pat {
                    if let Some(rest_entry) = rest_entry {
                        self.builder.set_current_block(rest_entry);
                    }
                    let rest_local = self.project_array_pattern_rest(
                        scrutinee,
                        rest_pat,
                        prefix.len(),
                        suffix.len(),
                    )?;
                    self.lower_part_test(rest_local, rest_pat, success, failure)?;
                }
            }
        }
        Ok(())
    }

    fn is_irrefutable_catch_all(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Wildcard => true,
            AstPattern::Bind { subpat, .. } => match subpat {
                None => true,
                Some(sp) => self.is_irrefutable_catch_all(*sp),
            },
            AstPattern::Or(parts) => parts
                .iter()
                .any(|part| self.is_irrefutable_catch_all(*part)),
            AstPattern::Type(_)
            | AstPattern::Class { .. }
            | AstPattern::Array { .. }
            | AstPattern::Tuple(_) => false,
        }
    }

    fn pattern_narrow_type(&self, pat_id: AstPatId) -> Option<AstTypeExpr> {
        match &self.body.patterns[pat_id] {
            AstPattern::Bind {
                subpat: Some(sp), ..
            } => match &self.body.patterns[*sp] {
                AstPattern::Type(t) => Some(t.clone()),
                _ => None,
            },
            AstPattern::Array {
                ascription: Some(t),
                ..
            } => Some(t.clone()),
            _ => None,
        }
    }

    fn bind_pattern(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        self.bind_pattern_inner(scrutinee, pat_id, pat_id, site)
    }

    fn bind_pattern_inner(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        let scrutinee = self
            .tested_pattern_values
            .get(&self.pat_metadata_key(pat_id))
            .copied()
            .unwrap_or(scrutinee);
        self.bind_pattern_parts(scrutinee, pat_id, root, site, PatternBindMode::Declare)
    }

    fn bind_pattern_parts(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
        mode: PatternBindMode,
    ) -> Lowered<()> {
        let recurse = |this: &mut Self, part: Local, part_pat: AstPatId| match mode {
            PatternBindMode::Declare => this.bind_pattern_inner(part, part_pat, root, site),
            PatternBindMode::Assign => {
                this.bind_pattern_parts(part, part_pat, root, site, PatternBindMode::Assign)
            }
        };
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind { name, subpat } => match mode {
                PatternBindMode::Declare => {
                    let bound_scrutinee = subpat
                        .and_then(|subpat| {
                            self.tested_pattern_values
                                .get(&self.pat_metadata_key(subpat))
                                .copied()
                        })
                        .unwrap_or(scrutinee);
                    let ty = self.pat_ty(pat_id)?;
                    let local = self.declare_binding(root, site, &name, ty)?;
                    let value = self.value_place(local);
                    self.assign_place(value, Place::Local(bound_scrutinee));
                    if let Some(sp) = subpat {
                        self.bind_pattern_inner(bound_scrutinee, sp, root, site)?;
                    }
                }
                PatternBindMode::Assign => {
                    let local = self
                        .binding_id_for_pattern_site_name(root, site, &name)
                        .and_then(|binding_id| self.binding_locals.get(&binding_id).copied());
                    let Some(local) = local else {
                        unreachable!(
                            "or-pattern binding `{name}` was not declared ahead of its alternatives"
                        )
                    };
                    let value = self.value_place(local);
                    self.assign_operand(value, Operand::Copy(Place::Local(scrutinee)));
                }
            },
            AstPattern::Or(parts) => {
                if mode == PatternBindMode::Declare {
                    let mut bindings = Vec::new();
                    self.collect_pattern_bindings(pat_id, &mut bindings);
                    if bindings.is_empty() {
                        return Ok(());
                    }
                    self.declare_or_pattern_bindings(pat_id, root, site)?;
                }
                self.lower_or_pattern_assign_existing(scrutinee, &parts, root, site)?;
            }
            AstPattern::Class { fields, .. } => {
                for f in fields {
                    let field_local = self.tested_part(f.pat, |this| {
                        this.project_class_pattern_field(scrutinee, pat_id, f.pat, &f.field)
                    })?;
                    recurse(self, field_local, f.pat)?;
                }
            }
            AstPattern::Tuple(elements) => {
                let arity = elements.len();
                for (idx, elem_pat) in elements.into_iter().enumerate() {
                    if !self.pattern_binds_names(elem_pat) {
                        continue;
                    }
                    let elem_local = self.tested_part(elem_pat, |this| {
                        this.project_tuple_pattern_element(scrutinee, elem_pat, idx, arity)
                    })?;
                    recurse(self, elem_local, elem_pat)?;
                }
            }
            AstPattern::Array {
                prefix,
                rest,
                suffix,
                ascription: _,
            } => {
                for (idx, elem_pat) in prefix.iter().copied().enumerate() {
                    let elem_local = self.tested_part(elem_pat, |this| {
                        this.project_array_pattern_element_from_start(scrutinee, elem_pat, idx)
                    })?;
                    recurse(self, elem_local, elem_pat)?;
                }
                if let Some(rest) = rest
                    && let Some(rest_pat) = rest.pat
                    && !(mode == PatternBindMode::Declare
                        && matches!(self.body.patterns[rest_pat], AstPattern::Wildcard))
                {
                    let rest_local = self.tested_part(rest_pat, |this| {
                        this.project_array_pattern_rest(
                            scrutinee,
                            rest_pat,
                            prefix.len(),
                            suffix.len(),
                        )
                    })?;
                    recurse(self, rest_local, rest_pat)?;
                }
                for (suffix_idx, elem_pat) in suffix.iter().copied().enumerate() {
                    let absolute_idx_from_end = suffix.len() - suffix_idx;
                    let elem_local = self.tested_part(elem_pat, |this| {
                        this.project_array_pattern_element_from_end(
                            scrutinee,
                            elem_pat,
                            absolute_idx_from_end,
                        )
                    })?;
                    recurse(self, elem_local, elem_pat)?;
                }
            }
            AstPattern::Wildcard | AstPattern::Type(_) => {}
        }
        Ok(())
    }

    fn collect_pattern_bindings(&self, pat_id: AstPatId, out: &mut Vec<(Name, AstPatId)>) {
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind { name, subpat } => {
                out.push((name, pat_id));
                if let Some(sp) = subpat {
                    self.collect_pattern_bindings(sp, out);
                }
            }
            AstPattern::Or(parts) => {
                if let Some(first) = parts.first() {
                    self.collect_pattern_bindings(*first, out);
                }
            }
            AstPattern::Class { fields, .. } => {
                for field in fields {
                    self.collect_pattern_bindings(field.pat, out);
                }
            }
            AstPattern::Array {
                prefix,
                rest,
                suffix,
                ascription: _,
            } => {
                for part in prefix {
                    self.collect_pattern_bindings(part, out);
                }
                if let Some(rest) = rest
                    && let Some(rest_pat) = rest.pat
                {
                    self.collect_pattern_bindings(rest_pat, out);
                }
                for part in suffix {
                    self.collect_pattern_bindings(part, out);
                }
            }
            AstPattern::Tuple(elements) => {
                for part in elements {
                    self.collect_pattern_bindings(part, out);
                }
            }
            AstPattern::Wildcard | AstPattern::Type(_) => {}
        }
    }

    fn pattern_binds_names(&self, pat_id: AstPatId) -> bool {
        let mut bindings = Vec::new();
        self.collect_pattern_bindings(pat_id, &mut bindings);
        !bindings.is_empty()
    }

    fn pattern_element_ty(
        &self,
        held: Option<RuntimeTy>,
        elem_pat: AstPatId,
    ) -> Lowered<RuntimeTy> {
        match held {
            Some(ty) => Ok(ty),
            None if self.is_irrefutable_catch_all(elem_pat) => self.pat_ty(elem_pat),
            None => Ok(RuntimeTy::Unknown),
        }
    }

    fn tuple_slots(&self, ty: &RuntimeTy, arity: usize) -> Option<Vec<RuntimeTy>> {
        let tuples = self.parts_of_members(ty, |member| match member {
            RuntimeTy::Tuple(slots) if slots.len() == arity => Some(slots.clone()),
            _ => None,
        })?;
        (0..arity)
            .map(|slot| {
                self.union_of_parts(tuples.iter().map(|slots| slots[slot].clone()).collect())
            })
            .collect()
    }

    fn project_tuple_pattern_element(
        &mut self,
        scrutinee: Local,
        elem_pat: AstPatId,
        index: usize,
        arity: usize,
    ) -> Lowered<Local> {
        let slots = self.tuple_slots(&self.local_decl_ty(scrutinee), arity);
        let elem_ty =
            self.pattern_element_ty(slots.as_ref().map(|slots| slots[index].clone()), elem_pat)?;
        let slots = slots.unwrap_or_else(|| {
            let mut slots = vec![RuntimeTy::Unknown; arity];
            slots[index] = elem_ty.clone();
            slots
        });
        let tuple = self.value_at(Place::Local(scrutinee), RuntimeTy::Tuple(slots.into()));
        let elem_local = self.checked_temp(elem_ty);
        self.assign_operand(
            Place::local(elem_local),
            Operand::Copy(Place::Field {
                base: Box::new(tuple),
                field: index,
            }),
        );
        Ok(elem_local)
    }

    fn declare_or_pattern_bindings(
        &mut self,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        let mut bindings = Vec::new();
        self.collect_pattern_bindings(pat_id, &mut bindings);
        for (name, bind_pat) in bindings {
            let ty = self.pat_ty(bind_pat)?;
            self.declare_binding(root, site, &name, ty)?;
        }
        Ok(())
    }

    fn lower_or_pattern_assign_existing(
        &mut self,
        scrutinee: Local,
        parts: &[AstPatId],
        root: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        if parts.is_empty() {
            self.builder.unreachable();
            return Ok(());
        }

        let join = self.builder.create_block();
        let failure = self.builder.create_block();

        for (idx, part) in parts.iter().copied().enumerate() {
            let body = self.builder.create_block();
            let next = if idx + 1 == parts.len() {
                failure
            } else {
                self.builder.create_block()
            };
            self.lower_pattern_test(scrutinee, part, body, next)?;

            self.builder.set_current_block(body);
            self.bind_pattern_parts(scrutinee, part, root, site, PatternBindMode::Assign)?;
            if !self.builder.is_current_terminated() {
                self.builder.goto(join);
            }

            if idx + 1 < parts.len() {
                self.builder.set_current_block(next);
            }
        }

        self.builder.set_current_block(failure);
        self.throw_no_arm_matched();
        self.builder.set_current_block(join);
        Ok(())
    }
}

impl LoweringContext<'_, '_> {
    fn tir_ty_needs_interface_shape_test(ty: &Tir2Ty) -> bool {
        match ty {
            Tir2Ty::Interface(_, args, associated_bindings) => {
                !args.is_empty() || !associated_bindings.is_empty()
            }
            Tir2Ty::Union(members) => members.iter().any(Self::tir_ty_needs_interface_shape_test),
            _ => false,
        }
    }

    fn classify_pattern_type_tag(
        &mut self,
        pat_id: AstPatId,
        scrutinee_static_ty: Option<&RuntimeTy>,
    ) -> Lowered<Option<Vec<SwitchKey>>> {
        if self.pattern_contains_structural(pat_id) {
            return Ok(None);
        }
        let tir_ty = self.tir_pat_type(pat_id)?;
        if Self::tir_ty_needs_interface_shape_test(tir_ty) {
            return Ok(None);
        }
        let keyed = match &self.body.patterns[pat_id] {
            AstPattern::Bind { .. } | AstPattern::Type(_) => true,
            AstPattern::Array { ascription, .. } => ascription.is_some(),
            _ => false,
        };
        if !keyed {
            return Ok(None);
        }
        let resolved = self.runtime().convert(tir_ty);
        Ok(self.ty_to_type_tags_for_switch(&resolved, scrutinee_static_ty))
    }

    fn ty_to_type_tags_for_switch(
        &mut self,
        ty: &RuntimeTy,
        scrutinee_static_ty: Option<&RuntimeTy>,
    ) -> Option<Vec<SwitchKey>> {
        let tags = self.ty_to_type_tags(ty)?;
        let members = ty.union_members();
        members
            .iter()
            .all(|m| switch_member_tag_sufficient(m, scrutinee_static_ty))
            .then_some(tags)
    }

    fn ty_to_type_tags(&mut self, ty: &RuntimeTy) -> Option<Vec<SwitchKey>> {
        match ty {
            RuntimeTy::Union(members) => {
                let mut keys = Vec::new();
                for m in members {
                    let member_keys = self.ty_to_type_tags(m)?;
                    keys.extend(member_keys);
                }
                Some(keys)
            }
            _ => self.type_tag_for_ty(ty).map(|key| vec![key]),
        }
    }
}

fn format_type_tag_name(tag: i64) -> String {
    match tag {
        baml_type::typetag::INT => "int".to_string(),
        baml_type::typetag::BIGINT => "bigint".to_string(),
        baml_type::typetag::STRING => "string".to_string(),
        baml_type::typetag::BOOL => "bool".to_string(),
        baml_type::typetag::NULL => "null".to_string(),
        baml_type::typetag::FLOAT => "float".to_string(),
        baml_type::typetag::LIST => "list".to_string(),
        baml_type::typetag::TUPLE => "tuple".to_string(),
        baml_type::typetag::MAP => "map".to_string(),
        baml_type::typetag::ENUM => "enum".to_string(),
        baml_type::typetag::FUNCTION => "function".to_string(),
        baml_type::typetag::FUTURE => "future".to_string(),
        baml_type::typetag::TYPE => "reflect.Type".to_string(),
        baml_type::typetag::UINT8ARRAY => "uint8array".to_string(),
        tag if tag >= baml_type::typetag::CLASS_BASE => {
            format!("class#{}", tag - baml_type::typetag::CLASS_BASE)
        }
        _ => format!("tag#{tag}"),
    }
}

impl LoweringContext<'_, '_> {
    fn lower_catch(
        &mut self,
        _expr_id: AstExprId,
        base: AstExprId,
        clause: &baml_compiler2_ast::CatchClause,
        dest: &Place,
    ) -> Lowered<()> {
        let bb_join = self.builder.create_block();

        let binding_name = self.body.patterns[clause.binding]
            .binding_name(&self.body.patterns)
            .cloned()
            .filter(|name| {
                !self.pattern_binding_is_captured(
                    clause.binding,
                    DefinitionSite::CatchBinding(clause.binding),
                    name,
                )
            });
        let thrown = self.catch_landing_ty(clause.binding)?;
        let facts = self.hir_facts();
        let mut landing_members = vec![thrown.clone()];
        for &arm in &clause.arms {
            let arm_ty = self.pat_ty(self.body.catch_arms[arm].pattern)?;
            let covered = {
                use baml_type::normalize::TypeContext;
                let (arm, landing) = (Tir2Ty::from(&arm_ty), Tir2Ty::from(&thrown));
                facts.is_subtype(&arm, &landing)
                    || facts.is_subtype(&landing, &arm)
                    || contract::meet(facts, &thrown, &arm_ty).is_some()
            };
            if !covered && !matches!(arm_ty, RuntimeTy::Never) {
                landing_members.push(arm_ty);
            }
        }
        let landing_ty = crate::ir::union_of(self.hir_facts(), landing_members);
        let error_local = self.declare_local(binding_name, landing_ty);
        self.builder.record_checked_unknown(error_local);

        let ctx_ty = self.error_context_ty();
        let context_local = self.declare_local(None, ctx_ty);

        let bb_handler = self.builder.create_handler_block(Landing {
            error_local,
            context_local,
        });

        let binds = |pattern: AstPatId| {
            self.body.patterns[pattern]
                .binding_name(&self.body.patterns)
                .is_some()
                .then_some(pattern)
        };
        let clause_bindings = CatchBindings {
            error: binds(clause.binding),
            stack_trace: clause.stack_trace_binding.and_then(binds),
        };
        let arms: Vec<_> = clause
            .arms
            .iter()
            .map(|&id| {
                let arm = self.body.catch_arms[id].clone();
                let skips_panics = self.is_irrefutable_catch_all(arm.pattern)
                    && !clause.kind.wildcard_traps_panics();
                (arm, skips_panics)
            })
            .collect();

        let outer_unwind = self.builder.unwind();
        self.builder.transition_unwind(Some(bb_handler));
        self.lower_expr(base, dest.clone())?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }
        self.builder.transition_unwind(outer_unwind);

        let switch_arms: Vec<(AstPatId, AstExprId, Option<AstExprId>)> = arms
            .iter()
            .map(|(arm, _)| (arm.pattern, arm.body, None))
            .collect();
        let arms_out_of_line =
            self.builder
                .begin_out_of_line(bb_handler, outer_unwind, Some(bb_handler));
        let otherwise = SwitchOtherwise::Catch {
            error_local,
            context_local,
            wildcard_skips_panics: arms.iter().any(|(_, skips)| *skips),
            bindings: clause_bindings,
        };
        let lowered_as_switch =
            self.try_lower_as_switch(error_local, &switch_arms, dest.clone(), bb_join, otherwise)?;
        if lowered_as_switch {
            self.builder.end_out_of_line(arms_out_of_line);
            self.builder.set_current_block(bb_join);
            return Ok(());
        }

        let arms_with_blocks: Vec<_> = arms
            .iter()
            .map(|(arm, skips_panics)| (arm.clone(), self.builder.create_block(), *skips_panics))
            .collect();

        for &(ref arm, body_block, skips_panics) in &arms_with_blocks {
            let bb_arm_next = self.builder.create_block();
            let saved = std::mem::replace(&mut self.testing_caught_error, true);
            let tested = self.lower_pattern_test_with_catch_policy(
                error_local,
                arm.pattern,
                body_block,
                bb_arm_next,
                skips_panics,
            );
            self.testing_caught_error = saved;
            tested?;
            self.builder.set_current_block(bb_arm_next);
        }

        if !self.builder.is_current_terminated() {
            self.builder
                .rethrow(Operand::Copy(Place::Local(error_local)), context_local);
        }

        for &(ref arm, body_block, _) in &arms_with_blocks {
            self.builder.set_current_block(body_block);
            self.lower_taken_arm(
                otherwise,
                error_local,
                arm.pattern,
                arm.body,
                dest.clone(),
                bb_join,
            )?;
        }

        self.builder.end_out_of_line(arms_out_of_line);
        self.builder.set_current_block(bb_join);
        Ok(())
    }

    fn catch_landing_ty(&self, binding: AstPatId) -> Lowered<RuntimeTy> {
        let mut members = vec![self.pat_ty(binding)?];
        if let Some(panic) = DeclName::of_lang_item(self.lang(), baml_base::PANIC_INTERFACE) {
            members.push(RuntimeTy::Interface(panic, Box::new([]), Box::new([])));
        }
        Ok(crate::ir::union_of(self.hir_facts(), members))
    }

    fn enter_catch_arm(
        &mut self,
        error_local: Local,
        context_local: Local,
        bindings: CatchBindings,
        pattern: AstPatId,
    ) -> Lowered<usize> {
        let mark = self.catch_rethrow_locals.len();
        let arm_ty = Some(self.pat_ty(pattern)?)
            .filter(|ty| !matches!(ty, RuntimeTy::Unknown | RuntimeTy::Never))
            .map(|ty| {
                let landing = self.local_decl_ty(error_local);
                contract::meet(self.hir_facts(), &landing, &ty).unwrap_or(ty)
            });
        let error_copy = self.install_catch_binding(bindings.error, error_local, arm_ty)?;
        self.install_catch_binding(bindings.stack_trace, context_local, None)?;
        self.catch_rethrow_locals.push((error_local, context_local));
        self.catch_rethrow_locals
            .extend(error_copy.map(|copy| (copy, context_local)));
        Ok(mark)
    }

    fn lower_taken_arm(
        &mut self,
        otherwise: SwitchOtherwise,
        scrutinee: Local,
        pattern: AstPatId,
        body: AstExprId,
        dest: Place,
        join: BlockId,
    ) -> Lowered<()> {
        let rethrow_mark = self.enter_switch_arm(otherwise, pattern)?;
        self.bind_pattern(scrutinee, pattern, DefinitionSite::PatternBinding(pattern))?;
        self.lower_expr(body, dest)?;
        self.catch_rethrow_locals.truncate(rethrow_mark);
        if !self.builder.is_current_terminated() {
            self.builder.goto(join);
        }
        Ok(())
    }

    fn enter_switch_arm(
        &mut self,
        otherwise: SwitchOtherwise,
        pattern: AstPatId,
    ) -> Lowered<usize> {
        match otherwise {
            SwitchOtherwise::Catch {
                error_local,
                context_local,
                bindings,
                ..
            } => self.enter_catch_arm(error_local, context_local, bindings, pattern),
            SwitchOtherwise::Match { .. } => Ok(self.catch_rethrow_locals.len()),
        }
    }

    fn install_catch_binding(
        &mut self,
        pattern: Option<AstPatId>,
        source: Local,
        ty: Option<RuntimeTy>,
    ) -> Lowered<Option<Local>> {
        let Some(pattern) = pattern else {
            return Ok(None);
        };
        let Some(name) = self.body.patterns[pattern]
            .binding_name(&self.body.patterns)
            .cloned()
        else {
            return Ok(None);
        };
        let site = DefinitionSite::CatchBinding(pattern);
        let ty = ty.filter(|ty| *ty != self.local_decl_ty(source));
        if !self.pattern_binding_is_captured(pattern, site, &name) && ty.is_none() {
            self.bind_existing_local(pattern, site, &name, source)?;
            return Ok(None);
        }
        let ty = ty.unwrap_or_else(|| self.local_decl_ty(source));
        let local = self.declare_binding(pattern, site, &name, ty)?;
        let value = self.value_place(local);
        self.assign_place(value, Place::Local(source));
        Ok(Some(local))
    }

    fn emit_catch_wildcard_entry(
        &mut self,
        error_local: Local,
        skips_panics: bool,
        panic_target: BlockId,
    ) {
        if !skips_panics {
            return;
        }
        let bb_not_panic = self.builder.create_block();
        self.emit_is_type_tag_branch(
            error_local,
            baml_type::typetag::PANIC,
            panic_target,
            bb_not_panic,
        );
        self.builder.set_current_block(bb_not_panic);
    }
}

fn is_union_of_list_types(ty: &Tir2Ty) -> bool {
    match ty {
        Tir2Ty::List(_) => true,
        Tir2Ty::Union(members) => members
            .iter()
            .all(|member| matches!(member, Tir2Ty::List(_))),
        _ => false,
    }
}

pub fn global_runtime_type<'db>(db: &'db dyn crate::Db, binding: LetLoc<'db>) -> Option<RuntimeTy> {
    if matches!(let_body(db, binding).as_ref(), LetBody::Missing) {
        return Some(RuntimeTy::Null);
    }
    let value = baml_compiler2_hir_ty::globals::global_value_type(db, binding)?;
    let root = file_package(db, binding.file(db)).root;
    let facts = baml_compiler2_hir_ty::facts::Facts::new(db, root);
    let normalized = baml_type::normalize::normalize(&value, &facts);
    Some(RuntimeLowering::of(db, root).convert(&LoweringContext::runtime_ready_ty(normalized)))
}

pub(crate) fn lower_global_initializer_direct<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    func_id: FuncId,
    binding: LetLoc<'db>,
    opt: crate::OptLevel,
) -> Result<MirFunction, MirInternalError> {
    let (body, lambdas) = lower_let_body_impl(db, interner, func_id, binding, opt)?;
    let function = MirFunction {
        lambdas,
        ..crate::builder::bare_function(
            0,
            None,
            MirFunctionKind::Bytecode(body),
            baml_type::CallLayout::default(),
        )
    };
    let callee = InlineCallee::Func(func_id);
    optimize::verify_compiled(
        interner,
        crate::Subject::Function {
            callee: &callee,
            function: &function,
        },
    );
    Ok(function)
}

pub(crate) fn lower_package_init_direct<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    func_id: FuncId,
    root: baml_base::SourceRoot,
) -> Result<MirFunction, MirInternalError> {
    let order = &baml_compiler2_hir_ty::globals::package_global_init_plan(db, root).order;
    let make_local = |interner: &mut ModuleInterner<'db>, ty: RuntimeTy| {
        let checked_unknown = matches!(ty, RuntimeTy::Unknown);
        let bcu_ty = interner.intern_runtime_ty(&ty);
        LocalDecl {
            name: None,
            checked_unknown,
            ty: bcu_ty,
            is_captured: false,
            span: None,
            scope_span: None,
            maybe_omitted: false,
        }
    };
    let mut locals = vec![make_local(interner, RuntimeTy::Null)];
    let mut blocks: Vec<BasicBlock> = Vec::with_capacity(order.len() + 1);
    let mut block = BasicBlock::new(BlockId(0));
    let mut never_returned = false;
    for (index, &binding) in order.iter().enumerate() {
        let value = Local(index + 1);
        let Some(value_ty) = global_runtime_type(db, binding) else {
            return Err(MirInternalError {
                message: format!(
                    "the checker recorded no type for global `{}`",
                    definition_display_name(db, Definition::Let(binding))
                ),
                span: None,
            });
        };
        let returns_never = matches!(value_ty, RuntimeTy::Never);
        locals.push(make_local(interner, value_ty));
        let init_func_id = interner.intern_global_init(binding);
        let global_id = interner.intern_global(DeclRef::Source(binding));
        let next = BlockId(index + 1);
        block.terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::GlobalInitializer(init_func_id)),
            args: Vec::new(),
            ntypeargs: 0,
            destination: Place::Local(value),
            target: next,
            unwind: None,
        });
        blocks.push(std::mem::replace(&mut block, BasicBlock::new(next)));
        if returns_never {
            never_returned = true;
            break;
        }
        block.statements.push(Statement {
            kind: StatementKind::StoreGlobal {
                global: global_id,
                value: Operand::Move(Place::Local(value)),
            },
            span: None,
        });
    }
    if never_returned {
        block.terminator = Some(Terminator::Unreachable);
    } else {
        block.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Null)),
            },
            span: None,
        });
        block.terminator = Some(Terminator::Return);
    }
    blocks.push(block);
    let function = crate::builder::bare_function(
        0,
        None,
        MirFunctionKind::Bytecode(MirFunctionBody {
            blocks,
            entry: BlockId(0),
            captures: Vec::new(),
            locals,
        }),
        baml_type::CallLayout::default(),
    );
    let callee = InlineCallee::Func(func_id);
    optimize::verify_compiled(
        interner,
        crate::Subject::Function {
            callee: &callee,
            function: &function,
        },
    );
    Ok(function)
}

#[derive(Clone)]
enum IndexAccess {
    Read(Place),
    Store(Operand),
}

fn plain_tys(tys: &[RuntimeTy]) -> Vec<Tir2Ty> {
    tys.iter().map(|ty| ty.as_ty().clone()).collect()
}

fn with_bare_global_paths(
    mut body: AstExprBody,
    tables: &crate::inference_provider::InferenceResult<'_>,
) -> AstExprBody {
    for (&expr, root) in &tables.global_roots {
        if root.segments > 1
            && let AstExpr::Path(path) = &mut body.exprs[expr]
            && path.len() >= root.segments
        {
            let bare = path[root.segments - 1..].to_vec();
            *path = match path.origin() {
                baml_base::PathOrigin::Written => baml_base::Path::new(bare),
                baml_base::PathOrigin::Compiler => baml_base::Path::compiler_item(bare),
            };
        }
    }
    body
}

fn lower_let_body_impl<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    func_id: FuncId,
    let_loc: LetLoc<'db>,
    opt: crate::OptLevel,
) -> Result<(MirFunctionBody, Vec<MirFunction>), MirInternalError> {
    let body = let_body(db, let_loc);
    let source_map = let_body_source_map(db, let_loc);

    let expr_body = match body.as_ref() {
        LetBody::Expr(expr_body) => expr_body.clone(),
        LetBody::Missing => {
            let mut block = BasicBlock::new(BlockId(0));
            block.statements.push(Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::Constant(Constant::Null)),
                },
                span: None,
            });
            block.terminator = Some(Terminator::Return);
            let body = MirFunctionBody {
                blocks: vec![block],
                entry: BlockId(0),
                captures: Vec::new(),
                locals: vec![LocalDecl {
                    name: Some(Name::new("_0")),
                    ty: crate::RuntimeTy::Null,
                    is_captured: false,
                    span: None,
                    scope_span: None,
                    maybe_omitted: false,
                    checked_unknown: false,
                }],
            };
            return Ok((body, Vec::new()));
        }
    };
    let tables = crate::inference_provider::InferenceTables::for_let(db, let_loc)?;
    let mut ctx = LoweringContext::new_for_let(
        db, interner, func_id, let_loc, tables, expr_body, source_map, opt,
    );
    let mir_body = ctx.lower_let_body_inner()?;
    let lambdas = std::mem::take(&mut ctx.pending_lambdas);
    Ok((mir_body, lambdas))
}

pub fn is_model_invoke<'db>(db: &'db dyn crate::Db, func_loc: FunctionLoc<'db>) -> bool {
    use baml_compiler2_hir_ty::callable::{callable_display_name, callable_owner_type};
    let function = DeclRef::Source(func_loc);
    let Some(owner) = callable_owner_type(db, function) else {
        return false;
    };
    if !baml_compiler2_hir::package::lang_roots(db).is(baml_base::LangPackage::Ai, owner.root()) {
        return false;
    }
    let namespace: Vec<&str> = owner.namespace().iter().map(Name::as_str).collect();
    match (
        namespace.as_slice(),
        owner.name().as_str(),
        callable_display_name(db, function).as_str(),
    ) {
        ([], "Client", "invoke") | (["stream"], "TurnStream", "_settle") => true,
        _ => false,
    }
}

pub(crate) fn io_type_slots<'db>(db: &'db dyn crate::Db, func_loc: FunctionLoc<'db>) -> usize {
    if !is_io_function(db, DeclRef::Source(func_loc)) {
        return 0;
    }
    baml_compiler2_hir::item_data::function_data(db, func_loc)
        .generic_params
        .len()
        + baml_compiler2_hir::item_data::enclosing_type_generic_param_count(db, func_loc)
}

pub(crate) fn lower_function_direct<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    func_id: FuncId,
    func_loc: FunctionLoc<'db>,
    opt: crate::OptLevel,
) -> Result<MirFunction, MirInternalError> {
    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let source_map = baml_compiler2_hir::body::function_body_source_map(db, func_loc);
    let sig = baml_compiler2_hir::signature::function_signature(db, func_loc);
    let arity = sig.params.len();

    match body.as_ref() {
        FunctionBody::Expr(expr_body) => {
            let tables = crate::inference_provider::InferenceTables::for_function(db, func_loc)?;
            let mut ctx = LoweringContext::new(
                db,
                interner,
                func_id,
                func_loc,
                tables,
                expr_body.clone(),
                source_map,
                opt,
            );
            ctx.lower_function_body()
        }
        FunctionBody::Builtin(kind) => {
            let mir = crate::builder::bare_function(
                arity + io_type_slots(db, func_loc),
                None,
                MirFunctionKind::Builtin {
                    kind: *kind,
                    native_key__vm_only: None,
                    rust: None,
                },
                crate::function_layout(db, DeclRef::Source(func_loc)),
            );
            let callee = InlineCallee::Func(func_id);
            optimize::verify_compiled(
                interner,
                crate::Subject::Function {
                    callee: &callee,
                    function: &mir,
                },
            );
            Ok(mir)
        }
        FunctionBody::Missing => {
            let layout = crate::function_layout(db, DeclRef::Source(func_loc));
            Ok(crate::builder::bare_function(
                arity,
                None,
                MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: vec![BasicBlock {
                        id: BlockId(0),
                        statements: vec![],
                        terminator: Some(Terminator::Unreachable),
                        span: None,
                        terminator_span: None,
                        unwind: None,
                        handling: None,
                        landing: None,
                        shielded: false,
                        inline: None,
                    }],
                    entry: BlockId(0),
                    captures: Vec::new(),
                    locals: (0..=arity)
                        .map(|index| LocalDecl {
                            name: None,
                            ty: crate::RuntimeTy::Never,
                            is_captured: false,
                            maybe_omitted: index.checked_sub(1).is_some_and(|param| {
                                layout.0.get(param).is_some_and(Option::is_some)
                            }),
                            checked_unknown: false,
                            span: None,
                            scope_span: None,
                        })
                        .collect(),
                }),
                layout,
            ))
        }
    }
}

fn extract_trust_me_bro_text(body: &AstExprBody) -> Option<String> {
    let root = body.root_expr?;
    let baml_compiler2_ast::Expr::Block {
        stmts,
        tail_expr: Some(tail),
        ..
    } = &body.exprs[root]
    else {
        return None;
    };
    if !stmts.is_empty() {
        return None;
    }
    match &body.exprs[*tail] {
        baml_compiler2_ast::Expr::Literal(baml_compiler2_ast::Literal::String(s)) => {
            Some(s.clone())
        }
        baml_compiler2_ast::Expr::Template {
            tag: baml_compiler2_ast::TemplateTag::Default { .. },
            segments,
        } => {
            let mut out = String::new();
            for seg in segments {
                match seg {
                    baml_compiler2_ast::TemplateSegment::Text(t) => out.push_str(t),
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn index_kind_for(ty: &RuntimeTy) -> IndexKind {
    if matches!(ty, RuntimeTy::List(..) | RuntimeTy::Uint8Array) {
        IndexKind::Array
    } else {
        IndexKind::Map
    }
}

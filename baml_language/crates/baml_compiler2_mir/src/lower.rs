use std::{borrow::Cow, collections::HashMap};

use baml_base::Name;
use baml_bcu::mir::{AccessMode, LocalKind, MirBody, RuntimeMir};
use baml_compiler2_borrowck::{
    BorrowLocation, ConstructKind, LendKind, PreCapture, PreLocalMeta, PreMir, PreOperand, PreStmt,
};
use baml_compiler2_hir::loc::DeclRef;
use baml_compiler2_hir_ty::{
    callable::{
        SelfDispatch, callable_display_name, callable_generic_frame, callable_owner_type,
        callable_self_dispatch, lang_class_method, lang_function,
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
    borrow_ctx::{
        PreLambdaMeta, PreMirMeta, call_sig_from_func_ref, call_sig_from_tir_fn, is_copy_tir_type,
        lends_clause_info_from_tir, runtime_ty_is_always_copy, tir_type_may_drop,
        unfold_alias_head_tir,
    },
    builder::MirBuilder,
    inference_provider::{MethodCallee, PathBase, Receiver},
    ir::{
        AggregateKind, AllocHeapOp, BasicBlock, BinOp, BlockId, CallHeapOp, Constant,
        DynamicCallKind, FallibleHeapOp, InPlaceMutAllocHeapOp, IndexKind, InlineHeapOp,
        IntrinsicOp, Landing, Local, LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind,
        MirInternalError, Operand, OperandKind, Place, PureHeapOp, Rvalue, SiteToken, Statement,
        StatementKind, SwitchKey, SyntheticKind, Terminator, TypeTest,
    },
    optimize::{self, contract},
};

type ParentCapMeta = (
    Name,
    BindingId,
    baml_compiler2_ast::CaptureMode,
    Option<Vec<Vec<baml_compiler2_borrowck::PrePathSeg>>>,
    bool,
    Option<Tir2Ty>,
    RuntimeTy,
);

type PreRvalue = baml_bcu::mir::Rvalue<PreMir>;

type RuntimeTy = baml_type::RuntimeTy<DeclName>;
type TyTemplate = baml_type::TyTemplate<DeclName>;
type TyTemplateInterface = baml_type::TyTemplateInterface<DeclName>;
type RealizedTy = baml_type::RealizedTy<DeclName>;

/// What lowering one construct yields: the value, or the internal
/// inconsistency that abandons the whole unit. `?` propagates it straight to
/// the entry point, which answers with the error instead of MIR; the
/// half-built graph it leaves behind (an unterminated block, a lambda's
/// swapped-out builder) is dropped with the context and observed by nothing.
type Lowered<T> = Result<T, MirInternalError>;

enum SwitchKind {
    Integer,
    EnumDiscriminant(DeclName),
    TypeTag,
}

#[derive(Clone, Copy)]
enum SwitchOtherwise {
    Match {
        is_exhaustive: bool,
    },
    /// Catch expression: rethrow unmatched errors with their landing's
    /// context. If `wildcard_skips_panics` is true, a panic passes over the
    /// wildcard body (see [`LoweringContext::emit_catch_wildcard_entry`]).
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
    /// Depth of `active_cleanups` at loop entry (BEP-042). `break`/`continue`
    /// emit `DeferExit` / `ScopeExit` / `StorageDead` down to this depth before jumping.
    cleanup_depth: usize,
}

#[derive(Clone, Copy)]
enum ActivePreCleanup {
    Defer(u32),
    Scope {
        scope_id: u32,
        expr: AstExprId,
        tasks: Local,
    },
    Local(Local),
}

use baml_type::{Ty as Tir2Ty, normalize::TypeContext};

#[salsa::tracked(returns(ref))]
pub fn resolved_aliases_for_package(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageAliases {
    PackageAliases(ResolvedAliases::from_aliases(
        baml_compiler2_hir_ty::interfaces::package_resolved_aliases(db, pkg_id).clone(),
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

/// Literals widened to their bases REGARDLESS of freshness - impl
/// dispatch is by base type (`hir_ty`'s operand-dispatch discipline; a
/// `"x"`-typed receiver IS a string at runtime).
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
    let db = interner.hir_db();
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

/// The template a value is tested against for a type `T` that is not a
/// union: a type carrying the enclosing function's type variables is tested
/// at their realizations in the frame, every other type by its run-time form
/// (an interface or generic class at its arguments, a literal by its value).
/// `None` is a test that fails closed (an unresolvable projection or a
/// slotless type variable). Each arm of a dispatch split over a union is
/// tested by this, and so is every type test of a pattern
/// ([`LoweringContext::emit_type_pattern_test`]): its type-variable road
/// calls it, and its run-time road ends in this function's second step,
/// [`ty_to_pattern_template_from_resolved_ty`], after a union walk and a
/// coarse tag test when the match proves one enough.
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

/// The value of `func` over the frame `templates`: the function itself when
/// the frame is empty, a pooled instantiation when every slot is realized,
/// and otherwise an instantiation made in the running frame.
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

/// `receiver.func` as a bound method over `func`'s whole frame `templates`.
/// The run time reads a frame off a bound value: a class's type arguments,
/// an array's element type, a map's key and value types, a future's value
/// and error types, none for anything else. When that is `func`'s frame
/// (`carried`, the receiver's declared type's, read the same way), the
/// method takes it from the receiver; otherwise the frame is written out.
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

pub(crate) fn resolved_function_value_pre<'db>(
    interner: &mut ModuleInterner<'db>,
    func: FunctionRef<'db>,
    templates: Vec<crate::TyTemplate>,
) -> PreRvalue {
    let func_id = interner.intern_func(func);
    if templates.is_empty() {
        return Rvalue::Use(PreOperand::Constant(Constant::Function(func_id)));
    }
    if templates.iter().all(crate::TyTemplate::is_fully_concrete) {
        let type_args = templates
            .iter()
            .map(|template| {
                crate::RealizedTy::try_from(template)
                    .unwrap_or_else(|error| unreachable!("checked fully concrete: {error}"))
            })
            .collect();
        Rvalue::Use(PreOperand::Constant(Constant::GenericFunction {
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

pub(crate) fn bound_method_pre<'db>(
    interner: &mut ModuleInterner<'db>,
    func: FunctionRef<'db>,
    receiver: PreOperand,
    receiver_ty: Option<&RuntimeTy>,
    mut to_template: impl FnMut(&mut ModuleInterner<'db>, &Tir2Ty) -> crate::TyTemplate,
    templates: Vec<crate::TyTemplate>,
) -> PreRvalue {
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

/// How `string.from` renders a value of a primitive type, which no package
/// can change (E0139).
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

fn qualify_def(
    db: &dyn baml_compiler2_hir::Db,
    def: baml_compiler2_hir::contributions::Definition<'_>,
    name: &Name,
) -> DeclName {
    baml_compiler2_hir_ty::lower::qualify_def(db, def, name)
}

/// An interned interface bound as the plain interface TYPE - the
/// dispatch view MIR's per-param bound map holds.
fn plain_interface_ty(bound: &baml_type::Interface) -> Tir2Ty {
    bound.to_ty()
}

/// `ty` as a template over `generic_layout`'s frame: a type variable becomes
/// its frame slot, a projection stays structured, and every other leaf takes
/// its run-time form, aliases expanded. Fails with the first type variable the
/// frame has no slot for.
fn lower_tir_template<'t>(
    ty: &'t Tir2Ty,
    resolved: &RuntimeLowering<'_>,
    generic_layout: &RuntimeGenericLayout,
) -> Result<TyTemplate, &'t ParamTy> {
    let lower = |ty: &'t Tir2Ty| lower_tir_template(ty, resolved, generic_layout);
    let lower_all = |tys: &'t [Tir2Ty]| tys.iter().map(lower).collect::<Result<Box<[_]>, _>>();
    let lower_bindings = |bindings: &'t [(Name, Tir2Ty)]| {
        bindings
            .iter()
            .map(|(name, ty)| Ok((name.clone(), lower(ty)?)))
            .collect::<Result<Box<[_]>, _>>()
    };
    Ok(match ty {
        // Always a projection template, never a frame slot: associated types
        // are not frame slots (`function_generic_frame`), so `Self.X` stays a
        // structured projection over the `Self` slot and reduces through the
        // resolver at use. Looking `X` up in the layout by NAME would hand a
        // same-named parameter — a generic `Item`, a block-scoped
        // `type X = …` — the implementor's binding.
        Tir2Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => TyTemplate::AssociatedTypeProjection {
            base: Box::new(lower(base)?),
            interface: Box::new(TyTemplateInterface {
                name: interface.name.clone(),
                generics: lower_all(&interface.generics)?,
                associated_types: lower_bindings(&interface.associated_types)?,
            }),
            member: member.clone(),
        },
        Tir2Ty::TypeVar(param) => TyTemplate::TypeArgRef(generic_layout.slot(param).ok_or(param)?),
        Tir2Ty::List(inner) => TyTemplate::list(lower(inner)?),
        Tir2Ty::Map { key, value } => TyTemplate::map(lower(key)?, lower(value)?),
        Tir2Ty::Union(parts) => TyTemplate::Union(lower_all(parts)?),
        Tir2Ty::Tuple(parts) => TyTemplate::Tuple(lower_all(parts)?),
        Tir2Ty::Class(qtn, type_args) => TyTemplate::class(qtn.clone(), lower_all(type_args)?),
        Tir2Ty::Interface(qtn, type_args, associated_bindings) => TyTemplate::interface(
            qtn.clone(),
            lower_all(type_args)?,
            lower_bindings(associated_bindings)?,
        ),
        Tir2Ty::Function {
            kind,
            params,
            ret,
            throws,
            lends,
        } => TyTemplate::Function {
            kind: *kind,
            params: params
                .iter()
                .map(|param| {
                    Ok(baml_type::TyTemplateFunctionParamTy {
                        name: param.name.clone(),
                        ty: lower(&param.ty)?,
                        mode: param.mode,
                        ownership: param.ownership,
                    })
                })
                .collect::<Result<_, _>>()?,
            ret: Box::new(lower(ret)?),
            throws: Box::new(lower(throws)?),
            lends: lends.clone(),
        },
        Tir2Ty::Future(value, error) => {
            TyTemplate::Future(Box::new(lower(value)?), Box::new(lower(error)?))
        }
        // A leaf, or an alias and all it expands to: no type variable in it.
        leaf => TyTemplate::from(
            RealizedTy::try_from(resolved.convert(leaf))
                .unwrap_or_else(|e| unreachable!("a leaf template must be realized: {e}")),
        ),
    })
}

/// The checker → MIR crossing for one package: alias expansion, with every
/// head kept as the declaration's identity. It also renders a head
/// canonically ([`Self::wire`]) for the places that SHOW one — operand
/// metadata, a dump, a message — and for nothing else: no declaration is
/// ever resolved from a rendering.
#[derive(Clone, Copy)]
pub struct RuntimeLowering<'a> {
    pub aliases: &'a ResolvedAliases,
    pub db: &'a dyn baml_compiler2_hir::Db,
    pub lenient: bool,
}

impl<'a> RuntimeLowering<'a> {
    pub fn of(db: &'a dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> Self {
        Self {
            aliases: &resolved_aliases_for_package(db, root).0,
            db,
            lenient: false,
        }
    }

    pub fn convert(&self, ty: &Tir2Ty) -> RuntimeTy {
        if self.lenient && baml_type::contains_error(ty) {
            return RuntimeTy::Unknown;
        }
        self.aliases.convert(ty)
    }

    pub fn wire(&self, decl: &DeclName) -> TypeName {
        Viewpoint::canonical(self.db).wire_head(decl)
    }
}

/// Whether `param` is a synthetic effect parameter, which has no frame slot
/// by ABI and is erased wherever a template needs a slot. Synthetic effect
/// parameters are still told apart by their name, so a block-scoped
/// `type __effect_param_0 = …` — a user binding that always has a slot — is
/// excluded by its identity, not its spelling.
fn is_slotless_effect_param(param: &ParamTy) -> bool {
    !param.is_scoped() && baml_type::is_synthetic_effect_param(param.name())
}

/// `ty` with every [slotless effect parameter](is_slotless_effect_param)
/// `unknown`.
fn erase_slotless_effect_params(ty: &Tir2Ty) -> Tir2Ty {
    baml_type_runtime::erase_typevars_matching(ty, &is_slotless_effect_param)
}

pub fn tir2_to_template(
    ty: &Tir2Ty,
    resolved: &RuntimeLowering<'_>,
    generic_params: &[ParamTy],
) -> TyTemplate {
    let ty = erase_slotless_effect_params(ty);
    let generic_layout = RuntimeGenericLayout::new(generic_params);
    lower_tir_template(&ty, resolved, &generic_layout)
        .unwrap_or_else(|param| unreachable!("type variable not found in type args: {param}"))
}

/// Lower a realized interface **constraint** to its template form: each generic
/// argument and associated binding lowered individually, so an argument that is an
/// enclosing generic becomes a `TypeArgRef` and reaches the runtime resolver
/// realized against the caller's frame.
///
/// Deliberately not `tir2_to_template` over a `Ty::Interface`. That lowers the
/// interface as a *type*, and yields two different shapes for one meaning — a
/// `TyTemplate::Interface` when some argument is symbolic, a `Concrete` leaf when
/// none is. A dispatch site names the interface it resolves *through*, which is a
/// constraint, not an existential; carrying it as one gives a single shape and
/// makes a non-interface in that position unrepresentable.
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

/// Whether every value of `ty` is a raw `int` — the precondition an integer
/// `Switch` reads its discriminant under.
///
/// Int literals count: they are singleton subsets of `int`, so a switch over
/// `1 | 2 | 3` needs no guard. A `bigint` or `float` does not, however close
/// its values look in source — they are disjoint concrete types with their own
/// runtime representations (`TYPE_SYSTEM.md` "Concrete Types").
fn runtime_ty_is_int_only(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int => true,
        RuntimeTy::Literal(baml_type::Literal::Int(_), _) => true,
        RuntimeTy::Union(members) => members.iter().all(runtime_ty_is_int_only),
        _ => false,
    }
}

/// Whether every value admitted by `ty` has an enum discriminant belonging to
/// `enum_name`. Nullable and mixed-enum scrutinees must use the comparison
/// chain so non-matching values can reach a wildcard arm.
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
    lower_tir_template(ty, resolved, &generic_layout).ok()
}

/// Convert an already-resolved `baml_type::RuntimeTy` into a complete
/// [`TyTemplate`], or `None` when any position is unresolvable.
///
/// This is used for `IsType` pattern-matching where the pattern type comes
/// through `convert_tir_ty_for_runtime`, which keeps type variables faithful —
/// so a pattern like `(int) -> T` still carries `T` by name here.
///
/// FIXME(typevar-templates): a residual `TypeVar`/projection yields `None` —
/// validated here at construction, and emitted as a fail-closed branch by
/// `emit_pattern_template_test` — rather than being erased to a type. This
/// conversion has no frame context, so even a frame-resolvable type variable
/// is unresolvable *here*. No known TIR path still delivers one: every
/// type-variable-carrying pattern (including `Self`, which interface-owned
/// bodies carry at frame slot 0) routes through `tir2_to_pattern_template`
/// instead. Once that is verified across every body kind, collapse this into
/// the infallible realized conversion.
pub(crate) fn ty_to_pattern_template_from_resolved_ty(ty: &RuntimeTy) -> Option<TyTemplate> {
    RealizedTy::try_from(ty.clone()).ok().map(TyTemplate::from)
}

struct MatchScrutinee {
    /// The local the match evaluated its scrutinee into, then each snapshot a
    /// narrowing arm (`let x: T`) copies it into and tests in its place.
    locals: Vec<Local>,
    ty: RuntimeTy,
    /// Original owning scrutinee local (before any guard snapshot copy).
    orig_scrutinee: Local,
    /// True when the match header is `match (own ...)`.
    scrutinee_is_own: bool,
    /// True when the match header is `match (borrow mut ...)` or any arm binds `borrow mut`.
    scrutinee_is_mut: bool,
}

impl MatchScrutinee {
    fn new(local: Local, ty: RuntimeTy, scrutinee_is_own: bool, scrutinee_is_mut: bool) -> Self {
        Self {
            locals: vec![local],
            ty,
            orig_scrutinee: local,
            scrutinee_is_own,
            scrutinee_is_mut,
        }
    }

    fn orig_for(&self, local: Local) -> Option<Local> {
        self.locals.contains(&local).then_some(self.orig_scrutinee)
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

/// A scrutinee member is *opaque* for a coarse-tag soundness proof when it could
/// dynamically resolve to a container or class instantiation its static type
/// does not reveal — a type alias (`json` keeps its `json[]`/`map` arms hidden
/// behind an opaque leaf), a type variable, `unknown`, an interface (a container
/// or class may implement it), or an associated projection. A coarse
/// type-tag test can never be *proven* equivalent to the structural test against
/// such a member, so a tag-sufficiency proof must fail closed on it and emit the
/// element/arg-precise structural test instead.
///
/// Exhaustive on purpose: a new `RuntimeTy` variant must force a deliberate
/// classification here rather than silently defaulting to "safe".
fn member_is_opaque_for_tag_proof(m: &RuntimeTy) -> bool {
    match m {
        RuntimeTy::TypeAlias(..)
        | RuntimeTy::TypeVar(..)
        | RuntimeTy::Unknown
        | RuntimeTy::AssociatedTypeProjection { .. }
        | RuntimeTy::Interface(..) => true,
        // A union should have been flattened before this check; recurse
        // defensively so a nested one can't smuggle an opaque member past it.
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

/// A parametric shape whose every instantiation collapses onto one coarse type
/// tag. Two arms at different instantiations therefore dedup onto the same
/// jump-table slot, and the first swallows the rest — the conflation
/// [`parametric_arm_tag_sufficient`] has to rule out. Values of *different*
/// shapes carry different tags and can never collide.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TagConflatedShape {
    List,
    Map,
    /// A `Future<T, E>`: every instantiation is `FUTURE`-tagged, and a spawned
    /// future carries the `<T, E>` its spawn site was typed at, so the tag alone
    /// no longer pins which arm a value belongs to.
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

/// Whether a coarse `LIST`/`MAP`/`FUTURE` type-tag test for the parametric arm
/// `arm` is a *provably sound* substitute for the argument-discriminating
/// structural test, for values of the scrutinee's resolved static type
/// `scrutinee`.
///
/// Generic-argument positions are invariant (`TYPE_SYSTEM.md` "Variance"): `int[]`,
/// `string[]`, and `json[]` are mutually unrelated types, as are
/// `Future<int, never>` and `Future<string, never>`. So the coarse "any list" /
/// "any map" / "any future" tag is sound only when no value the scrutinee admits
/// could carry that tag with different type arguments than the arm. That holds
/// when every same-shape member of the scrutinee shares the arm's constructor
/// identity, and every other member carries a tag that provably can't be the
/// arm's — a different parametric shape or a concrete leaf.
///
/// We **fail closed**: an opaque member (see [`member_is_opaque_for_tag_proof`])
/// could hide an instantiation with differing arguments, so it blocks the proof
/// and routes the arm through the structural matcher. In particular a `json`
/// scrutinee (an opaque alias leaf) no longer makes an element-specific `int[]`
/// arm "tag-sufficient" — that was fail-*open* covariance, matching any array.
///
/// Returns `false` for a non-parametric `arm` (the caller only asks about one).
fn parametric_arm_tag_sufficient(arm: &RuntimeTy, scrutinee: &RuntimeTy) -> bool {
    let Some(arm_shape) = tag_conflated_shape(arm) else {
        return false;
    };
    let members = scrutinee.union_members();
    members.iter().all(|m| match tag_conflated_shape(m) {
        Some(shape) if shape == arm_shape => *m == arm,
        Some(_) => true,
        None => !member_is_opaque_for_tag_proof(m),
    })
}

fn switch_member_tag_sufficient(member: &RuntimeTy, scrutinee: Option<&RuntimeTy>) -> bool {
    match member {
        RuntimeTy::List(..) | RuntimeTy::Map { .. } | RuntimeTy::Future(..) => {
            scrutinee.is_some_and(|scrutinee| parametric_arm_tag_sufficient(member, scrutinee))
        }
        // Every enum collapses onto the single shared `ENUM` type tag, so the
        // jump table can key an enum-type arm only when no *other* enum type
        // reaches this match — otherwise two enum arms dedup onto that one tag
        // and the first swallows the rest. When several enum types coexist the
        // arm falls to the precise chain, which dispatches on enum-pointer
        // identity (`is Color` compares the value's enum object).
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
        // A specific variant type (`Color.Red`) needs variant-level discrimination
        // the shared `ENUM` tag can't express, so always take the precise chain.
        RuntimeTy::EnumVariant(..) => false,
        RuntimeTy::Tuple(..) => false,
        RuntimeTy::Class(name, args) => {
            if args.is_empty() {
                return true;
            }
            let Some(scrutinee) = scrutinee else {
                return false;
            };
            let flat = scrutinee.union_members();
            flat.iter().all(|m| match m {
                RuntimeTy::Class(m_name, _) if m_name == name => *m == member,
                RuntimeTy::Class(..) => true,
                _ => !member_is_opaque_for_tag_proof(m),
            })
        }
        _ => true,
    }
}

/// The enum type name of an enum-shaped type. A bare enum (`Color`) and any of
/// its variants (`Color.Red`) collapse onto the same shared `ENUM` type tag, so
/// both count as "an enum of this type" for the tag-collision check in
/// [`switch_member_tag_sufficient`].
fn enum_type_name(ty: &RuntimeTy) -> Option<&DeclName> {
    match ty {
        RuntimeTy::Enum(name) | RuntimeTy::EnumVariant(name, _) => Some(name),
        _ => None,
    }
}

use baml_compiler2_hir::{contributions::Definition, file_package::file_package};

/// The name a definition links and displays as: `pkg.ns.name` for a free
/// item, `pkg.ns.Class.name` for a class-inherent method, and — for an
/// interface-machinery body — `pkg.ns.<display owner>.name`, where the
/// display owner is the interface's bare name for a default body and the
/// synthesized `<(target as iface)>` segment for an impl-provided one.
///
/// A canonical rendering, never an identity: MIR carries declarations and
/// refs, and emit renders this exactly where a declaration is SHOWN —
/// operand metadata, dumps, messages. The package segment is the package's
/// display label ([`Viewpoint::display_package`]).
pub fn definition_display_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    def: Definition<'db>,
) -> String {
    use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
    let pkg_info = file_package(db, def.file(db));
    // An impl-provided body is no item of a namespace: it is identified by
    // the implements relation, so its spelling is the package label and the
    // `<(target as iface)>.m` tail alone — the runtime's `Function::name`.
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
    db: &'db dyn baml_compiler2_hir::Db,
    global: baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>,
) -> String {
    match global {
        DeclRef::Source(binding) => definition_display_name(db, Definition::Let(binding)),
        DeclRef::External(binding) => head_display_name(db, binding.head(db)),
    }
}

/// The owner-qualified tail of a declaration's display name — everything after
/// the package and namespace segments: `f` for a free function, `Class.m`
/// for a class-inherent method, `Interface.m` for an interface's default
/// body, `<(target as iface)>.m` for an impl-provided one, and the bare name
/// for every other item. This is the ONE spelling of a declaration's tail:
/// [`definition_display_name`] prefixes it, and a nested synthetic function
/// (`<lambda(owner, i)>`) names its owner by it, so the two cannot drift.
pub(crate) fn definition_short_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    def: Definition<'db>,
) -> String {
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
            // NOTE: a REQUIRED method has a valid NAME (change-propagation
            // and display renderers spell every declaration through
            // here) but resolves to no slot or object — only
            // default-BODIED methods are compiled. Callee positions gate
            // on `function_has_body` before naming one (the `default.`
            // bypass and default-adoption do); emit's slot resolution
            // panics loudly on any that slips through.
            format!(
                "{}.{}",
                interface_data(db, iface_loc).name.as_str(),
                name.as_str()
            )
        }
        Some(MethodOwner::Impl(impl_loc)) => {
            // The identity is the DECLARATION (an opaque session id);
            // only the DISPLAY segment is synthesized (the lambda
            // convention), spelled with the language's own qualification
            // syntax: `<(target as iface)>` — both halves resolved and
            // spelled from the body's own package by edge path (`root.X`,
            // `edge.ns.X`), exactly as the runtime renders the body's
            // key; generic and interface arguments appear in the
            // spelling, associated-type pins do NOT (members of the impl,
            // outputs of the match); the impl's own type variables render
            // as frame indices (`#0`).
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
    db: &'db dyn baml_compiler2_hir::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> String {
    let head = baml_compiler2_hir_ty::impls::lower_impl_head(db, impl_loc);
    let iface_ty = head
        .interface
        .map_or_else(baml_type::Ty::error, |interface| {
            baml_type::Ty::Interface(interface.name, interface.generics, Box::default())
        });
    impl_segment(
        db,
        file_package(db, impl_loc.file(db)).root,
        &head.for_ty,
        &iface_ty,
        &baml_compiler2_hir_ty::lower::impl_frame(db, impl_loc),
    )
}

fn impl_segment(
    db: &dyn baml_compiler2_hir::Db,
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

/// Heads spelled from an impl body's own package: its own declarations by
/// the package's display label (`user.ns.X`, the label the loaded function's
/// name is prefixed with), a dependency's by the edges that reach it
/// (`edge.ns.X`) — which is how the runtime renders the body's key
/// (`PathName`), so MIR's display of the body and the loaded function's name
/// are one spelling.
struct BodyPackageSpelling<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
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

/// The NATIVE KEY for a builtin body: the dot-free
/// `{iface as written}$for${target as written}` scheme, with a written
/// `root.` spelled as the package ([`baml_base::native_key_spelling`]). This
/// is a KEY, not a name — `Function.name` renders the canonical
/// `<(target as iface)>` display form ([`definition_display_name`]).
pub fn native_key_for<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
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

pub fn is_io_function<'db>(db: &'db dyn baml_compiler2_hir::Db, func: FunctionRef<'db>) -> bool {
    let DeclRef::Source(func_loc) = func else {
        return false;
    };
    matches!(
        baml_compiler2_hir::body::function_body(db, func_loc),
        FunctionBody::Builtin(baml_compiler2_ast::BuiltinKind::Io)
    )
}

pub fn package_name_token(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> String {
    root.claim(db)
        .identity
        .name
        .unwrap_or_else(|| Viewpoint::canonical(db).display_package(root).into_owned())
}

/// The name a callable links as, wherever it is declared: a source
/// declaration by [`definition_display_name`]; a served package's row by its
/// ADDRESS, which is its dispatch slot (a blob cannot point a consumer's
/// call at another package's symbol).
pub fn function_display_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> String {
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
                ExternRowAddr::DefaultImplProvided { interface, method } => dotted_name(
                    &viewpoint.display_label(interface.root()),
                    interface.namespace(),
                    &[interface.name().as_str(), "$default_impl", method.as_str()],
                ),
            }
        }
    }
}

fn head_display_name(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> String {
    dotted_name(
        &Viewpoint::canonical(db).display_label(head.root()),
        head.namespace(),
        &[head.name().as_str()],
    )
}

pub fn class_display_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
) -> String {
    match class {
        DeclRef::Source(class_loc) => definition_display_name(db, Definition::Class(class_loc)),
        DeclRef::External(class_loc) => head_display_name(db, class_loc.head(db)),
    }
}

pub fn enum_display_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_ref: EnumRef<'db>,
) -> String {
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
    db: &'db dyn baml_compiler2_hir::Db,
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
    Literal as AstLiteral, LoopOrigin, MapExprMember as AstMapMember,
    ObjectExprMember as AstObjectMember, PatId as AstPatId, Pattern as AstPattern, Stmt as AstStmt,
    StmtId as AstStmtId, TypeExpr as AstTypeExpr, TypeExprKind as AstTypeExprKind,
    UnaryOp as AstUnaryOp,
};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody, let_body},
    file_semantic_index,
    loc::{FunctionLoc, LetLoc},
    package::{is_precompiled_stdlib, lang_roots},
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

/// What a member name means in an interface view: the single answer every
/// interface-member road asks for, resolved by one walk of the view and its
/// `requires` closure.
///
/// This is the whole state space, so the three cases a road must distinguish
/// cannot drift apart into separate probes that disagree:
///
/// - [`Self::Method`] — dispatchable, not readable as a field.
/// - [`Self::Field`] — NOT dispatchable, whatever the field's type. A
///   function-typed field is READ through the virtual-field view and the
///   value called indirectly; keying dispatch on a field name yields a
///   `virtual_call` that runtime resolution (`rule_method_impl`: provided
///   rows, then the interface's `default_fn`) can never resolve.
/// - [`Self::Undeclared`] — nothing in the closure declares the name. This is
///   NOT proof it is absent: an interface this compilation cannot enumerate
///   (an unreadable dependency) lands here too, so roads treat it as
///   "unknown" and keep their permissive behavior rather than declining.
#[derive(Clone, Debug)]
enum InterfaceMember {
    Method,
    Field {
        declaring: InterfaceTypeView,
        index: u32,
    },
    Undeclared,
}

struct InterfaceMethodShape {
    /// The declared index of the method's one required `Self`-typed
    /// parameter ([`SelfDispatch::OnParam`]), the `self` receiver being one
    /// such parameter at `0` — the value argument the VM derives `Self`
    /// from. The checker admits an erased `Self` only for these, so every
    /// other shape reaches lowering with a concrete `Self` and takes the
    /// type-keyed road.
    dispatch_param: Option<usize>,
    interface_generics: usize,
    /// Frame index where the method's OWN generics start:
    /// `1 (Self) + interface generics`, clamped to the frame length
    /// (associated types are not frame slots).
    own_start: usize,
    frame_len: usize,
}

struct VirtualFieldTarget {
    /// Original place for borrow checking (enforces `AccessMode::BorrowMut` writability and loans).
    receiver_place: Place,
    /// Local holding the unwrapped receiver value (for `emit_virtual_field_access`).
    receiver: Local,
    /// When the receiver is a `SlotRef`-backed binding, `(loaded_local, raw_place)` for two-phase
    /// `BeginBorrow(BorrowMut)` emitted right before `VirtualFieldStore` (after RHS evaluation).
    slot_ref_mut_borrow: Option<(Local, Place, AstExprId)>,
    field: Name,
    /// The interface that *declares* `field`, realized at the receiver — never the
    /// child interface a `requires` closure was entered through.
    iface: TyTemplateInterface,
    field_index: u32,
}

/// The internal error for a `?.member` assignment target with no enclosing
/// optional chain to exit to.
const OPTIONAL_MEMBER_OUTSIDE_CHAIN: &str =
    "an optional member access in assignment position outside an optional chain";

struct FieldSlot {
    index: usize,
    ty: RuntimeTy,
    generic: bool,
}

/// All package-invariant data needed to construct a [`LoweringContext`]: the
/// resolved type-alias environment.
///
/// `LoweringContext::new` runs once per function, but every function in a
/// package sees the *same* environment; computing it once in the
/// [`package_lowering_data`] Salsa query lets each `LoweringContext` borrow
/// it. Class and enum LAYOUT is not here: it is a property of the
/// declaration, read by identity through `hir_ty::layout` wherever a slot is
/// needed.
#[derive(Clone, PartialEq, Eq, Default)]
struct PackageLoweringData {
    resolved_aliases: ResolvedAliases,
}

#[salsa::tracked(returns(ref))]
fn package_lowering_data(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageLoweringData {
    PackageLoweringData {
        resolved_aliases: resolved_aliases_for_package(db, pkg_id).0.clone(),
    }
}

type PatMetadataKey = (MetadataScope, AstPatId);

/// Ordinals of the synthetic functions lowered under one top-level body,
/// per [`SyntheticKind`]: the `i` in `<lambda(owner, i)>`. Counted across the
/// whole body — a lambda nested in a lambda takes the next ordinal, not a
/// fresh count — so every synthetic function of a body has a distinct
/// identity.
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

/// Everything lowering keeps about one MIR body besides its builder. Locals
/// and blocks are numbered per body, so none of this means anything in another
/// one: a closure body starts from [`BodyState::new`], and its parent's state
/// is put back whole when it ends.
#[allow(clippy::struct_excessive_bools)]
struct BodyState {
    /// The local holding each HIR binding the body being lowered declares.
    /// Written only by `record_binding`; `verify_bindings_recorded` checks
    /// at build time that no binding was left out.
    binding_locals: HashMap<BindingId, Local>,
    loop_context: Option<LoopContext>,
    /// The locals of the handler arms being lowered that hold a caught error
    /// (the landing's error local, or a captured binding's own copy), each
    /// with its landing's context local: `throw` of one is a rethrow that
    /// carries that context. A lambda body starts with none, since its locals
    /// are its own.
    catch_rethrow_locals: Vec<(Local, Local)>,
    exit_block: BlockId,
    /// The value the enclosing `match` is scrutinizing, set for the duration of
    /// its arm lowering (save/restored across nested matches). A container
    /// arm's runtime type test consults this — guarded on the tested local
    /// holding the scrutinee — to decide whether a coarse `LIST`/`MAP` tag
    /// suffices in place of a structural element check (see
    /// [`parametric_arm_tag_sufficient`]). `None` outside a match, and the local
    /// guard keeps `is` / standalone tests element-precise even inside one. A
    /// closure body starts with `None`, since its locals are its own.
    match_scrutinee: Option<MatchScrutinee>,
    /// Stable values read while testing patterns, keyed by pattern identity.
    /// Binding lowering reuses these exact values instead of rereading mutable
    /// captured cells or object fields after a successful test.
    tested_pattern_values: HashMap<PatMetadataKey, Local>,
    evaluated: HashMap<ExprMetadataKey, Local>,
    atomic_pattern_test: bool,
    /// Whether the value under test is the one a `catch` caught. It may be a
    /// panic its declared type does not name, so that type proves nothing.
    testing_caught_error: bool,
    /// The `FileScopeId` of the expression body currently being lowered.
    /// Updated when descending into lambda bodies (Phase 3+).
    current_scope: FileScopeId,
    /// Metadata namespace for the expression arena currently being lowered.
    current_metadata_scope: MetadataScope,
    /// Stack of active `defer` / `scope` / local `StorageDead` cleanups parallel to lexical scopes.
    active_cleanups: Vec<ActivePreCleanup>,
    /// True when lowering an expression in a view context (`borrow x = ...`,
    /// `lend ...`, `if borrow ...`, borrowed call arg, or nested inside a view literal).
    expecting_view: bool,
    /// True when lowering a path/place whose `SlotRef` root needs mutable access (`BorrowMut`).
    slot_ref_load_mut: bool,
    /// True during two-phase `mut self` multi-segment receiver lowering where `deferred_recv_mut_borrow`
    /// will emit the single exact `BeginBorrow(BorrowMut)` on `recv_local` after args are evaluated.
    skip_slot_ref_begin_borrow: bool,
    /// True when lowering a direct lambda argument to a non-escaping `Look` `once` parameter.
    in_non_escaping_once_arg: bool,
    /// Locals initialized from a bound method whose `self` is `own`/`last` (`Once`) or `mut` (`Mut`).
    bound_method_kinds: FxHashMap<Local, baml_type::ClosureKind>,
    /// Capture map for the current lambda body.
    capture_indices: Option<HashMap<BindingId, usize>>,
    /// Exact ordered list of captures declared on the current lambda's `MirBuilder`.
    capture_order: Vec<BindingId>,
    /// Stack of null-exit blocks for active `OptionalChain` scopes.
    chain_null_exits: Vec<BlockId>,
    /// Bindings backed by a `SlotRefObject` (`MutSlotIndirect`), mapped to the
    /// underlying value's `RuntimeTy`. Their local in `binding_locals` holds the `SlotRef` (`Unknown`).
    slot_ref_bindings: HashMap<BindingId, RuntimeTy>,
    /// `Some(ret_mut)` when lowering a function/lambda with a `lends` clause.
    lends_ret_mut: Option<bool>,
    /// Bindings in this body that require a `Cell` (`is_captured = true`) for `SlotRefNewCell`.
    extra_cell_bindings: FxHashSet<BindingId>,
    /// Captured bindings in the current lambda whose cell holds a `SlotRefObject`.
    capture_slot_refs: FxHashMap<usize, RuntimeTy>,
    /// When `Some(call_expr)`, a `lends mut` call at `call_expr` records its raw `SlotRef` local
    /// in `pending_raw_slot_ref` instead of immediately dereferencing via `SlotRefLoad`.
    expecting_raw_slot_ref: Option<AstExprId>,
    pending_raw_slot_ref: Option<Local>,
    /// True while lowering `baml._drop_dynamic` itself.
    suppress_owned_drops: bool,
    /// Parameters of this function/lambda (or captured from enclosing scopes) that are borrowed
    /// (`ParamOwnership::Look` or `ParamOwnership::Mut`), used by `reflect.is_owned`.
    borrowed_params: FxHashSet<BindingId>,
    /// Per-local monotonically increasing declaration sequence counter.
    next_decl_seq: u32,
    /// Current lexical block nesting depth (0 = function top level, incremented on block/scope entry).
    scope_depth: u32,
    /// Monotonic ID generator for `PreStmt::DeferRegister`.
    next_defer_id: u32,
    /// Monotonic ID generator for `PreStmt::ScopeEnter`.
    next_scope_id: u32,
}

impl BodyState {
    fn new(current_scope: FileScopeId, current_metadata_scope: MetadataScope) -> Self {
        BodyState {
            binding_locals: HashMap::new(),
            loop_context: None,
            catch_rethrow_locals: Vec::new(),
            exit_block: BlockId(0),
            match_scrutinee: None,
            tested_pattern_values: HashMap::new(),
            evaluated: HashMap::new(),
            atomic_pattern_test: false,
            testing_caught_error: false,
            current_scope,
            current_metadata_scope,
            active_cleanups: Vec::new(),
            expecting_view: false,
            slot_ref_load_mut: false,
            skip_slot_ref_begin_borrow: false,
            in_non_escaping_once_arg: false,
            bound_method_kinds: FxHashMap::default(),
            capture_indices: None,
            capture_order: Vec::new(),
            chain_null_exits: Vec::new(),
            slot_ref_bindings: HashMap::new(),
            lends_ret_mut: None,
            extra_cell_bindings: FxHashSet::default(),
            capture_slot_refs: FxHashMap::default(),
            expecting_raw_slot_ref: None,
            pending_raw_slot_ref: None,
            suppress_owned_drops: false,
            borrowed_params: FxHashSet::default(),
            next_decl_seq: 0,
            scope_depth: 0,
            next_defer_id: 1,
            next_scope_id: 1,
        }
    }
}

/// The type facts of the owner being lowered, with the types converted for the
/// runtime under them. Only [`BodyFacts::add_bounds`] changes the facts, and it
/// drops those types.
struct BodyFacts<'db> {
    facts: baml_compiler2_hir_ty::facts::Facts<'db>,
    /// What [`LoweringContext::convert_tir_ty_for_runtime`] has answered.
    runtime_types: std::cell::RefCell<FxHashMap<Tir2Ty, RuntimeTy>>,
}

impl BodyFacts<'_> {
    fn add_bounds(&mut self, param: ParamTy, bounds: Vec<baml_type::Interface>) {
        self.facts.add_bounds(param, bounds);
        self.runtime_types.get_mut().clear();
    }
}

impl<'db> std::ops::Deref for BodyFacts<'db> {
    type Target = baml_compiler2_hir_ty::facts::Facts<'db>;

    fn deref(&self) -> &Self::Target {
        &self.facts
    }
}

struct ClosureBody {
    scope: FileScopeId,
    parent_builder: MirBuilder<PreMir>,
    parent: BodyState,
    parent_meta: PreMirMeta,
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
    db: &'db dyn baml_compiler2_hir::Db,
    interner: &'a mut ModuleInterner<'db>,
    builder: MirBuilder<PreMir>,
    /// Pure MIR-level metadata for Stage 2 (`BorrowCheckCtx`) and Stage 3 (`elaborate_drops`).
    meta: PreMirMeta,
    /// The rest of what belongs to the body `builder` builds.
    state: BodyState,
    /// The declared type of each binding given a local so far, kept across
    /// lambda bodies (unlike `binding_locals`).
    binding_types: HashMap<BindingId, RuntimeTy>,
    /// Semantic TIR type of each binding given a local so far (for `PreMirMeta.local_tir_tys`).
    binding_tir_types: HashMap<BindingId, Tir2Ty>,
    /// The `self` parameter of the method being lowered, for `default.<member>` roots.
    self_binding: Option<BindingId>,
    tables: crate::inference_provider::InferenceTables<'db>,
    /// When true, `self.inference()` selects `self.tables.parameter_defaults()` instead of `body()`.
    use_defaults_inference: bool,
    facts: BodyFacts<'db>,

    body: Cow<'a, AstExprBody>,
    source_map: Option<&'db AstSourceMap>,
    file: baml_base::SourceFile,
    func_loc: Option<FunctionLoc<'db>>,
    let_loc: Option<LetLoc<'db>>,
    scope_func_name: Option<Name>,
    is_inline_lowering: bool,
    /// True when building `MirBody<PreMir>` solely for `check_body_borrows` (tolerates TIR errors).
    lenient_for_borrowck: bool,

    resolved_aliases: &'db ResolvedAliases,

    synthetic_ordinals: SyntheticOrdinals,

    scoped_type_binding_params: Vec<ParamTy>,

    tagged_body_param_bindings: HashMap<Name, BindingId>,

    opt: crate::OptLevel,
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn inference(&self) -> &crate::inference_provider::InferenceResult<'db> {
        if self.use_defaults_inference {
            self.tables
                .parameter_defaults()
                .unwrap_or_else(|| self.tables.body())
        } else {
            self.tables.body()
        }
    }

    fn place_ty_pre(&self, place: &Place) -> Option<RuntimeTy> {
        crate::dispatch::place_ty_hir(
            self.db,
            self.file.source_root(self.db),
            &|ty| self.interner.resolve_runtime_ty_hir(ty),
            self.builder.declared(),
            place,
        )
    }

    fn alloc_decl_seq(&mut self) -> u32 {
        let seq = self.state.next_decl_seq;
        self.state.next_decl_seq += 1;
        seq
    }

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
            .resolve_runtime_ty_hir(&self.builder.local_ty(local))
    }

    fn make_temp_meta(&mut self, ty: &RuntimeTy, kind: LocalKind) -> PreLocalMeta {
        let tir = Tir2Ty::from(ty);
        let is_copy = is_copy_tir_type(self.db, &tir);
        let may_drop = !self.state.suppress_owned_drops && tir_type_may_drop(self.db, &tir);
        let seq = self.alloc_decl_seq();
        let mut meta = PreLocalMeta::temp(kind, seq, is_copy, may_drop);
        meta.scope_depth = self.state.scope_depth;
        meta
    }

    #[expect(clippy::needless_pass_by_value)]
    fn temp(&mut self, ty: RuntimeTy) -> Local {
        let meta = self.make_temp_meta(&ty, LocalKind::Own);
        let tir = Tir2Ty::from(&ty);
        let bcu_ty = self.intern_ty(&ty);
        let local = self.builder.declare_pre_local(None, bcu_ty, meta);
        self.meta.set_local_tir_ty(local, Some(tir));
        local
    }

    fn checked_temp(&mut self, ty: RuntimeTy) -> Local {
        let local = self.temp(ty);
        self.builder.record_checked_unknown(local);
        local
    }

    #[allow(clippy::needless_pass_by_value)]
    fn declare_pre_binding(
        &mut self,
        name: Option<Name>,
        ty: RuntimeTy,
        tir_ty: Option<Tir2Ty>,
        kind: LocalKind,
        captured: bool,
        decl_loc: Option<BorrowLocation>,
    ) -> Local {
        let eff_tir = tir_ty.unwrap_or_else(|| Tir2Ty::from(&ty));
        let is_copy = is_copy_tir_type(self.db, &eff_tir);
        let may_drop = !self.state.suppress_owned_drops && tir_type_may_drop(self.db, &eff_tir);
        let seq = self.alloc_decl_seq();
        let meta = PreLocalMeta::binding(kind, seq, is_copy, may_drop, self.state.scope_depth);
        let bcu_ty = self.intern_ty(&ty);
        let local = if captured {
            self.builder.declare_pre_captured_local(name, bcu_ty, meta)
        } else {
            self.builder.declare_pre_local(name, bcu_ty, meta)
        };
        self.builder.record_checked_unknown(local);
        self.meta.set_local_tir_ty(local, Some(eff_tir));
        self.state
            .active_cleanups
            .push(ActivePreCleanup::Local(local));
        self.builder
            .push_pre_stmt(PreStmt::InitLocal { local }, decl_loc);
        local
    }

    #[expect(clippy::needless_pass_by_value)]
    fn declare_local(&mut self, name: Option<Name>, ty: RuntimeTy) -> Local {
        let tir = Tir2Ty::from(&ty);
        let is_copy = is_copy_tir_type(self.db, &tir);
        let may_drop = !self.state.suppress_owned_drops && tir_type_may_drop(self.db, &tir);
        let seq = self.alloc_decl_seq();
        let meta = if name.is_some() {
            PreLocalMeta::binding(
                LocalKind::Own,
                seq,
                is_copy,
                may_drop,
                self.state.scope_depth,
            )
        } else {
            PreLocalMeta::temp(LocalKind::Own, seq, is_copy, may_drop)
        };
        let bcu_ty = self.intern_ty(&ty);
        let local = self.builder.declare_pre_local(name, bcu_ty, meta);
        self.meta.set_local_tir_ty(local, Some(tir));
        local
    }

    #[expect(clippy::needless_pass_by_value)]
    fn declare_captured_local(&mut self, name: Option<Name>, ty: RuntimeTy) -> Local {
        let tir = Tir2Ty::from(&ty);
        let is_copy = is_copy_tir_type(self.db, &tir);
        let may_drop = !self.state.suppress_owned_drops && tir_type_may_drop(self.db, &tir);
        let seq = self.alloc_decl_seq();
        let meta = PreLocalMeta::binding(
            LocalKind::Own,
            seq,
            is_copy,
            may_drop,
            self.state.scope_depth,
        );
        let bcu_ty = self.intern_ty(&ty);
        let local = self.builder.declare_pre_captured_local(name, bcu_ty, meta);
        self.meta.set_local_tir_ty(local, Some(tir));
        local
    }

    #[expect(clippy::needless_pass_by_value)]
    fn declare_maybe_omitted(
        &mut self,
        ty: RuntimeTy,
        tir_ty: &Tir2Ty,
        ownership: baml_type::ParamOwnership,
    ) -> Local {
        let is_copy = is_copy_tir_type(self.db, tir_ty);
        let may_drop = !self.state.suppress_owned_drops && tir_type_may_drop(self.db, tir_ty);
        let kind = match ownership {
            baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last => LocalKind::Own,
            baml_type::ParamOwnership::Mut => LocalKind::BorrowMut,
            baml_type::ParamOwnership::Look => LocalKind::Borrow,
        };
        let seq = self.alloc_decl_seq();
        let mut meta = PreLocalMeta::param(kind, seq, is_copy, may_drop);
        meta.is_last_self = ownership == baml_type::ParamOwnership::Last;
        if ownership == baml_type::ParamOwnership::Look
            && matches!(
                unfold_alias_head_tir(self.db, tir_ty),
                Tir2Ty::Function {
                    kind: baml_type::ClosureKind::Once,
                    ..
                }
            )
        {
            meta.is_non_escaping_once = true;
        }
        let bcu_ty = self.intern_ty(&ty);
        let local = self.builder.declare_pre_maybe_omitted(bcu_ty, meta);
        self.meta.set_local_tir_ty(local, Some(tir_ty.clone()));
        local
    }

    fn runtime(&self) -> RuntimeLowering<'db> {
        RuntimeLowering {
            aliases: self.resolved_aliases,
            db: self.db,
            lenient: self.lenient_for_borrowck,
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

    /// Project `slot` out of `base` for a field chain that goes on past it:
    /// the projected place when the class declares the slot as `ty`, the
    /// type of this read, else a temp of `ty` holding a copy of it. A slot
    /// declared through a type parameter (`value: T`), or one the checker
    /// narrowed along the path (`x.inner` after `x.inner is Inner`), is
    /// declared otherwise, and what projects from it next must see a local
    /// of the type it relies on.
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

    /// Lower a loop through `(collection as baml.iter.Iterable)`: the checker
    /// typed the element as that projection's `Item` and proved the collection
    /// iterable, so the projections are all lowering needs to know of it.
    fn lower_iterable_for_loop(
        &mut self,
        stmt_id: AstStmtId,
        ownership: baml_compiler2_ast::BindingOwnership,
        binding: AstPatId,
        collection: AstExprId,
        body: AstExprId,
    ) -> Lowered<()> {
        let coll_ty = self.expr_ty(collection)?;
        let coll_unfolded = self
            .unfold_index_receiver(&coll_ty, &mut Vec::new())
            .strip_null();
        let is_builtin_container_iter =
            matches!(coll_unfolded, RuntimeTy::List(_) | RuntimeTy::Map { .. });
        let iter_owns_binding = ownership == baml_compiler2_ast::BindingOwnership::Own;
        let loop_cleanup_depth = self.state.active_cleanups.len();
        self.state.scope_depth += 1;

        let coll_is_place = self.expr_resolves_to_place(collection);
        let borrow_builtin_coll = !iter_owns_binding && coll_is_place;
        let iter_borrows_mut = ownership == baml_compiler2_ast::BindingOwnership::BorrowMut
            || (!iter_owns_binding && self.pattern_contains_borrow_mut(binding));
        let coll_local = self.checked_temp(coll_ty);
        let coll_place = if borrow_builtin_coll && !self.expr_root_is_slot_ref(collection) {
            self.try_place_for_lend(collection)?
        } else {
            None
        };
        if borrow_builtin_coll {
            self.builder.local_decl_mut(coll_local).meta.kind = if iter_borrows_mut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            self.builder.local_decl_mut(coll_local).meta.is_mut_binding = iter_borrows_mut;
            self.builder.local_decl_mut(coll_local).meta.is_loop_iter = true;
        }
        let coll_mode = if !borrow_builtin_coll {
            AccessMode::Own
        } else if iter_borrows_mut {
            AccessMode::BorrowMut
        } else {
            AccessMode::Borrow
        };
        self.with_view_context(borrow_builtin_coll && !iter_borrows_mut, |this| {
            this.lower_expr_with_mode(collection, Place::local(coll_local), coll_mode)
        })?;
        if borrow_builtin_coll {
            if let Some(src_p) = coll_place {
                self.builder.push_pre_stmt(
                    PreStmt::BeginBorrow {
                        dest: coll_local,
                        sources: vec![PreOperand::place_with_mode(coll_mode, src_p)],
                        is_mut: iter_borrows_mut,
                        is_lends_result: false,
                    },
                    Some(BorrowLocation::Stmt(stmt_id)),
                );
            }
        } else if !coll_is_place {
            self.builder.local_decl_mut(coll_local).meta.kind = LocalKind::Own;
            self.builder.local_decl_mut(coll_local).meta.owns_fresh = true;
            self.state
                .active_cleanups
                .push(ActivePreCleanup::Local(coll_local));
        }

        if !iter_owns_binding && matches!(coll_unfolded, RuntimeTy::List(_) | RuntimeTy::Map { .. })
        {
            return self.lower_borrowed_container_for_loop(
                stmt_id,
                ownership,
                binding,
                coll_local,
                coll_unfolded,
                iter_borrows_mut,
                body,
                loop_cleanup_depth,
            );
        }

        // Dispatch is by base type: a literal's element is its base's.
        let base = widen_literal_bases(self.tir_expr_type(collection)?);
        let iterable_tn = self.baml_decl("iter", "Iterable");
        let iterator_tn = self.baml_decl("iter", "Iterator");
        let [(error, error_pin), (item, item_pin)] = ["Error", "Item"].map(|member| {
            let projection = Tir2Ty::AssociatedTypeProjection {
                base: Box::new(base.clone()),
                interface: Box::new(baml_type::Interface::new(
                    iterable_tn.clone(),
                    Box::default(),
                    Box::default(),
                )),
                member: Name::new(member),
            };
            let reduced = self.resolve_ty_projections(&projection);
            let pin = (reduced != projection).then(|| (Name::new(member), reduced.clone()));
            ((Name::new(member), reduced), pin)
        });
        let pins: Box<[(Name, Tir2Ty)]> = error_pin.into_iter().chain(item_pin).collect();
        let elem_ty = self.convert_tir_ty_for_runtime(&item.1);
        let iter_method = Name::new("iter");
        let iter_ty = self.convert_tir_ty_for_runtime(&Tir2Ty::Interface(
            iterator_tn.clone(),
            Box::default(),
            Box::new([error, item]),
        ));
        let iter_local = self.temp(iter_ty);
        if borrow_builtin_coll {
            self.emit_virtual_call_with_recv_mode(
                coll_local,
                Some(AccessMode::Borrow),
                &(iterable_tn, Box::default(), pins.clone()),
                &iter_method,
                body,
                &[],
                &Place::local(iter_local),
            )?;
            self.builder.local_decl_mut(iter_local).meta.kind = LocalKind::Exclusive;
            self.builder.local_decl_mut(iter_local).meta.is_mut_binding = true;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: iter_local,
                    sources: vec![PreOperand::borrow(Place::Local(coll_local))],
                    is_mut: false,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Stmt(stmt_id)),
            );
        } else {
            self.emit_virtual_call(
                coll_local,
                &(iterable_tn, Box::default(), pins.clone()),
                &iter_method,
                body,
                &[],
                &Place::local(iter_local),
            )?;
        }
        self.builder.local_decl_mut(iter_local).meta.owns_fresh = true;
        self.state
            .active_cleanups
            .push(ActivePreCleanup::Local(iter_local));

        let bb_header = self.builder.create_block();
        let bb_body = self.builder.create_block();
        let bb_exit = self.builder.create_block();

        let prev_loop = self.state.loop_context.take();
        self.state.loop_context = Some(LoopContext {
            break_target: bb_exit,
            continue_target: bb_header,
            cleanup_depth: self.state.active_cleanups.len(),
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
            &(iterator_tn, Box::default(), pins),
            &next_method,
            body,
            &[],
            &Place::local(next_local),
        )?;
        if borrow_builtin_coll {
            let elem_kind = if iter_borrows_mut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            self.builder.local_decl_mut(next_local).meta.kind = elem_kind;
            self.builder.local_decl_mut(next_local).meta.is_mut_binding = iter_borrows_mut;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: next_local,
                    sources: vec![PreOperand::place_with_mode(
                        if iter_borrows_mut {
                            AccessMode::BorrowMut
                        } else {
                            AccessMode::Borrow
                        },
                        Place::Local(iter_local),
                    )],
                    is_mut: iter_borrows_mut,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Stmt(stmt_id)),
            );
        }
        self.emit_is_type_branch(next_local, self.baml_iter_done_ty(), bb_exit, bb_body)?;

        self.builder.set_current_block(bb_body);
        let body_cleanup_depth = self.state.active_cleanups.len();
        self.state.scope_depth += 1;
        let Place::Local(elem_local) = self.value_at(Place::local(next_local), elem_ty) else {
            unreachable!("a local's value at a type is a local");
        };
        if borrow_builtin_coll && elem_local != next_local {
            let elem_kind = if iter_borrows_mut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            self.builder.local_decl_mut(elem_local).meta.kind = elem_kind;
            self.builder.local_decl_mut(elem_local).meta.is_mut_binding = iter_borrows_mut;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: elem_local,
                    sources: vec![PreOperand::place_with_mode(
                        if iter_borrows_mut {
                            AccessMode::BorrowMut
                        } else {
                            AccessMode::Borrow
                        },
                        Place::Local(next_local),
                    )],
                    is_mut: iter_borrows_mut,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Stmt(stmt_id)),
            );
        }
        if !iter_owns_binding && !is_builtin_container_iter {
            self.builder.local_decl_mut(elem_local).meta.owns_fresh = true;
            self.state
                .active_cleanups
                .push(ActivePreCleanup::Local(elem_local));
        }
        let site = DefinitionSite::Statement(stmt_id);
        if !iter_owns_binding && self.pattern_contains_structural(binding) {
            self.bind_structural_borrow_pattern(elem_local, binding, site, ownership)?;
        } else {
            self.bind_pattern_with_ownership(elem_local, binding, site, ownership)?;
        }

        let body_temp = self.checked_temp(self.expr_ty(body)?);
        self.lower_expr(body, Place::local(body_temp))?;

        self.pop_pre_cleanups_to_depth(body_cleanup_depth);
        self.state.scope_depth -= 1;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_header);
        }

        self.state.loop_context = prev_loop;
        self.builder.set_current_block(bb_exit);
        self.pop_pre_cleanups_to_depth(loop_cleanup_depth);
        self.state.scope_depth -= 1;
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    fn lower_borrowed_container_for_loop(
        &mut self,
        stmt_id: AstStmtId,
        ownership: baml_compiler2_ast::BindingOwnership,
        binding: AstPatId,
        coll_local: Local,
        coll_unfolded: RuntimeTy,
        iter_borrows_mut: bool,
        body: AstExprId,
        loop_cleanup_depth: usize,
    ) -> Lowered<()> {
        let elem_kind = if iter_borrows_mut {
            LocalKind::BorrowMut
        } else {
            LocalKind::Borrow
        };
        let elem_mode = if iter_borrows_mut {
            AccessMode::BorrowMut
        } else {
            AccessMode::Borrow
        };

        let (keys_local, vals_local, len_local, list_elem_ty, map_kv_tys) = match coll_unfolded {
            RuntimeTy::List(elem_ty) => {
                let len_local = self.temp(RuntimeTy::Int);
                self.builder.assign(
                    Place::local(len_local),
                    Rvalue::Len(Place::Local(coll_local)),
                );
                (None, None, len_local, Some(*elem_ty), None)
            }
            RuntimeTy::Map { key, value } => {
                let keys_ty = RuntimeTy::List(key.clone());
                let vals_ty = RuntimeTy::List(value.clone());
                let entries_ty = RuntimeTy::Tuple(vec![keys_ty.clone(), vals_ty.clone()].into());
                let entries_local = self.temp(entries_ty);
                self.builder.assign(
                    Place::local(entries_local),
                    Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::MapEntries),
                        args: vec![PreOperand::borrow(Place::Local(coll_local))],
                    },
                );
                let keys_local = self.temp(keys_ty);
                self.builder.assign(
                    Place::local(keys_local),
                    Rvalue::Use(PreOperand::borrow(Place::Field {
                        base: Box::new(Place::Local(entries_local)),
                        field: 0,
                    })),
                );
                let vals_local = self.temp(vals_ty);
                self.builder.assign(
                    Place::local(vals_local),
                    Rvalue::Use(PreOperand::borrow(Place::Field {
                        base: Box::new(Place::Local(entries_local)),
                        field: 1,
                    })),
                );
                let len_local = self.temp(RuntimeTy::Int);
                self.builder.assign(
                    Place::local(len_local),
                    Rvalue::Len(Place::Local(keys_local)),
                );
                (
                    Some(keys_local),
                    Some(vals_local),
                    len_local,
                    None,
                    Some((*key, *value)),
                )
            }
            _ => unreachable!("guarded by RuntimeTy::List | RuntimeTy::Map"),
        };

        let idx_local = self.temp(RuntimeTy::Int);
        self.assign_constant(Place::local(idx_local), Constant::Int(0));

        let bb_header = self.builder.create_block();
        let bb_body = self.builder.create_block();
        let bb_step = self.builder.create_block();
        let bb_exit = self.builder.create_block();

        let prev_loop = self.state.loop_context.take();
        self.state.loop_context = Some(LoopContext {
            break_target: bb_exit,
            continue_target: bb_step,
            cleanup_depth: self.state.active_cleanups.len(),
        });

        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_header);
        }

        self.builder.set_current_block(bb_header);
        let cmp_local = self.temp(RuntimeTy::Bool);
        self.builder.assign(
            Place::local(cmp_local),
            Rvalue::BinaryOp {
                op: BinOp::Lt,
                kind: OperandKind::Int,
                left: PreOperand::copy(Place::Local(idx_local)),
                right: PreOperand::copy(Place::Local(len_local)),
            },
        );
        self.builder
            .branch(PreOperand::copy(Place::Local(cmp_local)), bb_body, bb_exit);

        self.builder.set_current_block(bb_body);
        let body_cleanup_depth = self.state.active_cleanups.len();
        self.state.scope_depth += 1;
        let site = DefinitionSite::Statement(stmt_id);

        if let Some(elem_ty) = list_elem_ty {
            let elem_place = Place::Index {
                base: Box::new(Place::Local(coll_local)),
                index: idx_local,
                kind: IndexKind::Array,
            };
            let aliased = if iter_borrows_mut {
                self.try_alias_mut_bind_pat(binding, binding, site, |_| Some(elem_place.clone()))?
            } else {
                false
            };
            if !aliased {
                let elem_local = self.checked_temp(elem_ty.clone());
                let eff_mode = self.effective_access_mode(elem_mode, &Tir2Ty::from(&elem_ty));
                self.builder.local_decl_mut(elem_local).meta.kind = elem_kind;
                self.builder.local_decl_mut(elem_local).meta.is_mut_binding = iter_borrows_mut;
                self.builder.assign(
                    Place::local(elem_local),
                    Rvalue::Use(PreOperand::place_with_mode(eff_mode, elem_place)),
                );
                self.builder.push_pre_stmt(
                    PreStmt::BeginBorrow {
                        dest: elem_local,
                        sources: vec![PreOperand::place_with_mode(
                            elem_mode,
                            Place::Local(coll_local),
                        )],
                        is_mut: iter_borrows_mut,
                        is_lends_result: false,
                    },
                    Some(BorrowLocation::Stmt(stmt_id)),
                );
                if self.pattern_contains_structural(binding) {
                    self.bind_structural_borrow_pattern(elem_local, binding, site, ownership)?;
                } else {
                    self.bind_pattern_with_ownership(elem_local, binding, site, ownership)?;
                }
            }
        } else if let (Some(keys_l), Some(vals_l), Some((k_ty, v_ty))) =
            (keys_local, vals_local, map_kv_tys)
        {
            let k_local = self.checked_temp(k_ty.clone());
            self.builder.local_decl_mut(k_local).meta.kind = LocalKind::Borrow;
            let k_idx_place = Place::Index {
                base: Box::new(Place::Local(keys_l)),
                index: idx_local,
                kind: IndexKind::Array,
            };
            self.builder.assign(
                Place::local(k_local),
                Rvalue::Use(self.read_place_operand(k_idx_place)),
            );
            let v_local = self.checked_temp(v_ty.clone());
            self.builder.local_decl_mut(v_local).meta.kind = elem_kind;
            self.builder.local_decl_mut(v_local).meta.is_mut_binding = iter_borrows_mut;
            let v_idx_place = Place::Index {
                base: Box::new(Place::Local(vals_l)),
                index: idx_local,
                kind: IndexKind::Array,
            };
            self.builder.assign(
                Place::local(v_local),
                Rvalue::Use(self.read_place_operand(v_idx_place)),
            );
            let frame = self.enclosing_generic_params();
            let k_tmpl = self.intern_template(&tir2_to_template(
                &Tir2Ty::from(&k_ty),
                &self.runtime(),
                &frame,
            ));
            let v_tmpl = self.intern_template(&tir2_to_template(
                &Tir2Ty::from(&v_ty),
                &self.runtime(),
                &frame,
            ));
            let pair_ty = RuntimeTy::Tuple(vec![k_ty.clone(), v_ty.clone()].into());
            let pair_local = self.checked_temp(pair_ty);
            self.builder.local_decl_mut(pair_local).meta.kind = LocalKind::Exclusive;
            self.builder.local_decl_mut(pair_local).meta.is_mut_binding = iter_borrows_mut;
            let k_mode = self.effective_access_mode(AccessMode::Borrow, &Tir2Ty::from(&k_ty));
            let v_mode = self.effective_access_mode(elem_mode, &Tir2Ty::from(&v_ty));
            self.builder.push_pre_stmt(
                PreStmt::Construct {
                    dest: Place::local(pair_local),
                    kind: ConstructKind::Exclusive,
                    rvalue: Rvalue::Aggregate {
                        kind: AggregateKind::Tuple {
                            element_templates: vec![k_tmpl, v_tmpl],
                        },
                        fields: vec![
                            PreOperand::place_with_mode(k_mode, Place::Local(k_local)),
                            PreOperand::place_with_mode(v_mode, Place::Local(v_local)),
                        ],
                    },
                    has_mut_struct_field: false,
                },
                Some(BorrowLocation::Stmt(stmt_id)),
            );
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: pair_local,
                    sources: vec![PreOperand::place_with_mode(
                        elem_mode,
                        Place::Local(coll_local),
                    )],
                    is_mut: iter_borrows_mut,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Stmt(stmt_id)),
            );
            if self.pattern_contains_structural(binding) {
                self.bind_structural_borrow_pattern(pair_local, binding, site, ownership)?;
            } else {
                self.bind_pattern_with_ownership(pair_local, binding, site, ownership)?;
            }
        }

        let body_temp = self.checked_temp(self.expr_ty(body)?);
        self.lower_expr(body, Place::local(body_temp))?;

        self.pop_pre_cleanups_to_depth(body_cleanup_depth);
        self.state.scope_depth -= 1;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_step);
        }

        self.builder.set_current_block(bb_step);
        self.builder.assign(
            Place::local(idx_local),
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::Int,
                left: PreOperand::copy(Place::Local(idx_local)),
                right: PreOperand::Constant(Constant::Int(1)),
            },
        );
        self.builder.goto(bb_header);

        self.state.loop_context = prev_loop;
        self.builder.set_current_block(bb_exit);
        self.pop_pre_cleanups_to_depth(loop_cleanup_depth);
        self.state.scope_depth -= 1;
        Ok(())
    }

    /// A `for let` over a collection typed `never`: only the collection
    /// runs, and the checker types the loop and the code after it as dead.
    /// The collection need not end its block with a terminator (a call typed
    /// `never` returns to a successor), so the block ends with an
    /// unreachable, as `let … else` does. The body is still lowered, in a
    /// dead block, so every binding it declares gets its local (the tripwire
    /// in [`Self::verify_bindings_recorded`]), as the code after a `return`
    /// is; the statements after the loop follow in another dead block.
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
        let prev_loop = self.state.loop_context.take();
        self.state.loop_context = Some(LoopContext {
            break_target: bb_exit,
            continue_target: bb_body,
            cleanup_depth: self.state.active_cleanups.len(),
        });

        self.builder.set_current_block(bb_body);
        self.declare_dead_pattern_bindings(binding, binding, DefinitionSite::Statement(stmt_id))?;
        let body_ty = self.expr_ty(body)?;
        let body_temp = self.temp(body_ty);
        self.lower_expr(body, Place::local(body_temp))?;
        if !self.builder.is_current_terminated() {
            self.builder.unreachable();
        }

        self.state.loop_context = prev_loop;
        self.builder.set_current_block(bb_exit);
        Ok(())
    }

    /// Declares a local for every binding `pat_id` introduces without
    /// matching the pattern: for a pattern in dead code whose scrutinee
    /// never exists (a `for let` over `never`). HIR registered each binding
    /// against the root pattern and [`Self::verify_bindings_recorded`]
    /// expects a local for each, while a projection (a class field, a tuple
    /// slot) would need a value's type that `never` does not have.
    fn declare_dead_pattern_bindings(
        &mut self,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind { name, subpat, .. } => {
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
            AstPattern::Tuple { elements, .. } | AstPattern::Or(elements) => {
                for element in elements {
                    self.declare_dead_pattern_bindings(element, root, site)?;
                }
            }
            AstPattern::Wildcard { subpat, .. } => {
                if let Some(subpat) = subpat {
                    self.declare_dead_pattern_bindings(subpat, root, site)?;
                }
            }
            AstPattern::Type(_) => {}
        }
        Ok(())
    }

    /// The context that lowers `owner`'s body, `body`: a function's, a
    /// top-level `let`'s initializer, or the arguments of a declaration's
    /// tags.
    #[allow(clippy::too_many_arguments)]
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        interner: &'a mut ModuleInterner<'db>,
        func_id: FuncId,
        owner: BodyOwnerId<'db>,
        tables: crate::inference_provider::InferenceTables<'db>,
        body: &'a AstExprBody,
        opt: crate::OptLevel,
        lenient_for_borrowck: bool,
    ) -> Self {
        use baml_compiler2_hir::item_data;

        let file = owner.file(db);
        let scope = baml_compiler2_hir::body::body_scope(db, owner)
            .expect("every body owner has a recorded scope")
            .file_scope_id(db);

        let mut arity = 0;
        let mut generic_param_bounds = FxHashMap::default();
        let mut is_inline_lowering = false;
        let mut func_loc = None;
        let mut let_loc = None;
        let name = match owner {
            BodyOwnerId::Function(function) => {
                func_loc = Some(function);
                arity = item_data::function_data(db, function).params.len();
                generic_param_bounds =
                    baml_compiler2_hir_ty::lower::function_generic_bounds(db, function)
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
                let data = item_data::function_data(db, function);
                is_inline_lowering = data.is_inline
                    && baml_compiler2_hir_ty::inline_analysis::inline_target_violation(
                        db, function,
                    )
                    .is_none();
                &data.name
            }
            BodyOwnerId::Let(binding) => {
                let_loc = Some(binding);
                &item_data::let_data(db, binding).name
            }
            BodyOwnerId::ClassTags(class) => &item_data::class_data(db, class).name,
            BodyOwnerId::EnumTags(enm) => &item_data::enum_data(db, enm).name,
            BodyOwnerId::FunctionTags(function) => &item_data::function_data(db, function).name,
            BodyOwnerId::ParameterDefaults(function) => {
                func_loc = Some(function);
                arity = item_data::function_data(db, function).params.len();
                &item_data::function_data(db, function).name
            }
        };

        let bare_body = with_bare_value_bases(Cow::Borrowed(body), tables.body());
        let pkg_id = file_package(db, file).root;
        let pkg_data = package_lowering_data(db, pkg_id);

        let mut meta = PreMirMeta::new(name.to_string());
        meta.arity = arity;
        LoweringContext {
            db,
            interner,
            builder: MirBuilder::<PreMir>::new(InlineCallee::Func(func_id), arity),
            meta,
            state: BodyState::new(
                scope,
                if owner.is_tags() {
                    MetadataScope::TagArg(scope)
                } else {
                    MetadataScope::Body(scope)
                },
            ),
            binding_types: HashMap::new(),
            binding_tir_types: HashMap::new(),
            self_binding: None,
            tables,
            use_defaults_inference: false,
            facts: BodyFacts {
                facts: baml_compiler2_hir_ty::facts::Facts::with_bounds(
                    db,
                    pkg_id,
                    generic_param_bounds,
                ),
                runtime_types: std::cell::RefCell::default(),
            },
            body: bare_body,
            source_map: baml_compiler2_hir::body::body_source_map(db, owner),
            file,
            func_loc,
            let_loc,
            scope_func_name: Some(name.clone()),
            is_inline_lowering,
            lenient_for_borrowck,
            resolved_aliases: &pkg_data.resolved_aliases,
            synthetic_ordinals: SyntheticOrdinals::default(),
            scoped_type_binding_params: Vec::new(),
            tagged_body_param_bindings: HashMap::new(),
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
            if !Self::scope_is_descendant_or_self(index, scope_id, self.state.current_scope) {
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
        self.state.binding_locals.get(&self.self_binding?).copied()
    }

    /// The place holding the method's `self`, in its own frame or in a
    /// lambda that captures it.
    fn self_place(&self) -> Option<Place> {
        self.binding_place(self.self_binding?)
    }

    /// The place holding the value of `binding`: a local, or the value behind a
    /// cell for a captured binding or a capture.
    fn binding_place(&self, binding: BindingId) -> Option<Place> {
        if let Some(&local) = self.state.binding_locals.get(&binding) {
            return Some(self.value_place(local));
        }
        let capture = *self.state.capture_indices.as_ref()?.get(&binding)?;
        Some(Place::Deref(CellId::Capture(capture)))
    }

    fn binding_needs_cell(&self, binding: BindingId) -> bool {
        self.binding_is_captured(binding) || self.state.extra_cell_bindings.contains(&binding)
    }

    fn binding_slot_ref_ty(&self, binding: BindingId) -> Option<RuntimeTy> {
        if let Some(ty) = self.state.slot_ref_bindings.get(&binding) {
            return Some(ty.clone());
        }
        if let Some(cap_idx) = self
            .state
            .capture_indices
            .as_ref()
            .and_then(|m| m.get(&binding))
            .copied()
        {
            return self.state.capture_slot_refs.get(&cap_idx).cloned();
        }
        None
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
            .filter_map(|binding_id| self.state.binding_locals.get(&binding_id).copied())
            .filter(|&local| self.builder.local_decl(local).is_captured)
            .collect()
    }

    fn recell_per_iteration(&mut self, locals: &[Local]) {
        for &local in locals {
            self.builder.recell_with_current_value(local);
        }
    }

    /// Declare the local that holds the binding `name` introduces in `pattern`
    /// at `site`, creating its cell if a closure captures it.
    ///
    /// This is the one way to obtain a local for a user-visible name: it
    /// resolves the binding's HIR identity, records the local under it so name
    /// resolution finds it, and — when HIR's capture analysis says a closure
    /// captures the binding — declares the local captured, which cells it
    /// right here, where the binding is created (a declaration inside a loop
    /// thereby hands each iteration's closures their own cell). Emit the
    /// initializing store after this, never before.
    ///
    /// The site is the construct HIR registered the binding under — a `let`,
    /// `for`, or `while let` statement, a match/if-let/catch-arm pattern, or a
    /// catch clause's own bindings — and it is part of the binding's identity,
    /// so a lookup under the wrong site finds nothing.
    fn declare_binding(
        &mut self,
        pattern: AstPatId,
        site: DefinitionSite,
        name: &Name,
        ty: RuntimeTy,
    ) -> Lowered<Local> {
        self.declare_binding_with_kind(pattern, site, name, ty, None, LocalKind::Own)
    }

    fn declare_binding_with_kind(
        &mut self,
        pattern: AstPatId,
        site: DefinitionSite,
        name: &Name,
        ty: RuntimeTy,
        tir_ty: Option<Tir2Ty>,
        kind: LocalKind,
    ) -> Lowered<Local> {
        let binding_id = self
            .binding_id_for_pattern_site_name(pattern, site, name)
            .ok_or_else(|| {
                self.internal_error_here(&format!(
                    "no HIR binding for `{name}` at {site:?} within scope {:?}",
                    self.state.current_scope
                ))
            })?;
        let captured = self.binding_needs_cell(binding_id);
        let eff_tir = tir_ty.or_else(|| self.tir_pat_type(pattern).ok().cloned());
        if let Some(t) = &eff_tir {
            self.binding_tir_types.insert(binding_id, t.clone());
        }
        let decl_loc = Some(BorrowLocation::Pat(pattern));
        let local =
            self.declare_pre_binding(Some(name.clone()), ty, eff_tir, kind, captured, decl_loc);
        self.record_binding(binding_id, local);
        Ok(local)
    }

    /// Declare the local for parameter `param_idx` of the function or lambda
    /// being lowered. A captured parameter is celled by the frame preamble
    /// rather than here: the caller has already written its value into the
    /// slot.
    #[allow(clippy::needless_pass_by_value)]
    fn declare_parameter(
        &mut self,
        param_idx: usize,
        name: &Name,
        ty: RuntimeTy,
        tir_ty: Tir2Ty,
        ownership: baml_type::ParamOwnership,
    ) -> Local {
        let binding_id = BindingId::parameter(self.state.current_scope, param_idx);
        let captured = self.binding_needs_cell(binding_id);
        let is_copy = is_copy_tir_type(self.db, &tir_ty);
        let may_drop = !self.state.suppress_owned_drops && tir_type_may_drop(self.db, &tir_ty);
        let kind = match ownership {
            baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last => LocalKind::Own,
            baml_type::ParamOwnership::Mut => LocalKind::BorrowMut,
            baml_type::ParamOwnership::Look => LocalKind::Borrow,
        };
        let seq = self.alloc_decl_seq();
        let mut meta = PreLocalMeta::param(kind, seq, is_copy, may_drop);
        meta.is_last_self = ownership == baml_type::ParamOwnership::Last;
        if ownership == baml_type::ParamOwnership::Look
            && matches!(
                unfold_alias_head_tir(self.db, &tir_ty),
                Tir2Ty::Function {
                    kind: baml_type::ClosureKind::Once,
                    ..
                }
            )
        {
            meta.is_non_escaping_once = true;
        }
        let bcu_ty = self.intern_ty(&ty);
        let local = if captured {
            self.builder
                .declare_pre_captured_local(Some(name.clone()), bcu_ty, meta)
        } else {
            self.builder
                .declare_pre_local(Some(name.clone()), bcu_ty, meta)
        };
        self.meta.set_local_tir_ty(local, Some(tir_ty.clone()));
        self.binding_tir_types.insert(binding_id, tir_ty);
        self.record_binding(binding_id, local);
        local
    }

    /// Record that the binding `name` introduces in `pattern` at `site` is
    /// held by `local`, a slot the runtime writes directly (a caught error or
    /// its stack trace). Only for a binding no closure captures: a captured
    /// binding owns a celled slot of its own, from `declare_binding`.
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
                    self.state.current_scope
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
        // A path the checker resolved to a global or a variant names no local:
        // TIR records a base only where nothing shadows it. Its bare form can
        // still spell one — `root.ns.name` lowers as `name`
        // (`with_bare_value_bases`) — so the name lookups below must not see it.
        if self.tir_declared_base(expr_id).is_some() {
            return None;
        }
        let hir_binding = self.hir_binding_id_for_path(expr_id);
        let Some(&tagged_binding) = self.tagged_body_param_bindings.get(name) else {
            return hir_binding;
        };
        let Some(hir_binding) = hir_binding else {
            return Some(tagged_binding);
        };

        // Tagged-template body parameters are synthetic MIR bindings. Prefer a
        // HIR binding only when it is inside the tagged body scope, where it
        // represents a real lexical shadow.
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
        self.state.binding_locals.get(&binding_id).copied()
    }

    /// `root`, the place a path's root binding is held in, as the read at
    /// `expr_id` sees it: `root` itself when its local is declared the type
    /// the checker decided for this read, else a temp of that type holding a
    /// copy of it. A read of a narrowed binding (`x` after `x is Foo`, a catch
    /// binding in an arm) is a read at the narrowed type, which the binding's
    /// own declaration is not; whatever projects from or calls on the root
    /// then sees a local of the type it relies on. A root in a capture's cell
    /// has no declaration here and is returned as it is.
    fn root_at_read_type(&mut self, expr_id: AstExprId, root: Place) -> Place {
        let (Place::Local(local) | Place::Deref(CellId::Local(local))) = root else {
            return root;
        };
        let Some(read_ty) = self.path_base_ty(expr_id) else {
            return root;
        };
        if matches!(read_ty, RuntimeTy::Unknown) || read_ty == self.local_decl_ty(local) {
            return root;
        }
        self.value_at(root, read_ty)
    }

    fn place_for_path(&mut self, expr_id: AstExprId, name: &Name) -> Option<Place> {
        let binding_id = self.binding_id_for_path(expr_id, name)?;
        if let Some(place) = self.binding_place(binding_id) {
            return Some(place);
        }
        if self.tagged_body_param_bindings.get(name) == Some(&binding_id) {
            let capture = self.ensure_transitive_capture(binding_id);
            return Some(Place::Deref(CellId::Capture(capture)));
        }
        None
    }

    fn record_binding(&mut self, binding: BindingId, local: Local) {
        self.state.binding_locals.insert(binding, local);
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

    /// Return the current lambda's capture index for `binding_id`, allocating a
    /// fresh one (and signalling the parent to forward it via
    /// `transitive_captures_needed`) when it isn't captured yet: a binding
    /// of an enclosing body that an expression here, or a lambda nested
    /// here, reads (e.g. a tagged-body param referenced from a nested
    /// lambda).
    fn ensure_transitive_capture(&mut self, binding_id: BindingId) -> usize {
        if let Some(idx) = self
            .state
            .capture_indices
            .as_ref()
            .and_then(|m| m.get(&binding_id).copied())
        {
            return idx;
        }
        let idx = self.state.capture_order.len();
        self.state.capture_order.push(binding_id);
        self.state
            .capture_indices
            .get_or_insert_with(HashMap::new)
            .insert(binding_id, idx);
        self.declare_capture(idx, binding_id);
        idx
    }

    /// Emit `DeferExit` / `ScopeExit` / `StorageDead` in LIFO order down to `depth`.
    ///
    /// Within a structured-concurrency `scope { ... }` frame, cleanups run in the
    /// canonical order:
    /// 1. `defer`s declared inside the scope (so they can unblock tasks, e.g. close channels),
    /// 2. `ScopeExit` (`_scope_join` waits for all spawned tasks to settle),
    /// 3. `StorageDead` for locals declared inside the scope (so `Future` locals are
    ///    settled before dropping and no task still borrows a scope-local binding).
    fn emit_pre_cleanups_to_depth(&mut self, depth: usize) {
        self.emit_pre_cleanups_to_depth_with_loc(depth, None);
    }

    /// Emits active `DeferExit` and `ScopeExit` statements (in LIFO order) without
    /// emitting `StorageDead`, used before `PreTerm::Lend` so defers and scopes run
    /// BEFORE exit lexical drops without invalidating local borrows that the lent
    /// value is derived from.
    fn emit_pre_defer_and_scope_exits_to_depth(&mut self, depth: usize) {
        if self.builder.is_current_terminated() {
            return;
        }
        let entries: Vec<ActivePreCleanup> = self.state.active_cleanups[depth..].to_vec();
        for cleanup in entries.iter().rev() {
            if self.builder.is_current_terminated() {
                break;
            }
            match *cleanup {
                ActivePreCleanup::Defer(defer_id) => {
                    self.builder
                        .push_pre_stmt(PreStmt::DeferExit { defer_id }, None);
                }
                ActivePreCleanup::Scope { scope_id, .. } => {
                    self.builder
                        .push_pre_stmt(PreStmt::ScopeExit { scope_id }, None);
                }
                ActivePreCleanup::Local(_) => {}
            }
        }
    }

    fn emit_pre_cleanups_to_depth_with_loc(&mut self, depth: usize, loc: Option<BorrowLocation>) {
        if self.builder.is_current_terminated() {
            return;
        }
        let entries: Vec<ActivePreCleanup> = self.state.active_cleanups[depth..].to_vec();
        let mut end = entries.len();
        while end > 0 {
            if self.builder.is_current_terminated() {
                break;
            }
            if let Some(scope_pos) = entries[..end]
                .iter()
                .rposition(|e| matches!(e, ActivePreCleanup::Scope { .. }))
            {
                for cleanup in entries[scope_pos + 1..end].iter().rev() {
                    if self.builder.is_current_terminated() {
                        break;
                    }
                    if let ActivePreCleanup::Defer(defer_id) = *cleanup {
                        self.builder
                            .push_pre_stmt(PreStmt::DeferExit { defer_id }, loc);
                    }
                }
                if !self.builder.is_current_terminated()
                    && let ActivePreCleanup::Scope { scope_id, .. } = entries[scope_pos]
                {
                    self.builder
                        .push_pre_stmt(PreStmt::ScopeExit { scope_id }, loc);
                }
                for cleanup in entries[scope_pos + 1..end].iter().rev() {
                    if self.builder.is_current_terminated() {
                        break;
                    }
                    if let ActivePreCleanup::Local(local) = *cleanup {
                        self.builder
                            .push_pre_stmt(PreStmt::StorageDead { local }, loc);
                    }
                }
                end = scope_pos;
            } else {
                for cleanup in entries[..end].iter().rev() {
                    if self.builder.is_current_terminated() {
                        break;
                    }
                    match *cleanup {
                        ActivePreCleanup::Defer(defer_id) => {
                            self.builder
                                .push_pre_stmt(PreStmt::DeferExit { defer_id }, loc);
                        }
                        ActivePreCleanup::Scope { scope_id, .. } => {
                            self.builder
                                .push_pre_stmt(PreStmt::ScopeExit { scope_id }, loc);
                        }
                        ActivePreCleanup::Local(local) => {
                            self.builder
                                .push_pre_stmt(PreStmt::StorageDead { local }, loc);
                        }
                    }
                }
                break;
            }
        }
    }

    /// Emit cleanups down to `depth` and truncate `active_cleanups` to `depth`.
    fn pop_pre_cleanups_to_depth(&mut self, depth: usize) {
        self.emit_pre_cleanups_to_depth(depth);
        self.state.active_cleanups.truncate(depth);
    }

    fn pop_pre_cleanups_to_depth_with_loc(&mut self, depth: usize, loc: Option<BorrowLocation>) {
        self.emit_pre_cleanups_to_depth_with_loc(depth, loc);
        self.state.active_cleanups.truncate(depth);
    }

    fn with_view_context<T>(
        &mut self,
        expecting_view: bool,
        f: impl FnOnce(&mut Self) -> Lowered<T>,
    ) -> Lowered<T> {
        let prev = self.state.expecting_view;
        self.state.expecting_view = expecting_view;
        let res = f(self);
        self.state.expecting_view = prev;
        res
    }

    fn with_slot_ref_mut<T>(
        &mut self,
        need_mut: bool,
        f: impl FnOnce(&mut Self) -> Lowered<T>,
    ) -> Lowered<T> {
        let prev = self.state.slot_ref_load_mut;
        self.state.slot_ref_load_mut = need_mut;
        let res = f(self);
        self.state.slot_ref_load_mut = prev;
        res
    }

    fn place_root_local(&self, place: &Place) -> Option<Local> {
        match place {
            Place::Local(l) | Place::Deref(CellId::Local(l)) => Some(*l),
            Place::Deref(CellId::Capture(idx)) | Place::Capture(idx) => {
                self.meta.capture_locals.get(*idx).copied().flatten()
            }
            Place::Field { base, .. } | Place::Index { base, .. } => self.place_root_local(base),
        }
    }

    fn expr_root_is_slot_ref(&self, expr_id: AstExprId) -> bool {
        match &self.body.exprs[expr_id] {
            AstExpr::Path(segments) if !segments.is_empty() => self
                .binding_id_for_path(expr_id, &segments[0])
                .is_some_and(|bid| self.binding_slot_ref_ty(bid).is_some()),
            AstExpr::MemberAccess { base, .. }
            | AstExpr::OptionalMemberAccess { base, .. }
            | AstExpr::Index { base, .. }
            | AstExpr::OptionalIndex { base, .. }
            | AstExpr::Upcast { base, .. }
            | AstExpr::OptionalChain { expr: base } => self.expr_root_is_slot_ref(*base),
            AstExpr::Block {
                stmts,
                tail_expr: Some(tail),
            } if stmts.is_empty() => self.expr_root_is_slot_ref(*tail),
            _ => false,
        }
    }

    /// Lower a `defer { body }` statement into a standalone `MirBody<PreMir>` sharing
    /// the parent's local numbering, collect its `pinned_locals`, and emit `PreStmt::DeferRegister`.
    fn register_defer_stmt(
        &mut self,
        defer_stmt_id: AstStmtId,
        body_expr: AstExprId,
    ) -> Lowered<()> {
        let defer_id = self.state.next_defer_id;
        self.state.next_defer_id += 1;

        let parent_locals = self.builder.locals().to_vec();
        let parent_local_count = parent_locals.len();

        // Save builder & construct a fresh sub-builder seeded with parent's locals so
        // defer_body shares exact Local IDs with the parent!
        let mut sub_builder =
            MirBuilder::<PreMir>::new(self.builder.callee().clone(), self.builder.arity());
        for decl in parent_locals {
            let l = sub_builder.declare_pre_local(decl.name, decl.ty, decl.meta);
            if decl.is_captured {
                sub_builder.local_decl_mut(l).is_captured = true;
            }
            if decl.maybe_omitted {
                sub_builder.local_decl_mut(l).maybe_omitted = true;
            }
            if decl.checked_unknown {
                sub_builder.local_decl_mut(l).checked_unknown = true;
            }
        }

        let saved_builder = std::mem::replace(&mut self.builder, sub_builder);
        let saved_cleanups = std::mem::take(&mut self.state.active_cleanups);
        let saved_exit = self.state.exit_block;

        self.open_body();
        let ty = self.expr_ty(body_expr).unwrap_or(RuntimeTy::Unknown);
        let tmp = self.checked_temp(ty);
        self.lower_expr(body_expr, Place::local(tmp))?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(self.state.exit_block);
        }
        self.builder.set_current_block(self.state.exit_block);
        self.builder.return_();
        let defer_body = self.take_builder().build_body();

        self.builder = saved_builder;
        self.state.active_cleanups = saved_cleanups;
        self.state.exit_block = saved_exit;

        // Reserve `defer_body`'s newly allocated locals in the parent builder at
        // identical `Local` indices so subsequent parent locals and Stage 3 drop
        // flags never collide with defer-local temps/bindings.
        for decl in defer_body.locals.iter().skip(parent_local_count) {
            let l = self.builder.declare_pre_local(
                decl.name.clone(),
                decl.ty.clone(),
                decl.meta.clone(),
            );
            if decl.is_captured {
                self.builder.local_decl_mut(l).is_captured = true;
            }
            if decl.maybe_omitted {
                self.builder.local_decl_mut(l).maybe_omitted = true;
            }
            if decl.checked_unknown {
                self.builder.local_decl_mut(l).checked_unknown = true;
            }
        }

        // Collect outer user locals referenced in `defer_body` as `pinned_locals`.
        let mut pinned = Vec::new();
        for bb in &defer_body.blocks {
            for s in &bb.statements {
                Self::collect_stmt_referenced_locals(s, parent_local_count, &mut pinned);
            }
            if let Some(t) = &bb.terminator {
                Self::collect_term_referenced_locals(t, parent_local_count, &mut pinned);
            }
        }
        pinned.retain(|l| {
            l.0 != 0
                && self
                    .builder
                    .locals()
                    .get(l.0)
                    .is_some_and(|d| !d.meta.is_synthetic_temp && !d.meta.is_global)
        });
        pinned.sort_by_key(|l| l.0);
        pinned.dedup();

        self.builder.push_pre_stmt(
            PreStmt::DeferRegister {
                defer_id,
                pinned_locals: pinned,
                body: Box::new(defer_body),
            },
            Some(BorrowLocation::Stmt(defer_stmt_id)),
        );
        self.state
            .active_cleanups
            .push(ActivePreCleanup::Defer(defer_id));
        Ok(())
    }

    fn collect_place_base_local(place: &Place, limit: usize, out: &mut Vec<Local>) {
        if let Some(l) = place.base_local()
            && l.0 < limit
        {
            out.push(l);
        }
        if let Place::Index { base, index, .. } = place {
            Self::collect_place_base_local(base, limit, out);
            if index.0 < limit {
                out.push(*index);
            }
        } else if let Place::Field { base, .. } = place {
            Self::collect_place_base_local(base, limit, out);
        }
    }

    fn collect_op_locals(op: &PreOperand, limit: usize, out: &mut Vec<Local>) {
        if let PreOperand::Place { place, .. } = op {
            Self::collect_place_base_local(place, limit, out);
        }
    }

    fn collect_rvalue_locals(rv: &PreRvalue, limit: usize, out: &mut Vec<Local>) {
        match rv {
            Rvalue::Use(op)
            | Rvalue::Narrow(op)
            | Rvalue::Widen(op)
            | Rvalue::UnaryOp { operand: op, .. }
            | Rvalue::Convert { operand: op, .. }
            | Rvalue::IsType { operand: op, .. }
            | Rvalue::IsTypeTag { operand: op, .. }
            | Rvalue::SatisfiesBound { ty: op, .. }
            | Rvalue::MakeBoundMethod { receiver: op, .. }
            | Rvalue::MakeVirtualBoundMethod { receiver: op, .. }
            | Rvalue::VirtualFieldAccess { receiver: op, .. }
            | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => {
                Self::collect_op_locals(op, limit, out);
            }
            Rvalue::BinaryOp { left, right, .. } => {
                Self::collect_op_locals(left, limit, out);
                Self::collect_op_locals(right, limit, out);
            }
            Rvalue::ConcatStrings(ops)
            | Rvalue::Array(_, ops)
            | Rvalue::Aggregate { fields: ops, .. }
            | Rvalue::MakeClosure { captures: ops, .. }
            | Rvalue::MakeVirtualFunction { type_args: ops, .. }
            | Rvalue::Heap { args: ops, .. } => {
                for op in ops {
                    Self::collect_op_locals(op, limit, out);
                }
            }
            Rvalue::Map(_, _, entries) => {
                for (k, v) in entries {
                    Self::collect_op_locals(k, limit, out);
                    Self::collect_op_locals(v, limit, out);
                }
            }
            Rvalue::IsOmitted(p)
            | Rvalue::Take(p)
            | Rvalue::Discriminant(p)
            | Rvalue::TypeTag(p)
            | Rvalue::Len(p) => Self::collect_place_base_local(p, limit, out),
            _ => {}
        }
    }

    fn collect_stmt_referenced_locals(
        stmt: &Statement<PreMir>,
        limit: usize,
        out: &mut Vec<Local>,
    ) {
        match &stmt.kind {
            StatementKind::Assign { destination, value } => {
                Self::collect_place_base_local(destination, limit, out);
                Self::collect_rvalue_locals(value, limit, out);
            }
            StatementKind::Intrinsic { args, .. } => {
                for a in args {
                    Self::collect_op_locals(a, limit, out);
                }
            }
            StatementKind::VirtualFieldStore {
                receiver, value, ..
            } => {
                Self::collect_op_locals(receiver, limit, out);
                Self::collect_op_locals(value, limit, out);
            }
            StatementKind::StoreGlobal { value, .. } => Self::collect_op_locals(value, limit, out),
            StatementKind::Phase(pre) => match pre {
                PreStmt::Construct { dest, rvalue, .. } => {
                    Self::collect_place_base_local(dest, limit, out);
                    Self::collect_rvalue_locals(rvalue, limit, out);
                }
                PreStmt::BeginBorrow { sources, .. } => {
                    for s in sources {
                        Self::collect_op_locals(s, limit, out);
                    }
                }
                PreStmt::DropLocal { local } if local.0 < limit => out.push(*local),
                PreStmt::ClosureBody { captures, .. } => {
                    for cap in captures {
                        Self::collect_op_locals(&cap.operand, limit, out);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn collect_term_referenced_locals(
        term: &Terminator<PreMir>,
        limit: usize,
        out: &mut Vec<Local>,
    ) {
        match term {
            Terminator::Branch { condition, .. } => Self::collect_op_locals(condition, limit, out),
            Terminator::NarrowBind { source, .. } => Self::collect_op_locals(source, limit, out),
            Terminator::Switch { discriminant, .. } => {
                Self::collect_op_locals(discriminant, limit, out);
            }
            Terminator::Call { callee, args, .. } | Terminator::CallValue { callee, args, .. } => {
                Self::collect_op_locals(callee, limit, out);
                for a in args {
                    Self::collect_op_locals(a, limit, out);
                }
            }
            Terminator::VirtualCall { args, .. } | Terminator::HeapCall { args, .. } => {
                for a in args {
                    Self::collect_op_locals(a, limit, out);
                }
            }
            Terminator::Throw { value } => Self::collect_op_locals(value, limit, out),
            Terminator::Await { future, .. } => Self::collect_place_base_local(future, limit, out),
            _ => {}
        }
    }

    fn lower_scope_expr(
        &mut self,
        expr_id: AstExprId,
        body: AstExprId,
        spawns: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        let scope_id = self.state.next_scope_id;
        self.state.next_scope_id += 1;

        self.state.scope_depth += 1;
        let future_ty =
            RuntimeTy::Future(Box::new(RuntimeTy::Unknown), Box::new(RuntimeTy::Unknown));
        let tasks_ty = RuntimeTy::List(Box::new(future_ty));
        let tasks = self.declare_pre_binding(
            None,
            tasks_ty,
            None,
            LocalKind::Own,
            false,
            Some(BorrowLocation::Expr(expr_id)),
        );
        self.builder.local_decl_mut(tasks).meta.is_synthetic_temp = true;
        self.builder.local_decl_mut(tasks).meta.may_drop = false;

        self.builder.push_pre_stmt(
            PreStmt::ScopeEnter {
                scope_id,
                tasks_local: tasks,
            },
            Some(BorrowLocation::Expr(expr_id)),
        );

        let depth = self.state.active_cleanups.len();
        self.state.active_cleanups.push(ActivePreCleanup::Scope {
            scope_id,
            expr: expr_id,
            tasks,
        });

        let body_ty = self.expr_ty(body)?;
        let value = self.checked_temp(body_ty.clone());
        let block_parts = match &self.body.exprs[body] {
            AstExpr::Block { stmts, tail_expr } => Some((stmts.clone(), *tail_expr)),
            _ => None,
        };
        if let Some((stmts, tail_expr)) = block_parts {
            self.lower_scoped_block_at_depth(body, &stmts, tail_expr, Place::local(value), depth)?;
        } else {
            self.lower_expr(body, Place::local(value))?;
            if !self.builder.is_current_terminated() {
                self.emit_pre_cleanups_to_depth(depth);
            }
            self.state.active_cleanups.truncate(depth);
        }
        self.state.scope_depth = self.state.scope_depth.saturating_sub(1);

        let _ = spawns;
        if !self.builder.is_current_terminated() && !matches!(body_ty, RuntimeTy::Never) {
            let body_tir = self
                .tir_expr_type(body)
                .cloned()
                .unwrap_or_else(|_| Tir2Ty::from(&body_ty));
            let mode = self.effective_access_mode(AccessMode::Own, &body_tir);
            self.assign_value(
                dest,
                PreOperand::place_with_mode(mode, Place::local(value)),
                &body_ty,
            );
        }
        Ok(())
    }

    /// Put the future a `spawn` just wrote into `future` on the list of the
    /// `scope` it belongs to, if it belongs to one.
    fn register_scope_task(&mut self, spawn: AstExprId, future: &Place) {
        let tasks = self
            .state
            .active_cleanups
            .iter()
            .rev()
            .find_map(|cleanup| match *cleanup {
                ActivePreCleanup::Scope { expr, tasks, .. } => match &self.body.exprs[expr] {
                    AstExpr::Scope { spawns, .. } if spawns.contains(&spawn) => Some(tasks),
                    _ => None,
                },
                ActivePreCleanup::Defer(_) | ActivePreCleanup::Local(_) => None,
            });
        let Some(tasks) = tasks else {
            return;
        };
        let length = self.temp(RuntimeTy::Int);
        self.builder.assign(
            Place::local(length),
            Rvalue::Heap {
                op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
                args: vec![
                    PreOperand::borrow_mut(Place::Local(tasks)),
                    PreOperand::borrow(future.clone()),
                ],
            },
        );
    }

    /// Every binding HIR registered in the scopes this body lowers has a
    /// local: the tripwire for a declaration site that bypassed
    /// `declare_binding`. Nested lambda subtrees are skipped — they are
    /// lowered in their own context, which runs this check when it builds —
    /// and so are the statements of `unlowered_block`, a desugared block the
    /// lowering replaced wholesale (a tagged template's static layout).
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
                let bid = BindingId::local(scope_id, binding_idx);
                assert!(
                    self.state.binding_locals.contains_key(&bid),
                    "lowering {} gave no local to `{}` (registered by {:?} in scope {scope_id:?})",
                    self.interner
                        .inline_callee_short_name(self.builder.callee()),
                    binding.name,
                    binding.site,
                );
            }
            if scope_id == root_scope {
                for (param_idx, name) in scope.params.iter().enumerate() {
                    assert!(
                        self.state
                            .binding_locals
                            .contains_key(&BindingId::parameter(scope_id, param_idx)),
                        "lowering {} gave no local to parameter `{name}`",
                        self.interner
                            .inline_callee_short_name(self.builder.callee()),
                    );
                }
            }
        }
    }

    fn expr_metadata_key(&self, expr_id: AstExprId) -> ExprMetadataKey {
        ExprMetadataKey::new(self.state.current_metadata_scope, expr_id)
    }

    fn pat_metadata_key(&self, pat_id: AstPatId) -> PatMetadataKey {
        (self.state.current_metadata_scope, pat_id)
    }

    fn tir_expr_type(&self, expr: AstExprId) -> Lowered<&Tir2Ty> {
        self.inference()
            .type_of_expr
            .get(&expr)
            .map(RuntimeTy::as_ty)
            .ok_or_else(|| self.internal_error("no type recorded for expression", expr))
    }

    fn tir_pat_type(&self, pat: AstPatId) -> Lowered<&Tir2Ty> {
        self.inference()
            .type_of_pat
            .get(&pat)
            .map(RuntimeTy::as_ty)
            .ok_or_else(|| MirInternalError {
                message: "no type recorded for pattern".to_string(),
                span: self.span_for_pat(pat).or_else(|| {
                    self.builder
                        .current_source_span
                        .and_then(|s| self.span_for_borrow_loc(s))
                }),
            })
    }

    fn tir_resolution(
        &self,
        expr: AstExprId,
    ) -> Option<&crate::inference_provider::MemberResolution<'db>> {
        self.inference().member_resolutions.get(&expr)
    }

    /// The interface view and field index a recorded member resolution carries
    /// when it is a virtual-field read — source or mounted interface alike; every
    /// other resolution kind is `None`. Authoritative, and preferred over
    /// re-deriving a view from the receiver's type: it is what the type checker
    /// actually resolved through, which is the only thing that answers a *union*
    /// receiver, where the serving interface is the one every arm shares and is
    /// not recoverable from the receiver type alone. The one projection both the
    /// expression road and the path ladder read the checker's answer through.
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

    /// The interface method `callee` names, with the view of the interface that
    /// declares it, when it is a virtual slot. The method twin of
    /// [`Self::virtual_field_view_of`].
    fn virtual_slot(callee: &MethodCallee<'_>) -> Option<(InterfaceTypeView, Name)> {
        let MethodCallee::Virtual { view, method, .. } = callee else {
            return None;
        };
        let Tir2Ty::Interface(tn, args, assoc) = view.as_ty() else {
            return None;
        };
        Some(((tn.clone(), args.clone(), assoc.clone()), method.clone()))
    }

    fn tir_virtual_field_view(&self, expr: AstExprId) -> Option<(InterfaceTypeView, u32)> {
        Self::virtual_field_view_of(self.tir_resolution(expr)?)
    }

    fn tir_is_exhaustive_match(&self, expr: AstExprId) -> bool {
        self.inference().is_exhaustive_match(expr)
    }

    fn tir_path(&self, expr: AstExprId) -> Option<&crate::inference_provider::ResolvedPath<'db>> {
        self.inference().path_resolutions.get(&expr)
    }

    fn tir_path_base_type(&self, expr: AstExprId) -> Option<&Tir2Ty> {
        Some(self.tir_path(expr)?.base_ty.as_ty())
    }

    fn tir_declared_base(&self, expr: AstExprId) -> Option<&PathBase<'db>> {
        match &self.tir_path(expr)?.base {
            PathBase::Local => None,
            base @ (PathBase::Global { .. } | PathBase::Variant { .. }) => Some(base),
        }
    }

    fn tir_path_segment_type(&self, expr: AstExprId, seg_idx: usize) -> Option<&Tir2Ty> {
        self.tir_path(expr)?
            .tys()
            .nth(seg_idx)
            .map(crate::ir::DeclRuntimeTy::as_ty)
    }

    fn tir_path_member_resolution(
        &self,
        expr: AstExprId,
        member_index: usize,
    ) -> Option<&crate::inference_provider::MemberResolution<'db>> {
        self.tir_path(expr)?.member_resolution(member_index)
    }

    fn tir_call_plan(&self, expr: AstExprId) -> Option<&crate::inference_provider::CallPlan> {
        self.inference().call_plans.get(&expr)
    }

    fn tir_type_binding(
        &self,
        stmt: AstStmtId,
    ) -> Option<&crate::inference_provider::ScopedTypeBinding> {
        self.inference().type_bindings.get(&stmt)
    }

    fn tir_truthy_condition(&self, expr: AstExprId) -> bool {
        self.inference().is_truthy_condition(expr)
    }

    fn convert_tir_ty_for_runtime(&self, ty: &Tir2Ty) -> RuntimeTy {
        // A leaf that names no declaration is its own normal form.
        if matches!(
            ty,
            Tir2Ty::Int
                | Tir2Ty::Bigint
                | Tir2Ty::Float
                | Tir2Ty::String
                | Tir2Ty::Bool
                | Tir2Ty::Null
                | Tir2Ty::Uint8Array
                | Tir2Ty::Literal(..)
                | Tir2Ty::Type
                | Tir2Ty::Resource
                | Tir2Ty::PromptAst
                | Tir2Ty::Unknown
                | Tir2Ty::Never
        ) {
            return self.runtime().convert(ty);
        }
        // Resolve associated-type projections against the bounds the compiler
        // knows statically; anything still symbolic — a `TypeVar` or a
        // projection off one — is kept faithfully so the runtime can resolve it
        // from the receiver's actual type. We deliberately do *not* erase type
        // variables: `RuntimeTy` carries them, and erasing to `unknown` would
        // throw away the information needed to resolve the type at run time.
        //
        // An effect parameter with no frame slot is erased first, so the
        // normal form is of the type MIR declares: a union the erasure gave
        // an `unknown` member is `unknown`.
        if let Some(converted) = self.facts.runtime_types.borrow().get(ty) {
            return converted.clone();
        }
        let erased = erase_slotless_effect_params(ty);
        let converted = self
            .runtime()
            .convert(&self.resolve_ty_projections(&erased));
        self.facts
            .runtime_types
            .borrow_mut()
            .insert(ty.clone(), converted.clone());
        converted
    }

    /// The interface *view* a receiver of this static type dispatches through, for
    /// the `member` being accessed — its own for an existential, its bound's for a
    /// type variable, its resolved bound's for a projection. `None` for concrete
    /// receivers.
    ///
    /// `member` is not optional: a dispatch view exists only to key a member access,
    /// and which view is correct depends on the member. A bound list is a
    /// *conjunction*, so under `T extends A & B` a member may be declared by either
    /// conjunct while the emitted `virtual_call` names just one interface. Choosing
    /// without the member — as this did while a bound could only be a single
    /// interface — keys the call on an interface that need not declare it, which the
    /// VM then cannot resolve.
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
        let viewer = baml_compiler2_hir::file_package::file_package(self.db, self.file).root;
        let determination = determine_member_interface(
            viewer,
            self.hir_facts(),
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
            // The checker resolved this call to a virtual slot, so it lowers
            // through the slot or not at all. Declining here would hand it to
            // the ordinary call road, which names the interface's own
            // DECLARATION of the method: a required method has no body to
            // call, and a default body would run in place of the
            // implementor's own method. A frame the checker's plan and the
            // interface's shape disagree about is an internal inconsistency.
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
                    // The dispatched road derives `Self` from the value of
                    // argument `self_arg`, so it needs only the interface VIEW
                    // (the static frame prefix); the method's own type args
                    // — scoped `let type T = …` slots included — are lowered by
                    // the virtual-call machinery itself.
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
                    self.emit_item_call_dispatched(
                        expr_id,
                        args,
                        dest,
                        &iface_tn,
                        &iface_args,
                        &method,
                        self_arg,
                    )?;
                    return Ok(true);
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
                let iface_method = self.interface_method_ref(interface, &method);
                self.emit_item_call_type_keyed(expr_id, callee, args, dest, rvalue, iface_method)?;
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
    ) -> Lowered<()> {
        let iface_method = self
            .interface_ref_of_type_name(iface_tn)
            .and_then(|iface| self.interface_method_ref(iface, method));
        let arg_operands =
            self.lower_call_arg_operands_with_callee(expr_id, None, args, iface_method, false)?;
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
        if let Some(m) = iface_method {
            let sig_info = call_sig_from_func_ref(self.db, m);
            self.meta
                .virtual_call_sigs
                .insert((method.to_string(), self_arg), sig_info);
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
        )?;
        Ok(())
    }

    fn emit_item_call_type_keyed(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: &Place,
        rvalue: PreRvalue,
        iface_method: Option<FunctionRef<'db>>,
    ) -> Lowered<()> {
        let direct = match &rvalue {
            Rvalue::Use(PreOperand::Constant(Constant::GenericFunction { func, type_args })) => {
                Some((*func, type_args.clone()))
            }
            Rvalue::Use(PreOperand::Constant(Constant::Function(func))) => {
                Some((*func, Vec::new()))
            }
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
                    PreOperand::copy(Place::local(local))
                })
                .collect();
            return self.emit_resolved_call(expr_id, func, type_args, args, dest);
        }
        let arg_operands = self.lower_call_arg_operands_with_callee(
            expr_id,
            Some(callee),
            args,
            iface_method,
            false,
        )?;
        let callable = self.checked_temp(self.expr_ty(callee)?);
        if let Some(m) = iface_method {
            let sig_info = call_sig_from_func_ref(self.db, m);
            self.meta.local_call_sigs.insert(callable, sig_info);
        }
        self.builder.assign(Place::local(callable), rvalue);
        self.emit_resolved_indirect_call(
            self.read_place_operand(Place::local(callable)),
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
                Some(resolved_function_value_pre(self.interner, *func, templates))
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

    /// The recorded instantiation frame of an interface-item reference,
    /// split per the interface's shape: the STATIC prefix `[Self] ++
    /// interface generics` (associated types are not slots; no surface
    /// syntax can make the prefix runtime — turbofish binds the method's
    /// OWN generics only), and the method's own type arguments as
    /// templates, read in the running frame — written static args and
    /// scoped runtime slots (`m<T>(…)` under `let type T = t`) alike, so
    /// neither shape can fall off this road.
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
    ) -> Option<PreRvalue> {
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
            return Some(resolved_function_value_pre(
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
                PreOperand::copy(Place::local(temp))
            })
            .collect();
        let to_template = |this: &Self, ty: &Tir2Ty| this.ty_to_template(ty, &generic_params);
        let iface_template = TyTemplateInterface {
            name: iface_tn,
            generics: prefix[1..=shape.interface_generics]
                .iter()
                .map(|ty| to_template(self, ty))
                .collect(),
            // Associated types are OUTPUTS of the impl match, never frame
            // slots (`own_start == 1 + interface_generics`) — dispatch keys
            // on head + args alone.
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
        callee_op: PreOperand,
        arg_operands: Vec<PreOperand>,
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

    /// BEP-044 wf3 #G7: for a *concrete* receiver whose
    /// Whether `tn` names an interface declaration, wherever it is declared.
    ///
    /// A direct question about the name, not a lookup in a set of known
    /// implementors: an interface with no implementors in this compilation is still
    /// an interface, and one with implementors elsewhere is not more of one.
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

    /// THE interface member resolution: what `member` means in `view`, and
    /// which interface of `view`'s `requires` closure says so.
    ///
    /// One walk answers every road's question ([`InterfaceMember`] is the full
    /// state space), so the call roads, the field roads, and the bound-method
    /// road cannot disagree about what a name is.
    ///
    /// `view`'s own interface is consulted first (BEP-044 member
    /// disambiguation: the receiver's interface picks its own version), then
    /// the nearest required ancestor. `requires` is a bound, not inheritance,
    /// so an ancestor-declared member is served by the implementor's separate
    /// impl of that ancestor — at the ancestor's own field index, and keyed on
    /// the ancestor for dispatch — which is why the answer carries the
    /// DECLARING view rather than the one asked about.
    fn resolve_interface_member(&self, view: &InterfaceTypeView, member: &Name) -> InterfaceMember {
        let found = |declaring: InterfaceTypeView, declared| match declared {
            DeclaredMember::Method => InterfaceMember::Method,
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

    fn expr_ty(&self, expr_id: AstExprId) -> Lowered<RuntimeTy> {
        Ok(self.convert_tir_ty_for_runtime(self.tir_expr_type(expr_id)?))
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

    /// The type-argument templates of an object literal: its written type
    /// args as TIR resolved them (the call plan keyed at the expression), or,
    /// for `Box { … }`, the class type TIR inferred for it. Never re-lowered
    /// from syntax (TIR binds each `T` at its lexical position so `defer`
    /// bodies replayed under shadowing `let type` bindings keep their
    /// original `ParamTy`).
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

    fn path_base_ty(&self, expr_id: AstExprId) -> Option<RuntimeTy> {
        self.tir_path_base_type(expr_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    fn value_base_constant(&mut self, expr_id: AstExprId) -> Lowered<Option<Constant>> {
        let Some(base) = self.tir_path(expr_id).map(|p| p.base.clone()) else {
            return Ok(None);
        };
        Ok(match base {
            PathBase::Local => None,
            PathBase::Global { binding, .. } => {
                Some(Constant::GlobalItem(self.interner.intern_global(binding)))
            }
            PathBase::Variant {
                enum_loc, variant, ..
            } => Some(self.variant_constant(enum_loc, &variant)?),
        })
    }

    fn load_value_base(&mut self, expr_id: AstExprId) -> Lowered<Option<Local>> {
        let Some(base) = self.value_base_constant(expr_id)? else {
            return Ok(None);
        };
        let is_global = matches!(base, Constant::GlobalItem(_));
        let global_name = if let Some(PathBase::Global { segments: n, .. }) =
            self.tir_path(expr_id).map(|p| &p.base)
            && let AstExpr::Path(segs) = &self.body.exprs[expr_id]
            && *n > 0
            && segs.len() >= *n
        {
            Some(segs[*n - 1].clone())
        } else {
            None
        };
        let base_ty = self.path_base_ty(expr_id).ok_or_else(|| {
            self.internal_error("the checker recorded no type for a path's base", expr_id)
        })?;
        let base_local = self.checked_temp(base_ty.clone());
        if is_global {
            let decl = self.builder.local_decl_mut(base_local);
            decl.name.clone_from(&global_name);
            decl.meta.is_global = true;
            decl.meta.kind = LocalKind::Borrow;
            decl.meta.may_drop = false;
        }
        self.assign_constant(Place::local(base_local), base);
        // Hand out a *materialized* copy rather than the first temp.
        // The first temp is defined as the `Use` of a constant,
        // which emit's analysis classifies as a pure constant and virtualizes —
        // it is re-emitted at each use instead of being stored. Every consumer
        // that takes an `PreOperand` is fine with that, which is why `v.join(…)`,
        // `m.keys()` and every other container method work off the first temp.
        // `Rvalue::Len` is the one consumer that takes a `Place`, and a
        // virtualized place does not survive that road — `v.length()` read a
        // slot nothing had written and the VM reported the null as `any`. The
        // copy is an ordinary defined local, so the place is real.
        let materialized = self.checked_temp(base_ty);
        if is_global {
            let decl = self.builder.local_decl_mut(materialized);
            decl.name = global_name;
            decl.meta.is_global = true;
            decl.meta.kind = LocalKind::Borrow;
            decl.meta.may_drop = false;
        }
        let base_op = self.read_place_operand(Place::local(base_local));
        self.assign_operand(Place::local(materialized), base_op);
        Ok(Some(materialized))
    }

    fn path_segment_ty(&self, expr_id: AstExprId, seg_idx: usize) -> Option<RuntimeTy> {
        self.tir_path_segment_type(expr_id, seg_idx)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    fn span_for_expr(&self, expr_id: AstExprId) -> Option<baml_base::Span> {
        let sm = self.source_map?;
        let range = sm.expr_span(expr_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }

    fn span_for_pat(&self, pat_id: AstPatId) -> Option<baml_base::Span> {
        let sm = self.source_map?;
        let range = sm.pattern_span(pat_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }

    fn span_for_stmt(&self, stmt_id: AstStmtId) -> Option<baml_base::Span> {
        let sm = self.source_map?;
        let range = sm.stmt_span(stmt_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn build_pre_mir_function(&mut self) -> Lowered<(MirBody<PreMir>, PreMirMeta)> {
        let func_loc = self
            .func_loc
            .expect("build_pre_mir_function called on non-function LoweringContext");
        let signature = baml_compiler2_hir_ty::lower::function_signature(self.db, func_loc);
        let lends_ret_mut = signature.lends.as_ref().map(|l| l.ret_mut);
        self.state.lends_ret_mut = lends_ret_mut;
        let sig_ty = baml_compiler2_hir_ty::callable::function_signature_ty(self.db, func_loc);
        self.meta.fn_lends = signature
            .lends
            .as_ref()
            .map(|l| lends_clause_info_from_tir(self.db, l, &sig_ty.params));
        self.meta.fn_ret_is_copy = is_copy_tir_type(self.db, &signature.ret);
        self.collect_extra_cell_bindings(lends_ret_mut == Some(true));

        let ret_ty = self.convert_tir_ty_for_runtime(&signature.ret);
        let decl_ret_ty = if lends_ret_mut == Some(true) {
            RuntimeTy::Unknown
        } else {
            ret_ty.clone()
        };
        let ret = self.declare_local(Some(Name::new("_0")), decl_ret_ty);
        self.meta.set_local_tir_ty(ret, Some(signature.ret.clone()));
        if lends_ret_mut == Some(true) {
            self.builder.record_checked_unknown(ret);
        }

        let func_data = baml_compiler2_hir::item_data::function_data(self.db, func_loc);
        let func_span = baml_compiler2_hir::item_data::function_source_map(self.db, func_loc).span;
        if let Some(bcu_span) = self
            .interner
            .intern_span(baml_base::Span::new(self.file.file_id(self.db), func_span))
        {
            self.builder.set_span(bcu_span);
            self.meta.body_span = Some(bcu_span);
        }

        let parameter_defaults =
            baml_compiler2_hir::signature::function_parameter_defaults(self.db, func_loc);

        self.state.suppress_owned_drops =
            lang_function(self.db, baml_base::LangPackage::Baml, &[], "_drop_dynamic")
                == Some(DeclRef::Source(func_loc));
        self.meta.suppress_owned_drops = self.state.suppress_owned_drops;

        let is_clone_copy =
            lang_function(self.db, baml_base::LangPackage::Baml, &[], "_clone_copy")
                == Some(DeclRef::Source(func_loc));
        if is_clone_copy {
            self.meta.fn_ret_is_copy = true;
        }

        let mut takes_never = false;
        for (param_idx, param) in signature.params.iter().enumerate() {
            let param_ty = self.convert_tir_ty_for_runtime(&param.ty);
            takes_never |= matches!(param_ty, RuntimeTy::Never);
            let param_bid = BindingId::parameter(self.state.current_scope, param_idx);
            let has_default = parameter_defaults.param_default(param_idx).is_some();
            let param_local = if has_default {
                let local = self.declare_maybe_omitted(param_ty, &param.ty, param.ownership);
                self.binding_tir_types.insert(param_bid, param.ty.clone());
                self.state.binding_locals.insert(param_bid, local);
                local
            } else if self.callee_param_needs_slot_ref(func_loc, param_idx) {
                let local = self.declare_parameter(
                    param_idx,
                    &param.name,
                    RuntimeTy::Unknown,
                    param.ty.clone(),
                    param.ownership,
                );
                self.builder.record_checked_unknown(local);
                self.state
                    .slot_ref_bindings
                    .insert(param_bid, param_ty.clone());
                self.meta.slot_ref_locals.insert(local, param_ty);
                local
            } else {
                self.declare_parameter(
                    param_idx,
                    &param.name,
                    param_ty,
                    param.ty.clone(),
                    param.ownership,
                )
            };
            if is_clone_copy {
                self.builder.local_decl_mut(param_local).meta.is_copy = true;
                self.builder.local_decl_mut(param_local).meta.may_drop = false;
            }
            if matches!(
                param.ownership,
                baml_type::ParamOwnership::Look | baml_type::ParamOwnership::Mut
            ) {
                self.state.borrowed_params.insert(param_bid);
            }
            if param.name.as_str() == "self" {
                self.self_binding = Some(param_bid);
            }
        }

        if let Some(tmb_kind) = func_data.trust_me_bro {
            self.meta.is_inline_mir = true;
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
            let parsed_res = crate::parse::parse_pre_mir_body_text(
                &mir_text,
                preseeded_locals.clone(),
                &type_param_names,
            )
            .and_then(|body| {
                crate::parse::validate_trust_me_bro_kind(&body, tmb_kind)?;
                Ok(body)
            });
            let mut parsed_body = match parsed_res {
                Ok(body) => body,
                Err(err) => {
                    let message = format!(
                        "invalid `//baml:trust_me_bro` MIR in `{}`: {err}",
                        func_data.name
                    );
                    if self.lenient_for_borrowck {
                        let mut bb0 = BasicBlock::new(BlockId(0));
                        bb0.statements.push(Statement {
                            kind: StatementKind::Phase(PreStmt::SurfaceError {
                                id: baml_compiler2_borrowck::DiagnosticId::LoweringError,
                                message,
                            }),
                            span: Some(BorrowLocation::FunctionHeader),
                        });
                        bb0.terminator = Some(Terminator::Unreachable);
                        let err_body = MirBody {
                            blocks: vec![bb0],
                            entry: BlockId(0),
                            locals: preseeded_locals,
                            captures: Vec::new(),
                        };
                        let meta =
                            std::mem::replace(&mut self.meta, PreMirMeta::new(String::new()));
                        return Ok((err_body, meta));
                    }
                    return Err(MirInternalError {
                        message,
                        span: Some(baml_base::Span::new(self.file.file_id(self.db), func_span)),
                    });
                }
            };
            // Sync local TIR types for any additional locals parsed from inline MIR.
            for idx in 0..parsed_body.locals.len() {
                let l = Local(idx);
                if self
                    .meta
                    .local_tir_tys
                    .get(idx)
                    .and_then(Option::as_ref)
                    .is_none()
                {
                    let rt = self
                        .interner
                        .resolve_runtime_ty_hir(&parsed_body.locals[idx].ty);
                    let tir = Tir2Ty::from(&rt);
                    let is_copy = is_clone_copy || is_copy_tir_type(self.db, &tir);
                    let may_drop =
                        !self.state.suppress_owned_drops && tir_type_may_drop(self.db, &tir);
                    parsed_body.locals[idx].meta.is_copy = is_copy;
                    parsed_body.locals[idx].meta.may_drop = may_drop;
                    self.meta.set_local_tir_ty(l, Some(tir));
                }
            }
            if !self.is_inline_lowering {
                for block in &mut parsed_body.blocks {
                    for stmt in &mut block.statements {
                        if let StatementKind::Assign { value, .. } = &mut stmt.kind
                            && matches!(value, Rvalue::Site(SiteToken::Package))
                        {
                            *value = Rvalue::PackageConst(baml_type::wire::DepSlot::SELF);
                        }
                    }
                }
            }
            let meta = std::mem::replace(&mut self.meta, PreMirMeta::new(String::new()));
            return Ok((parsed_body, meta));
        }

        self.open_body();
        if takes_never {
            self.never_entered();
        }

        self.lower_default_parameter_prologue(func_data, signature, parameter_defaults)?;
        self.lower_trace_hook_prologue(func_loc)?;
        self.lower_drop_guard_prologue(func_loc, ret);

        if let Some(root) = self.body.root_expr {
            self.lower_body_root(root, ret, ret_ty, lends_ret_mut)?;
        } else {
            self.assign_constant(Place::local(ret), Constant::Null);
        }

        self.close_body(self.state.current_scope, None);
        let pre_body = self.take_builder().build_body();
        let meta = std::mem::replace(&mut self.meta, PreMirMeta::new(String::new()));
        Ok((pre_body, meta))
    }

    fn open_body(&mut self) {
        let entry = self.builder.create_block();
        self.state.exit_block = self.builder.create_block();
        self.builder.set_current_block(entry);
    }

    fn close_body(&mut self, scope: FileScopeId, skipped: Option<AstExprId>) {
        if !self.builder.is_current_terminated() {
            self.emit_pre_cleanups_to_depth(0);
            self.builder.goto(self.state.exit_block);
        }
        self.state.active_cleanups.clear();
        self.builder.set_current_block(self.state.exit_block);
        self.builder.return_();
        if cfg!(debug_assertions)
            && !self.lenient_for_borrowck
            && !matches!(self.state.current_metadata_scope, MetadataScope::TagArg(_))
        {
            self.verify_bindings_recorded(scope, skipped);
        }
    }

    fn take_builder(&mut self) -> MirBuilder<PreMir> {
        let empty = MirBuilder::<PreMir>::new(self.builder.callee().clone(), 0);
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

    fn lower_drop_guard_prologue(&mut self, function: FunctionLoc<'db>, ret: Local) {
        if !baml_compiler2_hir_ty::layout::is_drop_finalizer(self.db, function) {
            return;
        }
        let Some(self_local) = self.self_local() else {
            return;
        };
        let Some(begin_fn) =
            lang_function(self.db, baml_base::LangPackage::Baml, &[], "_drop_begin")
        else {
            return;
        };
        let begin_id = self.interner.intern_func(begin_fn);
        let first_call = self.temp(RuntimeTy::Bool);
        let check_block = self.builder.create_block();
        let body_block = self.builder.create_block();
        let bail_block = self.builder.create_block();
        let self_arg = self.read_place_operand(self.value_place(self_local));
        self.builder.call(
            PreOperand::Constant(Constant::Function(begin_id)),
            vec![self_arg],
            Place::local(first_call),
            check_block,
        );
        self.builder.set_current_block(check_block);
        self.builder.branch(
            PreOperand::copy(Place::Local(first_call)),
            body_block,
            bail_block,
        );
        self.builder.set_current_block(bail_block);
        self.assign_constant(Place::local(ret), Constant::Null);
        self.builder.goto(self.state.exit_block);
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
        let settings_op = self.read_place_operand(Place::Local(settings));
        self.assign_null_test(Place::local(disabled), settings_op, false);
        let invoke = self.builder.create_block();
        let finish = self.builder.create_block();
        let body = self.builder.create_block();
        self.builder
            .branch(PreOperand::copy(Place::Local(disabled)), body, invoke);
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
            args.push(PreOperand::copy(Place::Local(local)));
        }
        for arg in &plan.arguments {
            args.push(match arg {
                HookArgument::Default => PreOperand::Constant(Constant::OmittedArg),
                HookArgument::Settings => self.read_place_operand(Place::Local(settings)),
                HookArgument::Target(index) => {
                    let local = self.state.binding_locals
                        [&BindingId::parameter(self.state.current_scope, *index)];
                    self.read_place_operand(self.value_place(local))
                }
            });
        }
        let result_ty = self.convert_tir_ty_for_runtime(&plan.return_ty);
        let result = self.temp(result_ty);
        let plan_func_id = self.interner.intern_func(plan.function);
        self.builder.call_with_type_args(
            PreOperand::Constant(Constant::Function(plan_func_id)),
            args,
            plan.type_args.len(),
            false,
            Place::local(result),
            finish,
        );
        self.builder.set_current_block(finish);
        let result_arg = self.read_place_operand(Place::Local(result));
        self.builder.push_statement(
            StatementKind::Intrinsic {
                op: IntrinsicOp::ApplyTraceHook,
                args: vec![result_arg],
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
        signature: &'db baml_compiler2_hir_ty::lower::FunctionSignature,
        parameter_defaults: &'db baml_compiler2_hir::signature::FunctionParameterDefaults,
    ) -> Lowered<()> {
        if (0..func_data.params.len()).all(|i| parameter_defaults.param_default(i).is_none()) {
            return Ok(());
        }
        // The defaults share an arena of their own.
        let Some(defaults_inf) = self.tables.parameter_defaults() else {
            return Err(
                self.internal_error_here("a parameter default in an owner with no parameters")
            );
        };
        let defaults = &parameter_defaults.defaults;
        let bare_defaults = with_bare_value_bases(Cow::Owned(defaults.exprs.clone()), defaults_inf);
        let saved_body = std::mem::replace(&mut self.body, bare_defaults);
        let saved_source_map = self.source_map.replace(&defaults.source_map);
        let saved_metadata_scope = std::mem::replace(
            &mut self.state.current_metadata_scope,
            MetadataScope::ParameterDefault(self.state.current_scope),
        );
        let saved_use_defaults = std::mem::replace(&mut self.use_defaults_inference, true);

        for (index, param) in func_data.params.iter().enumerate() {
            let Some(default_ref) = parameter_defaults.param_default(index) else {
                continue;
            };

            let binding = BindingId::parameter(self.state.current_scope, index);
            let Some(&param_local) = self.state.binding_locals.get(&binding) else {
                unreachable!("every parameter is declared before the prologue")
            };
            let ty = self.local_decl_ty(param_local);
            let param_tir = signature
                .params
                .get(index)
                .map(|p| p.ty.clone())
                .unwrap_or_else(|| Tir2Ty::from(&ty));
            let ownership = signature
                .params
                .get(index)
                .map_or(baml_type::ParamOwnership::Look, |p| p.ownership);
            let is_borrowed_param = matches!(
                ownership,
                baml_type::ParamOwnership::Look | baml_type::ParamOwnership::Mut
            );
            let local_kind = match ownership {
                baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last => LocalKind::Own,
                baml_type::ParamOwnership::Look => LocalKind::Borrow,
                baml_type::ParamOwnership::Mut => LocalKind::BorrowMut,
            };
            let captured = self.binding_needs_cell(binding);
            let param_is_copy = is_copy_tir_type(self.db, &param_tir);
            let param_allows_null = matches!(ty, RuntimeTy::Unknown | RuntimeTy::Null)
                || matches!(&ty, RuntimeTy::Union(ms) if ms.iter().any(|m| matches!(m, RuntimeTy::Null)));
            let default_holder = if is_borrowed_param && !param_is_copy {
                let holder_tir = if param_allows_null {
                    param_tir.clone()
                } else {
                    Tir2Ty::optional(param_tir.clone())
                };
                let holder_ty = self.convert_tir_ty_for_runtime(&holder_tir);
                let holder = self.declare_pre_binding(
                    None,
                    holder_ty.clone(),
                    Some(holder_tir),
                    LocalKind::Own,
                    false,
                    Some(BorrowLocation::FunctionHeader),
                );
                self.builder.local_decl_mut(holder).meta.is_synthetic_temp = true;
                self.builder.local_decl_mut(holder).meta.owns_fresh = true;
                self.state
                    .active_cleanups
                    .push(ActivePreCleanup::Local(holder));
                Some((holder, holder_ty, param_allows_null))
            } else {
                None
            };
            let value = self.declare_pre_binding(
                Some(param.name.clone()),
                ty.clone(),
                Some(param_tir.clone()),
                local_kind,
                captured,
                Some(BorrowLocation::FunctionHeader),
            );
            // Make sure default params are treated as parameters for lend/escape checks if borrowed.
            if is_borrowed_param {
                self.builder.local_decl_mut(value).meta.is_param = true;
                if default_holder.is_some() {
                    // Emit `StorageDead(value)` BEFORE `StorageDead(holder)` in LIFO order
                    // so `value`'s borrow of `holder` ends before `holder` drops at exit.
                    self.state
                        .active_cleanups
                        .push(ActivePreCleanup::Local(value));
                }
            }
            self.binding_tir_types.insert(binding, param_tir);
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
                PreOperand::copy(Place::local(test_local)),
                default_block,
                passed_block,
            );

            self.builder.set_current_block(default_block);
            let value_place = self.value_place(value);
            if let Some((holder, holder_ty, allows_null)) = default_holder.clone() {
                let borrow_mode = if ownership == baml_type::ParamOwnership::Mut {
                    AccessMode::BorrowMut
                } else {
                    AccessMode::Borrow
                };
                if allows_null {
                    self.lower_expr_with_mode(
                        default_ref.expr(),
                        Place::local(holder),
                        AccessMode::Own,
                    )?;
                    if !self.builder.is_current_terminated() {
                        self.builder.assign(
                            value_place.clone(),
                            Rvalue::Use(PreOperand::place_with_mode(
                                borrow_mode,
                                Place::local(holder),
                            )),
                        );
                        self.builder.goto(next_block);
                    }
                } else {
                    let default_tmp = self.checked_temp(ty.clone());
                    self.lower_expr_with_mode(
                        default_ref.expr(),
                        Place::local(default_tmp),
                        AccessMode::Own,
                    )?;
                    if !self.builder.is_current_terminated() {
                        self.assign_value(
                            Place::local(holder),
                            PreOperand::own(Place::local(default_tmp)),
                            &ty,
                        );
                        let dead_bb = self.builder.create_block();
                        let ok_bb = self.builder.create_block();
                        self.emit_null_test(holder, dead_bb, ok_bb);
                        self.builder.set_current_block(dead_bb);
                        self.builder.unreachable();
                        self.builder.set_current_block(ok_bb);
                        self.assign_value(
                            value_place.clone(),
                            PreOperand::place_with_mode(borrow_mode, Place::local(holder)),
                            &holder_ty,
                        );
                        self.builder.goto(next_block);
                    }
                }
            } else {
                self.lower_expr_with_mode(
                    default_ref.expr(),
                    value_place.clone(),
                    AccessMode::Own,
                )?;
                if !self.builder.is_current_terminated() {
                    self.builder.goto(next_block);
                }
            }

            self.builder.set_current_block(passed_block);
            if let Some((holder, _, _)) = default_holder {
                self.assign_constant(Place::local(holder), Constant::Null);
                self.builder
                    .push_pre_stmt(PreStmt::InitLocal { local: holder }, None);
            }
            self.builder
                .assign(value_place, Rvalue::Take(Place::local(param_local)));
            self.builder.goto(next_block);

            self.builder.set_current_block(next_block);
        }

        self.use_defaults_inference = saved_use_defaults;
        self.state.current_metadata_scope = saved_metadata_scope;
        self.source_map = saved_source_map;
        self.body = saved_body;
        Ok(())
    }

    fn lower_let_body_inner(&mut self) -> Lowered<(MirBody<PreMir>, PreMirMeta)> {
        let value_ty = self.let_loc.and_then(|binding| {
            if self.lenient_for_borrowck {
                if let_body(self.db, binding).is_none() {
                    return Some(RuntimeTy::Null);
                }
                let value = baml_compiler2_hir_ty::globals::global_value_type(self.db, binding)?;
                let root = file_package(self.db, binding.file(self.db)).root;
                let facts = baml_compiler2_hir_ty::facts::Facts::new(self.db, root);
                let normalized = baml_type::normalize::normalize(&value, &facts);
                Some(
                    self.runtime()
                        .convert(&erase_slotless_effect_params(&normalized)),
                )
            } else {
                global_runtime_type(self.db, binding)
            }
        });
        let ret_ty = match (value_ty, self.body.root_expr) {
            (Some(value), _) => value,
            (None, Some(root)) => {
                if self.lenient_for_borrowck {
                    RuntimeTy::Unknown
                } else {
                    return Err(
                        self.internal_error("the checker recorded no type for this global", root)
                    );
                }
            }
            (None, None) => RuntimeTy::Null,
        };
        self.meta.fn_ret_is_copy = is_copy_tir_type(self.db, &Tir2Ty::from(&ret_ty));
        let ret = self.declare_local(Some(Name::new("_0")), ret_ty);

        self.open_body();
        let is_test_list = self.let_loc.is_some_and(|loc| {
            baml_compiler2_hir::item_data::let_data(self.db, loc).origin
                == baml_compiler2_ast::LetOrigin::TestList
        });
        if let Some(root) = self.body.root_expr {
            if is_test_list {
                self.with_view_context(true, |this| this.lower_expr(root, Place::local(ret)))?;
            } else {
                self.lower_expr(root, Place::local(ret))?;
            }
        } else {
            self.assign_constant(Place::local(ret), Constant::Null);
        }
        self.close_body(self.state.current_scope, None);
        let body = self.take_builder().build_body();
        let meta = std::mem::replace(&mut self.meta, PreMirMeta::new(String::new()));
        Ok((body, meta))
    }

    fn lower_tag_thunk_inner(
        &mut self,
        tag: &baml_compiler2_hir_ty::tags::ResolvedTag<'db>,
    ) -> Lowered<(MirBody<PreMir>, PreMirMeta)> {
        let ret_ty = RuntimeTy::Class(tag.tag_class.clone(), Box::new([]));
        let ret = self.declare_local(Some(Name::new("_0")), ret_ty);

        self.open_body();

        let mut args = Vec::with_capacity(tag.param_args.len());
        for param_arg in &tag.param_args {
            let operand = match param_arg {
                None => PreOperand::Constant(Constant::OmittedArg),
                Some(expr_id) => self.lower_to_operand(*expr_id)?,
            };
            args.push(operand);
        }

        let build_fn_id = self.interner.intern_func(tag.build_tag);
        let done_block = self.builder.create_block();
        self.builder.call(
            PreOperand::Constant(Constant::Function(build_fn_id)),
            args,
            Place::local(ret),
            done_block,
        );
        self.builder.set_current_block(done_block);

        self.close_body(self.state.current_scope, None);
        let body = self.take_builder().build_body();
        let meta = std::mem::replace(&mut self.meta, PreMirMeta::new(String::new()));
        Ok((body, meta))
    }

    /// Lower a lambda expression into a nested `MirBody<PreMir>` + `PreLambdaMeta`
    /// and emit a `PreStmt::ClosureBody` assigning into `dest`.
    fn lower_lambda(
        &mut self,
        func_def: &baml_compiler2_ast::LambdaDef,
        expr_id: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        use baml_compiler2_ast::{CaptureMode, LambdaKind};
        use baml_compiler2_borrowck::PrePathSeg;

        let lambda_callee = InlineCallee::Synthetic {
            parent: Box::new(self.builder.callee().clone()),
            kind: SyntheticKind::Lambda,
            ordinal: self.synthetic_ordinals.next(SyntheticKind::Lambda),
        };
        let lambda_definition_span = self.span_for_expr(expr_id);
        let lambda_bcu_span = lambda_definition_span.and_then(|s| self.interner.intern_span(s));
        let lambda_scope_id = self
            .closure_scope(expr_id)
            .unwrap_or(self.state.current_scope);

        let Some(lambda_root) = func_def.body else {
            return Err(self.internal_error("lambda without body", expr_id));
        };

        // Inference owns every signature slot, whether written or omitted.
        let (fn_kind, param_types, return_type, lends_clause, throws_type) = match self
            .tir_expr_type(expr_id)?
            .clone()
        {
            Tir2Ty::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => (kind, params, *ret, lends, *throws),
            _ => {
                if self.lenient_for_borrowck {
                    (
                        baml_type::ClosureKind::Shared,
                        Vec::new().into(),
                        Tir2Ty::Unknown,
                        None,
                        Tir2Ty::Never,
                    )
                } else {
                    return Err(self
                        .internal_error("TIR recorded no function type for this lambda", expr_id));
                }
            }
        };
        let is_spawn = func_def.kind == LambdaKind::Spawn;
        let is_global_spawn = func_def.kind == LambdaKind::GlobalSpawn;
        let is_once_or_spawn =
            fn_kind == baml_type::ClosureKind::Once || is_spawn || is_global_spawn;

        // Gather HIR captures in scope order + explicit capture annotations from `|mode path|`.
        let hir_captures: Vec<(Name, BindingId)> = file_semantic_index(self.db, self.file)
            .scope_bindings
            .get(lambda_scope_id.index() as usize)
            .map(|sb| sb.captures.clone())
            .unwrap_or_default();

        // Build per-binding capture mode & allowed_mut_paths map from `func_def.captures`.
        let mut explicit_by_name: FxHashMap<Name, Vec<(usize, CaptureMode, Vec<PrePathSeg>)>> =
            FxHashMap::default();
        for (cap_idx, item) in func_def.captures.iter().enumerate() {
            if let Some(root) = item.path.first() {
                let segs: Vec<PrePathSeg> = item
                    .path
                    .iter()
                    .skip(1)
                    .map(|s| PrePathSeg::Field(s.clone()))
                    .collect();
                explicit_by_name
                    .entry(root.clone())
                    .or_default()
                    .push((cap_idx, item.mode, segs));
            }
        }

        let is_non_escaping_once_arg = std::mem::take(&mut self.state.in_non_escaping_once_arg)
            && is_once_or_spawn
            && !is_global_spawn;

        // Snapshot parent binding info for each HIR capture BEFORE entering child closure.
        let mut parent_cap_meta: Vec<ParentCapMeta> = Vec::with_capacity(hir_captures.len());
        for (name, bid) in &hir_captures {
            let explicit = explicit_by_name.get(name);
            let mode = explicit.map_or(CaptureMode::Look, |v| {
                if v.iter().any(|(_, m, _)| *m == CaptureMode::Own) {
                    CaptureMode::Own
                } else if v.iter().any(|(_, m, _)| *m == CaptureMode::Mut) {
                    CaptureMode::Mut
                } else {
                    CaptureMode::Look
                }
            });
            let allowed_mut_paths = if mode == CaptureMode::Mut {
                let mut paths: Vec<Vec<PrePathSeg>> = explicit
                    .into_iter()
                    .flatten()
                    .filter(|(_, m, _)| *m == CaptureMode::Mut)
                    .map(|(_, _, segs)| segs.clone())
                    .collect();
                if paths.is_empty() || paths.iter().any(Vec::is_empty) {
                    None
                } else {
                    paths.sort_by_key(Vec::len);
                    Some(paths)
                }
            } else {
                None
            };
            let is_frozen_own = mode == CaptureMode::Own && !is_once_or_spawn;
            let rt_ty = self
                .binding_types
                .get(bid)
                .cloned()
                .unwrap_or(RuntimeTy::Unknown);
            let tir_ty = self.binding_tir_types.get(bid).cloned();
            parent_cap_meta.push((
                name.clone(),
                *bid,
                mode,
                allowed_mut_paths,
                is_frozen_own,
                tir_ty,
                rt_ty,
            ));
        }

        let closure = self.enter_closure(
            lambda_callee.clone(),
            lambda_scope_id,
            func_def.params.len(),
        );
        if let Some(bcu_span) = lambda_bcu_span {
            self.builder.set_span(bcu_span);
            self.meta.body_span = Some(bcu_span);
        }

        let sig_frame_params = self.enclosing_generic_params();
        let sig_template = |this: &Self, tir_ty: &Tir2Ty| {
            tir2_to_template(tir_ty, &this.runtime(), &sig_frame_params)
        };
        let lambda_has_lends = lends_clause.is_some();
        let lambda_lends_ret_mut = lends_clause.as_ref().map(|l| l.ret_mut);
        self.state.lends_ret_mut = lambda_lends_ret_mut;
        self.meta.fn_ret_is_copy = is_copy_tir_type(self.db, &return_type);
        self.meta.fn_lends = lends_clause
            .as_ref()
            .map(|lends| lends_clause_info_from_tir(self.db, lends, &param_types));
        self.collect_extra_cell_bindings(lambda_lends_ret_mut == Some(true));
        let lambda_param_ownership: Vec<baml_type::ParamOwnership> =
            param_types.iter().map(|p| p.ownership).collect();
        if !self.lenient_for_borrowck && param_types.len() != func_def.params.len() {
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
        let decl_ret_local_ty = if lambda_lends_ret_mut == Some(true) {
            RuntimeTy::Unknown
        } else {
            ret_local_ty.clone()
        };

        let ret = self.declare_local(Some(Name::new("_0")), decl_ret_local_ty);
        self.meta.set_local_tir_ty(ret, Some(return_type));
        if lambda_lends_ret_mut == Some(true) {
            self.builder.record_checked_unknown(ret);
        }

        let sig_param_names: Vec<String> = (param_types.iter())
            .map(|param| param.name.as_ref().map(ToString::to_string))
            .map(Option::unwrap_or_default)
            .collect();
        let mut sig_param_types = Vec::with_capacity(func_def.params.len());
        let mut sig_display_param_types = Vec::with_capacity(func_def.params.len());
        let mut takes_never = false;
        for (param_idx, param) in func_def.params.iter().enumerate() {
            let tir_ty = param_types
                .get(param_idx)
                .map_or(Tir2Ty::Unknown, |p| p.ty.clone());
            let ownership = param_types
                .get(param_idx)
                .map_or(baml_type::ParamOwnership::Look, |p| p.ownership);
            let param_ty = self.convert_tir_ty_for_runtime(&tir_ty);
            sig_param_types.push(sig_template(self, &tir_ty));
            sig_display_param_types.push(tir_ty.render_with(&self.display_viewpoint()));
            takes_never |= matches!(param_ty, RuntimeTy::Never);
            let param_bid = BindingId::parameter(self.state.current_scope, param_idx);
            if ownership == baml_type::ParamOwnership::Mut {
                let local = self.declare_parameter(
                    param_idx,
                    &param.name,
                    RuntimeTy::Unknown,
                    tir_ty,
                    ownership,
                );
                self.builder.record_checked_unknown(local);
                self.state
                    .slot_ref_bindings
                    .insert(param_bid, param_ty.clone());
                self.meta.slot_ref_locals.insert(local, param_ty);
            } else {
                self.declare_parameter(param_idx, &param.name, param_ty, tir_ty, ownership);
            }
            if matches!(
                ownership,
                baml_type::ParamOwnership::Look | baml_type::ParamOwnership::Mut
            ) {
                self.state.borrowed_params.insert(param_bid);
            }
        }
        let sig_throws_type = sig_template(self, &throws_type);

        // Declare shadow locals for every capture so Stage 2 (`check.rs`) checks
        // captured accesses (`allowed_mut_paths`, `is_frozen_own`, `UseAfterMove`,
        // `CaptureNeedsMutMark`, `binding_lifetime`) directly in the child body!
        for (name, _bid, mode, allowed_mut_paths, is_frozen_own, tir_ty, rt_ty) in &parent_cap_meta
        {
            let eff_tir = tir_ty.clone().unwrap_or_else(|| Tir2Ty::from(rt_ty));
            let is_copy = is_copy_tir_type(self.db, &eff_tir);
            let may_drop = *mode == CaptureMode::Own
                && is_once_or_spawn
                && !self.state.suppress_owned_drops
                && tir_type_may_drop(self.db, &eff_tir);
            let kind = match mode {
                CaptureMode::Own => LocalKind::Own,
                CaptureMode::Mut => LocalKind::BorrowMut,
                CaptureMode::Look => LocalKind::Borrow,
            };
            let seq = self.alloc_decl_seq();
            let mut shadow_meta = PreLocalMeta::param(kind, seq, is_copy, may_drop);
            shadow_meta.is_frozen_own = *is_frozen_own;
            shadow_meta.allowed_mut_paths.clone_from(allowed_mut_paths);
            if is_non_escaping_once_arg
                && *mode == CaptureMode::Look
                && matches!(
                    unfold_alias_head_tir(self.db, &eff_tir),
                    Tir2Ty::Function {
                        kind: baml_type::ClosureKind::Once,
                        ..
                    }
                )
            {
                shadow_meta.is_non_escaping_once = true;
            }
            let bcu_ty = self.intern_ty(rt_ty);
            let shadow_local =
                self.builder
                    .declare_pre_local(Some(name.clone()), bcu_ty, shadow_meta);
            self.meta.set_local_tir_ty(shadow_local, Some(eff_tir));
            self.meta.capture_locals.push(Some(shadow_local));
        }

        self.open_body();
        if takes_never {
            self.never_entered();
        }
        self.lower_body_root(lambda_root, ret, ret_local_ty, lambda_lends_ret_mut)?;

        let param_types_bcu = sig_param_types
            .iter()
            .map(|t| self.interner.intern_template(t))
            .collect();
        let return_type_bcu = self.interner.intern_template(&sig_return_type);
        let throws_type_bcu = self.interner.intern_template(&sig_throws_type);
        let signature = crate::ir::RuntimeSignature {
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: frame_type_param_names(&sig_frame_params),
            generic_param_bounds: Vec::new(),
            display_param_types: sig_display_param_types,
            display_return_type: sig_display_return_type,
            param_names: sig_param_names,
            param_has_default: func_def
                .params
                .iter()
                .map(|p| p.default.is_some())
                .collect(),
            param_ownership: lambda_param_ownership,
            closure_kind: fn_kind,
            has_lends: lambda_has_lends,
            param_types: param_types_bcu,
            return_type: return_type_bcu,
            throws_type: throws_type_bcu,
        };

        let (child_body, child_meta, capture_order) = self.exit_closure(closure, None);

        // Now back in parent context: resolve every capture into a `Place` and build `PreCapture` list.
        let mut capture_places: Vec<Place> = Vec::with_capacity(capture_order.len());
        let mut owned_droppable_captures: Vec<(Place, usize, RuntimeTy)> = Vec::new();
        let mut pre_captures: Vec<PreCapture> = Vec::new();

        for (cap_idx, &binding_id) in capture_order.iter().enumerate() {
            let parent_place = if let Some(&local) = self.state.binding_locals.get(&binding_id) {
                if !self.builder.local_decl(local).is_captured && !self.lenient_for_borrowck {
                    return Err(self.internal_error(
                        &format!("closure captures {local}, which was not declared captured"),
                        expr_id,
                    ));
                }
                Place::Local(local)
            } else if let Some(p_cap) = self
                .state
                .capture_indices
                .as_ref()
                .and_then(|m| m.get(&binding_id))
                .copied()
            {
                Place::Capture(p_cap)
            } else {
                let new_idx = self.ensure_transitive_capture(binding_id);
                Place::Capture(new_idx)
            };
            capture_places.push(parent_place.clone());

            if let Some((_, _, mode, _, _, tir_ty, rt_ty)) = parent_cap_meta.get(cap_idx) {
                if *mode == CaptureMode::Own
                    && !self.state.suppress_owned_drops
                    && tir_type_may_drop(self.db, tir_ty.as_ref().unwrap_or(&Tir2Ty::from(rt_ty)))
                {
                    owned_droppable_captures.push((parent_place, cap_idx, rt_ty.clone()));
                }
            } else {
                // Transitive capture not listed in direct HIR captures — borrow it.
                let op_place = match &parent_place {
                    Place::Local(l) if self.builder.local_decl(*l).is_captured => {
                        Place::Deref(CellId::Local(*l))
                    }
                    Place::Capture(c) => Place::Deref(CellId::Capture(*c)),
                    other => other.clone(),
                };
                let is_copy = self
                    .binding_tir_types
                    .get(&binding_id)
                    .is_some_and(|t| is_copy_tir_type(self.db, t));
                pre_captures.push(PreCapture {
                    mode: CaptureMode::Look,
                    operand: if is_copy {
                        PreOperand::copy(op_place)
                    } else {
                        PreOperand::borrow(op_place)
                    },
                    path_segments: Vec::new(),
                    loc: Some(BorrowLocation::Expr(expr_id)),
                });
            }
        }

        // Emit `PreCapture` entries for every explicit capture item (preserving per-path
        // diagnostics) plus every implicit HIR capture.
        let mut explicit_roots_covered: FxHashSet<Name> = FxHashSet::default();
        for (item_idx, item) in func_def.captures.iter().enumerate() {
            let Some(root_name) = item.path.first() else {
                continue;
            };
            explicit_roots_covered.insert(root_name.clone());
            let path_segments: Vec<PrePathSeg> = item
                .path
                .iter()
                .skip(1)
                .map(|s| PrePathSeg::Field(s.clone()))
                .collect();
            // Locate the captured place in parent (by HIR capture list or parent scope binding).
            let cap_place_opt = parent_cap_meta
                .iter()
                .enumerate()
                .find(|(_, (n, _, _, _, _, _, _))| n == root_name)
                .and_then(|(idx, (_, bid, _, _, _, _, _))| {
                    capture_places.get(idx).map(|p| (p.clone(), *bid))
                });
            let Some((raw_place, bid)) = cap_place_opt else {
                continue;
            };
            let base_place = match raw_place {
                Place::Local(l) if self.builder.local_decl(l).is_captured => {
                    Place::Deref(CellId::Local(l))
                }
                Place::Capture(c) => Place::Deref(CellId::Capture(c)),
                other => other,
            };
            let (full_place, leaf_tir) =
                self.project_capture_path(base_place, bid, &item.path[1..]);
            let is_copy = leaf_tir
                .as_ref()
                .is_some_and(|t| is_copy_tir_type(self.db, t));
            let access_mode = match item.mode {
                CaptureMode::Own => {
                    if is_copy {
                        AccessMode::Copy
                    } else {
                        AccessMode::Own
                    }
                }
                CaptureMode::Mut => AccessMode::BorrowMut,
                CaptureMode::Look => {
                    let is_once_fn_cap = leaf_tir.as_ref().is_some_and(|t| {
                        matches!(
                            unfold_alias_head_tir(self.db, t),
                            Tir2Ty::Function {
                                kind: baml_type::ClosureKind::Once,
                                ..
                            }
                        )
                    });
                    if is_copy {
                        AccessMode::Copy
                    } else if is_non_escaping_once_arg && is_once_fn_cap {
                        AccessMode::Own
                    } else {
                        AccessMode::Borrow
                    }
                }
            };
            pre_captures.push(PreCapture {
                mode: item.mode,
                operand: PreOperand::place_with_mode(access_mode, full_place),
                path_segments,
                loc: Some(BorrowLocation::LambdaCapture(expr_id, item_idx)),
            });
        }
        for (idx, (name, _bid, mode, _, _, tir_ty, rt_ty)) in parent_cap_meta.iter().enumerate() {
            if explicit_roots_covered.contains(name) {
                continue;
            }
            let Some(raw_place) = capture_places.get(idx) else {
                continue;
            };
            let op_place = match raw_place {
                Place::Local(l) if self.builder.local_decl(*l).is_captured => {
                    Place::Deref(CellId::Local(*l))
                }
                Place::Capture(c) => Place::Deref(CellId::Capture(*c)),
                other => other.clone(),
            };
            let eff_tir = tir_ty.clone().unwrap_or_else(|| Tir2Ty::from(rt_ty));
            let is_copy = is_copy_tir_type(self.db, &eff_tir);
            let access_mode = match mode {
                CaptureMode::Own => {
                    if is_copy {
                        AccessMode::Copy
                    } else {
                        AccessMode::Own
                    }
                }
                CaptureMode::Mut => AccessMode::BorrowMut,
                CaptureMode::Look => {
                    let is_once_fn_cap = matches!(
                        unfold_alias_head_tir(self.db, &eff_tir),
                        Tir2Ty::Function {
                            kind: baml_type::ClosureKind::Once,
                            ..
                        }
                    );
                    if is_copy {
                        AccessMode::Copy
                    } else if is_non_escaping_once_arg && is_once_fn_cap {
                        AccessMode::Own
                    } else {
                        AccessMode::Borrow
                    }
                }
            };
            pre_captures.push(PreCapture {
                mode: *mode,
                operand: PreOperand::place_with_mode(access_mode, op_place),
                path_segments: Vec::new(),
                loc: Some(BorrowLocation::Expr(expr_id)),
            });
        }

        let type_arg_templates = self
            .enclosing_runtime_type_arg_templates()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        let lambda_idx = self.meta.lambdas.len();
        self.meta.lambdas.push(PreLambdaMeta {
            callee: lambda_callee,
            arity: func_def.params.len(),
            span: lambda_bcu_span,
            signature: Some(signature),
            scoped_type_params: self.scoped_type_params(),
            type_arg_templates,
            capture_places,
            owned_droppable_captures,
            is_once_or_spawn,
            meta: child_meta,
        });

        self.builder.push_pre_stmt(
            PreStmt::ClosureBody {
                lambda_idx,
                dest,
                captures: pre_captures,
                declared_kind: Some(fn_kind),
                is_non_escaping: is_non_escaping_once_arg,
                is_spawn,
                is_global_spawn,
                body: Box::new(child_body),
            },
            Some(BorrowLocation::Expr(expr_id)),
        );
        Ok(())
    }

    fn project_capture_path(
        &self,
        mut place: Place,
        bid: BindingId,
        fields: &[Name],
    ) -> (Place, Option<Tir2Ty>) {
        let mut cur_ty = self.binding_tir_types.get(&bid).cloned();
        for fname in fields {
            if let Some(ty) = &cur_ty {
                let unfolded = unfold_alias_head_tir(self.db, ty);
                if let Tir2Ty::Class(decl, args) = unfolded
                    && let Some(cls) = layout::class_ref_of(self.db, &decl)
                    && let Some(slot) = layout::class_field_index(self.db, cls, fname)
                {
                    let slot_usize = usize::try_from(slot).unwrap_or(0);
                    place = Place::Field {
                        base: Box::new(place),
                        field: slot_usize,
                    };
                    let cls_fields = layout::class_fields(self.db, cls);
                    cur_ty = cls_fields.get(slot_usize).map(|(_, raw_fty)| {
                        let params = layout::class_generic_params(self.db, cls);
                        let bindings = baml_type_runtime::bind_type_vars(&params, &args);
                        if bindings.is_empty() {
                            raw_fty.clone()
                        } else {
                            baml_type_runtime::substitute_ty(raw_fty, &bindings)
                        }
                    });
                    continue;
                }
            }
            cur_ty = None;
        }
        (place, cur_ty)
    }

    /// The HIR lambda scope that the lambda or tagged template `expr_id` opened.
    fn closure_scope(&self, expr_id: AstExprId) -> Option<FileScopeId> {
        file_semantic_index(self.db, self.file).lambda_scope(self.expr_metadata_key(expr_id))
    }

    fn enter_closure(
        &mut self,
        callee: InlineCallee,
        scope: FileScopeId,
        arity: usize,
    ) -> ClosureBody {
        let captures: Vec<(Name, BindingId)> = file_semantic_index(self.db, self.file)
            .scope_bindings
            .get(scope.index() as usize)
            .map(|sb| sb.captures.clone())
            .unwrap_or_default();
        // Always `Some`, even for no HIR captures, so that
        // `ensure_transitive_capture` can extend it.
        let capture_indices = captures
            .iter()
            .enumerate()
            .map(|(i, (_, binding_id))| (*binding_id, i))
            .collect();
        let parent_builder = std::mem::replace(
            &mut self.builder,
            MirBuilder::<PreMir>::new(callee.clone(), arity),
        );
        let parent = std::mem::replace(
            &mut self.state,
            BodyState::new(scope, MetadataScope::Body(scope)),
        );
        let child_fn_name = format!("{}::lambda", self.meta.fn_name);
        let mut child_meta = PreMirMeta::new(child_fn_name);
        child_meta.arity = arity;
        let parent_meta = std::mem::replace(&mut self.meta, child_meta);
        self.meta.suppress_owned_drops = parent.suppress_owned_drops;
        self.state.suppress_owned_drops = parent.suppress_owned_drops;

        let mut cap_slot_refs = FxHashMap::default();
        let mut cap_borrowed_params = FxHashSet::default();
        for (&bid, &cap_idx) in &capture_indices {
            if let Some(ty) = parent.slot_ref_bindings.get(&bid).cloned() {
                cap_slot_refs.insert(cap_idx, ty);
            } else if let Some(&parent_cap) =
                parent.capture_indices.as_ref().and_then(|m| m.get(&bid))
                && let Some(ty) = parent.capture_slot_refs.get(&parent_cap).cloned()
            {
                cap_slot_refs.insert(cap_idx, ty);
            }
            if parent.borrowed_params.contains(&bid) {
                cap_borrowed_params.insert(bid);
            }
        }
        self.state.capture_indices = Some(capture_indices);
        self.state.capture_slot_refs = cap_slot_refs;
        self.state.borrowed_params = cap_borrowed_params;
        self.state.capture_order = captures.iter().map(|&(_, bid)| bid).collect();
        for (index, (_, binding)) in captures.iter().enumerate() {
            self.declare_capture(index, *binding);
        }
        let _ = (callee, arity);
        ClosureBody {
            scope,
            parent_builder,
            parent,
            parent_meta,
        }
    }

    fn exit_closure(
        &mut self,
        closure: ClosureBody,
        skipped: Option<AstExprId>,
    ) -> (MirBody<PreMir>, PreMirMeta, Vec<BindingId>) {
        let ClosureBody {
            scope,
            parent_builder,
            parent,
            parent_meta,
        } = closure;
        self.close_body(scope, skipped);
        let child_body = self.take_builder().build_body();
        let child_meta = std::mem::replace(&mut self.meta, parent_meta);
        let capture_order = std::mem::take(&mut self.state.capture_order);

        self.builder = parent_builder;
        self.state = parent;

        (child_body, child_meta, capture_order)
    }
}

impl<'db> LoweringContext<'_, 'db> {
    fn external_callee(&self, callee: AstExprId) -> Option<ExternFunctionLoc<'db>> {
        match &self.body.exprs[callee] {
            AstExpr::Path(segments) if segments.len() >= 2 => self
                .tir_resolution(callee)
                .and_then(|res| resolution_external_function(self.db, res)),
            AstExpr::MemberAccess { .. } => self
                .tir_resolution(callee)
                .and_then(|res| resolution_external_function(self.db, res)),
            _ => None,
        }
    }

    /// The exported row a callee names, ONLY when its package is
    /// compiler-built (the precompiled stdlib): the one gate on trusting a
    /// row's `builtin_kind` for compiler-owned lowering. Trust follows the
    /// package the row's ADDRESS lives in — a blob cannot borrow another
    /// package's trust by spelling its `target`.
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
        // ── The tag function, as the checker resolved it: marked
        //    `//baml:tagged_string`, with a first parameter
        //    `body: (...) -> baml.TaggedString`. ──
        let Some(&crate::inference_provider::MemberResolution::Free { func: tag_callee }) =
            self.tir_resolution(tag)
        else {
            return Err(
                self.internal_error("tagged-template tag did not resolve to a function", expr_id)
            );
        };

        let tag_sig = baml_compiler2_hir_ty::callable::callable_signature(self.db, tag_callee);
        // An effect that `body` does not write is a type parameter of the tag, which
        // this function does not have: the closure can throw anything.
        let frame = callable_generic_frame(self.db, tag_callee).params;
        let any_effect = baml_type_runtime::bind_type_vars(
            &frame,
            &frame.iter().map(|_| Tir2Ty::Unknown).collect::<Vec<_>>(),
        );
        let body_ty = (tag_sig.params.first())
            .map(|param| baml_type_runtime::substitute_ty(&param.ty, &any_effect));
        let mut body_params: Vec<(Name, RuntimeTy)> = Vec::new();
        let closure_ty = match &body_ty {
            Some(ty @ Tir2Ty::Function { params, .. }) => {
                for (i, param) in params.iter().enumerate() {
                    let name =
                        (param.name.clone()).unwrap_or_else(|| Name::new(format!("__arg{i}")));
                    body_params.push((name, self.runtime().convert(&param.ty)));
                }
                self.runtime().convert(ty)
            }
            _ => RuntimeTy::Null,
        };

        let static_layout = Self::collect_static_tagged_segments(segments);

        let closure_op = self.build_tagged_body_closure(
            expr_id,
            body,
            &body_params,
            closure_ty.clone(),
            static_layout,
        )?;

        let body_throws = match tag_sig.params.first().map(|param| &param.ty) {
            Some(Tir2Ty::Function { throws, .. }) => Some((**throws).clone()),
            _ => None,
        };
        let closure_throws = match crate::dispatch::operand_ty_pre(
            self.interner,
            self.builder.declared(),
            &closure_op,
        )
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
        let closure_arg = if self.func_ref_param_needs_slot_ref(tag_callee, 0) {
            let cell_local = self.declare_captured_local(None, closure_ty);
            self.assign_operand(Place::Deref(CellId::Local(cell_local)), closure_op);
            self.emit_slot_ref_for_existing_place(
                Place::Deref(CellId::Local(cell_local)),
                expr_id,
                false,
            )?
        } else {
            closure_op
        };
        args.push(closure_arg);
        let tag_callee_id = self.interner.intern_func(tag_callee);
        let callee = PreOperand::Constant(Constant::Function(tag_callee_id));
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
    ) -> Lowered<PreOperand> {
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

        let closure = self.enter_closure(lambda_callee.clone(), lambda_scope_id, body_params.len());
        let saved_metadata_scope = closure.parent.current_metadata_scope;
        let saved_tagged_body_params = std::mem::take(&mut self.tagged_body_param_bindings);
        // Body params have no HIR binding — record each
        // name with the synthetic `BindingId::parameter` it is given below (same
        // `self.state.current_scope` and index order as the declare loop), so
        // `lower_path_expr` resolves `${param}` interps to the locals and a nested
        // lambda referencing one can capture it transitively by that BindingId.
        self.tagged_body_param_bindings = body_params
            .iter()
            .enumerate()
            .map(|(idx, (n, _))| {
                (
                    n.clone(),
                    BindingId::parameter(self.state.current_scope, idx),
                )
            })
            .collect();

        let tagged_string = RuntimeTy::Class(
            layout::class_head(
                self.db,
                self.lang_class(baml_base::LangPackage::Baml, &[], "TaggedString"),
            ),
            Box::new([]),
        );
        let sig_frame_params = self.enclosing_generic_params();
        let sig_template = |this: &Self, tir_ty: &Tir2Ty| {
            tir2_to_template(tir_ty, &this.runtime(), &sig_frame_params)
        };
        let sig_param_names: Vec<String> = match &closure_ty {
            RuntimeTy::Function { params, .. } => params
                .iter()
                .map(|param| {
                    param
                        .name
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default()
                })
                .collect(),
            _ => vec![String::new(); body_params.len()],
        };
        let sig_param_types: Vec<_> = body_params
            .iter()
            .map(|(_, ty)| sig_template(self, ty.as_ty()))
            .collect();
        let sig_display_param_types: Vec<String> = body_params
            .iter()
            .map(|(_, ty)| ty.as_ty().render_with(&self.display_viewpoint()))
            .collect();
        let sig_return_type = sig_template(self, tagged_string.as_ty());
        let sig_display_return_type = tagged_string.as_ty().render_with(&self.display_viewpoint());
        let sig_throws_tir = match &closure_ty {
            RuntimeTy::Function { throws, .. } => throws.as_ty().clone(),
            _ => Tir2Ty::Never,
        };
        let (sig_param_ownership, sig_closure_kind, sig_has_lends) = match &closure_ty {
            RuntimeTy::Function {
                kind,
                params,
                lends,
                ..
            } => (
                params.iter().map(|param| param.ownership).collect(),
                *kind,
                lends.is_some(),
            ),
            _ => (
                vec![baml_type::ParamOwnership::Look; body_params.len()],
                baml_type::ClosureKind::Shared,
                false,
            ),
        };
        let sig_throws_type = sig_template(self, &sig_throws_tir);
        let ret = self.declare_local(Some(Name::new("_0")), tagged_string);

        // Body params _1..=_n (the tag supplies their values when it calls body).
        // Declared captured unconditionally: HIR has no binding for them to
        // consult, and a nested lambda in an interpolation may capture one
        // (one cell per param per template evaluation, a cold path).
        for (param_idx, (name, ty)) in body_params.iter().enumerate() {
            let local = self.declare_captured_local(Some(name.clone()), ty.clone());
            self.record_binding(
                BindingId::parameter(self.state.current_scope, param_idx),
                local,
            );
        }

        self.open_body();

        let skipped_desugar = static_layout.is_some().then_some(body);
        match static_layout {
            Some((parts, value_exprs)) => {
                let parts_ops: Vec<PreOperand> = parts
                    .into_iter()
                    .map(|s| PreOperand::Constant(Constant::String(s)))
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

                // Interps lower in the closure scope (body-param refs →
                // Place::Local, enclosing-local refs → Place::Capture), but
                // their TIR types/resolutions were inferred INLINE in the
                // enclosing body — keyed under the enclosing `MetadataScope`,
                // not this synthetic lambda scope. Restore it so member/method
                // resolution lookups hit the recorded entries (otherwise a
                // method call `${ctx.m()}` misses its resolution and falls back
                // to a map-element access → runtime `expected Map, got Instance`).
                // Mirrors the `None` (dynamic-layout) arm below.
                let prev_metadata_scope = self.state.current_metadata_scope;
                self.state.current_metadata_scope = saved_metadata_scope;
                let value_ops: Vec<PreOperand> = value_exprs
                    .iter()
                    .map(|&e| self.lower_to_operand(e))
                    .collect::<Lowered<Vec<_>>>()?;
                self.state.current_metadata_scope = prev_metadata_scope;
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
                            PreOperand::own(Place::local(parts_local)),
                            PreOperand::own(Place::local(values_local)),
                        ],
                    },
                );
            }
            None => {
                let prev_metadata_scope = self.state.current_metadata_scope;
                self.state.current_metadata_scope = saved_metadata_scope;
                self.lower_expr(body, Place::local(ret))?;
                self.state.current_metadata_scope = prev_metadata_scope;
            }
        }

        let param_types = sig_param_types
            .iter()
            .map(|t| self.interner.intern_template(t))
            .collect();
        let return_type = self.interner.intern_template(&sig_return_type);
        let throws_type = self.interner.intern_template(&sig_throws_type);
        let signature = crate::ir::RuntimeSignature {
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: frame_type_param_names(&sig_frame_params),
            generic_param_bounds: Vec::new(),
            display_param_types: sig_display_param_types,
            display_return_type: sig_display_return_type,
            param_names: sig_param_names,
            param_has_default: vec![false; body_params.len()],
            param_ownership: sig_param_ownership,
            closure_kind: sig_closure_kind,
            has_lends: sig_has_lends,
            param_types,
            return_type,
            throws_type,
        };

        let (child_body, child_meta, capture_order) = self.exit_closure(closure, skipped_desugar);
        self.tagged_body_param_bindings = saved_tagged_body_params;

        let mut capture_places: Vec<Place> = Vec::with_capacity(capture_order.len());
        let mut pre_captures: Vec<PreCapture> = Vec::with_capacity(capture_order.len());
        for &binding_id in &capture_order {
            let parent_place = if let Some(&local) = self.state.binding_locals.get(&binding_id) {
                Place::Local(local)
            } else if let Some(p_cap) = self
                .state
                .capture_indices
                .as_ref()
                .and_then(|m| m.get(&binding_id))
                .copied()
            {
                Place::Capture(p_cap)
            } else {
                let new_idx = self.ensure_transitive_capture(binding_id);
                Place::Capture(new_idx)
            };
            capture_places.push(parent_place.clone());
            let op_place = match &parent_place {
                Place::Local(l) if self.builder.local_decl(*l).is_captured => {
                    Place::Deref(CellId::Local(*l))
                }
                Place::Capture(c) => Place::Deref(CellId::Capture(*c)),
                other => other.clone(),
            };
            pre_captures.push(PreCapture {
                mode: baml_compiler2_ast::CaptureMode::Look,
                operand: PreOperand::borrow(op_place),
                path_segments: Vec::new(),
                loc: Some(BorrowLocation::Expr(expr_id)),
            });
        }
        let type_arg_templates = self
            .enclosing_runtime_type_arg_templates()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        let lambda_idx = self.meta.lambdas.len();
        self.meta.lambdas.push(PreLambdaMeta {
            callee: lambda_callee,
            arity: body_params.len(),
            span: None,
            signature: Some(signature),
            scoped_type_params: self.scoped_type_params(),
            type_arg_templates,
            capture_places,
            owned_droppable_captures: Vec::new(),
            is_once_or_spawn: false,
            meta: child_meta,
        });
        let closure_local = self.checked_temp(closure_ty);
        self.builder.push_pre_stmt(
            PreStmt::ClosureBody {
                lambda_idx,
                dest: Place::local(closure_local),
                captures: pre_captures,
                declared_kind: Some(baml_type::ClosureKind::Shared),
                is_non_escaping: true,
                is_spawn: false,
                is_global_spawn: false,
                body: Box::new(child_body),
            },
            Some(BorrowLocation::Expr(expr_id)),
        );
        Ok(PreOperand::borrow(Place::Local(closure_local)))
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
        let cleanup_depth = self.state.active_cleanups.len();
        self.lower_scoped_block_at_depth(expr_id, stmts, tail_expr, dest, cleanup_depth)
    }

    fn lower_scoped_block_at_depth(
        &mut self,
        expr_id: AstExprId,
        stmts: &[AstStmtId],
        tail_expr: Option<AstExprId>,
        dest: Place,
        cleanup_depth: usize,
    ) -> Lowered<()> {
        let type_binding_scope_start = self.scoped_type_binding_params.len();
        self.state.scope_depth += 1;

        for &stmt_id in stmts {
            let defer_body = match &self.body.stmts[stmt_id] {
                AstStmt::Defer { body } => Some(*body),
                _ => None,
            };
            match defer_body {
                Some(body) => {
                    self.register_defer_stmt(stmt_id, body)?;
                }
                None => {
                    self.lower_stmt(stmt_id)?;
                    if self.builder.is_current_terminated() {
                        break;
                    }
                }
            }
        }

        let mut was_never_tail = false;
        let mut deferred_view_tail: Option<(Local, Place)> = None;
        if !self.builder.is_current_terminated() {
            match tail_expr {
                Some(tail) => {
                    let mode = if self.state.expecting_view {
                        AccessMode::Borrow
                    } else {
                        AccessMode::Own
                    };
                    if self.state.expecting_view
                        && self.state.active_cleanups.len() > cleanup_depth
                        && let Ok(tail_rt) = self.expr_ty(tail)
                    {
                        let tail_tmp = self.checked_temp(tail_rt);
                        self.builder.local_decl_mut(tail_tmp).meta.kind = LocalKind::Exclusive;
                        self.lower_expr_with_mode(tail, Place::local(tail_tmp), mode)?;
                        deferred_view_tail = Some((tail_tmp, dest));
                    } else {
                        self.lower_expr_with_mode(tail, dest, mode)?;
                    }
                }
                None if matches!(self.expr_ty(expr_id)?, RuntimeTy::Never) => {
                    self.emit_pre_cleanups_to_depth(cleanup_depth);
                    if !self.builder.is_current_terminated() {
                        self.builder.unreachable();
                    }
                    was_never_tail = true;
                }
                None => self.assign_constant(dest, Constant::Null),
            }
        }

        self.pop_pre_cleanups_to_depth_with_loc(cleanup_depth, tail_expr.map(BorrowLocation::Expr));
        if let Some((tail_tmp, outer_dest)) = deferred_view_tail
            && !self.builder.is_current_terminated()
        {
            let tail_mode = if self.builder.local_decl(tail_tmp).meta.is_copy {
                AccessMode::Copy
            } else {
                AccessMode::Exclusive
            };
            self.assign_operand(
                outer_dest,
                PreOperand::place_with_mode(tail_mode, Place::Local(tail_tmp)),
            );
        }
        self.state.scope_depth -= 1;
        if was_never_tail {
            self.enter_dead_block();
        }
        self.scoped_type_binding_params
            .truncate(type_binding_scope_start);
        Ok(())
    }

    fn effective_access_mode(&self, desired: AccessMode, tir_ty: &Tir2Ty) -> AccessMode {
        match desired {
            AccessMode::BorrowMut => AccessMode::BorrowMut,
            AccessMode::Copy => AccessMode::Copy,
            AccessMode::Own => {
                if is_copy_tir_type(self.db, tir_ty) {
                    AccessMode::Copy
                } else {
                    AccessMode::Own
                }
            }
            AccessMode::Exclusive => {
                if is_copy_tir_type(self.db, tir_ty) {
                    AccessMode::Copy
                } else {
                    AccessMode::Exclusive
                }
            }
            AccessMode::Borrow => {
                if is_copy_tir_type(self.db, tir_ty) {
                    AccessMode::Copy
                } else {
                    AccessMode::Borrow
                }
            }
        }
    }

    fn place_is_copy(&self, place: &Place) -> bool {
        fn walk_tir(this: &LoweringContext<'_, '_>, place: &Place) -> Option<Tir2Ty> {
            match place {
                Place::Local(l) | Place::Deref(CellId::Local(l)) => {
                    this.meta.local_tir_tys.get(l.0).and_then(Clone::clone)
                }
                Place::Capture(idx) | Place::Deref(CellId::Capture(idx)) => {
                    let l = this.meta.capture_locals.get(*idx).copied().flatten()?;
                    this.meta.local_tir_tys.get(l.0).and_then(Clone::clone)
                }
                Place::Field { base, field } => {
                    let base_ty = walk_tir(this, base)?;
                    let (_, _, next_ty) =
                        crate::borrow_ctx::resolve_field_step(this.db, &base_ty, *field)?;
                    Some(next_ty)
                }
                Place::Index { base, .. } => {
                    let base_ty = walk_tir(this, base)?;
                    crate::borrow_ctx::resolve_index_elem_ty(this.db, &base_ty)
                }
            }
        }
        match place {
            Place::Local(l) | Place::Deref(CellId::Local(l)) => {
                self.builder.local_decl(*l).meta.is_copy
            }
            Place::Capture(idx) | Place::Deref(CellId::Capture(idx)) => self
                .meta
                .capture_locals
                .get(*idx)
                .copied()
                .flatten()
                .is_some_and(|l| self.builder.local_decl(l).meta.is_copy),
            Place::Field { .. } | Place::Index { .. } => {
                walk_tir(self, place).is_some_and(|ty| is_copy_tir_type(self.db, &ty))
            }
        }
    }

    fn read_place_operand(&self, place: Place) -> PreOperand {
        let mode = if self.place_is_copy(&place) {
            AccessMode::Copy
        } else {
            AccessMode::Borrow
        };
        PreOperand::place_with_mode(mode, place)
    }

    fn own_or_copy_place(&self, place: Place) -> PreOperand {
        if self.place_is_copy(&place) {
            return PreOperand::copy(place);
        }
        let mode = match &place {
            Place::Local(l) | Place::Deref(CellId::Local(l)) => {
                match self.builder.local_decl(*l).meta.kind {
                    LocalKind::Own => AccessMode::Own,
                    LocalKind::Exclusive => AccessMode::Exclusive,
                    LocalKind::BorrowMut => AccessMode::BorrowMut,
                    LocalKind::Borrow => AccessMode::Borrow,
                }
            }
            _ => AccessMode::Borrow,
        };
        PreOperand::place_with_mode(mode, place)
    }

    /// Resolve a pure local/capture/field path expression directly to its `Place`
    /// without materializing a temporary copy (preserving exact place identity for
    /// Stage 2 borrow checking on moves, borrows, `mut` borrows, and `lends`).
    fn try_direct_place(&self, expr_id: AstExprId) -> Option<Place> {
        match &self.body.exprs[expr_id] {
            AstExpr::Path(segments) if segments.len() == 1 => {
                let name = &segments[0];
                let bid = self.binding_id_for_path(expr_id, name)?;
                if self.binding_slot_ref_ty(bid).is_some() {
                    return None;
                }
                let place = self.binding_place(bid)?;
                // If TIR narrowed the read type differently from the local's declared type,
                // let full `lower_path_expr` handle the narrowing.
                if let Place::Local(l) | Place::Deref(CellId::Local(l)) = &place
                    && let Some(read_ty) = self.path_base_ty(expr_id)
                    && !matches!(read_ty, RuntimeTy::Unknown)
                    && read_ty != self.local_decl_ty(*l)
                {
                    return None;
                }
                Some(place)
            }
            AstExpr::Path(segments) if segments.len() > 1 => {
                if let Some(res) = self.tir_resolution(expr_id) {
                    use crate::inference_provider::MemberResolution;
                    if !matches!(res, MemberResolution::Field { .. }) {
                        return None;
                    }
                }
                let bid = self.binding_id_for_path(expr_id, &segments[0])?;
                if self.binding_slot_ref_ty(bid).is_some() {
                    return None;
                }
                let mut cur_place = self.binding_place(bid)?;
                let mut cur_ty = self.binding_tir_types.get(&bid).cloned()?;
                for (i, seg) in segments.iter().skip(1).enumerate() {
                    let unfolded = unfold_alias_head_tir(self.db, &cur_ty);
                    match unfolded {
                        Tir2Ty::Class(decl, args) => {
                            let cls = layout::class_ref_of(self.db, &decl)?;
                            let slot = layout::class_field_index(self.db, cls, seg)?;
                            let slot_usize = usize::try_from(slot).ok()?;
                            cur_place = Place::Field {
                                base: Box::new(cur_place),
                                field: slot_usize,
                            };
                            let fields = layout::class_fields(self.db, cls);
                            let (_, raw_fty) = fields.get(slot_usize)?;
                            let params = layout::class_generic_params(self.db, cls);
                            if baml_type::contains_ty_where(
                                raw_fty,
                                &|ty| matches!(ty, baml_type::Ty::TypeVar(p) if params.contains(p)),
                            ) {
                                return None;
                            }
                            let bindings = baml_type_runtime::bind_type_vars(&params, &args);
                            cur_ty = if bindings.is_empty() {
                                raw_fty.clone()
                            } else {
                                baml_type_runtime::substitute_ty(raw_fty, &bindings)
                            };
                        }
                        Tir2Ty::Tuple(elems) => {
                            let idx = seg.as_str().parse::<usize>().ok()?;
                            cur_place = Place::Field {
                                base: Box::new(cur_place),
                                field: idx,
                            };
                            cur_ty = elems.get(idx)?.clone();
                        }
                        _ => return None,
                    }
                    let _ = i;
                }
                Some(cur_place)
            }
            AstExpr::MemberAccess { base, member } => {
                if let Some(res) = self.tir_resolution(expr_id) {
                    use crate::inference_provider::MemberResolution;
                    if !matches!(res, MemberResolution::Field { .. }) {
                        return None;
                    }
                }
                let base_place = self.try_direct_place(*base)?;
                let base_tir = self.tir_expr_type(*base).ok()?;
                let unfolded = unfold_alias_head_tir(self.db, base_tir);
                match unfolded {
                    Tir2Ty::Class(decl, _) => {
                        let cls = layout::class_ref_of(self.db, &decl)?;
                        let slot = layout::class_field_index(self.db, cls, member)?;
                        let slot_usize = usize::try_from(slot).ok()?;
                        let fields = layout::class_fields(self.db, cls);
                        let (_, raw_fty) = fields.get(slot_usize)?;
                        let params = layout::class_generic_params(self.db, cls);
                        if baml_type::contains_ty_where(
                            raw_fty,
                            &|ty| matches!(ty, baml_type::Ty::TypeVar(p) if params.contains(p)),
                        ) {
                            return None;
                        }
                        Some(Place::Field {
                            base: Box::new(base_place),
                            field: slot_usize,
                        })
                    }
                    Tir2Ty::Tuple(_) => {
                        let idx = member.as_str().parse::<usize>().ok()?;
                        Some(Place::Field {
                            base: Box::new(base_place),
                            field: idx,
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn lower_expr_with_mode(
        &mut self,
        expr_id: AstExprId,
        dest: Place,
        desired_mode: AccessMode,
    ) -> Lowered<()> {
        if desired_mode == AccessMode::Own && self.state.expecting_view {
            return self.with_view_context(false, |this| {
                this.lower_expr_with_mode(expr_id, dest, desired_mode)
            });
        }
        if let Some(&value) = self.state.evaluated.get(&self.expr_metadata_key(expr_id)) {
            let op = self.read_place_operand(Place::local(value));
            self.assign_operand(dest, op);
            return Ok(());
        }
        if !matches!(
            dest,
            Place::Index {
                kind: IndexKind::Map,
                ..
            }
        ) && desired_mode == AccessMode::Own
            && let AstExpr::Index { base, index } = self.body.exprs[expr_id].clone()
            && self.expr_resolves_to_place(base)
            && let Ok(expr_tir) = self.tir_expr_type(expr_id).cloned()
            && !is_copy_tir_type(self.db, &expr_tir)
        {
            let prev_span = self.builder.current_source_span;
            self.builder.current_source_span = Some(BorrowLocation::Expr(expr_id));
            let base_ty = self.expr_ty(base)?;
            let base_op = self.lower_to_operand_with_mode(base, AccessMode::Borrow)?;
            let index_ty = self.expr_ty(index)?;
            let index_op = self.lower_index_operand(index)?;
            self.emit_index_access_with_mode(
                base_op,
                &base_ty,
                index_op,
                index_ty,
                dest,
                AccessMode::Own,
            )?;
            self.builder.current_source_span = prev_span;
            return Ok(());
        }
        // Direct `own` move from a `SlotRef` binding (`mut` param / `borrow mut`) or global:
        // lower to a non-Copy `AccessMode::Own` read so Stage 2 catches `MoveOfBorrowedValue` /
        // `MutateOrMoveGlobal`!
        if desired_mode == AccessMode::Own
            && !matches!(
                dest,
                Place::Index {
                    kind: IndexKind::Map,
                    ..
                }
            )
            && let AstExpr::Path(segments) = self.body.exprs[expr_id].clone()
            && let Ok(expr_tir) = self.tir_expr_type(expr_id).cloned()
            && !is_copy_tir_type(self.db, &expr_tir)
        {
            if segments.len() == 1
                && let Some(bid) = self.binding_id_for_path(expr_id, &segments[0])
                && self.binding_slot_ref_ty(bid).is_some()
                && let Some((loaded, from_ty)) =
                    self.try_load_slot_ref_binding(expr_id, &segments[0], true, false, None)
            {
                let prev_span = self.builder.current_source_span;
                self.builder.current_source_span = Some(BorrowLocation::Expr(expr_id));
                self.assign_value(dest, PreOperand::own(Place::Local(loaded)), &from_ty);
                self.builder.current_source_span = prev_span;
                return Ok(());
            }
            if matches!(
                self.tir_path(expr_id).map(|p| &p.base),
                Some(PathBase::Global { .. })
            ) && let Some(g_local) = self.load_value_base(expr_id)?
                && self.builder.local_decl(g_local).meta.is_global
            {
                let prev_span = self.builder.current_source_span;
                self.builder.current_source_span = Some(BorrowLocation::Expr(expr_id));
                let from_ty = self.local_decl_ty(g_local);
                self.assign_value(dest, PreOperand::own(Place::Local(g_local)), &from_ty);
                self.builder.current_source_span = prev_span;
                return Ok(());
            }
        }
        // If `expr_id` resolves directly to a place and we are moving/borrowing it,
        // emit the direct `AccessMode` operand so Stage 2 sees the exact place!
        if !matches!(
            dest,
            Place::Index {
                kind: IndexKind::Map,
                ..
            }
        ) && let Some(direct_place) = self.try_direct_place(expr_id)
            && let Ok(expr_tir) = self.tir_expr_type(expr_id).cloned()
        {
            let mode = self.effective_access_mode(desired_mode, &expr_tir);
            if mode != AccessMode::Copy {
                let prev_span = self.builder.current_source_span;
                self.builder.current_source_span = Some(BorrowLocation::Expr(expr_id));
                self.assign_place_with_mode(dest, direct_place, mode);
                self.builder.current_source_span = prev_span;
                return Ok(());
            }
        }
        match desired_mode {
            AccessMode::BorrowMut => {
                self.with_slot_ref_mut(true, |this| this.lower_expr(expr_id, dest))
            }
            AccessMode::Borrow => {
                self.with_slot_ref_mut(false, |this| this.lower_expr(expr_id, dest))
            }
            _ => self.lower_expr(expr_id, dest),
        }
    }

    fn lower_expr(&mut self, expr_id: AstExprId, dest: Place) -> Lowered<()> {
        if let Some(&value) = self.state.evaluated.get(&self.expr_metadata_key(expr_id)) {
            let op = self.read_place_operand(Place::local(value));
            self.assign_operand(dest, op);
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
            _ => self.place_ty_pre(&dest),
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
                let dest_accepts_exclusive = match &dest {
                    Place::Local(d) | Place::Deref(CellId::Local(d)) => matches!(
                        self.builder.local_decl(*d).meta.kind,
                        LocalKind::Exclusive | LocalKind::Borrow | LocalKind::BorrowMut
                    ),
                    _ => false,
                };
                let use_excl = self.state.expecting_view && dest_accepts_exclusive;
                let temp = self.checked_temp(from.clone());
                if use_excl {
                    self.builder.local_decl_mut(temp).meta.kind = LocalKind::Exclusive;
                }
                self.lower_expr_exact(expr_id, Place::local(temp))?;
                if !self.builder.is_current_terminated() {
                    let tir_from = Tir2Ty::from(&from);
                    let mode = self.effective_access_mode(
                        if use_excl {
                            AccessMode::Exclusive
                        } else {
                            AccessMode::Own
                        },
                        &tir_from,
                    );
                    self.assign_value(
                        dest,
                        PreOperand::place_with_mode(mode, Place::local(temp)),
                        &from,
                    );
                }
                return Ok(());
            }
        }
        self.lower_expr_exact(expr_id, dest)
    }

    fn retype(&self, operand: PreOperand, from: &RuntimeTy, to: &RuntimeTy) -> PreRvalue {
        contract::type_change_pre(self.interner, self.hir_facts(), operand, from, to)
    }

    fn assign_value(&mut self, dest: Place, operand: PreOperand, from: &RuntimeTy) {
        if let Some(src_l) = operand.base_local()
            && let Some(&kind) = self.state.bound_method_kinds.get(&src_l)
            && let Place::Local(dl) | Place::Deref(CellId::Local(dl)) = &dest
        {
            self.state.bound_method_kinds.insert(*dl, kind);
        }
        let operand = match operand {
            PreOperand::Constant(constant) => return self.assign_constant(dest, constant),
            operand @ PreOperand::Place { .. } => operand,
        };
        let value = match self.place_ty_pre(&dest) {
            Some(to) => self.retype(operand, from, &to),
            None => Rvalue::Use(operand),
        };
        self.builder.assign(dest, value);
    }

    fn assign_constant(&mut self, dest: Place, constant: Constant) {
        let operand = PreOperand::Constant(constant);
        let value = match self.place_ty_pre(&dest) {
            Some(to) => self.retype(operand, &RuntimeTy::Unknown, &to),
            None => Rvalue::Use(operand),
        };
        self.builder.assign(dest, value);
    }

    fn value_at(&mut self, source: Place, ty: RuntimeTy) -> Place {
        if matches!(ty, RuntimeTy::Never)
            && self
                .place_ty_pre(&source)
                .is_some_and(|declared| !matches!(declared, RuntimeTy::Never))
        {
            self.never_entered();
            return source;
        }
        match self.place_ty_pre(&source) {
            Some(declared) if !self.hir_facts().equivalent(declared.as_ty(), ty.as_ty()) => {
                if let Some(meet) = contract::meet(self.hir_facts(), &declared, &ty) {
                    let narrowed = self.value_at(source, meet);
                    return self.value_at(narrowed, ty);
                }
                let local = self.checked_temp(ty.clone());
                self.builder.local_decl_mut(local).meta.may_drop = false;
                if let Some(src_l) = source.base_local() {
                    let src_meta = self.builder.local_decl(src_l).meta.clone();
                    if matches!(
                        src_meta.kind,
                        LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                    ) {
                        self.builder.local_decl_mut(local).meta.kind = src_meta.kind;
                        self.builder.local_decl_mut(local).meta.is_mut_binding =
                            src_meta.is_mut_binding;
                    }
                }
                let value = self.retype(self.read_place_operand(source), &declared, &ty);
                self.builder.assign(Place::local(local), value);
                Place::local(local)
            }
            _ => source,
        }
    }

    fn assign_place(&mut self, dest: Place, source: Place) {
        let value = match (self.place_ty_pre(&dest), self.place_ty_pre(&source)) {
            (Some(to), Some(from)) => {
                if let Some(meet) = contract::meet(self.hir_facts(), &from, &to) {
                    let narrowed = self.value_at(source, meet);
                    return self.assign_place(dest, narrowed);
                }
                self.retype(self.read_place_operand(source), &from, &to)
            }
            _ => Rvalue::Use(self.read_place_operand(source)),
        };
        self.builder.assign(dest, value);
    }

    fn assign_place_with_mode(&mut self, dest: Place, source: Place, mode: AccessMode) {
        let value = match (self.place_ty_pre(&dest), self.place_ty_pre(&source)) {
            (Some(to), Some(from)) => {
                if let Some(meet) = contract::meet(self.hir_facts(), &from, &to) {
                    let narrowed = self.value_at(source, meet);
                    return self.assign_place_with_mode(dest, narrowed, mode);
                }
                self.retype(PreOperand::place_with_mode(mode, source), &from, &to)
            }
            _ => Rvalue::Use(PreOperand::place_with_mode(mode, source)),
        };
        self.builder.assign(dest, value);
    }

    fn assign_operand(&mut self, dest: Place, operand: PreOperand) {
        match operand {
            PreOperand::Constant(constant) => self.assign_constant(dest, constant),
            PreOperand::Place { mode, place } => self.assign_place_with_mode(dest, place, mode),
        }
    }

    fn read_into(&mut self, expr_id: AstExprId, place: Place, dest: Place) -> Lowered<()> {
        let read_ty = self.expr_ty(expr_id)?;
        self.read_at(place, &read_ty, dest);
        Ok(())
    }

    fn read_at(&mut self, place: Place, read_ty: &RuntimeTy, dest: Place) {
        if matches!(read_ty, RuntimeTy::Unknown) {
            let declared = self.place_ty_pre(&place).unwrap_or(RuntimeTy::Unknown);
            let op = self.read_place_operand(place);
            self.assign_value(dest, op, &declared);
            return;
        }
        if matches!(read_ty, RuntimeTy::Never) {
            let declared = self.place_ty_pre(&place).unwrap_or(RuntimeTy::Unknown);
            // A `catch_all` binding over a non-throwing body is typed `never`
            // by TIR while its MIR landing local holds `baml.panics.Panic`.
            // Copy at `declared` only when `dest` is compatible (equal,
            // supertype, or subtype) so `contract::type_change` never emits an
            // illegal `Narrow` between unrelated types in an unreachable
            // `never`-typed branch.
            if !matches!(declared, RuntimeTy::Never) {
                let compatible = match self.place_ty_pre(&dest) {
                    None => true,
                    Some(to) => {
                        use baml_type::normalize::TypeContext;
                        let facts = self.hir_facts();
                        let (from_ty, to_ty) = (Tir2Ty::from(&declared), Tir2Ty::from(&to));
                        facts.is_subtype(&from_ty, &to_ty) || facts.is_subtype(&to_ty, &from_ty)
                    }
                };
                if compatible {
                    let op = self.read_place_operand(place);
                    self.assign_value(dest, op, &declared);
                    return;
                }
            }
            self.never_entered();
            return;
        }
        let value = self.value_at(place, read_ty.clone());
        let op = self.read_place_operand(value);
        self.assign_value(dest, op, read_ty);
    }

    fn emit_null_test(&mut self, local: Local, on_null: BlockId, on_present: BlockId) {
        let test_local = self.temp(RuntimeTy::Bool);
        let tested = self.read_place_operand(Place::Local(local));
        self.assign_null_test(Place::local(test_local), tested, false);
        self.builder.branch(
            PreOperand::copy(Place::Local(test_local)),
            on_null,
            on_present,
        );
    }

    fn present_ty(&self, expr_id: AstExprId) -> Lowered<RuntimeTy> {
        self.inference()
            .present_types
            .get(&expr_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty.as_ty()))
            .ok_or_else(|| {
                self.internal_error("no type recorded for the value past a null test", expr_id)
            })
    }

    fn lower_literal_elem(
        &mut self,
        expr_id: AstExprId,
        mode: baml_compiler2_ast::PassMode,
        in_view: bool,
    ) -> Lowered<PreOperand> {
        let desired = match mode {
            baml_compiler2_ast::PassMode::Own => AccessMode::Own,
            baml_compiler2_ast::PassMode::Mut => AccessMode::BorrowMut,
            baml_compiler2_ast::PassMode::None => {
                if !in_view {
                    AccessMode::Own
                } else if self.expr_resolves_to_place(expr_id)
                    || self.expr_is_projection_read(expr_id)
                {
                    AccessMode::Borrow
                } else {
                    AccessMode::Exclusive
                }
            }
        };
        let sub_view = in_view && mode != baml_compiler2_ast::PassMode::Own;
        self.with_view_context(sub_view, |this| {
            this.lower_to_operand_with_mode(expr_id, desired)
        })
    }

    fn lower_expr_exact(&mut self, expr_id: AstExprId, dest: Place) -> Lowered<()> {
        if let Place::Index {
            base,
            index,
            kind: IndexKind::Map,
        } = dest
        {
            let value = self.lower_to_operand_with_mode(expr_id, AccessMode::Own)?;
            let key_op = self.own_or_copy_place(Place::local(index));
            self.emit_map_call(
                PreOperand::borrow_mut(*base),
                key_op,
                IndexAccess::Store(value),
            )?;
            return Ok(());
        }
        let prev_span = self.builder.current_source_span;
        self.builder.current_source_span = Some(BorrowLocation::Expr(expr_id));

        let expr = self.body.exprs[expr_id].clone();
        match expr {
            AstExpr::Literal(lit) => {
                let constant = contract::literal_constant(&lit);
                self.assign_constant(dest, constant);
            }

            AstExpr::SiteToken(site) => {
                let mir_site = match site {
                    baml_compiler2_ast::SiteToken::File
                    | baml_compiler2_ast::SiteToken::QuoteFile => SiteToken::File,
                    baml_compiler2_ast::SiteToken::Line => SiteToken::Line,
                    baml_compiler2_ast::SiteToken::Column => SiteToken::Column,
                    baml_compiler2_ast::SiteToken::Function => SiteToken::Function,
                    baml_compiler2_ast::SiteToken::PackageName => SiteToken::PackageName,
                };
                if self.is_inline_lowering && site != baml_compiler2_ast::SiteToken::QuoteFile {
                    self.builder.assign(dest, Rvalue::Site(mir_site));
                } else {
                    let rvalue = self.materialize_site_token(mir_site, expr_id);
                    self.builder.assign(dest, rvalue);
                }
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
                ownership,
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.lower_if_let(
                    expr_id,
                    ownership,
                    pattern,
                    scrutinee,
                    then_branch,
                    else_branch,
                    dest,
                )?;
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
                let in_view = self.state.expecting_view;
                let leading = elements
                    .iter()
                    .take_while(|element| matches!(element, AstArrayElement::Item { .. }))
                    .count();
                let operands: Vec<PreOperand> = elements[..leading]
                    .iter()
                    .map(|element| self.lower_literal_elem(element.expr(), element.mode(), in_view))
                    .collect::<Lowered<Vec<_>>>()?;
                let element_ty = self.array_element_template(expr_id)?;
                let bcu_element_ty = self.intern_template(&element_ty);
                if leading == elements.len() {
                    let kind = if in_view {
                        ConstructKind::Exclusive
                    } else {
                        ConstructKind::Own
                    };
                    if kind == ConstructKind::Exclusive
                        && let Place::Local(d) = &dest
                        && self.builder.local_decl(*d).meta.is_synthetic_temp
                    {
                        self.builder.local_decl_mut(*d).meta.kind = LocalKind::Exclusive;
                    }
                    self.builder.push_pre_stmt(
                        PreStmt::Construct {
                            dest,
                            kind,
                            rvalue: Rvalue::Array(bcu_element_ty, operands),
                            has_mut_struct_field: false,
                        },
                        Some(BorrowLocation::Expr(expr_id)),
                    );
                } else {
                    self.lower_array_spread_tail(
                        expr_id,
                        bcu_element_ty,
                        operands,
                        &elements[leading..],
                        in_view,
                        dest,
                    )?;
                }
            }

            AstExpr::Tuple { elements } => {
                let in_view = self.state.expecting_view;
                let fields: Vec<PreOperand> = elements
                    .iter()
                    .map(|&e| {
                        self.lower_literal_elem(e, baml_compiler2_ast::PassMode::None, in_view)
                    })
                    .collect::<Lowered<Vec<_>>>()?;
                let element_templates = self
                    .tuple_element_templates(expr_id, fields.len())?
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect();
                let kind = if in_view {
                    ConstructKind::Exclusive
                } else {
                    ConstructKind::Own
                };
                if kind == ConstructKind::Exclusive
                    && let Place::Local(d) = &dest
                    && self.builder.local_decl(*d).meta.is_synthetic_temp
                {
                    self.builder.local_decl_mut(*d).meta.kind = LocalKind::Exclusive;
                }
                self.builder.push_pre_stmt(
                    PreStmt::Construct {
                        dest,
                        kind,
                        rvalue: Rvalue::Aggregate {
                            kind: AggregateKind::Tuple { element_templates },
                            fields,
                        },
                        has_mut_struct_field: false,
                    },
                    Some(BorrowLocation::Expr(expr_id)),
                );
            }

            AstExpr::Map { members } => {
                let in_view = self.state.expecting_view;
                let (key_ty, value_ty) = self.map_kv_templates(expr_id)?;
                let bcu_key_ty = self.intern_template(&key_ty);
                let bcu_value_ty = self.intern_template(&value_ty);
                let has_spread = members.iter().any(|m| matches!(m, AstMapMember::Spread(_)));
                if !has_spread {
                    let mut entries = Vec::with_capacity(members.len());
                    for member in members {
                        let AstMapMember::Entry(entry) = member else {
                            unreachable!("checked !has_spread");
                        };
                        let key = self.lower_literal_elem(
                            entry.key,
                            baml_compiler2_ast::PassMode::None,
                            in_view,
                        )?;
                        let value = self.lower_literal_elem(entry.value, entry.mode, in_view)?;
                        entries.push((key, value));
                    }
                    let kind = if in_view {
                        ConstructKind::Exclusive
                    } else {
                        ConstructKind::Own
                    };
                    if kind == ConstructKind::Exclusive
                        && let Place::Local(d) = &dest
                        && self.builder.local_decl(*d).meta.is_synthetic_temp
                    {
                        self.builder.local_decl_mut(*d).meta.kind = LocalKind::Exclusive;
                    }
                    self.builder.push_pre_stmt(
                        PreStmt::Construct {
                            dest,
                            kind,
                            rvalue: Rvalue::Map(bcu_key_ty, bcu_value_ty, entries),
                            has_mut_struct_field: false,
                        },
                        Some(BorrowLocation::Expr(expr_id)),
                    );
                } else {
                    let map_ty = self.expr_ty(expr_id)?;
                    let map_local = self.checked_temp(map_ty);
                    if in_view {
                        let meta = &mut self.builder.local_decl_mut(map_local).meta;
                        meta.kind = LocalKind::Exclusive;
                        meta.is_mut_binding = true;
                    }
                    let map = Place::local(map_local);
                    self.builder.assign(
                        map.clone(),
                        Rvalue::Map(bcu_key_ty, bcu_value_ty, Vec::new()),
                    );
                    let mut view_sources: Vec<PreOperand> = Vec::new();
                    for member in members {
                        match member {
                            AstMapMember::Entry(entry) => {
                                let key_is_place = self.expr_resolves_to_place(entry.key);
                                let key =
                                    self.with_view_context(in_view && key_is_place, |this| {
                                        this.lower_to_operand_with_mode(
                                            entry.key,
                                            if in_view && key_is_place {
                                                AccessMode::Borrow
                                            } else {
                                                AccessMode::Own
                                            },
                                        )
                                    })?;
                                let val_is_place = self.expr_resolves_to_place(entry.value);
                                let val_mode = match entry.mode {
                                    baml_compiler2_ast::PassMode::Own => AccessMode::Own,
                                    baml_compiler2_ast::PassMode::Mut => AccessMode::BorrowMut,
                                    baml_compiler2_ast::PassMode::None => {
                                        if in_view && val_is_place {
                                            AccessMode::Borrow
                                        } else {
                                            AccessMode::Own
                                        }
                                    }
                                };
                                let value = self
                                    .with_view_context(val_mode == AccessMode::Borrow, |this| {
                                        this.lower_to_operand_with_mode(entry.value, val_mode)
                                    })?;
                                if in_view {
                                    if matches!(
                                        key.mode(),
                                        Some(AccessMode::Borrow | AccessMode::BorrowMut)
                                    ) {
                                        view_sources.push(key.clone());
                                    }
                                    if matches!(
                                        value.mode(),
                                        Some(AccessMode::Borrow | AccessMode::BorrowMut)
                                    ) {
                                        view_sources.push(value.clone());
                                    }
                                }
                                self.emit_map_call(
                                    PreOperand::borrow_mut(map.clone()),
                                    key,
                                    IndexAccess::Store(value),
                                )?;
                            }
                            AstMapMember::Spread(operand) => {
                                let entries_are_copy = self
                                    .tir_expr_type(operand)
                                    .ok()
                                    .and_then(|t| {
                                        let unfolded = unfold_alias_head_tir(self.db, t);
                                        match unfolded {
                                            Tir2Ty::Map { key, value } => Some(
                                                is_copy_tir_type(self.db, &key)
                                                    && is_copy_tir_type(self.db, &value),
                                            ),
                                            _ => None,
                                        }
                                    })
                                    .unwrap_or(false);
                                let spread_mode = if entries_are_copy
                                    || (in_view && self.expr_resolves_to_place(operand))
                                {
                                    AccessMode::Borrow
                                } else {
                                    AccessMode::Own
                                };
                                let source_op =
                                    self.lower_to_operand_with_mode(operand, spread_mode)?;
                                if in_view
                                    && matches!(
                                        source_op.mode(),
                                        Some(AccessMode::Borrow | AccessMode::BorrowMut)
                                    )
                                {
                                    view_sources.push(source_op.clone());
                                }
                                let operand_ty = self.expr_ty(operand)?;
                                let source = self.operand_to_local(source_op, operand_ty);
                                let spread_consumes_source =
                                    !in_view && spread_mode == AccessMode::Own;
                                let mark_spread_borrowed = in_view
                                    && spread_mode == AccessMode::Borrow
                                    && !entries_are_copy;
                                self.emit_map_spread(
                                    &map,
                                    source,
                                    mark_spread_borrowed,
                                    spread_consumes_source,
                                )?;
                            }
                        }
                    }
                    if in_view && !view_sources.is_empty() {
                        self.builder.push_pre_stmt(
                            PreStmt::BeginBorrow {
                                dest: map_local,
                                sources: view_sources,
                                is_mut: false,
                                is_lends_result: false,
                            },
                            Some(BorrowLocation::Expr(expr_id)),
                        );
                    }
                    self.assign_operand(
                        dest,
                        if in_view {
                            PreOperand::exclusive(map)
                        } else {
                            PreOperand::own(map)
                        },
                    );
                }
            }

            AstExpr::Object { members, .. } => {
                self.lower_object(expr_id, &members, dest)?;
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

            AstExpr::Scope { body, spawns } => {
                self.lower_scope_expr(expr_id, body, &spawns, dest)?;
            }

            AstExpr::Match {
                scrutinee,
                scrutinee_ownership,
                arms,
                ..
            } => {
                let arms_owned = arms;
                self.lower_match(expr_id, scrutinee, scrutinee_ownership, &arms_owned, dest)?;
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
                self.lower_return(value)?;
            }

            AstExpr::Lambda(func_def) => {
                self.lower_lambda(&func_def, expr_id, dest)?;
            }

            AstExpr::OptionalChain { expr } => {
                self.in_optional_chain(
                    |this| this.lower_expr(expr, dest.clone()),
                    |this| this.assign_constant(dest.clone(), Constant::Null),
                )?;
            }

            AstExpr::GlobalSpawn { lambda, name, with } => {
                self.lower_global_spawn(expr_id, lambda, name, &with, dest)?;
            }

            AstExpr::BindingLifetime { .. } => {
                self.lower_binding_lifetime(expr_id, dest)?;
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

    fn is_dynamic_callable_interface(&self, head: &DeclName) -> bool {
        let lang = baml_compiler2_hir::package::lang_roots(self.db);
        matches!(
            baml_type::normalize::function_interface_kind_decl(lang, head),
            Some(baml_type::normalize::FunctionInterfaceKind::Exact(_))
        )
    }

    fn expr_resolves_to_place(&self, expr_id: AstExprId) -> bool {
        use crate::inference_provider::MemberResolution;
        match &self.body.exprs[expr_id] {
            AstExpr::Upcast { base, .. } | AstExpr::OptionalChain { expr: base } => {
                self.expr_resolves_to_place(*base)
            }
            AstExpr::Block {
                stmts,
                tail_expr: Some(tail),
            } if stmts.is_empty() => self.expr_resolves_to_place(*tail),
            AstExpr::Path(segments) => {
                if segments.is_empty() {
                    return false;
                }
                let base_is_place = self.binding_id_for_path(expr_id, &segments[0]).is_some()
                    || matches!(
                        self.tir_path(expr_id).map(|p| &p.base),
                        Some(PathBase::Local | PathBase::Global { .. })
                    );
                if !base_is_place {
                    return false;
                }
                if let Some(resolved) = self.tir_path(expr_id) {
                    let base_len = match &resolved.base {
                        PathBase::Global { segments: n, .. } => *n,
                        PathBase::Local => 1,
                        PathBase::Variant { .. } => return false,
                    };
                    for idx in 0..segments.len().saturating_sub(base_len) {
                        if matches!(
                            resolved.member_resolution(idx),
                            Some(
                                MemberResolution::Method { .. }
                                    | MemberResolution::Free { .. }
                                    | MemberResolution::Variant { .. }
                            )
                        ) {
                            return false;
                        }
                    }
                }
                true
            }
            AstExpr::MemberAccess { base, .. } | AstExpr::OptionalMemberAccess { base, .. } => {
                if matches!(
                    self.tir_resolution(expr_id),
                    Some(
                        MemberResolution::Method { .. }
                            | MemberResolution::Free { .. }
                            | MemberResolution::Variant { .. }
                    )
                ) {
                    return false;
                }
                self.expr_resolves_to_place(*base)
            }
            AstExpr::Index { base, .. } | AstExpr::OptionalIndex { base, .. } => {
                self.expr_resolves_to_place(*base)
            }
            _ => false,
        }
    }

    fn try_lower_dynamic_positional_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        dest: &Place,
    ) -> Lowered<bool> {
        let callee_ty = self.resolve_ty_projections(self.tir_expr_type(callee)?);
        let Tir2Ty::Interface(head, _, _) = callee_ty else {
            return Ok(false);
        };
        if !self.is_dynamic_callable_interface(&head) {
            return Ok(false);
        }

        let is_once_iface = {
            let lang = baml_compiler2_hir::package::lang_roots(self.db);
            baml_type::normalize::function_interface_kind_decl(lang, &head)
                == Some(baml_type::normalize::FunctionInterfaceKind::Exact(
                    baml_type::ClosureKind::Once,
                ))
        };
        let raw_args = match &self.body.exprs[expr_id] {
            AstExpr::Call { args, .. } | AstExpr::OptionalCall { args, .. } => args.clone(),
            _ => Vec::new(),
        };

        let callee_mode = if is_once_iface {
            AccessMode::Own
        } else {
            AccessMode::Borrow
        };
        let callee_op = self.lower_to_operand_with_mode(callee, callee_mode)?;

        let mut arg_ops = Vec::with_capacity(raw_args.len());
        let mut mark_ops = Vec::with_capacity(raw_args.len());
        for arg in &raw_args {
            let is_lambda_arg = matches!(self.body.exprs[arg.expr], AstExpr::Lambda(_));
            let desired_mode = match arg.mode {
                baml_compiler2_ast::PassMode::Own => AccessMode::Own,
                baml_compiler2_ast::PassMode::Mut => AccessMode::BorrowMut,
                baml_compiler2_ast::PassMode::None => {
                    let arg_tir = self.resolve_ty_projections(self.tir_expr_type(arg.expr)?);
                    if is_copy_tir_type(self.db, &arg_tir) {
                        AccessMode::Copy
                    } else if self.expr_borrows_in_dynamic_arg(arg.expr) {
                        AccessMode::Borrow
                    } else {
                        AccessMode::Own
                    }
                }
            };
            let val_op = if arg.mode == baml_compiler2_ast::PassMode::Mut {
                self.emit_slot_ref_for_place(arg.expr)?
            } else {
                let in_view = desired_mode == AccessMode::Borrow;
                self.with_view_context(in_view, |this| {
                    this.lower_to_operand_with_mode(arg.expr, desired_mode)
                })?
            };
            let lambda_borrows = is_lambda_arg
                && self
                    .builder
                    .current_block_stmts()
                    .iter()
                    .rev()
                    .find_map(|s| {
                        if let StatementKind::Phase(PreStmt::ClosureBody { captures, .. }) = &s.kind
                        {
                            Some(
                                captures
                                    .iter()
                                    .any(|c| c.mode != baml_compiler2_ast::CaptureMode::Own),
                            )
                        } else {
                            None
                        }
                    })
                    == Some(true);
            let mark_local = self.temp(RuntimeTy::Int);
            let val_op = if lambda_borrows {
                PreOperand::borrow(val_op.place().cloned().unwrap_or(Place::Local(mark_local)))
            } else {
                val_op
            };
            let mark_src = if arg.mode == baml_compiler2_ast::PassMode::Mut {
                PreOperand::borrow_mut(val_op.place().cloned().unwrap_or(Place::Local(mark_local)))
            } else {
                val_op.clone()
            };
            self.builder.push_pre_stmt(
                PreStmt::MarkDynamicArg {
                    dest: Place::local(mark_local),
                    src: mark_src,
                },
                Some(BorrowLocation::Expr(arg.expr)),
            );
            mark_ops.push(PreOperand::copy(Place::Local(mark_local)));
            arg_ops.push(val_op);
        }

        let marks_arr = self.temp(RuntimeTy::List(Box::new(RuntimeTy::Int)));
        self.builder.assign(
            Place::local(marks_arr),
            Rvalue::Array(baml_bcu::mir::TyTemplate::Int, mark_ops),
        );
        let args_arr = self.temp(RuntimeTy::List(Box::new(RuntimeTy::Unknown)));
        self.builder.assign(
            Place::local(args_arr),
            Rvalue::Array(baml_bcu::mir::TyTemplate::Unknown, arg_ops),
        );

        let (call_dest, projection) =
            self.call_result_place(dest.clone(), |this| this.expr_ty(expr_id))?;
        let target = self.builder.create_block();
        self.builder.call_dynamic(
            callee_op,
            DynamicCallKind::Positional {
                args_array: PreOperand::own(Place::Local(args_arr)),
                marks_array: PreOperand::own(Place::Local(marks_arr)),
            },
            call_dest.clone(),
            target,
        );
        self.builder.set_current_block(target);
        self.store_call_result_in_new_block(call_dest, projection);
        Ok(true)
    }

    fn lower_binding_lifetime(&mut self, expr_id: AstExprId, dest: Place) -> Lowered<()> {
        let AstExpr::BindingLifetime { target } = self.body.exprs[expr_id] else {
            return Ok(());
        };
        let (target_place, is_global, global_name) = match &self.body.exprs[target] {
            AstExpr::Path(segs) if segs.len() == 1 => {
                if let Some(bid) = self.binding_id_for_path(target, &segs[0]) {
                    (self.binding_place(bid), false, None)
                } else if matches!(
                    self.tir_path(target).map(|p| &p.base),
                    Some(PathBase::Global { .. })
                ) {
                    (None, true, Some(segs[0].clone()))
                } else {
                    (None, false, None)
                }
            }
            _ => (self.try_place_for_lend(target)?, false, None),
        };
        self.builder.push_pre_stmt(
            PreStmt::BindingLifetime {
                dest,
                expr: expr_id,
                target: target_place,
                is_global,
                global_name,
            },
            Some(BorrowLocation::Expr(expr_id)),
        );
        Ok(())
    }

    fn lower_global_spawn(
        &mut self,
        expr_id: AstExprId,
        lambda: AstExprId,
        name: Option<AstExprId>,
        with: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        let (ret_tir, throws_tir) = match self.tir_expr_type(lambda)?.clone() {
            Tir2Ty::Function { ret, throws, .. } => (*ret, *throws),
            _ => (Tir2Ty::Unknown, Tir2Ty::Unknown),
        };

        let body_op = self.lower_to_operand_with_mode(lambda, AccessMode::Own)?;
        let name_op = match name {
            Some(name_expr) => self.lower_to_operand(name_expr)?,
            None => PreOperand::Constant(Constant::Null),
        };

        let plan_cls =
            layout::lang_class(self.db, baml_base::LangPackage::Baml, &["spawn"], "Plan")
                .ok_or_else(|| {
                    self.internal_error("`baml.spawn.Plan` missing from stdlib", expr_id)
                })?;
        let plan_new = match plan_cls {
            DeclRef::Source(cls) => baml_compiler2_hir::item_data::class_data(self.db, cls)
                .methods
                .iter()
                .copied()
                .find(|&m| baml_compiler2_hir::item_data::function_data(self.db, m).name == "new")
                .map(DeclRef::Source),
            DeclRef::External(ext) => baml_compiler2_hir_ty::extern_loc::extern_class_method(
                self.db,
                ext.head(self.db),
                &Name::new("new"),
            )
            .map(DeclRef::External),
        }
        .ok_or_else(|| self.internal_error("`baml.spawn.Plan.new` missing from stdlib", expr_id))?;

        let generic_params = self.enclosing_generic_params();
        let ret_ty_op = self.load_type_value(&ret_tir, &generic_params);
        let throws_ty_op = self.load_type_value(&throws_tir, &generic_params);

        let baml_root = baml_compiler2_hir::package::lang_roots(self.db)
            .get(baml_base::LangPackage::Baml)
            .ok_or_else(|| self.internal_error("`baml` package missing", expr_id))?;
        let plan_head = DeclName::in_root(baml_root, vec![Name::new("spawn")], Name::new("Plan"));
        let mut cur_t = ret_tir;
        let mut cur_e = throws_tir;
        let ret_rty = self.convert_tir_ty_for_runtime(&cur_t);
        let throws_rty = self.convert_tir_ty_for_runtime(&cur_e);
        let plan_rty = RuntimeTy::Class(plan_head.clone(), vec![ret_rty, throws_rty].into());
        let plan_local = self.temp(plan_rty);

        let plan_new_id = self.interner.intern_func(plan_new);
        let after_new = self.builder.create_block();
        self.builder.call_with_type_args(
            PreOperand::Constant(Constant::Function(plan_new_id)),
            vec![ret_ty_op, throws_ty_op, body_op, name_op],
            2,
            false,
            Place::local(plan_local),
            after_new,
        );
        self.builder.set_current_block(after_new);

        let mut current_plan = plan_local;
        if !with.is_empty() {
            let modifier_head =
                DeclName::in_root(baml_root, vec![Name::new("spawn")], Name::new("Modifier"));
            for &mod_expr in with {
                let mod_tir = widen_literal_bases(self.tir_expr_type(mod_expr)?);
                let modifier_iface = baml_type::Interface::new(
                    modifier_head.clone(),
                    vec![cur_t.clone(), cur_e.clone()].into(),
                    Box::default(),
                );
                let next_t = {
                    let proj = Tir2Ty::AssociatedTypeProjection {
                        base: Box::new(mod_tir.clone()),
                        interface: Box::new(modifier_iface.clone()),
                        member: Name::new("Output"),
                    };
                    let resolved = self.resolve_ty_projections(&proj);
                    if resolved == proj {
                        cur_t.clone()
                    } else {
                        resolved
                    }
                };
                let next_e = {
                    let proj = Tir2Ty::AssociatedTypeProjection {
                        base: Box::new(mod_tir),
                        interface: Box::new(modifier_iface),
                        member: Name::new("Error"),
                    };
                    let resolved = self.resolve_ty_projections(&proj);
                    if resolved == proj {
                        cur_e.clone()
                    } else {
                        resolved
                    }
                };
                let iface_tmpl = self.intern_iface_template(&TyTemplateInterface {
                    name: modifier_head.clone(),
                    generics: vec![
                        self.ty_to_template(&cur_t, &generic_params),
                        self.ty_to_template(&cur_e, &generic_params),
                    ]
                    .into(),
                    associated_types: Vec::new().into(),
                });
                let mod_op = self.with_view_context(true, |this| {
                    this.lower_to_operand_with_mode(mod_expr, AccessMode::Borrow)
                })?;
                let next_plan_rty = RuntimeTy::Class(
                    plan_head.clone(),
                    vec![
                        self.convert_tir_ty_for_runtime(&next_t),
                        self.convert_tir_ty_for_runtime(&next_e),
                    ]
                    .into(),
                );
                let next_plan = self.temp(next_plan_rty);
                let after_mod = self.builder.create_block();
                self.builder.virtual_call(
                    iface_tmpl,
                    "apply".to_string(),
                    vec![mod_op, PreOperand::own(Place::Local(current_plan))],
                    0,
                    0,
                    (baml_type::CallLayout::positional(2), false),
                    Place::local(next_plan),
                    after_mod,
                );
                self.builder.set_current_block(after_mod);
                current_plan = next_plan;
                cur_t = next_t;
                cur_e = next_e;
            }
        }

        let fut_rty = RuntimeTy::Future(
            Box::new(self.convert_tir_ty_for_runtime(&cur_t)),
            Box::new(self.convert_tir_ty_for_runtime(&cur_e)),
        );
        let target = self.builder.create_block();
        let fut_tmp = self.temp(fut_rty);
        self.builder.spawn_with_global(
            PreOperand::own(Place::Local(current_plan)),
            Place::local(fut_tmp),
            target,
            true,
        );
        self.builder.set_current_block(target);
        self.assign_constant(dest, Constant::Null);
        Ok(())
    }

    fn emit_throw(&mut self, value: PreOperand) {
        match self.caught_error_context(&value) {
            Some(context) => self.builder.rethrow(value, context),
            None => self.builder.throw(value),
        }
    }

    fn caught_error_context(&self, operand: &PreOperand) -> Option<Local> {
        let local = match operand {
            PreOperand::Place { place, .. } => match place {
                Place::Local(local) => *local,
                Place::Deref(cell) => cell.local()?,
                Place::Capture(_) | Place::Field { .. } | Place::Index { .. } => return None,
            },
            PreOperand::Constant(_) => return None,
        };
        self.state
            .catch_rethrow_locals
            .iter()
            .find(|(caught, _)| *caught == local)
            .map(|&(_, context)| context)
    }

    fn lower_await(&mut self, expr_id: AstExprId, future: AstExprId, dest: Place) -> Lowered<()> {
        let future_place = if let Some(direct @ Place::Local(_)) = self.try_direct_place(future) {
            direct
        } else {
            let future_ty = self.expr_ty(future)?;
            let future_local = self.checked_temp(future_ty);
            let p = Place::Local(future_local);
            self.lower_expr_with_mode(future, p.clone(), AccessMode::Own)?;
            p
        };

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

impl LoweringContext<'_, '_> {
    /// The value a path rooted at the BEP-044 `default` receiver keyword reads
    /// its member off: the enclosing method's `self`. `None` for any other
    /// root: one that does not spell the keyword, that a local of that name
    /// shadows, or that the checker resolved to a declared value. The last
    /// matters because lowering reads a qualified path by its bare name
    /// (`with_bare_value_bases`), so `root.default.m()` and `E.default.m()`
    /// arrive here spelled `default.m()`. See
    /// [`baml_compiler2_ast::DEFAULT_RECEIVER_KEYWORD`].
    fn default_receiver(&self, expr_id: AstExprId, root: &Name) -> Lowered<Option<Place>> {
        if root.as_str() != baml_compiler2_ast::DEFAULT_RECEIVER_KEYWORD
            || self.tir_declared_base(expr_id).is_some()
            || self.binding_id_for_path(expr_id, root).is_some()
        {
            return Ok(None);
        }
        self.self_place().map(Some).ok_or_else(|| {
            self.internal_error("`default.<member>` outside a method with `self`", expr_id)
        })
    }
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    /// Lower the multi-segment path `expr_id` into `dest` as the value its
    /// member `resolution` names; `false` when the resolution leaves the path
    /// to the roads after it. The final member's resolution decides the
    /// shape: a method or free item makes the path a callee reference, a
    /// field a pure field chain (for `user.profile.items.slice` the ladder is
    /// `[Field{profile}, Field{items}, Method{slice}]`).
    fn lower_resolved_path_value(
        &mut self,
        expr_id: AstExprId,
        segments: &[Name],
        resolution: &crate::inference_provider::MemberResolution<'db>,
        dest: &Place,
    ) -> Lowered<bool> {
        use crate::inference_provider::MemberResolution;
        match resolution {
            // Bound method reference: lower the receiver and bind the method
            // to it.
            MemberResolution::Method {
                callee,
                receiver: Receiver::Bound,
            } => {
                let recv_mode = self.bound_method_receiver_mode(callee);
                let recv_segs = &segments[..segments.len() - 1];
                let receiver_op = self
                    .with_slot_ref_mut(recv_mode == AccessMode::BorrowMut, |this| {
                        this.path_receiver_operand(expr_id, recv_segs)
                    })?;
                self.assign_bound_method_value(expr_id, dest.clone(), callee, receiver_op)?;
                Ok(true)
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
            // Read by the roads after this.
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
            if let Some(resolution) = self.tir_resolution(expr_id).cloned()
                && self.lower_resolved_path_value(expr_id, segments, &resolution, &dest)?
            {
                return Ok(());
            }
            // Members read off a value.
            if self.tir_path(expr_id).is_some() {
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

        if let Some((loaded, _)) =
            self.try_load_slot_ref_binding(expr_id, name, true, self.state.slot_ref_load_mut, None)
        {
            return self.read_into(expr_id, Place::Local(loaded), dest);
        }

        if let Some(place) = self.place_for_path(expr_id, name) {
            return self.read_into(expr_id, place, dest);
        }
        if self.binding_id_for_path(expr_id, name).is_some() {
            return Err(self.internal_error(&format!("unresolved local: {name}"), expr_id));
        }
        if let Some(base) = self.value_base_constant(expr_id)? {
            self.assign_constant(dest, base);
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
        let projected_place = self.try_path_segments_place(expr_id, segments);
        if let Some((loaded, effective_ty)) = self.try_load_slot_ref_binding(
            expr_id,
            &segments[0],
            false,
            self.state.slot_ref_load_mut,
            projected_place,
        ) {
            return Ok(Some((Place::Local(loaded), effective_ty)));
        }
        if let Some(place) = self
            .place_for_path(expr_id, &segments[0])
            .map(|root| self.root_at_read_type(expr_id, root))
        {
            let (place, ty) = match place {
                Place::Local(root_local) | Place::Deref(CellId::Local(root_local)) => {
                    let ty = self.local_decl_ty(root_local);
                    (place, ty)
                }
                Place::Deref(CellId::Capture(_)) => {
                    let ty = self.path_base_ty(expr_id).ok_or_else(|| {
                        self.internal_error(
                            "the checker recorded no type for a captured path root",
                            expr_id,
                        )
                    })?;
                    (place, ty)
                }
                Place::Field { .. } | Place::Index { .. } => {
                    let ty = self.path_base_ty(expr_id).ok_or_else(|| {
                        self.internal_error(
                            "the checker recorded no type for an aliased path root",
                            expr_id,
                        )
                    })?;
                    let tmp = self.checked_temp(ty.clone());
                    let op = self.read_place_operand(place);
                    self.assign_operand(Place::local(tmp), op);
                    (Place::Local(tmp), ty)
                }
                Place::Capture(_) => {
                    unreachable!("path roots are locals, cells, or aliased places")
                }
            };
            Ok(Some((place, ty)))
        } else if let Some(root_local) = self.load_value_base(expr_id)? {
            // `g.f = v` on a global: the binding is immutable (the checker
            // refuses `g = v`), but what it holds is an ordinary heap object,
            // so a store through the loaded value lands in the shared object
            // every reader sees.
            let ty = self.local_decl_ty(root_local);
            Ok(Some((Place::Local(root_local), ty)))
        } else if let Some(place) = self.default_receiver(expr_id, &segments[0])? {
            let ty = self.path_base_ty(expr_id).ok_or_else(|| {
                self.internal_error("the checker recorded no type for `default`", expr_id)
            })?;
            Ok(Some((place, ty)))
        } else {
            Ok(None)
        }
    }

    /// Lower a multi-segment `Path` expression (`a.b.c`) as chained field projections.
    ///
    /// The first segment is resolved as a value; each one after it is read off the
    /// one before by [`Self::read_path_member`].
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

        let last = segments.len() - 1;
        for (seg_idx, segment) in segments.iter().enumerate().take(last).skip(1) {
            (current_place, current_ty) = self.read_path_member(
                expr_id,
                seg_idx,
                segment,
                (current_place, current_ty),
                None,
            )?;
        }
        self.read_path_member(
            expr_id,
            last,
            &segments[last],
            (current_place, current_ty),
            Some(dest),
        )?;
        Ok(())
    }

    /// Read member `seg` of `base`, segment `seg_idx` of the path `expr_id`:
    /// into `dest`, or, for a member the path goes on past, to a place the next
    /// one is read from, returned with its type.
    ///
    /// What the checker resolved the segment to decides the read: a slot of a
    /// class, a field read through an interface, a method bound to `base`. A
    /// segment it resolved to nothing is a map key.
    fn read_path_member(
        &mut self,
        expr_id: AstExprId,
        seg_idx: usize,
        seg: &Name,
        (base, base_ty): (Place, RuntimeTy),
        dest: Option<Place>,
    ) -> Lowered<(Place, RuntimeTy)> {
        use crate::inference_provider::MemberResolution;
        let resolution = self
            .tir_path_member_resolution(expr_id, seg_idx - 1)
            .cloned();
        // An interface's member may share its name with a field of the class it
        // is read off (`default.f`), so the class is asked only for its own.
        if !matches!(
            resolution.as_ref(),
            Some(MemberResolution::InterfaceVirtualField { .. } | MemberResolution::Method { .. })
        ) && let Some(slot) = self.path_class_slot(expr_id, seg_idx, seg, &base_ty)?
        {
            let read_ty = self.path_segment_ty(expr_id, seg_idx);
            let Some(dest) = dest else {
                return Ok(self.project_field_slot(base, &slot, read_ty));
            };
            let place = Place::Field {
                base: Box::new(base),
                field: slot.index,
            };
            match read_ty {
                Some(read_ty) => self.read_at(place, &read_ty, dest.clone()),
                None => {
                    let op = self.read_place_operand(place);
                    self.assign_operand(dest.clone(), op);
                }
            }
            return Ok((dest, slot.ty));
        }

        let ty = self.path_segment_ty(expr_id, seg_idx).ok_or_else(|| {
            self.internal_error("the checker recorded no type for a path segment", expr_id)
        })?;
        let dest = match dest {
            Some(dest) => dest,
            None => Place::local(self.checked_temp(ty.clone())),
        };
        if let Some(MemberResolution::Method { callee, .. }) = resolution.as_ref() {
            // A method read as a value on the way (`d.speak.to_string()`).
            let recv_mode = self.bound_method_receiver_mode(callee);
            let base_op = match recv_mode {
                AccessMode::Own => self.own_or_copy_place(base),
                AccessMode::BorrowMut => PreOperand::borrow_mut(base),
                _ => self.read_place_operand(base),
            };
            self.assign_bound_method_value(expr_id, dest.clone(), callee, base_op)?;
            return Ok((dest, ty));
        }
        if let Some(((iface_tn, iface_type_args, iface_assoc), _)) =
            resolution.as_ref().and_then(Self::virtual_field_view_of)
        {
            let base_op = self.read_place_operand(base);
            let base_local = self.operand_to_local(base_op, base_ty);
            if self.try_lower_interface_field_access(
                base_local,
                &iface_tn,
                &iface_type_args,
                &iface_assoc,
                seg,
                &dest,
            ) {
                return Ok((dest, ty));
            }
            return Err(self.internal_error(
                &format!("the interface a field `{seg}` was resolved through declares none"),
                expr_id,
            ));
        }
        if let RuntimeTy::Interface(tn, _, _) = &base_ty {
            // An access TIR rejected. Loud, like the expression road.
            return Err(self.internal_error(
                &format!(
                    "MIR failed to resolve field access .{seg} against interface '{}': TIR \
                     recorded no virtual-field view for it",
                    tn.name(),
                ),
                expr_id,
            ));
        }
        let key_local = self.temp(RuntimeTy::String);
        self.assign_constant(Place::local(key_local), Constant::String(seg.to_string()));
        let base_op = self.read_place_operand(base);
        self.emit_map_call(
            base_op,
            PreOperand::copy(Place::local(key_local)),
            IndexAccess::Read(dest.clone()),
        )?;
        Ok((dest, ty))
    }

    /// The slot of the class the path `expr_id` holds before segment `seg_idx`
    /// that `seg` names; `None` when it holds no class, or one without such a
    /// field. The slot's type carries the receiver's class arguments
    /// substituted into the declared field type, so access chained through a
    /// generic position (`b.value.name` where `b: Box<User>`) goes on from
    /// `User` rather than from erased runtime metadata.
    fn path_class_slot(
        &self,
        expr_id: AstExprId,
        seg_idx: usize,
        seg: &Name,
        base_ty: &RuntimeTy,
    ) -> Lowered<Option<FieldSlot>> {
        let Some((tn, class_type_args)) =
            self.class_receiver_for_path_prefix(expr_id, seg_idx - 1, base_ty)
        else {
            return Ok(None);
        };
        let class = self.class_ref_of(&tn)?;
        Ok(self.class_field_slot(class, seg, &class_type_args))
    }

    fn enum_variant_constant(&mut self, expr_id: AstExprId) -> Lowered<Option<Constant>> {
        let (qtn, variant) = match self.tir_expr_type(expr_id)? {
            Tir2Ty::EnumVariant(qtn, variant) => (qtn.clone(), variant.clone()),
            _ => return Ok(None),
        };
        let enum_ref = self.enum_ref_of(&qtn)?;
        self.variant_constant(enum_ref, &variant).map(Some)
    }

    fn variant_constant(
        &mut self,
        enum_ref: baml_compiler2_hir_ty::extern_loc::EnumRef<'db>,
        variant: &Name,
    ) -> Lowered<Constant> {
        let index = self.enum_variant_index(enum_ref, variant)?;
        Ok(Constant::EnumVariant {
            enum_ref: self.interner.intern_enum(enum_ref),
            index,
        })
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
            Some(kind) if computed.is_some() => {
                let ty = match kind {
                    OperandKind::Int => RuntimeTy::Int,
                    OperandKind::Bigint => RuntimeTy::Bigint,
                    OperandKind::Float => RuntimeTy::Float,
                    OperandKind::String => RuntimeTy::String,
                    OperandKind::Bool => RuntimeTy::Bool,
                };
                Place::local(self.temp(ty))
            }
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

        if let Some(kind) = Self::typed_operator(mir_op, &lhs_ty, &rhs_ty) {
            let left = self.lower_to_operand(lhs)?;
            let right = self.lower_to_operand(rhs)?;
            self.assign_typed_operator(dest, mir_op, kind, [(left, &lhs_ty), (right, &rhs_ty)]);
            return Ok(());
        }

        if let Some(&tested) = self.inference().equality_tests.get(&expr_id) {
            let left = self.lower_to_operand(lhs)?;
            let right = self.lower_to_operand(rhs)?;
            let (tested, value_ty) = if tested == lhs {
                (left, &rhs_ty)
            } else {
                (right, &lhs_ty)
            };
            let template = ty_to_pattern_template_from_resolved_ty(value_ty)
                .ok_or_else(|| self.internal_error("a single value has no type test", expr_id))?;
            let test = self.type_test(template)?;
            self.assign_type_test(dest, tested, test, matches!(mir_op, BinOp::Ne));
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
        operands: [(PreOperand, &RuntimeTy); 2],
    ) {
        let [left, right] = operands.map(|(operand, ty)| match contract::operand_kind(ty) {
            Some(from) if from != kind => {
                let ty = match kind {
                    OperandKind::Int => RuntimeTy::Int,
                    OperandKind::Bigint => RuntimeTy::Bigint,
                    OperandKind::Float => RuntimeTy::Float,
                    OperandKind::String => RuntimeTy::String,
                    OperandKind::Bool => RuntimeTy::Bool,
                };
                let converted = self.temp(ty);
                self.builder.assign(
                    Place::local(converted),
                    Rvalue::Convert {
                        from,
                        to: kind,
                        operand,
                    },
                );
                PreOperand::copy(Place::local(converted))
            }
            _ => operand,
        });
        let res_ty = self.interner.resolve_runtime_ty_hir(&op.result_ty(kind));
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
        self.place_ty_pre(dest)
            .is_none_or(|declared| self.hir_facts().equivalent(declared.as_ty(), ty.as_ty()))
    }

    fn assign_typed(&mut self, dest: Place, value: PreRvalue, ty: &RuntimeTy) {
        if self.holds_as_is(&dest, ty) {
            self.builder.assign(dest, value);
        } else {
            let temp = self.temp(ty.clone());
            self.builder.assign(Place::local(temp), value);
            let op = self.own_or_copy_place(Place::local(temp));
            self.assign_value(dest, op, ty);
        }
    }

    fn assign_null_test(&mut self, dest: Place, tested: PreOperand, negate: bool) {
        let null = TypeTest::Template(crate::TyTemplate::Null);
        self.assign_type_test(dest, tested, null, negate);
    }

    fn assign_type_test(&mut self, dest: Place, tested: PreOperand, test: TypeTest, negate: bool) {
        let test = Rvalue::IsType {
            operand: tested,
            test,
        };
        let value = if negate {
            let passed = self.temp(RuntimeTy::Bool);
            self.builder.assign(Place::local(passed), test);
            Rvalue::UnaryOp {
                op: crate::UnaryOp::Not,
                operand: PreOperand::copy(Place::local(passed)),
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
        lhs_op: PreOperand,
        rhs_op: PreOperand,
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
                vec![PreOperand::Constant(Constant::Int(op_tag)), lhs_op, rhs_op],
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
                let rhs_op = self.read_place_operand(Place::local(rhs_local));
                self.builder.assign(
                    Place::local(cond),
                    Rvalue::IsType {
                        operand: rhs_op,
                        test,
                    },
                );
                self.builder
                    .branch(PreOperand::copy(Place::local(cond)), bb_arm, bb_next);
                self.builder.set_current_block(bb_arm);
                Some(bb_next)
            };

            let member_runtime_ty = self.runtime().convert(member);
            let narrowed_place = self.value_at(Place::local(rhs_local), member_runtime_ty);
            let narrowed_rhs = self.read_place_operand(narrowed_place);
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
            let rhs_op = self.read_place_operand(Place::local(rhs_local));
            self.lower_via_ops_driver(
                "__dispatch_binary",
                vec![PreOperand::Constant(Constant::Int(op_tag)), lhs_op, rhs_op],
                result_ty,
                call_dest.clone(),
            );
            if !self.builder.is_current_terminated() {
                self.builder.goto(bb_join);
            }
        }

        self.builder.set_current_block(bb_join);
        if call_dest != dest {
            let op = self.own_or_copy_place(call_dest);
            self.assign_value(dest, op, result_ty);
        }
        Ok(())
    }

    //
    // BUG: `!=` never dispatches `Equals.neq`, so a type that overrides `neq`
    // inconsistently with `eq` sees the override ignored by the operator (it is
    // only reachable as `a.neq(b)`). Unlike ordering — which is gated on a single
    // concrete `Compare` type and so can dispatch the interface method directly —
    // `==`/`!=` accept arbitrary operand pairs, which have no shared `Equals` to
    // dispatch through. Fixing it therefore means deciding what `!=` should mean
    // across type boundaries, not just changing the lowering.
    fn lower_equality_via_driver(
        &mut self,
        op: AstBinaryOp,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let lhs_ty = self.tir_expr_type(lhs)?;
        let rhs_ty = self.tir_expr_type(rhs)?;
        // Two operands of one closed builtin type call its `default implements`
        // fallback directly: no package can give such a type an `Equals` of its
        // own, and the default answers as the driver does. Any other `==` is a
        // call to the driver, which answers `true` for one object compared
        // with itself before any `eq` runs.
        let resolved = Some(lhs_ty)
            .filter(|lhs_ty| *lhs_ty == rhs_ty && has_closed_implementations(lhs_ty))
            .and_then(|ty| {
                crate::dispatch::default_impl_fallback(
                    self.db,
                    &Tir2Ty::from(self.runtime().convert(ty)),
                    &self.baml_decl("ops", "Equals"),
                    &Name::new("eq"),
                )
            });
        let lhs_op = self.lower_to_operand(lhs)?;
        let rhs_op = self.lower_to_operand(rhs)?;
        let bool_ty = RuntimeTy::Bool;
        // The checker types `a != b` (`a == b`) as the literal `true`
        // (`false`) when the operand types can never be equal, so `dest` may
        // be declared a literal: the call's `bool` then goes to a temporary
        // nothing reads (`!=` negates a temporary too).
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
                None,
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
                operand: PreOperand::copy(result),
            };
            self.assign_typed(dest, value, &bool_ty);
        } else if result != dest {
            self.assign_value(dest, PreOperand::copy(result), &bool_ty);
        }
        Ok(())
    }

    fn lower_via_ops_driver(
        &mut self,
        driver: &str,
        args: Vec<PreOperand>,
        result_ty: &RuntimeTy,
        dest: Place,
    ) {
        let driver_fn = self.lang_function(baml_base::LangPackage::Baml, &["ops"], driver);
        let driver_id = self.interner.intern_func(driver_fn);
        let callee = PreOperand::Constant(Constant::Function(driver_id));
        let call_dest = self.call_destination(&dest, result_ty);
        let resume = self.builder.create_block();
        self.builder.call(callee, args, call_dest.clone(), resume);
        self.builder.set_current_block(resume);
        if call_dest != dest {
            let op = self.own_or_copy_place(call_dest);
            self.assign_value(dest, op, result_ty);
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
        self.assign_value(dest, PreOperand::copy(result), &RuntimeTy::Bool);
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
        let result_local = self.checked_temp(result_ty.clone());
        let result_is_copy = self
            .tir_expr_type(expr_id)
            .is_ok_and(|t| is_copy_tir_type(self.db, t));
        if self.state.expecting_view {
            self.builder.local_decl_mut(result_local).meta.kind = LocalKind::Exclusive;
        } else if !result_is_copy {
            self.builder.local_decl_mut(result_local).meta.owns_fresh = true;
        }
        let result = Place::local(result_local);
        let lhs_ty = self.expr_ty(lhs)?;
        let branch_mode = if self.state.expecting_view {
            AccessMode::Borrow
        } else {
            AccessMode::Own
        };
        let lhs_op = self.lower_to_operand_with_mode(lhs, branch_mode)?;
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
            let present_op = if result_is_copy {
                PreOperand::copy(present)
            } else {
                PreOperand::place_with_mode(branch_mode, present)
            };
            self.assign_value(result.clone(), present_op, &present_ty);
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_null);
        self.lower_expr_with_mode(rhs, result.clone(), branch_mode)?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_join);
        let out_op = if result_is_copy {
            PreOperand::copy(result)
        } else if self.state.expecting_view {
            PreOperand::exclusive(result)
        } else {
            PreOperand::own(result)
        };
        self.assign_value(dest, out_op, &result_ty);
        Ok(())
    }

    fn active_chain_null_exit(&mut self) -> Option<BlockId> {
        self.state.chain_null_exits.last().copied()
    }
    /// Lower the inside of an `OptionalChain` with `inner`, then `on_null` on
    /// the path every `?.` in it that finds null jumps to. A read, a store and
    /// a compound assignment differ only in what those two do.
    fn in_optional_chain(
        &mut self,
        inner: impl FnOnce(&mut Self) -> Lowered<()>,
        on_null: impl FnOnce(&mut Self),
    ) -> Lowered<()> {
        let bb_null = self.builder.create_block();
        let bb_join = self.builder.create_block();

        self.state.chain_null_exits.push(bb_null);
        inner(self)?;
        let _ = self
            .state
            .chain_null_exits
            .pop()
            .expect("optional chain null exit pushed above");

        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_null);
        on_null(self);
        self.builder.goto(bb_join);

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    /// `target = value` for a target without a `?.` of its own. An interface
    /// field has no `Place`; see `AstStmt::Assign`.
    fn lower_chain_assign(&mut self, target: AstExprId, value: AstExprId) -> Lowered<()> {
        if !self.try_lower_virtual_field_assign(target, value)? {
            self.lower_ownership_assign(target, value)?;
        }
        Ok(())
    }

    /// `target op= value`, inside a chain or not.
    fn lower_assign_op(
        &mut self,
        target: AstExprId,
        op: AstAssignOp,
        value: AstExprId,
    ) -> Lowered<()> {
        if let AstExpr::Path(segments) = &self.body.exprs[target]
            && segments.len() == 1
        {
            let name = segments[0].clone();
            if let Some(binding_id) = self.binding_id_for_path(target, &name)
                && let Some(val_ty) = self.binding_slot_ref_ty(binding_id)
                && let Some(raw_place) = self.binding_place(binding_id)
            {
                let loaded =
                    self.emit_slot_ref_load(self.read_place_operand(raw_place.clone()), val_ty);
                self.emit_assign_op(Place::Local(loaded), target, op, value)?;
                if !self.builder.is_current_terminated() {
                    let loaded_op = self.own_or_copy_place(Place::Local(loaded));
                    self.emit_slot_ref_store(PreOperand::borrow_mut(raw_place), loaded_op);
                }
                return Ok(());
            }
        }
        if !self.try_lower_virtual_field_assign_op(target, op, value)? {
            // For pure compound targets (`g.player.vx += rhs`, `a[i].x += rhs`), read the current
            // value and evaluate `rhs` BEFORE taking the `BorrowMut` on the target so `rhs` can
            // freely read `g.player.vx` or sibling fields (especially when `g` is a `SlotRef`-backed
            // `mut` parameter).
            let is_single_segment_path =
                matches!(&self.body.exprs[target], AstExpr::Path(segs) if segs.len() == 1);
            if !is_single_segment_path && self.is_pure_assign_target(target) {
                let mir_op = Self::convert_assign_op(op);
                let target_ty = self.expr_ty(target)?;
                let current_local = self.checked_temp(target_ty.clone());
                let current_op = self.lower_to_operand(target)?;
                self.assign_operand(Place::local(current_local), current_op);
                let current = self.read_place_operand(Place::local(current_local));
                let value_ty = self.expr_ty(value)?;
                let rhs = self.lower_to_operand(value)?;
                let result_local = self.checked_temp(target_ty.clone());
                let result_tir = self
                    .tir_expr_type(target)
                    .cloned()
                    .unwrap_or_else(|_| Tir2Ty::from(&target_ty));
                self.meta
                    .set_local_tir_ty(result_local, Some(result_tir.clone()));
                self.builder.local_decl_mut(result_local).meta.is_copy =
                    is_copy_tir_type(self.db, &result_tir);
                match Self::typed_operator(mir_op, &target_ty, &value_ty) {
                    Some(kind) => {
                        self.assign_typed_operator(
                            Place::local(result_local),
                            mir_op,
                            kind,
                            [(current, &target_ty), (rhs, &value_ty)],
                        );
                    }
                    None => {
                        self.lower_binary_via_interface(
                            target,
                            mir_op,
                            current,
                            rhs,
                            value,
                            &value_ty,
                            &target_ty,
                            Place::local(result_local),
                        )?;
                    }
                }
                if !self.builder.is_current_terminated() {
                    let place = self.lower_lvalue(target)?;
                    let mode = self.effective_access_mode(AccessMode::Own, &result_tir);
                    if let Place::Index {
                        base,
                        index,
                        kind: IndexKind::Map,
                    } = place
                    {
                        let key_op = self.own_or_copy_place(Place::local(index));
                        self.emit_map_call(
                            PreOperand::borrow_mut(*base),
                            key_op,
                            IndexAccess::Store(PreOperand::place_with_mode(
                                mode,
                                Place::Local(result_local),
                            )),
                        )?;
                    } else {
                        self.assign_value(
                            place,
                            PreOperand::place_with_mode(mode, Place::Local(result_local)),
                            &target_ty,
                        );
                    }
                }
            } else {
                let place = self.lower_lvalue(target)?;
                self.emit_assign_op(place, target, op, value)?;
            }
        }
        Ok(())
    }

    /// The subscript of `base?.[index]`, evaluated once. `?.[]` is null-safe in
    /// the subscript too: a null one leaves for `bb_null`, whether the element
    /// is read or stored.
    fn lower_null_safe_index(
        &mut self,
        index: AstExprId,
        bb_null: BlockId,
    ) -> Lowered<(Local, RuntimeTy)> {
        let index_ty = self.expr_ty(index)?;
        let index_op = self.lower_index_operand(index)?;
        let index_local = self.operand_to_local(index_op, index_ty.clone());
        // `strip_null` leaves `null` itself as it is.
        if index_ty == RuntimeTy::Null || index_ty != index_ty.strip_null() {
            let bb_real = self.builder.create_block();
            self.emit_null_test(index_local, bb_null, bb_real);
            self.builder.set_current_block(bb_real);
        }
        Ok((index_local, index_ty))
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
            let base_place = *base;
            let receiver_read = self.read_place_operand(base_place.clone());
            let key_read = self.read_place_operand(Place::local(index));
            self.emit_map_call(receiver_read, key_read, IndexAccess::Read(current.clone()))?;
            self.emit_assign_op(current.clone(), target, op, value)?;
            let key_store = self.own_or_copy_place(Place::local(index));
            let cur_store = self.own_or_copy_place(current);
            self.emit_map_call(
                PreOperand::borrow_mut(base_place),
                key_store,
                IndexAccess::Store(cur_store),
            )?;
            return Ok(());
        }
        let mir_op = Self::convert_assign_op(op);
        let present_ty = match &self.body.exprs[target] {
            AstExpr::Path(_) => self
                .inference()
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
        let present_op = self.read_place_operand(present);
        self.assign_operand(current.clone(), present_op);
        let current = self.read_place_operand(current);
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
            let present_op = this.read_place_operand(present);
            this.lower_member_access_with_base(expr_id, base, field, dest, Some(&present_op))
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
        let (bb_null, bb_join) = match self.active_chain_null_exit() {
            Some(bb_null) => (bb_null, None),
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

    /// Lower the access half of `base?.[index]`, with the base already known
    /// non-null. A null subscript is null as well, through `bb_null`.
    fn lower_optional_index_access(
        &mut self,
        base: Place,
        base_ty: &RuntimeTy,
        index: AstExprId,
        dest: Place,
        bb_null: BlockId,
    ) -> Lowered<()> {
        let base_op = self.read_place_operand(base);
        let (index_local, index_ty) = self.lower_null_safe_index(index, bb_null)?;
        let index_op = self.read_place_operand(Place::local(index_local));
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
                    let kind_ty = self.interner.resolve_runtime_ty_hir(&kind.ty());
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
    Spawn,
}

/// Callee resolved inside `lower_call_with_callee` before interning into
/// `ModuleInterner`: keeps call-site-lowered intrinsics and intercepted stdlib
/// methods (`length`, primitive `string.from`) from polluting the module's
/// function import table or trying to intern no-slot local intrinsics.
enum LoweredCallee<'db> {
    Direct(FunctionRef<'db>),
    Value(PreOperand),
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

    /// Lower `x?.m(...)`: null-test the receiver, then lower the call as
    /// `x.m(...)` on the non-null path ([`Self::lower_unless_null`]).
    ///
    /// `member_call` is `callee` viewed as a plain [`AstExpr::MemberAccess`];
    /// `callee` itself stays the original expression id, so every TIR lookup
    /// (resolution, call plan, receiver type) keys on the node the type checker
    /// recorded.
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
        let shared_exit = self.active_chain_null_exit();
        let bb_null = shared_exit.unwrap_or_else(|| self.builder.create_block());
        self.emit_null_test(value, bb_null, bb_present);

        self.builder.set_current_block(bb_present);
        let key = self.expr_metadata_key(tested);
        let outer = self.state.evaluated.insert(key, value);
        let lowered = present(self, dest.clone());
        match outer {
            Some(outer) => self.state.evaluated.insert(key, outer),
            None => self.state.evaluated.remove(&key),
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

    /// Lower the callee as a *value* when the direct-call paths decline it.
    /// For `x?.m(...)` the null guard has already run and `callee_expr` is the
    /// normalized `x.m` view, so lowering the arena node (`x?.m`) here would
    /// emit a second null test. Lower the member access itself instead.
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
            return Ok(LoweredCallee::Value(
                self.read_place_operand(Place::local(tmp)),
            ));
        }
        self.lower_callee_operand(call, callee)
    }

    fn lower_callee_operand(
        &mut self,
        call: AstExprId,
        callee: AstExprId,
    ) -> Lowered<LoweredCallee<'db>> {
        use crate::inference_provider::MemberResolution;
        let named = match self.inference().callee_resolution(callee) {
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
        let callee_mode = match self
            .tir_expr_type(callee)
            .ok()
            .map(|ty| self.resolve_ty_projections(ty))
        {
            Some(Tir2Ty::Function {
                kind: baml_type::ClosureKind::Mut,
                ..
            }) => AccessMode::BorrowMut,
            _ => AccessMode::Borrow,
        };
        Ok(LoweredCallee::Value(
            self.with_view_context(true, |this| {
                this.lower_to_operand_with_mode(callee, callee_mode)
            })?,
        ))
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

        if self.try_lower_explicit_drop_call(expr_id, callee, callee_expr, args, &dest)? {
            return Ok(());
        }
        if self.try_lower_reflect_is_owned_call(expr_id, callee, args, &dest)? {
            return Ok(());
        }
        if self.try_lower_interface_item_call(expr_id, callee, args, &dest)? {
            return Ok(());
        }
        if self.try_lower_interface_dispatch(expr_id, callee, callee_expr, args, &dest)? {
            return Ok(());
        }
        if self.try_lower_dynamic_positional_call(expr_id, callee, &dest)? {
            return Ok(());
        }
        if self.check_spawn(callee) {
            let plan_arg = args
                .first()
                .copied()
                .expect("__spawn takes exactly one (plan) argument");
            let plan_operand = self.lower_to_operand_with_mode(plan_arg, AccessMode::Own)?;
            let target = self.builder.create_block();
            let (call_dest, projection) =
                self.call_result_place(dest, |this| this.expr_ty(expr_id))?;
            self.builder.spawn(plan_operand, call_dest.clone(), target);
            self.builder.set_current_block(target);
            self.register_scope_task(expr_id, &call_dest);
            self.store_call_result_in_new_block(call_dest, projection);
            return Ok(());
        }

        let method = match self.tir_resolution(callee) {
            Some(MemberResolution::Method {
                callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                receiver: Receiver::Bound,
            }) => Some(*func),
            _ => None,
        };
        let mut deferred_recv_mut_borrow: Option<(Local, Place, AstExprId)> = None;
        let (callee_val, receiver_op) = match (method, callee_expr) {
            (Some(func), AstExpr::MemberAccess { base, .. }) => {
                let recv_ownership =
                    baml_compiler2_hir_ty::callable::callable_signature(self.db, func)
                        .params
                        .first()
                        .map_or(baml_type::ParamOwnership::Look, |p| p.ownership);
                let recv_mode = match recv_ownership {
                    baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last => {
                        AccessMode::Own
                    }
                    baml_type::ParamOwnership::Mut => AccessMode::BorrowMut,
                    baml_type::ParamOwnership::Look => AccessMode::Borrow,
                };
                let receiver_op = self
                    .with_view_context(recv_mode == AccessMode::Borrow, |this| {
                        this.lower_to_operand_with_mode(*base, recv_mode)
                    })?;
                let receiver_op = self.null_free_receiver(callee, *base, receiver_op)?;
                (LoweredCallee::Direct(func), Some(receiver_op))
            }
            (Some(func), AstExpr::Path(segments)) => {
                let recv_ownership =
                    baml_compiler2_hir_ty::callable::callable_signature(self.db, func)
                        .params
                        .first()
                        .map_or(baml_type::ParamOwnership::Look, |p| p.ownership);
                let recv_mode = match recv_ownership {
                    baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last => {
                        AccessMode::Own
                    }
                    baml_type::ParamOwnership::Mut => AccessMode::BorrowMut,
                    baml_type::ParamOwnership::Look => AccessMode::Borrow,
                };
                let recv_segs = &segments[..segments.len() - 1];
                let skip_inner_slot_ref_borrow = recv_mode == AccessMode::BorrowMut
                    && recv_segs.len() >= 2
                    && self
                        .binding_id_for_path(callee, &recv_segs[0])
                        .is_some_and(|bid| self.binding_slot_ref_ty(bid).is_some())
                    && self.try_path_segments_place(callee, recv_segs).is_some();
                let prev_skip = self.state.skip_slot_ref_begin_borrow;
                self.state.skip_slot_ref_begin_borrow = skip_inner_slot_ref_borrow;
                let mut receiver_op = self.path_receiver_operand(callee, recv_segs)?;
                self.state.skip_slot_ref_begin_borrow = prev_skip;
                if let PreOperand::Place { place, .. } = receiver_op {
                    let recv_tir = if segments.len() == 2 {
                        self.tir_path_base_type(callee).cloned()
                    } else {
                        self.tir_path_segment_type(callee, segments.len() - 2)
                            .cloned()
                    };
                    let eff = recv_tir
                        .as_ref()
                        .map_or(recv_mode, |t| self.effective_access_mode(recv_mode, t));
                    // Two-phase borrow: defer the `BeginBorrow(BorrowMut)` on a `mut self`
                    // SlotLoad receiver temp until AFTER call args are evaluated so calls like
                    // `counts.push(counts.length())` evaluate their args first, while still
                    // exposing the write on the real place (`xs` / `cart.items`) to borrowck
                    // and `defer` dry-runs under `lend`!
                    if eff == AccessMode::BorrowMut
                        && let Place::Local(tmp_l) = place
                        && self.builder.local_decl(tmp_l).meta.is_synthetic_temp
                        && let Some(real_recv_place) =
                            self.try_path_segments_place(callee, recv_segs)
                        && real_recv_place != Place::Local(tmp_l)
                    {
                        let raw_allows_mut = self
                            .place_root_local(&real_recv_place)
                            .and_then(|r| self.builder.locals().get(r.0))
                            .is_none_or(|d| {
                                d.meta.kind == LocalKind::BorrowMut
                                    || d.meta.kind == LocalKind::Own
                                    || d.meta.is_mut_binding
                            });
                        self.builder.local_decl_mut(tmp_l).meta.kind = if raw_allows_mut {
                            LocalKind::BorrowMut
                        } else {
                            LocalKind::Borrow
                        };
                        self.builder.local_decl_mut(tmp_l).meta.is_mut_binding = raw_allows_mut;
                        deferred_recv_mut_borrow = Some((tmp_l, real_recv_place, callee));
                    }
                    receiver_op = PreOperand::place_with_mode(eff, place);
                }
                (LoweredCallee::Direct(func), Some(receiver_op))
            }
            (None, AstExpr::MemberAccess { .. }) if self.tir_resolution(callee).is_none() => {
                return Err(self.internal_error(
                    "MIR found a method call TIR recorded no member resolution for",
                    callee,
                ));
            }
            _ => (
                self.lower_normalized_callee_operand(expr_id, callee, callee_expr)?,
                None,
            ),
        };
        let direct_func_ref = match &callee_val {
            LoweredCallee::Direct(func) => Some(*func),
            LoweredCallee::Value(_) => None,
        };
        let mut arg_operands: Vec<PreOperand> = receiver_op.into_iter().collect();
        arg_operands.extend(self.lower_call_arg_operands_with_callee(
            expr_id,
            Some(callee),
            args,
            direct_func_ref,
            method.is_some(),
        )?);
        if let Some((tmp_l, real_recv_place, recv_loc)) = deferred_recv_mut_borrow {
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: tmp_l,
                    sources: vec![PreOperand::borrow_mut(real_recv_place)],
                    is_mut: true,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Expr(recv_loc)),
            );
        }

        let target = self.builder.create_block();

        if let LoweredCallee::Direct(func) = &callee_val {
            if ["Array", "Map", "Uint8Array"].iter().any(|owner| {
                self.is_lang_method(*func, baml_base::LangPackage::Baml, owner, "length")
            }) {
                if let Some(receiver_operand) = arg_operands.first() {
                    let place = match receiver_operand {
                        PreOperand::Place { place, .. } => place.clone(),
                        PreOperand::Constant(_) => {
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

        // Record CallSigInfo for Stage 2 borrow checking!
        let call_sig_opt = match &callee_val {
            LoweredCallee::Direct(func) => {
                let func_id = self.interner.intern_func(*func);
                let sig = call_sig_from_func_ref(self.db, *func);
                self.meta.func_call_sigs.insert(func_id, sig.clone());
                Some(sig)
            }
            LoweredCallee::Value(op) => {
                let mut sig = self.tir_expr_type(callee).ok().and_then(|ty| {
                    let resolved = self.resolve_ty_projections(ty);
                    call_sig_from_tir_fn(self.db, &resolved, "")
                });
                if let Some(l) = op.base_local()
                    && let Some(&bm_kind) = self.state.bound_method_kinds.get(&l)
                {
                    if let Some(s) = sig.as_mut() {
                        s.closure_kind = Some(bm_kind);
                    }
                }
                if let (Some(s), Some(l)) = (&sig, op.base_local()) {
                    self.meta.local_call_sigs.insert(l, s.clone());
                }
                sig
            }
        };

        let mut callee_operand = match callee_val {
            LoweredCallee::Direct(func) => {
                let func_id = self.interner.intern_func(func);
                PreOperand::Constant(Constant::Function(func_id))
            }
            LoweredCallee::Value(op) => op,
        };
        if let Some(ck) = call_sig_opt.as_ref().and_then(|s| s.closure_kind)
            && let PreOperand::Place { mode, .. } = &mut callee_operand
        {
            match ck {
                baml_type::ClosureKind::Once => *mode = AccessMode::Own,
                baml_type::ClosureKind::Mut => *mode = AccessMode::BorrowMut,
                baml_type::ClosureKind::Shared => {}
            }
        }

        let io_type_arg_count = self
            .io_callee(callee)
            .map(|fl| self.io_trailing_type_arg_count(fl));
        let is_io_call = io_type_arg_count.is_some();
        let call_type_arg_operands = self.lower_call_type_args(expr_id, io_type_arg_count);

        let owner_prefix_tys = self.call_plan_owner_prefix(expr_id, callee, &callee_operand)?;
        let receiver_class_type_arg_operands: Vec<PreOperand> = if !owner_prefix_tys.is_empty() {
            let generic_params = self.enclosing_generic_params();
            owner_prefix_tys
                .iter()
                .map(|ty_arg| self.load_type_value(ty_arg, &generic_params))
                .collect()
        } else {
            vec![]
        };

        let type_arg_operands: Vec<PreOperand> = if !receiver_class_type_arg_operands.is_empty() {
            let mut combined = receiver_class_type_arg_operands;
            combined.extend(call_type_arg_operands);
            combined
        } else {
            call_type_arg_operands
        };

        let receiver_base_expr = match (method, callee_expr) {
            (Some(_), AstExpr::MemberAccess { base, .. }) => Some(*base),
            _ => None,
        };
        let call_ret_is_copy = self
            .tir_expr_type(expr_id)
            .is_ok_and(|t| is_copy_tir_type(self.db, t));
        let mut from_unnamed_non_lends = false;
        let lends_args_snapshot: Option<Vec<(PreOperand, bool)>> =
            call_sig_opt.as_ref().and_then(|sig| {
                sig.lends.as_ref().map(|lends| {
                    lends
                        .places
                        .iter()
                        .filter_map(|lp| {
                            let idx = lp.param_local.0.checked_sub(1)?;
                            let mut raw_op = arg_operands.get(idx)?.clone();
                            let arg_ast_expr = if method.is_some() {
                                if idx == 0 {
                                    receiver_base_expr
                                } else {
                                    args.get(idx - 1).copied()
                                }
                            } else {
                                args.get(idx).copied()
                            };
                            if let Some(ae) = arg_ast_expr
                                && raw_op.base_local().is_some_and(|l| {
                                    self.builder.local_decl(l).meta.is_synthetic_temp
                                })
                                && let Ok(Some(place)) = self.try_place_for_lend(ae)
                            {
                                raw_op = PreOperand::place_with_mode(
                                    raw_op.mode().unwrap_or(AccessMode::Borrow),
                                    place,
                                );
                            }
                            if !call_ret_is_copy && let Some(ae) = arg_ast_expr {
                                let is_copy = self
                                    .tir_expr_type(ae)
                                    .is_ok_and(|t| is_copy_tir_type(self.db, t));
                                if !is_copy
                                    && !self.expr_resolves_to_place(ae)
                                    && !self.call_expr_is_lends(ae)
                                {
                                    from_unnamed_non_lends = true;
                                }
                            }
                            let projected_op = if lp.fields.is_empty() {
                                raw_op
                            } else if let PreOperand::Place { mode, mut place } = raw_op {
                                for &field in &lp.fields {
                                    place = Place::Field {
                                        base: Box::new(place),
                                        field,
                                    };
                                }
                                PreOperand::Place { mode, place }
                            } else {
                                raw_op
                            };
                            Some((projected_op, lp.is_mut))
                        })
                        .collect()
                })
            });

        let argument_layout = self.call_argument_layout(expr_id, arg_operands.len())?;
        let (call_operands, call_ntypeargs) = crate::signature::direct_call_operands_pre(
            self.interner,
            &callee_operand,
            type_arg_operands,
            arg_operands,
        );

        let call_lends_ret_mut = self.call_lends_ret_mut(callee, direct_func_ref) == Some(true);
        let (call_dest, projection, sr_local) = if call_lends_ret_mut {
            let sr = self.checked_temp(RuntimeTy::Unknown);
            self.builder.local_decl_mut(sr).meta.kind = LocalKind::Exclusive;
            self.builder.local_decl_mut(sr).meta.is_mut_binding = true;
            self.builder.local_decl_mut(sr).meta.is_lends_temp = true;
            if let Ok(tir) = self.tir_expr_type(expr_id).cloned() {
                self.meta.set_local_tir_ty(sr, Some(tir));
            }
            if let Ok(rt) = self.expr_ty(expr_id) {
                self.meta.slot_ref_locals.insert(sr, rt);
            }
            (Place::local(sr), None, Some(sr))
        } else {
            let (call_dest, projection) =
                self.call_result_place(dest.clone(), |this| this.expr_ty(expr_id))?;
            (call_dest, projection, None)
        };
        if is_io_call && matches!(callee_operand, PreOperand::Constant(Constant::Function(_))) {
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
        if let Some(lends_args) = lends_args_snapshot
            && !call_ret_is_copy
        {
            let lends_dest_local = sr_local.or_else(|| call_dest.base_local());
            if let Some(l) = lends_dest_local {
                self.builder.local_decl_mut(l).meta.is_lends_temp = true;
                self.builder.local_decl_mut(l).meta.owns_fresh = false;
                if self.builder.local_decl(l).meta.is_synthetic_temp {
                    self.builder.local_decl_mut(l).meta.kind = LocalKind::Exclusive;
                }
                self.builder.push_pre_stmt(
                    PreStmt::LendsCheck {
                        dest: l,
                        call_args: lends_args,
                        from_unnamed_non_lends,
                    },
                    Some(BorrowLocation::Expr(expr_id)),
                );
            }
        }
        if let Some(sr_local) = sr_local {
            let ret_ty = self.expr_ty(expr_id)?;
            self.finish_lends_mut_call_result(Some(expr_id), sr_local, &ret_ty, dest);
        } else {
            self.store_call_result_in_new_block(call_dest, projection);
        }
        Ok(())
    }

    /// The source function a path callee names: a one-segment name as it
    /// resolves in scope; a longer path by what the checker resolved it to.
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
                ResolvedName::Item(Definition::Function(fl)) => Some(fl),
                _ => None,
            }
        } else {
            self.member_callee_func_loc(callee)
        }
    }

    fn member_callee_func_loc(&self, callee: AstExprId) -> Option<FunctionLoc<'db>> {
        self.tir_resolution(callee)
            .and_then(|res| resolution_func_loc(res))
    }

    fn io_callee(&self, callee: AstExprId) -> Option<FunctionLoc<'db>> {
        match &self.body.exprs[callee] {
            AstExpr::Path(_) => self.path_callee_func_loc(callee),
            // `f?.read` resolves to the same member — `?.` only decides
            // *whether* the call happens — so an optional-chained sys-op must
            // be recognized too. Missing it left `f?.read()` as a plain `call`
            // of a body-less builtin, with any omitted defaulted arg still an
            // `OmittedArg` sentinel by the time it reached the engine.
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
        match baml_compiler2_hir::body::function_body(self.db, func_loc) {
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

    fn materialize_site_token(&self, token: SiteToken, expr_id: AstExprId) -> PreRvalue {
        match token {
            SiteToken::File => {
                let path =
                    baml_compiler2_hir::file_package::artifact_source_path(self.db, self.file);
                Rvalue::Use(PreOperand::Constant(Constant::String(path)))
            }
            SiteToken::Line | SiteToken::Column => {
                let text = self.file.written_text(self.db);
                let byte_offset = self
                    .span_for_expr(expr_id)
                    .map_or(0usize, |s| {
                        usize::from(self.file.written_range(self.db, s.range).start())
                    })
                    .min(text.len());
                let (line, col) = byte_offset_to_line_col(text, byte_offset);
                let value = if matches!(token, SiteToken::Line) {
                    line
                } else {
                    col
                };
                Rvalue::Use(PreOperand::Constant(Constant::Int(value)))
            }
            SiteToken::Function => {
                let name = self.current_site_function_name();
                Rvalue::Use(PreOperand::Constant(Constant::String(name)))
            }
            SiteToken::PackageName => Rvalue::Use(PreOperand::Constant(Constant::String(
                package_name_token(self.db, self.file.source_root(self.db)),
            ))),
            SiteToken::Package => Rvalue::PackageConst(baml_type::wire::DepSlot::SELF),
        }
    }

    fn current_site_function_name(&self) -> String {
        fn format_callee(root_name: &str, callee: &InlineCallee) -> String {
            match callee {
                InlineCallee::Func(_) => root_name.to_owned(),
                InlineCallee::Inline { name, .. } => name.clone(),
                InlineCallee::Synthetic {
                    parent,
                    kind,
                    ordinal,
                } => {
                    let parent_name = format_callee(root_name, parent);
                    match kind {
                        SyntheticKind::Lambda => format!("{parent_name}#lambda_{ordinal}"),
                        SyntheticKind::Tagged => format!("{parent_name}#tagged_{ordinal}"),
                    }
                }
            }
        }
        let root_name = if let Some(func_loc) = self.func_loc {
            definition_short_name(self.db, Definition::Function(func_loc))
        } else {
            "$init".to_owned()
        };
        format_callee(&root_name, self.builder.callee())
    }
}

pub(crate) fn byte_offset_to_line_col(text: &str, byte_offset: usize) -> (i64, i64) {
    let offset = byte_offset.min(text.len());
    let prefix = &text[..offset];
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let line =
        i64::try_from(prefix.bytes().filter(|&b| b == b'\n').count() + 1).unwrap_or(i64::MAX);
    let col = i64::try_from(text[line_start..offset].chars().count() + 1).unwrap_or(i64::MAX);
    (line, col)
}

impl<'db> LoweringContext<'_, 'db> {
    fn ty_to_template(&self, ty: &Tir2Ty, generic_params: &[ParamTy]) -> TyTemplate {
        tir2_to_template(ty, &self.runtime(), generic_params)
    }

    /// Return the list of generic parameter names in scope for the
    /// **enclosing** function being lowered.  Empty for top-level expressions
    /// that have no enclosing generic function.
    ///
    /// When the enclosing function is a method on a generic class, the
    /// class-level params come first, followed by the function-level params
    /// — matching TIR's `enclosing_class_generic_params ++ generic_params`
    /// convention (see `baml_compiler2_hir_ty::callable`).  This keeps MIR's
    /// view of in-scope generics consistent with how TIR types the body.
    ///
    /// Runtime lowering is responsible for seeding this frame layout: direct
    /// method calls prepend receiver class args, and interface dispatch seeds
    /// either static guard args or the matched receiver instance's class args.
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

    fn emit_frame_type_arg_ops(&mut self, tys: &[Tir2Ty]) -> Vec<PreOperand> {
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
                .branch(PreOperand::copy(Place::local(satisfied)), next, miss);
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

    fn type_operand_as_type(
        &mut self,
        operand: AstExprId,
        value: PreOperand,
    ) -> Lowered<PreOperand> {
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
        Ok(PreOperand::copy(Place::local(converted)))
    }

    fn load_type_value(&mut self, ty: &Tir2Ty, generic_params: &[ParamTy]) -> PreOperand {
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
        PreOperand::copy(Place::local(temp))
    }

    fn call_plan_owner_prefix(
        &self,
        call: AstExprId,
        callee: AstExprId,
        callee_operand: &PreOperand,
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
        if let PreOperand::Constant(Constant::Function(func_id)) = callee_operand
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
    ) -> Vec<PreOperand> {
        if max_count == Some(0) {
            return Vec::new();
        }
        let Some(plan) = self.tir_call_plan(call_expr_id).cloned() else {
            return Vec::new();
        };

        // The inference plan is authoritative for every written slot. In
        // particular, extraction-contract types must never be re-lowered
        // from AST syntax under MIR's ordinary type position. The callee's
        // synthetic effect parameters follow its written ones in the frame
        // and are never written: they pass what the checker inferred.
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
        // Seed every inferred arg — including an all-`unknown` list. It is a
        // system invariant that a callee frame supplies every slot its
        // templates reference (`TyTemplate::substitute` reports an
        // out-of-range ref as a frame-layout error), so a generic callee's
        // frame is always seeded at full declared width; a `T` inferred to the
        // top type is an explicit `unknown` slot, which is how
        // `reflect.Type.of<T>()` under an unknown-typed call still reflects
        // the honest top type.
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
        let templates: Vec<crate::TyTemplate> = self
            .planned_generic_apply_type_arg_templates(expr_id)
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        if let Some(thunk) = self.synthesize_mut_param_slot_ref_thunk(expr_id, item, &templates)? {
            self.builder.assign(dest, thunk);
            return Ok(());
        }
        let value = resolved_function_value_pre(self.interner, item, templates);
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
    ) -> Lowered<PreRvalue> {
        if let Some(thunk) = self.synthesize_call_site_builtin_thunk(expr_id, item)? {
            return Ok(thunk);
        }
        let templates: Vec<crate::TyTemplate> = self
            .inferred_value_type_arg_templates(expr_id, item)?
            .unwrap_or_default()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        if let Some(thunk) = self.synthesize_mut_param_slot_ref_thunk(expr_id, item, &templates)? {
            return Ok(thunk);
        }
        Ok(resolved_function_value_pre(self.interner, item, templates))
    }

    fn call_site_builtin_thunk_kind(&self, item: FunctionRef<'db>) -> Option<CallSiteBuiltinThunk> {
        use baml_compiler2_ast::BuiltinKind;
        use baml_compiler2_hir::body::FunctionBody;

        match item {
            DeclRef::Source(func_loc) => {
                let body = baml_compiler2_hir::body::function_body(self.db, func_loc);
                matches!(body, FunctionBody::Builtin(BuiltinKind::Spawn))
                    .then_some(CallSiteBuiltinThunk::Spawn)
            }
            DeclRef::External(ext_fn) => {
                let pkg = ext_fn.package(self.db);
                if !baml_compiler2_hir::package::is_precompiled_stdlib(self.db, pkg) {
                    return None;
                }
                let row = baml_compiler2_hir_ty::extern_loc::extern_function_row(self.db, ext_fn);
                (row.builtin_kind == Some(BuiltinKind::Spawn))
                    .then_some(CallSiteBuiltinThunk::Spawn)
            }
        }
    }

    fn synthesize_call_site_builtin_thunk(
        &mut self,
        expr_id: AstExprId,
        item: FunctionRef<'db>,
    ) -> Lowered<Option<PreRvalue>> {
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
            let mut b = MirBuilder::<RuntimeMir>::new(lambda_callee.clone(), arity);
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
        if !self.lenient_for_borrowck {
            optimize::optimize_function(self.interner, &lambda_callee, &mut lambda_mir, self.opt);
        }
        lambda_mir.signature = Some(crate::ir::RuntimeSignature {
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: frame_type_param_names(&generic_params),
            generic_param_bounds: Vec::new(),
            display_param_types: sig_display_param_types,
            display_return_type: sig_display_return_type,
            param_names: sig_param_names,
            param_has_default: sig_param_has_default,
            param_ownership: vec![baml_type::ParamOwnership::Look; sig_param_types.len()],
            closure_kind: baml_type::ClosureKind::Shared,
            has_lends: false,
            param_types: sig_param_types,
            return_type: sig_return_type,
            throws_type: baml_bcu::mir::TyTemplate::Never,
        });

        let lambda_idx = self.meta.prebuilt_lambdas.len();
        self.meta.prebuilt_lambdas.push(lambda_mir);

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

    /// `dest = receiver.m` as a bound method value. An inherent method's owner
    /// frame is the receiver's class arguments, which it supplies at bind time;
    /// a matched impl's is the frame the checker carried, which a receiver's
    /// class arguments do not express, so it is written out; a virtual slot's
    /// is that of the impl its receiver's run-time type selects at bind time.
    /// The reference's inferred own type arguments, when it has any, follow the
    /// owner frame.
    fn bound_method_receiver_mode(&self, callee: &MethodCallee<'db>) -> AccessMode {
        let self_ownership = callee
            .callable(self.db)
            .and_then(|func| {
                baml_compiler2_hir_ty::callable::callable_signature(self.db, func)
                    .params
                    .first()
                    .map(|p| p.ownership)
            })
            .unwrap_or(baml_type::ParamOwnership::Look);
        match self_ownership {
            baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last => AccessMode::Own,
            baml_type::ParamOwnership::Mut => AccessMode::BorrowMut,
            baml_type::ParamOwnership::Look => AccessMode::Borrow,
        }
    }

    fn assign_bound_method_value(
        &mut self,
        expr_id: AstExprId,
        dest: Place,
        callee: &MethodCallee<'db>,
        receiver: PreOperand,
    ) -> Lowered<()> {
        let recv_mode = self.bound_method_receiver_mode(callee);
        let receiver = match receiver {
            PreOperand::Place { place, .. } => {
                let eff_mode = if recv_mode == AccessMode::BorrowMut {
                    AccessMode::BorrowMut
                } else if let Some(root_l) = self.place_root_local(&place)
                    && self
                        .meta
                        .local_tir_tys
                        .get(root_l.0)
                        .and_then(Option::as_ref)
                        .is_some_and(|t| {
                            matches!(place, Place::Local(_) | Place::Deref(_))
                                && is_copy_tir_type(self.db, t)
                        })
                {
                    AccessMode::Copy
                } else {
                    recv_mode
                };
                PreOperand::place_with_mode(eff_mode, place)
            }
            other @ PreOperand::Constant(_) => other,
        };
        if let Place::Local(dl) | Place::Deref(CellId::Local(dl)) = &dest {
            match recv_mode {
                AccessMode::Own => {
                    self.state
                        .bound_method_kinds
                        .insert(*dl, baml_type::ClosureKind::Once);
                }
                AccessMode::BorrowMut => {
                    self.state
                        .bound_method_kinds
                        .insert(*dl, baml_type::ClosureKind::Mut);
                }
                _ => {}
            }
        }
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
            MethodCallee::Virtual { .. } => {
                self.assign_virtual_bound_method(expr_id, dest, callee, receiver)
            }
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
        type_args: Vec<PreOperand>,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<()> {
        let ntypeargs = type_args.len();
        let mut operands = type_args;
        operands.extend(self.lower_call_arg_operands_with_callee(
            expr_id,
            None,
            args,
            Some(func),
            false,
        )?);
        let func_id = self.interner.intern_func(func);
        let sig_info = call_sig_from_func_ref(self.db, func);
        self.meta.func_call_sigs.insert(func_id, sig_info);
        let layout = self.call_argument_layout(expr_id, operands.len() - ntypeargs)?;
        self.emit_direct_call(
            func,
            operands,
            ntypeargs,
            layout,
            self.call_trace_arg(expr_id).is_some(),
            self.expr_ty(expr_id)?,
            Some(expr_id),
            dest.clone(),
        )?;
        Ok(())
    }

    fn assign_resolved_bound_method(
        &mut self,
        expr_id: AstExprId,
        dest: Place,
        func: FunctionRef<'db>,
        frame: &[Tir2Ty],
        receiver: PreOperand,
    ) -> Lowered<()> {
        let templates: Vec<crate::TyTemplate> = self
            .resolved_frame_templates(expr_id, func, frame)?
            .iter()
            .map(|t| self.intern_template(t))
            .collect();
        let receiver_ty =
            crate::dispatch::operand_ty_pre(self.interner, self.builder.declared(), &receiver);
        let generic_params = self.enclosing_generic_params();
        let runtime = self.runtime();
        let value = bound_method_pre(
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
        bound: PreRvalue,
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
                value: self.own_or_copy_place(Place::local(bound_local)),
                type_arg_templates: bcu_templates,
            },
        );
        Ok(())
    }

    fn unbound_interface_item_callee(&self, base: AstExprId) -> Option<MethodCallee<'db>> {
        use crate::inference_provider::MemberResolution;
        match self.tir_resolution(base)? {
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
            if let ResolvedName::Item(Definition::Function(func)) = resolve_name_at_in_scope(
                self.db,
                self.file,
                span_start,
                &segments[0],
                self.scope_func_name.as_ref(),
            ) {
                return Some(DeclRef::Source(func));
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
    fn lower_to_operand(&mut self, expr_id: AstExprId) -> Lowered<PreOperand> {
        self.lower_to_operand_with_mode(expr_id, AccessMode::Borrow)
    }

    fn lower_to_operand_with_mode(
        &mut self,
        expr_id: AstExprId,
        desired_mode: AccessMode,
    ) -> Lowered<PreOperand> {
        if let Some(&value) = self.state.evaluated.get(&self.expr_metadata_key(expr_id)) {
            let expr_tir = self
                .tir_expr_type(expr_id)
                .cloned()
                .unwrap_or_else(|_| Tir2Ty::from(&self.local_decl_ty(value)));
            let mode = self.effective_access_mode(desired_mode, &expr_tir);
            return Ok(PreOperand::place_with_mode(mode, Place::local(value)));
        }
        if let Some(direct_place) = self.try_direct_place(expr_id)
            && let Ok(expr_tir) = self.tir_expr_type(expr_id).cloned()
        {
            let mode = self.effective_access_mode(desired_mode, &expr_tir);
            if mode != AccessMode::Copy {
                return Ok(PreOperand::place_with_mode(mode, direct_place));
            }
        }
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
            && let Some(local_ty) = self.place_ty_pre(&place)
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
        let temp = self.checked_temp(ty.clone());
        let expr_tir = self
            .tir_expr_type(expr_id)
            .cloned()
            .unwrap_or_else(|_| Tir2Ty::from(&ty));
        self.meta.set_local_tir_ty(temp, Some(expr_tir.clone()));
        self.builder.local_decl_mut(temp).meta.is_copy = is_copy_tir_type(self.db, &expr_tir);
        let is_projection_read = self.expr_is_projection_read(expr_id);
        let effective_desired = if is_projection_read
            && desired_mode == AccessMode::Exclusive
            && !is_copy_tir_type(self.db, &expr_tir)
        {
            AccessMode::Borrow
        } else {
            desired_mode
        };
        let is_fresh = !self.expr_resolves_to_place(expr_id) && !is_projection_read;
        if is_fresh {
            self.builder.local_decl_mut(temp).meta.owns_fresh = true;
            if matches!(
                effective_desired,
                AccessMode::Borrow | AccessMode::BorrowMut | AccessMode::Exclusive
            ) && !is_copy_tir_type(self.db, &expr_tir)
            {
                self.builder.local_decl_mut(temp).meta.kind = LocalKind::Exclusive;
                if effective_desired == AccessMode::BorrowMut {
                    self.builder.local_decl_mut(temp).meta.is_mut_binding = true;
                }
            }
        } else if !matches!(effective_desired, AccessMode::Own)
            && !is_copy_tir_type(self.db, &expr_tir)
        {
            let meta = &mut self.builder.local_decl_mut(temp).meta;
            meta.kind = if effective_desired == AccessMode::BorrowMut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            meta.is_mut_binding = effective_desired == AccessMode::BorrowMut;
            meta.may_drop = false;
        }
        self.lower_expr_with_mode(expr_id, Place::local(temp), effective_desired)?;
        let mode = self.effective_access_mode(effective_desired, &expr_tir);
        Ok(PreOperand::place_with_mode(mode, Place::Local(temp)))
    }

    fn expr_is_projection_read(&self, expr_id: AstExprId) -> bool {
        match &self.body.exprs[expr_id] {
            AstExpr::MemberAccess { member, .. } | AstExpr::OptionalMemberAccess { member, .. } => {
                if member.as_str().parse::<usize>().is_ok() {
                    return true;
                }
                if let Some(res) = self.tir_resolution(expr_id) {
                    use crate::inference_provider::MemberResolution;
                    matches!(
                        res,
                        MemberResolution::Field { .. }
                            | MemberResolution::InterfaceVirtualField { .. }
                    )
                } else {
                    true
                }
            }
            AstExpr::Index { .. } | AstExpr::OptionalIndex { .. } => true,
            _ => false,
        }
    }

    fn lower_index_operand(&mut self, index: AstExprId) -> Lowered<PreOperand> {
        if let AstExpr::Literal(_) = &self.body.exprs[index]
            && let RuntimeTy::Literal(value, _) = self.expr_ty(index)?
        {
            let primitive = Tir2Ty::from_primitive(PrimitiveType::from_literal(&value));
            let prim_ty = self.convert_tir_ty_for_runtime(&primitive);
            let temp = self.temp(prim_ty);
            self.lower_expr(index, Place::local(temp))?;
            return Ok(PreOperand::copy(Place::Local(temp)));
        }
        self.lower_to_operand(index)
    }

    /// The operand a `throw` reads. A binding is read in place, a captured one
    /// through its cell, never through a temp: a thrown catch binding must
    /// still read the caught error's local, or it would not be a rethrow (see
    /// `caught_error_context`).
    fn lower_throw_operand(&mut self, expr_id: AstExprId) -> Lowered<PreOperand> {
        if let AstExpr::Path(segments) = &self.body.exprs[expr_id]
            && let [name] = segments.segments()
            && let Some(local) = self.local_for_path(expr_id, name)
        {
            return Ok(self.read_place_operand(self.value_place(local)));
        }
        self.lower_to_operand(expr_id)
    }

    fn span_for_borrow_loc(&self, loc: BorrowLocation) -> Option<baml_base::Span> {
        match loc {
            BorrowLocation::Expr(e) => self.span_for_expr(e),
            BorrowLocation::Stmt(s) => self.span_for_stmt(s),
            BorrowLocation::Pat(p) => self.span_for_pat(p),
            _ => None,
        }
    }

    fn internal_error(&self, message: &str, expr_id: AstExprId) -> MirInternalError {
        MirInternalError {
            message: message.to_string(),
            span: self.span_for_expr(expr_id).or_else(|| {
                self.builder
                    .current_source_span
                    .and_then(|s| self.span_for_borrow_loc(s))
            }),
        }
    }

    fn internal_error_here(&self, message: &str) -> MirInternalError {
        MirInternalError {
            message: message.to_string(),
            span: self
                .builder
                .current_source_span
                .and_then(|s| self.span_for_borrow_loc(s)),
        }
    }

    fn lower_condition_operand(&mut self, condition: AstExprId) -> Lowered<PreOperand> {
        let op = self.lower_to_operand(condition)?;
        // `!value` performs truthiness itself, so its operand need not have a
        // TIR adjustment. Predicate lowering can remove that Not; the branch
        // must still receive an exact bool, including on this path.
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
        Ok(PreOperand::copy(Place::Local(coerced)))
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
        expr_id: AstExprId,
        condition: AstExprId,
        then_branch: AstExprId,
        else_branch: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        self.lower_if_arms(
            Some(expr_id),
            |this, bb_then, bb_else| this.lower_condition(condition, bb_then, bb_else),
            |_| Ok(()),
            then_branch,
            else_branch,
            dest,
        )
    }

    fn lower_if_arms(
        &mut self,
        _if_expr_id: Option<AstExprId>,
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

        let branch_mode = if self.state.expecting_view {
            AccessMode::Borrow
        } else {
            AccessMode::Own
        };

        self.builder.set_current_block(bb_then);
        let then_cleanup_depth = self.state.active_cleanups.len();
        bind(self)?;
        self.lower_expr_with_mode(then_branch, dest.clone(), branch_mode)?;
        self.pop_pre_cleanups_to_depth(then_cleanup_depth);
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_else);
        let else_cleanup_depth = self.state.active_cleanups.len();
        if let Some(else_expr) = else_branch {
            self.lower_expr_with_mode(else_expr, dest, branch_mode)?;
        } else {
            self.assign_constant(dest, Constant::Null);
        }
        self.pop_pre_cleanups_to_depth(else_cleanup_depth);
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    fn pattern_contains_borrow_mut(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Bind {
                ownership,
                is_mut,
                subpat,
                ..
            } => {
                *is_mut
                    || *ownership == Some(baml_compiler2_ast::BindingOwnership::BorrowMut)
                    || subpat.is_some_and(|s| self.pattern_contains_borrow_mut(s))
            }
            AstPattern::Class {
                ownership, fields, ..
            } => {
                *ownership == Some(baml_compiler2_ast::BindingOwnership::BorrowMut)
                    || fields
                        .iter()
                        .any(|f| f.is_mut || self.pattern_contains_borrow_mut(f.pat))
            }
            AstPattern::Tuple {
                ownership,
                elements,
            } => {
                *ownership == Some(baml_compiler2_ast::BindingOwnership::BorrowMut)
                    || elements
                        .iter()
                        .any(|p| self.pattern_contains_borrow_mut(*p))
            }
            AstPattern::Array {
                ownership,
                prefix,
                suffix,
                ..
            } => {
                *ownership == Some(baml_compiler2_ast::BindingOwnership::BorrowMut)
                    || prefix.iter().any(|p| self.pattern_contains_borrow_mut(*p))
                    || suffix.iter().any(|p| self.pattern_contains_borrow_mut(*p))
            }
            AstPattern::Or(pats) => pats.iter().any(|p| self.pattern_contains_borrow_mut(*p)),
            _ => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_if_let(
        &mut self,
        _expr_id: AstExprId,
        if_ownership: baml_compiler2_ast::BindingOwnership,
        pattern: AstPatId,
        scrutinee: AstExprId,
        then_branch: AstExprId,
        else_branch: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        let outer_cleanup_depth = self.state.active_cleanups.len();
        let inherited_own = if_ownership == baml_compiler2_ast::BindingOwnership::Own;
        let has_mut_pat = if_ownership == baml_compiler2_ast::BindingOwnership::BorrowMut
            || (!inherited_own && self.pattern_contains_borrow_mut(pattern));
        let is_fresh = !self.expr_resolves_to_place(scrutinee);
        let scrutinee_mode = if inherited_own && is_fresh {
            AccessMode::Own
        } else if has_mut_pat {
            AccessMode::BorrowMut
        } else {
            AccessMode::Borrow
        };
        let scrutinee_local = self.with_view_context(!inherited_own && !has_mut_pat, |this| {
            this.scrutinee_local_with_mode(scrutinee, scrutinee_mode)
        })?;
        let is_lends = self.builder.local_decl(scrutinee_local).meta.is_lends_temp;
        if !is_lends && is_fresh {
            let always_owned = self.scrutinee_always_owned(scrutinee, scrutinee_local);
            self.builder.local_decl_mut(scrutinee_local).meta.owns_fresh = true;
            self.builder.local_decl_mut(scrutinee_local).meta.kind =
                if inherited_own || always_owned {
                    LocalKind::Own
                } else {
                    LocalKind::Exclusive
                };
            self.state
                .active_cleanups
                .push(ActivePreCleanup::Local(scrutinee_local));
        }

        let bb_then = self.builder.create_block();
        let bb_else = self.builder.create_block();
        let bb_join = self.builder.create_block();

        self.lower_pattern_test(scrutinee_local, pattern, bb_then, bb_else)?;

        let branch_mode = if self.state.expecting_view {
            AccessMode::Borrow
        } else {
            AccessMode::Own
        };

        self.builder.set_current_block(bb_then);
        let then_cleanup_depth = self.state.active_cleanups.len();
        self.state.scope_depth += 1;
        let site = DefinitionSite::PatternBinding(pattern);
        let ownership = if inherited_own {
            baml_compiler2_ast::BindingOwnership::Own
        } else if has_mut_pat {
            baml_compiler2_ast::BindingOwnership::BorrowMut
        } else {
            baml_compiler2_ast::BindingOwnership::Borrow
        };
        if !inherited_own && self.pattern_contains_structural(pattern) {
            self.bind_structural_borrow_pattern(scrutinee_local, pattern, site, ownership)?;
        } else {
            self.bind_pattern_with_ownership(scrutinee_local, pattern, site, ownership)?;
        }
        self.lower_expr_with_mode(then_branch, dest.clone(), branch_mode)?;
        self.pop_pre_cleanups_to_depth(then_cleanup_depth);
        self.state.scope_depth -= 1;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_else);
        let else_cleanup_depth = self.state.active_cleanups.len();
        if let Some(else_expr) = else_branch {
            self.lower_expr_with_mode(else_expr, dest, branch_mode)?;
        } else {
            self.assign_constant(dest, Constant::Null);
        }
        self.pop_pre_cleanups_to_depth(else_cleanup_depth);
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        self.builder.set_current_block(bb_join);
        self.pop_pre_cleanups_to_depth(outer_cleanup_depth);
        Ok(())
    }

    fn lower_object(
        &mut self,
        expr_id: AstExprId,
        members: &[AstObjectMember],
        dest: Place,
    ) -> Lowered<()> {
        let in_view = self.state.expecting_view;
        let type_arg_templates = self.object_class_type_arg_templates(expr_id)?;
        let ty = self.expr_ty(expr_id)?;
        let RuntimeTy::Class(head, class_args) = &ty else {
            return Err(self.internal_error_here(&format!(
                "object literal typed `{}`, which is not a class",
                self.spelled(&ty)
            )));
        };
        let class = self.class_ref_of(head)?;
        let field_count = layout::class_field_count(self.db, class);
        let mut slots = vec![PreOperand::Constant(Constant::Null); field_count];
        let mut written_locals: Vec<Option<Local>> = vec![None; field_count];
        let mut overwritten_locals: Vec<Local> = Vec::new();
        let mut has_mut_struct_field = false;

        let mut seen_mut_field_roots: Vec<Local> = Vec::new();
        for (position, member) in members.iter().enumerate() {
            match member {
                AstObjectMember::Field(field) => {
                    let Some(slot) = layout::class_field_index(self.db, class, &field.name) else {
                        return Err(self.internal_error_here(&format!(
                            "object literal names field `{}`, which `{}` does not declare",
                            field.name,
                            class_display_name(self.db, class)
                        )));
                    };
                    let slot_idx = usize::try_from(slot).expect("u32 fits usize");
                    if !in_view && let Some(prev_local) = written_locals[slot_idx].take() {
                        overwritten_locals.push(prev_local);
                    }
                    let field_is_mut = layout::class_fields_with_mutability(self.db, class)
                        .iter()
                        .any(|(n, is_mut, _)| *n == field.name && *is_mut);
                    if field.mode == baml_compiler2_ast::PassMode::Mut {
                        self.builder.push_pre_stmt(
                            PreStmt::SurfaceError {
                                id: baml_compiler2_borrowck::DiagnosticId::ViewMutFromShared,
                                message: format!(
                                    "mutable field in view cannot `{}` from a `{}` place",
                                    baml_words::BORROW,
                                    baml_words::MUT
                                ),
                            },
                            Some(BorrowLocation::Expr(field.value)),
                        );
                        let sr_op = self.emit_slot_ref_for_place_inner(field.value, false, true)?;
                        if let Some(p) = self.try_place_for_lend(field.value)? {
                            let dup = p
                                .base_local()
                                .is_some_and(|l| seen_mut_field_roots.contains(&l));
                            if let Some(l) = p.base_local()
                                && !dup
                            {
                                seen_mut_field_roots.push(l);
                            }
                            slots[slot_idx] = if dup {
                                PreOperand::Constant(Constant::Null)
                            } else {
                                PreOperand::borrow_mut(p)
                            };
                        } else {
                            slots[slot_idx] = sr_op;
                        }
                    } else {
                        let val_op = self.lower_literal_elem(field.value, field.mode, in_view)?;
                        if in_view && field_is_mut && val_op.mode() == Some(AccessMode::Borrow) {
                            has_mut_struct_field = true;
                        }
                        if !in_view && let Some(l) = val_op.base_local() {
                            written_locals[slot_idx] = Some(l);
                        }
                        slots[slot_idx] = val_op;
                    }
                }
                AstObjectMember::Spread(spread) => {
                    let spread_is_place = self.expr_resolves_to_place(*spread);
                    let spread_mode = if in_view {
                        if spread_is_place {
                            AccessMode::Borrow
                        } else {
                            AccessMode::Exclusive
                        }
                    } else {
                        AccessMode::Own
                    };
                    // Read the spread source via Borrow first; for owned spreads (`!in_view`),
                    // emit a single whole-value `PreStmt::Destructure` below so Stage 2 checks
                    // `DestructureDropClass` and consumes the source cleanly without partial moves!
                    let operand = if !in_view && spread_is_place {
                        self.lower_to_operand_with_mode(*spread, AccessMode::Borrow)?
                    } else {
                        self.lower_to_operand_with_mode(*spread, spread_mode)?
                    };
                    let spread_ty = self.expr_ty(*spread)?;
                    let source = Place::Local(self.operand_to_local(operand, spread_ty));
                    let later = &members[position + 1..];
                    let mut spread_bindings: Vec<Local> = Vec::new();
                    let mut spread_discarded: Vec<Place> = Vec::new();
                    let mut spread_moves_non_copy = false;
                    for (name, _) in layout::class_fields(self.db, class) {
                        let overwritten_by_later = later.iter().any(|member| match member {
                            AstObjectMember::Field(field) => field.name == name,
                            AstObjectMember::Spread(_) => true,
                        });
                        let slot = self
                            .class_field_slot(class, &name, class_args)
                            .unwrap_or_else(|| unreachable!("the class declares its own field"));
                        let field_place = Place::Field {
                            base: Box::new(source.clone()),
                            field: slot.index,
                        };
                        if overwritten_by_later {
                            if !in_view {
                                spread_discarded.push(field_place);
                            }
                            continue;
                        }
                        if !in_view && let Some(prev_local) = written_locals[slot.index].take() {
                            overwritten_locals.push(prev_local);
                        }
                        let copied = self.checked_temp(slot.ty.clone());
                        let field_tir = Tir2Ty::from(&slot.ty);
                        let read_mode = self.effective_access_mode(AccessMode::Borrow, &field_tir);
                        if !in_view && read_mode != AccessMode::Copy {
                            spread_moves_non_copy = true;
                        }
                        self.assign_operand(
                            Place::local(copied),
                            PreOperand::place_with_mode(read_mode, field_place),
                        );
                        let slot_mode = if in_view && spread_mode == AccessMode::Borrow {
                            if read_mode == AccessMode::Borrow
                                && layout::class_fields_with_mutability(self.db, class)
                                    .iter()
                                    .any(|(n, is_mut, _)| *n == name && *is_mut)
                            {
                                has_mut_struct_field = true;
                            }
                            read_mode
                        } else {
                            self.effective_access_mode(AccessMode::Own, &field_tir)
                        };
                        slots[slot.index] =
                            PreOperand::place_with_mode(slot_mode, Place::local(copied));
                        if !in_view {
                            spread_bindings.push(copied);
                            written_locals[slot.index] = Some(copied);
                        }
                    }
                    if !in_view && (spread_moves_non_copy || !spread_is_place) {
                        self.builder.push_pre_stmt(
                            PreStmt::Destructure {
                                scrutinee: PreOperand::own(source),
                                bindings: spread_bindings,
                                discarded_places: spread_discarded,
                            },
                            Some(BorrowLocation::Expr(expr_id)),
                        );
                    }
                }
            }
        }
        let kind = self.class_aggregate(class, type_arg_templates);
        let construct_kind = if in_view {
            ConstructKind::Exclusive
        } else {
            ConstructKind::Own
        };
        if construct_kind == ConstructKind::Exclusive
            && let Place::Local(d) = &dest
            && self.builder.local_decl(*d).meta.is_synthetic_temp
        {
            self.builder.local_decl_mut(*d).meta.kind = LocalKind::Exclusive;
        }
        self.builder.push_pre_stmt(
            PreStmt::Construct {
                dest,
                kind: construct_kind,
                rvalue: Rvalue::Aggregate {
                    kind,
                    fields: slots,
                },
                has_mut_struct_field,
            },
            Some(BorrowLocation::Expr(expr_id)),
        );
        for old_local in overwritten_locals {
            if self.builder.local_decl(old_local).meta.may_drop {
                self.builder.push_pre_stmt(
                    PreStmt::DropLocal { local: old_local },
                    Some(BorrowLocation::Expr(expr_id)),
                );
            }
        }
        Ok(())
    }

    fn cached_or_lowered(
        &mut self,
        base: AstExprId,
        cached: Option<&PreOperand>,
    ) -> Lowered<PreOperand> {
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
        cached_base: Option<&PreOperand>,
    ) -> Lowered<()> {
        if let Ok(slot) = field.as_str().parse::<usize>() {
            let base_ty = self.receiver_ty(expr_id, base)?;
            let base_op = self.cached_or_lowered(base, cached_base)?;
            let tuple = self
                .unfold_index_receiver(&base_ty, &mut Vec::new())
                .strip_null();
            let base_local = self.operand_to_local(base_op, base_ty);
            let tuple = self.value_at(Place::local(base_local), tuple);
            let field_place = Place::Field {
                base: Box::new(tuple),
                field: slot,
            };
            let op = self.read_place_operand(field_place);
            self.assign_operand(dest, op);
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
                // An interface item named through its type: the callable the
                // `(Self, interface, item)` triple resolves to, `self`, if it
                // takes one, staying an ordinary first parameter.
                MemberResolution::Method {
                    callee: callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                    receiver: Receiver::Unbound,
                } => {
                    return self.lower_type_keyed_item_reference(expr_id, callee, dest);
                }
                // A method of a value, bound to it now.
                MemberResolution::Method {
                    callee,
                    receiver: Receiver::Bound,
                } => {
                    let recv_mode = self.bound_method_receiver_mode(callee);
                    let receiver_op = match cached_base {
                        Some(PreOperand::Place { place, .. }) => {
                            PreOperand::place_with_mode(recv_mode, place.clone())
                        }
                        Some(other) => other.clone(),
                        None => self.lower_to_operand_with_mode(base, recv_mode)?,
                    };
                    return self.assign_bound_method_value(expr_id, dest, callee, receiver_op);
                }
                MemberResolution::Field { .. }
                | MemberResolution::Variant { .. }
                | MemberResolution::InterfaceVirtualField { .. } => {}
            }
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
            let field_place = Place::Field {
                base: Box::new(Place::Local(base_local)),
                field: idx,
            };
            let op = self.read_place_operand(field_place);
            self.assign_operand(dest, op);
        } else {
            // The recorded view names the interface the access was *checked*
            // through, including the shared interface of a union receiver, which
            // no inspection of the receiver's type can recover.
            let handled_interface_field = match self.tir_virtual_field_view(expr_id) {
                Some(((tn, args, assoc), _index)) => self
                    .try_lower_interface_field_access(base_local, &tn, &args, &assoc, field, &dest),
                None => false,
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

    fn class_receiver_for_path_prefix(
        &self,
        expr_id: AstExprId,
        prefix_idx: usize,
        current_ty: &RuntimeTy,
    ) -> Option<(DeclName, Vec<RuntimeTy>)> {
        let tir_prefix_ty = if prefix_idx == 0 {
            self.tir_path_base_type(expr_id)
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
        let base_op = self.lower_to_operand_with_mode(base, AccessMode::Borrow)?;
        let index_ty = self.expr_ty(index)?;
        let index_op = self.lower_index_operand(index)?;
        self.emit_index_access(base_op, &base_ty, index_op, index_ty, dest)?;
        Ok(())
    }

    fn emit_index_access(
        &mut self,
        base_op: PreOperand,
        base_ty: &RuntimeTy,
        index_op: PreOperand,
        index_ty: RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        self.emit_index_access_with_mode(
            base_op,
            base_ty,
            index_op,
            index_ty,
            dest,
            AccessMode::Borrow,
        )
    }

    fn emit_index_access_with_mode(
        &mut self,
        base_op: PreOperand,
        base_ty: &RuntimeTy,
        index_op: PreOperand,
        index_ty: RuntimeTy,
        dest: Place,
        desired_elem_mode: AccessMode,
    ) -> Lowered<()> {
        let base_local = self.operand_to_local(base_op, base_ty.clone());
        let index_local = self.operand_to_local(index_op, index_ty);

        let kind = self.index_kind_of(base_ty);
        if kind == IndexKind::Map {
            return self.emit_map_call(
                self.read_place_operand(Place::local(base_local)),
                self.read_place_operand(Place::local(index_local)),
                IndexAccess::Read(dest),
            );
        }

        let elem_mode = self
            .place_ty_pre(&dest)
            .map(|rt| self.effective_access_mode(desired_elem_mode, &Tir2Ty::from(&rt)))
            .unwrap_or(desired_elem_mode);
        self.assign_operand(
            dest,
            PreOperand::place_with_mode(
                elem_mode,
                Place::Index {
                    base: Box::new(Place::Local(base_local)),
                    index: index_local,
                    kind,
                },
            ),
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
        receiver: PreOperand,
        key: PreOperand,
        access: IndexAccess,
    ) -> Lowered<()> {
        let Some(declared) =
            crate::dispatch::operand_ty_pre(self.interner, self.builder.declared(), &receiver)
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
        receiver: PreOperand,
        receiver_ty: &RuntimeTy,
        key: PreOperand,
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
                    IndexAccess::Read(dest) => {
                        let elem_mode = self
                            .place_ty_pre(&dest)
                            .map(|rt| {
                                self.effective_access_mode(AccessMode::Borrow, &Tir2Ty::from(&rt))
                            })
                            .unwrap_or(AccessMode::Borrow);
                        self.assign_operand(dest, PreOperand::place_with_mode(elem_mode, element));
                    }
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
                    let recv_op = self.read_place_operand(Place::Local(receiver));
                    self.assign_operand(Place::local(narrowed), recv_op);
                    let narrowed_op = self.read_place_operand(Place::Local(narrowed));
                    self.emit_index_on(narrowed_op, member, key.clone(), access.clone())?;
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
                        let key_ty = widened(crate::dispatch::operand_ty_pre(
                            self.interner,
                            self.builder.declared(),
                            &key,
                        ));
                        let value_ty = widened(crate::dispatch::operand_ty_pre(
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
                        let declared_key = crate::dispatch::operand_ty_pre(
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
                        // Each arm tests and binds the key as a `match` arm
                        // `let k: <member>` does: a snapshot narrowed in place.
                        // The last arm is tested too, and its failure is
                        // unreachable (every key member widens to one of the
                        // instantiations): an untested last arm reads the key
                        // unnarrowed, and the optimizer then copies a constant
                        // key into a dead arm whose callee declares another
                        // type, which its operand-type check rejects.
                        let key = self.operand_to_local(key, declared_key.clone());
                        let join = self.builder.create_block();
                        for idx in instantiations {
                            let arm = self.builder.create_block();
                            let next = self.builder.create_block();
                            let snapshot = self.temp(declared_key.clone());
                            let key_op = self.read_place_operand(Place::Local(key));
                            self.assign_operand(Place::local(snapshot), key_op);
                            let saved = self.state.atomic_pattern_test;
                            self.state.atomic_pattern_test = true;
                            let tested = self.emit_type_pattern_test(snapshot, &idx, arm, next);
                            self.state.atomic_pattern_test = saved;
                            tested?;
                            self.builder.set_current_block(arm);
                            let narrowed = self.temp(self.runtime().convert(&idx));
                            let snap_op = self.read_place_operand(Place::Local(snapshot));
                            self.assign_operand(Place::local(narrowed), snap_op);
                            let narrowed_op = self.read_place_operand(Place::Local(narrowed));
                            self.emit_index_dispatch(
                                receiver.clone(),
                                narrowed_op,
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
        receiver: PreOperand,
        key: PreOperand,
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
        let result_ty = self.place_ty_pre(&dest).unwrap_or(RuntimeTy::Unknown);
        self.emit_virtual_call_with_operands(
            iface,
            "index",
            vec![receiver, key],
            0,
            0,
            None,
            false,
            result_ty,
            None,
            dest,
        )
    }

    fn emit_map_method_call(
        &mut self,
        access: IndexAccess,
        value_ty: RuntimeTy,
        mut args: Vec<PreOperand>,
    ) {
        let (method, call_dest, copy_to, drop_overwritten) = match access {
            IndexAccess::Read(dest @ Place::Local(_)) => ("index", dest, None, None),
            IndexAccess::Read(dest) => (
                "index",
                Place::local(self.checked_temp(value_ty)),
                Some(dest),
                None,
            ),
            IndexAccess::Store(value) => {
                args.push(value);
                let result_ty = crate::ir::union_of(self.hir_facts(), [value_ty, RuntimeTy::Null]);
                let dest_local = self.checked_temp(result_ty);
                let may_drop = self.builder.local_decl(dest_local).meta.may_drop;
                (
                    "set",
                    Place::local(dest_local),
                    None,
                    may_drop.then_some(dest_local),
                )
            }
        };
        let map_fn = self.lang_class_method(baml_base::LangPackage::Baml, "Map", method);
        let map_fn_id = self.interner.intern_func(map_fn);
        let callee = PreOperand::Constant(Constant::Function(map_fn_id));
        let resume = self.builder.create_block();
        self.builder
            .call_with_type_args(callee, args, 2, false, call_dest.clone(), resume);
        self.builder.set_current_block(resume);
        if let Some(old_local) = drop_overwritten {
            self.builder
                .push_pre_stmt(PreStmt::DropLocal { local: old_local }, None);
        }
        if let Some(dest) = copy_to {
            let op = self.read_place_operand(call_dest);
            self.assign_operand(dest, op);
        }
    }

    fn emit_array_call(
        &mut self,
        method: &str,
        list: Local,
        args: Vec<PreOperand>,
        dest: Local,
    ) -> Lowered<()> {
        let list_ty = self
            .unfold_index_receiver(&self.local_decl_ty(list), &mut Vec::new())
            .strip_null();
        let RuntimeTy::List(element) = list_ty else {
            return Err(self.internal_error_here("a list operation whose receiver is not a list"));
        };
        let mut all = self.emit_frame_type_arg_ops(&[Tir2Ty::from(*element)]);
        all.push(PreOperand::borrow_mut(Place::local(list)));
        all.extend(args);
        let func_ref = self.lang_class_method(baml_base::LangPackage::Baml, "Array", method);
        let func_id = self.interner.intern_func(func_ref);
        let callee = PreOperand::Constant(Constant::Function(func_id));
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
        leading: Vec<PreOperand>,
        rest: &[AstArrayElement],
        in_view: bool,
        dest: Place,
    ) -> Lowered<()> {
        let list_ty = self.expr_ty(expr_id)?;
        let list_elem_ty = match &list_ty {
            RuntimeTy::List(e) => (**e).clone(),
            _ => RuntimeTy::Unknown,
        };
        let list = self.temp(list_ty);
        if in_view {
            let meta = &mut self.builder.local_decl_mut(list).meta;
            meta.kind = LocalKind::Exclusive;
            meta.is_mut_binding = true;
        }
        let mut view_sources: Vec<PreOperand> = leading
            .iter()
            .filter(|op| matches!(op.mode(), Some(AccessMode::Borrow | AccessMode::BorrowMut)))
            .cloned()
            .collect();
        self.builder.push_pre_stmt(
            PreStmt::Construct {
                dest: Place::local(list),
                kind: if in_view {
                    ConstructKind::Exclusive
                } else {
                    ConstructKind::Own
                },
                rvalue: Rvalue::Array(element_ty, leading),
                has_mut_struct_field: false,
            },
            Some(BorrowLocation::Expr(expr_id)),
        );
        for element in rest {
            match *element {
                AstArrayElement::Item {
                    expr: item, mode, ..
                } => {
                    let item_is_place = self.expr_resolves_to_place(item);
                    let item_mode = match mode {
                        baml_compiler2_ast::PassMode::Own => AccessMode::Own,
                        baml_compiler2_ast::PassMode::Mut => AccessMode::BorrowMut,
                        baml_compiler2_ast::PassMode::None => {
                            if in_view && item_is_place {
                                AccessMode::Borrow
                            } else {
                                AccessMode::Own
                            }
                        }
                    };
                    let value = self
                        .with_view_context(item_mode == AccessMode::Borrow, |this| {
                            this.lower_to_operand_with_mode(item, item_mode)
                        })?;
                    if in_view
                        && matches!(
                            value.mode(),
                            Some(AccessMode::Borrow | AccessMode::BorrowMut)
                        )
                    {
                        view_sources.push(value.clone());
                    }
                    let length = self.temp(RuntimeTy::Int);
                    self.emit_array_call("push", list, vec![value], length)?;
                }
                AstArrayElement::Spread(operand) => {
                    let elem_is_copy = self
                        .tir_expr_type(operand)
                        .ok()
                        .and_then(|t| {
                            let unfolded = unfold_alias_head_tir(self.db, t);
                            match unfolded {
                                Tir2Ty::List(elem) => Some(is_copy_tir_type(self.db, &elem)),
                                _ => None,
                            }
                        })
                        .unwrap_or_else(|| is_copy_tir_type(self.db, &Tir2Ty::from(&list_elem_ty)));
                    let spread_mode = if elem_is_copy {
                        AccessMode::Borrow
                    } else if in_view {
                        if self.expr_resolves_to_place(operand) {
                            AccessMode::Borrow
                        } else {
                            AccessMode::Exclusive
                        }
                    } else {
                        AccessMode::Own
                    };
                    let source_op = self.lower_to_operand_with_mode(operand, spread_mode)?;
                    if in_view
                        && matches!(
                            source_op.mode(),
                            Some(AccessMode::Borrow | AccessMode::BorrowMut)
                        )
                    {
                        view_sources.push(source_op.clone());
                    }
                    let operand_ty = self.expr_ty(operand)?;
                    let source = self.operand_to_local(source_op, operand_ty.clone());
                    let mark_spread_borrowed = in_view
                        && spread_mode == AccessMode::Borrow
                        && !runtime_ty_is_always_copy(&list_elem_ty);
                    if mark_spread_borrowed {
                        let src_elem_ty = match self
                            .unfold_index_receiver(&operand_ty, &mut Vec::new())
                            .strip_null()
                        {
                            RuntimeTy::List(e) => *e,
                            _ => list_elem_ty.clone(),
                        };
                        let src_len = self.array_len_local(source);
                        let idx = self.const_int_local(0);
                        let one = self.const_int_local(1);
                        let bb_cond = self.builder.create_block();
                        let bb_body = self.builder.create_block();
                        let bb_done = self.builder.create_block();
                        self.builder.goto(bb_cond);

                        self.builder.set_current_block(bb_cond);
                        let more = self.temp(RuntimeTy::Bool);
                        self.builder.assign(
                            Place::local(more),
                            Rvalue::BinaryOp {
                                op: BinOp::Lt,
                                kind: OperandKind::Int,
                                left: PreOperand::copy(Place::local(idx)),
                                right: PreOperand::copy(Place::local(src_len)),
                            },
                        );
                        self.builder
                            .branch(PreOperand::copy(Place::local(more)), bb_body, bb_done);

                        self.builder.set_current_block(bb_body);
                        let elem = self.checked_temp(src_elem_ty);
                        self.builder.local_decl_mut(elem).meta.kind = LocalKind::Borrow;
                        self.assign_operand(
                            Place::local(elem),
                            PreOperand::borrow(Place::Index {
                                base: Box::new(Place::Local(source)),
                                index: idx,
                                kind: IndexKind::Array,
                            }),
                        );
                        self.builder.push_pre_stmt(
                            PreStmt::BeginBorrow {
                                dest: elem,
                                sources: vec![PreOperand::borrow(Place::Local(source))],
                                is_mut: false,
                                is_lends_result: false,
                            },
                            Some(BorrowLocation::Expr(operand)),
                        );
                        let length = self.temp(RuntimeTy::Int);
                        self.emit_array_call(
                            "push",
                            list,
                            vec![PreOperand::borrow(Place::local(elem))],
                            length,
                        )?;
                        self.builder.assign(
                            Place::local(idx),
                            Rvalue::BinaryOp {
                                op: BinOp::Add,
                                kind: OperandKind::Int,
                                left: PreOperand::copy(Place::local(idx)),
                                right: PreOperand::copy(Place::local(one)),
                            },
                        );
                        self.builder.goto(bb_cond);
                        self.builder.set_current_block(bb_done);
                    } else {
                        let end = self.array_len_local(list);
                        let none = self.const_int_local(0);
                        let ignored = self.temp(RuntimeTy::Null);
                        let elem_is_copy = is_copy_tir_type(self.db, &Tir2Ty::from(&list_elem_ty));
                        let splice_src = if !in_view && !elem_is_copy {
                            PreOperand::own(Place::local(source))
                        } else {
                            self.read_place_operand(Place::local(source))
                        };
                        self.emit_array_call(
                            "splice",
                            list,
                            vec![
                                PreOperand::copy(Place::local(end)),
                                PreOperand::copy(Place::local(none)),
                                splice_src,
                            ],
                            ignored,
                        )?;
                    }
                }
            }
        }
        if in_view && !view_sources.is_empty() {
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: list,
                    sources: view_sources,
                    is_mut: false,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Expr(expr_id)),
            );
        }
        self.builder.assign(
            dest,
            Rvalue::Use(if in_view {
                PreOperand::borrow(Place::local(list))
            } else {
                PreOperand::own(Place::local(list))
            }),
        );
        Ok(())
    }

    /// Copies every entry of the map in `source` into `map`, a map literal
    /// under construction: one `set` per entry, in `source`'s iteration
    /// order.
    ///
    /// `source` is read exactly once, by one native call that takes the
    /// map's lock and returns all of its keys and all of its values together,
    /// as `(K[], V[])` (`baml.Map._entries`). The copy is therefore one state
    /// of `source`: every key is paired with the value it had in that state,
    /// whatever another task does to `source` before,
    /// between or after the `set`s. Two reads (`keys()`, then `values()`)
    /// would not give that: the VM can switch tasks when a native call
    /// returns, and a map changed between them would pair a key with
    /// another key's value. The loop indexes the snapshot only, never
    /// `source`, so a `set` that runs user code (a key's `hash`/`equals`)
    /// and yields changes nothing that is copied. `source` is never written.
    ///
    /// Both lists have the operand's own key and value types, which the
    /// checker already proved fit the literal's.
    fn emit_map_spread(
        &mut self,
        map: &Place,
        source: Local,
        mark_borrowed_entries: bool,
        clear_source: bool,
    ) -> Lowered<()> {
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
        args.push(PreOperand::borrow(Place::local(source)));
        let func_ref = self.lang_class_method(baml_base::LangPackage::Baml, "Map", "_entries");
        let func_id = self.interner.intern_func(func_ref);
        let callee = PreOperand::Constant(Constant::Function(func_id));
        let resume = self.builder.create_block();
        self.builder
            .call_with_type_args(callee, args, 2, false, Place::local(entries), resume);
        self.builder.set_current_block(resume);
        let [keys, values] = lists.map(|ty| self.checked_temp(ty));
        for (slot, list) in [keys, values].into_iter().enumerate() {
            self.builder.assign(
                Place::local(list),
                Rvalue::Use(PreOperand::borrow(Place::Field {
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
                left: PreOperand::copy(Place::local(index)),
                right: PreOperand::copy(Place::local(length)),
            },
        );
        self.builder
            .branch(PreOperand::copy(Place::local(more)), body, exit);

        self.builder.set_current_block(body);
        let key_ty = (*key).clone();
        let val_ty = (*value).clone();
        let [key_local, val_local] =
            [(keys, key_ty.clone()), (values, val_ty.clone())].map(|(list, ty)| {
                let mode = self.effective_access_mode(AccessMode::Borrow, &Tir2Ty::from(&ty));
                let element = self.checked_temp(ty);
                self.builder.assign(
                    Place::local(element),
                    Rvalue::Use(PreOperand::place_with_mode(
                        mode,
                        Place::Index {
                            base: Box::new(Place::Local(list)),
                            index,
                            kind: IndexKind::Array,
                        },
                    )),
                );
                element
            });
        let key_op = if mark_borrowed_entries {
            self.builder.local_decl_mut(key_local).meta.kind = LocalKind::Borrow;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: key_local,
                    sources: vec![PreOperand::borrow(Place::Local(source))],
                    is_mut: false,
                    is_lends_result: false,
                },
                None,
            );
            PreOperand::borrow(Place::local(key_local))
        } else {
            self.own_or_copy_place(Place::local(key_local))
        };
        let val_op = if mark_borrowed_entries {
            self.builder.local_decl_mut(val_local).meta.kind = LocalKind::Borrow;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: val_local,
                    sources: vec![PreOperand::borrow(Place::Local(source))],
                    is_mut: false,
                    is_lends_result: false,
                },
                None,
            );
            PreOperand::borrow(Place::local(val_local))
        } else {
            self.own_or_copy_place(Place::local(val_local))
        };
        let _ = (&key_ty, &val_ty);
        self.emit_map_call(
            PreOperand::borrow_mut(map.clone()),
            key_op,
            IndexAccess::Store(val_op),
        )?;
        self.builder.assign(
            Place::local(index),
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: crate::OperandKind::Int,
                left: PreOperand::copy(Place::local(index)),
                right: PreOperand::copy(Place::local(one)),
            },
        );
        self.builder.goto(header);

        self.builder.set_current_block(exit);
        if clear_source {
            let ignored = self.temp(RuntimeTy::Null);
            self.builder.assign(
                Place::local(ignored),
                Rvalue::Heap {
                    op: InlineHeapOp::InPlaceMut(baml_bcu::mir::InPlaceMutHeapOp::MapClear),
                    args: vec![PreOperand::borrow_mut(Place::local(source))],
                },
            );
        }
        Ok(())
    }

    fn try_resolve_to_local(&self, expr_id: AstExprId) -> Option<Local> {
        let expr = &self.body.exprs[expr_id];
        if let AstExpr::Path(segments) = expr {
            if segments.len() == 1 {
                if let Some(binding_id) = self.binding_id_for_path(expr_id, &segments[0])
                    && self.binding_slot_ref_ty(binding_id).is_some()
                {
                    return None;
                }
                if let Some(local) = self.local_for_path(expr_id, &segments[0])
                    && !self.builder.local_decl(local).is_captured
                {
                    return Some(local);
                }
            }
        }
        None
    }

    fn scrutinee_always_owned(&self, scrutinee: AstExprId, scrutinee_local: Local) -> bool {
        if self.builder.local_decl(scrutinee_local).meta.is_lends_temp {
            return false;
        }
        if self.expr_borrows_in_view(scrutinee) {
            return false;
        }
        matches!(
            self.body.exprs[scrutinee],
            AstExpr::Object { .. }
                | AstExpr::Array { .. }
                | AstExpr::Map { .. }
                | AstExpr::Tuple { .. }
                | AstExpr::Call { .. }
                | AstExpr::Scope { .. }
                | AstExpr::Await { .. }
                | AstExpr::Lambda(_)
        )
    }

    fn expr_borrows_in_view(&self, expr_id: AstExprId) -> bool {
        match &self.body.exprs[expr_id] {
            AstExpr::Upcast { base: inner, .. } => self.expr_borrows_in_view(*inner),
            AstExpr::Block { tail_expr, .. } => {
                tail_expr.is_some_and(|t| self.expr_borrows_in_view(t))
            }
            AstExpr::Literal(_)
            | AstExpr::Scope { .. }
            | AstExpr::Await { .. }
            | AstExpr::SiteToken(_) => false,
            AstExpr::Call { callee, .. } | AstExpr::OptionalCall { callee, .. } => {
                self.call_has_lends(*callee)
            }
            AstExpr::Object { members, .. } => members.iter().any(|m| match m {
                AstObjectMember::Field(f) => {
                    f.mode != baml_compiler2_ast::PassMode::Own
                        && self.expr_borrows_in_view(f.value)
                }
                AstObjectMember::Spread(s) => self.expr_borrows_in_view(*s),
            }),
            AstExpr::Array { elements } => elements.iter().any(|e| match e {
                AstArrayElement::Item { expr, mode } => {
                    *mode != baml_compiler2_ast::PassMode::Own && self.expr_borrows_in_view(*expr)
                }
                AstArrayElement::Spread(s) => self.expr_borrows_in_view(*s),
            }),
            AstExpr::Tuple { elements } => elements.iter().any(|e| self.expr_borrows_in_view(*e)),
            AstExpr::Map { members } => members.iter().any(|e| match e {
                AstMapMember::Entry(entry) => {
                    (entry.mode != baml_compiler2_ast::PassMode::Own
                        && self.expr_borrows_in_view(entry.value))
                        || self.expr_borrows_in_view(entry.key)
                }
                AstMapMember::Spread(s) => self.expr_borrows_in_view(*s),
            }),
            AstExpr::Lambda(_) => self.expr_borrows_in_dynamic_arg(expr_id),
            _ => !self
                .tir_expr_type(expr_id)
                .is_ok_and(|ty| is_copy_tir_type(self.db, ty)),
        }
    }

    fn scrutinee_local(&mut self, scrutinee: AstExprId) -> Lowered<Local> {
        self.scrutinee_local_with_mode(scrutinee, AccessMode::Borrow)
    }

    fn scrutinee_local_with_mode(
        &mut self,
        scrutinee: AstExprId,
        mode: AccessMode,
    ) -> Lowered<Local> {
        if mode != AccessMode::Own
            && let Some(local) = self.try_resolve_to_local(scrutinee)
        {
            return Ok(local);
        }
        let lend_place = if mode != AccessMode::Own {
            self.try_place_for_lend(scrutinee)?
        } else {
            None
        };
        let value = self.lower_to_operand_with_mode(scrutinee, mode)?;
        let ty = self.expr_ty(scrutinee)?;
        if mode == AccessMode::Own {
            let tmp = self.checked_temp(ty);
            self.builder.local_decl_mut(tmp).meta.kind = LocalKind::Own;
            self.assign_operand(Place::local(tmp), value);
            return Ok(tmp);
        }
        let local = self.operand_to_local(value, ty);
        if mode != AccessMode::Own
            && self.builder.local_decl(local).meta.is_synthetic_temp
            && self.expr_resolves_to_place(scrutinee)
        {
            self.builder.local_decl_mut(local).meta.kind = if mode == AccessMode::BorrowMut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            self.builder.local_decl_mut(local).meta.is_mut_binding = mode == AccessMode::BorrowMut;
        }
        if let Some(src_place) = lend_place
            && mode != AccessMode::Own
            && src_place != Place::Local(local)
        {
            self.builder.local_decl_mut(local).meta.kind = if mode == AccessMode::BorrowMut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            self.builder.local_decl_mut(local).meta.is_mut_binding = mode == AccessMode::BorrowMut;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: local,
                    sources: vec![PreOperand::place_with_mode(mode, src_place)],
                    is_mut: mode == AccessMode::BorrowMut,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Expr(scrutinee)),
            );
        }
        Ok(local)
    }

    fn copied_out(&mut self, place: Place, ty: RuntimeTy) -> Local {
        let local = self.checked_temp(ty);
        let op = self.read_place_operand(place);
        self.assign_operand(Place::local(local), op);
        local
    }

    fn call_primitive_formatter(&mut self, args: Vec<PreOperand>, dest: Place, target: BlockId) {
        let formatter =
            self.lang_function(baml_base::LangPackage::Baml, &[], "_to_string_primitive");
        let formatter =
            PreOperand::Constant(Constant::Function(self.interner.intern_func(formatter)));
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
            let op = self.own_or_copy_place(call_dest);
            self.assign_operand(projection, op);
        }
    }

    fn store_call_result_in_new_block(&mut self, call_dest: Place, projection: Option<Place>) {
        if let Some(projection) = projection {
            let after = self.builder.create_block();
            let op = self.own_or_copy_place(call_dest);
            self.assign_operand(projection, op);
            self.builder.goto(after);
            self.builder.set_current_block(after);
        }
    }

    fn operand_to_local(&mut self, op: PreOperand, ty: RuntimeTy) -> Local {
        match op {
            PreOperand::Place {
                place: Place::Local(l),
                ..
            } if matches!(ty, RuntimeTy::Unknown | RuntimeTy::Literal(..))
                || self
                    .hir_facts()
                    .equivalent(self.local_decl_ty(l).as_ty(), ty.as_ty()) =>
            {
                l
            }
            _ => {
                let temp = self.checked_temp(ty);
                if let PreOperand::Place { mode, place } = &op {
                    let src_kind = place
                        .base_local()
                        .map(|l| self.builder.local_decl(l).meta.kind);
                    let meta = &mut self.builder.local_decl_mut(temp).meta;
                    match mode {
                        AccessMode::Borrow => {
                            meta.kind = LocalKind::Borrow;
                            meta.may_drop = false;
                        }
                        AccessMode::BorrowMut => {
                            meta.kind = LocalKind::BorrowMut;
                            meta.is_mut_binding = true;
                            meta.may_drop = false;
                        }
                        AccessMode::Exclusive => {
                            meta.kind = LocalKind::Exclusive;
                        }
                        AccessMode::Copy => {
                            if let Some(
                                kind @ (LocalKind::Borrow
                                | LocalKind::BorrowMut
                                | LocalKind::Exclusive),
                            ) = src_kind
                            {
                                meta.kind = kind;
                                if matches!(kind, LocalKind::Borrow | LocalKind::BorrowMut) {
                                    meta.may_drop = false;
                                }
                            }
                        }
                        AccessMode::Own => {}
                    }
                }
                self.assign_operand(Place::local(temp), op);
                temp
            }
        }
    }

    /// Lower the call of an interface method on a value whose type names no
    /// single implementation as a virtual call through the interface the
    /// checker resolved the method on; `false`, with nothing emitted, for any
    /// other callee. `callee_expr` is `callee` with its `?.` already tested.
    fn try_lower_interface_dispatch(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        callee_expr: &AstExpr,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<bool> {
        use crate::inference_provider::MemberResolution;
        let Some(MemberResolution::Method {
            callee: method,
            receiver: Receiver::Bound,
        }) = self.tir_resolution(callee)
        else {
            return Ok(false);
        };
        let Some((view, method)) = Self::virtual_slot(method) else {
            return Ok(false);
        };
        let recv_ownership = self
            .interface_ref_of_type_name(&view.0)
            .and_then(|iface| self.interface_method_ref(iface, &method))
            .and_then(|m| {
                baml_compiler2_hir_ty::callable::callable_signature(self.db, m)
                    .params
                    .first()
                    .map(|p| p.ownership)
            })
            .unwrap_or(baml_type::ParamOwnership::Look);
        let recv_is_mut = recv_ownership == baml_type::ParamOwnership::Mut;
        let recv_is_own = matches!(
            recv_ownership,
            baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last
        );
        let recv_local = match callee_expr {
            AstExpr::MemberAccess { base, .. } => {
                let recv_mode = if recv_is_own {
                    AccessMode::Own
                } else if recv_is_mut {
                    AccessMode::BorrowMut
                } else {
                    AccessMode::Borrow
                };
                let receiver_op = self.lower_to_operand_with_mode(*base, recv_mode)?;
                let receiver_op = self.null_free_receiver(callee, *base, receiver_op)?;
                let receiver_ty = self.receiver_ty(callee, *base)?;
                self.operand_to_local(receiver_op, receiver_ty)
            }
            AstExpr::Path(segments) => self.lower_path_receiver_to_local_with_mut(
                callee,
                &segments[..segments.len() - 1],
                recv_is_mut,
            )?,
            _ => {
                return Err(self.internal_error(
                    "a virtual method call through an expression that names no member",
                    callee,
                ));
            }
        };
        if method.as_str() == "call_dynamic" && self.is_dynamic_callable_interface(&view.0) {
            let is_once_iface = {
                let lang = baml_compiler2_hir::package::lang_roots(self.db);
                baml_type::normalize::function_interface_kind_decl(lang, &view.0)
                    == Some(baml_type::normalize::FunctionInterfaceKind::Exact(
                        baml_type::ClosureKind::Once,
                    ))
            };

            let plan = self.tir_call_plan(expr_id).cloned();
            let args_map_expr = match &plan {
                Some(p) => match p.bindings.first() {
                    Some(crate::inference_provider::ParamBinding::Provided { arg, .. }) => {
                        Some(*arg)
                    }
                    _ => None,
                },
                None => args.first().copied(),
            };
            let allow_coercion_expr = match &plan {
                Some(p) => match p.bindings.get(1) {
                    Some(crate::inference_provider::ParamBinding::Provided { arg, .. }) => {
                        Some(*arg)
                    }
                    _ => None,
                },
                None => args.get(1).copied(),
            };
            let mut lowered_args: FxHashMap<AstExprId, PreOperand> = FxHashMap::default();
            for &arg in args {
                if Some(arg) == args_map_expr {
                    let op = self.lower_to_operand_with_mode(arg, AccessMode::Own)?;
                    lowered_args.insert(arg, op);
                } else if Some(arg) == allow_coercion_expr {
                    let op = self.lower_to_operand(arg)?;
                    lowered_args.insert(arg, op);
                }
            }
            let args_map = args_map_expr
                .and_then(|e| lowered_args.remove(&e))
                .ok_or_else(|| {
                    self.internal_error("call_dynamic requires an args map argument", expr_id)
                })?;
            let allow_coercion = allow_coercion_expr
                .and_then(|e| lowered_args.remove(&e))
                .unwrap_or(PreOperand::Constant(Constant::Bool(false)));
            let ret_ty = view
                .2
                .iter()
                .find_map(|(name, ty)| (name.as_str() == "Returns").then_some(ty))
                .filter(|ty| !matches!(ty, Tir2Ty::Unknown))
                .map(|ty| {
                    let generic_params = self.enclosing_generic_params();
                    self.load_type_value(ty, &generic_params)
                });
            let (call_dest, projection) =
                self.call_result_place(dest.clone(), |this| this.expr_ty(expr_id))?;
            let target = self.builder.create_block();
            let recv_op = if is_once_iface {
                PreOperand::own(Place::Local(recv_local))
            } else {
                PreOperand::borrow(Place::Local(recv_local))
            };
            self.builder.call_dynamic(
                recv_op,
                DynamicCallKind::Named {
                    args_map,
                    allow_coercion,
                    ret_ty,
                },
                call_dest.clone(),
                target,
            );
            self.builder.set_current_block(target);
            self.store_call_result_in_new_block(call_dest, projection);
            return Ok(true);
        }
        self.emit_virtual_call(recv_local, &view, &method, expr_id, args, dest)?;
        Ok(true)
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_direct_call(
        &mut self,
        func: FunctionRef<'db>,
        args: Vec<PreOperand>,
        ntypeargs: usize,
        layout: Option<baml_type::CallLayout>,
        has_trace: bool,
        result_ty: RuntimeTy,
        expr_id: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        let resume = self.builder.create_block();
        let func_id = self.interner.intern_func(func);
        if self.func_ref_lends_ret_mut(func) == Some(true) {
            let sr_local = self.checked_temp(RuntimeTy::Unknown);
            self.builder.local_decl_mut(sr_local).meta.kind = LocalKind::Exclusive;
            self.builder.local_decl_mut(sr_local).meta.is_lends_temp = true;
            if let Some(eid) = expr_id
                && let Ok(tir) = self.tir_expr_type(eid).cloned()
            {
                self.meta.set_local_tir_ty(sr_local, Some(tir));
            }
            self.meta
                .slot_ref_locals
                .insert(sr_local, result_ty.clone());
            self.emit_call(
                PreOperand::Constant(Constant::Function(func_id)),
                args,
                ntypeargs,
                layout,
                has_trace,
                Place::local(sr_local),
                resume,
            )?;
            self.builder.set_current_block(resume);
            self.finish_lends_mut_call_result(expr_id, sr_local, &result_ty, dest);
            return Ok(());
        }
        let (call_dest, projection) = self.call_result_place(dest, |_| Ok(result_ty))?;
        self.emit_call(
            PreOperand::Constant(Constant::Function(func_id)),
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
        callee: PreOperand,
        args: Vec<PreOperand>,
        ntypeargs: usize,
        layout: Option<baml_type::CallLayout>,
        has_trace: bool,
        call_dest: Place,
        target: BlockId,
    ) -> Lowered<()> {
        let function = match &callee {
            PreOperand::Constant(Constant::Function(func_id)) => {
                self.interner.resolve_function_ref(*func_id)
            }
            _ => None,
        };
        if let Some(func) = function {
            let mut operands = args;
            if layout.is_some() {
                let values = operands.split_off(ntypeargs);
                operands.extend(crate::dispatch::arguments_for_callee_pre(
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
        let layout = if let Some(layout) = layout.filter(|_| ntypeargs == 0) {
            layout
        } else if self.lenient_for_borrowck {
            baml_type::CallLayout::positional(args.len())
        } else {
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
        operand: PreOperand,
    ) -> Lowered<PreOperand> {
        if !matches!(
            &self.body.exprs[access],
            AstExpr::OptionalMemberAccess { .. }
        ) {
            return Ok(operand);
        }
        let present_ty = self.receiver_ty(access, base)?;
        Ok(match operand {
            PreOperand::Place { mode, place } => {
                PreOperand::place_with_mode(mode, self.value_at(place, present_ty))
            }
            constant @ PreOperand::Constant(_) => constant,
        })
    }

    /// Emit an interface call through [`Terminator::VirtualCall`]; the dispatch
    /// rewrite (`crate::dispatch`) names the function wherever the receiver's
    /// type decides it. The receiver is the first value argument.
    fn emit_virtual_call(
        &mut self,
        recv_local: Local,
        view: &InterfaceTypeView,
        method: &Name,
        expr_id: AstExprId,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<()> {
        self.emit_virtual_call_with_recv_mode(recv_local, None, view, method, expr_id, args, dest)
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_virtual_call_with_recv_mode(
        &mut self,
        recv_local: Local,
        recv_mode_override: Option<AccessMode>,
        (iface_tn, iface_type_args, iface_assoc): &InterfaceTypeView,
        method: &Name,
        expr_id: AstExprId,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<()> {
        let iface_method = self
            .interface_ref_of_type_name(iface_tn)
            .and_then(|iface| self.interface_method_ref(iface, method));
        let recv_mode = recv_mode_override.unwrap_or_else(|| {
            iface_method
                .and_then(|m| {
                    baml_compiler2_hir_ty::callable::callable_signature(self.db, m)
                        .params
                        .first()
                        .map(|p| p.ownership)
                })
                .map_or(AccessMode::Borrow, |own| match own {
                    baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last => {
                        AccessMode::Own
                    }
                    baml_type::ParamOwnership::Mut => AccessMode::BorrowMut,
                    baml_type::ParamOwnership::Look => AccessMode::Borrow,
                })
        });
        let recv_tir = Tir2Ty::from(&self.local_decl_ty(recv_local));
        let eff_recv_mode = self.effective_access_mode(recv_mode, &recv_tir);
        let mut value_ops = vec![PreOperand::place_with_mode(
            eff_recv_mode,
            Place::Local(recv_local),
        )];
        value_ops.extend(self.lower_call_arg_operands_with_callee(
            expr_id,
            None,
            args,
            iface_method,
            true,
        )?);
        if let Some(m) = iface_method {
            let sig_info = call_sig_from_func_ref(self.db, m);
            self.meta
                .virtual_call_sigs
                .insert((method.to_string(), 0), sig_info);
        }
        self.emit_virtual_call_with_value_operands(
            0,
            value_ops,
            iface_tn,
            iface_type_args,
            iface_assoc,
            method,
            expr_id,
            dest,
        )?;
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    fn emit_virtual_call_with_value_operands(
        &mut self,
        self_arg: usize,
        value_ops: Vec<PreOperand>,
        iface_tn: &DeclName,
        iface_type_args: &[Tir2Ty],
        iface_assoc: &[(Name, Tir2Ty)],
        method: &Name,
        expr_id: AstExprId,
        dest: &Place,
    ) -> Lowered<()> {
        if iface_type_args.is_empty()
            && iface_assoc.is_empty()
            && value_ops.len() == 1
            && method.as_str() == "to_string"
            && iface_tn.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(self.db),
                baml_base::LangPackage::Baml,
                "ToString",
            )
            && let Some(PreOperand::Place {
                place: Place::Local(receiver),
                ..
            }) = value_ops.get(self_arg)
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
            return Ok(());
        }
        // The method's OWN generic count, read off its interface.
        let shape = self
            .interface_ref_of_type_name(iface_tn)
            .and_then(|interface| self.interface_method_shape(interface, method))
            .ok_or_else(|| {
                self.internal_error(
                    &format!(
                        "virtual call of `{method}` through `{}`, which declares no such method",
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
            Some(expr_id),
            dest.clone(),
        )
    }

    fn emit_operator_call(
        &mut self,
        iface: TyTemplateInterface,
        method: &str,
        args: Vec<PreOperand>,
        result_ty: RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        self.emit_virtual_call_with_operands(
            iface, method, args, 0, 0, None, false, result_ty, None, dest,
        )
    }

    fn emit_operator_call_into(
        &mut self,
        iface: TyTemplateInterface,
        method: &str,
        args: Vec<PreOperand>,
        result_ty: &RuntimeTy,
        dest: Place,
    ) -> Lowered<()> {
        let call_dest = self.call_destination(&dest, result_ty);
        self.emit_operator_call(iface, method, args, result_ty.clone(), call_dest.clone())?;
        if call_dest != dest && !self.builder.is_current_terminated() {
            let op = self.own_or_copy_place(call_dest);
            self.assign_value(dest, op, result_ty);
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, clippy::needless_pass_by_value)]
    fn emit_virtual_call_with_operands(
        &mut self,
        iface: TyTemplateInterface,
        method: &str,
        args: Vec<PreOperand>,
        ntypeargs: usize,
        self_arg: usize,
        argument_layout: Option<baml_type::CallLayout>,
        has_trace: bool,
        result_ty: RuntimeTy,
        expr_id: Option<AstExprId>,
        dest: Place,
    ) -> Lowered<()> {
        let bcu_iface = self.intern_iface_template(&iface);
        if method == baml_words::CLONE_METHOD
            && layout::clone_interface_head(self.db).as_ref() == Some(&iface.name)
            && ntypeargs == 0
            && self_arg == 0
            && args.len() == 1
            && !has_trace
            && let Some(eid) = expr_id
            && let Ok(tir_ty) = self.tir_expr_type(eid)
        {
            let unfolded = unfold_alias_head_tir(self.db, tir_ty);
            let generic_params = self.enclosing_generic_params();
            if matches!(&unfolded, Tir2Ty::Tuple(_))
                && !baml_type::contains_ty_where(
                    &unfolded,
                    &|t| matches!(t, Tir2Ty::TypeVar(p) if !generic_params.contains(p)),
                )
            {
                let receiver = args.into_iter().next().expect("checked len == 1");
                let recv_local = self.checked_temp(result_ty.clone());
                self.builder
                    .assign(Place::local(recv_local), Rvalue::Use(receiver));
                let cloned = self.emit_inline_clone_value(
                    &bcu_iface,
                    &generic_params,
                    recv_local,
                    &unfolded,
                );
                let (call_dest, projection) = self.call_result_place(dest, |_| Ok(result_ty))?;
                self.builder.assign(call_dest.clone(), Rvalue::Use(cloned));
                self.store_call_result(call_dest, projection);
                return Ok(());
            }
        }
        let iface_method_ref =
            crate::signature::interface_method(self.interner, &bcu_iface, method);
        let layout = match argument_layout {
            Some(layout) => layout,
            None => iface_method_ref
                .map(|function| crate::function_layout(self.db, function))
                .ok_or_else(|| {
                    self.internal_error_here(&format!(
                        "a call of `{method}` on an interface that does not declare it"
                    ))
                })?,
        };
        let resume = self.builder.create_block();
        if let Some(method_ref) = iface_method_ref
            && self.func_ref_lends_ret_mut(method_ref) == Some(true)
        {
            let sr_local = self.checked_temp(RuntimeTy::Unknown);
            self.builder.virtual_call(
                bcu_iface,
                method.to_string(),
                args,
                ntypeargs,
                self_arg,
                (layout, has_trace),
                Place::local(sr_local),
                resume,
            );
            self.builder.set_current_block(resume);
            self.finish_lends_mut_call_result(expr_id, sr_local, &result_ty, dest);
            return Ok(());
        }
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

    /// Inline-clones a value inside MIR lowering for statically-known tuple
    /// `baml.Clone.clone` calls (including nested tuples and Copy elements).
    fn emit_inline_clone_value(
        &mut self,
        clone_iface_tmpl: &baml_bcu::mir::TyTemplateInterface,
        generic_params: &[ParamTy],
        raw_local: Local,
        tir_ty: &Tir2Ty,
    ) -> PreOperand {
        let decl_ty = self.convert_tir_ty_for_runtime(tir_ty);
        if is_copy_tir_type(self.db, tir_ty) {
            if runtime_ty_is_always_copy(&decl_ty) {
                return PreOperand::copy(Place::Local(raw_local));
            }
            let cleared_local = self.checked_temp(decl_ty);
            self.builder.assign(
                Place::local(cleared_local),
                Rvalue::Heap {
                    op: InlineHeapOp::Pure(PureHeapOp::ClearBorrowed),
                    args: vec![PreOperand::copy(Place::Local(raw_local))],
                },
            );
            return PreOperand::copy(Place::Local(cleared_local));
        }
        let unfolded = unfold_alias_head_tir(self.db, tir_ty);
        if let Tir2Ty::Tuple(elem_tys) = &unfolded {
            let mut cloned_elems = Vec::with_capacity(elem_tys.len());
            let mut element_templates = Vec::with_capacity(elem_tys.len());
            for (elem_idx, elem_tir_ty) in elem_tys.iter().enumerate() {
                let elem_decl_ty = self.convert_tir_ty_for_runtime(elem_tir_ty);
                let elem_raw = self.checked_temp(elem_decl_ty);
                let field_place = Place::Field {
                    base: Box::new(Place::Local(raw_local)),
                    field: elem_idx,
                };
                let field_op = self.read_place_operand(field_place);
                self.builder
                    .assign(Place::local(elem_raw), Rvalue::Use(field_op));
                let cloned_elem = self.emit_inline_clone_value(
                    clone_iface_tmpl,
                    generic_params,
                    elem_raw,
                    elem_tir_ty,
                );
                cloned_elems.push(cloned_elem);
                let tmpl = self.ty_to_template(elem_tir_ty, generic_params);
                element_templates.push(self.intern_template(&tmpl));
            }
            let cloned_tuple = self.checked_temp(decl_ty);
            self.builder.assign(
                Place::local(cloned_tuple),
                Rvalue::Aggregate {
                    kind: AggregateKind::Tuple { element_templates },
                    fields: cloned_elems,
                },
            );
            return PreOperand::own(Place::Local(cloned_tuple));
        }
        let cloned_local = self.checked_temp(decl_ty);
        let next_bb = self.builder.create_block();
        self.builder.virtual_call(
            clone_iface_tmpl.clone(),
            baml_words::CLONE_METHOD.to_string(),
            vec![PreOperand::borrow(Place::Local(raw_local))],
            0,
            0,
            (baml_type::CallLayout::positional(1), false),
            Place::local(cloned_local),
            next_bb,
        );
        self.builder.set_current_block(next_bb);
        PreOperand::own(Place::Local(cloned_local))
    }

    /// `dest = receiver.m` for the interface method `callee` names, as an
    /// [`Rvalue::MakeVirtualBoundMethod`] — the value analogue of
    /// [`Self::emit_virtual_call`]. The runtime-converted interface template
    /// mirrors the call form; the VM resolves the receiver's impl at bind time and
    /// produces a `BoundMethod` carrying the impl's realized frame.
    ///
    /// The method's own generics the reference infers (`let f: (int) -> int
    /// = x.pick`) append to that frame exactly as the written `x.pick<int>`
    /// does.
    fn assign_virtual_bound_method(
        &mut self,
        expr_id: AstExprId,
        dest: Place,
        callee: &MethodCallee<'db>,
        receiver: PreOperand,
    ) -> Lowered<()> {
        let (Some(((iface_tn, iface_args, iface_assoc), method)), Some(func)) =
            (Self::virtual_slot(callee), callee.callable(self.db))
        else {
            return Err(self.internal_error(
                "a virtual interface slot that names no interface method",
                expr_id,
            ));
        };
        let generic_params = self.enclosing_generic_params();
        let iface_template = tir2_interface_to_template(
            &iface_tn,
            &iface_args,
            &iface_assoc,
            &self.runtime(),
            &generic_params,
        );
        let bound = Rvalue::MakeVirtualBoundMethod {
            iface: self.intern_iface_template(&iface_template),
            method: method.to_string(),
            receiver,
            // A written specialization (`x.map<int>`) reaches MIR as a
            // generic-apply over the produced value, and an inferred one is
            // appended below the same way, so the bind itself carries none.
            type_args: Vec::new(),
        };
        self.assign_specialized_bound_value(expr_id, dest, func, bound)
    }

    fn path_receiver_root(
        &mut self,
        expr_id: AstExprId,
        name: &Name,
        need_mut: bool,
    ) -> Lowered<Option<Place>> {
        if let Some((loaded, _)) =
            self.try_load_slot_ref_binding(expr_id, name, true, need_mut, None)
        {
            return Ok(Some(Place::Local(loaded)));
        }
        Ok(match self.place_for_path(expr_id, name) {
            Some(place) => Some(self.root_at_read_type(expr_id, place)),
            None => match self.load_value_base(expr_id)? {
                Some(value) => Some(Place::local(value)),
                None => self.default_receiver(expr_id, name)?,
            },
        })
    }

    fn try_path_segments_place(&self, expr_id: AstExprId, segments: &[Name]) -> Option<Place> {
        let first = segments.first()?;
        let bid = self.binding_id_for_path(expr_id, first)?;
        let mut cur_place = self.binding_place(bid)?;
        if segments.len() == 1 {
            return Some(cur_place);
        }
        let mut cur_ty = self.binding_tir_types.get(&bid)?.clone();
        for seg in segments.iter().skip(1) {
            let unfolded = unfold_alias_head_tir(self.db, &cur_ty);
            match unfolded {
                Tir2Ty::Class(decl, args) => {
                    let cls = layout::class_ref_of(self.db, &decl)?;
                    let slot = layout::class_field_index(self.db, cls, seg)?;
                    let slot_usize = usize::try_from(slot).ok()?;
                    cur_place = Place::Field {
                        base: Box::new(cur_place),
                        field: slot_usize,
                    };
                    let fields = layout::class_fields(self.db, cls);
                    let (_, raw_fty) = fields.get(slot_usize)?;
                    let params = layout::class_generic_params(self.db, cls);
                    let bindings = baml_type_runtime::bind_type_vars(&params, &args);
                    cur_ty = if bindings.is_empty() {
                        raw_fty.clone()
                    } else {
                        baml_type_runtime::substitute_ty(raw_fty, &bindings)
                    };
                }
                Tir2Ty::Tuple(elems) => {
                    let idx = seg.as_str().parse::<usize>().ok()?;
                    cur_place = Place::Field {
                        base: Box::new(cur_place),
                        field: idx,
                    };
                    cur_ty = elems.get(idx)?.clone();
                }
                _ => return None,
            }
        }
        Some(cur_place)
    }

    fn path_receiver_operand(
        &mut self,
        expr_id: AstExprId,
        receiver_segments: &[Name],
    ) -> Lowered<PreOperand> {
        if receiver_segments.len() == 1 {
            return Ok(self
                .path_receiver_root(expr_id, &receiver_segments[0], self.state.slot_ref_load_mut)?
                .map_or_else(
                    || PreOperand::Constant(Constant::Null),
                    |p| self.read_place_operand(p),
                ));
        }
        if let Some(bid) = self.binding_id_for_path(expr_id, &receiver_segments[0])
            && self.binding_slot_ref_ty(bid).is_none()
            && let Some(mut cur_place) = self.binding_place(bid)
            && let Some(mut cur_ty) = self.binding_tir_types.get(&bid).cloned()
        {
            let mut ok = true;
            for seg in receiver_segments.iter().skip(1) {
                let unfolded = unfold_alias_head_tir(self.db, &cur_ty);
                match unfolded {
                    Tir2Ty::Class(decl, args) => {
                        if let Some(cls) = layout::class_ref_of(self.db, &decl)
                            && let Some(slot) = layout::class_field_index(self.db, cls, seg)
                            && let Ok(slot_usize) = usize::try_from(slot)
                            && let Some((_, raw_fty)) =
                                layout::class_fields(self.db, cls).get(slot_usize)
                        {
                            let params = layout::class_generic_params(self.db, cls);
                            if baml_type::contains_ty_where(
                                raw_fty,
                                &|ty| matches!(ty, baml_type::Ty::TypeVar(p) if params.contains(p)),
                            ) {
                                ok = false;
                                break;
                            }
                            cur_place = Place::Field {
                                base: Box::new(cur_place),
                                field: slot_usize,
                            };
                            let bindings = baml_type_runtime::bind_type_vars(&params, &args);
                            cur_ty = if bindings.is_empty() {
                                raw_fty.clone()
                            } else {
                                baml_type_runtime::substitute_ty(raw_fty, &bindings)
                            };
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    Tir2Ty::Tuple(elems) => {
                        if let Ok(idx) = seg.as_str().parse::<usize>()
                            && let Some(ety) = elems.get(idx)
                        {
                            cur_place = Place::Field {
                                base: Box::new(cur_place),
                                field: idx,
                            };
                            cur_ty = ety.clone();
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                return Ok(self.read_place_operand(cur_place));
            }
        }
        let recv_ty = self.path_receiver_ty(expr_id, receiver_segments)?;
        let recv_local = self.checked_temp(recv_ty);
        self.lower_multi_segment_path_as_field_chain(
            expr_id,
            receiver_segments,
            Place::local(recv_local),
        )?;
        Ok(self.read_place_operand(Place::Local(recv_local)))
    }

    fn lower_path_receiver_to_local_with_mut(
        &mut self,
        callee: AstExprId,
        receiver_segments: &[Name],
        is_mut: bool,
    ) -> Lowered<Local> {
        let recv_ty_idx = receiver_segments.len() - 1;
        let recv_ty = self
            .tir_path_segment_type(callee, recv_ty_idx)
            .cloned()
            .map(|t| self.convert_tir_ty_for_runtime(&t))
            .ok_or_else(|| {
                self.internal_error("the checker recorded no type for a method receiver", callee)
            })?;
        if let [root] = receiver_segments {
            let root = self
                .path_receiver_root(callee, root, is_mut)?
                .ok_or_else(|| {
                    self.internal_error("the receiver of an interface method has no value", callee)
                })?;
            let root_op = if is_mut {
                PreOperand::borrow_mut(root)
            } else {
                self.read_place_operand(root)
            };
            return Ok(self.operand_to_local(root_op, recv_ty));
        }
        let local = self.checked_temp(recv_ty);
        self.with_slot_ref_mut(is_mut, |this| {
            this.lower_multi_segment_path_as_field_chain(
                callee,
                receiver_segments,
                Place::local(local),
            )
        })?;
        Ok(local)
    }

    /// The frame shape of an interface's method, wherever the interface is
    /// declared: whether it takes a `self` receiver, and how its generic
    /// frame `[Self] ++ interface generics ++ own generics` divides
    /// (associated types are not slots). `None` when the interface declares
    /// no such method.
    fn interface_method_ref(
        &self,
        interface: InterfaceRef<'db>,
        method: &Name,
    ) -> Option<FunctionRef<'db>> {
        match interface {
            DeclRef::Source(iface_loc) => {
                use baml_compiler2_hir::item_data::{function_data, interface_data};
                let data = interface_data(self.db, iface_loc);
                let fn_loc = data
                    .methods
                    .iter()
                    .copied()
                    .find(|&fn_loc| function_data(self.db, fn_loc).name == *method)?;
                Some(DeclRef::Source(fn_loc))
            }
            DeclRef::External(interface) => {
                let method = extern_interface_method(self.db, interface.head(self.db), method)?;
                Some(DeclRef::External(method))
            }
        }
    }

    fn interface_method_shape(
        &self,
        interface: InterfaceRef<'db>,
        method: &Name,
    ) -> Option<InterfaceMethodShape> {
        let func = self.interface_method_ref(interface, method)?;
        let interface_generics = match interface {
            DeclRef::Source(iface_loc) => {
                baml_compiler2_hir::item_data::interface_data(self.db, iface_loc)
                    .generic_params
                    .len()
            }
            DeclRef::External(iface) => {
                baml_compiler2_hir_ty::extern_loc::extern_interface_row(self.db, iface)
                    .generic_params
                    .len()
            }
        };
        let own_generics = match func {
            DeclRef::Source(fn_loc) => {
                baml_compiler2_hir::item_data::function_data(self.db, fn_loc)
                    .generic_params
                    .len()
            }
            DeclRef::External(ext) => {
                baml_compiler2_hir_ty::extern_loc::extern_function_row(self.db, ext)
                    .generic_params
                    .len()
            }
        };
        let own_start = 1 + interface_generics;
        Some(InterfaceMethodShape {
            dispatch_param: match callable_self_dispatch(self.db, func) {
                SelfDispatch::OnParam(index) => Some(index),
                SelfDispatch::NoSelfParam | SelfDispatch::Breaks(_) => None,
            },
            interface_generics,
            own_start,
            frame_len: own_start + own_generics,
        })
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
        let recv_op = self.read_place_operand(Place::Local(recv_local));
        self.builder.assign(
            dest.clone(),
            Rvalue::VirtualFieldAccess {
                iface: bcu_iface,
                receiver: recv_op,
                field_index,
                field: field.clone(),
            },
        );
    }

    /// The [`VirtualFieldTarget`] an assignment target denotes when it is an
    /// interface-field access, for any spelling: `a.b` reaches MIR as a
    /// multi-segment `Path` when its root is a local, and as a `MemberAccess` when the
    /// base is a general expression; `a?.b`, inside an optional chain, is an
    /// `OptionalMemberAccess`. `None` for an ordinary place.
    ///
    /// Every fallible step runs *before* any operand is lowered, so a `None` leaves no
    /// emitted code behind. That ordering is load-bearing: the caller falls through to
    /// `lower_lvalue` + `lower_expr`, which re-lower the target and the value from the
    /// AST, so a receiver materialized here would be a side-effecting expression
    /// evaluated twice plus a block of dead statements.
    fn virtual_field_assign_target(
        &mut self,
        target: AstExprId,
    ) -> Lowered<Option<VirtualFieldTarget>> {
        match &self.body.exprs[target] {
            expr @ (AstExpr::MemberAccess { base, member }
            | AstExpr::OptionalMemberAccess { base, member }) => {
                let optional = matches!(expr, AstExpr::OptionalMemberAccess { .. });
                let (base, field) = (*base, member.clone());
                let Some((view, _index)) = self.tir_virtual_field_view(target) else {
                    return Ok(None);
                };
                let Some((iface, field_index)) = self.virtual_field_wire_target(&view, &field)
                else {
                    return Ok(None);
                };
                let (receiver_place, receiver) = if optional {
                    let (present, present_ty) =
                        self.lvalue_present_base(target, base, OPTIONAL_MEMBER_OUTSIDE_CHAIN)?;
                    let recv =
                        self.operand_to_local(self.read_place_operand(present.clone()), present_ty);
                    (present, recv)
                } else {
                    let recv_ty = self.expr_ty(base)?;
                    let recv_op = self.lower_to_operand_with_mode(base, AccessMode::BorrowMut)?;
                    match recv_op.place().cloned() {
                        Some(p @ Place::Local(l)) => (p, l),
                        Some(p) => {
                            let recv =
                                self.operand_to_local(self.read_place_operand(p.clone()), recv_ty);
                            (p, recv)
                        }
                        None => {
                            let recv = self.operand_to_local(recv_op, recv_ty);
                            (Place::Local(recv), recv)
                        }
                    }
                };
                Ok(Some(VirtualFieldTarget {
                    receiver_place,
                    receiver,
                    slot_ref_mut_borrow: None,
                    field,
                    iface,
                    field_index,
                }))
            }
            AstExpr::Path(segments) if segments.len() >= 2 => {
                let segments = segments.clone();
                let field = segments.last().expect("checked non-empty").clone();
                let Some((view, _index)) = self.tir_virtual_field_view(target) else {
                    return Ok(None);
                };
                let Some((iface, field_index)) = self.virtual_field_wire_target(&view, &field)
                else {
                    return Ok(None);
                };
                let recv_segs = &segments[..segments.len() - 1];
                let recv_ty = self
                    .tir_path_segment_type(target, recv_segs.len() - 1)
                    .cloned()
                    .map(|t| self.convert_tir_ty_for_runtime(&t))
                    .ok_or_else(|| {
                        self.internal_error(
                            "the checker recorded no type for a virtual field receiver",
                            target,
                        )
                    })?;
                if recv_segs.len() == 1 {
                    let root_name = &recv_segs[0];
                    if let Some(bid) = self.binding_id_for_path(target, root_name)
                        && self.binding_slot_ref_ty(bid).is_some()
                        && let Some(raw_place) = self.binding_place(bid)
                        && let Some((loaded, _)) =
                            self.try_load_slot_ref_binding(target, root_name, true, false, None)
                    {
                        return Ok(Some(VirtualFieldTarget {
                            receiver_place: Place::Local(loaded),
                            receiver: loaded,
                            slot_ref_mut_borrow: Some((loaded, raw_place, target)),
                            field,
                            iface,
                            field_index,
                        }));
                    }
                    let receiver_place = match self.place_for_path(target, root_name) {
                        Some(p) => self.root_at_read_type(target, p),
                        None => match self.load_value_base(target)? {
                            Some(g) => Place::Local(g),
                            None => self.default_receiver(target, root_name)?.ok_or_else(|| {
                                self.internal_error(
                                    "the receiver of an interface field has no value",
                                    target,
                                )
                            })?,
                        },
                    };
                    let receiver = match &receiver_place {
                        Place::Local(l) => *l,
                        other => {
                            self.operand_to_local(self.read_place_operand(other.clone()), recv_ty)
                        }
                    };
                    return Ok(Some(VirtualFieldTarget {
                        receiver_place,
                        receiver,
                        slot_ref_mut_borrow: None,
                        field,
                        iface,
                        field_index,
                    }));
                }
                let raw_place_opt = self.try_path_segments_place(target, recv_segs);
                let is_slot_ref_root = self
                    .binding_id_for_path(target, &recv_segs[0])
                    .is_some_and(|bid| self.binding_slot_ref_ty(bid).is_some());
                if is_slot_ref_root {
                    let prev_skip = self.state.skip_slot_ref_begin_borrow;
                    self.state.skip_slot_ref_begin_borrow = raw_place_opt.is_some();
                    let recv =
                        self.lower_path_receiver_to_local_with_mut(target, recv_segs, false)?;
                    self.state.skip_slot_ref_begin_borrow = prev_skip;
                    return Ok(Some(VirtualFieldTarget {
                        receiver_place: Place::Local(recv),
                        receiver: recv,
                        slot_ref_mut_borrow: raw_place_opt.map(|rp| (recv, rp, target)),
                        field,
                        iface,
                        field_index,
                    }));
                }
                if let Some(rp) = raw_place_opt {
                    let receiver = match &rp {
                        Place::Local(l) => *l,
                        other => {
                            self.operand_to_local(self.read_place_operand(other.clone()), recv_ty)
                        }
                    };
                    return Ok(Some(VirtualFieldTarget {
                        receiver_place: rp,
                        receiver,
                        slot_ref_mut_borrow: None,
                        field,
                        iface,
                        field_index,
                    }));
                }
                let receiver =
                    self.lower_path_receiver_to_local_with_mut(target, recv_segs, true)?;
                Ok(Some(VirtualFieldTarget {
                    receiver_place: Place::Local(receiver),
                    receiver,
                    slot_ref_mut_borrow: None,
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
        let target_ty = self.expr_ty(target)?;
        // Take the value as an operand rather than parking it in a temp: a temp
        // defined here is a single-use local the emitter may classify as inlinable
        // and drop the store for, while this statement still emits a plain load of
        // it — reading an uninitialized slot.
        let value_op = self.lower_to_operand_with_mode(value, AccessMode::Own)?;
        let target_tir = Tir2Ty::from(&target_ty);
        if !self.builder.is_current_terminated()
            && !self.state.suppress_owned_drops
            && tir_type_may_drop(self.db, &target_tir)
        {
            let old_val = self.checked_temp(target_ty);
            self.emit_virtual_field_access(
                field_target.receiver,
                field_target.iface.clone(),
                field_target.field_index,
                &field_target.field,
                &Place::local(old_val),
            );
            self.emit_interface_field_store(&field_target, value_op);
            self.builder
                .push_pre_stmt(PreStmt::DropLocal { local: old_val }, None);
        } else {
            self.emit_interface_field_store(&field_target, value_op);
        }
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
        let cur_op = self.own_or_copy_place(Place::Local(current));
        self.emit_interface_field_store(&field_target, cur_op);
        Ok(true)
    }

    fn emit_interface_field_store(&mut self, target: &VirtualFieldTarget, value: PreOperand) {
        if let Some((loaded_l, ref raw_place, loc_expr)) = target.slot_ref_mut_borrow {
            let raw_allows_mut = self
                .place_root_local(raw_place)
                .and_then(|r| self.builder.locals().get(r.0))
                .is_none_or(|d| {
                    d.meta.kind == LocalKind::BorrowMut
                        || d.meta.kind == LocalKind::Own
                        || d.meta.is_mut_binding
                });
            self.builder.local_decl_mut(loaded_l).meta.kind = if raw_allows_mut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            self.builder.local_decl_mut(loaded_l).meta.is_mut_binding = raw_allows_mut;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: loaded_l,
                    sources: vec![PreOperand::borrow_mut(raw_place.clone())],
                    is_mut: true,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Expr(loc_expr)),
            );
        }
        let bcu_iface = self.intern_iface_template(&target.iface);
        let recv_op = PreOperand::borrow_mut(target.receiver_place.clone());
        self.builder.virtual_field_store(
            bcu_iface,
            recv_op,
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
            baml_compiler2_hir_ty::impls::direct_requires_closure_plain(self.db, &root, &subject)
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
}

impl LoweringContext<'_, '_> {
    fn lower_stmt(&mut self, stmt_id: AstStmtId) -> Lowered<()> {
        let prev_span = self.builder.current_source_span;
        self.builder.current_source_span = Some(BorrowLocation::Stmt(stmt_id));

        let stmt = self.body.stmts[stmt_id].clone();
        self.lower_stmt_inner(stmt_id, stmt)?;

        self.builder.current_source_span = prev_span;
        Ok(())
    }

    fn lower_stmt_inner(&mut self, stmt_id: AstStmtId, stmt: AstStmt) -> Lowered<()> {
        match stmt {
            AstStmt::Expr(expr_id) => {
                let ty = self.expr_ty(expr_id)?;
                let temp = self.checked_temp(ty);
                let is_fresh = !self.expr_resolves_to_place(expr_id);
                if is_fresh {
                    self.builder.local_decl_mut(temp).meta.owns_fresh = true;
                }
                self.with_view_context(false, |this| this.lower_expr(expr_id, Place::local(temp)))?;
                let is_scoped_spawn = self.state.active_cleanups.iter().rev().any(|c| {
                    matches!(
                        *c,
                        ActivePreCleanup::Scope { expr, .. }
                            if matches!(
                                &self.body.exprs[expr],
                                AstExpr::Scope { spawns, .. } if spawns.contains(&expr_id)
                            )
                    )
                });
                if is_scoped_spawn {
                    self.state
                        .active_cleanups
                        .push(ActivePreCleanup::Local(temp));
                } else if is_fresh && self.builder.local_decl(temp).meta.may_drop {
                    self.builder.push_pre_stmt(
                        PreStmt::DropLocal { local: temp },
                        Some(BorrowLocation::Stmt(stmt_id)),
                    );
                }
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
                ownership,
                pattern,
                initializer,
                else_branch: Some(else_expr),
                ..
            } => {
                self.check_pattern_ownership_surface(pattern, ownership);
                let is_borrow_binding = matches!(
                    ownership,
                    baml_compiler2_ast::BindingOwnership::Borrow
                        | baml_compiler2_ast::BindingOwnership::BorrowMut
                );
                let scrutinee_ty = match initializer {
                    Some(init) => self.expr_ty(init)?,
                    None => self.pat_ty(pattern)?,
                };
                let scrutinee = self.checked_temp(scrutinee_ty);
                let init_mode = match ownership {
                    baml_compiler2_ast::BindingOwnership::Own
                    | baml_compiler2_ast::BindingOwnership::Let
                    | baml_compiler2_ast::BindingOwnership::Const => AccessMode::Own,
                    baml_compiler2_ast::BindingOwnership::Borrow => AccessMode::Borrow,
                    baml_compiler2_ast::BindingOwnership::BorrowMut => AccessMode::BorrowMut,
                };
                let is_fresh = initializer.is_some_and(|i| !self.expr_resolves_to_place(i));
                let is_lends_init = initializer.is_some_and(|i| self.expr_is_lends_value(i));
                let lend_src_place = if is_borrow_binding && !is_fresh {
                    if let Some(init) = initializer {
                        self.try_place_for_lend(init)?
                    } else {
                        None
                    }
                } else {
                    None
                };
                if is_fresh {
                    self.builder.local_decl_mut(scrutinee).meta.owns_fresh = !is_lends_init;
                    self.builder.local_decl_mut(scrutinee).meta.kind = if is_borrow_binding {
                        LocalKind::Exclusive
                    } else {
                        LocalKind::Own
                    };
                } else if is_borrow_binding {
                    self.builder.local_decl_mut(scrutinee).meta.kind =
                        if ownership == baml_compiler2_ast::BindingOwnership::BorrowMut {
                            LocalKind::BorrowMut
                        } else {
                            LocalKind::Borrow
                        };
                    self.builder.local_decl_mut(scrutinee).meta.is_mut_binding =
                        ownership == baml_compiler2_ast::BindingOwnership::BorrowMut;
                }
                let deferred_own_place = if !is_borrow_binding && !is_fresh {
                    initializer.and_then(|init| self.try_direct_place(init))
                } else {
                    None
                };
                let pre_test_mode = if deferred_own_place.is_some() {
                    AccessMode::Borrow
                } else {
                    init_mode
                };
                if let Some(init) = initializer {
                    self.with_view_context(
                        is_borrow_binding || deferred_own_place.is_some(),
                        |this| {
                            this.lower_expr_with_mode(init, Place::local(scrutinee), pre_test_mode)
                        },
                    )?;
                    if let Some(src_p) = lend_src_place {
                        self.builder.push_pre_stmt(
                            PreStmt::BeginBorrow {
                                dest: scrutinee,
                                sources: vec![PreOperand::place_with_mode(init_mode, src_p)],
                                is_mut: ownership
                                    == baml_compiler2_ast::BindingOwnership::BorrowMut,
                                is_lends_result: false,
                            },
                            Some(BorrowLocation::Stmt(stmt_id)),
                        );
                    }
                } else {
                    self.assign_constant(Place::local(scrutinee), Constant::Null);
                }

                let bb_match = self.builder.create_block();
                let bb_fail = self.builder.create_block();
                self.lower_pattern_test(scrutinee, pattern, bb_match, bb_fail)?;

                self.builder.set_current_block(bb_fail);
                if is_fresh && self.builder.local_decl(scrutinee).meta.may_drop {
                    self.builder.push_pre_stmt(
                        PreStmt::DropLocal { local: scrutinee },
                        Some(BorrowLocation::Stmt(stmt_id)),
                    );
                }
                let else_ty = self.expr_ty(else_expr)?;
                let else_dest = self.checked_temp(else_ty);
                self.lower_expr(else_expr, Place::local(else_dest))?;
                if !self.builder.is_current_terminated() {
                    self.builder.unreachable();
                }

                self.builder.set_current_block(bb_match);
                let site = DefinitionSite::Statement(stmt_id);
                if let Some(own_src_place) = deferred_own_place {
                    let mode = initializer
                        .and_then(|init| self.tir_expr_type(init).ok())
                        .map_or(AccessMode::Own, |t| {
                            self.effective_access_mode(AccessMode::Own, t)
                        });
                    if mode == AccessMode::Own {
                        self.assign_operand(
                            Place::local(scrutinee),
                            PreOperand::own(own_src_place),
                        );
                    }
                }
                if is_fresh && is_borrow_binding {
                    self.state
                        .active_cleanups
                        .push(ActivePreCleanup::Local(scrutinee));
                }
                self.bind_pattern_with_ownership(scrutinee, pattern, site, ownership)?;
            }

            AstStmt::Let {
                ownership,
                pattern,
                initializer,
                ..
            } if self.pattern_contains_structural(pattern) => {
                let is_borrow = matches!(
                    ownership,
                    baml_compiler2_ast::BindingOwnership::Borrow
                        | baml_compiler2_ast::BindingOwnership::BorrowMut
                );
                let has_mut_struct = ownership == baml_compiler2_ast::BindingOwnership::BorrowMut
                    || (is_borrow && self.pattern_contains_borrow_mut(pattern));
                let local_ty = self.pat_ty(pattern)?;
                let scrutinee = self.checked_temp(local_ty);
                if let Ok(tir) = self.tir_pat_type(pattern).cloned() {
                    self.meta.set_local_tir_ty(scrutinee, Some(tir));
                }
                let init_mode = match ownership {
                    baml_compiler2_ast::BindingOwnership::Own
                    | baml_compiler2_ast::BindingOwnership::Let
                    | baml_compiler2_ast::BindingOwnership::Const => AccessMode::Own,
                    baml_compiler2_ast::BindingOwnership::Borrow => {
                        if has_mut_struct {
                            AccessMode::BorrowMut
                        } else {
                            AccessMode::Borrow
                        }
                    }
                    baml_compiler2_ast::BindingOwnership::BorrowMut => AccessMode::BorrowMut,
                };
                let is_fresh = initializer.is_some_and(|i| !self.expr_resolves_to_place(i));
                let struct_src_place = if is_borrow && !is_fresh {
                    if let Some(init) = initializer
                        && !self.expr_root_is_slot_ref(init)
                    {
                        self.try_place_for_lend(init)?
                    } else {
                        None
                    }
                } else {
                    None
                };
                if is_fresh {
                    self.builder.local_decl_mut(scrutinee).meta.owns_fresh = true;
                    self.builder.local_decl_mut(scrutinee).meta.kind = if is_borrow {
                        LocalKind::Exclusive
                    } else {
                        LocalKind::Own
                    };
                } else if is_borrow {
                    self.builder.local_decl_mut(scrutinee).meta.kind = if has_mut_struct {
                        LocalKind::BorrowMut
                    } else {
                        LocalKind::Borrow
                    };
                    self.builder.local_decl_mut(scrutinee).meta.is_mut_binding = has_mut_struct;
                }
                if let Some(init) = initializer {
                    self.with_view_context(is_borrow && !has_mut_struct, |this| {
                        this.lower_expr_with_mode(init, Place::local(scrutinee), init_mode)
                    })?;
                    if let Some(src_p) = struct_src_place {
                        self.builder.push_pre_stmt(
                            PreStmt::BeginBorrow {
                                dest: scrutinee,
                                sources: vec![PreOperand::place_with_mode(init_mode, src_p)],
                                is_mut: has_mut_struct,
                                is_lends_result: false,
                            },
                            Some(BorrowLocation::Stmt(stmt_id)),
                        );
                    }
                } else {
                    self.assign_constant(Place::local(scrutinee), Constant::Null);
                }
                if is_borrow {
                    if is_fresh {
                        self.state
                            .active_cleanups
                            .push(ActivePreCleanup::Local(scrutinee));
                    }
                    self.bind_structural_borrow_pattern(
                        scrutinee,
                        pattern,
                        DefinitionSite::Statement(stmt_id),
                        ownership,
                    )?;
                } else {
                    self.bind_pattern_with_ownership(
                        scrutinee,
                        pattern,
                        DefinitionSite::Statement(stmt_id),
                        ownership,
                    )?;
                }
            }

            AstStmt::Let {
                ownership,
                pattern,
                initializer,
                ..
            } => {
                self.check_pattern_ownership_surface(pattern, ownership);
                if !self.try_lower_ownership_let(stmt_id, ownership, pattern, initializer)? {
                    let pat = self.body.patterns[pattern].clone();
                    let names: Vec<Name> = pat
                        .bound_names(&self.body.patterns)
                        .into_iter()
                        .cloned()
                        .collect();
                    let first_name = names.first().cloned();

                    let local_ty = self.pat_ty(pattern)?;
                    let site = DefinitionSite::Statement(stmt_id);
                    let is_borrow_binding = matches!(
                        ownership,
                        baml_compiler2_ast::BindingOwnership::Borrow
                            | baml_compiler2_ast::BindingOwnership::BorrowMut
                    );
                    let is_fresh_exclusive = is_borrow_binding
                        && initializer.is_some_and(|i| {
                            !self.expr_resolves_to_place(i)
                                && !matches!(
                                    self.body.exprs[i],
                                    AstExpr::MemberAccess { .. } | AstExpr::Index { .. }
                                )
                        });
                    let local_kind = match ownership {
                        baml_compiler2_ast::BindingOwnership::Own
                        | baml_compiler2_ast::BindingOwnership::Let
                        | baml_compiler2_ast::BindingOwnership::Const => LocalKind::Own,
                        baml_compiler2_ast::BindingOwnership::Borrow => {
                            if is_fresh_exclusive {
                                LocalKind::Exclusive
                            } else {
                                LocalKind::Borrow
                            }
                        }
                        baml_compiler2_ast::BindingOwnership::BorrowMut => {
                            if is_fresh_exclusive {
                                LocalKind::Exclusive
                            } else {
                                LocalKind::BorrowMut
                            }
                        }
                    };
                    let local = match &first_name {
                        Some(name) => self.declare_binding_with_kind(
                            pattern,
                            site,
                            name,
                            local_ty.clone(),
                            None,
                            local_kind,
                        )?,
                        None => {
                            let ty = match initializer {
                                Some(init) => self.expr_ty(init)?,
                                None => local_ty.clone(),
                            };
                            let l = self.checked_temp(ty);
                            self.builder.local_decl_mut(l).meta.kind = local_kind;
                            if ownership == baml_compiler2_ast::BindingOwnership::Own
                                || is_fresh_exclusive
                            {
                                self.builder.local_decl_mut(l).meta.owns_fresh = true;
                            }
                            l
                        }
                    };
                    if is_fresh_exclusive {
                        self.builder.local_decl_mut(local).meta.owns_fresh = true;
                    }
                    if is_borrow_binding && let Some(init) = initializer {
                        self.check_borrow_init_surface_rules(
                            init,
                            Some(BorrowLocation::Stmt(stmt_id)),
                        );
                    }
                    if ownership == baml_compiler2_ast::BindingOwnership::BorrowMut {
                        self.builder.local_decl_mut(local).meta.is_mut_binding = true;
                    }

                    let value = self.value_place(local);
                    let init_mode = match ownership {
                        baml_compiler2_ast::BindingOwnership::Own
                        | baml_compiler2_ast::BindingOwnership::Let
                        | baml_compiler2_ast::BindingOwnership::Const => AccessMode::Own,
                        baml_compiler2_ast::BindingOwnership::Borrow => AccessMode::Borrow,
                        baml_compiler2_ast::BindingOwnership::BorrowMut => AccessMode::BorrowMut,
                    };
                    if let Some(init) = initializer {
                        let direct_src = if is_borrow_binding && !is_fresh_exclusive {
                            self.try_place_for_lend(init)?
                        } else {
                            None
                        };
                        self.with_view_context(is_borrow_binding, |this| {
                            this.lower_expr_with_mode(init, value.clone(), init_mode)
                        })?;
                        if is_borrow_binding && !is_fresh_exclusive {
                            let src_op = direct_src.map_or_else(
                                || PreOperand::place_with_mode(init_mode, value.clone()),
                                |p| PreOperand::place_with_mode(init_mode, p),
                            );
                            self.builder.push_pre_stmt(
                                PreStmt::BeginBorrow {
                                    dest: local,
                                    sources: vec![src_op],
                                    is_mut: ownership
                                        == baml_compiler2_ast::BindingOwnership::BorrowMut,
                                    is_lends_result: self.call_expr_is_lends(init),
                                },
                                Some(BorrowLocation::Stmt(stmt_id)),
                            );
                        }
                    } else {
                        self.assign_constant(value, Constant::Null);
                    }

                    for extra in names.iter().skip(1) {
                        let alias = self.declare_binding_with_kind(
                            pattern,
                            site,
                            extra,
                            local_ty.clone(),
                            None,
                            local_kind,
                        )?;
                        let (alias_value, src_value) =
                            (self.value_place(alias), self.value_place(local));
                        let src_op = self.read_place_operand(src_value);
                        self.assign_operand(alias_value, src_op);
                    }
                    // Wildcard `own _ = expr;` or `borrow _ = View { ... };` drops immediately.
                    if first_name.is_none()
                        && (ownership == baml_compiler2_ast::BindingOwnership::Own
                            || is_fresh_exclusive)
                        && self.builder.local_decl(local).meta.may_drop
                    {
                        self.builder.push_pre_stmt(
                            PreStmt::DropLocal { local },
                            Some(BorrowLocation::Stmt(stmt_id)),
                        );
                    }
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

                let prev_loop = self.state.loop_context.take();
                self.state.loop_context = Some(LoopContext {
                    break_target: bb_exit,
                    continue_target: bb_after,
                    cleanup_depth: self.state.active_cleanups.len(),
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

                self.state.loop_context = prev_loop;
                self.builder.set_current_block(bb_exit);
            }

            AstStmt::WhileLet {
                ownership,
                pattern,
                scrutinee,
                body,
            } => {
                let inherited_own = ownership == baml_compiler2_ast::BindingOwnership::Own;
                let bb_header = self.builder.create_block();
                let bb_body = self.builder.create_block();
                let bb_exit = self.builder.create_block();

                let prev_loop = self.state.loop_context.take();
                self.state.loop_context = Some(LoopContext {
                    break_target: bb_exit,
                    continue_target: bb_header,
                    cleanup_depth: self.state.active_cleanups.len(),
                });

                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_header);
                }

                self.builder.set_current_block(bb_header);
                let header_cleanup_depth = self.state.active_cleanups.len();
                let has_mut_pat = !inherited_own && self.pattern_contains_borrow_mut(pattern);
                let scrutinee_mode = if inherited_own {
                    AccessMode::Own
                } else if has_mut_pat {
                    AccessMode::BorrowMut
                } else {
                    AccessMode::Borrow
                };
                let scrutinee_local = self
                    .with_view_context(!inherited_own && !has_mut_pat, |this| {
                        this.scrutinee_local_with_mode(scrutinee, scrutinee_mode)
                    })?;
                let is_fresh = !self.expr_resolves_to_place(scrutinee);
                if is_fresh {
                    let always_owned = self.scrutinee_always_owned(scrutinee, scrutinee_local);
                    self.builder.local_decl_mut(scrutinee_local).meta.owns_fresh = true;
                    self.builder.local_decl_mut(scrutinee_local).meta.kind =
                        if inherited_own || always_owned {
                            LocalKind::Own
                        } else {
                            LocalKind::Exclusive
                        };
                }
                let bb_mismatch =
                    if is_fresh && self.builder.local_decl(scrutinee_local).meta.may_drop {
                        self.builder.create_block()
                    } else {
                        bb_exit
                    };
                self.lower_pattern_test(scrutinee_local, pattern, bb_body, bb_mismatch)?;
                if bb_mismatch != bb_exit {
                    self.builder.set_current_block(bb_mismatch);
                    self.builder.push_pre_stmt(
                        PreStmt::DropLocal {
                            local: scrutinee_local,
                        },
                        Some(BorrowLocation::Stmt(stmt_id)),
                    );
                    if !self.builder.is_current_terminated() {
                        self.builder.goto(bb_exit);
                    }
                }

                self.builder.set_current_block(bb_body);
                self.state.scope_depth += 1;
                if is_fresh && !inherited_own {
                    self.state
                        .active_cleanups
                        .push(ActivePreCleanup::Local(scrutinee_local));
                }
                let site = DefinitionSite::Statement(stmt_id);
                if !inherited_own && self.pattern_contains_structural(pattern) {
                    self.bind_structural_borrow_pattern(scrutinee_local, pattern, site, ownership)?;
                } else {
                    self.bind_pattern_with_ownership(scrutinee_local, pattern, site, ownership)?;
                }
                let body_temp = self.checked_temp(self.expr_ty(body)?);
                self.lower_expr(body, Place::local(body_temp))?;
                self.pop_pre_cleanups_to_depth(header_cleanup_depth);
                self.state.scope_depth -= 1;
                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_header);
                }

                self.state.loop_context = prev_loop;
                self.builder.set_current_block(bb_exit);
            }

            AstStmt::For {
                ownership,
                binding,
                collection,
                body,
            } => {
                let coll_tir_ty = self.tir_expr_type(collection)?;
                if matches!(coll_tir_ty, Tir2Ty::Never) {
                    return self.lower_dead_for_loop(stmt_id, binding, collection, body);
                }
                self.lower_iterable_for_loop(stmt_id, ownership, binding, collection, body)?;
            }

            AstStmt::Drop { target } => {
                self.lower_drop_stmt(target);
            }

            AstStmt::Lend { value } => {
                self.lower_lend_stmt(value)?;
            }

            AstStmt::Return(expr) => {
                self.lower_return(expr)?;
            }

            AstStmt::Throw { value } => {
                let val_op = self.lower_throw_operand(value)?;
                self.emit_throw(val_op);
                self.enter_dead_block();
            }

            AstStmt::Break | AstStmt::Continue => {
                if let Some(ref loop_ctx) = self.state.loop_context {
                    let target = if matches!(stmt, AstStmt::Break) {
                        loop_ctx.break_target
                    } else {
                        loop_ctx.continue_target
                    };
                    let cleanup_depth = loop_ctx.cleanup_depth;
                    self.emit_pre_cleanups_to_depth(cleanup_depth);
                    self.builder.goto(target);
                    self.enter_dead_block();
                }
            }

            AstStmt::Defer { .. } => {
                unreachable!(
                    "a `defer` statement is armed by `lower_scoped_block`, not lowered here"
                )
            }

            AstStmt::Assign { target, value } => {
                if let AstExpr::OptionalChain { expr: inner } = &self.body.exprs[target] {
                    let inner = *inner;
                    self.in_optional_chain(|this| this.lower_chain_assign(inner, value), |_| ())?;
                } else {
                    self.lower_chain_assign(target, value)?;
                }
            }

            AstStmt::AssignOp { target, op, value } => {
                let target_expr = &self.body.exprs[target];
                if let AstExpr::OptionalChain { expr: inner } = target_expr {
                    let inner = *inner;
                    self.in_optional_chain(|this| this.lower_assign_op(inner, op, value), |_| ())?;
                } else {
                    self.lower_assign_op(target, op, value)?;
                }
            }

            AstStmt::Missing => {
                let panic_fn = self.lang_function(baml_base::LangPackage::Baml, &["sys"], "panic");
                let panic_id = self.interner.intern_func(panic_fn);
                let callee = PreOperand::Constant(Constant::Function(panic_id));
                let msg = PreOperand::Constant(Constant::String("missing statement".to_string()));
                let temp = self.temp(RuntimeTy::Never);
                let unreachable_block = self.builder.create_block();
                self.builder
                    .call(callee, vec![msg], Place::local(temp), unreachable_block);
                self.builder.set_current_block(unreachable_block);
                self.never_entered();
            }
        }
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
        let base_op = self.lower_to_operand_with_mode(base_id, AccessMode::BorrowMut)?;
        let base_ty = self.expr_ty(base_id)?;
        let base_local = self.operand_to_local(base_op, base_ty);
        let present_ty = self.present_ty(expr_id)?;
        let bb_continue = self.builder.create_block();
        let bb_null = self
            .active_chain_null_exit()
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
                if let Some((loaded, _)) =
                    self.try_load_slot_ref_binding(expr_id, &segments[0], true, true, None)
                {
                    return Ok(Place::Local(loaded));
                }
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
                    self.with_slot_ref_mut(true, |this| this.path_chain_root(expr_id, segments))?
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

                // The prefix of the target is read; only its last member is
                // written, in the object the prefix holds now.
                let last = segments.len() - 1;
                for (seg_idx, segment) in segments.iter().enumerate().take(last).skip(1) {
                    (current_place, current_ty) = self.read_path_member(
                        expr_id,
                        seg_idx,
                        segment,
                        (current_place, current_ty),
                        None,
                    )?;
                }
                let field = &segments[last];
                let Some(slot) = self.path_class_slot(expr_id, last, field, &current_ty)? else {
                    // TIR rejects `.field` assignment on every non-class base;
                    // see `lower_member_access_with_base`.
                    return Err(self.internal_error(
                        &format!(
                            "MIR failed to resolve assignment target .{field} on \
                             `{current_ty:?}`: TIR recorded no resolution for it"
                        ),
                        expr_id,
                    ));
                };
                let base_place = match current_place {
                    p @ (Place::Local(_) | Place::Field { .. } | Place::Deref(_)) => p,
                    other => Place::local(self.copied_out(other, current_ty)),
                };
                Ok(Place::Field {
                    base: Box::new(base_place),
                    field: slot.index,
                })
            }
            AstExpr::MemberAccess { base, member } => {
                let base_id = *base;
                let member_name = member.clone();
                let base_ty = self.expr_ty(base_id)?;
                let base_op = self.lower_to_operand_with_mode(base_id, AccessMode::BorrowMut)?;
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
                let base_op = self.lower_to_operand_with_mode(base_id, AccessMode::BorrowMut)?;
                let base_place = Place::local(self.operand_to_local(base_op, base_ty.clone()));
                let kind = self.index_kind_of(&base_ty);
                let index_op = if kind == IndexKind::Map {
                    self.lower_to_operand_with_mode(index_id, AccessMode::Own)?
                } else {
                    self.lower_index_operand(index_id)?
                };
                let index_ty = self.expr_ty(index_id)?;
                let index_local = self.operand_to_local(index_op, index_ty);
                Ok(Place::Index {
                    base: Box::new(base_place),
                    index: index_local,
                    kind,
                })
            }
            AstExpr::OptionalMemberAccess { base, member } => {
                let base_id = *base;
                let member_name = member.clone();

                let (base_place, present_ty) =
                    self.lvalue_present_base(expr_id, base_id, OPTIONAL_MEMBER_OUTSIDE_CHAIN)?;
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
                // TIR rejects `?.member` assignment on every other base; see
                // `lower_member_access_with_base`.
                Err(self.internal_error(
                    &format!(
                        "MIR failed to resolve optional member assignment target \
                         .{member_name} on `{present_ty:?}`: TIR recorded no resolution for it"
                    ),
                    base_id,
                ))
            }
            AstExpr::OptionalIndex { base, index } => {
                let base_id = *base;
                let index_id = *index;

                let (present, present_ty) = self.lvalue_present_base(
                    expr_id,
                    base_id,
                    "an optional index in assignment position outside an optional chain",
                )?;
                let bb_null = self.active_chain_null_exit().ok_or_else(|| {
                    self.internal_error(
                        "an optional index in assignment position outside an optional chain",
                        expr_id,
                    )
                })?;
                let kind = self.index_kind_of(&present_ty);
                let (index_local, _index_ty) = self.lower_null_safe_index(index_id, bb_null)?;
                Ok(Place::Index {
                    base: Box::new(present),
                    index: index_local,
                    kind,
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
        scrutinee_ownership: baml_compiler2_ast::BindingOwnership,
        arm_ids: &[baml_compiler2_ast::MatchArmId],
        dest: Place,
    ) -> Lowered<()> {
        if self.state.expecting_view
            && let Place::Local(d) = &dest
            && self.builder.local_decl(*d).meta.is_synthetic_temp
            && self.builder.local_decl(*d).meta.kind == LocalKind::Own
        {
            self.builder.local_decl_mut(*d).meta.kind = LocalKind::Borrow;
        }
        let match_cleanup_depth = self.state.active_cleanups.len();
        let is_exhaustive = self.tir_is_exhaustive_match(expr_id);
        let scrutinee_is_own = scrutinee_ownership == baml_compiler2_ast::BindingOwnership::Own;
        let scrutinee_is_mut =
            scrutinee_ownership == baml_compiler2_ast::BindingOwnership::BorrowMut;
        let scrutinee_mode = if scrutinee_is_own {
            AccessMode::Own
        } else if scrutinee_is_mut {
            AccessMode::BorrowMut
        } else {
            AccessMode::Borrow
        };

        let has_guards = arm_ids
            .iter()
            .any(|arm| self.body.match_arms[*arm].guard.is_some());
        let is_slot_ref_scrutinee = !scrutinee_is_own
            && has_guards
            && matches!(&self.body.exprs[scrutinee], AstExpr::Path(segs) if segs.len() == 1
                && self.binding_id_for_path(scrutinee, &segs[0])
                    .is_some_and(|bid| self.binding_slot_ref_ty(bid).is_some()));
        let reload_slot_ref = is_slot_ref_scrutinee.then_some((scrutinee, scrutinee_mode));

        let mut scrutinee_local = if is_slot_ref_scrutinee {
            let AstExpr::Path(segs) = &self.body.exprs[scrutinee] else {
                unreachable!()
            };
            self.local_for_path(scrutinee, &segs[0]).unwrap_or(Local(0))
        } else {
            self.with_view_context(!scrutinee_is_own && !scrutinee_is_mut, |this| {
                this.scrutinee_local_with_mode(scrutinee, scrutinee_mode)
            })?
        };
        let is_fresh = !self.expr_resolves_to_place(scrutinee);
        let is_lends = self.builder.local_decl(scrutinee_local).meta.is_lends_temp;
        if !is_lends && (is_fresh || scrutinee_is_own) {
            let always_owned = self.scrutinee_always_owned(scrutinee, scrutinee_local);
            self.builder.local_decl_mut(scrutinee_local).meta.owns_fresh = true;
            self.builder.local_decl_mut(scrutinee_local).meta.kind =
                if scrutinee_is_own || always_owned {
                    LocalKind::Own
                } else {
                    LocalKind::Exclusive
                };
            self.state
                .active_cleanups
                .push(ActivePreCleanup::Local(scrutinee_local));
        } else if self
            .builder
            .local_decl(scrutinee_local)
            .meta
            .is_synthetic_temp
        {
            self.builder
                .local_decl_mut(scrutinee_local)
                .meta
                .is_match_scrutinee = true;
        }

        let orig_scrutinee = scrutinee_local;
        if !is_fresh && !scrutinee_is_own && !is_slot_ref_scrutinee && has_guards {
            let scrut_tir = self
                .tir_expr_type(scrutinee)
                .cloned()
                .unwrap_or_else(|_| Tir2Ty::from(&self.local_decl_ty(scrutinee_local)));
            if is_copy_tir_type(self.db, &scrut_tir) {
                let value = self.checked_temp(self.local_decl_ty(scrutinee_local));
                self.assign_operand(
                    Place::local(value),
                    PreOperand::copy(Place::local(scrutinee_local)),
                );
                scrutinee_local = value;
            }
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
        let scrutinee_header_is_mut =
            scrutinee_ownership == baml_compiler2_ast::BindingOwnership::BorrowMut;
        let mut ms = MatchScrutinee::new(
            orig_scrutinee,
            scrutinee_ty,
            scrutinee_is_own,
            scrutinee_header_is_mut,
        );
        if scrutinee_local != orig_scrutinee {
            ms.record_copy(orig_scrutinee, scrutinee_local);
        }
        let saved_scrutinee = self.state.match_scrutinee.replace(ms);

        let switched = if reload_slot_ref.is_some() {
            false
        } else {
            self.try_lower_as_switch(
                scrutinee_local,
                &switch_arms,
                dest.clone(),
                bb_join,
                SwitchOtherwise::Match { is_exhaustive },
            )?
        };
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
                reload_slot_ref,
                &arms,
                dest,
                bb_join,
                is_exhaustive,
                backstop_last_arm,
            )?;
        }

        self.state.match_scrutinee = saved_scrutinee;
        self.builder.set_current_block(bb_join);
        self.pop_pre_cleanups_to_depth(match_cleanup_depth);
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

        // The enclosing match scrutinee's static type, for the tag-sufficiency
        // gate in `classify_pattern_type_tag`. Guarded on the local so the
        // catch path — whose error local is never the registered match
        // scrutinee — stays conservative (`None`).
        let scrutinee_static_ty: Option<RuntimeTy> = self
            .state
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
            // A pattern that takes whatever reaches it, with no test of its
            // own, is the switch's `otherwise` when it comes last.
            if self.takes_value_untested(pattern) {
                if i != arms.len() - 1 {
                    return Ok(false);
                }
                otherwise_idx = Some(i);
                continue;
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
                // A binding that tests its value (`let n: int`,
                // `let f: Foo { code: 404 }`) tests and binds in one step,
                // which a switch cannot.
                AstPattern::Bind { .. } => return Ok(false),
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

        // Exhaustiveness: for **match** TypeTag switches without a wildcard arm,
        // all typed arms together cover the union — the otherwise block is dead.
        // TIR's `required_match_cases` returns None for class types, so class
        // unions are never marked exhaustive by TIR even when all arms are
        // covered. For match + TypeTag, if there's no wildcard, treat as
        // exhaustive so the last arm skips its comparison and the otherwise
        // block becomes Unreachable.
        //
        // For **catch** expressions, we never mark the switch as exhaustive
        // even when all declared thrown types are covered, because panics can
        // always occur at runtime and must be rethrown via the otherwise block.
        let is_match = matches!(&otherwise, SwitchOtherwise::Match { .. });
        let is_switch_exhaustive = otherwise_idx.is_none()
            && (is_exhaustive || (is_match && matches!(switch_kind, Some(SwitchKind::TypeTag))));

        let bb_entry = self.builder.current_block();

        let read: Option<fn(Place) -> PreRvalue> = match &switch_kind {
            Some(SwitchKind::EnumDiscriminant(_)) => Some(Rvalue::Discriminant),
            Some(SwitchKind::TypeTag) => Some(Rvalue::TypeTag),
            _ => None,
        };
        let switch_operand = match read {
            Some(read) => {
                let key = self.temp(RuntimeTy::Int);
                self.builder
                    .assign(Place::local(key), read(Place::local(scrutinee)));
                PreOperand::copy(Place::Local(key))
            }
            None => self.read_place_operand(Place::Local(scrutinee)),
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
                let err_op = self.read_place_operand(Place::Local(error_local));
                self.builder.rethrow(err_op, context_local);
                self.builder.set_current_block(bb_wildcard_body);
            }
            lower_arm(self, idx, dest)?;
        } else {
            // No wildcard — decide what the otherwise block does. Use
            // `is_switch_exhaustive` (which may be inferred for TypeTag)
            // rather than the caller's original `is_exhaustive`, so the
            // otherwise block stays consistent with the switch terminator
            // flag. A catch rethrows even when exhaustive (the error might
            // not match any arm at runtime).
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
                    let err_op = self.read_place_operand(Place::Local(*error_local));
                    self.builder.rethrow(err_op, *context_local);
                }
            }
        }

        self.builder.set_current_block(bb_entry);
        // An integer switch reads the scrutinee as a raw `int`. When the
        // static type admits anything else — `int | float`, a union with a
        // class — a non-int value reaching the switch is a *match failure*,
        // not a broken invariant: it belongs to no arm, so it belongs to
        // `otherwise`. Without the guard the VM raises a type error and the
        // match aborts instead of falling through (B-1073). Provably int-only
        // scrutinees, the overwhelmingly common case, keep the bare switch.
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

    /// Test `arm`'s pattern and guard, going on to `bb_next` when either
    /// fails, then lower its body into `dest` and go on to `join`. The
    /// alternatives of an or-pattern bind the same names, so they share one
    /// guard and one body.
    fn lower_tested_arm(
        &mut self,
        scrutinee: Local,
        arm: &baml_compiler2_ast::MatchArm,
        bb_next: BlockId,
        dest: &Place,
        join: BlockId,
    ) -> Lowered<()> {
        let site = DefinitionSite::PatternBinding(arm.pattern);
        let arm_cleanup_depth = self.state.active_cleanups.len();
        self.state.scope_depth += 1;
        let arm_ownership = if self
            .state
            .match_scrutinee
            .as_ref()
            .is_some_and(|ms| ms.scrutinee_is_own)
        {
            baml_compiler2_ast::BindingOwnership::Own
        } else {
            baml_compiler2_ast::BindingOwnership::Borrow
        };
        let orig_scrutinee = self
            .state
            .match_scrutinee
            .as_ref()
            .and_then(|ms| ms.orig_for(scrutinee))
            .unwrap_or(scrutinee);
        let deferred_commit = if let AstPattern::Or(parts) = self.body.patterns[arm.pattern].clone()
        {
            self.declare_or_pattern_bindings(arm.pattern, arm.pattern, site, arm_ownership)?;
            self.lower_or_pattern_assign_existing(
                scrutinee,
                &parts,
                arm.pattern,
                site,
                arm_ownership,
                bb_next,
            )?;
            None
        } else {
            let bb_body = self.builder.create_block();
            self.lower_pattern_test(scrutinee, arm.pattern, bb_body, bb_next)?;
            self.builder.set_current_block(bb_body);
            if arm_ownership != baml_compiler2_ast::BindingOwnership::Own
                && self.pattern_contains_structural(arm.pattern)
            {
                self.bind_structural_borrow_pattern(scrutinee, arm.pattern, site, arm_ownership)?;
                None
            } else {
                Some(self.bind_pattern_with_ownership_parts(
                    scrutinee,
                    arm.pattern,
                    site,
                    arm_ownership,
                )?)
            }
        };
        if let Some(guard) = arm.guard {
            let bb_guarded = self.builder.create_block();
            let bb_guard_fail = self.builder.create_block();
            self.lower_condition(guard, bb_guarded, bb_guard_fail)?;
            self.builder.set_current_block(bb_guard_fail);
            if arm_ownership == baml_compiler2_ast::BindingOwnership::Own {
                // Guard failed: this arm did NOT take ownership of the scrutinee!
                // Disarm arm bindings without dropping them so the next arm sees the live value.
                let arm_locals: Vec<Local> = self.state.active_cleanups[arm_cleanup_depth..]
                    .iter()
                    .filter_map(|c| match *c {
                        ActivePreCleanup::Local(l) => Some(l),
                        _ => None,
                    })
                    .collect();
                for l in arm_locals {
                    self.builder
                        .push_pre_stmt(PreStmt::InitLocal { local: l }, None);
                }
            } else {
                self.emit_pre_cleanups_to_depth(arm_cleanup_depth);
            }
            self.builder.goto(bb_next);
            self.builder.set_current_block(bb_guarded);
        }
        if let Some((bound_locals, discarded_places, moved_scrutinee_directly)) = deferred_commit {
            self.commit_pattern_ownership(
                orig_scrutinee,
                scrutinee,
                arm.pattern,
                arm_ownership,
                bound_locals,
                discarded_places,
                moved_scrutinee_directly,
            );
        }
        let branch_mode = if self.state.expecting_view {
            AccessMode::Borrow
        } else {
            AccessMode::Own
        };
        self.lower_expr_with_mode(arm.body, dest.clone(), branch_mode)?;
        self.pop_pre_cleanups_to_depth(arm_cleanup_depth);
        self.state.scope_depth -= 1;
        if !self.builder.is_current_terminated() {
            self.builder.goto(join);
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    fn lower_match_chain(
        &mut self,
        scrutinee: Local,
        reload_slot_ref: Option<(AstExprId, AccessMode)>,
        arms: &[baml_compiler2_ast::MatchArm],
        dest: Place,
        join: BlockId,
        exhaustive: bool,
        backstop_last_arm: bool,
    ) -> Lowered<()> {
        if arms.is_empty() {
            // No more arms to test. An exhaustive match must not reach the
            // join, where `dest` is read without having been written. A
            // non-exhaustive match can, and execution continues at the join.
            if exhaustive {
                self.throw_no_arm_matched();
            } else {
                self.builder.goto(join);
            }
            return Ok(());
        }

        let arm = &arms[0];
        let rest = &arms[1..];

        let arm_scrutinee = if let Some((scrut_expr, mode)) = reload_slot_ref {
            let loaded = self.scrutinee_local_with_mode(scrut_expr, mode)?;
            if let Some(ms) = self.state.match_scrutinee.as_mut() {
                ms.record_copy(scrutinee, loaded);
            }
            loaded
        } else {
            scrutinee
        };

        // Exhaustive last arm: skip the pattern test — it must match. Do not
        // take this shortcut for Or-patterns because bindings must come from
        // the specific alternative that matched.
        if exhaustive
            && rest.is_empty()
            && arm.guard.is_none()
            && !matches!(self.body.patterns[arm.pattern], AstPattern::Or(_))
        {
            // When a preceding arm's test can reject a value the static
            // coverage proof counted as matched (`backstop_last_arm` — a
            // typevar template test meeting a callable with no
            // reconstructible type), "it must match" no longer follows from
            // exhaustiveness: the wrongly-rejected value falls through to
            // this arm. Emit the final refutable arm's test anyway and panic
            // on fall-through instead of silently binding the value to a
            // pattern it does not match. Irrefutable last arms
            // (wildcard, bare bind) match everything, so they keep the plain
            // skip.
            let last_is_refutable = !matches!(
                self.body.patterns[arm.pattern],
                AstPattern::Wildcard { subpat: None, .. } | AstPattern::Bind { subpat: None, .. }
            );
            // A pattern that takes the value apart is tested too. That it must
            // match can follow from several parts at once (`(A, B)` after
            // `(A, A)` and `(B, _)`), which no test of one part shows.
            if (backstop_last_arm || self.tests_a_part(arm.pattern)) && last_is_refutable {
                let bb_body = self.builder.create_block();
                let bb_unmatched = self.builder.create_block();
                self.lower_pattern_test(arm_scrutinee, arm.pattern, bb_body, bb_unmatched)?;
                self.builder.set_current_block(bb_unmatched);
                self.throw_no_arm_matched();
                self.builder.set_current_block(bb_body);
            }
            let arm_cleanup_depth = self.state.active_cleanups.len();
            self.state.scope_depth += 1;
            let site = DefinitionSite::PatternBinding(arm.pattern);
            let arm_ownership = if self
                .state
                .match_scrutinee
                .as_ref()
                .is_some_and(|ms| ms.scrutinee_is_own)
            {
                baml_compiler2_ast::BindingOwnership::Own
            } else {
                baml_compiler2_ast::BindingOwnership::Borrow
            };
            if arm_ownership != baml_compiler2_ast::BindingOwnership::Own
                && self.pattern_contains_structural(arm.pattern)
            {
                self.bind_structural_borrow_pattern(
                    arm_scrutinee,
                    arm.pattern,
                    site,
                    arm_ownership,
                )?;
            } else {
                self.bind_pattern_with_ownership(arm_scrutinee, arm.pattern, site, arm_ownership)?;
            }
            let branch_mode = if self.state.expecting_view {
                AccessMode::Borrow
            } else {
                AccessMode::Own
            };
            self.lower_expr_with_mode(arm.body, dest, branch_mode)?;
            self.pop_pre_cleanups_to_depth(arm_cleanup_depth);
            self.state.scope_depth -= 1;
            if !self.builder.is_current_terminated() {
                self.builder.goto(join);
            }
            return Ok(());
        }

        let bb_next = self.builder.create_block();
        self.lower_tested_arm(arm_scrutinee, arm, bb_next, &dest, join)?;

        self.builder.set_current_block(bb_next);
        self.lower_match_chain(
            scrutinee,
            reload_slot_ref,
            rest,
            dest,
            join,
            exhaustive,
            backstop_last_arm,
        )?;
        Ok(())
    }

    /// Throw `baml.panics.Unreachable`: every arm of an exhaustive `match`
    /// was tested and none took the value. A field or element one arm found
    /// to be another type can be changed, by a guard or another task, before
    /// the arm for that type reads it.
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
                fields: vec![PreOperand::Constant(Constant::String(message))],
            },
        );
        self.builder.throw(PreOperand::own(panic));
    }

    fn tests_a_part(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Bind { subpat, .. } | AstPattern::Wildcard { subpat, .. } => {
                subpat.is_some_and(|sub| self.tests_a_part(sub))
            }
            AstPattern::Or(parts) => parts.iter().any(|part| self.tests_a_part(*part)),
            AstPattern::Tuple {
                elements: parts, ..
            } => parts
                .iter()
                .any(|part| !self.is_irrefutable_catch_all(*part)),
            AstPattern::Class { fields, .. } => fields
                .iter()
                .any(|field| !self.is_irrefutable_catch_all(field.pat)),
            AstPattern::Array { .. } => true,
            AstPattern::Type(_) => false,
        }
    }

    /// Whether lowering `pat`'s runtime test can *reject a value the static
    /// coverage proof counted as matched*. TIR's coverage relation is the
    /// same canonical invariant subtype the emitted tests evaluate, so for
    /// values with a concrete runtime type the two always agree — with one
    /// exception: a value whose concrete type the VM cannot reconstruct
    /// (`value_concrete_ty` is `None` — a compile-time definition object) fails every
    /// structural test, including one whose realized binding IS that value's
    /// static type. A non-final `let v: T` arm can therefore wrongly reject
    /// such a value, so an exhaustive match containing one cannot safely skip
    /// its final arm's test (see `lower_match_chain`'s backstop).
    ///
    /// Over-approximation is safe — it costs one extra final test plus a dead
    /// block that throws; under-approximation would silently bind a value to a
    /// pattern it does not match.
    fn pattern_test_can_reject_covered_values(&self, pat_id: AstPatId) -> Lowered<bool> {
        match &self.body.patterns[pat_id] {
            AstPattern::Or(parts)
            | AstPattern::Tuple {
                elements: parts, ..
            } => {
                for part in parts {
                    if self.pattern_test_can_reject_covered_values(*part)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            AstPattern::Bind {
                subpat: Some(sp), ..
            }
            | AstPattern::Wildcard {
                subpat: Some(sp), ..
            } => self.pattern_test_can_reject_covered_values(*sp),
            AstPattern::Wildcard { subpat: None, .. } | AstPattern::Bind { subpat: None, .. } => {
                Ok(false)
            }
            // Typevar-carrying patterns route through the dispatch-guard
            // template (see `lower_pattern_test`); only their realized
            // bindings can name a function type a closure would need to
            // match.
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
            // If this is a parametric arm whose type arguments the emitter would
            // otherwise check structurally, but the enclosing match's scrutinee
            // statically proves a coarse `LIST`/`MAP`/`FUTURE` tag suffices,
            // emit the tag test directly. Guarded on the tested local holding
            // the scrutinee (itself, or a narrowing arm's snapshot of it) so an
            // `is` / nested test against a different value stays arg-precise.
            if self
                .state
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
            // Convert RuntimeTy → template so generic class checks (a
            // `RuntimeTy::Class` with concrete args) become an arg-precise
            // `Class` test. For non-generic types the template is a realized
            // leaf — the emitter's tag / class-identity fast path. A residual
            // symbolic position becomes a guard hole the pattern test refuses.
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
            operand: self.read_place_operand(Place::Local(scrutinee)),
            tag,
        };
        let test_local = self.temp(RuntimeTy::Bool);
        self.builder.assign(Place::local(test_local), test);
        self.builder
            .branch(PreOperand::copy(Place::Local(test_local)), success, failure);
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

    /// Emit a `match`/`is` pattern test from a pattern-template build.
    ///
    /// A pattern denotes exactly one type per frame; the builders report an
    /// unresolvable position (an associated projection, a type variable
    /// without a frame slot) as `None` at construction, and such a pattern
    /// has no complete test — it is fail-closed: branch straight to `failure`.
    ///
    /// FIXME(typevar-templates): the sound fix for the fail-closed cases is
    /// to resolve them (projection templates over frame refs, the way `Self`
    /// gained its frame slot) or reject them at TIR — never to match-any.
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

    /// Emit an `IsType` test + branch for an already-built `TyTemplate`.
    ///
    /// Used directly (instead of [`Self::emit_is_type_branch`]) when the
    /// pattern type still contains the enclosing function's `TypeVar`s: the
    /// caller builds the template via `ty_to_template` so those lower to
    /// `TypeArgRef` leaves resolved against `frame.type_args` at runtime.
    fn emit_is_type_template_branch(
        &mut self,
        scrutinee: Local,
        ty_template: TyTemplate,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        let test = self.type_test(ty_template)?;
        if self.state.atomic_pattern_test {
            let scrut_op = self.read_place_operand(Place::Local(scrutinee));
            self.builder
                .narrow_bind(scrut_op, test, scrutinee, success, failure);
        } else {
            let test = Rvalue::IsType {
                operand: self.read_place_operand(Place::Local(scrutinee)),
                test,
            };
            let test_local = self.temp(RuntimeTy::Bool);
            self.builder.assign(Place::local(test_local), test);
            self.builder
                .branch(PreOperand::copy(Place::Local(test_local)), success, failure);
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
            // The single shared ENUM tag conflates *all* enum types (and all
            // variants of one enum). That's safe on the switch path only because
            // `switch_member_tag_sufficient` bails an enum-type arm to the precise
            // chain whenever a second enum type shares this tag, so `Color |
            // Status` no longer dedups the second arm away; the chain tests
            // enum-pointer identity (`is Color`). A single-enum-type switch keeps
            // the fast tag.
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
            AstPattern::Class { .. } | AstPattern::Array { .. } | AstPattern::Tuple { .. } => true,
            AstPattern::Or(parts) => parts.iter().any(|p| self.pattern_contains_structural(*p)),
            AstPattern::Bind {
                subpat: Some(sub), ..
            }
            | AstPattern::Wildcard {
                subpat: Some(sub), ..
            } => self.pattern_contains_structural(*sub),
            AstPattern::Wildcard { subpat: None, .. }
            | AstPattern::Bind { subpat: None, .. }
            | AstPattern::Type(_) => false,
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

    /// The local holding `field` of the value a class pattern matched. TIR
    /// admitted every field of the pattern against its class or interface, so
    /// a field that cannot be projected is a compiler bug — never a pattern
    /// that silently fails, or a binding silently left unset.
    fn project_class_pattern_field(
        &mut self,
        scrutinee: Local,
        class_pat_id: AstPatId,
        field_pat_id: AstPatId,
        field: &Name,
    ) -> Lowered<Local> {
        // BEP-044: an interface head (`Animal { name } => ...`) has no
        // positional field layout. Branch on the raw TIR type so interface
        // patterns project through field-view dispatch instead of class slots.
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
        let field_place = Place::Field {
            base: Box::new(object),
            field: field_idx,
        };
        let field_op = self.read_place_operand(field_place);
        self.assign_operand(Place::local(field_local), field_op);
        Ok(field_local)
    }

    /// The type `view`'s interface declares `field`, with the view's type
    /// arguments in place of the interface's parameters. `None` when the
    /// declaration depends on the implementing type (`Self`, an associated
    /// type).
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

    /// BEP-044: project a field bound by an *interface* destructure pattern
    /// (`Animal { name } => …`). The scrutinee's concrete runtime class is not
    /// known statically, so we can't index a fixed field slot. Instead we reuse
    /// the interface field-view dispatch (`try_lower_interface_field_access`) —
    /// the same code that lowers `iface_value.name` — to read the linked field
    /// off whichever implementor the value actually is.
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
                left: PreOperand::copy(Place::local(len_local)),
                right: PreOperand::copy(Place::local(expected)),
            },
        );
        self.builder
            .branch(PreOperand::copy(Place::local(test_local)), success, failure);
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
                left: PreOperand::copy(Place::local(len_local)),
                right: PreOperand::copy(Place::local(offset)),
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
        let elem_mode = self.effective_access_mode(AccessMode::Borrow, &Tir2Ty::from(&elem_ty));
        let elem_local = self.checked_temp(elem_ty);
        self.assign_operand(
            Place::local(elem_local),
            PreOperand::place_with_mode(
                elem_mode,
                Place::Index {
                    base: Box::new(Place::Local(scrutinee)),
                    index: index_local,
                    kind: IndexKind::Array,
                },
            ),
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
        self.project_array_pattern_rest_ty(scrutinee, rest_ty, prefix_len, suffix_len)
    }

    fn project_array_pattern_rest_ty(
        &mut self,
        scrutinee: Local,
        rest_ty: RuntimeTy,
        prefix_len: usize,
        suffix_len: usize,
    ) -> Lowered<Local> {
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
                    left: PreOperand::copy(Place::local(len_local)),
                    right: PreOperand::copy(Place::local(suffix)),
                },
            );
            end
        };
        if let RuntimeTy::List(_) = self
            .unfold_index_receiver(&self.local_decl_ty(scrutinee), &mut Vec::new())
            .strip_null()
        {
            let bounds = [start, end].map(|bound| PreOperand::copy(Place::local(bound)));
            self.emit_array_call("_slice_raw", scrutinee, bounds.to_vec(), rest_local)?;
        } else {
            self.copy_elements(scrutinee, start, end, rest_local)?;
        }
        Ok(rest_local)
    }

    /// Makes `into` a new list of elements `start..end` of `from`, which can
    /// be a list of more than one type. The rest of an `int[] | string[]` is
    /// an `(int | string)[]`, which neither of the two is, so no slice of
    /// `from` will do.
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
                left: PreOperand::copy(Place::local(start)),
                right: PreOperand::copy(Place::local(end)),
            },
        );
        self.builder
            .branch(PreOperand::copy(Place::local(more)), body, done);

        self.builder.set_current_block(body);
        let held = self.list_element(&self.local_decl_ty(from));
        let elem_rt = held.unwrap_or(RuntimeTy::Unknown);
        let elem_mode = self.effective_access_mode(AccessMode::Borrow, &Tir2Ty::from(&elem_rt));
        let element = self.checked_temp(elem_rt);
        self.assign_operand(
            Place::local(element),
            PreOperand::place_with_mode(
                elem_mode,
                Place::Index {
                    base: Box::new(Place::Local(from)),
                    index: start,
                    kind: IndexKind::Array,
                },
            ),
        );
        let length = self.temp(RuntimeTy::Int);
        let elem_op = self.own_or_copy_place(Place::local(element));
        self.emit_array_call("push", into, vec![elem_op], length)?;
        let one = self.const_int_local(1);
        self.builder.assign(
            Place::local(start),
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::Int,
                left: PreOperand::copy(Place::local(start)),
                right: PreOperand::copy(Place::local(one)),
            },
        );
        self.builder.goto(test);
        self.builder.set_current_block(done);
        Ok(())
    }

    /// The run-time test that a value is of type `pat_tir_ty`, as a `match`
    /// arm `let v: T`, an `is T` test, a class pattern and a list pattern
    /// test it. A type carrying the enclosing function's type variables is
    /// tested whole against [`arm_test_template`], which reads each variable
    /// in the frame (a silent arm miss otherwise: a variable carried by name
    /// has no slot to resolve against). Any other type is tested in its
    /// run-time form ([`Self::emit_is_type_branch`]): a union member by
    /// member, a parametric arm by its tag when the match proves that
    /// enough, and otherwise against the template [`arm_test_template`]
    /// builds for it.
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
        let saved = std::mem::replace(&mut self.state.testing_caught_error, false);
        let tested =
            self.lower_pattern_test_with_catch_policy(scrutinee, pat_id, success, failure, false);
        self.state.testing_caught_error = saved;
        tested
    }

    /// For `let x: T` over `scrutinee`: `T` and the test for it, when that
    /// one test decides the pattern and `T` is a subtype of what `scrutinee`
    /// is declared. `None` for a `T` tested in steps (a union, member by
    /// member), by a tag alone, or not at all.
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
            .state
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

    /// Whether `scrutinee`'s declared type already says it is a `ty`, which
    /// leaves nothing to test: the checker's own subtype relation, where an
    /// error type, compatible with everything, proves nothing.
    fn declared_proves(&self, scrutinee: Local, ty: &RuntimeTy) -> bool {
        use baml_type::normalize::TypeContext;
        let declared = self.local_decl_ty(scrutinee);
        if self.state.testing_caught_error || matches!(declared, RuntimeTy::Never) {
            return false;
        }
        let (declared, ty) = (Tir2Ty::from(&declared), Tir2Ty::from(ty));
        !baml_type::contains_error(&declared)
            && !baml_type::contains_error(&ty)
            && self.hir_facts().is_subtype(&declared, &ty)
    }

    /// [`Self::lower_pattern_test`] of a part of the value under test, read
    /// into `part`. Binding the pattern's names reads it there again
    /// ([`Self::tested_part`]): the field or element itself may be another
    /// value by then.
    fn lower_part_test(
        &mut self,
        part: Local,
        pat_id: AstPatId,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        self.state
            .tested_pattern_values
            .insert(self.pat_metadata_key(pat_id), part);
        self.lower_pattern_test(part, pat_id, success, failure)
    }

    fn tested_part(
        &mut self,
        pat_id: AstPatId,
        read: impl FnOnce(&mut Self) -> Lowered<Local>,
    ) -> Lowered<Local> {
        match self
            .state
            .tested_pattern_values
            .get(&self.pat_metadata_key(pat_id))
        {
            Some(part) => Ok(*part),
            None => read(self),
        }
    }

    /// Catch wildcard filtering follows alternatives and binding wrappers of
    /// the caught value, but not patterns on its projected fields/elements.
    /// In particular, `PanicType | _` must still test its named alternative
    /// when the wildcard rejects a panic.
    fn lower_pattern_test_with_catch_policy(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        success: BlockId,
        failure: BlockId,
        wildcard_skips_panics: bool,
    ) -> Lowered<()> {
        let scrutinee =
            if self.state.atomic_pattern_test {
                let snapshot = self.checked_temp(self.local_decl_ty(scrutinee));
                let src_meta = self.builder.local_decl(scrutinee).meta.clone();
                let in_borrow_match =
                    self.state.match_scrutinee.as_ref().is_some_and(|ms| {
                        ms.ty_held_by(scrutinee).is_some() && !ms.scrutinee_is_own
                    });
                let in_mut_match =
                    self.state.match_scrutinee.as_ref().is_some_and(|ms| {
                        ms.ty_held_by(scrutinee).is_some() && ms.scrutinee_is_mut
                    });
                if matches!(
                    src_meta.kind,
                    LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                ) {
                    let is_mut = src_meta.kind == LocalKind::BorrowMut
                        || (src_meta.kind == LocalKind::Exclusive && src_meta.is_mut_binding);
                    self.builder.local_decl_mut(snapshot).meta.kind = if is_mut {
                        LocalKind::BorrowMut
                    } else {
                        LocalKind::Borrow
                    };
                    self.builder.local_decl_mut(snapshot).meta.is_mut_binding = is_mut;
                    if in_borrow_match {
                        self.builder
                            .local_decl_mut(snapshot)
                            .meta
                            .is_match_scrutinee = true;
                    }
                } else if in_borrow_match {
                    self.builder.local_decl_mut(snapshot).meta.kind = if in_mut_match {
                        LocalKind::BorrowMut
                    } else {
                        LocalKind::Borrow
                    };
                    self.builder.local_decl_mut(snapshot).meta.is_mut_binding = in_mut_match;
                    self.builder
                        .local_decl_mut(snapshot)
                        .meta
                        .is_match_scrutinee = true;
                }
                let scrut_op = self.read_place_operand(Place::Local(scrutinee));
                self.assign_operand(Place::local(snapshot), scrut_op);
                if let Some(match_scrutinee) = self.state.match_scrutinee.as_mut() {
                    match_scrutinee.record_copy(scrutinee, snapshot);
                }
                self.state
                    .tested_pattern_values
                    .insert(self.pat_metadata_key(pat_id), snapshot);
                snapshot
            } else {
                scrutinee
            };
        let pat = self.body.patterns[pat_id].clone();

        if let AstPattern::Bind {
            ownership: bind_own,
            subpat: Some(sp),
            ..
        }
        | AstPattern::Wildcard {
            ownership: bind_own,
            subpat: Some(sp),
            ..
        } = &pat
        {
            if let Some((ty, template)) = self.one_test_binding(scrutinee, *sp)? {
                let test = self.type_test(template)?;
                let bound = self.checked_temp(ty);
                let src_meta = self.builder.local_decl(scrutinee).meta.clone();
                let in_borrow_match =
                    self.state.match_scrutinee.as_ref().is_some_and(|ms| {
                        ms.ty_held_by(scrutinee).is_some() && !ms.scrutinee_is_own
                    });
                let in_mut_match =
                    self.state.match_scrutinee.as_ref().is_some_and(|ms| {
                        ms.ty_held_by(scrutinee).is_some() && ms.scrutinee_is_mut
                    });
                let is_borrow_bind = in_borrow_match
                    || matches!(
                        bind_own,
                        Some(
                            baml_compiler2_ast::BindingOwnership::Borrow
                                | baml_compiler2_ast::BindingOwnership::BorrowMut
                        )
                    );
                if matches!(
                    src_meta.kind,
                    LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                ) {
                    let is_mut = src_meta.kind == LocalKind::BorrowMut
                        || (src_meta.kind == LocalKind::Exclusive && src_meta.is_mut_binding);
                    self.builder.local_decl_mut(bound).meta.kind = if is_mut {
                        LocalKind::BorrowMut
                    } else {
                        LocalKind::Borrow
                    };
                    self.builder.local_decl_mut(bound).meta.is_mut_binding = is_mut;
                    if in_borrow_match {
                        self.builder.local_decl_mut(bound).meta.is_match_scrutinee = true;
                    }
                } else if is_borrow_bind {
                    let is_mut = if in_borrow_match {
                        in_mut_match
                    } else {
                        *bind_own == Some(baml_compiler2_ast::BindingOwnership::BorrowMut)
                    };
                    self.builder.local_decl_mut(bound).meta.kind = if is_mut {
                        LocalKind::BorrowMut
                    } else {
                        LocalKind::Borrow
                    };
                    self.builder.local_decl_mut(bound).meta.is_mut_binding = is_mut;
                    if in_borrow_match {
                        self.builder.local_decl_mut(bound).meta.is_match_scrutinee = true;
                    }
                }
                self.state
                    .tested_pattern_values
                    .insert(self.pat_metadata_key(*sp), bound);
                let scrut_op = self.read_place_operand(Place::Local(scrutinee));
                self.builder
                    .narrow_bind(scrut_op, test, bound, success, failure);
                return Ok(());
            }
            let saved = self.state.atomic_pattern_test;
            self.state.atomic_pattern_test = true;
            self.lower_pattern_test_with_catch_policy(
                scrutinee,
                *sp,
                success,
                failure,
                wildcard_skips_panics,
            )?;
            self.state.atomic_pattern_test = saved;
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
            AstPattern::Wildcard { .. } | AstPattern::Bind { .. } => {
                // A wildcard takes what reaches it. A bare `let e` (no
                // annotation — annotated binds carry the annotation as a
                // subpattern and recursed above) is likewise
                // IRREFUTABLE: arm dispatch is sequential, so the bind takes
                // whatever reaches it; its `pat_types` entry is exhaustiveness
                // bookkeeping, not a runtime dispatch condition. Emitting a
                // type test here is at best a tautology and at worst a
                // miscompile: a rigid generic (e.g. the `E` of a combinator's
                // `catch (e) { let e => … }`) is carried by name in
                // `convert_tir_ty_for_runtime`'s output, which a test cannot
                // resolve against the frame, so the catch arm could silently
                // rethrow. (Panic fall-through for catch arms is handled
                // separately by `emit_catch_wildcard_entry`.)
                self.emit_catch_wildcard_entry(scrutinee, wildcard_skips_panics, failure);
                self.builder.goto(success);
            }
            AstPattern::Type(ty_expr) => match &ty_expr.kind {
                AstTypeExprKind::Literal { value: lit, .. } => {
                    // A literal pattern is a membership test against a
                    // singleton type, not an arithmetic equality: it asks
                    // whether the value inhabits `{1}`, and `1`, `1.0` and `1n`
                    // are disjoint types (TYPE_SYSTEM.md "Concrete Types").
                    // Lowering it to
                    // `BinOp::Eq` answered a different question — the `==`
                    // operator widens across the numeric tower on purpose, so
                    // the arm fired for `1.0` and every opcode downstream of the
                    // narrowing then trusted an `int` it did not have (B-1073).
                    // Routing through the same `IsType` relation every other
                    // pattern kind uses keeps one definition of "matches".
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
            AstPattern::Tuple { elements, .. } => {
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
                ..
            } => {
                let array_success = self.builder.create_block();

                // The checker records the list members the pattern claims.
                // Where each is a list type, the elements are typed by them,
                // so the test is membership; where one may hold lists of any
                // element (`unknown`, a type parameter, an interface
                // existential), the pattern accepts any list and the test is
                // the list head alone - never membership in `unknown[]`,
                // which no `int[]` has.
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
                        self.state
                            .tested_pattern_values
                            .insert(self.pat_metadata_key(pat_id), list);
                        list
                    }
                    None => scrutinee,
                };
                // A rest sub-pattern needs a test-phase slice projection only
                // when it is refutable (e.g. a `: T` ascription link). Plain
                // bindings and `.._` match unconditionally; bindings get
                // their slice in the arm-binding phase instead, so testing
                // here would just copy the middle twice.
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
                    let scrut_is_owned =
                        self.builder.local_decl(scrutinee).meta.kind == LocalKind::Own;
                    if !scrut_is_owned {
                        self.builder.push_pre_stmt(
                            PreStmt::SurfaceError {
                                id: baml_compiler2_borrowck::DiagnosticId::BorrowNamedArrayRest,
                                message: format!(
                                    "cannot `{}` an array rest slice; use `..` or `{}`",
                                    baml_words::BORROW,
                                    baml_words::OWN,
                                ),
                            },
                            Some(BorrowLocation::Pat(rest_pat)),
                        );
                        self.builder.goto(failure);
                    } else {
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
        }
        Ok(())
    }

    fn is_irrefutable_catch_all(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Wildcard { subpat, .. } | AstPattern::Bind { subpat, .. } => match subpat {
                None => true,
                Some(sp) => self.is_irrefutable_catch_all(*sp),
            },
            AstPattern::Or(parts) => parts
                .iter()
                .any(|part| self.is_irrefutable_catch_all(*part)),
            AstPattern::Type(_)
            | AstPattern::Class { .. }
            | AstPattern::Array { .. }
            | AstPattern::Tuple { .. } => false,
        }
    }

    /// Whether `pat_id` takes every value and has nothing to test: `_`,
    /// `let x`, or a chain of bindings that ends in one of them. Unlike
    /// [`Self::is_irrefutable_catch_all`], no or-pattern: in a catch,
    /// `Panic | _` still tests its named alternative, because the wildcard
    /// lets panics pass.
    fn takes_value_untested(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Wildcard { subpat, .. } | AstPattern::Bind { subpat, .. } => {
                subpat.is_none_or(|subpat| self.takes_value_untested(subpat))
            }
            _ => false,
        }
    }

    fn bind_pattern_with_ownership(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        site: DefinitionSite,
        default_ownership: baml_compiler2_ast::BindingOwnership,
    ) -> Lowered<()> {
        let orig_scrutinee = self
            .state
            .match_scrutinee
            .as_ref()
            .and_then(|ms| ms.orig_for(scrutinee))
            .unwrap_or(scrutinee);
        let (bound_locals, discarded_places, moved_scrutinee_directly) =
            self.bind_pattern_with_ownership_parts(scrutinee, pat_id, site, default_ownership)?;
        self.commit_pattern_ownership(
            orig_scrutinee,
            scrutinee,
            pat_id,
            default_ownership,
            bound_locals,
            discarded_places,
            moved_scrutinee_directly,
        );
        Ok(())
    }

    fn bind_pattern_with_ownership_parts(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        site: DefinitionSite,
        default_ownership: baml_compiler2_ast::BindingOwnership,
    ) -> Lowered<(Vec<Local>, Vec<Place>, bool)> {
        let mut bound_locals = Vec::new();
        let mut discarded_places = Vec::new();
        let mut moved_scrutinee_directly = false;
        self.bind_pattern_parts_owned(
            scrutinee,
            pat_id,
            pat_id,
            site,
            PatternBindMode::Declare,
            default_ownership,
            &mut bound_locals,
            &mut discarded_places,
            &mut moved_scrutinee_directly,
        )?;
        self.check_pattern_ownership_surface(pat_id, default_ownership);
        Ok((bound_locals, discarded_places, moved_scrutinee_directly))
    }

    #[expect(clippy::too_many_arguments)]
    fn commit_pattern_ownership(
        &mut self,
        orig_scrutinee: Local,
        scrutinee: Local,
        pat_id: AstPatId,
        default_ownership: baml_compiler2_ast::BindingOwnership,
        bound_locals: Vec<Local>,
        discarded_places: Vec<Place>,
        moved_scrutinee_directly: bool,
    ) {
        if default_ownership != baml_compiler2_ast::BindingOwnership::Own
            || !self.pattern_moves_any_binding(pat_id, default_ownership)
        {
            return;
        }
        let orig_is_copy = self.builder.local_decl(orig_scrutinee).meta.is_copy;
        if orig_scrutinee == scrutinee && moved_scrutinee_directly {
            return;
        }
        if self.pattern_contains_structural(pat_id) && !moved_scrutinee_directly {
            let scrut_op = if orig_is_copy {
                PreOperand::copy(Place::Local(orig_scrutinee))
            } else {
                PreOperand::own(Place::Local(orig_scrutinee))
            };
            self.builder.push_pre_stmt(
                PreStmt::Destructure {
                    scrutinee: scrut_op,
                    bindings: bound_locals,
                    discarded_places,
                },
                Some(BorrowLocation::Pat(pat_id)),
            );
        } else if !orig_is_copy {
            let orig_ty = self.local_decl_ty(orig_scrutinee);
            let consumed = self.temp(orig_ty);
            self.builder.local_decl_mut(consumed).meta.may_drop = false;
            self.builder.assign(
                Place::local(consumed),
                Rvalue::Use(PreOperand::own(Place::Local(orig_scrutinee))),
            );
        }
    }

    fn check_pattern_ownership_surface(
        &mut self,
        pat_id: AstPatId,
        inherited: baml_compiler2_ast::BindingOwnership,
    ) {
        use baml_compiler2_ast::BindingOwnership;
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind {
                ownership,
                is_mut,
                subpat,
                ..
            } => {
                if is_mut && ownership.is_none() {
                    self.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::InvalidOwnershipMark,
                            message: format!(
                                "use `{} {}` instead of bare `{}` in patterns",
                                baml_words::BORROW,
                                baml_words::MUT,
                                baml_words::MUT,
                            ),
                        },
                        Some(BorrowLocation::Pat(pat_id)),
                    );
                }
                if ownership == Some(BindingOwnership::Let) {
                    self.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::LegacyLetInOwnershipMode,
                            message: format!(
                                "use `{}` or `{}` instead of `let` in ownership mode",
                                baml_words::OWN,
                                baml_words::BORROW,
                            ),
                        },
                        Some(BorrowLocation::Pat(pat_id)),
                    );
                }
                let eff = ownership.unwrap_or(if is_mut {
                    BindingOwnership::BorrowMut
                } else {
                    inherited
                });
                if let Some(sp) = subpat {
                    if self.pattern_binds_names(sp) {
                        if eff == BindingOwnership::Own {
                            let pat_is_copy = self
                                .tir_pat_type(pat_id)
                                .is_ok_and(|ty| is_copy_tir_type(self.db, ty));
                            if !pat_is_copy {
                                self.builder.push_pre_stmt(
                                    PreStmt::SurfaceError {
                                        id: baml_compiler2_borrowck::DiagnosticId::MoveOfPartialValue,
                                        message: format!(
                                            "cannot create a nested binding inside an `{}` binding",
                                            baml_words::OWN,
                                        ),
                                    },
                                    Some(BorrowLocation::Pat(sp)),
                                );
                            }
                        } else if eff == BindingOwnership::BorrowMut {
                            self.builder.push_pre_stmt(
                                PreStmt::SurfaceError {
                                    id: baml_compiler2_borrowck::DiagnosticId::WriteOfBorrowedValue,
                                    message: format!(
                                        "cannot bind an inner alias inside a `{} {}` binding",
                                        baml_words::BORROW,
                                        baml_words::MUT,
                                    ),
                                },
                                Some(BorrowLocation::Pat(sp)),
                            );
                        }
                    }
                    self.check_pattern_ownership_surface(sp, eff);
                }
            }
            AstPattern::Class {
                ownership, fields, ..
            } => {
                let eff = ownership.unwrap_or(inherited);
                for f in fields {
                    if f.is_mut {
                        self.builder.push_pre_stmt(
                            PreStmt::SurfaceError {
                                id: baml_compiler2_borrowck::DiagnosticId::InvalidOwnershipMark,
                                message: format!(
                                    "use `{} {}` instead of bare `{}` in patterns",
                                    baml_words::BORROW,
                                    baml_words::MUT,
                                    baml_words::MUT,
                                ),
                            },
                            Some(BorrowLocation::Pat(f.pat)),
                        );
                    }
                    self.check_pattern_ownership_surface(f.pat, eff);
                }
            }
            AstPattern::Tuple {
                ownership,
                elements,
            } => {
                let eff = ownership.unwrap_or(inherited);
                for e in elements {
                    self.check_pattern_ownership_surface(e, eff);
                }
            }
            AstPattern::Array {
                ownership,
                prefix,
                rest,
                suffix,
                ..
            } => {
                let eff = ownership.unwrap_or(inherited);
                for e in prefix {
                    self.check_pattern_ownership_surface(e, eff);
                }
                if let Some(r) = rest
                    && let Some(rp) = r.pat
                {
                    self.check_pattern_ownership_surface(rp, eff);
                }
                for e in suffix {
                    self.check_pattern_ownership_surface(e, eff);
                }
            }
            AstPattern::Or(parts) => {
                for p in parts {
                    self.check_pattern_ownership_surface(p, inherited);
                }
            }
            AstPattern::Wildcard {
                ownership,
                subpat: Some(sp),
            } => {
                let eff = ownership.unwrap_or(inherited);
                self.check_pattern_ownership_surface(sp, eff);
            }
            _ => {}
        }
    }

    fn pattern_moves_any_binding(
        &self,
        pat_id: AstPatId,
        inherited: baml_compiler2_ast::BindingOwnership,
    ) -> bool {
        use baml_compiler2_ast::BindingOwnership;
        match &self.body.patterns[pat_id] {
            AstPattern::Bind {
                ownership,
                is_mut,
                subpat,
                ..
            } => {
                let eff = ownership.unwrap_or(if *is_mut {
                    BindingOwnership::BorrowMut
                } else {
                    inherited
                });
                if matches!(eff, BindingOwnership::Own | BindingOwnership::Let) {
                    true
                } else {
                    subpat.is_some_and(|s| self.pattern_moves_any_binding(s, eff))
                }
            }
            AstPattern::Class {
                ownership, fields, ..
            } => {
                let eff = ownership.unwrap_or(inherited);
                fields
                    .iter()
                    .any(|f| !f.is_mut && self.pattern_moves_any_binding(f.pat, eff))
            }
            AstPattern::Tuple {
                ownership,
                elements,
            } => {
                let eff = ownership.unwrap_or(inherited);
                elements
                    .iter()
                    .any(|&e| self.pattern_moves_any_binding(e, eff))
            }
            AstPattern::Array {
                ownership,
                prefix,
                rest,
                suffix,
                ..
            } => {
                let eff = ownership.unwrap_or(inherited);
                prefix
                    .iter()
                    .any(|&e| self.pattern_moves_any_binding(e, eff))
                    || suffix
                        .iter()
                        .any(|&e| self.pattern_moves_any_binding(e, eff))
                    || rest
                        .as_ref()
                        .and_then(|r| r.pat)
                        .is_some_and(|rp| self.pattern_moves_any_binding(rp, eff))
            }
            AstPattern::Or(parts) => parts
                .iter()
                .any(|&p| self.pattern_moves_any_binding(p, inherited)),
            _ => false,
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn bind_pattern_parts_owned(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
        mode: PatternBindMode,
        default_ownership: baml_compiler2_ast::BindingOwnership,
        bound_locals: &mut Vec<Local>,
        discarded_places: &mut Vec<Place>,
        moved_scrutinee_directly: &mut bool,
    ) -> Lowered<()> {
        let scrutinee = self
            .state
            .tested_pattern_values
            .get(&self.pat_metadata_key(pat_id))
            .copied()
            .unwrap_or(scrutinee);
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind {
                name,
                ownership,
                is_mut,
                subpat,
            } => {
                let eff_ownership = ownership.unwrap_or(if is_mut {
                    baml_compiler2_ast::BindingOwnership::BorrowMut
                } else {
                    default_ownership
                });
                let local_kind = match eff_ownership {
                    baml_compiler2_ast::BindingOwnership::Own
                    | baml_compiler2_ast::BindingOwnership::Let
                    | baml_compiler2_ast::BindingOwnership::Const => LocalKind::Own,
                    baml_compiler2_ast::BindingOwnership::BorrowMut => LocalKind::BorrowMut,
                    baml_compiler2_ast::BindingOwnership::Borrow => LocalKind::Borrow,
                };
                let bound_scrutinee = subpat
                    .and_then(|subpat| {
                        self.state
                            .tested_pattern_values
                            .get(&self.pat_metadata_key(subpat))
                            .copied()
                    })
                    .unwrap_or(scrutinee);
                let local = match mode {
                    PatternBindMode::Declare => {
                        let ty = self.pat_ty(pat_id)?;
                        let pat_tir = self.tir_pat_type(pat_id).ok().cloned();
                        self.declare_binding_with_kind(
                            root,
                            site,
                            &name,
                            ty,
                            pat_tir,
                            local_kind,
                        )?
                    }
                    PatternBindMode::Assign => self
                        .binding_id_for_pattern_site_name(root, site, &name)
                        .and_then(|binding_id| self.state.binding_locals.get(&binding_id).copied())
                        .unwrap_or_else(|| {
                            unreachable!(
                                "or-pattern binding `{name}` was not declared ahead of its alternatives"
                            )
                        }),
                };
                bound_locals.push(local);
                let value = self.value_place(local);
                let scrut_is_copy = self.builder.local_decl(bound_scrutinee).meta.is_copy;
                let access_mode = match local_kind {
                    LocalKind::Own => {
                        if scrut_is_copy {
                            AccessMode::Copy
                        } else {
                            let pat_is_copy = self
                                .tir_pat_type(pat_id)
                                .is_ok_and(|tir| is_copy_tir_type(self.db, tir));
                            if pat_is_copy {
                                AccessMode::Borrow
                            } else {
                                AccessMode::Own
                            }
                        }
                    }
                    LocalKind::BorrowMut => AccessMode::BorrowMut,
                    LocalKind::Borrow | LocalKind::Exclusive => {
                        if scrut_is_copy {
                            AccessMode::Copy
                        } else {
                            AccessMode::Borrow
                        }
                    }
                };
                self.assign_place_with_mode(value, Place::Local(bound_scrutinee), access_mode);
                if pat_id == root && bound_scrutinee == scrutinee && access_mode == AccessMode::Own
                {
                    *moved_scrutinee_directly = true;
                }
                if matches!(local_kind, LocalKind::Borrow | LocalKind::BorrowMut) {
                    self.builder.push_pre_stmt(
                        PreStmt::BeginBorrow {
                            dest: local,
                            sources: vec![PreOperand::place_with_mode(
                                access_mode,
                                Place::Local(bound_scrutinee),
                            )],
                            is_mut: local_kind == LocalKind::BorrowMut,
                            is_lends_result: false,
                        },
                        Some(BorrowLocation::Pat(pat_id)),
                    );
                }
                if let Some(sp) = subpat
                    && (access_mode != AccessMode::Own || self.pattern_binds_names(sp))
                {
                    self.bind_pattern_parts_owned(
                        bound_scrutinee,
                        sp,
                        root,
                        site,
                        mode,
                        eff_ownership,
                        bound_locals,
                        discarded_places,
                        moved_scrutinee_directly,
                    )?;
                }
            }
            AstPattern::Or(parts) => {
                if mode == PatternBindMode::Declare {
                    let mut bindings = Vec::new();
                    self.collect_pattern_bindings(pat_id, &mut bindings);
                    if bindings.is_empty() {
                        return Ok(());
                    }
                    self.declare_or_pattern_bindings(pat_id, root, site, default_ownership)?;
                }
                let failure = self.builder.create_block();
                self.lower_or_pattern_assign_existing(
                    scrutinee,
                    &parts,
                    root,
                    site,
                    default_ownership,
                    failure,
                )?;
                let matched = self.builder.current_block();
                self.builder.set_current_block(failure);
                self.throw_no_arm_matched();
                self.builder.set_current_block(matched);
            }
            AstPattern::Class {
                ownership, fields, ..
            } => {
                let eff_own = ownership.unwrap_or(default_ownership);
                let mut bound_field_names: FxHashSet<Name> = FxHashSet::default();
                for f in fields {
                    bound_field_names.insert(f.field.clone());
                    let field_local = self.tested_part(f.pat, |this| {
                        this.project_class_pattern_field(scrutinee, pat_id, f.pat, &f.field)
                    })?;
                    self.bind_pattern_parts_owned(
                        field_local,
                        f.pat,
                        root,
                        site,
                        mode,
                        eff_own,
                        bound_locals,
                        discarded_places,
                        moved_scrutinee_directly,
                    )?;
                }
                if eff_own == baml_compiler2_ast::BindingOwnership::Own {
                    let scrut_ty = self.local_decl_ty(scrutinee);
                    if let RuntimeTy::Class(head, _) = &scrut_ty
                        && let Ok(cls) = self.class_ref_of(head)
                    {
                        for (idx, (fname, _)) in
                            layout::class_fields(self.db, cls).iter().enumerate()
                        {
                            if !bound_field_names.contains(fname) {
                                discarded_places.push(Place::Field {
                                    base: Box::new(Place::Local(scrutinee)),
                                    field: idx,
                                });
                            }
                        }
                    }
                }
            }
            AstPattern::Tuple {
                ownership,
                elements,
                ..
            } => {
                let eff_own = ownership.unwrap_or(default_ownership);
                let arity = elements.len();
                for (idx, elem_pat) in elements.into_iter().enumerate() {
                    if !self.pattern_binds_names(elem_pat) {
                        if eff_own == baml_compiler2_ast::BindingOwnership::Own {
                            discarded_places.push(Place::Field {
                                base: Box::new(Place::Local(scrutinee)),
                                field: idx,
                            });
                        }
                        continue;
                    }
                    let elem_local = self.tested_part(elem_pat, |this| {
                        this.project_tuple_pattern_element(scrutinee, elem_pat, idx, arity)
                    })?;
                    self.bind_pattern_parts_owned(
                        elem_local,
                        elem_pat,
                        root,
                        site,
                        mode,
                        eff_own,
                        bound_locals,
                        discarded_places,
                        moved_scrutinee_directly,
                    )?;
                }
            }
            AstPattern::Array {
                ownership,
                prefix,
                rest,
                suffix,
                ..
            } => {
                let eff_own = ownership.unwrap_or(default_ownership);
                for (idx, elem_pat) in prefix.iter().copied().enumerate() {
                    let elem_local = self.tested_part(elem_pat, |this| {
                        this.project_array_pattern_element_from_start(scrutinee, elem_pat, idx)
                    })?;
                    self.bind_pattern_parts_owned(
                        elem_local,
                        elem_pat,
                        root,
                        site,
                        mode,
                        eff_own,
                        bound_locals,
                        discarded_places,
                        moved_scrutinee_directly,
                    )?;
                }
                if let Some(rest) = rest {
                    if let Some(rest_pat) = rest.pat
                        && self.pattern_binds_names(rest_pat)
                    {
                        let rest_local = self.tested_part(rest_pat, |this| {
                            this.project_array_pattern_rest(
                                scrutinee,
                                rest_pat,
                                prefix.len(),
                                suffix.len(),
                            )
                        })?;
                        self.bind_pattern_parts_owned(
                            rest_local,
                            rest_pat,
                            root,
                            site,
                            mode,
                            eff_own,
                            bound_locals,
                            discarded_places,
                            moved_scrutinee_directly,
                        )?;
                    } else if eff_own == baml_compiler2_ast::BindingOwnership::Own {
                        let rest_ty = self.local_decl_ty(scrutinee);
                        let rest_discard = self.project_array_pattern_rest_ty(
                            scrutinee,
                            rest_ty,
                            prefix.len(),
                            suffix.len(),
                        )?;
                        discarded_places.push(Place::Local(rest_discard));
                    }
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
                    self.bind_pattern_parts_owned(
                        elem_local,
                        elem_pat,
                        root,
                        site,
                        mode,
                        eff_own,
                        bound_locals,
                        discarded_places,
                        moved_scrutinee_directly,
                    )?;
                }
            }
            AstPattern::Wildcard { subpat, .. } => {
                if let Some(sp) = subpat {
                    let bound_scrutinee = self
                        .state
                        .tested_pattern_values
                        .get(&self.pat_metadata_key(sp))
                        .copied()
                        .unwrap_or(scrutinee);
                    self.bind_pattern_parts_owned(
                        bound_scrutinee,
                        sp,
                        root,
                        site,
                        mode,
                        default_ownership,
                        bound_locals,
                        discarded_places,
                        moved_scrutinee_directly,
                    )?;
                } else if default_ownership == baml_compiler2_ast::BindingOwnership::Own {
                    discarded_places.push(Place::Local(scrutinee));
                }
            }
            AstPattern::Type(_) => {}
        }
        Ok(())
    }

    fn collect_pattern_bindings(&self, pat_id: AstPatId, out: &mut Vec<(Name, AstPatId)>) {
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind { name, subpat, .. } => {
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
                ..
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
            AstPattern::Tuple { elements, .. } => {
                for part in elements {
                    self.collect_pattern_bindings(part, out);
                }
            }
            AstPattern::Wildcard { subpat, .. } => {
                if let Some(sp) = subpat {
                    self.collect_pattern_bindings(sp, out);
                }
            }
            AstPattern::Type(_) => {}
        }
    }

    fn pattern_binds_names(&self, pat_id: AstPatId) -> bool {
        let mut bindings = Vec::new();
        self.collect_pattern_bindings(pat_id, &mut bindings);
        !bindings.is_empty()
    }

    /// The type of the element `elem_pat` matches, read out of a container
    /// whose declared type says it holds `held`. Where it does not say, a
    /// pattern that takes any value has the element's own type, and one that
    /// tests it says only what the value is once the test passed: until then
    /// the element is `unknown`.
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
        let field_place = Place::Field {
            base: Box::new(tuple),
            field: index,
        };
        let field_op = self.read_place_operand(field_place);
        self.assign_operand(Place::local(elem_local), field_op);
        Ok(elem_local)
    }

    fn declare_or_pattern_bindings(
        &mut self,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
        default_ownership: baml_compiler2_ast::BindingOwnership,
    ) -> Lowered<()> {
        let mut bindings = Vec::new();
        self.collect_pattern_bindings(pat_id, &mut bindings);
        for (name, bind_pat) in bindings {
            let ty = self.pat_ty(bind_pat)?;
            let pat_tir = self.tir_pat_type(bind_pat).ok().cloned();
            let eff_ownership = match &self.body.patterns[bind_pat] {
                AstPattern::Bind {
                    ownership, is_mut, ..
                } => ownership.unwrap_or(if *is_mut {
                    baml_compiler2_ast::BindingOwnership::BorrowMut
                } else {
                    default_ownership
                }),
                _ => default_ownership,
            };
            let local_kind = match eff_ownership {
                baml_compiler2_ast::BindingOwnership::Own
                | baml_compiler2_ast::BindingOwnership::Let
                | baml_compiler2_ast::BindingOwnership::Const => LocalKind::Own,
                baml_compiler2_ast::BindingOwnership::BorrowMut => LocalKind::BorrowMut,
                baml_compiler2_ast::BindingOwnership::Borrow => LocalKind::Borrow,
            };
            self.declare_binding_with_kind(root, site, &name, ty, pat_tir, local_kind)?;
        }
        Ok(())
    }

    /// Find the first alternative that takes `scrutinee`, assign it to the
    /// names [`Self::declare_or_pattern_bindings`] declared, and go on in one
    /// block whichever it was. When none does, branch to `failure`.
    fn lower_or_pattern_assign_existing(
        &mut self,
        scrutinee: Local,
        parts: &[AstPatId],
        root: AstPatId,
        site: DefinitionSite,
        default_ownership: baml_compiler2_ast::BindingOwnership,
        failure: BlockId,
    ) -> Lowered<()> {
        let join = self.builder.create_block();

        for (idx, part) in parts.iter().copied().enumerate() {
            let body = self.builder.create_block();
            let next = if idx + 1 == parts.len() {
                failure
            } else {
                self.builder.create_block()
            };
            self.lower_pattern_test(scrutinee, part, body, next)?;

            self.builder.set_current_block(body);
            let mut bound_locals = Vec::new();
            let mut discarded_places = Vec::new();
            let mut moved_scrutinee_directly = false;
            self.bind_pattern_parts_owned(
                scrutinee,
                part,
                root,
                site,
                PatternBindMode::Assign,
                default_ownership,
                &mut bound_locals,
                &mut discarded_places,
                &mut moved_scrutinee_directly,
            )?;
            if !self.builder.is_current_terminated() {
                self.builder.goto(join);
            }

            if idx + 1 < parts.len() {
                self.builder.set_current_block(next);
            }
        }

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
        // A generic-interface pattern (`Slot<int>`, or one nested in a union /
        // optional like `Slot<int> | Slot<string>`) cannot be discriminated by a
        // flat type-tag switch: every instantiation shares the bare interface's
        // implementor tags, so arms would collide and the first would wrongly
        // capture all of them. Disqualify the switch (recursively) so the
        // match-chain runtime test — which filters implementors by the specific
        // instantiation — is used instead.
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

    /// [`Self::ty_to_type_tags`], additionally requiring every flattened member
    /// of `ty` to be *tag-sufficient* for a switch keyed on those tags (see
    /// [`switch_member_tag_sufficient`]): a coarse tag may only key a jump-table
    /// arm when it cannot conflate values the scrutinee admits onto the wrong
    /// arm — `int[]` and `string[]` share the LIST tag, `Foo<int>` and
    /// `Foo<string>` share `Foo`'s tag, and the tag dedup would silently drop
    /// the second arm. An insufficient member disqualifies the pattern
    /// (→ `None`), which makes `try_lower_as_switch` fall back to the precise
    /// sequential chain.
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
        expr_id: AstExprId,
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
        // What lands is what the base can throw, and the type of each arm
        // that what it throws does not already cover: an arm's binding is a
        // narrowing of the landing only when the landing's declared type
        // includes the arm's, and the checker lets an arm name types the
        // base cannot throw (`let s: string` over a base that throws only
        // `int`). The thrown type covers an arm when either is the other's
        // subtype or some member of the thrown union is the arm's subtype.
        // An added type may name values that never arrive (or can, through
        // a class implementing two interfaces); a wider landing is still
        // true of every value that does.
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

        // Every landing receives the caught error's context, bound or not: a
        // rethrow from an arm carries it, and a throw during an arm takes it
        // as its cause.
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
        let _ = expr_id;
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
            let saved = std::mem::replace(&mut self.state.testing_caught_error, true);
            let tested = self.lower_pattern_test_with_catch_policy(
                error_local,
                arm.pattern,
                body_block,
                bb_arm_next,
                skips_panics,
            );
            self.state.testing_caught_error = saved;
            tested?;
            self.builder.set_current_block(bb_arm_next);
        }

        if !self.builder.is_current_terminated() {
            let err_op = self.read_place_operand(Place::Local(error_local));
            self.builder.rethrow(err_op, context_local);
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

    /// The type a catch's landing local is declared: every error the checker
    /// says reaches the handler (the type it gives the clause binding), and
    /// every panic, which reaches a handler at run time whatever the `throws`
    /// contracts say.
    fn catch_landing_ty(&self, binding: AstPatId) -> Lowered<RuntimeTy> {
        let mut members = vec![self.pat_ty(binding)?];
        if let Some(panic) = DeclName::of_lang_item(self.lang(), baml_base::PANIC_INTERFACE) {
            members.push(RuntimeTy::Interface(panic, Box::new([]), Box::new([])));
        }
        Ok(crate::ir::union_of(self.hir_facts(), members))
    }

    /// Create a catch clause's bindings on entry to the arm `pattern` heads,
    /// and register the locals a `throw` of the caught error rethrows from.
    /// Returns the mark to truncate [`Self::catch_rethrow_locals`] to after
    /// the arm.
    ///
    /// The runtime wrote the caught error into `error_local` and its context
    /// into `context_local`. In the arm, `e` is the caught error at the type
    /// the arm's pattern matched, so it is a local of that type copied from
    /// the landing, unless the landing is declared that type already and
    /// nothing captures `e`; a captured binding always gets a celled local of
    /// its own.
    fn enter_catch_arm(
        &mut self,
        error_local: Local,
        context_local: Local,
        bindings: CatchBindings,
        pattern: AstPatId,
    ) -> Lowered<usize> {
        let mark = self.state.catch_rethrow_locals.len();
        let arm_ty = Some(self.pat_ty(pattern)?)
            .filter(|ty| !matches!(ty, RuntimeTy::Unknown | RuntimeTy::Never))
            .map(|ty| {
                let landing = self.local_decl_ty(error_local);
                contract::meet(self.hir_facts(), &landing, &ty).unwrap_or(ty)
            });
        let error_copy = self.install_catch_binding(bindings.error, error_local, arm_ty)?;
        self.install_catch_binding(bindings.stack_trace, context_local, None)?;
        self.state
            .catch_rethrow_locals
            .push((error_local, context_local));
        self.state
            .catch_rethrow_locals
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
        let arm_cleanup_depth = self.state.active_cleanups.len();
        self.state.scope_depth += 1;
        let rethrow_mark = self.enter_switch_arm(otherwise, pattern)?;
        let site = DefinitionSite::PatternBinding(pattern);
        let arm_ownership = if matches!(otherwise, SwitchOtherwise::Match { .. })
            && !self
                .state
                .match_scrutinee
                .as_ref()
                .is_some_and(|ms| ms.scrutinee_is_own)
        {
            baml_compiler2_ast::BindingOwnership::Borrow
        } else {
            baml_compiler2_ast::BindingOwnership::Own
        };
        self.bind_pattern_with_ownership(scrutinee, pattern, site, arm_ownership)?;
        let branch_mode = if self.state.expecting_view {
            AccessMode::Borrow
        } else {
            AccessMode::Own
        };
        self.lower_expr_with_mode(body, dest, branch_mode)?;
        self.pop_pre_cleanups_to_depth(arm_cleanup_depth);
        self.state.scope_depth -= 1;
        self.state.catch_rethrow_locals.truncate(rethrow_mark);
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
            SwitchOtherwise::Match { .. } => Ok(self.state.catch_rethrow_locals.len()),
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

    /// Enter a catch arm that may not receive panics: when `skips_panics`, a
    /// caught panic branches to `panic_target` and the current block becomes
    /// the arm's (non-panic) entry. A wildcard arm of a clause that does not
    /// trap panics is the only arm needing this test — every other arm's
    /// pattern test already decides panics by type — so one coarse tag
    /// test is all an error pays for, and the same dispatch serves `catch`,
    /// `catch_all`, and `catch_all_panics`.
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

/// The run-time type of global `binding`: its value type
/// ([`global_value_type`](baml_compiler2_hir_ty::globals::global_value_type))
/// converted as lowering converts every type, aliases expanded. What its
/// initializer's `_0` is declared, what `$init` stores, and what the
/// verifier's `initializer-type` rule compares against. `null` for a global
/// without an initializer; `None` when the checker recorded no type, an
/// internal error.
pub fn global_runtime_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Option<RuntimeTy> {
    if let_body(db, binding).is_none() {
        return Some(RuntimeTy::Null);
    }
    let value = baml_compiler2_hir_ty::globals::global_value_type(db, binding)?;
    let root = file_package(db, binding.file(db)).root;
    let facts = baml_compiler2_hir_ty::facts::Facts::new(db, root);
    let normalized = baml_type::normalize::normalize(&value, &facts);
    Some(RuntimeLowering::of(db, root).convert(&erase_slotless_effect_params(&normalized)))
}

/// Stage 1 entrypoint for `check_body_borrows` / `check_body_pre_mir`: lowers any
/// `BodyOwnerId` into `(MirBody<PreMir>, PreMirMeta)` using a lightweight body-local
/// `ModuleInterner`, tolerating TIR errors cleanly without panicking.
pub(crate) fn build_pre_mir_for_owner<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interner: &mut ModuleInterner<'db>,
    owner: BodyOwnerId<'db>,
) -> Option<(MirBody<PreMir>, PreMirMeta)> {
    let tables = crate::inference_provider::InferenceTables::for_borrow_check(db, owner);
    let dummy_func_id = FuncId::new(0);
    match owner {
        BodyOwnerId::Function(func_loc) => {
            let FunctionBody::Expr(expr_body) =
                baml_compiler2_hir::body::function_body(db, func_loc)
            else {
                return None;
            };
            let mut ctx = LoweringContext::new(
                db,
                interner,
                dummy_func_id,
                owner,
                tables,
                expr_body,
                crate::OptLevel::Zero,
                true,
            );
            ctx.build_pre_mir_function().ok()
        }
        BodyOwnerId::ParameterDefaults(func_loc) => {
            let parameter_defaults =
                baml_compiler2_hir::signature::function_parameter_defaults(db, func_loc);
            let func_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
            if (0..func_data.params.len()).all(|i| parameter_defaults.param_default(i).is_none()) {
                return None;
            }
            let signature = baml_compiler2_hir_ty::lower::function_signature(db, func_loc);
            let defaults_body = &parameter_defaults.defaults.exprs;
            let mut ctx = LoweringContext::new(
                db,
                interner,
                dummy_func_id,
                owner,
                tables,
                defaults_body,
                crate::OptLevel::Zero,
                true,
            );
            ctx.state.current_metadata_scope =
                MetadataScope::ParameterDefault(ctx.state.current_scope);
            let ret = ctx.declare_local(Some(Name::new("_0")), RuntimeTy::Null);
            ctx.open_body();
            for (idx, param) in signature.params.iter().enumerate() {
                let Some(default_ref) = parameter_defaults.param_default(idx) else {
                    continue;
                };
                let p_ty = ctx.convert_tir_ty_for_runtime(&param.ty);
                let tmp = ctx.checked_temp(p_ty);
                ctx.lower_expr_with_mode(default_ref.expr(), Place::local(tmp), AccessMode::Own)
                    .ok()?;
            }
            ctx.assign_constant(Place::local(ret), Constant::Null);
            ctx.close_body(ctx.state.current_scope, None);
            let pre_body = ctx.take_builder().build_body();
            let meta = std::mem::replace(&mut ctx.meta, PreMirMeta::new(String::new()));
            Some((pre_body, meta))
        }
        BodyOwnerId::Let(let_loc) => {
            let expr_body = let_body(db, let_loc)?;
            let mut ctx = LoweringContext::new(
                db,
                interner,
                dummy_func_id,
                owner,
                tables,
                expr_body,
                crate::OptLevel::Zero,
                true,
            );
            ctx.lower_let_body_inner().ok()
        }
        BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) | BodyOwnerId::FunctionTags(_) => {
            let expr_body = baml_compiler2_hir::body::body(db, owner)?;
            let mut ctx = LoweringContext::new(
                db,
                interner,
                dummy_func_id,
                owner,
                tables,
                expr_body,
                crate::OptLevel::Zero,
                true,
            );
            let ret = ctx.declare_local(Some(Name::new("_0")), RuntimeTy::Null);
            ctx.open_body();
            if let Some(root) = ctx.body.root_expr {
                ctx.lower_expr(root, Place::local(ret)).ok()?;
            } else {
                ctx.assign_constant(Place::local(ret), Constant::Null);
            }
            ctx.close_body(ctx.state.current_scope, None);
            let pre_body = ctx.take_builder().build_body();
            let meta = std::mem::replace(&mut ctx.meta, PreMirMeta::new(String::new()));
            Some((pre_body, meta))
        }
    }
}

/// Shared Stage 2 + Stage 3 runner: borrow-checks `pre_body` (failing compilation if
/// any ownership/borrow diagnostics exist) and elaborates `CheckedPreMir` into
/// `(MirBody<RuntimeMir>, Vec<MirFunction>)` with ZERO `&ExprBody`.
#[expect(clippy::too_many_arguments)]
fn check_and_elaborate_pre_mir<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    file: baml_base::SourceFile,
    owner: BodyOwnerId<'db>,
    callee: &InlineCallee,
    pre_body: MirBody<PreMir>,
    meta: PreMirMeta,
    opt: crate::OptLevel,
) -> Result<(MirFunctionBody, Vec<MirFunction>), MirInternalError> {
    let root = file.source_root(db);
    let (checked, diagnostics) =
        crate::borrow_ctx::run_borrow_check_on_pre_mir(db, root, pre_body, &meta);
    if !diagnostics.is_empty() {
        let rendered: Vec<String> = diagnostics
            .iter()
            .map(|d| format!("[{:?}] {}", d.id, d.message))
            .collect();
        return Err(MirInternalError {
            message: format!(
                "borrow check failed in `{}`:\n{}",
                meta.fn_name,
                rendered.join("\n")
            ),
            span: meta.body_span.and_then(|s| interner.resolve_span(s)),
        });
    }
    let source_map = baml_compiler2_hir::body::body_source_map(db, owner);
    let enclosing_function = match owner {
        BodyOwnerId::Function(f) | BodyOwnerId::ParameterDefaults(f) => Some(f),
        _ => None,
    };
    let enclosing_generic_params = crate::dispatch::frame_params(db, enclosing_function);
    let mut elab_ctx = crate::elaborate::ElaborateCtx {
        db,
        interner,
        file,
        owner,
        source_map,
        enclosing_function,
        enclosing_generic_params,
        opt,
        meta,
        lambdas_out: Vec::new(),
        callee: callee.clone(),
        owned_capture_flags: FxHashMap::default(),
    };
    let rt_body = crate::elaborate::elaborate_drops(checked, &mut elab_ctx)?;
    Ok((rt_body, elab_ctx.lambdas_out))
}

/// A global's initializer lowered directly into `interner`: no parameters,
/// `_0` declared the global's value type, its lambdas as children. A global
/// without an initializer returns `null`.
///
/// An initializer is never inlined into anything, and scalar replacement
/// does not run on it.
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

/// A package's `$init` lowered directly into `interner`: calls each global's
/// initializer in the checker's order and stores its result into the global.
///
/// The only body that stores a global, and it reads none; it is built as it
/// stands, never optimized or inlined.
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
            maybe_omitted: false,
            meta: (),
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

/// Synthesize a 0-arg pure thunk invoking `<TagClass>.<PosTag>.build_tag(args...)`
/// using standard expression lowering (`LoweringContext::lower_to_operand`) for
/// compile-time constant arguments (and `Constant::OmittedArg` for omitted
/// defaulted parameters).
pub(crate) fn lower_tag_thunk_direct<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    func_id: FuncId,
    tag: &baml_compiler2_hir_ty::tags::ResolvedTag<'db>,
    opt: crate::OptLevel,
) -> Result<MirFunction, MirInternalError> {
    let expr_body = baml_compiler2_hir::body::body(db, tag.owner)
        .unwrap_or_else(|| unreachable!("a declaration's tags have an arena"));
    let tables = crate::inference_provider::InferenceTables::for_tag_owner(db, tag.owner)?;
    let file = tag.owner.file(db);
    let callee = InlineCallee::Func(func_id);
    let (pre_body, meta, display_return_type) = {
        let mut ctx = LoweringContext::new(
            db, interner, func_id, tag.owner, tables, expr_body, opt, false,
        );
        let (pre_body, meta) = ctx.lower_tag_thunk_inner(tag)?;
        let display_return_type = Tir2Ty::Class(tag.tag_class.clone(), Box::new([]))
            .render_with(&ctx.display_viewpoint());
        (pre_body, meta, display_return_type)
    };
    let (mut body, lambdas) =
        check_and_elaborate_pre_mir(db, interner, file, tag.owner, &callee, pre_body, meta, opt)?;
    optimize::optimize_function_body(interner, &mut body, opt, file);
    let return_type = interner.intern_template(&baml_type::TyTemplate::Class(
        tag.tag_class.clone(),
        Box::new([]),
    ));
    let signature = Some(crate::ir::RuntimeSignature {
        docstring: None,
        display_type_params: Vec::new(),
        type_param_names: Vec::new(),
        generic_param_bounds: Vec::new(),
        display_param_types: Vec::new(),
        display_return_type,
        param_names: Vec::new(),
        param_has_default: Vec::new(),
        param_ownership: Vec::new(),
        closure_kind: baml_type::ClosureKind::Shared,
        has_lends: false,
        param_types: Vec::new(),
        return_type,
        throws_type: baml_bcu::mir::TyTemplate::Never,
    });

    let function = MirFunction {
        origin: baml_bcu::mir::FunctionOrigin::Internal,
        trace_passthrough: true,
        lambdas,
        signature,
        ..crate::builder::bare_function(
            0,
            None,
            MirFunctionKind::Bytecode(body),
            baml_type::CallLayout::default(),
        )
    };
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
    Store(PreOperand),
}

fn plain_tys(tys: &[RuntimeTy]) -> Vec<Tir2Ty> {
    tys.iter().map(|ty| ty.as_ty().clone()).collect()
}

/// `body` with the qualifiers dropped from every path that starts with a value
/// declared outside any body: `root.ns.x.rest` becomes `x.rest`, and
/// `Side.Left.rest` becomes `Left.rest`.
///
/// The checker resolved those paths (`InferenceResult::path_resolutions`) and
/// recorded their members after the base, exactly as for a path that starts
/// with a variable; with the qualifiers dropped, every lowering road — field
/// chains, method receivers, bound methods, calls, stores — reads the
/// checker's tables by the same keys. What the name that is left stands for
/// is read from the recorded base (`tir_declared_base`), so a road that goes
/// by a segment's spelling has to rule a declared base out first. Expression
/// ids, spans, and every other node are unchanged.
fn with_bare_value_bases<'a>(
    mut body: Cow<'a, AstExprBody>,
    tables: &crate::inference_provider::InferenceResult<'_>,
) -> Cow<'a, AstExprBody> {
    for (&expr, resolved) in &tables.path_resolutions {
        let base_segments = resolved.base.written_segments();
        if base_segments > 1
            && let AstExpr::Path(path) = &body.exprs[expr]
            && path.len() >= base_segments
        {
            let bare = path[base_segments - 1..].to_vec();
            let bare = match path.origin() {
                baml_base::PathOrigin::Written => baml_base::Path::new(bare),
                baml_base::PathOrigin::Compiler => baml_base::Path::compiler_item(bare),
            };
            body.to_mut().exprs[expr] = AstExpr::Path(bare);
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
    let Some(expr_body) = let_body(db, let_loc) else {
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
                maybe_omitted: false,
                checked_unknown: false,
                meta: (),
            }],
        };
        return Ok((body, Vec::new()));
    };
    let tables = crate::inference_provider::InferenceTables::for_let(db, let_loc)?;
    let owner = BodyOwnerId::Let(let_loc);
    let file = let_loc.file(db);
    let callee = InlineCallee::Func(func_id);
    let (pre_body, meta) = {
        let mut ctx =
            LoweringContext::new(db, interner, func_id, owner, tables, expr_body, opt, false);
        ctx.lower_let_body_inner()?
    };
    let (mut mir_body, lambdas) =
        check_and_elaborate_pre_mir(db, interner, file, owner, &callee, pre_body, meta, opt)?;
    optimize::optimize_function_body(interner, &mut mir_body, opt, file);
    Ok((mir_body, lambdas))
}

/// An `ai.Client.invoke` implementation, or `ai.stream.TurnStream._settle`:
/// the functions whose returned turn telemetry charges as model usage.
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
    matches!(
        (
            namespace.as_slice(),
            owner.name().as_str(),
            callable_display_name(db, function).as_str(),
        ),
        ([], "Client", "invoke") | (["stream"], "TurnStream", "_settle")
    )
}

/// The synthetic trailing value slots a call to the I/O function
/// `func_loc` passes after its declared parameters, one per generic type
/// parameter the call threads; 0 for any other function. That is the
/// function's own generics *plus*, for a method on a generic class, the
/// enclosing class's: the call path prepends the receiver's class type args
/// (see `receiver_class_type_arg_operands`), so they occupy real operand
/// slots and count in its arity, or `ScheduleFuture` drains the wrong window
/// off the stack.
pub(crate) fn io_type_slots<'db>(db: &'db dyn crate::Db, func_loc: FunctionLoc<'db>) -> usize {
    if !is_io_function(db, DeclRef::Source(func_loc)) {
        return 0;
    }
    baml_compiler2_hir::item_data::function_data(db, func_loc)
        .generic_params
        .len()
        + baml_compiler2_hir::item_data::enclosing_type_generic_param_count(db, func_loc)
}

/// Lower one declared function directly into `interner`, producing a
/// lifetime-free [`MirFunction`] for [`crate::lower_package`].
pub(crate) fn lower_function_direct<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    func_id: FuncId,
    func_loc: FunctionLoc<'db>,
    opt: crate::OptLevel,
) -> Result<MirFunction, MirInternalError> {
    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let arity = baml_compiler2_hir::item_data::function_data(db, func_loc)
        .params
        .len();

    match body {
        FunctionBody::Expr(expr_body) => {
            let tables = crate::inference_provider::InferenceTables::for_function(db, func_loc)?;
            let owner = BodyOwnerId::Function(func_loc);
            let file = func_loc.file(db);
            let callee = InlineCallee::Func(func_id);
            let (pre_body, meta) = {
                let mut ctx = LoweringContext::new(
                    db, interner, func_id, owner, tables, expr_body, opt, false,
                );
                ctx.build_pre_mir_function()?
            };
            let body_span = meta.body_span;
            let (rt_body, lambdas) = check_and_elaborate_pre_mir(
                db, interner, file, owner, &callee, pre_body, meta, opt,
            )?;
            let layout = crate::function_layout(db, DeclRef::Source(func_loc));
            let mut mir = MirFunction {
                lambdas,
                ..crate::builder::bare_function(
                    arity,
                    body_span,
                    MirFunctionKind::Bytecode(rt_body),
                    layout,
                )
            };
            optimize::optimize_function(interner, &callee, &mut mir, opt);
            Ok(mir)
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
            // A declaration written in Rust is never optimized, which is where
            // a body is verified; this is where its declaration is.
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
                            meta: (),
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

#[expect(clippy::too_many_arguments)]
fn emit_auto_clone_value<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    lowering: &RuntimeLowering<'db>,
    frame: &[ParamTy],
    clone_iface_tmpl: &baml_bcu::mir::TyTemplateInterface,
    b: &mut MirBuilder,
    raw_local: Local,
    tir_ty: &Tir2Ty,
) -> Operand {
    let decl_ty = lowering.convert(tir_ty);
    let bcu_ty = interner.intern_runtime_ty(&decl_ty);
    if is_copy_tir_type(db, tir_ty) {
        if runtime_ty_is_always_copy(&decl_ty) {
            return Operand::Copy(Place::Local(raw_local));
        }
        // Copy heap values (e.g. Copy tuples `(int, string)`, `BindingLifetime`)
        // may carry `BORROWED = 1` when `self` is a view; clear `BORROWED` so
        // the cloned instance owns its field cleanly.
        let cleared_local = b.checked_temp(bcu_ty);
        b.assign(
            Place::local(cleared_local),
            Rvalue::Heap {
                op: InlineHeapOp::Pure(PureHeapOp::ClearBorrowed),
                args: vec![Operand::Copy(Place::Local(raw_local))],
            },
        );
        return Operand::Copy(Place::Local(cleared_local));
    }
    let unfolded = unfold_alias_head_tir(db, tir_ty);
    if let Tir2Ty::Tuple(elem_tys) = &unfolded {
        let mut cloned_elems = Vec::with_capacity(elem_tys.len());
        let mut element_templates = Vec::with_capacity(elem_tys.len());
        for (elem_idx, elem_tir_ty) in elem_tys.iter().enumerate() {
            let elem_decl_ty = lowering.convert(elem_tir_ty);
            let elem_bcu_ty = interner.intern_runtime_ty(&elem_decl_ty);
            let elem_raw = b.checked_temp(elem_bcu_ty);
            b.assign(
                Place::local(elem_raw),
                Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(raw_local)),
                    field: elem_idx,
                })),
            );
            let cloned_elem = emit_auto_clone_value(
                db,
                interner,
                lowering,
                frame,
                clone_iface_tmpl,
                b,
                elem_raw,
                elem_tir_ty,
            );
            cloned_elems.push(cloned_elem);
            element_templates.push(interner.intern_template(&tir2_to_template(
                elem_tir_ty,
                lowering,
                frame,
            )));
        }
        let cloned_tuple = b.checked_temp(bcu_ty);
        b.assign(
            Place::local(cloned_tuple),
            Rvalue::Aggregate {
                kind: AggregateKind::Tuple { element_templates },
                fields: cloned_elems,
            },
        );
        return Operand::Copy(Place::Local(cloned_tuple));
    }
    let cloned_local = b.checked_temp(bcu_ty);
    let next_bb = b.create_block();
    b.virtual_call(
        clone_iface_tmpl.clone(),
        baml_words::CLONE_METHOD.to_string(),
        vec![Operand::Copy(Place::Local(raw_local))],
        0,
        0,
        (baml_type::CallLayout::positional(1), false),
        Place::local(cloned_local),
        next_bb,
    );
    b.set_current_block(next_bb);
    Operand::Copy(Place::Local(cloned_local))
}

/// Synthesize field-by-field `clone(self) -> Self` for an auto-derived
/// `implements baml.Clone {}` block on a non-rust class.
pub(crate) fn lower_auto_clone_direct<'db>(
    db: &'db dyn crate::Db,
    interner: &mut ModuleInterner<'db>,
    func_id: FuncId,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
    class_loc: baml_compiler2_hir::loc::ClassLoc<'db>,
    opt: crate::OptLevel,
) -> Result<MirFunction, MirInternalError> {
    let root = class_loc.file(db).source_root(db);
    let lowering = RuntimeLowering::of(db, root);
    let class_data = baml_compiler2_hir::item_data::class_data(db, class_loc);
    let class_head = baml_compiler2_hir_ty::lower::qualify_def(
        db,
        Definition::Class(class_loc),
        &class_data.name,
    );
    let header = baml_compiler2_hir_ty::impls::impl_facts(db, impl_loc)
        .resolved()
        .ok_or_else(|| MirInternalError {
            message: format!(
                "auto-derived `{}` block on `{}` has no resolved facts",
                baml_words::CLONE_INTERFACE,
                class_data.name
            ),
            span: None,
        })?;
    let frame: Vec<ParamTy> = header
        .generic_params
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    let self_tir = header.for_ty_pattern.to_plain();
    let self_decl_ty = lowering.convert(&self_tir);
    let self_bcu_ty = interner.intern_runtime_ty(&self_decl_ty);
    let self_tmpl = interner.intern_template(&tir2_to_template(&self_tir, &lowering, &frame));

    let clone_head = layout::clone_interface_head(db).ok_or_else(|| MirInternalError {
        message: format!(
            "`{}` interface missing from stdlib",
            baml_words::CLONE_INTERFACE
        ),
        span: None,
    })?;
    let clone_iface_tmpl = interner.intern_template_interface(&TyTemplateInterface {
        name: clone_head,
        generics: Vec::new().into(),
        associated_types: Vec::new().into(),
    });

    let callee = InlineCallee::Func(func_id);
    let mut b = MirBuilder::new(callee.clone(), 1);
    let ret = b.declare_local(Some(Name::new("_0")), self_bcu_ty.clone());
    let self_local = b.declare_local(Some(Name::new("self")), self_bcu_ty);
    let bb0 = b.create_block();
    b.set_current_block(bb0);

    let class_generic_params = layout::class_generic_params(db, DeclRef::Source(class_loc));
    let self_type_args: &[Tir2Ty] = match &self_tir {
        Tir2Ty::Class(_, args) => args,
        _ => &[],
    };
    let field_bindings = baml_type_runtime::bind_type_vars(&class_generic_params, self_type_args);

    let resolved_fields = baml_compiler2_hir_ty::lower::resolve_class_fields(db, class_loc);
    let mut cloned_operands = Vec::with_capacity(resolved_fields.len());
    for (idx, (_field_name, raw_field_tir_ty)) in resolved_fields.iter().enumerate() {
        let field_tir_ty = if field_bindings.is_empty() {
            raw_field_tir_ty.clone()
        } else {
            baml_type_runtime::substitute_ty(raw_field_tir_ty, &field_bindings)
        };
        let field_decl_ty = lowering.convert(&field_tir_ty);
        let field_bcu_ty = interner.intern_runtime_ty(&field_decl_ty);
        let raw_local = b.checked_temp(field_bcu_ty);
        b.assign(
            Place::local(raw_local),
            Rvalue::Use(Operand::Copy(Place::Field {
                base: Box::new(Place::Local(self_local)),
                field: idx,
            })),
        );
        cloned_operands.push(emit_auto_clone_value(
            db,
            interner,
            &lowering,
            &frame,
            &clone_iface_tmpl,
            &mut b,
            raw_local,
            &field_tir_ty,
        ));
    }

    let class_tid = interner.intern_type_def(&class_head);
    let class_type_args: Vec<baml_bcu::mir::TyTemplate> = match &self_tir {
        Tir2Ty::Class(_, args) => args
            .iter()
            .map(|arg| interner.intern_template(&tir2_to_template(arg, &lowering, &frame)))
            .collect(),
        _ => Vec::new(),
    };
    b.assign(
        Place::local(ret),
        Rvalue::Aggregate {
            kind: AggregateKind::Class {
                class: class_tid,
                type_arg_templates: class_type_args,
                finalizable: crate::escape::may_finalize(db, root, &DeclRef::Source(class_loc)),
            },
            fields: cloned_operands,
        },
    );
    b.return_();

    let mut mir = b.build(baml_type::CallLayout::positional(1));
    let vp = Viewpoint::user_facing(db, root);
    let display_self = self_tir.render_with(&vp);
    mir.signature = Some(crate::ir::RuntimeSignature {
        docstring: None,
        display_type_params: frame.iter().map(|p| p.name().to_string()).collect(),
        type_param_names: frame_type_param_names(&frame),
        generic_param_bounds: vec![Vec::new(); frame.len()],
        display_param_types: vec![display_self.clone()],
        display_return_type: display_self,
        param_names: vec!["self".to_string()],
        param_has_default: vec![false],
        param_ownership: vec![baml_type::ParamOwnership::Look],
        closure_kind: baml_type::ClosureKind::Shared,
        has_lends: false,
        param_types: vec![self_tmpl.clone()],
        return_type: self_tmpl,
        throws_type: baml_bcu::mir::TyTemplate::Never,
    });
    mir.origin = crate::FunctionOrigin::AutoDerive;
    optimize::optimize_function(interner, &callee, &mut mir, opt);
    Ok(mir)
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn collect_extra_cell_bindings(&mut self, lends_ret_mut: bool) {
        let mut needed: FxHashSet<BindingId> = FxHashSet::default();
        let index = file_semantic_index(self.db, self.file);

        let resolve_path_bid =
            |expr_id: AstExprId, meta_scope: MetadataScope| -> Option<BindingId> {
                match index.path_resolution(ExprMetadataKey {
                    scope: meta_scope,
                    expr: expr_id,
                })? {
                    PathResolution::Local(bid) => Some(bid),
                    PathResolution::Item(_) => None,
                }
            };

        let meta_scope = self.state.current_metadata_scope;

        // 1. Scan expressions for view `mut` fields, and `mut` call args
        //    where the callee may need slot indirection.
        for (expr_id, expr) in self.body.exprs.iter() {
            match expr {
                AstExpr::Object { members, .. } => {
                    for member in members {
                        if let AstObjectMember::Field(f) = member
                            && f.mode == baml_compiler2_ast::PassMode::Mut
                            && let AstExpr::Path(segs) = &self.body.exprs[f.value]
                            && segs.len() == 1
                            && let Some(bid) = resolve_path_bid(f.value, meta_scope)
                        {
                            needed.insert(bid);
                        }
                    }
                }
                AstExpr::Call { args, .. } | AstExpr::OptionalCall { args, .. } => {
                    for arg in args {
                        if arg.mode == baml_compiler2_ast::PassMode::Mut
                            && let AstExpr::Path(segs) = &self.body.exprs[arg.expr]
                            && segs.len() == 1
                            && let Some(bid) = resolve_path_bid(arg.expr, meta_scope)
                        {
                            needed.insert(bid);
                        }
                    }
                }
                _ => {}
            }
            let _ = expr_id;
        }

        // 2. If this function has `lends mut`, cell any single-segment binding lent directly
        //    (`lend x`) so `SlotRefNewCell` can reference its cell.
        if lends_ret_mut {
            for (_, stmt) in self.body.stmts.iter() {
                if let AstStmt::Lend { value } = stmt
                    && let AstExpr::Path(segs) = &self.body.exprs[*value]
                    && segs.len() == 1
                    && let Some(bid) = resolve_path_bid(*value, meta_scope)
                {
                    needed.insert(bid);
                }
            }
        }

        // 3. Propagate through `borrow mut r = x`: if `r` needs a cell, `x` does too.
        let mut changed = true;
        while changed {
            changed = false;
            for (stmt_id, stmt) in self.body.stmts.iter() {
                if let AstStmt::Let {
                    ownership: baml_compiler2_ast::BindingOwnership::BorrowMut,
                    pattern,
                    initializer: Some(init),
                    ..
                } = stmt
                    && let AstExpr::Path(segs) = &self.body.exprs[*init]
                    && segs.len() == 1
                    && let Some(src_bid) = resolve_path_bid(*init, meta_scope)
                {
                    let pat = &self.body.patterns[*pattern];
                    if let Some(name) = pat.bound_names(&self.body.patterns).first()
                        && let Some(dst_bid) = self.binding_id_for_pattern_site_name(
                            *pattern,
                            DefinitionSite::Statement(stmt_id),
                            name,
                        )
                        && needed.contains(&dst_bid)
                        && needed.insert(src_bid)
                    {
                        changed = true;
                    }
                }
            }
        }

        self.state.extra_cell_bindings = needed;
    }

    /// True if `func_loc`'s `param_idx` uses the uniform `SlotRef` ABI.
    ///
    /// Every required, non-`self`, non-`trust_me_bro`, non-builtin BAML
    /// `ParamOwnership::Mut` parameter uses `SlotRef` so that direct calls,
    /// cross-package calls (`DeclRef::External`), first-class function values
    /// (`CallValue`), `reflect.Package.get_function`, and dynamic positional
    /// calls all share one sound, signature-only ABI.
    fn callee_param_needs_slot_ref(&self, func_loc: FunctionLoc<'db>, param_idx: usize) -> bool {
        let sig = baml_compiler2_hir_ty::lower::function_signature(self.db, func_loc);
        let Some(param) = sig.params.get(param_idx) else {
            return false;
        };
        if param.ownership != baml_type::ParamOwnership::Mut || param.name.as_str() == "self" {
            return false;
        }
        if baml_compiler2_hir::item_data::function_data(self.db, func_loc)
            .trust_me_bro
            .is_some()
        {
            return false;
        }
        if matches!(
            baml_compiler2_hir::body::function_body(self.db, func_loc),
            FunctionBody::Builtin(_)
        ) {
            return false;
        }
        let parameter_defaults =
            baml_compiler2_hir::signature::function_parameter_defaults(self.db, func_loc);
        parameter_defaults.param_default(param_idx).is_none()
    }

    fn func_ref_param_needs_slot_ref(&self, func_ref: FunctionRef<'db>, param_idx: usize) -> bool {
        match func_ref {
            DeclRef::Source(fl) => self.callee_param_needs_slot_ref(fl, param_idx),
            DeclRef::External(ext) => {
                let row = extern_function_row(self.db, ext);
                if row.builtin_kind.is_some() {
                    return false;
                }
                let Some(param) = row.params.get(param_idx) else {
                    return false;
                };
                param.ownership == baml_type::ParamOwnership::Mut
                    && param.name.as_deref() != Some("self")
                    && param.mode == baml_type::FunctionParamMode::Required
            }
        }
    }

    /// When a named function with a non-`SlotRef` `ParamOwnership::Mut` parameter (e.g.
    /// `function add_item(mut cart: Cart)`) is used as a first-class function value
    /// (e.g. `shared.with(add_item)`), wrap it in a synthetic adapter closure matching the
    /// uniform indirect `CallValue` `SlotRef` ABI.
    fn synthesize_mut_param_slot_ref_thunk(
        &mut self,
        expr_id: AstExprId,
        item: FunctionRef<'db>,
        templates: &[crate::TyTemplate],
    ) -> Lowered<Option<PreRvalue>> {
        let sig = baml_compiler2_hir_ty::callable::callable_signature(self.db, item);
        let unwrap_flags: Vec<bool> = sig
            .params
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                p.ownership == baml_type::ParamOwnership::Mut
                    && !self.func_ref_param_needs_slot_ref(item, idx)
            })
            .collect();
        if !unwrap_flags.iter().any(|&b| b) {
            return Ok(None);
        }
        let Tir2Ty::Function {
            kind,
            params,
            ret,
            lends,
            throws,
        } = self.tir_expr_type(expr_id)?.clone()
        else {
            return Ok(None);
        };
        if params.len() != sig.params.len() {
            return Ok(None);
        }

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
        let ret_mut = lends.as_ref().is_some_and(|l| l.ret_mut);
        let ret_rt = self.convert_tir_ty_for_runtime(&ret);
        let decl_ret_bcu = if ret_mut {
            baml_bcu::mir::RuntimeTy::Unknown
        } else {
            self.interner.intern_runtime_ty(&ret_rt)
        };

        let mut b = MirBuilder::<RuntimeMir>::new(lambda_callee.clone(), params.len());
        if let Some(s) = span {
            b.set_span(s);
        }
        let ret_local = b.declare_local(Some(Name::new("_0")), decl_ret_bcu);
        if ret_mut {
            b.record_checked_unknown(ret_local);
        }

        let mut param_locals = Vec::with_capacity(params.len());
        let mut param_bcu_tys = Vec::with_capacity(params.len());
        let mut sig_param_names = Vec::with_capacity(params.len());
        let mut sig_param_types = Vec::with_capacity(params.len());
        let mut sig_display_param_types = Vec::with_capacity(params.len());
        let mut sig_param_ownership = Vec::with_capacity(params.len());

        for (idx, p) in params.iter().enumerate() {
            let p_rt = self.convert_tir_ty_for_runtime(&p.ty);
            let p_bcu = self.interner.intern_runtime_ty(&p_rt);
            let p_tmpl_decl = self.ty_to_template(&p.ty, &generic_params);
            sig_param_types.push(self.interner.intern_template(&p_tmpl_decl));
            sig_display_param_types.push(p.ty.render_with(&self.display_viewpoint()));
            let pname = p
                .name
                .as_ref()
                .map_or_else(|| format!("p{idx}"), ToString::to_string);
            sig_param_names.push(pname.clone());
            sig_param_ownership.push(p.ownership);

            let local = if p.ownership == baml_type::ParamOwnership::Mut {
                let l = b.declare_local(Some(Name::new(&pname)), baml_bcu::mir::RuntimeTy::Unknown);
                b.record_checked_unknown(l);
                l
            } else {
                b.declare_local(Some(Name::new(&pname)), p_bcu.clone())
            };
            param_locals.push(local);
            param_bcu_tys.push(p_bcu);
        }

        let bb_entry = b.create_block();
        b.set_current_block(bb_entry);

        let mut value_ops = Vec::with_capacity(params.len());
        for (idx, (&plocal, &needs_load)) in param_locals.iter().zip(&unwrap_flags).enumerate() {
            if needs_load {
                let loaded = b.checked_temp(param_bcu_tys[idx].clone());
                let next_bb = b.create_block();
                b.heap_call(
                    CallHeapOp::Fallible(FallibleHeapOp::SlotRefLoad),
                    Vec::new(),
                    vec![Operand::Copy(Place::Local(plocal))],
                    Place::local(loaded),
                    next_bb,
                );
                b.set_current_block(next_bb);
                value_ops.push(Operand::Copy(Place::Local(loaded)));
            } else {
                value_ops.push(Operand::Copy(Place::Local(plocal)));
            }
        }

        let type_arg_ops: Vec<Operand> = templates
            .iter()
            .map(|tmpl| {
                let t_local = b.temp(baml_bcu::mir::RuntimeTy::Type);
                b.assign(
                    Place::local(t_local),
                    Rvalue::LoadType {
                        template: tmpl.clone(),
                        scoped_ty: None,
                    },
                );
                Operand::Copy(Place::Local(t_local))
            })
            .collect();
        let callee_op = Operand::Constant(Constant::Function(self.interner.intern_func(item)));
        let (call_ops, call_ntypeargs) = crate::signature::direct_call_operands(
            self.interner,
            &callee_op,
            type_arg_ops,
            value_ops,
        );
        let bb_done = b.create_block();
        b.call_with_type_args(
            callee_op,
            call_ops,
            call_ntypeargs,
            false,
            Place::local(ret_local),
            bb_done,
        );
        b.set_current_block(bb_done);
        b.return_();

        let mut lambda_mir = b.build(baml_type::CallLayout::positional(params.len()));
        lambda_mir.scoped_type_params = self.scoped_type_params();
        let ret_tmpl_decl = self.ty_to_template(&ret, &generic_params);
        let ret_tmpl = self.interner.intern_template(&ret_tmpl_decl);
        let throws_tmpl_decl = self.ty_to_template(&throws, &generic_params);
        let throws_tmpl = self.interner.intern_template(&throws_tmpl_decl);
        lambda_mir.signature = Some(crate::ir::RuntimeSignature {
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: frame_type_param_names(&generic_params),
            generic_param_bounds: Vec::new(),
            display_param_types: sig_display_param_types,
            display_return_type: ret.render_with(&self.display_viewpoint()),
            param_names: sig_param_names,
            param_has_default: vec![false; params.len()],
            param_ownership: sig_param_ownership,
            closure_kind: kind,
            has_lends: lends.is_some(),
            param_types: sig_param_types,
            return_type: ret_tmpl,
            throws_type: throws_tmpl,
        });
        if !self.lenient_for_borrowck {
            optimize::optimize_function(self.interner, &lambda_callee, &mut lambda_mir, self.opt);
        }

        let lambda_idx = self.meta.prebuilt_lambdas.len();
        self.meta.prebuilt_lambdas.push(lambda_mir);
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

    fn lower_body_root(
        &mut self,
        root: AstExprId,
        ret: Local,
        ret_ty: RuntimeTy,
        lends_ret_mut: Option<bool>,
    ) -> Lowered<()> {
        if lends_ret_mut == Some(true) {
            let body_tmp = self.checked_temp(ret_ty);
            self.lower_expr(root, Place::local(body_tmp))?;
            if !self.builder.is_current_terminated() {
                let ty = self.local_decl_ty(body_tmp);
                let cell = self.declare_captured_local(None, ty);
                let body_op = self.own_or_copy_place(Place::Local(body_tmp));
                self.assign_operand(Place::Deref(CellId::Local(cell)), body_op);
                let sr_op = self.emit_slot_ref_for_existing_place(
                    Place::Deref(CellId::Local(cell)),
                    root,
                    false,
                )?;
                self.assign_operand(Place::local(ret), sr_op);
            }
        } else {
            self.lower_expr_with_mode(root, Place::local(ret), AccessMode::Own)?;
        }
        Ok(())
    }

    fn emit_exit_jump(&mut self) {
        self.emit_pre_cleanups_to_depth(0);
        self.builder.goto(self.state.exit_block);
        self.enter_dead_block();
    }

    fn lower_return(&mut self, value: Option<AstExprId>) -> Lowered<()> {
        let ret = Local(0);
        match value {
            Some(e) => {
                self.lower_expr_with_mode(e, Place::local(ret), AccessMode::Own)?;
            }
            None => self.assign_constant(Place::local(ret), Constant::Null),
        }
        self.emit_exit_jump();
        Ok(())
    }

    fn lower_lends_mut_raw_slot_ref(
        &mut self,
        expr_id: AstExprId,
        ty: RuntimeTy,
    ) -> Lowered<Option<Local>> {
        let prev_expect = self.state.expecting_raw_slot_ref;
        self.state.expecting_raw_slot_ref = Some(expr_id);
        self.state.pending_raw_slot_ref = None;
        let discard = self.checked_temp(ty);
        self.lower_expr(expr_id, Place::local(discard))?;
        self.state.expecting_raw_slot_ref = prev_expect;
        Ok(self.state.pending_raw_slot_ref.take())
    }

    fn try_load_slot_ref_binding(
        &mut self,
        expr_id: AstExprId,
        name: &Name,
        fallback_expr_ty: bool,
        need_mut: bool,
        borrow_place_override: Option<Place>,
    ) -> Option<(Local, RuntimeTy)> {
        let binding_id = self.binding_id_for_path(expr_id, name)?;
        let val_ty = self.binding_slot_ref_ty(binding_id)?;
        let raw_place = self.binding_place(binding_id)?;
        let effective_ty = self
            .path_base_ty(expr_id)
            .or_else(|| {
                fallback_expr_ty
                    .then(|| self.expr_ty(expr_id).ok())
                    .flatten()
            })
            .filter(|t| !matches!(t, RuntimeTy::Unknown))
            .unwrap_or(val_ty);
        let loaded = self.emit_slot_ref_load(
            self.read_place_operand(raw_place.clone()),
            effective_ty.clone(),
        );
        let (raw_allows_mut, raw_allowed_paths) = self
            .place_root_local(&raw_place)
            .and_then(|root_l| self.builder.locals().get(root_l.0))
            .map_or((true, None), |decl| {
                (
                    decl.meta.kind == LocalKind::BorrowMut
                        || decl.meta.kind == LocalKind::Own
                        || decl.meta.is_mut_binding,
                    decl.meta.allowed_mut_paths.clone(),
                )
            });
        if need_mut {
            let meta = &mut self.builder.local_decl_mut(loaded).meta;
            meta.kind = if raw_allows_mut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            meta.is_mut_binding = raw_allows_mut;
            meta.allowed_mut_paths = raw_allowed_paths;
        } else {
            let meta = &mut self.builder.local_decl_mut(loaded).meta;
            meta.kind = LocalKind::Borrow;
            meta.is_mut_binding = false;
        }
        if !self.state.skip_slot_ref_begin_borrow {
            let borrow_src = borrow_place_override.unwrap_or(raw_place);
            let mode = if need_mut {
                AccessMode::BorrowMut
            } else {
                AccessMode::Borrow
            };
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: loaded,
                    sources: vec![PreOperand::place_with_mode(mode, borrow_src)],
                    is_mut: need_mut,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Expr(expr_id)),
            );
        }
        Some((loaded, effective_ty))
    }

    #[allow(clippy::too_many_arguments)]
    fn declare_slot_ref_binding(
        &mut self,
        pattern: AstPatId,
        site: DefinitionSite,
        name: &Name,
        binding_id: BindingId,
        local_ty: RuntimeTy,
        local_kind: LocalKind,
        sr_op: PreOperand,
    ) -> Lowered<Local> {
        let tir_ty = self
            .tir_pat_type(pattern)
            .cloned()
            .unwrap_or_else(|_| Tir2Ty::from(&local_ty));
        let sr_local = self.declare_binding_with_kind(
            pattern,
            site,
            name,
            RuntimeTy::Unknown,
            Some(tir_ty),
            local_kind,
        )?;
        self.builder.record_checked_unknown(sr_local);
        self.assign_operand(self.value_place(sr_local), sr_op);
        self.state
            .slot_ref_bindings
            .insert(binding_id, local_ty.clone());
        self.meta.slot_ref_locals.insert(sr_local, local_ty.clone());
        self.binding_types.insert(binding_id, local_ty);
        Ok(sr_local)
    }

    #[allow(clippy::needless_pass_by_value)]
    fn finish_lends_mut_call_result(
        &mut self,
        expr_id: Option<AstExprId>,
        sr_local: Local,
        result_ty: &RuntimeTy,
        dest: Place,
    ) {
        if expr_id.is_some() && self.state.expecting_raw_slot_ref == expr_id {
            self.state.pending_raw_slot_ref = Some(sr_local);
        } else {
            let loaded = self.emit_slot_ref_load(
                PreOperand::borrow(Place::Local(sr_local)),
                result_ty.clone(),
            );
            let loaded_op = self.read_place_operand(Place::Local(loaded));
            self.assign_operand(dest.clone(), loaded_op);
            if self.state.expecting_view
                && let Place::Local(dest_local) = dest
                && dest_local != sr_local
            {
                if self.builder.local_decl(dest_local).meta.is_synthetic_temp {
                    self.builder.local_decl_mut(dest_local).meta.kind = LocalKind::Exclusive;
                    self.builder.local_decl_mut(dest_local).meta.is_lends_temp = true;
                }
                self.builder.push_pre_stmt(
                    PreStmt::BeginBorrow {
                        dest: dest_local,
                        sources: vec![PreOperand::borrow(Place::Local(sr_local))],
                        is_mut: false,
                        is_lends_result: true,
                    },
                    expr_id.map(BorrowLocation::Expr),
                );
            }
        }
    }

    fn call_arg_pass_mode(
        &self,
        call_expr: AstExprId,
        arg_expr: AstExprId,
    ) -> baml_compiler2_ast::PassMode {
        match &self.body.exprs[call_expr] {
            AstExpr::Call { args, .. } | AstExpr::OptionalCall { args, .. } => args
                .iter()
                .find(|a| a.expr == arg_expr)
                .map_or(baml_compiler2_ast::PassMode::None, |a| a.mode),
            _ => baml_compiler2_ast::PassMode::None,
        }
    }

    fn emit_slot_ref_load(&mut self, sr_op: PreOperand, val_ty: RuntimeTy) -> Local {
        let out = self.checked_temp(val_ty);
        let next = self.builder.create_block();
        self.builder.heap_call(
            CallHeapOp::Fallible(FallibleHeapOp::SlotRefLoad),
            Vec::new(),
            vec![sr_op],
            Place::local(out),
            next,
        );
        self.builder.set_current_block(next);
        out
    }

    fn emit_slot_ref_store(&mut self, sr_op: PreOperand, val_op: PreOperand) {
        let ignored = self.temp(RuntimeTy::Null);
        let next = self.builder.create_block();
        self.builder.heap_call(
            CallHeapOp::Fallible(FallibleHeapOp::SlotRefStore),
            Vec::new(),
            vec![sr_op, val_op],
            Place::local(ignored),
            next,
        );
        self.builder.set_current_block(next);
    }

    fn emit_slot_ref_for_existing_place(
        &mut self,
        place: Place,
        expr_id: AstExprId,
        emit_begin_borrow: bool,
    ) -> Lowered<PreOperand> {
        let sr = self.checked_temp(RuntimeTy::Unknown);
        self.builder.local_decl_mut(sr).meta.kind = LocalKind::BorrowMut;
        self.builder.local_decl_mut(sr).meta.is_mut_binding = true;
        if let Ok(tir) = self.tir_expr_type(expr_id).cloned() {
            self.meta.set_local_tir_ty(sr, Some(tir));
        }
        let borrow_place = place.clone();
        match place {
            Place::Deref(CellId::Local(local)) => {
                let arg = self.read_place_operand(Place::Local(local));
                self.builder.assign(
                    Place::local(sr),
                    Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewCell),
                        args: vec![arg],
                    },
                );
            }
            Place::Deref(CellId::Capture(cap)) => {
                let arg = self.read_place_operand(Place::Capture(cap));
                self.builder.assign(
                    Place::local(sr),
                    Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewCell),
                        args: vec![arg],
                    },
                );
            }
            Place::Field { base, field } => {
                let base_arg = self.read_place_operand(*base);
                self.builder.assign(
                    Place::local(sr),
                    Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewField),
                        args: vec![
                            base_arg,
                            PreOperand::Constant(Constant::Int(
                                i64::try_from(field).expect("field index fits i64"),
                            )),
                        ],
                    },
                );
            }
            Place::Index {
                base,
                index,
                kind: IndexKind::Array,
            } => {
                let next = self.builder.create_block();
                let base_arg = self.read_place_operand(*base);
                self.builder.heap_call(
                    CallHeapOp::Fallible(FallibleHeapOp::SlotRefNewArrayElem),
                    Vec::new(),
                    vec![base_arg, PreOperand::copy(Place::Local(index))],
                    Place::local(sr),
                    next,
                );
                self.builder.set_current_block(next);
            }
            Place::Index {
                base,
                index,
                kind: IndexKind::Map,
            } => {
                let base_arg = self.read_place_operand(*base);
                let idx_arg = self.read_place_operand(Place::Local(index));
                self.builder.assign(
                    Place::local(sr),
                    Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewMapEntry),
                        args: vec![base_arg, idx_arg],
                    },
                );
            }
            Place::Local(local) => {
                // Fallback: copy into a fresh celled local if not already celled.
                let ty = self.local_decl_ty(local);
                let cell_local = self.declare_captured_local(None, ty);
                let local_op = self.read_place_operand(Place::Local(local));
                self.assign_operand(Place::Deref(CellId::Local(cell_local)), local_op);
                let cell_arg = self.read_place_operand(Place::Local(cell_local));
                self.builder.assign(
                    Place::local(sr),
                    Rvalue::Heap {
                        op: InlineHeapOp::Alloc(AllocHeapOp::SlotRefNewCell),
                        args: vec![cell_arg],
                    },
                );
            }
            Place::Capture(_) => {
                return Err(self.internal_error(
                    "cannot create slot reference for raw capture place",
                    expr_id,
                ));
            }
        }
        if emit_begin_borrow {
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: sr,
                    sources: vec![PreOperand::borrow_mut(borrow_place)],
                    is_mut: true,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Expr(expr_id)),
            );
        }
        Ok(PreOperand::borrow_mut(Place::Local(sr)))
    }

    fn emit_slot_ref_for_place(&mut self, expr_id: AstExprId) -> Lowered<PreOperand> {
        self.emit_slot_ref_for_place_inner(expr_id, true, false)
    }

    fn emit_slot_ref_for_place_inner(
        &mut self,
        expr_id: AstExprId,
        emit_begin_borrow: bool,
        is_lend: bool,
    ) -> Lowered<PreOperand> {
        let expr = self.body.exprs[expr_id].clone();
        match &expr {
            AstExpr::Path(segments) if segments.len() == 1 => {
                if let Some(binding_id) = self.binding_id_for_path(expr_id, &segments[0]) {
                    if self.binding_slot_ref_ty(binding_id).is_some()
                        && let Some(raw_place) = self.binding_place(binding_id)
                    {
                        return Ok(if !is_lend {
                            PreOperand::borrow_mut(raw_place)
                        } else {
                            self.read_place_operand(raw_place)
                        });
                    }
                    if let Some(place) = self.binding_place(binding_id) {
                        return self.emit_slot_ref_for_existing_place(
                            place,
                            expr_id,
                            emit_begin_borrow,
                        );
                    }
                }
                let place = self.lower_lvalue(expr_id)?;
                self.emit_slot_ref_for_existing_place(place, expr_id, emit_begin_borrow)
            }
            AstExpr::Path(segments) if segments.len() >= 2 => {
                let place = self.lower_lvalue(expr_id)?;
                self.emit_slot_ref_for_existing_place(place, expr_id, emit_begin_borrow)
            }
            AstExpr::MemberAccess { .. } | AstExpr::Index { .. } => {
                let place = self.lower_lvalue(expr_id)?;
                self.emit_slot_ref_for_existing_place(place, expr_id, emit_begin_borrow)
            }
            _ => {
                // Rvalue expression lent mutably: box into a fresh cell and create a SlotRef to it.
                let ty = self.expr_ty(expr_id)?;
                let cell_local = self.declare_captured_local(None, ty);
                if is_lend {
                    self.builder.local_decl_mut(cell_local).meta.may_drop = false;
                }
                self.lower_expr(expr_id, Place::Deref(CellId::Local(cell_local)))?;
                self.emit_slot_ref_for_existing_place(
                    Place::Deref(CellId::Local(cell_local)),
                    expr_id,
                    emit_begin_borrow,
                )
            }
        }
    }

    fn link_structural_borrow_proj(
        &mut self,
        proj_local: Local,
        src_place: Place,
        pat_id: AstPatId,
        eff_own: baml_compiler2_ast::BindingOwnership,
    ) {
        let is_mut = eff_own == baml_compiler2_ast::BindingOwnership::BorrowMut;
        if !is_mut && self.builder.local_decl(proj_local).meta.is_copy {
            return;
        }
        let mode = if is_mut {
            AccessMode::BorrowMut
        } else {
            AccessMode::Borrow
        };
        self.builder.local_decl_mut(proj_local).meta.kind = if is_mut {
            LocalKind::BorrowMut
        } else {
            LocalKind::Borrow
        };
        self.builder.local_decl_mut(proj_local).meta.is_mut_binding = is_mut;
        self.builder.push_pre_stmt(
            PreStmt::BeginBorrow {
                dest: proj_local,
                sources: vec![PreOperand::place_with_mode(mode, src_place.clone())],
                is_mut,
                is_lends_result: false,
            },
            Some(BorrowLocation::Pat(pat_id)),
        );
        if let Some(&tested) = self
            .state
            .tested_pattern_values
            .get(&self.pat_metadata_key(pat_id))
            && tested != proj_local
        {
            self.builder.local_decl_mut(tested).meta.kind = if is_mut {
                LocalKind::BorrowMut
            } else {
                LocalKind::Borrow
            };
            self.builder.local_decl_mut(tested).meta.is_mut_binding = is_mut;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: tested,
                    sources: vec![PreOperand::place_with_mode(mode, src_place)],
                    is_mut,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Pat(pat_id)),
            );
        }
    }

    fn bind_structural_borrow_pattern(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        site: DefinitionSite,
        default_ownership: baml_compiler2_ast::BindingOwnership,
    ) -> Lowered<()> {
        self.check_pattern_ownership_surface(pat_id, default_ownership);
        self.bind_structural_borrow_parts(scrutinee, pat_id, pat_id, site, default_ownership)
    }

    fn try_alias_mut_bind_pat_deferred(
        &mut self,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
        emit_borrow: bool,
        make_place: impl FnOnce(&mut Self) -> Option<Place>,
    ) -> Lowered<Option<Local>> {
        let AstPattern::Bind {
            name,
            ownership,
            is_mut,
            subpat: None,
        } = &self.body.patterns[pat_id]
        else {
            return Ok(None);
        };
        if !*is_mut && *ownership != Some(baml_compiler2_ast::BindingOwnership::BorrowMut) {
            return Ok(None);
        }
        let name = name.clone();
        let Some(binding_id) = self.binding_id_for_pattern_site_name(root, site, &name) else {
            return Ok(None);
        };
        if self.binding_needs_cell(binding_id) {
            return Ok(None);
        }
        let Some(place) = make_place(self) else {
            return Ok(None);
        };
        let ty = self.pat_ty(pat_id)?;
        let pat_tir = self.tir_pat_type(pat_id).ok().cloned();
        let alias_local =
            self.declare_binding_with_kind(root, site, &name, ty, pat_tir, LocalKind::BorrowMut)?;
        if emit_borrow {
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: alias_local,
                    sources: vec![PreOperand::borrow_mut(place.clone())],
                    is_mut: true,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Pat(pat_id)),
            );
        }
        self.meta.place_alias_locals.insert(alias_local, place);
        Ok(Some(alias_local))
    }

    fn try_alias_mut_bind_pat(
        &mut self,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
        make_place: impl FnOnce(&mut Self) -> Option<Place>,
    ) -> Lowered<bool> {
        Ok(self
            .try_alias_mut_bind_pat_deferred(pat_id, root, site, true, make_place)?
            .is_some())
    }

    fn bind_structural_borrow_parts(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        root: AstPatId,
        site: DefinitionSite,
        default_ownership: baml_compiler2_ast::BindingOwnership,
    ) -> Lowered<()> {
        match self.body.patterns[pat_id].clone() {
            AstPattern::Class {
                ownership, fields, ..
            } => {
                let eff_own = ownership.unwrap_or(default_ownership);
                let scrutinee_ty = self.local_decl_ty(scrutinee);
                for f in fields {
                    if !self.pattern_binds_names(f.pat) {
                        continue;
                    }
                    let aliased = self.try_alias_mut_bind_pat(f.pat, root, site, |this| {
                        let RuntimeTy::Class(ref head, _) = scrutinee_ty else {
                            return None;
                        };
                        let cls = this.class_ref_of(head).ok()?;
                        let slot = layout::class_field_index(this.db, cls, &f.field)?;
                        Some(Place::Field {
                            base: Box::new(Place::Local(scrutinee)),
                            field: usize::try_from(slot).expect("u32 fits usize"),
                        })
                    })?;
                    if aliased {
                        continue;
                    }
                    let field_local =
                        self.project_class_pattern_field(scrutinee, pat_id, f.pat, &f.field)?;
                    let field_src_place = match &scrutinee_ty {
                        RuntimeTy::Class(head, _) => self
                            .class_ref_of(head)
                            .ok()
                            .and_then(|cls| layout::class_field_index(self.db, cls, &f.field))
                            .map_or(Place::Local(scrutinee), |slot| Place::Field {
                                base: Box::new(Place::Local(scrutinee)),
                                field: usize::try_from(slot).expect("u32 fits usize"),
                            }),
                        _ => Place::Local(scrutinee),
                    };
                    self.link_structural_borrow_proj(field_local, field_src_place, f.pat, eff_own);
                    self.bind_structural_borrow_parts(field_local, f.pat, root, site, eff_own)?;
                }
                Ok(())
            }
            AstPattern::Array {
                ownership,
                prefix,
                rest,
                suffix,
                ..
            } => {
                let eff_own = ownership.unwrap_or(default_ownership);
                let suffix_len = suffix.len();
                let precomputed_len = if suffix_len > 0 {
                    let len_local = self.temp(RuntimeTy::Int);
                    self.builder.assign(
                        Place::local(len_local),
                        Rvalue::Len(Place::Local(scrutinee)),
                    );
                    Some(len_local)
                } else {
                    None
                };
                let mut disjoint_mut_aliases: Vec<Local> = Vec::new();
                for (idx, elem_pat) in prefix.iter().copied().enumerate() {
                    if let Some(alias_l) =
                        self.try_alias_mut_bind_pat_deferred(elem_pat, root, site, false, |this| {
                            let idx_local = this.temp(RuntimeTy::Int);
                            this.assign_constant(
                                Place::local(idx_local),
                                Constant::Int(i64::try_from(idx).expect("idx fits i64")),
                            );
                            Some(Place::Index {
                                base: Box::new(Place::Local(scrutinee)),
                                index: idx_local,
                                kind: IndexKind::Array,
                            })
                        })?
                    {
                        disjoint_mut_aliases.push(alias_l);
                        continue;
                    }
                    let elem_local =
                        self.project_array_pattern_element_from_start(scrutinee, elem_pat, idx)?;
                    self.link_structural_borrow_proj(
                        elem_local,
                        Place::Local(scrutinee),
                        elem_pat,
                        eff_own,
                    );
                    self.bind_structural_borrow_parts(elem_local, elem_pat, root, site, eff_own)?;
                }
                if let Some(rest_pat) = rest
                    && let Some(rp) = rest_pat.pat
                    && !matches!(
                        &self.body.patterns[rp],
                        AstPattern::Wildcard { subpat: None, .. }
                    )
                {
                    self.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::BorrowNamedArrayRest,
                            message: format!(
                                "cannot `{}` an array rest slice; use `..` or `{}`",
                                baml_words::BORROW,
                                baml_words::OWN,
                            ),
                        },
                        Some(BorrowLocation::Pat(rp)),
                    );
                    // Bind any pattern names to a placeholder local (without calling
                    // `Array._slice_raw` on a borrowed array) so lowering of the arm
                    // body continues and Stage 2 reports the `SurfaceError`.
                    if self.pattern_binds_names(rp) {
                        let rest_ty = self.pat_ty(rp)?;
                        let dummy_local = self.checked_temp(rest_ty);
                        self.assign_constant(Place::local(dummy_local), Constant::Null);
                        self.link_structural_borrow_proj(
                            dummy_local,
                            Place::Local(scrutinee),
                            rp,
                            eff_own,
                        );
                        self.bind_structural_borrow_parts(dummy_local, rp, root, site, eff_own)?;
                    }
                }
                for (k, elem_pat) in suffix.iter().copied().enumerate() {
                    let offset_from_end = suffix_len - k;
                    if let Some(alias_l) =
                        self.try_alias_mut_bind_pat_deferred(elem_pat, root, site, false, |this| {
                            let len_local = precomputed_len.unwrap_or_else(|| {
                                let l = this.temp(RuntimeTy::Int);
                                this.builder
                                    .assign(Place::local(l), Rvalue::Len(Place::Local(scrutinee)));
                                l
                            });
                            let offset = i64::try_from(offset_from_end).expect("offset fits i64");
                            let idx_local = this.temp(RuntimeTy::Int);
                            this.builder.assign(
                                Place::local(idx_local),
                                Rvalue::BinaryOp {
                                    op: BinOp::Sub,
                                    kind: OperandKind::Int,
                                    left: PreOperand::copy(Place::Local(len_local)),
                                    right: PreOperand::Constant(Constant::Int(offset)),
                                },
                            );
                            Some(Place::Index {
                                base: Box::new(Place::Local(scrutinee)),
                                index: idx_local,
                                kind: IndexKind::Array,
                            })
                        })?
                    {
                        disjoint_mut_aliases.push(alias_l);
                        continue;
                    }
                    let elem_local = self.project_array_pattern_element_from_end(
                        scrutinee,
                        elem_pat,
                        offset_from_end,
                    )?;
                    self.link_structural_borrow_proj(
                        elem_local,
                        Place::Local(scrutinee),
                        elem_pat,
                        eff_own,
                    );
                    self.bind_structural_borrow_parts(elem_local, elem_pat, root, site, eff_own)?;
                }
                if !disjoint_mut_aliases.is_empty() {
                    self.builder.push_pre_stmt(
                        PreStmt::Destructure {
                            scrutinee: PreOperand::borrow_mut(Place::Local(scrutinee)),
                            bindings: disjoint_mut_aliases,
                            discarded_places: Vec::new(),
                        },
                        Some(BorrowLocation::Pat(pat_id)),
                    );
                }
                Ok(())
            }
            AstPattern::Tuple {
                ownership,
                elements,
                ..
            } => {
                let eff_own = ownership.unwrap_or(default_ownership);
                let arity = elements.len();
                for (idx, elem_pat) in elements.into_iter().enumerate() {
                    if !self.pattern_binds_names(elem_pat) {
                        continue;
                    }
                    let aliased = self.try_alias_mut_bind_pat(elem_pat, root, site, |_| {
                        Some(Place::Field {
                            base: Box::new(Place::Local(scrutinee)),
                            field: idx,
                        })
                    })?;
                    if aliased {
                        continue;
                    }
                    let elem_local =
                        self.project_tuple_pattern_element(scrutinee, elem_pat, idx, arity)?;
                    self.link_structural_borrow_proj(
                        elem_local,
                        Place::Field {
                            base: Box::new(Place::Local(scrutinee)),
                            field: idx,
                        },
                        elem_pat,
                        eff_own,
                    );
                    self.bind_structural_borrow_parts(elem_local, elem_pat, root, site, eff_own)?;
                }
                Ok(())
            }
            _ => {
                let mut bound_locals = Vec::new();
                let mut discarded_places = Vec::new();
                let mut moved_scrutinee_directly = false;
                self.bind_pattern_parts_owned(
                    scrutinee,
                    pat_id,
                    root,
                    site,
                    PatternBindMode::Declare,
                    default_ownership,
                    &mut bound_locals,
                    &mut discarded_places,
                    &mut moved_scrutinee_directly,
                )
            }
        }
    }

    fn try_lower_ownership_let(
        &mut self,
        stmt_id: AstStmtId,
        ownership: baml_compiler2_ast::BindingOwnership,
        pattern: AstPatId,
        initializer: Option<AstExprId>,
    ) -> Lowered<bool> {
        use baml_compiler2_ast::BindingOwnership;

        let Some(init) = initializer else {
            return Ok(false);
        };
        if ownership != BindingOwnership::BorrowMut {
            return Ok(false);
        }

        let pat = self.body.patterns[pattern].clone();
        let names: Vec<Name> = pat
            .bound_names(&self.body.patterns)
            .into_iter()
            .cloned()
            .collect();
        if names.len() != 1 {
            return Ok(false);
        }
        let name = &names[0];
        let site = DefinitionSite::Statement(stmt_id);
        let Some(binding_id) = self.binding_id_for_pattern_site_name(pattern, site, name) else {
            return Ok(false);
        };
        let local_ty = self.pat_ty(pattern)?;

        // 1. `borrow mut x = lends_mut_call(...)`: capture raw `SlotRef` directly!
        if self.expr_is_lends_mut_call(init) {
            if let Some(val_local) = self.lower_lends_mut_raw_slot_ref(init, local_ty.clone())? {
                let sr_local = self.declare_slot_ref_binding(
                    pattern,
                    site,
                    name,
                    binding_id,
                    local_ty,
                    LocalKind::BorrowMut,
                    PreOperand::exclusive(Place::Local(val_local)),
                )?;
                self.builder.local_decl_mut(sr_local).meta.is_lends_temp = true;
                return Ok(true);
            }
        }

        // 2. Mutable borrow of an existing place (`borrow mut r = x.field` / `borrow mut r = x`):
        if self.expr_resolves_to_place(init) {
            // If `init` itself is a single-segment `SlotRef` binding, forward the `SlotRef`.
            if let AstExpr::Path(segs) = &self.body.exprs[init]
                && segs.len() == 1
                && let Some(src_bid) = self.binding_id_for_path(init, &segs[0])
                && self.binding_slot_ref_ty(src_bid).is_some()
                && let Some(src_place) = self.binding_place(src_bid)
            {
                let sr_local = self.declare_slot_ref_binding(
                    pattern,
                    site,
                    name,
                    binding_id,
                    local_ty,
                    LocalKind::BorrowMut,
                    PreOperand::borrow_mut(src_place.clone()),
                )?;
                self.builder.push_pre_stmt(
                    PreStmt::BeginBorrow {
                        dest: sr_local,
                        sources: vec![PreOperand::borrow_mut(src_place)],
                        is_mut: true,
                        is_lends_result: false,
                    },
                    Some(BorrowLocation::Stmt(stmt_id)),
                );
                return Ok(true);
            }

            // If captured by a closure or needing a cell, wrap in a `SlotRef`;
            // otherwise stay ZERO-INDIRECTION (`place_alias_locals`)!
            if self.binding_needs_cell(binding_id) {
                let src_place = self.try_direct_place(init);
                let sr_op = self.emit_slot_ref_for_place(init)?;
                let sr_local = self.declare_slot_ref_binding(
                    pattern,
                    site,
                    name,
                    binding_id,
                    local_ty,
                    LocalKind::BorrowMut,
                    sr_op.clone(),
                )?;
                let loan_src = src_place.map_or(sr_op, PreOperand::borrow_mut);
                self.builder.push_pre_stmt(
                    PreStmt::BeginBorrow {
                        dest: sr_local,
                        sources: vec![loan_src],
                        is_mut: true,
                        is_lends_result: false,
                    },
                    Some(BorrowLocation::Stmt(stmt_id)),
                );
                return Ok(true);
            }

            let aliased_place = if self.expr_root_is_slot_ref(init) {
                self.lower_lvalue(init)?
            } else {
                match self.try_place_for_lend(init)? {
                    Some(p) => p,
                    None => self.lower_lvalue(init)?,
                }
            };
            let alias_local = self.declare_binding_with_kind(
                pattern,
                site,
                name,
                local_ty,
                None,
                LocalKind::BorrowMut,
            )?;
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: alias_local,
                    sources: vec![PreOperand::borrow_mut(aliased_place.clone())],
                    is_mut: true,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Stmt(stmt_id)),
            );
            self.builder.local_decl_mut(alias_local).meta.is_place_alias = true;
            self.meta
                .place_alias_locals
                .insert(alias_local, aliased_place);
            return Ok(true);
        }

        Ok(false)
    }

    fn lower_ownership_assign(&mut self, target: AstExprId, value: AstExprId) -> Lowered<()> {
        // 1. Direct reassignment of a `SlotRef`-backed binding:
        if let AstExpr::Path(segments) = &self.body.exprs[target]
            && segments.len() == 1
        {
            let name = segments[0].clone();
            if let Some(binding_id) = self.binding_id_for_path(target, &name)
                && let Some(val_ty) = self.binding_slot_ref_ty(binding_id)
                && let Some(raw_place) = self.binding_place(binding_id)
            {
                let rhs_ty = self.expr_ty(value)?;
                let rhs_tmp = self.checked_temp(rhs_ty);
                self.lower_expr_with_mode(value, Place::local(rhs_tmp), AccessMode::Own)?;
                if !self.builder.is_current_terminated() {
                    let old_val = (!self.state.suppress_owned_drops
                        && tir_type_may_drop(self.db, &Tir2Ty::from(&val_ty)))
                    .then(|| {
                        let sr_op = self.read_place_operand(raw_place.clone());
                        self.emit_slot_ref_load(sr_op, val_ty)
                    });
                    self.emit_slot_ref_store(
                        PreOperand::borrow_mut(raw_place.clone()),
                        PreOperand::own(Place::Local(rhs_tmp)),
                    );
                    if let Some(old_val) = old_val {
                        self.builder
                            .push_pre_stmt(PreStmt::DropLocal { local: old_val }, None);
                        // Keep `raw_place` live until AFTER the overwritten `old_val` drops so
                        // NLL `DropIfOwned(raw_place)` never drops the new value before `old_val`!
                        let keep_sr = self.temp(RuntimeTy::Unknown);
                        self.builder.local_decl_mut(keep_sr).meta.may_drop = false;
                        self.builder.assign(
                            Place::local(keep_sr),
                            Rvalue::Use(PreOperand::borrow(raw_place)),
                        );
                    }
                }
                return Ok(());
            }
        }

        // 2. Normal / field / element assignment: Stage 3 handles overwrite drops automatically!
        // For pure compound targets (`a.field = rhs`, `a[i].field = rhs`), evaluate `rhs` before
        // taking the mutable borrow on the target so `rhs` may read it (e.g. `st.free = st.free + 1`,
        // `self.defs[i].status = if (self.defs[i].inhabited) ...`).
        let is_single_segment_path =
            matches!(&self.body.exprs[target], AstExpr::Path(segs) if segs.len() == 1);
        if !is_single_segment_path && self.is_pure_assign_target(target) {
            let rhs_ty = self.expr_ty(value)?;
            let rhs_tir = self
                .tir_expr_type(value)
                .cloned()
                .unwrap_or_else(|_| Tir2Ty::from(&rhs_ty));
            let rhs_tmp = self.checked_temp(rhs_ty.clone());
            self.meta.set_local_tir_ty(rhs_tmp, Some(rhs_tir.clone()));
            self.builder.local_decl_mut(rhs_tmp).meta.is_copy = is_copy_tir_type(self.db, &rhs_tir);
            self.lower_expr_with_mode(value, Place::local(rhs_tmp), AccessMode::Own)?;
            if !self.builder.is_current_terminated() {
                let place = self.lower_lvalue(target)?;
                let mode = self.effective_access_mode(AccessMode::Own, &rhs_tir);
                if let Place::Index {
                    base,
                    index,
                    kind: IndexKind::Map,
                } = place
                {
                    let key_op = self.own_or_copy_place(Place::local(index));
                    self.emit_map_call(
                        PreOperand::borrow_mut(*base),
                        key_op,
                        IndexAccess::Store(PreOperand::place_with_mode(
                            mode,
                            Place::Local(rhs_tmp),
                        )),
                    )?;
                } else {
                    self.assign_value(
                        place,
                        PreOperand::place_with_mode(mode, Place::Local(rhs_tmp)),
                        &rhs_ty,
                    );
                }
            }
            return Ok(());
        }
        let place = self.lower_lvalue(target)?;
        if let Place::Index {
            base,
            index,
            kind: IndexKind::Map,
        } = place
        {
            let rhs_ty = self.expr_ty(value)?;
            let rhs_tir = self
                .tir_expr_type(value)
                .cloned()
                .unwrap_or_else(|_| Tir2Ty::from(&rhs_ty));
            let rhs_tmp = self.checked_temp(rhs_ty);
            self.meta.set_local_tir_ty(rhs_tmp, Some(rhs_tir.clone()));
            self.builder.local_decl_mut(rhs_tmp).meta.is_copy = is_copy_tir_type(self.db, &rhs_tir);
            self.lower_expr_with_mode(value, Place::local(rhs_tmp), AccessMode::Own)?;
            if !self.builder.is_current_terminated() {
                let mode = self.effective_access_mode(AccessMode::Own, &rhs_tir);
                let key_op = self.own_or_copy_place(Place::local(index));
                self.emit_map_call(
                    PreOperand::borrow_mut(*base),
                    key_op,
                    IndexAccess::Store(PreOperand::place_with_mode(mode, Place::Local(rhs_tmp))),
                )?;
            }
            return Ok(());
        }
        self.lower_expr_with_mode(value, place, AccessMode::Own)?;
        Ok(())
    }

    fn is_pure_assign_target(&self, expr_id: AstExprId) -> bool {
        match &self.body.exprs[expr_id] {
            AstExpr::Path(_) | AstExpr::Literal(_) => true,
            AstExpr::MemberAccess { base, .. } => self.is_pure_assign_target(*base),
            AstExpr::Index { base, index } => {
                self.is_pure_assign_target(*base) && self.is_pure_assign_target(*index)
            }
            _ => false,
        }
    }

    fn lower_call_arg_operands_with_callee(
        &mut self,
        expr_id: AstExprId,
        callee: Option<AstExprId>,
        args: &[AstExprId],
        direct_callee: Option<FunctionRef<'db>>,
        has_bound_receiver: bool,
    ) -> Lowered<Vec<PreOperand>> {
        let indirect_param_ownerships: Vec<baml_type::ParamOwnership> = if direct_callee.is_none()
            && let Some(callee) = callee
        {
            if let Ok(callee_ty) = self.tir_expr_type(callee)
                && let Tir2Ty::Function { params, .. } = self.resolve_ty_projections(callee_ty)
            {
                params.iter().map(|p| p.ownership).collect()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let param_ownership_of = |this: &Self, p_idx: usize| -> baml_type::ParamOwnership {
            if let Some(func_ref) = direct_callee {
                baml_compiler2_hir_ty::callable::callable_signature(this.db, func_ref)
                    .params
                    .get(p_idx + usize::from(has_bound_receiver))
                    .map_or(baml_type::ParamOwnership::Look, |p| p.ownership)
            } else {
                indirect_param_ownerships
                    .get(p_idx)
                    .copied()
                    .unwrap_or(baml_type::ParamOwnership::Look)
            }
        };
        let param_needs_slot_ref = |this: &Self, p_idx: usize| -> bool {
            if let Some(func_ref) = direct_callee {
                this.func_ref_param_needs_slot_ref(
                    func_ref,
                    p_idx + usize::from(has_bound_receiver),
                )
            } else {
                indirect_param_ownerships
                    .get(p_idx)
                    .is_some_and(|&o| o == baml_type::ParamOwnership::Mut)
            }
        };

        let param_is_non_escaping_once = |this: &Self, p_idx: usize| -> bool {
            if let Some(func_ref) = direct_callee {
                baml_compiler2_hir_ty::callable::callable_signature(this.db, func_ref)
                    .params
                    .get(p_idx + usize::from(has_bound_receiver))
                    .is_some_and(|p| {
                        p.ownership == baml_type::ParamOwnership::Look
                            && matches!(
                                unfold_alias_head_tir(this.db, &this.resolve_ty_projections(&p.ty)),
                                Tir2Ty::Function {
                                    kind: baml_type::ClosureKind::Once,
                                    ..
                                }
                            )
                    })
            } else if let Some(callee) = callee
                && let Ok(callee_ty) = this.tir_expr_type(callee)
                && let Tir2Ty::Function { params, .. } =
                    unfold_alias_head_tir(this.db, &this.resolve_ty_projections(callee_ty))
            {
                params.get(p_idx).is_some_and(|p| {
                    p.ownership == baml_type::ParamOwnership::Look
                        && matches!(
                            unfold_alias_head_tir(this.db, &this.resolve_ty_projections(&p.ty)),
                            Tir2Ty::Function {
                                kind: baml_type::ClosureKind::Once,
                                ..
                            }
                        )
                })
            } else {
                false
            }
        };

        let param_expected_ty = |this: &Self, p_idx: usize| -> Option<Tir2Ty> {
            if let Some(func_ref) = direct_callee {
                baml_compiler2_hir_ty::callable::callable_signature(this.db, func_ref)
                    .params
                    .get(p_idx + usize::from(has_bound_receiver))
                    .map(|p| p.ty.clone())
            } else if let Some(callee) = callee
                && let Ok(callee_ty) = this.tir_expr_type(callee)
                && let Tir2Ty::Function { params, .. } = this.resolve_ty_projections(callee_ty)
            {
                params.get(p_idx).map(|p| p.ty.clone())
            } else {
                None
            }
        };

        let mut pending_slot_borrows: Vec<(Local, Place, AstExprId)> = Vec::new();
        let mut lower_one_arg = |this: &mut Self,
                                 arg: AstExprId,
                                 use_slot: bool,
                                 param_own: baml_type::ParamOwnership,
                                 is_once_param: bool,
                                 expected_ty: Option<Tir2Ty>|
         -> Lowered<PreOperand> {
            if matches!(this.body.exprs[arg], AstExpr::Lambda(_))
                && let Some(exp_ty) = expected_ty
                && let Ok(arg_ty) = this.tir_expr_type(arg)
                && let Tir2Ty::Function {
                    kind: actual_kind, ..
                } = unfold_alias_head_tir(this.db, &this.resolve_ty_projections(arg_ty))
                && actual_kind != baml_type::ClosureKind::Shared
            {
                let unfolded_exp =
                    unfold_alias_head_tir(this.db, &this.resolve_ty_projections(&exp_ty));
                let expects_shared = match &unfolded_exp {
                    Tir2Ty::Function {
                        kind: baml_type::ClosureKind::Shared,
                        ..
                    } => true,
                    Tir2Ty::Interface(head, _, _) => {
                        let lang = baml_compiler2_hir::package::lang_roots(this.db);
                        baml_type::normalize::function_interface_kind_decl(lang, head)
                            == Some(baml_type::normalize::FunctionInterfaceKind::Exact(
                                baml_type::ClosureKind::Shared,
                            ))
                    }
                    _ => false,
                };
                if expects_shared {
                    this.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::ClosureKindMismatch,
                            message: "closure kind does not fit expected shared function type"
                                .to_string(),
                        },
                        Some(BorrowLocation::Expr(arg)),
                    );
                }
            }
            let pass_mode = this.call_arg_pass_mode(expr_id, arg);
            // Compiler-synthesized ` __tt_parts.push(...)` / ` __tt_values.push(...)` calls
            // inside desugared tagged templates cannot carry source-written `own` marks.
            let is_synthetic_tt_push = matches!(
                &this.body.exprs[expr_id],
                AstExpr::Call { callee, .. }
                    if matches!(
                        &this.body.exprs[*callee],
                        AstExpr::MemberAccess { base, member }
                            if member.as_str() == "push"
                                && matches!(
                                    &this.body.exprs[*base],
                                    AstExpr::Path(p)
                                        if p.segments()
                                            .first()
                                            .is_some_and(|s| s.as_str().starts_with(" __tt_"))
                                )
                    )
            );
            // Check call-site ownership mark rules (`MissingOwnershipMark` / `InvalidOwnershipMark`).
            let arg_is_place = this.expr_resolves_to_place(arg);
            let arg_is_copy = this
                .tir_expr_type(arg)
                .is_ok_and(|t| is_copy_tir_type(this.db, t));
            match (param_own, pass_mode) {
                (
                    baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last,
                    baml_compiler2_ast::PassMode::None,
                ) if arg_is_place && !arg_is_copy && !is_synthetic_tt_push => {
                    this.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::MissingOwnershipMark,
                            message: format!(
                                "callee takes ownership; write `{}` at the call site",
                                baml_words::OWN,
                            ),
                        },
                        Some(BorrowLocation::Expr(arg)),
                    );
                }
                (baml_type::ParamOwnership::Mut, baml_compiler2_ast::PassMode::None)
                    if arg_is_place =>
                {
                    this.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::MissingOwnershipMark,
                            message: format!(
                                "callee takes `{}`; write `{}` at the call site",
                                baml_words::MUT,
                                baml_words::MUT,
                            ),
                        },
                        Some(BorrowLocation::Expr(arg)),
                    );
                }
                (
                    baml_type::ParamOwnership::Look | baml_type::ParamOwnership::Mut,
                    baml_compiler2_ast::PassMode::Own,
                ) => {
                    this.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::InvalidOwnershipMark,
                            message: format!(
                                "unexpected `{}` mark for parameter that does not take `{}`",
                                baml_words::OWN,
                                baml_words::OWN,
                            ),
                        },
                        Some(BorrowLocation::Expr(arg)),
                    );
                }
                (
                    baml_type::ParamOwnership::Look
                    | baml_type::ParamOwnership::Own
                    | baml_type::ParamOwnership::Last,
                    baml_compiler2_ast::PassMode::Mut,
                ) => {
                    this.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::InvalidOwnershipMark,
                            message: format!(
                                "unexpected `{}` mark for parameter that does not take `{}`",
                                baml_words::MUT,
                                baml_words::MUT,
                            ),
                        },
                        Some(BorrowLocation::Expr(arg)),
                    );
                }
                _ => {}
            }
            if use_slot {
                let borrow_place = this.try_place_for_lend(arg)?;
                let sr_op = this.emit_slot_ref_for_place_inner(arg, false, false)?;
                if let Some(sr_l) = sr_op.base_local()
                    && this.builder.local_decl(sr_l).meta.is_synthetic_temp
                    && let Some(bp) = borrow_place
                    && bp.base_local() != Some(sr_l)
                {
                    pending_slot_borrows.push((sr_l, bp, arg));
                }
                return Ok(sr_op);
            }
            let desired_mode = if is_once_param {
                if arg_is_place {
                    let arg_fn_kind = this.tir_expr_type(arg).ok().and_then(|ty| {
                        match unfold_alias_head_tir(this.db, &this.resolve_ty_projections(ty)) {
                            Tir2Ty::Function { kind, .. } => Some(kind),
                            _ => None,
                        }
                    });
                    match arg_fn_kind {
                        Some(baml_type::ClosureKind::Shared) => AccessMode::Borrow,
                        Some(baml_type::ClosureKind::Mut) => AccessMode::BorrowMut,
                        _ => AccessMode::Own,
                    }
                } else {
                    AccessMode::Borrow
                }
            } else {
                match (pass_mode, param_own) {
                    (baml_compiler2_ast::PassMode::Own, _)
                    | (_, baml_type::ParamOwnership::Own | baml_type::ParamOwnership::Last) => {
                        AccessMode::Own
                    }
                    (baml_compiler2_ast::PassMode::Mut, _)
                    | (_, baml_type::ParamOwnership::Mut) => AccessMode::BorrowMut,
                    _ => AccessMode::Borrow,
                }
            };
            let in_view = desired_mode == AccessMode::Borrow;
            let prev_non_esc = this.state.in_non_escaping_once_arg;
            if is_once_param && matches!(this.body.exprs[arg], AstExpr::Lambda(_)) {
                this.state.in_non_escaping_once_arg = true;
            }
            let res = this.with_view_context(in_view, |this| {
                this.lower_to_operand_with_mode(arg, desired_mode)
            });
            this.state.in_non_escaping_once_arg = prev_non_esc;
            res
        };

        let Some(plan) = self.tir_call_plan(expr_id).cloned() else {
            let param_info: Vec<(bool, baml_type::ParamOwnership, bool, Option<Tir2Ty>)> = (0
                ..args.len())
                .map(|i| {
                    (
                        param_needs_slot_ref(self, i),
                        param_ownership_of(self, i),
                        param_is_non_escaping_once(self, i),
                        param_expected_ty(self, i),
                    )
                })
                .collect();
            let res = args
                .iter()
                .zip(param_info)
                .map(|(&a, (use_slot, param_own, is_once, exp_ty))| {
                    lower_one_arg(self, a, use_slot, param_own, is_once, exp_ty)
                })
                .collect::<Lowered<Vec<_>>>()?;
            for (sr_l, bp, arg) in pending_slot_borrows {
                self.builder.push_pre_stmt(
                    PreStmt::BeginBorrow {
                        dest: sr_l,
                        sources: vec![PreOperand::borrow_mut(bp)],
                        is_mut: true,
                        is_lends_result: false,
                    },
                    Some(BorrowLocation::Expr(arg)),
                );
            }
            return Ok(res);
        };

        let provided_args: Vec<_> = plan.provided_args().collect();
        let trace_arg = self.call_trace_arg(expr_id);
        let mut arg_param_info: FxHashMap<
            AstExprId,
            (bool, baml_type::ParamOwnership, bool, Option<Tir2Ty>),
        > = FxHashMap::default();
        for (p_idx, binding) in plan.bindings.iter().enumerate() {
            if let crate::inference_provider::ParamBinding::Provided { arg, .. } = binding {
                arg_param_info.insert(
                    *arg,
                    (
                        param_needs_slot_ref(self, p_idx),
                        param_ownership_of(self, p_idx),
                        param_is_non_escaping_once(self, p_idx),
                        param_expected_ty(self, p_idx),
                    ),
                );
            }
        }

        let mut lowered_args: FxHashMap<AstExprId, PreOperand> = FxHashMap::default();
        for &arg in args {
            if provided_args.contains(&arg) || trace_arg == Some(arg) {
                let (use_slot, param_own, is_once, exp_ty) = arg_param_info
                    .get(&arg)
                    .cloned()
                    .unwrap_or((false, baml_type::ParamOwnership::Look, false, None));
                let op = lower_one_arg(self, arg, use_slot, param_own, is_once, exp_ty)?;
                lowered_args.insert(arg, op);
            }
        }
        for (sr_l, bp, arg) in pending_slot_borrows {
            self.builder.push_pre_stmt(
                PreStmt::BeginBorrow {
                    dest: sr_l,
                    sources: vec![PreOperand::borrow_mut(bp)],
                    is_mut: true,
                    is_lends_result: false,
                },
                Some(BorrowLocation::Expr(arg)),
            );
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
                    Ok(PreOperand::Constant(Constant::OmittedArg))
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

    fn expr_is_lends_value(&self, expr_id: AstExprId) -> bool {
        match &self.body.exprs[expr_id] {
            AstExpr::Call { .. } | AstExpr::OptionalCall { .. } => self.call_expr_is_lends(expr_id),
            AstExpr::Block {
                tail_expr: Some(t), ..
            } => self.expr_is_lends_value(*t),
            AstExpr::If {
                then_branch,
                else_branch: Some(eb),
                ..
            } => self.expr_is_lends_value(*then_branch) && self.expr_is_lends_value(*eb),
            AstExpr::IfLet {
                then_branch,
                else_branch: Some(eb),
                ..
            } => self.expr_is_lends_value(*then_branch) && self.expr_is_lends_value(*eb),
            AstExpr::Match { arms, .. } => {
                !arms.is_empty()
                    && arms
                        .iter()
                        .all(|a| self.expr_is_lends_value(self.body.match_arms[*a].body))
            }
            AstExpr::OptionalChain { expr } | AstExpr::Upcast { base: expr, .. } => {
                self.expr_is_lends_value(*expr)
            }
            AstExpr::Binary {
                op: AstBinaryOp::NullCoalesce,
                lhs,
                rhs,
            } => self.expr_is_lends_value(*lhs) && self.expr_is_lends_value(*rhs),
            _ => false,
        }
    }

    fn check_borrow_init_surface_rules(&mut self, expr_id: AstExprId, loc: Option<BorrowLocation>) {
        match self.body.exprs[expr_id].clone() {
            AstExpr::Block {
                tail_expr: Some(t), ..
            } => self.check_borrow_init_surface_rules(t, loc),
            AstExpr::If {
                then_branch,
                else_branch,
                ..
            }
            | AstExpr::IfLet {
                then_branch,
                else_branch,
                ..
            } => {
                self.check_borrow_init_surface_rules(then_branch, loc);
                if let Some(eb) = else_branch {
                    self.check_borrow_init_surface_rules(eb, loc);
                }
            }
            AstExpr::Match { arms, .. } => {
                for a in arms {
                    let body = self.body.match_arms[a].body;
                    self.check_borrow_init_surface_rules(body, loc);
                }
            }
            AstExpr::Call { .. } | AstExpr::OptionalCall { .. } => {
                if !self.call_expr_is_lends(expr_id)
                    && let Ok(init_tir) = self.tir_expr_type(expr_id)
                    && crate::borrow_ctx::tir_type_is_drop_class(self.db, init_tir)
                {
                    self.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::DropClassWithBorrow,
                            message: format!(
                                "binding an owned `baml.{}` value requires `{}`, not `{}`",
                                baml_words::DROP_INTERFACE,
                                baml_words::OWN,
                                baml_words::BORROW,
                            ),
                        },
                        loc,
                    );
                }
            }
            AstExpr::MemberAccess { .. }
            | AstExpr::Index { .. }
            | AstExpr::OptionalMemberAccess { .. }
            | AstExpr::OptionalIndex { .. }
                if !self.expr_resolves_to_place(expr_id) =>
            {
                let mut root_base = expr_id;
                while let AstExpr::MemberAccess { base, .. }
                | AstExpr::Index { base, .. }
                | AstExpr::OptionalMemberAccess { base, .. }
                | AstExpr::OptionalIndex { base, .. }
                | AstExpr::OptionalChain { expr: base } = &self.body.exprs[root_base]
                {
                    root_base = *base;
                }
                if !self.expr_resolves_to_place(root_base)
                    && !self.expr_is_lends_value(root_base)
                    && let Ok(root_tir) = self.tir_expr_type(root_base)
                    && crate::borrow_ctx::tir_type_may_drop(self.db, root_tir)
                {
                    self.builder.push_pre_stmt(
                        PreStmt::SurfaceError {
                            id: baml_compiler2_borrowck::DiagnosticId::BorrowOfTemporary,
                            message: "name what this came from first".to_string(),
                        },
                        loc,
                    );
                }
            }
            _ => {}
        }
    }

    fn call_expr_is_lends(&self, expr_id: AstExprId) -> bool {
        if let Some((c, direct)) = self.call_expr_direct_callee(expr_id) {
            if let Some(func_ref) = direct
                && baml_compiler2_hir_ty::callable::callable_signature(self.db, func_ref)
                    .lends
                    .is_some()
            {
                return true;
            }
            if let Ok(Tir2Ty::Function { lends: Some(_), .. }) = self.tir_expr_type(c) {
                return true;
            }
        }
        false
    }

    fn call_expr_direct_callee(
        &self,
        expr_id: AstExprId,
    ) -> Option<(AstExprId, Option<FunctionRef<'db>>)> {
        match &self.body.exprs[expr_id] {
            AstExpr::Call { callee, .. } | AstExpr::OptionalCall { callee, .. } => {
                let direct = match self.tir_resolution(*callee) {
                    Some(crate::inference_provider::MemberResolution::Method {
                        callee: mc,
                        ..
                    }) => mc.callable(self.db),
                    Some(crate::inference_provider::MemberResolution::Free { .. }) => self
                        .tir_resolution(*callee)
                        .and_then(|r| r.callable(self.db)),
                    _ => self.path_callee_func_loc(*callee).map(DeclRef::Source),
                };
                Some((*callee, direct))
            }
            AstExpr::Upcast { base, .. } | AstExpr::OptionalChain { expr: base } => {
                self.call_expr_direct_callee(*base)
            }
            _ => None,
        }
    }

    fn expr_is_lends_mut_call(&self, expr_id: AstExprId) -> bool {
        self.call_expr_direct_callee(expr_id)
            .is_some_and(|(callee, direct)| self.call_lends_ret_mut(callee, direct) == Some(true))
    }

    fn func_ref_lends_ret_mut(&self, func_ref: FunctionRef<'db>) -> Option<bool> {
        let sig = baml_compiler2_hir_ty::callable::callable_signature(self.db, func_ref);
        let lends = sig.lends.as_ref()?;
        let is_rust_direct = match func_ref {
            DeclRef::Source(fl) => matches!(
                baml_compiler2_hir::body::function_body(self.db, fl),
                FunctionBody::Builtin(
                    baml_compiler2_ast::BuiltinKind::Vm | baml_compiler2_ast::BuiltinKind::Io
                )
            ),
            DeclRef::External(ext) => {
                let row = extern_function_row(self.db, ext);
                matches!(
                    row.builtin_kind,
                    Some(baml_compiler2_ast::BuiltinKind::Vm | baml_compiler2_ast::BuiltinKind::Io)
                )
            }
        };
        if is_rust_direct {
            return None;
        }
        Some(lends.ret_mut)
    }

    fn call_lends_ret_mut(
        &self,
        callee: AstExprId,
        direct: Option<FunctionRef<'db>>,
    ) -> Option<bool> {
        if let Some(func_ref) = direct {
            return self.func_ref_lends_ret_mut(func_ref);
        }
        if let Ok(Tir2Ty::Function { lends: Some(l), .. }) = self.tir_expr_type(callee) {
            return Some(l.ret_mut);
        }
        None
    }

    fn expr_borrows_in_dynamic_arg(&self, expr_id: AstExprId) -> bool {
        match &self.body.exprs[expr_id] {
            AstExpr::Upcast { base: inner, .. } => self.expr_borrows_in_dynamic_arg(*inner),
            AstExpr::Block { stmts, tail_expr } if stmts.is_empty() => {
                tail_expr.is_some_and(|t| self.expr_borrows_in_dynamic_arg(t))
            }
            AstExpr::Path(_) | AstExpr::MemberAccess { .. } | AstExpr::Index { .. } => {
                self.expr_resolves_to_place(expr_id)
            }
            AstExpr::Call { callee, .. } | AstExpr::OptionalCall { callee, .. } => {
                self.call_has_lends(*callee)
            }
            AstExpr::Object { members, .. } => members.iter().any(|m| match m {
                AstObjectMember::Field(f) => {
                    f.mode != baml_compiler2_ast::PassMode::Own
                        && self.expr_borrows_in_dynamic_arg(f.value)
                }
                AstObjectMember::Spread(s) => self.expr_borrows_in_dynamic_arg(*s),
            }),
            AstExpr::Array { elements } => elements.iter().any(|e| match e {
                AstArrayElement::Item { expr, mode } => {
                    *mode != baml_compiler2_ast::PassMode::Own
                        && self.expr_borrows_in_dynamic_arg(*expr)
                }
                AstArrayElement::Spread(s) => self.expr_borrows_in_dynamic_arg(*s),
            }),
            AstExpr::Tuple { elements } => elements
                .iter()
                .any(|e| self.expr_borrows_in_dynamic_arg(*e)),
            AstExpr::Map { members } => members.iter().any(|e| match e {
                AstMapMember::Entry(entry) => {
                    entry.mode != baml_compiler2_ast::PassMode::Own
                        && self.expr_borrows_in_dynamic_arg(entry.value)
                }
                AstMapMember::Spread(s) => self.expr_borrows_in_dynamic_arg(*s),
            }),
            AstExpr::Lambda(lambda) => {
                let has_explicit_own_captures = !lambda.captures.is_empty()
                    && lambda
                        .captures
                        .iter()
                        .all(|c| c.mode == baml_compiler2_ast::CaptureMode::Own);
                if has_explicit_own_captures {
                    return false;
                }
                let index = file_semantic_index(self.db, self.file);
                let Some(lambda_scope) = self.lambda_scope_for_expr(expr_id) else {
                    return false;
                };
                self.scope_captures_outer_binding(index, lambda_scope)
            }
            _ => false,
        }
    }

    fn call_has_lends(&self, callee: AstExprId) -> bool {
        if let Some(res) = self.tir_resolution(callee)
            && let Some(func) = res.callable(self.db)
        {
            return baml_compiler2_hir_ty::callable::callable_signature(self.db, func)
                .lends
                .is_some();
        }
        if let Ok(ty) = self.tir_expr_type(callee) {
            let unfolded = unfold_alias_head_tir(self.db, ty);
            if let Tir2Ty::Function { lends, .. } = unfolded {
                return lends.is_some();
            }
        }
        false
    }

    fn lambda_scope_for_expr(&self, expr_id: AstExprId) -> Option<FileScopeId> {
        let index = file_semantic_index(self.db, self.file);
        let key = self.expr_metadata_key(expr_id);
        index.expression_scope(key)
    }

    fn scope_captures_outer_binding(
        &self,
        index: &baml_compiler2_hir::semantic_index::FileSemanticIndex<'db>,
        lambda_scope: FileScopeId,
    ) -> bool {
        let scope = &index.scopes[lambda_scope.index() as usize];
        let start = lambda_scope.index();
        let end = scope.descendants.end.index();
        index.expr_scopes.iter().any(|(key, es)| {
            let idx = es.index();
            if idx < start || idx >= end {
                return false;
            }
            let eid = key.expr;
            if let AstExpr::Path(segs) = &self.body.exprs[eid]
                && let Some(first) = segs.first()
                && let Some(bid) = self.binding_id_for_path(eid, first)
            {
                let b_scope = bid.scope.index();
                return b_scope < start || b_scope >= end;
            }
            false
        })
    }

    fn try_place_for_lend(&mut self, value: AstExprId) -> Lowered<Option<Place>> {
        if let Some(p) = self.try_direct_place(value) {
            return Ok(Some(p));
        }
        match self.body.exprs[value].clone() {
            AstExpr::Upcast { base: inner, .. } => self.try_place_for_lend(inner),
            AstExpr::Block { stmts, tail_expr } if stmts.is_empty() => {
                if let Some(tail) = tail_expr {
                    self.try_place_for_lend(tail)
                } else {
                    Ok(None)
                }
            }
            AstExpr::Path(segments) if !segments.is_empty() => {
                if let Some(global_local) = self.load_value_base(value)? {
                    return Ok(Some(Place::Local(global_local)));
                }
                let Some(bid) = self.binding_id_for_path(value, &segments[0]) else {
                    return Ok(None);
                };
                let Some(mut cur_place) = self.binding_place(bid) else {
                    return Ok(None);
                };
                let Some(mut cur_ty) = self.binding_tir_types.get(&bid).cloned() else {
                    return Ok(Some(cur_place));
                };
                for seg in segments.iter().skip(1) {
                    let unfolded = unfold_alias_head_tir(self.db, &cur_ty);
                    match unfolded {
                        Tir2Ty::Class(decl, args) => {
                            let Some(cls) = layout::class_ref_of(self.db, &decl) else {
                                return Ok(None);
                            };
                            let Some(slot) = layout::class_field_index(self.db, cls, seg) else {
                                return Ok(None);
                            };
                            let slot_usize = usize::try_from(slot).unwrap_or(0);
                            cur_place = Place::Field {
                                base: Box::new(cur_place),
                                field: slot_usize,
                            };
                            let fields = layout::class_fields(self.db, cls);
                            let Some((_, raw_fty)) = fields.get(slot_usize) else {
                                return Ok(None);
                            };
                            let params = layout::class_generic_params(self.db, cls);
                            let bindings = baml_type_runtime::bind_type_vars(&params, &args);
                            cur_ty = if bindings.is_empty() {
                                raw_fty.clone()
                            } else {
                                baml_type_runtime::substitute_ty(raw_fty, &bindings)
                            };
                        }
                        Tir2Ty::Tuple(elems) => {
                            let Ok(idx) = seg.as_str().parse::<usize>() else {
                                return Ok(None);
                            };
                            cur_place = Place::Field {
                                base: Box::new(cur_place),
                                field: idx,
                            };
                            cur_ty = elems.get(idx).cloned().unwrap_or(Tir2Ty::Unknown);
                        }
                        _ => return Ok(None),
                    }
                }
                Ok(Some(cur_place))
            }
            AstExpr::MemberAccess { base, member } => {
                let Some(base_place) = self.try_place_for_lend(base)? else {
                    return Ok(None);
                };
                let base_tir = self.resolve_ty_projections(self.tir_expr_type(base)?);
                let unfolded = unfold_alias_head_tir(self.db, &base_tir);
                if let Tir2Ty::Class(decl, _) = unfolded
                    && let Some(cls) = layout::class_ref_of(self.db, &decl)
                    && let Some(slot) = layout::class_field_index(self.db, cls, &member)
                {
                    return Ok(Some(Place::Field {
                        base: Box::new(base_place),
                        field: usize::try_from(slot).unwrap_or(0),
                    }));
                }
                Ok(None)
            }
            AstExpr::Index { base, index } => {
                let Some(base_place) = self.try_place_for_lend(base)? else {
                    return Ok(None);
                };
                let base_ty = self.expr_ty(base)?;
                let kind = self.index_kind_of(&base_ty);
                let idx_ty = self.expr_ty(index)?;
                let idx_op = self.lower_index_operand(index)?;
                let idx_local = self.operand_to_local(idx_op, idx_ty);
                Ok(Some(Place::Index {
                    base: Box::new(base_place),
                    index: idx_local,
                    kind,
                }))
            }
            _ => Ok(None),
        }
    }

    fn lower_lend_stmt(&mut self, value: AstExprId) -> Lowered<()> {
        let is_mut = self.state.lends_ret_mut == Some(true);
        let is_fresh = !self.expr_resolves_to_place(value);
        // Check if `value` is a single-segment binding whose `LocalKind` is `Exclusive` (view / lends result):
        let exclusive_local: Option<Local> = if let AstExpr::Path(segs) = &self.body.exprs[value]
            && segs.len() == 1
            && let Some(bid) = self.binding_id_for_path(value, &segs[0])
            && let Some(&local) = self.state.binding_locals.get(&bid)
            && self.builder.local_decl(local).meta.kind == LocalKind::Exclusive
        {
            Some(local)
        } else {
            None
        };

        if is_mut {
            let (kind, lent_op) = if let Some(excl) = exclusive_local {
                (
                    LendKind::MoveExclusive(excl),
                    PreOperand::exclusive(self.value_place(excl)),
                )
            } else if self.expr_is_lends_mut_call(value)
                && let ty = self.expr_ty(value)?
                && let Some(sr_local) = self.lower_lends_mut_raw_slot_ref(value, ty)?
            {
                (
                    LendKind::MoveExclusive(sr_local),
                    PreOperand::exclusive(Place::Local(sr_local)),
                )
            } else if is_fresh {
                let sr_op = self.emit_slot_ref_for_place_inner(value, false, true)?;
                if let Some(sr_local) = sr_op.base_local() {
                    self.builder.local_decl_mut(sr_local).meta.kind = LocalKind::Exclusive;
                    self.builder.local_decl_mut(sr_local).meta.is_mut_binding = true;
                    self.builder.local_decl_mut(sr_local).meta.owns_fresh = true;
                    (
                        LendKind::MoveExclusive(sr_local),
                        PreOperand::exclusive(Place::Local(sr_local)),
                    )
                } else {
                    (LendKind::Borrow(Place::Local(Local(0))), sr_op)
                }
            } else {
                let place = self
                    .try_place_for_lend(value)?
                    .unwrap_or(Place::Local(Local(0)));
                let sr_op = self.emit_slot_ref_for_place_inner(value, false, true)?;
                (LendKind::Borrow(place), sr_op)
            };
            self.emit_pre_defer_and_scope_exits_to_depth(0);
            self.builder.lend(kind, lent_op);
            self.enter_dead_block();
            return Ok(());
        }

        // Non-mut `lend`:
        let (kind, val_op) = if let Some(excl) = exclusive_local {
            (
                LendKind::MoveExclusive(excl),
                PreOperand::exclusive(self.value_place(excl)),
            )
        } else if let Some(place) = self.try_place_for_lend(value)? {
            let op = self.with_view_context(true, |this| {
                this.lower_to_operand_with_mode(value, AccessMode::Borrow)
            })?;
            (LendKind::Borrow(place), op)
        } else if is_fresh {
            let ty = self.expr_ty(value)?;
            let tmp = self.checked_temp(ty);
            self.builder.local_decl_mut(tmp).meta.kind = LocalKind::Exclusive;
            self.builder.local_decl_mut(tmp).meta.owns_fresh = true;
            self.with_view_context(true, |this| this.lower_expr(value, Place::local(tmp)))?;
            (
                LendKind::MoveExclusive(tmp),
                PreOperand::exclusive(Place::Local(tmp)),
            )
        } else {
            let op = self.with_view_context(true, |this| {
                this.lower_to_operand_with_mode(value, AccessMode::Borrow)
            })?;
            let lend_place = op.place().cloned().unwrap_or(Place::Local(Local(0)));
            (LendKind::Borrow(lend_place), op)
        };
        self.emit_pre_defer_and_scope_exits_to_depth(0);
        self.builder.lend(kind, val_op);
        self.enter_dead_block();
        Ok(())
    }

    fn lower_drop_stmt(&mut self, target: AstExprId) {
        let AstExpr::Path(segments) = &self.body.exprs[target] else {
            return;
        };
        if segments.len() != 1 {
            return;
        }
        let name = segments[0].clone();
        let Some(binding_id) = self.binding_id_for_path(target, &name) else {
            return;
        };
        if let Some(&local) = self.state.binding_locals.get(&binding_id) {
            self.builder.push_pre_stmt(
                PreStmt::DropLocal { local },
                Some(BorrowLocation::Expr(target)),
            );
        }
    }

    fn try_lower_reflect_is_owned_call(
        &mut self,
        _expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<bool> {
        if args.len() != 1 {
            return Ok(false);
        }
        let direct = match self.inference().callee_resolution(callee) {
            Some(crate::inference_provider::MemberResolution::Free { func }) => Some(*func),
            _ => self.path_callee_func_loc(callee).map(DeclRef::Source),
        };
        let Some(func) = direct else {
            return Ok(false);
        };
        if lang_function(self.db, baml_base::LangPackage::Reflect, &[], "is_owned") != Some(func) {
            return Ok(false);
        }

        let arg = args[0];
        let mut unwrapped = arg;
        while let AstExpr::Upcast { base, .. } = self.body.exprs[unwrapped] {
            unwrapped = base;
        }
        if let AstExpr::Path(segments) = &self.body.exprs[unwrapped]
            && segments.len() == 1
            && let Some(bid) = self.binding_id_for_path(unwrapped, &segments[0])
        {
            if let Some(&local) = self.state.binding_locals.get(&bid)
                && self.meta.place_alias_locals.contains_key(&local)
            {
                let arg_ty = self.expr_ty(arg)?;
                self.assign_constant(
                    dest.clone(),
                    Constant::Bool(runtime_ty_is_always_copy(&arg_ty)),
                );
                return Ok(true);
            }
            if self.state.borrowed_params.contains(&bid) {
                let arg_ty = self.expr_ty(arg)?;
                self.assign_constant(
                    dest.clone(),
                    Constant::Bool(runtime_ty_is_always_copy(&arg_ty)),
                );
                return Ok(true);
            }
            if self.binding_slot_ref_ty(bid).is_some()
                && let Some(raw_place) = self.binding_place(bid)
            {
                let arg_ty = self.expr_ty(arg)?;
                if runtime_ty_is_always_copy(&arg_ty) {
                    self.assign_constant(dest.clone(), Constant::Bool(true));
                    return Ok(true);
                }
                let res_tmp = self.temp(RuntimeTy::Bool);
                self.builder.assign(
                    Place::local(res_tmp),
                    Rvalue::Heap {
                        op: InlineHeapOp::Pure(PureHeapOp::IsOwned),
                        args: vec![PreOperand::borrow(raw_place)],
                    },
                );
                self.assign_value(
                    dest.clone(),
                    PreOperand::copy(Place::Local(res_tmp)),
                    &RuntimeTy::Bool,
                );
                return Ok(true);
            }
        }

        let arg_op = self.with_view_context(true, |this| {
            this.lower_to_operand_with_mode(arg, AccessMode::Borrow)
        })?;
        let res_tmp = self.temp(RuntimeTy::Bool);
        self.builder.assign(
            Place::local(res_tmp),
            Rvalue::Heap {
                op: InlineHeapOp::Pure(PureHeapOp::IsOwned),
                args: vec![arg_op],
            },
        );
        self.assign_value(
            dest.clone(),
            PreOperand::copy(Place::Local(res_tmp)),
            &RuntimeTy::Bool,
        );
        Ok(true)
    }

    fn try_lower_explicit_drop_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        callee_expr: &AstExpr,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<bool> {
        if !args.is_empty() {
            return Ok(false);
        }
        let is_drop_call = match self.tir_resolution(callee) {
            Some(crate::inference_provider::MemberResolution::Method {
                callee:
                    MethodCallee::Concrete {
                        impl_block, func, ..
                    },
                receiver: Receiver::Bound,
            }) => {
                layout::impl_is_drop(self.db, *impl_block)
                    && match func {
                        DeclRef::Source(fl) => {
                            baml_compiler2_hir::item_data::function_data(self.db, *fl)
                                .name
                                .as_str()
                                == baml_words::DROP_METHOD
                        }
                        DeclRef::External(ext) => {
                            extern_function_row(self.db, *ext).name.as_str()
                                == baml_words::DROP_METHOD
                        }
                    }
            }
            Some(crate::inference_provider::MemberResolution::Method {
                callee:
                    MethodCallee::Virtual {
                        interface, method, ..
                    },
                receiver: Receiver::Bound,
            }) => {
                layout::interface_is_drop(self.db, *interface)
                    && method.as_str() == baml_words::DROP_METHOD
            }
            _ => false,
        };
        if !is_drop_call {
            return Ok(false);
        }

        let target_local = match callee_expr {
            AstExpr::MemberAccess { base, .. } => {
                if let AstExpr::Path(segs) = &self.body.exprs[*base]
                    && segs.len() == 1
                    && let Some(bid) = self.binding_id_for_path(*base, &segs[0])
                    && let Some(&local) = self.state.binding_locals.get(&bid)
                {
                    local
                } else {
                    let recv_ty = self.expr_ty(*base)?;
                    let tmp = self.checked_temp(recv_ty);
                    self.lower_expr_with_mode(*base, Place::local(tmp), AccessMode::Own)?;
                    tmp
                }
            }
            AstExpr::Path(segments) if segments.len() >= 2 => {
                if segments.len() == 2
                    && let Some(bid) = self.binding_id_for_path(callee, &segments[0])
                    && let Some(&local) = self.state.binding_locals.get(&bid)
                {
                    local
                } else {
                    let recv_segs = &segments[..segments.len() - 1];
                    let op = self.path_receiver_operand(callee, recv_segs)?;
                    let ty = if recv_segs.len() == 1 {
                        self.path_base_ty(callee).ok_or_else(|| {
                            self.internal_error(
                                "no type recorded for the destructor receiver",
                                callee,
                            )
                        })?
                    } else {
                        self.path_receiver_ty(callee, recv_segs)?
                    };
                    self.operand_to_local(op, ty)
                }
            }
            _ => return Ok(false),
        };

        self.builder.push_pre_stmt(
            PreStmt::DropLocal {
                local: target_local,
            },
            Some(BorrowLocation::Expr(expr_id)),
        );
        if !self.builder.is_current_terminated() {
            self.assign_constant(dest.clone(), Constant::Null);
        }
        Ok(true)
    }
}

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
    inference_provider::{InferenceRoot, MethodCallee, Receiver},
    ir::{
        AggregateKind, BasicBlock, BinOp, BlockId, Constant, IndexKind, IntrinsicOp, Landing,
        Local, LocalDecl, LogLevel, MirFunction, MirFunctionBody, MirFunctionKind,
        MirInternalError, Operand, OperandKind, Place, Rvalue, Statement, StatementKind, SwitchKey,
        SyntheticKind, Terminator, TypeTest,
    },
    optimize::{self, contract},
};

/// Compiler-side `DeclName`-headed types used throughout lowering's type
/// reasoning before interning into `baml_bcu::mir`'s `TypeDefId`-headed MIR
/// nodes via `ModuleInterner`.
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

/// Classifies what kind of switch a match/catch expression lowers to.
///
/// `Integer` and `EnumDiscriminant` are currently implemented.
/// `TypeTag` dispatches class-type and primitive-type match arms via runtime
/// type tags, using `Rvalue::TypeTag` for the switch operand.
enum SwitchKind {
    Integer,
    EnumDiscriminant(DeclName),
    TypeTag,
}

/// What happens in the otherwise block of a switch.
#[derive(Clone, Copy)]
enum SwitchOtherwise {
    /// Match expression: goto join (non-exhaustive) or unreachable (exhaustive).
    Match { is_exhaustive: bool },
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

/// The bindings a catch clause names, each by the pattern that binds it:
/// `e` and `trace` of `catch (e, trace)`. Every arm creates them anew.
#[derive(Clone, Copy)]
struct CatchBindings {
    error: Option<AstPatId>,
    stack_trace: Option<AstPatId>,
}

struct LoopContext {
    break_target: BlockId,
    continue_target: BlockId,
    /// Depth of `defer_stack` at loop entry (BEP-042). `break`/`continue`
    /// replay the defers declared inside the loop body so far (down to this
    /// depth) before jumping.
    defer_depth: usize,
}

/// A `defer` body armed in the scope being lowered (BEP-042), with the
/// handler in force where it was armed. Every copy of the body — the inline
/// replays at the non-throwing exits and the landing pad — unwinds to that
/// handler: the pad of the defer armed before it, or the enclosing `catch`.
/// Never to its own pad, and never to the pad of a defer armed after it.
#[derive(Clone, Copy)]
struct ArmedDefer {
    /// The body, an inline `Expr::Block`.
    body: AstExprId,
    /// `MirBuilder::unwind()` at arming.
    unwind: Option<BlockId>,
}

// ─── Type conversion: TIR RuntimeTy → baml_type::RuntimeTy ────────────────────────────────

use baml_type::{FunctionParamTy as Tir2FunctionParamTy, Ty as Tir2Ty};

/// Build the [`ResolvedAliases`] type-alias environment for a package: every
/// alias visible to it (its own plus its dependency closure's), whichever lane
/// each package is served from — `hir_ty`'s one alias environment
/// (`interfaces::package_resolved_aliases`). The pure erasure that consumes it
/// lives in `baml_type` ([`ResolvedAliases::convert`]), wrapped compiler-side
/// by `convert_tir_ty_for_runtime`; only this db-querying constructor stays
/// compiler-side. An alias this environment is missing cannot be classified
/// (recursive → pooled as a declaration) or expanded (non-recursive →
/// inlined) — it survives as a name nothing declares, which `lower_to_runtime`
/// rejects.
#[salsa::tracked(returns(ref))]
pub fn resolved_aliases_for_package(
    db: &dyn crate::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageAliases {
    PackageAliases(ResolvedAliases::from_aliases(
        baml_compiler2_hir_ty::interfaces::package_resolved_aliases(db, pkg_id).clone(),
    ))
}

/// A package's memoized alias environment ([`resolved_aliases_for_package`]).
/// `baml_type` owns [`ResolvedAliases`] and knows nothing of salsa; this
/// wrapper is what makes it a query value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageAliases(pub ResolvedAliases);

impl std::ops::Deref for PackageAliases {
    type Target = ResolvedAliases;

    fn deref(&self) -> &ResolvedAliases {
        &self.0
    }
}

// ─── RuntimeTy → TyTemplate conversion for already-resolved RuntimeTy values ──────────────

/// Lower a type expression, treating the `bindings` map's keys as the in-scope type variables,
/// then substitute those bindings. Threads the in-scope typevar `bounds` so a `T.member`
/// projection resolves through `T`'s bound rather than erasing to `unknown`. Replaces the
/// removed `lower_type_expr_with_generics` (a bare lower-then-substitute that dropped bounds);
/// `bounds` is required, so bound-erasure is unrepresentable at the call sites.
fn lower_ty_with_bindings<'db>(
    db: &'db dyn crate::Db,
    expr: &baml_compiler2_ast::TypeExpr,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace_path: &[Name],
    bindings: &FxHashMap<ParamTy, Tir2Ty>,
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> Tir2Ty {
    // The AST node lowers through hir's firewall into a scratch store,
    // then through hir_ty's ONE type-lowering road (S16: MIR's
    // declaration-site lowering re-pointed off TIR). Errors are the
    // sentinel in the lowered type, not a diag side-channel (S17's).
    let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
    let id = builder.lower(expr);
    let (store, _spans) = builder.finish();
    lower_ref_with_bindings(db, &store, id, pkg_items, namespace_path, bindings, bounds)
}

/// The `TypeRef`-arena twin of [`lower_ty_with_bindings`], for callers holding
/// firewall data (`*_data(…).type_refs` + a `TypeRefId`) rather than an AST node.
/// Identical behavior — lowers through `lower_type_ref` instead of `lower_type_expr`.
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

/// The IN-SCOPE twins of the binding wrappers above: explicit frame, no
/// substitution - the same `hir_ty` road for sites that keep their type
/// variables rigid (turbofish args, annotations, dispatch targets).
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

/// [`lower_ref_in_scope`] at an explicit position - for `implements` /
/// dispatch targets, which are constraint heads (written pins only, no
/// existential completeness demands).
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

/// The AST twin of [`lower_ref_in_scope`] (scratch firewall store).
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

/// A type test of `template`, stated by declaration where it is nominal: a
/// class or an enum is tested by the declaration its head names. `None` when
/// a head names no declaration in this compilation.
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

/// Whether `ty` is a builtin type whose components are all builtin
/// (primitives, literals, `null`, `type`, and arrays and maps of those), so
/// no package can give it, or anything inside it, an implementation of its
/// own.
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
    /// A string renders as itself.
    Itself,
    /// An `int`, `float`, `bool` or `null` renders through
    /// `baml._to_string_primitive`.
    Formatted,
}

/// The [`PrimitiveRendering`] of every value of checked type `ty`, or `None`
/// when `ty` admits a value that is not a primitive, or a union mixes the two
/// renderings.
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

/// Resolve a written interface reference to its declaration: the `hir_ty`
/// lowering road (written pins only) plus the facts definition lookup.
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
    match baml_compiler2_hir_ty::facts::Facts::new(db).definition_of(&qtn) {
        Some(baml_compiler2_hir::contributions::Definition::Interface(loc)) => Some(loc),
        _ => None,
    }
}

/// A definition's head: its declaring file's package and namespace plus
/// the short name.
fn qualify_def(
    db: &dyn crate::Db,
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

/// Whether `ty` contains an associated-type projection node at any depth.
///
/// The companion of [`baml_type_runtime::contains_typevar`] for the
/// other symbolic node kind: `contains_typevar` sees a projection only through
/// its base/interface *type variables*, so a projection whose base is already
/// concrete (`(int as Foo).Assoc` left unresolved by inference) slips past it.
/// Template lowering must route either symbolic kind through the structured
/// template arms rather than asserting realizedness.
fn tir_contains_projection(ty: &Tir2Ty) -> bool {
    match ty {
        Tir2Ty::AssociatedTypeProjection { .. } => true,
        Tir2Ty::List(inner) => tir_contains_projection(inner),
        Tir2Ty::Map {
            key: k, value: v, ..
        } => tir_contains_projection(k) || tir_contains_projection(v),
        Tir2Ty::Union(members) | Tir2Ty::Tuple(members) => {
            members.iter().any(tir_contains_projection)
        }
        Tir2Ty::Class(_, type_args) => type_args.iter().any(tir_contains_projection),
        Tir2Ty::Interface(_, type_args, associated_bindings) => {
            type_args.iter().any(tir_contains_projection)
                || associated_bindings
                    .iter()
                    .any(|(_, ty)| tir_contains_projection(ty))
        }
        Tir2Ty::Future(value, error) => {
            tir_contains_projection(value) || tir_contains_projection(error)
        }
        Tir2Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .any(|param| tir_contains_projection(&param.ty))
                || tir_contains_projection(ret)
                || tir_contains_projection(throws)
        }
        _ => false,
    }
}

/// Whether `ty` contains any symbolic node — a type variable or an
/// associated-type projection — that has no realized runtime form and must be
/// lowered through the structured template arms.
fn tir_contains_symbolic(ty: &Tir2Ty) -> bool {
    baml_type_runtime::contains_typevar(ty) || tir_contains_projection(ty)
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
        // An associated type is never a frame slot (`function_generic_frame`):
        // `Self.X` stays a structured projection over the `Self` slot and
        // reduces through the resolver at use. Looking `X` up in the layout by
        // NAME would hand a same-named parameter appended after the frame — a
        // block-scoped `type X = …` — the implementor's binding.
        Tir2Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } => {
            // Always a projection template, never a frame slot: associated
            // types are not frame slots, so a `Self.X` here has no slot to
            // reference. (A name-based slot shortcut for `member` lived
            // here from the slotted era; after de-slotting it could only ever
            // match a GENERIC that happens to share the member's name —
            // `function pick<Item>(...) -> Self.Item` — silently substituting
            // the own generic for the projection.)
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
        Tir2Ty::Class(qtn, type_args) => {
            if mode == TemplateMode::Pattern || type_args.iter().any(tir_contains_symbolic) {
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
                || type_args.iter().any(tir_contains_symbolic)
                || associated_bindings
                    .iter()
                    .any(|(_, ty)| tir_contains_symbolic(ty))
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

/// The checker → MIR crossing for one package: alias expansion, with every
/// head kept as the declaration's identity. It also renders a head
/// canonically ([`Self::wire`]) for the places that SHOW one — operand
/// metadata, a dump, a message — and for nothing else: no declaration is
/// ever resolved from a rendering.
#[derive(Clone, Copy)]
pub struct RuntimeLowering<'a> {
    pub aliases: &'a ResolvedAliases,
    pub db: &'a dyn crate::Db,
}

impl<'a> RuntimeLowering<'a> {
    /// The crossing for `root`'s declarations: its memoized alias
    /// environment.
    pub fn of(db: &'a dyn crate::Db, root: baml_base::SourceRoot) -> Self {
        Self {
            aliases: &resolved_aliases_for_package(db, root).0,
            db,
        }
    }

    /// A compile-time type as MIR carries it: aliases expanded, every head
    /// still the declaration's identity.
    pub fn convert(&self, ty: &Tir2Ty) -> RuntimeTy {
        self.aliases.convert(ty)
    }

    /// A compile-time head rendered canonically, packed into a wire name for
    /// printers that take one ([`Viewpoint::wire_head`]): what operand
    /// metadata and a dump say. Never an identity — nothing resolves a
    /// declaration from it.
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

/// Convert a `Tir2Ty` to `TyTemplate`, mapping each type variable to its
/// canonical runtime frame index.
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

/// A resolved `RuntimeTy` with no residual type variables, as a leaf template:
/// it narrows to a [`RealizedTy`] (proving realizedness) and widens into a
/// `Concrete`-equivalent `TyTemplate`. Panics if the type still contains a type
/// variable — callers guarantee realizedness (see the `tir_contains_symbolic`
/// gate), so a failure is a compiler invariant violation, not silent erasure.
fn realized_leaf_template(ty: &RuntimeTy) -> TyTemplate {
    TyTemplate::from(
        RealizedTy::try_from(ty.clone())
            .unwrap_or_else(|e| unreachable!("realized-leaf template must be realized: {e}")),
    )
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

/// Convert a TIR pattern type into a complete [`TyTemplate`], failing closed
/// when a type variable has no runtime frame slot.
fn tir2_to_pattern_template(
    ty: &Tir2Ty,
    resolved: &RuntimeLowering<'_>,
    generic_params: &[ParamTy],
) -> Option<TyTemplate> {
    let generic_layout = RuntimeGenericLayout::new(generic_params);
    lower_tir_template(ty, resolved, &generic_layout, TemplateMode::Pattern)
}

/// Convert an already-resolved `baml_type::RuntimeTy` into a complete
/// [`TyTemplate`], or `None` when any position is unresolvable.
///
/// This is used for `IsType` pattern-matching where the pattern type comes
/// through `convert_tir_ty_for_runtime`, which keeps type variables faithful —
/// so a pattern like `(int) -> T` still carries `T` by name here. A realized
/// type becomes a `Concrete`-equivalent leaf (the VM's tag / class-identity
/// fast paths); a composite decomposes structurally.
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
    match ty {
        // See the FIXME above: an unresolved type variable or projection is
        // reported at construction rather than smuggled by name.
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
        // Interfaces decompose so the membership test keeps its instantiation
        // (args + associated bindings).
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
        // A realized leaf (incl. a monomorphic class): narrow and widen. A
        // non-realized value would be a composite handled above or a residual
        // type variable handled at the top — a failure is a compiler invariant
        // violation, not silent erasure.
        other => Some(realized_leaf_template(other)),
    }
}

/// The value an enclosing `match` scrutinizes, for the coarse-tag proofs.
struct MatchScrutinee {
    /// The local the match evaluated its scrutinee into, then each snapshot a
    /// narrowing arm (`let x: T`) copies it into and tests in its place.
    locals: Vec<Local>,
    /// The scrutinee's resolved static type.
    ty: RuntimeTy,
}

impl MatchScrutinee {
    fn new(local: Local, ty: RuntimeTy) -> Self {
        Self {
            locals: vec![local],
            ty,
        }
    }

    /// The scrutinee's static type when `local` holds the scrutinee.
    fn ty_held_by(&self, local: Local) -> Option<&RuntimeTy> {
        self.locals.contains(&local).then_some(&self.ty)
    }

    /// Records that `copy` was assigned a copy of `source`: if `source` holds
    /// the scrutinee, so does `copy`.
    fn record_copy(&mut self, source: Local, copy: Local) {
        if self.locals.contains(&source) {
            self.locals.push(copy);
        }
    }
}

/// Flatten a `RuntimeTy` union into its leaf members (recursively), pushing each
/// non-union leaf into `out`. A recursive alias is kept as a single `TypeAlias`
/// leaf — it is not expanded — matching `ResolvedAliases::convert`.
fn flatten_runtime_union(ty: &RuntimeTy, out: &mut Vec<RuntimeTy>) {
    match ty {
        RuntimeTy::Union(members) => {
            for m in members {
                flatten_runtime_union(m, out);
            }
        }
        other => out.push(other.clone()),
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
        // Every concrete leaf carries a fixed runtime tag we can reason about.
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

/// The [`TagConflatedShape`] of `ty`, or `None` when its tag already pins its
/// values (a primitive, a monomorphic class, …).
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
    use baml_compiler2_hir_ty::exhaustiveness::ty_ctor_identity;
    let Some(arm_shape) = tag_conflated_shape(arm) else {
        return false;
    };
    let arm_id = ty_ctor_identity(arm.as_ty());
    let mut members = Vec::new();
    flatten_runtime_union(scrutinee, &mut members);
    members.iter().all(|m| match tag_conflated_shape(m) {
        // Same shape: sound only for the arm's exact instantiation.
        Some(shape) if shape == arm_shape => ty_ctor_identity(m.as_ty()) == arm_id,
        // A different parametric shape carries a tag that can't be the arm's.
        Some(_) => true,
        // Anything else is sound iff it cannot secretly be a differing
        // instantiation — i.e. iff it is not opaque. Every concrete leaf carries
        // a tag that can't be the arm's, so it passes.
        None => !member_is_opaque_for_tag_proof(m),
    })
}

/// Whether the coarse type tag fully discriminates values reaching a switch arm
/// whose (already union-flattened) member type is `member`, given the enclosing
/// match scrutinee's resolved static type when known.
///
/// Type tags conflate every list, every map, and every instantiation of a
/// generic class, so a tag-keyed jump table sends *any* same-tag value to the
/// first arm carrying that tag. A member is tag-sufficient only when no value
/// the scrutinee admits could be conflated onto it:
///
/// - a list/map/future member defers to [`parametric_arm_tag_sufficient`] (which
///   deliberately treats opaque scrutinee members as non-blockers, preserving
///   the pre-structural erased semantics the chain path keeps for them); with
///   no scrutinee the equivalence is unprovable, so it fails closed to the
///   precise chain;
/// - a parametric class member requires every same-class member of the
///   scrutinee to share its constructor identity (`Foo<int>` is sufficient only
///   if the scrutinee cannot hold a `Foo<string>`), and — being a gate for the
///   arg-precise `ClassWithTypeArgs` chain test rather than a legacy-semantics
///   bridge — fails closed on opaque scrutinee members that could dynamically
///   hold another instantiation;
/// - every other member (primitive, monomorphic class, enum, …) keeps its
///   existing tag behavior.
fn switch_member_tag_sufficient(member: &RuntimeTy, scrutinee: Option<&RuntimeTy>) -> bool {
    use baml_compiler2_hir_ty::exhaustiveness::ty_ctor_identity;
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
            let mut flat = Vec::new();
            flatten_runtime_union(scrutinee, &mut flat);
            flat.iter().all(|m| match enum_type_name(m) {
                // Another enum type shares this arm's `ENUM` tag → collision.
                Some(m_name) => m_name == name,
                // A concrete non-enum member carries a different runtime tag and
                // can't collide, but an opaque member could dynamically be a
                // *different* enum (also `ENUM`-tagged) — so it fails closed, like
                // the container and class branches.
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
            let member_id = ty_ctor_identity(member.as_ty());
            let mut flat = Vec::new();
            flatten_runtime_union(scrutinee, &mut flat);
            flat.iter().all(|m| match m {
                RuntimeTy::Class(m_name, _) if m_name == name => {
                    ty_ctor_identity(m.as_ty()) == member_id
                }
                // A different class dispatches on a different tag.
                RuntimeTy::Class(..) => true,
                // An opaque member may admit another instantiation of this
                // class at runtime; the proof fails closed.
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

// ─── Link names: the one place MIR renders a declaration as a string ────────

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
pub fn definition_display_name<'db>(db: &'db dyn crate::Db, def: Definition<'db>) -> String {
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

/// The display name of a top-level binding, wherever it is declared: a source
/// `let` by its declaration, an exported row of a served package by its head
/// (the same `package.namespace….name` spelling).
pub fn global_display_name<'db>(
    db: &'db dyn crate::Db,
    global: baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>,
) -> String {
    match global {
        DeclRef::Source(binding) => definition_display_name(db, Definition::Let(binding)),
        DeclRef::External(binding) => {
            let head = binding.head(db);
            dotted_name(
                &Viewpoint::canonical(db).display_label(head.root()),
                head.namespace(),
                &[head.name().as_str()],
            )
        }
    }
}

/// The owner-qualified tail of a declaration's display name — everything after
/// the package and namespace segments: `f` for a free function, `Class.m`
/// for a class-inherent method, `Interface.m` for an interface's default
/// body, `<(target as iface)>.m` for an impl-provided one, and the bare name
/// for every other item. This is the ONE spelling of a declaration's tail:
/// [`definition_display_name`] prefixes it, and a nested synthetic function
/// (`<lambda(owner, i)>`) names its owner by it, so the two cannot drift.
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

    // A method's name is qualified by its owner so it gets a distinct global
    // slot instead of colliding with a same-named free function.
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

/// `package.ns….tail…` — the one dotted spelling every display name uses.
fn dotted_name(package: &Name, namespace: &[Name], tail: &[&str]) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(1 + namespace.len() + tail.len());
    parts.push(package.as_str());
    parts.extend(namespace.iter().map(Name::as_str));
    parts.extend(tail.iter().copied());
    parts.join(".")
}

/// The synthesized `<(target as iface)>` display segment for an anonymous
/// impl block — see the `MethodOwner::Impl` arm of [`definition_display_name`].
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
    // Associated-type pins are excluded from the rendered identity.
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

/// `<(target as iface)>` for an impl block of `body_root` over `frame`,
/// whether the block is compiled from source or served: `iface` carries no
/// associated-type pins.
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

/// Heads spelled from an impl body's own package: its own declarations by
/// the package's display label (`user.ns.X`, the label the loaded function's
/// name is prefixed with), a dependency's by the edges that reach it
/// (`edge.ns.X`) — which is how the runtime renders the body's key
/// (`PathName`), so MIR's display of the body and the loaded function's name
/// are one spelling.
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

/// The `where` suffix of an impl-provided interface body's DISPLAY: the
/// impl's constraint set, rendered with frame indices. Display only — the
/// body's identity is its structural `ImplBodyKey`, whose coherence part
/// carries the same constraints.
///
/// The impl identity key must include every input coherence's admissibility
/// check discriminates on (see `interfaces::coherence` in `hir_ty`). Under the
/// open-world regime, positive bounds cannot separate two impls sharing a
/// head — some later type can satisfy both — so coherence rejects such
/// pairs and this suffix never distinguishes two admitted impls today. It
/// exists because that argument is a property of the REGIME: negative
/// bounds or specialization would admit same-head impls that differ only in
/// constraints, so the constraint set joins the KEY now while the
/// human-facing display stays head-only. Bound-side associated pins are
/// inputs and participate; the impl's own associated BINDINGS are match
/// outputs and do not.
///
/// `None` for anything that is not an impl-provided body (interface default
/// bodies are interface-owned and carry no constraint set) and for an
/// unbounded impl — so the common case's key is exactly its display spelling.
/// Within a param the bounds are sorted by rendering, so a written reorder
/// (`A + B` vs `B + A`) cannot fork the key.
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

/// Render `ty` canonically with the impl frame's type variables spelled as
/// their frame indices (`#0`) instead of their declared names — the declared
/// names are the block's private spelling, not part of its identity.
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

/// The codegen-lockstep NATIVE KEY for a builtin body: the dot-free
/// `{iface as written}$for${target as written}` scheme that
/// `baml_builtins2_codegen::extract` produces byte-for-byte for its dispatch
/// tables and sys-op paths, with a written `root.` spelled as the package
/// ([`baml_base::native_key_spelling`], shared with the extractor). This is a
/// KEY, not a name — `Function.name` renders the canonical
/// `<(target as iface)>` display form ([`definition_display_name`]) — so the
/// written-form dependence here is confined to the attach boundary the
/// codegen already owns.
pub fn native_key_for<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> String {
    use baml_compiler2_hir::item_data::{
        MethodOwner, class_data, function_data, impl_block_data, impl_enclosing_class,
        interface_data, method_owner,
    };
    let pkg_info = file_package(db, func_loc.file(db));
    // A native body is the standard library's own: its package is a language
    // package, keyed by its fixed name — the one the codegen extractor keys
    // the same body under.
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
        // A class-inherent method has no written-form target to key on: its
        // key is its display name.
        Some(MethodOwner::Class(_)) => {
            return definition_display_name(db, Definition::Function(func_loc));
        }
        Some(MethodOwner::Interface(iface_loc)) => interface_data(db, iface_loc).name.clone(),
        Some(MethodOwner::Impl(impl_loc)) => {
            let block = impl_block_data(db, impl_loc);
            // An in-body block's natives are keyed by its class's name (the
            // codegen extractor keys them with the class); a free block's by
            // its written for-target.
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

/// True if `func_loc` is an interface-machinery *body*: an impl-block method
/// (in-class or free — the compiler sees no distinction) or an interface
/// default-method body.
///
/// An interface body is not itself a logical item — it belongs to every
/// `implements`
/// relation that selects it — so it gets no runtime name: emit pools and slots
/// it like any function, but it enters no package table (so no rendered view
/// of the executable names it) and carries `Function::is_interface_body`. The
/// [`definition_display_name`] rendering of a body is display only.
///
/// Required interface methods (signature-only, no body) never reach the
/// emit paths that ask this; the interface-owner arm still classifies them
/// consistently as bodies.
pub fn function_is_interface_body<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> bool {
    use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
    match method_owner(db, func_loc) {
        // Impl blocks own their methods regardless of spelling (in-class
        // blocks are pure syntax), so class-owned methods are always real
        // logical items.
        Some(MethodOwner::Interface(_) | MethodOwner::Impl(_)) => true,
        Some(MethodOwner::Class(_)) | None => false,
    }
}

/// Whether `func` is an I/O function written in Rust (IO `rust function`),
/// declared in source. A call to one hands control to the engine and resumes
/// later: it is a suspension point, has no body to inline, and the bytecode
/// emitter gives it its own instruction.
pub fn is_io_function<'db>(db: &'db dyn crate::Db, func: FunctionRef<'db>) -> bool {
    let DeclRef::Source(func_loc) = func else {
        return false;
    };
    matches!(
        baml_compiler2_hir::body::function_body(db, func_loc).as_ref(),
        FunctionBody::Builtin(baml_compiler2_ast::BuiltinKind::Io)
    )
}

/// The name a callable links as, wherever it is declared: a source
/// declaration by [`definition_display_name`]; a served package's row by its
/// ADDRESS — its dispatch slot — never the heads the row's own `target`
/// spells (a blob cannot point a consumer's call at another package's
/// symbol).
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
                // The spelling of the same body compiled from source
                // ([`definition_display_name`]): the package label and the
                // `<(target as iface)>.m` tail, with no namespace.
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

/// The display name of a class, wherever it is declared: what emit renders
/// into operand metadata.
pub fn class_display_name<'db>(db: &'db dyn crate::Db, class: ClassRef<'db>) -> String {
    match class {
        DeclRef::Source(class_loc) => definition_display_name(db, Definition::Class(class_loc)),
        DeclRef::External(class_loc) => {
            let head = class_loc.head(db);
            dotted_name(
                &Viewpoint::canonical(db).display_label(head.root()),
                head.namespace(),
                &[head.name().as_str()],
            )
        }
    }
}

/// The display name of an enum, wherever it is declared.
pub fn enum_display_name<'db>(db: &'db dyn crate::Db, enum_ref: EnumRef<'db>) -> String {
    match enum_ref {
        DeclRef::Source(enum_loc) => definition_display_name(db, Definition::Enum(enum_loc)),
        DeclRef::External(enum_loc) => {
            let head = enum_loc.head(db);
            dotted_name(
                &Viewpoint::canonical(db).display_label(head.root()),
                head.namespace(),
                &[head.name().as_str()],
            )
        }
    }
}

/// The body a resolution calls directly in THIS compilation: its callable,
/// when declared in source. A served package's row has no body here, and a
/// virtual interface method dispatches at runtime even when the interface
/// declares a default. Fields, variants, and virtual fields are not
/// callable.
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

/// The exported row a resolution names, when its callee is a served
/// package's: the row itself for a free function, a class method, or an
/// impl-provided method; the interface's own declaration of the method for
/// a virtual slot on a served interface.
fn resolution_external_function<'db>(
    db: &'db dyn crate::Db,
    res: &crate::inference_provider::MemberResolution<'db>,
) -> Option<ExternFunctionLoc<'db>> {
    match res.callable(db)? {
        DeclRef::Source(_) => None,
        DeclRef::External(function) => Some(function),
    }
}

// ─── LoweringContext ─────────────────────────────────────────────────────────

// Re-use ExprId from baml_compiler2_ast (already imported above via ExprId)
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
/// What ONE interface declaration says a member name is — MIR's name for
/// the layout answer (the crate's own [`InterfaceMember`] is the resolved
/// view across a `requires` closure).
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
/// - [`Self::Method`] — dispatchable. The virtual call keys on `declaring`,
///   which may be a `requires` ancestor rather than the receiver's own
///   interface (the impl registry has no entry under the child).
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
    Method {
        declaring: InterfaceTypeView,
    },
    Field {
        declaring: InterfaceTypeView,
        index: u32,
    },
    Undeclared,
}

/// How an interface method's frame divides — see
/// [`MirLower::interface_method_shape`].
struct InterfaceMethodShape {
    /// Whether the method's first parameter is the `self` receiver — the
    /// SUGAR question (may `a.m(..)` stand for `I.m(a, ..)`; may a value
    /// reference bind a receiver), never the dispatch one.
    takes_self: bool,
    /// The declared index of the method's one required `Self`-typed
    /// parameter ([`SelfDispatch::OnParam`]), the `self` receiver being one
    /// such parameter at `0` — the value argument the VM derives `Self`
    /// from. The checker admits an erased `Self` only for these, so every
    /// other shape reaches lowering with a concrete `Self` and takes the
    /// type-keyed road.
    dispatch_param: Option<usize>,
    /// The interface's own declared generic parameter count.
    interface_generics: usize,
    /// Frame index where the method's OWN generics start:
    /// `1 (Self) + interface generics`, clamped to the frame length
    /// (associated types are not frame slots).
    own_start: usize,
    /// Total generic-frame length.
    frame_len: usize,
}

/// A virtual field access resolved down to what the instruction actually carries:
/// the receiver, the interface the access travels on the wire, and the field's index
/// in *that* interface's own declared field list.
///
/// Holding these together is what lets the write path resolve every fallible step
/// before it lowers a single operand — see [`LoweringContext::virtual_field_assign_target`].
struct VirtualFieldTarget {
    receiver: Local,
    field: Name,
    /// The interface that *declares* `field`, realized at the receiver — never the
    /// child interface a `requires` closure was entered through.
    iface: TyTemplateInterface,
    field_index: u32,
}

/// A class field as one receiver type sees it.
struct FieldSlot {
    /// The field's position in the class's layout.
    index: usize,
    /// The declared type with the receiver's class arguments substituted.
    ty: RuntimeTy,
    /// Whether the declaration names a type parameter of the class, so the
    /// class declares the slot as something other than `ty`.
    generic: bool,
}

/// Lower the generic arguments of an interface target held as a `TypeRefId` in
/// `store` (e.g. the `<int>` in `implements Slot<int>`). Non-`Path` targets
/// contribute no arguments.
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

/// All package-invariant data needed to construct a [`LoweringContext`]: the
/// resolved type-alias environment and the interface-method pre-filter.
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
    /// Every method name any in-scope interface (own package + dependency
    /// closure) declares, required or default. Fast pre-filter for
    /// [`LoweringContext::dispatch_target_for_concrete`]: a member name absent
    /// here can never dispatch through an interface impl, so the (hot) impl
    /// enumeration is skipped for the overwhelmingly common plain-method /
    /// field-access case.
    interface_method_names: FxHashSet<Name>,
}

/// Build the package-invariant [`PackageLoweringData`] once per package,
/// memoized by Salsa and shared across every function's `LoweringContext`.
#[salsa::tracked(returns(ref))]
fn package_lowering_data(db: &dyn crate::Db, pkg_id: baml_base::SourceRoot) -> PackageLoweringData {
    use baml_compiler2_hir::package::package_dependency_closure;

    let resolved_aliases = resolved_aliases_for_package(db, pkg_id).0.clone();

    // Collect every interface-declared method name in scope (own package +
    // dependency closure). `dispatch_target_for_concrete` previously enumerated
    // every impl block in the closure (via `l1_impl_views_for_recv`, which probes
    // each impl's pattern against the receiver — running alias normalization /
    // subtype checks per probe) for EVERY method call and field access, just to
    // conclude "no impl provides this member" for the overwhelmingly common
    // non-interface member. This set answers that in one hash lookup. Names are
    // collected package-wide (not per receiver type), so the filter stays a
    // pure fast path: any name declared by ANY reachable interface still falls
    // through to the full impl enumeration + `mir_interface_declares_method`.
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
    /// Claim the next ordinal for a synthetic function of `kind`.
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

struct LoweringContext<'a, 'db> {
    db: &'db dyn crate::Db,
    interner: &'a mut ModuleInterner<'db>,
    builder: MirBuilder,
    /// The local holding each HIR binding the body being lowered declares.
    /// Written only by `record_binding`; `verify_bindings_recorded` checks
    /// at build time that no binding was left out.
    binding_locals: HashMap<BindingId, Local>,
    /// The declared type of each binding given a local so far, kept across
    /// lambda bodies (unlike `binding_locals`): the type of the value behind
    /// a capture of the binding.
    binding_types: HashMap<BindingId, RuntimeTy>,
    /// The `self` parameter of the method being lowered, for `default.<member>`
    /// roots, which HIR does not resolve.
    self_binding: Option<BindingId>,
    loop_context: Option<LoopContext>,
    /// The locals of the handler arms being lowered that hold a caught error
    /// (the landing's error local, or a captured binding's own copy), each
    /// with its landing's context local: `throw` of one is a rethrow that
    /// carries that context. A lambda body starts with none, since its locals
    /// are its own.
    catch_rethrow_locals: Vec<(Local, Local)>,
    exit_block: BlockId,

    // THE inference tables: `hir_ty`'s results for this body and, for a
    // function, its parameter defaults, borrowed from the tracked queries
    // (a `let` has no parameter-default scope; it answers `None`).
    tables: crate::inference_provider::InferenceTables<'db>,
    // Function generic bounds, lowered in TIR space. MIR uses these to keep
    // bounded type variables ABI-erased while still lowering bound-member
    // access through the interface dispatch machinery. A bound *is* an interface
    // constraint, never a type (`TYPE_SYSTEM.md` "Interfaces"), so it is held as
    // `baml_type::Interface` — a non-interface bound is rejected at its
    // declaration and never reaches here. One entry per parameter holding its
    // full `extends A & B` conjunction: a member may be provided by any
    // conjunct, so dispatch searches them in declaration order.
    generic_param_bounds: FxHashMap<ParamTy, Vec<baml_type::Interface>>,

    // Package-shared memo for interface-dispatch candidate resolution. Shared
    // across every function the emit driver lowers in one package (fresh and
    // private when constructed via the uncached entry points).

    // TIR types of the in-scope lambda parameters, by name. TIR does not record
    // `path_segment_types` for a lambda-parameter receiver (`(a: T) -> a.m()`),
    // so interface dispatch on such a receiver falls back to this map to learn
    // its static type — e.g. a bounded type variable whose `extends` bound
    // names the dispatching interface (`a.cmp(b)` where `T extends
    // baml.ops.Compare`). Saved/restored across nested lambdas.
    lambda_param_tir_types: FxHashMap<Name, Tir2Ty>,

    /// The value the enclosing `match` is scrutinizing, set for the duration of
    /// its arm lowering (save/restored across nested matches). A container
    /// arm's runtime type test consults this — guarded on the tested local
    /// holding the scrutinee — to decide whether a coarse `LIST`/`MAP` tag
    /// suffices in place of a structural element check (see
    /// [`parametric_arm_tag_sufficient`]). `None` outside a match, and the local
    /// guard keeps `is` / standalone tests element-precise even inside one.
    match_scrutinee: Option<MatchScrutinee>,

    /// Stable values read while testing patterns, keyed by pattern identity.
    /// Binding lowering reuses these exact values instead of rereading mutable
    /// captured cells or object fields after a successful test.
    tested_pattern_values: HashMap<PatMetadataKey, Local>,
    /// Expressions already evaluated, with the local that holds each value:
    /// the receiver or callee a `?.` tested for null, while the call past the
    /// test is lowered. Lowering one again reads the tested value.
    evaluated: HashMap<ExprMetadataKey, Local>,
    atomic_pattern_test: bool,
    /// Whether the value under test is the one a `catch` caught. It may be a
    /// panic its declared type does not name, so that type proves nothing.
    testing_caught_error: bool,

    // The FileScopeId of the expression body currently being lowered.
    // Updated when descending into lambda bodies (Phase 3+).
    current_scope: FileScopeId,
    // Metadata namespace for the expression arena currently being lowered.
    current_metadata_scope: MetadataScope,
    // Which of the owner's arenas that is: the one whose inference result
    // types the expressions being lowered, lambdas within it included.
    inference_root: InferenceRoot,

    // AST expression body and source map
    body: AstExprBody,
    source_map: Option<AstSourceMap>,
    file: baml_base::SourceFile,
    func_loc: Option<FunctionLoc<'db>>,
    let_loc: Option<LetLoc<'db>>,
    source_param_scope: Option<FileScopeId>,
    /// Raw function name from the item tree (e.g. `"Foo@render_prompt"`).
    /// Used to disambiguate companion scopes that share the same span.
    scope_func_name: Option<Name>,

    // Schema maps built from PackageItems.
    /// BEP-044: for every interface, the list of classes that implement it
    /// (directly or transitively through interface `requires`). Lets the field-access
    /// and method-call lowering paths emit a type-tag switch over the
    /// implementor set when the static receiver type is an interface.
    /// BEP-044: non-class concrete implementors, such as
    /// `implements Debuggable for int`. These are kept separate from
    /// `interface_implementors` because reflection/runtime metadata stores
    /// named classes, while dispatch can use primitive type tags directly.
    // Pre-computed type alias data for inline expansion in convert_tir_ty_for_runtime.
    // Borrowed from `package_lowering_data` (shared across every function in
    // the package) rather than cloned per context.
    resolved_aliases: &'db ResolvedAliases,

    /// All method names declared by in-scope interfaces — see
    /// [`PackageLoweringData::interface_method_names`]. Fast pre-filter in
    /// `dispatch_target_for_concrete`.
    interface_method_names: &'db FxHashSet<Name>,

    /// Stack of armed `defer` bodies (BEP-042), parallel to lexical scopes.
    /// Pushed by `lower_scoped_block` as each `defer` statement is reached;
    /// replayed (LIFO, re-lowered inline) at every non-throwing scope exit by
    /// `replay_defers_to_depth`. Swapped at lambda boundaries so a lambda body
    /// never replays the parent's defers.
    defer_stack: Vec<ArmedDefer>,

    /// Ordinals of the synthetic functions lowered so far under the
    /// top-level body — see [`SyntheticOrdinals`].
    synthetic_ordinals: SyntheticOrdinals,

    // Lambda functions lowered during body traversal.
    // Collected here and moved into MirFunction.lambdas at the end of lowering.
    // Each entry is a fully-lowered MirFunction for one lambda expression.
    pending_lambdas: Vec<MirFunction>,

    // Generic params of the enclosing lambda(s), accumulated outermost-first.
    // Empty at top-level; `lower_lambda` extends it with the lambda's own
    // `generic_params` while lowering its body and restores it afterward.
    // `enclosing_generic_params()` appends this so that `reflect.Type.of<T>`
    // (and other type-arg resolution) inside a generic lambda body resolves the
    // lambda's `T` to the correct `TypeArgRef` slot — `func_loc` only knows the
    // enclosing top-level function's (and class's) params, never a lambda's.
    lambda_generic_params: Vec<ParamTy>,

    /// The lexical `let type T = …` parameters currently visible, innermost last.
    /// Pushed at the binding statement and truncated at the closing brace, so
    /// the frame layout this builds mirrors what inference had in scope.
    scoped_type_binding_params: Vec<ParamTy>,

    // Capture map for the current lambda body.
    // `Some(map)` when lowering inside a lambda body; `None` for top-level functions.
    // Maps captured binding identity -> index into the closure's captures array.
    // Used by `lower_path_expr` to resolve references to captured variables as
    // `Place::Capture(idx)` instead of `Place::Local(_)`.
    capture_indices: Option<HashMap<BindingId, usize>>,

    // Bindings that were added to the current lambda's capture list transitively
    // because an inner lambda needed them but they were not in the HIR capture
    // list for this lambda. Collected by the parent `lower_lambda` call after
    // the body is lowered so it can extend the outer MakeClosure with extra captures.
    transitive_captures_needed: Vec<BindingId>,

    /// The tagged-template body-lambda parameters currently in scope (BEP-049
    /// §10 / M4e.1), mapped to the synthetic `BindingId::parameter` that
    /// `build_tagged_body_closure` assigns each. These are MIR-only locals — they
    /// have no HIR binding (the tag can't be resolved during the HIR walk), so
    /// `resolve_name_at_in_scope` returns `Unknown` for them. `lower_path_expr`
    /// consults this map to resolve them: directly from `binding_locals` when
    /// the reference sits in the body closure itself, or — when a *nested* lambda
    /// inside the interpolations references one — via a transitive capture keyed
    /// on the stored `BindingId` (HIR can't list it, so the standard capture path
    /// misses it). Saved/restored around each closure body so it stays scoped to
    /// the right template.
    tagged_body_param_bindings: HashMap<Name, BindingId>,

    /// Stack of null-exit blocks for active `OptionalChain` scopes.
    /// When an `OptionalFieldAccess`/`OptionalIndex`/`OptionalCall` encounters null,
    /// it jumps to the top of this stack instead of creating its own null block.
    chain_null_exits: Vec<BlockId>,

    /// Optimization level controlling MIR-level transforms.
    /// At `OptLevel::Two`, constant folding and advanced transforms are applied.
    opt: crate::OptLevel,
}

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    /// Intern a `DeclName`-headed runtime type into `baml_bcu::mir::RuntimeTy`.
    fn intern_ty(&mut self, ty: &RuntimeTy) -> crate::RuntimeTy {
        self.interner.intern_runtime_ty(ty)
    }

    /// Intern a `DeclName`-headed type template into `baml_bcu::mir::TyTemplate`.
    fn intern_template(&mut self, tmpl: &TyTemplate) -> crate::TyTemplate {
        self.interner.intern_template(tmpl)
    }

    /// Intern a `DeclName`-headed interface template into `baml_bcu::mir::TyTemplateInterface`.
    fn intern_iface_template(&mut self, iface: &TyTemplateInterface) -> crate::TyTemplateInterface {
        self.interner.intern_template_interface(iface)
    }

    /// Resolve a local's declared `baml_bcu::mir::RuntimeTy` back to `DeclName`-headed `RuntimeTy`.
    fn local_decl_ty(&self, local: Local) -> RuntimeTy {
        self.interner
            .resolve_runtime_ty(&self.builder.local_ty(local))
    }

    /// Allocate a temporary declared `ty` (in `DeclName` space), interned into `self.builder`.
    #[expect(clippy::needless_pass_by_value)]
    fn temp(&mut self, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.temp(bcu_ty)
    }

    /// Allocate a checked temporary declared `ty` (in `DeclName` space), interned into `self.builder`.
    #[expect(clippy::needless_pass_by_value)]
    fn checked_temp(&mut self, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.checked_temp(bcu_ty)
    }

    /// Declare a local variable with a `DeclName`-headed type and optional `baml_base::Span`.
    #[expect(clippy::needless_pass_by_value)]
    fn declare_local(
        &mut self,
        name: Option<Name>,
        ty: RuntimeTy,
        span: Option<baml_base::Span>,
    ) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        let bcu_span = self.interner.intern_opt_span(span);
        self.builder.declare_local(name, bcu_ty, bcu_span)
    }

    /// Declare a captured local variable with a `DeclName`-headed type and optional `baml_base::Span`.
    #[expect(clippy::needless_pass_by_value)]
    fn declare_captured_local(
        &mut self,
        name: Option<Name>,
        ty: RuntimeTy,
        span: Option<baml_base::Span>,
    ) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        let bcu_span = self.interner.intern_opt_span(span);
        self.builder.declare_captured_local(name, bcu_ty, bcu_span)
    }

    /// Declare a defaulted parameter local with a `DeclName`-headed type.
    #[expect(clippy::needless_pass_by_value)]
    fn declare_maybe_omitted(&mut self, ty: RuntimeTy) -> Local {
        let bcu_ty = self.intern_ty(&ty);
        self.builder.declare_maybe_omitted(bcu_ty)
    }

    /// The crossing from this program's compile-time types to the wire.
    fn runtime(&self) -> RuntimeLowering<'db> {
        RuntimeLowering {
            aliases: self.resolved_aliases,
            db: self.db,
        }
    }

    /// Where the language packages are installed.
    fn lang(&self) -> baml_base::LangRoots {
        lang_roots(self.db)
    }

    /// A function the language ships and lowering targets by identity
    /// (`baml.sys.panic`, the `baml.ops` drivers, ...), whichever lane serves
    /// the package. Its absence is a compiler/stdlib mismatch.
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

    /// [`Self::lang_function`] for a class-inherent method of a language
    /// package's root class (`baml.String.from`, `baml.Array.slice`).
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

    /// Whether `func` is the method `owner.name` of a language package's
    /// root class or interface — the identity twin of a rendered-name test.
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

    /// Whether `func` is owned by `owner`, a language package's root type.
    fn callee_owner_is_lang(
        &self,
        func: FunctionRef<'db>,
        package: baml_base::LangPackage,
        owner: &str,
    ) -> bool {
        callable_owner_type(self.db, func)
            .is_some_and(|head| head.is_lang_root_type(self.lang(), package, owner))
    }

    /// The declaration an enum head names, wherever it lives. TIR admits an
    /// enum type only by resolving its declaration, so a head that names
    /// none here is an internal inconsistency, never a state to fall open on.
    fn enum_ref_of(&self, qtn: &DeclName) -> Lowered<EnumRef<'db>> {
        layout::enum_ref_of(self.db, qtn).ok_or_else(|| {
            self.internal_error_here(&format!(
                "TIR admitted the enum `{}`, which no declaration in this compilation names",
                qtn.name()
            ))
        })
    }

    /// The discriminant of `variant` in `enum_ref`'s declared order. TIR
    /// admitted the variant against this very declaration, so a miss is a
    /// compiler bug.
    fn enum_variant_index(&self, enum_ref: EnumRef<'db>, variant: &Name) -> Lowered<u32> {
        layout::enum_variant_index(self.db, enum_ref, variant).ok_or_else(|| {
            self.internal_error_here(&format!(
                "TIR admitted the variant `{variant}` of `{}`, which the enum does not declare",
                enum_display_name(self.db, enum_ref)
            ))
        })
    }

    /// A class the language ships and lowering constructs by identity
    /// (`baml.TaggedString`, `baml.spawn.Params`), whichever lane serves the
    /// package. Its absence is a compiler/stdlib mismatch.
    /// The aggregate kind of a `class` literal written in this body.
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

    /// The declaration a class head names, wherever it lives. TIR admits a
    /// class type only by resolving its declaration, so a head that names
    /// none here is an internal inconsistency, never a state to fall open on.
    fn class_ref_of(&self, head: &DeclName) -> Lowered<ClassRef<'db>> {
        layout::class_ref_of(self.db, head).ok_or_else(|| {
            self.internal_error_here(&format!(
                "TIR admitted the class `{}`, which no declaration in this compilation names",
                head.name()
            ))
        })
    }

    /// A type test of `template`, stated by declaration where it is nominal:
    /// a class or an enum is tested by the declaration its head names.
    fn type_test(&mut self, template: TyTemplate) -> Lowered<TypeTest> {
        type_test_of(self.interner, template).ok_or_else(|| {
            self.internal_error_here(
                "TIR admitted a type test whose head no declaration in this compilation names",
            )
        })
    }

    /// Where `field` sits in `class`'s layout and the type it holds there, with
    /// the receiver's class arguments substituted into the declared field type
    /// — so a generic position (`item: T` in `Box<T>`) reads as the concrete
    /// receiver-side binding rather than erased runtime metadata. `None` when
    /// the class declares no such field.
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

    /// The viewpoint a function's DISPLAY fields (`display_param_types`,
    /// `display_return_type`) spell types from: the package's root namespace,
    /// facing a host that reads the package as a whole — the same one emit
    /// uses for a declared function's, so a lambda's agree with its owner's.
    fn display_viewpoint(&self) -> baml_compiler2_hir_ty::render::Viewpoint<'db> {
        baml_compiler2_hir_ty::render::Viewpoint::user_facing(
            self.db,
            self.file.source_root(self.db),
        )
    }

    /// `baml.<namespace>.<name>` as a head. Lowering names one only for a
    /// construct the language package itself defines the meaning of (a `for`
    /// loop's iterator protocol, an ordering operator), so the package's
    /// absence there is a compiler/stdlib mismatch.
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

    /// `baml.errors.Context`: what a handler's context local receives, for
    /// every error.
    fn error_context_ty(&self) -> RuntimeTy {
        RuntimeTy::Class(self.baml_decl("errors", "Context"), Box::new([]))
    }

    /// A MIR type rendered canonically, for a message.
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
        // In-body `implements` blocks are SOURCE data; a served class's
        // witnesses are impl rows, read through the impl registry instead.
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

    /// The realized view of the `target_tn` interface a receiver of type `actual_ty`
    /// provides — through its own `requires` closure for an interface-existential
    /// receiver, or through one of its impls (own or `requires`-elaborated views) for
    /// a concrete-headed receiver, enumerated via the canonical L1 substrate.
    fn realized_interface_view_for(
        &self,
        actual_ty: &Tir2Ty,
        target_tn: &DeclName,
    ) -> Option<InterfaceTypeView> {
        // An existential receiver carries its own view; `target_tn` may be the
        // interface itself or a `requires` parent (e.g. an `Iterator` value's
        // `Iterable` view).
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
            Tir2Ty::TypeVar(name) => self
                .generic_param_bounds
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
        // A bare `Iterable` view pins nothing — iterating a `T extends Iterable`
        // or an unpinned existential reaches here with an empty binding list.
        // The element is then the projection `(collection as Iterable).Item`,
        // which the runtime resolves from the receiver.
        let item_tir_ty = match Self::associated_binding_ty(&iterable_assoc, "Item") {
            Some(item) => item,
            None => Tir2Ty::AssociatedTypeProjection {
                base: Box::new(self.tir_expr_type(collection).cloned().ok_or_else(|| {
                    self.internal_error("no type recorded for expression", collection)
                })?),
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
        // The iterator `iter()` returns: `Iterator<Item = .., Error = ..>`
        // with the bindings the view pins, and the collection's own
        // projections for those it does not.
        let iterator_assoc: Vec<(Name, Tir2Ty)> = ["Error", "Item"]
            .into_iter()
            .map(|member| {
                let ty = match Self::associated_binding_ty(&iterable_assoc, member) {
                    Some(ty) => ty,
                    None => Tir2Ty::AssociatedTypeProjection {
                        base: Box::new(self.tir_expr_type(collection).cloned().ok_or_else(
                            || self.internal_error("no type recorded for expression", collection),
                        )?),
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
        // `collection.iter()` on the collection's `Iterable` view, lowered as a
        // dispatch; the dispatch rewrite at the end of optimization
        // (`crate::dispatch`) makes it a direct call when the collection's
        // type is exact.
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
        // `Iterator.next` returns `Self.Item | Done`.
        let next_local = self.checked_temp(crate::ir::decl_union_of(
            self.db,
            [elem_ty.clone(), self.baml_iter_done_ty()],
        ));
        // `iterator.next()`: the iterator value's concrete adapter class resolves
        // its own `Iterator` impl at runtime.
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
        // The element: `next`'s result past its `Done` test.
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
            AstPattern::Bind { name, subpat } => {
                let ty = self
                    .tir_pat_type(pat_id)
                    .map(|ty| self.runtime().convert(ty))
                    .unwrap_or(RuntimeTy::Never);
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

    fn new(
        db: &'db dyn crate::Db,
        interner: &'a mut ModuleInterner<'db>,
        func_id: FuncId,
        func_loc: FunctionLoc<'db>,
        expr_body: AstExprBody,
        source_map: Option<AstSourceMap>,
        opt: crate::OptLevel,
    ) -> Self {
        let file = func_loc.file(db);

        let func_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
        // The scope this function opened, from the recorded item↔scope index.
        // Exact — no span match, so companion functions and synthesized `0..0`
        // functions (which the old scan special-cased) resolve correctly.
        let func_scope_id = baml_compiler2_hir::item_data::function_scope(db, func_loc)
            .expect("every item-tree function has a recorded scope")
            .file_scope_id(db);

        // --- Inference: the body's and parameter defaults' results ---
        // Lookups dispatch through the `tir_*` accessors.
        let tables = crate::inference_provider::InferenceTables::for_function(db, func_loc);
        let expr_body = with_bare_global_paths(expr_body, tables.of(InferenceRoot::Body));

        // --- The package's alias environment and interface pre-filter ---
        let pkg_info = file_package(db, file);
        let pkg_id = pkg_info.root;
        // The per-param bound CONJUNCTIONS (the dispatch view), from hir_ty's
        // function_generic_bounds - the ONE declaration-bounds road (class
        // prefix, interface Self env with its Self bound — associated types
        // are projections, not slots — impl generics, own params). `T extends A & B`
        // keeps both conjuncts.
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

        // Class/enum/interface schema + resolved aliases, memoized per package
        // (was rebuilt — and every class field re-lowered — per function).
        let pkg_data = package_lowering_data(db, pkg_id);

        // --- Determine arity from function signature ---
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
            exit_block: BlockId(0), // placeholder; overwritten in lower_function_body
            tables,
            generic_param_bounds,
            lambda_param_tir_types: FxHashMap::default(),
            match_scrutinee: None,
            tested_pattern_values: HashMap::new(),
            evaluated: HashMap::new(),
            atomic_pattern_test: false,
            testing_caught_error: false,
            current_scope: func_scope_id,
            current_metadata_scope: MetadataScope::Body(func_scope_id),
            inference_root: InferenceRoot::Body,
            body: expr_body,
            source_map,
            file,
            func_loc: Some(func_loc),
            let_loc: None,
            source_param_scope: Some(func_scope_id),
            scope_func_name: Some(func_data.name.clone()),
            pending_lambdas: Vec::new(),
            lambda_generic_params: Vec::new(),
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

    /// Create a lowering context for a top-level let binding.
    ///
    /// The let binding has no parameters — arity 0, no `func_loc`.
    /// Type information is gathered from the `ScopeKind::Let` scope.
    fn new_for_let(
        db: &'db dyn crate::Db,
        interner: &'a mut ModuleInterner<'db>,
        func_id: FuncId,
        let_loc: LetLoc<'db>,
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

        // --- Inference: the initializer's results ---
        // Lookups dispatch through the `tir_*` accessors.
        let tables = crate::inference_provider::InferenceTables::for_let(db, let_loc);
        let expr_body = with_bare_global_paths(expr_body, tables.of(InferenceRoot::Body));

        // --- The package's alias environment and interface pre-filter ---
        let pkg_id = file_package(db, file).root;
        // Memoized per package (was rebuilt per let binding).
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
            exit_block: BlockId(0), // placeholder; overwritten in lower_let_body_inner
            tables,
            generic_param_bounds: FxHashMap::default(),
            lambda_param_tir_types: FxHashMap::default(),
            match_scrutinee: None,
            tested_pattern_values: HashMap::new(),
            evaluated: HashMap::new(),
            atomic_pattern_test: false,
            testing_caught_error: false,
            current_scope: let_scope_id,
            current_metadata_scope: MetadataScope::Body(let_scope_id),
            inference_root: InferenceRoot::Body,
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
            lambda_generic_params: Vec::new(),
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

    /// Whether a nested closure captures `binding`, per HIR's capture analysis.
    /// That analysis is complete before MIR runs: a capture through any depth
    /// of nesting marks the binding in its declaring scope.
    fn binding_is_captured(&self, binding: BindingId) -> bool {
        let index = file_semantic_index(self.db, self.file);
        index
            .scope_bindings
            .get(binding.scope.index() as usize)
            .is_some_and(|scope| scope.captured_bindings.contains(&binding))
    }

    /// The place holding a binding's value: the local itself, or the cell
    /// behind it when a closure captures the binding.
    fn value_place(&self, local: Local) -> Place {
        if self.builder.local_decl(local).is_captured {
            Place::Deref(CellId::Local(local))
        } else {
            Place::Local(local)
        }
    }

    /// The local holding the method's `self` parameter, while lowering the
    /// method's own frame.
    // BUG: inside a nested lambda `self` is a capture rather than a local, and
    // capture analysis does not count a `default.<member>` root as a use of
    // `self`, so `default.<method>` there - called or as a value - is an
    // internal error.
    fn self_local(&self) -> Option<Local> {
        self.binding_locals.get(&self.self_binding?).copied()
    }

    /// [`Self::binding_is_captured`] for the binding `name` introduces in
    /// `pattern` at `site`.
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

    /// The captured locals among the bindings `stmt` declared (a `let`; any
    /// other statement declares none). The statement must already be lowered.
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
        let binding_id = self
            .binding_id_for_pattern_site_name(pattern, site, name)
            .ok_or_else(|| {
                self.internal_error_here(&format!(
                    "no HIR binding for `{name}` at {site:?} within scope {:?}",
                    self.current_scope
                ))
            })?;
        let local = if self.binding_is_captured(binding_id) {
            self.declare_captured_local(Some(name.clone()), ty, None)
        } else {
            self.declare_local(Some(name.clone()), ty, None)
        };
        self.record_binding(binding_id, local);
        Ok(local)
    }

    /// Declare the local for parameter `param_idx` of the function or lambda
    /// being lowered. A captured parameter is celled by the frame preamble
    /// rather than here: the caller has already written its value into the
    /// slot.
    fn declare_parameter(&mut self, param_idx: usize, name: &Name, ty: RuntimeTy) -> Local {
        let binding_id = BindingId::parameter(self.current_scope, param_idx);
        let local = if self.binding_is_captured(binding_id) {
            self.declare_captured_local(Some(name.clone()), ty, None)
        } else {
            self.declare_local(Some(name.clone()), ty, None)
        };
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
        // A path the checker resolved to a global names no local: TIR records
        // a global root only where nothing shadows it. Its bare form can still
        // spell one — `root.ns.name` lowers as `name` (`with_bare_global_paths`)
        // — so the name lookups below must not see it.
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
        self.binding_locals.get(&binding_id).copied()
    }

    /// The type of a path root held by `local`, preferring what TIR inferred
    /// for the root expression. When TIR knows a more specific type than the
    /// local's `Unknown` declaration, the declaration is refined too, so the
    /// emitter can resolve field names for display (`load_field .index`).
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
        let Some(read_ty) = self.path_root_ty(expr_id) else {
            return root;
        };
        if matches!(read_ty, RuntimeTy::Unknown) || read_ty == self.local_decl_ty(local) {
            return root;
        }
        self.value_at(root, read_ty)
    }

    /// The place holding the value of the binding `name` resolves to at
    /// `expr_id`: a local, or the value behind a cell for a captured binding
    /// or a capture.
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

    /// Record that `local` holds `binding`.
    fn record_binding(&mut self, binding: BindingId, local: Local) {
        self.binding_locals.insert(binding, local);
        self.binding_types
            .insert(binding, self.local_decl_ty(local));
    }

    /// Declare the value behind capture `index` of the body being lowered to
    /// be of `binding`'s declared type.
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

    /// Re-lower the `defer` bodies armed at `[defer_depth..]` of
    /// `defer_stack`, in reverse declaration order (LIFO) — BEP-042.
    ///
    /// Each body is re-lowered INLINE (block-duplication) into a throwaway
    /// temp so it reads the live enclosing locals at THIS exit point, per the
    /// BEP's "final value" rule. Called at every non-throwing scope exit
    /// (fall-through, `return`, `break`, `continue`). It does not truncate the
    /// stack; the owning `lower_scoped_block` truncates, while divergent
    /// callers leave it (a dead block follows). If a replayed body diverges
    /// (e.g. `throw`), the remaining defers are emitted on the resulting dead
    /// block and eliminated.
    ///
    /// A body is lowered unwinding to the handler in force where its defer was
    /// armed (`ArmedDefer`): the pad of the defer armed before it, or the
    /// enclosing `catch` — never its own pad, nor those of the defers armed
    /// after it, which have already run here. So a throw out of a replayed
    /// body runs the remaining (earlier-armed) defers once each, through
    /// their pads, and never re-runs the body itself.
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

    /// Lower one copy of a `defer` body shielded from cancellation: its
    /// blocks are stamped `shielded`, and the engine does not deliver
    /// `Cancelled` to a thread executing inside them (or in a callee called
    /// from them), so cleanup may suspend (BEP-034's shield, implicit for
    /// `defer`). A throw out of the body simply leaves the shielded blocks.
    fn lower_shielded_defer_body(&mut self, body: AstExprId) -> Lowered<()> {
        self.shielded(|this| {
            let ty = this.expr_ty(body)?;
            let tmp = this.checked_temp(ty);
            this.lower_expr(body, Place::local(tmp))
        })
    }

    /// Lower with `f` shielded from cancellation: the blocks it creates are
    /// stamped `shielded`, and the shield closes when it returns, so a shield
    /// is never opened without being closed, and nested ones close innermost
    /// first.
    fn shielded<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let shield = self.builder.enter_shield();
        let result = f(self);
        self.builder.leave_shield(shield);
        result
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

    /// Get the `baml_type::RuntimeTy` for an expression by looking up in the aggregated map
    /// and converting from TIR `Ty`. Uses `current_metadata_scope` as the arena namespace.
    fn expr_metadata_key(&self, expr_id: AstExprId) -> ExprMetadataKey {
        ExprMetadataKey::new(self.current_metadata_scope, expr_id)
    }

    fn pat_metadata_key(&self, pat_id: AstPatId) -> PatMetadataKey {
        (self.current_metadata_scope, pat_id)
    }

    // --- Inference views ---
    //
    // Point lookups into `hir_ty`'s results for the arena being lowered
    // (`self.inference_root`): the body's, or its parameter defaults',
    // borrowed as recorded. Each result is keyed by the arena's own ids, so
    // an id names its expression only together with that root.

    fn tir_tables(&self) -> Option<&'db crate::inference_provider::InferenceResult<'db>> {
        self.tables.of(self.inference_root)
    }

    fn tir_expr_type(&self, expr: AstExprId) -> Option<&'db Tir2Ty> {
        self.tir_tables()?.type_of_expr.get(&expr)
    }

    fn tir_pat_type(&self, pat: AstPatId) -> Option<&'db Tir2Ty> {
        self.tir_tables()?.type_of_pat.get(&pat)
    }

    fn tir_resolution(
        &self,
        expr: AstExprId,
    ) -> Option<&'db crate::inference_provider::MemberResolution<'db>> {
        self.tir_tables()?.member_resolutions.get(&expr)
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
        let Tir2Ty::Interface(tn, args, assoc) = view else {
            return None;
        };
        Some(((tn.clone(), args.clone(), assoc.clone()), *field_index))
    }

    /// The interface view a recorded member resolution dispatches a method
    /// through, when it is a virtual slot bound to its receiver; every other
    /// resolution kind is `None`. The method twin of
    /// [`Self::virtual_field_view_of`]: the view the type checker resolved
    /// the access through, read rather than derived again from the
    /// receiver's type.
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
        let Tir2Ty::Interface(tn, args, assoc) = view else {
            return None;
        };
        Some((tn.clone(), args.clone(), assoc.clone()))
    }

    fn tir_virtual_field_view(&self, expr: AstExprId) -> Option<(InterfaceTypeView, u32)> {
        Self::virtual_field_view_of(self.tir_resolution(expr)?)
    }

    /// The recorded virtual-field view of member segment `seg_idx` of a path
    /// ladder (1-based within the path: segment 0 is the root). The checker
    /// records one resolution per member segment and the writeback finalizes
    /// each, so a ladder's interface field reads resolve exactly like an
    /// expression's — through the interface the access was CHECKED against,
    /// never re-derived from the segment's type.
    fn tir_path_segment_virtual_field_view(
        &self,
        expr: AstExprId,
        seg_idx: usize,
    ) -> Option<(InterfaceTypeView, u32)> {
        let member_index = seg_idx.checked_sub(1)?;
        Self::virtual_field_view_of(self.tir_path_member_resolution(expr, member_index)?)
    }

    fn tir_is_exhaustive_match(&self, expr: AstExprId) -> bool {
        self.tir_tables()
            .is_none_or(|tables| tables.is_exhaustive_match(expr))
    }

    /// The value-rooted ladder recorded for a path expression.
    fn tir_path(
        &self,
        expr: AstExprId,
    ) -> Option<&'db crate::inference_provider::ResolvedPath<'db>> {
        self.tir_tables()?.path_resolutions.get(&expr)
    }

    fn tir_path_root_type(&self, expr: AstExprId) -> Option<&'db Tir2Ty> {
        self.tir_path(expr)?
            .segments
            .first()
            .map(|segment| &segment.ty)
    }

    /// The top-level `let` TIR resolved this path expression's leading
    /// segments to, with how many segments name it.
    fn tir_global_root(
        &self,
        expr: AstExprId,
    ) -> Option<crate::inference_provider::GlobalRoot<'db>> {
        self.tir_tables()?.global_roots.get(&expr).copied()
    }

    fn tir_path_segment_type(&self, expr: AstExprId, seg_idx: usize) -> Option<&'db Tir2Ty> {
        self.tir_path(expr)?
            .segments
            .get(seg_idx)
            .map(|segment| &segment.ty)
    }

    /// The resolution of member segment `member_index` (0 = the first member
    /// after the root) of a fully resolved ladder.
    fn tir_path_member_resolution(
        &self,
        expr: AstExprId,
        member_index: usize,
    ) -> Option<&'db crate::inference_provider::MemberResolution<'db>> {
        self.tir_path(expr)?.member_resolution(member_index)
    }

    /// The final segment's resolution of a fully resolved ladder — what a
    /// value-rooted path names.
    fn tir_path_final_resolution(
        &self,
        expr: AstExprId,
    ) -> Option<&'db crate::inference_provider::MemberResolution<'db>> {
        self.tir_path(expr)?.final_member_resolution()
    }

    fn tir_call_plan(&self, expr: AstExprId) -> Option<&'db crate::inference_provider::CallPlan> {
        self.tir_tables()?.call_plans.get(&expr)
    }

    fn tir_type_binding(
        &self,
        stmt: AstStmtId,
    ) -> Option<&'db crate::inference_provider::ScopedTypeBinding> {
        self.tir_tables()?.type_bindings.get(&stmt)
    }

    fn tir_truthy_condition(&self, expr: AstExprId) -> bool {
        self.tir_tables()
            .is_some_and(|tables| tables.is_truthy_condition(expr))
    }

    fn convert_tir_ty_for_runtime(&self, ty: &Tir2Ty) -> RuntimeTy {
        // Resolve associated-type projections against the bounds the compiler
        // knows statically; anything still symbolic — a `TypeVar` or a
        // projection off one — is kept faithfully so the runtime can resolve it
        // from the receiver's actual type. We deliberately do *not* erase type
        // variables: `RuntimeTy` carries them, and erasing to `unknown` would
        // throw away the information needed to resolve the type at run time.
        let resolved = self.resolve_ty_projections(ty);
        let runtime_ready = Self::runtime_ready_ty(resolved);
        self.runtime().convert(&runtime_ready)
    }

    /// A checked type's runtime representation: literal freshness is a
    /// compile-time property and drops, and a slotless effect parameter has
    /// no frame slot to name. The error sentinel is NOT handled here - a
    /// checked world carries none (`baml_db::CheckedWorld`'s walker), and
    /// one that slipped through is refused loudly by the conversion.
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
                // The interface annotation carries component types (generics and
                // associated-type bindings); erase compiler-only types within them
                // too, matching the `Tir2Ty::Interface` arm above. (The field is an
                // `Interface` after the interface-object refactor, not a `Ty`.)
                interface: Box::new(interface.map_tys(|ty| Self::runtime_ready_ty(ty.clone()))),
                member,
            },
            other => other,
        }
    }

    /// Lower a method-signature type expression (a parameter or return type) to
    /// a runtime type, in the owner's declaration environment.
    ///
    /// The environment is `hir_ty`'s, not one rebuilt here: `owner_self_ty` and
    /// `owner_impl_target` are what resolve `Self` and, through it, each
    /// `Self.Assoc` projection. Synthesizing a symbolic `Self` instead gives it
    /// a `ParamTy` identity absent from `function_generic_bounds`, so the
    /// projection cannot determine its declaring interface and lowers to
    /// `Ty::Error` — which then trips the runtime lowering boundary.
    fn lower_signature_runtime_ty(
        &self,
        te: &baml_compiler2_ast::TypeExpr,
        pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
        ns_context: &[baml_base::Name],
    ) -> RuntimeTy {
        let generic_params = self.enclosing_generic_params();
        let generic_param_bounds = self.enclosing_generic_param_bounds();
        let (self_ty, impl_target) = match self.func_loc {
            Some(func_loc) => (
                baml_compiler2_hir_ty::lower::owner_self_ty(self.db, func_loc),
                baml_compiler2_hir_ty::lower::owner_impl_target(self.db, func_loc, &generic_params),
            ),
            None => (None, None),
        };
        let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
        let id = builder.lower(te);
        let (store, _spans) = builder.finish();
        let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_package(
            self.db,
            pkg_items,
            ns_context.to_vec(),
        )
        .with_frame(generic_params)
        .with_bounds(generic_param_bounds)
        .with_self_ty(self_ty)
        .with_impl_target(impl_target);
        let tir_ty = baml_compiler2_hir_ty::lower::reject_holes(&ctx.lower_type_ref(&store, id));
        self.convert_tir_ty_for_runtime(&tir_ty)
    }

    /// The interface *view* a receiver of this static type dispatches through, for
    /// the `member` being accessed — its own for an existential, its bound's for a
    /// type variable, its resolved bound's for a projection. `None` for concrete
    /// receivers: their providing interface is resolved by
    /// [`Self::dispatch_target_for_concrete`].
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

    /// The interface view an *expression* receiver dispatches through for `member`
    /// — see [`Self::interface_dispatch_target_for_member`].
    fn interface_dispatch_target_for_expr_member(
        &self,
        expr_id: AstExprId,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        self.source_param_interface_view_for_expr(expr_id, member)
            .or_else(|| {
                self.tir_expr_type(expr_id)
                    .and_then(|ty| self.interface_dispatch_target_for_member(ty, member))
            })
            .or_else(|| {
                self.self_typevar_for_expr(expr_id)
                    .and_then(|ty| self.interface_dispatch_target_for_member(&ty, member))
            })
            .or_else(|| self.written_qualifier_interface_view(expr_id, member))
    }

    /// Member lookup has already chosen fields, inherent methods and the
    /// method a statically matched impl provides; each of those is called
    /// directly. Only virtual interface slots (or accesses without a
    /// resolution record) may use the type-based interface dispatch fallback.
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

    /// The interface view used to lower a member-access expression. Optional
    /// member access has already guarded the null branch before the member is
    /// evaluated, so dispatch must use the non-null receiver type.
    fn dispatch_target_for_member_access(
        &self,
        access: AstExprId,
        base: AstExprId,
        member: &Name,
    ) -> Option<InterfaceTypeView> {
        if !self.allows_interface_method_dispatch(access) {
            return None;
        }
        if let Some(view) = self
            .tir_resolution(access)
            .and_then(Self::virtual_method_view_of)
        {
            return Some(view);
        }
        let narrowed = if matches!(
            &self.body.exprs[access],
            AstExpr::OptionalMemberAccess { .. }
        ) {
            self.tir_expr_type(base).map(Tir2Ty::strip_null)
        } else {
            None
        };

        narrowed
            .as_ref()
            .and_then(|ty| {
                self.interface_dispatch_target_for_member(ty, member)
                    .or_else(|| self.dispatch_target_for_concrete(ty, member))
            })
            .or_else(|| self.interface_dispatch_target_for_expr_member(base, member))
            .or_else(|| {
                self.tir_expr_type(base)
                    .and_then(|ty| self.dispatch_target_for_concrete(ty, member))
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
            && self.generic_param_bounds.contains_key(&self_param)
        {
            Some(Tir2Ty::TypeVar(self_param))
        } else {
            None
        }
    }

    /// An interface-item call, keyed off the TIR record rather than the
    /// spelling: any callee that resolves UNBOUND to an interface slot —
    /// `(Base as I).m(..)`, `I.m(..)`, `C.m(..)`, or a type-rooted member
    /// access such as `K.extends` (a contextual-keyword member is not
    /// accepted as a path segment) — or to a statically matched impl's
    /// method through a type (`Widget.make(..)`, a served package's
    /// `app.Widget.describe(w)`), and so carries its receiver (if any) as
    /// the written first argument. A bound access carries its receiver in
    /// the base and is routed by the member roads; `default.m(..)` binds
    /// `default` as its receiver and has its own discipline. Both lanes
    /// alike: a served interface or impl resolves exactly as a source one.
    ///
    /// Two dispatch forms, split by whether the method takes `self`:
    /// - WITH a `Self`-typed argument, `Self` is DERIVED from it: the same
    ///   open-world `VirtualCall` the member spelling emits, dispatching on
    ///   that argument (`self` at 0, or the one required bare-`Self`
    ///   parameter wherever it is declared).
    /// - WITHOUT one, `Self` is PASSED: the resolved `Self` type becomes
    ///   the type operand of a [`Rvalue::MakeVirtualFunction`], and the
    ///   call proceeds as an ordinary indirect call of the resolved
    ///   callable (every frame type arg is curried into the closure, so
    ///   the call itself carries none). A virtual slot's `Self` is the
    ///   recorded instantiation's slot 0; a matched impl's is its
    ///   for-target realized at the carried frame.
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
                    let iface_args: Vec<Tir2Ty> =
                        plan.type_args[1..=shape.interface_generics].to_vec();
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
            // A statically matched impl's method, or the default it adopts:
            // called directly over the owner frame the checker carried, then
            // the method's own type arguments. The written arguments are the
            // callee's, `self` among them when it takes one.
            MethodCallee::Concrete {
                func,
                frame_type_args,
                ..
            } => {
                let mut type_args = self.emit_frame_type_arg_ops(&frame_type_args);
                type_args.extend(self.lower_call_type_args(expr_id, true, None));
                self.emit_resolved_call(expr_id, func, type_args, args, dest)?;
                Ok(true)
            }
            MethodCallee::Inherent(_) => Ok(false),
        }
    }

    /// The dispatched form of an interface-item call: the written argument
    /// at `self_arg` — the method's one required `Self`-typed parameter,
    /// `self` at `0` when the method takes a receiver — is the value the VM
    /// derives `Self` from. The call plan covers every written argument in
    /// declared order, `self` included, so the list is lowered ONCE and
    /// passed whole.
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
            // Every other bail-out on this road returns before any lowering;
            // this one cannot. The arguments are already emitted into the
            // block, so falling through would re-lower them on the ordinary
            // call road and evaluate a side-effecting argument twice. The
            // dispatch parameter is a required one the call plan always
            // binds, so a list too short to hold it is an internal
            // inconsistency — fail at the origin.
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

    /// The type-keyed form of an interface-item call: the resolved callable
    /// (a [`Rvalue::MakeVirtualFunction`]) called indirectly. `callee` is the
    /// call's callee path, whose checked type the callable has.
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

    /// Assign the type-keyed resolution of an UNBOUND interface-item
    /// reference — a virtual slot's, from its recorded frame; a matched
    /// impl method's, from its carried frame — to `dest`.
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
            // A matched impl's method is the function itself, over the owner
            // frame the checker carried and the reference's own type arguments.
            MethodCallee::Concrete {
                func,
                frame_type_args,
                ..
            } => {
                let templates: Vec<crate::TyTemplate> = self
                    .resolved_frame_templates(expr_id, *func, frame_type_args)?
                    .iter()
                    .map(|t| self.intern_template(t))
                    .collect();
                Some(resolved_function_value(self.interner, *func, templates))
            }
            MethodCallee::Inherent(_) => {
                unreachable!("an inherent method is not an interface item")
            }
        };
        // TIR admitted it, so an unresolvable frame is an internal
        // inconsistency — never the generic null placeholder.
        let rvalue = rvalue.ok_or_else(|| {
            self.internal_error(
                "interface method reference has no resolvable frame",
                expr_id,
            )
        })?;
        self.builder.assign(dest, rvalue);
        Ok(())
    }

    /// The head an interface is, wherever it is declared.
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

    /// The interface a head names, wherever it is declared; `None` when the
    /// head names no interface.
    fn interface_ref_of_type_name(&self, name: &DeclName) -> Option<InterfaceRef<'db>> {
        layout::interface_ref_of(self.db, name)
    }

    /// Whether a method callee takes a `self` receiver, wherever it is
    /// declared.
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

    /// Whether a resolution names a METHOD for the call roads' receiver
    /// handling. A source method counts by its mode; a served package's
    /// callee by whether its row takes `self` (its statics take the
    /// interface-item road before this predicate is asked).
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

    /// Whether the method a virtual slot names takes a `self` receiver,
    /// wherever the interface is declared. `None` when the slot cannot be
    /// read at all.
    fn virtual_slot_takes_self(&self, interface: InterfaceRef<'db>, method: &Name) -> Option<bool> {
        self.interface_method_shape(interface, method)
            .map(|shape| shape.takes_self)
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
        let prefix = plan.type_args[..shape.own_start].to_vec();
        // Written turbofish (static or runtime) reads the plan's slots, as
        // every call does; an inferred suffix is static by construction.
        let generic_params = self.enclosing_generic_params();
        let own = if plan.slots.is_empty() {
            plan.type_args[shape.own_start..]
                .iter()
                .map(|ty| self.ty_to_template(ty, &generic_params))
                .collect()
        } else {
            plan.slots
                .iter()
                .map(|slot| self.ty_to_template(&slot.emission_ty, &generic_params))
                .collect()
        };
        Some((prefix, own))
    }

    /// Build the [`Rvalue::MakeVirtualFunction`] for an interface-item
    /// reference from its recorded frame: the type-keyed resolution of the
    /// `(Self, interface, item)` triple as a first-class callable. Shared by
    /// the `self`-less call road and the value-position roads.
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
        // A `Self` that decides the method names it, over its owner frame
        // and the reference's own type arguments.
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

    /// The value slots a checked call pushes. The plan describes the written
    /// arguments; an unbound method call (`Class.method(obj, x)`) and a virtual
    /// call also pass the receiver as one leading value slot.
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
            // The layout has one slot per declared parameter while `value_count`
            // is what the call site pushes, so they can only disagree when the
            // call is arity-wrong — which a CHECKED program cannot contain.
            // Carrying on with no layout would emit a call whose slots nothing
            // describes.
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

    /// Emit an ordinary indirect call of an already-resolved callable value:
    /// no type args (the callable curries its complete frame). Mirrors the
    /// shared call tail's destination normalization — a projection
    /// destination calls into a temp and assigns through in the resume block.
    fn emit_resolved_indirect_call(
        &mut self,
        callee_op: Operand,
        arg_operands: Vec<Operand>,
        expr_id: AstExprId,
        dest: &Place,
    ) -> Lowered<()> {
        let argument_layout = self.call_argument_layout(expr_id, arg_operands.len())?;
        let target = self.builder.create_block();
        match dest {
            Place::Local(_) => {
                self.emit_call(
                    callee_op,
                    arg_operands,
                    0,
                    argument_layout,
                    self.call_trace_arg(expr_id).is_some(),
                    dest.clone(),
                    target,
                )?;
                self.builder.set_current_block(target);
            }
            _ => {
                let call_ty = self.expr_ty(expr_id)?;
                let tmp = self.checked_temp(call_ty);
                self.emit_call(
                    callee_op,
                    arg_operands,
                    0,
                    argument_layout,
                    self.call_trace_arg(expr_id).is_some(),
                    Place::local(tmp),
                    target,
                )?;
                self.builder.set_current_block(target);
                self.assign_operand(dest.clone(), Operand::Copy(Place::local(tmp)));
            }
        }
        Ok(())
    }

    /// The interface view a WRITTEN qualifier names, for either spelling that
    /// carries one: `expr.upcast<I>()` and `(Base as I).item`. Both pin which
    /// interface the member dispatches through; only where the receiver comes
    /// from differs, and that is the caller's concern.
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
                // An unreduced projection's bounds are interface constraints, and
                // an interface is never a class, so only the reduction above can
                // name one.
                None
            }
            // A type variable has no class dispatch target: its bounds are
            // interface constraints, and an interface is never a class.
            Tir2Ty::TypeVar(..) => None,
            _ => None,
        }
    }

    /// BEP-044 wf3 #G7: for a *concrete* receiver whose
    /// method is provided by a blanket / out-of-body `implements … for …` rule
    /// (not an in-body block), find the single interface that provides `method`
    /// so a direct `recv.method()` dispatches through the normal interface
    /// switch. Returns the interface view. TIR has already rejected the
    /// ambiguous (>1 interface) case with E0121, so the first declaring match
    /// is unambiguous for a compiling program.
    /// Every impl block applying to `recv` — a concrete-headed receiver, possibly
    /// carrying the enclosing function's rigid type variables — enumerated through
    /// the canonical L1 substrate, with each impl's generic bounds discharged by
    /// the canonical algebra against this scope's bounds. Structural roots
    /// are kept only when their `requires` closure reaches `target_tn`.
    fn l1_impl_views_for_recv(
        &self,
        recv: &Tir2Ty,
        target_tn: &DeclName,
    ) -> Vec<InterfaceTypeView> {
        // hir_ty's substrate: alias transparency and impl-bound discharge
        // are internal to it (its own facts). Dispatch is by BASE type
        // (hir_ty's operand-dispatch discipline) - a literal-typed
        // receiver probes as its base primitive; realized view members
        // reduce through the oracle before becoming dispatch types (the
        // requires-closure rule).
        let recv = widen_literal_bases(recv);
        baml_compiler2_hir_ty::impls::impl_views_for_type(
            self.db,
            baml_compiler2_hir::file_package::file_package(self.db, self.file).root,
            &recv,
            // Structural roots are bare names; keep those whose closure
            // reaches the target.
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

    /// The interface a *concrete* receiver provides `method` through — the realized
    /// view of the impl whose interface (or its `requires` closure) declares it.
    /// `None` for non-concrete receivers (interfaces/type-vars take their view from
    /// the type itself) and for methods no impl provides.
    fn dispatch_target_for_concrete(
        &self,
        recv_ty: &Tir2Ty,
        method: &Name,
    ) -> Option<InterfaceTypeView> {
        // A literal-typed receiver is concrete and dispatches as its base
        // primitive — the same widening `l1_impl_views_for_recv` applies below,
        // hoisted so the kind test admits `(3.0).cmp(x)` rather than dropping it
        // to the direct-call path, which would name an interface-keyed global
        // that a required method has no body for.
        let recv_ty = &widen_literal_bases(recv_ty);
        if let Tir2Ty::Tuple(_) = recv_ty {
            let compare = self.baml_decl("ops", "Compare");
            return self
                .interface_ref_of_type_name(&compare)
                .and_then(|interface| self.interface_method_shape(interface, method))
                .map(|_| (compare, Box::default(), Box::default()));
        }
        // Only concrete receivers — interfaces/type-vars dispatch via the
        // arms above. Containers are concrete too (`implements<T> I for T[]`),
        // and so is a reflected type value (`reflect.Type` is its canonical
        // class: `implement baml.ToString for reflect.Type` provides its
        // `to_string`, and a runtime compile — with no stdlib source to
        // devirtualize against — can reach that body only by dispatching).
        if !matches!(
            recv_ty,
            Tir2Ty::Class(..)
                | Tir2Ty::Enum(..)
                | Tir2Ty::EnumVariant(..)
                | Tir2Ty::TypeAlias(..)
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
        // Fast pre-filter: a member name no in-scope interface declares can
        // never dispatch through an impl, so skip the per-call impl enumeration
        // entirely. `l1_impl_views_for_recv` probes every impl block's pattern
        // against the receiver (each probe running alias normalization / subtype
        // checks via the canonical algebra), so this hash lookup collapses the
        // dominant "plain method / field access" case — where the accessed
        // member is not an interface method — to O(1). Correctness: the set is
        // the union of every method declared by any reachable interface, so any
        // name that COULD dispatch is still present and falls through to the
        // full enumeration + `mir_interface_declares_method` check below.
        if !self.interface_method_names.contains(method) {
            return None;
        }
        self.canonical_dispatch_view(recv_ty, method)
    }

    /// Whether `iface_qtn` or any interface in its `requires` closure declares a
    /// method named `method`. Mirrors the TIR-side check; used by
    /// `dispatch_target_for_concrete`.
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

    /// Whether `tn` names an interface declaration, wherever it is declared.
    ///
    /// A direct question about the name, not a lookup in a set of known
    /// implementors: an interface with no implementors in this compilation is still
    /// an interface, and one with implementors elsewhere is not more of one.
    fn is_interface_type_name(&self, tn: &DeclName) -> bool {
        self.interface_ref_of_type_name(tn).is_some()
    }

    /// What the interface named by `iface_tn` says `member` is, DIRECTLY — in
    /// its own declaration, not via its `requires` closure — wherever the
    /// interface is declared (`hir_ty::layout::interface_member`). `None` means
    /// the name is not an interface this compilation can read at all — which
    /// is not the same as "the member is absent" (see
    /// [`InterfaceMember::Undeclared`]).
    fn interface_declares(&self, iface_tn: &DeclName, member: &Name) -> Option<DeclaredMember> {
        self.decl_interface_declares(iface_tn, member)
    }

    /// [`Self::interface_declares`] keyed on a resolved declaration name — the
    /// form the `requires` walk already holds.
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
            DeclaredMember::Method => InterfaceMember::Method { declaring },
            DeclaredMember::Field { index } => InterfaceMember::Field { declaring, index },
        };
        if let Some(declared) = self.interface_declares(&view.0, member) {
            return found(view.clone(), declared);
        }
        // The closure walk repeats the root view at index 0; it was just
        // checked, and re-checking it is harmless (same answer, one extra
        // lookup) — so the walk is consumed whole rather than sliced.
        self.interface_closure_type_name_views(&view.0, &view.1, &view.2)
            .and_then(|views| {
                views.into_iter().find_map(|v| {
                    let declared = self.interface_declares(&v.0, member)?;
                    Some(found(v, declared))
                })
            })
            .unwrap_or(InterfaceMember::Undeclared)
    }

    /// The interface view an interface-mediated CALL of `member` keys on, or
    /// `None` when the call must not dispatch at all.
    ///
    /// The call-road reading of [`Self::resolve_interface_member`], stated
    /// once for every road that lowers a call: a METHOD dispatches on its
    /// declaring interface (a `requires` ancestor's impl is where the method
    /// lives, so keying on the receiver's own interface would miss it); a
    /// FIELD is not dispatchable, whatever its type, and the caller must fall
    /// through to the value road (read through the virtual-field view, then
    /// call the value indirectly); an UNDECLARED name declines too. Every
    /// interface's declaration is readable by identity, on either lane, so
    /// "undeclared" is a fact about the closure, not a gap in what this
    /// compilation can see. Dispatching an undeclared method on the view as
    /// given would emit a `VirtualCall` the VM refuses at run time
    /// ("interface `I` declares no method `m`").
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
            // A FIELD is not dispatchable and an UNDECLARED member has no
            // declaring interface on either lane; the call roads decline both
            // before reaching here (`dispatch_view_for_call`). Neither can
            // name a better view than the one asked about, so dispatch stays
            // keyed on it — never a silent re-targeting.
            InterfaceMember::Field { .. } | InterfaceMember::Undeclared => view.clone(),
        }
    }

    /// The checker's type for an expression, as a runtime type. The checker
    /// types every expression of a body it accepts, so a missing entry is an
    /// internal inconsistency: an expression the checker was never given, or
    /// one read against the other arena's results. Never a type to stand in
    /// for.
    fn expr_ty(&self, expr_id: AstExprId) -> Lowered<RuntimeTy> {
        self.tir_expr_type(expr_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
            .ok_or_else(|| self.internal_error("no type recorded for expression", expr_id))
    }

    /// Compute the `TyTemplate` slice for the class-level type args of a class
    /// construction expression.
    ///
    /// Returns `vec![]` for non-generic (or unresolved) classes.
    fn class_type_arg_templates(&self, expr_id: AstExprId) -> Vec<TyTemplate> {
        let generic_params = self.enclosing_generic_params();
        match self.tir_expr_type(expr_id) {
            Some(Tir2Ty::Class(_, type_args)) if !type_args.is_empty() => type_args
                .iter()
                .map(|t| self.ty_to_template(t, &generic_params))
                .collect(),
            _ => vec![],
        }
    }

    /// The element-type template for an array-literal expression — the `T` of
    /// its `T[]` static type — for [`Rvalue::Array`]. A generic element maps to
    /// a `TypeArgRef` so it resolves against the frame's type args at runtime.
    /// The checker types every array literal as a list.
    fn array_element_template(&self, expr_id: AstExprId) -> Lowered<TyTemplate> {
        let generic_params = self.enclosing_generic_params();
        match self.tir_expr_type(expr_id) {
            Some(Tir2Ty::List(elem)) => Ok(self.ty_to_template(elem, &generic_params)),
            _ => Err(self.internal_error("the checker typed an array literal as no list", expr_id)),
        }
    }

    fn tuple_element_templates(
        &self,
        expr_id: AstExprId,
        arity: usize,
    ) -> Lowered<Vec<TyTemplate>> {
        let generic_params = self.enclosing_generic_params();
        match self.tir_expr_type(expr_id) {
            Some(Tir2Ty::Tuple(slots)) if slots.len() == arity => Ok(slots
                .iter()
                .map(|slot| self.ty_to_template(slot, &generic_params))
                .collect()),
            _ => Err(self.internal_error(
                "the checker typed a tuple literal as no tuple of its arity",
                expr_id,
            )),
        }
    }

    /// The key/value type templates for a map-literal expression — the `K`/`V`
    /// of its `map<K, V>` static type — for [`Rvalue::Map`]. The checker
    /// types every map literal as a map.
    fn map_kv_templates(&self, expr_id: AstExprId) -> Lowered<(TyTemplate, TyTemplate)> {
        let generic_params = self.enclosing_generic_params();
        match self.tir_expr_type(expr_id) {
            Some(Tir2Ty::Map { key, value, .. }) => Ok((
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
    fn object_class_type_arg_templates(&mut self, expr_id: AstExprId) -> Vec<TyTemplate> {
        if let Some(plan) = self.tir_call_plan(expr_id).cloned()
            && !plan.slots.is_empty()
        {
            let generic_params = self.enclosing_generic_params();
            return plan
                .slots
                .iter()
                .map(|slot| self.ty_to_template(&slot.emission_ty, &generic_params))
                .collect();
        }
        self.class_type_arg_templates(expr_id)
    }

    /// The checker's type for a pattern binding, as a runtime type. Like
    /// [`Self::expr_ty`], a missing entry is an internal inconsistency.
    fn pat_ty(&self, pat_id: AstPatId) -> Lowered<RuntimeTy> {
        self.tir_pat_type(pat_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
            .ok_or_else(|| MirInternalError {
                message: "no type recorded for pattern".to_string(),
                span: self.span_for_pat(pat_id).or_else(|| {
                    self.builder
                        .current_source_span
                        .and_then(|s| self.interner.resolve_span(s))
                }),
            })
    }

    /// Get the TIR-inferred root segment type for a multi-segment Path expression.
    /// Returns `None` if no root type was recorded (e.g. single-segment paths).
    fn path_root_ty(&self, expr_id: AstExprId) -> Option<RuntimeTy> {
        self.tir_path_root_type(expr_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    /// The global variable this path expression's root names, if any. The checker records every
    /// such root (`InferenceResult::global_roots`), qualified (`root.ns.x`,
    /// lowered here as the bare `x` it names — see `with_bare_global_paths`)
    /// or bare.
    fn top_level_let_at(
        &self,
        expr_id: AstExprId,
    ) -> Option<baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>> {
        self.tir_global_root(expr_id).map(|root| root.binding)
    }

    /// Whether a path expression's root names a top-level `let` — i.e. whether
    /// it denotes a runtime **value** even though it is not a lexical binding.
    fn path_root_is_top_level_let(&self, expr_id: AstExprId) -> bool {
        self.top_level_let_at(expr_id).is_some()
    }

    /// Materialize a **top-level `let`**'s current value into a temp, when
    /// `name` resolves to one at this expression's position.
    ///
    /// A top-level binding is an initialized global, not a lexical local, so
    /// such a name has no binding id and no `Place` of its own —
    /// `place_for_path` correctly reports nothing. Every road that wants to
    /// *use* the value (project a field off it, dispatch a method on it) has
    /// to load it first; reporting "no place" as a null operand made a method
    /// call on such a binding a VM type error naming `any`: `Type::of` reads a
    /// null value as the top of the object lattice.
    ///
    /// The temp takes TIR's recorded root type when there is one. A method
    /// call's callee path is typed by the callee road, which does not record a
    /// root; there it takes the type TIR records for the path's segments that
    /// name the binding.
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
        // Hand out a *materialized* copy rather than the global-read local.
        // The first temp is defined as `Use(Constant::GlobalItem)`,
        // which emit's analysis classifies as a pure constant and virtualizes —
        // it is re-emitted at each use instead of being stored. Every consumer
        // that takes an `Operand` is fine with that, which is why `v.join(…)`,
        // `m.keys()` and every other container method work off the first temp.
        // `Rvalue::Len` is the one consumer that takes a `Place`, and a
        // virtualized place does not survive that road — `v.length()` read a
        // slot nothing had written and the VM reported the null as `any`. The
        // copy is an ordinary defined local, so the place is real.
        let materialized = self.checked_temp(root_ty);
        self.assign_operand(
            Place::local(materialized),
            Operand::Copy(Place::local(root_local)),
        );
        Ok(Some(materialized))
    }

    /// Get the TIR-inferred type of `segments[..=seg_idx]` for a multi-segment
    /// local-rooted Path expression. Returns `None` if not recorded.
    #[allow(dead_code)]
    fn path_segment_ty(&self, expr_id: AstExprId, seg_idx: usize) -> Option<RuntimeTy> {
        self.tir_path_segment_type(expr_id, seg_idx)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
    }

    /// Resolve a `TypeExpr` annotation directly to a `baml_type::RuntimeTy`.
    /// Used for `TypedBinding` patterns where TIR may not have populated the
    /// bindings map (e.g. catch arm and match arm patterns).
    fn resolve_type_annotation(&self, ty_expr: &baml_compiler2_ast::TypeExpr) -> RuntimeTy {
        // Lower with the enclosing function's generic params in scope so a type
        // variable in the annotation (`let item: T => …`) resolves faithfully
        // to a `TypeVar` rather than an unresolved `Unknown`. Erasing generics
        // here would make a `: T` pattern a constant-false test, violating the
        // type contract.
        self.runtime()
            .convert(&self.lower_type_annotation_tir(ty_expr))
    }

    /// Lower a pattern's type annotation to TIR with the enclosing function's
    /// generic params in scope, so `TypeVar`s survive and a typed pattern test
    /// lowers to a `TypeArgRef` template (dynamic dispatch on the realized type
    /// argument).
    fn lower_type_annotation_tir(&self, ty_expr: &baml_compiler2_ast::TypeExpr) -> Tir2Ty {
        let generic_params = self.enclosing_generic_params();
        let generic_param_bounds = self.enclosing_generic_param_bounds();
        let pkg_info = file_package(self.db, self.file);
        let pkg_id = pkg_info.root;
        let pkg_items = package_items(self.db, pkg_id);
        lower_expr_in_scope(
            self.db,
            ty_expr,
            pkg_items,
            &pkg_info.namespace_path,
            &generic_params,
            &generic_param_bounds,
            self.body_self_tir_ty(),
        )
    }

    /// Build a `Span` from an expression's source range.
    /// Returns `None` if no source map is available (e.g. synthesized bodies).
    fn span_for_expr(&self, expr_id: AstExprId) -> Option<baml_base::Span> {
        let sm = self.source_map.as_ref()?;
        let range = sm.expr_span(expr_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }

    /// Build a `Span` from a pattern's source range.
    fn span_for_pat(&self, pat_id: AstPatId) -> Option<baml_base::Span> {
        let sm = self.source_map.as_ref()?;
        let range = sm.pattern_span(pat_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }

    /// Build a `Span` from a statement's source range.
    fn span_for_stmt(&self, stmt_id: AstStmtId) -> Option<baml_base::Span> {
        let sm = self.source_map.as_ref()?;
        let range = sm.stmt_span(stmt_id);
        Some(baml_base::Span::new(self.file.file_id(self.db), range))
    }
}

// ─── 3.1: lower_function_body ────────────────────────────────────────────────

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn lower_function_body(&mut self) -> Lowered<MirFunction> {
        let func_loc = self
            .func_loc
            .expect("lower_function_body called on non-function LoweringContext");
        let sig = baml_compiler2_hir::signature::function_signature(self.db, func_loc);

        // Return place _0
        let pkg_info = file_package(self.db, self.file);
        let pkg_id = pkg_info.root;
        let pkg_items = package_items(self.db, pkg_id);

        let ret_ty = sig
            .return_type
            .as_ref()
            .map(|te| self.lower_signature_runtime_ty(te, pkg_items, &pkg_info.namespace_path))
            .unwrap_or(RuntimeTy::Null);
        let ret = self.declare_local(Some(Name::new("_0")), ret_ty, None);

        // Detect enclosing class for `self` parameter resolution
        let index = file_semantic_index(self.db, self.file);
        let func_data = baml_compiler2_hir::item_data::function_data(self.db, func_loc);
        let func_span = baml_compiler2_hir::item_data::function_source_map(self.db, func_loc).span;
        // Set the function-level span on the builder so MirFunction::span is populated.
        if let Some(bcu_span) = self
            .interner
            .intern_span(baml_base::Span::new(self.file.file_id(self.db), func_span))
        {
            self.builder.set_span(bcu_span);
        }
        let func_scope_id = baml_compiler2_hir::item_data::function_scope(self.db, func_loc)
            .expect("every item-tree function has a recorded scope")
            .file_scope_id(self.db);
        let func_scope = &index.scopes[func_scope_id.index() as usize];
        let method_owner = baml_compiler2_hir::item_data::method_owner(self.db, func_loc);
        // A method no declaration owns but that sits in a class's scope.
        let scope_class = func_scope
            .parent
            .and_then(|parent_idx| {
                let parent = &index.scopes[parent_idx.index() as usize];
                if matches!(parent.kind, baml_compiler2_hir::scope::ScopeKind::Class) {
                    parent.name.as_ref()
                } else {
                    None
                }
            })
            .and_then(
                |name| match pkg_items.lookup_type(&pkg_info.namespace_path, name) {
                    Some(Definition::Class(class)) => Some(class),
                    _ => None,
                },
            );
        let enclosing_impl = match method_owner {
            Some(baml_compiler2_hir::item_data::MethodOwner::Impl(impl_loc)) => Some(
                baml_compiler2_hir::item_data::impl_block_data(self.db, impl_loc),
            ),
            _ => None,
        };

        let parameter_defaults =
            baml_compiler2_hir::signature::function_parameter_defaults(self.db, func_loc);

        // Parameter locals _1..=_n
        // For `self` with no annotation, use the active rule receiver pattern
        // for out-of-body implementations, otherwise the enclosing class type.
        let mut takes_never = false;
        for (param_idx, param) in sig.params.iter().enumerate() {
            let param_ty = if param.name.as_str() == "self"
                && matches!(param.ty.kind, baml_compiler2_ast::TypeExprKind::Missing)
            {
                if let Some(imp) = enclosing_impl {
                    let generic_params = self.enclosing_generic_params();
                    let generic_param_bounds = self.enclosing_generic_param_bounds();
                    let tir_ty = lower_ref_in_scope(
                        self.db,
                        &imp.type_refs,
                        imp.for_target,
                        pkg_items,
                        &pkg_info.namespace_path,
                        &generic_params,
                        &generic_param_bounds,
                        None,
                    );
                    self.convert_tir_ty_for_runtime(&tir_ty)
                } else if matches!(
                    method_owner,
                    Some(
                        baml_compiler2_hir::item_data::MethodOwner::Class(_)
                            | baml_compiler2_hir::item_data::MethodOwner::Interface(_)
                    )
                ) {
                    // The checker's own type for `self`, from the item-tree
                    // owner (an `implements` block's methods sit in the
                    // block's scope, not the class's). In a class it is the
                    // class at its own generic parameters, a builtin's
                    // carrier being the builtin (`self` in `class Float` is
                    // a `float`, in `class Array<T>` a `T[]`); in an
                    // interface's default method it is the method's `Self`
                    // parameter, bound by each call.
                    baml_compiler2_hir_ty::lower::function_signature(self.db, func_loc)
                        .params
                        .iter()
                        .find(|checked| checked.name.as_str() == "self")
                        .map_or(RuntimeTy::Null, |checked| {
                            self.convert_tir_ty_for_runtime(&checked.ty)
                        })
                } else {
                    scope_class.map_or(RuntimeTy::Null, |class| {
                        self.runtime()
                            .convert(&baml_compiler2_hir_ty::lower::class_self_ty(self.db, class))
                    })
                }
            } else {
                self.lower_signature_runtime_ty(&param.ty, pkg_items, &pkg_info.namespace_path)
            };
            takes_never |= matches!(param_ty, RuntimeTy::Never);
            if parameter_defaults.param_default(param_idx).is_some() {
                // The caller may pass nothing here: the prologue binds the
                // parameter's name to a local of its own.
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
            let frame_params = self.enclosing_generic_params();
            let type_param_names: Vec<String> = baml_type::RuntimeGenericLayout::new(&frame_params)
                .params()
                .iter()
                .map(|param| param.name().to_string())
                .collect();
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
            let dummy = MirBuilder::new(callee.clone(), 0);
            let builder = std::mem::replace(&mut self.builder, dummy);
            let mut mir = builder.build_from_body(
                self.interner,
                crate::function_layout(self.db, DeclRef::Source(func_loc)),
                parsed_body,
            );
            optimize::optimize_function(self.interner, &callee, &mut mir, self.opt);
            return Ok(mir);
        }

        // Entry and exit blocks
        let entry = self.builder.create_block();
        let exit = self.builder.create_block();
        self.exit_block = exit;
        self.builder.set_current_block(entry);
        if takes_never {
            self.never_entered();
        }

        self.lower_default_parameter_prologue(func_data, &parameter_defaults)?;
        self.lower_trace_hook_prologue(func_loc)?;
        self.lower_cleanup_guard_prologue(func_loc, ret);

        // Lower root expression into return place
        let root_expr = self.body.root_expr;
        if let Some(root) = root_expr {
            self.lower_expr(root, Place::local(ret))?;
        } else {
            self.assign_constant(Place::local(ret), Constant::Null);
        }

        // Goto exit, emit Return terminator
        if !self.builder.is_current_terminated() {
            self.builder.goto(self.exit_block);
        }
        self.builder.set_current_block(self.exit_block);
        self.builder.return_();

        if cfg!(debug_assertions) {
            self.verify_bindings_recorded(self.current_scope, None);
        }

        // Take the builder out of self to call `build()` which consumes it
        let callee = self.builder.callee().clone();
        let dummy = MirBuilder::new(callee.clone(), 0);
        let builder = std::mem::replace(&mut self.builder, dummy);
        let mut mir = builder.build(
            self.interner,
            crate::function_layout(self.db, DeclRef::Source(func_loc)),
        );
        optimize::optimize_function(self.interner, &callee, &mut mir, self.opt);

        // Drain any lambda functions lowered during this function's body into the
        // MirFunction's lambdas list.  The lambda_idx values in MakeClosure rvalues
        // index into this vec.
        mir.lambdas = std::mem::take(&mut self.pending_lambdas);

        Ok(mir)
    }

    /// The entry of a function with a parameter declared `never`: no call
    /// passes a value of `never`, so control is never here. The body that
    /// follows is lowered into a block nothing enters.
    fn never_entered(&mut self) {
        self.builder.unreachable();
        let dead = self.builder.create_block();
        self.builder.set_current_block(dead);
    }

    /// BEP-042 / BEP-093: emit the run-once guard prologue for a class's
    /// in-body `implements baml.Cleanup { function cleanup(self) ... }` method:
    ///
    /// ```ignore
    /// if (!baml._cleanup_begin(self)) { return null; }
    /// ```
    ///
    /// Emitted in MIR lowering (after name resolution) so bare inherent
    /// `cleanup` methods and methods of unrelated interfaces are never guarded.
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
        // The hook's settings when it takes them, `true` when it does not,
        // and `null` when no hook runs.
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
        let settings = self.temp(crate::ir::decl_union_of(
            self.db,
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
        // Declaration identity protects user hooks with the same spelling.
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

    /// For each defaulted parameter, in order: the local the body reads the
    /// parameter's name as, holding what the caller passed or else the
    /// default, evaluated here. A default may read the parameters before it.
    fn lower_default_parameter_prologue(
        &mut self,
        func_data: &baml_compiler2_hir::item_data::FunctionData,
        parameter_defaults: &baml_compiler2_hir::signature::FunctionParameterDefaults,
    ) -> Lowered<()> {
        for index in 0..func_data.params.len() {
            let Some(default_ref) = parameter_defaults.param_default(index) else {
                continue;
            };

            let binding = BindingId::parameter(self.current_scope, index);
            let Some(&param_local) = self.binding_locals.get(&binding) else {
                unreachable!("every parameter is declared before the prologue")
            };
            let param = &func_data.params[index];
            let ty = self.local_decl_ty(param_local);
            // A closure capturing the parameter captures this local, which is
            // celled here, before either arm writes it.
            let value = if self.binding_is_captured(binding) {
                self.declare_captured_local(Some(param.name.clone()), ty, None)
            } else {
                self.declare_local(Some(param.name.clone()), ty, None)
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
        let saved_body = std::mem::replace(
            &mut self.body,
            with_bare_global_paths(
                defaults.exprs.clone(),
                self.tables.of(InferenceRoot::ParameterDefaults),
            ),
        );
        let saved_source_map = self.source_map.replace(defaults.source_map.clone());
        let saved_metadata_scope = self.current_metadata_scope;
        self.current_metadata_scope = MetadataScope::ParameterDefault(self.current_scope);
        let saved_root =
            std::mem::replace(&mut self.inference_root, InferenceRoot::ParameterDefaults);
        self.lower_expr(expr_id, dest)?;
        self.inference_root = saved_root;
        self.current_metadata_scope = saved_metadata_scope;
        self.source_map = saved_source_map;
        self.body = saved_body;
        Ok(())
    }

    /// Lower a top-level let binding's initializer into a zero-arg `MirFunctionBody`.
    ///
    /// The resulting body has arity 0, a single `_0` return place declared
    /// the global's value type (what every reader of the global is told),
    /// and evaluates the initializer expression, leaving the result in `_0`.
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
        let ret = self.declare_local(Some(Name::new("_0")), ret_ty, None);

        // Entry and exit blocks
        let entry = self.builder.create_block();
        let exit = self.builder.create_block();
        self.exit_block = exit;
        self.builder.set_current_block(entry);

        // Lower root expression into return place
        if let Some(root) = self.body.root_expr {
            self.lower_expr(root, Place::local(ret))?;
        } else {
            self.assign_constant(Place::local(ret), Constant::Null);
        }

        // Goto exit, emit Return terminator
        if !self.builder.is_current_terminated() {
            self.builder.goto(self.exit_block);
        }
        self.builder.set_current_block(self.exit_block);
        self.builder.return_();

        if cfg!(debug_assertions) {
            self.verify_bindings_recorded(self.current_scope, None);
        }

        // Take the builder out and build the MirFunctionBody
        let dummy = MirBuilder::new(self.builder.callee().clone(), 0);
        let builder = std::mem::replace(&mut self.builder, dummy);
        let mut body = builder.build_body(self.interner);
        optimize::optimize_function_body(self.interner, &mut body, self.opt, self.file);
        Ok(body)
    }

    /// Lower a lambda expression into a nested `MirFunction` and emit a
    /// `Rvalue::MakeClosure` assignment into `dest`.
    ///
    /// Saves all parent-body state, sets up a fresh builder for the lambda,
    /// lowers the lambda body, then restores the parent state.  The completed
    /// `MirFunction` is pushed into `self.pending_lambdas`; its index becomes
    /// the `lambda_idx` in the emitted `MakeClosure` rvalue.
    ///
    /// Captures are empty in Phase 3 (non-capturing lambdas only).
    #[allow(clippy::cast_possible_truncation)]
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

        // Find the lambda's FileScopeId from the HIR index.
        // The HIR builder registered a ScopeKind::Lambda at the lambda expression's span.
        let lambda_scope_id: FileScopeId = if let Some(ref sm) = self.source_map {
            let lambda_span = sm.expr_span(expr_id);
            let index = file_semantic_index(self.db, self.file);
            // Two functions can carry a lambda at the *same* source span — an
            // LLM function and its synthesized companions all share the parent's
            // ranges (e.g. the `@spec` companion's prompt closure vs the
            // parent's prompt-tag closure). A bare range match would pick
            // whichever lambda scope appears first in the file, binding this
            // lambda to the *other* function's captures. Disambiguate by
            // preferring the lambda scope nested within the function currently
            // being lowered; fall back to the first range match (mirrors
            // `build_tagged_body_closure`).
            index
                .lambda_scope_for_within(self.current_scope, lambda_span)
                .or_else(|| index.lambda_scope_for(lambda_span))
                .unwrap_or(self.current_scope)
        } else {
            self.current_scope
        };

        // The body is an expression in the arena already installed — a lambda
        // owns no `ExprBody`, so there is nothing to swap in.
        let Some(lambda_root) = func_def.body else {
            // No body — emit a panic stub and return.
            return Err(self.internal_error("lambda without body", expr_id));
        };

        // Read HIR captures for this lambda scope.
        // `captures` lists the exact binding identities that the lambda reads
        // from enclosing scopes. We build `capture_indices` so path/lvalue
        // lowering can emit `Place::Capture(idx)` without collapsing shadows by name.
        let hir_captures: Vec<(Name, BindingId)> = {
            let index = file_semantic_index(self.db, self.file);
            index
                .scope_bindings
                .get(lambda_scope_id.index() as usize)
                .map(|sb| sb.captures.clone())
                .unwrap_or_default()
        };
        let lambda_capture_indices: HashMap<BindingId, usize> = hir_captures
            .iter()
            .enumerate()
            .map(|(i, (_, binding_id))| (*binding_id, i))
            .collect();

        // Save parent state.
        let saved_builder =
            std::mem::replace(&mut self.builder, MirBuilder::new(lambda_callee.clone(), 0));
        let saved_binding_locals = std::mem::take(&mut self.binding_locals);
        let saved_catch_rethrow_locals = std::mem::take(&mut self.catch_rethrow_locals);
        let saved_exit_block = self.exit_block;
        let saved_loop_context = self.loop_context.take();
        // BEP-042: a lambda body is its own cleanup region — reset the defer
        // stack so it never replays the parent's defers, restore it after.
        let saved_defer_stack = std::mem::take(&mut self.defer_stack);
        let saved_current_scope = self.current_scope;
        let saved_metadata_scope = self.current_metadata_scope;
        // A lambda declares no generic parameters of its own, so its frame is
        // exactly the enclosing one and nothing is appended for the body. The
        // save/restore stays because the body may itself contain lambdas.
        let saved_lambda_generic_params = self.lambda_generic_params.clone();
        // NOTE: synthetic_ordinals is intentionally NOT saved — its counters
        // keep incrementing across the whole function for uniqueness.
        //
        // pending_lambdas IS saved so each lambda collects only its own direct
        // children. The lambda body's nested lambdas are collected separately
        // and attached to the lambda as its `.lambdas` field.
        let saved_pending_lambdas = std::mem::take(&mut self.pending_lambdas);
        let saved_capture_indices = self.capture_indices.take();
        // Save transitive_captures_needed: after lowering this lambda's body,
        // newly discovered transitive captures will be in this field.  We save
        // the parent's list and restore it after collecting.
        let saved_transitive_captures = std::mem::take(&mut self.transitive_captures_needed);

        // Switch to the lambda scope and install capture map.
        // Always use Some(map) — even for empty HIR captures — so that
        // add_transitive_capture can extend it at runtime.
        self.current_scope = lambda_scope_id;
        self.current_metadata_scope = MetadataScope::Body(lambda_scope_id);
        self.capture_indices = Some(lambda_capture_indices);

        // Set up a fresh builder with the correct arity.
        let arity = func_def.params.len();
        self.builder = MirBuilder::new(lambda_callee.clone(), arity);
        for (index, (_, binding)) in hir_captures.iter().enumerate() {
            self.declare_capture(index, *binding);
        }
        // The lambda's definition span is its expression, so its metadata
        // names the file its body's line table points into.
        if let Some(span) = lambda_definition_span
            && let Some(bcu_span) = self.interner.intern_span(span)
        {
            self.builder.set_span(bcu_span);
        }

        // Keep the checked parameter types for interface dispatch inside the
        // lambda, including inferred parameters and enclosing generic bounds.
        let saved_lambda_param_tir_types = self.lambda_param_tir_types.clone();
        // BEP-062: collect the runtime signature alongside, so emit can stamp
        // it onto the compiled `Function` object. Top-level declarations get
        // theirs from TIR `func_data` during emit; lambdas have no `func_data`,
        // and without this a closure value carries no signature at all (which
        // `reflect.signature` / `reflect.call_any` consume).
        // A lambda's signature is templated over the *enclosing* frame's slots:
        // `MakeClosure` captures that frame's type args onto the closure, and
        // the body's own `TypeArgRef`s index the same list, so substituting a
        // closure value's captured args reconstructs its signature exactly.
        let sig_frame_params = self.enclosing_generic_params();
        let sig_template = |this: &Self, tir_ty: &Tir2Ty| {
            tir2_to_template(tir_ty, &this.runtime(), &sig_frame_params)
        };
        // Inference owns every signature slot, whether written or omitted.
        // Re-lowering annotations here loses solved `_` holes. Use the same
        // checked types for locals, interface dispatch, and runtime reflection.
        //
        // Cloned out: the accessor's borrow is tied to `self` since the
        // dual provider, and the signature pieces outlive mutations below.
        let (param_types, return_type, throws_type) = match self.tir_expr_type(expr_id).cloned() {
            Some(Tir2Ty::Function {
                params,
                ret,
                throws,
                ..
            }) => (params, *ret, *throws),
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

        // Declare return place _0, then parameter locals _1..=_n.
        let ret = self.declare_local(Some(Name::new("_0")), ret_local_ty, None);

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

        // Create entry and exit blocks.
        let entry = self.builder.create_block();
        let exit_blk = self.builder.create_block();
        self.exit_block = exit_blk;
        self.builder.set_current_block(entry);
        if takes_never {
            self.never_entered();
        }

        // Lower the body expression into the return place.
        self.lower_expr(lambda_root, Place::local(ret))?;

        // Terminate: goto exit, then return.
        if !self.builder.is_current_terminated() {
            self.builder.goto(self.exit_block);
        }
        self.builder.set_current_block(self.exit_block);
        self.builder.return_();

        if cfg!(debug_assertions) {
            self.verify_bindings_recorded(lambda_scope_id, None);
        }

        // Build the lambda MirFunction.
        // First, collect any nested lambdas that were encountered while lowering
        // this lambda's body (direct children only — saved_pending_lambdas holds
        // any lambdas from the parent scope that were already pending before
        // entering this lambda).
        let nested_lambdas = std::mem::take(&mut self.pending_lambdas);

        let dummy = MirBuilder::new(lambda_callee.clone(), 0);
        let lambda_builder = std::mem::replace(&mut self.builder, dummy);
        // A lambda cannot declare a default.
        let mut lambda_mir =
            lambda_builder.build(self.interner, baml_type::CallLayout::positional(arity));
        lambda_mir.scoped_type_params = self.scoped_type_params();
        optimize::optimize_function(self.interner, &lambda_callee, &mut lambda_mir, self.opt);
        // Attach nested lambdas as direct children.
        lambda_mir.lambdas = nested_lambdas;
        let bcu_param_types = sig_param_types
            .iter()
            .map(|t| self.interner.intern_template(t))
            .collect();
        let bcu_return_type = self.interner.intern_template(&sig_return_type);
        let bcu_throws_type = self.interner.intern_template(&sig_throws_type);
        lambda_mir.signature = Some(crate::ir::RuntimeSignature {
            // A lambda carries neither a docstring nor generic parameters.
            docstring: None,
            display_type_params: Vec::new(),
            // Its frame is the enclosing one, captured by `MakeClosure`.
            type_param_names: RuntimeGenericLayout::new(&sig_frame_params)
                .params()
                .iter()
                .map(|param| param.name().to_string())
                .collect(),
            generic_param_bounds: Vec::new(),
            display_param_types: sig_display_param_types,
            display_return_type: sig_display_return_type,
            param_names: func_def.params.iter().map(|p| p.name.to_string()).collect(),
            param_has_default: func_def
                .params
                .iter()
                .map(|p| p.default.is_some())
                .collect(),
            param_types: bcu_param_types,
            return_type: bcu_return_type,
            throws_type: bcu_throws_type,
        });

        // Collect transitive captures that inner lambda bodies discovered were
        // needed (names that weren't in hir_captures but that inner lambdas
        // required via transitive capture).
        let newly_needed_transitive = std::mem::take(&mut self.transitive_captures_needed);

        // Restore parent state.
        self.lambda_param_tir_types = saved_lambda_param_tir_types;
        self.builder = saved_builder;
        self.binding_locals = saved_binding_locals;
        self.catch_rethrow_locals = saved_catch_rethrow_locals;
        self.exit_block = saved_exit_block;
        self.loop_context = saved_loop_context;
        self.defer_stack = saved_defer_stack;
        self.current_scope = saved_current_scope;
        self.current_metadata_scope = saved_metadata_scope;
        self.lambda_generic_params = saved_lambda_generic_params;
        self.capture_indices = saved_capture_indices;
        // Restore parent's pending_lambdas (siblings of this lambda).
        self.pending_lambdas = saved_pending_lambdas;
        // Restore the parent's transitive captures (not ours).
        self.transitive_captures_needed = saved_transitive_captures;

        // Extend hir_captures with any transitively-needed names discovered
        // during body lowering (for inner lambdas that needed grandparent vars).
        // Do NOT propagate here — the capture operands building loop below will
        // handle propagation by pushing to `transitive_captures_needed` when a
        // name is not found in the current scope's locals or captures.
        let mut extended_hir_captures = hir_captures;
        for binding_id in newly_needed_transitive {
            if !extended_hir_captures
                .iter()
                .any(|(_, existing)| *existing == binding_id)
            {
                extended_hir_captures.push((Name::new("_capture"), binding_id));
            }
        }

        // Build capture operands from restored parent locals/captures.
        // Each captured name must be in the parent's locals map; we pass the cell
        // pointer (the slot itself, not the inner value) via Operand::Copy(Place::Local(local)).
        // The emit phase later replaces this with a LoadVar of the cell slot (not LoadDeref).
        //
        // If a name is not in the parent's locals AND not in the parent's
        // capture_indices, we add it as a transitive capture of the current
        // lambda — i.e. the current lambda (f) will need to capture it from ITS
        // parent, and g will receive it via f's capture slot.
        let mut capture_operands: Vec<Operand> = Vec::with_capacity(extended_hir_captures.len());
        for (_, binding_id) in &extended_hir_captures {
            if let Some(&local) = self.binding_locals.get(binding_id) {
                // The operand is the cell pointer, which the local holds only
                // because HIR's capture analysis marked the binding when it
                // was declared. A miss here is a HIR/MIR disagreement.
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
                // The variable is itself a capture in the current scope.
                capture_operands.push(Operand::Copy(Place::Capture(cap_idx)));
            } else {
                // Not in current scope's locals or captures: a new transitive
                // capture of the current lambda, which our parent passes
                // through to us and we forward to the inner lambda.
                let new_idx = self.ensure_transitive_capture(*binding_id);
                capture_operands.push(Operand::Copy(Place::Capture(new_idx)));
            }
        }

        // Push this lambda into the parent's pending_lambdas and emit MakeClosure.
        let lambda_pending_idx = self.pending_lambdas.len();
        self.pending_lambdas.push(lambda_mir);

        // Build TyTemplate entries for each enclosing generic type param so
        // the closure can materialise them at runtime.  These resolve in the
        // **outer** frame (TypeArgRef(N) → outer frame.type_args[N]).
        let type_arg_templates = self
            .enclosing_runtime_type_arg_templates()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();

        self.builder.assign(
            dest,
            Rvalue::MakeClosure {
                lambda_idx: lambda_pending_idx,
                captures: capture_operands,
                type_arg_templates,
            },
        );
        Ok(())
    }
}

// ─── 3.1b: Tagged-template lowering (BEP-049 §10 / M4e.1) ─────────────────────

impl<'db> LoweringContext<'_, 'db> {
    /// The exported row a callee expression names, following the same
    /// flat-vs-path-member precedence as the source-location helpers.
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

    /// Lower a tagged template (a `TAGGED_TEMPLATE_EXPR`) to a
    /// `tag(body = <closure>)` call, where the closure builds a
    /// `baml.TaggedString { parts, values }` from the template segments.
    ///
    /// The closure is hand-rolled (there is no AST `Expr::Lambda`): HIR
    /// registered a `ScopeKind::Lambda` spanning the tagged-template expr so
    /// captures are computed; we replicate `lower_lambda`'s skeleton but supply
    /// the body params (from the tag's `body: (...) -> baml.TaggedString`
    /// signature) and the array-builder body ourselves. The interpolation
    /// expressions live in the *current* `ExprBody`, so unlike `lower_lambda`
    /// we do NOT swap `self.body`/`self.source_map`.
    fn lower_tagged_template(
        &mut self,
        expr_id: AstExprId,
        tag: AstExprId,
        body: AstExprId,
        segments: &[baml_compiler2_ast::TemplateSegment],
        dest: Place,
    ) -> Lowered<()> {
        // ── Resolve the tag function. TIR (M4d.3) already validated it is a
        //    //baml:tagged_string fn whose first param is
        //    `body: (...) -> baml.TaggedString`; resolve again for its callee
        //    + signature (the body-lambda param names/types). ──
        let tag_span_start = self
            .source_map
            .as_ref()
            .map(|sm| sm.expr_span(tag).start())
            .unwrap_or_default();
        // Prefer the resolution TIR recorded for the tag expression. A qualified
        // tag like `ai.prompt` is a multi-segment path whose `func_loc`
        // lives in `resolutions` (`infer_multi_segment_path`); resolving only
        // the bare last segment (`prompt`) in the user's scope would miss it.
        // Fall back to bare-name resolution for unqualified, in-file tags.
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
            // Unreachable in well-typed programs (TIR rejects non-function
            // tags); guard so codegen never proceeds on a malformed tag.
            return Err(
                self.internal_error("tagged-template tag did not resolve to a function", expr_id)
            );
        };
        let tag_callee = DeclRef::Source(tag_func_loc);

        // ── Body-lambda params + closure type from the tag's `body` param. ──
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

        // ── Static segment layout (text + interp only) → fixed-array fast path
        //    (M4e.1a). `None` ⇒ a `${for}`/`${if}` block is present, so the
        //    closure body lowers the desugared `body` flatten block instead
        //    (M4e.1b). ──
        let static_layout = Self::collect_static_tagged_segments(segments);

        // ── Hand-roll the body closure → an Operand. ──
        let closure_op =
            self.build_tagged_body_closure(expr_id, body, &body_params, closure_ty, static_layout)?;

        // ── Emit `tag(closure)` → dest. The result is the template's value. ──
        // The checker accepts only a tag whose frame is the effect of its
        // `body` parameter (a tag with type parameters of its own needs
        // explicit arguments, which a template cannot write); that effect is
        // the body closure's.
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
        match &dest {
            Place::Local(_) => {
                self.builder
                    .call_with_type_args(callee, args, ntypeargs, false, dest, target);
                self.builder.set_current_block(target);
            }
            _ => {
                let ty = self.expr_ty(expr_id)?;
                let tmp = self.checked_temp(ty);
                self.builder.call_with_type_args(
                    callee,
                    args,
                    ntypeargs,
                    false,
                    Place::local(tmp),
                    target,
                );
                self.builder.set_current_block(target);
                self.assign_operand(dest, Operand::Copy(Place::local(tmp)));
            }
        }
        Ok(())
    }

    /// Flatten text/interpolation segments into `(parts, value_exprs)` honoring
    /// `parts.len() == value_exprs.len() + 1`. Returns `None` if any
    /// `${for}`/`${if}` block or value-less `${…}` is present (the flatten
    /// body runs those).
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
                    // Close the current literal part, then record the value.
                    parts.push(std::mem::take(&mut cur));
                    values.push(*e);
                }
                // Statements, loops and branches run in the flatten body.
                TemplateSegment::Effect { .. }
                | TemplateSegment::For { .. }
                | TemplateSegment::CStyleFor { .. }
                | TemplateSegment::If { .. } => return None,
            }
        }
        parts.push(cur); // trailing part (possibly empty) → parts.len()==values.len()+1
        Some((parts, values))
    }

    /// Hand-roll the tagged-template body closure, returning the closure value.
    /// Replicates `lower_lambda`'s state-save / param-decl / build / capture /
    /// `MakeClosure` skeleton, replacing the AST-body lowering with the
    /// array-builder (`static_layout`). `self.body`/`self.source_map` are NOT
    /// swapped — the interpolation exprs live in the current `ExprBody`.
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

        // Find the HIR Lambda scope registered for this tagged template (its
        // span == the tagged-template expr span; see HIR walk_tagged_template_body).
        let lambda_scope_id: FileScopeId = if let Some(ref sm) = self.source_map {
            let span = sm.expr_span(expr_id);
            let index = file_semantic_index(self.db, self.file);
            // Two functions can carry a tagged template at the *same* source
            // span — notably a new-mode LLM function and its `@spec`
            // companion, both synthesized from the one `prompt`…`` at
            // `llm_body_def.span`. A bare range match would pick whichever
            // lambda scope appears first in the file (the oneshot body's),
            // binding the companion's `${param}` interps to the *other*
            // function's captures. Disambiguate by preferring the lambda scope
            // nested within the function currently being lowered; fall back to
            // the first range match.
            index
                .lambda_scope_for_within(self.current_scope, span)
                .or_else(|| index.lambda_scope_for(span))
                .ok_or_else(|| {
                    self.internal_error(
                        &format!("no HIR lambda scope for the tagged template at {span:?}"),
                        expr_id,
                    )
                })?
        } else {
            self.current_scope
        };

        let hir_captures: Vec<(Name, BindingId)> = {
            let index = file_semantic_index(self.db, self.file);
            index
                .scope_bindings
                .get(lambda_scope_id.index() as usize)
                .map(|sb| sb.captures.clone())
                .unwrap_or_default()
        };
        let lambda_capture_indices: HashMap<BindingId, usize> = hir_captures
            .iter()
            .enumerate()
            .map(|(i, (_, binding_id))| (*binding_id, i))
            .collect();

        // Save parent state. NOTE: body/source_map are intentionally NOT saved
        // — the interpolation exprs live in the current (enclosing) ExprBody.
        let saved_builder =
            std::mem::replace(&mut self.builder, MirBuilder::new(lambda_callee.clone(), 0));
        let saved_binding_locals = std::mem::take(&mut self.binding_locals);
        let saved_catch_rethrow_locals = std::mem::take(&mut self.catch_rethrow_locals);
        let saved_exit_block = self.exit_block;
        let saved_loop_context = self.loop_context.take();
        let saved_current_scope = self.current_scope;
        let saved_metadata_scope = self.current_metadata_scope;
        let saved_pending_lambdas = std::mem::take(&mut self.pending_lambdas);
        let saved_capture_indices = self.capture_indices.take();
        let saved_transitive_captures = std::mem::take(&mut self.transitive_captures_needed);
        let saved_tagged_body_params = std::mem::take(&mut self.tagged_body_param_bindings);

        self.current_scope = lambda_scope_id;
        self.current_metadata_scope = MetadataScope::Body(lambda_scope_id);
        self.capture_indices = Some(lambda_capture_indices);
        // Body params have no HIR binding — record each
        // name with the synthetic `BindingId::parameter` it is given below (same
        // `self.current_scope` and index order as the declare loop), so
        // `lower_path_expr` resolves `${param}` interps to the locals and a nested
        // lambda referencing one can capture it transitively by that BindingId.
        self.tagged_body_param_bindings = body_params
            .iter()
            .enumerate()
            .map(|(idx, (n, _))| (n.clone(), BindingId::parameter(self.current_scope, idx)))
            .collect();

        let arity = body_params.len();
        self.builder = MirBuilder::new(lambda_callee.clone(), arity);
        for (index, (_, binding)) in hir_captures.iter().enumerate() {
            self.declare_capture(index, *binding);
        }

        // Return place _0: the body builds a `baml.TaggedString`.
        let tagged_string = RuntimeTy::Class(
            layout::class_head(
                self.db,
                self.lang_class(baml_base::LangPackage::Baml, &[], "TaggedString"),
            ),
            Box::new([]),
        );
        let ret = self.declare_local(Some(Name::new("_0")), tagged_string, None);

        // Body params _1..=_n (the tag supplies their values when it calls body).
        // Declared captured unconditionally: HIR has no binding for them to
        // consult, and a nested lambda in an interpolation may capture one
        // (one cell per param per template evaluation, a cold path).
        for (param_idx, (name, ty)) in body_params.iter().enumerate() {
            let local = self.declare_captured_local(Some(name.clone()), ty.clone(), None);
            self.record_binding(BindingId::parameter(self.current_scope, param_idx), local);
        }

        let entry = self.builder.create_block();
        let exit_blk = self.builder.create_block();
        self.exit_block = exit_blk;
        self.builder.set_current_block(entry);

        // ── Body: construct `baml.TaggedString { parts, values }`. ──
        // The static layout stands in for the desugared `body` block, whose
        // own statements are then never lowered.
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
                    None,
                );
                self.builder.assign(
                    Place::local(parts_local),
                    // Tagged-template literal parts are always strings.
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
                    None,
                );
                self.builder.assign(
                    Place::local(values_local),
                    // Tagged-template interpolated values are heterogeneous.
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
                // M4e.1b: a `${for}`/`${if}` block is present, so lengths are
                // data-dependent. Lower the desugared `body` flatten block
                // (built at AST lowering, type-checked by TIR): it builds
                // `baml.TaggedString { parts, values }` via empty lists + `push`
                // in real loops/branches. Body-param and capture references
                // inside resolve through the closure scope / capture indices
                // set up above (those don't use the metadata scope).
                //
                // The flatten block's exprs were inferred INLINE in the
                // enclosing function (the tag isn't a real `Expr::Lambda`), so
                // their TIR types/resolutions are keyed under the enclosing
                // body's `MetadataScope` — not this synthetic lambda scope.
                // Temporarily restore it so `expr_ty`/resolution lookups (e.g.
                // resolving `parts.push(...)` to `Array.push` rather than a
                // map-element access) hit the recorded entries.
                let prev_metadata_scope = self.current_metadata_scope;
                self.current_metadata_scope = saved_metadata_scope;
                self.lower_expr(body, Place::local(ret))?;
                self.current_metadata_scope = prev_metadata_scope;
            }
        }

        if !self.builder.is_current_terminated() {
            self.builder.goto(self.exit_block);
        }
        self.builder.set_current_block(self.exit_block);
        self.builder.return_();

        if cfg!(debug_assertions) {
            self.verify_bindings_recorded(lambda_scope_id, skipped_desugar);
        }

        let nested_lambdas = std::mem::take(&mut self.pending_lambdas);
        let dummy = MirBuilder::new(lambda_callee.clone(), 0);
        let lambda_builder = std::mem::replace(&mut self.builder, dummy);
        // A lambda cannot declare a default.
        let mut lambda_mir =
            lambda_builder.build(self.interner, baml_type::CallLayout::positional(arity));
        lambda_mir.scoped_type_params = self.scoped_type_params();
        optimize::optimize_function(self.interner, &lambda_callee, &mut lambda_mir, self.opt);
        lambda_mir.lambdas = nested_lambdas;

        let newly_needed_transitive = std::mem::take(&mut self.transitive_captures_needed);

        // Restore parent state.
        self.builder = saved_builder;
        self.binding_locals = saved_binding_locals;
        self.catch_rethrow_locals = saved_catch_rethrow_locals;
        self.exit_block = saved_exit_block;
        self.loop_context = saved_loop_context;
        self.current_scope = saved_current_scope;
        self.current_metadata_scope = saved_metadata_scope;
        self.capture_indices = saved_capture_indices;
        self.pending_lambdas = saved_pending_lambdas;
        self.transitive_captures_needed = saved_transitive_captures;
        self.tagged_body_param_bindings = saved_tagged_body_params;

        let mut extended_hir_captures = hir_captures;
        for binding_id in newly_needed_transitive {
            if !extended_hir_captures
                .iter()
                .any(|(_, existing)| *existing == binding_id)
            {
                extended_hir_captures.push((Name::new("_capture"), binding_id));
            }
        }

        let mut capture_operands: Vec<Operand> = Vec::with_capacity(extended_hir_captures.len());
        for (_, binding_id) in &extended_hir_captures {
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

        let lambda_pending_idx = self.pending_lambdas.len();
        self.pending_lambdas.push(lambda_mir);

        let type_arg_templates = self
            .enclosing_runtime_type_arg_templates()
            .iter()
            .map(|t| self.intern_template(t))
            .collect();

        let closure_local = self.checked_temp(closure_ty);
        self.builder.assign(
            Place::local(closure_local),
            Rvalue::MakeClosure {
                lambda_idx: lambda_pending_idx,
                captures: capture_operands,
                type_arg_templates,
            },
        );
        Ok(Operand::Copy(Place::Local(closure_local)))
    }
}

// ─── 3.2: Core lower_expr dispatch ───────────────────────────────────────────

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

        // BEP-042 Stage 2: a defer must also run when an exception propagates
        // out of a *call* inside the block. Each defer makes the rest of the
        // block unwind to a landing pad that replays that defer, then
        // cascades to the next-outer pad / enclosing handler; a throw thus
        // runs exactly the defers armed before it. The non-throwing exits —
        // fall-through, return, break/continue — run the defers inline via
        // `replay_defers_to_depth`, each unwinding to the handler in force
        // where it was armed, so those copies never reach their own pad.
        // (landing-pad block, the defer)
        let mut defer_pads: Vec<(BlockId, ArmedDefer)> = Vec::new();
        let mut shared_error: Option<Local> = None;
        // BEP-042 cause chain: a throw inside a defer pad — a sibling defer that
        // throws while the scope is already unwinding — is "during handling of"
        // the in-flight error. All pads in this block share one baml.errors.Context
        // slot; the throw funnel materializes the in-flight error into it when
        // an error reaches a pad, and the next sibling defer's throw chains onto
        // it. Lazily declared alongside `shared_error`.
        let mut shared_ctx: Option<Local> = None;

        for &stmt_id in stmts {
            let defer_body = match &self.body.stmts[stmt_id] {
                AstStmt::Defer { body } => Some(*body),
                _ => None,
            };
            match defer_body {
                Some(body) => {
                    // The error local stays `unknown`: it receives whatever
                    // reaches the pad, and the checker records no throws
                    // type for the region a defer protects. Only `rethrow`
                    // reads it, which the verifier's rule for compiler
                    // temporaries declared `unknown` allows.
                    let error_local = *shared_error
                        .get_or_insert_with(|| self.declare_local(None, RuntimeTy::Unknown, None));
                    let context_ty = self.error_context_ty();
                    let ctx_local = *shared_ctx
                        .get_or_insert_with(|| self.declare_local(None, context_ty, None));
                    // The pad unwinds to the handler in force here — the
                    // previous pad or the enclosing catch — never to itself.
                    // `ctx_local` receives the in-flight error's
                    // baml.errors.Context so a sibling defer that throws while
                    // unwinding chains onto it (BEP-042 cause chain).
                    let pad = self.builder.create_handler_block(Landing {
                        error_local,
                        context_local: ctx_local,
                    });
                    let armed = ArmedDefer {
                        body,
                        unwind: self.builder.unwind(),
                    };
                    // Only the code AFTER this defer unwinds to its pad: a
                    // throw before it must not run it.
                    self.builder.transition_unwind(Some(pad));
                    // Registered for inline replay on the non-throwing exits.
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

        // Tail expr is still inside the innermost defer region, so a throw here
        // runs the block's defers via the pad path.
        let mut defers_replayed = false;
        if !self.builder.is_current_terminated() {
            match tail_expr {
                Some(tail) => self.lower_expr(tail, dest)?,
                // A block the checker typed `never` (it ends in a loop that
                // does not exit) has no value to fall through with.
                // One of its defers may be why: a defer that always throws
                // makes the block `never`, and it runs when the block's
                // statements end, so the defers come first.
                None if matches!(self.expr_ty(expr_id)?, RuntimeTy::Never) => {
                    self.replay_defers_to_depth(defer_depth)?;
                    if !self.builder.is_current_terminated() {
                        self.builder.unreachable();
                    }
                    let dead = self.builder.create_block();
                    self.builder.set_current_block(dead);
                    defers_replayed = true;
                }
                None => self.assign_constant(dest, Constant::Null),
            }
        }

        // Normal (non-throwing) fall-through: replay defers inline.
        if !defers_replayed && !self.builder.is_current_terminated() {
            self.replay_defers_to_depth(defer_depth)?;
        }

        // What follows the block unwinds past its defers again.
        self.builder.transition_unwind(incoming_unwind);

        // Emit the landing pads out of line (reached via the exception table).
        // Reverse order so the innermost (last-armed) pad is laid out first.
        for &(pad, armed) in defer_pads.iter().rev() {
            // The pad body unwinds to the handler in force where its defer
            // was armed (see `replay_defers_to_depth`) and is its own handler
            // body: a throw inside it is "during handling of" the in-flight
            // error.
            let out_of_line = self.builder.begin_out_of_line(pad, armed.unwind, Some(pad));
            self.lower_shielded_defer_body(armed.body)?;
            // A body that completes normally re-raises the in-flight error.
            // This block unwinds to the handler in force where the defer was
            // armed — an enclosing pad or `catch` in this function, or the
            // caller — and landing there fills that handler's error AND
            // context slots, as any throw does. Jumping to an enclosing
            // handler directly would have to write both by hand; leaving the
            // context unwritten made a same-function `catch (e, ctx)` read an
            // uninitialized `ctx`, and an enclosing pad lose the error's cause
            // chain. A rethrow, not a fresh throw, so the cause pre-walk does
            // not chain the error onto its own context (a self-link).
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

    /// Lower `expr_id` into `dest`. The value moves into `dest` at the
    /// expression's own type: when `dest` is declared another (wider) type,
    /// the expression is lowered into a temporary of its own type, which is
    /// then moved into `dest` ([`Self::assign_value`]). A literal, and a
    /// value of a literal type (or an enum variant's) going where its
    /// primitive (or enum) is declared, is written straight into `dest`:
    /// what writes it (a constant, an operator, a read) states its type.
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
        let from = to.as_ref().and_then(|_| {
            self.tir_expr_type(expr_id)
                .map(|ty| self.convert_tir_ty_for_runtime(ty))
        });
        if let (Some(to), Some(from)) = (to, from) {
            let same_kind = contract::operand_kind(&from)
                .is_some_and(|kind| contract::operand_kind(&to) == Some(kind))
                || contract::enum_of(&from)
                    .is_some_and(|name| contract::enum_of(&to) == Some(name));
            if !matches!(from, RuntimeTy::Never)
                && !same_kind
                && !contract::same_type(self.db, &from, &to)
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

    /// The move of `operand`, a value of type `from`, into a place declared
    /// `to` ([`contract::type_change`]), with the bounds of the type
    /// parameters in scope here.
    fn retype(&self, operand: Operand, from: &RuntimeTy, to: &RuntimeTy) -> Rvalue {
        contract::type_change(self.interner, &self.hir_facts(), operand, from, to)
    }

    /// `dest = operand`, where `operand` is a value of type `from` (for a
    /// constant, the constant's own): [`Self::retype`] into `dest`'s declared
    /// type. A constant of `dest`'s own operand kind, and any value into a
    /// destination whose type MIR does not state, moves as it is.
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

    /// `dest = constant`: as it is into a destination of the constant's own
    /// type ([`contract::constant_fits`]) or one whose type MIR does not
    /// state, else a `widen`.
    fn assign_constant(&mut self, dest: Place, constant: Constant) {
        let operand = Operand::Constant(constant);
        let value = match crate::dispatch::place_ty(self.interner, self.builder.declared(), &dest) {
            Some(to) => self.retype(operand, &RuntimeTy::Unknown, &to),
            None => Rvalue::Use(operand),
        };
        self.builder.assign(dest, value);
    }

    /// The value at `source` at type `ty`: `source` itself when it is
    /// declared `ty` (or MIR states no type for it), else a new local of
    /// `ty` the value moves into ([`Self::retype`]; a narrowing, when a
    /// test or the checker's flow typing has shown the value is of `ty`). A
    /// local in is a local out. Every construct that tests a value and
    /// carries on with it at the tested type goes through here: a `match`
    /// arm's binding, an `is` test, a catch arm, `?.`, `??`, a call on a
    /// union member, and a read of a binding the checker narrowed. When
    /// neither type is the other's subtype, the value goes through
    /// [`contract::meet`] of the two first.
    fn value_at(&mut self, source: Place, ty: RuntimeTy) -> Place {
        // A value the checker typed `never` does not exist: control cannot
        // be here (a catch arm no error reaches, a match arm no value
        // takes). The code that follows is lowered into a block nothing
        // enters, reading the value at the type it is declared.
        if matches!(ty, RuntimeTy::Never)
            && crate::dispatch::place_ty(self.interner, self.builder.declared(), &source)
                .is_some_and(|declared| !matches!(declared, RuntimeTy::Never))
        {
            self.builder.unreachable();
            let dead = self.builder.create_block();
            self.builder.set_current_block(dead);
            return source;
        }
        match crate::dispatch::place_ty(self.interner, self.builder.declared(), &source) {
            Some(declared) if !contract::same_type(self.db, &declared, &ty) => {
                // Neither type the other's subtype: through the members of
                // `declared` that are values of `ty`.
                if let Some(meet) = contract::meet(self.db, &self.hir_facts(), &declared, &ty) {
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

    /// `dest = ` the value at `source`: [`Self::value_at`] into a given
    /// local, such as a pattern's binding.
    fn assign_place(&mut self, dest: Place, source: Place) {
        let value = match (
            crate::dispatch::place_ty(self.interner, self.builder.declared(), &dest),
            crate::dispatch::place_ty(self.interner, self.builder.declared(), &source),
        ) {
            (Some(to), Some(from)) => {
                if let Some(meet) = contract::meet(self.db, &self.hir_facts(), &from, &to) {
                    let narrowed = self.value_at(source, meet);
                    return self.assign_place(dest, narrowed);
                }
                self.retype(Operand::Copy(source), &from, &to)
            }
            _ => Rvalue::Use(Operand::Copy(source)),
        };
        self.builder.assign(dest, value);
    }

    /// `dest = operand`, at the operand's declared type: a constant through
    /// [`Self::assign_constant`], a place through [`Self::assign_place`]
    /// (lowering reads places by copy).
    fn assign_operand(&mut self, dest: Place, operand: Operand) {
        match operand {
            Operand::Constant(constant) => self.assign_constant(dest, constant),
            Operand::Copy(source) | Operand::Move(source) => self.assign_place(dest, source),
        }
    }

    /// `dest = ` the value at `place`, as the expression `expr_id` reads it:
    /// at the checker's type for this read when `place` is declared another
    /// (a binding after `is`, in a catch arm, a field the path tested), then
    /// moved into `dest` ([`Self::assign_value`]).
    fn read_into(&mut self, expr_id: AstExprId, place: Place, dest: Place) -> Lowered<()> {
        let read_ty = self.expr_ty(expr_id)?;
        self.read_at(place, &read_ty, dest);
        Ok(())
    }

    /// [`Self::read_into`] at the read type `read_ty`.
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
            // A `catch_all` binding over a non-throwing body is typed `never`
            // by TIR while its MIR landing local holds `baml.panics.Panic`.
            // Copy at `declared` only when `dest` is compatible (equal,
            // supertype, or subtype) so `contract::type_change` never emits an
            // illegal `Narrow` between unrelated types in an unreachable
            // `never`-typed branch.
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
                        contract::same_type(self.db, &declared, &to)
                            || facts.is_subtype(&from_ty, &to_ty)
                            || facts.is_subtype(&to_ty, &from_ty)
                    }
                };
                if compatible {
                    self.assign_value(dest, Operand::Copy(place), &declared);
                    return;
                }
            }
            self.builder.unreachable();
            let dead = self.builder.create_block();
            self.builder.set_current_block(dead);
            return;
        }
        let value = self.value_at(place, read_ty.clone());
        self.assign_value(dest, Operand::Copy(value), read_ty);
    }

    /// Branch to `on_null` when `local` holds `null`, else to `on_present`:
    /// the test a `match` arm `null` makes, and the one `?.` and `??` make.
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

    /// The type the checker recorded for the value a null test at `expr_id`
    /// (an optional link or `??`) leaves.
    fn present_ty(&self, expr_id: AstExprId) -> Lowered<RuntimeTy> {
        self.tir_tables()
            .and_then(|tables| tables.present_types.get(&expr_id))
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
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

        // Clone expr to avoid borrow issues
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
                if self.tir_expr_type(expr_id).is_some_and(|ty| {
                    matches!(self.convert_tir_ty_for_runtime(ty), RuntimeTy::Never)
                }) {
                    // A call that cannot return writes a temporary of its own
                    // type, which nothing reads, and control stops after it.
                    // What follows in the source lands in a dead block.
                    let result = self.temp(RuntimeTy::Never);
                    self.lower_call(expr_id, callee, &arg_exprs, Place::local(result))?;
                    self.builder.unreachable();
                    let dead = self.builder.create_block();
                    self.builder.set_current_block(dead);
                } else {
                    self.lower_call(expr_id, callee, &arg_exprs, dest)?;
                }
            }

            AstExpr::Array { elements } => {
                // The elements before the first spread initialize the list.
                // With no spread that is every element, and the literal is
                // the one `Rvalue::Array` it has always been.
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
                // Members run strictly in source order, each one landing in
                // the map before the next is evaluated: an entry is one
                // `set`, a spread one `set` per entry of its operand. A
                // later member therefore overrides an earlier one with an
                // equal key, and `set` keeps that key's first position.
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
                self.lower_member_access(expr_id, base, &member, dest)?;
            }

            AstExpr::Upcast { base, .. } => {
                // `.upcast<I>()` is a static type projection. Runtime representation
                // is the original value.
                self.lower_expr(base, dest)?;
            }

            AstExpr::QualifiedPath { .. } => {
                use crate::inference_provider::MemberResolution;

                // `(Base as I).m` as a VALUE: an unbound callable resolved
                // from the recorded frame — the same type-keyed road every
                // other spelling takes (the frame realizes associated types
                // the written qualifier omits). `self`, if the method takes
                // one, stays an ordinary first parameter.
                if let Some(MemberResolution::Method {
                    callee: callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                    ..
                }) = self.tir_resolution(expr_id).cloned()
                {
                    self.lower_type_keyed_item_reference(expr_id, &callee, dest)?;
                } else {
                    // TIR admitted this reference, so a frame that fails to
                    // resolve here is an internal inconsistency, not a user
                    // error — surface it at the origin rather than as a
                    // `null` callable that fails somewhere downstream.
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
                // `<scrutinee> is <pattern>` — runtime pattern test that
                // yields `true` if the pattern matches, `false` otherwise.
                // We reuse `lower_pattern_test`, the same engine match-arm
                // dispatch uses, with two terminal blocks that write the
                // boolean constant into `dest` and jump to a join.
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
                // Route every throw through the exception funnel (like
                // `AstStmt::Throw`) rather than a static jump to the block's
                // handler. The funnel computes the BEP-042 cause chain
                // (`find_cause_context`) and materializes the destination
                // handler's `baml.errors.Context`; a static goto bypasses
                // both, so a `throw` in expression position under a `defer`
                // (or in a `catch` arm/base) would drop its cause and leave a
                // bound `ctx` unmaterialized (B-611). The exception table
                // routes the throw to the same handler the static jump would
                // target — the block's `unwind` — so control flow is unchanged.
                self.emit_throw(val_op);
                // Start a dead block for any code after this (unreachable)
                let dead = self.builder.create_block();
                self.builder.set_current_block(dead);
            }

            AstExpr::Return { value } => {
                // A `return` expression (e.g. a braceless `catch`/`match` arm
                // value, `_ => return 0`) transfers control to the enclosing
                // function's exit. Unlike `throw`, it does NOT unwind to the
                // block's handler — it returns from the function rather than
                // being handled by the surrounding `catch`. This mirrors
                // `AstStmt::Return`); `dest` is never written because we diverge.
                let ret = Local(0); // _0 is always the return place
                match value {
                    Some(e) => self.lower_expr(e, Place::local(ret))?,
                    // A bare `return` in a void function returns null. Write
                    // it: the return place is defined by the IR, never by the
                    // frame's zeroed slots.
                    None => self.assign_constant(Place::local(ret), Constant::Null),
                }
                // Run pending defers (LIFO) before jumping to the exit.
                self.replay_defers_to_depth(0)?;
                self.builder.goto(self.exit_block);
                // Subsequent code is unreachable; lower it into a dead block.
                let dead = self.builder.create_block();
                self.builder.set_current_block(dead);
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
                // Untagged (BEP §11): the value is the desugared `elaborated`
                // concat (built at AST lowering and type-checked by TIR). Lower
                // it directly — the structured `segments` were diagnostics-only.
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

    /// Throw `value`: a rethrow carrying its landing's context when it reads
    /// a caught error's local (see `catch_rethrow_locals`), a new throw
    /// otherwise.
    fn emit_throw(&mut self, value: Operand) {
        match self.caught_error_context(&value) {
            Some(context) => self.builder.rethrow(value, context),
            None => self.builder.throw(value),
        }
    }

    /// The landing context local of the caught error `operand` reads, if it
    /// reads one.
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

    /// Lower `await expr` into a `Terminator::Await` whose destination is
    /// the awaited value.
    fn lower_await(&mut self, expr_id: AstExprId, future: AstExprId, dest: Place) -> Lowered<()> {
        let future_ty = self.expr_ty(future)?;
        let future_local = self.checked_temp(future_ty);
        let future_place = Place::Local(future_local);
        self.lower_expr(future, future_place.clone())?;

        // `Terminator::Await` requires its destination to be `Place::Local`.
        // If the caller handed us a projection (field/index), await into a
        // temp local and then assign through to the projection — mirrors
        // how `lower_call` normalizes its destination.
        let (await_dest, projection_dest) = match dest {
            Place::Local(_) => (dest, None),
            projection => {
                let awaited_ty = self.expr_ty(expr_id)?;
                let tmp = self.checked_temp(awaited_ty);
                (Place::Local(tmp), Some(projection))
            }
        };

        let resume = self.builder.create_block();
        self.builder
            .await_(future_place, await_dest.clone(), resume);
        self.builder.set_current_block(resume);

        if let Some(projection) = projection_dest {
            self.assign_operand(projection, Operand::Copy(await_dest));
        }
        Ok(())
    }
}

// ─── Literal helper ───────────────────────────────────────────────────────────

impl<'db> LoweringContext<'_, 'db> {
    /// The delegation target of `default.<member>` at `expr_id` inside an
    /// `implements I { .. }` block: `I`'s default body named `member`, with
    /// the frame it runs in - `[Self ++ interface generics]`, exactly as the
    /// runtime seeds an adopted default (the frame law on `MethodImpl` in
    /// `bex_vm_types`; also `enclosing_generic_params`), expressed over the
    /// enclosing impl's generic params. `Self` is the enclosing
    /// implements-block's subject, statically known here. Associated types
    /// are not frame slots: the default body's `Self.X` projection templates
    /// reduce through the impl's rule bindings at realization, so a short or
    /// shifted frame would only misresolve `Self` and the interface params.
    ///
    /// `None` when `member` names no DEFAULT-BODIED method of a source
    /// interface target, mirroring TIR's `default_member`: a declared FIELD
    /// (possibly function-typed) and a bodyless required method have no
    /// default body to reference, so the caller falls through to the view
    /// road, which reads `default.<member>` as `self` viewed at the declaring
    /// interface, instead of dropping the expression with its destination
    /// unassigned.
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
        // `implements_block_iface_target` gated entry, and a recorded target
        // pairs with a Class / Impl owner by construction (both are written
        // by the same HIR builder call).
        let self_subject = self.implements_subject_tir_ty().ok_or_else(|| {
            self.internal_error(
                "`default.<member>` outside an implements-block method",
                expr_id,
            )
        })?;
        // The target lowered whole (as the constraint head it is - written
        // pins only): its generic args.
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
            // A target that names no interface is refused by the check, so a
            // checked world never lowers one.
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

    /// Whether `segments` is rooted at the BEP-044 `default` receiver keyword
    /// and that keyword is not shadowed by a local of the same name. See
    /// [`baml_compiler2_ast::DEFAULT_RECEIVER_KEYWORD`].
    fn is_default_receiver_root(&self, expr_id: AstExprId, segments: &[Name]) -> bool {
        segments
            .first()
            .is_some_and(|s| s.as_str() == baml_compiler2_ast::DEFAULT_RECEIVER_KEYWORD)
            && self.binding_id_for_path(expr_id, &segments[0]).is_none()
    }
}

// ─── 3.3: Path expression lowering ───────────────────────────────────────────

#[allow(clippy::elidable_lifetime_names)]
impl<'a, 'db> LoweringContext<'a, 'db> {
    fn lower_path_expr(
        &mut self,
        expr_id: AstExprId,
        segments: &[Name],
        dest: Place,
    ) -> Lowered<()> {
        use crate::inference_provider::MemberResolution;
        // Multi-segment paths (e.g. baml.http.fetch, self.field, obj.method) — check TIR resolution first
        if segments.len() > 1 {
            // A value-rooted ladder takes priority over the flat resolution
            // map: the checker records a local-rooted path's members in the
            // ladder and only package-rooted paths in the flat map.
            {
                // The final member's resolution decides the shape: a method or
                // free item makes the path a callee reference (a function
                // constant; `lower_call` prepends the receiver), a field a pure
                // field chain. For `user.profile.items.slice` the ladder is
                // [Field{profile}, Field{items}, Method{slice}].
                match self.tir_path_final_resolution(expr_id) {
                    Some(
                        resolution @ MemberResolution::Method {
                            callee:
                                callee @ (MethodCallee::Inherent(func_loc)
                                | MethodCallee::Concrete { func: func_loc, .. }),
                            receiver: Receiver::Bound,
                        },
                    ) => {
                        // A `self`-less method referenced through a receiver
                        // (`let m = f.make`): nothing to bind — currying the
                        // receiver would smuggle it into the first REAL
                        // parameter. The receiver contributes only its STATIC
                        // type, whose class arguments fill the callee frame
                        // (a bare constant runs a generic class's method with
                        // an empty frame).
                        let takes_self = callable_takes_self(self.db, *func_loc);
                        // Bound method reference: lower receiver and emit MakeBoundMethod.
                        if resolution.callable(self.db).is_some() {
                            if !takes_self {
                                // TIR admitted the reference, so a missing
                                // prefix type or dispatch view is an internal
                                // inconsistency — a bare function constant
                                // here would run a generic class's method
                                // with an EMPTY frame. Same handling as the
                                // sibling `self`-less sites.
                                // TIR rejects a `self`-less method reached through a value,
                                // so this is unreachable in a compiling program.
                                return Err(self.internal_error(
                                    "static method reached through a value receiver",
                                    expr_id,
                                ));
                            }
                            let receiver_segments = &segments[..segments.len() - 1];
                            let receiver_op = if receiver_segments.len() == 1 {
                                self.path_receiver_root(expr_id, &segments[0])?.map_or_else(
                                    || Operand::Constant(Constant::Null),
                                    Operand::Copy,
                                )
                            } else {
                                // Multi-segment receiver (e.g. `cfg.encoder`): lower as field chain.
                                let recv_ty = self.path_receiver_ty(expr_id, receiver_segments)?;
                                let recv_local = self.checked_temp(recv_ty);
                                self.lower_multi_segment_path_as_field_chain(
                                    expr_id,
                                    receiver_segments,
                                    Place::local(recv_local),
                                )?;
                                Operand::Copy(Place::local(recv_local))
                            };
                            self.assign_bound_method_value(expr_id, dest, callee, receiver_op)?;
                            return Ok(());
                        }
                    }
                    // A *value-rooted* interface-method reference (`let f = x.eq`)
                    // captures the receiver and binds its impl at runtime — the
                    // virtual-bound path below, keyed on the RECORDED receiver
                    // (a local, a capture, or a top-level `let` root alike); a
                    // bare function constant would name an interface-keyed
                    // global that (for a required method) does not exist. A
                    // `self`-LESS member has no receiver to bind: it resolves
                    // type-keyed on the receiver's static type instead.
                    Some(MemberResolution::Method {
                        callee: callee @ MethodCallee::Virtual { .. },
                        receiver: Receiver::Bound,
                    }) => {
                        if !self.callee_takes_self(callee)? {
                            // TIR rejects a `self`-less method reached through a value,
                            // so this is unreachable in a compiling program.
                            return Err(self.internal_error(
                                "static method reached through a value receiver",
                                expr_id,
                            ));
                        }
                    }
                    // A TYPE-rooted interface-item reference (`let f = Widget.make`,
                    // `sort_by(Comparable.compare)`, a served package's
                    // `app.Widget.describe`): the type-keyed resolution of the
                    // `(Self, interface, item)` triple as a value — the same road
                    // the qualified spelling and the call form take. An interface
                    // item has no global function symbol, so the bare-constant
                    // road below can never serve it.
                    Some(MemberResolution::Method {
                        callee:
                            callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                        receiver: Receiver::Unbound,
                    }) => {
                        self.lower_type_keyed_item_reference(expr_id, callee, dest)?;
                        return Ok(());
                    }
                    Some(
                        resolution @ (MemberResolution::Method {
                            callee: MethodCallee::Inherent(_),
                            receiver: Receiver::Unbound,
                        }
                        | MemberResolution::Free { .. }),
                    ) => {
                        // Unbound inherent method or free function reference —
                        // the function value, carrying the instantiation the
                        // reference infers.
                        if let Some(item) = resolution.callable(self.db) {
                            let value = self.function_item_value(expr_id, item)?;
                            self.builder.assign(dest, value);
                            return Ok(());
                        }
                    }
                    Some(MemberResolution::Field { .. }) => {
                        // Local-rooted field access — chain field projections.
                        self.lower_multi_segment_path_as_field_chain(expr_id, segments, dest)?;
                        return Ok(());
                    }
                    Some(
                        MemberResolution::Variant { .. }
                        | MemberResolution::InterfaceVirtualField { .. },
                    ) => {
                        // Handled by expr_types check below (a virtual field read on an
                        // existential falls through to the general member-access lowering).
                    }
                    None => {}
                }
            }

            // Check flat resolutions (set by infer_multi_segment_path for package-rooted paths
            // like baml.fs.open, baml.env.get, etc.).
            if let Some(resolution) = self.tir_resolution(expr_id).cloned() {
                match &resolution {
                    MemberResolution::Method {
                        callee: callee @ (MethodCallee::Inherent(_) | MethodCallee::Concrete { .. }),
                        receiver: Receiver::Bound,
                    } => {
                        // Bound method reference via flat resolutions: emit MakeBoundMethod.
                        if resolution.callable(self.db).is_some() {
                            let receiver_segments = &segments[..segments.len() - 1];
                            let receiver_op = if receiver_segments.len() == 1 {
                                self.path_receiver_root(expr_id, &segments[0])?.map_or_else(
                                    || Operand::Constant(Constant::Null),
                                    Operand::Copy,
                                )
                            } else {
                                let recv_ty = self.path_receiver_ty(expr_id, receiver_segments)?;
                                let recv_local = self.checked_temp(recv_ty);
                                self.lower_multi_segment_path_as_field_chain(
                                    expr_id,
                                    receiver_segments,
                                    Place::local(recv_local),
                                )?;
                                Operand::Copy(Place::local(recv_local))
                            };
                            self.assign_bound_method_value(expr_id, dest, callee, receiver_op)?;
                            return Ok(());
                        }
                    }
                    // Value-rooted interface-method reference: see the ladder
                    // match above — the virtual-bound path below captures the
                    // receiver and binds its impl at runtime.
                    MemberResolution::Method {
                        callee: MethodCallee::Virtual { .. },
                        receiver: Receiver::Bound,
                    } => {}
                    // TYPE-rooted interface-item VALUE reference: see the ladder
                    // match above.
                    MemberResolution::Method {
                        callee:
                            callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                        receiver: Receiver::Unbound,
                    } => {
                        self.lower_type_keyed_item_reference(expr_id, callee, dest)?;
                        return Ok(());
                    }
                    MemberResolution::Method {
                        callee: MethodCallee::Inherent(_),
                        receiver: Receiver::Unbound,
                    }
                    | MemberResolution::Free { .. } => {
                        // Unbound inherent method or free function reference —
                        // the function value, carrying the instantiation the
                        // reference infers.
                        if let Some(item) = resolution.callable(self.db) {
                            let value = self.function_item_value(expr_id, item)?;
                            self.builder.assign(dest, value);
                            return Ok(());
                        }
                    }
                    MemberResolution::Variant { .. }
                    | MemberResolution::InterfaceVirtualField { .. } => {
                        // Handled by expr_types check below (a virtual field read on an
                        // existential falls through to the general lowering).
                    }
                    MemberResolution::Field { .. } => {
                        // Local-rooted field access — chain field projections.
                        // The root segment is a local; chain through class fields.
                        self.lower_multi_segment_path_as_field_chain(expr_id, segments, dest)?;
                        return Ok(());
                    }
                }
            }
            // An interface method referenced as a *value* on a generic- or
            // interface-typed receiver (`let f = x.eq`): no single concrete method
            // exists statically, so bind the receiver's impl method by its runtime
            // type at bind time — the value analogue of `lower_call`'s virtual
            // dispatch. The declaring interface is resolved *before* lowering the
            // receiver so a field access (no such method) falls through without
            // lowering the prefix twice.
            //
            // Unlike the direct-call path this does not strip a trailing
            // type-qualifier segment (`x.Iface.method`): a qualified method
            // *reference* resolves through TIR's `member_resolutions` / flat
            // `resolutions` above and returns before reaching here, so the
            // receiver is always `segments[..len-1]`.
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
            // BEP-044: `default.<method>` as a value - the interface's default
            // body bound to `self`, over the frame an adopted default runs in
            // (what `default.<method>(..)` calls with), never the override.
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
                // A generic default method's own arguments follow the frame,
                // as a bound inherent method's follow the receiver's.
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
                // BEP-044 wf3 #4: `default.<field>` as a value — the field-chain
                // lowerer maps the `default` root to `self`-viewed-as-interface.
                // (The `default.method(...)` call form is intercepted earlier in
                // `lower_call`, and the method VALUE form just above, so this
                // only catches the field form.)
                || self.is_default_receiver_root(expr_id, segments)
            {
                self.lower_multi_segment_path_as_field_chain(expr_id, segments, dest)?;
                return Ok(());
            }
            // Check for enum variant (e.g. Status.Active lowered to Path(["Status","Active"]))
            if let Some(Tir2Ty::EnumVariant(qtn, variant)) =
                self.tir_expr_type(expr_id).cloned().as_ref()
            {
                let enum_ref = self.enum_ref_of(qtn)?;
                let index = self.enum_variant_index(enum_ref, variant)?;
                let enum_id = self.interner.intern_enum(enum_ref);
                self.assign_constant(
                    dest,
                    Constant::EnumVariant {
                        enum_ref: enum_id,
                        index,
                    },
                );
                return Ok(());
            }
            // Namespace intermediate or unresolved — emit null placeholder.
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
        // A global the checker resolved — bare, or qualified and rewritten
        // to its bare name, in this package or a served one — reads its slot.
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
                if self.tir_expr_type(expr_id).is_some() {
                    // If TIR recorded a type for this expr, it was handled as a
                    // package path intermediate (e.g. `baml` in
                    // `baml.HttpMethod.Get`). Emit a null placeholder — the outer
                    // FieldAccess will produce the real value.
                    self.assign_constant(dest, Constant::Null);
                } else {
                    let msg = format!("unresolved name: {name}");
                    return Err(self.internal_error(&msg, expr_id));
                }
            }
        }
        Ok(())
    }

    /// The type of the receiver `receiver_segments` names, the leading
    /// segments of the path `path` whose last segment is a method: the
    /// checker records one type per path segment.
    fn path_receiver_ty(&self, path: AstExprId, receiver_segments: &[Name]) -> Lowered<RuntimeTy> {
        debug_assert!(receiver_segments.len() > 1);
        self.tir_path_segment_type(path, receiver_segments.len() - 1)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
            .ok_or_else(|| {
                self.internal_error("no type recorded for the receiver of a method", path)
            })
    }

    /// Lower a multi-segment `Path` expression (`a.b.c`) as chained field projections.
    ///
    /// The first segment is resolved as a local variable; subsequent segments are
    /// projected as class slots (the declaration's layout, by identity) or map
    /// keys (fallback).
    fn lower_multi_segment_path_as_field_chain(
        &mut self,
        expr_id: AstExprId,
        segments: &[Name],
        dest: Place,
    ) -> Lowered<()> {
        let root_place = self
            .place_for_path(expr_id, &segments[0])
            .map(|root| self.root_at_read_type(expr_id, root));
        let (mut current_place, mut current_ty) = if let Some(place) = root_place {
            let ty = match place {
                // The local itself, or the value in its cell, at the type of
                // this read.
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
            (place, ty)
        } else if let Some(root_local) = self.load_top_level_let_root(expr_id)? {
            let ty = self.local_decl_ty(root_local);
            (Place::Local(root_local), ty)
        } else if self.is_default_receiver_root(expr_id, segments)
            && let Some(self_local) = self.self_local()
        {
            // BEP-044 wf3 #4: `default.<field>` denotes the enclosing `self`
            // viewed at the declaring interface. TIR typed the root as
            // `RuntimeTy::Interface`, so reuse that and let the interface-prefix
            // routing below resolve the field view (same path as
            // `self.upcast<I>().field`). Without this the `default` root is not a
            // local -> null -> `string + null` VM crash.
            let place = self.value_place(self_local);
            let ty = self
                .path_root_ty(expr_id)
                .unwrap_or_else(|| self.local_decl_ty(self_local));
            (place, ty)
        } else {
            // Root not found as a local or capture; emit null.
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
                // The slot carries the receiver's class type-args substituted
                // into the declared field type, so chained access through
                // generic positions (`b.value.name` where `b: Box<User>`)
                // produces `RuntimeTy::Class(User, ...)` rather than the erased
                // runtime metadata. Without this, the next iteration falls
                // through to the dynamic map-key path below and the VM hits
                // `expected Map, got Instance`.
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
            let base_local = match current_place.clone() {
                Place::Local(local) => local,
                place => {
                    let local = self.checked_temp(current_ty.clone());
                    self.assign_operand(Place::local(local), Operand::Copy(place));
                    local
                }
            };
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
                // An interface-typed prefix with no recorded or derived view:
                // an access TIR rejected. Loud, like the expression road.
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
            // Dynamic map key fallback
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

        // The chain's last segment read at the checker's type for it (the
        // segments may be a method call's receiver, a prefix of the path).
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

    fn lower_item_ref(
        &mut self,
        expr_id: AstExprId,
        def: Definition<'db>,
        dest: Place,
    ) -> Lowered<()> {
        // An item TIR typed as an enum variant is that variant's value.
        if let Some(Tir2Ty::EnumVariant(qtn, variant)) =
            self.tir_expr_type(expr_id).cloned().as_ref()
        {
            let enum_ref = self.enum_ref_of(qtn)?;
            let index = self.enum_variant_index(enum_ref, variant)?;
            let enum_id = self.interner.intern_enum(enum_ref);
            self.assign_constant(
                dest,
                Constant::EnumVariant {
                    enum_ref: enum_id,
                    index,
                },
            );
            return Ok(());
        }
        // A function reference becomes a pooled function-value wrapper at
        // emit; a global is a plain read of the
        // global slot `$init` filled.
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
                // A type declaration is not a value; the checker rejects the
                // reference, so a compiling program never reaches here.
                return Err(
                    self.internal_error("a type declaration referenced as a value", expr_id)
                );
            }
        };
        self.assign_constant(dest, constant);
        Ok(())
    }
}

// ─── 3.4: Operator mapping and binary/unary lowering ─────────────────────────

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
            // Short-circuit operators handled separately
            AstBinaryOp::And | AstBinaryOp::Or => None,
            // Null coalescing desugars to control flow, not a binary op
            AstBinaryOp::NullCoalesce => None,
        }
    }

    /// An operator's operands are evaluated and it is applied to them. Where
    /// the checker computed the result (`1 + 2`, of type `3`), the value is
    /// that one, whatever MIR could show of what was applied.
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

        // A chain of string `+` (`a + "/" + b`, and every template) joins its
        // parts in one step rather than one `+` at a time.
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

        // `x == null` is a type test of `x`: `null` is the one value of its
        // type and equals itself alone, never running a custom `Equals`.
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

        // Every other operator is a call. `==`/`!=` go through the
        // `baml.ops.equals_equals` driver, which compares the operands'
        // concrete runtime types and dispatches a custom `Equals`.
        if matches!(mir_op, BinOp::Eq | BinOp::Ne) {
            return self.lower_equality_via_driver(op, lhs, rhs, dest);
        }
        // Ordering dispatches `baml.ops.Compare` on the receiver (`bool`, an
        // enum or class implementing `Compare`, or a type variable / `Self` /
        // projection that realizes to one): `Compare` is *single* dispatch
        // (`other: Self`), so the receiver alone picks the impl.
        if let Some(method) = Self::ordering_method(op) {
            return self.lower_ordering_via_virtual_call(method, lhs, rhs, dest);
        }
        // Arithmetic and bitwise operators on anything else (a user type, or
        // a union / interface-existential / type variable involving one)
        // dispatch through `baml.ops.<Iface><Rhs>` via `VirtualCall` (with
        // `IsType` dispatch for union `rhs`, and `baml.ops.__dispatch_binary`
        // only when `rhs` has an open member).
        let lhs_op = self.lower_to_operand(lhs)?;
        let rhs_op = self.lower_to_operand(rhs)?;
        let result_ty = self.expr_ty(expr_id)?;
        self.lower_binary_via_interface(
            expr_id, mir_op, lhs_op, rhs_op, rhs, &rhs_ty, &result_ty, dest,
        )
    }

    /// The kind of the typed instruction `left op right` is, from the
    /// checker's types of its operands: both are of a primitive kind
    /// ([`contract::operand_kind`]: a literal, or a union of one primitive's
    /// literals, counts as the primitive), and the table has the pair
    /// ([`BinOp::typed_name`]). A mixed `int`/`float` or `int`/`bigint`
    /// arithmetic or bitwise operator is the instruction of the wider kind,
    /// its `int` side converted first. `None` for any other operator: the
    /// checker resolved it to an implementation that is not one of the
    /// primitive ones, and it is a call.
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

    /// `dest = left op right` as the typed instruction of `kind`
    /// ([`Self::typed_operator`]), each operand given with the checker's
    /// type of it: an operand of another kind (an `int`) is converted to
    /// `kind` first.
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

    /// Whether a value of type `ty` is written into `dest` as it is: `dest`
    /// is declared `ty`, or MIR states no type for it. Otherwise the value
    /// goes into a temporary of `ty` that [`Self::assign_value`] moves into
    /// `dest`, which narrows or widens it to `dest`'s type.
    fn holds_as_is(&self, dest: &Place, ty: &RuntimeTy) -> bool {
        crate::dispatch::place_ty(self.interner, self.builder.declared(), dest)
            .is_none_or(|declared| contract::same_type(self.db, &declared, ty))
    }

    /// `dest = value`, where `value` is what an operator computes, a value of
    /// type `ty`, placed as [`Self::holds_as_is`] decides.
    fn assign_typed(&mut self, dest: Place, value: Rvalue, ty: &RuntimeTy) {
        if self.holds_as_is(&dest, ty) {
            self.builder.assign(dest, value);
        } else {
            let temp = self.temp(ty.clone());
            self.builder.assign(Place::local(temp), value);
            self.assign_value(dest, Operand::Copy(Place::local(temp)), ty);
        }
    }

    /// `dest = tested == null`, or `!=` when `negate`: the type test of
    /// `tested` against `null`, negated with `bool_not`.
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

    /// The `baml.ops` interface name, method name, and `__dispatch_binary`
    /// `op_tag` for an arithmetic or bitwise binary operator, or `None` for a
    /// comparison.
    ///
    /// The `op_tag` values (`0..=9`) must stay in sync with
    /// `baml.ops.__dispatch_binary` in `bex_vm/src/package_baml/ops.rs`.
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

    /// Whether a normalized (literal/variant/primitive-class widened) `rhs`
    /// member type can be named statically as the `Rhs` type argument of
    /// `baml.ops.<Iface><Rhs>` and tested with `IsType` when needed.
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

    /// Unfold aliases and unions on `rhs_expr`'s TIR type, returning
    /// `(dispatchable_members, has_open)`.
    fn collect_rhs_dispatch_members(
        &self,
        rhs_expr: AstExprId,
        generic_params: &[ParamTy],
    ) -> (Vec<Tir2Ty>, bool) {
        let Some(raw_ty) = self.tir_expr_type(rhs_expr) else {
            return (Vec::new(), true);
        };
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
        (members, has_open)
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

    /// Lower a binary arithmetic/bitwise operator (or compound assignment)
    /// through `Terminator::VirtualCall` on `baml.ops.<Iface><Rhs>`.
    ///
    /// - Single dispatchable `rhs` member (not open): emits `VirtualCall`
    ///   directly; `dispatch/rewrite.rs` devirtualizes concrete/union `lhs`
    ///   into direct calls automatically.
    /// - Closed union of dispatchable `rhs` members: emits `IsType` checks on
    ///   `rhs` with a `VirtualCall` per member.
    /// - Open `rhs` (or union containing an open member): emits `IsType`
    ///   fast-path arms for any concrete members, falling back to
    ///   `baml.ops.__dispatch_binary(op_tag, lhs, rhs)` in the `else` arm.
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
        let (members, has_open) = self.collect_rhs_dispatch_members(rhs_expr, &generic_params);

        // Case 1: single dispatchable `Rhs` member, closed.
        if !has_open && let [member] = members.as_slice() {
            let iface = tir2_interface_to_template(
                &self.baml_decl("ops", iface_name),
                std::slice::from_ref(member),
                &[],
                &self.runtime(),
                &generic_params,
            );
            let call_dest = self.call_destination(&dest, result_ty);
            self.emit_virtual_call_with_operands(
                iface,
                method_name,
                vec![lhs_op, rhs_op],
                /* ntypeargs */ 0,
                /* self_arg */ 0,
                /* argument_layout */ None,
                /* has_trace */ false,
                result_ty.clone(),
                call_dest.clone(),
            )?;
            if call_dest != dest && !self.builder.is_current_terminated() {
                self.assign_value(dest, Operand::Copy(call_dest), result_ty);
            }
            return Ok(());
        }

        // Case 3a: purely open `Rhs` (no concrete members to fast-path).
        if members.is_empty() {
            self.lower_via_ops_driver(
                "__dispatch_binary",
                vec![Operand::Constant(Constant::Int(op_tag)), lhs_op, rhs_op],
                result_ty,
                dest,
            );
            return Ok(());
        }

        // Case 2 (closed union `Rhs`) & Case 3b (mixed union `Rhs` with open fallback):
        // dispatch on `rhs`'s runtime type with `IsType` branches, emitting a
        // `VirtualCall` on `baml.ops.<Iface><member>` in each concrete arm and
        // falling back to `__dispatch_binary` when `has_open`.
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
            self.emit_virtual_call_with_operands(
                iface,
                method_name,
                vec![lhs_op.clone(), narrowed_rhs],
                /* ntypeargs */ 0,
                /* self_arg */ 0,
                /* argument_layout */ None,
                /* has_trace */ false,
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

    /// The enum both operands of `lhs == rhs` are values of, when that enum
    /// has no `Equals` of its own. Its structural `eq` is then the driver's
    /// answer for two of its variants, which compares their indices: every
    /// variant of one static enum is the object at its index, so the
    /// indices are equal exactly when the variants are.
    fn equality_of_one_enum(&self, lhs: AstExprId, rhs: AstExprId) -> Lowered<Option<DeclName>> {
        let lhs_ty = self.expr_ty(lhs)?;
        let rhs_ty = self.expr_ty(rhs)?;
        let (RuntimeTy::Enum(name) | RuntimeTy::EnumVariant(name, _)) = &lhs_ty else {
            return Ok(None);
        };
        if !runtime_ty_is_enum_only(&rhs_ty, name) {
            return Ok(None);
        }
        let structural = crate::dispatch::structural_default(
            self.db,
            &Tir2Ty::Enum(name.clone()),
            &self.baml_decl("ops", "Equals"),
            &Name::new("eq"),
        );
        Ok(structural.map(|_| name.clone()))
    }

    /// The index of the variant `operand`, a value of `enum_ty`, holds.
    fn enum_discriminant(&mut self, operand: Operand, enum_ty: &RuntimeTy) -> Operand {
        let place = match operand {
            Operand::Constant(Constant::EnumVariant { index, .. }) => {
                return Operand::Constant(Constant::Int(i64::from(index)));
            }
            Operand::Copy(place) | Operand::Move(place) => place,
            Operand::Constant(_) => {
                let temp = self.temp(enum_ty.clone());
                self.builder
                    .assign(Place::local(temp), Rvalue::Use(operand));
                Place::local(temp)
            }
        };
        let index = self.temp(RuntimeTy::Int);
        self.builder
            .assign(Place::local(index), Rvalue::Discriminant(place));
        Operand::Copy(Place::local(index))
    }

    /// Lower `==`/`!=` through the `baml.ops.equals_equals` driver — the general
    /// case (concrete-type comparison + custom `Equals` dispatch). The driver may
    /// yield (it can call a user `eq`), so the call splits the block. `!=` negates
    /// the `==` result.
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
        let lhs_ty = self.tir_expr_type(lhs);
        let rhs_ty = self.tir_expr_type(rhs);
        // Two operands of one closed builtin type call its structural default
        // directly: no package can give such a type an `Equals` of its own,
        // and the default answers as the driver does. Any other `==` is a
        // call to the driver, which answers `true` for one object compared
        // with itself before any `eq` runs.
        let resolved = lhs_ty
            .filter(|lhs_ty| Some(*lhs_ty) == rhs_ty && has_closed_implementations(lhs_ty))
            .and_then(|ty| {
                crate::dispatch::structural_default(
                    self.db,
                    &Tir2Ty::from(self.runtime().convert(ty)),
                    &self.baml_decl("ops", "Equals"),
                    &Name::new("eq"),
                )
            });
        let enum_name = self.equality_of_one_enum(lhs, rhs)?;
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
        if let Some(enum_ty) = enum_name.map(RuntimeTy::Enum) {
            let left = self.enum_discriminant(lhs_op, &enum_ty);
            let right = self.enum_discriminant(rhs_op, &enum_ty);
            self.builder.assign(
                result.clone(),
                Rvalue::BinaryOp {
                    op: BinOp::Eq,
                    kind: OperandKind::Int,
                    left,
                    right,
                },
            );
        } else if let Some(resolved) = resolved {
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

    /// Emit `dest = baml.ops.<driver>(args)` — the shared shape of the runtime
    /// operator dispatch drivers (`equals_equals`, `__dispatch_binary`). A
    /// driver may yield (it can call user bytecode), so the call splits the block
    /// and lowering resumes in a fresh one. The call writes where
    /// [`Self::call_destination`] says.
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

    /// Where a call whose result is of type `ty` writes, for a value that
    /// goes to `dest`: `dest` itself when it is a local that
    /// [`Self::holds_as_is`] accepts (a call terminator stores only into a
    /// local), else a new temporary of `ty`, which the caller moves into
    /// `dest`.
    fn call_destination(&mut self, dest: &Place, ty: &RuntimeTy) -> Place {
        if matches!(dest, Place::Local(_)) && self.holds_as_is(dest, ty) {
            dest.clone()
        } else {
            Place::local(self.checked_temp(ty.clone()))
        }
    }

    /// The parts of the chain of string `+` that `expr_id` ends, left to
    /// right, or `None` when it joins fewer than three. The chain follows the
    /// left operand, which is how `a + b + c` and a template nest. A link that
    /// TIR folded to a constant is one part.
    ///
    /// Joining all parts at once is the same as one `+` at a time: every part
    /// is still evaluated left to right, and joining strings cannot fail.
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

    /// Whether `lhs + rhs` at `expr_id` concatenates two strings at run time.
    /// Below the root of a chain, a link TIR folded to a constant does not.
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

    /// Whether every value of `ty` is a string: a string, a string literal, the
    /// builtin `baml.String` class (`self` in its methods), or a union of them.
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

    /// The `baml.ops.Compare` method an ordering operator dispatches, or `None`
    /// for any other operator. Single source for both the route test in
    /// [`Self::lower_binary`] and the dispatched method name, so the two cannot
    /// disagree about which operators are orderings.
    fn ordering_method(op: AstBinaryOp) -> Option<&'static str> {
        match op {
            AstBinaryOp::Lt => Some("lt"),
            AstBinaryOp::Le => Some("le"),
            AstBinaryOp::Gt => Some("gt"),
            AstBinaryOp::Ge => Some("ge"),
            _ => None,
        }
    }

    /// Lower `a OP b` for `<`/`<=`/`>`/`>=` through `baml.ops.Compare`, resolving
    /// the impl at runtime from the receiver's concrete type.
    ///
    /// A driver earns its keep only when the compiler cannot statically name the
    /// interface to dispatch on: `equals_equals` because `==` spans operand pairs
    /// that share no interface at all, and `__dispatch_binary` when a binary
    /// operator's `Rhs` is statically open. `Compare` is single dispatch
    /// (`other: Self`), non-generic, and returns `bool`, so the receiver alone
    /// picks the impl.
    ///
    /// Each operator dispatches its *own* method rather than deriving the other
    /// three from `lt` (or from `cmp`): rewriting `a > b` as `b.lt(a)` would
    /// ignore a user's `gt` override, and an impl overrides `gt` precisely to
    /// avoid paying for `cmp`. Where an impl declares only the required `cmp`,
    /// the interface's `lt`/`le`/`gt`/`ge` defaults supply the rest — they are
    /// merged into the impl's method table when the program is baked, so this
    /// dispatch finds a method either way.
    fn lower_ordering_via_virtual_call(
        &mut self,
        method: &str,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let lhs_op = self.lower_to_operand(lhs)?;
        let rhs_op = self.lower_to_operand(rhs)?;
        // `Compare` is non-generic and declares no associated types, so the
        // template carries neither; the receiver supplies `Self` at runtime.
        // With no args or associated types to map onto frame slots, the
        // enclosing generic params would never be consulted — pass none.
        let iface = tir2_interface_to_template(
            &self.baml_decl("ops", "Compare"),
            &[],
            &[],
            &self.runtime(),
            &[],
        );
        // Ordering always produces `bool`: TIR's ordering arm types it that way,
        // and the literal pairs `try_fold_binary` would fold instead are all
        // opcode-orderable, so they never reach here. Name it directly rather
        // than reading it back out of `expr_ty`.
        let bool_ty = RuntimeTy::Bool;
        let call_dest = self.call_destination(&dest, &bool_ty);
        self.emit_virtual_call_with_operands(
            iface,
            method,
            vec![lhs_op, rhs_op],
            /* ntypeargs */ 0,
            /* self_arg */ 0,
            /* argument_layout */ None,
            /* has_trace */ false,
            bool_ty.clone(),
            call_dest.clone(),
        )?;
        if call_dest != dest && !self.builder.is_current_terminated() {
            self.assign_value(dest, Operand::Copy(call_dest), &bool_ty);
        }
        Ok(())
    }

    /// Lower `-a` through `baml.ops.Negate.neg` (single dispatch on `a`'s
    /// runtime type via `Terminator::VirtualCall`).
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
        let call_dest = self.call_destination(&dest, &result_ty);
        self.emit_virtual_call_with_operands(
            iface,
            "neg",
            vec![operand_op],
            /* ntypeargs */ 0,
            /* self_arg */ 0,
            /* argument_layout */ None,
            /* has_trace */ false,
            result_ty.clone(),
            call_dest.clone(),
        )?;
        if call_dest != dest && !self.builder.is_current_terminated() {
            self.assign_value(dest, Operand::Copy(call_dest), &result_ty);
        }
        Ok(())
    }

    /// `a && b` or `a || b` as a value: a branch on `a` (made `bool` by
    /// `truthy` when it is not one), the right side evaluated on one edge
    /// (made `bool` the same way) and the constant the left side decided on
    /// the other. The result is a `bool` whatever the operands are.
    fn lower_short_circuit(
        &mut self,
        _expr_id: AstExprId,
        lhs: AstExprId,
        rhs: AstExprId,
        dest: Place,
        is_and: bool,
    ) -> Lowered<()> {
        // The expression has one value at its join, even when its eventual
        // destination has unrelated definitions (mutable locals/projections).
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

    /// `a ?? b` as the two-arm match it is: a null test of `a`; when it is
    /// not `null`, `a` narrowed to the type the checker recorded for it
    /// without `null`, and otherwise `b`, each moved into the result.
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

    /// Lower `OptionalChain { expr }` — set up shared null exit for the entire chain.
    fn lower_optional_chain(
        &mut self,
        _expr_id: AstExprId,
        inner: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        let bb_null = self.builder.create_block();
        let bb_join = self.builder.create_block();

        // Push shared null exit
        self.chain_null_exits.push(bb_null);

        // Lower inner expression — Optional* nodes will jump to bb_null on null
        self.lower_expr(inner, dest.clone())?;

        self.chain_null_exits.pop();

        // Non-null path: goto join
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        // Null path: assign null, goto join
        self.builder.set_current_block(bb_null);
        self.assign_constant(dest, Constant::Null);
        self.builder.goto(bb_join);

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    /// Lower an assignment whose target is wrapped in `OptionalChain`.
    /// Sets up null guards, then emits the assignment only on the non-null path.
    fn lower_assign_optional_chain(
        &mut self,
        inner_target: AstExprId,
        value: AstExprId,
    ) -> Lowered<()> {
        let bb_null = self.builder.create_block();
        let bb_join = self.builder.create_block();

        // Push shared null exit — Optional* nodes inside will jump here on null
        self.chain_null_exits.push(bb_null);

        // Lower target as lvalue (this will trigger null checks at each ?. node)
        let place = self.lower_lvalue(inner_target)?;

        // Lower value and assign.
        self.lower_expr(value, place)?;

        self.chain_null_exits.pop();

        // Non-null path: goto join
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        // Null path: skip assignment, goto join
        self.builder.set_current_block(bb_null);
        self.builder.goto(bb_join);

        self.builder.set_current_block(bb_join);
        Ok(())
    }

    /// Lower a compound assignment (+=, etc.) whose target is wrapped in `OptionalChain`.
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

    /// Emit `place = place OP value` — the shared body of both `AssignOp`
    /// lowerings (plain and `?.`-chain targets), exactly like the
    /// binary-expression form (`v += w` and `v = v + w` must agree): the
    /// typed instruction when the operands are primitives
    /// ([`Self::typed_operator`]), else interface dispatch via
    /// [`Self::lower_binary_via_interface`].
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
        // The target is read before the right side runs, as in `v = v + w`,
        // and a variable at the type the checker's flow gives it there.
        let present_ty = match &self.body.exprs[target] {
            AstExpr::Path(_) => self
                .tir_tables()
                .and_then(|tables| tables.present_types.get(&target))
                .map(|ty| self.convert_tir_ty_for_runtime(ty)),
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

    /// Lower `obj?.member` — null-check obj, then access member or produce null.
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

        let bb_access = self.builder.create_block();

        if let Some(&bb_null) = self.chain_null_exits.last() {
            // Inside an OptionalChain — jump to shared null exit
            self.emit_null_test(base_local, bb_null, bb_access);

            self.builder.set_current_block(bb_access);
            let present = self.value_at(Place::local(base_local), present_ty);
            self.lower_member_access_with_base(
                expr_id,
                base,
                field,
                dest,
                Some(&Operand::Copy(present)),
            )?;
            // Don't create our own join — the OptionalChain handler does that
        } else {
            // Standalone (no wrapping OptionalChain) — fall back to own null/join blocks
            let bb_null = self.builder.create_block();
            let bb_join = self.builder.create_block();

            self.emit_null_test(base_local, bb_null, bb_access);

            self.builder.set_current_block(bb_access);
            let present = self.value_at(Place::local(base_local), present_ty);
            self.lower_member_access_with_base(
                expr_id,
                base,
                field,
                dest.clone(),
                Some(&Operand::Copy(present)),
            )?;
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

    /// Lower `obj?.[index]` — null-check obj, then index or produce null.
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

        let bb_access = self.builder.create_block();

        if let Some(&bb_null) = self.chain_null_exits.last() {
            self.emit_null_test(base_local, bb_null, bb_access);

            self.builder.set_current_block(bb_access);
            let present = self.value_at(Place::local(base_local), present_ty.clone());
            self.lower_optional_index_access(present, &present_ty, index, dest, bb_null)?;
        } else {
            let bb_null = self.builder.create_block();
            let bb_join = self.builder.create_block();

            self.emit_null_test(base_local, bb_null, bb_access);

            self.builder.set_current_block(bb_access);
            let present = self.value_at(Place::local(base_local), present_ty.clone());
            self.lower_optional_index_access(present, &present_ty, index, dest.clone(), bb_null)?;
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

    /// Lower the access half of `base?.[index]`, with the base already known
    /// non-null. `?.[]` is the null-safe index operator, so a null *subscript*
    /// must short-circuit the whole expression to null (via `bb_null`) rather
    /// than abort the VM — mirroring the base guard. Only a nullable-typed index
    /// needs the extra check; a non-null index lowers straight to the access.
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
        // Lower the index once and reuse it for both the null check and the
        // access, so a side-effectful subscript isn't evaluated twice.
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

    /// Lower `func?.(args)` — null-check callee, then call or produce null.
    fn lower_optional_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        use baml_type::normalize::TypeContext;
        // A callee that is never null, a method say, is simply called.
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
            // `!a` negates a `bool`: `a` itself, or its truthiness.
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
                // Negation of a non-primitive operand (a user type, or a
                // union / existential / type variable involving one)
                // dispatches through `baml.ops.Negate`, resolved at runtime
                // from the operand's concrete type.
                _ => self.lower_negate_via_virtual_call(expr_id, expr, dest)?,
            },
        }
        Ok(())
    }
}

/// The 6 call-site-lowered builtins that have no function slot and synthesize
/// a MIR thunk when captured as a first-class value.
#[derive(Clone, Copy)]
enum CallSiteBuiltinThunk {
    Log(LogLevel),
    CurrentPackage,
    Spawn,
}

/// Callee resolved inside `lower_call_with_callee` before interning into
/// `ModuleInterner`: keeps call-site-lowered intrinsics and intercepted stdlib
/// methods (`length`, primitive `string.from`, `reflect.Package.current`) from
/// polluting the module's function import table or trying to intern no-slot
/// local intrinsics.
enum LoweredCallee<'db> {
    Direct(FunctionRef<'db>),
    Value(Operand),
}

// ─── 3.5: Call lowering with builtin detection ────────────────────────────────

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
            // No call plan: lower each arg in order (the type checker would
            // have already flagged any mismatch).
            return args
                .iter()
                .map(|&a| self.lower_to_operand(a))
                .collect::<Lowered<Vec<_>>>();
        };

        // Pre-lower each provided arg in source order (the order `args` appear
        // in the call expression). This preserves the original evaluation
        // order, which matters for side effects.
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
                // The callee computes the default: a function written in
                // Rust declares none.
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

    /// Lower a call expression. `x?.m(...)` enters through
    /// [`Self::lower_optional_method_call`], which emits the null guard and
    /// then re-enters here with the `x.m(...)` shape: `?.` decides *whether*
    /// the call happens, never *how* it is made.
    fn lower_call(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        args: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        // `x?.m(...)` is a guarded *method call*, not a call of a bound-method
        // value. Dispatching it on its own `OptionalMemberAccess` shape sent it
        // down the "callee is an opaque callable" branch below, which builds a
        // `MakeBoundMethod` and calls it indirectly — and `CallIndirect` carries
        // no type-arg count, so the call's `LoadType` operands were stranded on
        // the operand stack and the callee frame arrived with zero type args
        // (`x?.m<T>()` died at runtime on any `T` use, while the equivalent
        // `if let` / let-else spelling worked). Guard on null first, then lower
        // the call itself exactly as `x.m(...)`.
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

    /// Evaluate `tested` once, then `present` into `dest` when its value is
    /// not null. `present` lowers the access from its expressions, `tested`
    /// among them, and reads the tested value there ([`Self::evaluated`]).
    /// When it is null, `dest` is null: at the enclosing `OptionalChain`'s
    /// shared exit, or here when there is none.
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
            self.lower_member_access(callee, *base, &member, Place::local(tmp))?;
            return Ok(LoweredCallee::Value(Operand::Copy(Place::local(tmp))));
        }
        self.lower_callee_operand(call, callee)
    }

    /// The callee of `call`: the direct function when the checker resolved
    /// the callee expression to a declared function that the call may name
    /// directly ([`crate::signature::may_call_directly`]), else the callee
    /// lowered as a value.
    fn lower_callee_operand(
        &mut self,
        call: AstExprId,
        callee: AstExprId,
    ) -> Lowered<LoweredCallee<'db>> {
        use crate::inference_provider::MemberResolution;
        let named = match self
            .tir_tables()
            .and_then(|tables| tables.callee_resolution(callee))
        {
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

    fn lower_call_with_callee(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        callee_expr: &AstExpr,
        args: &[AstExprId],
        dest: Place,
    ) -> Lowered<()> {
        use crate::inference_provider::MemberResolution;

        // A UFCS interface-item call, whatever its spelling — the resolution
        // record, not the syntax, routes it.
        if self.try_lower_interface_item_call(expr_id, callee, args, &dest)? {
            return Ok(());
        }
        if let AstExpr::MemberAccess { base, member } = callee_expr
            && self.allows_interface_method_dispatch(callee)
        {
            let member_name = member.clone();
            let base_id = *base;
            // BEP-044: interface-typed receiver — dispatch by type tag over
            // the registered implementor set. Each arm emits a static call
            // to that implementor's method.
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
        // BEP-044: `default.<method>(...)` inside an `implements I { ... }`
        // block emits a static call to `I`'s default function, with the
        // class's `self` forwarded as the receiver. No type-tag switch —
        // the override is being deliberately bypassed.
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
            // The frame is the adopted default's `[Self ++ interface args]`
            // followed by a generic default method's own arguments, written
            // or inferred, as at any call.
            let mut all_args = self.emit_frame_type_arg_ops(&frame_tys);
            all_args.extend(self.lower_call_type_args(expr_id, true, None));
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
        // BEP-044: intercept Path forms whose final segment is a method
        // call on an interface-typed receiver.
        //
        //   `<value>.<method>()` (2 segments) - receiver inferred interface
        //   `<value>.<field>.<method>()` (3+ segments) - field chain whose
        //   prefix is interface-typed
        if let AstExpr::Path(segments) = callee_expr {
            // Any path of length ≥ 2 may end in a method call whose
            // receiver is interface-typed. The receiver type is recorded
            // by TIR at the segment just before the method name (or, for
            // a 2-segment path, is the root binding's declared type).
            //
            // The segment just before the method name may be a real field
            // access (`r.a.b.c.d.e.speak()`) whose static type is an interface.
            // A top-level `let` is a global, so it has no local of its own;
            // load it into one. Container and interface dispatch both start
            // here, which is why `v.length()` on such a binding never reached
            // a receiver at all while `v[0]` and `v.field` did.
            //
            // When this block declines the call, the load it emitted is a dead
            // store and the road below loads the global again. Both reads are
            // pure and cheap (a constant global fetch into a temp), so this is
            // left alone rather than memoized: caching the local per
            // (expr, name) would have to prove the first load dominates the
            // second use, and these can land in different blocks.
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
                            && self.generic_param_bounds.contains_key(&self_param)
                        {
                            Some(Tir2Ty::TypeVar(self_param))
                        } else {
                            None
                        }
                    })
                    // A lambda-parameter receiver (`(a: T) -> a.compare(b)`) has
                    // no `path_segment_types` entry; recover its declared type so
                    // a method on its (bounded) type variable dispatches.
                    .or_else(|| {
                        if segments.len() == 2 {
                            self.lambda_param_tir_types.get(&segments[0]).cloned()
                        } else {
                            None
                        }
                    })
                    // A bounded-type-var function parameter receiver (`a.lt(b)`
                    // with `a: T extends Compare`) likewise has no recorded
                    // segment type; its declared type keeps `T` as a `TypeVar`,
                    // so the dispatch below routes it to a virtual call.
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
                // Concrete receiver whose method comes from an impl (blanket,
                // out-of-body, or in-body) — the providing interface, resolved
                // through the canonical L1 substrate.
                .or_else(|| {
                    recv_tir_ty
                        .as_ref()
                        .and_then(|ty| self.dispatch_target_for_concrete(ty, &method_name))
                });
                if let Some(view) = iface_dispatch_opt
                    // A `self`-less method has no receiver to dispatch on —
                    // fall through to the static roads.
                    && self
                        .interface_ref_of_type_name(&view.0)
                        .and_then(|interface| self.interface_method_shape(interface, &method_name))
                        .is_none_or(|shape| shape.takes_self)
                    // The interface to key on, or a decline — a declared FIELD
                    // is not dispatchable, and `self.<field>(..)` inside a
                    // default body spells a PATH, so it lands here rather than
                    // on the member-access road.
                    && let Some((decl_tn, decl_args, decl_assoc)) =
                        self.dispatch_view_for_call(&view, &method_name)
                {
                    // Decide how many leading segments form the receiver
                    // value (the rest are type qualifiers).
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
                    // Every interface-mediated call dispatches open-world via a
                    // virtual call — same routing as the member-access dispatch
                    // site (`try_lower_interface_dispatch`); the VM resolves the
                    // impl from the receiver's runtime concrete type (containers
                    // included). The declaring view came from the gate above.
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

        // Call-site-lowered builtins (`log.*`, `__spawn`, `reflect.Package.current`)
        // must be intercepted before lowering/interning `callee`.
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
            match &dest {
                Place::Local(local) => {
                    self.builder
                        .spawn(plan_operand, Place::Local(*local), target);
                    self.builder.set_current_block(target);
                }
                _ => {
                    let call_ty = self.expr_ty(expr_id)?;
                    let tmp = self.checked_temp(call_ty);
                    self.builder.spawn(plan_operand, Place::local(tmp), target);
                    self.builder.set_current_block(target);
                    let after = self.builder.create_block();
                    self.assign_operand(dest, Operand::Copy(Place::local(tmp)));
                    self.builder.goto(after);
                    self.builder.set_current_block(after);
                }
            }
            return Ok(());
        }

        // Check if callee is a method call (MemberAccess or multi-segment Path with a
        // MemberResolution::Method/Free). Field and Variant resolutions are not callable.
        // If the base is a real value (not a package namespace), prepend it as self.
        let (callee_val, arg_operands): (LoweredCallee<'db>, Vec<Operand>) =
            if let AstExpr::MemberAccess { base, .. } = callee_expr {
                if self.tir_resolution(callee).is_some_and(|r| {
                    matches!(
                        r,
                        MemberResolution::Method { .. } | MemberResolution::Free { .. }
                    )
                }) {
                    // Check if base is a value receiver or a bare type/package path.
                    // Type-name bases like `Label<int>.method` can have concrete
                    // TIR types (`Interface`, `Class`) but are not runtime values.
                    let base_is_value = match &self.body.exprs[*base] {
                        // A top-level `let` is a value like any other,
                        // it just lives in a global rather than a local — without
                        // this it read as a bare type/package path and the receiver
                        // was dropped from the call entirely.
                        AstExpr::Path(segments) if !segments.is_empty() => {
                            self.binding_id_for_path(*base, &segments[0]).is_some()
                                || self.path_root_is_top_level_let(*base)
                        }
                        _ => self.tir_expr_type(*base).is_some(),
                    };
                    // Check if the resolved method expects a `self` receiver.
                    // Static methods (e.g. _ParseCache._new) have no `self` param
                    // and must not get the class reference prepended as an argument.
                    let method_takes_self = {
                        self.tir_resolution(callee).is_some_and(|r| match r {
                        MemberResolution::Free { func }
                        | MemberResolution::Method {
                            callee:
                                MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                            ..
                        } => callable_takes_self(self.db, *func),
                        // A virtual interface-method call on a source
                        // interface is always on a receiver, so it takes
                        // `self`; a served interface's row says.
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
                    })
                    };
                    if base_is_value && method_takes_self {
                        // Instance method call: arr.length() — prepend receiver as self.
                        // For immediate calls, emit the callee as a plain function constant
                        // (not MakeBoundMethod) since the receiver is passed explicitly as self.
                        let receiver_op = self.lower_to_operand(*base)?;
                        let receiver_op = self.null_free_receiver(callee, *base, receiver_op)?;
                        let callee_op = {
                            let resolution = self.tir_resolution(callee).cloned();
                            match resolution.as_ref().and_then(|r| r.callable(self.db)) {
                                Some(item) => LoweredCallee::Direct(item),
                                None => self.lower_normalized_callee_operand(
                                    expr_id,
                                    callee,
                                    callee_expr,
                                )?,
                            }
                        };
                        let mut all_args = vec![receiver_op];
                        all_args.extend(self.lower_call_arg_operands(expr_id, args)?);
                        (callee_op, all_args)
                    } else {
                        // Non-self method or package function reference:
                        // e.g. Factory<int>.create(42), baml.Array.length(array).
                        // Resolve the callee as a plain function constant using
                        // `MemberResolution::callable` to avoid lower_member_access emitting
                        // MakeBoundMethod (which would try to load the base type as a
                        // runtime value).
                        //
                        // A CLASS-road `self`-less method through a VALUE receiver
                        // (`b.build(9)` on `Box<int>`): the receiver expression is
                        // skipped; the call plan still carries the class arguments
                        // its static type pins, and the shared prepend below
                        // emits them.
                        let callee_op = {
                            let resolution = self.tir_resolution(callee).cloned();
                            match resolution.as_ref().and_then(|r| r.callable(self.db)) {
                                Some(item) => LoweredCallee::Direct(item),
                                None => self.lower_normalized_callee_operand(
                                    expr_id,
                                    callee,
                                    callee_expr,
                                )?,
                            }
                        };
                        (callee_op, self.lower_call_arg_operands(expr_id, args)?)
                    }
                } else {
                    // A callable field arrives here with its `Field` resolution and
                    // is called as the value it holds. With NO resolution, TIR
                    // never decided what `.member` is, and calling whatever a
                    // fallback read produces drops the receiver (B-1788).
                    if self.tir_resolution(callee).is_none() {
                        return Err(self.internal_error(
                            "MIR found a method call TIR recorded no member resolution for",
                            callee,
                        ));
                    }
                    let callee_op =
                        self.lower_normalized_callee_operand(expr_id, callee, callee_expr)?;
                    (callee_op, self.lower_call_arg_operands(expr_id, args)?)
                }
            } else if let AstExpr::Path(segments) = callee_expr {
                // The value-rooted ladder first (local-rooted paths like `self.method()`
                // or `obj.field.method()`). The last resolution determines if the final segment
                // is a method call (e.g. for `user.profile.items.slice`, resolutions are
                // [Field{profile}, Field{items}, Method{slice}] — last() is Method).
                let is_local_method = segments.len() >= 2
                    && self
                        .tir_path_final_resolution(callee)
                        .is_some_and(|r| self.resolution_is_method_call(r));
                // Also check flat resolutions (package-path method call, kept for compatibility).
                let is_pkg_method = !is_local_method
                    && segments.len() >= 2
                    && self
                        .tir_resolution(callee)
                        .is_some_and(|r| self.resolution_is_method_call(r));

                if is_local_method {
                    // Multi-segment path callee with a local-rooted Method resolution.
                    // The last segment is the method; segments[0..n-1] form the receiver.
                    // e.g. `self.method()` → receiver=self, `user.profile.items.slice()` → receiver=user.profile.items.
                    //
                    // For immediate calls we emit the callee as a plain function constant
                    // (not MakeBoundMethod) since the receiver is passed explicitly as self.
                    let receiver_segments = &segments[..segments.len() - 1];
                    let method_resolution = self.tir_path_final_resolution(callee).cloned();
                    let callee_op =
                        match method_resolution.as_ref().and_then(|r| r.callable(self.db)) {
                            Some(item) => LoweredCallee::Direct(item),
                            None => self.lower_callee_operand(expr_id, callee)?,
                        };
                    let method_takes_self = method_resolution.as_ref().is_some_and(|r| match r {
                        MemberResolution::Method {
                            callee:
                                MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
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
                        MemberResolution::Free { .. }
                        | MemberResolution::Field { .. }
                        | MemberResolution::Variant { .. }
                        | MemberResolution::InterfaceVirtualField { .. } => false,
                    });
                    if !method_takes_self {
                        // Same class-frame rule as the MemberAccess spelling: the
                        // call plan carries the receiver's class arguments.
                        (callee_op, self.lower_call_arg_operands(expr_id, args)?)
                    } else {
                        let receiver_op = if receiver_segments.len() == 1 {
                            self.path_receiver_root(callee, &receiver_segments[0])?
                                .map_or_else(|| Operand::Constant(Constant::Null), Operand::Copy)
                        } else {
                            // Multi-segment receiver (e.g. `user.profile.items`): lower as field chain.
                            // The receiver's own type: the checker records one per
                            // path segment.
                            let recv_ty = self.path_receiver_ty(callee, receiver_segments)?;
                            let recv_local = self.checked_temp(recv_ty);
                            self.lower_multi_segment_path_as_field_chain(
                                callee,
                                receiver_segments,
                                Place::local(recv_local),
                            )?;
                            Operand::Copy(Place::local(recv_local))
                        };
                        let mut all_args = vec![receiver_op];
                        all_args.extend(self.lower_call_arg_operands(expr_id, args)?);
                        (callee_op, all_args)
                    }
                } else if is_pkg_method {
                    // Package-path method call (via flat resolutions): same treatment.
                    // For immediate calls, emit the callee as a plain function constant
                    // (not MakeBoundMethod) since the receiver is passed explicitly as self.
                    let flat_resolution = self.tir_resolution(callee).cloned();
                    let callee_op = match flat_resolution.as_ref().and_then(|r| r.callable(self.db))
                    {
                        Some(item) => LoweredCallee::Direct(item),
                        None => self.lower_callee_operand(expr_id, callee)?,
                    };
                    let receiver_op = self
                        .path_receiver_root(callee, &segments[0])?
                        .map(Operand::Copy);
                    if let Some(receiver_op) = receiver_op {
                        let mut all_args = vec![receiver_op];
                        all_args.extend(self.lower_call_arg_operands(expr_id, args)?);
                        (callee_op, all_args)
                    } else {
                        (callee_op, self.lower_call_arg_operands(expr_id, args)?)
                    }
                } else {
                    let callee_op = self.lower_callee_operand(expr_id, callee)?;
                    (callee_op, self.lower_call_arg_operands(expr_id, args)?)
                }
            } else {
                let callee_op = self.lower_callee_operand(expr_id, callee)?;
                (callee_op, self.lower_call_arg_operands(expr_id, args)?)
            };

        let target = self.builder.create_block();

        // `Package.current()` is lexical, like `reflect.Type.of`: the
        // enclosing package is this unit's own, which whoever lays the unit
        // into an executable identifies there — no callable reference to the
        // compiler-owned declaration, and no name baked at the call site.
        if self.is_current_package_intrinsic(callee, &callee_val) {
            self.builder.assign(dest, Rvalue::CurrentPackage);
            self.builder.goto(target);
            self.builder.set_current_block(target);
            return Ok(());
        }

        // Check if callee is `.length()` on a container — emit Rvalue::Len instead of Call.
        if let LoweredCallee::Direct(func) = &callee_val {
            // `length` of the language's containers lowers to `Len`. (A
            // `string.length` arm was once spelled here with a lowercase class
            // name that no declaration renders, so it never fired; it is not
            // carried over — enabling it would be a lowering change.)
            if ["Array", "Map", "Uint8Array"].iter().any(|owner| {
                self.is_lang_method(*func, baml_base::LangPackage::Baml, owner, "length")
            }) {
                if let Some(receiver_operand) = arg_operands.first() {
                    let place = match receiver_operand {
                        Operand::Copy(p) | Operand::Move(p) => p.clone(),
                        // A container value is never a constant: lowering
                        // materializes every receiver it can name.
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

        // `string.from(x)`, which every template hole lowers to, when `x` is a
        // primitive: no package can override how a primitive renders (E0139),
        // so the generic `baml.ToString` dispatch has nothing to find. A
        // string renders as itself; an `int`, `float`, `bool` or `null` goes
        // through the one non-generic formatter.
        if let LoweredCallee::Direct(func) = &callee_val
            && let [arg] = args
            && arg_operands.len() == 1
            && self.is_lang_method(*func, baml_base::LangPackage::Baml, "String", "from")
            && let Some(rendering) = self.tir_expr_type(*arg).and_then(primitive_rendering)
        {
            match rendering {
                PrimitiveRendering::Itself => {
                    let value = arg_operands.into_iter().next().expect("one argument");
                    self.assign_operand(dest, value);
                    self.builder.goto(target);
                }
                PrimitiveRendering::Formatted => {
                    let fmt_fn = self.lang_function(
                        baml_base::LangPackage::Baml,
                        &[],
                        "_to_string_primitive",
                    );
                    let fmt_id = self.interner.intern_func(fmt_fn);
                    let formatter = Operand::Constant(Constant::Function(fmt_id));
                    if matches!(dest, Place::Local(_)) {
                        self.builder.call(formatter, arg_operands, dest, target);
                    } else {
                        let tmp = self.temp(RuntimeTy::String);
                        self.builder
                            .call(formatter, arg_operands, Place::local(tmp), target);
                        self.builder.set_current_block(target);
                        self.assign_operand(dest, Operand::Copy(Place::local(tmp)));
                        return Ok(());
                    }
                }
            }
            self.builder.set_current_block(target);
            return Ok(());
        }

        // Every call-site-lowered intrinsic and special method has returned
        // above; now intern a direct callee into the module's function table.
        let callee_operand = match callee_val {
            LoweredCallee::Direct(func) => {
                let func_id = self.interner.intern_func(func);
                Operand::Constant(Constant::Function(func_id))
            }
            LoweredCallee::Value(op) => op,
        };

        // ── Emit LoadType temps for call type arguments ──────────────────────
        // When the call carries type args, either explicit (`describe<User>()`)
        // or inferred by TIR, materialise each as a `type` value on the stack
        // before the regular value args.
        // The VM pops these `ntypeargs` Object::Type values into the new frame's
        // `type_args` vec so that inner `reflect.Type.of<T>()` calls can
        // substitute them at runtime.
        // Check if callee resolves to a builtin IO function (sys-op). Sys-op
        // glue reads only its declared value args plus any synthetic trailing
        // `type` operands needed for generic params that are not already
        // represented by ordinary `type` value params.
        let io_type_arg_count = self
            .io_callee(callee)
            .map(|fl| self.io_trailing_type_arg_count(fl));
        let is_io_call = io_type_arg_count.is_some();
        let call_type_arg_operands = self.lower_call_type_args(expr_id, true, io_type_arg_count);

        // ── Prepend the callee's owner frame ─────────────────────────────────
        // For `b.describe()` where `b: Box<int>`, the method `describe` is compiled
        // as a direct call `describe(b)` (not via MakeBoundMethod). The VM's
        // BoundMethod path for seeding frame.type_args is bypassed, so we instead
        // emit LoadType for each owner-level type arg and prepend them before
        // the method's own type args. This preserves De Bruijn ordering:
        //   frame.type_args = [class_T, class_U, ..., fn_A, fn_B, ...]
        // matching `enclosing_generic_params()` = class_params ++ fn_params.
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
        // Type-arg operands lead the value-arg operands, so the callee's frame
        // can pop them into `frame.type_args` before reading value args.
        let (call_operands, call_ntypeargs) = crate::signature::direct_call_operands(
            self.interner,
            &callee_operand,
            type_arg_operands,
            arg_operands,
        );

        // A traced call of an I/O function is lowered through its value
        // (`may_call_directly`).
        if is_io_call && matches!(callee_operand, Operand::Constant(Constant::Function(_))) {
            // A call to an I/O function is an ordinary call whose operands
            // are the function's own layout: no checked layout, defaults
            // already materialized, and type arguments trailing. The emitter
            // chooses the instruction from the callee. A call binds a local;
            // any other destination (a field, an element, the value behind a
            // cell) is written from a temp once the op has returned.
            let dest_local = match &dest {
                Place::Local(l) => *l,
                _ => {
                    let result_ty = self.expr_ty(expr_id)?;
                    self.checked_temp(result_ty)
                }
            };
            // A generic I/O builtin's type arguments trail its value
            // arguments (`direct_call_operands`).
            self.builder.call_with_type_args(
                callee_operand,
                call_operands,
                call_ntypeargs,
                false,
                Place::Local(dest_local),
                target,
            );
            if !matches!(dest, Place::Local(_)) {
                self.builder.set_current_block(target);
                let after = self.builder.create_block();
                self.assign_operand(dest, Operand::Copy(Place::local(dest_local)));
                self.builder.goto(after);
                self.builder.set_current_block(after);
                return Ok(());
            }
        } else {
            // Call destinations must be Place::Local in MIR. If `dest` is a
            // projection (Field/Index) or a capture, call into a temp local
            // first, then assign from the temp to the real destination.
            match &dest {
                Place::Local(_) => {
                    self.emit_call(
                        callee_operand,
                        call_operands,
                        call_ntypeargs,
                        argument_layout,
                        self.call_trace_arg(expr_id).is_some(),
                        dest,
                        target,
                    )?;
                }
                _ => {
                    let call_ty = self.expr_ty(expr_id)?;
                    let tmp = self.checked_temp(call_ty);
                    self.emit_call(
                        callee_operand,
                        call_operands,
                        call_ntypeargs,
                        argument_layout,
                        self.call_trace_arg(expr_id).is_some(),
                        Place::local(tmp),
                        target,
                    )?;
                    self.builder.set_current_block(target);
                    let after = self.builder.create_block();
                    self.assign_operand(dest, Operand::Copy(Place::local(tmp)));
                    self.builder.goto(after);
                    self.builder.set_current_block(after);
                    return Ok(());
                }
            }
        }

        self.builder.set_current_block(target);
        Ok(())
    }

    /// The I/O function (IO `rust function`) `callee` names, if it names one.
    fn io_callee(&self, callee: AstExprId) -> Option<FunctionLoc<'db>> {
        let is_io = |fl: FunctionLoc<'db>| is_io_function(self.db, DeclRef::Source(fl));
        // ── Path callee (single- or multi-segment) ─────────────────────────────
        if let AstExpr::Path(segments) = &self.body.exprs[callee] {
            let func_loc = if segments.len() == 1 {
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
                // Multi-segment: the value-rooted ladder's final resolution first
                // (local-rooted paths like `file.read_string`), then the flat
                // resolution (package paths).
                let from_pmr = self
                    .tir_path_final_resolution(callee)
                    .and_then(|res| resolution_func_loc(res));
                if from_pmr.is_some() {
                    from_pmr
                } else {
                    self.tir_resolution(callee)
                        .and_then(|res| resolution_func_loc(res))
                }
            };
            if let Some(fl) = func_loc.filter(|&fl| is_io(fl)) {
                return Some(fl);
            }
        }

        // ── NEW: MemberAccess callee (e.g. f.read, sock.recv) ──────────────────
        // `f?.read` resolves to the same member — `?.` only decides *whether*
        // the call happens — so an optional-chained sys-op must be recognized
        // here too. Missing it left `f?.read()` as a plain `call` of a
        // body-less builtin, with any omitted defaulted arg still an
        // `OmittedArg` sentinel by the time it reached the engine.
        if let AstExpr::MemberAccess { .. } | AstExpr::OptionalMemberAccess { .. } =
            &self.body.exprs[callee]
        {
            if let Some(fl) = self
                .tir_resolution(callee)
                .and_then(|resolution| resolution_func_loc(resolution))
                .filter(|&fl| is_io(fl))
            {
                return Some(fl);
            }
        }

        None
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
        // ── Path callee (single- or multi-segment) ─────────────────────────────
        if let AstExpr::Path(segments) = &self.body.exprs[callee] {
            let func_loc = if segments.len() == 1 {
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
                // Multi-segment: the value-rooted ladder's final resolution first
                // (local-rooted paths like `file.read_string`), then the flat
                // resolution (package paths).
                let from_pmr = self
                    .tir_path_final_resolution(callee)
                    .and_then(|res| resolution_func_loc(res));
                if from_pmr.is_some() {
                    from_pmr
                } else {
                    self.tir_resolution(callee)
                        .and_then(|res| resolution_func_loc(res))
                }
            };
            if let Some(fl) = func_loc {
                let body = baml_compiler2_hir::body::function_body(self.db, fl);
                if let FunctionBody::Builtin(kind) = body.as_ref() {
                    return Some(*kind);
                }
            }
        }

        // ── NEW: MemberAccess callee (e.g. f.read, sock.recv) ──────────────────
        if let AstExpr::MemberAccess { .. } = &self.body.exprs[callee] {
            if let Some(resolution) = self.tir_resolution(callee) {
                let func_loc = resolution_func_loc(resolution);
                if let Some(fl) = func_loc {
                    let body = baml_compiler2_hir::body::function_body(self.db, fl);
                    if let FunctionBody::Builtin(kind) = body.as_ref() {
                        return Some(*kind);
                    }
                }
            }
        }

        None
    }

    /// How many type arguments a call to the I/O function `func_loc` passes
    /// after its value arguments: one per generic parameter not already passed
    /// as a declared `type` value parameter.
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

    /// Check if the callee resolves to a `builtin function` function and return the
    /// corresponding `IntrinsicOp`. Follows the same resolution pattern as
    /// `io_callee`.
    fn check_intrinsic(&self, callee: AstExprId) -> Option<IntrinsicOp> {
        use baml_compiler2_ast::BuiltinKind;

        if let Some((external, row)) = self.trusted_external_callee(callee)
            && let baml_compiler2_hir_ty::callable::ExternalCallTarget::Free { function } =
                external.slot(self.db)
            && row.builtin_kind == Some(BuiltinKind::Intrinsic)
            && self.lang().is(baml_base::LangPackage::Log, function.root())
            && function.namespace().is_empty()
        {
            return match function.name().as_str() {
                "info" => Some(IntrinsicOp::Log(LogLevel::Info)),
                "debug" => Some(IntrinsicOp::Log(LogLevel::Debug)),
                "warn" => Some(IntrinsicOp::Log(LogLevel::Warn)),
                "error" => Some(IntrinsicOp::Log(LogLevel::Error)),
                _ => None,
            };
        }

        // ── Path callee (single- or multi-segment) ─────────────────────────────
        if let AstExpr::Path(segments) = &self.body.exprs[callee] {
            let func_loc = if segments.len() == 1 {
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
                let from_pmr = self
                    .tir_path_final_resolution(callee)
                    .and_then(|res| resolution_func_loc(res));
                if from_pmr.is_some() {
                    from_pmr
                } else {
                    self.tir_resolution(callee)
                        .and_then(|res| resolution_func_loc(res))
                }
            };
            if let Some(fl) = func_loc {
                let body = baml_compiler2_hir::body::function_body(self.db, fl);
                if let FunctionBody::Builtin(BuiltinKind::Intrinsic) = body.as_ref() {
                    let pkg = file_package(self.db, fl.file(self.db));
                    if !self.lang().is(baml_base::LangPackage::Log, pkg.root)
                        || !pkg.namespace_path.is_empty()
                    {
                        return None;
                    }
                    return match baml_compiler2_hir::item_data::function_data(self.db, fl)
                        .name
                        .as_str()
                    {
                        "info" => Some(IntrinsicOp::Log(LogLevel::Info)),
                        "debug" => Some(IntrinsicOp::Log(LogLevel::Debug)),
                        "warn" => Some(IntrinsicOp::Log(LogLevel::Warn)),
                        "error" => Some(IntrinsicOp::Log(LogLevel::Error)),
                        _ => None,
                    };
                }
            }
        }

        None
    }
}

// ─── 3.6: reflect.Type.of intrinsic ─────────────────────────────────────────

impl<'db> LoweringContext<'_, 'db> {
    /// Whether a call's callee is `reflect.Package.current`, whichever lane
    /// serves the stdlib: a source declaration reaches here as the callee
    /// operand's function, a precompiled row through the callee expression's
    /// external resolution (as `reflect.Type.of` is recognized).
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

    /// Recursively convert a `Tir2Ty` to a `TyTemplate`.
    ///
    /// `Tir2Ty::TypeVar("T")` whose name appears at position `N` in
    /// `generic_params` maps to `TyTemplate::TypeArgRef(N)`.  All other types
    /// recurse structurally and bottom out at fully-realized leaves.
    fn ty_to_template(&self, ty: &Tir2Ty, generic_params: &[ParamTy]) -> TyTemplate {
        // Delegate to the free `tir2_to_template` so the two routines can never
        // drift apart again (C1). They were previously byte-for-byte twins; a
        // missing `Tir2Ty::Interface` arm in both voided generic interface args
        // to `Box<void>` (BEP-044 wf3 #6/#7).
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
        params.extend(self.lambda_generic_params.iter().cloned());
        params.extend(self.scoped_type_binding_params.iter().cloned());
        params
    }

    /// See [`MirFunction::scoped_type_params`].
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

    /// The interface bounds of the type variables in scope for this function body, keyed by
    /// name — the bounds analog of [`Self::enclosing_generic_params`]. Combines the function's
    /// own + enclosing class/interface bounds (`function_in_scope_generic_param_bounds`) with
    /// the enclosing out-of-body impl's generics' bounds (which that query does not cover), so a
    /// `T.member` projection in a method body resolves through `T`'s declared bound instead of
    /// erasing to `unknown`.
    fn enclosing_generic_param_bounds(&self) -> FxHashMap<ParamTy, Vec<baml_type::Interface>> {
        let Some(fl) = self.func_loc else {
            return FxHashMap::default();
        };
        // hir_ty's one declaration-bounds road: class prefix, interface
        // Self env, free-impl generics, own params; plus the bounds of the
        // `let type` bindings lowered so far.
        let mut bounds = baml_compiler2_hir_ty::lower::function_generic_bounds(self.db, fl);
        bounds.extend(
            self.generic_param_bounds
                .iter()
                .filter(|(param, _)| param.is_scoped())
                .map(|(param, conjunction)| (param.clone(), conjunction.clone())),
        );
        bounds
    }

    /// Emit `LoadType` temps for a list of type args seeding a callee frame,
    /// returning one `Operand` per arg (in order). Used by the static
    /// `default.<method>()` bypass and by inferred-type-arg call lowering.
    /// `TypeVar`s are lowered against the *caller's* `enclosing_generic_params`
    /// so they substitute against the caller's `frame.type_args` at runtime
    /// (mirroring the receiver-class-type-args path for direct method calls).
    fn emit_frame_type_arg_ops(&mut self, tys: &[Tir2Ty]) -> Vec<Operand> {
        if tys.is_empty() {
            return Vec::new();
        }

        let generic_params = self.enclosing_generic_params();
        tys.iter()
            .map(|ty| self.load_type_value(ty, &generic_params))
            .collect()
    }

    /// `let type T extends … = operand else { … };`: evaluate the operand and
    /// store it in the frame slot reserved for `T`'s rigid parameter, then
    /// check each declared bound against the type now bound to `T`, in written
    /// order. A bound is a constraint, not a type: it travels as its interface,
    /// type arguments and the associated types it pins, and the VM asks of it
    /// exactly what a generic parameter's bound asks. A miss runs the `else`
    /// block, which TIR requires on a bounded statement and made diverge.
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
        // As for `let … else`: a recovery state could leave a fall-through.
        if !self.builder.is_current_terminated() {
            self.builder.unreachable();
        }
        self.builder.set_current_block(bound);
        Ok(())
    }

    /// Whether a `let type` operand of static type `ty` needs its own
    /// `as_type()` before it is bound: every operand that is not statically
    /// a `type` value does. The checker admits only `reflect.Type |
    /// reflect.TypeView`, so such an operand holds a `reflect.TypeView`
    /// (a kind view such as `reflect.Class`, a class of the user's own, the
    /// interface, a type parameter bounded by it, or a union with one of
    /// those) whatever its value.
    fn type_operand_needs_as_type(ty: &Tir2Ty) -> bool {
        let is_type = |member: &Tir2Ty| matches!(member, Tir2Ty::Type | Tir2Ty::Never);
        match ty {
            Tir2Ty::Union(members) => !members.iter().all(is_type),
            other => !is_type(other),
        }
    }

    /// The `let type` operand `value` as a `type` value: an operand that is
    /// not statically one goes through its `as_type()`
    /// ([`Self::type_operand_needs_as_type`]). The call is a dispatch on
    /// `reflect.TypeView`; the dispatch rewrite makes it a direct call on a
    /// class and one call per member on a union.
    fn type_operand_as_type(&mut self, operand: AstExprId, value: Operand) -> Lowered<Operand> {
        if !self
            .tir_expr_type(operand)
            .is_some_and(Self::type_operand_needs_as_type)
        {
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
        // `TypeView` is non-generic and declares no associated types.
        let iface = tir2_interface_to_template(&type_view, &[], &[], &self.runtime(), &[]);
        let converted = self.temp(RuntimeTy::type_type());
        self.emit_virtual_call_with_operands(
            iface,
            "as_type",
            vec![value],
            /* ntypeargs */ 0,
            /* self_arg */ 0,
            /* argument_layout */ None,
            /* has_trace */ false,
            RuntimeTy::type_type(),
            Place::local(converted),
        )?;
        Ok(Operand::Copy(Place::local(converted)))
    }

    /// A `reflect.Type` value for `ty`, realized in the enclosing frame.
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

    /// The owner frame a statically resolved callee expects ahead of its own
    /// type arguments: the call plan's owner prefix. The checker records the
    /// whole frame of every statically resolved call on its plan, so this
    /// reads that answer instead of re-deriving any part of it:
    ///
    /// - a method reached through a value: the receiver's class arguments,
    ///   seen through whatever spelling the receiver's static type has (an
    ///   alias, `type Key = string[]`, then `k.join(".")`; a `Future<V, E>`);
    /// - a static reached through no value: what its qualifier pins (`type
    ///   IntBox = Box<int>`, then `IntBox.of(7)`), empty when the qualifier
    ///   pins nothing and the whole frame rides as the call's own arguments;
    /// - a matched impl's method: the impl's generic bindings, or `[Self,
    ///   iface args..]` for an adopted default — an impl body's frame is not
    ///   its receiver class's.
    ///
    /// A virtual call takes no prefix: its dispatcher supplies the frame of
    /// the impl it selects at run time.
    ///
    /// A plan whose frame is narrower or wider than the callee's declared one
    /// is an internal inconsistency, reported here rather than left for the
    /// VM to discover as an unrealizable template inside the callee.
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
        Ok(plan.map_or_else(Vec::new, |plan| plan.type_args[..plan.own_offset].to_vec()))
    }

    fn lower_call_type_args(
        &mut self,
        call_expr_id: AstExprId,
        include_inferred: bool,
        max_count: Option<usize>,
    ) -> Vec<Operand> {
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
                .map(|slot| slot.emission_ty.clone())
                .chain(effects.iter().map(|ty| ty.clone().widen_fresh()))
                .take(limit)
                .collect();
            return self.emit_frame_type_arg_ops(&types);
        }

        if !include_inferred || plan.explicit {
            return Vec::new();
        }

        // Inferred calls thread only the callable-owned suffix. The receiver
        // or interface dispatcher supplies the owner prefix separately.
        // Every slot is solved in the caller's frame (an unsolved one is a
        // compile error a checked world does not carry), so a type variable
        // here names a frame slot; template lowering refuses one that does
        // not.
        let mut inferred_type_args: Vec<_> = plan.type_args[plan.own_offset..]
            .iter()
            .map(|ty| ty.clone().widen_fresh())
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

    /// Lower `foo<int>` (a `GenericApply` value). If the base resolves to a
    /// function and all type args are fully concrete, emit a pooled,
    /// interned `Constant::GenericFunction` (pointer-stable; seeds
    /// `frame.type_args` when called). Runtime callable values (bound methods,
    /// closures) and parameter-dependent arguments are specialized at runtime
    /// while preserving their existing bindings.
    fn lower_generic_apply(
        &mut self,
        expr_id: AstExprId,
        base: AstExprId,
        dest: Place,
    ) -> Lowered<()> {
        // An interface item — a virtual slot, or a matched impl's method —
        // has no global of its own to pool: its turbofish value is the
        // type-keyed callable the bare reference is, with the written
        // arguments in the plan keyed at this expression.
        if let Some(callee) = self.unbound_interface_item_callee(base) {
            self.lower_type_keyed_item_reference(expr_id, &callee, dest)?;
            return Ok(());
        }
        let Some(item) = self.try_resolve_generic_apply_base(base) else {
            // A value base (a local/captured generic function value):
            // there is no function global to pool, so specialize the *runtime
            // value* — evaluate it and wrap it in a closure carrying the
            // (frame-resolved) type args — instead of silently erasing them.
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
        if let Some(thunk) = self.synthesize_call_site_builtin_thunk(expr_id, item) {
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

    /// The own type arguments TIR inferred for a generic function referenced
    /// as a VALUE at `expr_id` (`let f: (int) -> int[] = wrap`, `xs.map(wrap)`,
    /// `C.make`, `x.make`), as the templates the value carries. A value has
    /// no call site to seed its frame, so a reference that leaves them off
    /// runs the function with an empty frame. `None` when the reference
    /// instantiates nothing of its own; written arguments (`wrap<int>`) ride
    /// the generic-apply road instead.
    ///
    /// The carried arguments are the trailing run of `callee`'s frame: the
    /// callee's own generics, whose owner prefix the receiver supplies (a
    /// bound receiver's impl may be a different callable than `callee`, with
    /// a different prefix but the same own generics). A synthetic effect
    /// parameter has no frame slot (by ABI), and the written spelling cannot
    /// name one: dropping it keeps the inferred value the very object
    /// `wrap<int>` pools.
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
            .map(|(ty, _)| self.ty_to_template(&ty.clone().widen_fresh(), &generic_params))
            .collect();
        Ok((!templates.is_empty()).then_some(templates))
    }

    /// The value of a function item referenced at `expr_id`: the pooled
    /// function constant, specialized at the reference's inferred own type
    /// arguments when it has any, or a synthesized MIR thunk for the 6
    /// call-site-lowered builtins (`log.*`, `reflect.Package.current`,
    /// `baml.spawn.__spawn`).
    fn function_item_value(
        &mut self,
        expr_id: AstExprId,
        item: FunctionRef<'db>,
    ) -> Lowered<Rvalue> {
        if let Some(thunk) = self.synthesize_call_site_builtin_thunk(expr_id, item) {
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

    /// Identify whether `item` is one of the 6 call-site-lowered builtins
    /// (`log.{info,debug,warn,error}`, `reflect.Package.current`,
    /// `baml.spawn.__spawn`) that has no function slot and needs a synthesized
    /// MIR thunk when captured as a first-class value.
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

    /// Synthesize a child lambda thunk for a first-class reference to a
    /// call-site-lowered builtin (`log.*`, `reflect.Package.current`,
    /// `baml.spawn.__spawn`). Returns `None` for ordinary functions.
    fn synthesize_call_site_builtin_thunk(
        &mut self,
        expr_id: AstExprId,
        item: FunctionRef<'db>,
    ) -> Option<Rvalue> {
        let kind = self.call_site_builtin_thunk_kind(item)?;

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
        let sig_frame_params = generic_params.clone();

        let (
            arity,
            layout,
            mut lambda_mir,
            sig_param_names,
            sig_param_has_default,
            sig_param_types,
            sig_return_type,
            sig_display_param_types,
            sig_display_return_type,
        ) = match kind {
            CallSiteBuiltinThunk::Log(level) => {
                let arity = 2;
                let mut b = MirBuilder::new(lambda_callee.clone(), arity);
                if let Some(s) = span {
                    b.set_span(s);
                }
                let opt_string =
                    baml_bcu::mir::RuntimeTy::optional(baml_bcu::mir::RuntimeTy::String);
                let ret = b.declare_local(None, baml_bcu::mir::RuntimeTy::Null, None);
                let p_data = b.declare_local(
                    Some(Name::new("data")),
                    baml_bcu::mir::RuntimeTy::Unknown,
                    None,
                );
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

                let layout = baml_type::CallLayout(vec![None, Some(Name::new("event_name"))]);
                let mir = b.build(self.interner, layout.clone());
                (
                    arity,
                    layout,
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
                let arity = 0;
                let (ret_tir, ret_rt) = match self.tir_expr_type(expr_id) {
                    Some(Tir2Ty::Function { ret, .. }) => {
                        let rt = self.convert_tir_ty_for_runtime(ret);
                        (ret.as_ref().clone(), rt)
                    }
                    _ => (Tir2Ty::Unknown, RuntimeTy::Unknown),
                };
                let ret_bcu = self.interner.intern_runtime_ty(&ret_rt);
                let ret_tmpl_decl = self.ty_to_template(&ret_tir, &generic_params);
                let ret_tmpl = self.interner.intern_template(&ret_tmpl_decl);
                let ret_display = ret_tir.render_with(&self.display_viewpoint());

                let mut b = MirBuilder::new(lambda_callee.clone(), arity);
                if let Some(s) = span {
                    b.set_span(s);
                }
                let ret = b.declare_local(None, ret_bcu, None);
                let bb_entry = b.create_block();
                b.set_current_block(bb_entry);
                b.assign(Place::local(ret), Rvalue::CurrentPackage);
                b.return_();

                let layout = baml_type::CallLayout::positional(0);
                let mir = b.build(self.interner, layout.clone());
                (
                    arity,
                    layout,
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
                let arity = 1;
                let (plan_tir, plan_rt, ret_tir, ret_rt) = match self.tir_expr_type(expr_id) {
                    Some(Tir2Ty::Function { params, ret, .. }) => {
                        let p_tir = params.first().map_or(Tir2Ty::Unknown, |p| p.ty.clone());
                        let p_rt = self.convert_tir_ty_for_runtime(&p_tir);
                        let r_rt = self.convert_tir_ty_for_runtime(ret);
                        (p_tir, p_rt, ret.as_ref().clone(), r_rt)
                    }
                    _ => (
                        Tir2Ty::Unknown,
                        RuntimeTy::Unknown,
                        Tir2Ty::Unknown,
                        RuntimeTy::Unknown,
                    ),
                };
                let plan_bcu = self.interner.intern_runtime_ty(&plan_rt);
                let ret_bcu = self.interner.intern_runtime_ty(&ret_rt);
                let plan_tmpl_decl = self.ty_to_template(&plan_tir, &generic_params);
                let plan_tmpl = self.interner.intern_template(&plan_tmpl_decl);
                let ret_tmpl_decl = self.ty_to_template(&ret_tir, &generic_params);
                let ret_tmpl = self.interner.intern_template(&ret_tmpl_decl);
                let plan_display = plan_tir.render_with(&self.display_viewpoint());
                let ret_display = ret_tir.render_with(&self.display_viewpoint());

                let mut b = MirBuilder::new(lambda_callee.clone(), arity);
                if let Some(s) = span {
                    b.set_span(s);
                }
                let ret = b.declare_local(None, ret_bcu, None);
                let p_plan = b.declare_local(Some(Name::new("plan")), plan_bcu, None);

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

                let layout = baml_type::CallLayout::positional(1);
                let mir = b.build(self.interner, layout.clone());
                (
                    arity,
                    layout,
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

        let _ = (arity, layout);
        lambda_mir.scoped_type_params = self.scoped_type_params();
        optimize::optimize_function(self.interner, &lambda_callee, &mut lambda_mir, self.opt);
        lambda_mir.signature = Some(crate::ir::RuntimeSignature {
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: RuntimeGenericLayout::new(&sig_frame_params)
                .params()
                .iter()
                .map(|param| param.name().to_string())
                .collect(),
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

        Some(Rvalue::MakeClosure {
            lambda_idx,
            captures: Vec::new(),
            type_arg_templates,
        })
    }

    /// `dest = receiver.m` as a bound method value, for a class-inherent
    /// method or the method a statically matched impl runs. An inherent
    /// method's owner frame is the receiver's class arguments, which it
    /// supplies at bind time; a matched impl's is the frame the checker
    /// carried, which a receiver's class arguments do not express, so it is
    /// written out. The reference's inferred own type arguments, when it has
    /// any, follow the owner frame.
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
            } => self.assign_resolved_bound_method(expr_id, dest, *func, frame_type_args, receiver),
            MethodCallee::Virtual { .. } => Err(self.internal_error(
                "a virtual interface slot bound as a resolved method",
                expr_id,
            )),
        }
    }

    /// The whole frame of `func` referenced at `expr_id` over the owner frame
    /// `frame` the checker resolved: `frame`, then the reference's inferred
    /// own type arguments.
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

    /// `dest = func(type_args.., args..)`, the call at `expr_id` resolved to
    /// `func`: `type_args` is `func`'s whole frame, and the written arguments
    /// are `func`'s own (`self` among them when it takes one).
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

    /// `dest = receiver.m` where `m` resolved to `func`, a method an impl
    /// provides or the default it adopts, over the owner frame `frame`.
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

    /// `dest = bound`, a callable value already bound to its receiver (an
    /// inherent method, an interface method resolved at bind time), with the
    /// reference's inferred own type arguments, when it has any, appended
    /// to the frame the receiver supplies. `callee` is the callable the
    /// reference names, which sizes the own generics it carries.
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

    /// The callee of `base` when it is an UNBOUND interface item — the
    /// type-rooted spellings `I.m`, `C.m`, `(C as I).m` — wherever the
    /// interface is declared.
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

    /// Resolve a `GenericApply` base to the underlying function with a
    /// global of its own (a free function or a class-inherent static),
    /// wherever it is declared. `None` for bound methods, lambdas, interface
    /// items, or anything that is not a function path.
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
        // Multi-segment paths: static methods, qualified free fns (e.g. baml.json.decode).
        if let Some(item) = self
            .tir_path_final_resolution(base)
            .filter(|r| is_fn(r))
            .and_then(|r| r.callable(self.db))
        {
            return Some(item);
        }
        // Flat / package resolutions.
        if let Some(item) = self
            .tir_resolution(base)
            .filter(|r| is_fn(r))
            .and_then(|r| r.callable(self.db))
        {
            return Some(item);
        }
        // Single-name free function / builtin.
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

    /// The `TyTemplate`s of a `GenericApply`'s written type args, as TIR
    /// resolved them (its call plan keyed at the apply expression). A
    /// template is `is_fully_concrete()` unless the arg names an enclosing
    /// type variable — then it carries a `TypeArgRef`, resolved at runtime.
    fn planned_generic_apply_type_arg_templates(&mut self, expr_id: AstExprId) -> Vec<TyTemplate> {
        let plan = self.tir_call_plan(expr_id).cloned().unwrap_or_else(|| {
            unreachable!("TIR records a call plan for a generic apply's written type arguments")
        });
        let generic_params = self.enclosing_generic_params();
        plan.slots
            .iter()
            .map(|slot| self.ty_to_template(&slot.emission_ty, &generic_params))
            .collect()
    }
}

// ─── 3.7: Helper methods ─────────────────────────────────────────────────────

impl<'db> LoweringContext<'_, 'db> {
    fn lower_to_operand(&mut self, expr_id: AstExprId) -> Lowered<Operand> {
        let mut ty = self.expr_ty(expr_id)?;
        // A `catch_all` binding over a non-throwing body is typed `never` by
        // TIR, while its MIR landing local holds `baml.panics.Panic` (the
        // runtime panics the clause traps). Keep the local's MIR type instead
        // of materializing a `never`-typed temporary that `Rule::NeverRead`
        // forbids reading.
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
        // The negation of a literal is typed by its value; the temporary
        // holding it is declared the value's primitive.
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

    /// An index operand: a literal index (`xs[0]`) in a temporary declared
    /// its primitive, as an index is read; any other expression through
    /// [`Self::lower_to_operand`].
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

    /// The operand a `throw` reads. A binding is read in place, a captured one
    /// through its cell, never through a temp: a thrown catch binding must
    /// still read the caught error's local, or it would not be a rethrow (see
    /// `caught_error_context`).
    fn lower_throw_operand(&mut self, expr_id: AstExprId) -> Lowered<Operand> {
        if let AstExpr::Path(segments) = &self.body.exprs[expr_id]
            && let [name] = segments.segments()
            && let Some(local) = self.local_for_path(expr_id, name)
        {
            return Ok(Operand::Copy(self.value_place(local)));
        }
        self.lower_to_operand(expr_id)
    }

    /// An internal inconsistency: lowering cannot produce code here, for a
    /// program the checker accepted. The caller returns it, which abandons the
    /// unit — [`lower_function`] / [`lower_global_initializer`] answer with the error
    /// instead of MIR, and the compile fails.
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

    /// [`Self::internal_error`] for a site with no expression of its own —
    /// located at whatever the builder is currently lowering.
    fn internal_error_here(&self, message: &str) -> MirInternalError {
        MirInternalError {
            message: message.to_string(),
            span: self
                .builder
                .current_source_span
                .and_then(|s| self.interner.resolve_span(s)),
        }
    }

    /// Lowers a condition/logical-operand expression to an operand,
    /// applying the checker-recorded truthiness coercion (B-1563,
    /// `Adjust::Truthy`). A `bool`-typed condition records nothing and
    /// lowers exactly as before; the branch terminators stay strict-bool.
    fn lower_condition_operand(&mut self, condition: AstExprId) -> Lowered<Operand> {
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
        Ok(Operand::Copy(Place::Local(coerced)))
    }

    /// A predicate needs control flow, not a materialized logical value.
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
        let bb_then = self.builder.create_block();
        let bb_else = self.builder.create_block();
        let bb_join = self.builder.create_block();

        self.lower_condition(condition, bb_then, bb_else)?;

        self.builder.set_current_block(bb_then);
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

    /// MIR lowering for `if let PATTERN = SCRUTINEE { THEN } else { ELSE }`.
    ///
    /// Same shape as a two-arm match (`PATTERN => then, _ => else`), but we
    /// emit it inline rather than synthesizing a match. The pattern test
    /// jumps to the then-block on success (where we bind names from the
    /// pattern before lowering the body) and to the else-block on failure.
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

        let bb_then = self.builder.create_block();
        let bb_else = self.builder.create_block();
        let bb_join = self.builder.create_block();

        self.lower_pattern_test(scrutinee_local, pattern, bb_then, bb_else)?;

        // Then-branch: bind pattern locals, lower body, restore on exit.
        self.builder.set_current_block(bb_then);
        self.bind_pattern(
            scrutinee_local,
            pattern,
            DefinitionSite::PatternBinding(pattern),
        )?;
        self.lower_expr(then_branch, dest.clone())?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }

        // Else-branch: no bindings from the pattern, just lower the else
        // (or write Null if absent — same as plain `if` with no else).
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

    fn lower_object(
        &mut self,
        expr_id: AstExprId,
        fields: &[baml_compiler2_ast::ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
        dest: Place,
    ) -> Lowered<()> {
        let type_arg_templates = self.object_class_type_arg_templates(expr_id);
        // The literal constructs the declaration TIR resolved its type to,
        // whichever lane declares it; the class's LAYOUT (slot order, slot
        // count) and its wire spelling both come from that declaration. TIR
        // types every object literal — user-written or synthesized by the AST
        // lowering — so a literal with no class behind its type is a compiler
        // bug, never a source-order guess.
        let ty = self.expr_ty(expr_id)?;
        let RuntimeTy::Class(head, _) = &ty else {
            return Err(self.internal_error_here(&format!(
                "object literal typed `{}`, which is not a class",
                self.spelled(&ty)
            )));
        };
        let class = self.class_ref_of(head)?;
        // TIR admitted every written field against this declaration, so a
        // field the layout does not know is a compiler bug, never a value
        // silently dropped on the floor.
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
            // Lower fields in class-definition order, filling unspecified slots
            // with Null. Source order in the literal does not match definition
            // order, so a partial literal like `ScanOptions { absolute: true }`
            // would otherwise put `absolute` into whichever slot happens to be
            // first. TIR resolves every user-written class literal to its
            // declaration, so the layout is always known here.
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
            // Lower spread base(s) and explicit fields eagerly (in source
            // order), then assemble the aggregate respecting override semantics:
            // later source entries override earlier ones for the same class field.

            enum Entry {
                Spread(Local),
                Named(Name, Operand),
            }

            let field_count = layout::class_field_count(self.db, class);

            // Lower all spread expressions into locals.
            let spread_locals: Vec<(usize, Local)> = spreads
                .iter()
                .map(|s| {
                    let op = self.lower_to_operand(s.expr)?;
                    let ty = self.expr_ty(s.expr)?;
                    Ok((s.position, self.operand_to_local(op, ty)))
                })
                .collect::<Lowered<Vec<_>>>()?;

            // Lower all explicit field expressions into operands.
            // Named fields occupy source positions 0.. excluding spread positions.
            // Assign each named field its source position by counting up and
            // skipping positions occupied by spreads.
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

            // Build per-class-field operand array. Process all entries in source
            // position order; later entries overwrite earlier ones.
            // Merge all entries into a single sorted list by source position.
            let mut entries: Vec<(usize, Entry)> = Vec::new();
            for (pos, local) in &spread_locals {
                entries.push((*pos, Entry::Spread(*local)));
            }
            for (pos, name, op) in explicit_with_pos {
                entries.push((pos, Entry::Named(name, op)));
            }
            entries.sort_by_key(|(pos, _)| *pos);

            // Initialize all fields to null, then apply entries in order.
            let mut result: Vec<Operand> = (0..field_count)
                .map(|_| Operand::Constant(Constant::Null))
                .collect();

            for (_, entry) in &entries {
                match entry {
                    Entry::Spread(local) => {
                        // A spread fills every field from the base object.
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

    fn lower_member_access(
        &mut self,
        expr_id: AstExprId,
        base: AstExprId,
        field: &Name,
        dest: Place,
    ) -> Lowered<()> {
        self.lower_member_access_with_base(expr_id, base, field, dest, None)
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
            let base = match cached_base {
                Some(base) => base.clone(),
                None => self.lower_to_operand(base)?,
            };
            // A recursive alias is read through the tuple it names.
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
        // Check if TIR resolved this to a method or free function — if so, emit a function constant
        // (unbound) or MakeBoundMethod (bound). Field and Variant resolutions fall through to the
        // existing lowering paths below.
        if let Some(resolution) = self.tir_resolution(expr_id).cloned() {
            use crate::inference_provider::MemberResolution;
            match &resolution {
                MemberResolution::Method {
                    callee: callee @ (MethodCallee::Inherent(_) | MethodCallee::Concrete { .. }),
                    receiver: Receiver::Bound,
                } => {
                    // A `self`-less method has no receiver to bind: the base
                    // contributes only its STATIC type, whose class arguments
                    // fill the callee frame.
                    if !self.callee_takes_self(callee)? {
                        // TIR rejects a `self`-less method reached through a value,
                        // so this is unreachable in a compiling program.
                        return Err(self.internal_error(
                            "static method reached through a value receiver",
                            expr_id,
                        ));
                    }
                    // Bound method reference: lower receiver and emit MakeBoundMethod.
                    if resolution.callable(self.db).is_some() {
                        let receiver_op = match cached_base {
                            Some(base) => base.clone(),
                            None => self.lower_to_operand(base)?,
                        };
                        self.assign_bound_method_value(expr_id, dest, callee, receiver_op)?;
                        return Ok(());
                    }
                }
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(_),
                    receiver: Receiver::Unbound,
                }
                | MemberResolution::Free { .. } => {
                    // Unbound method or free function reference: the function
                    // value, carrying the instantiation the reference infers.
                    let item = resolution.callable(self.db);
                    if let Some(item) = item {
                        let value = self.function_item_value(expr_id, item)?;
                        self.builder.assign(dest, value);
                        return Ok(());
                    }
                }
                MemberResolution::Method {
                    callee: callee @ (MethodCallee::Virtual { .. } | MethodCallee::Concrete { .. }),
                    ..
                } => {
                    // A member-access base is a *value*: a `self`-taking method
                    // captures the receiver and binds its impl at runtime (the
                    // virtual-bound path below); a `self`-LESS one has no
                    // receiver to bind and resolves type-keyed on the base's
                    // static type.
                    if !self.callee_takes_self(callee)? {
                        // TIR rejects a `self`-less method reached through a value,
                        // so this is unreachable in a compiling program.
                        return Err(self.internal_error(
                            "static method reached through a value receiver",
                            expr_id,
                        ));
                    }
                }
                MemberResolution::Field { .. }
                | MemberResolution::Variant { .. }
                | MemberResolution::InterfaceVirtualField { .. } => {
                    // Fall through — handled by the existing field / enum-variant / interface
                    // virtual-field lowering below (a virtual field read on an existential).
                }
            }
        }

        // An interface method referenced as a *value* on a generic- or
        // interface-typed receiver (`let f = x.eq`): there is no single concrete
        // method to bind statically, so bind the receiver's impl method by its
        // runtime type at bind time — the value analogue of the virtual call. The
        // declaring interface is resolved *before* lowering the receiver so a
        // field access (no such method) falls through to the field path below
        // without evaluating the receiver expression twice.
        if let Some(view) = self.dispatch_target_for_member_access(expr_id, base, field)
            && self.mir_interface_declares_method(&view.0, field)
        {
            let recv_op = match cached_base {
                Some(base) => base.clone(),
                None => self.lower_to_operand(base)?,
            };
            let recv_local = self.checked_temp(self.receiver_ty(expr_id, base)?);
            self.assign_operand(Place::local(recv_local), recv_op);
            self.emit_virtual_bound_method(expr_id, recv_local, &view, field, dest)?;
            return Ok(());
        }

        // Check if TIR resolved this to an enum variant (e.g. baml.HttpMethod.Get via package path)
        if let Some(Tir2Ty::EnumVariant(qtn, variant)) =
            self.tir_expr_type(expr_id).cloned().as_ref()
        {
            let enum_ref = self.enum_ref_of(qtn)?;
            let index = self.enum_variant_index(enum_ref, variant)?;
            let enum_id = self.interner.intern_enum(enum_ref);
            self.assign_constant(
                dest,
                Constant::EnumVariant {
                    enum_ref: enum_id,
                    index,
                },
            );
            return Ok(());
        }

        // Regular field access. Under `x?.f` the base was narrowed past its
        // null test, to the type the checker recorded for it there.
        let base_ty = self.receiver_ty(expr_id, base)?;
        let base_op = match cached_base {
            Some(base) => base.clone(),
            None => self.lower_to_operand(base)?,
        };
        let field_str = field.to_string();
        let class_ty = base_ty.clone();

        // The field's slot in the receiver class's layout, if the receiver is a
        // class that declares it (an interface-typed receiver takes the
        // virtual road below).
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
            // TIR's own resolution first — it names the interface the access was
            // *checked* through, including the shared interface of a union receiver,
            // which no inspection of the receiver's type can recover.
            let handled_interface_field = if let Some(((tn, args, assoc), _index)) =
                self.tir_virtual_field_view(expr_id)
            {
                self.try_lower_interface_field_access(base_local, &tn, &args, &assoc, field, &dest)
            } else {
                // Fallback for receivers TIR recorded no virtual-field resolution
                // for. `field` selects among a bounded type variable's bound
                // conjunction, where the field may come from any conjunct.
                self.interface_receiver_for_field_access(base, field)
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
                // TIR resolves every accepted interface field access and
                // records the view; reaching here means the access was
                // rejected upstream. Fail as loudly as the class arm rather
                // than emit a dynamic map read on an instance.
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
            // TIR rejects `.member` on every other base (maps and `unknown`
            // included - those index with `[...]`), so reaching here means
            // TIR left the access unresolved without a diagnostic (B-1788).
            // A dynamic map read on such a base would compile and misbehave.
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

    /// The interface view a field access on `base` dispatches through when
    /// TIR recorded no virtual-field resolution for the access itself:
    /// the receiver-typed derivation (`interface_dispatch_target_for_expr_member`
    /// — a written qualifier, a `Self`/bound-conjunction receiver, a
    /// `default.<field>` root). There is no third rung: guessing a view from
    /// the receiver's ERASED runtime type was never faithful (it dropped the
    /// arguments the type carries) and, for a generic interface, fabricated
    /// the arity-0 reference `interface_instantiation` rejects. A receiver
    /// with no view here is an access TIR rejected; the caller fails loud.
    fn interface_receiver_for_field_access(
        &self,
        base: AstExprId,
        field: &Name,
    ) -> Option<InterfaceTypeView> {
        self.interface_dispatch_target_for_expr_member(base, field)
    }

    /// The interface view the ladder segment after `prefix_idx` reads
    /// `member` through. TIR's RECORDED resolution for that segment comes
    /// first — it names the interface the access was checked against,
    /// including a union prefix's shared interface, which no derivation from
    /// the prefix's type can recover — then the receiver-typed derivation
    /// off the prefix segment's (or root's) type. No erased-`RuntimeTy`
    /// guess: see [`Self::interface_receiver_for_field_access`].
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

    /// The class the path prefix ending at `prefix_idx` denotes, with its
    /// class arguments: the receiver the next segment's field slot is looked
    /// up on.
    ///
    /// The prefix's type has two sources, the ladder TIR recorded and the
    /// type the previous slot produced (`current_ty`). Both can name the
    /// class through an alias. A declared field type reaches them without the
    /// root unfold that [`Self::convert_tir_ty_for_runtime`] gives an
    /// expression's type, and the runtime type keeps an alias by name when
    /// its expansion reaches a recursive alias (`type JsonBox = Box<json>`,
    /// `type Tree = Box<Tree[]>`). The alias rungs come last, so a prefix
    /// that already names its class keeps the arguments it carries.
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

    /// The class `alias` names, or `None` when it names anything else.
    ///
    /// Normalization unfolds an alias once at the root, which exposes the
    /// class head of a recursive alias too (`type Tree = Box<Tree[]>` unfolds
    /// to `Box<Tree[]>`), so resolving it never visits an alias twice.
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

    /// Emit the element read for `base[index]` from already-lowered operands.
    /// Shared by `lower_index` and `lower_optional_index_access` so a
    /// side-effectful index expression is evaluated exactly once.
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

    /// `m[k]` read into a place or `m[k] = value` ([`IndexAccess`]), for a
    /// receiver `m` the checker accepted as a map or as anything else that is
    /// not a list, tuple or `uint8array`: a union, or a class implementing
    /// `baml.ops.Index`. Each member gets what a receiver of that member's
    /// type gets: a map, `baml.Map.index` / `baml.Map.set` over its `K` and
    /// `V`; a list or `uint8array`, its element place; a union, one arm per
    /// member, under the test a `match` arm on that member makes (the full
    /// type, since maps share a tag); anything else, a read is the dispatch
    /// of `baml.ops.Index.index` the checker resolved, which the dispatch
    /// rewrite names. Assignment has no interface (there is no `IndexMut`):
    /// on such a member it stays the parent's map store, `baml.Map.set` over
    /// the key's and the value's types, which fails at run time on a value
    /// that is not a map, as it did before. A store's result, the value it
    /// replaced, is dropped.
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

    /// [`Self::emit_map_call`] on `receiver`, declared `receiver_ty` (aliases
    /// unfolded, `null` excluded).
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
                // A literal key or value is passed as its primitive.
                let widened = |ty: Option<RuntimeTy>| match ty.map(Tir2Ty::from) {
                    Some(Tir2Ty::Literal(literal, _)) => {
                        Tir2Ty::from_primitive(baml_type::PrimitiveType::from_literal(&literal))
                    }
                    Some(other) => other,
                    None => Tir2Ty::Unknown,
                };
                match access {
                    // No interface writes through an index.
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
                        // The checker accepts the read when each of the
                        // key's members, widened as operator dispatch
                        // widens it, has its own `Index<member>` impl: one
                        // instantiation per distinct widened member, chosen
                        // by the key's run-time member.
                        let declared_key = crate::dispatch::operand_ty(
                            self.interner,
                            self.builder.declared(),
                            &key,
                        )
                        .unwrap_or(RuntimeTy::Unknown);
                        // A `never` receiver or key selects no impl (the
                        // checker types the read `never`): it is not reached.
                        if matches!(receiver_ty, RuntimeTy::Never)
                            || matches!(declared_key, RuntimeTy::Never)
                        {
                            self.builder.unreachable();
                            let dead = self.builder.create_block();
                            self.builder.set_current_block(dead);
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

    /// `dest = receiver[key]` as the dispatch of `baml.ops.Index<idx>.index`,
    /// which the dispatch rewrite names.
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

    /// `baml.Map.index(args..)` read into its place, or
    /// `baml.Map.set(args.., value)` for a store; `args` start with `K` and
    /// `V`, and `value_ty` is that `V`. A read into a place that is not a
    /// local goes through a temporary declared `V`; a store's result, the
    /// value it replaced, is dropped into a temporary declared `V?`.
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
                let result_ty = crate::ir::decl_union_of(self.db, [value_ty, RuntimeTy::Null]);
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

    /// `baml.Array.<method>(args)` on `list`: a native list operation as an
    /// ordinary call over the list's element type, its result in `dest`.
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

    /// A list literal from its first spread on: `[a, b, ...xs, c, ...ys]`
    /// with `leading` holding the already-lowered `a, b`.
    ///
    /// The literal is one fresh list, created with the literal's own element
    /// type before the first spread operand is evaluated, and every later
    /// element is appended to it in source order as soon as it has been
    /// evaluated: a plain element with `push`, a spread with one in-place
    /// `splice` at the end, which reads the operand once and copies its
    /// element references. So the operand is evaluated exactly once, its
    /// contents are read at the spread's own position (an element evaluated
    /// later cannot change what was copied), it is never written, and the
    /// result never aliases it. Both are ordinary calls of the stdlib's
    /// native list methods, so every MIR consumer already handles them.
    ///
    /// The operand's static type is not inspected here: the checker
    /// accepted it as a list (aliases included), and `splice` takes the
    /// value as it is.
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
                    // `list.splice(list.length(), 0, source)`: insert at the
                    // end, remove nothing. `start == length()` is always in
                    // range, so the call's declared `InvalidArgument` cannot
                    // be raised.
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
    fn emit_map_spread(&mut self, map: &Place, source: Local) -> Lowered<()> {
        // `_entries` is called over the operand's own `K` and `V`.
        let source_ty = self
            .unfold_index_receiver(&self.local_decl_ty(source), &mut Vec::new())
            .strip_null();
        let (key, value) = match source_ty {
            RuntimeTy::Map { key, value } => (key, value),
            // An operand that never produces a value: nothing follows it.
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
        // The entry count. It is the snapshot's own length, which nothing
        // else can reach, never `source`'s.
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

    /// If the expression is a simple local variable reference (single-segment path
    /// resolving to a known local), return its Local directly without allocating
    /// a temp or emitting a copy.
    fn try_resolve_to_local(&self, expr_id: AstExprId) -> Option<Local> {
        let expr = &self.body.exprs[expr_id];
        if let AstExpr::Path(segments) = expr {
            if segments.len() == 1 {
                if let Some(local) = self.local_for_path(expr_id, &segments[0])
                    // A captured local holds a cell pointer, not the value;
                    // the caller copies the value through the cell instead.
                    && !self.builder.local_decl(local).is_captured
                {
                    return Some(local);
                }
            }
        }
        None
    }

    /// The local that holds the value `scrutinee` is: its own, where it
    /// names one.
    fn scrutinee_local(&mut self, scrutinee: AstExprId) -> Lowered<Local> {
        if let Some(local) = self.try_resolve_to_local(scrutinee) {
            return Ok(local);
        }
        let value = self.lower_to_operand(scrutinee)?;
        let ty = self.expr_ty(scrutinee)?;
        Ok(self.operand_to_local(value, ty))
    }

    /// What `place` holds now, in a local nothing else writes. The object an
    /// assignment stores in is the one its target names before the right side
    /// runs, which may assign the variable or field that held it.
    fn copied_out(&mut self, place: Place, ty: RuntimeTy) -> Local {
        let local = self.checked_temp(ty);
        self.assign_operand(Place::local(local), Operand::Copy(place));
        local
    }

    /// Convert an operand to a local, materializing a temp if necessary.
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

    /// BEP-044: emit a type-tag switch over the implementor set when calling
    /// a method on an interface-typed receiver. Each arm invokes the
    /// concrete implementor's `<class>.<method>` as a static call.
    ///
    /// Returns `true` when dispatch was emitted. Returns `false` (without
    /// touching the builder) when the receiver isn't interface-typed or no
    /// implementors are registered — the regular call lowering then runs.
    fn try_lower_interface_dispatch(
        &mut self,
        expr_id: AstExprId,
        callee: AstExprId,
        base: AstExprId,
        method: &Name,
        args: &[AstExprId],
        dest: &Place,
    ) -> Lowered<bool> {
        // Same view the field form uses, so `x?.m()` dispatches on the non-null
        // receiver instead of declining on the `T | null` union and falling
        // through to a bound-method value.
        let Some(view) = self.dispatch_target_for_member_access(callee, base, method) else {
            return Ok(false);
        };
        // A `self`-less interface method cannot dispatch on a receiver — the
        // callee has no slot for it. An in-body impl's static resolves through
        // the class road instead (receiver evaluated and discarded, matching
        // inherent statics); TIR rejects the shapes with no static road. Asked
        // of the RECEIVER's interface, before the closure walk below narrows to
        // the declaring one.
        if self
            .interface_ref_of_type_name(&view.0)
            .and_then(|interface| self.interface_method_shape(interface, method))
            .is_some_and(|shape| !shape.takes_self)
        {
            return Ok(false);
        }
        // The shared call funnel devirtualizes a closed structural witness.
        // Otherwise the VM resolves the impl from the runtime concrete type.
        // `dispatch_view_for_call` supplies the declaring interface, or
        // declines this road for a field.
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

    /// `dest = func(args)`, a direct call with `ntypeargs` leading type
    /// arguments, and a trailing trace attachment when `has_trace`. `layout`
    /// describes the value arguments; `None` when they are already `func`'s
    /// own.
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
        let call_dest = if matches!(dest, Place::Local(_)) {
            dest.clone()
        } else {
            Place::local(self.checked_temp(result_ty))
        };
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
        if call_dest != dest {
            self.assign_operand(dest, Operand::Copy(call_dest));
        }
        Ok(())
    }

    /// The call terminator for `call_dest = callee(args)`, continuing at
    /// `target`. `args` are `ntypeargs` type arguments, the value arguments
    /// in `layout` (the slots the site was checked against; `None` when the
    /// compiler made the call in the callee's own slots), then the trace
    /// attachment when `has_trace`. A function constant is called directly,
    /// its value arguments padded to its own layout; anything else, a
    /// function with its type arguments baked in included, is a call through
    /// a value, which needs the site's layout (the optimizer makes a known
    /// one direct, `call_known_functions`).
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
        // A value carries its complete frame: a type argument here could only
        // be stranded.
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

    /// The type of the receiver `base` of the member access `access`, as the
    /// method sees it. Under `x?.m`, the null case left before the member was
    /// reached, so it is the type the checker recorded for `x` past its null
    /// test; otherwise `base`'s checked type.
    fn receiver_ty(&self, access: AstExprId, base: AstExprId) -> Lowered<RuntimeTy> {
        match &self.body.exprs[access] {
            AstExpr::OptionalMemberAccess { .. } => self.present_ty(access),
            _ => self.expr_ty(base),
        }
    }

    /// The receiver of the member access `access` on `base`, as the method
    /// sees it ([`Self::receiver_ty`]): under `x?.m`, `operand` narrowed into a
    /// local of that type; any other receiver is `operand` itself.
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

    /// Emit an interface call through [`Terminator::VirtualCall`]; the dispatch
    /// rewrite (`crate::dispatch`) names the function wherever the receiver's
    /// type decides it. The receiver is the first value argument. Always
    /// returns `true`: the type checker has proved the receiver implements the
    /// interface.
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

    /// Emit an open-world [`Terminator::VirtualCall`] over lowered value
    /// operands: `value_ops` in the method's declared parameter order, of
    /// which `value_ops[self_arg]` is the one the VM derives `Self` from.
    /// The method's own type arguments are lowered here, off the interface
    /// that DECLARES the method.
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
        // `x.to_string()` on a primitive, like `string.from(x)` (see
        // `PrimitiveRendering`): no package can override how a primitive
        // renders (E0139), so there is nothing to dispatch on. A string is
        // itself; anything else is formatted.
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
                    let func_ref = self.lang_function(
                        baml_base::LangPackage::Baml,
                        &[],
                        "_to_string_primitive",
                    );
                    let func_id = self.interner.intern_func(func_ref);
                    let formatter = Operand::Constant(Constant::Function(func_id));
                    let target = self.builder.create_block();
                    if matches!(dest, Place::Local(_)) {
                        self.builder
                            .call(formatter, value_ops, dest.clone(), target);
                        self.builder.set_current_block(target);
                    } else {
                        let tmp = self.temp(RuntimeTy::String);
                        self.builder
                            .call(formatter, value_ops, Place::local(tmp), target);
                        self.builder.set_current_block(target);
                        self.assign_operand(dest.clone(), Operand::Copy(Place::local(tmp)));
                    }
                }
            }
            return Ok(true);
        }
        // The method's OWN generic count, read off the interface that DECLARES
        // it: the view may be a sub-interface whose `requires` ancestor
        // declares the method (that is what `dispatch_target_for_concrete`
        // returns), so the closure is walked. A view that declares the method
        // nowhere is an internal inconsistency — the dispatch was resolved
        // through this very interface.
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
        let type_arg_ops = self.lower_call_type_args(expr_id, true, None);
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
        // Non-generic interfaces (`Equals`/`Compare`) carry empty args/assoc; a
        // parameterized interface bakes its arguments into the template. The
        // template reaches the VM through `LoadType` — which substitutes the
        // caller's frame type args — so an interface arg that is an enclosing
        // generic (`Lorem<T>` inside a generic fn) lowers to its `TypeArgRef`
        // slot and arrives at the resolver realized, disambiguating a type
        // implementing the same interface at several instantiations.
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

    /// Emit the `VirtualCall` terminator itself, given operands that are already
    /// lowered. Shared by the method-call funnel ([`Self::emit_virtual_call`],
    /// which builds its operands from an AST call) and by operator lowering,
    /// which has no call expression to read arguments from.
    ///
    /// `args` must be laid out as `[method_type_args… ++ value_args…]` with
    /// exactly `ntypeargs` leading type args, mirroring `Call`, the value args
    /// in the method's declared parameter order, and `argument_layout`
    /// describes the value part when the site was checked against a signature
    /// (`None` for operator lowering, whose operands are the interface's own
    /// slots). **The dispatch argument is `args[ntypeargs + self_arg]`** — the
    /// VM reads its runtime concrete type as `Self` and resolves the impl off
    /// that, so passing the operands in the wrong order silently dispatches on
    /// the wrong value. `Self` is taken from the value, not the operand form,
    /// so the dispatch argument may be any `Operand` (`emit_virtual_call`
    /// always passes a local; operator lowering may pass a constant, as in
    /// `true < false`).
    ///
    /// The call splits the block — the resolved impl may be user bytecode — so
    /// lowering resumes in a fresh one. `VirtualCall`'s destination must be a
    /// `Place::Local`; a projection (field/index) or capture is dispatched into
    /// a `result_ty`-typed temp and assigned through in the resume block,
    /// mirroring how `lower_call`/`lower_await` normalize their destinations.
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
        let (call_dest, projection_dest) = match dest {
            Place::Local(_) => (dest, None),
            projection => {
                let tmp = self.checked_temp(result_ty);
                (Place::local(tmp), Some(projection))
            }
        };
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
        if let Some(projection) = projection_dest {
            self.assign_operand(projection, Operand::Copy(call_dest));
        }
        Ok(())
    }

    /// Emit an [`Rvalue::MakeVirtualBoundMethod`] binding `method` of the interface
    /// `view` on `recv_local` — the value analogue of [`Self::emit_virtual_call`].
    /// The declaring-interface narrowing and the runtime-converted interface
    /// template mirror the call form; the VM resolves the receiver's impl at bind
    /// time and produces a `BoundMethod` carrying the impl's realized frame.
    ///
    /// The method's own generics the reference infers (`let f: (int) -> int
    /// = x.pick`) append to that frame exactly as the written `x.pick<int>`
    /// does.
    fn emit_virtual_bound_method(
        &mut self,
        expr_id: AstExprId,
        recv_local: Local,
        view: &InterfaceTypeView,
        method: &Name,
        dest: Place,
    ) -> Lowered<()> {
        let (decl_tn, decl_args, decl_assoc) = self.interface_view_declaring_method(view, method);
        // Route through `tir2_to_template` like the call form: an interface arg
        // that is an enclosing generic lowers to its `TypeArgRef` frame slot and
        // arrives at the bind-time resolver realized.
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
            // A written specialization (`x.map<int>`) reaches MIR as a
            // generic-apply over the produced value, and an inferred one is
            // appended below the same way, so the bind itself carries none.
            type_args: Vec::new(),
        };
        // The callable the reference names only sizes the own generics it
        // carries; the impl is resolved from the receiver at bind time.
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

    /// Lower a receiver path, excluding its method or field, to a local.
    /// Locals are reused; captures and field chains are materialized into temps.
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

    /// The frame shape of an interface's method, wherever the interface is
    /// declared: whether it takes a `self` receiver, and how its generic
    /// frame `[Self] ++ interface generics ++ own generics` divides
    /// (associated types are not slots). `None` when the interface declares
    /// no such method.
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
                // The frame is `[Self] ++ interface generics ++ own generics`;
                // only the last group is the function's own declaration, the
                // rest is the interface's shape. Associated types are not
                // frame slots — body and signature references to them are
                // `Self.X` projection templates over slot 0, reduced through
                // the receiver's impl rule at realization.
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

    /// Read `field` through an interface view whose receiver's concrete type is not
    /// known statically, as an open-world [`Rvalue::VirtualFieldAccess`].
    ///
    /// Returns `false` only when no interface in the view's `requires` closure
    /// declares `field` — a resolution failure the caller falls through on. It never
    /// enumerates implementors: an interface's implementor set is open, and with
    /// generic impls unbounded, so no compile-time candidate list could be complete.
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

    /// What a virtual access to `field` through `view` puts on the wire: `view` narrowed
    /// to the interface that *declares* `field`, lowered to the constraint template the
    /// instruction carries, paired with the field's index in that interface.
    ///
    /// `None` when no interface in the view's `requires` closure declares `field`. This
    /// is the only fallible step in a virtual field access, which is why both the read
    /// and the write path funnel through it — the write path calls it before lowering
    /// any operand so its fall-through stays side-effect-free.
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

    /// Emit the open-world read of `field` off `recv_local` through `iface`.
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

    /// The interface view an assignment *target* `recv.field` resolves through, when
    /// the field is served by an interface rather than a slot on the receiver's own
    /// class.
    ///
    /// TIR records a resolution for field *reads*; an assignment target does not go
    /// through that path, so this falls back to deriving the view from the
    /// receiver's type — the same derivation the read path uses when TIR has nothing
    /// recorded. `None` means the target is an ordinary place and the caller should
    /// lower it as one.
    fn virtual_field_assign_view(
        &mut self,
        target: AstExprId,
        base: AstExprId,
        field: &Name,
    ) -> Option<InterfaceTypeView> {
        if let Some((view, _index)) = self.tir_virtual_field_view(target) {
            return Some(view);
        }
        self.interface_receiver_for_field_access(base, field)
    }

    /// The [`VirtualFieldTarget`] an assignment target denotes when it is an
    /// interface-field access, for either spelling: `a.b` reaches MIR as a
    /// multi-segment `Path` when its root is a local, and as a `MemberAccess` when the
    /// base is a general expression. `None` for an ordinary place.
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
            AstExpr::MemberAccess { base, member } => {
                let (base, field) = (*base, member.clone());
                let Some(view) = self.virtual_field_assign_view(target, base, &field) else {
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

    /// Lower `recv.field = value` where `recv.field` is an interface field, as a
    /// [`StatementKind::VirtualFieldStore`]. Returns `false` when the target is not
    /// a virtual interface-field access, leaving the ordinary `Place` path to it.
    ///
    /// This has to bypass `lower_lvalue` entirely: the destination slot depends on
    /// the receiver's impl, so there is no `Place` to build. Before this existed the
    /// target fell through to a dynamic map-key store and the VM rejected it with
    /// `expected Map, got Instance`.
    fn try_lower_virtual_field_assign(
        &mut self,
        target: AstExprId,
        value: AstExprId,
    ) -> Lowered<bool> {
        let Some(field_target) = self.virtual_field_assign_target(target)? else {
            return Ok(false);
        };
        // Take the value as an operand rather than parking it in a temp: a temp
        // defined here is a single-use local the emitter may classify as inlinable
        // and drop the store for, while this statement still emits a plain load of
        // it — reading an uninitialized slot.
        let value_op = self.lower_to_operand(value)?;
        self.emit_interface_field_store(&field_target, value_op);
        Ok(true)
    }

    /// `recv.field op= value` on an interface field: read through the virtual
    /// access, apply the operator, then write back through the virtual store.
    /// A `Place`-based read-modify-write is unavailable for the same reason as
    /// [`Self::try_lower_virtual_field_assign`].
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
        // Apply the operator to the temp through the ordinary path, so union
        // operator drivers and overload dispatch behave exactly as they do for a
        // class field; only the read and the write-back are virtual.
        self.emit_assign_op(Place::local(current), target, op, value)?;
        self.emit_interface_field_store(&field_target, Operand::Copy(Place::Local(current)));
        Ok(true)
    }

    /// Write `value` to `field` through an interface view — the store counterpart of
    /// [`Self::emit_virtual_field_access`].
    ///
    /// Infallible, like `emit_virtual_call`: the wire interface and field index were
    /// resolved by [`Self::virtual_field_assign_target`] before any operand was
    /// lowered, so nothing is left to fail on and there is no fall-through to leave
    /// half-emitted.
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

    /// Reduce every determinable associated-type projection in `ty` to a fixpoint, via the
    /// canonical `normalize` (the checker's own reduction — no parallel resolver).
    fn resolve_ty_projections(&self, ty: &Tir2Ty) -> Tir2Ty {
        baml_type::normalize::normalize(ty, &self.hir_facts())
    }

    /// The `hir_ty` facts oracle over this context's carried bounds - the
    /// ONE alias/projection/subtype authority (aliases resolve through
    /// definitions directly; no precomputed map).
    fn hir_facts(&self) -> baml_compiler2_hir_ty::facts::Facts<'db> {
        baml_compiler2_hir_ty::facts::Facts::with_bounds(self.db, self.generic_param_bounds.clone())
    }

    /// The declared bounds of an *unreduced* (symbolic-base) projection
    /// `(base as I).member` — interface `I`'s `type member extends J & K`, realized.
    ///
    /// A conjunction, like a generic parameter's: empty for a non-projection, an
    /// unqualified projection, or an unbounded associated type.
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
        // The root view is the request itself, verbatim; only the
        // `requires` EXPANSION goes through hir_ty's realized closure (its
        // plain entry — interning and the closed exit live at that
        // boundary).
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
                // A required interface's pins realize as PROJECTIONS on
                // the subject (`(subject as Iterator).Error`); the
                // oracle reduces them here - runtime dispatch types
                // carry the reduced members, exactly as TIR's eager
                // substitution emitted them.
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
        // `target` and the block's `associated_type_bindings` index the impl
        // block's own arena (`target_store`); the interface's associated-type
        // defaults index the interface's.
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
                    // Associated types are not frame params: a sibling
                    // reference in a binding value or default is a `Self.X`
                    // projection, left symbolic here and reduced through the
                    // impl's rule bindings at realization.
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

    /// BEP-044: when the enclosing function is the override declared
    /// inside an `implements I { ... }` block, return `I`'s target type
    /// expression. `None` for free functions, top-level class methods,
    /// and interface default-method bodies.
    fn implements_block_iface_target(
        &self,
    ) -> Option<&'db baml_compiler2_hir::item_data::MethodInterfaceTarget> {
        let func_loc = self.func_loc?;
        baml_compiler2_hir::item_data::method_interface_target(self.db, func_loc).as_ref()
    }

    /// The enclosing implements-block's subject type — what `Self` denotes in
    /// this impl method's body, off the uniform
    /// [`impl_self_ty`](baml_compiler2_hir_ty::lower::impl_self_ty) surface
    /// (the in-body-vs-free distinction is HIR's business, not MIR's).
    /// `None` when the enclosing function is not an impl method.
    fn implements_subject_tir_ty(&self) -> Option<Tir2Ty> {
        use baml_compiler2_hir::item_data::{MethodOwner, method_owner};
        let fl = self.func_loc?;
        match method_owner(self.db, fl)? {
            MethodOwner::Impl(impl_loc) => Some(baml_compiler2_hir_ty::lower::impl_self_ty(
                self.db, impl_loc,
            )),
            // A class-owned method has no enclosing implements block —
            // impl-block methods are Impl-owned — and interface default
            // methods have no implements-block target either
            // (`method_interface_target` is `None` for them).
            MethodOwner::Class(_) | MethodOwner::Interface(_) => None,
        }
    }

    /// What a *body-position* `Self` denotes in the function being lowered —
    /// the rigid `Self` type variable for an interface-owned body (carried at
    /// frame slot 0), or the enclosing implements-block's subject, statically
    /// substituted. Mirrors TIR's `body_self_ty` (`inference.rs`), so MIR's
    /// re-lowering of written body type expressions (explicit type args,
    /// pattern annotations) resolves `Self` to the same type TIR checked.
    /// `None` for plain class methods and free functions, where a body
    /// `Self` is an unresolved name TIR already diagnosed.
    fn body_self_tir_ty(&self) -> Option<Tir2Ty> {
        use baml_compiler2_hir::item_data::{MethodOwner, method_interface_target, method_owner};
        let fl = self.func_loc?;
        match method_owner(self.db, fl)? {
            MethodOwner::Interface(iface_loc) => {
                let self_param = baml_compiler2_hir_ty::lower::interface_frame(self.db, iface_loc)
                    .into_iter()
                    .next()
                    .expect("interface frame starts with Self");
                Some(Tir2Ty::TypeVar(self_param))
            }
            MethodOwner::Class(_) => {
                debug_assert!(
                    method_interface_target(self.db, fl).is_none(),
                    "interface targets are recorded on impl-block methods, which are Impl-owned"
                );
                None
            }
            MethodOwner::Impl(_) => self.implements_subject_tir_ty(),
        }
    }
}

// ─── Statement lowering ───────────────────────────────────────────────────────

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
                // The slot is reserved before the operand is lowered: the
                // layout must already contain this binding for `T` to be
                // addressable by the bound checks and right after the
                // statement.
                self.scoped_type_binding_params
                    .push(binding.parameter.clone());
                // A bounded binding's members dispatch through its bounds as a
                // declared generic parameter's do. The parameter is unique to
                // this statement, so its entry outlives the block harmlessly
                // (a lambda written in the block is lowered after it closes).
                if !binding.bounds.is_empty() {
                    self.generic_param_bounds
                        .insert(binding.parameter.clone(), binding.bounds.clone());
                }
                self.emit_scoped_type_binding(&binding, else_branch)?;
            }

            // `let PATTERN = init else { … };` — refutable binding lowered
            // as a two-way pattern test. On match: bind into the current
            // scope (locals survive past the statement); on miss: lower the
            // else expression (guaranteed `RuntimeTy::Never` by TIR, so no
            // successor edge is needed). Handled before the structural
            // arms below because a refutable destructure ends up here too.
            AstStmt::Let {
                pattern,
                initializer,
                else_branch: Some(else_expr),
                ..
            } => {
                // Materialize the scrutinee into a local once. The
                // scrutinee carries the BROAD initializer type (e.g.
                // `int | string`), not the pattern's narrowed match type —
                // narrowing only kicks in on the match arm, after the
                // refutable test.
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

                // Fail path: lower the else expression. TIR enforced that
                // the else has type `!`, so this block has no successor and
                // we don't emit a join edge. Use a throwaway temp as dest
                // because diverging expressions don't write through it.
                self.builder.set_current_block(bb_fail);
                let else_ty = self.expr_ty(else_expr)?;
                let else_dest = self.checked_temp(else_ty);
                self.lower_expr(else_expr, Place::local(else_dest))?;
                // The checker requires the `else` to diverge, but a diverging
                // expression need not end its block with a terminator (a
                // call typed `never` returns to a successor), so terminate
                // it with an unreachable to keep the CFG valid.
                if !self.builder.is_current_terminated() {
                    self.builder.unreachable();
                }

                // Match path: bind pattern names into the enclosing scope.
                // No saved/restored locals — these flow forward like a
                // plain `let`.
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
                // Extract binding names from pattern. A simple `let x` has
                // one name; a chain `let x: let y: let z` has three. The
                // first name owns the declared slot (the init writes into
                // it directly); remaining names alias via copy-assignment.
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
                    // A nameless pattern still evaluates its initializer,
                    // into a temporary of the initializer's type.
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

                // Additional chain-link bindings get their own locals that
                // copy from the first. `let x: let y` ⇒ y = x at runtime.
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

                // A C-style header binding is per-iteration: the closures one
                // iteration makes keep that iteration's value while the step
                // advances the next one's (JS/Go). The header `let` ran once,
                // before the loop; each captured binding it declared is
                // re-celled, carrying its value, at the top of the step — the
                // `continue` target too, so a skipped tail still gets its own
                // cell.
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
                    // No step block: re-cell ahead of the test instead, at the
                    // cost of one unused cell before the first test.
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

            // `while let PATTERN = SCRUTINEE { BODY }` — a loop header that
            // re-evaluates the scrutinee and re-tests the refutable pattern each
            // iteration. A structural cross of `AstStmt::While` (loop scaffold +
            // LoopContext + back-edge) and `lower_if_let` (refutable
            // `lower_pattern_test` + scoped fresh-cell binding). On match: bind
            // + run body + jump back to the header. On miss: exit the loop.
            AstStmt::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                let bb_header = self.builder.create_block();
                let bb_body = self.builder.create_block();
                let bb_exit = self.builder.create_block();

                // `continue` re-enters the header (re-evaluates scrutinee +
                // re-tests the pattern); `break` jumps to the exit. Save/swap/
                // restore loop_context so nested loops work — mirrors While.
                let prev_loop = self.loop_context.take();
                self.loop_context = Some(LoopContext {
                    break_target: bb_exit,
                    continue_target: bb_header,
                    defer_depth: self.defer_stack.len(),
                });

                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_header);
                }

                // Header: resolve the scrutinee to a local, then run the
                // refutable test (match -> body, miss -> exit). For a bare-path
                // scrutinee this resolves to its OWN local, so a body that
                // mutates that local is observed when the header re-tests it on
                // the next pass (re-evaluation without a copy); other expressions
                // are re-lowered into a fresh local each pass. Mirrors
                // `lower_if_let`'s scrutinee handling exactly.
                self.builder.set_current_block(bb_header);
                let scrutinee_local = self.scrutinee_local(scrutinee)?;
                self.lower_pattern_test(scrutinee_local, pattern, bb_body, bb_exit)?;

                // Body: bind pattern locals (declared per pass, so a captured
                // binding gives each pass's closures their own cell), lower
                // the body (result discarded), then jump back to the header.
                self.builder.set_current_block(bb_body);
                self.bind_pattern(scrutinee_local, pattern, DefinitionSite::Statement(stmt_id))?;
                let body_temp = self.checked_temp(self.expr_ty(body)?);
                self.lower_expr(body, Place::local(body_temp))?;
                if !self.builder.is_current_terminated() {
                    self.builder.goto(bb_header);
                }

                // Exit.
                self.loop_context = prev_loop;
                self.builder.set_current_block(bb_exit);
            }

            // For loops use the Iterable interface: evaluate the collection,
            // call iter(), then repeatedly call next() until Done.
            AstStmt::For {
                binding,
                collection,
                body,
            } => {
                let coll_tir_ty = self.tir_expr_type(collection).cloned();
                if matches!(coll_tir_ty, Some(Tir2Ty::Never)) {
                    return self.lower_dead_for_loop(stmt_id, binding, collection, body);
                }
                let iterable_view = coll_tir_ty
                    .as_ref()
                    .and_then(|ty| self.iterable_view_for_tir_ty(ty));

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
                let ret = Local(0); // _0 is always the return place
                match expr {
                    Some(e) => self.lower_expr(e, Place::local(ret))?,
                    // A bare `return` in a void function returns null; see
                    // `AstExpr::Return`.
                    None => self.assign_constant(Place::local(ret), Constant::Null),
                }
                // Run all pending defers (LIFO).
                self.replay_defers_to_depth(0)?;
                self.builder.goto(self.exit_block);
                // Create a dead successor block for the builder cursor
                // (subsequent statements in the same block-list are dead code)
                let dead = self.builder.create_block();
                self.builder.set_current_block(dead);
                // Dead block is unterminated — subsequent stmts are lowered as
                // dead code (matching AstStmt::Throw behavior at lower.rs:1653-1658).
                // Phase 1 eliminates unreachable blocks.
            }

            AstStmt::Throw { value } => {
                let val_op = self.lower_throw_operand(value)?;
                // Defers run via the block's unwind landing pads: the throw's PC is inside the
                // enclosing defer region(s), so the exception table routes it to
                // the innermost defer pad (BEP-042 Stage 2). We do NOT inline-
                // replay here — that would double-run the defers.
                self.emit_throw(val_op);
                let dead = self.builder.create_block();
                self.builder.set_current_block(dead);
            }

            AstStmt::Break => {
                if let Some(ref loop_ctx) = self.loop_context {
                    let target = loop_ctx.break_target;
                    let defer_depth = loop_ctx.defer_depth;
                    // Run defers declared in the loop body.
                    self.replay_defers_to_depth(defer_depth)?;
                    self.builder.goto(target);
                }
                let dead = self.builder.create_block();
                self.builder.set_current_block(dead);
            }

            AstStmt::Continue => {
                if let Some(ref loop_ctx) = self.loop_context {
                    let target = loop_ctx.continue_target;
                    let defer_depth = loop_ctx.defer_depth;
                    // Run defers declared in the loop body.
                    self.replay_defers_to_depth(defer_depth)?;
                    self.builder.goto(target);
                }
                let dead = self.builder.create_block();
                self.builder.set_current_block(dead);
            }

            AstStmt::Defer { .. } => {
                // A defer is armed by `lower_scoped_block`, which intercepts
                // it before this dispatch to open its landing-pad region; the
                // only other statement lowered here is a C-style `for` step,
                // which the parser never produces as a `defer`.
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
                    // Handled: the destination slot is only known once the
                    // receiver's impl is resolved, so there is no `Place` to
                    // assign through.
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
                    // Handled — see `AstStmt::Assign`.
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
                self.builder.unreachable();
                let dead = self.builder.create_block();
                self.builder.set_current_block(dead);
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
                // Multi-segment path lvalue: `a.b` or `a.b.c`.
                // Chain field projections from the root local or capture.
                // The root is read, not written: a store lands in the object
                // it holds, read at the type of this access.
                let (mut current_place, mut current_ty) = if let Some(place) = self
                    .place_for_path(expr_id, &segments[0])
                    .map(|root| self.root_at_read_type(expr_id, root))
                {
                    let ty = match place {
                        Place::Local(local) | Place::Deref(CellId::Local(local)) => {
                            self.local_decl_ty(local)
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
                    (place, ty)
                } else if let Some(root_local) = self.load_top_level_let_root(expr_id)? {
                    // `g.f = v` on a global: the binding is immutable
                    // (the checker refuses `g = v`), but what it holds is
                    // an ordinary heap object. Load the global's value and
                    // store through it, so the write lands in the shared
                    // object every reader sees.
                    let ty = self.local_decl_ty(root_local);
                    (Place::Local(root_local), ty)
                } else if self.is_default_receiver_root(expr_id, segments)
                    && let Some(self_local) = self.self_local()
                {
                    // `default.<field>.<nested> = v` inside an interface default method.
                    let place = self.value_place(self_local);
                    let ty = self
                        .path_root_ty(expr_id)
                        .unwrap_or_else(|| self.local_decl_ty(self_local));
                    (place, ty)
                } else {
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
                                // A prefix of the target is read, not written.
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
                    // A non-final prefix segment of an assignment target is read, not
                    // written (e.g. `self.output.x = 5` inside an interface default
                    // method where `self` is `TypeVar(Self)` bounded by an interface
                    // declaring field `output`). Project through virtual field access
                    // into a temporary local, matching `lower_multi_segment_path_as_field_chain`.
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
                        let base_local = match current_place.clone() {
                            Place::Local(local) => local,
                            place => {
                                let local = self.checked_temp(current_ty.clone());
                                self.assign_operand(Place::local(local), Operand::Copy(place));
                                local
                            }
                        };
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
                    // TIR rejects `.seg` assignment on every non-class base;
                    // see `lower_member_access`.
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
                // TIR rejects `.member` assignment on every other base; see
                // `lower_member_access`.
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

                // Evaluate base once into a temp local
                let base_op = self.lower_to_operand(base_id)?;
                let base_ty = self.expr_ty(base_id)?;
                let base_local = self.operand_to_local(base_op, base_ty);
                let present_ty = self.present_ty(expr_id)?;

                let bb_continue = self.builder.create_block();
                let bb_null = *self.chain_null_exits.last().ok_or_else(|| {
                    self.internal_error(
                        "an optional member access in assignment position outside an optional \
                         chain",
                        expr_id,
                    )
                })?;
                self.emit_null_test(base_local, bb_null, bb_continue);

                self.builder.set_current_block(bb_continue);

                // Project the member from the base narrowed past its null
                // test — no second evaluation.
                let base_place = self.value_at(Place::local(base_local), present_ty.clone());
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
                // Dynamic map access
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

                // Evaluate base once into a temp local
                let base_op = self.lower_to_operand(base_id)?;
                let base_ty = self.expr_ty(base_id)?;
                let base_local = self.operand_to_local(base_op, base_ty);
                let present_ty = self.present_ty(expr_id)?;

                let bb_continue = self.builder.create_block();
                let bb_null = *self.chain_null_exits.last().ok_or_else(|| {
                    self.internal_error(
                        "an optional index in assignment position outside an optional chain",
                        expr_id,
                    )
                })?;
                self.emit_null_test(base_local, bb_null, bb_continue);

                self.builder.set_current_block(bb_continue);

                // Project the index from the base narrowed past its null test.
                let present = self.value_at(Place::local(base_local), present_ty.clone());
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
                // A projection assignment may use an arbitrary expression as
                // its base (`store.require().info.title = ...`). Materialize
                // that base exactly once before projecting through it.
                self.lower_expr(expr_id, Place::Local(temp))?;
                Ok(Place::Local(temp))
            }
        }
    }
}

// ─── Match lowering ───────────────────────────────────────────────────────────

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
        // Every arm asks about the value the match began with, which a guard
        // can replace in the variable it was read from.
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

        // Collect arms from arena
        let arms: Vec<baml_compiler2_ast::MatchArm> = arm_ids
            .iter()
            .map(|&id| self.body.match_arms[id].clone())
            .collect();

        // Try switch optimization: if all non-wildcard arms have compatible patterns
        // (int literal, enum variant, or type tag) with no guards, emit a Switch.
        let switch_arms: Vec<(AstPatId, AstExprId, Option<AstExprId>)> = arms
            .iter()
            .map(|arm| (arm.pattern, arm.body, arm.guard))
            .collect();

        // Expose the scrutinee's static type to each arm's container type test so
        // it can decide whether a coarse `LIST`/`MAP` tag suffices; restore the
        // enclosing match's scrutinee (if any) once the arms are lowered.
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
            None,
        )?;
        if !switched {
            // Whether any non-final arm's emitted test can reject a value the
            // static exhaustiveness proof counted as matched (a typevar
            // template test meeting a callable with no reconstructible type —
            // see `pattern_test_can_reject_covered_values`). If so, the final
            // arm's test must be emitted (with a throw on fall-through)
            // instead of skipped: a wrongly-rejected value falling into an
            // untested final arm would silently bind at the wrong type,
            // while the throw fails loud. The same goes for an arm that tests
            // a part: `[_, ..]` and `[]` together take every list, but neither
            // test failing shows the value is not a list.
            let backstop_last_arm = arms.len().checked_sub(1).is_some_and(|last| {
                arms[..last].iter().any(|arm| {
                    self.pattern_test_can_reject_covered_values(arm.pattern)
                        || self.tests_a_part(arm.pattern)
                })
            });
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

    /// Attempt to lower a match or catch as a Switch terminator.
    /// Returns true if successful, false if the arms aren't switch-eligible.
    ///
    /// Unified entry point for both match and catch switch dispatch.
    /// - `arms`: `(pattern, body_expr, optional_guard)` tuples
    /// - `otherwise`: controls what happens for unmatched values
    /// - `pre_created_blocks`: if `Some`, use these pre-created body blocks instead
    ///   of creating new ones (used by catch, which pre-creates blocks)
    fn try_lower_as_switch(
        &mut self,
        scrutinee: Local,
        arms: &[(AstPatId, AstExprId, Option<AstExprId>)],
        dest: Place,
        join: BlockId,
        otherwise: SwitchOtherwise,
        pre_created_blocks: Option<&[Option<BlockId>]>,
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
            .match_scrutinee
            .as_ref()
            .and_then(|match_scrutinee| match_scrutinee.ty_held_by(scrutinee))
            .cloned();

        // Classify arms: collect (key, arm_index) for int literal, enum
        // variant, or type patterns, and check for a trailing wildcard/binding.
        let mut switch_kind: Option<SwitchKind> = None;
        let mut int_arms: Vec<(SwitchKey, usize)> = Vec::new();
        let mut otherwise_idx: Option<usize> = None;
        // Deduplicate keys so union patterns don't produce duplicate switch arms.
        let mut seen_values: HashSet<SwitchKey> = HashSet::new();

        for (i, &(pattern, _body, guard)) in arms.iter().enumerate() {
            // Guards disqualify switch optimization
            if guard.is_some() {
                return Ok(false);
            }
            // Narrowed bindings require NarrowBind's atomic test-and-bind
            // semantics, which Switch cannot preserve.
            if self.pattern_narrow_type(pattern).is_some() {
                return Ok(false);
            }

            // Helpers that classify a pattern (the arm pattern itself, or a
            // sub-pattern of an `Or`) into a switch kind. Mutate `switch_kind`
            // and `int_arms`. Return `false` if the pattern disqualifies.
            let pat = self.body.patterns[pattern].clone();
            let classify_atom = |this: &mut Self,
                                 atom_id: AstPatId,
                                 atom: &AstPattern,
                                 switch_kind: &mut Option<SwitchKind>,
                                 int_arms: &mut Vec<(SwitchKey, usize)>,
                                 seen_values: &mut HashSet<SwitchKey>|
             -> bool {
                match atom {
                    // OLD `Literal(Int(val))`: integer switch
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
                            Some(_) => return false,
                        }
                        let key = SwitchKey::Int(*val);
                        if seen_values.insert(key) {
                            int_arms.push((key, i));
                        }
                        true
                    }
                    // OLD `EnumVariant { ... }`: integer switch with discriminant.
                    // The new repr puts enum variants inside `Pattern::Type`;
                    // detect via TIR.
                    AstPattern::Type(AstTypeExpr {
                        kind: AstTypeExprKind::Path { .. },
                        ..
                    }) if matches!(this.tir_pat_type(atom_id), Some(Tir2Ty::EnumVariant(_, _))) => {
                        let Some(Tir2Ty::EnumVariant(qtn, variant)) = this.tir_pat_type(atom_id)
                        else {
                            unreachable!("guarded by matches! above");
                        };
                        let enum_name = qtn.clone();
                        let variant = variant.clone();
                        match switch_kind.as_ref() {
                            None => {
                                *switch_kind = Some(SwitchKind::EnumDiscriminant(enum_name));
                            }
                            Some(SwitchKind::EnumDiscriminant(n)) if *n == enum_name => {}
                            _ => return false,
                        }
                        let idx = layout::enum_ref_of(this.db, qtn).and_then(|enum_ref| {
                            layout::enum_variant_index(this.db, enum_ref, &variant)
                        });
                        let Some(idx) = idx else { return false };
                        let key = SwitchKey::Int(i64::from(idx));
                        if seen_values.insert(key) {
                            int_arms.push((key, i));
                        }
                        true
                    }
                    // OLD `Type(_)` / `Bind { .. }` (with TIR type): TypeTag.
                    AstPattern::Type(_) | AstPattern::Bind { .. } => {
                        match switch_kind.as_ref() {
                            None => *switch_kind = Some(SwitchKind::TypeTag),
                            Some(SwitchKind::TypeTag) => {}
                            Some(_) => return false,
                        }
                        match this.classify_pattern_type_tag(atom_id, scrutinee_static_ty.as_ref())
                        {
                            Some(keys) => {
                                for key in keys {
                                    if seen_values.insert(key) {
                                        int_arms.push((key, i));
                                    }
                                }
                            }
                            None => return false,
                        }
                        true
                    }
                    _ => false,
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
                        ) {
                            return Ok(false);
                        }
                    }
                }
                AstPattern::Wildcard => {
                    if i != arms.len() - 1 {
                        return Ok(false);
                    }
                    otherwise_idx = Some(i);
                }
                // Plain `let x` without a narrow always acts as the
                // catch-all arm, enabling jump-table dispatch. (Narrowed
                // bindings — e.g. `let n: int` — are encoded as `Chain` and
                // were handled by the `pattern_narrow_type` branch above.)
                AstPattern::Bind { .. } => {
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
                    ) {
                        return Ok(false);
                    }
                }
            }
        }

        // Need at least one int arm to justify a switch.
        if int_arms.is_empty() {
            return Ok(false);
        }

        // Reading a discriminant is only valid when every possible scrutinee
        // value belongs to this enum. Fall back for optionals and mixed unions.
        if let Some(SwitchKind::EnumDiscriminant(enum_name)) = &switch_kind
            && !runtime_ty_is_enum_only(&self.local_decl_ty(scrutinee), enum_name)
        {
            return Ok(false);
        }

        // TypeTag switches only pay off at 4+ arms (JumpTable). For fewer arms
        // the sequential `is_type` chain is more compact because the if-else
        // chain adds copy/pop stack management overhead per arm.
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

        // Save the entry block — this is where the switch terminator goes
        let bb_entry = self.builder.current_block();

        // Emit discriminant/type-tag extraction before building arm blocks.
        // We must do this before create_block() calls so the assignment goes into bb_entry.
        let switch_operand = match &switch_kind {
            Some(SwitchKind::EnumDiscriminant(_)) => {
                let disc = self.temp(RuntimeTy::Int);
                self.builder.assign(
                    Place::local(disc),
                    Rvalue::Discriminant(Place::local(scrutinee)),
                );
                Operand::Copy(Place::Local(disc))
            }
            Some(SwitchKind::TypeTag) => {
                let tag_local = self.temp(RuntimeTy::Int);
                self.builder.assign(
                    Place::local(tag_local),
                    Rvalue::TypeTag(Place::local(scrutinee)),
                );
                Operand::Copy(Place::Local(tag_local))
            }
            _ => Operand::Copy(Place::Local(scrutinee)),
        };

        // Build body blocks for each arm. Union sub-patterns sharing the same
        // arm_idx reuse a single block (e.g. Active | Pending → same bb).
        let bb_otherwise = self.builder.create_block();
        let mut switch_arms: Vec<(SwitchKey, BlockId)> = Vec::new();
        let mut arm_blocks: std::collections::HashMap<usize, BlockId> =
            std::collections::HashMap::new();

        for &(val, arm_idx) in &int_arms {
            if let Some(&existing_bb) = arm_blocks.get(&arm_idx) {
                // Union sub-pattern: reuse the same body block
                switch_arms.push((val, existing_bb));
            } else {
                // Use pre-created block if available, otherwise create a new one
                let bb_body = if let Some(blocks) = pre_created_blocks {
                    blocks[arm_idx].expect("pre-created block missing for arm")
                } else {
                    self.builder.create_block()
                };
                switch_arms.push((val, bb_body));
                arm_blocks.insert(arm_idx, bb_body);

                self.builder.set_current_block(bb_body);
                let (pattern, body, _) = arms[arm_idx];
                let rethrow_mark = self.enter_switch_arm(otherwise, pattern)?;
                self.bind_pattern(scrutinee, pattern, DefinitionSite::PatternBinding(pattern))?;
                self.lower_expr(body, dest.clone())?;
                self.catch_rethrow_locals.truncate(rethrow_mark);
                if !self.builder.is_current_terminated() {
                    self.builder.goto(join);
                }
            }
        }

        // Build arm_names: symbolic labels for the switch arms (debug metadata).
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
            Some(SwitchKind::TypeTag) => int_arms
                .iter()
                .map(|(key, _)| {
                    let name = match key {
                        SwitchKey::Int(tag) => format_type_tag_name(*tag),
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
            _ => int_arms
                .iter()
                .map(|(key, _)| {
                    let name = match key {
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

        // Lower the otherwise block
        self.builder.set_current_block(bb_otherwise);
        if let Some(idx) = otherwise_idx {
            // Wildcard arm present
            if let SwitchOtherwise::Catch {
                error_local,
                context_local,
                wildcard_skips_panics: true,
                ..
            } = otherwise
            {
                // The wildcard is the switch's last resort, so a panic that
                // passes over it has no arm left: it rethrows.
                let bb_panic = self.builder.create_block();
                self.emit_catch_wildcard_entry(error_local, true, bb_panic);
                let bb_wildcard_body = self.builder.current_block();
                self.builder.set_current_block(bb_panic);
                self.builder
                    .rethrow(Operand::Copy(Place::Local(error_local)), context_local);
                self.builder.set_current_block(bb_wildcard_body);
            }
            let (pattern, body, _) = arms[idx];
            let rethrow_mark = self.enter_switch_arm(otherwise, pattern)?;
            self.bind_pattern(scrutinee, pattern, DefinitionSite::PatternBinding(pattern))?;
            self.lower_expr(body, dest)?;
            self.catch_rethrow_locals.truncate(rethrow_mark);
            if !self.builder.is_current_terminated() {
                self.builder.goto(join);
            }
        } else {
            // No wildcard — decide what the otherwise block does.
            // Use `is_switch_exhaustive` (which may be inferred for TypeTag)
            // rather than the caller's original `is_exhaustive`, so the
            // otherwise block stays consistent with the switch terminator flag.
            if is_switch_exhaustive {
                match &otherwise {
                    SwitchOtherwise::Match { .. } => {
                        self.builder.unreachable();
                    }
                    SwitchOtherwise::Catch {
                        error_local,
                        context_local,
                        ..
                    } => {
                        // Even if exhaustive, catch otherwise should rethrow
                        // (the error might not match any arm at runtime).
                        self.builder
                            .rethrow(Operand::Copy(Place::Local(*error_local)), *context_local);
                    }
                }
            } else {
                match &otherwise {
                    SwitchOtherwise::Catch {
                        error_local,
                        context_local,
                        ..
                    } => {
                        self.builder
                            .rethrow(Operand::Copy(Place::Local(*error_local)), *context_local);
                    }
                    SwitchOtherwise::Match { .. } => {
                        self.builder.goto(join);
                    }
                }
            }
        }

        // For catch with pre-created blocks: redirect wildcard arm's pre-created block
        // to bb_otherwise, since the wildcard body was lowered there.
        if let Some(blocks) = pre_created_blocks {
            for (i, block_opt) in blocks.iter().enumerate() {
                if let Some(block) = block_opt {
                    if otherwise_idx == Some(i) {
                        // Wildcard arm's pre-created block → redirect to otherwise
                        self.builder.set_current_block(*block);
                        self.builder.goto(bb_otherwise);
                    } else if !arm_blocks.contains_key(&i) {
                        // Unreachable pre-created block (e.g. duplicate tag) → terminate it
                        self.builder.set_current_block(*block);
                        self.builder.goto(bb_otherwise);
                    }
                }
            }
        }

        // Emit the switch terminator in the entry block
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
                AstPattern::Wildcard | AstPattern::Bind { subpat: None, .. }
            );
            // A pattern that takes the value apart is tested too. That it must
            // match can follow from several parts at once (`(A, B)` after
            // `(A, A)` and `(B, _)`), which no test of one part shows.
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
                self.bind_pattern_inner(
                    scrutinee,
                    part,
                    arm.pattern,
                    part,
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
        self.bind_pattern(
            scrutinee,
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

        self.builder.set_current_block(bb_next);
        self.lower_match_chain(scrutinee, rest, dest, join, exhaustive, backstop_last_arm)?;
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
                fields: vec![Operand::Constant(Constant::String(message))],
            },
        );
        self.builder.throw(Operand::Copy(panic));
    }

    /// Whether `pat_id` takes the value apart and asks something of a part.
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
    fn pattern_test_can_reject_covered_values(&self, pat_id: AstPatId) -> bool {
        match &self.body.patterns[pat_id] {
            AstPattern::Or(parts) | AstPattern::Tuple(parts) => parts
                .iter()
                .any(|p| self.pattern_test_can_reject_covered_values(*p)),
            AstPattern::Bind {
                subpat: Some(sp), ..
            } => self.pattern_test_can_reject_covered_values(*sp),
            // Irrefutable patterns emit no test.
            AstPattern::Wildcard | AstPattern::Bind { subpat: None, .. } => false,
            AstPattern::Type(_) | AstPattern::Class { .. } | AstPattern::Array { .. } => {
                let Some(tir_ty) = self.tir_pat_type(pat_id) else {
                    return false;
                };
                // Typevar-carrying patterns route through the dispatch-guard
                // template (see `lower_pattern_test`); only their realized
                // bindings can name a function type a closure would need to
                // match.
                baml_type_runtime::contains_typevar(tir_ty)
            }
        }
    }

    /// Emit an `IsType` check that handles union types by expanding them
    /// into a chain: try each member, branch to `success` if any matches.
    fn emit_is_type_branch(
        &mut self,
        scrutinee: Local,
        ty: RuntimeTy,
        success: BlockId,
        failure: BlockId,
    ) -> Lowered<()> {
        // BEP-044/BEP-057: testing a value against an *interface* type means "is
        // its concrete runtime type an implementor" — emitted as a single `IsType` on the
        // interface existential itself, which the VM resolves through the canonical
        // membership check against the impl registry (`type_implements`, at the
        // requested instantiation: type args and associated bindings validated
        // exactly). The bytecode never enumerates implementors: a compile-time list
        // is closed-world (an implementor loaded from a later package would silently
        // fail the test).
        //
        // Interfaces reach here already tagged `RuntimeTy::Interface`: TIR resolves
        // an interface reference to `Ty::Interface` (never `Ty::Class`), and
        // `lower_to_runtime` preserves the tag and its instantiation. So no
        // name-based re-tag is needed — matching a `RuntimeTy::Class` against
        // `interface_implementors` would both miss declaration-only interfaces and
        // drop the instantiation.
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
        // Of a union, the members that implement the interface, when it names
        // them: a failed test then leaves exactly the others.
        let declared = self.local_decl_ty(scrutinee);
        let ty = match &ty {
            RuntimeTy::Interface(..) => {
                contract::meet(self.db, &self.hir_facts(), &declared, &ty).unwrap_or(ty)
            }
            _ => ty,
        };
        if let RuntimeTy::Union(members) = ty {
            // For union A | B | C: check A → success, else check B → success,
            // else check C → success, else failure.
            let mut remaining = members.into_iter().peekable();
            while let Some(member) = remaining.next() {
                if remaining.peek().is_none() {
                    // Last member: branch directly to success/failure.
                    self.emit_is_type_branch(scrutinee, member, success, failure)?;
                } else {
                    // Not last: if this member matches, jump to success;
                    // otherwise try the next member.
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
                .match_scrutinee
                .as_ref()
                .and_then(|match_scrutinee| match_scrutinee.ty_held_by(scrutinee))
                .is_some_and(|scrutinee_ty| parametric_arm_tag_sufficient(&ty, scrutinee_ty))
            {
                let tag = match &ty {
                    RuntimeTy::List(..) => baml_type::typetag::LIST,
                    RuntimeTy::Map { .. } => baml_type::typetag::MAP,
                    RuntimeTy::Future(..) => baml_type::typetag::FUTURE,
                    // `parametric_arm_tag_sufficient` returns false for every
                    // non-parametric arm.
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

    /// Emit an `IsTypeTag` coarse-tag test + branch (the container arm of a
    /// match whose scrutinee proves the tag sufficient).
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

    /// The switch key for a type: a primitive kind's fixed tag (INT=0,
    /// STRING=1, etc.), a class by its declaration, or `None` for types that
    /// have no tag of their own (unions, generics, etc.).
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
            // The class arm names its declaration; the tag is whoever lays
            // that declaration into an image assigns.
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

    fn class_pattern_type_name(&self, pat_id: AstPatId) -> Option<DeclName> {
        let tir_ty = self.tir_pat_type(pat_id)?;
        match self.runtime().convert(tir_ty) {
            RuntimeTy::Class(tn, _) => Some(tn),
            _ => None,
        }
    }

    /// The type of `field` in the class a pattern matches, with the pattern's
    /// class arguments substituted — wherever the class is declared.
    fn class_pattern_field_ty(&self, pat_id: AstPatId, field: &Name) -> Option<RuntimeTy> {
        let tir_ty = self.tir_pat_type(pat_id)?;
        let Tir2Ty::Class(qtn, type_args) = tir_ty else {
            return None;
        };
        let class = layout::class_ref_of(self.db, qtn)?;
        let declared = layout::class_field_ty(self.db, class, field)?;
        let bindings = baml_type_runtime::bind_type_vars(
            &layout::class_generic_params(self.db, class),
            type_args,
        );
        Some(
            self.runtime()
                .convert(&baml_type_runtime::substitute_ty(&declared, &bindings)),
        )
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
        if matches!(self.tir_pat_type(class_pat_id), Some(Tir2Ty::Interface(..))) {
            return self.project_interface_pattern_field(
                scrutinee,
                class_pat_id,
                field_pat_id,
                field,
            );
        }
        let class_tn = self.class_pattern_type_name(class_pat_id).ok_or_else(|| {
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
        let field_ty = match self.class_pattern_field_ty(class_pat_id, field) {
            Some(field_ty) => field_ty,
            None => self.pat_ty(field_pat_id)?,
        };
        // The pattern's type test passed, so the scrutinee is the matched
        // class: read the field from a local of that type.
        let matched_ty = self
            .tir_pat_type(class_pat_id)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
            .filter(|ty| *ty != self.local_decl_ty(scrutinee));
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
        let Some(tir_ty) = self.tir_pat_type(class_pat_id).cloned() else {
            return Err(unresolved(self));
        };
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

    /// What `part` reads of each member a value declared `ty` may be, or
    /// `None` when `ty` admits a container whose parts it does not spell.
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

    /// The union of `types`, or `None` of none.
    fn union_of_parts(&self, mut types: Vec<RuntimeTy>) -> Option<RuntimeTy> {
        match types.len() {
            0 | 1 => types.pop(),
            _ => Some(crate::ir::decl_union_of(self.db, types)),
        }
    }

    /// The element type of the lists a value declared `ty` may be, or `None`
    /// when `ty` admits a list whose element it does not spell.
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
        let saved = std::mem::replace(&mut self.testing_caught_error, false);
        let tested =
            self.lower_pattern_test_with_catch_policy(scrutinee, pat_id, success, failure, false);
        self.testing_caught_error = saved;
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
    ) -> Option<(RuntimeTy, TyTemplate)> {
        use baml_type::normalize::TypeContext;
        let AstPattern::Type(annotation) = &self.body.patterns[pat_id] else {
            return None;
        };
        let annotation = annotation.clone();
        let tested = self
            .tir_pat_type(pat_id)
            .cloned()
            .unwrap_or_else(|| self.lower_type_annotation_tir(&annotation));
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
            return None;
        }
        let template = if baml_type_runtime::contains_typevar(&tested) {
            arm_test_template(&tested, &self.runtime(), &self.enclosing_generic_params())
        } else {
            ty_to_pattern_template_from_resolved_ty(&ty)
        }?;
        Some((ty, template))
    }

    /// Whether `scrutinee`'s declared type already says it is a `ty`, which
    /// leaves nothing to test: the checker's own subtype relation, where an
    /// error type, compatible with everything, proves nothing.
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
        self.tested_pattern_values
            .insert(self.pat_metadata_key(pat_id), part);
        self.lower_pattern_test(part, pat_id, success, failure)
    }

    /// The part of the value `pat_id` matches: what its test read, or, when
    /// it needed none, what `read` reads now.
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

        // Bind sub-pattern: `let x: <pattern>` defers to the sub-
        // pattern's runtime test (recursively). The bind itself doesn't
        // emit a runtime check; the sub-pattern does.
        if let AstPattern::Bind {
            subpat: Some(sp), ..
        } = &pat
        {
            // One test decides it: `narrow_bind` reads the value once, and on
            // success writes it into a local of the type the test proved.
            if let Some((ty, template)) = self.one_test_binding(scrutinee, *sp) {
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
        // Array `: T` ascription emits an `is_type` test before the
        // structural shape test below.
        if let AstPattern::Array {
            ascription: Some(ty_expr),
            ..
        } = &pat
        {
            let after_ascription = self.builder.create_block();
            if let Some(tir_ty) = self
                .tir_pat_type(pat_id)
                .filter(|ty| !matches!(ty, Tir2Ty::Never))
                .cloned()
            {
                self.emit_type_pattern_test(scrutinee, &tir_ty, after_ascription, failure)?;
            } else {
                let annotation_ty = self.resolve_type_annotation(ty_expr);
                self.emit_is_type_branch(scrutinee, annotation_ty, after_ascription, failure)?;
            }
            self.builder.set_current_block(after_ascription);
            // Fall through to the array shape test below.
        }

        match &pat {
            AstPattern::Wildcard => {
                self.emit_catch_wildcard_entry(scrutinee, wildcard_skips_panics, failure);
                self.builder.goto(success);
            }
            AstPattern::Bind { .. } => {
                // A bare `let e` (no annotation — annotated binds carry the
                // annotation as a subpattern and recursed above) is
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
            // OLD's Pattern::Type covered structural shape tests; OLD's
            // Pattern::Literal / Pattern::Null / Pattern::EnumVariant were
            // separate variants. The new flat enum collapses all of those
            // into `Pattern::Type(TypeExpr)`, so we dispatch on the inner
            // TypeExpr to recover OLD's per-kind codegen.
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
                    if matches!(self.tir_pat_type(pat_id), Some(Tir2Ty::EnumVariant(_, _))) =>
                {
                    // Like a literal: a test of membership in the variant's
                    // singleton type.
                    let Some(variant) = self.tir_pat_type(pat_id).cloned() else {
                        unreachable!("guarded by matches! above");
                    };
                    let variant = self.convert_tir_ty_for_runtime(&variant);
                    self.emit_is_type_branch(scrutinee, variant, success, failure)?;
                }
                _ => {
                    // The annotated-bind recursion (`let e: T => …` recurses
                    // into its Type subpattern) has no `pat_types` entry for
                    // the subpattern, so fall back to lowering the annotation
                    // itself with the enclosing generic params in scope.
                    let pat_tir_ty = self
                        .tir_pat_type(pat_id)
                        .cloned()
                        .unwrap_or_else(|| self.lower_type_annotation_tir(ty_expr));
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

                if let Some(tir_ty) = self.tir_pat_type(pat_id).cloned() {
                    self.emit_type_pattern_test(scrutinee, &tir_ty, class_success, failure)?;
                } else if class_success == success {
                    self.builder.goto(success);
                } else {
                    self.builder.goto(class_success);
                }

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

                // The checker records the list members the pattern claims.
                // Where each is a list type, the elements are typed by them,
                // so the test is membership; where one may hold lists of any
                // element (`unknown`, a type parameter, an interface
                // existential), the pattern accepts any list and the test is
                // the list head alone - never membership in `unknown[]`,
                // which no `int[]` has.
                let claimed = self.tir_pat_type(pat_id).ok_or_else(|| {
                    self.internal_error_here("the checker recorded no type for a list pattern")
                })?;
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
                // `[let a: string, let b]` on an `int[] | string[]` claims the
                // `string[]`. A list's element type never changes, so past
                // the test every element is read as a `string`.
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
                // `[..]` takes a list of any length.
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
            // `let x` is irrefutable; `let x: <pat>` is refutable iff
            // the inner sub-pattern is.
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

    /// Type ascription on the pattern, if any. For `let x: T` (where the
    /// sub-pattern is a `Type`), returns `T`. For `[…]: T` (Array with
    /// ascription), returns `T`. Returns `None` for everything else
    /// (including `let x: <non-type-pattern>`).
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

    /// Bind the names `pat_id` introduces, registered under `site` — the
    /// construct HIR registered them for.
    fn bind_pattern(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        // Pass the root pat_id through recursion: HIR registers bindings
        // keyed by the OUTER pattern PatId (the let-stmt's pattern, the
        // match-arm's pattern, etc.), never by the inner Bind. To wire up
        // closure capture lookups correctly, we register the local against
        // that root.
        self.bind_pattern_inner(scrutinee, pat_id, pat_id, pat_id, site)?;
        Ok(())
    }

    fn bind_pattern_inner(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        root: AstPatId,
        narrow_root: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        let scrutinee = self
            .tested_pattern_values
            .get(&self.pat_metadata_key(pat_id))
            .copied()
            .unwrap_or(scrutinee);
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind { name, subpat } => {
                let bound_scrutinee = subpat
                    .and_then(|subpat| {
                        self.tested_pattern_values
                            .get(&self.pat_metadata_key(subpat))
                            .copied()
                    })
                    .unwrap_or(scrutinee);
                // For Or-patterns we look up `pat_types` against the inner
                // bind's `pat_id`, not the outer `root`. That's safe because
                // TIR rejects Or-branches whose shared bindings disagree on
                // type (`OrPatternBindingTypeMismatch`), so by the time we
                // reach MIR every alternative's bind for `name` carries the
                // same type. If you ever loosen that TIR invariant, switch
                // this lookup to `root` so we don't over-narrow.
                let narrow = self.pattern_narrow_type(narrow_root);
                let ty = if let Some(narrow) = &narrow {
                    self.resolve_type_annotation(narrow)
                } else {
                    self.tir_pat_type(pat_id)
                        .map(|ty| self.runtime().convert(ty))
                        .unwrap_or_else(|| self.local_decl_ty(scrutinee))
                };
                let local = self.declare_binding(root, site, &name, ty)?;
                let value = self.value_place(local);
                self.assign_place(value, Place::Local(bound_scrutinee));
                // Recurse into the sub-pattern so inner bindings (e.g.
                // `let x: let y` or `let x: Class { f }`) get emitted too.
                if let Some(sp) = subpat {
                    self.bind_pattern_inner(bound_scrutinee, sp, root, sp, site)?;
                }
            }
            AstPattern::Or(parts) => {
                let mut bindings = Vec::new();
                self.collect_pattern_bindings(pat_id, &mut bindings);
                if bindings.is_empty() {
                    return Ok(());
                }
                self.declare_or_pattern_bindings(pat_id, root, site)?;
                self.lower_or_pattern_assign_existing(scrutinee, &parts, root, narrow_root, site)?;
            }
            AstPattern::Class { fields, .. } => {
                for f in fields {
                    let field_local = self.tested_part(f.pat, |this| {
                        this.project_class_pattern_field(scrutinee, pat_id, f.pat, &f.field)
                    })?;
                    self.bind_pattern_inner(field_local, f.pat, root, f.pat, site)?;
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
                    self.bind_pattern_inner(elem_local, elem_pat, root, elem_pat, site)?;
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
                    self.bind_pattern_inner(elem_local, elem_pat, root, elem_pat, site)?;
                }
                if let Some(rest) = rest
                    && let Some(rest_pat) = rest.pat
                    // Wildcard rests bind nothing; skip the slice copy.
                    && !matches!(self.body.patterns[rest_pat], AstPattern::Wildcard)
                {
                    let rest_local = self.tested_part(rest_pat, |this| {
                        this.project_array_pattern_rest(
                            scrutinee,
                            rest_pat,
                            prefix.len(),
                            suffix.len(),
                        )
                    })?;
                    self.bind_pattern_inner(rest_local, rest_pat, root, rest_pat, site)?;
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
                    self.bind_pattern_inner(elem_local, elem_pat, root, elem_pat, site)?;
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

    /// The slot types of the tuples of `arity` a value declared `ty` may be,
    /// joined slot by slot, or `None` when `ty` admits a tuple whose slots
    /// it does not spell.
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

    /// Slot `index` of the tuple of `arity` the scrutinee was tested to be,
    /// read from a local declared that tuple.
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

    /// Declare every name an or-pattern binds, once, ahead of the
    /// alternatives that each assign it.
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
        narrow_root: AstPatId,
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
            self.assign_pattern_to_existing(scrutinee, part, root, narrow_root, site)?;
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

    fn assign_pattern_to_existing(
        &mut self,
        scrutinee: Local,
        pat_id: AstPatId,
        root: AstPatId,
        narrow_root: AstPatId,
        site: DefinitionSite,
    ) -> Lowered<()> {
        match self.body.patterns[pat_id].clone() {
            AstPattern::Bind { name, .. } => {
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
            AstPattern::Or(parts) => {
                self.lower_or_pattern_assign_existing(scrutinee, &parts, root, narrow_root, site)?;
            }
            AstPattern::Class { fields, .. } => {
                for field in fields {
                    let field_local = self.tested_part(field.pat, |this| {
                        this.project_class_pattern_field(scrutinee, pat_id, field.pat, &field.field)
                    })?;
                    self.assign_pattern_to_existing(field_local, field.pat, root, field.pat, site)?;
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
                    self.assign_pattern_to_existing(elem_local, elem_pat, root, elem_pat, site)?;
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
                    self.assign_pattern_to_existing(elem_local, elem_pat, root, elem_pat, site)?;
                }
                if let Some(rest) = rest
                    && let Some(rest_pat) = rest.pat
                {
                    let rest_local = self.tested_part(rest_pat, |this| {
                        this.project_array_pattern_rest(
                            scrutinee,
                            rest_pat,
                            prefix.len(),
                            suffix.len(),
                        )
                    })?;
                    self.assign_pattern_to_existing(rest_local, rest_pat, root, rest_pat, site)?;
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
                    self.assign_pattern_to_existing(elem_local, elem_pat, root, elem_pat, site)?;
                }
            }
            AstPattern::Wildcard | AstPattern::Type(_) => {}
        }
        Ok(())
    }
}

// ─── Type tag classification (shared by match/catch switch dispatch) ──────────

impl LoweringContext<'_, '_> {
    /// Whether `ty` is (or contains, inside a union/optional) an interface view
    /// whose runtime test must respect type arguments or associated bindings,
    /// which a type-tag switch cannot tell apart.
    fn tir_ty_needs_interface_shape_test(ty: &Tir2Ty) -> bool {
        match ty {
            Tir2Ty::Interface(_, args, associated_bindings) => {
                !args.is_empty() || !associated_bindings.is_empty()
            }
            Tir2Ty::Union(members) => members.iter().any(Self::tir_ty_needs_interface_shape_test),
            _ => false,
        }
    }

    /// Classify a pattern into type tag value(s) for switch dispatch.
    /// Classify a pattern as type-tag-eligible and return its tag(s).
    ///
    /// Shared by match and catch lowering. `scrutinee_static_ty` is the
    /// enclosing match scrutinee's resolved static type when known (`None` on
    /// the catch path, whose error value has no useful static type); the
    /// tag-sufficiency gate uses it to disqualify arms whose coarse tag would
    /// conflate values the scrutinee admits (see
    /// [`Self::ty_to_type_tags_for_switch`]).
    ///
    /// Returns `Some(tags)` for `TypedBinding` and Binding-with-TIR-type patterns
    /// that resolve to primitive or class types. Returns `None` for literals,
    /// wildcards, enum variants, and types without tag mappings.
    fn classify_pattern_type_tag(
        &mut self,
        pat_id: AstPatId,
        scrutinee_static_ty: Option<&RuntimeTy>,
    ) -> Option<Vec<SwitchKey>> {
        let pat = self.body.patterns[pat_id].clone();
        if self.pattern_contains_structural(pat_id) {
            return None;
        }
        // A generic-interface pattern (`Slot<int>`, or one nested in a union /
        // optional like `Slot<int> | Slot<string>`) cannot be discriminated by a
        // flat type-tag switch: every instantiation shares the bare interface's
        // implementor tags, so arms would collide and the first would wrongly
        // capture all of them. Disqualify the switch (recursively) so the
        // match-chain runtime test — which filters implementors by the specific
        // instantiation — is used instead.
        if self
            .tir_pat_type(pat_id)
            .is_some_and(Self::tir_ty_needs_interface_shape_test)
        {
            return None;
        }
        // Bind/Array patterns may carry a `:T` type ascription; resolve
        // via the ascription's TypeExpr if present. For Bind, the
        // ascription is the sub-pattern when it's a `Type(...)` shape.
        let ascription_ty = match &pat {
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
        };
        if let Some(ty_expr) = ascription_ty {
            if let Some(tir_ty) = self.tir_pat_type(pat_id) {
                let resolved = self.runtime().convert(tir_ty);
                return self.ty_to_type_tags_for_switch(&resolved, scrutinee_static_ty);
            }
            let resolved = self.resolve_type_annotation(&ty_expr);
            return self.ty_to_type_tags_for_switch(&resolved, scrutinee_static_ty);
        }
        match &pat {
            AstPattern::Wildcard => None,
            AstPattern::Bind { .. } => {
                let tir_ty = self.tir_pat_type(pat_id)?;
                let resolved = self.runtime().convert(tir_ty);
                self.ty_to_type_tags_for_switch(&resolved, scrutinee_static_ty)
            }
            AstPattern::Type(_) => {
                if let Some(tir_ty) = self.tir_pat_type(pat_id) {
                    let resolved = self.runtime().convert(tir_ty);
                    return self.ty_to_type_tags_for_switch(&resolved, scrutinee_static_ty);
                }
                if let AstPattern::Type(ty_expr) = &pat {
                    let resolved = self.resolve_type_annotation(ty_expr);
                    return self.ty_to_type_tags_for_switch(&resolved, scrutinee_static_ty);
                }
                None
            }
            _ => None,
        }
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
        let mut members = Vec::new();
        flatten_runtime_union(ty, &mut members);
        members
            .iter()
            .all(|m| switch_member_tag_sufficient(m, scrutinee_static_ty))
            .then_some(tags)
    }

    /// Convert a `RuntimeTy` to the list of switch keys it corresponds to.
    /// Returns `None` if the type has no simple tag representation.
    ///
    /// Supports primitives (globally-stable tags) and class types (keyed by
    /// their declaration). Union types are flattened — all members must
    /// be tag-eligible.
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

/// Format a type tag integer as a human-readable name for switch arm debug metadata.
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

// ─── Catch lowering ───────────────────────────────────────────────────────────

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
            let Some(arm_ty) = self
                .tir_pat_type(self.body.catch_arms[arm].pattern)
                .map(|ty| self.convert_tir_ty_for_runtime(ty))
            else {
                continue;
            };
            let covered = {
                use baml_type::normalize::TypeContext;
                let (arm, landing) = (Tir2Ty::from(&arm_ty), Tir2Ty::from(&thrown));
                facts.is_subtype(&arm, &landing)
                    || facts.is_subtype(&landing, &arm)
                    || contract::meet(self.db, &facts, &thrown, &arm_ty).is_some()
            };
            if !covered && !matches!(arm_ty, RuntimeTy::Never) {
                landing_members.push(arm_ty);
            }
        }
        let landing_ty = crate::ir::decl_union_of(self.db, landing_members);
        let error_local = self.declare_local(binding_name, landing_ty, None);
        // A base that throws `unknown` lands `unknown`: the program's type.
        self.builder.record_checked_unknown(error_local);

        // Every landing receives the caught error's context, bound or not: a
        // rethrow from an arm carries it, and a throw during an arm takes it
        // as its cause.
        let ctx_ty = self.error_context_ty();
        let context_local = self.declare_local(None, ctx_ty, None);

        // The handler block: the VM lands in it with the error and context
        // locals. Created under the outer handler, like `bb_join`, so neither
        // is protected by this catch.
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

        // A chained catch is a nested base. Its own landing and arm blocks
        // are protected by this handler; its base uses its own handler.
        // The try body unwinds to `bb_handler`; what follows the catch
        // expression unwinds to the outer handler again.
        let outer_unwind = self.builder.unwind();
        self.builder.transition_unwind(Some(bb_handler));
        self.lower_expr(base, dest.clone())?;
        if !self.builder.is_current_terminated() {
            self.builder.goto(bb_join);
        }
        self.builder.transition_unwind(outer_unwind);

        // Attempt switch-style dispatch on type tags.
        // If all non-wildcard arms have pure type-test patterns, emit a single
        // Switch on Rvalue::TypeTag instead of a sequential is_type chain.
        let switch_arms: Vec<(AstPatId, AstExprId, Option<AstExprId>)> = arms
            .iter()
            .map(|(arm, _)| (arm.pattern, arm.body, None))
            .collect();
        // The arms are lowered out of line in `bb_handler`, unwinding to the
        // outer handler, as this catch's handler body: a throw in an arm is
        // "during handling of" the caught error (the cause chain).
        let arms_out_of_line =
            self.builder
                .begin_out_of_line(bb_handler, outer_unwind, Some(bb_handler));
        let lowered_as_switch = self.try_lower_as_switch(
            error_local,
            &switch_arms,
            dest.clone(),
            bb_join,
            SwitchOtherwise::Catch {
                error_local,
                context_local,
                wildcard_skips_panics: arms.iter().any(|(_, skips)| *skips),
                bindings: clause_bindings,
            },
            None,
        )?;
        if lowered_as_switch {
            self.builder.end_out_of_line(arms_out_of_line);
            self.builder.set_current_block(bb_join);
            return Ok(());
        }

        // Fallback: sequential pattern-test chain.
        // Create body blocks now (not created earlier so the switch path
        // doesn't leave orphaned unterminated blocks).
        let arms_with_blocks: Vec<_> = arms
            .iter()
            .map(|(arm, skips_panics)| (arm.clone(), self.builder.create_block(), *skips_panics))
            .collect();

        for &(ref arm, body_block, skips_panics) in &arms_with_blocks {
            // Try remaining arms in this handler. An unmatched value rethrows
            // through this clause's own exception region to an outer catch.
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

        // Rethrow if nothing matched.
        if !self.builder.is_current_terminated() {
            self.builder
                .rethrow(Operand::Copy(Place::Local(error_local)), context_local);
        }

        // Lower each arm body.
        for &(ref arm, body_block, _) in &arms_with_blocks {
            self.builder.set_current_block(body_block);
            let rethrow_mark =
                self.enter_catch_arm(error_local, context_local, clause_bindings, arm.pattern)?;
            self.bind_pattern(
                error_local,
                arm.pattern,
                DefinitionSite::PatternBinding(arm.pattern),
            )?;
            self.lower_expr(arm.body, dest.clone())?;
            self.catch_rethrow_locals.truncate(rethrow_mark);
            if !self.builder.is_current_terminated() {
                self.builder.goto(bb_join);
            }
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
        let Some(errors) = self.tir_pat_type(binding) else {
            return Err(
                self.internal_error_here("the checker recorded no type for a catch binding")
            );
        };
        let mut members = vec![self.convert_tir_ty_for_runtime(errors)];
        if let Some(panic) = DeclName::of_lang_item(self.lang(), baml_base::PANIC_INTERFACE) {
            members.push(RuntimeTy::Interface(panic, Box::new([]), Box::new([])));
        }
        Ok(crate::ir::decl_union_of(self.db, members))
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
        let mark = self.catch_rethrow_locals.len();
        let arm_ty = self
            .tir_pat_type(pattern)
            .map(|ty| self.convert_tir_ty_for_runtime(ty))
            .filter(|ty| !matches!(ty, RuntimeTy::Unknown | RuntimeTy::Never))
            .map(|ty| {
                let landing = self.local_decl_ty(error_local);
                contract::meet(self.db, &self.hir_facts(), &landing, &ty).unwrap_or(ty)
            });
        let error_copy = self.install_catch_binding(bindings.error, error_local, arm_ty)?;
        self.install_catch_binding(bindings.stack_trace, context_local, None)?;
        self.catch_rethrow_locals.push((error_local, context_local));
        self.catch_rethrow_locals
            .extend(error_copy.map(|copy| (copy, context_local)));
        Ok(mark)
    }

    /// [`Self::enter_catch_arm`] for an arm of a switch: a catch's arm enters
    /// its clause's bindings; a match's has none. The mark is the current one
    /// for a match.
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

    /// Create one clause binding on entry to a catch arm, holding the value
    /// the runtime wrote into `source`, at `ty` when the arm narrows it.
    /// Returns the binding's own local when it has one.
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

/// Whether `ty` is a list type or a union of list types: a list pattern's
/// claim that one membership test decides.
fn is_union_of_list_types(ty: &Tir2Ty) -> bool {
    match ty {
        Tir2Ty::List(_) => true,
        Tir2Ty::Union(members) => members
            .iter()
            .all(|member| matches!(member, Tir2Ty::List(_))),
        _ => false,
    }
}

// ─── 3.7: Entry points ────────────────────────────────────────────────────────

/// The run-time type of global `binding`: its value type
/// ([`global_value_type`](baml_compiler2_hir_ty::globals::global_value_type))
/// converted as lowering converts every type, aliases expanded. What its
/// initializer's `_0` is declared, what `$init` stores, and what the
/// verifier's `initializer-type` rule compares against. `null` for a global
/// without an initializer; `None` when the checker recorded no type, an
/// internal error.
pub fn global_runtime_type<'db>(db: &'db dyn crate::Db, binding: LetLoc<'db>) -> Option<RuntimeTy> {
    if matches!(let_body(db, binding).as_ref(), LetBody::Missing) {
        return Some(RuntimeTy::Null);
    }
    let value = baml_compiler2_hir_ty::globals::global_value_type(db, binding)?;
    // A global's type is written outside any generic scope: no bounds.
    let facts = baml_compiler2_hir_ty::facts::Facts::with_bounds(db, FxHashMap::default());
    let normalized = baml_type::normalize::normalize(&value, &facts);
    let root = file_package(db, binding.file(db)).root;
    Some(RuntimeLowering::of(db, root).convert(&LoweringContext::runtime_ready_ty(normalized)))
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
        arity: 0,
        span: None,
        kind: MirFunctionKind::Bytecode(body),
        lambdas,
        synthetic: None,
        scoped_type_params: Vec::new(),
        layout: baml_type::CallLayout::default(),
        signature: None,
        origin: crate::FunctionOrigin::default(),
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        inline_scopes: Vec::new(),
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
    // Each value local is declared its global's type, in its one spelling,
    // so an `unknown` one is the program's.
    let make_local = |interner: &mut ModuleInterner<'db>, ty: RuntimeTy| {
        let checked_unknown = matches!(ty, RuntimeTy::Unknown);
        let bcu_ty = interner.intern_runtime_ty(&ty);
        LocalDecl {
            name: None,
            checked_unknown,
            ty: crate::canonical_ty(interner, bcu_ty),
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
        // What the initializer's `_0` is declared.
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
            // The initializer never returns: nothing is stored, and no
            // global after this one is reached.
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
    let function = MirFunction {
        arity: 0,
        span: None,
        kind: MirFunctionKind::Bytecode(MirFunctionBody {
            blocks,
            entry: BlockId(0),
            captures: Vec::new(),
            locals,
        }),
        lambdas: Vec::new(),
        synthetic: None,
        scoped_type_params: Vec::new(),
        layout: baml_type::CallLayout::default(),
        signature: None,
        origin: crate::FunctionOrigin::default(),
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        inline_scopes: Vec::new(),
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

/// `body` with every qualified global path (`root.ns.x.rest`) rewritten to
/// the bare form `[x, rest…]`.
///
/// The checker resolved those paths (`InferenceResult::global_roots`) and
/// recorded their ladders root-first, exactly as for a bare global; with the
/// qualifiers dropped, every lowering road — field chains, method receivers,
/// bound methods, calls, stores — handles the path as the bare global it
/// names, reading the checker's tables by the same keys. Expression ids,
/// spans, and every other node are unchanged.
/// What an index on a map (or a union with one) does: read `m[k]` into a
/// place, or store a value into `m[k]`.
#[derive(Clone)]
enum IndexAccess {
    Read(Place),
    Store(Operand),
}

fn with_bare_global_paths(
    mut body: AstExprBody,
    tables: Option<&crate::inference_provider::InferenceResult<'_>>,
) -> AstExprBody {
    let Some(tables) = tables else {
        return body;
    };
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
            // No initializer: `_0 = const null`, declared `null`.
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
    let mut ctx =
        LoweringContext::new_for_let(db, interner, func_id, let_loc, expr_body, source_map, opt);
    let mir_body = ctx.lower_let_body_inner()?;
    let lambdas = std::mem::take(&mut ctx.pending_lambdas);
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
    match (
        namespace.as_slice(),
        owner.name().as_str(),
        callable_display_name(db, function).as_str(),
    ) {
        // The interface's own `invoke` is abstract, so only implementations
        // reach codegen.
        ([], "Client", "invoke") | (["stream"], "TurnStream", "_settle") => true,
        _ => false,
    }
}

/// The synthetic trailing value slots a call to the I/O function
/// `func_loc` passes after its declared parameters, one per generic type
/// parameter the call threads; 0 for any other function. That is the
/// function's own generics *plus*, for a method on a generic class, the
/// enclosing class's: the call path prepends the receiver's class type args
/// (see `receiver_class_type_arg_operands`), so they occupy real operand
/// slots and count in its arity, or `ScheduleFuture` drains the wrong window
/// off the stack.
///
/// Must stay in lockstep with `baml_builtins2_codegen`'s
/// `fn_only_generic_count`, which decides how many type-arg slots the
/// generated glue reads back.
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
/// lifetime-free [`MirFunction`] for [`crate::lower_package_local`].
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
            let mut ctx = LoweringContext::new(
                db,
                interner,
                func_id,
                func_loc,
                expr_body.clone(),
                source_map,
                opt,
            );
            ctx.lower_function_body()
        }
        FunctionBody::Builtin(kind) => {
            let mir = MirFunction {
                arity: arity + io_type_slots(db, func_loc),
                span: None,
                kind: MirFunctionKind::Builtin {
                    kind: *kind,
                    native_key__vm_only: None,
                    rust: None,
                },
                layout: crate::function_layout(db, DeclRef::Source(func_loc)),
                lambdas: vec![],
                synthetic: None,
                scoped_type_params: Vec::new(),
                signature: None,
                origin: crate::FunctionOrigin::default(),
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            };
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
            Ok(MirFunction {
                arity,
                span: None,
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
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
                    // The body is a lone `Unreachable`: control never enters it,
                    // so no slot of its frame ever holds a value. `never` says
                    // exactly that of each of them.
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
                lambdas: vec![],
                synthetic: None,
                scoped_type_params: Vec::new(),
                signature: None,
                origin: crate::FunctionOrigin::default(),
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            })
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
